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
    cache_write_input_tokens: u64,
}

// Keep missing counters distinct from explicit zeroes. A snapshot can advance
// one counter while replaying an older value for another.
fn reconcile_counter(total: &mut u64, reported: &Value, regressed: &mut bool) -> Option<u64> {
    let value = reported.as_u64()?;
    *regressed |= value < *total;
    let delta = value.saturating_sub(*total);
    *total = (*total).max(value);
    Some(delta)
}

/// ACP prompt replies are aggregates. Steering and idle recovery can overlap, but all
/// their replies and the cumulative session charge belong to one Forgra turn.
pub(super) struct TurnUsage {
    turn_id: String,
    prompts: BTreeMap<u64, PromptUsage>,
    opening_usd: Option<f64>,
    last_observed_usd: Option<f64>,
    // Declining a steer can restore a checkpoint, but cannot disambiguate late tokens.
    overlapping_prompts: bool,
    balance_prompts: Vec<u64>,
}

impl TurnUsage {
    pub(super) fn new(session: &Session) -> Self {
        Self {
            turn_id: uuid::Uuid::new_v4().to_string(),
            prompts: BTreeMap::new(),
            opening_usd: session.last_session_usd,
            last_observed_usd: None,
            overlapping_prompts: false,
            balance_prompts: Vec::new(),
        }
    }

    pub(super) fn start_prompt(
        &mut self,
        id: u64,
        session: &Session,
        requested: Option<&str>,
        overlapping: bool,
    ) {
        // Sequential interview prompts can still receive untagged usage updates.
        self.overlapping_prompts |= overlapping;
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
                cache_write_input_tokens: 0,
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
        let mut regressed = false;
        let mut counter =
            |total: &mut u64, key: &str| reconcile_counter(total, &usage[key], &mut regressed);
        let input = counter(&mut prompt.input_tokens, "inputTokens");
        let output = counter(&mut prompt.output_tokens, "outputTokens");
        let cached = counter(&mut prompt.cached_input_tokens, "cachedReadTokens");
        let writes = counter(&mut prompt.cache_write_input_tokens, "cachedWriteTokens");
        if regressed
            && ![input, output, cached, writes]
                .into_iter()
                .flatten()
                .any(|n| n > 0)
        {
            // A stale snapshot cannot confirm even zero deltas for this segment.
            return;
        }

        let active = prompt.segments.last().expect("initial prompt segment");
        // When the session confirms a model after the prompt starts, bind it to the
        // first attributable usage. Later reports naming another model split the
        // incremental delta into a new segment instead of overwriting earlier tokens.
        let unconfirmed = active.incomplete_reasons.iter().any(|reason| {
            matches!(
                reason.as_str(),
                "requested_model_assumed" | "observed_model_missing"
            )
        });
        let selected = if let Some(model) = usage["model"].as_str() {
            let label = session.option_label("model", model).unwrap_or(model);
            let matches = [active.model.as_deref(), active.model_id.as_deref()]
                .into_iter()
                .flatten()
                .any(|existing| existing == model || existing == label);
            (unconfirmed || !matches).then_some((model, label))
        } else if sole_prompt && unconfirmed {
            session.current_choice("model")
        } else {
            None
        };
        if selected.is_some() && !unconfirmed && !active.usage().is_empty() {
            prompt.segments.push(RequestUsageRecord {
                thread_id: active.thread_id.clone(),
                turn_id: active.turn_id.clone(),
                provider: active.provider.clone(),
                incomplete_reasons: vec![
                    "request_boundaries_unknown".into(),
                    "input_tokens_missing".into(),
                    "output_tokens_missing".into(),
                ],
                ..Default::default()
            });
        }
        let active = prompt.segments.last_mut().expect("initial prompt segment");
        if let Some(delta) = input {
            active.input_tokens = active.input_tokens.saturating_add(delta);
            active
                .incomplete_reasons
                .retain(|s| s != "input_tokens_missing");
        }
        if let Some(delta) = output {
            active.output_tokens = active.output_tokens.saturating_add(delta);
            active
                .incomplete_reasons
                .retain(|s| s != "output_tokens_missing");
        }
        if let Some(delta) = cached {
            active.cached_input_tokens = active.cached_input_tokens.saturating_add(delta);
        }
        if let Some(delta) = writes {
            active.cache_write_input_tokens = Some(
                active
                    .cache_write_input_tokens
                    .unwrap_or_default()
                    .saturating_add(delta),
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
        let sole_prompt = !self.overlapping_prompts && outstanding.len() == 1;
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
        let prompt = match update.get("promptId") {
            Some(id) => id.as_u64().filter(|id| outstanding.contains_key(id)),
            None if sole_prompt => outstanding.keys().next().copied(),
            None => None,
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
            // Identifying the last outstanding prompt proves coverage regardless
            // of completion order. Replaying an earlier total cannot extend it.
            if self.last_observed_usd != Some(total) {
                self.balance_prompts.clear();
                if prompt.is_some() && outstanding.len() == 1 {
                    self.balance_prompts.extend(self.prompts.keys());
                }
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
        // Declining a steer restores a checkpoint only for the very same prompts.
        let balance = self
            .last_observed_usd
            .filter(|_| self.balance_prompts.iter().eq(self.prompts.keys()));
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
