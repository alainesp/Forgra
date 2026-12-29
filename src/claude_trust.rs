//! Claude permissions are local to this checkout. Configuration alone grants nothing.
use crate::{
    artifacts::write_json,
    harness_adapters::{ApprovalPolicy, HarnessOptions},
    harness_config::ForgraConfig,
    trust_store::{lock_trust, read_optional_trust, sha256_hex, trust_path},
    workflows::types::{HarnessKind, HarnessRole},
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

#[derive(Debug, Clone, Copy, clap::ValueEnum)]
pub(crate) enum Scope {
    #[value(alias = "workspace")]
    Repository,
    WorkflowFullAccess,
    #[value(alias = "default-chat-full-access")]
    ChatFullAccess,
    ReviewChatFullAccess,
}

impl Scope {
    pub(crate) const ALL: [Self; 4] = [
        Self::Repository,
        Self::WorkflowFullAccess,
        Self::ChatFullAccess,
        Self::ReviewChatFullAccess,
    ];
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Repository => "Project code, writable runs and Review shell (can change files)",
            Self::WorkflowFullAccess => "Full Access for mapped workflow profiles",
            Self::ChatFullAccess => "Full Access in Default chat",
            Self::ReviewChatFullAccess => "Full Access in Review chat (shell can change checkout)",
        }
    }
}

#[derive(Default, Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Grants {
    version: u8,
    root: Utf8PathBuf,
    pub repository: bool,
    workflow_full_access: BTreeMap<String, String>,
    chat_full_access: bool,
    review_chat_full_access: bool,
}

pub(crate) fn writable_role(role: HarnessRole) -> bool {
    use HarnessRole::*;
    matches!(
        role.manual_profile(),
        ImplementLow
            | ImplementMedium
            | ImplementHigh
            | ImplementXHigh
            | Refactor
            | ConflictResolution
    )
}

pub(crate) fn review_role(role: HarnessRole) -> bool {
    use HarnessRole::*;
    matches!(
        role.manual_profile(),
        ReviewLow | ReviewMedium | ReviewHigh | ReviewXHigh
    )
}

fn profiles(root: &Utf8Path, cfg: &ForgraConfig) -> Result<BTreeMap<String, String>> {
    let mut profiles = BTreeMap::new();
    for (name, profile) in &cfg.harness_profiles {
        if profile.harness != HarnessKind::Claude
            || profile.approval_policy != Some(ApprovalPolicy::FullAccess)
        {
            continue;
        }
        let roles: Vec<_> = cfg
            .roles
            .iter()
            .filter_map(|(&role, profile)| {
                (profile == name && (writable_role(role) || review_role(role))).then_some(role)
            })
            .collect();
        if !roles.is_empty() {
            profiles.insert(
                name.clone(),
                sha256_hex(&serde_json::to_vec(&(root, name, profile, roles))?),
            );
        }
    }
    Ok(profiles)
}

impl Grants {
    pub(crate) fn enabled(&self, scope: Scope) -> bool {
        match scope {
            Scope::Repository => self.repository,
            Scope::WorkflowFullAccess => !self.workflow_full_access.is_empty(),
            Scope::ChatFullAccess => self.chat_full_access,
            Scope::ReviewChatFullAccess => self.review_chat_full_access,
        }
    }

    pub(crate) fn require_full(
        &self,
        role: HarnessRole,
        options: &HarnessOptions,
        chat: bool,
    ) -> Result<()> {
        ensure!(
            writable_role(role) || review_role(role),
            "Claude Code Full Access is unavailable for inspection"
        );
        if chat {
            let scope = if review_role(role) {
                Scope::ReviewChatFullAccess
            } else {
                Scope::ChatFullAccess
            };
            ensure!(
                self.enabled(scope),
                "Claude Code requires independent {} trust. Use Settings or `forgra trust claude`",
                scope.label()
            );
        } else {
            let cfg = crate::runtime_config::load_validated_forgra_config(&self.root)?;
            let name = cfg
                .roles
                .get(&role.manual_profile())
                .context("Missing Claude Code workflow role mapping")?;
            let current = profiles(&self.root, &cfg)?;
            ensure!(
                current.contains_key(name)
                    && current.get(name) == self.workflow_full_access.get(name)
                    && cfg.harness_profiles[name].harness_options() == *options,
                "Claude Code Full Access requires a matching profile and role grant. Check overrides and run `forgra trust claude grant workflow-full-access`"
            );
        }
        Ok(())
    }
}

pub(crate) fn update(root: &Utf8Path, action: Action, scope: Option<Scope>) -> Result<Grants> {
    let root = crate::git::GitRepo::require(root)?.root;
    let path = trust_path(&root, HarnessKind::Claude)?;
    let inspect = matches!(action, Action::Inspect);
    if inspect {
        return inspect_at(&root, &path);
    }
    let _lock = lock_trust(&path, "Claude Code")?;
    let mut grants = read_grants_at(&root, &path)?;
    let grant = matches!(action, Action::Grant);
    match scope.context("Specify a Claude Code trust scope")? {
        Scope::Repository => grants.repository = grant,
        Scope::ChatFullAccess => grants.chat_full_access = grant,
        Scope::ReviewChatFullAccess => grants.review_chat_full_access = grant,
        Scope::WorkflowFullAccess => {
            grants.workflow_full_access = if grant {
                let cfg = crate::runtime_config::load_validated_forgra_config(&root)?;
                let active = profiles(&root, &cfg)?;
                ensure!(
                    !active.is_empty(),
                    "No mapped Claude Code Full Access profiles"
                );
                active
            } else {
                BTreeMap::new()
            };
        }
    }
    write_json(&path, &grants)?;
    Ok(grants)
}

fn read_grants_at(root: &Utf8Path, path: &Utf8Path) -> Result<Grants> {
    let grants = read_optional_trust::<Grants>(path)?.unwrap_or_else(|| Grants {
        root: root.to_owned(),
        version: 1,
        ..Default::default()
    });
    ensure!(
        grants.version == 1 && grants.root == root,
        "Invalid Claude Code trust record at {path}"
    );
    Ok(grants)
}

pub(crate) fn inspect_at(root: &Utf8Path, path: &Utf8Path) -> Result<Grants> {
    read_grants_at(root, path)
}

/// Display-only Claude repository trust check from an already-resolved
/// context. Authorization paths still use fresh discovery.
pub(crate) fn repository_trusted_with_context(context: &crate::git::RepoContext) -> Result<bool> {
    let path = context.trust_path(HarnessKind::Claude);
    Ok(inspect_at(&context.root, &path)?.repository)
}
