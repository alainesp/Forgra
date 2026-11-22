#[path = "fake_harness/acp.rs"]
mod acp;
use acp::run_fake_acp;
use std::env;
use std::ffi::OsStr;
use std::fs::{self, OpenOptions};
use std::io::{BufRead, IsTerminal, Read, Write};
use std::path::Path;
use std::thread;
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use serde_json::{Value, json};

use super::{
    FAKE_CODEX_PLAN_QUESTION_ENV, FAKE_INTERACTIVE_HOLD_ENV, GENERATED_COMMIT_BODY,
    GENERATED_COMMIT_SUBJECT, PLAN_MARKDOWN, PROBE_IMPLEMENTATION_CONTENT,
    PROBE_IMPLEMENTATION_FILE, REVISED_PLAN_MARKDOWN, bounded_text, now_rfc3339,
};

pub(super) const FAKE_CODEX_FLOOD_PROMPT: &str = "FORGRA_PROBE_CODEX_FLOOD";
pub(super) const FAKE_CODEX_FLOOD_LINES: usize = 2_000;
pub(super) const FAKE_CODEX_POWERSHELL_PROMPT: &str = "FORGRA_PROBE_CODEX_POWERSHELL";
pub(super) const FAKE_CODEX_POWERSHELL_PAYLOAD_MARKER: &str = "FORGRA_POWERSHELL_DISPLAY_PAYLOAD";
pub(super) const FAKE_CODEX_POWERSHELL_COMMAND: &str = r#""C:\Users\alainesp\AppData\Local\Microsoft\WindowsApps\pwsh.exe" -Command 'Write-Output FORGRA_POWERSHELL_DISPLAY_PAYLOAD; rg -n "''^'"\s*//|"'^'"\s*#\[test\] +\" src; "'$global:LASTEXITCODE=0'"#;

