use super::run::{Chat, Outcome, string};
use super::*;
use crate::{
    agent_progress::Update,
    artifacts::{RequestUsageRecord, TranscriptEvent},
    harness_adapters::{HarnessRequest, HarnessStreamEvent as Event},
    log_redaction::{redact_command_text, redact_transcript_text},
};
use std::collections::{HashMap, HashSet};

// A saved wait closes an invocation audit. Keep only replay identities so
// the next audit cannot charge its calls again or repeat completed tools.
#[derive(Default, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Activity {
    revisions: HashMap<String, u64>,
    tools: HashSet<String>,
    usage_cursors: HashSet<String>,
    #[serde(skip)]
    deltas: HashMap<String, String>,
}

impl Activity {
    pub(super) fn observe(
        &mut self,
        method: &str,
        p: &Value,
        turn: &str,
        out: &mut Outcome,
        req: &HarnessRequest,
        chat: &mut Option<&mut dyn Chat>,
    ) -> Result<()> {
        let mut emit = |event: Event| -> Result<()> {
            if let Some(host) = chat.as_mut() {
                host.stream(event)?;
            } else if let Some(tx) = &req.execution.output.event_sender {
                let _ = tx.send(event);
            }
            Ok(())
        };
        let step_id = req.step_id.clone();
        let mut publish_usage = false;
        match method {
            "session/modelChanged" => {
                out.actual.model = Some(string(p, "modelId")?.into());
                out.actual.provider = p["providerId"]
                    .as_str()
                    .map(|provider| format!("muse/{provider}"));
            }
            "session/reasoningEffortChanged" => {
                ensure!(
                    p.get("reasoningEffort")
                        .is_some_and(|v| v.is_null() || v.is_string()),
                    "Invalid Muse effort evidence"
                );
                out.actual.effort = p["reasoningEffort"].as_str().map(str::to_owned);
            }
            "session/tokenUsage" => {
                ensure!(p["turnId"] == turn, "Foreign Muse usage");
                let cursor = string(p, "viewCursor")?;
                let record = usage(p, out);
                if record.model_id.is_some() {
                    out.actual.model.clone_from(&record.model_id);
                }
                if !self.usage_cursors.insert(cursor.into()) {
                    return Ok(());
                }
                out.usage.saturating_add_assign(record.usage());
                out.records.push(record);
                publish_usage = true;
            }
            "session/todoListChanged" => {
                use crate::agent_progress::{Entry, Status};
                let entries = p["items"]
                    .as_array()
                    .context("Invalid Muse todo list")?
                    .iter()
                    .filter_map(|i| {
                        let status = match i["status"].as_str()? {
                            "pending" => Status::Pending,
                            "inProgress" => Status::Active,
                            "completed" => Status::Completed,
                            _ => return None,
                        };
                        Some(Entry {
                            text: redact_transcript_text(i["text"].as_str()?),
                            status,
                        })
                    })
                    .collect();
                emit(Event::Progress {
                    step_id: step_id.clone(),
                    update: Update::Checklist(entries),
                })?;
            }
            "session/contextUsage" => {
                let used = p["usedTokens"]
                    .as_u64()
                    .context("Invalid Muse context usage")?;
                let capacity = p["windowTokens"].as_u64();
                if let Some(last) = out
                    .records
                    .last_mut()
                    .filter(|r| r.turn_id.as_deref() == Some(turn))
                {
                    last.context_used_tokens = Some(used);
                    last.context_window_tokens = capacity;
                    publish_usage = true;
                }
                emit(Event::Progress {
                    step_id: step_id.clone(),
                    update: Update::Context(Some(crate::agent_progress::Context {
                        used,
                        capacity,
                    })),
                })?;
            }
            "item/delta" => {
                let Some(text) = self.deltas.get_mut(string(p, "itemId")?) else {
                    return Ok(());
                };
                if p["field"].as_str().is_none_or(|f| f == "text") {
                    text.push_str(p["delta"].as_str().context("Invalid Muse delta")?);
                    // Hold the unfinished line so a split credential never reaches the UI.
                    if let Some(end) = text.rfind('\n') {
                        let line = redact_transcript_text(&text.drain(..=end).collect::<String>());
                        emit(Event::Progress {
                            step_id: step_id.clone(),
                            update: Update::ProviderNotice(Some(bounded_preview(line.trim()))),
                        })?;
                    }
                    if text.len() > 65536 {
                        self.deltas.remove(string(p, "itemId")?);
                    }
                }
            }
            "item/started" | "item/updated" | "item/completed" => {
                let i = &p["item"];
                if i["turnId"] != turn {
                    return Ok(());
                }
                let id = string(i, "itemId")?;
                let rev = i["revision"]
                    .as_u64()
                    .context("Missing Muse item revision")?;
                if self.revisions.get(id).is_some_and(|last| *last >= rev) {
                    return Ok(());
                }
                self.revisions.insert(id.into(), rev);
                let done = method == "item/completed"
                    || (method == "item/updated"
                        && matches!(
                            i["status"].as_str(),
                            Some("completed" | "failed" | "cancelled")
                        ));
                match i["kind"].as_str() {
                    Some("agentMessage") => {
                        if done {
                            self.deltas.remove(id);
                            emit(Event::Progress {
                                step_id: step_id.clone(),
                                update: Update::ProviderNotice(None),
                            })?;
                        } else {
                            self.deltas.entry(id.to_owned()).or_default();
                        }
                    }
                    Some("toolCall") => {
                        let name = redact_transcript_text(string(i, "tool")?);
                        if self.tools.insert(id.into()) {
                            out.usage.tool_calls += 1;
                            publish_usage = true;
                        }
                        let status = string(i, "status")?;
                        let shell = is_shell_tool(&name);
                        let command = if shell { shell_command(i) } else { None };
                        // A shell label describes a run whose command Muse did
                        // not expose. It is display text, never command metadata.
                        let label = if !done && shell && command.is_none() {
                            shell_label(i, status)
                        } else {
                            None
                        };
                        let notice = if done {
                            None
                        } else {
                            running_notice(command.as_deref(), label.as_deref())
                        };
                        let body = if done {
                            let output = ["visibleOutput", "failureReason", "result"]
                                .into_iter()
                                .find_map(|key| {
                                    i.get(key).and_then(Value::as_str).and_then(non_empty_str)
                                })
                                .unwrap_or_default();
                            redact_transcript_text(output)
                        } else {
                            label.unwrap_or_default()
                        };
                        let event = if done {
                            TranscriptEvent::tool_output(
                                Some(method.into()),
                                Some(name.clone()),
                                body,
                            )
                        } else {
                            TranscriptEvent::tool_call(
                                method,
                                Some(name.clone()),
                                Value::Null,
                                body,
                            )
                        }
                        .with_item_id(Some(id.into()))
                        .with_command(command)
                        .with_status(Some(status.into()));
                        emit(Event::SemanticTranscript {
                            step_id: step_id.clone(),
                            event,
                        })?;
                        emit(Event::Progress {
                            step_id: step_id.clone(),
                            update: Update::ProviderNotice(notice),
                        })?;
                    }
                    Some("compaction") if method == "item/completed" => {
                        out.usage.context_window_compactions += 1;
                        emit(Event::SemanticTranscript {
                            step_id: step_id.clone(),
                            event: crate::artifacts::TranscriptEvent::context_compaction()
                                .with_item_id(Some(id.to_owned())),
                        })?;
                        emit(Event::Progress {
                            step_id: step_id.clone(),
                            update: Update::Context(None),
                        })?;
                        publish_usage = true;
                    }
                    _ => {}
                }
            }
            _ => {}
        }
        if publish_usage {
            emit(Event::Usage {
                step_id,
                usage: out.usage,
                request_usage: out.records.clone(),
            })?;
        }
        Ok(())
    }
}

