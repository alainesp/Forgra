use std::collections::BTreeMap;
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail, ensure};
use camino::Utf8Path;
use serde::{Deserialize, Deserializer, Serialize};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use crate::bounded_process::{ProcessOptions, ProcessTermination, run_async_command};
use crate::commands::{background_harness_command, resolve_command};
use crate::json_object::{JsonObject, deserialize_object};
use crate::workflows::types::HarnessKind;

const PROBE_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_INPUT_BYTES: usize = 1024 * 1024;

#[derive(Debug, Default, Deserialize, Serialize)]
pub(crate) struct Snapshot {
    #[serde(default, deserialize_with = "optional_model")]
    pub(crate) model: Option<Model>,
    pub(crate) quota: BTreeMap<String, Bucket>,
}

#[derive(Debug, Deserialize, Serialize)]
pub(crate) struct Model {
    pub(crate) id: Option<String>,
    pub(crate) display_name: Option<String>,
}

fn optional_model<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<Model>, D::Error> {
    Ok(Option::<JsonObject<Model>>::deserialize(deserializer)?.map(|JsonObject(model)| model))
}

#[derive(Debug, Deserialize, Serialize)]
pub(crate) struct Bucket {
    pub(crate) remaining_fraction: Option<f64>,
    pub(crate) remaining_amount: Option<f64>,
    #[serde(default, deserialize_with = "optional_reset")]
    reset_time: Option<String>,
    #[serde(default, deserialize_with = "optional_reset")]
    reset_in_seconds: Option<i64>,
    #[serde(default)]
    pub(crate) disabled: bool,
}

// An unusable reset hint should not discard the balance or the other hint.
fn optional_reset<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: serde::de::DeserializeOwned,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(T::deserialize(value).ok())
}

/// Map a requested Antigravity model name to its coarse quota group.
pub(crate) fn quota_group_for_model(model: &str) -> Option<&'static str> {
    let name = model.to_ascii_lowercase();
    let trimmed = name.trim();
    if trimmed.is_empty() || trimmed == "auto" {
        return None;
    }
    let words: Vec<&str> = name.split(|c: char| !c.is_ascii_alphanumeric()).collect();
    if words
        .iter()
        .any(|word| matches!(*word, "gemini" | "neon" | "carbon" | "hydrogen" | "argon"))
    {
        Some("gemini")
    } else if words.iter().any(|word| matches!(*word, "claude" | "gpt")) {
        Some("3p")
    } else {
        None
    }
}

impl Bucket {
    pub(crate) fn resets_at(&self, sampled_at: i64) -> Option<i64> {
        self.reset_time
            .as_deref()
            .and_then(|s| OffsetDateTime::parse(s, &Rfc3339).ok())
            .map(|time| time.unix_timestamp())
            .or_else(|| {
                let at = sampled_at.checked_add(self.reset_in_seconds.filter(|s| *s >= 0)?)?;
                OffsetDateTime::from_unix_timestamp(at).ok().map(|_| at)
            })
    }
}

#[derive(Deserialize)]
struct UsageResponse {
    status: String,
    #[serde(deserialize_with = "deserialize_object")]
    command: UsageCommand,
}

#[derive(Deserialize)]
struct UsageCommand {
    name: String,
    #[serde(deserialize_with = "deserialize_object")]
    data: UsageData,
}

#[derive(Deserialize)]
struct UsageData {
    #[serde(default, deserialize_with = "optional_model")]
    model: Option<Model>,
    groups: Vec<JsonObject<UsageGroup>>,
}

#[derive(Deserialize)]
struct UsageGroup {
    buckets: Vec<JsonObject<UsageBucket>>,
}

#[derive(Deserialize)]
struct UsageBucket {
    id: String,
    #[serde(flatten)]
    balance: Bucket,
}

pub(crate) fn parse_usage(input: &[u8]) -> Result<Snapshot> {
    ensure!(
        input.len() <= MAX_INPUT_BYTES,
        "Oversized agy usage response."
    );
    // Neither the full response nor a serde error quoting its fields belongs in the TUI.
    let JsonObject(response): JsonObject<UsageResponse> =
        serde_json::from_slice(input).map_err(|_| anyhow!("Invalid agy usage response."))?;
    ensure!(
        response.status == "SUCCESS" && response.command.name == "usage",
        "agy did not report successful usage."
    );
    let UsageData { model, groups } = response.command.data;
    let mut quota = BTreeMap::new();
    for JsonObject(group) in groups {
        for JsonObject(bucket) in group.buckets {
            insert_bucket(&mut quota, &bucket.id, bucket.balance)?;
        }
    }
    ensure!(!quota.is_empty(), "agy usage reported no quota buckets.");
    Ok(Snapshot { model, quota })
}

fn insert_bucket(quota: &mut BTreeMap<String, Bucket>, id: &str, balance: Bucket) -> Result<()> {
    let id = id.trim();
    ensure!(
        !id.is_empty() && !id.contains(char::is_control),
        "Invalid agy quota bucket ID."
    );
    ensure!(
        quota.insert(id.to_owned(), balance).is_none(),
        "Duplicate agy quota bucket ID."
    );
    Ok(())
}

