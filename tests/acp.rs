#[path = "support/claude.rs"]
mod claude;
#[path = "support/muse.rs"]
mod muse;
mod support;
use serde_json::{Value, json};
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use tempfile::TempDir;

fn read_json_file(path: &Path) -> Value {
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}

fn task_metadata(dir: &Path) -> Value {
    read_json_file(&dir.join("task.json"))
}

fn saved_acp_session(dir: &Path) -> Value {
    let path = fs::read_dir(dir)
        .unwrap()
        .flatten()
        .map(|entry| entry.path())
        .find(|path| {
            path.file_name()
                .unwrap()
                .to_string_lossy()
                .ends_with(".session.json")
        })
        .expect("saved ACP session");
    read_json_file(&path)
}

struct Workspace {
    _temp: TempDir,
    root: PathBuf,
    paths: OsString,
    records: PathBuf,
    profile_name: &'static str,
    edit_before_permission: bool,
}

impl Workspace {
    fn new() -> Self {
        Self::with_approval_policy("ask_user")
    }

    fn with_approval_policy(policy: &str) -> Self {
        Self::with_profile(
            "agy",
            "gemini",
            json!({"harness":"agy","approval_policy":policy,"model":"Gemini 3.5 Flash"}),
        )
    }

    fn copilot() -> Self {
        Self::with_profile(
            "copilot",
            "pilot",
            json!({"harness":"copilot","model":"custom/Exact.ID","effort":"high","approval_policy":"ask_user"}),
        )
    }
    fn opencode() -> Self {
        Self::opencode_with_profile(json!({
            "harness": "opencode",
            "model": "opencode/deepseek-v4.1-flash-free",
            "approval_policy": "ask_user"
        }))
    }

    fn opencode_with_approval_policy(policy: &str) -> Self {
        Self::opencode_with_profile(json!({
            "harness": "opencode",
            "model": "opencode/deepseek-v4.1-flash-free",
            "approval_policy": policy
        }))
    }

    fn opencode_with_profile(profile: Value) -> Self {
        Self::with_profile("opencode", "ocode", profile)
    }

    fn with_profile(harness_id: &'static str, profile_name: &'static str, profile: Value) -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("workspace");
        let bin = temp.path().join("bin");
        fs::create_dir_all(root.join(".forgra")).unwrap();
        fs::create_dir(&bin).unwrap();
        let paths = support::install(&bin, &[harness_id]);
        let records = temp.path().join("calls.jsonl");
        let mut config = json!({
            "harnesses": {"enabled": [harness_id]},
            "harness_profiles": {},
            "roles": {}
        });
        config["harness_profiles"][profile_name] = profile;
        for role in [
            "ask",
            "plan",
            "implement",
            "review",
            "git",
            "git_conflict_resolution",
        ] {
            config["roles"][role] = json!(profile_name);
        }
        if harness_id == "copilot" {
            for role in [
                "implement_low",
                "implement_medium",
                "implement_high",
                "implement_xhigh",
                "review_low",
                "review_medium",
                "review_high",
                "review_xhigh",
                "classification",
                "replan",
            ] {
                config["roles"][role] = json!(profile_name);
            }
        }
        fs::write(root.join(".forgra/config.json"), config.to_string()).unwrap();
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
            profile_name,
            edit_before_permission: true,
        }
    }

    fn command(&self, args: &[&str], extra_env: &[(&str, &str)]) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_forgra"));
        cmd.current_dir(&self.root)
            .env("PATH", &self.paths)
            .env("LOCALAPPDATA", self._temp.path())
            .env("CLAUDE_CONFIG_DIR", self._temp.path().join("claude-home"))
            .env("COPILOT_HOME", self._temp.path().join("home"))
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
        cmd
    }

    fn run_with_env(&self, args: &[&str], extra_env: &[(&str, &str)]) -> Value {
        let out = self.command(args, extra_env).output().unwrap();
        assert!(
            out.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&out.stdout),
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

    fn run_json(&self, args: &[&str]) -> Value {
        self.run_with_env(args, &[])
    }

    fn trust_opencode(&self) -> Value {
        self.run_json(&["trust", "opencode", "--target", ".", "--json"])
    }

    fn rewrite_profile(&self, profile: Value) {
        let path = self.root.join(".forgra/config.json");
        let mut config: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        config["harness_profiles"][self.profile_name] = profile;
        fs::write(&path, config.to_string()).unwrap();
    }
}

