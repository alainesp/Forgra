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

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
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
    pub(crate) fn id(self) -> &'static str {
        Grants::scope_id(self)
    }
}

#[derive(Default, Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Grants {
    version: u8,
    root: Utf8PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    repository_identity: Option<String>,
    pub repository: bool,
    workflow_full_access: BTreeMap<String, String>,
    chat_full_access: bool,
    review_chat_full_access: bool,
}

impl Grants {
    fn identity_valid(&self, root: &Utf8Path) -> bool {
        match &self.repository_identity {
            Some(id) => crate::trust_store::repository_identity(root, HarnessKind::Claude)
                .is_ok_and(|expected| &expected == id),
            None => crate::trust_store::legacy_root_shares_common_dir(root, &self.root),
        }
    }
    /// Identity check for a read at an already-resolved trust path. New
    /// records verify against the common directory embedded in the path
    /// without spawning Git; legacy root-bound records need that spawn only
    /// when the stored root differs (a linked worktree of the same repo).
    fn identity_valid_at(&self, root: &Utf8Path, path: &Utf8Path) -> bool {
        match &self.repository_identity {
            Some(id) => crate::trust_store::trust_path_common_dir(path).is_some_and(|common| {
                crate::trust_store::repository_identity_for_common_dir(&common, HarnessKind::Claude)
                    == *id
            }),
            None => {
                self.root == root
                    || crate::trust_store::legacy_root_shares_common_dir(root, &self.root)
            }
        }
    }
    fn bind_identity(&mut self, root: &Utf8Path) {
        if let Ok(id) = crate::trust_store::repository_identity(root, HarnessKind::Claude) {
            self.repository_identity = Some(id);
        }
    }
    pub(crate) fn scope_id(scope: Scope) -> &'static str {
        match scope {
            Scope::Repository => "repository",
            Scope::WorkflowFullAccess => "workflow-full-access",
            Scope::ChatFullAccess => "chat-full-access",
            Scope::ReviewChatFullAccess => "review-chat-full-access",
        }
    }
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

fn profiles_for_binding(binding: &str, cfg: &ForgraConfig) -> Result<BTreeMap<String, String>> {
    let mut profiles = BTreeMap::new();
    for (name, profile) in &cfg.harness_profiles {
        if profile.harness.real_kind() != HarnessKind::Claude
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
                sha256_hex(&serde_json::to_vec(&(binding, name, profile, roles))?),
            );
        }
    }
    Ok(profiles)
}

fn profiles(root: &Utf8Path, cfg: &ForgraConfig) -> Result<BTreeMap<String, String>> {
    let identity = crate::trust_store::repository_identity(root, HarnessKind::Claude)?;
    profiles_for_binding(&identity, cfg)
}

fn legacy_profiles(root: &Utf8Path, cfg: &ForgraConfig) -> Result<BTreeMap<String, String>> {
    profiles_for_binding(root.as_str(), cfg)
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
            self.repository,
            "Claude Code needs explicit repository trust. Run `forgra trust claude grant repository` in the target repository"
        );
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
            let legacy = (self.repository_identity.is_none())
                .then(|| legacy_profiles(&self.root, &cfg))
                .transpose()?;
            let granted = self.workflow_full_access.get(name);
            ensure!(
                current.contains_key(name)
                    && (current.get(name) == granted
                        || legacy
                            .as_ref()
                            .is_some_and(|legacy| legacy.get(name) == granted))
                    && cfg.harness_profiles[name].harness_options() == *options,
                "Claude Code Full Access requires a matching profile and role grant. Check overrides and run `forgra trust claude grant workflow-full-access`"
            );
        }
        Ok(())
    }
}

fn read_grants(root: &Utf8Path, path: &Utf8Path) -> Result<Grants> {
    let grants = read_optional_trust::<Grants>(path)?.unwrap_or_else(|| Grants {
        root: root.to_owned(),
        version: 1,
        ..Default::default()
    });
    ensure!(
        grants.version == 1 && grants.identity_valid(root),
        "Invalid Claude Code trust record at {path}"
    );
    Ok(grants)
}

