use super::TaskMetadata;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

pub(crate) const LABELING_PROMPT: &str = "workflow.plan_implement_review.labeling";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case", deny_unknown_fields)]
pub enum PlanLabeling {
    Pending,
    Submitted,
    Labeled {
        labels: Vec<String>,
    },
    Skipped {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        warning: Option<String>,
    },
}

impl TaskMetadata {
    pub(crate) fn labeling_prompt(&self) -> Option<&'static str> {
        let templates = &self.prompt_snapshot.as_ref()?.templates;
        templates
            .contains_key(LABELING_PROMPT)
            .then_some(LABELING_PROMPT)
    }
}

/// Match returned labels against configured definitions case-insensitively,
/// canonicalizing to the configured spelling. Returns `(matched, dropped)`.
pub(crate) fn match_configured_labels(
    configured: &[String],
    returned: &[String],
) -> (Vec<String>, Vec<String>) {
    let mut matched: Vec<String> = Vec::new();
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut dropped: Vec<String> = Vec::new();
    for raw in returned {
        let trimmed = raw.trim();
        let candidate = trimmed.strip_prefix('#').unwrap_or(trimmed).trim();
        if candidate.is_empty() {
            continue;
        }
        let candidate_key = candidate.to_lowercase();
        match configured
            .iter()
            .find(|name| name.to_lowercase() == candidate_key)
        {
            Some(canonical) => {
                if seen.insert(candidate_key) {
                    matched.push(canonical.clone());
                }
            }
            None => dropped.push(candidate.to_owned()),
        }
    }
    (matched, dropped)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn match_canonicalizes_dedups_and_drops_unknown() {
        let configured = vec![
            "Bug".to_owned(),
            "feature".to_owned(),
            "Review".to_owned(),
            "Éclair".to_owned(),
        ];
        let returned = vec![
            "bug".to_owned(),
            "#FEATURE".to_owned(),
            " review ".to_owned(),
            "BUG".to_owned(),
            "#éclair".to_owned(),
            "ÉCLAIR".to_owned(),
            "invented".to_owned(),
            "  ".to_owned(),
            "#".to_owned(),
        ];
        let (matched, dropped) = match_configured_labels(&configured, &returned);
        assert_eq!(matched, vec!["Bug", "feature", "Review", "Éclair"]);
        assert_eq!(dropped, vec!["invented"]);
        let (matched, dropped) = match_configured_labels(&configured, &[]);
        assert!(matched.is_empty() && dropped.is_empty());
    }
}
