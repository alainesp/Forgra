use anyhow::{Result, anyhow};

use super::helpers::single_step_json_workflow;
use super::types::{AuditCodebaseModulesResult, Workflow, WorkflowGraph, WorkflowInput};

pub const AUDIT_CODEBASE_MODULES_WORKFLOW_ID: &str = "__audit_codebase_modules";
pub const AUDIT_CODEBASE_MODULES_STEP_ID: &str = "audit_codebase_modules";

pub struct AuditCodebaseModulesWorkflow;

impl Workflow for AuditCodebaseModulesWorkflow {
    fn id(&self) -> &'static str {
        AUDIT_CODEBASE_MODULES_WORKFLOW_ID
    }

    fn description(&self) -> &'static str {
        "Internal read-only workflow that extracts subsystem-level modules for codebase audits."
    }

    fn hidden_from_lists(&self) -> bool {
        true
    }

    fn graph(&self, input: &WorkflowInput) -> Result<WorkflowGraph> {
        audit_max_modules(input)?;
        single_step_json_workflow::<AuditCodebaseModulesResult>(
            AUDIT_CODEBASE_MODULES_STEP_ID,
            "workflow.__audit_codebase_modules.audit_codebase_modules",
            "Extract audit modules",
        )
    }
}

fn audit_max_modules(input: &WorkflowInput) -> Result<usize> {
    let max_modules = input
        .input
        .as_ref()
        .and_then(|value| value.get("audit_codebase"))
        .and_then(|value| value.get("max_modules"))
        .ok_or_else(|| {
            anyhow!(
                "__audit_codebase_modules requires input.audit_codebase.max_modules to be a positive integer"
            )
        })?;
    let max_modules = max_modules.as_u64().ok_or_else(|| {
        anyhow!(
            "__audit_codebase_modules requires input.audit_codebase.max_modules to be a positive integer"
        )
    })?;
    if max_modules == 0 {
        return Err(anyhow!(
            "__audit_codebase_modules requires input.audit_codebase.max_modules to be greater than zero"
        ));
    }
    usize::try_from(max_modules).map_err(|_| {
        anyhow!("__audit_codebase_modules input.audit_codebase.max_modules does not fit in usize")
    })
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
    fn graph_is_hidden_read_only_workflow_plan_json_extractor() {
        let graph = AuditCodebaseModulesWorkflow
            .graph(&WorkflowInput {
                user_prompt: "focus queue apply".to_owned(),
                target: Utf8PathBuf::from("."),
                input: Some(serde_json::json!({
                    "audit_codebase": {
                        "max_modules": 4
                    }
                })),
                image_attachments: Vec::new(),
            })
            .unwrap();

        assert_eq!(
            AuditCodebaseModulesWorkflow.id(),
            AUDIT_CODEBASE_MODULES_WORKFLOW_ID
        );
        assert!(AuditCodebaseModulesWorkflow.hidden_from_lists());
        assert_eq!(graph.steps().len(), 1);
        let step = graph.step(AUDIT_CODEBASE_MODULES_STEP_ID).unwrap();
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
            Some("AuditCodebaseModulesResult")
        );

        assert_eq!(
            step.prompt_catalog_id,
            "workflow.__audit_codebase_modules.audit_codebase_modules"
        );
    }

    #[test]
    fn graph_rejects_missing_max_modules() {
        let error = AuditCodebaseModulesWorkflow
            .graph(&WorkflowInput {
                user_prompt: "focus queue apply".to_owned(),
                target: Utf8PathBuf::from("."),
                input: None,
                image_attachments: Vec::new(),
            })
            .unwrap_err();

        assert!(
            error
                .to_string()
                .contains("input.audit_codebase.max_modules")
        );
    }

    #[test]
    fn graph_rejects_zero_max_modules() {
        let error = AuditCodebaseModulesWorkflow
            .graph(&WorkflowInput {
                user_prompt: "focus queue apply".to_owned(),
                target: Utf8PathBuf::from("."),
                input: Some(serde_json::json!({
                    "audit_codebase": {
                        "max_modules": 0
                    }
                })),
                image_attachments: Vec::new(),
            })
            .unwrap_err();

        assert!(error.to_string().contains("greater than zero"));
    }

    #[test]
    fn graph_rejects_non_integer_max_modules() {
        let error = AuditCodebaseModulesWorkflow
            .graph(&WorkflowInput {
                user_prompt: "focus queue apply".to_owned(),
                target: Utf8PathBuf::from("."),
                input: Some(serde_json::json!({
                    "audit_codebase": {
                        "max_modules": 1.5
                    }
                })),
                image_attachments: Vec::new(),
            })
            .unwrap_err();

        assert!(error.to_string().contains("positive integer"));
    }
}
