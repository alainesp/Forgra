use std::collections::{BTreeMap, BTreeSet};

use super::super::deps::*;
use super::super::*;
use crate::artifacts::{RequestUsageRecord, RequestUsageWatermark, StepUsageMetrics};
use crate::codex_semantic::{CodexContextCompactionTracker, codex_notification_item};

#[derive(Default)]
pub(crate) struct CodexUsageTracker {
    usage: StepUsageMetrics,
    request_usage: Vec<RequestUsageRecord>,
    watermarks: BTreeMap<String, RequestUsageWatermark>,
    observed_model: Option<String>,
    observed_provider: Option<String>,
    observed_service_tier: Option<String>,
    fallback_model: Option<String>,
    fallback_provider: Option<String>,
    fallback_service_tier: Option<String>,
    completed_tool_item_ids: BTreeSet<String>,
    context_compactions: CodexContextCompactionTracker,
}

impl CodexUsageTracker {
    pub(crate) fn apply_question_selection(&self, options: &mut HarnessOptions) {
        if let Some(model) = &self.observed_model {
            options.model = Some(model.clone());
        }
        if let Some(tier) = self.observed_service_tier.as_deref()
            && let Some(speed) = CodexServiceTierOverride::ALL
                .into_iter()
                .find(|speed| speed.requested_label() == tier)
        {
            options.codex_service_tier = Some(speed);
        }
    }

    pub(crate) fn snapshot(&self) -> StepUsageMetrics {
        self.usage
    }

    pub(crate) fn request_usage(&self) -> Vec<RequestUsageRecord> {
        self.request_usage.clone()
    }

    pub(crate) fn seeded_from(records: &[RequestUsageRecord]) -> Self {
        let mut tracker = Self::default();
        for record in records {
            let Some(thread_id) = record.thread_id.as_deref() else {
                continue;
            };
            let Some(watermark) = record.cumulative_watermark else {
                continue;
            };
            tracker.watermarks.insert(thread_id.to_owned(), watermark);
        }
        tracker
    }

    pub(crate) fn continuing(usage: StepUsageMetrics, records: Vec<RequestUsageRecord>) -> Self {
        let mut tracker = Self::seeded_from(&records);
        tracker.usage = usage;
        tracker.request_usage = records;
        tracker
    }

    pub(crate) fn set_context(
        &mut self,
        observed_model: Option<&str>,
        observed_service_tier: Option<&str>,
        fallback_model: Option<&str>,
        fallback_service_tier: Option<&str>,
        observed_provider: Option<&str>,
        fallback_provider: Option<&str>,
    ) {
        if let Some(model) = normalized_value(observed_model) {
            self.observed_model = Some(model);
        }
        if let Some(service_tier) = normalized_value(observed_service_tier) {
            self.observed_service_tier = Some(service_tier);
        }
        if let Some(provider) = normalized_value(observed_provider) {
            self.observed_provider = Some(provider);
        }
        self.fallback_model = normalized_value(fallback_model);
        self.fallback_provider = normalized_value(fallback_provider);
        self.fallback_service_tier = normalized_value(fallback_service_tier);
    }

