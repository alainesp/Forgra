//! Native MSP discovery and dedicated execution hosts.
mod chat_record;
mod chat_worker;
mod dialog;
mod events;
#[cfg(test)]
#[path = "../tests/support/muse.rs"]
pub(crate) mod fixture;
mod history;
mod host;
mod recovery;
mod run;
pub(crate) use chat_record::ChatRecord;
pub(crate) use chat_worker::{
    ChatSink, ChatWorker, PromptIntent, UnconfirmedRetry, WorkerOutcome, WorkerSnapshot,
    shutdown_worker,
};
pub(crate) use recovery::Recovery;
pub(crate) use run::{
    BACKGROUND_KEY_PREFIX, CatchUpMessage, Chat, Outcome, consent, consent_approved, execute, fork,
    validate_workspace,
};
mod transport;
pub(crate) mod usage;

use crate::harness_catalog::{HarnessCatalogEntry, HarnessModel};
use crate::{
    bounded_process::{
        AsyncProcessTree, DOCTOR_PROBE_TIMEOUT, ProcessTermination, configure_async_process_group,
    },
    commands::{muse_command, resolve_muse},
    doctor::HarnessCapability,
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{path::Path, process::Stdio, time::Duration};
use tokio::{io::BufReader, time::timeout};
use transport::Connection;
use uuid::Uuid;

const KNOWN_FINGERPRINTS: [&str; 2] = [
    "sha256:2d615f67fd3e1a6f809d70d6943e761a0cb8c39b54315ee7be869c13c6dc9529",
    "sha256:3021e84b1e324a9e5b68e24ad3434460aaee7c2c767f0bfe8fc862901f4b54d1",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Compatibility {
    Known,
    Unseen,
}

fn validate_host(init: &Value, durability: &str) -> Result<Compatibility> {
    let schema = &init["schema"];
    ensure!(init["serverInfo"]["name"] == "muse", Failure::Identity);
    ensure!(schema["version"].as_u64() == Some(1), Failure::Version);
    ensure!(
        schema["compatibilityEpoch"].as_u64() == Some(2),
        Failure::Epoch
    );
    let fingerprint = schema["fingerprint"]
        .as_str()
        .context(Failure::Fingerprint)?;
    ensure!(
        fingerprint.strip_prefix("sha256:").is_some_and(
            |digest| digest.len() == 64 && digest.bytes().all(|b| b.is_ascii_hexdigit())
        ),
        Failure::Fingerprint
    );
    ensure!(
        matches!(
            init["sandboxAvailability"].as_str(),
            Some("available" | "unavailable")
        ),
        Failure::Sandbox
    );
    ensure!(init["experimentalApi"] == false, Failure::Experimental);
    ensure!(
        init["grantedCapabilities"]
            .as_array()
            .is_some_and(Vec::is_empty),
        Failure::Capabilities
    );
    ensure!(init["sessionDurability"] == durability, Failure::Durability);
    if KNOWN_FINGERPRINTS
        .iter()
        .any(|known| known.eq_ignore_ascii_case(fingerprint))
    {
        Ok(Compatibility::Known)
    } else {
        Ok(Compatibility::Unseen)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    Launcher,
    Startup,
    Initialization,
    Session,
    Approval,
    Listing,
    Shutdown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
enum Failure {
    #[error("Unexpected MSP server identity.")]
    Identity,
    #[error("Unsupported MSP schema version.")]
    Version,
    #[error("Unsupported MSP compatibility epoch.")]
    Epoch,
    #[error("Malformed stable MSP fingerprint.")]
    Fingerprint,
    #[error("Missing or invalid MSP sandboxAvailability.")]
    Sandbox,
    #[error("MSP experimental API must be disabled.")]
    Experimental,
    #[error("Unexpected MSP granted capabilities.")]
    Capabilities,
    #[error("Incorrect MSP session durability.")]
    Durability,
    #[error("Muse timed out during model discovery.")]
    Timeout,
    #[error(
        "Muse disconnected during model discovery. Check that muse serve supports --disable-sandbox."
    )]
    Disconnect,
    #[error("Muse returned no models.")]
    Empty,
    #[error("Muse launcher unavailable.")]
    Launcher,
    #[error("Muse discovery could not start.")]
    Startup,
    #[error("Muse initialization failed. Check that muse serve supports --disable-sandbox.")]
    Initialization,
    #[error("Muse discovery session failed.")]
    Session,
    #[error("Muse rejected the discovery approval mode.")]
    Approval,
    #[error("Muse returned an invalid model catalog or reply.")]
    Listing,
    #[error("Muse host shutdown failed.")]
    Shutdown,
    #[error("Muse process cleanup failed.")]
    Cleanup,
}

impl Failure {
    fn classify(stage: Stage, error: &anyhow::Error) -> Self {
        if let Some(reason) = error.downcast_ref::<Self>() {
            return *reason;
        }
        if !matches!(stage, Stage::Launcher | Stage::Startup)
            && let Some(io) = error.downcast_ref::<std::io::Error>()
        {
            use std::io::ErrorKind::*;
            if matches!(
                io.kind(),
                UnexpectedEof | BrokenPipe | ConnectionReset | ConnectionAborted | NotConnected
            ) || (cfg!(windows) && matches!(io.raw_os_error(), Some(232 | 233)))
            {
                return Self::Disconnect;
            }
        }
        match stage {
            Stage::Launcher => Self::Launcher,
            Stage::Startup => Self::Startup,
            Stage::Initialization => Self::Initialization,
            Stage::Session => Self::Session,
            Stage::Approval => Self::Approval,
            Stage::Listing => Self::Listing,
            Stage::Shutdown => Self::Shutdown,
        }
    }
}

pub(crate) fn empty_catalog_error(error: &anyhow::Error) -> bool {
    error.downcast_ref::<Failure>() == Some(&Failure::Empty)
}

async fn initialize_probe<R: tokio::io::AsyncBufRead + Unpin, W: tokio::io::AsyncWrite + Unpin>(
    rpc: &mut Connection<R, W>,
    stage: &mut Stage,
) -> Result<Compatibility> {
    *stage = Stage::Initialization;
    let init = rpc
        .call(
            "initialize",
            json!({
                "clientInfo":{"name":"forgra","version":env!("CARGO_PKG_VERSION")},
                "capabilities":{"userInputDialogs":false}
            }),
        )
        .await
        .context("MSP initialization failed")?;
    let compatibility = validate_host(&init, "ephemeral")?;
    rpc.initialized()
        .await
        .context("MSP initialization failed")?;
    Ok(compatibility)
}

async fn usage_probe<R: tokio::io::AsyncBufRead + Unpin, W: tokio::io::AsyncWrite + Unpin>(
    mut rpc: Connection<R, W>,
    _root: &Path,
    stage: &mut Stage,
) -> Result<Value> {
    initialize_probe(&mut rpc, stage).await?;
    let result = rpc.call_without_params("usage/read").await?;
    *stage = Stage::Shutdown;
    rpc.finish().await?;
    Ok(result)
}

async fn discover<R: tokio::io::AsyncBufRead + Unpin, W: tokio::io::AsyncWrite + Unpin>(
    mut rpc: Connection<R, W>,
    root: &Path,
    stage: &mut Stage,
) -> Result<(Option<HarnessCatalogEntry>, Compatibility)> {
    let compatibility = initialize_probe(&mut rpc, stage).await?;
    *stage = Stage::Session;
    let start = rpc
        .call(
            "session/start",
            json!({
                "workspaceRoot":root,
                "commandId":Uuid::now_v7(),
                "approvalMode":"promptUnmatched"
            }),
        )
        .await
        .context("Muse discovery session failed")?;
    let session = &start["session"];
    let id = session["sessionId"]
        .as_str()
        .filter(|id| !id.trim().is_empty())
        .context("missing Muse session identity")?;
    ensure!(
        session["workspaceRoot"].as_str().map(Path::new) == Some(root)
            && session["status"] == "idle"
            && session.get("activeTurnId") == Some(&Value::Null)
            && session.get("forkedFrom") == Some(&Value::Null)
            && session["turnCount"] == 0
            && start["viewCursor"]
                .as_str()
                .is_some_and(|s| !s.trim().is_empty()),
        "unexpected Muse workspace or session state"
    );
    *stage = Stage::Approval;
    let command = Uuid::now_v7().to_string();
    let result = rpc
        .call(
            "session/setApprovalMode",
            json!({"commandId":command,"sessionId":id,"mode":"promptUnmatched"}),
        )
        .await
        .context("Muse approval configuration failed")?;
    verify_approval(session, &result, &command)?;
    *stage = Stage::Listing;
    let catalog = rpc
        .call("model/list", json!({"sessionId":id}))
        .await
        .context("Muse model discovery failed")?;
    // Even an empty provider response must pass shutdown checks before retry.
    let entry = match parse_catalog(&catalog, session) {
        Ok(entry) => Some(entry),
        Err(e) if e.downcast_ref::<Failure>() == Some(&Failure::Empty) => None,
        Err(e) => return Err(e),
    };
    *stage = Stage::Shutdown;
    rpc.finish().await?;
    Ok((entry, compatibility))
}

fn parse_catalog(catalog: &Value, session: &Value) -> Result<HarnessCatalogEntry> {
    let models = catalog["models"]
        .as_array()
        .context("invalid Muse catalog")?;
    let mut ids = std::collections::HashSet::new();
    ensure!(
        catalog["source"] == "providerCatalog"
            && catalog["providerId"]
                .as_str()
                .is_some_and(|s| !s.trim().is_empty())
            && catalog["providerId"] == session["providerId"]
            && (catalog["profileId"].is_null()
                || catalog["profileId"]
                    .as_str()
                    .is_some_and(|s| !s.trim().is_empty()))
            && session
                .get("profileId")
                .is_none_or(|id| id == &catalog["profileId"])
            && models
                .iter()
                .all(|m| m["providerId"] == catalog["providerId"]
                    && m.get("profileId") == catalog.get("profileId")
                    && m["modelId"]
                        .as_str()
                        .is_some_and(|s| !s.trim().is_empty() && ids.insert(s))),
        "inconsistent Muse provider catalog"
    );
    if models.is_empty() {
        return Err(Failure::Empty.into());
    }
    let mut result = HarnessCatalogEntry::default();
    for row in models {
        let mut model = HarnessModel::plain(run::string(row, "modelId")?);
        model.display = row["displayLabel"].as_str().map(str::to_owned);
        model.context_window_tokens = row["contextLimit"].as_u64();
        match row.get("variants") {
            None => {}
            Some(v) if v == "unknown" => {}
            Some(v) => {
                model.efforts = serde_json::from_value(v.clone())
                    .map_err(|_| anyhow::anyhow!("Invalid Muse effort list"))?;
                let mut seen = std::collections::HashSet::new();
                ensure!(
                    model
                        .efforts
                        .iter()
                        .all(|e| !e.trim().is_empty() && seen.insert(e)),
                    "Invalid Muse effort"
                );
                result.discovered_effort_models.insert(model.value.clone());
            }
        }
        if let Some(e) = row.get("defaultReasoningEffort") {
            ensure!(
                model.efforts.iter().any(|s| s == e),
                "Unadvertised Muse default effort"
            );
            model.default_effort = e.as_str().map(str::to_owned);
        }
        result.models.push(model);
    }
    Ok(result)
}

fn verify_approval(session: &Value, result: &Value, command: &str) -> Result<()> {
    let effective = &result["effectiveMode"];
    // A no-op retains the startup state, including its null command ID.
    let applied = match result["applyOutcome"].as_str() {
        Some("completed") => {
            effective["source"] == "approvalReconfigure" && effective["lastCommandId"] == command
        }
        Some("noop") => {
            effective["source"] == "startup"
                && effective.get("lastCommandId") == Some(&Value::Null)
                && session["approvalMode"]["mode"] == "promptUnmatched"
        }
        _ => false,
    };
    ensure!(
        result["commandId"] == command
            && result["status"] == "accepted"
            && effective["mode"] == "promptUnmatched"
            && applied,
        "Muse conservative approval mode unconfirmed"
    );
    Ok(())
}

async fn probe(
    exe: &Path,
    root: &Path,
    stage: &mut Stage,
) -> Result<(HarnessCatalogEntry, Compatibility)> {
    let (entry, compatibility) = restricted_probe(exe, root, stage, discover).await?;
    if entry.is_none() {
        *stage = Stage::Listing;
    }
    Ok((entry.context(Failure::Empty)?, compatibility))
}

enum HostKind<'a> {
    Probe,
    Fork,
    Execution(&'a crate::muse_trust::Policy),
}

fn serve_command(exe: &Path, host: HostKind<'_>) -> tokio::process::Command {
    let mut cmd = muse_command(exe);
    cmd.args(["serve", "--disable-sandbox"]);
    let (write, shell, trusted) = match host {
        HostKind::Probe => {
            cmd.arg("--no-session-log");
            (false, false, false)
        }
        HostKind::Fork => (false, false, false),
        HostKind::Execution(policy) => (policy.write, policy.shell, policy.trusted),
    };
    if !write {
        cmd.arg("--disable-write");
    }
    if !shell {
        cmd.arg("--disable-shell");
    }
    if trusted {
        cmd.arg("--trust-workspace");
    }
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    configure_async_process_group(&mut cmd, ProcessTermination::ProcessTree);
    cmd
}

type ProbeConnection =
    Connection<BufReader<tokio::process::ChildStdout>, tokio::process::ChildStdin>;

async fn restricted_probe<T>(
    exe: &Path,
    root: &Path,
    stage: &mut Stage,
    operation: impl AsyncFnOnce(ProbeConnection, &Path, &mut Stage) -> Result<T>,
) -> Result<T> {
    let mut cmd = serve_command(exe, HostKind::Probe);
    cmd.current_dir(root);
    let mut child = cmd.spawn().context("Muse launcher failed")?;
    let mut tree =
        AsyncProcessTree::attach(&child, "Muse discovery", ProcessTermination::ProcessTree);
    let mut stderr = child.stderr.take().unwrap();
    let reader = BufReader::new(child.stdout.take().unwrap());
    let writer = child.stdin.take().unwrap();
    let check = async {
        let entry = operation(Connection::new(reader, writer), root, stage).await?;
        ensure!(
            child
                .wait()
                .await
                .context("Muse shutdown failed")?
                .success(),
            "Muse host exited unsuccessfully"
        );
        Ok(entry)
    };
    let drain = async {
        tokio::io::copy(&mut stderr, &mut tokio::io::sink())
            .await
            .context("Muse diagnostics pipe failed")?;
        Ok(())
    };
    let failure = match timeout(DOCTOR_PROBE_TIMEOUT, async {
        tokio::try_join!(check, drain)
    })
    .await
    {
        Ok(Ok((entry, ()))) => {
            tree.root_exited().context(Failure::Cleanup)?;
            return Ok(entry);
        }
        Ok(Err(error)) => error,
        Err(_) => Failure::Timeout.into(),
    };
    let terminated = tree.terminate(&mut child, "Muse discovery");
    let reaped = timeout(Duration::from_secs(1), child.wait()).await;
    terminated.context(Failure::Cleanup)?;
    reaped
        .context(Failure::Cleanup)?
        .context(Failure::Cleanup)?;
    Err(failure)
}

fn log_failure(
    attempt: u8,
    stage: Stage,
    started: tokio::time::Instant,
    reason: Failure,
    retry: bool,
) {
    tracing::warn!(
        attempt,
        ?stage,
        elapsed_ms = started.elapsed().as_millis() as u64,
        category = ?reason,
        retry,
        "Muse discovery failed"
    );
}

async fn retry_catalog(
    mut run: impl AsyncFnMut(&mut Stage, &Path) -> Result<HarnessCatalogEntry>,
) -> Result<HarnessCatalogEntry> {
    let mut attempt = 1;
    loop {
        let started = tokio::time::Instant::now();
        let mut stage = Stage::Startup;
        let result = match tempfile::tempdir() {
            Ok(dir) => run(&mut stage, dir.path()).await,
            Err(error) => Err(error.into()),
        };
        let error = match result {
            Ok(entry) => return Ok(entry),
            Err(error) => error,
        };
        let reason = Failure::classify(stage, &error);
        let retry = attempt == 1
            && matches!(
                reason,
                Failure::Timeout | Failure::Disconnect | Failure::Empty
            );
        log_failure(attempt, stage, started, reason, retry);
        if !retry {
            return Err(reason.into());
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
        attempt += 1;
    }
}

pub(crate) async fn catalog() -> Result<HarnessCatalogEntry> {
    retry_catalog(async |stage, root| {
        *stage = Stage::Launcher;
        let exe = resolve_muse()?;
        *stage = Stage::Startup;
        probe(&exe, root, stage).await.map(|(entry, _)| entry)
    })
    .await
}

pub(crate) async fn diagnose(detected: HarnessCapability) -> HarnessCapability {
    let mut report = HarnessCapability {
        name: "muse".into(),
        path: detected.path,
        available: false,
        version: detected.version,
        auth: "unknown".into(),
        adapter: format!(
            "{} launcher unavailable",
            crate::workflows::types::HarnessKind::Muse.display_name()
        ),
    };
    let trust = std::env::current_dir()
        .ok()
        .and_then(|cwd| camino::Utf8PathBuf::from_path_buf(cwd).ok())
        .and_then(|path| crate::muse_trust::status(&path).ok());
    let grants = trust
        .as_ref()
        .map_or("repository grants unknown", |(info, _)| info);
    let posture = format!(
        "Muse OS sandbox disabled (--disable-sandbox). {} {grants}.",
        crate::muse_trust::SHELL_WARNING
    );
    let started = tokio::time::Instant::now();
    let Ok(exe) = resolve_muse() else {
        log_failure(1, Stage::Launcher, started, Failure::Launcher, false);
        report.path = None;
        report.version = None;
        report.adapter.push_str(&format!(". {posture}"));
        return report;
    };
    report.path = Some(exe.display().to_string());
    let Ok(dir) = tempfile::tempdir() else {
        log_failure(1, Stage::Startup, started, Failure::Startup, false);
        report.adapter = format!("cannot isolate Muse discovery. {posture}");
        return report;
    };
    let root = dir.path();
    let mut stage = Stage::Startup;
    let started = tokio::time::Instant::now();
    match probe(&exe, root, &mut stage).await {
        Ok((entry, compatibility)) => {
            let n = entry.models.len();
            let allowance = usage::reading(&exe, root).await;
            report.auth = if allowance.is_some() {
                "Current subscription verified, inference access unverified"
            } else {
                "unknown (no current Muse subscription evidence)"
            }
            .into();
            report.available =
                allowance.is_some() && trust.as_ref().is_some_and(|(_, ready)| *ready);
            report.adapter = format!(
                "MSP v1 epoch 2, conservative mode verified, {n} provider models. {posture} {}",
                allowance
                    .map(|a| a.label(usage::now()))
                    .unwrap_or_else(|| "No current allowance".into())
            );
            if compatibility == Compatibility::Unseen {
                report.adapter.push_str(
                    ". Previously unseen MSP fingerprint accepted under schema v1, epoch 2.",
                );
            }
        }
        Err(e) => {
            let reason = Failure::classify(stage, &e);
            log_failure(1, stage, started, reason, false);
            report.adapter = format!("{reason} {posture}");
        }
    }
    report
}

#[cfg(test)]
mod tests {
    use super::*;

    use fixture::echo_reply;

    #[tokio::test(start_paused = true)]
    async fn muse_retry_is_bounded_and_uses_new_workspaces() {
        for reason in [Failure::Timeout, Failure::Disconnect, Failure::Empty] {
            let mut roots = Vec::new();
            let started = tokio::time::Instant::now();
            let result = retry_catalog(async |_, root| {
                roots.push(root.to_owned());
                if roots.len() == 1 {
                    return Err(reason.into());
                }
                assert!(!roots[0].exists());
                parse_catalog(&echo_reply(5)["result"], &json!({"providerId":"meta"}))
            })
            .await
            .unwrap();
            assert!(!result.models.is_empty());
            assert_eq!(roots.len(), 2);
            assert_ne!(roots[0], roots[1]);
            assert_eq!(started.elapsed(), Duration::from_millis(100));
        }
    }

    #[tokio::test(start_paused = true)]
    async fn muse_diagnostics_only_log_safe_attempt_fields() {
        let output = tempfile::NamedTempFile::new().unwrap();
        let subscriber = tracing_subscriber::fmt()
            .without_time()
            .with_ansi(false)
            .with_writer(output.reopen().unwrap())
            .finish();
        let _guard = tracing::subscriber::set_default(subscriber);
        for invalid_second in [true, false] {
            let mut calls = 0;
            let error = retry_catalog(async |stage, _| {
                calls += 1;
                *stage = Stage::Listing;
                let mut catalog =
                    json!({"source":"providerCatalog","providerId":"meta","models":[]});
                if calls > 1 && invalid_second {
                    catalog["models"] =
                        json!([{"providerId":"meta","modelId":"a","variants":"secret"}]);
                }
                parse_catalog(&catalog, &json!({"providerId":"meta"}))
            })
            .await
            .unwrap_err();
            assert_eq!(calls, 2);
            let expected = if invalid_second {
                Failure::Listing
            } else {
                Failure::Empty
            };
            assert_eq!(error.downcast_ref::<Failure>(), Some(&expected));
        }
        let mut calls = 0;
        retry_catalog(async |stage, _| {
            calls += 1;
            *stage = Stage::Listing;
            parse_catalog(
                &json!({"source":"providerCatalog","providerId":"secret","models":[]}),
                &json!({"providerId":"meta"}),
            )
        })
        .await
        .unwrap_err();
        assert_eq!(calls, 1);
        let error = retry_catalog(async |stage, root| {
            let frame = b"{\"jsonrpc\":\"2.0\",\"id\":1,\"error\":{\"message\":\"secret\"}}\n";
            let rpc = Connection::new(BufReader::new(&frame[..]), tokio::io::sink());
            discover(rpc, root, stage).await?.0.context(Failure::Empty)
        })
        .await
        .unwrap_err();
        assert_eq!(
            error.downcast_ref::<Failure>(),
            Some(&Failure::Initialization)
        );
        assert!(!error.to_string().contains("secret"));
        let log = std::fs::read_to_string(output.path()).unwrap();
        assert_eq!(log.matches("Muse discovery failed").count(), 6, "{log}");
        assert_eq!(log.matches("retry=true").count(), 2);
        assert!(log.contains("stage=Listing") && log.contains("category=Empty"));
        assert!(!log.contains("secret"));
    }

    #[test]
    fn muse_catalog_distinguishes_empty_unknown_and_ordered_efforts() {
        let mut catalog = echo_reply(5)["result"].clone();
        let session = json!({"providerId":"meta"});
        catalog["models"][0]["variants"] = json!(["low", "high"]);
        catalog["models"][1]["variants"] = json!([]);
        let entry = parse_catalog(&catalog, &session).unwrap();
        let efforts = |i: usize| {
            entry.model_efforts(
                crate::workflows::types::HarnessKind::Muse,
                &entry.models[i].value,
            )
        };
        assert_eq!(efforts(0).unwrap(), ["low", "high"]);
        assert_eq!(efforts(1), Some(vec![]));
        assert_eq!(efforts(2), None);
        assert_eq!(entry.models[0].input_modalities, None);
        catalog["models"][0]["variants"] = json!(["low", "low"]);
        assert!(parse_catalog(&catalog, &session).is_err());
        assert!(parse_catalog(&catalog, &json!({"providerId":"echo"})).is_err());
    }

    #[test]
    fn muse_only_accepts_verified_discovery_contract() {
        let snapshot: Value =
            serde_json::from_str(include_str!("../tests/fixtures/muse_schema.json")).unwrap();
        let mut init = echo_reply(1)["result"].clone();
        assert_eq!(init["schema"], snapshot["schema"]);
        for durability in ["ephemeral", "durable"] {
            init["sessionDurability"] = json!(durability);
            for known in KNOWN_FINGERPRINTS {
                for digest in [known[7..].to_owned(), known[7..].to_uppercase()] {
                    init["schema"]["fingerprint"] = json!(format!("sha256:{digest}"));
                    assert_eq!(
                        validate_host(&init, durability).unwrap(),
                        Compatibility::Known
                    );
                }
            }
            init["schema"]["fingerprint"] = json!(fixture::FUTURE);
            for availability in ["available", "unavailable"] {
                init["sandboxAvailability"] = json!(availability);
                assert_eq!(
                    validate_host(&init, durability).unwrap(),
                    Compatibility::Unseen
                );
            }
        }
    }

    #[test]
    fn muse_rejects_invalid_host_fields() {
        let mut init = echo_reply(1)["result"].clone();
        init["schema"]["experimentalFingerprint"] = json!(KNOWN_FINGERPRINTS[0]);
        for (parent, key, invalid, reason) in [
            ("/serverInfo", "name", json!("secret"), Failure::Identity),
            ("/schema", "version", json!(2), Failure::Version),
            ("/schema", "compatibilityEpoch", json!(3), Failure::Epoch),
            (
                "/schema",
                "fingerprint",
                json!("secret"),
                Failure::Fingerprint,
            ),
            (
                "",
                "sandboxAvailability",
                json!("unknown"),
                Failure::Sandbox,
            ),
            ("", "experimentalApi", json!(true), Failure::Experimental),
            (
                "",
                "grantedCapabilities",
                json!(["secret"]),
                Failure::Capabilities,
            ),
            (
                "",
                "sessionDurability",
                json!("ephemeral"),
                Failure::Durability,
            ),
        ] {
            for value in [None, Some(Value::Null), Some(json!({})), Some(invalid)] {
                let mut changed = init.clone();
                let fields = changed
                    .pointer_mut(parent)
                    .unwrap()
                    .as_object_mut()
                    .unwrap();
                fields.remove(key);
                if let Some(v) = value {
                    fields.insert(key.into(), v);
                }
                let error = validate_host(&changed, "durable").unwrap_err();
                assert_eq!(Failure::classify(Stage::Initialization, &error), reason);
                assert!(!error.to_string().contains("secret"));
            }
        }
        let hex = "a".repeat(64);
        for bad in [
            hex.clone(),
            format!("SHA256:{hex}"),
            format!("sha512:{hex}"),
            format!("sha256:{}", &hex[1..]),
            format!("sha256:{hex}0"),
            format!("sha256: {}", &hex[1..]),
            format!("sha256:g{}", &hex[1..]),
        ] {
            init["schema"]["fingerprint"] = json!(bad);
            let err = validate_host(&init, "durable").unwrap_err();
            assert_eq!(err.downcast_ref::<Failure>(), Some(&Failure::Fingerprint));
        }
    }

    #[tokio::test]
    async fn muse_invalid_host_stops_discovery_without_retry() {
        let mut sent = Vec::new();
        let mut init = echo_reply(1);
        init["result"]["schema"]["fingerprint"] = json!("secret");
        let frame = format!("{init}\n");
        let error = retry_catalog(async |stage, root| {
            let rpc = Connection::new(BufReader::new(frame.as_bytes()), &mut sent);
            discover(rpc, root, stage).await?.0.context(Failure::Empty)
        })
        .await
        .unwrap_err();
        assert_eq!(error.to_string(), Failure::Fingerprint.to_string());
        let only: Value = serde_json::from_slice(&sent).unwrap();
        assert_eq!(only["method"], "initialize");
    }

    #[test]
    fn muse_approval_requires_correlated_change_or_matching_startup() {
        let mut session = echo_reply(2)["result"]["session"].clone();
        let mut result = echo_reply(3)["result"].clone();
        let command = result["commandId"].as_str().unwrap().to_owned();
        verify_approval(&session, &result, &command).unwrap();
        result["effectiveMode"]["lastCommandId"] = json!("stale");
        assert!(verify_approval(&session, &result, &command).is_err());
        result["applyOutcome"] = json!("noop");
        result["effectiveMode"] = json!({
            "mode":"promptUnmatched","source":"startup","lastCommandId":null
        });
        assert!(verify_approval(&session, &result, &command).is_err());
        session["approvalMode"] = result["effectiveMode"].clone();
        verify_approval(&session, &result, &command).unwrap();
    }

    #[tokio::test]
    async fn muse_usage_sessionless_exchange() {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
        let (input, mut write) = tokio::io::duplex(8192);
        let (read, output) = tokio::io::duplex(8192);
        let fake = async move {
            let mut lines = BufReader::new(read).lines();
            let mut init = echo_reply(1);
            init["result"]["schema"]["fingerprint"] = json!(fixture::FUTURE);
            init["result"]["sessionDurability"] = json!("ephemeral");
            for method in ["initialize", "initialized", "usage/read"] {
                let line = lines.next_line().await.unwrap().unwrap();
                let msg: Value = serde_json::from_str(&line).unwrap();
                assert_eq!(msg["method"], method);
                match method {
                    "initialize" => {
                        assert_eq!(msg["params"]["capabilities"]["userInputDialogs"], false);
                        write
                            .write_all(format!("{init}\n").as_bytes())
                            .await
                            .unwrap();
                    }
                    "usage/read" => {
                        assert!(msg.get("params").is_none());
                        assert_eq!(msg["id"], 2);
                        write
                            .write_all(include_bytes!("../tests/fixtures/muse_usage_read.json"))
                            .await
                            .unwrap();
                    }
                    _ => {}
                }
            }
            assert!(lines.next_line().await.unwrap().is_none());
        };
        let mut stage = Stage::Startup;
        timeout(Duration::from_secs(1), async {
            let (res, ()) = tokio::join!(
                usage_probe(
                    Connection::new(BufReader::new(input), output),
                    Path::new("."),
                    &mut stage
                ),
                fake
            );
            assert_eq!(res.unwrap(), json!({}));
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn muse_rejects_mismatched_approval_before_discovery() {
        for mismatch in [true, false] {
            let mut init = echo_reply(1);
            init["result"]["schema"]["fingerprint"] = json!(fixture::FUTURE);
            init["result"]["sessionDurability"] = json!("ephemeral");
            let mut session = echo_reply(2);
            // The recorded echo session advertised a Meta catalog.
            session["result"]["session"]["providerId"] = json!("meta");
            assert_eq!(
                session["result"]["session"]["approvalMode"]["mode"],
                "onRequest"
            );
            let (input, mut write) = tokio::io::duplex(8192);
            let (read, output) = tokio::io::duplex(8192);
            let fake = async move {
                use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
                let mut lines = BufReader::new(read).lines();
                let mut catalog = echo_reply(5);
                catalog["id"] = json!(4);
                for (method, mut reply) in [
                    ("initialize", init),
                    ("session/start", session),
                    ("session/setApprovalMode", echo_reply(3)),
                    ("model/list", catalog),
                ] {
                    if mismatch && method == "model/list" {
                        break;
                    }
                    let mut line = lines.next_line().await.unwrap().unwrap();
                    if method == "session/start" {
                        assert_eq!(
                            serde_json::from_str::<Value>(&line).unwrap()["method"],
                            "initialized"
                        );
                        line = lines.next_line().await.unwrap().unwrap();
                    }
                    let msg: Value = serde_json::from_str(&line).unwrap();
                    assert_eq!(msg["id"], reply["id"]);
                    assert_eq!(msg["method"], method);
                    if method == "initialize" {
                        assert_eq!(msg["params"]["capabilities"]["userInputDialogs"], false);
                    }
                    if method == "session/setApprovalMode" {
                        reply["result"]["commandId"] = msg["params"]["commandId"].clone();
                        reply["result"]["effectiveMode"]["lastCommandId"] =
                            msg["params"]["commandId"].clone();
                        if mismatch {
                            reply["result"]["effectiveMode"]["mode"] = json!("onRequest");
                        }
                    }
                    write
                        .write_all(format!("{reply}\n").as_bytes())
                        .await
                        .unwrap();
                }
                assert!(lines.next_line().await.unwrap().is_none());
            };
            let mut stage = Stage::Startup;
            let (res, ()) = tokio::join!(
                discover(
                    Connection::new(BufReader::new(input), output),
                    Path::new(r"C:\workspace"),
                    &mut stage
                ),
                fake
            );
            if !mismatch {
                let (catalog, compatibility) = res.unwrap();
                assert!(catalog.is_some());
                assert_eq!(compatibility, Compatibility::Unseen);
                continue;
            }
            assert_eq!(
                res.unwrap_err().to_string(),
                "Muse conservative approval mode unconfirmed"
            );
        }
    }
}
