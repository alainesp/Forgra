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

/// ACP prompt replies are aggregates. Steering and idle recovery can overlap, but all
/// their replies and the cumulative session charge belong to one Forgra turn.
pub(super) struct TurnUsage {
    turn_id: String,
    prompts: BTreeMap<u64, RequestUsageRecord>,
    opening_usd: Option<f64>,
    // The most recent balance and the last prompt it can cover.
    balance: Option<(u64, f64)>,
}

impl TurnUsage {
    pub(super) fn new(session: &Session) -> Self {
        Self {
            turn_id: uuid::Uuid::new_v4().to_string(),
            prompts: BTreeMap::new(),
            opening_usd: session.last_session_usd,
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
            RequestUsageRecord {
                thread_id: Some(session.session_id.clone()),
                turn_id: Some(self.turn_id.clone()),
                provider: Some("antigravity".into()),
                model: confirmed.or(requested).map(str::to_owned),
                model_id: choice
                    .filter(|(id, label)| id != label)
                    .map(|(id, _)| id.to_owned()),
                incomplete_reasons: reasons,
                ..Default::default()
            },
        );
    }

    fn discard_declined(&mut self, id: u64) {
        if self
            .prompts
            .get(&id)
            .is_some_and(|record| record.usage().is_empty())
        {
            self.prompts.remove(&id);
        }
    }

    fn observe_tokens(&mut self, id: u64, usage: &Value, session: &Session, sole_prompt: bool) {
        if !usage.is_object() {
            return;
        }
        let Some(record) = self.prompts.get_mut(&id) else {
            return;
        };
        // When the session confirms a model after the prompt starts, bind it to the
        // first attributable usage. Later terminal replays retain that attribution.
        let unconfirmed = record.incomplete_reasons.iter().any(|reason| {
            matches!(
                reason.as_str(),
                "requested_model_assumed" | "observed_model_missing"
            )
        });
        let selected = if let Some(model) = usage["model"].as_str() {
            let already_confirmed = !unconfirmed
                && [record.model.as_deref(), record.model_id.as_deref()].contains(&Some(model));
            (!already_confirmed)
                .then(|| (model, session.option_label("model", model).unwrap_or(model)))
        } else if sole_prompt && unconfirmed {
            session.current_choice("model")
        } else {
            None
        };
        // Prompt counters are cumulative. A replayed or sparse terminal snapshot
        // can fill missing categories without erasing counts already received.
        if let Some(input) = usage["inputTokens"].as_u64() {
            record.input_tokens = record.input_tokens.max(input);
            record
                .incomplete_reasons
                .retain(|s| s != "input_tokens_missing");
        }
        if let Some(output) = usage["outputTokens"].as_u64() {
            record.output_tokens = record.output_tokens.max(output);
            record
                .incomplete_reasons
                .retain(|s| s != "output_tokens_missing");
        }
        if let Some(cached) = usage["cachedReadTokens"].as_u64() {
            record.cached_input_tokens = record.cached_input_tokens.max(cached);
        }
        if let Some(writes) = usage["cachedWriteTokens"].as_u64() {
            record.cache_write_input_tokens = Some(
                record
                    .cache_write_input_tokens
                    .unwrap_or_default()
                    .max(writes),
            );
        }
        if let Some((id, label)) = selected {
            record.model = Some(label.to_owned());
            record.model_id = (id != label).then(|| id.to_owned());
            record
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
            if self.balance.is_some_and(|(_, last)| total < last)
                || self.opening_usd.is_some_and(|baseline| total < baseline)
            {
                // A reset breaks attribution for this turn. The new balance can seed the next.
                self.opening_usd = None;
            }
            // A replay retains the coverage of the original report, even if
            // another prompt has started since then.
            if self.balance.is_none_or(|(_, last)| last != total) {
                let through = match update["promptId"].as_u64() {
                    Some(id) => self.prompts.contains_key(&id).then_some(id),
                    None => self.prompts.last_key_value().map(|(&id, _)| id),
                };
                self.balance = through.map(|id| (id, total));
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
        let mut records: Vec<_> = self.prompts.values().cloned().collect();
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
