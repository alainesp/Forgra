//! OpenCode Go and Console text-model catalog.
//!
//! Prices are OpenCode's published effective USD rates per million text
//! tokens, verified 2026-12-23 against:
//! - Go: https://opencode.ai/inference/go/v1/models (pricing assumptions in
//!   https://opencode.ai/docs/console/go and https://opencode.ai/console/go#pricing)
//! - Console: https://opencode.ai/inference/v1/models (pricing assumptions in
//!   https://opencode.ai/docs/console/models#pricing)
//! - Official pricing schema: https://opencode.ai/docs/console/api/models
//!
//! Only Standard chat text pricing is recorded. Third-party Console
//! connections, embedding, decision and non-text entries, and service-tier or
//! batch multipliers are excluded. Reasoning tokens are billed as output
//! tokens. Go DeepSeek models use fixed peak rates at every hour. Console
//! Gemini 3.6/3.7/3.8 Flash use their published 50% promotion through
//! December 31, 2026 and double on January 1, 2027 through `PricingPeriod`.
//! Undated promotions (GLM 5.3, Mistral Large 4, DeepSeek V4.1 Flash and the
//! temporary `-fast` variants in the feed) are recorded at their current
//! effective rates and must be reviewed manually when the feeds change.
use super::catalog::{cached, cached_write, writes, writes_5m_1h};
use super::{PricingPeriod, TokenRates};

const GO_SOURCE: &str = "https://opencode.ai/inference/go/v1/models";
const CONSOLE_SOURCE: &str = "https://opencode.ai/inference/v1/models";
const VERIFIED: &str = "2026-12-23";

#[derive(Debug, Clone, Copy)]
pub(super) struct Entry {
    pub(super) id: &'static str,
    short: TokenRates,
    long: Option<(u64, TokenRates)>,
    january: Option<TokenRates>,
    pub(super) source: &'static str,
    pub(super) verified: &'static str,
}

const fn go(id: &'static str, short: TokenRates) -> Entry {
    Entry {
        id,
        short,
        long: None,
        january: None,
        source: GO_SOURCE,
        verified: VERIFIED,
    }
}

const fn go_long(id: &'static str, threshold: u64, short: TokenRates, long: TokenRates) -> Entry {
    Entry {
        id,
        short,
        long: Some((threshold, long)),
        january: None,
        source: GO_SOURCE,
        verified: VERIFIED,
    }
}

const fn console(id: &'static str, short: TokenRates) -> Entry {
    Entry {
        id,
        short,
        long: None,
        january: None,
        source: CONSOLE_SOURCE,
        verified: VERIFIED,
    }
}

const fn console_long(
    id: &'static str,
    threshold: u64,
    short: TokenRates,
    long: TokenRates,
) -> Entry {
    Entry {
        id,
        short,
        long: Some((threshold, long)),
        january: None,
        source: CONSOLE_SOURCE,
        verified: VERIFIED,
    }
}

const fn console_january(id: &'static str, short: TokenRates, january: TokenRates) -> Entry {
    Entry {
        id,
        short,
        long: None,
        january: Some(january),
        source: CONSOLE_SOURCE,
        verified: VERIFIED,
    }
}

