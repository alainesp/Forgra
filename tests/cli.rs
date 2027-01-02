#[path = "support/muse.rs"]
mod muse;
mod support;
use std::path::{Path, PathBuf};

use assert_cmd::Command;
use forgra::artifacts::{ArtifactStore, TaskKind, TaskMetadata, utf8_path_buf};
use forgra::queue::{
    QueueCommitMessage, QueueConflictResolutionMetadata, QueueItem, QueueItemKind, QueueItemSource,
    QueueItemStatus, QueuePhase, QueueStore, QueueTaskDeliveryRehearsalMetadata,
};
use predicates::prelude::*;
use time::OffsetDateTime;
use uuid::Uuid;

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

fn forgra() -> Command {
    let mut command = Command::cargo_bin("forgra").unwrap();
    command.env(
        "GIT_CEILING_DIRECTORIES",
        support::git_ceiling_directories_value(),
    );
    command
}

struct CliWorkspace {
    _temp: support::TestTempDir,
    root: camino::Utf8PathBuf,
}

impl CliWorkspace {
    fn new() -> Self {
        let temp = support::TestTempDir::new().unwrap();
        let root = utf8_path_buf(temp.path().to_path_buf(), "test root").unwrap();
        let root = forgra::artifacts::normalize_existing_dir(&root, "test root").unwrap();
        Self { _temp: temp, root }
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
    check_unix_tui_shutdown(libc::SIGTERM);
}

#[cfg(unix)]
#[test]
fn unix_tui_hangup_restores_terminal_and_removes_owner_file() {
    check_unix_tui_shutdown(libc::SIGHUP);
}

#[cfg(unix)]
fn run_git_status_at<const N: usize>(
    root: &camino::Utf8Path,
    args: [&str; N],
) -> Result<(), String> {
    let label = args.join(" ");
    let output = std::process::Command::new("git")
        .env(
            "GIT_CEILING_DIRECTORIES",
            support::git_ceiling_directories_value(),
        )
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

#[cfg(unix)]
fn check_unix_tui_shutdown(signal: libc::c_int) {
    for args in [&[][..], &["tui"][..]] {
        check_unix_tui_shutdown_case(signal, args);
    }
}

#[cfg(unix)]
fn check_unix_tui_shutdown_case(signal: libc::c_int, args: &[&str]) {
    use std::io::{Read as _, Write as _};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    use portable_pty::{CommandBuilder, PtySize, native_pty_system};

    const IDLE_TITLE: &[u8] = b"\x1b]0;Forgra\x07";
    const EMPTY_TITLE: &[u8] = b"\x1b]0;\x07";
    const ONBOARDING: &[u8] = b"Onboarding";

    fn find_bytes(haystack: &[u8], needle: &[u8], start: usize) -> Option<usize> {
        haystack[start..]
            .windows(needle.len())
            .position(|window| window == needle)
            .map(|offset| start + offset)
    }

    fn post_frame_title(bytes: &[u8]) -> Option<usize> {
        let onboarding = find_bytes(bytes, ONBOARDING, 0)?;
        find_bytes(bytes, IDLE_TITLE, onboarding + ONBOARDING.len())
    }

    fn count_bytes(haystack: &[u8], needle: &[u8]) -> usize {
        haystack
            .windows(needle.len())
            .filter(|window| *window == needle)
            .count()
    }

    let launch = if args.is_empty() {
        "forgra".to_owned()
    } else {
        format!("forgra {}", args.join(" "))
    };
    let temp = support::TestTempDir::new().unwrap();
    let root = utf8_path_buf(temp.path().to_path_buf(), "temp root").unwrap();
    run_git_status_at(&root, ["init", "--initial-branch=main"]).unwrap();
    // Start as a new user without probing installed provider CLIs or updating
    // the developer's project registry.
    let home = support::TestTempDir::new().unwrap();
    std::os::unix::fs::symlink(which::which("git").unwrap(), home.path().join("git")).unwrap();

    let pair = native_pty_system()
        .openpty(PtySize {
            rows: 30,
            cols: 120,
            pixel_width: 0,
            pixel_height: 0,
        })
        .unwrap();
    let mut command = CommandBuilder::new(env!("CARGO_BIN_EXE_forgra"));
    command.args(args);
    command.cwd(root.as_str());
    command.env("TERM", "xterm-256color");
    command.env("COLORTERM", "truecolor");
    command.env("HOME", home.path());
    command.env("PATH", home.path());
    command.env(
        "GIT_CEILING_DIRECTORIES",
        support::git_ceiling_directories_value(),
    );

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
        let mut escaped_setup = false;
        while let Ok(count) = reader.read(&mut buf) {
            if count == 0 {
                break;
            }
            let chunk = &buf[..count];
            let send_escape = {
                let mut bytes = reader_captured.lock().unwrap();
                bytes.extend_from_slice(chunk);
                if !escaped_setup && post_frame_title(&bytes).is_some() {
                    // Delay dismissing the first-run overlay until the initial
                    // frame has emitted its own Forgra title. The overlay covers
                    // the Dashboard at this PTY size.
                    escaped_setup = true;
                    true
                } else {
                    false
                }
            };
            if send_escape {
                writer.write_all(b"\x1b").unwrap();
                writer.flush().unwrap();
            }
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
        let (saw_post_frame_title, idle_titles, saw_onboarding, saw_dashboard) = {
            let bytes = captured.lock().unwrap();
            let post_frame_title = post_frame_title(&bytes);
            (
                post_frame_title.is_some(),
                count_bytes(&bytes, IDLE_TITLE),
                find_bytes(&bytes, ONBOARDING, 0).is_some(),
                post_frame_title
                    .and_then(|title| find_bytes(&bytes, b"Dashboard", title))
                    .is_some(),
            )
        };
        if owner_path.is_file() && saw_dashboard {
            break;
        }
        if let Some(status) = child.try_wait().unwrap() {
            panic!(
                "TUI ({launch}) exited early during startup: code={} signal={:?} idle_titles={idle_titles} onboarding={saw_onboarding} post_frame_title={saw_post_frame_title} dashboard={saw_dashboard}",
                status.exit_code(),
                status.signal()
            );
        }
        if Instant::now() >= startup_deadline {
            let _ = child.kill();
            panic!(
                "TUI ({launch}) did not initialize before timeout; owner_exists={} idle_titles={idle_titles} onboarding={saw_onboarding} post_frame_title={saw_post_frame_title} dashboard={saw_dashboard}",
                owner_path.is_file()
            );
        }
        std::thread::sleep(Duration::from_millis(25));
    }

    assert_eq!(unsafe { libc::kill(pid, signal) }, 0);

    let exit_deadline = Instant::now() + Duration::from_secs(10);
    let exit_status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if Instant::now() >= exit_deadline {
            let _ = child.kill();
            panic!("TUI ({launch}) did not exit cleanly after signal {signal}");
        }
        std::thread::sleep(Duration::from_millis(25));
    };
    drop(pair.master);
    reader_handle.join().expect("PTY reader panicked");

    assert!(
        exit_status.success(),
        "expected clean exit for {launch} after signal {signal}, got code={} signal={:?}",
        exit_status.exit_code(),
        exit_status.signal()
    );
    assert!(
        !owner_path.exists(),
        "expected .forgra/tui-owner.json to be removed for {launch} on signal {signal}"
    );

    let crashes_dir = root.join(".forgra").join("crashes");
    if crashes_dir.exists() {
        let crash_files: Vec<_> = std::fs::read_dir(&crashes_dir)
            .unwrap()
            .filter_map(Result::ok)
            .collect();
        assert!(
            crash_files.is_empty(),
            "unexpected crash reports written for {launch} after signal {signal}: {crash_files:?}"
        );
    }

    let bytes = captured.lock().unwrap();
    assert!(
        find_bytes(&bytes, b"\x1b[?1049l", 0).is_some(),
        "expected LeaveAlternateScreen restore sequence in PTY output for {launch}"
    );
    assert!(
        find_bytes(&bytes, b"\x1b[?1006l", 0).is_some(),
        "expected mouse capture disable sequence in PTY output for {launch}"
    );
    assert!(
        find_bytes(&bytes, b"\x1b[?2004l", 0).is_some(),
        "expected bracketed paste disable sequence in PTY output for {launch}"
    );
    let first_title = find_bytes(&bytes, IDLE_TITLE, 0)
        .unwrap_or_else(|| panic!("expected setup Forgra title in PTY output for {launch}"));
    let onboarding = find_bytes(&bytes, ONBOARDING, 0)
        .unwrap_or_else(|| panic!("expected Onboarding marker in PTY output for {launch}"));
    let second_title = post_frame_title(&bytes)
        .unwrap_or_else(|| panic!("expected title after Onboarding for {launch}"));
    let dashboard = find_bytes(&bytes, b"Dashboard", second_title)
        .unwrap_or_else(|| panic!("expected Dashboard redraw after post-frame title for {launch}"));
    assert!(
        first_title < onboarding,
        "expected setup Forgra title before Onboarding for {launch}"
    );
    assert!(
        find_bytes(&bytes, EMPTY_TITLE, dashboard).is_some(),
        "expected terminal title clear after Dashboard redraw for {launch}"
    );
    assert_eq!(
        count_bytes(&bytes, IDLE_TITLE),
        2,
        "expected exactly two idle Forgra titles across startup and redraws for {launch}"
    );
    assert_eq!(
        count_bytes(&bytes, EMPTY_TITLE),
        1,
        "expected exactly one empty terminal title clear sequence for {launch}"
    );
}
