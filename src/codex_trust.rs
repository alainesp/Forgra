use std::collections::{BTreeMap, BTreeSet};
use std::{fs, io};

use anyhow::{Context, Result};
use camino::{Utf8Path, Utf8PathBuf};
use serde::{Deserialize, Serialize};
use serde_json::Value;
#[cfg(test)]
use time::OffsetDateTime;

use crate::artifacts::write_json;
use crate::harness_adapters::{ApprovalPolicy, CodexSandboxMode};
use crate::harness_config::{ForgraConfig, HarnessProfile, parse_harness_role, role_id};
use crate::trust_store::{lock_trust, read_trust_json, sha256_hex, trust_path};
use crate::workflows::types::{HarnessKind, HarnessRole};

const FINGERPRINT_VERSION: u8 = 2;
const UNTRUSTED_CODEX_WARNING_PREFIX: &str = "untrusted repo Codex dangerous config";
const UNTRUSTED_CODEX_WARNING_SUFFIX: &str = " ignored; run `forgra trust codex grant workflow-full-access` from this repository to acknowledge fingerprint at ";

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CodexTrustEvaluation {
    pub trust_path: Utf8PathBuf,
    pub warnings: Vec<String>,
    #[serde(skip)]
    affected_roles: BTreeSet<HarnessRole>,
    #[serde(skip)]
    untrusted_profiles: BTreeSet<String>,
}

impl CodexTrustEvaluation {
    pub fn has_untrusted_dangerous_config(&self) -> bool {
        !self.untrusted_profiles.is_empty()
    }

    pub fn affects_role(&self, role: HarnessRole) -> bool {
        self.has_untrusted_dangerous_config() && self.affected_roles.contains(&role)
    }

