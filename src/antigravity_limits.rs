use std::collections::BTreeMap;
use std::env;
use std::io::{self, Read};
use std::path::Path;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use camino::Utf8Path;
use portable_pty::{CommandBuilder, PtySize, native_pty_system};
use serde::{Deserialize, Serialize};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use tokio_util::sync::CancellationToken;

use crate::bounded_process::{ProcessTermination, PtyProcessTree};
use crate::harness_adapters::pty::HeadlessTerminalQueryHandler;

const CALLBACK: &str = "FORGRA_AGY_CALLBACK";
const OUTPUT: &str = "FORGRA_AGY_QUOTA_OUTPUT";
const PROBE_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_CALLBACK_BYTES: u64 = 1024 * 1024;

#[derive(Debug, Default, Deserialize, Serialize)]
pub(crate) struct Snapshot {
    pub(crate) model: Option<Model>,
    pub(crate) quota: BTreeMap<String, Bucket>,
}

#[derive(Debug, Deserialize, Serialize)]
pub(crate) struct Model {
    pub(crate) id: Option<String>,
    pub(crate) display_name: Option<String>,
}

#[derive(Debug, Deserialize, Serialize)]
pub(crate) struct Bucket {
    pub(crate) remaining_fraction: Option<f64>,
    pub(crate) remaining_amount: Option<f64>,
    reset_time: Option<String>,
    reset_in_seconds: Option<i64>,
    #[serde(default)]
    pub(crate) disabled: bool,
}

impl Bucket {
    pub(crate) fn resets_at(&self, sampled_at: i64) -> Option<i64> {
        self.reset_time
            .as_deref()
            .and_then(|s| OffsetDateTime::parse(s, &Rfc3339).ok())
            .map(|time| time.unix_timestamp())
            .or_else(|| sampled_at.checked_add(self.reset_in_seconds?))
    }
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
        .take(MAX_CALLBACK_BYTES + 1)
        .read_to_end(&mut input)?;
    anyhow::ensure!(
        input.len() as u64 <= MAX_CALLBACK_BYTES,
        "oversized status line"
    );
    let snapshot: Snapshot = serde_json::from_slice(&input)?;
    if !snapshot.quota.is_empty() {
        crate::artifacts::write_json(output, &snapshot)?;
    }
    Ok(())
}

pub(crate) fn collect(root: &Utf8Path, shutdown: &CancellationToken) -> Result<Snapshot> {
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
    let mut command = CommandBuilder::new(crate::commands::resolve_command("agy")?);
    command.arg("--settings");
    command.arg(settings);
    command.cwd(root);
    command.env(CALLBACK, callback);
    command.env(OUTPUT, &output);
    command.env("TERM", "xterm-256color");
    read_pty_snapshot(command, &output, PROBE_TIMEOUT, shutdown)
}

fn read_pty_snapshot(
    command: CommandBuilder,
    output: &Path,
    timeout: Duration,
    shutdown: &CancellationToken,
) -> Result<Snapshot> {
    const LABEL: &str = "agy quota probe";
    anyhow::ensure!(!shutdown.is_cancelled(), "agy quota probe cancelled");
    let pair = native_pty_system().openpty(PtySize {
        rows: 32,
        cols: 120,
        pixel_width: 0,
        pixel_height: 0,
    })?;
    let mut reader = pair.master.try_clone_reader()?;
    let mut writer = pair.master.take_writer()?;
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
    let deadline = Instant::now() + timeout;
    let stopped = (|| loop {
        if shutdown.is_cancelled() || output.exists() {
            break Ok(());
        }
        if Instant::now() >= deadline {
            bail!("Timed out waiting for the agy status line to report quotas.");
        }
        match rx.recv_timeout(Duration::from_millis(80)) {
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
    probe_result(output, shutdown, stopped)
}

// The callback can publish between the last poll and any terminal event.
// Resolve the race once, after the probe and its descendants have stopped.
fn probe_result(
    output: &Path,
    shutdown: &CancellationToken,
    stopped: Result<()>,
) -> Result<Snapshot> {
    anyhow::ensure!(!shutdown.is_cancelled(), "agy quota probe cancelled");
    if !output.exists() {
        stopped?;
    }
    crate::artifacts::read_json(output)
}

fn prompt_requirement(screen: &str) -> Option<&'static str> {
    let screen = screen.to_ascii_lowercase();
    if screen.contains("trust this")
        || screen.contains("trust the")
        || screen.contains("do you trust")
        || screen.contains("trust folder")
    {
        Some("agy requires workspace trust. Open agy in the workspace root to review the prompt.")
    } else if [
        "sign in",
        "sign-in",
        "log in",
        "login with",
        "authenticate with",
    ]
    .iter()
    .any(|s| screen.contains(s))
    {
        Some("agy requires sign-in. Open agy in the workspace root to sign in.")
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FAKE_SCENARIO: &str = "FORGRA_FAKE_AGY_SCENARIO";

    fn publish_sample(output: &Path) {
        capture_status_line(br#"{"email":"private@example.com","model":{"id":"Gemini","effort":"high"},"quota":{"gemini-weekly":{"remaining_fraction":0.5,"reset_in_seconds":120}}}"#.as_slice(), output).unwrap();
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
            let deadline = if scenario == "timeout" {
                Duration::from_millis(200)
            } else {
                Duration::from_secs(10)
            };
            let shutdown = CancellationToken::new();
            let result = thread::scope(|scope| {
                if scenario == "cancel" {
                    let ready = output.with_extension("ready");
                    let token = shutdown.clone();
                    scope.spawn(move || {
                        let until = Instant::now() + deadline;
                        while !ready.exists() {
                            assert!(Instant::now() < until, "fake agy never started");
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
                "trust" => assert!(result.unwrap_err().to_string().contains("workspace trust")),
                "login" => assert!(result.unwrap_err().to_string().contains("requires sign-in")),
                "cancel" => assert!(result.unwrap_err().to_string().contains("cancelled")),
                _ => assert!(result.unwrap_err().to_string().contains("Timed out")),
            }
        }
    }
}
