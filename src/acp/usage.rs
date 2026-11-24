use super::{Host, Outcome, PromptKind, Session, Turn, invalidate_balance, save_session};
use crate::artifacts::{RequestUsageRecord, StepUsageMetrics};
use anyhow::Result;
use serde_json::{Number, Value};
use std::collections::BTreeMap;

pub(super) fn session_usd(update: &Value) -> Option<f64> {
    let cost = &update["cost"];
    if update["sessionUpdate"] != "usage_update"
        || !cost["currency"].as_str()?.eq_ignore_ascii_case("USD")
    {
        return None;
    }
    cost["amount"]
        .as_f64()
        .filter(|total| total.is_finite() && *total >= 0.0)
}

struct PromptUsage {
    segments: Vec<RequestUsageRecord>,
    input_tokens: u64,
    output_tokens: u64,
    cached_input_tokens: u64,
    cache_write_input_tokens: Option<u64>,
}

/// ACP prompt replies are aggregates. Steering and idle recovery can overlap, but all
/// their replies and the cumulative session charge belong to one Forgra turn.
pub(super) struct TurnUsage {
    turn_id: String,
    prompts: BTreeMap<u64, PromptUsage>,
    opening_usd: Option<f64>,
    last_observed_usd: Option<f64>,
    // The most recent balance with verified prompt coverage and the last prompt it can cover.
    balance: Option<(u64, f64)>,
}

impl TurnUsage {
    pub(super) fn new(session: &Session) -> Self {
        Self {
            turn_id: uuid::Uuid::new_v4().to_string(),
            prompts: BTreeMap::new(),
            opening_usd: session.last_session_usd,
            last_observed_usd: None,
            balance: None,
        }
    }

    pub(super) fn start_prompt(&mut self, id: u64, session: &Session, requested: Option<&str>) {
        let choice = session.current_choice("model");
        let confirmed = choice.map(|(_, label)| label);
        let mut reasons = vec![
            "request_boundaries_unknown".into(),
            "input_tokens_missing".into(),
            "output_tokens_missing".into(),
        ];
        if confirmed.is_none() {
            reasons.push(
                if requested.is_some() {
                    "requested_model_assumed"
                } else {
                    "observed_model_missing"
                }
                .into(),
            );
        }
        self.prompts.insert(
            id,
            PromptUsage {
                segments: vec![RequestUsageRecord {
                    thread_id: Some(session.session_id.clone()),
                    turn_id: Some(self.turn_id.clone()),
                    provider: Some("antigravity".into()),
                    model: confirmed.or(requested).map(str::to_owned),
                    model_id: choice
                        .filter(|(id, label)| id != label)
                        .map(|(id, _)| id.to_owned()),
                    incomplete_reasons: reasons,
                    ..Default::default()
                }],
                input_tokens: 0,
                output_tokens: 0,
                cached_input_tokens: 0,
                cache_write_input_tokens: None,
            },
        );
    }

    fn discard_declined(&mut self, id: u64) {
        if self.prompts.get(&id).is_some_and(|prompt| {
            prompt
                .segments
                .iter()
                .all(|record| record.usage().is_empty())
        }) {
            self.prompts.remove(&id);
        }
    }

    fn observe_tokens(&mut self, id: u64, usage: &Value, session: &Session, sole_prompt: bool) {
        if !usage.is_object() {
            return;
        }
        let Some(prompt) = self.prompts.get_mut(&id) else {
            return;
        };
        let active = prompt
            .segments
            .last_mut()
            .expect("prompt always starts with an initial usage segment");
        // When the session confirms a model after the prompt starts, bind it to the
        // first attributable usage. Later reports naming another model split the
        // incremental delta into a new segment instead of overwriting earlier tokens.
        let unconfirmed = active.incomplete_reasons.iter().any(|reason| {
            matches!(
                reason.as_str(),
                "requested_model_assumed" | "observed_model_missing"
            )
        });
        let reported_model = usage["model"]
            .as_str()
            .map(|model| (model, session.option_label("model", model).unwrap_or(model)));
        let matches_active = |model_id: &str, label: &str| {
            [active.model.as_deref(), active.model_id.as_deref()]
                .into_iter()
                .flatten()
                .any(|existing| existing == model_id || existing == label)
        };
        let switching_confirmed_model = !unconfirmed
            && !active.usage().is_empty()
            && reported_model.is_some_and(|(model_id, label)| !matches_active(model_id, label));

        // Prompt counters are cumulative. A replayed or sparse terminal snapshot
        // can fill missing categories without erasing counts already received.
        let new_input = usage["inputTokens"].as_u64();
        let new_output = usage["outputTokens"].as_u64();
        let new_cached = usage["cachedReadTokens"].as_u64();
        let new_writes = usage["cachedWriteTokens"].as_u64();

        let delta_input = new_input
            .map(|value| value.saturating_sub(prompt.input_tokens))
            .unwrap_or(0);
        let delta_output = new_output
            .map(|value| value.saturating_sub(prompt.output_tokens))
            .unwrap_or(0);
        let delta_cached = new_cached
            .map(|value| value.saturating_sub(prompt.cached_input_tokens))
            .unwrap_or(0);
        let delta_writes = new_writes
            .map(|value| value.saturating_sub(prompt.cache_write_input_tokens.unwrap_or(0)))
            .unwrap_or(0);

        if let Some(value) = new_input {
            prompt.input_tokens = prompt.input_tokens.max(value);
        }
        if let Some(value) = new_output {
            prompt.output_tokens = prompt.output_tokens.max(value);
        }
        if let Some(value) = new_cached {
            prompt.cached_input_tokens = prompt.cached_input_tokens.max(value);
        }
        if let Some(value) = new_writes {
            prompt.cache_write_input_tokens =
                Some(prompt.cache_write_input_tokens.unwrap_or(0).max(value));
        }

        if switching_confirmed_model {
            let (model_id, label) = reported_model.expect("checked above");
            let mut reasons = vec!["request_boundaries_unknown".into()];
            if new_input.is_none() {
                reasons.push("input_tokens_missing".into());
            }
            if new_output.is_none() {
                reasons.push("output_tokens_missing".into());
            }
            let thread_id = active.thread_id.clone();
            let turn_id = active.turn_id.clone();
            let provider = active.provider.clone();
            prompt.segments.push(RequestUsageRecord {
                thread_id,
                turn_id,
                provider,
                model: Some(label.to_owned()),
                model_id: (model_id != label).then(|| model_id.to_owned()),
                input_tokens: delta_input,
                output_tokens: delta_output,
                cached_input_tokens: delta_cached,
                cache_write_input_tokens: new_writes.map(|_| delta_writes),
                incomplete_reasons: reasons,
                ..Default::default()
            });
            return;
        }

        let selected = if let Some((model_id, label)) = reported_model {
            let already_confirmed = !unconfirmed && matches_active(model_id, label);
            (!already_confirmed).then_some((model_id, label))
        } else if sole_prompt && unconfirmed {
            session.current_choice("model")
        } else {
            None
        };
        if new_input.is_some() {
            active.input_tokens = active.input_tokens.saturating_add(delta_input);
            active
                .incomplete_reasons
                .retain(|s| s != "input_tokens_missing");
        }
        if new_output.is_some() {
            active.output_tokens = active.output_tokens.saturating_add(delta_output);
            active
                .incomplete_reasons
                .retain(|s| s != "output_tokens_missing");
        }
        if new_cached.is_some() {
            active.cached_input_tokens = active.cached_input_tokens.saturating_add(delta_cached);
        }
        if new_writes.is_some() {
            active.cache_write_input_tokens = Some(
                active
                    .cache_write_input_tokens
                    .unwrap_or_default()
                    .saturating_add(delta_writes),
            );
        }
        if let Some((model_id, label)) = selected {
            active.model = Some(label.to_owned());
            active.model_id = (model_id != label).then(|| model_id.to_owned());
            active
                .incomplete_reasons
                .retain(|s| s != "requested_model_assumed" && s != "observed_model_missing");
        }
    }