const SHELL_TOOLS: [&str; 3] = ["powershell", "shell", "bash"];
const COMMAND_KEYS: [&str; 4] = ["command", "cmd", "commandLine", "command_line"];
const PREVIEW_CHARS: usize = 200;

fn is_shell_tool(name: &str) -> bool {
    SHELL_TOOLS
        .iter()
        .any(|tool| tool.eq_ignore_ascii_case(name.trim()))
}

fn non_empty_str(text: &str) -> Option<&str> {
    (!text.trim().is_empty()).then_some(text)
}

fn non_empty_text<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value
        .get(key)
        .and_then(Value::as_str)
        .and_then(non_empty_str)
}

fn command_from_args_value(value: &Value) -> Option<String> {
    if let Some(command) = value.as_str() {
        return non_empty_str(command).map(str::to_owned);
    }
    for key in COMMAND_KEYS {
        match value.get(key) {
            Some(Value::String(command)) if !command.trim().is_empty() => {
                return Some(command.clone());
            }
            Some(Value::Array(parts)) => {
                let words: Vec<&str> = parts.iter().filter_map(Value::as_str).collect();
                if !words.is_empty() {
                    return Some(shell_words::join(words));
                }
            }
            _ => {}
        }
    }
    None
}

/// The exact command Muse exposes for a shell tool: the item's explicit
/// `commandText` first, then the command-bearing field of its serialized
/// `args` JSON. Titles and labels are never used here.
fn shell_command(item: &Value) -> Option<String> {
    if let Some(command) = non_empty_text(item, "commandText") {
        return Some(redact_command_text(command));
    }
    let args = item.get("args")?;
    let parsed;
    let value = match args {
        Value::String(text) => {
            parsed = serde_json::from_str::<Value>(text).ok()?;
            &parsed
        }
        other => other,
    };
    command_from_args_value(value).map(|command| redact_command_text(&command))
}

