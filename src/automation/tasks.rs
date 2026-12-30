use std::collections::BTreeSet;
use std::fs;

use anyhow::{Context, Result, anyhow};
use camino::{Utf8Path, Utf8PathBuf};
use uuid::Uuid;

use super::types::AutomationRuleError;
use crate::artifacts::{
    ArtifactStore, AutomationTaskSource, FINAL_PATCH_SELECTOR, TaskExecutionLock, TaskMetadata,
    TaskStatus, task_metadata_path, tasks_root,
};
use crate::launch_manifest::{
    LaunchStorageError, NewerLaunchManifest, TuiLaunchManifest, read_tui_launch_manifest,
    task_base_from_task_dir, tui_launch_manifest_path,
};
use crate::queue::{QueueStore, enqueue_task_delivery_from_metadata};
use crate::task_delivery::{TaskDeliveryState, classify_task_delivery_for_parts};

pub(super) struct TaskMetadataEntry {
    pub(super) metadata: TaskMetadata,
    pub(super) task_dir: Utf8PathBuf,
}

struct ObservedTask {
    store: ArtifactStore,
    metadata: TaskMetadata,
    lock: Option<TaskExecutionLock>,
}

impl TaskMetadataEntry {
    fn observe(&self, errors: &mut Vec<AutomationRuleError>) -> Result<Option<ObservedTask>> {
        let id = self.metadata.id;
        let Ok(base) = task_base_from_task_dir(&self.task_dir, id) else {
            report_identity_mismatch(&self.metadata, &self.task_dir, errors);
            return Ok(None);
        };
        let store = ArtifactStore::open(&base, id)?;
        let lock = store.try_acquire_execution_lock()?;
        // The scan is only a hint. Re-read under ownership before any write,
        // including reconciliation on either side of a launch batch.
        let mut metadata = store.read_metadata()?;
        if metadata.id != id {
            report_identity_mismatch(&metadata, &self.task_dir, errors);
            return Ok(None);
        }
        if lock.is_some() && needs_delivery(&metadata) {
            reconcile_delivery(&base, &store, &mut metadata, errors)?;
        }
        Ok(Some(ObservedTask {
            store,
            metadata,
            lock,
        }))
    }
}

fn needs_delivery(metadata: &TaskMetadata) -> bool {
    metadata.status == TaskStatus::CompletedPendingDelivery && metadata.parent_subtask.is_none()
}

// The workspace-wide queue reconciler scans without execution locks. Use the
// same delivery classifier and enqueue path for this owned record only.
fn reconcile_delivery(
    base: &Utf8Path,
    store: &ArtifactStore,
    metadata: &mut TaskMetadata,
    errors: &mut Vec<AutomationRuleError>,
) -> Result<()> {
    match crate::checkout_gate::cancelled(base, metadata) {
        Ok(true) => return Ok(()),
        Ok(false) => {}
        Err(error) => {
            report_gate_error(metadata, error, errors);
            return Ok(());
        }
    }
    let items = QueueStore::new(base.to_path_buf()).list_items()?;
    let has_patch = crate::checkout_gate::has_patch(store)?;
    let result = match classify_task_delivery_for_parts(metadata, has_patch, &items) {
        TaskDeliveryState::Ready => {
            enqueue_task_delivery_from_metadata(base, metadata, FINAL_PATCH_SELECTOR)
                .map(|_| ())
                .map_err(LaunchStorageError::classify)
        }
        TaskDeliveryState::Problem(message) => Err(anyhow!(message)),
        TaskDeliveryState::Delivered { .. }
        | TaskDeliveryState::InFlight { .. }
        | TaskDeliveryState::Blocked { .. }
        | TaskDeliveryState::NotRequired => Ok(()),
    };
    match result {
        Ok(()) => {
            *metadata = store.complete_pending_delivery()?;
            if !has_patch
                && matches!(
                    classify_task_delivery_for_parts(metadata, false, &items),
                    TaskDeliveryState::NotRequired
                )
            {
                crate::checkout_gate::finish(base, metadata, false)?;
            }
            Ok(())
        }
        Err(error) if error.is::<LaunchStorageError>() => Err(error),
        Err(error) => {
            let message = format!(
                "reconciling delivery for completed task {} failed: {error:#}",
                metadata.id
            );
            store.append_history_event("delivery_reconciliation_error", &message, None)?;
            errors.push(AutomationRuleError::new(
                "task_delivery_reconciliation",
                message,
                None,
            ));
            Ok(())
        }
    }
}