pub(crate) fn update(root: &Utf8Path, action: Action, scope: Option<Scope>) -> Result<Grants> {
    let root = crate::git::GitRepo::require(root)?.root;
    let path = trust_path(&root, HarnessKind::Claude)?;
    let inspect = matches!(action, Action::Inspect);
    if inspect {
        return inspect_at(&root, &path);
    }
    let _lock = lock_trust(&path, "Claude Code")?;
    let existed = path.try_exists()?;
    let mut grants = read_grants_at(&root, &path)?;
    let before = grants.clone();
    grants.root = root.clone();
    let grant = matches!(action, Action::Grant);
    match scope.context("Specify a Claude Code trust scope")? {
        Scope::Repository => grants.repository = grant,
        Scope::ChatFullAccess => {
            grants.chat_full_access = grant;
            if grant {
                grants.repository = true;
            }
        }
        Scope::ReviewChatFullAccess => {
            grants.review_chat_full_access = grant;
            if grant {
                grants.repository = true;
            }
        }
        Scope::WorkflowFullAccess => {
            grants.workflow_full_access = if grant {
                let cfg = crate::runtime_config::load_validated_forgra_config(&root)?;
                let active = profiles(&root, &cfg)?;
                ensure!(
                    !active.is_empty(),
                    "No mapped Claude Code Full Access profiles"
                );
                grants.repository = true;
                active
            } else {
                BTreeMap::new()
            };
        }
    }
    grants.bind_identity(&root);
    let has_state = grants.repository
        || grants.chat_full_access
        || grants.review_chat_full_access
        || !grants.workflow_full_access.is_empty();
    if grants != before && (existed || has_state) {
        write_json(&path, &grants)?;
    }
    Ok(grants)
}

fn read_grants_at(root: &Utf8Path, path: &Utf8Path) -> Result<Grants> {
    let grants = read_optional_trust::<Grants>(path)?.unwrap_or_else(|| Grants {
        root: root.to_owned(),
        version: 1,
        ..Default::default()
    });
    ensure!(
        grants.version == 1 && grants.identity_valid_at(root, path),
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

pub(crate) fn revoke_all(root: &Utf8Path) -> Result<(Grants, Utf8PathBuf)> {
    let root = crate::git::GitRepo::require(root)?.root;
    let path = trust_path(&root, HarnessKind::Claude)?;
    let _lock = lock_trust(&path, "Claude Code")?;
    if path.try_exists()? {
        // Validate before deleting, so corrupt or foreign records stay intact.
        read_grants(&root, &path)?;
        crate::artifacts::remove_file_if_exists(&path)?;
    }
    Ok((
        Grants {
            root: root.clone(),
            version: 1,
            ..Default::default()
        },
        path,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::harness_adapters::ApprovalPolicy;

    #[test]
    fn repository_revocation_makes_full_access_inert_and_corrupt_records_stay_untouched()
    -> Result<()> {
        let (_temp, root) = crate::test_support::temp_git_repo();
        let cfg_path = crate::harness_config::config_path(&root);
        std::fs::create_dir_all(cfg_path.parent().unwrap())?;
        crate::artifacts::write_json(
            &cfg_path,
            &serde_json::json!({
                "roles": {"implement_medium": "pilot"},
                "harness_profiles": {
                    "pilot": {"harness": "claude", "model": "claude-sonnet-4-6", "approval_policy": "full_access"}
                }
            }),
        )?;
        update(&root, Action::Grant, Some(Scope::ChatFullAccess))?;
        let options = HarnessOptions {
            model: Some("claude-sonnet-4-6".into()),
            approval_policy: Some(ApprovalPolicy::FullAccess),
            ..Default::default()
        };
        update(&root, Action::Grant, Some(Scope::WorkflowFullAccess))?;
        let current = update(&root, Action::Inspect, None)?;
        current.require_full(HarnessRole::ImplementMedium, &options, true)?;
        current.require_full(HarnessRole::ImplementMedium, &options, false)?;

        update(&root, Action::Revoke, Some(Scope::Repository))?;
        let revoked = update(&root, Action::Inspect, None)?;
        assert!(!revoked.repository);
        assert!(revoked.chat_full_access && !revoked.workflow_full_access.is_empty());
        assert!(
            revoked
                .require_full(HarnessRole::ImplementMedium, &options, true)
                .is_err()
        );
        assert!(
            revoked
                .require_full(HarnessRole::ImplementMedium, &options, false)
                .is_err()
        );

        let path = trust_path(&root, HarnessKind::Claude)?;
        std::fs::write(&path, "invalid")?;
        assert!(update(&root, Action::Inspect, None).is_err());
        assert!(revoke_all(&root).is_err());
        assert_eq!(std::fs::read_to_string(&path)?, "invalid");
        Ok(())
    }
}
