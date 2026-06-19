use anyhow::Result;

use super::helpers::single_step_json_workflow;
use super::types::{ForEachItemsResult, Workflow, WorkflowGraph, WorkflowInput};

pub const FOR_EACH_EXTRACTOR_WORKFLOW_ID: &str = "__for_each_items";
pub const FOR_EACH_EXTRACTOR_STEP_ID: &str = "extract_items";

pub struct ForEachItemsWorkflow;

impl Workflow for ForEachItemsWorkflow {
    fn id(&self) -> &'static str {
        FOR_EACH_EXTRACTOR_WORKFLOW_ID
    }

    fn description(&self) -> &'static str {
        "Internal read-only workflow that extracts /for-each item lists."
    }

    fn hidden_from_lists(&self) -> bool {
        true
    }

    fn graph(&self, _input: &WorkflowInput) -> Result<WorkflowGraph> {
        single_step_json_workflow::<ForEachItemsResult>(
            FOR_EACH_EXTRACTOR_STEP_ID,
            "workflow.__for_each_items.extract_items",
            "Extract /for-each items",
        )
    }
}

#[cfg(test)]
mod tests {
    use camino::Utf8PathBuf;

    use crate::workflows::types::{
        HarnessKind, HarnessRole, PermissionPosture, StepArtifactFormat, StepMode,
    };

    use super::*;

    #[test]
    fn graph_is_hidden_plan_json_extractor_without_checkpoint() {
        let graph = ForEachItemsWorkflow
            .graph(&WorkflowInput {
                user_prompt: "List modules needing docs".to_owned(),
                target: Utf8PathBuf::from("."),
                input: None,
                image_attachments: Vec::new(),
            })
            .unwrap();

        assert_eq!(ForEachItemsWorkflow.id(), FOR_EACH_EXTRACTOR_WORKFLOW_ID);
        assert!(ForEachItemsWorkflow.hidden_from_lists());
        assert_eq!(graph.steps().len(), 1);
        let step = graph.step(FOR_EACH_EXTRACTOR_STEP_ID).unwrap();
        assert_eq!(step.harness, HarnessKind::Codex);
        assert_eq!(step.harness_role, Some(HarnessRole::WorkflowPlan));
        assert_eq!(step.checkpoint_kind(), None);
        assert_eq!(step.mode, StepMode::ReadOnly);
        assert_eq!(step.permission, PermissionPosture::ReadOnly);
        assert!(step.timeout().is_zero());
        assert_eq!(step.artifact_format, StepArtifactFormat::Json);
        assert_eq!(
            step.prompt_catalog_id,
            "workflow.__for_each_items.extract_items"
        );
        assert_eq!(
            step.output_schema
                .get("title")
                .and_then(|value| value.as_str()),
            Some("ForEachItemsResult")
        );
    }
}
