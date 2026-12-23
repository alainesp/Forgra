//! Native MSP discovery and dedicated execution hosts.
mod dialog;
mod events;
mod recovery;
mod run;
pub(crate) use recovery::Recovery;
pub(crate) use run::{Chat, execute, fork};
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

fn validate(init: &Value) -> Result<()> {
    validate_host(init, "ephemeral")
}
fn validate_host(init: &Value, durability: &str) -> Result<()> {
    let schema = &init["schema"];
    ensure!(
        init["serverInfo"]["name"] == "muse"
            && COMPATIBLE
                .iter()
                .any(|&(version, epoch, hash)| schema["version"] == version
                    && schema["compatibilityEpoch"] == epoch
                    && schema["fingerprint"] == hash),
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

async fn discover<R: tokio::io::AsyncBufRead + Unpin, W: tokio::io::AsyncWrite + Unpin>(
    mut rpc: Connection<R, W>,
    root: &Path,
) -> Result<HarnessCatalogEntry> {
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
    let command = Uuid::now_v7().to_string();
    let result = rpc
        .call(
            "session/setApprovalMode",
            json!({"commandId":command,"sessionId":id,"mode":"promptUnmatched"}),
        )
        .await
        .context("Muse approval configuration failed")?;
    verify_approval(session, &result, &command)?;
    let catalog = rpc
        .call("model/list", json!({"sessionId":id}))
        .await
        .context("Muse model discovery failed")?;
    parse_catalog(&catalog, session)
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
            && (catalog["profileId"].is_null() || catalog["profileId"].is_string())
            && !models.is_empty()
            && models
                .iter()
                .all(|m| m["providerId"] == catalog["providerId"]
                    && m.get("profileId") == catalog.get("profileId")
                    && m["modelId"]
                        .as_str()
                        .is_some_and(|s| !s.trim().is_empty() && ids.insert(s))),
        "empty or inconsistent Muse provider catalog"
    );
    let mut result = HarnessCatalogEntry::default();
    for row in models {
        let mut model = HarnessModel::plain(run::string(row, "modelId")?);
        model.display = row["displayLabel"].as_str().map(str::to_owned);
        model.context_window_tokens = row["contextLimit"].as_u64();
        match row.get("variants") {
            None => {}
            Some(v) if v == "unknown" => {}
            Some(v) => {
                model.efforts =
                    serde_json::from_value(v.clone()).context("Invalid Muse effort list")?;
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

async fn probe(exe: &Path, root: &Path) -> Result<HarnessCatalogEntry> {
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
        let count = discover(Connection::new(reader, writer), root).await?;
        ensure!(
            child
                .wait()
                .await
                .context("Muse shutdown failed")?
                .success(),
            "Muse host exited unsuccessfully"
        );
        Ok(count)
    };
    let drain = async {
        tokio::io::copy(&mut stderr, &mut tokio::io::sink())
            .await
            .context("Muse diagnostics pipe failed")?;
        Ok(())
    };
    match timeout(DOCTOR_PROBE_TIMEOUT, async {
        tokio::try_join!(check, drain)
    })
    .await
    {
        Ok(Ok((count, ()))) => {
            tree.root_exited().context("Muse process cleanup failed")?;
            Ok(count)
        }
        failure => {
            let _ = tree.terminate(&mut child, "Muse discovery");
            let _ = timeout(Duration::from_secs(1), child.wait()).await;
            failure
                .context("Muse discovery timed out")?
                .map(|(count, ())| count)
        }
    }
}

pub(crate) async fn catalog() -> Result<HarnessCatalogEntry> {
    let dir = tempfile::tempdir()?;
    probe(&resolve_muse()?, dir.path()).await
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
    let Ok(exe) = resolve_muse() else {
        return report;
    };
    report.path = Some(exe.display().to_string());
    let Ok(dir) = tempfile::tempdir() else {
        report.adapter = "cannot isolate Muse discovery".into();
        return report;
    };
    let root = dir.path();
    report.version = usage::version(&exe, root).await;
    match probe(&exe, root).await {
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
        Err(e) => report.adapter = e.to_string(),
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
        let (res, ()) = tokio::join!(
            discover(
                Connection::new(BufReader::new(input), output),
                Path::new(r"C:\workspace")
            ),
            fake
        );
        assert_eq!(
            res.unwrap_err().to_string(),
            "Muse conservative approval mode unconfirmed"
        );
    }
}
