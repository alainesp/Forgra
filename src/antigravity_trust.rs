//! Antigravity permissions are local to this checkout. Configuration alone grants nothing.
//! Antigravity can access files outside the workspace, so repository and
//! Full Access grants are independent explicit scopes.
use crate::{
    artifacts::write_json,
    claude_trust::writable_role,
    harness_adapters::{ApprovalPolicy, HarnessOptions},
    harness_config::{ForgraConfig, load_validated_forgra_config},
    trust_store::{
        lock_trust, read_optional_trust, repository_identity, repository_identity_for_common_dir,
        sha256_hex, trust_path, trust_path_common_dir,
    },
    workflows::types::{HarnessKind, HarnessRole},
};
use anyhow::{Context, Result, ensure};
use camino::{Utf8Path, Utf8PathBuf};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub(crate) const WARNING: &str = "Antigravity can access files outside the workspace. Full Access skips Antigravity permission prompts.";

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub(crate) enum Action {
    Inspect,
    Grant,
    Revoke,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub(crate) enum Scope {
    Repository,
    WorkflowFullAccess,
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
    pub(crate) fn id(self) -> &'static str {
        match self {
            Self::Repository => "repository",
            Self::WorkflowFullAccess => "workflow-full-access",
            Self::ChatFullAccess => "chat-full-access",
            Self::ReviewChatFullAccess => "review-chat-full-access",
        }
    }
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Repository => "Repository trust for writable workflow steps and Default chat",
            Self::WorkflowFullAccess => "Full Access for mapped workflow profiles",
            Self::ChatFullAccess => "Full Access in Default and inside-Git Plan chat",
            Self::ReviewChatFullAccess => "Full Access in inside-Git Review chat",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Grants {
    version: u8,
    repository: String,
    repository_trusted: bool,
    workflow_full_access: BTreeMap<String, String>,
    chat_full_access: bool,
    review_chat_full_access: bool,
}

impl Default for Grants {
    fn default() -> Self {
        Self {
            version: 2,
            repository: String::new(),
            repository_trusted: false,
            workflow_full_access: BTreeMap::new(),
            chat_full_access: false,
            review_chat_full_access: false,
        }
    }
}

fn profiles(repo_identity: &str, cfg: &ForgraConfig) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for (name, profile) in &cfg.harness_profiles {
        if profile.harness.real_kind() != HarnessKind::Antigravity
            || profile.approval_policy != Some(ApprovalPolicy::FullAccess)
        {
            continue;
        }
        let roles: Vec<HarnessRole> = cfg
            .roles
            .iter()
            .filter_map(|(&role, mapped)| (mapped == name && writable_role(role)).then_some(role))
            .collect();
        if roles.is_empty() {
            continue;
        }
        let fingerprint = sha256_hex(
            serde_json::json!([repo_identity, "antigravity", name, profile, roles])
                .to_string()
                .as_bytes(),
        );
        out.insert(name.clone(), fingerprint);
    }
    out
}

impl Grants {
    pub(crate) fn enabled(&self, scope: Scope) -> bool {
        match scope {
            Scope::Repository => self.repository_trusted,
            Scope::WorkflowFullAccess => !self.workflow_full_access.is_empty(),
            Scope::ChatFullAccess => self.chat_full_access,
            Scope::ReviewChatFullAccess => self.review_chat_full_access,
        }
    }

    pub(crate) fn workflow_profiles(&self) -> Vec<String> {
        self.workflow_full_access.keys().cloned().collect()
    }

    pub(crate) fn repository_id(&self) -> &str {
        &self.repository
    }

    /// Workflow authorization for a mutating step. `options` is the final
    /// post-override request; Full Access requires the mapped profile's
    /// exact model/effort/options fingerprint.
    pub(crate) fn require_workflow(
        &self,
        root: &Utf8Path,
        role: HarnessRole,
        options: &HarnessOptions,
    ) -> Result<()> {
        ensure!(
            self.repository_trusted,
            "Antigravity writable workflow steps require repository trust. Run `forgra trust antigravity grant repository` in this repository. {WARNING}"
        );
        if options.full_access_requested() {
            let cfg = load_validated_forgra_config(root)?;
            let name = cfg
                .roles
                .get(&role.manual_profile())
                .context("Missing Antigravity workflow role mapping")?;
            let current = profiles(&self.repository, &cfg);
            let granted = self.workflow_full_access.get(name);
            ensure!(
                current.contains_key(name)
                    && granted == current.get(name)
                    && cfg.harness_profiles[name].harness_options() == *options,
                "Antigravity Full Access requires a matching profile and role grant. Check overrides and run `forgra trust antigravity grant workflow-full-access`. {WARNING}"
            );
        }
        Ok(())
    }

