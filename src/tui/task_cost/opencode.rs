//! OpenCode Console text and decision pricing, verified 2026-11-21.
//! https://opencode.ai/inference/v1/models and https://opencode.ai/docs/console/models/
use super::catalog::{cached, uncached, writes};
use super::{PricingPeriod, TokenRates};
pub(super) fn rates(id: &str, tier: &str, input: u64, period: PricingPeriod) -> Option<TokenRates> {
    let id = match id {
        "fable-5" => "claude-fable-5",
        "fable" => "claude-fable-5-2",
        "claude-haiku-4.5" | "haiku-4.5" | "haiku-4-5" => "claude-haiku-4-5",
        "haiku" => "claude-haiku-5-5",
        "claude-opus-4.6" | "opus-4.6" | "opus-4-6" => "claude-opus-4-6",
        "claude-opus-4.7" | "opus-4.7" | "opus-4-7" => "claude-opus-4-7",
        "claude-opus-4.8" | "opus-4.8" | "opus-4-8" => "claude-opus-4-8",
        "opus" => "claude-opus-5-5",
        "claude-sonnet-4.5" | "sonnet-4.5" | "sonnet-4-5" => "claude-sonnet-4-5",
        "claude-sonnet-4.6" | "sonnet-4.6" | "sonnet-4-6" => "claude-sonnet-4-6",
        "sonnet" => "claude-sonnet-5-5",
        "gemini-3-5-flash" => "gemini-3.5-flash",
        "grok-build-0-1" => "grok-build-0.1",
        "minimax-m2-5" => "minimax-m2.5",
        "minimax-m2-7" => "minimax-m2.7",
        "qwen-3.5-plus" | "qwen3-5-plus" => "qwen3.5-plus",
        "qwen-3.6-plus" | "qwen3-6-plus" => "qwen3.6-plus",
        _ => id,
    };
    let rates = match id {
        "claude-haiku-5-5" if input > 100000 => TokenRates {
            cache_write_input_per_million: Some(0.625),
            ..cached(0.5, 0.05, 2.5)
        },
        "claude-sonnet-4-5" if input > 200000 => TokenRates {
            cache_write_input_per_million: Some(7.5),
            ..cached(6.0, 0.6, 22.5)
        },
        "gpt-5.4" if input > 272000 => cached(5.0, 0.5, 22.5),
        "gpt-5.5" if input > 272000 => cached(10.0, 1.0, 45.0),
        "gpt-5.6-luna" if input > 272000 => writes(0.4, 0.04, 0.5, 1.0, 1.8),
        "gpt-5.6-sol" if input > 272000 => writes(8.0, 0.8, 10.0, 20.0, 30.0),
        "gpt-6-astra" if input > 272000 => writes(20.0, 2.0, 25.0, 50.0, 75.0),
        "gpt-6-sol" if input > 272000 => writes(4.0, 0.4, 5.0, 10.0, 15.0),
        "gpt-6.1-sol" | "gpt-6.2-sol" if input > 272000 => writes(4.0, 0.2, 5.0, 10.0, 15.0),
        "gpt-6-luna" if input > 272000 => writes(0.2, 0.02, 0.25, 0.5, 0.75),
        "gpt-5.6-terra" if input > 272000 => writes(4.0, 0.4, 5.0, 10.0, 18.0),
        "grok-4.5" if input > 200000 => cached(4.0, 0.6, 12.0),
        "grok-4.6" | "grok-4.7" if input > 200000 => cached(4.0, 1.0, 12.0),
        "muse-ember-1.0" if input > 200000 => TokenRates {
            cache_write_input_per_million: Some(0.0),
            ..cached(0.3, 0.012, 1.5)
        },
        "gpt-6-luna-decision" if input > 272000 => writes(0.2, 0.02, 0.25, 0.5, 0.0),
        "gpt-6.2-astra" if input > 272000 => writes(16.0, 0.8, 20.0, 40.0, 60.0),
        "big-pickle" => TokenRates {
            cache_write_input_per_million: Some(0.0),
            ..cached(0.0, 0.0, 0.0)
        },
        "beam-free"
        | "deepseek-v4.1-flash-free"
        | "flint-40b-free"
        | "hy4-flash-free"
        | "iceman-free"
        | "longcat-2.5-free"
        | "mimo-v2.6-flash-free"
        | "nemotron-3.5-lightning-free"
        | "nemotron-3.5-super-vl-free"
        | "tidepool-alpha-free" => cached(0.0, 0.0, 0.0),
        "claude-fable-5" => TokenRates {
            cache_write_input_per_million: Some(12.5),
            ..cached(10.0, 1.0, 50.0)
        },
        "jev-1.13" => uncached(0.042, 0.0),
        "claude-fable-5-1" => TokenRates {
            cache_write_input_per_million: Some(12.5),
            ..cached(10.0, 0.25, 50.0)
        },
        "claude-haiku-4-5" => TokenRates {
            cache_write_input_per_million: Some(1.25),
            ..cached(1.0, 0.1, 5.0)
        },
        "claude-haiku-5-5" => TokenRates {
            cache_write_input_per_million: Some(0.125),
            ..cached(0.1, 0.01, 0.5)
        },
        "claude-opus-4-5" | "claude-opus-4-6" | "claude-opus-4-7" | "claude-opus-4-8"
        | "claude-opus-5" => TokenRates {
            cache_write_input_per_million: Some(6.25),
            ..cached(5.0, 0.5, 25.0)
        },
        "claude-opus-5-5" => TokenRates {
            cache_write_input_per_million: Some(5.0),
            ..cached(4.0, 0.2, 20.0)
        },
        "claude-sonnet-4-5" | "claude-sonnet-4-6" => TokenRates {
            cache_write_input_per_million: Some(3.75),
            ..cached(3.0, 0.3, 15.0)
        },
        "claude-sonnet-5" => TokenRates {
            cache_write_input_per_million: Some(2.5),
            ..cached(2.0, 0.2, 10.0)
        },
        "claude-sonnet-5-5" => TokenRates {
            cache_write_input_per_million: Some(2.5),
            ..cached(2.0, 0.1, 10.0)
        },
        "deepseek-v4.1-flash" => cached(0.3, 0.006, 1.2),
        "deepseek-v4-pro" => cached(1.74, 0.145, 3.48),
        "gemini-3.5-flash" => cached(1.5, 0.15, 9.0),
        "gemini-3.5-flash-lite" => cached(0.3, 0.03, 2.5),
        "gemini-3.6-flash" | "gemini-3.7-flash" | "gemini-3.8-flash" => cached(0.75, 0.075, 3.75),
        "gemini-4-argon" | "gemini-4-carbon" => cached(2.0, 0.1, 10.0),
        "glm-5.3" => cached(1.4, 0.26, 4.4),
        "glm-5.3-flash" => cached(0.15, 0.03, 0.5),
        "gpt-5" | "gpt-5-codex" | "gpt-5.1" | "gpt-5.1-codex" => cached(1.07, 0.107, 8.5),
        "gpt-5-nano" => cached(0.05, 0.005, 0.4),
        "gpt-5.1-codex-max" => cached(1.25, 0.125, 10.0),
        "gpt-5.1-codex-mini" => cached(0.25, 0.025, 2.0),
        "gpt-5.2" | "gpt-5.2-codex" | "gpt-5.3-codex" | "gpt-5.3-codex-spark" => {
            cached(1.75, 0.175, 14.0)
        }
        "gpt-5.4" => cached(2.5, 0.25, 15.0),
        "gpt-5.4-mini" => cached(0.75, 0.075, 4.5),
        "gpt-5.4-nano" => cached(0.2, 0.02, 1.25),
        "gpt-5.4-pro" | "gpt-5.5-pro" => cached(30.0, 30.0, 180.0),
        "gpt-5.5" => cached(5.0, 0.5, 30.0),
        "gpt-5.6-luna" => writes(0.2, 0.02, 0.25, 0.5, 1.2),
        "gpt-5.6-sol" => writes(4.0, 0.4, 5.0, 10.0, 20.0),
        "gpt-6-astra" => writes(10.0, 1.0, 12.5, 25.0, 50.0),
        "gpt-6-sol" => writes(2.0, 0.2, 2.5, 5.0, 10.0),
        "gpt-6.1-sol" | "gpt-6.2-sol" => writes(2.0, 0.1, 2.5, 5.0, 10.0),
        "gpt-6-luna" => writes(0.1, 0.01, 0.125, 0.25, 0.5),
        "gpt-5.6-terra" => writes(2.0, 0.2, 2.5, 5.0, 12.0),
        "grok-4.5" => cached(2.0, 0.3, 6.0),
        "grok-4.6" | "grok-4.7" => cached(2.0, 0.5, 6.0),
        "grok-build-0.1" => cached(1.0, 0.2, 2.0),
        "kimi-k2.7-code" => cached(0.95, 0.19, 4.0),
        "kimi-k3" => TokenRates {
            cache_write_input_per_million: Some(3.0),
            ..cached(3.0, 0.3, 15.0)
        },
        "minimax-m2.5" | "minimax-m2.7" | "minimax-m3" => cached(0.3, 0.06, 1.2),
        "muse-spark-1.2" | "muse-spark-1.3" => cached(1.25, 0.15, 4.25),
        "muse-wonder-1.0" => cached(4.0, 0.2, 20.0),
        "mistral-large-4" => cached(0.68, 0.07, 2.09),
        "qwen3.5-plus" => TokenRates {
            cache_write_input_per_million: Some(0.25),
            ..cached(0.2, 0.02, 1.2)
        },
        "qwen3.6-plus" => TokenRates {
            cache_write_input_per_million: Some(0.625),
            ..cached(0.5, 0.05, 3.0)
        },
        "qwen3.8-flash" => TokenRates {
            cache_write_input_per_million: Some(0.2),
            ..cached(0.15, 0.016, 0.47)
        },
        "qwen3.8-max" => TokenRates {
            cache_write_input_per_million: Some(2.5),
            ..cached(2.0, 0.25, 6.0)
        },
        "jev-1.13-free" => uncached(0.0, 0.0),
        "muse-ember-1.0" => TokenRates {
            cache_write_input_per_million: Some(0.0),
            ..cached(0.1, 0.004, 0.5)
        },
        "claude-fable-5-2" => TokenRates {
            cache_write_input_per_million: Some(10.0),
            ..cached(8.0, 0.2, 40.0)
        },
        "gemini-decision-1" => uncached(0.1, 0.0),
        "gpt-6-luna-decision" => writes(0.1, 0.01, 0.125, 0.25, 0.0),
        "gemini-4-hydrogen" => cached(1.5, 0.075, 7.5),
        "gpt-6.2-astra" => writes(8.0, 0.4, 10.0, 20.0, 40.0),
        "gemini-4-neon" => cached(3.0, 0.15, 15.0),
        _ => return None,
    };
    let multiplier = match (id, tier) {
        ("claude-fable-5-2" | "claude-opus-4-8" | "claude-opus-5" | "claude-opus-5-5", "fast") => {
            2.0
        }
        ("gemini-3.6-flash" | "gemini-3.7-flash" | "gemini-3.8-flash", "standard")
            if period >= PricingPeriod::JanuaryRates =>
        {
            2.0
        }
        ("gemini-4-argon" | "gemini-4-carbon", "standard")
            if period >= PricingPeriod::DecemberRates =>
        {
            2.0
        }
        (
            "gpt-5" | "gpt-5.1" | "gpt-5.2" | "gpt-5.4" | "gpt-5.4-mini" | "gpt-5.6-luna"
            | "gpt-5.6-sol" | "gpt-5.6-terra" | "gpt-6-astra" | "gpt-6-luna" | "gpt-6-sol"
            | "gpt-6.1-sol" | "gpt-6.2-astra" | "gpt-6.2-sol",
            "priority",
        ) => 2.0,
        (
            "gpt-5" | "gpt-5-nano" | "gpt-5.1" | "gpt-5.2" | "gpt-5.4" | "gpt-5.4-mini"
            | "gpt-5.4-nano" | "gpt-5.4-pro" | "gpt-5.5" | "gpt-5.5-pro" | "gpt-5.6-luna"
            | "gpt-5.6-sol" | "gpt-5.6-terra" | "gpt-6-astra" | "gpt-6-luna" | "gpt-6-sol"
            | "gpt-6.1-sol",
            "flex",
        ) => 0.5,
        ("gpt-5.5", "priority") => 2.5,
        ("gpt-6-astra" | "gpt-6.1-sol", "ultrafast") => 6.0,
        ("gpt-6.2-astra" | "gpt-6.2-sol", "ultrafast") if period < PricingPeriod::UltrafastUtc => {
            3.0
        }
        ("gpt-6.2-astra" | "gpt-6.2-sol", "ultrafast") if period >= PricingPeriod::UltrafastUtc => {
            6.0
        }
        (_, "standard") => 1.0,
        _ => return None,
    };
    Some(rates.scaled(multiplier))
}
