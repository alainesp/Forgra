use crate::{
    harness_adapters::{ApprovalPolicy, CodexSandboxMode, EffectiveApproval, HarnessRequest},
    workflows::types::{HarnessKind, HarnessRole, PermissionPosture, StepMode},
};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

pub(crate) const SHELL_WARNING: &str = "Shell commands run as the local user, can access files outside the worktree and use the network.";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Policy {
    pub write: bool,
    pub shell: bool,
    #[serde(default)]
    pub trusted: bool,
    #[serde(default)]
    pub unsandboxed: bool,
    pub mode: String,
    pub requested: Option<ApprovalPolicy>,
}

impl Policy {
    // Legacy AskUser/provider_auto selections now read as Auto and may resolve
    // to either local or provider-native Auto. Treat those two modes as
    // compatible for the same Auto request; allowAll remains exact.
    pub(crate) fn same_mode(&self, current: &Self) -> bool {
        self.mode == current.mode
            || (self.requested.unwrap_or(ApprovalPolicy::Auto) == ApprovalPolicy::Auto
                && current.requested.unwrap_or(ApprovalPolicy::Auto) == ApprovalPolicy::Auto
                && matches!(
                    (self.mode.as_str(), current.mode.as_str()),
                    (
                        "onRequest" | "promptUnmatched",
                        "onRequest" | "promptUnmatched"
                    )
                ))
    }

    pub(crate) fn compatible_with(&self, current: &Self) -> bool {
        self.write == current.write && self.shell == current.shell && self.same_mode(current)
    }

    pub(crate) fn resolve(req: &HarnessRequest, chat: bool) -> Result<Self> {
        use HarnessRole::*;
        let ws = &req.execution.workspace;
        let review = matches!(
            req.harness_role,
            Some(WorkflowReview | ReviewXHigh | ReviewHigh | ReviewMedium | ReviewLow)
        ) && (chat || req.step_id == "review")
            && !ws.explanation
            && !ws.diagnostic;
        let write = req.mode == StepMode::Mutating
            && req.permission == PermissionPosture::WorkspaceWrite
            && !ws.diagnostic
            && (!ws.explanation || ws.verified_implementation)
            && matches!(
                req.harness_role,
                Some(
                    WorkflowImplement
                        | ImplementLow
                        | ImplementMedium
                        | ImplementHigh
                        | ImplementXHigh
                        | ConflictResolution
                        | Refactor
                        | UiPreview
                        | Explain
                )
            );
        let requested = req.options.approval_policy;
        // Interactive Plan and Review keep direct writes disabled, while a
        // Full Access request enables the shell-only posture.
        let interactive_full = chat
            && !write
            && matches!(req.harness_role, Some(WorkflowPlan | WorkflowReview))
            && requested == Some(ApprovalPolicy::FullAccess)
            && !ws.explanation
            && !ws.diagnostic;
        let mut policy = Self {
            write,
            shell: write || review || interactive_full,
            trusted: write,
            unsandboxed: true,
            mode: "promptUnmatched".into(),
            requested,
        };
        if interactive_full {
            policy.mode = "allowAll".into();
        }
        if !policy.shell {
            return Ok(policy);
        }
        if write {
            // Auto uses provider-native approval only in a verified writable
            // worktree or a normal writable Default chat.
            let native_auto = ws.verified_implementation || chat;
            policy.mode = match requested {
                Some(ApprovalPolicy::FullAccess) => "allowAll",
                _ if native_auto => "onRequest",
                _ => "promptUnmatched",
            }
            .into();
        }
        ensure!(
            req.harness.real_kind() == HarnessKind::Muse,
            "Expected Muse harness"
        );
        ensure!(
            req.options.opencode_agent.is_none()
                && req.options.codex_service_tier.is_none()
                && req.options.codex_sandbox.is_none(),
            "Remove incompatible provider options from the Muse request"
        );
        Ok(policy)
    }

