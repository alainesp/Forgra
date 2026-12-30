//! Interactive turns freeze permissions at submission. Only authorization is
//! checked again at dispatch. Ask continuations have their own saved contract.
use super::*;
use crate::harness_adapters::approval::Resolution;
use crate::muse_trust::{Grants as MuseGrants, Scope as MuseScope};
use crate::opencode_trust::chat::Authorization as ChatAuthorization;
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
    OpenCode,
    RepositoryOnly,
}

#[derive(Clone, Debug, PartialEq)]
enum Authorization {
    None,
    Profile {
        fingerprint: String,
    },
    Claude {
        repository: bool,
        full: bool,
    },
    CopilotChat {
        granted: bool,
    },
    OpenCodeChat(ChatAuthorization),
    OpenCodeReadOnly {
        repository: bool,
    },
    Review {
        scope: ReviewScope,
        grant: Option<String>,
    },
    MuseChat {
        shell: bool,
        granted: bool,
        workspace: bool,
    },
    AntigravityChat {
        repository: bool,
        full: bool,
    },
    CodexChat {
        repository: bool,
        full: bool,
    },
}

#[derive(Clone, Debug)]
pub(super) struct Snapshot {
    pub root: Utf8PathBuf,
    common_dir: Option<Utf8PathBuf>,
    provider: Provider,
    mode: Mode,
    role: HarnessRole,
    configured: HarnessKind,
    requested: Policy,
    source: Source,
    inherited_sandbox: Option<Sandbox>,
    agent: Option<String>,
    authorization: Authorization,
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
    fn approval_override(&self, provider: Provider) -> Option<(Source, Policy)> {
        self.opencode_approval
            .filter(|_| provider == Provider::OpenCode)
            .map(|p| (Source::OpenCode, p))
            .or_else(|| self.chat_approval.map(|p| (Source::Chat, p)))
    }

    pub(super) fn selected_chat_override(&self) -> Option<Policy> {
        self.approval_override(self.interactive_harness)
            .map(|(_, policy)| policy)
    }
}