    pub(crate) fn require_chat(&self, full_access: bool, review: bool) -> Result<()> {
        ensure!(
            self.repository_trusted,
            "Antigravity writable chat requires repository trust. Run `forgra trust antigravity grant repository` in this repository. {WARNING}"
        );
        if full_access {
            let scope = if review {
                Scope::ReviewChatFullAccess
            } else {
                Scope::ChatFullAccess
            };
            ensure!(
                self.enabled(scope),
                "Antigravity Full Access chat requires {} trust. Run `forgra trust antigravity grant {}`. {WARNING}",
                scope.label(),
                scope.id()
            );
        }
        Ok(())
    }
}

fn read_record(root: &Utf8Path, path: &Utf8Path) -> Result<Grants> {
    let identity = repository_identity(root, HarnessKind::Antigravity)?;
    read_record_for_identity(path, identity)
}

/// Read at an already-resolved trust path; identity comes from the common
/// directory embedded in the path, with no further Git invocation.
fn read_record_at(path: &Utf8Path) -> Result<Grants> {
    let common = trust_path_common_dir(path)
        .with_context(|| format!("resolving Antigravity trust record at {path}"))?;
    let identity = repository_identity_for_common_dir(&common, HarnessKind::Antigravity);
    read_record_for_identity(path, identity)
}

fn read_record_for_identity(path: &Utf8Path, identity: String) -> Result<Grants> {
    let record: Option<Grants> = read_optional_trust(path)?;
    match record {
        None => Ok(Grants {
            repository: identity,
            ..Default::default()
        }),
        Some(g) => {
            ensure!(
                g.version == 2 && g.repository == identity,
                "Incompatible or misplaced Antigravity trust record at {path}; the record was left untouched"
            );
            Ok(g)
        }
    }
}

pub(crate) fn load(root: &Utf8Path) -> Result<Grants> {
    let root = crate::git::GitRepo::verified_state_root(root)?;
    let path = trust_path(&root, HarnessKind::Antigravity)?;
    read_record(&root, &path)
}

/// Load from an already-resolved trust path for a verified root.
pub(crate) fn load_at(_root: &Utf8Path, path: &Utf8Path) -> Result<Grants> {
    read_record_at(path)
}

pub(crate) fn trusted(root: &Utf8Path) -> bool {
    load(root).is_ok_and(|g| g.repository_trusted)
}

pub(crate) fn update(
    root: &Utf8Path,
    action: Action,
    scope: Option<Scope>,
) -> Result<(Grants, bool, Utf8PathBuf)> {
    let root = crate::git::GitRepo::verified_state_root(root)?;
    let path = trust_path(&root, HarnessKind::Antigravity)?;
    if matches!(action, Action::Inspect) {
        let grants = read_record(&root, &path)?;
        return Ok((grants, false, path));
    }
    let scope = scope.context("Specify an Antigravity trust scope")?;
    let _lock = lock_trust(&path, "Antigravity")?;
    let mut grants = read_record(&root, &path)?;
    let before = grants.clone();
    let grant = matches!(action, Action::Grant);
    let mut profiles_snapshot = BTreeMap::new();
    if grant && scope == Scope::WorkflowFullAccess {
        let cfg = load_validated_forgra_config(&root)?;
        profiles_snapshot = profiles(&grants.repository, &cfg);
        ensure!(
            !profiles_snapshot.is_empty(),
            "No mapped Antigravity Full Access profiles; nothing was written"
        );
    }
    match scope {
        Scope::Repository => grants.repository_trusted = grant,
        Scope::WorkflowFullAccess => {
            grants.workflow_full_access = if grant {
                profiles_snapshot
            } else {
                BTreeMap::new()
            };
            if grant {
                grants.repository_trusted = true;
            }
        }
        Scope::ChatFullAccess => {
            grants.chat_full_access = grant;
            if grant {
                grants.repository_trusted = true;
            }
        }
        Scope::ReviewChatFullAccess => {
            grants.review_chat_full_access = grant;
            if grant {
                grants.repository_trusted = true;
            }
        }
    }
    let written = grants != before;
    if written {
        write_json(&path, &grants)?;
    }
    Ok((grants, written, path))
}

