use super::super::common::parse_harness_json;
use super::super::deps::*;
use super::super::*;
use crate::codex_app_server::{CodexAppServerMessage, CodexAppServerRawJsonlTail};
use crate::codex_semantic::{
    AssistantKey, async_message, codex_item_is_agent_or_plan_output, codex_item_is_turn_progress,
    codex_notification_item, codex_notification_transcript_event,
};
use crate::harness_output::{BoundedTextTail, append_bytes_lossless};

pub(super) async fn drain_codex_app_server_raw_jsonl(
    request: &HarnessRequest,
    stderr: &mut BoundedTextTail,
    expected_thread_id: &str,
    expected_turn_id: &str,
    raw_jsonl: CodexAppServerRawJsonlTail,
) -> Result<()> {
    if raw_jsonl.is_empty() {
        return Ok(());
    }
    if let Some(marker) = raw_jsonl.truncation_marker_line() {
        append_stderr(request, stderr, &format!("{marker}\n")).await?;
    }
    for raw in raw_jsonl.into_lines() {
        match classify_drained_codex_app_server_message(raw) {
            CodexAppServerMessage::Notification {
                method,
                params,
                raw,
            } => {
                if reject_stale_codex_notification(
                    request,
                    stderr,
                    &method,
                    &params,
                    expected_thread_id,
                    expected_turn_id,
                )
                .await?
                {
                    continue;
                }
                append_stderr(request, stderr, &format!("{raw}\n")).await?;
            }
            CodexAppServerMessage::Response { raw, .. }
            | CodexAppServerMessage::Request { raw, .. }
            | CodexAppServerMessage::Invalid { raw } => {
                append_stderr(request, stderr, &format!("{raw}\n")).await?;
            }
        }
    }
    Ok(())
}

fn classify_drained_codex_app_server_message(raw: String) -> CodexAppServerMessage {
    let Ok(value) = serde_json::from_str::<Value>(&raw) else {
        return CodexAppServerMessage::Invalid { raw };
    };
    let Some(object) = value.as_object() else {
        return CodexAppServerMessage::Invalid { raw };
    };
    let id = object.get("id").cloned();
    let method = object
        .get("method")
        .and_then(Value::as_str)
        .map(str::to_owned);
    match (id, method) {
        (Some(id), Some(method)) => CodexAppServerMessage::Request {
            id,
            method,
            params: object.get("params").cloned().unwrap_or(Value::Null),
            raw,
        },
        (Some(id), None) => CodexAppServerMessage::Response {
            id,
            result: object.get("result").cloned(),
            error: object.get("error").cloned(),
            raw,
        },
        (None, Some(method)) => CodexAppServerMessage::Notification {
            method,
            params: object.get("params").cloned().unwrap_or(Value::Null),
            raw,
        },
        (None, None) => CodexAppServerMessage::Invalid { raw },
    }
}

pub(super) async fn reject_stale_codex_notification(
    request: &HarnessRequest,
    stderr: &mut BoundedTextTail,
    method: &str,
    params: &Value,
    expected_thread_id: &str,
    expected_turn_id: &str,
) -> Result<bool> {
    let staleness =
        codex_notification_staleness(method, params, expected_thread_id, expected_turn_id);
    if !staleness.is_stale() {
        return Ok(false);
    }
    append_stderr(
        request,
        stderr,
        &stale_codex_notification_diagnostic(
            method,
            expected_thread_id,
            expected_turn_id,
            staleness,
        ),
    )
    .await?;
    Ok(true)
}

#[derive(Clone, Copy)]
struct CodexNotificationStaleness<'a> {
    thread_id: Option<&'a str>,
    turn_id: Option<&'a str>,
    stale_thread_id: Option<&'a str>,
    stale_turn_id: Option<&'a str>,
}

impl CodexNotificationStaleness<'_> {
    fn is_stale(self) -> bool {
        self.stale_thread_id.is_some() || self.stale_turn_id.is_some()
    }
}