pub(super) fn maybe_run() -> Result<bool> {
    let argv0 = env::args_os().next().unwrap_or_default();
    let stem = Path::new(&argv0)
        .file_stem()
        .and_then(OsStr::to_str)
        .unwrap_or_default()
        .to_ascii_lowercase();
    if !matches!(stem.as_str(), "codex" | "claude" | "agy" | "opencode") {
        return Ok(false);
    }

    let args = env::args().skip(1).collect::<Vec<_>>();
    let joined = args.join("\n");
    let record_path = env::var_os("FORGRA_FAKE_AGENT_RECORDS")
        .ok_or_else(|| anyhow!("FORGRA_FAKE_AGENT_RECORDS is required for fake harness shim"))?;

    if stem == "agy" && args.first().is_some_and(|arg| arg == "acp") {
        if args.iter().any(|a| a == "--help") {
            println!("agy acp");
            return Ok(true);
        }
        record_fake_harness_invocation(&record_path, &stem, &args, &joined, "")?;
        run_fake_acp()?;
        return Ok(true);
    }
    if is_codex_app_server_command(&stem, &args) {
        record_fake_harness_invocation(&record_path, &stem, &args, &joined, "")?;
        run_fake_codex_app_server()?;
        return Ok(true);
    }

    if should_hold_fake_interactive(&stem, &args) {
        record_fake_harness_invocation(&record_path, &stem, &args, &joined, "")?;
        simulate_fake_interactive_hold(&stem)?;
        return Ok(true);
    }

    let stdin = read_fake_harness_stdin(&stem, &args)?;
    let prompt = fake_harness_prompt_text(&args, &stdin);
    record_fake_harness_invocation(&record_path, &stem, &args, &prompt, &stdin)?;

    let output = fake_harness_output(&stem, &args, &stdin)?;
    apply_fake_implementation_mutation(&output)?;
    print!("{}", output.stdout);
    if !output.stdout.ends_with('\n') {
        println!();
    }
    Ok(true)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct FakeHarnessOutput {
    pub(super) stdout: String,
    pub(super) mutate: bool,
}

impl FakeHarnessOutput {
    fn text(text: impl Into<String>) -> Self {
        Self {
            stdout: text.into(),
            mutate: false,
        }
    }

    fn json(value: Value, mutate: bool) -> Result<Self> {
        Ok(Self {
            stdout: serde_json::to_string(&value)?,
            mutate,
        })
    }

    fn with_noise(mut self) -> Self {
        self.stdout = format!("fake harness noise before final JSON\n{}", self.stdout);
        self
    }

    #[cfg(test)]
    pub(super) fn value(&self) -> Option<Value> {
        parse_fake_harness_json_output(&self.stdout)
    }
}

fn read_fake_harness_stdin(harness: &str, args: &[String]) -> Result<String> {
    if std::io::stdin().is_terminal() {
        if harness == "agy" && is_fake_interactive_hold_command(harness, args) {
            let mut stdin = String::new();
            std::io::stdin()
                .lock()
                .read_line(&mut stdin)
                .context("reading fake interactive Antigravity prompt")?;
            return Ok(stdin);
        }
        return Ok(String::new());
    }
    let mut stdin = String::new();
    std::io::stdin()
        .read_to_string(&mut stdin)
        .context("reading fake harness stdin")?;
    Ok(stdin)
}

fn is_codex_app_server_command(harness: &str, args: &[String]) -> bool {
    harness == "codex" && args == ["app-server", "--stdio"]
}

fn run_fake_codex_app_server() -> Result<()> {
    let stdin = std::io::stdin();
    let mut lines = stdin.lock().lines();
    let mut stdout = std::io::stdout();
    let mut turn_start_count = 0_u32;
    let mut current_service_tier = "default".to_owned();
    while let Some(line) = lines.next() {
        let line = line.context("reading fake codex app-server stdin")?;
        let Ok(request) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let Some(method) = request.get("method").and_then(Value::as_str) else {
            continue;
        };
        let id = request.get("id").cloned();
        match method {
            "initialize" => {
                write_codex_app_response(
                    &mut stdout,
                    id,
                    json!({
                        "userAgent": "codex-app-server 0.0.0-forgra-probe",
                        "codexHome": ".forgra/fake-codex",
                        "platformFamily": std::env::consts::FAMILY,
                        "platformOs": std::env::consts::OS
                    }),
                )?;
            }
            "account/read" => {
                write_codex_app_response(
                    &mut stdout,
                    id,
                    json!({
                        "account": {
                            "type": "chatgpt",
                            "email": "probe@example.com",
                            "planType": "pro"
                        },
                        "requiresOpenaiAuth": true
                    }),
                )?;
            }
            "account/rateLimits/read" => {
                write_codex_app_response(
                    &mut stdout,
                    id,
                    json!({
                        "rateLimits": {
                            "primary": { "usedPercent": 1, "windowDurationMins": 300 },
                            "secondary": { "usedPercent": 2, "windowDurationMins": 10080 }
                        },
                        "rateLimitResetCredits": {
                            "availableCount": 2
                        }
                    }),
                )?;
            }
            "config/read" => {
                write_codex_app_response(
                    &mut stdout,
                    id,
                    json!({
                        "config": { "service_tier": null },
                        "origins": {}
                    }),
                )?;
            }
            "model/list" => {
                write_codex_app_response(
                    &mut stdout,
                    id,
                    json!({
                        "data": [{
                            "id": "gpt-6.2-astra",
                            "model": "gpt-6.2-astra",
                            "displayName": "GPT-6.2 Astra",
                            "hidden": false,
                            "supportedReasoningEfforts": [
                                { "reasoningEffort": "low", "description": "low" },
                                { "reasoningEffort": "medium", "description": "medium" },
                                { "reasoningEffort": "high", "description": "high" },
                                { "reasoningEffort": "xhigh", "description": "xhigh" },
                                { "reasoningEffort": "max", "description": "max" },
                                { "reasoningEffort": "ultra", "description": "ultra" }
                            ],
                            "defaultReasoningEffort": "medium",
                            "isDefault": true,
                            "inputModalities": ["text", "image"],
                            "serviceTiers": [{
                                "id": "fast",
                                "name": "Fast",
                                "description": "Fast service"
                            }]
                        }],
                        "nextCursor": null
                    }),
                )?;
            }
            "thread/start" | "thread/resume" => {
                current_service_tier = request
                    .get("params")
                    .and_then(|params| params.get("serviceTier"))
                    .and_then(Value::as_str)
                    .map(|tier| {
                        if tier.eq_ignore_ascii_case("fast") {
                            "priority"
                        } else {
                            tier
                        }
                    })
                    .unwrap_or("default")
                    .to_owned();
                write_codex_app_response(
                    &mut stdout,
                    id,
                    json!({
                        "thread": {
                            "id": "probe-thread",
                            "sessionId": "probe-session",
                            "preview": "probe",
                            "ephemeral": true,
                            "status": { "type": "idle" },
                            "turns": []
                        },
                        "serviceTier": current_service_tier
                    }),
                )?;
            }
            "thread/unsubscribe" | "turn/interrupt" => {
                write_codex_app_response(&mut stdout, id, json!({}))?;
            }
            "turn/start" => {
                turn_start_count += 1;
                let turn_id = format!("probe-turn-{turn_start_count}");
                write_codex_app_response(
                    &mut stdout,
                    id,
                    json!({
                        "turn": {
                            "id": turn_id.as_str(),
                            "items": [],
                            "itemsView": "full",
                            "status": "inProgress",
                            "error": null
                        }
                    }),
                )?;
                write_fake_codex_turn(
                    &mut stdout,
                    &request,
                    &mut lines,
                    &turn_id,
                    turn_start_count,
                    &current_service_tier,
                )?;
            }
            "initialized" => {}
            _ => {
                write_codex_app_error(
                    &mut stdout,
                    id,
                    -32601,
                    &format!("fake probe does not support {method}"),
                )?;
            }
        }
    }
    Ok(())
}

fn write_codex_app_response(
    stdout: &mut impl Write,
    id: Option<Value>,
    result: Value,
) -> Result<()> {
    let Some(id) = id else {
        return Ok(());
    };
    write_codex_app_json_line(
        stdout,
        json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": result
        }),
    )
}

