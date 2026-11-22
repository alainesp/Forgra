mod deps {
    pub(super) use std::collections::{BTreeMap, VecDeque};
    pub(super) use std::fs;
    pub(super) use std::io::{Read as _, Write as _};
    pub(super) use std::process::Stdio;
    pub(super) use std::sync::{Arc, Mutex};
    pub(super) use std::thread;
    pub(super) use std::time::{Duration, Instant};

    pub(super) use anyhow::{Context, Result, anyhow, bail};
    pub(super) use async_trait::async_trait;
    pub(super) use camino::{Utf8Path, Utf8PathBuf};
    pub(super) use portable_pty::{CommandBuilder, MasterPty, PtySize, native_pty_system};
    pub(super) use serde_json::Value;
    pub(super) use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
    pub(super) use tokio::process::Command;
    pub(super) use tokio::sync::mpsc;
    #[cfg(test)]
    pub(super) use tokio_util::sync::CancellationToken;

    pub(super) use crate::artifacts::validate_json;
    pub(super) use crate::bounded_process::{
        AsyncProcessTree, ProcessTermination, PtyProcessTree, configure_async_process_group,
    };
    pub(super) use crate::commands::resolve_command;
    pub(super) use crate::harness_catalog::antigravity_model_arg;
    pub(super) use crate::skills::apply_skill_prompt;
    #[cfg(test)]
    pub(super) use crate::workflows::types::StepMode;
    pub(super) use crate::workflows::types::{
        HarnessImageAttachment, HarnessKind, HarnessRole, PermissionPosture, StepArtifactFormat,
        UserQuestionOption,
    };
}

mod codex_app;
mod codex_approval;
mod codex_questions;
mod fake;
mod headless;
#[allow(dead_code)]
mod pty;
mod routing;
mod stream_display;
mod types;

pub(crate) use self::codex_app::CodexUsageTracker;
pub(crate) use self::codex_approval::{codex_approval_command_display, codex_approval_decision};
pub(crate) use self::codex_questions::{
    codex_answer_text as codex_live_answer_text, codex_approval_answer_approved,
    codex_approval_answer_text, codex_approval_options, codex_approval_question,
    codex_approval_response_payload, codex_elicitation_response_payload,
    codex_harness_user_question, codex_user_input_questions, codex_user_question_id,
    codex_user_question_options, codex_user_question_text,
};
pub use self::fake::{FakeAction, FakeEffect, FakeHarnessAdapter, FakeHarnessCall};
pub(crate) use self::headless::prompt_with_image_attachments;
pub use self::routing::{AntigravityAdapter, ClaudeAdapter, CodexAdapter, OpenCodeAdapter};
pub(crate) use self::stream_display::{
    CodexJsonlDisplayFormatter, normalize_codex_jsonl_display_text,
};
pub use self::types::*;

use self::codex_app::*;
use self::headless::*;
use self::pty::*;
use self::routing::*;

#[cfg(test)]
mod tests {
    use std::env;
    use std::ffi::OsString;
    use std::path::{Path, PathBuf};
    use std::sync::MutexGuard;

    use serde::Deserialize;
    use serde_json::json;
    use tempfile::{TempDir, tempdir};
    use tokio::sync::mpsc;

    use crate::artifacts::{
        TRANSCRIPT_CONTEXT_COMPACTION_BODY, TRANSCRIPT_CONTEXT_COMPACTION_METHOD,
        TRANSCRIPT_CONTEXT_COMPACTION_NAME, TranscriptEvent,
    };
    use crate::codex_process_pool::CodexProcessPool;
    use crate::harness_output::{BoundedByteTail, HARNESS_OUTPUT_TAIL_CAP};
    use crate::skills::PinnedSkillSource;
    use crate::test_support::{ENV_LOCK, temp_utf8_dir};

    use super::deps::*;
    use super::*;

