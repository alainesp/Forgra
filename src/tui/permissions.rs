//! Interactive turns freeze permissions at submission. Ask continuations use
//! the same permission snapshots and reconciliation as standalone chats.
use super::*;
use crate::harness_adapters::approval::Resolution;
use crate::runtime_config::load_validated_forgra_config;
use ApprovalPolicy as Policy;
use CodexSandboxMode as Sandbox;
use InteractiveHarness as Provider;
use InteractivePreset as Mode;
use anyhow::ensure;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Source {
    Profile,
    Chat,
}

#[derive(Clone, Debug)]
pub(super) struct Snapshot {
    pub root: Utf8PathBuf,
    common_dir: Option<Utf8PathBuf>,
    provider: Provider,
    mode: Mode,
    requested: Policy,
    inherited_sandbox: Option<Sandbox>,
    agent: Option<String>,
}

mod preview;
pub(super) use preview::{Cache, Displayed, PreviewResult};

#[derive(Clone, Debug, PartialEq, Eq)]
struct Key {
    cwd: Utf8PathBuf,
    provider: Provider,
    mode: Mode,
    selection: Option<(Source, Policy)>,
    agent: AgentSelection,
}

impl ComposerState {
    fn approval_override(&self) -> Option<(Source, Policy)> {
        self.chat_approval.map(|p| (Source::Chat, p))
    }

    pub(super) fn selected_chat_override(&self) -> Option<Policy> {
        self.chat_approval
    }
}

impl Key {
    fn new(cwd: &Utf8Path, provider: Provider, mode: Mode, composer: &ComposerState) -> Self {
        let selection = composer
            .approval_override()
            .filter(|_| mode == Mode::Default);
        let agent = if provider == Provider::OpenCode {
            composer
                .targets
                .get(&provider)
                .map(|c| c.agent_selection.clone())
                .unwrap_or_default()
        } else {
            AgentSelection::Inherit
        };
        Self {
            cwd: cwd.to_owned(),
            provider,
            mode,
            selection,
            agent,
        }
    }
}

/// Display-only path information resolved by one fresh verification. The
/// preview worker may retain this per active key.
#[derive(Clone)]
pub(super) struct PreviewLocation {
    pub(super) root: Utf8PathBuf,
    pub(super) common_dir: Option<Utf8PathBuf>,
}

impl PreviewLocation {
    pub(super) fn verify(cwd: &Utf8Path) -> Result<Self> {
        let (handle, _) = crate::git::VerifiedRepoHandle::verify_chat_location(cwd)?;
        Ok(Self {
            root: handle.state_root().to_path_buf(),
            common_dir: handle.common_dir().map(Utf8Path::to_path_buf),
        })
    }
}

impl Snapshot {
    pub(super) fn same_permissions(&self, other: &Self) -> bool {
        self.requested == other.requested && self.same_effective_permissions(other)
    }

    fn effective_agent(&self, sandbox: Sandbox) -> Option<&str> {
        if self.provider == Provider::OpenCode && sandbox == Sandbox::ReadOnly {
            Some(crate::acp::provider::OPENCODE_READONLY_AGENT)
        } else {
            self.agent.as_deref()
        }
    }

    pub(super) fn same_effective_permissions(&self, other: &Self) -> bool {
        let a = self.resolve();
        let b = other.resolve();
        self.root == other.root
            && self.common_dir == other.common_dir
            && self.provider == other.provider
            && self.mode == other.mode
            && self.effective_agent(a.sandbox) == other.effective_agent(b.sandbox)
            && a.effective == b.effective
            && a.sandbox == b.sandbox
    }

    pub(super) fn load(
        cwd: &Utf8Path,
        provider: Provider,
        mode: Mode,
        composer: &ComposerState,
    ) -> Result<Self> {
        let key = Key::new(cwd, provider, mode, composer);
        let location = PreviewLocation::verify(cwd)?;
        Self::load_with_location(&key, &location)
    }

    fn load_with_location(key: &Key, location: &PreviewLocation) -> Result<Self> {
        let mode = key.mode;
        let root = location.root.clone();
        let common_dir = location.common_dir.clone();
        let config = load_validated_forgra_config(&root)?;
        let role = interactive_preset_role(mode);
        let profile = profile_for_role_or_default(&config, role);
        // Unpinned Default chats follow the Chats setting from the verified
        // repository's TUI document instead of inheriting Implement approval.
        // Plan and Review keep role-profile approvals. An invalid TUI
        // document fails loading rather than silently using Full Access.
        let chat_default = if mode == Mode::Default && key.selection.is_none() {
            let document = crate::runtime_config::tui_document::read_strict(&root)?;
            Some(
                document
                    .map(|document| document.chat_default_mode_approval)
                    .unwrap_or(Policy::FullAccess),
            )
        } else {
            None
        };
        Ok(Self::from_profile(
            (root, common_dir),
            key,
            profile,
            chat_default,
        ))
    }

    fn from_profile(
        (root, common_dir): (Utf8PathBuf, Option<Utf8PathBuf>),
        key: &Key,
        profile: HarnessProfile,
        chat_default: Option<Policy>,
    ) -> Self {
        let (provider, mode) = (key.provider, key.mode);
        let (_source, requested) = match (key.selection, chat_default) {
            (Some(selection), _) => selection,
            (None, Some(policy)) => (Source::Chat, policy),
            (None, None) => (
                Source::Profile,
                profile.approval_policy.unwrap_or(Policy::Auto),
            ),
        };
        let agent = if provider == Provider::OpenCode {
            match &key.agent {
                AgentSelection::Explicit(agent) => Some(agent.clone()),
                AgentSelection::ProviderDefault => None,
                AgentSelection::Inherit => profile.opencode_agent,
            }
        } else {
            None
        };
        Self {
            root,
            common_dir,
            provider,
            mode,
            requested,
            inherited_sandbox: profile.codex_sandbox,
            agent,
        }
    }