    pub(crate) fn audit(&self) -> crate::harness_adapters::approval::Resolution {
        let requested = self.requested.unwrap_or(ApprovalPolicy::Auto);
        let effective = match requested {
            ApprovalPolicy::FullAccess if self.mode == "allowAll" => EffectiveApproval::FullAccess,
            ApprovalPolicy::Auto if self.mode == "onRequest" => EffectiveApproval::ProviderAuto,
            _ => EffectiveApproval::LocalAuto,
        };
        crate::harness_adapters::approval::Resolution {
            requested,
            effective,
            provider_setting: self.mode.clone(),
            // The generic field describes direct file access. The provider
            // detail records MSP host isolation and shell eligibility separately.
            sandbox: if self.write {
                CodexSandboxMode::WorkspaceWrite
            } else {
                CodexSandboxMode::ReadOnly
            },
            provider_sandbox: Some(format!(
                "Muse OS sandbox{}, writes {}, shell {}, workspace trust {}",
                if self.unsandboxed { " disabled" } else { "" },
                self.write,
                self.shell,
                self.trusted
            )),
            review_blocked: false,
            reason: if self.shell && self.unsandboxed {
                Some(SHELL_WARNING.into())
            } else {
                None
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn policy(shell: bool, unsandboxed: bool) -> Policy {
        Policy {
            write: false,
            shell,
            trusted: false,
            unsandboxed,
            mode: "onRequest".into(),
            requested: None,
        }
    }

    #[test]
    fn legacy_auto_mode_drift_remains_resumable() {
        let legacy_local = Policy {
            write: true,
            shell: true,
            trusted: true,
            unsandboxed: true,
            mode: "promptUnmatched".into(),
            requested: Some(ApprovalPolicy::Auto),
        };
        let native = Policy {
            mode: "onRequest".into(),
            ..legacy_local.clone()
        };
        assert!(legacy_local.compatible_with(&native));
        let full = Policy {
            requested: Some(ApprovalPolicy::FullAccess),
            mode: "allowAll".into(),
            ..legacy_local.clone()
        };
        let restricted = Policy {
            requested: Some(ApprovalPolicy::FullAccess),
            mode: "promptUnmatched".into(),
            ..legacy_local.clone()
        };
        assert!(!full.compatible_with(&restricted));
    }

    #[test]
    fn audit_reason_only_for_unsandboxed_shell() {
        let reason = policy(true, true).audit().reason;
        assert_eq!(reason.as_deref(), Some(SHELL_WARNING));
        assert_eq!(policy(true, false).audit().reason, None);
        assert_eq!(policy(false, true).audit().reason, None);
        assert_eq!(policy(false, false).audit().reason, None);
    }

    #[test]
    fn labeling_policy_disables_write_and_shell() {
        let req = HarnessRequest {
            harness: HarnessKind::Muse,
            harness_role: Some(HarnessRole::Labeling),
            step_id: crate::harness_adapters::PLAN_LABELING_INVOCATION.into(),
            skill: None,
            skill_source: None,
            prompt: "label".into(),
            image_attachments: Vec::new(),
            cwd: camino::Utf8PathBuf::from("."),
            output_schema: serde_json::json!({}),
            output_format: crate::workflows::types::StepArtifactFormat::Json,
            timeout: std::time::Duration::from_secs(30),
            mode: StepMode::ReadOnly,
            permission: PermissionPosture::ReadOnly,
            options: crate::harness_adapters::HarnessOptions::default(),
            execution: crate::harness_adapters::HarnessExecution::default(),
        };
        let resolved = Policy::resolve(&req, false).unwrap();
        assert!(!resolved.write);
        assert!(!resolved.shell);
        assert!(!resolved.trusted);
    }

    #[test]
    fn explain_muse_policy_enables_writes_only_in_verified_disposable_workspace() {
        let mut req = HarnessRequest {
            harness: HarnessKind::Muse,
            harness_role: Some(HarnessRole::Explain),
            step_id: "tui_question_explain".into(),
            skill: None,
            skill_source: None,
            prompt: "explain".into(),
            image_attachments: Vec::new(),
            cwd: camino::Utf8PathBuf::from("."),
            output_schema: serde_json::json!({}),
            output_format: crate::workflows::types::StepArtifactFormat::Json,
            timeout: std::time::Duration::from_secs(30),
            mode: StepMode::Mutating,
            permission: PermissionPosture::WorkspaceWrite,
            options: crate::harness_adapters::HarnessOptions {
                approval_policy: Some(ApprovalPolicy::Auto),
                ..Default::default()
            },
            execution: crate::harness_adapters::HarnessExecution::default(),
        };
        req.execution.workspace.explanation = true;

        // Unverified explanation stays restricted.
        let unverified = Policy::resolve(&req, false).unwrap();
        assert!(!unverified.write && !unverified.shell && !unverified.trusted);

        // Verified disposable explanation gets write + shell + trust under onRequest/allowAll.
        req.execution.workspace.verified_implementation = true;
        let auto = Policy::resolve(&req, false).unwrap();
        assert!(auto.write && auto.shell && auto.trusted);
        assert_eq!(auto.mode, "onRequest");

        req.options.approval_policy = Some(ApprovalPolicy::FullAccess);
        let full = Policy::resolve(&req, false).unwrap();
        assert!(full.write && full.shell && full.trusted);
        assert_eq!(full.mode, "allowAll");

        // Task Why / Queue Fix diagnostics stay strictly read-only.
        req.execution.workspace.explanation = false;
        req.execution.workspace.diagnostic = true;
        let diagnostic = Policy::resolve(&req, false).unwrap();
        assert!(!diagnostic.write && !diagnostic.shell && !diagnostic.trusted);
    }
}