// 33 chat models currently advertised by OpenCode Go. Go DeepSeek rates are
// fixed peak rates (2x the feed's off-peak base rates).
#[rustfmt::skip]
pub(super) const GO_ENTRIES: &[Entry] = &[
    go("opencode-go/beam-contributor", cached(0.0, 0.0, 0.0)),
    go_long("opencode-go/claude-haiku-5-5", 100_000, cached_write(0.1, 0.01, 0.125, 0.5), cached_write(0.5, 0.05, 0.625, 2.5)),
    go("opencode-go/deepseek-v4-pro", cached(1.32, 0.044, 3.96)),
    go("opencode-go/deepseek-v4.1-flash", cached(0.3, 0.006, 1.2)),
    go("opencode-go/deepseek-v4.1-flash-fast", cached(0.6, 0.012, 2.4)),
    go("opencode-go/gemini-4-argon", cached(4.0, 0.2, 20.0)),
    go("opencode-go/glm-5.3", cached(1.4, 0.26, 4.4)),
    go("opencode-go/glm-5.3-fast", cached(2.8, 0.52, 8.8)),
    go("opencode-go/glm-5.3-flash", cached(0.15, 0.03, 0.5)),
    go("opencode-go/glm-5.4", cached(1.4, 0.26, 4.4)),
    go_long("opencode-go/gpt-5.6-luna", 272_000, writes(0.2, 0.02, 0.25, 0.5, 1.2), writes(0.4, 0.04, 0.5, 1.0, 1.8)),
    go_long("opencode-go/gpt-6-luna", 272_000, writes(0.1, 0.01, 0.125, 0.25, 0.5), writes(0.2, 0.02, 0.25, 0.5, 0.75)),
    go_long("opencode-go/grok-4.7", 200_000, cached(2.0, 0.5, 6.0), cached(4.0, 1.0, 12.0)),
    go("opencode-go/hy4", cached(0.834, 0.042, 2.501)),
    go("opencode-go/hy4-flash", cached(0.07, 0.003, 0.281)),
    go("opencode-go/iceman-contributor-free", cached(0.0, 0.0, 0.0)),
    go("opencode-go/kimi-k3", cached_write(3.0, 0.3, 3.0, 15.0)),
    go("opencode-go/kimi-k3.1-pro", cached_write(2.0, 0.2, 2.0, 10.0)),
    go("opencode-go/kimi-k3.1-pro-fast", cached_write(4.0, 0.4, 4.0, 20.0)),
    go("opencode-go/kimi-k3.2-flash", cached_write(0.3, 0.006, 0.3, 1.2)),
    go("opencode-go/longcat-2.5", cached_write(0.3, 0.006, 0.0, 1.2)),
    go("opencode-go/mimo-v2.6-flash", cached(0.14, 0.0028, 0.28)),
    go("opencode-go/mimo-v2.6-pro", cached(0.435, 0.003625, 0.87)),
    go_long("opencode-go/minimax-m3", 512_000, cached(0.3, 0.06, 1.2), cached(0.6, 0.12, 2.4)),
    go("opencode-go/minimax-m3.1-flash", cached(0.15, 0.015, 0.6)),
    go("opencode-go/minimax-m4", cached(0.8, 0.05, 3.1)),
    go("opencode-go/muse-ember-1.1", cached(0.07, 0.002, 0.35)),
    go_long("opencode-go/qwen3.7-plus", 256_000, cached_write(0.4, 0.04, 0.5, 1.6), cached_write(1.2, 0.12, 1.5, 4.8)),
    go("opencode-go/qwen3.8-flash", cached_write(0.15, 0.016, 0.2, 0.47)),
    go("opencode-go/qwen3.8-max", cached_write(2.0, 0.25, 2.5, 6.0)),
    go("opencode-go/qwen4-max", writes_5m_1h(1.5, 0.075, 1.875, 3.0, 4.5)),
    go("opencode-go/step-5", cached(1.0, 0.1, 2.7)),
    go("opencode-go/subq-savant-1.4-free", cached(0.0, 0.0, 0.0)),
];