fn codex_notification_staleness<'a>(
    method: &str,
    params: &'a Value,
    expected_thread_id: &str,
    expected_turn_id: &str,
) -> CodexNotificationStaleness<'a> {
    let thread_ids = [
        codex_notification_string_field(params, "threadId"),
        codex_notification_string_field(params, "thread_id"),
    ];
    let turn_ids = [
        codex_notification_string_field(params, "turnId"),
        codex_notification_string_field(params, "turn_id"),
        if method == "turn/completed" {
            params
                .get("turn")
                .and_then(|turn| codex_notification_string_field(turn, "id"))
        } else {
            None
        },
    ];
    CodexNotificationStaleness {
        thread_id: first_codex_notification_id(&thread_ids),
        turn_id: first_codex_notification_id(&turn_ids),
        stale_thread_id: first_stale_codex_notification_id(&thread_ids, expected_thread_id),
        stale_turn_id: first_stale_codex_notification_id(&turn_ids, expected_turn_id),
    }
}

fn codex_notification_string_field<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value
        .get(key)
        .and_then(Value::as_str)
        .filter(|id| !id.trim().is_empty())
}

fn first_codex_notification_id<'a>(ids: &[Option<&'a str>]) -> Option<&'a str> {
    ids.iter().find_map(|id| *id)
}

fn first_stale_codex_notification_id<'a>(
    ids: &[Option<&'a str>],
    expected_id: &str,
) -> Option<&'a str> {
    ids.iter()
        .filter_map(|id| *id)
        .find(|actual_id| *actual_id != expected_id)
}

fn stale_codex_notification_diagnostic(
    method: &str,
    expected_thread_id: &str,
    expected_turn_id: &str,
    staleness: CodexNotificationStaleness<'_>,
) -> String {
    format!(
        "Rejected stale Codex app-server notification {method}: expected threadId={expected_thread_id} turnId={expected_turn_id}; actual threadId={} turnId={}\n",
        codex_notification_id_for_display(staleness.stale_thread_id.or(staleness.thread_id)),
        codex_notification_id_for_display(staleness.stale_turn_id.or(staleness.turn_id)),
    )
}

fn codex_notification_id_for_display(id: Option<&str>) -> &str {
    id.unwrap_or("<missing>")
}

pub(super) fn is_rate_limit_retry(method: &str, params: &Value) -> bool {
    method == "error"
        && params["willRetry"] == true
        && params["error"]["codexErrorInfo"]
            .as_object()
            .is_some_and(|info| info.values().any(|detail| detail["httpStatusCode"] == 429))
}

// Protocol activity also includes heartbeats, diagnostics and usage snapshots.
// Only actual model/tool progress or a terminal event ends the retry wait.
pub(super) fn ends_rate_limit_wait(method: &str, params: &Value) -> bool {
    match method {
        "error" => params["willRetry"] == false,
        "item/reasoning/summaryTextDelta"
        | "item/reasoning/textDelta"
        | "item/agentMessage/delta"
        | "item/plan/delta" => params["delta"]
            .as_str()
            .is_some_and(|text| !text.is_empty()),
        "turn/completed"
        | "turn/plan/updated"
        | "turn/diff/updated"
        | "item/reasoning/summaryPartAdded"
        | "item/commandExecution/outputDelta"
        | "item/commandExecution/terminalInteraction"
        | "command/exec/outputDelta"
        | "process/outputDelta"
        | "item/fileChange/outputDelta"
        | "item/fileChange/patchUpdated"
        | "item/mcpToolCall/progress" => true,
        "item/started" | "item/completed" | "rawResponseItem/completed" => {
            codex_notification_item(params).is_some_and(codex_item_is_turn_progress)
        }
        _ => false,
    }
}

