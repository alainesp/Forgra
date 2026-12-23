use std::time::Duration;

use anyhow::Result;

use super::types::{
    HarnessKind, HarnessRole, ImplementationResult, PermissionPosture, ReviewResultV3,
    RunTestsResult, Step, StepAutomationMode, StepMode, ToolSpec, Workflow, WorkflowGraph,
    WorkflowInput,
};

pub struct PlanImplementReviewWorkflow;

pub const PLAN_IMPLEMENT_REVIEW_WORKFLOW_ID: &str = "plan_implement_review";

const PLAN_STEP: &str = "plan";
const IMPLEMENT_STEP: &str = "implement";
const TESTS_STEP: &str = "tests";
const REVIEW_STEP: &str = "review";
const GIT_STEP: &str = "git";
const HARNESS_STEP_TIMEOUT: Duration = Duration::ZERO;
const TESTS_STEP_TIMEOUT: Duration = Duration::from_secs(60 * 30);

impl Workflow for PlanImplementReviewWorkflow {
    fn id(&self) -> &'static str {
        PLAN_IMPLEMENT_REVIEW_WORKFLOW_ID
    }

    fn description(&self) -> &'static str {
        "Codex plans, implements in an isolated worktree, then reviews the result."
    }

    fn graph(&self, _input: &WorkflowInput) -> Result<WorkflowGraph> {
        WorkflowGraph::builder()
            .steps([
                plan_step(),
                static_step(Step::harness_markdown(
                    "replan",
                    HarnessKind::Codex,
                    "workflow.plan_implement_review.replan",
                    deps(&[PLAN_STEP]),
                    StepMode::ReadOnly,
                    HARNESS_STEP_TIMEOUT,
                    PermissionPosture::ReadOnly,
                ))
                .with_description("Verify and revise the plan before approval")
                .with_harness_role(HarnessRole::Replan)
                .with_automation(StepAutomationMode::Manual),
                implement_step(),
                refactor_step(),
                tests_step(),
                review_step(),
                git_step(),
            ])
            .final_step(GIT_STEP)
            .build()
    }
}

fn plan_step() -> Step {
    static_step(Step::harness_markdown(
        PLAN_STEP,
        HarnessKind::Codex,
        "workflow.plan_implement_review.plan",
        Vec::new(),
        StepMode::ReadOnly,
        HARNESS_STEP_TIMEOUT,
        PermissionPosture::ReadOnly,
    ))
    .with_description("Create the implementation plan for approval")
    .with_harness_role(HarnessRole::WorkflowPlan)
    .with_automation(StepAutomationMode::Manual)
}

fn implement_step() -> Step {
    static_step(Step::harness::<ImplementationResult>(
        IMPLEMENT_STEP,
        HarnessKind::Codex,
        "workflow.plan_implement_review.implement",
        deps(&[PLAN_STEP]),
        StepMode::Mutating,
        HARNESS_STEP_TIMEOUT,
        PermissionPosture::WorkspaceWrite,
    ))
    .with_run_after(["replan".to_owned()])
    .with_description("Apply the approved plan in an isolated worktree")
    .with_harness_role(HarnessRole::WorkflowImplement)
    .with_automation(StepAutomationMode::Manual)
}

fn refactor_step() -> Step {
    static_step(Step::harness::<ImplementationResult>(
        "refactor",
        HarnessKind::Codex,
        "workflow.plan_implement_review.refactor",
        deps(&[PLAN_STEP, IMPLEMENT_STEP]),
        StepMode::Mutating,
        HARNESS_STEP_TIMEOUT,
        PermissionPosture::WorkspaceWrite,
    ))
    .with_description("Check and improve the accepted implementation")
    .with_harness_role(HarnessRole::Refactor)
    .with_automation(StepAutomationMode::Automatic)
}

fn tests_step() -> Step {
    static_step(Step::tool::<RunTestsResult>(
        TESTS_STEP,
        ToolSpec::RunTests {
            commands: Vec::new(),
        },
        deps(&[IMPLEMENT_STEP]),
        StepMode::ReadOnly,
    ))
    .with_run_after(["refactor".to_owned()])
    .with_timeout(TESTS_STEP_TIMEOUT)
    .with_description("Run the required test commands")
}

