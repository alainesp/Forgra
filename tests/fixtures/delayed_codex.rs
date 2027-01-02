use std::env;
use std::fs::OpenOptions;
use std::io::{BufRead, Write};
use std::thread;
use std::time::Duration;

const LARGE_DIAGNOSTIC_SIZE: usize = 1024 * 1024 + 8192;

fn json_string(value: &str) -> String {
    let mut escaped = String::from("\"");
    for ch in value.chars() {
        match ch {
            '"' => escaped.push_str("\\\""),
            '\\' => escaped.push_str("\\\\"),
            '\n' => escaped.push_str("\\n"),
            '\r' => escaped.push_str("\\r"),
            '\t' => escaped.push_str("\\t"),
            ch if ch.is_control() => escaped.push_str(&format!("\\u{:04x}", ch as u32)),
            ch => escaped.push(ch),
        }
    }
    escaped.push('"');
    escaped
}

fn json_field_string(line: &str, field: &str) -> Option<String> {
    let marker = format!("\"{}\":\"", field);
    let start = line.find(&marker)? + marker.len();
    let rest = &line[start..];
    let end = rest.find('"')?;
    Some(rest[..end].to_owned())
}

fn acp_config_options(model: &str, effort: &str) -> String {
    format!(
        "[{{\"id\":\"model\",\"category\":\"model\",\"type\":\"select\",\"currentValue\":{},\"options\":[{{\"value\":\"gemini-4-neon\",\"name\":\"Gemini Neon\"}},{{\"value\":\"gemini-4-helium\",\"name\":\"Gemini Helium\"}},{{\"value\":\"gemini-4-hydrogen\",\"name\":\"Gemini Hydrogen\"}},{{\"value\":\"gemini-4-carbon\",\"name\":\"Gemini Carbon\"}},{{\"value\":\"gemini-4-argon\",\"name\":\"Gemini Argon\"}}]}},{{\"id\":\"thought_level\",\"category\":\"thought_level\",\"type\":\"select\",\"currentValue\":{},\"options\":[{{\"value\":\"low\",\"name\":\"Low\"}},{{\"value\":\"medium\",\"name\":\"Medium\"}},{{\"value\":\"high\",\"name\":\"High\"}},{{\"value\":\"xhigh\",\"name\":\"XHigh\"}}]}}]",
        json_string(model),
        json_string(effort)
    )
}

