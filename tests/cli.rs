use std::env;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command as StdCommand;

use assert_cmd::Command;
use forgra::artifacts::{
    ArtifactStore, StepStatus, StepTaskMetadata, TaskKind, TaskMetadata, TaskStatus, utf8_path_buf,
    worktree_pool_root,
};
use forgra::prompt_catalog::PromptCatalog;
use forgra::queue::{
    QueueCommitMessage, QueueConflictResolutionMetadata, QueueItem, QueueItemKind, QueueItemSource,
    QueueItemStatus, QueuePhase, QueueStore, QueueTaskDeliveryRehearsalMetadata,
};
use forgra::workflows::types::{
    CommitMessage, GateResult, HarnessKind, PermissionPosture, RunTestsResult, Step,
    StepAutomationMode, StepMode, ToolSpec, UserQuestionPresentation, WorkflowGraph,
};
use predicates::prelude::*;
use serde::Serialize;
use tempfile::{TempDir, tempdir};
use time::OffsetDateTime;
use uuid::Uuid;

const FAKE_CODEX_EMAIL: &str = "fake@example.com";
const FAKE_CODEX_PLAN: &str = "fake-plan";
const FAKE_CODEX_SOURCE: &str = r#"
use std::env;
use std::io::{BufRead, Write};

fn main() {
    let args = env::args().skip(1).collect::<Vec<_>>();
    if args == ["--version"] {
        println!("codex-cli 0.0.0-redaction-test");
        return;
    }
    if args != ["app-server", "--stdio"] {
        std::process::exit(2);
    }

    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout();
    for line in stdin.lock().lines() {
        let line = line.expect("read app-server stdin");
        let Some(method) = json_method(&line) else {
            continue;
        };
        let Some(id) = json_id(&line) else {
            continue;
        };
        match method.as_str() {
            "initialize" => write_response(
                &mut stdout,
                &id,
                "{\"userAgent\":\"forgra-fake-codex/identity-redaction\",\"codexHome\":null,\"platformFamily\":\"test\",\"platformOs\":\"test\"}",
            ),
            "account/read" => write_response(
                &mut stdout,
                &id,
                "{\"account\":{\"type\":\"chatgpt\",\"email\":\"fake@example.com\",\"planType\":\"fake-plan\"},\"requiresOpenaiAuth\":true}",
            ),
            _ => write_response(&mut stdout, &id, "{}"),
        }
        stdout.flush().expect("flush app-server stdout");
    }
}

fn write_response(stdout: &mut std::io::Stdout, id: &str, result: &str) {
    stdout.write_all(b"{\"jsonrpc\":\"2.0\",\"id\":").unwrap();
    stdout.write_all(id.as_bytes()).unwrap();
    stdout.write_all(b",\"result\":").unwrap();
    stdout.write_all(result.as_bytes()).unwrap();
    stdout.write_all(b"}\n").unwrap();
}

fn json_method(line: &str) -> Option<String> {
    let marker = "\"method\":\"";
    let start = line.find(marker)? + marker.len();
    let rest = &line[start..];
    let end = rest.find('"')?;
    Some(rest[..end].to_owned())
}

fn json_id(line: &str) -> Option<String> {
    let marker = "\"id\":";
    let start = line.find(marker)? + marker.len();
    let rest = &line[start..];
    if let Some(rest) = rest.strip_prefix('"') {
        let end = rest.find('"')?;
        return Some(format!("\"{}\"", &rest[..end]));
    }
    let end = rest.find(',').or_else(|| rest.find('}')).unwrap_or(rest.len());
    Some(rest[..end].trim().to_owned())
}
"#;

#[test]
fn no_args_non_tty_prints_help_and_exits_2() {
    forgra()
        .assert()
        .failure()
        .code(2)
        .stderr(predicate::str::contains("Usage:"));
}

#[test]
fn help_and_version_do_not_create_forgra_storage() {
    let workspace = CliWorkspace::new();

    workspace.command().arg("--help").assert().success();
    assert!(!workspace.path().join(".forgra").exists());

    workspace.command().arg("--version").assert().success();
    assert!(!workspace.path().join(".forgra").exists());
}

#[test]
fn removed_harness_settings_block_cli_launch_until_manually_corrected() {
    let workspace = CliWorkspace::with_git();
    let shims = tempdir().unwrap();
    for name in ["codex", "agy"] {
        let dest = shims
            .path()
            .join(format!("{name}{}", env::consts::EXE_SUFFIX));
        std::fs::copy(env!("CARGO_BIN_EXE_tui_status_probe"), dest).unwrap();
    }
    let records = shims.path().join("invocations.jsonl");
    let launch = || {
        let mut cmd = workspace.command();
        cmd.env("PATH", prepend_path(shims.path()))
            .env("FORGRA_FAKE_AGENT_RECORDS", &records)
            .args(["ask", "What files are present?"]);
        cmd
    };
    let dir = workspace.root().join(".forgra");
    std::fs::create_dir_all(&dir).unwrap();
    let managed = dir.join("worktrees/pool/test");
    run_git_status_at(
        workspace.root(),
        ["worktree", "add", "--detach", managed.as_str()],
    )
    .unwrap();
    for (file, setting, stale) in [
        (
            "config.json",
            "harnesses.enabled[0]",
            r#"{"harnesses":{"enabled":["opencode"]}}"#,
        ),
        (
            "config.json",
            "harnesses.enabled[0]",
            r#"{"harnesses":{"enabled":["claude"]}}"#,
        ),
        (
            "config.json",
            "harness_profiles.quick.harness",
            r#"{"harness_profiles":{"quick":{"harness":"opencode"}}}"#,
        ),
        (
            "config.json",
            "harness_profiles.quick.harness",
            r#"{"harness_profiles":{"quick":{"harness":"claude"}}}"#,
        ),
        (
            "tui.json",
            "composer.interactive_harness",
            r#"{"composer":{"interactive_harness":"opencode"}}"#,
        ),
        (
            "tui.json",
            "composer.interactive_harness",
            r#"{"composer":{"interactive_harness":"claude"}}"#,
        ),
        (
            "tui.json",
            "composer.targets.opencode",
            r#"{"composer":{"targets":{"opencode":{}}}}"#,
        ),
        (
            "tui.json",
            "composer.targets.claude",
            r#"{"composer":{"targets":{"claude":{}}}}"#,
        ),
        (
            "tui.json",
            "workflow_overrides.ask.ask.harness",
            r#"{"workflow_overrides":{"ask":{"ask":{"harness":"opencode"}}}}"#,
        ),
        (
            "tui.json",
            "workflow_overrides.ask.ask.harness",
            r#"{"workflow_overrides":{"ask":{"ask":{"harness":"claude"}}}}"#,
        ),
    ] {
        let path = dir.join(file);
        std::fs::write(&path, stale).unwrap();
        launch().assert().failure().stderr(
            predicate::str::contains(file)
                .and(predicate::str::contains(setting))
                .and(predicate::str::contains("manually")),
        );
        launch()
            .current_dir(&managed)
            .assert()
            .failure()
            .stderr(predicate::str::contains(file).and(predicate::str::contains(setting)));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), stale);
        assert!(!records.exists());
        std::fs::write(path, "{}").unwrap();
    }
    std::fs::write(
        dir.join("config.json"),
        r#"{"roles":{"ask":"quick"},"harness_profiles":{"quick":{"harness":"antigravity"}}}"#,
    )
    .unwrap();
    let tui_path = dir.join("tui.json");
    std::fs::write(&tui_path, [0xff]).unwrap();
    launch()
        .assert()
        .failure()
        .stderr(predicate::str::contains("tui.json"));
    assert_eq!(std::fs::read(&tui_path).unwrap(), [0xff]);
    std::fs::write(tui_path, "{}").unwrap();
    launch().assert().success();
    assert!(std::fs::read_to_string(records).unwrap().contains("agy"));
}

