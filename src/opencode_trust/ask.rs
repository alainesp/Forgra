//! Consent for the managed read-only agent only. Never used by launch_trust_for_repo.
use super::*;
use crate::harness_config::{
    load_validated_forgra_config, profile_for_role_or_default, profile_name_for_role_or_default,
};
use crate::task_options::TaskOptions;
use crate::trust_store::read_trust_json;
use anyhow::ensure;

const ROLE: HarnessRole = HarnessRole::WorkflowAsk;
pub(crate) const INSTRUCTIONS: &str = "OpenCode Ask Full Access requires trust. In the target repository open the Ask step menu, select Trust Full Access, then retry.";

#[derive(Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Consent {
    version: u8,
    fingerprint: String,
    granted: bool,
}

#[derive(Clone, Debug)]
pub(crate) struct Scope {
    pub root: Utf8PathBuf,
    pub profile: String,
    pub agent: Option<String>,
    provider: HarnessKind,
    path: Utf8PathBuf,
    fingerprint: String,
    legacy: bool,
}

pub(crate) fn saved_full_access(options: &TaskOptions) -> bool {
    if options.diagnostic.is_some() {
        return false;
    }
    options
        .harness_override_for_step("ask")
        .and_then(|step| step.approval_policy)
        .or_else(|| match options.role_override(ROLE) {
            Some(profile) => profile.approval_policy,
            None => options.profile_approvals.get(&ROLE).copied().flatten(),
        })
        == Some(ApprovalPolicy::FullAccess)
}

pub(crate) fn uses_opencode(options: &TaskOptions, default: HarnessKind) -> bool {
    options
        .harness_override_for_step("ask")
        .filter(|step| step.manual())
        .and_then(|step| step.harness)
        .unwrap_or(default)
        .real_kind()
        == HarnessKind::OpenCode
}

impl Scope {
    pub fn load(target: &Utf8Path) -> Result<Self> {
        let repo = crate::git::GitRepo::require(target)?;
        let config = load_validated_forgra_config(&repo.root)?;
        Self::from_config(repo, &config)
    }

    pub fn for_launch(target: &Utf8Path, options: &TaskOptions) -> Result<Option<Self>> {
        if options.diagnostic.is_some() {
            return Ok(None);
        }
        let repo = crate::git::GitRepo::require(target)?;
        let config = load_validated_forgra_config(&repo.root)?;
        let profile = options
            .role_override(ROLE)
            .cloned()
            .unwrap_or_else(|| profile_for_role_or_default(&config, ROLE));
        let step = options.harness_override_for_step("ask");
        let policy = step
            .and_then(|step| step.approval_policy)
            .or(profile.approval_policy);
        if !uses_opencode(options, profile.harness) || policy != Some(ApprovalPolicy::FullAccess) {
            return Ok(None);
        }
        Self::from_config(repo, &config).map(Some)
    }

    fn from_config(repo: crate::git::GitRepo, config: &ForgraConfig) -> Result<Self> {
        let common_dir = repo.common_dir()?;
        let path = trust_path(&repo.root, HarnessKind::OpenCode)?;
        Self::from_location(repo.root, common_dir, path, config)
    }