/// `displayLabel` carries one form per lifecycle state. Older or synthetic
/// records may still provide a plain string label.
fn tool_display_label<'a>(item: &'a Value, status: &str) -> Option<&'a str> {
    match item.get("displayLabel")? {
        Value::String(label) => non_empty_str(label),
        Value::Object(forms) => {
            let key = match status {
                "inProgress" => "active",
                "completed" => "done",
                _ => "neutral",
            };
            forms
                .get(key)
                .and_then(Value::as_str)
                .and_then(non_empty_str)
        }
        _ => None,
    }
}

/// Display-only fallback for shells without an extractable command. This is
/// used for the running event detail and ephemeral progress notice, and is
/// never stored as a command.
fn shell_label(item: &Value, status: &str) -> Option<String> {
    tool_display_label(item, status)
        .or_else(|| non_empty_text(item, "bashTitle"))
        .map(|label| bounded_preview(&redact_transcript_text(label.trim())))
        .filter(|label| !label.is_empty())
}

fn bounded_preview(text: &str) -> String {
    text.chars().take(PREVIEW_CHARS).collect()
}

fn notice_preview(text: &str) -> String {
    bounded_preview(text.lines().next().unwrap_or_default().trim())
}

fn running_notice(command: Option<&str>, label: Option<&str>) -> Option<String> {
    let detail = command
        .map(notice_preview)
        .filter(|preview| !preview.is_empty())
        .or_else(|| {
            label
                .map(notice_preview)
                .filter(|preview| !preview.is_empty())
        })?;
    Some(format!("Running {detail}"))
}