pub(crate) fn revoke_all(root: &Utf8Path) -> Result<(bool, Utf8PathBuf)> {
    let root = crate::git::GitRepo::verified_state_root(root)?;
    let path = trust_path(&root, HarnessKind::Antigravity)?;
    let _lock = lock_trust(&path, "Antigravity")?;
    let existed = path.try_exists()?;
    if existed {
        // Validate before deleting, so corrupt or misplaced records stay intact.
        read_record(&root, &path)?;
        crate::artifacts::remove_file_if_exists(&path)?;
    }
    Ok((existed, path))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::harness_config::parse_forgra_config;

    fn setup() -> Result<(tempfile::TempDir, Utf8PathBuf)> {
        let dir = tempfile::tempdir()?;
        let root = Utf8PathBuf::from_path_buf(dir.path().to_path_buf())
            .map_err(|p| anyhow::anyhow!("non-utf8 {p:?}"))?;
        crate::git::run_git_at(&root, ["init", "-q"])?;
        Ok((dir, root))
    }

    fn write_config(root: &Utf8Path, model: &str) -> Result<()> {
        let cfg_path = crate::harness_config::config_path(root);
        std::fs::create_dir_all(cfg_path.parent().unwrap())?;
        write_json(
            &cfg_path,
            &serde_json::json!({
                "roles": {"implement_medium": "pilot"},
                "harness_profiles": {"pilot": {"harness": "antigravity", "model": model, "approval_policy": "full_access"}}
            }),
        )
    }

    #[test]
    fn inspect_grant_revoke_and_full_access_gating() -> Result<()> {
        let (_dir, root) = setup()?;
        write_config(&root, "exact")?;
        // Inspect never writes.
        let (g, written, path) = update(&root, Action::Inspect, None)?;
        assert!(!written && !g.repository_trusted && !path.try_exists()?);
        // Workflow grant without profiles fails without writing.
        // (Here a profile exists, so first check chat gating.)
        let options = HarnessOptions {
            model: Some("exact".into()),
            approval_policy: Some(ApprovalPolicy::FullAccess),
            ..Default::default()
        };
        assert!(
            g.require_workflow(&root, HarnessRole::ImplementMedium, &options)
                .is_err()
        );
        update(&root, Action::Grant, Some(Scope::Repository))?;
        let (g, ..) = update(&root, Action::Inspect, None)?;
        assert!(g.repository_trusted);
        assert!(
            g.require_workflow(&root, HarnessRole::ImplementMedium, &options)
                .is_err()
        );
        assert!(g.require_chat(true, false).is_err());
        // Granting workflow-full-access implies repository trust on fresh record.
        let (g, written, _) = update(&root, Action::Grant, Some(Scope::WorkflowFullAccess))?;
        assert!(written && g.enabled(Scope::WorkflowFullAccess));
        assert!(
            g.require_workflow(&root, HarnessRole::ImplementMedium, &options)
                .is_ok()
        );
        // Override (different model) rejects.
        let mut overridden = options.clone();
        overridden.model = Some("other".into());
        assert!(
            g.require_workflow(&root, HarnessRole::ImplementMedium, &overridden)
                .is_err()
        );
        // Revoking repository keeps dependent grants stored but inert.
        update(&root, Action::Revoke, Some(Scope::Repository))?;
        let (g, ..) = update(&root, Action::Inspect, None)?;
        assert!(!g.repository_trusted && g.enabled(Scope::WorkflowFullAccess));
        assert!(
            g.require_workflow(&root, HarnessRole::ImplementMedium, &options)
                .is_err()
        );
        // Chat grant implies repository trust.
        let (g, ..) = update(&root, Action::Grant, Some(Scope::ChatFullAccess))?;
        assert!(g.repository_trusted && g.require_chat(true, false).is_ok());
        assert!(g.require_chat(true, true).is_err());
        // Stale profile after config change rejects.
        write_config(&root, "changed")?;
        assert!(
            g.require_workflow(&root, HarnessRole::ImplementMedium, &options)
                .is_err()
        );
        let _ = parse_forgra_config("{}");
        // Revoke all removes the record.
        let (removed, path) = revoke_all(&root)?;
        assert!(removed && !path.try_exists()?);
        Ok(())
    }

    #[test]
    fn workflow_grant_without_profiles_writes_nothing() -> Result<()> {
        let (_dir, root) = setup()?;
        let cfg_path = crate::harness_config::config_path(&root);
        std::fs::create_dir_all(cfg_path.parent().unwrap())?;
        write_json(
            &cfg_path,
            &serde_json::json!({
                "roles": {"implement_medium": "safe"},
                "harness_profiles": {"safe": {"harness": "antigravity", "approval_policy": "auto"}}
            }),
        )?;
        assert!(update(&root, Action::Grant, Some(Scope::WorkflowFullAccess)).is_err());
        let path = trust_path(&root, HarnessKind::Antigravity)?;
        assert!(!path.try_exists()?);
        Ok(())
    }

    #[test]
    fn trust_path_uses_antigravity_not_agy() -> Result<()> {
        let (_dir, root) = setup()?;
        let path = trust_path(&root, HarnessKind::Antigravity)?;
        assert!(
            path.as_str().ends_with("forgra-antigravity-trust.json"),
            "{path}"
        );
        Ok(())
    }
}
