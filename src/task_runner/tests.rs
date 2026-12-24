mod approvals;
mod cleanup;
mod dependencies;
mod execution;
mod git_conflicts;
mod harness;
mod planning;
mod recovery;
mod retries;
mod review;
mod test_rework;
mod worktrees;

use std::collections::{BTreeMap, VecDeque};
use std::fs;
use std::io::Write as _;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

use anyhow::Result;
use serde_json::json;
use tempfile::TempDir;
use tokio::sync::Mutex as TokioMutex;

use crate::artifacts::{forgra_root, set_before_persist_fault_hook, worktree_pool_root};
use crate::harness_adapters::{
    ApprovalPolicy, CodexSandboxMode, FakeAction, FakeEffect, FakeHarnessAdapter, HarnessAdapter,
    HarnessUserQuestion,
};
use crate::harness_config::config_path;
use crate::harness_output::HARNESS_OUTPUT_TAIL_CAP;
use crate::queue::{QueueExecutor, QueueItemKind, QueueStore};
use crate::rate_limits::{
    CODEX_FIVE_HOUR_WINDOW_MINS, ProviderRateLimitCheck, ProviderRateLimitDetails,
    ProviderRateLimitWindow,
};
use crate::registry::WorkflowRegistry;
use crate::test_support::{commit_all, temp_git_repo, temp_utf8_dir};
use crate::workflows::types::{
    AuditCodebaseSummaryResult, CommitMessage, FeatureSuggestionsResult, GateResult, HarnessKind,
    ImplementationResult, PermissionPosture, ReviewResultV3, RunTestsResult, StepAutomationMode,
    TaskAutomationMode, ToolSpec, Workflow,
};

use super::*;

const TEST_STEP_TIMEOUT: Duration = Duration::from_secs(1);

fn write_untracked_paths_with_measured_size(root: &Utf8Path, measured_bytes: usize) {
    const PATH_CONTRIBUTION: usize = 96;
    let mut remaining = measured_bytes;
    let mut index = 0_usize;
    while remaining > 0 {
        let contribution = if remaining < PATH_CONTRIBUTION + 6 {
            remaining
        } else {
            PATH_CONTRIBUTION
        };
        assert!(contribution >= 6);
        let prefix = format!("generated-{index:04}-");
        let path = format!("{prefix}{}", "x".repeat(contribution - 1 - prefix.len()));
        fs::write(root.join(path), []).unwrap();
        remaining -= contribution;
        index += 1;
    }
}

fn remove_generated_untracked_paths(root: &Utf8Path) {
    for entry in fs::read_dir(root).unwrap() {
        let entry = entry.unwrap();
        if entry
            .file_name()
            .to_str()
            .is_some_and(|name| name.starts_with("generated-"))
        {
            fs::remove_file(entry.path()).unwrap();
        }
    }
}

fn task_id_for_single_persisted_task(base: &Utf8Path) -> Uuid {
    let tasks_dir = tasks_root(base);
    let mut ids = fs::read_dir(&tasks_dir)
        .unwrap()
        .map(|entry| {
            let entry = entry.unwrap();
            let task_dir = utf8_path_buf(entry.path(), "task path").unwrap();
            let metadata: TaskMetadata = read_json(task_metadata_path(&task_dir)).unwrap();
            metadata.id
        })
        .collect::<Vec<_>>();
    ids.sort();
    assert_eq!(ids.len(), 1);
    ids[0]
}

fn any_question_file_exists(base: &Utf8Path, _step_id: &str) -> bool {
    let tasks_dir = tasks_root(base);
    fs::read_dir(&tasks_dir).is_ok_and(|entries| {
        entries.filter_map(|entry| entry.ok()).any(|entry| {
            fs::read_dir(entry.path()).is_ok_and(|children| {
                children.filter_map(|child| child.ok()).any(|child| {
                    child.file_type().is_ok_and(|kind| kind.is_dir())
                        && fs::read_dir(child.path()).is_ok_and(|files| {
                            files.filter_map(|file| file.ok()).any(|file| {
                                file.file_name().to_str().is_some_and(|name| {
                                    name.starts_with("question-") && name.ends_with(".json")
                                })
                            })
                        })
                })
            })
        })
    })
}

#[cfg(windows)]
fn environment_assert_command(expected: &str) -> Vec<String> {
    vec![
        "cmd.exe".to_owned(),
        "/C".to_owned(),
        format!(
            "if \"%FORGRA_TEST_ENVIRONMENT%\"==\"{expected}\" (exit /b 0) else (echo got %FORGRA_TEST_ENVIRONMENT% & exit /b 1)"
        ),
    ]
}

#[cfg(not(windows))]
fn environment_assert_command(expected: &str) -> Vec<String> {
    vec![
        "sh".to_owned(),
        "-c".to_owned(),
        format!("test \"$FORGRA_TEST_ENVIRONMENT\" = '{expected}'"),
    ]
}

#[cfg(windows)]
fn pwd_command() -> Vec<String> {
    vec!["cmd.exe".to_owned(), "/C".to_owned(), "cd".to_owned()]
}

#[cfg(not(windows))]
fn pwd_command() -> Vec<String> {
    vec!["pwd".to_owned()]
}

fn command_step(id: &str) -> Step {
    Step::tool::<RunTestsResult>(
        id,
        ToolSpec::RunTests {
            commands: vec![vec![id.into()]],
        },
        vec![],
        StepMode::ReadOnly,
    )
    .unwrap()
}

fn write_tui_config(root: &Utf8Path, text: &str) {
    let path = crate::artifacts::forgra_root(root).join("tui.json");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn pooled_worktree_dir_count(root: &Utf8Path) -> usize {
    fs::read_dir(worktree_pool_root(root))
        .unwrap()
        .filter_map(|entry| entry.ok())
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .count()
}

fn seed_idle_pooled_worktrees(root: &Utf8Path, count: usize) {
    let repo = GitRepo::require(root).unwrap();
    let mut leases = Vec::new();
    for _ in 0..count {
        let task_id = Uuid::new_v4();
        let worktree = repo.acquire_pooled_worktree(task_id, "seed").unwrap();
        leases.push((task_id, worktree));
    }
    for (task_id, worktree) in leases {
        assert!(
            repo.release_pooled_worktree(&worktree, task_id, "seed")
                .unwrap()
        );
    }
}

struct TestWorkflow {
    mutating: bool,
}

impl Workflow for TestWorkflow {
    fn id(&self) -> &'static str {
        if self.mutating {
            "mutating"
        } else {
            "readonly"
        }
    }

    fn description(&self) -> &'static str {
        "test"
    }

    fn graph(&self, _input: &WorkflowInput) -> Result<WorkflowGraph> {
        if self.mutating {
            WorkflowGraph::new(vec![
                read_only_step::<GateResult>("plan", HarnessKind::FakeCodex, Vec::new())?,
                mutating_step::<ImplementationResult>(
                    "implement",
                    HarnessKind::FakeCodex,
                    vec!["plan".into()],
                )?,
                read_only_step::<ReviewResultV3>(
                    "review",
                    HarnessKind::FakeAntigravity,
                    vec!["implement".into()],
                )?,
                Step::tool::<GateResult>(
                    "gate",
                    ToolSpec::Gate {
                        artifact: "review".into(),
                    },
                    vec!["review".into()],
                    StepMode::ReadOnly,
                )?,
            ])
        } else {
            WorkflowGraph::new(vec![read_only_step::<GateResult>(
                "plan",
                HarnessKind::FakeCodex,
                Vec::new(),
            )?])
        }
    }
}

struct RoleWorkflow;
struct CommandWorkflow;
struct TestTimeoutWorkflow {
    timeout: Duration,
}
struct SkillWorkflow;
struct GitSkillWorkflow;
struct SkillShadowWorkflow;
struct WorkflowImplementPreflightWorkflow {
    process_retries: u32,
    structured_repair_retries: u32,
}
struct AgentCheckpointWorkflow;
struct ToolCheckpointWorkflow;
struct FailedGateWorkflow {
    automation: StepAutomationMode,
}
struct AskThenPlanWorkflow;
struct AskThenCheckpointWorkflow;

impl Workflow for RoleWorkflow {
    fn id(&self) -> &'static str {
        "role_workflow"
    }

    fn description(&self) -> &'static str {
        "role test"
    }

    fn graph(&self, _input: &WorkflowInput) -> Result<WorkflowGraph> {
        WorkflowGraph::new(vec![
            read_only_step::<GateResult>("plan", HarnessKind::FakeCodex, Vec::new())?
                .with_harness_role(HarnessRole::WorkflowPlan),
        ])
    }
}

impl Workflow for CommandWorkflow {
    fn id(&self) -> &'static str {
        "command_workflow"
    }

    fn description(&self) -> &'static str {
        "test command override"
    }

    fn graph(&self, _input: &WorkflowInput) -> Result<WorkflowGraph> {
        WorkflowGraph::new(vec![Step::tool::<RunTestsResult>(
            "run_tests",
            ToolSpec::RunTests {
                commands: vec![vec!["forgra-source-command-would-fail".to_owned()]],
            },
            Vec::new(),
            StepMode::ReadOnly,
        )?])
    }
}

impl Workflow for TestTimeoutWorkflow {
    fn id(&self) -> &'static str {
        "test_timeout"
    }

    fn description(&self) -> &'static str {
        "test command timeout"
    }

    fn graph(&self, _input: &WorkflowInput) -> Result<WorkflowGraph> {
        WorkflowGraph::new(vec![
            Step::tool::<RunTestsResult>(
                "run_tests",
                ToolSpec::RunTests {
                    commands: vec![vec!["forgra-source-command-would-fail".to_owned()]],
                },
                Vec::new(),
                StepMode::ReadOnly,
            )?
            .with_timeout(self.timeout),
        ])
    }
}

impl Workflow for SkillWorkflow {
    fn id(&self) -> &'static str {
        "skill_workflow"
    }

    fn description(&self) -> &'static str {
        "skill override test"
    }

    fn graph(&self, _input: &WorkflowInput) -> Result<WorkflowGraph> {
        WorkflowGraph::new(vec![
            read_only_step::<GateResult>("plan", HarnessKind::FakeCodex, Vec::new())?
                .with_skill("source-skill"),
        ])
    }
}

impl Workflow for GitSkillWorkflow {
    fn id(&self) -> &'static str {
        "git_skill_workflow"
    }

    fn description(&self) -> &'static str {
        "git skill pinning test"
    }

    fn graph(&self, _input: &WorkflowInput) -> Result<WorkflowGraph> {
        WorkflowGraph::new(vec![
            mutating_step::<ImplementationResult>("implement", HarnessKind::FakeCodex, vec![])?,
            Step::tool::<RunTestsResult>(
                "tests",
                ToolSpec::RunTests { commands: vec![] },
                vec!["implement".into()],
                StepMode::ReadOnly,
            )?,
            read_only_step::<ReviewResultV3>(
                "review",
                HarnessKind::FakeCodex,
                vec!["implement".into(), "tests".into()],
            )?,
            Step::git_tool(
                "git",
                "tests",
                vec![],
                "Write the commit message.",
                vec!["implement".into(), "tests".into(), "review".into()],
                TEST_STEP_TIMEOUT,
            )?
            .with_skill("source-skill"),
        ])
    }
}

impl Workflow for SkillShadowWorkflow {
    fn id(&self) -> &'static str {
        "skill_shadow"
    }

    fn description(&self) -> &'static str {
        "skill pin shadow test"
    }

    fn graph(&self, _input: &WorkflowInput) -> Result<WorkflowGraph> {
        WorkflowGraph::new(vec![
            mutating_step::<ImplementationResult>("implement", HarnessKind::FakeCodex, Vec::new())?,
            read_only_step::<ReviewResultV3>(
                "review",
                HarnessKind::FakeCodex,
                vec!["implement".into()],
            )?
            .with_skill("source-skill"),
        ])
    }
}

impl Workflow for WorkflowImplementPreflightWorkflow {
    fn id(&self) -> &'static str {
        "implement_preflight"
    }

    fn description(&self) -> &'static str {
        "implement preflight test"
    }

    fn graph(&self, _input: &WorkflowInput) -> Result<WorkflowGraph> {
        let mut implement = mutating_step::<ImplementationResult>(
            "implement",
            HarnessKind::FakeCodex,
            vec!["plan".into()],
        )?
        .with_harness_role(HarnessRole::WorkflowImplement);
        implement.retries.process_retries = self.process_retries;
        implement.retries.structured_repair_retries = self.structured_repair_retries;

        WorkflowGraph::new(vec![
            read_only_step::<GateResult>("plan", HarnessKind::FakeCodex, Vec::new())?,
            implement,
        ])
    }
}

impl Workflow for AgentCheckpointWorkflow {
    fn id(&self) -> &'static str {
        "harness_checkpoint"
    }

    fn description(&self) -> &'static str {
        "harness checkpoint test"
    }

    fn graph(&self, _input: &WorkflowInput) -> Result<WorkflowGraph> {
        WorkflowGraph::new(vec![
            read_only_step::<CommitMessage>("commit_message", HarnessKind::FakeCodex, Vec::new())?
                .with_automation(StepAutomationMode::Manual),
        ])
    }
}

impl Workflow for ToolCheckpointWorkflow {
    fn id(&self) -> &'static str {
        "tool_checkpoint"
    }

    fn description(&self) -> &'static str {
        "tool checkpoint test"
    }

    fn graph(&self, _input: &WorkflowInput) -> Result<WorkflowGraph> {
        WorkflowGraph::new(vec![
            read_only_step::<GateResult>("plan", HarnessKind::FakeCodex, Vec::new())?,
            Step::tool::<GateResult>(
                "gate",
                ToolSpec::Gate {
                    artifact: "plan".into(),
                },
                vec!["plan".into()],
                StepMode::ReadOnly,
            )?
            .with_automation(StepAutomationMode::Manual),
        ])
    }
}

impl Workflow for FailedGateWorkflow {
    fn id(&self) -> &'static str {
        match self.automation {
            StepAutomationMode::Manual => "failed_gate_manual",
            StepAutomationMode::Automatic => "failed_gate_auto",
        }
    }

    fn description(&self) -> &'static str {
        "failed gate test"
    }

    fn graph(&self, _input: &WorkflowInput) -> Result<WorkflowGraph> {
        WorkflowGraph::new(vec![
            read_only_step::<GateResult>("plan", HarnessKind::FakeCodex, Vec::new())?,
            Step::tool::<GateResult>(
                "gate",
                ToolSpec::Gate {
                    artifact: "plan".into(),
                },
                vec!["plan".into()],
                StepMode::ReadOnly,
            )?
            .with_automation(self.automation),
        ])
    }
}

impl Workflow for AskThenPlanWorkflow {
    fn id(&self) -> &'static str {
        "ask_then_plan"
    }

    fn description(&self) -> &'static str {
        "ask then plan test"
    }

    fn graph(&self, _input: &WorkflowInput) -> Result<WorkflowGraph> {
        WorkflowGraph::new(vec![
            Step::ask_user::<GateResult>("confirm", "Continue?", Vec::new())?,
            markdown_plan_step("plan", HarnessKind::FakeCodex, vec!["confirm".into()])?,
        ])
    }
}

impl Workflow for AskThenCheckpointWorkflow {
    fn id(&self) -> &'static str {
        "ask_then_checkpoint"
    }

    fn description(&self) -> &'static str {
        "ask then checkpoint test"
    }

    fn graph(&self, _input: &WorkflowInput) -> Result<WorkflowGraph> {
        WorkflowGraph::new(vec![
            Step::ask_user::<GateResult>("confirm", "Continue?", Vec::new())?,
            markdown_plan_step("plan", HarnessKind::FakeCodex, vec!["confirm".into()])?
                .with_automation(StepAutomationMode::Manual),
        ])
    }
}

struct AskThenAgentWorkflow {
    use_original_graph: Arc<AtomicBool>,
}

struct SingleStepWorkflow {
    step: Step,
}

struct StepsWorkflow {
    steps: Vec<Step>,
}

struct InlinePlanApprovalWorkflow;
struct ReviewApprovalWorkflow {
    review_automation: StepAutomationMode,
}

impl Workflow for SingleStepWorkflow {
    fn id(&self) -> &'static str {
        "single"
    }

    fn description(&self) -> &'static str {
        "single step test"
    }

    fn graph(&self, _input: &WorkflowInput) -> Result<WorkflowGraph> {
        WorkflowGraph::new(vec![self.step.clone()])
    }
}

impl Workflow for StepsWorkflow {
    fn id(&self) -> &'static str {
        "steps"
    }

    fn description(&self) -> &'static str {
        "multi step test"
    }

    fn graph(&self, _input: &WorkflowInput) -> Result<WorkflowGraph> {
        WorkflowGraph::new(self.steps.clone())
    }
}

