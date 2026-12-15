use std::time::Duration;

use anyhow::Result;

use super::types::{
    HarnessKind, HarnessRole, PermissionPosture, Step, StepAutomationMode, StepMode, Workflow,
    WorkflowCompletionDialog, WorkflowGraph, WorkflowInput,
};

pub struct AskWorkflow;

pub const ASK_WORKFLOW_ID: &str = "ask";

const ASK_STEP: &str = "ask";
const ASK_STEP_TIMEOUT: Duration = Duration::ZERO;

impl Workflow for AskWorkflow {
    fn id(&self) -> &'static str {
        ASK_WORKFLOW_ID
    }

    fn description(&self) -> &'static str {
        "Plan clarifies the question, then Ask investigates and answers in Markdown. Both are read-only and automatic by default."
    }

    fn completion_dialog(&self) -> Option<WorkflowCompletionDialog> {
        Some(WorkflowCompletionDialog {
            step_id: ASK_STEP,
            title: "Ask",
        })
    }

    fn graph(&self, _input: &WorkflowInput) -> Result<WorkflowGraph> {
        WorkflowGraph::new(vec![
            super::helpers::plan_step(StepAutomationMode::Automatic)?
                .with_description("Clarify the question and plan the investigation"),
            ask_step("workflow.ask.ask", vec!["plan".to_owned()])?,
        ])
    }
}

pub(crate) fn audit_graph() -> Result<WorkflowGraph> {
    WorkflowGraph::new(vec![ask_step("workflow.ask.audit", Vec::new())?])
}

fn ask_step(prompt: &str, dependencies: Vec<String>) -> Result<Step> {
    Ok(Step::harness_markdown(
        ASK_STEP,
        HarnessKind::Codex,
        prompt,
        dependencies,
        StepMode::ReadOnly,
        ASK_STEP_TIMEOUT,
        PermissionPosture::ReadOnly,
    )?
    .with_harness_role(HarnessRole::WorkflowAsk)
    .without_checkpoint()
    .with_description("Investigate the repository and answer in Markdown"))
}

#[cfg(test)]
mod tests {
    use camino::Utf8PathBuf;

    use crate::workflows::types::{StepArtifactFormat, StepAutomationMode};

    use super::*;

    #[test]
    fn graph_shares_plan_and_automatically_answers_read_only() {
        assert_eq!(AskWorkflow.id(), ASK_WORKFLOW_ID);

        let input = WorkflowInput {
            user_prompt: "Explain this repository".to_owned(),
            target: Utf8PathBuf::from("."),
            input: None,
            image_attachments: Vec::new(),
        };
        let graph = AskWorkflow.graph(&input).unwrap();
        let implementation = super::super::plan_implement_review::PlanImplementReviewWorkflow
            .graph(&input)
            .unwrap();
        assert_eq!(graph.steps().len(), 2);
        let plan = graph.step("plan").unwrap();
        let manual = implementation.step("plan").unwrap();
        assert_eq!(manual.automation, StepAutomationMode::Manual);
        assert_eq!(
            *plan,
            manual
                .clone()
                .with_automation(StepAutomationMode::Automatic)
                .with_description(plan.description.clone())
        );
        assert_eq!(graph.final_step_id(), None);
        assert_eq!(AskWorkflow.id(), "ask");
        let step = graph.step(ASK_STEP).unwrap();
        assert_eq!(step.mode, StepMode::ReadOnly);
        assert_eq!(step.permission, PermissionPosture::ReadOnly);
        assert_eq!(step.harness, HarnessKind::Codex);
        assert_eq!(step.harness_role, Some(HarnessRole::WorkflowAsk));
        assert_eq!(step.harness_profile_role, None);
        assert_eq!(step.automation, StepAutomationMode::Automatic);
        assert_eq!(step.artifact_format, StepArtifactFormat::Markdown);
        assert!(step.timeout().is_zero());
        assert_eq!(step.checkpoint_kind(), None);
        assert_eq!(step.required_artifacts, ["plan"]);
        assert_eq!(step.prompt_catalog_id, "workflow.ask.ask");
        assert_eq!(
            AskWorkflow.completion_dialog(),
            Some(WorkflowCompletionDialog {
                step_id: ASK_STEP,
                title: "Ask"
            })
        );
    }
}
