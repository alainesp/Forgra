mod anthropic;
mod catalog;
mod google;
mod muse;
mod openai;
mod opencode;
pub(in crate::tui) use openai::PricingPeriod;

use crate::artifacts::{
    HarnessInvocationAudit, RequestUsageRecord, StepTaskMetadata, StepUsageMetrics,
};
use crate::workflows::types::HarnessKind;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Provider {
    Muse,
    OpenAi,
    Anthropic,
    Google,
    Antigravity,
    OpenCode,
    Copilot,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CacheWriteRetention {
    ThirtyMinutesTwelveHours,
    FiveMinutesOneHour,
}

#[derive(Debug, Clone, Copy)]
struct TokenRates {
    input_per_million: f64,
    cached_input_per_million: Option<f64>,
    cache_write_input_per_million: Option<f64>,
    output_per_million: f64,
    long_write_per_million: Option<f64>,
    cache_write_retention: CacheWriteRetention,
}

impl TokenRates {
    const fn new(
        input_per_million: f64,
        cached_input_per_million: f64,
        output_per_million: f64,
    ) -> Self {
        Self {
            input_per_million,
            cached_input_per_million: Some(cached_input_per_million),
            cache_write_input_per_million: None,
            long_write_per_million: None,
            output_per_million,
            cache_write_retention: CacheWriteRetention::ThirtyMinutesTwelveHours,
        }
    }

    const fn without_cached_input(input_per_million: f64, output_per_million: f64) -> Self {
        Self {
            input_per_million,
            cached_input_per_million: None,
            cache_write_input_per_million: None,
            long_write_per_million: None,
            output_per_million,
            cache_write_retention: CacheWriteRetention::ThirtyMinutesTwelveHours,
        }
    }

    const fn with_cache_writes(
        input_per_million: f64,
        cached_input_per_million: f64,
        cache_write_input_per_million: f64,
        long_write_per_million: f64,
        output_per_million: f64,
    ) -> Self {
        Self {
            input_per_million,
            cached_input_per_million: Some(cached_input_per_million),
            cache_write_input_per_million: Some(cache_write_input_per_million),
            output_per_million,
            long_write_per_million: Some(long_write_per_million),
            cache_write_retention: CacheWriteRetention::ThirtyMinutesTwelveHours,
        }
    }

    const fn with_cache_write(mut self, cache_write_input_per_million: f64) -> Self {
        self.cache_write_input_per_million = Some(cache_write_input_per_million);
        self
    }

    const fn with_cache_write_retention(mut self, retention: CacheWriteRetention) -> Self {
        self.cache_write_retention = retention;
        self
    }

    fn scaled(self, scale: f64) -> Self {
        Self {
            input_per_million: self.input_per_million * scale,
            cached_input_per_million: self.cached_input_per_million.map(|rate| rate * scale),
            cache_write_input_per_million: self
                .cache_write_input_per_million
                .map(|rate| rate * scale),
            output_per_million: self.output_per_million * scale,
            long_write_per_million: self.long_write_per_million.map(|rate| rate * scale),
            cache_write_retention: self.cache_write_retention,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(in crate::tui) struct CopilotCharges {
    nano_aiu: Option<u64>,
    premium: Option<f64>,
    usd: Option<f64>,
    estimate: Option<f64>,
}

impl CopilotCharges {
    pub(in crate::tui) fn add(&mut self, other: Self) {
        if let Some(n) = other.nano_aiu {
            self.nano_aiu = Some(self.nano_aiu.unwrap_or_default().saturating_add(n));
        }
        for (a, b) in [
            (&mut self.premium, other.premium),
            (&mut self.usd, other.usd),
            (&mut self.estimate, other.estimate),
        ] {
            if let Some(n) = b {
                *a.get_or_insert(0.) += n;
            }
        }
    }
    pub(in crate::tui) fn counters_text(self) -> Option<String> {
        let mut parts = Vec::new();
        if let Some(v) = self.nano_aiu {
            parts.push(format!("{} AI credits", v as f64 / 1e9));
        }
        if let Some(v) = self.premium {
            parts.push(format!("{v} premium requests"));
        }
        (!parts.is_empty()).then(|| parts.join(" · "))
    }
    pub(in crate::tui) fn text(self) -> Option<String> {
        let mut parts = Vec::new();
        if let Some(v) = self.usd {
            parts.push(format!("charged ${v:.4}"));
        }
        if let Some(v) = self.nano_aiu {
            parts.push(format!("{} AI credits", v as f64 / 1e9));
        }
        if let Some(v) = self.premium {
            parts.push(format!("{v} premium requests"));
        }
        if let Some(v) = self.estimate {
            parts.push(format!("API estimate ${v:.4}"));
        }
        (!parts.is_empty()).then(|| parts.join(" · "))
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub(in crate::tui) struct UsageCostResult {
    pub(in crate::tui) copilot: CopilotCharges,
    pub(in crate::tui) amount_usd: f64,
    pub(in crate::tui) incomplete_reasons: Vec<String>,
    pub(in crate::tui) unpriced_usage: StepUsageMetrics,
    priced_requests: usize,
    missing_token_counts: bool,
    pub(in crate::tui) reported_usd_partial: bool,
    pub(in crate::tui) text_estimated: bool,
    /// Some component was priced from the bundled model-vendor catalog instead
    /// of an authoritative provider-reported charge.
    pub(in crate::tui) catalog_estimated: bool,
    /// A priced non-Copilot component contributed USD to this total.
    pub(in crate::tui) non_copilot_usd: bool,
    // A confirmed Go zero is spend evidence even when display pricing fails.
    spend_usd: Option<f64>,
}

impl UsageCostResult {
    fn add_incomplete_reason(&mut self, reason: impl Into<String>) {
        let reason = reason.into();
        if !self.incomplete_reasons.contains(&reason) {
            self.incomplete_reasons.push(reason);
            self.incomplete_reasons.sort();
        }
    }

    fn merge(&mut self, other: Self) {
        self.copilot.add(other.copilot);
        self.amount_usd += other.amount_usd;
        self.reported_usd_partial |= other.reported_usd_partial;
        self.text_estimated |= other.text_estimated;
        self.catalog_estimated |= other.catalog_estimated;
        self.non_copilot_usd |= other.non_copilot_usd;
        if let Some(spend) = other.spend_usd {
            *self.spend_usd.get_or_insert(0.0) += spend;
        }
        self.missing_token_counts |= other.missing_token_counts;
        self.priced_requests = self.priced_requests.saturating_add(other.priced_requests);
        self.unpriced_usage
            .saturating_add_assign(other.unpriced_usage);
        for reason in other.incomplete_reasons {
            self.add_incomplete_reason(reason);
        }
    }

    pub(in crate::tui) fn merge_invocation(&mut self, other: Option<Self>) {
        self.missing_token_counts |= other.as_ref().and_then(Self::amount).is_none();
        if let Some(cost) = other {
            self.merge(cost);
        }
    }

    fn merge_result(&mut self, other: &Self) {
        self.merge(other.clone());
    }

    pub(in crate::tui) fn amount(&self) -> Option<f64> {
        (self.priced_requests > 0).then_some(self.amount_usd)
    }

    /// Amount that represents recorded provider spend rather than a bundled
    /// OpenCode API-equivalent estimate. Antigravity and Codex consistently
    /// keep their existing quota semantics.
    pub(in crate::tui) fn spend_amount(&self) -> Option<f64> {
        self.spend_usd
    }

    pub(in crate::tui) fn is_incomplete(&self) -> bool {
        !self.incomplete_reasons.is_empty()
    }

    pub(in crate::tui) fn is_partial(&self) -> bool {
        self.missing_token_counts || self.reported_usd_partial || !self.unpriced_usage.is_empty()
    }

    pub(in crate::tui) fn text(&self) -> Option<String> {
        let Some(amount) = self.amount() else {
            return self.copilot.text();
        };
        Some(format_cost_with_copilot(
            amount,
            self.text_estimated,
            self.is_incomplete() || self.catalog_estimated,
            self.is_partial(),
            self.copilot,
            self.non_copilot_usd,
        ))
    }
}

pub(in crate::tui) fn format_cost_with_copilot(
    amount: f64,
    text_estimated: bool,
    incomplete: bool,
    partial: bool,
    copilot: CopilotCharges,
    non_copilot_usd: bool,
) -> String {
    if !non_copilot_usd
        && amount > 0.0
        && copilot.usd == Some(amount)
        && !partial
        && !text_estimated
        && !incomplete
    {
        let mut charges = copilot;
        if charges
            .estimate
            .is_some_and(|estimate| (estimate - amount).abs() < 1e-9)
        {
            charges.estimate = None;
        }
        if let Some(text) = charges.text() {
            return text;
        }
    }
    let mut text = format_cost(amount, text_estimated, incomplete, partial);
    if let Some(counters) = copilot.counters_text() {
        if non_copilot_usd {
            text.push_str(" · Copilot ");
        } else {
            text.push_str(" · ");
        }
        text.push_str(&counters);
    }
    text
}

pub(in crate::tui) fn format_cost(
    usd: f64,
    text_estimated: bool,
    incomplete: bool,
    partial: bool,
) -> String {
    let mut text = format_usd_estimate(usd);
    if text_estimated {
        text.insert(0, '≈');
    } else if incomplete {
        text.insert(0, '~');
    }
    if partial {
        text.push('+');
    }
    text
}

pub(in crate::tui) fn format_tokens(tokens: u64) -> String {
    if tokens >= 1_000_000 {
        format!("{:.1}M", tokens as f64 / 1_000_000.0)
    } else if tokens >= 1_000 {
        format!("{:.1}k", tokens as f64 / 1_000.0)
    } else {
        tokens.to_string()
    }
}

pub(in crate::tui) fn transcript_usage_text(
    tokens: StepUsageMetrics,
    cost: &UsageCostResult,
    available: usize,
) -> Option<String> {
    let cost = cost.text();
    let mut parts: Vec<_> = cost.iter().cloned().collect();
    if tokens.tokens_read > 0 {
        parts.push(format!("{} in", format_tokens(tokens.tokens_read)));
    }
    if tokens.tokens_written > 0 {
        parts.push(format!("{} out", format_tokens(tokens.tokens_written)));
    }
    let counts = parts.join(" · ");
    if tokens.tokens_cached > 0 {
        parts.push(format!("{} cached", format_tokens(tokens.tokens_cached)));
    }
    let full = parts.join(" · ");
    let mut compact: Vec<_> = cost.iter().cloned().collect();
    let total = tokens.tokens_read.saturating_add(tokens.tokens_written);
    if total > 0 {
        compact.push(format!("{} tokens", format_tokens(total)));
    }
    [full, counts, compact.join(" · "), cost.unwrap_or_default()]
        .into_iter()
        .find(|text| !text.is_empty() && super::display_width(text) <= available)
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(in crate::tui) struct TokenCount {
    pub(in crate::tui) value: Option<u64>,
    pub(in crate::tui) incomplete: bool,
    pub(in crate::tui) estimated: bool,
}

impl TokenCount {
    pub(in crate::tui) fn recorded(value: u64) -> Self {
        Self {
            value: Some(value),
            incomplete: false,
            estimated: false,
        }
    }

    pub(in crate::tui) fn estimated(value: u64) -> Self {
        Self {
            value: Some(value),
            incomplete: false,
            estimated: true,
        }
    }

    pub(in crate::tui) fn available(&self) -> bool {
        self.value.is_some()
    }

    fn combine(self, other: Self) -> Self {
        let value = match (self.value, other.value) {
            (None, None) => None,
            (left, right) => Some(
                left.unwrap_or_default()
                    .saturating_add(right.unwrap_or_default()),
            ),
        };
        let incomplete = value.is_some()
            && (self.incomplete
                || other.incomplete
                || (self.value.is_some() != other.value.is_some()));
        let estimated = value.is_some() && (self.estimated || other.estimated);
        Self {
            value,
            incomplete,
            estimated,
        }
    }

    pub(in crate::tui) fn exact_text(&self) -> String {
        if !self.available() {
            return "—".into();
        }
        let mut text = self.value.unwrap_or_default().to_string();
        if self.estimated {
            text.insert(0, '≈');
        }
        if self.incomplete {
            text.push('+');
        }
        text
    }

    pub(in crate::tui) fn compact_text(&self) -> String {
        if !self.available() {
            return "—".into();
        }
        let mut text = format_tokens(self.value.unwrap_or_default());
        if self.estimated {
            text.insert(0, '≈');
        }
        if self.incomplete {
            text.push('+');
        }
        text
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(in crate::tui) struct UsageTokens {
    pub(in crate::tui) input: TokenCount,
    pub(in crate::tui) output: TokenCount,
    pub(in crate::tui) cached: TokenCount,
}

impl UsageTokens {
    pub(in crate::tui) fn merge(&mut self, other: &Self) {
        self.input = self.input.combine(other.input);
        self.output = self.output.combine(other.output);
        self.cached = self.cached.combine(other.cached);
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub(in crate::tui) struct AttemptUsage {
    pub(in crate::tui) tokens: UsageTokens,
    pub(in crate::tui) cost: UsageCostResult,
    pub(in crate::tui) unavailable: bool,
}

impl AttemptUsage {
    pub(in crate::tui) fn from_cost(cost: Option<UsageCostResult>, tokens: UsageTokens) -> Self {
        let mut usage = Self {
            tokens,
            ..Self::default()
        };
        usage.cost.merge_invocation(cost);
        usage
    }

    fn is_empty(&self) -> bool {
        self.tokens.input.value.is_none()
            && self.tokens.output.value.is_none()
            && self.tokens.cached.value.is_none()
            && self.cost == UsageCostResult::default()
            && !self.unavailable
    }

    pub(in crate::tui) fn merge(&mut self, other: &Self) {
        if other.is_empty() {
            return;
        }
        if self.is_empty() {
            *self = other.clone();
            return;
        }
        self.tokens.merge(&other.tokens);
        self.cost.merge_result(&other.cost);
        self.unavailable |= other.unavailable;
    }

    pub(in crate::tui) fn cost_text(&self) -> String {
        if !self.available() {
            return "—".into();
        }
        self.cost.text().unwrap_or_else(|| "—".into())
    }

    pub(in crate::tui) fn tokens_in_compact(&self) -> String {
        if self.available() {
            self.tokens.input.compact_text()
        } else {
            "—".into()
        }
    }

    pub(in crate::tui) fn tokens_out_compact(&self) -> String {
        if self.available() {
            self.tokens.output.compact_text()
        } else {
            "—".into()
        }
    }

    pub(in crate::tui) fn cached_compact(&self) -> String {
        if self.available() {
            self.tokens.cached.compact_text()
        } else {
            "—".into()
        }
    }

    pub(in crate::tui) fn tokens_in_exact(&self) -> String {
        if self.available() {
            self.tokens.input.exact_text()
        } else {
            "—".into()
        }
    }

    pub(in crate::tui) fn tokens_out_exact(&self) -> String {
        if self.available() {
            self.tokens.output.exact_text()
        } else {
            "—".into()
        }
    }

    pub(in crate::tui) fn cached_exact(&self) -> String {
        if self.available() {
            self.tokens.cached.exact_text()
        } else {
            "—".into()
        }
    }

    pub(in crate::tui) fn available(&self) -> bool {
        !self.unavailable
    }
}

fn request_token_missing(record: &RequestUsageRecord, reason: &str) -> bool {
    record
        .incomplete_reasons
        .iter()
        .any(|value| value == reason)
}

#[cfg(test)]
fn usage_tokens(usage: StepUsageMetrics, records: &[RequestUsageRecord]) -> UsageTokens {
    usage_tokens_for_provider(usage, records, Provider::Unknown)
}

pub(in crate::tui) fn usage_tokens_for_provider(
    usage: StepUsageMetrics,
    records: &[RequestUsageRecord],
    fallback_provider: Provider,
) -> UsageTokens {
    let usage = if token_usage_present(usage) {
        normalize_aggregate_usage(usage, records, fallback_provider)
    } else {
        usage
    };
    if records.is_empty() {
        if !token_usage_present(usage) {
            return UsageTokens::default();
        }
        return UsageTokens {
            input: TokenCount::recorded(usage.tokens_read),
            output: TokenCount::recorded(usage.tokens_written),
            cached: TokenCount::recorded(usage.tokens_cached),
        };
    }
    let (mut input, mut output, mut cached) = (0_u64, 0_u64, 0_u64);
    let (mut any_input, mut any_output, mut any_cached) = (false, false, false);
    let (mut missing_input, mut missing_output, mut missing_cached) = (false, false, false);
    for record in records {
        let input_missing = request_token_missing(record, "input_tokens_missing");
        if input_missing {
            missing_input = true;
        } else {
            any_input = true;
            input = input
                .saturating_add(record_usage_with_fallback(record, fallback_provider).tokens_read);
        }
        let output_missing = request_token_missing(record, "output_tokens_missing");
        missing_output |= output_missing;
        // OpenCode can report reasoning before the visible output count.
        if !output_missing
            || (effective_request_provider(record, fallback_provider) == Provider::OpenCode
                && record.output_tokens > 0)
        {
            any_output = true;
            output = output.saturating_add(record.output_tokens);
        }
        let cached_missing = request_token_missing(record, "cached_input_tokens_missing")
            || (input_missing && record.cached_input_tokens == 0);
        if cached_missing {
            missing_cached = true;
        } else {
            any_cached = true;
            cached = cached.saturating_add(record.cached_input_tokens);
        }
    }
    let has_usage = token_usage_present(usage);
    if has_usage {
        if usage.tokens_read > 0 && input < usage.tokens_read {
            input = usage.tokens_read;
            any_input = true;
        }
        if usage.tokens_written > 0 && output < usage.tokens_written {
            output = usage.tokens_written;
            any_output = true;
        }
        if usage.tokens_cached > 0 && cached < usage.tokens_cached {
            cached = usage.tokens_cached;
            any_cached = true;
        }
    }
    let metric = |present: bool, value: u64, missing: bool| {
        if present {
            TokenCount {
                value: Some(value),
                incomplete: missing,
                estimated: false,
            }
        } else {
            TokenCount::default()
        }
    };
    UsageTokens {
        input: metric(any_input, input, missing_input),
        output: metric(any_output, output, missing_output),
        cached: metric(any_cached, cached, missing_cached),
    }
}

pub(super) fn invocation_tokens(invocation: &HarnessInvocationAudit) -> UsageTokens {
    let provider = lookup_provider(
        invocation
            .actual
            .as_ref()
            .and_then(|actual| actual.provider.as_deref()),
        Some(invocation.harness),
        None,
    );
    usage_tokens_for_provider(invocation.usage, &invocation.request_usage, provider)
}

pub(super) fn explanation_tokens(record: &crate::artifacts::ExplanationUsage) -> UsageTokens {
    let provider = lookup_provider(record.provider.as_deref(), Some(record.harness), None);
    usage_tokens_for_provider(record.usage, &record.request_usage, provider)
}

pub(super) fn step_attempt_tokens(step: &StepTaskMetadata) -> UsageTokens {
    let provider = step_provider(step);
    let request_usage = step_request_usage(step);
    let mut tokens = if !request_usage.is_empty() {
        usage_tokens_for_provider(step.usage, request_usage, provider)
    } else if token_usage_present(step.usage) {
        usage_tokens_for_provider(step.usage, &[], provider)
    } else if let Some(invocation) = &step.latest_harness_invocation {
        let invocation_provider = lookup_provider(
            invocation.actual_provider.as_deref(),
            Some(invocation.harness),
            None,
        );
        usage_tokens_for_provider(
            invocation.usage,
            &invocation.request_usage,
            invocation_provider,
        )
    } else {
        UsageTokens::default()
    };
    for record in &step.explanation_usage {
        tokens.merge(&explanation_tokens(record));
    }
    tokens
}

pub(in crate::tui) fn step_provider(step: &StepTaskMetadata) -> Provider {
    let invocation = step.latest_harness_invocation.as_ref();
    lookup_provider(
        invocation.and_then(|invocation| invocation.actual_provider.as_deref()),
        invocation.map(|invocation| invocation.harness),
        step.harness,
    )
}

fn live_token(reported: Option<u64>, chars: u64, covered: &mut bool) -> TokenCount {
    if let Some(tokens) = reported {
        *covered = true;
        TokenCount::recorded(tokens)
    } else if *covered {
        TokenCount::recorded(0)
    } else {
        TokenCount::estimated(chars.div_ceil(4))
    }
}

pub(in crate::tui) fn estimate_live_acp_tokens(
    snapshot: &crate::acp::live_usage::LiveUsage,
) -> UsageTokens {
    let mut total: Option<UsageTokens> = None;
    for segments in snapshot.prompts.values() {
        let mut input_covered = false;
        let mut output_covered = false;
        for segment in segments.iter().rev() {
            let mut input = live_token(
                segment.input_tokens,
                segment.input_chars,
                &mut input_covered,
            );
            if matches!(
                snapshot.provider,
                crate::acp::provider::Provider::OpenCode
                    | crate::acp::provider::Provider::Antigravity
            ) {
                let cached = segment
                    .cached_input_tokens
                    .saturating_add(segment.cache_write_input_tokens.unwrap_or_default());
                input = input.combine(TokenCount::recorded(cached));
            }
            let output = live_token(
                segment.output_tokens,
                segment.output_chars,
                &mut output_covered,
            )
            .combine(TokenCount::recorded(segment.thought_tokens));
            let cached = if segment.cached_input_tokens > 0
                || segment.input_tokens.is_some()
                || segment.output_tokens.is_some()
            {
                TokenCount::recorded(segment.cached_input_tokens)
            } else {
                TokenCount::default()
            };
            let component = UsageTokens {
                input,
                output,
                cached,
            };
            match &mut total {
                Some(total) => total.merge(&component),
                None => total = Some(component),
            }
        }
    }
    total.unwrap_or_default()
}

pub(in crate::tui) fn estimate_live_acp_usage(
    snapshot: &crate::acp::live_usage::LiveUsage,
    period: PricingPeriod,
) -> AttemptUsage {
    AttemptUsage::from_cost(
        Some(estimate_live_acp_cost(snapshot, period)),
        estimate_live_acp_tokens(snapshot),
    )
}

fn live_tokens(reported: Option<u64>, chars: u64, covered: &mut bool) -> u64 {
    if let Some(tokens) = reported {
        *covered = true;
        tokens
    } else if *covered {
        0
    } else {
        chars.div_ceil(4)
    }
}

/// Price a single running ACP invocation. ACP providers use the shared
/// per-segment model, but OpenCode prices only exact confirmed provider-qualified
/// catalog IDs and prefers authoritative provider USD for the turn.
pub(in crate::tui) fn estimate_live_acp_cost(
    snapshot: &crate::acp::live_usage::LiveUsage,
    period: PricingPeriod,
) -> UsageCostResult {
    let open_code = snapshot.provider == crate::acp::provider::Provider::OpenCode;
    let provider =
        provider_from_harness(snapshot.provider.harness_kind()).unwrap_or(Provider::Unknown);
    let reported = snapshot.reported_usd.filter(|usd| {
        usd.is_finite() && (*usd > 0.0 || (*usd == 0.0 && snapshot.reported_usd_final))
    });
    if open_code && let Some(usd) = reported.filter(|usd| *usd > 0.0) {
        let mut result = reported_cost(usd, snapshot.reported_usd_final);
        result.non_copilot_usd = true;
        return result;
    }
    let mut total = UsageCostResult::default();
    let mut go_usage = false;
    let mut complete = true;
    for segments in snapshot.prompts.values() {
        // Each reported delta accounts for all text since the preceding
        // report of that counter, even across a change of model.
        let mut input_covered = false;
        let mut output_covered = false;
        for segment in segments.iter().rev() {
            let mut record = RequestUsageRecord {
                provider: Some(snapshot.provider.harness_kind().harness_id().to_owned()),
                model: segment.model.clone(),
                model_id: segment.model_id.clone(),
                input_tokens: live_tokens(
                    segment.input_tokens,
                    segment.input_chars,
                    &mut input_covered,
                ),
                output_tokens: live_tokens(
                    segment.output_tokens,
                    segment.output_chars,
                    &mut output_covered,
                )
                .saturating_add(segment.thought_tokens),
                cached_input_tokens: segment.cached_input_tokens,
                cache_write_input_tokens: segment.cache_write_input_tokens,
                copilot_provenance: segment.copilot_provenance.clone(),
                copilot_nano_aiu: segment.copilot_nano_aiu,
                copilot_premium_requests: segment.copilot_premium_requests.clone(),
                incomplete_reasons: vec!["request_boundaries_unknown".into()],
                ..Default::default()
            };
            if segment.input_tokens.is_none()
                && segment.output_tokens.is_none()
                && record.usage().is_empty()
            {
                continue;
            }
            if segment.assumed && (open_code || segment.model.is_some()) {
                record
                    .incomplete_reasons
                    .push("requested_model_assumed".into());
            }
            go_usage |= open_code && has_go_usage(&record);
            let mut cost = estimate_request_cost(&record, provider, None, None, period);
            cost.copilot.add(CopilotCharges {
                nano_aiu: segment.copilot_nano_aiu,
                premium: segment
                    .copilot_premium_requests
                    .as_ref()
                    .and_then(serde_json::Number::as_f64),
                ..Default::default()
            });
            complete &=
                input_covered && output_covered && cost.amount().is_some() && !cost.is_partial();
            cost.text_estimated = cost.amount().is_some()
                && ((!input_covered && record.input_tokens > 0)
                    || (!output_covered && segment.output_chars > 0));
            total.merge(cost);
        }
    }
    let copilot = provider == Provider::Copilot;
    if open_code
        || provider == Provider::Anthropic
        || copilot
        || !complete
        || total.amount().is_none()
    {
        let estimate = total.amount();
        let charge = reported.map(|usd| {
            let mut charge = reported_cost(usd, snapshot.reported_usd_final);
            if !copilot {
                charge.non_copilot_usd = true;
            }
            charge
        });
        let charges = total.copilot;
        let mut result = reconcile_turn_cost(total, charge, copilot || go_usage);
        if result.copilot != charges {
            result.copilot.add(charges);
        }
        if copilot {
            result.copilot.estimate = estimate;
            result.copilot.usd = result
                .spend_usd
                .filter(|usd| *usd > 0.0 && !result.reported_usd_partial);
        }
        return result;
    }
    total
}

fn reported_cost(usd: f64, confirmed_final: bool) -> UsageCostResult {
    UsageCostResult {
        amount_usd: usd,
        spend_usd: Some(usd),
        priced_requests: 1,
        reported_usd_partial: !confirmed_final,
        ..Default::default()
    }
}

pub(in crate::tui) fn estimate_step_cost_text(step: &StepTaskMetadata) -> Option<String> {
    estimate_step_cost_result(step)?.text()
}

#[cfg(test)]
fn estimate_step_cost_usd(step: &StepTaskMetadata) -> Option<f64> {
    estimate_step_cost_result(step)?.amount()
}

pub(in crate::tui) fn estimate_step_cost_result(
    step: &StepTaskMetadata,
) -> Option<UsageCostResult> {
    estimate_step_cost_result_at(step, PricingPeriod::current())
}

pub(in crate::tui) fn estimate_step_cost_result_at(
    step: &StepTaskMetadata,
    period: PricingPeriod,
) -> Option<UsageCostResult> {
    with_explanations(
        main_step_cost(step, period),
        &step.explanation_usage,
        period,
    )
}

pub(super) fn explanation_cost(
    record: &crate::artifacts::ExplanationUsage,
    period: PricingPeriod,
) -> Option<UsageCostResult> {
    CostLookup {
        provider: lookup_provider(record.provider.as_deref(), Some(record.harness), None),
        model: record.model.as_deref(),
        model_requested: record.model_requested,
        service_tier: record.service_tier.as_deref(),
        usage: record.usage,
        request_usage: &record.request_usage,
    }
    .estimate(period)
}

fn with_explanations(
    mut total: Option<UsageCostResult>,
    records: &[crate::artifacts::ExplanationUsage],
    period: PricingPeriod,
) -> Option<UsageCostResult> {
    for record in records {
        if let Some(cost) = explanation_cost(record, period) {
            let mut combined = UsageCostResult::default();
            combined.merge_invocation(total);
            combined.merge_invocation(Some(cost));
            total = Some(combined);
        }
    }
    total
}

pub(super) fn main_step_cost(
    step: &StepTaskMetadata,
    period: PricingPeriod,
) -> Option<UsageCostResult> {
    let lookup = CostLookup::from_step(step)?;
    // Without the audits, only the latest invocation's model survives. Earlier
    // aggregate tokens cannot inherit that model when the step was retried.
    if matches!(
        lookup.provider,
        Provider::OpenAi
            | Provider::Antigravity
            | Provider::OpenCode
            | Provider::Anthropic
            | Provider::Copilot
    ) && let Some(latest) = &step.latest_harness_invocation
        && (latest.invocation_index > 1 || step.attempts > 1)
    {
        if lookup.request_usage.is_empty() {
            let mut cost = CostLookup {
                usage: latest.usage,
                ..lookup
            }
            .estimate(period)
            .unwrap_or_default();
            let mut residual = token_usage_residual(lookup.usage, latest.usage);
            if lookup.provider == Provider::Antigravity {
                residual.tokens_read = residual
                    .tokens_read
                    .saturating_add(residual.tokens_cached)
                    .saturating_add(residual.tokens_cache_written);
            }
            cost.unpriced_usage.saturating_add_assign(residual);
            return Some(cost);
        }
        let represented =
            aggregate_request_usage_with_fallback(lookup.request_usage, lookup.provider);
        let mut cost = CostLookup {
            usage: StepUsageMetrics::default(),
            ..lookup
        }
        .estimate(period)
        .unwrap_or_default();
        if token_usage_present(lookup.usage) {
            let usage =
                normalize_aggregate_usage(lookup.usage, lookup.request_usage, lookup.provider);
            if token_usage_exceeds(represented, usage) {
                cost.add_incomplete_reason("request_usage_exceeds_aggregate");
            }
            cost.unpriced_usage
                .saturating_add_assign(token_usage_residual(usage, represented));
        }
        return Some(cost);
    }
    lookup.estimate(period)
}

pub(in crate::tui) fn estimate_latest_invocation_cost_usd(
    step: &StepTaskMetadata,
    period: PricingPeriod,
) -> Option<f64> {
    let mut lookup = CostLookup::from_step(step)?;
    if let Some(latest) = &step.latest_harness_invocation {
        // Aggregate step usage survives retries and rework.
        if step.attempts > 1
            || latest.invocation_index > 1
            || step.usage != latest.usage
            || step.request_usage != latest.request_usage
        {
            lookup.usage = latest.usage;
            lookup.request_usage = &latest.request_usage;
        }
    } else if step.attempts > 1 {
        return None;
    }
    lookup.estimate(period)?.spend_amount()
}

pub(in crate::tui) fn estimate_interactive_turn_cost(
    record: &super::InteractiveSessionRecord,
    turn: &super::InteractiveSessionTurnRecord,
    period: PricingPeriod,
) -> Option<UsageCostResult> {
    with_explanations(
        main_turn_cost(record, turn, period),
        &turn.explanation_usage,
        period,
    )
}

/// Price a running interactive ACP turn from its live snapshot until the
/// recorded terminal usage replaces it.
pub(in crate::tui) fn estimate_interactive_turn_cost_with_live(
    record: &super::InteractiveSessionRecord,
    turn: &super::InteractiveSessionTurnRecord,
    live: Option<&crate::acp::live_usage::LiveUsage>,
    period: PricingPeriod,
) -> Option<UsageCostResult> {
    if turn.status.is_running()
        && let Some(snapshot) = live
    {
        return Some(estimate_live_acp_cost(snapshot, period));
    }
    estimate_interactive_turn_cost(record, turn, period)
}

pub(super) fn main_turn_cost(
    record: &super::InteractiveSessionRecord,
    turn: &super::InteractiveSessionTurnRecord,
    period: PricingPeriod,
) -> Option<UsageCostResult> {
    CostLookup {
        usage: turn.usage,
        request_usage: &turn.request_usage,
        provider: provider_from_harness(record.harness.harness_kind())?,
        model: turn
            .requested_model
            .as_deref()
            .or_else(|| turn.acp_launch.as_ref()?.harness_options.model.as_deref()),
        model_requested: true,
        service_tier: turn
            .effective_service_tier
            .as_deref()
            .or(turn.requested_service_tier.as_deref()),
    }
    .estimate(period)
}

#[cfg(test)]
fn estimate_codex_interactive_cost_result(
    requested_model: Option<&str>,
    requested_service_tier: Option<&str>,
    effective_service_tier: Option<&str>,
    usage: StepUsageMetrics,
    requests: &[RequestUsageRecord],
) -> Option<UsageCostResult> {
    estimate_cost_result(
        usage,
        requests,
        Provider::OpenAi,
        requested_model,
        effective_service_tier.or(requested_service_tier),
        PricingPeriod::current(),
    )
}

pub(in crate::tui) fn estimate_harness_invocations_cost_result(
    invocations: &[HarnessInvocationAudit],
    period: PricingPeriod,
) -> Option<UsageCostResult> {
    let mut total = UsageCostResult::default();
    let mut has_token_usage = false;
    for invocation in invocations {
        if !token_usage_present(invocation.usage) && invocation.request_usage.is_empty() {
            continue;
        }
        has_token_usage = true;
        if let Some(result) = CostLookup::from_harness_invocation(invocation).estimate(period) {
            total.merge(result);
        } else {
            let provider = lookup_provider(
                invocation
                    .actual
                    .as_ref()
                    .and_then(|actual| actual.provider.as_deref()),
                Some(invocation.harness),
                None,
            );
            let usage =
                normalize_aggregate_usage(invocation.usage, &invocation.request_usage, provider);
            total.unpriced_usage.saturating_add_assign(usage);
        }
    }
    has_token_usage.then_some(total)
}

/// Price a retained invocation summary when its execution audit is
/// missing. Returns `None` when the summary carries no usage, mirroring
/// the per-invocation audit estimate.
pub(in crate::tui) fn estimate_invocation_summary_cost_result(
    summary: &crate::artifacts::StepHarnessInvocationSummary,
    period: PricingPeriod,
) -> Option<UsageCostResult> {
    if !token_usage_present(summary.usage) && summary.request_usage.is_empty() {
        return None;
    }
    let provider = lookup_provider(
        summary.actual_provider.as_deref(),
        Some(summary.harness),
        None,
    );
    CostLookup {
        usage: if token_usage_present(summary.usage) {
            summary.usage
        } else {
            aggregate_request_usage_with_fallback(&summary.request_usage, provider)
        },
        provider,
        model: summary
            .actual_model
            .as_deref()
            .or(summary.requested_model.as_deref()),
        model_requested: summary.actual_model.is_none(),
        service_tier: summary
            .actual_service_tier
            .as_deref()
            .or(summary.requested_service_tier.as_deref()),
        request_usage: &summary.request_usage,
    }
    .estimate(period)
}

pub(in crate::tui) fn format_usd_estimate(usd: f64) -> String {
    if !usd.is_finite() || usd <= 0.0 {
        return "$0.00".to_owned();
    }
    if usd < 0.01 {
        return "<$0.01".to_owned();
    }
    format!("${usd:.2}")
}

pub(super) fn step_request_usage(step: &StepTaskMetadata) -> &[RequestUsageRecord] {
    if step.request_usage.is_empty() {
        return step
            .latest_harness_invocation
            .as_ref()
            .map_or(&[], |invocation| invocation.request_usage.as_slice());
    }
    &step.request_usage
}

pub(in crate::tui) fn step_token_usage(step: &StepTaskMetadata) -> Option<StepUsageMetrics> {
    let mut usage = main_step_usage(step);
    for record in &step.explanation_usage {
        let provider = lookup_provider(record.provider.as_deref(), Some(record.harness), None);
        usage
            .get_or_insert_default()
            .saturating_add_assign(normalize_aggregate_usage(
                record.usage,
                &record.request_usage,
                provider,
            ));
    }
    usage
}

pub(super) fn turn_tokens(
    turn: &super::InteractiveSessionTurnRecord,
    harness: super::InteractiveHarness,
) -> StepUsageMetrics {
    let provider = provider_from_harness(harness.harness_kind()).unwrap_or(Provider::Unknown);
    let mut usage = normalize_aggregate_usage(turn.usage, &turn.request_usage, provider);
    for record in &turn.explanation_usage {
        let explanation_provider =
            lookup_provider(record.provider.as_deref(), Some(record.harness), None);
        usage.saturating_add_assign(normalize_aggregate_usage(
            record.usage,
            &record.request_usage,
            explanation_provider,
        ));
    }
    usage
}

pub(in crate::tui) fn raw_main_step_usage(step: &StepTaskMetadata) -> Option<StepUsageMetrics> {
    let provider = step_provider(step);
    if token_usage_present(step.usage) {
        return Some(step.usage);
    }
    if !step.request_usage.is_empty() {
        return Some(aggregate_request_usage_with_fallback(
            &step.request_usage,
            provider,
        ));
    }
    let invocation = step.latest_harness_invocation.as_ref()?;
    if token_usage_present(invocation.usage) {
        return Some(invocation.usage);
    }
    let invocation_provider = lookup_provider(
        invocation.actual_provider.as_deref(),
        Some(invocation.harness),
        None,
    );
    (!invocation.request_usage.is_empty()).then(|| {
        aggregate_request_usage_with_fallback(&invocation.request_usage, invocation_provider)
    })
}

pub(super) fn main_step_usage(step: &StepTaskMetadata) -> Option<StepUsageMetrics> {
    let provider = step_provider(step);
    if token_usage_present(step.usage) {
        return Some(normalize_aggregate_usage(
            step.usage,
            step_request_usage(step),
            provider,
        ));
    }
    if !step.request_usage.is_empty() {
        return Some(aggregate_request_usage_with_fallback(
            &step.request_usage,
            provider,
        ));
    }
    let invocation = step.latest_harness_invocation.as_ref()?;
    let invocation_provider = lookup_provider(
        invocation.actual_provider.as_deref(),
        Some(invocation.harness),
        None,
    );
    if token_usage_present(invocation.usage) {
        return Some(normalize_aggregate_usage(
            invocation.usage,
            &invocation.request_usage,
            invocation_provider,
        ));
    }
    (!invocation.request_usage.is_empty()).then(|| {
        aggregate_request_usage_with_fallback(&invocation.request_usage, invocation_provider)
    })
}

pub(super) fn token_usage_present(usage: StepUsageMetrics) -> bool {
    usage.tokens_read > 0
        || usage.tokens_cached > 0
        || usage.tokens_cache_written > 0
        || usage.tokens_written > 0
}

#[cfg(test)]
fn aggregate_request_usage(records: &[RequestUsageRecord]) -> StepUsageMetrics {
    let mut usage = StepUsageMetrics::default();
    for record in records {
        usage.saturating_add_assign(record.usage());
    }
    usage
}

pub(in crate::tui) fn record_usage_with_fallback(
    record: &RequestUsageRecord,
    fallback_provider: Provider,
) -> StepUsageMetrics {
    let mut usage = record.usage();
    let already_normalized = record
        .provider
        .as_deref()
        .is_some_and(crate::artifacts::is_exclusive_input_provider);
    if !already_normalized
        && matches!(
            effective_request_provider(record, fallback_provider),
            Provider::OpenCode | Provider::Antigravity
        )
    {
        usage.tokens_read = usage
            .tokens_read
            .saturating_add(record.cached_input_tokens)
            .saturating_add(record.cache_writes().unwrap_or_default());
    }
    usage
}

fn aggregate_request_usage_with_fallback(
    records: &[RequestUsageRecord],
    fallback_provider: Provider,
) -> StepUsageMetrics {
    let mut usage = StepUsageMetrics::default();
    for record in records {
        usage.saturating_add_assign(record_usage_with_fallback(record, fallback_provider));
    }
    usage
}

fn legacy_exclusive_cache_delta(
    records: &[RequestUsageRecord],
    fallback_provider: Provider,
) -> u64 {
    records
        .iter()
        .filter(
            |record| match effective_request_provider(record, fallback_provider) {
                // Pre-normalization Antigravity runs persisted exclusive aggregate
                // reads even when `record.provider` was set.
                Provider::Antigravity => true,
                // OpenCode records with an explicit OpenCode provider were already
                // normalized into aggregate reads when written; only missing or
                // legacy upstream-prefixed providers were saved unnormalized.
                Provider::OpenCode => {
                    fallback_provider == Provider::OpenCode
                        && !record
                            .provider
                            .as_deref()
                            .is_some_and(crate::artifacts::is_exclusive_input_provider)
                }
                _ => false,
            },
        )
        .fold(0_u64, |total, record| {
            total
                .saturating_add(record.cached_input_tokens)
                .saturating_add(record.cache_writes().unwrap_or_default())
        })
}

pub(in crate::tui) fn normalize_aggregate_usage(
    mut usage: StepUsageMetrics,
    records: &[RequestUsageRecord],
    fallback_provider: Provider,
) -> StepUsageMetrics {
    if !token_usage_present(usage) {
        if records.is_empty() {
            return usage;
        }
        return aggregate_request_usage_with_fallback(records, fallback_provider);
    }
    if records.is_empty() {
        if fallback_provider == Provider::Antigravity {
            usage.tokens_read = usage
                .tokens_read
                .saturating_add(usage.tokens_cached)
                .saturating_add(usage.tokens_cache_written);
        }
        return usage;
    }
    let represented = aggregate_request_usage_with_fallback(records, fallback_provider);
    let cache_delta = legacy_exclusive_cache_delta(records, fallback_provider);
    let raw_represented_read = represented.tokens_read.saturating_sub(cache_delta);
    let legacy_exclusive = cache_delta > 0
        && usage.tokens_read < represented.tokens_read
        && usage.tokens_read >= raw_represented_read;
    let below_cache_categories = fallback_provider == Provider::Antigravity
        && usage.tokens_read >= raw_represented_read
        && usage.tokens_read
            < usage
                .tokens_cached
                .saturating_add(usage.tokens_cache_written);
    if legacy_exclusive || below_cache_categories {
        let residual = if fallback_provider == Provider::Antigravity {
            usage
                .tokens_cached
                .saturating_sub(represented.tokens_cached)
                .saturating_add(
                    usage
                        .tokens_cache_written
                        .saturating_sub(represented.tokens_cache_written),
                )
        } else {
            0
        };
        usage.tokens_read = usage
            .tokens_read
            .saturating_add(cache_delta)
            .saturating_add(residual);
    }
    usage
}

pub(in crate::tui) fn provider_from_harness(harness: HarnessKind) -> Option<Provider> {
    match harness.real_kind() {
        HarnessKind::Codex => Some(Provider::OpenAi),
        HarnessKind::Antigravity => Some(Provider::Antigravity),
        HarnessKind::Copilot => Some(Provider::Copilot),
        HarnessKind::OpenCode => Some(Provider::OpenCode),
        HarnessKind::Claude => Some(Provider::Anthropic),
        HarnessKind::Muse => Some(Provider::Muse),
        HarnessKind::FakeCodex
        | HarnessKind::FakeAntigravity
        | HarnessKind::FakeOpenCode
        | HarnessKind::FakeCopilot
        | HarnessKind::FakeMuse => None,
    }
}

fn provider_from_id(provider: &str) -> Option<Provider> {
    if provider == muse::BACKEND {
        return Some(Provider::Muse);
    }
    match provider.trim().to_ascii_lowercase().as_str() {
        "google" | "google-ai-studio" | "gemini" => Some(Provider::Google),
        "openai" | "codex" => Some(Provider::OpenAi),
        "anthropic" | "claude" => Some(Provider::Anthropic),
        "antigravity" | "agy" => Some(Provider::Antigravity),
        "copilot" => Some(Provider::Copilot),
        "opencode" | "opencode-go" | "opencode-go/" => Some(Provider::OpenCode),
        _ => None,
    }
}

fn is_legacy_opencode_upstream_provider(raw: &str, request: &RequestUsageRecord) -> bool {
    let trimmed = raw.trim().to_ascii_lowercase();
    if trimmed.is_empty()
        || matches!(
            trimmed.as_str(),
            "antigravity" | "agy" | "copilot" | "claude" | "codex" | "muse"
        )
        || trimmed == muse::BACKEND
    {
        return false;
    }
    if matches!(
        trimmed.as_str(),
        "opencode" | "opencode-go" | "opencode-go/"
    ) {
        return true;
    }
    let prefix = format!("{trimmed}/");
    if [request.model.as_deref(), request.model_id.as_deref()]
        .into_iter()
        .flatten()
        .any(|model| model.trim().to_ascii_lowercase().starts_with(&prefix))
    {
        return true;
    }
    if matches!(
        trimmed.as_str(),
        "anthropic" | "google" | "google-ai-studio" | "gemini"
    ) {
        return true;
    }
    trimmed == "openai"
        && (request.reported_turn_usd.is_some() || request.reported_turn_usd_partial.is_some())
}

fn effective_request_provider(
    request: &RequestUsageRecord,
    fallback_provider: Provider,
) -> Provider {
    let Some(raw) = request.provider.as_deref() else {
        return fallback_provider;
    };
    if fallback_provider == Provider::OpenCode && is_legacy_opencode_upstream_provider(raw, request)
    {
        return Provider::OpenCode;
    }
    provider_from_id(raw).unwrap_or(Provider::Unknown)
}

#[derive(Debug, Clone, Copy)]
struct CostLookup<'a> {
    usage: StepUsageMetrics,
    provider: Provider,
    model: Option<&'a str>,
    model_requested: bool,
    service_tier: Option<&'a str>,
    request_usage: &'a [RequestUsageRecord],
}

impl<'a> CostLookup<'a> {
    fn from_step(step: &'a StepTaskMetadata) -> Option<Self> {
        let invocation = step.latest_harness_invocation.as_ref();
        Some(Self {
            usage: raw_main_step_usage(step)?,
            provider: step_provider(step),
            model_requested: invocation.is_some_and(|i| i.actual_model.is_none()),
            model: invocation
                .and_then(|invocation| invocation.actual_model.as_deref())
                .or_else(|| {
                    invocation.and_then(|invocation| invocation.requested_model.as_deref())
                }),
            service_tier: invocation
                .and_then(|invocation| invocation.actual_service_tier.as_deref())
                .or_else(|| {
                    invocation.and_then(|invocation| invocation.requested_service_tier.as_deref())
                }),
            request_usage: step_request_usage(step),
        })
    }

    fn from_harness_invocation(invocation: &'a HarnessInvocationAudit) -> Self {
        let actual = invocation.actual.as_ref();
        let provider = lookup_provider(
            actual.and_then(|actual| actual.provider.as_deref()),
            Some(invocation.harness),
            None,
        );
        Self {
            model_requested: actual.is_none_or(|a| a.model.is_none()),
            usage: if token_usage_present(invocation.usage) {
                invocation.usage
            } else {
                aggregate_request_usage_with_fallback(&invocation.request_usage, provider)
            },
            provider,
            model: actual
                .and_then(|actual| actual.model.as_deref())
                .or(invocation.requested_model.as_deref()),
            service_tier: actual
                .and_then(|actual| actual.service_tier.as_deref())
                .or(invocation.requested_service_tier.as_deref()),
            request_usage: &invocation.request_usage,
        }
    }

    fn estimate(self, period: PricingPeriod) -> Option<UsageCostResult> {
        let model = if self.provider == Provider::OpenCode && self.model_requested {
            None
        } else {
            self.model
        };
        let mut result = estimate_cost_result(
            self.usage,
            self.request_usage,
            self.provider,
            model,
            self.service_tier,
            period,
        )?;
        if self.provider == Provider::Antigravity
            && self.model_requested
            && self.request_usage.is_empty()
            && result.amount().is_some()
        {
            result.add_incomplete_reason("requested_model_assumed");
        }
        Some(result)
    }
}

pub(in crate::tui) fn lookup_provider(
    actual_provider: Option<&str>,
    invocation_harness: Option<HarnessKind>,
    step_harness: Option<HarnessKind>,
) -> Provider {
    let harness = invocation_harness.or(step_harness);
    if harness.is_some_and(|harness| harness.real_kind() == HarnessKind::OpenCode) {
        return Provider::OpenCode;
    }
    if let Some(provider) = actual_provider {
        return provider_from_id(provider).unwrap_or(Provider::Unknown);
    }
    invocation_harness
        .and_then(provider_from_harness)
        .or_else(|| step_harness.and_then(provider_from_harness))
        .unwrap_or(Provider::Unknown)
}

#[cfg(test)]
fn estimate_usage_cost_usd(
    usage: StepUsageMetrics,
    provider: Provider,
    model: &str,
) -> Option<f64> {
    let record = RequestUsageRecord {
        input_tokens: usage.tokens_read,
        output_tokens: usage.tokens_written,
        cached_input_tokens: usage.tokens_cached,
        cache_write_input_tokens: Some(usage.tokens_cache_written),
        model: Some(model.to_owned()),
        service_tier: Some("standard".to_owned()),
        ..RequestUsageRecord::default()
    };
    estimate_request_cost(
        &record,
        provider,
        Some(model),
        None,
        PricingPeriod::Verified,
    )
    .amount()
}

fn reported_turn_cost(turn: &[RequestUsageRecord]) -> Option<UsageCostResult> {
    let exact = turn.iter().find_map(|r| {
        r.reported_turn_usd
            .as_ref()?
            .as_f64()
            .filter(|usd| usd.is_finite() && *usd >= 0.0)
    });
    if let Some(usd) = exact {
        return Some(reported_cost(usd, true));
    }
    let partial = turn.iter().find_map(|r| {
        r.reported_turn_usd_partial
            .as_ref()?
            .as_f64()
            .filter(|usd| usd.is_finite() && *usd > 0.0)
    })?;
    Some(reported_cost(partial, false))
}

fn opencode_identity(request: &RequestUsageRecord) -> Option<&str> {
    request
        .model_id
        .as_deref()
        .filter(|id| !id.is_empty())
        .or(request.model.as_deref())
}

// The namespace determines how to interpret zero USD. Only a confirmed
// exact match in opencode_record_model can supply a price.
fn has_go_usage(request: &RequestUsageRecord) -> bool {
    let provider = request.provider.as_deref();
    token_usage_present(request.usage())
        && (matches!(provider, Some("opencode-go" | "opencode-go/"))
            || opencode_identity(request).is_some_and(|id| id.starts_with("opencode-go/")))
}

fn reconcile_turn_cost(
    mut estimate: UsageCostResult,
    reported: Option<UsageCostResult>,
    subscription_usage: bool,
) -> UsageCostResult {
    let Some(charge) = reported else {
        return estimate;
    };
    if subscription_usage && charge.amount_usd == 0.0 {
        estimate.spend_usd = Some(0.0);
        return estimate;
    }
    charge
}

/// Exact confirmed provider-qualified model identity from a request record.
/// Requested-only, missing, display-label and upstream-prefixed values never
/// match the OpenCode catalog.
fn opencode_record_model(request: &RequestUsageRecord) -> Option<&str> {
    if request.incomplete_reasons.iter().any(|reason| {
        matches!(
            reason.as_str(),
            "requested_model_assumed" | "observed_model_missing"
        )
    }) {
        return None;
    }
    opencode_identity(request).filter(|model| opencode::contains(model))
}

pub(in crate::tui) fn chunk_request_turns(
    records: &[RequestUsageRecord],
) -> impl Iterator<Item = &[RequestUsageRecord]> {
    records.chunk_by(|left, right| {
        left.turn_id.is_some() && left.turn_id == right.turn_id && left.thread_id == right.thread_id
    })
}

fn estimate_cost_result(
    usage: StepUsageMetrics,
    request_usage: &[RequestUsageRecord],
    provider: Provider,
    model: Option<&str>,
    service_tier: Option<&str>,
    period: PricingPeriod,
) -> Option<UsageCostResult> {
    let open_code = provider == Provider::OpenCode;
    if !request_usage.is_empty() {
        let mut total = UsageCostResult::default();
        let mut represented_usage = StepUsageMetrics::default();
        // Step metadata concatenates invocation snapshots. A reported ACP charge
        // covers its own Forgra turn, including any steering or recovery prompts.
        for turn in chunk_request_turns(request_usage) {
            let mut subtotal = UsageCostResult::default();
            for request in turn {
                represented_usage
                    .saturating_add_assign(record_usage_with_fallback(request, provider));
                subtotal.merge(estimate_request_cost(
                    request,
                    provider,
                    model,
                    service_tier,
                    period,
                ));
            }
            let turn_open_code = turn
                .iter()
                .all(|r| effective_request_provider(r, provider) == Provider::OpenCode);
            let turn_copilot = turn
                .iter()
                .all(|r| effective_request_provider(r, provider) == Provider::Copilot);
            let turn_native_muse = turn
                .iter()
                .all(|r| effective_request_provider(r, provider) == Provider::Muse);
            let turn_anthropic = turn
                .iter()
                .all(|r| effective_request_provider(r, provider) == Provider::Anthropic);
            let estimate = subtotal.amount();
            if turn_copilot
                || turn_native_muse
                || turn_open_code
                || turn_anthropic
                || subtotal.amount().is_none()
                || subtotal.is_partial()
            {
                let reported = reported_turn_cost(turn).map(|mut charge| {
                    if !turn_copilot {
                        charge.non_copilot_usd = true;
                    }
                    charge
                });
                subtotal = reconcile_turn_cost(
                    subtotal,
                    reported,
                    turn_native_muse
                        || turn_copilot
                        || (turn_open_code && turn.iter().any(has_go_usage)),
                );
            }
            if turn_copilot {
                // Session charges are recorded once, on the first request of the turn.
                let first = &turn[0];
                subtotal.copilot = CopilotCharges {
                    nano_aiu: first.copilot_nano_aiu,
                    premium: first
                        .copilot_premium_requests
                        .as_ref()
                        .and_then(serde_json::Number::as_f64),
                    usd: subtotal
                        .spend_usd
                        .filter(|usd| *usd > 0.0 && !subtotal.reported_usd_partial),
                    estimate,
                };
            }
            let unknown_turn = subtotal.amount().is_none();
            if unknown_turn {
                // Unknown work contributes a lower-bound marker to a known
                // total, not an approximation of the known provider amount.
                subtotal.incomplete_reasons.clear();
            }
            total.merge(subtotal);
            if unknown_turn {
                total.missing_token_counts = true;
            }
        }
        if token_usage_present(usage) {
            let usage = normalize_aggregate_usage(usage, request_usage, provider);
            if token_usage_exceeds(represented_usage, usage) {
                total.add_incomplete_reason("request_usage_exceeds_aggregate");
            }
            let residual = token_usage_residual(usage, represented_usage);
            if token_usage_present(residual) {
                let residual_model = model.filter(|model| {
                    if open_code {
                        request_usage.iter().all(|r| {
                            effective_request_provider(r, provider) == Provider::OpenCode
                                && opencode_record_model(r) == Some(*model)
                        })
                    } else {
                        request_usage.iter().all(|r| {
                            r.model.as_deref().is_none_or(|id| id == *model)
                                && effective_request_provider(r, provider) == provider
                        })
                    }
                });
                let mut record = aggregate_fallback_record(residual, provider, true);
                if open_code && let Some(model) = residual_model {
                    record.model_id = Some(model.to_owned());
                }
                total.merge(estimate_request_cost(
                    &record,
                    provider,
                    if open_code { None } else { residual_model },
                    service_tier,
                    period,
                ));
            }
        }
        return Some(total);
    }
    if !token_usage_present(usage) {
        return None;
    }
    let mut record = aggregate_fallback_record(usage, provider, provider != Provider::Antigravity);
    if open_code && let Some(model) = model {
        record.model_id = Some(model.to_owned());
    }
    let mut result = estimate_request_cost(
        &record,
        provider,
        if open_code { None } else { model },
        service_tier,
        period,
    );
    if provider == Provider::OpenCode && result.amount().is_none() {
        result.incomplete_reasons.clear();
    }
    Some(result)
}

fn aggregate_fallback_record(
    usage: StepUsageMetrics,
    provider: Provider,
    input_is_inclusive: bool,
) -> RequestUsageRecord {
    let cache_write_input_tokens =
        (usage.tokens_cache_written > 0).then_some(usage.tokens_cache_written);
    let mut incomplete_reasons = vec!["request_boundaries_unknown".to_owned()];
    if cache_write_input_tokens.is_none() {
        incomplete_reasons.push("cache_write_tokens_missing".to_owned());
    }
    // OpenCode and Antigravity aggregate usage is normalized to inclusive
    // input; reconstruct the provider's exclusive input before
    // estimate_request_cost adds the cache categories once. Legacy
    // Antigravity aggregates are already exclusive.
    let input_tokens =
        if matches!(provider, Provider::OpenCode | Provider::Antigravity) && input_is_inclusive {
            usage
                .tokens_read
                .saturating_sub(usage.tokens_cached)
                .saturating_sub(usage.tokens_cache_written)
        } else {
            usage.tokens_read
        };
    RequestUsageRecord {
        input_tokens,
        output_tokens: usage.tokens_written,
        cached_input_tokens: usage.tokens_cached,
        cache_write_input_tokens,
        incomplete_reasons,
        ..RequestUsageRecord::default()
    }
}

/// Recover the model and token boundaries of an older ACP invocation for the
/// in-memory task projection used by Charts, forecasts and the output browser.
pub(in crate::tui) fn historical_acp_aggregate(
    invocation: &HarnessInvocationAudit,
) -> Option<RequestUsageRecord> {
    if invocation.harness.real_kind() != HarnessKind::Antigravity
        || !invocation.request_usage.is_empty()
        || !token_usage_present(invocation.usage)
    {
        return None;
    }
    let lookup = CostLookup::from_harness_invocation(invocation);
    let mut record = aggregate_fallback_record(invocation.usage, Provider::Antigravity, false);
    record.provider = Some(
        invocation
            .actual
            .as_ref()
            .and_then(|a| a.provider.clone())
            .unwrap_or_else(|| "antigravity".into()),
    );
    record.model = lookup.model.map(str::to_owned);
    record.service_tier = lookup.service_tier.map(str::to_owned);
    if record.model.is_none() {
        record
            .incomplete_reasons
            .push("observed_model_missing".into());
    } else if lookup.model_requested {
        record
            .incomplete_reasons
            .push("requested_model_assumed".into());
    }
    Some(record)
}

fn token_usage_exceeds(left: StepUsageMetrics, right: StepUsageMetrics) -> bool {
    left.tokens_read > right.tokens_read
        || left.tokens_written > right.tokens_written
        || left.tokens_cached > right.tokens_cached
        || left.tokens_cache_written > right.tokens_cache_written
}

fn token_usage_residual(
    total: StepUsageMetrics,
    represented: StepUsageMetrics,
) -> StepUsageMetrics {
    StepUsageMetrics {
        tokens_read: total.tokens_read.saturating_sub(represented.tokens_read),
        tokens_written: total
            .tokens_written
            .saturating_sub(represented.tokens_written),
        tokens_cached: total
            .tokens_cached
            .saturating_sub(represented.tokens_cached),
        tokens_cache_written: total
            .tokens_cache_written
            .saturating_sub(represented.tokens_cache_written),
        ..StepUsageMetrics::default()
    }
}

pub(in crate::tui) struct BackgroundUsageTurn {
    pub(in crate::tui) model: Option<String>,
    pub(in crate::tui) usage: StepUsageMetrics,
    pub(in crate::tui) cost: UsageCostResult,
}

pub(in crate::tui) fn estimate_background_usage_turns(
    records: &[RequestUsageRecord],
    period: PricingPeriod,
) -> Vec<BackgroundUsageTurn> {
    let relevant = |record: &RequestUsageRecord| {
        token_usage_present(record_usage_with_fallback(record, Provider::OpenCode))
            || record.reported_turn_usd.is_some()
            || record.reported_turn_usd_partial.is_some()
    };
    let mut turns = Vec::new();
    for chunk in chunk_request_turns(records) {
        let filtered: std::borrow::Cow<'_, [RequestUsageRecord]> = if chunk.iter().all(relevant) {
            std::borrow::Cow::Borrowed(chunk)
        } else {
            let kept: Vec<_> = chunk.iter().filter(|r| relevant(r)).cloned().collect();
            if kept.is_empty() {
                continue;
            }
            std::borrow::Cow::Owned(kept)
        };
        let model = filtered
            .iter()
            .rev()
            .find_map(|request| request.model.clone().or_else(|| request.model_id.clone()));
        let usage = aggregate_request_usage_with_fallback(&filtered, Provider::OpenCode);
        let cost = estimate_cost_result(
            StepUsageMetrics::default(),
            &filtered,
            Provider::OpenCode,
            None,
            None,
            period,
        )
        .unwrap_or_default();
        turns.push(BackgroundUsageTurn { model, usage, cost });
    }
    turns
}

fn estimate_request_cost(
    request: &RequestUsageRecord,
    fallback_provider: Provider,
    fallback_model: Option<&str>,
    fallback_service_tier: Option<&str>,
    period: PricingPeriod,
) -> UsageCostResult {
    let mut result = UsageCostResult::default();
    for reason in &request.incomplete_reasons {
        result.add_incomplete_reason(reason.clone());
    }
    let usage = record_usage_with_fallback(request, fallback_provider);
    let provider = effective_request_provider(request, fallback_provider);
    let open_code = provider == Provider::OpenCode;
    let exclusive_input = matches!(provider, Provider::OpenCode | Provider::Antigravity);
    // ACP OpenCode and Antigravity input excludes cache reads and writes.
    // Include all three categories for context bands, but price each category
    // only once.
    let total_input = if exclusive_input {
        request
            .input_tokens
            .saturating_add(usage.tokens_cached)
            .saturating_add(usage.tokens_cache_written)
    } else {
        request.input_tokens
    };
    let request_input = (!request
        .incomplete_reasons
        .iter()
        .any(|reason| reason == "request_boundaries_unknown"))
    .then_some(total_input);
    let same_provider = provider == fallback_provider;
    let observed_model = if request
        .incomplete_reasons
        .iter()
        .any(|r| r == "observed_model_missing")
    {
        None
    } else {
        request
            .model
            .as_deref()
            .or_else(|| same_provider.then_some(fallback_model).flatten())
    };
    let agy = provider == Provider::Antigravity;
    if matches!(
        provider,
        Provider::Antigravity | Provider::OpenCode | Provider::Copilot | Provider::Anthropic
    ) {
        result.missing_token_counts = request
            .incomplete_reasons
            .iter()
            .any(|r| matches!(r.as_str(), "input_tokens_missing" | "output_tokens_missing"));
        if usage.is_empty() && result.missing_token_counts {
            return result;
        }
    }
    let tier = request
        .service_tier
        .as_deref()
        .or_else(|| same_provider.then_some(fallback_service_tier).flatten());
    let rates = if provider == Provider::Copilot {
        result.catalog_estimated = true;
        let copilot_tier = normalize_standard_tier(tier);
        request
            .model_id
            .as_deref()
            .filter(|_| request.copilot_provenance.as_deref() == Some("acp/assistant.usage"))
            .and_then(|id| {
                if openai::contains(id) {
                    openai::rates_for_request(
                        id,
                        Some(copilot_tier),
                        request_input,
                        period,
                        &mut result,
                    )
                    .map(|rates| (Provider::OpenAi, rates))
                } else {
                    anthropic::exact_rates(id, copilot_tier, request_input.unwrap_or_default())
                        .map(|rates| (Provider::Anthropic, rates))
                        .or_else(|| {
                            google::rates(
                                id,
                                copilot_tier,
                                request_input.unwrap_or_default(),
                                period,
                            )
                            .map(|rates| (Provider::Google, rates))
                        })
                }
            })
    } else if provider == Provider::Muse {
        muse::rates(request, request_input, tier).map(|rates| (provider, rates))
    } else if provider == Provider::OpenAi {
        observed_model
            .and_then(|model| {
                openai::rates_for_request(model, tier, request_input, period, &mut result)
            })
            .map(|rates| (provider, rates))
    } else if open_code {
        opencode_record_model(request).and_then(|model| {
            text_model_rates(
                provider,
                model,
                tier,
                request_input.unwrap_or_default(),
                period,
            )
        })
    } else {
        let models = [
            request
                .model_id
                .as_deref()
                .filter(|_| agy || provider == Provider::Anthropic),
            observed_model,
        ];
        models.into_iter().flatten().find_map(|model| {
            text_model_rates(
                provider,
                model,
                tier,
                request_input.unwrap_or_default(),
                period,
            )
        })
    };
    let Some((billing_provider, rates)) = rates else {
        result.unpriced_usage = usage;
        return result;
    };
    let anthropic_retention = billing_provider == Provider::Anthropic;
    if agy {
        result.add_incomplete_reason(if anthropic_retention {
            "anthropic_api_equivalent"
        } else {
            "google_api_equivalent"
        });
    }
    let five_minute_pair = anthropic_retention
        || rates.cache_write_retention == CacheWriteRetention::FiveMinutesOneHour;
    let (short, long, other_short, other_long) = if rates.long_write_per_million.is_none() {
        // A single published write rate applies regardless of retention. Sum
        // any explicit duration counters so they share that one price.
        let duration_total = [
            request.cache_write_5m_tokens,
            request.cache_write_1h_tokens,
            request.cache_write_30m_tokens,
            request.cache_write_12h_tokens,
        ]
        .into_iter()
        .flatten()
        .reduce(u64::saturating_add);
        (duration_total, None, None, None)
    } else if five_minute_pair {
        (
            request.cache_write_5m_tokens,
            request.cache_write_1h_tokens,
            request.cache_write_30m_tokens,
            request.cache_write_12h_tokens,
        )
    } else {
        (
            request.cache_write_30m_tokens,
            request.cache_write_12h_tokens,
            request.cache_write_5m_tokens,
            request.cache_write_1h_tokens,
        )
    };
    let long_writes = long.unwrap_or_default();
    let classified = short.unwrap_or_default().saturating_add(long_writes);
    let cache_writes = request.cache_write_input_tokens.unwrap_or_else(|| {
        // MSP reports total prompt and cached input without a cache-write category.
        if provider != Provider::Muse && short.is_none() && long.is_none() {
            result.add_incomplete_reason("cache_write_tokens_missing");
        }
        classified
    });
    if classified > cache_writes
        || other_short.unwrap_or_default() > 0
        || other_long.unwrap_or_default() > 0
    {
        result.unpriced_usage = usage;
        return result;
    }
    if classified < cache_writes
        && rates.long_write_per_million.is_some()
        && rates.long_write_per_million != rates.cache_write_input_per_million
    {
        result.add_incomplete_reason(if five_minute_pair {
            "cache_write_retention_assumed_5m"
        } else {
            "cache_write_retention_assumed_30m"
        });
    }
    let ordinary_input = if exclusive_input {
        request.input_tokens
    } else {
        if request.cached_input_tokens.saturating_add(cache_writes) > request.input_tokens {
            result.add_incomplete_reason("input_token_categories_exceed_total");
        }
        request
            .input_tokens
            .saturating_sub(request.cached_input_tokens)
            .saturating_sub(cache_writes)
    };
    let cached_cost = if request.cached_input_tokens == 0 {
        Some(0.0)
    } else {
        rates
            .cached_input_per_million
            .map(|rate| per_million_cost(request.cached_input_tokens, rate))
    };
    let cache_write_cost = if cache_writes == long_writes {
        Some(0.0)
    } else {
        rates
            .cache_write_input_per_million
            .map(|rate| per_million_cost(cache_writes - long_writes, rate))
    };
    let long_cost = if long_writes == 0 {
        Some(0.0)
    } else {
        rates
            .long_write_per_million
            .map(|rate| per_million_cost(long_writes, rate))
    };
    if cached_cost.is_none() || cache_write_cost.is_none() || long_cost.is_none() {
        let partial_muse =
            provider == Provider::Muse && cached_cost.is_some() && long_cost.is_some();
        if !open_code && !partial_muse && (!agy || long_cost.is_none()) {
            result.unpriced_usage = usage;
            return result;
        }
        if cached_cost.is_none() {
            result.unpriced_usage.tokens_cached = request.cached_input_tokens;
        }
        if cache_write_cost.is_none() {
            result.unpriced_usage.tokens_cache_written = cache_writes - long_writes;
        }
        if long_cost.is_none() {
            result.unpriced_usage.tokens_cache_written += long_writes;
        }
        if agy || provider == Provider::Muse {
            result.unpriced_usage.tokens_read = result
                .unpriced_usage
                .tokens_cached
                .saturating_add(result.unpriced_usage.tokens_cache_written);
        }
    }
    let any_priced_tokens = ordinary_input > 0
        || request.output_tokens > 0
        || (cached_cost.is_some() && request.cached_input_tokens > 0)
        || (cache_write_cost.is_some() && cache_writes > long_writes)
        || (long_cost.is_some() && long_writes > 0);
    if !result.unpriced_usage.is_empty() && !any_priced_tokens {
        return result;
    }
    result.amount_usd = long_cost.unwrap_or_default()
        + per_million_cost(ordinary_input, rates.input_per_million)
        + cached_cost.unwrap_or_default()
        + cache_write_cost.unwrap_or_default()
        + per_million_cost(request.output_tokens, rates.output_per_million);
    result.priced_requests = 1;
    if open_code || matches!(provider, Provider::Muse | Provider::Copilot) {
        result.catalog_estimated = true;
    } else {
        result.spend_usd = Some(result.amount_usd);
    }
    if provider != Provider::Copilot {
        result.non_copilot_usd = true;
    }
    result
}

fn normalize_standard_tier(tier: Option<&str>) -> &str {
    match tier.unwrap_or("standard") {
        "default" | "auto" => "standard",
        value => value,
    }
}

fn text_model_rates(
    provider: Provider,
    model: &str,
    tier: Option<&str>,
    input: u64,
    period: PricingPeriod,
) -> Option<(Provider, TokenRates)> {
    let tier = normalize_standard_tier(tier);
    if provider == Provider::OpenCode {
        return opencode::rates(model, tier, input, period).map(|rates| (provider, rates));
    }
    if provider == Provider::Anthropic {
        let model = anthropic_default_label_inner(model).unwrap_or(model);
        let model = normalize_model_id(model);
        return anthropic::rates(&model, tier, input).map(|rates| (provider, rates));
    }
    if !matches!(provider, Provider::Antigravity | Provider::Google) {
        // Never infer speculative pricing for unknown upstream providers.
        return None;
    }
    // Historical agy selections sometimes stored the CLI's entire ID and label column.
    model.split('\t').find_map(|choice| {
        let id = normalize_model_id(choice);
        let mut candidates = vec![id.as_str()];
        if let Some((base, _)) = crate::harness_catalog::antigravity::split_effort_suffix(&id)
            .filter(|(_, effort)| provider == Provider::Antigravity || *effort != "Thinking")
            && base != id.as_str()
        {
            candidates.push(base);
        }
        candidates.into_iter().find_map(|candidate| {
            if provider == Provider::Antigravity && candidate.starts_with("claude-") {
                return anthropic::rates(candidate, tier, input)
                    .map(|rates| (Provider::Anthropic, rates));
            }
            if provider == Provider::Antigravity && !candidate.starts_with("gemini-") {
                return None;
            }
            let lookup_id = if provider == Provider::Antigravity && candidate == "gemini-3.1-pro" {
                "gemini-3.1-pro-preview"
            } else {
                candidate
            };
            google::rates(lookup_id, tier, input, period).map(|rates| (Provider::Google, rates))
        })
    })
}

fn anthropic_default_label_inner(model: &str) -> Option<&str> {
    let trimmed = model.trim();
    let open = trimmed.find('(')?;
    let close = trimmed.rfind(')')?;
    if close != trimmed.len() - 1 || close <= open {
        return None;
    }
    if !trimmed[..open].trim().eq_ignore_ascii_case("default") {
        return None;
    }
    let inner = trimmed[open + 1..close].trim();
    (!inner.is_empty()).then_some(inner)
}

fn normalize_model_id(value: &str) -> String {
    let mut value = value.trim().to_ascii_lowercase().replace('_', "-");
    if let Some((_, suffix)) = value.rsplit_once('/') {
        value = suffix.to_owned();
    }
    let mut normalized = String::with_capacity(value.len());
    let mut last_was_dash = false;
    for ch in value.chars() {
        let mapped = if ch.is_ascii_alphanumeric() || ch == '.' {
            Some(ch)
        } else if ch.is_whitespace() || matches!(ch, '-' | ':' | '(' | ')' | '[' | ']') {
            Some('-')
        } else {
            None
        };
        match mapped {
            Some('-') if !last_was_dash => {
                normalized.push('-');
                last_was_dash = true;
            }
            Some('-') => {}
            Some(ch) => {
                normalized.push(ch);
                last_was_dash = false;
            }
            None => {}
        }
    }
    normalized.trim_matches('-').to_owned()
}

fn per_million_cost(tokens: u64, rate: f64) -> f64 {
    tokens as f64 * rate / 1_000_000.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::artifacts::{HarnessInvocationStatus, StepHarnessInvocationSummary, StepStatus};
    use crate::workflows::types::{HarnessRole, StepMode};
    use camino::Utf8PathBuf;
    use time::OffsetDateTime;

    #[test]
    fn copilot_separates_reported_charges_and_only_estimates_exact_vendor_ids() {
        let mut record = RequestUsageRecord {
            provider: Some("copilot".into()),
            model_id: Some("gpt-5.4-mini".into()),
            input_tokens: 1000,
            output_tokens: 100,
            cache_write_input_tokens: Some(0),
            reported_turn_usd: Some(1.into()),
            copilot_nano_aiu: Some(250_000_000),
            copilot_premium_requests: Some(2.into()),
            ..Default::default()
        };
        let price = |request: &RequestUsageRecord| {
            estimate_cost_result(
                request.usage(),
                std::slice::from_ref(request),
                Provider::Copilot,
                None,
                None,
                PricingPeriod::Verified,
            )
            .unwrap()
        };
        let cost = price(&record);
        assert_eq!(cost.spend_amount(), Some(1.0));
        assert_eq!(cost.copilot.estimate, None);
        assert_eq!(
            cost.text().unwrap(),
            "charged $1.0000 · 0.25 AI credits · 2 premium requests"
        );
        record.copilot_provenance = Some("acp/assistant.usage".into());
        let cost = price(&record);
        assert!(cost.copilot.estimate.is_some_and(|value| value > 0.0));
        assert_eq!(cost.amount(), Some(1.0));
        record.reported_turn_usd = None;
        for id in [
            "custom/gpt-5.4-mini",
            "gpt-5.4-mini-2099-01-02",
            "GPT-5.4-mini",
        ] {
            record.model_id = Some(id.into());
            let cost = price(&record);
            assert_eq!(cost.amount(), None, "{id}");
            assert_eq!(cost.text().unwrap(), "0.25 AI credits · 2 premium requests");
        }
    }

    fn step(
        harness: Option<HarnessKind>,
        actual_provider: Option<&str>,
        actual_model: Option<&str>,
        requested_model: Option<&str>,
        usage: StepUsageMetrics,
    ) -> StepTaskMetadata {
        let invocation = harness.map(|harness| StepHarnessInvocationSummary {
            step_id: "plan".to_owned(),
            invocation_index: 1,
            attempt: 1,
            harness,
            role: Some(HarnessRole::WorkflowPlan),
            mode: StepMode::ReadOnly,
            status: HarnessInvocationStatus::Completed,
            requested_model: requested_model.map(str::to_owned),
            requested_effort: None,
            requested_service_tier: None,
            actual_model: actual_model.map(str::to_owned),
            actual_effort: None,
            actual_service_tier: None,
            actual_provider: actual_provider.map(str::to_owned),
            actual_thread_id: None,
            actual_turn_id: None,
            actual_codex_process_key: None,
            actual_codex_process_cwd: None,
            actual_codex_process_pid: None,
            actual_codex_pool_instance_id: None,
            started_at: OffsetDateTime::UNIX_EPOCH,
            completed_at: Some(OffsetDateTime::UNIX_EPOCH),
            usage,
            request_usage: Vec::new(),
        });
        StepTaskMetadata {
            id: "plan".to_owned(),
            harness,
            mode: StepMode::ReadOnly,
            status: StepStatus::Completed,
            attempts: 1,
            worktree: None,
            artifact: None,
            patch: None,
            pending_question: None,
            auxiliary_artifacts: Vec::new(),
            warnings: Vec::new(),
            latest_harness_invocation: invocation,
            usage,
            request_usage: Vec::new(),
            eta_threshold_reached: false,
            explanation_usage: Vec::new(),
            retry_state: Default::default(),
            error: None,
            accumulated_elapsed_ms: 0,
            started_at: Some(OffsetDateTime::UNIX_EPOCH),
            completed_at: Some(OffsetDateTime::UNIX_EPOCH),
        }
    }

    #[test]
    fn explanation_price_keeps_missing_parent_partial() {
        let record = super::super::explain::sample_usage(1, OffsetDateTime::UNIX_EPOCH);
        let period = PricingPeriod::Verified;
        let cost = explanation_cost(&record, period).unwrap();
        let price = cost.amount().unwrap();
        let records = &[record];
        let partial = with_explanations(None, records, period).unwrap();
        assert!(partial.is_partial());
        assert_eq!(partial.amount(), Some(price));
        let complete = with_explanations(Some(cost), records, period).unwrap();
        assert!(!complete.is_partial());
        assert_eq!(complete.amount(), Some(2.0 * price));
        assert!(with_explanations(None, &[], period).is_none());
    }

    fn assert_cost(actual: Option<f64>, expected: f64) {
        let actual = actual.expect("expected cost estimate");
        assert!(
            (actual - expected).abs() < 0.000_001,
            "expected {expected}, got {actual}"
        );
    }

    #[test]
    fn price_boundaries_are_provider_specific_at_the_effective_instant() {
        use time::macros::datetime;
        for (model, provider, at, before, after) in [
            (
                "gemini-3.7-flash",
                Provider::Google,
                datetime!(2027-01-01 0:00 UTC),
                Some(0.75),
                Some(1.5),
            ),
            (
                "gpt-6-rosalind",
                Provider::OpenAi,
                datetime!(2027-01-01 8:00 UTC),
                Some(10.),
                None,
            ),
            (
                "ft:gpt-4o-2024-08-06:org:example",
                Provider::OpenAi,
                datetime!(2027-01-14 0:00 UTC),
                Some(3.75),
                None,
            ),
            (
                "gpt-audio",
                Provider::OpenAi,
                datetime!(2027-01-20 0:00 UTC),
                Some(2.5),
                None,
            ),
            (
                "gpt-5.5-cyber-preview",
                Provider::OpenAi,
                datetime!(2027-02-01 0:00 UTC),
                Some(12.5),
                None,
            ),
            (
                "gpt-5.3-codex",
                Provider::OpenAi,
                datetime!(2027-04-01 0:00 UTC),
                Some(1.75),
                None,
            ),
            (
                "opencode/gemini-3.8-flash",
                Provider::OpenCode,
                datetime!(2027-01-01 0:00 UTC),
                Some(0.75),
                Some(1.5),
            ),
        ] {
            let request = request_usage(model, "standard", 100_000, 0, Some(0), 0);
            for (date, rate) in [(at - time::Duration::NANOSECOND, before), (at, after)] {
                let result =
                    estimate_request_cost(&request, provider, None, None, PricingPeriod::at(date));
                assert_eq!(
                    result.amount(),
                    rate.map(|price| price / 10.),
                    "{model} at {date}"
                );
            }
        }
    }

    #[test]
    fn reads_writes_thresholds_and_provider_identity_apply_to_each_request() {
        let estimate = |r: &RequestUsageRecord, provider| {
            estimate_request_cost(r, provider, None, None, PricingPeriod::Verified)
        };
        let mut r = request_usage(
            "claude-sonnet-5-5",
            "standard",
            1_000_000,
            0,
            Some(600_000),
            0,
        );
        r.cache_write_5m_tokens = Some(400_000);
        r.cache_write_1h_tokens = Some(200_000);
        r.provider = Some("anthropic".into());
        assert_cost(estimate(&r, Provider::OpenAi).amount(), 2.6);
        r.model = Some("claude-opus-4-1-20250805".into());
        assert_eq!(estimate(&r, Provider::OpenAi).amount(), None);
        for (model, provider, threshold, short, long) in [
            ("claude-haiku-5-5", Provider::Anthropic, 100_000, 0.1, 0.5),
            ("gemini-3.1-pro-preview", Provider::Google, 200_000, 2., 4.),
        ] {
            for (input, price) in [(threshold, short), (threshold + 1, long)] {
                let r = request_usage(model, "standard", input, 0, Some(0), 0);
                assert_cost(
                    estimate(&r, provider).amount(),
                    per_million_cost(input, price),
                );
            }
        }
        let mut r = request_usage("gemini-4-carbon", "standard", 10_000, 0, Some(0), 0);
        assert_eq!(
            estimate(&r, Provider::Antigravity).text().as_deref(),
            Some("~$0.04")
        );
        r.provider = Some("google".into());
        assert_eq!(
            estimate(&r, Provider::Antigravity).text().as_deref(),
            Some("$0.04")
        );
        r.cache_write_input_tokens = Some(1);
        assert_eq!(estimate(&r, Provider::Google).amount(), None);
        r.provider = Some("vertex".into());
        assert_eq!(estimate(&r, Provider::Antigravity).amount(), None);
    }

    #[test]
    fn live_acp_prices_only_missing_counts_and_reconciles_the_whole_charge() {
        use crate::acp::live_usage::{LiveSegment, LiveUsage};
        let mut segment = LiveSegment {
            model: Some("Gemini 4 Neon".into()),
            input_chars: 159_997,
            output_chars: 39_999,
            ..Default::default()
        };
        let price = |segment: &LiveSegment, reported_usd| {
            estimate_live_acp_cost(
                &LiveUsage {
                    prompts: [(1, vec![segment.clone()])].into(),
                    reported_usd,
                    ..Default::default()
                },
                PricingPeriod::Verified,
            )
        };
        assert_eq!(price(&segment, Some(0.0)).text().as_deref(), Some("≈$0.27"));
        segment.input_tokens = Some(0);
        assert_cost(price(&segment, None).amount(), 0.15);
        segment.input_tokens = None;
        segment.output_tokens = Some(0);
        assert_eq!(price(&segment, None).text().as_deref(), Some("≈$0.12"));
        segment.cached_input_tokens = 20_000;
        assert_cost(price(&segment, None).amount(), 0.123);
        segment.cache_write_input_tokens = Some(10_000);
        let partial = price(&segment, None);
        assert_cost(partial.amount(), 0.123);
        assert_eq!(partial.text().as_deref(), Some("≈$0.12+"));
        assert_eq!(
            price(&segment, Some(0.02)).text().as_deref(),
            Some("$0.02+")
        );
        segment.input_tokens = Some(40_000);
        segment.cache_write_input_tokens = Some(0);
        assert_eq!(
            price(&segment, Some(0.02)).text().as_deref(),
            Some("~$0.12")
        );
        segment.input_tokens = Some(0);
        segment.cached_input_tokens = 0;
        assert_eq!(
            price(&segment, Some(0.02)).text().as_deref(),
            Some("~$0.00")
        );
        segment.model = Some("Orchestrator".into());
        segment.input_tokens = None;
        assert_eq!(price(&segment, Some(0.0)).amount(), None);
        assert_eq!(
            price(&segment, Some(0.04)).text().as_deref(),
            Some("$0.04+")
        );
        segment.model_id = Some("gemini-4-neon".into());
        segment.input_chars = 1;
        assert_eq!(price(&segment, None).text().as_deref(), Some("≈<$0.01"));
    }

    #[test]
    fn live_acp_cumulative_reports_cover_earlier_text_but_not_later_models() {
        use crate::acp::live_usage::{LiveSegment, LiveUsage};
        let first = LiveSegment {
            model: Some("gemini-4-neon".into()),
            input_chars: 160_000,
            output_chars: 40_000,
            ..Default::default()
        };
        let next = LiveSegment {
            model: Some("gemini-4-argon".into()),
            output_chars: 40_000,
            ..Default::default()
        };
        let mut snapshot = LiveUsage {
            prompts: [(1, vec![first, next])].into(),
            ..Default::default()
        };
        let price = |snapshot: &LiveUsage| {
            estimate_live_acp_cost(snapshot, PricingPeriod::Verified)
                .text()
                .unwrap()
        };
        assert_eq!(price(&snapshot), "\u{2248}$0.47");
        snapshot.prompts.get_mut(&1).unwrap()[1].input_tokens = Some(0);
        assert_eq!(price(&snapshot), "\u{2248}$0.35");
        snapshot.prompts.get_mut(&1).unwrap()[1].output_tokens = Some(10_000);
        snapshot.reported_usd = Some(0.02);
        assert_eq!(price(&snapshot), "~$0.20");

        snapshot.reported_usd = None;
        let parts = snapshot.prompts.get_mut(&1).unwrap();
        parts[0].input_tokens = Some(0);
        parts[0].output_tokens = Some(0);
        parts[1].input_tokens = None;
        parts[1].output_tokens = None;
        assert_eq!(price(&snapshot), "\u{2248}$0.20");
    }

    #[test]
    fn live_acp_charge_covers_multiple_prompts_and_models_once() {
        use crate::acp::live_usage::{LiveSegment, LiveUsage};
        let reported = LiveSegment {
            model: Some("Gemini 4 Neon".into()),
            input_tokens: Some(40_000),
            output_tokens: Some(0),
            ..Default::default()
        };
        let estimated = LiveSegment {
            model: Some("gemini-4-argon".into()),
            output_chars: 40_000,
            ..Default::default()
        };
        let unknown = LiveSegment {
            model: Some("unknown".into()),
            input_chars: 4,
            ..Default::default()
        };
        let mut snapshot = LiveUsage {
            prompts: [(3, vec![reported, estimated]), (5, vec![unknown])].into(),
            ..Default::default()
        };
        let price = |snapshot: &LiveUsage| {
            estimate_live_acp_cost(snapshot, PricingPeriod::Verified)
                .text()
                .unwrap()
        };
        assert_eq!(price(&snapshot), "\u{2248}$0.32+");
        snapshot.reported_usd = Some(0.01);
        assert_eq!(price(&snapshot), "$0.01+");
    }

    #[test]
    fn acp_catalog_prices_aggregates_and_saved_requested_models() {
        let usage = StepUsageMetrics {
            tokens_read: 300_000,
            ..Default::default()
        };
        for (model, expected) in [
            ("Gemini 3.1 Pro (High)", "~$0.60"),
            ("gemini-3.1-pro-high", "~$0.60"),
            ("Claude Sonnet 4.6 (Thinking)", "~$0.90"),
            ("claude-sonnet-4-6-thinking", "~$0.90"),
        ] {
            let mut step = step(
                Some(HarnessKind::Antigravity),
                None,
                None,
                Some(model),
                usage,
            );
            step.latest_harness_invocation
                .as_mut()
                .unwrap()
                .actual_thread_id = Some("saved".into());
            let cost = estimate_step_cost_result_at(&step, PricingPeriod::Verified).unwrap();
            assert_eq!(cost.text().as_deref(), Some(expected), "{model}");
            assert!(
                cost.incomplete_reasons
                    .iter()
                    .any(|r| r == "requested_model_assumed")
            );
            step.latest_harness_invocation
                .as_mut()
                .unwrap()
                .actual_model = Some("Orchestrator (Neon)".into());
            assert_eq!(estimate_step_cost_text(&step), None);
        }
    }

    #[test]
    fn acp_full_reported_charge_replaces_only_its_own_partial_turn() {
        let record = |model: &str, id: &str, input: u64| RequestUsageRecord {
            provider: Some("antigravity".into()),
            thread_id: Some("session".into()),
            turn_id: Some(id.into()),
            model: Some(model.into()),
            input_tokens: input,
            cache_write_input_tokens: Some(0),
            incomplete_reasons: vec!["request_boundaries_unknown".into()],
            ..Default::default()
        };
        let price = |records: &[RequestUsageRecord]| {
            estimate_cost_result(
                aggregate_request_usage(records),
                records,
                Provider::Antigravity,
                None,
                None,
                PricingPeriod::Verified,
            )
            .unwrap()
        };
        let mut records = vec![
            record("Gemini 4 Neon (High)", "a", 40_000),
            record("gpt-oss-120b-medium", "a", 400),
        ];
        assert_eq!(price(&records).text().as_deref(), Some("~$0.12+"));
        records[0].model_id = Some("gemini-4-neon-high".into());
        records[0].model = Some("Neon".into());
        assert_eq!(price(&records).text().as_deref(), Some("~$0.12+"));
        records[0].reported_turn_usd = serde_json::Number::from_f64(0.20);
        let reported = price(&records);
        assert_eq!(reported.text().as_deref(), Some("$0.20"));
        records.push(record("gemini-4-neon-high", "retry", 40_000));
        assert_eq!(price(&records).text().as_deref(), Some("~$0.32"));
        records[1].model = Some("gemini-4-neon-high".into());
        assert_eq!(price(&records[..2]).text().as_deref(), Some("~$0.12"));
        records[1].input_tokens = 0;
        assert_eq!(price(&records[..2]).text().as_deref(), Some("~$0.12"));

        let mut usd_only = record("Orchestrator (Carbon)", "b", 0);
        usd_only
            .incomplete_reasons
            .push("input_tokens_missing".into());
        usd_only
            .incomplete_reasons
            .push("output_tokens_missing".into());
        assert_eq!(price(std::slice::from_ref(&usd_only)).text(), None);
        usd_only.model = Some("gemini-4-neon".into());
        usd_only.reported_turn_usd = serde_json::Number::from_f64(0.20);
        assert_eq!(
            price(std::slice::from_ref(&usd_only)).text().as_deref(),
            Some("$0.20")
        );
        usd_only.reported_turn_usd = Some(0.into());
        assert_eq!(price(&[usd_only]).text().as_deref(), Some("$0.00"));
    }

    #[test]
    fn current_openai_models_use_verified_rates() {
        const CASES: &[(&str, TokenRates)] = &[
            (
                "gpt-6-astra",
                TokenRates::with_cache_writes(10.00, 1.00, 12.50, 25.00, 50.00),
            ),
            (
                "gpt-5.6-terra",
                TokenRates::with_cache_writes(2.00, 0.20, 2.50, 5.00, 12.00),
            ),
            (
                "gpt-5.6-luna",
                TokenRates::with_cache_writes(0.20, 0.02, 0.25, 0.50, 1.20),
            ),
        ];
        let uncached_input = StepUsageMetrics {
            tokens_read: 100_000,
            ..StepUsageMetrics::default()
        };
        let cached_input = StepUsageMetrics {
            tokens_read: 100_000,
            tokens_cached: 100_000,
            ..StepUsageMetrics::default()
        };
        let output = StepUsageMetrics {
            tokens_written: 100_000,
            ..StepUsageMetrics::default()
        };

        for &(model, rates) in CASES {
            let dated_model = format!("{model}-2026-07-10");
            assert_cost(
                estimate_usage_cost_usd(uncached_input, Provider::OpenAi, model),
                rates.input_per_million / 10.0,
            );
            assert_cost(
                estimate_usage_cost_usd(cached_input, Provider::OpenAi, model),
                rates.cached_input_per_million.expect("cached input rate") / 10.0,
            );
            assert_cost(
                estimate_usage_cost_usd(output, Provider::OpenAi, model),
                rates.output_per_million / 10.0,
            );
            let cache_write = StepUsageMetrics {
                tokens_read: 100_000,
                tokens_cache_written: 100_000,
                ..StepUsageMetrics::default()
            };
            assert_cost(
                estimate_usage_cost_usd(cache_write, Provider::OpenAi, model),
                rates
                    .cache_write_input_per_million
                    .expect("cache-write rate")
                    / 10.0,
            );
            assert_cost(
                estimate_usage_cost_usd(uncached_input, Provider::OpenAi, dated_model.as_str()),
                rates.input_per_million / 10.0,
            );
        }
    }

    #[test]
    fn cached_tokens_use_cached_input_rate_without_double_counting() {
        let usage = StepUsageMetrics {
            tokens_read: 100_000,
            tokens_cached: 25_000,
            tokens_written: 10_000,
            ..StepUsageMetrics::default()
        };
        let step = step(
            Some(HarnessKind::FakeCodex),
            None,
            Some("gpt-5.5"),
            None,
            usage,
        );

        assert_cost(estimate_step_cost_usd(&step), 0.6875);
    }

    #[test]
    fn sonnet_alias_uses_current_cache_read_price() {
        let usage = StepUsageMetrics {
            tokens_read: 1_000_000,
            tokens_cached: 1_000_000,
            ..StepUsageMetrics::default()
        };
        assert_cost(
            estimate_usage_cost_usd(usage, Provider::Anthropic, "sonnet"),
            0.10,
        );
    }

    #[test]
    fn missing_cached_input_price_returns_no_estimate_for_cached_usage() {
        let usage = StepUsageMetrics {
            tokens_read: 1_000_000,
            tokens_cached: 100_000,
            ..StepUsageMetrics::default()
        };
        let step = step(
            Some(HarnessKind::Codex),
            Some("openai"),
            Some("gpt-5.5-pro"),
            None,
            usage,
        );

        assert_eq!(estimate_step_cost_usd(&step), None);
    }

    #[test]
    fn unknown_models_providers_and_empty_usage_return_no_estimate() {
        let usage = StepUsageMetrics {
            tokens_read: 10_000,
            ..StepUsageMetrics::default()
        };
        let unknown_model = step(
            Some(HarnessKind::Codex),
            Some("openai"),
            Some("unknown-model"),
            None,
            usage,
        );
        let unknown_provider = step(
            Some(HarnessKind::Codex),
            Some("unknown-provider"),
            Some("gpt-5.5"),
            None,
            usage,
        );
        let empty_usage = step(
            Some(HarnessKind::Codex),
            Some("openai"),
            Some("gpt-5.5"),
            None,
            StepUsageMetrics::default(),
        );

        assert_eq!(estimate_step_cost_usd(&unknown_model), None);
        assert_eq!(estimate_step_cost_usd(&unknown_provider), None);
        assert_eq!(estimate_step_cost_usd(&empty_usage), None);
    }

    #[test]
    fn latest_invocation_prices_tool_step_without_step_harness() {
        let usage = StepUsageMetrics {
            tokens_read: 1_000_000,
            ..StepUsageMetrics::default()
        };
        let mut step = step(None, None, Some("gpt-5.3-codex"), None, usage);
        step.latest_harness_invocation = Some(StepHarnessInvocationSummary {
            step_id: "git".to_owned(),
            invocation_index: 1,
            attempt: 1,
            harness: HarnessKind::FakeCodex,
            role: Some(HarnessRole::Git),
            mode: StepMode::ReadOnly,
            status: HarnessInvocationStatus::Completed,
            requested_model: Some("gpt-5.3-codex".to_owned()),
            requested_effort: None,
            requested_service_tier: None,
            actual_model: Some("gpt-5.3-codex".to_owned()),
            actual_effort: None,
            actual_service_tier: None,
            actual_provider: None,
            actual_thread_id: None,
            actual_turn_id: None,
            actual_codex_process_key: None,
            actual_codex_process_cwd: None,
            actual_codex_process_pid: None,
            actual_codex_pool_instance_id: None,
            started_at: OffsetDateTime::UNIX_EPOCH,
            completed_at: Some(OffsetDateTime::UNIX_EPOCH),
            usage,
            request_usage: Vec::new(),
        });

        assert_cost(estimate_step_cost_usd(&step), 1.75);
    }

    #[test]
    fn aggregate_fallback_uses_short_context_rates_when_request_boundaries_are_unknown() {
        let usage = StepUsageMetrics {
            tokens_read: 273_000,
            ..StepUsageMetrics::default()
        };
        let step = step(
            Some(HarnessKind::Codex),
            Some("openai"),
            Some("gpt-5.5"),
            None,
            usage,
        );

        assert_cost(estimate_step_cost_usd(&step), 1.365);
    }

    #[test]
    fn anthropic_fallback_aliases_do_not_shadow_versioned_model_ids() {
        let usage = StepUsageMetrics {
            tokens_read: 1_000_000,
            ..StepUsageMetrics::default()
        };
        assert_eq!(
            estimate_usage_cost_usd(usage, Provider::Anthropic, "opus-4.1"),
            None
        );
    }

    #[test]
    fn actual_model_is_matched_before_requested_model() {
        let usage = StepUsageMetrics {
            tokens_read: 1_000_000,
            ..StepUsageMetrics::default()
        };
        let step = step(
            Some(HarnessKind::Codex),
            Some("openai"),
            Some("gpt-5.4-nano"),
            Some("gpt-5.5"),
            usage,
        );

        assert_cost(estimate_step_cost_usd(&step), 0.20);
    }

    #[test]
    fn observed_unknown_model_is_not_replaced_by_requested_model() {
        let usage = StepUsageMetrics {
            tokens_read: 1_000_000,
            ..StepUsageMetrics::default()
        };
        let step = step(
            Some(HarnessKind::Codex),
            Some("openai"),
            Some("future-model"),
            Some("gpt-5.4-nano"),
            usage,
        );

        assert_eq!(estimate_step_cost_usd(&step), None);
    }

    #[test]
    fn unsupported_billing_provider_keeps_tokens_unpriced() {
        let usage = StepUsageMetrics {
            tokens_read: 1_000_000,
            ..StepUsageMetrics::default()
        };
        for (provider, model) in [
            ("opencode", "gpt-5.2"),
            ("fake_claude", "claude-sonnet-5-5"),
        ] {
            let step = step(
                Some(HarnessKind::Codex),
                Some(provider),
                Some(model),
                None,
                usage,
            );
            assert_eq!(step_token_usage(&step), Some(usage), "{provider}");
            assert_eq!(estimate_step_cost_usd(&step), None, "{provider}");
        }
    }

    #[test]
    fn gpt_54_mini_standard_rate() {
        let usage = StepUsageMetrics {
            tokens_read: 1_000_000,
            ..StepUsageMetrics::default()
        };

        assert_cost(
            estimate_usage_cost_usd(usage, Provider::OpenAi, "gpt-5.4-mini"),
            0.75,
        );
    }

    #[test]
    fn anthropic_sonnet_standard_rate() {
        let usage = StepUsageMetrics {
            tokens_read: 1_000_000,
            ..StepUsageMetrics::default()
        };

        assert_cost(
            estimate_usage_cost_usd(usage, Provider::Anthropic, "claude-sonnet-4.6"),
            3.00,
        );
    }

    #[test]
    fn unpriced_pro_cache_reads_yield_unknown_cost() {
        let usage = StepUsageMetrics {
            tokens_read: 1_000_000,
            tokens_cached: 100_000,
            ..StepUsageMetrics::default()
        };

        assert_eq!(
            estimate_usage_cost_usd(usage, Provider::OpenAi, "gpt-5.5-pro"),
            None
        );
    }

    fn request_usage(
        model: &str,
        service_tier: &str,
        input_tokens: u64,
        cached_input_tokens: u64,
        cache_write_input_tokens: Option<u64>,
        output_tokens: u64,
    ) -> RequestUsageRecord {
        RequestUsageRecord {
            thread_id: Some("thread-1".to_owned()),
            turn_id: Some("turn-1".to_owned()),
            input_tokens,
            output_tokens,
            cached_input_tokens,
            cache_write_input_tokens,
            model: Some(model.to_owned()),
            service_tier: Some(service_tier.to_owned()),
            ..RequestUsageRecord::default()
        }
    }

    fn interactive_result(records: &[RequestUsageRecord]) -> UsageCostResult {
        let mut usage = StepUsageMetrics::default();
        for record in records {
            usage.saturating_add_assign(record.usage());
        }
        estimate_codex_interactive_cost_result(None, None, None, usage, records)
            .expect("cost result")
    }

    #[test]
    fn astra_prices_ordinary_cached_cache_write_and_output_tokens_once() {
        let result = interactive_result(&[request_usage(
            "gpt-6-astra",
            "standard",
            200_000,
            40_000,
            Some(20_000),
            10_000,
        )]);

        assert_cost(result.amount(), 2.19);
        assert_eq!(
            result.incomplete_reasons,
            ["cache_write_retention_assumed_30m"]
        );
    }

    #[test]
    fn gpt_63_astra_prices_each_token_category_at_the_context_boundary() {
        for (tier, input, [ordinary, read, write_30m, write_12h, output]) in [
            ("standard", 272_000, [8.0, 0.4, 10.0, 20.0, 40.0]),
            ("standard", 272_001, [16.0, 0.8, 20.0, 40.0, 60.0]),
            ("fast", 272_000, [16.0, 0.8, 20.0, 40.0, 80.0]),
            ("fast", 272_001, [32.0, 1.6, 40.0, 80.0, 120.0]),
            ("batch", 272_000, [4.0, 0.2, 5.0, 10.0, 20.0]),
            ("batch", 272_001, [8.0, 0.4, 10.0, 20.0, 30.0]),
        ] {
            for (cached, short, long, rate) in [
                (0, 0, 0, ordinary),
                (input, 0, 0, read),
                (0, input, 0, write_30m),
                (0, 0, input, write_12h),
            ] {
                let request = RequestUsageRecord {
                    cache_write_30m_tokens: Some(short),
                    cache_write_12h_tokens: Some(long),
                    ..request_usage("gpt-6.3-astra", tier, input, cached, Some(short + long), 0)
                };
                let result = interactive_result(&[request]);
                assert_cost(result.amount(), per_million_cost(input, rate));
                assert!(!result.is_incomplete());
            }
            let request = request_usage("gpt-6.3-astra", tier, input, 0, Some(0), 10_000);
            assert_cost(
                interactive_result(&[request]).amount(),
                per_million_cost(input, ordinary) + output / 100.0,
            );
        }
    }

    #[test]
    fn current_openai_long_context_threshold_is_strictly_greater_than_272k() {
        let at_boundary = interactive_result(&[request_usage(
            "openai/gpt-6-astra",
            "default",
            272_000,
            0,
            Some(0),
            0,
        )]);
        let over_boundary = interactive_result(&[request_usage(
            "gpt_6_astra-2026-09-01",
            "standard",
            272_001,
            0,
            Some(0),
            0,
        )]);

        assert_cost(at_boundary.amount(), 2.72);
        assert_cost(over_boundary.amount(), 5.440_02);
    }

    #[test]
    fn fast_priority_and_flex_adjust_current_openai_request_rates() {
        for (tier, expected) in [
            ("fast", 2.0),
            ("priority", 2.0),
            ("flex", 0.5),
            ("standard", 1.0),
        ] {
            let result =
                interactive_result(&[request_usage("gpt-6-astra", tier, 100_000, 0, Some(0), 0)]);
            assert_cost(result.amount(), expected);
        }
    }

    #[test]
    fn separate_short_requests_do_not_trigger_long_context_pricing_when_combined() {
        let records = [
            request_usage("gpt-6-astra", "standard", 150_000, 0, Some(0), 0),
            RequestUsageRecord {
                turn_id: Some("turn-2".to_owned()),
                ..request_usage("gpt-6-astra", "standard", 150_000, 0, Some(0), 0)
            },
        ];

        assert_cost(interactive_result(&records).amount(), 3.0);
    }

    #[test]
    fn missing_request_boundaries_use_labeled_short_context_fallback() {
        let usage = StepUsageMetrics {
            tokens_read: 300_000,
            ..StepUsageMetrics::default()
        };
        let result =
            estimate_codex_interactive_cost_result(Some("gpt-6-astra"), None, None, usage, &[])
                .expect("fallback result");

        assert_cost(result.amount(), 3.0);
        assert!(result.is_incomplete());
        assert_eq!(result.text().as_deref(), Some("~$3.00"));
        assert!(
            result
                .incomplete_reasons
                .contains(&"request_boundaries_unknown".to_owned())
        );
    }

    #[test]
    fn aggregate_fallback_prices_observed_cache_write_tokens() {
        let usage = StepUsageMetrics {
            tokens_read: 100_000,
            tokens_cache_written: 20_000,
            ..StepUsageMetrics::default()
        };
        let result = estimate_codex_interactive_cost_result(
            Some("gpt-6-astra"),
            Some("standard"),
            None,
            usage,
            &[],
        )
        .expect("fallback result");

        assert_cost(result.amount(), 1.05);
        assert!(result.is_incomplete());
        assert!(
            !result
                .incomplete_reasons
                .contains(&"cache_write_tokens_missing".to_owned())
        );
    }

    #[test]
    fn request_records_do_not_hide_unrecorded_aggregate_usage() {
        let usage = StepUsageMetrics {
            tokens_read: 200_000,
            ..StepUsageMetrics::default()
        };
        let records = [request_usage(
            "gpt-6-astra",
            "standard",
            100_000,
            0,
            Some(0),
            0,
        )];
        let result = estimate_codex_interactive_cost_result(
            Some("gpt-6-astra"),
            Some("standard"),
            None,
            usage,
            &records,
        )
        .expect("mixed-history result");

        assert_cost(result.amount(), 2.0);
        assert!(result.is_incomplete());
        assert!(
            result
                .incomplete_reasons
                .contains(&"request_boundaries_unknown".to_owned())
        );
    }

    #[test]
    fn request_records_are_priceable_when_aggregate_usage_is_missing() {
        let records = [request_usage(
            "gpt-6-astra",
            "standard",
            100_000,
            0,
            Some(0),
            0,
        )];
        let result = estimate_codex_interactive_cost_result(
            None,
            None,
            None,
            StepUsageMetrics::default(),
            &records,
        )
        .expect("request-only result");

        assert_cost(result.amount(), 1.0);
        assert!(!result.is_incomplete());
    }

    #[test]
    fn mixed_known_and_unknown_models_return_a_partial_total() {
        let records = [
            request_usage("gpt-6-astra", "standard", 100_000, 0, Some(0), 0),
            request_usage("future-model", "future-tier", 50_000, 0, Some(0), 0),
        ];
        let result = interactive_result(&records);

        assert_cost(result.amount(), 1.0);
        assert!(result.is_partial());
        assert_eq!(result.unpriced_usage.tokens_read, 50_000);
        assert_eq!(result.text().as_deref(), Some("$1.00+"));
    }

    #[test]
    fn observed_unknown_model_does_not_use_requested_model_price() {
        let usage = StepUsageMetrics {
            tokens_read: 100_000,
            ..StepUsageMetrics::default()
        };
        let records = [request_usage(
            "future-model",
            "standard",
            100_000,
            0,
            Some(0),
            0,
        )];
        let result = estimate_codex_interactive_cost_result(
            Some("gpt-6-astra"),
            None,
            None,
            usage,
            &records,
        )
        .expect("cost result");

        assert_eq!(result.amount(), None);
        assert_eq!(result.unpriced_usage.tokens_read, 100_000);
    }

    #[test]
    fn workflow_and_interactive_surfaces_agree_for_equivalent_requests() {
        use crate::tui::{InteractiveHarness, InteractiveSessionRecord};

        for (model, expected) in [("gpt-6-astra", 2.19), ("gpt-6.3-astra", 1.736)] {
            let request = request_usage(model, "fast", 100_000, 20_000, Some(10_000), 5_000);
            let usage = request.usage();
            let mut workflow_step = step(
                Some(HarnessKind::Codex),
                Some("openai"),
                Some(model),
                Some(model),
                usage,
            );
            workflow_step.request_usage = vec![request.clone()];
            let mut session = InteractiveSessionRecord::new(
                InteractiveHarness::Codex,
                "test".into(),
                ".".into(),
                None,
                Vec::new(),
                Vec::new(),
                1,
            );
            let turn = session.push_running_turn(Some(model.into()), Some("fast".into()));
            session.update_turn_usage(Some(turn), usage, vec![request]);
            let period = PricingPeriod::Verified;
            let interactive = estimate_interactive_turn_cost(&session, &session.turns[0], period)
                .expect("interactive cost");
            let workflow =
                estimate_step_cost_result_at(&workflow_step, period).expect("workflow cost");

            assert_cost(workflow.amount(), expected);
            assert_eq!(workflow, interactive);
        }
    }

    #[test]
    fn only_served_snapshots_and_fine_tuned_bases_are_priced() {
        for (model, input_price, approximate) in [
            ("gpt-6.3-astra-2026-12-12", 8.0, true),
            ("gpt-4o-2024-08-06", 2.5, false),
            ("gpt-4o-2024-11-20", 2.5, false),
            ("gpt-4o-2027-03-02", 2.5, true),
            ("gpt-rosalind-discovery", 5.0, false),
            ("ft:gpt-4o-2024-08-06:org:custom:id", 3.75, false),
        ] {
            let result =
                interactive_result(&[request_usage(model, "standard", 100_000, 0, Some(0), 0)]);
            assert_cost(result.amount(), input_price / 10.0);
            assert_eq!(result.is_incomplete(), approximate, "{model}");
        }
        for id in [
            "gpt-audio-mini-2025-10-06",
            "gpt-realtime-mini-2025-10-06",
            "openai/gpt-4o-2024-05-13",
            "gpt-5.1-codex-max",
            "text-davinci-003",
            "gpt-3.5-turbo-0613",
            "gpt-4-32k-0613",
            "o4-mini-deep-research-2025-06-26",
            "ada:ft-example-2022-11-11",
            "ft:babbage-002:org:custom:id",
            "ft:davinci-002:org:custom:id",
            "gpt-4o-2027-x",
            "gpt-4o-2027-02-30",
            "gpt-4o-7-preview",
            "gpt-4o-2024-05-13-2026-05-13",
            "future-2027-01-01",
        ] {
            assert!(
                interactive_result(&[request_usage(id, "standard", 10, 0, Some(0), 0)])
                    .amount()
                    .is_none(),
                "{id}"
            );
        }
    }

    #[test]
    fn saved_gpt_51_usage_is_priced_by_serving_provider() {
        let usage = StepUsageMetrics {
            tokens_read: 1_000_000,
            ..Default::default()
        };
        let step = step(
            Some(HarnessKind::Codex),
            Some("openai"),
            Some("gpt-5.1"),
            None,
            usage,
        );
        assert_cost(estimate_step_cost_usd(&step), 1.25);
    }

    #[test]
    fn model_and_context_select_published_tier_rates() {
        let verified = |model, tier, input| {
            let request = request_usage(model, tier, input, 0, Some(0), 0);
            estimate_request_cost(
                &request,
                Provider::OpenAi,
                None,
                None,
                PricingPeriod::Verified,
            )
        };
        for (model, tier, input, expected) in [
            ("openai/GPT_6.3_ASTRA", "codex_default", 100_000, 0.8),
            ("gpt-6.3-astra", "priority", 100_000, 1.6),
            ("gpt-6.2-astra", "standard", 272_000, 2.176),
            ("gpt-6.2-astra", "standard", 272_001, 4.352016),
            ("gpt-6.2-sol", "fast", 272_001, 2.176008),
            ("gpt-5.5", "standard", 100_000, 0.5),
            ("gpt-4o-2024-08-06", "priority", 100_000, 0.425),
            ("gpt-5.5", "priority", 272_000, 3.4),
            ("gpt-5.4-nano", "batch", 100_000, 0.01),
        ] {
            let result = verified(model, tier, input);
            assert_cost(result.amount(), expected);
            assert!(!result.is_incomplete());
        }
        for (model, tier, input) in [
            ("gpt-6.3-astra", "flex", 100),
            ("gpt-6.3-astra", "ultrafast", 100),
            ("gpt-6.3-astra", "scale", 100),
            ("gpt-6.2-astra", "flex", 100),
            ("gpt-5.5", "fast", 272_001),
            ("codex-mini-latest", "ultrafast", 100),
            ("gpt-5.5", "scale", 100),
            ("gpt-5.5", "unknown-tier", 100),
        ] {
            let result = verified(model, tier, input);
            assert_eq!(result.amount(), None);
            assert_eq!(result.unpriced_usage.tokens_read, input);
        }
        let result = verified("gpt-5.5", "", 100_000);
        assert_eq!(result.text().as_deref(), Some("~$0.50"));
    }

    #[test]
    fn promotions_use_the_estimate_clock_at_midnight_pacific() {
        use time::macros::datetime;
        let result_at = |model, tier, now| {
            let request = request_usage(model, tier, 100_000, 0, Some(0), 0);
            estimate_request_cost(
                &request,
                Provider::OpenAi,
                None,
                None,
                PricingPeriod::at(now),
            )
        };
        let march = datetime!(2027-03-01 08:00 UTC);
        for (id, promo, list) in [("gpt-6.2-astra", 2.4, 4.8), ("gpt-6.2-sol", 0.6, 1.2)] {
            assert_cost(
                result_at(id, "ultrafast", march - time::Duration::NANOSECOND).amount(),
                promo,
            );
            let after = result_at(id, "ultrafast", march);
            assert_cost(after.amount(), list);
            assert!(!after.is_incomplete());
        }
        {
            let (id, boundary, cost) = ("gpt-6.2-astra-law", datetime!(2027-01-01 08:00 UTC), 0.8);
            let before = result_at(id, "standard", boundary - time::Duration::NANOSECOND);
            let after = result_at(id, "standard", boundary);
            assert_cost(before.amount(), cost);
            assert_eq!(after.amount(), None);
            assert!(!before.is_incomplete());
            assert_eq!(after.incomplete_reasons, ["promotion_rate_unconfirmed"]);
        }
    }

    #[test]
    fn request_only_invocation_summary_keeps_request_boundaries() {
        let mut step = step(
            Some(HarnessKind::Codex),
            Some("openai"),
            Some("gpt-6.2-sol"),
            None,
            StepUsageMetrics::default(),
        );
        step.latest_harness_invocation
            .as_mut()
            .unwrap()
            .request_usage = vec![request_usage(
            "gpt-6.2-sol",
            "standard",
            300_000,
            0,
            Some(0),
            0,
        )];
        assert_eq!(estimate_step_cost_text(&step).as_deref(), Some("$1.20"));
    }

    #[test]
    fn adaptive_usd_formatting_covers_zero_sub_cent_cents_and_larger_values() {
        assert_eq!(format_usd_estimate(0.0), "$0.00");
        assert_eq!(format_usd_estimate(0.004), "<$0.01");
        assert_eq!(format_usd_estimate(0.017), "$0.02");
        assert_eq!(format_usd_estimate(12.345), "$12.35");
        assert_eq!(format_usd_estimate(1234.567), "$1234.57");
    }

    #[test]
    fn partial_historical_retry_guard_keeps_unrecorded_aggregate_tokens_unpriced() {
        let mut step = step(
            Some(HarnessKind::Antigravity),
            Some("antigravity"),
            Some("Gemini 4 Neon"),
            None,
            StepUsageMetrics {
                tokens_read: 80_000,
                ..Default::default()
            },
        );
        step.attempts = 2;
        step.latest_harness_invocation
            .as_mut()
            .unwrap()
            .invocation_index = 2;
        step.request_usage = vec![RequestUsageRecord {
            provider: Some("antigravity".into()),
            model: Some("Gemini 4 Neon".into()),
            input_tokens: 40_000,
            output_tokens: 0,
            incomplete_reasons: vec!["request_boundaries_unknown".into()],
            ..Default::default()
        }];
        let result = estimate_step_cost_result_at(&step, PricingPeriod::Verified).unwrap();
        assert_cost(result.amount(), 0.12);
        assert_eq!(result.unpriced_usage.tokens_read, 40_000);
        assert_eq!(result.text().as_deref(), Some("~$0.12+"));
    }

    #[test]
    fn opencode_retry_guard_keeps_unrecorded_earlier_aggregate_unpriced() {
        let mut step = step(
            Some(HarnessKind::OpenCode),
            Some("opencode"),
            Some("opencode-go/gpt-6-luna"),
            None,
            StepUsageMetrics {
                tokens_read: 2_000_000,
                ..Default::default()
            },
        );
        step.attempts = 2;
        let latest = step.latest_harness_invocation.as_mut().unwrap();
        latest.invocation_index = 2;
        latest.usage = StepUsageMetrics {
            tokens_read: 1_000_000,
            ..Default::default()
        };

        let result = estimate_step_cost_result_at(&step, PricingPeriod::Verified).unwrap();
        assert_cost(result.amount(), 0.10);
        assert_eq!(result.unpriced_usage.tokens_read, 1_000_000);
        assert_eq!(result.text().as_deref(), Some("~$0.10+"));

        let mut with_requests = step.clone();
        with_requests.request_usage = vec![RequestUsageRecord {
            provider: Some("opencode".into()),
            reported_turn_usd: Some(0.into()),
            thread_id: Some("thread".into()),
            turn_id: Some("turn".into()),
            model: Some("GPT-6 Luna".into()),
            model_id: Some("opencode-go/gpt-6-luna".into()),
            input_tokens: 1_000_000,
            output_tokens: 0,
            cache_write_input_tokens: Some(0),
            incomplete_reasons: vec!["request_boundaries_unknown".into()],
            ..Default::default()
        }];
        let result = estimate_step_cost_result_at(&with_requests, PricingPeriod::Verified).unwrap();
        assert_cost(result.amount(), 0.10);
        assert_eq!(result.spend_amount(), Some(0.0));
        assert_eq!(result.unpriced_usage.tokens_read, 1_000_000);
        assert_eq!(result.text().as_deref(), Some("~$0.10+"));
    }

    #[test]
    fn mixed_provider_step_does_not_inherit_codex_tier_for_antigravity_record() {
        let mut step = step(
            Some(HarnessKind::Codex),
            Some("openai"),
            Some("gpt-6.2-astra"),
            Some("codex-default"),
            StepUsageMetrics {
                tokens_read: 40_000,
                ..Default::default()
            },
        );
        step.request_usage = vec![RequestUsageRecord {
            provider: Some("antigravity".into()),
            model: Some("Gemini 4 Neon".into()),
            input_tokens: 40_000,
            output_tokens: 0,
            service_tier: None,
            incomplete_reasons: vec!["request_boundaries_unknown".into()],
            ..Default::default()
        }];
        let result = estimate_step_cost_result_at(&step, PricingPeriod::Verified).unwrap();
        assert_cost(result.amount(), 0.12);
        assert_eq!(result.text().as_deref(), Some("~$0.12"));
    }

    #[test]
    fn google_renamed_labels_legacy_names_and_helium_effort_aliases_price_the_same() {
        let usage = StepUsageMetrics {
            tokens_read: 1_000_000,
            ..Default::default()
        };
        for (model, expected) in [
            ("Gemini Neon", 3.0),
            ("Gemini 4 Neon", 3.0),
            ("gemini-neon", 3.0),
            ("gemini-4-neon", 3.0),
            ("Gemini Neon (High)", 3.0),
            ("Gemini Carbon", 4.0),
            ("Gemini 4 Carbon", 4.0),
            ("gemini-carbon", 4.0),
            ("Gemini Hydrogen", 1.5),
            ("Gemini 4 Hydrogen", 1.5),
            ("gemini-hydrogen", 1.5),
            ("Gemini Argon", 4.0),
            ("Gemini 4 Argon", 4.0),
            ("gemini-argon", 4.0),
            ("Gemini Helium", 1.5),
            ("gemini-helium", 1.5),
            ("gemini-helium-high", 1.5),
            ("Gemini Helium (High)", 1.5),
        ] {
            assert_cost(
                estimate_usage_cost_usd(usage, Provider::Antigravity, model),
                expected,
            );
        }
        for model in ["Orchestrator (Neon)", "Orchestrator (Carbon)"] {
            assert_eq!(
                estimate_usage_cost_usd(usage, Provider::Antigravity, model),
                None,
                "{model}"
            );
        }
    }

    #[test]
    fn google_catalog_exact_id_is_matched_before_effort_suffix_stripping() {
        let record = RequestUsageRecord {
            provider: Some("antigravity".into()),
            model: Some("gemini-3.8-live-extended-thinking".into()),
            input_tokens: 1_000_000,
            output_tokens: 0,
            incomplete_reasons: vec!["request_boundaries_unknown".into()],
            ..Default::default()
        };
        let result = estimate_request_cost(
            &record,
            Provider::Antigravity,
            None,
            None,
            PricingPeriod::Verified,
        );
        assert_cost(result.amount(), 0.75);
        assert_eq!(result.text().as_deref(), Some("~$0.75"));
    }

    #[test]
    fn opencode_upstream_prefix_never_uses_direct_rates_or_hides_reported_usd() {
        let mut record = request_usage(
            "anthropic/claude-sonnet-5-5",
            "standard",
            1_000_000,
            0,
            Some(0),
            0,
        );
        record.provider = Some("anthropic".into());
        record.thread_id = Some("thread".into());
        record.turn_id = Some("turn".into());
        record.reported_turn_usd = serde_json::Number::from_f64(0.42);
        let direct = estimate_request_cost(
            &record,
            Provider::OpenCode,
            None,
            None,
            PricingPeriod::Verified,
        );
        assert_eq!(direct.amount(), None);
        let result = estimate_cost_result(
            aggregate_request_usage(std::slice::from_ref(&record)),
            std::slice::from_ref(&record),
            Provider::OpenCode,
            Some("anthropic/claude-sonnet-5-5"),
            None,
            PricingPeriod::Verified,
        )
        .unwrap();
        assert_eq!(result.text().as_deref(), Some("$0.42"));
    }

    #[test]
    fn attempt_tokens_distinguish_zero_missing_partial_and_estimated_values() {
        let recorded = usage_tokens(
            StepUsageMetrics::default(),
            &[RequestUsageRecord {
                input_tokens: 0,
                output_tokens: 0,
                cached_input_tokens: 0,
                cache_write_input_tokens: Some(0),
                ..Default::default()
            }],
        );
        assert_eq!(recorded.input.compact_text(), "0");
        assert_eq!(recorded.output.compact_text(), "0");
        assert_eq!(recorded.cached.compact_text(), "0");
        assert!(!recorded.input.incomplete);

        let missing = usage_tokens(
            StepUsageMetrics::default(),
            &[RequestUsageRecord {
                incomplete_reasons: vec![
                    "input_tokens_missing".into(),
                    "output_tokens_missing".into(),
                ],
                ..Default::default()
            }],
        );
        assert_eq!(missing.input.compact_text(), "—");
        assert_eq!(missing.output.compact_text(), "—");
        assert_eq!(missing.cached.compact_text(), "—");

        let partial = usage_tokens(
            StepUsageMetrics {
                tokens_read: 1_000,
                tokens_written: 500,
                ..Default::default()
            },
            &[
                RequestUsageRecord {
                    input_tokens: 1_000,
                    output_tokens: 500,
                    cached_input_tokens: 0,
                    cache_write_input_tokens: Some(0),
                    ..Default::default()
                },
                RequestUsageRecord {
                    incomplete_reasons: vec![
                        "input_tokens_missing".into(),
                        "output_tokens_missing".into(),
                    ],
                    ..Default::default()
                },
            ],
        );
        assert_eq!(partial.input.compact_text(), "1.0k+");
        assert_eq!(partial.output.compact_text(), "500+");

        let audit = HarnessInvocationAudit {
            selection: None,
            step_id: "plan".into(),
            invocation_index: 1,
            attempt: 1,
            harness: HarnessKind::Antigravity,
            role: None,
            mode: StepMode::ReadOnly,
            cwd: Utf8PathBuf::from("."),
            requested_model: Some("gemini-4-neon".into()),
            requested_effort: None,
            requested_service_tier: None,
            requested_sandbox: None,
            requested_approval: None,
            image_attachments: Vec::new(),
            started_at: OffsetDateTime::UNIX_EPOCH,
            completed_at: Some(OffsetDateTime::UNIX_EPOCH),
            status: HarnessInvocationStatus::Completed,
            error: None,
            actual: Some(crate::artifacts::HarnessInvocationActual {
                provider: Some("antigravity".into()),
                model: Some("gemini-4-neon".into()),
                ..Default::default()
            }),
            usage: StepUsageMetrics::default(),
            request_usage: vec![RequestUsageRecord {
                provider: Some("antigravity".into()),
                model: Some("gemini-4-neon".into()),
                reported_turn_usd: serde_json::Number::from_f64(0.20),
                incomplete_reasons: vec![
                    "input_tokens_missing".into(),
                    "output_tokens_missing".into(),
                ],
                ..Default::default()
            }],
            idle_recoveries: 0,
            idle_recovery_notes: Vec::new(),
        };
        let reported = AttemptUsage::from_cost(
            estimate_harness_invocations_cost_result(
                std::slice::from_ref(&audit),
                PricingPeriod::Verified,
            ),
            invocation_tokens(&audit),
        );
        assert_eq!(reported.cost_text(), "$0.20");
        assert_eq!(reported.tokens.input.compact_text(), "—");

        let mut unpriced = audit.clone();
        unpriced.actual.as_mut().unwrap().model = Some("future-model".into());
        unpriced.request_usage[0].model = Some("future-model".into());
        unpriced.request_usage[0].reported_turn_usd = None;
        unpriced.request_usage[0].incomplete_reasons.clear();
        unpriced.request_usage[0].input_tokens = 100_000;
        let unpriced = AttemptUsage::from_cost(
            estimate_harness_invocations_cost_result(
                std::slice::from_ref(&unpriced),
                PricingPeriod::Verified,
            ),
            invocation_tokens(&unpriced),
        );
        assert_eq!(unpriced.cost_text(), "—");
        assert_eq!(unpriced.tokens.input.compact_text(), "100.0k");
        assert_eq!(unpriced.tokens.input.exact_text(), "100000");

        let live = estimate_live_acp_usage(
            &crate::acp::live_usage::LiveUsage {
                prompts: [(
                    1,
                    vec![crate::acp::live_usage::LiveSegment {
                        model: Some("Gemini 4 Neon".into()),
                        input_chars: 160_000,
                        output_chars: 40_000,
                        ..Default::default()
                    }],
                )]
                .into(),
                ..Default::default()
            },
            PricingPeriod::Verified,
        );
        assert!(live.cost_text().starts_with('≈'), "{}", live.cost_text());
        assert_eq!(live.tokens.input.compact_text(), "≈40.0k");
        assert_eq!(live.tokens.output.compact_text(), "≈10.0k");
        assert_eq!(live.tokens.cached.compact_text(), "—");
    }

    #[test]
    fn opencode_live_cost_ignores_antigravity_names_and_keeps_provider_semantics() {
        use crate::acp::live_usage::{LiveSegment, LiveUsage};
        use crate::acp::provider::Provider as AcpProvider;
        let snapshot = |reported_usd, reported_usd_final| LiveUsage {
            provider: AcpProvider::OpenCode,
            prompts: [(
                1,
                vec![LiveSegment {
                    model: Some("Gemini 4 Neon".into()),
                    input_chars: 160_000,
                    output_chars: 40_000,
                    ..Default::default()
                }],
            )]
            .into(),
            reported_usd,
            reported_usd_final,
            ..Default::default()
        };
        let unknown = estimate_live_acp_cost(&snapshot(None, false), PricingPeriod::Verified);
        assert_eq!(unknown.amount(), None);
        assert_eq!(unknown.text(), None);
        let provisional_zero =
            estimate_live_acp_cost(&snapshot(Some(0.0), false), PricingPeriod::Verified);
        assert_eq!(provisional_zero.amount(), None);
        let partial = estimate_live_acp_cost(&snapshot(Some(0.03), false), PricingPeriod::Verified);
        assert_eq!(partial.text().as_deref(), Some("$0.03+"));
        assert_cost(partial.amount(), 0.03);
        assert!(partial.reported_usd_partial);
        let exact = estimate_live_acp_cost(&snapshot(Some(0.03), true), PricingPeriod::Verified);
        assert_eq!(exact.text().as_deref(), Some("$0.03"));
        assert_cost(exact.amount(), 0.03);
        assert!(!exact.reported_usd_partial);
        assert_eq!(
            estimate_live_acp_cost(&snapshot(Some(0.0), true), PricingPeriod::Verified)
                .text()
                .as_deref(),
            Some("$0.00")
        );
    }

    #[test]
    fn provider_reported_partial_records_use_plus_and_reject_mixed_finality() {
        let mut record = RequestUsageRecord {
            provider: Some("opencode".into()),
            model: Some("opencode/deepseek-v4.1-flash-free".into()),
            input_tokens: 10,
            output_tokens: 4,
            ..Default::default()
        };
        record.reported_turn_usd_partial = serde_json::Number::from_f64(0.03);
        let price = estimate_cost_result(
            aggregate_request_usage(std::slice::from_ref(&record)),
            std::slice::from_ref(&record),
            Provider::OpenCode,
            Some("opencode/deepseek-v4.1-flash-free"),
            None,
            PricingPeriod::Verified,
        )
        .unwrap();
        assert_eq!(price.text().as_deref(), Some("$0.03+"));
        assert_cost(price.amount(), 0.03);
        assert!(price.reported_usd_partial);
        assert!(price.is_partial());

        let mut mixed = record.clone();
        mixed.reported_turn_usd = serde_json::Number::from_f64(0.03);
        assert!(serde_json::to_value(&mixed).is_err());
        let value = serde_json::json!({
            "provider": "opencode",
            "reported_turn_usd": 0.03,
            "reported_turn_usd_partial": 0.02,
        });
        assert!(serde_json::from_value::<RequestUsageRecord>(value).is_err());
        let legacy: RequestUsageRecord = serde_json::from_value(serde_json::json!({
            "provider": "opencode",
            "reported_turn_usd": 0.03,
        }))
        .unwrap();
        assert_eq!(
            legacy.reported_turn_usd.as_ref().and_then(|n| n.as_f64()),
            Some(0.03)
        );
        assert!(legacy.reported_turn_usd_partial.is_none());
    }

    #[test]
    fn opencode_catalog_prices_exact_confirmed_ids_and_keeps_catalogs_independent() {
        let direct = |model: &str| {
            let record = request_usage(model, "standard", 1_000_000, 0, Some(0), 0);
            estimate_request_cost(
                &record,
                Provider::OpenCode,
                None,
                None,
                PricingPeriod::Verified,
            )
        };
        for (model, expected) in [
            ("opencode-go/gpt-6-luna", 0.20),
            ("opencode-go/claude-haiku-5-5", 0.50),
            ("opencode-go/gemini-4-argon", 4.00),
            ("opencode-go/deepseek-v4.1-flash", 0.30),
            ("opencode-go/deepseek-v4-pro", 1.32),
            ("opencode-go/deepseek-v4.1-flash-fast", 0.60),
            ("opencode-go/glm-5.4", 1.40),
            ("opencode/gpt-6-luna", 0.20),
            ("opencode/deepseek-v4.1-flash", 0.12),
            ("opencode/deepseek-v4-pro", 1.74),
            ("opencode/gemini-4-neon", 3.00),
        ] {
            let result = direct(model);
            assert_cost(result.amount(), expected);
            assert!(result.catalog_estimated);
            assert!(!result.reported_usd_partial);
            assert!(!result.is_incomplete(), "{model}");
            assert_eq!(result.text(), Some(format!("~${expected:.2}")));
            // Complete recorded catalog pricing is a quota-neutral estimate.
            assert_eq!(result.spend_amount(), None);
        }
        for rejected in [
            "gpt-6-luna",
            "GPT-6 Luna",
            "openai/gpt-6-luna",
            "anthropic/claude-haiku-5-5",
            "deepseek-v4.1-flash",
            "opencode-go/gemini-4-neon",
            "opencode-go/gpt-6-luna-high",
            "opencode/unlisted",
            "acme/opencode-go/gpt-6-luna",
        ] {
            let result = direct(rejected);
            assert_eq!(result.amount(), None, "{rejected}");
            assert_eq!(result.unpriced_usage.tokens_read, 1_000_000, "{rejected}");
        }
        let nonstandard =
            request_usage("opencode-go/gpt-6-luna", "batch", 1_000_000, 0, Some(0), 0);
        assert_eq!(
            estimate_request_cost(
                &nonstandard,
                Provider::OpenCode,
                None,
                None,
                PricingPeriod::Verified,
            )
            .amount(),
            None
        );
        let mut missing_boundaries = request_usage(
            "opencode-go/gpt-6-luna",
            "standard",
            1_000_000,
            0,
            Some(0),
            0,
        );
        missing_boundaries
            .incomplete_reasons
            .push("request_boundaries_unknown".into());
        assert_cost(
            estimate_request_cost(
                &missing_boundaries,
                Provider::OpenCode,
                None,
                None,
                PricingPeriod::Verified,
            )
            .amount(),
            0.10,
        );
        let cache_write = request_usage(
            "opencode/gemini-4-neon",
            "standard",
            1_000_000,
            0,
            Some(1),
            0,
        );
        let result = estimate_request_cost(
            &cache_write,
            Provider::OpenCode,
            None,
            None,
            PricingPeriod::Verified,
        );
        assert_eq!(result.text().as_deref(), Some("~$3.00+"));
        assert_eq!(result.unpriced_usage.tokens_read, 0);
        assert_eq!(result.unpriced_usage.tokens_cache_written, 1);
    }

    #[test]
    fn opencode_unpriced_writes_keep_the_known_subtotal_and_zero_spend() {
        let mut record = request_usage(
            "opencode-go/deepseek-v4.1-flash",
            "standard",
            1_000_000,
            2_000_000,
            Some(10),
            100_000,
        );
        record.reported_turn_usd = Some(0.into());
        let price = |record: &RequestUsageRecord| {
            estimate_cost_result(
                record.usage(),
                std::slice::from_ref(record),
                Provider::OpenCode,
                None,
                None,
                PricingPeriod::Verified,
            )
            .unwrap()
        };
        for long in [0, 4, 10] {
            record.cache_write_12h_tokens = Some(long);
            let result = price(&record);
            assert_cost(result.amount(), 0.30 + 0.012 + 0.12);
            assert_eq!(result.text().as_deref(), Some("~$0.43+"));
            assert_eq!(result.spend_amount(), Some(0.0));
            assert_eq!(
                result.unpriced_usage,
                StepUsageMetrics {
                    tokens_cache_written: 10,
                    ..Default::default()
                }
            );
        }
        record.input_tokens = 0;
        record.cached_input_tokens = 0;
        record.output_tokens = 0;
        assert_eq!(price(&record).amount(), None);
        record.reported_turn_usd = serde_json::Number::from_f64(0.25);
        assert_eq!(price(&record).text().as_deref(), Some("$0.25"));
    }

    #[test]
    fn opencode_cache_categories_are_additive_and_select_the_context_band() {
        let record = request_usage(
            "opencode-go/gpt-6-luna",
            "standard",
            50_000,
            200_000,
            Some(50_000),
            100_000,
        );
        let result = estimate_request_cost(
            &record,
            Provider::OpenCode,
            None,
            None,
            PricingPeriod::Verified,
        );
        assert_cost(result.amount(), 0.010 + 0.004 + 0.0125 + 0.075);
        assert!(!result.is_partial());
        assert!(
            !result
                .incomplete_reasons
                .iter()
                .any(|reason| reason == "input_token_categories_exceed_total")
        );
    }

    #[test]
    fn opencode_thoughts_leave_visible_text_uncovered_until_output_is_reported() {
        use crate::acp::live_usage::{LiveSegment, LiveUsage};
        use crate::acp::provider::Provider as AcpProvider;

        let segment = LiveSegment {
            model_id: Some("opencode-go/deepseek-v4.1-flash".into()),
            input_tokens: Some(0),
            output_chars: 320_000,
            thought_tokens: 20_000,
            ..Default::default()
        };
        let mut live = LiveUsage {
            provider: AcpProvider::OpenCode,
            prompts: [(1, vec![segment])].into(),
            ..Default::default()
        };
        let usage = |live: &LiveUsage| estimate_live_acp_usage(live, PricingPeriod::Verified);
        assert_eq!(usage(&live).tokens.output.exact_text(), "≈100000");
        assert_eq!(usage(&live).cost_text(), "≈$0.12");
        let saved = RequestUsageRecord {
            provider: Some("opencode".into()),
            model_id: Some("opencode-go/deepseek-v4.1-flash".into()),
            output_tokens: 20_000,
            incomplete_reasons: vec!["output_tokens_missing".into()],
            ..Default::default()
        };
        let tokens = usage_tokens(StepUsageMetrics::default(), std::slice::from_ref(&saved));
        assert_eq!(tokens.output.exact_text(), "20000+");
        let cost = estimate_request_cost(
            &saved,
            Provider::OpenCode,
            None,
            None,
            PricingPeriod::Verified,
        );
        assert_eq!(cost.text().as_deref(), Some("~$0.02+"));

        live.prompts.get_mut(&1).unwrap()[0].output_tokens = Some(0);
        assert_eq!(usage(&live).tokens.output.exact_text(), "20000");
        assert_eq!(usage(&live).cost_text(), "~$0.02");
    }

    #[test]
    fn opencode_zero_spend_survives_unknown_prices_and_live_to_final_transition() {
        use crate::acp::live_usage::{LiveSegment, LiveUsage};
        use crate::acp::provider::Provider as AcpProvider;
        let model = "opencode-go/deepseek-v4.1-flash";
        let segment = LiveSegment {
            model_id: Some(model.into()),
            input_chars: 1_600_000,
            ..Default::default()
        };
        let mut live = LiveUsage {
            provider: AcpProvider::OpenCode,
            prompts: [(1, vec![segment])].into(),
            ..Default::default()
        };
        let price = |live: &LiveUsage| estimate_live_acp_cost(live, PricingPeriod::Verified);
        assert_eq!(price(&live).text().as_deref(), Some("≈$0.12"));
        assert_eq!(price(&live).spend_amount(), None);
        live.reported_usd = Some(0.0);
        live.reported_usd_final = true;
        let segment = &mut live.prompts.get_mut(&1).unwrap()[0];
        segment.input_tokens = Some(460_214);
        segment.cached_input_tokens = 31_215_744;
        segment.output_tokens = Some(60_593);
        assert_eq!(price(&live).text().as_deref(), Some("~$0.40"));
        assert_eq!(price(&live).spend_amount(), Some(0.0));
        live.prompts.get_mut(&1).unwrap()[0].model_id = Some("opencode-go/unknown".into());
        assert_eq!(price(&live).amount(), None);
        assert_eq!(price(&live).spend_amount(), Some(0.0));
    }

    #[test]
    fn opencode_recorded_turns_prefer_provider_usd_and_mix_sources() {
        let catalog_record = |id: &str| RequestUsageRecord {
            provider: Some("opencode".into()),
            thread_id: Some("thread".into()),
            turn_id: Some(id.into()),
            model: Some("GPT-6 Luna".into()),
            model_id: Some("opencode-go/gpt-6-luna".into()),
            input_tokens: 1_000_000,
            output_tokens: 0,
            cache_write_input_tokens: Some(0),
            ..Default::default()
        };
        let price = |records: &[RequestUsageRecord]| {
            estimate_cost_result(
                aggregate_request_usage(records),
                records,
                Provider::OpenCode,
                None,
                None,
                PricingPeriod::Verified,
            )
            .unwrap()
        };
        let catalog = price(&[catalog_record("catalog")]);
        assert_eq!(catalog.text().as_deref(), Some("~$0.20"));
        assert!(catalog.catalog_estimated && !catalog.is_incomplete());
        assert_eq!(catalog.spend_amount(), None);

        let mut zero = catalog_record("zero");
        zero.reported_turn_usd = Some(0.into());
        let recorded = price(std::slice::from_ref(&zero));
        assert_eq!(recorded.text().as_deref(), Some("~$0.20"));
        assert_eq!(recorded.spend_amount(), Some(0.0));
        let mut kimi = zero.clone();
        kimi.model_id = Some("opencode-go/kimi-k3.1-pro".into());
        let estimate = price(std::slice::from_ref(&kimi));
        assert_eq!(estimate.text().as_deref(), Some("~$2.00"));
        assert_eq!(estimate.spend_amount(), Some(0.0));
        kimi.reported_turn_usd = Some(1.into());
        let reported = price(&[kimi]);
        assert_eq!(reported.text().as_deref(), Some("$1.00"));
        assert_eq!(reported.spend_amount(), Some(1.0));

        let mut unknown = zero.clone();
        unknown.turn_id = Some("unknown".into());
        unknown.model_id = Some("opencode-go/unknown".into());
        let unpriced = price(std::slice::from_ref(&unknown));
        assert_eq!(unpriced.text(), None);
        assert_eq!(unpriced.spend_amount(), Some(0.0));
        let mut assumed = zero.clone();
        assumed
            .incomplete_reasons
            .push("requested_model_assumed".into());
        assert_eq!(price(&[assumed]).amount(), None);
        let mut missing = unknown.clone();
        missing.provider = Some("opencode-go".into());
        missing.model_id = None;
        assert_eq!(price(&[missing]).amount(), None);
        let mixed = price(&[zero.clone(), unknown.clone()]);
        assert_eq!(mixed.text().as_deref(), Some("~$0.20+"));
        assert_eq!(mixed.spend_amount(), Some(0.0));
        unknown.model_id = Some("opencode/deepseek-v4.1-flash-free".into());
        assert_eq!(price(&[unknown]).text().as_deref(), Some("$0.00"));
        zero.input_tokens = 0;
        assert_eq!(price(&[zero]).text().as_deref(), Some("$0.00"));

        for (reported_exact, reported_partial, expected, expected_amount, partial) in [
            (Some(0.02), None, "$0.02", 0.02, false),
            (None, Some(0.03), "$0.03+", 0.03, true),
        ] {
            let mut record = catalog_record("provider");
            record.reported_turn_usd = reported_exact.and_then(serde_json::Number::from_f64);
            record.reported_turn_usd_partial =
                reported_partial.and_then(serde_json::Number::from_f64);
            let result = price(std::slice::from_ref(&record));
            assert_eq!(result.text().as_deref(), Some(expected));
            assert_cost(result.amount(), expected_amount);
            assert_eq!(result.reported_usd_partial, partial);
            assert!(!result.catalog_estimated);
            assert_eq!(result.spend_amount(), Some(expected_amount));
        }

        // A zero partial report is provisional and falls back to the catalog.
        let mut provisional = catalog_record("provisional");
        provisional.reported_turn_usd_partial = Some(0.into());
        let result = price(std::slice::from_ref(&provisional));
        assert_eq!(result.text().as_deref(), Some("~$0.20"));
        assert_cost(result.amount(), 0.20);
        assert!(result.catalog_estimated && !result.reported_usd_partial);

        let mut provider = catalog_record("provider");
        provider.model = Some("unlisted".into());
        provider.model_id = Some("opencode-go/unlisted".into());
        provider.reported_turn_usd = serde_json::Number::from_f64(0.20);
        let mixed = price(&[catalog_record("catalog"), provider]);
        assert_eq!(mixed.text().as_deref(), Some("~$0.40"));
        assert_cost(mixed.amount(), 0.40);
        assert!(mixed.catalog_estimated && !mixed.reported_usd_partial && !mixed.is_partial());
        assert_cost(mixed.spend_amount(), 0.20);
    }

    #[test]
    fn opencode_kimi_k3_2_flash_saved_and_live_estimates_respect_reported_charges() {
        use crate::acp::live_usage::{LiveSegment, LiveUsage};
        use crate::acp::provider::Provider as AcpProvider;
        let model = "opencode-go/kimi-k3.2-flash";
        let mut saved = RequestUsageRecord {
            provider: Some("opencode".into()),
            thread_id: Some("thread".into()),
            turn_id: Some("turn".into()),
            model: Some("Kimi K3.2 Flash".into()),
            model_id: Some(model.into()),
            input_tokens: 100_000,
            cached_input_tokens: 500_000,
            cache_write_input_tokens: Some(50_000),
            output_tokens: 10_000,
            ..Default::default()
        };
        let price_saved = |record: &RequestUsageRecord| {
            estimate_cost_result(
                aggregate_request_usage(std::slice::from_ref(record)),
                std::slice::from_ref(record),
                Provider::OpenCode,
                None,
                None,
                PricingPeriod::Verified,
            )
            .unwrap()
        };
        let estimate = price_saved(&saved);
        assert_cost(estimate.amount(), 0.06);
        assert_eq!(estimate.text().as_deref(), Some("~$0.06"));
        assert!(estimate.catalog_estimated && !estimate.is_partial());
        assert_eq!(estimate.spend_amount(), None);
        saved.reported_turn_usd = Some(0.into());
        let zero = price_saved(&saved);
        assert_eq!(zero.text().as_deref(), Some("~$0.06"));
        assert_cost(zero.amount(), 0.06);
        assert_cost(zero.spend_amount(), 0.0);
        assert!(zero.catalog_estimated);
        saved.reported_turn_usd = serde_json::Number::from_f64(0.12);
        let charged = price_saved(&saved);
        assert_eq!(charged.text().as_deref(), Some("$0.12"));
        assert_cost(charged.amount(), 0.12);
        assert_cost(charged.spend_amount(), 0.12);
        assert!(!charged.catalog_estimated && !charged.is_partial());

        let mut display_label = saved.clone();
        display_label.reported_turn_usd = None;
        display_label.model_id = Some("Kimi K3.2 Flash".into());
        assert_eq!(price_saved(&display_label).amount(), None);
        let mut console_id = saved;
        console_id.reported_turn_usd = None;
        console_id.model_id = Some("opencode/kimi-k3.2-flash".into());
        assert_eq!(price_saved(&console_id).amount(), None);

        let segment = LiveSegment {
            model: Some("Kimi K3.2 Flash".into()),
            model_id: Some(model.into()),
            input_tokens: Some(100_000),
            cached_input_tokens: 500_000,
            cache_write_input_tokens: Some(50_000),
            output_tokens: Some(10_000),
            ..Default::default()
        };
        let mut live = LiveUsage {
            provider: AcpProvider::OpenCode,
            prompts: [(1, vec![segment])].into(),
            ..Default::default()
        };
        let price_live = |live: &LiveUsage| estimate_live_acp_cost(live, PricingPeriod::Verified);
        let estimate = price_live(&live);
        assert_cost(estimate.amount(), 0.06);
        assert_eq!(estimate.text().as_deref(), Some("~$0.06"));
        assert!(estimate.catalog_estimated);
        assert_eq!(estimate.spend_amount(), None);
        live.reported_usd = Some(0.0);
        live.reported_usd_final = true;
        let zero = price_live(&live);
        assert_eq!(zero.text().as_deref(), Some("~$0.06"));
        assert_cost(zero.amount(), 0.06);
        assert_cost(zero.spend_amount(), 0.0);
        live.reported_usd = Some(0.09);
        let charged = price_live(&live);
        assert_eq!(charged.text().as_deref(), Some("$0.09"));
        assert_cost(charged.amount(), 0.09);
        assert_cost(charged.spend_amount(), 0.09);
        assert!(!charged.catalog_estimated);
        let mut unlisted = live;
        unlisted.reported_usd = None;
        unlisted.prompts.get_mut(&1).unwrap()[0].model_id = Some("opencode/kimi-k3.2-flash".into());
        assert_eq!(price_live(&unlisted).amount(), None);
    }

    #[test]
    fn opencode_confirmed_model_identity_is_required_for_aggregates_and_requests() {
        let usage = StepUsageMetrics {
            tokens_read: 1_000_000,
            ..Default::default()
        };
        let mut requested = step(
            Some(HarnessKind::OpenCode),
            Some("opencode"),
            None,
            Some("opencode-go/gpt-6-luna"),
            usage,
        );
        requested.request_usage = vec![RequestUsageRecord {
            provider: Some("opencode".into()),
            model: Some("opencode-go/gpt-6-luna".into()),
            input_tokens: 1_000_000,
            output_tokens: 0,
            cache_write_input_tokens: Some(0),
            incomplete_reasons: vec!["requested_model_assumed".into()],
            ..Default::default()
        }];
        assert_eq!(
            estimate_step_cost_result_at(&requested, PricingPeriod::Verified)
                .unwrap()
                .amount(),
            None
        );
        let mut actual = requested.clone();
        actual
            .latest_harness_invocation
            .as_mut()
            .unwrap()
            .actual_model = Some("opencode-go/gpt-6-luna".into());
        actual.request_usage[0].incomplete_reasons.clear();
        assert_cost(
            estimate_step_cost_result_at(&actual, PricingPeriod::Verified)
                .unwrap()
                .amount(),
            0.20,
        );
        let mut unknown_id = actual.clone();
        unknown_id.request_usage[0].model_id = Some("other/unlisted".into());
        assert_eq!(
            estimate_step_cost_result_at(&unknown_id, PricingPeriod::Verified)
                .unwrap()
                .amount(),
            None
        );
        let mut unconfirmed_record = actual.clone();
        unconfirmed_record.request_usage[0]
            .incomplete_reasons
            .push("observed_model_missing".into());
        assert_eq!(
            estimate_step_cost_result_at(&unconfirmed_record, PricingPeriod::Verified)
                .unwrap()
                .amount(),
            None
        );
        for model in [
            "opencode/go-gpt-6-luna",
            "GPT-6 Luna",
            "opencode-go/gemini-4-neon",
            "opencode/unlisted",
        ] {
            let mut wrong = step(
                Some(HarnessKind::OpenCode),
                Some("opencode"),
                Some(model),
                None,
                usage,
            );
            wrong.request_usage.clear();
            let result = estimate_step_cost_result_at(&wrong, PricingPeriod::Verified).unwrap();
            assert_eq!(result.amount(), None, "{model}");
        }
        let mut mixed = actual.clone();
        mixed.request_usage = vec![
            RequestUsageRecord {
                provider: Some("opencode".into()),
                thread_id: Some("thread".into()),
                turn_id: Some("a".into()),
                model_id: Some("opencode-go/gpt-6-luna".into()),
                input_tokens: 1_000_000,
                cache_write_input_tokens: Some(0),
                ..Default::default()
            },
            RequestUsageRecord {
                provider: Some("opencode".into()),
                thread_id: Some("thread".into()),
                turn_id: Some("b".into()),
                model_id: Some("opencode-go/claude-haiku-5-5".into()),
                input_tokens: 1_000_000,
                cache_write_input_tokens: Some(0),
                ..Default::default()
            },
        ];
        mixed.usage.tokens_read = 3_000_000;
        let result = estimate_step_cost_result_at(&mixed, PricingPeriod::Verified).unwrap();
        assert_cost(result.amount(), 0.70);
        assert!(result.is_partial());
        assert_eq!(result.unpriced_usage.tokens_read, 1_000_000);
        assert_eq!(result.text().as_deref(), Some("~$0.70+"));
    }

    #[test]
    fn opencode_live_segments_price_confirmed_models_and_cover_characters() {
        use crate::acp::live_usage::{LiveSegment, LiveUsage};
        use crate::acp::provider::Provider as AcpProvider;
        let segment = |model_id: &str, input_chars: u64, output_chars: u64| LiveSegment {
            model: Some("display label".into()),
            model_id: Some(model_id.into()),
            input_chars,
            output_chars,
            ..Default::default()
        };
        let snapshot = |segments: Vec<LiveSegment>, reported_usd, reported_usd_final| LiveUsage {
            provider: AcpProvider::OpenCode,
            prompts: [(1, segments)].into(),
            reported_usd,
            reported_usd_final,
            ..Default::default()
        };
        let price =
            |snapshot: &LiveUsage| estimate_live_acp_cost(snapshot, PricingPeriod::Verified);

        let mut unknown_id = segment("other/unlisted", 4_000_000, 0);
        unknown_id.model = Some("opencode-go/gpt-6-luna".into());
        assert_eq!(
            price(&snapshot(vec![unknown_id], None, false)).amount(),
            None
        );

        let complete = price(&snapshot(
            vec![segment("opencode-go/gpt-6-luna", 4_000_000, 400_000)],
            None,
            false,
        ));
        assert_cost(complete.amount(), 0.15);
        assert_eq!(complete.text().as_deref(), Some("≈$0.15"));
        assert!(
            complete.catalog_estimated && complete.text_estimated && !complete.reported_usd_partial
        );

        // Provider USD takes precedence even when the catalog estimate is complete.
        let partial = price(&snapshot(
            vec![segment("opencode-go/gpt-6-luna", 4_000_000, 400_000)],
            Some(0.03),
            false,
        ));
        assert_eq!(partial.text().as_deref(), Some("$0.03+"));
        assert_cost(partial.amount(), 0.03);
        assert!(partial.reported_usd_partial);
        assert!(!partial.catalog_estimated);
        let exact = price(&snapshot(
            vec![segment("opencode-go/gpt-6-luna", 4_000_000, 400_000)],
            Some(0.03),
            true,
        ));
        assert_eq!(exact.text().as_deref(), Some("$0.03"));
        assert_cost(exact.amount(), 0.03);
        assert!(!exact.reported_usd_partial);
        assert!(!exact.catalog_estimated);
        let final_zero = price(&snapshot(
            vec![segment("opencode-go/gpt-6-luna", 4_000_000, 400_000)],
            Some(0.0),
            true,
        ));
        assert_eq!(final_zero.text().as_deref(), Some("≈$0.15"));
        assert_eq!(final_zero.spend_amount(), Some(0.0));
        // A provisional zero does not suppress catalog pricing.
        let provisional_zero = price(&snapshot(
            vec![segment("opencode-go/gpt-6-luna", 4_000_000, 400_000)],
            Some(0.0),
            false,
        ));
        assert_eq!(provisional_zero.text().as_deref(), Some("≈$0.15"));
        assert!(provisional_zero.catalog_estimated);

        // Mid-turn model changes price each segment with its own confirmed model.
        let changed = price(&snapshot(
            vec![
                segment("opencode/gemini-4-neon", 4_000_000, 0),
                segment("opencode-go/gpt-6-luna", 4_000_000, 0),
            ],
            None,
            false,
        ));
        assert_cost(changed.amount(), 3.10);
        assert_eq!(changed.text().as_deref(), Some("≈$3.10"));

        // Reported token deltas cover earlier character text without double counting.
        let mut covered = snapshot(
            vec![
                segment("opencode/gemini-4-neon", 4_000_000, 0),
                LiveSegment {
                    model: Some("display label".into()),
                    model_id: Some("opencode-go/gpt-6-luna".into()),
                    input_tokens: Some(1_000_000),
                    output_tokens: Some(0),
                    ..Default::default()
                },
            ],
            None,
            false,
        );
        let covered_cost = price(&covered);
        assert_cost(covered_cost.amount(), 0.10);
        assert!(!covered_cost.text_estimated);
        assert_eq!(covered_cost.text().as_deref(), Some("~$0.10"));
        covered.reported_usd = Some(0.02);
        assert_eq!(price(&covered).text().as_deref(), Some("$0.02+"));

        // Unconfirmed segments contribute unpriced usage instead of a requested price.
        let mut unconfirmed = segment("opencode-go/gpt-6-luna", 4_000_000, 0);
        unconfirmed.assumed = true;
        let mixed = price(&snapshot(
            vec![unconfirmed, segment("opencode-go/gpt-6-luna", 4_000_000, 0)],
            None,
            false,
        ));
        assert_cost(mixed.amount(), 0.10);
        assert_eq!(mixed.text().as_deref(), Some("≈$0.10+"));
        assert_eq!(mixed.unpriced_usage.tokens_read, 1_000_000);
        assert!(mixed.catalog_estimated);

        // Unconfirmed-only live work stays unknown.
        let mut only_unconfirmed = segment("opencode-go/gpt-6-luna", 4_000_000, 0);
        only_unconfirmed.assumed = true;
        let unknown = price(&snapshot(vec![only_unconfirmed], None, false));
        assert_eq!(unknown.amount(), None);
        assert_eq!(unknown.text(), None);
    }

    #[test]
    fn opencode_unknown_work_turns_known_amount_into_partial_summary() {
        let exact = RequestUsageRecord {
            provider: Some("opencode".into()),
            thread_id: Some("thread".into()),
            turn_id: Some("known".into()),
            input_tokens: 10,
            output_tokens: 4,
            reported_turn_usd: serde_json::Number::from_f64(0.20),
            ..Default::default()
        };
        let unknown = RequestUsageRecord {
            provider: Some("opencode".into()),
            thread_id: Some("thread".into()),
            turn_id: Some("unknown".into()),
            incomplete_reasons: vec![
                "request_boundaries_unknown".into(),
                "input_tokens_missing".into(),
                "output_tokens_missing".into(),
            ],
            ..Default::default()
        };
        let price = |records: &[RequestUsageRecord]| {
            estimate_cost_result(
                aggregate_request_usage(records),
                records,
                Provider::OpenCode,
                None,
                None,
                PricingPeriod::Verified,
            )
            .unwrap()
        };
        assert_eq!(
            price(std::slice::from_ref(&exact)).text().as_deref(),
            Some("$0.20")
        );
        assert_eq!(price(std::slice::from_ref(&unknown)).text(), None);
        let mixed = price(&[exact, unknown]);
        assert_eq!(mixed.text().as_deref(), Some("$0.20+"));
        assert!(!mixed.is_incomplete());
    }

    #[test]
    fn opencode_cache_write_durations_publish_two_rates_and_assume_shorter() {
        let estimate = |record: &RequestUsageRecord| {
            estimate_request_cost(
                record,
                Provider::OpenCode,
                None,
                None,
                PricingPeriod::Verified,
            )
        };

        // GPT models publish 30-minute and 12-hour write prices.
        let mut gpt = request_usage(
            "opencode-go/gpt-6-luna",
            "standard",
            100_000,
            20_000,
            None,
            20_000,
        );
        gpt.cache_write_30m_tokens = Some(30_000);
        gpt.cache_write_12h_tokens = Some(10_000);
        let result = estimate(&gpt);
        let expected = per_million_cost(100_000, 0.10)
            + per_million_cost(20_000, 0.01)
            + per_million_cost(30_000, 0.125)
            + per_million_cost(10_000, 0.25)
            + per_million_cost(20_000, 0.50);
        assert_cost(result.amount(), expected);
        assert!(result.incomplete_reasons.is_empty());
        assert!(!result.is_partial());
        assert_eq!(result.text().as_deref(), Some("~$0.03"));

        gpt.cache_write_30m_tokens = None;
        gpt.cache_write_12h_tokens = None;
        gpt.cache_write_input_tokens = Some(40_000);
        let result = estimate(&gpt);
        let expected = per_million_cost(100_000, 0.10)
            + per_million_cost(20_000, 0.01)
            + per_million_cost(40_000, 0.125)
            + per_million_cost(20_000, 0.50);
        assert_cost(result.amount(), expected);
        assert_eq!(
            result.incomplete_reasons,
            ["cache_write_retention_assumed_30m"]
        );
        assert_eq!(result.text().as_deref(), Some("~$0.03"));

        // Qwen4 Max publishes 5-minute and 1-hour write prices.
        let mut qwen = request_usage(
            "opencode-go/qwen4-max",
            "standard",
            100_000,
            20_000,
            None,
            20_000,
        );
        qwen.cache_write_5m_tokens = Some(30_000);
        qwen.cache_write_1h_tokens = Some(10_000);
        let result = estimate(&qwen);
        let expected = per_million_cost(100_000, 1.5)
            + per_million_cost(20_000, 0.075)
            + per_million_cost(30_000, 1.875)
            + per_million_cost(10_000, 3.0)
            + per_million_cost(20_000, 4.5);
        assert_cost(result.amount(), expected);
        assert!(result.incomplete_reasons.is_empty());
        assert_eq!(result.text().as_deref(), Some("~$0.33"));

        qwen.cache_write_5m_tokens = None;
        qwen.cache_write_1h_tokens = None;
        qwen.cache_write_input_tokens = Some(40_000);
        let result = estimate(&qwen);
        let expected = per_million_cost(100_000, 1.5)
            + per_million_cost(20_000, 0.075)
            + per_million_cost(40_000, 1.875)
            + per_million_cost(20_000, 4.5);
        assert_cost(result.amount(), expected);
        assert_eq!(
            result.incomplete_reasons,
            ["cache_write_retention_assumed_5m"]
        );

        // A single published cache-write price applies to both durations.
        let mut kimi = request_usage(
            "opencode-go/kimi-k3.1-pro",
            "standard",
            100_000,
            20_000,
            None,
            10_000,
        );
        kimi.cache_write_5m_tokens = Some(20_000);
        kimi.cache_write_1h_tokens = Some(20_000);
        let result = estimate(&kimi);
        let expected = per_million_cost(100_000, 2.0)
            + per_million_cost(20_000, 0.2)
            + per_million_cost(40_000, 2.0)
            + per_million_cost(10_000, 10.0);
        assert_cost(result.amount(), expected);
        assert!(result.incomplete_reasons.is_empty());

        let zero_write = request_usage(
            "opencode-go/longcat-2.5",
            "standard",
            100_000,
            0,
            Some(100_000),
            0,
        );
        let result = estimate(&zero_write);
        assert_cost(result.amount(), 0.03);
        assert!(result.incomplete_reasons.is_empty());
    }

    #[test]
    fn opencode_context_bands_require_known_request_boundaries() {
        let known = |input_tokens| RequestUsageRecord {
            provider: Some("opencode".into()),
            model_id: Some("opencode/gpt-6.3-astra".into()),
            input_tokens,
            cache_write_input_tokens: Some(0),
            ..Default::default()
        };
        let short = estimate_request_cost(
            &known(272_000),
            Provider::OpenCode,
            None,
            None,
            PricingPeriod::Verified,
        );
        assert_cost(short.amount(), 2.176);
        assert!(short.incomplete_reasons.is_empty());
        let long = estimate_request_cost(
            &known(272_001),
            Provider::OpenCode,
            None,
            None,
            PricingPeriod::Verified,
        );
        assert_cost(long.amount(), 4.352_016);
        assert!(long.incomplete_reasons.is_empty());

        let mut unknown = known(300_000);
        unknown
            .incomplete_reasons
            .push("request_boundaries_unknown".into());
        let approximate = estimate_request_cost(
            &unknown,
            Provider::OpenCode,
            None,
            None,
            PricingPeriod::Verified,
        );
        assert_cost(approximate.amount(), 2.4);
        assert_eq!(
            approximate.text().as_deref(),
            Some("~$2.40"),
            "short-context fallback remains approximate"
        );
    }

    #[test]
    fn opencode_free_models_and_charge_precedence_keep_expected_markers() {
        for id in [
            "opencode-go/iceman-contributor-free",
            "opencode-go/beam-contributor",
            "opencode-go/subq-savant-1.4-free",
            "opencode/big-pickle",
            "opencode/mimo-v2.6-flash-free",
            "opencode/deepseek-v4.1-flash-free",
            "opencode/iceman-free",
            "opencode/nemotron-3.5-super-vl-free",
            "opencode/nemotron-3.5-lightning-free",
            "opencode/hy4-flash-free",
            "opencode/subq-savant-1.4-free",
            "opencode/muse-ember-1.1-free",
            "opencode/flint-v1.1-free",
        ] {
            let record = RequestUsageRecord {
                provider: Some("opencode".into()),
                model_id: Some(id.into()),
                input_tokens: 100_000,
                output_tokens: 10_000,
                cached_input_tokens: 20_000,
                cache_write_input_tokens: Some(0),
                ..Default::default()
            };
            let result = estimate_request_cost(
                &record,
                Provider::OpenCode,
                None,
                None,
                PricingPeriod::Verified,
            );
            assert_cost(result.amount(), 0.0);
            assert!(result.catalog_estimated);
            assert!(!result.is_incomplete(), "{id}");
            assert_eq!(result.text().as_deref(), Some("~$0.00"), "{id}");
            assert_eq!(result.spend_amount(), None, "{id}");
        }

        let free = |id: &str, reported: Option<serde_json::Number>| RequestUsageRecord {
            provider: Some("opencode".into()),
            thread_id: Some("thread".into()),
            turn_id: Some("turn".into()),
            model_id: Some(id.into()),
            input_tokens: 100,
            reported_turn_usd: reported,
            ..Default::default()
        };
        let price = |record: &RequestUsageRecord| {
            estimate_cost_result(
                aggregate_request_usage(std::slice::from_ref(record)),
                std::slice::from_ref(record),
                Provider::OpenCode,
                None,
                None,
                PricingPeriod::Verified,
            )
            .unwrap()
        };

        let go_free = free("opencode-go/beam-contributor", Some(0.into()));
        let result = price(&go_free);
        assert_eq!(result.text().as_deref(), Some("~$0.00"));
        assert_eq!(result.spend_amount(), Some(0.0));
        let console_free = free("opencode/deepseek-v4.1-flash-free", Some(0.into()));
        let result = price(&console_free);
        assert_eq!(result.text().as_deref(), Some("$0.00"));
        assert_eq!(result.spend_amount(), Some(0.0));
        assert!(!result.catalog_estimated);
        let positive = free(
            "opencode-go/beam-contributor",
            serde_json::Number::from_f64(0.05),
        );
        let result = price(&positive);
        assert_eq!(result.text().as_deref(), Some("$0.05"));
        assert_eq!(result.spend_amount(), Some(0.05));
        assert!(!result.catalog_estimated);

        let paid_go = RequestUsageRecord {
            model_id: Some("opencode-go/glm-5.4".into()),
            input_tokens: 1_000_000,
            reported_turn_usd: Some(0.into()),
            ..free("unused", None)
        };
        let result = price(&paid_go);
        assert_eq!(result.text().as_deref(), Some("~$1.40"));
        assert_eq!(result.spend_amount(), Some(0.0));
        assert!(result.catalog_estimated);

        let paid_console = RequestUsageRecord {
            model_id: Some("opencode/glm-5.3".into()),
            input_tokens: 1_000_000,
            reported_turn_usd: Some(0.into()),
            ..free("unused", None)
        };
        let result = price(&paid_console);
        assert_eq!(result.text().as_deref(), Some("$0.00"));
        assert_eq!(result.spend_amount(), Some(0.0));
        assert!(!result.catalog_estimated);

        let mut partial = free("opencode-go/glm-5.4", None);
        partial.input_tokens = 0;
        partial.reported_turn_usd_partial = serde_json::Number::from_f64(0.03);
        let result = price(&partial);
        assert_eq!(result.text().as_deref(), Some("$0.03+"));
        assert_eq!(result.spend_amount(), Some(0.03));
    }

    #[test]
    fn opencode_new_catalog_models_reprice_saved_usage_without_modifying_records() {
        let record = RequestUsageRecord {
            provider: Some("opencode".into()),
            thread_id: Some("historical".into()),
            turn_id: Some("turn".into()),
            model: Some("Gemini 3.8 Flash".into()),
            model_id: Some("opencode/gemini-3.8-flash".into()),
            input_tokens: 1_000_000,
            cache_write_input_tokens: Some(0),
            ..Default::default()
        };
        let saved = record.clone();
        let current = estimate_request_cost(
            &record,
            Provider::OpenCode,
            None,
            None,
            PricingPeriod::Verified,
        );
        assert_cost(current.amount(), 0.75);
        assert_eq!(current.text().as_deref(), Some("~$0.75"));
        let january = estimate_request_cost(
            &record,
            Provider::OpenCode,
            None,
            None,
            PricingPeriod::JanuaryRates,
        );
        assert_cost(january.amount(), 1.5);
        assert_eq!(january.text().as_deref(), Some("~$1.50"));
        assert_eq!(record, saved, "pricing must not modify saved records");
    }

    #[test]
    fn opencode_live_and_mixed_new_catalog_models_keep_display_markers() {
        use crate::acp::live_usage::{LiveSegment, LiveUsage};
        use crate::acp::provider::Provider as AcpProvider;

        let live = |segments: Vec<LiveSegment>| LiveUsage {
            provider: AcpProvider::OpenCode,
            prompts: [(1, segments)].into(),
            ..Default::default()
        };
        let segment = |model_id: &str, input_chars, output_chars| LiveSegment {
            model_id: Some(model_id.into()),
            input_chars,
            output_chars,
            ..Default::default()
        };
        let estimated = estimate_live_acp_cost(
            &live(vec![segment("opencode/gemini-3.8-flash", 4_000_000, 0)]),
            PricingPeriod::Verified,
        );
        assert_cost(estimated.amount(), 0.75);
        assert_eq!(estimated.text().as_deref(), Some("≈$0.75"));
        let partial = estimate_live_acp_cost(
            &live(vec![
                segment("opencode/gemini-3.8-flash", 4_000_000, 0),
                segment("opencode/unlisted", 4, 0),
            ]),
            PricingPeriod::Verified,
        );
        assert_cost(partial.amount(), 0.75);
        assert_eq!(partial.text().as_deref(), Some("≈$0.75+"));
        let january = estimate_live_acp_cost(
            &live(vec![segment("opencode/gemini-3.8-flash", 4_000_000, 0)]),
            PricingPeriod::JanuaryRates,
        );
        assert_cost(january.amount(), 1.5);
        assert_eq!(january.text().as_deref(), Some("≈$1.50"));

        let record = |turn: &str, id: &str, input| RequestUsageRecord {
            provider: Some("opencode".into()),
            thread_id: Some("thread".into()),
            turn_id: Some(turn.into()),
            model_id: Some(id.into()),
            input_tokens: input,
            cache_write_input_tokens: Some(0),
            ..Default::default()
        };
        let records = [
            record("mixed", "opencode-go/glm-5.4", 1_000_000),
            record("mixed", "opencode/glm-5.3", 1_000_000),
            record("mixed", "opencode-go/beam-contributor", 1_000_000),
            record("unknown", "opencode/unlisted", 1_000_000),
        ];
        let result = estimate_cost_result(
            aggregate_request_usage(&records),
            &records,
            Provider::OpenCode,
            None,
            None,
            PricingPeriod::Verified,
        )
        .unwrap();
        assert_cost(result.amount(), 1.96);
        assert_eq!(result.text().as_deref(), Some("~$1.96+"));
        assert_eq!(result.unpriced_usage.tokens_read, 1_000_000);
        assert_eq!(result.spend_amount(), None);
    }

    #[test]
    fn transcript_usage_widths_keep_known_counts_and_cost_separate() {
        let no_cost = UsageCostResult::default();
        let tokens = StepUsageMetrics::default();
        assert_eq!(transcript_usage_text(tokens, &no_cost, 100), None);
        let tokens = StepUsageMetrics {
            tokens_read: 10200,
            tokens_written: 2300,
            tokens_cached: 8000,
            ..StepUsageMetrics::default()
        };
        assert_eq!(
            transcript_usage_text(tokens, &no_cost, 100).unwrap(),
            "10.2k in · 2.3k out · 8.0k cached"
        );
        assert_eq!(
            transcript_usage_text(tokens, &no_cost, 20).unwrap(),
            "10.2k in · 2.3k out"
        );
        assert_eq!(
            transcript_usage_text(tokens, &no_cost, 12).unwrap(),
            "12.5k tokens"
        );
        assert_eq!(transcript_usage_text(tokens, &no_cost, 5), None);

        let cost = UsageCostResult {
            amount_usd: 0.20,
            priced_requests: 1,
            ..UsageCostResult::default()
        };
        assert_eq!(
            transcript_usage_text(tokens, &cost, 100).unwrap(),
            "$0.20 · 10.2k in · 2.3k out · 8.0k cached"
        );
        assert_eq!(
            transcript_usage_text(tokens, &cost, 30).unwrap(),
            "$0.20 · 10.2k in · 2.3k out"
        );
        assert_eq!(
            transcript_usage_text(tokens, &cost, 20).unwrap(),
            "$0.20 · 12.5k tokens"
        );
        assert_eq!(transcript_usage_text(tokens, &cost, 5).unwrap(), "$0.20");
        assert_eq!(transcript_usage_text(tokens, &cost, 4), None);
        assert_eq!(
            transcript_usage_text(StepUsageMetrics::default(), &cost, 5).unwrap(),
            "$0.20"
        );
        assert_eq!(
            transcript_usage_text(StepUsageMetrics::default(), &cost, 4),
            None
        );

        let marked = UsageCostResult {
            amount_usd: 0.203,
            priced_requests: 1,
            text_estimated: true,
            reported_usd_partial: true,
            ..UsageCostResult::default()
        };
        assert_eq!(
            transcript_usage_text(
                StepUsageMetrics {
                    tokens_read: 10200,
                    ..StepUsageMetrics::default()
                },
                &marked,
                100
            )
            .unwrap(),
            "≈$0.20+ · 10.2k in"
        );
    }

    #[test]
    fn antigravity_exclusive_input_prices_cached_categories_and_long_context() {
        let mut record = request_usage(
            "gemini-3.1-pro-preview",
            "standard",
            150_000,
            60_000,
            Some(0),
            0,
        );
        record.provider = Some("antigravity".into());
        let result = estimate_request_cost(
            &record,
            Provider::Antigravity,
            None,
            None,
            PricingPeriod::Verified,
        );
        assert_cost(result.amount(), 0.624);
        assert_eq!(result.unpriced_usage, StepUsageMetrics::default());
        assert!(!result.is_partial());

        let short = request_usage(
            "gemini-3.1-pro-preview",
            "standard",
            100_000,
            50_000,
            Some(0),
            0,
        );
        let short = estimate_request_cost(
            &short,
            Provider::Antigravity,
            None,
            None,
            PricingPeriod::Verified,
        );
        assert_cost(short.amount(), 0.21);

        let mut cached_exceeds_input =
            request_usage("gemini-4-neon", "standard", 10_000, 50_000, Some(0), 0);
        cached_exceeds_input.provider = Some("antigravity".into());
        let cached_heavy = estimate_request_cost(
            &cached_exceeds_input,
            Provider::Antigravity,
            None,
            None,
            PricingPeriod::Verified,
        );
        assert_cost(cached_heavy.amount(), 0.0375);
        assert!(
            !cached_heavy
                .incomplete_reasons
                .iter()
                .any(|reason| reason == "input_token_categories_exceed_total")
        );

        let mut cache_write_long_context = request_usage(
            "gemini-3.1-pro-preview",
            "standard",
            120_000,
            50_000,
            Some(40_000),
            0,
        );
        cache_write_long_context.provider = Some("antigravity".into());
        let long_with_writes = estimate_request_cost(
            &cache_write_long_context,
            Provider::Antigravity,
            None,
            None,
            PricingPeriod::Verified,
        );
        assert_cost(long_with_writes.amount(), 0.5);
        assert_eq!(long_with_writes.unpriced_usage.tokens_cache_written, 40_000);
        assert_eq!(long_with_writes.unpriced_usage.tokens_read, 40_000);
    }

    #[test]
    fn antigravity_legacy_aggregate_only_matches_new_request_pricing_and_display() {
        let legacy_usage = StepUsageMetrics {
            tokens_read: 80_000,
            tokens_written: 10_000,
            tokens_cached: 20_000,
            ..Default::default()
        };
        let mut legacy = step(
            Some(HarnessKind::Antigravity),
            Some("antigravity"),
            Some("gemini-4-neon"),
            None,
            legacy_usage,
        );
        legacy.request_usage = Vec::new();
        let mut current = legacy.clone();
        current.usage = StepUsageMetrics {
            tokens_read: 100_000,
            tokens_written: 10_000,
            tokens_cached: 20_000,
            ..Default::default()
        };
        current.request_usage = vec![RequestUsageRecord {
            provider: Some("antigravity".into()),
            model: Some("gemini-4-neon".into()),
            input_tokens: 80_000,
            output_tokens: 10_000,
            cached_input_tokens: 20_000,
            cache_write_input_tokens: Some(0),
            ..Default::default()
        }];
        let legacy_cost = estimate_step_cost_result_at(&legacy, PricingPeriod::Verified).unwrap();
        let current_cost = estimate_step_cost_result_at(&current, PricingPeriod::Verified).unwrap();
        assert_cost(legacy_cost.amount(), 0.393);
        assert_cost(current_cost.amount(), 0.393);
        assert!(
            !legacy_cost
                .incomplete_reasons
                .iter()
                .any(|reason| reason == "request_usage_exceeds_aggregate")
        );
        assert_eq!(main_step_usage(&legacy).unwrap().tokens_read, 100_000);
        assert_eq!(main_step_usage(&current).unwrap().tokens_read, 100_000);
        let tokens = step_attempt_tokens(&legacy);
        assert_eq!(tokens.input.value, Some(100_000));
        assert_eq!(tokens.cached.value, Some(20_000));
    }

    #[test]
    fn antigravity_legacy_saved_records_do_not_flag_exceeds_or_double_count_display() {
        let mut step = step(
            Some(HarnessKind::Antigravity),
            Some("antigravity"),
            Some("gemini-4-neon"),
            None,
            StepUsageMetrics {
                tokens_read: 80_000,
                tokens_written: 10_000,
                tokens_cached: 20_000,
                ..Default::default()
            },
        );
        step.request_usage = vec![RequestUsageRecord {
            provider: Some("antigravity".into()),
            model: Some("gemini-4-neon".into()),
            input_tokens: 80_000,
            output_tokens: 10_000,
            cached_input_tokens: 20_000,
            cache_write_input_tokens: Some(0),
            ..Default::default()
        }];
        let cost = estimate_step_cost_result_at(&step, PricingPeriod::Verified).unwrap();
        assert_cost(cost.amount(), 0.393);
        assert!(
            !cost
                .incomplete_reasons
                .iter()
                .any(|reason| reason == "request_usage_exceeds_aggregate")
        );
        assert_eq!(main_step_usage(&step).unwrap().tokens_read, 100_000);
        assert_eq!(step_token_usage(&step).unwrap().tokens_read, 100_000);
        assert_eq!(step_attempt_tokens(&step).input.value, Some(100_000));

        // Corrupt aggregates below the raw represented input must still flag exceedance,
        // even when cached tokens exceed tokens_read.
        let mut corrupt = step.clone();
        corrupt.usage.tokens_read = 10_000;
        corrupt.usage.tokens_cached = 200_000;
        let corrupt_cost = estimate_step_cost_result_at(&corrupt, PricingPeriod::Verified).unwrap();
        assert!(
            corrupt_cost
                .incomplete_reasons
                .iter()
                .any(|reason| reason == "request_usage_exceeds_aggregate")
        );
    }

    #[test]
    fn mixed_provider_step_prices_each_turn_with_its_own_provider() {
        let turns = vec![
            RequestUsageRecord {
                provider: Some("antigravity".into()),
                thread_id: Some("t".into()),
                turn_id: Some("agy".into()),
                model: Some("gemini-4-neon".into()),
                input_tokens: 1_000_000,
                cache_write_input_tokens: Some(0),
                ..Default::default()
            },
            RequestUsageRecord {
                provider: Some("openai".into()),
                thread_id: Some("t".into()),
                turn_id: Some("codex".into()),
                model: Some("gpt-5.4-mini".into()),
                input_tokens: 1_000_000,
                cache_write_input_tokens: Some(0),
                ..Default::default()
            },
            RequestUsageRecord {
                provider: Some(muse::BACKEND.into()),
                thread_id: Some("t".into()),
                turn_id: Some("muse".into()),
                model_id: Some("muse-ember-1.1".into()),
                input_tokens: 1_000_000,
                reported_turn_usd: Some(0.into()),
                ..Default::default()
            },
            RequestUsageRecord {
                provider: Some("claude".into()),
                thread_id: Some("t".into()),
                turn_id: Some("claude".into()),
                model_id: Some("claude-opus-4-6".into()),
                input_tokens: 100_000,
                reported_turn_usd: serde_json::Number::from_f64(0.5),
                ..Default::default()
            },
            RequestUsageRecord {
                provider: Some("opencode".into()),
                thread_id: Some("t".into()),
                turn_id: Some("oc-go".into()),
                model_id: Some("opencode-go/gpt-6-luna".into()),
                input_tokens: 1_000_000,
                cache_write_input_tokens: Some(0),
                reported_turn_usd: Some(0.into()),
                ..Default::default()
            },
            RequestUsageRecord {
                provider: Some("opencode".into()),
                thread_id: Some("t".into()),
                turn_id: Some("oc-paid".into()),
                model_id: Some("opencode/gpt-6-luna".into()),
                input_tokens: 1_000_000,
                cache_write_input_tokens: Some(0),
                reported_turn_usd: serde_json::Number::from_f64(1.25),
                ..Default::default()
            },
        ];
        let aggregate = StepUsageMetrics {
            tokens_read: 5_100_000,
            ..Default::default()
        };
        for (harness, actual_provider, model) in [
            (HarnessKind::OpenCode, "opencode", "opencode-go/gpt-6-luna"),
            (HarnessKind::Codex, "openai", "gpt-5.4-mini"),
        ] {
            let mut mixed = step(
                Some(harness),
                Some(actual_provider),
                Some(model),
                None,
                aggregate,
            );
            mixed.request_usage = turns.clone();
            let cost = estimate_step_cost_result_at(&mixed, PricingPeriod::Verified).unwrap();
            // 3.00 (agy) + 0.75 (codex) + 0.07 (muse) + 0.50 (claude) + 0.20 (oc-go >272k) + 1.25 (oc-paid)
            assert_cost(cost.amount(), 5.77);
        }

        // Legacy OpenCode upstream "openai" prefix must stay OpenCode and never use direct OpenAI rates.
        let legacy_openai = RequestUsageRecord {
            provider: Some("openai".into()),
            model_id: Some("openai/gpt-6-luna".into()),
            input_tokens: 1_000_000,
            cached_input_tokens: 200_000,
            cache_write_input_tokens: Some(50_000),
            ..Default::default()
        };
        let legacy_cost = estimate_request_cost(
            &legacy_openai,
            Provider::OpenCode,
            None,
            None,
            PricingPeriod::Verified,
        );
        assert_eq!(legacy_cost.amount(), None);
        assert_eq!(legacy_cost.unpriced_usage.tokens_read, 1_250_000);
    }

    #[test]
    fn codex_retried_step_keeps_unrecorded_earlier_attempt_unpriced() {
        let mut with_requests = step(
            Some(HarnessKind::Codex),
            Some("openai"),
            Some("gpt-5.4-mini"),
            None,
            StepUsageMetrics {
                tokens_read: 1_500_000,
                ..Default::default()
            },
        );
        with_requests.attempts = 2;
        with_requests.request_usage = vec![RequestUsageRecord {
            provider: Some("openai".into()),
            model: Some("gpt-5.4-mini".into()),
            service_tier: Some("standard".into()),
            input_tokens: 1_000_000,
            cache_write_input_tokens: Some(0),
            ..Default::default()
        }];
        let cost = main_step_cost(&with_requests, PricingPeriod::Verified).unwrap();
        assert_cost(cost.amount(), 0.75);
        assert_eq!(cost.unpriced_usage.tokens_read, 500_000);
        assert!(cost.is_partial());

        let mut without_requests = step(
            Some(HarnessKind::Codex),
            Some("openai"),
            Some("gpt-5.4-mini"),
            None,
            StepUsageMetrics {
                tokens_read: 1_500_000,
                ..Default::default()
            },
        );
        without_requests.attempts = 2;
        without_requests
            .latest_harness_invocation
            .as_mut()
            .unwrap()
            .usage = StepUsageMetrics {
            tokens_read: 1_000_000,
            ..Default::default()
        };
        let cost = main_step_cost(&without_requests, PricingPeriod::Verified).unwrap();
        assert_cost(cost.amount(), 0.75);
        assert_eq!(cost.unpriced_usage.tokens_read, 500_000);
        assert!(cost.is_partial());
    }

    #[test]
    fn usage_tokens_preserves_missing_flags_and_normalizes_exclusive_providers() {
        use crate::acp::live_usage::{LiveSegment, LiveUsage};
        use crate::acp::provider::Provider as AcpProvider;
        let missing = RequestUsageRecord {
            provider: Some("claude".into()),
            input_tokens: 50,
            output_tokens: 25,
            incomplete_reasons: vec![
                "input_tokens_missing".into(),
                "output_tokens_missing".into(),
            ],
            ..Default::default()
        };
        let tokens = usage_tokens_for_provider(
            StepUsageMetrics::default(),
            std::slice::from_ref(&missing),
            Provider::Anthropic,
        );
        assert_eq!(tokens.input.value, None);
        assert_eq!(tokens.output.value, None);

        // Legacy upstream-prefixed OpenCode records normalize aggregate and request reads.
        let legacy_oc = RequestUsageRecord {
            provider: Some("anthropic".into()),
            model_id: Some("anthropic/claude-sonnet-4-6".into()),
            input_tokens: 1_000,
            cached_input_tokens: 400,
            cache_write_input_tokens: Some(100),
            output_tokens: 50,
            ..Default::default()
        };
        let legacy_aggregate = StepUsageMetrics {
            tokens_read: 1_000,
            tokens_cached: 400,
            tokens_cache_written: 100,
            tokens_written: 50,
            ..Default::default()
        };
        let oc_tokens = usage_tokens_for_provider(
            legacy_aggregate,
            std::slice::from_ref(&legacy_oc),
            Provider::OpenCode,
        );
        assert_eq!(oc_tokens.input.value, Some(1_500));
        assert_eq!(oc_tokens.cached.value, Some(400));
        let normalized = normalize_aggregate_usage(
            legacy_aggregate,
            std::slice::from_ref(&legacy_oc),
            Provider::OpenCode,
        );
        assert_eq!(normalized.tokens_read, 1_500);

        for provider in [AcpProvider::OpenCode, AcpProvider::Antigravity] {
            let live = LiveUsage {
                provider,
                prompts: [(
                    1,
                    vec![LiveSegment {
                        model: Some("unknown-model".into()),
                        input_chars: 400,
                        cached_input_tokens: 500,
                        cache_write_input_tokens: Some(200),
                        ..Default::default()
                    }],
                )]
                .into(),
                ..Default::default()
            };
            let live_tokens = estimate_live_acp_tokens(&live);
            assert_eq!(live_tokens.input.value, Some(800));
            assert!(live_tokens.input.estimated);
            let live_cost = estimate_live_acp_cost(&live, PricingPeriod::Verified);
            assert_eq!(live_cost.unpriced_usage.tokens_read, 800);
        }
    }

    #[test]
    fn free_tier_partial_cache_writes_preserve_zero_price() {
        let free = RequestUsageRecord {
            provider: Some("antigravity".into()),
            model: Some("gemini-3-flash-preview".into()),
            service_tier: Some("free".into()),
            input_tokens: 1_000,
            cache_write_input_tokens: Some(100),
            output_tokens: 50,
            ..Default::default()
        };
        let cost = estimate_request_cost(
            &free,
            Provider::Antigravity,
            None,
            None,
            PricingPeriod::Verified,
        );
        assert_cost(cost.amount(), 0.0);
        assert_eq!(cost.text().as_deref(), Some("~$0.00+"));
        assert_eq!(cost.unpriced_usage.tokens_cache_written, 100);
        assert_eq!(cost.unpriced_usage.tokens_read, 100);
    }

    #[test]
    fn copilot_exact_vendor_ids_live_reconciliation_and_mixed_formatting() {
        use crate::acp::live_usage::{LiveSegment, LiveUsage};
        use crate::acp::provider::Provider as AcpProvider;
        let copilot_record = |id: &str, tier: Option<&str>| RequestUsageRecord {
            provider: Some("copilot".into()),
            model_id: Some(id.into()),
            service_tier: tier.map(str::to_owned),
            copilot_provenance: Some("acp/assistant.usage".into()),
            input_tokens: 100_000,
            output_tokens: 10_000,
            cache_write_input_tokens: Some(0),
            ..Default::default()
        };
        for (id, tier) in [
            ("gpt-5.4-mini", None),
            ("gpt-5.4-mini", Some("auto")),
            ("gpt-5.4-mini", Some("default")),
            ("claude-opus-4-6", None),
            ("claude-sonnet-4-6", Some("default")),
            ("claude-haiku-4-5", Some("auto")),
            ("gemini-4-neon", None),
            ("gemini-3.1-pro-preview", Some("default")),
        ] {
            let cost = estimate_request_cost(
                &copilot_record(id, tier),
                Provider::Copilot,
                None,
                None,
                PricingPeriod::Verified,
            );
            assert!(cost.amount().is_some(), "{id} tier={tier:?}");
            assert!(
                !cost
                    .incomplete_reasons
                    .iter()
                    .any(|r| r == "service_tier_unresolved"),
                "{id} tier={tier:?}"
            );
        }
        for rejected in [
            "custom/claude-opus-4-6",
            "Claude-Opus-4-6",
            "claude-opus-4.6",
            "opus",
            "sonnet",
            "haiku",
            "claude-opus",
            "Default (Opus)",
            "gemini-4-neon-high",
            "gemini-3.1-pro-preview-high",
        ] {
            let cost = estimate_request_cost(
                &copilot_record(rejected, None),
                Provider::Copilot,
                None,
                None,
                PricingPeriod::Verified,
            );
            assert_eq!(cost.amount(), None, "{rejected}");
        }

        let live = |model_id: &str, reported_usd, final_usd| LiveUsage {
            provider: AcpProvider::Copilot,
            prompts: [(
                1,
                vec![LiveSegment {
                    model_id: Some(model_id.into()),
                    copilot_provenance: Some("acp/assistant.usage".into()),
                    input_tokens: Some(100_000),
                    output_tokens: Some(10_000),
                    cache_write_input_tokens: Some(0),
                    copilot_nano_aiu: Some(250_000_000),
                    copilot_premium_requests: Some(2.into()),
                    ..Default::default()
                }],
            )]
            .into(),
            reported_usd,
            reported_usd_final: final_usd,
            ..Default::default()
        };
        let sub_zero = estimate_live_acp_cost(
            &live("gpt-5.4-mini", Some(0.0), true),
            PricingPeriod::Verified,
        );
        assert_cost(sub_zero.amount(), 0.12);
        assert_eq!(sub_zero.spend_amount(), Some(0.0));
        assert_eq!(sub_zero.copilot.usd, None);
        assert!(sub_zero.copilot.estimate.is_some());
        assert_eq!(
            sub_zero.text().as_deref(),
            Some("~$0.12 · 0.25 AI credits · 2 premium requests")
        );

        let unpriceable_zero = estimate_live_acp_cost(
            &live("unknown-model", Some(0.0), true),
            PricingPeriod::Verified,
        );
        assert_eq!(unpriceable_zero.amount(), None);
        assert_eq!(unpriceable_zero.spend_amount(), Some(0.0));
        assert_eq!(
            unpriceable_zero.text().as_deref(),
            Some("0.25 AI credits · 2 premium requests")
        );

        let live_positive_final = estimate_live_acp_cost(
            &live("gpt-5.4-mini", Some(1.0), true),
            PricingPeriod::Verified,
        );
        assert_eq!(
            live_positive_final.text().as_deref(),
            Some("charged $1.0000 · 0.25 AI credits · 2 premium requests · API estimate $0.1200")
        );

        let live_partial_positive = estimate_live_acp_cost(
            &live("gpt-5.4-mini", Some(1.0), false),
            PricingPeriod::Verified,
        );
        assert_eq!(live_partial_positive.copilot.usd, None);
        assert_eq!(
            live_partial_positive.text().as_deref(),
            Some("$1.00+ · 0.25 AI credits · 2 premium requests")
        );

        // Mixed-turn pure Copilot (charged + estimated) preserves ~ and never double-states USD.
        let mut mixed_copilot = live_positive_final.clone();
        mixed_copilot.merge(sub_zero.clone());
        assert_eq!(
            mixed_copilot.text().as_deref(),
            Some("~$1.12 · 0.5 AI credits · 4 premium requests")
        );

        // Mixed-provider (Copilot + Codex) prefixes Copilot counters without repeating USD.
        let mut mixed_provider = live_positive_final;
        let codex = estimate_request_cost(
            &request_usage("gpt-5.4-mini", "standard", 1_000_000, 0, Some(0), 0),
            Provider::OpenAi,
            None,
            None,
            PricingPeriod::Verified,
        );
        mixed_provider.merge(codex);
        assert_eq!(
            mixed_provider.text().as_deref(),
            Some("$1.75 · Copilot 0.25 AI credits · 2 premium requests")
        );
    }

    #[test]
    fn muse_partial_cache_writes_keep_known_subtotal_and_all_unpriced_stays_unknown() {
        let partial = RequestUsageRecord {
            provider: Some(muse::BACKEND.into()),
            model_id: Some("muse-ember-1.1".into()),
            input_tokens: 1_000,
            cached_input_tokens: 200,
            cache_write_input_tokens: Some(300),
            output_tokens: 100,
            ..Default::default()
        };
        let cost = estimate_request_cost(
            &partial,
            Provider::Muse,
            None,
            None,
            PricingPeriod::Verified,
        );
        assert_cost(cost.amount(), 0.000_070_4);
        assert_eq!(
            cost.unpriced_usage,
            StepUsageMetrics {
                tokens_read: 300,
                tokens_cache_written: 300,
                ..Default::default()
            }
        );
        assert_eq!(cost.text().as_deref(), Some("~<$0.01+"));
        let all_unpriced = RequestUsageRecord {
            provider: Some(muse::BACKEND.into()),
            model_id: Some("muse-ember-1.1".into()),
            input_tokens: 300,
            cache_write_input_tokens: Some(300),
            ..Default::default()
        };
        let cost = estimate_request_cost(
            &all_unpriced,
            Provider::Muse,
            None,
            None,
            PricingPeriod::Verified,
        );
        assert_eq!(cost.amount(), None);
        assert_eq!(cost.unpriced_usage.tokens_cache_written, 300);
        assert_eq!(cost.unpriced_usage.tokens_read, 300);
    }

    #[test]
    fn copilot_subscription_zero_keeps_catalog_estimate_and_counters() {
        let record = RequestUsageRecord {
            provider: Some("copilot".into()),
            model_id: Some("gpt-5.4-mini".into()),
            copilot_provenance: Some("acp/assistant.usage".into()),
            input_tokens: 1_000,
            output_tokens: 100,
            cache_write_input_tokens: Some(0),
            reported_turn_usd: Some(0.into()),
            copilot_nano_aiu: Some(250_000_000),
            copilot_premium_requests: Some(2.into()),
            ..Default::default()
        };
        let cost = estimate_cost_result(
            record.usage(),
            std::slice::from_ref(&record),
            Provider::Copilot,
            None,
            None,
            PricingPeriod::Verified,
        )
        .unwrap();
        assert_cost(cost.amount(), 0.0012);
        assert_eq!(cost.spend_amount(), Some(0.0));
        assert!(cost.catalog_estimated);
        assert_eq!(cost.copilot.usd, None);
        assert!(cost.copilot.estimate.is_some());
        assert_eq!(
            cost.text().as_deref(),
            Some("~<$0.01 · 0.25 AI credits · 2 premium requests")
        );
        let unpriceable = RequestUsageRecord {
            provider: Some("copilot".into()),
            model_id: Some("unknown-model".into()),
            copilot_provenance: Some("acp/assistant.usage".into()),
            input_tokens: 1_000,
            reported_turn_usd: Some(0.into()),
            copilot_nano_aiu: Some(250_000_000),
            ..Default::default()
        };
        let cost = estimate_cost_result(
            unpriceable.usage(),
            std::slice::from_ref(&unpriceable),
            Provider::Copilot,
            None,
            None,
            PricingPeriod::Verified,
        )
        .unwrap();
        assert_eq!(cost.amount(), None);
        assert_eq!(cost.spend_amount(), Some(0.0));
        assert_eq!(cost.text().as_deref(), Some("0.25 AI credits"));
    }

    #[test]
    fn claude_default_labels_and_reported_charge_take_precedence() {
        use crate::acp::live_usage::{LiveSegment, LiveUsage};
        use crate::acp::provider::Provider as AcpProvider;
        let live = |model: &str, reported_usd, final_usd| LiveUsage {
            provider: AcpProvider::Claude,
            prompts: [(
                1,
                vec![LiveSegment {
                    model: Some(model.into()),
                    input_chars: 40_000,
                    ..Default::default()
                }],
            )]
            .into(),
            reported_usd,
            reported_usd_final: final_usd,
            ..Default::default()
        };
        for model in [
            "Default (Opus)",
            "default (opus)",
            "Default (Opus 4.6)",
            "Default (Sonnet)",
            "Default (Haiku)",
        ] {
            let cost = estimate_live_acp_cost(&live(model, None, false), PricingPeriod::Verified);
            assert!(cost.amount().is_some(), "{model}");
            assert_ne!(
                cost.amount(),
                estimate_live_acp_cost(
                    &live("Default (recommended)", None, false),
                    PricingPeriod::Verified
                )
                .amount(),
                "{model}"
            );
        }
        assert_eq!(
            estimate_live_acp_cost(
                &live("Default (recommended)", None, false),
                PricingPeriod::Verified
            )
            .amount(),
            None
        );
        assert_eq!(
            estimate_live_acp_cost(
                &live("Default (Opus)", Some(0.5), true),
                PricingPeriod::Verified
            )
            .text()
            .as_deref(),
            Some("$0.50")
        );
        let record = RequestUsageRecord {
            provider: Some("claude".into()),
            model_id: Some("claude-opus-4-6".into()),
            input_tokens: 100_000,
            output_tokens: 1_000,
            reported_turn_usd: serde_json::Number::from_f64(0.5),
            ..Default::default()
        };
        let cost = estimate_cost_result(
            record.usage(),
            std::slice::from_ref(&record),
            Provider::Anthropic,
            None,
            None,
            PricingPeriod::Verified,
        )
        .unwrap();
        assert_eq!(cost.amount(), Some(0.5));
        assert_eq!(cost.text().as_deref(), Some("$0.50"));
    }

    #[test]
    fn opencode_background_turns_reconcile_reported_charges_and_go_zero() {
        let base = |turn: &str, id: &str, provider: Option<&str>| RequestUsageRecord {
            provider: provider.map(str::to_owned),
            thread_id: Some("thread".into()),
            turn_id: Some(turn.into()),
            model_id: Some(id.into()),
            input_tokens: 1_000_000,
            cache_write_input_tokens: Some(0),
            ..Default::default()
        };
        let mut positive = base("a", "opencode-go/gpt-6-luna", Some("opencode"));
        positive.reported_turn_usd = serde_json::Number::from_f64(2.0);
        let mut go_zero = base("b", "opencode-go/gpt-6-luna", Some("opencode"));
        go_zero.reported_turn_usd = Some(0.into());
        let mut console_zero = base("c", "opencode/gpt-6-luna", Some("opencode"));
        console_zero.reported_turn_usd = Some(0.into());
        let mut partial = base("d", "opencode-go/deepseek-v4.1-flash", Some("opencode"));
        partial.reported_turn_usd_partial = serde_json::Number::from_f64(0.03);
        let empty = RequestUsageRecord {
            thread_id: Some("thread".into()),
            turn_id: Some("empty".into()),
            ..Default::default()
        };
        let records = [positive, go_zero, console_zero, partial, empty];
        let turns = estimate_background_usage_turns(&records, PricingPeriod::Verified);
        assert_eq!(turns.len(), 4);
        assert_eq!(turns[0].cost.amount(), Some(2.0));
        assert_eq!(turns[1].cost.spend_amount(), Some(0.0));
        assert!(turns[1].cost.amount().is_some());
        assert_eq!(turns[2].cost.amount(), Some(0.0));
        assert_eq!(turns[2].cost.spend_amount(), Some(0.0));
        assert_eq!(turns[3].cost.text().as_deref(), Some("$0.03+"));
        assert_eq!(turns[1].usage.tokens_read, 1_000_000);
    }
}