// 94 chat models currently advertised by OpenCode Console. Standard rates only;
// dated Gemini Flash promotion increases use `PricingPeriod::JanuaryRates`.
#[rustfmt::skip]
pub(super) const CONSOLE_ENTRIES: &[Entry] = &[
    console("opencode/amazon-ergo-1.0", cached_write(1.1, 0.033, 1.375, 3.3)),
    console("opencode/big-pickle", cached_write(0.0, 0.0, 0.0, 0.0)),
    console("opencode/claude-fable-5", cached_write(10.0, 1.0, 12.5, 50.0)),
    console("opencode/claude-fable-5-1", cached_write(10.0, 0.25, 12.5, 50.0)),
    console("opencode/claude-fable-5-2", cached_write(8.0, 0.2, 10.0, 40.0)),
    console("opencode/claude-haiku-4-5", cached_write(1.0, 0.1, 1.25, 5.0)),
    console_long("opencode/claude-haiku-5-5", 100_000, cached_write(0.1, 0.01, 0.125, 0.5), cached_write(0.5, 0.05, 0.625, 2.5)),
    console("opencode/claude-opus-4-5", cached_write(5.0, 0.5, 6.25, 25.0)),
    console("opencode/claude-opus-4-6", cached_write(5.0, 0.5, 6.25, 25.0)),
    console("opencode/claude-opus-4-7", cached_write(5.0, 0.5, 6.25, 25.0)),
    console("opencode/claude-opus-4-8", cached_write(5.0, 0.5, 6.25, 25.0)),
    console("opencode/claude-opus-5", cached_write(5.0, 0.5, 6.25, 25.0)),
    console("opencode/claude-opus-5-5", cached_write(4.0, 0.2, 5.0, 20.0)),
    console("opencode/claude-opus-5-6", cached_write(4.0, 0.2, 5.0, 20.0)),
    console("opencode/claude-sonnet-4-6", cached_write(3.0, 0.3, 3.75, 15.0)),
    console("opencode/claude-sonnet-5", cached_write(2.0, 0.2, 2.5, 10.0)),
    console("opencode/claude-sonnet-5-5", cached_write(2.0, 0.1, 2.5, 10.0)),
    console("opencode/claude-sonnet-5-6", cached_write(2.0, 0.1, 2.5, 10.0)),
    console("opencode/deepseek-v4-pro", cached(1.74, 0.145, 3.48)),
    console("opencode/deepseek-v4.1-flash", cached(0.12, 0.0024, 0.48)),
    console("opencode/deepseek-v4.1-flash-fast", cached(0.6, 0.012, 2.4)),
    console("opencode/deepseek-v4.1-flash-free", cached(0.0, 0.0, 0.0)),
    console("opencode/deepseek-v4.1-flash-ultra-fast", cached(1.2, 0.024, 4.8)),
    console("opencode/flint-v1.1-free", cached(0.0, 0.0, 0.0)),
    console("opencode/gemini-3.5-flash", cached(1.5, 0.15, 9.0)),
    console("opencode/gemini-3.5-flash-lite", cached(0.3, 0.03, 2.5)),
    console_january("opencode/gemini-3.6-flash", cached(0.75, 0.075, 3.75), cached(1.5, 0.15, 7.5)),
    console_january("opencode/gemini-3.7-flash", cached(0.75, 0.075, 3.75), cached(1.5, 0.15, 7.5)),
    console_january("opencode/gemini-3.8-flash", cached(0.75, 0.075, 3.75), cached(1.5, 0.15, 7.5)),
    console("opencode/gemini-4-argon", cached(4.0, 0.2, 20.0)),
    console("opencode/gemini-4-carbon", cached(4.0, 0.2, 20.0)),
    console("opencode/gemini-4-hydrogen", cached(1.5, 0.075, 7.5)),
    console("opencode/gemini-4-neon", cached(3.0, 0.15, 15.0)),
    console("opencode/gemini-helium", cached(1.5, 0.075, 7.5)),
    console("opencode/glm-5.3", cached(0.56, 0.104, 1.76)),
    console("opencode/glm-5.3-fast", cached(2.8, 0.52, 8.8)),
    console("opencode/glm-5.3-flash", cached(0.15, 0.03, 0.5)),
    console("opencode/gpt-5", cached(1.07, 0.107, 8.5)),
    console("opencode/gpt-5-codex", cached(1.07, 0.107, 8.5)),
    console("opencode/gpt-5.1", cached(1.07, 0.107, 8.5)),
    console("opencode/gpt-5.1-codex", cached(1.07, 0.107, 8.5)),
    console("opencode/gpt-5.1-codex-max", cached(1.25, 0.125, 10.0)),
    console("opencode/gpt-5.1-codex-mini", cached(0.25, 0.025, 2.0)),
    console("opencode/gpt-5.2", cached(1.75, 0.175, 14.0)),
    console("opencode/gpt-5.2-codex", cached(1.75, 0.175, 14.0)),
    console("opencode/gpt-5.3-codex", cached(1.75, 0.175, 14.0)),
    console("opencode/gpt-5.3-codex-spark", cached(1.75, 0.175, 14.0)),
    console_long("opencode/gpt-5.4", 272_000, cached(2.5, 0.25, 15.0), cached(5.0, 0.5, 22.5)),
    console("opencode/gpt-5.4-mini", cached(0.75, 0.075, 4.5)),
    console("opencode/gpt-5.4-nano", cached(0.2, 0.02, 1.25)),
    console("opencode/gpt-5.4-pro", cached(30.0, 30.0, 180.0)),
    console_long("opencode/gpt-5.5", 272_000, cached(5.0, 0.5, 30.0), cached(10.0, 1.0, 45.0)),
    console("opencode/gpt-5.5-pro", cached(30.0, 30.0, 180.0)),
    console_long("opencode/gpt-5.6-luna", 272_000, writes(0.2, 0.02, 0.25, 0.5, 1.2), writes(0.4, 0.04, 0.5, 1.0, 1.8)),
    console_long("opencode/gpt-5.6-sol", 272_000, writes(4.0, 0.4, 5.0, 10.0, 20.0), writes(8.0, 0.8, 10.0, 20.0, 30.0)),
    console_long("opencode/gpt-5.6-terra", 272_000, writes(2.0, 0.2, 2.5, 5.0, 12.0), writes(4.0, 0.4, 5.0, 10.0, 18.0)),
    console_long("opencode/gpt-6-astra", 272_000, writes(10.0, 1.0, 12.5, 25.0, 50.0), writes(20.0, 2.0, 25.0, 50.0, 75.0)),
    console_long("opencode/gpt-6-luna", 272_000, writes(0.1, 0.01, 0.125, 0.25, 0.5), writes(0.2, 0.02, 0.25, 0.5, 0.75)),
    console_long("opencode/gpt-6-sol", 272_000, writes(2.0, 0.2, 2.5, 5.0, 10.0), writes(4.0, 0.4, 5.0, 10.0, 15.0)),
    console_long("opencode/gpt-6.1-sol", 272_000, writes(2.0, 0.1, 2.5, 5.0, 10.0), writes(4.0, 0.2, 5.0, 10.0, 15.0)),
    console_long("opencode/gpt-6.2-astra", 272_000, writes(8.0, 0.4, 10.0, 20.0, 40.0), writes(16.0, 0.8, 20.0, 40.0, 60.0)),
    console_long("opencode/gpt-6.2-sol", 272_000, writes(2.0, 0.1, 2.5, 5.0, 10.0), writes(4.0, 0.2, 5.0, 10.0, 15.0)),
    console_long("opencode/gpt-6.3-astra", 272_000, writes(8.0, 0.4, 10.0, 20.0, 40.0), writes(16.0, 0.8, 20.0, 40.0, 60.0)),
    console_long("opencode/grok-4.5", 200_000, cached(2.0, 0.3, 6.0), cached(4.0, 0.6, 12.0)),
    console_long("opencode/grok-4.6", 200_000, cached(2.0, 0.5, 6.0), cached(4.0, 1.0, 12.0)),
    console_long("opencode/grok-4.7", 200_000, cached(2.0, 0.5, 6.0), cached(4.0, 1.0, 12.0)),
    console("opencode/grok-build-0.1", cached(1.0, 0.2, 2.0)),
    console("opencode/hy4", cached(0.834, 0.042, 2.501)),
    console("opencode/hy4-flash-free", cached(0.0, 0.0, 0.0)),
    console("opencode/iceman-free", cached(0.0, 0.0, 0.0)),
    console("opencode/kimi-k3", cached_write(3.0, 0.3, 3.0, 15.0)),
    console("opencode/kimi-k3.1-pro", cached_write(2.0, 0.2, 2.0, 10.0)),
    console("opencode/kimi-k3.1-pro-fast", cached_write(4.0, 0.4, 4.0, 20.0)),
    console("opencode/mimo-v2.6-flash-free", cached(0.0, 0.0, 0.0)),
    console("opencode/minimax-m2.5", cached(0.3, 0.06, 1.2)),
    console("opencode/minimax-m2.7", cached(0.3, 0.06, 1.2)),
    console("opencode/minimax-m3", cached(0.3, 0.06, 1.2)),
    console("opencode/minimax-m3.1-flash", cached_write(0.15, 0.015, 0.15, 0.6)),
    console("opencode/mistral-large-4", cached(0.68, 0.07, 2.09)),
    console_long("opencode/muse-ember-1.0", 200_000, cached_write(0.1, 0.004, 0.0, 0.5), cached_write(0.3, 0.012, 0.0, 1.5)),
    console("opencode/muse-ember-1.1", cached(0.07, 0.002, 0.35)),
    console("opencode/muse-ember-1.1-free", cached(0.0, 0.0, 0.0)),
    console("opencode/muse-spark-1.2", cached(1.25, 0.15, 4.25)),
    console("opencode/muse-spark-1.3", cached(1.25, 0.15, 4.25)),
    console("opencode/muse-wonder-1.0", cached(4.0, 0.2, 20.0)),
    console("opencode/nemotron-3.5-lightning-free", cached(0.0, 0.0, 0.0)),
    console("opencode/nemotron-3.5-super-vl", cached(0.15, 0.02, 0.5)),
    console("opencode/nemotron-3.5-super-vl-free", cached(0.0, 0.0, 0.0)),
    console("opencode/qwen3.5-plus", cached_write(0.2, 0.02, 0.25, 1.2)),
    console("opencode/qwen3.6-plus", cached_write(0.5, 0.05, 0.625, 3.0)),
    console("opencode/qwen3.8-flash", cached_write(0.15, 0.016, 0.2, 0.47)),
    console("opencode/qwen3.8-max", cached_write(2.0, 0.25, 2.5, 6.0)),
    console("opencode/qwen3.8-omni-flash", cached_write(0.113, 0.014, 0.113, 0.382)),
    console("opencode/subq-savant-1.4-free", cached(0.0, 0.0, 0.0)),
];