    pub(crate) fn observe_notification(
        &mut self,
        method: &str,
        params: &Value,
    ) -> Option<StepUsageMetrics> {
        let before = self.usage;
        let records_before = self.request_usage.len();
        if method == "thread/tokenUsage/updated" {
            self.observe_token_usage(params);
        }
        if method == "thread/settings/updated" {
            let settings = params.get("threadSettings").unwrap_or(params);
            if let Some(provider) =
                telemetry_string(settings, &["modelProvider", "provider", "model_provider"])
            {
                self.observed_provider = Some(provider);
            }
            if let Some(model) = telemetry_string(settings, &["model", "modelId", "model_id"]) {
                self.observed_model = Some(model);
            }
            if let Some(service_tier) = telemetry_service_tier(settings) {
                self.observed_service_tier = Some(service_tier);
            }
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
        (self.usage != before || self.request_usage.len() != records_before).then_some(self.usage)
    }

    fn observe_token_usage(&mut self, params: &Value) {
        let Some(token_usage) = params
            .get("tokenUsage")
            .or_else(|| params.get("token_usage"))
        else {
            return;
        };
        let Some(total_value) = token_usage.get("total") else {
            return;
        };
        let parsed_total = parse_request_counts(total_value);
        let total = parsed_total.watermark;
        if watermark_is_empty(total) && !parsed_total.has_required_counts {
            return;
        }
        let cumulative_incomplete_reasons = parsed_total
            .incomplete_reasons
            .iter()
            .map(|reason| format!("cumulative_{reason}"))
            .collect::<Vec<_>>();
        let thread_id = telemetry_string(params, &["threadId", "thread_id"]);
        let turn_id = telemetry_string(params, &["turnId", "turn_id"]);
        let last_value = token_usage.get("last").filter(|value| !value.is_null());
        let provider_keys = &["provider", "modelProvider", "model_provider"];
        if let Some(provider) = last_value
            .and_then(|v| telemetry_string(v, provider_keys))
            .or_else(|| telemetry_string(token_usage, provider_keys))
            .or_else(|| telemetry_string(params, provider_keys))
        {
            self.observed_provider = Some(provider);
        }
        if let Some(model) = last_value
            .and_then(|last| telemetry_string(last, &["model", "modelId", "model_id"]))
            .or_else(|| telemetry_string(token_usage, &["model", "modelId", "model_id"]))
            .or_else(|| telemetry_string(params, &["model", "modelId", "model_id"]))
        {
            self.observed_model = Some(model);
        }
        if let Some(service_tier) = last_value
            .and_then(telemetry_service_tier)
            .or_else(|| telemetry_service_tier(token_usage))
            .or_else(|| telemetry_service_tier(params))
        {
            self.observed_service_tier = Some(service_tier);
        }
        let watermark_key = thread_id.clone().unwrap_or_else(|| "<unknown>".to_owned());
        let previous = self.watermarks.get(&watermark_key).copied();
        if previous == Some(total) {
            return;
        }

        if watermark_is_empty(total) {
            // Retain reset-only updates in the records used to seed resumed turns.
            let mut reasons = cumulative_incomplete_reasons;
            if previous.is_some_and(|previous| !watermark_is_empty(previous)) {
                reasons.push("cumulative_counter_reset".to_owned());
            }
            self.push_record(thread_id, turn_id, total, Some(total), reasons);
            self.watermarks.insert(watermark_key, total);
            return;
        }

        let last = last_value.map(parse_request_counts);
        let delta = previous.and_then(|previous| watermark_delta(total, previous));
        let counter_reset = previous.is_some() && delta.is_none();
        let expected_delta = delta.unwrap_or(total);

        if let Some(last) = last {
            if request_counts(&expected_delta) != request_counts(&last.watermark) {
                match watermark_delta(expected_delta, last.watermark) {
                    Some(gap) if !watermark_is_empty(gap) => {
                        let mut reasons = vec![
                            "cumulative_usage_gap".to_owned(),
                            "request_boundaries_unknown".to_owned(),
                        ];
                        if gap.cache_write_input_tokens.is_none() {
                            reasons.push("cache_write_tokens_missing".to_owned());
                        }
                        reasons.extend(cumulative_incomplete_reasons.iter().cloned());
                        self.push_record(thread_id.clone(), turn_id.clone(), gap, None, reasons);
                    }
                    Some(_) => {}
                    None => {
                        let mut reasons = vec![
                            "last_usage_exceeds_cumulative_delta".to_owned(),
                            "request_boundaries_unknown".to_owned(),
                        ];
                        reasons.extend(cumulative_incomplete_reasons.iter().cloned());
                        if expected_delta.cache_write_input_tokens.is_none() {
                            reasons.push("cache_write_tokens_missing".to_owned());
                        }
                        if counter_reset {
                            reasons.push("cumulative_counter_reset".to_owned());
                        }
                        self.push_record(
                            thread_id.clone(),
                            turn_id,
                            expected_delta,
                            Some(total),
                            reasons,
                        );
                        self.watermarks.insert(watermark_key, total);
                        return;
                    }
                }
            }
            let mut reasons = last.incomplete_reasons;
            reasons.extend(cumulative_incomplete_reasons);
            if counter_reset {
                reasons.push("cumulative_counter_reset".to_owned());
            }
            self.push_record(
                thread_id.clone(),
                turn_id,
                last.watermark,
                Some(total),
                reasons,
            );
            if let (Some(last), Some(record)) = (last_value, self.request_usage.last_mut()) {
                record.cache_write_30m_tokens = u64_fields(
                    last,
                    &["cacheWrite30mInputTokens", "cache_write_30m_input_tokens"],
                );
                record.cache_write_12h_tokens = u64_fields(
                    last,
                    &["cacheWrite12hInputTokens", "cache_write_12h_input_tokens"],
                );
                if record.cache_write_input_tokens.is_none()
                    && let Some(writes) = record.cache_writes()
                {
                    self.usage.tokens_cache_written =
                        self.usage.tokens_cache_written.saturating_add(writes);
                    record
                        .incomplete_reasons
                        .retain(|reason| reason != "cache_write_tokens_missing");
                }
            }
        } else if !watermark_is_empty(expected_delta) {
            let mut reasons = vec!["request_boundaries_unknown".to_owned()];
            reasons.extend(cumulative_incomplete_reasons);
            if expected_delta.cache_write_input_tokens.is_none() {
                reasons.push("cache_write_tokens_missing".to_owned());
            }
            if counter_reset {
                reasons.push("cumulative_counter_reset".to_owned());
            }
            self.push_record(
                thread_id.clone(),
                turn_id,
                expected_delta,
                Some(total),
                reasons,
            );
        }
        self.watermarks.insert(watermark_key, total);
    }

    fn push_record(
        &mut self,
        thread_id: Option<String>,
        turn_id: Option<String>,
        counts: RequestUsageWatermark,
        cumulative_watermark: Option<RequestUsageWatermark>,
        mut incomplete_reasons: Vec<String>,
    ) {
        if thread_id.is_none() {
            incomplete_reasons.push("thread_id_missing".to_owned());
        }
        if turn_id.is_none() {
            incomplete_reasons.push("turn_id_missing".to_owned());
        }
        let model = self
            .observed_model
            .clone()
            .or_else(|| self.fallback_model.clone());
        if self.observed_model.is_none() {
            incomplete_reasons.push(
                if model.is_some() {
                    "model_unobserved"
                } else {
                    "model_missing"
                }
                .to_owned(),
            );
        }
        let provider = self
            .observed_provider
            .clone()
            .or_else(|| self.fallback_provider.clone());
        let mixed_gap = incomplete_reasons
            .iter()
            .any(|r| r == "request_boundaries_unknown")
            && self.request_usage.iter().any(|previous| {
                previous.thread_id == thread_id
                    && (previous.model != model || previous.provider != provider)
            });
        let model = if mixed_gap {
            incomplete_reasons.push("observed_model_missing".to_owned());
            None
        } else {
            model
        };
        let service_tier = self
            .observed_service_tier
            .clone()
            .or_else(|| self.fallback_service_tier.clone());
        if self.observed_service_tier.is_none() {
            incomplete_reasons.push(
                if service_tier.is_some() {
                    "service_tier_unobserved"
                } else {
                    "service_tier_missing"
                }
                .to_owned(),
            );
        }
        incomplete_reasons.sort();
        incomplete_reasons.dedup();
        let record = RequestUsageRecord {
            thread_id,
            turn_id,
            input_tokens: counts.input_tokens,
            output_tokens: counts.output_tokens,
            cached_input_tokens: counts.cached_input_tokens,
            cache_write_input_tokens: counts.cache_write_input_tokens,
            model,
            service_tier,
            provider,
            cumulative_watermark,
            incomplete_reasons,
            ..RequestUsageRecord::default()
        };
        self.usage.saturating_add_assign(record.usage());
        self.request_usage.push(record);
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

pub(super) fn emit_usage_snapshot(
    request: &HarnessRequest,
    usage: StepUsageMetrics,
    request_usage: Vec<RequestUsageRecord>,
) {
    if usage.is_empty() && request_usage.is_empty() {
        return;
    }
    if let Some(sender) = &request.execution.output.event_sender {
        let _ = sender.send(HarnessStreamEvent::Usage {
            step_id: request.step_id.clone(),
            usage,
            request_usage,
        });
    }
}

fn u64_field(value: &Value, camel_case: &str, snake_case: &str) -> Option<u64> {
    value
        .get(camel_case)
        .or_else(|| value.get(snake_case))
        .and_then(Value::as_u64)
}

struct ParsedRequestCounts {
    watermark: RequestUsageWatermark,
    has_required_counts: bool,
    incomplete_reasons: Vec<String>,
}

fn parse_request_counts(value: &Value) -> ParsedRequestCounts {
    let input_tokens = u64_field(value, "inputTokens", "input_tokens");
    let output_tokens = u64_field(value, "outputTokens", "output_tokens");
    let cached_input_tokens = u64_field(value, "cachedInputTokens", "cached_input_tokens");
    let cache_write_input_tokens = u64_fields(
        value,
        &[
            "cacheWriteInputTokens",
            "cache_write_input_tokens",
            "cacheCreationInputTokens",
            "cache_creation_input_tokens",
        ],
    );
    let mut incomplete_reasons = Vec::new();
    if input_tokens.is_none() {
        incomplete_reasons.push("input_tokens_missing".to_owned());
    }
    if output_tokens.is_none() {
        incomplete_reasons.push("output_tokens_missing".to_owned());
    }
    if cached_input_tokens.is_none() {
        incomplete_reasons.push("cached_input_tokens_missing".to_owned());
    }
    if cache_write_input_tokens.is_none() {
        incomplete_reasons.push("cache_write_tokens_missing".to_owned());
    }
    ParsedRequestCounts {
        has_required_counts: input_tokens.is_some()
            && output_tokens.is_some()
            && cached_input_tokens.is_some(),
        watermark: RequestUsageWatermark {
            input_tokens: input_tokens.unwrap_or_default(),
            output_tokens: output_tokens.unwrap_or_default(),
            cached_input_tokens: cached_input_tokens.unwrap_or_default(),
            cache_write_input_tokens,
        },
        incomplete_reasons,
    }
}

fn watermark_delta(
    current: RequestUsageWatermark,
    previous: RequestUsageWatermark,
) -> Option<RequestUsageWatermark> {
    let cache_write_input_tokens = match (
        current.cache_write_input_tokens,
        previous.cache_write_input_tokens,
    ) {
        (Some(current), Some(previous)) => Some(current.checked_sub(previous)?),
        _ => None,
    };
    Some(RequestUsageWatermark {
        input_tokens: current.input_tokens.checked_sub(previous.input_tokens)?,
        output_tokens: current.output_tokens.checked_sub(previous.output_tokens)?,
        cached_input_tokens: current
            .cached_input_tokens
            .checked_sub(previous.cached_input_tokens)?,
        cache_write_input_tokens,
    })
}

fn request_counts(value: &RequestUsageWatermark) -> (u64, u64, u64, Option<u64>) {
    (
        value.input_tokens,
        value.output_tokens,
        value.cached_input_tokens,
        value.cache_write_input_tokens,
    )
}

fn watermark_is_empty(value: RequestUsageWatermark) -> bool {
    value.input_tokens == 0
        && value.output_tokens == 0
        && value.cached_input_tokens == 0
        && value.cache_write_input_tokens.unwrap_or_default() == 0
}

fn u64_fields(value: &Value, names: &[&str]) -> Option<u64> {
    names
        .iter()
        .find_map(|name| value.get(*name).and_then(Value::as_u64))
}

fn telemetry_string(value: &Value, names: &[&str]) -> Option<String> {
    names
        .iter()
        .find_map(|name| value.get(*name).and_then(Value::as_str))
        .and_then(|value| normalized_value(Some(value)))
}

fn telemetry_service_tier(value: &Value) -> Option<String> {
    for name in ["serviceTier", "service_tier", "serviceTierName"] {
        match value.get(name) {
            Some(Value::String(value)) => return normalized_value(Some(value)),
            Some(Value::Null) => return Some("standard".to_owned()),
            Some(_) | None => {}
        }
    }
    None
}

fn normalized_value(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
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

    fn input_token_notification(input_tokens: u64) -> Value {
        let counts = json!({
            "inputTokens": input_tokens,
            "outputTokens": 0,
            "cachedInputTokens": 0,
            "cacheWriteInputTokens": 0
        });
        json!({
            "threadId": "thread-1",
            "turnId": "turn-1",
            "tokenUsage": {"total": counts, "last": counts}
        })
    }

    #[test]
    fn codex_usage_tracker_treats_null_usage_tiers_as_standard_at_every_level() {
        for path in ["/tokenUsage/last", "/tokenUsage", ""] {
            for name in ["serviceTier", "service_tier", "serviceTierName"] {
                let mut tracker = CodexUsageTracker::default();
                tracker.set_context(Some("gpt-6-astra"), Some("fast"), None, None, None, None);
                let mut notification = input_token_notification(100_000);
                notification["serviceTier"] = json!("fast");
                if path == "/tokenUsage/last" {
                    notification["tokenUsage"]["serviceTier"] = json!("fast");
                }
                let telemetry = notification.pointer_mut(path).unwrap();
                telemetry.as_object_mut().unwrap().remove("serviceTier");
                telemetry[name] = Value::Null;
                tracker.observe_notification("thread/tokenUsage/updated", &notification);

                let records = tracker.request_usage();
                assert_eq!(records.len(), 1);
                assert_eq!(records[0].input_tokens, 100_000);
                assert_eq!(records[0].service_tier.as_deref(), Some("standard"));
                assert!(records[0].incomplete_reasons.is_empty());
            }
        }
    }

    #[test]
    fn codex_usage_tracker_preserves_observed_tier_when_usage_tier_is_absent() {
        let mut tracker = CodexUsageTracker::default();
        tracker.set_context(Some("gpt-6-astra"), Some("fast"), None, None, None, None);
        tracker.observe_notification(
            "thread/tokenUsage/updated",
            &input_token_notification(100_000),
        );

        assert_eq!(
            tracker.request_usage()[0].service_tier.as_deref(),
            Some("fast")
        );
    }

    #[test]
    fn codex_usage_tracker_retains_zero_resets_across_live_followup_and_recovery() {
        for last in [
            Value::Null,
            input_token_notification(0)["tokenUsage"]["last"].clone(),
            input_token_notification(100_000)["tokenUsage"]["last"].clone(),
        ] {
            for cache_writes_present in [true, false] {
                let mut tracker = CodexUsageTracker::default();
                tracker.set_context(
                    Some("gpt-6-astra"),
                    Some("standard"),
                    None,
                    None,
                    None,
                    None,
                );
                let mut request = input_token_notification(100_000);
                let mut reset = input_token_notification(0);
                reset["tokenUsage"]["last"] = last.clone();
                if !cache_writes_present {
                    for notification in [&mut request, &mut reset] {
                        notification["tokenUsage"]["total"]
                            .as_object_mut()
                            .unwrap()
                            .remove("cacheWriteInputTokens");
                        if let Some(last) = notification["tokenUsage"]["last"].as_object_mut() {
                            last.remove("cacheWriteInputTokens");
                        }
                    }
                }
                tracker.observe_notification("thread/tokenUsage/updated", &request);
                let before_reset = tracker.snapshot();
                let mut reset_only_followup =
                    CodexUsageTracker::seeded_from(&tracker.request_usage());
                assert_eq!(
                    reset_only_followup.observe_notification("thread/tokenUsage/updated", &reset),
                    Some(StepUsageMetrics::default())
                );
                assert_eq!(
                    tracker.observe_notification("thread/tokenUsage/updated", &reset),
                    Some(before_reset)
                );
                assert_eq!(
                    tracker.observe_notification("thread/tokenUsage/updated", &reset),
                    None
                );
                let records: Vec<RequestUsageRecord> =
                    serde_json::from_value(serde_json::to_value(tracker.request_usage()).unwrap())
                        .unwrap();
                assert_eq!(records.len(), 2);
                assert!(records[1].usage().is_empty());
                assert_eq!(records[1].cumulative_watermark.unwrap().input_tokens, 0);
                assert!(
                    records[1]
                        .incomplete_reasons
                        .contains(&"cumulative_counter_reset".to_owned())
                );

                let seeded = CodexUsageTracker::seeded_from(&records);
                let continued = CodexUsageTracker::continuing(before_reset, records);
                let seeded_after_reset_only =
                    CodexUsageTracker::seeded_from(&reset_only_followup.request_usage());
                request["turnId"] = json!("turn-2");
                for (mut tracker, expected) in [
                    (tracker, 200_000),
                    (seeded, 100_000),
                    (continued, 200_000),
                    (seeded_after_reset_only, 100_000),
                ] {
                    assert!(
                        tracker
                            .observe_notification("thread/tokenUsage/updated", &request)
                            .is_some()
                    );
                    assert_eq!(tracker.snapshot().tokens_read, expected);
                    assert_eq!(
                        tracker.request_usage().last().unwrap().input_tokens,
                        100_000
                    );
                    assert_eq!(
                        tracker.observe_notification("thread/tokenUsage/updated", &request),
                        None
                    );
                }
            }
        }
    }

    #[test]
    fn codex_usage_tracker_does_not_treat_missing_or_invalid_counts_as_zero_resets() {
        for total in [
            Value::Null,
            json!({}),
            json!({"inputTokens": 0}),
            json!({"inputTokens": "0", "outputTokens": 0, "cachedInputTokens": 0}),
            json!({"inputTokens": -1, "outputTokens": 0, "cachedInputTokens": 0}),
        ] {
            let mut tracker = CodexUsageTracker::default();
            let request = input_token_notification(100_000);
            tracker.observe_notification("thread/tokenUsage/updated", &request);
            let mut invalid = input_token_notification(0);
            invalid["tokenUsage"]["total"] = total;

            assert_eq!(
                tracker.observe_notification("thread/tokenUsage/updated", &invalid),
                None
            );
            assert_eq!(
                tracker.observe_notification("thread/tokenUsage/updated", &request),
                None
            );
            assert_eq!(tracker.snapshot().tokens_read, 100_000);
            assert_eq!(tracker.request_usage().len(), 1);
        }
    }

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
        assert!(tracker.request_usage().iter().all(|record| {
            record
                .incomplete_reasons
                .contains(&"request_boundaries_unknown".to_owned())
        }));
    }

    #[test]
    fn codex_usage_tracker_records_last_request_once_with_model_tier_and_cache_writes() {
        let mut tracker = CodexUsageTracker::default();
        let notification = json!({
            "threadId": "thread-1",
            "turnId": "turn-1",
            "tokenUsage": {
                "total": {
                    "inputTokens": 120,
                    "outputTokens": 30,
                    "cachedInputTokens": 20,
                    "cacheWriteInputTokens": 5
                },
                "last": {
                    "inputTokens": 120,
                    "outputTokens": 30,
                    "cachedInputTokens": 20,
                    "cacheWriteInputTokens": 5,
                    "model": "gpt-6-astra",
                    "serviceTier": "priority"
                }
            }
        });

        assert!(
            tracker
                .observe_notification("thread/tokenUsage/updated", &notification)
                .is_some()
        );
        assert_eq!(
            tracker.observe_notification("thread/tokenUsage/updated", &notification),
            None
        );
        let records = tracker.request_usage();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].thread_id.as_deref(), Some("thread-1"));
        assert_eq!(records[0].turn_id.as_deref(), Some("turn-1"));
        assert_eq!(records[0].model.as_deref(), Some("gpt-6-astra"));
        assert_eq!(records[0].service_tier.as_deref(), Some("priority"));
        assert_eq!(records[0].cache_write_input_tokens, Some(5));
        assert!(records[0].is_complete());
        assert_eq!(tracker.snapshot().tokens_cache_written, 5);
    }

