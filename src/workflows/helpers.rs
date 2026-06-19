use std::time::Duration;

use anyhow::Result;
use schemars::JsonSchema;

use super::types::{HarnessKind, HarnessRole, PermissionPosture, Step, StepMode, WorkflowGraph};

pub(super) fn single_step_json_workflow<T: JsonSchema>(
    step_id: impl Into<String>,
    prompt_catalog_id: impl Into<String>,
    description: impl Into<String>,
) -> Result<WorkflowGraph> {
    WorkflowGraph::new(vec![
        Step::harness::<T>(
            step_id,
            HarnessKind::Codex,
            prompt_catalog_id,
            Vec::new(),
            StepMode::ReadOnly,
            Duration::ZERO,
            PermissionPosture::ReadOnly,
        )?
        .with_harness_role(HarnessRole::WorkflowPlan)
        .without_checkpoint()
        .with_description(description),
    ])
}
