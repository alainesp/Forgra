use crate::{
    artifacts::write_json,
    harness_adapters::{ApprovalPolicy, HarnessRequest},
    trust_store::{lock_trust, read_optional_trust, sha256_hex, trust_path},
    workflows::types::{HarnessKind, HarnessRole, PermissionPosture, StepMode},
};
use anyhow::{Context, Result, ensure};
use camino::{Utf8Path, Utf8PathBuf};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, clap::ValueEnum)]
pub(crate) enum Action {
    Inspect,
    Grant,
    Revoke,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub(crate) enum Scope {
    Workspace,
    WorkflowFullAccess,
    /// Allow Muse commands as the local user, with access outside the worktree and to the network.
    UnsandboxedShell,
    #[value(hide = true)]
    WindowsUnsandboxedWorkflow,
    Chat,
    ChatFullAccess,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Grants {
    version: u8,
    root: Utf8PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    repository_identity: Option<String>,
    workspace: bool,
    chat: bool,
    chat_full_access: bool,
    workflow_full_access: BTreeMap<String, String>,
    #[serde(default)]
    unsandboxed_shell: bool,
    // Validate legacy data, but never convert it to permission or write it back.
    #[serde(default, rename = "windows_unsandboxed_workflow", skip_serializing)]
    _retired: BTreeMap<String, String>,
}

fn read(root: &Utf8Path, path: &Utf8Path) -> Result<Grants> {
    let record = read_optional_trust::<Grants>(path)?.unwrap_or_else(|| Grants {
        version: 1,
        root: root.to_owned(),
        ..Default::default()
    });
    let valid = match &record.repository_identity {
        Some(id) => crate::trust_store::repository_identity(root, HarnessKind::Muse)
            .is_ok_and(|expected| expected == *id),
        // Legacy root-bound records stay valid only for a worktree sharing
        // the same canonical common dir; retired Windows grants inside are
        // never converted (see `_retired`).
        None => crate::trust_store::legacy_root_shares_common_dir(root, &record.root),
    };
    ensure!(
        record.version == 1 && valid,
        "Invalid Muse trust record at {path}"
    );
    Ok(record)
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Profiles {
    fingerprints: BTreeMap<String, String>,
    roles: BTreeMap<String, Vec<HarnessRole>>,
}

fn profiles_for_binding(
    binding: &str,
    cfg: &crate::harness_config::ForgraConfig,
) -> Result<Profiles> {
    let mut profiles = Profiles::default();
    for (name, profile) in &cfg.harness_profiles {
        if profile.harness.real_kind() == HarnessKind::Muse
            && profile.approval_policy == Some(ApprovalPolicy::FullAccess)
        {
            let roles: Vec<_> = cfg
                .roles
                .iter()
                .filter(|(role, p)| **role != HarnessRole::Classification && *p == name)
                .map(|(role, _)| *role)
                .collect();
            if !roles.is_empty() {
                profiles.fingerprints.insert(
                    name.clone(),
                    sha256_hex(&serde_json::to_vec(&(binding, name, profile, &roles))?),
                );
                profiles.roles.insert(name.clone(), roles);
            }
        }
    }
    Ok(profiles)
}

fn profiles(root: &Utf8Path, cfg: &crate::harness_config::ForgraConfig) -> Result<Profiles> {
    let identity = crate::trust_store::repository_identity(root, HarnessKind::Muse)?;
    profiles_for_binding(&identity, cfg)
}

impl Scope {
    pub(crate) const ALL: [Self; 5] = [
        Self::Workspace,
        Self::WorkflowFullAccess,
        Self::Chat,
        Self::ChatFullAccess,
        Self::UnsandboxedShell,
    ];
    pub(crate) fn command(self) -> &'static str {
        match self {
            Self::Chat => "chat",
            Self::ChatFullAccess => "chat-full-access",
            Self::WorkflowFullAccess => "workflow-full-access",
            Self::UnsandboxedShell => "unsandboxed-shell",
            Self::Workspace => "workspace",
            Self::WindowsUnsandboxedWorkflow => unreachable!(),
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Workspace => "Trusted workspace (instructions, skills, integrations)",
            Self::WorkflowFullAccess => "Full Access for mapped workflow profiles",
            Self::UnsandboxedShell => "Unsandboxed shell (including Git Review)",
            Self::WindowsUnsandboxedWorkflow => unreachable!(),
            Self::Chat => "Writable chat",
            Self::ChatFullAccess => "Full Access chat",
        }
    }
}
impl Grants {
    pub(crate) fn for_verified_root(root: &Utf8Path) -> Result<Self> {
        read(root, &trust_path(root, HarnessKind::Muse)?)
    }

    pub(crate) fn for_verified_path(root: &Utf8Path, path: &Utf8Path) -> Result<Self> {
        read(root, path)
    }

    pub(crate) fn chat_enabled(&self, full: bool) -> bool {
        self.enabled(chat_scope(full))
    }

    pub(crate) fn enabled(&self, scope: Scope) -> bool {
        match scope {
            Scope::Workspace => self.workspace,
            Scope::WorkflowFullAccess => !self.workflow_full_access.is_empty(),
            Scope::UnsandboxedShell => self.unsandboxed_shell,
            Scope::WindowsUnsandboxedWorkflow => false,
            Scope::Chat => self.chat,
            Scope::ChatFullAccess => self.chat_full_access,
        }
    }
}

fn chat_scope(full: bool) -> Scope {
    if full {
        Scope::ChatFullAccess
    } else {
        Scope::Chat
    }
}

pub(crate) const SHELL_WARNING: &str = "Shell commands run as the local user, can access files outside the worktree and use the network.";

pub(crate) fn status(root: &Utf8Path) -> Result<(String, bool)> {
    let root = crate::git::GitRepo::verified_state_root(root)?;
    let grants = read(&root, &trust_path(&root, HarnessKind::Muse)?)?;
    let cfg = crate::runtime_config::load_validated_forgra_config(&root)?;
    let current = profiles(&root, &cfg)?.fingerprints;
    let legacy = (grants.repository_identity.is_none())
        .then(|| profiles_for_binding(grants.root.as_str(), &cfg).map(|p| p.fingerprints))
        .transpose()?;
    let ready = current.iter().all(|(k, v)| {
        grants.workflow_full_access.get(k) == Some(v)
            || legacy
                .as_ref()
                .is_some_and(|legacy| legacy.get(k) == Some(v))
    });
    Ok((
        format!(
            "workspace trust {}, writable chat {}, Full Access chat {}, workflow Full Access {}, unsandboxed-shell {}",
            grants.workspace,
            grants.chat,
            grants.chat_full_access,
            if current.is_empty() {
                "not configured"
            } else if ready {
                "granted"
            } else {
                "missing or stale"
            },
            grants.unsandboxed_shell
        ),
        ready && grants.chat && grants.unsandboxed_shell,
    ))
}

pub(crate) fn update(root: &Utf8Path, action: Action, scope: Option<Scope>) -> Result<Grants> {
    ensure!(
        scope != Some(Scope::WindowsUnsandboxedWorkflow),
        "windows-unsandboxed-workflow is retired. No authorization transfers. Use forgra trust muse grant unsandboxed-shell or forgra trust muse revoke unsandboxed-shell. {SHELL_WARNING}"
    );
    let root = &crate::git::GitRepo::verified_state_root(root)?;
    let path = trust_path(root, HarnessKind::Muse)?;
    if matches!(action, Action::Inspect) {
        return read(root, &path);
    }
    let _guard = lock_trust(&path, "Muse")?;
    let existed = path.try_exists()?;
    let mut record = read(root, &path)?;
    let before = record.clone();
    record.root = root.clone();
    let scope = scope.context("Specify a Muse trust scope")?;
    let grant = matches!(action, Action::Grant);
    let fingerprints = if grant && scope == Scope::WorkflowFullAccess {
        let cfg = crate::runtime_config::load_validated_forgra_config(root)?;
        let active = profiles(root, &cfg)?.fingerprints;
        ensure!(!active.is_empty(), "No mapped Muse Full Access profiles");
        active
    } else {
        BTreeMap::new()
    };
    record.set(scope, grant, &fingerprints);
    if let Ok(id) = crate::trust_store::repository_identity(root, HarnessKind::Muse) {
        record.repository_identity = Some(id);
    }
    let has_state = record.workspace
        || record.chat
        || record.chat_full_access
        || record.unsandboxed_shell
        || !record.workflow_full_access.is_empty();
    if record != before && (existed || has_state) {
        write_json(&path, &record)?;
    }
    Ok(record)
}

pub(crate) fn revoke_all(root: &Utf8Path) -> Result<(Grants, Utf8PathBuf)> {
    let root = crate::git::GitRepo::verified_state_root(root)?;
    let path = trust_path(&root, HarnessKind::Muse)?;
    let _guard = lock_trust(&path, "Muse")?;
    if path.try_exists()? {
        // Validate before deleting, so corrupt or foreign records stay intact.
        read(&root, &path)?;
        crate::artifacts::remove_file_if_exists(&path)?;
    }
    Ok((
        Grants {
            version: 1,
            root: root.clone(),
            ..Default::default()
        },
        path,
    ))
}

impl Grants {
    fn set(&mut self, scope: Scope, grant: bool, fingerprints: &BTreeMap<String, String>) {
        match scope {
            Scope::Workspace => self.workspace = grant,
            Scope::Chat => self.chat = grant,
            Scope::ChatFullAccess => self.chat_full_access = grant,
            Scope::UnsandboxedShell => self.unsandboxed_shell = grant,
            Scope::WorkflowFullAccess => self.workflow_full_access.clone_from(fingerprints),
            Scope::WindowsUnsandboxedWorkflow => unreachable!(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Policy {
    pub write: bool,
    pub shell: bool,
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
    fn same_mode(&self, current: &Self) -> bool {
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

    pub fn matches_except_sandbox(&self, current: &Self) -> bool {
        self.write == current.write
            && self.shell == current.shell
            && self.trusted == current.trusted
            && self.requested == current.requested
            && self.same_mode(current)
    }

    pub fn can_resume(&self, current: &Self) -> bool {
        self.write == current.write
            && self.shell == current.shell
            && self.trusted == current.trusted
            && self.requested == current.requested
            && self.same_mode(current)
            && (!self.shell || self.unsandboxed == current.unsandboxed)
    }

    /// Whether the resolved write/shell/mode posture is unchanged,
    /// ignoring only repository-grant trust that consent can restore.
    pub fn matches_posture_except_trust(&self, current: &Self) -> bool {
        self.write == current.write
            && self.shell == current.shell
            && self.unsandboxed == current.unsandboxed
            && self.same_mode(current)
            && self.requested == current.requested
    }

    pub(crate) fn recheck(&self, req: &HarnessRequest, chat: bool) -> Result<()> {
        ensure!(resolve(req, chat)? == *self, "Muse authorization changed");
        Ok(())
    }

    // Saved decisions are local. Submission also checks the live request,
    // including its role and any Full Access profile fingerprint.
    pub(crate) fn verify_saved_answer(
        &self,
        cwd: &Utf8Path,
        target: Option<&Utf8Path>,
    ) -> Result<()> {
        if !self.shell {
            return Ok(());
        }
        ensure!(
            self.unsandboxed,
            "This sandboxed Muse request cannot resume. Inspect retained work and retry explicitly."
        );
        let (owner, _) = shell_location(cwd, target)?.context("Missing Muse repository")?;
        let grants = Grants::for_verified_root(&owner)?;
        ensure!(
            grants.unsandboxed_shell,
            "Before answering, review shell access and run forgra trust muse grant unsandboxed-shell in the target repository."
        );
        ensure!(
            !self.write || grants.workspace == self.trusted,
            "Muse workspace trust changed. Inspect retained work before retrying."
        );
        Ok(())
    }

    pub fn audit(&self) -> crate::harness_adapters::approval::Resolution {
        use crate::harness_adapters::{CodexSandboxMode, EffectiveApproval};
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

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Consent {
    root: Utf8PathBuf,
    path: Utf8PathBuf,
    scopes: Vec<Scope>,
    chat: bool,
    common_dir: Utf8PathBuf,
    config: Option<Box<crate::harness_config::ForgraConfig>>,
    policy: Policy,
    role: HarnessRole,
    options: crate::harness_adapters::HarnessOptions,
    profile: Option<String>,
    profiles: Profiles,
}

impl Consent {
    pub(crate) fn question(&self) -> crate::harness_adapters::HarnessUserQuestion {
        let safe = |s: &str| crate::log_redaction::redact_secrets(s).replace(char::is_control, " ");
        let mut question = format!("Muse repository permission\n{}", safe(self.root.as_str()));
        for scope in &self.scopes {
            question.push_str(&format!("\n{} ({})", scope.label(), scope.command()));
        }
        question.push_str(&format!("\n{SHELL_WARNING}"));
        if self.policy.write {
            question.push_str("\nMuse can write files and run shell commands.");
        } else {
            question
                .push_str("\nDirect writes are disabled. Shell commands can still change files.");
        }
        if self.policy.mode == "allowAll" {
            question.push_str("\nFull Access allows tools without further approval.");
        }
        if self.scopes.contains(&Scope::WorkflowFullAccess)
            && let Some(name) = &self.profile
        {
            question.push_str(&format!(
                "\nRequested by {} using {}. Covered profiles:",
                crate::harness_config::role_id(self.role),
                safe(name)
            ));
            for (name, roles) in &self.profiles.roles {
                let roles = roles
                    .iter()
                    .copied()
                    .map(crate::harness_config::role_id)
                    .collect::<Vec<_>>()
                    .join(", ");
                question.push_str(&format!("\n{} — {roles}", safe(name)));
            }
        }
        let workspace = if self.policy.trusted {
            "enabled"
        } else {
            "disabled"
        };
        question.push_str(&format!(
            "\nWorkspace trust for this run is {workspace}. Its grant is independent.\nSaved for this repository. Revoke in Settings or run"
        ));
        for scope in &self.scopes {
            question.push_str(&format!("\nforgra trust muse revoke {}", scope.command()));
        }
        Self::confirmation(question, "Grant permission")
    }

    pub(crate) fn confirmation(
        mut question: String,
        action: &str,
    ) -> crate::harness_adapters::HarnessUserQuestion {
        use crate::harness_adapters::{HarnessQuestionKind, HarnessUserQuestion};
        use crate::workflows::types::UserQuestionOption;
        crate::acp::tag_question_request(&mut question);
        HarnessUserQuestion {
            question,
            kind: HarnessQuestionKind::MuseConsent,
            explain: None,
            restored_indices: vec![1],
            options: [action, "Cancel"]
                .into_iter()
                .map(|label| UserQuestionOption {
                    label: label.into(),
                    description: String::new(),
                    recommended: false,
                })
                .collect(),
        }
    }

    pub(crate) fn grant(self, req: &HarnessRequest) -> Result<()> {
        let _guard = lock_trust(&self.path, "Muse")?;
        let (_, current) = inspect(req, self.chat, true)?;
        let mut current = current.context("Muse permission no longer applicable")?;
        // A concurrent grant can satisfy part of this request. Never add a
        // newly missing scope or overwrite a grant the user did not see.
        let remaining = std::mem::replace(&mut current.scopes, self.scopes.clone());
        ensure!(
            current == self && remaining.iter().all(|scope| self.scopes.contains(scope)),
            "Muse permission changed. Launch again to review it."
        );
        ensure!(
            !req.execution.control.cancellation_token.is_cancelled(),
            "Muse launch cancelled"
        );
        if !remaining.is_empty() {
            let mut record = read(&self.root, &self.path)?;
            for scope in remaining {
                record.set(scope, true, &self.profiles.fingerprints);
            }
            write_json(&self.path, &record)?;
        }
        self.policy.recheck(req, self.chat)
    }
}

pub(crate) fn missing(req: &HarnessRequest, chat: bool) -> Result<Option<Consent>> {
    Ok(inspect(req, chat, true)?.1.filter(|c| !c.scopes.is_empty()))
}

/// Intended policy without requiring grants to already exist.
/// Callers that bundle grant handling (consent) use this to compare
/// specifications before deciding whether replacement is needed.
pub(crate) fn inspect_policy(req: &HarnessRequest, chat: bool) -> Result<Policy> {
    Ok(inspect(req, chat, false)?.0)
}

pub(crate) fn resolve(req: &HarnessRequest, chat: bool) -> Result<Policy> {
    let (policy, decision) = inspect(req, chat, false)?;
    if let Some(request) = decision.filter(|c| !c.scopes.is_empty()) {
        let commands = request
            .scopes
            .iter()
            .map(|s| format!("forgra trust muse grant {}", s.command()))
            .collect::<Vec<_>>()
            .join(" and ");
        anyhow::bail!(
            "Muse repository permission missing or stale. {SHELL_WARNING} Run {commands} in the target repository, then retry."
        );
    }
    Ok(policy)
}

// A task's process directory can be below a managed worktree, or inside
// an independent nested repository that must not inherit the target's grants.
fn shell_location(
    cwd: &Utf8Path,
    target: Option<&Utf8Path>,
) -> Result<Option<(Utf8PathBuf, Utf8PathBuf)>> {
    let (owner, common) = crate::git::GitRepo::verified_chat_location(cwd)?;
    let Some(common) = common else {
        return Ok(None);
    };
    let target = target.context("Muse shell requires a configuration repository")?;
    ensure!(
        target == owner || crate::git::GitRepo::verified_state_root(target)? == owner,
        "Muse repository changed. Verify the target and working directory before retrying."
    );
    Ok(Some((owner, common)))
}

fn inspect(req: &HarnessRequest, chat: bool, consent: bool) -> Result<(Policy, Option<Consent>)> {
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
        && !ws.explanation
        && !ws.diagnostic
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
            )
        );
    let requested = req.options.approval_policy;
    // Interactive Plan and Review keep direct writes disabled, but a
    // Full Access request enables the shell-only posture inside Git.
    let interactive_full = chat
        && !write
        && matches!(req.harness_role, Some(WorkflowPlan | WorkflowReview))
        && requested == Some(ApprovalPolicy::FullAccess)
        && !ws.explanation
        && !ws.diagnostic;
    let mut policy = Policy {
        write,
        shell: write || review || interactive_full,
        trusted: false,
        unsandboxed: true,
        mode: "promptUnmatched".into(),
        requested,
    };
    if interactive_full {
        policy.mode = "allowAll".into();
    }
    if !policy.shell {
        return Ok((policy, None));
    }
    let Some((root, common_dir)) = shell_location(&req.cwd, ws.catalog_root.as_deref())? else {
        ensure!(!write, "Muse shell requires a Git repository");
        policy.shell = false;
        return Ok((policy, None));
    };
    let path = trust_path(&root, HarnessKind::Muse)?;
    let grants = read(&root, &path)?;
    let full = write && requested == Some(ApprovalPolicy::FullAccess);
    if write {
        policy.trusted = grants.workspace;
        // Auto uses provider-native approval only in a verified writable
        // worktree or a normal writable Default chat.
        let native_auto = !ws.local_auto_only && (ws.verified_implementation || chat);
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
    let role = req.harness_role.context("Missing Muse role")?;
    let mut scopes = Vec::new();
    if !grants.unsandboxed_shell {
        scopes.push(Scope::UnsandboxedShell);
    }
    let mut config = (consent || (full && !chat))
        .then(|| crate::runtime_config::load_validated_forgra_config(&root).map(Box::new))
        .transpose()?;
    // Chat verifies inherited approval separately. A single source profile
    // can expand to several role profiles, so an explicit chat override must
    // also be independent of their copies of the inherited approval.
    if chat && let Some(cfg) = &mut config {
        for profile in cfg.harness_profiles.values_mut() {
            profile.approval_policy = None;
        }
    }
    let mut profile = None;
    let mut covered = Profiles::default();
    if chat && write {
        let scope = chat_scope(full);
        if !grants.enabled(scope) {
            scopes.push(scope);
        }
    } else if interactive_full {
        if !grants.enabled(Scope::ChatFullAccess) {
            scopes.push(Scope::ChatFullAccess);
        }
    } else if full {
        let cfg = config.as_deref().context("Missing Muse configuration")?;
        let name = cfg
            .roles
            .get(&role.manual_profile())
            .context("Missing Muse role mapping")?;
        covered = profiles(&root, cfg)?;
        ensure!(
            cfg.harness_profiles.get(name).is_some_and(
                |p| p.harness == HarnessKind::Muse && p.harness_options() == req.options
            ) && covered.fingerprints.contains_key(name),
            "Muse Full Access options differ from the configured profile. Remove overrides or update the mapped Muse profile."
        );
        let legacy_match = if grants.repository_identity.is_none() {
            profiles_for_binding(grants.root.as_str(), cfg)?
                .fingerprints
                .get(name)
                .is_some_and(|legacy| grants.workflow_full_access.get(name) == Some(legacy))
        } else {
            false
        };
        if grants.workflow_full_access.get(name) != covered.fingerprints.get(name) && !legacy_match
        {
            scopes.push(Scope::WorkflowFullAccess);
        }
        profile = Some(name.clone());
    }
    Ok((
        policy.clone(),
        Some(Consent {
            root,
            path,
            scopes,
            chat,
            common_dir,
            config,
            policy,
            role,
            options: req.options.clone(),
            profile,
            profiles: covered,
        }),
    ))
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
        assert!(legacy_local.can_resume(&native));
        assert!(legacy_local.matches_except_sandbox(&native));
        assert!(legacy_local.matches_posture_except_trust(&native));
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
        assert!(!full.can_resume(&restricted));
    }

    #[test]
    fn audit_reason_only_for_unsandboxed_shell() {
        let reason = policy(true, true).audit().reason;
        assert_eq!(reason.as_deref(), Some(SHELL_WARNING));
        let reason = reason.unwrap();
        assert!(!reason.contains("Locally permitted commands may change files without a dialog"));
        assert!(!reason.contains(
            "Muse may run locally permitted commands that change files without a dialog"
        ));
        assert_eq!(policy(true, false).audit().reason, None);
        assert_eq!(policy(false, true).audit().reason, None);
        assert_eq!(policy(false, false).audit().reason, None);
    }
}
