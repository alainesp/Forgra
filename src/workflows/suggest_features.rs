use anyhow::Result;

use super::helpers::single_step_json_workflow;
use super::types::{FeatureSuggestionsResult, Workflow, WorkflowGraph, WorkflowInput};

pub const SUGGEST_FEATURES_WORKFLOW_ID: &str = "__suggest_features";
pub const SUGGEST_FEATURES_STEP_ID: &str = "suggest_features";

pub struct SuggestFeaturesWorkflow;

impl Workflow for SuggestFeaturesWorkflow {
    fn id(&self) -> &'static str {
        SUGGEST_FEATURES_WORKFLOW_ID
    }

    fn description(&self) -> &'static str {
        "Internal read-only workflow that suggests backlog features for the selected workflow."
    }

    fn hidden_from_lists(&self) -> bool {
        true
    }

    fn graph(&self, _input: &WorkflowInput) -> Result<WorkflowGraph> {
        single_step_json_workflow::<FeatureSuggestionsResult>(
            SUGGEST_FEATURES_STEP_ID,
            "workflow.__suggest_features.suggest_features",
            "Suggest features",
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
    fn graph_is_hidden_read_only_workflow_plan_json_suggester() {
        let graph = SuggestFeaturesWorkflow
            .graph(&WorkflowInput {
                user_prompt: "focus on git workflows".to_owned(),
                target: Utf8PathBuf::from("."),
                input: None,
                image_attachments: Vec::new(),
            })
            .unwrap();

        assert_eq!(SuggestFeaturesWorkflow.id(), SUGGEST_FEATURES_WORKFLOW_ID);
        assert!(SuggestFeaturesWorkflow.hidden_from_lists());
        assert_eq!(graph.steps().len(), 1);
        let step = graph.step(SUGGEST_FEATURES_STEP_ID).unwrap();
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
            Some("FeatureSuggestionsResult")
        );

        assert_eq!(
            step.prompt_catalog_id,
            "workflow.__suggest_features.suggest_features"
        );
    }
}
