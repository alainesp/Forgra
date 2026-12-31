use std::collections::BTreeSet;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use camino::Utf8Path;
use uuid::Uuid;

use crate::artifacts::{
    TaskDependencyMetadata, TaskMetadata, TaskStatus, read_task_dependency_metadata,
};
use crate::queue::QueueItemStatus;
use crate::task_delivery::{
    DeliveryChannel, TaskDeliveryState, classify_dependency_delivery_with_queue,
    load_dependency_queue_items,
};

pub(crate) const DEPENDENCY_POLL_INTERVAL: Duration = Duration::from_millis(250);

// Effective direct prerequisites for checkout-scoped admission. Serial
// predecessors are ephemeral scheduler input and are never persisted into
// `depends_on` or expanded transitively.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct EffectivePrerequisites {
    task_id: Uuid,
    prerequisites: BTreeSet<Uuid>,
}

impl EffectivePrerequisites {
    pub(crate) fn new(task_id: Uuid, depends_on: &[Uuid], serial_predecessors: &[Uuid]) -> Self {
        let mut prerequisites = depends_on
            .iter()
            .chain(serial_predecessors.iter())
            .copied()
            .collect::<BTreeSet<_>>();
        prerequisites.remove(&task_id);
        Self {
            task_id,
            prerequisites,
        }
    }

    pub(crate) fn from_metadata(metadata: &TaskMetadata, serial_predecessors: &[Uuid]) -> Self {
        Self::new(metadata.id, &metadata.depends_on, serial_predecessors)
    }

    pub(crate) fn durable(metadata: &TaskMetadata) -> Self {
        Self::from_metadata(metadata, &[])
    }

    pub(crate) fn task_id(&self) -> Uuid {
        self.task_id
    }