pub(crate) async fn collect(
    launch_dir: &Utf8Path,
    shutdown: &CancellationToken,
) -> Result<Snapshot> {
    collect_until(launch_dir, shutdown, Instant::now() + PROBE_TIMEOUT).await
}

fn check_probe(shutdown: &CancellationToken, deadline: Instant) -> Result<()> {
    ensure!(!shutdown.is_cancelled(), "agy quota probe cancelled");
    ensure!(Instant::now() < deadline, "Timed out reading agy quotas.");
    Ok(())
}

async fn collect_until(
    launch_dir: &Utf8Path,
    shutdown: &CancellationToken,
    deadline: Instant,
) -> Result<Snapshot> {
    check_probe(shutdown, deadline)?;
    let agy = resolve_command("agy").context("Could not find agy.")?;
    let mut command = background_harness_command(HarnessKind::Antigravity, &agy);
    crate::repo_temp::apply_repo_temp_env_tokio(
        &mut command,
        Some(launch_dir),
        crate::repo_temp::RepoTempMode::CreateIfRepo,
    );
    command.args(["usage", "--json"]).current_dir(launch_dir);
    let options = ProcessOptions {
        deadline,
        timeout: PROBE_TIMEOUT,
        termination: ProcessTermination::ProcessTree,
    };
    check_probe(shutdown, deadline)?;
    let output = run_async_command(command, "agy usage", options, Some(shutdown)).await;
    check_probe(shutdown, deadline)?;
    let output = output.map_err(|_| anyhow!("Could not run agy usage."))?;
    if output.status.success() {
        let sample = parse_usage(&output.stdout)?;
        check_probe(shutdown, deadline)?;
        return Ok(sample);
    }

    let diagnostic = if output.stderr.trim_ascii().is_empty() {
        &output.stdout
    } else {
        &output.stderr
    };
    ensure!(diagnostic.len() <= MAX_INPUT_BYTES, "agy usage failed.");
    let diagnostic = String::from_utf8_lossy(diagnostic.trim_ascii());
    let reason = prompt_requirement(&diagnostic).unwrap_or_else(|| {
        if diagnostic.to_ascii_lowercase().contains("network") {
            "agy usage failed with a network error."
        } else {
            "agy usage failed."
        }
    });
    bail!("{reason}");
}

