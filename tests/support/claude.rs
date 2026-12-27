use super::*;

fn workspace(policy: &str) -> Workspace {
    Workspace::with_profile(
        "claude",
        "native",
        json!({"harness":"claude","approval_policy":policy,"model":"opus","effort":"high"}),
    )
}

#[test]
fn claude_embedded_ask_uses_restricted_tools() {
    let ws = workspace("auto");
    let answer = ws.run_json(&["ask", "Explain this repository", "--json"]);
    assert_eq!(
        answer["status"],
        "completed",
        "{answer} {} {:?}",
        task_metadata(Path::new(answer["task_dir"].as_str().unwrap()))["steps"],
        fs::read_to_string(ws.records.with_extension("stream"))
    );
    assert_eq!(answer["answer"], "Claude Code response");
    let dir = Path::new(answer["task_dir"].as_str().unwrap());
    let meta = task_metadata(dir);
    assert_eq!(meta["claude_acp_backed"], true);
    let usage = &meta["steps"][0]["request_usage"][0];
    assert_eq!(usage["provider"], "claude");
    assert_eq!(usage["reported_turn_usd"], 0.34, "{usage}");
    assert_eq!(usage["effective_effort"], "high");
    assert_eq!(usage["context_window_tokens"], 200000, "{usage}");
    assert!(
        usage["incomplete_reasons"]
            .as_array()
            .unwrap()
            .iter()
            .any(|reason| reason == "input_tokens_missing"),
        "{usage}"
    );
    let session = saved_acp_session(dir);
    assert_eq!(session["provider"], "claude");
    for (key, value) in [
        ("model", "opus"),
        ("thought_level", "high"),
        ("mode", "default"),
    ] {
        assert!(
            session["config"]
                .as_array()
                .unwrap()
                .iter()
                .any(|v| v["id"] == key && v["currentValue"] == value),
            "{session}"
        );
    }
    let log = fs::read_to_string(&ws.records).unwrap();
    assert!(
        log.contains("--restricted")
            && log.contains("Read,Glob,Grep,AskUserQuestion,WebSearch")
            && log.contains("--strict-mcp-config"),
        "{log}"
    );
    assert!(!log.contains("bypassPermissions"));
}