    // Pure. No provider discovery, config, or Git reads here.
    pub(super) fn resolve(&self) -> Resolution {
        let review = self.mode == Mode::Review;
        let policy = self.requested;
        let sandbox = match self.provider {
            Provider::Codex if !review => self.inherited_sandbox,
            Provider::Antigravity
                if !review && self.inherited_sandbox == Some(Sandbox::ReadOnly) =>
            {
                Some(Sandbox::ReadOnly)
            }
            _ => None,
        };
        let restricted = self.mode == Mode::Plan || review && policy != Policy::FullAccess;
        let default = if restricted {
            Sandbox::ReadOnly
        } else {
            Sandbox::WorkspaceWrite
        };
        let mut result = Resolution::resolve_for_provider(
            &HarnessOptions {
                approval_policy: Some(policy),
                codex_sandbox: sandbox,
                ..Default::default()
            },
            default,
            self.mode == Mode::Default,
            Some(self.provider.harness_kind()),
        );
        result.requested = self.requested;
        if self.provider == Provider::Claude {
            result.sandbox = if self.mode == Mode::Default {
                Sandbox::WorkspaceWrite
            } else {
                Sandbox::ReadOnly
            };
            if self.mode == Mode::Plan && policy == Policy::FullAccess {
                result.fallback("Claude Code Plan uses restricted inspection");
            }
            if review {
                result.add_reason("Review shell commands can change files in the checkout");
            }
        }
        if self.provider == Provider::Muse {
            // Full Access changes the MSP approval mode, never the OS sandbox.
            result.sandbox = if self.mode == Mode::Default {
                Sandbox::WorkspaceWrite
            } else {
                Sandbox::ReadOnly
            };
        }
        if self.provider == Provider::Copilot && self.mode != Mode::Default {
            result.sandbox = Sandbox::ReadOnly;
            if policy == Policy::FullAccess {
                result.fallback("Copilot Plan and Review are always restricted");
            }
        }
        if self.provider == Provider::OpenCode && self.mode == Mode::Plan {
            result.sandbox = Sandbox::ReadOnly;
        }
        result
    }

    pub(super) fn apply(&self, settings: &mut HarnessOptions) {
        let approval = self.resolve();
        settings.approval_policy = Some(approval.effective.to_policy());
        settings.opencode_agent.clone_from(&self.agent);
        settings.codex_sandbox = match self.provider {
            Provider::Muse | Provider::Claude => None,
            _ if self.mode == Mode::Review => {
                (approval.sandbox == Sandbox::ReadOnly).then_some(Sandbox::ReadOnly)
            }
            Provider::OpenCode => None,
            _ => self.inherited_sandbox.filter(|s| *s == approval.sandbox),
        };
    }

    fn verify(&self, cwd: &Utf8Path) -> Result<()> {
        let location = PreviewLocation::verify(cwd)?;
        ensure!(
            location.root == self.root && location.common_dir == self.common_dir,
            "Chat repository changed. Retry submission."
        );
        Ok(())
    }
}

impl InteractiveLaunchOptions {
    pub(super) fn capture_permissions(
        &mut self,
        cwd: &Utf8Path,
        provider: Provider,
        composer: &ComposerState,
    ) -> Result<()> {
        let snapshot = Snapshot::load(cwd, provider, self.preset, composer)?;
        snapshot.apply(&mut self.harness_options);
        self.permissions = Some(Box::new(snapshot));
        Ok(())
    }

    pub(super) fn check_launch_settings(&self, provider: Provider) -> Result<()> {
        if let Some(snapshot) = &self.permissions {
            let mut expected = HarnessOptions::default();
            snapshot.apply(&mut expected);
            ensure!(
                snapshot.provider == provider
                    && self.harness_options.approval_policy == expected.approval_policy
                    && self.harness_options.codex_sandbox == expected.codex_sandbox,
                "Chat provider or permissions changed. Retry submission."
            );
        }
        Ok(())
    }

    pub(super) fn verify_permissions(&self, cwd: &Utf8Path) -> Result<()> {
        if let Some(snapshot) = &self.permissions {
            ensure!(
                self.preset == snapshot.mode
                    && self.harness_options.opencode_agent == snapshot.agent,
                "Chat mode or agent changed. Retry submission."
            );
            snapshot.verify(cwd)?;
        }
        Ok(())
    }

    pub(super) fn turn_approval(&self) -> (Resolution, bool) {
        let restricted = self.restricted_read_only();
        let approval = match &self.permissions {
            Some(snapshot) => snapshot.resolve(),
            None => Resolution::resolve(
                &self.harness_options,
                if restricted {
                    Sandbox::ReadOnly
                } else {
                    Sandbox::WorkspaceWrite
                },
                !restricted && self.preset != Mode::Review,
            ),
        };
        let mut approval = approval;
        if restricted && approval.effective.is_provider_auto() {
            approval.fallback("Restricted turns use local Auto");
        }
        let read_only = restricted || approval.sandbox == Sandbox::ReadOnly;
        (approval, read_only)
    }
}