#[test]
fn removed_harness_saved_runs_reject_resume_and_retry_in_place() {
    let workspace = CliWorkspace::with_git();
    let task = workspace.create_task("ask");
    let store = ArtifactStore::open(workspace.root(), task.id).unwrap();
    let path = store.metadata_path();
    for harness in ["opencode", "fake_opencode", "claude", "fake_claude"] {
        let mut stale = serde_json::to_value(&task).unwrap();
        stale["steps"] = serde_json::json!([{"id":"ask","harness":harness,"mode":"read_only","status":"failed","attempts":1}]);
        let bytes = serde_json::to_vec_pretty(&stale).unwrap();
        std::fs::write(&path, &bytes).unwrap();
        let id = task.id.to_string();
        for args in [
            vec!["task", "resume", &id],
            vec!["task", "retry-step", &id, "ask"],
        ] {
            workspace.command().args(args).assert().failure().stderr(
                predicate::str::contains("unsupported record")
                    .and(predicate::str::contains(harness)),
            );
            assert_eq!(std::fs::read(&path).unwrap(), bytes);
        }
    }
}

#[test]
fn existing_workflow_list_subcommand_still_works() {
    forgra()
        .args(["workflow", "list", "--json"])
        .assert()
        .success()
        .stdout(predicate::str::contains("plan_implement_review"))
        .stdout(predicate::str::contains("\"id\": \"research\"").not());
}

#[test]
fn workflow_list_text_output_still_works() {
    forgra()
        .args(["workflow", "list"])
        .assert()
        .success()
        .stdout(predicate::str::contains("plan_implement_review"))
        .stdout(predicate::str::contains("research\t").not())
        .stdout(predicate::str::contains("isolated worktree"));
}

#[test]
fn doctor_outputs_text_and_json_reports() {
    let fake_codex = FakeCodex::new();

    fake_codex
        .forgra()
        .arg("doctor")
        .assert()
        .success()
        .stdout(predicate::str::contains("Tools"))
        .stdout(predicate::str::contains("Harnesses"))
        .stdout(predicate::str::contains("signed in (ChatGPT)"))
        .stdout(predicate::str::contains(FAKE_CODEX_EMAIL).not())
        .stdout(predicate::str::contains(FAKE_CODEX_PLAN).not());

    let json_output = fake_codex
        .forgra()
        .args(["doctor", "--json"])
        .assert()
        .success()
        .stdout(predicate::str::contains("\"tools\""))
        .stdout(predicate::str::contains("\"harnesses\""))
        .stdout(predicate::str::contains("signed in (ChatGPT)"))
        .stdout(predicate::str::contains(FAKE_CODEX_EMAIL).not())
        .stdout(predicate::str::contains(FAKE_CODEX_PLAN).not())
        .get_output()
        .stdout
        .clone();
    let json_report: serde_json::Value = serde_json::from_slice(&json_output).unwrap();
    let tools = json_report["tools"].as_array().unwrap();
    assert!(!tools.is_empty());
    assert!(
        tools
            .iter()
            .all(|tool| !tool.as_object().unwrap().contains_key("detail"))
    );

    fake_codex
        .forgra()
        .args(["doctor", "--verbose"])
        .assert()
        .success()
        .stdout(predicate::str::contains("Tools"))
        .stdout(predicate::str::contains("Harnesses"))
        .stdout(predicate::str::contains(FAKE_CODEX_EMAIL))
        .stdout(predicate::str::contains(FAKE_CODEX_PLAN));

    fake_codex
        .forgra()
        .args(["doctor", "--json", "--verbose"])
        .assert()
        .success()
        .stdout(predicate::str::contains("\"tools\""))
        .stdout(predicate::str::contains("\"harnesses\""))
        .stdout(predicate::str::contains(FAKE_CODEX_EMAIL))
        .stdout(predicate::str::contains(FAKE_CODEX_PLAN));
}

#[test]
fn removed_top_level_commands_are_unknown() {
    for command in ["apply", "research"] {
        forgra()
            .args([command, "--help"])
            .assert()
            .failure()
            .stderr(predicate::str::contains(format!(
                "unrecognized subcommand '{command}'"
            )));
    }
}

#[test]
fn queue_list_is_inspect_only_and_handles_empty_queue() {
    let workspace = CliWorkspace::new();
    workspace
        .command()
        .args(["queue", "list"])
        .assert()
        .success()
        .stdout(predicate::str::contains("queue is empty"));

    workspace
        .command()
        .args(["queue", "list", "--json"])
        .assert()
        .success()
        .stdout(predicate::str::contains("[]"));
}

#[test]
fn skipped_records_are_reported_on_stderr_without_changing_json() {
    let workspace = CliWorkspace::new();
    let queue = QueueStore::new(workspace.root().to_owned());
    let path = queue.item_path(Uuid::new_v4());
    forgra::artifacts::write_json(&path, &serde_json::json!({"future":true})).unwrap();
    let result = workspace
        .command()
        .env_remove("RUST_LOG")
        .args(["queue", "list", "--json"])
        .assert()
        .success()
        .stderr(predicate::str::contains("skipped 1").and(predicate::str::contains(path.as_str())));
    let output: serde_json::Value = serde_json::from_slice(&result.get_output().stdout).unwrap();
    assert_eq!(output, serde_json::json!([]));
    assert!(path.exists());

    let task = workspace.create_task("ask");
    let path = ArtifactStore::open(workspace.root(), task.id)
        .unwrap()
        .metadata_path();
    forgra::artifacts::write_json(&path, &serde_json::json!({"future":true})).unwrap();
    workspace
        .command()
        .env_remove("RUST_LOG")
        .args(["task", "cleanup", "--older-than", "1d"])
        .assert()
        .success()
        .stderr(predicate::str::contains("skipped 1").and(predicate::str::contains(path.as_str())));
    assert!(path.exists());
}

#[test]
fn worktree_list_and_prune_report_idle_pooled_slots() {
    let workspace = CliWorkspace::with_git();
    let root = workspace.root();
    let task_id = Uuid::new_v4();
    let worktree = create_idle_pooled_worktree(root, task_id, "implement");
    std::fs::create_dir_all(worktree.join("target")).unwrap();
    std::fs::write(worktree.join("target").join("cache.bin"), b"cache bytes").unwrap();

    workspace
        .command()
        .args(["worktree", "list", "--json"])
        .assert()
        .success()
        .stdout(predicate::str::contains("\"idle\": 1"))
        .stdout(predicate::str::contains("\"idle_reclaimable_bytes\""))
        .stdout(predicate::str::contains("\"status\": \"idle\""));

    workspace
        .command()
        .args(["worktree", "prune", "--dry-run", "--json"])
        .assert()
        .success()
        .stdout(predicate::str::contains("\"dry_run\": true"))
        .stdout(predicate::str::contains("\"slot_count\": 1"));
    assert!(worktree.exists());

    workspace
        .command()
        .args(["worktree", "prune"])
        .assert()
        .success()
        .stdout(predicate::str::contains(
            "pruned 1 idle pooled worktree slot",
        ));
    assert!(!worktree.exists());
}