    #[test]
    fn codex_usage_tracker_detects_gaps_and_resets_without_losing_or_duplicating_usage() {
        let mut tracker = CodexUsageTracker::default();
        tracker.set_context(
            Some("gpt-6-astra"),
            Some("standard"),
            None,
            None,
            None,
            None,
        );
        for (total, last, turn) in [
            (100, 100, "turn-1"),
            (150, 20, "turn-2"),
            (10, 10, "turn-3"),
        ] {
            tracker.observe_notification(
                "thread/tokenUsage/updated",
                &json!({
                    "threadId": "thread-1",
                    "turnId": turn,
                    "tokenUsage": {
                        "total": {
                            "inputTokens": total,
                            "outputTokens": 0,
                            "cachedInputTokens": 0,
                            "cacheWriteInputTokens": 0
                        },
                        "last": {
                            "inputTokens": last,
                            "outputTokens": 0,
                            "cachedInputTokens": 0,
                            "cacheWriteInputTokens": 0
                        }
                    }
                }),
            );
        }

        assert_eq!(tracker.snapshot().tokens_read, 160);
        assert_eq!(tracker.request_usage().len(), 4);
        assert!(tracker.request_usage().iter().any(|record| {
            record
                .incomplete_reasons
                .contains(&"cumulative_usage_gap".to_owned())
        }));
        assert!(tracker.request_usage().iter().any(|record| {
            record
                .incomplete_reasons
                .contains(&"cumulative_counter_reset".to_owned())
        }));
    }

