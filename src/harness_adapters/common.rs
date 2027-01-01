use super::deps::*;
use super::*;
use crate::harness_output::append_bytes_lossless;

/// Typed effort-selection failure shared by every adapter. Review-effort
/// rejection keys off this type first and only falls back to message
/// phrases for errors raised outside Forgra's adapters.
#[derive(Debug)]
#[allow(dead_code)] // harness/model/effort payload for caller diagnostics
pub(crate) struct EffortUnavailableError {
    pub harness: HarnessKind,
    pub model: Option<String>,
    pub effort: String,
    message: String,
}

impl EffortUnavailableError {
    pub(crate) fn new(
        harness: HarnessKind,
        model: Option<String>,
        effort: impl Into<String>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            harness,
            model,
            effort: effort.into(),
            message: message.into(),
        }
    }
}

impl std::fmt::Display for EffortUnavailableError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for EffortUnavailableError {}

/// Owned reporter for questions answered by `questions.auto_answer`. With a
/// live event channel the task runner records the transcript exchange and
/// step answer; otherwise the exchange is appended to the transcript log.
#[derive(Clone)]
pub(crate) struct AutoAnswerRecorder {
    sender: Option<tokio::sync::mpsc::UnboundedSender<HarnessStreamEvent>>,
    step_id: String,
    transcript_path: Option<Utf8PathBuf>,
}

impl AutoAnswerRecorder {
    pub(crate) fn new(request: &HarnessRequest) -> Self {
        Self {
            sender: request.execution.output.event_sender.clone(),
            step_id: request.step_id.clone(),
            transcript_path: request.execution.output.transcript_log_path.clone(),
        }
    }

    pub(crate) fn record(
        &self,
        question: HarnessUserQuestion,
        answer: HarnessLiveAnswer,
    ) -> Result<()> {
        if let Some(sender) = &self.sender {
            // A closed receiver means the run is already ending.
            let _ = sender.send(HarnessStreamEvent::AutoAnsweredQuestion {
                step_id: self.step_id.clone(),
                question: Box::new(question),
                answer,
            });
        } else if let Some(path) = &self.transcript_path {
            let (event, _) = crate::user_questions::auto_answer_exchange(&question, &answer);
            crate::harness_output::append_bytes_lossless_blocking(
                path,
                crate::artifacts::encode_transcript_event(&event)?.as_bytes(),
            )?;
        }
        Ok(())
    }
}

pub(super) fn harness_idle_recovery_prompt(
    request: &HarnessRequest,
    original_prompt: &str,
) -> Result<String> {
    crate::prompt_catalog::PromptCatalog::load_for_target(&request.cwd)?.render(
        "transport.idle_recovery",
        request.execution.workspace.prompt_snapshot.as_deref(),
        &crate::prompt_catalog::PromptValues::new().with("prompt", original_prompt),
    )
}

pub(super) fn harness_idle_recovery_continuation(request: &HarnessRequest) -> Result<String> {
    crate::prompt_catalog::PromptCatalog::load_for_target(&request.cwd)?.render(
        "transport.idle_recovery",
        request.execution.workspace.prompt_snapshot.as_deref(),
        &crate::prompt_catalog::PromptValues::new(),
    )
}

pub(super) fn harness_idle_stall_error(
    harness: HarnessKind,
    idle_timeout: Duration,
    recoveries: u32,
) -> String {
    let silence = if harness == HarnessKind::Codex {
        "no meaningful progress"
    } else {
        "no harness data was received"
    };
    format!(
        "{} idle stall: {silence} for {}s after {} idle recovery attempt(s)",
        harness.display_name(),
        idle_timeout.as_secs(),
        recoveries
    )
}

pub(super) fn harness_idle_recovery_note(
    harness: HarnessKind,
    idle_timeout: Duration,
    recovery_index: u32,
    max_recoveries: u32,
    action: &str,
) -> String {
    let silence = if harness == HarnessKind::Codex {
        "no meaningful progress"
    } else {
        "no harness data received"
    };
    format!(
        "[forgra] {} idle recovery {}/{}: {silence} for {}s; {}.\n",
        harness.display_name(),
        recovery_index,
        max_recoveries,
        idle_timeout.as_secs(),
        action
    )
}

pub(super) async fn append_harness_stderr_note(request: &HarnessRequest, note: &str) -> Result<()> {
    request.execution.record_idle_recovery_note(note.trim());
    if let Some(path) = &request.execution.output.stderr_log_path {
        append_bytes_lossless(path, note.as_bytes()).await?;
    }
    if let Some(sender) = &request.execution.output.event_sender {
        let _ = sender.send(HarnessStreamEvent::Stderr {
            step_id: request.step_id.clone(),
            chunk: note.to_owned(),
        });
    } else if let Some(path) = &request.execution.output.transcript_log_path {
        append_bytes_lossless(path, note.as_bytes()).await?;
    }
    Ok(())
}