#[test]
fn opencode_ask_uses_read_only_agent_and_records_provider_usage() {
    let ws = Workspace::opencode();
    let answer = ws.run_json(&["ask", "Explain the repository", "--json"]);
    assert_eq!(answer["status"], "completed", "{answer}");
    assert_eq!(answer["answer"], "OpenCode ACP response");
    let dir = Path::new(answer["task_dir"].as_str().unwrap());
    let metadata = task_metadata(dir);
    assert_eq!(metadata["acp_backed"], true, "{metadata}");
    assert_eq!(metadata["steps"][0]["harness"], "opencode");
    let reports = metadata["steps"][0]["request_usage"].as_array().unwrap();
    assert_eq!(reports.len(), 1, "{reports:?}");
    assert_eq!(reports[0]["provider"], "opencode");
    assert_eq!(reports[0]["model_id"], "opencode/deepseek-v4.1-flash-free");
    assert_eq!(reports[0]["reported_turn_usd"], 0.20);
    assert_eq!(metadata["steps"][0]["usage"]["tokens_read"], 10);
    assert_eq!(metadata["steps"][0]["usage"]["tokens_written"], 4);
    let session = saved_acp_session(dir);
    assert_eq!(session["provider"], "opencode");
    assert_eq!(
        session["opencode_context"]["model_id"],
        "opencode/deepseek-v4.1-flash-free"
    );
    let options = session["config"].as_array().unwrap();
    let mode = options
        .iter()
        .find(|option| option["category"] == "mode")
        .unwrap();
    assert_eq!(mode["currentValue"], "forgra-readonly");
}

#[test]
fn opencode_missing_terminal_usage_times_out_with_unknown_cost() {
    let ws = Workspace::opencode();
    let answer = ws.run_with_env(
        &["ask", "Explain the repository", "--json"],
        &[("FORGRA_FAKE_OPENCODE_NO_USAGE", "1")],
    );
    assert_eq!(answer["status"], "completed", "{answer}");
    assert_eq!(answer["answer"], "OpenCode ACP response");
    let dir = Path::new(answer["task_dir"].as_str().unwrap());
    let metadata = task_metadata(dir);
    let reports = metadata["steps"][0]["request_usage"].as_array().unwrap();
    assert_eq!(reports.len(), 1, "{reports:?}");
    assert!(reports[0]["reported_turn_usd"].is_null(), "{reports:?}");
    assert!(
        reports[0]["reported_turn_usd_partial"].is_null(),
        "{reports:?}"
    );
    let session = saved_acp_session(dir);
    assert!(session["last_session_usd"].is_null(), "{session}");
}

#[test]
fn opencode_model_and_effort_selection_uses_acp_config_options() {
    let ws = Workspace::opencode();
    ws.rewrite_profile(json!({
        "harness": "opencode",
        "model": "opencode/fixture-model",
        "effort": "high",
        "approval_policy": "ask_user"
    }));
    let answer = ws.run_json(&["ask", "Explain the repository", "--json"]);
    assert_eq!(answer["status"], "completed", "{answer}");
    let dir = Path::new(answer["task_dir"].as_str().unwrap());
    let session = saved_acp_session(dir);
    let options = session["config"].as_array().unwrap();
    let model = options
        .iter()
        .find(|option| option["category"] == "model")
        .unwrap();
    let effort = options
        .iter()
        .find(|option| option["category"] == "thought_level")
        .unwrap();
    assert_eq!(model["currentValue"], "opencode/fixture-model");
    assert_eq!(effort["currentValue"], "high");
}

#[test]
fn opencode_unavailable_model_stops_before_submission() {
    assert_opencode_selection_rejected(
        "opencode-go/subq-savant-1.4-free",
        None,
        "subq-savant-1.4-free",
    );
    assert_opencode_selection_rejected("opencode/missing-model", None, "opencode/missing-model");
}

#[test]
fn opencode_unavailable_effort_stops_before_submission() {
    assert_opencode_selection_rejected(
        "opencode/fixture-model",
        Some("missing-effort"),
        "missing-effort",
    );
}

fn assert_opencode_selection_rejected(model: &str, effort: Option<&str>, missing: &str) {
    let ws = Workspace::opencode();
    ws.rewrite_profile(json!({
        "harness": "opencode",
        "model": model,
        "effort": effort,
        "approval_policy": "ask_user"
    }));
    let out = ws
        .command(&["ask", "Explain the repository", "--json"], &[])
        .output()
        .unwrap();
    let combined = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(combined.contains("\"task_dir\""), "{combined}");
    let outcome: Value = serde_json::from_slice(&out.stdout).unwrap();
    let dir = Path::new(outcome["task_dir"].as_str().unwrap());
    let metadata = task_metadata(dir);
    let error = metadata["steps"][0]["error"].as_str().unwrap_or_default();
    assert!(error.contains(missing), "{error}");
    let reason = if effort.is_some() {
        "does not offer effort"
    } else {
        "unavailable"
    };
    assert!(error.contains(reason), "{error}");
    let records = fs::read_to_string(&ws.records).unwrap_or_default();
    assert!(!records.contains("acp-prompt"), "{records}");
}

