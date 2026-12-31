use std::fs;

use camino::Utf8Path;
use uuid::Uuid;

use crate::artifacts::{
    ArtifactStore, TaskDependencyMetadata, TaskGitCommit, TaskMetadata, TaskPullRequest,
    TaskStatus, task_final_patch_path, task_root,
};
use crate::queue::{QueueItem, QueueItemKind, QueueItemStatus, QueueStore};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DeliveryChannel {
    DirectCommit,
    PullRequest,
    TaskBranch,
}

impl DeliveryChannel {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::DirectCommit => "commit",
            Self::PullRequest => "pull request",
            Self::TaskBranch => "task branch",
        }
    }

    pub(crate) fn from_metadata(metadata: &TaskMetadata) -> Option<Self> {
        Self::from_records(metadata.pull_request.as_ref(), metadata.git_commit.as_ref())
    }

    fn from_records(
        pull_request: Option<&TaskPullRequest>,
        git_commit: Option<&TaskGitCommit>,
    ) -> Option<Self> {
        if pull_request.is_some() {
            Some(Self::PullRequest)
        } else if git_commit.is_some_and(|commit| commit.branch.is_some()) {
            Some(Self::TaskBranch)
        } else if git_commit.is_some() {
            Some(Self::DirectCommit)
        } else {
            None
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum TaskDeliveryState {
    Delivered {
        channel: DeliveryChannel,
    },
    Ready,
    InFlight {
        queue_item_id: Uuid,
        status: QueueItemStatus,
    },
    Blocked {
        queue_item_id: Uuid,
        status: QueueItemStatus,
    },
    NotRequired,
    Problem(String),
}

#[cfg(test)]
pub(crate) fn classify_task_delivery(base: &Utf8Path, task_id: Uuid) -> TaskDeliveryState {
    match crate::artifacts::read_task_dependency_metadata(base, task_id) {
        Ok(metadata) => classify_dependency_delivery(base, task_id, &metadata),
        Err(_) => TaskDeliveryState::Problem("task is missing".to_owned()),
    }
}

#[cfg(test)]
pub(crate) fn classify_dependency_delivery(
    base: &Utf8Path,
    task_id: Uuid,
    metadata: &TaskDependencyMetadata,
) -> TaskDeliveryState {
    let queue_items = load_dependency_queue_items(base);
    classify_dependency_delivery_with_queue(base, task_id, metadata, &queue_items)
}

pub(crate) fn load_dependency_queue_items(
    base: &Utf8Path,
) -> std::result::Result<Vec<QueueItem>, String> {
    QueueStore::new(base.to_path_buf())
        .list_items()
        .map_err(|error| format!("queue cannot be read: {error:#}"))
}

pub(crate) fn classify_dependency_delivery_with_queue(
    base: &Utf8Path,
    task_id: Uuid,
    metadata: &TaskDependencyMetadata,
    queue_items: &std::result::Result<Vec<QueueItem>, String>,
) -> TaskDeliveryState {
    if metadata.group.is_some() {
        return match ArtifactStore::open(base, task_id).and_then(|store| {
            let task = store.read_metadata()?;
            crate::task_runner::plan_subtasks::check_delivery(&store, &task)
        }) {
            Err(e) => TaskDeliveryState::Problem(format!("{e:#}")),
            Ok(()) => classify_task_delivery_for_group(base, task_id, metadata, queue_items),
        };
    }
    classify_task_delivery_for_group(base, task_id, metadata, queue_items)
}

fn classify_task_delivery_for_group(
    base: &Utf8Path,
    task_id: Uuid,
    metadata: &TaskDependencyMetadata,
    queue_items: &std::result::Result<Vec<QueueItem>, String>,
) -> TaskDeliveryState {
    let queue_items = match queue_items {
        Ok(items) => items,
        Err(error) => return TaskDeliveryState::Problem(error.clone()),
    };
    classify_delivery(
        task_id,
        metadata.status,
        DeliveryChannel::from_records(metadata.pull_request.as_ref(), metadata.git_commit.as_ref()),
        final_patch_path_is_real(task_final_patch_path(&task_root(base, task_id))),
        queue_items,
        &metadata.previous_deliveries,
    )
}

pub(crate) fn classify_task_delivery_for_metadata(
    store: &ArtifactStore,
    metadata: &TaskMetadata,
    queue_items: &[QueueItem],
) -> TaskDeliveryState {
    if let Err(e) = crate::task_runner::plan_subtasks::check_delivery(store, metadata) {
        return TaskDeliveryState::Problem(format!("{e:#}"));
    }
    classify_task_delivery_for_parts(metadata, final_patch_is_real(store), queue_items)
}

pub(crate) fn classify_task_delivery_for_parts(
    metadata: &TaskMetadata,
    has_final_patch: bool,
    queue_items: &[QueueItem],
) -> TaskDeliveryState {
    if let Some(group) = metadata.plan_group()
        && task_delivery_status_ready(metadata.status)
        && (group.phase != crate::artifacts::GroupPhase::Verified
            || !group
                .integration
                .as_ref()
                .is_some_and(|r| r.id == metadata.id && r.empty != has_final_patch))
    {
        return TaskDeliveryState::Problem(
            "Missing verified integration or mismatched patch".into(),
        );
    }
    classify_delivery(
        metadata.id,
        metadata.status,
        DeliveryChannel::from_metadata(metadata),
        has_final_patch,
        queue_items,
        &metadata.previous_deliveries,
    )
}

fn classify_delivery(
    id: Uuid,
    status: TaskStatus,
    channel: Option<DeliveryChannel>,
    has_final_patch: bool,
    queue_items: &[QueueItem],
    previous: &[crate::artifacts::PreviousDelivery],
) -> TaskDeliveryState {
    if let Some(channel) = channel {
        return TaskDeliveryState::Delivered { channel };
    }

    if let Some(queue_state) = classify_delivery_queue_items(id, queue_items, previous) {
        return queue_state;
    }

    if !task_delivery_status_ready(status) {
        return TaskDeliveryState::Problem(format!(
            "task is not ready for delivery (status {status:?})"
        ));
    }

    if has_final_patch {
        return TaskDeliveryState::Ready;
    }

    TaskDeliveryState::NotRequired
}

pub(crate) fn final_patch_is_real(store: &ArtifactStore) -> bool {
    final_patch_path_is_real(store.final_patch_path())
}

pub(crate) fn final_patch_path_is_real(path: impl AsRef<Utf8Path>) -> bool {
    fs::metadata(path.as_ref()).is_ok_and(|metadata| metadata.is_file() && metadata.len() > 0)
}

pub(crate) fn delivery_queue_item_task_id(item: &QueueItem) -> Option<Uuid> {
    match &item.kind {
        QueueItemKind::TaskDelivery { task_id, .. } => Some(*task_id),
        QueueItemKind::GitCommand { .. }
        | QueueItemKind::SelectedPathsCommit { .. }
        | QueueItemKind::RemoteSync { .. }
        | QueueItemKind::RemotePush { .. } => None,
    }
}

pub(crate) fn delivery_queue_item_matches(item: &QueueItem, task_id: Uuid) -> bool {
    delivery_queue_item_task_id(item) == Some(task_id)
}

pub(crate) fn delivery_queue_status_is_historical(status: QueueItemStatus) -> bool {
    matches!(
        status,
        QueueItemStatus::Cancelled | QueueItemStatus::Reworked
    )
}

pub(crate) fn delivery_queue_status_is_in_flight(status: QueueItemStatus) -> bool {
    matches!(status, QueueItemStatus::Pending | QueueItemStatus::Running)
}

pub(crate) fn delivery_queue_status_is_blocked(status: QueueItemStatus) -> bool {
    matches!(
        status,
        QueueItemStatus::Failed
            | QueueItemStatus::Blocked
            | QueueItemStatus::Conflict
            | QueueItemStatus::ConfirmationRequired
            | QueueItemStatus::WaitingForUser
            | QueueItemStatus::Interrupted
    )
}

pub(crate) fn delivery_queue_status_is_outstanding(status: QueueItemStatus) -> bool {
    delivery_queue_status_is_in_flight(status) || delivery_queue_status_is_blocked(status)
}

fn classify_delivery_queue_items(
    task_id: Uuid,
    queue_items: &[QueueItem],
    previous: &[crate::artifacts::PreviousDelivery],
) -> Option<TaskDeliveryState> {
    let mut in_flight = None;
    let mut blocked = None;
    for item in queue_items
        .iter()
        .filter(|item| delivery_queue_item_matches(item, task_id))
    {
        match item.status {
            QueueItemStatus::Succeeded
                if previous
                    .iter()
                    .any(|p| p.succeeded_items.contains(&item.id)) => {}
            QueueItemStatus::Succeeded => {
                return Some(TaskDeliveryState::Problem(format!(
                    "delivery queue item {} succeeded but task delivery metadata is missing",
                    item.id
                )));
            }
            status if delivery_queue_status_is_historical(status) => {}
            status if delivery_queue_status_is_blocked(status) => {
                blocked.get_or_insert((item.id, status));
            }
            status if delivery_queue_status_is_in_flight(status) => {
                in_flight.get_or_insert((item.id, status));
            }
            QueueItemStatus::Pending
            | QueueItemStatus::Running
            | QueueItemStatus::Failed
            | QueueItemStatus::Blocked
            | QueueItemStatus::Conflict
            | QueueItemStatus::ConfirmationRequired
            | QueueItemStatus::WaitingForUser
            | QueueItemStatus::Interrupted
            | QueueItemStatus::Cancelled
            | QueueItemStatus::Reworked => {}
        }
    }

    if let Some((queue_item_id, status)) = blocked {
        Some(TaskDeliveryState::Blocked {
            queue_item_id,
            status,
        })
    } else if let Some((queue_item_id, status)) = in_flight {
        Some(TaskDeliveryState::InFlight {
            queue_item_id,
            status,
        })
    } else {
        None
    }
}

pub(crate) fn task_delivery_status_ready(status: TaskStatus) -> bool {
    matches!(
        status,
        TaskStatus::Completed | TaskStatus::CompletedPendingDelivery
    )
}

#[cfg(test)]
mod tests {
    use std::fs;

    use time::OffsetDateTime;

    use super::*;
    use crate::artifacts::{TaskGitCommit, TaskKind, TaskPullRequest};
    use crate::queue::{QueueItem, QueueItemSource, QueuePhase};
    use crate::test_support::temp_utf8_dir;

    #[test]
    fn delivery_metadata_wins_and_distinguishes_channels() {
        let (_temp, root) = temp_utf8_dir();
        let mut direct = write_task(&root, TaskKind::Workflow, TaskStatus::Completed, true);
        direct.git_commit = Some(task_commit(None));
        let direct_store = replace_task(&root, &direct);
        assert_eq!(
            classify_task_delivery_for_metadata(&direct_store, &direct, &[]),
            TaskDeliveryState::Delivered {
                channel: DeliveryChannel::DirectCommit
            }
        );

        let mut task_branch = write_task(&root, TaskKind::Workflow, TaskStatus::Completed, true);
        task_branch.git_commit = Some(task_commit(Some("task/branch")));
        let task_branch_store = replace_task(&root, &task_branch);
        assert_eq!(
            classify_task_delivery_for_metadata(&task_branch_store, &task_branch, &[]),
            TaskDeliveryState::Delivered {
                channel: DeliveryChannel::TaskBranch
            }
        );

        let mut pr = write_task(&root, TaskKind::Workflow, TaskStatus::Completed, true);
        pr.git_commit = Some(task_commit(Some("task/pr")));
        pr.pull_request = Some(TaskPullRequest {
            url: "https://example.test/pr/1".to_owned(),
            number: 1,
            branch: "task/pr".to_owned(),
            base_branch: Some("main".to_owned()),
            created_at: OffsetDateTime::now_utc(),
        });
        let failed_queue = queue_item(pr.id, QueueItemStatus::Failed);
        let pr_store = replace_task(&root, &pr);
        assert_eq!(
            classify_task_delivery_for_metadata(&pr_store, &pr, &[failed_queue]),
            TaskDeliveryState::Delivered {
                channel: DeliveryChannel::PullRequest
            }
        );
    }

    #[test]
    fn delivery_status_matrix_classifies_metadata_patch_and_queue_states() {
        let (_temp, root) = temp_utf8_dir();
        let ready = write_task(&root, TaskKind::Workflow, TaskStatus::Completed, true);
        let ready_store = ArtifactStore::open(&root, ready.id).unwrap();
        assert_eq!(
            classify_task_delivery_for_metadata(&ready_store, &ready, &[]),
            TaskDeliveryState::Ready
        );

        for status in [QueueItemStatus::Pending, QueueItemStatus::Running] {
            let item = queue_item(ready.id, status);
            assert_eq!(
                classify_task_delivery_for_metadata(
                    &ready_store,
                    &ready,
                    std::slice::from_ref(&item)
                ),
                TaskDeliveryState::InFlight {
                    queue_item_id: item.id,
                    status
                }
            );
        }

        for status in [
            QueueItemStatus::Failed,
            QueueItemStatus::Blocked,
            QueueItemStatus::Conflict,
            QueueItemStatus::ConfirmationRequired,
            QueueItemStatus::Interrupted,
        ] {
            let item = queue_item(ready.id, status);
            assert_eq!(
                classify_task_delivery_for_metadata(
                    &ready_store,
                    &ready,
                    std::slice::from_ref(&item)
                ),
                TaskDeliveryState::Blocked {
                    queue_item_id: item.id,
                    status
                }
            );
        }

        for status in [QueueItemStatus::Cancelled, QueueItemStatus::Reworked] {
            let item = queue_item(ready.id, status);
            assert_eq!(
                classify_task_delivery_for_metadata(&ready_store, &ready, &[item]),
                TaskDeliveryState::Ready
            );
        }

        let succeeded = queue_item(ready.id, QueueItemStatus::Succeeded);
        assert!(matches!(
            classify_task_delivery_for_metadata(&ready_store, &ready, &[succeeded]),
            TaskDeliveryState::Problem(message)
                if message.contains("succeeded but task delivery metadata is missing")
        ));
    }

    #[test]
    fn patchless_and_missing_tasks_have_durable_classifications() {
        let (_temp, root) = temp_utf8_dir();
        let normal = write_task(&root, TaskKind::Workflow, TaskStatus::Completed, false);
        let normal_store = ArtifactStore::open(&root, normal.id).unwrap();
        assert_eq!(
            classify_task_delivery_for_metadata(&normal_store, &normal, &[]),
            TaskDeliveryState::NotRequired
        );

        let subtask_group = write_task(
            &root,
            TaskKind::SubtaskGroup {
                title: "subtasks".to_owned(),
            },
            TaskStatus::Completed,
            false,
        );
        let subtask_group_store = ArtifactStore::open(&root, subtask_group.id).unwrap();
        assert_eq!(
            classify_task_delivery_for_metadata(&subtask_group_store, &subtask_group, &[]),
            TaskDeliveryState::NotRequired
        );

        assert!(matches!(
            classify_task_delivery(&root, Uuid::new_v4()),
            TaskDeliveryState::Problem(message) if message.contains("missing")
        ));
    }

    fn write_task(
        root: &Utf8Path,
        kind: TaskKind,
        status: TaskStatus,
        final_patch: bool,
    ) -> TaskMetadata {
        let mut metadata = TaskMetadata::new("workflow", root.to_path_buf(), None, kind, 1);
        metadata.status = status;
        let store = ArtifactStore::create(root, &metadata).unwrap();
        if final_patch {
            fs::create_dir_all(store.final_patch_path().parent().unwrap()).unwrap();
            fs::write(store.final_patch_path(), "diff --git a/file b/file\n").unwrap();
        }
        metadata
    }

    fn replace_task(root: &Utf8Path, metadata: &TaskMetadata) -> ArtifactStore {
        let store = ArtifactStore::open(root, metadata.id).unwrap();
        store.replace_metadata(metadata).unwrap();
        store
    }

    fn task_commit(branch: Option<&str>) -> TaskGitCommit {
        TaskGitCommit {
            sha: "abc123".to_owned(),
            subject: Some("subject".to_owned()),
            branch: branch.map(str::to_owned),
            committed_at: OffsetDateTime::now_utc(),
        }
    }

    fn queue_item(task_id: Uuid, status: QueueItemStatus) -> QueueItem {
        let now = OffsetDateTime::now_utc();
        QueueItem {
            id: Uuid::new_v4(),
            kind: QueueItemKind::TaskDelivery {
                task_id,
                step: "final".to_owned(),
                destination: crate::queue::QueueTaskDeliveryDestination::CurrentBranch {
                    push: None,
                },
            },
            status,
            phase: QueuePhase::Queued,
            source: QueueItemSource::Task { task_id },
            created_at: now,
            updated_at: now,
            started_at: None,
            completed_at: None,
            warnings: Vec::new(),
            prompt_snapshot: None,
            generated_commit_message: None,
            task_delivery_rehearsal: None,
            conflict_resolution: None,
            cancelled_by_user: false,
            ai_conflict_recovery_attempted: false,
            ai_conflict_recovery_conflicted_paths: Vec::new(),
            error: None,
            confirmed: false,
        }
    }
}