    pub(super) fn observe_message(
        &mut self,
        message: &Value,
        outstanding: &BTreeMap<u64, PromptKind>,
        session: &Session,
    ) {
        let sole_prompt = self.prompts.len() == 1 && outstanding.len() == 1;
        if message.get("method").is_none() {
            if let Some(id) = message["id"]
                .as_u64()
                .filter(|id| outstanding.contains_key(id))
            {
                if message.get("error").is_some() && outstanding[&id] == PromptKind::Steer {
                    self.discard_declined(id);
                } else {
                    self.observe_tokens(id, &message["result"]["usage"], session, sole_prompt);
                }
            }
            return;
        }
        let update = &message["params"]["update"];
        if message["method"] != "session/update"
            || message["params"]["sessionId"] != session.session_id
            || update["sessionUpdate"] != "usage_update"
        {
            return;
        }
        let prompt = if let Some(id) = update["promptId"].as_u64() {
            outstanding.contains_key(&id).then_some(id)
        } else {
            (outstanding.len() == 1).then(|| *outstanding.first_key_value().unwrap().0)
        };
        if let Some(id) = prompt {
            self.observe_tokens(id, &update["usage"], session, sole_prompt);
        }
        if let Some(total) = session_usd(update) {
            if self.last_observed_usd.is_some_and(|last| total < last)
                || self.opening_usd.is_some_and(|baseline| total < baseline)
            {
                // A reset breaks attribution for this turn. The new balance can seed the next.
                self.opening_usd = None;
            }
            // A replay retains the coverage of the original report, even if
            // another prompt has started since then. An untagged balance only
            // covers the turn when a single prompt exists and is outstanding.
            if self.last_observed_usd != Some(total) {
                let through = match update["promptId"].as_u64() {
                    Some(id) => self.prompts.contains_key(&id).then_some(id),
                    None if sole_prompt => self.prompts.last_key_value().map(|(&id, _)| id),
                    None => None,
                };
                self.balance = through.map(|id| (id, total));
                self.last_observed_usd = Some(total);
            }
        }
    }

    pub(super) async fn publish(
        &self,
        result: &mut Outcome,
        turn: &Turn<'_>,
        session: &mut Session,
        host: &mut impl Host,
    ) -> Result<()> {
        let mut records: Vec<_> = self
            .prompts
            .values()
            .flat_map(|prompt| prompt.segments.iter().cloned())
            .collect();
        let balance = self.balance.and_then(|(through, total)| {
            let (&last, _) = self.prompts.last_key_value()?;
            (through >= last).then_some(total)
        });
        // A balance from before a steering prompt cannot cover the whole turn.
        // A declined steering prompt restores the preceding checkpoint.
        if let Some(first) = records.first_mut() {
            first.reported_turn_usd = balance
                .zip(self.opening_usd)
                .filter(|(total, baseline)| total > baseline || *total == 0.0)
                .and_then(|(total, baseline)| Number::from_f64(total - baseline));
        }
        if session.last_session_usd != balance {
            invalidate_balance(turn, host, session)?;
        }
        if records != result.request_usage {
            let mut usage = StepUsageMetrics::default();
            for record in &records {
                usage.saturating_add_assign(record.usage());
            }
            host.usage(usage, &records).await?;
            result.request_usage = records;
            result.usage = usage;
        }
        if session.last_session_usd != balance {
            session.last_session_usd = balance;
            save_session(turn, host, session)?;
        }
        Ok(())
    }
}
