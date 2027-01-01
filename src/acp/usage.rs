use super::live_usage::{LiveSegment, LiveUsageHandle};
use super::provider::Provider;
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

#[derive(Default)]
struct PromptUsage {
    copilot: super::copilot::PromptEvidence,
    input_tokens: u64,
    output_tokens: u64,
    thought_tokens: u64,
    cached_input_tokens: u64,
    cache_write_input_tokens: u64,
}

struct LiveTracker {
    handle: LiveUsageHandle,
    arguments: BTreeMap<String, ToolContribution>,
    results: BTreeMap<String, ToolContribution>,
}

struct ToolContribution {
    prompt: u64,
    segment: usize,
    count: u64,
}

impl ToolContribution {
    // A result can arrive under a different model (or prompt) than its arguments.
    // Replayed snapshots must still replace the original contribution in place.
    fn replace(
        contributions: &mut BTreeMap<String, Self>,
        id: &str,
        count: u64,
        prompt: u64,
        prompts: &mut BTreeMap<u64, Vec<LiveSegment>>,
        counter: impl FnOnce(&mut LiveSegment) -> &mut u64,
    ) {
        if count == 0 && !contributions.contains_key(id) {
            return;
        }
        let prior = contributions.entry(id.to_owned()).or_insert_with(|| Self {
            prompt,
            segment: prompts[&prompt].len() - 1,
            count: 0,
        });
        let segments = prompts.get_mut(&prior.prompt).expect("tracked prompt");
        let total = counter(&mut segments[prior.segment]);
        *total = total.saturating_sub(prior.count).saturating_add(count);
        prior.count = count;
    }
}

fn chars(text: &str) -> u64 {
    text.chars().count() as u64
}

fn raw_chars(value: &Value) -> u64 {
    match value {
        Value::Null => 0,
        Value::String(text) => chars(text),
        Value::Array(items) => items.iter().map(raw_chars).sum(),
        _ if matches!(
            value["type"].as_str(),
            Some(
                "image"
                    | "audio"
                    | "thinking"
                    | "redacted_thinking"
                    | "reasoning"
                    | "thought"
                    | "agent_thought_chunk"
            )
        ) =>
        {
            0
        }
        _ if value["type"] == "text" => value["text"].as_str().map_or(0, chars),
        _ if value["type"] == "diff" => raw_chars(&value["oldText"]) + raw_chars(&value["newText"]),
        _ if value["type"] == "content"
            || value["content"].is_array()
            || value["content"].is_object() =>
        {
            raw_chars(&value["content"])
        }
        // Only serialize flat JSON. Nested values may contain media or reasoning.
        Value::Object(fields) if fields.values().any(|v| v.is_object() || v.is_array()) => {
            fields.values().map(raw_chars).sum()
        }
        _ => chars(&value.to_string()),
    }
}

fn tool_result_chars(state: &Value) -> u64 {
    if !state["rawOutput"].is_null() {
        return raw_chars(&state["rawOutput"]);
    }
    state["content"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|item| {
            if matches!(item["type"].as_str(), Some("text" | "diff")) {
                raw_chars(item)
            } else {
                let content = &item["content"];
                if content["type"].is_null() || content["type"] == "text" {
                    content["text"].as_str().map_or(0, chars)
                } else {
                    0
                }
            }
        })
        .sum()
}

// An untagged chunk during recovery belongs to the turn only once. Prefer the
// newest outstanding prompt for text, without guessing for provider balances.
fn text_prompt(update: &Value, outstanding: &BTreeMap<u64, PromptKind>) -> Option<u64> {
    match update.get("promptId") {
        Some(id) => id.as_u64().filter(|id| outstanding.contains_key(id)),
        None => outstanding.keys().next_back().copied(),
    }
}

fn has_counters(segment: &LiveSegment) -> bool {
    segment.input_tokens.is_some()
        || segment.output_tokens.is_some()
        || segment.thought_tokens > 0
        || segment.cached_input_tokens > 0
        || segment.cache_write_input_tokens.is_some()
}

fn same_model(active_id: Option<&str>, active_label: Option<&str>, id: &str, label: &str) -> bool {
    if let Some(current) = active_id
        && (id != label || id.contains('/'))
    {
        return current == id;
    }
    [active_id, active_label]
        .into_iter()
        .flatten()
        .any(|existing| existing == id || existing == label)
}

fn confirm_model(segments: &mut Vec<LiveSegment>, id: &str, label: &str) {
    let active = segments.last().expect("initial live segment");
    let matches = same_model(
        active.model_id.as_deref(),
        active.model.as_deref(),
        id,
        label,
    );
    // A later report can echo just the display name. Keep a known catalog ID.
    if matches && !active.assumed && id == label {
        return;
    }
    if !matches
        && !active.assumed
        && ((active.model_id.is_some() && (id != label || id.contains('/')))
            || has_counters(active)
            || active.input_chars > 0
            || active.output_chars > 0)
    {
        segments.push(LiveSegment::default());
    }
    let active = segments.last_mut().expect("initial live segment");
    active.model = Some(label.to_owned());
    active.model_id = (id != label || id.contains('/')).then(|| id.to_owned());
    active.assumed = false;
}

