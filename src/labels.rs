use std::collections::BTreeSet;

use anyhow::{Result, bail};

pub(crate) const MAX_LABEL_DESCRIPTION_CHARS: usize = 160;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfiguredLabel<C> {
    pub name: String,
    pub color: C,
    pub remote_name: Option<String>,
    pub description: Option<String>,
}

impl<C> ConfiguredLabel<C> {
    pub fn new(name: impl Into<String>, color: C) -> Self {
        Self {
            name: name.into(),
            color,
            remote_name: None,
            description: None,
        }
    }
}

pub(crate) fn sanitize_label_description(input: &str) -> Option<String> {
    let mut normalized = String::new();
    let mut prev_space = true;
    for ch in input.chars() {
        if ch.is_control() || ch.is_whitespace() {
            if !prev_space {
                normalized.push(' ');
                prev_space = true;
            }
        } else {
            normalized.push(ch);
            prev_space = false;
        }
    }
    let trimmed = normalized.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.chars().count() <= MAX_LABEL_DESCRIPTION_CHARS {
        return Some(trimmed.to_owned());
    }
    let mut out: String = trimmed
        .chars()
        .take(MAX_LABEL_DESCRIPTION_CHARS.saturating_sub(1))
        .collect();
    while out.ends_with(' ') {
        out.pop();
    }
    out.push('…');
    Some(out)
}

pub fn normalize_label(input: &str) -> Result<String> {
    let trimmed = input.trim();
    let label = trimmed.strip_prefix('#').unwrap_or(trimmed);
    if label.is_empty() {
        bail!("label cannot be empty");
    }
    if label
        .chars()
        .any(|ch| ch.is_whitespace() || ch.is_control())
    {
        bail!("label '{input}' cannot contain whitespace or control characters");
    }
    if label.contains(',') {
        bail!("label '{input}' cannot contain commas");
    }
    if label.contains('=') {
        bail!("label '{input}' cannot contain equals signs");
    }
    Ok(label.to_owned())
}

pub fn normalize_labels<I, S>(labels: I) -> Result<Vec<String>>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut seen = BTreeSet::new();
    let mut normalized = Vec::new();
    for label in labels {
        let label = normalize_label(label.as_ref())?;
        push_label_if_new(&mut normalized, &mut seen, label);
    }
    Ok(normalized)
}

pub fn parse_label_tokens(input: &str) -> Result<Vec<String>> {
    normalize_labels(
        input
            .split(|ch: char| ch.is_whitespace() || ch == ',')
            .filter(|token| !token.trim().is_empty()),
    )
}

pub fn display_label(label: &str) -> String {
    format!(
        "#{}",
        normalize_label(label).unwrap_or_else(|_| label.trim().to_owned())
    )
}

pub fn display_labels(labels: &[String]) -> String {
    if labels.is_empty() {
        "none".to_owned()
    } else {
        labels
            .iter()
            .map(|label| display_label(label))
            .collect::<Vec<_>>()
            .join(" ")
    }
}

pub fn set_labels(
    current: &mut Vec<String>,
    labels: impl IntoIterator<Item = String>,
) -> Result<()> {
    *current = normalize_labels(labels)?;
    Ok(())
}

pub fn add_labels(
    current: &mut Vec<String>,
    labels: impl IntoIterator<Item = String>,
) -> Result<()> {
    let additions = normalize_labels(labels)?;
    let mut seen = label_key_set(current.iter());
    for label in additions {
        push_label_if_new(current, &mut seen, label);
    }
    Ok(())
}

pub fn remove_labels(
    current: &mut Vec<String>,
    labels: impl IntoIterator<Item = String>,
) -> Result<()> {
    let removals = label_key_set(normalize_labels(labels)?);
    current.retain(|label| !removals.contains(&label_key(label)));
    Ok(())
}

pub fn clear_labels(current: &mut Vec<String>) {
    current.clear();
}

pub fn configured_label_color<'a, C>(
    definitions: &'a [ConfiguredLabel<C>],
    label: &str,
) -> Option<&'a C> {
    let key = label_key(label);
    definitions
        .iter()
        .find(|definition| label_key(&definition.name) == key)
        .map(|definition| &definition.color)
}

