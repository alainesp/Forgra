use std::collections::BTreeSet;
use std::fs;

use anyhow::{Context, Result, anyhow};
use camino::{Utf8Path, Utf8PathBuf};
use serde_json::Value;

use crate::artifacts::{
    TaskMetadata, TaskStatus, forgra_root, read_execution_task_metadata_or_quarantine, read_json,
    task_metadata_path, tasks_root,
};
use crate::launch_manifest::tui_launch_manifest_path;

pub(super) struct TaskMetadataEntry {
    pub(super) metadata: TaskMetadata,
    pub(super) task_dir: Utf8PathBuf,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum AutomationTaskDisposition {
    Inactive,
    OccupiesSlot,
    Recoverable,
}

impl AutomationTaskDisposition {
    fn classify(status: TaskStatus, launch_manifest_exists: bool) -> Self {
        match status {
            TaskStatus::Queued
            | TaskStatus::Running
            | TaskStatus::WaitingForDependencies
            | TaskStatus::Blocked => {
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
            TaskStatus::Failed | TaskStatus::Completed => Self::Inactive,
        }
    }
}

pub(super) struct AutomationTaskSummary {
    pub(super) occupied_count: usize,
    pub(super) unrecoverable_occupied_count: usize,
    pub(super) unfinished_rule_ids: BTreeSet<String>,
}

pub(super) fn summarize_automation_tasks(tasks: &[TaskMetadataEntry]) -> AutomationTaskSummary {
    let mut summary = AutomationTaskSummary {
        occupied_count: 0,
        unrecoverable_occupied_count: 0,
        unfinished_rule_ids: BTreeSet::new(),
    };
    for entry in tasks
        .iter()
        .filter(|entry| entry.metadata.automation_source.is_some())
    {
        match automation_task_disposition(entry) {
            AutomationTaskDisposition::Inactive => continue,
            AutomationTaskDisposition::OccupiesSlot => {
                summary.occupied_count += 1;
                summary.unrecoverable_occupied_count += 1;
            }
            AutomationTaskDisposition::Recoverable => summary.occupied_count += 1,
        }
        if let Some(source) = entry.metadata.automation_source.as_ref() {
            summary.unfinished_rule_ids.insert(source.rule_id.clone());
        }
    }
    summary
}

pub(super) fn load_task_metadata(base: &Utf8Path) -> Result<Vec<TaskMetadataEntry>> {
    let tasks_dir = tasks_root(base);
    if !tasks_dir.exists() {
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
        if metadata_path.exists() {
            let Some(metadata) =
                read_execution_task_metadata_or_quarantine(&metadata_path, "task metadata")
            else {
                continue;
            };
            tasks.push(TaskMetadataEntry { metadata, task_dir });
        }
    }
    Ok(tasks)
}

pub(super) fn read_remote_push_after_task_delivery(base: &Utf8Path) -> bool {
    let path = forgra_root(base).join("tui.json");
    let Ok(value) = read_json::<Value>(&path) else {
        return false;
    };
    value
        .get("git")
        .and_then(|git| git.get("remote_push_after_task_delivery"))
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

fn automation_task_has_launch_manifest(entry: &TaskMetadataEntry) -> bool {
    tui_launch_manifest_path(&entry.task_dir).exists()
}

pub(super) fn automation_task_disposition(entry: &TaskMetadataEntry) -> AutomationTaskDisposition {
    AutomationTaskDisposition::classify(
        entry.metadata.status,
        automation_task_has_launch_manifest(entry),
    )
}

pub(super) fn automation_task_has_recoverable_manifest(entry: &TaskMetadataEntry) -> bool {
    automation_task_disposition(entry) == AutomationTaskDisposition::Recoverable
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
            github_issue: None,
        });
        let store = ArtifactStore::create(root, &metadata).unwrap();
        TaskMetadataEntry {
            metadata,
            task_dir: store.root().to_path_buf(),
        }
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

        let summary = summarize_automation_tasks(&tasks);

        assert_eq!(summary.occupied_count, 3);
        assert_eq!(summary.unrecoverable_occupied_count, 1);
        assert_eq!(
            summary.unfinished_rule_ids,
            BTreeSet::from(["repeated".to_owned(), "unrecoverable".to_owned()])
        );
    }

    #[test]
    fn classifies_every_task_status_with_and_without_launch_manifest() {
        use AutomationTaskDisposition::{Inactive, OccupiesSlot, Recoverable};

        let cases = [
            (TaskStatus::Backlog, OccupiesSlot, OccupiesSlot),
            (TaskStatus::Queued, OccupiesSlot, Recoverable),
            (TaskStatus::Running, OccupiesSlot, Recoverable),
            (
                TaskStatus::WaitingForDependencies,
                OccupiesSlot,
                Recoverable,
            ),
            (TaskStatus::WaitingForUser, OccupiesSlot, OccupiesSlot),
            (TaskStatus::Blocked, OccupiesSlot, Recoverable),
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
