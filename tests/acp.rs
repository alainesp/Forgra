mod support;
use serde_json::{Value, json};
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use tempfile::TempDir;

struct Workspace {
    _temp: TempDir,
    root: PathBuf,
    paths: OsString,
    records: PathBuf,
    edit_before_permission: bool,
}

impl Workspace {
    fn new() -> Self {
        Self::with_approval_policy("ask_user")
    }

    fn with_approval_policy(policy: &str) -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("workspace");
        let bin = temp.path().join("bin");
        fs::create_dir_all(root.join(".forgra")).unwrap();
        fs::create_dir(&bin).unwrap();
        let paths = support::install(&bin, &["agy"]);
        let records = temp.path().join("calls.jsonl");
        fs::write(root.join(".forgra/config.json"),json!({"harnesses":{"enabled":["agy"]},"harness_profiles":{"gemini":{"harness":"agy","approval_policy":policy,"model":"Gemini 3.5 Flash"}},"roles":{"ask":"gemini","plan":"gemini","implement":"gemini","review":"gemini","git":"gemini","git_conflict_resolution":"gemini"}}).to_string()).unwrap();
        for args in [
            &["init", "-q"][..],
            &["config", "core.autocrlf", "false"],
            &["config", "user.name", "Test"],
            &["config", "user.email", "test@example.invalid"],
            &["commit", "--allow-empty", "-qm", "baseline"],
        ] {
            assert!(
                Command::new("git")
                    .current_dir(&root)
                    .args(args)
                    .status()
                    .unwrap()
                    .success()
            );
        }
        Self {
            _temp: temp,
            root,
            paths,
            records,
            edit_before_permission: true,
        }
    }
    fn run_with_env(&self, args: &[&str], extra_env: &[(&str, &str)]) -> Value {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_forgra"));
        cmd.current_dir(&self.root)
            .env("PATH", &self.paths)
            .env("FORGRA_FAKE_AGENT_RECORD", &self.records)
            .env("FORGRA_FAKE_AGENT_MODE", "integration")
            .env(
                "FORGRA_FAKE_ACP_PARTIAL",
                if self.edit_before_permission {
                    "1"
                } else {
                    "no-edit"
                },
            )
            .args(args);
        for (key, value) in extra_env {
            cmd.env(key, value);
        }
        let out = cmd.output().unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice(&out.stdout).unwrap()
    }
    fn run(&self, args: &[&str], action: Option<&str>) -> Value {
        let extra = action
            .map(|a| vec![("FORGRA_FAKE_ACP_READ_PATH", a)])
            .unwrap_or_default();
        self.run_with_env(args, &extra)
    }
}

#[test]
fn acp_full_access_plan_grants_ten_commands_and_pauses_only_for_the_planning_question() {
    let ws = Workspace::with_approval_policy("full_access");
    let first = ws.run(
        &[
            "task",
            "run",
            "plan_implement_review",
            "--target",
            ".",
            "--user-prompt",
            "FORGRA_ACP_PLANNING_QUESTION",
            "--json",
        ],
        None,
    );
    assert_eq!(first["status"], "waiting_for_user", "{first}");
    let id = first["task_id"].as_str().unwrap();
    let dir = Path::new(first["task_dir"].as_str().unwrap());
    let metadata =
        || serde_json::from_slice::<Value>(&fs::read(dir.join("task.json")).unwrap()).unwrap();
    let before = metadata();
    let step = &before["steps"][0];
    assert_eq!(step["id"], "plan");
    let pending: Value = serde_json::from_slice(
        &fs::read(dir.join(step["pending_question"].as_str().unwrap())).unwrap(),
    )
    .unwrap();
    assert_eq!(pending["question_kind"], "acp_form");
    assert!(
        pending["question"]
            .as_str()
            .unwrap()
            .contains("Which file should the plan cover?")
    );
    ws.run(
        &[
            "task",
            "answer",
            id,
            "plan",
            "--answer-json",
            r#"{"file":"README.md"}"#,
            "--json",
        ],
        None,
    );
    ws.run(&["task", "resume", id, "--json"], None);
    let after = metadata();
    let plan = &after["steps"][0];
    let classification =
        &after["step_executions"].as_array().unwrap().last().unwrap()["difficulty"];
    assert_eq!(classification["difficulty"], "low", "{classification}");
    assert_eq!(
        plan["latest_harness_invocation"]["status"], "completed",
        "{plan}"
    );
    assert_eq!(
        fs::read_to_string(dir.join(plan["artifact"].as_str().unwrap()))
            .unwrap()
            .trim(),
        "Plan for README.md"
    );

    let records = fs::read_to_string(ws.records).unwrap();
    let launches: Vec<_> = records
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap()["args"].take())
        .filter(|args| args[0] == "acp")
        .collect();
    assert_eq!(
        launches,
        vec![
            json!(["acp", "--dangerously-skip-permissions"]),
            json!(["acp", "--dangerously-skip-permissions"]),
            json!(["acp", "--sandbox"]),
        ]
    );
}

