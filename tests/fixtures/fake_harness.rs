use std::env;
use std::fs::OpenOptions;
use std::io::{BufRead, Read, Write};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

mod delayed_codex;
#[cfg(forgra_fixture_integration)]
mod integration;
#[cfg(windows)]
mod windows_console;

const LARGE_NOISE_SIZE: usize = 1024 * 1024 + 8192;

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

fn harness_name() -> String {
    let arg0 = env::args_os().next().unwrap_or_default();
    Path::new(&arg0)
        .file_stem()
        .and_then(|name| name.to_str())
        .unwrap_or("unknown")
        .to_owned()
}

fn record_invocation(
    record: &mut std::fs::File,
    harness: &str,
    cwd: &str,
    args_json: &str,
    stdin: Option<&str>,
) {
    let stdin_json = stdin.map(json_string).unwrap_or_else(|| "null".to_owned());
    let line = format!(
        "{{\"harness\":{},\"cwd\":{},\"args\":[{}],\"stdin\":{}}}\n",
        json_string(harness),
        json_string(cwd),
        args_json,
        stdin_json
    );
    let _ = record.lock();
    record.write_all(line.as_bytes()).expect("write record");
    record.flush().expect("flush record");
    let _ = record.unlock();
}

fn json_id(line: &str) -> String {
    let Some(start) = line.find("\"id\":") else {
        return "null".to_owned();
    };
    let rest = &line[start + 5..];
    let mut end = rest.len();
    for (index, ch) in rest.char_indices() {
        if ch == ',' || ch == '}' {
            end = index;
            break;
        }
    }
    rest[..end].trim().to_owned()
}

fn json_string_field(line: &str, field: &str) -> Option<String> {
    let marker = format!("\"{}\":\"", field);
    let start = line.find(&marker)? + marker.len();
    let rest = &line[start..];
    let end = rest.find('"')?;
    Some(rest[..end].to_owned())
}

fn requested_service_tier_json(line: &str) -> &'static str {
    if line.contains("\"serviceTier\":\"fast\"") {
        "\"priority\""
    } else {
        "\"default\""
    }
}

fn fake_codex_app_output(mode: &str) -> String {
    match mode {
        "success-json" => "{\"harness\":\"codex\",\"ok\":true}".to_owned(),
        "codex-app-idle-recovery-stale-turn" => "{\"harness\":\"codex\",\"turn\":2}".to_owned(),
        "windows-sandbox-failure" => {
            "windows sandbox: runner error: CreateProcessAsUserW failed: 5".to_owned()
        }
        "exit-mid-turn" => "fake codex exited mid-turn".to_owned(),
        "nonzero-stderr" => "fake harness failure on codex".to_owned(),
        _ => "{\"harness\":\"codex\",\"ok\":true}".to_owned(),
    }
}

fn write_thread_read_response(stdout: &mut std::io::Stdout, id: &str, status: &str) {
    writeln!(
        stdout,
        "{{\"id\":{},\"result\":{{\"thread\":{{\"id\":\"thread_fake\",\"status\":{{\"type\":\"{}\"}}}}}}}}",
        id,
        status
    )
    .unwrap();
}

fn codex_turn_id(turn_start_count: u32) -> String {
    format!("turn_fake_{}", turn_start_count)
}

fn wait_for_rate_limit_event(gate: &str) {
    std::io::stdout().flush().unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while !Path::new(gate).exists() {
        assert!(std::time::Instant::now() < deadline, "missing {gate}");
        thread::sleep(Duration::from_millis(10));
    }
}