fn write_codex_app_error(
    stdout: &mut impl Write,
    id: Option<Value>,
    code: i64,
    message: &str,
) -> Result<()> {
    let Some(id) = id else {
        return Ok(());
    };
    write_codex_app_json_line(
        stdout,
        json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": {
                "code": code,
                "message": message
            }
        }),
    )
}

fn write_codex_app_json_line(stdout: &mut impl Write, value: Value) -> Result<()> {
    writeln!(stdout, "{}", serde_json::to_string(&value)?)?;
    stdout.flush()?;
    Ok(())
}

fn write_fake_codex_turn(
    stdout: &mut impl Write,
    request: &Value,
    lines: &mut std::io::Lines<std::io::StdinLock<'_>>,
    turn_id: &str,
    turn_start_count: u32,
    service_tier: &str,
) -> Result<()> {
    let params = request.get("params").unwrap_or(&Value::Null);
    let prompt = codex_app_turn_prompt(params);
    let has_output_schema = params.get("outputSchema").is_some();
    if !has_output_schema && env::var_os(FAKE_CODEX_PLAN_QUESTION_ENV).is_some() {
        write_fake_codex_user_input_request(stdout, lines)?;
    }
    let schema_title = params
        .get("outputSchema")
        .and_then(schema_title_from_value)
        .or_else(|| schema_title_from_embedded_prompt(&prompt));
    let output = if prompt.contains(FAKE_CODEX_POWERSHELL_PROMPT) {
        FakeHarnessOutput::text("PowerShell display probe complete")
    } else if has_output_schema || schema_title.is_some() {
        fake_json_output_for_schema(schema_title.as_deref())?
    } else if prompt.contains("Plan revision request") {
        FakeHarnessOutput::text(REVISED_PLAN_MARKDOWN)
    } else if codex_app_turn_is_plan(params) || prompt.to_ascii_lowercase().contains("plan") {
        FakeHarnessOutput::text(PLAN_MARKDOWN)
    } else {
        fake_json_output_for_schema(None)?
    };
    apply_fake_implementation_mutation(&output)?;
    let text = output.stdout;
    if prompt.contains(FAKE_CODEX_POWERSHELL_PROMPT) {
        write_fake_codex_powershell_command(stdout, turn_id)?;
        write_codex_app_json_line(
            stdout,
            json!({
                "jsonrpc": "2.0",
                "method": "item/agentMessage/delta",
                "params": {
                    "threadId": "probe-thread",
                    "turnId": turn_id,
                    "itemId": "probe-item",
                    "delta": text
                }
            }),
        )?;
    } else if prompt.contains(FAKE_CODEX_FLOOD_PROMPT) {
        write_fake_codex_flood(stdout, turn_id)?;
    } else {
        write_codex_app_json_line(
            stdout,
            json!({
                "jsonrpc": "2.0",
                "method": "item/agentMessage/delta",
                "params": {
                    "threadId": "probe-thread",
                    "turnId": turn_id,
                    "itemId": "probe-item",
                    "delta": text
                }
            }),
        )?;
    }
    write_codex_app_json_line(
        stdout,
        json!({
            "jsonrpc": "2.0",
            "method": "thread/tokenUsage/updated",
            "params": {
                "threadId": "probe-thread",
                "turnId": turn_id,
                "tokenUsage": {
                    "total": {
                        "inputTokens": u64::from(turn_start_count) * 4_000,
                        "cachedInputTokens": u64::from(turn_start_count) * 1_000,
                        "cacheWriteInputTokens": 0,
                        "outputTokens": u64::from(turn_start_count) * 500
                    },
                    "last": {
                        "inputTokens": 4_000,
                        "cachedInputTokens": 1_000,
                        "cacheWriteInputTokens": 0,
                        "outputTokens": 500,
                        "model": "gpt-6.2-astra",
                        "serviceTier": service_tier
                    }
                }
            }
        }),
    )?;
    write_codex_app_json_line(
        stdout,
        json!({
            "jsonrpc": "2.0",
            "method": "turn/completed",
            "params": {
                "threadId": "probe-thread",
                "turn": {
                    "id": turn_id,
                    "items": [{
                        "type": "agentMessage",
                        "id": "probe-item",
                        "text": text
                    }],
                    "itemsView": "full",
                    "status": "completed",
                    "error": null,
                    "startedAt": 0,
                    "completedAt": 1,
                    "durationMs": 1
                }
            }
        }),
    )?;
    Ok(())
}