fn prompt_requirement(screen: &str) -> Option<&'static str> {
    let screen = screen.to_ascii_lowercase();
    if screen.contains("trust this")
        || screen.contains("trust the")
        || screen.contains("do you trust")
        || screen.contains("trust folder")
    {
        Some("agy requires workspace trust. Open agy from Forgra's launch directory to review it.")
    } else if [
        "sign in",
        "sign-in",
        "log in",
        "login with",
        "authenticate with",
        "authentication required",
        "authentication failed",
        "unauthenticated",
        "not logged in",
    ]
    .iter()
    .any(|s| screen.contains(s))
    {
        Some("agy requires sign-in. Open agy in Forgra's launch directory to sign in.")
    } else {
        None
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::fs;

    use serde_json::{Value, json};

    use super::*;

    use std::path::PathBuf;
    const USAGE: &[u8] = include_bytes!("../tests/fixtures/agy_usage.json");

    #[test]
    fn quota_group_maps_gemini_family_and_third_party_models() {
        for model in [
            "Gemini",
            "gemini-2.5-pro",
            "Neon",
            "Gemini 4 Carbon (High)",
            "Hydrogen",
            "Argon",
            "orchestrator (Argon)",
        ] {
            assert_eq!(quota_group_for_model(model), Some("gemini"), "{model}");
        }
        for model in ["Claude Sonnet", "claude-opus-4", "GPT-5", "gpt-mini"] {
            assert_eq!(quota_group_for_model(model), Some("3p"), "{model}");
        }
        for model in ["", "   ", "auto", "Auto", "unknown-model", "orch"] {
            assert_eq!(quota_group_for_model(model), None, "{model}");
        }
    }

    #[test]
    fn usage_1_5_30_keeps_only_reported_buckets_with_no_model_or_argon() {
        let mut response: Value = serde_json::from_slice(USAGE).unwrap();
        response["account"] = json!({"email":"private@example.com"});
        let sample = parse_usage(&serde_json::to_vec(&response).unwrap()).unwrap();
        assert!(sample.model.is_none());
        assert_eq!(sample.quota.len(), 4);
        assert_eq!(sample.quota["gemini-5h"].remaining_fraction, Some(0.82));
        assert_eq!(sample.quota["3p-weekly"].remaining_fraction, Some(0.39));
        assert_eq!(
            sample.quota["gemini-weekly"].resets_at(0),
            Some(time::macros::datetime!(2099-12-31 16:00 UTC).unix_timestamp())
        );
        let retained = serde_json::to_string(&sample).unwrap();
        for unrelated in [
            "private",
            "probe-conversation",
            "Gemini Models",
            "description",
        ] {
            assert!(!retained.contains(unrelated));
        }
        let mut padded = USAGE.to_vec();
        padded.resize(MAX_INPUT_BYTES, b' ');
        assert!(parse_usage(&padded).is_ok());
        padded.push(b' ');
        assert!(parse_usage(&padded).is_err());
    }

    #[test]
    fn usage_rejects_failed_empty_or_partially_invalid_samples_without_echoing_input() {
        for input in [b"".as_slice(), b"{}", b"not json"] {
            assert!(parse_usage(input).is_err());
        }
        let valid: Value = serde_json::from_slice(USAGE).unwrap();
        for (pointer, invalid) in [
            ("/status", json!("ERROR")),
            ("/command/name", json!("models")),
            ("/command/data/groups", json!([])),
            ("/command/data/groups", json!([{"buckets":[]}])),
            ("/command/data/groups/1", json!({})),
            ("/command/data/groups/1/buckets", json!({})),
            ("/command/data/groups/1/buckets/0", json!(null)),
            ("/command/data/groups/1/buckets/0", json!([])),
            ("/command/data/groups/1/buckets/0", json!({})),
            ("/command/data/groups/1/buckets/0/id", json!(" \t ")),
            ("/command/data/groups/1/buckets/0/id", json!("gemini-5h")),
            ("/command/data/groups/1/buckets/0/id", json!("3p-5h")),
            (
                "/command/data/groups/1/buckets/0/remaining_fraction",
                json!("private@example.com"),
            ),
        ] {
            let mut response = valid.clone();
            *response.pointer_mut(pointer).unwrap() = invalid;
            let error = parse_usage(&serde_json::to_vec(&response).unwrap()).unwrap_err();
            assert!(!format!("{error:#}").contains("private"), "{pointer}");
        }
    }

    #[test]
    fn usage_rejects_positional_arrays_in_place_of_objects() {
        let mut valid: Value = serde_json::from_slice(USAGE).unwrap();
        valid["command"]["data"]["model"] = json!({"id":"Gemini"});
        assert!(parse_usage(&serde_json::to_vec(&valid).unwrap()).is_ok());
        let command = &valid["command"];
        let data = &command["data"];
        let groups = &data["groups"];
        for (pointer, array) in [
            ("/command/data/groups/1", json!([groups[1]["buckets"]])),
            ("/command/data/groups/1/buckets/0", json!(["3p-weekly", 1])),
            ("/command/data/model", json!(["Gemini", null])),
            ("/command/data", json!([null, groups])),
            ("/command", json!(["usage", data])),
            ("", json!(["SUCCESS", command])),
        ] {
            let mut response = valid.clone();
            *response.pointer_mut(pointer).unwrap() = array;
            assert!(
                parse_usage(&serde_json::to_vec(&response).unwrap()).is_err(),
                "accepted positional array at {pointer}"
            );
        }
    }

    pub(crate) fn fake_quota_record(test: &str) -> Option<PathBuf> {
        crate::test_support::fake_harness_record(test, "agy", "agy-quota")
    }

    #[tokio::test]
    async fn usage_shutdown_and_timeout_reap_the_tree_without_retry() {
        let Some(record) = fake_quota_record(
            "antigravity_limits::tests::usage_shutdown_and_timeout_reap_the_tree_without_retry",
        ) else {
            return;
        };
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let shutdown = CancellationToken::new();
        fs::write(record.with_extension("scenario"), "hang").unwrap();
        let expired = collect_until(&root, &shutdown, Instant::now()).await;
        assert!(expired.is_err());
        assert!(!record.exists());
        for cancel in [false, true] {
            fs::write(&record, []).unwrap();
            let ready = record.with_extension("ready");
            let interrupt_when_running = async {
                tokio::time::timeout(Duration::from_secs(10), async {
                    while !ready.exists() {
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                })
                .await
                .expect("quota child did not acquire its lock");
                if cancel {
                    shutdown.cancel();
                } else {
                    // Expire the probe only once the descendant is running.
                    tokio::time::pause();
                    tokio::time::advance(PROBE_TIMEOUT).await;
                    tokio::time::resume();
                }
            };
            let (result, ()) = tokio::join!(collect(&root, &shutdown), interrupt_when_running);
            let error = result.unwrap_err().to_string();
            let expected = if cancel { "cancelled" } else { "Timed out" };
            assert!(error.contains(expected), "{error}");
            #[cfg(windows)]
            crate::test_support::assert_hidden_consoles(&record, &["usage", "quota-child"]);
            fs::remove_file(ready).unwrap();
            let file = fs::File::open(record.with_extension("lock")).unwrap();
            file.try_lock().expect("quota descendant still running");
            assert!(!fs::read_to_string(&record).unwrap().contains("--settings"));
        }
        let before = fs::read(&record).unwrap();
        assert!(collect(&root, &shutdown).await.is_err());
        assert_eq!(fs::read(&record).unwrap(), before);
    }
}