#[test]
fn trust_jira_host_writes_git_local_file_idempotently() {
    let workspace = CliWorkspace::with_git();
    let root = workspace.root();

    let first_output = workspace
        .command()
        .args([
            "trust",
            "jira-host",
            "https://jira.example.test/base",
            "--json",
        ])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let first: serde_json::Value = serde_json::from_slice(&first_output).unwrap();
    let trust_path = PathBuf::from(first["trust_path"].as_str().unwrap());

    assert_eq!(first["normalized_origin"], "https://jira.example.test");
    assert_eq!(first["written"], true);
    assert_eq!(first["built_in_trusted"], false);
    assert_eq!(
        trust_path.file_name().and_then(|name| name.to_str()),
        Some("forgra-jira-host-trust.json")
    );
    assert!(trust_path.exists());
    assert!(!root.join(".forgra").join("tui.json").exists());
    assert!(
        std::fs::read_to_string(&trust_path)
            .unwrap()
            .contains("https://jira.example.test")
    );

    let second_output = workspace
        .command()
        .args([
            "trust",
            "jira-host",
            "https://jira.example.test/other",
            "--json",
        ])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let second: serde_json::Value = serde_json::from_slice(&second_output).unwrap();

    assert_eq!(second["normalized_origin"], "https://jira.example.test");
    assert_eq!(second["written"], false);
    assert_eq!(second["built_in_trusted"], false);
}

#[test]
fn state_commands_from_nested_dir_in_pooled_worktree_read_owner_state() {
    let workspace = CliWorkspace::with_git();
    let root = workspace.root();
    let lease_task_id = Uuid::new_v4();
    let worktree = create_idle_pooled_worktree(root, lease_task_id, "implement");
    let nested = worktree.join("src/nested");
    std::fs::create_dir_all(&nested).unwrap();
    let slot_id = worktree.file_name().unwrap().to_owned();

    let metadata = workspace.create_task("managed-worktree-task");
    let task_id = metadata.id;
    let item = queue_item();
    QueueStore::new(root.to_path_buf())
        .write_item(&item)
        .unwrap();

    workspace
        .command_at(nested.as_std_path())
        .args(["task", "status", &task_id.to_string(), "--json"])
        .assert()
        .success()
        .stdout(predicate::str::contains(format!(
            "\"task_id\": \"{task_id}\""
        )))
        .stdout(predicate::str::contains(
            "\"workflow_id\": \"managed-worktree-task\"",
        ));

    workspace
        .command_at(nested.as_std_path())
        .args(["queue", "list", "--json"])
        .assert()
        .success()
        .stdout(predicate::str::contains(format!("\"id\": \"{}\"", item.id)));

    workspace
        .command_at(nested.as_std_path())
        .args(["worktree", "list", "--json"])
        .assert()
        .success()
        .stdout(predicate::str::contains("\"pooled_slots\""))
        .stdout(predicate::str::contains(format!("\"id\": \"{slot_id}\"")));

    workspace
        .command_at(nested.as_std_path())
        .args(["worktree", "prune", "--dry-run", "--json"])
        .assert()
        .success()
        .stdout(predicate::str::contains("\"dry_run\": true"))
        .stdout(predicate::str::contains(format!("\"id\": \"{slot_id}\"")));
}

#[test]
fn automation_status_and_disabled_once_run_do_not_require_git_or_harnesses() {
    let workspace = CliWorkspace::new();

    workspace
        .command()
        .args(["automation", "status", "--json"])
        .assert()
        .success()
        .stdout(predicate::str::contains("\"enabled\": false"))
        .stdout(predicate::str::contains("\"auto_learn\"").not());

    workspace
        .command()
        .args(["automation", "status"])
        .assert()
        .success()
        .stdout(predicate::str::contains("auto_learn").not())
        .stdout(predicate::str::contains("auto-learn").not());

    workspace
        .command()
        .args(["automation", "run", "--once"])
        .assert()
        .success()
        .stdout(predicate::str::contains("automation disabled"));
}

#[test]
fn automation_reset_creates_resettable_rule_state() {
    let workspace = CliWorkspace::new();

    workspace
        .command()
        .args([
            "automation",
            "reset",
            "--rule",
            "nightly",
            "--fire-key",
            "schedule:nightly:test",
        ])
        .assert()
        .success()
        .stdout(predicate::str::contains(
            "reset automation fire key schedule:nightly:test for rule nightly",
        ));

    let state =
        std::fs::read_to_string(workspace.path().join(".forgra/automation/state.json")).unwrap();
    assert!(state.contains("\"nightly\""));
}

#[test]
fn automation_status_json_reports_absent_stale_and_active_lock_states() {
    let absent = CliWorkspace::new();
    absent
        .command()
        .args(["automation", "status", "--json"])
        .assert()
        .success()
        .stdout(predicate::str::contains("\"state\": \"unlocked\""));

    let stale = CliWorkspace::new();
    write_test_automation_lock(
        stale.path(),
        serde_json::json!({
            "pid": dead_test_pid(),
            "started_at": rfc3339(OffsetDateTime::now_utc()),
            "token": "dead-owner"
        }),
    );
    stale
        .command()
        .args(["automation", "status", "--json"])
        .assert()
        .success()
        .stdout(predicate::str::contains("\"state\": \"stale\""))
        .stdout(predicate::str::contains("is not running"));

    let active = CliWorkspace::new();
    write_test_automation_lock(
        active.path(),
        serde_json::json!({
            "pid": std::process::id(),
            "started_at": rfc3339(OffsetDateTime::now_utc()),
            "token": "live-owner"
        }),
    );
    active
        .command()
        .args(["automation", "status", "--json"])
        .assert()
        .success()
        .stdout(predicate::str::contains("\"state\": \"active\""))
        .stdout(predicate::str::contains(format!(
            "\"pid\": {}",
            std::process::id()
        )));
}

