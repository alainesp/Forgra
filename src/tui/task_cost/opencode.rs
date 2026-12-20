//! OpenCode Go model IDs priced at the underlying model vendor's standard text rates.
//!
//! These are API-equivalent list-price estimates, not OpenCode Go subscription,
//! Console budget, or gateway charges. Only reviewed entries with a recorded
//! vendor source and verification date are priced. Lookup is an exact match on
//! the complete provider-qualified OpenCode identifier.
use super::TokenRates;
use super::catalog::{cached, writes};

#[derive(Debug, Clone, Copy)]
pub(super) struct Entry {
    pub(super) id: &'static str,
    pub(super) vendor: &'static str,
    pub(super) vendor_model: &'static str,
    short: TokenRates,
    long: Option<(u64, TokenRates)>,
    pub(super) source: &'static str,
    pub(super) verified: &'static str,
}

const fn entry(
    id: &'static str,
    vendor: &'static str,
    vendor_model: &'static str,
    short: TokenRates,
    long: Option<(u64, TokenRates)>,
    source: &'static str,
    verified: &'static str,
) -> Entry {
    Entry {
        id,
        vendor,
        vendor_model,
        short,
        long,
        source,
        verified,
    }
}

// Standard first-party text rates only. Batch, Flex, Priority, promotional,
// effort-based and gateway rates are deliberately excluded.
pub(super) const ENTRIES: &[Entry] = &[
    entry(
        "opencode-go/kimi-k3.1-pro",
        "Moonshot AI",
        "kimi-k3.1-pro",
        writes(2.00, 0.20, 2.00, 4.00, 10.00),
        None,
        "https://platform.kimi.ai/docs/guide/context-caching",
        "2026-12-20",
    ),
    // Use fixed peak rates regardless of the invocation or display time.
    entry(
        "opencode-go/deepseek-v4.1-flash",
        "DeepSeek",
        "deepseek-flash",
        cached(0.30, 0.006, 1.20),
        None,
        "https://api-docs.deepseek.com/quick_start/pricing/",
        "2026-12-20",
    ),
    // OpenAI standard text pricing: short context up to 272,000 input tokens.
    entry(
        "opencode-go/gpt-6-luna",
        "OpenAI",
        "gpt-6-luna",
        writes(0.10, 0.01, 0.125, 0.25, 0.50),
        Some((272_000, writes(0.20, 0.02, 0.25, 0.50, 0.75))),
        "https://developers.openai.com/api/docs/pricing.md",
        "2026-12-15",
    ),
    // Anthropic standard text pricing: short context up to 100,000 input tokens.
    entry(
        "opencode-go/claude-haiku-5-5",
        "Anthropic",
        "claude-haiku-5-5",
        writes(0.10, 0.01, 0.125, 0.20, 0.50),
        Some((100_000, writes(0.50, 0.05, 0.625, 1.00, 2.50))),
        "https://platform.claude.com/docs/en/about-claude/pricing",
        "2026-12-15",
    ),
    // Google publishes standard cached-read text rates without a cache-write rate.
    entry(
        "opencode-go/gemini-4-neon",
        "Google",
        "gemini-4-neon",
        cached(3.00, 0.15, 15.00),
        None,
        "https://aistudio.google.com/docs/pricing",
        "2026-12-19",
    ),
];