pub(super) async fn handle_codex_notification(
    request: &HarnessRequest,
    stdout: &mut BoundedTextTail,
    stderr: &mut BoundedTextTail,
    final_message: &mut CodexFinalMessageTracker,
    method: &str,
    params: &Value,
    raw: &str,
) -> Result<()> {
    if request.step_id == PLAN_DIFFICULTY_INVOCATION
        && matches!(
            method,
            "item/started" | "item/completed" | "rawResponseItem/completed"
        )
        && codex_notification_item(params).is_some_and(crate::codex_semantic::codex_item_is_tool)
    {
        bail!("unexpected tool use during Plan classification");
    }
    for (tail, metadata) in final_message.logs.finish(method, params) {
        append_stdout(request, stdout, &tail).await?;
        if let Some(metadata) = metadata {
            emit_semantic_transcript_event(request, metadata.into_event(tail));
        }
    }
    if method == "item/completed"
        && let Some(item) = codex_notification_item(params)
    {
        // Capture the anonymous ordinal before observe advances it.
        final_message.set_completed_item(item);
    }
    final_message.messages.structured = request.output_format == StepArtifactFormat::Json;
    let images = request.execution.output.images.as_ref();
    for event in final_message
        .messages
        .observe_images(method, params, images)
    {
        emit_semantic_transcript_event(request, event);
    }
    let plans = images.filter(|_| request.output_format == StepArtifactFormat::Markdown);
    if let Some(store) = plans {
        for event in final_message.plans.observe_plans(method, params, store) {
            emit_semantic_transcript_event(request, event);
        }
    }
    if method == "item/agentMessage/delta"
        && final_message
            .messages
            .excluded(&final_message.messages.current_key(params))
    {
        return Ok(());
    }
    let tracked_delta =
        method == "item/agentMessage/delta" || (plans.is_some() && method == "item/plan/delta");
    if !tracked_delta
        && let Some(mut event) = codex_notification_transcript_event(method, params, raw)
    {
        if method.ends_with("/outputDelta") || method == "item/plan/delta" {
            if method == "item/plan/delta" {
                final_message.push_delta(method, params, event.body());
            }
            final_message.logs.filter_event(method, params, &mut event);
            if !event.body().is_empty() {
                let safe = event.body().to_owned();
                emit_semantic_transcript_event(request, event);
                append_stdout(request, stdout, &safe).await?;
            }
            return Ok(());
        }
        emit_semantic_transcript_event(request, event);
    }
    match method {
        "item/agentMessage/delta" | "item/plan/delta" => {
            if let Some(delta) = params.get("delta").and_then(Value::as_str) {
                final_message.push_delta(method, params, delta);
                let safe = final_message.logs.filter(method, params, delta);
                append_stdout(request, stdout, &safe).await?;
            }
        }
        "item/commandExecution/outputDelta"
        | "command/exec/outputDelta"
        | "process/outputDelta"
        | "item/fileChange/outputDelta" => {}
        "warning" | "guardianWarning" | "configWarning" | "deprecationNotice" => {
            let message = params.get("message").and_then(Value::as_str).unwrap_or(raw);
            append_stderr(request, stderr, &format!("{message}\n")).await?;
        }
        "item/completed"
        | "turn/started"
        | "turn/completed"
        | "turn/diff/updated"
        | "turn/plan/updated"
        | "thread/started"
        | "thread/status/changed"
        | "thread/settings/updated"
        | "thread/tokenUsage/updated"
        | "thread/compacted"
        | "item/started"
        | "item/autoApprovalReview/started"
        | "item/autoApprovalReview/completed"
        | "rawResponseItem/completed"
        | "serverRequest/resolved"
        | "remoteControl/status/changed"
        | "account/updated"
        | "account/rateLimits/updated"
        | "model/rerouted"
        | "model/verification" => {}
        _ => {
            append_stderr(request, stderr, &format!("{raw}\n")).await?;
        }
    }
    Ok(())
}

pub(super) fn parse_codex_app_json_output(text: &str) -> Result<Option<Value>> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    if let Ok(value) = serde_json::from_str::<Value>(trimmed) {
        return Ok(Some(value));
    }
    parse_harness_json(trimmed)
}

fn codex_windows_sandbox_process_launch_failed(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.contains("windows sandbox: runner error: createprocessasuserw failed: 5")
        || lower.contains("createprocessasuserw failed: 5")
}

fn codex_windows_sandbox_process_launch_hint() -> &'static str {
    "; transcript shows Codex Windows sandbox process launch failures (CreateProcessAsUserW failed: 5); configure the Codex harness profile with approval_policy: \"full_access\" to run Codex without the Windows sandbox"
}

