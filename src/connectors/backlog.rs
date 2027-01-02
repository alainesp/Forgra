use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, TryLockError};

use anyhow::{Context, Result, anyhow, bail};
use camino::{Utf8Path, Utf8PathBuf};
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::artifacts::{
    ArtifactStore, TaskKind, TaskMetadata, TaskStatus, forgra_root, task_metadata_path, tasks_root,
    write_json,
};
use crate::github::{GitHubBacklogSource, GitHubRepo, GitHubTaskSource, parse_github_issue_url};
use crate::workflows::types::{HarnessImageAttachment, WorkflowInput};

use super::config::{DEFAULT_GITHUB_CONNECTOR_ID, TrackerProvider, normalize_connector_id};
use super::source::TrackerItemSource;
use super::state::{ConnectorState, load_connector_state, open_connector_lock};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct BacklogReconcileStats {
    pub imported: usize,
    pub updated: usize,
    pub removed: usize,
    pub ignored: usize,
    pub deferred: usize,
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
        self.source.clone()
    }
}

pub fn load_backlog_for_sync(base: &Utf8Path) -> Result<Vec<ConnectorBacklogItem>> {
    let mut items = Vec::new();
    for_each_backlog_task(base, |metadata| {
        items.push(connector_backlog_item_from_task(metadata));
    })?;
    sort_connector_backlog_items(&mut items);
    Ok(items)
}

pub(crate) fn load_backlog_item(base: &Utf8Path, id: Uuid) -> Result<ConnectorBacklogItem> {
    let metadata = ArtifactStore::open(base, id)?.read_metadata()?;
    if metadata.status != TaskStatus::Backlog {
        bail!("task {id} is no longer in Backlog");
    }
    Ok(connector_backlog_item_from_task(metadata))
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

pub(super) fn for_each_task(base: &Utf8Path, mut visit: impl FnMut(TaskMetadata)) -> Result<()> {
    let tasks_dir = tasks_root(base);
    if !tasks_dir.try_exists()? {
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
        let metadata = crate::artifacts::read_task_for_scan(&metadata_path)?;
        anyhow::ensure!(
            task_dir.file_name() == Some(metadata.id.to_string().as_str()),
            "uncertain tracker ownership at {metadata_path}"
        );
        visit(metadata);
    }
    Ok(())
}

fn for_each_backlog_task(base: &Utf8Path, mut visit: impl FnMut(TaskMetadata)) -> Result<()> {
    for_each_task(base, |metadata| {
        if metadata.status == TaskStatus::Backlog {
            visit(metadata);
        }
    })
}

pub(super) fn task_connector_remote_id(
    metadata: &TaskMetadata,
    connector_id: &str,
    provider: TrackerProvider,
    repo: Option<&GitHubRepo>,
) -> Option<String> {
    let github = metadata.github_source.as_ref();
    if let Some(github) = github
        && !repo.is_some_and(|expected| expected.matches(&github.repo))
    {
        return None;
    }
    let source = metadata.tracker_source.as_ref()?;
    if source.provider != provider || source.connector_state_id() != connector_id {
        return None;
    }
    if source.provider == TrackerProvider::GitHub {
        let id = source.remote_id.parse::<u64>().ok()?;
        if source.remote_key.is_empty() || github.is_some_and(|source| source.issue_id != id) {
            return None;
        }
    }
    Some(source.remote_id.clone())
}

// A provider can list an issue before returning its ID to the creator. Keep imports
// out of that window without holding a task or state lock across the request.
pub(crate) fn begin_issue_creation(base: &Utf8Path, connector_id: &str) -> Result<File> {
    let lock = open_connector_lock(base, connector_id, "imports.lock")?;
    lock.lock_shared()
        .with_context(|| format!("coordinating issue creation for '{connector_id}'"))?;
    Ok(lock)
}

pub(crate) fn link_created_issue(
    base: &Utf8Path,
    item: &ConnectorBacklogItem,
    source: &TrackerItemSource,
    github: Option<GitHubTaskSource>,
) -> Result<()> {
    let id = item.id;
    let linked = ArtifactStore::with_locked_backlog_task(base, id, |root, mut metadata| {
        if metadata.tracker_source().is_some() {
            return Ok(false);
        }
        super::create::merge_labels_case_insensitively(&mut metadata.labels, &source.labels);
        metadata.tracker_source = Some(source.clone());
        metadata.github_source.clone_from(&github);
        if let Some(options) = metadata.runtime_options.as_mut() {
            *options = options.clone().with_tracker_source(source.clone());
            if let Some(github) = github.clone() {
                *options = options.clone().with_github_source(github);
            }
        }
        metadata.touch();
        write_json(task_metadata_path(root), &metadata)?;
        Ok(true)
    })
    .with_context(|| {
        format!(
            "created issue {} but failed to link backlog item {id}",
            source.url
        )
    })?;
    if !linked {
        bail!(
            "created issue {} but backlog item {id} was removed, started, or already linked",
            source.url
        );
    }
    Ok(())
}

pub(crate) fn remove_backlog_items_for_closed_github_issue(
    base: &Utf8Path,
    connector_id: &str,
    repo: &GitHubRepo,
    remote_id: Option<&str>,
    issue_number: u64,
) -> Result<usize> {
    let connector_id =
        normalize_connector_id(connector_id).unwrap_or_else(|| connector_id.trim().to_owned());
    let remote_id = remote_id.map(str::trim).filter(|id| !id.is_empty());
    let mut candidates = Vec::new();
    for_each_backlog_task(base, |metadata| {
        if closed_github_issue_matches(&metadata, &connector_id, repo, remote_id, issue_number) {
            candidates.push(metadata.id);
        }
    })?;
    let mut removed = 0_usize;
    for id in candidates {
        let did_remove = ArtifactStore::with_locked_backlog_task(base, id, |root, metadata| {
            if !closed_github_issue_matches(&metadata, &connector_id, repo, remote_id, issue_number)
            {
                return Ok(false);
            }
            fs::remove_dir_all(root).with_context(|| format!("removing {root}"))?;
            remove_backlog_attachment_dir_if_exists(base, id)?;
            Ok(true)
        })?;
        if did_remove {
            removed += 1;
        }
    }
    Ok(removed)
}

fn remove_backlog_attachment_dir_if_exists(base: &Utf8Path, id: Uuid) -> Result<()> {
    let attachments = forgra_root(base)
        .join("backlog")
        .join("attachments")
        .join(id.to_string());
    match fs::remove_dir_all(&attachments) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error).with_context(|| format!("removing {attachments}")),
    }
}