#[test]
fn ask_answers_directly_and_retry_preserves_the_first_answer() {
    let ws = Workspace::new();
    let answer = ws.run(&["ask", "Explain the repository", "--json"], None);
    assert_eq!(answer["status"], "completed", "{answer}");
    assert_eq!(answer["answer"], "Gemini ACP response");
    assert_eq!(answer["artifact"], "01-ask/output.md");
    let dir = Path::new(answer["task_dir"].as_str().unwrap());
    assert!(!dir.join("01-plan").exists());
    let first = dir.join("01-ask/output.md");
    let original = fs::read_to_string(&first).unwrap();
    assert_eq!(original.trim(), "Gemini ACP response");
    let id = answer["task_id"].as_str().unwrap();
    let retry = ws.run(&["task", "retry-step", id, "ask", "--json"], None);
    assert_eq!(retry["status"], "completed", "{retry}");
    assert!(retry.get("answer").is_none());
    assert_eq!(fs::read_to_string(first).unwrap(), original);
    assert!(dir.join("02-ask/output.md").exists());
}

#[test]
fn acp_permission_survives_restart_and_changed_action_needs_a_fresh_answer() {
    let ws = Workspace::new();
    let first = ws.run(
        &[
            "task",
            "run",
            "ask",
            "--target",
            ".",
            "--user-prompt",
            "FORGRA_ACP_PERMISSION",
            "--json",
        ],
        None,
    );
    assert_eq!(first["status"], "waiting_for_user", "{first}");
    let id = first["task_id"].as_str().unwrap();
    let dir = Path::new(first["task_dir"].as_str().unwrap());
    let metadata: Value =
        serde_json::from_slice(&fs::read(dir.join("task.json")).unwrap()).unwrap();
    let reports = metadata["steps"][0]["request_usage"].as_array().unwrap();
    assert_eq!(reports.len(), 1);
    assert_eq!(reports[0]["reported_turn_usd"], 0.20);
    assert_eq!(reports[0]["model"], "Gemini 3.5 Flash");
    assert!(metadata["steps"][0]["usage"].is_null());
    let step = metadata["steps"][0]["id"].as_str().unwrap();
    assert_eq!(step, "ask");
    let answer = [
        "task",
        "answer",
        id,
        step,
        "--answer-json",
        r#"{"optionId":"this-one"}"#,
        "--json",
    ];
    assert_eq!(ws.run(&answer, None)["status"], "stopped");
    let changed = ws.run(&["task", "resume", id, "--json"], Some("Cargo.toml"));
    assert_eq!(changed["status"], "waiting_for_user", "{changed}");
    assert_eq!(ws.run(&answer, None)["status"], "stopped");
    let finished = ws.run(&["task", "resume", id, "--json"], Some("Cargo.toml"));
    assert_eq!(finished["status"], "completed", "{finished}");
    assert!(finished.get("answer").is_none());
    let metadata: Value =
        serde_json::from_slice(&fs::read(dir.join("task.json")).unwrap()).unwrap();
    let reports = metadata["steps"][0]["request_usage"].as_array().unwrap();
    let reported_sum: f64 = reports
        .iter()
        .filter_map(|r| r["reported_turn_usd"].as_f64())
        .sum();
    assert!((reported_sum - 0.32).abs() < 1e-9, "{reports:?}");
    assert_eq!(metadata["steps"][0]["usage"]["tokens_read"], 10);
    let pause = fs::read_dir(dir)
        .unwrap()
        .flatten()
        .map(|f| f.path())
        .find(|p| {
            p.file_name().unwrap().to_string_lossy().starts_with("acp-")
                && !p.to_string_lossy().ends_with("session.json")
        })
        .unwrap();
    let saved: Value = serde_json::from_slice(&fs::read(pause).unwrap()).unwrap();
    assert_eq!(saved["consumed"], true);
    assert_eq!(saved["completed"], true);
    assert!(fs::read_to_string(ws.records).unwrap().contains("acp"));
}

