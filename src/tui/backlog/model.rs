use super::*;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(in crate::tui) struct BacklogItem {
    pub(in crate::tui) id: Uuid,
    pub(in crate::tui) created_at: OffsetDateTime,
    pub(in crate::tui) title: String,
    pub(in crate::tui) prompt: String,
    pub(in crate::tui) workflow_id: String,
    #[serde(default)]
    pub(in crate::tui) depends_on: Vec<Uuid>,
    #[serde(default)]
    pub(in crate::tui) image_attachments: Vec<HarnessImageAttachment>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(in crate::tui) labels: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(in crate::tui) source: Option<crate::connectors::TrackerItemSource>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(in crate::tui) github: Option<GitHubBacklogSource>,
}

impl BacklogItem {
    pub(in crate::tui::backlog) fn tracker_source(
        &self,
    ) -> Option<crate::connectors::TrackerItemSource> {
        self.source.clone()
    }

    pub(in crate::tui::backlog) fn github_task_source(
        &self,
    ) -> Option<crate::github::GitHubTaskSource> {
        self.github
            .as_ref()
            .map(|github| crate::github::GitHubTaskSource {
                repo: github.repo.clone(),
                issue_id: github.issue_id,
                issue_number: github.issue_number,
                issue_url: github.issue_url.clone(),
                original_labels: github.original_labels.clone(),
                labels: self.labels.clone(),
                label_colors: self
                    .source
                    .as_ref()
                    .map(|source| source.label_colors.clone())
                    .unwrap_or_default(),
            })
    }
}