    const TEST_PROMPT: &str = "test prompt";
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

fn read_recovery_prompt() -> String {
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

fn run_fake_codex_app_server(mode: &str) {
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout();
    let mut pending_user_input = false;
    let mut pending_permissions_approval = false;
    let mut pending_mcp_elicitation = false;
    let mut turn_start_count = 0_u32;
    let mut interrupted = false;
    for line in stdin.lock().lines() {
        let line = line.expect("read app-server stdin");
        let id = json_id(&line);
        if line.contains("\"method\":\"initialize\"") {
            if mode == "codex-app-large-stderr" {
                let noise = "codex-app-stderr"
                    .repeat(LARGE_NOISE_SIZE / "codex-app-stderr".len() + 1);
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

    if let Some(id) = args.windows(2).find(|p| p[0]=="--session-id").map(|p| &p[1]) {
        let dir = Path::new(&env::var_os("CLAUDE_CONFIG_DIR").unwrap()).join("projects/fixture");
        std::fs::create_dir_all(&dir).unwrap();
        let event = format!("{{\"type\":\"assistant\",\"sessionId\":\"{id}\",\"message\":{{\"id\":\"msg_A\",\"model\":\"claude-sonnet-5-5\",\"usage\":{{\"input_tokens\":7,\"output_tokens\":3,\"cache_read_input_tokens\":2,\"cache_creation_input_tokens\":1}}}}}}");
        std::fs::write(dir.join(format!("{id}.jsonl")),format!("{event}\n{event}\n")).unwrap();
        if mode=="success-json" {
            println!("{{\"type\":\"result\",\"session_id\":\"{id}\",\"structured_output\":{{\"harness\":\"claude\",\"ok\":true}},\"modelUsage\":{{\"claude-sonnet-5-5\":{{\"inputTokens\":7,\"outputTokens\":3,\"cacheReadInputTokens\":2,\"cacheCreationInputTokens\":1}}}}}}");
            return;
        }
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
            let _prompt = read_until_marker();
            println!("\u{1b}[32mready\u{1b}[0m");
            println!("{{\"harness\":{},\"ok\":true}}", json_string(&harness));
        }
        "headless-nonzero-after-json" => {
            let _prompt = read_until_marker();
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
            let _recovery_prompt = read_recovery_prompt();
            println!(
                "{{\"harness\":{},\"ok\":true,\"continued\":true}}",
                json_string(&harness)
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
    enum ShimMode {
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
        RequestMcpElicitation,
        CodexAppLargeRawStream,
        CodexAppLargeStderr,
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
                Self::CodexAppHeartbeatSystemErrorRestart => {
                    "codex-app-heartbeat-system-error-restart"
                }
                Self::CodexAppContextCompaction => "codex-app-context-compaction",
                Self::CodexAppServiceTierError => "codex-app-service-tier-error",
                Self::NativeIdleThenSuccess => "native-idle-then-success",
                #[cfg(not(windows))]
                Self::HeadlessIdleThenContinue => "headless-idle-then-continue",
                Self::NotLoadedMixedOutput => "notloaded-mixed-output",
                Self::StreamedJsonNoTurnCompleted => "streamed-json-no-turn-completed",
                Self::RequestUserInput => "request-user-input",
                Self::RequestPermissionsApproval => "request-permissions-approval",
                Self::RequestMcpElicitation => "request-mcp-elicitation",
                Self::CodexAppLargeRawStream => "codex-app-large-raw-stream",
                Self::CodexAppLargeStderr => "codex-app-large-stderr",
            }
        }
    }

    #[derive(Debug, Deserialize)]
    struct ShimRecord {
        harness: String,
        cwd: String,
        args: Vec<String>,
        stdin: Option<String>,
    }

    fn handle_terminal_query_chunks(chunks: &[&[u8]]) -> (Vec<u8>, Vec<u8>) {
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
                ("CLAUDE_CONFIG_DIR", env::var_os("CLAUDE_CONFIG_DIR")),
                ("OPENCODE_DB", env::var_os("OPENCODE_DB")),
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
                env::set_var("CLAUDE_CONFIG_DIR", path.join("claude-config"));
                env::set_var("OPENCODE_DB", path.join("opencode.db"));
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

    struct HarnessCliShim {
        _env_guard: PathEnvGuard,
        _temp: TempDir,
        record_path: PathBuf,
    }

    impl HarnessCliShim {
        fn new(mode: ShimMode) -> Self {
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

        fn path(&self) -> &Path {
            self._temp.path()
        }

        fn records(&self) -> Vec<ShimRecord> {
            let text = fs::read_to_string(&self.record_path).unwrap_or_default();
            text.lines()
                .map(|line| serde_json::from_str(line).expect("parse shim record"))
                .collect()
        }

        #[cfg(windows)]
        fn set_held_stdout_marker(&self, path: &Path) {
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

    #[test]
    fn codex_forwards_the_pre_normalized_output_schema_unchanged() {
        let schema = crate::structured_output::normalize_schema(json!({
            "type": "object",
            "properties": {
                "changed_files": {
                    "type": "array",
                    "items": { "type": "string" }
                },
                "details": {
                    "type": ["object", "null"],
                    "properties": {
                        "summary": { "type": "string" }
                    }
                }
            },
            "definitions": {
                "Finding": {
                    "type": "object",
                    "properties": {
                        "message": { "type": "string" }
                    }
                }
            }
        }))
        .expect("normalize schema");

        let strict = codex_strict_output_schema(&schema);

        assert_eq!(strict, schema);
        assert_eq!(strict["additionalProperties"], false);
        assert_eq!(
            strict["properties"]["details"]["additionalProperties"],
            false
        );
        assert_eq!(strict.get("definitions"), None);
        assert_eq!(strict["required"], json!(["changed_files", "details"]));
        assert_eq!(
            strict["properties"]["details"]["required"],
            json!(["summary"])
        );
        assert_eq!(
            strict["properties"]["changed_files"]["items"].get("additionalProperties"),
            None
        );
    }

    #[test]
    fn parse_harness_json_extracts_codex_agent_message_payload() {
        let stdout = concat!(
            "{\"type\":\"thread.started\",\"thread_id\":\"abc\"}\n",
            "{\"type\":\"agent_message\",\"text\":\"{\\\"changed_files\\\":[\\\"src/lib.rs\\\"],\\\"validation_summary\\\":\\\"ok\\\"}\"}\n",
            "{\"type\":\"turn.completed\"}\n",
        );

        let parsed = parse_harness_json(stdout).unwrap().unwrap();

        assert_eq!(parsed["changed_files"], json!(["src/lib.rs"]));
        assert_eq!(parsed["validation_summary"], "ok");
    }

    #[test]
    fn parse_harness_json_extracts_nested_codex_agent_message_payload() {
        let stdout = concat!(
            "{\"type\":\"item.completed\",\"item\":{\"id\":\"item_1\",\"type\":\"agent_message\",\"text\":\"{\\\"changed_files\\\":[\\\"C:\\\\\\\\repo\\\\\\\\src\\\\\\\\lib.rs\\\"],\\\"patch_artifact\\\":null,\\\"validation_summary\\\":\\\"ok\\\"}\"}}\n",
            "{\"type\":\"turn.completed\"}\n",
        );

        let parsed = parse_harness_json(stdout).unwrap().unwrap();

        assert_eq!(parsed["changed_files"], json!(["C:\\repo\\src\\lib.rs"]));
        assert_eq!(parsed["patch_artifact"], Value::Null);
        assert_eq!(parsed["validation_summary"], "ok");
    }

    #[test]
    fn parse_harness_json_keeps_plain_json_output() {
        let parsed = parse_harness_json("{\"ok\":true}\n").unwrap().unwrap();

        assert_eq!(parsed, json!({"ok": true}));
    }

    #[test]
    fn finish_headless_response_rejects_nonzero_before_output() {
        let request = harness_request_for_command_contract(
            Utf8PathBuf::from("."),
            Some(HarnessRole::WorkflowReview),
            HarnessOptions::default(),
            PermissionPosture::ReadOnly,
            StepArtifactFormat::Json,
        );
        let mut stdout = BoundedByteTail::default();
        stdout.push(br#"{"ok":true}"#);

        let error = finish_headless_response(
            &request,
            portable_pty::ExitStatus::with_exit_code(23),
            stdout,
            Some(HarnessOutput::Json(json!({"ok": true}))),
        )
        .unwrap_err();

        let message = format!("{error:#}");
        assert!(message.contains("harness headless pty exited with status code 23"));
    }

    async fn execute_adapter(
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
    async fn execute_adapter_with_role(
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
    async fn execute_adapter_with_format(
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
        let skill_source = skill
            .as_ref()
            .filter(|_| {
                matches!(
                    harness.real_kind(),
                    HarnessKind::Codex | HarnessKind::FakeCodex
                )
            })
            .map(|skill| {
                PinnedSkillSource::from_skill_file(
                    skill.clone(),
                    &cwd.join(format!(".agents/skills/{skill}/SKILL.md")),
                )
            })
            .transpose()?;
        adapter
            .execute(HarnessRequest {
                harness,
                harness_role,
                step_id: harness.display_name().into(),
                skill,
                skill_source,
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

    fn workdir(shim: &HarnessCliShim) -> Utf8PathBuf {
        let workdir = shim.path().join("work");
        fs::create_dir_all(&workdir).unwrap();
        Utf8PathBuf::from_path_buf(workdir).unwrap()
    }

    fn arg_vec(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_owned()).collect()
    }

    fn harness_request_for_command_contract(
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

    fn short_idle_execution() -> HarnessExecution {
        HarnessExecution {
            idle_recovery: HarnessExecutionIdleRecovery::new(HarnessIdleRecoveryPolicy {
                idle_timeout: Duration::from_millis(100),
                max_recoveries: 1,
            }),
            ..HarnessExecution::default()
        }
    }

    fn execution_with_event_sender(
        event_sender: mpsc::UnboundedSender<HarnessStreamEvent>,
    ) -> HarnessExecution {
        HarnessExecution {
            output: HarnessExecutionOutput::new(Some(event_sender), None, None, None),
            ..HarnessExecution::default()
        }
    }

    fn execution_with_live_answer_receiver(
        answer_receiver: std::sync::mpsc::Receiver<HarnessLiveAnswer>,
    ) -> HarnessExecution {
        HarnessExecution {
            control: HarnessExecutionControl {
                live_answer_receiver: Some(HarnessExecutionControl::live_answer_receiver(
                    answer_receiver,
                )),
                ..HarnessExecutionControl::default()
            },
            ..HarnessExecution::default()
        }
    }

    fn execution_with_event_sender_and_live_answer_receiver(
        event_sender: mpsc::UnboundedSender<HarnessStreamEvent>,
        answer_receiver: std::sync::mpsc::Receiver<HarnessLiveAnswer>,
    ) -> HarnessExecution {
        HarnessExecution {
            control: HarnessExecutionControl {
                live_answer_receiver: Some(HarnessExecutionControl::live_answer_receiver(
                    answer_receiver,
                )),
                ..HarnessExecutionControl::default()
            },
            output: HarnessExecutionOutput::new(Some(event_sender), None, None, None),
            ..HarnessExecution::default()
        }
    }

    fn assert_record(record: &ShimRecord, harness: &str, cwd: &Utf8PathBuf, args: Vec<String>) {
        assert_eq!(record.harness, harness);
        assert_eq!(
            fs::canonicalize(PathBuf::from(&record.cwd)).unwrap(),
            fs::canonicalize(cwd.as_std_path()).unwrap()
        );
        let mut expected = args;
        let binding = match harness {
            "claude" => Some(("--session-id", "")),
            "opencode" => Some(("--title", "Forgra ")),
            _ => None,
        };
        if let Some((flag, prefix)) = binding {
            let value = record.args.last().expect("session binding");
            uuid::Uuid::parse_str(value.strip_prefix(prefix).unwrap()).expect("unique launch id");
            expected.extend([flag.to_owned(), value.clone()]);
        }
        assert_eq!(record.args, expected);
    }

    fn assert_codex_app_server_record(record: &ShimRecord, cwd: &Utf8PathBuf) {
        assert_record(record, "codex", cwd, arg_vec(&["app-server", "--stdio"]));
        assert_eq!(record.stdin, None);
    }

    fn expected_opencode_json_prompt(cwd: &Utf8Path, prompt: &str) -> String {
        crate::prompt_catalog::PromptCatalog::load_for_target(cwd)
            .unwrap()
            .render(
                "transport.headless_json",
                None,
                &crate::prompt_catalog::PromptValues::new()
                    .with("prompt", prompt)
                    .with("schema", "{}")
                    .with("response_marker", HEADLESS_RESPONSE_MARKER),
            )
            .unwrap()
    }

    fn is_context_compaction_notice(event: &TranscriptEvent) -> bool {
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

    #[test]
    fn codex_app_server_plan_mode_is_passed_to_thread_and_turn_settings() {
        let (_temp, cwd) = temp_utf8_dir();
        let request = harness_request_for_command_contract(
            cwd,
            Some(HarnessRole::WorkflowPlan),
            HarnessOptions {
                model: Some("codex-model".to_owned()),
                effort: Some("high".to_owned()),
                codex_service_tier: None,
                codex_sandbox: None,
                approval_policy: None,
            },
            PermissionPosture::ReadOnly,
            StepArtifactFormat::Markdown,
        );
        let input = vec![json!({
            "type": "text",
            "text": TEST_PROMPT,
            "text_elements": []
        })];

        let thread_params = codex_thread_start_params(&request);
        let turn_params = codex_turn_start_params(&request, "thread_fake", input);

        assert_eq!(thread_params["reasoningEffort"], json!("high"));
        assert_eq!(turn_params["reasoningEffort"], json!("high"));
        assert!(thread_params.get("effort").is_none());
        assert!(turn_params.get("effort").is_none());
        assert_eq!(
            thread_params["config"]["collaborationMode"]["mode"],
            json!("plan")
        );
        assert_eq!(
            thread_params["config"]["collaborationMode"]["settings"]["reasoning_effort"],
            json!("high")
        );
        assert_eq!(turn_params["collaborationMode"]["mode"], json!("plan"));
        assert_eq!(
            turn_params["collaborationMode"]["settings"]["model"],
            json!("codex-model")
        );
        assert_eq!(
            turn_params["collaborationMode"]["settings"]["reasoning_effort"],
            json!("high")
        );
        assert_eq!(
            turn_params["collaborationMode"]["settings"]["developer_instructions"],
            Value::Null
        );
    }

    #[test]
    fn codex_app_server_service_tier_params_use_omit_null_and_fast() {
        let (_temp, cwd) = temp_utf8_dir();
        for (tier, expected) in [
            (None, None),
            (Some(CodexServiceTierOverride::CodexDefault), None),
            (Some(CodexServiceTierOverride::Standard), Some(Value::Null)),
            (
                Some(CodexServiceTierOverride::Fast),
                Some(Value::String("fast".to_owned())),
            ),
        ] {
            let request = harness_request_for_command_contract(
                cwd.clone(),
                Some(HarnessRole::WorkflowPlan),
                HarnessOptions {
                    codex_service_tier: tier,
                    ..HarnessOptions::default()
                },
                PermissionPosture::ReadOnly,
                StepArtifactFormat::Markdown,
            );
            let thread = codex_thread_start_params(&request);
            let turn = codex_turn_start_params(&request, "thread", Vec::new());

            assert_eq!(thread.get("serviceTier").cloned(), expected);
            assert_eq!(turn.get("serviceTier").cloned(), expected);
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn codex_app_server_service_tier_rejection_is_not_retried_or_downgraded() {
        let shim = HarnessCliShim::new(ShimMode::CodexAppServiceTierError);
        let cwd = workdir(&shim);
        let error = CodexAdapter
            .execute(HarnessRequest {
                harness: HarnessKind::Codex,
                harness_role: Some(HarnessRole::WorkflowPlan),
                step_id: "plan".to_owned(),
                skill: None,
                skill_source: None,
                prompt: TEST_PROMPT.to_owned(),
                image_attachments: Vec::new(),
                cwd,
                output_schema: json!({}),
                output_format: StepArtifactFormat::Markdown,
                timeout: Duration::from_secs(5),
                mode: StepMode::ReadOnly,
                permission: PermissionPosture::ReadOnly,
                options: HarnessOptions {
                    codex_service_tier: Some(CodexServiceTierOverride::Fast),
                    ..HarnessOptions::default()
                },
                execution: HarnessExecution::default(),
            })
            .await
            .unwrap_err();

        assert!(
            format!("{error:#}").contains("fast service tier unavailable"),
            "{error:#}"
        );
        assert_eq!(shim.records().len(), 1);
    }

    #[test]
    fn codex_app_server_ask_uses_default_collaboration_mode() {
        let (_temp, cwd) = temp_utf8_dir();
        let request = harness_request_for_command_contract(
            cwd,
            Some(HarnessRole::WorkflowAsk),
            HarnessOptions {
                model: Some("codex-model".to_owned()),
                effort: Some("medium".to_owned()),
                codex_service_tier: None,
                codex_sandbox: None,
                approval_policy: None,
            },
            PermissionPosture::WorkspaceWrite,
            StepArtifactFormat::Json,
        );
        let input = vec![json!({
            "type": "text",
            "text": TEST_PROMPT,
            "text_elements": []
        })];

        let thread_params = codex_thread_start_params(&request);
        let turn_params = codex_turn_start_params(&request, "thread_fake", input);

        assert_eq!(thread_params["reasoningEffort"], json!("medium"));
        assert_eq!(turn_params["reasoningEffort"], json!("medium"));
        assert!(thread_params.get("effort").is_none());
        assert!(turn_params.get("effort").is_none());
        assert_eq!(
            thread_params["config"]["collaborationMode"]["mode"],
            json!("default")
        );
        assert_eq!(turn_params["collaborationMode"]["mode"], json!("default"));
    }

    #[test]
    fn codex_app_server_no_role_sends_default_collaboration_mode() {
        let (_temp, cwd) = temp_utf8_dir();
        let request = harness_request_for_command_contract(
            cwd,
            None,
            HarnessOptions {
                model: Some("codex-model".to_owned()),
                effort: Some("medium".to_owned()),
                codex_service_tier: None,
                codex_sandbox: None,
                approval_policy: None,
            },
            PermissionPosture::ReadOnly,
            StepArtifactFormat::Markdown,
        );
        let input = vec![json!({
            "type": "text",
            "text": TEST_PROMPT,
            "text_elements": []
        })];

        let thread_params = codex_thread_start_params(&request);
        let turn_params = codex_turn_start_params(&request, "thread_fake", input);

        assert_eq!(
            thread_params["config"]["collaborationMode"]["mode"],
            json!("default")
        );
        assert_eq!(turn_params["collaborationMode"]["mode"], json!("default"));
        assert_eq!(
            turn_params["collaborationMode"]["settings"]["model"],
            json!("codex-model")
        );
        assert_eq!(
            turn_params["collaborationMode"]["settings"]["reasoning_effort"],
            json!("medium")
        );
    }

    #[test]
    fn codex_app_server_infers_role_default_effort_when_unset() {
        let (_temp, cwd) = temp_utf8_dir();
        for (role, expected_effort) in [
            (HarnessRole::WorkflowAsk, "xhigh"),
            (HarnessRole::WorkflowPlan, "xhigh"),
            (HarnessRole::WorkflowImplement, "high"),
            (HarnessRole::WorkflowReview, "xhigh"),
            (HarnessRole::LegacyTriage, "medium"),
            (HarnessRole::Git, "medium"),
            (HarnessRole::ConflictResolution, "xhigh"),
        ] {
            let request = harness_request_for_command_contract(
                cwd.clone(),
                Some(role),
                HarnessOptions {
                    model: Some("codex-model".to_owned()),
                    effort: None,
                    codex_service_tier: None,
                    codex_sandbox: None,
                    approval_policy: None,
                },
                PermissionPosture::WorkspaceWrite,
                StepArtifactFormat::Json,
            );
            let input = vec![json!({
                "type": "text",
                "text": TEST_PROMPT,
                "text_elements": []
            })];

            let thread_params = codex_thread_start_params(&request);
            let turn_params = codex_turn_start_params(&request, "thread_fake", input);

            assert_eq!(thread_params["reasoningEffort"], json!(expected_effort));
            assert_eq!(turn_params["reasoningEffort"], json!(expected_effort));
        }
    }

    #[test]
    fn codex_app_server_turn_keeps_process_cwd_separate_from_writable_root() {
        let (_temp, workspace_root) = temp_utf8_dir();
        let process_cwd = workspace_root.join("nested");
        fs::create_dir_all(&process_cwd).unwrap();
        let mut request = harness_request_for_command_contract(
            process_cwd.clone(),
            Some(HarnessRole::WorkflowImplement),
            HarnessOptions {
                codex_sandbox: Some(CodexSandboxMode::WorkspaceWrite),
                ..HarnessOptions::default()
            },
            PermissionPosture::WorkspaceWrite,
            StepArtifactFormat::Json,
        );
        request.execution.workspace.workspace_writable_root = Some(workspace_root.clone());
        let input = vec![json!({
            "type": "text",
            "text": TEST_PROMPT,
            "text_elements": []
        })];

        let turn_params = codex_turn_start_params(&request, "thread_fake", input);

        assert_eq!(turn_params["cwd"], json!(process_cwd.as_str()));
        assert_eq!(
            turn_params["sandboxPolicy"]["writableRoots"],
            json!([workspace_root.as_str()])
        );
    }

    #[test]
    fn codex_app_server_turn_input_includes_local_images_after_text() {
        let (_temp, cwd) = temp_utf8_dir();
        let image_path = cwd.join("screenshot.png");
        let mut request = harness_request_for_command_contract(
            cwd,
            None,
            HarnessOptions::default(),
            PermissionPosture::ReadOnly,
            StepArtifactFormat::Markdown,
        );
        request.image_attachments = vec![HarnessImageAttachment {
            name: "screenshot.png".to_owned(),
            path: image_path.clone(),
            mime_type: "image/png".to_owned(),
            width: 640,
            height: 480,
            size_bytes: 12_345,
        }];

        let input = codex_turn_input(&request).unwrap();

        assert_eq!(
            input,
            vec![
                json!({
                    "type": "text",
                    "text": TEST_PROMPT,
                    "text_elements": []
                }),
                json!({
                    "type": "localImage",
                    "path": image_path.as_str(),
                    "detail": null
                })
            ]
        );
    }

    #[test]
    fn codex_app_server_turn_input_uses_pinned_skill_source_over_cwd_shadow() {
        let (_temp, root) = temp_utf8_dir();
        let pinned_file = root.join("original/.agents/skills/source-skill/SKILL.md");
        let shadow_file = root.join("work/.agents/skills/source-skill/SKILL.md");
        fs::create_dir_all(pinned_file.parent().unwrap()).unwrap();
        fs::create_dir_all(shadow_file.parent().unwrap()).unwrap();
        fs::write(&pinned_file, "---\nname: source-skill\n---\noriginal\n").unwrap();
        fs::write(&shadow_file, "---\nname: source-skill\n---\nshadow\n").unwrap();
        let pin =
            PinnedSkillSource::from_skill_file("source-skill".to_owned(), &pinned_file).unwrap();
        let mut request = harness_request_for_command_contract(
            root.join("work"),
            None,
            HarnessOptions::default(),
            PermissionPosture::ReadOnly,
            StepArtifactFormat::Markdown,
        );
        request.skill = Some("source-skill".to_owned());
        request.skill_source = Some(pin.clone());

        let input = codex_turn_input(&request).unwrap();

        assert_eq!(
            input[0],
            json!({
                "type": "skill",
                "name": "source-skill",
                "path": pin.path.as_str()
            })
        );
    }

    #[test]
    fn codex_app_server_turn_input_errors_when_skill_has_no_pinned_source() {
        let (_temp, cwd) = temp_utf8_dir();
        let mut request = harness_request_for_command_contract(
            cwd,
            None,
            HarnessOptions::default(),
            PermissionPosture::ReadOnly,
            StepArtifactFormat::Markdown,
        );
        request.skill = Some("source-skill".to_owned());

        let error = codex_turn_input(&request).unwrap_err().to_string();

        assert!(error.contains("selected skill 'source-skill' has no pinned source"));
    }

    #[test]
    fn codex_app_server_turn_input_errors_when_pinned_skill_hash_changed() {
        let (_temp, root) = temp_utf8_dir();
        let pinned_file = root.join(".agents/skills/source-skill/SKILL.md");
        fs::create_dir_all(pinned_file.parent().unwrap()).unwrap();
        fs::write(&pinned_file, "---\nname: source-skill\n---\noriginal\n").unwrap();
        let pin =
            PinnedSkillSource::from_skill_file("source-skill".to_owned(), &pinned_file).unwrap();
        fs::write(&pinned_file, "---\nname: source-skill\n---\nchanged\n").unwrap();
        let mut request = harness_request_for_command_contract(
            root,
            None,
            HarnessOptions::default(),
            PermissionPosture::ReadOnly,
            StepArtifactFormat::Markdown,
        );
        request.skill = Some("source-skill".to_owned());
        request.skill_source = Some(pin);

        let error = format!("{:#}", codex_turn_input(&request).unwrap_err());

        assert!(error.contains("pinned skill source"));
        assert!(error.contains("changed"));
    }

    #[test]
    fn non_codex_image_attachment_prompt_lists_retained_paths() {
        let attachment = HarnessImageAttachment {
            name: "diagram.png".to_owned(),
            path: Utf8PathBuf::from("C:/work/run/attachments/image-01.png"),
            mime_type: "image/png".to_owned(),
            width: 320,
            height: 240,
            size_bytes: 2_048,
        };

        let prompt = prompt_with_image_attachments("Inspect this.".to_owned(), &[attachment]);

        assert!(prompt.contains("Inspect this.\n\nAttached images:"));
        assert!(prompt.contains("diagram.png (320x240, 2.0 KB):"));
        assert!(prompt.contains("C:/work/run/attachments/image-01.png"));
    }

    #[test]
    fn codex_app_server_other_user_input_uses_tui_custom_answer_label() {
        let options = codex_user_question_options(&json!({
            "options": [
                {
                    "label": "Use default",
                    "description": "Use the generated default."
                }
            ],
            "isOther": true
        }));

        assert_eq!(options.len(), 2);
        assert_eq!(options[1].label, "None of the above");
        assert_eq!(
            options[1].description,
            "Provide the answer in notes or type it in the CLI."
        );
    }

    #[test]
    fn codex_app_server_user_input_question_carries_kind() {
        let question = codex_harness_user_question(&json!({
            "questions": [{
                "id": "q1",
                "header": "Question 1/1",
                "question": "For staged rows, choose how to proceed.",
                "options": []
            }]
        }))
        .unwrap();

        assert_eq!(question.kind, HarnessQuestionKind::CodexAppServerUserInput);
        assert_eq!(
            question.question,
            "Question 1/1\nFor staged rows, choose how to proceed."
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn real_adapters_record_default_command_contracts() {
        let shim = HarnessCliShim::new(ShimMode::SuccessJson);
        let cwd = workdir(&shim);
        let codex = CodexAdapter;
        let claude = ClaudeAdapter;
        let open_code = OpenCodeAdapter;

        let response = execute_adapter(
            &codex,
            HarnessKind::Codex,
            &cwd,
            HarnessOptions::default(),
            StepMode::ReadOnly,
            PermissionPosture::ReadOnly,
            Duration::from_secs(5),
        )
        .await
        .unwrap_or_else(|error| panic!("{error:#}; records={:?}", shim.records()));
        assert_eq!(
            response.output,
            Some(HarnessOutput::Json(json!({"harness": "codex", "ok": true})))
        );

        let response = execute_adapter(
            &claude,
            HarnessKind::Claude,
            &cwd,
            HarnessOptions::default(),
            StepMode::ReadOnly,
            PermissionPosture::ReadOnly,
            Duration::from_secs(5),
        )
        .await
        .unwrap_or_else(|error| panic!("{error:#}; records={:?}", shim.records()));
        assert_eq!(response.usage.tokens_read, 10);
        assert_eq!(response.request_usage.len(), 1);
        assert_eq!(
            response.output,
            Some(HarnessOutput::Json(
                json!({"harness": "claude", "ok": true})
            ))
        );

        let response = execute_adapter_with_role(
            &open_code,
            HarnessKind::OpenCode,
            Some(HarnessRole::Git),
            &cwd,
            HarnessOptions::default(),
            StepMode::ReadOnly,
            PermissionPosture::ReadOnly,
            Duration::from_secs(5),
        )
        .await
        .unwrap();
        assert_eq!(
            response.output,
            Some(HarnessOutput::Json(
                json!({"harness": "opencode", "ok": true})
            ))
        );

        let cwd_arg = cwd.as_str().to_owned();
        let records = shim.records();
        assert_eq!(records.len(), 3);
        assert_eq!(
            records
                .iter()
                .map(|record| record.harness.as_str())
                .collect::<Vec<_>>(),
            ["codex", "claude", "opencode"]
        );
        assert_codex_app_server_record(&records[0], &cwd);
        assert_record(
            &records[1],
            "claude",
            &cwd,
            arg_vec(&[
                "-p",
                TEST_PROMPT,
                "--output-format",
                "json",
                "--json-schema",
                "{}",
            ]),
        );
        let open_code_prompt = expected_opencode_json_prompt(&cwd, TEST_PROMPT);
        assert_record(
            &records[2],
            "opencode",
            &cwd,
            arg_vec(&[
                "run",
                "--format",
                "json",
                "--dir",
                &cwd_arg,
                &open_code_prompt,
            ]),
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn real_adapters_translate_skill_prompts_before_schema_wrapping() {
        let shim = HarnessCliShim::new(ShimMode::SuccessJson);
        let cwd = workdir(&shim);
        fs::create_dir_all(cwd.join(".agents/skills/grill-me")).unwrap();
        fs::write(cwd.join(".agents/skills/grill-me/SKILL.md"), "grill").unwrap();
        let codex = CodexAdapter;
        let claude = ClaudeAdapter;
        let open_code = OpenCodeAdapter;

        execute_adapter_with_format(
            &codex,
            HarnessKind::Codex,
            None,
            &cwd,
            HarnessOptions::default(),
            StepMode::ReadOnly,
            PermissionPosture::ReadOnly,
            Duration::from_secs(5),
            Some("grill-me".to_owned()),
            StepArtifactFormat::Json,
        )
        .await
        .unwrap();
        execute_adapter_with_format(
            &claude,
            HarnessKind::Claude,
            None,
            &cwd,
            HarnessOptions::default(),
            StepMode::ReadOnly,
            PermissionPosture::ReadOnly,
            Duration::from_secs(5),
            Some("grill-me".to_owned()),
            StepArtifactFormat::Json,
        )
        .await
        .unwrap();
        execute_adapter_with_format(
            &open_code,
            HarnessKind::OpenCode,
            Some(HarnessRole::Git),
            &cwd,
            HarnessOptions::default(),
            StepMode::ReadOnly,
            PermissionPosture::ReadOnly,
            Duration::from_secs(5),
            Some("grill-me".to_owned()),
            StepArtifactFormat::Json,
        )
        .await
        .unwrap();

        let records = shim.records();
        assert_codex_app_server_record(&records[0], &cwd);
        assert_eq!(records[1].args[1], "/grill-me test prompt");
        let open_code_prompt = expected_opencode_json_prompt(&cwd, "/grill-me test prompt");
        assert!(records[2].args.contains(&open_code_prompt));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn real_adapters_record_override_command_contracts() {
        let shim = HarnessCliShim::new(ShimMode::SuccessJson);
        let cwd = workdir(&shim);
        let codex = CodexAdapter;
        let claude = ClaudeAdapter;
        let open_code = OpenCodeAdapter;

        let codex_response = execute_adapter(
            &codex,
            HarnessKind::Codex,
            &cwd,
            HarnessOptions {
                model: Some("codex-model".into()),
                effort: Some("medium".into()),
                codex_service_tier: None,
                codex_sandbox: Some(CodexSandboxMode::DangerFullAccess),
                approval_policy: None,
            },
            StepMode::Mutating,
            PermissionPosture::WorkspaceWrite,
            Duration::from_secs(5),
        )
        .await
        .unwrap();
        let codex_actual = codex_response.actual_invocation.unwrap();
        assert_eq!(codex_actual.effort.as_deref(), Some("medium"));

        execute_adapter(
            &claude,
            HarnessKind::Claude,
            &cwd,
            HarnessOptions {
                model: Some("claude-model".into()),
                effort: Some("max".into()),
                codex_service_tier: None,
                codex_sandbox: None,
                approval_policy: None,
            },
            StepMode::ReadOnly,
            PermissionPosture::ReadOnly,
            Duration::from_secs(5),
        )
        .await
        .unwrap();

        execute_adapter_with_role(
            &open_code,
            HarnessKind::OpenCode,
            Some(HarnessRole::Git),
            &cwd,
            HarnessOptions {
                model: Some("opencode-model".into()),
                effort: Some("review".into()),
                codex_service_tier: None,
                codex_sandbox: None,
                approval_policy: None,
            },
            StepMode::ReadOnly,
            PermissionPosture::ReadOnly,
            Duration::from_secs(5),
        )
        .await
        .unwrap();

        let cwd_arg = cwd.as_str().to_owned();
        let records = shim.records();
        assert_eq!(records.len(), 3);
        assert_codex_app_server_record(&records[0], &cwd);
        assert_record(
            &records[1],
            "claude",
            &cwd,
            arg_vec(&[
                "-p",
                TEST_PROMPT,
                "--model",
                "claude-model",
                "--effort",
                "max",
                "--output-format",
                "json",
                "--json-schema",
                "{}",
            ]),
        );
        let open_code_prompt = expected_opencode_json_prompt(&cwd, TEST_PROMPT);
        assert_record(
            &records[2],
            "opencode",
            &cwd,
            arg_vec(&[
                "run",
                "--format",
                "json",
                "--dir",
                &cwd_arg,
                "--model",
                "opencode-model",
                "--variant",
                "review",
                &open_code_prompt,
            ]),
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn real_adapters_record_role_specific_command_contracts() {
        let shim = HarnessCliShim::new(ShimMode::SuccessJson);
        let cwd = workdir(&shim);
        fs::create_dir_all(cwd.join(".opencode/commands")).unwrap();
        fs::write(cwd.join(".opencode/commands/review.md"), "review").unwrap();
        let codex = CodexAdapter;
        let claude = ClaudeAdapter;
        let open_code = OpenCodeAdapter;

        execute_adapter_with_role(
            &claude,
            HarnessKind::Claude,
            Some(HarnessRole::WorkflowPlan),
            &cwd,
            HarnessOptions::default(),
            StepMode::ReadOnly,
            PermissionPosture::ReadOnly,
            Duration::from_secs(5),
        )
        .await
        .unwrap();

        execute_adapter_with_role(
            &codex,
            HarnessKind::Codex,
            Some(HarnessRole::WorkflowReview),
            &cwd,
            HarnessOptions::default(),
            StepMode::ReadOnly,
            PermissionPosture::ReadOnly,
            Duration::from_secs(5),
        )
        .await
        .unwrap();

        execute_adapter_with_role(
            &open_code,
            HarnessKind::OpenCode,
            Some(HarnessRole::WorkflowPlan),
            &cwd,
            HarnessOptions::default(),
            StepMode::ReadOnly,
            PermissionPosture::ReadOnly,
            Duration::from_secs(5),
        )
        .await
        .unwrap();

        execute_adapter_with_role(
            &open_code,
            HarnessKind::OpenCode,
            Some(HarnessRole::WorkflowReview),
            &cwd,
            HarnessOptions::default(),
            StepMode::ReadOnly,
            PermissionPosture::ReadOnly,
            Duration::from_secs(5),
        )
        .await
        .unwrap();

        let cwd_arg = cwd.as_str().to_owned();
        let open_code_prompt = expected_opencode_json_prompt(&cwd, TEST_PROMPT);
        let records = shim.records();
        assert_eq!(records.len(), 4);
        assert_record(
            &records[0],
            "claude",
            &cwd,
            arg_vec(&[
                "-p",
                TEST_PROMPT,
                "--permission-mode",
                "plan",
                "--output-format",
                "json",
                "--json-schema",
                "{}",
            ]),
        );
        assert_codex_app_server_record(&records[1], &cwd);
        assert_record(
            &records[2],
            "opencode",
            &cwd,
            arg_vec(&[
                "run",
                "--agent",
                "plan",
                "--format",
                "json",
                "--dir",
                &cwd_arg,
                &open_code_prompt,
            ]),
        );
        assert_record(
            &records[3],
            "opencode",
            &cwd,
            arg_vec(&[
                "run",
                "--command",
                "review",
                "--agent",
                "plan",
                "--format",
                "json",
                "--dir",
                &cwd_arg,
                &open_code_prompt,
            ]),
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn native_workflow_plan_markdown_uses_harness_output() {
        let shim = HarnessCliShim::new(ShimMode::SuccessText);
        let cwd = workdir(&shim);
        let claude = ClaudeAdapter;
        let open_code = OpenCodeAdapter;

        let claude_response = execute_adapter_with_format(
            &claude,
            HarnessKind::Claude,
            Some(HarnessRole::WorkflowPlan),
            &cwd,
            HarnessOptions::default(),
            StepMode::ReadOnly,
            PermissionPosture::ReadOnly,
            Duration::from_secs(5),
            None,
            StepArtifactFormat::Markdown,
        )
        .await
        .unwrap();
        assert_eq!(claude_response.usage.tokens_written, 3);
        assert_eq!(claude_response.request_usage.len(), 1);
        assert_eq!(
            claude_response
                .output
                .as_ref()
                .and_then(HarnessOutput::markdown),
            Some("markdown output from claude")
        );

        let open_code_response = execute_adapter_with_format(
            &open_code,
            HarnessKind::OpenCode,
            Some(HarnessRole::WorkflowPlan),
            &cwd,
            HarnessOptions::default(),
            StepMode::ReadOnly,
            PermissionPosture::ReadOnly,
            Duration::from_secs(5),
            None,
            StepArtifactFormat::Markdown,
        )
        .await
        .unwrap();
        assert_eq!(
            open_code_response
                .output
                .as_ref()
                .and_then(HarnessOutput::markdown),
            Some("markdown output from opencode")
        );

        let cwd_arg = cwd.as_str().to_owned();
        let records = shim.records();
        assert_eq!(records.len(), 2);
        assert_record(
            &records[0],
            "claude",
            &cwd,
            arg_vec(&["-p", TEST_PROMPT, "--permission-mode", "plan"]),
        );
        assert_record(
            &records[1],
            "opencode",
            &cwd,
            arg_vec(&["run", "--agent", "plan", "--dir", &cwd_arg, TEST_PROMPT]),
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn opencode_workflow_review_requires_review_command_file() {
        let shim = HarnessCliShim::new(ShimMode::SuccessJson);
        let cwd = workdir(&shim);
        let open_code = OpenCodeAdapter;

        let error = execute_adapter_with_role(
            &open_code,
            HarnessKind::OpenCode,
            Some(HarnessRole::WorkflowReview),
            &cwd,
            HarnessOptions::default(),
            StepMode::ReadOnly,
            PermissionPosture::ReadOnly,
            Duration::from_secs(5),
        )
        .await
        .unwrap_err();

        let message = format!("{error:#}");
        assert!(message.contains("OpenCode workflow review requires"));
        assert!(message.contains(".opencode/commands/review.md"));
        assert!(shim.records().is_empty());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn codex_workflow_plan_uses_app_server() {
        let shim = HarnessCliShim::new(ShimMode::SuccessJson);
        let cwd = workdir(&shim);
        let codex = CodexAdapter;

        let response = execute_adapter_with_role(
            &codex,
            HarnessKind::Codex,
            Some(HarnessRole::WorkflowPlan),
            &cwd,
            HarnessOptions {
                model: Some("codex-model".into()),
                effort: Some("high".into()),
                codex_service_tier: None,
                codex_sandbox: None,
                approval_policy: None,
            },
            StepMode::ReadOnly,
            PermissionPosture::ReadOnly,
            Duration::from_secs(5),
        )
        .await
        .unwrap();

        assert_eq!(
            response.output,
            Some(HarnessOutput::Json(json!({"harness": "codex", "ok": true})))
        );
        let actual = response.actual_invocation.unwrap();
        assert_eq!(actual.thread_id.as_deref(), Some("thread_fake"));
        assert_eq!(actual.turn_id.as_deref(), Some("turn_fake_1"));
        assert_eq!(actual.model.as_deref(), Some("shim-codex"));
        assert_eq!(actual.effort.as_deref(), Some("high"));
        assert_eq!(actual.provider.as_deref(), Some("openai"));
        let records = shim.records();
        assert_eq!(records.len(), 1);
        assert_codex_app_server_record(&records[0], &cwd);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn codex_app_server_context_compaction_emits_one_semantic_notice() {
        let shim = HarnessCliShim::new(ShimMode::CodexAppContextCompaction);
        let cwd = workdir(&shim);
        let codex = CodexAdapter;
        let (event_sender, mut event_receiver) = mpsc::unbounded_channel();

        let response = codex
            .execute(HarnessRequest {
                harness: HarnessKind::Codex,
                harness_role: Some(HarnessRole::WorkflowReview),
                step_id: "review".into(),
                skill: None,
                skill_source: None,
                prompt: TEST_PROMPT.into(),
                image_attachments: Vec::new(),
                cwd,
                output_schema: json!({}),
                output_format: StepArtifactFormat::Json,
                timeout: Duration::from_secs(5),
                mode: StepMode::ReadOnly,
                permission: PermissionPosture::ReadOnly,
                options: HarnessOptions::default(),
                execution: HarnessExecution::new(
                    HarnessExecutionControl::default(),
                    HarnessExecutionOutput::new(Some(event_sender), None, None, None),
                    HarnessExecutionTerminal::default(),
                    HarnessExecutionWorkspace::default(),
                ),
            })
            .await
            .unwrap();

        assert_eq!(
            response.output,
            Some(HarnessOutput::Json(json!({"harness": "codex", "ok": true})))
        );
        assert_eq!(response.usage.context_window_compactions, 1);
        assert!(!response.stdout.contains("Context compacted"));
        assert!(!response.stderr.contains("Context compacted"));

        let mut notice_count = 0;
        let mut raw_stream = String::new();
        while let Ok(event) = event_receiver.try_recv() {
            match event {
                HarnessStreamEvent::SemanticTranscript { event, .. }
                    if is_context_compaction_notice(&event) =>
                {
                    notice_count += 1;
                }
                HarnessStreamEvent::Stdout { chunk, .. }
                | HarnessStreamEvent::Stderr { chunk, .. } => raw_stream.push_str(&chunk),
                _ => {}
            }
        }

        assert_eq!(notice_count, 1);
        assert!(!raw_stream.contains("Context compacted"), "{raw_stream}");
    }

    #[test]
    fn codex_headless_pty_command_is_retired() {
        let shim = HarnessCliShim::new(ShimMode::SuccessJson);
        let cwd = workdir(&shim);
        let request = harness_request_for_command_contract(
            cwd.clone(),
            Some(HarnessRole::WorkflowPlan),
            HarnessOptions::default(),
            PermissionPosture::WorkspaceWrite,
            StepArtifactFormat::Json,
        );
        let error = headless_command(&request).unwrap_err();
        assert!(format!("{error:#}").contains("replaced by codex app-server --stdio"));
    }
    #[test]
    fn headless_prompt_and_quit_sequence_are_explicit() {
        let prompt = headless_prompt(TEST_PROMPT, &json!({"type": "object"})).unwrap();

        assert!(prompt.contains(TEST_PROMPT));
        assert!(prompt.contains("Respond with exactly one compact JSON object"));
        assert!(prompt.contains(HEADLESS_RESPONSE_MARKER));
        assert_eq!(HEADLESS_QUIT_KEYS, b"/quit\r\x04");
    }

    #[test]
    fn headless_markdown_prompt_and_extractor_use_explicit_markers() {
        let prompt = headless_prompt_for_format(
            TEST_PROMPT,
            &json!({"type": "object"}),
            StepArtifactFormat::Markdown,
        )
        .unwrap();

        assert!(prompt.contains(TEST_PROMPT));
        assert!(prompt.contains(HEADLESS_MARKDOWN_BEGIN_MARKER));
        assert!(prompt.contains(HEADLESS_MARKDOWN_END_MARKER));
        assert!(!prompt.contains("<markdown>"));
        assert_eq!(find_headless_markdown(prompt.as_bytes()), None);

        let echoed_then_output = format!(
            "{prompt}\n\x1b[32mready\x1b[0m\n{HEADLESS_MARKDOWN_BEGIN_MARKER}\n# Plan\n\nDo it.\n{HEADLESS_MARKDOWN_END_MARKER}\n"
        );
        assert_eq!(
            find_headless_markdown(echoed_then_output.as_bytes()).as_deref(),
            Some("# Plan\n\nDo it.")
        );

        let output = format!(
            "\x1b[32mready\x1b[0m\n{HEADLESS_MARKDOWN_BEGIN_MARKER}\n# Plan\n\nDo it.\n{HEADLESS_MARKDOWN_END_MARKER}\n"
        );
        assert_eq!(
            find_headless_markdown(output.as_bytes()).as_deref(),
            Some("# Plan\n\nDo it.")
        );
    }

    #[test]
    fn antigravity_headless_args_map_models_and_permission_flags() {
        let (_temp, cwd) = temp_utf8_dir();
        let mut request = harness_request_for_command_contract(
            cwd,
            Some(HarnessRole::WorkflowPlan),
            HarnessOptions {
                model: Some("Gemini 3.5 Flash".to_owned()),
                effort: Some("High".to_owned()),
                codex_service_tier: None,
                codex_sandbox: None,
                approval_policy: Some(ApprovalPolicy::AskUser),
            },
            PermissionPosture::ReadOnly,
            StepArtifactFormat::Json,
        );
        request.harness = HarnessKind::Antigravity;

        assert_eq!(
            antigravity_headless_args(&request),
            ["--model", "Gemini 3.5 Flash (High)", "--sandbox"]
        );

        request.permission = PermissionPosture::WorkspaceWrite;
        assert_eq!(
            antigravity_headless_args(&request),
            ["--model", "Gemini 3.5 Flash (High)"]
        );

        request.options.approval_policy = Some(ApprovalPolicy::FullAccess);
        assert_eq!(
            antigravity_headless_args(&request),
            [
                "--model",
                "Gemini 3.5 Flash (High)",
                "--dangerously-skip-permissions"
            ]
        );
    }

    #[test]
    fn antigravity_headless_prompt_detection_covers_trust_and_auth() {
        assert_eq!(
            detect_antigravity_headless_prompt(
                "\x1b[33mAccessing workspace:\x1b[0m\nDo you trust the contents of this project?"
            ),
            Some(AntigravityHeadlessPrompt::WorkspaceTrust)
        );
        assert_eq!(
            detect_antigravity_headless_prompt(
                "Welcome to the Antigravity CLI. You are currently not signed in."
            ),
            Some(AntigravityHeadlessPrompt::SignInRequired)
        );
        assert_eq!(detect_antigravity_headless_prompt("ready"), None);
    }

    #[test]
    fn antigravity_trust_prompt_uses_live_answer_dialog() {
        let (_temp, cwd) = temp_utf8_dir();
        let mut request = harness_request_for_command_contract(
            cwd,
            Some(HarnessRole::LegacyTriage),
            HarnessOptions::default(),
            PermissionPosture::ReadOnly,
            StepArtifactFormat::Markdown,
        );
        request.harness = HarnessKind::Antigravity;
        request.step_id = "ask".to_owned();
        let (event_tx, mut event_rx) = mpsc::unbounded_channel();
        let (answer_tx, answer_rx) = std::sync::mpsc::channel();
        answer_tx
            .send(HarnessLiveAnswer {
                selected_index: 0,
                answer: json!("Yes, I trust this folder"),
                notes: None,
            })
            .unwrap();
        request.execution = HarnessExecution::new(
            HarnessExecutionControl::with_live_answers(
                CancellationToken::new(),
                0,
                HarnessExecutionControl::live_answer_receiver(answer_rx),
            ),
            HarnessExecutionOutput::new(Some(event_tx), None, None, None),
            HarnessExecutionTerminal::default(),
            HarnessExecutionWorkspace::default(),
        );

        let mut state = AntigravityPromptState::default();
        let mut writer = Vec::new();
        let handled = state
            .handle_output(
                &request,
                b"Do you trust the contents of this project?",
                &mut writer,
                None,
            )
            .unwrap();

        assert_eq!(handled, AntigravityPromptAction::Handled);
        assert_eq!(writer, b"\r");
        let event = event_rx.try_recv().unwrap();
        let HarnessStreamEvent::UserQuestion {
            step_id,
            user_question,
        } = event
        else {
            panic!("expected user question event");
        };
        assert_eq!(step_id, "ask");
        assert!(
            user_question
                .question
                .contains("Antigravity CLI is asking whether to trust")
        );
        assert_eq!(
            user_question.kind,
            HarnessQuestionKind::AntigravityWorkspaceTrust
        );
        assert_eq!(user_question.options[0].label, "Yes, I trust this folder");
        assert!(user_question.options[0].recommended);
        assert_eq!(user_question.options[1].label, "No, exit");
    }

    #[test]
    fn antigravity_trust_prompt_without_live_answer_fails_with_guidance() {
        let (_temp, cwd) = temp_utf8_dir();
        let mut request = harness_request_for_command_contract(
            cwd,
            Some(HarnessRole::LegacyTriage),
            HarnessOptions::default(),
            PermissionPosture::ReadOnly,
            StepArtifactFormat::Markdown,
        );
        request.harness = HarnessKind::Antigravity;
        let mut state = AntigravityPromptState::default();
        let mut writer = Vec::new();

        let error = state
            .handle_output(
                &request,
                b"Do you trust the contents of this project?",
                &mut writer,
                None,
            )
            .unwrap_err();

        assert!(
            format!("{error:#}").contains("not connected to a live answer dialog"),
            "{error:#}"
        );
        assert!(writer.is_empty());
    }

    #[test]
    fn headless_terminal_query_handler_answers_standalone_cursor_query() {
        let (visible, responses) = handle_terminal_query_chunks(&[&b"\x1b[6n"[..]]);

        assert!(visible.is_empty());
        assert_eq!(responses, b"\x1b[1;1R");
    }

    #[test]
    fn headless_terminal_query_handler_strips_embedded_cursor_query() {
        let (visible, responses) = handle_terminal_query_chunks(&[&b"before \x1b[6nafter"[..]]);

        assert_eq!(visible, b"before after");
        assert_eq!(responses, b"\x1b[1;1R");
    }

    #[test]
    fn headless_terminal_query_handler_answers_repeated_cursor_queries() {
        let (visible, responses) = handle_terminal_query_chunks(&[&b"\x1b[6n\x1b[6ntext"[..]]);

        assert_eq!(visible, b"text");
        assert_eq!(responses, b"\x1b[1;1R\x1b[1;1R");
    }

    #[test]
    fn headless_terminal_query_handler_answers_split_cursor_query() {
        let (visible, responses) =
            handle_terminal_query_chunks(&[&b"before \x1b["[..], &b"6"[..], &b"nafter"[..]]);

        assert_eq!(visible, b"before after");
        assert_eq!(responses, b"\x1b[1;1R");
    }

    #[test]
    fn headless_terminal_query_handler_preserves_false_prefix() {
        let (visible, responses) = handle_terminal_query_chunks(&[&b"before \x1b[6xafter"[..]]);

        assert_eq!(visible, b"before \x1b[6xafter");
        assert!(responses.is_empty());
    }

    #[test]
    fn plain_text_normalizer_strips_osc_bel_title_sequence() {
        let normalized =
            normalize_plain_text("\x1b]0;C:\\Program Files\\nodejs\\node.exe\x07Ready\n");

        assert_eq!(normalized, "Ready\n");
    }

    #[test]
    fn plain_text_normalizer_strips_osc_st_title_sequence() {
        let normalized = normalize_plain_text("\x1b]0;Forgra\x1b\\Ready\n");

        assert_eq!(normalized, "Ready\n");
    }

    #[test]
    fn plain_text_normalizer_preserves_caret_escaped_csi_cursor_motion() {
        let normalized = normalize_plain_text("first^[[2K^[[1Esecond");

        assert_eq!(normalized, "first\nsecond");
    }

    #[test]
    fn plain_text_normalizer_strips_dcs_st_sequence() {
        let normalized = normalize_plain_text("before\x1bPpayload\x1b\\after");

        assert_eq!(normalized, "beforeafter");
    }

    #[test]
    fn headless_terminal_replay_compacts_cursor_redraw_noise() {
        let text = replay_headless_terminal_text(
            HarnessTerminalSize { rows: 4, cols: 40 },
            b"Ready\nspinki\rDone\x1b[K\n",
        );

        assert!(text.contains("Ready"));
        assert!(text.contains("Done"));
        assert!(!text.contains("spinki"));
        assert!(!text.contains('\x1b'));
    }

    #[test]
    fn headless_pty_streams_raw_transcript_chunks_without_touching_stdout_log() {
        let (_temp, cwd) = temp_utf8_dir();
        let stdout_path = cwd.join("stdout.log");
        let transcript_path = cwd.join("transcript.log");
        let request = HarnessRequest {
            harness: HarnessKind::Codex,
            harness_role: Some(HarnessRole::WorkflowReview),
            step_id: "review".into(),
            skill: None,
            skill_source: None,
            prompt: TEST_PROMPT.into(),
            image_attachments: Vec::new(),
            cwd: cwd.clone(),
            output_schema: json!({}),
            output_format: StepArtifactFormat::Json,
            timeout: Duration::from_secs(1),
            mode: StepMode::ReadOnly,
            permission: PermissionPosture::ReadOnly,
            options: HarnessOptions::default(),
            execution: HarnessExecution::new(
                HarnessExecutionControl::default(),
                HarnessExecutionOutput::new(
                    None,
                    Some(stdout_path.clone()),
                    None,
                    Some(transcript_path.clone()),
                ),
                HarnessExecutionTerminal::default(),
                HarnessExecutionWorkspace::default(),
            ),
        };

        emit_headless_chunk(&request, b"\x1b]0;C:\\Program Files\\nodejs\\node.exe").unwrap();
        emit_headless_chunk(&request, b"\x07Ready\nspinki\rDone\x1b[K\n").unwrap();

        let raw_stdout = fs::read_to_string(stdout_path).unwrap();
        assert!(raw_stdout.contains("0;C:\\Program Files\\nodejs\\node.exe"));
        let raw = b"\x1b]0;C:\\Program Files\\nodejs\\node.exe\x07Ready\nspinki\rDone\x1b[K\n";

        let transcript = fs::read_to_string(transcript_path).unwrap();
        assert_eq!(transcript.as_bytes(), raw);
        assert!(transcript.contains("Ready"));
        assert!(transcript.contains("Done"));
        assert!(transcript.contains("0;"));
        assert!(transcript.contains("node.exe"));
        assert!(transcript.contains("spinki"));
    }
    #[test]
    fn backend_resolver_covers_full_current_role_matrix() {
        let all_roles = [
            None,
            Some(HarnessRole::Git),
            Some(HarnessRole::ConflictResolution),
            Some(HarnessRole::LegacyTriage),
            Some(HarnessRole::WorkflowAsk),
            Some(HarnessRole::WorkflowPlan),
            Some(HarnessRole::WorkflowImplement),
            Some(HarnessRole::WorkflowReview),
        ];
        let assert_backend =
            |harness: HarnessKind, role: Option<HarnessRole>, expected: ResolvedHarnessBackend| {
                assert_eq!(
                    resolve_harness_backend(harness, role).unwrap(),
                    expected,
                    "{harness:?} {role:?}"
                );
            };
        let assert_unsupported = |harness: HarnessKind, role: Option<HarnessRole>| {
            let error = resolve_harness_backend(harness, role).unwrap_err();
            assert!(
                format!("{error:#}").contains("does not support"),
                "{harness:?} {role:?}: {error:#}"
            );
        };

        for role in all_roles {
            assert_unsupported(HarnessKind::Codex, role);
        }

        for (role, expected) in [
            (None, ResolvedHarnessBackend::NativeCli),
            (Some(HarnessRole::Git), ResolvedHarnessBackend::NativeCli),
            (
                Some(HarnessRole::ConflictResolution),
                ResolvedHarnessBackend::NativeCli,
            ),
            (
                Some(HarnessRole::LegacyTriage),
                ResolvedHarnessBackend::NativeCli,
            ),
            (
                Some(HarnessRole::WorkflowAsk),
                ResolvedHarnessBackend::NativeCli,
            ),
            (
                Some(HarnessRole::WorkflowPlan),
                ResolvedHarnessBackend::NativeCli,
            ),
            (
                Some(HarnessRole::WorkflowImplement),
                ResolvedHarnessBackend::NativeCli,
            ),
            (
                Some(HarnessRole::WorkflowReview),
                ResolvedHarnessBackend::HeadlessPty,
            ),
        ] {
            assert_backend(HarnessKind::Claude, role, expected);
        }

        for role in all_roles {
            assert_backend(
                HarnessKind::Antigravity,
                role,
                ResolvedHarnessBackend::HeadlessPty,
            );
        }

        for (role, expected) in [
            (None, Some(ResolvedHarnessBackend::Prompt)),
            (Some(HarnessRole::Git), Some(ResolvedHarnessBackend::Prompt)),
            (Some(HarnessRole::ConflictResolution), None),
            (Some(HarnessRole::LegacyTriage), None),
            (
                Some(HarnessRole::WorkflowAsk),
                Some(ResolvedHarnessBackend::Prompt),
            ),
            (
                Some(HarnessRole::WorkflowPlan),
                Some(ResolvedHarnessBackend::NativeCli),
            ),
            (Some(HarnessRole::WorkflowImplement), None),
            (
                Some(HarnessRole::WorkflowReview),
                Some(ResolvedHarnessBackend::NativeCli),
            ),
        ] {
            if let Some(expected) = expected {
                assert_backend(HarnessKind::OpenCode, role, expected);
            } else {
                assert_unsupported(HarnessKind::OpenCode, role);
            }
        }

        assert_backend(
            HarnessKind::FakeClaude,
            Some(HarnessRole::WorkflowReview),
            ResolvedHarnessBackend::HeadlessPty,
        );
        assert_backend(
            HarnessKind::FakeOpenCode,
            Some(HarnessRole::Git),
            ResolvedHarnessBackend::Prompt,
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn opencode_no_role_uses_prompt_run_without_role_flags() {
        let shim = HarnessCliShim::new(ShimMode::SuccessJson);
        let cwd = workdir(&shim);
        let open_code = OpenCodeAdapter;

        execute_adapter(
            &open_code,
            HarnessKind::OpenCode,
            &cwd,
            HarnessOptions::default(),
            StepMode::ReadOnly,
            PermissionPosture::ReadOnly,
            Duration::from_secs(5),
        )
        .await
        .unwrap();

        let cwd_arg = cwd.as_str().to_owned();
        let records = shim.records();
        let open_code_prompt = expected_opencode_json_prompt(&cwd, TEST_PROMPT);
        assert_eq!(records.len(), 1);
        assert_record(
            &records[0],
            "opencode",
            &cwd,
            arg_vec(&[
                "run",
                "--format",
                "json",
                "--dir",
                &cwd_arg,
                &open_code_prompt,
            ]),
        );
        assert!(!records[0].args.iter().any(|arg| arg == "--agent"));
        assert!(!records[0].args.iter().any(|arg| arg == "--command"));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn opencode_commit_message_auto_uses_prompt_run_without_role_flags() {
        let shim = HarnessCliShim::new(ShimMode::SuccessJson);
        let cwd = workdir(&shim);
        let open_code = OpenCodeAdapter;

        execute_adapter_with_role(
            &open_code,
            HarnessKind::OpenCode,
            Some(HarnessRole::Git),
            &cwd,
            HarnessOptions::default(),
            StepMode::ReadOnly,
            PermissionPosture::ReadOnly,
            Duration::from_secs(5),
        )
        .await
        .unwrap();

        let cwd_arg = cwd.as_str().to_owned();
        let records = shim.records();
        let open_code_prompt = expected_opencode_json_prompt(&cwd, TEST_PROMPT);
        assert_eq!(records.len(), 1);
        assert_record(
            &records[0],
            "opencode",
            &cwd,
            arg_vec(&[
                "run",
                "--format",
                "json",
                "--dir",
                &cwd_arg,
                &open_code_prompt,
            ]),
        );
        assert!(!records[0].args.iter().any(|arg| arg == "--agent"));
        assert!(!records[0].args.iter().any(|arg| arg == "--command"));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn codex_process_pool_reuses_same_directory_process() {
        let shim = HarnessCliShim::new(ShimMode::SuccessJson);
        let cwd = workdir(&shim);
        let pool = CodexProcessPool::new();
        let owner = pool.acquire_owner(&cwd).unwrap();
        let codex = CodexAdapter;

        let mut first = harness_request_for_command_contract(
            cwd.clone(),
            Some(HarnessRole::WorkflowReview),
            HarnessOptions::default(),
            PermissionPosture::ReadOnly,
            StepArtifactFormat::Json,
        );
        first.execution.workspace.codex_process_owner = Some(owner.clone());
        let first = codex.execute(first).await.unwrap();

        let mut second = harness_request_for_command_contract(
            cwd.clone(),
            Some(HarnessRole::WorkflowReview),
            HarnessOptions::default(),
            PermissionPosture::ReadOnly,
            StepArtifactFormat::Json,
        );
        second.execution.workspace.codex_process_owner = Some(owner.clone());
        let second = codex.execute(second).await.unwrap();

        let records = shim.records();
        assert_eq!(records.len(), 1);
        assert_codex_app_server_record(&records[0], &cwd);
        assert!(first.stderr.contains("Codex app-server process spawned"));
        assert!(second.stderr.contains("Codex app-server process reused"));
        let first_actual = first.actual_invocation.unwrap();
        let second_actual = second.actual_invocation.unwrap();
        assert_eq!(
            first_actual.codex_process_key,
            second_actual.codex_process_key
        );
        assert!(first_actual.codex_pool_instance_id.is_some());
        assert_eq!(
            first_actual.codex_pool_instance_id,
            second_actual.codex_pool_instance_id
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn codex_process_pool_uses_distinct_processes_for_distinct_directories() {
        let shim = HarnessCliShim::new(ShimMode::SuccessJson);
        let first_cwd = workdir(&shim);
        let second_cwd = Utf8PathBuf::from_path_buf(shim.path().join("other-work")).unwrap();
        fs::create_dir_all(&second_cwd).unwrap();
        let pool = CodexProcessPool::new();
        let first_owner = pool.acquire_owner(&first_cwd).unwrap();
        let second_owner = pool.acquire_owner(&second_cwd).unwrap();
        let codex = CodexAdapter;

        let mut first = harness_request_for_command_contract(
            first_cwd.clone(),
            Some(HarnessRole::WorkflowReview),
            HarnessOptions::default(),
            PermissionPosture::ReadOnly,
            StepArtifactFormat::Json,
        );
        first.execution.workspace.codex_process_owner = Some(first_owner);
        codex.execute(first).await.unwrap();

        let mut second = harness_request_for_command_contract(
            second_cwd.clone(),
            Some(HarnessRole::WorkflowReview),
            HarnessOptions::default(),
            PermissionPosture::ReadOnly,
            StepArtifactFormat::Json,
        );
        second.execution.workspace.codex_process_owner = Some(second_owner);
        codex.execute(second).await.unwrap();

        let records = shim.records();
        assert_eq!(records.len(), 2);
        assert_codex_app_server_record(&records[0], &first_cwd);
        assert_codex_app_server_record(&records[1], &second_cwd);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn codex_process_pool_borrow_only_probe_releases_created_process() {
        let shim = HarnessCliShim::new(ShimMode::SuccessJson);
        let cwd = workdir(&shim);
        let pool = CodexProcessPool::new();

        {
            let mut client = pool.borrow(&cwd).await.unwrap();
            client.initialize().await.unwrap();
            assert_eq!(pool.stats().live_workers, 1);
            assert_eq!(pool.stats().borrowers, 1);
        }

        assert_eq!(pool.stats().entries, 0);
        assert_eq!(shim.records().len(), 1);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn codex_process_pool_releases_owned_process_before_reacquire() {
        let shim = HarnessCliShim::new(ShimMode::SuccessJson);
        let cwd = workdir(&shim);
        let pool = CodexProcessPool::new();
        let codex = CodexAdapter;

        let owner = pool.acquire_owner(&cwd).unwrap();
        let mut first = harness_request_for_command_contract(
            cwd.clone(),
            Some(HarnessRole::WorkflowReview),
            HarnessOptions::default(),
            PermissionPosture::ReadOnly,
            StepArtifactFormat::Json,
        );
        first.execution.workspace.codex_process_owner = Some(owner.clone());
        let first = codex.execute(first).await.unwrap();
        drop(owner);
        assert_eq!(pool.stats().entries, 0);

        let owner = pool.acquire_owner(&cwd).unwrap();
        let mut second = harness_request_for_command_contract(
            cwd.clone(),
            Some(HarnessRole::WorkflowReview),
            HarnessOptions::default(),
            PermissionPosture::ReadOnly,
            StepArtifactFormat::Json,
        );
        second.execution.workspace.codex_process_owner = Some(owner);
        let second = codex.execute(second).await.unwrap();

        let records = shim.records();
        assert_eq!(records.len(), 2);
        assert!(first.stderr.contains("Codex app-server process spawned"));
        assert!(second.stderr.contains("Codex app-server process spawned"));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn codex_process_owner_shutdown_recreates_process_without_releasing_owner() {
        let shim = HarnessCliShim::new(ShimMode::SuccessJson);
        let cwd = workdir(&shim);
        let pool = CodexProcessPool::new();
        let owner = pool.acquire_owner(&cwd).unwrap();
        let codex = CodexAdapter;

        let mut first = harness_request_for_command_contract(
            cwd.clone(),
            Some(HarnessRole::WorkflowReview),
            HarnessOptions::default(),
            PermissionPosture::ReadOnly,
            StepArtifactFormat::Json,
        );
        first.execution.workspace.codex_process_owner = Some(owner.clone());
        let first = codex.execute(first).await.unwrap();
        assert_eq!(pool.stats().entries, 1);
        assert_eq!(pool.stats().owners, 1);
        assert_eq!(pool.stats().live_workers, 1);

        owner.shutdown_worker().unwrap();
        assert_eq!(pool.stats().entries, 1);
        assert_eq!(pool.stats().owners, 1);
        assert_eq!(pool.stats().live_workers, 0);

        let mut second = harness_request_for_command_contract(
            cwd.clone(),
            Some(HarnessRole::WorkflowReview),
            HarnessOptions::default(),
            PermissionPosture::ReadOnly,
            StepArtifactFormat::Json,
        );
        second.execution.workspace.codex_process_owner = Some(owner);
        let second = codex.execute(second).await.unwrap();

        assert_eq!(shim.records().len(), 2);
        assert!(first.stderr.contains("Codex app-server process spawned"));
        assert!(second.stderr.contains("Codex app-server process spawned"));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn codex_process_pool_evicts_dead_process_without_replay() {
        let shim = HarnessCliShim::new(ShimMode::ExitMidTurn);
        let cwd = workdir(&shim);
        let pool = CodexProcessPool::new();
        let owner = pool.acquire_owner(&cwd).unwrap();
        let codex = CodexAdapter;

        let mut request = harness_request_for_command_contract(
            cwd.clone(),
            Some(HarnessRole::WorkflowReview),
            HarnessOptions::default(),
            PermissionPosture::ReadOnly,
            StepArtifactFormat::Json,
        );
        request.execution.workspace.codex_process_owner = Some(owner.clone());
        let error = codex.execute(request).await.unwrap_err();

        let message = format!("{error:#}");
        assert!(
            message.contains("fake codex exited mid-turn")
                || message.contains("codex app-server exited without a response"),
            "{message}"
        );
        assert_eq!(shim.records().len(), 1);
        assert_eq!(pool.stats().owners, 1);
        assert_eq!(pool.stats().live_workers, 0);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn codex_adapter_uses_app_server() {
        let shim = HarnessCliShim::new(ShimMode::SuccessJson);
        let cwd = workdir(&shim);
        let codex = CodexAdapter;

        execute_adapter_with_role(
            &codex,
            HarnessKind::Codex,
            Some(HarnessRole::WorkflowReview),
            &cwd,
            HarnessOptions::default(),
            StepMode::ReadOnly,
            PermissionPosture::ReadOnly,
            Duration::from_secs(5),
        )
        .await
        .unwrap();

        let records = shim.records();
        assert_eq!(records.len(), 1);
        assert_codex_app_server_record(&records[0], &cwd);
        assert!(!records[0].args.iter().any(|arg| arg == "exec"));
        assert!(!records[0].args.iter().any(|arg| arg == "--output-schema"));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn codex_app_server_extracts_final_text_without_tool_output() {
        let shim = HarnessCliShim::new(ShimMode::NotLoadedMixedOutput);
        let cwd = workdir(&shim);
        let codex = CodexAdapter;

        let response = execute_adapter_with_role(
            &codex,
            HarnessKind::Codex,
            Some(HarnessRole::WorkflowReview),
            &cwd,
            HarnessOptions::default(),
            StepMode::ReadOnly,
            PermissionPosture::ReadOnly,
            Duration::from_secs(5),
        )
        .await
        .unwrap();

        assert_eq!(
            response.output,
            Some(HarnessOutput::Json(json!({"harness": "codex", "ok": true})))
        );
        assert!(response.stdout.contains("tool output before final"));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn codex_app_server_does_not_complete_from_streamed_json_without_turn_completed() {
        let shim = HarnessCliShim::new(ShimMode::StreamedJsonNoTurnCompleted);
        let cwd = workdir(&shim);
        let codex = CodexAdapter;
        let execution = short_idle_execution();
        let idle_notes = execution.idle_recovery_notes_handle();

        let error = codex
            .execute(HarnessRequest {
                harness: HarnessKind::Codex,
                harness_role: Some(HarnessRole::WorkflowReview),
                step_id: "review".into(),
                skill: None,
                skill_source: None,
                prompt: TEST_PROMPT.into(),
                image_attachments: Vec::new(),
                cwd: cwd.clone(),
                output_schema: json!({}),
                output_format: StepArtifactFormat::Json,
                timeout: Duration::from_secs(5),
                mode: StepMode::ReadOnly,
                permission: PermissionPosture::ReadOnly,
                options: HarnessOptions::default(),
                execution,
            })
            .await
            .unwrap_err();

        let message = format!("{error:#}");
        assert!(message.contains("Codex idle stall"), "{message}");
        assert!(
            message.contains("after 1 idle recovery attempt(s)"),
            "{message}"
        );
        assert_eq!(shim.records().len(), 1);
        assert_eq!(idle_notes.snapshot().len(), 1);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn codex_app_server_queues_user_question_without_live_answer_channel() {
        let shim = HarnessCliShim::new(ShimMode::RequestUserInput);
        let cwd = workdir(&shim);
        let codex = CodexAdapter;
        let (event_sender, mut event_receiver) = mpsc::unbounded_channel();

        let response = codex
            .execute(HarnessRequest {
                harness: HarnessKind::Codex,
                harness_role: Some(HarnessRole::WorkflowReview),
                step_id: "review".into(),
                skill: None,
                skill_source: None,
                prompt: TEST_PROMPT.into(),
                image_attachments: Vec::new(),
                cwd: cwd.clone(),
                output_schema: json!({}),
                output_format: StepArtifactFormat::Json,
                timeout: Duration::from_secs(5),
                mode: StepMode::ReadOnly,
                permission: PermissionPosture::ReadOnly,
                options: HarnessOptions::default(),
                execution: execution_with_event_sender(event_sender),
            })
            .await
            .unwrap();
        assert_eq!(response.usage.tool_calls, 1);
        assert_eq!(response.usage.tokens_read, 12);
        assert_eq!(response.usage.tokens_written, 5);
        assert_eq!(response.usage.tokens_cached, 3);
        let user_question = response.user_question.unwrap();
        assert_eq!(user_question.question, "Need input\nChoose an answer");
        assert_eq!(user_question.options.len(), 2);
        assert_eq!(user_question.options[0].label, "First");
        assert_eq!(user_question.options[1].label, "Second");
        let mut emitted_user_question = false;
        while let Ok(event) = event_receiver.try_recv() {
            emitted_user_question |= matches!(event, HarnessStreamEvent::UserQuestion { .. });
        }
        assert!(!emitted_user_question);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn codex_app_server_live_question_errors_when_event_channel_closed() {
        let shim = HarnessCliShim::new(ShimMode::RequestUserInput);
        let cwd = workdir(&shim);
        let codex = CodexAdapter;
        let (event_sender, event_receiver) = mpsc::unbounded_channel();
        drop(event_receiver);
        let (_answer_sender, answer_receiver) = std::sync::mpsc::channel();

        let result = tokio::time::timeout(
            Duration::from_secs(2),
            codex.execute(HarnessRequest {
                harness: HarnessKind::Codex,
                harness_role: Some(HarnessRole::WorkflowReview),
                step_id: "review".into(),
                skill: None,
                skill_source: None,
                prompt: TEST_PROMPT.into(),
                image_attachments: Vec::new(),
                cwd: cwd.clone(),
                output_schema: json!({}),
                output_format: StepArtifactFormat::Json,
                timeout: Duration::from_secs(5),
                mode: StepMode::ReadOnly,
                permission: PermissionPosture::ReadOnly,
                options: HarnessOptions::default(),
                execution: execution_with_event_sender_and_live_answer_receiver(
                    event_sender,
                    answer_receiver,
                ),
            }),
        )
        .await
        .expect("adapter should fail instead of hanging");

        let error = result.unwrap_err();
        assert!(
            format!("{error:#}").contains("live harness event channel closed"),
            "{error:#}"
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn codex_app_server_grants_requested_permissions_on_approval() {
        let shim = HarnessCliShim::new(ShimMode::RequestPermissionsApproval);
        let cwd = workdir(&shim);
        let codex = CodexAdapter;
        let (answer_sender, answer_receiver) = std::sync::mpsc::channel();
        answer_sender
            .send(HarnessLiveAnswer {
                selected_index: 0,
                answer: json!({"index": 1, "answer": "Deny"}),
                notes: Some("freeform approval notes".to_owned()),
            })
            .unwrap();

        let response = codex
            .execute(HarnessRequest {
                harness: HarnessKind::Codex,
                harness_role: Some(HarnessRole::WorkflowReview),
                step_id: "review".into(),
                skill: None,
                skill_source: None,
                prompt: TEST_PROMPT.into(),
                image_attachments: Vec::new(),
                cwd: cwd.clone(),
                output_schema: json!({}),
                output_format: StepArtifactFormat::Json,
                timeout: Duration::from_secs(5),
                mode: StepMode::ReadOnly,
                permission: PermissionPosture::ReadOnly,
                options: HarnessOptions::default(),
                execution: execution_with_live_answer_receiver(answer_receiver),
            })
            .await
            .unwrap();

        assert_eq!(
            response.output,
            Some(HarnessOutput::Json(json!({"harness": "codex", "ok": true})))
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn codex_app_server_approval_denies_selected_deny_even_when_notes_approve() {
        let shim = HarnessCliShim::new(ShimMode::RequestPermissionsApproval);
        let cwd = workdir(&shim);
        let codex = CodexAdapter;
        let (answer_sender, answer_receiver) = std::sync::mpsc::channel();
        answer_sender
            .send(HarnessLiveAnswer {
                selected_index: 1,
                answer: json!({"index": 2, "answer": "Approve"}),
                notes: Some("approve".to_owned()),
            })
            .unwrap();

        let result = codex
            .execute(HarnessRequest {
                harness: HarnessKind::Codex,
                harness_role: Some(HarnessRole::WorkflowReview),
                step_id: "review".into(),
                skill: None,
                skill_source: None,
                prompt: TEST_PROMPT.into(),
                image_attachments: Vec::new(),
                cwd: cwd.clone(),
                output_schema: json!({}),
                output_format: StepArtifactFormat::Json,
                timeout: Duration::from_secs(5),
                mode: StepMode::ReadOnly,
                permission: PermissionPosture::ReadOnly,
                options: HarnessOptions::default(),
                execution: execution_with_live_answer_receiver(answer_receiver),
            })
            .await;

        let error = result.unwrap_err();
        assert!(
            format!("{error:#}")
                .contains("permission approval response did not include requested permissions"),
            "{error:#}"
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn codex_app_server_ask_full_access_accepts_mcp_elicitation() {
        let shim = HarnessCliShim::new(ShimMode::RequestMcpElicitation);
        let cwd = workdir(&shim);
        let codex = CodexAdapter;
        let options = HarnessOptions {
            approval_policy: Some(ApprovalPolicy::FullAccess),
            ..Default::default()
        };

        let response = codex
            .execute(HarnessRequest {
                harness: HarnessKind::Codex,
                harness_role: Some(HarnessRole::WorkflowAsk),
                step_id: "ask".into(),
                skill: None,
                skill_source: None,
                prompt: TEST_PROMPT.into(),
                image_attachments: Vec::new(),
                cwd: cwd.clone(),
                output_schema: json!({}),
                output_format: StepArtifactFormat::Json,
                timeout: Duration::from_secs(5),
                mode: StepMode::ReadOnly,
                permission: PermissionPosture::ReadOnly,
                options,
                execution: HarnessExecution::default(),
            })
            .await
            .unwrap();

        assert_eq!(
            response.output,
            Some(HarnessOutput::Json(json!({"harness": "codex", "ok": true})))
        );
        assert!(!response.stderr.contains("user rejected MCP tool call"));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn codex_app_server_ask_user_mcp_elicitation_uses_live_approval() {
        let shim = HarnessCliShim::new(ShimMode::RequestMcpElicitation);
        let cwd = workdir(&shim);
        let codex = CodexAdapter;
        let (event_sender, mut event_receiver) = mpsc::unbounded_channel();
        let (answer_sender, answer_receiver) = std::sync::mpsc::channel();
        answer_sender
            .send(HarnessLiveAnswer {
                selected_index: 0,
                answer: json!({"index": 1, "answer": "Approve"}),
                notes: None,
            })
            .unwrap();
        let options = HarnessOptions {
            approval_policy: Some(ApprovalPolicy::AskUser),
            ..Default::default()
        };

        let response = codex
            .execute(HarnessRequest {
                harness: HarnessKind::Codex,
                harness_role: Some(HarnessRole::WorkflowReview),
                step_id: "review".into(),
                skill: None,
                skill_source: None,
                prompt: TEST_PROMPT.into(),
                image_attachments: Vec::new(),
                cwd: cwd.clone(),
                output_schema: json!({}),
                output_format: StepArtifactFormat::Json,
                timeout: Duration::from_secs(5),
                mode: StepMode::ReadOnly,
                permission: PermissionPosture::ReadOnly,
                options,
                execution: execution_with_event_sender_and_live_answer_receiver(
                    event_sender,
                    answer_receiver,
                ),
            })
            .await
            .unwrap();

        assert_eq!(
            response.output,
            Some(HarnessOutput::Json(json!({"harness": "codex", "ok": true})))
        );
        let mut approval_question = None;
        while let Ok(event) = event_receiver.try_recv() {
            if let HarnessStreamEvent::UserQuestion { user_question, .. } = event {
                approval_question = Some(user_question);
            }
        }
        let approval_question = approval_question.expect("approval question");
        assert_eq!(
            approval_question.kind,
            HarnessQuestionKind::CodexAppServerApproval
        );
        assert!(
            approval_question
                .question
                .contains("Allow MCP tool to continue?"),
            "{}",
            approval_question.question
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn codex_app_server_timeout_pauses_while_waiting_for_live_answer() {
        let shim = HarnessCliShim::new(ShimMode::RequestUserInput);
        let cwd = workdir(&shim);
        let codex = CodexAdapter;
        let (answer_sender, answer_receiver) = std::sync::mpsc::channel();
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(1200));
            answer_sender
                .send(HarnessLiveAnswer {
                    selected_index: 1,
                    answer: json!({"answer": "Second"}),
                    notes: None,
                })
                .unwrap();
        });

        let response = codex
            .execute(HarnessRequest {
                harness: HarnessKind::Codex,
                harness_role: Some(HarnessRole::WorkflowReview),
                step_id: "review".into(),
                skill: None,
                skill_source: None,
                prompt: TEST_PROMPT.into(),
                image_attachments: Vec::new(),
                cwd: cwd.clone(),
                output_schema: json!({}),
                output_format: StepArtifactFormat::Json,
                timeout: Duration::from_secs(1),
                mode: StepMode::ReadOnly,
                permission: PermissionPosture::ReadOnly,
                options: HarnessOptions::default(),
                execution: execution_with_live_answer_receiver(answer_receiver),
            })
            .await
            .unwrap();

        assert_eq!(
            response.output,
            Some(HarnessOutput::Json(json!({"harness": "codex", "ok": true})))
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn codex_app_server_idle_heartbeat_continues_same_thread_without_interrupt() {
        let shim = HarnessCliShim::new(ShimMode::CodexAppIdleRecovery);
        let cwd = workdir(&shim);
        let codex = CodexAdapter;
        let execution = short_idle_execution();
        let idle_notes = execution.idle_recovery_notes_handle();

        let response = codex
            .execute(HarnessRequest {
                harness: HarnessKind::Codex,
                harness_role: Some(HarnessRole::WorkflowReview),
                step_id: "review".into(),
                skill: None,
                skill_source: None,
                prompt: TEST_PROMPT.into(),
                image_attachments: Vec::new(),
                cwd: cwd.clone(),
                output_schema: json!({}),
                output_format: StepArtifactFormat::Json,
                timeout: Duration::ZERO,
                mode: StepMode::ReadOnly,
                permission: PermissionPosture::ReadOnly,
                options: HarnessOptions::default(),
                execution,
            })
            .await
            .unwrap();

        assert_eq!(
            response.output,
            Some(HarnessOutput::Json(json!({"harness": "codex", "ok": true})))
        );
        let actual = response.actual_invocation.unwrap();
        assert_eq!(actual.thread_id.as_deref(), Some("thread_fake"));
        assert_eq!(shim.records().len(), 1);
        assert!(response.stderr.contains("idle recovery 1/1"));
        assert!(!response.stderr.contains("turn interrupt received"));
        assert!(
            response
                .stderr
                .contains("continuation turn on same thread after interrupt: false")
        );
        assert_eq!(idle_notes.snapshot().len(), 1);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn codex_app_server_ignores_stale_turn_notifications_before_continuation_start_response()
    {
        let shim = HarnessCliShim::new(ShimMode::CodexAppIdleRecoveryStaleTurn);
        let cwd = workdir(&shim);
        let codex = CodexAdapter;
        let (event_sender, mut event_receiver) = mpsc::unbounded_channel();
        let mut execution = short_idle_execution();
        execution.output.event_sender = Some(event_sender);

        let response = codex
            .execute(HarnessRequest {
                harness: HarnessKind::Codex,
                harness_role: Some(HarnessRole::WorkflowReview),
                step_id: "review".into(),
                skill: None,
                skill_source: None,
                prompt: TEST_PROMPT.into(),
                image_attachments: Vec::new(),
                cwd: cwd.clone(),
                output_schema: json!({}),
                output_format: StepArtifactFormat::Markdown,
                timeout: Duration::ZERO,
                mode: StepMode::ReadOnly,
                permission: PermissionPosture::ReadOnly,
                options: HarnessOptions::default(),
                execution,
            })
            .await
            .unwrap();

        assert_eq!(
            response.output.as_ref().and_then(HarnessOutput::markdown),
            Some("{\"harness\":\"codex\",\"turn\":2}")
        );
        assert_eq!(response.usage.tool_calls, 1);
        assert_eq!(response.usage.tokens_read, 12);
        assert_eq!(response.usage.tokens_written, 5);
        assert_eq!(response.usage.tokens_cached, 3);
        assert!(response.stdout.contains("\"turn\":2"));
        assert!(!response.stdout.contains("stale agent delta from turn 1"));
        assert!(!response.stdout.contains("stale tool output from turn 1"));
        assert!(
            response
                .stderr
                .contains("Rejected stale Codex app-server notification item/agentMessage/delta")
        );
        assert!(response.stderr.contains(
            "Rejected stale Codex app-server notification item/commandExecution/outputDelta"
        ));
        assert!(
            response
                .stderr
                .contains("Rejected stale Codex app-server notification item/completed")
        );
        assert!(
            response
                .stderr
                .contains("Rejected stale Codex app-server notification turn/completed")
        );
        assert!(
            response.stderr.contains(
                "expected threadId=thread_fake turnId=turn_fake_2; actual threadId=thread_fake turnId=turn_fake_1"
            )
        );
        assert!(
            !response
                .stderr
                .contains("\"method\":\"item/agentMessage/delta\"")
        );

        let mut events = Vec::new();
        while let Ok(event) = event_receiver.try_recv() {
            events.push(event);
        }
        let semantic_events = events
            .iter()
            .filter_map(|event| {
                if let HarnessStreamEvent::SemanticTranscript { event, .. } = event {
                    Some(format!("{event:?}"))
                } else {
                    None
                }
            })
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            semantic_events.contains("\\\"turn\\\":2"),
            "{semantic_events}"
        );
        assert!(
            !semantic_events.contains("stale agent delta from turn 1"),
            "{semantic_events}"
        );
        assert!(
            !semantic_events.contains("stale tool output from turn 1"),
            "{semantic_events}"
        );
        assert!(
            !semantic_events.contains("stale_cmd_fake"),
            "{semantic_events}"
        );

        let stdout_events = events
            .iter()
            .filter_map(|event| {
                if let HarnessStreamEvent::Stdout { chunk, .. } = event {
                    Some(chunk.as_str())
                } else {
                    None
                }
            })
            .collect::<String>();
        assert!(stdout_events.contains("\"turn\":2"), "{stdout_events}");
        assert!(
            !stdout_events.contains("stale agent delta from turn 1"),
            "{stdout_events}"
        );
        assert!(
            !stdout_events.contains("stale tool output from turn 1"),
            "{stdout_events}"
        );

        let max_streamed_tool_calls = events
            .iter()
            .filter_map(|event| {
                if let HarnessStreamEvent::Usage { usage, .. } = event {
                    Some(usage.tool_calls)
                } else {
                    None
                }
            })
            .max()
            .unwrap_or_default();
        assert_eq!(max_streamed_tool_calls, 1);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn codex_app_server_active_heartbeat_waits_without_recovery_note() {
        let shim = HarnessCliShim::new(ShimMode::CodexAppHeartbeatActiveCompletes);
        let cwd = workdir(&shim);
        let codex = CodexAdapter;
        let execution = short_idle_execution();
        let idle_notes = execution.idle_recovery_notes_handle();

        let response = codex
            .execute(HarnessRequest {
                harness: HarnessKind::Codex,
                harness_role: Some(HarnessRole::WorkflowReview),
                step_id: "review".into(),
                skill: None,
                skill_source: None,
                prompt: TEST_PROMPT.into(),
                image_attachments: Vec::new(),
                cwd: cwd.clone(),
                output_schema: json!({}),
                output_format: StepArtifactFormat::Json,
                timeout: Duration::from_secs(5),
                mode: StepMode::ReadOnly,
                permission: PermissionPosture::ReadOnly,
                options: HarnessOptions::default(),
                execution,
            })
            .await
            .unwrap();

        assert_eq!(
            response.output,
            Some(HarnessOutput::Json(json!({"harness": "codex", "ok": true})))
        );
        assert_eq!(shim.records().len(), 1);
        assert!(!response.stderr.contains("idle recovery"));
        assert!(idle_notes.snapshot().is_empty());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn codex_app_server_heartbeat_interleaved_completion_finishes_without_recovery() {
        let shim = HarnessCliShim::new(ShimMode::CodexAppHeartbeatInterleavedCompleted);
        let cwd = workdir(&shim);
        let codex = CodexAdapter;
        let execution = short_idle_execution();
        let idle_notes = execution.idle_recovery_notes_handle();

        let response = codex
            .execute(HarnessRequest {
                harness: HarnessKind::Codex,
                harness_role: Some(HarnessRole::WorkflowReview),
                step_id: "review".into(),
                skill: None,
                skill_source: None,
                prompt: TEST_PROMPT.into(),
                image_attachments: Vec::new(),
                cwd: cwd.clone(),
                output_schema: json!({}),
                output_format: StepArtifactFormat::Json,
                timeout: Duration::from_secs(5),
                mode: StepMode::ReadOnly,
                permission: PermissionPosture::ReadOnly,
                options: HarnessOptions::default(),
                execution,
            })
            .await
            .unwrap();

        assert_eq!(
            response.output,
            Some(HarnessOutput::Json(json!({"harness": "codex", "ok": true})))
        );
        assert_eq!(shim.records().len(), 1);
        assert!(!response.stderr.contains("idle recovery"));
        assert!(idle_notes.snapshot().is_empty());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn codex_app_server_heartbeat_interleaved_user_input_is_returned() {
        let shim = HarnessCliShim::new(ShimMode::CodexAppHeartbeatInterleavedUserInput);
        let cwd = workdir(&shim);
        let codex = CodexAdapter;
        let execution = short_idle_execution();
        let idle_notes = execution.idle_recovery_notes_handle();

        let response = codex
            .execute(HarnessRequest {
                harness: HarnessKind::Codex,
                harness_role: Some(HarnessRole::WorkflowReview),
                step_id: "review".into(),
                skill: None,
                skill_source: None,
                prompt: TEST_PROMPT.into(),
                image_attachments: Vec::new(),
                cwd: cwd.clone(),
                output_schema: json!({}),
                output_format: StepArtifactFormat::Json,
                timeout: Duration::from_secs(5),
                mode: StepMode::ReadOnly,
                permission: PermissionPosture::ReadOnly,
                options: HarnessOptions::default(),
                execution,
            })
            .await
            .unwrap();

        let user_question = response.user_question.unwrap();
        assert_eq!(user_question.question, "Need input\nChoose an answer");
        assert_eq!(user_question.options.len(), 2);
        assert_eq!(shim.records().len(), 1);
        assert!(!response.stderr.contains("idle recovery"));
        assert!(idle_notes.snapshot().is_empty());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn codex_app_server_heartbeat_timeout_user_input_is_answered_without_recovery() {
        let shim = HarnessCliShim::new(ShimMode::CodexAppHeartbeatTimeoutUserInput);
        let cwd = workdir(&shim);
        let codex = CodexAdapter;
        let (answer_sender, answer_receiver) = std::sync::mpsc::channel();
        answer_sender
            .send(HarnessLiveAnswer {
                selected_index: 0,
                answer: json!({"answer": "First"}),
                notes: None,
            })
            .unwrap();
        let mut execution = short_idle_execution();
        let idle_notes = execution.idle_recovery_notes_handle();
        execution.control.live_answer_receiver = Some(Arc::new(Mutex::new(answer_receiver)));

        let response = codex
            .execute(HarnessRequest {
                harness: HarnessKind::Codex,
                harness_role: Some(HarnessRole::WorkflowReview),
                step_id: "review".into(),
                skill: None,
                skill_source: None,
                prompt: TEST_PROMPT.into(),
                image_attachments: Vec::new(),
                cwd: cwd.clone(),
                output_schema: json!({}),
                output_format: StepArtifactFormat::Json,
                timeout: Duration::from_secs(5),
                mode: StepMode::ReadOnly,
                permission: PermissionPosture::ReadOnly,
                options: HarnessOptions::default(),
                execution,
            })
            .await
            .unwrap();

        assert_eq!(
            response.output,
            Some(HarnessOutput::Json(json!({"harness": "codex", "ok": true})))
        );
        assert_eq!(shim.records().len(), 1);
        assert!(!response.stderr.contains("idle recovery"));
        assert!(idle_notes.snapshot().is_empty());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn codex_app_server_heartbeat_interleaved_approval_is_answered() {
        let shim = HarnessCliShim::new(ShimMode::CodexAppHeartbeatInterleavedApproval);
        let cwd = workdir(&shim);
        let codex = CodexAdapter;
        let (answer_sender, answer_receiver) = std::sync::mpsc::channel();
        answer_sender
            .send(HarnessLiveAnswer {
                selected_index: 0,
                answer: json!({"answer": "Approve"}),
                notes: None,
            })
            .unwrap();
        let mut execution = short_idle_execution();
        let idle_notes = execution.idle_recovery_notes_handle();
        execution.control.live_answer_receiver = Some(Arc::new(Mutex::new(answer_receiver)));

        let response = codex
            .execute(HarnessRequest {
                harness: HarnessKind::Codex,
                harness_role: Some(HarnessRole::WorkflowReview),
                step_id: "review".into(),
                skill: None,
                skill_source: None,
                prompt: TEST_PROMPT.into(),
                image_attachments: Vec::new(),
                cwd: cwd.clone(),
                output_schema: json!({}),
                output_format: StepArtifactFormat::Json,
                timeout: Duration::from_secs(5),
                mode: StepMode::ReadOnly,
                permission: PermissionPosture::ReadOnly,
                options: HarnessOptions::default(),
                execution,
            })
            .await
            .unwrap();

        assert_eq!(
            response.output,
            Some(HarnessOutput::Json(json!({"harness": "codex", "ok": true})))
        );
        assert_eq!(shim.records().len(), 1);
        assert!(!response.stderr.contains("idle recovery"));
        assert!(idle_notes.snapshot().is_empty());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn codex_app_server_heartbeat_timeout_approval_is_answered_without_recovery() {
        let shim = HarnessCliShim::new(ShimMode::CodexAppHeartbeatTimeoutApproval);
        let cwd = workdir(&shim);
        let codex = CodexAdapter;
        let (answer_sender, answer_receiver) = std::sync::mpsc::channel();
        answer_sender
            .send(HarnessLiveAnswer {
                selected_index: 0,
                answer: json!({"answer": "Approve"}),
                notes: None,
            })
            .unwrap();
        let mut execution = short_idle_execution();
        let idle_notes = execution.idle_recovery_notes_handle();
        execution.control.live_answer_receiver = Some(Arc::new(Mutex::new(answer_receiver)));

        let response = codex
            .execute(HarnessRequest {
                harness: HarnessKind::Codex,
                harness_role: Some(HarnessRole::WorkflowReview),
                step_id: "review".into(),
                skill: None,
                skill_source: None,
                prompt: TEST_PROMPT.into(),
                image_attachments: Vec::new(),
                cwd: cwd.clone(),
                output_schema: json!({}),
                output_format: StepArtifactFormat::Json,
                timeout: Duration::from_secs(5),
                mode: StepMode::ReadOnly,
                permission: PermissionPosture::ReadOnly,
                options: HarnessOptions::default(),
                execution,
            })
            .await
            .unwrap();

        assert_eq!(
            response.output,
            Some(HarnessOutput::Json(json!({"harness": "codex", "ok": true})))
        );
        assert_eq!(shim.records().len(), 1);
        assert!(!response.stderr.contains("idle recovery"));
        assert!(idle_notes.snapshot().is_empty());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn codex_app_server_heartbeat_request_failure_recovers_same_server() {
        let shim = HarnessCliShim::new(ShimMode::CodexAppHeartbeatReadError);
        let cwd = workdir(&shim);
        let codex = CodexAdapter;
        let execution = short_idle_execution();
        let idle_notes = execution.idle_recovery_notes_handle();

        let response = codex
            .execute(HarnessRequest {
                harness: HarnessKind::Codex,
                harness_role: Some(HarnessRole::WorkflowReview),
                step_id: "review".into(),
                skill: None,
                skill_source: None,
                prompt: TEST_PROMPT.into(),
                image_attachments: Vec::new(),
                cwd: cwd.clone(),
                output_schema: json!({}),
                output_format: StepArtifactFormat::Json,
                timeout: Duration::from_secs(5),
                mode: StepMode::ReadOnly,
                permission: PermissionPosture::ReadOnly,
                options: HarnessOptions::default(),
                execution,
            })
            .await
            .unwrap();

        assert_eq!(
            response.output,
            Some(HarnessOutput::Json(json!({"harness": "codex", "ok": true})))
        );
        assert_eq!(shim.records().len(), 1);
        assert!(response.stderr.contains("idle recovery 1/1"));
        assert!(response.stderr.contains("thread read failed"));
        assert!(
            response
                .stderr
                .contains("request-failure recovery after interrupt: true")
        );
        let notes = idle_notes.snapshot();
        assert_eq!(notes.len(), 1);
        assert!(notes[0].contains("thread read failed"));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn codex_app_server_heartbeat_system_error_restarts_after_recovery_failure() {
        let shim = HarnessCliShim::new(ShimMode::CodexAppHeartbeatSystemErrorRestart);
        let cwd = workdir(&shim);
        let codex = CodexAdapter;
        let execution = short_idle_execution();
        let idle_notes = execution.idle_recovery_notes_handle();

        let response = codex
            .execute(HarnessRequest {
                harness: HarnessKind::Codex,
                harness_role: Some(HarnessRole::WorkflowReview),
                step_id: "review".into(),
                skill: None,
                skill_source: None,
                prompt: TEST_PROMPT.into(),
                image_attachments: Vec::new(),
                cwd: cwd.clone(),
                output_schema: json!({}),
                output_format: StepArtifactFormat::Json,
                timeout: Duration::from_secs(5),
                mode: StepMode::ReadOnly,
                permission: PermissionPosture::ReadOnly,
                options: HarnessOptions::default(),
                execution,
            })
            .await
            .unwrap();

        assert_eq!(
            response.output,
            Some(HarnessOutput::Json(json!({"harness": "codex", "ok": true})))
        );
        assert_eq!(shim.records().len(), 2);
        assert!(response.stderr.contains("idle recovery 1/1"));
        assert!(response.stderr.contains("reported status systemError"));
        assert!(response.stderr.contains("turn interrupt received"));
        assert!(response.stderr.contains("same-server continuation failed"));
        assert!(
            response
                .stderr
                .contains("restarting app-server with a continuation prompt")
        );
        assert!(
            response
                .stderr
                .contains("restart fallback continuation prompt received")
        );
        assert_eq!(idle_notes.snapshot().len(), 1);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn codex_app_server_live_question_pauses_idle_recovery() {
        let shim = HarnessCliShim::new(ShimMode::RequestUserInput);
        let cwd = workdir(&shim);
        let codex = CodexAdapter;
        let (answer_sender, answer_receiver) = std::sync::mpsc::channel();
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(350));
            answer_sender
                .send(HarnessLiveAnswer {
                    selected_index: 1,
                    answer: json!({"answer": "Second"}),
                    notes: None,
                })
                .unwrap();
        });
        let mut execution = short_idle_execution();
        let idle_notes = execution.idle_recovery_notes_handle();
        execution.control.live_answer_receiver = Some(Arc::new(Mutex::new(answer_receiver)));

        let response = codex
            .execute(HarnessRequest {
                harness: HarnessKind::Codex,
                harness_role: Some(HarnessRole::WorkflowReview),
                step_id: "review".into(),
                skill: None,
                skill_source: None,
                prompt: TEST_PROMPT.into(),
                image_attachments: Vec::new(),
                cwd: cwd.clone(),
                output_schema: json!({}),
                output_format: StepArtifactFormat::Json,
                timeout: Duration::from_secs(2),
                mode: StepMode::ReadOnly,
                permission: PermissionPosture::ReadOnly,
                options: HarnessOptions::default(),
                execution,
            })
            .await
            .unwrap();

        assert_eq!(
            response.output,
            Some(HarnessOutput::Json(json!({"harness": "codex", "ok": true})))
        );
        assert!(!response.stderr.contains("idle recovery"));
        assert!(idle_notes.snapshot().is_empty());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn codex_app_server_honors_sandbox_override() {
        let shim = HarnessCliShim::new(ShimMode::SuccessJson);
        let cwd = workdir(&shim);
        let codex = CodexAdapter;

        execute_adapter_with_role(
            &codex,
            HarnessKind::Codex,
            Some(HarnessRole::WorkflowReview),
            &cwd,
            HarnessOptions {
                model: None,
                effort: None,
                codex_service_tier: None,
                codex_sandbox: Some(CodexSandboxMode::WorkspaceWrite),
                approval_policy: None,
            },
            StepMode::ReadOnly,
            PermissionPosture::ReadOnly,
            Duration::from_secs(5),
        )
        .await
        .unwrap();

        let records = shim.records();
        assert_eq!(records.len(), 1);
        assert_codex_app_server_record(&records[0], &cwd);
    }

    #[cfg(not(windows))]
    #[tokio::test(flavor = "current_thread")]
    async fn codex_app_server_timeout_fails_even_without_turn_completion() {
        let shim = HarnessCliShim::new(ShimMode::SleepForTimeout);
        let cwd = workdir(&shim);
        let codex = CodexAdapter;

        let error = execute_adapter_with_role(
            &codex,
            HarnessKind::Codex,
            Some(HarnessRole::WorkflowPlan),
            &cwd,
            HarnessOptions::default(),
            StepMode::ReadOnly,
            PermissionPosture::ReadOnly,
            Duration::from_secs(1),
        )
        .await
        .unwrap_err();

        assert!(format!("{error:#}").contains("Codex app-server turn timed out after 1s"));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn codex_app_server_zero_timeout_allows_turn_completion() {
        let shim = HarnessCliShim::new(ShimMode::SuccessJson);
        let cwd = workdir(&shim);
        let codex = CodexAdapter;

        let response = tokio::time::timeout(
            Duration::from_secs(2),
            execute_adapter_with_role(
                &codex,
                HarnessKind::Codex,
                Some(HarnessRole::WorkflowPlan),
                &cwd,
                HarnessOptions::default(),
                StepMode::ReadOnly,
                PermissionPosture::ReadOnly,
                Duration::ZERO,
            ),
        )
        .await
        .expect("zero timeout should not hang")
        .unwrap();

        assert_eq!(
            response.output,
            Some(HarnessOutput::Json(json!({"harness": "codex", "ok": true})))
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn real_adapter_nonzero_exit_includes_stderr() {
        let shim = HarnessCliShim::new(ShimMode::NonzeroStderr);
        let cwd = workdir(&shim);
        let codex = CodexAdapter;

        let error = execute_adapter(
            &codex,
            HarnessKind::Codex,
            &cwd,
            HarnessOptions::default(),
            StepMode::ReadOnly,
            PermissionPosture::ReadOnly,
            Duration::from_secs(5),
        )
        .await
        .unwrap_err();

        let message = format!("{error:#}");
        assert!(message.contains("Codex app-server"));
        assert!(message.contains("fake harness failure on codex"));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn real_adapter_bounds_large_raw_stream_tails_and_keeps_full_logs() {
        let shim = HarnessCliShim::new(ShimMode::LargeJsonNoise);
        let cwd = workdir(&shim);
        let claude = ClaudeAdapter;
        let stdout_path = cwd.join("large.stdout.log");
        let stderr_path = cwd.join("large.stderr.log");

        let response = claude
            .execute(HarnessRequest {
                harness: HarnessKind::Claude,
                harness_role: None,
                step_id: "large".into(),
                skill: None,
                skill_source: None,
                prompt: TEST_PROMPT.into(),
                image_attachments: Vec::new(),
                cwd: cwd.clone(),
                output_schema: json!({}),
                output_format: StepArtifactFormat::Json,
                timeout: Duration::from_secs(5),
                mode: StepMode::ReadOnly,
                permission: PermissionPosture::ReadOnly,
                options: HarnessOptions::default(),
                execution: HarnessExecution {
                    output: HarnessExecutionOutput::new(
                        None,
                        Some(stdout_path.clone()),
                        Some(stderr_path.clone()),
                        None,
                    ),
                    ..HarnessExecution::default()
                },
            })
            .await
            .unwrap();

        assert_eq!(
            response.output,
            Some(HarnessOutput::Json(
                json!({"harness": "claude", "ok": true})
            ))
        );
        assert!(response.stdout.len() <= HARNESS_OUTPUT_TAIL_CAP);
        assert!(response.stderr.len() <= HARNESS_OUTPUT_TAIL_CAP);
        assert!(!response.stdout.contains("leading-noise"));
        assert!(response.stdout.contains("trailing-noise"));

        let stdout_log = fs::read_to_string(stdout_path).unwrap();
        let stderr_log = fs::read_to_string(stderr_path).unwrap();
        assert!(stdout_log.len() > HARNESS_OUTPUT_TAIL_CAP * 2);
        assert!(stdout_log.contains(r#"{"harness":"claude","ok":true}"#));
        assert_eq!(stderr_log.len(), HARNESS_OUTPUT_TAIL_CAP + 8192);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn codex_app_server_bounds_large_raw_stdout_tail_and_keeps_full_log() {
        let shim = HarnessCliShim::new(ShimMode::CodexAppLargeRawStream);
        let cwd = workdir(&shim);
        let codex = CodexAdapter;
        let stdout_path = cwd.join("codex-large.stdout.log");

        let response = codex
            .execute(HarnessRequest {
                harness: HarnessKind::Codex,
                harness_role: Some(HarnessRole::WorkflowReview),
                step_id: "review".into(),
                skill: None,
                skill_source: None,
                prompt: TEST_PROMPT.into(),
                image_attachments: Vec::new(),
                cwd: cwd.clone(),
                output_schema: json!({}),
                output_format: StepArtifactFormat::Json,
                timeout: Duration::from_secs(5),
                mode: StepMode::ReadOnly,
                permission: PermissionPosture::ReadOnly,
                options: HarnessOptions::default(),
                execution: HarnessExecution {
                    output: HarnessExecutionOutput::new(
                        None,
                        Some(stdout_path.clone()),
                        None,
                        None,
                    ),
                    ..HarnessExecution::default()
                },
            })
            .await
            .unwrap();

        assert_eq!(
            response.output,
            Some(HarnessOutput::Json(json!({"harness": "codex", "ok": true})))
        );
        assert!(response.stdout.len() <= HARNESS_OUTPUT_TAIL_CAP);
        let stdout_log = fs::read_to_string(stdout_path).unwrap();
        assert!(stdout_log.len() > HARNESS_OUTPUT_TAIL_CAP);
        assert!(stdout_log.contains("codex-noise"));
        assert!(stdout_log.contains(r#"{"harness":"codex","ok":true}"#));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn codex_app_server_bounds_internal_stderr_before_response_logs_and_events() {
        let shim = HarnessCliShim::new(ShimMode::CodexAppLargeStderr);
        let cwd = workdir(&shim);
        let codex = CodexAdapter;
        let stderr_path = cwd.join("codex-large.stderr.log");
        let (event_sender, mut event_receiver) = mpsc::unbounded_channel();

        let response = codex
            .execute(HarnessRequest {
                harness: HarnessKind::Codex,
                harness_role: Some(HarnessRole::WorkflowReview),
                step_id: "review".into(),
                skill: None,
                skill_source: None,
                prompt: TEST_PROMPT.into(),
                image_attachments: Vec::new(),
                cwd: cwd.clone(),
                output_schema: json!({}),
                output_format: StepArtifactFormat::Json,
                timeout: Duration::from_secs(5),
                mode: StepMode::ReadOnly,
                permission: PermissionPosture::ReadOnly,
                options: HarnessOptions::default(),
                execution: HarnessExecution {
                    output: HarnessExecutionOutput::new(
                        Some(event_sender),
                        None,
                        Some(stderr_path.clone()),
                        None,
                    ),
                    ..HarnessExecution::default()
                },
            })
            .await
            .unwrap();

        assert_eq!(
            response.output,
            Some(HarnessOutput::Json(json!({"harness": "codex", "ok": true})))
        );
        assert!(response.stderr.len() <= HARNESS_OUTPUT_TAIL_CAP);
        assert!(
            response
                .stderr
                .contains("Codex app-server stderr truncated/dropped")
        );
        assert!(response.stderr.contains("useful app-server stderr tail"));

        let stderr_log = fs::read_to_string(stderr_path).unwrap();
        assert!(stderr_log.len() <= HARNESS_OUTPUT_TAIL_CAP + 2048);
        assert!(stderr_log.contains("Codex app-server stderr truncated/dropped"));
        assert!(stderr_log.contains("useful app-server stderr tail"));

        let mut retained_stderr_event = None;
        while let Ok(event) = event_receiver.try_recv() {
            if let HarnessStreamEvent::Stderr { chunk, .. } = event
                && chunk.contains("useful app-server stderr tail")
            {
                retained_stderr_event = Some(chunk);
            }
        }
        let retained_stderr_event = retained_stderr_event.expect("retained stderr event");
        assert!(retained_stderr_event.len() <= HARNESS_OUTPUT_TAIL_CAP);
        assert!(retained_stderr_event.contains("Codex app-server stderr truncated/dropped"));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn real_adapter_error_diagnostic_uses_bounded_tail() {
        let shim = HarnessCliShim::new(ShimMode::LargeNonzeroStderr);
        let cwd = workdir(&shim);
        let claude = ClaudeAdapter;

        let error = execute_adapter(
            &claude,
            HarnessKind::Claude,
            &cwd,
            HarnessOptions::default(),
            StepMode::ReadOnly,
            PermissionPosture::ReadOnly,
            Duration::from_secs(5),
        )
        .await
        .unwrap_err();

        let message = format!("{error:#}");
        assert!(message.contains("useful error tail"));
        assert!(!message.contains("stderr-start"));
        assert!(message.len() < 8 * 1024);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn codex_app_server_failure_emits_partial_usage_snapshot() {
        let shim = HarnessCliShim::new(ShimMode::NonzeroStderr);
        let cwd = workdir(&shim);
        let codex = CodexAdapter;
        let (event_sender, mut event_receiver) = mpsc::unbounded_channel();

        let error = codex
            .execute(HarnessRequest {
                harness: HarnessKind::Codex,
                harness_role: Some(HarnessRole::WorkflowReview),
                step_id: "review".into(),
                skill: None,
                skill_source: None,
                prompt: TEST_PROMPT.into(),
                image_attachments: Vec::new(),
                cwd,
                output_schema: json!({}),
                output_format: StepArtifactFormat::Json,
                timeout: Duration::from_secs(5),
                mode: StepMode::ReadOnly,
                permission: PermissionPosture::ReadOnly,
                options: HarnessOptions::default(),
                execution: execution_with_event_sender(event_sender),
            })
            .await
            .unwrap_err();

        assert!(format!("{error:#}").contains("fake harness failure on codex"));
        let mut latest_usage = None;
        while let Ok(event) = event_receiver.try_recv() {
            if let HarnessStreamEvent::Usage { usage, .. } = event {
                latest_usage = Some(usage);
            }
        }
        let usage = latest_usage.expect("partial usage snapshot");
        assert_eq!(usage.tool_calls, 1);
        assert_eq!(usage.tokens_read, 12);
        assert_eq!(usage.tokens_written, 5);
        assert_eq!(usage.tokens_cached, 3);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn codex_windows_sandbox_launch_failure_mentions_profile_override_without_retry() {
        let shim = HarnessCliShim::new(ShimMode::WindowsSandboxFailure);
        let cwd = workdir(&shim);
        let codex = CodexAdapter;

        let error = execute_adapter(
            &codex,
            HarnessKind::Codex,
            &cwd,
            HarnessOptions::default(),
            StepMode::ReadOnly,
            PermissionPosture::ReadOnly,
            Duration::from_secs(5),
        )
        .await
        .unwrap_err();

        let message = format!("{error:#}");
        assert!(message.contains("CreateProcessAsUserW failed: 5"));
        assert!(message.contains("approval_policy: \"full_access\""));
        assert_eq!(shim.records().len(), 1);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn real_adapter_invalid_json_returns_parse_error() {
        let shim = HarnessCliShim::new(ShimMode::InvalidJson);
        let cwd = workdir(&shim);
        let claude = ClaudeAdapter;

        let error = execute_adapter(
            &claude,
            HarnessKind::Claude,
            &cwd,
            HarnessOptions::default(),
            StepMode::ReadOnly,
            PermissionPosture::ReadOnly,
            Duration::from_secs(5),
        )
        .await
        .unwrap_err();

        assert!(format!("{error:#}").contains("harness stdout did not contain valid JSON"));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn native_nonzero_after_json_rejects_artifact() {
        let shim = HarnessCliShim::new(ShimMode::NativeNonzeroAfterJson);
        let cwd = workdir(&shim);
        let claude = ClaudeAdapter;

        let error = execute_adapter(
            &claude,
            HarnessKind::Claude,
            &cwd,
            HarnessOptions::default(),
            StepMode::ReadOnly,
            PermissionPosture::ReadOnly,
            Duration::from_secs(5),
        )
        .await
        .unwrap_err();

        let message = format!("{error:#}");
        assert!(message.contains("harness process exited with status"));
        assert!(message.contains("23"));
        assert!(!message.contains("harness stdout did not contain valid JSON"));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn real_adapter_timeout_returns_timeout_error() {
        let shim = HarnessCliShim::new(ShimMode::SleepForTimeout);
        let cwd = workdir(&shim);
        let open_code = OpenCodeAdapter;

        let error = execute_adapter_with_role(
            &open_code,
            HarnessKind::OpenCode,
            Some(HarnessRole::Git),
            &cwd,
            HarnessOptions::default(),
            StepMode::ReadOnly,
            PermissionPosture::ReadOnly,
            Duration::from_secs(1),
        )
        .await
        .unwrap_err();

        assert!(format!("{error:#}").contains("harness process timed out after 1s"));
    }

    #[cfg(windows)]
    #[tokio::test(flavor = "current_thread")]
    async fn native_timeout_kills_descendant_holding_stdout() {
        let shim = HarnessCliShim::new(ShimMode::NativeHeldStdoutTimeout);
        let cwd = workdir(&shim);
        let marker = cwd.join("held-stdout-marker.txt");
        shim.set_held_stdout_marker(marker.as_std_path());
        let open_code = OpenCodeAdapter;

        let error = tokio::time::timeout(
            Duration::from_secs(5),
            execute_adapter_with_role(
                &open_code,
                HarnessKind::OpenCode,
                Some(HarnessRole::Git),
                &cwd,
                HarnessOptions::default(),
                StepMode::ReadOnly,
                PermissionPosture::ReadOnly,
                Duration::from_secs(1),
            ),
        )
        .await
        .expect("timeout handling should return before outer timeout")
        .unwrap_err();

        assert!(format!("{error:#}").contains("harness process timed out after 1s"));
        tokio::time::sleep(Duration::from_millis(1500)).await;
        assert!(!marker.exists(), "held stdout descendant survived timeout");
    }

    #[cfg(windows)]
    #[tokio::test(flavor = "current_thread")]
    async fn native_cancellation_kills_descendant_holding_stdout() {
        let shim = HarnessCliShim::new(ShimMode::NativeHeldStdoutTimeout);
        let cwd = workdir(&shim);
        let marker = cwd.join("held-stdout-cancel-marker.txt");
        shim.set_held_stdout_marker(marker.as_std_path());
        let open_code = OpenCodeAdapter;
        let cancellation_token = CancellationToken::new();
        let request = HarnessRequest {
            harness: HarnessKind::OpenCode,
            harness_role: Some(HarnessRole::Git),
            step_id: "opencode".into(),
            skill: None,
            skill_source: None,
            prompt: TEST_PROMPT.into(),
            image_attachments: Vec::new(),
            cwd: cwd.clone(),
            output_schema: json!({}),
            output_format: StepArtifactFormat::Json,
            timeout: Duration::ZERO,
            mode: StepMode::ReadOnly,
            permission: PermissionPosture::ReadOnly,
            options: HarnessOptions::default(),
            execution: HarnessExecution {
                control: HarnessExecutionControl::new(cancellation_token.clone(), 0),
                ..HarnessExecution::default()
            },
        };
        let response = open_code.execute(request);
        tokio::pin!(response);

        tokio::select! {
            _ = &mut response => panic!("harness returned before cancellation"),
            _ = tokio::time::sleep(Duration::from_millis(200)) => {
                cancellation_token.cancel();
            }
        }

        let error = tokio::time::timeout(Duration::from_secs(5), &mut response)
            .await
            .expect("cancellation should return before outer timeout")
            .unwrap_err();

        assert!(format!("{error:#}").contains("aborted by user"));
        tokio::time::sleep(Duration::from_millis(1500)).await;
        assert!(
            !marker.exists(),
            "held stdout descendant survived cancellation"
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn real_adapter_zero_timeout_allows_process_completion() {
        let shim = HarnessCliShim::new(ShimMode::SuccessJson);
        let cwd = workdir(&shim);
        let claude = ClaudeAdapter;

        let response = tokio::time::timeout(
            Duration::from_secs(2),
            execute_adapter(
                &claude,
                HarnessKind::Claude,
                &cwd,
                HarnessOptions::default(),
                StepMode::ReadOnly,
                PermissionPosture::ReadOnly,
                Duration::ZERO,
            ),
        )
        .await
        .expect("zero timeout should not hang")
        .unwrap();

        assert_eq!(
            response.output,
            Some(HarnessOutput::Json(
                json!({"harness": "claude", "ok": true})
            ))
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn prompt_backend_idle_recovery_restarts_with_continuation_prompt() {
        let shim = HarnessCliShim::new(ShimMode::NativeIdleThenSuccess);
        let cwd = workdir(&shim);
        let open_code = OpenCodeAdapter;
        let mut execution = short_idle_execution();
        execution.idle_recovery.policy.idle_timeout = Duration::from_secs(1);
        let idle_notes = execution.idle_recovery_notes_handle();

        let response = open_code
            .execute(HarnessRequest {
                harness: HarnessKind::OpenCode,
                harness_role: Some(HarnessRole::Git),
                step_id: "opencode".into(),
                skill: None,
                skill_source: None,
                prompt: TEST_PROMPT.into(),
                image_attachments: Vec::new(),
                cwd: cwd.clone(),
                output_schema: json!({}),
                output_format: StepArtifactFormat::Json,
                timeout: Duration::ZERO,
                mode: StepMode::ReadOnly,
                permission: PermissionPosture::ReadOnly,
                options: HarnessOptions::default(),
                execution,
            })
            .await
            .unwrap();

        assert_eq!(
            response
                .output
                .as_ref()
                .and_then(HarnessOutput::json)
                .unwrap()["partial"],
            "partial before idle\n"
        );
        assert_eq!(
            fs::read_to_string(cwd.join("partial.txt")).unwrap(),
            "partial before idle\n"
        );
        assert!(response.stderr.contains("idle recovery 1/1"));
        assert_eq!(idle_notes.snapshot().len(), 1);
        let records = shim.records();
        assert_eq!(records.len(), 2);
        let recovered_prompt = records[1]
            .args
            .iter()
            .find(|arg| arg.contains("Continue from the interrupted or stalled work"))
            .expect("recovery prompt argument");
        assert!(recovered_prompt.contains(TEST_PROMPT));
        assert!(
            recovered_prompt
                .trim_end()
                .ends_with(HEADLESS_RESPONSE_MARKER),
            "{recovered_prompt}"
        );
        assert!(
            recovered_prompt
                .find("Continue from the interrupted or stalled work")
                .unwrap()
                < recovered_prompt.rfind(HEADLESS_RESPONSE_MARKER).unwrap()
        );
    }

    #[cfg(not(windows))]
    #[tokio::test(flavor = "current_thread")]
    async fn headless_pty_idle_recovery_writes_continue_before_completion() {
        let shim = HarnessCliShim::new(ShimMode::HeadlessIdleThenContinue);
        let cwd = workdir(&shim);
        let claude = ClaudeAdapter;
        let mut execution = short_idle_execution();
        let idle_notes = execution.idle_recovery_notes_handle();
        let stderr_path = cwd.join("headless.stderr");
        execution.output.stderr_log_path = Some(stderr_path.clone());

        let response = claude
            .execute(HarnessRequest {
                harness: HarnessKind::Claude,
                harness_role: Some(HarnessRole::WorkflowReview),
                step_id: "review".into(),
                skill: None,
                skill_source: None,
                prompt: TEST_PROMPT.into(),
                image_attachments: Vec::new(),
                cwd: cwd.clone(),
                output_schema: json!({}),
                output_format: StepArtifactFormat::Json,
                timeout: Duration::ZERO,
                mode: StepMode::ReadOnly,
                permission: PermissionPosture::ReadOnly,
                options: HarnessOptions::default(),
                execution,
            })
            .await
            .unwrap();

        assert_eq!(
            response
                .output
                .as_ref()
                .and_then(HarnessOutput::json)
                .unwrap()["continued"],
            true
        );
        assert_eq!(idle_notes.snapshot().len(), 1);
        assert!(
            fs::read_to_string(stderr_path)
                .unwrap()
                .contains("idle recovery 1/1")
        );
    }

    #[cfg(not(windows))]
    #[tokio::test(flavor = "current_thread")]
    async fn headless_pty_zero_timeout_allows_completion() {
        let shim = HarnessCliShim::new(ShimMode::HeadlessJson);
        let cwd = workdir(&shim);
        let claude = ClaudeAdapter;

        let response = tokio::time::timeout(
            Duration::from_secs(2),
            execute_adapter_with_role(
                &claude,
                HarnessKind::Claude,
                Some(HarnessRole::WorkflowReview),
                &cwd,
                HarnessOptions::default(),
                StepMode::ReadOnly,
                PermissionPosture::ReadOnly,
                Duration::ZERO,
            ),
        )
        .await
        .expect("zero timeout should not hang")
        .unwrap();

        assert_eq!(
            response.output,
            Some(HarnessOutput::Json(
                json!({"harness": "claude", "ok": true})
            ))
        );
    }

    #[cfg(not(windows))]
    #[tokio::test(flavor = "current_thread")]
    async fn headless_pty_nonzero_after_json_rejects_artifact() {
        let shim = HarnessCliShim::new(ShimMode::HeadlessNonzeroAfterJson);
        let cwd = workdir(&shim);
        let claude = ClaudeAdapter;

        let error = execute_adapter_with_role(
            &claude,
            HarnessKind::Claude,
            Some(HarnessRole::WorkflowReview),
            &cwd,
            HarnessOptions::default(),
            StepMode::ReadOnly,
            PermissionPosture::ReadOnly,
            Duration::from_secs(5),
        )
        .await
        .unwrap_err();

        let message = format!("{error:#}");
        assert!(message.contains("harness headless pty exited with status code 23"));
        assert!(!message.contains("output did not contain valid JSON"));
    }

    #[tokio::test]
    async fn fake_harnesses_simulate_codex_claude_antigravity_and_open_code() {
        let (_temp, cwd) = temp_utf8_dir();
        let fake = Arc::new(FakeHarnessAdapter::with_actions([
            ("codex".into(), vec![FakeAction::json(json!({"ok": true}))]),
            ("claude".into(), vec![FakeAction::json(json!({"ok": true}))]),
            (
                "antigravity".into(),
                vec![FakeAction::json(json!({"ok": true}))],
            ),
            (
                "opencode".into(),
                vec![FakeAction::json_with_effects(
                    json!({"ok": true}),
                    [FakeEffect::write_file(
                        "changed.txt".to_owned(),
                        "done".to_owned(),
                    )],
                )],
            ),
        ]));

        let mut map = HarnessAdapterMap::new();
        map.insert(HarnessKind::FakeCodex, fake.clone());
        map.insert(HarnessKind::FakeClaude, fake.clone());
        map.insert(HarnessKind::FakeAntigravity, fake.clone());
        map.insert(HarnessKind::FakeOpenCode, fake.clone());

        for (kind, step) in [
            (HarnessKind::FakeCodex, "codex"),
            (HarnessKind::FakeClaude, "claude"),
            (HarnessKind::FakeAntigravity, "antigravity"),
            (HarnessKind::FakeOpenCode, "opencode"),
        ] {
            map.execute(HarnessRequest {
                harness: kind,
                harness_role: None,
                step_id: step.into(),
                skill: None,
                skill_source: None,
                prompt: "test".into(),
                image_attachments: Vec::new(),
                cwd: cwd.clone(),
                output_schema: json!({}),
                output_format: StepArtifactFormat::Json,
                timeout: Duration::from_secs(1),
                mode: StepMode::ReadOnly,
                permission: PermissionPosture::ReadOnly,
                options: HarnessOptions::default(),
                execution: HarnessExecution::default(),
            })
            .await
            .unwrap();
        }

        assert_eq!(fake.calls(), ["codex", "claude", "antigravity", "opencode"]);
        assert_eq!(fs::read_to_string(cwd.join("changed.txt")).unwrap(), "done");
    }

    #[tokio::test]
    async fn fake_adapter_supports_outcomes_and_prompt_capture() {
        let (_temp, cwd) = temp_utf8_dir();
        let fake = FakeHarnessAdapter::with_actions([
            ("json".into(), vec![FakeAction::json(json!({"ok": true}))]),
            (
                "text".into(),
                vec![FakeAction::text("markdown result".to_owned())],
            ),
            (
                "invalid".into(),
                vec![FakeAction::invalid_json("not valid json".to_owned())],
            ),
            (
                "question".into(),
                vec![FakeAction::ask_user(HarnessUserQuestion {
                    question: "Pick one".to_owned(),
                    options: vec![UserQuestionOption {
                        label: "First".to_owned(),
                        description: "Use the first option.".to_owned(),
                        recommended: true,
                    }],
                    kind: HarnessQuestionKind::Clarification,
                })],
            ),
        ]);

        let request = |step_id: &str, output_format| HarnessRequest {
            harness: HarnessKind::FakeCodex,
            harness_role: None,
            step_id: step_id.to_owned(),
            skill: None,
            skill_source: None,
            prompt: "test".into(),
            image_attachments: Vec::new(),
            cwd: cwd.clone(),
            output_schema: json!({}),
            output_format,
            timeout: Duration::from_secs(1),
            mode: StepMode::ReadOnly,
            permission: PermissionPosture::ReadOnly,
            options: HarnessOptions::default(),
            execution: HarnessExecution::default(),
        };

        let json_response = fake
            .execute(request("json", StepArtifactFormat::Json))
            .await
            .unwrap();
        let text_response = fake
            .execute(request("text", StepArtifactFormat::Markdown))
            .await
            .unwrap();
        let invalid_response = fake
            .execute(request("invalid", StepArtifactFormat::Json))
            .await
            .unwrap();
        let question_response = fake
            .execute(request("question", StepArtifactFormat::Markdown))
            .await
            .unwrap();

        assert_eq!(
            json_response.output,
            Some(HarnessOutput::Json(json!({"ok": true})))
        );
        assert_eq!(
            text_response.output,
            Some(HarnessOutput::Markdown("markdown result".to_owned()))
        );
        assert_eq!(invalid_response.stdout, "not valid json");
        assert_eq!(
            question_response
                .user_question
                .as_ref()
                .map(|question| question.question.as_str()),
            Some("Pick one")
        );

        let requests = fake.requests();
        let prompts = [
            json_response.final_prompt.as_deref(),
            text_response.final_prompt.as_deref(),
            invalid_response.final_prompt.as_deref(),
            question_response.final_prompt.as_deref(),
        ];
        for (request, prompt) in requests.iter().zip(prompts) {
            assert_eq!(Some(request.prompt.as_str()), prompt);
        }
        assert!(
            requests[0]
                .prompt
                .trim_end()
                .ends_with(HEADLESS_RESPONSE_MARKER)
        );
        assert!(
            requests[1]
                .prompt
                .trim_end()
                .ends_with(HEADLESS_MARKDOWN_END_MARKER)
        );
    }

    #[tokio::test]
    async fn fake_adapter_runs_effects_in_order_before_json_outcome() {
        let (_temp, cwd) = temp_utf8_dir();
        let transcript_path = cwd.join("transcript.log");
        let fake = FakeHarnessAdapter::with_actions([(
            "effects".into(),
            vec![FakeAction::json_with_effects(
                json!({"ok": true}),
                [
                    FakeEffect::write_file("ordered.txt".to_owned(), "first".to_owned()),
                    FakeEffect::write_file("ordered.txt".to_owned(), "second".to_owned()),
                    FakeEffect::idle_recovery_note("idle recovery".to_owned()),
                ],
            )],
        )]);

        let response = fake
            .execute(HarnessRequest {
                harness: HarnessKind::FakeCodex,
                harness_role: None,
                step_id: "effects".into(),
                skill: None,
                skill_source: None,
                prompt: "test".into(),
                image_attachments: Vec::new(),
                cwd: cwd.clone(),
                output_schema: json!({}),
                output_format: StepArtifactFormat::Json,
                timeout: Duration::from_secs(1),
                mode: StepMode::ReadOnly,
                permission: PermissionPosture::ReadOnly,
                options: HarnessOptions::default(),
                execution: HarnessExecution {
                    output: HarnessExecutionOutput::new(
                        None,
                        None,
                        None,
                        Some(transcript_path.clone()),
                    ),
                    ..HarnessExecution::default()
                },
            })
            .await
            .unwrap();

        assert_eq!(
            response.output,
            Some(HarnessOutput::Json(json!({"ok": true})))
        );
        assert_eq!(
            fs::read_to_string(cwd.join("ordered.txt")).unwrap(),
            "second"
        );
        assert_eq!(
            fs::read_to_string(transcript_path).unwrap(),
            "idle recovery\n{\"ok\":true}"
        );
    }

    #[tokio::test]
    async fn fake_adapter_streams_log_events_and_log_files() {
        let (_temp, cwd) = temp_utf8_dir();
        let fake = FakeHarnessAdapter::with_actions([(
            "plan".into(),
            vec![FakeAction::stream(
                vec!["first\n".into(), "second\n".into()],
                vec!["warn\n".into()],
                json!({"ok": true}),
            )],
        )]);
        let (tx, mut rx) = mpsc::unbounded_channel();
        let stdout_path = cwd.join("plan.stdout");
        let stderr_path = cwd.join("plan.stderr");
        let transcript_path = cwd.join("transcript.log");

        let response = fake
            .execute(HarnessRequest {
                harness: HarnessKind::FakeCodex,
                harness_role: None,
                step_id: "plan".into(),
                skill: None,
                skill_source: None,
                prompt: "test".into(),
                image_attachments: Vec::new(),
                cwd: cwd.clone(),
                output_schema: json!({}),
                output_format: StepArtifactFormat::Json,
                timeout: Duration::from_secs(1),
                mode: StepMode::ReadOnly,
                permission: PermissionPosture::ReadOnly,
                options: HarnessOptions::default(),
                execution: HarnessExecution::new(
                    HarnessExecutionControl::new(CancellationToken::new(), 2),
                    HarnessExecutionOutput::new(
                        Some(tx),
                        Some(stdout_path.clone()),
                        Some(stderr_path.clone()),
                        Some(transcript_path.clone()),
                    ),
                    HarnessExecutionTerminal::default(),
                    HarnessExecutionWorkspace::default(),
                ),
            })
            .await
            .unwrap();

        assert!(response.stdout.contains("first"));
        assert!(response.stdout.contains(r#"{"ok":true}"#));
        assert_eq!(fs::read_to_string(stdout_path).unwrap(), response.stdout);
        assert_eq!(fs::read_to_string(stderr_path).unwrap(), "warn\n");
        assert!(!transcript_path.exists());

        let mut events = Vec::new();
        while let Ok(event) = rx.try_recv() {
            events.push(event);
        }
        assert!(events.iter().any(|event| {
            matches!(event, HarnessStreamEvent::Stdout { chunk, .. } if chunk == "first\n")
        }));
        assert!(events.iter().any(|event| {
            matches!(event, HarnessStreamEvent::Stderr { chunk, .. } if chunk == "warn\n")
        }));
    }
}
