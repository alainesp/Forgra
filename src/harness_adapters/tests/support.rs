#![allow(unused_imports)]

pub(super) use std::env;
pub(super) use std::ffi::OsString;
pub(super) use std::path::{Path, PathBuf};
pub(super) use std::sync::MutexGuard;

pub(super) use serde::Deserialize;
pub(super) use serde_json::json;
pub(super) use tempfile::{TempDir, tempdir};
pub(super) use tokio::sync::mpsc;

pub(super) use crate::artifacts::{
    TRANSCRIPT_CONTEXT_COMPACTION_BODY, TRANSCRIPT_CONTEXT_COMPACTION_METHOD,
    TRANSCRIPT_CONTEXT_COMPACTION_NAME, TranscriptEvent,
};
pub(super) use crate::codex_process_pool::CodexProcessPool;
pub(super) use crate::harness_output::{BoundedByteTail, HARNESS_OUTPUT_TAIL_CAP};
pub(super) use crate::test_support::{ENV_LOCK, temp_utf8_dir};

pub(super) use super::super::deps::*;
pub(super) use super::super::*;

pub(super) const TEST_PROMPT: &str = "test prompt";
const FAKE_AGENT_SOURCE: &str = r#"
use std::env;
use std::fs::OpenOptions;
use std::io::{BufRead, Read, Write};
use std::path::Path;
use std::process::Stdio;
use std::thread;
use std::time::Duration;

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

fn read_until_marker() -> String {
    let mut input = Vec::new();
    let mut stdin = std::io::stdin();
    let mut buffer = [0_u8; 1];
    loop {
        match stdin.read(&mut buffer) {
            Ok(0) | Err(_) => break,
            Ok(_) => {
                input.push(buffer[0]);
                if String::from_utf8_lossy(&input).contains("FORGRA_JSON_RESPONSE_BEGIN") {
                    break;
                }
            }
        }
    }
    String::from_utf8_lossy(&input).into_owned()
}

fn read_quit_keys() -> String {
    let mut input = Vec::new();
    let mut stdin = std::io::stdin();
    let mut buffer = [0_u8; 1];
    for _ in 0..128 {
        match stdin.read(&mut buffer) {
            Ok(0) | Err(_) => break,
            Ok(_) => {
                input.push(buffer[0]);
                if String::from_utf8_lossy(&input).contains("/quit") {
                    break;
                }
            }
        }
    }
    String::from_utf8_lossy(&input).into_owned()
}

