use anyhow::Result;

use super::helpers::single_step_json_workflow;
use super::types::{AuditCodebaseSummaryResult, Workflow, WorkflowGraph, WorkflowInput};

pub const AUDIT_CODEBASE_SUMMARY_WORKFLOW_ID: &str = "__audit_codebase_summary";
pub const AUDIT_CODEBASE_SUMMARY_STEP_ID: &str = "audit_codebase_summary";

pub struct AuditCodebaseSummaryWorkflow;

impl Workflow for AuditCodebaseSummaryWorkflow {
    fn id(&self) -> &'static str {
        AUDIT_CODEBASE_SUMMARY_WORKFLOW_ID
    }

    fn description(&self) -> &'static str {
        "Internal read-only workflow that synthesizes structured codebase audit findings."
    }

    fn hidden_from_lists(&self) -> bool {
        true
    }

    fn graph(&self, _input: &WorkflowInput) -> Result<WorkflowGraph> {
        single_step_json_workflow::<AuditCodebaseSummaryResult>(
            AUDIT_CODEBASE_SUMMARY_STEP_ID,
            "workflow.__audit_codebase_summary.audit_codebase_summary",
            "Synthesize audit findings",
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
    fn graph_is_hidden_read_only_workflow_plan_json_summary() {
        let graph = AuditCodebaseSummaryWorkflow
            .graph(&WorkflowInput {
                user_prompt: "Child task outputs:\n- abc | Queue | latest output.md".to_owned(),
                target: Utf8PathBuf::from("."),
                input: None,
                image_attachments: Vec::new(),
            })
            .unwrap();

        assert_eq!(
            AuditCodebaseSummaryWorkflow.id(),
            AUDIT_CODEBASE_SUMMARY_WORKFLOW_ID
        );
        assert!(AuditCodebaseSummaryWorkflow.hidden_from_lists());
        assert_eq!(graph.steps().len(), 1);
        let step = graph.step(AUDIT_CODEBASE_SUMMARY_STEP_ID).unwrap();
        assert_eq!(step.harness, HarnessKind::Codex);
        assert_eq!(step.harness_role, Some(HarnessRole::WorkflowPlan));
        assert_eq!(step.mode, StepMode::ReadOnly);
        assert_eq!(step.permission, PermissionPosture::ReadOnly);
        assert_eq!(step.automation, StepAutomationMode::Automatic);
        assert_eq!(step.artifact_format, StepArtifactFormat::Json);
        assert_eq!(step.retries.structured_repair_retries, 1);
        assert!(step.timeout().is_zero());
        assert_eq!(step.checkpoint_kind(), None);
        assert_eq!(
            step.output_schema
                .get("title")
                .and_then(|value| value.as_str()),
            Some("AuditCodebaseSummaryResult")
        );

        assert_eq!(
            step.prompt_catalog_id,
            "workflow.__audit_codebase_summary.audit_codebase_summary"
        );
    }

    #[test]
    fn summary_schema_exposes_findings_for_repair_validation() {
        let graph = AuditCodebaseSummaryWorkflow
            .graph(&WorkflowInput {
                user_prompt: "Synthesize".to_owned(),
                target: Utf8PathBuf::from("."),
                input: None,
                image_attachments: Vec::new(),
            })
            .unwrap();
        let schema = &graph
            .step(AUDIT_CODEBASE_SUMMARY_STEP_ID)
            .unwrap()
            .output_schema;

        assert_eq!(schema["title"], "AuditCodebaseSummaryResult");
        assert!(schema["properties"].get("summary").is_some());
        assert!(schema["properties"].get("findings").is_some());
        assert_eq!(schema["properties"]["findings"]["items"]["type"], "object");
    }
}