pub(crate) fn run() {
    let args = env::args().skip(1).collect::<Vec<_>>();
    let ask = env::var("FORGRA_CODEX_PROCESS_POOL_MODE").as_deref() == Ok("ask-chat");
    let review_test = ask && std::path::Path::new("review-test").exists();
    let proposal_test = ask && std::path::Path::new("proposal-test").exists();
    let approval_test = ask && std::path::Path::new("approval-test").exists();
    let full_review = review_test && std::path::Path::new("full-review").exists();
    let copilot = ask && args.starts_with(&["--acp".into(), "--stdio".into()]);
    let acp = ask
        && (((full_review || approval_test) && args == ["acp", "--dangerously-skip-permissions"])
            || args == ["acp", "--sandbox"]
            || ((review_test
                || proposal_test
                || approval_test
                || std::path::Path::new("image-output").exists())
                && args == ["acp"]));
    if !acp && !copilot && (args.len() != 2 || args[0] != "app-server" || args[1] != "--stdio") {
        std::process::exit(2);
    }
    let mode = env::var("FORGRA_CODEX_PROCESS_POOL_MODE").unwrap_or_else(|_| "default".to_owned());

    let record_path =
        env::var("FORGRA_CODEX_PROCESS_POOL_RECORD").expect("FORGRA_CODEX_PROCESS_POOL_RECORD");
    let mut record = OpenOptions::new()
        .create(true)
        .append(true)
        .open(record_path)
        .expect("open process record");
    writeln!(record, "spawned").expect("record process");

    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout();
    let mut pending_thread_read_id: Option<String> = None;
    let mut pending_ask = None::<String>;
    let mut loaded_settings = None;
    let mut first_steer = None::<String>;
    let mut acp_model = "gemini-4-neon".to_owned();
    let mut acp_effort = "high".to_owned();
    for line in stdin.lock().lines() {
        let line = line.expect("read stdin");
        if full_review && line.contains("\"id\":\"review-permission\"") {
            assert!(line.contains("\"optionId\":\"once\""));
            write_response(
                &mut stdout,
                &pending_ask.take().unwrap(),
                "{\"stopReason\":\"end_turn\"}",
            );
            stdout.flush().unwrap();
            continue;
        }
        if ask && line.contains("\"id\":\"native-denial\"") {
            assert!(
                line.contains("\"decision\":\"decline\"") || line.contains("\"permissions\":{}")
            );
            stdout
                .write_all(b"{\"method\":\"turn/completed\",\"params\":{\"threadId\":\"saved\",\"turn\":{\"id\":\"reply\",\"status\":\"completed\",\"items\":[{\"type\":\"agentMessage\",\"text\":\"No edits\"}]}}}\n")
                .unwrap();
            stdout.flush().unwrap();
            continue;
        }
        if ask && line.contains("\"id\":\"cleanup\"") {
            assert!(line.contains("\"decision\":\"accept\""));
            stdout
                .write_all(b"{\"method\":\"item/commandExecution/outputDelta\",\"params\":{\"threadId\":\"saved\",\"turnId\":\"reply\",\"itemId\":\"cleanup\",\"delta\":\"cleanup-output\"}}\n")
                .unwrap();
            stdout
                .write_all(b"{\"method\":\"item/completed\",\"params\":{\"threadId\":\"saved\",\"turnId\":\"reply\",\"item\":{\"type\":\"commandExecution\",\"id\":\"cleanup\",\"command\":\"Remove-Item scratch.tmp\",\"status\":\"completed\",\"exitCode\":0}}}\n")
                .unwrap();
            stdout
                .write_all(b"{\"method\":\"thread/tokenUsage/updated\",\"params\":{\"threadId\":\"saved\",\"turnId\":\"reply\",\"tokenUsage\":{\"total\":{\"inputTokens\":140,\"outputTokens\":11,\"cachedInputTokens\":0}}}}\n")
                .unwrap();
            stdout
                .write_all(b"{\"method\":\"turn/completed\",\"params\":{\"turn\":{\"id\":\"reply\",\"status\":\"completed\"}}}\n")
                .unwrap();
            stdout.flush().unwrap();
            continue;
        }
        if ask && line.contains("\"id\":\"clarify\"") {
            if let Some(prompt_id) = pending_ask.take() {
                stdout
                    .write_all(b"{\"method\":\"session/update\",\"params\":{\"sessionId\":\"saved\",\"update\":{\"sessionUpdate\":\"agent_message_chunk\",\"content\":{\"type\":\"text\",\"text\":\"Final answer\"}}}}\n")
                    .unwrap();
                write_response(&mut stdout, &prompt_id, "{\"stopReason\":\"end_turn\"}");
            } else {
                stdout
                    .write_all(b"{\"method\":\"item/completed\",\"params\":{\"item\":{\"type\":\"agentMessage\",\"text\":\"Final answer\"}}}\n{\"method\":\"turn/completed\",\"params\":{\"turn\":{\"id\":\"reply\",\"status\":\"completed\"}}}\n")
                    .unwrap();
            }
            stdout.flush().unwrap();
            continue;
        }
        if line.contains("\"id\":\"question_fake\"") && line.contains("\"result\"") {
            if let Some(thread_read_id) = pending_thread_read_id.take() {
                write_response(
                    &mut stdout,
                    &thread_read_id,
                    "{\"thread\":{\"id\":\"thread_fake\",\"status\":{\"type\":\"active\"}}}",
                );
            }
            stdout.flush().expect("flush stdout");
            continue;
        }
        let Some(method) = json_method(&line) else {
            continue;
        };
        let Some(id) = json_id(&line) else {
            continue;
        };
        if ask {
            let mut log = OpenOptions::new()
                .append(true)
                .create(true)
                .open("requests.jsonl")
                .unwrap();
            writeln!(log, "{line}").unwrap();
            if acp {
                match method.as_str() {
                    "session/set_config_option" => {
                        let value = json_field_string(&line, "value").unwrap_or_default();
                        if line.contains("\"configId\":\"model\"") {
                            acp_model = value;
                        } else if line.contains("\"configId\":\"thought_level\"") {
                            acp_effort = value;
                        }
                        let result = format!(
                            "{{\"configOptions\":{}}}",
                            acp_config_options(&acp_model, &acp_effort)
                        );
                        write_response(&mut stdout, &id, &result);
                        stdout.flush().unwrap();
                        continue;
                    }
                    "session/new" | "session/resume" if !line.contains("expired") => {
                        let modes = if approval_test {
                            "{\"currentModeId\":\"default\",\"availableModes\":[{\"id\":\"plan\"},{\"id\":\"auto\"},{\"id\":\"default\"}]}"
                        } else if proposal_test {
                            "{\"currentModeId\":\"plan\",\"availableModes\":[{\"id\":\"plan\"},{\"id\":\"default\"}]}"
                        } else if std::path::Path::new("plan-mode").exists() {
                            "{\"currentModeId\":\"plan\",\"availableModes\":[{\"id\":\"plan\"}]}"
                        } else {
                            "{\"currentModeId\":\"default\",\"availableModes\":[{\"id\":\"default\"}]}"
                        };
                        let result = format!(
                            "{{\"sessionId\":\"saved\",\"modes\":{},\"configOptions\":{}}}",
                            modes,
                            acp_config_options(&acp_model, &acp_effort)
                        );
                        write_response(&mut stdout, &id, &result);
                        if method == "session/resume"
                            && std::path::Path::new("advertise-compact").exists()
                        {
                            stdout
                                .write_all(b"{\"method\":\"session/update\",\"params\":{\"sessionId\":\"saved\",\"update\":{\"sessionUpdate\":\"available_commands_update\",\"availableCommands\":[{\"name\":\"compact\"}]}}}\n")
                                .unwrap();
                        }
                        stdout.flush().unwrap();
                        continue;
                    }
                    _ => {}
                }
            }
            let reply = match method.as_str() {
                "initialize" if copilot => {
                    "{\"agentInfo\": {\"name\": \"Copilot\", \"version\": \"1.0.129\"}, \"protocolVersion\": 1, \"agentCapabilities\": {\"loadSession\": true, \"promptCapabilities\": {\"image\": true}}, \"_meta\": {\"github.com/copilot\": {\"approveReadOnlyShellCommands\": false}}}"
                }
                "session/new" | "session/load" | "session/set_config_option" if copilot => {
                    "{\"sessionId\": \"saved\", \"configOptions\": [{\"id\": \"mode\", \"currentValue\": \"https://agentclientprotocol.com/protocol/session-modes#agent\"}, {\"id\": \"model\", \"currentValue\": \"fixture\", \"options\": [{\"value\": \"fixture\", \"name\": \"Fixture\", \"_meta\": {\"supportsVision\": true}}]}, {\"id\": \"allow_all\", \"currentValue\": \"off\"}]}"
                }
                "initialize" if args[0] == "acp" => {
                    "{\"protocolVersion\":1,\"agentCapabilities\":{\"sessionCapabilities\":{\"resume\":{}}}}"
                }
                "thread/start" | "thread/resume"
                    if std::path::Path::new("native-policy").exists() =>
                {
                    let mode = std::fs::read_to_string("native-policy").unwrap();
                    let cwd = json_string(env::current_dir().unwrap().to_str().unwrap());
                    let requested = (line.contains("auto_review"), line.contains("read-only"));
                    if requested.0 && mode == "timeout" {
                        continue;
                    } else if requested.0 && mode == "reject" {
                        writeln!(
                            stdout,
                            "{{\"id\":{id},\"error\":{{\"code\":-32602,\"message\":\"unsupported reviewer\"}}}}"
                        )
                        .unwrap();
                    } else {
                        if method == "thread/start" {
                            loaded_settings = None;
                        }
                        let (native, read_only) = *loaded_settings
                            .get_or_insert((requested.0 && mode != "missing", requested.1));
                        let reviewer = if native { "auto_review" } else { "user" };
                        let network = mode == "unsafe";
                        let sandbox = if read_only {
                            "readOnly"
                        } else {
                            "workspaceWrite"
                        };
                        let root = if mode == "other-root" {
                            "\"elsewhere\""
                        } else {
                            &cwd
                        };
                        let roots = if mode == "no-roots" {
                            String::new()
                        } else {
                            format!(",\"runtimeWorkspaceRoots\":[{root}]")
                        };
                        let policy = if mode == "no-policy" {
                            ""
                        } else {
                            ",\"approvalPolicy\":\"on-request\""
                        };
                        let reviewer = if mode == "no-reviewer" {
                            String::new()
                        } else {
                            format!(",\"approvalsReviewer\":\"{reviewer}\"")
                        };
                        let sandbox = if mode == "no-sandbox" {
                            String::new()
                        } else {
                            format!(
                                ",\"sandbox\":{{\"type\":\"{sandbox}\",\"networkAccess\":{network},\"writableRoots\":[]}}"
                            )
                        };
                        write_response(
                            &mut stdout,
                            &id,
                            &format!(
                                "{{\"thread\":{{\"id\":\"saved\",\"cwd\":{cwd}}},\"cwd\":{cwd}{roots}{policy}{reviewer}{sandbox}}}"
                            ),
                        );
                    }
                    stdout.flush().unwrap();
                    continue;
                }
                "thread/resume" if line.contains("vanished") => return,
                "thread/start" | "thread/resume" if line.contains("reject-effort") => {
                    writeln!(
                        stdout,
                        "{{\"id\":{id},\"error\":{{\"code\":-32602,\"message\":\"unsupported effort token=hidden\"}}}}"
                    )
                    .unwrap();
                    stdout.flush().unwrap();
                    continue;
                }
                "thread/resume" if line.contains("reject-speed") => {
                    writeln!(
                        stdout,
                        "{{\"id\":{id},\"error\":{{\"code\":-32602,\"message\":\"unsupported serviceTier\"}}}}"
                    )
                    .unwrap();
                    stdout.flush().unwrap();
                    continue;
                }
                "thread/resume" if line.contains("mismatch") => {
                    let cwd = json_string(&env::current_dir().unwrap().to_string_lossy());
                    let reply = format!(
                        "{{\"cwd\":{cwd},\"thread\":{{\"id\":\"mismatch\",\"cwd\":\".forgra/worktrees/pool/released\"}}}}"
                    );
                    write_response(&mut stdout, &id, &reply);
                    stdout.flush().unwrap();
                    continue;
                }
                "thread/resume" | "session/resume" if line.contains("expired") => {
                    writeln!(
                        stdout,
                        "{{\"id\":{id},\"error\":{{\"code\":-1,\"message\":\"expired\"}}}}"
                    )
                    .unwrap();
                    stdout.flush().unwrap();
                    continue;
                }
                "session/set_mode" if approval_test => {
                    let mode = json_field_string(&line, "modeId").unwrap();
                    write_response(
                        &mut stdout,
                        &id,
                        &format!("{{\"currentModeId\":{}}}", json_string(&mode)),
                    );
                    stdout.flush().unwrap();
                    continue;
                }
                "session/resume" | "session/new" if proposal_test => {
                    "{\"sessionId\":\"saved\",\"modes\":{\"currentModeId\":\"plan\",\"availableModes\":[{\"id\":\"plan\"},{\"id\":\"default\"}]}}"
                }
                "session/set_mode" if proposal_test => "{\"currentModeId\":\"default\"}",
                "session/resume" | "session/new" if std::path::Path::new("plan-mode").exists() => {
                    "{\"sessionId\":\"saved\",\"modes\":{\"currentModeId\":\"plan\",\"availableModes\":[{\"id\":\"plan\"}]}}"
                }
                "session/resume" | "session/new" => {
                    "{\"sessionId\":\"saved\",\"modes\":{\"currentModeId\":\"default\",\"availableModes\":[{\"id\":\"default\"}]}}"
                }
                "thread/compact/start" => {
                    stdout
                        .write_all(b"{\"method\":\"turn/started\",\"params\":{\"threadId\":\"saved\",\"turn\":{\"id\":\"compact\"}}}\n")
                        .unwrap();
                    if !std::path::Path::new("unconfirmed").exists() {
                        stdout
                            .write_all(b"{\"method\":\"item/completed\",\"params\":{\"threadId\":\"saved\",\"turnId\":\"compact\",\"item\":{\"id\":\"ctx\",\"type\":\"contextCompaction\"}}}\n")
                            .unwrap();
                    }
                    stdout
                        .write_all(b"{\"method\":\"turn/completed\",\"params\":{\"threadId\":\"saved\",\"turn\":{\"id\":\"compact\",\"status\":\"completed\"}}}\n")
                        .unwrap();
                    "{}"
                }
                "thread/resume" => {
                    let cwd = if std::path::Path::new("report-cwd").exists() {
                        format!(
                            ",\"cwd\":{}",
                            json_string(env::current_dir().unwrap().to_str().unwrap())
                        )
                    } else {
                        String::new()
                    };
                    let tier = if line.contains("ultrafast") {
                        ",\"serviceTier\":\"priority\""
                    } else {
                        ""
                    };
                    let policy = if line.contains("\"approvalPolicy\":\"never\"") {
                        "never"
                    } else {
                        "on-request"
                    };
                    let sandbox = if line.contains("read-only") {
                        "readOnly"
                    } else if line.contains("danger-full-access") {
                        "dangerFullAccess"
                    } else {
                        "workspaceWrite"
                    };
                    write_response(
                        &mut stdout,
                        &id,
                        &format!(
                            "{{\"thread\":{{\"id\":\"saved\"{cwd}}}{tier},\"approvalsReviewer\":\"user\",\"approvalPolicy\":\"{policy}\",\"sandbox\":{{\"type\":\"{sandbox}\"}}}}"
                        ),
                    );
                    stdout.flush().unwrap();
                    continue;
                }
                "thread/start" => "{\"thread\":{\"id\":\"saved\"}}",
                "session/prompt" | "turn/start" if line.contains("disconnect") => return,
                "session/prompt" if line.contains("clarification") => {
                    pending_ask = Some(id);
                    stdout
                        .write_all(b"{\"id\":\"clarify\",\"method\":\"session/request_input\",\"params\":{\"sessionId\":\"saved\",\"message\":\"Which?\",\"requestedSchema\":{\"type\":\"object\"}}}\n")
                        .unwrap();
                    stdout.flush().unwrap();
                    continue;
                }
                "turn/steer" if line.contains("ack-after-completion") => {
                    stdout
                        .write_all(b"{\"method\":\"turn/completed\",\"params\":{\"turn\":{\"id\":\"reply\",\"status\":\"completed\",\"items\":[{\"type\":\"agentMessage\",\"text\":\"Original handoff\"}]}}}\n")
                        .unwrap();
                    write_response(&mut stdout, &id, "{\"turnId\":\"reply\"}");
                    stdout.flush().unwrap();
                    continue;
                }
                "turn/steer" if line.contains("complete-and-close") => {
                    stdout
                        .write_all(b"{\"method\":\"turn/completed\",\"params\":{\"turn\":{\"id\":\"reply\",\"status\":\"completed\"}}}\n")
                        .unwrap();
                    stdout
                        .write_all(b"{\"method\":\"item/completed\",\"params\":{\"item\":{\"type\":\"agentMessage\",\"text\":\"Late reply\"}}}\n")
                        .unwrap();
                    stdout.flush().unwrap();
                    return;
                }
                "turn/steer" if line.contains("hold-first") => {
                    first_steer = Some(id);
                    continue;
                }
                "turn/steer" => {
                    write_response(&mut stdout, &id, "{\"turnId\":\"reply\"}");
                    if let Some(previous) = first_steer.take() {
                        stdout
                            .write_all(b"{\"method\":\"thread/tokenUsage/updated\",\"params\":{\"threadId\":\"saved\",\"tokenUsage\":{\"total\":{\"inputTokens\":100,\"outputTokens\":2,\"cachedInputTokens\":0}}}}\n")
                            .unwrap();
                        writeln!(
                            stdout,
                            "{{\"id\":{previous},\"error\":{{\"code\":-32600,\"message\":\"no active turn to steer\"}}}}"
                        )
                        .unwrap();
                        stdout
                            .write_all(b"{\"method\":\"turn/completed\",\"params\":{\"turn\":{\"id\":\"reply\",\"status\":\"completed\"}}}\n")
                            .unwrap();
                    }
                    stdout.flush().unwrap();
                    continue;
                }
                "turn/start" if line.contains("async-ask-probe") => {
                    write_response(&mut stdout, &id, "{\"turn\":{\"id\":\"ask-race\"}}");
                    for method in ["item/started", "item/completed"] {
                        writeln!(
                            stdout,
                            "{{\"method\":\"{method}\",\"params\":{{\"turnId\":\"ask-race\",\"item\":{{\"type\":\"agentMessage\",\"id\":\"eta\",\"delivery\":\"async\",\"questions\":null,\"text\":\"ETA five minutes\"}}}}}}"
                        )
                        .unwrap();
                    }
                    stdout
                        .write_all(b"{\"method\":\"item/completed\",\"params\":{\"turnId\":\"ask-race\",\"item\":{\"type\":\"agentMessage\",\"id\":\"async-ask\",\"delivery\":\"async\",\"text\":\"Which color?\",\"questions\":[{\"title\":\"Which color?\",\"options\":[\"Blue\",\"Green\"]}]}}}\n")
                        .unwrap();
                    stdout
                        .write_all(b"{\"method\":\"turn/completed\",\"params\":{\"turn\":{\"id\":\"ask-race\",\"status\":\"completed\",\"items\":[{\"type\":\"agentMessage\",\"id\":\"async-ask\",\"delivery\":\"async\",\"text\":\"Which color?\",\"questions\":[{\"title\":\"Which color?\",\"options\":[\"Blue\",\"Green\"]}]}]}}}\n")
                        .unwrap();
                    stdout.flush().unwrap();
                    continue;
                }
                "turn/start" if line.contains("probe-async") => {
                    write_response(&mut stdout, &id, "{\"turn\":{\"id\":\"interview\"}}");
                    stdout
                        .write_all(b"{\"method\":\"turn/completed\",\"params\":{\"threadId\":\"saved\",\"turn\":{\"id\":\"stale\",\"status\":\"completed\",\"items\":[{\"type\":\"agentMessage\",\"id\":\"stale\",\"delivery\":\"async\",\"phase\":\"final_answer\",\"text\":\"Which scope?\\n- Audit\\n- Fix\",\"questions\":[{\"title\":\"Which scope?\",\"options\":[\"Audit\",\"Fix\"]},{\"title\":\"Anything else?\"}]}]}}}\n")
                        .unwrap();
                    stdout
                        .write_all(b"{\"method\":\"item/started\",\"params\":{\"threadId\":\"saved\",\"turnId\":\"interview\",\"item\":{\"type\":\"agentMessage\",\"id\":\"call_1\",\"delivery\":\"async\",\"phase\":\"final_answer\",\"text\":\"Which scope?\\n- Audit\\n- Fix\",\"questions\":[{\"title\":\"Which scope?\",\"options\":[\"Audit\",\"Fix\"]},{\"title\":\"Anything else?\"}]}}}\n")
                        .unwrap();
                    stdout
                        .write_all(b"{\"method\":\"item/completed\",\"params\":{\"threadId\":\"saved\",\"turnId\":\"interview\",\"item\":{\"type\":\"agentMessage\",\"id\":\"call_1\",\"delivery\":\"async\",\"phase\":\"final_answer\",\"text\":\"Which scope?\\n- Audit\\n- Fix\",\"questions\":[{\"title\":\"Which scope?\",\"options\":[\"Audit\",\"Fix\"]},{\"title\":\"Anything else?\"}]}}}\n")
                        .unwrap();
                    stdout.flush().unwrap();
                    continue;
                }
                "turn/interrupt" if line.contains("interview") => {
                    stdout
                        .write_all(b"{\"method\":\"turn/completed\",\"params\":{\"threadId\":\"saved\",\"turn\":{\"id\":\"interview\",\"status\":\"interrupted\",\"items\":[{\"type\":\"agentMessage\",\"id\":\"call_1\",\"delivery\":\"async\",\"phase\":\"final_answer\",\"text\":\"Which scope?\\n- Audit\\n- Fix\",\"questions\":[{\"title\":\"Which scope?\",\"options\":[\"Audit\",\"Fix\"]},{\"title\":\"Anything else?\"}]}]}}}\n")
                        .unwrap();
                    "{}"
                }
                "turn/start" if line.contains("Which scope?") => {
                    write_response(&mut stdout, &id, "{\"turn\":{\"id\":\"followup\"}}");
                    stdout
                        .write_all(b"{\"method\":\"turn/completed\",\"params\":{\"threadId\":\"saved\",\"turn\":{\"id\":\"followup\",\"status\":\"completed\",\"items\":[{\"type\":\"agentMessage\",\"id\":\"call_2\",\"delivery\":\"async\",\"questions\":[{\"title\":\"Ship now?\",\"options\":[\"Yes\",\"No\"]}]}]}}}\n")
                        .unwrap();
                    stdout.flush().unwrap();
                    continue;
                }
                "turn/start" if line.contains("Ship now?") => {
                    write_response(&mut stdout, &id, "{\"turn\":{\"id\":\"done\"}}");
                    stdout
                        .write_all(b"{\"method\":\"item/completed\",\"params\":{\"threadId\":\"saved\",\"turnId\":\"done\",\"item\":{\"type\":\"plan\",\"text\":\"Ship it\"}}}\n")
                        .unwrap();
                    stdout
                        .write_all(b"{\"method\":\"turn/completed\",\"params\":{\"threadId\":\"saved\",\"turn\":{\"id\":\"done\",\"status\":\"completed\",\"items\":[]}}}\n")
                        .unwrap();
                    stdout.flush().unwrap();
                    continue;
                }
                "turn/interrupt" => {
                    stdout
                        .write_all(b"{\"method\":\"thread/tokenUsage/updated\",\"params\":{\"threadId\":\"saved\",\"tokenUsage\":{\"total\":{\"inputTokens\":120,\"outputTokens\":8,\"cachedInputTokens\":0}}}}\n")
                        .unwrap();
                    "{}"
                }
                "session/prompt"
                    if proposal_test
                        && line.contains("probe-plan")
                        && (!copilot || args.iter().any(|a| a == "--available-tools")) =>
                {
                    if copilot {
                        assert!(args.iter().any(|a| a == "--available-tools"));
                    } else {
                        assert_eq!(args, ["acp", "--sandbox"]);
                    }
                    assert!(line.contains("<proposed_plan>"));
                    if line.contains("probe-plan-question") {
                        stdout
                            .write_all(b"{\"method\":\"session/update\",\"params\":{\"sessionId\":\"saved\",\"update\":{\"sessionUpdate\":\"agent_message_chunk\",\"content\":{\"type\":\"text\",\"text\":\"Which option?\"}}}}\n")
                            .unwrap();
                        stdout
                            .write_all(b"{\"method\":\"session/update\",\"params\":{\"sessionId\":\"saved\",\"update\":{\"sessionUpdate\":\"agent_message_chunk\",\"promptId\":99999,\"content\":{\"type\":\"text\",\"text\":\"<proposed_plan>old</proposed_plan>\"}}}}\n")
                            .unwrap();
                    } else {
                        stdout
                            .write_all(b"{\"method\":\"session/update\",\"params\":{\"sessionId\":\"saved\",\"update\":{\"sessionUpdate\":\"agent_message_chunk\",\"messageId\":\"progress\",\"content\":{\"type\":\"text\",\"text\":\"Preparing\"}}}}\n")
                            .unwrap();
                        stdout
                            .write_all(b"{\"method\":\"session/update\",\"params\":{\"sessionId\":\"saved\",\"update\":{\"sessionUpdate\":\"agent_message_chunk\",\"messageId\":\"proposal\",\"content\":{\"type\":\"text\",\"text\":\"<proposed_\"}}}}\n")
                            .unwrap();
                        stdout
                            .write_all(b"{\"method\":\"session/update\",\"params\":{\"sessionId\":\"saved\",\"update\":{\"sessionUpdate\":\"agent_message_chunk\",\"content\":{\"type\":\"text\",\"text\":\"plan>Ship it</proposed_plan>\"}}}}\n")
                            .unwrap();
                    }
                    "{\"stopReason\":\"end_turn\"}"
                }
                "session/prompt" if full_review && line.contains("Inspect all staged") => {
                    assert_eq!(args, ["acp", "--dangerously-skip-permissions"]);
                    pending_ask = Some(id);
                    stdout
                        .write_all(b"{\"id\":\"review-permission\",\"method\":\"session/request_permission\",\"params\":{\"sessionId\":\"saved\",\"toolCall\":{\"kind\":\"execute\",\"title\":\"Git\",\"rawInput\":{\"CommandLine\":\"git remote -v\"}},\"options\":[{\"kind\":\"allow_once\",\"optionId\":\"once\",\"name\":\"Allow once\"},{\"kind\":\"reject_once\",\"optionId\":\"deny\",\"name\":\"Deny\"}]}}\n")
                        .unwrap();
                    stdout.flush().unwrap();
                    continue;
                }
                "session/prompt" if review_test && line.contains("Inspect all staged") => {
                    if copilot {
                        assert!(args.iter().any(|a| a == "--available-tools"));
                    } else {
                        assert_eq!(args, ["acp", "--sandbox"]);
                    }
                    stdout
                        .write_all(b"{\"method\":\"session/update\",\"params\":{\"sessionId\":\"saved\",\"update\":{\"sessionUpdate\":\"agent_message_chunk\",\"content\":{\"type\":\"text\",\"text\":\"1. First finding\\n2. Second finding\"}}}}\n")
                        .unwrap();
                    "{\"stopReason\":\"end_turn\"}"
                }
                "session/prompt" if line.contains("probe-images") => {
                    writeln!(
                        stdout,
                        "{}",
                        std::fs::read_to_string("image-output").unwrap()
                    )
                    .unwrap();
                    "{\"stopReason\":\"end_turn\"}"
                }
                "session/prompt" => {
                    if approval_test {
                        std::fs::write("approval-args", args.join(" ")).unwrap();
                    }
                    if !copilot && (review_test || proposal_test) {
                        assert_eq!(args, ["acp"]);
                    }
                    if let Ok(status) = std::fs::read_to_string("compact-status") {
                        writeln!(
                            stdout,
                            "{{\"method\":\"session/update\",\"params\":{{\"sessionId\":\"saved\",\"update\":{{\"sessionUpdate\":\"compaction_update\",\"status\":{},\"compactionId\":\"maintenance\"}}}}}}",
                            json_string(&status)
                        )
                        .unwrap();
                    }
                    stdout
                        .write_all(b"{\"method\":\"session/update\",\"params\":{\"sessionId\":\"saved\",\"update\":{\"sessionUpdate\":\"agent_message_chunk\",\"content\":{\"type\":\"text\",\"text\":\"ACP reply\"}}}}\n")
                        .unwrap();
                    "{\"stopReason\":\"end_turn\"}"
                }
                "turn/start" => {
                    write_response(&mut stdout, &id, "{\"turn\":{\"id\":\"reply\"}}");
                    if line.contains("probe-images") {
                        writeln!(
                            stdout,
                            "{}",
                            std::fs::read_to_string("image-output").unwrap()
                        )
                        .unwrap();
                    } else if proposal_test && line.contains("probe-plan") {
                        if line.contains("probe-plan-question") {
                            stdout
                                .write_all(b"{\"method\":\"item/completed\",\"params\":{\"thread_id\":\"old\",\"item\":{\"type\":\"plan\",\"text\":\"stale\"}}}\n")
                                .unwrap();
                            stdout
                                .write_all(b"{\"method\":\"item/completed\",\"params\":{\"turn_id\":\"old\",\"item\":{\"type\":\"plan\",\"text\":\"stale\"}}}\n")
                                .unwrap();
                            stdout
                                .write_all(b"{\"method\":\"item/agentMessage/delta\",\"params\":{\"delta\":\"Which option?\"}}\n")
                                .unwrap();
                        } else {
                            stdout
                                .write_all(b"{\"method\":\"item/plan/delta\",\"params\":{\"delta\":\"Ship \"}}\n")
                                .unwrap();
                            stdout
                                .write_all(b"{\"method\":\"item/plan/delta\",\"params\":{\"delta\":\"draft\"}}\n")
                                .unwrap();
                            stdout
                                .write_all(b"{\"method\":\"item/completed\",\"params\":{\"item\":{\"type\":\"plan\",\"text\":\"Ship it\"}}}\n")
                                .unwrap();
                        }
                        stdout
                            .write_all(b"{\"method\":\"turn/completed\",\"params\":{\"turn\":{\"id\":\"reply\",\"status\":\"completed\"}}}\n")
                            .unwrap();
                    } else if review_test && line.contains("Inspect all staged") {
                        stdout
                            .write_all(b"{\"method\":\"item/agentMessage/delta\",\"params\":{\"delta\":\"1. First finding\\n2. Second finding\"}}\n")
                            .unwrap();
                        stdout
                            .write_all(b"{\"method\":\"turn/completed\",\"params\":{\"turn\":{\"id\":\"reply\",\"status\":\"completed\",\"items\":[{\"type\":\"agentMessage\",\"text\":\"1. First finding\\n2. Second finding\"}]}}}\n")
                            .unwrap();
                    } else if line.contains("native-denial") {
                        if line.contains("auto_review") {
                            stdout
                                .write_all(b"{\"id\":\"native-denial\",\"method\":\"item/commandExecution/requestApproval\",\"params\":{\"threadId\":\"saved\",\"turnId\":\"reply\",\"itemId\":\"cmd\",\"command\":\"git status\"}}\n")
                                .unwrap();
                        } else {
                            stdout
                                .write_all(b"{\"id\":\"native-denial\",\"method\":\"item/permissions/requestApproval\",\"params\":{\"threadId\":\"saved\",\"turnId\":\"reply\",\"itemId\":\"write\",\"permissions\":{\"fileSystem\":{\"write\":[\"file.txt\"]}}}}\n")
                                .unwrap();
                        }
                    } else if line.contains("cleanup-test") {
                        if line.contains("cleanup-test-id-only") {
                            stdout
                                .write_all(b"{\"method\":\"item/commandExecution/requestApproval\",\"params\":{\"threadId\":\"saved\",\"turnId\":\"reply\",\"itemId\":\"cleanup\",\"reason\":\"cleanup-reason\"},\"id\":\"cleanup\"}\n")
                                .unwrap();
                        } else {
                            stdout
                                .write_all(b"{\"method\":\"item/started\",\"params\":{\"threadId\":\"saved\",\"turnId\":\"reply\",\"item\":{\"type\":\"commandExecution\",\"id\":\"cleanup\",\"command\":\"Remove-Item scratch.tmp\"}}}\n")
                                .unwrap();
                            stdout
                                .write_all(b"{\"method\":\"item/commandExecution/requestApproval\",\"params\":{\"threadId\":\"saved\",\"turnId\":\"reply\",\"itemId\":\"cleanup\",\"command\":\"Remove-Item scratch.tmp\",\"reason\":\"cleanup-reason\"},\"id\":\"cleanup\"}\n")
                                .unwrap();
                        }
                    } else if line.contains("clarification") {
                        stdout
                            .write_all(b"{\"id\":\"clarify\",\"method\":\"item/tool/requestUserInput\",\"params\":{\"questions\":[{\"id\":\"q\",\"question\":\"Which?\",\"options\":[]}]}}\n")
                            .unwrap();
                    } else if line.contains("interrupt-me") {
                        stdout
                            .write_all(b"{\"method\":\"thread/tokenUsage/updated\",\"params\":{\"threadId\":\"saved\",\"tokenUsage\":{\"total\":{\"inputTokens\":100,\"outputTokens\":2,\"cachedInputTokens\":0}}}}\n")
                            .unwrap();
                    } else if line.contains("terminal-only") {
                        stdout
                            .write_all(b"{\"method\":\"turn/plan/updated\",\"params\":{\"threadId\":\"saved\",\"turnId\":\"reply\",\"plan\":[{\"step\":\"Check output\",\"status\":\"inProgress\"}]}}\n")
                            .unwrap();
                        stdout
                            .write_all(b"{\"method\":\"thread/tokenUsage/updated\",\"params\":{\"threadId\":\"saved\",\"turnId\":\"reply\",\"tokenUsage\":{\"last\":{\"totalTokens\":80},\"modelContextWindow\":100}}}\n")
                            .unwrap();
                        stdout
                            .write_all(b"{\"method\":\"thread/compacted\",\"params\":{\"threadId\":\"saved\",\"turnId\":\"reply\"}}\n")
                            .unwrap();
                        stdout
                            .write_all(b"{\"method\":\"thread/tokenUsage/updated\",\"params\":{\"threadId\":\"saved\",\"turnId\":\"reply\",\"tokenUsage\":{\"last\":{\"totalTokens\":30},\"modelContextWindow\":100}}}\n")
                            .unwrap();
                        stdout
                            .write_all(b"{\"method\":\"thread/settings/updated\",\"params\":{\"threadId\":\"saved\",\"turnId\":\"reply\",\"threadSettings\":{\"model\":\"another-model\"}}}\n")
                            .unwrap();
                        stdout
                            .write_all(b"{\"method\":\"thread/tokenUsage/updated\",\"params\":{\"threadId\":\"saved\",\"turnId\":\"reply\",\"tokenUsage\":{\"last\":{\"totalTokens\":42},\"modelContextWindow\":100}}}\n")
                            .unwrap();
                        stdout
                            .write_all(b"{\"method\":\"turn/plan/updated\",\"params\":{\"threadId\":\"saved\",\"turnId\":\"stale\",\"plan\":[]}}\n")
                            .unwrap();
                        stdout
                            .write_all(b"{\"method\":\"thread/compacted\",\"params\":{\"threadId\":\"stale\",\"turnId\":\"reply\"}}\n")
                            .unwrap();
                        stdout
                            .write_all(b"{\"method\":\"thread/tokenUsage/updated\",\"params\":{\"threadId\":\"saved\",\"tokenUsage\":{\"total\":{\"inputTokens\":140,\"outputTokens\":11,\"cachedInputTokens\":0}}}}\n{\"method\":\"turn/completed\",\"params\":{\"turn\":{\"id\":\"reply\",\"status\":\"completed\",\"items\":[{\"type\":\"agentMessage\",\"text\":\"Terminal answer\"}]}}}\n")
                            .unwrap();
                    } else {
                        stdout
                            .write_all(b"{\"method\":\"item/agentMessage/delta\",\"params\":{\"delta\":\"Codex reply\"}}\n{\"method\":\"turn/completed\",\"params\":{\"turn\":{\"id\":\"reply\",\"status\":\"completed\",\"items\":[{\"type\":\"agentMessage\",\"text\":\"Codex reply\"}]}}}\n")
                            .unwrap();
                    }
                    stdout.flush().unwrap();
                    continue;
                }
                _ => "",
            };
            if !reply.is_empty() {
                write_response(&mut stdout, &id, reply);
                if method == "session/resume" && std::path::Path::new("advertise-compact").exists()
                {
                    stdout
                        .write_all(b"{\"method\":\"session/update\",\"params\":{\"sessionId\":\"saved\",\"update\":{\"sessionUpdate\":\"available_commands_update\",\"availableCommands\":[{\"name\":\"compact\"}]}}}\n")
                        .unwrap();
                }
                stdout.flush().unwrap();
                continue;
            }
        }
        match method.as_str() {
            "account/read" => {
                if mode == "large-fatal-error" {
                    let noise = "fatal-error-noise"
                        .repeat(LARGE_DIAGNOSTIC_SIZE / "fatal-error-noise".len() + 1);
                    let message = format!(
                        "{} app-server exited fatal-error-tail",
                        &noise[..LARGE_DIAGNOSTIC_SIZE]
                    );
                    stdout
                        .write_all(
                            format!(
                                "{{\"id\":{},\"error\":{{\"code\":-32000,\"message\":{}}}}}\n",
                                id,
                                json_string(&message)
                            )
                            .as_bytes(),
                        )
                        .expect("write large fatal error");
                    stdout.flush().expect("flush stdout");
                    continue;
                }
                thread::sleep(Duration::from_millis(250));
                write_response(
                    &mut stdout,
                    &id,
                    "{\"account\":null,\"requiresOpenaiAuth\":false}",
                );
            }
            "initialize" => {
                write_response(
                    &mut stdout,
                    &id,
                    "{\"userAgent\":\"forgra-test\",\"codexHome\":null,\"platformFamily\":\"test\",\"platformOs\":\"test\"}",
                );
                if mode == "large-stderr" {
                    stdout.flush().unwrap();
                    while !std::path::Path::new("start-stderr").exists() {
                        thread::sleep(Duration::from_millis(5));
                    }
                    let noise =
                        "pooled-stderr".repeat(LARGE_DIAGNOSTIC_SIZE / "pooled-stderr".len() + 1);
                    eprint!("{}", &noise[..LARGE_DIAGNOSTIC_SIZE]);
                    eprintln!("useful stderr tail");
                    writeln!(record, "stderr written").unwrap();
                }
            }
            "account/rateLimits/read" | "account/rateLimitResetCredit/consume"
                if mode == "banked-reset" =>
            {
                let mut log = OpenOptions::new()
                    .append(true)
                    .create(true)
                    .open("requests.jsonl")
                    .unwrap();
                writeln!(log, "{line}").unwrap();
                let path = if method == "account/rateLimits/read" {
                    "limits.json"
                } else {
                    "outcome.json"
                };
                let response = std::fs::read_to_string(path).unwrap();
                if method == "account/rateLimitResetCredit/consume" {
                    if response == "rejected" {
                        writeln!(
                            stdout,
                            "{{\"id\":{id},\"error\":{{\"code\":-1,\"message\":\"credit refused\"}}}}"
                        )
                        .unwrap();
                        stdout.flush().unwrap();
                        continue;
                    }
                    std::fs::copy("updated.json", "limits.json").unwrap();
                    if response == "disconnect" {
                        return;
                    }
                    if response == "timeout" {
                        continue;
                    }
                }
                write_response(&mut stdout, &id, &response);
            }
            "account/rateLimits/read" if ask => {
                write_response(
                    &mut stdout,
                    &id,
                    "{\"rateLimits\":{\"primary\":{\"usedPercent\":25,\"windowDurationMins\":300}}}",
                );
            }
            "account/rateLimits/read" => {
                write_response(&mut stdout, &id, "{\"rateLimitsByLimitId\":{}}");
            }
            "model/list" => {
                if mode == "notification-spam" {
                    for index in 0..20_000 {
                        writeln!(
                            stdout,
                            "{{\"method\":\"thread/status/changed\",\"params\":{{\"threadId\":\"thread_fake\",\"sequence\":{}}}}}",
                            index
                        )
                        .expect("write unrelated notification spam");
                    }
                } else {
                    stdout
                        .write_all(
                            b"{\"method\":\"thread/status/changed\",\"params\":{\"threadId\":\"thread_fake\"}}\n",
                        )
                        .expect("write unrelated notification");
                }
                write_response(&mut stdout, &id, "{\"models\":[]}");
            }
            "thread/read" => {
                if mode == "oversized-interleaved" {
                    let noise = "interleaved-noise"
                        .repeat(LARGE_DIAGNOSTIC_SIZE / "interleaved-noise".len() + 1);
                    writeln!(
                        stdout,
                        "{{\"method\":\"diagnostic/noise\",\"params\":{{\"message\":{}}}}}",
                        json_string(&noise[..LARGE_DIAGNOSTIC_SIZE])
                    )
                    .expect("write oversized interleaved notification");
                    stdout
                        .write_all(
                            b"{\"id\":\"question_fake\",\"method\":\"item/tool/requestUserInput\",\"params\":{\"questions\":[{\"id\":\"q1\",\"header\":\"Need input\",\"question\":\"Choose an answer\",\"options\":[{\"label\":\"First\",\"description\":\"first option\"},{\"label\":\"Second\",\"description\":\"second option\"}],\"isOther\":false}]}}\n",
                        )
                        .expect("write user-input request");
                    write_response(
                        &mut stdout,
                        &id,
                        "{\"thread\":{\"id\":\"thread_fake\",\"status\":{\"type\":\"active\"}}}",
                    );
                    stdout.flush().expect("flush stdout");
                    continue;
                }
                pending_thread_read_id = Some(id);
                stdout
                    .write_all(
                        b"{\"id\":\"question_fake\",\"method\":\"item/tool/requestUserInput\",\"params\":{\"questions\":[{\"id\":\"q1\",\"header\":\"Need input\",\"question\":\"Choose an answer\",\"options\":[{\"label\":\"First\",\"description\":\"first option\"},{\"label\":\"Second\",\"description\":\"second option\"}],\"isOther\":false}]}}\n",
                    )
                    .expect("write user-input request");
            }
            _ => {
                write_response(&mut stdout, &id, "{}");
            }
        }
        stdout.flush().expect("flush stdout");
    }
}

fn write_response(stdout: &mut std::io::Stdout, id: &str, result: &str) {
    stdout
        .write_all(b"{\"id\":")
        .expect("write response prefix");
    stdout.write_all(id.as_bytes()).expect("write response id");
    stdout
        .write_all(b",\"result\":")
        .expect("write response result key");
    stdout
        .write_all(result.as_bytes())
        .expect("write response result");
    stdout.write_all(b"}\n").expect("write response suffix");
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
    let end = rest
        .find(',')
        .or_else(|| rest.find('}'))
        .unwrap_or(rest.len());
    Some(rest[..end].trim().to_owned())
}