fn table(id: &str) -> Option<&'static [Entry]> {
    if id.starts_with("opencode-go/") {
        Some(GO_ENTRIES)
    } else if id.starts_with("opencode/") {
        Some(CONSOLE_ENTRIES)
    } else {
        None
    }
}

fn find(id: &str) -> Option<&'static Entry> {
    table(id)?.iter().find(|entry| entry.id == id)
}

pub(super) fn contains(id: &str) -> bool {
    find(id).is_some()
}

pub(super) fn rates(
    id: &str,
    tier: &str,
    input_tokens: u64,
    period: PricingPeriod,
) -> Option<TokenRates> {
    if tier != "standard" {
        return None;
    }
    let entry = find(id)?;
    debug_assert!(!entry.source.is_empty() && !entry.verified.is_empty());
    let rates = match entry.long {
        Some((threshold, long)) if input_tokens > threshold => long,
        Some(_) | None => entry.short,
    };
    if period >= PricingPeriod::JanuaryRates
        && let Some(january) = entry.january
    {
        return Some(january);
    }
    Some(rates)
}

#[cfg(test)]
mod tests {
    use super::super::CacheWriteRetention;
    use super::*;
    use time::macros::datetime;

    fn assert_same_rates(actual: TokenRates, expected: TokenRates, label: &str) {
        assert_eq!(
            actual.input_per_million, expected.input_per_million,
            "{label}"
        );
        assert_eq!(
            actual.cached_input_per_million, expected.cached_input_per_million,
            "{label}"
        );
        assert_eq!(
            actual.cache_write_input_per_million, expected.cache_write_input_per_million,
            "{label}"
        );
        assert_eq!(
            actual.output_per_million, expected.output_per_million,
            "{label}"
        );
        assert_eq!(
            actual.long_write_per_million, expected.long_write_per_million,
            "{label}"
        );
        assert_eq!(
            actual.cache_write_retention, expected.cache_write_retention,
            "{label}"
        );
    }