fn closed_github_issue_matches(
    metadata: &TaskMetadata,
    connector_id: &str,
    repo: &GitHubRepo,
    remote_id: Option<&str>,
    issue_number: u64,
) -> bool {
    let tracker = metadata.tracker_source.as_ref();
    let github = metadata.github_source.as_ref();
    if let Some(tracker) = tracker {
        if !tracker.is_github_issue() || tracker.connector_state_id() != connector_id {
            return false;
        }
    } else if connector_id != DEFAULT_GITHUB_CONNECTOR_ID {
        return false;
    }
    let repo_matches = if let Some(github) = github {
        github.repo.matches(repo) && github.issue_number == issue_number
    } else if let Some(tracker) = tracker {
        parse_github_issue_url(&tracker.url).is_some_and(|(parsed_repo, parsed_number)| {
            parsed_repo.matches(repo) && parsed_number == issue_number
        })
    } else {
        false
    };
    if !repo_matches {
        return false;
    }
    if let Some(remote_id) = remote_id {
        let tracker_matches = tracker.is_some_and(|source| source.remote_id == remote_id);
        let github_matches = github.is_some_and(|source| source.issue_id.to_string() == remote_id);
        tracker_matches || github_matches
    } else {
        let key = issue_number.to_string();
        let tracker_matches = tracker.is_some_and(|source| source.remote_key == key);
        let github_matches = github.is_some_and(|source| source.issue_number == issue_number);
        tracker_matches || github_matches
    }
}

#[derive(Debug, Clone)]
pub(crate) struct RemoteTrackerIssue {
    pub(crate) title: String,
    pub(crate) prompt: String,
    pub(crate) source: TrackerItemSource,
    pub(crate) github: Option<GitHubTaskSource>,
}