#[test]
fn automation_unlock_force_json_removes_stale_lock() {
    let workspace = CliWorkspace::new();
    let lock_path = write_test_automation_lock(
        workspace.path(),
        serde_json::json!({
            "pid": dead_test_pid(),
            "started_at": rfc3339(OffsetDateTime::now_utc()),
            "token": "dead-owner"
        }),
    );

    let output = workspace
        .command()
        .args(["automation", "unlock", "--force", "--json"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let json: serde_json::Value = serde_json::from_slice(&output).unwrap();
    assert_eq!(json["state"], "stale");
    assert!(!json.as_object().unwrap().contains_key("removed"));
    assert!(!json.as_object().unwrap().contains_key("lock"));

    assert!(!lock_path.exists());
}

#[test]
fn automation_unlock_force_json_without_lock_is_top_level_unlocked() {
    let workspace = CliWorkspace::new();

    let output = workspace
        .command()
        .args(["automation", "unlock", "--force", "--json"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let json: serde_json::Value = serde_json::from_slice(&output).unwrap();
    assert_eq!(json["state"], "unlocked");
    assert!(!json.as_object().unwrap().contains_key("removed"));
    assert!(!json.as_object().unwrap().contains_key("lock"));
}

#[test]
fn automation_unlock_text_reports_removed_and_unchanged() {
    let stale = CliWorkspace::new();
    write_test_automation_lock(
        stale.path(),
        serde_json::json!({
            "pid": dead_test_pid(),
            "started_at": rfc3339(OffsetDateTime::now_utc()),
            "token": "dead-owner"
        }),
    );
    stale
        .command()
        .args(["automation", "unlock", "--force"])
        .assert()
        .success()
        .stdout(predicate::str::contains("removed automation lock:"));

    CliWorkspace::new()
        .command()
        .args(["automation", "unlock", "--force"])
        .assert()
        .success()
        .stdout(predicate::str::contains("automation lock unchanged:"));
}

#[test]
fn automation_unlock_without_force_is_rejected() {
    CliWorkspace::new()
        .command()
        .args(["automation", "unlock"])
        .assert()
        .failure()
        .stderr(predicate::str::contains(
            "automation unlock requires --force",
        ));
}

#[test]
fn automation_unlock_force_preserves_active_lock() {
    let workspace = CliWorkspace::new();
    let lock_path = write_test_automation_lock(
        workspace.path(),
        serde_json::json!({
            "pid": std::process::id(),
            "started_at": rfc3339(OffsetDateTime::now_utc() - time::Duration::hours(2)),
            "token": "live-owner"
        }),
    );

    workspace
        .command()
        .args(["automation", "unlock", "--force"])
        .assert()
        .failure()
        .stderr(predicate::str::contains(
            "refusing to remove active automation lock",
        ));

    assert!(lock_path.exists());
}

#[test]
fn queue_show_and_logs_read_existing_queue_item() {
    let workspace = CliWorkspace::new();
    let store = QueueStore::new(workspace.root().to_path_buf());
    let item = queue_item();
    store.write_item(&item).unwrap();
    store.append_log(item.id, "queued\nrunning").unwrap();

    workspace
        .command()
        .args(["queue", "show", &item.id.to_string()])
        .assert()
        .success()
        .stdout(predicate::str::contains("high_risk: confirmed=false"))
        .stdout(predicate::str::contains("commit_subject: Subject"))
        .stdout(predicate::str::contains("commit_body: Body"))
        .stdout(predicate::str::contains("warning: Check"))
        .stdout(predicate::str::contains("error: Failed"));

    workspace
        .command()
        .args(["queue", "show", &item.id.to_string(), "--json"])
        .assert()
        .success()
        .stdout(predicate::str::contains("\"generated_commit_message\""));

    workspace
        .command()
        .args(["queue", "logs", &item.id.to_string()])
        .assert()
        .success()
        .stdout(predicate::str::contains("queued\nrunning"));
}

#[test]
fn queue_retry_marks_item_pending_and_outputs_json() {
    let workspace = CliWorkspace::new();
    let store = QueueStore::new(workspace.root().to_path_buf());
    let item = queue_item();
    store.write_item(&item).unwrap();

    workspace
        .command()
        .args(["queue", "retry", &item.id.to_string(), "--json"])
        .assert()
        .success()
        .stdout(predicate::str::contains(format!("\"id\": \"{}\"", item.id)))
        .stdout(predicate::str::contains("\"status\": \"pending\""));

    let retried = store.read_item(item.id).unwrap();
    assert_eq!(retried.status, QueueItemStatus::Pending);
    assert_eq!(retried.phase, QueuePhase::Queued);
    assert!(retried.error.is_none());
    assert!(
        store
            .read_logs(item.id)
            .unwrap()
            .contains("queued for retry")
    );
}

#[test]
fn queue_confirm_marks_item_pending_and_outputs_json() {
    let workspace = CliWorkspace::new();
    let store = QueueStore::new(workspace.root().to_path_buf());

    let mut item = queue_item();
    item.status = QueueItemStatus::ConfirmationRequired;
    item.phase = QueuePhase::WaitingForConfirmation;
    item.error = None;
    store.write_item(&item).unwrap();

    workspace
        .command()
        .args(["queue", "confirm", &item.id.to_string()])
        .assert()
        .success()
        .stdout(predicate::str::contains(format!("confirmed {}", item.id)));

    let confirmed = store.read_item(item.id).unwrap();
    assert_eq!(confirmed.status, QueueItemStatus::Pending);
    assert!(confirmed.confirmed);
    assert!(
        store
            .read_logs(item.id)
            .unwrap()
            .contains("high-risk git command confirmed")
    );

    let mut json_item = queue_item();
    json_item.status = QueueItemStatus::ConfirmationRequired;
    json_item.phase = QueuePhase::WaitingForConfirmation;
    json_item.error = None;
    store.write_item(&json_item).unwrap();

    let output = workspace
        .command()
        .args(["queue", "confirm", &json_item.id.to_string(), "--json"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let json: serde_json::Value = serde_json::from_slice(&output).unwrap();
    assert_eq!(json["id"], json_item.id.to_string());
    assert_eq!(json["status"], "pending");
    assert_eq!(json["confirmed"], true);
}

#[test]
fn queue_cancel_marks_item_cancelled_and_outputs_json() {
    let workspace = CliWorkspace::new();
    let store = QueueStore::new(workspace.root().to_path_buf());

    let item = queue_item();
    store.write_item(&item).unwrap();

    workspace
        .command()
        .args(["queue", "cancel", &item.id.to_string()])
        .assert()
        .success()
        .stdout(predicate::str::contains(format!("cancelled {}", item.id)));

    let cancelled = store.read_item(item.id).unwrap();
    assert_eq!(cancelled.status, QueueItemStatus::Cancelled);
    assert!(store.read_logs(item.id).unwrap().contains("cancelled"));

    let json_item = queue_item();
    store.write_item(&json_item).unwrap();

    let output = workspace
        .command()
        .args(["queue", "cancel", &json_item.id.to_string(), "--json"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let json: serde_json::Value = serde_json::from_slice(&output).unwrap();
    assert_eq!(json["id"], json_item.id.to_string());
    assert_eq!(json["status"], "cancelled");
}

#[test]
fn queue_show_text_includes_recovery_lines_but_json_stays_persisted() {
    let workspace = CliWorkspace::new();
    let store = QueueStore::new(workspace.root().to_path_buf());
    let mut item = queue_item();
    item.status = QueueItemStatus::Conflict;
    item.phase = QueuePhase::ResolvingConflicts;
    item.task_delivery_rehearsal = Some(QueueTaskDeliveryRehearsalMetadata {
        base_head: Some("base".to_owned()),
        attempt_count: 1,
        pooled_worktree_path: Some("pool/rehearsal".into()),
        rehearsed_patch_path: Some(".forgra/queue/rehearsed.patch".into()),
        failure_reason: Some("resolver failed".to_owned()),
        target_head_ref: None,
        target_replay_started: false,
    });
    item.conflict_resolution = Some(QueueConflictResolutionMetadata {
        base_head: Some("base".to_owned()),
        attempt_count: 1,
        pooled_worktree_path: Some("pool/rehearsal".into()),
        resolved_patch_path: Some(".forgra/queue/resolved.patch".into()),
        failure_reason: Some("resolver failed".to_owned()),
        ..Default::default()
    });
    item.ai_conflict_recovery_conflicted_paths =
        vec!["README.md".to_owned(), "README.md".to_owned()];
    store.write_item(&item).unwrap();

    let output = workspace
        .command()
        .args(["queue", "show", &item.id.to_string()])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let text = String::from_utf8(output).unwrap();
    assert!(text.contains("retained_worktree: pool/rehearsal"));
    assert!(text.contains("conflicted_path: README.md"));
    assert_eq!(text.matches("conflicted_path: README.md").count(), 1);
    assert!(text.contains("failure_reason: resolver failed"));
    assert_eq!(text.matches("failure_reason: resolver failed").count(), 1);
    assert!(text.contains("rehearsed_patch: .forgra/queue/rehearsed.patch"));
    assert!(text.contains("resolved_patch: .forgra/queue/resolved.patch"));
    assert!(text.contains(&format!("next: forgra queue retry {}", item.id)));
    assert!(text.contains(&format!("next: forgra queue cancel {}", item.id)));
    assert!(text.contains(&format!("next: forgra queue logs {}", item.id)));

    let output = workspace
        .command()
        .args(["queue", "show", &item.id.to_string(), "--json"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let raw = String::from_utf8(output.clone()).unwrap();
    assert!(!raw.contains("next:"));
    assert!(!raw.contains("forgra queue retry"));
    let json: serde_json::Value = serde_json::from_slice(&output).unwrap();
    assert_eq!(
        json["task_delivery_rehearsal"]["pooled_worktree_path"],
        "pool/rehearsal"
    );
    assert!(json.get("next").is_none());
}

#[test]
fn answer_help_exposes_plan_approval_flags() {
    forgra()
        .args(["task", "answer", "--help"])
        .assert()
        .success()
        .stdout(predicate::str::contains("--accept"))
        .stdout(predicate::str::contains("--reject"))
        .stdout(predicate::str::contains("--reject-file"))
        .stdout(predicate::str::contains("--dismiss"));
}

#[test]
fn ask_help_exposes_prompt_target_and_json() {
    forgra()
        .args(["ask", "--help"])
        .assert()
        .success()
        .stdout(predicate::str::contains("one read-only Markdown step"))
        .stdout(predicate::str::contains("Usage:"))
        .stdout(predicate::str::contains("<PROMPT>"))
        .stdout(predicate::str::contains("--target"))
        .stdout(predicate::str::contains("--json"));
}

#[test]
fn task_run_removed_workflows_fail_as_unknown() {
    let workspace = CliWorkspace::new();
    for workflow in ["research", "triage"] {
        workspace
            .command()
            .args([
                "task",
                "run",
                workflow,
                "--user-prompt",
                "topic",
                "--target",
                ".",
            ])
            .assert()
            .failure()
            .stderr(predicate::str::contains(format!(
                "unknown workflow '{workflow}'"
            )));
    }
}

#[test]
fn status_show_and_cleanup_read_existing_task_metadata() {
    let workspace = CliWorkspace::new();
    let task_id = workspace.create_task("workflow").id;

    workspace
        .command()
        .args(["task", "status", &task_id.to_string()])
        .assert()
        .success()
        .stdout(predicate::str::contains("workflow"));

    workspace
        .command()
        .args(["task", "status", &task_id.to_string(), "--json"])
        .assert()
        .success()
        .stdout(predicate::str::contains("\"workflow_id\""));

    workspace
        .command()
        .args(["task", "show", &task_id.to_string()])
        .assert()
        .success()
        .stdout(predicate::str::contains("\"workflow_id\""));

    workspace
        .command()
        .args(["task", "cleanup", "--task", &task_id.to_string()])
        .assert()
        .success()
        .stdout(predicate::str::contains("removed 1 task(s)"));
}

#[test]
fn label_commands_mutate_task_metadata_and_emit_text_or_json() {
    let workspace = CliWorkspace::new();
    let task_id = workspace.create_task("workflow").id;

    workspace
        .command()
        .args([
            "task",
            "label",
            "add",
            &task_id.to_string(),
            "review",
            "Review",
            "blocked",
        ])
        .assert()
        .success()
        .stdout(predicate::str::contains(format!(
            "task {task_id} labels: #review #blocked"
        )));

    workspace
        .command()
        .args([
            "task",
            "label",
            "remove",
            &task_id.to_string(),
            "REVIEW",
            "--json",
        ])
        .assert()
        .success()
        .stdout(predicate::str::contains("\"labels\""))
        .stdout(predicate::str::contains("blocked"))
        .stdout(predicate::str::contains("review").not());

    workspace
        .command()
        .args([
            "task",
            "label",
            "set",
            &task_id.to_string(),
            "#qa",
            "blocked",
        ])
        .assert()
        .success()
        .stdout(predicate::str::contains(format!(
            "task {task_id} labels: #qa #blocked"
        )));

    workspace
        .command()
        .args(["task", "label", "clear", &task_id.to_string()])
        .assert()
        .success()
        .stdout(predicate::str::contains(format!(
            "task {task_id} labels: none"
        )));
}

#[test]
fn cleanup_force_removes_selected_task() {
    let workspace = CliWorkspace::new();
    let task_id = workspace.create_task("workflow").id;

    workspace
        .command()
        .args(["task", "cleanup", "--task", &task_id.to_string(), "--force"])
        .assert()
        .success()
        .stdout(predicate::str::contains("removed 1 task(s)"));
}

#[test]
fn task_commands_reach_missing_workflow_and_task_errors() {
    let workspace = CliWorkspace::new();
    let input_file = workspace.path().join("input.json");
    std::fs::write(&input_file, r#"{"x":1}"#).unwrap();
    let missing = Uuid::new_v4().to_string();
    let target = workspace.path().to_string_lossy().to_string();
    let input_file = input_file.to_string_lossy().to_string();

    workspace
        .command()
        .args([
            "task",
            "run",
            "missing_workflow",
            "--user-prompt",
            "task",
            "--target",
            &target,
            "--input-file",
            &input_file,
        ])
        .assert()
        .failure()
        .stderr(predicate::str::contains("missing_workflow"));

    workspace
        .command()
        .args(["task", "resume", &missing])
        .assert()
        .failure()
        .stderr(predicate::str::contains("was not found"));

    workspace
        .command()
        .args(["task", "retry-step", &missing, "plan"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("was not found"));
}

#[test]
fn answer_modes_reach_dispatch_before_missing_task_errors() {
    let workspace = CliWorkspace::new();
    let missing = Uuid::new_v4().to_string();
    let reject_file = workspace.path().join("reject.txt");
    std::fs::write(&reject_file, "not enough detail").unwrap();
    let reject_file = reject_file.to_string_lossy().to_string();

    for args in [
        vec![
            "task",
            "answer",
            &missing,
            "plan",
            "--answer-json",
            r#"{"ok":true}"#,
        ],
        vec!["task", "answer", &missing, "plan", "--accept"],
        vec!["task", "answer", &missing, "plan", "--reject", "revise"],
        vec![
            "task",
            "answer",
            &missing,
            "plan",
            "--reject-file",
            &reject_file,
        ],
        vec!["task", "answer", &missing, "plan", "--dismiss"],
    ] {
        workspace
            .command()
            .args(args)
            .assert()
            .failure()
            .stderr(predicate::str::contains("was not found"));
    }
}

#[test]
fn answer_accept_dismiss_and_reject_for_conflict_resolution_checkpoint() {
    let workspace = CliWorkspace::with_git();
    let root = workspace.root();
    let reject_run = seed_conflict_resolution_question(root);

    workspace
        .command()
        .args([
            "task",
            "answer",
            &reject_run.to_string(),
            "git",
            "--reject",
            "retry it",
        ])
        .assert()
        .failure()
        .stderr(predicate::str::contains(
            "retry is unsupported for conflict resolution checkpoints",
        ));

    let accept_run = seed_conflict_resolution_question(root);
    workspace
        .command()
        .args(["task", "answer", &accept_run.to_string(), "git", "--accept"])
        .assert()
        .success();
    let accept_store = ArtifactStore::find_from(root, accept_run).unwrap();
    let accepted = accept_store.read_metadata().unwrap();
    assert_eq!(accepted.status, TaskStatus::WaitingForUser);
    assert_eq!(
        accepted.step("tests").unwrap().status,
        StepStatus::WaitingForUser
    );
    assert_eq!(accepted.step("git").unwrap().status, StepStatus::Pending);
    assert!(!accept_store.question_path("git").exists());
    assert!(accept_store.question_path("tests").exists());
    let continuation = accept_store
        .root()
        .join(
            &accepted
                .latest_step_execution("git")
                .expect("git execution")
                .execution_dir,
        )
        .join("conflict_resolution_continuation.json");
    assert!(continuation.exists());

    let dismiss_run = seed_conflict_resolution_question(root);
    workspace
        .command()
        .args([
            "task",
            "answer",
            &dismiss_run.to_string(),
            "git",
            "--dismiss",
        ])
        .assert()
        .success();

    let metadata = ArtifactStore::find_from(root, dismiss_run)
        .unwrap()
        .read_metadata()
        .unwrap();
    assert_eq!(metadata.status, TaskStatus::Blocked);
    assert_eq!(metadata.step("git").unwrap().status, StepStatus::Blocked);
}

#[test]
fn answer_accept_reject_and_dismiss_for_blocked_checkpoint() {
    let workspace = CliWorkspace::with_git();
    let root = workspace.root();

    let accept_run = seed_blocked_generic_checkpoint(root);
    workspace
        .command()
        .args([
            "task",
            "answer",
            &accept_run.to_string(),
            "gate",
            "--accept",
        ])
        .assert()
        .success();
    let accept_store = ArtifactStore::find_from(root, accept_run).unwrap();
    let accepted = accept_store.read_metadata().unwrap();
    assert_eq!(accepted.status, TaskStatus::Completed);
    assert_eq!(accepted.step("gate").unwrap().status, StepStatus::Completed);

    let reject_run = seed_blocked_generic_checkpoint(root);
    workspace
        .command()
        .args([
            "task",
            "answer",
            &reject_run.to_string(),
            "gate",
            "--reject",
            "try again",
        ])
        .assert()
        .success();
    let reject_store = ArtifactStore::find_from(root, reject_run).unwrap();
    let rejected = reject_store.read_metadata().unwrap();
    assert_eq!(rejected.status, TaskStatus::WaitingForUser);
    assert_eq!(
        rejected.step("gate").unwrap().status,
        StepStatus::WaitingForUser
    );
    assert!(reject_store.question_path("gate").exists());
    assert!(reject_store.step_retry_feedback_path(1).exists());

    let dismiss_run = seed_blocked_generic_checkpoint(root);
    workspace
        .command()
        .args([
            "task",
            "answer",
            &dismiss_run.to_string(),
            "gate",
            "--dismiss",
        ])
        .assert()
        .success();
    let dismissed = ArtifactStore::find_from(root, dismiss_run)
        .unwrap()
        .read_metadata()
        .unwrap();
    assert_eq!(dismissed.status, TaskStatus::Blocked);
    assert_eq!(dismissed.step("gate").unwrap().status, StepStatus::Blocked);
    assert_eq!(
        dismissed.step("gate").unwrap().error.as_deref(),
        Some("checkpoint blocked the workflow")
    );
}

fn forgra() -> Command {
    Command::cargo_bin("forgra").unwrap()
}

struct CliWorkspace {
    _temp: TempDir,
    root: camino::Utf8PathBuf,
}

impl CliWorkspace {
    fn new() -> Self {
        let temp = tempdir().unwrap();
        let root = utf8_path_buf(temp.path().to_path_buf(), "test root").unwrap();
        #[cfg(windows)]
        let root = forgra::artifacts::normalize_existing_dir(&root, "test root").unwrap();
        Self { _temp: temp, root }
    }

    fn with_git() -> Self {
        let workspace = Self::new();
        init_git_repo(&workspace.root);
        workspace
    }

    fn root(&self) -> &camino::Utf8Path {
        &self.root
    }

    fn path(&self) -> &Path {
        self.root.as_std_path()
    }

    fn command(&self) -> Command {
        self.command_at(self.path())
    }

    fn command_at(&self, path: impl AsRef<Path>) -> Command {
        let mut command = forgra();
        command.current_dir(path);
        command
    }

    fn create_task(&self, workflow_id: &str) -> TaskMetadata {
        let metadata =
            TaskMetadata::new(workflow_id, self.root.clone(), None, TaskKind::Workflow, 1);
        ArtifactStore::create(&self.root, &metadata).unwrap();
        metadata
    }
}

fn rfc3339(value: OffsetDateTime) -> String {
    value
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap()
}

fn write_test_automation_lock(root: &Path, value: serde_json::Value) -> PathBuf {
    let automation_dir = root.join(".forgra").join("automation");
    std::fs::create_dir_all(&automation_dir).unwrap();
    let lock_path = automation_dir.join("operator.lock");
    std::fs::write(&lock_path, serde_json::to_string_pretty(&value).unwrap()).unwrap();
    lock_path
}

fn dead_test_pid() -> u32 {
    if cfg!(unix) {
        i32::MAX as u32
    } else {
        u32::MAX
    }
}

struct FakeCodex {
    _temp: TempDir,
    workdir: PathBuf,
    path_env: OsString,
}

impl FakeCodex {
    fn new() -> Self {
        let temp = tempdir().unwrap();
        let source = temp.path().join("fake_codex.rs");
        let executable = temp
            .path()
            .join(format!("codex{}", env::consts::EXE_SUFFIX));
        std::fs::write(&source, FAKE_CODEX_SOURCE).unwrap();

        let rustc = env::var_os("RUSTC").unwrap_or_else(|| OsString::from("rustc"));
        let output = StdCommand::new(rustc)
            .arg("--edition=2021")
            .arg(&source)
            .arg("-o")
            .arg(&executable)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "rustc failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );

        let workdir = temp.path().join("work");
        std::fs::create_dir_all(&workdir).unwrap();
        let path_env = prepend_path(temp.path());

        Self {
            _temp: temp,
            workdir,
            path_env,
        }
    }

    fn forgra(&self) -> Command {
        let mut command = forgra();
        command
            .current_dir(&self.workdir)
            .env("PATH", &self.path_env);
        #[cfg(windows)]
        command.env("PATHEXT", ".COM;.EXE;.BAT;.CMD");
        command
    }
}

fn prepend_path(path: &Path) -> OsString {
    let mut paths = vec![path.to_path_buf()];
    if let Some(current) = env::var_os("PATH") {
        paths.extend(env::split_paths(&current));
    }
    env::join_paths(paths).expect("join PATH")
}

#[derive(Serialize)]
struct FixtureWorktreeLeaseOwner {
    task_id: Uuid,
    step_id: String,
}

#[derive(Serialize)]
struct FixtureWorktreeSlotMetadata {
    id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    owner: Option<FixtureWorktreeLeaseOwner>,
    created_at: OffsetDateTime,
    updated_at: OffsetDateTime,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last_released_at: Option<OffsetDateTime>,
}

fn run_git_status_at<const N: usize>(
    root: &camino::Utf8Path,
    args: [&str; N],
) -> Result<(), String> {
    let label = args.join(" ");
    let output = StdCommand::new("git")
        .arg("-C")
        .arg(root.as_str())
        .args(args)
        .output()
        .expect("run git");
    if output.status.success() {
        Ok(())
    } else {
        Err(format!(
            "git {label} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        ))
    }
}

fn run_git_stdout_at<const N: usize>(root: &camino::Utf8Path, args: [&str; N]) -> String {
    let label = args.join(" ");
    let output = StdCommand::new("git")
        .arg("-C")
        .arg(root.as_str())
        .args(args)
        .output()
        .expect("run git");
    assert!(
        output.status.success(),
        "git {label} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn ensure_forgra_excluded(root: &camino::Utf8Path) {
    let path_text = run_git_stdout_at(root, ["rev-parse", "--git-path", "info/exclude"]);
    let mut exclude = camino::Utf8PathBuf::from(path_text.trim());
    if exclude.is_relative() {
        exclude = root.join(exclude);
    }
    if let Some(parent) = exclude.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }

    let current = std::fs::read_to_string(&exclude).unwrap_or_default();
    if current.lines().any(|line| line.trim() == ".forgra/") {
        return;
    }

    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&exclude)
        .unwrap();
    if !current.ends_with('\n') && !current.is_empty() {
        use std::io::Write;

        writeln!(file).unwrap();
    }
    use std::io::Write;

    writeln!(file, ".forgra/").unwrap();
}

fn create_idle_pooled_worktree(
    root: &camino::Utf8Path,
    _task_id: Uuid,
    _step_id: &str,
) -> camino::Utf8PathBuf {
    ensure_forgra_excluded(root);
    let pool_root = worktree_pool_root(root);
    std::fs::create_dir_all(&pool_root).unwrap();

    let slot_id = Uuid::new_v4().to_string();
    let path = pool_root.join(&slot_id);
    run_git_status_at(root, ["worktree", "add", "--detach", path.as_str(), "HEAD"]).unwrap();

    let now = OffsetDateTime::now_utc();
    let metadata = FixtureWorktreeSlotMetadata {
        id: slot_id.clone(),
        owner: None,
        created_at: now,
        updated_at: now,
        last_released_at: Some(now),
    };
    let metadata_path = pool_root.join(format!("{slot_id}.json"));
    std::fs::write(
        metadata_path,
        serde_json::to_string_pretty(&metadata).unwrap(),
    )
    .unwrap();
    path
}

fn init_git_repo(root: &camino::Utf8Path) {
    run_git_status_at(root, ["init"]).unwrap();
    run_git_status_at(root, ["config", "core.autocrlf", "false"]).unwrap();
    run_git_status_at(root, ["config", "user.email", "test@example.invalid"]).unwrap();
    run_git_status_at(root, ["config", "user.name", "Forgra Test"]).unwrap();
    std::fs::write(root.join("README.md"), "initial\n").unwrap();
    run_git_status_at(root, ["add", "."]).unwrap();
    run_git_status_at(root, ["commit", "-m", "initial"]).unwrap();
}

fn completed_step_metadata(step: &Step, artifact: &str) -> StepTaskMetadata {
    let mut metadata = StepTaskMetadata::pending(step);
    metadata.status = StepStatus::Completed;
    metadata.attempts = 1;
    metadata.artifact = Some(artifact.to_owned());
    metadata.completed_at = Some(OffsetDateTime::now_utc());
    metadata
}

fn waiting_step_metadata(step: &Step) -> StepTaskMetadata {
    let mut metadata = StepTaskMetadata::pending(step);
    metadata.status = StepStatus::WaitingForUser;
    metadata.attempts = 1;
    metadata
}

fn blocked_step_metadata(step: &Step, artifact: &str, error: &str) -> StepTaskMetadata {
    let mut metadata = completed_step_metadata(step, artifact);
    metadata.status = StepStatus::Blocked;
    metadata.error = Some(error.to_owned());
    metadata
}

fn seed_conflict_resolution_question(root: &camino::Utf8Path) -> Uuid {
    let tests_step = Step::tool::<RunTestsResult>(
        "tests",
        ToolSpec::RunTests {
            commands: vec![vec![
                "git".to_owned(),
                "forgra-intentional-failure".to_owned(),
            ]],
        },
        Vec::new(),
        StepMode::ReadOnly,
    )
    .unwrap();
    let mut git_step = Step::tool::<CommitMessage>(
        "git",
        ToolSpec::Git {
            tests_step: "tests".to_owned(),
            commands: vec![vec![
                "git".to_owned(),
                "forgra-intentional-failure".to_owned(),
            ]],
        },
        vec!["tests".to_owned()],
        StepMode::Mutating,
    )
    .unwrap();
    git_step.prompt_catalog_id = "workflow.plan_implement_review.git".to_owned();
    let mut metadata =
        TaskMetadata::new("workflow", root.to_path_buf(), None, TaskKind::Workflow, 1);
    metadata.runtime_options = Some(Default::default());
    metadata.prompt_snapshot = Some(Box::new(
        PromptCatalog::load_from_owner(root)
            .unwrap()
            .snapshot_for_workflow("plan_implement_review"),
    ));
    metadata.status = TaskStatus::WaitingForUser;
    metadata.steps = vec![
        completed_step_metadata(&tests_step, "artifacts/tests.json"),
        waiting_step_metadata(&git_step),
    ];
    metadata.graph = Some(
        WorkflowGraph::builder()
            .steps([tests_step, git_step])
            .final_step("git")
            .build()
            .unwrap(),
    );
    let task_id = metadata.id;
    let store = ArtifactStore::create(root, &metadata).unwrap();
    store
        .write_artifact(
            "tests",
            &serde_json::json!({"passed": true, "summary": "ok", "commands": []}),
            &serde_json::json!({"type": "object"}),
        )
        .unwrap();
    store.write_logs("git", "", "").unwrap();
    store
        .write_question(
            "git",
            &serde_json::json!({
                "task_id": task_id,
                "step_id": "git",
                "question": "Conflict resolution completed. Continue or stop the workflow.",
                "presentation": UserQuestionPresentation::GitConflictResolution {
                    step: "git".to_owned()
                },
                "output_schema": {"type": "object"}
            }),
        )
        .unwrap();
    task_id
}

fn seed_blocked_generic_checkpoint(root: &camino::Utf8Path) -> Uuid {
    let source_step = Step::harness::<GateResult>(
        "source",
        HarnessKind::FakeCodex,
        "workflow.ask.ask",
        Vec::new(),
        StepMode::ReadOnly,
        std::time::Duration::from_secs(1),
        PermissionPosture::ReadOnly,
    )
    .unwrap();
    let gate_step = Step::tool::<GateResult>(
        "gate",
        ToolSpec::Gate {
            artifact: "source".to_owned(),
        },
        vec!["source".to_owned()],
        StepMode::ReadOnly,
    )
    .unwrap()
    .with_automation(StepAutomationMode::Manual);
    let mut metadata =
        TaskMetadata::new("workflow", root.to_path_buf(), None, TaskKind::Workflow, 1);
    metadata.runtime_options = Some(Default::default());
    metadata.prompt_snapshot = Some(Box::new(
        PromptCatalog::load_from_owner(root)
            .unwrap()
            .snapshot_for_workflow("ask"),
    ));
    metadata.status = TaskStatus::Blocked;
    metadata.steps = vec![
        completed_step_metadata(&source_step, "artifacts/source.json"),
        blocked_step_metadata(
            &gate_step,
            "artifacts/gate.json",
            "checkpoint blocked the workflow",
        ),
    ];
    metadata.graph = Some(
        WorkflowGraph::builder()
            .steps([source_step, gate_step])
            .final_step("gate")
            .build()
            .unwrap(),
    );
    let task_id = metadata.id;
    let store = ArtifactStore::create(root, &metadata).unwrap();
    store
        .write_artifact(
            "source",
            &serde_json::json!({"passed": true, "summary": "ok"}),
            &serde_json::json!({"type": "object"}),
        )
        .unwrap();
    store
        .write_artifact(
            "gate",
            &serde_json::json!({"passed": true, "summary": "ok"}),
            &serde_json::json!({"type": "object"}),
        )
        .unwrap();
    task_id
}

fn queue_item() -> QueueItem {
    let now = OffsetDateTime::now_utc();
    QueueItem {
        id: Uuid::new_v4(),
        kind: QueueItemKind::GitCommand {
            args: vec!["reset".to_owned(), "--hard".to_owned()],
            queue_commit: false,
            stage_all: false,
        },
        status: QueueItemStatus::Failed,
        phase: QueuePhase::RunningGit,
        source: QueueItemSource::User {
            label: "/git".to_owned(),
        },
        created_at: now,
        updated_at: now,
        started_at: Some(now),
        completed_at: Some(now),
        warnings: vec!["Check".to_owned()],
        prompt_snapshot: None,
        generated_commit_message: Some(QueueCommitMessage {
            subject: "Subject".to_owned(),
            body: Some("Body".to_owned()),
        }),
        task_delivery_rehearsal: None,
        conflict_resolution: None,
        cancelled_by_user: false,
        ai_conflict_recovery_attempted: false,
        ai_conflict_recovery_conflicted_paths: Vec::new(),
        error: Some("Failed".to_owned()),
        confirmed: false,
    }
}

#[cfg(unix)]
#[test]
fn unix_tui_sigterm_restores_terminal_and_removes_owner_file() {
    use std::io::{Read as _, Write as _};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    use portable_pty::{CommandBuilder, PtySize, native_pty_system};

    let temp = tempdir().unwrap();
    let root = utf8_path_buf(temp.path().to_path_buf(), "temp root").unwrap();
    run_git_status_at(&root, ["init", "--initial-branch=main"]).unwrap();

    let pair = native_pty_system()
        .openpty(PtySize {
            rows: 30,
            cols: 120,
            pixel_width: 0,
            pixel_height: 0,
        })
        .unwrap();
    let mut command = CommandBuilder::new(env!("CARGO_BIN_EXE_forgra"));
    command.arg("tui");
    command.cwd(root.as_str());
    command.env("TERM", "xterm-256color");
    command.env("COLORTERM", "truecolor");

    let mut child = pair.slave.spawn_command(command).unwrap();
    let pid = child.process_id().expect("Unix PTY child PID") as libc::pid_t;
    let mut reader = pair.master.try_clone_reader().unwrap();
    let mut writer = pair.master.take_writer().unwrap();
    drop(pair.slave);

    let captured = Arc::new(Mutex::new(Vec::<u8>::new()));
    let reader_captured = Arc::clone(&captured);
    let reader_handle = std::thread::spawn(move || {
        let mut buf = [0_u8; 4096];
        let mut pending = Vec::new();
        while let Ok(count) = reader.read(&mut buf) {
            if count == 0 {
                break;
            }
            let chunk = &buf[..count];
            reader_captured.lock().unwrap().extend_from_slice(chunk);
            pending.extend_from_slice(chunk);
            while let Some(pos) = pending.windows(4).position(|window| window == b"\x1b[6n") {
                let _ = writer.write_all(b"\x1b[1;1R");
                let _ = writer.flush();
                pending.drain(..pos + 4);
            }
            if pending.len() > 3 {
                let keep = pending.len() - 3;
                pending.drain(..keep);
            }
        }
    });

    let owner_path = root.join(".forgra").join("tui-owner.json");
    let startup_deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let saw_dashboard = {
            let bytes = captured.lock().unwrap();
            bytes
                .windows(b"Dashboard".len())
                .any(|window| window == b"Dashboard")
        };
        if owner_path.is_file() && saw_dashboard {
            break;
        }
        if let Some(status) = child.try_wait().unwrap() {
            panic!(
                "TUI exited early during startup: code={} signal={:?}",
                status.exit_code(),
                status.signal()
            );
        }
        assert!(
            Instant::now() < startup_deadline,
            "TUI did not initialize before timeout; owner_exists={}",
            owner_path.is_file()
        );
        std::thread::sleep(Duration::from_millis(25));
    }

    assert_eq!(unsafe { libc::kill(pid, libc::SIGTERM) }, 0);

    let exit_deadline = Instant::now() + Duration::from_secs(10);
    let exit_status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        assert!(
            Instant::now() < exit_deadline,
            "TUI did not exit cleanly after SIGTERM"
        );
        std::thread::sleep(Duration::from_millis(25));
    };
    drop(pair.master);
    let _ = reader_handle.join();

    assert!(
        exit_status.success(),
        "expected clean exit after SIGTERM, got code={} signal={:?}",
        exit_status.exit_code(),
        exit_status.signal()
    );
    assert!(
        !owner_path.exists(),
        "expected .forgra/tui-owner.json to be removed on SIGTERM"
    );

    let crashes_dir = root.join(".forgra").join("crashes");
    if crashes_dir.exists() {
        let crash_files: Vec<_> = std::fs::read_dir(&crashes_dir)
            .unwrap()
            .filter_map(Result::ok)
            .collect();
        assert!(
            crash_files.is_empty(),
            "unexpected crash reports written after SIGTERM: {crash_files:?}"
        );
    }

    let bytes = captured.lock().unwrap();
    assert!(
        bytes
            .windows(b"\x1b[?1049l".len())
            .any(|window| window == b"\x1b[?1049l"),
        "expected LeaveAlternateScreen restore sequence in PTY output"
    );
    assert!(
        bytes
            .windows(b"\x1b[?1006l".len())
            .any(|window| window == b"\x1b[?1006l"),
        "expected mouse capture disable sequence in PTY output"
    );
    assert!(
        bytes
            .windows(b"\x1b[?2004l".len())
            .any(|window| window == b"\x1b[?2004l"),
        "expected bracketed paste disable sequence in PTY output"
    );
}
