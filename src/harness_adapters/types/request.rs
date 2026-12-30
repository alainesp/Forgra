use std::time::Duration;

use camino::Utf8PathBuf;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::HarnessExecution;
use crate::harness_catalog::DEFAULT_REASONING_EFFORT;
use crate::harness_config::codex_default_effort_for_role;
use crate::skills::PinnedSkillSource;
use crate::workflows::types::{
    HarnessImageAttachment, HarnessKind, HarnessRole, PermissionPosture, StepArtifactFormat,
    StepMode,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CodexSandboxMode {
    ReadOnly,
    WorkspaceWrite,
    DangerFullAccess,
}

impl CodexSandboxMode {
    pub fn cli_value(self) -> &'static str {
        match self {
            Self::ReadOnly => "read-only",
            Self::WorkspaceWrite => "workspace-write",
            Self::DangerFullAccess => "danger-full-access",
        }
    }

    pub fn from_permission(permission: PermissionPosture) -> Self {
        match permission {
            PermissionPosture::ReadOnly => Self::ReadOnly,
            PermissionPosture::WorkspaceWrite => Self::WorkspaceWrite,
        }
    }
}

/// The persisted approval choice. Only `auto` and `full_access` are ever
/// written. Legacy `ask_user` and `provider_auto` values deserialize as
/// [`ApprovalPolicy::Auto`] at this shared boundary so every surface
/// (role profiles, workflow overrides, chat selections, task options,
/// resume/rework records, portable defaults) reads them as Auto without
/// rewriting stored files.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApprovalPolicy {
    Auto,
    FullAccess,
}

impl ApprovalPolicy {
    pub const ALL: [Self; 2] = [Self::Auto, Self::FullAccess];

    pub fn config_value(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::FullAccess => "full_access",
        }
    }

    pub fn display_label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::FullAccess => "Full Access",
        }
    }

    /// Parse a stored or portable approval value, mapping legacy
    /// `ask_user`/`provider_auto` identifiers to Auto.
    pub fn from_config_value(value: &str) -> Option<Self> {
        match value {
            "auto" | "ask_user" | "provider_auto" => Some(Self::Auto),
            "full_access" => Some(Self::FullAccess),
            _ => None,
        }
    }
}

impl Serialize for ApprovalPolicy {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.config_value())
    }
}

impl<'de> Deserialize<'de> for ApprovalPolicy {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = String::deserialize(deserializer)?;
        Self::from_config_value(&value).ok_or_else(|| {
            serde::de::Error::unknown_variant(
                &value,
                &["auto", "full_access", "ask_user", "provider_auto"],
            )
        })
    }
}

/// The resolved execution behavior for one launch or turn. This is
/// diagnostic state recorded with the run; it is never written back as the
/// requested [`ApprovalPolicy`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EffectiveApproval {
    /// Forgra's local Auto checks decide each request; undecided requests
    /// still ask the user once.
    LocalAuto,
    /// The provider's native Auto reviews eligible requests.
    ProviderAuto,
    FullAccess,
}

impl EffectiveApproval {
    pub fn display_label(self) -> &'static str {
        match self {
            Self::LocalAuto | Self::ProviderAuto => "Auto",
            Self::FullAccess => "Full Access",
        }
    }

    pub fn config_value(self) -> &'static str {
        match self {
            Self::LocalAuto => "auto",
            Self::ProviderAuto => "provider_auto",
            Self::FullAccess => "full_access",
        }
    }

    pub fn to_policy(self) -> ApprovalPolicy {
        match self {
            Self::LocalAuto | Self::ProviderAuto => ApprovalPolicy::Auto,
            Self::FullAccess => ApprovalPolicy::FullAccess,
        }
    }

    /// Behavior implied by a bare persisted choice with no provider
    /// context: Auto is local until a provider-aware resolution runs.
    pub fn from_policy(policy: ApprovalPolicy) -> Self {
        match policy {
            ApprovalPolicy::Auto => Self::LocalAuto,
            ApprovalPolicy::FullAccess => Self::FullAccess,
        }
    }

    pub fn is_local_auto(self) -> bool {
        self == Self::LocalAuto
    }

    pub fn is_provider_auto(self) -> bool {
        self == Self::ProviderAuto
    }

    pub fn is_full_access(self) -> bool {
        self == Self::FullAccess
    }

    pub(crate) fn reviewer(self) -> &'static str {
        if self.is_provider_auto() {
            "auto_review"
        } else {
            "user"
        }
    }
}