fn write_fake_codex_powershell_command(stdout: &mut impl Write, turn_id: &str) -> Result<()> {
    write_codex_app_json_line(
        stdout,
        json!({
            "jsonrpc": "2.0",
            "method": "item/started",
            "params": {
                "threadId": "probe-thread",
                "turnId": turn_id,
                "item": {
                    "type": "commandExecution",
                    "id": "probe-powershell-command",
                    "command": FAKE_CODEX_POWERSHELL_COMMAND
                }
            }
        }),
    )?;
    write_codex_app_json_line(
        stdout,
        json!({
            "jsonrpc": "2.0",
            "method": "item/commandExecution/outputDelta",
            "params": {
                "threadId": "probe-thread",
                "turnId": turn_id,
                "itemId": "probe-powershell-command",
                "command": FAKE_CODEX_POWERSHELL_COMMAND,
                "delta": "PowerShell probe output\n"
            }
        }),
    )?;
    write_codex_app_json_line(
        stdout,
        json!({
            "jsonrpc": "2.0",
            "method": "item/completed",
            "params": {
                "threadId": "probe-thread",
                "turnId": turn_id,
                "item": {
                    "type": "commandExecution",
                    "id": "probe-powershell-command",
                    "command": FAKE_CODEX_POWERSHELL_COMMAND,
                    "aggregated_output": "PowerShell probe output\n",
                    "exit_code": 0
                }
            }
        }),
    )
}

