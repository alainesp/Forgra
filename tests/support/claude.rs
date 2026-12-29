use super::*;

fn workspace(policy: &str) -> Workspace {
    Workspace::with_profile(
        "claude",
        "native",
        json!({"harness":"claude","approval_policy":policy,"model":"opus","effort":"high"}),
    )
}

#[test]
fn claude_trust_is_independent_and_revocable() {
    let ws = workspace("full_access");
    let run =
        |action: &str, scope: &str| ws.run_json(&["trust", "claude", action, scope, "--json"]);
    let before = run("grant", "repository");
    assert_eq!(before["provider"], "claude");
    assert_eq!(before["action"], "grant");
    assert_eq!(before["scope"], "repository");
    assert_eq!(before["details"]["repository"], true);
    assert_eq!(before["details"]["chat_full_access"], false);
    assert_eq!(before["details"]["workflow_full_access"], json!({}));
    let after = run("grant", "workflow-full-access");
    assert!(after["details"]["workflow_full_access"]["native"].is_string());
    assert_eq!(
        run("grant", "chat-full-access")["details"]["review_chat_full_access"],
        false
    );
    let review = run("grant", "review-chat-full-access");
    assert_eq!(review["details"]["review_chat_full_access"], true);
    assert_eq!(review["written"], true);
    assert_eq!(run("revoke", "repository")["details"]["repository"], false);
    // Dependent grants remain stored but inert after repository revocation.
    let inspected = run("inspect", "workflow-full-access");
    assert_eq!(inspected["scopes"][0]["scope"], "workflow-full-access");
    assert_eq!(inspected["scopes"][0]["status"], "inactive");
    assert!(ws.root.join(".git/info/forgra-claude-trust.json").is_file());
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