pub(super) fn reconcile_after_launches(
    base: &Utf8Path,
    errors: &mut Vec<AutomationRuleError>,
) -> Result<()> {
    for entry in scan_task_metadata(base, errors)? {
        if needs_delivery(&entry.metadata) {
            entry.observe(errors)?;
        }
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum AutomationTaskDisposition {
    Inactive,
    AwaitingRecovery,
    OccupiesSlot,
    Recoverable,
    MissingManifest,
}

impl AutomationTaskDisposition {
    fn classify(status: TaskStatus, launch_manifest_exists: bool) -> Self {
        match status {
            TaskStatus::Queued if !launch_manifest_exists => Self::MissingManifest,
            TaskStatus::Queued | TaskStatus::Running | TaskStatus::WaitingForDependencies => {
                if launch_manifest_exists {
                    Self::Recoverable
                } else {
                    Self::OccupiesSlot
                }
            }
            TaskStatus::Stopped => {
                if launch_manifest_exists {
                    Self::Recoverable
                } else {
                    Self::Inactive
                }
            }
            TaskStatus::Backlog
            | TaskStatus::WaitingForUser
            | TaskStatus::CompletedPendingDelivery => Self::OccupiesSlot,
            TaskStatus::Blocked => Self::AwaitingRecovery,
            TaskStatus::Failed | TaskStatus::Completed => Self::Inactive,
        }
    }
}

pub(super) struct PendingTask {
    pub(super) store: ArtifactStore,
    pub(super) metadata: TaskMetadata,
    pub(super) lock: TaskExecutionLock,
    pub(super) manifest: Result<TuiLaunchManifest>,
}

#[derive(Default)]
pub(super) struct AutomationTaskSummary {
    // Reservations that cannot be used for this cycle's execution batch.
    pub(super) reserved: usize,
    pub(super) unfinished_rule_ids: BTreeSet<String>,
    pub(super) pending: Vec<PendingTask>,
    pub(super) live_owners: Vec<(Uuid, AutomationTaskSource)>,
    pub(super) errors: Vec<AutomationRuleError>,
    serial_deferred: bool,
}

impl AutomationTaskSummary {
    pub(super) fn serial_skip_reason(&mut self, serial: bool) -> Option<&'static str> {
        self.serial_deferred |= serial && !self.live_owners.is_empty();
        self.serial_deferred
            .then_some("automation serial execution deferred while another task is running")
    }
}

fn report_gate_error(
    metadata: &TaskMetadata,
    error: anyhow::Error,
    errors: &mut Vec<AutomationRuleError>,
) {
    errors.push(AutomationRuleError::new(
        "task_delivery_reconciliation",
        format!(
            "checking delivery for task {} at {} failed: {error:#}",
            metadata.id, metadata.target
        ),
        None,
    ));
}

pub(super) fn assess_automation_tasks(
    tasks: &[TaskMetadataEntry],
) -> Result<AutomationTaskSummary> {
    use AutomationTaskDisposition::*;

    let mut summary = AutomationTaskSummary::default();
    let mut queues = std::collections::BTreeMap::new();
    for entry in tasks {
        if let Ok(base) = task_base_from_task_dir(&entry.task_dir, entry.metadata.id) {
            let items = match queues.entry(base.clone()) {
                std::collections::btree_map::Entry::Occupied(entry) => entry.into_mut(),
                std::collections::btree_map::Entry::Vacant(entry) => {
                    entry.insert(QueueStore::new(base.clone()).list_items_for_drain()?)
                }
            };
            if let Err(error) = crate::checkout_gate::reconcile(&base, &entry.metadata, items) {
                report_gate_error(&entry.metadata, error, &mut summary.errors);
                if needs_delivery(&entry.metadata) {
                    if let Some(source) = &entry.metadata.automation_source {
                        summary.unfinished_rule_ids.insert(source.rule_id.clone());
                    }
                    continue;
                }
            }
        }
        if entry.metadata.automation_source.is_none() && !needs_delivery(&entry.metadata) {
            continue;
        }
        let Some(ObservedTask {
            store,
            metadata,
            lock,
        }) = entry.observe(&mut summary.errors)?
        else {
            continue;
        };
        let Some(source) = metadata.automation_source.as_ref() else {
            continue;
        };
        // A manual resume can own even a stopped, blocked or terminal task
        // before publishing its new status or creating a manifest.
        let Some(lock) = lock else {
            summary.unfinished_rule_ids.insert(source.rule_id.clone());
            summary.reserved += 1;
            summary.serial_deferred |= metadata.serial
                || metadata
                    .runtime_options
                    .as_ref()
                    .is_some_and(|options| options.is_serial());
            summary.live_owners.push((metadata.id, source.clone()));
            continue;
        };
        if metadata.automatic_split_recovery().is_some() {
            summary.unfinished_rule_ids.insert(source.rule_id.clone());
            summary.live_owners.push((metadata.id, source.clone()));
            continue;
        }
        let disposition = AutomationTaskDisposition::classify(
            metadata.status,
            tui_launch_manifest_path(store.root()).try_exists()?,
        );
        if disposition == Inactive {
            continue;
        }
        summary.unfinished_rule_ids.insert(source.rule_id.clone());
        if metadata.in_plan_group() {
            summary.live_owners.push((metadata.id, source.clone()));
            continue;
        }
        if disposition == AwaitingRecovery {
            continue;
        }
        let manifest = match disposition {
            OccupiesSlot => {
                summary.reserved += 1;
                continue;
            }
            MissingManifest => Err(anyhow!("missing launch manifest")),
            Recoverable => match read_tui_launch_manifest(store.root()) {
                Ok(manifest) => Ok(manifest),
                Err(error) if error.is::<NewerLaunchManifest>() => {
                    summary.reserved += 1;
                    Err(error)
                }
                Err(error) if error.is::<std::io::Error>() => return Err(error),
                Err(error) => Err(error.context("malformed launch manifest")),
            },
            Inactive | AwaitingRecovery => unreachable!(),
        };
        summary.pending.push(PendingTask {
            store,
            metadata,
            lock,
            manifest,
        });
    }
    summary
        .pending
        .sort_by_key(|task| (task.metadata.created_at, task.metadata.id));
    Ok(summary)
}

fn report_identity_mismatch(
    metadata: &TaskMetadata,
    task_dir: &Utf8Path,
    errors: &mut Vec<AutomationRuleError>,
) {
    let source = metadata.automation_source.as_ref();
    let error = AutomationRuleError::new(
        source.map_or("task_metadata", |source| &source.rule_id),
        format!(
            "task directory {task_dir} does not match task id {}",
            metadata.id
        ),
        source.map(|source| source.fire_key.clone()),
    );
    if !errors.contains(&error) {
        errors.push(error);
    }
}

#[cfg(test)]
pub(super) fn load_task_metadata(base: &Utf8Path) -> Result<Vec<TaskMetadataEntry>> {
    scan_task_metadata(base, &mut Vec::new())
}

pub(super) fn scan_task_metadata(
    base: &Utf8Path,
    errors: &mut Vec<AutomationRuleError>,
) -> Result<Vec<TaskMetadataEntry>> {
    let tasks_dir = tasks_root(base);
    if !tasks_dir.try_exists()? {
        return Ok(Vec::new());
    }
    let mut tasks = Vec::new();
    for entry in fs::read_dir(&tasks_dir).with_context(|| format!("reading {tasks_dir}"))? {
        let entry = entry?;
        if !entry.file_type()?.is_dir() {
            continue;
        }
        let task_dir = Utf8PathBuf::from_path_buf(entry.path())
            .map_err(|path| anyhow!("task path is not UTF-8: {}", path.display()))?;
        let metadata_path = task_metadata_path(&task_dir);
        if !metadata_path.try_exists()? {
            continue;
        }
        // A sharing violation or other read failure makes capacity unknown.
        // Never quarantine a record on the basis of a failed read.
        let metadata = match crate::artifacts::read_task_for_scan(&metadata_path) {
            Ok(metadata) => metadata,
            Err(error) if error.is::<crate::artifacts::UnsupportedRecord>() => {
                let value: serde_json::Value = crate::artifacts::read_json(&metadata_path)?;
                let Some(rule_id) = value
                    .pointer("/automation_source/rule_id")
                    .and_then(|id| id.as_str())
                    .filter(|id| !id.trim().is_empty())
                else {
                    return Err(error
                        .context("automation launches paused because task ownership is unknown"));
                };
                if !errors.iter().any(|e| {
                    e.rule_id == rule_id
                        && e.message.contains(metadata_path.parent().unwrap().as_str())
                }) {
                    errors.push(AutomationRuleError {
                        rule_id: rule_id.to_owned(),
                        message: format!("{error:#}"),
                        fire_key: None,
                    });
                }
                continue;
            }
            Err(error) => return Err(error),
        };
        tasks.push(TaskMetadataEntry { metadata, task_dir });
    }
    Ok(tasks)
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::{Duration, OffsetDateTime};

    use crate::artifacts::{ArtifactStore, AutomationTaskSource, AutomationTriggerKind};
    use crate::automation::test_support::prepared_automation_task;

    fn task_without_manifest(
        root: &Utf8Path,
        rule_id: Option<&str>,
        status: TaskStatus,
        created_at: OffsetDateTime,
    ) -> TaskMetadataEntry {
        let mut metadata = TaskMetadata::new(
            "ask",
            root.to_path_buf(),
            None,
            crate::artifacts::TaskKind::Workflow,
            1,
        );
        metadata.status = status;
        metadata.created_at = created_at;
        metadata.updated_at = created_at;
        metadata.automation_source = rule_id.map(|rule_id| AutomationTaskSource {
            rule_id: rule_id.to_owned(),
            trigger_kind: AutomationTriggerKind::Schedule,
            fire_key: format!("{rule_id}:fire:{}", metadata.id),
            fired_at: created_at,
            tracker_issue: None,
        });
        let store = ArtifactStore::create(root, &metadata).unwrap();
        TaskMetadataEntry {
            metadata,
            task_dir: store.root().to_path_buf(),
        }
    }

    #[test]
    fn automatic_split_keeps_unfinished_fire_key_without_unattended_recovery() {
        let (_temp, root) = crate::test_support::temp_git_repo();
        for status in [
            TaskStatus::Blocked,
            TaskStatus::Queued,
            TaskStatus::Running,
            TaskStatus::Stopped,
        ] {
            let mut entry =
                task_without_manifest(&root, Some("rule"), status, OffsetDateTime::now_utc());
            entry.metadata.mark_test_split_failure();
            let store = ArtifactStore::open(&root, entry.metadata.id).unwrap();
            store.replace_metadata(&entry.metadata).unwrap();
            let summary = assess_automation_tasks(&[entry]).unwrap();
            assert!(summary.unfinished_rule_ids.contains("rule"));
            assert_eq!(summary.live_owners.len(), 1);
            assert!(summary.pending.is_empty());
            assert_eq!(store.read_metadata().unwrap().status, status);
        }
    }

    #[test]
    fn checkout_gate_assessment_isolates_missing_targets_and_migrates_manual_work() {
        let (_workspace, root) = crate::test_support::temp_git_repo();
        let (_checkout, target) = crate::test_support::temp_git_repo();
        let now = OffsetDateTime::now_utc();
        let mut missing =
            task_without_manifest(&root, None, TaskStatus::CompletedPendingDelivery, now);
        missing.metadata.target = root.join("deleted");
        ArtifactStore::open(&root, missing.metadata.id)
            .unwrap()
            .replace_metadata(&missing.metadata)
            .unwrap();
        let mut manual = task_without_manifest(&root, None, TaskStatus::Completed, now);
        let manual_id = manual.metadata.id;
        let store = ArtifactStore::open(&root, manual.metadata.id).unwrap();
        store.write_final_patch(b"pending changes").unwrap();
        crate::queue::enqueue_task_commit(&root, manual.metadata.id, "final").unwrap();
        // Simulate a legacy queue item with no gate at its target.
        manual.metadata.target = target.clone();
        store.replace_metadata(&manual.metadata).unwrap();
        let summary = assess_automation_tasks(&[missing, manual]).unwrap();
        assert!(!summary.errors.is_empty());
        assert!(
            crate::checkout_gate::live_owner_ids(&target, &target)
                .unwrap()
                .contains(&manual_id)
        );
    }

    #[test]
    fn checkout_gate_invalid_patch_keeps_automation_delivery_pending() {
        let (_temp, root) = crate::test_support::temp_git_repo();
        let mut metadata = task_without_manifest(
            &root,
            Some("schedule"),
            TaskStatus::CompletedPendingDelivery,
            OffsetDateTime::now_utc(),
        )
        .metadata;
        let store = ArtifactStore::open(&root, metadata.id).unwrap();
        fs::create_dir_all(store.final_patch_path()).unwrap();
        crate::checkout_gate::register(&root, &metadata).unwrap();
        assert!(reconcile_delivery(&root, &store, &mut metadata, &mut vec![]).is_err());
        assert_eq!(
            store.read_metadata().unwrap().status,
            TaskStatus::CompletedPendingDelivery
        );
        assert!(crate::checkout_gate::owns(&root, &metadata).unwrap());
    }

    #[test]
    fn chat_worktree_reserves_borrowed_task_without_stopping_automation() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let now = OffsetDateTime::now_utc();
        let borrowed = task_without_manifest(&root, Some("borrowed"), TaskStatus::Stopped, now);
        let other = task_without_manifest(&root, Some("other"), TaskStatus::Running, now);
        crate::artifacts::write_json(
            borrowed.task_dir.join("interactive-owner.json"),
            &uuid::Uuid::new_v4(),
        )
        .unwrap();
        let summary = assess_automation_tasks(&[borrowed, other]).unwrap();
        assert_eq!(summary.reserved, 2);
        assert_eq!(
            summary.unfinished_rule_ids,
            BTreeSet::from(["borrowed".to_owned(), "other".to_owned()])
        );
    }

    #[test]
    fn summarizes_occupied_recovery_and_rule_state_in_one_pass() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let now = OffsetDateTime::from_unix_timestamp(1_700_000_000).unwrap();
        prepared_automation_task(
            &root,
            "repeated",
            AutomationTriggerKind::Schedule,
            "repeated:queued",
            now,
            now,
            TaskStatus::Queued,
        );
        prepared_automation_task(
            &root,
            "repeated",
            AutomationTriggerKind::Schedule,
            "repeated:stopped",
            now,
            now + Duration::seconds(1),
            TaskStatus::Stopped,
        );
        let mut tasks = load_task_metadata(&root).unwrap();
        tasks.push(task_without_manifest(
            &root,
            Some("unrecoverable"),
            TaskStatus::Running,
            now + Duration::seconds(2),
        ));
        tasks.push(task_without_manifest(
            &root,
            Some("finished-stopped"),
            TaskStatus::Stopped,
            now + Duration::seconds(3),
        ));
        tasks.push(task_without_manifest(
            &root,
            None,
            TaskStatus::Running,
            now + Duration::seconds(4),
        ));

        let summary = assess_automation_tasks(&tasks).unwrap();

        assert_eq!(summary.pending.len(), 2);
        assert_eq!(summary.reserved, 1);
        assert_eq!(
            summary.unfinished_rule_ids,
            BTreeSet::from(["repeated".to_owned(), "unrecoverable".to_owned()])
        );
    }

    #[test]
    fn classifies_every_task_status_with_and_without_launch_manifest() {
        use AutomationTaskDisposition::*;

        let cases = [
            (TaskStatus::Backlog, OccupiesSlot, OccupiesSlot),
            (TaskStatus::Queued, MissingManifest, Recoverable),
            (TaskStatus::Running, OccupiesSlot, Recoverable),
            (
                TaskStatus::WaitingForDependencies,
                OccupiesSlot,
                Recoverable,
            ),
            (TaskStatus::WaitingForUser, OccupiesSlot, OccupiesSlot),
            (TaskStatus::Blocked, AwaitingRecovery, AwaitingRecovery),
            (TaskStatus::Stopped, Inactive, Recoverable),
            (TaskStatus::Failed, Inactive, Inactive),
            (
                TaskStatus::CompletedPendingDelivery,
                OccupiesSlot,
                OccupiesSlot,
            ),
            (TaskStatus::Completed, Inactive, Inactive),
        ];

        for (status, without_manifest, with_manifest) in cases {
            assert_eq!(
                AutomationTaskDisposition::classify(status, false),
                without_manifest,
                "status {status:?} without launch manifest"
            );
            assert_eq!(
                AutomationTaskDisposition::classify(status, true),
                with_manifest,
                "status {status:?} with launch manifest"
            );
        }
    }
}
