//! Gemini Developer API text pricing, verified 2026-12-19.
//! https://aistudio.google.com/docs/pricing and https://aistudio.google.com/docs/deprecations
use super::catalog::{cached, uncached};
use super::{PricingPeriod, TokenRates};

pub(super) fn rates(id: &str, tier: &str, input: u64, period: PricingPeriod) -> Option<TokenRates> {
    let id = match id {
        "gemini-neon" => "gemini-4-neon",
        "gemini-carbon" => "gemini-4-carbon",
        "gemini-hydrogen" => "gemini-4-hydrogen",
        "gemini-argon" => "gemini-4-argon",
        "gemini-3.7-flash" => "gemini-3.8-flash",
        "gemini-3.5-flash" => "gemini-3.6-flash",
        "gemini-2.5-pro" => "gemini-3.8-flash",
        "gemini-2.5-flash" => "gemini-3.5-flash-lite",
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

        ("gemini-4-argon" | "gemini-4-carbon", "standard") => cached(4.0, 0.2, 20.0),
        ("gemini-4-argon" | "gemini-4-carbon", "batch") => cached(2.0, 0.1, 10.0),
        ("gemini-4-argon" | "gemini-4-carbon", "flex") => cached(2.0, 0.1, 10.0),
        ("gemini-4-argon" | "gemini-4-carbon", "priority") => cached(7.2, 0.36, 36.0),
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
        ("gemini-4-argon", "contributor") => cached(1.0, 0.05, 5.0),
        ("gemini-4-neon", "standard") => cached(3.0, 0.15, 15.0),
        ("gemini-4-neon", "batch") => cached(1.5, 0.075, 7.5),
        ("gemini-4-neon", "flex") => cached(1.5, 0.075, 7.5),
        ("gemini-4-neon", "priority") => cached(5.4, 0.27, 27.0),
        ("gemini-4-hydrogen", "standard") => cached(1.5, 0.075, 7.5),
        ("gemini-helium", "standard") => cached(1.5, 0.075, 7.5),
        (
            "gemini-3-flash-preview"
            | "gemini-3.6-flash"
            | "gemini-3.8-flash"
            | "gemini-4-hydrogen"
            | "gemini-helium",
            "free",
        ) => cached(0.0, 0.0, 0.0),
        ("gemini-4-hydrogen", "batch") => cached(0.75, 0.0375, 3.75),
        ("gemini-4-hydrogen", "flex") => cached(0.75, 0.0375, 3.75),
        ("gemini-4-hydrogen", "priority") => cached(2.7, 0.135, 13.5),
        ("gemini-4-hydrogen", "contributor") => cached(0.75, 0.0375, 3.75),
        ("gemini-helium", "batch") => cached(0.75, 0.0375, 3.75),
        ("gemini-helium", "flex") => cached(0.75, 0.0375, 3.75),
        ("gemini-helium", "priority") => cached(2.7, 0.135, 13.5),
        ("gemini-3.6-flash" | "gemini-3.8-flash", "standard") => cached(0.75, 0.075, 3.75),
        ("gemini-3.6-flash" | "gemini-3.8-flash", "batch") => cached(0.375, 0.0375, 1.875),
        ("gemini-3.6-flash" | "gemini-3.8-flash", "flex") => cached(0.375, 0.0375, 1.875),
        ("gemini-3.6-flash" | "gemini-3.8-flash", "priority") => cached(1.35, 0.135, 6.75),
        ("gemini-3.5-flash-lite", "standard") => cached(0.3, 0.03, 2.5),
        (
            "gemini-2.5-flash-lite"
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

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_rates(actual: Option<TokenRates>, input: f64, cached: f64, output: f64) {
        let actual = actual.expect("expected rates");
        assert_eq!(actual.input_per_million, input);
        assert_eq!(actual.cached_input_per_million, Some(cached));
        assert_eq!(actual.output_per_million, output);
        assert_eq!(actual.cache_write_input_per_million, None);
        assert_eq!(actual.long_write_per_million, None);
    }

    #[test]
    fn helium_uses_published_text_rates_for_every_offered_tier() {
        for (tier, input, cached, output) in [
            ("standard", 1.5, 0.075, 7.5),
            ("batch", 0.75, 0.0375, 3.75),
            ("flex", 0.75, 0.0375, 3.75),
            ("priority", 2.7, 0.135, 13.5),
            ("free", 0.0, 0.0, 0.0),
        ] {
            assert_rates(
                rates("gemini-helium", tier, 0, PricingPeriod::Verified),
                input,
                cached,
                output,
            );
        }
        assert!(rates("gemini-helium", "contributor", 0, PricingPeriod::Verified).is_none());
        assert!(rates("gemini-helium", "unknown", 0, PricingPeriod::Verified).is_none());
        assert_rates(
            rates(
                "gemini-4-hydrogen",
                "contributor",
                0,
                PricingPeriod::Verified,
            ),
            0.75,
            0.0375,
            3.75,
        );
    }

    #[test]
    fn renamed_gemini_labels_redirect_to_their_versioned_ids() {
        for (alias, canonical) in [
            ("gemini-neon", "gemini-4-neon"),
            ("gemini-carbon", "gemini-4-carbon"),
            ("gemini-hydrogen", "gemini-4-hydrogen"),
            ("gemini-argon", "gemini-4-argon"),
        ] {
            for tier in ["standard", "batch", "flex", "priority", "free"] {
                let alias_rates = rates(alias, tier, 0, PricingPeriod::Verified);
                let canonical_rates = rates(canonical, tier, 0, PricingPeriod::Verified);
                assert_eq!(alias_rates.is_some(), canonical_rates.is_some());
                if let (Some(alias_rates), Some(canonical_rates)) = (alias_rates, canonical_rates) {
                    assert_eq!(
                        alias_rates.input_per_million,
                        canonical_rates.input_per_million
                    );
                    assert_eq!(
                        alias_rates.cached_input_per_million,
                        canonical_rates.cached_input_per_million
                    );
                    assert_eq!(
                        alias_rates.output_per_million,
                        canonical_rates.output_per_million
                    );
                }
            }
        }
        assert_rates(
            rates("gemini-neon", "standard", 0, PricingPeriod::Verified),
            3.0,
            0.15,
            15.0,
        );
        assert!(rates("gemini-4-helium", "standard", 0, PricingPeriod::Verified).is_none());
        assert!(rates("gemini-unversioned", "standard", 0, PricingPeriod::Verified).is_none());
    }
}