fn usage(p: &Value, out: &Outcome) -> RequestUsageRecord {
    let u = &p["usage"];
    let mut incomplete_reasons = vec![];
    let mut count = |v: &Value, reason: &str| {
        v.as_u64().unwrap_or_else(|| {
            incomplete_reasons.push(reason.to_owned());
            0
        })
    };
    let input_tokens = count(&p["promptTokens"], "input_tokens_missing");
    let output_tokens = count(&u["outputTokens"], "output_tokens_missing");
    let cached_value = u
        .get("cacheReadTokens")
        .filter(|v| !v.is_null())
        .unwrap_or(&u["cachedTokens"]);
    let cached_input_tokens = count(cached_value, "cached_input_tokens_missing");
    let reasoning_tokens = u["reasoningTokens"].as_u64();
    let model_id = p["modelId"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .map(str::to_owned);
    if model_id.is_none() {
        incomplete_reasons.push("observed_model_missing".into());
    }
    if reasoning_tokens.is_none() {
        incomplete_reasons.push("reasoning_tokens_missing".into());
    }
    if cached_input_tokens > input_tokens
        || reasoning_tokens.is_some_and(|n| n > output_tokens)
        || p.get("totalTokens")
            .is_some_and(|v| v.as_u64() != input_tokens.checked_add(output_tokens))
    {
        incomplete_reasons.push("inconsistent_muse_counters".into());
    }
    // MSP v1 exposes an estimated session total, never a billed per-call charge.
    let cost = &p["cumulative"]["cost"];
    let provider_estimate_usd = cost["usd"]
        .as_f64()
        .filter(|n| *n >= 0.)
        .and_then(serde_json::Number::from_f64);
    if cost["partial"] == true {
        incomplete_reasons.push("partial_provider_estimate".into());
    }
    RequestUsageRecord {
        model: p["reportedModelId"]
            .as_str()
            .map(str::to_owned)
            .or_else(|| model_id.clone()),
        model_id,
        provider: out.actual.provider.clone(),
        thread_id: out.actual.thread_id.clone(),
        turn_id: out.actual.turn_id.clone(),
        effective_effort: out.actual.effort.clone(),
        input_tokens,
        output_tokens,
        cached_input_tokens,
        reasoning_tokens,
        provider_estimate_usd,
        cache_write_input_tokens: u["cacheWriteTokens"].as_u64(),
        incomplete_reasons,
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn muse_usage_is_per_call_and_preserves_partial_evidence() {
        let mut event = json!({"promptTokens":50,"totalTokens":60,"modelId":"muse-ember-1.1","usage":{"cachedTokens":20,"reasoningTokens":6,"outputTokens":10},"cumulative":{"cost":{"usd":0,"partial":false}}});
        let out = Outcome::default();
        let record = usage(&event, &out);
        assert!(record.is_complete());
        assert_eq!(record.reasoning_tokens, Some(6));
        assert_eq!(record.usage().tokens_written, 10);
        assert_eq!(record.usage().tokens_read, 50);
        assert_eq!(record.provider_estimate_usd.unwrap().as_f64(), Some(0.));
        assert!(record.reported_turn_usd.is_none());
        event["usage"]["cachedTokens"] = json!(51);
        assert!(!usage(&event, &out).is_complete());
        event["promptTokens"] = Value::Null;
        let incomplete = usage(&event, &out);
        assert!(
            incomplete
                .incomplete_reasons
                .contains(&"input_tokens_missing".to_string())
        );
        assert_eq!(incomplete.output_tokens, 10);
    }

    #[test]
    fn muse_usage_prefers_cache_read_tokens_and_falls_back() {
        let mut event = json!({"promptTokens":50,"totalTokens":60,"modelId":"muse-ember-1.1","usage":{"cachedTokens":20,"cacheReadTokens":12,"reasoningTokens":6,"outputTokens":10}});
        let out = Outcome::default();
        let record = usage(&event, &out);
        assert_eq!(record.cached_input_tokens, 12);
        event["usage"]["cacheReadTokens"] = Value::Null;
        let record = usage(&event, &out);
        assert_eq!(record.cached_input_tokens, 20);
    }

    use crate::harness_adapters::{HarnessExecution, HarnessRequest};
    use crate::workflows::types::{HarnessKind, PermissionPosture, StepArtifactFormat, StepMode};
    use std::time::Duration;
    use tokio::sync::mpsc;

    fn drive(observations: &[(&str, Value)]) -> (Vec<Event>, Outcome) {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let mut execution = HarnessExecution::default();
        execution.output.event_sender = Some(tx);
        let req = HarnessRequest {
            harness: HarnessKind::Muse,
            harness_role: None,
            step_id: "step".into(),
            skill: None,
            skill_source: None,
            prompt: "prompt".into(),
            image_attachments: vec![],
            cwd: camino::Utf8PathBuf::from("."),
            output_schema: Value::Null,
            output_format: StepArtifactFormat::Json,
            timeout: Duration::ZERO,
            mode: StepMode::ReadOnly,
            permission: PermissionPosture::ReadOnly,
            options: Default::default(),
            execution,
        };
        let mut activity = Activity::default();
        let mut out = Outcome::default();
        let mut chat: Option<&mut dyn Chat> = None;
        for (method, item) in observations {
            activity
                .observe(
                    method,
                    &json!({"item": item}),
                    "turn-1",
                    &mut out,
                    &req,
                    &mut chat,
                )
                .unwrap();
        }
        let mut events = Vec::new();
        while let Ok(event) = rx.try_recv() {
            events.push(event);
        }
        (events, out)
    }

    fn tool_item(revision: u64, tool: &str, status: &str, extra: Value) -> Value {
        let mut item = json!({
            "itemId": "tool-1", "kind": "toolCall", "tool": tool,
            "turnId": "turn-1", "revision": revision, "status": status,
        });
        if let Some(fields) = extra.as_object() {
            item.as_object_mut().unwrap().extend(
                fields
                    .iter()
                    .map(|(key, value)| (key.clone(), value.clone())),
            );
        }
        item
    }

    fn transcript_events(events: &[Event]) -> Vec<&TranscriptEvent> {
        events
            .iter()
            .filter_map(|event| match event {
                Event::SemanticTranscript { event, .. } => Some(event),
                _ => None,
            })
            .collect()
    }

    fn notices(events: &[Event]) -> Vec<Option<String>> {
        events
            .iter()
            .filter_map(|event| match event {
                Event::Progress {
                    update: Update::ProviderNotice(notice),
                    ..
                } => Some(notice.clone()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn muse_powershell_running_event_carries_args_command_without_generated_body() {
        let (events, out) = drive(&[(
            "item/started",
            tool_item(
                1,
                "powershell",
                "inProgress",
                json!({"args": "{\"command\":\"cargo test --lib muse\"}"}),
            ),
        )]);
        let transcript = transcript_events(&events);
        assert_eq!(transcript.len(), 1);
        let event = transcript[0];
        assert_eq!(
            event.kind(),
            crate::artifacts::TranscriptEventKind::ToolCall
        );
        assert_eq!(event.body(), "");
        assert_eq!(event.command(), Some("cargo test --lib muse"));
        assert_eq!(event.item_id(), Some("tool-1"));
        assert_eq!(event.status(), Some("inProgress"));
        assert!(matches!(
            event,
            TranscriptEvent::ToolCall {
                name: Some(name), ..
            } if name == "powershell"
        ));
        assert_eq!(
            notices(&events),
            [Some("Running cargo test --lib muse".into())]
        );
        assert_eq!(out.usage.tool_calls, 1);
    }

    #[test]
    fn muse_shell_tools_share_command_extraction() {
        for tool in ["powershell", "shell", "bash"] {
            let (events, _) = drive(&[(
                "item/started",
                tool_item(
                    1,
                    tool,
                    "inProgress",
                    json!({"args": "{\"command\":\"cargo check\"}"}),
                ),
            )]);
            assert_eq!(
                transcript_events(&events)[0].command(),
                Some("cargo check"),
                "{tool}"
            );
            assert_eq!(
                notices(&events),
                [Some("Running cargo check".into())],
                "{tool}"
            );
        }
    }

    #[test]
    fn muse_command_text_takes_precedence_over_args() {
        for (extra, expected) in [
            (
                json!({"commandText": "from text", "args": "{\"command\":\"from args\"}"}),
                "from text",
            ),
            (json!({"args": "{\"cmd\":\"from cmd\"}"}), "from cmd"),
            (json!({"args": {"command": "from object"}}), "from object"),
            (
                json!({"commandText": "  ", "args": "{\"command\":\"after blank\"}"}),
                "after blank",
            ),
        ] {
            let (events, _) = drive(&[("item/started", tool_item(1, "bash", "inProgress", extra))]);
            assert_eq!(transcript_events(&events)[0].command(), Some(expected));
        }
    }

    #[test]
    fn muse_shell_completion_records_output_without_tool_prefix() {
        let running = json!({"commandText": "cargo test"});
        let completed = json!({"commandText": "cargo test", "visibleOutput": "test ok\n"});
        let (events, _) = drive(&[
            (
                "item/started",
                tool_item(1, "powershell", "inProgress", running),
            ),
            (
                "item/completed",
                tool_item(2, "powershell", "completed", completed),
            ),
        ]);
        let transcript = transcript_events(&events);
        assert_eq!(transcript.len(), 2);
        assert_eq!(transcript[0].item_id(), transcript[1].item_id());
        assert_eq!(transcript[1].body(), "test ok\n");
        assert_eq!(transcript[1].command(), Some("cargo test"));
        assert_eq!(transcript[1].status(), Some("completed"));
        assert_eq!(notices(&events), [Some("Running cargo test".into()), None]);
    }

    #[test]
    fn muse_shell_without_command_uses_label_as_display_fallback() {
        let (events, _) = drive(&[(
            "item/started",
            tool_item(1, "bash", "inProgress", json!({"bashTitle": "cargo build"})),
        )]);
        let transcript = transcript_events(&events);
        assert_eq!(transcript[0].command(), None);
        assert_eq!(transcript[0].body(), "cargo build");
        assert_eq!(notices(&events), [Some("Running cargo build".into())]);

        let labels = json!({
            "displayLabel": {
                "active": "shown label",
                "done": "finished label",
                "neutral": "failed label",
            },
            "bashTitle": "hidden title",
        });
        let (events, _) = drive(&[
            (
                "item/started",
                tool_item(1, "shell", "inProgress", labels.clone()),
            ),
            (
                "item/completed",
                tool_item(
                    2,
                    "shell",
                    "completed",
                    json!({
                        "displayLabel": labels["displayLabel"],
                        "visibleOutput": "done",
                    }),
                ),
            ),
        ]);
        let transcript = transcript_events(&events);
        assert_eq!(transcript[0].command(), None);
        assert_eq!(transcript[0].body(), "shown label");
        assert_eq!(transcript[1].command(), None);
        assert_eq!(transcript[1].body(), "done");
        assert_eq!(notices(&events), [Some("Running shown label".into()), None]);

        let (events, _) = drive(&[(
            "item/started",
            tool_item(
                1,
                "shell",
                "inProgress",
                json!({"displayLabel": "legacy label", "bashTitle": "hidden title"}),
            ),
        )]);
        assert_eq!(transcript_events(&events)[0].body(), "legacy label");
        assert_eq!(notices(&events), [Some("Running legacy label".into())]);

        let (events, _) = drive(&[(
            "item/started",
            tool_item(
                1,
                "bash",
                "inProgress",
                json!({"args": "{not json", "bashTitle": "fallback title"}),
            ),
        )]);
        assert_eq!(transcript_events(&events)[0].command(), None);
        assert_eq!(transcript_events(&events)[0].body(), "fallback title");
        assert_eq!(notices(&events), [Some("Running fallback title".into())]);

        let long_label = "y".repeat(300);
        let (events, _) = drive(&[(
            "item/started",
            tool_item(1, "bash", "inProgress", json!({"bashTitle": long_label})),
        )]);
        assert_eq!(transcript_events(&events)[0].body(), "y".repeat(200));
        assert_eq!(
            notices(&events),
            [Some(format!("Running {}", "y".repeat(200)))]
        );

        let (events, _) = drive(&[(
            "item/started",
            tool_item(1, "powershell", "inProgress", json!({})),
        )]);
        let transcript = transcript_events(&events);
        assert_eq!(transcript[0].command(), None);
        assert_eq!(transcript[0].body(), "");
        assert_eq!(notices(&events), [None]);
    }

    #[test]
    fn muse_failed_tool_uses_redacted_failure_detail_without_name() {
        let (events, _) = drive(&[
            (
                "item/started",
                tool_item(
                    1,
                    "powershell",
                    "inProgress",
                    json!({"args": "{\"command\":\"cargo test\"}"}),
                ),
            ),
            (
                "item/completed",
                tool_item(
                    2,
                    "powershell",
                    "failed",
                    json!({
                        "args": "{\"command\":\"cargo test\"}",
                        "failureReason": "exit code 101 --password hunter2",
                    }),
                ),
            ),
        ]);
        let transcript = transcript_events(&events);
        assert_eq!(transcript[1].command(), Some("cargo test"));
        assert_eq!(transcript[1].status(), Some("failed"));
        assert_eq!(transcript[1].body(), "exit code 101 --password [REDACTED]");
        assert!(!transcript[1].body().contains("powershell"));
        assert_eq!(notices(&events), [Some("Running cargo test".into()), None]);
    }

    #[test]
    fn muse_multiline_command_stays_intact_and_notice_previews_first_line() {
        let command = "cargo test\nsecond line\nthird line";
        let (events, _) = drive(&[(
            "item/started",
            tool_item(
                1,
                "powershell",
                "inProgress",
                json!({"commandText": command}),
            ),
        )]);
        assert_eq!(transcript_events(&events)[0].command(), Some(command));
        assert_eq!(notices(&events), [Some("Running cargo test".into())]);

        let long = format!("{}\nsecond", "x".repeat(300));
        let (events, _) = drive(&[(
            "item/started",
            tool_item(1, "powershell", "inProgress", json!({"commandText": long})),
        )]);
        assert_eq!(
            notices(&events),
            [Some(format!("Running {}", "x".repeat(200)))]
        );
    }

    #[test]
    fn muse_tool_events_redact_secrets_in_command_output_and_notice() {
        let bearer_secret = ["top", "secret123"].concat();
        let output = format!("Authorization: Bearer {bearer_secret}\nfailed --password hunter2");
        let (events, _) = drive(&[
            (
                "item/started",
                tool_item(
                    1,
                    "powershell",
                    "inProgress",
                    json!({"commandText": "cargo test --password hunter2"}),
                ),
            ),
            (
                "item/completed",
                tool_item(
                    2,
                    "powershell",
                    "failed",
                    json!({
                        "commandText": "cargo test --password hunter2",
                        "visibleOutput": output,
                    }),
                ),
            ),
        ]);
        let transcript = transcript_events(&events);
        for event in &transcript {
            assert!(!event.command().unwrap_or_default().contains("hunter2"));
            assert!(!event.body().contains("hunter2"));
            assert!(!event.body().contains(&bearer_secret));
        }
        assert!(transcript[0].command().unwrap().contains("[REDACTED]"));
        assert!(transcript[1].body().contains("[REDACTED]"));
        assert_eq!(transcript[1].status(), Some("failed"));
        for notice in notices(&events).into_iter().flatten() {
            assert!(!notice.contains("hunter2"), "{notice}");
        }

        let (events, _) = drive(&[(
            "item/started",
            tool_item(
                1,
                "bash",
                "inProgress",
                json!({
                    "displayLabel": {
                        "active": "deploy --password hunter2",
                        "done": "deployed",
                        "neutral": "deploy failed",
                    },
                }),
            ),
        )]);
        let body = transcript_events(&events)[0].body().to_owned();
        assert!(!body.contains("hunter2"), "{body}");
        assert!(body.contains("[REDACTED]"), "{body}");
        let notice = notices(&events)[0].clone().unwrap();
        assert!(!notice.contains("hunter2"), "{notice}");
        assert!(notice.contains("[REDACTED]"), "{notice}");
    }

    #[test]
    fn muse_non_shell_tools_keep_name_out_of_bodies() {
        let (events, out) = drive(&[
            (
                "item/started",
                tool_item(1, "read", "inProgress", json!({})),
            ),
            (
                "item/completed",
                tool_item(
                    2,
                    "read",
                    "completed",
                    json!({"visibleOutput": "file contents"}),
                ),
            ),
        ]);
        let transcript = transcript_events(&events);
        assert_eq!(transcript.len(), 2);
        assert_eq!(transcript[0].body(), "");
        assert_eq!(transcript[0].command(), None);
        assert_eq!(transcript[1].body(), "file contents");
        assert_eq!(transcript[1].command(), None);
        for event in &transcript {
            assert!(matches!(
                event,
                TranscriptEvent::ToolCall {
                    name: Some(name), ..
                } | TranscriptEvent::ToolOutput {
                    name: Some(name), ..
                }
                if name == "read"
            ));
        }
        assert_eq!(notices(&events), [None, None]);
        assert_eq!(out.usage.tool_calls, 1);
    }

    #[test]
    fn muse_tool_revisions_still_deduplicate() {
        let item = tool_item(
            1,
            "powershell",
            "inProgress",
            json!({"commandText": "cargo test"}),
        );
        let (events, out) = drive(&[("item/started", item.clone()), ("item/updated", item)]);
        assert_eq!(transcript_events(&events).len(), 1);
        assert_eq!(out.usage.tool_calls, 1);
    }

    #[test]
    fn muse_terminal_update_completes_tool_and_clears_notice() {
        let (events, out) = drive(&[
            (
                "item/started",
                tool_item(
                    1,
                    "powershell",
                    "inProgress",
                    json!({"commandText": "cargo test"}),
                ),
            ),
            (
                "item/updated",
                tool_item(
                    2,
                    "powershell",
                    "completed",
                    json!({"commandText": "cargo test", "visibleOutput": "ok\n"}),
                ),
            ),
        ]);
        let transcript = transcript_events(&events);
        assert_eq!(transcript.len(), 2);
        assert_eq!(
            transcript[1].kind(),
            crate::artifacts::TranscriptEventKind::ToolOutput
        );
        assert_eq!(transcript[1].body(), "ok\n");
        assert_eq!(transcript[1].command(), Some("cargo test"));
        assert_eq!(transcript[1].status(), Some("completed"));
        assert_eq!(notices(&events), [Some("Running cargo test".into()), None]);
        assert_eq!(out.usage.tool_calls, 1);
    }
}
