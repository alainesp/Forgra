use std::time::Duration;

use anyhow::Result;
use schemars::{JsonSchema, schema_for};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::structured_output::{OUTPUT_CONTRACT_VERSION, normalize_schema};

use super::graph::StepCheckpointKind;
use super::harness::{
    HarnessKind, HarnessRole, PermissionPosture, StepArtifactFormat, StepAutomationMode, StepMode,
};
use super::outputs::CommitMessage;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum StepKind {
    #[default]
    Harness,
    Tool {
        tool: ToolSpec,
    },
    AskUser {
        question: UserQuestion,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "id", rename_all = "snake_case")]
pub enum ToolSpec {
    RunChecks {
        commands: Vec<Vec<String>>,
    },
    CollectPatch,
    Gate {
        artifact: String,
    },
    FinalizeResult {
        patch_artifact: String,
        commit_intent_artifact: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        checks_artifact: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        summary_artifact: Option<String>,
    },
    Git {
        checks_step: String,
        commands: Vec<Vec<String>>,
    },
}

impl ToolSpec {
    pub fn id(&self) -> &'static str {
        match self {
            Self::RunChecks { .. } => "run_checks",
            Self::CollectPatch => "collect_patch",
            Self::Gate { .. } => "gate",
            Self::FinalizeResult { .. } => "finalize_result",
            Self::Git { .. } => "git",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct UserQuestion {
    pub prompt: String,
    #[serde(default)]
    pub presentation: UserQuestionPresentation,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct UserQuestionOption {
    pub label: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(default)]
    pub recommended: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum UserQuestionPresentation {
    #[default]
    Question,
    Checkpoint {
        step: String,
    },
    PlanApproval {
        plan_step: String,
    },
    ReviewApproval {
        review_step: String,
    },
    Failure {
        step: String,
    },
    GitConflictResolution {
        step: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct RetryPolicy {
    pub structured_repair_retries: u32,
    pub process_retries: u32,
}

impl RetryPolicy {
    fn none() -> Self {
        Self {
            structured_repair_retries: 0,
            process_retries: 0,
        }
    }
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self {
            structured_repair_retries: 1,
            process_retries: 0,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum StepBypassPolicy {
    #[default]
    Cascade,
    UseTaskPrompt,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Step {
    pub id: String,
    pub description: String,
    #[serde(default)]
    pub kind: StepKind,
    #[serde(default)]
    pub harness: HarnessKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness_role: Option<HarnessRole>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness_profile_role: Option<HarnessRole>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skill: Option<String>,
    /// Stable key into the production prompt catalog. The catalog is the only
    /// authority for model-facing semantic prompt text.
    pub prompt_catalog_id: String,
    /// Ordering-only predecessors. Unlike `required_artifacts`, these steps are
    /// not rendered into the prompt and do not contribute mutating lineage.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub run_after: Vec<String>,
    pub required_artifacts: Vec<String>,
    #[serde(default, skip_serializing_if = "is_default_artifact_format")]
    pub artifact_format: StepArtifactFormat,
    pub output_schema: Value,
    /// Hard-break version for the semantic prompt and structured-output
    /// contract. Persisted steps without this exact version are unsupported.
    pub output_contract_version: u32,
    pub mode: StepMode,
    /// Wall-clock timeout in seconds. For harness-backed execution, `0` means
    /// no wall-clock deadline. Check tools keep their own bounded default when
    /// this is `0`.
    pub timeout_seconds: u64,
    pub retries: RetryPolicy,
    pub permission: PermissionPosture,
    #[serde(default)]
    pub automation: StepAutomationMode,
    #[serde(default)]
    pub bypass_policy: StepBypassPolicy,
    #[serde(default, skip_serializing_if = "is_false")]
    pub allow_no_changes: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub allow_read_only_mutations: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub format_edited_rust_files: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allowed_changed_paths: Vec<String>,
    #[serde(
        default = "default_checkpoint_enabled",
        skip_serializing_if = "is_default_checkpoint_enabled"
    )]
    pub checkpoint_enabled: bool,
}

impl Step {
    #[allow(clippy::too_many_arguments)]
    pub fn harness<T: JsonSchema>(
        id: impl Into<String>,
        harness: HarnessKind,
        prompt_catalog_id: impl Into<String>,
        required_artifacts: Vec<String>,
        mode: StepMode,
        timeout: Duration,
        permission: PermissionPosture,
    ) -> Result<Self> {
        Ok(Self::harness_from_output_schema(
            id,
            harness,
            prompt_catalog_id,
            required_artifacts,
            mode,
            timeout,
            permission,
            StepArtifactFormat::Json,
            serde_json::to_value(schema_for!(T))?,
        ))
    }

    pub fn tool<T: JsonSchema>(
        id: impl Into<String>,
        tool: ToolSpec,
        required_artifacts: Vec<String>,
        mode: StepMode,
    ) -> Result<Self> {
        Ok(Self::from_output_schema(
            id,
            StepKind::Tool { tool },
            String::new(),
            required_artifacts,
            mode,
            serde_json::to_value(schema_for!(T))?,
        ))
    }

    pub fn git_tool(
        id: impl Into<String>,
        checks_step: impl Into<String>,
        commands: Vec<Vec<String>>,
        prompt_catalog_id: impl Into<String>,
        required_artifacts: Vec<String>,
        timeout: Duration,
    ) -> Result<Self> {
        let mut step = Self::from_output_schema(
            id,
            StepKind::Tool {
                tool: ToolSpec::Git {
                    checks_step: checks_step.into(),
                    commands,
                },
            },
            prompt_catalog_id,
            required_artifacts,
            StepMode::Mutating,
            serde_json::to_value(schema_for!(CommitMessage))?,
        );
        step.harness_role = Some(HarnessRole::Git);
        step.timeout_seconds = timeout.as_secs();
        step.retries = RetryPolicy::default();
        step.permission = PermissionPosture::WorkspaceWrite;
        Ok(step)
    }

    pub fn ask_user<T: JsonSchema>(
        id: impl Into<String>,
        question: impl Into<String>,
        required_artifacts: Vec<String>,
    ) -> Result<Self> {
        Ok(Self::from_output_schema(
            id,
            StepKind::AskUser {
                question: UserQuestion {
                    prompt: question.into(),
                    presentation: UserQuestionPresentation::Question,
                },
            },
            String::new(),
            required_artifacts,
            StepMode::ReadOnly,
            serde_json::to_value(schema_for!(T))?,
        ))
    }

    #[allow(clippy::too_many_arguments)]
    pub fn harness_markdown(
        id: impl Into<String>,
        harness: HarnessKind,
        prompt_catalog_id: impl Into<String>,
        required_artifacts: Vec<String>,
        mode: StepMode,
        timeout: Duration,
        permission: PermissionPosture,
    ) -> Result<Self> {
        Ok(Self::harness_from_output_schema(
            id,
            harness,
            prompt_catalog_id,
            required_artifacts,
            mode,
            timeout,
            permission,
            StepArtifactFormat::Markdown,
            json!({}),
        ))
    }

    pub fn timeout(&self) -> Duration {
        Duration::from_secs(self.timeout_seconds)
    }

    pub fn with_harness_role(mut self, role: HarnessRole) -> Self {
        self.harness_role = Some(role);
        self
    }

    pub fn with_harness_profile_role(mut self, role: HarnessRole) -> Self {
        self.harness_profile_role = Some(role);
        self
    }

    pub fn with_skill(mut self, skill: impl Into<String>) -> Self {
        self.skill = Some(skill.into());
        self
    }

    pub fn with_description(mut self, description: impl Into<String>) -> Self {
        self.description = description.into();
        self
    }

    pub fn with_run_after(mut self, steps: impl IntoIterator<Item = String>) -> Self {
        self.run_after = steps.into_iter().collect();
        self
    }

    pub fn with_automation(mut self, automation: StepAutomationMode) -> Self {
        self.automation = automation;
        self
    }

    pub fn with_bypass_policy(mut self, policy: StepBypassPolicy) -> Self {
        self.bypass_policy = policy;
        self
    }

    pub fn with_allow_no_changes(mut self, allow: bool) -> Self {
        self.allow_no_changes = allow;
        self
    }

    pub fn with_allow_read_only_mutations(mut self, allow: bool) -> Self {
        self.allow_read_only_mutations = allow;
        self
    }

    pub fn with_format_edited_rust_files(mut self) -> Self {
        self.format_edited_rust_files = true;
        self
    }

    pub fn with_allowed_changed_paths(
        mut self,
        patterns: impl IntoIterator<Item = String>,
    ) -> Self {
        self.allowed_changed_paths = patterns.into_iter().collect();
        self
    }

    pub fn without_checkpoint(mut self) -> Self {
        self.checkpoint_enabled = false;
        self
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout_seconds = timeout.as_secs();
        self
    }

    pub fn output_type_title(&self) -> Option<&str> {
        schema_title(&self.output_schema)
    }

    pub fn checkpoint_kind(&self) -> Option<StepCheckpointKind> {
        if !self.checkpoint_enabled {
            return None;
        }
        if self.harness_role == Some(HarnessRole::WorkflowPlan)
            && self.artifact_format == StepArtifactFormat::Markdown
        {
            return Some(StepCheckpointKind::WorkflowPlan);
        }
        match self.output_type_title() {
            Some("ReviewResult" | "ReviewResultV2") => Some(StepCheckpointKind::ReviewResult),
            _ => None,
        }
    }

    pub fn kind_label(&self) -> &'static str {
        match &self.kind {
            StepKind::Harness => "harness",
            StepKind::Tool { .. } => "tool",
            StepKind::AskUser { .. } => "ask_user",
        }
    }

    pub fn tool_spec(&self) -> Option<&ToolSpec> {
        match &self.kind {
            StepKind::Tool { tool } => Some(tool),
            StepKind::Harness | StepKind::AskUser { .. } => None,
        }
    }

    fn from_output_schema(
        id: impl Into<String>,
        kind: StepKind,
        prompt_catalog_id: impl Into<String>,
        required_artifacts: Vec<String>,
        mode: StepMode,
        output_schema: Value,
    ) -> Self {
        let id = id.into();
        Self {
            description: humanize_step_id(&id),
            id,
            kind,
            harness: HarnessKind::Codex,
            harness_role: None,
            harness_profile_role: None,
            skill: None,
            prompt_catalog_id: prompt_catalog_id.into(),
            run_after: Vec::new(),
            required_artifacts,
            artifact_format: StepArtifactFormat::Json,
            output_schema: normalize_schema(output_schema)
                .expect("locally constructed step schema must normalize"),
            output_contract_version: OUTPUT_CONTRACT_VERSION,
            mode,
            timeout_seconds: 0,
            retries: RetryPolicy::none(),
            permission: PermissionPosture::ReadOnly,
            automation: StepAutomationMode::Automatic,
            bypass_policy: StepBypassPolicy::Cascade,
            allow_no_changes: false,
            allow_read_only_mutations: false,
            format_edited_rust_files: false,
            allowed_changed_paths: Vec::new(),
            checkpoint_enabled: true,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn harness_from_output_schema(
        id: impl Into<String>,
        harness: HarnessKind,
        prompt_catalog_id: impl Into<String>,
        required_artifacts: Vec<String>,
        mode: StepMode,
        timeout: Duration,
        permission: PermissionPosture,
        artifact_format: StepArtifactFormat,
        output_schema: Value,
    ) -> Self {
        let mut step = Self::from_output_schema(
            id,
            StepKind::Harness,
            prompt_catalog_id,
            required_artifacts,
            mode,
            output_schema,
        );
        step.artifact_format = artifact_format;
        step.harness = harness;
        step.timeout_seconds = timeout.as_secs();
        step.retries = RetryPolicy::default();
        step.permission = permission;
        step
    }
}

fn schema_title(schema: &Value) -> Option<&str> {
    schema.get("title").and_then(Value::as_str)
}

fn is_default_artifact_format(format: &StepArtifactFormat) -> bool {
    *format == StepArtifactFormat::Json
}

fn is_false(value: &bool) -> bool {
    !*value
}

fn default_checkpoint_enabled() -> bool {
    true
}

fn is_default_checkpoint_enabled(checkpoint_enabled: &bool) -> bool {
    *checkpoint_enabled
}

fn humanize_step_id(id: &str) -> String {
    id.replace('_', " ")
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use serde_json::json;

    use super::super::graph::WorkflowGraph;
    use super::super::outputs::{
        CollectPatchResult, CommitIntent, FinalWorkflowResult, GateResult, ReviewResult,
        RunChecksResult,
    };
    use super::*;

    fn test_step(id: &str) -> Step {
        Step::harness::<GateResult>(
            id,
            HarnessKind::FakeCodex,
            "test",
            Vec::new(),
            StepMode::ReadOnly,
            Duration::from_secs(10),
            PermissionPosture::ReadOnly,
        )
        .expect("step")
    }

    #[test]
    fn tool_spec_accessors_cover_all_variants() {
        assert_eq!(
            ToolSpec::RunChecks {
                commands: vec![vec!["cargo".into(), "test".into()]]
            }
            .id(),
            "run_checks"
        );
        assert_eq!(ToolSpec::CollectPatch.id(), "collect_patch");
        assert_eq!(
            ToolSpec::Gate {
                artifact: "plan".into()
            }
            .id(),
            "gate"
        );
        assert_eq!(
            ToolSpec::FinalizeResult {
                patch_artifact: "patch".into(),
                commit_intent_artifact: "commit".into(),
                checks_artifact: Some("checks".into()),
                summary_artifact: Some("summary".into()),
            }
            .id(),
            "finalize_result"
        );
        assert_eq!(
            ToolSpec::Git {
                checks_step: "checks".into(),
                commands: Vec::new(),
            }
            .id(),
            "git"
        );
    }

    #[test]
    fn step_accessors_cover_kind_labels_tool_specs_and_review_checkpoints() {
        let harness = Step::harness::<ReviewResult>(
            "review",
            HarnessKind::FakeCodex,
            "review",
            Vec::new(),
            StepMode::ReadOnly,
            Duration::from_secs(10),
            PermissionPosture::ReadOnly,
        )
        .unwrap();
        assert_eq!(
            harness.checkpoint_kind(),
            Some(StepCheckpointKind::ReviewResult)
        );
        assert_eq!(harness.kind_label(), "harness");
        assert_eq!(harness.tool_spec(), None);

        let tool = Step::tool::<RunChecksResult>(
            "checks",
            ToolSpec::RunChecks {
                commands: vec![vec!["cargo".into(), "test".into()]],
            },
            Vec::new(),
            StepMode::ReadOnly,
        )
        .unwrap();
        assert_eq!(tool.kind_label(), "tool");
        assert_eq!(tool.tool_spec().map(ToolSpec::id), Some("run_checks"));

        let ask = Step::ask_user::<GateResult>("ask", "continue?", Vec::new()).unwrap();
        assert_eq!(ask.kind_label(), "ask_user");
        assert_eq!(ask.tool_spec(), None);
    }

    #[test]
    fn git_tool_constructor_sets_commit_message_runtime_defaults() {
        let commands = vec![vec![
            "git".to_owned(),
            "diff".to_owned(),
            "--check".to_owned(),
        ]];
        let step = Step::git_tool(
            "git",
            "checks",
            commands.clone(),
            "Write the commit message.",
            vec!["checks".to_owned()],
            Duration::from_secs(15),
        )
        .unwrap();

        assert_eq!(step.kind_label(), "tool");
        assert_eq!(step.harness, HarnessKind::Codex);
        assert_eq!(step.harness_role, Some(HarnessRole::Git));
        assert_eq!(step.mode, StepMode::Mutating);
        assert_eq!(step.permission, PermissionPosture::WorkspaceWrite);
        assert_eq!(step.retries, RetryPolicy::default());
        assert_eq!(step.timeout(), Duration::from_secs(15));
        assert_eq!(step.prompt_catalog_id, "Write the commit message.");
        assert_eq!(step.required_artifacts, ["checks"].map(str::to_owned));
        assert_eq!(step.artifact_format, StepArtifactFormat::Json);
        assert_eq!(step.automation, StepAutomationMode::Automatic);
        assert_eq!(step.output_type_title(), Some("CommitMessage"));
        match &step.kind {
            StepKind::Tool {
                tool:
                    ToolSpec::Git {
                        checks_step,
                        commands: actual_commands,
                    },
            } => {
                assert_eq!(checks_step, "checks");
                assert_eq!(actual_commands, &commands);
            }
            other => panic!("git helper should build a git tool, got {other:?}"),
        }

        let graph = WorkflowGraph::new(vec![test_step("checks"), step]).unwrap();
        assert_eq!(graph.topological_order(), ["checks", "git"]);
    }

    #[test]
    fn allows_zero_harness_timeout_as_unlimited() {
        let mut zero_timeout = test_step("plan");
        zero_timeout.timeout_seconds = 0;

        let graph = WorkflowGraph::new(vec![zero_timeout]).unwrap();

        assert!(graph.step("plan").unwrap().timeout().is_zero());
    }

    #[test]
    fn step_automation_uses_auto_wire_value_and_defaults_to_auto() {
        assert_eq!(
            serde_json::to_string(&StepAutomationMode::Automatic).unwrap(),
            r#""auto""#
        );
        assert_eq!(
            serde_json::from_str::<StepAutomationMode>(r#""auto""#).unwrap(),
            StepAutomationMode::Automatic
        );
        assert_eq!(StepAutomationMode::Automatic.id(), "auto");

        let step = test_step("plan");
        assert_eq!(step.automation, StepAutomationMode::Automatic);
        let value = serde_json::to_value(&step).unwrap();
        assert_eq!(value["automation"], "auto");
    }

    #[test]
    fn step_skill_is_optional_and_skipped_when_absent() {
        let step = test_step("plan");
        let value = serde_json::to_value(&step).unwrap();
        assert!(value.get("skill").is_none());

        let parsed: Step = serde_json::from_value(value).unwrap();
        assert_eq!(parsed.skill, None);

        let value = serde_json::to_value(test_step("plan").with_skill("grill-me")).unwrap();
        assert_eq!(value["skill"], "grill-me");
        let parsed: Step = serde_json::from_value(value).unwrap();
        assert_eq!(parsed.skill.as_deref(), Some("grill-me"));
    }

    #[test]
    fn step_read_only_mutation_override_defaults_false_and_serializes_when_enabled() {
        let step = test_step("plan");
        assert!(!step.allow_read_only_mutations);
        let value = serde_json::to_value(&step).unwrap();
        assert!(value.get("allow_read_only_mutations").is_none());

        let parsed: Step = serde_json::from_value(value).unwrap();
        assert!(!parsed.allow_read_only_mutations);

        let value =
            serde_json::to_value(test_step("plan").with_allow_read_only_mutations(true)).unwrap();
        assert_eq!(value["allow_read_only_mutations"], true);
        let parsed: Step = serde_json::from_value(value).unwrap();
        assert!(parsed.allow_read_only_mutations);
    }

    #[test]
    fn artifact_format_defaults_to_json_and_markdown_plan_checkpoints() {
        let json_step = test_step("collect");
        assert_eq!(json_step.artifact_format, StepArtifactFormat::Json);
        assert_eq!(json_step.checkpoint_kind(), None);

        let plan = Step::harness_markdown(
            "plan",
            HarnessKind::FakeCodex,
            "plan",
            Vec::new(),
            StepMode::ReadOnly,
            Duration::from_secs(10),
            PermissionPosture::ReadOnly,
        )
        .unwrap()
        .with_harness_role(HarnessRole::WorkflowPlan);
        assert_eq!(plan.artifact_format, StepArtifactFormat::Markdown);
        assert_eq!(
            plan.checkpoint_kind(),
            Some(StepCheckpointKind::WorkflowPlan)
        );

        let graph = WorkflowGraph::new(vec![plan]);
        assert!(graph.is_ok());
    }

    #[test]
    fn stale_step_legacy_key_is_ignored() {
        let step = Step::harness::<CommitIntent>(
            "commit_intent",
            HarnessKind::FakeAntigravity,
            "commit",
            Vec::new(),
            StepMode::ReadOnly,
            Duration::from_secs(10),
            PermissionPosture::ReadOnly,
        )
        .unwrap();

        let mut value = serde_json::to_value(&step).unwrap();
        value["agent"] = json!("fake_opencode");
        value["harness_strategy"] = json!("prompt");
        let parsed: Step = serde_json::from_value(value).unwrap();
        assert_eq!(parsed.harness, HarnessKind::FakeAntigravity);

        let mut stale_only = serde_json::to_value(&step).unwrap();
        stale_only.as_object_mut().unwrap().remove("harness");
        stale_only["agent"] = json!("fake_claude");
        stale_only["harness_strategy"] = json!("headless_pty");
        let parsed: Step = serde_json::from_value(stale_only).unwrap();
        assert_eq!(parsed.harness, HarnessKind::Codex);
    }

    #[test]
    fn finalizer_tool_constructor_preserves_output_title() {
        let step = Step::tool::<FinalWorkflowResult>(
            "finalize",
            ToolSpec::FinalizeResult {
                patch_artifact: "patch".into(),
                commit_intent_artifact: "commit".into(),
                checks_artifact: None,
                summary_artifact: None,
            },
            vec!["patch".into(), "commit".into()],
            StepMode::ReadOnly,
        )
        .unwrap();

        assert_eq!(step.output_type_title(), Some("FinalWorkflowResult"));
    }

    #[test]
    fn collect_patch_tool_constructor_preserves_output_title() {
        let step = Step::tool::<CollectPatchResult>(
            "collect_patch",
            ToolSpec::CollectPatch,
            vec!["implement".into()],
            StepMode::ReadOnly,
        )
        .unwrap();

        assert_eq!(step.output_type_title(), Some("CollectPatchResult"));
    }
}
