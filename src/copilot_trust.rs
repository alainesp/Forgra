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

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Grants {
    version: u8,
    repository: String,
    profiles: BTreeMap<String, String>,
    chat: Option<String>,
}

fn identity_from_common(common: &Utf8Path) -> String {
    sha256_hex(json!(["copilot", 1, common]).to_string().as_bytes())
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
            if profile.harness != HarnessKind::Copilot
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
    if revoke && !workflow && !chat {
        crate::artifacts::remove_file_if_exists(&path)?;
        return Ok(json!({"repository":false,"path":path}));
    }
    let common = GitRepo::require(&root)?.common_dir()?;
    let repo = identity_from_common(&common);
    let existing = read_at(&root, &common, &path)?;
    ensure!(
        !revoke || existing.is_some(),
        "No Copilot repository grant to revoke"
    );
    let mut grants = existing.unwrap_or_else(|| Grants {
        version: 1,
        repository: repo.clone(),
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
                "No writable Copilot Full Access profiles configured"
            );
        }
        if chat {
            grants.chat = Some(chat_key(&repo, &config));
        }
    }
    write_json(&path, &grants)?;
    Ok(
        json!({"repository":true,"path":path,"workflowFullAccess":grants.profiles.keys().collect::<Vec<_>>(),"chatFullAccess":grants.chat.is_some(),"warning":WARNING}),
    )
}

pub(crate) fn trusted(cwd: &Utf8Path) -> bool {
    GitRepo::verified_state_root(cwd)
        .and_then(|root| read(&root))
        .is_ok_and(|r| r.is_some())
}

pub(crate) fn authorize(
    cwd: &Utf8Path,
    role: Option<HarnessRole>,
    chat: bool,
    options: &HarnessOptions,
) -> Result<String> {
    let root = GitRepo::verified_state_root(cwd)?;
    let grants = read(&root)?.context(
        "Copilot writable execution requires repository trust. Run `forgra trust copilot` in this repository. Shell commands may run unsandboxed",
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
        "Copilot writable execution requires repository trust. Run `forgra trust copilot` in this repository. Shell commands may run unsandboxed",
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
    if !options.full_access_requested() {
        return Ok(grants.repository);
    }
    let config = load_validated_forgra_config(root)?;
    if chat {
        let key = chat_key(&grants.repository, &config);
        ensure!(
            grants.chat.as_ref() == Some(&key),
            "Copilot chat Full Access requires `forgra trust copilot --chat-full-access`"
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
        "Copilot workflow Full Access requires `forgra trust copilot --workflow-full-access` for the current profile"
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
        std::fs::write(trust_path(&root, HarnessKind::Copilot)?, "invalid grant")?;
        update(&root, false, false, true)?;
        assert!(!trusted(&root));
        assert!(!trust_path(&root, HarnessKind::Copilot)?.try_exists()?);
        Ok(())
    }
}