pub(super) fn prompt_with_schema(prompt: &str, schema: &Value) -> Result<String> {
    Ok(format!(
        "{prompt}\n\nRespond with JSON matching this schema:\n{}",
        serde_json::to_string_pretty(schema)?
    ))
}

pub(super) const PLAN_DIFFICULTY_OUTPUT_CONTRACT: &str = "Return exactly one JSON object with no Markdown fences or surrounding prose. Include only `difficulty` and `reason`. `difficulty` is one of `high`, `medium`, or `low`; `reason` is a non-empty string containing two or three complete sentences grounded in specific details of this plan. Do not include extra keys or schema metadata such as `title`, `type`, `properties`, or `additionalProperties`.";

pub(super) const PLAN_LABELING_OUTPUT_CONTRACT: &str = "Return exactly one JSON object with no Markdown fences or surrounding prose. Include only `labels`, an array of zero or more label names from the configured list. Do not include extra keys or schema metadata such as `title`, `type`, or `properties`.";

pub(super) fn prompt_with_plan_labeling_contract(prompt: &str) -> String {
    format!("{prompt}\n\n## Output Contract\n{PLAN_LABELING_OUTPUT_CONTRACT}")
}

pub(super) fn prompt_with_plan_difficulty_contract(
    prompt: &str,
    schema: &serde_json::Value,
) -> String {
    format!(
        "{prompt}\n\n## Output Contract\n{}",
        crate::artifacts::DifficultyContract::from_schema(schema)
            .instruction(PLAN_DIFFICULTY_OUTPUT_CONTRACT)
    )
}

pub(super) fn prompt_with_requested_skill(request: &HarnessRequest) -> Result<String> {
    let Some(skill_name) = request.skill.as_deref() else {
        return Ok(request.prompt.clone());
    };
    let skill = apply_skill_prompt(request.harness, Some(skill_name), "");
    crate::prompt_catalog::PromptCatalog::load_for_target(&request.cwd)?.render(
        "transport.skill",
        request.execution.workspace.prompt_snapshot.as_deref(),
        &crate::prompt_catalog::PromptValues::new()
            .with("skill", skill)
            .with("prompt", request.prompt.clone()),
    )
}

pub(super) fn prompt_with_attachment_manifest(
    request: &HarnessRequest,
    prompt: String,
) -> Result<String> {
    if request.image_attachments.is_empty() {
        return Ok(prompt);
    }
    let catalog = crate::prompt_catalog::PromptCatalog::load_for_target(&request.cwd)?;
    let image_attachments = request
        .image_attachments
        .iter()
        .map(|attachment| {
            format!(
                "- {} ({}x{}, {}): {}",
                attachment.name,
                attachment.width,
                attachment.height,
                format_bytes(attachment.size_bytes),
                attachment.path
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    catalog.render(
        "transport.image_attachments",
        request.execution.workspace.prompt_snapshot.as_deref(),
        &crate::prompt_catalog::PromptValues::new()
            .with("prompt", prompt)
            .with("image_attachments", image_attachments),
    )
}

fn format_bytes(bytes: u64) -> String {
    const KB: u64 = 1024;
    const MB: u64 = 1024 * KB;
    if bytes >= MB {
        format!("{:.1} MB", bytes as f64 / MB as f64)
    } else if bytes >= KB {
        format!("{:.1} KB", bytes as f64 / KB as f64)
    } else {
        format!("{bytes} B")
    }
}

pub(super) fn parse_harness_json(stdout: &str) -> Result<Option<Value>> {
    let trimmed = stdout.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }

    if let Ok(value) = serde_json::from_str::<Value>(trimmed) {
        return Ok(Some(value));
    }

    for line in trimmed.lines().rev() {
        if let Some(value) = parse_harness_json_line(line) {
            return Ok(Some(value));
        }
    }

    bail!("harness stdout did not contain valid JSON")
}

fn parse_harness_json_line(line: &str) -> Option<Value> {
    let line = line.trim();
    if line.is_empty() {
        return None;
    }
    let value: Value = serde_json::from_str(line).ok()?;
    if let Some(output) = codex_agent_message_output(&value) {
        return Some(output);
    }
    if is_codex_json_event(&value) {
        return None;
    }
    Some(value)
}

pub(super) fn codex_agent_message_output(event: &Value) -> Option<Value> {
    if event.get("type")?.as_str()? == "agent_message" {
        return event
            .get("text")?
            .as_str()
            .and_then(|text| serde_json::from_str(text).ok());
    }

    let item = event.get("item")?;
    (item.get("type")?.as_str()? == "agent_message")
        .then_some(())
        .and_then(|_| item.get("text")?.as_str())
        .and_then(|text| serde_json::from_str(text).ok())
}

pub(super) fn is_codex_json_event(value: &Value) -> bool {
    value
        .get("type")
        .and_then(Value::as_str)
        .is_some_and(|kind| {
            matches!(
                kind,
                "thread.started"
                    | "turn.started"
                    | "turn.completed"
                    | "turn.failed"
                    | "item.started"
                    | "item.completed"
                    | "error"
                    | "agent_message"
            )
        })
}