fn add_delta(total: &mut Option<u64>, delta: Option<u64>) {
    if let Some(delta) = delta {
        *total = Some(total.unwrap_or_default().saturating_add(delta));
    }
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
    claude_context: Option<(u64, Option<u64>)>,
    claude_thinking: Option<u64>,
    copilot: super::copilot::Accounting,
    compactions: u64,
    live: LiveTracker,
    turn_id: String,
    prompts: BTreeMap<u64, PromptUsage>,
    accounting: SessionAccounting,
}

struct SessionAccounting {
    opening_usd: Option<f64>,
    attribution_valid: bool,
    last_observed_usd: Option<f64>,
    // Declining a steer can restore a checkpoint, but cannot disambiguate late tokens.
    overlapping_prompts: bool,
    balance_prompts: Vec<u64>,
    lower_bound_usd: Option<f64>,
    terminal_report: Option<f64>,
    completed: bool,
}

impl SessionAccounting {
    fn update_lower_bound(&mut self, total: f64) {
        if !self.attribution_valid {
            return;
        }
        let Some(opening) = self.opening_usd else {
            return;
        };
        if total < opening {
            self.attribution_valid = false;
            return;
        }
        let delta = total - opening;
        if delta.is_finite() && delta > 0.0 {
            self.lower_bound_usd = Some(self.lower_bound_usd.map_or(delta, |old| old.max(delta)));
        }
    }

    fn observe_opencode_total(
        &mut self,
        total: f64,
        update: &Value,
        prompts: &BTreeMap<u64, PromptUsage>,
    ) -> bool {
        let latest = prompts.keys().next_back().copied();
        let covered = match update.get("promptId") {
            Some(value) => {
                let Some(id) = value.as_u64().filter(|id| prompts.contains_key(id)) else {
                    return false;
                };
                Some(id) == latest
            }
            None => prompts.len() == 1 && !self.overlapping_prompts,
        };
        if !covered {
            if self.opening_usd.is_some_and(|opening| total >= opening)
                && self.terminal_report.is_none()
            {
                self.update_lower_bound(total);
            }
            return false;
        }
        if self.last_observed_usd.is_some_and(|last| total < last)
            || self.opening_usd.is_some_and(|opening| total < opening)
        {
            self.attribution_valid = false;
        }
        self.update_lower_bound(total);
        self.last_observed_usd = Some(total);
        self.terminal_report = Some(total);
        true
    }

    fn charges(
        &self,
        open_code: bool,
        prompts: &BTreeMap<u64, PromptUsage>,
    ) -> (Option<f64>, Option<Number>, Option<Number>) {
        let terminal_total = if self.completed {
            if open_code {
                self.terminal_report
            } else {
                // Declining a steer restores a checkpoint only for the very same prompts.
                self.last_observed_usd
                    .filter(|_| self.balance_prompts.iter().eq(prompts.keys()))
            }
        } else {
            None
        };
        let exact_usd = if self.completed && self.attribution_valid {
            terminal_total
                .zip(self.opening_usd)
                .filter(|(total, baseline)| *total >= *baseline)
                .and_then(|(total, baseline)| Number::from_f64(total - baseline))
        } else {
            None
        };
        let partial_usd = if self.completed && exact_usd.is_some() {
            None
        } else {
            self.lower_bound_usd
                .filter(|usd| usd.is_finite() && *usd > 0.0)
                .and_then(Number::from_f64)
        };
        (terminal_total, exact_usd, partial_usd)
    }
}

impl TurnUsage {
    fn observe_opencode_total(&mut self, total: f64, update: &Value) -> bool {
        self.accounting
            .observe_opencode_total(total, update, &self.prompts)
    }

    pub(super) fn new(session: &Session, live: Option<LiveUsageHandle>) -> Self {
        // Claude Code reports the total for this CLI process. A resumed
        // session starts a new process and a new balance.
        let opening_usd = if session.provider() == Provider::Claude {
            Some(0.0)
        } else {
            session.last_session_usd
        };
        Self {
            claude_context: None,
            claude_thinking: None,
            copilot: Default::default(),
            compactions: 0,
            live: LiveTracker {
                handle: live.unwrap_or_default(),
                arguments: BTreeMap::new(),
                results: BTreeMap::new(),
            },
            turn_id: uuid::Uuid::new_v4().to_string(),
            prompts: BTreeMap::new(),
            accounting: SessionAccounting {
                opening_usd,
                attribution_valid: opening_usd.is_some(),
                last_observed_usd: None,
                overlapping_prompts: false,
                balance_prompts: Vec::new(),
                lower_bound_usd: None,
                terminal_report: None,
                completed: false,
            },
        }
    }

