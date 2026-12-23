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

enum Change {
    TrustRepository,
    GrantAgent,
    ForgetAgent,
}

impl Scope {
    pub fn load(cwd: &Utf8Path, role: HarnessRole, id: Option<&str>) -> Result<Self> {
        let agent = id.map_or(Agent::ProviderDefault, |id| Agent::Named(id.into()));
        agent.validate()?;
        let root = GitRepo::verified_state_root(cwd)?;
        let repo = GitRepo::require(cwd)?;
        let common = repo.common_dir()?;
        let repository = sha256_hex(common.as_str().as_bytes());
        let trust = trust_path(&root, HarnessKind::OpenCode)?;
        let path = trust.with_file_name("forgra-opencode-chat-trust.json");
        let existing = read_trust_record(&trust)?;
        let present = existing.is_some();
        let profile = AgentScope::from_record(
            &root,
            role,
            id,
            trust,
            existing.unwrap_or_else(OpenCodeTrustRecord::empty),
        )?;
        let config = crate::runtime_config::load_repo_launch_config(&repo.root, &root)?;
        let name = config.roles.get(&role);
        let selected = name.and_then(|n| config.harness_profiles.get(n));
        let identity = serde_json::json!([
            profile.launch_id(),
            cwd,
            repository,
            name,
            selected,
            config.model_preset
        ]);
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
    pub fn authorized(&self) -> bool {
        self.repository && (self.profile.trusted() || self.record.agents.contains(&self.agent))
    }
    pub fn needs_confirmation(&self, full: bool) -> bool {
        !self.repository || (full && !self.authorized())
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
            repository_only_locked(path.clone(), None)?;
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