fn write_fake_codex_flood(stdout: &mut impl Write, turn_id: &str) -> Result<()> {
    for index in 0..FAKE_CODEX_FLOOD_LINES {
        write_codex_app_json_line(
            stdout,
            json!({
                "jsonrpc": "2.0",
                "method": "item/agentMessage/delta",
                "params": {
                    "threadId": "probe-thread",
                    "turnId": turn_id,
                    "itemId": "probe-flood-item",
                    "delta": format!("probe flood line {index:04}\n")
                }
            }),
        )?;
    }
    Ok(())
}

fn write_fake_codex_user_input_request(
    stdout: &mut impl Write,
    lines: &mut std::io::Lines<std::io::StdinLock<'_>>,
) -> Result<()> {
    let request_id = "probe-user-input";
    write_codex_app_json_line(
        stdout,
        json!({
            "jsonrpc": "2.0",
            "id": request_id,
            "method": "item/tool/requestUserInput",
            "params": {
                "questions": [{
                    "id": "staged_action",
                    "header": "Question 1/1",
                    "question": "For staged rows in the Git pane, what should the new second action do?",
                    "isOther": true,
                    "options": [
                        {
                            "label": "Remove duplicate",
                            "description": "Delete the repeated unstage action and keep staged rows non-destructive."
                        },
                        {
                            "label": "Discard changes",
                            "description": "Revert the file contents back to HEAD and unstage it if needed."
                        }
                    ]
                }]
            }
        }),
    )?;
    for line in lines.by_ref() {
        let line = line.context("reading fake codex app-server user-input response")?;
        let Ok(response) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        if response.get("id").and_then(Value::as_str) == Some(request_id) {
            return Ok(());
        }
    }
    bail!("fake Codex app-server did not receive user-input response")
}

