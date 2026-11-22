//! Gemini Developer API text pricing, verified 2026-11-21.
//! https://aistudio.google.com/docs/pricing and https://aistudio.google.com/docs/deprecations
use super::catalog::{cached, uncached};
use super::{PricingPeriod, TokenRates};

pub(super) fn rates(id: &str, tier: &str, input: u64, period: PricingPeriod) -> Option<TokenRates> {
    let id = match id {
        "gemini-3.7-flash" => "gemini-3.8-flash",
        "gemini-3.5-flash" => "gemini-3.6-flash",
        "gemini-2.5-pro" if period >= PricingPeriod::DecemberRates => "gemini-3.8-flash",
        "gemini-2.5-flash" if period >= PricingPeriod::DecemberRates => "gemini-3.5-flash-lite",
        "gemini-3.1-pro-preview-customtools" => "gemini-3.1-pro-preview",
        _ => id,
    };
    Some(match (id, tier) {
        ("gemma-4-31b-it" | "gemma-4-26b-a4b-it", "standard" | "free") => cached(0.0, 0.0, 0.0),
        (
            "gemini-3.8-live"
            | "gemini-3.8-live-extended-thinking"
            | "gemini-3.1-flash-live-preview",
            "standard",
        ) => uncached(0.75, 4.5),
        ("gemini-2.5-flash-native-audio-preview-12-2025", "standard") => uncached(0.5, 2.0),
        (
            "gemini-3.8-live"
            | "gemini-3.8-live-extended-thinking"
            | "gemini-3.1-flash-live-preview"
            | "gemini-2.5-flash-native-audio-preview-12-2025",
            "free",
        ) => uncached(0.0, 0.0),

        ("gemini-4-argon" | "gemini-4-carbon", "standard")
            if period >= PricingPeriod::DecemberRates =>
        {
            cached(4.0, 0.2, 20.0)
        }
        ("gemini-4-argon" | "gemini-4-carbon", "batch")
            if period >= PricingPeriod::DecemberRates =>
        {
            cached(2.0, 0.1, 10.0)
        }
        ("gemini-4-argon" | "gemini-4-carbon", "flex")
            if period >= PricingPeriod::DecemberRates =>
        {
            cached(2.0, 0.1, 10.0)
        }
        ("gemini-4-argon" | "gemini-4-carbon", "priority")
            if period >= PricingPeriod::DecemberRates =>
        {
            cached(7.2, 0.36, 36.0)
        }
        ("gemini-3.6-flash" | "gemini-3.8-flash", "standard")
            if period >= PricingPeriod::JanuaryRates =>
        {
            cached(1.5, 0.15, 7.5)
        }
        ("gemini-3.6-flash" | "gemini-3.8-flash", "batch")
            if period >= PricingPeriod::JanuaryRates =>
        {
            cached(0.75, 0.075, 3.75)
        }
        ("gemini-3.6-flash" | "gemini-3.8-flash", "flex")
            if period >= PricingPeriod::JanuaryRates =>
        {
            cached(0.75, 0.075, 3.75)
        }
        ("gemini-3.6-flash" | "gemini-3.8-flash", "priority")
            if period >= PricingPeriod::JanuaryRates =>
        {
            cached(2.7, 0.27, 13.5)
        }
        ("gemini-3.1-pro-preview", "standard") if input > 200_000 => cached(4.0, 0.4, 18.0),
        ("gemini-3.1-pro-preview", "batch") if input > 200_000 => cached(2.0, 0.4, 9.0),
        ("gemini-3.1-pro-preview", "flex") if input > 200_000 => cached(2.0, 0.4, 9.0),
        ("gemini-3.1-pro-preview", "priority") if input > 200_000 => cached(7.2, 0.72, 32.4),
        ("gemini-2.5-pro", "standard") if input > 200_000 => cached(2.5, 0.25, 15.0),
        ("gemini-2.5-pro", "batch") if input > 200_000 => cached(1.25, 0.25, 7.5),
        ("gemini-2.5-pro", "flex") if input > 200_000 => cached(1.25, 0.25, 7.5),
        ("gemini-2.5-pro", "priority") if input > 200_000 => cached(4.5, 0.45, 27.0),
        ("gemini-robotics-er-2-preview", "standard") if period >= PricingPeriod::JanuaryRates => {
            cached(2.0, 0.2, 10.0)
        }
        ("gemini-robotics-er-2-preview", "batch") if period >= PricingPeriod::JanuaryRates => {
            cached(1.0, 0.1, 5.0)
        }
        ("gemini-robotics-er-2-streaming-preview", "standard")
            if period >= PricingPeriod::JanuaryRates =>
        {
            uncached(2.0, 10.0)
        }
        ("gemini-4-argon" | "gemini-4-carbon", "standard") => cached(2.0, 0.1, 10.0),
        ("gemini-4-argon" | "gemini-4-carbon", "batch") => cached(1.0, 0.05, 5.0),
        ("gemini-4-argon" | "gemini-4-carbon", "flex") => cached(1.0, 0.05, 5.0),
        ("gemini-4-argon" | "gemini-4-carbon", "priority") => cached(3.6, 0.18, 18.0),
        ("gemini-4-argon", "contributor") => cached(1.0, 0.05, 5.0),
        ("gemini-4-neon", "standard") => cached(3.0, 0.15, 15.0),
        ("gemini-4-neon", "batch") => cached(1.5, 0.075, 7.5),
        ("gemini-4-neon", "flex") => cached(1.5, 0.075, 7.5),
        ("gemini-4-neon", "priority") => cached(5.4, 0.27, 27.0),
        ("gemini-4-hydrogen", "standard") => cached(1.5, 0.075, 7.5),
        (
            "gemini-3-flash-preview"
            | "gemini-3.6-flash"
            | "gemini-3.8-flash"
            | "gemini-4-hydrogen",
            "free",
        ) => cached(0.0, 0.0, 0.0),
        ("gemini-4-hydrogen", "batch") => cached(0.75, 0.0375, 3.75),
        ("gemini-4-hydrogen", "flex") => cached(0.75, 0.0375, 3.75),
        ("gemini-4-hydrogen", "priority") => cached(2.7, 0.135, 13.5),
        ("gemini-4-hydrogen", "contributor") => cached(0.75, 0.0375, 3.75),
        ("gemini-3.6-flash" | "gemini-3.8-flash", "standard") => cached(0.75, 0.075, 3.75),
        ("gemini-3.6-flash" | "gemini-3.8-flash", "batch") => cached(0.375, 0.0375, 1.875),
        ("gemini-3.6-flash" | "gemini-3.8-flash", "flex") => cached(0.375, 0.0375, 1.875),
        ("gemini-3.6-flash" | "gemini-3.8-flash", "priority") => cached(1.35, 0.135, 6.75),
        ("gemini-2.5-flash" | "gemini-3.5-flash-lite", "standard") => cached(0.3, 0.03, 2.5),
        (
            "gemini-2.5-flash"
            | "gemini-2.5-flash-lite"
            | "gemini-2.5-pro"
            | "gemini-3.1-flash-lite"
            | "gemini-3.5-flash-lite"
            | "gemini-decision-1"
            | "gemini-robotics-er-2-preview"
            | "gemini-robotics-er-2-streaming-preview",
            "free",
        ) => uncached(0.0, 0.0),
        ("gemini-3.5-flash-lite", "batch") => cached(0.15, 0.015, 1.25),
        ("gemini-3.5-flash-lite", "flex") => cached(0.15, 0.02, 1.25),
        ("gemini-3.5-flash-lite", "priority") => cached(0.54, 0.05, 4.5),
        ("gemini-3.1-flash-lite", "standard") => cached(0.25, 0.025, 1.5),
        ("gemini-3.1-flash-lite", "batch") => cached(0.125, 0.0125, 0.75),
        ("gemini-3.1-flash-lite", "flex") => cached(0.125, 0.0125, 0.75),
        ("gemini-3.1-flash-lite", "priority") => cached(0.45, 0.045, 2.7),
        ("gemini-3.1-pro-preview", "standard") => cached(2.0, 0.2, 12.0),
        ("gemini-3.1-pro-preview", "batch") => cached(1.0, 0.2, 6.0),
        ("gemini-3.1-pro-preview", "flex") => cached(1.0, 0.2, 6.0),
        ("gemini-3.1-pro-preview", "priority") => cached(3.6, 0.36, 21.6),
        ("gemini-3-flash-preview", "standard") => cached(0.5, 0.05, 3.0),
        ("gemini-3-flash-preview", "batch") => cached(0.25, 0.05, 1.5),
        ("gemini-3-flash-preview", "flex") => cached(0.25, 0.05, 1.5),
        ("gemini-3-flash-preview", "priority") => cached(0.9, 0.09, 5.4),
        ("gemini-2.5-pro", "standard") => cached(1.25, 0.125, 10.0),
        ("gemini-2.5-pro", "batch") => cached(0.625, 0.125, 5.0),
        ("gemini-2.5-pro", "flex") => cached(0.625, 0.125, 5.0),
        ("gemini-2.5-pro", "priority") => cached(2.25, 0.225, 18.0),
        ("gemini-2.5-flash", "batch") => cached(0.15, 0.03, 1.25),
        ("gemini-2.5-flash", "flex") => cached(0.15, 0.03, 1.25),
        ("gemini-2.5-flash", "priority") => cached(0.54, 0.054, 4.5),
        ("gemini-2.5-flash-lite", "standard") => cached(0.1, 0.01, 0.4),
        ("gemini-2.5-flash-lite", "batch") => cached(0.05, 0.01, 0.2),
        ("gemini-2.5-flash-lite", "flex") => cached(0.05, 0.01, 0.2),
        ("gemini-2.5-flash-lite", "priority") => cached(0.18, 0.018, 0.72),
        ("gemini-decision-1", "standard") => uncached(0.1, 0.0),
        ("gemini-robotics-er-2-preview", "standard") => cached(1.0, 0.1, 5.0),
        ("gemini-robotics-er-2-preview", "batch") => cached(0.5, 0.05, 2.5),
        ("gemini-robotics-er-2-streaming-preview", "standard") => uncached(1.0, 5.0),
        _ => return None,
    })
}
