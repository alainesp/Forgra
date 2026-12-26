use std::collections::BTreeSet;

use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::artifacts::TranscriptEvent;
#[cfg(test)]
use crate::artifacts::{
    TRANSCRIPT_CONTEXT_COMPACTION_BODY, TRANSCRIPT_CONTEXT_COMPACTION_METHOD,
    TRANSCRIPT_CONTEXT_COMPACTION_NAME,
};
use crate::command_display::{command_display_from_fields, json_value_display_text};

// A tool can emit output between two chunks of a different item, including
// halfway through the data URL scheme. Never share their redaction state.
#[derive(Default)]
pub(crate) struct ImageStreams {
    items: std::collections::HashMap<(String, Option<String>), DeltaStream>,
}

#[derive(Default)]
struct DeltaStream {
    filter: crate::log_redaction::ImageStream,
    event: Option<crate::artifacts::TranscriptEventMetadata>,
}

impl ImageStreams {
    pub(crate) fn filter(&mut self, method: &str, params: &Value, text: &str) -> String {
        let key = (method.to_owned(), codex_item_id(params));
        self.items.entry(key).or_default().filter.filter(text)
    }

    pub(crate) fn filter_event(
        &mut self,
        method: &str,
        params: &Value,
        event: &mut TranscriptEvent,
    ) {
        let stream = self
            .items
            .entry((method.into(), codex_item_id(params)))
            .or_default();
        stream.event = Some(event.metadata());
        *event.body_mut() = stream.filter.filter(event.body());
    }

    // A normal word can end in a partial signature. Publish that suffix
    // once the item ends, with the same metadata as its last delta.
    pub(crate) fn finish(
        &mut self,
        method: &str,
        params: &Value,
    ) -> Vec<(String, Option<crate::artifacts::TranscriptEventMetadata>)> {
        let mut events = Vec::new();
        if matches!(method, "item/completed" | "turn/completed") {
            let id = codex_item_id(params);
            self.items.retain(|(_, item), stream| {
                if method == "item/completed" && *item != id {
                    return true;
                }
                let tail = stream.filter.finish();
                if !tail.is_empty() {
                    events.push((tail, stream.event.take()));
                }
                false
            });
        }
        events
    }
}

pub(crate) fn codex_notification_transcript_event(
    method: &str,
    params: &Value,
    raw: &str,
) -> Option<TranscriptEvent> {
    match method {
        "item/autoApprovalReview/started" | "item/autoApprovalReview/completed" => {
            auto_review(method, params)
        }
        "item/agentMessage/delta" | "item/plan/delta" => params
            .get("delta")
            .and_then(Value::as_str)
            .map(TranscriptEvent::agent),
        "item/commandExecution/outputDelta"
        | "command/exec/outputDelta"
        | "process/outputDelta"
        | "item/fileChange/outputDelta" => codex_string_field(params, "delta")
            .or_else(|| codex_string_field(params, "output"))
            .map(|delta| {
                TranscriptEvent::tool_output(
                    Some(method.to_owned()),
                    codex_tool_output_name(method, params),
                    delta.to_owned(),
                )
                .with_item_id(codex_item_id(params))
                .with_command(codex_command_text(params))
            }),
        "warning" | "guardianWarning" | "configWarning" | "deprecationNotice" => {
            let message = codex_non_empty_string_field(params, "message");
            Some(TranscriptEvent::tool_output(
                Some(method.to_owned()),
                Some("warning".to_owned()),
                diagnostic_body(message, raw, "Warning"),
            ))
        }
        "turn/completed" => codex_turn_error_body(params, raw).map(|body| {
            TranscriptEvent::tool_output(Some(method.to_owned()), Some("error".to_owned()), body)
        }),
        "item/started" | "item/completed" | "rawResponseItem/completed" => {
            let item = codex_notification_item(params)?;
            if codex_item_is_reasoning(item) || codex_item_is_agent_or_plan_output(item) {
                return None;
            }
            if codex_item_is_command(item) {
                return Some(codex_command_lifecycle_event(method, params, item));
            }
            if let Some(error) = codex_item_error_body(item) {
                return Some(TranscriptEvent::tool_output(
                    Some(method.to_owned()),
                    Some("error".to_owned()),
                    error,
                ));
            }
            None
        }
        "error" => Some(TranscriptEvent::tool_output(
            Some(method.to_owned()),
            Some("error".to_owned()),
            codex_status_body(method, params, raw),
        )),
        _ => None,
    }
}

// The provider can echo shell arguments, stdin and rationale in the raw JSONL.
pub(crate) fn redact_review(value: &mut Value) {
    match value {
        Value::Object(map) => {
            for (key, v) in map {
                match key.as_str() {
                    "stdin" => *v = Value::String("[REDACTED]".into()),
                    "argv" if v.is_array() => {
                        let args = v
                            .as_array()
                            .unwrap()
                            .iter()
                            .filter_map(Value::as_str)
                            .map(str::to_owned)
                            .collect::<Vec<_>>();
                        *v = serde_json::json!(crate::log_redaction::redact_command_args(&args));
                    }
                    _ => redact_review(v),
                }
            }
        }
        Value::String(s) => *s = crate::log_redaction::redact_transcript_text(s),
        Value::Array(items) => items.iter_mut().for_each(redact_review),
        _ => {}
    }
}

/// Owned by one live turn. A provider block is terminal for that action,
/// even if a duplicate approval request follows the completion event.
#[derive(Default)]
pub(crate) struct ReviewDecisions {
    blocked: BTreeSet<String>,
    blocked_items: BTreeSet<String>,
}

impl ReviewDecisions {
    pub(crate) fn observe(&mut self, method: &str, p: &Value) -> bool {
        if method != "item/autoApprovalReview/completed"
            || !matches!(
                p["review"]["status"].as_str(),
                Some("denied" | "timedOut" | "aborted")
            )
        {
            return false;
        }
        if let Some(id) = codex_non_empty_string_field(p, "reviewId") {
            self.blocked.insert(id.into());
        }
        if let Some(id) = codex_non_empty_string_field(p, "targetItemId") {
            self.blocked_items.insert(id.into());
        }
        true
    }

    pub(crate) fn denial(&self, method: &str, p: &Value) -> Option<Value> {
        // execve and stdin requests can share a parent but have separate approvals.
        let blocked = match (
            codex_non_empty_string_field(p, "approvalId"),
            codex_non_empty_string_field(p, "reviewId"),
        ) {
            (None, None) => codex_non_empty_string_field(p, "itemId")
                .is_some_and(|id| self.blocked_items.contains(id) || self.blocked.contains(id)),
            (approval, review) => approval
                .into_iter()
                .chain(review)
                .any(|id| self.blocked.contains(id)),
        };
        if blocked {
            crate::harness_adapters::codex_approval_response_payload(method, false, p)
        } else {
            None
        }
    }
}