impl Workflow for AskThenAgentWorkflow {
    fn id(&self) -> &'static str {
        "ask_then_harness"
    }

    fn description(&self) -> &'static str {
        "ask snapshot test"
    }

    fn graph(&self, _input: &WorkflowInput) -> Result<WorkflowGraph> {
        let harness_step = if self.use_original_graph.load(Ordering::SeqCst) {
            "after"
        } else {
            "changed_after"
        };
        WorkflowGraph::new(vec![
            Step::ask_user::<GateResult>("confirm", "Continue?", Vec::new())?,
            read_only_step::<GateResult>(
                harness_step,
                HarnessKind::FakeCodex,
                vec!["confirm".into()],
            )?,
        ])
    }
}

impl Workflow for InlinePlanApprovalWorkflow {
    fn id(&self) -> &'static str {
        "inline_plan_approval"
    }

    fn description(&self) -> &'static str {
        "inline plan approval test"
    }

    fn graph(&self, _input: &WorkflowInput) -> Result<WorkflowGraph> {
        WorkflowGraph::new(vec![
            markdown_plan_step("plan", HarnessKind::FakeCodex, Vec::new())?
                .with_automation(StepAutomationMode::Manual),
            read_only_step::<GateResult>("after", HarnessKind::FakeCodex, vec!["plan".into()])?,
        ])
    }
}

impl Workflow for ReviewApprovalWorkflow {
    fn id(&self) -> &'static str {
        "review_approval"
    }

    fn description(&self) -> &'static str {
        "review approval test"
    }

    fn graph(&self, _input: &WorkflowInput) -> Result<WorkflowGraph> {
        WorkflowGraph::builder()
            .steps([
                read_only_step::<GateResult>("plan", HarnessKind::FakeCodex, Vec::new())?,
                mutating_step::<ImplementationResult>(
                    "implement",
                    HarnessKind::FakeCodex,
                    vec!["plan".into()],
                )?,
                Step::tool::<RunTestsResult>(
                    "tests",
                    ToolSpec::RunTests { commands: vec![] },
                    vec!["implement".into()],
                    StepMode::ReadOnly,
                )?
                .with_description("run tests"),
                read_only_step::<ReviewResultV3>(
                    "review",
                    HarnessKind::FakeAntigravity,
                    vec!["plan".into(), "implement".into(), "tests".into()],
                )?
                .with_automation(self.review_automation),
                git_tool_step_with_retries()?,
            ])
            .final_step("git")
            .build()
    }
}

fn read_only_step<T: schemars::JsonSchema>(
    id: &str,
    harness: HarnessKind,
    required_artifacts: Vec<String>,
) -> Result<Step> {
    Step::harness::<T>(
        id,
        harness,
        test_prompt_catalog_id(id),
        required_artifacts,
        StepMode::ReadOnly,
        TEST_STEP_TIMEOUT,
        PermissionPosture::ReadOnly,
    )
}

fn markdown_plan_step(
    id: &str,
    harness: HarnessKind,
    required_artifacts: Vec<String>,
) -> Result<Step> {
    Ok(Step::harness_markdown(
        id,
        harness,
        test_prompt_catalog_id(id),
        required_artifacts,
        StepMode::ReadOnly,
        TEST_STEP_TIMEOUT,
        PermissionPosture::ReadOnly,
    )?
    .with_harness_role(HarnessRole::WorkflowPlan))
}

fn mutating_step<T: schemars::JsonSchema>(
    id: &str,
    harness: HarnessKind,
    required_artifacts: Vec<String>,
) -> Result<Step> {
    Step::harness::<T>(
        id,
        harness,
        test_prompt_catalog_id(id),
        required_artifacts,
        StepMode::Mutating,
        TEST_STEP_TIMEOUT,
        PermissionPosture::WorkspaceWrite,
    )
}

fn test_prompt_catalog_id(id: &str) -> &'static str {
    match id {
        "plan" => "workflow.plan_implement_review.plan",
        "implement" => "workflow.plan_implement_review.implement",
        "review" => "workflow.plan_implement_review.review_v3",
        "git" => "workflow.plan_implement_review.git",
        "suggest_features" => "workflow.__suggest_features.suggest_features",
        "audit_codebase_modules" => "workflow.__audit_codebase_modules.audit_codebase_modules",
        "audit_codebase_prompt" => "workflow.__audit_codebase_prompt.audit_codebase_prompt",
        "audit_codebase_summary" => "workflow.__audit_codebase_summary.audit_codebase_summary",
        "extract_items" => "workflow.__for_each_items.extract_items",
        _ => "workflow.ask.ask",
    }
}

fn git_tool_step_with_retries() -> Result<Step> {
    let mut step = Step::tool::<CommitMessage>(
        "git",
        ToolSpec::Git {
            tests_step: "tests".to_owned(),
            commands: vec![],
        },
        vec!["implement".into(), "tests".into(), "review".into()],
        StepMode::Mutating,
    )?
    .with_harness_role(HarnessRole::Git);
    step.prompt_catalog_id = "workflow.plan_implement_review.git".to_owned();
    step.retries = Default::default();
    Ok(step)
}

fn manual_implement_review_steps() -> Vec<Step> {
    vec![
        read_only_step::<GateResult>("plan", HarnessKind::FakeCodex, Vec::new()).unwrap(),
        mutating_step::<ImplementationResult>(
            "implement",
            HarnessKind::FakeCodex,
            vec!["plan".into()],
        )
        .unwrap()
        .with_automation(StepAutomationMode::Manual),
        read_only_step::<ReviewResultV3>(
            "review",
            HarnessKind::FakeAntigravity,
            vec!["implement".into()],
        )
        .unwrap(),
    ]
}

struct ManualConflictCheckpointFixture {
    _temp: TempDir,
    target: Utf8PathBuf,
    marker: Utf8PathBuf,
    runner: TaskRunner,
    fake: Arc<FakeHarnessAdapter>,
    options: TaskOptions,
    waiting: TaskOutcome,
}

async fn continue_checkpoint(
    runner: &TaskRunner,
    target: &Utf8Path,
    task_id: Uuid,
    step_id: &str,
    options: &TaskOptions,
) -> TaskOutcome {
    accept_plan_approval(target, task_id, step_id).unwrap();
    runner
        .resume_controlled_with_options(target, task_id, TaskControl::default(), options.clone())
        .await
        .unwrap()
}

fn blocked_step_metadata(
    step: &Step,
    status: StepStatus,
    artifact: Option<String>,
    error: Option<String>,
) -> StepTaskMetadata {
    let mut metadata = StepTaskMetadata::pending(step);
    metadata.status = status;
    metadata.attempts = 1;
    metadata.artifact = artifact;
    metadata.error = error;
    metadata
}

fn create_blocked_plan_checkpoint(target: &Utf8Path) -> ArtifactStore {
    let plan = markdown_plan_step("plan", HarnessKind::FakeCodex, Vec::new()).unwrap();
    let graph = WorkflowGraph::new(vec![plan.clone()]).unwrap();
    let mut metadata = TaskMetadata::new(
        "blocked_plan",
        target.to_path_buf(),
        None,
        TaskKind::Workflow,
        1,
    );
    metadata.runtime_options = Some(TaskOptions::default());
    metadata.status = TaskStatus::Blocked;
    metadata.set_test_graph(graph);
    metadata.steps = vec![blocked_step_metadata(
        &plan,
        StepStatus::Blocked,
        Some("artifacts/plan.md".to_owned()),
        Some("plan approval dismissed".to_owned()),
    )];
    let store = ArtifactStore::create(target, &metadata).unwrap();
    store
        .write_markdown_artifact("plan", "## Plan\n- blocked")
        .unwrap();
    store
}

fn create_blocked_review_checkpoint(target: &Utf8Path) -> ArtifactStore {
    let implement =
        mutating_step::<ImplementationResult>("implement", HarnessKind::FakeCodex, Vec::new())
            .unwrap();
    let review = read_only_step::<ReviewResultV3>(
        "review",
        HarnessKind::FakeAntigravity,
        vec!["implement".to_owned()],
    )
    .unwrap();
    let graph = WorkflowGraph::new(vec![implement.clone(), review.clone()]).unwrap();
    let mut metadata = TaskMetadata::new(
        "blocked_review",
        target.to_path_buf(),
        None,
        TaskKind::Workflow,
        1,
    );
    metadata.status = TaskStatus::Blocked;
    metadata.set_test_graph(graph);
    metadata.steps = vec![
        blocked_step_metadata(
            &implement,
            StepStatus::Completed,
            Some("artifacts/implement.json".to_owned()),
            None,
        ),
        blocked_step_metadata(
            &review,
            StepStatus::Blocked,
            Some("artifacts/review.json".to_owned()),
            Some("review blocked the workflow".to_owned()),
        ),
    ];
    let store = ArtifactStore::create(target, &metadata).unwrap();
    store
        .write_artifact(
            "implement",
            &json!({
                "summary": "implementation complete",
                "validation_summary": "not run",
                "file_line_stats": null,
                "patch_artifact": null,
                "changed_files": []
            }),
            &json!({"type": "object"}),
        )
        .unwrap();
    store
        .write_artifact(
            "review",
            &json!({"blockers": [{"impact":"high","issue":"blocked fixture issue"}]}),
            &json!({"type": "object"}),
        )
        .unwrap();
    store
}

fn create_blocked_tests_checkpoint(target: &Utf8Path) -> ArtifactStore {
    blocked_tests_with_id(target, "tests")
}

fn blocked_tests_with_id(target: &Utf8Path, id: &str) -> ArtifactStore {
    let implement =
        mutating_step::<ImplementationResult>("implement", HarnessKind::FakeCodex, Vec::new())
            .unwrap();
    let tests = Step::tool::<RunTestsResult>(
        id,
        ToolSpec::RunTests { commands: vec![] },
        vec!["implement".to_owned()],
        StepMode::ReadOnly,
    )
    .unwrap();
    let graph = WorkflowGraph::new(vec![implement.clone(), tests.clone()]).unwrap();
    let mut metadata = TaskMetadata::new(
        "blocked_tests",
        target.to_path_buf(),
        None,
        TaskKind::Workflow,
        1,
    );
    metadata.status = TaskStatus::Blocked;
    metadata.set_test_graph(graph);
    metadata.steps = vec![
        blocked_step_metadata(
            &implement,
            StepStatus::Completed,
            Some("artifacts/implement.json".to_owned()),
            None,
        ),
        blocked_step_metadata(
            &tests,
            StepStatus::Blocked,
            Some(format!("artifacts/{id}.json")),
            Some("workflow tests failed".to_owned()),
        ),
    ];
    let store = ArtifactStore::create(target, &metadata).unwrap();
    store
        .write_artifact(
            "implement",
            &json!({
                "summary": "implementation complete",
                "validation_summary": "not run",
                "file_line_stats": null,
                "patch_artifact": null,
                "changed_files": []
            }),
            &json!({"type": "object"}),
        )
        .unwrap();
    store
        .write_artifact(
            id,
            &json!({
                "passed": false,
                "summary": "tests failed",
                "commands": [{
                    "command": ["cargo", "test"],
                    "status_code": 1,
                    "success": false,
                    "stdout": "",
                    "stderr": "failed"
                }]
            }),
            &json!({"type": "object"}),
        )
        .unwrap();
    store
}

fn create_blocked_generic_checkpoint(target: &Utf8Path) -> ArtifactStore {
    let gate = read_only_step::<GateResult>("gate", HarnessKind::FakeCodex, Vec::new())
        .unwrap()
        .with_automation(StepAutomationMode::Manual);
    let graph = WorkflowGraph::new(vec![gate.clone()]).unwrap();
    let mut metadata = TaskMetadata::new(
        "blocked_generic",
        target.to_path_buf(),
        None,
        TaskKind::Workflow,
        1,
    );
    metadata.status = TaskStatus::Blocked;
    metadata.set_test_graph(graph);
    metadata.steps = vec![blocked_step_metadata(
        &gate,
        StepStatus::Blocked,
        Some("artifacts/gate.json".to_owned()),
        Some("checkpoint blocked the workflow".to_owned()),
    )];
    let store = ArtifactStore::create(target, &metadata).unwrap();
    store
        .write_artifact(
            "gate",
            &json!({"passed": true, "summary": "ok"}),
            &json!({"type": "object"}),
        )
        .unwrap();
    store
}

fn create_blocked_failure_checkpoint(target: &Utf8Path) -> ArtifactStore {
    let gate = read_only_step::<GateResult>("gate", HarnessKind::FakeCodex, Vec::new())
        .unwrap()
        .with_automation(StepAutomationMode::Manual);
    let graph = WorkflowGraph::new(vec![gate.clone()]).unwrap();
    let mut metadata = TaskMetadata::new(
        "blocked_failure",
        target.to_path_buf(),
        None,
        TaskKind::Workflow,
        1,
    );
    metadata.status = TaskStatus::Blocked;
    metadata.set_test_graph(graph);
    metadata.steps = vec![blocked_step_metadata(
        &gate,
        StepStatus::Blocked,
        None,
        Some("gate failed".to_owned()),
    )];
    ArtifactStore::create(target, &metadata).unwrap()
}

fn create_blocked_git_conflict_checkpoint(target: &Utf8Path) -> ArtifactStore {
    let tests = Step::tool::<RunTestsResult>(
        "tests",
        ToolSpec::RunTests { commands: vec![] },
        Vec::new(),
        StepMode::ReadOnly,
    )
    .unwrap();
    let git = Step::git_tool(
        "git",
        "tests",
        vec![],
        "workflow.plan_implement_review.git",
        vec!["tests".to_owned()],
        TEST_STEP_TIMEOUT,
    )
    .unwrap();
    let graph = WorkflowGraph::builder()
        .steps([tests.clone(), git.clone()])
        .final_step("git")
        .build()
        .unwrap();
    let mut metadata = TaskMetadata::new(
        "blocked_git",
        target.to_path_buf(),
        None,
        TaskKind::Workflow,
        1,
    );
    metadata.status = TaskStatus::Blocked;
    metadata.set_test_graph(graph);
    metadata.steps = vec![
        blocked_step_metadata(
            &tests,
            StepStatus::Completed,
            Some("artifacts/tests.json".to_owned()),
            None,
        ),
        blocked_step_metadata(
            &git,
            StepStatus::Blocked,
            None,
            Some("conflict resolution blocked the workflow".to_owned()),
        ),
    ];
    let store = ArtifactStore::create(target, &metadata).unwrap();
    store
        .write_artifact(
            "tests",
            &json!({"passed": true, "summary": "ok", "commands": []}),
            &json!({"type": "object"}),
        )
        .unwrap();
    store
        .write_execution_patch_file(
            "git",
            "original.patch",
            "diff --git a/README.md b/README.md\n",
        )
        .unwrap();
    store
        .write_step_auxiliary_json_artifact(
            "git",
            GIT_CONFLICT_RESULT_FILE,
            &GitConflictResolutionCheckpoint {
                summary: "resolved README".to_owned(),
                originally_conflicted_paths: vec!["README.md".to_owned()],
                status_porcelain: "M  README.md\n".to_owned(),
                file_line_stats: None,
            },
        )
        .unwrap();
    store
}

fn create_stale_head_retry_limit_blocked_task(target: &Utf8Path) -> ArtifactStore {
    let implement =
        mutating_step::<ImplementationResult>("implement", HarnessKind::FakeCodex, Vec::new())
            .unwrap();
    let review = read_only_step::<ReviewResultV3>(
        "review",
        HarnessKind::FakeAntigravity,
        vec!["implement".to_owned()],
    )
    .unwrap();
    let graph = WorkflowGraph::new(vec![implement.clone(), review.clone()]).unwrap();
    let mut metadata = TaskMetadata::new(
        "stale_head_blocked",
        target.to_path_buf(),
        None,
        TaskKind::Workflow,
        1,
    );
    metadata.status = TaskStatus::Blocked;
    metadata.set_test_graph(graph);
    let mut review_metadata = blocked_step_metadata(
        &review,
        StepStatus::Blocked,
        Some("artifacts/review.json".to_owned()),
        Some(
            "target HEAD changed from old to new during lifecycle worktree refresh conflict resolution; retry limit exceeded"
                .to_owned(),
        ),
    );
    review_metadata
        .retry_state
        .lifecycle_refresh_stale_head_retries_used = 1;
    metadata.steps = vec![
        blocked_step_metadata(
            &implement,
            StepStatus::Completed,
            Some("artifacts/implement.json".to_owned()),
            None,
        ),
        review_metadata,
    ];
    let store = ArtifactStore::create(target, &metadata).unwrap();
    store
        .write_artifact(
            "implement",
            &json!({
                "summary": "implementation complete",
                "validation_summary": "not run",
                "file_line_stats": null,
                "patch_artifact": null,
                "changed_files": []
            }),
            &json!({"type": "object"}),
        )
        .unwrap();
    store
        .write_artifact(
            "review",
            &json!({"blockers": []}),
            &json!({"type": "object"}),
        )
        .unwrap();
    store
}

