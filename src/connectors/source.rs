use anyhow::Result;
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::github::{GitHubBacklogSource, GitHubRepo, GitHubTaskSource};
use crate::labels::{normalize_label, normalize_labels};

use super::config::{
    CodeHostProvider, DEFAULT_GITHUB_CONNECTOR_ID, TrackerProvider, normalize_connector_id,
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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
    if let Some(source) = source {
        let remote = branch_slug(&source.remote_key);
        let remote = if remote.is_empty() {
            "item".to_owned()
        } else {
            remote
        };
        let slug = branch_slug(title);
        let prefix = format!("forgra/{}-{remote}", source.provider.id());
        if slug.is_empty() {
            prefix
        } else {
            format!("{prefix}-{slug}")
        }
    } else {
        let id = task_id.to_string();
        format!("forgra/task-{}", &id[..8])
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

pub(super) fn sanitize_tracker_label(label: &str, fallback: &str) -> String {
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
        fallback.to_owned()
    } else {
        normalize_label(&sanitized).unwrap_or_else(|_| fallback.to_owned())
    }
}

pub(crate) fn sanitize_tracker_labels(labels: &[String], fallback: &str) -> Result<Vec<String>> {
    normalize_labels(
        labels
            .iter()
            .map(|label| sanitize_tracker_label(label, fallback)),
    )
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
        assert_eq!(
            sanitize_tracker_label("###", "linear-label"),
            "linear-label"
        );
        assert_eq!(sanitize_tracker_label("###", "jira-label"), "jira-label");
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
}
