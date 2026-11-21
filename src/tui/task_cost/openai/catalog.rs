//! Direct OpenAI USD per million tokens. All source groups verified 2026-11-21.
//! IDs and snapshots reconciled with https://developers.openai.com/api/docs/models/all.md
//! and https://developers.openai.com/api/docs/deprecations.md.

use super::{ContextRates::*, Model, PricingPeriod, Promotion, ServiceTier::*, model};
use crate::tui::task_cost::TokenRates;

const fn uncached(input: f64, output: f64) -> TokenRates {
    TokenRates::without_cached_input(input, output)
}
const fn cached(input: f64, read: f64, output: f64) -> TokenRates {
    TokenRates::new(input, read, output)
}
const fn writes(input: f64, read: f64, write_30m: f64, write_12h: f64, output: f64) -> TokenRates {
    TokenRates::with_cache_writes(input, read, write_30m, write_12h, output)
}

#[rustfmt::skip]
pub(super) const MODELS: &[Model] = &[
    // Flagship pricing tables, including Fast, Batch, Flex and Ultrafast list prices.
    // Additional retired Fast rates and short-context exclusions: https://openai.com/api-fast-mode/
    // https://developers.openai.com/api/docs/pricing.md
    model(&["gpt-6.2-astra"], &[
        (Standard, Split(writes(8.0, 0.4, 10.0, 20.0, 40.0), writes(16.0, 0.8, 20.0, 40.0, 60.0))),
        (Batch, Split(writes(4.0, 0.2, 5.0, 10.0, 20.0), writes(8.0, 0.4, 10.0, 20.0, 30.0))),
        (Fast, Split(writes(16.0, 0.8, 20.0, 40.0, 80.0), writes(32.0, 1.6, 40.0, 80.0, 120.0))),
        (Ultrafast, Split(writes(48.0, 2.4, 60.0, 120.0, 240.0), writes(96.0, 4.8, 120.0, 240.0, 360.0))),
    ]).promotion(Promotion::IntroductoryUltrafast),
    model(&["gpt-6.2-sol"], &[
        (Standard, Split(writes(2.0, 0.1, 2.5, 5.0, 10.0), writes(4.0, 0.2, 5.0, 10.0, 15.0))),
        (Batch, Split(writes(1.0, 0.05, 1.25, 2.5, 5.0), writes(2.0, 0.1, 2.5, 5.0, 7.5))),
        (Fast, Split(writes(4.0, 0.2, 5.0, 10.0, 20.0), writes(8.0, 0.4, 10.0, 20.0, 30.0))),
        (Ultrafast, Split(writes(12.0, 0.6, 15.0, 30.0, 60.0), writes(24.0, 1.2, 30.0, 60.0, 90.0))),
    ]).promotion(Promotion::IntroductoryUltrafast),
    model(&["gpt-6-astra"], &[
        (Standard, Split(writes(10.0, 1.0, 12.5, 25.0, 50.0), writes(20.0, 2.0, 25.0, 50.0, 75.0))),
        (Batch, Split(writes(5.0, 0.5, 6.25, 12.5, 25.0), writes(10.0, 1.0, 12.5, 25.0, 37.5))),
        (Flex, Split(writes(5.0, 0.5, 6.25, 12.5, 25.0), writes(10.0, 1.0, 12.5, 25.0, 37.5))),
        (Fast, Split(writes(20.0, 2.0, 25.0, 50.0, 100.0), writes(40.0, 4.0, 50.0, 100.0, 150.0))),
        (Ultrafast, Split(writes(60.0, 6.0, 75.0, 150.0, 300.0), writes(120.0, 12.0, 150.0, 300.0, 450.0))),
    ]),
    model(&["gpt-6.1-sol"], &[
        (Standard, Split(writes(2.0, 0.1, 2.5, 5.0, 10.0), writes(4.0, 0.2, 5.0, 10.0, 15.0))),
        (Batch, Split(writes(1.0, 0.05, 1.25, 2.5, 5.0), writes(2.0, 0.1, 2.5, 5.0, 7.5))),
        (Flex, Split(writes(1.0, 0.05, 1.25, 2.5, 5.0), writes(2.0, 0.1, 2.5, 5.0, 7.5))),
        (Fast, Split(writes(4.0, 0.2, 5.0, 10.0, 20.0), writes(8.0, 0.4, 10.0, 20.0, 30.0))),
        (Ultrafast, Split(writes(12.0, 0.6, 15.0, 30.0, 60.0), writes(24.0, 1.2, 30.0, 60.0, 90.0))),
    ]),
    model(&["gpt-6.1-terra"], &[
        (Standard, Split(writes(1.0, 0.05, 1.25, 2.5, 5.0), writes(2.0, 0.1, 2.5, 5.0, 7.5))),
        (Batch, Split(writes(0.5, 0.025, 0.625, 1.25, 2.5), writes(1.0, 0.05, 1.25, 2.5, 3.75))),
        (Flex, Split(writes(0.5, 0.025, 0.625, 1.25, 2.5), writes(1.0, 0.05, 1.25, 2.5, 3.75))),
        (Fast, Split(writes(2.0, 0.1, 2.5, 5.0, 10.0), writes(4.0, 0.2, 5.0, 10.0, 15.0))),
    ]),
    model(&["gpt-6-luna"], &[
        (Standard, Split(writes(0.1, 0.01, 0.125, 0.25, 0.5), writes(0.2, 0.02, 0.25, 0.5, 0.75))),
        (Batch, Split(writes(0.05, 0.005, 0.0625, 0.125, 0.25), writes(0.1, 0.01, 0.125, 0.25, 0.375))),
        (Flex, Split(writes(0.05, 0.005, 0.0625, 0.125, 0.25), writes(0.1, 0.01, 0.125, 0.25, 0.375))),
        (Fast, Split(writes(0.2, 0.02, 0.25, 0.5, 1.0), writes(0.4, 0.04, 0.5, 1.0, 1.5))),
    ]),
    model(&["gpt-6-sol"], &[
        (Standard, Split(writes(2.0, 0.2, 2.5, 5.0, 10.0), writes(4.0, 0.4, 5.0, 10.0, 15.0))),
        (Batch, Split(writes(1.0, 0.1, 1.25, 2.5, 5.0), writes(2.0, 0.2, 2.5, 5.0, 7.5))),
        (Flex, Split(writes(1.0, 0.1, 1.25, 2.5, 5.0), writes(2.0, 0.2, 2.5, 5.0, 7.5))),
        (Fast, Split(writes(4.0, 0.4, 5.0, 10.0, 20.0), writes(8.0, 0.8, 10.0, 20.0, 30.0))),
    ]),
    model(&["gpt-5.6-sol", "gpt-5.6", "gpt-daybreak-blue-latest"], &[
        (Standard, Split(writes(4.0, 0.4, 5.0, 10.0, 20.0), writes(8.0, 0.8, 10.0, 20.0, 30.0))),
        (Batch, Split(writes(2.0, 0.2, 2.5, 5.0, 10.0), writes(4.0, 0.4, 5.0, 10.0, 15.0))),
        (Flex, Split(writes(2.0, 0.2, 2.5, 5.0, 10.0), writes(4.0, 0.4, 5.0, 10.0, 15.0))),
        (Fast, Split(writes(8.0, 0.8, 10.0, 20.0, 40.0), writes(16.0, 1.6, 20.0, 40.0, 60.0))),
    ]).promotion(Promotion::LastVerifiedUntil(PricingPeriod::SolPromotionEnded)),
    model(&["gpt-5.6-terra"], &[
        (Standard, Split(writes(2.0, 0.2, 2.5, 5.0, 12.0), writes(4.0, 0.4, 5.0, 10.0, 18.0))),
        (Batch, Split(writes(1.0, 0.1, 1.25, 2.5, 6.0), writes(2.0, 0.2, 2.5, 5.0, 9.0))),
        (Flex, Split(writes(1.0, 0.1, 1.25, 2.5, 6.0), writes(2.0, 0.2, 2.5, 5.0, 9.0))),
        (Fast, Split(writes(4.0, 0.4, 5.0, 10.0, 24.0), writes(8.0, 0.8, 10.0, 20.0, 36.0))),
    ]),
    model(&["gpt-5.6-luna"], &[
        (Standard, Split(writes(0.2, 0.02, 0.25, 0.5, 1.2), writes(0.4, 0.04, 0.5, 1.0, 1.8))),
        (Batch, Split(writes(0.1, 0.01, 0.125, 0.25, 0.6), writes(0.2, 0.02, 0.25, 0.5, 0.9))),
        (Flex, Split(writes(0.1, 0.01, 0.125, 0.25, 0.6), writes(0.2, 0.02, 0.25, 0.5, 0.9))),
        (Fast, Split(writes(0.4, 0.04, 0.5, 1.0, 2.4), writes(0.8, 0.08, 1.0, 2.0, 3.6))),
    ]),
    model(&["gpt-5.5", "gpt-5.5-2026-04-23"], &[
        (Standard, Split(cached(5.0, 0.5, 30.0), cached(10.0, 1.0, 45.0))),
        (Batch, Split(cached(2.5, 0.25, 15.0), cached(5.0, 0.5, 22.5))),
        (Flex, Split(cached(2.5, 0.25, 15.0), cached(5.0, 0.5, 22.5))),
        (Fast, ShortOnly(cached(12.5, 1.25, 75.0))),
    ]),
    model(&["gpt-5.5-pro", "gpt-5.5-pro-2026-04-23"], &[
        (Standard, Split(uncached(30.0, 180.0), uncached(60.0, 270.0))),
        (Batch, ShortOnly(uncached(15.0, 90.0))),
        (Flex, ShortOnly(uncached(15.0, 90.0))),
    ]),
    model(&["gpt-5.4", "gpt-5.4-2026-03-05"], &[
        (Standard, Split(cached(2.5, 0.25, 15.0), cached(5.0, 0.5, 22.5))),
        (Batch, Split(cached(1.25, 0.13, 7.5), cached(2.5, 0.25, 11.25))),
        (Flex, Split(cached(1.25, 0.13, 7.5), cached(2.5, 0.25, 11.25))),
        (Fast, ShortOnly(cached(5.0, 0.5, 30.0))),
    ]),
    model(&["gpt-5.4-pro", "gpt-5.4-pro-2026-03-05"], &[
        (Standard, Split(uncached(30.0, 180.0), uncached(60.0, 270.0))),
        (Batch, Split(uncached(15.0, 90.0), uncached(30.0, 135.0))),
        (Flex, Split(uncached(15.0, 90.0), uncached(30.0, 135.0))),
    ]),
    model(&["gpt-5.4-mini", "gpt-5.4-mini-2026-03-17"], &[
        (Standard, Flat(cached(0.75, 0.075, 4.5))),
        (Batch, Flat(cached(0.375, 0.0375, 2.25))),
        (Flex, Flat(cached(0.375, 0.0375, 2.25))),
        (Fast, ShortOnly(cached(1.5, 0.15, 9.0))),
    ]),
    model(&["gpt-5.4-nano", "gpt-5.4-nano-2026-03-17"], &[
        (Standard, Flat(cached(0.2, 0.02, 1.25))),
        (Batch, Flat(cached(0.1, 0.01, 0.625))),
        (Flex, Flat(cached(0.1, 0.01, 0.625))),
    ]),
    model(&["gpt-5.2", "gpt-5.2-2025-12-11"], &[
        (Standard, Flat(cached(1.75, 0.175, 14.0))),
        (Batch, Flat(cached(0.875, 0.0875, 7.0))),
        (Flex, Flat(cached(0.875, 0.0875, 7.0))),
        (Fast, Flat(cached(3.5, 0.35, 28.0))),
    ]),
    model(&["gpt-5.2-pro", "gpt-5.2-pro-2025-12-11"], &[
        (Standard, Flat(uncached(21.0, 168.0))),
        (Batch, Flat(uncached(10.5, 84.0))),
    ]),
    model(&["gpt-5.1", "gpt-5.1-2025-11-13"], &[
        (Standard, Flat(cached(1.25, 0.125, 10.0))),
        (Batch, Flat(cached(0.625, 0.0625, 5.0))),
        (Flex, Flat(cached(0.625, 0.0625, 5.0))),
        (Fast, Flat(cached(2.5, 0.25, 20.0))),
    ]),
    model(&["gpt-5", "gpt-5-2025-08-07"], &[
        (Standard, Flat(cached(1.25, 0.125, 10.0))),
        (Batch, Flat(cached(0.625, 0.0625, 5.0))),
        (Flex, Flat(cached(0.625, 0.0625, 5.0))),
        (Fast, Flat(cached(2.5, 0.25, 20.0))),
    ]),
    model(&["gpt-5-mini", "gpt-5-mini-2025-08-07"], &[
        (Standard, Flat(cached(0.25, 0.025, 2.0))),
        (Batch, Flat(cached(0.125, 0.0125, 1.0))),
        (Flex, Flat(cached(0.125, 0.0125, 1.0))),
        (Fast, Flat(cached(0.45, 0.045, 3.6))),
    ]),
    model(&["gpt-5-nano", "gpt-5-nano-2025-08-07"], &[
        (Standard, Flat(cached(0.05, 0.005, 0.4))),
        (Batch, Flat(cached(0.025, 0.0025, 0.2))),
        (Flex, Flat(cached(0.025, 0.0025, 0.2))),
    ]),
    model(&["gpt-5-pro", "gpt-5-pro-2025-10-06"], &[
        (Standard, Flat(uncached(15.0, 120.0))),
        (Batch, Flat(uncached(7.5, 60.0))),
    ]),
    model(&["gpt-4.1", "gpt-4.1-2025-04-14"], &[
        (Standard, Flat(cached(2.0, 0.5, 8.0))),
        (Batch, Flat(uncached(1.0, 4.0))),
        (Fast, Flat(cached(3.5, 0.875, 14.0))),
    ]),
    model(&["gpt-4.1-mini", "gpt-4.1-mini-2025-04-14"], &[
        (Standard, Flat(cached(0.4, 0.1, 1.6))),
        (Batch, Flat(uncached(0.2, 0.8))),
        (Fast, Flat(cached(0.7, 0.175, 2.8))),
    ]),
    model(&["gpt-4o", "gpt-4o-2024-11-20", "gpt-4o-2024-08-06"], &[
        (Standard, Flat(cached(2.5, 1.25, 10.0))),
        (Batch, Flat(uncached(1.25, 5.0))),
        (Fast, Flat(cached(4.25, 2.125, 17.0))),
    ]),
    model(&["gpt-4o-mini", "gpt-4o-mini-2024-07-18"], &[
        (Standard, Flat(cached(0.15, 0.075, 0.6))),
        (Batch, Flat(uncached(0.075, 0.3))),
        (Fast, Flat(cached(0.25, 0.125, 1.0))),
    ]),
    model(&["o3-pro", "o3-pro-2025-06-10"], &[
        (Standard, Flat(uncached(20.0, 80.0))),
        (Batch, Flat(uncached(10.0, 40.0))),
    ]),
    model(&["o3", "o3-2025-04-16"], &[
        (Standard, Flat(cached(2.0, 0.5, 8.0))),
        (Batch, Flat(uncached(1.0, 4.0))),
        (Flex, Flat(cached(1.0, 0.25, 4.0))),
        (Fast, Flat(cached(3.5, 0.875, 14.0))),
    ]),

    // Specialized model pricing tables.
    // https://developers.openai.com/api/docs/pricing.md
    model(&["gpt-6-cyber"], &[(Standard, Split(writes(20.0, 2.0, 25.0, 50.0, 100.0), cached(40.0, 4.0, 150.0)))]),
    model(&["gpt-5.6-cyber", "gpt-daybreak-red-latest"], &[(Standard, ShortOnly(writes(12.5, 1.25, 15.625, 31.25, 75.0)))]),
    model(&["gpt-5.5-cyber-preview"], &[(Standard, ShortOnly(cached(12.5, 1.25, 75.0)))]),
    model(&["gpt-6-rosalind"], &[(Standard, Split(writes(10.0, 1.0, 12.5, 25.0, 50.0), writes(20.0, 2.0, 25.0, 50.0, 75.0)))]).promotion(Promotion::LastVerifiedUntil(PricingPeriod::SpecializedPromotionUnconfirmed)),
    model(&["gpt-rosalind-research"], &[(Standard, ShortOnly(cached(5.0, 0.5, 25.0)))]),
    model(&["gpt-rosalind-discovery"], &[(Standard, ShortOnly(cached(5.0, 0.5, 25.0)))]),
    model(&["gpt-6.2-astra-law"], &[(Standard, Split(writes(8.0, 0.4, 10.0, 20.0, 40.0), writes(16.0, 0.8, 20.0, 40.0, 60.0)))]).promotion(Promotion::LastVerifiedUntil(PricingPeriod::SpecializedPromotionUnconfirmed)),
    model(&["gpt-6-astra-law"], &[(Standard, Split(cached(10.0, 1.0, 50.0), cached(20.0, 2.0, 75.0)))]).promotion(Promotion::LastVerifiedUntil(PricingPeriod::SpecializedPromotionUnconfirmed)),
    model(&["chat-latest"], &[(Standard, Flat(cached(5.0, 0.5, 30.0)))]),
    model(&["gpt-5.3-codex"], &[
        (Standard, Flat(cached(1.75, 0.175, 14.0))),
        (Fast, Flat(cached(3.5, 0.35, 28.0))),
    ]),
    model(&["gpt-5-search-api", "gpt-5-search-api-2025-10-14"], &[(Standard, Flat(cached(1.25, 0.125, 10.0)))]),

    // Individual model pages at https://developers.openai.com/api/docs/models/<first ID>.md.
    // Fast rates for retired models: https://openai.com/api-fast-mode/
    // Where the page supports Batch, input and output use the documented 50% discount.
    // https://developers.openai.com/api/docs/guides/batch.md
    model(&["babbage-002"], &[(Standard, Flat(uncached(0.4, 0.4)))]),
    model(&["chatgpt-4o-latest"], &[(Standard, Flat(uncached(5.0, 15.0)))]),
    model(&["codex-mini-latest"], &[(Standard, Flat(cached(1.5, 0.375, 6.0)))]),
    model(&["computer-use-preview", "computer-use-preview-2025-03-11"], &[
        (Standard, Flat(uncached(3.0, 12.0))),
        (Batch, Flat(uncached(1.5, 6.0))),
    ]),
    model(&["davinci-002"], &[(Standard, Flat(uncached(2.0, 2.0)))]),
    model(&["gpt-3.5-turbo", "gpt-3.5-turbo-0125", "gpt-3.5-turbo-completions"], &[
        (Standard, Flat(uncached(0.5, 1.5))),
        (Batch, Flat(uncached(0.25, 0.75))),
    ]),
    model(&["gpt-3.5-turbo-instruct", "gpt-3.5-turbo-instruct-0914"], &[(Standard, Flat(uncached(1.5, 2.0)))]),
    model(&["gpt-4", "gpt-4-0613", "gpt-4-0314", "gpt-4-completions", "gpt-4-0613-completions"], &[
        (Standard, Flat(uncached(30.0, 60.0))),
        (Batch, Flat(uncached(15.0, 30.0))),
    ]),
    model(&["gpt-4-turbo", "gpt-4-turbo-2024-04-09", "gpt-4-turbo-completions"], &[
        (Standard, Flat(uncached(10.0, 30.0))),
        (Batch, Flat(uncached(5.0, 15.0))),
    ]),
    model(&["gpt-4-turbo-preview", "gpt-4-0125-preview", "gpt-4-turbo-preview-completions", "gpt-4-1106-preview"], &[(Standard, Flat(uncached(10.0, 30.0)))]),
    model(&["gpt-4.1-nano", "gpt-4.1-nano-2025-04-14"], &[
        (Standard, Flat(cached(0.1, 0.025, 0.4))),
        (Batch, Flat(uncached(0.05, 0.2))),
        (Fast, Flat(cached(0.2, 0.05, 0.8))),
    ]),
    model(&["gpt-4.5-preview", "gpt-4.5-preview-2025-02-27"], &[
        (Standard, Flat(cached(75.0, 37.5, 150.0))),
        (Batch, Flat(uncached(37.5, 75.0))),
    ]),
    model(&["gpt-4o-mini-search-preview", "gpt-4o-mini-search-preview-2025-03-11"], &[(Standard, Flat(uncached(0.15, 0.6)))]),
    model(&["gpt-4o-search-preview", "gpt-4o-search-preview-2025-03-11"], &[(Standard, Flat(uncached(2.5, 10.0)))]),
    model(&["gpt-5-chat-latest"], &[(Standard, Flat(cached(1.25, 0.125, 10.0)))]),
    model(&["gpt-5-codex"], &[
        (Standard, Flat(cached(1.25, 0.125, 10.0))),
        (Fast, Flat(cached(2.5, 0.25, 20.0))),
    ]),
    model(&["gpt-5.1-chat-latest"], &[(Standard, Flat(cached(1.25, 0.125, 10.0)))]),
    model(&["gpt-5.1-codex"], &[
        (Standard, Flat(cached(1.25, 0.125, 10.0))),
        (Fast, Flat(cached(2.5, 0.25, 20.0))),
    ]),
    model(&["gpt-5.1-codex-max"], &[(Standard, Flat(cached(1.25, 0.125, 10.0)))]),
    model(&["gpt-5.1-codex-mini"], &[(Standard, Flat(cached(0.25, 0.025, 2.0)))]),
    model(&["gpt-5.2-chat-latest"], &[(Standard, Flat(cached(1.75, 0.175, 14.0)))]),
    model(&["gpt-5.2-codex"], &[(Standard, Flat(cached(1.75, 0.175, 14.0)))]),
    model(&["gpt-5.3-chat-latest"], &[(Standard, Flat(cached(1.75, 0.175, 14.0)))]),
    model(&["o1", "o1-2024-12-17"], &[
        (Standard, Flat(cached(15.0, 7.5, 60.0))),
        (Batch, Flat(uncached(7.5, 30.0))),
    ]),
    model(&["o1-mini", "o1-mini-2024-09-12"], &[(Standard, Flat(cached(1.1, 0.55, 4.4)))]),
    model(&["o1-preview", "o1-preview-2024-09-12"], &[(Standard, Flat(cached(15.0, 7.5, 60.0)))]),
    model(&["o1-pro", "o1-pro-2025-03-19"], &[
        (Standard, Flat(uncached(150.0, 600.0))),
        (Batch, Flat(uncached(75.0, 300.0))),
    ]),
    model(&["o3-deep-research", "o3-deep-research-2025-06-26"], &[
        (Standard, Flat(cached(10.0, 2.5, 40.0))),
        (Batch, Flat(uncached(5.0, 20.0))),
    ]),
    model(&["o3-mini", "o3-mini-2025-01-31"], &[
        (Standard, Flat(cached(1.1, 0.55, 4.4))),
        (Batch, Flat(uncached(0.55, 2.2))),
    ]),
    model(&["o4-mini", "o4-mini-2025-04-16"], &[
        (Standard, Flat(cached(1.1, 0.275, 4.4))),
        (Batch, Flat(uncached(0.55, 2.2))),
        (Fast, Flat(cached(2.0, 0.5, 8.0))),
    ]),
    model(&["o4-mini-deep-research", "o4-mini-deep-research-2025-06-26"], &[
        (Standard, Flat(cached(2.0, 0.5, 8.0))),
        (Batch, Flat(uncached(1.0, 4.0))),
    ]),

    // Snapshot comparison: https://openai.com/index/introducing-structured-outputs-in-the-api/
    model(&["gpt-4o-2024-05-13"], &[
        (Standard, Flat(uncached(5.0, 15.0))),
        (Batch, Flat(uncached(2.5, 7.5))),
        (Fast, Flat(uncached(8.75, 26.25))),
    ]),

    // https://openai.com/index/new-models-and-developer-products-announced-at-devday/
    model(&["gpt-3.5-turbo-1106"], &[
        (Standard, Flat(uncached(1.0, 2.0))),
        (Batch, Flat(uncached(0.5, 1.0))),
    ]),
    model(&["ft:gpt-3.5-turbo-0613", "ft:gpt-3.5-turbo-1106", "ft:gpt-3.5-turbo-0125"], &[(Standard, Flat(uncached(3.0, 6.0)))]),

    // Historical inference prices from https://developers.openai.com/api/docs/deprecations.md.
    model(&["gpt-4-32k", "gpt-4-32k-0314", "gpt-4-32k-0613"], &[(Standard, Flat(uncached(60.0, 120.0)))]),
    model(&["gpt-4-vision-preview", "gpt-4-1106-vision-preview"], &[(Standard, Flat(uncached(10.0, 30.0)))]),
    model(&["gpt-3.5-turbo-0613"], &[(Standard, Flat(uncached(1.5, 2.0)))]),
    model(&["gpt-3.5-turbo-16k-0613", "gpt-3.5-turbo-16k"], &[(Standard, Flat(uncached(3.0, 4.0)))]),
    model(&["gpt-3.5-turbo-0301"], &[(Standard, Flat(uncached(15.0, 20.0)))]),
    model(&["ada", "text-ada-001"], &[(Standard, Flat(uncached(0.4, 0.4)))]),
    model(&["babbage", "text-babbage-001"], &[(Standard, Flat(uncached(0.5, 0.5)))]),
    model(&["curie", "text-curie-001"], &[(Standard, Flat(uncached(2.0, 2.0)))]),
    model(&["davinci", "text-davinci-001", "text-davinci-002", "text-davinci-003"], &[(Standard, Flat(uncached(20.0, 20.0)))]),

    // Legacy fine-tuned inference. These keys also cover base:ft-... deployment IDs.
    // https://developers.openai.com/api/docs/deprecations.md
    model(&["ft:ada"], &[(Standard, Flat(uncached(1.6, 1.6)))]),
    model(&["ft:babbage"], &[(Standard, Flat(uncached(2.4, 2.4)))]),
    model(&["ft:curie"], &[(Standard, Flat(uncached(12.0, 12.0)))]),

    // Published per 1K input and output tokens in the GPT-3 fine-tuning table.
    // https://openai.com/index/gpt-3-5-turbo-fine-tuning-and-api-updates/
    model(&["ft:babbage-002"], &[(Standard, Flat(uncached(1.6, 1.6)))]),
    model(&["ft:davinci-002"], &[(Standard, Flat(uncached(12.0, 12.0)))]),

    // Fine-tuned inference, keyed by the base snapshot in the deployment ID.
    // https://developers.openai.com/api/docs/pricing.md
    model(&["ft:gpt-4.1-2025-04-14"], &[
        (Standard, Flat(cached(3.0, 0.75, 12.0))),
        (Batch, Flat(cached(1.5, 0.5, 6.0))),
    ]),
    model(&["ft:gpt-4.1-mini-2025-04-14"], &[
        (Standard, Flat(cached(0.8, 0.2, 3.2))),
        (Batch, Flat(cached(0.4, 0.1, 1.6))),
    ]),
    model(&["ft:gpt-4o-2024-08-06"], &[
        (Standard, Flat(cached(3.75, 1.875, 15.0))),
        (Batch, Flat(cached(2.225, 0.9, 12.5))),
    ]),
    model(&["ft:gpt-4o-mini-2024-07-18"], &[
        (Standard, Flat(cached(0.3, 0.15, 1.2))),
        (Batch, Flat(cached(0.15, 0.075, 0.6))),
    ]),

    // Retired o4-mini reinforcement fine-tuning, published global inference rates without data sharing.
    // https://developers.openai.com/api/docs/pricing.md
    model(&["ft:o4-mini-2025-04-16", "ft-o4-mini-2025-04-16"], &[
        (Standard, Flat(cached(4.0, 1.0, 16.0))),
        (Batch, Flat(cached(2.0, 0.5, 8.0))),
    ]),

];