pub(super) fn rates(id: &str, tier: &str, input_tokens: u64) -> Option<TokenRates> {
    if tier != "standard" {
        return None;
    }
    let entry = ENTRIES.iter().find(|entry| entry.id == id)?;
    debug_assert!(!entry.vendor.is_empty() && !entry.vendor_model.is_empty());
    debug_assert!(!entry.source.is_empty() && !entry.verified.is_empty());
    let rates = match entry.long {
        Some((threshold, long)) if input_tokens > threshold => long,
        Some(_) | None => entry.short,
    };
    Some(rates)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_entries_are_provider_qualified_and_documented() {
        for entry in ENTRIES {
            assert!(entry.id.starts_with("opencode-go/"), "{}", entry.id);
            assert!(entry.id.len() > "opencode-go/".len(), "{}", entry.id);
            assert!(!entry.vendor.is_empty(), "{}", entry.id);
            assert!(!entry.vendor_model.is_empty(), "{}", entry.id);
            assert!(!entry.source.is_empty(), "{}", entry.id);
            assert!(!entry.verified.is_empty(), "{}", entry.id);
        }
    }

    #[test]
    fn lookup_is_exact_and_rejects_labels_and_unlisted_prefixes() {
        for rejected in [
            "gpt-6-luna",
            "GPT-6 Luna",
            "GPT 6 Luna",
            "gpt-6-luna ",
            "opencode/gpt-6-luna",
            "openai/gpt-6-luna",
            "opencode-go/GPT_6_LUNA",
            "opencode-go/gpt-6-luna-high",
            "opencode-go/deepseek-v4.1-flash-1214",
            "deepseek-flash",
            "opencode-go/kimi-k3.1-pro-high",
            "kimi-k3.1-pro",
            "opencode-go/glm-5.4",
            "anthropic/claude-haiku-5-5",
            "opencode-go/",
        ] {
            assert!(rates(rejected, "standard", 100_000).is_none(), "{rejected}");
        }
        assert!(rates("opencode-go/gpt-6-luna", "standard", 0).is_some());
        assert!(rates("opencode-go/claude-haiku-5-5", "standard", 0).is_some());
        assert!(rates("opencode-go/gemini-4-neon", "standard", 0).is_some());
    }

    #[test]
    fn explicit_rates_follow_context_bands_and_standard_tier_only() {
        let short = rates("opencode-go/gpt-6-luna", "standard", 272_000).unwrap();
        assert_eq!(short.input_per_million, 0.10);
        assert_eq!(short.cached_input_per_million, Some(0.01));
        assert_eq!(short.cache_write_input_per_million, Some(0.125));
        assert_eq!(short.long_write_per_million, Some(0.25));
        assert_eq!(short.output_per_million, 0.50);
        let long = rates("opencode-go/gpt-6-luna", "standard", 272_001).unwrap();
        assert_eq!(long.input_per_million, 0.20);
        assert_eq!(long.cached_input_per_million, Some(0.02));
        assert_eq!(long.cache_write_input_per_million, Some(0.25));
        assert_eq!(long.long_write_per_million, Some(0.50));
        assert_eq!(long.output_per_million, 0.75);

        let haiku_short = rates("opencode-go/claude-haiku-5-5", "standard", 100_000).unwrap();
        assert_eq!(haiku_short.input_per_million, 0.10);
        assert_eq!(haiku_short.output_per_million, 0.50);
        let haiku_long = rates("opencode-go/claude-haiku-5-5", "standard", 100_001).unwrap();
        assert_eq!(haiku_long.input_per_million, 0.50);
        assert_eq!(haiku_long.output_per_million, 2.50);

        for tier in ["batch", "flex", "priority", "fast", "free", "auto", ""] {
            assert!(rates("opencode-go/gpt-6-luna", tier, 0).is_none(), "{tier}");
        }
    }

    #[test]
    fn kimi_standard_rates_include_both_cache_durations() {
        let kimi = rates("opencode-go/kimi-k3.1-pro", "standard", 0).unwrap();
        assert_eq!(kimi.input_per_million, 2.0);
        assert_eq!(kimi.cached_input_per_million, Some(0.2));
        assert_eq!(kimi.cache_write_input_per_million, Some(2.0));
        assert_eq!(kimi.long_write_per_million, Some(4.0));
        assert_eq!(kimi.output_per_million, 10.0);
    }

    #[test]
    fn missing_cache_write_category_stays_unpriced() {
        let rates = rates("opencode-go/gemini-4-neon", "standard", 0).unwrap();
        assert_eq!(rates.cached_input_per_million, Some(0.15));
        assert_eq!(rates.cache_write_input_per_million, None);
    }
}