fn review_step() -> Step {
    static_step(Step::harness::<ReviewResultV3>(
        REVIEW_STEP,
        HarnessKind::Codex,
        "workflow.plan_implement_review.review_v3",
        deps(&[PLAN_STEP, IMPLEMENT_STEP, TESTS_STEP]),
        StepMode::ReadOnly,
        HARNESS_STEP_TIMEOUT,
        PermissionPosture::ReadOnly,
    ))
    .with_description("Review the finished patch for blocking issues")
    .with_harness_role(HarnessRole::WorkflowReview)
    .with_automation(StepAutomationMode::Manual)
}

fn static_step(step: Result<Step>) -> Step {
    step.expect("built-in workflow step definition is valid")
}

fn deps(step_ids: &[&str]) -> Vec<String> {
    step_ids.iter().map(|id| (*id).to_owned()).collect()
}

fn git_step() -> Step {
    static_step(Step::git_tool(
        GIT_STEP,
        TESTS_STEP,
        Vec::new(),
        "workflow.plan_implement_review.git",
        deps(&[IMPLEMENT_STEP, TESTS_STEP, REVIEW_STEP]),
        HARNESS_STEP_TIMEOUT,
    ))
    .with_description("Prepare the final patch and commit message")
}

#[cfg(test)]
mod tests {
    use camino::Utf8PathBuf;

    use super::*;
    use crate::workflows::types::{StepArtifactFormat, StepKind};

    fn workflow_graph() -> WorkflowGraph {
        PlanImplementReviewWorkflow
            .graph(&WorkflowInput {
                user_prompt: "implement feature".to_owned(),
                target: Utf8PathBuf::from("."),
                input: None,
                image_attachments: Vec::new(),
            })
            .unwrap()
    }

    #[test]
    fn graph_exposes_only_real_workflow_steps() {
        assert_eq!(
            PlanImplementReviewWorkflow.id(),
            PLAN_IMPLEMENT_REVIEW_WORKFLOW_ID
        );

        let graph = workflow_graph();
        assert_eq!(
            graph
                .steps()
                .iter()
                .map(|step| step.id.as_str())
                .collect::<Vec<_>>(),
            [
                "plan",
                "replan",
                "implement",
                "refactor",
                "tests",
                "review",
                "git"
            ]
        );
        assert_eq!(graph.final_step_id(), Some("git"));
        for removed in ["approve_plan", "collect_patch", "gate", "finalize"] {
            assert!(graph.step(removed).is_none());
        }
    }

    #[test]
    fn plan_step_contract_is_stable() {
        let graph = workflow_graph();
        let step = graph.step("plan").unwrap();

        assert_eq!(
            step.description,
            "Create the implementation plan for approval"
        );
        assert_eq!(step.kind, StepKind::Harness);
        assert_eq!(step.harness, HarnessKind::Codex);
        assert_eq!(step.harness_role, Some(HarnessRole::WorkflowPlan));
        assert_eq!(step.skill, None);
        assert_eq!(
            step.prompt_catalog_id,
            "workflow.plan_implement_review.plan"
        );
        assert!(step.required_artifacts.is_empty());
        assert_eq!(step.artifact_format, StepArtifactFormat::Markdown);
        assert_eq!(step.mode, StepMode::ReadOnly);
        assert!(step.timeout().is_zero());
        assert_eq!(step.permission, PermissionPosture::ReadOnly);
        assert_eq!(step.automation, StepAutomationMode::Manual);
    }

    #[test]
    fn implement_step_contract_is_stable() {
        let graph = workflow_graph();
        let step = graph.step("implement").unwrap();

        assert_eq!(
            step.description,
            "Apply the approved plan in an isolated worktree"
        );
        assert_eq!(step.kind, StepKind::Harness);
        assert_eq!(step.harness, HarnessKind::Codex);
        assert_eq!(step.harness_role, Some(HarnessRole::WorkflowImplement));
        assert_eq!(step.required_artifacts, ["plan"].map(str::to_owned));
        assert_eq!(step.artifact_format, StepArtifactFormat::Json);
        assert_eq!(step.mode, StepMode::Mutating);
        assert!(step.timeout().is_zero());
        assert_eq!(step.permission, PermissionPosture::WorkspaceWrite);
        assert_eq!(step.automation, StepAutomationMode::Manual);
        assert_eq!(step.output_type_title(), Some("ImplementationResult"));
        assert_eq!(
            step.prompt_catalog_id,
            "workflow.plan_implement_review.implement"
        );
    }

