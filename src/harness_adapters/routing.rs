use super::deps::*;
use super::*;

use crate::harness_config::role_id;

#[derive(Debug, Clone, Copy)]
pub struct CodexAdapter;

#[async_trait]
impl HarnessAdapter for CodexAdapter {
    async fn execute(&self, request: HarnessRequest) -> Result<HarnessResponse> {
        run_codex_app_server(request).await
    }
}

#[derive(Debug, Clone, Copy)]
pub struct ClaudeAdapter;

#[async_trait]
impl HarnessAdapter for ClaudeAdapter {
    async fn execute(&self, request: HarnessRequest) -> Result<HarnessResponse> {
        match resolve_harness_backend(HarnessKind::Claude, request.harness_role)? {
            ResolvedHarnessBackend::NativeCli => run_claude_native(request).await,
            ResolvedHarnessBackend::HeadlessPty => run_headless_pty(request).await,
            ResolvedHarnessBackend::Prompt => bail!(
                "{} does not support prompt routing for {}",
                HarnessKind::Claude.display_name(),
                role_label(request.harness_role)
            ),
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct AntigravityAdapter;

#[async_trait]
impl HarnessAdapter for AntigravityAdapter {
    async fn execute(&self, request: HarnessRequest) -> Result<HarnessResponse> {
        match resolve_harness_backend(HarnessKind::Antigravity, request.harness_role)? {
            ResolvedHarnessBackend::NativeCli => bail!(
                "{} does not support native CLI routing for {}",
                HarnessKind::Antigravity.display_name(),
                role_label(request.harness_role)
            ),
            ResolvedHarnessBackend::HeadlessPty => run_headless_pty(request).await,
            ResolvedHarnessBackend::Prompt => bail!(
                "{} does not support prompt routing for {}",
                HarnessKind::Antigravity.display_name(),
                role_label(request.harness_role)
            ),
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct OpenCodeAdapter;

#[async_trait]
impl HarnessAdapter for OpenCodeAdapter {
    async fn execute(&self, request: HarnessRequest) -> Result<HarnessResponse> {
        match resolve_harness_backend(HarnessKind::OpenCode, request.harness_role)? {
            ResolvedHarnessBackend::NativeCli => run_opencode_native(request).await,
            ResolvedHarnessBackend::HeadlessPty => run_headless_pty(request).await,
            ResolvedHarnessBackend::Prompt => run_opencode_prompt(request).await,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ResolvedHarnessBackend {
    NativeCli,
    HeadlessPty,
    Prompt,
}

struct HarnessBackendRoute {
    harness: HarnessKind,
    role: Option<HarnessRole>,
    backend: ResolvedHarnessBackend,
}

const HARNESS_BACKEND_ROUTES: &[HarnessBackendRoute] = &[
    HarnessBackendRoute {
        harness: HarnessKind::Claude,
        role: None,
        backend: ResolvedHarnessBackend::NativeCli,
    },
    HarnessBackendRoute {
        harness: HarnessKind::Claude,
        role: Some(HarnessRole::Git),
        backend: ResolvedHarnessBackend::NativeCli,
    },
    HarnessBackendRoute {
        harness: HarnessKind::Claude,
        role: Some(HarnessRole::LegacyTriage),
        backend: ResolvedHarnessBackend::NativeCli,
    },
    HarnessBackendRoute {
        harness: HarnessKind::Claude,
        role: Some(HarnessRole::ConflictResolution),
        backend: ResolvedHarnessBackend::NativeCli,
    },
    HarnessBackendRoute {
        harness: HarnessKind::Claude,
        role: Some(HarnessRole::WorkflowAsk),
        backend: ResolvedHarnessBackend::NativeCli,
    },
    HarnessBackendRoute {
        harness: HarnessKind::Claude,
        role: Some(HarnessRole::WorkflowPlan),
        backend: ResolvedHarnessBackend::NativeCli,
    },
    HarnessBackendRoute {
        harness: HarnessKind::Claude,
        role: Some(HarnessRole::WorkflowImplement),
        backend: ResolvedHarnessBackend::NativeCli,
    },
    HarnessBackendRoute {
        harness: HarnessKind::Claude,
        role: Some(HarnessRole::WorkflowReview),
        backend: ResolvedHarnessBackend::HeadlessPty,
    },
    HarnessBackendRoute {
        harness: HarnessKind::Antigravity,
        role: None,
        backend: ResolvedHarnessBackend::HeadlessPty,
    },
    HarnessBackendRoute {
        harness: HarnessKind::Antigravity,
        role: Some(HarnessRole::Git),
        backend: ResolvedHarnessBackend::HeadlessPty,
    },
    HarnessBackendRoute {
        harness: HarnessKind::Antigravity,
        role: Some(HarnessRole::LegacyTriage),
        backend: ResolvedHarnessBackend::HeadlessPty,
    },
    HarnessBackendRoute {
        harness: HarnessKind::Antigravity,
        role: Some(HarnessRole::ConflictResolution),
        backend: ResolvedHarnessBackend::HeadlessPty,
    },
    HarnessBackendRoute {
        harness: HarnessKind::Antigravity,
        role: Some(HarnessRole::WorkflowAsk),
        backend: ResolvedHarnessBackend::HeadlessPty,
    },
    HarnessBackendRoute {
        harness: HarnessKind::Antigravity,
        role: Some(HarnessRole::WorkflowPlan),
        backend: ResolvedHarnessBackend::HeadlessPty,
    },
    HarnessBackendRoute {
        harness: HarnessKind::Antigravity,
        role: Some(HarnessRole::WorkflowImplement),
        backend: ResolvedHarnessBackend::HeadlessPty,
    },
    HarnessBackendRoute {
        harness: HarnessKind::Antigravity,
        role: Some(HarnessRole::WorkflowReview),
        backend: ResolvedHarnessBackend::HeadlessPty,
    },
    HarnessBackendRoute {
        harness: HarnessKind::OpenCode,
        role: None,
        backend: ResolvedHarnessBackend::Prompt,
    },
    HarnessBackendRoute {
        harness: HarnessKind::OpenCode,
        role: Some(HarnessRole::Git),
        backend: ResolvedHarnessBackend::Prompt,
    },
    HarnessBackendRoute {
        harness: HarnessKind::OpenCode,
        role: Some(HarnessRole::WorkflowAsk),
        backend: ResolvedHarnessBackend::Prompt,
    },
    HarnessBackendRoute {
        harness: HarnessKind::OpenCode,
        role: Some(HarnessRole::WorkflowPlan),
        backend: ResolvedHarnessBackend::NativeCli,
    },
    HarnessBackendRoute {
        harness: HarnessKind::OpenCode,
        role: Some(HarnessRole::WorkflowReview),
        backend: ResolvedHarnessBackend::NativeCli,
    },
];

pub(super) fn resolve_harness_backend(
    harness: HarnessKind,
    role: Option<HarnessRole>,
) -> Result<ResolvedHarnessBackend> {
    let harness = harness.real_kind();
    HARNESS_BACKEND_ROUTES
        .iter()
        .find(|route| route.harness == harness && route.role == role)
        .map(|route| route.backend)
        .ok_or_else(|| {
            anyhow!(
                "{} does not support {}",
                harness.display_name(),
                role_label(role)
            )
        })
}

pub(super) fn role_label(role: Option<HarnessRole>) -> &'static str {
    role.map(role_id).unwrap_or("an unscoped harness step")
}