fn create_lifecycle_refresh_scope_blocked_task(target: &Utf8Path) -> ArtifactStore {
    let implement =
        mutating_step::<ImplementationResult>("implement", HarnessKind::FakeCodex, Vec::new())
            .unwrap();
    let tests = Step::tool::<RunTestsResult>(
        "tests",
        ToolSpec::RunTests {
            commands: Vec::new(),
        },
        vec!["implement".to_owned()],
        StepMode::ReadOnly,
    )
    .unwrap();
    let graph = WorkflowGraph::new(vec![implement.clone(), tests.clone()]).unwrap();
    let mut metadata = TaskMetadata::new(
        "lifecycle_refresh_scope_blocked",
        target.to_path_buf(),
        None,
        TaskKind::Workflow,
        1,
    );
    metadata.status = TaskStatus::Blocked;
    metadata.set_test_graph(graph);
    let mut implement_metadata = blocked_step_metadata(
        &implement,
        StepStatus::Completed,
        Some("artifacts/implement.json".to_owned()),
        None,
    );
    implement_metadata.patch = Some("patches/implement.patch".to_owned());
    metadata.steps = vec![
        implement_metadata,
        blocked_step_metadata(
            &tests,
            StepStatus::Blocked,
            Some("artifacts/tests.json".to_owned()),
            Some("workflow lifecycle refresh patch replay failed: stray.txt".to_owned()),
        ),
    ];
    let store = ArtifactStore::create(target, &metadata).unwrap();
    store
        .write_artifact(
            "implement",
            &json!({
                "summary": "implementation complete",
                "validation_summary": "not run",
                "file_line_stats": null,
                "patch_artifact": null,
                "changed_files": ["README.md"]
            }),
            &json!({"type": "object"}),
        )
        .unwrap();
    store
        .write_patch_artifacts("implement", "diff --git a/README.md b/README.md\n")
        .unwrap();
    store
        .write_artifact(
            "tests",
            &json!({"passed": false, "summary": "blocked", "commands": []}),
            &json!({"type": "object"}),
        )
        .unwrap();
    store
        .write_question(
            "tests",
            &json!({
                "task_id": metadata.id,
                "step_id": "tests",
                "question": "stale failure checkpoint",
                "presentation": {"kind": "failure", "step": "tests"},
                "options": [],
                "output_schema": {"type": "object"}
            }),
        )
        .unwrap();
    store
}

fn create_live_answer_channel_closed_blocked_task(target: &Utf8Path) -> ArtifactStore {
    let plan = markdown_plan_step("plan", HarnessKind::FakeCodex, Vec::new()).unwrap();
    let graph = WorkflowGraph::new(vec![plan.clone()]).unwrap();
    let mut metadata = TaskMetadata::new(
        "live_answer_closed_blocked",
        target.to_path_buf(),
        None,
        TaskKind::Workflow,
        1,
    );
    metadata.status = TaskStatus::Blocked;
    metadata.set_test_graph(graph);
    metadata.steps = vec![blocked_step_metadata(
        &plan,
        StepStatus::Blocked,
        None,
        Some("live harness answer channel closed".to_owned()),
    )];
    let store = ArtifactStore::create(target, &metadata).unwrap();
    store
        .write_question(
            "plan",
            &json!({
                "task_id": metadata.id,
                "step_id": "plan",
                "question": "Behavior?",
                "presentation": {"kind": "question"},
                "options": [],
                "output_schema": {"type": "object"}
            }),
        )
        .unwrap();
    store
        .append_step_user_answer(
            "plan",
            "Behavior?",
            json!({"answer": "Behavior-preserving"}),
        )
        .unwrap();
    store
}

fn create_ordinary_blocked_failure_task(target: &Utf8Path) -> ArtifactStore {
    let plan = markdown_plan_step("plan", HarnessKind::FakeCodex, Vec::new()).unwrap();
    let graph = WorkflowGraph::new(vec![plan.clone()]).unwrap();
    let mut metadata = TaskMetadata::new(
        "ordinary_blocked_failure",
        target.to_path_buf(),
        None,
        TaskKind::Workflow,
        1,
    );
    metadata.status = TaskStatus::Blocked;
    metadata.set_test_graph(graph);
    metadata.steps = vec![blocked_step_metadata(
        &plan,
        StepStatus::Failed,
        None,
        Some("harness headless pty timed out after 30s".to_owned()),
    )];
    ArtifactStore::create(target, &metadata).unwrap()
}

async fn start_manual_git_conflict_checkpoint(
    post_conflict_test_fails: bool,
) -> ManualConflictCheckpointFixture {
    start_git_resolution(post_conflict_test_fails, false).await
}

async fn start_git_resolution(
    post_conflict_test_fails: bool,
    extra: bool,
) -> ManualConflictCheckpointFixture {
    let (temp, target) = temp_git_repo();
    let marker = target.join(".forgra/manual-git-conflict-check-count");
    let command = recording_test_command(
        &target,
        "manual-git-conflict-check",
        &marker,
        post_conflict_test_fails,
    );
    let fake = Arc::new(FakeHarnessAdapter::with_actions([
        (
            "plan".into(),
            vec![FakeAction::json(plan_value("## Plan\n- one"))],
        ),
        (
            "implement".into(),
            vec![FakeAction::json_with_effects(
                json!({
                    "changed_files": [],
                    "summary": "implementation complete",
                    "validation_summary": "not run"
                }),
                [FakeEffect::write_file(
                    "README.md".into(),
                    "implementation\n".into(),
                )],
            )],
        ),
        (
            "review".into(),
            vec![FakeAction::json(json!({"blockers": []}))],
        ),
        (
            "git_conflict_resolution".into(),
            vec![FakeAction::json_with_effects(
                json!({
                    "resolved": true,
                    "remaining_paths": [],
                    "blocker": null,
                    "summary": "resolved README"
                }),
                {
                    let mut effects = vec![FakeEffect::write_file_and_stage(
                        "README.md".into(),
                        "resolved manually\n".into(),
                    )];
                    if extra {
                        effects.push(FakeEffect::write_file(
                            "extra.txt".into(),
                            "also needed\n".into(),
                        ));
                    }
                    effects
                },
            )],
        ),
        (
            "git".into(),
            vec![FakeAction::json(commit_message_value(
                "Use manually resolved patch",
            ))],
        ),
    ]));
    let runner = fake_runner(
        Box::new(ReviewApprovalWorkflow {
            review_automation: StepAutomationMode::Automatic,
        }),
        fake.clone(),
    );
    let options = TaskOptions::with_run_test_commands([("tests".to_owned(), vec![command])])
        .with_automation(TaskAutomationMode::Manual);

    let mut waiting = runner
        .start_controlled_with_options(
            "review_approval",
            WorkflowInput {
                user_prompt: "test".into(),
                target: target.clone(),
                input: None,
                image_attachments: Vec::new(),
            },
            1,
            TaskControl::default(),
            options.clone(),
        )
        .await
        .unwrap();
    assert_eq!(waiting.status, TaskStatus::WaitingForUser);
    assert!(
        ArtifactStore::open(&target, waiting.task_id)
            .unwrap()
            .question_path("plan")
            .exists()
    );

    waiting = continue_checkpoint(&runner, &target, waiting.task_id, "plan", &options).await;
    assert_eq!(waiting.status, TaskStatus::WaitingForUser);
    waiting = continue_checkpoint(&runner, &target, waiting.task_id, "implement", &options).await;
    assert_eq!(waiting.status, TaskStatus::WaitingForUser);
    waiting = continue_checkpoint(&runner, &target, waiting.task_id, "tests", &options).await;
    assert_eq!(waiting.status, TaskStatus::WaitingForUser);
    advance_target(&target, "README.md", "target advanced\n", "advance readme").unwrap();
    waiting = continue_checkpoint(&runner, &target, waiting.task_id, "review", &options).await;
    assert_eq!(waiting.status, TaskStatus::WaitingForUser);

    ManualConflictCheckpointFixture {
        _temp: temp,
        target,
        marker,
        runner,
        fake,
        options,
        waiting,
    }
}

fn fake_runner(workflow: Box<dyn Workflow>, fake: Arc<FakeHarnessAdapter>) -> TaskRunner {
    let mut adapters = HarnessAdapterMap::new();
    adapters.insert(HarnessKind::Codex, fake.clone());
    adapters.insert(HarnessKind::Antigravity, fake);
    TaskRunner::new(WorkflowRegistry::new(vec![workflow]).unwrap(), adapters)
}

fn fake_builtin_runner(fake: Arc<FakeHarnessAdapter>) -> TaskRunner {
    let mut adapters = HarnessAdapterMap::new();
    adapters.insert(HarnessKind::Codex, fake.clone());
    adapters.insert(HarnessKind::Antigravity, fake);
    TaskRunner::new(
        WorkflowRegistry::new(crate::workflows::built_in_workflows()).unwrap(),
        adapters,
    )
}

fn workflow_input(target: &Utf8Path, prompt: &str) -> WorkflowInput {
    WorkflowInput {
        user_prompt: prompt.to_owned(),
        target: target.to_path_buf(),
        input: None,
        image_attachments: Vec::new(),
    }
}

fn reached_rate_limit(provider: HarnessKind) -> ProviderRateLimitCheck {
    ProviderRateLimitCheck::Reached(ProviderRateLimitDetails {
        provider,
        explicit_reached: true,
        reset_credits: Default::default(),
        windows: vec![ProviderRateLimitWindow {
            duration_mins: CODEX_FIVE_HOUR_WINDOW_MINS,
            used_percent: 100.0,
            resets_at_epoch_secs: Some(1_234),
        }],
    })
}

fn unknown_rate_limit(provider: HarnessKind) -> ProviderRateLimitCheck {
    ProviderRateLimitCheck::Unknown {
        provider,
        reason: "test unknown".to_owned(),
    }
}

fn implementation_edit(path: &str, contents: &str) -> FakeAction {
    FakeAction::json_with_effects(
        json!({
            "changed_files": [],
            "summary": "Edited file",
            "validation_summary": "Scheduled Tests"
        }),
        [FakeEffect::write_file(path.into(), contents.into())],
    )
}

fn empty_implementation() -> FakeAction {
    FakeAction::json(
        json!({"changed_files":[],"summary":"Already done","validation_summary":"Checked","patch_artifact":null,"file_line_stats":null}),
    )
}

fn live_control(modes: &[(&str, StepAutomationMode)]) -> TaskControl {
    workflow_control("plan_implement_review", modes)
}

fn workflow_control(workflow: &str, modes: &[(&str, StepAutomationMode)]) -> TaskControl {
    let steps = modes
        .iter()
        .map(|(id, mode)| ((*id).to_owned(), *mode))
        .collect();
    let (_, rx) =
        tokio::sync::watch::channel(WorkspaceAutomation::from([(workflow.to_owned(), steps)]));
    TaskControl {
        live_automation: Some(rx),
        ..Default::default()
    }
}

fn builtin_with_edits(edits: Vec<FakeAction>) -> (TaskRunner, Arc<FakeHarnessAdapter>) {
    let fake = Arc::new(FakeHarnessAdapter::with_actions([
        ("plan".into(), vec![FakeAction::text("Edit file".into())]),
        (
            "plan_difficulty".into(),
            vec![FakeAction::json(difficulty_response(
                "low",
                "Local edit. Verify the result.",
            ))],
        ),
        ("implement".into(), edits),
        (
            "review".into(),
            vec![FakeAction::json(json!({"blockers": []}))],
        ),
        (
            "git".into(),
            vec![FakeAction::json(commit_message_value("Apply edits"))],
        ),
    ]));
    let runner = fake_builtin_runner(fake.clone())
        .with_rate_limit_reader(Arc::new(ScriptedRateLimitReader::default()));
    (runner, fake)
}

fn difficulty_response(tier: &str, reason: &str) -> serde_json::Value {
    let (raw, a, b, c, d) = match tier {
        "low" => (2, 1, 0, 0, 0),
        "medium" => (4, 1, 1, 1, 0),
        "high" => (7, 2, 2, 1, 1),
        "xhigh" => (9, 3, 2, 2, 1),
        _ => panic!("unknown fixture tier"),
    };
    json!({"difficulty":raw,"architectural_interactions":a,"implementation_complexity":b,
        "defect_risk":c,"verification_difficulty":d,"material_risks":[],"reason":reason})
}

fn create_run_with_status(
    target: &Utf8Path,
    workflow_id: &str,
    status: TaskStatus,
) -> TaskMetadata {
    let mut metadata = TaskMetadata::new(
        workflow_id,
        target.to_path_buf(),
        None,
        TaskKind::Workflow,
        1,
    );
    metadata.set_status(status);
    ArtifactStore::create(target, &metadata).unwrap();
    metadata
}

fn mark_task_queued(target: &Utf8Path, task_id: Uuid) {
    let store = ArtifactStore::open(target, task_id).unwrap();
    let mut metadata = store.read_metadata().unwrap();
    store
        .set_task_status(&mut metadata, TaskStatus::Queued)
        .unwrap();
}

fn archived_attempt_file(
    store: &ArtifactStore,
    step_id: &str,
    attempt: u32,
    file_name: &str,
) -> Utf8PathBuf {
    let metadata = store.read_metadata().unwrap();
    let execution = metadata
        .step_execution(step_id, attempt)
        .unwrap_or_else(|| panic!("missing execution for {step_id} attempt {attempt}"));
    store.root().join(&execution.execution_dir).join(file_name)
}

fn assert_archived_attempt_contains(
    store: &ArtifactStore,
    step_id: &str,
    attempt: u32,
    file_name: &str,
    needle: &str,
) {
    let path = archived_attempt_file(store, step_id, attempt, file_name);
    let text = fs::read_to_string(&path).unwrap_or_else(|error| {
        panic!("reading archived attempt file {path}: {error}");
    });
    assert!(
        text.contains(needle),
        "expected {path} to contain {needle:?}, got {text:?}"
    );
}

fn assert_archived_attempt_label(
    store: &ArtifactStore,
    step_id: &str,
    attempt: u32,
    file_name: &str,
) {
    let path = archived_attempt_file(store, step_id, attempt, file_name);
    assert!(path.exists(), "missing execution artifact {path}");
}

fn assert_execution_artifact(
    store: &ArtifactStore,
    execution: &crate::artifacts::StepExecutionRecord,
    file_name: &str,
) {
    let path = format!("{}/{file_name}", execution.execution_dir);
    assert!(
        execution
            .artifact_paths
            .iter()
            .any(|artifact| artifact == &path),
        "missing {path} in {execution:?}"
    );
    assert!(store.root().join(&path).exists(), "missing file {path}");
}

fn latest_auxiliary_artifact_path(store: &ArtifactStore, step_id: &str, label: &str) -> String {
    let metadata = store.read_metadata().unwrap();
    metadata
        .step(step_id)
        .unwrap()
        .auxiliary_artifacts
        .iter()
        .rev()
        .find(|artifact| artifact.label == label)
        .unwrap_or_else(|| panic!("missing auxiliary artifact {step_id}/{label}"))
        .path
        .clone()
}

fn read_latest_auxiliary_text(store: &ArtifactStore, step_id: &str, label: &str) -> String {
    let path = latest_auxiliary_artifact_path(store, step_id, label);
    fs::read_to_string(store.root().join(path)).unwrap()
}

fn read_latest_auxiliary_json<T: serde::de::DeserializeOwned>(
    store: &ArtifactStore,
    step_id: &str,
    label: &str,
) -> T {
    let path = latest_auxiliary_artifact_path(store, step_id, label);
    read_json(store.root().join(path)).unwrap()
}

type ScriptedAction = Box<dyn Fn(HarnessRequest) -> Result<HarnessResponse> + Send + Sync>;

#[derive(Default)]
struct ScriptedHarnessAdapter {
    actions: Mutex<BTreeMap<String, VecDeque<ScriptedAction>>>,
    calls: Mutex<Vec<String>>,
}

impl ScriptedHarnessAdapter {
    fn with_actions(actions: impl IntoIterator<Item = (String, Vec<ScriptedAction>)>) -> Self {
        let adapter = Self::default();
        {
            let mut guard = adapter.actions.lock().expect("scripted actions lock");
            for (step, actions) in actions {
                guard.insert(step, actions.into());
            }
        }
        adapter
    }

    fn calls(&self) -> Vec<String> {
        self.calls.lock().expect("scripted calls lock").clone()
    }
}