    fn catalog() -> impl Iterator<Item = &'static Entry> {
        GO_ENTRIES.iter().chain(CONSOLE_ENTRIES.iter())
    }

    #[test]
    fn catalog_covers_every_feed_chat_model_with_provenance() {
        assert_eq!(GO_ENTRIES.len(), 33);
        assert_eq!(CONSOLE_ENTRIES.len(), 94);
        assert_eq!(catalog().count(), 127);
        let mut ids = std::collections::HashSet::new();
        for entry in GO_ENTRIES {
            assert!(entry.id.starts_with("opencode-go/"), "{}", entry.id);
            assert!(entry.id.len() > "opencode-go/".len(), "{}", entry.id);
            assert!(ids.insert(entry.id), "duplicate id {}", entry.id);
            assert_eq!(entry.source, GO_SOURCE, "{}", entry.id);
            assert_eq!(entry.verified, VERIFIED, "{}", entry.id);
        }
        for entry in CONSOLE_ENTRIES {
            assert!(entry.id.starts_with("opencode/"), "{}", entry.id);
            assert!(entry.id.len() > "opencode/".len(), "{}", entry.id);
            assert!(ids.insert(entry.id), "duplicate id {}", entry.id);
            assert_eq!(entry.source, CONSOLE_SOURCE, "{}", entry.id);
            assert_eq!(entry.verified, VERIFIED, "{}", entry.id);
        }
        for entry in catalog() {
            for rate in [
                Some(entry.short.input_per_million),
                entry.short.cached_input_per_million,
                entry.short.cache_write_input_per_million,
                Some(entry.short.output_per_million),
                entry.short.long_write_per_million,
                entry.long.map(|(_, long)| long.input_per_million),
                entry.january.map(|january| january.input_per_million),
            ]
            .into_iter()
            .flatten()
            {
                assert!(rate.is_finite() && rate >= 0.0, "{}", entry.id);
            }
        }
        assert!(!contains("opencode-go/gemini-4-neon"));
        assert!(contains("opencode/gemini-4-neon"));
        let free = catalog()
            .filter(|entry| {
                entry.short.input_per_million == 0.0
                    && entry.short.cached_input_per_million == Some(0.0)
                    && entry.short.output_per_million == 0.0
                    && entry.long.is_none()
            })
            .count();
        assert_eq!(free, 13);
        let thresholds = catalog().filter(|entry| entry.long.is_some()).count();
        assert_eq!(thresholds, 23);
        let dual_writes = catalog()
            .filter(|entry| entry.short.long_write_per_million.is_some())
            .count();
        assert_eq!(dual_writes, 13);
    }

    #[test]
    fn lookup_is_exact_and_rejects_labels_and_unlisted_prefixes() {
        for rejected in [
            "gpt-6-luna",
            "GPT-6 Luna",
            "GPT 6 Luna",
            "gpt-6-luna ",
            "openai/gpt-6-luna",
            "opencode-go/GPT_6_LUNA",
            "opencode-go/gpt-6-luna-high",
            "opencode-go/deepseek-v4.1-flash-1214",
            "deepseek-flash",
            "opencode-go/kimi-k3.1-pro-high",
            "opencode/kimi-k3.2-flash",
            "kimi-k3.1-pro",
            "anthropic/claude-haiku-5-5",
            "opencode-go/gemini-4-neon",
            "opencode-go/",
            "opencode/",
            "opencode-go/unknown",
            "opencode/unknown",
            "acme/opencode-go/gpt-6-luna",
        ] {
            assert!(
                rates(rejected, "standard", 100_000, PricingPeriod::Verified).is_none(),
                "{rejected}"
            );
        }
        for accepted in [
            "opencode-go/gpt-6-luna",
            "opencode-go/claude-haiku-5-5",
            "opencode-go/gemini-4-argon",
            "opencode-go/glm-5.4",
            "opencode-go/qwen4-max",
            "opencode-go/deepseek-v4.1-flash-fast",
            "opencode/gpt-6-luna",
            "opencode/deepseek-v4.1-flash",
            "opencode/gemini-4-neon",
            "opencode/gemini-3.8-flash",
            "opencode/deepseek-v4.1-flash-fast",
            "opencode/kimi-k3.1-pro-fast",
            "opencode-go/kimi-k3.2-flash",
            "opencode/glm-5.3-fast",
        ] {
            assert!(
                rates(accepted, "standard", 0, PricingPeriod::Verified).is_some(),
                "{accepted}"
            );
        }
        assert!(
            rates(
                "opencode-go/deepseek-v4.1-flash",
                "standard",
                0,
                PricingPeriod::Verified
            )
            .unwrap()
            .input_per_million
                == 0.30
        );
        assert!(
            rates(
                "opencode/deepseek-v4.1-flash",
                "standard",
                0,
                PricingPeriod::Verified
            )
            .unwrap()
            .input_per_million
                == 0.12
        );
    }

    #[test]
    fn kimi_k3_2_flash_go_rates_are_exact_and_context_independent() {
        let expected = rates(
            "opencode-go/kimi-k3.2-flash",
            "standard",
            0,
            PricingPeriod::Verified,
        )
        .unwrap();
        assert_eq!(expected.input_per_million, 0.30);
        assert_eq!(expected.cached_input_per_million, Some(0.006));
        assert_eq!(expected.cache_write_input_per_million, Some(0.30));
        assert_eq!(expected.output_per_million, 1.20);
        assert_eq!(expected.long_write_per_million, None);
        for input_tokens in [0, 1, 100_000, 500_000, 1_000_000, u64::MAX] {
            assert_same_rates(
                rates(
                    "opencode-go/kimi-k3.2-flash",
                    "standard",
                    input_tokens,
                    PricingPeriod::Verified,
                )
                .unwrap(),
                expected,
                &format!("{input_tokens} input tokens"),
            );
        }
        for rejected in [
            "kimi-k3.2-flash",
            "Kimi K3.2 Flash",
            "opencode/kimi-k3.2-flash",
            "opencode-go/kimi-k3.2-flash-fast",
            "opencode-go/Kimi-K3.2-Flash",
            "opencode-go/kimi-k3.2",
            "opencode-go/kimi-k3.2-flash-high",
        ] {
            assert!(
                rates(rejected, "standard", 0, PricingPeriod::Verified).is_none(),
                "{rejected}"
            );
        }
        for tier in ["batch", "flex", "priority", "fast", "free"] {
            assert!(
                rates(
                    "opencode-go/kimi-k3.2-flash",
                    tier,
                    0,
                    PricingPeriod::Verified
                )
                .is_none(),
                "{tier}"
            );
        }
    }

    #[test]
    fn explicit_rates_follow_context_bands_and_standard_tier_only() {
        let short = rates(
            "opencode-go/gpt-6-luna",
            "standard",
            272_000,
            PricingPeriod::Verified,
        )
        .unwrap();
        assert_eq!(short.input_per_million, 0.10);
        assert_eq!(short.cached_input_per_million, Some(0.01));
        assert_eq!(short.cache_write_input_per_million, Some(0.125));
        assert_eq!(short.long_write_per_million, Some(0.25));
        assert_eq!(short.output_per_million, 0.50);
        assert_eq!(
            short.cache_write_retention,
            CacheWriteRetention::ThirtyMinutesTwelveHours
        );
        let long = rates(
            "opencode-go/gpt-6-luna",
            "standard",
            272_001,
            PricingPeriod::Verified,
        )
        .unwrap();
        assert_eq!(long.input_per_million, 0.20);
        assert_eq!(long.cached_input_per_million, Some(0.02));
        assert_eq!(long.cache_write_input_per_million, Some(0.25));
        assert_eq!(long.long_write_per_million, Some(0.50));
        assert_eq!(long.output_per_million, 0.75);

        let haiku_short = rates(
            "opencode-go/claude-haiku-5-5",
            "standard",
            100_000,
            PricingPeriod::Verified,
        )
        .unwrap();
        assert_eq!(haiku_short.input_per_million, 0.10);
        assert_eq!(haiku_short.cache_write_input_per_million, Some(0.125));
        assert_eq!(haiku_short.long_write_per_million, None);
        assert_eq!(haiku_short.output_per_million, 0.50);
        let haiku_long = rates(
            "opencode-go/claude-haiku-5-5",
            "standard",
            100_001,
            PricingPeriod::Verified,
        )
        .unwrap();
        assert_eq!(haiku_long.input_per_million, 0.50);
        assert_eq!(haiku_long.cache_write_input_per_million, Some(0.625));
        assert_eq!(haiku_long.output_per_million, 2.50);

        for tier in ["batch", "flex", "priority", "fast", "free", "auto", ""] {
            assert!(
                rates("opencode-go/gpt-6-luna", tier, 0, PricingPeriod::Verified).is_none(),
                "{tier}"
            );
        }
    }

    #[test]
    fn all_context_dependent_entries_switch_above_their_published_thresholds() {
        let mut count = 0;
        for entry in catalog().filter(|entry| entry.long.is_some()) {
            count += 1;
            let (threshold, long) = entry.long.unwrap();
            let at = rates(entry.id, "standard", threshold, PricingPeriod::Verified).unwrap();
            assert_same_rates(at, entry.short, &format!("{} at threshold", entry.id));
            let over = rates(entry.id, "standard", threshold + 1, PricingPeriod::Verified).unwrap();
            assert_same_rates(over, long, &format!("{} above threshold", entry.id));
            let unknown = rates(entry.id, "standard", 0, PricingPeriod::Verified).unwrap();
            assert_same_rates(
                unknown,
                entry.short,
                &format!("{} unknown boundary", entry.id),
            );
        }
        assert_eq!(count, 23);
        assert_eq!(
            find("opencode-go/grok-4.7").unwrap().long.unwrap().0,
            200_000
        );
        assert_eq!(
            find("opencode-go/claude-haiku-5-5")
                .unwrap()
                .long
                .unwrap()
                .0,
            100_000
        );
        assert_eq!(
            find("opencode-go/qwen3.7-plus").unwrap().long.unwrap().0,
            256_000
        );
        assert_eq!(
            find("opencode-go/minimax-m3").unwrap().long.unwrap().0,
            512_000
        );
        assert_eq!(
            find("opencode/gpt-6.3-astra").unwrap().long.unwrap().0,
            272_000
        );
    }

    #[test]
    fn dual_cache_write_durations_and_scalar_writes_are_recorded() {
        for id in ["opencode-go/gpt-6-luna", "opencode/gpt-6-luna"] {
            let rates = rates(id, "standard", 0, PricingPeriod::Verified).unwrap();
            assert_eq!(rates.cache_write_input_per_million, Some(0.125));
            assert_eq!(rates.long_write_per_million, Some(0.25));
            assert_eq!(
                rates.cache_write_retention,
                CacheWriteRetention::ThirtyMinutesTwelveHours
            );
        }
        let qwen = rates(
            "opencode-go/qwen4-max",
            "standard",
            0,
            PricingPeriod::Verified,
        )
        .unwrap();
        assert_eq!(qwen.input_per_million, 1.5);
        assert_eq!(qwen.cached_input_per_million, Some(0.075));
        assert_eq!(qwen.cache_write_input_per_million, Some(1.875));
        assert_eq!(qwen.long_write_per_million, Some(3.0));
        assert_eq!(qwen.output_per_million, 4.5);
        assert_eq!(
            qwen.cache_write_retention,
            CacheWriteRetention::FiveMinutesOneHour
        );

        let kimi = rates(
            "opencode-go/kimi-k3.1-pro",
            "standard",
            0,
            PricingPeriod::Verified,
        )
        .unwrap();
        assert_eq!(kimi.input_per_million, 2.0);
        assert_eq!(kimi.cached_input_per_million, Some(0.2));
        assert_eq!(kimi.cache_write_input_per_million, Some(2.0));
        assert_eq!(kimi.long_write_per_million, None);
        assert_eq!(kimi.output_per_million, 10.0);

        let longcat = rates(
            "opencode-go/longcat-2.5",
            "standard",
            0,
            PricingPeriod::Verified,
        )
        .unwrap();
        assert_eq!(longcat.cache_write_input_per_million, Some(0.0));
        assert_eq!(longcat.long_write_per_million, None);

        let no_write = rates(
            "opencode/gemini-4-neon",
            "standard",
            0,
            PricingPeriod::Verified,
        )
        .unwrap();
        assert_eq!(no_write.cached_input_per_million, Some(0.15));
        assert_eq!(no_write.cache_write_input_per_million, None);
    }

    #[test]
    fn go_deepseek_uses_fixed_peak_rates_for_all_three_time_dependent_models() {
        for (id, input, cached, output) in [
            ("opencode-go/deepseek-v4.1-flash", 0.30, 0.006, 1.20),
            ("opencode-go/deepseek-v4-pro", 1.32, 0.044, 3.96),
            ("opencode-go/deepseek-v4.1-flash-fast", 0.60, 0.012, 2.40),
        ] {
            let rates = rates(id, "standard", 0, PricingPeriod::Verified).unwrap();
            assert_eq!(rates.input_per_million, input, "{id}");
            assert_eq!(rates.cached_input_per_million, Some(cached), "{id}");
            assert_eq!(rates.output_per_million, output, "{id}");
            assert_eq!(rates.cache_write_input_per_million, None, "{id}");
        }
        let console = rates(
            "opencode/deepseek-v4.1-flash",
            "standard",
            0,
            PricingPeriod::Verified,
        )
        .unwrap();
        assert_eq!(console.input_per_million, 0.12);
        assert_eq!(console.cached_input_per_million, Some(0.0024));
        assert_eq!(console.output_per_million, 0.48);
    }

    #[test]
    fn free_and_promotional_rates_match_the_published_feeds() {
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
            let rates = rates(id, "standard", 1_000_000, PricingPeriod::Verified).unwrap();
            assert_eq!(rates.input_per_million, 0.0, "{id}");
            assert_eq!(rates.cached_input_per_million, Some(0.0), "{id}");
            assert_eq!(rates.output_per_million, 0.0, "{id}");
        }
        let glm = rates("opencode/glm-5.3", "standard", 0, PricingPeriod::Verified).unwrap();
        assert_eq!(glm.input_per_million, 0.56);
        assert_eq!(glm.cached_input_per_million, Some(0.104));
        assert_eq!(glm.output_per_million, 1.76);
        let glm_go = rates(
            "opencode-go/glm-5.3",
            "standard",
            0,
            PricingPeriod::Verified,
        )
        .unwrap();
        assert_eq!(glm_go.input_per_million, 1.4);
        assert_eq!(glm_go.cached_input_per_million, Some(0.26));
        assert_eq!(glm_go.output_per_million, 4.4);
        let mistral = rates(
            "opencode/mistral-large-4",
            "standard",
            0,
            PricingPeriod::Verified,
        )
        .unwrap();
        assert_eq!(mistral.input_per_million, 0.68);
        assert_eq!(mistral.cached_input_per_million, Some(0.07));
        assert_eq!(mistral.output_per_million, 2.09);
    }

    #[test]
    fn console_gemini_flash_uses_dated_promotion_boundary() {
        let before = PricingPeriod::at(datetime!(2026-12-31 23:59:59 UTC));
        let after = PricingPeriod::at(datetime!(2027-01-01 00:00 UTC));
        assert_eq!(before, PricingPeriod::Verified);
        assert_eq!(after, PricingPeriod::JanuaryRates);
        for id in [
            "opencode/gemini-3.6-flash",
            "opencode/gemini-3.7-flash",
            "opencode/gemini-3.8-flash",
        ] {
            let promo = rates(id, "standard", 0, before).unwrap();
            assert_eq!(promo.input_per_million, 0.75, "{id}");
            assert_eq!(promo.cached_input_per_million, Some(0.075), "{id}");
            assert_eq!(promo.output_per_million, 3.75, "{id}");
            let regular = rates(id, "standard", 0, after).unwrap();
            assert_eq!(regular.input_per_million, 1.5, "{id}");
            assert_eq!(regular.cached_input_per_million, Some(0.15), "{id}");
            assert_eq!(regular.output_per_million, 7.5, "{id}");
        }
        for id in ["opencode/gpt-6-luna", "opencode-go/deepseek-v4.1-flash"] {
            let current = rates(id, "standard", 0, before).unwrap();
            let january = rates(id, "standard", 0, after).unwrap();
            assert_same_rates(january, current, id);
        }
    }
}