fn auto_review(method: &str, p: &Value) -> Option<TranscriptEvent> {
    use crate::log_redaction::{redact_command_text, redact_transcript_text};
    let id = |key| codex_non_empty_string_field(p, key);
    let key = serde_json::to_string(&(id("threadId")?, id("turnId")?, id("reviewId")?)).ok()?;
    let review = &p["review"];
    let status = if method.ends_with("/started") {
        "… Auto-review pending"
    } else {
        match review["status"].as_str()? {
            "approved" => "✓ Auto-review approved",
            "denied" => "✗ Auto-review denied",
            "timedOut" => "! Auto-review timed out",
            "aborted" => "! Auto-review aborted",
            _ => return None,
        }
    };
    let action = &p["action"];
    let label = action["command"]
        .as_str()
        .or_else(|| action["program"].as_str())
        .or_else(|| action["type"].as_str())
        .unwrap_or("");
    let mut body = format!(
        "{status}    {}",
        redact_command_text(label.lines().next().unwrap_or(""))
    );
    for (key, value) in [
        ("Risk", &review["riskLevel"]),
        ("Authorization", &review["userAuthorization"]),
        ("Source", &p["decisionSource"]),
        ("Rationale", &review["rationale"]),
    ] {
        if !value.is_null() {
            let detail = value
                .as_str()
                .map(str::to_owned)
                .unwrap_or_else(|| value.to_string());
            body.push_str(&format!("\n{key}: {}", redact_transcript_text(&detail)));
        }
    }
    Some(
        codex_tool_output_event(method, "auto_review", body)
            .with_item_id(Some(format!("review:{key}"))),
    )
}

pub(crate) fn codex_request_transcript_event(method: &str, params: &Value) -> TranscriptEvent {
    TranscriptEvent::tool_call(
        method.to_owned(),
        Some(codex_request_name(method).to_owned()),
        params.clone(),
        String::new(),
    )
    .with_item_id(codex_item_id(params))
    .with_command(codex_command_text(params))
}

pub(crate) fn codex_tool_output_event(
    method: impl Into<String>,
    name: impl Into<String>,
    body: impl Into<String>,
) -> TranscriptEvent {
    TranscriptEvent::tool_output(Some(method.into()), Some(name.into()), body.into())
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct CodexContextCompactionKey {
    thread_id: String,
    turn_id: String,
}

#[derive(Debug, Default)]
pub(crate) struct CodexContextCompactionTracker {
    completed_turns: BTreeSet<CodexContextCompactionKey>,
}

impl CodexContextCompactionTracker {
    pub(crate) fn observe_notification(
        &mut self,
        method: &str,
        params: &Value,
    ) -> Option<CodexContextCompactionKey> {
        let key = codex_completed_context_compaction_key(method, params)?;
        if !self.completed_turns.insert(key.clone()) {
            return None;
        }
        Some(key)
    }
}

fn codex_completed_context_compaction_key(
    method: &str,
    params: &Value,
) -> Option<CodexContextCompactionKey> {
    if let Some(expected_item_type) = match method {
        "thread/compacted" => None,
        "item/completed" => Some("contextCompaction"),
        "rawResponseItem/completed" => Some("context_compaction"),
        _ => return None,
    } {
        let item_type = codex_notification_item(params).and_then(codex_item_type);
        if item_type != Some(expected_item_type) {
            return None;
        }
    }
    let thread_id = codex_non_empty_string_field(params, "threadId")
        .or_else(|| codex_non_empty_string_field(params, "thread_id"))?;
    let turn_id = codex_non_empty_string_field(params, "turnId")
        .or_else(|| codex_non_empty_string_field(params, "turn_id"))?;
    Some(CodexContextCompactionKey {
        thread_id: thread_id.to_owned(),
        turn_id: turn_id.to_owned(),
    })
}

impl CodexContextCompactionKey {
    pub(crate) fn matches(&self, thread: &str, turn: &str) -> bool {
        self.thread_id == thread && self.turn_id == turn
    }

    pub(crate) fn into_transcript_notice(self) -> TranscriptEvent {
        let item_id = format!("{}:{}", self.thread_id, self.turn_id);
        TranscriptEvent::context_compaction().with_item_id(Some(item_id))
    }
}

fn codex_command_lifecycle_event(method: &str, params: &Value, item: &Value) -> TranscriptEvent {
    let status = if method == "item/started" {
        "started".to_owned()
    } else if let Some(status) = codex_status_text(item) {
        status
    } else if codex_item_error(item).is_some() {
        "failed".to_owned()
    } else {
        "completed".to_owned()
    };
    TranscriptEvent::tool_output(
        Some(method.to_owned()),
        Some("command".to_owned()),
        String::new(),
    )
    .with_item_id(codex_item_id(params).or_else(|| codex_item_id(item)))
    .with_command(codex_command_text(params).or_else(|| codex_command_text(item)))
    .with_status(Some(status))
}

fn codex_tool_output_name(method: &str, params: &Value) -> Option<String> {
    ["name", "command", "path"]
        .iter()
        .find_map(|key| codex_non_empty_string_field(params, key))
        .map(str::to_owned)
        .or_else(|| {
            Some(
                match method {
                    "item/commandExecution/outputDelta" | "command/exec/outputDelta" => "command",
                    "process/outputDelta" => "process",
                    "item/fileChange/outputDelta" => "file",
                    _ => return None,
                }
                .to_owned(),
            )
        })
}

fn codex_request_name(method: &str) -> &'static str {
    match method {
        "item/tool/requestUserInput" => "user_input",
        "item/commandExecution/requestApproval" => "command_approval",
        "item/fileChange/requestApproval" => "file_approval",
        "item/permissions/requestApproval" => "permission_approval",
        _ => "request",
    }
}

fn codex_item_id(params: &Value) -> Option<String> {
    codex_non_empty_string_field(params, "itemId")
        .or_else(|| codex_non_empty_string_field(params, "item_id"))
        .or_else(|| codex_non_empty_string_field(params.get("item")?, "id"))
        .or_else(|| codex_non_empty_string_field(params, "id"))
        .map(str::to_owned)
}

fn codex_string_field<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str)
}

fn codex_non_empty_string(value: &Value) -> Option<&str> {
    value.as_str().filter(|text| !text.trim().is_empty())
}

fn codex_non_empty_string_field<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(codex_non_empty_string)
}

fn codex_item_type(item: &Value) -> Option<&str> {
    codex_non_empty_string_field(item, "type")
}

fn codex_command_text(params: &Value) -> Option<String> {
    if let Some(item) = params.get("item")
        && let Some(command) = codex_command_text(item)
    {
        return Some(command);
    }
    command_display_from_fields(
        params,
        &["command", "cmd", "commandLine", "command_line", "exec"],
    )
}

fn codex_status_text(item: &Value) -> Option<String> {
    ["exit_status", "exitStatus", "exit_code", "exitCode"]
        .iter()
        .find_map(|key| match item.get(key)? {
            Value::Number(code) => Some(format!("exit {code}")),
            Value::String(code) if !code.trim().is_empty() => Some(format!("exit {code}")),
            _ => None,
        })
        .or_else(|| codex_non_empty_string_field(item, "status").map(str::to_owned))
}