#[async_trait::async_trait]
impl HarnessAdapter for ScriptedHarnessAdapter {
    async fn execute(&self, request: HarnessRequest) -> Result<HarnessResponse> {
        self.calls
            .lock()
            .expect("scripted calls lock")
            .push(request.step_id.clone());
        let action = {
            let mut guard = self.actions.lock().expect("scripted actions lock");
            guard
                .get_mut(&request.step_id)
                .and_then(VecDeque::pop_front)
                .ok_or_else(|| {
                    anyhow!(
                        "no scripted action configured for step '{}'",
                        request.step_id
                    )
                })?
        };
        action(request)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct RateLimitCheckCall {
    step_id: String,
    harness: HarnessKind,
    harness_role: Option<HarnessRole>,
}

#[derive(Default)]
struct ScriptedRateLimitReader {
    checks: Mutex<VecDeque<ProviderRateLimitCheck>>,
    calls: Mutex<Vec<RateLimitCheckCall>>,
}

impl ScriptedRateLimitReader {
    fn with_checks(checks: impl IntoIterator<Item = ProviderRateLimitCheck>) -> Self {
        Self {
            checks: Mutex::new(checks.into_iter().collect()),
            calls: Mutex::new(Vec::new()),
        }
    }

    fn calls(&self) -> Vec<RateLimitCheckCall> {
        self.calls.lock().expect("rate-limit calls lock").clone()
    }
}

#[async_trait::async_trait]
impl ProviderRateLimitReader for ScriptedRateLimitReader {
    async fn check(&self, request: ProviderRateLimitRequest) -> ProviderRateLimitCheck {
        self.calls
            .lock()
            .expect("rate-limit calls lock")
            .push(RateLimitCheckCall {
                step_id: request.step_id.clone(),
                harness: request.harness,
                harness_role: request.harness_role,
            });
        self.checks
            .lock()
            .expect("rate-limit checks lock")
            .pop_front()
            .unwrap_or_else(|| ProviderRateLimitCheck::Unknown {
                provider: request.harness,
                reason: "test default".to_owned(),
            })
    }
}

#[derive(Default)]
struct LiveSemanticQuestionAdapter {
    answer: Mutex<Option<HarnessLiveAnswer>>,
    fail: Option<tokio::sync::Notify>,
}

impl LiveSemanticQuestionAdapter {
    fn answer(&self) -> Option<HarnessLiveAnswer> {
        self.answer
            .lock()
            .expect("live semantic question answer lock")
            .clone()
    }
}

#[async_trait::async_trait]
impl HarnessAdapter for LiveSemanticQuestionAdapter {
    async fn execute(&self, request: HarnessRequest) -> Result<HarnessResponse> {
        let sender = request
            .execution
            .output
            .event_sender
            .as_ref()
            .expect("event sender");
        sender
            .send(HarnessStreamEvent::SemanticTranscript {
                step_id: request.step_id.clone(),
                event: TranscriptEvent::agent("semantic before question"),
            })
            .expect("semantic event receiver");
        sender
            .send(HarnessStreamEvent::UserQuestion {
                step_id: request.step_id.clone(),
                batch: HarnessUserQuestion {
                    explain: None,
                    question: "Live choice?".to_owned(),
                    options: vec![
                        UserQuestionOption {
                            label: "First".to_owned(),
                            description: "first option".to_owned(),
                            recommended: false,
                        },
                        UserQuestionOption {
                            label: "Second".to_owned(),
                            description: "second option".to_owned(),
                            recommended: true,
                        },
                    ],
                    kind: HarnessQuestionKind::Clarification,
                    restored_indices: Vec::new(),
                }
                .into(),
            })
            .expect("user question receiver");
        sender
            .send(HarnessStreamEvent::SemanticTranscript {
                step_id: request.step_id.clone(),
                event: TranscriptEvent::agent("work while waiting"),
            })
            .unwrap();
        // Signal the test only after the preceding event has entered the batcher.
        sender
            .send(HarnessStreamEvent::Progress {
                step_id: request.step_id.clone(),
                update: crate::agent_progress::Update::Reset,
            })
            .unwrap();
        if let Some(fail) = &self.fail {
            tokio::time::timeout(Duration::from_secs(5), fail.notified())
                .await
                .unwrap();
            return Err(crate::acp::Stalled(20).into());
        }

        let receiver = request
            .execution
            .control
            .live_answer_receiver
            .clone()
            .expect("live answer receiver");
        let answer = tokio::task::spawn_blocking(move || {
            receiver
                .lock()
                .expect("live answer receiver lock")
                .recv()
                .map_err(|_| anyhow!("live answer receiver closed"))
        })
        .await??;
        *self
            .answer
            .lock()
            .expect("live semantic question answer lock") = Some(answer);

        scripted_json_response(json!({
            "passed": true,
            "summary": "done"
        }))
    }
}

fn scripted_action(
    action: impl Fn(HarnessRequest) -> Result<HarnessResponse> + Send + Sync + 'static,
) -> ScriptedAction {
    Box::new(action)
}

fn transcript_contains_harness_answer_quote(source: &str, expected_quote: &str) -> bool {
    if let Ok(Some(events)) = crate::artifacts::decode_transcript_events(source) {
        return events
            .iter()
            .any(|event| is_harness_answer_quote_event(event, expected_quote));
    }
    crate::artifacts::visible_transcript_text(source).contains(expected_quote)
}

fn decoded_transcript_text(source: &str) -> String {
    if let Ok(Some(events)) = crate::artifacts::decode_transcript_events(source) {
        return events.iter().map(TranscriptEvent::body).collect();
    }
    crate::artifacts::visible_transcript_text(source)
}

fn is_harness_answer_quote_event(event: &TranscriptEvent, expected_quote: &str) -> bool {
    matches!(event, TranscriptEvent::ToolCall { method, body, status: Some(state), .. }
        if method == crate::user_questions::EXCHANGE && state == "answered" && body == expected_quote)
}

fn scripted_usage_failure(usage: StepUsageMetrics, message: &'static str) -> ScriptedAction {
    scripted_action(move |request| {
        request
            .execution
            .output
            .event_sender
            .as_ref()
            .expect("event sender")
            .send(HarnessStreamEvent::Usage {
                step_id: request.step_id.clone(),
                usage,
                request_usage: Vec::new(),
            })
            .expect("usage receiver");
        Err(anyhow!(message))
    })
}

fn scripted_runner(workflow: Box<dyn Workflow>, adapter: Arc<dyn HarnessAdapter>) -> TaskRunner {
    let mut adapters = HarnessAdapterMap::new();
    adapters.insert(HarnessKind::Codex, adapter.clone());
    adapters.insert(HarnessKind::OpenCode, adapter.clone());
    adapters.insert(HarnessKind::Antigravity, adapter);
    TaskRunner::new(WorkflowRegistry::new(vec![workflow]).unwrap(), adapters)
}

fn scripted_json_response(value: serde_json::Value) -> Result<HarnessResponse> {
    Ok(HarnessResponse {
        stdout: serde_json::to_string(&value)?,
        stderr: String::new(),
        final_prompt: None,
        output: Some(HarnessOutput::Json(value)),
        user_question: None,
        actual_invocation: None,
        usage: crate::artifacts::StepUsageMetrics::default(),
        request_usage: Vec::new(),
    })
}

fn scripted_json_response_with_usage(
    value: serde_json::Value,
    usage: StepUsageMetrics,
) -> Result<HarnessResponse> {
    Ok(HarnessResponse {
        stdout: serde_json::to_string(&value)?,
        stderr: String::new(),
        final_prompt: None,
        output: Some(HarnessOutput::Json(value)),
        user_question: None,
        actual_invocation: None,
        usage,
        request_usage: Vec::new(),
    })
}

fn scripted_invalid_json_response_with_usage(
    text: &str,
    usage: StepUsageMetrics,
) -> HarnessResponse {
    HarnessResponse {
        stdout: text.to_owned(),
        stderr: String::new(),
        final_prompt: None,
        output: None,
        user_question: None,
        actual_invocation: None,
        usage,
        request_usage: Vec::new(),
    }
}

fn scripted_invalid_json_response(text: &str) -> HarnessResponse {
    HarnessResponse {
        stdout: text.to_owned(),
        stderr: String::new(),
        final_prompt: None,
        output: None,
        user_question: None,
        actual_invocation: None,
        usage: crate::artifacts::StepUsageMetrics::default(),
        request_usage: Vec::new(),
    }
}

fn scripted_markdown_response(markdown: &str) -> HarnessResponse {
    HarnessResponse {
        stdout: markdown.to_owned(),
        stderr: String::new(),
        final_prompt: None,
        output: Some(HarnessOutput::Markdown(markdown.to_owned())),
        user_question: None,
        actual_invocation: None,
        usage: crate::artifacts::StepUsageMetrics::default(),
        request_usage: Vec::new(),
    }
}

fn scripted_user_question_response(question: &str) -> HarnessResponse {
    HarnessResponse {
        stdout: question.to_owned(),
        stderr: String::new(),
        final_prompt: None,
        output: None,
        user_question: Some(
            HarnessUserQuestion {
                explain: None,
                question: question.to_owned(),
                options: vec![UserQuestionOption {
                    label: "Use latest".to_owned(),
                    description: "Resume against the latest local commit.".to_owned(),
                    recommended: true,
                }],
                kind: HarnessQuestionKind::Clarification,
                restored_indices: Vec::new(),
            }
            .into(),
        ),
        actual_invocation: None,
        usage: crate::artifacts::StepUsageMetrics::default(),
        request_usage: Vec::new(),
    }
}

fn advance_target(root: &Utf8Path, path: &str, contents: &str, message: &str) -> Result<()> {
    let path_buf = root.join(path);
    if let Some(parent) = path_buf.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(&path_buf, contents)?;
    commit_path(root, path, message);
    Ok(())
}

fn flaky_test_command(target: &Utf8Path) -> Vec<String> {
    let marker = target.join(".forgra").join("flaky-check-state");
    fs::create_dir_all(marker.parent().unwrap()).unwrap();
    let windows_marker = marker.as_str().replace('"', "\"\"");
    let unix_marker = marker.as_str().replace('\'', "'\\''");
    let windows_body = format!(
        r#"@echo off
if exist "{windows_marker}" (
  echo ok after rework
  exit /b 0
)
echo first failed stdout
echo first failed stderr 1>&2
echo state>"{windows_marker}"
exit /b 1
"#
    );
    let unix_body = format!(
        r#"if [ -f '{unix_marker}' ]; then
  echo "ok after rework"
  exit 0
fi
echo "first failed stdout"
echo "first failed stderr" >&2
echo state > '{unix_marker}'
exit 1
"#
    );
    write_test_script(target, "flaky-check", &windows_body, &unix_body)
}

fn failing_test_command_until_pass(
    target: &Utf8Path,
    name: &str,
    failures_before_success: usize,
) -> Vec<String> {
    let markers = (0..failures_before_success)
        .map(|index| {
            target
                .join(".forgra")
                .join(format!("{name}-failure-{index}"))
        })
        .collect::<Vec<_>>();
    for marker in &markers {
        fs::create_dir_all(marker.parent().unwrap()).unwrap();
    }
    let mut windows_body = String::from("@echo off\r\n");
    for marker in &markers {
        let marker = marker.as_str().replace('"', "\"\"");
        windows_body.push_str(&format!(
            "if not exist \"{marker}\" (\r\n  echo state>\"{marker}\"\r\n  echo persistent failed stdout\r\n  echo persistent failed stderr 1>&2\r\n  exit /b 1\r\n)\r\n"
        ));
    }
    windows_body.push_str("echo ok after manual retry\r\nexit /b 0\r\n");
    let mut unix_body = String::new();
    for marker in &markers {
        let marker = marker.as_str().replace('\'', "'\\''");
        unix_body.push_str(&format!(
            "if [ ! -f '{marker}' ]; then\n  echo state > '{marker}'\n  echo \"persistent failed stdout\"\n  echo \"persistent failed stderr\" >&2\n  exit 1\nfi\n"
        ));
    }
    unix_body.push_str("echo \"ok after manual retry\"\nexit 0\n");
    write_test_script(target, name, &windows_body, &unix_body)
}

fn consecutive_failure_test_command(target: &Utf8Path) -> Vec<String> {
    let clippy_marker = target.join(".forgra").join("clippy-rework-check");
    let fmt_marker = target.join(".forgra").join("formatting-rework-check");
    fs::create_dir_all(clippy_marker.parent().unwrap()).unwrap();
    let windows_clippy = clippy_marker.as_str().replace('"', "\"\"");
    let windows_fmt = fmt_marker.as_str().replace('"', "\"\"");
    let unix_clippy = clippy_marker.as_str().replace('\'', "'\\''");
    let unix_fmt = fmt_marker.as_str().replace('\'', "'\\''");
    let windows_body = format!(
        r#"@echo off
if not exist "{windows_clippy}" (
  echo state>"{windows_clippy}"
  echo clippy failed stdout
  echo clippy failed stderr 1>&2
  exit /b 1
)
if not exist "{windows_fmt}" (
  echo state>"{windows_fmt}"
  echo formatting failed stdout
  echo formatting failed stderr 1>&2
  exit /b 1
)
echo all checks passed
exit /b 0
"#
    );
    let unix_body = format!(
        r#"if [ ! -f '{unix_clippy}' ]; then
  echo state > '{unix_clippy}'
  echo "clippy failed stdout"
  echo "clippy failed stderr" >&2
  exit 1
fi
if [ ! -f '{unix_fmt}' ]; then
  echo state > '{unix_fmt}'
  echo "formatting failed stdout"
  echo "formatting failed stderr" >&2
  exit 1
fi
echo "all checks passed"
exit 0
"#
    );
    write_test_script(
        target,
        "consecutive-rework-check",
        &windows_body,
        &unix_body,
    )
}

fn always_failing_test_command(target: &Utf8Path) -> Vec<String> {
    write_test_script(
        target,
        "always-failing-rework-check",
        r#"@echo off
echo always failed stdout
echo always failed stderr 1>&2
exit /b 1
"#,
        r#"echo "always failed stdout"
echo "always failed stderr" >&2
exit 1
"#,
    )
}

fn passing_test_command(target: &Utf8Path) -> Vec<String> {
    write_test_script(
        target,
        "passing-check",
        r#"@echo off
echo passing check
exit /b 0
"#,
        r#"echo "passing check"
exit 0
"#,
    )
}

fn worktree_mutating_test_command(target: &Utf8Path) -> Vec<String> {
    write_test_script(
        target,
        "mutating-check",
        r#"@echo off
echo changed>readonly-check-mutated.txt
exit /b 0
"#,
        r#"echo changed > readonly-check-mutated.txt
exit 0
"#,
    )
}

fn failing_worktree_mutating_test_command(target: &Utf8Path) -> Vec<String> {
    write_test_script(
        target,
        "failing-mutating-check",
        r#"@echo off
echo changed>readonly-check-failed-mutated.txt
exit /b 1
"#,
        r#"echo changed > readonly-check-failed-mutated.txt
exit 1
"#,
    )
}

fn read_only_warning_artifact(
    store: &ArtifactStore,
    metadata: &TaskMetadata,
    step_id: &str,
    attempt: u32,
) -> serde_json::Value {
    let file_name = read_only_worktree_warning_file_name(attempt);
    let step = metadata.step(step_id).expect("step metadata");
    let artifact = step
        .auxiliary_artifacts
        .iter()
        .find(|artifact| artifact.label == file_name)
        .expect("read-only warning artifact");
    crate::artifacts::read_json(store.root().join(&artifact.path)).unwrap()
}

fn read_only_violation_artifact(
    store: &ArtifactStore,
    metadata: &TaskMetadata,
    step_id: &str,
    attempt: u32,
) -> serde_json::Value {
    let file_name = read_only_worktree_violation_file_name(attempt);
    let step = metadata.step(step_id).expect("step metadata");
    let artifact = step
        .auxiliary_artifacts
        .iter()
        .find(|artifact| artifact.label == file_name)
        .expect("read-only violation artifact");
    crate::artifacts::read_json(store.root().join(&artifact.path)).unwrap()
}

fn assert_read_only_warning_path(
    store: &ArtifactStore,
    metadata: &TaskMetadata,
    step_id: &str,
    attempt: u32,
    kind: &str,
    path: &str,
) -> serde_json::Value {
    let step = metadata.step(step_id).expect("step metadata");
    assert!(
        step.warnings
            .iter()
            .any(|warning| warning.contains(&format!("read-only step '{step_id}' modified"))),
        "missing warning for step {step_id}: {:?}",
        step.warnings
    );
    let artifact = read_only_warning_artifact(store, metadata, step_id, attempt);
    assert_eq!(artifact["step_id"], step_id);
    assert_eq!(artifact["attempt"], attempt);
    assert!(
        artifact["changed_paths"][kind]
            .as_array()
            .expect("changed path array")
            .contains(&json!(path)),
        "artifact did not classify {path} as {kind}: {artifact:#}"
    );
    artifact
}

fn assert_read_only_violation_path(
    store: &ArtifactStore,
    metadata: &TaskMetadata,
    step_id: &str,
    attempt: u32,
    kind: &str,
    path: &str,
) -> serde_json::Value {
    let step = metadata.step(step_id).expect("step metadata");
    assert!(
        step.warnings.is_empty(),
        "violation must not write warnings"
    );
    let artifact = read_only_violation_artifact(store, metadata, step_id, attempt);
    assert_eq!(artifact["step_id"], step_id);
    assert_eq!(artifact["attempt"], attempt);
    assert!(
        artifact["changed_paths"][kind]
            .as_array()
            .expect("changed path array")
            .contains(&json!(path)),
        "artifact did not classify {path} as {kind}: {artifact:#}"
    );
    artifact
}

fn delayed_marker_test_command(
    target: &Utf8Path,
    name: &str,
    marker: &Utf8Path,
    delay_seconds: u64,
) -> Vec<String> {
    if cfg!(windows) {
        let path = target.join(format!("{name}.ps1"));
        let marker = marker.as_str().replace('\'', "''");
        let body = format!(
            "Start-Sleep -Seconds {delay_seconds}\nSet-Content -LiteralPath '{marker}' -Value done\n"
        );
        fs::write(&path, body).unwrap();
        vec![
            "powershell".to_owned(),
            "-NoProfile".to_owned(),
            "-ExecutionPolicy".to_owned(),
            "Bypass".to_owned(),
            "-File".to_owned(),
            path.to_string(),
        ]
    } else {
        let path = target.join(format!("{name}.sh"));
        let marker = marker.as_str().replace('\'', "'\\''");
        let body = format!("sleep {delay_seconds}\necho done > '{marker}'\n");
        fs::write(&path, body).unwrap();
        vec!["sh".to_owned(), path.to_string()]
    }
}

#[cfg(windows)]
fn windows_descendant_marker_test_command(
    target: &Utf8Path,
    name: &str,
    marker: &Utf8Path,
    descendant_delay_ms: u64,
    root_delay_ms: Option<u64>,
) -> Vec<String> {
    let child_path = target.join(format!("{name}-descendant.ps1"));
    let parent_path = target.join(format!("{name}.cmd"));
    let marker = marker.as_str().replace('\'', "''");
    fs::write(
        &child_path,
        format!(
            "Start-Sleep -Milliseconds {descendant_delay_ms}\nSet-Content -LiteralPath '{marker}' -Value done\n"
        ),
    )
    .unwrap();

    let root_sleep = root_delay_ms
        .map(|milliseconds| {
            format!(
                "powershell -NoProfile -ExecutionPolicy Bypass -Command \"Start-Sleep -Milliseconds {milliseconds}\"\r\n"
            )
        })
        .unwrap_or_default();
    fs::write(
        &parent_path,
        format!(
            "@echo off\r\nstart \"\" /B powershell -NoProfile -ExecutionPolicy Bypass -File \"{child_path}\"\r\n{root_sleep}exit /b 0\r\n"
        ),
    )
    .unwrap();

    vec!["cmd".to_owned(), "/C".to_owned(), parent_path.to_string()]
}

fn recording_test_command(
    target: &Utf8Path,
    name: &str,
    marker: &Utf8Path,
    first_passes_only: bool,
) -> Vec<String> {
    if cfg!(windows) {
        let path = target.join(format!("{name}.cmd"));
        let body = if first_passes_only {
            format!(
                "@echo off\r\nif exist \"{marker}\" (\r\n  echo second run failed\r\n  exit /b 1\r\n)\r\necho run>\"{marker}\"\r\nexit /b 0\r\n"
            )
        } else {
            format!("@echo off\r\necho run>>\"{marker}\"\r\nexit /b 0\r\n")
        };
        fs::write(&path, body).unwrap();
        vec!["cmd".to_owned(), "/C".to_owned(), path.to_string()]
    } else {
        let path = target.join(format!("{name}.sh"));
        let marker = marker.as_str().replace('\'', "'\\''");
        let body = if first_passes_only {
            format!(
                "if [ -f '{marker}' ]; then\n  echo 'second run failed'\n  exit 1\nfi\necho run > '{marker}'\nexit 0\n"
            )
        } else {
            format!("echo run >> '{marker}'\nexit 0\n")
        };
        fs::write(&path, body).unwrap();
        vec!["sh".to_owned(), path.to_string()]
    }
}

fn write_test_script(
    target: &Utf8Path,
    name: &str,
    windows_body: &str,
    unix_body: &str,
) -> Vec<String> {
    if cfg!(windows) {
        let path = target.join(format!("{name}.cmd"));
        fs::write(&path, windows_body).unwrap();
        vec!["cmd".to_owned(), "/C".to_owned(), path.to_string()]
    } else {
        let path = target.join(format!("{name}.sh"));
        fs::write(&path, unix_body).unwrap();
        vec!["sh".to_owned(), path.to_string()]
    }
}

fn plan_value(markdown: &str) -> serde_json::Value {
    json!({
        "passed": true,
        "summary": markdown
    })
}

fn feature_suggestions_value(count: usize) -> serde_json::Value {
    json!({
        "research_status": "succeeded",
        "research_summary": "Current research completed.",
        "features": (0..count)
            .map(|index| {
                json!({
                    "title": format!("Feature {index}"),
                    "rationale": format!("Reason {index}."),
                    "score": 100_u32.saturating_sub(index as u32),
                    "evidence": [{
                        "kind": "external",
                        "summary": format!("Signal {index}."),
                        "url": format!("https://example.com/{index}")
                    }]
                })
            })
            .collect::<Vec<_>>()
    })
}

fn for_each_items_value(items: &[&str]) -> serde_json::Value {
    json!({ "items": items })
}

fn audit_codebase_modules_value(modules: Vec<serde_json::Value>) -> serde_json::Value {
    json!({ "modules": modules })
}

fn audit_codebase_module_value(name: &str, paths: Vec<&str>) -> serde_json::Value {
    json!({
        "name": name,
        "description": format!("{name} module."),
        "paths": paths,
        "rationale": format!("Audit {name}.")
    })
}

fn audit_codebase_summary_value(findings: Vec<serde_json::Value>) -> serde_json::Value {
    json!({
        "summary": "Audit summary.",
        "findings": findings,
        "gaps": []
    })
}

fn audit_codebase_finding_value(
    title: &str,
    severity: &str,
    affected_module: &str,
    fix_prompt: &str,
) -> serde_json::Value {
    json!({
        "title": title,
        "severity": severity,
        "confidence": "high",
        "module": affected_module,
        "category": "reliability",
        "evidence": "Finding evidence",
        "location": {
            "path": "src/queue.rs",
            "line_start": 1,
            "line_end": 1
        },
        "impact": "User-visible failure",
        "recommendation": "Apply the recommended fix.",
        "fix_prompt": fix_prompt,
    })
}

fn commit_message_value(subject: &str) -> serde_json::Value {
    json!({
        "subject": subject,
        "body": null
    })
}

fn write_test_skill(root: &Utf8Path, name: &str) {
    let dir = root.join(format!(".agents/skills/{name}"));
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("SKILL.md"),
        format!("---\nname: {name}\n---\nSkill body\n"),
    )
    .unwrap();
}

fn recorded_step_worktree(target: &Utf8Path, task_id: Uuid, step_id: &str) -> Utf8PathBuf {
    ArtifactStore::open(target, task_id)
        .unwrap()
        .read_metadata()
        .unwrap()
        .step(step_id)
        .and_then(|step| step.worktree.clone())
        .unwrap_or_else(|| panic!("step '{step_id}' did not record a worktree"))
}

fn commit_path(root: &Utf8Path, path: &str, message: &str) {
    crate::git::run_git_status_at(root, ["add", "--", path]).unwrap();
    crate::git::run_git_status_at(root, ["commit", "-m", message]).unwrap();
}

async fn fix_with_live_question(
    adapter: Arc<dyn HarnessAdapter>,
    ask: &ArtifactStore,
    store: &ArtifactStore,
    review: &(dyn Fn(fix::Review) + Sync),
) -> Result<String> {
    struct QuestionBeforeRepair(Arc<dyn HarnessAdapter>);

    #[async_trait::async_trait]
    impl HarnessAdapter for QuestionBeforeRepair {
        async fn execute(&self, request: HarnessRequest) -> Result<HarnessResponse> {
            let question = LiveSemanticQuestionAdapter::default();
            question.execute(request.clone()).await?;
            assert_eq!(question.answer().unwrap().selected_index, 1);
            self.0.execute(request).await
        }
    }

    let runner = scripted_runner(
        Box::new(StepsWorkflow { steps: vec![] }),
        Arc::new(QuestionBeforeRepair(adapter)),
    );
    let (sender, mut events) = mpsc::unbounded_channel();
    let (answers, receiver) = mpsc::unbounded_channel();
    let control = TaskControl {
        event_sender: Some(sender),
        live_answer_receiver: Some(Arc::new(TokioMutex::new(receiver))),
        ..TaskControl::default()
    };
    answers.send(HarnessLiveAnswer {
        selected_index: 1,
        selected_indices: vec![],
        answer: json!({}),
        notes: None,
    })?;
    let result = fix::recover(
        &runner,
        ask,
        store,
        &store.read_metadata()?,
        &control,
        review,
        &|_| {},
    )
    .await?;
    assert!(
        std::iter::from_fn(|| events.try_recv().ok()).any(|event| matches!(
            event,
            TaskEvent::Harness(HarnessStreamEvent::UserQuestion { .. })
        ))
    );
    Ok(result)
}

async fn assert_failed_harness_invocation_persists_usage(
    usage: StepUsageMetrics,
    request_usage: Vec<crate::artifacts::RequestUsageRecord>,
) {
    let (_temp, target) = temp_git_repo();
    let expected_request_usage = request_usage.clone();
    let mut approval = crate::harness_adapters::approval::Resolution::resolve(
        &HarnessOptions {
            approval_policy: Some(ApprovalPolicy::ProviderAuto),
            ..Default::default()
        },
        CodexSandboxMode::WorkspaceWrite,
        true,
    );
    approval.provider_sandbox = Some("workspace-write".into());
    if usage.is_empty() {
        approval.fallback("Native unavailable");
    }
    let negotiated = approval.clone();
    let mut step =
        read_only_step::<GateResult>("plan", HarnessKind::FakeCodex, Vec::new()).unwrap();
    step.retries.process_retries = 1;
    let adapter = Arc::new(ScriptedHarnessAdapter::with_actions([(
        "plan".into(),
        vec![
            scripted_action(move |request| {
                request.execution.output.record_approval(&negotiated);
                request
                    .execution
                    .output
                    .event_sender
                    .as_ref()
                    .expect("event sender")
                    .send(HarnessStreamEvent::Usage {
                        step_id: request.step_id.clone(),
                        usage,
                        request_usage: request_usage.clone(),
                    })
                    .expect("usage receiver");
                bail!("codex failed after reporting usage")
            }),
            scripted_action(|_| scripted_json_response(plan_value("## Plan\n- one"))),
        ],
    )]));
    let runner = scripted_runner(Box::new(SingleStepWorkflow { step }), adapter.clone());

    let outcome = runner
        .start(
            "single",
            WorkflowInput {
                user_prompt: "test".into(),
                target: target.clone(),
                input: None,
                image_attachments: Vec::new(),
            },
            1,
        )
        .await
        .unwrap();

    assert_eq!(outcome.status, TaskStatus::Completed);
    assert_eq!(adapter.calls(), ["plan", "plan"]);
    let store = ArtifactStore::open(&target, outcome.task_id).unwrap();
    let audit = store.read_harness_invocations("plan").unwrap();
    assert_eq!(audit.len(), 2);
    assert_eq!(audit[0].status, HarnessInvocationStatus::Failed);
    assert_eq!(
        audit[0].actual.as_ref().unwrap().approval.as_ref(),
        Some(&approval)
    );
    assert!(audit[1].actual.is_none());
    assert_eq!(audit[0].usage, usage);
    assert_eq!(audit[0].request_usage, expected_request_usage);
    assert!(audit[1].request_usage.is_empty());

    let metadata = store.read_metadata().unwrap();
    assert_eq!(metadata.step("plan").unwrap().usage, usage);
    assert_eq!(
        metadata.step("plan").unwrap().request_usage,
        expected_request_usage
    );
}

const UNFORMATTED_RUST: &str = "pub fn answer( )->u8{42}\n";

fn crate_with_format_check() -> (TempDir, Utf8PathBuf, TaskOptions) {
    let (temp, target) = temp_git_repo();
    fs::write(
        target.join("Cargo.toml"),
        "[workspace]\n[package]\nname = 'fixture'\nversion = '0.1.0'\nedition = '2024'\n",
    )
    .unwrap();
    fs::create_dir(target.join("src")).unwrap();
    fs::write(target.join("src/lib.rs"), "").unwrap();
    commit_all(&target, "Seed crate");
    let options = TaskOptions::with_run_test_commands([(
        "tests".into(),
        vec![["cargo", "fmt", "--check"].map(str::to_owned).to_vec()],
    )]);
    (temp, target, options)
}

async fn check_live_question_result(fail: bool) {
    const EXPECTED_QUOTE: &str =
        "> **Model** Live choice?\n>\n> **You** Second  \n> Use semantic answer  \n> second line\n";

    let (_temp, target) = temp_git_repo();
    let adapter = Arc::new(LiveSemanticQuestionAdapter {
        fail: fail.then(tokio::sync::Notify::new),
        ..Default::default()
    });
    let mut adapters = HarnessAdapterMap::new();
    adapters.insert(HarnessKind::FakeCodex, adapter.clone());
    let step =
        read_only_step::<GateResult>("implement", HarnessKind::FakeCodex, Vec::new()).unwrap();
    let runner = TaskRunner::new(
        WorkflowRegistry::new(vec![
            Box::new(SingleStepWorkflow { step }) as Box<dyn Workflow>
        ])
        .unwrap(),
        adapters,
    )
    .with_rate_limit_reader(Arc::new(ScriptedRateLimitReader::default()));
    let (event_sender, mut event_receiver) = mpsc::unbounded_channel();
    let (answer_sender, answer_receiver) = mpsc::unbounded_channel();
    let respond = async {
        let mut waiting = false;
        while let Some(event) = event_receiver.recv().await {
            match event {
                TaskEvent::Harness(HarnessStreamEvent::UserQuestion { .. }) => waiting = true,
                TaskEvent::Harness(HarnessStreamEvent::Progress { .. }) if waiting => break,
                _ => {}
            }
        }
        if let Some(fail) = &adapter.fail {
            fail.notify_one();
            return;
        }
        answer_sender
            .send(HarnessLiveAnswer {
                selected_index: 1,
                selected_indices: Vec::new(),
                answer: json!({}),
                notes: Some("Use semantic answer\nsecond line".to_owned()),
            })
            .unwrap();
    };
    let run = runner.start_controlled(
        "single",
        workflow_input(&target, "test"),
        1,
        TaskControl {
            event_sender: Some(event_sender),
            live_answer_receiver: Some(Arc::new(TokioMutex::new(answer_receiver))),
            ..TaskControl::default()
        },
    );
    let (completed, ()) = tokio::join!(run, respond);
    let completed = completed.unwrap();
    let store = ArtifactStore::open(&target, completed.task_id).unwrap();
    let transcript =
        fs::read_to_string(store.attempt_transcript_artifact_path("implement", 1)).unwrap();
    let text = decoded_transcript_text(&transcript);
    assert!(
        text.find("work while waiting").unwrap() < text.find("> **Model**").unwrap(),
        "{text}"
    );
    if fail {
        assert_eq!(text.matches("No answer recorded").count(), 1);
        return;
    }
    assert_eq!(completed.status, TaskStatus::Completed);
    assert_eq!(
        adapter.answer().unwrap().notes.as_deref(),
        Some("Use semantic answer\nsecond line")
    );

    let transcript_events = crate::artifacts::decode_transcript_events(&transcript)
        .unwrap()
        .unwrap();
    assert!(
        transcript_events
            .iter()
            .any(|event| is_harness_answer_quote_event(event, EXPECTED_QUOTE)),
        "{transcript_events:#?}"
    );

    let mut forwarded_quote_events = Vec::new();
    while let Ok(event) = event_receiver.try_recv() {
        if let TaskEvent::Harness(HarnessStreamEvent::SemanticTranscript { event, .. }) = event
            && is_harness_answer_quote_event(&event, EXPECTED_QUOTE)
        {
            forwarded_quote_events.push(event);
        }
    }
    assert_eq!(forwarded_quote_events.len(), 1);
}

async fn scope_refresh_fixture(
    step_id: &str,
    extra_again: bool,
) -> (
    TempDir,
    Utf8PathBuf,
    TaskRunner,
    ArtifactStore,
    Arc<FakeHarnessAdapter>,
) {
    let (tmp, target) = temp_git_repo();
    let mut steps = manual_implement_review_steps();
    if step_id == "tests" {
        steps.pop();
        steps.push(
            Step::tool::<RunTestsResult>(
                "tests",
                ToolSpec::RunTests {
                    commands: Vec::new(),
                },
                vec!["implement".into()],
                StepMode::ReadOnly,
            )
            .unwrap()
            .with_automation(StepAutomationMode::Automatic),
        );
    }
    let resolve = |extra| {
        let mut effects = vec![FakeEffect::write_file_and_stage(
            "README.md".into(),
            "resolved\n".into(),
        )];
        if extra {
            effects.push(FakeEffect::write_file_and_stage(
                "unrelated.rs".into(),
                "updated\n".into(),
            ));
        }
        FakeAction::json_with_effects(
            json!({"resolved":true,"remaining_paths":[],"blocker":null,"summary":"resolved README"}),
            effects,
        )
    };
    let fake = Arc::new(FakeHarnessAdapter::with_actions([
        ("plan".into(), vec![FakeAction::json(plan_value("test"))]),
        (
            "implement".into(),
            vec![FakeAction::json_with_effects(
                json!({"changed_files":[],"summary":"done","validation_summary":"not run"}),
                [FakeEffect::write_file(
                    "README.md".into(),
                    "implementation\n".into(),
                )],
            )],
        ),
        (
            format!("{step_id}_worktree_refresh_conflict_resolution"),
            vec![resolve(true), resolve(extra_again)],
        ),
    ]));
    let runner = fake_runner(Box::new(StepsWorkflow { steps }), fake.clone());
    let start = runner
        .start("steps", workflow_input(&target, "test"), 1)
        .await
        .unwrap();
    let store = ArtifactStore::open(&target, start.task_id).unwrap();
    advance_target(&target, "unrelated.rs", "original\n", "new file").unwrap();
    advance_target(&target, "README.md", "target\n", "advance").unwrap();
    accept_plan_approval(&target, start.task_id, "implement").unwrap();
    let waiting = runner.resume(&target, start.task_id).await.unwrap();
    let metadata = store.read_metadata().unwrap();
    assert_eq!(
        waiting.status,
        TaskStatus::WaitingForUser,
        "{:?}",
        metadata.step(step_id).unwrap().error
    );
    let text = conflict_review_text(store.root(), &metadata, step_id).unwrap();
    assert!(text.contains("+updated") && text.contains("-original") && !text.contains("+resolved"));
    assert!(
        !fs::read_to_string(store.final_patch_path())
            .unwrap()
            .contains("updated")
    );
    (tmp, target, runner, store, fake)
}

fn simulate_legacy_scope_block(target: &Utf8Path, store: &ArtifactStore) {
    let id = store.task_id();
    dismiss_plan_approval(target, id, "tests").unwrap();
    let mut m = store.read_metadata().unwrap();
    assert!(m.worktree_recovery.is_some());
    assert!(matches!(
        actionable_blocked_task_recovery(store, &m),
        Some(ActionableBlockedTaskRecovery::Checkpoint {
            presentation: UserQuestionPresentation::ConflictScopeApproval { .. },
            ..
        })
    ));
    // Simulate a block saved before conflict review checkpoints.
    let s = m.step_mut("tests").unwrap();
    s.retry_state.conflict_review = None;
    s.error = Some(
        "conflict resolver edited paths outside original patch scope: unrelated.rs".to_owned(),
    );
    store.replace_metadata(&m).unwrap();
}

async fn check_lifecycle_conflict(deleted: bool) {
    let (_temp, target) = temp_git_repo();
    if deleted && !crate::test_support::supports_direct_tree_merge(&target) {
        return;
    }
    let adapter = Arc::new(ScriptedHarnessAdapter::with_actions([
        (
            "plan".into(),
            vec![scripted_action(|_| {
                scripted_json_response(plan_value("## Plan\n- one"))
            })],
        ),
        (
            "implement".into(),
            vec![scripted_action(|request| {
                fs::write(request.cwd.join("README.md"), "implementation\n")?;
                scripted_json_response(json!({
                    "changed_files": [],
                    "summary": "implementation complete",
                    "validation_summary": "not run"
                }))
            })],
        ),
        (
            "review_worktree_refresh_conflict_resolution".into(),
            vec![scripted_action(|request| {
                assert_eq!(GitRepo::conflicted_paths_at(&request.cwd)?, ["README.md"]);
                fs::write(request.cwd.join("README.md"), "resolved lifecycle\n")?;
                crate::git::run_git_status_at(&request.cwd, ["add", "--", "README.md"])?;
                scripted_json_response(json!({
                    "resolved": true,
                    "remaining_paths": [],
                    "blocker": null,
                    "summary": "resolved README"
                }))
            })],
        ),
        (
            "review".into(),
            vec![scripted_action(|request| {
                assert_eq!(
                    fs::read_to_string(request.cwd.join("README.md"))?,
                    "resolved lifecycle\n"
                );
                scripted_json_response(json!({"blockers": []}))
            })],
        ),
    ]));
    let runner = scripted_runner(
        Box::new(StepsWorkflow {
            steps: manual_implement_review_steps(),
        }),
        adapter.clone(),
    );

    let waiting = runner
        .start(
            "steps",
            WorkflowInput {
                user_prompt: "test".into(),
                target: target.clone(),
                input: None,
                image_attachments: Vec::new(),
            },
            1,
        )
        .await
        .unwrap();
    if deleted {
        fs::remove_file(target.join("README.md")).unwrap();
        commit_path(&target, "README.md", "delete readme");
    } else {
        advance_target(&target, "README.md", "target advanced\n", "advance readme").unwrap();
    }
    accept_plan_approval(&target, waiting.task_id, "implement").unwrap();
    let completed = runner.resume(&target, waiting.task_id).await.unwrap();

    assert_eq!(completed.status, TaskStatus::Completed);
    assert_eq!(
        adapter.calls(),
        [
            "plan",
            "implement",
            "review_worktree_refresh_conflict_resolution",
            "review"
        ]
    );
    let store = ArtifactStore::open(&target, waiting.task_id).unwrap();
    let patch = fs::read_to_string(store.final_patch_path()).unwrap();
    assert!(patch.contains("resolved lifecycle"));
    assert_eq!(target.join("README.md").exists(), !deleted);
    let metadata = store.read_metadata().unwrap();
    let resolver = metadata
        .step_executions
        .iter()
        .find(|execution| {
            execution.role == Some(HarnessRole::ConflictResolution)
                && execution.display_label.as_deref() == Some("review-conflict-resolution")
        })
        .expect("conflict resolution execution");
    assert_eq!(resolver.step_id, "review_conflict_resolution");
    for file_name in [
        WORKTREE_REFRESH_GIT_APPLY_LOG,
        CONFLICT_RESOLUTION_PROMPT_FILE,
        CONFLICT_RESOLUTION_OUTPUT_FILE,
    ] {
        assert_execution_artifact(&store, resolver, file_name);
    }
}

async fn assert_cancelled_live_question_error(final_error: &'static str) {
    struct CancelDuringPermissionAcpAdapter {
        asked: Arc<tokio::sync::Notify>,
        final_error: &'static str,
    }

    #[async_trait::async_trait]
    impl HarnessAdapter for CancelDuringPermissionAcpAdapter {
        async fn execute(&self, mut request: HarnessRequest) -> Result<HarnessResponse> {
            let sender = request
                .execution
                .output
                .event_sender
                .clone()
                .expect("event sender");
            sender
                .send(HarnessStreamEvent::UserQuestion {
                    step_id: request.step_id.clone(),
                    batch: HarnessUserQuestion {
                        explain: None,
                        question: "[acp:1] Allow command?".to_owned(),
                        options: vec![],
                        kind: HarnessQuestionKind::AcpPermission,
                        restored_indices: Vec::new(),
                    }
                    .into(),
                })
                .expect("question receiver");
            self.asked.notify_one();
            request
                .execution
                .control
                .cancellation_token
                .cancelled()
                .await;
            sender
                .send(HarnessStreamEvent::Usage {
                    step_id: request.step_id.clone(),
                    usage: StepUsageMetrics {
                        tokens_read: 50_000,
                        ..Default::default()
                    },
                    request_usage: vec![crate::artifacts::RequestUsageRecord {
                        provider: Some("antigravity".into()),
                        model: Some("Gemini 4 Neon".into()),
                        input_tokens: 50_000,
                        output_tokens: 0,
                        incomplete_reasons: vec!["request_boundaries_unknown".into()],
                        ..Default::default()
                    }],
                })
                .expect("usage receiver");
            if let Some(persisted) = request.execution.output.usage_persisted.as_mut() {
                let _ = tokio::time::timeout(Duration::from_secs(2), persisted.changed()).await;
            }
            bail!(self.final_error)
        }
    }

    let (_temp, target) = temp_git_repo();
    let asked = Arc::new(tokio::sync::Notify::new());
    let mut adapters = HarnessAdapterMap::default();
    adapters.insert(
        HarnessKind::Antigravity,
        Arc::new(CancelDuringPermissionAcpAdapter {
            asked: asked.clone(),
            final_error,
        }),
    );
    let runner = TaskRunner::new(crate::workflows::built_in_registry().unwrap(), adapters);
    let options = TaskOptions::with_step_harness_overrides([(
        "ask".to_owned(),
        crate::task_options::StepHarnessOverride {
            harness: Some(HarnessKind::Antigravity),
            ..Default::default()
        },
    )]);
    let prepared = runner
        .prepare_start_with_options("ask", workflow_input(&target, "hi"), 1, options)
        .unwrap();
    let store = ArtifactStore::open(&target, prepared.task_id).unwrap();
    let cancel = CancellationToken::new();
    let (_answer_tx, answer_rx) = mpsc::unbounded_channel();
    let control = TaskControl {
        cancellation_token: cancel.clone(),
        live_answer_receiver: Some(Arc::new(TokioMutex::new(answer_rx))),
        ..Default::default()
    };
    let run = runner.resume_controlled(&target, prepared.task_id, control);
    let (outcome, ()) = tokio::join!(run, async {
        asked.notified().await;
        // Wait until the runner has recorded WaitingForUser for the live permission.
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if store
                    .read_metadata()
                    .ok()
                    .is_some_and(|m| m.status == TaskStatus::WaitingForUser)
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("waiting for live permission");
        cancel.cancel();
    });
    assert_eq!(outcome.unwrap().status, TaskStatus::Stopped);
    let metadata = store.read_metadata().unwrap();
    let ask = metadata.step("ask").unwrap();
    assert_eq!(ask.error.as_deref(), Some(final_error));
    let audit = store.read_harness_invocations("ask").unwrap();
    assert_eq!(audit.last().unwrap().error.as_deref(), Some(final_error));
    assert_eq!(ask.usage.tokens_read, 50_000);
    assert_eq!(ask.request_usage.len(), 1);
    assert_eq!(ask.request_usage[0].input_tokens, 50_000);
}

async fn resume_tests_failure_checkpoint_waits_for_user_action(enqueue_before_resume: bool) {
    let (_temp, target) = temp_git_repo();
    let fake = Arc::new(FakeHarnessAdapter::with_actions([
        (
            "plan".into(),
            vec![FakeAction::json(plan_value("## Plan\n- one"))],
        ),
        (
            "implement".into(),
            vec![
                FakeAction::json_with_effects(
                    json!({
                        "changed_files": [],
                        "summary": "implementation complete",
                        "validation_summary": "not run"
                    }),
                    [FakeEffect::write_file(
                        "README.md".into(),
                        "first implementation\n".into(),
                    )],
                ),
                FakeAction::json_with_effects(
                    json!({
                        "changed_files": [],
                        "summary": "implementation complete",
                        "validation_summary": "not run"
                    }),
                    [FakeEffect::write_file(
                        "README.md".into(),
                        "still failing\n".into(),
                    )],
                ),
                FakeAction::json_with_effects(
                    json!({
                        "changed_files": [],
                        "summary": "implementation complete",
                        "validation_summary": "not run"
                    }),
                    [FakeEffect::write_file(
                        "README.md".into(),
                        "second automatic rework\n".into(),
                    )],
                ),
                FakeAction::json_with_effects(
                    json!({
                        "changed_files": [],
                        "summary": "implementation complete",
                        "validation_summary": "not run"
                    }),
                    [FakeEffect::write_file(
                        "README.md".into(),
                        "third automatic rework\n".into(),
                    )],
                ),
            ],
        ),
        (
            "review".into(),
            vec![FakeAction::json(json!({"blockers": []}))],
        ),
        (
            "git".into(),
            vec![FakeAction::json(commit_message_value("Fix tests manually"))],
        ),
    ]));
    let runner = fake_runner(
        Box::new(ReviewApprovalWorkflow {
            review_automation: StepAutomationMode::Automatic,
        }),
        fake.clone(),
    );

    let waiting = runner
        .start_controlled_with_options(
            "review_approval",
            WorkflowInput {
                user_prompt: "test".into(),
                target: target.clone(),
                input: None,
                image_attachments: Vec::new(),
            },
            1,
            TaskControl::default(),
            TaskOptions::with_run_test_commands([(
                "tests".to_owned(),
                vec![failing_test_command_until_pass(
                    &target,
                    "budget-exhausting-check",
                    4,
                )],
            )]),
        )
        .await
        .unwrap();
    assert_eq!(waiting.status, TaskStatus::WaitingForUser);

    if enqueue_before_resume {
        mark_task_queued(&target, waiting.task_id);
    }
    let still_waiting = runner.resume(&target, waiting.task_id).await.unwrap();

    assert_eq!(still_waiting.status, TaskStatus::WaitingForUser);
    assert_eq!(
        fake.calls(),
        ["plan", "implement", "implement", "implement", "implement"]
    );
    let store = ArtifactStore::open(&target, still_waiting.task_id).unwrap();
    let reworks = store.test_reworks_for_step("tests").unwrap();
    assert_eq!(reworks.len(), 3);
    assert!(reworks.iter().all(|rework| rework.automatic));
    assert_eq!(
        store.read_metadata().unwrap().step("tests").unwrap().status,
        StepStatus::WaitingForUser
    );
    let question: QueuedUserQuestion = read_json(store.question_path("tests")).unwrap();
    assert!(
        question
            .question
            .contains(AUTOMATIC_TEST_REWORK_PAUSED_NOTICE)
    );
}

async fn exercise_delivery_test_rework() -> Result<()> {
    let (_temp, target) = temp_git_repo();
    fs::create_dir_all(config_path(&target).parent().unwrap())?;
    fs::write(
        config_path(&target),
        r#"{"replan":{"minimum_difficulty":"disabled"},"queue":{"tests":[["git","grep","--quiet","repaired","--","repair.txt"]]}}"#,
    )?;
    let implemented = || {
        scripted_json_response(json!({
            "summary": "Implemented", "validation_summary": "Ready for tests", "changed_files": []
        }))
    };
    let review = || scripted_action(|_| scripted_json_response(json!({"blockers": []})));
    let git = || {
        scripted_action(|_| scripted_json_response(commit_message_value("Deliver implementation")))
    };
    let adapter = Arc::new(ScriptedHarnessAdapter::with_actions([
        (
            "plan".into(),
            vec![scripted_action(|_| {
                Ok(scripted_markdown_response("Implement the change."))
            })],
        ),
        (
            "implement".into(),
            vec![scripted_action(move |request| {
                fs::write(request.cwd.join("submitted.txt"), "reviewed\n")?;
                implemented()
            })],
        ),
        (
            "rework-1".into(),
            vec![
                scripted_action(|request| {
                    assert_eq!(
                        fs::read_to_string(request.cwd.join("upstream.txt"))?,
                        "advanced\n"
                    );
                    assert_eq!(
                        fs::read_to_string(request.cwd.join("submitted.txt"))?,
                        "reviewed\n"
                    );
                    fs::write(request.cwd.join("repair.txt"), "repaired\n")?;
                    bail!(USER_ABORT_ERROR)
                }),
                scripted_action(move |request| {
                    assert_eq!(
                        fs::read_to_string(request.cwd.join("submitted.txt"))?,
                        "reviewed\n"
                    );
                    assert_eq!(
                        fs::read_to_string(request.cwd.join("repair.txt"))?,
                        "repaired\n"
                    );
                    implemented()
                }),
            ],
        ),
        (
            "refactor".into(),
            vec![scripted_action(move |_| implemented())],
        ),
        ("review".into(), vec![review(), review()]),
        ("git".into(), vec![git(), git()]),
    ]));
    let mut adapters = HarnessAdapterMap::new();
    adapters.insert(HarnessKind::Codex, adapter);
    let runner = TaskRunner::new(crate::workflows::built_in_registry()?, adapters);
    let options = TaskOptions::with_runtime_overrides(
        [(
            "plan".into(),
            StepHarnessOverride {
                skill: Some(StepSkillOverride::None),
                ..Default::default()
            },
        )],
        [(
            "tests".into(),
            vec![
                vec!["git", "grep", "--quiet", "reviewed", "--", "submitted.txt"]
                    .into_iter()
                    .map(str::to_owned)
                    .collect(),
            ],
        )],
        [],
    )
    .with_automation(TaskAutomationMode::Automatic);
    let run = runner
        .start_controlled_with_options(
            "plan_implement_review",
            workflow_input(&target, "Implement the change"),
            1,
            TaskControl::default(),
            options,
        )
        .await?;
    assert_eq!(run.status, TaskStatus::Completed);
    let store = ArtifactStore::open(&target, run.task_id)?;
    assert_eq!(store.read_artifact("tests")?["passed"], true);
    let git_patch = store.patch_path("git");
    let submitted = fs::read(&git_patch)?;
    assert_eq!(fs::read(store.final_patch_path())?, submitted);
    assert!(
        store
            .read_metadata()?
            .steps
            .iter()
            .all(|step| step.worktree.is_none())
    );

    let repo = GitRepo::require(&target)?;
    let initial_head = repo.head_sha()?;
    let queue = QueueExecutor::new(target.clone(), HarnessAdapterMap::new());
    let failed = queue.drain().await?;
    assert_eq!(failed.reworked_task_ids, [run.task_id]);
    let items = QueueStore::new(target.clone()).list_items()?;
    assert!(items.iter().any(|item| {
        item.error
            .as_deref()
            .is_some_and(|message| message.ends_with("queued for rework from step 'rework-1'"))
    }));
    assert!(repo.is_clean()?);
    assert_eq!(repo.head_sha()?, initial_head);
    advance_target(&target, "upstream.txt", "advanced\n", "Advance target")?;
    let advanced_head = repo.head_sha()?;

    let stopped = runner.resume(&target, run.task_id).await?;
    assert_eq!(stopped.status, TaskStatus::Stopped);
    let repaired = runner.retry_step(&target, run.task_id, "implement").await?;
    assert_eq!(repaired.status, TaskStatus::Completed);
    let patch = fs::read_to_string(store.final_patch_path())?;
    assert!(patch.contains("+reviewed") && patch.contains("+repaired"));
    assert!(!patch.contains("upstream.txt"));
    assert_eq!(fs::read(&git_patch)?, submitted);
    assert_ne!(store.patch_path("git"), git_patch);
    assert!(repo.is_clean()?);
    assert_eq!(repo.head_sha()?, advanced_head);
    assert!(!target.join("submitted.txt").exists() && !target.join("repair.txt").exists());

    let delivered = queue.drain().await?;
    assert!(delivered.blocked.is_none(), "{:?}", delivered.blocked);
    assert_eq!(
        fs::read_to_string(target.join("submitted.txt"))?,
        "reviewed\n"
    );
    assert_eq!(fs::read_to_string(target.join("repair.txt"))?, "repaired\n");
    assert!(repo.is_clean()?);
    Ok(())
}

async fn check_implement_preflight_retry(explicit: bool, mixed: bool) {
    exercise_preflight(explicit, mixed, false).await
}

async fn exercise_preflight(explicit: bool, mixed: bool, extra: bool) {
    let (_temp, target) = temp_git_repo();
    if mixed {
        if !crate::test_support::supports_direct_tree_merge(&target) {
            return;
        }
        for n in 0..8 {
            // A deleted SQL comment produces a line starting with "--- ".
            let path = target.join(format!("file{n}"));
            fs::write(path, format!("-- Previous {n}\n")).unwrap();
        }
        commit_all(&target, "seed conflict files");
    }
    let adapter = Arc::new(ScriptedHarnessAdapter::with_actions([
        (
            "plan".into(),
            vec![scripted_action(|_| {
                scripted_json_response(plan_value("## Plan\n- one"))
            })],
        ),
        (
            "implement".into(),
            vec![
                scripted_action({
                    let target = target.clone();
                    move |request| {
                        fs::write(request.cwd.join("README.md"), "implementation\n")?;
                        if mixed {
                            for n in 0..8 {
                                let path = format!("file{n}");
                                fs::write(request.cwd.join(&path), format!("edit {n}\n"))?;
                                if n < 6 {
                                    fs::write(target.join(path), format!("target {n}\n"))?;
                                } else {
                                    fs::remove_file(target.join(path))?;
                                }
                            }
                            fs::write(request.cwd.join("clean"), "preserved\n")?;
                        }
                        fs::write(target.join("README.md"), "target advanced\n")?;
                        commit_all(&target, "advance target");
                        anyhow::bail!("process failed before JSON response")
                    }
                }),
                scripted_action(|request| {
                    assert_eq!(
                        fs::read_to_string(request.cwd.join("README.md"))?,
                        "resolved preflight\n"
                    );
                    scripted_json_response(json!({
                        "changed_files": [],
                        "summary": "implementation complete",
                        "validation_summary": "not run"
                    }))
                }),
            ],
        ),
        ("implement_preflight_conflict_resolution".into(), {
            let mut actions = vec![];
            if explicit {
                actions.push(scripted_action(|request| {
                    fs::write(request.cwd.join("README.md"), "partial resolution\n")?;
                    crate::git::run_git_status_at(&request.cwd, ["add", "--", "README.md"])?;
                    Ok(scripted_user_question_response("Review this resolution?"))
                }));
            }
            actions.push(scripted_action(move |request| {
                if mixed {
                    let stages = crate::git::run_git_at(&request.cwd, ["ls-files", "-u"])?;
                    assert_eq!(stages.lines().count(), 7 * 3 + 2 * 2);
                    assert_eq!(GitRepo::conflicted_paths_at(&request.cwd)?.len(), 9);
                    assert!(!request.prompt.lines().any(|line| line == "- Previous 6"));
                    assert_eq!(
                        fs::read_to_string(request.cwd.join("clean"))?,
                        "preserved\n"
                    );
                    for n in 0..8 {
                        fs::write(
                            request.cwd.join(format!("file{n}")),
                            format!("resolved {n}\n"),
                        )?;
                    }
                    crate::git::run_git_status_at(&request.cwd, ["add", "--", "file*"])?;
                }
                if extra {
                    fs::write(request.cwd.join("other.txt"), "preflight extra\n")?;
                }
                let conflicted = fs::read_to_string(request.cwd.join("README.md"))?;
                assert!(
                    conflicted.contains("implementation")
                        && !conflicted.contains("partial resolution")
                );
                fs::write(request.cwd.join("README.md"), "resolved preflight\n")?;
                crate::git::run_git_status_at(&request.cwd, ["add", "--", "README.md"])?;
                scripted_json_response(json!({
                    "resolved": true,
                    "remaining_paths": [],
                    "blocker": null,
                    "summary": "resolved README"
                }))
            }));
            actions
        }),
    ]));
    let runner = scripted_runner(
        Box::new(WorkflowImplementPreflightWorkflow {
            process_retries: 1,
            structured_repair_retries: 1,
        }),
        adapter.clone(),
    );

    let completed = runner
        .start(
            "implement_preflight",
            WorkflowInput {
                user_prompt: "test".into(),
                target: target.clone(),
                input: None,
                image_attachments: Vec::new(),
            },
            1,
        )
        .await
        .unwrap();

    let completed = if extra {
        assert_eq!(completed.status, TaskStatus::WaitingForUser);
        accept_plan_approval(&target, completed.task_id, "implement").unwrap();
        runner.resume(&target, completed.task_id).await.unwrap()
    } else if explicit {
        assert_eq!(completed.status, TaskStatus::WaitingForUser);
        runner
            .retry_step(&target, completed.task_id, "implement")
            .await
            .unwrap()
    } else {
        completed
    };
    assert_eq!(completed.status, TaskStatus::Completed);
    assert_eq!(
        adapter.calls(),
        if explicit {
            vec![
                "plan",
                "implement",
                "implement_preflight_conflict_resolution",
                "implement_preflight_conflict_resolution",
                "implement",
            ]
        } else {
            vec![
                "plan",
                "implement",
                "implement_preflight_conflict_resolution",
                "implement",
            ]
        }
    );
    let patch = fs::read_to_string(
        ArtifactStore::open(&target, completed.task_id)
            .unwrap()
            .final_patch_path(),
    )
    .unwrap();
    assert!(patch.contains("resolved preflight"));
    if extra {
        assert!(patch.contains("preflight extra"));
    }
    if mixed {
        assert!(patch.contains("+preserved"));
        assert!(!target.join("file6").exists());
        assert!(!target.join("clean").exists());
    }
    let store = ArtifactStore::open(&target, completed.task_id).unwrap();
    let metadata = store.read_metadata().unwrap();
    let resolver = metadata
        .step_executions
        .iter()
        .rev()
        .find(|execution| {
            execution.role == Some(HarnessRole::ConflictResolution)
                && execution.display_label.as_deref() == Some("implement-conflict-resolution")
        })
        .expect("preflight conflict resolution execution");
    assert_eq!(resolver.step_id, "implement_conflict_resolution");
    for file_name in [
        "git_apply.log",
        CONFLICT_RESOLUTION_PROMPT_FILE,
        CONFLICT_RESOLUTION_OUTPUT_FILE,
    ] {
        assert_execution_artifact(&store, resolver, file_name);
    }
    let resolver_dir = store.root().join(&resolver.execution_dir);
    assert!(!resolver_dir.join("conflict_resolution_prompt.md").exists());
    assert!(
        !resolver_dir
            .join("conflict_resolution_output.json")
            .exists()
    );
}

async fn check_git_step_pause(mixed: bool) {
    let (_temp, target) = temp_git_repo();
    let mut edits = vec![FakeEffect::write_file(
        "README.md".into(),
        "implementation\n".into(),
    )];
    let mut resolutions = vec![FakeEffect::write_file_and_stage(
        "README.md".into(),
        "resolved\n".into(),
    )];
    if mixed {
        if !crate::test_support::supports_direct_tree_merge(&target) {
            return;
        }
        advance_target(&target, "removed", "base\n", "add file").unwrap();
        edits.push(FakeEffect::write_file(
            "removed".into(),
            "modified\n".into(),
        ));
        edits.push(FakeEffect::write_file("unrelated".into(), "kept\n".into()));
        resolutions.push(FakeEffect::write_file_and_stage(
            "removed".into(),
            "restored\n".into(),
        ));
    }
    let marker = target.join(".forgra/git-check-count");
    let command = recording_test_command(&target, "git-replay-check", &marker, false);
    let fake = Arc::new(FakeHarnessAdapter::with_actions([
        (
            "plan".into(),
            vec![FakeAction::json(plan_value("## Plan\n- one"))],
        ),
        (
            "implement".into(),
            vec![FakeAction::json_with_effects(
                json!({
                    "changed_files": [],
                    "summary": "implementation complete",
                    "validation_summary": "not run"
                }),
                edits,
            )],
        ),
        (
            "review".into(),
            vec![FakeAction::json(json!({"blockers": []}))],
        ),
        (
            "git_conflict_resolution".into(),
            vec![
                FakeAction::ask_user(HarnessUserQuestion {
                    explain: None,
                    question: "Confirm README resolution".into(),
                    options: vec![],
                    kind: HarnessQuestionKind::Clarification,
                    restored_indices: Vec::new(),
                }),
                FakeAction::json_with_effects(
                    json!({
                        "resolved": true,
                        "remaining_paths": [],
                        "blocker": null,
                        "summary": "resolved README"
                    }),
                    resolutions,
                ),
            ],
        ),
        (
            "git".into(),
            vec![FakeAction::json(commit_message_value("Use resolved patch"))],
        ),
    ]));
    let runner = fake_runner(
        Box::new(ReviewApprovalWorkflow {
            review_automation: StepAutomationMode::Manual,
        }),
        fake.clone(),
    );
    let options = TaskOptions::with_run_test_commands([("tests".to_owned(), vec![command])]);

    let waiting = runner
        .start_controlled_with_options(
            "review_approval",
            WorkflowInput {
                user_prompt: "test".into(),
                target: target.clone(),
                input: None,
                image_attachments: Vec::new(),
            },
            1,
            TaskControl::default(),
            options.clone(),
        )
        .await
        .unwrap();
    fs::write(target.join("README.md"), "target advanced\n").unwrap();
    if mixed {
        fs::remove_file(target.join("removed")).unwrap();
    }
    commit_all(&target, "advance readme");
    crate::checkout_gate::check_snapshot(&target, &target).unwrap();
    accept_plan_approval(&target, waiting.task_id, "review").unwrap();

    let waiting = runner
        .resume_controlled_with_options(
            &target,
            waiting.task_id,
            TaskControl::default(),
            options.clone(),
        )
        .await
        .unwrap();
    assert_eq!(waiting.status, TaskStatus::WaitingForUser);
    let store = ArtifactStore::open(&target, waiting.task_id).unwrap();
    assert!(
        crate::checkout_gate::live_owner_ids(&target, &target)
            .unwrap()
            .contains(&waiting.task_id)
    );
    let git_execution = store.latest_execution("git").unwrap();
    let original = fs::read(git_execution.auxiliary_path("original.patch").unwrap()).unwrap();
    let worktree = store
        .read_metadata()
        .unwrap()
        .step("git")
        .unwrap()
        .worktree
        .clone()
        .unwrap();
    if mixed {
        assert_eq!(
            GitRepo::conflicted_paths_at(&worktree).unwrap(),
            ["README.md", "removed"]
        );
        assert_eq!(
            fs::read_to_string(worktree.join("unrelated")).unwrap(),
            "kept\n"
        );
        crate::git::run_git_status_at(&worktree, ["add", "--", "removed"]).unwrap();
    }
    let partial = worktree.join("README.md");
    let conflicted = fs::read_to_string(&partial).unwrap();
    fs::write(&partial, format!("partial resolver edit\n{conflicted}")).unwrap();
    answer_user_step(&target, waiting.task_id, "git", json!("confirm")).unwrap();
    let completed = runner
        .resume_controlled_with_options(&target, waiting.task_id, TaskControl::default(), options)
        .await
        .unwrap();

    assert_eq!(completed.status, TaskStatus::Completed);
    assert_eq!(
        fs::read(git_execution.auxiliary_path("original.patch").unwrap()).unwrap(),
        original
    );
    assert_eq!(
        fake.calls(),
        [
            "plan",
            "implement",
            "review",
            "git_conflict_resolution",
            "git_conflict_resolution",
            "git"
        ]
    );
    let marker_runs = fs::read_to_string(marker).unwrap();
    assert_eq!(marker_runs.lines().count(), 2);
    let store = ArtifactStore::open(&target, completed.task_id).unwrap();
    let metadata = store.read_metadata().unwrap();
    let git = metadata.step("git").unwrap();
    let requests = fake.requests();
    for (role, model, effort) in [
        (HarnessRole::ConflictResolution, "gpt-6.3-astra", "high"),
        (HarnessRole::Git, "gpt-6.3-astra", "low"),
    ] {
        let request = requests
            .iter()
            .find(|request| request.harness_role == Some(role))
            .unwrap();
        assert_eq!(request.options.model.as_deref(), Some(model));
        assert_eq!(request.options.effort.as_deref(), Some(effort));
    }
    let aux_labels = git
        .auxiliary_artifacts
        .iter()
        .map(|artifact| artifact.label.as_str())
        .collect::<Vec<_>>();
    assert!(aux_labels.contains(&"git_apply.log"));
    assert!(aux_labels.contains(&CONFLICT_RESOLUTION_PROMPT_FILE));
    assert!(aux_labels.contains(&CONFLICT_RESOLUTION_OUTPUT_FILE));
    assert!(aux_labels.contains(&"post_conflict_tests.json"));
    assert!(read_latest_auxiliary_text(&store, "git", "git_apply.log").contains("stderr:"));
    let prompt = read_latest_auxiliary_text(&store, "git", CONFLICT_RESOLUTION_PROMPT_FILE);
    assert!(prompt.contains("Resolve the git apply conflicts"));
    assert!(prompt.contains("## Objective"));
    assert!(prompt.contains("## Context"));
    assert!(prompt.contains("## Output Contract"));
    assert!(prompt.contains("Original request:\ntest"));
    assert!(prompt.contains("Approved plan:"));
    assert!(prompt.contains("Plan"));
    assert!(prompt.contains("Conflicted paths:\n- README.md"));
    assert!(prompt.contains("Allowed edit paths:"));
    if mixed {
        assert!(prompt.contains("Conflicted paths:\n- README.md\n- removed"));
        assert!(
            fs::read_to_string(store.final_patch_path())
                .unwrap()
                .contains("+kept")
        );
        assert!(!target.join("removed").exists());
        assert!(!target.join("unrelated").exists());
    }
    assert!(prompt.contains("never choose ours/theirs blindly"));
    assert!(prompt.contains("`remaining_paths`"));
    assert!(prompt.contains("ambiguity requires a non-empty question"));
    for absent in [
        "Task intent:",
        "Workflow:",
        "Implementation result:",
        "Validation summary:",
        "Changed files:",
        "Task patch:",
        "Patch-touched paths:",
        "Git output:",
        "Conflict diff:",
        "diff --cc README.md",
        "partial resolver edit",
        "ConflictResolutionResult V2",
    ] {
        assert!(!prompt.contains(absent), "unexpected {absent}\n{prompt}");
    }
    let conflict_output: serde_json::Value =
        read_latest_auxiliary_json(&store, "git", CONFLICT_RESOLUTION_OUTPUT_FILE);
    assert_eq!(conflict_output["resolved"], true);
    let post_conflict_tests: RunTestsResult =
        read_latest_auxiliary_json(&store, "git", "post_conflict_tests.json");
    assert!(post_conflict_tests.passed);
    let resolver = metadata
        .step_executions
        .iter()
        .rev()
        .find(|execution| {
            execution.role == Some(HarnessRole::ConflictResolution)
                && execution.display_label.as_deref() == Some("git-conflict-resolution")
        })
        .expect("git conflict resolution execution");
    assert_eq!(resolver.step_id, "git_conflict_resolution");
    for file_name in [
        "git_apply.log",
        CONFLICT_RESOLUTION_PROMPT_FILE,
        CONFLICT_RESOLUTION_OUTPUT_FILE,
        "post_conflict_tests.json",
        "transcript.md",
    ] {
        assert_execution_artifact(&store, resolver, file_name);
    }
    let resolver_prefix = format!("{}/", resolver.execution_dir);
    let prompt_aux = latest_auxiliary_artifact_path(&store, "git", CONFLICT_RESOLUTION_PROMPT_FILE);
    let output_aux = latest_auxiliary_artifact_path(&store, "git", CONFLICT_RESOLUTION_OUTPUT_FILE);
    assert!(prompt_aux.starts_with(&resolver_prefix), "{prompt_aux}");
    assert!(output_aux.starts_with(&resolver_prefix), "{output_aux}");
    let parent_git_execution = store.latest_execution("git").unwrap();
    assert_ne!(
        prompt_aux,
        format!("{}/prompt.md", parent_git_execution.record().execution_dir)
    );
    assert_ne!(
        output_aux,
        format!(
            "{}/output.json",
            parent_git_execution.record().execution_dir
        )
    );
    assert_eq!(
        store.read_artifact("git").unwrap()["subject"],
        "Use resolved patch"
    );
    assert!(
        fs::read_to_string(store.final_patch_path())
            .unwrap()
            .contains("resolved")
    );
}

fn record_conflict_checkpoint_for_test(target: &Utf8Path) -> GitConflictResolutionCheckpoint {
    let store = create_blocked_git_conflict_checkpoint(target);
    let mut metadata = store.read_metadata().unwrap();
    let step = metadata
        .graph
        .as_ref()
        .unwrap()
        .step("git")
        .unwrap()
        .clone();
    record_git_conflict_resolution_checkpoint(
        &store,
        &mut metadata,
        &step,
        target,
        &ConflictResolutionResult {
            resolved: true,
            summary: "resolved README".to_owned(),
            remaining_paths: Vec::new(),
            blocker: None,
        },
        &["README.md".to_owned()],
    )
    .unwrap();
    read_json(latest_step_execution_file(
        &store,
        "git",
        GIT_CONFLICT_RESULT_FILE,
    ))
    .unwrap()
}

fn assert_no_git_confirmation(store: &ArtifactStore) {
    assert!(!store.question_path("git").exists());
    assert!(!latest_step_execution_file(store, "git", "question-0001.json").exists());
    assert!(!latest_step_execution_file(store, "git", GIT_CONFLICT_RESULT_FILE).exists());
}

async fn run_conflict_with_manual_git_override(
    target: &Utf8Path,
    marker: &Utf8Path,
    automation: TaskAutomationMode,
) -> (TaskOutcome, Arc<ScriptedHarnessAdapter>) {
    let command = recording_test_command(target, "git-auto-check", marker, false);
    let target_for_review = target.to_owned();
    let adapter = Arc::new(ScriptedHarnessAdapter::with_actions([
        (
            "plan".into(),
            vec![scripted_action(|_| {
                scripted_json_response(plan_value("## Plan\n- one"))
            })],
        ),
        (
            "implement".into(),
            vec![scripted_action(|request| {
                fs::write(request.cwd.join("README.md"), "implementation\n")?;
                scripted_json_response(json!({
                    "changed_files": [],
                    "summary": "implementation complete",
                    "validation_summary": "not run"
                }))
            })],
        ),
        (
            "review".into(),
            vec![scripted_action(move |_| {
                advance_target(
                    &target_for_review,
                    "README.md",
                    "target advanced\n",
                    "advance readme",
                )?;
                scripted_json_response(json!({"blockers": []}))
            })],
        ),
        (
            "git_conflict_resolution".into(),
            vec![scripted_action(|request| {
                fs::write(request.cwd.join("README.md"), "resolved automatically\n")?;
                crate::git::run_git_status_at(&request.cwd, ["add", "--", "README.md"])?;
                scripted_json_response(json!({
                    "resolved": true,
                    "remaining_paths": [],
                    "blocker": null,
                    "summary": "resolved README"
                }))
            })],
        ),
        (
            "git".into(),
            vec![scripted_action(|_| {
                scripted_json_response(commit_message_value("Use automatically resolved patch"))
            })],
        ),
    ]));
    let runner = scripted_runner(
        Box::new(ReviewApprovalWorkflow {
            review_automation: StepAutomationMode::Automatic,
        }),
        adapter.clone(),
    );
    let options = TaskOptions::with_run_test_commands([("tests".to_owned(), vec![command])])
        .with_step_automation_overrides([("git".to_owned(), StepAutomationMode::Automatic)])
        .with_automation(automation);

    let outcome = runner
        .start_controlled_with_options(
            "review_approval",
            WorkflowInput {
                user_prompt: "test".into(),
                target: target.to_owned(),
                input: None,
                image_attachments: Vec::new(),
            },
            1,
            workflow_control("review_approval", &[("git", StepAutomationMode::Manual)]),
            options,
        )
        .await
        .unwrap();
    (outcome, adapter)
}

async fn resume_git_post_conflict_tests_waiting_run_waits_for_user_action(
    enqueue_before_resume: bool,
) {
    let (_temp, target) = temp_git_repo();
    let marker = target.join(".forgra/git-post-conflict-rework-check-count");
    let command = recording_test_command(&target, "git-post-conflict-rework-check", &marker, true);
    let target_for_review = target.clone();
    let adapter = Arc::new(ScriptedHarnessAdapter::with_actions([
        (
            "plan".into(),
            vec![scripted_action(|_| {
                scripted_json_response(plan_value("## Plan\n- one"))
            })],
        ),
        (
            "implement".into(),
            vec![
                scripted_action(|request| {
                    fs::write(request.cwd.join("README.md"), "implementation\n")?;
                    scripted_json_response(json!({
                        "changed_files": [],
                        "summary": "implementation complete",
                        "validation_summary": "not run"
                    }))
                }),
                scripted_action(|request| {
                    assert!(request.prompt.contains("## Rework feedback"));
                    assert!(request.prompt.contains("second run failed"));
                    fs::write(request.cwd.join("README.md"), "post-conflict check fix\n")?;
                    scripted_json_response(json!({
                        "changed_files": [],
                        "summary": "implementation complete",
                        "validation_summary": "not run"
                    }))
                }),
                scripted_action(|request| {
                    assert!(request.prompt.contains("## Rework feedback"));
                    assert!(request.prompt.contains("second run failed"));
                    fs::write(request.cwd.join("README.md"), "post-conflict check fix 2\n")?;
                    scripted_json_response(json!({
                        "changed_files": [],
                        "summary": "implementation complete",
                        "validation_summary": "not run"
                    }))
                }),
                scripted_action(|request| {
                    assert!(request.prompt.contains("## Rework feedback"));
                    assert!(request.prompt.contains("second run failed"));
                    fs::write(request.cwd.join("README.md"), "post-conflict check fix 3\n")?;
                    scripted_json_response(json!({
                        "changed_files": [],
                        "summary": "implementation complete",
                        "validation_summary": "not run"
                    }))
                }),
            ],
        ),
        (
            "review".into(),
            vec![
                scripted_action(move |_| {
                    advance_target(
                        &target_for_review,
                        "README.md",
                        "target advanced\n",
                        "advance readme",
                    )?;
                    scripted_json_response(json!({"blockers": []}))
                }),
                scripted_action(|_| scripted_json_response(json!({"blockers": []}))),
            ],
        ),
        (
            "git_conflict_resolution".into(),
            vec![scripted_action(|request| {
                fs::write(
                    request.cwd.join("README.md"),
                    "resolved but failing tests\n",
                )?;
                crate::git::run_git_status_at(&request.cwd, ["add", "--", "README.md"])?;
                scripted_json_response(json!({
                    "resolved": true,
                    "remaining_paths": [],
                    "blocker": null,
                    "summary": "resolved README"
                }))
            })],
        ),
        (
            "git".into(),
            vec![scripted_action(|_| {
                scripted_json_response(commit_message_value("Use post-conflict check fix"))
            })],
        ),
    ]));
    let runner = scripted_runner(
        Box::new(ReviewApprovalWorkflow {
            review_automation: StepAutomationMode::Automatic,
        }),
        adapter.clone(),
    );
    let options = TaskOptions::with_run_test_commands([("tests".to_owned(), vec![command])]);

    let waiting = runner
        .start_controlled_with_options(
            "review_approval",
            WorkflowInput {
                user_prompt: "test".into(),
                target: target.clone(),
                input: None,
                image_attachments: Vec::new(),
            },
            1,
            TaskControl::default(),
            options,
        )
        .await
        .unwrap();

    assert_eq!(waiting.status, TaskStatus::WaitingForUser);
    assert_eq!(
        adapter.calls(),
        [
            "plan",
            "implement",
            "review",
            "git_conflict_resolution",
            "implement",
            "implement",
            "implement"
        ]
    );
    let store = ArtifactStore::open(&target, waiting.task_id).unwrap();
    let metadata = store.read_metadata().unwrap();
    assert_eq!(
        metadata.step("tests").unwrap().status,
        StepStatus::WaitingForUser
    );
    assert_eq!(metadata.step("git").unwrap().status, StepStatus::Pending);
    let question: QueuedUserQuestion = read_json(store.question_path("tests")).unwrap();
    assert!(
        question
            .question
            .contains(AUTOMATIC_TEST_REWORK_PAUSED_NOTICE)
    );
    let reworks = store.test_reworks_for_step("tests").unwrap();
    assert_eq!(reworks.len(), 3);
    assert!(reworks.iter().all(|rework| rework.automatic));
    let post_conflict_tests: Value =
        read_latest_auxiliary_json(&store, "git", "post_conflict_tests.json");
    assert_eq!(post_conflict_tests["passed"], false);

    if enqueue_before_resume {
        mark_task_queued(&target, waiting.task_id);
    }
    let still_waiting = runner.resume(&target, waiting.task_id).await.unwrap();

    assert_eq!(still_waiting.status, TaskStatus::WaitingForUser);
    assert_eq!(
        adapter.calls(),
        [
            "plan",
            "implement",
            "review",
            "git_conflict_resolution",
            "implement",
            "implement",
            "implement"
        ]
    );
    let reworks = store.test_reworks_for_step("tests").unwrap();
    assert_eq!(reworks.len(), 3);
    assert!(reworks.iter().all(|rework| rework.automatic));
    assert_eq!(post_conflict_tests["passed"], false);
    assert!(!store.artifact_path("git").exists());
}

async fn resume_review_blocked_run_waits_for_user_action(enqueue_before_resume: bool) {
    let (_temp, target) = temp_git_repo();
    crate::harness_config::update_review_minimum(&target, ReviewMinimum::Low).unwrap();
    let fake = Arc::new(FakeHarnessAdapter::with_actions([
        (
            "plan".into(),
            vec![FakeAction::json(plan_value("## Plan\n- one"))],
        ),
        (
            "implement".into(),
            vec![
                FakeAction::json_with_effects(
                    json!({
                        "changed_files": [],
                        "summary": "implementation complete",
                        "validation_summary": "not run"
                    }),
                    [FakeEffect::write_file(
                        "README.md".into(),
                        "needs manual review\n".into(),
                    )],
                ),
                FakeAction::json_with_effects(
                    json!({
                        "changed_files": [],
                        "summary": "implementation complete",
                        "validation_summary": "not run"
                    }),
                    [FakeEffect::write_file(
                        "README.md".into(),
                        "manual review fix\n".into(),
                    )],
                ),
            ],
        ),
        (
            "review".into(),
            vec![
                FakeAction::json(
                    json!({"blockers": [{"impact": "low", "issue": "README.md:1 still describes the blocked behavior."}]}),
                ),
                FakeAction::json(json!({"blockers": []})),
            ],
        ),
    ]));
    let runner = fake_runner(
        Box::new(ReviewApprovalWorkflow {
            review_automation: StepAutomationMode::Manual,
        }),
        fake.clone(),
    );

    let waiting = runner
        .start(
            "review_approval",
            WorkflowInput {
                user_prompt: "test".into(),
                target: target.clone(),
                input: None,
                image_attachments: Vec::new(),
            },
            1,
        )
        .await
        .unwrap();
    assert_eq!(waiting.status, TaskStatus::WaitingForUser);
    let blocked = dismiss_plan_approval(&target, waiting.task_id, "review").unwrap();
    assert_eq!(blocked.status, TaskStatus::Blocked);

    if enqueue_before_resume {
        mark_task_queued(&target, waiting.task_id);
    }
    let still_blocked = runner.resume(&target, waiting.task_id).await.unwrap();

    assert_eq!(still_blocked.status, TaskStatus::Blocked);
    assert_eq!(fake.calls(), ["plan", "implement", "review"]);
    let store = ArtifactStore::open(&target, waiting.task_id).unwrap();
    assert!(store.latest_review_rework("implement").unwrap().is_none());
}

fn ask_harness(answer: FakeAction) -> Arc<FakeHarnessAdapter> {
    Arc::new(FakeHarnessAdapter::with_actions([(
        "ask".into(),
        vec![answer],
    )]))
}

async fn wait_for_waiting_dependency_task(base: &Utf8Path, dependency_id: Uuid) -> Uuid {
    loop {
        if let Ok(entries) = fs::read_dir(tasks_root(base)) {
            for entry in entries.flatten() {
                let Ok(id) = entry.file_name().to_string_lossy().parse::<Uuid>() else {
                    continue;
                };
                if id == dependency_id {
                    continue;
                }
                if let Ok(metadata) =
                    ArtifactStore::open(base, id).and_then(|store| store.read_metadata())
                    && metadata.status == TaskStatus::WaitingForDependencies
                {
                    return id;
                }
            }
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

fn disabled_review_test_options(review_automation: StepAutomationMode) -> TaskOptions {
    TaskOptions::default().with_step_automation_overrides([
        ("plan".to_owned(), StepAutomationMode::Automatic),
        ("implement".to_owned(), StepAutomationMode::Automatic),
        ("review".to_owned(), review_automation),
    ])
}

fn disabled_review_fake_actions() -> Vec<(String, Vec<FakeAction>)> {
    vec![
        ("plan".into(), vec![FakeAction::text("Edit file".into())]),
        (
            "plan_difficulty".into(),
            vec![FakeAction::json(difficulty_response(
                "low",
                "One local edit. Verify the file directly.",
            ))],
        ),
        (
            "implement".into(),
            vec![implementation_edit("README.md", "changed\n")],
        ),
        (
            "review".into(),
            vec![FakeAction::fail("disabled Review must not run".into())],
        ),
        (
            "git".into(),
            vec![FakeAction::json(commit_message_value("Deliver change"))],
        ),
    ]
}