impl Serialize for EffectiveApproval {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.config_value())
    }
}

impl<'de> Deserialize<'de> for EffectiveApproval {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = String::deserialize(deserializer)?;
        match value.as_str() {
            // Recorded before the two-mode model: Ask decisions are now
            // carried by local Auto's one-time question.
            "auto" | "ask_user" => Ok(Self::LocalAuto),
            "local_auto" => Ok(Self::LocalAuto),
            "provider_auto" => Ok(Self::ProviderAuto),
            "full_access" => Ok(Self::FullAccess),
            _ => Err(serde::de::Error::unknown_variant(
                &value,
                &[
                    "auto",
                    "provider_auto",
                    "full_access",
                    "ask_user",
                    "local_auto",
                ],
            )),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CodexServiceTier {
    #[default]
    #[serde(alias = "codex-default")]
    Standard,
    Fast,
    UltraFast,
}

pub type CodexServiceTierOverride = CodexServiceTier;

impl CodexServiceTier {
    pub const ALL: [Self; 3] = [Self::Standard, Self::Fast, Self::UltraFast];

    pub fn display_label(self) -> &'static str {
        match self {
            Self::Standard => "Standard",
            Self::Fast => "Fast",
            Self::UltraFast => "UltraFast",
        }
    }

    pub fn requested_label(self) -> &'static str {
        match self {
            Self::Standard => "standard",
            Self::Fast => "fast",
            Self::UltraFast => "ultrafast",
        }
    }

