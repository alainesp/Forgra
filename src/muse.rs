//! Native MSP discovery and dedicated execution hosts.
mod dialog;
mod events;
mod recovery;
mod run;
pub(crate) use recovery::Recovery;
pub(crate) use run::{Chat, consent, execute, fork};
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

// Only stable fingerprints observed with this discovery contract.
const COMPATIBLE: &[(u64, u64, &str)] = &[(
    1,
    2,
    "sha256:2d615f67fd3e1a6f809d70d6943e761a0cb8c39b54315ee7be869c13c6dc9529",
)];

// Verified for restricted probes on Windows 1.5.5-R11585.1.
const PROBE_FINGERPRINT: &str =
    "sha256:3021e84b1e324a9e5b68e24ad3434460aaee7c2c767f0bfe8fc862901f4b54d1";

fn validate(init: &Value) -> Result<()> {
    validate_host(init, "ephemeral")
}
fn validate_host(init: &Value, durability: &str) -> Result<()> {
    let schema = &init["schema"];
    let matches_schema = |version: u64, epoch: u64, hash: &str| {
        schema["version"] == version
            && schema["compatibilityEpoch"] == epoch
            && schema["fingerprint"] == hash
    };
    let compatible = COMPATIBLE
        .iter()
        .any(|&(version, epoch, hash)| matches_schema(version, epoch, hash));
    ensure!(
        init["serverInfo"]["name"] == "muse"
            && (compatible || durability == "ephemeral" && matches_schema(1, 2, PROBE_FINGERPRINT)),
        "unverified MSP schema or epoch"
    );
    ensure!(
        init["sandboxAvailability"] == "available",
        "Muse sandbox unavailable"
    );
    ensure!(
        init["experimentalApi"] == false
            && init["grantedCapabilities"] == json!([])
            && init["sessionDurability"] == durability,
        "unexpected MSP capabilities or durability"
    );
    Ok(())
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
    #[error("Muse timed out during model discovery.")]
    Timeout,
    #[error("Muse disconnected during model discovery.")]
    Disconnect,
    #[error("Muse returned no models.")]
    Empty,
    #[error("Muse launcher unavailable.")]
    Launcher,
    #[error("Muse discovery could not start.")]
    Startup,
    #[error("Muse initialization failed.")]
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
) -> Result<()> {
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
    validate(&init)?;
    rpc.initialized()
        .await
        .context("MSP initialization failed")?;
    Ok(())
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
) -> Result<Option<HarnessCatalogEntry>> {
    initialize_probe(&mut rpc, stage).await?;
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
    Ok(entry)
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

async fn probe(exe: &Path, root: &Path, stage: &mut Stage) -> Result<HarnessCatalogEntry> {
    let entry = restricted_probe(exe, root, stage, discover).await?;
    if entry.is_none() {
        *stage = Stage::Listing;
    }
    entry.context(Failure::Empty)
}

type ProbeConnection =
    Connection<BufReader<tokio::process::ChildStdout>, tokio::process::ChildStdin>;

async fn restricted_probe<T>(
    exe: &Path,
    root: &Path,
    stage: &mut Stage,
    operation: impl AsyncFnOnce(ProbeConnection, &Path, &mut Stage) -> Result<T>,
) -> Result<T> {
    let mut cmd = muse_command(exe);
    cmd.current_dir(root)
        .args([
            "serve",
            "--no-session-log",
            "--disable-write",
            "--disable-shell",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    configure_async_process_group(&mut cmd, ProcessTermination::ProcessTree);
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
        probe(&exe, root, stage).await
    })
    .await
}

pub(crate) async fn diagnose() -> HarnessCapability {
    let mut report = HarnessCapability {
        name: "muse".into(),
        path: None,
        available: false,
        version: None,
        auth: "unknown".into(),
        adapter: "Muse Code launcher unavailable".into(),
    };
    let started = tokio::time::Instant::now();
    let Ok(exe) = resolve_muse() else {
        log_failure(1, Stage::Launcher, started, Failure::Launcher, false);
        return report;
    };
    report.path = Some(exe.display().to_string());
    let Ok(dir) = tempfile::tempdir() else {
        log_failure(1, Stage::Startup, started, Failure::Startup, false);
        report.adapter = "cannot isolate Muse discovery".into();
        return report;
    };
    let root = dir.path();
    report.version = usage::version(&exe, root).await;
    let mut stage = Stage::Startup;
    let started = tokio::time::Instant::now();
    match probe(&exe, root, &mut stage).await {
        Ok(entry) => {
            let n = entry.models.len();
            let trust = std::env::current_dir()
                .ok()
                .and_then(|cwd| camino::Utf8PathBuf::from_path_buf(cwd).ok())
                .and_then(|path| crate::muse_trust::status(&path).ok());
            let allowance = usage::reading(&exe, root).await;
            report.auth = if allowance.is_some() {
                "Current subscription verified, inference access unverified"
            } else {
                "unknown (no current Muse subscription evidence)"
            }
            .into();
            report.available =
                allowance.is_some() && trust.as_ref().is_some_and(|(_, ready)| *ready);
            let grants = trust
                .map(|(info, _)| info)
                .unwrap_or_else(|| "repository grants unknown".into());
            report.adapter = format!(
                "MSP v1 epoch 2, sandbox available, conservative mode verified, {n} provider models. {grants}. {}",
                allowance
                    .map(|a| a.label(usage::now()))
                    .unwrap_or_else(|| "No current allowance".into())
            );
        }
        Err(e) => {
            let reason = Failure::classify(stage, &e);
            log_failure(1, stage, started, reason, false);
            report.adapter = reason.to_string();
        }
    }
    report
}

#[cfg(test)]
mod tests {
    use super::*;

    fn echo_reply(id: u64) -> Value {
        include_str!("../tests/fixtures/muse_echo.jsonl")
            .lines()
            .map(|s| serde_json::from_str::<Value>(s).unwrap())
            .find(|msg| msg["id"] == id && msg.get("result").is_some())
            .unwrap()
    }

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
            discover(rpc, root, stage).await?.context(Failure::Empty)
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
        // The echo capture uses a durable host. Doctor requires an ephemeral one.
        assert!(validate(&init).is_err());
        init["sessionDurability"] = json!("ephemeral");
        validate(&init).unwrap();
        for key in ["fingerprint", "compatibilityEpoch", "version"] {
            let mut changed = init.clone();
            changed["schema"][key] = Value::Null;
            assert!(validate(&changed).is_err());
        }
        init["schema"]["fingerprint"] = json!(PROBE_FINGERPRINT);
        validate(&init).unwrap();
        let mut durable = init.clone();
        durable["sessionDurability"] = json!("durable");
        assert!(validate_host(&durable, "durable").is_err());
        init["sandboxAvailability"] = json!("unavailable");
        assert!(validate(&init).is_err());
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
            init["result"]["sessionDurability"] = json!("ephemeral");
            for method in ["initialize", "initialized", "usage/read"] {
                let line = lines.next_line().await.unwrap().unwrap();
                let msg: Value = serde_json::from_str(&line).unwrap();
                assert_eq!(msg["method"], method);
                match method {
                    "initialize" => write
                        .write_all(format!("{init}\n").as_bytes())
                        .await
                        .unwrap(),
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
        let mut init = echo_reply(1);
        init["result"]["sessionDurability"] = json!("ephemeral");
        let session = echo_reply(2);
        assert_eq!(
            session["result"]["session"]["approvalMode"]["mode"],
            "onRequest"
        );
        let (client, host) = tokio::io::duplex(8192);
        let (input, output) = tokio::io::split(client);
        let (read, mut write) = tokio::io::split(host);
        let fake = async {
            use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
            let mut lines = BufReader::new(read).lines();
            for mut reply in [init, session, echo_reply(3)] {
                let mut line = lines.next_line().await.unwrap().unwrap();
                if reply["id"] == 2 {
                    assert_eq!(
                        serde_json::from_str::<Value>(&line).unwrap()["method"],
                        "initialized"
                    );
                    line = lines.next_line().await.unwrap().unwrap();
                }
                let msg: Value = serde_json::from_str(&line).unwrap();
                assert_eq!(msg["id"], reply["id"]);
                if reply["id"] == 3 {
                    assert_eq!(msg["method"], "session/setApprovalMode");
                    reply["result"]["commandId"] = msg["params"]["commandId"].clone();
                    reply["result"]["effectiveMode"]["lastCommandId"] =
                        msg["params"]["commandId"].clone();
                    reply["result"]["effectiveMode"]["mode"] = json!("onRequest");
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
        assert_eq!(
            res.unwrap_err().to_string(),
            "Muse conservative approval mode unconfirmed"
        );
    }
}