#[test]
fn manual_plan_waits_before_replan() {
    let ws = Workspace::opencode();
    let path = ws.root.join(".forgra/config.json");
    let mut config = read_json_file(&path);
    config["roles"]["replan"] = json!(ws.profile_name);
    config["replan"] = json!({"minimum_difficulty":"low"});
    fs::write(path, config.to_string()).unwrap();
    let first = ws.run_json(&[
        "task",
        "run",
        "plan_implement_review",
        "--target",
        ".",
        "--user-prompt",
        "Plan an edit",
        "--json",
    ]);
    assert_eq!(first["pending_step_id"], "plan", "{first}");
    let id = first["task_id"].as_str().unwrap();
    let next = ws.run_json(&["task", "answer", id, "plan", "--accept", "--json"]);
    assert_eq!(next["pending_step_id"], "replan", "{next}");
}

#[test]
fn opencode_plan_interview_pauses_for_form_and_resumes() {
    let ws = Workspace::opencode();
    // The interview reopens its frozen selection. Classification is a separate
    // request and must retain a valid profile when we change Plan below.
    let path = ws.root.join(".forgra/config.json");
    let mut config = read_json_file(&path);
    config["harness_profiles"]["classifier"] = config["harness_profiles"]["ocode"].clone();
    config["roles"]["classification"] = json!("classifier");
    fs::write(path, config.to_string()).unwrap();
    let first = ws.run_json(&[
        "task",
        "run",
        "plan_implement_review",
        "--target",
        ".",
        "--user-prompt",
        "FORGRA_OPENCODE_PLAN_QUESTION",
        "--json",
    ]);
    assert_eq!(first["status"], "waiting_for_user", "{first}");
    let id = first["task_id"].as_str().unwrap();
    let dir = Path::new(first["task_dir"].as_str().unwrap());
    let before = task_metadata(dir);
    assert_eq!(before["acp_backed"], true);
    let step = &before["steps"][0];
    assert_eq!(step["harness"], "opencode");
    let pending: Value = serde_json::from_slice(
        &fs::read(dir.join(step["pending_question"].as_str().unwrap())).unwrap(),
    )
    .unwrap();
    assert_eq!(
        pending["question_kind"],
        serde_json::json!({"acp_form_question":{"other_index":0}})
    );
    assert!(
        pending["question"]
            .as_str()
            .unwrap()
            .contains("Which file should the plan cover?")
    );
    // A fresh request would be rejected. The form belongs to the original interview.
    ws.rewrite_profile(json!({
        "harness": "opencode",
        "model": "opencode/missing-model",
        "approval_policy": "ask_user"
    }));
    ws.run_json(&[
        "task",
        "answer",
        id,
        "plan",
        "--answer-json",
        r#"{"file":"README.md"}"#,
        "--json",
    ]);
    let resumed = ws.run_json(&["task", "resume", id, "--json"]);
    assert_eq!(resumed["status"], "waiting_for_user", "{resumed}");
    let after = task_metadata(dir);
    let plan = &after["steps"][0];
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
    assert_eq!(
        after["step_executions"].as_array().unwrap().last().unwrap()["difficulty"]["breakdown"]["kind"],
        "indivisible"
    );
    assert_eq!(
        after["step_executions"].as_array().unwrap().last().unwrap()["difficulty"]["tier"],
        "low"
    );
}

#[test]
fn opencode_invalid_read_only_agent_stops_before_submission() {
    let ws = Workspace::opencode();
    let invalid = json!([{
        "id":"forgra-readonly",
        "mode":"primary",
        "hidden":false,
        "permissions":[{"action":"*","resource":"*","effect":"allow"}]
    }])
    .to_string();
    let out = ws
        .command(
            &["ask", "Explain the repository", "--json"],
            &[("FORGRA_FAKE_OPENCODE_AGENTS_JSON", invalid.as_str())],
        )
        .output()
        .unwrap();
    let outcome: Value = serde_json::from_slice(&out.stdout).unwrap();
    let dir = Path::new(outcome["task_dir"].as_str().unwrap());
    let metadata = task_metadata(dir);
    assert_ne!(outcome["status"], "completed", "{outcome} {metadata}");
    let error = metadata["steps"][0]["error"].as_str().unwrap_or_default();
    assert!(
        error.contains("forgra-readonly") && error.contains("stop before submitting"),
        "{error}"
    );
    let records = fs::read_to_string(&ws.records).unwrap_or_default();
    assert!(!records.contains("acp-prompt"), "{records}");
}