fn read_until_continue() -> String {
    let mut input = Vec::new();
    let mut stdin = std::io::stdin();
    let mut buffer = [0_u8; 1];
    loop {
        match stdin.read(&mut buffer) {
            Ok(0) | Err(_) => break,
            Ok(_) => {
                input.push(buffer[0]);
                if String::from_utf8_lossy(&input).contains("continue\r") {
                    break;
                }
            }
        }
    }
    String::from_utf8_lossy(&input).into_owned()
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

fn invocation_count(record_path: &Path) -> usize {
    std::fs::read_to_string(record_path)
        .map(|text| text.lines().count())
        .unwrap_or(0)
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
        "success-text" => "markdown output from codex".to_owned(),
        "invalid-json" => "not valid json".to_owned(),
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

fn write_success_codex_turn(stdout: &mut std::io::Stdout, mode: &str, turn_id: &str) {
    let output = fake_codex_app_output(mode);
    let output_json = json_string(&output);
    let turn_id_json = json_string(turn_id);
    let large_raw_stream = "codex-app-large-raw-stream";
    writeln!(
        stdout,
        "{{\"method\":\"thread/tokenUsage/updated\",\"params\":{{\"threadId\":\"thread_fake\",\"tokenUsage\":{{\"total\":{{\"inputTokens\":12,\"outputTokens\":5,\"cachedInputTokens\":3}}}}}}}}"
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

fn run_fake_codex_app_server(mode: &str) {
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout();
    let mut pending_user_input = false;
    let mut pending_permissions_approval = false;
    let mut turn_start_count = 0_u32;
    let mut interrupted = false;
    for line in stdin.lock().lines() {
        let line = line.expect("read app-server stdin");
        let id = json_id(&line);
        if line.contains("\"method\":\"initialize\"") {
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
            if mode == "codex-app-service-tier-error"
                && line.contains("\"serviceTier\":\"fast\"")
            {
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
        } else if line.contains("\"method\":\"thread/read\"") {
            if mode == "codex-app-heartbeat-interleaved-completed" {
                let turn_id = codex_turn_id(turn_start_count);
                write_success_codex_turn(&mut stdout, mode, &turn_id);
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
            if mode == "exit-mid-turn" {
                eprintln!("fake codex exited mid-turn");
                std::process::exit(42);
            }
            if (mode == "codex-app-idle-recovery"
                || mode == "codex-app-idle-recovery-stale-turn"
                || mode == "codex-app-heartbeat-active-completes"
                || mode == "codex-app-heartbeat-interleaved-completed"
                || mode == "codex-app-heartbeat-interleaved-user-input"
                || mode == "codex-app-heartbeat-interleaved-approval"
                || mode == "codex-app-heartbeat-timeout-user-input"
                || mode == "codex-app-heartbeat-timeout-approval"
                || mode == "codex-app-heartbeat-read-error"
                || mode == "codex-app-heartbeat-system-error-restart")
                && turn_start_count == 1
                && !continuation_prompt
            {
                continue;
            }
            if mode == "codex-app-idle-recovery" && turn_start_count == 2 {
                eprintln!("continuation turn on same thread after interrupt: {}", interrupted);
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
                "{{\"method\":\"thread/tokenUsage/updated\",\"params\":{{\"threadId\":\"thread_fake\",\"tokenUsage\":{{\"total\":{{\"inputTokens\":12,\"outputTokens\":5,\"cachedInputTokens\":3}}}}}}}}"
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
            } else {
                if mode == "codex-app-large-raw-stream" {
                    let noise =
                        "codex-noise".repeat(LARGE_NOISE_SIZE / "codex-noise".len() + 1);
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
                let error = json_string("permission approval response did not include requested permissions");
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
            writeln!(stdout, "{{\"id\":{},\"result\":{{}}}}", id).unwrap();
        } else if line.contains("\"method\":\"thread/unsubscribe\"") {
            writeln!(stdout, "{{\"id\":{},\"result\":{{}}}}", id).unwrap();
        }
        stdout.flush().unwrap();
    }
}

fn main() {
    let harness = harness_name();
    let record_path = env::var_os("FORGRA_FAKE_AGENT_RECORD")
        .expect("FORGRA_FAKE_AGENT_RECORD is required");
    let mode = env::var("FORGRA_FAKE_AGENT_MODE").unwrap_or_else(|_| "success-json".to_owned());
    let cwd = env::current_dir()
        .expect("current directory")
        .display()
        .to_string();
    let args = env::args().skip(1).collect::<Vec<_>>();
    let args_json = args
        .iter()
        .map(|arg| json_string(arg))
        .collect::<Vec<_>>()
        .join(",");
    let is_codex_app_server =
        harness == "codex" && args.len() == 2 && args[0] == "app-server" && args[1] == "--stdio";
    let stdin = match mode.as_str() {
        "success-json" | "success-text" | "invalid-json" | "nonzero-stderr" | "native-nonzero-after-json" | "large-nonzero-stderr" | "large-json-noise" | "windows-sandbox-failure" | "sleep-for-timeout" | "exit-mid-turn" if !is_codex_app_server => {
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
    let invocation_number = invocation_count(Path::new(&record_path));

    if is_codex_app_server {
        run_fake_codex_app_server(&mode);
        return;
    }

    match mode.as_str() {
        "success-json" => println!("{{\"harness\":{},\"ok\":true}}", json_string(&harness)),
        "success-text" => println!("markdown output from {harness}"),
        "native-nonzero-after-json" => {
            println!("{{\"harness\":{},\"ok\":true}}", json_string(&harness));
            std::process::exit(23);
        }
        "native-held-stdout-timeout" => {
            let child = std::process::Command::new(env::current_exe().expect("current exe"))
                .env("FORGRA_FAKE_AGENT_MODE", "native-held-stdout-child")
                .stdout(Stdio::inherit())
                .stderr(Stdio::inherit())
                .spawn()
                .expect("spawn held stdout child");
            drop(child);
            thread::sleep(Duration::from_secs(30));
        }
        "native-held-stdout-child" => {
            thread::sleep(Duration::from_millis(1200));
            println!("held-stdout-child-survived");
            if let Some(path) = env::var_os("FORGRA_HELD_STDOUT_MARKER") {
                std::fs::write(path, "survived\n").expect("write held stdout marker");
            }
            thread::sleep(Duration::from_secs(30));
        }
        "headless-json" => {
            println!("\u{1b}[32mready\u{1b}[0m");
            println!("{{\"harness\":{},\"ok\":true}}", json_string(&harness));
        }
        "headless-nonzero-after-json" => {
            println!("{{\"harness\":{},\"ok\":true}}", json_string(&harness));
            std::process::exit(23);
        }
        "large-json-noise" => {
            let leading = "leading-noise".repeat(LARGE_NOISE_SIZE / "leading-noise".len() + 1);
            let trailing = "trailing-noise".repeat(LARGE_NOISE_SIZE / "trailing-noise".len() + 1);
            let stderr = "stderr-noise".repeat(LARGE_NOISE_SIZE / "stderr-noise".len() + 1);
            println!("{}", &leading[..LARGE_NOISE_SIZE]);
            println!("{{\"harness\":{},\"ok\":true}}", json_string(&harness));
            print!("{}", &trailing[..LARGE_NOISE_SIZE]);
            eprint!("{}", &stderr[..LARGE_NOISE_SIZE]);
        }
        "invalid-json" => println!("not valid json"),
        "nonzero-stderr" => {
            eprintln!("fake harness failure on {harness}");
            std::process::exit(23);
        }
        "large-nonzero-stderr" => {
            let noise = "stderr-noise".repeat(LARGE_NOISE_SIZE / "stderr-noise".len() + 1);
            eprintln!("stderr-start");
            eprint!("{}", &noise[..LARGE_NOISE_SIZE]);
            eprintln!("useful error tail");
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
        "native-idle-then-success" if invocation_number == 1 => {
            std::fs::write("partial.txt", "partial before idle\n").expect("write partial file");
            thread::sleep(Duration::from_secs(30));
        }
        "native-idle-then-success" => {
            let partial = std::fs::read_to_string("partial.txt").unwrap_or_default();
            println!(
                "{{\"harness\":{},\"ok\":true,\"partial\":{}}}",
                json_string(&harness),
                json_string(&partial)
            );
        }
        "headless-idle-then-continue" => {
            let _prompt = read_until_marker();
            let continuation = read_until_continue();
            println!(
                "{{\"harness\":{},\"ok\":true,\"continued\":{}}}",
                json_string(&harness),
                continuation.contains("continue\r")
            );
            let _ = read_quit_keys();
        }
        other => {
            eprintln!("unknown fake-harness mode: {other}");
            std::process::exit(24);
        }
    }
}
"#;

#[derive(Debug, Clone, Copy)]
pub(super) enum ShimMode {
    SuccessJson,
    SuccessText,
    #[cfg(not(windows))]
    HeadlessJson,
    #[cfg(not(windows))]
    HeadlessNonzeroAfterJson,
    NativeNonzeroAfterJson,
    #[cfg(windows)]
    NativeHeldStdoutTimeout,
    InvalidJson,
    NonzeroStderr,
    LargeJsonNoise,
    LargeNonzeroStderr,
    WindowsSandboxFailure,
    ExitMidTurn,
    SleepForTimeout,
    CodexAppIdleRecovery,
    CodexAppIdleRecoveryStaleTurn,
    CodexAppHeartbeatActiveCompletes,
    CodexAppHeartbeatInterleavedCompleted,
    CodexAppHeartbeatInterleavedUserInput,
    CodexAppHeartbeatInterleavedApproval,
    CodexAppHeartbeatTimeoutUserInput,
    CodexAppHeartbeatTimeoutApproval,
    CodexAppHeartbeatReadError,
    CodexAppHeartbeatSystemErrorRestart,
    CodexAppContextCompaction,
    CodexAppServiceTierError,
    NativeIdleThenSuccess,
    #[cfg(not(windows))]
    HeadlessIdleThenContinue,
    NotLoadedMixedOutput,
    StreamedJsonNoTurnCompleted,
    RequestUserInput,
    RequestPermissionsApproval,
    CodexAppLargeRawStream,
}

impl ShimMode {
    fn as_str(self) -> &'static str {
        match self {
            Self::SuccessJson => "success-json",
            Self::SuccessText => "success-text",
            #[cfg(not(windows))]
            Self::HeadlessJson => "headless-json",
            #[cfg(not(windows))]
            Self::HeadlessNonzeroAfterJson => "headless-nonzero-after-json",
            Self::NativeNonzeroAfterJson => "native-nonzero-after-json",
            #[cfg(windows)]
            Self::NativeHeldStdoutTimeout => "native-held-stdout-timeout",
            Self::InvalidJson => "invalid-json",
            Self::NonzeroStderr => "nonzero-stderr",
            Self::LargeJsonNoise => "large-json-noise",
            Self::LargeNonzeroStderr => "large-nonzero-stderr",
            Self::WindowsSandboxFailure => "windows-sandbox-failure",
            Self::ExitMidTurn => "exit-mid-turn",
            Self::SleepForTimeout => "sleep-for-timeout",
            Self::CodexAppIdleRecovery => "codex-app-idle-recovery",
            Self::CodexAppIdleRecoveryStaleTurn => "codex-app-idle-recovery-stale-turn",
            Self::CodexAppHeartbeatActiveCompletes => "codex-app-heartbeat-active-completes",
            Self::CodexAppHeartbeatInterleavedCompleted => {
                "codex-app-heartbeat-interleaved-completed"
            }
            Self::CodexAppHeartbeatInterleavedUserInput => {
                "codex-app-heartbeat-interleaved-user-input"
            }
            Self::CodexAppHeartbeatInterleavedApproval => {
                "codex-app-heartbeat-interleaved-approval"
            }
            Self::CodexAppHeartbeatTimeoutUserInput => "codex-app-heartbeat-timeout-user-input",
            Self::CodexAppHeartbeatTimeoutApproval => "codex-app-heartbeat-timeout-approval",
            Self::CodexAppHeartbeatReadError => "codex-app-heartbeat-read-error",
            Self::CodexAppHeartbeatSystemErrorRestart => "codex-app-heartbeat-system-error-restart",
            Self::CodexAppContextCompaction => "codex-app-context-compaction",
            Self::CodexAppServiceTierError => "codex-app-service-tier-error",
            Self::NativeIdleThenSuccess => "native-idle-then-success",
            #[cfg(not(windows))]
            Self::HeadlessIdleThenContinue => "headless-idle-then-continue",
            Self::NotLoadedMixedOutput => "notloaded-mixed-output",
            Self::StreamedJsonNoTurnCompleted => "streamed-json-no-turn-completed",
            Self::RequestUserInput => "request-user-input",
            Self::RequestPermissionsApproval => "request-permissions-approval",
            Self::CodexAppLargeRawStream => "codex-app-large-raw-stream",
        }
    }
}

#[derive(Debug, Deserialize)]
pub(super) struct ShimRecord {
    pub(super) harness: String,
    pub(super) cwd: String,
    pub(super) args: Vec<String>,
    pub(super) stdin: Option<String>,
}

pub(super) fn handle_terminal_query_chunks(chunks: &[&[u8]]) -> (Vec<u8>, Vec<u8>) {
    let mut handler = HeadlessTerminalQueryHandler::default();
    let mut visible = Vec::new();
    let mut responses = Vec::new();
    for chunk in chunks {
        visible.extend(handler.handle_chunk(chunk, &mut responses).unwrap());
    }
    visible.extend(handler.flush_pending());
    (visible, responses)
}

struct PathEnvGuard {
    _lock: MutexGuard<'static, ()>,
    originals: Vec<(&'static str, Option<OsString>)>,
}

impl PathEnvGuard {
    fn prepend(path: &Path, record_path: &Path, mode: ShimMode) -> Self {
        let lock = ENV_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let original_path = env::var_os("PATH");
        let mut paths = vec![path.to_path_buf()];
        if let Some(original_path) = &original_path {
            paths.extend(env::split_paths(original_path));
        }
        let joined_path = env::join_paths(paths).expect("join PATH entries");
        let mut originals = vec![
            ("PATH", original_path),
            (
                "FORGRA_FAKE_AGENT_RECORD",
                env::var_os("FORGRA_FAKE_AGENT_RECORD"),
            ),
            (
                "FORGRA_FAKE_AGENT_MODE",
                env::var_os("FORGRA_FAKE_AGENT_MODE"),
            ),
            (
                "FORGRA_HELD_STDOUT_MARKER",
                env::var_os("FORGRA_HELD_STDOUT_MARKER"),
            ),
        ];

        #[cfg(windows)]
        {
            originals.push(("PATHEXT", env::var_os("PATHEXT")));
        }

        // SAFETY: This test serializes environment mutation and restores the
        // original values in Drop before releasing ENV_LOCK.
        unsafe {
            env::set_var("PATH", joined_path);
            env::set_var("FORGRA_FAKE_AGENT_RECORD", record_path);
            env::set_var("FORGRA_FAKE_AGENT_MODE", mode.as_str());
        }

        #[cfg(windows)]
        {
            // SAFETY: This is covered by the same serialized environment
            // mutation as PATH above.
            unsafe {
                env::set_var("PATHEXT", ".COM;.EXE;.BAT;.CMD");
            }
        }

        Self {
            _lock: lock,
            originals,
        }
    }
}

impl Drop for PathEnvGuard {
    fn drop(&mut self) {
        for (name, value) in &self.originals {
            restore_env(name, value.as_ref());
        }
    }
}

fn restore_env(name: &str, value: Option<&OsString>) {
    // SAFETY: PathEnvGuard holds ENV_LOCK for the entire mutation window.
    unsafe {
        if let Some(value) = value {
            env::set_var(name, value);
        } else {
            env::remove_var(name);
        }
    }
}

pub(super) struct HarnessCliShim {
    _env_guard: PathEnvGuard,
    _temp: TempDir,
    record_path: PathBuf,
}

impl HarnessCliShim {
    pub(super) fn new(mode: ShimMode) -> Self {
        let temp = tempdir().unwrap();
        let executable = build_fake_harness_executable(temp.path());
        for name in ["codex", "claude", "agy", "opencode"] {
            expose_fake_harness(temp.path(), &executable, name);
        }
        let record_path = temp.path().join("records.jsonl");
        let env_guard = PathEnvGuard::prepend(temp.path(), &record_path, mode);

        Self {
            _env_guard: env_guard,
            _temp: temp,
            record_path,
        }
    }

    pub(super) fn path(&self) -> &Path {
        self._temp.path()
    }

    pub(super) fn records(&self) -> Vec<ShimRecord> {
        let text = fs::read_to_string(&self.record_path).unwrap_or_default();
        text.lines()
            .map(|line| serde_json::from_str(line).expect("parse shim record"))
            .collect()
    }

    #[cfg(windows)]
    pub(super) fn set_held_stdout_marker(&self, path: &Path) {
        // SAFETY: HarnessCliShim holds ENV_LOCK through PathEnvGuard.
        unsafe {
            env::set_var("FORGRA_HELD_STDOUT_MARKER", path);
        }
    }
}

fn build_fake_harness_executable(dir: &Path) -> PathBuf {
    let source = dir.join("fake_harness.rs");
    let executable = dir.join(format!("fake-harness{}", env::consts::EXE_SUFFIX));
    fs::write(&source, FAKE_AGENT_SOURCE).unwrap();

    let rustc = env::var_os("RUSTC").unwrap_or_else(|| "rustc".into());
    let output = std::process::Command::new(rustc)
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

    executable
}

fn expose_fake_harness(dir: &Path, executable: &Path, name: &str) -> PathBuf {
    let shim = dir.join(format!("{name}{}", env::consts::EXE_SUFFIX));
    fs::copy(executable, &shim).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        let mut permissions = fs::metadata(&shim).unwrap().permissions();
        permissions.set_mode(0o755);
        fs::set_permissions(&shim, permissions).unwrap();
    }
    shim
}

pub(super) async fn execute_adapter(
    adapter: &dyn HarnessAdapter,
    harness: HarnessKind,
    cwd: &Utf8PathBuf,
    options: HarnessOptions,
    mode: StepMode,
    permission: PermissionPosture,
    timeout: Duration,
) -> Result<HarnessResponse> {
    execute_adapter_with_role(
        adapter, harness, None, cwd, options, mode, permission, timeout,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn execute_adapter_with_role(
    adapter: &dyn HarnessAdapter,
    harness: HarnessKind,
    harness_role: Option<HarnessRole>,
    cwd: &Utf8PathBuf,
    options: HarnessOptions,
    mode: StepMode,
    permission: PermissionPosture,
    timeout: Duration,
) -> Result<HarnessResponse> {
    execute_adapter_with_format(
        adapter,
        harness,
        harness_role,
        cwd,
        options,
        mode,
        permission,
        timeout,
        None,
        StepArtifactFormat::Json,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn execute_adapter_with_format(
    adapter: &dyn HarnessAdapter,
    harness: HarnessKind,
    harness_role: Option<HarnessRole>,
    cwd: &Utf8PathBuf,
    options: HarnessOptions,
    mode: StepMode,
    permission: PermissionPosture,
    timeout: Duration,
    skill: Option<String>,
    output_format: StepArtifactFormat,
) -> Result<HarnessResponse> {
    adapter
        .execute(HarnessRequest {
            harness,
            harness_role,
            step_id: harness.display_name().into(),
            skill,
            prompt: TEST_PROMPT.into(),
            image_attachments: Vec::new(),
            cwd: cwd.clone(),
            output_schema: json!({}),
            output_format,
            timeout,
            mode,
            permission,
            options,
            execution: HarnessExecution::default(),
        })
        .await
}

pub(super) fn workdir(shim: &HarnessCliShim) -> Utf8PathBuf {
    let workdir = shim.path().join("work");
    fs::create_dir_all(&workdir).unwrap();
    Utf8PathBuf::from_path_buf(workdir).unwrap()
}

pub(super) fn arg_vec(values: &[&str]) -> Vec<String> {
    values.iter().map(|value| (*value).to_owned()).collect()
}

pub(super) fn harness_request_for_command_contract(
    cwd: Utf8PathBuf,
    harness_role: Option<HarnessRole>,
    options: HarnessOptions,
    permission: PermissionPosture,
    output_format: StepArtifactFormat,
) -> HarnessRequest {
    HarnessRequest {
        harness: HarnessKind::Codex,
        harness_role,
        step_id: "codex".to_owned(),
        skill: None,
        skill_source: None,
        prompt: TEST_PROMPT.to_owned(),
        image_attachments: Vec::new(),
        cwd,
        output_schema: json!({}),
        output_format,
        timeout: Duration::from_secs(5),
        mode: StepMode::ReadOnly,
        permission,
        options,
        execution: HarnessExecution::default(),
    }
}

pub(super) fn short_idle_execution() -> HarnessExecution {
    HarnessExecution {
        idle_recovery_policy: HarnessIdleRecoveryPolicy {
            idle_timeout: Duration::from_millis(100),
            max_recoveries: 1,
        },
        ..HarnessExecution::default()
    }
}

pub(super) fn assert_record(
    record: &ShimRecord,
    harness: &str,
    cwd: &Utf8PathBuf,
    args: Vec<String>,
) {
    assert_eq!(record.harness, harness);
    assert_eq!(
        fs::canonicalize(PathBuf::from(&record.cwd)).unwrap(),
        fs::canonicalize(cwd.as_std_path()).unwrap()
    );
    assert_eq!(record.args, args);
}

pub(super) fn assert_codex_app_server_record(record: &ShimRecord, cwd: &Utf8PathBuf) {
    assert_record(record, "codex", cwd, arg_vec(&["app-server", "--stdio"]));
    assert_eq!(record.stdin, None);
}

pub(super) fn is_context_compaction_notice(event: &TranscriptEvent) -> bool {
    matches!(
        event,
        TranscriptEvent::ToolOutput {
            method: Some(method),
            name: Some(name),
            body,
            ..
        } if method == TRANSCRIPT_CONTEXT_COMPACTION_METHOD
            && name == TRANSCRIPT_CONTEXT_COMPACTION_NAME
            && body == TRANSCRIPT_CONTEXT_COMPACTION_BODY
    )
}
