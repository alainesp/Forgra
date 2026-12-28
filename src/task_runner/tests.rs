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
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::Result;
use serde_json::json;

use crate::artifacts::{forgra_root, set_before_persist_fault_hook};
use crate::harness_adapters::{
    ApprovalPolicy, FakeAction, FakeEffect, FakeHarnessAdapter, HarnessAdapter, HarnessUserQuestion,
};
use crate::harness_output::HARNESS_OUTPUT_TAIL_CAP;
use crate::rate_limits::ProviderRateLimitCheck;
use crate::registry::WorkflowRegistry;
use crate::test_support::{temp_git_repo, temp_utf8_dir};
use crate::workflows::types::{
    CommitMessage, GateResult, HarnessKind, ImplementationResult, PermissionPosture,
    ReviewResultV3, RunTestsResult, StepAutomationMode, TaskAutomationMode, ToolSpec, Workflow,
};

use super::*;

const TEST_STEP_TIMEOUT: Duration = Duration::from_secs(1);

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

struct SkillWorkflow;
struct GitSkillWorkflow;
struct AskThenPlanWorkflow;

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

struct SingleStepWorkflow {
    step: Step,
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

fn scripted_action(
    action: impl Fn(HarnessRequest) -> Result<HarnessResponse> + Send + Sync + 'static,
) -> ScriptedAction {
    Box::new(action)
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