    #[test]
    fn codex_usage_tracker_uses_cumulative_delta_when_last_exceeds_it() {
        let mut tracker = CodexUsageTracker::default();
        tracker.set_context(
            Some("gpt-6-astra"),
            Some("standard"),
            None,
            None,
            None,
            None,
        );
        for (total, last, turn) in [(100, 100, "turn-1"), (120, 50, "turn-2")] {
            tracker.observe_notification(
                "thread/tokenUsage/updated",
                &json!({
                    "threadId": "thread-1",
                    "turnId": turn,
                    "tokenUsage": {
                        "total": {
                            "inputTokens": total,
                            "outputTokens": 0,
                            "cachedInputTokens": 0,
                            "cacheWriteInputTokens": 0
                        },
                        "last": {
                            "inputTokens": last,
                            "outputTokens": 0,
                            "cachedInputTokens": 0,
                            "cacheWriteInputTokens": 0
                        }
                    }
                }),
            );
        }

        assert_eq!(tracker.snapshot().tokens_read, 120);
        assert_eq!(tracker.request_usage().len(), 2);
        assert!(
            tracker.request_usage()[1]
                .incomplete_reasons
                .contains(&"last_usage_exceeds_cumulative_delta".to_owned())
        );
    }

    #[test]
    fn codex_usage_tracker_labels_missing_request_and_cumulative_fields() {
        let mut tracker = CodexUsageTracker::default();
        tracker.set_context(
            Some("gpt-6-astra"),
            Some("standard"),
            None,
            None,
            None,
            None,
        );
        tracker.observe_notification(
            "thread/tokenUsage/updated",
            &json!({
                "threadId": "thread-1",
                "turnId": "turn-1",
                "tokenUsage": {
                    "total": {"inputTokens": 120},
                    "last": {"inputTokens": 120}
                }
            }),
        );

        let record = &tracker.request_usage()[0];
        for reason in [
            "output_tokens_missing",
            "cached_input_tokens_missing",
            "cache_write_tokens_missing",
            "cumulative_output_tokens_missing",
            "cumulative_cached_input_tokens_missing",
            "cumulative_cache_write_tokens_missing",
        ] {
            assert!(
                record.incomplete_reasons.contains(&reason.to_owned()),
                "missing {reason:?} in {:?}",
                record.incomplete_reasons
            );
        }
    }

