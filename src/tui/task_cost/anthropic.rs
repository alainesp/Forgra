//! Direct Claude API, verified 2026-11-21 against the pricing and model-deprecations tables.
//! https://platform.claude.com/docs/en/about-claude/pricing
use super::catalog::writes;
use super::{PricingPeriod, TokenRates};

pub(super) fn rates(id: &str, tier: &str, input: u64, period: PricingPeriod) -> Option<TokenRates> {
    let id = id.strip_prefix("claude-").unwrap_or(id).replace('.', "-");
    let (input_price, read, output) = match id.as_str() {
        "fable" | "fable-5-2" | "mythos" | "mythos-5-2" => (8., 0.2, 40.),
        "fable-5-1" | "mythos-5-1" => (10., 0.25, 50.),
        "fable-5" | "mythos-5" => (10., 1., 50.),
        "mythos-preview" => (25., 2.5, 125.),
        "opus" | "opus-5-5" => (4., 0.2, 20.),
        "opus-5" | "opus-4-8" | "opus-4-7" | "opus-4-6" | "opus-4-5" | "opus-4-5-20251101" => {
            (5., 0.5, 25.)
        }
        "sonnet" | "sonnet-5-5" => (2., 0.1, 10.),
        "sonnet-5" => (2., 0.2, 10.),
        "sonnet-4-6" => (3., 0.3, 15.),
        "sonnet-4-5" | "sonnet-4-5-20250929"
            if input <= 200_000 && period < PricingPeriod::SonnetRetired =>
        {
            (3., 0.3, 15.)
        }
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
                id.as_str(),
                "opus"
                    | "opus-5-5"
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
        writes(
            input_price,
            read,
            input_price * 1.25,
            input_price * 2.,
            output,
        )
        .scaled(scale),
    )
}