pub fn labels_match_text(labels: &[String]) -> String {
    labels
        .iter()
        .flat_map(|label| [label.clone(), display_label(label)])
        .collect::<Vec<_>>()
        .join(" ")
}

fn label_key(label: &str) -> String {
    label.to_lowercase()
}

fn label_key_set<I, S>(labels: I) -> BTreeSet<String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    labels
        .into_iter()
        .map(|label| label_key(label.as_ref()))
        .collect()
}

fn push_label_if_new(labels: &mut Vec<String>, seen: &mut BTreeSet<String>, label: String) {
    if seen.insert(label_key(&label)) {
        labels.push(label);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_normalize_and_deduplicate_case_insensitively() {
        assert_eq!(
            normalize_labels([" review ", "#Blocked", "REVIEW"]).unwrap(),
            vec!["review", "Blocked"]
        );
        assert_eq!(
            parse_label_tokens("review, blocked  #Review").unwrap(),
            vec!["review", "blocked"]
        );
    }

    #[test]
    fn labels_reject_invalid_tokens() {
        for token in [
            "",
            " ",
            "# review",
            "#\treview",
            "two words",
            "bad,label",
            "bad=value",
            "bad\nvalue",
        ] {
            assert!(normalize_label(token).is_err(), "{token:?}");
        }
    }

    #[test]
    fn labels_display_and_match_text_use_current_fallbacks() {
        assert_eq!(display_label(" review "), "#review");
        assert_eq!(display_label("#Blocked"), "#Blocked");
        assert_eq!(display_label(" bad label "), "#bad label");

        let labels = vec!["Review".to_owned(), "bad label".to_owned()];
        assert_eq!(display_labels(&[]), "none");
        assert_eq!(display_labels(&labels), "#Review #bad label");
        assert_eq!(
            labels_match_text(&labels),
            "Review #Review bad label #bad label"
        );
    }

    #[test]
    fn label_mutations_preserve_spelling_and_apply_case_insensitively() {
        let mut labels = vec!["Review".to_owned()];
        add_labels(&mut labels, vec!["review".to_owned(), "Blocked".to_owned()]).unwrap();
        assert_eq!(labels, vec!["Review", "Blocked"]);

        remove_labels(&mut labels, vec!["blocked".to_owned()]).unwrap();
        assert_eq!(labels, vec!["Review"]);

        set_labels(
            &mut labels,
            vec!["One".to_owned(), "one".to_owned(), "Two".to_owned()],
        )
        .unwrap();
        assert_eq!(labels, vec!["One", "Two"]);

        clear_labels(&mut labels);
        assert!(labels.is_empty());
    }

    #[test]
    fn configured_label_lookup_is_case_insensitive() {
        let definitions = vec![ConfiguredLabel::new("Review", 7)];
        assert_eq!(configured_label_color(&definitions, "review"), Some(&7));
        assert_eq!(configured_label_color(&definitions, "blocked"), None);
    }

    #[test]
    fn sanitize_label_description_normalizes_whitespace_and_truncates_cleanly() {
        assert_eq!(sanitize_label_description(""), None);
        assert_eq!(sanitize_label_description("   \n\t\r\x07  "), None);
        assert_eq!(
            sanitize_label_description("  Something\n\tisn't\r\n  working\x1b[31m  "),
            Some("Something isn't working [31m".to_owned())
        );

        let exact = "a".repeat(MAX_LABEL_DESCRIPTION_CHARS);
        assert_eq!(sanitize_label_description(&exact), Some(exact.clone()));

        let over = format!("{}éé", "x".repeat(MAX_LABEL_DESCRIPTION_CHARS));
        let truncated = sanitize_label_description(&over).unwrap();
        assert!(truncated.ends_with('…'), "{truncated}");
        assert_eq!(truncated.chars().count(), MAX_LABEL_DESCRIPTION_CHARS);
        // Sanitization is idempotent on already-truncated descriptions.
        assert_eq!(sanitize_label_description(&truncated), Some(truncated));

        let multibyte = "🦀".repeat(MAX_LABEL_DESCRIPTION_CHARS + 5);
        let truncated = sanitize_label_description(&multibyte).unwrap();
        assert!(truncated.ends_with('…'));
        assert_eq!(truncated.chars().count(), MAX_LABEL_DESCRIPTION_CHARS);
    }
}
