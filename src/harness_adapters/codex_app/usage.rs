use std::collections::BTreeSet;

use super::super::deps::*;
use super::super::*;
use crate::artifacts::StepUsageMetrics;
use crate::codex_semantic::{CodexContextCompactionTracker, codex_notification_item};

#[derive(Default)]
pub(crate) struct CodexUsageTracker {
    usage: StepUsageMetrics,
    completed_tool_item_ids: BTreeSet<String>,
    context_compactions: CodexContextCompactionTracker,
}

impl CodexUsageTracker {
    pub(crate) fn snapshot(&self) -> StepUsageMetrics {
        self.usage
    }

    pub(crate) fn observe_notification(
        &mut self,
        method: &str,
        params: &Value,
    ) -> Option<StepUsageMetrics> {
        let before = self.usage;
        if method == "thread/tokenUsage/updated" {
            self.observe_token_usage(params);
        }
        if method == "item/completed" {
            self.observe_completed_item(params);
        }
        if self
            .context_compactions
            .observe_notification(method, params)
            .is_some()
        {
            self.usage.context_window_compactions =
                self.usage.context_window_compactions.saturating_add(1);
        }
        (self.usage != before).then_some(self.usage)
    }

    fn observe_token_usage(&mut self, params: &Value) {
        let Some(total) = params
            .get("tokenUsage")
            .or_else(|| params.get("token_usage"))
            .and_then(|token_usage| token_usage.get("total"))
        else {
            return;
        };
        if let Some(tokens_read) = u64_field(total, "inputTokens", "input_tokens") {
            self.usage.tokens_read = tokens_read;
        }
        if let Some(tokens_written) = u64_field(total, "outputTokens", "output_tokens") {
            self.usage.tokens_written = tokens_written;
        }
        if let Some(tokens_cached) = u64_field(total, "cachedInputTokens", "cached_input_tokens") {
            self.usage.tokens_cached = tokens_cached;
        }
    }

    fn observe_completed_item(&mut self, params: &Value) {
        let Some(item) = codex_notification_item(params) else {
            return;
        };
        if !codex_item_is_completed_tool_call(item) {
            return;
        }
        if let Some(key) = codex_tool_item_key(params, item)
            && !self.completed_tool_item_ids.insert(key)
        {
            return;
        }
        self.usage.tool_calls = self.usage.tool_calls.saturating_add(1);
    }
}

pub(super) fn emit_usage_snapshot(request: &HarnessRequest, usage: StepUsageMetrics) {
    if usage.is_empty() {
        return;
    }
    if let Some(sender) = &request.execution.output.event_sender {
        let _ = sender.send(HarnessStreamEvent::Usage {
            step_id: request.step_id.clone(),
            usage,
        });
    }
}

fn u64_field(value: &Value, camel_case: &str, snake_case: &str) -> Option<u64> {
    value
        .get(camel_case)
        .or_else(|| value.get(snake_case))
        .and_then(Value::as_u64)
}

fn codex_item_is_completed_tool_call(item: &Value) -> bool {
    let kind = item.get("type").and_then(Value::as_str).unwrap_or_default();
    let normalized = normalize_codex_usage_name(kind);
    normalized.contains("commandexecution")
        || normalized == "execcommand"
        || normalized.contains("filechange")
        || normalized.contains("applypatch")
}

fn codex_tool_item_key(params: &Value, item: &Value) -> Option<String> {
    item.get("id")
        .or_else(|| item.get("itemId"))
        .or_else(|| item.get("item_id"))
        .or_else(|| params.get("itemId"))
        .or_else(|| params.get("item_id"))
        .and_then(Value::as_str)
        .map(str::to_owned)
}

fn normalize_codex_usage_name(name: &str) -> String {
    name.chars()
        .filter(|ch| ch.is_ascii_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn codex_usage_tracker_parses_cumulative_token_updates() {
        let mut tracker = CodexUsageTracker::default();

        let usage = tracker
            .observe_notification(
                "thread/tokenUsage/updated",
                &json!({
                    "tokenUsage": {
                        "total": {
                            "inputTokens": 100,
                            "outputTokens": 25,
                            "cachedInputTokens": 10
                        }
                    }
                }),
            )
            .unwrap();

        assert_eq!(usage.tokens_read, 100);
        assert_eq!(usage.tokens_written, 25);
        assert_eq!(usage.tokens_cached, 10);

        tracker.observe_notification(
            "thread/tokenUsage/updated",
            &json!({
                "tokenUsage": {
                    "total": {
                        "inputTokens": 120,
                        "outputTokens": 30,
                        "cachedInputTokens": 12
                    }
                }
            }),
        );

        assert_eq!(tracker.snapshot().tokens_read, 120);
        assert_eq!(tracker.snapshot().tokens_written, 30);
        assert_eq!(tracker.snapshot().tokens_cached, 12);
    }

    #[test]
    fn codex_usage_tracker_counts_completed_tool_items_once() {
        let mut tracker = CodexUsageTracker::default();

        tracker.observe_notification(
            "item/completed",
            &json!({"item": {"type": "commandExecution", "id": "cmd-1"}}),
        );
        tracker.observe_notification(
            "item/completed",
            &json!({"item": {"type": "commandExecution", "id": "cmd-1"}}),
        );
        tracker.observe_notification(
            "item/completed",
            &json!({"item": {"type": "fileChange", "id": "patch-1"}}),
        );
        tracker.observe_notification(
            "item/completed",
            &json!({"item": {"type": "agentMessage", "id": "agent-1", "text": "done"}}),
        );

        assert_eq!(tracker.snapshot().tool_calls, 2);
    }

    #[test]
    fn codex_usage_tracker_counts_three_compaction_surfaces_once() {
        let mut tracker = CodexUsageTracker::default();
        let thread_compacted = json!({
            "threadId": "thread-1",
            "turnId": "turn-1"
        });
        let item_completed = json!({
            "threadId": "thread-1",
            "turnId": "turn-1",
            "item": {
                "type": "contextCompaction",
                "id": "item-1"
            }
        });
        let raw_response_completed = json!({
            "threadId": "thread-1",
            "turnId": "turn-1",
            "item": {
                "type": "context_compaction",
                "id": "raw-1"
            }
        });

        tracker.observe_notification("thread/compacted", &thread_compacted);
        tracker.observe_notification("item/completed", &item_completed);
        tracker.observe_notification("rawResponseItem/completed", &raw_response_completed);

        assert_eq!(tracker.snapshot().context_window_compactions, 1);
    }
}
