//! Writable chat consent is independent of CLI/profile acknowledgements.
use super::*;
use crate::git::GitRepo;
use anyhow::ensure;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
enum Agent {
    ProviderDefault,
    Named(String),
}
impl Agent {
    fn validate(&self) -> Result<()> {
        if let Self::Named(id) = self {
            ensure!(
                !id.trim().is_empty()
                    && id.trim() == id
                    && !id.chars().any(char::is_control)
                    && id != "forgra-readonly",
                "Invalid writable OpenCode agent {id:?}"
            );
        }
        Ok(())
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    version: u8,
    repository: String,
    agents: Vec<Agent>,
}

#[derive(Debug)]
pub(crate) struct Scope {
    pub profile: AgentScope,
    pub repository: bool,
    cwd: Utf8PathBuf,
    path: Utf8PathBuf,
    agent: Agent,
    record: Record,
    launch: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum FullAccessGrant {
    Agent,
    Profile(String),
}

/// A queued turn must keep the authorization it was submitted with. An
/// independent grant can authorize a new submission after revocation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Authorization {
    pub id: String,
    dispatch_id: String,
    pub repository: bool,
    grant: Option<FullAccessGrant>,
}

impl Authorization {
    pub fn same_permissions(&self, other: &Self, full: bool) -> bool {
        self.repository == other.repository && (!full || self.grant == other.grant)
    }

    pub fn needs_confirmation(&self, full: bool) -> bool {
        !self.repository || (full && self.grant.is_none())
    }

    pub fn confirm(&mut self, full: bool) {
        self.repository = true;
        if full {
            self.grant = Some(FullAccessGrant::Agent);
        }
    }

    pub fn verify(&self, scope: &Scope, full: bool) -> Result<()> {
        ensure!(
            self.dispatch_id == scope.dispatch_id(),
            "OpenCode repository, role or agent changed. Retry submission."
        );
        ensure!(
            self.repository && scope.repository,
            "OpenCode writable execution requires repository trust"
        );
        if full {
            let trusted = match &self.grant {
                Some(FullAccessGrant::Agent) => scope.record.agents.contains(&scope.agent),
                Some(FullAccessGrant::Profile(id)) => {
                    scope.profile.trusted_fingerprint() == Some(id.as_str())
                }
                None => false,
            };
            ensure!(
                trusted,
                "OpenCode authorization changed. Full Access is not trusted. Retry submission."
            );
        }
        Ok(())
    }
}

enum Change {
    TrustRepository,
    GrantAgent,
    ForgetAgent,
}

impl Scope {
    pub fn load(cwd: &Utf8Path, role: HarnessRole, id: Option<&str>) -> Result<Self> {
        let root = GitRepo::verified_state_root(cwd)?;
        let common = GitRepo::discover_common_dir(cwd)?.context("Missing OpenCode repository")?;
        let config = crate::runtime_config::load_validated_forgra_config(&root)?;
        Self::from_verified(cwd, &root, &common, role, id, config)
    }

    pub(crate) fn from_verified(
        cwd: &Utf8Path,
        root: &Utf8Path,
        common: &Utf8Path,
        role: HarnessRole,
        id: Option<&str>,
        config: ForgraConfig,
    ) -> Result<Self> {
        let trust = trust_path(root, HarnessKind::OpenCode)?;
        Self::from_verified_at(cwd, root, common, &trust, role, id, config)
    }

