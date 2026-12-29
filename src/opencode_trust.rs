use anyhow::{Context, Result, bail};
use camino::{Utf8Path, Utf8PathBuf};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

use crate::artifacts::write_json;
use crate::harness_adapters::ApprovalPolicy;
use crate::harness_config::{ForgraConfig, parse_harness_role, role_id};
use crate::trust_store::{lock_trust, sha256_hex, trust_path};
use crate::workflows::types::{HarnessKind, HarnessRole};

pub(crate) mod ask;
pub(crate) mod chat;

const TRUST_VERSION: u8 = 1;
pub(crate) const UNTRUSTED_OPENCODE_WARNING_PREFIX: &str =
    "untrusted repository OpenCode project configuration";
pub(crate) const UNTRUSTED_OPENCODE_WARNING_SUFFIX: &str =
    " disabled; run `forgra trust opencode grant repository` from this repository to include it";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct OpenCodeTrustRecord {
    version: u8,
    /// `None` is a legacy record whose presence granted repository trust.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    repository_trusted: Option<bool>,
    #[serde(default)]
    full_access: bool,
    #[serde(default)]
    full_access_profiles: BTreeMap<String, String>,
}

impl OpenCodeTrustRecord {
    fn repository(&self) -> bool {
        self.repository_trusted.unwrap_or(true)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenCodeTrustEvaluation {
    pub trust_path: Utf8PathBuf,
    pub repository_trusted: bool,
    pub warnings: Vec<String>,
    pub untrusted_full_access_profiles: BTreeSet<String>,
    pub affected_roles: BTreeSet<HarnessRole>,
}

impl OpenCodeTrustEvaluation {
    pub fn has_untrusted_full_access(&self) -> bool {
        !self.untrusted_full_access_profiles.is_empty()
    }

    pub fn affects_role(&self, role: HarnessRole) -> bool {
        self.affected_roles.contains(&role)
    }

    pub fn role_warning(&self, role: HarnessRole) -> Option<String> {
        self.affects_role(role)
            .then(|| untrusted_opencode_warning(Some(role), &self.trust_path))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct OpenCodeTrustCommandReport {
    pub trust_path: Utf8PathBuf,
    pub repository_trusted: bool,
    pub full_access: bool,
    pub full_access_profiles: Vec<String>,
    pub written: bool,
    pub dangerous_entries: Vec<String>,
}

impl OpenCodeTrustCommandReport {
    fn trusted(
        trust_path: Utf8PathBuf,
        record: &OpenCodeTrustRecord,
        written: bool,
        dangerous_entries: Vec<String>,
    ) -> Self {
        Self {
            trust_path,
            repository_trusted: true,
            full_access: record.full_access,
            full_access_profiles: record.full_access_profiles.keys().cloned().collect(),
            written,
            dangerous_entries,
        }
    }
}

impl OpenCodeTrustRecord {
    fn trusts_profile(&self, name: &str, fingerprint: &str) -> bool {
        self.repository()
            && self.full_access
            && self.full_access_profiles.get(name).map(String::as_str) == Some(fingerprint)
    }

    fn empty() -> Self {
        // A freshly created record is a repository-only grant.
        Self {
            version: TRUST_VERSION,
            repository_trusted: Some(true),
            full_access: false,
            full_access_profiles: BTreeMap::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct OpenCodeLaunchTrust {
    pub repository: bool,
    pub full_access: bool,
}

pub fn trust_path_for_repo(repo_root: &Utf8Path) -> Result<Utf8PathBuf> {
    let root = crate::git::GitRepo::discover(repo_root)
        .ok()
        .flatten()
        .map(|repo| repo.root)
        .unwrap_or_else(|| repo_root.to_owned());
    trust_path(&root, HarnessKind::OpenCode)
}

fn read_trust_record(path: &Utf8Path) -> Result<Option<OpenCodeTrustRecord>> {
    let Some(record): Option<OpenCodeTrustRecord> =
        crate::trust_store::read_optional_trust(path)
            .with_context(|| format!("parsing OpenCode trust acknowledgement at {path}"))?
    else {
        return Ok(None);
    };
    if record.version != TRUST_VERSION {
        bail!("unsupported OpenCode trust record version at {path}");
    }
    Ok(Some(record))
}

fn full_access_profiles(config: &ForgraConfig) -> BTreeMap<String, (String, Vec<HarnessRole>)> {
    let mut profiles = BTreeMap::<String, (String, Vec<HarnessRole>)>::new();
    for (name, profile) in &config.harness_profiles {
        if profile.harness.real_kind() != HarnessKind::OpenCode
            || profile.approval_policy != Some(ApprovalPolicy::FullAccess)
        {
            continue;
        }
        let roles = config
            .roles
            .iter()
            .filter_map(|(role, profile_name)| {
                (!role.read_only_role() && profile_name == name).then_some(*role)
            })
            .collect::<Vec<_>>();
        if roles.is_empty() {
            continue;
        }
        let mut value = serde_json::json!({
            "version": 1,
            "name": name,
            "approval_policy": "full_access",
            "roles": roles,
        });
        if let Some(agent) = &profile.opencode_agent {
            value["agent"] = serde_json::json!(agent);
        }
        let fingerprint = sha256_hex(value.to_string().as_bytes());
        profiles.insert(name.clone(), (fingerprint, roles));
    }
    profiles
}

fn dangerous_entries(profiles: &BTreeMap<String, (String, Vec<HarnessRole>)>) -> Vec<String> {
    let mut entries = profiles
        .keys()
        .map(|name| format!("OpenCode profile '{name}' sets approval_policy=full_access"))
        .collect::<Vec<_>>();
    let mut role_entries = profiles
        .iter()
        .flat_map(|(name, (_, roles))| roles.iter().map(move |role| (*role, name.clone())))
        .collect::<Vec<_>>();
    role_entries.sort();
    entries.extend(role_entries.into_iter().map(|(role, name)| {
        format!(
            "role '{}' maps to dangerous OpenCode profile '{name}'",
            role_id(role)
        )
    }));
    entries
}

// Inherited policies use the configured profile, independently of writable
// chat grants and any agent override in the composer.
#[allow(dead_code)]
pub(crate) fn trusted_role_fingerprint(
    root: &Utf8Path,
    config: &ForgraConfig,
    role: HarnessRole,
) -> Result<Option<String>> {
    let path = trust_path_for_repo(root)?;
    trusted_role_fingerprint_at(&path, config, role)
}

pub(crate) fn trusted_role_fingerprint_at(
    path: &Utf8Path,
    config: &ForgraConfig,
    role: HarnessRole,
) -> Result<Option<String>> {
    let Some(name) = config.roles.get(&role) else {
        return Ok(None);
    };
    let Some((fingerprint, _)) = full_access_profiles(config).remove(name) else {
        return Ok(None);
    };
    let record = read_trust_record(path).ok().flatten();
    Ok(record
        .filter(|r| r.trusts_profile(name, &fingerprint))
        .map(|_| fingerprint))
}

pub fn evaluate_opencode_trust(
    repo_root: &Utf8Path,
    config: &ForgraConfig,
) -> Result<OpenCodeTrustEvaluation> {
    let trust_path = trust_path_for_repo(repo_root)?;
    evaluate_opencode_trust_at(trust_path, config)
}

/// Display evaluation using a trust path resolved from the workspace context.
/// Authorization paths continue to resolve the repository freshly.
pub(crate) fn evaluate_opencode_trust_at(
    trust_path: Utf8PathBuf,
    config: &ForgraConfig,
) -> Result<OpenCodeTrustEvaluation> {
    let record = read_trust_record(&trust_path).ok().flatten();
    let repository_trusted = record.as_ref().is_some_and(|r| r.repository());
    let profiles = full_access_profiles(config);
    let mut untrusted = BTreeSet::new();
    let mut affected_roles = BTreeSet::new();
    for (name, (fingerprint, roles)) in &profiles {
        let trusted = record
            .as_ref()
            .is_some_and(|record| record.trusts_profile(name, fingerprint));
        if !trusted {
            untrusted.insert(name.clone());
            affected_roles.extend(roles.iter().copied());
        }
    }
    let mut warnings = Vec::new();
    if !repository_trusted {
        warnings.push(format!(
            "{UNTRUSTED_OPENCODE_WARNING_PREFIX}{UNTRUSTED_OPENCODE_WARNING_SUFFIX}"
        ));
    } else if !untrusted.is_empty() {
        warnings.push(untrusted_opencode_warning(None, &trust_path));
    }
    Ok(OpenCodeTrustEvaluation {
        trust_path,
        repository_trusted,
        warnings,
        untrusted_full_access_profiles: untrusted,
        affected_roles,
    })
}

pub fn gate_repo_opencode_config(
    repo_root: &Utf8Path,
    config: ForgraConfig,
) -> Result<(ForgraConfig, OpenCodeTrustEvaluation)> {
    let evaluation = evaluate_opencode_trust(repo_root, &config)?;
    let mut gated = config;
    // Evaluation only includes mapped OpenCode profiles requesting Full Access.
    for name in &evaluation.untrusted_full_access_profiles {
        if let Some(profile) = gated.harness_profiles.get_mut(name) {
            profile.approval_policy = Some(ApprovalPolicy::AskUser);
        }
    }
    Ok((gated, evaluation))
}

pub fn sync_opencode_profile_trust(
    repo_root: &Utf8Path,
    config: &ForgraConfig,
    profile_name: &str,
) -> Result<bool> {
    let should_trust = config
        .harness_profiles
        .get(profile_name)
        .is_some_and(|profile| {
            profile.harness.real_kind() == HarnessKind::OpenCode
                && profile.approval_policy == Some(ApprovalPolicy::FullAccess)
        });
    if should_trust {
        trust_opencode_full_access(repo_root, config, profile_name)
    } else {
        revoke_opencode_profile_trust(repo_root, profile_name)
    }
}

pub fn repo_is_trusted(repo_root: &Utf8Path) -> bool {
    launch_trust_for_repo(repo_root).repository
}

pub(crate) fn repo_is_trusted_at(trust_path: &Utf8Path) -> bool {
    read_trust_record(trust_path)
        .ok()
        .flatten()
        .is_some_and(|record| record.repository())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AgentScope {
    pub root: Utf8PathBuf,
    pub role: HarnessRole,
    pub agent: Option<String>,
    pub name: Option<String>,
    profile: Option<crate::harness_config::HarnessProfile>,
    fingerprint: Option<String>,
    path: Utf8PathBuf,
    record: OpenCodeTrustRecord,
}

impl AgentScope {
    pub fn load(cwd: &Utf8Path, role: HarnessRole, agent: Option<&str>) -> Result<Self> {
        let root = crate::git::GitRepo::verified_state_root(cwd).with_context(|| {
            format!(
                "OpenCode at {cwd}, role {}, agent {}. Select a valid Git working directory",
                role_id(role),
                agent.unwrap_or("Provider default")
            )
        })?;
        Self::at_root(&root, role, agent).with_context(|| format!(
            "OpenCode in {root}, role {}, agent {}. Check Settings or run `forgra trust opencode` in this repository",
            role_id(role), agent.unwrap_or("Provider default")
        ))
    }

    pub(crate) fn at_root(root: &Utf8Path, role: HarnessRole, agent: Option<&str>) -> Result<Self> {
        let config = crate::harness_config::load_validated_forgra_config(root)?;
        Self::for_config(root, role, agent, config)?
            .context("OpenCode writable execution requires repository trust")
    }

    pub(crate) fn for_config(
        root: &Utf8Path,
        role: HarnessRole,
        agent: Option<&str>,
        config: ForgraConfig,
    ) -> Result<Option<Self>> {
        let path = trust_path(root, HarnessKind::OpenCode)?;
        Self::for_config_at(root, &path, role, agent, config)
    }

    pub(crate) fn for_config_at(
        root: &Utf8Path,
        path: &Utf8Path,
        role: HarnessRole,
        agent: Option<&str>,
        config: ForgraConfig,
    ) -> Result<Option<Self>> {
        Ok(read_trust_record(path)?
            .filter(|record| record.repository())
            .map(|record| Self::from_record(root, role, agent, path.to_owned(), record, config)))
    }

    fn from_record(
        root: &Utf8Path,
        role: HarnessRole,
        agent: Option<&str>,
        path: Utf8PathBuf,
        record: OpenCodeTrustRecord,
        mut config: ForgraConfig,
    ) -> Self {
        let name = config.roles.get(&role).cloned();
        let profile = name
            .as_ref()
            .and_then(|n| config.harness_profiles.get(n))
            .cloned();
        let agent = agent.map(str::to_owned);
        let fingerprint = name.as_ref().and_then(|n| {
            config
                .harness_profiles
                .get_mut(n)?
                .opencode_agent
                .clone_from(&agent);
            full_access_profiles(&config).remove(n).map(|entry| entry.0)
        });
        Self {
            root: root.to_owned(),
            role,
            agent,
            name,
            profile,
            fingerprint,
            path,
            record,
        }
    }

    // Bind a turn to its settings independently of changes to unrelated grants.
    pub(crate) fn launch_id(&self) -> String {
        let identity = serde_json::json!([
            self.root,
            self.path,
            self.role,
            self.name,
            self.profile,
            self.agent,
            self.fingerprint,
        ]);
        sha256_hex(identity.to_string().as_bytes())
    }

    pub fn eligible(&self) -> bool {
        self.fingerprint.is_some()
    }

    fn grant_key(&self) -> Option<String> {
        let name = self.name.as_ref()?;
        let fingerprint = self.fingerprint.as_ref()?;
        Some(format!(
            "agent/{}/{fingerprint}",
            sha256_hex(name.as_bytes())
        ))
    }

    pub fn trusted(&self) -> bool {
        self.record.full_access
            && self.eligible()
            && [self.name.as_deref(), self.grant_key().as_deref()]
                .into_iter()
                .flatten()
                .any(|k| self.record.full_access_profiles.get(k) == self.fingerprint.as_ref())
    }

    pub(crate) fn trusted_fingerprint(&self) -> Option<&str> {
        self.fingerprint.as_deref().filter(|_| self.trusted())
    }

    pub fn require_full_access(&self) -> Result<()> {
        anyhow::ensure!(
            self.trusted(),
            "OpenCode Full Access is not trusted in {} for role {}, agent {}. Choose Ask User or configure and trust Full Access in Settings.",
            self.root,
            role_id(self.role),
            self.agent.as_deref().unwrap_or("Provider default")
        );
        Ok(())
    }
}

/// Stored Full Access profile names for the repository-level trust record.
pub(crate) fn stored_full_access_profiles(repo_root: &Utf8Path) -> Result<Vec<String>> {
    let trust_path = trust_path_for_repo(repo_root)?;
    Ok(read_trust_record(&trust_path)?
        .filter(OpenCodeTrustRecord::repository)
        .map(|record| record.full_access_profiles.keys().cloned().collect())
        .unwrap_or_default())
}

/// True only when a repository record exists and explicitly revokes
/// repository trust. A missing legacy record does not block legacy grants.
pub(crate) fn repository_explicitly_revoked(repo_root: &Utf8Path) -> Result<bool> {
    let trust_path = trust_path_for_repo(repo_root)?;
    Ok(read_trust_record(&trust_path)?
        .is_some_and(|record| record.repository_trusted == Some(false)))
}

pub(crate) fn validate_trust_record(repo_root: &Utf8Path) -> Result<()> {
    let trust_path = trust_path_for_repo(repo_root)?;
    read_trust_record(&trust_path).map(drop)
}

pub fn launch_trust_for_repo(repo_root: &Utf8Path) -> OpenCodeLaunchTrust {
    let record = trust_path_for_repo(repo_root)
        .ok()
        .and_then(|path| read_trust_record(&path).ok().flatten());
    OpenCodeLaunchTrust {
        repository: record.as_ref().is_some_and(|r| r.repository()),
        full_access: record
            .as_ref()
            .is_some_and(|record| record.repository() && record.full_access),
    }
}

pub fn trust_opencode_config(
    repo_root: &Utf8Path,
    config: &ForgraConfig,
) -> Result<OpenCodeTrustCommandReport> {
    let trust_path = trust_path_for_repo(repo_root)?;
    let profiles = full_access_profiles(config);
    let full_access_entries = profiles
        .iter()
        .map(|(name, (fingerprint, _))| (name.clone(), fingerprint.clone()))
        .collect::<BTreeMap<_, _>>();
    let record = OpenCodeTrustRecord {
        version: TRUST_VERSION,
        repository_trusted: Some(true),
        full_access: !full_access_entries.is_empty(),
        full_access_profiles: full_access_entries,
    };
    let _lock = lock_trust(&trust_path, "OpenCode")?;
    let written = read_trust_record(&trust_path)?.as_ref() != Some(&record);
    if written {
        write_json(&trust_path, &record)?;
    }
    Ok(OpenCodeTrustCommandReport::trusted(
        trust_path,
        &record,
        written,
        dangerous_entries(&profiles),
    ))
}

/// Record TUI consent for the repository without granting Full Access unless a
/// Full Access OpenCode profile is explicitly requested.
pub fn trust_opencode_repository_only(repo_root: &Utf8Path) -> Result<OpenCodeTrustCommandReport> {
    let trust_path = trust_path_for_repo(repo_root)?;
    let _lock = lock_trust(&trust_path, "OpenCode")?;
    let existing = read_trust_record(&trust_path)?;
    repository_only_locked(trust_path, existing)
}

fn repository_only_locked(
    trust_path: Utf8PathBuf,
    existing: Option<OpenCodeTrustRecord>,
) -> Result<OpenCodeTrustCommandReport> {
    let written = match &existing {
        None => true,
        Some(record) => record.repository_trusted != Some(true),
    };
    let mut record = existing.unwrap_or_else(OpenCodeTrustRecord::empty);
    if written {
        record.repository_trusted = Some(true);
        write_json(&trust_path, &record)?;
    }
    Ok(OpenCodeTrustCommandReport::trusted(
        trust_path,
        &record,
        written,
        Vec::new(),
    ))
}

pub fn trust_opencode_full_access(
    repo_root: &Utf8Path,
    config: &ForgraConfig,
    profile_name: &str,
) -> Result<bool> {
    let profiles = full_access_profiles(config);
    let Some((fingerprint, _)) = profiles.get(profile_name) else {
        return Ok(false);
    };
    let trust_path = trust_path_for_repo(repo_root)?;
    let _lock = lock_trust(&trust_path, "OpenCode")?;
    let mut record = read_trust_record(&trust_path)?.unwrap_or_else(OpenCodeTrustRecord::empty);
    if record.repository()
        && record.full_access
        && record.full_access_profiles.get(profile_name) == Some(fingerprint)
    {
        return Ok(false);
    }
    record.full_access = true;
    record.repository_trusted = Some(true);
    record
        .full_access_profiles
        .insert(profile_name.to_owned(), fingerprint.clone());
    write_json(&trust_path, &record)?;
    Ok(true)
}

pub fn revoke_opencode_profile_trust(repo_root: &Utf8Path, profile_name: &str) -> Result<bool> {
    let trust_path = trust_path_for_repo(repo_root)?;
    if !trust_path.try_exists()? {
        return Ok(false);
    }
    let _lock = lock_trust(&trust_path, "OpenCode")?;
    let Some(mut record) = read_trust_record(&trust_path)? else {
        return Ok(false);
    };
    let old = record.full_access_profiles.len();
    let prefix = format!("agent/{}/", sha256_hex(profile_name.as_bytes()));
    record
        .full_access_profiles
        .retain(|k, _| k != profile_name && !k.starts_with(&prefix));
    let removed = old != record.full_access_profiles.len();
    if removed {
        record.full_access = !record.full_access_profiles.is_empty();
        write_json(&trust_path, &record)?;
    }
    Ok(removed)
}

/// `grant workflow-full-access` backend: fails without writing when no
/// mapped Full Access profiles exist; otherwise snapshots them and implies
/// repository trust.
pub fn trust_opencode_workflow_full_access(
    repo_root: &Utf8Path,
    config: &ForgraConfig,
) -> Result<OpenCodeTrustCommandReport> {
    let profiles = full_access_profiles(config);
    anyhow::ensure!(
        !profiles.is_empty(),
        "No mapped OpenCode Full Access profiles; nothing was written"
    );
    trust_opencode_config(repo_root, config)
}

pub fn revoke_opencode_repository(repo_root: &Utf8Path) -> Result<bool> {
    let trust_path = trust_path_for_repo(repo_root)?;
    if !trust_path.try_exists()? {
        return Ok(false);
    }
    let _lock = lock_trust(&trust_path, "OpenCode")?;
    let Some(mut record) = read_trust_record(&trust_path)? else {
        return Ok(false);
    };
    if record.repository_trusted == Some(false) {
        return Ok(false);
    }
    record.repository_trusted = Some(false);
    write_json(&trust_path, &record)?;
    Ok(true)
}

pub fn revoke_opencode_workflow(repo_root: &Utf8Path) -> Result<bool> {
    let trust_path = trust_path_for_repo(repo_root)?;
    if !trust_path.try_exists()? {
        return Ok(false);
    }
    let _lock = lock_trust(&trust_path, "OpenCode")?;
    let Some(mut record) = read_trust_record(&trust_path)? else {
        return Ok(false);
    };
    if record.full_access_profiles.is_empty() && !record.full_access {
        return Ok(false);
    }
    record.full_access_profiles.clear();
    record.full_access = false;
    write_json(&trust_path, &record)?;
    Ok(true)
}

pub fn revoke_opencode_all(repo_root: &Utf8Path) -> Result<(bool, Utf8PathBuf)> {
    let trust_path = trust_path_for_repo(repo_root)?;
    let _lock = lock_trust(&trust_path, "OpenCode")?;
    let existed = trust_path.try_exists()?;
    if existed {
        // Validate before deleting, so corrupt records stay intact.
        read_trust_record(&trust_path)?;
        crate::artifacts::remove_file_if_exists(&trust_path)?;
    }
    Ok((existed, trust_path))
}

fn untrusted_opencode_warning(role: Option<HarnessRole>, trust_path: &Utf8Path) -> String {
    let scope = role
        .map(|role| format!(" for role '{}'", role_id(role)))
        .unwrap_or_default();
    format!(
        "{UNTRUSTED_OPENCODE_WARNING_PREFIX}{scope}{UNTRUSTED_OPENCODE_WARNING_SUFFIX} at {trust_path}"
    )
}

fn parse_warning_scope(warning: &str) -> Option<Option<HarnessRole>> {
    let rest = warning.strip_prefix(UNTRUSTED_OPENCODE_WARNING_PREFIX)?;
    let (scope, path) = rest.split_once(UNTRUSTED_OPENCODE_WARNING_SUFFIX)?;
    match path.strip_prefix(" at ") {
        Some(path) if !path.trim().is_empty() => {}
        None if scope.is_empty() && path.is_empty() => {}
        _ => return None,
    }
    if scope.is_empty() {
        return Some(None);
    }
    scope
        .strip_prefix(" for role '")?
        .strip_suffix('\'')
        .and_then(|role| parse_harness_role(role).ok())
        .map(Some)
}

pub(crate) fn opencode_trust_warning_is_obsolete(
    warning: &str,
    evaluation: &OpenCodeTrustEvaluation,
) -> bool {
    let Some(scope) = parse_warning_scope(warning) else {
        return false;
    };
    match scope {
        None => evaluation.repository_trusted && !evaluation.has_untrusted_full_access(),
        Some(role) => !evaluation.affects_role(role),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::harness_config::parse_forgra_config;
    use crate::test_support::temp_git_repo;
    use serde_json::Value;
    use std::fs;

    fn config() -> ForgraConfig {
        parse_forgra_config(
            r#"{
                "harness_profiles": {
                    "code": {"harness":"opencode","model":"opencode/free","approval_policy":"ask_user"},
                    "danger": {"harness":"opencode","model":"opencode/free","approval_policy":"full_access"}
                },
                "roles": {"plan":"code"}
            }"#,
        )
        .unwrap()
    }

    #[test]
    fn trust_path_lives_under_git_info_and_is_atomic_and_idempotent() {
        let (_temp, root) = temp_git_repo();
        let path = trust_path_for_repo(&root).unwrap();
        assert!(
            path.as_str()
                .replace('\\', "/")
                .contains(".git/info/forgra-opencode-trust.json")
        );
        let report = trust_opencode_config(&root, &config()).unwrap();
        assert!(report.written);
        assert!(report.repository_trusted);
        assert!(!report.full_access);
        assert_eq!(report.full_access_profiles, Vec::<String>::new());

        let before = fs::read(&path).unwrap();
        let second = trust_opencode_config(&root, &config()).unwrap();
        assert!(!second.written);
        assert_eq!(fs::read(&path).unwrap(), before);
        assert!(repo_is_trusted(&root));
    }

    #[test]
    fn opencode_agent_fingerprint_is_bound_to_the_role_mapping() {
        let (_temp, root) = temp_git_repo();
        let mut c = config();
        let role = HarnessRole::WorkflowReview;
        c.roles.insert(role, "danger".into());
        trust_opencode_config(&root, &c).unwrap();
        assert!(
            !evaluate_opencode_trust(&root, &c)
                .unwrap()
                .affects_role(role)
        );
        c.harness_profiles.get_mut("danger").unwrap().opencode_agent = Some("custom".into());
        assert!(
            evaluate_opencode_trust(&root, &c)
                .unwrap()
                .affects_role(role)
        );
        assert!(repo_is_trusted(&root));
    }

    #[test]
    fn cli_trust_acknowledges_full_access_profiles_and_rejects_corrupt_records() {
        let (_temp, root) = temp_git_repo();
        let mut config = config();
        config
            .roles
            .insert(HarnessRole::WorkflowReview, "danger".to_owned());
        let report = trust_opencode_config(&root, &config).unwrap();
        assert!(report.full_access);
        assert_eq!(report.full_access_profiles, vec!["danger"]);
        assert_eq!(report.dangerous_entries.len(), 2);

        write_json(&report.trust_path, &Value::String("bad".into())).unwrap();
        let before = fs::read(&report.trust_path).unwrap();
        assert!(trust_opencode_config(&root, &config).is_err());
        assert_eq!(fs::read(&report.trust_path).unwrap(), before);
        assert!(!repo_is_trusted(&root));
    }

    #[test]
    fn malformed_records_fail_closed_without_writing() {
        let (_temp, root) = temp_git_repo();
        let path = trust_path_for_repo(&root).unwrap();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, r#"{"version":99}"#).unwrap();
        assert!(!repo_is_trusted(&root));
        assert!(trust_opencode_repository_only(&root).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), r#"{"version":99}"#);
    }

    #[test]
    fn gate_downgrades_untrusted_full_access_profiles_and_keeps_warnings() {
        let (_temp, root) = temp_git_repo();
        let mut config = config();
        config
            .roles
            .insert(HarnessRole::WorkflowReview, "danger".to_owned());
        trust_opencode_full_access(&root, &config, "danger").unwrap();
        config.harness_profiles.insert(
            "new-danger".to_owned(),
            crate::harness_config::HarnessProfile {
                opencode_agent: None,
                harness: HarnessKind::OpenCode,
                model: Some("opencode/free".to_owned()),
                codex_service_tier: None,
                codex_sandbox: None,
                effort: None,
                approval_policy: Some(ApprovalPolicy::FullAccess),
            },
        );
        config
            .roles
            .insert(HarnessRole::WorkflowAsk, "new-danger".to_owned());
        let (gated, evaluation) = gate_repo_opencode_config(&root, config.clone()).unwrap();
        assert!(!evaluation.untrusted_full_access_profiles.contains("danger"));
        assert!(
            evaluation
                .untrusted_full_access_profiles
                .contains("new-danger")
        );
        assert_eq!(
            gated.harness_profiles["danger"].approval_policy,
            Some(ApprovalPolicy::FullAccess)
        );
        assert_eq!(
            gated.harness_profiles["new-danger"].approval_policy,
            Some(ApprovalPolicy::AskUser)
        );
        assert_eq!(
            config.harness_profiles["new-danger"].approval_policy,
            Some(ApprovalPolicy::FullAccess)
        );
    }
}