    fn from_location(
        root: Utf8PathBuf,
        common_dir: Utf8PathBuf,
        path: Utf8PathBuf,
        config: &ForgraConfig,
    ) -> Result<Self> {
        let profile = profile_name_for_role_or_default(config, ROLE);
        let base = profile_for_role_or_default(config, ROLE);
        let tui = crate::runtime_config::tui_document::read_strict(&root)?;
        let step = tui
            .as_ref()
            .and_then(|doc| doc.workflow_overrides.get("ask"))
            .and_then(|steps| steps.get("ask"));
        let provider = step.and_then(|s| s.harness).unwrap_or(base.harness);
        let policy = step
            .and_then(|s| s.approval_policy)
            .or(base.approval_policy);
        let roles: Vec<_> = config
            .roles
            .iter()
            .filter(|(role, name)| !role.read_only_role() && **name == profile)
            .collect();
        let legacy = full_access_profiles(config)
            .get(&profile)
            .is_some_and(|(hash, roles)| {
                roles.contains(&ROLE)
                    && read_trust_record(&path)
                        .ok()
                        .flatten()
                        .is_some_and(|record| {
                            record.repository()
                                && record.full_access
                                && record.full_access_profiles.get(&profile) == Some(hash)
                        })
            });
        let identity = serde_json::json!({
            "repository": common_dir,
            "profile": profile,
            "roles": roles,
            "provider": base.harness,
            "policy": base.approval_policy,
            "step_provider": provider,
            "step_policy": policy,
            "agent": base.opencode_agent,
            "scope": "opencode/ask/forgra-readonly/full_access",
        });
        Ok(Self {
            root,
            profile,
            agent: base.opencode_agent,
            provider: base.harness,
            path: path.with_file_name("forgra-opencode-ask-trust.json"),
            fingerprint: sha256_hex(identity.to_string().as_bytes()),
            legacy: legacy
                && provider.real_kind() == HarnessKind::OpenCode
                && policy == Some(ApprovalPolicy::FullAccess),
        })
    }

    fn read_consent(&self) -> Result<Option<Consent>> {
        self.parse_consent().with_context(|| {
            format!(
                "Cannot verify {}. Restore a compatible record or move it aside, then select Trust Full Access in the Ask step menu.",
                self.path
            )
        })
    }

    fn parse_consent(&self) -> Result<Option<Consent>> {
        let Some(value) = read_trust_json(&self.path)? else {
            return Ok(None);
        };
        let record: Consent = serde_json::from_value(value)
            .with_context(|| format!("Invalid OpenCode Ask consent at {}", self.path))?;
        ensure!(
            record.version == TRUST_VERSION,
            "Unsupported OpenCode Ask consent at {}",
            self.path
        );
        Ok(Some(record))
    }

    pub fn trusted(&self, checkout: bool) -> Result<bool> {
        if let Some(record) = self.read_consent()?
            && record.fingerprint == self.fingerprint
        {
            // Ask consent is a dependent grant: repository revocation leaves
            // it stored but inert until repository trust is re-granted.
            return Ok(record.granted && crate::opencode_trust::repo_is_trusted(&self.root));
        }
        Ok(!checkout && self.legacy && crate::opencode_trust::repo_is_trusted(&self.root))
    }

    pub fn set(&self, granted: bool) -> Result<()> {
        let _lock = lock_trust(&self.path, "OpenCode Ask")?;
        let existing = self.read_consent()?;
        let current = Self::load(&self.root)?;
        ensure!(
            self.fingerprint == current.fingerprint && self.path == current.path,
            "Ask profile changed. Reopen the Ask step menu."
        );
        if existing.as_ref().is_some_and(|record| {
            record.fingerprint == self.fingerprint && record.granted == granted
        }) {
            if granted {
                crate::opencode_trust::trust_opencode_repository_only(&self.root)?;
            }
            return Ok(());
        }
        if granted {
            // Granting Ask Full Access also records base repository trust.
            crate::opencode_trust::trust_opencode_repository_only(&self.root)?;
        }
        // A negative decision also suppresses fallback to pre-existing profile trust.
        write_json(
            &self.path,
            &Consent {
                version: TRUST_VERSION,
                fingerprint: self.fingerprint.clone(),
                granted,
            },
        )
    }
}

pub(crate) fn require(target: &Utf8Path, checkout: bool) -> Result<()> {
    ensure!(
        Scope::load(target)
            .and_then(|scope| scope.trusted(checkout))
            .context(INSTRUCTIONS)?,
        "{INSTRUCTIONS}"
    );
    Ok(())
}

pub(crate) fn validate_existing(target: &Utf8Path) -> Result<()> {
    Scope::load(target)?.read_consent().map(drop)
}

pub(crate) fn remove_existing(target: &Utf8Path) -> Result<bool> {
    let Some(repo) = crate::git::GitRepo::discover(target)? else {
        return Ok(false);
    };
    let scope = Scope::load(&repo.root)?;
    if !scope.path.try_exists()? {
        return Ok(false);
    }
    scope.read_consent()?;
    crate::artifacts::remove_file_if_exists(&scope.path)?;
    Ok(true)
}

