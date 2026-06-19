use std::collections::{BTreeMap, BTreeSet};
use std::fs;

use anyhow::{Context, Result, bail};
use camino::Utf8Path;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::artifacts::{
    ArtifactStore, StepStatus, TaskKind, TaskMetadata, TaskStatus, task_metadata_path, tasks_root,
};
use crate::harness_config::load_validated_forgra_config;
use crate::launch_manifest::{resume_tui_launch_manifest, write_tui_launch_manifest};
use crate::task_options::restore_task_options;
use crate::tui::tui_workspace_lock_is_held;
use crate::workflows::types::{StepKind, ToolSpec};

const HISTORY_KIND: &str = "task_checks_migration";

#[derive(Debug, Clone, Copy)]
pub(crate) struct TaskChecksMigrationOptions {
    pub apply: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct TaskChecksMigrationReport {
    pub applied: bool,
    pub scanned: usize,
    pub updated: usize,
    pub reset: usize,
    pub requeued: usize,
    pub skipped: usize,
}

#[derive(Debug)]
struct PlannedTaskMigration {
    store: ArtifactStore,
    metadata: TaskMetadata,
    old_commands: BTreeMap<String, Option<Vec<Vec<String>>>>,
    reset_steps: Vec<String>,
    commands_changed: bool,
    reset: bool,
    requeued: bool,
}

pub(crate) fn migrate_all_unfinished_checks_from_queue_config(
    base: &Utf8Path,
    options: TaskChecksMigrationOptions,
) -> Result<TaskChecksMigrationReport> {
    if tui_workspace_lock_is_held(base)? {
        bail!("refusing task checks migration while the TUI workspace lock is held");
    }

    let stores = scan_task_stores(base)?;
    let mut loaded = Vec::with_capacity(stores.len());
    for store in stores {
        let metadata = store.read_metadata()?;
        loaded.push((store, metadata));
    }
    let mut execution_locks = Vec::new();
    for (store, metadata) in &loaded {
        if !matches!(&metadata.kind, TaskKind::Workflow) {
            continue;
        }
        let Some(lock) = store.try_acquire_execution_lock()? else {
            bail!(
                "refusing task checks migration while workflow task '{}' has an active execution owner",
                metadata.id
            );
        };
        execution_locks.push(lock);
    }
    if let Some((_, running)) = loaded.iter().find(|(_, metadata)| {
        matches!(&metadata.kind, TaskKind::Workflow) && metadata.status == TaskStatus::Running
    }) {
        bail!(
            "refusing task checks migration while workflow task '{}' is running",
            running.id
        );
    }

    let commands = load_validated_forgra_config(base)?.queue.checks;
    let scanned = loaded.len();
    let mut skipped = 0;
    let mut planned = Vec::new();
    for (store, metadata) in loaded {
        match plan_task_migration(store, metadata, &commands)? {
            Some(migration) => planned.push(migration),
            None => skipped += 1,
        }
    }

    let report = TaskChecksMigrationReport {
        applied: options.apply,
        scanned,
        updated: planned.len(),
        reset: planned.iter().filter(|task| task.reset).count(),
        requeued: planned.iter().filter(|task| task.requeued).count(),
        skipped,
    };
    if options.apply {
        for migration in planned {
            apply_task_migration(migration, &commands)?;
        }
    }
    drop(execution_locks);
    Ok(report)
}

fn scan_task_stores(base: &Utf8Path) -> Result<Vec<ArtifactStore>> {
    let root = tasks_root(base);
    if !root.exists() {
        return Ok(Vec::new());
    }
    let mut ids = Vec::new();
    for entry in fs::read_dir(&root).with_context(|| format!("reading task directory {root}"))? {
        let entry = entry.with_context(|| format!("reading task directory entry under {root}"))?;
        if !entry.file_type()?.is_dir() {
            continue;
        }
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        let Ok(id) = Uuid::parse_str(&name) else {
            continue;
        };
        let path = camino::Utf8PathBuf::from_path_buf(entry.path())
            .map_err(|path| anyhow::anyhow!("task path is not UTF-8: {}", path.display()))?;
        if task_metadata_path(&path).is_file() {
            ids.push(id);
        }
    }
    ids.sort_unstable();
    ids.into_iter()
        .map(|id| ArtifactStore::open(base, id))
        .collect()
}

fn plan_task_migration(
    store: ArtifactStore,
    mut metadata: TaskMetadata,
    commands: &[Vec<String>],
) -> Result<Option<PlannedTaskMigration>> {
    if !matches!(&metadata.kind, TaskKind::Workflow) || !migration_status(metadata.status) {
        return Ok(None);
    }
    let Some(graph) = metadata.graph.clone() else {
        return Ok(None);
    };
    let check_steps = graph
        .steps()
        .iter()
        .filter(|step| {
            matches!(
                &step.kind,
                StepKind::Tool {
                    tool: ToolSpec::RunChecks { .. }
                }
            )
        })
        .map(|step| step.id.clone())
        .collect::<Vec<_>>();
    if check_steps.is_empty() {
        return Ok(None);
    }

    let mut options = restore_task_options(&metadata);
    let old_commands = check_steps
        .iter()
        .map(|step_id| {
            (
                step_id.clone(),
                options
                    .run_check_commands_for_step(step_id)
                    .map(<[Vec<String>]>::to_vec),
            )
        })
        .collect::<BTreeMap<_, _>>();
    let replacements = check_steps
        .iter()
        .map(|step_id| (step_id.clone(), commands.to_vec()))
        .collect::<BTreeMap<_, _>>();
    let commands_changed = old_commands
        .iter()
        .any(|(step_id, old)| old.as_deref() != replacements.get(step_id).map(Vec::as_slice));
    if commands_changed {
        options.replace_run_check_commands_for_steps(replacements);
        metadata.runtime_options = Some(options);
    }

    let mut reset_steps = BTreeSet::new();
    for check_step in &check_steps {
        reset_steps.extend(graph.descendant_step_ids_inclusive(check_step)?);
    }
    let reset_steps = reset_steps.into_iter().collect::<Vec<_>>();
    let reset = reset_steps.iter().any(|step_id| {
        metadata.step(step_id).is_some_and(|step| {
            step.status != StepStatus::Pending
                || step.artifact.is_some()
                || step.patch.is_some()
                || step.pending_question.is_some()
                || step.error.is_some()
                || step.started_at.is_some()
                || step.completed_at.is_some()
                || !step.auxiliary_artifacts.is_empty()
                || step.latest_harness_invocation.is_some()
        })
    });
    if reset {
        for step_id in &reset_steps {
            if let Some(step) = metadata.steps.iter_mut().find(|step| step.id == *step_id) {
                step.reset_for_retry();
                step.auxiliary_artifacts.clear();
                step.latest_harness_invocation = None;
            }
        }
    }

    let requeued = metadata.status != TaskStatus::Queued;
    if requeued {
        metadata.set_status(TaskStatus::Queued);
    } else if commands_changed || reset {
        metadata.touch();
    }
    if !(commands_changed || reset || requeued) {
        return Ok(None);
    }

    Ok(Some(PlannedTaskMigration {
        store,
        metadata,
        old_commands,
        reset_steps,
        commands_changed,
        reset,
        requeued,
    }))
}

fn migration_status(status: TaskStatus) -> bool {
    matches!(
        status,
        TaskStatus::Backlog
            | TaskStatus::Queued
            | TaskStatus::WaitingForDependencies
            | TaskStatus::WaitingForUser
            | TaskStatus::Blocked
            | TaskStatus::Stopped
            | TaskStatus::Failed
    )
}

fn apply_task_migration(migration: PlannedTaskMigration, commands: &[Vec<String>]) -> Result<()> {
    let options = restore_task_options(&migration.metadata);
    let manifest = resume_tui_launch_manifest(migration.store.root(), options)?;
    write_tui_launch_manifest(migration.store.root(), &manifest)?;
    migration
        .store
        .replace_metadata_and_sync_parent_subtask(&migration.metadata)?;
    let audit = serde_json::json!({
        "commands_changed": migration.commands_changed,
        "old_commands": migration.old_commands,
        "new_commands": commands,
        "reset_steps": if migration.reset { migration.reset_steps } else { Vec::new() },
        "requeued": migration.requeued,
    });
    migration
        .store
        .append_history_event(HISTORY_KIND, &serde_json::to_string_pretty(&audit)?, None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::artifacts::{
        TaskKind, TaskMetadata, TaskParentSubtask, TaskStorageLayout, TaskSubtaskRef, TaskSubtasks,
        write_json,
    };
    use crate::launch_manifest::{
        TuiLaunchOperation, read_tui_launch_manifest, tui_launch_manifest_path,
    };
    use crate::task_options::TaskOptions;
    use crate::workflows::types::{
        CollectPatchResult, RunChecksResult, Step, StepMode, ToolSpec, WorkflowGraph,
    };
    use camino::Utf8PathBuf;

    fn seed_config(root: &Utf8Path, commands: &[Vec<&str>]) {
        let commands = commands
            .iter()
            .map(|command| {
                command
                    .iter()
                    .map(|arg| (*arg).to_owned())
                    .collect::<Vec<_>>()
            })
            .collect::<Vec<_>>();
        write_json(
            root.join(".forgra/config.json"),
            &serde_json::json!({ "queue": { "checks": commands } }),
        )
        .unwrap();
    }

    fn seed_task(root: &Utf8Path, status: TaskStatus, old: &[&str]) -> ArtifactStore {
        let implement = Step::tool::<CollectPatchResult>(
            "implement",
            ToolSpec::CollectPatch,
            Vec::new(),
            StepMode::Mutating,
        )
        .unwrap();
        let checks = Step::tool::<RunChecksResult>(
            "checks",
            ToolSpec::RunChecks {
                commands: vec![vec!["old".to_owned()]],
            },
            Vec::new(),
            StepMode::ReadOnly,
        )
        .unwrap();
        let after = Step::tool::<RunChecksResult>(
            "after",
            ToolSpec::RunChecks { commands: vec![] },
            vec!["checks".to_owned()],
            StepMode::ReadOnly,
        )
        .unwrap();
        let graph = WorkflowGraph::new(vec![implement, checks, after]).unwrap();
        let mut metadata =
            TaskMetadata::new("workflow", root.to_path_buf(), None, TaskKind::Workflow, 1);
        metadata.storage_layout = TaskStorageLayout::ExecutionV1;
        metadata.status = status;
        metadata.steps = graph
            .steps()
            .iter()
            .map(crate::artifacts::StepTaskMetadata::pending)
            .collect();
        metadata.graph = Some(graph);
        metadata.runtime_options = Some(
            TaskOptions::with_run_check_commands([
                (
                    "checks".to_owned(),
                    vec![old.iter().map(|arg| (*arg).to_owned()).collect()],
                ),
                ("after".to_owned(), vec![vec!["other".to_owned()]]),
                ("unrelated".to_owned(), vec![vec!["keep".to_owned()]]),
            ])
            .with_labels(["preserved".to_owned()]),
        );
        ArtifactStore::create(root, &metadata).unwrap()
    }

    #[test]
    fn dry_run_apply_and_rerun_are_audited_and_idempotent() {
        let temp = tempfile::tempdir().unwrap();
        let root = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
        seed_config(&root, &[vec!["cargo", "test"]]);
        let store = seed_task(&root, TaskStatus::Stopped, &["cargo", "old"]);
        let mut metadata = store.read_metadata().unwrap();
        metadata
            .step_mut("checks")
            .unwrap()
            .mark_failed("failed".to_owned());
        metadata
            .step_mut("after")
            .unwrap()
            .mark_completed("output.json".to_owned());
        metadata
            .step_mut("implement")
            .unwrap()
            .mark_completed("implementation.patch".to_owned());
        store.replace_metadata(&metadata).unwrap();

        let dry = migrate_all_unfinished_checks_from_queue_config(
            &root,
            TaskChecksMigrationOptions { apply: false },
        )
        .unwrap();
        assert_eq!((dry.updated, dry.reset, dry.requeued), (1, 1, 1));
        assert_eq!(store.read_metadata().unwrap().status, TaskStatus::Stopped);

        let applied = migrate_all_unfinished_checks_from_queue_config(
            &root,
            TaskChecksMigrationOptions { apply: true },
        )
        .unwrap();
        assert_eq!(
            (applied.updated, applied.reset, applied.requeued),
            (1, 1, 1)
        );
        let migrated = store.read_metadata().unwrap();
        assert_eq!(migrated.status, TaskStatus::Queued);
        assert_eq!(migrated.step("checks").unwrap().status, StepStatus::Pending);
        assert_eq!(migrated.step("after").unwrap().status, StepStatus::Pending);
        assert_eq!(
            migrated.step("implement").unwrap().status,
            StepStatus::Completed
        );
        assert_eq!(
            migrated.step("implement").unwrap().artifact.as_deref(),
            Some("implementation.patch")
        );
        let options = restore_task_options(&migrated);
        assert_eq!(options.labels(), &["preserved"]);
        assert_eq!(
            options.run_check_commands_for_step("checks"),
            Some(&[vec!["cargo".to_owned(), "test".to_owned()]][..])
        );
        assert_eq!(
            options.run_check_commands_for_step("after"),
            Some(&[vec!["cargo".to_owned(), "test".to_owned()]][..])
        );
        assert_eq!(
            options.run_check_commands_for_step("unrelated"),
            Some(&[vec!["keep".to_owned()]][..])
        );
        let manifest = read_tui_launch_manifest(store.root()).unwrap();
        let TuiLaunchOperation::Resume {
            options: manifest_options,
        } = manifest.operation
        else {
            panic!("migrated task should have a resume launch manifest");
        };
        assert_eq!(
            manifest_options.run_check_commands_for_step("checks"),
            Some(&[vec!["cargo".to_owned(), "test".to_owned()]][..])
        );
        assert!(store.root().join("history/event-0001.json").is_file());

        let rerun = migrate_all_unfinished_checks_from_queue_config(
            &root,
            TaskChecksMigrationOptions { apply: true },
        )
        .unwrap();
        assert_eq!((rerun.updated, rerun.reset, rerun.requeued), (0, 0, 0));
        assert_eq!(rerun.skipped, 1);
    }

    #[test]
    fn completed_tasks_are_skipped_and_running_workflows_refuse_the_batch() {
        let temp = tempfile::tempdir().unwrap();
        let root = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
        seed_config(&root, &[vec!["cargo", "test"]]);
        seed_task(&root, TaskStatus::Completed, &["old"]);
        let running = seed_task(&root, TaskStatus::Running, &["old"]);

        let error = migrate_all_unfinished_checks_from_queue_config(
            &root,
            TaskChecksMigrationOptions { apply: true },
        )
        .unwrap_err();
        assert!(error.to_string().contains("is running"));
        assert_eq!(running.read_metadata().unwrap().status, TaskStatus::Running);
    }

    #[test]
    fn migrates_every_unfinished_status_and_skips_delivery_and_completed_states() {
        let temp = tempfile::tempdir().unwrap();
        let root = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
        seed_config(&root, &[vec!["cargo", "test"]]);
        for status in [
            TaskStatus::Backlog,
            TaskStatus::Queued,
            TaskStatus::WaitingForDependencies,
            TaskStatus::WaitingForUser,
            TaskStatus::Blocked,
            TaskStatus::Stopped,
            TaskStatus::Failed,
            TaskStatus::CompletedPendingDelivery,
            TaskStatus::Completed,
        ] {
            seed_task(&root, status, &["old"]);
        }

        let report = migrate_all_unfinished_checks_from_queue_config(
            &root,
            TaskChecksMigrationOptions { apply: false },
        )
        .unwrap();

        assert_eq!(report.scanned, 9);
        assert_eq!(report.updated, 7);
        assert_eq!(report.skipped, 2);
        assert_eq!(report.requeued, 6);
    }

    #[test]
    fn held_tui_lock_refuses_before_task_changes() {
        use std::fs::OpenOptions;

        let temp = tempfile::tempdir().unwrap();
        let root = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
        seed_config(&root, &[vec!["cargo", "test"]]);
        let store = seed_task(&root, TaskStatus::Stopped, &["old"]);
        let path = root.join(".forgra/tui-owner.lock");
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(path)
            .unwrap();
        file.lock().unwrap();

        let error = migrate_all_unfinished_checks_from_queue_config(
            &root,
            TaskChecksMigrationOptions { apply: true },
        )
        .unwrap_err();

        assert!(error.to_string().contains("TUI workspace lock"));
        assert_eq!(store.read_metadata().unwrap().status, TaskStatus::Stopped);
        file.unlock().unwrap();
    }

    #[test]
    fn active_dependency_waiting_execution_refuses_before_task_changes() {
        let temp = tempfile::tempdir().unwrap();
        let root = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
        seed_config(&root, &[vec!["cargo", "test"]]);
        let store = seed_task(&root, TaskStatus::WaitingForDependencies, &["old"]);
        let _execution_lock = store.acquire_execution_lock().unwrap();

        let error = migrate_all_unfinished_checks_from_queue_config(
            &root,
            TaskChecksMigrationOptions { apply: true },
        )
        .unwrap_err();

        assert!(error.to_string().contains("active execution owner"));
        assert_eq!(
            store.read_metadata().unwrap().status,
            TaskStatus::WaitingForDependencies
        );
        assert!(!tui_launch_manifest_path(store.root()).exists());
    }

    #[test]
    fn requeued_subtask_updates_parent_aggregate_status() {
        let temp = tempfile::tempdir().unwrap();
        let root = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
        seed_config(&root, &[vec!["cargo", "test"]]);

        let mut parent = TaskMetadata::new(
            "__subtask_group",
            root.clone(),
            None,
            TaskKind::SubtaskGroup {
                title: "parent".to_owned(),
            },
            1,
        );
        parent.status = TaskStatus::Failed;
        let parent_store = ArtifactStore::create(&root, &parent).unwrap();

        let child_store = seed_task(&root, TaskStatus::Failed, &["old"]);
        let mut child = child_store.read_metadata().unwrap();
        child.parent_subtask = Some(TaskParentSubtask {
            parent_task_id: parent.id,
            index: 1,
            total: 1,
            title: "child".to_owned(),
            previous_sibling_id: None,
        });
        child_store.replace_metadata(&child).unwrap();
        parent.subtasks = Some(TaskSubtasks {
            parallel: false,
            children: vec![TaskSubtaskRef {
                task_id: child.id,
                index: 1,
                title: "child".to_owned(),
            }],
        });
        parent_store.replace_metadata(&parent).unwrap();

        migrate_all_unfinished_checks_from_queue_config(
            &root,
            TaskChecksMigrationOptions { apply: true },
        )
        .unwrap();

        assert_eq!(
            child_store.read_metadata().unwrap().status,
            TaskStatus::Queued
        );
        assert_eq!(
            parent_store.read_metadata().unwrap().status,
            TaskStatus::Queued
        );
    }
}
