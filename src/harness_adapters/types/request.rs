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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalPolicy {
    AskUser,
    Auto,
    FullAccess,
}

impl ApprovalPolicy {
    pub fn config_value(self) -> &'static str {
        match self {
            Self::AskUser => "ask_user",
            Self::Auto => "auto",
            Self::FullAccess => "full_access",
        }
    }

    pub fn display_label(self) -> &'static str {
        match self {
            Self::AskUser => "Ask the User",
            Self::Auto => "Auto",
            Self::FullAccess => "Full Access",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CodexServiceTier {
    Standard,
    Fast,
}

impl CodexServiceTier {
    pub fn display_label(self) -> &'static str {
        match self {
            Self::Standard => "Standard",
            Self::Fast => "Fast",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CodexServiceTierOverride {
    CodexDefault,
    Standard,
    Fast,
}

impl CodexServiceTierOverride {
    pub fn display_label(self) -> &'static str {
        match self {
            Self::CodexDefault => "Codex default",
            Self::Standard => "Standard",
            Self::Fast => "Fast",
        }
    }

    pub fn requested_label(self) -> &'static str {
        match self {
            Self::CodexDefault => "codex-default",
            Self::Standard => "standard",
            Self::Fast => "fast",
        }
    }

    pub fn profile_tier(self) -> Option<CodexServiceTier> {
        match self {
            Self::CodexDefault => None,
            Self::Standard => Some(CodexServiceTier::Standard),
            Self::Fast => Some(CodexServiceTier::Fast),
        }
    }
}

impl From<CodexServiceTier> for CodexServiceTierOverride {
    fn from(value: CodexServiceTier) -> Self {
        match value {
            CodexServiceTier::Standard => Self::Standard,
            CodexServiceTier::Fast => Self::Fast,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HarnessOptions {
    pub model: Option<String>,
    pub effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codex_service_tier: Option<CodexServiceTierOverride>,
    pub codex_sandbox: Option<CodexSandboxMode>,
    pub approval_policy: Option<ApprovalPolicy>,
}

impl HarnessOptions {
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
        self.approval_policy.unwrap_or(ApprovalPolicy::AskUser)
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
            "high"
        );
        assert_eq!(options.codex_approval_policy(), ApprovalPolicy::AskUser);
        assert!(!options.full_access_requested());

        let mut request = codex_request(options, PermissionPosture::WorkspaceWrite);
        assert_eq!(request.codex_effort(), DEFAULT_REASONING_EFFORT);
        request.harness_role = Some(HarnessRole::WorkflowReview);
        assert_eq!(request.codex_effort(), "xhigh");
        assert_eq!(request.codex_approval_policy(), ApprovalPolicy::AskUser);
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
