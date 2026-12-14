use std::collections::BTreeMap;
use std::env;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail, ensure};
use camino::Utf8Path;
use portable_pty::{CommandBuilder, PtySize, native_pty_system};
use serde::{Deserialize, Deserializer, Serialize};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use tokio::process::Command;
use tokio_util::sync::CancellationToken;

use crate::bounded_process::{
    ProcessOptions, ProcessTermination, PtyProcessTree, run_async_command,
};
use crate::harness_adapters::pty::HeadlessTerminalQueryHandler;
use crate::json_object::{JsonObject, deserialize_object};

const CALLBACK: &str = "FORGRA_AGY_CALLBACK";
const OUTPUT: &str = "FORGRA_AGY_QUOTA_OUTPUT";
const PROBE_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_INPUT_BYTES: usize = 1024 * 1024;

#[derive(Debug, Default, Deserialize, Serialize)]
pub(crate) struct Snapshot {
    #[serde(default, deserialize_with = "optional_model")]
    pub(crate) model: Option<Model>,
    #[serde(deserialize_with = "status_line_quota")]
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

fn parse_usage(input: &[u8]) -> Result<Snapshot> {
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

// The legacy status line uses bucket IDs as object keys. Check them before
// BTreeMap deserialization can silently overwrite a duplicate.
fn status_line_quota<'de, D>(deserializer: D) -> Result<BTreeMap<String, Bucket>, D::Error>
where
    D: Deserializer<'de>,
{
    struct Quota;

    impl<'de> serde::de::Visitor<'de> for Quota {
        type Value = BTreeMap<String, Bucket>;

        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("a map of agy quota buckets")
        }

        fn visit_map<A>(self, mut map: A) -> Result<Self::Value, A::Error>
        where
            A: serde::de::MapAccess<'de>,
        {
            let mut quota = BTreeMap::new();
            while let Some((id, JsonObject(balance))) =
                map.next_entry::<String, JsonObject<Bucket>>()?
            {
                insert_bucket(&mut quota, &id, balance).map_err(serde::de::Error::custom)?;
            }
            Ok(quota)
        }
    }

    deserializer.deserialize_map(Quota)
}

// The provider also supplies account, transcript and project data. Deserialize only the
// model and balances, and publish a complete sample atomically to the waiting probe.
pub(crate) fn status_line_callback() -> Result<()> {
    let output = env::var_os(OUTPUT).context("missing quota probe output path")?;
    capture_status_line(io::stdin().lock(), Path::new(&output))
}

fn capture_status_line(reader: impl Read, output: &Path) -> Result<()> {
    let mut input = Vec::new();
    reader
        .take(MAX_INPUT_BYTES as u64 + 1)
        .read_to_end(&mut input)?;
    ensure!(input.len() <= MAX_INPUT_BYTES, "oversized status line");
    let JsonObject(snapshot): JsonObject<Snapshot> =
        serde_json::from_slice(&input).map_err(|_| anyhow!("Invalid agy status line."))?;
    if !snapshot.quota.is_empty() {
        crate::artifacts::write_json(output, &snapshot)?;
    }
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
    let agy = crate::commands::resolve_command("agy").context("Could not find agy.")?;
    let mut command = Command::new(&agy);
    command.args(["usage", "--json"]).current_dir(launch_dir);
    #[cfg(windows)]
    command.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
    let options = ProcessOptions {
        deadline: deadline.into(),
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

    // Only a CLI diagnostic rejecting this exact command or flag warrants a PTY.
    // Never search a conversation, a help listing or a provider error for keywords.
    let diagnostic = if output.stderr.trim_ascii().is_empty() {
        &output.stdout
    } else {
        &output.stderr
    };
    ensure!(diagnostic.len() <= MAX_INPUT_BYTES, "agy usage failed.");
    let diagnostic = String::from_utf8_lossy(diagnostic.trim_ascii());
    if !unsupported_usage(&diagnostic) {
        let reason = prompt_requirement(&diagnostic).unwrap_or_else(|| {
            if diagnostic.to_ascii_lowercase().contains("network") {
                "agy usage failed with a network error."
            } else {
                "agy usage failed."
            }
        });
        bail!("{reason}");
    }
    check_probe(shutdown, deadline)?;
    let launch_dir = launch_dir.to_owned();
    let shutdown = shutdown.clone();
    tokio::task::spawn_blocking(move || collect_status_line(agy, &launch_dir, &shutdown, deadline))
        .await
        .context("Could not run the agy status-line probe.")?
}

fn unsupported_usage(diagnostic: &str) -> bool {
    static UNSUPPORTED: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(
            r#"(?ix)^(?:agy:\s*)?(?:error:\s*)?(?:
                (?:unknown|unrecognized|unsupported|no\ such)\s+(?:sub)?command:?\s+["'\x60]?usage
              | (?:(?:unknown|unrecognized|unsupported|no\ such|unexpected)\s+
                    (?:flag|option|arguments?)
                  |flag\ provided\ but\ not\ defined):?\s+["'\x60]?--?json
            )["'\x60]?[.,:;!?]?(?:\s|$)"#,
        )
        .expect("valid agy usage diagnostic pattern")
    });
    UNSUPPORTED.is_match(diagnostic.lines().next().unwrap_or_default())
}

fn collect_status_line(
    agy: PathBuf,
    launch_dir: &Utf8Path,
    shutdown: &CancellationToken,
    deadline: Instant,
) -> Result<Snapshot> {
    check_probe(shutdown, deadline)?;
    let scratch = tempfile::tempdir()?;
    let output = scratch.path().join("quota.json");
    let settings = scratch.path().join("settings.json");
    let exe = env::current_exe()?;
    // cmd expands the quoted path from the environment after agy has constructed its
    // command line. Embedding quotes in the settings string breaks paths on Windows.
    #[cfg(windows)]
    let (callback, script) = (
        format!("\"{}\"", exe.display()),
        "%FORGRA_AGY_CALLBACK% __agy-status-line",
    );
    #[cfg(not(windows))]
    let (callback, script) = (exe, r#""$FORGRA_AGY_CALLBACK" __agy-status-line"#);

    crate::artifacts::write_json(
        &settings,
        &serde_json::json!({
            "statusLine": {"type":"command", "enabled":true, "command":script}
        }),
    )?;
    let mut command = CommandBuilder::new(agy);
    command.arg("--settings");
    command.arg(settings);
    command.cwd(launch_dir);
    command.env(CALLBACK, callback);
    command.env(OUTPUT, &output);
    command.env("TERM", "xterm-256color");
    read_pty_snapshot(command, &output, deadline, shutdown)
}

fn read_pty_snapshot(
    command: CommandBuilder,
    output: &Path,
    deadline: Instant,
    shutdown: &CancellationToken,
) -> Result<Snapshot> {
    const LABEL: &str = "agy quota probe";
    check_probe(shutdown, deadline)?;
    let pair = native_pty_system().openpty(PtySize {
        rows: 32,
        cols: 120,
        pixel_width: 0,
        pixel_height: 0,
    })?;
    let mut reader = pair.master.try_clone_reader()?;
    let mut writer = pair.master.take_writer()?;
    check_probe(shutdown, deadline)?;
    let mut child = pair
        .slave
        .spawn_command(command)
        .context("starting agy quota probe")?;
    let mut tree = PtyProcessTree::attach(child.as_ref(), LABEL, ProcessTermination::ProcessTree);
    let mut killer = child.clone_killer();
    drop(pair.slave);
    let (tx, rx) = mpsc::sync_channel(4);
    thread::spawn(move || {
        let mut buf = [0; 4096];
        while let Ok(n) = reader.read(&mut buf) {
            if n == 0 || tx.send(buf[..n].to_vec()).is_err() {
                break;
            }
        }
    });
    let mut screen = vt100::Parser::new(32, 120, 0);
    let mut queries = HeadlessTerminalQueryHandler::default();
    let stopped = (|| loop {
        check_probe(shutdown, deadline)?;
        if output.exists() {
            break Ok(());
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        match rx.recv_timeout(remaining.min(Duration::from_millis(80))) {
            Ok(bytes) => {
                screen.process(&queries.handle_chunk(&bytes, &mut writer)?);
                if let Some(reason) = prompt_requirement(&screen.screen().contents()) {
                    bail!("{reason}");
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => bail!("agy exited before reporting quotas."),
        }
        if child.try_wait()?.is_some() {
            bail!("agy exited before reporting quotas.");
        }
    })();
    drop(rx);
    tree.terminate(killer.as_mut(), LABEL)?;
    child.wait()?;
    check_probe(shutdown, deadline)?;
    probe_result(output, shutdown, stopped)
}

// The callback can publish between the last poll and any terminal event.
// Resolve the race once, after the probe and its descendants have stopped.
fn probe_result(
    output: &Path,
    shutdown: &CancellationToken,
    stopped: Result<()>,
) -> Result<Snapshot> {
    ensure!(!shutdown.is_cancelled(), "agy quota probe cancelled");
    if !output.exists() {
        stopped?;
    }
    let JsonObject(sample): JsonObject<Snapshot> =
        crate::artifacts::read_json(output).context("Invalid agy status-line response.")?;
    ensure!(!sample.quota.is_empty(), "agy reported no quota buckets.");
    Ok(sample)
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

    const FAKE_SCENARIO: &str = "FORGRA_FAKE_AGY_SCENARIO";
    const USAGE: &[u8] = include_bytes!("../tests/fixtures/agy_usage.json");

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

    #[test]
    fn only_explicit_usage_or_json_rejections_allow_fallback() {
        for diagnostic in [
            "Error: unknown command \"usage\" for \"agy\"",
            "Error: unknown command 'usage'.",
            "Unknown subcommand: usage",
            "agy: unrecognized command 'usage'",
            "unsupported command: usage",
            "unknown flag: --json",
            "unknown flag: --json, see agy --help",
            "flag provided but not defined: -json.",
            "flag provided but not defined: -json",
            "flag provided but not defined: --json",
            "error: unexpected argument '--json' found",
            "unrecognized option '-json'",
            "no such option: --json",
        ] {
            assert!(unsupported_usage(diagnostic), "{diagnostic}");
        }
        for diagnostic in [
            "",
            "Usage: agy usage --json",
            "unknown command\nUsage: agy usage --json",
            "unknown command 'usage-stats'",
            "unknown command usage.list",
            "unknown command: models\nUsage: agy",
            "unknown flag --json-output",
            "unknown flag --json.extra",
            "unsupported flag: --other\nusage --json",
            "unknown --json",
            "usage failed: unknown command",
            "network error: unknown command usage",
            "authentication required\nunknown flag: --json",
        ] {
            assert!(!unsupported_usage(diagnostic), "{diagnostic}");
        }
    }

    // Re-run just this test with an isolated PATH. Never change the environment
    // of other tests or allow a live agy to supply the sample.
    pub(crate) fn fake_quota_record(test: &str) -> Option<PathBuf> {
        if env::var("FORGRA_FAKE_AGENT_MODE").as_deref() == Ok("agy-quota") {
            let record = PathBuf::from(env::var_os("FORGRA_FAKE_AGENT_RECORD").unwrap());
            let agy = crate::commands::resolve_command("agy").unwrap();
            assert_eq!(agy.parent(), record.parent());
            return Some(record);
        }
        let temp = tempfile::tempdir().unwrap();
        let agy = temp.path().join(format!("agy{}", env::consts::EXE_SUFFIX));
        fs::write(&agy, crate::test_support::fixtures::FAKE_HARNESS).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&agy, fs::Permissions::from_mode(0o755)).unwrap();
        }
        let mut paths = vec![temp.path().to_owned()];
        paths.extend(env::split_paths(&env::var_os("PATH").unwrap()));
        let output = std::process::Command::new(env::current_exe().unwrap())
            .args(["--exact", test])
            .env("PATH", env::join_paths(paths).unwrap())
            .env("FORGRA_FAKE_AGENT_MODE", "agy-quota")
            .env(
                "FORGRA_FAKE_AGENT_RECORD",
                temp.path().join("records.jsonl"),
            )
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains("1 passed"),
            "{stdout}\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
        None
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
            let result = if cancel {
                let cancel_when_running = async {
                    while !ready.exists() {
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                    shutdown.cancel();
                };
                tokio::time::timeout(Duration::from_secs(10), async {
                    tokio::join!(collect(&root, &shutdown), cancel_when_running).0
                })
                .await
                .unwrap()
            } else {
                let deadline = Instant::now() + Duration::from_secs(2);
                collect_until(&root, &shutdown, deadline).await
            };
            let error = result.unwrap_err().to_string();
            let expected = if cancel { "cancelled" } else { "Timed out" };
            assert!(error.contains(expected), "{error}");
            fs::remove_file(ready).unwrap();
            let file = fs::File::open(record.with_extension("lock")).unwrap();
            file.try_lock().expect("quota descendant still running");
            assert!(!fs::read_to_string(&record).unwrap().contains("--settings"));
        }
        let before = fs::read(&record).unwrap();
        assert!(collect(&root, &shutdown).await.is_err());
        assert_eq!(fs::read(&record).unwrap(), before);
    }

    #[tokio::test]
    async fn usage_and_pty_share_one_deadline() {
        let Some(record) =
            fake_quota_record("antigravity_limits::tests::usage_and_pty_share_one_deadline")
        else {
            return;
        };
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        fs::write(record.with_extension("scenario"), "slow-fallback").unwrap();
        let start = Instant::now();
        let result = collect_until(
            &root,
            &CancellationToken::new(),
            start + Duration::from_secs(2),
        )
        .await;
        assert!(result.unwrap_err().to_string().contains("Timed out"));
        assert!(start.elapsed() < Duration::from_millis(2800));
        let calls = fs::read_to_string(&record).unwrap();
        assert!(calls.contains("--json") && calls.contains("--settings"));
    }

    #[tokio::test]
    async fn usage_sanitizes_errors_and_only_rejections_start_a_pty() {
        let Some(record) = fake_quota_record(
            "antigravity_limits::tests::usage_sanitizes_errors_and_only_rejections_start_a_pty",
        ) else {
            return;
        };
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let shutdown = CancellationToken::new();
        for scenario in [
            "success",
            "authentication required",
            "network connection failed",
            "usage --json failed",
            "malformed",
            "empty",
            "unsupported",
            "flag",
            "success",
        ] {
            fs::write(&record, []).unwrap();
            fs::write(record.with_extension("scenario"), scenario).unwrap();
            let result = collect(&root, &shutdown).await;
            let calls: Vec<Value> = fs::read_to_string(&record)
                .unwrap()
                .lines()
                .map(|line| serde_json::from_str(line).unwrap())
                .collect();
            assert_eq!(calls[0]["args"], json!(["usage", "--json"]));
            if matches!(scenario, "unsupported" | "flag") {
                assert!(
                    result
                        .unwrap()
                        .quota
                        .contains_key("gemini-argon-wtu-weekly")
                );
                assert_eq!(calls.len(), 2);
                assert_eq!(calls[1]["args"][0], "--settings");
                assert!(!Path::new(calls[1]["args"][1].as_str().unwrap()).exists());
            } else {
                assert_eq!(calls.len(), 1, "{scenario}");
                if scenario == "success" {
                    assert_eq!(result.unwrap().quota.len(), 4);
                } else {
                    let error = result.unwrap_err();
                    assert!(!format!("{error:#}").contains("private"));
                    if scenario == "authentication required" {
                        assert!(error.to_string().contains("sign-in"));
                    }
                }
            }
        }
    }

    fn publish_sample(output: &Path) {
        capture_status_line(br#"{"email":"private@example.com","model":{"id":"Gemini","effort":"high"},"quota":{"gemini-weekly":{"remaining_fraction":0.5,"reset_in_seconds":120}}}"#.as_slice(), output).unwrap();
    }

    #[test]
    fn invalid_status_line_cannot_replace_a_published_sample() {
        let scratch = tempfile::tempdir().unwrap();
        let output = scratch.path().join("quota.json");
        publish_sample(&output);
        let original = fs::read(&output).unwrap();
        for input in [
            r#"{"quota":{"gemini-5h":{},"gemini-5h":{}}}"#,
            r#"{"quota":{"gemini-5h":{}," ":{}}}"#,
            r#"{"quota":{"gemini-5h":{},"3p-weekly":null}}"#,
            r#"{"quota":{"gemini-5h":{},"3p-weekly":[1,null]}}"#,
            r#"{"model":["Gemini",null],"quota":{"gemini-5h":{}}}"#,
            r#"[null,{"gemini-5h":{}}]"#,
        ] {
            assert!(capture_status_line(input.as_bytes(), &output).is_err());
            assert_eq!(fs::read(&output).unwrap(), original);
        }
        capture_status_line(br#"{"quota":{}}"#.as_slice(), &output).unwrap();
        assert_eq!(fs::read(&output).unwrap(), original);
    }

    #[test]
    fn publication_between_poll_and_terminal_failure_wins_except_on_shutdown() {
        let scratch = tempfile::tempdir().unwrap();
        let output = scratch.path().join("quota.json");
        let shutdown = CancellationToken::new();
        let stopped = || Err(anyhow::anyhow!("terminal stopped"));
        assert_eq!(
            probe_result(&output, &shutdown, stopped())
                .unwrap_err()
                .to_string(),
            "terminal stopped"
        );
        publish_sample(&output);
        let sample = probe_result(&output, &shutdown, stopped()).unwrap();
        assert_eq!(sample.quota["gemini-weekly"].remaining_fraction, Some(0.5));
        shutdown.cancel();
        assert!(
            probe_result(&output, &shutdown, stopped())
                .unwrap_err()
                .to_string()
                .contains("cancelled")
        );
    }

    // The subprocess behaves like the interactive CLI before its first prompt.
    #[test]
    #[ignore]
    fn fake_agy() {
        let Ok(scenario) = env::var(FAKE_SCENARIO) else {
            return;
        };
        if scenario.starts_with("quota") {
            publish_sample(Path::new(&env::var_os(OUTPUT).unwrap()));
        }
        match scenario.as_str() {
            "exit" | "quota-exit" => return,
            "trust" | "quota-trust" => println!("Do you trust the files in this folder?"),
            "login" | "quota-login" => println!("Sign in with Google to continue"),
            "cancel" => {
                let path = env::var_os(OUTPUT).unwrap();
                std::fs::write(Path::new(&path).with_extension("ready"), []).unwrap();
            }
            _ => {}
        }
        thread::sleep(Duration::from_secs(30));
    }

    #[test]
    fn antigravity_limits_probe_extracts_only_quota_and_stops_at_prompts_or_deadline() {
        let scratch = tempfile::tempdir().unwrap();
        for scenario in [
            "quota",
            "quota-exit",
            "quota-trust",
            "quota-login",
            "exit",
            "trust",
            "login",
            "timeout",
            "cancel",
        ] {
            let mut command = CommandBuilder::new(env::current_exe().unwrap());
            command.args([
                "--ignored",
                "--exact",
                "antigravity_limits::tests::fake_agy",
                "--nocapture",
            ]);
            let output = scratch.path().join(scenario);
            command.env(OUTPUT, &output);
            command.env(FAKE_SCENARIO, scenario);
            let timeout = if scenario == "timeout" {
                Duration::from_millis(200)
            } else {
                Duration::from_secs(10)
            };
            let deadline = Instant::now() + timeout;
            let shutdown = CancellationToken::new();
            let result = thread::scope(|scope| {
                if scenario == "cancel" {
                    let ready = output.with_extension("ready");
                    let token = shutdown.clone();
                    scope.spawn(move || {
                        while !ready.exists() {
                            assert!(Instant::now() < deadline, "fake agy never started");
                            thread::sleep(Duration::from_millis(20));
                        }
                        token.cancel();
                    });
                }
                read_pty_snapshot(command, &output, deadline, &shutdown)
            });
            match scenario {
                "quota" | "quota-exit" | "quota-trust" | "quota-login" => {
                    let snapshot = result.unwrap();
                    assert_eq!(snapshot.model.unwrap().id.as_deref(), Some("Gemini"));
                    assert_eq!(snapshot.quota["gemini-weekly"].resets_at(100), Some(220));
                    let written = std::fs::read_to_string(output).unwrap();
                    assert!(!written.contains("private") && !written.contains("effort"));
                }
                "exit" => assert!(result.unwrap_err().to_string().contains("exited")),
                "trust" | "login" => {
                    let error = result.unwrap_err().to_string();
                    let reason = if scenario == "trust" {
                        "workspace trust"
                    } else {
                        "requires sign-in"
                    };
                    assert!(error.contains(reason) && error.contains("launch directory"));
                }
                "cancel" => assert!(result.unwrap_err().to_string().contains("cancelled")),
                _ => assert!(result.unwrap_err().to_string().contains("Timed out")),
            }
        }
    }
}
