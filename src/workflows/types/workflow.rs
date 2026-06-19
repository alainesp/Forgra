use anyhow::Result;
use camino::Utf8PathBuf;
use schemars::{JsonSchema, schema_for};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::graph::WorkflowGraph;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct HarnessImageAttachment {
    pub name: String,
    #[schemars(with = "String")]
    pub path: Utf8PathBuf,
    pub mime_type: String,
    #[schemars(range(min = 1))]
    pub width: u32,
    #[schemars(range(min = 1))]
    pub height: u32,
    pub size_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct WorkflowInput {
    pub user_prompt: String,
    #[schemars(with = "String", description = "Target repository or directory path")]
    pub target: Utf8PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub image_attachments: Vec<HarnessImageAttachment>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WorkflowCompletionDialog {
    pub step_id: &'static str,
    pub title: &'static str,
}

pub trait Workflow: Send + Sync {
    fn id(&self) -> &'static str;
    fn description(&self) -> &'static str;
    fn input_schema(&self) -> Value {
        serde_json::to_value(schema_for!(WorkflowInput))
            .expect("WorkflowInput schema should serialize to JSON")
    }
    fn hidden_from_lists(&self) -> bool {
        false
    }
    fn completion_dialog(&self) -> Option<WorkflowCompletionDialog> {
        None
    }
    fn graph(&self, input: &WorkflowInput) -> Result<WorkflowGraph>;
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use crate::artifacts::validate_json;

    use super::*;

    struct SchemaWorkflow;

    impl Workflow for SchemaWorkflow {
        fn id(&self) -> &'static str {
            "schema"
        }

        fn description(&self) -> &'static str {
            "schema"
        }

        fn graph(&self, _input: &WorkflowInput) -> Result<WorkflowGraph> {
            unreachable!("schema tests do not build graphs")
        }
    }

    fn workflow_input_schema() -> Value {
        SchemaWorkflow.input_schema()
    }

    #[test]
    fn workflow_input_schema_accepts_minimal_input() {
        let schema = workflow_input_schema();

        validate_json(
            &json!({
                "user_prompt": "Implement the request",
                "target": "."
            }),
            &schema,
        )
        .expect("minimal workflow input should be valid");
    }

    #[test]
    fn workflow_input_schema_accepts_full_input() {
        let schema = workflow_input_schema();

        validate_json(
            &json!({
                "user_prompt": "Implement the request",
                "target": "C:/repo",
                "input": {
                    "mode": "focused",
                    "paths": ["src/lib.rs"]
                },
                "image_attachments": [
                    {
                        "name": "diagram.png",
                        "path": "attachments/diagram.png",
                        "mime_type": "image/png",
                        "width": 640,
                        "height": 480,
                        "size_bytes": 12345
                    }
                ]
            }),
            &schema,
        )
        .expect("full workflow input should be valid");
    }

    #[test]
    fn workflow_input_schema_rejects_missing_target() {
        let schema = workflow_input_schema();

        assert!(
            validate_json(
                &json!({
                    "user_prompt": "Implement the request"
                }),
                &schema
            )
            .is_err()
        );
    }

    #[test]
    fn workflow_input_schema_rejects_zero_image_dimensions() {
        let schema = workflow_input_schema();
        let valid_attachment = json!({
            "name": "diagram.png",
            "path": "attachments/diagram.png",
            "mime_type": "image/png",
            "width": 640,
            "height": 480,
            "size_bytes": 12345
        });

        let mut zero_width = valid_attachment.clone();
        zero_width["width"] = json!(0);
        assert!(
            validate_json(
                &json!({
                    "user_prompt": "Implement the request",
                    "target": ".",
                    "image_attachments": [zero_width]
                }),
                &schema
            )
            .is_err()
        );

        let mut zero_height = valid_attachment;
        zero_height["height"] = json!(0);
        assert!(
            validate_json(
                &json!({
                    "user_prompt": "Implement the request",
                    "target": ".",
                    "image_attachments": [zero_height]
                }),
                &schema
            )
            .is_err()
        );
    }
}
