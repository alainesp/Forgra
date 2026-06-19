use anyhow::Result;

use super::helpers::single_step_json_workflow;
use super::types::{AuditCodebasePromptResult, Workflow, WorkflowGraph, WorkflowInput};

pub const AUDIT_CODEBASE_PROMPT_WORKFLOW_ID: &str = "__audit_codebase_prompt";
pub const AUDIT_CODEBASE_PROMPT_STEP_ID: &str = "audit_codebase_prompt";

pub struct AuditCodebasePromptWorkflow;

impl Workflow for AuditCodebasePromptWorkflow {
    fn id(&self) -> &'static str {
        AUDIT_CODEBASE_PROMPT_WORKFLOW_ID
    }

    fn description(&self) -> &'static str {
        "Internal read-only workflow that refines deep codebase audit prompts."
    }

    fn hidden_from_lists(&self) -> bool {
        true
    }

    fn graph(&self, _input: &WorkflowInput) -> Result<WorkflowGraph> {
        single_step_json_workflow::<AuditCodebasePromptResult>(
            AUDIT_CODEBASE_PROMPT_STEP_ID,
            "workflow.__audit_codebase_prompt.audit_codebase_prompt",
            "Refine audit prompt",
        )
    }
}

#[cfg(test)]
mod tests {
    use camino::Utf8PathBuf;

    use crate::workflows::types::{
        HarnessKind, HarnessRole, PermissionPosture, StepArtifactFormat, StepAutomationMode,
        StepMode,
    };

    use super::*;

    #[test]
    fn graph_is_hidden_read_only_workflow_plan_json_prompt_refiner() {
        let graph = AuditCodebasePromptWorkflow
            .graph(&WorkflowInput {
                user_prompt: "Module: Queue\nCategory focus: reliability".to_owned(),
                target: Utf8PathBuf::from("."),
                input: None,
                image_attachments: Vec::new(),
            })
            .unwrap();

        assert_eq!(
            AuditCodebasePromptWorkflow.id(),
            AUDIT_CODEBASE_PROMPT_WORKFLOW_ID
        );
        assert!(AuditCodebasePromptWorkflow.hidden_from_lists());
        assert_eq!(graph.steps().len(), 1);
        let step = graph.step(AUDIT_CODEBASE_PROMPT_STEP_ID).unwrap();
        assert_eq!(step.harness, HarnessKind::Codex);
        assert_eq!(step.harness_role, Some(HarnessRole::WorkflowPlan));
        assert_eq!(step.mode, StepMode::ReadOnly);
        assert_eq!(step.permission, PermissionPosture::ReadOnly);
        assert_eq!(step.automation, StepAutomationMode::Automatic);
        assert_eq!(step.artifact_format, StepArtifactFormat::Json);
        assert!(step.timeout().is_zero());
        assert_eq!(step.checkpoint_kind(), None);
        assert!(!step.checkpoint_enabled);
        assert_eq!(
            step.output_schema
                .get("title")
                .and_then(|value| value.as_str()),
            Some("AuditCodebasePromptResult")
        );
        assert!(
            step.output_schema["properties"]
                .get("improved_prompt")
                .is_some()
        );
        assert!(step.output_schema["properties"].get("rationale").is_some());

        assert_eq!(
            step.prompt_catalog_id,
            "workflow.__audit_codebase_prompt.audit_codebase_prompt"
        );
    }
}