pub(crate) fn revoke_existing(target: &Utf8Path) -> Result<()> {
    revoke_if(target, |_| true)
}

pub(crate) fn revoke_if(
    target: &Utf8Path,
    should_revoke: impl FnOnce(HarnessKind) -> bool,
) -> Result<()> {
    let Some(repo) = crate::git::GitRepo::discover(target)? else {
        return Ok(());
    };
    let scope = Scope::load(&repo.root)?;
    if should_revoke(scope.provider) && (scope.path.try_exists()? || scope.legacy) {
        scope.set(false)?;
    }
    Ok(())
}

pub(crate) fn workflow_trusted(target: &Utf8Path, config: &ForgraConfig) -> bool {
    let profile = profile_for_role_or_default(config, ROLE);
    profile.harness.real_kind() == HarnessKind::OpenCode
        && profile.approval_policy == Some(ApprovalPolicy::FullAccess)
        && crate::git::GitRepo::require(target)
            .and_then(|repo| Scope::from_config(repo, config))
            .and_then(|scope| scope.trusted(false))
            .unwrap_or(false)
}

/// Display-only Ask trust check using the workspace context.
pub(crate) fn workflow_trusted_with_context(
    context: &crate::git::RepoContext,
    config: &ForgraConfig,
) -> bool {
    let profile = profile_for_role_or_default(config, ROLE);
    if profile.harness.real_kind() != HarnessKind::OpenCode
        || profile.approval_policy != Some(ApprovalPolicy::FullAccess)
    {
        return false;
    }
    Scope::from_location(
        context.root.clone(),
        context.common_dir.clone(),
        context.trust_path(HarnessKind::OpenCode),
        config,
    )
    .and_then(|scope| scope.trusted(false))
    .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::harness_config::update_role_profile;
    use crate::test_support::temp_git_repo;
    use std::fs;

    #[test]
    fn ask_consent_is_inert_while_repository_trust_is_revoked() -> Result<()> {
        let (_temp, root) = temp_git_repo();
        write_json(
            crate::harness_config::config_path(&root),
            &serde_json::json!({
                "roles": {"ask": "helper"},
                "harness_profiles": {
                    "helper": {"harness": "opencode", "approval_policy": "full_access"}
                }
            }),
        )?;
        let config = load_validated_forgra_config(&root)?;
        trust_opencode_config(&root, &config)?;
        let scope = Scope::load(&root)?;
        scope.set(true)?;
        assert!(scope.trusted(false)?);
        revoke_opencode_repository(&root)?;
        assert!(!scope.trusted(false)?);
        trust_opencode_repository_only(&root)?;
        assert!(scope.trusted(false)?);
        Ok(())
    }

    #[test]
    fn opencode_ask_consent_is_scoped_and_fails_closed() -> Result<()> {
        let (_temp, root) = temp_git_repo();
        let (_other, other) = temp_git_repo();
        for dir in [&root, &other] {
            update_role_profile(dir, ROLE, |p| {
                p.harness = HarnessKind::OpenCode;
                p.approval_policy = Some(ApprovalPolicy::FullAccess);
            })?;
        }
        let scope = Scope::load(&root)?;
        assert_eq!(
            scope.path.file_name(),
            Some("forgra-opencode-ask-trust.json")
        );
        assert!(require(&root, false).is_err());
        scope.set(true)?;
        require(&root, true)?;
        assert!(launch_trust_for_repo(&root).repository);
        fs::copy(&scope.path, Scope::load(&other)?.path)?;
        assert!(require(&other, true).is_err());
        update_role_profile(&root, ROLE, |p| {
            p.model = Some("opencode/alt".into());
            p.effort = Some("high".into());
        })?;
        require(&root, true)?;
        update_role_profile(&root, ROLE, |p| p.opencode_agent = Some("review".into()))?;
        assert!(scope.set(true).is_err());
        assert!(require(&root, false).is_err());
        Scope::load(&root)?.set(true)?;
        update_role_profile(&root, ROLE, |p| {
            p.approval_policy = Some(ApprovalPolicy::Auto)
        })?;
        assert!(require(&root, true).is_err());
        fs::write(&scope.path, "unreadable")?;
        assert!(
            require(&root, false)
                .unwrap_err()
                .to_string()
                .contains("Ask step menu")
        );
        assert_eq!(fs::read_to_string(scope.path)?, "unreadable");
        Ok(())
    }

    #[test]
    fn opencode_ask_reloads_step_permissions_and_preserves_unknown_records() -> Result<()> {
        let (_temp, root) = temp_git_repo();
        update_role_profile(&root, ROLE, |p| {
            p.harness = HarnessKind::OpenCode;
            p.approval_policy = Some(ApprovalPolicy::FullAccess);
        })?;
        trust_opencode_config(&root, &load_validated_forgra_config(&root)?)?;
        let save = |step| {
            crate::runtime_config::tui_document::update_workflow_overrides(
                &root,
                Some(serde_json::json!({"ask":{"ask":step}})),
            )
        };
        let scope = Scope::load(&root)?;
        scope.set(true)?;
        save(serde_json::json!({"model":"opencode/alt","effort":"high"}))?;
        require(&root, true)?;
        for step in [
            serde_json::json!({"approval_policy":"auto"}),
            serde_json::json!({"harness":"codex"}),
        ] {
            save(step)?;
            assert!(require(&root, false).is_err());
            assert!(require(&root, true).is_err());
            assert!(scope.set(true).is_err());
        }
        let current = Scope::load(&root)?;
        for invalid in [
            "bad json",
            r#"{"version":2,"fingerprint":"future","granted":true}"#,
        ] {
            fs::write(&current.path, invalid)?;
            assert!(current.trusted(false).is_err());
            assert!(current.set(true).is_err());
            assert!(revoke_existing(&root).is_err());
            assert_eq!(fs::read_to_string(&current.path)?, invalid);
        }
        Ok(())
    }

    #[test]
    fn opencode_ask_revocation_survives_shared_explain_edits_and_reset() -> Result<()> {
        for follow_ask in [false, true] {
            let (_temp, root) = temp_git_repo();
            write_json(
                crate::harness_config::config_path(&root),
                &serde_json::json!({
                    "roles": {"ask": "shared", "explain": "shared"},
                    "harness_profiles": {"shared": {
                        "harness": "opencode", "approval_policy": "full_access"
                    }}
                }),
            )?;
            trust_opencode_config(&root, &load_validated_forgra_config(&root)?)?;
            require(&root, false)?;
            let scope = Scope::load(&root)?;
            scope.set(false)?;
            if follow_ask {
                crate::harness_config::follow_ask(&root)?;
            } else {
                update_role_profile(&root, HarnessRole::Explain, |p| {
                    p.model = Some("opencode/alt".into());
                })?;
            }
            assert!(require(&root, false).is_err());
            scope.set(true)?;
            require(&root, true)?;
        }
        Ok(())
    }

    #[test]
    fn opencode_ask_profile_only_grants_workflows_until_confirmed() -> Result<()> {
        let (_temp, root) = temp_git_repo();
        update_role_profile(&root, ROLE, |p| {
            p.harness = HarnessKind::OpenCode;
            p.approval_policy = Some(ApprovalPolicy::FullAccess);
        })?;
        let config = load_validated_forgra_config(&root)?;
        let legacy = trust_opencode_config(&root, &config)?.trust_path;
        let before = fs::read(&legacy)?;
        let scope = Scope::load(&root)?;
        require(&root, false)?;
        assert!(!scope.path.exists());
        assert!(require(&root, true).is_err());
        scope.set(true)?;
        require(&root, true)?;
        revoke_existing(&root)?;
        assert!(require(&root, false).is_err());
        assert!(require(&root, true).is_err());
        assert_eq!(fs::read(legacy)?, before);
        Ok(())
    }
}