fn codex_app_turn_prompt(params: &Value) -> String {
    params
        .get("input")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|item| {
            item.get("text")
                .and_then(Value::as_str)
                .or_else(|| item.get("name").and_then(Value::as_str))
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub(super) fn codex_app_turn_is_plan(params: &Value) -> bool {
    params
        .get("collaborationMode")
        .and_then(|mode| mode.get("mode"))
        .and_then(Value::as_str)
        == Some("plan")
}

fn fake_harness_prompt_text(args: &[String], stdin: &str) -> String {
    match (args.last(), stdin.is_empty()) {
        (Some(last), false) if last == "-" => stdin.to_owned(),
        (_, false) => format!("{}\n<stdin>\n{stdin}", args.join("\n")),
        _ => args.join("\n"),
    }
}

pub(super) fn fake_harness_output(
    harness: &str,
    args: &[String],
    stdin: &str,
) -> Result<FakeHarnessOutput> {
    if harness == "codex" {
        bail!("fake Codex only supports app-server --stdio");
    }
    if is_version_command(args) {
        return Ok(FakeHarnessOutput::text(fake_version_output(harness)));
    }
    if harness == "opencode" && args == ["models", "--verbose"] {
        return FakeHarnessOutput::json(fake_opencode_models(), false);
    }
    if harness == "agy" && args == ["models"] {
        return Ok(FakeHarnessOutput::text(fake_antigravity_models()));
    }

    let joined = fake_harness_prompt_text(args, stdin);
    let lower = joined.to_ascii_lowercase();
    if is_markdown_plan_command(harness, args, &lower) {
        return Ok(FakeHarnessOutput::text(PLAN_MARKDOWN));
    }

    if is_headless_json_command(harness, args) {
        let schema_title = schema_title_from_args(args, Some(&joined))?;
        let output = fake_json_output_for_schema(schema_title.as_deref())?;
        return Ok(output.with_noise());
    }

    let schema_title = schema_title_from_args(args, Some(&joined))?;
    fake_json_output_for_schema(schema_title.as_deref())
}

fn is_version_command(args: &[String]) -> bool {
    matches!(
        args,
        [flag] if flag == "--version" || flag == "-V" || flag == "version"
    )
}

fn fake_version_output(harness: &str) -> String {
    match harness {
        "codex" => "codex-cli 0.0.0-probe\n".to_owned(),
        "claude" => "claude-code 0.0.0-forgra-probe\n".to_owned(),
        "agy" => "agy 0.0.0-forgra-probe\n".to_owned(),
        "opencode" => "opencode 0.0.0-forgra-probe\n".to_owned(),
        _ => format!("{harness} 0.0.0-forgra-probe\n"),
    }
}

fn fake_antigravity_models() -> String {
    "Gemini Probe (High)\nGemini Probe (Low)\n".to_owned()
}

fn fake_opencode_models() -> Value {
    json!({
        "models": [
            {
                "id": "probe-model",
                "name": "Probe Model",
                "provider": { "id": "probe" },
                "default": true,
                "variants": ["low", "medium", "high"]
            }
        ]
    })
}

fn should_hold_fake_interactive(harness: &str, args: &[String]) -> bool {
    let Ok(requested) = env::var(FAKE_INTERACTIVE_HOLD_ENV) else {
        return false;
    };
    (matches!(requested.as_str(), "1" | "all") || requested == harness)
        && is_fake_interactive_hold_command(harness, args)
}

pub(super) fn is_fake_interactive_hold_command(harness: &str, args: &[String]) -> bool {
    if is_version_command(args) || is_model_catalog_command(harness, args) {
        return false;
    }
    if is_codex_app_server_command(harness, args) {
        return false;
    }
    let joined = args.join("\n");
    let lower = joined.to_ascii_lowercase();
    if is_markdown_plan_command(harness, args, &lower) {
        return false;
    }

    match harness {
        "codex" => false,
        "claude" => !args.iter().any(|arg| {
            matches!(
                arg.as_str(),
                "-p" | "--output-format" | "--json-schema" | "--output-schema"
            )
        }),
        "agy" => true,
        "opencode" => {
            args.iter().any(|arg| arg == "--interactive")
                && !args.iter().any(|arg| {
                    matches!(
                        arg.as_str(),
                        "--format" | "--json-schema" | "--output-schema"
                    )
                })
        }
        _ => false,
    }
}

fn is_model_catalog_command(harness: &str, args: &[String]) -> bool {
    (harness == "opencode" && args == ["models", "--verbose"])
        || (harness == "agy" && args == ["models"])
}

fn simulate_fake_interactive_hold(harness: &str) -> Result<()> {
    println!("fake {harness} interactive session holding");
    std::io::stdout().flush()?;
    loop {
        thread::sleep(Duration::from_secs(60));
    }
}

fn is_markdown_plan_command(harness: &str, args: &[String], lower: &str) -> bool {
    match harness {
        "claude" => {
            args.iter().any(|arg| arg == "--permission-mode")
                && args.iter().any(|arg| arg == "plan")
                && !args.iter().any(|arg| arg == "--output-format")
        }
        "opencode" => {
            args.iter().any(|arg| arg == "--agent")
                && args.iter().any(|arg| arg == "plan")
                && !args.iter().any(|arg| arg == "--format")
        }
        _ => {
            lower.contains("create a concrete implementation plan")
                && !args.iter().any(|arg| arg == "--json")
                && !args.iter().any(|arg| arg == "--format")
                && !args.iter().any(|arg| arg == "--output-format")
        }
    }
}

fn is_headless_json_command(harness: &str, args: &[String]) -> bool {
    match harness {
        "claude" => !args.iter().any(|arg| {
            matches!(
                arg.as_str(),
                "exec" | "-p" | "--json" | "--output-schema" | "--json-schema"
            )
        }),
        "opencode" => args.iter().any(|arg| arg == "--interactive"),
        _ => false,
    }
}

pub(super) fn schema_title_from_args(
    args: &[String],
    prompt_text: Option<&str>,
) -> Result<Option<String>> {
    for (index, arg) in args.iter().enumerate() {
        if arg == "--output-schema" {
            let Some(path) = args.get(index + 1) else {
                bail!("--output-schema requires a path");
            };
            let text = fs::read_to_string(path)
                .with_context(|| format!("reading fake harness schema file {path}"))?;
            return Ok(schema_title_from_json_text(&text));
        }
        if arg == "--json-schema" {
            let Some(schema) = args.get(index + 1) else {
                bail!("--json-schema requires a value");
            };
            return Ok(schema_title_from_json_text(schema));
        }
    }

    let prompt_text = prompt_text.unwrap_or_else(|| args.last().map_or("", String::as_str));
    Ok(schema_title_from_embedded_prompt(prompt_text))
}

fn schema_title_from_json_text(text: &str) -> Option<String> {
    serde_json::from_str::<Value>(text)
        .ok()
        .and_then(|value| schema_title_from_value(&value))
}

fn schema_title_from_embedded_prompt(text: &str) -> Option<String> {
    json_object_blocks(text)
        .into_iter()
        .filter_map(|block| serde_json::from_str::<Value>(&block).ok())
        .filter_map(|value| schema_title_from_value(&value))
        .next()
}

fn schema_title_from_value(value: &Value) -> Option<String> {
    value
        .get("title")
        .and_then(Value::as_str)
        .map(str::to_owned)
}

fn json_object_blocks(text: &str) -> Vec<String> {
    let mut blocks = Vec::new();
    let mut start = None;
    let mut depth = 0_u32;
    let mut in_string = false;
    let mut escaped = false;
    for (index, ch) in text.char_indices() {
        if in_string {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            continue;
        }
        match ch {
            '"' => in_string = true,
            '{' => {
                if depth == 0 {
                    start = Some(index);
                }
                depth += 1;
            }
            '}' if depth > 0 => {
                depth -= 1;
                if depth == 0
                    && let Some(start) = start.take()
                {
                    blocks.push(text[start..index + ch.len_utf8()].to_owned());
                }
            }
            _ => {}
        }
    }
    blocks
}

#[cfg(test)]
fn parse_fake_harness_json_output(stdout: &str) -> Option<Value> {
    stdout
        .lines()
        .rev()
        .find_map(|line| serde_json::from_str::<Value>(line.trim()).ok())
}

fn fake_json_output_for_schema(schema_title: Option<&str>) -> Result<FakeHarnessOutput> {
    let mutate = schema_title == Some("ImplementationResult");
    FakeHarnessOutput::json(fake_json_value_for_schema(schema_title), mutate)
}

fn fake_json_value_for_schema(schema_title: Option<&str>) -> Value {
    match schema_title {
        Some("ImplementationResult") => json!({
            "summary": "fake probe implementation completed",
            "validation_summary": "fake probe implementation did not run external tests",
            "changed_files": [PROBE_IMPLEMENTATION_FILE],
            "file_line_stats": null,
            "patch_artifact": null
        }),
        Some("ReviewResultV2") => json!({"blockers": []}),
        Some("ReviewResult") => json!({
            "verdict": "pass",
            "findings": [],
            "summary": "fake probe review passed"
        }),
        Some("CommitMessage" | "QueueCommitMessage") => json!({
            "subject": GENERATED_COMMIT_SUBJECT,
            "body": GENERATED_COMMIT_BODY
        }),
        _ => json!({
            "summary": "fake probe response",
            "steps": ["record prompt", "make deterministic fixture change"],
            "risks": [],
            "required_checks": ["git status --short"]
        }),
    }
}

fn apply_fake_implementation_mutation(output: &FakeHarnessOutput) -> Result<()> {
    if output.mutate {
        fs::write(PROBE_IMPLEMENTATION_FILE, PROBE_IMPLEMENTATION_CONTENT)
            .context("writing fake implementation change")?;
    }
    Ok(())
}

fn record_fake_harness_invocation(
    record_path: &OsStr,
    harness: &str,
    args: &[String],
    prompt: &str,
    stdin: &str,
) -> Result<()> {
    if let Some(parent) = Path::new(record_path).parent() {
        fs::create_dir_all(parent)?;
    }
    let cwd = env::current_dir()?.display().to_string();
    let record = json!({
        "harness": harness,
        "cwd": cwd,
        "args": args,
        "prompt_excerpt": bounded_text(prompt, 4000),
        "stdin_excerpt": bounded_text(stdin, 4000),
        "timestamp_utc": now_rfc3339(),
    });
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(record_path)?;
    writeln!(file, "{}", serde_json::to_string(&record)?)?;
    Ok(())
}