fn codex_status_body(method: &str, params: &Value, raw: &str) -> String {
    let body = if params.is_null() || params.as_object().is_some_and(|object| object.is_empty()) {
        crate::log_redaction::provider_log(raw)
    } else {
        let mut safe = params.clone();
        crate::log_redaction::scrub_payload(&mut safe, true);
        serde_json::to_string_pretty(&safe).unwrap_or_default()
    };
    if body.trim().is_empty() {
        format!("{method}\n")
    } else {
        ensure_trailing_newline(&body)
    }
}

pub(crate) fn codex_notification_item(params: &Value) -> Option<&Value> {
    params
        .get("item")
        .or_else(|| params.get("type").is_some().then_some(params))
}

pub(crate) fn codex_item_is_agent_or_plan_output(item: &Value) -> bool {
    codex_item_type(item)
        .is_some_and(|kind| matches!(kind, "agentMessage" | "agent_message" | "plan"))
}

pub(crate) fn codex_item_is_turn_progress(item: &Value) -> bool {
    codex_item_is_agent_or_plan_output(item)
        || codex_item_is_reasoning(item)
        || codex_item_is_tool(item)
        || (item["type"] == "message" && item["role"] == "assistant")
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ToolPhase {
    Pending,
    Running,
    Finished,
    Unknown,
}

pub(crate) struct ToolEvent<'a> {
    pub id: &'a str,
    pub phase: ToolPhase,
}

pub(crate) fn tool_phase(status: &Value, start: bool, end: bool) -> ToolPhase {
    if end
        || matches!(
            status.as_str(),
            Some("completed" | "failed" | "cancelled" | "canceled" | "interrupted" | "declined")
        )
    {
        ToolPhase::Finished
    } else if (start && status.is_null())
        || matches!(
            status.as_str(),
            Some("started" | "running" | "pending" | "in_progress" | "inProgress")
        )
    {
        if status == "pending" {
            ToolPhase::Pending
        } else {
            ToolPhase::Running
        }
    } else {
        ToolPhase::Unknown
    }
}

pub(crate) fn tool_event<'a>(
    method: &str,
    params: &'a Value,
    thread_id: &str,
    turn_id: &str,
) -> Option<ToolEvent<'a>> {
    let matches_scope = |key: &str, alias: &str, expected: &str| {
        params
            .get(key)
            .or_else(|| params.get(alias))
            .is_some_and(|id| id == expected)
    };
    if !matches_scope("threadId", "thread_id", thread_id)
        || !matches_scope("turnId", "turn_id", turn_id)
    {
        return None;
    }
    let item = crate::codex_semantic::codex_notification_item(params)?;
    let (start, end) = match method {
        "item/started" => (true, false),
        "item/updated" => (false, false),
        "item/completed" => (false, true),
        // A completed raw request can precede the actual execution.
        "rawResponseItem/completed"
            if matches!(
                item["type"].as_str(),
                Some("function_call_output" | "custom_tool_call_output")
            ) =>
        {
            (false, true)
        }
        _ => return None,
    };
    if !crate::codex_semantic::codex_item_is_tool(item) {
        return None;
    }
    let id = item
        .get("id")
        .or_else(|| item.get("itemId"))
        .or_else(|| item.get("item_id"))
        .or_else(|| params.get("itemId"))
        .or_else(|| params.get("item_id"))
        .or_else(|| item.get("call_id"))?
        .as_str()?;
    (!id.trim().is_empty()).then(|| ToolEvent {
        id,
        phase: tool_phase(&item["status"], start, end),
    })
}

pub(crate) fn codex_item_is_tool(item: &Value) -> bool {
    codex_item_is_command(item)
        || matches!(
            codex_item_type(item),
            Some(
                "fileChange"
                    | "mcpToolCall"
                    | "dynamicToolCall"
                    | "collabAgentToolCall"
                    | "webSearch"
                    | "imageView"
                    | "imageGeneration"
                    | "function_call"
                    | "function_call_output"
                    | "custom_tool_call"
                    | "custom_tool_call_output"
            )
        )
}

pub(crate) const ASSISTANT_MESSAGE: &str = "forgra/codex-message";

pub(crate) fn assistant_marker(event: &TranscriptEvent) -> bool {
    matches!(event, TranscriptEvent::ToolOutput {method: Some(m), ..} if m == ASSISTANT_MESSAGE)
}

pub(crate) fn async_message(item: &Value) -> bool {
    matches!(
        codex_item_type(item),
        Some("agentMessage" | "agent_message")
    ) && item["delivery"] == "async"
}

// A fresh tracker belongs to exactly one admitted thread/turn. Persist an opaque
// identity so provider IDs can safely repeat on resume or after an interview.
#[derive(Default)]
pub(crate) struct AssistantMessages {
    pub(crate) structured: bool,
    pub(crate) direct: crate::tui::image_history::DirectImages,
    plans: bool,
    buffered: usize,
    images: Option<crate::tui::image_history::ImageStore>,
    references: Vec<TranscriptEvent>,
    items: std::collections::HashMap<AssistantKey, AssistantItem>,
    order: Vec<AssistantKey>,
    anonymous: usize,
    last: Option<AssistantKey>,
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(crate) enum AssistantKey {
    Named(String),
    Anonymous(usize),
}

impl AssistantKey {
    pub(crate) fn next(item: &Value, ordinal: &mut usize) -> Self {
        if let Some(id) = codex_item_id(item) {
            return Self::Named(id);
        }
        let key = Self::Anonymous(*ordinal);
        *ordinal += 1;
        key
    }
}

#[derive(Default)]
struct AssistantItem {
    pending: String,
    truncated: bool,
    stream: crate::log_redaction::ImageStream,
    captured: Option<([u8; 32], String)>,
    key: String,
    // Reconciliation uses a fingerprint even when the bounded image buffer fills.
    digest: Sha256,
    bytes: usize,
    revision: usize,
    notification: bool,
    commentary: bool,
    phased: bool,
    question: bool,
    completed: bool,
    fragmented: bool,
    written: bool,
    published_images: bool,
}

impl AssistantMessages {
    // Native workflow Plans use the same revision and image semantics, but
    // have their own anonymous ordinals and are never assistant candidates.
    pub(crate) fn observe_plans(
        &mut self,
        method: &str,
        params: &Value,
        images: &crate::tui::image_history::ImageStore,
    ) -> Vec<TranscriptEvent> {
        self.plans = true;
        let method = match method {
            "item/plan/delta" => "item/agentMessage/delta",
            "item/agentMessage/delta" => {
                self.last = None;
                return Vec::new();
            }
            other => other,
        };
        self.observe_images(method, params, Some(images))
    }

    fn accepts(&self, item: &Value) -> bool {
        if self.plans {
            codex_item_type(item) == Some("plan")
        } else {
            matches!(
                codex_item_type(item),
                Some("agentMessage" | "agent_message")
            )
        }
    }

    pub(crate) fn observe_images(
        &mut self,
        method: &str,
        params: &Value,
        images: Option<&crate::tui::image_history::ImageStore>,
    ) -> Vec<TranscriptEvent> {
        self.images = images.cloned();
        let mut events = self.observe(method, params);
        events.append(&mut self.references);
        events
    }