impl Key {
    fn new(cwd: &Utf8Path, provider: Provider, mode: Mode, composer: &ComposerState) -> Self {
        let selection = composer
            .approval_override(provider)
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
/// preview worker may retain this per active key; authorization always
/// verifies a fresh handle and never converts this value into evidence.
#[derive(Clone)]
pub(super) struct PreviewLocation {
    pub(super) root: Utf8PathBuf,
    pub(super) common_dir: Option<Utf8PathBuf>,
    info_dir: Option<Utf8PathBuf>,
}

impl PreviewLocation {
    pub(super) fn verify(cwd: &Utf8Path) -> Result<Self> {
        let (handle, _) = crate::git::VerifiedRepoHandle::verify_chat_location(cwd)?;
        Ok(Self {
            root: handle.state_root().to_path_buf(),
            common_dir: handle.common_dir().map(Utf8Path::to_path_buf),
            info_dir: handle.info_dir(),
        })
    }

    fn trust_path(&self, harness: HarnessKind) -> Option<Utf8PathBuf> {
        let stem = match harness.real_kind() {
            HarnessKind::Antigravity => "antigravity",
            other => other.command_name(),
        };
        self.info_dir
            .as_ref()
            .map(|dir| dir.join(format!("forgra-{stem}-trust.json")))
    }

    fn required_trust_path(&self, harness: HarnessKind) -> Result<Utf8PathBuf> {
        self.trust_path(harness)
            .context("Missing repository trust directory")
    }

    fn review_trust_path(&self) -> Result<Utf8PathBuf> {
        self.info_dir
            .as_ref()
            .map(|dir| dir.join("forgra-review-trust.json"))
            .context("Missing repository trust directory")
    }
}

impl Snapshot {
    // Launch IDs bind consent to the exact provider configuration.
    // For preview reconciliation only compare permissions and the grants they need.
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

    // A correction uses the running turn's accepted policy. The original request
    // (including a Full Access request declined at consent) stays in its audit.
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
            && match (&self.authorization, &other.authorization) {
                (Authorization::OpenCodeChat(x), Authorization::OpenCodeChat(y)) => {
                    x.same_permissions(y, a.effective.is_full_access())
                }
                (
                    Authorization::Review { scope: a, grant: x },
                    Authorization::Review { scope: b, grant: y },
                ) => x == y && a.profile == b.profile,
                (
                    Authorization::MuseChat {
                        shell: a_shell,
                        granted: a_granted,
                        workspace: a_workspace,
                    },
                    Authorization::MuseChat {
                        shell: b_shell,
                        granted: b_granted,
                        workspace: b_workspace,
                    },
                ) => {
                    (!self.muse_shell_required() || a_shell == b_shell)
                        && (!self.muse_chat_required() || a_granted == b_granted)
                        && (self.mode != Mode::Default || a_workspace == b_workspace)
                }
                // Codex fingerprints only cover privileged settings and role mappings.
                // A different grant cannot stand in for the one already displayed.
                (x, y) => x == y,
            }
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
        let cwd = &key.cwd;
        let (provider, mode) = (key.provider, key.mode);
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
        let mut snapshot = Self::from_profile((root, common_dir), key, profile, chat_default);
        let Some(common) = &snapshot.common_dir else {
            return Ok(snapshot);
        };
        if snapshot.required_profile() == Some(snapshot.configured)
            && let Some(fingerprint) = snapshot.profile_fingerprint(&config, location)?
        {
            snapshot.authorization = Authorization::Profile { fingerprint };
            return Ok(snapshot);
        }
        let root = &snapshot.root;
        let agent = snapshot.agent.as_deref();
        snapshot.authorization = match (provider, mode) {
            (Provider::Codex | Provider::OpenCode, Mode::Review)
                if snapshot.requested == Policy::FullAccess =>
            {
                let trust_path = location.review_trust_path()?;
                let scope = snapshot.review_scope(&config, trust_path)?;
                Authorization::Review {
                    grant: scope.trusted_fingerprint(config)?,
                    scope,
                }
            }
            (Provider::Copilot, Mode::Default) => Authorization::CopilotChat {
                granted: crate::copilot_trust::authorize_at(
                    root,
                    common,
                    &location.required_trust_path(HarnessKind::Copilot)?,
                    None,
                    true,
                    &HarnessOptions {
                        approval_policy: Some(snapshot.requested),
                        ..Default::default()
                    },
                )
                .is_ok(),
            },
            (Provider::OpenCode, Mode::Default) => {
                let trust = location.required_trust_path(HarnessKind::OpenCode)?;
                let scope = opencode::ChatScope::from_verified_at(
                    cwd, root, common, &trust, role, agent, config,
                )?;
                Authorization::OpenCodeChat(scope.authorization())
            }
            (Provider::OpenCode, _) => Authorization::OpenCodeReadOnly {
                repository: crate::opencode_trust::repo_is_trusted_at(
                    &location.required_trust_path(HarnessKind::OpenCode)?,
                ),
            },
            (Provider::Claude, Mode::Default | Mode::Review) => Self::claude_authorization_at(
                root,
                &location.required_trust_path(HarnessKind::Claude)?,
                mode,
            )?,
            (Provider::Antigravity, Mode::Default | Mode::Plan | Mode::Review) => {
                Self::antigravity_authorization_at(
                    root,
                    &location.required_trust_path(HarnessKind::Antigravity)?,
                    mode,
                )?
            }
            (Provider::Codex, Mode::Default) if snapshot.source == Source::Chat => {
                Self::codex_chat_authorization_at(
                    &location.required_trust_path(HarnessKind::Codex)?,
                )?
            }
            (Provider::Muse, Mode::Default | Mode::Plan | Mode::Review) => {
                let grants = MuseGrants::for_verified_path(
                    root,
                    &location.required_trust_path(HarnessKind::Muse)?,
                )?;
                Authorization::MuseChat {
                    shell: grants.enabled(MuseScope::UnsandboxedShell),
                    granted: grants.chat_enabled(snapshot.requested == Policy::FullAccess),
                    workspace: mode == Mode::Default && grants.enabled(MuseScope::Workspace),
                }
            }
            _ => Authorization::None,
        };
        Ok(snapshot)
    }

    fn claude_authorization_at(
        root: &Utf8Path,
        trust_path: &Utf8Path,
        mode: Mode,
    ) -> Result<Authorization> {
        use crate::claude_trust::Scope;
        let grants = crate::claude_trust::inspect_at(root, trust_path)?;
        Ok(Authorization::Claude {
            repository: grants.repository,
            full: grants.enabled(if mode == Mode::Review {
                Scope::ReviewChatFullAccess
            } else {
                Scope::ChatFullAccess
            }),
        })
    }

    fn antigravity_authorization_at(
        root: &Utf8Path,
        trust_path: &Utf8Path,
        mode: Mode,
    ) -> Result<Authorization> {
        use crate::antigravity_trust::Scope as AGScope;
        let grants = crate::antigravity_trust::load_at(root, trust_path)?;
        Ok(Authorization::AntigravityChat {
            repository: grants.enabled(AGScope::Repository),
            full: grants.enabled(if mode == Mode::Review {
                AGScope::ReviewChatFullAccess
            } else {
                AGScope::ChatFullAccess
            }),
        })
    }

    fn codex_chat_authorization_at(trust_path: &Utf8Path) -> Result<Authorization> {
        let snapshot = crate::codex_trust::codex_trust_snapshot_at(trust_path)?;
        Ok(Authorization::CodexChat {
            repository: snapshot.repository_trusted,
            full: snapshot.chat_full_access,
        })
    }

    fn from_profile(
        (root, common_dir): (Utf8PathBuf, Option<Utf8PathBuf>),
        key: &Key,
        profile: HarnessProfile,
        chat_default: Option<Policy>,
    ) -> Self {
        let (provider, mode) = (key.provider, key.mode);
        // Explicit pins and the OpenCode override arrive through the key
        // selection. Setting-derived Default approvals use Chat semantics so
        // they authorize through per-chat grants, never profile trust.
        let (source, requested) = match (key.selection, chat_default) {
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
            role: interactive_preset_role(mode),
            configured: profile.harness,
            requested,
            source,
            inherited_sandbox: profile.codex_sandbox,
            agent,
            authorization: Authorization::None,
        }
    }

    fn required_profile(&self) -> Option<HarnessKind> {
        if self.mode == Mode::Review {
            return None;
        }
        if self.requested != Policy::FullAccess {
            return (self.provider == Provider::Codex
                && self.inherited_sandbox == Some(Sandbox::DangerFullAccess))
            .then_some(HarnessKind::Codex);
        }
        if self.source != Source::Profile {
            return None;
        }
        match self.provider {
            Provider::Codex => Some(HarnessKind::Codex),
            // The managed Plan agent still requests shell permissions.
            Provider::OpenCode if self.mode == Mode::Plan => Some(HarnessKind::OpenCode),
            _ => None,
        }
    }

    fn inherited_antigravity_full_access(&self) -> bool {
        self.provider == Provider::Antigravity
            && self.source == Source::Profile
            && self.requested == Policy::FullAccess
    }

    fn profile_fingerprint(
        &self,
        config: &crate::harness_config::ForgraConfig,
        location: &PreviewLocation,
    ) -> Result<Option<String>> {
        match self.configured {
            HarnessKind::Codex => match location.trust_path(HarnessKind::Codex) {
                Some(path) => {
                    crate::codex_trust::trusted_role_fingerprint_at(&path, config, self.role)
                }
                None => Ok(None),
            },
            HarnessKind::OpenCode => match location.trust_path(HarnessKind::OpenCode) {
                Some(path) => {
                    crate::opencode_trust::trusted_role_fingerprint_at(&path, config, self.role)
                }
                None => Ok(None),
            },
            _ => Ok(None),
        }
    }

    // Pure. No provider discovery, config, Git or trust-store reads here.
    pub(super) fn resolve(&self) -> Resolution {
        let review = self.mode == Mode::Review;
        let outside = review
            && self.common_dir.is_none()
            && matches!(
                self.provider,
                Provider::Codex | Provider::OpenCode | Provider::Antigravity | Provider::Claude
            );
        let untrusted = self
            .required_profile()
            .filter(|_| !matches!(self.authorization, Authorization::Profile { .. }));
        let foreign_profile =
            self.inherited_antigravity_full_access() && self.configured != HarnessKind::Antigravity;
        let mut policy = self.requested;
        let mut sandbox = match self.provider {
            Provider::Codex if !review => self.inherited_sandbox,
            Provider::Antigravity
                if !review && self.inherited_sandbox == Some(Sandbox::ReadOnly) =>
            {
                Some(Sandbox::ReadOnly)
            }
            _ => None,
        };
        let mut downgraded = false;
        if untrusted.is_some() || foreign_profile {
            if policy == Policy::FullAccess {
                policy = Policy::Auto;
            }
            if sandbox == Some(Sandbox::DangerFullAccess) {
                sandbox = None;
            }
            // Trust-downgraded or ignored-dangerous requests use Forgra's
            // local Auto checks, never provider-native Auto.
            downgraded = true;
        }
        if self.source == Source::RepositoryOnly {
            policy = Policy::Auto;
            downgraded = true;
        }
        let antigravity_untrusted = self.provider == Provider::Antigravity
            && self.requested == Policy::FullAccess
            && !matches!(
                self.authorization,
                Authorization::AntigravityChat {
                    repository: true,
                    full: true,
                }
            );
        let codex_chat_untrusted = self.provider == Provider::Codex
            && self.mode == Mode::Default
            && self.source == Source::Chat
            && self.requested == Policy::FullAccess
            && !matches!(
                self.authorization,
                Authorization::CodexChat {
                    repository: true,
                    full: true,
                }
            );
        if (antigravity_untrusted || codex_chat_untrusted) && policy == Policy::FullAccess {
            policy = Policy::Auto;
            downgraded = true;
        }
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
        if downgraded {
            // Untrusted or restricted Full Access drops to local Auto,
            // never provider-native Auto. Reasons are appended below.
            result.effective = crate::harness_adapters::EffectiveApproval::LocalAuto;
            result.provider_setting = "user".into();
            if result.sandbox == Sandbox::DangerFullAccess {
                result.sandbox = default;
            }
        }
        if foreign_profile {
            result.add_reason("Another provider cannot authorize Antigravity Full Access");
        }
        if let Some(required) = untrusted {
            result.add_reason(if required == HarnessKind::OpenCode {
                "Inherited Full Access lacks matching OpenCode profile trust"
            } else if self.configured != HarnessKind::Codex {
                "Another provider's profile cannot authorize Codex Full Access"
            } else if self.requested == Policy::FullAccess {
                "Inherited Codex Full Access lacks matching repository trust"
            } else {
                "Ignored danger_full_access without matching Codex repository trust"
            });
        }
        if self.source == Source::RepositoryOnly {
            result.add_reason("OpenCode repository trust does not grant this agent Full Access");
        }
        if antigravity_untrusted {
            result.add_reason(
                "Antigravity Full Access requires repository and chat trust (forgra trust antigravity)",
            );
        }
        if codex_chat_untrusted {
            result.add_reason(
                "Codex Default-chat Full Access requires Git repository trust and chat-full-access (forgra trust codex grant chat-full-access)",
            );
        }
        if self.provider == Provider::Antigravity
            && self.mode == Mode::Plan
            && self.common_dir.is_none()
        {
            result.fallback("Outside Git, Antigravity Plan is restricted to read-only local Auto");
            result.sandbox = Sandbox::ReadOnly;
        }
        if outside {
            result.fallback("Outside Git, Review is restricted to read-only local Auto");
            result.sandbox = Sandbox::ReadOnly;
        }
        if self.provider == Provider::Claude {
            result.sandbox = if self.mode == Mode::Default {
                Sandbox::WorkspaceWrite
            } else {
                Sandbox::ReadOnly
            };
            if self.mode == Mode::Plan && policy == Policy::FullAccess {
                result.fallback("Claude Code Plan uses restricted inspection");
            }
            if review
                && matches!(
                    self.authorization,
                    Authorization::Claude {
                        repository: true,
                        ..
                    }
                )
            {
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

    fn review_scope(
        &self,
        config: &crate::harness_config::ForgraConfig,
        trust_path: Utf8PathBuf,
    ) -> Result<ReviewScope> {
        ReviewScope::from_verified_with_trust_path(
            &self.root,
            self.common_dir
                .as_deref()
                .context("Missing Review repository")?,
            config,
            self.provider,
            self.agent.clone(),
            trust_path,
        )
    }

    pub(super) fn pending_review(&self) -> Option<ReviewScope> {
        match &self.authorization {
            Authorization::Review { scope, grant: None } => Some(scope.clone()),
            _ => None,
        }
    }

    pub(super) fn confirm_review(&mut self, cwd: &Utf8Path) -> Result<()> {
        if let Authorization::Review { scope, grant } = &mut self.authorization {
            *grant = Some(scope.fingerprint.clone());
        }
        self.verify(cwd)
    }

    pub(super) fn opencode_scope(&self) -> Option<&ChatAuthorization> {
        match &self.authorization {
            Authorization::OpenCodeChat(scope) => Some(scope),
            _ => None,
        }
    }

    pub(super) fn needs_chat_confirmation(&self) -> bool {
        self.opencode_scope()
            .is_none_or(|scope| scope.needs_confirmation(self.resolve().effective.is_full_access()))
    }

    pub(super) fn confirm_chat(&mut self, policy: Option<Policy>) {
        if let Some(override_policy) = policy {
            if override_policy == Policy::Auto && self.requested == Policy::FullAccess {
                self.source = Source::RepositoryOnly;
            } else {
                self.requested = override_policy;
                self.source = Source::OpenCode;
            }
        }
        if let Authorization::OpenCodeChat(scope) = &mut self.authorization {
            scope.confirm(policy == Some(Policy::FullAccess));
        }
    }

    pub(super) fn confirm_muse_chat(&mut self) {
        if let Authorization::MuseChat { shell, granted, .. } = &mut self.authorization {
            *shell = true;
            *granted = true;
        }
    }

    // Inside Git, Default and Review always run the shell, while Plan
    // enables it only for Full Access. Outside Git no mode needs grants.
    pub(super) fn muse_shell_required(&self) -> bool {
        self.provider == Provider::Muse
            && self.common_dir.is_some()
            && match self.mode {
                Mode::Default | Mode::Review => true,
                Mode::Plan => self.requested == Policy::FullAccess,
            }
    }

    pub(super) fn muse_chat_required(&self) -> bool {
        self.provider == Provider::Muse
            && self.common_dir.is_some()
            && match self.mode {
                Mode::Default => true,
                Mode::Plan | Mode::Review => self.requested == Policy::FullAccess,
            }
    }

    // Only consent needs to reconcile inherited policy again. Authorized
    // queued turns keep the permissions frozen at submission.
    pub(super) fn verify_muse_consent(&self) -> Result<()> {
        if self.source == Source::Profile {
            let config = load_validated_forgra_config(&self.root)?;
            let profile = profile_for_role_or_default(&config, self.role);
            ensure!(
                profile.approval_policy.unwrap_or(Policy::Auto) == self.requested,
                "Muse approval changed. Retry submission."
            );
        }
        Ok(())
    }

    fn verify(&self, cwd: &Utf8Path) -> Result<()> {
        let location = PreviewLocation::verify(cwd)?;
        ensure!(
            location.root == self.root && location.common_dir == self.common_dir,
            "Chat repository changed. Retry submission."
        );
        let root = &location.root;
        match &self.authorization {
            Authorization::Profile { fingerprint }
                if self.requested == Policy::FullAccess
                    || self.resolve().sandbox == Sandbox::DangerFullAccess =>
            {
                let config = load_validated_forgra_config(root)?;
                ensure!(
                    self.profile_fingerprint(&config, &location)?.as_ref() == Some(fingerprint),
                    "{} authorization changed. Retry submission.",
                    self.configured.display_name()
                );
            }
            Authorization::Review { scope, grant } => {
                let config = load_validated_forgra_config(root)?;
                ensure!(
                    grant.is_some()
                        && &(self.review_scope(&config, location.review_trust_path()?)?) == scope
                        && scope.trusted_fingerprint(config)? == *grant,
                    "Review Full Access authorization changed. Retry the review."
                );
            }
            Authorization::Claude { .. } => {
                ensure!(
                    Self::claude_authorization_at(
                        root,
                        &location.required_trust_path(HarnessKind::Claude)?,
                        self.mode,
                    )? == self.authorization,
                    "Claude Code trust changed. Retry submission."
                );
            }
            Authorization::AntigravityChat { .. } => {
                ensure!(
                    Self::antigravity_authorization_at(
                        root,
                        &location.required_trust_path(HarnessKind::Antigravity)?,
                        self.mode,
                    )? == self.authorization,
                    "Antigravity trust changed. Retry submission."
                );
            }
            Authorization::CodexChat { .. } => {
                ensure!(
                    Self::codex_chat_authorization_at(
                        &location.required_trust_path(HarnessKind::Codex)?,
                    )? == self.authorization,
                    "Codex chat trust changed. Retry submission."
                );
            }
            Authorization::OpenCodeReadOnly { repository } => {
                ensure!(
                    *repository
                        == crate::opencode_trust::repo_is_trusted_at(
                            &location.required_trust_path(HarnessKind::OpenCode)?
                        ),
                    "OpenCode repository trust changed. Retry submission."
                );
            }
            Authorization::MuseChat {
                shell,
                granted,
                workspace,
            } => {
                let grants = MuseGrants::for_verified_path(
                    root,
                    &location.required_trust_path(HarnessKind::Muse)?,
                )?;
                if self.muse_shell_required() {
                    ensure!(
                        !shell || grants.enabled(MuseScope::UnsandboxedShell),
                        "Muse shell authorization changed. Review unsandboxed-shell before submitting again."
                    );
                }
                if self.mode == Mode::Default {
                    ensure!(
                        grants.enabled(MuseScope::Workspace) == *workspace,
                        "Muse workspace trust changed. Retry submission."
                    );
                }
                if self.muse_chat_required() {
                    ensure!(
                        !granted || grants.chat_enabled(self.requested == Policy::FullAccess),
                        "Muse chat authorization changed. Retry submission."
                    );
                }
            }
            _ if self.inherited_antigravity_full_access()
                && self.configured == HarnessKind::Antigravity =>
            {
                let config = load_validated_forgra_config(root)?;
                let profile = profile_for_role_or_default(&config, self.role);
                ensure!(
                    profile.harness == HarnessKind::Antigravity
                        && profile.approval_policy == Some(Policy::FullAccess),
                    "Antigravity Full Access authorization changed. Retry submission."
                );
            }
            // ACP rechecks the writable agent and its grants at spawn and submission.
            _ => {}
        }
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
        ensure!(
            provider != Provider::Muse
                || self.preset != Mode::Default
                || snapshot.common_dir.is_some(),
            "Writable Muse chat requires a Git repository."
        );
        snapshot.apply(&mut self.harness_options);
        self.permissions = Some(Box::new(snapshot));
        Ok(())
    }

    pub(super) fn opencode_scope(&self) -> Option<&ChatAuthorization> {
        self.permissions
            .as_deref()
            .and_then(Snapshot::opencode_scope)
    }

    pub(super) fn opencode_launch_id(&self) -> Option<&str> {
        self.opencode_scope().map(|scope| scope.id.as_str())
    }

    pub(super) fn check_launch_settings(&self, provider: Provider) -> Result<()> {
        if let Some(snapshot) = &self.permissions {
            if provider == Provider::OpenCode && self.preset == Mode::Default {
                ensure!(
                    !snapshot.needs_chat_confirmation(),
                    "OpenCode writable chat requires confirmation."
                );
            }
            let mut expected = HarnessOptions::default();
            snapshot.apply(&mut expected);
            ensure!(
                snapshot.provider == provider
                    && self.harness_options.approval_policy == expected.approval_policy
                    && self.harness_options.codex_sandbox == expected.codex_sandbox,
                "Chat provider or permissions changed. Retry submission."
            );
        } else {
            ensure!(
                !self.harness_options.full_access_requested()
                    && self.harness_options.codex_sandbox != Some(Sandbox::DangerFullAccess),
                "Missing authorization for this chat. Retry submission."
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

    pub(super) fn turn_approval(&self, ask: bool) -> (Resolution, bool) {
        let restricted = ask || self.restricted_read_only();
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
            approval.fallback("Ask continuations and restricted turns use local Auto");
        }
        let read_only = restricted || approval.sandbox == Sandbox::ReadOnly;
        (approval, read_only)
    }
}
