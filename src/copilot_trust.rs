//! Copilot permissions are local to the repository and never part of portable preferences.
use crate::artifacts::write_json;
use crate::git::GitRepo;
use crate::harness_adapters::{ApprovalPolicy, HarnessOptions};
use crate::harness_config::{ForgraConfig, load_validated_forgra_config};
use crate::trust_store::{lock_trust, read_optional_trust, sha256_hex, trust_path};
use crate::workflows::types::{HarnessKind, HarnessRole};
use anyhow::{Context, Result, ensure};
use camino::Utf8Path;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::BTreeMap;

pub(crate) const WARNING: &str = "Copilot uses your CLI sandbox configuration. Shell commands may run unsandboxed and project configuration can run code.";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Grants {
    version: u8,
    repository: String,
    #[serde(default = "default_true")]
    repository_trusted: bool,
    profiles: BTreeMap<String, String>,
    chat: Option<String>,
}

fn identity_from_common(common: &Utf8Path) -> String {
    sha256_hex(json!(["copilot", 1, common]).to_string().as_bytes())
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Scope {
    Repository,
    WorkflowFullAccess,
    ChatFullAccess,
}

impl Scope {
    pub(crate) const ALL: [Self; 3] = [
        Self::Repository,
        Self::WorkflowFullAccess,
        Self::ChatFullAccess,
    ];
    pub(crate) fn id(self) -> &'static str {
        match self {
            Self::Repository => "repository",
            Self::WorkflowFullAccess => "workflow-full-access",
            Self::ChatFullAccess => "chat-full-access",
        }
    }
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Repository => "Repository trust for writable Copilot sessions",
            Self::WorkflowFullAccess => "Full Access for mapped workflow profiles",
            Self::ChatFullAccess => "Full Access in Default chat",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Action {
    Inspect,
    Grant,
    Revoke,
}

fn read_at(_root: &Utf8Path, common: &Utf8Path, path: &Utf8Path) -> Result<Option<Grants>> {
    let record: Option<Grants> = read_optional_trust(path)?;
    if let Some(g) = &record {
        ensure!(
            g.version == 1 && g.repository == identity_from_common(common),
            "Incompatible or misplaced Copilot authorization at {path}"
        );
    }
    Ok(record)
}

fn read(root: &Utf8Path) -> Result<Option<Grants>> {
    let common = GitRepo::require(root)?.common_dir()?;
    let path = trust_path(root, HarnessKind::Copilot)?;
    read_at(root, &common, &path)
}

fn profiles(repo: &str, config: &ForgraConfig) -> BTreeMap<String, String> {
    config
        .harness_profiles
        .iter()
        .filter_map(|(name, profile)| {
            if profile.harness.real_kind() != HarnessKind::Copilot
                || profile.approval_policy != Some(ApprovalPolicy::FullAccess)
            {
                return None;
            }
            let roles: Vec<_> = config
                .roles
                .iter()
                .filter_map(|(role, n)| (n == name && !restricted(*role)).then_some(role))
                .collect();
            (!roles.is_empty()).then(|| {
                (
                    name.clone(),
                    sha256_hex(
                        json!([repo, "workflow", name, profile, roles])
                            .to_string()
                            .as_bytes(),
                    ),
                )
            })
        })
        .collect()
}

pub(crate) fn restricted(role: HarnessRole) -> bool {
    use HarnessRole::*;
    role.is_review()
        || matches!(
            role,
            WorkflowAsk | Explain | Classification | WorkflowPlan | Replan
        )
}

fn chat_key(repo: &str, config: &ForgraConfig) -> String {
    let role = HarnessRole::ImplementMedium;
    sha256_hex(
        json!([
            repo,
            "copilot",
            "chat",
            "full_access",
            config.roles.get(&role),
            crate::harness_config::profile_for_role_or_default(config, role)
        ])
        .to_string()
        .as_bytes(),
    )
}

pub(crate) fn update(
    cwd: &Utf8Path,
    workflow: bool,
    chat: bool,
    revoke: bool,
) -> Result<serde_json::Value> {
    let root = GitRepo::verified_state_root(cwd)?;
    let path = trust_path(&root, HarnessKind::Copilot)?;
    let _lock = lock_trust(&path, "Copilot")?;
    let common = GitRepo::require(&root)?.common_dir()?;
    let repo = identity_from_common(&common);
    let existing = read_at(&root, &common, &path)?;
    if revoke && !workflow && !chat {
        // `read_at` validated the identity first; corrupt or foreign records are
        // left untouched and fail closed.
        if existing.is_some() {
            crate::artifacts::remove_file_if_exists(&path)?;
        }
        return Ok(json!({"repository":false,"path":path}));
    }
    ensure!(
        !revoke || existing.is_some(),
        "No Copilot repository grant to revoke"
    );
    let before = existing.clone();
    let mut grants = existing.unwrap_or_else(|| Grants {
        version: 1,
        repository: repo.clone(),
        repository_trusted: true,
        profiles: BTreeMap::new(),
        chat: None,
    });
    if revoke {
        if workflow {
            grants.profiles.clear();
        }
        if chat {
            grants.chat = None;
        }
    } else if workflow || chat {
        let config = load_validated_forgra_config(&root)?;
        if workflow {
            grants.profiles = profiles(&repo, &config);
            ensure!(
                !grants.profiles.is_empty(),
                "No writable Copilot Full Access profiles configured; nothing was written"
            );
        }
        if chat {
            grants.chat = Some(chat_key(&repo, &config));
        }
        grants.repository_trusted = true;
    } else if !revoke {
        grants.repository_trusted = true;
    }
    if before.as_ref() != Some(&grants) {
        write_json(&path, &grants)?;
    }
    Ok(
        json!({"repository":grants.repository_trusted,"path":path,"workflowFullAccess":grants.profiles.keys().collect::<Vec<_>>(),"chatFullAccess":grants.chat.is_some(),"warning":WARNING}),
    )
}

pub(crate) fn trusted(cwd: &Utf8Path) -> bool {
    GitRepo::verified_state_root(cwd)
        .and_then(|root| read(&root))
        .is_ok_and(|r| r.as_ref().is_some_and(|g| g.repository_trusted))
}

pub(crate) fn snapshot(cwd: &Utf8Path) -> Option<Grants> {
    GitRepo::verified_state_root(cwd)
        .and_then(|root| read(&root))
        .ok()
        .flatten()
}

impl Grants {
    pub(crate) fn enabled(&self, scope: Scope) -> bool {
        match scope {
            Scope::Repository => self.repository_trusted,
            Scope::WorkflowFullAccess => self.repository_trusted && !self.profiles.is_empty(),
            Scope::ChatFullAccess => self.repository_trusted && self.chat.is_some(),
        }
    }
    pub(crate) fn workflow_profiles(&self) -> Vec<String> {
        self.profiles.keys().cloned().collect()
    }
    pub(crate) fn chat_stored(&self) -> bool {
        self.chat.is_some()
    }
}

/// Unified scoped update. Returns (value-for-json, written).
pub(crate) fn update_scoped(
    cwd: &Utf8Path,
    action: Action,
    scope: Scope,
) -> Result<(serde_json::Value, bool)> {
    if matches!(action, Action::Inspect) {
        let root = GitRepo::verified_state_root(cwd)?;
        let grants = read(&root)?;
        let value = match &grants {
            Some(g) => json!({
                "repository": g.repository_trusted,
                "path": trust_path(&root, HarnessKind::Copilot)?,
                "workflowFullAccess": g.profiles.keys().collect::<Vec<_>>(),
                "chatFullAccess": g.chat.is_some(),
                "warning": WARNING,
            }),
            None => {
                json!({"repository":false,"path":trust_path(&root, HarnessKind::Copilot)?,"workflowFullAccess":[],"chatFullAccess":false,"warning":WARNING})
            }
        };
        return Ok((value, false));
    }
    let grant = matches!(action, Action::Grant);
    match scope {
        Scope::Repository => {
            if grant {
                // update(false,false,false) creates/trusts the record.
                let root = GitRepo::verified_state_root(cwd)?;
                let before = read(&root)?;
                let value = update(cwd, false, false, false)?;
                let written = read(&root)? != before;
                Ok((value, written))
            } else {
                // Revoke only the base grant; dependents stay stored inert.
                let root = GitRepo::verified_state_root(cwd)?;
                let path = trust_path(&root, HarnessKind::Copilot)?;
                let _lock = lock_trust(&path, "Copilot")?;
                let mut grants = match read(&root)? {
                    Some(g) => g,
                    None => {
                        return Ok((
                            json!({"repository":false,"path":path,"workflowFullAccess":[],"chatFullAccess":false,"warning":WARNING}),
                            false,
                        ));
                    }
                };
                let written = grants.repository_trusted;
                if written {
                    grants.repository_trusted = false;
                    write_json(&path, &grants)?;
                }
                Ok((
                    json!({"repository":false,"path":path,"workflowFullAccess":grants.profiles.keys().collect::<Vec<_>>(),"chatFullAccess":grants.chat.is_some(),"warning":WARNING}),
                    written,
                ))
            }
        }
        Scope::WorkflowFullAccess | Scope::ChatFullAccess => {
            let root = GitRepo::verified_state_root(cwd)?;
            let before = read(&root)?;
            if !grant && before.is_none() {
                let path = trust_path(&root, HarnessKind::Copilot)?;
                return Ok((
                    json!({"repository":false,"path":path,"workflowFullAccess":[],"chatFullAccess":false,"warning":WARNING}),
                    false,
                ));
            }
            let value = update(
                cwd,
                scope == Scope::WorkflowFullAccess,
                scope == Scope::ChatFullAccess,
                !grant,
            )?;
            let written = read(&root)? != before;
            Ok((value, written))
        }
    }
}

pub(crate) fn revoke_all(cwd: &Utf8Path) -> Result<(serde_json::Value, bool)> {
    let root = GitRepo::verified_state_root(cwd)?;
    let before = read(&root)?;
    if before.is_none() {
        let path = trust_path(&root, HarnessKind::Copilot)?;
        return Ok((
            json!({"repository":false,"path":path,"workflowFullAccess":[],"chatFullAccess":false,"warning":WARNING}),
            false,
        ));
    }
    let value = update(cwd, false, false, true)?;
    let written = read(&root)? != before;
    Ok((value, written))
}

pub(crate) fn authorize(
    cwd: &Utf8Path,
    role: Option<HarnessRole>,
    chat: bool,
    options: &HarnessOptions,
) -> Result<String> {
    let root = GitRepo::verified_state_root(cwd)?;
    let grants = read(&root)?.context(
        "Copilot writable execution requires repository trust. Run `forgra trust copilot grant repository` in this repository. Shell commands may run unsandboxed",
    )?;
    authorize_with_grants(&root, grants, role, chat, options)
}

pub(crate) fn authorize_at(
    root: &Utf8Path,
    common: &Utf8Path,
    trust_path: &Utf8Path,
    role: Option<HarnessRole>,
    chat: bool,
    options: &HarnessOptions,
) -> Result<String> {
    let grants = read_at(root, common, trust_path)?.context(
        "Copilot writable execution requires repository trust. Run `forgra trust copilot grant repository` in this repository. Shell commands may run unsandboxed",
    )?;
    authorize_with_grants(root, grants, role, chat, options)
}

fn authorize_with_grants(
    root: &Utf8Path,
    grants: Grants,
    role: Option<HarnessRole>,
    chat: bool,
    options: &HarnessOptions,
) -> Result<String> {
    ensure!(
        grants.repository_trusted,
        "Copilot writable execution requires repository trust. Run `forgra trust copilot grant repository` in this repository. Shell commands may run unsandboxed"
    );
    if !options.full_access_requested() {
        return Ok(grants.repository);
    }
    let config = load_validated_forgra_config(root)?;
    if chat {
        let key = chat_key(&grants.repository, &config);
        ensure!(
            grants.chat.as_ref() == Some(&key),
            "Copilot chat Full Access requires `forgra trust copilot grant chat-full-access`"
        );
        return Ok(key);
    }
    let role = role
        .filter(|r| !restricted(*r))
        .context("Copilot Full Access requires a writable workflow role")?;
    let name = config
        .roles
        .get(&role.manual_profile())
        .context("Copilot Full Access requires a mapped role")?;
    let expected = profiles(&grants.repository, &config);
    let key = expected
        .get(name)
        .context("Copilot Full Access requires a matching Full Access profile")?;
    ensure!(
        grants.profiles.get(name) == Some(key),
        "Copilot workflow Full Access requires `forgra trust copilot grant workflow-full-access` for the current profile"
    );
    let profile = &config.harness_profiles[name];
    ensure!(
        profile.model == options.model && profile.effort == options.effort,
        "Copilot Full Access selection differs from its authorized profile"
    );
    Ok(key.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn repository_chat_and_workflow_authorizations_are_independent() -> Result<()> {
        let (_t, root) = crate::test_support::temp_utf8_dir();
        crate::git::run_git_at(&root, ["init", "-q"])?;
        let cfg = crate::harness_config::config_path(&root);
        std::fs::create_dir_all(cfg.parent().unwrap())?;
        let configure = |model: &str| {
            write_json(
                &cfg,
                &json!({"roles":{"implement_medium":"pilot"},"harness_profiles":{"pilot":{"harness":"copilot","model":model,"approval_policy":"full_access"}}}),
            )
        };
        configure("exact")?;
        let options = HarnessOptions {
            model: Some("exact".into()),
            approval_policy: Some(ApprovalPolicy::FullAccess),
            ..Default::default()
        };
        let check = |chat| authorize(&root, Some(HarnessRole::ImplementMedium), chat, &options);
        assert!(authorize(&root, None, false, &HarnessOptions::default()).is_err());
        update(&root, false, false, false)?;
        assert!(authorize(&root, None, false, &HarnessOptions::default()).is_ok());
        assert!(check(true).is_err() && check(false).is_err());
        update(&root, true, false, false)?;
        assert!(check(true).is_err() && check(false).is_ok());
        update(&root, false, true, false)?;
        assert!(check(true).is_ok() && check(false).is_ok());
        configure("changed")?;
        assert!(check(true).is_err() && check(false).is_err());
        std::fs::write(&cfg, "invalid config")?;
        update(&root, true, false, true)?;
        configure("exact")?;
        assert!(check(true).is_ok() && check(false).is_err());
        let path = trust_path(&root, HarnessKind::Copilot)?;
        std::fs::write(&path, "invalid grant")?;
        // Corrupt records remain untouched and fail closed.
        assert!(update(&root, false, false, true).is_err());
        assert!(!trusted(&root));
        assert_eq!(std::fs::read_to_string(&path)?, "invalid grant");
        Ok(())
    }
}