    pub(crate) fn final_reply(&self) -> Option<(String, usize, usize, [u8; 32])> {
        let item = self
            .order
            .iter()
            .rev()
            .map(|k| &self.items[k])
            .find(|i| !i.notification && !i.question && !i.commentary)?;
        (item.bytes > 0).then(|| {
            (
                item.key.clone(),
                item.revision,
                item.bytes,
                item.digest.clone().finalize().into(),
            )
        })
    }

    pub(crate) fn image_answer(&self) -> Option<String> {
        if self.order.iter().any(|key| {
            let i = &self.items[key];
            !i.notification && !i.question && !i.commentary && i.written
        }) {
            return None;
        }
        self.direct.answer()
    }

    fn register(&mut self, key: &AssistantKey) {
        if !self.items.contains_key(key) {
            self.order.push(key.clone());
        }
    }

    pub(crate) fn current_key(&self, item: &Value) -> AssistantKey {
        codex_item_id(item).map_or(AssistantKey::Anonymous(self.anonymous), AssistantKey::Named)
    }

    pub(crate) fn excluded(&self, key: &AssistantKey) -> bool {
        self.items.get(key).is_some_and(|i| i.notification)
    }

    pub(crate) fn observe(&mut self, method: &str, params: &Value) -> Vec<TranscriptEvent> {
        match method {
            "item/agentMessage/delta" => {
                let key = self.current_key(params);
                self.register(&key);
                let state = self.items.entry(key.clone()).or_default();
                if !state.completed
                    && !state.question
                    && let Some(delta) = params["delta"].as_str().filter(|s| !s.is_empty())
                {
                    state.fragmented |= state.bytes > 0 && self.last.as_ref() != Some(&key);
                    self.last = Some(key);
                    if self.images.is_some() && !state.truncated {
                        if self.buffered.saturating_add(delta.len())
                            <= crate::tui::image_history::MAX_STREAM_BYTES
                        {
                            state.pending.push_str(delta);
                            self.buffered += delta.len();
                        } else {
                            self.buffered -= state.pending.len();
                            state.pending = String::new();
                            state.truncated = true;
                        }
                    }
                    let check_block = delta.contains('\n') && !state.notification;
                    let delta = state.stream.filter_assistant(delta);
                    let mut events = Vec::new();
                    if !delta.is_empty() {
                        events.push(state.event(&delta));
                    }
                    if check_block
                        && (!self.structured || state.commentary)
                        && let Some(store) = &self.images
                        && let Some((end, capture)) =
                            store.progress(&state.key, &state.pending, None)
                    {
                        if capture.replaces_prefix(&state.pending[..end], state.published_images) {
                            // Publish the short destinations now. A later delta
                            // may already have begun another data URL.
                            let mut retained = capture.text;
                            state.stream = Default::default();
                            retained
                                .push_str(&state.stream.filter_assistant(&state.pending[end..]));
                            state.revision += 1;
                            state.bytes = 0;
                            state.digest = Sha256::new();
                            state.fragmented = false;
                            events.clear();
                            events.push(state.event(&retained));
                        }
                        state.published_images = true;
                        events.extend(capture.events);
                    }
                    return events;
                }
            }
            "item/started" | "item/completed" => {
                if let Some(item) = codex_notification_item(params) {
                    if codex_item_is_tool(item) {
                        self.last = None;
                    }
                    if method == "item/completed"
                        && let Some(store) = &self.images
                        && let Some(event) = self.direct.codex_item(store, params, item, false)
                    {
                        self.last = None;
                        return vec![event];
                    }
                    let started = method == "item/started";
                    let mut ordinal = self.anonymous;
                    let event = self.item(item, started, &mut ordinal);
                    if !started {
                        self.anonymous = ordinal;
                    }
                    return event.into_iter().collect();
                }
            }
            "turn/completed" => {
                // Replay anonymous assistant items in provider order, independently
                // of named items and non-assistant records.
                let mut ordinal = 0;
                let streamed = self.order.len();
                let mut summary = Vec::new();
                let mut seen = std::collections::HashSet::new();
                let mut events = Vec::new();
                for item in params["turn"]["items"].as_array().into_iter().flatten() {
                    if !self.accepts(item) {
                        if let Some(store) = &self.images
                            && let Some(event) = self.direct.codex_item(store, params, item, true)
                        {
                            self.last = None;
                            events.push(event);
                        }
                        continue;
                    }
                    let key = codex_item_id(item)
                        .map_or(AssistantKey::Anonymous(ordinal), AssistantKey::Named);
                    if seen.insert(key.clone()) {
                        summary.push((self.items.contains_key(&key), key));
                    }
                    events.extend(self.item(item, false, &mut ordinal));
                    events.append(&mut self.references);
                }
                if let Some(store) = &self.images {
                    self.direct.reconcile(store, params);
                }
                // Reorder only the streamed slots present in the summary.
                // Insert summary-only items before their next streamed anchor
                // so they cannot displace a later, omitted completion.
                let mut summary = summary.into_iter();
                let mut order = Vec::with_capacity(self.order.len());
                for key in self.order.drain(..streamed) {
                    if !seen.contains(&key) {
                        order.push(key);
                        continue;
                    }
                    for (anchor, item) in summary.by_ref() {
                        order.push(item);
                        if anchor {
                            break;
                        }
                    }
                }
                order.extend(summary.map(|(_, key)| key));
                self.order = order;
                // Some providers complete with deltas only. A terminal success
                // confirms these messages even if the summary omitted them.
                if params["turn"]["status"] == "completed" {
                    for key in &self.order {
                        let state = self.items.get_mut(key).unwrap();
                        if state.completed || state.notification || state.question {
                            continue;
                        }
                        let tail = state.stream.finish();
                        if !tail.is_empty() {
                            events.push(state.event(&tail));
                        }
                        if state.markdown(self.structured, &state.pending)
                            && let Some(store) = &self.images
                        {
                            let capture = store.markdown(state.key.clone(), &state.pending);
                            if capture.replaces_prefix(&state.pending, state.published_images)
                                || state.fragmented
                                || (!capture.events.is_empty()
                                    && (self.last.as_ref() != Some(key) || !events.is_empty()))
                            {
                                state.revision += 1;
                                state.bytes = 0;
                                state.digest = Sha256::new();
                                events.push(state.event(&capture.text));
                            }
                            events.extend(capture.events);
                            state.completed = true;
                        }
                    }
                }
                return events;
            }
            "item/plan/delta" | "warning" | "guardianWarning" | "configWarning"
            | "deprecationNotice" | "error" => self.last = None,
            _ if method.ends_with("/outputDelta") => self.last = None,
            _ => {}
        }
        Vec::new()
    }