fn pause_implementation(ws: &Workspace) -> Value {
    let plan = ws.run(
        &[
            "task",
            "run",
            "plan_implement_review",
            "--target",
            ".",
            "--user-prompt",
            "Implement the test change",
            "--json",
        ],
        None,
    );
    let id = plan["task_id"].as_str().unwrap();
    ws.run(&["task", "answer", id, "plan", "--accept", "--json"], None);
    let paused = ws.run(&["task", "resume", id, "--json"], None);
    assert_eq!(paused["status"], "waiting_for_user", "{paused}");
    paused
}

fn answer_implementation_permission(ws: &Workspace, id: &str) {
    ws.run(
        &[
            "task",
            "answer",
            id,
            "implement",
            "--answer-json",
            r#"{"optionId":"this-one"}"#,
            "--json",
        ],
        None,
    );
}

#[test]
fn native_acp_implementation_uses_manual_mode_to_recover_saved_answer() {
    let ws = Workspace::with_approval_policy("provider_auto");
    let paused = pause_implementation(&ws);
    let id = paused["task_id"].as_str().unwrap();
    let dir = Path::new(paused["task_dir"].as_str().unwrap());
    let approval = || {
        let task: Value =
            serde_json::from_slice(&fs::read(dir.join("task.json")).unwrap()).unwrap();
        let execution = task["step_executions"]
            .as_array()
            .unwrap()
            .iter()
            .rev()
            .find(|s| s["step_id"] == "implement")
            .unwrap();
        let path = dir
            .join(execution["execution_dir"].as_str().unwrap())
            .join("harness-invocations.json");
        let audits: Vec<Value> = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        let audit = audits.last().unwrap();
        assert_eq!(audit["requested_approval"], "provider_auto");
        audit["actual"]["approval"].clone()
    };
    let first = approval();
    assert_eq!(first["effective"], "provider_auto", "{first}");
    assert_eq!(first["provider_setting"], "auto");
    assert_eq!(first["provider_sandbox"], "--sandbox");
    answer_implementation_permission(&ws, id);
    ws.run(&["task", "resume", id, "--json"], None);
    let recovered = approval();
    assert_eq!(recovered["effective"], "ask_user", "{recovered}");
    assert_eq!(recovered["provider_setting"], "default");
    assert_eq!(recovered["provider_sandbox"], "--sandbox");
    assert!(recovered.get("review_blocked").is_none());
}

