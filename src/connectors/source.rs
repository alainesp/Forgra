use std::collections::{BTreeMap, BTreeSet};

use anyhow::Result;
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::github::{GitHubBacklogSource, GitHubRepo, GitHubTaskSource};
use crate::labels::normalize_label;

use super::config::{
    CodeHostProvider, DEFAULT_GITHUB_CONNECTOR_ID, TrackerProvider, normalize_connector_id,
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TrackerItemSource {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connector_id: Option<String>,
    pub provider: TrackerProvider,
    pub remote_id: String,
    pub remote_key: String,
    pub url: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub original_labels: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub labels: Vec<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub label_colors: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_status: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub remote_assignees: Vec<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub locally_created: bool,
}

impl TrackerItemSource {
    pub fn from_github_task_source(
        connector_id: Option<String>,
        source: &GitHubTaskSource,
    ) -> Self {
        Self {
            connector_id,
            provider: TrackerProvider::GitHub,
            remote_id: source.issue_id.to_string(),
            remote_key: source.issue_number.to_string(),
            url: source.issue_url.clone(),
            original_labels: source.original_labels.clone(),
            labels: source.labels.clone(),
            label_colors: source.label_colors.clone(),
            remote_status: None,
            remote_assignees: Vec::new(),
            locally_created: false,
        }
    }

    pub(crate) fn from_default_github_task_source(source: &GitHubTaskSource) -> Self {
        Self::from_github_task_source(Some(DEFAULT_GITHUB_CONNECTOR_ID.to_owned()), source)
    }

    pub fn from_github_backlog_source(
        connector_id: Option<String>,
        source: &GitHubBacklogSource,
    ) -> Self {
        Self {
            connector_id,
            provider: TrackerProvider::GitHub,
            remote_id: source.issue_id.to_string(),
            remote_key: source.issue_number.to_string(),
            url: source.issue_url.clone(),
            original_labels: source.original_labels.clone(),
            labels: sanitize_tracker_labels(&source.original_labels, "github-label")
                .unwrap_or_default(),
            label_colors: BTreeMap::new(),
            remote_status: None,
            remote_assignees: Vec::new(),
            locally_created: false,
        }
    }

    pub fn source_chip(&self) -> String {
        match self.provider {
            TrackerProvider::GitHub => format!("gh#{}", self.remote_key),
            TrackerProvider::Linear => format!("lin {}", self.remote_key),
            TrackerProvider::Jira => format!("jira {}", self.remote_key),
        }
    }

    pub fn connector_state_id(&self) -> String {
        self.connector_id
            .as_deref()
            .and_then(normalize_connector_id)
            .unwrap_or_else(|| self.provider.id().to_owned())
    }

    pub fn is_github_issue(&self) -> bool {
        self.provider == TrackerProvider::GitHub
    }
}

pub fn tracker_branch_name_for_task(
    task_id: Uuid,
    source: Option<&TrackerItemSource>,
    title: &str,
) -> String {
    let prefix = if let Some(source) = source {
        let remote = branch_slug(&source.remote_key);
        let remote = if remote.is_empty() {
            "item".to_owned()
        } else {
            remote
        };
        format!("forgra/{}-{remote}", source.provider.id())
    } else {
        let id = task_id.to_string();
        format!("forgra/task-{}", &id[..8])
    };
    let slug = branch_slug(title);
    if slug.is_empty() {
        prefix
    } else {
        format!("{prefix}-{slug}")
    }
}

pub fn tracker_pr_body_with_github_closing_issue(
    task_id: Uuid,
    body: Option<&str>,
    source: Option<&TrackerItemSource>,
    github_closing_issue: Option<&str>,
) -> String {
    let mut text = String::new();
    if let Some(body) = body.map(str::trim).filter(|body| !body.is_empty()) {
        text.push_str(body);
        text.push_str("\n\n");
    }
    text.push_str(&format!("Forgra task: {task_id}"));
    if let Some(url) = source
        .map(|source| source.url.trim())
        .filter(|url| !url.is_empty())
    {
        text.push_str("\n\nTracker: ");
        text.push_str(url);
    }
    if let Some(issue) = github_closing_issue
        .map(str::trim)
        .filter(|issue| !issue.is_empty())
    {
        text.push_str("\n\n");
        text.push_str(&format!("Closes #{issue}"));
    }
    text
}

fn branch_slug(title: &str) -> String {
    let mut slug = String::new();
    let mut previous_dash = false;
    for ch in title.chars().flat_map(char::to_lowercase) {
        let ch = if ch.is_ascii_alphanumeric() { ch } else { '-' };
        if ch == '-' {
            if previous_dash {
                continue;
            }
            previous_dash = true;
        } else {
            previous_dash = false;
        }
        slug.push(ch);
        if slug.len() >= 48 {
            break;
        }
    }
    slug.trim_matches('-').to_owned()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TrackerIssueLink {
    pub provider: TrackerProvider,
    pub remote_id: String,
    pub remote_key: String,
    pub url: String,
    pub linked_at: OffsetDateTime,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TrackerClaimLink {
    pub provider: TrackerProvider,
    #[serde(rename = "task_id")]
    pub task_id: Uuid,
    pub remote_id: String,
    pub remote_key: String,
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status_set: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assigned_to: Option<String>,
    pub claimed_at: OffsetDateTime,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TrackerStartedTaskLink {
    pub source: TrackerItemSource,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(rename = "task_id")]
    pub task_id: Option<Uuid>,
    pub started_at: OffsetDateTime,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CodeHostClosedIssueLink {
    pub provider: CodeHostProvider,
    pub repo: GitHubRepo,
    #[serde(rename = "task_id")]
    pub task_id: Uuid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub issue_id: Option<u64>,
    pub issue_number: u64,
    pub issue_url: String,
    pub commit_sha: String,
    pub branch: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comment_url: Option<String>,
    pub closed_at: OffsetDateTime,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CodeHostPullRequestLink {
    pub provider: CodeHostProvider,
    pub repo: GitHubRepo,
    #[serde(rename = "task_id")]
    pub task_id: Uuid,
    pub number: u64,
    pub url: String,
    pub branch: String,
    pub base: String,
    pub linked_at: OffsetDateTime,
}

pub(super) fn sanitize_tracker_label_strict(label: &str) -> Option<String> {
    let mut value = String::new();
    let mut previous_dash = false;
    for ch in label.trim().trim_start_matches('#').chars() {
        let ch = if ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '.') {
            ch
        } else {
            '-'
        };
        if ch == '-' {
            if previous_dash {
                continue;
            }
            previous_dash = true;
        } else {
            previous_dash = false;
        }
        value.push(ch);
    }
    let sanitized = value.trim_matches(['-', '.', '_']).to_owned();
    if sanitized.is_empty() {
        None
    } else {
        normalize_label(&sanitized).ok()
    }
}

pub(super) fn sanitize_tracker_label(label: &str, fallback: &str) -> String {
    sanitize_tracker_label_strict(label).unwrap_or_else(|| fallback.to_owned())
}

pub(crate) fn parse_hex_rgb(input: &str) -> Option<(u8, u8, u8)> {
    let trimmed = input.trim();
    let hex = trimmed.strip_prefix('#').unwrap_or(trimmed);
    if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    Some((
        u8::from_str_radix(&hex[0..2], 16).ok()?,
        u8::from_str_radix(&hex[2..4], 16).ok()?,
        u8::from_str_radix(&hex[4..6], 16).ok()?,
    ))
}

pub(crate) fn normalize_hex_color(input: &str) -> Option<String> {
    let (r, g, b) = parse_hex_rgb(input)?;
    Some(format!("#{r:02x}{g:02x}{b:02x}"))
}

pub(crate) fn sanitize_tracker_labels_with_colors<'a>(
    labels: impl IntoIterator<Item = (&'a str, Option<&'a str>)>,
    fallback: &str,
) -> Result<(Vec<String>, BTreeMap<String, String>)> {
    let mut sanitized_labels = Vec::new();
    let mut label_colors = BTreeMap::new();
    let mut seen: BTreeSet<String> = BTreeSet::new();
    for (raw_name, raw_color) in labels {
        let sanitized = normalize_label(&sanitize_tracker_label(raw_name, fallback))?;
        if seen.insert(sanitized.to_lowercase()) {
            if let Some(color) = raw_color.and_then(normalize_hex_color) {
                label_colors.insert(sanitized.clone(), color);
            }
            sanitized_labels.push(sanitized);
        }
    }
    Ok((sanitized_labels, label_colors))
}

pub(crate) fn lookup_label_color_rgb(
    label_colors: &BTreeMap<String, String>,
    label: &str,
) -> Option<(u8, u8, u8)> {
    if let Some(value) = label_colors.get(label) {
        return parse_hex_rgb(value);
    }
    let key = label.to_lowercase();
    label_colors
        .iter()
        .find(|(candidate, _)| candidate.to_lowercase() == key)
        .and_then(|(_, value)| parse_hex_rgb(value))
}

pub(crate) fn sanitize_tracker_labels(labels: &[String], fallback: &str) -> Result<Vec<String>> {
    sanitize_tracker_labels_with_colors(labels.iter().map(|label| (label.as_str(), None)), fallback)
        .map(|(labels, _)| labels)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracker_label_sanitization_handles_punctuation_and_provider_fallbacks() {
        assert_eq!(
            sanitize_tracker_label("help wanted", "github-label"),
            "help-wanted"
        );
        assert_eq!(
            sanitize_tracker_label("type=bug,ui", "github-label"),
            "type-bug-ui"
        );
        assert_eq!(
            sanitize_tracker_label("###", "github-label"),
            "github-label"
        );
    }

    #[test]
    fn hex_color_parsing_normalizes_valid_and_rejects_malformed_values() {
        assert_eq!(normalize_hex_color("d73a4a"), Some("#d73a4a".to_owned()));
        assert_eq!(normalize_hex_color("#D73A4A"), Some("#d73a4a".to_owned()));
        assert_eq!(
            normalize_hex_color("  #008672  "),
            Some("#008672".to_owned())
        );
        assert_eq!(parse_hex_rgb("#0075ca"), Some((0, 117, 202)));
        for malformed in [
            "", "#fff", "#1234567", "+12345", "-12345", "zzzzzz", "#12 456", "é12345", "#12345é",
        ] {
            assert_eq!(normalize_hex_color(malformed), None, "{malformed:?}");
            assert_eq!(parse_hex_rgb(malformed), None, "{malformed:?}");
        }
        assert_eq!(normalize_hex_color("  "), None);
    }

    #[test]
    fn sanitization_with_colors_is_strict_first_win_without_backfill() {
        let (labels, colors) = sanitize_tracker_labels_with_colors(
            [
                ("help wanted", Some("D73A4A")),
                ("Help Wanted", Some("0075ca")),
                ("###", Some("#A2EEEF")),
                ("bug", None),
                ("Bug", Some("ffffff")),
                ("bad-color", Some("not-hex")),
                ("Bad-Color", Some("000000")),
            ],
            "github-label",
        )
        .unwrap();
        assert_eq!(
            labels,
            vec!["help-wanted", "github-label", "bug", "bad-color"]
        );
        assert_eq!(
            colors,
            BTreeMap::from([
                ("help-wanted".to_owned(), "#d73a4a".to_owned()),
                ("github-label".to_owned(), "#a2eeef".to_owned()),
            ])
        );

        let (labels, colors) = sanitize_tracker_labels_with_colors(
            [("first", Some("bad")), ("First", Some("#0075ca"))],
            "github-label",
        )
        .unwrap();
        assert_eq!(labels, vec!["first"]);
        assert!(colors.is_empty());
    }

    #[test]
    fn label_color_lookup_is_case_insensitive_and_defensive() {
        let colors = BTreeMap::from([
            ("Bug".to_owned(), "#D73A4A".to_owned()),
            ("bad".to_owned(), "nope".to_owned()),
        ]);
        assert_eq!(lookup_label_color_rgb(&colors, "bug"), Some((215, 58, 74)));
        assert_eq!(lookup_label_color_rgb(&colors, "Bug"), Some((215, 58, 74)));
        assert_eq!(lookup_label_color_rgb(&colors, "bad"), None);
        assert_eq!(lookup_label_color_rgb(&colors, "missing"), None);
    }

    #[test]
    fn tracker_and_github_sources_accept_legacy_json_without_label_colors() {
        let tracker: TrackerItemSource = serde_json::from_value(serde_json::json!({
            "provider": "github",
            "remote_id": "1",
            "remote_key": "1",
            "url": "https://github.com/owner/repo/issues/1",
            "labels": ["bug"]
        }))
        .unwrap();
        assert!(tracker.label_colors.is_empty());
        let serialized = serde_json::to_value(&tracker).unwrap();
        assert!(serialized.get("label_colors").is_none(), "{serialized}");

        let github: GitHubTaskSource = serde_json::from_value(serde_json::json!({
            "repo": { "owner": "owner", "name": "repo" },
            "issue_id": 1,
            "issue_number": 1,
            "issue_url": "https://github.com/owner/repo/issues/1",
            "labels": ["bug"]
        }))
        .unwrap();
        assert!(github.label_colors.is_empty());
        let serialized = serde_json::to_value(&github).unwrap();
        assert!(serialized.get("label_colors").is_none(), "{serialized}");
    }

    #[test]
    fn tracker_label_sanitization_deduplicates_case_insensitively_in_first_value_order() {
        let labels = vec![
            "Needs Review".to_owned(),
            "bug".to_owned(),
            "needs review".to_owned(),
            "Bug".to_owned(),
        ];

        assert_eq!(
            sanitize_tracker_labels(&labels, "github-label").unwrap(),
            vec!["Needs-Review", "bug"]
        );
    }

    #[test]
    fn tracker_source_locally_created_defaults_false_omits_when_false_and_round_trips() {
        let mut legacy: TrackerItemSource = serde_json::from_value(serde_json::json!({
            "provider": "linear",
            "remote_id": "lin-1",
            "remote_key": "ENG-1",
            "url": "https://linear.app/acme/issue/ENG-1"
        }))
        .unwrap();
        assert!(!legacy.locally_created);
        let serialized_false = serde_json::to_value(&legacy).unwrap();
        assert!(
            serialized_false.get("locally_created").is_none(),
            "{serialized_false}"
        );

        legacy.locally_created = true;
        let serialized_true = serde_json::to_value(&legacy).unwrap();
        assert_eq!(serialized_true["locally_created"], serde_json::json!(true));
        let round_tripped: TrackerItemSource = serde_json::from_value(serialized_true).unwrap();
        assert!(round_tripped.locally_created);
    }
}