#[test]
fn claude_preflight_fails_before_submission() {
    for (key, value, expected) in [
        ("FAKE_CLAUDE_VERSION", "2.1.247", "--restricted"),
        ("FAKE_CLAUDE_SIGNED_OUT", "1", "claude auth login"),
        ("FAKE_CLAUDE_MODEL", "not-offered", "unavailable"),
    ] {
        let ws = workspace("ask_user");
        if key == "FAKE_CLAUDE_MODEL" {
            ws.rewrite_profile(json!({"harness":"claude","model":value}));
        }
        let out = ws
            .command(&["ask", "never submit this", "--json"], &[(key, value)])
            .output()
            .unwrap();
        let report = format!(
            "{} {}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        let meta = serde_json::from_slice::<Value>(&out.stdout)
            .ok()
            .and_then(|v| {
                v["task_dir"]
                    .as_str()
                    .map(|dir| task_metadata(Path::new(dir)))
            });
        assert!(
            report.contains(expected)
                || meta
                    .as_ref()
                    .is_some_and(|m| m["steps"].to_string().contains(expected)),
            "{report} {:?}",
            meta.map(|m| m["steps"].clone())
        );
        assert!(
            !fs::read_to_string(ws.records.with_extension("stream"))
                .unwrap_or_default()
                .contains("never submit this")
        );
    }
}

#[test]
fn claude_trust_is_independent_and_revocable() {
    let ws = workspace("full_access");
    let run =
        |action: &str, scope: &str| ws.run_json(&["trust", "claude", action, scope, "--json"]);
    let before = run("grant", "repository");
    assert_eq!(before["repository"], true);
    assert_eq!(before["chat_full_access"], false);
    assert_eq!(before["workflow_full_access"], json!({}));
    let after = run("grant", "workflow-full-access");
    assert!(after["workflow_full_access"]["native"].is_string());
    assert_eq!(
        run("grant", "chat-full-access")["review_chat_full_access"],
        false
    );
    assert_eq!(
        run("grant", "review-chat-full-access")["review_chat_full_access"],
        true
    );
    assert_eq!(run("revoke", "repository")["repository"], false);
    assert!(ws.root.join(".git/info/forgra-claude-trust.json").is_file());
}

#[test]
fn claude_plan_implement_review_is_isolated() {
    let ws = workspace("full_access");
    ws.run_json(&["trust", "claude", "grant", "repository", "--json"]);
    ws.run_json(&["trust", "claude", "grant", "workflow-full-access", "--json"]);
    workflow_delivers_only_through_the_local_queue(&ws, &[("FAKE_CLAUDE_PERMISSION", "1")]);
    let log = fs::read_to_string(&ws.records).unwrap();
    assert!(log.contains("Read,Glob,Grep,Bash"), "{log}");
    assert!(!log.contains("bypassPermissions"));
    assert!(
        fs::read_to_string(ws.records.with_extension("stream"))
            .unwrap()
            .contains(r#""behavior":"allow""#)
    );
}

#[test]
fn claude_verified_implementation_falls_back_to_manual() {
    let ws = workspace("provider_auto");
    ws.run_json(&["trust", "claude", "grant", "repository", "--json"]);
    workflow_delivers_only_through_the_local_queue(&ws, &[("FAKE_CLAUDE_NO_AUTO", "1")]);
    let log = fs::read_to_string(ws.records.with_extension("stream")).unwrap();
    assert!(log.contains(r#""mode":"auto""#));
}

#[test]
fn claude_read_permission_resumes_once_with_the_saved_file_path() {
    let ws = workspace("ask_user");
    let first = ws.run_json(&[
        "task",
        "run",
        "ask",
        "--target",
        ".",
        "--user-prompt",
        "FORGRA_CLAUDE_READ",
        "--json",
    ]);
    let id = first["task_id"].as_str().unwrap();
    let dir = Path::new(first["task_dir"].as_str().unwrap());
    assert_eq!(
        first["status"],
        "waiting_for_user",
        "{first} {}",
        task_metadata(dir)["steps"]
    );
    ws.run_json(&[
        "task",
        "answer",
        id,
        "ask",
        "--answer-json",
        r#"{"optionId":"allow"}"#,
        "--json",
    ]);
    let next = ws.run_json(&["task", "resume", id, "--json"]);
    assert_eq!(
        next["status"],
        "completed",
        "{next} {}",
        task_metadata(dir)["steps"]
    );
    let stream = fs::read_to_string(ws.records.with_extension("stream")).unwrap();
    assert_eq!(stream.matches(r#""behavior":"allow""#).count(), 1);
}

#[test]
fn claude_plan_question_stays_interactive_with_full_access() {
    let ws = workspace("full_access");
    let first = ws.run_json(&[
        "task",
        "run",
        "plan_implement_review",
        "--target",
        ".",
        "--user-prompt",
        "FORGRA_CLAUDE_FORM",
        "--json",
    ]);
    let dir = Path::new(first["task_dir"].as_str().unwrap());
    let task = task_metadata(dir);
    let plan = &task["steps"][0];
    assert_eq!(first["status"], "waiting_for_user", "{plan}");
    let pending = read_json_file(&dir.join(plan["pending_question"].as_str().unwrap()));
    assert!(
        pending
            .to_string()
            .contains("Which file should the plan cover?"),
        "{pending}"
    );
    assert!(
        !fs::read_to_string(ws.records.with_extension("stream"))
            .unwrap()
            .contains(r#""behavior":"allow""#)
    );
    let id = first["task_id"].as_str().unwrap();
    ws.run_json(&[
        "task",
        "answer",
        id,
        "plan",
        "--answer-json",
        r#"{"q0":"README.md"}"#,
        "--json",
    ]);
    let next = ws.run_json(&["task", "resume", id, "--json"]);
    assert_eq!(next["pending_step_id"], "plan", "{next}");
    let completed = task_metadata(dir);
    assert!(
        completed["steps"][0]["artifact"].is_string(),
        "{}",
        completed["steps"][0]
    );
    let stream = fs::read_to_string(ws.records.with_extension("stream")).unwrap();
    assert_eq!(
        stream
            .matches(r#""answers":{"Which file should the plan cover?":"README.md"}"#)
            .count(),
        1
    );
}

#[test]
fn claude_mixed_workflow_resolves_git_with_opencode() {
    let ws = workspace("auto");
    support::install(&ws._temp.path().join("bin"), &["opencode"]);
    let path = ws.root.join(".forgra/config.json");
    let mut config = read_json_file(&path);
    config["harnesses"]["enabled"] = json!(["claude", "opencode"]);
    config["harness_profiles"]["other"] = json!({"harness":"opencode","approval_policy":"auto","model":"opencode/deepseek-v4.1-flash-free"});
    config["roles"]["git"] = json!("other");
    fs::write(path, config.to_string()).unwrap();
    ws.run_json(&["trust", "claude", "grant", "repository", "--json"]);
    workflow_delivers_only_through_the_local_queue(&ws, &[]);
    assert!(ws.records.with_extension("opencode-session.json").is_file());
}

#[test]
fn claude_doctor_checks_embedded_acp_without_credentials() {
    let ws = workspace("auto");
    support::install(
        &ws._temp.path().join("bin"),
        &["codex", "agy", "muse", "opencode"],
    );
    let report = ws.run_json(&["doctor", "--json"]);
    let claude = report["harnesses"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["name"] == "claude")
        .unwrap();
    assert_eq!(claude["available"], true, "{claude}");
    assert_eq!(claude["auth"], "signed in");
    assert!(
        claude["adapter"]
            .as_str()
            .unwrap()
            .contains("Embedded ACP v1")
    );

    let empty = ws._temp.path().join("missing");
    fs::create_dir(&empty).unwrap();
    let output = ws
        .command(&["doctor", "--json"], &[])
        .env("PATH", empty)
        .output()
        .unwrap();
    let missing: Value = serde_json::from_slice(&output.stdout).unwrap();
    let claude = missing["harnesses"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["name"] == "claude")
        .unwrap();
    assert_eq!(claude["available"], false);
    assert!(claude["path"].is_null());
}

#[tokio::test]
async fn claude_worker_reopens_attachments_rejects_missing_sessions_and_cancels() {
    use std::{process::Stdio, time::Duration};
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    let ws = workspace("ask_user");
    let exe = ws
        ._temp
        .path()
        .join("bin")
        .join(format!("claude{}", std::env::consts::EXE_SUFFIX));
    let mut session = Value::Null;
    for attempt in 0..3 {
        let reopen = attempt > 0;
        let mut command =
            tokio::process::Command::from(ws.command(&["__forgra-claude-acp", "research"], &[]));
        let mut child = command
            .env("FORGRA_CLAUDE_PROGRAM", &exe)
            .kill_on_drop(true)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut input = child.stdin.take().unwrap();
        let mut output = BufReader::new(child.stdout.take().unwrap()).lines();
        let drive = async {
            for (id, method) in [
                (1, "initialize"),
                (2, "session/load"),
                (
                    3,
                    if reopen {
                        "session/load"
                    } else {
                        "session/new"
                    },
                ),
                (4, "session/set_config_option"),
                (5, "session/prompt"),
            ] {
                let params = match id {
                    1 => json!({"protocolVersion":1,"clientCapabilities":{}}),
                    2 => json!({"cwd":ws.root,"mcpServers":[],"sessionId":uuid::Uuid::new_v4()}),
                    3 if reopen => json!({"cwd":ws.root,"mcpServers":[],"sessionId":session}),
                    3 => json!({"cwd":ws.root,"mcpServers":[]}),
                    4 => json!({"sessionId":session,"configId":"mode","value":"default"}),
                    _ if reopen => {
                        json!({"sessionId":session,"prompt":[{"type":"text","text":"FORGRA_CLAUDE_INTERRUPT"}]})
                    }
                    _ => {
                        json!({"sessionId":session,"prompt":[{"type":"text","text":"inspect"},{"type":"image","mimeType":"image/png","data":"YWJj"},{"type":"resource","resource":{"uri":"file:///sample.txt","mimeType":"text/plain","text":"fromEmbeddedAttachment"}}]})
                    }
                };
                let request = json!({"jsonrpc":"2.0","id":id,"method":method,"params":params});
                input
                    .write_all(format!("{request}\n").as_bytes())
                    .await
                    .unwrap();
                if reopen && id == 5 {
                    while !ws.records.with_extension("waiting").is_file() {
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                    let cancel = json!({"jsonrpc":"2.0","method":"session/cancel","params":{"sessionId":session}});
                    input
                        .write_all(format!("{cancel}\n").as_bytes())
                        .await
                        .unwrap();
                }
                let reply = loop {
                    let line = output.next_line().await.unwrap().unwrap();
                    let msg: Value = serde_json::from_str(&line).unwrap();
                    if msg["id"] == id {
                        break msg;
                    }
                };
                if id == 2 {
                    assert!(reply["error"].is_object(), "{reply}");
                    continue;
                }
                assert!(reply["result"].is_object(), "{reply}");
                // Drop the last connection immediately after load, while CLI
                // initialization may still have an outstanding pipe write.
                if id == 3 && attempt == 2 {
                    break;
                }
                if id == 3 && !reopen {
                    session = reply["result"]["sessionId"].clone();
                    assert!(session.is_string());
                }
                if id == 5 {
                    assert_eq!(
                        reply["result"]["stopReason"],
                        if reopen { "cancelled" } else { "end_turn" },
                        "{reply}"
                    );
                }
            }
            drop(input);
            let status = child.wait_with_output().await.unwrap();
            let stderr = String::from_utf8_lossy(&status.stderr);
            assert!(
                status.status.success() && !stderr.contains("panicked"),
                "{stderr}"
            );
        };
        tokio::time::timeout(Duration::from_secs(30), drive)
            .await
            .expect("Claude worker failed to finish");
    }
    let stream = fs::read_to_string(ws.records.with_extension("stream")).unwrap();
    assert!(stream.contains("fromEmbeddedAttachment") && stream.contains("YWJj"));
    assert_eq!(stream.matches("FORGRA_CLAUDE_INTERRUPT").count(), 1);
}
