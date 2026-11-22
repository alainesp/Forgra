use std::collections::BTreeSet;
use std::fs;

use anyhow::{Context, Result, anyhow};
use camino::{Utf8Path, Utf8PathBuf};
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::artifacts::{
    ArtifactStore, TaskKind, TaskMetadata, TaskStatus, read_execution_task_metadata_or_quarantine,
    task_metadata_path, tasks_root,
};
use crate::github::{GitHubBacklogSource, GitHubTaskSource};
use crate::workflows::types::{HarnessImageAttachment, WorkflowInput};

use super::config::{DEFAULT_GITHUB_CONNECTOR_ID, TrackerConnectorConfig, TrackerProvider};
use super::source::TrackerItemSource;
use super::state::ConnectorState;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct BacklogReconcileStats {
    pub imported: usize,
    pub updated: usize,
    pub removed: usize,
    pub ignored: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConnectorBacklogItem {
    pub id: Uuid,
    pub created_at: OffsetDateTime,
    pub title: String,
    pub prompt: String,
    pub workflow_id: String,
    #[serde(default)]
    pub depends_on: Vec<Uuid>,
    #[serde(default)]
    pub image_attachments: Vec<HarnessImageAttachment>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub labels: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<TrackerItemSource>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub github: Option<GitHubBacklogSource>,
}

impl ConnectorBacklogItem {
    pub fn tracker_source(&self) -> Option<TrackerItemSource> {
        self.source.clone().or_else(|| {
            self.github.as_ref().map(|source| {
                TrackerItemSource::from_github_backlog_source(
                    Some(DEFAULT_GITHUB_CONNECTOR_ID.to_owned()),
                    source,
                )
            })
        })
    }
}

pub fn load_backlog_for_sync(base: &Utf8Path) -> Result<Vec<ConnectorBacklogItem>> {
    let mut items = Vec::new();
    for_each_backlog_task(base, |_, metadata| {
        items.push(connector_backlog_item_from_task(metadata));
        Ok(())
    })?;
    sort_connector_backlog_items(&mut items);
    Ok(items)
}

pub fn save_backlog_for_sync(base: &Utf8Path, mut items: Vec<ConnectorBacklogItem>) -> Result<()> {
    sort_connector_backlog_items(&mut items);
    let retained_ids = items.iter().map(|item| item.id).collect::<BTreeSet<_>>();
    remove_absent_backlog_tasks(base, &retained_ids)?;
    for item in items {
        write_connector_backlog_task(base, &item)?;
    }
    Ok(())
}

fn sort_connector_backlog_items(items: &mut [ConnectorBacklogItem]) {
    items.sort_by(|left, right| {
        right
            .created_at
            .cmp(&left.created_at)
            .then_with(|| right.id.as_bytes().cmp(left.id.as_bytes()))
    });
}

fn connector_backlog_item_from_task(metadata: TaskMetadata) -> ConnectorBacklogItem {
    let image_attachments = metadata
        .input
        .as_ref()
        .map(|input| input.image_attachments.clone())
        .unwrap_or_default();
    let github = metadata
        .github_source
        .as_ref()
        .map(|source| GitHubBacklogSource {
            repo: source.repo.clone(),
            issue_id: source.issue_id,
            issue_number: source.issue_number,
            issue_url: source.issue_url.clone(),
            original_labels: source.original_labels.clone(),
            synced_at: metadata.updated_at,
        });
    ConnectorBacklogItem {
        id: metadata.id,
        created_at: metadata.created_at,
        title: metadata.title,
        prompt: metadata.prompt,
        workflow_id: metadata.workflow_id,
        depends_on: metadata.depends_on,
        image_attachments,
        labels: metadata.labels,
        source: metadata.tracker_source,
        github,
    }
}

fn for_each_backlog_task(
    base: &Utf8Path,
    mut visit: impl FnMut(&Utf8Path, TaskMetadata) -> Result<()>,
) -> Result<()> {
    let tasks_dir = tasks_root(base);
    if !tasks_dir.exists() {
        return Ok(());
    }
    for entry in fs::read_dir(&tasks_dir).with_context(|| format!("reading {tasks_dir}"))? {
        let entry = entry?;
        if !entry.file_type()?.is_dir() {
            continue;
        }
        let task_dir = Utf8PathBuf::from_path_buf(entry.path())
            .map_err(|path| anyhow!("task directory is not valid UTF-8: {}", path.display()))?;
        let metadata_path = task_metadata_path(&task_dir);
        if !metadata_path.exists() {
            continue;
        }
        let Some(metadata) =
            read_execution_task_metadata_or_quarantine(&metadata_path, "backlog task metadata")
        else {
            continue;
        };
        if metadata.status == TaskStatus::Backlog {
            visit(&task_dir, metadata)?;
        }
    }
    Ok(())
}

fn remove_absent_backlog_tasks(base: &Utf8Path, retained_ids: &BTreeSet<Uuid>) -> Result<()> {
    for_each_backlog_task(base, |task_dir, metadata| {
        if !retained_ids.contains(&metadata.id) {
            fs::remove_dir_all(task_dir).with_context(|| format!("removing {task_dir}"))?;
        }
        Ok(())
    })
}

fn write_connector_backlog_task(base: &Utf8Path, item: &ConnectorBacklogItem) -> Result<()> {
    let input = WorkflowInput {
        user_prompt: item.prompt.clone(),
        target: base.to_path_buf(),
        input: None,
        image_attachments: item.image_attachments.clone(),
    };
    let store = ArtifactStore::find_from(base, item.id).ok();
    let mut metadata = match &store {
        Some(store) => store.read_metadata()?,
        None => {
            let mut metadata = TaskMetadata::new(
                item.workflow_id.clone(),
                base.to_path_buf(),
                Some(input.clone()),
                TaskKind::Workflow,
                1,
            );
            metadata.id = item.id;
            metadata.created_at = item.created_at;
            metadata
        }
    };
    metadata.title = item.title.clone();
    metadata.prompt = item.prompt.clone();
    metadata.set_backlog_workflow(&item.workflow_id);
    metadata.target = base.to_path_buf();
    metadata.input = Some(input);
    metadata.kind = TaskKind::Workflow;
    metadata.status = TaskStatus::Backlog;
    metadata.depends_on = item.depends_on.clone();
    metadata.labels = item.labels.clone();
    metadata.tracker_source = item.source.clone();
    metadata.github_source = item.github.as_ref().map(|source| GitHubTaskSource {
        repo: source.repo.clone(),
        issue_id: source.issue_id,
        issue_number: source.issue_number,
        issue_url: source.issue_url.clone(),
        original_labels: source.original_labels.clone(),
        labels: item
            .source
            .as_ref()
            .filter(|source| source.provider == TrackerProvider::GitHub)
            .map(|source| source.labels.clone())
            .unwrap_or_else(|| item.labels.clone()),
    });
    metadata.touch();

    match store {
        Some(store) => store.replace_metadata(&metadata),
        None => ArtifactStore::create(base, &metadata).map(|_| ()),
    }
}

#[derive(Debug, Clone)]
pub(super) struct RemoteTrackerIssue {
    pub(super) title: String,
    pub(super) prompt: String,
    pub(super) source: TrackerItemSource,
}

pub(super) fn reconcile_tracker_backlog_items(
    base: &Utf8Path,
    connector_id: &str,
    provider: TrackerProvider,
    settings: &TrackerConnectorConfig,
    issues: &[RemoteTrackerIssue],
    state: &ConnectorState,
) -> Result<BacklogReconcileStats> {
    let mut items = load_backlog_for_sync(base)?;
    let open_issue_ids = issues
        .iter()
        .map(|issue| issue.source.remote_id.as_str())
        .collect::<BTreeSet<_>>();
    let before_len = items.len();
    items.retain(|item| {
        item.tracker_source().is_none_or(|source| {
            !tracker_source_owned_by(&source, connector_id, provider)
                || open_issue_ids.contains(source.remote_id.as_str())
        })
    });
    let mut stats = BacklogReconcileStats {
        removed: before_len.saturating_sub(items.len()),
        ..BacklogReconcileStats::default()
    };

    for issue in issues {
        if state.ignored_remote_ids.contains(&issue.source.remote_id) {
            stats.ignored += 1;
            continue;
        }
        let source = issue.source.clone();
        let prompt = issue.prompt.clone();
        if let Some(existing) = items.iter_mut().find(|item| {
            item.tracker_source().is_some_and(|source| {
                tracker_source_owned_by(&source, connector_id, provider)
                    && source.remote_id == issue.source.remote_id
            })
        }) {
            existing.title = issue.title.clone();
            existing.prompt = prompt;
            existing.workflow_id = settings.default_workflow_id.clone();
            existing.labels = source.labels.clone();
            existing.source = Some(source);
            stats.updated += 1;
        } else {
            items.push(ConnectorBacklogItem {
                id: Uuid::new_v4(),
                created_at: OffsetDateTime::now_utc(),
                title: issue.title.clone(),
                prompt,
                workflow_id: settings.default_workflow_id.clone(),
                depends_on: Vec::new(),
                image_attachments: Vec::new(),
                labels: source.labels.clone(),
                source: Some(source),
                github: None,
            });
            stats.imported += 1;
        }
    }
    save_backlog_for_sync(base, items)?;
    Ok(stats)
}

fn tracker_source_owned_by(
    source: &TrackerItemSource,
    connector_id: &str,
    provider: TrackerProvider,
) -> bool {
    source.connector_state_id() == connector_id && source.provider == provider
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::artifacts::{read_json, task_root, write_json};
    use crate::test_support::temp_utf8_dir;

    fn backlog_item(id: Uuid, created_at: OffsetDateTime, title: &str) -> ConnectorBacklogItem {
        ConnectorBacklogItem {
            id,
            created_at,
            title: title.to_owned(),
            prompt: format!("Prompt for {title}"),
            workflow_id: "ask".to_owned(),
            depends_on: Vec::new(),
            image_attachments: Vec::new(),
            labels: Vec::new(),
            source: None,
            github: None,
        }
    }

    fn task_metadata(base: &Utf8Path, id: Uuid, status: TaskStatus) -> TaskMetadata {
        let mut metadata =
            TaskMetadata::new("ask", base.to_path_buf(), None, TaskKind::Workflow, 1);
        metadata.id = id;
        metadata.status = status;
        metadata
    }

    #[test]
    fn connector_backlog_item_create_rewrite_and_load_round_trip() {
        let (_temp, root) = temp_utf8_dir();
        let id = Uuid::new_v4();
        let created_at = OffsetDateTime::from_unix_timestamp(1_700_000_000).unwrap();
        let mut item = backlog_item(id, created_at, "Original title");
        item.depends_on = vec![Uuid::new_v4()];
        item.labels = vec!["Bug".to_owned()];
        item.source = Some(TrackerItemSource {
            connector_id: Some("github-work".to_owned()),
            provider: TrackerProvider::GitHub,
            remote_id: "101".to_owned(),
            remote_key: "7".to_owned(),
            url: "https://github.com/acme/project/issues/7".to_owned(),
            original_labels: vec!["Bug".to_owned()],
            labels: vec!["Bug".to_owned()],
        });
        item.github = Some(GitHubBacklogSource {
            repo: crate::github::GitHubRepo::parse("acme/project").unwrap(),
            issue_id: 101,
            issue_number: 7,
            issue_url: "https://github.com/acme/project/issues/7".to_owned(),
            original_labels: vec!["Bug".to_owned()],
            synced_at: created_at,
        });

        save_backlog_for_sync(&root, vec![item.clone()]).unwrap();
        let store = ArtifactStore::find_from(&root, id).unwrap();
        let mut metadata = store.read_metadata().unwrap();
        metadata.favorite = true;
        let registry = crate::workflows::built_in_registry().unwrap();
        let workflow = registry.require(&metadata.workflow_id).unwrap();
        metadata.graph = Some(workflow.graph(metadata.input.as_ref().unwrap()).unwrap());
        let catalog = crate::prompt_catalog::PromptCatalog::load_for_target(&root).unwrap();
        metadata.prompt_snapshot = Some(Box::new(catalog.snapshot_for_workflow(workflow.id())));
        store.replace_metadata(&metadata).unwrap();

        item.title = "Updated title".to_owned();
        item.prompt = "Updated prompt".to_owned();
        item.workflow_id = "plan".to_owned();
        item.labels = vec!["Ready".to_owned()];
        item.source.as_mut().unwrap().labels = item.labels.clone();
        save_backlog_for_sync(&root, vec![item.clone()]).unwrap();

        let metadata = store.read_metadata().unwrap();
        assert!(metadata.favorite);
        assert!(metadata.graph.is_none());
        assert!(metadata.prompt_snapshot.is_none());
        assert_eq!(metadata.created_at, created_at);
        assert_eq!(metadata.status, TaskStatus::Backlog);
        assert_eq!(
            metadata.github_source.as_ref().unwrap().labels,
            vec!["Ready"]
        );
        let loaded = load_backlog_for_sync(&root).unwrap();
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].id, id);
        assert_eq!(loaded[0].title, item.title);
        assert_eq!(loaded[0].prompt, item.prompt);
        assert_eq!(loaded[0].workflow_id, item.workflow_id);
        assert_eq!(loaded[0].depends_on, item.depends_on);
        assert_eq!(loaded[0].labels, item.labels);
        assert_eq!(loaded[0].source, item.source);
        assert_eq!(loaded[0].github.as_ref().unwrap().issue_id, 101);
    }

    #[test]
    fn load_backlog_is_deterministically_newest_first() {
        let (_temp, root) = temp_utf8_dir();
        let older = Uuid::parse_str("00000000-0000-0000-0000-000000000001").unwrap();
        let same_time_low = Uuid::parse_str("00000000-0000-0000-0000-000000000002").unwrap();
        let same_time_high = Uuid::parse_str("00000000-0000-0000-0000-000000000003").unwrap();
        let old_time = OffsetDateTime::from_unix_timestamp(100).unwrap();
        let new_time = OffsetDateTime::from_unix_timestamp(200).unwrap();

        save_backlog_for_sync(
            &root,
            vec![
                backlog_item(same_time_low, new_time, "same-time low"),
                backlog_item(older, old_time, "older"),
                backlog_item(same_time_high, new_time, "same-time high"),
            ],
        )
        .unwrap();

        let ids = load_backlog_for_sync(&root)
            .unwrap()
            .into_iter()
            .map(|item| item.id)
            .collect::<Vec<_>>();
        assert_eq!(ids, vec![same_time_high, same_time_low, older]);
    }

    #[test]
    fn save_removes_only_absent_backlog_tasks() {
        let (_temp, root) = temp_utf8_dir();
        let retained_id = Uuid::new_v4();
        let removed_id = Uuid::new_v4();
        let completed_id = Uuid::new_v4();
        let retained = task_metadata(&root, retained_id, TaskStatus::Backlog);
        ArtifactStore::create(&root, &retained).unwrap();
        ArtifactStore::create(
            &root,
            &task_metadata(&root, removed_id, TaskStatus::Backlog),
        )
        .unwrap();
        ArtifactStore::create(
            &root,
            &task_metadata(&root, completed_id, TaskStatus::Completed),
        )
        .unwrap();

        save_backlog_for_sync(&root, vec![connector_backlog_item_from_task(retained)]).unwrap();

        assert!(task_root(&root, retained_id).exists());
        assert!(!task_root(&root, removed_id).exists());
        assert!(task_root(&root, completed_id).exists());
        let completed: TaskMetadata =
            read_json(task_metadata_path(&task_root(&root, completed_id))).unwrap();
        assert_eq!(completed.status, TaskStatus::Completed);
    }

    #[test]
    fn backlog_scan_skips_missing_metadata_and_quarantines_malformed_metadata() {
        let (_temp, root) = temp_utf8_dir();
        let missing_dir = task_root(&root, Uuid::new_v4());
        fs::create_dir_all(&missing_dir).unwrap();
        let malformed_dir = task_root(&root, Uuid::new_v4());
        fs::create_dir_all(&malformed_dir).unwrap();
        let malformed_path = task_metadata_path(&malformed_dir);
        write_json(
            &malformed_path,
            &serde_json::json!({
                "storage_layout": "execution_v1"
            }),
        )
        .unwrap();

        assert!(load_backlog_for_sync(&root).unwrap().is_empty());
        assert!(missing_dir.exists());
        assert!(!malformed_path.exists());
        let quarantine = malformed_dir.join(".corrupt");
        assert_eq!(fs::read_dir(quarantine).unwrap().count(), 1);
    }
}