    #[test]
    fn codex_usage_tracker_seeds_cumulative_watermark_for_interactive_followups() {
        let previous = RequestUsageRecord {
            thread_id: Some("thread-1".to_owned()),
            cumulative_watermark: Some(RequestUsageWatermark {
                input_tokens: 100,
                output_tokens: 10,
                cached_input_tokens: 20,
                cache_write_input_tokens: Some(0),
            }),
            ..RequestUsageRecord::default()
        };
        let mut tracker = CodexUsageTracker::seeded_from(&[previous]);
        tracker.set_context(Some("gpt-6-astra"), Some("fast"), None, None, None, None);
        tracker.observe_notification(
            "thread/tokenUsage/updated",
            &json!({
                "threadId": "thread-1",
                "turnId": "turn-2",
                "tokenUsage": {
                    "total": {
                        "inputTokens": 140,
                        "outputTokens": 15,
                        "cachedInputTokens": 25,
                        "cacheWriteInputTokens": 0
                    },
                    "last": {
                        "inputTokens": 40,
                        "outputTokens": 5,
                        "cachedInputTokens": 5,
                        "cacheWriteInputTokens": 0
                    }
                }
            }),
        );

        assert_eq!(tracker.snapshot().tokens_read, 40);
        assert_eq!(tracker.request_usage().len(), 1);
        assert_eq!(
            tracker.request_usage()[0].turn_id.as_deref(),
            Some("turn-2")
        );
    }