    pub(crate) fn from_verified_at(
        cwd: &Utf8Path,
        root: &Utf8Path,
        common: &Utf8Path,
        trust: &Utf8Path,
        role: HarnessRole,
        id: Option<&str>,
        config: ForgraConfig,
    ) -> Result<Self> {
        let agent = id.map_or(Agent::ProviderDefault, |id| Agent::Named(id.into()));
        agent.validate()?;
        let repository = sha256_hex(common.as_str().as_bytes());
        let trust = trust.to_path_buf();
        let path = trust.with_file_name("forgra-opencode-chat-trust.json");
        let existing = read_trust_record(&trust)?;
        let present = existing.as_ref().is_some_and(|r| r.repository());
        let preset = config.model_preset;
        let profile = AgentScope::from_record(
            root,
            role,
            id,
            trust,
            existing.unwrap_or_else(OpenCodeTrustRecord::empty),
            config,
        );
        // The profile ID already includes the role, mapped name, settings and agent.
        let identity = serde_json::json!([profile.launch_id(), cwd, repository, preset]);
        let launch = sha256_hex(identity.to_string().as_bytes());
        let mut record: Record = match crate::trust_store::read_optional_trust(&path)? {
            None => Record {
                version: 1,
                repository: repository.clone(),
                agents: vec![],
            },
            Some(value) => value,
        };
        ensure!(
            record.version == 1 && record.repository == repository,
            "Unsupported or foreign OpenCode chat trust record at {path}"
        );
        for entry in &record.agents {
            entry
                .validate()
                .with_context(|| format!("Invalid agent at {path}"))?;
        }
        record.agents.sort();
        ensure!(
            !record.agents.windows(2).any(|p| p[0] == p[1]),
            "Duplicate agent at {path}"
        );
        Ok(Self {
            profile,
            repository: present,
            cwd: cwd.into(),
            path,
            agent,
            record,
            launch,
        })
    }
    pub fn launch_id(&self) -> String {
        self.launch.clone()
    }

    // Consent covers the entire launch. Queued turns retain their submitted
    // settings and recheck the original grant within this execution scope.
    fn dispatch_id(&self) -> String {
        let identity = serde_json::json!([
            self.cwd,
            self.profile.root,
            self.record.repository,
            self.profile.role,
            self.agent,
        ]);
        sha256_hex(identity.to_string().as_bytes())
    }

    pub fn authorization(&self) -> Authorization {
        let grant = if self.record.agents.contains(&self.agent) {
            Some(FullAccessGrant::Agent)
        } else {
            self.profile
                .trusted_fingerprint()
                .map(|id| FullAccessGrant::Profile(id.to_owned()))
        };
        Authorization {
            id: self.launch_id(),
            dispatch_id: self.dispatch_id(),
            repository: self.repository,
            grant,
        }
    }
    #[cfg(test)]
    pub fn authorized(&self) -> bool {
        !self.authorization().needs_confirmation(true)
    }
    pub fn is_authorized_for_full_access(&self) -> bool {
        !self.authorization().needs_confirmation(true)
    }

    pub fn grant(&self, full_access: bool) -> Result<()> {
        self.update(if full_access {
            Change::GrantAgent
        } else {
            Change::TrustRepository
        })
        .map(drop)
    }

    pub fn forget(&self) -> Result<bool> {
        self.update(Change::ForgetAgent)
    }