#[test]
fn native_acp_saved_denial_without_edits_stops_automatic_repair() {
    let mut ws = Workspace::with_approval_policy("provider_auto");
    ws.edit_before_permission = false;
    let paused = pause_implementation(&ws);
    let id = paused["task_id"].as_str().unwrap();
    ws.run(
        &[
            "task",
            "answer",
            id,
            "implement",
            "--answer-json",
            r#"{"optionId":"deny"}"#,
            "--json",
        ],
        None,
    );
    let prompt_count = || {
        fs::read_to_string(&ws.records)
            .unwrap()
            .matches("acp-prompt")
            .count()
    };
    let before = prompt_count();
    let stopped = ws.run(&["task", "resume", id, "--json"], None);
    assert_eq!(prompt_count(), before + 1);
    assert_eq!(stopped["status"], "stopped", "{stopped}");
    let dir = Path::new(paused["task_dir"].as_str().unwrap());
    let task: Value = serde_json::from_slice(&fs::read(dir.join("task.json")).unwrap()).unwrap();
    let implement = task["steps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["id"] == "implement")
        .unwrap();
    assert_eq!(
        implement["retry_state"]["structured_repair_retries_used"], 0,
        "{implement}"
    );
    assert!(
        implement["error"]
            .as_str()
            .unwrap()
            .contains("without producing any worktree changes")
    );
}

#[test]
fn acp_resume_finishes_interrupted_implementation_replay_at_current_head() {
    fn git(cwd: &Path, args: &[&str]) -> Vec<u8> {
        let output = Command::new("git")
            .current_dir(cwd)
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        output.stdout
    }

    let ws = Workspace::new();
    let paused = pause_implementation(&ws);
    let id = paused["task_id"].as_str().unwrap();
    let dir = Path::new(paused["task_dir"].as_str().unwrap());
    let task: Value = serde_json::from_slice(&fs::read(dir.join("task.json")).unwrap()).unwrap();
    let implement = task["steps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["id"] == "implement")
        .unwrap();
    let worktree = Path::new(implement["worktree"].as_str().unwrap());
    let execution = task["step_executions"]
        .as_array()
        .unwrap()
        .iter()
        .rev()
        .find(|s| s["step_id"] == "implement")
        .unwrap();
    answer_implementation_permission(&ws, id);

    fs::write(worktree.join("repair.txt"), "newer repair\n").unwrap();
    git(
        &ws.root,
        &["commit", "--allow-empty", "-qm", "advance before resume"],
    );
    let head = String::from_utf8(git(&ws.root, &["rev-parse", "HEAD"])).unwrap();
    // Recreate a stop immediately after preflight saved the dirty diff and reset the worktree.
    let retry_patch = dir
        .join(execution["execution_dir"].as_str().unwrap())
        .join("retry-preflight.patch");
    git(worktree, &["add", "-N", "."]);
    fs::write(
        &retry_patch,
        git(worktree, &["diff", "--binary", "HEAD", "--"]),
    )
    .unwrap();
    git(worktree, &["reset", "--hard", head.trim()]);
    assert!(!worktree.join("repair.txt").exists());

    ws.run(&["task", "resume", id, "--json"], None);
    assert_eq!(
        fs::read_to_string(worktree.join("repair.txt")).unwrap(),
        "newer repair\n"
    );
    assert!(!retry_patch.exists());
    assert!(!ws.root.join("repair.txt").exists());
}

#[test]
fn acp_implementation_releases_the_runner_and_preserves_partial_edits_across_resume() {
    let ws = Workspace::new();
    let paused = pause_implementation(&ws);
    let id = paused["task_id"].as_str().unwrap();
    let dir = Path::new(paused["task_dir"].as_str().unwrap());
    let metadata =
        || serde_json::from_slice::<Value>(&fs::read(dir.join("task.json")).unwrap()).unwrap();
    let m = metadata();
    let step = m["steps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["id"] == "implement")
        .unwrap();
    let pending: Value = serde_json::from_slice(
        &fs::read(dir.join(step["pending_question"].as_str().unwrap())).unwrap(),
    )
    .unwrap();
    assert_eq!(pending["question_kind"], "acp_permission");
    let files = Command::new("git")
        .current_dir(step["worktree"].as_str().unwrap())
        .args(["ls-files", "--others", "--exclude-standard"])
        .output()
        .unwrap();
    let partial_file = String::from_utf8(files.stdout).unwrap();
    let name = partial_file.trim();
    assert!(!name.is_empty() && !ws.root.join(name).exists());
    answer_implementation_permission(&ws, id);
    ws.run(&["task", "resume", id, "--json"], None);
    let m = metadata();
    let step = m["steps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["id"] == "implement")
        .unwrap();
    assert_eq!(
        step["latest_harness_invocation"]["status"], "completed",
        "{step}"
    );
    assert!(dir.join(step["patch"].as_str().unwrap()).is_file());
    assert!(!ws.root.join(name).exists());
    // Advancing the target creates an add/add conflict in the lifecycle refresh before tests.
    fs::write(ws.root.join(name), "target version\n").unwrap();
    for args in [
        vec!["add", "--", name],
        vec!["commit", "-qm", "advance target"],
    ] {
        assert!(
            Command::new("git")
                .current_dir(&ws.root)
                .args(args)
                .status()
                .unwrap()
                .success()
        );
    }
    let tests = ws.run(
        &["task", "answer", id, "implement", "--accept", "--json"],
        None,
    );
    assert_eq!(tests["status"], "waiting_for_user", "{tests}");
    let checked = metadata();
    let step = checked["steps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["id"] == "tests")
        .unwrap();
    assert_eq!(step["status"], "waiting_for_user", "{step}");
    ws.run(
        &[
            "task",
            "answer",
            id,
            "tests",
            "--answer-json",
            r#"{"optionId":"this-one"}"#,
            "--json",
        ],
        None,
    );
    ws.run(&["task", "resume", id, "--json"], None);
    let checked = metadata();
    let step = checked["steps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["id"] == "tests")
        .unwrap();
    assert_eq!(step["status"], "completed", "{step}");
    assert_eq!(
        fs::read_to_string(ws.root.join(name)).unwrap(),
        "target version\n"
    );
    // This scenario needs the manual conflict checkpoint. CLI runs default to automatic Git.
    let mut task = metadata();
    task["runtime_options"]["step_automation_overrides"]["git"] = json!("manual");
    let saved = tempfile::NamedTempFile::new_in(dir).unwrap();
    serde_json::to_writer(saved.as_file(), &task).unwrap();
    saved.as_file().sync_all().unwrap();
    saved.persist(dir.join("task.json")).unwrap();
    fs::write(ws.root.join(name), "new target version\n").unwrap();
    assert!(
        Command::new("git")
            .current_dir(&ws.root)
            .args(["commit", "-qam", "advance again"])
            .status()
            .unwrap()
            .success()
    );
    let git = ws.run(
        &["task", "answer", id, "review", "--accept", "--json"],
        None,
    );
    assert_eq!(git["status"], "waiting_for_user", "{git}");
    let m = metadata();
    let execution = m["step_executions"]
        .as_array()
        .unwrap()
        .iter()
        .rev()
        .find(|e| e["step_id"] == "git")
        .unwrap();
    let execution = dir.join(execution["execution_dir"].as_str().unwrap());
    let original = fs::read(execution.join("original.patch")).unwrap();
    assert!(execution.join("pending-conflict.json").is_file());
    ws.run(
        &[
            "task",
            "answer",
            id,
            "git",
            "--answer-json",
            r#"{"optionId":"this-one"}"#,
            "--json",
        ],
        None,
    );
    let resolved = ws.run(&["task", "resume", id, "--json"], None);
    assert_eq!(resolved["status"], "waiting_for_user", "{resolved}");
    let m = metadata();
    let step = m["steps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["id"] == "git")
        .unwrap();
    let question: Value = serde_json::from_slice(
        &fs::read(dir.join(step["pending_question"].as_str().unwrap())).unwrap(),
    )
    .unwrap();
    assert!(
        question["question"]
            .as_str()
            .unwrap()
            .contains("Conflict resolution completed"),
        "{question} {}",
        step["error"]
    );
    assert_eq!(
        fs::read(execution.join("original.patch")).unwrap(),
        original
    );
    // Accept the git conflict checkpoint, then pause during git commit-message generation.
    // Resuming must preserve the worktree index so the saved ACP permission replays cleanly.
    let commit_paused = ws.run_with_env(
        &["task", "answer", id, "git", "--accept", "--json"],
        &[("FORGRA_FAKE_ACP_GIT_PERMISSION", "1")],
    );
    assert_eq!(
        commit_paused["status"], "waiting_for_user",
        "{commit_paused}"
    );
    ws.run(
        &[
            "task",
            "answer",
            id,
            "git",
            "--answer-json",
            r#"{"optionId":"this-one"}"#,
            "--json",
        ],
        None,
    );
    let completed = ws.run_with_env(
        &["task", "resume", id, "--json"],
        &[("FORGRA_FAKE_ACP_GIT_PERMISSION", "1")],
    );
    assert_eq!(completed["status"], "completed", "{completed}");
}