#[test]
fn opencode_writable_requires_repository_trust_and_full_access() {
    let ws = Workspace::opencode_with_approval_policy("full_access");
    let first = ws.run_json(&[
        "task",
        "run",
        "plan_implement_review",
        "--target",
        ".",
        "--user-prompt",
        "Implement the fixture change",
        "--json",
    ]);
    assert_eq!(first["status"], "waiting_for_user", "{first}");
    let id = first["task_id"].as_str().unwrap();
    ws.run_json(&["task", "answer", id, "plan", "--accept", "--json"]);
    let untrusted = ws.run_json(&["task", "resume", id, "--json"]);
    let untrusted_dir = Path::new(untrusted["task_dir"].as_str().unwrap());
    let untrusted_meta = task_metadata(untrusted_dir);
    let untrusted_error = untrusted_meta["steps"][1]["error"]
        .as_str()
        .or_else(|| untrusted_meta["steps"][0]["error"].as_str())
        .unwrap_or_default();
    assert!(
        untrusted_error.contains("requires repository trust")
            || untrusted_error.contains("requires separate explicit trust"),
        "{untrusted_error} {untrusted_meta}"
    );
    assert!(
        !ws.root
            .join(".git/info/forgra-opencode-trust.json")
            .exists(),
        "writable launch must not create trust"
    );
    let report = ws.trust_opencode();
    assert_eq!(report["repository_trusted"], true);
    assert_eq!(report["full_access"], true, "{report}");
    assert!(
        report["full_access_profiles"]
            .as_array()
            .unwrap()
            .contains(&json!("ocode"))
    );
    assert!(
        ws.root
            .join(".git/info/forgra-opencode-trust.json")
            .is_file()
    );
    // Rewrite the profile back to ask_user and confirm repository-only trust
    // does not permit a later Full Access profile.
    ws.rewrite_profile(json!({
        "harness": "opencode",
        "model": "opencode/deepseek-v4.1-flash-free",
        "approval_policy": "full_access"
    }));
    // A fresh trust record without full_access is enough for repository trust
    // but must not silently grant Full Access to a changed profile.
    let trust_path = ws.root.join(".git/info/forgra-opencode-trust.json");
    fs::write(&trust_path, r#"{"version":1,"full_access":false}"#).unwrap();
    let second = ws.run_json(&[
        "task",
        "run",
        "plan_implement_review",
        "--target",
        ".",
        "--user-prompt",
        "Implement another fixture change",
        "--json",
    ]);
    assert_eq!(second["status"], "waiting_for_user", "{second}");
    let second_id = second["task_id"].as_str().unwrap();
    ws.run_json(&["task", "answer", second_id, "plan", "--accept", "--json"]);
    let denied = ws.run_json(&["task", "resume", second_id, "--json"]);
    assert_eq!(denied["status"], "waiting_for_user", "{denied}");
    let denied_dir = Path::new(denied["task_dir"].as_str().unwrap());
    let denied_meta = task_metadata(denied_dir);
    assert!(denied_meta["steps"][1]["error"].is_null(), "{denied_meta}");
    assert_eq!(
        denied_meta["runtime_options"]["profile_approvals"]["implement_low"], "ask_user",
        "{denied_meta}"
    );
    assert!(
        denied_meta["steps"][1]["pending_question"].is_string(),
        "{denied_meta}"
    );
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
    assert_eq!(
        pending["question_kind"],
        serde_json::json!({"acp_form_question":{"other_index":0}})
    );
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
    assert_eq!(classification["breakdown"]["kind"], "indivisible");
    assert_eq!(classification["tier"], "low", "{classification}");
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
    assert_eq!(reports[0]["reported_turn_usd"], serde_json::Value::Null);
    assert_eq!(reports[0]["reported_turn_usd_partial"], 0.20);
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
    assert!(
        reports
            .iter()
            .all(|record| record["reported_turn_usd"].is_null()),
        "{reports:?}"
    );
    let partial_sum: f64 = reports
        .iter()
        .filter_map(|r| r["reported_turn_usd_partial"].as_f64())
        .sum();
    assert!((partial_sum - 0.20).abs() < 1e-9, "{reports:?}");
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

#[test]
fn muse_reconstructs_gap_and_replays_only_the_pending_permission() {
    let ws = Workspace::with_profile("muse", "native", json!({"harness":"muse"}));
    let init = muse::initialize(muse::FUTURE, "durable").to_string();
    let run = |args: &[&str]| ws.run_with_env(args, &[("FORGRA_FIXTURE_MUSE_INIT", &init)]);
    let gap = run(&["ask", "MSP gap", "--json"]);
    assert_eq!(gap["status"], "completed", "{gap}");
    let paused = run(&["ask", "MSP permission", "--json"]);
    assert_eq!(paused["status"], "waiting_for_user", "{paused}");
    let dir = Path::new(paused["task_dir"].as_str().unwrap());
    let step = &task_metadata(dir)["steps"][0];
    let q = read_json_file(&dir.join(step["pending_question"].as_str().unwrap()));
    let token = q["question"]
        .as_str()
        .unwrap()
        .lines()
        .last()
        .unwrap()
        .strip_prefix("Request ")
        .unwrap();
    let id = paused["task_id"].as_str().unwrap();
    run(&[
        "task",
        "answer",
        id,
        "ask",
        "--answer-json",
        &json!({"museRequest":token,"index":1}).to_string(),
        "--json",
    ]);
    let resumed = run(&["task", "resume", id, "--json"]);
    assert_eq!(resumed["status"], "completed", "{resumed}");
    let step = &task_metadata(dir)["steps"][0];
    assert_eq!(step["usage"]["tool_calls"], 1);
    assert_eq!(step["usage"]["tokens_read"], 33);
    assert_eq!(step["request_usage"].as_array().unwrap().len(), 2);
    let output = fs::read_to_string(dir.join(step["artifact"].as_str().unwrap())).unwrap();
    assert_eq!(output.trim(), "Muse fixture answer");
}

#[test]
fn muse_legacy_grants_do_not_authorize_shell_or_survive_an_update() {
    let ws = Workspace::with_profile("muse", "native", json!({"harness":"muse"}));
    let inspect = || ws.run_json(&["trust", "muse", "inspect", "--json"]);
    let mut legacy = inspect();
    assert_eq!(legacy["unsandboxed_shell"], false);
    legacy.as_object_mut().unwrap().remove("unsandboxed_shell");
    legacy["windows_unsandboxed_workflow"] = json!({"native":"old"});
    legacy["workflow_full_access"] = json!({"native":"old"});
    legacy["chat_full_access"] = json!(true);
    legacy["workspace"] = json!(true);
    let path = ws.root.join(".git/info/forgra-muse-trust.json");
    fs::write(&path, legacy.to_string()).unwrap();
    let report = inspect();
    assert_eq!(report["unsandboxed_shell"], false);
    assert!(report.get("windows_unsandboxed_workflow").is_none());
    for action in ["grant", "revoke"] {
        let output = ws
            .command(
                &["trust", "muse", action, "windows-unsandboxed-workflow"],
                &[],
            )
            .output()
            .unwrap();
        assert!(!output.status.success());
        assert!(String::from_utf8_lossy(&output.stderr).contains("grant unsandboxed-shell"));
    }
    assert_eq!(read_json_file(&path), legacy);
    for (action, enabled) in [("grant", true), ("revoke", false)] {
        ws.run_json(&["trust", "muse", action, "unsandboxed-shell", "--json"]);
        let record = read_json_file(&path);
        assert_eq!(record, inspect());
        assert_eq!(record["unsandboxed_shell"], enabled);
        assert!(record.get("windows_unsandboxed_workflow").is_none());
        for key in ["workspace", "chat_full_access", "workflow_full_access"] {
            assert_eq!(record[key], legacy[key]);
        }
    }
}

#[test]
fn muse_automation_stops_before_ungranted_implementation() {
    for grant in [false, true] {
        let ws = Workspace::with_profile("muse", "native", json!({"harness":"muse"}));
        if grant {
            ws.run_json(&["trust", "muse", "grant", "unsandboxed-shell", "--json"]);
        }
        let path = ws.root.join(".forgra/config.json");
        let mut config = read_json_file(&path);
        config["automation"] = json!({"enabled":true,"rules":[{
            "id":"muse","trigger":{"type":"schedule","every":{"seconds":3600}},
            "action":{"workflow_id":"plan_implement_review","automation":"auto",
                "prompt_template":"Implement the fixture change"}
        }]});
        fs::write(path, config.to_string()).unwrap();
        let report = ws.run_json(&["automation", "run", "--once", "--json"]);
        let launch = &report["launched_tasks"][0];
        assert!(launch["task_dir"].is_string(), "{report}");
        let task = task_metadata(Path::new(launch["task_dir"].as_str().unwrap()));
        let step = |name| {
            task["steps"]
                .as_array()
                .unwrap()
                .iter()
                .find(|s| s["id"] == name)
                .unwrap()
        };
        assert_eq!(step("plan")["status"], "completed", "{report}");
        if grant {
            assert_eq!(step("implement")["status"], "completed", "{report}");
        } else {
            assert_eq!(step("implement")["status"], "failed", "{report}");
            assert!(
                step("implement")
                    .to_string()
                    .contains("grant unsandboxed-shell")
            );
            assert!(!ws.root.join("fixture-implementation.txt").exists());
        }
    }
}

#[test]
fn muse_workflow_delivers_only_through_the_local_queue() {
    let ws = Workspace::with_profile("muse", "native", json!({"harness":"muse"}));
    ws.run_json(&["trust", "muse", "grant", "unsandboxed-shell", "--json"]);
    let init = muse::initialize(muse::RELEASE_155, "durable").to_string();
    workflow_delivers_only_through_the_local_queue(&ws, &[("FORGRA_FIXTURE_MUSE_INIT", &init)]);
}

fn workflow_delivers_only_through_the_local_queue(ws: &Workspace, env: &[(&str, &str)]) {
    let run = |args: &[&str]| ws.run_with_env(args, env);
    let path = ws.root.join(".forgra/config.json");
    let mut config = read_json_file(&path);
    config["automation"] = json!({"enabled":true,"rules":[]});
    let receiver = ws._temp.path().join("remote.git");
    assert!(
        Command::new("git")
            .args(["init", "--bare", "-q"])
            .arg(&receiver)
            .status()
            .unwrap()
            .success()
    );
    assert!(
        Command::new("git")
            .current_dir(&ws.root)
            .args(["remote", "add", "origin"])
            .arg(receiver)
            .status()
            .unwrap()
            .success()
    );
    config["queue"] = json!({"tests":[["git","diff","--cached","--check"]]});
    fs::write(path, config.to_string()).unwrap();
    let mut result = run(&[
        "task",
        "run",
        "plan_implement_review",
        "--target",
        ".",
        "--user-prompt",
        "Implement the fixture change",
        "--json",
    ]);
    let id = result["task_id"].as_str().unwrap().to_owned();
    let dir = Path::new(result["task_dir"].as_str().unwrap()).to_owned();
    for _ in 0..6 {
        if result["status"] != "waiting_for_user" {
            break;
        }
        let task = task_metadata(&dir);
        let step = task["steps"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["status"] == "waiting_for_user")
            .unwrap();
        result = run(&[
            "task",
            "answer",
            &id,
            step["id"].as_str().unwrap(),
            "--accept",
            "--json",
        ]);
    }
    assert_eq!(
        result["status"],
        "completed",
        "{result} {}",
        task_metadata(&dir)["steps"]
    );
    let file = ws.root.join("fixture-implementation.txt");
    assert!(!file.exists());
    let report = run(&["automation", "run", "--once", "--json"]);
    assert!(file.exists(), "{report}");
    let items = run(&["queue", "list", "--json"]);
    assert!(
        items
            .as_array()
            .unwrap()
            .iter()
            .all(|item| item["status"] == "succeeded"),
        "{items}"
    );
    assert_eq!(
        fs::read_to_string(file).unwrap(),
        "changed by fake harness\n"
    );
    let git = |args: &[&str]| {
        Command::new("git")
            .current_dir(&ws.root)
            .args(args)
            .output()
            .unwrap()
            .stdout
    };
    assert!(git(&["status", "--short"]).is_empty());
    assert_eq!(
        String::from_utf8(git(&["rev-list", "--count", "HEAD"]))
            .unwrap()
            .trim(),
        "2"
    );
}

#[test]
fn copilot_ask_uses_restricted_argv_and_exact_selection() {
    let ws = Workspace::copilot();
    let answer = ws.run_json(&["ask", "Explain the repository", "--json"]);
    assert_eq!(answer["answer"], "Copilot ACP response", "{answer}");
    let dir = Path::new(answer["task_dir"].as_str().unwrap());
    let meta = task_metadata(dir);
    assert_eq!(meta["acp_backed"], true);
    let usage = &meta["steps"][0]["request_usage"][0];
    assert_eq!(usage["provider"], "copilot");
    assert_eq!(usage["model_id"], "custom/Exact.ID");
    assert_eq!(usage["input_tokens"], 10);
    assert_eq!(usage["context_used_tokens"], 420);
    assert_eq!(usage["copilot_premium_requests"], 1);
    let s = saved_acp_session(dir);
    assert_eq!(s["provider"], "copilot");
    assert_eq!(s["copilot"]["read_only"], true);
    assert_eq!(s["config"][3]["currentValue"], "high");
    assert!(
        fs::read_to_string(ws.records)
            .unwrap()
            .contains("--available-tools")
    );
}

#[test]
fn copilot_rejects_incompatible_or_unconfirmed_sessions_before_submission() {
    for scenario in [
        "old",
        "unsafe",
        "missing",
        "ignored",
        "unavailable",
        "conflicting-mode",
        "conflicting-policy",
        "conflicting-model",
        "duplicate",
        "disabled",
    ] {
        let ws = Workspace::copilot();
        if scenario == "unavailable" {
            ws.rewrite_profile(json!({"harness":"copilot","model":"missing"}));
        }
        let out = ws
            .command(
                &["ask", "Explain", "--json"],
                &[("FORGRA_FAKE_COPILOT", scenario)],
            )
            .output()
            .unwrap();
        assert!(
            !out.status.success()
                || !String::from_utf8_lossy(&out.stdout).contains("Copilot ACP response")
        );
        let record = fs::read_to_string(ws.records).unwrap();
        assert!(!record.contains("acp-prompt"), "{scenario} {record}");
    }
}

#[test]
fn copilot_read_only_rejects_edits_even_under_full_access() {
    let ws = Workspace::copilot();
    ws.rewrite_profile(
        json!({"harness":"copilot","model":"custom/Exact.ID","approval_policy":"full_access"}),
    );
    let answer = ws.run_with_env(
        &["ask", "Explain", "--json"],
        &[("FORGRA_FAKE_COPILOT", "deny")],
    );
    assert_eq!(answer["answer"], "Denied", "{answer}");
}

#[test]
fn copilot_workflow_isolates_writes_and_supplies_shell_free_review() {
    let ws = Workspace::copilot();
    ws.run_json(&["trust", "copilot", "--json"]);
    let paused = pause_implementation(&ws);
    let id = paused["task_id"].as_str().unwrap();
    assert_eq!(paused["pending_step_id"], "implement", "{paused}");
    let mut result = ws.run_json(&["task", "answer", id, "implement", "--accept", "--json"]);
    if result["pending_step_id"] == "tests" {
        result = ws.run_json(&["task", "answer", id, "tests", "--accept", "--json"]);
    }
    assert_eq!(result["pending_step_id"], "review", "{result}");
    let record = fs::read_to_string(&ws.records).unwrap();
    assert!(
        record.contains("Complete Git comparison") && record.contains("fixture-implementation.txt"),
        "{record}"
    );
    assert!(!ws.root.join("fixture-implementation.txt").exists());
}

#[test]
fn copilot_uncertain_submission_is_not_automatically_repeated() {
    let ws = Workspace::copilot();
    let _ = ws
        .command(
            &["ask", "Explain", "--json"],
            &[("FORGRA_FAKE_COPILOT", "interrupt")],
        )
        .output()
        .unwrap();
    let tasks = ws.root.join(".forgra/tasks");
    let dir = fs::read_dir(tasks).unwrap().next().unwrap().unwrap().path();
    let session = saved_acp_session(&dir);
    assert_eq!(session["copilot"]["pending"], true);
    let task = task_metadata(&dir);
    let id = task["task_id"].as_str().unwrap();
    let _ = ws
        .command(&["task", "resume", id, "--json"], &[])
        .output()
        .unwrap();
    let record = fs::read_to_string(ws.records).unwrap();
    assert_eq!(record.matches("acp-prompt").count(), 1, "{record}");
}

#[test]
fn copilot_doctor_uses_session_discovery_without_a_prompt() {
    let ws = Workspace::copilot();
    support::install(
        &ws._temp.path().join("bin"),
        &["codex", "agy", "opencode", "muse"],
    );
    let report = ws.command(&["doctor", "--json"], &[]).output().unwrap();
    let output = String::from_utf8(report.stdout).unwrap();
    assert!(output.contains("ACP v1 session ready"), "{output}");
    let record = fs::read_to_string(ws.records).unwrap();
    assert!(!record.contains("acp-prompt"));
}

fn answer_copilot_plan(ws: &Workspace) -> Value {
    let first = ws.run_json(&[
        "task",
        "run",
        "plan_implement_review",
        "--target",
        ".",
        "--user-prompt",
        "FORGRA_COPILOT_PLAN_QUESTION",
        "--json",
    ]);
    let id = first["task_id"].as_str().unwrap();
    let dir = Path::new(first["task_dir"].as_str().unwrap());
    let step = &task_metadata(dir)["steps"][0];
    let pending = read_json_file(&dir.join(step["pending_question"].as_str().unwrap()));
    assert!(pending["question"].as_str().unwrap().contains("Which file"));
    assert_eq!(saved_acp_session(dir)["copilot"]["pending"], false);
    ws.run_json(&[
        "task",
        "answer",
        id,
        "plan",
        "--answer-json",
        r#"{"file":"README.md"}"#,
        "--json",
    ]);
    first
}

#[test]
fn copilot_unsafe_load_cannot_submit_the_saved_answer() {
    let ws = Workspace::copilot();
    let first = answer_copilot_plan(&ws);
    let id = first["task_id"].as_str().unwrap();
    ws.command(
        &["task", "resume", id, "--json"],
        &[("FORGRA_FAKE_COPILOT", "unsafe-load")],
    )
    .output()
    .unwrap();
    let record = fs::read_to_string(&ws.records).unwrap();
    assert_eq!(record.matches("acp-prompt").count(), 1, "{record}");
    let result = ws.run_json(&["task", "resume", id, "--json"]);
    assert_eq!(result["pending_step_id"], "plan", "{result}");
}

#[test]
fn copilot_interrupted_resume_cannot_reuse_an_old_question() {
    let ws = Workspace::copilot();
    let first = answer_copilot_plan(&ws);
    let args = [
        "task",
        "resume",
        first["task_id"].as_str().unwrap(),
        "--json",
    ];
    ws.command(&args, &[("FORGRA_FAKE_COPILOT", "interrupt")])
        .output()
        .unwrap();
    let dir = Path::new(first["task_dir"].as_str().unwrap());
    assert_eq!(saved_acp_session(dir)["copilot"]["pending"], true);
    ws.command(&args, &[]).output().unwrap();
    let record = fs::read_to_string(&ws.records).unwrap();
    assert_eq!(record.matches("acp-prompt").count(), 2, "{record}");
}

#[test]
fn copilot_plan_restores_matching_form_without_replaying_history() {
    let ws = Workspace::copilot();
    let first = answer_copilot_plan(&ws);
    let id = first["task_id"].as_str().unwrap();
    let dir = Path::new(first["task_dir"].as_str().unwrap());
    let result = ws.run_json(&["task", "resume", id, "--json"]);
    assert_eq!(result["pending_step_id"], "plan", "{result}");
    let meta = task_metadata(dir);
    let plan = &meta["steps"][0];
    assert_eq!(
        fs::read_to_string(dir.join(plan["artifact"].as_str().unwrap()))
            .unwrap()
            .trim(),
        "Plan for README.md"
    );
    assert!(
        !fs::read_to_string(dir.join("01-plan/transcript.md"))
            .unwrap()
            .contains("REPLAY")
    );
}

#[test]
fn copilot_mixed_workflow_keeps_other_provider_for_review() {
    let ws = Workspace::copilot();
    support::install(&ws._temp.path().join("bin"), &["agy"]);
    let path = ws.root.join(".forgra/config.json");
    let mut config = read_json_file(&path);
    config["harnesses"]["enabled"] = json!(["copilot", "antigravity"]);
    config["harness_profiles"]["other"] =
        json!({"harness":"antigravity","model":"Gemini 3.5 Flash","approval_policy":"ask_user"});
    for role in [
        "review",
        "review_low",
        "review_medium",
        "review_high",
        "review_xhigh",
    ] {
        config["roles"][role] = json!("other");
    }
    fs::write(path, config.to_string()).unwrap();
    ws.run_json(&["trust", "copilot", "--json"]);
    let paused = pause_implementation(&ws);
    let id = paused["task_id"].as_str().unwrap();
    let result = ws.run_json(&["task", "answer", id, "implement", "--accept", "--json"]);
    let meta = task_metadata(Path::new(paused["task_dir"].as_str().unwrap()));
    assert_eq!(result["pending_step_id"], "review", "{result}");
    let steps = meta["steps"].as_array().unwrap();
    assert_eq!(steps[0]["harness"], "copilot");
    assert_eq!(
        steps.iter().find(|s| s["id"] == "review").unwrap()["harness"],
        "antigravity"
    );
}
