mod ask;
mod audit_codebase_modules;
mod audit_codebase_prompt;
mod audit_codebase_summary;
mod for_each_items;
mod helpers;
mod plan_implement_review;
mod suggest_features;
pub mod types;

use crate::registry::WorkflowRegistry;

use self::types::Workflow;

pub use self::ask::ASK_WORKFLOW_ID;
pub(crate) use self::ask::audit_graph;
pub use self::audit_codebase_modules::{
    AUDIT_CODEBASE_MODULES_STEP_ID, AUDIT_CODEBASE_MODULES_WORKFLOW_ID,
};
pub use self::audit_codebase_prompt::{
    AUDIT_CODEBASE_PROMPT_STEP_ID, AUDIT_CODEBASE_PROMPT_WORKFLOW_ID,
};
pub use self::audit_codebase_summary::{
    AUDIT_CODEBASE_SUMMARY_STEP_ID, AUDIT_CODEBASE_SUMMARY_WORKFLOW_ID,
};
pub use self::for_each_items::{FOR_EACH_EXTRACTOR_STEP_ID, FOR_EACH_EXTRACTOR_WORKFLOW_ID};
pub use self::plan_implement_review::PLAN_IMPLEMENT_REVIEW_WORKFLOW_ID;
pub use self::suggest_features::{SUGGEST_FEATURES_STEP_ID, SUGGEST_FEATURES_WORKFLOW_ID};

pub(crate) fn built_in_workflows() -> Vec<Box<dyn Workflow>> {
    vec![
        Box::new(audit_codebase_modules::AuditCodebaseModulesWorkflow),
        Box::new(audit_codebase_prompt::AuditCodebasePromptWorkflow),
        Box::new(audit_codebase_summary::AuditCodebaseSummaryWorkflow),
        Box::new(ask::AskWorkflow),
        Box::new(for_each_items::ForEachItemsWorkflow),
        Box::new(plan_implement_review::PlanImplementReviewWorkflow),
        Box::new(suggest_features::SuggestFeaturesWorkflow),
    ]
}

pub fn built_in_registry() -> anyhow::Result<WorkflowRegistry> {
    WorkflowRegistry::new(built_in_workflows())
}

#[cfg(test)]
mod tests {
    use super::*;
    use camino::Utf8PathBuf;

    use crate::workflows::types::WorkflowInput;

    #[test]
    fn registry_includes_public_built_in_workflows() {
        let registry = built_in_registry().unwrap();
        let workflows = registry
            .list()
            .into_iter()
            .map(|workflow| workflow.id)
            .collect::<Vec<_>>();

        assert_eq!(
            workflows,
            [ASK_WORKFLOW_ID, PLAN_IMPLEMENT_REVIEW_WORKFLOW_ID].map(str::to_owned)
        );
        assert!(registry.require("triage").is_err());
        assert!(registry.require("__subtask_planner").is_err());
        assert!(!workflows.contains(&"research".to_owned()));
        assert!(registry.require("research").is_err());
        assert!(registry.require("__auto_learn").is_err());

        for workflow in built_in_workflows() {
            let id = workflow.id();
            assert!(
                registry.require(id).is_ok(),
                "built-in workflow '{id}' should be registered"
            );
            assert_eq!(
                workflows.iter().any(|visible_id| visible_id == id),
                !workflow.hidden_from_lists(),
                "built-in workflow '{id}' visibility should match hidden_from_lists"
            );
        }
    }

    #[test]
    fn built_in_registry_workflow_graphs_validate() {
        let registry = built_in_registry().unwrap();
        let input = WorkflowInput {
            user_prompt: "test prompt".to_owned(),
            target: Utf8PathBuf::from("."),
            input: Some(serde_json::json!({
                "audit_codebase": {
                    "max_modules": 2
                }
            })),
            image_attachments: Vec::new(),
        };

        for workflow in built_in_workflows() {
            let id = workflow.id();
            let graph = registry
                .require(id)
                .unwrap_or_else(|err| {
                    panic!("built-in workflow '{id}' should be registered: {err}")
                })
                .graph(&input)
                .unwrap_or_else(|err| {
                    panic!("built-in workflow '{id}' graph should validate: {err}")
                });
            assert!(graph.step("triage").is_none());
            assert!(
                graph
                    .steps()
                    .iter()
                    .all(|step| !step.prompt_catalog_id.starts_with("workflow.triage."))
            );
        }
    }
}
