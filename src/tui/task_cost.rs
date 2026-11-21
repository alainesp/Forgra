mod openai;
pub(in crate::tui) use openai::PricingPeriod;

use crate::artifacts::{
    HarnessInvocationAudit, RequestUsageRecord, StepTaskMetadata, StepUsageMetrics,
};
use crate::workflows::types::HarnessKind;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Provider {
    OpenAi,
    Anthropic,
    OpenCodeZen,
}

#[derive(Debug, Clone, Copy)]
struct TokenRates {
    input_per_million: f64,
    cached_input_per_million: Option<f64>,
    cache_write_input_per_million: Option<f64>,
    output_per_million: f64,
    cache_write_12h_per_million: Option<f64>,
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
            cache_write_12h_per_million: None,
            output_per_million,
        }
    }

    const fn without_cached_input(input_per_million: f64, output_per_million: f64) -> Self {
        Self {
            input_per_million,
            cached_input_per_million: None,
            cache_write_input_per_million: None,
            cache_write_12h_per_million: None,
            output_per_million,
        }
    }

    const fn with_cache_writes(
        input_per_million: f64,
        cached_input_per_million: f64,
        cache_write_input_per_million: f64,
        cache_write_12h_per_million: f64,
        output_per_million: f64,
    ) -> Self {
        Self {
            input_per_million,
            cached_input_per_million: Some(cached_input_per_million),
            cache_write_input_per_million: Some(cache_write_input_per_million),
            cache_write_12h_per_million: Some(cache_write_12h_per_million),
            output_per_million,
        }
    }

    fn scaled(self, scale: f64) -> Self {
        Self {
            input_per_million: self.input_per_million * scale,
            cached_input_per_million: self.cached_input_per_million.map(|rate| rate * scale),
            cache_write_input_per_million: self
                .cache_write_input_per_million
                .map(|rate| rate * scale),
            output_per_million: self.output_per_million * scale,
            cache_write_12h_per_million: self.cache_write_12h_per_million.map(|rate| rate * scale),
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct PriceTier {
    input_token_threshold: u64,
    rates: TokenRates,
}

#[derive(Debug, Clone, Copy)]
struct ModelPrice {
    providers: &'static [Provider],
    aliases: &'static [&'static str],
    rates: TokenRates,
    tiers: &'static [PriceTier],
}

impl ModelPrice {
    fn supports_provider(self, provider: Provider) -> bool {
        self.providers.contains(&provider)
    }

    fn rates_for_usage(self, usage: StepUsageMetrics) -> TokenRates {
        self.tiers
            .iter()
            .filter(|tier| usage.tokens_read > tier.input_token_threshold)
            .map(|tier| tier.rates)
            .next_back()
            .unwrap_or(self.rates)
    }
}

const ANTHROPIC_PROVIDER: &[Provider] = &[Provider::Anthropic];
const OPENCODE_PROVIDER: &[Provider] = &[Provider::OpenCodeZen];
const ANTHROPIC_OPENCODE_PROVIDERS: &[Provider] = &[Provider::Anthropic, Provider::OpenCodeZen];

const GPT_55_LONG_CONTEXT: &[PriceTier] = &[PriceTier {
    input_token_threshold: 272_000,
    rates: TokenRates::new(10.00, 1.00, 45.00),
}];
const GPT_54_LONG_CONTEXT: &[PriceTier] = &[PriceTier {
    input_token_threshold: 272_000,
    rates: TokenRates::new(5.00, 0.50, 22.50),
}];
const CLAUDE_SONNET_LONG_CONTEXT: &[PriceTier] = &[PriceTier {
    input_token_threshold: 200_000,
    rates: TokenRates::new(6.00, 0.60, 22.50),
}];
const CLAUDE_OPUS_LONG_CONTEXT: &[PriceTier] = &[PriceTier {
    input_token_threshold: 200_000,
    rates: TokenRates::new(30.00, 3.00, 112.50),
}];
const GEMINI_3_PRO_LONG_CONTEXT: &[PriceTier] = &[PriceTier {
    input_token_threshold: 200_000,
    rates: TokenRates::new(4.00, 0.400, 18.00),
}];

const MODEL_PRICES: &[ModelPrice] = &[
    ModelPrice {
        providers: OPENCODE_PROVIDER,
        aliases: &["gpt-5.6-sol"],
        rates: TokenRates::new(5.00, 0.50, 30.00),
        tiers: &[],
    },
    ModelPrice {
        providers: OPENCODE_PROVIDER,
        aliases: &["gpt-5.6-terra"],
        rates: TokenRates::new(2.50, 0.25, 15.00),
        tiers: &[],
    },
    ModelPrice {
        providers: OPENCODE_PROVIDER,
        aliases: &["gpt-5.6-luna"],
        rates: TokenRates::new(1.00, 0.10, 6.00),
        tiers: &[],
    },
    ModelPrice {
        providers: OPENCODE_PROVIDER,
        aliases: &["gpt-5.5"],
        rates: TokenRates::new(5.00, 0.50, 30.00),
        tiers: GPT_55_LONG_CONTEXT,
    },
    ModelPrice {
        providers: OPENCODE_PROVIDER,
        aliases: &["gpt-5.4"],
        rates: TokenRates::new(2.50, 0.25, 15.00),
        tiers: GPT_54_LONG_CONTEXT,
    },
    ModelPrice {
        providers: OPENCODE_PROVIDER,
        aliases: &["gpt-5.4-mini"],
        rates: TokenRates::new(0.75, 0.075, 4.50),
        tiers: &[],
    },
    ModelPrice {
        providers: OPENCODE_PROVIDER,
        aliases: &["gpt-5.4-nano"],
        rates: TokenRates::new(0.20, 0.02, 1.25),
        tiers: &[],
    },
    ModelPrice {
        providers: OPENCODE_PROVIDER,
        aliases: &["gpt-5.3-codex"],
        rates: TokenRates::new(1.75, 0.175, 14.00),
        tiers: &[],
    },
    ModelPrice {
        providers: ANTHROPIC_OPENCODE_PROVIDERS,
        aliases: &["claude-fable-5", "fable-5", "fable"],
        rates: TokenRates::new(10.00, 1.00, 50.00),
        tiers: &[],
    },
    ModelPrice {
        providers: ANTHROPIC_OPENCODE_PROVIDERS,
        aliases: &["claude-mythos-5", "mythos-5", "mythos"],
        rates: TokenRates::new(10.00, 1.00, 50.00),
        tiers: &[],
    },
    ModelPrice {
        providers: ANTHROPIC_OPENCODE_PROVIDERS,
        aliases: &[
            "claude-opus-4.8",
            "claude-opus-4-8",
            "opus-4.8",
            "opus-4-8",
            "opus",
        ],
        rates: TokenRates::new(5.00, 0.50, 25.00),
        tiers: &[],
    },
    ModelPrice {
        providers: ANTHROPIC_OPENCODE_PROVIDERS,
        aliases: &[
            "claude-opus-4.7",
            "claude-opus-4-7",
            "opus-4.7",
            "opus-4-7",
            "claude-opus-4.6",
            "claude-opus-4-6",
            "opus-4.6",
            "opus-4-6",
        ],
        rates: TokenRates::new(5.00, 0.50, 25.00),
        tiers: &[],
    },
    ModelPrice {
        providers: ANTHROPIC_PROVIDER,
        aliases: &[
            "claude-opus-4.1",
            "claude-opus-4-1",
            "opus-4.1",
            "opus-4-1",
            "claude-opus-4",
            "opus-4",
        ],
        rates: TokenRates::new(15.00, 1.50, 75.00),
        tiers: CLAUDE_OPUS_LONG_CONTEXT,
    },
    ModelPrice {
        providers: ANTHROPIC_OPENCODE_PROVIDERS,
        aliases: &[
            "claude-sonnet-4.6",
            "claude-sonnet-4-6",
            "sonnet-4.6",
            "sonnet-4-6",
            "sonnet",
        ],
        rates: TokenRates::new(3.00, 0.30, 15.00),
        tiers: &[],
    },
    ModelPrice {
        providers: ANTHROPIC_PROVIDER,
        aliases: &[
            "claude-sonnet-4.5",
            "claude-sonnet-4-5",
            "sonnet-4.5",
            "sonnet-4-5",
            "claude-sonnet-4",
            "sonnet-4",
            "claude-sonnet-3.7",
            "claude-sonnet-3-7",
            "sonnet-3.7",
            "sonnet-3-7",
        ],
        rates: TokenRates::new(3.00, 0.30, 15.00),
        tiers: CLAUDE_SONNET_LONG_CONTEXT,
    },
    ModelPrice {
        providers: ANTHROPIC_OPENCODE_PROVIDERS,
        aliases: &[
            "claude-haiku-4.5",
            "claude-haiku-4-5",
            "haiku-4.5",
            "haiku-4-5",
            "haiku",
        ],
        rates: TokenRates::new(1.00, 0.10, 5.00),
        tiers: &[],
    },
    ModelPrice {
        providers: ANTHROPIC_PROVIDER,
        aliases: &[
            "claude-haiku-3.5",
            "claude-haiku-3-5",
            "haiku-3.5",
            "haiku-3-5",
        ],
        rates: TokenRates::new(0.80, 0.08, 4.00),
        tiers: &[],
    },
    ModelPrice {
        providers: OPENCODE_PROVIDER,
        aliases: &["gpt-5.5-pro"],
        rates: TokenRates::new(30.00, 30.00, 180.00),
        tiers: &[],
    },
    ModelPrice {
        providers: OPENCODE_PROVIDER,
        aliases: &["gpt-5.4-pro"],
        rates: TokenRates::new(30.00, 30.00, 180.00),
        tiers: &[],
    },
    ModelPrice {
        providers: OPENCODE_PROVIDER,
        aliases: &["gpt-5.3-codex-spark"],
        rates: TokenRates::new(1.75, 0.175, 14.00),
        tiers: &[],
    },
    ModelPrice {
        providers: OPENCODE_PROVIDER,
        aliases: &["gpt-5.2"],
        rates: TokenRates::new(1.75, 0.175, 14.00),
        tiers: &[],
    },
    ModelPrice {
        providers: OPENCODE_PROVIDER,
        aliases: &["gpt-5.2-codex"],
        rates: TokenRates::new(1.75, 0.175, 14.00),
        tiers: &[],
    },
    ModelPrice {
        providers: OPENCODE_PROVIDER,
        aliases: &["gpt-5.1"],
        rates: TokenRates::new(1.07, 0.107, 8.50),
        tiers: &[],
    },
    ModelPrice {
        providers: OPENCODE_PROVIDER,
        aliases: &["gpt-5.1-codex"],
        rates: TokenRates::new(1.07, 0.107, 8.50),
        tiers: &[],
    },
    ModelPrice {
        providers: OPENCODE_PROVIDER,
        aliases: &["gpt-5.1-codex-max"],
        rates: TokenRates::new(1.25, 0.125, 10.00),
        tiers: &[],
    },
    ModelPrice {
        providers: OPENCODE_PROVIDER,
        aliases: &["gpt-5.1-codex-mini"],
        rates: TokenRates::new(0.25, 0.025, 2.00),
        tiers: &[],
    },
    ModelPrice {
        providers: OPENCODE_PROVIDER,
        aliases: &["gpt-5"],
        rates: TokenRates::new(1.07, 0.107, 8.50),
        tiers: &[],
    },
    ModelPrice {
        providers: OPENCODE_PROVIDER,
        aliases: &["gpt-5-codex"],
        rates: TokenRates::new(1.07, 0.107, 8.50),
        tiers: &[],
    },
    ModelPrice {
        providers: OPENCODE_PROVIDER,
        aliases: &["gpt-5-nano"],
        rates: TokenRates::new(0.05, 0.005, 0.40),
        tiers: &[],
    },
    ModelPrice {
        providers: OPENCODE_PROVIDER,
        aliases: &["minimax-m2.7", "minimax-m2-7"],
        rates: TokenRates::new(0.30, 0.06, 1.20),
        tiers: &[],
    },
    ModelPrice {
        providers: OPENCODE_PROVIDER,
        aliases: &["minimax-m2.5", "minimax-m2-5"],
        rates: TokenRates::new(0.30, 0.06, 1.20),
        tiers: &[],
    },
    ModelPrice {
        providers: OPENCODE_PROVIDER,
        aliases: &["glm-5.2", "glm-5-2"],
        rates: TokenRates::new(1.40, 0.26, 4.40),
        tiers: &[],
    },
    ModelPrice {
        providers: OPENCODE_PROVIDER,
        aliases: &["glm-5.1", "glm-5-1"],
        rates: TokenRates::new(1.40, 0.26, 4.40),
        tiers: &[],
    },
    ModelPrice {
        providers: OPENCODE_PROVIDER,
        aliases: &["glm-5"],
        rates: TokenRates::new(1.00, 0.20, 3.20),
        tiers: &[],
    },
    ModelPrice {
        providers: OPENCODE_PROVIDER,
        aliases: &["kimi-k2.6", "kimi-k2-6"],
        rates: TokenRates::new(0.95, 0.16, 4.00),
        tiers: &[],
    },
    ModelPrice {
        providers: OPENCODE_PROVIDER,
        aliases: &["kimi-k2.5", "kimi-k2-5"],
        rates: TokenRates::new(0.60, 0.10, 3.00),
        tiers: &[],
    },
    ModelPrice {
        providers: OPENCODE_PROVIDER,
        aliases: &["qwen3.7-max", "qwen-3.7-max", "qwen3-7-max"],
        rates: TokenRates::new(2.50, 0.50, 7.50),
        tiers: &[],
    },
    ModelPrice {
        providers: OPENCODE_PROVIDER,
        aliases: &["qwen3.7-plus", "qwen-3.7-plus", "qwen3-7-plus"],
        rates: TokenRates::new(0.40, 0.04, 1.60),
        tiers: &[],
    },
    ModelPrice {
        providers: OPENCODE_PROVIDER,
        aliases: &["qwen3.6-plus", "qwen-3.6-plus", "qwen3-6-plus"],
        rates: TokenRates::new(0.50, 0.05, 3.00),
        tiers: &[],
    },
    ModelPrice {
        providers: OPENCODE_PROVIDER,
        aliases: &["qwen3.5-plus", "qwen-3.5-plus", "qwen3-5-plus"],
        rates: TokenRates::new(0.20, 0.02, 1.20),
        tiers: &[],
    },
    ModelPrice {
        providers: OPENCODE_PROVIDER,
        aliases: &["deepseek-v4-pro", "deepseek-v4.0-pro"],
        rates: TokenRates::new(1.74, 0.145, 3.48),
        tiers: &[],
    },
    ModelPrice {
        providers: OPENCODE_PROVIDER,
        aliases: &["deepseek-v4-flash", "deepseek-v4.0-flash"],
        rates: TokenRates::new(0.14, 0.028, 0.28),
        tiers: &[],
    },
    ModelPrice {
        providers: OPENCODE_PROVIDER,
        aliases: &["grok-build-0.1", "grok-build-0-1"],
        rates: TokenRates::new(1.00, 0.20, 2.00),
        tiers: &[],
    },
    ModelPrice {
        providers: OPENCODE_PROVIDER,
        aliases: &["claude-opus-4.1", "claude-opus-4-1", "opus-4.1", "opus-4-1"],
        rates: TokenRates::new(15.00, 1.50, 75.00),
        tiers: CLAUDE_OPUS_LONG_CONTEXT,
    },
    ModelPrice {
        providers: OPENCODE_PROVIDER,
        aliases: &[
            "claude-sonnet-4.5",
            "claude-sonnet-4-5",
            "sonnet-4.5",
            "sonnet-4-5",
            "claude-sonnet-4",
            "sonnet-4",
        ],
        rates: TokenRates::new(3.00, 0.30, 15.00),
        tiers: CLAUDE_SONNET_LONG_CONTEXT,
    },
    ModelPrice {
        providers: OPENCODE_PROVIDER,
        aliases: &["gemini-3.1-pro", "gemini-3-1-pro"],
        rates: TokenRates::new(2.00, 0.20, 12.00),
        tiers: GEMINI_3_PRO_LONG_CONTEXT,
    },
    ModelPrice {
        providers: OPENCODE_PROVIDER,
        aliases: &["gemini-3.5-flash", "gemini-3-5-flash"],
        rates: TokenRates::new(1.50, 0.15, 9.00),
        tiers: &[],
    },
    ModelPrice {
        providers: OPENCODE_PROVIDER,
        aliases: &["gemini-3-flash"],
        rates: TokenRates::new(0.50, 0.05, 3.00),
        tiers: &[],
    },
];

#[derive(Debug, Clone, Default, PartialEq)]
pub(in crate::tui) struct UsageCostResult {
    pub(in crate::tui) amount_usd: f64,
    pub(in crate::tui) incomplete_reasons: Vec<String>,
    pub(in crate::tui) unpriced_usage: StepUsageMetrics,
    priced_requests: usize,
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
        self.amount_usd += other.amount_usd;
        self.priced_requests = self.priced_requests.saturating_add(other.priced_requests);
        self.unpriced_usage
            .saturating_add_assign(other.unpriced_usage);
        for reason in other.incomplete_reasons {
            self.add_incomplete_reason(reason);
        }
    }

    pub(in crate::tui) fn amount(&self) -> Option<f64> {
        (self.priced_requests > 0).then_some(self.amount_usd)
    }

    pub(in crate::tui) fn is_incomplete(&self) -> bool {
        !self.incomplete_reasons.is_empty()
    }

    pub(in crate::tui) fn is_partial(&self) -> bool {
        !self.unpriced_usage.is_empty()
    }

    pub(in crate::tui) fn text(&self) -> Option<String> {
        let mut text = format_usd_estimate(self.amount()?);
        if self.is_incomplete() {
            text.insert(0, '~');
        }
        if self.is_partial() {
            text.push('+');
        }
        Some(text)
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
    let usage = step_token_usage(step)?;
    if let Some(lookup) = CostLookup::from_step(step) {
        lookup.estimate(period)
    } else {
        Some(UsageCostResult {
            unpriced_usage: usage,
            ..UsageCostResult::default()
        })
    }
}

pub(in crate::tui) fn estimate_codex_interactive_cost_result(
    requested_model: Option<&str>,
    requested_service_tier: Option<&str>,
    effective_service_tier: Option<&str>,
    usage: StepUsageMetrics,
    request_usage: &[RequestUsageRecord],
) -> Option<UsageCostResult> {
    estimate_codex_interactive_cost_at(
        requested_model,
        requested_service_tier,
        effective_service_tier,
        usage,
        request_usage,
        PricingPeriod::current(),
    )
}

pub(in crate::tui) fn estimate_codex_interactive_cost_at(
    requested_model: Option<&str>,
    requested_service_tier: Option<&str>,
    effective_service_tier: Option<&str>,
    usage: StepUsageMetrics,
    request_usage: &[RequestUsageRecord],
    period: PricingPeriod,
) -> Option<UsageCostResult> {
    estimate_cost_result(
        usage,
        request_usage,
        Provider::OpenAi,
        requested_model,
        effective_service_tier.or(requested_service_tier),
        period,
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
        if let Some(result) = CostLookup::from_harness_invocation(invocation)
            .and_then(|lookup| lookup.estimate(period))
        {
            total.merge(result);
        } else {
            let usage = if token_usage_present(invocation.usage) {
                invocation.usage
            } else {
                aggregate_request_usage(&invocation.request_usage)
            };
            total.unpriced_usage.saturating_add_assign(usage);
        }
    }
    has_token_usage.then_some(total)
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

fn step_request_usage(step: &StepTaskMetadata) -> &[RequestUsageRecord] {
    if step.request_usage.is_empty() {
        return step
            .latest_harness_invocation
            .as_ref()
            .map_or(&[], |invocation| invocation.request_usage.as_slice());
    }
    &step.request_usage
}

pub(in crate::tui) fn step_token_usage(step: &StepTaskMetadata) -> Option<StepUsageMetrics> {
    if token_usage_present(step.usage) {
        return Some(step.usage);
    }
    if !step.request_usage.is_empty() {
        return Some(aggregate_request_usage(&step.request_usage));
    }
    let invocation = step.latest_harness_invocation.as_ref()?;
    if token_usage_present(invocation.usage) {
        return Some(invocation.usage);
    }
    (!invocation.request_usage.is_empty())
        .then(|| aggregate_request_usage(&invocation.request_usage))
}

fn token_usage_present(usage: StepUsageMetrics) -> bool {
    usage.tokens_read > 0
        || usage.tokens_cached > 0
        || usage.tokens_cache_written > 0
        || usage.tokens_written > 0
}

fn aggregate_request_usage(records: &[RequestUsageRecord]) -> StepUsageMetrics {
    let mut usage = StepUsageMetrics::default();
    for record in records {
        usage.saturating_add_assign(record.usage());
    }
    usage
}

fn provider_from_harness(harness: HarnessKind) -> Option<Provider> {
    match harness.real_kind() {
        HarnessKind::Codex => Some(Provider::OpenAi),
        HarnessKind::Claude => Some(Provider::Anthropic),
        HarnessKind::OpenCode => Some(Provider::OpenCodeZen),
        HarnessKind::Antigravity
        | HarnessKind::FakeCodex
        | HarnessKind::FakeClaude
        | HarnessKind::FakeAntigravity
        | HarnessKind::FakeOpenCode => None,
    }
}

fn provider_from_id(provider: &str) -> Option<Provider> {
    match normalize_model_id(provider).as_str() {
        "openai" | "codex" => Some(Provider::OpenAi),
        "anthropic" | "claude" => Some(Provider::Anthropic),
        "opencode" | "open-code" | "opencode-zen" | "zen" => Some(Provider::OpenCodeZen),
        _ => None,
    }
}

#[derive(Debug, Clone, Copy)]
struct CostLookup<'a> {
    usage: StepUsageMetrics,
    provider: Provider,
    model: Option<&'a str>,
    service_tier: Option<&'a str>,
    request_usage: &'a [RequestUsageRecord],
}

impl<'a> CostLookup<'a> {
    fn from_step(step: &'a StepTaskMetadata) -> Option<Self> {
        let invocation = step.latest_harness_invocation.as_ref();
        Some(Self {
            usage: step_token_usage(step)?,
            provider: lookup_provider(
                invocation.and_then(|invocation| invocation.actual_provider.as_deref()),
                invocation.map(|invocation| invocation.harness),
                step.harness,
            )?,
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

    fn from_harness_invocation(invocation: &'a HarnessInvocationAudit) -> Option<Self> {
        let actual = invocation.actual.as_ref();
        Some(Self {
            usage: if token_usage_present(invocation.usage) {
                invocation.usage
            } else {
                aggregate_request_usage(&invocation.request_usage)
            },
            provider: lookup_provider(
                actual.and_then(|actual| actual.provider.as_deref()),
                Some(invocation.harness),
                None,
            )?,
            model: actual
                .and_then(|actual| actual.model.as_deref())
                .or(invocation.requested_model.as_deref()),
            service_tier: actual
                .and_then(|actual| actual.service_tier.as_deref())
                .or(invocation.requested_service_tier.as_deref()),
            request_usage: &invocation.request_usage,
        })
    }

    fn estimate(self, period: PricingPeriod) -> Option<UsageCostResult> {
        estimate_cost_result(
            self.usage,
            self.request_usage,
            self.provider,
            self.model,
            self.service_tier,
            period,
        )
    }
}

fn lookup_provider(
    actual_provider: Option<&str>,
    invocation_harness: Option<HarnessKind>,
    step_harness: Option<HarnessKind>,
) -> Option<Provider> {
    if let Some(provider) = actual_provider {
        return provider_from_id(provider);
    }
    if let Some(provider) = invocation_harness.and_then(provider_from_harness) {
        return Some(provider);
    }
    step_harness.and_then(provider_from_harness)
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

fn estimate_cost_result(
    usage: StepUsageMetrics,
    request_usage: &[RequestUsageRecord],
    provider: Provider,
    model: Option<&str>,
    service_tier: Option<&str>,
    period: PricingPeriod,
) -> Option<UsageCostResult> {
    if !request_usage.is_empty() {
        let mut total = UsageCostResult::default();
        let mut represented_usage = StepUsageMetrics::default();
        for request in request_usage {
            represented_usage.saturating_add_assign(request.usage());
            total.merge(estimate_request_cost(
                request,
                provider,
                model,
                service_tier,
                period,
            ));
        }
        if token_usage_present(usage) {
            if token_usage_exceeds(represented_usage, usage) {
                total.add_incomplete_reason("request_usage_exceeds_aggregate");
            }
            let residual = token_usage_residual(usage, represented_usage);
            if token_usage_present(residual) {
                total.merge(estimate_request_cost(
                    &aggregate_fallback_record(residual),
                    provider,
                    model,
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
    Some(estimate_request_cost(
        &aggregate_fallback_record(usage),
        provider,
        model,
        service_tier,
        period,
    ))
}

fn aggregate_fallback_record(usage: StepUsageMetrics) -> RequestUsageRecord {
    let cache_write_input_tokens =
        (usage.tokens_cache_written > 0).then_some(usage.tokens_cache_written);
    let mut incomplete_reasons = vec!["request_boundaries_unknown".to_owned()];
    if cache_write_input_tokens.is_none() {
        incomplete_reasons.push("cache_write_tokens_missing".to_owned());
    }
    RequestUsageRecord {
        input_tokens: usage.tokens_read,
        output_tokens: usage.tokens_written,
        cached_input_tokens: usage.tokens_cached,
        cache_write_input_tokens,
        incomplete_reasons,
        ..RequestUsageRecord::default()
    }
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

fn estimate_request_cost(
    request: &RequestUsageRecord,
    provider: Provider,
    fallback_model: Option<&str>,
    fallback_service_tier: Option<&str>,
    period: PricingPeriod,
) -> UsageCostResult {
    let mut result = UsageCostResult::default();
    for reason in &request.incomplete_reasons {
        result.add_incomplete_reason(reason.clone());
    }
    let usage = request.usage();
    let request_input = (!request
        .incomplete_reasons
        .iter()
        .any(|reason| reason == "request_boundaries_unknown"))
    .then_some(request.input_tokens);
    let rates = request
        .model
        .as_deref()
        .or(fallback_model)
        .and_then(|model| {
            if provider == Provider::OpenAi {
                openai::rates_for_request(
                    model,
                    request.service_tier.as_deref().or(fallback_service_tier),
                    request_input,
                    period,
                    &mut result,
                )
            } else {
                let price = price_for_model(provider, model)?;
                Some(if request_input.is_some() {
                    price.rates_for_usage(usage)
                } else {
                    price.rates
                })
            }
        });
    let Some(rates) = rates else {
        result.unpriced_usage = usage;
        return result;
    };
    let cache_writes = request.cache_write_input_tokens.unwrap_or_else(|| {
        result.add_incomplete_reason("cache_write_tokens_missing");
        0
    });
    if cache_writes > 0 && rates.cache_write_12h_per_million != rates.cache_write_input_per_million
    {
        result.add_incomplete_reason("cache_write_retention_assumed_30m");
    }
    if request.cached_input_tokens.saturating_add(cache_writes) > request.input_tokens {
        result.add_incomplete_reason("input_token_categories_exceed_total");
    }
    let ordinary_input = request
        .input_tokens
        .saturating_sub(request.cached_input_tokens)
        .saturating_sub(cache_writes);
    let cached_cost = if request.cached_input_tokens == 0 {
        Some(0.0)
    } else {
        rates
            .cached_input_per_million
            .map(|rate| per_million_cost(request.cached_input_tokens, rate))
    };
    let cache_write_cost = if cache_writes == 0 {
        Some(0.0)
    } else {
        rates
            .cache_write_input_per_million
            .map(|rate| per_million_cost(cache_writes, rate))
    };
    let (Some(cached_cost), Some(cache_write_cost)) = (cached_cost, cache_write_cost) else {
        result.unpriced_usage = usage;
        return result;
    };
    result.amount_usd = per_million_cost(ordinary_input, rates.input_per_million)
        + cached_cost
        + cache_write_cost
        + per_million_cost(request.output_tokens, rates.output_per_million);
    result.priced_requests = 1;
    result
}

fn price_for_model(provider: Provider, model: &str) -> Option<ModelPrice> {
    let model = normalize_model_id(model);
    MODEL_PRICES
        .iter()
        .copied()
        .find(|price| price.supports_provider(provider) && price.matches_model(&model))
}

impl ModelPrice {
    fn matches_model(self, model: &str) -> bool {
        self.aliases.iter().any(|alias| model_matches(alias, model))
    }
}

fn model_matches(alias: &str, model: &str) -> bool {
    let alias = normalize_model_id(alias);
    if model == alias {
        return true;
    }
    if !alias_allows_prefix_match(&alias) {
        return false;
    }
    model
        .strip_prefix(&format!("{alias}-"))
        .is_some_and(|suffix| suffix.chars().next().is_some_and(|ch| ch.is_ascii_digit()))
}

fn alias_allows_prefix_match(alias: &str) -> bool {
    alias.chars().any(|ch| ch.is_ascii_digit())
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
    use time::OffsetDateTime;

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
            retry_state: Default::default(),
            error: None,
            accumulated_elapsed_ms: 0,
            started_at: Some(OffsetDateTime::UNIX_EPOCH),
            completed_at: Some(OffsetDateTime::UNIX_EPOCH),
        }
    }

    fn assert_cost(actual: Option<f64>, expected: f64) {
        let actual = actual.expect("expected cost estimate");
        assert!(
            (actual - expected).abs() < 0.000_001,
            "expected {expected}, got {actual}"
        );
    }

    #[test]
    fn current_openai_models_use_refreshed_rates_and_opencode_prices_stay_unchanged() {
        const CASES: &[(&str, TokenRates)] = &[
            (
                "gpt-6-astra",
                TokenRates::with_cache_writes(10.00, 1.00, 12.50, 25.00, 50.00),
            ),
            (
                "gpt-5.6-sol",
                TokenRates::with_cache_writes(4.00, 0.40, 5.00, 10.00, 20.00),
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
        assert_eq!(
            estimate_usage_cost_usd(uncached_input, Provider::OpenCodeZen, "gpt-6-astra"),
            None
        );
        for (model, expected) in [
            ("gpt-5.6-sol", 0.50),
            ("gpt-5.6-terra", 0.25),
            ("gpt-5.6-luna", 0.10),
        ] {
            assert_cost(
                estimate_usage_cost_usd(uncached_input, Provider::OpenCodeZen, model),
                expected,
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
    fn cache_write_pricing_is_ignored() {
        let usage = StepUsageMetrics {
            tokens_read: 1_000_000,
            tokens_cached: 1_000_000,
            ..StepUsageMetrics::default()
        };
        let step = step(
            Some(HarnessKind::Claude),
            Some("anthropic"),
            Some("sonnet"),
            None,
            usage,
        );

        assert_cost(estimate_step_cost_usd(&step), 0.30);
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
    fn claude_fallback_aliases_do_not_shadow_versioned_model_ids() {
        let usage = StepUsageMetrics {
            tokens_read: 1_000_000,
            ..StepUsageMetrics::default()
        };
        let step = step(
            Some(HarnessKind::Claude),
            Some("anthropic"),
            Some("opus-4.1"),
            None,
            usage,
        );

        assert_cost(estimate_step_cost_usd(&step), 15.00);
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
    fn opencode_zen_gpt_5_2_and_gpt_5_use_distinct_current_rates() {
        let usage = StepUsageMetrics {
            tokens_read: 1_000_000,
            ..StepUsageMetrics::default()
        };
        let gpt_52 = step(
            Some(HarnessKind::OpenCode),
            Some("opencode"),
            Some("gpt-5.2"),
            None,
            usage,
        );
        let gpt_5 = step(
            Some(HarnessKind::OpenCode),
            Some("opencode"),
            Some("gpt-5"),
            None,
            usage,
        );

        assert_cost(estimate_step_cost_usd(&gpt_52), 1.75);
        assert_cost(estimate_step_cost_usd(&gpt_5), 1.07);
    }

    #[test]
    fn gpt_54_mini_has_the_same_standard_rate_at_both_providers() {
        let usage = StepUsageMetrics {
            tokens_read: 1_000_000,
            ..StepUsageMetrics::default()
        };

        assert_cost(
            estimate_usage_cost_usd(usage, Provider::OpenAi, "gpt-5.4-mini"),
            0.75,
        );
        assert_cost(
            estimate_usage_cost_usd(usage, Provider::OpenCodeZen, "gpt-5.4-mini"),
            0.75,
        );
    }

    #[test]
    fn merged_anthropic_opencode_claude_row_prices_both_providers_identically() {
        let usage = StepUsageMetrics {
            tokens_read: 1_000_000,
            ..StepUsageMetrics::default()
        };

        assert_cost(
            estimate_usage_cost_usd(usage, Provider::Anthropic, "claude-sonnet-4.6"),
            3.00,
        );
        assert_cost(
            estimate_usage_cost_usd(usage, Provider::OpenCodeZen, "claude-sonnet-4.6"),
            3.00,
        );
    }

    #[test]
    fn provider_specific_pro_row_still_diverges_for_cached_input_pricing() {
        let usage = StepUsageMetrics {
            tokens_read: 1_000_000,
            tokens_cached: 100_000,
            ..StepUsageMetrics::default()
        };

        assert_eq!(
            estimate_usage_cost_usd(usage, Provider::OpenAi, "gpt-5.5-pro"),
            None
        );
        assert_cost(
            estimate_usage_cost_usd(usage, Provider::OpenCodeZen, "gpt-5.5-pro"),
            30.00,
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
        let records = vec![request_usage(
            "gpt-6-astra",
            "fast",
            100_000,
            20_000,
            Some(10_000),
            5_000,
        )];
        let usage = records[0].usage();
        let mut workflow_step = step(
            Some(HarnessKind::Codex),
            Some("openai"),
            Some("gpt-6-astra"),
            Some("gpt-6-astra"),
            usage,
        );
        workflow_step.request_usage = records.clone();
        let interactive = estimate_codex_interactive_cost_result(
            Some("gpt-6-astra"),
            Some("fast"),
            Some("fast"),
            usage,
            &records,
        )
        .expect("interactive cost");
        let workflow = estimate_step_cost_result(&workflow_step).expect("workflow cost");

        assert_eq!(workflow, interactive);
    }

    #[test]
    fn prices_exact_ids_before_applying_a_dated_family_fallback() {
        for (model, input_price, approximate) in [
            ("openai/gpt-4o-2024-05-13", 5.0, false),
            ("gpt-4o-2024-08-06", 2.5, false),
            ("gpt-4o-2024-11-20", 2.5, false),
            ("gpt-4o-2027-03-02", 2.5, true),
            ("gpt-5.1-codex-max", 1.25, false),
            ("text-davinci-003", 20.0, false),
            ("gpt-3.5-turbo-0613", 1.5, false),
            ("gpt-4-32k-0613", 60.0, false),
            ("o4-mini-deep-research-2025-06-26", 2.0, false),
            ("gpt-rosalind-discovery", 5.0, false),
            ("ft:gpt-4o-2024-08-06:org:custom:id", 3.75, false),
            ("ada:ft-example-2022-11-11", 1.6, false),
            ("ft:babbage-002:org:custom:id", 1.6, false),
            ("ft:davinci-002:org:custom:id", 12.0, false),
        ] {
            let result =
                interactive_result(&[request_usage(model, "standard", 100_000, 0, Some(0), 0)]);
            assert_cost(result.amount(), input_price / 10.0);
            assert_eq!(result.is_incomplete(), approximate, "{model}");
        }
        for id in [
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
        for (harness, provider, price) in [
            (HarnessKind::Codex, "openai", 1.25),
            (HarnessKind::OpenCode, "opencode", 1.07),
        ] {
            let step = step(Some(harness), Some(provider), Some("gpt-5.1"), None, usage);
            assert_cost(estimate_step_cost_usd(&step), price);
        }
    }

    #[test]
    fn model_and_context_select_published_tier_rates() {
        for (model, tier, input, expected) in [
            ("gpt-6.2-astra", "standard", 272_000, 2.176),
            ("gpt-6.2-astra", "standard", 272_001, 4.352016),
            ("gpt-6.2-sol", "fast", 272_001, 2.176008),
            ("gpt-5.5", "standard", 100_000, 0.5),
            ("gpt-4o-2024-05-13", "priority", 100_000, 0.875),
            ("gpt-5.1-codex", "fast", 100_000, 0.25),
            ("gpt-5.5", "priority", 272_000, 3.4),
            ("gpt-5-mini", "fast", 100_000, 0.045),
            ("gpt-5.4-nano", "batch", 100_000, 0.01),
        ] {
            let result = interactive_result(&[request_usage(model, tier, input, 0, Some(0), 0)]);
            assert_cost(result.amount(), expected);
            assert!(!result.is_incomplete());
        }
        for (model, tier, input) in [
            ("gpt-6.2-astra", "flex", 100),
            ("gpt-5.5", "fast", 272_001),
            ("codex-mini-latest", "ultrafast", 100),
            ("gpt-5.5", "scale", 100),
        ] {
            let result = interactive_result(&[request_usage(model, tier, input, 0, Some(0), 0)]);
            assert_eq!(result.amount(), None);
            assert_eq!(result.unpriced_usage.tokens_read, input);
        }
        for tier in ["", "unknown-tier"] {
            let result =
                interactive_result(&[request_usage("gpt-5.5", tier, 100_000, 0, Some(0), 0)]);
            assert_eq!(result.text().as_deref(), Some("~$0.50"));
        }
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
        for (id, boundary, cost) in [
            ("gpt-5.6", datetime!(2026-12-01 08:00 UTC), 0.4),
            ("gpt-6.2-astra-law", datetime!(2027-01-01 08:00 UTC), 0.8),
        ] {
            let before = result_at(id, "standard", boundary - time::Duration::NANOSECOND);
            let after = result_at(id, "standard", boundary);
            assert_cost(before.amount(), cost);
            assert_cost(after.amount(), cost);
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
}
