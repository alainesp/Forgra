use std::env;
use std::fs::OpenOptions;
use std::io::{BufRead, Read, Write};
use std::path::Path;
use std::thread;
use std::time::Duration;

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
    writeln!(
        record,
        "{{\"harness\":{},\"cwd\":{},\"args\":[{}],\"stdin\":{}}}",
        json_string(harness),
        json_string(cwd),
        args_json,
        stdin_json
    )
    .expect("write record");
    record.flush().expect("flush record");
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

fn requested_reasoning_effort(line: &str) -> String {
    json_string_field(line, "reasoningEffort")
        .or_else(|| json_string_field(line, "effort"))
        .or_else(|| json_string_field(line, "reasoning_effort"))
        .unwrap_or_else(|| "low".to_owned())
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
    println!(r#"{{"method":"thread/tokenUsage/updated","params":{{"threadId":"thread_fake","turnId":"turn_fake_1","tokenUsage":{{"total":{{"inputTokens":12,"outputTokens":5}},"last":{{"inputTokens":12,"outputTokens":5}}}}}}}}"#);
    println!(r#"{{"method":"warning","params":{{"message":"diagnostic"}}}}"#);
    println!(r#"{{"method":"item/started","params":{{"turnId":"stale","item":{{"type":"reasoning"}}}}}}"#);
    println!("{}", retry.replace("1/5", "2/5"));
    if heartbeat_id.is_some() {
        wait_for_rate_limit_event("retry-visible");
    }
    println!(r#"{{"method":"item/reasoning/textDelta","params":{{"turnId":"turn_fake_1","delta":"resumed"}}}}"#);
    if let Some(id) = heartbeat_id {
        wait_for_rate_limit_event("retry-cleared");
        // Interleaved activity takes precedence over this heartbeat status.
        write_thread_read_response(&mut std::io::stdout(), id, "idle");
    }
    println!("{retry}");
    println!(r#"{{"method":"turn/completed","params":{{"threadId":"thread_fake","turn":{{"id":"turn_fake_1","status":"completed","items":[{{"type":"plan","text":"Recovered"}}]}}}}}}"#);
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
            println!(r#"{{"method":"turn/completed","params":{{"threadId":"thread_fake","turn":{{"id":"turn_fake_1","status":"completed","itemsView":"summary","items":[{{"type":"agentMessage","id":"only","delivery":"async","questions":[{{"title":"Summary only?","options":["Yes","No"]}}]}}]}}}}}}"#);
            return;
        }
        for event in ["item/started", "item/completed"] {
            println!(r#"{{"method":"{event}","params":{{"threadId":"thread_fake","turnId":"turn_fake_1","item":{ASYNC_ITEM}}}}}"#);
        }
        println!(r#"{{"method":"thread/tokenUsage/updated","params":{{"threadId":"thread_fake","turnId":"turn_fake_1","tokenUsage":{{"total":{{"inputTokens":10,"outputTokens":3}},"last":{{"inputTokens":10,"outputTokens":3}}}}}}}}"#);
        println!(r##"{{"method":"item/completed","params":{{"threadId":"thread_fake","turnId":"turn_fake_1","item":{{"id":"p1","type":"plan","text":"# Obsolete"}}}}}}"##);
        if mode == "async-race" {
            println!(r#"{{"method":"turn/completed","params":{{"threadId":"thread_fake","turn":{{"id":"turn_fake_1","itemsView":"summary","items":[{ASYNC_ITEM}],"status":"completed"}}}}}}"#);
        }
        return;
    }
    assert_eq!(number, 2);
    assert!(interrupted);
    for expected in [r#""threadId":"thread_fake""#, r#""mode":"plan""#, "Which greeting?", "Welcome", "What punctuation?", "Two dots"] {
        assert!(request.contains(expected), "missing {expected} in continuation");
    }
    println!(r#"{{"method":"item/completed","params":{{"threadId":"other","turnId":"turn_fake_2","item":{ASYNC_ITEM}}}}}"#);
    println!(r#"{{"method":"turn/completed","params":{{"threadId":"thread_fake","turn":{{"id":"turn_fake_1","status":"completed","items":[{ASYNC_ITEM}]}}}}}}"#);
    println!(r##"{{"method":"item/plan/delta","params":{{"turnId":"turn_fake_2","itemId":"p2","delta":"# Partial"}}}}"##);
    if mode != "async-race" {
        println!(r##"{{"method":"item/completed","params":{{"turnId":"turn_fake_2","item":{{"id":"p2","type":"plan","text":"# Welcome.."}}}}}}"##);
    }
    println!(r#"{{"method":"thread/tokenUsage/updated","params":{{"threadId":"thread_fake","turnId":"turn_fake_2","tokenUsage":{{"total":{{"inputTokens":24,"outputTokens":7}},"last":{{"inputTokens":14,"outputTokens":4}}}}}}}}"#);
    println!(r#"{{"method":"turn/completed","params":{{"threadId":"thread_fake","turn":{{"id":"turn_fake_2","status":"completed","itemsView":"summary","items":[{{"type":"agentMessage","text":"Assistant summary"}}]}}}}}}"#);
}

fn run_fake_codex_app_server(mode: &str) {
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout();
    let mut pending_user_input = false;
    let mut pending_permissions_approval = false;
    let mut pending_mcp_elicitation = false;
    let mut turn_start_count = 0_u32;
    let mut steer_count = 0;
    let mut delayed_steer = None;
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
                "{{\"id\":{},\"result\":{{\"account\":{{\"type\":\"chatgpt\",\"email\":\"fake@example.com\",\"planType\":\"pro\"}},\"requiresOpenaiAuth\":true}}}}",
                id
            )
            .unwrap();
        } else if line.contains("\"method\":\"account/rateLimits/read\"") {
            if mode == "console-probe" {
                limit_reads += 1;
                if limit_reads == 2 {
                    println!(r#"{{"id":{id},"error":{{"code":-1,"message":"limits unavailable"}}}}"#);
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
                "{{\"id\":{},\"result\":{{\"data\":[{{\"id\":\"shim-codex\",\"model\":\"shim-codex\",\"displayName\":\"Shim Codex\",\"hidden\":false,\"supportedReasoningEfforts\":[{{\"reasoningEffort\":\"low\",\"description\":\"low\"}}],\"defaultReasoningEffort\":\"low\",\"isDefault\":true,\"description\":\"fake\",\"upgrade\":null,\"upgradeInfo\":null,\"availabilityNux\":null,\"inputModalities\":[\"text\",\"image\"],\"supportsPersonality\":false,\"additionalSpeedTiers\":[],\"serviceTiers\":[{{\"id\":\"fast\",\"name\":\"Fast\",\"description\":\"Fast service\"}}],\"defaultServiceTier\":null}}],\"nextCursor\":null}}}}",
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
            let requested_effort = requested_reasoning_effort(&line);
            let requested_effort_json = json_string(&requested_effort);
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
            assert!(line.contains(r#""threadId":"thread_fake""#));
            assert!(line.contains(r#""expectedTurnId":"turn_fake_1""#));
            steer_count += 1;
            if mode == "eta-delayed-decline" && steer_count == 2 {
                delayed_steer = Some(id);
                println!(r#"{{"method":"item/agentMessage/delta","params":{{"itemId":"work","delta":"Still working"}}}}"#);
                continue;
            }
            if mode == "eta-declined" {
                println!(r#"{{"id":{id},"error":{{"code":-32601,"message":"unsupported"}}}}"#);
            } else {
                println!(r#"{{"id":{id},"result":{{"turnId":"turn_fake_1"}}}}"#);
                if let Some(old) = delayed_steer.take() {
                    // Decline the refresh after acknowledging its retry, before the retry estimate.
                    println!(r#"{{"id":{old},"error":{{"code":-32601,"message":"unsupported"}}}}"#);
                }
                let check = line
                    .split_once(r#"\"forgra_eta\":\""#)
                    .unwrap()
                    .1
                    .split('\\')
                    .next()
                    .unwrap();
                let reply = format!(r#"{{"forgra_eta":"{check}","remaining_minutes":3}}"#);
                if mode == "eta-only" {
                    println!(r#"{{"method":"item/completed","params":{{"item":{{"type":"agentMessage","phase":"commentary","text":"Working on it."}}}}}}"#);
                }
                for piece in [&reply[..6], &reply[6..]] {
                    println!(
                        r#"{{"method":"item/agentMessage/delta","params":{{"itemId":"progress","delta":{}}}}}"#,
                        json_string(piece)
                    );
                }
                let text = json_string(&reply);
                println!(
                    r#"{{"method":"item/completed","params":{{"item":{{"type":"agentMessage","phase":"commentary","text":{text}}}}}}}"#
                );
                if mode == "eta-delayed-decline" && steer_count == 1 {
                    continue;
                }
                if mode == "eta-summary" {
                    write_async_plan_turn("async-summary", 1, &line, false);
                    continue;
                }
                if mode == "eta-only" {
                    println!(
                        r#"{{"method":"turn/completed","params":{{"turn":{{"id":"turn_fake_1","status":"completed","items":[{{"type":"agentMessage","text":{text}}}]}}}}}}"#
                    );
                    continue;
                }
            }
            write_success_codex_turn(&mut stdout, mode, "turn_fake_1");
        } else if line.contains("\"method\":\"thread/read\"") {
            if mode == "codex-app-heartbeat-rate-limit" {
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
            } else if mode == "codex-app-heartbeat-timeout-async" {
                println!(r#"{{"method":"item/started","params":{{"threadId":"thread_fake","turnId":"turn_fake_1","item":{ASYNC_ITEM}}}}}"#);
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
                println!(r#"{{"id":"early","method":"item/tool/requestUserInput","params":{{"threadId":"thread_fake","turnId":"turn_fake_2","questions":[{{"id":"check","question":"Ready?","options":[{{"label":"Yes"}}]}}]}}}}"#);
                write_async_plan_turn(mode, turn_start_count, &line, interrupted);
            }
            let requested_effort = requested_reasoning_effort(&line);
            let requested_effort_json = json_string(&requested_effort);
            writeln!(
                stdout,
                "{{\"id\":{},\"result\":{{\"turn\":{{\"id\":{},\"items\":[],\"itemsView\":\"full\",\"status\":\"inProgress\",\"error\":null,\"startedAt\":0,\"completedAt\":null,\"durationMs\":null}},\"reasoningEffort\":{}}}}}",
                id,
                turn_id_json,
                requested_effort_json
            )
            .unwrap();
            stdout.flush().unwrap();
            if mode.starts_with("eta-") {
                if turn_start_count == 1 {
                    continue;
                }
                assert_eq!(turn_start_count, 2);
                if mode == "eta-summary" {
                    assert!(line.contains("Summary only?"));
                } else {
                    assert_eq!(mode, "eta-only");
                    assert!(line.contains("Continue the original Implement"));
                }
                assert!(line.contains(r#""threadId":"thread_fake""#));
            }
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
                    println!(r#"{{"method":"turn/completed","params":{{"turn":{{"id":{turn_id_json},"status":"completed","items":[{{"type":"plan","text":"Add a greeting"}}]}}}}}}"#);
                } else if turn_start_count == 2 {
                    assert!(line.contains("Welcome") && line.contains("Two dots"));
                    write_success_codex_turn(&mut stdout, mode, &turn_id);
                } else if line.contains("User answers to harness questions") {
                    assert!(line.contains("Welcome") && line.contains("Two dots"));
                    std::fs::write("greeting.txt", "Welcome..").unwrap();
                    let output = json_string(r#"{"summary":"Added greeting","validation_summary":"Verified","changed_files":[]}"#);
                    println!(r#"{{"method":"turn/completed","params":{{"turn":{{"id":{turn_id_json},"status":"completed","items":[{{"type":"agentMessage","text":{output}}}]}}}}}}"#);
                } else {
                    println!(r#"{{"method":"turn/completed","params":{{"turn":{{"id":{turn_id_json},"status":"completed","items":[{ASYNC_ITEM}]}}}}}}"#);
                }
                continue;
            }
            if mode == "async-workflow" && line.contains("\"outputSchema\"") {
                assert!(line.contains("Use Welcome with two dots"));
                assert!(!line.contains("Obsolete"));
                std::fs::write("greeting.txt", "Welcome..").unwrap();
                let output = json_string(r#"{"summary":"Added greeting","validation_summary":"Verified","changed_files":[]}"#);
                println!(r#"{{"method":"turn/completed","params":{{"threadId":"thread_fake","turn":{{"id":{turn_id_json},"status":"completed","items":[{{"type":"agentMessage","text":{output}}}]}}}}}}"#);
                continue;
            }
            if mode == "async-workflow" && line.contains("User answers to harness questions") {
                for expected in ["Which greeting?", "Welcome", "What punctuation?", "Two dots"] {
                    assert!(line.contains(expected));
                }
                if line.contains("non-empty Markdown artifact") {
                    println!(r#"{{"method":"turn/completed","params":{{"threadId":"thread_fake","turn":{{"id":{turn_id_json},"status":"completed","items":[{{"type":"plan","text":"Use Welcome with two dots"}},{{"type":"agentMessage","text":"Summary"}}]}}}}}}"#);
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
                println!(r#"{{"id":{id},"error":{{"code":-32600,"message":"turn already completed"}}}}"#);
            } else {
                writeln!(stdout, "{{\"id\":{},\"result\":{{}}}}", id).unwrap();
                if mode == "async-interrupt" || mode == "async-workflow" {
                    assert!(line.contains("turn_fake_1"));
                    println!(r#"{{"method":"turn/completed","params":{{"threadId":"thread_fake","turn":{{"id":"turn_fake_1","items":[{ASYNC_ITEM}],"status":"interrupted"}}}}}}"#);
                }
            }
        } else if line.contains("\"method\":\"thread/unsubscribe\"") {
            writeln!(stdout, "{{\"id\":{},\"result\":{{}}}}", id).unwrap();
        }
        stdout.flush().unwrap();
    }
}

// Each line is a completed assistant reply, or null to exit mid-prompt.
fn scripted_acp_plan(record_path: &Path) {
    let script = std::fs::read_to_string(record_path.with_extension("script")).unwrap();
    let path = record_path.with_extension("requests");
    let previous = std::fs::read_to_string(&path).unwrap_or_default();
    let mut replies = script.lines().skip(previous.lines().filter(|s| s.contains("\"session/prompt\"")).count());
    let mut requests = OpenOptions::new().create(true).append(true).open(path).unwrap();
    for request in std::io::stdin().lock().lines() {
        let request = request.unwrap();
        writeln!(requests, "{request}").unwrap();
        let id = json_id(&request);
        let result = match json_string_field(&request, "method").as_deref() {
            Some("initialize") => r#"{"protocolVersion":1,"agentCapabilities":{"sessionCapabilities":{"resume":{}}}}"#,
            Some("session/new" | "session/resume") => r#"{"sessionId":"interview","modes":{"currentModeId":"plan","availableModes":[{"id":"plan"},{"id":"default"}]}}"#,
            Some("session/set_mode") => "{}",
            Some("session/prompt") => {
                let reply = replies.next().expect("unexpected automatic retry");
                if reply == "null" {
                    return;
                }
                println!(r#"{{"method":"session/update","params":{{"sessionId":"interview","update":{{"sessionUpdate":"agent_message_chunk","content":{{"type":"text","text":{reply}}}}}}}}}"#);
                println!(r#"{{"method":"session/update","params":{{"sessionId":"interview","update":{{"sessionUpdate":"usage_update","usage":{{"inputTokens":7,"outputTokens":3}}}}}}}}"#);
                r#"{"stopReason":"end_turn"}"#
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
    let mut replies = std::fs::File::create(record_path.with_extension("replies")).unwrap();
    while let Some(request) = lines.next() {
        let id = json_id(&request);
        let result = match json_string_field(&request, "method").as_deref() {
            Some("initialize") => r#"{"protocolVersion":1,"agentCapabilities":{}}"#,
            Some("session/new") if stream.is_some() => r#"{"sessionId":"plan","configOptions":[{"id":"model","currentValue":"gemini-4-neon"}]}"#,
            Some("session/new") => r#"{"sessionId":"plan","modes":{"currentModeId":"plan","availableModes":[{"id":"plan"},{"id":"default"}]}}"#,
            Some("session/set_mode") => "{}",
            Some("session/prompt") => {
                for (index, form) in include_str!("antigravity-plan-questions.jsonl").lines().enumerate() {
                    if let (1, Some(text)) = (index, &stream) {
                        println!(r#"{{"method":"session/update","params":{{"sessionId":"plan","update":{{"sessionUpdate":"agent_message_chunk","content":{{"type":"text","text":"{text}"}}}}}}}}"#);
                    }
                    println!("{form}");
                    writeln!(replies, "{}", lines.next().expect("ACP form reply")).unwrap();
                }
                println!(r#"{{"method":"session/update","params":{{"sessionId":"plan","update":{{"sessionUpdate":"agent_message_chunk","content":{{"type":"text","text":"Questions answered."}}}}}}}}"#);
                r#"{"stopReason":"end_turn"}"#
            }
            _ => panic!("unexpected ACP message: {request}"),
        };
        println!(r#"{{"jsonrpc":"2.0","id":{id},"result":{result}}}"#);
    }
}

#[cfg(windows)]
fn run_status_line(settings: &str, sample: &str) {
    let settings = std::fs::read_to_string(settings).unwrap();
    let script = json_string_field(&settings.replace(": ", ":"), "command").unwrap();
    // The callback executable is libtest. Select the test that runs Forgra's
    // callback while keeping agy's cmd expansion and the configured script.
    let exe = env::var("FORGRA_AGY_CALLBACK").unwrap();
    let mut child = std::process::Command::new("cmd.exe")
        .args(["/d", "/c", &script])
        .env(
            "FORGRA_AGY_CALLBACK",
            format!("{exe} --ignored --exact antigravity_limits::tests::windows_status_line"),
        )
        .stdin(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(sample.as_bytes())
        .unwrap();
    assert!(child.wait().unwrap().success());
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
    if args.first().is_some_and(|arg| arg == "--settings") {
        assert!(Path::new(&args[1]).is_file());
        if scenario == "slow-fallback" {
            thread::sleep(Duration::from_secs(3));
            return;
        }
        let sample = r#"{"quota":{"gemini-argon-wtu-weekly":{"remaining_fraction":0.93}}}"#;
        #[cfg(windows)]
        run_status_line(&args[1], sample);
        #[cfg(not(windows))]
        {
            let output = std::path::PathBuf::from(env::var_os("FORGRA_AGY_QUOTA_OUTPUT").unwrap());
            let pending = output.with_extension("tmp");
            std::fs::write(&pending, sample).unwrap();
            std::fs::rename(pending, output).unwrap();
        }
        thread::sleep(Duration::from_secs(30));
        return;
    }
    assert_eq!(args, ["usage", "--json"]);
    assert_eq!(std::io::stdin().read(&mut [0]).unwrap(), 0);
    match scenario.as_str() {
        "success" => return print!("{}", include_str!("agy_usage.json")),
        "malformed" => return print!("private response"),
        "empty" => return,
        "positional-group" => {
            return print!(
                "{}",
                r#"{"status":"SUCCESS","command":{"name":"usage","data":{"groups":[[[{"id":"gemini-5h","remaining_fraction":1}]]]}}}"#
            )
        }
        "no-buckets" => {
            return print!(
                "{}",
                r#"{"status":"SUCCESS","command":{"name":"usage","data":{"groups":[]}}}"#
            )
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

fn main() {
    let harness = harness_name();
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
        assert_eq!(env::var("AGY_CLI_DISABLE_AUTO_UPDATE").as_deref(), Ok("true"));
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
