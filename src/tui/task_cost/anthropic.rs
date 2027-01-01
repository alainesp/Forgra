//! Direct Claude API, verified 2026-11-21 against the pricing and model-deprecations tables.
//! https://platform.claude.com/docs/en/about-claude/pricing
use super::TokenRates;
use super::catalog::writes_5m_1h;

pub(super) fn rates(id: &str, tier: &str, input: u64) -> Option<TokenRates> {
    let id = id.strip_prefix("claude-").unwrap_or(id).replace('.', "-");
    rates_for_normalized(&id, tier, input)
}

pub(super) fn exact_rates(id: &str, tier: &str, input: u64) -> Option<TokenRates> {
    let inner = id.strip_prefix("claude-")?;
    if matches!(inner, "fable" | "mythos" | "opus" | "sonnet" | "haiku") {
        return None;
    }
    rates_for_normalized(inner, tier, input)
}

fn rates_for_normalized(id: &str, tier: &str, input: u64) -> Option<TokenRates> {
    let (input_price, read, output) = match id {
        "fable" | "fable-5-2" | "mythos" | "mythos-5-2" => (8., 0.2, 40.),
        "fable-5-1" | "mythos-5-1" => (10., 0.25, 50.),
        "fable-5" | "mythos-5" => (10., 1., 50.),
        "mythos-preview" => (25., 2.5, 125.),
        "opus" | "opus-5-5" | "opus-5-6" => (4., 0.2, 20.),
        "opus-5" | "opus-4-8" | "opus-4-7" | "opus-4-6" | "opus-4-5" | "opus-4-5-20251101" => {
            (5., 0.5, 25.)
        }
        "sonnet" | "sonnet-5-5" | "sonnet-5-6" => (2., 0.1, 10.),
        "sonnet-5" => (2., 0.2, 10.),
        "sonnet-4-6" => (3., 0.3, 15.),
        "haiku" | "haiku-5-5" if input > 100_000 => (0.5, 0.05, 2.5),
        "haiku" | "haiku-5-5" => (0.1, 0.01, 0.5),
        "haiku-4-5" | "haiku-4-5-20251001" => (1., 0.1, 5.),
        _ => return None,
    };
    let scale = match tier {
        "standard" => 1.,
        "batch" if id != "mythos-preview" => 0.5,
        "fast"
            if matches!(
                id,
                "opus"
                    | "opus-5-5"
                    | "opus-5-6"
                    | "opus-5"
                    | "opus-4-8"
                    | "fable"
                    | "fable-5-2"
                    | "mythos"
                    | "mythos-5-2"
            ) =>
        {
            2.
        }
        _ => return None,
    };
    Some(
        writes_5m_1h(
            input_price,
            read,
            input_price * 1.25,
            input_price * 2.,
            output,
        )
        .scaled(scale),
    )
}