    pub(super) fn mark_completed(&mut self) {
        self.accounting.completed = true;
    }

    pub(super) fn note_activity(&mut self) {
        self.accounting.terminal_report = None;
    }

    pub(super) fn has_terminal_report(&self) -> bool {
        self.accounting.terminal_report.is_some()
    }

    pub(super) fn is_current_turn_update(
        &self,
        update: &Value,
        outstanding: &BTreeMap<u64, PromptKind>,
        settlement: bool,
    ) -> bool {
        match update.get("promptId") {
            Some(id) => id
                .as_u64()
                .is_some_and(|id| self.prompts.contains_key(&id) || outstanding.contains_key(&id)),
            None => !outstanding.is_empty() || settlement,
        }
    }

    pub(super) fn start_prompt(
        &mut self,
        id: u64,
        session: &Session,
        requested: Option<&str>,
        overlapping: bool,
        text: &str,
    ) {
        // Sequential interview prompts can still receive untagged usage updates.
        self.accounting.overlapping_prompts |= overlapping;
        self.accounting.terminal_report = None;
        let choice = session.current_choice("model");
        let confirmed = choice.map(|(_, label)| label);
        {
            let live = &self.live;
            let mut snapshot = live.handle.lock();
            let segment = LiveSegment {
                model: confirmed
                    .or(requested)
                    .or(snapshot.requested_model.as_deref())
                    .map(str::to_owned),
                model_id: choice
                    .filter(|(id, label)| id != label || id.contains('/'))
                    .map(|(id, _)| id.to_owned()),
                assumed: confirmed.is_none(),
                input_chars: chars(text),
                ..Default::default()
            };
            snapshot.prompts.insert(id, vec![segment]);
            snapshot.reported_usd = None;
            snapshot.reported_usd_final = false;
        }
        self.prompts.insert(id, PromptUsage::default());
    }

    fn discard_declined(&mut self, id: u64) {
        if self.prompts.get(&id).is_some_and(|p| {
            p.input_tokens == 0
                && p.output_tokens == 0
                && p.thought_tokens == 0
                && p.cached_input_tokens == 0
                && p.cache_write_input_tokens == 0
        }) {
            self.prompts.remove(&id);
            {
                let live = &mut self.live;
                live.handle.lock().prompts.remove(&id);
                live.arguments.retain(|_, tool| tool.prompt != id);
                live.results.retain(|_, tool| tool.prompt != id);
            }
        }
    }

    pub(super) fn observe_text(
        &self,
        update: &Value,
        outstanding: &BTreeMap<u64, PromptKind>,
        text: &str,
    ) {
        let live = &self.live;
        if matches!(update["content"]["type"].as_str(), None | Some("text"))
            && let Some(id) = text_prompt(update, outstanding)
            && let Some(segment) = live
                .handle
                .lock()
                .prompts
                .get_mut(&id)
                .and_then(|s| s.last_mut())
        {
            segment.output_chars = segment.output_chars.saturating_add(chars(text));
        }
    }

    pub(super) fn observe_tool(
        &mut self,
        update: &Value,
        outstanding: &BTreeMap<u64, PromptKind>,
        id: &str,
        state: &Value,
    ) {
        let live = &mut self.live;
        let Some(prompt) = text_prompt(update, outstanding) else {
            return;
        };
        let arguments = (!update["rawInput"].is_null()).then(|| raw_chars(&state["rawInput"]));
        let result = (!update["rawOutput"].is_null() || !update["content"].is_null())
            .then(|| tool_result_chars(state));
        if arguments.is_none() && result.is_none() {
            return;
        }
        let mut snapshot = live.handle.lock();
        if let Some(arguments) = arguments {
            ToolContribution::replace(
                &mut live.arguments,
                id,
                arguments,
                prompt,
                &mut snapshot.prompts,
                |s| &mut s.output_chars,
            );
        }
        if let Some(result) = result {
            ToolContribution::replace(
                &mut live.results,
                id,
                result,
                prompt,
                &mut snapshot.prompts,
                |s| &mut s.input_chars,
            );
        }
    }