fn write_rate_limit_turn(heartbeat_id: Option<&str>) {
    let retry = include_str!("codex-rate-limit.json").trim();
    println!("{}", retry.replace("turn_fake_1", "stale"));
    println!("{}", retry.replace("thread_fake", "stale"));
    println!("{}", retry.replace("429", "503"));
    println!("{}", retry.replace("true", "false"));
    let quoted = json_string(retry);
    println!(r#"{{"method":"item/agentMessage/delta","params":{{"delta":{quoted}}}}}"#);
    println!("{retry}");
    println!(r#"{{"method":"thread/status/changed","params":{{"status":{{"type":"active"}}}}}}"#);
    println!(
        r#"{{"method":"thread/tokenUsage/updated","params":{{"threadId":"thread_fake","turnId":"turn_fake_1","tokenUsage":{{"total":{{"inputTokens":12,"outputTokens":5}},"last":{{"inputTokens":12,"outputTokens":5}}}}}}}}"#
    );
    println!(r#"{{"method":"warning","params":{{"message":"diagnostic"}}}}"#);
    println!(
        r#"{{"method":"item/started","params":{{"turnId":"stale","item":{{"type":"reasoning"}}}}}}"#
    );
    println!("{}", retry.replace("1/5", "2/5"));
    if heartbeat_id.is_some() {
        wait_for_rate_limit_event("retry-visible");
    }
    println!(
        r#"{{"method":"item/reasoning/textDelta","params":{{"turnId":"turn_fake_1","delta":"resumed"}}}}"#
    );
    if let Some(id) = heartbeat_id {
        wait_for_rate_limit_event("retry-cleared");
        // Interleaved activity takes precedence over this heartbeat status.
        write_thread_read_response(&mut std::io::stdout(), id, "idle");
    }
    println!("{retry}");
    println!(
        r#"{{"method":"turn/completed","params":{{"threadId":"thread_fake","turn":{{"id":"turn_fake_1","status":"completed","items":[{{"type":"plan","text":"Recovered"}}]}}}}}}"#
    );
}

fn write_success_codex_turn(stdout: &mut std::io::Stdout, mode: &str, turn_id: &str) {
    let output = fake_codex_app_output(mode);
    let output_json = json_string(&output);
    let turn_id_json = json_string(turn_id);
    let large_raw_stream = "codex-app-large-raw-stream";
    writeln!(
        stdout,
        "{{\"method\":\"thread/tokenUsage/updated\",\"params\":{{\"threadId\":\"thread_fake\",\"turnId\":{},\"tokenUsage\":{{\"total\":{{\"inputTokens\":12,\"outputTokens\":5,\"cachedInputTokens\":3,\"cacheWriteInputTokens\":0}},\"last\":{{\"inputTokens\":12,\"outputTokens\":5,\"cachedInputTokens\":3,\"cacheWriteInputTokens\":0,\"model\":\"shim-codex\",\"serviceTier\":\"default\"}}}}}}}}",
        turn_id_json
    )
    .unwrap();
    writeln!(
        stdout,
        "{{\"method\":\"item/completed\",\"params\":{{\"threadId\":\"thread_fake\",\"turnId\":{},\"item\":{{\"type\":\"commandExecution\",\"id\":\"cmd_fake\"}}}}}}",
        turn_id_json
    )
    .unwrap();
    if mode == large_raw_stream {
        let noise = "codex-noise".repeat(LARGE_NOISE_SIZE / "codex-noise".len() + 1);
        writeln!(
            stdout,
            "{{\"method\":\"item/commandExecution/outputDelta\",\"params\":{{\"threadId\":\"thread_fake\",\"turnId\":{},\"itemId\":\"cmd_fake\",\"delta\":{}}}}}",
            turn_id_json,
            json_string(&noise[..LARGE_NOISE_SIZE])
        )
        .unwrap();
    }
    writeln!(
        stdout,
        "{{\"method\":\"item/agentMessage/delta\",\"params\":{{\"threadId\":\"thread_fake\",\"turnId\":{},\"itemId\":\"item_fake\",\"delta\":{}}}}}",
        turn_id_json,
        output_json
    )
    .unwrap();
    writeln!(
        stdout,
        "{{\"method\":\"turn/completed\",\"params\":{{\"threadId\":\"thread_fake\",\"turn\":{{\"id\":{},\"items\":[{{\"type\":\"agentMessage\",\"id\":\"item_fake\",\"text\":{},\"phase\":null,\"memoryCitation\":null}}],\"itemsView\":\"full\",\"status\":\"completed\",\"error\":null,\"startedAt\":0,\"completedAt\":1,\"durationMs\":1}}}}}}",
        turn_id_json,
        output_json
    )
    .unwrap();
}

const ASYNC_ITEM: &str = r#"{"type":"agentMessage","id":"call_1","phase":"final_answer","delivery":"async","text":"Which greeting?\n- Hello\n- Welcome\n\nWhat punctuation?","questions":[{"title":"Which greeting?","options":["Hello","Welcome"]},{"title":"What punctuation?","options":null}]}"#;

fn write_async_plan_turn(mode: &str, number: u32, request: &str, interrupted: bool) {
    if number == 1 {
        if mode == "async-summary" {
            println!(
                r#"{{"method":"turn/completed","params":{{"threadId":"thread_fake","turn":{{"id":"turn_fake_1","status":"completed","itemsView":"summary","items":[{{"type":"agentMessage","id":"only","delivery":"async","questions":[{{"title":"Summary only?","options":["Yes","No"]}}]}}]}}}}}}"#
            );
            return;
        }
        for event in ["item/started", "item/completed"] {
            println!(
                r#"{{"method":"{event}","params":{{"threadId":"thread_fake","turnId":"turn_fake_1","item":{ASYNC_ITEM}}}}}"#
            );
        }
        println!(
            r#"{{"method":"thread/tokenUsage/updated","params":{{"threadId":"thread_fake","turnId":"turn_fake_1","tokenUsage":{{"total":{{"inputTokens":10,"outputTokens":3}},"last":{{"inputTokens":10,"outputTokens":3}}}}}}}}"#
        );
        println!(
            r##"{{"method":"item/completed","params":{{"threadId":"thread_fake","turnId":"turn_fake_1","item":{{"id":"p1","type":"plan","text":"# Obsolete"}}}}}}"##
        );
        if mode == "async-race" {
            println!(
                r#"{{"method":"turn/completed","params":{{"threadId":"thread_fake","turn":{{"id":"turn_fake_1","itemsView":"summary","items":[{ASYNC_ITEM}],"status":"completed"}}}}}}"#
            );
        }
        return;
    }
    assert_eq!(number, 2);
    assert!(interrupted);
    for expected in [
        r#""threadId":"thread_fake""#,
        r#""mode":"plan""#,
        "Which greeting?",
        "Welcome",
        "What punctuation?",
        "Two dots",
    ] {
        assert!(
            request.contains(expected),
            "missing {expected} in continuation"
        );
    }
    println!(
        r#"{{"method":"item/completed","params":{{"threadId":"other","turnId":"turn_fake_2","item":{ASYNC_ITEM}}}}}"#
    );
    println!(
        r#"{{"method":"turn/completed","params":{{"threadId":"thread_fake","turn":{{"id":"turn_fake_1","status":"completed","items":[{ASYNC_ITEM}]}}}}}}"#
    );
    println!(
        r##"{{"method":"item/plan/delta","params":{{"turnId":"turn_fake_2","itemId":"p2","delta":"# Partial"}}}}"##
    );
    if mode != "async-race" {
        println!(
            r##"{{"method":"item/completed","params":{{"turnId":"turn_fake_2","item":{{"id":"p2","type":"plan","text":"# Welcome.."}}}}}}"##
        );
    }
    println!(
        r#"{{"method":"thread/tokenUsage/updated","params":{{"threadId":"thread_fake","turnId":"turn_fake_2","tokenUsage":{{"total":{{"inputTokens":24,"outputTokens":7}},"last":{{"inputTokens":14,"outputTokens":4}}}}}}}}"#
    );
    println!(
        r#"{{"method":"turn/completed","params":{{"threadId":"thread_fake","turn":{{"id":"turn_fake_2","status":"completed","itemsView":"summary","items":[{{"type":"agentMessage","text":"Assistant summary"}}]}}}}}}"#
    );
}

fn run_fake_codex_app_server(mode: &str) {
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout();
    let mut pending_user_input = false;
    let mut pending_permissions_approval = false;
    let mut pending_mcp_elicitation = false;
    let mut thread_effort = None;
    let mut turn_start_count = 0_u32;
    let mut reads = 0;
    let mut limit_reads = 0;
    let mut interrupted = false;
    for line in stdin.lock().lines() {
        let line = line.expect("read app-server stdin");
        let id = json_id(&line);
        if line.contains("\"method\":\"initialize\"") {
            if mode == "codex-app-large-stderr" {
                let noise =
                    "codex-app-stderr".repeat(LARGE_NOISE_SIZE / "codex-app-stderr".len() + 1);
                eprint!("{}", &noise[..LARGE_NOISE_SIZE]);
                eprintln!("useful app-server stderr tail");
                thread::sleep(Duration::from_millis(50));
            }
            writeln!(
                stdout,
                "{{\"id\":{},\"result\":{{\"userAgent\":\"forgra-fake-codex/0.0.0\",\"codexHome\":\"C:\\\\\\\\fake-codex\",\"platformFamily\":\"windows\",\"platformOs\":\"windows\"}}}}",
                id
            )
            .unwrap();
        } else if line.contains("\"method\":\"account/read\"") {
            writeln!(
                stdout,
                "{{\"id\":{},\"result\":{{\"account\":{{\"type\":\"chatgpt\",\"email\":\"fake@example.com\",\"planType\":\"{}\"}},\"requiresOpenaiAuth\":true}}}}",
                id, if mode == "identity" {"fake-plan"} else {"pro"}
            )
            .unwrap();
        } else if line.contains("\"method\":\"account/rateLimits/read\"") {
            if mode == "console-probe" {
                limit_reads += 1;
                if limit_reads == 2 {
                    println!(
                        r#"{{"id":{id},"error":{{"code":-1,"message":"limits unavailable"}}}}"#
                    );
                    continue;
                }
                if limit_reads > 2 {
                    continue;
                }
            }
            writeln!(
                stdout,
                "{{\"id\":{},\"result\":{{\"rateLimits\":{{\"primary\":{{\"usedPercent\":1,\"windowDurationMins\":300}},\"secondary\":{{\"usedPercent\":2,\"windowDurationMins\":10080}}}},\"rateLimitsByLimitId\":{{\"codex\":{{\"primary\":{{\"usedPercent\":1,\"windowDurationMins\":300}},\"secondary\":{{\"usedPercent\":2,\"windowDurationMins\":10080}}}}}},\"rateLimitResetCredits\":{{\"availableCount\":2}}}}}}",
                id
            )
            .unwrap();
        } else if line.contains("\"method\":\"config/read\"") {
            writeln!(
                stdout,
                "{{\"id\":{},\"result\":{{\"config\":{{\"service_tier\":null}},\"origins\":{{}}}}}}",
                id
            )
            .unwrap();
        } else if line.contains("\"method\":\"model/list\"") {
            writeln!(
                stdout,
                "{{\"id\":{},\"result\":{{\"data\":[{{\"id\":\"shim-codex\",\"model\":\"shim-codex\",\"displayName\":\"Shim Codex\",\"hidden\":false,\"supportedReasoningEfforts\":[{{\"reasoningEffort\":\"low\",\"description\":\"low\"}}],\"defaultReasoningEffort\":\"low\",\"isDefault\":true,\"description\":\"fake\",\"upgrade\":null,\"upgradeInfo\":null,\"availabilityNux\":null,\"inputModalities\":[\"text\",\"image\"],\"supportsPersonality\":false,\"serviceTiers\":[{{\"id\":\"fast\",\"name\":\"Fast\",\"description\":\"Fast service\"}}],\"defaultServiceTier\":null}}],\"nextCursor\":null}}}}",
                id
            )
            .unwrap();
        } else if line.contains("\"method\":\"thread/start\"")
            || line.contains("\"method\":\"thread/resume\"")
        {
            if mode == "async-repair" {
                turn_start_count = 0;
            }
            if mode == "codex-app-service-tier-error" && line.contains("\"serviceTier\":\"fast\"") {
                writeln!(
                    stdout,
                    "{{\"id\":{},\"error\":{{\"code\":-32602,\"message\":\"fast service tier unavailable\"}}}}",
                    id
                )
                .unwrap();
                stdout.flush().unwrap();
                continue;
            }
            assert!(!line.contains("collaborationMode"));
            thread_effort = json_string_field(&line, "model_reasoning_effort");
            if mode == "codex-app-thread-effort-error" {
                writeln!(stdout, "{{\"id\":{},\"error\":{{\"code\":-32602,\"message\":\"unsupported effort at thread start\"}}}}", id).unwrap();
                stdout.flush().unwrap();
                continue;
            }
            let requested_effort_json = json_string("high");
            let requested_service_tier_json = requested_service_tier_json(&line);
            writeln!(
                stdout,
                "{{\"id\":{},\"result\":{{\"thread\":{{\"id\":\"thread_fake\",\"sessionId\":\"session_fake\",\"forkedFromId\":null,\"parentThreadId\":null,\"preview\":\"fake\",\"ephemeral\":true,\"modelProvider\":\"openai\",\"createdAt\":0,\"updatedAt\":0,\"status\":{{\"type\":\"idle\"}},\"path\":null,\"cwd\":\"C:\\\\\\\\fake\",\"cliVersion\":\"0.0.0\",\"source\":\"app-server\",\"threadSource\":\"forgra\",\"agentNickname\":null,\"agentRole\":null,\"gitInfo\":null,\"name\":null,\"turns\":[]}},\"model\":\"shim-codex\",\"modelProvider\":\"openai\",\"serviceTier\":{},\"cwd\":\"C:\\\\\\\\fake\",\"instructionSources\":[],\"approvalPolicy\":\"on-request\",\"approvalsReviewer\":\"user\",\"sandbox\":{{\"mode\":\"read-only\"}},\"reasoningEffort\":{}}}}}",
                id,
                requested_service_tier_json,
                requested_effort_json
            )
            .unwrap();
        } else if line.contains("\"method\":\"turn/steer\"") {
            panic!("workflow must not send turn/steer");
        } else if line.contains("\"method\":\"thread/read\"") {
            if mode == "codex-app-heartbeat-stalls" {
                reads += 1;
                println!(
                    r#"{{"method":"thread/status/changed","params":{{"threadId":"thread_fake"}}}}"#
                );
                match reads {
                    1 | 2 => {
                        assert_eq!(turn_start_count, 1);
                        println!(
                            r#"{{"method":"error","params":{{"willRetry":true,"error":{{"codexErrorInfo":{{"http":{{"httpStatusCode":429}}}}}}}}}}"#
                        );
                        write_thread_read_response(&mut stdout, &id, "active");
                    }
                    3 | 4 => {
                        assert_eq!(turn_start_count, 2);
                        assert!(interrupted);
                        if reads == 3 {
                            println!(
                                r#"{{"method":"item/agentMessage/delta","params":{{"threadId":"thread_fake","turnId":"turn_fake_2","delta":"work"}}}}"#
                            );
                        }
                        write_thread_read_response(&mut stdout, &id, "idle");
                    }
                    _ => panic!("unexpected heartbeat"),
                }
            } else if mode == "codex-app-heartbeat-rate-limit" {
                write_rate_limit_turn(Some(&id));
            } else if mode == "codex-app-heartbeat-interleaved-completed" {
                let turn_id = codex_turn_id(turn_start_count);
                write_success_codex_turn(&mut stdout, mode, &turn_id);
                write_thread_read_response(&mut stdout, &id, "active");
            } else if mode == "codex-app-heartbeat-truncated-plan" {
                // Evict the first delta from the 1 MiB replay buffer, leaving the suffix.
                writeln!(
                    stdout,
                    r#"{{"method":"item/plan/delta","params":{{"itemId":"plan","delta":"{}"}}}}"#,
                    "a".repeat(3300)
                )
                .unwrap();
                writeln!(
                    stdout,
                    r#"{{"method":"thread/status/changed","params":{{"padding":"{}"}}}}"#,
                    "x".repeat(1024 * 1024 - 2048)
                )
                .unwrap();
                writeln!(
                    stdout,
                    r#"{{"method":"item/plan/delta","params":{{"itemId":"plan","delta":"Last step"}}}}"#
                )
                .unwrap();
                writeln!(
                    stdout,
                    r#"{{"method":"turn/completed","params":{{"turn":{{"id":"{}","status":"completed","items":[],"itemsView":"notLoaded"}}}}}}"#,
                    codex_turn_id(turn_start_count)
                )
                .unwrap();
                write_thread_read_response(&mut stdout, &id, "active");
            } else if mode == "codex-app-heartbeat-active-completes" {
                // Ignored controls must not turn a retry yield into a failed read.
                println!(r#"{{"method":"turn/completed","params":{{"turn":{{"id":"stale"}}}}}}"#);
                println!(r#"{{"id":"unknown","method":"future/request","params":{{}}}}"#);
                println!("{}", include_str!("codex-rate-limit.json").trim());
                write_thread_read_response(&mut stdout, &id, "active");
                let turn_id = codex_turn_id(turn_start_count);
                write_success_codex_turn(&mut stdout, mode, &turn_id);
            } else if mode == "codex-app-heartbeat-interleaved-user-input" {
                pending_user_input = true;
                writeln!(
                    stdout,
                    "{{\"id\":\"question_fake\",\"method\":\"item/tool/requestUserInput\",\"params\":{{\"questions\":[{{\"id\":\"q1\",\"header\":\"Need input\",\"question\":\"Choose an answer\",\"options\":[{{\"label\":\"First\",\"description\":\"first option\"}},{{\"label\":\"Second\",\"description\":\"second option\"}}],\"isOther\":false}}]}}}}"
                )
                .unwrap();
                write_thread_read_response(&mut stdout, &id, "active");
            } else if mode == "codex-app-heartbeat-interleaved-approval" {
                pending_permissions_approval = true;
                writeln!(
                    stdout,
                    "{{\"id\":\"permissions_fake\",\"method\":\"item/permissions/requestApproval\",\"params\":{{\"reason\":\"Need network\",\"permissions\":{{\"networkAccess\":true,\"writeAccess\":\"workspace\"}},\"scope\":\"session\",\"strictAutoReview\":false}}}}"
                )
                .unwrap();
                write_thread_read_response(&mut stdout, &id, "active");
            } else if matches!(
                mode,
                "codex-app-heartbeat-timeout-progress" | "codex-app-heartbeat-timeout-yield"
            ) {
                println!(
                    r#"{{"method":"item/agentMessage/delta","params":{{"threadId":"thread_fake","turnId":"turn_fake_1","delta":"work"}}}}"#
                );
                if mode == "codex-app-heartbeat-timeout-yield" {
                    println!("{}", include_str!("codex-rate-limit.json").trim());
                }
                // Leave the read unanswered, with progress buffered or already replayed.
            } else if mode == "codex-app-heartbeat-timeout-async" {
                println!(
                    r#"{{"method":"item/started","params":{{"threadId":"thread_fake","turnId":"turn_fake_1","item":{ASYNC_ITEM}}}}}"#
                );
            } else if mode == "codex-app-heartbeat-timeout-user-input" {
                pending_user_input = true;
                writeln!(
                    stdout,
                    "{{\"id\":\"question_fake\",\"method\":\"item/tool/requestUserInput\",\"params\":{{\"questions\":[{{\"id\":\"q1\",\"header\":\"Need input\",\"question\":\"Choose an answer\",\"options\":[{{\"label\":\"First\",\"description\":\"first option\"}},{{\"label\":\"Second\",\"description\":\"second option\"}}],\"isOther\":false}}]}}}}"
                )
                .unwrap();
            } else if mode == "codex-app-heartbeat-timeout-approval" {
                pending_permissions_approval = true;
                writeln!(
                    stdout,
                    "{{\"id\":\"permissions_fake\",\"method\":\"item/permissions/requestApproval\",\"params\":{{\"reason\":\"Need network\",\"permissions\":{{\"networkAccess\":true,\"writeAccess\":\"workspace\"}},\"scope\":\"session\",\"strictAutoReview\":false}}}}"
                )
                .unwrap();
            } else if mode == "codex-app-heartbeat-read-error" {
                writeln!(
                    stdout,
                    "{{\"id\":{},\"error\":{{\"code\":-32000,\"message\":\"thread read failed\"}}}}",
                    id
                )
                .unwrap();
            } else if mode == "codex-app-heartbeat-system-error-restart" {
                write_thread_read_response(&mut stdout, &id, "systemError");
            } else {
                write_thread_read_response(&mut stdout, &id, "idle");
            }
        } else if line.contains("\"method\":\"turn/start\"") {
            turn_start_count += 1;
            let turn_id = codex_turn_id(turn_start_count);
            let turn_id_json = json_string(&turn_id);
            let continuation_prompt =
                line.contains("Continue from the interrupted or stalled work");
            if mode == "codex-app-heartbeat-system-error-restart" && turn_start_count == 2 {
                writeln!(
                    stdout,
                    "{{\"id\":{},\"error\":{{\"code\":-32000,\"message\":\"same-server continuation failed\"}}}}",
                    id
                )
                .unwrap();
                stdout.flush().unwrap();
                continue;
            }
            if mode == "codex-app-idle-recovery-stale-turn" && turn_start_count == 2 {
                for method in ["item/started", "item/completed"] {
                    println!(
                        r#"{{"method":"{method}","params":{{"threadId":"thread_fake","turnId":"turn_fake_2","item":{{"type":"agentMessage","delivery":"async","phase":"final_answer","id":"eta","questions":null,"text":"ETA five minutes"}}}}}}"#
                    );
                }
                let stale_turn_id_json = json_string("turn_fake_1");
                let stale_agent_delta = "stale agent delta from turn 1";
                let stale_agent_delta_json = json_string(stale_agent_delta);
                writeln!(
                    stdout,
                    "{{\"method\":\"item/agentMessage/delta\",\"params\":{{\"threadId\":\"thread_fake\",\"turnId\":{},\"itemId\":\"stale_agent_fake\",\"delta\":{}}}}}",
                    stale_turn_id_json,
                    stale_agent_delta_json
                )
                .unwrap();
                writeln!(
                    stdout,
                    "{{\"method\":\"item/commandExecution/outputDelta\",\"params\":{{\"threadId\":\"thread_fake\",\"turnId\":{},\"itemId\":\"stale_cmd_fake\",\"delta\":\"stale tool output from turn 1\\n\"}}}}",
                    stale_turn_id_json
                )
                .unwrap();
                writeln!(
                    stdout,
                    "{{\"method\":\"item/completed\",\"params\":{{\"threadId\":\"thread_fake\",\"turnId\":{},\"item\":{{\"type\":\"commandExecution\",\"id\":\"stale_cmd_fake\"}}}}}}",
                    stale_turn_id_json
                )
                .unwrap();
                writeln!(
                    stdout,
                    "{{\"method\":\"turn/completed\",\"params\":{{\"threadId\":\"thread_fake\",\"turn\":{{\"id\":{},\"items\":[{{\"type\":\"agentMessage\",\"id\":\"stale_agent_fake\",\"text\":{},\"phase\":null,\"memoryCitation\":null}}],\"itemsView\":\"full\",\"status\":\"completed\",\"error\":null,\"startedAt\":0,\"completedAt\":1,\"durationMs\":1}}}}}}",
                    stale_turn_id_json,
                    stale_agent_delta_json
                )
                .unwrap();
            }
            if mode == "async-race" && turn_start_count == 2 {
                // Even completion can precede the turn/start response.
                println!(
                    r#"{{"id":"early","method":"item/tool/requestUserInput","params":{{"threadId":"thread_fake","turnId":"turn_fake_2","questions":[{{"id":"check","question":"Ready?","options":[{{"label":"Yes"}}]}}]}}}}"#
                );
                write_async_plan_turn(mode, turn_start_count, &line, interrupted);
            }
            let requested_effort = json_string_field(&line, "effort").expect("turn effort");
            assert_eq!(thread_effort.as_ref(), Some(&requested_effort));
            assert!(!line.contains("\"reasoningEffort\""));
            assert_eq!(
                json_string_field(&line, "reasoning_effort"),
                Some(requested_effort.clone())
            );
            let requested_effort_json = match mode {
                "codex-app-effort-error" => {
                    writeln!(stdout, "{{\"id\":{},\"error\":{{\"code\":-32602,\"message\":\"unsupported effort\"}}}}", id).unwrap();
                    stdout.flush().unwrap();
                    continue;
                }
                "codex-app-idle-recovery-stale-turn" if turn_start_count == 2 => "null".to_owned(),
                "codex-app-effort-missing" => "null".to_owned(),
                "async-race" if turn_start_count == 1 => json_string("low"),
                "codex-app-effort-mismatch" => json_string("low"),
                _ => json_string(&requested_effort),
            };
            writeln!(
                stdout,
                "{{\"id\":{},\"result\":{{\"turn\":{{\"id\":{},\"items\":[],\"itemsView\":\"full\",\"status\":\"inProgress\",\"error\":null,\"startedAt\":0,\"completedAt\":null,\"durationMs\":null}},\"reasoningEffort\":{}}}}}",
                id,
                turn_id_json,
                requested_effort_json
            )
            .unwrap();
            stdout.flush().unwrap();
            if mode == "exit-mid-turn" {
                eprintln!("fake codex exited mid-turn");
                std::process::exit(42);
            }
            if mode == "codex-app-rate-limit" {
                write_rate_limit_turn(None);
                continue;
            }
            if mode == "async-race" && turn_start_count == 2 {
                continue;
            }
            if mode == "async-repair" {
                if !line.contains("\"outputSchema\"") {
                    println!(
                        r#"{{"method":"turn/completed","params":{{"turn":{{"id":{turn_id_json},"status":"completed","items":[{{"type":"plan","text":"Add a greeting"}}]}}}}}}"#
                    );
                } else if turn_start_count == 2 {
                    assert!(line.contains("Welcome") && line.contains("Two dots"));
                    write_success_codex_turn(&mut stdout, mode, &turn_id);
                } else if line.contains("User answers to harness questions") {
                    assert!(line.contains("Welcome") && line.contains("Two dots"));
                    std::fs::write("greeting.txt", "Welcome..").unwrap();
                    let output = json_string(
                        r#"{"summary":"Added greeting","validation_summary":"Verified","changed_files":[]}"#,
                    );
                    println!(
                        r#"{{"method":"turn/completed","params":{{"turn":{{"id":{turn_id_json},"status":"completed","items":[{{"type":"agentMessage","text":{output}}}]}}}}}}"#
                    );
                } else {
                    println!(
                        r#"{{"method":"turn/completed","params":{{"turn":{{"id":{turn_id_json},"status":"completed","items":[{ASYNC_ITEM}]}}}}}}"#
                    );
                }
                continue;
            }
            if mode == "async-workflow" && line.contains("Assess the difficulty") {
                let output = json_string(if line.contains("no_split_reason") {
                    r#"{"difficulty":4,"architectural_interactions":1,"implementation_complexity":1,"defect_risk":1,"verification_difficulty":0,"subtasks":[],"no_split_reason":"One local edit.","material_risks":[],"reason":"The change affects greeting output. Verify the punctuation."}"#
                } else if line.contains("architectural_interactions") {
                    r#"{"difficulty":4,"architectural_interactions":1,"implementation_complexity":1,"defect_risk":1,"verification_difficulty":0,"material_risks":[],"reason":"The change affects greeting output. Verify the punctuation."}"#
                } else {
                    r#"{"difficulty":"medium","reason":"The change affects greeting output. Verify the punctuation."}"#
                });
                println!(
                    r#"{{"method":"turn/completed","params":{{"threadId":"thread_fake","turn":{{"id":{turn_id_json},"status":"completed","model":"gpt-6.3-astra","items":[{{"type":"agentMessage","text":{output}}}]}}}}}}"#
                );
                continue;
            }
            if mode == "async-workflow" && line.contains("\"outputSchema\"") {
                assert!(line.contains("Use Welcome with two dots"));
                assert!(!line.contains("Obsolete"));
                std::fs::write("greeting.txt", "Welcome..").unwrap();
                let output = json_string(
                    r#"{"summary":"Added greeting","validation_summary":"Verified","changed_files":[]}"#,
                );
                println!(
                    r#"{{"method":"turn/completed","params":{{"threadId":"thread_fake","turn":{{"id":{turn_id_json},"status":"completed","items":[{{"type":"agentMessage","text":{output}}}]}}}}}}"#
                );
                continue;
            }
            if mode == "async-workflow" && line.contains("User answers to harness questions") {
                for expected in [
                    "Which greeting?",
                    "Welcome",
                    "What punctuation?",
                    "Two dots",
                ] {
                    assert!(line.contains(expected));
                }
                if line.contains("non-empty Markdown artifact") {
                    println!(
                        r#"{{"method":"turn/completed","params":{{"threadId":"thread_fake","turn":{{"id":{turn_id_json},"status":"completed","items":[{{"type":"plan","text":"Use Welcome with two dots"}},{{"type":"agentMessage","text":"Summary"}}]}}}}}}"#
                    );
                } else {
                    write_success_codex_turn(&mut stdout, mode, &turn_id);
                }
                continue;
            }
            if mode.starts_with("async-") {
                write_async_plan_turn(mode, turn_start_count, &line, interrupted);
                stdout.flush().unwrap();
                continue;
            }
            if mode == "codex-app-heartbeat-stalls" {
                if turn_start_count < 3 {
                    continue;
                }
                assert_eq!(reads, 4);
            }
            // Only the original turn streams output. The continuation stalls silently.
            if mode == "streamed-json-no-turn-completed" && turn_start_count > 1 {
                continue;
            }
            if (mode == "codex-app-idle-recovery"
                || mode == "codex-app-idle-recovery-stale-turn"
                || mode == "codex-app-heartbeat-rate-limit"
                || mode == "codex-app-heartbeat-active-completes"
                || mode == "codex-app-heartbeat-interleaved-completed"
                || mode == "codex-app-heartbeat-truncated-plan"
                || mode == "codex-app-heartbeat-interleaved-user-input"
                || mode == "codex-app-heartbeat-interleaved-approval"
                || mode == "codex-app-heartbeat-timeout-user-input"
                || mode == "codex-app-heartbeat-timeout-async"
                || mode == "codex-app-heartbeat-timeout-progress"
                || mode == "codex-app-heartbeat-timeout-yield"
                || mode == "codex-app-heartbeat-timeout-approval"
                || mode == "codex-app-heartbeat-read-error"
                || mode == "codex-app-heartbeat-system-error-restart")
                && turn_start_count == 1
                && !continuation_prompt
            {
                continue;
            }
            if mode == "codex-app-idle-recovery" && turn_start_count == 2 {
                eprintln!(
                    "continuation turn on same thread after interrupt: {}",
                    interrupted
                );
            }
            if mode == "codex-app-heartbeat-read-error" && turn_start_count == 2 {
                eprintln!("request-failure recovery after interrupt: {}", interrupted);
            }
            if mode == "codex-app-heartbeat-system-error-restart" && continuation_prompt {
                eprintln!("restart fallback continuation prompt received");
            }
            if mode == "sleep-for-timeout" {
                thread::sleep(Duration::from_secs(30));
            }
            let output = fake_codex_app_output(mode);
            let output_json = json_string(&output);
            writeln!(
                stdout,
                "{{\"method\":\"thread/tokenUsage/updated\",\"params\":{{\"threadId\":\"thread_fake\",\"turnId\":{},\"tokenUsage\":{{\"total\":{{\"inputTokens\":12,\"outputTokens\":5,\"cachedInputTokens\":3,\"cacheWriteInputTokens\":0}},\"last\":{{\"inputTokens\":12,\"outputTokens\":5,\"cachedInputTokens\":3,\"cacheWriteInputTokens\":0,\"model\":\"shim-codex\",\"serviceTier\":\"default\"}}}}}}}}",
                turn_id_json
            )
            .unwrap();
            writeln!(
                stdout,
                "{{\"method\":\"item/completed\",\"params\":{{\"threadId\":\"thread_fake\",\"turnId\":{},\"item\":{{\"type\":\"commandExecution\",\"id\":\"cmd_fake\"}}}}}}",
                turn_id_json
            )
            .unwrap();
            if mode == "codex-app-context-compaction" {
                writeln!(
                    stdout,
                    "{{\"method\":\"thread/compacted\",\"params\":{{\"threadId\":\"thread_fake\",\"turnId\":{}}}}}",
                    turn_id_json
                )
                .unwrap();
                writeln!(
                    stdout,
                    "{{\"method\":\"item/completed\",\"params\":{{\"threadId\":\"thread_fake\",\"turnId\":{},\"item\":{{\"type\":\"contextCompaction\",\"id\":\"compact_item_fake\"}}}}}}",
                    turn_id_json
                )
                .unwrap();
                writeln!(
                    stdout,
                    "{{\"method\":\"rawResponseItem/completed\",\"params\":{{\"threadId\":\"thread_fake\",\"turnId\":{},\"item\":{{\"type\":\"context_compaction\",\"id\":\"compact_raw_fake\"}}}}}}",
                    turn_id_json
                )
                .unwrap();
            }
            if mode == "nonzero-stderr" || mode == "windows-sandbox-failure" {
                writeln!(
                    stdout,
                    "{{\"method\":\"turn/completed\",\"params\":{{\"threadId\":\"thread_fake\",\"turn\":{{\"id\":{},\"items\":[],\"itemsView\":\"full\",\"status\":\"failed\",\"error\":{{\"message\":{},\"codexErrorInfo\":null,\"additionalDetails\":null}},\"startedAt\":0,\"completedAt\":1,\"durationMs\":1}}}}}}",
                    turn_id_json,
                    output_json
                )
                .unwrap();
            } else if mode == "notloaded-mixed-output" {
                writeln!(
                    stdout,
                    "{{\"method\":\"item/commandExecution/outputDelta\",\"params\":{{\"threadId\":\"thread_fake\",\"turnId\":{},\"itemId\":\"cmd_fake\",\"delta\":\"tool output before final\\n\"}}}}",
                    turn_id_json
                )
                .unwrap();
                writeln!(
                    stdout,
                    "{{\"method\":\"item/agentMessage/delta\",\"params\":{{\"threadId\":\"thread_fake\",\"turnId\":{},\"itemId\":\"item_fake\",\"delta\":{}}}}}",
                    turn_id_json,
                    output_json
                )
                .unwrap();
                writeln!(
                    stdout,
                    "{{\"method\":\"turn/completed\",\"params\":{{\"threadId\":\"thread_fake\",\"turn\":{{\"id\":{},\"items\":[],\"itemsView\":\"notLoaded\",\"status\":\"completed\",\"error\":null,\"startedAt\":0,\"completedAt\":1,\"durationMs\":1}}}}}}",
                    turn_id_json
                )
                .unwrap();
            } else if mode == "streamed-json-no-turn-completed" {
                writeln!(
                    stdout,
                    "{{\"method\":\"item/agentMessage/delta\",\"params\":{{\"threadId\":\"thread_fake\",\"turnId\":{},\"itemId\":\"item_fake\",\"delta\":{}}}}}",
                    turn_id_json,
                    output_json
                )
                .unwrap();
            } else if mode == "request-user-input" {
                pending_user_input = true;
                writeln!(
                    stdout,
                    "{{\"id\":\"question_fake\",\"method\":\"item/tool/requestUserInput\",\"params\":{{\"questions\":[{{\"id\":\"q1\",\"header\":\"Need input\",\"question\":\"Choose an answer\",\"options\":[{{\"label\":\"First\",\"description\":\"first option\"}},{{\"label\":\"Second\",\"description\":\"second option\"}}],\"isOther\":false}}]}}}}"
                )
                .unwrap();
            } else if mode == "request-permissions-approval" {
                pending_permissions_approval = true;
                writeln!(
                    stdout,
                    "{{\"id\":\"permissions_fake\",\"method\":\"item/permissions/requestApproval\",\"params\":{{\"reason\":\"Need network\",\"permissions\":{{\"networkAccess\":true,\"writeAccess\":\"workspace\"}},\"scope\":\"session\",\"strictAutoReview\":false}}}}"
                )
                .unwrap();
            } else if mode == "request-mcp-elicitation" {
                pending_mcp_elicitation = true;
                writeln!(
                    stdout,
                    "{{\"id\":\"elicitation_fake\",\"method\":\"mcpServer/elicitation/request\",\"params\":{{\"message\":\"Allow MCP tool to continue?\",\"requestedSchema\":{{\"type\":\"object\",\"properties\":{{}}}}}}}}"
                )
                .unwrap();
            } else {
                if mode == "codex-app-large-raw-stream" {
                    let noise = "codex-noise".repeat(LARGE_NOISE_SIZE / "codex-noise".len() + 1);
                    writeln!(
                        stdout,
                        "{{\"method\":\"item/commandExecution/outputDelta\",\"params\":{{\"threadId\":\"thread_fake\",\"turnId\":{},\"itemId\":\"cmd_fake\",\"delta\":{}}}}}",
                        turn_id_json,
                        json_string(&noise[..LARGE_NOISE_SIZE])
                    )
                    .unwrap();
                }
                writeln!(
                    stdout,
                    "{{\"method\":\"item/agentMessage/delta\",\"params\":{{\"threadId\":\"thread_fake\",\"turnId\":{},\"itemId\":\"item_fake\",\"delta\":{}}}}}",
                    turn_id_json,
                    output_json
                )
                .unwrap();
                writeln!(
                    stdout,
                    "{{\"method\":\"turn/completed\",\"params\":{{\"threadId\":\"thread_fake\",\"turn\":{{\"id\":{},\"items\":[{{\"type\":\"agentMessage\",\"id\":\"item_fake\",\"text\":{},\"phase\":null,\"memoryCitation\":null}}],\"itemsView\":\"full\",\"status\":\"completed\",\"error\":null,\"startedAt\":0,\"completedAt\":1,\"durationMs\":1}}}}}}",
                    turn_id_json,
                    output_json
                )
                .unwrap();
            }
        } else if pending_user_input
            && line.contains("\"id\":\"question_fake\"")
            && line.contains("\"result\"")
        {
            pending_user_input = false;
            let output = fake_codex_app_output(mode);
            let output_json = json_string(&output);
            let turn_id = codex_turn_id(turn_start_count);
            let turn_id_json = json_string(&turn_id);
            writeln!(
                stdout,
                "{{\"method\":\"item/agentMessage/delta\",\"params\":{{\"threadId\":\"thread_fake\",\"turnId\":{},\"itemId\":\"item_fake\",\"delta\":{}}}}}",
                turn_id_json,
                output_json
            )
            .unwrap();
            writeln!(
                stdout,
                "{{\"method\":\"turn/completed\",\"params\":{{\"threadId\":\"thread_fake\",\"turn\":{{\"id\":{},\"items\":[],\"itemsView\":\"notLoaded\",\"status\":\"completed\",\"error\":null,\"startedAt\":0,\"completedAt\":1,\"durationMs\":1}}}}}}",
                turn_id_json
            )
            .unwrap();
        } else if pending_permissions_approval
            && line.contains("\"id\":\"permissions_fake\"")
            && line.contains("\"result\"")
        {
            pending_permissions_approval = false;
            let approved = line.contains("\"networkAccess\":true")
                && line.contains("\"writeAccess\":\"workspace\"")
                && line.contains("\"scope\":\"session\"")
                && line.contains("\"strictAutoReview\":false");
            if approved {
                let output = fake_codex_app_output(mode);
                let output_json = json_string(&output);
                let turn_id = codex_turn_id(turn_start_count);
                let turn_id_json = json_string(&turn_id);
                writeln!(
                    stdout,
                    "{{\"method\":\"item/agentMessage/delta\",\"params\":{{\"threadId\":\"thread_fake\",\"turnId\":{},\"itemId\":\"item_fake\",\"delta\":{}}}}}",
                    turn_id_json,
                    output_json
                )
                .unwrap();
                writeln!(
                    stdout,
                    "{{\"method\":\"turn/completed\",\"params\":{{\"threadId\":\"thread_fake\",\"turn\":{{\"id\":{},\"items\":[],\"itemsView\":\"notLoaded\",\"status\":\"completed\",\"error\":null,\"startedAt\":0,\"completedAt\":1,\"durationMs\":1}}}}}}",
                    turn_id_json
                )
                .unwrap();
            } else {
                let error = json_string(
                    "permission approval response did not include requested permissions",
                );
                let turn_id = codex_turn_id(turn_start_count);
                let turn_id_json = json_string(&turn_id);
                writeln!(
                    stdout,
                    "{{\"method\":\"turn/completed\",\"params\":{{\"threadId\":\"thread_fake\",\"turn\":{{\"id\":{},\"items\":[],\"itemsView\":\"full\",\"status\":\"failed\",\"error\":{{\"message\":{},\"codexErrorInfo\":null,\"additionalDetails\":null}},\"startedAt\":0,\"completedAt\":1,\"durationMs\":1}}}}}}",
                    turn_id_json,
                    error
                )
                .unwrap();
            }
        } else if pending_mcp_elicitation
            && line.contains("\"id\":\"elicitation_fake\"")
            && line.contains("\"result\"")
        {
            pending_mcp_elicitation = false;
            let accepted =
                line.contains("\"action\":\"accept\"") && line.contains("\"content\":{}");
            if accepted {
                let output = fake_codex_app_output(mode);
                let output_json = json_string(&output);
                let turn_id = codex_turn_id(turn_start_count);
                let turn_id_json = json_string(&turn_id);
                writeln!(
                    stdout,
                    "{{\"method\":\"item/agentMessage/delta\",\"params\":{{\"threadId\":\"thread_fake\",\"turnId\":{},\"itemId\":\"item_fake\",\"delta\":{}}}}}",
                    turn_id_json,
                    output_json
                )
                .unwrap();
                writeln!(
                    stdout,
                    "{{\"method\":\"turn/completed\",\"params\":{{\"threadId\":\"thread_fake\",\"turn\":{{\"id\":{},\"items\":[],\"itemsView\":\"notLoaded\",\"status\":\"completed\",\"error\":null,\"startedAt\":0,\"completedAt\":1,\"durationMs\":1}}}}}}",
                    turn_id_json
                )
                .unwrap();
            } else {
                let error = json_string("user rejected MCP tool call");
                let turn_id = codex_turn_id(turn_start_count);
                let turn_id_json = json_string(&turn_id);
                writeln!(
                    stdout,
                    "{{\"method\":\"turn/completed\",\"params\":{{\"threadId\":\"thread_fake\",\"turn\":{{\"id\":{},\"items\":[],\"itemsView\":\"full\",\"status\":\"failed\",\"error\":{{\"message\":{},\"codexErrorInfo\":null,\"additionalDetails\":null}},\"startedAt\":0,\"completedAt\":1,\"durationMs\":1}}}}}}",
                    turn_id_json,
                    error
                )
                .unwrap();
            }
        } else if line.contains("\"method\":\"turn/interrupt\"") {
            interrupted = true;
            eprintln!("turn interrupt received");
            if mode == "async-race" {
                println!(
                    r#"{{"id":{id},"error":{{"code":-32600,"message":"turn already completed"}}}}"#
                );
            } else {
                writeln!(stdout, "{{\"id\":{},\"result\":{{}}}}", id).unwrap();
                if mode == "async-interrupt" || mode == "async-workflow" {
                    assert!(line.contains("turn_fake_1"));
                    println!(
                        r#"{{"method":"turn/completed","params":{{"threadId":"thread_fake","turn":{{"id":"turn_fake_1","items":[{ASYNC_ITEM}],"status":"interrupted"}}}}}}"#
                    );
                }
            }
        } else if line.contains("\"method\":\"thread/unsubscribe\"") {
            writeln!(stdout, "{{\"id\":{},\"result\":{{}}}}", id).unwrap();
        }
        stdout.flush().unwrap();
    }
}

fn antigravity_acp_config_options(model: &str, effort: &str) -> String {
    format!(
        r#"[{{"id":"model","category":"model","type":"select","currentValue":{},"options":[{{"value":"gemini-4-neon","name":"Gemini Neon"}},{{"value":"gemini-4-helium","name":"Gemini Helium"}},{{"value":"gemini-4-hydrogen","name":"Gemini Hydrogen"}},{{"value":"gemini-4-carbon","name":"Gemini Carbon"}},{{"value":"gemini-4-argon","name":"Gemini Argon"}}]}},{{"id":"thought_level","category":"thought_level","type":"select","currentValue":{},"options":[{{"value":"low","name":"Low"}},{{"value":"medium","name":"Medium"}},{{"value":"high","name":"High"}},{{"value":"xhigh","name":"XHigh"}}]}}]"#,
        json_string(model),
        json_string(effort)
    )
}

fn apply_acp_config_option(request: &str, model: &mut String, effort: &mut String) {
    let value = json_string_field(request, "value").unwrap_or_default();
    match json_string_field(request, "configId").as_deref() {
        Some("model") => *model = value,
        Some("thought_level" | "effort") => *effort = value,
        _ => {}
    }
}

// Each line is a completed assistant reply, or null to exit mid-prompt.
// Optional `.routes` lines (`needle\tjson-reply`) deterministically match
// concurrent auxiliary prompts regardless of arrival order.
fn scripted_acp_plan(record_path: &Path) {
    let script = std::fs::read_to_string(record_path.with_extension("script")).unwrap();
    let routes: Vec<(String, String)> =
        std::fs::read_to_string(record_path.with_extension("routes"))
            .ok()
            .map(|text| {
                text.lines()
                    .filter_map(|line| {
                        let (needle, reply) = line.split_once('\t')?;
                        Some((needle.to_owned(), reply.to_owned()))
                    })
                    .collect()
            })
            .unwrap_or_default();
    let path = record_path.with_extension("requests");
    let lock_path = record_path.with_extension("requests.lock");
    let previous = std::fs::read_to_string(&path).unwrap_or_default();
    let mut model = "gemini-4-neon".to_owned();
    let mut effort = "high".to_owned();
    for line in previous
        .lines()
        .filter(|line| line.contains("\"method\":\"session/set_config_option\""))
    {
        apply_acp_config_option(line, &mut model, &mut effort);
    }
    let mut requests = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .unwrap();
    for request in std::io::stdin().lock().lines() {
        let request = request.unwrap();
        let id = json_id(&request);
        let method = json_string_field(&request, "method");
        let lock = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(false)
            .open(&lock_path)
            .unwrap();
        lock.lock().unwrap();
        let prior_prompts = if method.as_deref() == Some("session/prompt") {
            std::fs::read_to_string(&path)
                .unwrap_or_default()
                .lines()
                .filter(|s| s.contains("\"session/prompt\""))
                .count()
        } else {
            0
        };
        writeln!(requests, "{request}").unwrap();
        requests.flush().unwrap();
        let _ = lock.unlock();
        let result = match method.as_deref() {
            Some("initialize") => {
                r#"{"protocolVersion":1,"agentCapabilities":{"sessionCapabilities":{"resume":{}}}}"#
                    .to_owned()
            }
            Some("session/new" | "session/resume") => format!(
                r#"{{"sessionId":"interview","modes":{{"currentModeId":"plan","availableModes":[{{"id":"plan"}},{{"id":"default"}}]}},"configOptions":{}}}"#,
                antigravity_acp_config_options(&model, &effort)
            ),
            Some("session/set_mode") => r#"{"currentModeId":"default"}"#.to_owned(),
            Some("session/set_config_option") => {
                apply_acp_config_option(&request, &mut model, &mut effort);
                format!(
                    r#"{{"configOptions":{}}}"#,
                    antigravity_acp_config_options(&model, &effort)
                )
            }
            Some("session/prompt") => {
                let routed = routes
                    .iter()
                    .find(|(needle, _)| request.contains(needle.as_str()))
                    .map(|(_, reply)| reply.as_str());
                let reply = routed.unwrap_or_else(|| {
                    script
                        .lines()
                        .nth(prior_prompts)
                        .expect("unexpected automatic retry")
                });
                if reply == "null" {
                    return;
                }
                println!(
                    r#"{{"method":"session/update","params":{{"sessionId":"interview","update":{{"sessionUpdate":"agent_message_chunk","content":{{"type":"text","text":{reply}}}}}}}}}"#
                );
                println!(
                    r#"{{"method":"session/update","params":{{"sessionId":"interview","update":{{"sessionUpdate":"usage_update","usage":{{"inputTokens":7,"outputTokens":3}}}}}}}}"#
                );
                r#"{"stopReason":"end_turn"}"#.to_owned()
            }
            Some("session/cancel") => break,
            _ => panic!("unexpected ACP message: {request}"),
        };
        println!(r#"{{"jsonrpc":"2.0","id":{id},"result":{result}}}"#);
    }
}

fn replay_acp_questions(record_path: &Path) {
    let mut lines = std::io::stdin().lock().lines().map(Result::unwrap);
    let stream = std::fs::read_to_string(record_path.with_extension("stream")).ok();
    let mut model = "gemini-4-neon".to_owned();
    let mut effort = "high".to_owned();
    let mut replies = std::fs::File::create(record_path.with_extension("replies")).unwrap();
    while let Some(request) = lines.next() {
        let id = json_id(&request);
        let method = json_string_field(&request, "method");
        let result = match method.as_deref() {
            Some("initialize") => r#"{"protocolVersion":1,"agentCapabilities":{}}"#.to_owned(),
            Some("session/new") if stream.is_some() => format!(
                r#"{{"sessionId":"plan","modes":{{"currentModeId":"default","availableModes":[{{"id":"default"}}]}},"configOptions":{}}}"#,
                antigravity_acp_config_options(&model, &effort)
            ),
            Some("session/new") => format!(
                r#"{{"sessionId":"plan","modes":{{"currentModeId":"plan","availableModes":[{{"id":"plan"}},{{"id":"default"}}]}},"configOptions":{}}}"#,
                antigravity_acp_config_options(&model, &effort)
            ),
            Some("session/set_mode") => r#"{"currentModeId":"default"}"#.to_owned(),
            Some("session/set_config_option") => {
                apply_acp_config_option(&request, &mut model, &mut effort);
                format!(
                    r#"{{"configOptions":{}}}"#,
                    antigravity_acp_config_options(&model, &effort)
                )
            }
            Some("session/prompt") => {
                for (index, form) in include_str!("antigravity-plan-questions.jsonl")
                    .lines()
                    .enumerate()
                {
                    if let (1, Some(text)) = (index, &stream) {
                        println!(
                            r#"{{"method":"session/update","params":{{"sessionId":"plan","update":{{"sessionUpdate":"agent_message_chunk","content":{{"type":"text","text":"{text}"}}}}}}}}"#
                        );
                    }
                    println!("{form}");
                    writeln!(replies, "{}", lines.next().expect("ACP form reply")).unwrap();
                }
                if stream.is_some() {
                    println!(
                        r#"{{"method":"session/update","params":{{"sessionId":"plan","update":{{"sessionUpdate":"compaction_update","status":"completed","compactionId":"one"}}}}}}"#
                    );
                }
                println!(
                    r#"{{"method":"session/update","params":{{"sessionId":"plan","update":{{"sessionUpdate":"agent_message_chunk","content":{{"type":"text","text":"Questions answered."}}}}}}}}"#
                );
                r#"{"stopReason":"end_turn"}"#.to_owned()
            }
            _ => panic!("unexpected ACP message: {request}"),
        };
        println!(r#"{{"jsonrpc":"2.0","id":{id},"result":{result}}}"#);
    }
}

fn agy_quota_probe(args: &[String], record: &Path) {
    #[cfg(windows)]
    windows_console::record_console(record, &args[0]);
    let scenario = std::fs::read_to_string(record.with_extension("scenario")).unwrap();
    if args == ["quota-child"] {
        let lock = std::fs::File::create(record.with_extension("lock")).unwrap();
        lock.lock().unwrap();
        std::fs::write(record.with_extension("ready"), []).unwrap();
        thread::sleep(Duration::from_secs(30));
        return;
    }
    assert_eq!(args, ["usage", "--json"]);
    assert_eq!(std::io::stdin().read(&mut [0]).unwrap(), 0);
    match scenario.as_str() {
        "success" => return print!("{}", include_str!("agy_usage.json")),
        "argon" => {
            let response = r#"{"status":"SUCCESS","command":{"name":"usage","data":{"groups":[{"buckets":[{"id":"gemini-argon-wtu-weekly","remaining_fraction":0.93}]}]}}}"#;
            return print!("{response}");
        }
        "malformed" => return print!("private response"),
        "empty" => return,
        "positional-group" => {
            let response = r#"{"status":"SUCCESS","command":{"name":"usage","data":{"groups":[[[{"id":"gemini-5h","remaining_fraction":1}]]]}}}"#;
            return print!("{response}");
        }
        "no-buckets" => {
            let response =
                r#"{"status":"SUCCESS","command":{"name":"usage","data":{"groups":[]}}}"#;
            return print!("{response}");
        }
        "unsupported" => eprintln!("Error: unknown command 'usage'."),
        "flag" => println!("flag provided but not defined: -json"),
        "slow-fallback" => {
            thread::sleep(Duration::from_secs(2));
            eprintln!("unknown flag: --json, see agy --help");
        }
        "hang" => {
            eprintln!("unknown flag: --json");
            std::process::Command::new(env::current_exe().unwrap())
                .arg("quota-child")
                .status()
                .unwrap();
        }
        error => eprintln!("{error} private@example.com"),
    }
    std::process::exit(2);
}

fn opencode_usage_limits_envelope(data: &str) -> String {
    format!("{{\"location\":{{\"directory\":\"fixture\"}},\"data\":{data}}}")
}

fn opencode_usage_limits_default_data() -> &'static str {
    r#"{"workspace":{"id":"wrk_fixture_private","name":"private@example.com","usageURL":"https://private.example/console"},"go":{"rolling":{"percent":15,"limited":false,"resetsAt":1792890000000},"weekly":{"percent":30,"limited":false,"resetsAt":1793232000000},"monthly":{"percent":40,"limited":false,"resetsAt":1793491200000}},"budgets":[{"id":"rule_fixture_private","limit":20,"spent":7.6,"scope":"combined","per":"set","coverage":"all","models":[],"vendors":[],"picked":false,"shared":true,"resetsAt":1793491200000}]}"#
}

fn opencode_usage_limits_scenario(scenario: &str) -> Option<Result<String, String>> {
    let response = match scenario {
        "null" => opencode_usage_limits_envelope("null"),
        "go-only" => opencode_usage_limits_envelope(
            r#"{"workspace":{"id":"wrk_fixture_private","name":"private@example.com","usageURL":"https://private.example/console"},"go":{"rolling":{"percent":15,"limited":false,"resetsAt":1792890000000},"weekly":{"percent":30,"limited":false,"resetsAt":1793232000000},"monthly":{"percent":40,"limited":false,"resetsAt":1793491200000}},"budgets":[]}"#,
        ),
        "budget-only" => opencode_usage_limits_envelope(
            r#"{"workspace":{"id":"wrk_fixture_private","name":"private@example.com","usageURL":"https://private.example/console"},"budgets":[{"id":"rule_fixture_private","limit":20,"spent":12.4,"scope":"combined","per":"set","coverage":"all","models":[],"vendors":[],"picked":false,"shared":true,"resetsAt":1793491200000}]}"#,
        ),
        "combined" => opencode_usage_limits_envelope(opencode_usage_limits_default_data()),
        "limited" => opencode_usage_limits_envelope(
            r#"{"workspace":{"id":"wrk_fixture_private","name":"private@example.com","usageURL":"https://private.example/console"},"go":{"rolling":{"percent":12,"limited":true,"resetsAt":1792890000000},"weekly":{"percent":100,"limited":true,"resetsAt":1793232000000},"monthly":{"percent":40,"limited":false,"resetsAt":1793491200000}},"budgets":[]}"#,
        ),
        "reached" => opencode_usage_limits_envelope(
            r#"{"workspace":{"id":"wrk_fixture_private","name":"private@example.com","usageURL":"https://private.example/console"},"budgets":[{"id":"rule_fixture_private","limit":20,"spent":20,"scope":"combined","per":"set","coverage":"all","models":[],"vendors":[],"picked":false,"shared":true,"resetsAt":1793491200000}]}"#,
        ),
        "zero-limit" => opencode_usage_limits_envelope(
            r#"{"workspace":{"id":"wrk_fixture_private","name":"private@example.com","usageURL":"https://private.example/console"},"budgets":[{"id":"rule_fixture_private","limit":0,"spent":0,"scope":"each","per":"set","coverage":"models","models":[{"providerID":"opencode","modelID":"fixture-model","name":"Fixture Model"}],"vendors":[],"picked":false,"shared":false,"resetsAt":1793491200000}]}"#,
        ),
        "partial-malformed" => opencode_usage_limits_envelope(
            r#"{"workspace":{"id":"wrk_fixture_private","name":"private@example.com","usageURL":"https://private.example/console"},"go":{"rolling":{"percent":"private","limited":false,"resetsAt":1792890000000},"weekly":{"percent":30,"limited":false,"resetsAt":1793232000000}},"budgets":[{"id":"rule_fixture_private","limit":20,"spent":7.6,"scope":"combined","per":"set","coverage":"all","models":[],"vendors":[],"picked":false,"shared":true,"resetsAt":1793491200000}]}"#,
        ),
        "unsupported" => r#"{"unexpected":true}"#.to_owned(),
        "unsupported-version" => {
            return Some(Err("HTTP 404 Not Found: private@example.com".to_owned()));
        }
        "failed" => {
            return Some(Err(
                "HTTP 503 private@example.com wrk_fixture_private".to_owned()
            ));
        }
        "slow" => {
            thread::sleep(Duration::from_secs(30));
            opencode_usage_limits_envelope(opencode_usage_limits_default_data())
        }
        _ => return None,
    };
    Some(Ok(response))
}

fn opencode_usage_limits_probe(args: &[String], record: &Path) {
    #[cfg(windows)]
    windows_console::record_console(record, &args[0]);
    if args == ["api-child"] {
        let lock = std::fs::File::create(record.with_extension("opencode-limits-lock")).unwrap();
        lock.lock().unwrap();
        std::fs::write(record.with_extension("opencode-limits-ready"), []).unwrap();
        thread::sleep(Duration::from_secs(30));
        return;
    }
    let auto_update = env::var("OPENCODE_DISABLE_AUTOUPDATE").ok();
    let project_config = env::var("OPENCODE_DISABLE_PROJECT_CONFIG").ok();
    let json_option = |value: Option<String>| {
        value.map_or_else(|| "null".to_owned(), |value| json_string(&value))
    };
    std::fs::write(
        record.with_extension("opencode-limits-env"),
        format!(
            "{{\"OPENCODE_DISABLE_AUTOUPDATE\":{},\"OPENCODE_DISABLE_PROJECT_CONFIG\":{}}}",
            json_option(auto_update),
            json_option(project_config)
        ),
    )
    .unwrap();
    assert_eq!(std::io::stdin().read(&mut [0]).unwrap(), 0);
    let scenario = env::var("FORGRA_FAKE_OPENCODE_USAGE_LIMITS")
        .or_else(|_| env::var("FORGRA_FAKE_OPENCODE_USAGE_LIMITS_JSON"))
        .or_else(|_| env::var("FORGRA_FAKE_OPENCODE_LIMITS"))
        .or_else(|_| env::var("FORGRA_FAKE_OPENCODE_LIMITS_SCENARIO"))
        .ok()
        .or_else(|| std::fs::read_to_string(record.with_extension("opencode-limits-scenario")).ok())
        .or_else(|| std::fs::read_to_string(record.with_extension("scenario")).ok())
        .map(|value| value.trim().to_owned())
        .unwrap_or_else(|| "combined".to_owned());
    if scenario == "hang" {
        let status = std::process::Command::new(env::current_exe().unwrap())
            .arg("api-child")
            .status()
            .unwrap();
        std::process::exit(status.code().unwrap_or(1));
    }
    if scenario.starts_with('{') || scenario.starts_with('[') {
        print!("{scenario}");
        return;
    }
    let outcome = match opencode_usage_limits_scenario(&scenario) {
        Some(outcome) => outcome,
        None => Err(format!("{scenario} private@example.com")),
    };
    match outcome {
        Ok(response) => print!("{response}"),
        Err(message) => {
            eprintln!("{message}");
            std::process::exit(1);
        }
    }
}

fn opencode_acp_config(session: &str, model: &str, effort: &str, mode: &str) -> String {
    let session = json_string(session);
    let model = json_string(model);
    let effort = json_string(effort);
    let mode = json_string(mode);
    format!(
        r#"{{"sessionId":{session},"configOptions":[{{"id":"model","category":"model","type":"select","currentValue":{model},"options":[{{"value":"opencode/deepseek-v4.1-flash-free","name":"DeepSeek V4.1 Flash Free"}},{{"value":"opencode/fixture-model","name":"Fixture Model"}},{{"value":"opencode/alt","name":"Alternate Model"}},{{"value":"opencode-go/deepseek-v4.1-flash","name":"Flash"}}]}},{{"id":"effort","category":"thought_level","type":"select","currentValue":{effort},"options":[{{"value":"default","name":"Default"}},{{"value":"low","name":"Low"}},{{"value":"high","name":"High"}},{{"value":"max","name":"Max"}}]}},{{"id":"mode","category":"mode","type":"select","currentValue":{mode},"options":[{{"value":"build","name":"Build"}},{{"value":"plan","name":"Plan"}},{{"value":"forgra-readonly","name":"Forgra Read-only"}}]}}]}}"#
    )
}

fn opencode_late_usage_enabled() -> bool {
    env::var_os("FORGRA_FAKE_OPENCODE_NO_USAGE").is_none()
}

fn sleep_opencode_usage_delay() {
    let delay = env::var("FORGRA_FAKE_OPENCODE_USAGE_DELAY_MS")
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or(0);
    if delay > 0 {
        thread::sleep(Duration::from_millis(delay));
    }
}

fn run_opencode_acp_fixture(state_path: &Path) -> std::io::Result<()> {
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout();
    let mut session = "fake-opencode".to_owned();
    let mut model = "opencode/deepseek-v4.1-flash-free".to_owned();
    let mut effort = "default".to_owned();
    let mut mode = "build".to_owned();
    let mut cost = 0.0_f64;
    enum WaitingFor {
        Steering,
        Form,
    }
    let mut pending = None;
    const END_TURN: &str =
        r#"{"stopReason":"end_turn","usage":{"inputTokens":10,"outputTokens":4}}"#;
    let load_state =
        |model: &mut String, effort: &mut String, mode: &mut String, cost: &mut f64| {
            if let Ok(text) = std::fs::read_to_string(state_path) {
                let mut parts = text.splitn(4, '|');
                for field in [model, effort, mode] {
                    if let Some(value) = parts.next().filter(|value| !value.is_empty()) {
                        *field = value.to_owned();
                    }
                }
                if let Some(value) = parts.next().and_then(|value| value.parse::<f64>().ok()) {
                    *cost = value;
                }
            }
        };
    let save_state = |model: &str, effort: &str, mode: &str, cost: f64| {
        let _ = std::fs::write(state_path, format!("{model}|{effort}|{mode}|{cost:.6}"));
    };
    let send_update = |stdout: &mut std::io::Stdout,
                       session: &str,
                       update: &str|
     -> std::io::Result<()> {
        let session = json_string(session);
        writeln!(
            stdout,
            "{{\"jsonrpc\":\"2.0\",\"method\":\"session/update\",\"params\":{{\"sessionId\":{session},\"update\":{update}}}}}"
        )?;
        stdout.flush()
    };
    let send_chunk = |stdout: &mut std::io::Stdout,
                      session: &str,
                      text: &str|
     -> std::io::Result<()> {
        let text = json_string(text);
        send_update(
            stdout,
            session,
            &format!(
                r#"{{"sessionUpdate":"agent_message_chunk","content":{{"type":"text","text":{text}}}}}"#
            ),
        )
    };
    let send_usage = |stdout: &mut std::io::Stdout,
                      session: &str,
                      cost: &mut f64,
                      model: &str,
                      effort: &str,
                      mode: &str|
     -> std::io::Result<()> {
        *cost += 0.20;
        save_state(model, effort, mode, *cost);
        let model = json_string(model);
        send_update(
            stdout,
            session,
            &format!(
                r#"{{"sessionUpdate":"usage_update","used":100,"size":1000,"usage":{{"inputTokens":10,"outputTokens":4,"cachedReadTokens":2,"cachedWriteTokens":1,"model":{model}}},"cost":{{"currency":"USD","amount":{:.2}}}}}"#,
                *cost
            ),
        )
    };
    let send_result =
        |stdout: &mut std::io::Stdout, id: &str, result: &str| -> std::io::Result<()> {
            writeln!(
                stdout,
                "{{\"jsonrpc\":\"2.0\",\"id\":{id},\"result\":{result}}}"
            )?;
            stdout.flush()
        };
    let mut lines = stdin.lock().lines();
    while let Some(line) = lines.next() {
        let line = line?;
        let id = json_id(&line);
        let method = json_string_field(&line, "method");
        match method.as_deref() {
            Some("initialize") => {
                send_result(
                    &mut stdout,
                    &id,
                    r#"{"protocolVersion":1,"agentCapabilities":{"loadSession":true,"sessionCapabilities":{"resume":{},"fork":{},"additionalDirectories":{}},"promptCapabilities":{"image":true,"embeddedContext":true}},"_meta":{"steering":{"supported":true}}}"#,
                )?;
            }
            Some("session/fork") => {
                assert!(line.contains("\"additionalDirectories\":[]"));
                load_state(&mut model, &mut effort, &mut mode, &mut cost);
                session = "forked-opencode".to_owned();
                send_result(
                    &mut stdout,
                    &id,
                    &opencode_acp_config(&session, &model, &effort, &mode),
                )?;
            }
            Some("session/new" | "session/resume") => {
                if method.as_deref() == Some("session/new") {
                    session = "fake-opencode".to_owned();
                    model = "opencode/deepseek-v4.1-flash-free".to_owned();
                    effort = "default".to_owned();
                    mode = "build".to_owned();
                    cost = 0.0;
                    save_state(&model, &effort, &mode, cost);
                } else {
                    session = json_string_field(&line, "sessionId")
                        .unwrap_or_else(|| "fake-opencode".to_owned());
                    load_state(&mut model, &mut effort, &mut mode, &mut cost);
                }
                send_update(
                    &mut stdout,
                    &session,
                    r#"{"sessionUpdate":"available_commands_update","availableCommands":[{"name":"compact","description":"Compact context"},{"name":"inspect-demo","description":"Inspect this session"}]}"#,
                )?;
                send_result(
                    &mut stdout,
                    &id,
                    &opencode_acp_config(&session, &model, &effort, &mode),
                )?;
            }
            Some("session/set_config_option" | "session/set_mode") => {
                if method.as_deref() == Some("session/set_mode") {
                    if let Some(value) = json_string_field(&line, "modeId") {
                        mode = value;
                    }
                } else {
                    let value = json_string_field(&line, "value").unwrap_or_default();
                    match json_string_field(&line, "configId").as_deref() {
                        Some("model") => model = value,
                        Some("effort" | "thought_level") => effort = value,
                        Some("mode") => mode = value,
                        _ => {}
                    }
                }
                save_state(&model, &effort, &mode, cost);
                send_result(
                    &mut stdout,
                    &id,
                    &opencode_acp_config(&session, &model, &effort, &mode),
                )?;
            }
            Some("session/delete") => {
                send_result(&mut stdout, &id, "{}")?;
            }
            Some("session/prompt") => {
                if line.contains("INTERACTIVE_APPROVAL_PROBE") {
                    std::fs::write(".git/approval-agent", &mode)?;
                }
                if line.contains("ASK_SIMULATE_MUTATION") {
                    assert_eq!(mode, "forgra-readonly");
                    std::fs::write("unexpected-change.txt", "simulated shell write")?;
                }
                if line.contains("ASK_SHELL_73") {
                    assert_eq!(mode, "forgra-readonly");
                    let session_json = json_string(&session);
                    for n in 0..73 {
                        writeln!(
                            stdout,
                            r#"{{"jsonrpc":"2.0","id":"shell-{n}","method":"session/request_permission","params":{{"sessionId":{session_json},"toolCall":{{"toolCallId":"tool-{n}","kind":"execute","name":"shell","rawInput":{{"command":"cargo test case_{n}"}}}},"options":[{{"optionId":"always","kind":"allow_always","name":"Always"}},{{"optionId":"yes","kind":"allow_once","name":"Allow once"}},{{"optionId":"no","kind":"reject_once","name":"Deny"}}]}}}}"#
                        )?;
                        stdout.flush()?;
                        let reply = lines.next().expect("permission response")?;
                        assert_eq!(
                            json_string_field(&reply, "optionId").as_deref(),
                            Some("yes")
                        );
                    }
                }
                if line.contains("WAIT_STEER") {
                    send_chunk(&mut stdout, &session, "working\n")?;
                    pending = Some((id, WaitingFor::Steering));
                    continue;
                }
                if line.contains("ASK_PLAN_QUESTION") {
                    let session_json = json_string(&session);
                    let request = format!(
                        r#"{{"jsonrpc":"2.0","id":"opencode-form","method":"elicitation/create","params":{{"sessionId":{session_json},"message":"Which file should the OpenCode plan cover?","requestedSchema":{{"type":"object","properties":{{"file":{{"type":"string", "description":"File path"}}}},"required":["file"]}}}}}}"#
                    );
                    println!("{request}");
                    stdout.flush()?;
                    pending = Some((id, WaitingFor::Form));
                    continue;
                }
                if line.contains("/inspect-demo") {
                    if line.contains("proposed_plan") || mode != "forgra-readonly" {
                        return Err(std::io::Error::other(
                            "provider command lost Plan restrictions",
                        ));
                    }
                    send_chunk(
                        &mut stdout,
                        &session,
                        "<proposed_plan>provider output</proposed_plan>",
                    )?;
                } else if line.contains("/compact") {
                    send_update(
                        &mut stdout,
                        &session,
                        r#"{"sessionUpdate":"compaction_update","status":"completed","compactionId":"opencode-compact-1"}"#,
                    )?;
                    send_chunk(&mut stdout, &session, "Compacted\n")?;
                } else if line.contains("<proposed_plan>") {
                    send_chunk(
                        &mut stdout,
                        &session,
                        "intro <proposed_plan>\n# Plan\nShip it\n</proposed_plan>",
                    )?;
                } else {
                    send_chunk(&mut stdout, &session, "OpenCode chat reply\n")?;
                }
                send_result(&mut stdout, &id, END_TURN)?;
                if opencode_late_usage_enabled() {
                    sleep_opencode_usage_delay();
                    send_usage(&mut stdout, &session, &mut cost, &model, &effort, &mode)?;
                }
            }
            Some("_session/steering") => {
                if let Some((pending_id, WaitingFor::Steering)) = &pending {
                    send_result(&mut stdout, &id, r#"{"outcome":"injected"}"#)?;
                    send_chunk(&mut stdout, &session, "steered ok\n")?;
                    send_chunk(&mut stdout, &session, "OpenCode chat reply\n")?;
                    send_result(&mut stdout, pending_id, END_TURN)?;
                    if opencode_late_usage_enabled() {
                        sleep_opencode_usage_delay();
                        send_usage(&mut stdout, &session, &mut cost, &model, &effort, &mode)?;
                    }
                    pending = None;
                } else {
                    writeln!(
                        stdout,
                        "{{\"jsonrpc\":\"2.0\",\"id\":{id},\"error\":{{\"code\":-32602,\"message\":\"no active turn to steer\"}}}}"
                    )?;
                    stdout.flush()?;
                }
            }
            Some("session/cancel") => {
                if let Some((pending_id, _)) = pending.take() {
                    send_result(&mut stdout, &pending_id, r#"{"stopReason":"cancelled"}"#)?;
                }
            }
            None if id == "\"opencode-form\"" => {
                let Some((pending_id, WaitingFor::Form)) = &pending else {
                    continue;
                };
                let answer =
                    json_string_field(&line, "file").unwrap_or_else(|| "README.md".to_owned());
                send_chunk(
                    &mut stdout,
                    &session,
                    &format!("<proposed_plan>\n# Plan for {answer}\n</proposed_plan>"),
                )?;
                send_result(&mut stdout, pending_id, END_TURN)?;
                if opencode_late_usage_enabled() {
                    sleep_opencode_usage_delay();
                    send_usage(&mut stdout, &session, &mut cost, &model, &effort, &mode)?;
                }
                pending = None;
            }
            _ => {}
        }
    }
    Ok(())
}

fn muse_state_dir(script: &Path) -> PathBuf {
    if script.is_dir() {
        script.to_path_buf()
    } else {
        PathBuf::from(".forgra-fake-muse")
    }
}

fn muse_next_turn(state: &Path) -> String {
    let _ = std::fs::create_dir_all(state);
    let counter = state.join("turn-counter");
    let next = std::fs::read_to_string(&counter)
        .ok()
        .and_then(|v| v.trim().parse::<u32>().ok())
        .unwrap_or(0)
        + 1;
    let _ = std::fs::write(&counter, next.to_string());
    let turn = format!("t{next}");
    let _ = std::fs::write(state.join("last-turn"), &turn);
    turn
}

fn muse_last_turn(state: &Path) -> String {
    std::fs::read_to_string(state.join("last-turn"))
        .ok()
        .map(|v| v.trim().to_owned())
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "t".to_owned())
}

fn muse_history(state: &Path) -> String {
    std::fs::read_to_string(state.join("history"))
        .unwrap_or_default()
        .lines()
        .filter(|line| !line.trim().is_empty())
        .collect::<Vec<_>>()
        .join(",")
}

fn muse_record_agent(state: &Path, turn: &str, text: &str) {
    let _ = std::fs::create_dir_all(state);
    let line = format!(
        "{{\"itemId\":\"agent\",\"kind\":\"agentMessage\",\"turnId\":{},\"revision\":2,\"status\":\"completed\",\"text\":{},\"messagePhase\":\"finalAnswer\"}}\n",
        json_string(turn),
        json_string(text)
    );
    let path = state.join("history");
    let mut history = std::fs::read_to_string(&path).unwrap_or_default();
    history.push_str(&line);
    let _ = std::fs::write(path, history);
}

fn muse_head_cursor(state: &Path) -> String {
    std::fs::read_to_string(state.join("head-cursor"))
        .map(|v| v.trim().to_owned())
        .ok()
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "done".to_owned())
}

fn muse_reasoning_effort(state: &Path) -> Option<String> {
    std::fs::read_to_string(state.join("reasoning-effort"))
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

fn muse_append_event(state: &Path, line: &str) {
    let _ = std::fs::create_dir_all(state);
    let _ = OpenOptions::new()
        .create(true)
        .append(true)
        .open(state.join("events.jsonl"))
        .map(|mut file| writeln!(file, "{line}"));
}

/// Emit one automatic background turn. Script files in the fixture
/// directory control the beats: `auto-pause` holds the turn open,
/// `auto-request` makes it ask a provider question first, and
/// `auto-text` overrides the final answer text.
fn muse_auto_turn(script: PathBuf, state: PathBuf) {
    let turn = "auto1";
    let _ = std::fs::create_dir_all(&state);
    let _ = std::fs::write(state.join("auto-running"), turn);
    let started = format!(
        r#"{{"jsonrpc":"2.0","method":"turn/started","params":{{"sessionId":"chat","turnId":"{turn}","viewCursor":"done-a1"}}}}"#
    );
    muse_append_event(&state, &started);
    println!("{started}");
    if script.join("auto-request").exists() {
        let _ = std::fs::write(state.join("auto-request-pending"), turn);
        let request = format!(
            r#"{{"jsonrpc":"2.0","id":9001,"method":"userInput/request","params":{{"sessionId":"chat","turnId":"{turn}","userInputId":"auto-form","viewCursor":"done-a2","questions":[{{"id":"q","question":"Background question?","options":[{{"label":"yes"}},{{"label":"no"}}],"selection":{{"mode":"single"}}}}]}}}}"#
        );
        muse_append_event(&state, &request);
        println!("{request}");
    }
    for _ in 0..3000 {
        if !state.join("auto-running").exists() {
            return;
        }
        let interrupted = std::fs::read_to_string(state.join("interrupted"))
            .unwrap_or_default()
            .lines()
            .any(|line| line.trim() == turn);
        if interrupted {
            return;
        }
        let paused = script.join("auto-pause").exists();
        let awaiting =
            script.join("auto-request").exists() && !state.join("auto-answered").exists();
        if !paused && !awaiting {
            break;
        }
        thread::sleep(Duration::from_millis(20));
    }
    if !state.join("auto-running").exists() {
        return;
    }
    let text = std::fs::read_to_string(script.join("auto-text"))
        .map(|v| v.trim().to_owned())
        .ok()
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "Background update text".to_owned());
    muse_record_agent(&state, turn, &text);
    let completed = format!(
        r#"{{"jsonrpc":"2.0","method":"item/completed","params":{{"sessionId":"chat","item":{{"turnId":"{turn}","kind":"agentMessage","messagePhase":"finalAnswer","itemId":"agent","revision":2,"text":{},"status":"completed"}},"viewCursor":"done-a3"}}}}"#,
        json_string(&text)
    );
    let terminal = format!(
        r#"{{"jsonrpc":"2.0","method":"turn/completed","params":{{"sessionId":"chat","turnId":"{turn}","terminal":"completed","viewCursor":"done-a4"}}}}"#
    );
    muse_append_event(&state, &completed);
    muse_append_event(&state, &terminal);
    println!("{completed}");
    println!("{terminal}");
    let _ = std::fs::write(state.join("head-cursor"), "done-a4");
    let _ = std::fs::remove_file(state.join("auto-running"));
}

// This path also runs from the standalone rustc fixture, without serde.
fn muse_chat() {
    let args = env::args().skip(1).collect::<Vec<_>>();
    assert_eq!(args.iter().filter(|a| *a == "--disable-sandbox").count(), 1);
    let review = Path::new("review-test").exists();
    let script = Path::new(".git/muse-fixture");
    let state = muse_state_dir(script);
    if script.is_dir() {
        writeln!(
            OpenOptions::new()
                .create(true)
                .append(true)
                .open(script.join("launches"))
                .unwrap(),
            "{}",
            args.join(" ")
        )
        .unwrap();
        if script.join("reject-flag").exists() {
            eprintln!("unrecognized option --disable-sandbox");
            std::process::exit(2);
        }
        writeln!(
            OpenOptions::new()
                .create(true)
                .append(true)
                .open(script.join("launch-pids"))
                .unwrap(),
            "{}",
            std::process::id()
        )
        .unwrap();
        // A fresh host process resumes the session without the dead
        // predecessor's automatic turn still running; a pending
        // provider request does persist with the session.
        let _ = std::fs::remove_file(script.join("auto-running"));
    }
    let interview = r#"{"sessionId":"chat","turnId":"t","userInputId":"form","viewCursor":"prompt","questions":[{"id":"a","question":"First?","options":[{"label":"alpha"}],"selection":{"mode":"single"}},{"id":"b","question":"Second?","options":[{"label":"left"},{"label":"right"}],"selection":{"mode":"multiple"}}]}"#;
    let proposal = Path::new("proposal-test").exists();
    if !review && !script.is_dir() && !proposal {
        assert_eq!(
            args,
            [
                "serve",
                "--disable-sandbox",
                "--disable-write",
                "--disable-shell"
            ]
        );
    }
    let mut selected_model = "muse-ember-1.1".to_owned();
    let mut seen_initialize = false;
    let mut seen_initialized = false;
    for line in std::io::stdin().lock().lines() {
        let line = line.unwrap();
        let id = json_id(&line);
        let command = json_string_field(&line, "commandId").unwrap_or_default();
        if !line.contains("\"method\"") {
            continue;
        }
        let method = json_string_field(&line, "method").unwrap();
        match method.as_str() {
            "initialize" => seen_initialize = true,
            "initialized" => seen_initialized = true,
            _ if (method.starts_with("session/") || method.starts_with("turn/"))
                && !(seen_initialize && seen_initialized) =>
            {
                panic!("muse_chat received {method} before initialize/initialized")
            }
            _ => {}
        }
        if script.is_dir() {
            let mut log = OpenOptions::new()
                .create(true)
                .append(true)
                .open(script.join("requests"))
                .unwrap();
            writeln!(log, "{line}").unwrap();
            if let Ok(frames) = std::fs::read_to_string(script.join(method.replace('/', "-"))) {
                let mut frames = frames.replace("\"$id\"", &id).replace("$command", &command);
                if frames.contains("\"$turn\"") {
                    let turn = if method == "turn/start" {
                        muse_next_turn(&state)
                    } else {
                        muse_last_turn(&state)
                    };
                    frames = frames.replace("\"$turn\"", &json_string(&turn));
                }
                let start_turn = (method == "turn/start")
                    .then(|| json_string_field(&frames, "turnId"))
                    .flatten();
                if let Some(turn) = start_turn {
                    let _ = std::fs::create_dir_all(&state);
                    let _ = std::fs::write(state.join("last-turn"), turn);
                }
                println!("{frames}");
                continue;
            }
        }
        if proposal {
            writeln!(
                OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open("requests.jsonl")
                    .unwrap(),
                "{line}"
            )
            .unwrap();
        }
        let result=match method.as_str(){
        "initialize"=>r#"{"serverInfo":{"name":"muse"},"schema":{"version":1,"compatibilityEpoch":2,"fingerprint":"sha256:2d615f67fd3e1a6f809d70d6943e761a0cb8c39b54315ee7be869c13c6dc9529"},"sandboxAvailability":"available","experimentalApi":false,"grantedCapabilities":[],"sessionDurability":"durable"}"#.into(),
        "initialized"=>continue,
        "session/read"=>{
            let turn = muse_last_turn(&state);
            let history = muse_history(&state);
            let head = muse_head_cursor(&state);
            let auto = std::fs::read_to_string(state.join("auto-running")).unwrap_or_default();
            let auto_turn = auto.trim();
            let (status, active) = if auto_turn.is_empty() {
                ("notLoaded", "null".to_owned())
            } else {
                ("running", json_string(auto_turn))
            };
            let pending = if state.join("auto-request-pending").exists() {
                let pending_turn = std::fs::read_to_string(state.join("auto-request-pending")).unwrap_or_default();
                let pending_turn = if pending_turn.trim().is_empty() { auto_turn } else { pending_turn.trim() };
                if script.join("omit-pending-turn-id").exists() {
                    r#"[{"kind":"userInput","userInputId":"auto-form","sessionId":"chat"}]"#.to_owned()
                } else {
                    format!(r#"[{{"kind":"userInput","userInputId":"auto-form","sessionId":"chat","turnId":{}}}]"#,json_string(pending_turn))
                }
            } else {
                "[]".to_owned()
            };
            let history_json = if line.contains("\"excludeItems\":false") {
                format!(r#"{{"mode":"inline","items":[{history}],"snapshot":null}}"#)
            } else {
                r#"{"mode":"none","items":null,"snapshot":null,"noneReason":"excluded"}"#.to_owned()
            };
            format!(r#"{{"session":{{"sessionId":"chat","workspaceRoot":{},"status":"{}","modelId":"{}","activeTurnId":{},"createdByClient":{{"name":"forgra"}}}},"lastTurn":{{"turnId":{},"terminal":"completed"}},"history":{},"viewCursor":{},"pendingRequests":{}}}"#,json_string(env::current_dir().unwrap().to_str().unwrap()),status,selected_model,active,json_string(&turn),history_json,json_string(&head),pending)
        }
        "session/resume"=>{
            let turn = muse_last_turn(&state);
            let history = muse_history(&state);
            let head = muse_head_cursor(&state);
            let effort = muse_reasoning_effort(&state);
            let history_json = if line.contains("\"history\":\"snapshot\"") {
                let effort_field = effort
                    .map(|effort| {
                        format!(
                            r#","reasoningEffort":{{"reasoningEffort":{},"source":"user"}}"#,
                            json_string(&effort)
                        )
                    })
                    .unwrap_or_default();
                format!(
                    r#"{{"mode":"snapshot","items":null,"snapshot":{{"schemaVersion":1,"viewCursor":{},"state":{{"items":[{history}]{effort_field}}}}}}}"#,
                    json_string(&head)
                )
            } else {
                format!(r#"{{"mode":"inline","items":[{history}],"snapshot":null}}"#)
            };
            format!(r#"{{"session":{{"sessionId":"chat","workspaceRoot":{},"createdByClient":{{"name":"forgra"}},"providerId":"meta","modelId":"{}","activeTurnId":null,"status":"idle","approvalMode":{{"mode":"onRequest"}}}},"pendingRequests":[],"viewCursor":{},"lastTurn":{{"turnId":{},"terminal":"completed"}},"history":{}}}"#,json_string(env::current_dir().unwrap().to_str().unwrap()),selected_model,json_string(&head),json_string(&turn),history_json)
        }
        "session/fork"=>format!(r#"{{"session":{{"sessionId":"child","workspaceRoot":{},"status":"idle","modelId":"{}","forkedFrom":{{"sessionId":"chat","commandId":"{command}","isRewind":false}}}},"pendingRequests":[],"viewCursor":"child-head"}}"#,json_string(env::current_dir().unwrap().to_str().unwrap()),selected_model),
        "session/start"=>{
            let _ = std::fs::remove_file(state.join("reasoning-effort"));
            format!(r#"{{"viewCursor":"head","session":{{"sessionId":"chat","status":"idle","activeTurnId":null,"providerId":"meta","modelId":"{}","workspaceRoot":"{}","approvalMode":{{"mode":"onRequest"}}}}}}"#,selected_model,json_string_field(&line,"workspaceRoot").unwrap())
        }
        "session/setApprovalMode"=>format!(r#"{{"commandId":"{command}","status":"accepted","applyOutcome":"completed","effectiveMode":{{"mode":"{}","source":"approvalReconfigure","lastCommandId":"{command}"}}}}"#,json_string_field(&line,"mode").unwrap()),
        "model/list"=>r#"{"providerId":"meta","source":"providerCatalog","profileId":null,"models":[{"modelId":"muse-ember-1.1","displayLabel":"muse-ember-1.1","providerId":"meta","profileId":null,"variants":["low","medium","high","xhigh","max"]},{"modelId":"muse-wonder-1.0","displayLabel":"muse-wonder-1.0","providerId":"meta","profileId":null,"variants":["low","medium","high","xhigh","max"]},{"modelId":"muse-spark-1.3","displayLabel":"muse-spark-1.3","providerId":"meta","profileId":null,"variants":["low","medium","high","xhigh","max"]}]}"#.into(),
        "session/setModel"=>{selected_model=json_string_field(&line,"modelId").unwrap_or(selected_model);format!(r#"{{"commandId":"{command}","status":"accepted"}}"#)},
        "session/setReasoningEffort"=>{
            let requested=json_string_field(&line,"reasoningEffort");
            let previous=muse_reasoning_effort(&state);
            println!(r#"{{"jsonrpc":"2.0","id":{id},"result":{{"commandId":"{command}","status":"accepted"}}}}"#);
            if requested!=previous {
                let _ = std::fs::create_dir_all(&state);
                match &requested {
                    Some(effort) => { let _ = std::fs::write(state.join("reasoning-effort"), effort); }
                    None => { let _ = std::fs::remove_file(state.join("reasoning-effort")); }
                }
                let effort_json=requested.as_deref().map(json_string).unwrap_or_else(|| "null".to_owned());
                println!(r#"{{"jsonrpc":"2.0","method":"session/reasoningEffortChanged","params":{{"sessionId":"chat","reasoningEffort":{effort_json},"viewCursor":"effort"}}}}"#);
            }
            continue;
        }
        "approval/listPending"|"userInput/listPending"=>{
            if state.join("auto-request-pending").exists() {
                let auto_turn = std::fs::read_to_string(state.join("auto-running")).unwrap_or_else(|_| "auto1".to_owned());
                format!(r#"{{"approvals":[],"userInputs":[{{"sessionId":"chat","turnId":{},"userInputId":"auto-form","viewCursor":"done-a2","questions":[{{"id":"q","question":"Background question?","options":[{{"label":"yes"}},{{"label":"no"}}],"selection":{{"mode":"single"}}}}]}}]}}"#,json_string(auto_turn.trim()))
            } else {
                format!(r#"{{"approvals":[],"userInputs":[{interview}]}}"#)
            }
        }
        "approval/decide"=>format!(r#"{{"commandId":"{command}","status":"accepted","approvalId":{}}}"#,json_string(&json_string_field(&line,"approvalId").unwrap_or_default())),
        "view/page"=>{
            let cursor = json_string_field(&line,"cursor").unwrap_or_default();
            let stored = std::fs::read_to_string(state.join("events.jsonl")).unwrap_or_default();
            let mut selected: Vec<String> = Vec::new();
            let mut next = cursor.clone();
            for event in stored.lines().filter(|l| !l.trim().is_empty()) {
                let Some(event_cursor) = json_string_field(event,"viewCursor") else { continue };
                if event_cursor.as_str() > cursor.as_str() || cursor.is_empty() {
                    next = event_cursor.clone();
                    selected.push(event.to_owned());
                }
            }
            format!(r#"{{"events":[{}],"nextCursor":{}}}"#,selected.join(","),json_string(&next))
        }
        "turn/steer"=>{
            let expected = json_string_field(&line,"expectedTurnId").unwrap_or_default();
            if script.join("steer-reject").exists() {
                format!(r#"{{"commandId":"{command}","status":"rejected","turnId":{}}}"#,json_string(&expected))
            } else if script.join("steer-mismatch").exists() {
                format!(r#"{{"commandId":"{command}","status":"accepted","turnId":"other","startedNewTurn":false}}"#)
            } else {
                let text = json_string_field(&line,"text").unwrap_or_default();
                let item_id = format!("steered-{command}");
                let _ = std::fs::create_dir_all(&state);
                let history_line = format!("{{\"itemId\":{},\"kind\":\"userMessage\",\"turnId\":{},\"revision\":1,\"status\":\"completed\",\"text\":{},\"commandId\":{}}}\n",json_string(&item_id),json_string(&expected),json_string(&text),json_string(&command));
                let mut history = std::fs::read_to_string(state.join("history")).unwrap_or_default();
                history.push_str(&history_line);
                let _ = std::fs::write(state.join("history"), history);
                let event = format!(r#"{{"jsonrpc":"2.0","method":"item/completed","params":{{"sessionId":"chat","item":{{"turnId":{},"itemId":{},"kind":"userMessage","status":"completed","revision":1,"text":{},"commandId":{}}},"viewCursor":"done-a2s"}}}}"#,json_string(&expected),json_string(&item_id),json_string(&text),json_string(&command));
                muse_append_event(&state, &event);
                println!("{event}");
                format!(r#"{{"commandId":"{command}","status":"accepted","turnId":{},"startedNewTurn":false}}"#,json_string(&expected))
            }
        }
        "turn/interrupt"=>{
            let turn_id = json_string_field(&line,"turnId").unwrap_or_default();
            let _ = std::fs::create_dir_all(&state);
            writeln!(OpenOptions::new().create(true).append(true).open(state.join("interrupted")).unwrap(),"{turn_id}").unwrap();
            println!(r#"{{"jsonrpc":"2.0","id":{id},"result":{{"commandId":"{command}","status":"accepted","turnId":{}}}}}"#,json_string(&turn_id));
            let auto = std::fs::read_to_string(state.join("auto-running")).unwrap_or_default();
            let pending_turn = std::fs::read_to_string(state.join("auto-request-pending"))
                .unwrap_or_default();
            if pending_turn.trim() == turn_id {
                let _ = std::fs::remove_file(state.join("auto-request-pending"));
            }
            if auto.trim() == turn_id {
                let _ = std::fs::remove_file(state.join("auto-running"));
                let _ = std::fs::remove_file(state.join("auto-request-pending"));
                let terminal = format!(r#"{{"jsonrpc":"2.0","method":"turn/completed","params":{{"sessionId":"chat","turnId":{},"terminal":"cancelled","viewCursor":"done-a9"}}}}"#,json_string(&turn_id));
                muse_append_event(&state, &terminal);
                let _ = std::fs::write(state.join("head-cursor"), "done-a9");
                println!("{terminal}");
            } else if !turn_id.is_empty() {
                println!(r#"{{"jsonrpc":"2.0","method":"turn/completed","params":{{"sessionId":"chat","turnId":{},"terminal":"cancelled"}}}}"#,json_string(&turn_id));
            }
            continue;
        }
        "userInput/answer"=>{
            if line.contains(r#""userInputId":"auto-form""#) {
                let _ = std::fs::create_dir_all(&state);
                writeln!(OpenOptions::new().create(true).append(true).open(state.join("auto-answers")).unwrap(),"{line}").unwrap();
                let _ = std::fs::write(state.join("auto-answered"), "yes");
                let _ = std::fs::remove_file(state.join("auto-request-pending"));
                println!(r#"{{"jsonrpc":"2.0","id":{id},"result":{{"commandId":"{command}","status":"accepted","userInputId":"auto-form"}}}}"#);
                continue;
            }
            assert!(line.contains(r#""selectedLabel":"alpha""#));
            assert!(line.contains(r#""selectedLabels":["right","left"]"#));
            assert!(line.contains(r#""note":"extra""#));
            println!(r#"{{"jsonrpc":"2.0","id":{id},"result":{{"commandId":"{command}","status":"accepted","userInputId":"form"}}}}"#);
            println!(r#"{{"jsonrpc":"2.0","method":"item/completed","params":{{"sessionId":"chat","item":{{"turnId":"t","kind":"agentMessage","messagePhase":"finalAnswer","itemId":"agent","revision":2,"text":"Interview complete","status":"completed"}}}}}}"#);
            println!(r#"{{"jsonrpc":"2.0","method":"turn/completed","params":{{"sessionId":"chat","turnId":"t","terminal":"completed"}}}}"#);
            continue;
        }
        "turn/start"=>{
            if line.contains("Interview test") {
                println!(r#"{{"jsonrpc":"2.0","id":{id},"result":{{"commandId":"{command}","turnId":"t","status":"accepted","startedNewTurn":true,"disposition":"started"}}}}"#);
                println!(r#"{{"jsonrpc":"2.0","id":99,"method":"userInput/request","params":{interview}}}"#);
                continue;
            }
            let turn_id = muse_next_turn(&state);
            let text=if review{
                writeln!(OpenOptions::new().create(true).append(true).open("requests.jsonl").unwrap(),"{line}").unwrap();
                if line.contains("Fix findings 1 and 2"){
                    assert_eq!(args,["serve","--disable-sandbox"]);assert!(line.contains("Second finding"));
                }else{assert_eq!(args,["serve","--disable-sandbox","--disable-write"]);}
                "First finding. Second finding".to_owned()
            }else if proposal{
                if line.contains("Implement the following plan"){
                    assert_eq!(args,["serve","--disable-sandbox"]);
                    "Implemented".to_owned()
                }else{
                    assert_eq!(args,["serve","--disable-sandbox","--disable-write","--disable-shell"]);
                    if line.contains("probe-plan-question"){"Ordinary reply".to_owned()}else{"<proposed_plan>Ship it</proposed_plan>".to_owned()}
                }
            }else if script.is_dir(){
                let extracted = json_string_field(&line,"text").unwrap_or_default();
                if extracted.is_empty() { "Fake reply".to_owned() } else { format!("Reply: {extracted}") }
            }else{
                assert!(line.contains("Original reply") && line.contains("probe-plan"));
                "<proposed_plan>Implement this proposal.</proposed_plan>".to_owned()
            };
            muse_record_agent(&state, &turn_id, &text);
            let turn_cursor = muse_head_cursor(&state);
            println!(r#"{{"jsonrpc":"2.0","id":{id},"result":{{"commandId":"{command}","turnId":{},"status":"accepted","startedNewTurn":true,"disposition":"started"}}}}"#,json_string(&turn_id));
            if Path::new("report-usage").exists(){
                for line in [
                    r#"{"jsonrpc":"2.0","method":"session/modelChanged","params":{"sessionId":"chat","modelId":"muse-ember-1.1","providerId":"meta","viewCursor":"1"}}"#.to_owned(),
                    r#"{"jsonrpc":"2.0","method":"session/reasoningEffortChanged","params":{"sessionId":"chat","reasoningEffort":"low","viewCursor":"2"}}"#.to_owned(),
                    format!(r#"{{"jsonrpc":"2.0","method":"item/started","params":{{"sessionId":"chat","item":{{"turnId":{},"kind":"toolCall","itemId":"inspect","tool":"read","revision":1,"status":"inProgress"}}}}}}"#,json_string(&turn_id)),
                    format!(r#"{{"jsonrpc":"2.0","method":"item/completed","params":{{"sessionId":"chat","item":{{"turnId":{},"kind":"toolCall","itemId":"inspect","tool":"read","revision":2,"status":"completed"}}}}}}"#,json_string(&turn_id)),
                    format!(r#"{{"jsonrpc":"2.0","method":"session/tokenUsage","params":{{"sessionId":"chat","turnId":{},"viewCursor":"3","modelId":"muse-ember-1.1","promptTokens":30,"usage":{{"outputTokens":10,"cachedTokens":15,"reasoningTokens":2}}}}}}"#,json_string(&turn_id)),
                    r#"{"jsonrpc":"2.0","method":"session/contextUsage","params":{"sessionId":"chat","viewCursor":"4","usedTokens":27,"windowTokens":100}}"#.to_owned(),
                ]{println!("{line}");}
            }
            println!(r#"{{"jsonrpc":"2.0","method":"item/completed","params":{{"sessionId":"chat","item":{{"turnId":{},"kind":"agentMessage","messagePhase":"finalAnswer","itemId":"agent","revision":2,"text":{},"status":"completed"}},"viewCursor":{}}}}}"#,json_string(&turn_id),json_string(&text),json_string(&turn_cursor));
            println!(r#"{{"jsonrpc":"2.0","method":"turn/completed","params":{{"sessionId":"chat","turnId":{},"terminal":"completed","viewCursor":{}}}}}"#,json_string(&turn_id),json_string(&turn_cursor));
            let _ = std::fs::write(state.join("head-cursor"), &turn_cursor);
            if script.is_dir() && script.join("auto-after-turn").exists() && !state.join("auto-emitted").exists() {
                let _ = std::fs::write(state.join("auto-emitted"), "yes");
                let auto_script = script.to_path_buf();
                let auto_state = state.clone();
                thread::spawn(move || muse_auto_turn(auto_script, auto_state));
            }
            continue;
        }
        _=>panic!("unexpected Muse request {method}"),
        };
        println!(r#"{{"jsonrpc":"2.0","id":{id},"result":{result}}}"#);
    }
    if let Ok(stderr) = std::fs::read_to_string(script.join("shutdown-stderr")) {
        eprintln!("{stderr}");
    }
}

// Subprocess modes for parent tests covering process-tree termination,
// inherited handles, and file-lock release. Selected by
// FORGRA_FIXTURE_CHILD_MODE so no ignored test is needed to spawn them.
fn run_fixture_child(mode: &str) {
    match mode {
        "bounded-parent" => bounded_parent(),
        "bounded-descendant" => bounded_descendant(),
        "bounded-lock-parent" => lock_parent(
            "FORGRA_BOUNDED_LOCK_PATH",
            "FORGRA_BOUNDED_LOCK_READY",
            "bounded-lock-descendant",
        ),
        "bounded-lock-descendant" => {
            lock_descendant("FORGRA_BOUNDED_LOCK_PATH", "FORGRA_BOUNDED_LOCK_READY")
        }
        "codex-lock-parent" => lock_parent(
            "FORGRA_CODEX_LOCK_PATH",
            "FORGRA_CODEX_READY_PATH",
            "codex-lock-descendant",
        ),
        "codex-lock-descendant" => {
            lock_descendant("FORGRA_CODEX_LOCK_PATH", "FORGRA_CODEX_READY_PATH")
        }
        "version-probe" => version_probe(),
        other => panic!("unknown fixture child mode: {other}"),
    }
}

fn bounded_parent() {
    let ready_path = env::var_os("FORGRA_BOUNDED_PROCESS_READY").expect("ready path");
    let marker_path = env::var_os("FORGRA_BOUNDED_PROCESS_MARKER").expect("marker path");
    let mut command = std::process::Command::new(env::current_exe().unwrap());
    command.env("FORGRA_FIXTURE_CHILD_MODE", "bounded-descendant");
    command.env("FORGRA_BOUNDED_PROCESS_MARKER", &marker_path);
    if let Some(delay) = env::var_os("FORGRA_BOUNDED_PROCESS_DELAY_MS") {
        command.env("FORGRA_BOUNDED_PROCESS_DELAY_MS", delay);
    }
    let mut child = command.spawn().expect("spawn descendant");
    std::fs::write(ready_path, b"ready").expect("write ready marker");
    if env::var_os("FORGRA_BOUNDED_PROCESS_PARENT_EXIT").is_some() {
        std::mem::forget(child);
        std::process::exit(0);
    }
    thread::sleep(Duration::from_secs(30));
    let _ = child.kill();
    let _ = child.wait();
}

fn bounded_descendant() {
    let Some(marker_path) = env::var_os("FORGRA_BOUNDED_PROCESS_MARKER") else {
        return;
    };
    let delay = env::var("FORGRA_BOUNDED_PROCESS_DELAY_MS")
        .ok()
        .and_then(|delay| delay.parse::<u64>().ok())
        .map(Duration::from_millis)
        .unwrap_or_else(|| Duration::from_secs(4));
    thread::sleep(delay);
    std::fs::write(marker_path, b"alive").expect("write descendant marker");
    thread::sleep(Duration::from_secs(30));
}

fn lock_parent(lock_env: &str, ready_env: &str, descendant_mode: &str) {
    let lock_path = env::var_os(lock_env).expect("lock path");
    let ready_path = env::var_os(ready_env).expect("ready path");
    let mut command = std::process::Command::new(env::current_exe().unwrap());
    command.env("FORGRA_FIXTURE_CHILD_MODE", descendant_mode);
    command.env(lock_env, &lock_path);
    command.env(ready_env, &ready_path);
    command
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    let mut child = command.spawn().unwrap();
    thread::sleep(Duration::from_secs(30));
    let _ = child.kill();
    let _ = child.wait();
}

#[cfg(windows)]
fn lock_descendant(lock_env: &str, ready_env: &str) {
    use std::os::windows::fs::OpenOptionsExt;

    let lock_path = env::var_os(lock_env).expect("lock path");
    let ready_path = env::var_os(ready_env).expect("ready path");
    let _lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .share_mode(0)
        .open(lock_path)
        .unwrap();
    std::fs::write(ready_path, b"ready").unwrap();
    thread::sleep(Duration::from_secs(30));
}

#[cfg(not(windows))]
fn lock_descendant(lock_env: &str, ready_env: &str) {
    use std::io::Write;

    let Some(lock_path) = env::var_os(lock_env) else {
        return;
    };
    let ready_path = env::var_os(ready_env).expect("ready path");
    let mut lock = std::fs::File::create_new(lock_path).unwrap();
    lock.lock().unwrap();
    lock.write_all(b"ready").unwrap();
    std::fs::write(ready_path, b"ready").unwrap();
    std::mem::forget(lock);
    thread::sleep(Duration::from_secs(30));
}

fn version_probe() {
    use std::io::Write;

    let Some(path) = env::var_os("FORGRA_TEST_VERSION_PROBE_LOCK") else {
        return;
    };
    let mut lock = std::fs::File::create_new(path).unwrap();
    lock.lock().unwrap();
    lock.write_all(b"ready").unwrap();
    thread::sleep(Duration::from_secs(30));
}

fn json_skip_ws(bytes: &[u8], mut index: usize) -> usize {
    while index < bytes.len() && bytes[index].is_ascii_whitespace() {
        index += 1;
    }
    index
}

fn json_decode_string(text: &str, start: usize) -> Option<(String, usize)> {
    if text.as_bytes().get(start) != Some(&b'"') {
        return None;
    }
    let body = &text[start + 1..];
    let mut out = String::new();
    let mut chars = body.char_indices().peekable();
    while let Some((offset, ch)) = chars.next() {
        match ch {
            '"' => return Some((out, start + 1 + offset + 1)),
            '\\' => match chars.next()?.1 {
                '"' => out.push('"'),
                '\\' => out.push('\\'),
                '/' => out.push('/'),
                'n' => out.push('\n'),
                'r' => out.push('\r'),
                't' => out.push('\t'),
                'b' => out.push('\u{0008}'),
                'f' => out.push('\u{000c}'),
                'u' => {
                    let hex: String = chars.by_ref().take(4).map(|(_, c)| c).collect();
                    let code = u32::from_str_radix(&hex, 16).ok()?;
                    if (0xd800..0xdc00).contains(&code) {
                        let mut lookahead = chars.clone();
                        if lookahead.next().map(|(_, c)| c) == Some('\\')
                            && lookahead.next().map(|(_, c)| c) == Some('u')
                        {
                            let low_hex: String =
                                lookahead.by_ref().take(4).map(|(_, c)| c).collect();
                            if let Ok(low) = u32::from_str_radix(&low_hex, 16)
                                && (0xdc00..0xe000).contains(&low)
                            {
                                chars = lookahead;
                                let combined = 0x10000 + ((code - 0xd800) << 10) + (low - 0xdc00);
                                out.push(char::from_u32(combined).unwrap_or('\u{fffd}'));
                                continue;
                            }
                        }
                        out.push('\u{fffd}');
                    } else {
                        out.push(char::from_u32(code).unwrap_or('\u{fffd}'));
                    }
                }
                other => out.push(other),
            },
            other => out.push(other),
        }
    }
    None
}

fn json_skip_value(text: &str, start: usize) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut index = json_skip_ws(bytes, start);
    let first = *bytes.get(index)?;
    match first {
        b'"' => {
            index += 1;
            while index < bytes.len() {
                match bytes[index] {
                    b'\\' => index = index.checked_add(2)?,
                    b'"' => return Some(index + 1),
                    _ => index += 1,
                }
            }
            None
        }
        b'{' | b'[' => {
            let mut depth = 0_usize;
            while index < bytes.len() {
                match bytes[index] {
                    b'"' => index = json_skip_value(text, index)?,
                    b'{' | b'[' => {
                        depth += 1;
                        index += 1;
                    }
                    b'}' | b']' => {
                        depth = depth.checked_sub(1)?;
                        index += 1;
                        if depth == 0 {
                            return Some(index);
                        }
                    }
                    _ => index += 1,
                }
            }
            None
        }
        _ => {
            while index < bytes.len()
                && !matches!(bytes[index], b',' | b'}' | b']')
                && !bytes[index].is_ascii_whitespace()
            {
                index += 1;
            }
            Some(index)
        }
    }
}

fn json_object_field_raw<'a>(object: &'a str, target_key: &str) -> Option<&'a str> {
    let bytes = object.as_bytes();
    let mut index = json_skip_ws(bytes, 0);
    if bytes.get(index) != Some(&b'{') {
        return None;
    }
    index += 1;
    loop {
        index = json_skip_ws(bytes, index);
        if bytes.get(index) == Some(&b'}') {
            return None;
        }
        let (key, next) = json_decode_string(object, index)?;
        index = json_skip_ws(bytes, next);
        if bytes.get(index) != Some(&b':') {
            return None;
        }
        let value_start = json_skip_ws(bytes, index + 1);
        let value_end = json_skip_value(object, value_start)?;
        if key == target_key {
            return Some(&object[value_start..value_end]);
        }
        index = json_skip_ws(bytes, value_end);
        match bytes.get(index) {
            Some(&b',') => index += 1,
            _ => return None,
        }
    }
}

fn json_array_elements(array: &str) -> Vec<&str> {
    let bytes = array.as_bytes();
    let mut index = json_skip_ws(bytes, 0);
    if bytes.get(index) != Some(&b'[') {
        return Vec::new();
    }
    index += 1;
    let mut elements = Vec::new();
    loop {
        index = json_skip_ws(bytes, index);
        if bytes.get(index).is_none_or(|&byte| byte == b']') {
            break;
        }
        let Some(end) = json_skip_value(array, index) else {
            break;
        };
        elements.push(&array[index..end]);
        index = json_skip_ws(bytes, end);
        if bytes.get(index) == Some(&b',') {
            index += 1;
        } else {
            break;
        }
    }
    elements
}

fn fake_gh_string_field(object: &str, field: &str) -> Option<String> {
    let raw = json_object_field_raw(object, field)?;
    json_decode_string(raw, 0).map(|(value, _)| value)
}

fn fake_gh_int_field(object: &str, field: &str) -> Option<i64> {
    json_object_field_raw(object, field)?.parse().ok()
}

fn fake_gh_bool_field(object: &str, field: &str) -> bool {
    json_object_field_raw(object, field) == Some("true")
}

struct FakeGhResponse {
    status: i32,
    stdout: String,
    stderr: String,
    delay_ms: u64,
}

fn fake_gh_responses(script: &str) -> Vec<FakeGhResponse> {
    let Some(raw_responses) = json_object_field_raw(script, "responses") else {
        return Vec::new();
    };
    json_array_elements(raw_responses)
        .into_iter()
        .map(|segment| FakeGhResponse {
            status: fake_gh_int_field(segment, "status").unwrap_or(0) as i32,
            stdout: fake_gh_string_field(segment, "stdout").unwrap_or_default(),
            stderr: fake_gh_string_field(segment, "stderr").unwrap_or_default(),
            delay_ms: fake_gh_int_field(segment, "delay_ms").unwrap_or(0).max(0) as u64,
        })
        .collect()
}

fn fake_gh_generated_issues(script: &str, args: &[String]) -> Option<String> {
    let config = json_object_field_raw(script, "generated_issues")?;
    let pages = fake_gh_int_field(config, "pages").unwrap_or(1).max(1) as u64;
    let per_page = fake_gh_int_field(config, "per_page").unwrap_or(100).max(1) as u64;
    let next_on_last = fake_gh_bool_field(config, "next_link_on_last_page");
    let include_pr = fake_gh_bool_field(config, "include_pull_request");
    let joined = args.join(" ");
    let page = joined
        .rsplit("page=")
        .next()
        .and_then(|rest| {
            rest.chars()
                .take_while(|ch| ch.is_ascii_digit())
                .collect::<String>()
                .parse::<u64>()
                .ok()
        })
        .unwrap_or(1)
        .max(1);
    let first_id = (page - 1) * per_page + 1;
    let mut body = String::from("[");
    for offset in 0..per_page {
        let id = first_id + offset;
        if offset > 0 {
            body.push(',');
        }
        let pull_request = if include_pr && offset == 0 {
            ",\"pull_request\":{}"
        } else {
            ",\"pull_request\":null"
        };
        body.push_str(&format!(
            "{{\"id\":{id},\"number\":{id},\"title\":\"Issue {id}\",\"body\":null,\"html_url\":{},\"labels\":[]{pull_request}}}",
            json_string(&format!("https://github.com/owner/repo/issues/{id}"))
        ));
    }
    body.push(']');
    let has_next = page < pages || (page == pages && next_on_last);
    let mut out = String::from("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n");
    if has_next {
        out.push_str(&format!(
            "Link: <https://api.github.com/repos/owner/repo/issues?page={}>; rel=\"next\"\r\n",
            page + 1
        ));
    }
    out.push_str("\r\n");
    out.push_str(&body);
    Some(out)
}

fn run_fake_gh() {
    let exe_dir = env::current_exe()
        .expect("current exe")
        .parent()
        .expect("exe parent")
        .to_path_buf();
    let script_path = exe_dir.join("fake-gh-script.json");
    let requests_path = exe_dir.join("fake-gh-requests.jsonl");
    let mut stdin_bytes = Vec::new();
    let _ = std::io::stdin().read_to_end(&mut stdin_bytes);
    let stdin_text = String::from_utf8_lossy(&stdin_bytes).into_owned();
    let args = env::args().skip(1).collect::<Vec<_>>();
    let index = fs_line_count(&requests_path);
    let args_json = args
        .iter()
        .map(|arg| json_string(arg))
        .collect::<Vec<_>>()
        .join(",");
    let prompt_disabled = env::var("GH_PROMPT_DISABLED").is_ok_and(|value| value == "1");
    let cwd = env::current_dir()
        .map(|dir| dir.display().to_string())
        .unwrap_or_default();
    let body_file = args
        .iter()
        .position(|arg| arg == "--body-file")
        .and_then(|index| args.get(index + 1));
    let body_file_contents = body_file.map(|value| {
        let path = Path::new(value);
        let resolved = if path.is_absolute() {
            path.to_path_buf()
        } else {
            Path::new(&cwd).join(path)
        };
        std::fs::read_to_string(&resolved).unwrap_or_default()
    });
    let mut attach_records: Vec<String> = Vec::new();
    let mut attach_index = 0usize;
    while attach_index < args.len() {
        if args[attach_index] == "--attach" {
            if let Some(value) = args.get(attach_index + 1) {
                let file_part = value.split('#').next().unwrap_or(value);
                let resolved = {
                    let path = Path::new(file_part);
                    if path.is_absolute() {
                        path.to_path_buf()
                    } else {
                        Path::new(&cwd).join(path)
                    }
                };
                let filename = resolved
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_else(|| file_part.to_owned());
                let (exists, size, magic) = match std::fs::read(&resolved) {
                    Ok(bytes) => {
                        let magic = bytes
                            .iter()
                            .take(8)
                            .map(|byte| format!("{byte:02x}"))
                            .collect::<String>();
                        (true, format!("{}", bytes.len()), magic)
                    }
                    Err(_) => (false, "null".to_owned(), String::new()),
                };
                attach_records.push(format!(
                    "{{\"path\":{},\"filename\":{},\"exists\":{},\"size\":{},\"magic\":\"{}\"}}",
                    json_string(file_part),
                    json_string(&filename),
                    exists,
                    size,
                    magic
                ));
            }
            attach_index += 1;
        }
        attach_index += 1;
    }
    attach_records.sort();
    let attachments_json = attach_records.join(",");
    let body_file_json = body_file
        .map(|value| json_string(value))
        .unwrap_or_else(|| "null".to_owned());
    let body_contents_json = body_file_contents
        .as_ref()
        .map(|contents| json_string(contents))
        .unwrap_or_else(|| "null".to_owned());
    let line = format!(
        "{{\"args\":[{}],\"stdin\":{},\"gh_prompt_disabled\":{},\"cwd\":{},\"body_file\":{},\"body_file_contents\":{},\"attachments\":[{}]}}\n",
        args_json,
        json_string(&stdin_text),
        prompt_disabled,
        json_string(&cwd),
        body_file_json,
        body_contents_json,
        attachments_json
    );
    let mut requests = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&requests_path)
        .expect("open fake-gh requests");
    requests
        .write_all(line.as_bytes())
        .expect("write fake-gh request");
    drop(requests);

    let script = match std::fs::read_to_string(&script_path) {
        Ok(script) => script,
        Err(error) => {
            eprintln!("fake-gh: reading {} failed: {error}", script_path.display());
            std::process::exit(99);
        }
    };
    if let Some(stdout) = fake_gh_generated_issues(&script, &args) {
        print!("{stdout}");
        let _ = std::io::stdout().flush();
        return;
    }
    let responses = fake_gh_responses(&script);
    let Some(response) = responses.get(index) else {
        eprintln!(
            "fake-gh: no scripted response for invocation {index} ({} available)",
            responses.len()
        );
        std::process::exit(99);
    };
    if response.delay_ms > 0 {
        thread::sleep(Duration::from_millis(response.delay_ms));
    }
    if !response.stderr.is_empty() {
        eprint!("{}", response.stderr);
        let _ = std::io::stderr().flush();
    }
    if !response.stdout.is_empty() {
        print!("{}", response.stdout);
        let _ = std::io::stdout().flush();
    }
    if response.status != 0 {
        std::process::exit(response.status);
    }
}

fn fs_line_count(path: &Path) -> usize {
    match std::fs::read_to_string(path) {
        Ok(text) => text.lines().count(),
        Err(_) => 0,
    }
}

fn main() {
    let harness = harness_name();
    if let Some(marker) = env::var_os("FORGRA_FAKE_CMD_MARKER") {
        let _ = std::fs::write(marker, "fake cmd invoked");
        std::process::exit(117);
    }
    if env::var_os("FORGRA_FAKE_AGENT_MODE").is_none() && harness.eq_ignore_ascii_case("vswhere") {
        println!("fake vswhere");
        return;
    }
    if env::var_os("FORGRA_FAKE_AGENT_MODE").is_none()
        && env::var_os("FORGRA_FIXTURE_CHILD_MODE").is_none()
        && env::var_os("FORGRA_CODEX_PROCESS_POOL_RECORD").is_some()
    {
        delayed_codex::run();
        return;
    }
    if harness == "fake-gh" || harness == "gh" {
        run_fake_gh();
        return;
    }
    if harness == "muse-chat" {
        return muse_chat();
    }
    if let Ok(child_mode) = env::var("FORGRA_FIXTURE_CHILD_MODE") {
        run_fixture_child(&child_mode);
        return;
    }
    if let Some(env_record_path) = env::var_os("FORGRA_FAKE_AGENT_ENV_RECORD") {
        let cwd = env::current_dir()
            .map(|p| p.display().to_string())
            .unwrap_or_default();
        let temp = env::var("TEMP").unwrap_or_default();
        let tmp = env::var("TMP").unwrap_or_default();
        let tmpdir = env::var("TMPDIR").unwrap_or_default();
        let line = format!(
            "{{\"harness\":{},\"cwd\":{},\"TEMP\":{},\"TMP\":{},\"TMPDIR\":{}}}\n",
            json_string(&harness),
            json_string(&cwd),
            json_string(&temp),
            json_string(&tmp),
            json_string(&tmpdir),
        );
        if let Ok(mut file) = OpenOptions::new()
            .create(true)
            .append(true)
            .open(env_record_path)
        {
            let _ = file.write_all(line.as_bytes());
        }
    }
    let record_path =
        env::var_os("FORGRA_FAKE_AGENT_RECORD").expect("FORGRA_FAKE_AGENT_RECORD is required");
    let mode = env::var("FORGRA_FAKE_AGENT_MODE").unwrap_or_else(|_| "success-json".to_owned());
    let cwd = env::current_dir()
        .expect("current directory")
        .display()
        .to_string();
    let args = env::args().skip(1).collect::<Vec<_>>();
    #[cfg(windows)]
    if harness == "agy" && matches!(mode.as_str(), "agy-quota" | "console-probe") {
        // The real updater can create a new console even inside a hidden one.
        assert_eq!(
            env::var("AGY_CLI_DISABLE_AUTO_UPDATE").as_deref(),
            Ok("true")
        );
    }
    #[cfg(windows)]
    if mode == "console-probe" {
        windows_console::record_console(Path::new(&record_path), &harness);
        if harness == "agy" {
            return;
        }
        if harness == "node" {
            let script = Path::new(&args[0]);
            assert!(script.ends_with("node_modules/@openai/codex/bin/codex.js"));
            // Mirror the npm wrapper's spawn with inherited standard streams.
            let codex = Path::new(&record_path).with_file_name("codex.exe");
            let status = std::process::Command::new(codex)
                .args(&args[1..])
                .status()
                .unwrap();
            std::process::exit(status.code().unwrap_or(1));
        }
    }
    let args_json = args
        .iter()
        .map(|arg| json_string(arg))
        .collect::<Vec<_>>()
        .join(",");
    let is_codex_app_server =
        harness == "codex" && args.len() == 2 && args[0] == "app-server" && args[1] == "--stdio";
    let stdin = match mode.as_str() {
        "success-json"
        | "nonzero-stderr"
        | "windows-sandbox-failure"
        | "sleep-for-timeout"
        | "exit-mid-turn"
            if !is_codex_app_server =>
        {
            let mut input = String::new();
            std::io::stdin()
                .read_to_string(&mut input)
                .expect("read stdin");
            input
        }
        _ => String::new(),
    };
    let stdin_record = (!stdin.is_empty()).then_some(stdin.as_str());

    let mut record = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&record_path)
        .expect("open record file");
    record_invocation(&mut record, &harness, &cwd, &args_json, stdin_record);
    drop(record);

    if harness == "opencode" {
        let opencode_args = args.iter().map(String::as_str).collect::<Vec<_>>();
        if opencode_args == ["api-child"]
            || (opencode_args.first() == Some(&"api")
                && opencode_args.iter().any(|arg| {
                    *arg == "/api/experimental/usage/limits" || *arg == "experimental.usage.limits"
                }))
        {
            opencode_usage_limits_probe(&args, Path::new(&record_path));
            return;
        }
        match opencode_args.as_slice() {
            ["--version"] => {
                println!("opencode 2.6.3-fixture");
                return;
            }
            ["acp", "--help"] => {
                println!("opencode acp");
                return;
            }
            ["models", "--standalone"] => {
                if let Ok(models) = env::var("FORGRA_FAKE_OPENCODE_MODELS") {
                    print!("{models}");
                    return;
                }
                let marker = Path::new(&record_path).with_extension("models-started");
                if env::var_os("FORGRA_FAKE_OPENCODE_COLD_EMPTY").is_some() && !marker.exists() {
                    std::fs::write(&marker, []).unwrap();
                    return;
                }
                print!(
                    "opencode/deepseek-v4.1-flash-free\nopencode/fixture-model\nacme/other-model\n"
                );
                return;
            }
            ["debug", "agents", "--standalone"] => {
                if let Ok(agents) = env::var("FORGRA_FAKE_OPENCODE_AGENTS_JSON") {
                    print!("{agents}");
                } else {
                    let agents = r#"[{"id":"build","mode":"primary","hidden":false,"permissions":[{"action":"*","resource":"*","effect":"allow"}]},{"id":"plan","mode":"primary","hidden":false,"permissions":[{"action":"*","resource":"*","effect":"allow"}]},{"id":"forgra-readonly","mode":"primary","hidden":false,"permissions":[{"action":"*","resource":"*","effect":"deny"},{"action":"shell","resource":"*","effect":"ask"},{"action":"read","resource":"*","effect":"allow"},{"action":"grep","resource":"*","effect":"allow"},{"action":"glob","resource":"*","effect":"allow"},{"action":"webfetch","resource":"*","effect":"allow"},{"action":"websearch","resource":"*","effect":"allow"},{"action":"question","resource":"*","effect":"allow"},{"action":"skill","resource":"*","effect":"allow"}]}]"#;
                    print!("{agents}");
                }
                return;
            }
            _ => {}
        }
    }
    if harness == "opencode" && mode == "opencode-acp" && args == ["acp"] {
        run_opencode_acp_fixture(&Path::new(&record_path).with_extension("opencode-state"))
            .unwrap();
        return;
    }
    #[cfg(forgra_fixture_integration)]
    if matches!(mode.as_str(), "integration" | "identity") {
        integration::run(&mode, &harness, &args, Path::new(&record_path)).unwrap();
        return;
    }
    if harness == "agy" && mode == "agy-quota" {
        agy_quota_probe(&args, Path::new(&record_path));
        return;
    }
    if is_codex_app_server {
        run_fake_codex_app_server(&mode);
        return;
    }
    if harness == "agy" && args.first().is_some_and(|arg| arg == "acp") && mode == "acp-questions" {
        let path = Path::new(&record_path);
        if path.with_extension("script").exists() {
            scripted_acp_plan(path);
        } else {
            replay_acp_questions(path);
        }
        return;
    }

    match mode.as_str() {
        "success-json" => println!("{{\"harness\":{},\"ok\":true}}", json_string(&harness)),
        "nonzero-stderr" => {
            eprintln!("fake harness failure on {harness}");
            std::process::exit(23);
        }
        "windows-sandbox-failure" => {
            eprintln!("windows sandbox: runner error: CreateProcessAsUserW failed: 5");
            std::process::exit(23);
        }
        "sleep-for-timeout" => {
            thread::sleep(Duration::from_secs(30));
            println!("{{\"harness\":{},\"ok\":true}}", json_string(&harness));
        }
        other => {
            eprintln!("unknown fake-harness mode: {other}");
            std::process::exit(24);
        }
    }
}