    pub fn role_warning(&self, role: HarnessRole) -> Option<String> {
        self.affects_role(role)
            .then(|| untrusted_codex_warning(Some(role), &self.trust_path))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CodexTrustCommandReport {
    pub trust_path: Utf8PathBuf,
    pub trusted_profiles: Vec<String>,
    pub written: bool,
    pub dangerous_entries: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CodexTrustAcknowledgement {
    profiles: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    repository_identity: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    repository_trusted: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    chat_full_access: bool,
}

impl CodexTrustAcknowledgement {
    fn fresh_for(root: &Utf8Path) -> Self {
        Self {
            repository_identity: crate::trust_store::repository_identity(root, HarnessKind::Codex)
                .ok(),
            ..Default::default()
        }
    }
    fn bind_identity(&mut self, root: &Utf8Path) {
        if let Ok(identity) = crate::trust_store::repository_identity(root, HarnessKind::Codex) {
            self.repository_identity = Some(identity);
        }
    }
    /// Legacy records without an identity remain valid (the file lives in
    /// this repository's git dir); a present identity must match.
    fn identity_valid(&self, root: &Utf8Path) -> bool {
        match &self.repository_identity {
            None => true,
            Some(id) => crate::trust_store::repository_identity(root, HarnessKind::Codex)
                .is_ok_and(|expected| &expected == id),
        }
    }
    /// Identity check against the common directory embedded in an
    /// already-resolved trust path; no further Git invocation.
    fn identity_valid_for_trust_path(&self, trust_path: &Utf8Path) -> bool {
        match &self.repository_identity {
            None => true,
            Some(id) => {
                crate::trust_store::trust_path_common_dir(trust_path).is_some_and(|common| {
                    &crate::trust_store::repository_identity_for_common_dir(
                        &common,
                        HarnessKind::Codex,
                    ) == id
                })
            }
        }
    }
    /// A legacy record's profile grants predate the repository scope and stay
    /// valid until the next explicit mutation. New records always carry an
    /// identity, so revoking `repository` makes their dependent profile grants
    /// inert until repository trust is granted again.
    fn profile_grants_active(&self) -> bool {
        self.repository_trusted || self.repository_identity.is_none()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CodexTrustSnapshot {
    pub trust_path: Utf8PathBuf,
    pub repository_trusted: bool,
    pub chat_full_access: bool,
    pub trusted_profiles: Vec<String>,
    #[serde(skip_serializing)]
    pub workflow_full_access_active: bool,
}

pub(crate) fn codex_trust_snapshot(repo_root: &Utf8Path) -> Result<CodexTrustSnapshot> {
    let trust_path = trust_path_for_repo(repo_root)?;
    codex_trust_snapshot_at(&trust_path)
}

/// Snapshot from an already-resolved trust path; identity is verified
/// against the common directory embedded in the path.
pub(crate) fn codex_trust_snapshot_at(trust_path: &Utf8Path) -> Result<CodexTrustSnapshot> {
    let ack = read_codex_trust_acknowledgement(trust_path)?;
    if let Some(ack) = &ack {
        anyhow::ensure!(
            ack.identity_valid_for_trust_path(trust_path),
            "Incompatible Codex trust record at {trust_path}"
        );
    }
    let workflow_full_access_active = ack
        .as_ref()
        .is_some_and(CodexTrustAcknowledgement::profile_grants_active);
    let ack = ack.unwrap_or_default();
    Ok(CodexTrustSnapshot {
        trust_path: trust_path.to_owned(),
        repository_trusted: ack.repository_trusted,
        chat_full_access: ack.chat_full_access,
        trusted_profiles: ack.profiles.keys().cloned().collect(),
        workflow_full_access_active,
    })
}

/// Repository + chat Full Access authorization for Codex Default chat.
#[allow(dead_code)]
pub(crate) fn chat_full_access_authorized(repo_root: &Utf8Path) -> bool {
    codex_trust_snapshot(repo_root).is_ok_and(|s| s.repository_trusted && s.chat_full_access)
}

#[allow(dead_code)]
pub(crate) fn codex_repository_trusted(repo_root: &Utf8Path) -> bool {
    codex_trust_snapshot(repo_root).is_ok_and(|s| s.repository_trusted)
}

/// True only when a new-format repository record exists and explicitly
/// revokes repository trust. Missing or legacy records do not block legacy
/// dependent grants.
pub(crate) fn repository_explicitly_revoked(repo_root: &Utf8Path) -> Result<bool> {
    let trust_path = trust_path_for_repo(repo_root)?;
    let Some(ack) = read_codex_trust_acknowledgement(&trust_path)? else {
        return Ok(false);
    };
    anyhow::ensure!(
        ack.identity_valid(repo_root),
        "Incompatible Codex trust record at {trust_path}"
    );
    Ok(ack.repository_identity.is_some() && !ack.repository_trusted)
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct DangerousCodexConfig {
    profiles: BTreeMap<String, DangerousCodexProfile>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
struct DangerousCodexProfile {
    version: u8,
    name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    approval_policy: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    codex_sandbox: Option<&'static str>,
    roles: Vec<HarnessRole>,
    #[serde(skip)]
    legacy_fast_mapping: bool,
}

impl DangerousCodexProfile {
    fn new(name: &str, profile: &HarnessProfile) -> Option<Self> {
        if profile.harness != HarnessKind::Codex {
            return None;
        }

        let approval_policy = if profile.approval_policy == Some(ApprovalPolicy::FullAccess) {
            Some("full_access")
        } else {
            None
        };
        let codex_sandbox = if profile.codex_sandbox == Some(CodexSandboxMode::DangerFullAccess) {
            Some("danger_full_access")
        } else {
            None
        };

        (approval_policy.is_some() || codex_sandbox.is_some()).then(|| Self {
            version: FINGERPRINT_VERSION,
            name: name.to_owned(),
            approval_policy,
            codex_sandbox,
            roles: Vec::new(),
            legacy_fast_mapping: false,
        })
    }

    fn fingerprint(&self) -> Result<String> {
        if self.legacy_fast_mapping {
            // Fast sorted last in the original role map. Keep it out of active role reports.
            let mut original = self.clone();
            original.roles.push(HarnessRole::Fast);
            return Ok(sha256_hex(&serde_json::to_vec(&original)?));
        }
        Ok(sha256_hex(&serde_json::to_vec(self)?))
    }

    fn trusted_fingerprint(
        &self,
        acknowledgement: Option<&CodexTrustAcknowledgement>,
    ) -> Result<Option<String>> {
        let fingerprint = self.fingerprint()?;
        let granted = acknowledgement.and_then(|ack| ack.profiles.get(&self.name));
        Ok((granted == Some(&fingerprint)).then_some(fingerprint))
    }

    #[cfg(test)]
    fn profile_entries(&self) -> Vec<String> {
        let mut entries = Vec::new();
        if self.approval_policy.is_some() {
            entries.push(format!(
                "Codex profile '{}' sets approval_policy=full_access",
                self.name
            ));
        }
        if self.codex_sandbox.is_some() {
            entries.push(format!(
                "Codex profile '{}' sets codex_sandbox=danger_full_access",
                self.name
            ));
        }
        entries
    }
}

impl DangerousCodexConfig {
    #[cfg(test)]
    fn dangerous_entries(&self) -> Vec<String> {
        let mut entries = self
            .profiles
            .values()
            .flat_map(DangerousCodexProfile::profile_entries)
            .collect::<Vec<_>>();
        let mut role_entries = self
            .profiles
            .values()
            .flat_map(|profile| {
                profile
                    .roles
                    .iter()
                    .map(|role| (*role, profile.name.as_str()))
            })
            .collect::<Vec<_>>();
        role_entries.sort_unstable();
        entries.extend(role_entries.into_iter().map(|(role, profile)| {
            format!(
                "role '{}' maps to dangerous Codex profile '{profile}'",
                role_id(role)
            )
        }));
        entries
    }
}

pub fn trust_path_for_repo(repo_root: &Utf8Path) -> Result<Utf8PathBuf> {
    trust_path(repo_root, HarnessKind::Codex)
}

pub fn evaluate_codex_trust(
    repo_root: &Utf8Path,
    config: &ForgraConfig,
) -> Result<CodexTrustEvaluation> {
    let trust_path = trust_path_for_repo(repo_root)?;
    evaluate_codex_trust_at(trust_path, config)
}

/// Display evaluation using a trust path resolved from the workspace context.
/// Authorization paths continue to resolve the repository freshly.
pub(crate) fn evaluate_codex_trust_at(
    trust_path: Utf8PathBuf,
    config: &ForgraConfig,
) -> Result<CodexTrustEvaluation> {
    let dangerous = dangerous_codex_config(config)?;
    let Some(dangerous) = dangerous else {
        return Ok(CodexTrustEvaluation {
            trust_path,
            warnings: Vec::new(),
            affected_roles: BTreeSet::new(),
            untrusted_profiles: BTreeSet::new(),
        });
    };

    let acknowledgement = read_codex_trust_acknowledgement(&trust_path)
        .ok()
        .flatten()
        .filter(|ack| {
            ack.identity_valid_for_trust_path(&trust_path) && ack.profile_grants_active()
        });
    let untrusted_profiles =
        untrusted_profiles_for_acknowledgement(&dangerous, acknowledgement.as_ref())?;
    let affected_roles = affected_roles_for_untrusted_profiles(&dangerous, &untrusted_profiles);
    let warnings = (!untrusted_profiles.is_empty())
        .then(|| untrusted_codex_warning(None, &trust_path))
        .into_iter()
        .collect();

    Ok(CodexTrustEvaluation {
        trust_path,
        warnings,
        affected_roles,
        untrusted_profiles,
    })
}

pub fn gate_repo_codex_config(
    repo_root: &Utf8Path,
    config: ForgraConfig,
) -> Result<(ForgraConfig, CodexTrustEvaluation)> {
    let evaluation = evaluate_codex_trust(repo_root, &config)?;
    if !evaluation.has_untrusted_dangerous_config() {
        return Ok((config, evaluation));
    }
    let mut gated = config;
    for profile_name in &evaluation.untrusted_profiles {
        if let Some(profile) = gated.harness_profiles.get_mut(profile_name) {
            downgrade_untrusted_codex_profile(profile);
        }
    }
    Ok((gated, evaluation))
}

pub fn trust_codex_profile(
    repo_root: &Utf8Path,
    config: &ForgraConfig,
    profile_name: &str,
) -> Result<bool> {
    let trust_path = trust_path_for_repo(repo_root)?;
    let dangerous = dangerous_codex_config(config)?;
    let Some(profile) = dangerous
        .as_ref()
        .and_then(|dangerous| dangerous.profiles.get(profile_name))
    else {
        return Ok(false);
    };
    let fingerprint = profile.fingerprint()?;
    let _lock = lock_trust(&trust_path, "Codex")?;
    let mut acknowledgement = read_codex_trust_acknowledgement(&trust_path)?
        .unwrap_or_else(|| CodexTrustAcknowledgement::fresh_for(repo_root));
    anyhow::ensure!(
        acknowledgement.identity_valid(repo_root),
        "Incompatible Codex trust record at {trust_path}"
    );
    if acknowledgement.profiles.get(profile_name) == Some(&fingerprint)
        && acknowledgement.repository_trusted
        && acknowledgement.repository_identity.is_some()
    {
        return Ok(false);
    }
    acknowledgement
        .profiles
        .insert(profile_name.to_owned(), fingerprint);
    acknowledgement.repository_trusted = true;
    acknowledgement.bind_identity(repo_root);
    write_json(&trust_path, &acknowledgement)?;
    Ok(true)
}

pub fn revoke_codex_profile_trust(repo_root: &Utf8Path, profile_name: &str) -> Result<bool> {
    let trust_path = trust_path_for_repo(repo_root)?;
    let _lock = lock_trust(&trust_path, "Codex")?;
    let Some(mut acknowledgement) = read_codex_trust_acknowledgement(&trust_path)? else {
        return Ok(false);
    };
    anyhow::ensure!(
        acknowledgement.identity_valid(repo_root),
        "Incompatible Codex trust record at {trust_path}; the record was left untouched"
    );
    let removed = acknowledgement.profiles.remove(profile_name).is_some();
    if removed {
        if acknowledgement.profiles.is_empty()
            && !acknowledgement.repository_trusted
            && !acknowledgement.chat_full_access
        {
            match fs::remove_file(&trust_path) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => {
                    return Err(error)
                        .with_context(|| format!("removing Codex profile trust at {trust_path}"));
                }
            }
        } else {
            write_json(&trust_path, &acknowledgement)?;
        }
    }
    Ok(removed)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CodexTrustAction {
    Inspect,
    Grant,
    Revoke,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CodexTrustScope {
    Repository,
    WorkflowFullAccess,
    ChatFullAccess,
}

/// Unified CLI backend for Codex scopes except review-chat (handled via
/// the shared review trust store by the caller, which also implies
/// repository trust through `grant` here).
pub(crate) fn update_codex_scope(
    repo_root: &Utf8Path,
    config: &ForgraConfig,
    action: CodexTrustAction,
    scope: CodexTrustScope,
) -> Result<(CodexTrustSnapshot, CodexTrustCommandReport, bool)> {
    let trust_path = trust_path_for_repo(repo_root)?;
    if matches!(action, CodexTrustAction::Inspect) {
        let snapshot = codex_trust_snapshot(repo_root)?;
        let report = CodexTrustCommandReport {
            trust_path: snapshot.trust_path.clone(),
            trusted_profiles: snapshot.trusted_profiles.clone(),
            written: false,
            dangerous_entries: Vec::new(),
        };
        return Ok((snapshot, report, false));
    }
    let grant = matches!(action, CodexTrustAction::Grant);
    // Validate workflow grant before any write.
    let mut workflow_profiles: Option<BTreeMap<String, String>> = None;
    if grant && scope == CodexTrustScope::WorkflowFullAccess {
        let dangerous = dangerous_codex_config(config)?;
        let Some(dangerous) = dangerous else {
            anyhow::bail!(
                "No dangerous Codex profiles to trust; nothing was written. Supported scopes: repository, workflow-full-access, chat-full-access, review-chat-full-access"
            );
        };
        workflow_profiles = Some(
            dangerous
                .profiles
                .iter()
                .map(|(name, profile)| Ok((name.clone(), profile.fingerprint()?)))
                .collect::<Result<BTreeMap<_, _>>>()?,
        );
        if workflow_profiles.as_ref().is_some_and(|p| p.is_empty()) {
            anyhow::bail!("No dangerous Codex profiles to trust; nothing was written");
        }
    }
    let _lock = lock_trust(&trust_path, "Codex")?;
    let mut acknowledgement = read_codex_trust_acknowledgement(&trust_path)?
        .unwrap_or_else(|| CodexTrustAcknowledgement::fresh_for(repo_root));
    anyhow::ensure!(
        acknowledgement.identity_valid(repo_root),
        "Incompatible Codex trust record at {trust_path}"
    );
    let before = acknowledgement.clone();
    match scope {
        CodexTrustScope::Repository => acknowledgement.repository_trusted = grant,
        CodexTrustScope::WorkflowFullAccess => {
            acknowledgement.profiles = if grant {
                workflow_profiles.unwrap_or_default()
            } else {
                BTreeMap::new()
            };
            if grant {
                acknowledgement.repository_trusted = true;
            }
        }
        CodexTrustScope::ChatFullAccess => {
            acknowledgement.chat_full_access = grant;
            if grant {
                acknowledgement.repository_trusted = true;
            }
        }
    }
    acknowledgement.bind_identity(repo_root);
    let written = acknowledgement != before;
    if written {
        write_json(&trust_path, &acknowledgement)?;
    }
    let snapshot = CodexTrustSnapshot {
        trust_path: trust_path.clone(),
        repository_trusted: acknowledgement.repository_trusted,
        chat_full_access: acknowledgement.chat_full_access,
        trusted_profiles: acknowledgement.profiles.keys().cloned().collect(),
        workflow_full_access_active: acknowledgement.profile_grants_active(),
    };
    let report = CodexTrustCommandReport {
        trust_path,
        trusted_profiles: snapshot.trusted_profiles.clone(),
        written,
        dangerous_entries: Vec::new(),
    };
    Ok((snapshot, report, written))
}

pub(crate) fn revoke_codex_all(repo_root: &Utf8Path) -> Result<(bool, Utf8PathBuf)> {
    let trust_path = trust_path_for_repo(repo_root)?;
    let _lock = lock_trust(&trust_path, "Codex")?;
    let existed = trust_path.try_exists()?;
    if existed {
        // Validate before deleting, so corrupt or foreign records stay intact.
        let ack =
            read_codex_trust_acknowledgement(&trust_path)?.context("Codex trust disappeared")?;
        anyhow::ensure!(
            ack.identity_valid(repo_root),
            "Incompatible Codex trust record at {trust_path}; the record was left untouched"
        );
        match fs::remove_file(&trust_path) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => {
                return Err(e).with_context(|| format!("removing Codex trust at {trust_path}"));
            }
        }
    }
    Ok((existed, trust_path))
}

pub(crate) fn codex_trust_warning_is_obsolete(
    warning: &str,
    evaluation: &CodexTrustEvaluation,
) -> bool {
    let Some(scope) = parse_codex_trust_warning_scope(warning) else {
        return false;
    };
    match scope {
        CodexTrustWarningScope::Generic => !evaluation.has_untrusted_dangerous_config(),
        CodexTrustWarningScope::Role(role) => !evaluation.affects_role(role),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CodexTrustWarningScope {
    Generic,
    Role(HarnessRole),
}

fn parse_codex_trust_warning_scope(warning: &str) -> Option<CodexTrustWarningScope> {
    let rest = warning.strip_prefix(UNTRUSTED_CODEX_WARNING_PREFIX)?;
    let (scope, trust_path) = rest.split_once(UNTRUSTED_CODEX_WARNING_SUFFIX)?;
    if trust_path.trim().is_empty() {
        return None;
    }
    if scope.is_empty() {
        return Some(CodexTrustWarningScope::Generic);
    }
    let role = scope
        .strip_prefix(" for role '")?
        .strip_suffix('\'')
        .and_then(|role| parse_harness_role(role).ok())?;
    Some(CodexTrustWarningScope::Role(role))
}

fn downgrade_untrusted_codex_profile(profile: &mut HarnessProfile) {
    if profile.harness != HarnessKind::Codex {
        return;
    }
    if profile.approval_policy == Some(ApprovalPolicy::FullAccess) {
        // Gated profiles resolve to local Auto at execution time; the
        // launch trust evaluation marks the affected roles.
        profile.approval_policy = Some(ApprovalPolicy::Auto);
    }
    if profile.codex_sandbox == Some(CodexSandboxMode::DangerFullAccess) {
        profile.codex_sandbox = None;
    }
}

fn read_codex_trust_acknowledgement(path: &Utf8Path) -> Result<Option<CodexTrustAcknowledgement>> {
    let Some(value) = read_trust_json(path)? else {
        return Ok(None);
    };
    if !value.get("profiles").is_some_and(Value::is_object) {
        anyhow::bail!("unsupported trust record at {path}");
    }
    serde_json::from_value(value)
        .with_context(|| format!("parsing Codex trust acknowledgement at {path}"))
        .map(Some)
}

fn dangerous_codex_config(config: &ForgraConfig) -> Result<Option<DangerousCodexConfig>> {
    let mut profiles = BTreeMap::<String, DangerousCodexProfile>::new();

    for (name, profile) in &config.harness_profiles {
        if let Some(mut dangerous) = DangerousCodexProfile::new(name, profile) {
            dangerous.legacy_fast_mapping = config.legacy_fast_profile.as_ref() == Some(name);
            profiles.insert(name.clone(), dangerous);
        }
    }

    if profiles.is_empty() {
        return Ok(None);
    }

    for (role, profile_name) in &config.roles {
        if !role.read_only_role()
            && let Some(profile) = profiles.get_mut(profile_name)
        {
            profile.roles.push(*role);
        }
    }
    Ok(Some(DangerousCodexConfig { profiles }))
}

/// Bind queued chat permissions to the exact grant, including the role mapping.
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
    let Some(dangerous) = dangerous_codex_config(config)? else {
        return Ok(None);
    };
    let Some(profile) = dangerous
        .profiles
        .values()
        .find(|p| p.roles.contains(&role))
    else {
        return Ok(None);
    };
    let acknowledgement = read_codex_trust_acknowledgement(path)
        .ok()
        .flatten()
        .filter(|ack| ack.identity_valid_for_trust_path(path) && ack.profile_grants_active());
    profile.trusted_fingerprint(acknowledgement.as_ref())
}

fn untrusted_profiles_for_acknowledgement(
    dangerous: &DangerousCodexConfig,
    acknowledgement: Option<&CodexTrustAcknowledgement>,
) -> Result<BTreeSet<String>> {
    let mut untrusted = BTreeSet::new();
    for (profile_name, profile) in &dangerous.profiles {
        if profile.trusted_fingerprint(acknowledgement)?.is_none() {
            untrusted.insert(profile_name.clone());
        }
    }
    Ok(untrusted)
}

fn affected_roles_for_untrusted_profiles(
    dangerous: &DangerousCodexConfig,
    untrusted_profiles: &BTreeSet<String>,
) -> BTreeSet<HarnessRole> {
    if untrusted_profiles.is_empty() {
        return BTreeSet::new();
    }
    let mut roles = BTreeSet::new();
    for profile_name in untrusted_profiles {
        if let Some(profile) = dangerous.profiles.get(profile_name) {
            roles.extend(profile.roles.iter().copied());
        }
    }
    roles
}

fn untrusted_codex_warning(role: Option<HarnessRole>, trust_path: &Utf8Path) -> String {
    let scope = role
        .map(|role| format!(" for role '{}'", role_id(role)))
        .unwrap_or_default();
    format!("{UNTRUSTED_CODEX_WARNING_PREFIX}{scope}{UNTRUSTED_CODEX_WARNING_SUFFIX}{trust_path}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::artifacts::read_json;
    use crate::harness_config::parse_forgra_config;
    use crate::test_support::temp_git_repo;

    fn dangerous_config() -> ForgraConfig {
        parse_forgra_config(
            r#"{
                "harness_profiles": {
                    "safe": {
                        "harness": "codex",
                        "approval_policy": "auto",
                        "model": "one"
                    },
                    "danger": {
                        "harness": "codex",
                        "approval_policy": "full_access",
                        "codex_sandbox": "danger_full_access",
                        "model": "two"
                    },
                    "agy": {
                        "harness": "antigravity",
                        "approval_policy": "full_access"
                    }
                },
                "roles": {
                    "plan": "danger",
                    "review": "safe"
                }
            }"#,
        )
        .unwrap()
    }

    fn safe_config() -> ForgraConfig {
        parse_forgra_config(
            r#"{
                "harness_profiles": {
                    "safe": {
                        "harness": "codex",
                        "approval_policy": "auto"
                    }
                },
                "roles": {
                    "plan": "safe"
                }
            }"#,
        )
        .unwrap()
    }

    fn two_dangerous_roles_config() -> ForgraConfig {
        parse_forgra_config(
            r#"{
                "harness_profiles": {
                    "plan-danger": {
                        "harness": "codex",
                        "approval_policy": "full_access"
                    },
                    "review-danger": {
                        "harness": "codex",
                        "approval_policy": "full_access"
                    }
                },
                "roles": {
                    "plan": "plan-danger",
                    "review": "review-danger"
                }
            }"#,
        )
        .unwrap()
    }

    fn representative_dangerous_config() -> ForgraConfig {
        // Reconstruct the original mapping to pin historical fingerprints.
        let mut config = parse_forgra_config(
            r#"{
                "harness_profiles": {
                    "alpha": {
                        "harness": "codex",
                        "approval_policy": "full_access"
                    },
                    "beta": {
                        "harness": "codex",
                        "codex_sandbox": "danger_full_access"
                    },
                    "both": {
                        "harness": "codex",
                        "approval_policy": "full_access",
                        "codex_sandbox": "danger_full_access"
                    },
                    "safe": {
                        "harness": "codex",
                        "approval_policy": "auto"
                    },
                    "agy": {
                        "harness": "antigravity",
                        "approval_policy": "full_access"
                    }
                },
                "roles": {
                    "git": "beta",
                    "plan": "both"
                }
            }"#,
        )
        .unwrap();
        config
            .roles
            .insert(HarnessRole::WorkflowImplement, "alpha".into());
        config
            .roles
            .insert(HarnessRole::WorkflowReview, "both".into());
        config
    }

    #[test]
    fn dangerous_codex_profile_fingerprints_and_entry_order_are_stable() {
        let dangerous = dangerous_codex_config(&representative_dangerous_config())
            .unwrap()
            .unwrap();

        assert_eq!(
            dangerous.dangerous_entries(),
            vec![
                "Codex profile 'alpha' sets approval_policy=full_access",
                "Codex profile 'beta' sets codex_sandbox=danger_full_access",
                "Codex profile 'both' sets approval_policy=full_access",
                "Codex profile 'both' sets codex_sandbox=danger_full_access",
                "role 'git' maps to dangerous Codex profile 'beta'",
                "role 'plan' maps to dangerous Codex profile 'both'",
                "role 'implement' maps to dangerous Codex profile 'alpha'",
                "role 'review' maps to dangerous Codex profile 'both'",
            ]
        );

        let alpha = dangerous.profiles.get("alpha").unwrap();
        assert_eq!(
            alpha.fingerprint().unwrap(),
            "7b296092ceb51bdd49fcb914386a2920849a4de19795d1775645d9a7eb6b7208"
        );
        assert_eq!(alpha.version, 2);
        assert_eq!(alpha.roles, vec![HarnessRole::WorkflowImplement]);

        let beta = dangerous.profiles.get("beta").unwrap();
        assert_eq!(
            beta.fingerprint().unwrap(),
            "545ebf60e259962a024ec09072acf30337dbc0d3141e9682730a3d0d87a60744"
        );
        assert_eq!(beta.roles, vec![HarnessRole::Git]);

        let both = dangerous.profiles.get("both").unwrap();
        assert_eq!(
            both.fingerprint().unwrap(),
            "e73f384696bdef1f64efa0419fefe649febeca4c38c0bf9834bec8e31faf4e93"
        );
        assert_eq!(
            both.roles,
            vec![HarnessRole::WorkflowPlan, HarnessRole::WorkflowReview]
        );
    }

    #[test]
    fn profile_fingerprint_only_covers_dangerous_values_and_mapped_roles() {
        let mut config = dangerous_config();
        let base = dangerous_codex_config(&config).unwrap().unwrap().profiles["danger"]
            .fingerprint()
            .unwrap();
        config.harness_profiles.get_mut("safe").unwrap().model = Some("changed".to_owned());
        assert_eq!(
            dangerous_codex_config(&config).unwrap().unwrap().profiles["danger"]
                .fingerprint()
                .unwrap(),
            base
        );
        config.harness_profiles.get_mut("danger").unwrap().model = Some("changed".to_owned());
        assert_eq!(
            dangerous_codex_config(&config).unwrap().unwrap().profiles["danger"]
                .fingerprint()
                .unwrap(),
            base
        );
        config
            .roles
            .insert(HarnessRole::WorkflowReview, "danger".to_owned());
        assert_ne!(
            dangerous_codex_config(&config).unwrap().unwrap().profiles["danger"]
                .fingerprint()
                .unwrap(),
            base
        );
        config.roles.remove(&HarnessRole::WorkflowReview);
        config
            .harness_profiles
            .get_mut("danger")
            .unwrap()
            .codex_sandbox = None;
        assert_ne!(
            dangerous_codex_config(&config).unwrap().unwrap().profiles["danger"]
                .fingerprint()
                .unwrap(),
            base
        );
    }

    #[test]
    fn untrusted_repo_codex_profile_is_downgraded_in_memory() {
        let config = dangerous_config();
        let dangerous = dangerous_codex_config(&config).unwrap().unwrap();
        let mut gated = config;
        for profile in dangerous.profiles.keys() {
            downgrade_untrusted_codex_profile(gated.harness_profiles.get_mut(profile).unwrap());
        }
        let profile = gated.harness_profiles.get("danger").unwrap();
        assert_eq!(profile.approval_policy, Some(ApprovalPolicy::Auto));
        assert_eq!(profile.codex_sandbox, None);
        assert_eq!(
            gated.harness_profiles.get("safe").unwrap().approval_policy,
            Some(ApprovalPolicy::Auto)
        );
        assert_eq!(
            gated.harness_profiles.get("agy").unwrap().approval_policy,
            Some(ApprovalPolicy::FullAccess)
        );
    }

    #[test]
    fn untrusted_ask_full_access_is_gated_and_scoped_to_ask_role() {
        let (_temp, repo_root) = temp_git_repo();
        let config = parse_forgra_config(
            r#"{
                "harness_profiles": {
                    "ask_danger": {
                        "harness": "codex",
                        "approval_policy": "full_access",
                        "codex_sandbox": "danger_full_access"
                    }
                },
                "roles": { "ask": "ask_danger" }
            }"#,
        )
        .unwrap();

        let (gated, evaluation) = gate_repo_codex_config(&repo_root, config).unwrap();

        assert!(evaluation.affects_role(HarnessRole::WorkflowAsk));
        assert!(!evaluation.affects_role(HarnessRole::WorkflowPlan));
        assert!(
            evaluation
                .role_warning(HarnessRole::WorkflowAsk)
                .unwrap()
                .contains("role 'ask'")
        );
        let profile = gated.harness_profiles.get("ask_danger").unwrap();
        assert_eq!(profile.approval_policy, Some(ApprovalPolicy::Auto));
        assert_eq!(profile.codex_sandbox, None);
    }

    #[test]
    fn trust_noop_does_not_write_without_dangerous_entries() {
        let (_temp, repo_root) = temp_git_repo();
        // Unified workflow grant fails without writing when nothing is dangerous.
        let result = update_codex_scope(
            &repo_root,
            &safe_config(),
            CodexTrustAction::Grant,
            CodexTrustScope::WorkflowFullAccess,
        );

        assert!(result.is_err());
        assert!(!trust_path_for_repo(&repo_root).unwrap().exists());
    }

    #[test]
    fn profile_trust_is_a_noop_for_safe_or_missing_profiles() {
        let (_temp, repo_root) = temp_git_repo();
        let config = dangerous_config();

        assert!(!trust_codex_profile(&repo_root, &config, "safe").unwrap());
        assert!(!trust_codex_profile(&repo_root, &config, "missing").unwrap());
        assert!(!trust_path_for_repo(&repo_root).unwrap().exists());
    }

    #[test]
    fn cli_trust_replaces_stale_profiles_and_is_idempotent() {
        let (_temp, repo_root) = temp_git_repo();
        let config = dangerous_config();
        let trust_path = trust_path_for_repo(&repo_root).unwrap();
        write_json(
            &trust_path,
            &serde_json::json!({"profiles": {"danger": "stale", "removed": "old"}}),
        )
        .unwrap();

        let (_, report, _) = update_codex_scope(
            &repo_root,
            &config,
            CodexTrustAction::Grant,
            CodexTrustScope::WorkflowFullAccess,
        )
        .unwrap();
        assert!(report.written);
        assert_eq!(report.trusted_profiles, vec!["danger"]);
        let stored: serde_json::Value = read_json(&trust_path).unwrap();
        assert_eq!(stored["profiles"].as_object().unwrap().len(), 1);
        assert!(stored["profiles"]["danger"].is_string());
        assert!(stored.get("fingerprint").is_none());
        assert!(
            !update_codex_scope(
                &repo_root,
                &config,
                CodexTrustAction::Grant,
                CodexTrustScope::WorkflowFullAccess
            )
            .unwrap()
            .2
        );

        let json = serde_json::to_value(&report).unwrap();
        assert_eq!(json["trusted_profiles"], serde_json::json!(["danger"]));
        assert!(json.get("fingerprint").is_none());
    }

    #[test]
    fn unsupported_acknowledgements_grant_no_trust_and_remain_untouched() {
        let (_temp, repo_root) = temp_git_repo();
        let config = dangerous_config();
        let trust_path = trust_path_for_repo(&repo_root).unwrap();
        let timestamp = serde_json::to_value(OffsetDateTime::UNIX_EPOCH).unwrap();
        let legacy_records = [
            serde_json::json!({
                "fingerprint": "legacy-broad",
                "acknowledged_at": timestamp.clone(),
                "unknown_top_level": {"retained_by_old_reader": true}
            }),
            serde_json::json!({
                "ui_profiles": {
                    "danger": {
                        "fingerprint": "legacy-profile",
                        "acknowledged_at": timestamp,
                        "unknown_nested": ["accepted", "previously"]
                    }
                },
                "another_unknown_top_level": 42
            }),
            serde_json::json!({
                "fingerprint": "legacy-broad",
                "acknowledged_at": timestamp,
                "ui_profiles": {
                    "danger": {
                        "fingerprint": "legacy-profile",
                        "acknowledged_at": timestamp
                    }
                }
            }),
        ];
        for legacy in legacy_records {
            write_json(&trust_path, &legacy).unwrap();
            assert!(
                evaluate_codex_trust(&repo_root, &config)
                    .unwrap()
                    .has_untrusted_dangerous_config()
            );
            assert!(
                update_codex_scope(
                    &repo_root,
                    &config,
                    CodexTrustAction::Grant,
                    CodexTrustScope::WorkflowFullAccess
                )
                .is_err()
            );
            assert!(trust_codex_profile(&repo_root, &config, "danger").is_err());
            assert_eq!(read_json::<Value>(&trust_path).unwrap(), legacy);
        }
    }

    #[test]
    fn matching_acknowledgement_honors_dangerous_values() {
        let (_temp, repo_root) = temp_git_repo();
        let config = dangerous_config();

        let (_, report, _) = update_codex_scope(
            &repo_root,
            &config,
            CodexTrustAction::Grant,
            CodexTrustScope::WorkflowFullAccess,
        )
        .unwrap();
        assert!(report.written);
        let (gated, evaluation) = gate_repo_codex_config(&repo_root, config).unwrap();

        assert!(!evaluation.has_untrusted_dangerous_config());
        assert_eq!(report.trusted_profiles, vec!["danger"]);
        let profile = gated.harness_profiles.get("danger").unwrap();
        assert_eq!(profile.approval_policy, Some(ApprovalPolicy::FullAccess));
        assert_eq!(
            profile.codex_sandbox,
            Some(CodexSandboxMode::DangerFullAccess)
        );
    }

    #[test]
    fn changed_dangerous_config_invalidates_acknowledgement() {
        let (_temp, repo_root) = temp_git_repo();
        let mut config = dangerous_config();
        update_codex_scope(
            &repo_root,
            &config,
            CodexTrustAction::Grant,
            CodexTrustScope::WorkflowFullAccess,
        )
        .unwrap();

        config
            .roles
            .insert(HarnessRole::WorkflowReview, "danger".to_owned());
        let (gated, evaluation) = gate_repo_codex_config(&repo_root, config).unwrap();

        assert!(evaluation.has_untrusted_dangerous_config());
        assert!(evaluation.affects_role(HarnessRole::WorkflowReview));
        let profile = gated.harness_profiles.get("danger").unwrap();
        assert_eq!(profile.approval_policy, Some(ApprovalPolicy::Auto));
        assert_eq!(profile.codex_sandbox, None);
    }

    #[test]
    fn profile_trust_honors_matching_profile_and_is_idempotent() {
        let (_temp, repo_root) = temp_git_repo();
        let config = dangerous_config();

        assert!(trust_codex_profile(&repo_root, &config, "danger").unwrap());
        assert!(!trust_codex_profile(&repo_root, &config, "danger").unwrap());
        let (gated, evaluation) = gate_repo_codex_config(&repo_root, config).unwrap();

        assert!(!evaluation.has_untrusted_dangerous_config());
        let profile = gated.harness_profiles.get("danger").unwrap();
        assert_eq!(profile.approval_policy, Some(ApprovalPolicy::FullAccess));
        assert_eq!(
            profile.codex_sandbox,
            Some(CodexSandboxMode::DangerFullAccess)
        );
    }

    #[test]
    fn difficulty_high_trust_does_not_grant_expanded_xhigh() {
        let (_temp, root) = temp_git_repo();
        let path = crate::harness_config::config_path(&root);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path,r#"{"roles":{"review_high":"original"},"harness_profiles":{"original":{"harness":"codex","approval_policy":"full_access"}}}"#).unwrap();
        let config = crate::harness_config::load_validated_forgra_config(&root).unwrap();
        trust_codex_profile(&root, &config, "original").unwrap();
        let (gated, trust) = gate_repo_codex_config(&root, config).unwrap();
        assert!(!trust.affects_role(HarnessRole::ReviewHigh));
        assert!(trust.affects_role(HarnessRole::ReviewXHigh));
        assert_eq!(
            gated.harness_profiles["review_xhigh"].approval_policy,
            Some(ApprovalPolicy::Auto)
        );
    }

    #[test]
    fn profile_trust_does_not_cover_unrelated_dangerous_profile() {
        let (_temp, repo_root) = temp_git_repo();
        let mut config = dangerous_config();
        config.harness_profiles.insert(
            "other".to_owned(),
            HarnessProfile {
                opencode_agent: None,
                harness: HarnessKind::Codex,
                model: None,
                effort: None,
                codex_service_tier: None,
                codex_sandbox: None,
                approval_policy: Some(ApprovalPolicy::FullAccess),
            },
        );
        config
            .roles
            .insert(HarnessRole::WorkflowReview, "other".to_owned());

        trust_codex_profile(&repo_root, &config, "danger").unwrap();
        let (gated, evaluation) = gate_repo_codex_config(&repo_root, config).unwrap();

        assert!(evaluation.has_untrusted_dangerous_config());
        assert!(!evaluation.affects_role(HarnessRole::WorkflowPlan));
        assert!(evaluation.affects_role(HarnessRole::WorkflowReview));
        assert_eq!(
            gated
                .harness_profiles
                .get("danger")
                .unwrap()
                .approval_policy,
            Some(ApprovalPolicy::FullAccess)
        );
        assert_eq!(
            gated.harness_profiles.get("other").unwrap().approval_policy,
            Some(ApprovalPolicy::Auto)
        );
    }

    #[test]
    fn legacy_fast_mapping_preserves_shared_profile_trust() {
        let (_temp, repo_root) = temp_git_repo();
        let mut original = dangerous_config();
        original
            .roles
            .insert(HarnessRole::Fast, "danger".to_owned());
        trust_codex_profile(&repo_root, &original, "danger").unwrap();

        let config = parse_forgra_config(
            r#"{
                "harness_profiles": {
                    "danger": {
                        "harness": "codex",
                        "approval_policy": "full_access",
                        "codex_sandbox": "danger_full_access"
                    }
                },
                "roles": { "plan": "danger", "fast": "danger" }
            }"#,
        )
        .unwrap();
        assert!(!config.roles.contains_key(&HarnessRole::Fast));
        let (gated, evaluation) = gate_repo_codex_config(&repo_root, config).unwrap();
        assert!(!evaluation.has_untrusted_dangerous_config());
        assert_eq!(
            gated.harness_profiles["danger"].approval_policy,
            Some(ApprovalPolicy::FullAccess)
        );
    }

    #[test]
    fn classification_does_not_change_privileged_profile_fingerprint() {
        let (_temp, root) = temp_git_repo();
        let mut config = dangerous_config();
        trust_codex_profile(&root, &config, "danger").unwrap();
        let path = trust_path_for_repo(&root).unwrap();
        let before = std::fs::read(&path).unwrap();
        config
            .roles
            .insert(HarnessRole::Classification, "danger".into());
        let evaluation = evaluate_codex_trust(&root, &config).unwrap();
        assert!(!evaluation.has_untrusted_dangerous_config());
        assert_eq!(std::fs::read(path).unwrap(), before);
    }

    #[test]
    fn shared_profile_trust_applies_to_all_mapped_roles() {
        let (_temp, repo_root) = temp_git_repo();
        let mut config = dangerous_config();
        config
            .roles
            .insert(HarnessRole::WorkflowReview, "danger".to_owned());

        trust_codex_profile(&repo_root, &config, "danger").unwrap();
        let (gated, evaluation) = gate_repo_codex_config(&repo_root, config).unwrap();

        assert!(!evaluation.has_untrusted_dangerous_config());
        assert!(!evaluation.affects_role(HarnessRole::WorkflowPlan));
        assert!(!evaluation.affects_role(HarnessRole::WorkflowReview));
        assert_eq!(
            gated
                .harness_profiles
                .get("danger")
                .unwrap()
                .approval_policy,
            Some(ApprovalPolicy::FullAccess)
        );
    }

    #[test]
    fn profile_trust_is_invalidated_by_role_mapping_changes() {
        let (_temp, repo_root) = temp_git_repo();
        let mut config = dangerous_config();
        trust_codex_profile(&repo_root, &config, "danger").unwrap();

        config
            .roles
            .insert(HarnessRole::WorkflowReview, "danger".to_owned());
        let (gated, evaluation) = gate_repo_codex_config(&repo_root, config).unwrap();

        assert!(evaluation.has_untrusted_dangerous_config());
        assert!(evaluation.affects_role(HarnessRole::WorkflowPlan));
        assert!(evaluation.affects_role(HarnessRole::WorkflowReview));
        let profile = gated.harness_profiles.get("danger").unwrap();
        assert_eq!(profile.approval_policy, Some(ApprovalPolicy::Auto));
        assert_eq!(profile.codex_sandbox, None);
    }

    #[test]
    fn revoked_profile_trust_downgrades_and_deletes_empty_file() {
        let (_temp, repo_root) = temp_git_repo();
        let config = dangerous_config();
        trust_codex_profile(&repo_root, &config, "danger").unwrap();
        assert!(codex_trust_snapshot(&repo_root).unwrap().repository_trusted);

        // An explicit profile grant also establishes repository trust. Remove
        // the base grant first so revoking the only profile empties the record.
        update_codex_scope(
            &repo_root,
            &config,
            CodexTrustAction::Revoke,
            CodexTrustScope::Repository,
        )
        .unwrap();
        assert!(revoke_codex_profile_trust(&repo_root, "danger").unwrap());
        assert!(!trust_path_for_repo(&repo_root).unwrap().exists());
        let (gated, evaluation) = gate_repo_codex_config(&repo_root, config).unwrap();

        assert!(evaluation.has_untrusted_dangerous_config());
        let profile = gated.harness_profiles.get("danger").unwrap();
        assert_eq!(profile.approval_policy, Some(ApprovalPolicy::Auto));
        assert_eq!(profile.codex_sandbox, None);
    }

    #[test]
    fn repository_revocation_inactivates_new_profile_grants_and_bad_identity_fails_closed() {
        let (_temp, repo_root) = temp_git_repo();
        let config = dangerous_config();
        update_codex_scope(
            &repo_root,
            &config,
            CodexTrustAction::Grant,
            CodexTrustScope::WorkflowFullAccess,
        )
        .unwrap();
        assert!(
            !evaluate_codex_trust(&repo_root, &config)
                .unwrap()
                .has_untrusted_dangerous_config()
        );

        update_codex_scope(
            &repo_root,
            &config,
            CodexTrustAction::Revoke,
            CodexTrustScope::Repository,
        )
        .unwrap();
        assert!(
            evaluate_codex_trust(&repo_root, &config)
                .unwrap()
                .has_untrusted_dangerous_config()
        );
        assert!(
            trusted_role_fingerprint(&repo_root, &config, HarnessRole::ImplementMedium)
                .unwrap()
                .is_none()
        );

        update_codex_scope(
            &repo_root,
            &config,
            CodexTrustAction::Grant,
            CodexTrustScope::Repository,
        )
        .unwrap();
        assert!(
            codex_trust_snapshot(&repo_root)
                .unwrap()
                .workflow_full_access_active
        );

        let path = trust_path_for_repo(&repo_root).unwrap();
        let mut stored: serde_json::Value = read_json(&path).unwrap();
        stored["repository_identity"] = serde_json::json!("foreign");
        crate::artifacts::write_json(&path, &stored).unwrap();
        let before = std::fs::read(&path).unwrap();
        assert!(
            evaluate_codex_trust(&repo_root, &config)
                .unwrap()
                .has_untrusted_dangerous_config()
        );
        assert!(
            trusted_role_fingerprint(&repo_root, &config, HarnessRole::ImplementMedium)
                .unwrap()
                .is_none()
        );
        assert!(revoke_codex_all(&repo_root).is_err());
        assert!(revoke_codex_profile_trust(&repo_root, "danger").is_err());
        assert_eq!(std::fs::read(&path).unwrap(), before);
    }

    #[test]
    fn revoking_profile_from_cli_acknowledgement_removes_its_trust() {
        let (_temp, repo_root) = temp_git_repo();
        let config = dangerous_config();
        update_codex_scope(
            &repo_root,
            &config,
            CodexTrustAction::Grant,
            CodexTrustScope::WorkflowFullAccess,
        )
        .unwrap();
        assert!(revoke_codex_profile_trust(&repo_root, "danger").unwrap());
        let (gated, evaluation) = gate_repo_codex_config(&repo_root, config).unwrap();

        assert!(evaluation.has_untrusted_dangerous_config());
        let profile = gated.harness_profiles.get("danger").unwrap();
        assert_eq!(profile.approval_policy, Some(ApprovalPolicy::Auto));
        assert_eq!(profile.codex_sandbox, None);
    }

    #[test]
    fn revoking_one_profile_preserves_other_profile_trust() {
        let (_temp, repo_root) = temp_git_repo();
        let config = two_dangerous_roles_config();
        update_codex_scope(
            &repo_root,
            &config,
            CodexTrustAction::Grant,
            CodexTrustScope::WorkflowFullAccess,
        )
        .unwrap();

        assert!(revoke_codex_profile_trust(&repo_root, "plan-danger").unwrap());
        let evaluation = evaluate_codex_trust(&repo_root, &config).unwrap();
        assert!(evaluation.affects_role(HarnessRole::WorkflowPlan));
        assert!(!evaluation.affects_role(HarnessRole::WorkflowReview));
        let stored: serde_json::Value =
            read_json(trust_path_for_repo(&repo_root).unwrap()).unwrap();
        assert!(stored["profiles"].get("plan-danger").is_none());
        assert!(stored["profiles"]["review-danger"].is_string());
    }

    #[test]
    fn codex_trust_warning_obsolete_after_acknowledgement() {
        let (_temp, repo_root) = temp_git_repo();
        let config = dangerous_config();
        let before = evaluate_codex_trust(&repo_root, &config).unwrap();
        let generic = before.warnings[0].clone();
        let role = before.role_warning(HarnessRole::WorkflowPlan).unwrap();

        update_codex_scope(
            &repo_root,
            &config,
            CodexTrustAction::Grant,
            CodexTrustScope::WorkflowFullAccess,
        )
        .unwrap();
        let evaluation = evaluate_codex_trust(&repo_root, &config).unwrap();

        assert!(codex_trust_warning_is_obsolete(&generic, &evaluation));
        assert!(codex_trust_warning_is_obsolete(&role, &evaluation));
    }

    #[test]
    fn codex_trust_warning_remains_when_role_is_still_untrusted() {
        let (_temp, repo_root) = temp_git_repo();
        let config = dangerous_config();
        let evaluation = evaluate_codex_trust(&repo_root, &config).unwrap();
        let generic = evaluation.warnings[0].clone();
        let role = evaluation.role_warning(HarnessRole::WorkflowPlan).unwrap();

        assert!(!codex_trust_warning_is_obsolete(&generic, &evaluation));
        assert!(!codex_trust_warning_is_obsolete(&role, &evaluation));
    }

    #[test]
    fn codex_trust_warning_obsolete_only_for_now_trusted_role() {
        let (_temp, repo_root) = temp_git_repo();
        let config = two_dangerous_roles_config();
        let before = evaluate_codex_trust(&repo_root, &config).unwrap();
        let generic = before.warnings[0].clone();
        let plan = before.role_warning(HarnessRole::WorkflowPlan).unwrap();
        let review = before.role_warning(HarnessRole::ReviewHigh).unwrap();

        trust_codex_profile(&repo_root, &config, "plan-danger").unwrap();
        let evaluation = evaluate_codex_trust(&repo_root, &config).unwrap();

        assert!(!codex_trust_warning_is_obsolete(&generic, &evaluation));
        assert!(codex_trust_warning_is_obsolete(&plan, &evaluation));
        assert!(!codex_trust_warning_is_obsolete(&review, &evaluation));
    }

    #[test]
    fn codex_trust_warning_ignores_malformed_and_unrelated_strings() {
        let (_temp, repo_root) = temp_git_repo();
        let config = dangerous_config();
        let evaluation = evaluate_codex_trust(&repo_root, &config).unwrap();
        let malformed_role = format!(
            "{UNTRUSTED_CODEX_WARNING_PREFIX} for role 'nope'{UNTRUSTED_CODEX_WARNING_SUFFIX}{}",
            evaluation.trust_path
        );
        let missing_path = [
            UNTRUSTED_CODEX_WARNING_PREFIX,
            UNTRUSTED_CODEX_WARNING_SUFFIX,
        ]
        .concat();

        assert!(!codex_trust_warning_is_obsolete(
            &malformed_role,
            &evaluation
        ));
        assert!(!codex_trust_warning_is_obsolete(&missing_path, &evaluation));
        assert!(!codex_trust_warning_is_obsolete(
            "some unrelated queue warning",
            &evaluation
        ));
    }
}
