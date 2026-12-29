//! Presentation only. Always select, persist and compare the original model values.
use std::collections::HashMap;

use time::{Date, macros::format_description};

pub(super) fn model_label(value: &str) -> String {
    if let Some(name) = value.strip_prefix("opencode-go/") {
        return name.to_owned();
    }
    short_label(value).unwrap_or_else(|| value.to_owned())
}

/// Keep input order. Repeated observations of the same ID are not a collision.
pub(super) fn model_labels<'a>(values: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let mut owners = HashMap::new();
    let entries: Vec<_> = values
        .into_iter()
        .map(|value| {
            let label = model_label(value);
            owners
                .entry(label.clone())
                .and_modify(|owner| {
                    if *owner != Some(value) {
                        *owner = None;
                    }
                })
                .or_insert(Some(value));
            (value, label)
        })
        .collect();
    entries
        .into_iter()
        .map(|(value, label)| {
            if owners[&label].is_none() {
                value.to_owned()
            } else {
                label
            }
        })
        .collect()
}

fn short_label(value: &str) -> Option<String> {
    let (provider, name) = value.split_once(['-', ' '])?;
    let provider = provider.to_ascii_lowercase();
    if !matches!(provider.as_str(), "gpt" | "claude" | "gemini" | "muse") {
        return None;
    }

    let mut parts = name.split(" (");
    let words: Vec<_> = parts.next()?.split(['-', ' ']).collect();
    if words.iter().any(|word| {
        word.is_empty() || !word.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.')
    }) {
        return None;
    }

    let (mut label, mut qualifiers) = match (provider.as_str(), words.as_slice()) {
        ("gpt", [oss, size, rest @ ..])
            if oss.eq_ignore_ascii_case("oss") && digits(size.strip_suffix(['b', 'B'])?) =>
        {
            (format!("OSS {}", size.to_ascii_uppercase()), rest)
        }
        ("gpt", [version, rest @ ..])
            if is_version(version.strip_suffix(['o', 'O']).unwrap_or(version)) =>
        {
            match rest {
                [family, variants @ ..] if is_name(family) && !is_variant(family) => {
                    (format!("{} {version}", title(family)), variants)
                }
                _ => (version.to_string(), rest),
            }
        }
        ("claude", words) => claude_label(words)?,
        ("gemini", [version, family, rest @ ..]) if is_version(version) && is_name(family) => {
            let family = title(family);
            let label = if *version == "4"
                && !matches!(family.as_str(), "Flash" | "Pro" | "Live" | "Ultra" | "Nano")
            {
                family
            } else {
                format!("{family} {version}")
            };
            (label, rest)
        }
        ("muse", [family, version, rest @ ..]) if is_name(family) && is_version(version) => {
            (format!("{} {version}", title(family)), rest)
        }
        ("gemini", [family, rest @ ..]) if is_unversioned_gemini_family(family) => {
            (title(family), rest)
        }
        _ => return None,
    };
    while let [word, rest @ ..] = qualifiers {
        if let Some((date, consumed)) = snapshot_prefix(qualifiers) {
            label.push_str(&format!(" ({date})"));
            qualifiers = &qualifiers[consumed..];
        } else {
            label.push(' ');
            label.push_str(&title(word));
            qualifiers = rest;
        }
    }
    // A snapshot can appear before or after other catalog annotations.
    for part in parts {
        label.push_str(" (");
        if let Some((date, suffix)) = part.split_once(')')
            && let Some(date) = snapshot(date)
        {
            label.push_str(&format!("{date}){suffix}"));
        } else {
            label.push_str(part);
        }
    }
    Some(label)
}