    pub(crate) fn contains(&self, task_id: Uuid) -> bool {
        self.prerequisites.contains(&task_id)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TaskDependencyState {
    Satisfied(String),
    Waiting(String),
    Problem(String),
}

// Older dependency blocks did not persist a reason. Reconstruct it in memory.
pub(crate) fn populate_dependency_blocker(base: &Utf8Path, metadata: &mut TaskMetadata) {
    if metadata.dependency_blocker.is_none()
        && metadata.worktree_recovery_error.is_none()
        && crate::task_runner::dependency_blocked_without_step_blockers(metadata)
    {
        let dependencies = evaluate_task_dependencies(base, metadata);
        metadata.dependency_blocker = Some(dependencies.problem_message().unwrap_or_else(|| {
            let ids = metadata
                .depends_on
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(", ");
            format!("Dependencies {ids}. Resume explicitly to continue.")
        }));
    }
}

impl TaskDependencyState {
    fn is_satisfied(&self) -> bool {
        matches!(self, Self::Satisfied(_))
    }

    fn problem(&self) -> Option<&str> {
        match self {
            Self::Problem(message) => Some(message),
            Self::Satisfied(_) | Self::Waiting(_) => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskDependencyStatus {
    pub task_id: Uuid,
    pub state: TaskDependencyState,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TaskDependencyEvaluation {
    pub dependencies: Vec<TaskDependencyStatus>,
}

impl TaskDependencyEvaluation {
    pub fn is_satisfied(&self) -> bool {
        self.dependencies
            .iter()
            .all(|dependency| dependency.state.is_satisfied())
    }

    pub fn problem_message(&self) -> Option<String> {
        self.dependencies.iter().find_map(|dependency| {
            dependency
                .state
                .problem()
                .map(|message| format!("dependency {} {message}", dependency.task_id))
        })
    }
}

pub fn validate_task_dependencies(
    base: &Utf8Path,
    target: &Utf8Path,
    task_id: Uuid,
    depends_on: &[Uuid],
) -> Result<()> {
    DependencyValidator::new(base, target, task_id).validate(depends_on)
}

pub fn evaluate_task_dependencies(
    base: &Utf8Path,
    metadata: &TaskMetadata,
) -> TaskDependencyEvaluation {
    if metadata.in_plan_group()
        && crate::task_runner::plan_subtasks::baseline(base, metadata).is_err()
    {
        return TaskDependencyEvaluation {
            dependencies: vec![TaskDependencyStatus {
                task_id: metadata.id,
                state: TaskDependencyState::Waiting("Waiting for Plan group".into()),
            }],
        };
    }
    let mut queue_items = None;
    let mut dependencies = Vec::with_capacity(metadata.depends_on.len());
    for dependency in &metadata.depends_on {
        dependencies.push(TaskDependencyStatus {
            task_id: *dependency,
            state: evaluate_one_dependency(base, metadata, *dependency, &mut queue_items),
        });
    }
    TaskDependencyEvaluation { dependencies }
}

struct DependencyValidator<'a> {
    base: &'a Utf8Path,
    target: &'a Utf8Path,
    new_task_id: Uuid,
    direct_dependencies: BTreeSet<Uuid>,
    visited: BTreeSet<Uuid>,
    stack: Vec<Uuid>,
}

impl<'a> DependencyValidator<'a> {
    fn new(base: &'a Utf8Path, target: &'a Utf8Path, new_task_id: Uuid) -> Self {
        Self {
            base,
            target,
            new_task_id,
            direct_dependencies: BTreeSet::new(),
            visited: BTreeSet::new(),
            stack: Vec::new(),
        }
    }

    fn validate(mut self, depends_on: &[Uuid]) -> Result<()> {
        self.validate_direct_dependencies(depends_on)?;
        for dependency in depends_on {
            self.validate_subgraph(*dependency)?;
        }
        Ok(())
    }

    fn validate_direct_dependencies(&mut self, depends_on: &[Uuid]) -> Result<()> {
        for dependency in depends_on {
            self.validate_direct_dependency(*dependency)?;
        }
        Ok(())
    }

    fn validate_direct_dependency(&mut self, dependency: Uuid) -> Result<()> {
        if !self.direct_dependencies.insert(dependency) {
            bail!("duplicate dependency task id '{dependency}'");
        }
        if dependency == self.new_task_id {
            bail!("task '{}' cannot depend on itself", self.new_task_id);
        }
        Ok(())
    }

    fn validate_subgraph(&mut self, current: Uuid) -> Result<()> {
        if current == self.new_task_id {
            bail!("run '{}' cannot depend on itself", self.new_task_id);
        }
        if self.stack.contains(&current) {
            bail!("dependency cycle detected through run '{current}'");
        }
        if !self.visited.insert(current) {
            return Ok(());
        }

        let metadata = read_task_dependency_metadata(self.base, current)
            .with_context(|| format!("validating dependency run '{current}'"))?;
        if let Some(p) = metadata
            .parent_subtask
            .as_ref()
            .filter(|p| p.workflow.is_some())
        {
            let owner = read_task_dependency_metadata(self.base, self.new_task_id).ok();
            anyhow::ensure!(
                owner
                    .and_then(|m| m.parent_subtask)
                    .is_some_and(|s| s.parent_task_id == p.parent_task_id && s.workflow.is_some()),
                "Depend on parent {}",
                p.parent_task_id
            );
        }
        if metadata.target != self.target {
            bail!(
                "dependency run '{}' targets '{}', not '{}'",
                current,
                metadata.target,
                self.target
            );
        }

        self.stack.push(current);
        for dependency in &metadata.depends_on {
            self.validate_subgraph(*dependency)?;
        }
        self.stack.pop();
        Ok(())
    }
}

fn evaluate_one_dependency(
    base: &Utf8Path,
    owner: &TaskMetadata,
    dependency: Uuid,
    queue_items: &mut Option<std::result::Result<Vec<crate::queue::QueueItem>, String>>,
) -> TaskDependencyState {
    let metadata = match read_task_dependency_metadata(base, dependency) {
        Ok(m) => m,
        Err(error) if error.is::<crate::artifacts::UnsupportedRecord>() => {
            return TaskDependencyState::Problem(format!("{error:#}"));
        }
        Err(_) => return TaskDependencyState::Problem("is missing".to_owned()),
    };
    if metadata.target != owner.target {
        return TaskDependencyState::Problem(format!("targets '{}'", metadata.target));
    }

    if is_previous_sibling_dependency(owner, &metadata, dependency) {
        return previous_sibling_dependency_state(metadata.status);
    }

    if let Some(p) = metadata
        .parent_subtask
        .as_ref()
        .filter(|p| p.workflow.is_some())
    {
        return TaskDependencyState::Problem(format!("Depend on parent {}", p.parent_task_id));
    }
    if matches!(
        metadata.status,
        TaskStatus::Completed | TaskStatus::CompletedPendingDelivery
    ) {
        let loaded = queue_items.get_or_insert_with(|| load_dependency_queue_items(base));
        return dependency_state_from_delivery(classify_dependency_delivery_with_queue(
            base, dependency, &metadata, loaded,
        ));
    }

    task_status_dependency_state(metadata.status, "is")
        .expect("non-completed dependency status should classify")
}

fn is_previous_sibling_dependency(
    owner: &TaskMetadata,
    dependency_metadata: &TaskDependencyMetadata,
    dependency: Uuid,
) -> bool {
    owner.parent_subtask.as_ref().is_some_and(|parent| {
        parent.previous_sibling_id == Some(dependency)
            && dependency_metadata
                .parent_subtask
                .as_ref()
                .is_some_and(|sibling| sibling.parent_task_id == parent.parent_task_id)
    })
}

fn previous_sibling_dependency_state(status: TaskStatus) -> TaskDependencyState {
    if matches!(status, TaskStatus::Completed) {
        TaskDependencyState::Satisfied("completed sibling subtask".to_owned())
    } else {
        task_status_dependency_state(status, "sibling subtask is")
            .expect("non-completed sibling dependency status should classify")
    }
}

#[derive(Debug, Clone, Copy)]
enum TaskStatusDependencyKind {
    Waiting,
    Problem,
}

fn task_status_dependency_state(
    status: TaskStatus,
    detail_prefix: &str,
) -> Option<TaskDependencyState> {
    let detail = format!("{detail_prefix} {}", task_status_label(status));
    match task_status_dependency_kind(status)? {
        TaskStatusDependencyKind::Waiting => Some(TaskDependencyState::Waiting(detail)),
        TaskStatusDependencyKind::Problem => Some(TaskDependencyState::Problem(detail)),
    }
}

fn task_status_dependency_kind(status: TaskStatus) -> Option<TaskStatusDependencyKind> {
    match status {
        TaskStatus::Backlog
        | TaskStatus::Running
        | TaskStatus::WaitingForDependencies
        | TaskStatus::WaitingForUser
        | TaskStatus::Queued
        | TaskStatus::CompletedPendingDelivery => Some(TaskStatusDependencyKind::Waiting),
        TaskStatus::Blocked | TaskStatus::Stopped | TaskStatus::Failed => {
            Some(TaskStatusDependencyKind::Problem)
        }
        TaskStatus::Completed => None,
    }
}

fn dependency_state_from_delivery(state: TaskDeliveryState) -> TaskDependencyState {
    match state {
        TaskDeliveryState::Delivered { channel } => {
            TaskDependencyState::Satisfied(delivered_dependency_label(channel))
        }
        TaskDeliveryState::NotRequired => {
            TaskDependencyState::Satisfied("completed without delivery".to_owned())
        }
        TaskDeliveryState::Ready => {
            TaskDependencyState::Waiting("completed and ready for delivery".to_owned())
        }
        TaskDeliveryState::InFlight { status, .. } => {
            TaskDependencyState::Waiting(format!("delivery is {}", queue_status_label(status)))
        }
        TaskDeliveryState::Blocked { status, .. } => {
            TaskDependencyState::Problem(format!("delivery is {}", queue_status_label(status)))
        }
        TaskDeliveryState::Problem(message) => TaskDependencyState::Problem(message),
    }
}

fn delivered_dependency_label(channel: DeliveryChannel) -> String {
    match channel {
        DeliveryChannel::DirectCommit => "committed to target".to_owned(),
        DeliveryChannel::PullRequest => "delivered via pull request".to_owned(),
        DeliveryChannel::TaskBranch => "delivered via task branch".to_owned(),
    }
}

fn queue_status_label(status: QueueItemStatus) -> &'static str {
    match status {
        QueueItemStatus::Pending => "queued",
        QueueItemStatus::Running => "running",
        QueueItemStatus::Succeeded => "succeeded",
        QueueItemStatus::Reworked => "reworked",
        QueueItemStatus::Failed => "failed",
        QueueItemStatus::Blocked => "blocked",
        QueueItemStatus::Conflict => "conflicted",
        QueueItemStatus::ConfirmationRequired => "waiting for confirmation",
        QueueItemStatus::WaitingForUser => "waiting for user",
        QueueItemStatus::Interrupted => "interrupted",
        QueueItemStatus::Cancelled => "cancelled",
    }
}

fn task_status_label(status: TaskStatus) -> &'static str {
    match status {
        TaskStatus::Backlog => "backlog",
        TaskStatus::Queued => "queued",
        TaskStatus::Running => "running",
        TaskStatus::WaitingForDependencies => "waiting for dependencies",
        TaskStatus::WaitingForUser => "waiting for user",
        TaskStatus::Blocked => "blocked",
        TaskStatus::Stopped => "stopped",
        TaskStatus::Failed => "failed",
        TaskStatus::CompletedPendingDelivery => "delivery pending",
        TaskStatus::Completed => "completed",
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use camino::Utf8PathBuf;
    use serde_json::json;
    use time::OffsetDateTime;

    use super::*;
    use crate::artifacts::{
        ArtifactStore, TaskGitCommit, TaskKind, TaskMetadata, TaskParentSubtask, TaskPullRequest,
    };
    use crate::queue::{
        QueueItem, QueueItemKind, QueueItemSource, QueuePhase, QueueStore,
        QueueTaskDeliveryDestination,
    };
    use crate::test_support::temp_utf8_dir;
    use crate::workflows::types::{
        GateResult, HarnessKind, PermissionPosture, Step, StepMode, WorkflowGraph, WorkflowInput,
    };

    #[test]
    fn metadata_serde_defaults_and_omits_empty_dependencies() {
        let (_temp, root) = temp_utf8_dir();
        let task = write_task(&root, &root, TaskStatus::Completed, Vec::new());
        let mut serialized = serde_json::to_value(task).unwrap();
        assert!(serialized.get("depends_on").is_none());
        let metadata: TaskMetadata = serde_json::from_value(serialized.clone()).unwrap();
        assert!(metadata.depends_on.is_empty());

        serialized.as_object_mut().unwrap().remove("serial");
        assert!(serde_json::from_value::<TaskMetadata>(serialized).is_err());
    }

    #[test]
    fn validation_rejects_missing_duplicates_self_cycles_and_cross_target() {
        let (_temp, root) = temp_utf8_dir();
        let other = root.join("other");
        fs::create_dir_all(&other).unwrap();
        let dependency = write_task(&root, &root, TaskStatus::Completed, Vec::new());
        let duplicate = vec![dependency.id, dependency.id];

        assert!(validate_task_dependencies(&root, &root, Uuid::new_v4(), &duplicate).is_err());

        let self_id = Uuid::new_v4();
        assert!(validate_task_dependencies(&root, &root, self_id, &[self_id]).is_err());

        assert!(
            validate_task_dependencies(&root, &root, Uuid::new_v4(), &[Uuid::new_v4()]).is_err()
        );

        let cross_target = write_task(&root, &other, TaskStatus::Completed, Vec::new());
        assert!(
            validate_task_dependencies(&root, &root, Uuid::new_v4(), &[cross_target.id]).is_err()
        );

        let new_run = Uuid::new_v4();
        let cyclic_parent = write_task(&root, &root, TaskStatus::Completed, vec![new_run]);
        assert!(validate_task_dependencies(&root, &root, new_run, &[cyclic_parent.id]).is_err());
    }

    #[test]
    fn evaluator_classifies_task_and_delivery_states() {
        let (_temp, root) = temp_utf8_dir();
        let owner = TaskMetadata::new("owner", root.clone(), None, TaskKind::Workflow, 1);
        let direct_committed = write_mutating_completed_run(&root, true);
        mark_direct_commit(&root, direct_committed.id);
        let readonly_completed = write_task(&root, &root, TaskStatus::Completed, Vec::new());
        let pr_delivered = write_mutating_completed_run(&root, true);
        mark_pull_request(&root, pr_delivered.id);
        let awaiting_commit = write_mutating_completed_run(&root, true);
        let missing = Uuid::new_v4();

        let mut owner = owner;
        owner.depends_on = vec![
            direct_committed.id,
            readonly_completed.id,
            pr_delivered.id,
            awaiting_commit.id,
            missing,
        ];
        let evaluation = evaluate_task_dependencies(&root, &owner);

        assert!(matches!(
            evaluation.dependencies[0].state,
            TaskDependencyState::Satisfied(_)
        ));
        assert!(matches!(
            evaluation.dependencies[1].state,
            TaskDependencyState::Satisfied(_)
        ));
        assert!(matches!(
            evaluation.dependencies[2].state,
            TaskDependencyState::Satisfied(_)
        ));
        assert!(matches!(
            evaluation.dependencies[3].state,
            TaskDependencyState::Waiting(_)
        ));
        assert!(matches!(
            evaluation.dependencies[4].state,
            TaskDependencyState::Problem(_)
        ));
        assert!(evaluation.problem_message().is_some());
    }

    #[test]
    fn dependencies_with_unknown_harnesses_block_without_changes() {
        for removed in ["opencode", "claude", "fake_claude"] {
            let (_temp, root) = temp_utf8_dir();
            let mut owner = TaskMetadata::new("owner", root.clone(), None, TaskKind::Workflow, 1);
            let dependency = write_mutating_completed_run(&root, true);
            let store = ArtifactStore::open(&root, dependency.id).unwrap();
            owner.depends_on.push(dependency.id);
            let mut saved = serde_json::to_value(dependency).unwrap();
            saved["graph"]["steps"][0]["harness"] = json!(removed);
            crate::artifacts::write_json(store.metadata_path(), &saved).unwrap();
            assert!(validate_task_dependencies(&root, &root, owner.id, &owner.depends_on).is_err());
            saved["git_commit"] = json!({"sha":"abc", "committed_at": OffsetDateTime::UNIX_EPOCH});
            crate::artifacts::write_json(store.metadata_path(), &saved).unwrap();
            let bytes = fs::read(store.metadata_path()).unwrap();
            assert!(!evaluate_task_dependencies(&root, &owner).is_satisfied());
            assert!(
                ArtifactStore::open(&root, store.task_id())
                    .unwrap_err()
                    .is::<crate::artifacts::UnsupportedRecord>()
            );
            assert_eq!(fs::read(store.metadata_path()).unwrap(), bytes);
            saved["status"] = json!("running");
            crate::artifacts::write_json(store.metadata_path(), &saved).unwrap();
            assert!(
                evaluate_task_dependencies(&root, &owner)
                    .problem_message()
                    .unwrap()
                    .contains(removed)
            );
        }
    }

    #[test]
    fn evaluator_classifies_ordinary_waiting_and_problem_task_statuses() {
        let (_temp, root) = temp_utf8_dir();
        let cases = [
            (
                TaskStatus::Backlog,
                TaskDependencyState::Waiting("is backlog".to_owned()),
            ),
            (
                TaskStatus::Running,
                TaskDependencyState::Waiting("is running".to_owned()),
            ),
            (
                TaskStatus::WaitingForDependencies,
                TaskDependencyState::Waiting("is waiting for dependencies".to_owned()),
            ),
            (
                TaskStatus::WaitingForUser,
                TaskDependencyState::Waiting("is waiting for user".to_owned()),
            ),
            (
                TaskStatus::Queued,
                TaskDependencyState::Waiting("is queued".to_owned()),
            ),
            (
                TaskStatus::Blocked,
                TaskDependencyState::Problem("is blocked".to_owned()),
            ),
            (
                TaskStatus::Stopped,
                TaskDependencyState::Problem("is stopped".to_owned()),
            ),
            (
                TaskStatus::Failed,
                TaskDependencyState::Problem("is failed".to_owned()),
            ),
        ];

        for (status, expected) in cases {
            let dependency = write_task(&root, &root, status, Vec::new());
            let mut owner = TaskMetadata::new("owner", root.clone(), None, TaskKind::Workflow, 1);
            owner.depends_on = vec![dependency.id];

            let evaluation = evaluate_task_dependencies(&root, &owner);

            assert_eq!(evaluation.dependencies[0].state, expected);
        }
    }

    #[test]
    fn evaluator_satisfies_mutating_completed_run_without_final_patch() {
        let (_temp, root) = temp_utf8_dir();
        let mut owner = TaskMetadata::new("owner", root.clone(), None, TaskKind::Workflow, 1);
        let completed_without_patch = write_mutating_completed_run(&root, false);

        owner.depends_on = vec![completed_without_patch.id];
        let evaluation = evaluate_task_dependencies(&root, &owner);

        assert!(matches!(
            evaluation.dependencies[0].state,
            TaskDependencyState::Satisfied(_)
        ));
        assert!(evaluation.is_satisfied());
    }

    #[test]
    fn evaluator_satisfies_task_branch_delivery_and_reports_blocked_delivery() {
        let (_temp, root) = temp_utf8_dir();
        let mut owner = TaskMetadata::new("owner", root.clone(), None, TaskKind::Workflow, 1);
        let task_branch = write_mutating_completed_run(&root, true);
        mark_task_branch(&root, task_branch.id);
        let blocked = write_mutating_completed_run(&root, true);
        write_task_delivery_queue_item(&root, blocked.id, QueueItemStatus::Conflict);

        owner.depends_on = vec![task_branch.id, blocked.id];
        let evaluation = evaluate_task_dependencies(&root, &owner);

        assert!(matches!(
            evaluation.dependencies[0].state,
            TaskDependencyState::Satisfied(ref detail) if detail == "delivered via task branch"
        ));
        assert!(matches!(
            evaluation.dependencies[1].state,
            TaskDependencyState::Problem(ref detail) if detail.contains("conflicted")
        ));
        assert!(!evaluation.is_satisfied());
    }

    #[test]
    fn evaluator_ignores_historical_delivery_items() {
        let (_temp, root) = temp_utf8_dir();
        let mut owner = TaskMetadata::new("owner", root.clone(), None, TaskKind::Workflow, 1);
        let cancelled = write_mutating_completed_run(&root, true);
        write_task_delivery_queue_item(&root, cancelled.id, QueueItemStatus::Cancelled);
        let reworked = write_mutating_completed_run(&root, true);
        write_task_delivery_queue_item(&root, reworked.id, QueueItemStatus::Reworked);

        owner.depends_on = vec![cancelled.id, reworked.id];
        let evaluation = evaluate_task_dependencies(&root, &owner);

        assert!(evaluation.dependencies.iter().all(|dependency| {
            matches!(dependency.state, TaskDependencyState::Waiting(ref detail) if detail == "completed and ready for delivery")
        }));
    }

    #[test]
    fn evaluator_classifies_previous_sibling_waiting_and_problem_statuses() {
        let (_temp, root) = temp_utf8_dir();
        let parent_task_id = Uuid::new_v4();
        let cases = [
            (
                TaskStatus::Backlog,
                TaskDependencyState::Waiting("sibling subtask is backlog".to_owned()),
            ),
            (
                TaskStatus::Running,
                TaskDependencyState::Waiting("sibling subtask is running".to_owned()),
            ),
            (
                TaskStatus::WaitingForDependencies,
                TaskDependencyState::Waiting(
                    "sibling subtask is waiting for dependencies".to_owned(),
                ),
            ),
            (
                TaskStatus::WaitingForUser,
                TaskDependencyState::Waiting("sibling subtask is waiting for user".to_owned()),
            ),
            (
                TaskStatus::Queued,
                TaskDependencyState::Waiting("sibling subtask is queued".to_owned()),
            ),
            (
                TaskStatus::CompletedPendingDelivery,
                TaskDependencyState::Waiting("sibling subtask is delivery pending".to_owned()),
            ),
            (
                TaskStatus::Blocked,
                TaskDependencyState::Problem("sibling subtask is blocked".to_owned()),
            ),
            (
                TaskStatus::Stopped,
                TaskDependencyState::Problem("sibling subtask is stopped".to_owned()),
            ),
            (
                TaskStatus::Failed,
                TaskDependencyState::Problem("sibling subtask is failed".to_owned()),
            ),
        ];

        for (status, expected) in cases {
            let mut previous = write_task(&root, &root, status, Vec::new());
            previous.parent_subtask = Some(TaskParentSubtask {
                workflow: None,
                parent_task_id,
                index: 1,
                total: 2,
                title: "first".to_owned(),
                previous_sibling_id: None,
            });
            ArtifactStore::open(&root, previous.id)
                .unwrap()
                .replace_metadata(&previous)
                .unwrap();

            let mut owner = TaskMetadata::new("owner", root.clone(), None, TaskKind::Workflow, 1);
            owner.depends_on = vec![previous.id];
            owner.parent_subtask = Some(TaskParentSubtask {
                workflow: None,
                parent_task_id,
                index: 2,
                total: 2,
                title: "second".to_owned(),
                previous_sibling_id: Some(previous.id),
            });

            let evaluation = evaluate_task_dependencies(&root, &owner);

            assert_eq!(evaluation.dependencies[0].state, expected);
        }
    }

    #[test]
    fn evaluator_satisfies_completed_previous_sibling_subtask_without_delivery() {
        let (_temp, root) = temp_utf8_dir();
        let parent_task_id = Uuid::new_v4();
        let mut previous = write_mutating_completed_run(&root, true);
        previous.parent_subtask = Some(TaskParentSubtask {
            workflow: None,
            parent_task_id,
            index: 1,
            total: 2,
            title: "first".to_owned(),
            previous_sibling_id: None,
        });
        ArtifactStore::open(&root, previous.id)
            .unwrap()
            .replace_metadata(&previous)
            .unwrap();

        let mut owner = TaskMetadata::new("owner", root.clone(), None, TaskKind::Workflow, 1);
        owner.depends_on = vec![previous.id];
        owner.parent_subtask = Some(TaskParentSubtask {
            workflow: None,
            parent_task_id,
            index: 2,
            total: 2,
            title: "second".to_owned(),
            previous_sibling_id: Some(previous.id),
        });

        let evaluation = evaluate_task_dependencies(&root, &owner);

        assert!(matches!(
            evaluation.dependencies[0].state,
            TaskDependencyState::Satisfied(ref detail) if detail == "completed sibling subtask"
        ));
        assert!(evaluation.is_satisfied());
    }

    fn write_task(
        storage: &Utf8Path,
        target: &Utf8Path,
        status: TaskStatus,
        depends_on: Vec<Uuid>,
    ) -> TaskMetadata {
        let mut metadata = TaskMetadata::new(
            "workflow",
            Utf8PathBuf::from(target),
            Some(WorkflowInput {
                user_prompt: "test".to_owned(),
                target: Utf8PathBuf::from(target),
                input: None,
                image_attachments: Vec::new(),
            }),
            TaskKind::Workflow,
            1,
        );
        metadata.status = status;
        metadata.depends_on = depends_on;
        ArtifactStore::create(storage, &metadata).unwrap();
        metadata
    }

    fn write_mutating_completed_run(root: &Utf8Path, write_final_patch: bool) -> TaskMetadata {
        let mut metadata = write_task(root, root, TaskStatus::Completed, Vec::new());
        let step = Step::harness::<GateResult>(
            "implement",
            HarnessKind::FakeCodex,
            "implement",
            Vec::new(),
            StepMode::Mutating,
            Duration::from_secs(1),
            PermissionPosture::WorkspaceWrite,
        )
        .unwrap();
        metadata.set_test_graph(WorkflowGraph::new(vec![step]).unwrap());
        let store = ArtifactStore::open(root, metadata.id).unwrap();
        store.replace_metadata(&metadata).unwrap();
        if write_final_patch {
            fs::write(store.final_patch_path(), "diff --git a/file b/file\n").unwrap();
        }
        metadata
    }

    fn mark_direct_commit(root: &Utf8Path, task_id: Uuid) {
        let store = ArtifactStore::open(root, task_id).unwrap();
        let mut metadata = store.read_metadata().unwrap();
        metadata.git_commit = Some(TaskGitCommit {
            sha: "abc123".to_owned(),
            subject: Some("commit task".to_owned()),
            branch: None,
            committed_at: OffsetDateTime::now_utc(),
        });
        store.replace_metadata(&metadata).unwrap();
    }

    fn mark_pull_request(root: &Utf8Path, task_id: Uuid) {
        let store = ArtifactStore::open(root, task_id).unwrap();
        let mut metadata = store.read_metadata().unwrap();
        metadata.git_commit = Some(TaskGitCommit {
            sha: "def456".to_owned(),
            subject: Some("pr task".to_owned()),
            branch: Some("task/def456".to_owned()),
            committed_at: OffsetDateTime::now_utc(),
        });
        metadata.pull_request = Some(TaskPullRequest {
            url: "https://github.com/owner/repo/pull/1".to_owned(),
            number: 1,
            branch: "task/def456".to_owned(),
            base_branch: Some("main".to_owned()),
            created_at: OffsetDateTime::now_utc(),
        });
        store.replace_metadata(&metadata).unwrap();
    }

    fn mark_task_branch(root: &Utf8Path, task_id: Uuid) {
        let store = ArtifactStore::open(root, task_id).unwrap();
        let mut metadata = store.read_metadata().unwrap();
        metadata.git_commit = Some(TaskGitCommit {
            sha: "fedcba".to_owned(),
            subject: Some("branch task".to_owned()),
            branch: Some("task/fedcba".to_owned()),
            committed_at: OffsetDateTime::now_utc(),
        });
        store.replace_metadata(&metadata).unwrap();
    }

    fn write_task_delivery_queue_item(root: &Utf8Path, task_id: Uuid, status: QueueItemStatus) {
        let now = OffsetDateTime::now_utc();
        let item = QueueItem {
            id: Uuid::new_v4(),
            kind: QueueItemKind::TaskDelivery {
                task_id,
                step: crate::artifacts::FINAL_PATCH_SELECTOR.to_owned(),
                destination: QueueTaskDeliveryDestination::CurrentBranch { push: None },
            },
            status,
            phase: if matches!(
                status,
                QueueItemStatus::Cancelled | QueueItemStatus::Reworked
            ) {
                QueuePhase::Completed
            } else {
                QueuePhase::Queued
            },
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
        };
        QueueStore::new(root.to_path_buf())
            .write_item(&item)
            .unwrap();
    }
}
