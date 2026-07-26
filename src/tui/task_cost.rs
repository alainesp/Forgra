use crate::artifacts::{HarnessInvocationAudit, StepTaskMetadata, StepUsageMetrics};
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
    output_per_million: f64,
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
            output_per_million,
        }
    }

    const fn without_cached_input(input_per_million: f64, output_per_million: f64) -> Self {
        Self {
            input_per_million,
            cached_input_per_million: None,
            output_per_million,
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

const OPENAI_PROVIDER: &[Provider] = &[Provider::OpenAi];
const ANTHROPIC_PROVIDER: &[Provider] = &[Provider::Anthropic];
const OPENCODE_PROVIDER: &[Provider] = &[Provider::OpenCodeZen];
const OPENAI_OPENCODE_PROVIDERS: &[Provider] = &[Provider::OpenAi, Provider::OpenCodeZen];
const ANTHROPIC_OPENCODE_PROVIDERS: &[Provider] = &[Provider::Anthropic, Provider::OpenCodeZen];

const GPT_55_LONG_CONTEXT: &[PriceTier] = &[PriceTier {
    input_token_threshold: 272_000,
    rates: TokenRates::new(10.00, 1.00, 45.00),
}];
const OPENAI_GPT_PRO_LONG_CONTEXT: &[PriceTier] = &[PriceTier {
    input_token_threshold: 272_000,
    rates: TokenRates::without_cached_input(60.00, 270.00),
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
        providers: OPENAI_OPENCODE_PROVIDERS,
        aliases: &["gpt-5.6-sol"],
        rates: TokenRates::new(5.00, 0.50, 30.00),
        tiers: &[],
    },
    ModelPrice {
        providers: OPENAI_OPENCODE_PROVIDERS,
        aliases: &["gpt-5.6-terra"],
        rates: TokenRates::new(2.50, 0.25, 15.00),
        tiers: &[],
    },
    ModelPrice {
        providers: OPENAI_OPENCODE_PROVIDERS,
        aliases: &["gpt-5.6-luna"],
        rates: TokenRates::new(1.00, 0.10, 6.00),
        tiers: &[],
    },
    ModelPrice {
        providers: OPENAI_OPENCODE_PROVIDERS,
        aliases: &["gpt-5.5"],
        rates: TokenRates::new(5.00, 0.50, 30.00),
        tiers: GPT_55_LONG_CONTEXT,
    },
    ModelPrice {
        providers: OPENAI_PROVIDER,
        aliases: &["gpt-5.5-pro"],
        rates: TokenRates::without_cached_input(30.00, 180.00),
        tiers: OPENAI_GPT_PRO_LONG_CONTEXT,
    },
    ModelPrice {
        providers: OPENAI_OPENCODE_PROVIDERS,
        aliases: &["gpt-5.4"],
        rates: TokenRates::new(2.50, 0.25, 15.00),
        tiers: GPT_54_LONG_CONTEXT,
    },
    ModelPrice {
        providers: OPENAI_OPENCODE_PROVIDERS,
        aliases: &["gpt-5.4-mini"],
        rates: TokenRates::new(0.75, 0.075, 4.50),
        tiers: &[],
    },
    ModelPrice {
        providers: OPENAI_OPENCODE_PROVIDERS,
        aliases: &["gpt-5.4-nano"],
        rates: TokenRates::new(0.20, 0.02, 1.25),
        tiers: &[],
    },
    ModelPrice {
        providers: OPENAI_PROVIDER,
        aliases: &["gpt-5.4-pro"],
        rates: TokenRates::without_cached_input(30.00, 180.00),
        tiers: OPENAI_GPT_PRO_LONG_CONTEXT,
    },
    ModelPrice {
        providers: OPENAI_OPENCODE_PROVIDERS,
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

pub(in crate::tui) fn estimate_step_cost_text(step: &StepTaskMetadata) -> Option<String> {
    estimate_step_cost_usd(step).map(format_usd_estimate)
}

pub(in crate::tui) fn estimate_step_cost_usd(step: &StepTaskMetadata) -> Option<f64> {
    CostLookup::from_step(step)?.estimate_usd()
}

pub(in crate::tui) fn estimate_codex_requested_model_usage_cost_usd(
    requested_model: Option<&str>,
    usage: StepUsageMetrics,
) -> Option<f64> {
    if !token_usage_present(usage) {
        return None;
    }
    estimate_usage_cost_usd(usage, Provider::OpenAi, std::iter::once(requested_model?))
}

pub(in crate::tui) fn estimate_harness_invocations_cost_usd(
    invocations: &[HarnessInvocationAudit],
) -> Option<f64> {
    let mut total = 0.0;
    let mut has_token_usage = false;
    for invocation in invocations {
        if !token_usage_present(invocation.usage) {
            continue;
        }
        has_token_usage = true;
        total += estimate_harness_invocation_cost_usd(invocation)?;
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

pub(in crate::tui) fn step_token_usage(step: &StepTaskMetadata) -> Option<StepUsageMetrics> {
    let usage = if token_usage_present(step.usage) {
        step.usage
    } else {
        step.latest_harness_invocation
            .as_ref()
            .map(|invocation| invocation.usage)
            .filter(|usage| token_usage_present(*usage))?
    };
    Some(usage)
}

fn token_usage_present(usage: StepUsageMetrics) -> bool {
    usage.tokens_read > 0 || usage.tokens_cached > 0 || usage.tokens_written > 0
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

fn estimate_harness_invocation_cost_usd(invocation: &HarnessInvocationAudit) -> Option<f64> {
    CostLookup::from_harness_invocation(invocation)?.estimate_usd()
}

#[derive(Debug, Clone, Copy)]
struct CostLookup<'a> {
    usage: StepUsageMetrics,
    provider: Provider,
    models: ModelCandidates<'a>,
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
            models: ModelCandidates::new(
                invocation.and_then(|invocation| invocation.actual_model.as_deref()),
                invocation.and_then(|invocation| invocation.requested_model.as_deref()),
            ),
        })
    }

    fn from_harness_invocation(invocation: &'a HarnessInvocationAudit) -> Option<Self> {
        let actual = invocation.actual.as_ref();
        Some(Self {
            usage: invocation.usage,
            provider: lookup_provider(
                actual.and_then(|actual| actual.provider.as_deref()),
                Some(invocation.harness),
                None,
            )?,
            models: ModelCandidates::new(
                actual.and_then(|actual| actual.model.as_deref()),
                invocation.requested_model.as_deref(),
            ),
        })
    }

    fn estimate_usd(self) -> Option<f64> {
        estimate_usage_cost_usd(self.usage, self.provider, self.models.iter())
    }
}

#[derive(Debug, Clone, Copy)]
struct ModelCandidates<'a> {
    values: [Option<&'a str>; 2],
}

impl<'a> ModelCandidates<'a> {
    fn new(actual: Option<&'a str>, requested: Option<&'a str>) -> Self {
        let mut values = [None, None];
        let mut len = 0;
        if let Some(model) = actual {
            values[len] = Some(model);
            len += 1;
        }
        if let Some(model) = requested
            && !values[..len].contains(&Some(model))
        {
            values[len] = Some(model);
        }
        Self { values }
    }

    fn iter(&self) -> impl Iterator<Item = &'a str> + '_ {
        self.values.iter().copied().flatten()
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

fn estimate_usage_cost_usd<'a>(
    usage: StepUsageMetrics,
    provider: Provider,
    models: impl IntoIterator<Item = &'a str>,
) -> Option<f64> {
    let price = models
        .into_iter()
        .find_map(|model| price_for_model(provider, model))?;
    let rates = price.rates_for_usage(usage);
    let uncached_read = usage.tokens_read.saturating_sub(usage.tokens_cached);
    let cached_read_cost = if usage.tokens_cached == 0 {
        0.0
    } else {
        per_million_cost(usage.tokens_cached, rates.cached_input_per_million?)
    };
    Some(
        per_million_cost(uncached_read, rates.input_per_million)
            + cached_read_cost
            + per_million_cost(usage.tokens_written, rates.output_per_million),
    )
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
    fn gpt_56_preview_models_use_flat_shared_provider_rates() {
        const CASES: &[(&str, &str, TokenRates)] = &[
            ("gpt-5.6-sol", "sol", TokenRates::new(5.00, 0.50, 30.00)),
            ("gpt-5.6-terra", "terra", TokenRates::new(2.50, 0.25, 15.00)),
            ("gpt-5.6-luna", "luna", TokenRates::new(1.00, 0.10, 6.00)),
        ];
        let uncached_input = StepUsageMetrics {
            tokens_read: 1_000_000,
            ..StepUsageMetrics::default()
        };
        let cached_input = StepUsageMetrics {
            tokens_read: 1_000_000,
            tokens_cached: 1_000_000,
            ..StepUsageMetrics::default()
        };
        let output = StepUsageMetrics {
            tokens_written: 1_000_000,
            ..StepUsageMetrics::default()
        };

        for &(model, bare_alias, rates) in CASES {
            let dated_model = format!("{model}-2026-07-10");
            for provider in [Provider::OpenAi, Provider::OpenCodeZen] {
                assert_cost(
                    estimate_usage_cost_usd(uncached_input, provider, [model]),
                    rates.input_per_million,
                );
                assert_cost(
                    estimate_usage_cost_usd(cached_input, provider, [model]),
                    rates.cached_input_per_million.expect("cached input rate"),
                );
                assert_cost(
                    estimate_usage_cost_usd(output, provider, [model]),
                    rates.output_per_million,
                );
                assert_cost(
                    estimate_usage_cost_usd(uncached_input, provider, [dated_model.as_str()]),
                    rates.input_per_million,
                );
                assert_eq!(
                    estimate_usage_cost_usd(uncached_input, provider, [bare_alias]),
                    None
                );
            }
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
        });

        assert_cost(estimate_step_cost_usd(&step), 1.75);
    }

    #[test]
    fn tiered_pricing_uses_threshold_tier_when_configured() {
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

        assert_cost(estimate_step_cost_usd(&step), 2.73);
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

        assert_cost(estimate_step_cost_usd(&step), 30.00);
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
    fn requested_model_is_used_when_actual_model_is_unknown() {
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

        assert_cost(estimate_step_cost_usd(&step), 0.20);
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
    fn merged_openai_opencode_model_row_prices_both_providers_identically() {
        let usage = StepUsageMetrics {
            tokens_read: 1_000_000,
            ..StepUsageMetrics::default()
        };

        assert_cost(
            estimate_usage_cost_usd(usage, Provider::OpenAi, ["gpt-5.4-mini"]),
            0.75,
        );
        assert_cost(
            estimate_usage_cost_usd(usage, Provider::OpenCodeZen, ["gpt-5.4-mini"]),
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
            estimate_usage_cost_usd(usage, Provider::Anthropic, ["claude-sonnet-4.6"]),
            3.00,
        );
        assert_cost(
            estimate_usage_cost_usd(usage, Provider::OpenCodeZen, ["claude-sonnet-4.6"]),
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
            estimate_usage_cost_usd(usage, Provider::OpenAi, ["gpt-5.5-pro"]),
            None
        );
        assert_cost(
            estimate_usage_cost_usd(usage, Provider::OpenCodeZen, ["gpt-5.5-pro"]),
            30.00,
        );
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