pub(super) fn ensure_turn_succeeded(turn: &Value) -> Result<()> {
    match turn.get("status").and_then(Value::as_str) {
        Some("completed") => Ok(()),
        Some("failed") => {
            let message = turn
                .get("error")
                .and_then(|error| error.get("message"))
                .and_then(Value::as_str)
                .unwrap_or("Codex app-server turn failed");
            let message = crate::log_redaction::scrub_images(message);
            if codex_windows_sandbox_process_launch_failed(&message) {
                bail!("{message}{}", codex_windows_sandbox_process_launch_hint());
            }
            bail!("Codex app-server turn failed: {message}")
        }
        Some(status) => bail!("Codex app-server turn ended with status {status}"),
        None => bail!("Codex app-server turn completed notification missing status"),
    }
}

fn final_turn_text(
    turn: &Value,
    messages: &crate::codex_semantic::AssistantMessages,
) -> Option<String> {
    let mut ordinal = 0;
    let mut result = None;
    for item in turn.get("items")?.as_array()? {
        if !codex_item_is_agent_or_plan_output(item) {
            continue;
        }
        if item["type"] != "plan" {
            let key = AssistantKey::next(item, &mut ordinal);
            if async_message(item) || messages.excluded(&key) {
                continue;
            }
        }
        if let Some(text) = item["text"].as_str() {
            result = Some(text);
        }
    }
    result.map(str::to_owned)
}

#[derive(Default)]
pub(crate) struct CodexFinalMessageTracker {
    logs: crate::codex_semantic::ImageStreams,
    pub(super) messages: crate::codex_semantic::AssistantMessages,
    plans: crate::codex_semantic::AssistantMessages,
    last_output: StreamedItem,
    last_assistant: Option<AssistantKey>,
    previous_output: Option<(AssistantKey, String)>,
    plan: StreamedItem,
    completed_plan: Option<String>,
}

#[derive(Default)]
struct StreamedItem {
    item_key: Option<String>,
    text: String,
}

impl StreamedItem {
    fn push_delta(&mut self, method: &str, params: &Value, delta: &str) {
        let item_key = params
            .get("itemId")
            .or_else(|| params.get("item_id"))
            .and_then(Value::as_str)
            .map(|item_id| format!("{method}:{item_id}"))
            .unwrap_or_else(|| method.to_owned());
        if self.item_key.as_deref() != Some(item_key.as_str()) {
            self.item_key = Some(item_key);
            self.text.clear();
        }
        self.text.push_str(delta);
    }
}

fn native_plan_text(item: &Value) -> Option<&str> {
    (item["type"] == "plan")
        .then(|| item["text"].as_str())?
        .map(str::trim)
        .filter(|text| !text.is_empty())
}

impl CodexFinalMessageTracker {
    pub(crate) fn observe_plan(&mut self, method: &str, params: &Value) {
        match method {
            "item/plan/delta" => {
                if let Some(delta) = params["delta"].as_str() {
                    self.push_delta(method, params, delta);
                }
            }
            "item/completed" => {
                if let Some(item) = codex_notification_item(params) {
                    self.set_completed_item(item);
                }
            }
            _ => {}
        }
    }

    fn push_delta(&mut self, method: &str, params: &Value, delta: &str) {
        if method == "item/plan/delta" {
            self.plan.push_delta(method, params, delta);
        }
        let key = (method == "item/agentMessage/delta").then(|| self.messages.current_key(params));
        self.select_output(key);
        self.last_output.push_delta(method, params, delta);
    }

    fn select_output(&mut self, key: Option<AssistantKey>) {
        if key == self.last_assistant {
            return;
        }
        // A late async classification must not displace the preceding result.
        let previous = std::mem::take(&mut self.last_output);
        if let Some(old) = self.last_assistant.take()
            && !self.messages.excluded(&old)
        {
            self.previous_output = Some((old, previous.text));
        }
        self.last_assistant = key;
    }

    pub(crate) fn plan_deltas(&self) -> &str {
        self.plan.text.trim_start()
    }