    #[test]
    fn codex_usage_tracker_records_model_and_tier_changes_per_request() {
        let mut tracker = CodexUsageTracker::default();
        tracker.observe_notification(
            "thread/settings/updated",
            &json!({
                "threadSettings": {
                    "model": "gpt-6-astra",
                    "serviceTier": null
                }
            }),
        );
        for (total, turn, model, tier) in [
            (40, "turn-1", "gpt-6-astra", "default"),
            (90, "turn-2", "future-model", "future-tier"),
        ] {
            tracker.observe_notification(
                "thread/tokenUsage/updated",
                &json!({
                    "threadId": "thread-1",
                    "turnId": turn,
                    "tokenUsage": {
                        "total": {
                            "inputTokens": total,
                            "outputTokens": 0,
                            "cachedInputTokens": 0,
                            "cacheWriteInputTokens": 0
                        },
                        "last": {
                            "inputTokens": if total == 40 { 40 } else { 50 },
                            "outputTokens": 0,
                            "cachedInputTokens": 0,
                            "cacheWriteInputTokens": 0,
                            "model": model,
                            "serviceTier": tier
                        }
                    }
                }),
            );
        }

        let records = tracker.request_usage();
        assert_eq!(records.len(), 2);
        assert_eq!(records[0].model.as_deref(), Some("gpt-6-astra"));
        assert_eq!(records[0].service_tier.as_deref(), Some("default"));
        assert_eq!(records[1].model.as_deref(), Some("future-model"));
        assert_eq!(records[1].service_tier.as_deref(), Some("future-tier"));
    }

