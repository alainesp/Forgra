//! Interactive turns freeze permissions at submission. Only authorization is
//! checked again at dispatch. Ask continuations have their own saved contract.
use super::*;
use crate::git::GitRepo;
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
                    x.same_permissions(y, a.effective == Policy::FullAccess)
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
        Self::load_key(&Key::new(cwd, provider, mode, composer))
    }

    fn load_key(key: &Key) -> Result<Self> {
        let cwd = &key.cwd;
        let (provider, mode) = (key.provider, key.mode);
        let (root, common_dir) = GitRepo::verified_chat_location(cwd)?;
        let config = load_validated_forgra_config(&root)?;
        let role = interactive_preset_role(mode);
        let profile = profile_for_role_or_default(&config, role);
        let mut snapshot = Self::from_profile((root, common_dir), key, profile);
        let Some(common) = &snapshot.common_dir else {
            return Ok(snapshot);
        };
        if snapshot.required_profile() == Some(snapshot.configured)
            && let Some(fingerprint) = snapshot.profile_fingerprint(&config)?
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
                let scope = snapshot.review_scope(&config)?;
                Authorization::Review {
                    grant: scope.trusted_fingerprint(config)?,
                    scope,
                }
            }
            (Provider::Copilot, Mode::Default) => Authorization::CopilotChat {
                granted: crate::copilot_trust::authorize(
                    cwd,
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
                let scope =
                    opencode::ChatScope::from_verified(cwd, root, common, role, agent, config)?;
                Authorization::OpenCodeChat(scope.authorization())
            }
            (Provider::OpenCode, _) => Authorization::OpenCodeReadOnly {
                repository: crate::opencode_trust::repo_is_trusted(root),
            },
            (Provider::Claude, Mode::Default | Mode::Review) => {
                Self::claude_authorization(root, mode)?
            }
            (Provider::Muse, Mode::Default | Mode::Plan | Mode::Review) => {
                let grants = MuseGrants::for_verified_root(root)?;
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

    fn claude_authorization(root: &Utf8Path, mode: Mode) -> Result<Authorization> {
        use crate::claude_trust::{Action, Scope, update};
        let grants = update(root, Action::Inspect, None)?;
        Ok(Authorization::Claude {
            repository: grants.repository,
            full: grants.enabled(if mode == Mode::Review {
                Scope::ReviewChatFullAccess
            } else {
                Scope::ChatFullAccess
            }),
        })
    }

    fn from_profile(
        (root, common_dir): (Utf8PathBuf, Option<Utf8PathBuf>),
        key: &Key,
        profile: HarnessProfile,
    ) -> Self {
        let (provider, mode) = (key.provider, key.mode);
        let (source, requested) = key.selection.unwrap_or((
            Source::Profile,
            profile.approval_policy.unwrap_or(Policy::AskUser),
        ));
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
    ) -> Result<Option<String>> {
        match self.configured {
            HarnessKind::Codex => {
                crate::codex_trust::trusted_role_fingerprint(&self.root, config, self.role)
            }
            HarnessKind::OpenCode => {
                crate::opencode_trust::trusted_role_fingerprint(&self.root, config, self.role)
            }
            _ => Ok(None),
        }
    }

    // Pure. No provider discovery, config, Git or trust-store reads here.
    pub(super) fn resolve(&self) -> Resolution {
        let review = self.mode == Mode::Review;
        let outside = review
            && self.common_dir.is_none()
            && matches!(self.provider, Provider::Codex | Provider::OpenCode);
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
        if untrusted.is_some() || foreign_profile {
            if policy == Policy::FullAccess {
                policy = Policy::AskUser;
            }
            if sandbox == Some(Sandbox::DangerFullAccess) {
                sandbox = None;
            }
        }
        if self.source == Source::RepositoryOnly {
            policy = Policy::AskUser;
        }
        let restricted = self.mode == Mode::Plan || review && policy != Policy::FullAccess;
        let default = if restricted {
            Sandbox::ReadOnly
        } else {
            Sandbox::WorkspaceWrite
        };
        let mut result = Resolution::resolve(
            &HarnessOptions {
                approval_policy: Some(policy),
                codex_sandbox: sandbox,
                ..Default::default()
            },
            default,
            self.mode == Mode::Default,
        );
        result.requested = self.requested;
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
        if outside {
            result.fallback("Outside Git, Review is restricted to read-only Auto (Conservative)");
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
        if self.provider == Provider::Copilot {
            if self.mode != Mode::Default {
                result.sandbox = Sandbox::ReadOnly;
                if policy == Policy::FullAccess {
                    result.fallback("Copilot Plan and Review are always restricted");
                }
            }
            if policy == Policy::ProviderAuto {
                result.fallback("Copilot Native Auto is unavailable");
            }
        }
        if self.provider == Provider::OpenCode && self.mode == Mode::Plan {
            result.sandbox = Sandbox::ReadOnly;
        }
        result
    }

    pub(super) fn apply(&self, settings: &mut HarnessOptions) {
        let approval = self.resolve();
        settings.approval_policy = Some(approval.effective);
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

    fn review_scope(&self, config: &crate::harness_config::ForgraConfig) -> Result<ReviewScope> {
        ReviewScope::from_verified(
            &self.root,
            self.common_dir
                .as_deref()
                .context("Missing Review repository")?,
            config,
            self.provider,
            self.agent.clone(),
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
        self.opencode_scope().is_none_or(|scope| {
            scope.needs_confirmation(self.resolve().effective == Policy::FullAccess)
        })
    }

    pub(super) fn confirm_chat(&mut self, policy: Option<Policy>) {
        if let Some(override_policy) = policy {
            if override_policy == Policy::AskUser && self.requested == Policy::FullAccess {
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
                profile.approval_policy.unwrap_or(Policy::AskUser) == self.requested,
                "Muse approval changed. Retry submission."
            );
        }
        Ok(())
    }

    fn verify(&self, cwd: &Utf8Path) -> Result<()> {
        let (root, common) = GitRepo::verified_chat_location(cwd)?;
        ensure!(
            root == self.root && common == self.common_dir,
            "Chat repository changed. Retry submission."
        );
        match &self.authorization {
            Authorization::Profile { fingerprint }
                if self.requested == Policy::FullAccess
                    || self.resolve().sandbox == Sandbox::DangerFullAccess =>
            {
                let config = load_validated_forgra_config(&root)?;
                ensure!(
                    self.profile_fingerprint(&config)?.as_ref() == Some(fingerprint),
                    "{} authorization changed. Retry submission.",
                    self.configured.display_name()
                );
            }
            Authorization::Review { scope, grant } => {
                let config = load_validated_forgra_config(&root)?;
                ensure!(
                    grant.is_some()
                        && &self.review_scope(&config)? == scope
                        && scope.trusted_fingerprint(config)? == *grant,
                    "Review Full Access authorization changed. Retry the review."
                );
            }
            Authorization::Claude { .. } => {
                ensure!(
                    Self::claude_authorization(&root, self.mode)? == self.authorization,
                    "Claude Code trust changed. Retry submission."
                );
            }
            Authorization::OpenCodeReadOnly { repository } => {
                ensure!(
                    *repository == crate::opencode_trust::repo_is_trusted(&root),
                    "OpenCode repository trust changed. Retry submission."
                );
            }
            Authorization::MuseChat {
                shell,
                granted,
                workspace,
            } => {
                let grants = MuseGrants::for_verified_root(&root)?;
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
                let config = load_validated_forgra_config(&root)?;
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
        let read_only = restricted || approval.sandbox == Sandbox::ReadOnly;
        (approval, read_only)
    }
}