    pub(crate) fn finish(&self, turn: &Value, native_plan: bool) -> String {
        if native_plan {
            // The summary may contain only the last assistant message, even
            // when a complete native plan was delivered earlier in the turn.
            return turn["items"]
                .as_array()
                .into_iter()
                .flatten()
                .rev()
                .find_map(native_plan_text)
                .or(self.completed_plan.as_deref())
                .unwrap_or(self.plan.text.trim())
                .to_owned();
        }
        final_turn_text(turn, &self.messages).unwrap_or_else(|| {
            // Delivery can first appear on completion or in the turn summary.
            if self
                .last_assistant
                .as_ref()
                .is_some_and(|key| self.messages.excluded(key))
            {
                return self
                    .previous_output
                    .as_ref()
                    .filter(|(key, _)| !self.messages.excluded(key))
                    .map(|(_, text)| text.trim().to_owned())
                    .unwrap_or_default();
            }
            self.last_output.text.trim().to_owned()
        })
    }

    fn set_completed_item(&mut self, item: &Value) {
        let Some(text) = item.get("text").and_then(Value::as_str) else {
            return;
        };
        if !codex_item_is_agent_or_plan_output(item) || async_message(item) {
            return;
        }
        let key = (item["type"] != "plan").then(|| self.messages.current_key(item));
        if key.as_ref().is_some_and(|key| self.messages.excluded(key)) {
            return;
        }
        self.select_output(key);
        self.last_output.text = text.to_owned();
        if let Some(plan) = native_plan_text(item) {
            self.completed_plan = Some(plan.to_owned());
        }
    }
}

pub(super) fn emit_semantic_transcript_event(
    request: &HarnessRequest,
    event: crate::artifacts::TranscriptEvent,
) {
    if let Some(sender) = &request.execution.output.event_sender {
        let _ = sender.send(HarnessStreamEvent::SemanticTranscript {
            step_id: request.step_id.clone(),
            event,
        });
    }
}

pub(super) async fn append_stdout(
    request: &HarnessRequest,
    stdout: &mut BoundedTextTail,
    chunk: &str,
) -> Result<()> {
    let safe = crate::log_redaction::scrub_images(chunk);
    let chunk = safe.as_ref();
    stdout.push(chunk);
    if let Some(sender) = &request.execution.output.event_sender {
        let _ = sender.send(HarnessStreamEvent::Stdout {
            step_id: request.step_id.clone(),
            chunk: chunk.to_owned(),
        });
    }
    if let Some(path) = &request.execution.output.stdout_log_path {
        append_bytes_lossless(path, chunk.as_bytes()).await?;
    }
    if request.execution.output.event_sender.is_none()
        && let Some(path) = &request.execution.output.transcript_log_path
    {
        append_bytes_lossless(path, chunk.as_bytes()).await?;
    }
    Ok(())
}