    #[test]
    fn codex_usage_tracker_records_fallback_and_observed_providers() {
        let report = |total: u64| {
            json!({
                "threadId": "thread-1",
                "turnId": format!("turn-{total}"),
                "tokenUsage": {
                    "total": {
                        "inputTokens": total,
                        "outputTokens": 0,
                        "cachedInputTokens": 0,
                        "cacheWriteInputTokens": 0
                    },
                    "last": {
                        "inputTokens": total,
                        "outputTokens": 0,
                        "cachedInputTokens": 0,
                        "cacheWriteInputTokens": 0
                    }
                }
            })
        };
        let mut tracker = CodexUsageTracker::default();
        tracker.set_context(
            Some("gpt-6-astra"),
            Some("standard"),
            None,
            None,
            None,
            Some("openai"),
        );
        tracker.observe_notification("thread/tokenUsage/updated", &report(10));
        assert_eq!(
            tracker.request_usage()[0].provider.as_deref(),
            Some("openai")
        );
        tracker.set_context(None, None, None, None, Some("custom"), Some("fallback"));
        tracker.observe_notification(
            "thread/settings/updated",
            &json!({"threadSettings": {"model": "gpt-6-astra"}}),
        );
        tracker.observe_notification("thread/tokenUsage/updated", &report(20));
        assert_eq!(
            tracker.request_usage()[1].provider.as_deref(),
            Some("custom")
        );
        tracker.set_context(None, None, None, None, None, None);
        tracker.observe_notification("thread/tokenUsage/updated", &report(30));
        assert_eq!(
            tracker.request_usage()[2].provider.as_deref(),
            Some("custom")
        );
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