    pub(super) fn observe_model(
        &self,
        update: &Value,
        outstanding: &BTreeMap<u64, PromptKind>,
        session: &Session,
    ) {
        let live = &self.live;
        if let Some(prompt) = text_prompt(update, outstanding)
            && let Some((id, label)) = session.current_choice("model")
            && let Some(segments) = live.handle.lock().prompts.get_mut(&prompt)
        {
            // Antigravity reports the next prompt's selection while the current
            // prompt can still be awaiting its first aggregate response.
            if session.provider() == Provider::OpenCode
                || segments
                    .last()
                    .is_some_and(|s| s.assumed || has_counters(s))
            {
                confirm_model(segments, id, label);
            }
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
        // OpenCode reports reasoning separately. Either counter can advance
        // while the other is absent or replaying an older snapshot.
        let thoughts = if session.provider() == Provider::OpenCode {
            counter(&mut prompt.thought_tokens, "thoughtTokens")
        } else {
            None
        };
        let cached = counter(&mut prompt.cached_input_tokens, "cachedReadTokens");
        let writes = counter(&mut prompt.cache_write_input_tokens, "cachedWriteTokens");
        if regressed
            && ![input, output, thoughts, cached, writes]
                .into_iter()
                .flatten()
                .any(|n| n > 0)
        {
            // A stale snapshot cannot confirm even zero deltas for this segment.
            return;
        }

        let reported = usage["model"].as_str().map(|model| {
            if session.provider() == Provider::OpenCode {
                let id = session
                    .opencode_model_id_for_report(model)
                    .unwrap_or_else(|| model.to_owned());
                let label = session.option_label("model", &id).unwrap_or(&id).to_owned();
                (id, label)
            } else {
                (
                    model.to_owned(),
                    session
                        .option_label("model", model)
                        .unwrap_or(model)
                        .to_owned(),
                )
            }
        });
        let mut usage = self.live.handle.lock();
        if let Some(segments) = usage.prompts.get_mut(&id) {
            if let Some((model, label)) = &reported {
                confirm_model(segments, model, label);
            } else if sole_prompt
                && segments.last().is_some_and(|segment| segment.assumed)
                && let Some((model, label)) = session.current_choice("model")
            {
                confirm_model(segments, model, label);
            }
            let segment = segments.last_mut().expect("initial live segment");
            add_delta(&mut segment.input_tokens, input);
            add_delta(&mut segment.output_tokens, output);
            segment.thought_tokens = segment
                .thought_tokens
                .saturating_add(thoughts.unwrap_or_default());
            add_delta(&mut segment.cache_write_input_tokens, writes);
            segment.cached_input_tokens = segment
                .cached_input_tokens
                .saturating_add(cached.unwrap_or_default());
        }
    }

    fn records(&self, session: &Session) -> Vec<RequestUsageRecord> {
        let usage = self.live.handle.lock();
        usage
            .prompts
            .iter()
            .flat_map(|(id, segments)| {
                let reported = segments.iter().any(has_counters);
                segments.iter().enumerate().filter_map(move |(i, s)| {
                    (session.provider() == Provider::OpenCode
                        || has_counters(s)
                        || (!reported && i == 0))
                        .then_some((id, s))
                })
            })
            .map(|(id, segment)| {
                let mut reasons = vec!["request_boundaries_unknown".into()];
                if segment.input_tokens.is_none() {
                    reasons.push("input_tokens_missing".into());
                }
                if segment.output_tokens.is_none() {
                    reasons.push("output_tokens_missing".into());
                }
                if segment.assumed {
                    reasons.push(
                        if segment.model.is_some() {
                            "requested_model_assumed"
                        } else {
                            "observed_model_missing"
                        }
                        .into(),
                    );
                }
                let mut record = RequestUsageRecord {
                    thread_id: Some(session.session_id.clone()),
                    turn_id: Some(self.turn_id.clone()),
                    provider: Some(session.provider().harness_kind().harness_id().to_owned()),
                    model: segment.model.clone(),
                    model_id: segment.model_id.clone(),
                    input_tokens: segment.input_tokens.unwrap_or_default(),
                    output_tokens: segment
                        .output_tokens
                        .unwrap_or_default()
                        .saturating_add(segment.thought_tokens),
                    cached_input_tokens: segment.cached_input_tokens,
                    cache_write_input_tokens: segment.cache_write_input_tokens,
                    incomplete_reasons: reasons,
                    ..Default::default()
                };
                if session.provider() == Provider::Copilot {
                    self.prompts[id].copilot.annotate(session, &mut record);
                }
                record
            })
            .collect()
    }

    pub(super) fn observe_message(
        &mut self,
        message: &Value,
        outstanding: &BTreeMap<u64, PromptKind>,
        session: &Session,
    ) {
        let sole_prompt = !self.accounting.overlapping_prompts && outstanding.len() == 1;
        let copilot = session.provider() == Provider::Copilot;
        if message.get("method").is_none() {
            if let Some(id) = message["id"]
                .as_u64()
                .filter(|id| outstanding.contains_key(id))
            {
                if message.get("error").is_some() && matches!(outstanding[&id], PromptKind::Steer) {
                    self.discard_declined(id);
                } else if copilot {
                    let delta = self.copilot.delta(&message["result"]["usage"]);
                    if let Some(prompt) = self.prompts.get_mut(&id) {
                        prompt.copilot.reasoning_tokens = delta["reasoningTokens"].as_u64();
                    }
                    self.observe_tokens(id, &delta, session, sole_prompt);
                } else {
                    self.observe_tokens(id, &message["result"]["usage"], session, sole_prompt);
                }
            }
            return;
        }
        let update = &message["params"]["update"];
        if copilot {
            let params = &message["params"];
            let data = &params["data"];
            if params["sessionId"] != session.session_id
                || !super::current_prompt_update(params, outstanding)
                || !super::current_prompt_update(update, outstanding)
            {
                return;
            }
            self.copilot.observe_checkpoint(message);
            let prompt_id = if !super::current_prompt_update(data, outstanding) {
                None
            } else {
                super::explicit_prompt_id(&[params, update, data]).or_else(|| {
                    (outstanding.len() == 1)
                        .then(|| outstanding.keys().next().copied())
                        .flatten()
                })
            };
            if let Some(id) = prompt_id
                && let Some(prompt) = self.prompts.get_mut(&id)
            {
                self.copilot.observe_prompt(message, &mut prompt.copilot);
            }
        }
        if message["method"] != "session/update"
            || message["params"]["sessionId"] != session.session_id
            || update["sessionUpdate"] != "usage_update"
        {
            return;
        }
        let open_code = session.provider() == Provider::OpenCode;
        let prompt = match update.get("promptId") {
            Some(id) if open_code => id.as_u64().filter(|id| self.prompts.contains_key(id)),
            Some(id) => id.as_u64().filter(|id| outstanding.contains_key(id)),
            None if sole_prompt => outstanding.keys().next().copied(),
            None => None,
        };
        if !copilot && let Some(id) = prompt {
            if session.provider() == Provider::Claude {
                self.claude_context = super::usage_context_values(update).or(self.claude_context);
                self.claude_thinking = update
                    .pointer("/_meta/acpAdapter/thinkingTokens")
                    .and_then(Value::as_u64)
                    .or(self.claude_thinking);
            }
            self.observe_tokens(
                id,
                &update["usage"],
                session,
                sole_prompt && outstanding.contains_key(&id),
            );
        }
        if let Some(total) = session_usd(update) {
            if open_code {
                self.observe_opencode_total(total, update);
            } else {
                if self
                    .accounting
                    .last_observed_usd
                    .is_some_and(|last| total < last)
                    || self
                        .accounting
                        .opening_usd
                        .is_some_and(|baseline| total < baseline)
                {
                    // A reset breaks attribution for this turn. The new balance can seed the next.
                    self.accounting.attribution_valid = false;
                }
                if prompt.is_some() {
                    self.accounting.update_lower_bound(total);
                }
                // Identifying the last outstanding prompt proves coverage regardless
                // of completion order. Replaying an earlier total cannot extend it.
                let fresh_balance = self.accounting.last_observed_usd != Some(total)
                    || (sole_prompt && prompt.is_some());
                if fresh_balance {
                    self.accounting.balance_prompts.clear();
                    if prompt.is_some() && outstanding.len() == 1 {
                        self.accounting.balance_prompts.extend(self.prompts.keys());
                    }
                    self.accounting.last_observed_usd = Some(total);
                }
            }
        }
    }

    pub(super) fn observe_settlement_usage(&mut self, update: &Value, session: &Session) -> bool {
        let sole_prompt = !self.accounting.overlapping_prompts;
        let attributed_prompt = match update.get("promptId") {
            Some(id) => id.as_u64().filter(|id| self.prompts.contains_key(id)),
            None if sole_prompt && self.prompts.len() == 1 => {
                self.prompts.keys().next_back().copied()
            }
            None => None,
        };
        if let Some(id) = attributed_prompt {
            self.observe_tokens(id, &update["usage"], session, sole_prompt);
        }
        let Some(total) = session_usd(update) else {
            return false;
        };
        self.observe_opencode_total(total, update)
    }

    pub(super) fn record_compaction(&mut self) {
        self.compactions = self.compactions.saturating_add(1);
    }

    // A durable pause, like a completed reply, accounts for this submission.
    // Keep the checkpoint and the permission to resume in the same write.
    pub(super) fn settle_copilot(
        &self,
        turn: &Turn<'_>,
        host: &mut impl Host,
        session: &mut Session,
    ) -> Result<()> {
        if let Some(state) = &mut session.copilot {
            state.pending = false;
            self.copilot.commit(session);
            save_session(turn, host, session)?;
        }
        Ok(())
    }

    pub(super) async fn publish(
        &self,
        result: &mut Outcome,
        turn: &Turn<'_>,
        session: &mut Session,
        host: &mut impl Host,
    ) -> Result<()> {
        let mut records = self.records(session);
        let open_code = session.provider() == Provider::OpenCode;
        let (terminal_total, exact_usd, partial_usd) =
            self.accounting.charges(open_code, &self.prompts);
        if let Some(first) = records.first_mut() {
            if session.provider() == Provider::Claude {
                if let Some((used, capacity)) = self.claude_context {
                    first.context_used_tokens = Some(used);
                    first.context_window_tokens = capacity;
                }
                first.reasoning_tokens = self.claude_thinking;
                first.effective_effort = session.current_value("thought_level").map(str::to_owned);
            } else if session.provider() == Provider::Copilot {
                self.copilot.annotate_charges(session, first);
            }
            first.reported_turn_usd = exact_usd.clone();
            first.reported_turn_usd_partial = partial_usd.clone();
        }
        {
            let copilot_live = (session.provider() == Provider::Copilot)
                .then(|| records.first())
                .flatten()
                .map(|record| {
                    (
                        record.copilot_provenance.clone(),
                        record.copilot_nano_aiu,
                        record.copilot_premium_requests.clone(),
                    )
                });
            let live = &self.live;
            let mut snapshot = live.handle.lock();
            if let Some((provenance, nano_aiu, premium)) = copilot_live
                && let Some(segment) = snapshot
                    .prompts
                    .values_mut()
                    .next()
                    .and_then(|segments| segments.first_mut())
            {
                segment.copilot_provenance = provenance;
                segment.copilot_nano_aiu = nano_aiu;
                segment.copilot_premium_requests = premium;
            }
            if self.accounting.completed {
                match (&exact_usd, &partial_usd) {
                    (Some(exact), _) => {
                        snapshot.reported_usd = exact.as_f64();
                        snapshot.reported_usd_final = true;
                    }
                    (None, Some(partial)) => {
                        snapshot.reported_usd = partial.as_f64();
                        snapshot.reported_usd_final = false;
                    }
                    (None, None) => {
                        snapshot.reported_usd = None;
                        snapshot.reported_usd_final = false;
                    }
                }
            } else if let Some(partial) = &partial_usd {
                snapshot.reported_usd = partial.as_f64();
                snapshot.reported_usd_final = false;
            } else {
                snapshot.reported_usd = None;
                snapshot.reported_usd_final = false;
            }
        }
        if self.accounting.completed && session.last_session_usd != terminal_total {
            invalidate_balance(turn, host, session)?;
        }
        if records != result.request_usage
            || self.compactions != result.usage.context_window_compactions
        {
            let mut usage = StepUsageMetrics {
                tool_calls: result.usage.tool_calls,
                context_window_compactions: self.compactions,
                ..StepUsageMetrics::default()
            };
            for record in &records {
                usage.saturating_add_assign(record.usage());
            }
            host.usage(usage, &records).await?;
            result.request_usage = records;
            result.usage = usage;
        }
        if self.accounting.completed && session.last_session_usd != terminal_total {
            session.last_session_usd = terminal_total;
            save_session(turn, host, session)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod accounting_tests {
    use super::*;

    #[test]
    fn copilot_sequential_prompts_keep_their_own_model_context_and_reasoning() {
        use serde_json::json;

        let session: Session = serde_json::from_value(json!({
            "session_id":"s", "cwd":".", "provider":"copilot",
            "config":[{"id":"model","currentValue":"auto"}],
            "copilot":{"read_only":true,"full_access":false,"pending":true}
        }))
        .unwrap();
        let mut usage = TurnUsage::new(&session, None);
        for id in [1, 2] {
            usage.start_prompt(id, &session, None, false, "prompt");
            let outstanding = BTreeMap::from([(id, PromptKind::Primary)]);
            for message in [
                json!({"method":"github.com/copilot/sessionEvent","params":{
                    "sessionId":"s","type":"assistant.usage",
                    "data":{"model":"gpt-5.4-mini","isByok":id == 2}
                }}),
                json!({"method":"session/update","params":{"sessionId":"s","update":{
                    "sessionUpdate":"usage_update","used":id*42,"size":1000,
                    "cost":{"currency":"USD","amount":1},"usage":{"inputTokens":999}
                }}}),
                json!({"method":"session/update","params":{"sessionId":"s","promptId":0,"update":{
                    "sessionUpdate":"usage_update","used":999
                }}}),
                json!({"id":id,"result":{"usage":{"inputTokens":id*10,"outputTokens":id*5,"reasoningTokens":id*3}}}),
            ] {
                usage.observe_message(&message, &outstanding, &session);
            }
        }
        let records = usage.records(&session);
        assert_eq!(records.len(), 2);
        for (i, record) in records.iter().enumerate() {
            assert_eq!(record.context_used_tokens, Some(42 * (i as u64 + 1)));
            assert_eq!(record.input_tokens, 10);
            assert_eq!(record.output_tokens, 5);
            assert_eq!(record.reasoning_tokens, Some(3));
        }
        assert_eq!(records[0].model_id.as_deref(), Some("gpt-5.4-mini"));
        assert_eq!(
            records[1].copilot_provenance.as_deref(),
            Some("acp/session")
        );
    }

    #[test]
    fn opencode_reconciles_thoughts_and_visible_output_independently() {
        use serde_json::json;

        for provider in [Provider::OpenCode, Provider::Antigravity] {
            let session: Session = serde_json::from_value(json!({
                "session_id": "s", "cwd": ".", "provider": provider.harness_kind()
            }))
            .unwrap();
            let mut usage = TurnUsage::new(&session, None);
            usage.start_prompt(1, &session, None, false, "prompt");
            for report in [
                json!({"outputTokens": 10, "thoughtTokens": 5}),
                json!({"outputTokens": 10, "thoughtTokens": 5}),
                json!({"outputTokens": 8, "thoughtTokens": 7}),
                json!({"outputTokens": 12, "thoughtTokens": 3}),
                json!({"outputTokens": 9, "thoughtTokens": 2}),
            ] {
                usage.observe_tokens(1, &report, &session, true);
            }
            let expected = if provider == Provider::OpenCode {
                19
            } else {
                12
            };
            assert_eq!(usage.records(&session)[0].output_tokens, expected);
            if provider == Provider::OpenCode {
                for _ in 0..2 {
                    usage.observe_settlement_usage(
                        &json!({"promptId": 1, "usage": {"thoughtTokens": 11}}),
                        &session,
                    );
                }
                assert_eq!(usage.records(&session)[0].output_tokens, 23);
                usage.start_prompt(2, &session, None, false, "steer");
                usage.observe_tokens(2, &json!({"thoughtTokens": 4}), &session, false);
                usage.discard_declined(2);
                let records = usage.records(&session);
                assert_eq!(records[1].output_tokens, 4);
                assert!(
                    records[1]
                        .incomplete_reasons
                        .iter()
                        .any(|r| r == "output_tokens_missing")
                );
                usage.observe_tokens(
                    2,
                    &json!({"outputTokens": 3, "thoughtTokens": 4}),
                    &session,
                    false,
                );
                let records = usage.records(&session);
                assert_eq!(records[1].output_tokens, 7);
                assert!(
                    !records[1]
                        .incomplete_reasons
                        .iter()
                        .any(|r| r == "output_tokens_missing")
                );
            }
        }
    }

    #[test]
    fn distinct_ids_with_equal_labels_split() {
        let mut segments = vec![LiveSegment::default()];
        confirm_model(&mut segments, "a/m", "Shared");
        segments[0].input_tokens = Some(3);
        confirm_model(&mut segments, "b/m", "Shared");
        assert_eq!(segments.len(), 2);
        assert_eq!(segments[1].model_id.as_deref(), Some("b/m"));
    }

    #[test]
    fn copilot_overlapping_prompts_leave_untagged_events_unattributed() {
        use serde_json::json;
        let session: Session = serde_json::from_value(json!({
            "session_id":"s", "cwd":".", "provider":"copilot",
            "config":[{"id":"model","currentValue":"auto"}],
            "copilot":{"read_only":true,"full_access":false,"pending":true}
        }))
        .unwrap();
        let mut usage = TurnUsage::new(&session, None);
        usage.start_prompt(1, &session, None, false, "primary");
        let sole_primary = BTreeMap::from([(1, PromptKind::Primary)]);
        usage.observe_message(
            &json!({"method":"github.com/copilot/sessionEvent","params":{
                "sessionId":"s","type":"assistant.usage",
                "data":{"model":"claude-sonnet-4-6","isByok":false}
            }}),
            &sole_primary,
            &session,
        );
        usage.start_prompt(2, &session, None, true, "steer");
        let outstanding = BTreeMap::from([(1, PromptKind::Primary), (2, PromptKind::Steer)]);
        for message in [
            json!({"method":"github.com/copilot/sessionEvent","params":{
                "sessionId":"s","type":"assistant.usage",
                "data":{"model":"untagged-model","isByok":false}
            }}),
            json!({"method":"github.com/copilot/sessionEvent","params":{
                "sessionId":"s","type":"assistant.usage",
                "data":{"promptId":99,"model":"foreign-model","isByok":false}
            }}),
            json!({"method":"github.com/copilot/sessionEvent","params":{
                "sessionId":"s","type":"session.usage_checkpoint",
                "data":{"totalNanoAiu":250_000_000,"totalPremiumRequests":2}
            }}),
        ] {
            usage.observe_message(&message, &outstanding, &session);
        }
        let records = usage.records(&session);
        assert_eq!(records[0].model_id.as_deref(), Some("claude-sonnet-4-6"));
        assert_eq!(
            records[0].copilot_provenance.as_deref(),
            Some("acp/assistant.usage")
        );
        assert_eq!(
            records[1].copilot_provenance.as_deref(),
            Some("acp/session")
        );

        let mut annotated = records[0].clone();
        usage.copilot.annotate_charges(&session, &mut annotated);
        assert_eq!(annotated.copilot_nano_aiu, Some(250_000_000));
        assert_eq!(
            annotated
                .copilot_premium_requests
                .as_ref()
                .and_then(Number::as_f64),
            Some(2.0)
        );

        usage.observe_message(
            &json!({"method":"github.com/copilot/sessionEvent","params":{
                "sessionId":"s","type":"assistant.usage",
                "data":{"promptId":2,"model":"gpt-5.4-mini","isByok":false}
            }}),
            &outstanding,
            &session,
        );
        let records = usage.records(&session);
        assert_eq!(records[0].model_id.as_deref(), Some("claude-sonnet-4-6"));
        assert_eq!(records[1].model_id.as_deref(), Some("gpt-5.4-mini"));
        assert_eq!(
            records[1].copilot_provenance.as_deref(),
            Some("acp/assistant.usage")
        );

        // Once primary finishes, untagged events attribute to the sole remaining prompt.
        let sole_steer = BTreeMap::from([(2, PromptKind::Steer)]);
        usage.observe_message(
            &json!({"method":"github.com/copilot/sessionEvent","params":{
                "sessionId":"s","type":"assistant.usage",
                "data":{"model":"gpt-5.4-mini","isByok":false}
            }}),
            &sole_steer,
            &session,
        );
        usage.observe_message(
            &json!({"method":"session/update","params":{"sessionId":"s","update":{
                "sessionUpdate":"usage_update","used":420,"size":1000
            }}}),
            &sole_steer,
            &session,
        );
        let records = usage.records(&session);
        assert_eq!(records[1].model_id.as_deref(), Some("gpt-5.4-mini"));
        assert_eq!(
            records[1].copilot_provenance.as_deref(),
            Some("acp/assistant.usage")
        );
        assert_eq!(records[1].context_used_tokens, Some(420));
        assert_eq!(records[0].context_used_tokens, None);
    }

    #[test]
    fn sequential_unchanged_balance_still_covers_every_prompt() {
        use serde_json::json;
        let session: Session = serde_json::from_value(json!({
            "session_id":"s", "cwd":".", "provider":"claude"
        }))
        .unwrap();
        for balance in [0.0, 0.2] {
            let mut usage = TurnUsage::new(&session, None);
            usage.start_prompt(1, &session, None, false, "first");
            let first = BTreeMap::from([(1, PromptKind::Primary)]);
            usage.observe_message(
                &json!({"method":"session/update","params":{"sessionId":"s","update":{
                    "sessionUpdate":"usage_update",
                    "cost":{"currency":"USD","amount":balance},
                    "usage":{"inputTokens":10,"outputTokens":2}
                }}}),
                &first,
                &session,
            );
            usage.start_prompt(2, &session, None, false, "second");
            let second = BTreeMap::from([(2, PromptKind::Primary)]);
            usage.observe_message(
                &json!({"method":"session/update","params":{"sessionId":"s","update":{
                    "sessionUpdate":"usage_update",
                    "cost":{"currency":"USD","amount":balance},
                    "usage":{"inputTokens":20,"outputTokens":4}
                }}}),
                &second,
                &session,
            );
            usage.mark_completed();
            let (_, exact, partial) = usage.accounting.charges(false, &usage.prompts);
            assert_eq!(exact.as_ref().and_then(Number::as_f64), Some(balance));
            assert!(partial.is_none());
            assert_eq!(usage.accounting.last_observed_usd, Some(balance));
        }
    }

    #[test]
    fn interview_requires_latest_prompt_cost() {
        let session: Session = serde_json::from_value(
            serde_json::json!({"session_id":"s","cwd":".","last_session_usd":1.0}),
        )
        .unwrap();
        let mut usage = TurnUsage::new(&session, None);
        for id in [1, 2] {
            usage.start_prompt(id, &session, None, false, "prompt");
        }
        let old = serde_json::json!({"promptId":1});
        assert!(!usage.observe_opencode_total(1.25, &old));
        assert!(!usage.observe_opencode_total(1.5, &Value::Null));
        assert_eq!(usage.accounting.lower_bound_usd, Some(0.5));
        assert!(!usage.has_terminal_report());
        assert!(usage.observe_opencode_total(1.75, &serde_json::json!({"promptId":2})));
        assert!(!usage.observe_opencode_total(1.25, &old));
        assert!(usage.accounting.attribution_valid);
        assert_eq!(usage.accounting.last_observed_usd, Some(1.75));
    }
}
