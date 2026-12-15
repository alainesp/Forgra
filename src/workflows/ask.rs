use std::time::Duration;

use anyhow::Result;

use super::types::{
    HarnessKind, HarnessRole, PermissionPosture, Step, StepMode, Workflow,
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
        "Answer a repository question in one read-only step using the Ask role and save Markdown."
    }

    fn completion_dialog(&self) -> Option<WorkflowCompletionDialog> {
        Some(WorkflowCompletionDialog {
            step_id: ASK_STEP,
            title: "Ask",
        })
    }

    fn graph(&self, _input: &WorkflowInput) -> Result<WorkflowGraph> {
        WorkflowGraph::new(vec![
            Step::harness_markdown(
                ASK_STEP,
                HarnessKind::Codex,
                "workflow.ask.ask",
                Vec::new(),
                StepMode::ReadOnly,
                ASK_STEP_TIMEOUT,
                PermissionPosture::ReadOnly,
            )?
            .with_harness_role(HarnessRole::WorkflowAsk)
            .without_checkpoint()
            .with_description("Answer the question in Markdown"),
        ])
    }
}

#[cfg(test)]
mod tests {
    use camino::Utf8PathBuf;

    use crate::workflows::types::{StepArtifactFormat, StepAutomationMode};

    use super::*;

    #[test]
    fn graph_is_single_read_only_markdown_ask_role_step_without_checkpoint() {
        assert_eq!(AskWorkflow.id(), ASK_WORKFLOW_ID);

        let graph = AskWorkflow
            .graph(&WorkflowInput {
                user_prompt: "Explain this repository".to_owned(),
                target: Utf8PathBuf::from("."),
                input: None,
                image_attachments: Vec::new(),
            })
            .unwrap();

        assert_eq!(graph.steps().len(), 1);
        assert_eq!(graph.final_step_id(), None);
        assert_eq!(AskWorkflow.id(), "ask");
        let step = graph.step(ASK_STEP).unwrap();
        assert_eq!(step.mode, StepMode::ReadOnly);
        assert_eq!(step.permission, PermissionPosture::ReadOnly);
        assert_eq!(step.harness, HarnessKind::Codex);
        assert_eq!(step.harness_role, Some(HarnessRole::WorkflowAsk));
        assert_eq!(step.automation, StepAutomationMode::Automatic);
        assert_eq!(step.artifact_format, StepArtifactFormat::Markdown);
        assert!(step.timeout().is_zero());
        assert_eq!(step.checkpoint_kind(), None);
        assert!(step.required_artifacts.is_empty());
        assert!(step.run_after.is_empty());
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
