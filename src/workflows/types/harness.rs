use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
#[serde(deny_unknown_fields)]
pub enum HarnessKind {
    #[default]
    Codex,
    #[serde(alias = "agy")]
    Antigravity,
    #[serde(rename = "opencode")]
    OpenCode,
    Muse,
    Claude,
    Copilot,
    FakeCodex,
    #[serde(rename = "fake_antigravity")]
    FakeAntigravity,
    #[serde(rename = "fake_opencode")]
    FakeOpenCode,
    FakeMuse,
    FakeCopilot,
}

impl HarnessKind {
    pub const REAL_HARNESSES: &'static [Self] = &[
        Self::Codex,
        Self::Antigravity,
        Self::OpenCode,
        Self::Muse,
        Self::Claude,
        Self::Copilot,
    ];

    pub fn from_harness_id(id: &str) -> Option<Self> {
        match id {
            "codex" => Some(Self::Codex),
            "antigravity" | "agy" => Some(Self::Antigravity),
            "opencode" => Some(Self::OpenCode),
            "copilot" => Some(Self::Copilot),
            "muse" => Some(Self::Muse),
            "claude" => Some(Self::Claude),
            _ => None,
        }
    }

    pub fn harness_id(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::Antigravity => "antigravity",
            Self::OpenCode => "opencode",
            Self::Copilot => "copilot",
            Self::Muse => "muse",
            Self::FakeCodex => "fake-codex",
            Self::FakeAntigravity => "fake-antigravity",
            Self::FakeOpenCode => "fake-opencode",
            Self::FakeCopilot => "fake-copilot",
            Self::FakeMuse => "fake-muse",
        }
    }

    pub fn command_name(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex | Self::FakeCodex => "codex",
            Self::Antigravity | Self::FakeAntigravity => "agy",
            Self::OpenCode | Self::FakeOpenCode => "opencode",
            Self::Copilot | Self::FakeCopilot => "copilot",
            Self::Muse | Self::FakeMuse => "muse",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Codex => "Codex",
            Self::Antigravity => "Antigravity",
            Self::OpenCode => "OpenCode",
            Self::Copilot => "Copilot",
            Self::Muse => "Muse",
            Self::Claude => "Claude Code",
            Self::FakeCodex => "fake-codex",
            Self::FakeAntigravity => "fake-antigravity",
            Self::FakeOpenCode => "fake-opencode",
            Self::FakeCopilot => "fake-copilot",
            Self::FakeMuse => "fake-muse",
        }
    }

    pub fn real_kind(self) -> Self {
        match self {
            Self::Claude => self,
            Self::Codex | Self::FakeCodex => Self::Codex,
            Self::Antigravity | Self::FakeAntigravity => Self::Antigravity,
            Self::OpenCode | Self::FakeOpenCode => Self::OpenCode,
            Self::Copilot | Self::FakeCopilot => Self::Copilot,
            Self::Muse | Self::FakeMuse => Self::Muse,
        }
    }

    pub(crate) fn uses_provider_defaults(self) -> bool {
        self.real_kind() != Self::Codex
    }

    pub fn is_acp(self) -> bool {
        matches!(
            self.real_kind(),
            Self::Antigravity | Self::OpenCode | Self::Claude | Self::Copilot
        )
    }

    pub(crate) fn requires_acp_marker(self) -> bool {
        matches!(self.real_kind(), Self::OpenCode | Self::Copilot)
    }
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
#[serde(deny_unknown_fields)]
pub enum HarnessRole {
    Git,
    #[serde(rename = "git_conflict_resolution")]
    ConflictResolution,
    #[serde(rename = "ask")]
    WorkflowAsk,
    Explain,
    UiPreview,
    #[serde(rename = "plan")]
    WorkflowPlan,
    Classification,
    Labeling,
    #[serde(rename = "implement")]
    WorkflowImplement,
    #[serde(rename = "review")]
    WorkflowReview,
    #[serde(rename = "implement_xhigh")]
    ImplementXHigh,
    Replan,
    Refactor,
    ImplementHigh,
    ImplementMedium,
    ImplementLow,
    #[serde(rename = "review_xhigh")]
    ReviewXHigh,
    ReviewHigh,
    ReviewMedium,
    ReviewLow,

    Fast,
}

impl HarnessRole {
    pub(crate) fn is_review(self) -> bool {
        matches!(
            self,
            Self::WorkflowReview
                | Self::ReviewLow
                | Self::ReviewMedium
                | Self::ReviewHigh
                | Self::ReviewXHigh
        )
    }

    pub(crate) fn read_only_role(self) -> bool {
        matches!(self, Self::Classification | Self::Labeling)
    }