    // A crash between the two atomic writes leaves only repository consent.
    fn update(&self, change: Change) -> Result<bool> {
        let path = &self.profile.path;
        let _lock = lock_trust(path, "OpenCode")?;
        let mut current = Self::load(&self.cwd, self.profile.role, self.profile.agent.as_deref())?;
        ensure!(
            self.launch == current.launch && self.repository == current.repository,
            "OpenCode repository, profile or agent changed. Retry submission."
        );
        let agents = &mut current.record.agents;
        let found = agents.binary_search(&self.agent);
        if matches!(change, Change::ForgetAgent) {
            let Ok(index) = found else { return Ok(false) };
            agents.remove(index);
            write_json(&current.path, &current.record)?;
            return Ok(true);
        }
        if !current.repository {
            // Restore repository trust without discarding profile snapshots
            // stored while repository trust was revoked.
            let existing = read_trust_record(path)?;
            repository_only_locked(path.clone(), existing)?;
        }
        if matches!(change, Change::GrantAgent)
            && let Err(index) = found
        {
            agents.insert(index, self.agent.clone());
            if let Err(error) = write_json(&current.path, &current.record) {
                if !current.repository {
                    let rollback = (|| -> Result<()> {
                        ensure!(
                            std::fs::read(path)?
                                == serde_json::to_vec_pretty(&OpenCodeTrustRecord::empty())?,
                            "repository trust changed at {path}"
                        );
                        std::fs::remove_file(path)?;
                        Ok(())
                    })();
                    if let Err(rollback) = rollback {
                        bail!("{error:#}. Repository trust rollback failed: {rollback:#}")
                    }
                }
                return Err(error);
            }
        }
        Ok(true)
    }
}

/// Configured Default-chat agent for `ImplementMedium` (its `opencode_agent`,
/// otherwise the provider default) and whether it is authorized.
pub(crate) fn configured_agent_authorized(
    root: &Utf8Path,
    config: &ForgraConfig,
) -> Result<(Option<String>, bool)> {
    let role = HarnessRole::ImplementMedium;
    let agent = crate::harness_config::profile_for_role_or_default(config, role)
        .opencode_agent
        .clone();
    let scope = Scope::load(root, role, agent.as_deref())?;
    Ok((agent, scope.is_authorized_for_full_access()))
}

pub(crate) fn grant_configured_agent_full_access(
    root: &Utf8Path,
    config: &ForgraConfig,
) -> Result<String> {
    let role = HarnessRole::ImplementMedium;
    let agent = crate::harness_config::profile_for_role_or_default(config, role)
        .opencode_agent
        .clone();
    Scope::load(root, role, agent.as_deref())?.grant(true)?;
    Ok(agent.unwrap_or_else(|| "provider-default".to_owned()))
}

pub(crate) fn revoke_configured_agent_full_access(
    root: &Utf8Path,
    config: &ForgraConfig,
) -> Result<bool> {
    let role = HarnessRole::ImplementMedium;
    let agent = crate::harness_config::profile_for_role_or_default(config, role)
        .opencode_agent
        .clone();
    Scope::load(root, role, agent.as_deref())?.forget()
}

/// Stored chat agent grants as display ids (`provider-default` or name).
pub(crate) fn stored_agents(root: &Utf8Path) -> Result<Vec<String>> {
    let root = GitRepo::verified_state_root(root)?;
    let common = GitRepo::discover_common_dir(&root)?.context("Missing OpenCode repository")?;
    let repo_hash = sha256_hex(common.as_str().as_bytes());
    let trust = trust_path(&root, HarnessKind::OpenCode)?;
    let path = trust.with_file_name("forgra-opencode-chat-trust.json");
    let Some(record): Option<Record> = crate::trust_store::read_optional_trust(&path)? else {
        return Ok(Vec::new());
    };
    ensure!(
        record.version == 1 && record.repository == repo_hash,
        "Unsupported or foreign OpenCode chat trust record at {path}"
    );
    Ok(record
        .agents
        .iter()
        .map(|agent| match agent {
            Agent::ProviderDefault => "provider-default".to_owned(),
            Agent::Named(name) => name.clone(),
        })
        .collect())
}

pub(crate) fn revoke_all_chat_agents(root: &Utf8Path) -> Result<(bool, Utf8PathBuf)> {
    let root = GitRepo::verified_state_root(root)?;
    let common = GitRepo::discover_common_dir(&root)?.context("Missing OpenCode repository")?;
    let repo_hash = sha256_hex(common.as_str().as_bytes());
    let trust = trust_path(&root, HarnessKind::OpenCode)?;
    let path = trust.with_file_name("forgra-opencode-chat-trust.json");
    let _lock = lock_trust(&path, "OpenCode chat")?;
    let existed = path.try_exists()?;
    if existed {
        // Validate before deleting, so corrupt or foreign records stay intact.
        let record: Record = crate::trust_store::read_optional_trust(&path)?
            .context("OpenCode chat trust disappeared")?;
        ensure!(
            record.version == 1 && record.repository == repo_hash,
            "Unsupported or foreign OpenCode chat trust record at {path}"
        );
        crate::artifacts::remove_file_if_exists(&path)?;
    }
    Ok((existed, path))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::temp_git_repo;
    const ROLE: HarnessRole = HarnessRole::ImplementMedium;

    #[test]
    fn independent_grants_merge_and_survive_repository_revocation() -> Result<()> {
        let (_temp, root) = temp_git_repo();
        let load = |id| Scope::load(&root, ROLE, id);
        let first = load(None)?;
        first.grant(true)?;
        let build = load(Some("build"))?;
        let default = load(None)?;
        assert!(!build.authorized() && default.authorized());
        assert!(!launch_trust_for_repo(&root).full_access);
        build.grant(true)?;
        default.forget()?;
        assert!(!load(None)?.authorized());
        assert!(load(Some("build"))?.authorized());
        std::fs::remove_file(&build.profile.path)?;
        assert!(!load(Some("build"))?.authorized());
        load(None)?.grant(false)?;
        assert!(load(Some("build"))?.authorized());
        Ok(())
    }

    #[test]
    fn granting_chat_after_repository_revocation_preserves_workflow_snapshots() -> Result<()> {
        let (_temp, root) = temp_git_repo();
        crate::artifacts::write_json(
            crate::harness_config::config_path(&root),
            &serde_json::json!({
                "roles": {"implement_medium": "build"},
                "harness_profiles": {
                    "build": {"harness": "opencode", "approval_policy": "full_access"}
                }
            }),
        )?;
        let config = crate::harness_config::load_validated_forgra_config(&root)?;
        trust_opencode_config(&root, &config)?;
        assert!(revoke_opencode_repository(&root)?);
        assert!(evaluate_opencode_trust(&root, &config)?.has_untrusted_full_access());

        Scope::load(&root, ROLE, Some("build"))?.grant(true)?;
        assert!(!evaluate_opencode_trust(&root, &config)?.has_untrusted_full_access());
        assert!(Scope::load(&root, ROLE, Some("build"))?.authorized());
        Ok(())
    }

    #[test]
    fn strict_chat_records_fail_closed() -> Result<()> {
        let (_temp, root) = temp_git_repo();
        let load = || Scope::load(&root, ROLE, None);
        let scope = load()?;
        for id in ["", "forgra-readonly", "bad\nagent"] {
            assert!(Scope::load(&root, ROLE, Some(id)).is_err());
        }
        let mut value = serde_json::to_value(&scope.record)?;
        for (field, bad) in [
            ("version", serde_json::json!(3)),
            ("unknown", serde_json::json!(true)),
            ("repository", serde_json::json!("foreign")),
            (
                "agents",
                serde_json::json!(["ProviderDefault", "ProviderDefault"]),
            ),
            ("agents", serde_json::json!([{"Named":""}])),
        ] {
            value[field] = bad;
            write_json(&scope.path, &value)?;
            let before = std::fs::read(&scope.path)?;
            assert!(scope.grant(true).is_err());
            assert_eq!(before, std::fs::read(&scope.path)?);
            assert!(!scope.profile.path.exists());
            value = serde_json::to_value(&scope.record)?;
        }
        Ok(())
    }

    #[test]
    fn combined_grant_rolls_back_only_new_trust() -> Result<()> {
        let (_temp, root) = temp_git_repo();
        let load = || Scope::load(&root, ROLE, None);
        let scope = load()?;
        let busy = lock_trust(&scope.profile.path, "OpenCode")?;
        assert!(scope.grant(true).is_err());
        drop(busy);
        let path = scope.path.clone();
        let _guard = crate::artifacts::set_before_persist_fault_hook(move |p| {
            ensure!(p != path.as_std_path(), "injected chat failure");
            Ok(())
        });
        assert!(format!("{:#}", scope.grant(true).unwrap_err()).contains("injected"));
        assert!(!scope.profile.path.exists());
        scope.grant(false)?;
        assert!(load()?.grant(true).is_err());
        assert!(load()?.repository);
        assert!(!load()?.authorized());
        Ok(())
    }

    #[test]
    fn chat_grant_survives_profile_edits_but_rejects_foreign_records() -> Result<()> {
        let (_temp, root) = crate::test_support::temp_git_repo();
        let (_other, other) = crate::test_support::temp_git_repo();
        let load = |cwd: &Utf8Path| Scope::load(cwd, HarnessRole::ImplementMedium, Some("build"));
        let first = load(&root)?;
        first.grant(true)?;
        let config = crate::harness_config::config_path(&root);
        std::fs::create_dir_all(config.parent().unwrap())?;
        std::fs::write(
            config,
            r#"{"roles":{"implement_medium":"new"},"harness_profiles":{"new":{"harness":"opencode","model":"provider/other","approval_policy":"auto"}}}"#,
        )?;
        let fresh = load(&root)?;
        assert_ne!(first.launch_id(), fresh.launch_id());
        assert!(fresh.authorized());
        let foreign = load(&other)?;
        let bytes = std::fs::read(&first.path)?;
        std::fs::write(&foreign.path, &bytes)?;
        assert!(foreign.grant(true).is_err());
        assert_eq!(std::fs::read(&foreign.path)?, bytes);
        assert!(!foreign.profile.path.exists());
        Ok(())
    }
}