    fn item(
        &mut self,
        item: &Value,
        started: bool,
        ordinal: &mut usize,
    ) -> Option<TranscriptEvent> {
        if !self.accepts(item) {
            return None;
        }
        let key = AssistantKey::next(item, ordinal);
        self.register(&key);
        let state = self.items.entry(key.clone()).or_default();
        if let Some(phase) = item["phase"].as_str() {
            state.phased = true;
            state.commentary = matches!(phase, "commentary" | "progress");
        }
        let was_notification = state.notification;
        state.notification |= async_message(item);
        state.question |= codex_async_questions(item).is_some();
        if state.notification && !was_notification {
            // Delivery may be identified only in the turn summary, even for
            // a question with no text to reconcile.
            state.retire_images(self.images.as_ref());
        }
        if state.question || (started && (!state.notification || state.bytes != 0)) {
            return None;
        }
        let pending = std::mem::take(&mut state.pending);
        self.buffered -= pending.len();
        let tail = state.stream.finish();
        let Some(text) = item["text"]
            .as_str()
            .filter(|s| !s.is_empty() || state.completed)
            .or_else(|| (!pending.is_empty() && !state.truncated).then_some(pending.as_str()))
        else {
            return (!tail.is_empty()).then(|| state.event(&tail));
        };
        let markdown = !state.notification && state.markdown(self.structured, text);
        if !markdown {
            state.retire_images(self.images.as_ref());
        }
        let text = if !started
            && markdown
            && let Some(store) = &self.images
        {
            let digest: [u8; 32] = Sha256::digest(text).into();
            if state
                .captured
                .as_ref()
                .is_none_or(|(hash, _)| *hash != digest)
            {
                if state.key.is_empty() {
                    state.key = uuid::Uuid::new_v4().to_string();
                }
                let capture = store.markdown(state.key.clone(), text);
                state.fragmented |= !capture.events.is_empty()
                    && state.bytes > 0
                    && (self.last.as_ref() != Some(&key)
                        || capture.replaces_prefix(text, state.published_images));
                self.references.extend(capture.events);
                state.captured = Some((digest, capture.text));
            }
            state.captured.as_ref().unwrap().1.clone()
        } else {
            crate::log_redaction::scrub_images(text).into_owned()
        };
        let text = text.as_str();
        // A populated async start is already a snapshot. Ignore echoed deltas
        // but still accept a corrected completion or turn summary.
        state.completed = true;
        let matches = text
            .get(..state.bytes)
            .is_some_and(|prefix| Sha256::digest(prefix) == state.digest.clone().finalize());
        if matches
            && text.len() == state.bytes
            && !state.fragmented
            && was_notification == state.notification
        {
            return None;
        }
        // Only adjacent chunks can be joined by live and persisted readers.
        if state.bytes > 0
            && (!matches
                || state.fragmented
                || self.last.as_ref() != Some(&key)
                || was_notification != state.notification)
        {
            state.fragmented = false;
            state.revision += 1;
            state.digest = Sha256::new();
            state.bytes = 0;
            state.written = false;
        }
        self.last = Some(key);
        let missing = &text[state.bytes..];
        // An explicitly empty correction still supersedes the prior revision.
        (!missing.is_empty() || (text.is_empty() && state.revision > 0))
            .then(|| state.event(missing))
    }
}

impl AssistantItem {
    fn retire_images(&mut self, store: Option<&crate::tui::image_history::ImageStore>) {
        if (self.published_images || self.captured.is_some())
            && let Some(store) = store
        {
            store.clear_message(self.key.clone());
            self.captured = None;
            self.published_images = false;
        }
    }

    fn markdown(&self, structured: bool, text: &str) -> bool {
        // Unphased progress is common. Reserve JSON handoffs (including
        // malformed objects awaiting repair) for validation by the runner.
        text.contains("![")
            && (!structured
                || self.commentary
                || (!self.phased
                    && !text.trim_start().starts_with('{')
                    && serde_json::from_str::<serde::de::IgnoredAny>(text).is_err()))
    }