    pub fn wire_value(self) -> serde_json::Value {
        match self {
            Self::Standard => serde_json::Value::Null,
            Self::Fast | Self::UltraFast => serde_json::Value::from(self.requested_label()),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HarnessOptions {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opencode_agent: Option<String>,
    pub model: Option<String>,
    pub effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codex_service_tier: Option<CodexServiceTierOverride>,
    pub codex_sandbox: Option<CodexSandboxMode>,
    pub approval_policy: Option<ApprovalPolicy>,
}

impl HarnessOptions {
    pub fn codex_speed(&self) -> CodexServiceTier {
        self.codex_service_tier.unwrap_or_default()
    }

    pub fn codex_effort(&self) -> &str {
        self.effort.as_deref().unwrap_or(DEFAULT_REASONING_EFFORT)
    }

    pub fn codex_effort_for_role(&self, role: Option<HarnessRole>) -> &str {
        self.effort.as_deref().unwrap_or_else(|| {
            role.map(codex_default_effort_for_role)
                .unwrap_or(DEFAULT_REASONING_EFFORT)
        })
    }

    pub fn codex_approval_policy(&self) -> ApprovalPolicy {
        self.approval_policy.unwrap_or(ApprovalPolicy::Auto)
    }

    /// The saved approval choice; resolution to provider-native or local
    /// behavior happens separately at execution time.
    pub fn requested_approval(&self) -> ApprovalPolicy {
        self.codex_approval_policy()
    }

    pub fn full_access_requested(&self) -> bool {
        self.codex_approval_policy() == ApprovalPolicy::FullAccess
    }

    pub fn effective_codex_sandbox(&self, default: CodexSandboxMode) -> CodexSandboxMode {
        if self.full_access_requested() {
            CodexSandboxMode::DangerFullAccess
        } else {
            self.codex_sandbox.unwrap_or(default)
        }
    }

    pub fn force_codex_read_only_without_full_access(&mut self) {
        self.codex_sandbox = Some(CodexSandboxMode::ReadOnly);
        if self.full_access_requested() {
            self.approval_policy = Some(ApprovalPolicy::Auto);
        }
    }
}

#[derive(Debug, Clone)]
pub struct HarnessRequest {
    pub harness: HarnessKind,
    pub harness_role: Option<HarnessRole>,
    pub step_id: String,
    pub skill: Option<String>,
    pub skill_source: Option<PinnedSkillSource>,
    pub prompt: String,
    pub image_attachments: Vec<HarnessImageAttachment>,
    pub cwd: Utf8PathBuf,
    pub output_schema: Value,
    pub output_format: StepArtifactFormat,
    /// Wall-clock harness deadline. `Duration::ZERO` disables the wall-clock
    /// deadline while preserving cancellation and idle recovery behavior.
    pub timeout: Duration,
    pub mode: StepMode,
    pub permission: PermissionPosture,
    pub options: HarnessOptions,
    pub execution: HarnessExecution,
}

impl HarnessRequest {
    pub fn codex_effort(&self) -> &str {
        self.options.codex_effort_for_role(self.harness_role)
    }

    pub fn codex_approval_policy(&self) -> ApprovalPolicy {
        self.options.codex_approval_policy()
    }

    pub fn codex_sandbox_mode(&self) -> CodexSandboxMode {
        self.options
            .effective_codex_sandbox(CodexSandboxMode::from_permission(self.permission))
    }

    pub fn codex_sandbox_cli_value(&self) -> &'static str {
        self.codex_sandbox_mode().cli_value()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn codex_request(options: HarnessOptions, permission: PermissionPosture) -> HarnessRequest {
        HarnessRequest {
            harness: HarnessKind::Codex,
            harness_role: None,
            step_id: "step".to_owned(),
            skill: None,
            skill_source: None,
            prompt: "prompt".to_owned(),
            image_attachments: Vec::new(),
            cwd: Utf8PathBuf::from("."),
            output_schema: Value::Null,
            output_format: StepArtifactFormat::Json,
            timeout: Duration::ZERO,
            mode: StepMode::ReadOnly,
            permission,
            options,
            execution: HarnessExecution::default(),
        }
    }

    #[test]
    fn codex_effort_and_approval_use_defaults() {
        let options = HarnessOptions::default();

        assert_eq!(options.codex_effort(), DEFAULT_REASONING_EFFORT);
        assert_eq!(
            options.codex_effort_for_role(Some(HarnessRole::WorkflowAsk)),
            "xhigh"
        );
        assert_eq!(
            options.codex_effort_for_role(Some(HarnessRole::WorkflowPlan)),
            "xhigh"
        );
        assert_eq!(
            options.codex_effort_for_role(Some(HarnessRole::WorkflowImplement)),
            "medium"
        );
        assert_eq!(options.codex_approval_policy(), ApprovalPolicy::Auto);
        assert!(!options.full_access_requested());

        let mut request = codex_request(options, PermissionPosture::WorkspaceWrite);
        assert_eq!(request.codex_effort(), DEFAULT_REASONING_EFFORT);
        request.harness_role = Some(HarnessRole::WorkflowReview);
        assert_eq!(request.codex_effort(), "high");
        assert_eq!(request.codex_approval_policy(), ApprovalPolicy::Auto);
    }

    #[test]
    fn codex_full_access_overrides_sandbox() {
        let options = HarnessOptions {
            codex_sandbox: Some(CodexSandboxMode::ReadOnly),
            approval_policy: Some(ApprovalPolicy::FullAccess),
            ..HarnessOptions::default()
        };

        assert_eq!(
            options.effective_codex_sandbox(CodexSandboxMode::WorkspaceWrite),
            CodexSandboxMode::DangerFullAccess
        );

        let request = codex_request(options, PermissionPosture::ReadOnly);
        assert_eq!(
            request.codex_sandbox_mode(),
            CodexSandboxMode::DangerFullAccess
        );
        assert_eq!(request.codex_sandbox_cli_value(), "danger-full-access");
    }

    #[test]
    fn codex_sandbox_falls_back_to_request_permission() {
        let read_only = codex_request(HarnessOptions::default(), PermissionPosture::ReadOnly);
        assert_eq!(read_only.codex_sandbox_mode(), CodexSandboxMode::ReadOnly);

        let workspace_write =
            codex_request(HarnessOptions::default(), PermissionPosture::WorkspaceWrite);
        assert_eq!(
            workspace_write.codex_sandbox_mode(),
            CodexSandboxMode::WorkspaceWrite
        );
    }

    #[test]
    fn codex_read_only_coercion_downgrades_full_access() {
        let mut options = HarnessOptions {
            codex_sandbox: Some(CodexSandboxMode::DangerFullAccess),
            approval_policy: Some(ApprovalPolicy::FullAccess),
            ..HarnessOptions::default()
        };

        options.force_codex_read_only_without_full_access();

        assert_eq!(options.codex_sandbox, Some(CodexSandboxMode::ReadOnly));
        assert_eq!(options.approval_policy, Some(ApprovalPolicy::Auto));
        assert!(!options.full_access_requested());
    }
}