// Claude catalogs use both "sonnet-4-5" and "3-5-sonnet".
fn claude_label<'a>(words: &'a [&'a str]) -> Option<(String, &'a [&'a str])> {
    let (family, version, rest) = match words {
        [family, major, minor, rest @ ..]
            if is_name(family) && digits(major) && minor.len() <= 2 && digits(minor) =>
        {
            (family, format!("{major}.{minor}"), rest)
        }
        [major, minor, family, rest @ ..] if digits(major) && digits(minor) => {
            (family, format!("{major}.{minor}"), rest)
        }
        [family, version, rest @ ..] if is_name(family) => (family, version.to_string(), rest),
        [version, family, rest @ ..] => (family, version.to_string(), rest),
        _ => return None,
    };
    if !is_name(family) || !is_version(&version) {
        return None;
    }
    Some((format!("{} {version}", title(family)), rest))
}

fn digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

fn is_version(s: &str) -> bool {
    s.split('.').all(|part| part.len() <= 2 && digits(part))
}

fn is_name(s: &str) -> bool {
    s.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
}

fn is_unversioned_gemini_family(word: &str) -> bool {
    matches!(
        word.to_ascii_lowercase().as_str(),
        "neon" | "carbon" | "helium" | "hydrogen" | "argon"
    )
}

fn is_variant(word: &str) -> bool {
    matches!(
        word.to_ascii_lowercase().as_str(),
        "mini"
            | "nano"
            | "pro"
            | "lite"
            | "preview"
            | "latest"
            | "turbo"
            | "chat"
            | "search"
            | "none"
            | "minimal"
            | "low"
            | "medium"
            | "high"
            | "xhigh"
            | "max"
            | "ultra"
            | "thinking"
    )
}

fn title(word: &str) -> String {
    let lower = word.to_ascii_lowercase();
    match lower.as_str() {
        "xhigh" => return "XHigh".into(),
        "api" | "oss" | "gpt" | "ai" | "xl" => return word.to_ascii_uppercase(),
        "astra" | "sol" | "codex" | "law" | "sonnet" | "haiku" | "opus" | "neon" | "argon"
        | "hydrogen" | "carbon" | "helium" | "flash" | "live" => {}
        _ if !is_variant(word) && word != lower => return word.to_owned(),
        _ => {}
    }
    let mut result = lower;
    result[..1].make_ascii_uppercase();
    result
}

// An effort or other qualifier may follow the snapshot.
fn snapshot_prefix(words: &[&str]) -> Option<(Date, usize)> {
    match words {
        [year, month, day, ..] if year.len() == 4 && month.len() == 2 && day.len() == 2 => {
            Some((snapshot(&format!("{year}{month}{day}"))?, 3))
        }
        [word, ..] => Some((snapshot(word)?, 1)),
        [] => None,
    }
}

fn snapshot(word: &str) -> Option<Date> {
    if word.len() != 8 || !digits(word) {
        return None;
    }
    Date::parse(word, format_description!("[year][month][day]")).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn muse_models_shorten_to_family_and_version() {
        assert_eq!(model_label("muse-ember-1.1"), "Ember 1.1");
        assert_eq!(model_label("muse-spark-2.0-fast"), "Spark 2.0 Fast");
    }

    #[test]
    fn model_display_names() {
        for (value, expected) in [
            ("gpt-6.3-astra", "Astra 6.3"),
            ("gpt-6.2-astra-law", "Astra 6.2 Law"),
            ("gpt-5.5", "5.5"),
            ("gpt-5.4-mini", "5.4 Mini"),
            ("gpt-5.3-codex", "Codex 5.3"),
            ("GPT-OSS 120B", "OSS 120B"),
            ("Claude Sonnet 5.5", "Sonnet 5.5"),
            ("claude-opus-4-6", "Opus 4.6"),
            ("Gemini 4 Neon", "Neon"),
            ("Gemini Neon", "Neon"),
            ("Gemini Carbon", "Carbon"),
            ("Gemini Helium", "Helium"),
            ("Gemini Helium (High)", "Helium (High)"),
            ("Gemini Hydrogen", "Hydrogen"),
            ("Gemini Argon", "Argon"),
            ("gemini-helium-high", "Helium High"),
            ("Gemini 3.5 Flash", "Flash 3.5"),
            ("gemini-3.5-flash-lite", "Flash 3.5 Lite"),
            ("Gemini 3.1 Pro Preview", "Pro 3.1 Preview"),
            ("claude-sonnet-4-5-20250929", "Sonnet 4.5 (2025-09-29)"),
            ("GpT 7.1 Luna XL", "Luna 7.1 XL"),
            ("gpt-oss-20b-medium", "OSS 20B Medium"),
            ("CLAUDE-SONNET-6-1", "Sonnet 6.1"),
            ("Claude Sonnet 4.6 (Thinking)", "Sonnet 4.6 (Thinking)"),
            ("claude-3-5-haiku-20241022", "Haiku 3.5 (2024-10-22)"),
            ("Gemini 4 Xenon (XHigh)", "Xenon (XHigh)"),
            ("gEMINI-4-neon-xhigh", "Neon XHigh"),
            ("GEMINI 5.1 Flash Lite", "Flash 5.1 Lite"),
            ("GPT-5.4-MINI-2026-03-17", "5.4 Mini (2026-03-17)"),
            ("gpt-4o-20240229", "4o (2024-02-29)"),
            ("gpt-5-search-api", "5 Search API"),
            ("GPT-OSS 120B (Medium)", "OSS 120B (Medium)"),
            ("claude-opus-5-20261004-high", "Opus 5 (2026-10-04) High"),
            ("Claude Haiku 5.5 (20261004)", "Haiku 5.5 (2026-10-04)"),
            (
                "Claude Sonnet 4.5 (Thinking) (20250929)",
                "Sonnet 4.5 (Thinking) (2025-09-29)",
            ),
            (
                "GPT 5.5 (API) (20260229) (20260301) (High)",
                "5.5 (API) (20260229) (2026-03-01) (High)",
            ),
            (
                "gpt-6.3-astra-2026-12-12-ultra",
                "Astra 6.3 (2026-12-12) Ultra",
            ),
            (
                "Gemini 3.8 Live Extended Thinking",
                "Live 3.8 Extended Thinking",
            ),
            ("opencode-go/gpt-6-luna", "gpt-6-luna"),
            ("opencode-go/claude-haiku-5-5", "claude-haiku-5-5"),
            ("opencode-go/glm-5.4", "glm-5.4"),
            ("opencode/big-pickle", "opencode/big-pickle"),
            ("acme/other-model", "acme/other-model"),
        ] {
            assert_eq!(model_label(value), expected, "{value}");
        }
    }

    #[test]
    fn opencode_go_prefix_is_removed_exactly_once_and_bypasses_formatting() {
        for (value, expected) in [
            ("opencode-go/gpt-6-luna", "gpt-6-luna"),
            ("opencode-go/claude-haiku-5-5", "claude-haiku-5-5"),
            ("opencode-go/glm-5.4", "glm-5.4"),
            (
                "opencode-go/opencode-go/gpt-6-luna",
                "opencode-go/gpt-6-luna",
            ),
            ("opencode-go/", ""),
            ("opencode-go/ gpt-6.3-astra", " gpt-6.3-astra"),
            ("opencode-go/gpt-6-luna (Medium)", "gpt-6-luna (Medium)"),
            ("opencode-go", "opencode-go"),
            ("opencode-go\\gpt-6-luna", "opencode-go\\gpt-6-luna"),
            ("OpenCode-Go/gpt-6-luna", "OpenCode-Go/gpt-6-luna"),
            ("opencode/gpt-6-luna", "opencode/gpt-6-luna"),
            ("acme/opencode-go/gpt-6-luna", "acme/opencode-go/gpt-6-luna"),
        ] {
            assert_eq!(model_label(value), expected, "{value}");
        }
    }

    #[test]
    fn unrecognized_names_are_literal() {
        for value in [
            "",
            "Orchestrator (Neon)",
            "gpt-custom",
            "gpt-6..1",
            "claude-test",
            "gemini-pro-orchestrator-neon",
            "Gemini Unknown",
            "vendor/gpt-5.5",
            "my-gpt-5",
            "界界",
            "gpt-5-🦀",
        ] {
            assert_eq!(model_label(value), value);
        }
    }

    #[test]
    fn only_conflicting_distinct_values_fall_back() {
        assert_eq!(
            model_labels([
                "Gemini 4 Neon",
                "gemini-4-neon",
                "gpt-5",
                "gpt-5",
                "gpt-5.5",
                "5.5"
            ]),
            ["Gemini 4 Neon", "gemini-4-neon", "5", "5", "gpt-5.5", "5.5"]
        );
        assert_eq!(
            model_labels(["Gemini Neon", "Gemini 4 Neon", "gemini-4-neon"]),
            ["Gemini Neon", "Gemini 4 Neon", "gemini-4-neon"]
        );
        assert_eq!(
            model_labels([
                "opencode-go/gpt-6-luna",
                "opencode-go/gpt-6-luna",
                "opencode-go/glm-5.4",
                "acme/other-model"
            ]),
            ["gpt-6-luna", "gpt-6-luna", "glm-5.4", "acme/other-model"]
        );
        assert_eq!(
            model_labels(["opencode-go/glm-5.4", "glm-5.4"]),
            ["opencode-go/glm-5.4", "glm-5.4"]
        );
        assert_eq!(
            model_labels(["opencode-go/gpt-6-luna", "gpt-6-luna"]),
            ["gpt-6-luna", "Luna 6"]
        );
    }
}