impl RemoteTrackerIssue {
    fn apply(&self, metadata: &mut TaskMetadata, workflow_id: &str) {
        metadata.title.clone_from(&self.title);
        metadata.prompt.clone_from(&self.prompt);
        metadata.set_backlog_workflow(workflow_id);
        let input = metadata.input.get_or_insert_with(|| WorkflowInput {
            user_prompt: String::new(),
            target: metadata.target.clone(),
            input: None,
            image_attachments: Vec::new(),
        });
        input.user_prompt.clone_from(&self.prompt);
        metadata.labels.clone_from(&self.source.labels);
        metadata.tracker_source = Some(self.source.clone());
        metadata.github_source.clone_from(&self.github);
        metadata.touch();
    }
}

// Only tasks owned by this tracker before the fetch are candidates for update or removal.
pub(crate) struct TrackerBacklog<'a> {
    base: &'a Utf8Path,
    connector_id: &'a str,
    provider: TrackerProvider,
    repo: Option<&'a GitHubRepo>,
    tasks: BTreeMap<String, Vec<Uuid>>,
}

impl<'a> TrackerBacklog<'a> {
    pub(crate) fn capture(
        base: &'a Utf8Path,
        connector_id: &'a str,
        provider: TrackerProvider,
        repo: Option<&'a GitHubRepo>,
    ) -> Result<Self> {
        let mut backlog = Self {
            base,
            connector_id,
            provider,
            repo,
            tasks: BTreeMap::new(),
        };
        let mut owned = Vec::new();
        for_each_backlog_task(base, |metadata| {
            if let Some(remote_id) = backlog.remote_id(&metadata) {
                owned.push((metadata.created_at, metadata.id, remote_id));
            }
        })?;
        // As in the Backlog view, prefer the newest task if a source occurs more than once.
        owned.sort_unstable();
        for (_, id, remote_id) in owned.into_iter().rev() {
            backlog.tasks.entry(remote_id).or_default().push(id);
        }
        Ok(backlog)
    }

    fn remote_id(&self, metadata: &TaskMetadata) -> Option<String> {
        task_connector_remote_id(metadata, self.connector_id, self.provider, self.repo)
    }

    fn apply_existing(
        &self,
        id: Uuid,
        remote_id: &str,
        issue: Option<&RemoteTrackerIssue>,
        workflow_id: &str,
    ) -> Result<bool> {
        ArtifactStore::with_locked_backlog_task(self.base, id, |root, mut metadata| {
            if self.remote_id(&metadata).as_deref() != Some(remote_id) {
                return Ok(false);
            }
            if let Some(issue) = issue {
                issue.apply(&mut metadata, workflow_id);
                write_json(task_metadata_path(root), &metadata)?;
            } else {
                fs::remove_dir_all(root).with_context(|| format!("removing {root}"))?;
            }
            Ok(true)
        })
    }

    pub(super) fn contains(&self, issue: &RemoteTrackerIssue) -> bool {
        self.tasks.contains_key(&issue.source.remote_id)
    }

    pub(super) fn reconcile(
        &self,
        workflow_id: &str,
        issues: &[RemoteTrackerIssue],
        state: &ConnectorState,
    ) -> Result<BacklogReconcileStats> {
        let mut stats = BacklogReconcileStats::default();
        let open = issues
            .iter()
            .map(|issue| issue.source.remote_id.as_str())
            .collect::<BTreeSet<_>>();
        let mut pending = Vec::new();
        for issue in issues {
            let remote_id = &issue.source.remote_id;
            if state.ignored_remote_ids.contains(remote_id) {
                stats.ignored += 1;
                continue;
            }
            if let Some(ids) = self.tasks.get(remote_id) {
                if self.apply_existing(ids[0], remote_id, Some(issue), workflow_id)? {
                    stats.updated += 1;
                }
            } else {
                pending.push(issue);
            }
        }

        if !pending.is_empty() {
            self.import_new(workflow_id, pending, &mut stats)?;
        }

        for (remote_id, ids) in &self.tasks {
            if !open.contains(remote_id.as_str()) {
                for &id in ids {
                    if self.apply_existing(id, remote_id, None, workflow_id)? {
                        stats.removed += 1;
                    }
                }
            }
        }
        Ok(stats)
    }

