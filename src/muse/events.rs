use super::run::{Chat, Outcome, string};
use super::*;
use crate::{
    agent_progress::Update,
    artifacts::{RequestUsageRecord, TranscriptEvent},
    harness_adapters::{HarnessRequest, HarnessStreamEvent as Event},
    log_redaction::redact_transcript_text,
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
                            update: Update::ProviderNotice(Some(
                                line.trim().chars().take(200).collect(),
                            )),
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
                        let event = if done {
                            let output = i["visibleOutput"]
                                .as_str()
                                .or(i["result"].as_str())
                                .unwrap_or(status);
                            TranscriptEvent::tool_output(
                                Some(method.into()),
                                Some(name.clone()),
                                format!("{name} - {}", redact_transcript_text(output)),
                            )
                        } else {
                            TranscriptEvent::tool_call(
                                method,
                                Some(name.clone()),
                                Value::Null,
                                format!("Running {name}"),
                            )
                        }
                        .with_item_id(Some(id.into()))
                        .with_status(Some(status.into()));
                        emit(Event::SemanticTranscript {
                            step_id: step_id.clone(),
                            event,
                        })?;
                        emit(Event::Progress {
                            step_id: step_id.clone(),
                            update: Update::ProviderNotice(
                                (!done).then(|| format!("Running {name}")),
                            ),
                        })?;
                    }
                    Some("compaction") if method == "item/completed" => {
                        out.usage.context_window_compactions += 1;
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
    let cached_input_tokens = count(&u["cachedTokens"], "cached_input_tokens_missing");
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
}