    #[test]
    fn removed_format_flag_is_rejected() {
        let current = serde_json::to_value(workflow_graph()).unwrap();
        let mut saved = current.clone();
        let implement = saved["steps"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|step| step["id"] == "implement")
            .unwrap();
        let flag = "format_edited_rust_files";
        assert!(implement.get(flag).is_none());
        implement[flag] = true.into();

        assert!(serde_json::from_value::<WorkflowGraph>(saved).is_err());
    }

    #[test]
    fn obsolete_tests_graph_is_rejected() {
        let current = serde_json::to_string(&workflow_graph()).unwrap();
        let old = current
            .replace("\"tests\"", "\"checks\"")
            .replace("run_tests", "run_checks")
            .replace("tests_step", "checks_step")
            .replace("RunTestsResult", "RunChecksResult")
            .replace("TestCommandResult", "CheckCommandResult");
        assert!(serde_json::from_str::<WorkflowGraph>(&old).is_err());
    }

    #[test]
    fn tests_step_contract_is_stable() {
        let graph = workflow_graph();
        let step = graph.step("tests").unwrap();

        assert_eq!(step.description, "Run the required test commands");
        assert_eq!(step.required_artifacts, ["implement"].map(str::to_owned));
        assert_eq!(step.mode, StepMode::ReadOnly);
        assert_eq!(step.timeout(), TESTS_STEP_TIMEOUT);
        assert_eq!(step.permission, PermissionPosture::ReadOnly);
        assert_eq!(step.automation, StepAutomationMode::Automatic);
        assert_eq!(step.output_type_title(), Some("RunTestsResult"));
        match &step.kind {
            StepKind::Tool {
                tool: ToolSpec::RunTests { commands },
            } => assert!(commands.is_empty()),
            other => panic!("tests should be a run-test tool, got {other:?}"),
        }
    }

    #[test]
    fn review_step_contract_is_stable() {
        let graph = workflow_graph();
        let step = graph.step("review").unwrap();

        assert_eq!(
            step.description,
            "Review the finished patch for blocking issues"
        );
        assert_eq!(step.kind, StepKind::Harness);
        assert_eq!(step.harness, HarnessKind::Codex);
        assert_eq!(step.harness_role, Some(HarnessRole::WorkflowReview));
        assert_eq!(
            step.required_artifacts,
            ["plan", "implement", "tests"].map(str::to_owned)
        );
        assert_eq!(step.artifact_format, StepArtifactFormat::Json);
        assert_eq!(step.mode, StepMode::ReadOnly);
        assert!(step.timeout().is_zero());
        assert_eq!(step.permission, PermissionPosture::ReadOnly);
        assert_eq!(step.automation, StepAutomationMode::Manual);
        assert_eq!(step.output_type_title(), Some("ReviewResultV3"));
        assert_eq!(
            step.prompt_catalog_id,
            "workflow.plan_implement_review.review_v3"
        );
    }

    #[test]
    fn git_step_contract_is_stable() {
        let graph = workflow_graph();
        let step = graph.step("git").unwrap();

        assert_eq!(
            step.description,
            "Prepare the final patch and commit message"
        );
        assert_eq!(
            step.required_artifacts,
            ["implement", "tests", "review"].map(str::to_owned)
        );
        assert_eq!(step.harness_role, Some(HarnessRole::Git));
        assert_eq!(step.mode, StepMode::Mutating);
        assert!(step.timeout().is_zero());
        assert_eq!(step.permission, PermissionPosture::WorkspaceWrite);
        assert_eq!(step.automation, StepAutomationMode::Automatic);
        assert_eq!(step.retries, Default::default());
        assert_eq!(step.output_type_title(), Some("CommitMessage"));
        assert_eq!(step.prompt_catalog_id, "workflow.plan_implement_review.git");
        match &step.kind {
            StepKind::Tool {
                tool:
                    ToolSpec::Git {
                        tests_step,
                        commands,
                    },
            } => {
                assert_eq!(tests_step, TESTS_STEP);
                assert!(commands.is_empty());
            }
            other => panic!("git should be a git tool, got {other:?}"),
        }
    }
}