    pub(crate) fn manual_profile(self) -> Self {
        match self {
            Self::WorkflowImplement => Self::ImplementMedium,
            Self::WorkflowReview => Self::ReviewHigh,
            _ => self,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[serde(deny_unknown_fields)]
pub enum StepMode {
    ReadOnly,
    Mutating,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[serde(deny_unknown_fields)]
pub enum PermissionPosture {
    ReadOnly,
    WorkspaceWrite,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[serde(deny_unknown_fields)]
pub enum StepArtifactFormat {
    #[default]
    Json,
    Markdown,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[serde(deny_unknown_fields)]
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
#[serde(deny_unknown_fields)]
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
        assert_eq!(
            serde_json::to_value(HarnessRole::UiPreview).unwrap(),
            json!("ui_preview")
        );
        assert_eq!(
            serde_json::from_value::<HarnessRole>(json!("ui_preview")).unwrap(),
            HarnessRole::UiPreview
        );
        assert!(!HarnessRole::Explain.read_only_role());
        assert!(!HarnessRole::Explain.is_review());
        assert_eq!(HarnessRole::Explain.manual_profile(), HarnessRole::Explain);
        assert!(HarnessRole::Classification.read_only_role());
        assert!(!HarnessRole::UiPreview.read_only_role());
        assert!(!HarnessRole::UiPreview.is_review());
        assert_eq!(
            HarnessRole::UiPreview.manual_profile(),
            HarnessRole::UiPreview
        );
        assert_eq!(
            serde_json::to_value(HarnessRole::Labeling).unwrap(),
            json!("labeling")
        );
        assert_eq!(
            serde_json::from_value::<HarnessRole>(json!("labeling")).unwrap(),
            HarnessRole::Labeling
        );
        assert!(HarnessRole::Labeling.read_only_role());
        assert!(!HarnessRole::Labeling.is_review());
        assert_eq!(
            HarnessRole::Labeling.manual_profile(),
            HarnessRole::Labeling
        );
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
            [
                "codex",
                "antigravity",
                "opencode",
                "muse",
                "claude",
                "copilot"
            ]
        );

        for (kind, harness_id, command_name, display_name) in [
            (HarnessKind::Codex, "codex", "codex", "Codex"),
            (
                HarnessKind::Antigravity,
                "antigravity",
                "agy",
                "Antigravity",
            ),
            (HarnessKind::OpenCode, "opencode", "opencode", "OpenCode"),
            (HarnessKind::Copilot, "copilot", "copilot", "Copilot"),
            (HarnessKind::Muse, "muse", "muse", "Muse"),
            (HarnessKind::Claude, "claude", "claude", "Claude Code"),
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
    fn harness_kind_derived_order_is_canonical() {
        let mut real = HarnessKind::REAL_HARNESSES.to_vec();
        real.sort();
        assert_eq!(real, HarnessKind::REAL_HARNESSES);
        assert!(HarnessKind::Codex < HarnessKind::Antigravity);
        assert!(HarnessKind::Antigravity < HarnessKind::OpenCode);
        assert!(HarnessKind::OpenCode < HarnessKind::Muse);
        assert!(HarnessKind::Muse < HarnessKind::Claude);
        assert!(HarnessKind::Claude < HarnessKind::Copilot);
        assert!(HarnessKind::Copilot < HarnessKind::FakeCodex);
        assert!(HarnessKind::FakeCodex < HarnessKind::FakeAntigravity);
        assert!(HarnessKind::FakeAntigravity < HarnessKind::FakeOpenCode);
        assert!(HarnessKind::FakeOpenCode < HarnessKind::FakeMuse);
        assert!(HarnessKind::FakeMuse < HarnessKind::FakeCopilot);
        // Wire values remain stable despite declaration reordering.
        for (kind, wire) in [
            (HarnessKind::Copilot, "copilot"),
            (HarnessKind::Muse, "muse"),
            (HarnessKind::Claude, "claude"),
            (HarnessKind::FakeCopilot, "fake_copilot"),
            (HarnessKind::FakeMuse, "fake_muse"),
        ] {
            assert_eq!(serde_json::to_value(kind).unwrap(), json!(wire));
            assert_eq!(
                serde_json::from_value::<HarnessKind>(json!(wire)).unwrap(),
                kind
            );
        }
    }

    #[test]
    fn opencode_harness_kind_uses_public_wire_values() {
        assert_eq!(
            serde_json::to_string(&HarnessKind::OpenCode).unwrap(),
            r#""opencode""#
        );
        assert_eq!(
            serde_json::from_str::<HarnessKind>(r#""opencode""#).unwrap(),
            HarnessKind::OpenCode
        );
        assert_eq!(
            HarnessKind::from_harness_id("opencode"),
            Some(HarnessKind::OpenCode)
        );
    }

    #[test]
    fn removed_harness_ids_are_absent_from_selectors_and_schema() {
        let schema = serde_json::to_value(schemars::schema_for!(HarnessKind)).unwrap();
        let variants = schema["enum"].as_array().unwrap();
        for id in ["fake_claude", "fake-claude"] {
            assert_eq!(HarnessKind::from_harness_id(id), None);
            assert!(serde_json::from_value::<HarnessKind>(json!(id)).is_err());
            assert!(!variants.contains(&json!(id)));
        }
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
                HarnessKind::FakeAntigravity,
                "fake-antigravity",
                "agy",
                "fake-antigravity",
                HarnessKind::Antigravity,
                "fake_antigravity",
            ),
            (
                HarnessKind::FakeMuse,
                "fake-muse",
                "muse",
                "fake-muse",
                HarnessKind::Muse,
                "fake_muse",
            ),
            (
                HarnessKind::FakeCopilot,
                "fake-copilot",
                "copilot",
                "fake-copilot",
                HarnessKind::Copilot,
                "fake_copilot",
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
