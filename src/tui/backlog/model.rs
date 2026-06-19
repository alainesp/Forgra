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
        self.source.clone().or_else(|| {
            self.github.as_ref().map(|source| {
                crate::connectors::TrackerItemSource::from_github_backlog_source(
                    Some(crate::connectors::DEFAULT_GITHUB_CONNECTOR_ID.to_owned()),
                    source,
                )
            })
        })
    }
}