    fn event(&mut self, body: &str) -> TranscriptEvent {
        self.written |= !body.trim().is_empty();
        self.digest.update(body);
        self.bytes += body.len();
        if self.key.is_empty() {
            self.key = uuid::Uuid::new_v4().to_string();
        }
        TranscriptEvent::tool_output(
            Some(ASSISTANT_MESSAGE.into()),
            self.notification.then(|| "async".into()),
            body,
        )
        .with_item_id(Some(self.key.clone()))
        .with_status(Some(self.revision.to_string()))
    }
}

pub(crate) fn codex_async_questions(item: &Value) -> Option<&[Value]> {
    if !async_message(item) {
        return None;
    }
    item["questions"]
        .as_array()
        .filter(|qs| !qs.is_empty())
        .map(Vec::as_slice)
}

fn codex_item_is_reasoning(item: &Value) -> bool {
    codex_normalized_item_kind(item).is_some_and(|normalized| {
        matches!(
            normalized.as_str(),
            "reasoning" | "reasoningitem" | "reasoningstatus" | "reasoningsummary"
        )
    })
}

fn codex_item_is_command(item: &Value) -> bool {
    [
        "command",
        "cmd",
        "commandLine",
        "command_line",
        "aggregated_output",
        "exit_code",
        "exitCode",
        "exit_status",
        "exitStatus",
    ]
    .iter()
    .any(|key| item.get(key).is_some())
        || codex_normalized_item_kind(item).is_some_and(|kind| {
            kind.contains("command") || kind.contains("exec") || kind.contains("shell")
        })
}

fn codex_normalized_item_kind(item: &Value) -> Option<String> {
    codex_item_type(item).map(|kind| kind.replace(['_', '-'], "").to_ascii_lowercase())
}

fn codex_turn_error_body(params: &Value, raw: &str) -> Option<String> {
    let turn = params.get("turn").unwrap_or(params);
    let status = codex_string_field(turn, "status");
    let error = turn.get("error").filter(|error| !error.is_null());
    if status != Some("failed") && error.is_none() {
        return None;
    }
    let message = error.and_then(codex_error_message);
    Some(diagnostic_body(message, raw, "Turn failed"))
}

fn diagnostic_body(message: Option<&str>, raw: &str, fallback: &str) -> String {
    let body = crate::log_redaction::provider_log(message.unwrap_or(raw));
    ensure_trailing_newline(if body.trim().is_empty() {
        fallback
    } else {
        &body
    })
}

fn codex_error_message(error: &Value) -> Option<&str> {
    codex_non_empty_string_field(error, "message").or_else(|| codex_non_empty_string(error))
}

fn codex_item_error(item: &Value) -> Option<&Value> {
    ["error", "failure"]
        .iter()
        .filter_map(|key| item.get(key))
        .find(|error| {
            codex_error_message(error).is_some()
                || error
                    .as_object()
                    .is_some_and(|details| details.keys().any(|key| key != "message"))
        })
}

fn codex_item_error_body(item: &Value) -> Option<String> {
    let error = codex_item_error(item)?;
    if let Some(message) = codex_error_message(error) {
        return Some(ensure_trailing_newline(message));
    }
    let mut safe = error.clone();
    crate::log_redaction::scrub_payload(&mut safe, false);
    json_value_display_text(&safe).map(|text| ensure_trailing_newline(&text))
}

fn ensure_trailing_newline(text: &str) -> String {
    let mut text = text.to_owned();
    if !text.ends_with('\n') {
        text.push('\n');
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::artifacts::{TranscriptEvent, decode_transcript_events, encode_transcript_event};
    use serde_json::json;

    #[test]
    fn copy_reply_summary_insertions_preserve_omitted_final_item() {
        let mut messages = AssistantMessages::default();
        let item = |id: &str| json!({"type":"agentMessage","id":id,"text":id});
        messages.observe("item/completed", &json!({"item":item("first")}));
        let last = messages.observe("item/completed", &json!({"item":item("last")}));
        messages.observe(
            "turn/completed",
            &json!({"turn":{"items":[item("intro"), item("first")]}}),
        );
        assert_eq!(
            messages.final_reply().unwrap().0,
            last[0].item_id().unwrap()
        );
    }

    #[test]
    fn copy_reply_codex_message_order_and_late_classification() {
        let mut messages = AssistantMessages::default();
        for id in ["old", "new", "progress"] {
            messages.observe(
                "item/completed",
                &json!({"item":{"type":"agentMessage","id":id,"text":"same"}}),
            );
        }
        let events = messages.observe(
            "turn/completed",
            &json!({"turn":{"items":[
                {"type":"agentMessage","id":"new","text":"  corrected\r\n"},
                {"type":"agentMessage","id":"progress","phase":"commentary","text":"other"},
                {"type":"agentMessage","delivery":"async","text":"notice"}
            ]}}),
        );
        let (key, rev, len, digest) = messages.final_reply().unwrap();
        assert_eq!(events[0].item_id(), Some(key.as_str()));
        assert_eq!(rev, 1);
        assert_eq!(len, events[0].body().len());
        assert_eq!(&digest[..], &Sha256::digest(events[0].body())[..]);
    }

    #[test]
    fn codex_message_reconciles_each_item_in_one_provider_turn() {
        let mut messages = AssistantMessages::default();
        let eta = json!({"type":"agentMessage","id":"eta","delivery":"async","questions":null,"text":"**Five minutes**"});
        let notice = json!({"item":eta});
        let first = messages.observe("item/started", &notice);
        assert_eq!(first[0].body(), "**Five minutes**");
        assert!(messages.observe("item/completed", &notice).is_empty());
        let partial = messages.observe(
            "item/agentMessage/delta",
            &json!({"itemId":"a","delta":"Par"}),
        );
        let summary = json!({"turn":{"items":[eta,
            {"type":"agentMessage","id":"a","text":"Partial"},
            {"type":"agentMessage","id":"b","text":"Partial"},
            {"type":"agentMessage","id":"q","delivery":"async","questions":[{"title":"Color?"}],"text":"Color?"},
            {"type":"reasoning","text":"hidden"}]}});
        let tail = messages.observe("turn/completed", &summary);
        assert_eq!(tail.len(), 2);
        assert_eq!(tail[0].body(), "tial");
        assert!(partial[0].coalesces_with(&tail[0]));
        assert!(!tail[0].coalesces_with(&tail[1]));
        assert!(messages.observe("turn/completed", &summary).is_empty());
        let resumed = AssistantMessages::default().observe("item/started", &notice);
        assert!(!first[0].coalesces_with(&resumed[0]));
    }

    #[test]
    fn codex_message_interleaved_partial_replays_the_full_revision() {
        for continued in [false, true] {
            let mut messages = AssistantMessages::default();
            let first = messages.observe(
                "item/agentMessage/delta",
                &json!({"itemId":"a","delta":"Par"}),
            );
            messages.observe(
                "item/started",
                &json!({"item":{"type":"agentMessage","id":"eta","delivery":"async","text":"ETA"}}),
            );
            if continued {
                messages.observe(
                    "item/agentMessage/delta",
                    &json!({"itemId":"a","delta":"tial"}),
                );
            }
            let item = json!({"type":"agentMessage","id":"a","text":"Partial"});
            let full = messages.observe("item/completed", &item);
            assert_eq!(full[0].body(), "Partial");
            assert_eq!(first[0].item_id(), full[0].item_id());
            assert!(!first[0].coalesces_with(&full[0]));
            assert!(messages.observe("item/completed", &item).is_empty());
        }
    }

    #[test]
    fn codex_message_anonymous_summary_preserves_distinct_replies() {
        let mut messages = AssistantMessages::default();
        let question =
            json!({"type":"agentMessage","delivery":"async","questions":[{}],"text":"Q"});
        let reply = json!({"type":"agentMessage","text":"Same"});
        messages.observe("item/completed", &question);
        let summary = json!({"turn":{"items":[question,reply,reply]}});
        let events = messages.observe("turn/completed", &summary);
        assert_eq!(events.len(), 2);
        assert_ne!(events[0].item_id(), events[1].item_id());
        assert!(messages.observe("turn/completed", &summary).is_empty());
    }

    #[test]
    fn maps_agent_and_plan_deltas_to_agent_events() {
        assert_eq!(
            codex_notification_transcript_event(
                "item/agentMessage/delta",
                &json!({ "delta": "hello" }),
                "{}",
            ),
            Some(TranscriptEvent::agent("hello"))
        );
        assert_eq!(
            codex_notification_transcript_event(
                "item/plan/delta",
                &json!({ "delta": "plan" }),
                "{}"
            ),
            Some(TranscriptEvent::agent("plan"))
        );
    }

    #[test]
    fn maps_command_process_file_and_warning_output_to_tool_output() {
        let command = codex_notification_transcript_event(
            "item/commandExecution/outputDelta",
            &json!({ "delta": "running\n", "command": "cargo test" }),
            "{}",
        )
        .unwrap();
        assert!(matches!(
            command,
            TranscriptEvent::ToolOutput {
                method: Some(method),
                name: Some(name),
                body,
                ..
            } if method == "item/commandExecution/outputDelta"
                && name == "cargo test"
                && body == "running\n"
        ));

        assert!(matches!(
            codex_notification_transcript_event(
                "process/outputDelta",
                &json!({ "output": "child\n" }),
                "{}",
            ),
            Some(TranscriptEvent::ToolOutput { name: Some(name), body, .. })
                if name == "process" && body == "child\n"
        ));
        assert!(matches!(
            codex_notification_transcript_event(
                "item/fileChange/outputDelta",
                &json!({ "delta": "patched\n", "path": "src/main.rs" }),
                "{}",
            ),
            Some(TranscriptEvent::ToolOutput { name: Some(name), body, .. })
                if name == "src/main.rs" && body == "patched\n"
        ));
        assert!(matches!(
            codex_notification_transcript_event(
                "warning",
                &json!({ "message": "careful" }),
                "{}",
            ),
            Some(TranscriptEvent::ToolOutput { name: Some(name), body, .. })
                if name == "warning" && body == "careful\n"
        ));
    }

    #[test]
    fn transcript_aliases_skip_unusable_metadata_and_preserve_output_whitespace() {
        let event = codex_notification_transcript_event(
            "process/outputDelta",
            &json!({
                "itemId": null, "item_id": "command-1", "id": "fallback",
                "name": " ", "command": null, "path": "file.txt",
                "delta": null, "output": "  \n"
            }),
            "",
        )
        .unwrap();
        assert_eq!(event.item_id(), Some("command-1"));
        assert_eq!(event.body(), "  \n");
        assert!(
            matches!(event, TranscriptEvent::ToolOutput { name: Some(name), .. } if name == "file.txt")
        );
        let approval = codex_request_transcript_event(
            "item/commandExecution/requestApproval",
            &json!({"itemId": " ", "item_id": 1, "item": {"id": "nested"}, "id": "fallback"}),
        );
        assert_eq!(approval.item_id(), Some("nested"));
    }

    #[test]
    fn command_completion_prefers_exit_then_status_then_error_without_repeating_output() {
        for (fields, expected) in [
            (
                json!({"exit_status": null, "exitStatus": " ", "exit_code": {}, "exitCode": 7}),
                "exit 7",
            ),
            (
                json!({"exit_status": 0, "exitCode": 7, "error": "ignored"}),
                "exit 0",
            ),
            (
                json!({"status": "cancelled", "error": "ignored"}),
                "cancelled",
            ),
            (
                json!({"status": " ", "error": null, "failure": "broken"}),
                "failed",
            ),
            (json!({"error": {"message": "broken"}}), "failed"),
            (json!({"error": null}), "completed"),
        ] {
            let mut item = fields;
            item["type"] = json!("commandExecution");
            item["aggregated_output"] = json!("already streamed");
            let event = codex_notification_transcript_event("item/completed", &item, "").unwrap();
            assert_eq!(event.status(), Some(expected));
            assert_eq!(event.body(), "");
        }
    }

    #[test]
    fn diagnostics_prefer_usable_messages_then_raw_text_then_short_labels() {
        let failed = json!({"turn": {"status": "failed", "error": {"message": " "}}});
        for (method, params, raw, expected) in [
            ("warning", json!({"message": " "}), "raw", "raw\n"),
            ("configWarning", json!({"extra": "hidden"}), "", "Warning\n"),
            ("turn/completed", failed.clone(), " ", "Turn failed\n"),
            ("turn/completed", failed, "details", "details\n"),
            (
                "turn/completed",
                json!({"error": "broken"}),
                "raw",
                "broken\n",
            ),
            (
                "item/completed",
                json!({"type": "tool", "error": {"message": " "}, "failure": {"message": "failed"}}),
                "",
                "failed\n",
            ),
        ] {
            let event = codex_notification_transcript_event(method, &params, raw).unwrap();
            assert_eq!(event.body(), expected);
        }
    }

    #[test]
    fn native_approval_never_overturns_provider_blocks() {
        let mut decisions = ReviewDecisions::default();
        let method = "item/commandExecution/requestApproval";
        for status in ["denied", "aborted", "timedOut"] {
            assert!(decisions.observe(
                "item/autoApprovalReview/completed",
                &json!({"reviewId":status,"targetItemId":"parent","review":{"status":status}})
            ));
            assert_eq!(
                decisions.denial(method, &json!({"itemId":"parent","approvalId":status})),
                Some(json!({"decision":"decline"}))
            );
        }
        assert!(
            decisions
                .denial(method, &json!({"itemId":"parent"}))
                .is_some()
        );
        for field in ["approvalId", "reviewId"] {
            assert!(
                decisions
                    .denial(method, &json!({"itemId":"parent",field:"other"}))
                    .is_none()
            );
        }
        assert!(
            decisions
                .denial(method, &json!({"itemId":"unrelated"}))
                .is_none()
        );
    }

    #[test]
    fn maps_approval_permission_and_user_input_requests_to_tool_calls() {
        for (method, expected_name) in [
            ("item/tool/requestUserInput", "user_input"),
            ("item/commandExecution/requestApproval", "command_approval"),
            ("item/fileChange/requestApproval", "file_approval"),
            ("item/permissions/requestApproval", "permission_approval"),
        ] {
            assert!(matches!(
                codex_request_transcript_event(method, &json!({ "id": 1 })),
                TranscriptEvent::ToolCall {
                    method: mapped_method,
                    name: Some(name),
                    params,
                    body,
                    ..
                } if mapped_method == method
                    && name == expected_name
                    && params == json!({ "id": 1 })
                    && body.is_empty()
            ));
        }
    }

    #[test]
    fn maps_command_metadata_for_approval_output_and_completion() {
        let approval = codex_request_transcript_event(
            "item/commandExecution/requestApproval",
            &json!({
                "itemId": "cmd-1",
                "command": "powershell.exe -NoProfile -Command \"cargo test\"",
            }),
        );
        assert_eq!(approval.item_id(), Some("cmd-1"));
        assert_eq!(approval.command(), Some("cargo test"));

        let output = codex_notification_transcript_event(
            "item/commandExecution/outputDelta",
            &json!({ "itemId": "cmd-1", "delta": "ok\n" }),
            "{}",
        )
        .unwrap();
        assert_eq!(output.item_id(), Some("cmd-1"));

        let completed = codex_notification_transcript_event(
            "item/completed",
            &json!({
                "item": {
                    "type": "commandExecution",
                    "id": "cmd-1",
                    "command": ["bash", "-lc", "cargo test"],
                    "exit_code": 0
                }
            }),
            "{}",
        )
        .unwrap();
        assert_eq!(completed.item_id(), Some("cmd-1"));
        assert_eq!(completed.command(), Some("cargo test"));
        assert_eq!(completed.status(), Some("exit 0"));

        let nested = codex_request_transcript_event(
            "item/commandExecution/requestApproval",
            &json!({
                "item": {
                    "id": "cmd-2",
                    "command": ["pwsh", "-Command", "git status --short"]
                }
            }),
        );
        assert_eq!(nested.item_id(), Some("cmd-2"));
        assert_eq!(nested.command(), Some("git status --short"));

        let program_args = codex_request_transcript_event(
            "item/commandExecution/requestApproval",
            &json!({
                "item_id": "cmd-3",
                "program": "cmd.exe",
                "args": ["/C", "echo", "two words"]
            }),
        );
        assert_eq!(program_args.item_id(), Some("cmd-3"));
        assert_eq!(program_args.command(), Some("echo 'two words'"));
    }

    #[test]
    fn complex_powershell_commands_round_trip_with_normalized_metadata_and_raw_params() {
        let raw_command = r#""C:\Users\alainesp\AppData\Local\Microsoft\WindowsApps\pwsh.exe" -Command 'rg -n "''^'"\s*//|"'^'"\s*#\[test\]|"'^'"\s*fn [a-zA-Z0-9_]+\" src/tui/shell/settings/prompts.rs; "'$global:LASTEXITCODE=0'"#;
        let payload = r#"rg -n "''^'"\s*//|"'^'"\s*#\[test\]|"'^'"\s*fn [a-zA-Z0-9_]+\" src/tui/shell/settings/prompts.rs; "'$global:LASTEXITCODE=0"#;
        let request_params = json!({
            "itemId": "cmd-complex",
            "command": raw_command,
            "sandboxPolicy": { "type": "workspaceWrite" }
        });
        let request = codex_request_transcript_event(
            "item/commandExecution/requestApproval",
            &request_params,
        );
        let started = codex_notification_transcript_event(
            "item/started",
            &json!({
                "item": {
                    "type": "commandExecution",
                    "id": "cmd-complex",
                    "command": raw_command
                }
            }),
            "{}",
        )
        .unwrap();
        let output = codex_notification_transcript_event(
            "item/commandExecution/outputDelta",
            &json!({
                "itemId": "cmd-complex",
                "command": raw_command,
                "delta": "matched\n"
            }),
            "{}",
        )
        .unwrap();
        let completed = codex_notification_transcript_event(
            "item/completed",
            &json!({
                "item": {
                    "type": "commandExecution",
                    "id": "cmd-complex",
                    "command": raw_command,
                    "aggregated_output": "matched\n",
                    "exit_code": 0
                }
            }),
            "{}",
        )
        .unwrap();

        let encoded = format!(
            "{}{}{}{}",
            encode_transcript_event(&request).unwrap(),
            encode_transcript_event(&started).unwrap(),
            encode_transcript_event(&output).unwrap(),
            encode_transcript_event(&completed).unwrap()
        );
        let decoded = decode_transcript_events(&encoded).unwrap().unwrap();

        assert_eq!(decoded, vec![request.clone(), started, output, completed]);
        assert_eq!(decoded[0].item_id(), Some("cmd-complex"));
        assert_eq!(decoded[0].command(), Some(payload));
        assert_eq!(decoded[1].item_id(), Some("cmd-complex"));
        assert_eq!(decoded[1].command(), Some(payload));
        assert_eq!(decoded[1].status(), Some("started"));
        assert_eq!(decoded[2].item_id(), Some("cmd-complex"));
        assert_eq!(decoded[2].command(), Some(payload));
        assert_eq!(decoded[2].body(), "matched\n");
        assert_eq!(decoded[3].item_id(), Some("cmd-complex"));
        assert_eq!(decoded[3].command(), Some(payload));
        assert_eq!(decoded[3].status(), Some("exit 0"));
        assert_eq!(decoded[3].body(), "");
        assert!(matches!(
            &decoded[0],
            TranscriptEvent::ToolCall { params, .. } if params == &request_params
        ));
    }

    #[test]
    fn skips_routine_status_agent_completion_and_unknown_transcript_events() {
        for method in [
            "item/started",
            "item/completed",
            "rawResponseItem/completed",
        ] {
            assert_eq!(
                codex_notification_transcript_event(
                    method,
                    &json!({ "item": { "type": "reasoning", "id": "reasoning-1" } }),
                    "{}",
                ),
                None,
                "{method}"
            );
        }

        for item_type in ["agentMessage", "agent_message", "plan"] {
            let item = json!({ "type": item_type, "id": "agent-1", "text": "done" });
            assert!(codex_item_is_agent_or_plan_output(&item), "{item_type}");
            assert_eq!(
                codex_notification_transcript_event(
                    "item/completed",
                    &json!({ "item": item }),
                    "{}",
                ),
                None,
                "{item_type}"
            );
        }
        for method in ["turn/started", "model/verification", "future/notification"] {
            assert_eq!(
                codex_notification_transcript_event(method, &json!({}), "{}"),
                None,
                "{method}"
            );
        }
    }

    #[test]
    fn completed_context_compaction_key_accepts_schema_completion_shapes() {
        for (method, params) in [
            (
                "thread/compacted",
                json!({
                    "threadId": "thread-1",
                    "turnId": "turn-1"
                }),
            ),
            (
                "item/completed",
                json!({
                    "threadId": "thread-1",
                    "turnId": "turn-1",
                    "item": {
                        "type": "contextCompaction",
                        "id": "item-1"
                    }
                }),
            ),
            (
                "rawResponseItem/completed",
                json!({
                    "threadId": "thread-1",
                    "turnId": "turn-1",
                    "item": {
                        "type": "context_compaction",
                        "id": "raw-1"
                    }
                }),
            ),
            (
                "thread/compacted",
                json!({
                    "thread_id": "thread-2",
                    "turn_id": "turn-2"
                }),
            ),
            (
                "item/completed",
                json!({
                    "thread_id": "thread-2",
                    "turn_id": "turn-2",
                    "item": {
                        "type": "contextCompaction",
                        "id": "item-2"
                    }
                }),
            ),
            (
                "rawResponseItem/completed",
                json!({
                    "thread_id": "thread-2",
                    "turn_id": "turn-2",
                    "item": {
                        "type": "context_compaction",
                        "id": "raw-2"
                    }
                }),
            ),
        ] {
            assert!(
                codex_completed_context_compaction_key(method, &params).is_some(),
                "{method} {params}"
            );
        }
    }

    #[test]
    fn completed_context_compaction_key_rejects_swapped_missing_and_progress_signals() {
        for (method, params) in [
            (
                "item/completed",
                json!({
                    "threadId": "thread-1",
                    "turnId": "turn-1",
                    "item": {
                        "type": "context_compaction",
                        "id": "item-1"
                    }
                }),
            ),
            (
                "rawResponseItem/completed",
                json!({
                    "threadId": "thread-1",
                    "turnId": "turn-1",
                    "item": {
                        "type": "contextCompaction",
                        "id": "raw-1"
                    }
                }),
            ),
            (
                "thread/compacted",
                json!({
                    "threadId": "thread-1"
                }),
            ),
            (
                "contextWindow/compacted",
                json!({
                    "threadId": "thread-1",
                    "turnId": "turn-1"
                }),
            ),
            (
                "item/started",
                json!({
                    "threadId": "thread-1",
                    "turnId": "turn-1",
                    "item": {
                        "type": "contextCompaction",
                        "id": "item-1"
                    }
                }),
            ),
            (
                "thread/compact/start",
                json!({
                    "threadId": "thread-1",
                    "turnId": "turn-1"
                }),
            ),
        ] {
            assert_eq!(
                codex_completed_context_compaction_key(method, &params),
                None,
                "{method} {params}"
            );
        }
    }

    #[test]
    fn context_compaction_tracker_dedupes_by_thread_and_turn_with_notice_metadata() {
        let mut tracker = CodexContextCompactionTracker::default();
        let first = tracker
            .observe_notification(
                "thread/compacted",
                &json!({
                    "threadId": "thread-1",
                    "turnId": "turn-1"
                }),
            )
            .expect("first compaction key")
            .into_transcript_notice();

        assert_eq!(first.item_id(), Some("thread-1:turn-1"));
        assert!(matches!(
            first,
            TranscriptEvent::ToolOutput {
                method: Some(method),
                name: Some(name),
                body,
                ..
            } if method == TRANSCRIPT_CONTEXT_COMPACTION_METHOD
                && name == TRANSCRIPT_CONTEXT_COMPACTION_NAME
                && body == TRANSCRIPT_CONTEXT_COMPACTION_BODY
        ));
        assert!(
            tracker
                .observe_notification(
                    "item/completed",
                    &json!({
                        "threadId": "thread-1",
                        "turnId": "turn-1",
                        "item": {
                            "type": "contextCompaction",
                            "id": "item-1"
                        }
                    }),
                )
                .is_none()
        );
        assert!(
            tracker
                .observe_notification(
                    "rawResponseItem/completed",
                    &json!({
                        "threadId": "thread-1",
                        "turnId": "turn-1",
                        "item": {
                            "type": "context_compaction",
                            "id": "raw-1"
                        }
                    }),
                )
                .is_none()
        );
        assert!(
            tracker
                .observe_notification(
                    "thread/compacted",
                    &json!({
                        "threadId": "thread-1",
                        "turnId": "turn-2"
                    }),
                )
                .is_some()
        );
    }
}