    fn import_new(
        &self,
        workflow_id: &str,
        pending: Vec<&RemoteTrackerIssue>,
        stats: &mut BacklogReconcileStats,
    ) -> Result<()> {
        let lock = open_connector_lock(self.base, self.connector_id, "imports.lock")?;
        match lock.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => {
                stats.deferred = pending.len();
                return Ok(());
            }
            Err(TryLockError::Error(error)) => return Err(error.into()),
        }
        // Check for links made during the fetch (including non-Backlog active tasks)
        // and serialize this scan with other imports.
        let mut linked = BTreeSet::new();
        for_each_task(self.base, |metadata| {
            if let Some(remote_id) = self.remote_id(&metadata) {
                linked.insert(remote_id);
            }
        })?;
        let state = load_connector_state(self.base, self.connector_id)?;
        for issue in pending {
            let id = &issue.source.remote_id;
            if state.ignored_remote_ids.contains(id) {
                stats.ignored += 1;
            } else if linked.insert(id.clone()) {
                let mut metadata = TaskMetadata::new(
                    workflow_id,
                    self.base.to_path_buf(),
                    None,
                    TaskKind::Workflow,
                    1,
                );
                issue.apply(&mut metadata, workflow_id);
                ArtifactStore::create(self.base, &metadata)?;
                stats.imported += 1;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
pub(crate) fn seed_backlog(base: &Utf8Path, items: Vec<ConnectorBacklogItem>) -> Result<()> {
    for item in items {
        let input = WorkflowInput {
            user_prompt: item.prompt,
            target: base.to_path_buf(),
            input: None,
            image_attachments: item.image_attachments,
        };
        let mut metadata = TaskMetadata::new(
            item.workflow_id,
            base.to_path_buf(),
            Some(input),
            TaskKind::Workflow,
            1,
        );
        metadata.id = item.id;
        metadata.created_at = item.created_at;
        metadata.title = item.title;
        metadata.depends_on = item.depends_on;
        metadata.labels = item.labels;
        metadata.tracker_source = item.source;
        metadata.github_source = item.github.map(|source| GitHubTaskSource {
            repo: source.repo,
            issue_id: source.issue_id,
            issue_number: source.issue_number,
            issue_url: source.issue_url,
            original_labels: source.original_labels,
            labels: metadata.labels.clone(),
            label_colors: metadata
                .tracker_source
                .as_ref()
                .map(|source| source.label_colors.clone())
                .unwrap_or_default(),
        });
        ArtifactStore::create(base, &metadata)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::artifacts::task_root;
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
    fn remove_backlog_items_for_closed_github_issue_only_removes_matching_pending() {
        let (_temp, root) = temp_utf8_dir();
        let created_at = OffsetDateTime::from_unix_timestamp(1_700_000_000).unwrap();
        let repo = crate::github::GitHubRepo::parse("acme/project").unwrap();
        let make_item = |id: Uuid, remote_id: &str, number: u64| {
            let mut item = backlog_item(id, created_at, "Title");
            item.source = Some(TrackerItemSource {
                connector_id: Some("github-work".to_owned()),
                provider: TrackerProvider::GitHub,
                remote_id: remote_id.to_owned(),
                remote_key: number.to_string(),
                url: format!("https://github.com/acme/project/issues/{number}"),
                original_labels: Vec::new(),
                labels: Vec::new(),
                label_colors: Default::default(),
                remote_status: None,
                remote_assignees: Vec::new(),
                locally_created: false,
            });
            item.github = Some(GitHubBacklogSource {
                repo: repo.clone(),
                issue_id: remote_id.parse().unwrap(),
                issue_number: number,
                issue_url: format!("https://github.com/acme/project/issues/{number}"),
                original_labels: Vec::new(),
                synced_at: created_at,
            });
            item
        };
        let matching_id = Uuid::new_v4();
        let tracker_only_id = Uuid::new_v4();
        let other_connector_id = Uuid::new_v4();
        let other_id = Uuid::new_v4();
        let running_id = Uuid::new_v4();
        let mut tracker_only_item = make_item(tracker_only_id, "202", 9);
        tracker_only_item.github = None;
        let mut other_connector_item = make_item(other_connector_id, "101", 7);
        other_connector_item.source.as_mut().unwrap().connector_id =
            Some("github-other".to_owned());
        seed_backlog(
            &root,
            vec![
                make_item(matching_id, "101", 7),
                tracker_only_item,
                other_connector_item,
                make_item(other_id, "102", 8),
            ],
        )
        .unwrap();
        // A non-Backlog copy with the same source must survive.
        let mut running_item = make_item(running_id, "101", 7);
        running_item.id = running_id;
        seed_backlog(&root, vec![running_item]).unwrap();
        let running_store = ArtifactStore::find_from(&root, running_id).unwrap();
        let mut running_metadata = running_store.read_metadata().unwrap();
        running_metadata.status = TaskStatus::Running;
        running_store.replace_metadata(&running_metadata).unwrap();
        let attachments = crate::artifacts::forgra_root(&root)
            .join("backlog")
            .join("attachments")
            .join(matching_id.to_string());
        fs::create_dir_all(&attachments).unwrap();
        fs::write(attachments.join("note.txt"), "hi").unwrap();

        let removed = remove_backlog_items_for_closed_github_issue(
            &root,
            " github-work ",
            &repo,
            Some("101"),
            7,
        )
        .unwrap();

        assert_eq!(removed, 1);
        assert!(
            !crate::artifacts::task_root(&root, matching_id)
                .try_exists()
                .unwrap()
        );
        assert!(!attachments.try_exists().unwrap());
        assert!(
            crate::artifacts::task_root(&root, other_connector_id)
                .try_exists()
                .unwrap()
        );
        assert!(
            crate::artifacts::task_root(&root, other_id)
                .try_exists()
                .unwrap()
        );
        assert!(
            crate::artifacts::task_root(&root, running_id)
                .try_exists()
                .unwrap()
        );

        // Tracker-only Backlog item also matches by remote_key when remote_id is omitted.
        let removed_by_key =
            remove_backlog_items_for_closed_github_issue(&root, "github-work", &repo, None, 9)
                .unwrap();
        assert_eq!(removed_by_key, 1);
        assert!(
            !crate::artifacts::task_root(&root, tracker_only_id)
                .try_exists()
                .unwrap()
        );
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
            label_colors: Default::default(),
            remote_status: None,
            remote_assignees: Vec::new(),
            locally_created: false,
        });
        item.github = Some(GitHubBacklogSource {
            repo: crate::github::GitHubRepo::parse("acme/project").unwrap(),
            issue_id: 101,
            issue_number: 7,
            issue_url: "https://github.com/acme/project/issues/7".to_owned(),
            original_labels: vec!["Bug".to_owned()],
            synced_at: created_at,
        });

        seed_backlog(&root, vec![item.clone()]).unwrap();
        let store = ArtifactStore::find_from(&root, id).unwrap();
        let mut metadata = store.read_metadata().unwrap();
        metadata.favorite = true;
        let registry = crate::workflows::built_in_registry().unwrap();
        let workflow = registry.require(&metadata.workflow_id).unwrap();
        metadata.set_test_graph(workflow.graph(metadata.input.as_ref().unwrap()).unwrap());
        let catalog = crate::prompt_catalog::PromptCatalog::load_for_target(&root).unwrap();
        metadata.prompt_snapshot = Some(Box::new(catalog.snapshot_for_workflow(workflow.id())));
        store.replace_metadata(&metadata).unwrap();

        item.title = "Updated title".to_owned();
        item.prompt = "Updated prompt".to_owned();
        item.workflow_id = "plan".to_owned();
        item.labels = vec!["Ready".to_owned()];
        item.source.as_mut().unwrap().labels = item.labels.clone();
        let mut github = metadata.github_source.unwrap();
        github.labels = item.labels.clone();
        let issue = RemoteTrackerIssue {
            title: item.title.clone(),
            prompt: item.prompt.clone(),
            source: item.source.clone().unwrap(),
            github: Some(github.clone()),
        };
        let backlog = TrackerBacklog::capture(
            &root,
            "github-work",
            TrackerProvider::GitHub,
            Some(&github.repo),
        )
        .unwrap();
        let stats = backlog
            .reconcile(&item.workflow_id, &[issue], &ConnectorState::default())
            .unwrap();
        assert_eq!(stats.updated, 1);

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

        seed_backlog(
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
    fn sync_removes_only_still_pending_items_with_the_original_source() {
        let (_temp, root) = temp_utf8_dir();
        let create = |connector: &str, remote_id: &str| {
            let mut metadata = task_metadata(&root, Uuid::new_v4(), TaskStatus::Backlog);
            metadata.tracker_source = Some(TrackerItemSource {
                connector_id: Some(connector.to_owned()),
                provider: TrackerProvider::Linear,
                remote_id: remote_id.to_owned(),
                remote_key: remote_id.to_owned(),
                url: format!("https://linear.app/acme/issue/{remote_id}"),
                original_labels: Vec::new(),
                labels: Vec::new(),
                label_colors: Default::default(),
                remote_status: None,
                remote_assignees: Vec::new(),
                locally_created: false,
            });
            ArtifactStore::create(&root, &metadata).unwrap()
        };
        let closed = create("linear-main", "1");
        let started = create("linear-main", "2");
        let relinked = create("linear-main", "3");
        let other = create("other", "1");
        let backlog =
            TrackerBacklog::capture(&root, "linear-main", TrackerProvider::Linear, None).unwrap();
        let mut metadata = started.read_metadata().unwrap();
        metadata.set_status(TaskStatus::Running);
        started.replace_metadata(&metadata).unwrap();
        let mut metadata = relinked.read_metadata().unwrap();
        metadata.tracker_source.as_mut().unwrap().remote_id = "4".to_owned();
        relinked.replace_metadata(&metadata).unwrap();
        let untouched = [&started, &relinked, &other].map(|store| {
            (
                store.metadata_path(),
                fs::read(store.metadata_path()).unwrap(),
            )
        });

        let stats = backlog
            .reconcile("ask", &[], &ConnectorState::default())
            .unwrap();

        assert_eq!(stats.removed, 1);
        assert!(!closed.root().exists());
        for (path, original) in untouched {
            assert_eq!(fs::read(path).unwrap(), original);
        }
    }

    #[test]
    fn linking_does_not_recreate_deleted_items_or_replace_a_concurrent_link() {
        let (_temp, root) = temp_utf8_dir();
        let item = backlog_item(Uuid::new_v4(), OffsetDateTime::now_utc(), "Publish");
        seed_backlog(&root, vec![item.clone()]).unwrap();
        let source = TrackerItemSource {
            connector_id: Some("linear-main".to_owned()),
            provider: TrackerProvider::Linear,
            remote_id: "1".to_owned(),
            remote_key: "ENG-1".to_owned(),
            url: "https://linear.app/acme/issue/ENG-1".to_owned(),
            original_labels: Vec::new(),
            labels: Vec::new(),
            label_colors: Default::default(),
            remote_status: None,
            remote_assignees: Vec::new(),
            locally_created: false,
        };
        let mut other = source.clone();
        other.remote_id = "2".to_owned();
        other.remote_key = "ENG-2".to_owned();
        other.url = "https://linear.app/acme/issue/ENG-2".to_owned();
        link_created_issue(&root, &item, &other, None).unwrap();
        let error = link_created_issue(&root, &item, &source, None).unwrap_err();
        assert!(error.to_string().contains(&source.url));
        assert_eq!(
            load_backlog_item(&root, item.id).unwrap().source,
            Some(other)
        );

        let task_dir = task_root(&root, item.id);
        fs::remove_dir_all(&task_dir).unwrap();
        let error = link_created_issue(&root, &item, &source, None).unwrap_err();
        assert!(error.to_string().contains(&source.url));
        assert!(!task_dir.exists());
    }

    #[test]
    fn unsupported_metadata_blocks_tracker_sync_and_is_preserved() {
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

        let bytes = fs::read(&malformed_path).unwrap();
        assert!(
            load_backlog_for_sync(&root)
                .unwrap_err()
                .is::<crate::artifacts::UnsupportedRecord>()
        );
        assert!(missing_dir.exists());
        assert_eq!(fs::read(&malformed_path).unwrap(), bytes);
    }
}
