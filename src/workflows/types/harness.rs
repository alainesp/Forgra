use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum HarnessKind {
    #[default]
    Codex,
    Claude,
    #[serde(alias = "agy")]
    Antigravity,
    #[serde(rename = "opencode")]
    OpenCode,
    FakeCodex,
    FakeClaude,
    #[serde(rename = "fake_antigravity")]
    FakeAntigravity,
    #[serde(rename = "fake_opencode")]
    FakeOpenCode,
}

impl HarnessKind {
    pub const REAL_HARNESSES: &'static [Self] =
        &[Self::Codex, Self::Claude, Self::Antigravity, Self::OpenCode];

    pub fn from_harness_id(id: &str) -> Option<Self> {
        match id {
            "codex" => Some(Self::Codex),
            "claude" => Some(Self::Claude),
            "antigravity" | "agy" => Some(Self::Antigravity),
            "opencode" => Some(Self::OpenCode),
            _ => None,
        }
    }

    pub fn harness_id(self) -> &'static str {
        match self {
            Self::Codex => "codex",
            Self::Claude => "claude",
            Self::Antigravity => "antigravity",
            Self::OpenCode => "opencode",
            Self::FakeCodex => "fake-codex",
            Self::FakeClaude => "fake-claude",
            Self::FakeAntigravity => "fake-antigravity",
            Self::FakeOpenCode => "fake-opencode",
        }
    }

    pub fn command_name(self) -> &'static str {
        match self {
            Self::Codex | Self::FakeCodex => "codex",
            Self::Claude | Self::FakeClaude => "claude",
            Self::Antigravity | Self::FakeAntigravity => "agy",
            Self::OpenCode | Self::FakeOpenCode => "opencode",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Codex => "Codex",
            Self::Claude => "Claude",
            Self::Antigravity => "Antigravity",
            Self::OpenCode => "OpenCode",
            Self::FakeCodex => "fake-codex",
            Self::FakeClaude => "fake-claude",
            Self::FakeAntigravity => "fake-antigravity",
            Self::FakeOpenCode => "fake-opencode",
        }
    }

    pub fn real_kind(self) -> Self {
        match self {
            Self::Codex | Self::FakeCodex => Self::Codex,
            Self::Claude | Self::FakeClaude => Self::Claude,
            Self::Antigravity | Self::FakeAntigravity => Self::Antigravity,
            Self::OpenCode | Self::FakeOpenCode => Self::OpenCode,
        }
    }
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum HarnessRole {
    Git,
    #[doc(hidden)]
    #[serde(rename = "triage")]
    #[schemars(skip)]
    LegacyTriage,
    #[serde(rename = "git_conflict_resolution")]
    ConflictResolution,
    #[serde(rename = "ask")]
    WorkflowAsk,
    #[serde(rename = "plan")]
    WorkflowPlan,
    #[serde(rename = "implement")]
    WorkflowImplement,
    #[serde(rename = "review")]
    WorkflowReview,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum StepMode {
    ReadOnly,
    Mutating,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PermissionPosture {
    ReadOnly,
    WorkspaceWrite,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum StepArtifactFormat {
    #[default]
    Json,
    Markdown,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum StepAutomationMode {
    Manual,
    #[default]
    #[serde(rename = "auto")]
    Automatic,
}

#[cfg(test)]
impl StepAutomationMode {
    pub(crate) fn id(self) -> &'static str {
        match self {
            Self::Manual => "manual",
            Self::Automatic => "auto",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TaskAutomationMode {
    #[default]
    Default,
    Manual,
    #[serde(rename = "auto")]
    Automatic,
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn enum_wire_values_cover_workflow_type_contracts() {
        assert_eq!(
            serde_json::to_value(StepAutomationMode::Manual).unwrap(),
            json!("manual")
        );
        assert_eq!(
            serde_json::to_value(StepAutomationMode::Automatic).unwrap(),
            json!("auto")
        );
        assert_eq!(
            serde_json::to_value(TaskAutomationMode::Default).unwrap(),
            json!("default")
        );
        assert_eq!(
            serde_json::to_value(TaskAutomationMode::Manual).unwrap(),
            json!("manual")
        );
        assert_eq!(
            serde_json::to_value(TaskAutomationMode::Automatic).unwrap(),
            json!("auto")
        );
        assert_eq!(
            serde_json::to_value(StepArtifactFormat::Json).unwrap(),
            json!("json")
        );
        assert_eq!(
            serde_json::to_value(StepArtifactFormat::Markdown).unwrap(),
            json!("markdown")
        );
        assert_eq!(
            serde_json::to_value(StepMode::ReadOnly).unwrap(),
            json!("read_only")
        );
        assert_eq!(
            serde_json::to_value(StepMode::Mutating).unwrap(),
            json!("mutating")
        );
        assert_eq!(
            serde_json::from_value::<StepAutomationMode>(json!("auto")).unwrap(),
            StepAutomationMode::Automatic
        );
        assert_eq!(
            serde_json::from_value::<TaskAutomationMode>(json!("default")).unwrap(),
            TaskAutomationMode::Default
        );
        assert_eq!(
            serde_json::from_value::<TaskAutomationMode>(json!("auto")).unwrap(),
            TaskAutomationMode::Automatic
        );
        assert!(serde_json::from_value::<TaskAutomationMode>(json!("automatic")).is_err());
        assert_eq!(
            serde_json::from_value::<StepArtifactFormat>(json!("markdown")).unwrap(),
            StepArtifactFormat::Markdown
        );
        assert_eq!(
            serde_json::from_value::<StepMode>(json!("mutating")).unwrap(),
            StepMode::Mutating
        );
    }

    #[test]
    fn harness_role_serde_uses_current_wire_ids() {
        assert_eq!(
            serde_json::to_value(HarnessRole::LegacyTriage).unwrap(),
            json!("triage")
        );
        assert_eq!(
            serde_json::to_value(HarnessRole::ConflictResolution).unwrap(),
            json!("git_conflict_resolution")
        );
        assert_eq!(
            serde_json::to_value(HarnessRole::WorkflowAsk).unwrap(),
            json!("ask")
        );
        assert_eq!(
            serde_json::to_value(HarnessRole::WorkflowPlan).unwrap(),
            json!("plan")
        );
        assert_eq!(
            serde_json::to_value(HarnessRole::WorkflowImplement).unwrap(),
            json!("implement")
        );
        assert_eq!(
            serde_json::to_value(HarnessRole::WorkflowReview).unwrap(),
            json!("review")
        );
        assert!(serde_json::from_value::<HarnessRole>(json!("fast_planning")).is_err());
        assert!(serde_json::from_value::<HarnessRole>(json!("workflow_plan")).is_err());
        assert_eq!(
            serde_json::from_value::<HarnessRole>(json!("ask")).unwrap(),
            HarnessRole::WorkflowAsk
        );
    }

    #[test]
    fn open_code_harness_kind_keeps_opencode_wire_value() {
        assert_eq!(
            serde_json::to_string(&HarnessKind::OpenCode).unwrap(),
            r#""opencode""#
        );
        assert_eq!(
            serde_json::from_str::<HarnessKind>(r#""opencode""#).unwrap(),
            HarnessKind::OpenCode
        );
        assert_eq!(HarnessKind::OpenCode.display_name(), "OpenCode");
        assert_eq!(HarnessKind::OpenCode.harness_id(), "opencode");
    }

    #[test]
    fn antigravity_harness_kind_uses_canonical_id_and_agy_alias() {
        assert_eq!(
            serde_json::to_string(&HarnessKind::Antigravity).unwrap(),
            r#""antigravity""#
        );
        assert_eq!(
            serde_json::from_str::<HarnessKind>(r#""agy""#).unwrap(),
            HarnessKind::Antigravity
        );
        assert_eq!(HarnessKind::Antigravity.display_name(), "Antigravity");
        assert_eq!(HarnessKind::Antigravity.harness_id(), "antigravity");
        assert_eq!(HarnessKind::Antigravity.command_name(), "agy");
    }

    #[test]
    fn harness_kind_boundary_methods_cover_real_harnesses() {
        assert_eq!(
            HarnessKind::REAL_HARNESSES
                .iter()
                .map(|harness| harness.harness_id())
                .collect::<Vec<_>>(),
            ["codex", "claude", "antigravity", "opencode"]
        );

        for (kind, harness_id, command_name, display_name) in [
            (HarnessKind::Codex, "codex", "codex", "Codex"),
            (HarnessKind::Claude, "claude", "claude", "Claude"),
            (
                HarnessKind::Antigravity,
                "antigravity",
                "agy",
                "Antigravity",
            ),
            (HarnessKind::OpenCode, "opencode", "opencode", "OpenCode"),
        ] {
            assert_eq!(kind.harness_id(), harness_id);
            assert_eq!(kind.command_name(), command_name);
            assert_eq!(kind.display_name(), display_name);
            assert_eq!(kind.real_kind(), kind);
            assert_eq!(HarnessKind::from_harness_id(harness_id), Some(kind));
        }

        assert_eq!(
            HarnessKind::from_harness_id("agy"),
            Some(HarnessKind::Antigravity)
        );
        assert_eq!(HarnessKind::from_harness_id("fake-codex"), None);
    }

    #[test]
    fn harness_kind_boundary_methods_cover_fake_harnesses() {
        for (kind, harness_id, command_name, display_name, real_kind, wire_value) in [
            (
                HarnessKind::FakeCodex,
                "fake-codex",
                "codex",
                "fake-codex",
                HarnessKind::Codex,
                "fake_codex",
            ),
            (
                HarnessKind::FakeClaude,
                "fake-claude",
                "claude",
                "fake-claude",
                HarnessKind::Claude,
                "fake_claude",
            ),
            (
                HarnessKind::FakeAntigravity,
                "fake-antigravity",
                "agy",
                "fake-antigravity",
                HarnessKind::Antigravity,
                "fake_antigravity",
            ),
            (
                HarnessKind::FakeOpenCode,
                "fake-opencode",
                "opencode",
                "fake-opencode",
                HarnessKind::OpenCode,
                "fake_opencode",
            ),
        ] {
            assert_eq!(kind.harness_id(), harness_id);
            assert_eq!(kind.command_name(), command_name);
            assert_eq!(kind.display_name(), display_name);
            assert_eq!(kind.real_kind(), real_kind);
            assert_eq!(serde_json::to_value(kind).unwrap(), json!(wire_value));
            assert_eq!(
                serde_json::from_value::<HarnessKind>(json!(wire_value)).unwrap(),
                kind
            );
            assert_eq!(HarnessKind::from_harness_id(harness_id), None);
        }
    }
}