pub(super) async fn append_stderr(
    request: &HarnessRequest,
    stderr: &mut BoundedTextTail,
    chunk: &str,
) -> Result<()> {
    let safe = crate::log_redaction::provider_log(chunk);
    let chunk = safe.as_str();
    stderr.push(chunk);
    if let Some(sender) = &request.execution.output.event_sender {
        let _ = sender.send(HarnessStreamEvent::Stderr {
            step_id: request.step_id.clone(),
            chunk: chunk.to_owned(),
        });
    }
    if let Some(path) = &request.execution.output.stderr_log_path {
        append_bytes_lossless(path, chunk.as_bytes()).await?;
    }
    if request.execution.output.event_sender.is_none()
        && let Some(path) = &request.execution.output.transcript_log_path
    {
        append_bytes_lossless(path, chunk.as_bytes()).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[tokio::test]
    async fn image_history_codex_workflow_synthesizes_only_ask() -> Result<()> {
        use crate::tui::image_history::{reference, tests::execution};
        let _shim = crate::codex_process_pool::CodexAppServerShim::new_with_mode("ask-chat");
        for (role, text) in [
            (HarnessRole::WorkflowAsk, ""),
            (HarnessRole::WorkflowAsk, "Existing [link](where)"),
            (HarnessRole::WorkflowPlan, ""),
        ] {
            let (_temp, root) = crate::test_support::temp_utf8_dir();
            let (store, chart) = execution(&root, "codex");
            let encoded = chart.split_once(',').unwrap().1.trim_end_matches(')');
            let item =
                json!({"type":"imageGeneration","status":"completed","id":"art","result":encoded});
            let notice = json!({"method":"item/completed","params":{
                "threadId":"saved","turnId":"reply","item":item
            }});
            let summary = json!({"method":"turn/completed","params":{"threadId":"saved","turn":{
                "id":"reply","status":"completed","items":[item,{"type":"agentMessage","text":text}]
            }}});
            std::fs::write(root.join("image-output"), format!("{notice}\n{summary}"))?;
            let mut request = crate::harness_adapters::tests::harness_request_for_command_contract(
                root,
                Some(role),
                HarnessOptions::default(),
                PermissionPosture::ReadOnly,
                StepArtifactFormat::Markdown,
            );
            let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
            request.prompt = "probe-images".into();
            request.execution.output.images = Some(store.clone());
            request.execution.output.event_sender = Some(tx);
            let response = super::super::run_codex_app_server(request).await?;
            let mut ids = vec![];
            while let Ok(event) = rx.try_recv() {
                if let HarnessStreamEvent::SemanticTranscript { event, .. } = event {
                    assert!(!event.body().contains(encoded));
                    ids.extend(reference(&event));
                }
            }
            assert!(!response.stderr.contains(encoded));
            assert_eq!(ids.len(), 1);
            assert!(store.resolve(ids[0]).is_ok());
            let answer = response.output.unwrap();
            if role == HarnessRole::WorkflowAsk && text.is_empty() {
                assert_eq!(
                    answer.markdown().unwrap(),
                    format!("![Image](forgra:image/{})", ids[0])
                );
                assert!(store.take_prepared());
            } else {
                assert_eq!(answer.markdown().unwrap(), text);
            }
        }
        Ok(())
    }

    #[tokio::test]
    async fn image_history_workflow_plan_replays_completed_markdown_and_references() -> Result<()> {
        use crate::tui::image_history::{reference, tests::execution};
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let (store, chart) = execution(&root, "plan");
        let body = format!("Build {chart} now");
        let mut request = crate::harness_adapters::tests::harness_request_for_command_contract(
            root,
            Some(HarnessRole::WorkflowPlan),
            HarnessOptions::default(),
            PermissionPosture::ReadOnly,
            StepArtifactFormat::Markdown,
        );
        request.execution.output.images = Some(store.clone());
        for (streamed, completed) in [(false, true), (true, true), (false, false)] {
            let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
            request.execution.output.event_sender = Some(tx);
            let mut tracker = CodexFinalMessageTracker::default();
            let mut input = Vec::new();
            if streamed {
                for part in body.as_bytes().chunks(7) {
                    input.push((
                        "item/plan/delta",
                        json!({"itemId":"p","delta":std::str::from_utf8(part)?}),
                    ));
                }
            }
            let item = json!({"id":"p","type":"plan","text":body});
            if completed {
                input.push(("item/completed", json!({"item":item})));
            }
            let turn = json!({"status":"completed","items":[item]});
            input.push(("turn/completed", json!({"turn":turn})));
            for (method, params) in input {
                handle_codex_notification(
                    &request,
                    &mut Default::default(),
                    &mut Default::default(),
                    &mut tracker,
                    method,
                    &params,
                    "",
                )
                .await?;
            }
            let events: Vec<_> = std::iter::from_fn(|| rx.try_recv().ok())
                .filter_map(|event| match event {
                    HarnessStreamEvent::SemanticTranscript { event, .. } => Some(event),
                    _ => None,
                })
                .collect();
            let image = events.iter().find_map(reference).unwrap();
            assert!(store.resolve(image).is_ok());
            let retained = store.handoff(&tracker.finish(&turn, true));
            assert_eq!(
                retained.text,
                format!("Build ![chart](forgra:image/{image}) now")
            );
            assert!(retained.events.is_empty());
            let index = events.iter().position(|e| reference(e).is_some()).unwrap();
            assert_eq!(events[index - 1].body(), retained.text);
            assert!(
                events[..index - 1]
                    .iter()
                    .all(|e| e.item_id() == events[index - 1].item_id()
                        && e.status() != events[index - 1].status())
            );
        }
        Ok(())
    }

    #[test]
    fn rate_limit_requires_structured_retryable_http_429() {
        let event: Value = serde_json::from_str(include_str!(
            "../../../tests/fixtures/codex-rate-limit.json"
        ))
        .unwrap();
        let mut params = event["params"].clone();
        assert!(is_rate_limit_retry("error", &params));
        assert!(!is_rate_limit_retry("warning", &params));
        for retry in [json!(false), Value::Null, json!("true")] {
            params["willRetry"] = retry;
            assert!(!is_rate_limit_retry("error", &params));
        }
        params["willRetry"] = json!(true);
        for info in [
            json!("serverOverloaded"),
            json!({"responseStreamDisconnected":{"httpStatusCode":null}}),
            json!({"responseStreamDisconnected":{"httpStatusCode":"429"}}),
            json!({"responseStreamDisconnected":{"httpStatusCode":503}}),
            Value::Null,
        ] {
            params["error"]["codexErrorInfo"] = info;
            assert!(!is_rate_limit_retry("error", &params));
        }
    }

    #[test]
    fn rate_limit_wait_only_ends_on_progress_or_termination() {
        for method in [
            "thread/read",
            "thread/status/changed",
            "thread/tokenUsage/updated",
            "account/rateLimits/updated",
            "warning",
            "error",
            "serverRequest/resolved",
        ] {
            assert!(!ends_rate_limit_wait(method, &json!({"willRetry":true})));
        }
        assert!(!ends_rate_limit_wait(
            "item/completed",
            &json!({"item":{"type":"contextCompaction"}})
        ));
        assert!(!ends_rate_limit_wait(
            "item/plan/delta",
            &json!({"delta":""})
        ));
        for role in ["assistant", "user", "developer"] {
            assert_eq!(
                ends_rate_limit_wait(
                    "rawResponseItem/completed",
                    &json!({"item":{"type":"message","role":role}})
                ),
                role == "assistant"
            );
        }
        for method in [
            "item/reasoning/summaryTextDelta",
            "item/reasoning/textDelta",
            "item/agentMessage/delta",
            "item/plan/delta",
            "turn/plan/updated",
            "item/commandExecution/outputDelta",
            "item/mcpToolCall/progress",
            "turn/completed",
        ] {
            assert!(ends_rate_limit_wait(method, &json!({"delta":"work"})));
        }
        for kind in [
            "agentMessage",
            "plan",
            "reasoning",
            "reasoning_summary",
            "commandExecution",
            "fileChange",
            "mcpToolCall",
        ] {
            assert!(ends_rate_limit_wait(
                "item/started",
                &json!({"item":{"type":kind}})
            ));
        }
        assert!(ends_rate_limit_wait("error", &json!({"willRetry":false})));
    }

    #[test]
    fn codex_message_notifications_do_not_replace_workflow_output() {
        let mut tracker = CodexFinalMessageTracker::default();
        let answer = json!({"type":"agentMessage","id":"answer","text":"artifact"});
        tracker.set_completed_item(&answer);
        for questions in [Value::Null, json!([{"title":"Color?"}])] {
            let notice = json!({"type":"agentMessage","id":"notice","delivery":"async","questions":questions,"phase":"final_answer","text":"ETA"});
            tracker.set_completed_item(&notice);
            assert_eq!(tracker.finish(&Value::Null, false), "artifact");
            assert_eq!(
                tracker.finish(&json!({"items":[answer,notice]}), false),
                "artifact"
            );
        }
    }

    #[test]
    fn codex_message_late_async_delivery_invalidates_streamed_fallback() {
        for method in ["item/completed", "turn/completed"] {
            for questions in [Value::Null, json!([{"title":"Color?"}])] {
                let mut tracker = CodexFinalMessageTracker::default();
                let params = json!({"itemId":"late","delta":"ETA"});
                tracker.messages.observe("item/agentMessage/delta", &params);
                tracker.push_delta("item/agentMessage/delta", &params, "ETA");
                assert_eq!(tracker.finish(&Value::Null, false), "ETA");
                let item = json!({"type":"agentMessage","id":"late","delivery":"async","questions":questions,"text":"ETA"});
                let params = json!({"item":item,"turn":{"items":[item]}});
                tracker.messages.observe(method, &params);
                assert_eq!(tracker.finish(&params["turn"], false), "");
                tracker.set_completed_item(
                    &json!({"type":"agentMessage","id":"answer","text":"artifact"}),
                );
                tracker.push_delta("item/agentMessage/delta", &json!({"itemId":"other"}), "ETA");
                tracker.messages.observe(
                    "item/completed",
                    &json!({"type":"agentMessage","id":"other","delivery":"async","text":"ETA"}),
                );
                assert_eq!(tracker.finish(&Value::Null, false), "artifact");
            }
        }
    }

    #[test]
    fn completed_agent_and_plan_items_update_final_message_tracking() {
        for item_type in ["agentMessage", "agent_message", "plan"] {
            let mut tracker = CodexFinalMessageTracker::default();

            tracker.set_completed_item(&json!({
                "type": item_type,
                "text": format!("completed {item_type}")
            }));

            assert_eq!(
                tracker.finish(&Value::Null, false),
                format!("completed {item_type}")
            );
        }
    }

    #[test]
    fn codex_notification_staleness_uses_available_thread_and_turn_ids() {
        assert!(
            !codex_notification_staleness(
                "thread/tokenUsage/updated",
                &json!({"threadId": "thread-1"}),
                "thread-1",
                "turn-2",
            )
            .is_stale()
        );
        assert!(
            !codex_notification_staleness(
                "item/agentMessage/delta",
                &json!({}),
                "thread-1",
                "turn-2",
            )
            .is_stale()
        );

        let snake_case_params = json!({"thread_id": "thread-1", "turn_id": "turn-1"});
        let stale_snake_case = codex_notification_staleness(
            "item/agentMessage/delta",
            &snake_case_params,
            "thread-1",
            "turn-2",
        );
        assert_eq!(stale_snake_case.stale_turn_id, Some("turn-1"));

        let completed_params = json!({"threadId": "thread-1", "turn": {"id": "turn-1"}});
        let stale_completed =
            codex_notification_staleness("turn/completed", &completed_params, "thread-1", "turn-2");
        assert_eq!(stale_completed.stale_turn_id, Some("turn-1"));
    }
}

#[test]
fn interactive_proposal_native_items() {
    let mut tracker = CodexFinalMessageTracker::default();
    let empty = serde_json::json!({});
    tracker.observe_plan(
        "turn/plan/updated",
        &serde_json::json!({"plan":[{"step":"inspect"}]}),
    );
    tracker.observe_plan(
        "item/completed",
        &serde_json::json!({"type":"agentMessage","text":"Which option?"}),
    );
    assert_eq!(tracker.finish(&empty, true), "");
    let mut completed = CodexFinalMessageTracker::default();
    completed.observe_plan(
        "item/completed",
        &serde_json::json!({"type":"plan","text":"only"}),
    );
    assert_eq!(completed.finish(&empty, true), "only");
    for delta in ["# P", "lan"] {
        tracker.observe_plan(
            "item/plan/delta",
            &serde_json::json!({"itemId":"a","delta":delta}),
        );
    }
    assert_eq!(tracker.finish(&empty, true), "# Plan");
    for _ in 0..2 {
        tracker.observe_plan(
            "item/completed",
            &serde_json::json!({"item":{"type":"plan","text":"full"}}),
        );
    }
    assert_eq!(tracker.finish(&empty, true), "full");
    assert_eq!(
        tracker.finish(
            &serde_json::json!({"items":[{"type":"plan","text":"final"}]}),
            true
        ),
        "final"
    );
}
