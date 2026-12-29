//! Shared Review-chat Full Access trust (`forgra-review-trust.json`).
//!
//! Version 2 tags each fingerprint with the provider ids that granted it, so
//! revoking one provider never touches another provider's entries. Legacy
//! version 1 untagged fingerprints remain readable and are migrated (as
//! unattributed entries, still trusted) on the next grant.
use anyhow::{Context, Result, bail, ensure};
use camino::{Utf8Path, Utf8PathBuf};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

use crate::trust_store::{lock_trust, read_trust_json, sha256_hex, trust_path};
use crate::workflows::types::{HarnessKind, HarnessRole};

pub(crate) const ROLE: HarnessRole = HarnessRole::ReviewHigh;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct LegacyGrants {
    version: u8,
    fingerprints: BTreeSet<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct GrantsV2 {
    version: u8,
    /// fingerprint -> provider harness ids (`[]` = migrated legacy entry)
    fingerprints: BTreeMap<String, Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Loaded {
    map: BTreeMap<String, Vec<String>>,
    legacy: BTreeSet<String>,
}

impl Loaded {
    fn empty() -> Self {
        Self {
            map: BTreeMap::new(),
            legacy: BTreeSet::new(),
        }
    }
    /// Any entry (tagged for this provider, tagged for another handled by
    /// caller checks, or legacy/unattributed) counts as trusted only when
    /// it is legacy, unattributed, or tagged for `provider`.
    pub(crate) fn trusted(&self, fingerprint: &str, provider: &str) -> bool {
        if self.legacy.contains(fingerprint) {
            return true;
        }
        match self.map.get(fingerprint) {
            Some(tags) => tags.is_empty() || tags.iter().any(|t| t == provider),
            None => false,
        }
    }
    /// Count of entries tagged for `provider` (plus recomputable legacy).
    pub(crate) fn count_for(&self, provider: &str, recomputable: Option<&str>) -> usize {
        let mut n = 0;
        for tags in self.map.values() {
            if tags.iter().any(|t| t == provider) {
                n += 1;
            }
        }
        if let Some(fp) = recomputable {
            if self.legacy.contains(fp) {
                n += 1;
            } else if self.map.get(fp).is_some_and(Vec::is_empty) {
                // A legacy entry migrated to an unattributed v2 entry still
                // authorizes the recomputable current scope for every provider.
                n += 1;
            }
        }
        n
    }
}

pub(crate) fn review_path(root: &Utf8Path) -> Result<Utf8PathBuf> {
    Ok(trust_path(root, HarnessKind::Codex)?.with_file_name("forgra-review-trust.json"))
}

fn load_at(path: &Utf8Path) -> Result<Loaded> {
    let Some(value) = read_trust_json(path)? else {
        return Ok(Loaded::empty());
    };
    let version = value
        .get("version")
        .and_then(serde_json::Value::as_u64)
        .with_context(|| format!("Unsupported Review trust record at {path}"))?;
    match version {
        1 => {
            let record: LegacyGrants = serde_json::from_value(value)
                .with_context(|| format!("parsing Review trust at {path}"))?;
            Ok(Loaded {
                map: BTreeMap::new(),
                legacy: record.fingerprints,
            })
        }
        2 => {
            let record: GrantsV2 = serde_json::from_value(value)
                .with_context(|| format!("parsing Review trust at {path}"))?;
            Ok(Loaded {
                map: record.fingerprints,
                legacy: BTreeSet::new(),
            })
        }
        _ => bail!("Unsupported Review trust record version {version} at {path}"),
    }
}

pub(crate) fn load(root: &Utf8Path) -> Result<Loaded> {
    load_at(&review_path(root)?)
}

/// Fingerprint of the current ReviewHigh scope for a provider, mirroring the
/// TUI ReviewScope identity (agent defaults to none/provider default).
pub(crate) fn current_fingerprint(
    root: &Utf8Path,
    config: &crate::harness_config::ForgraConfig,
    harness: HarnessKind,
    agent: Option<&str>,
) -> Result<String> {
    use crate::harness_config::{profile_for_role_or_default, profile_name_for_role_or_default};
    let common = crate::git::GitRepo::require(root)?.common_dir()?;
    let profile = profile_name_for_role_or_default(config, ROLE);
    let roles: Vec<_> = config
        .roles
        .iter()
        .filter(|(_, name)| **name == profile)
        .collect();
    let identity = serde_json::json!({
        "repository": common,
        "review_high": profile,
        "roles": roles,
        "settings": profile_for_role_or_default(config, ROLE),
        "selected": harness.real_kind(),
        "agent": agent,
    });
    Ok(sha256_hex(identity.to_string().as_bytes()))
}

pub(crate) fn grant(root: &Utf8Path, fingerprint: &str, provider: HarnessKind) -> Result<bool> {
    let path = review_path(root)?;
    let _lock = lock_trust(&path, "Review")?;
    let mut loaded = load_at(&path)?;
    let provider_id = provider.harness_id();
    let already = loaded.trusted(fingerprint, provider_id)
        && loaded
            .map
            .get(fingerprint)
            .is_some_and(|t| t.iter().any(|x| x == provider_id));
    if already && loaded.legacy.is_empty() {
        return Ok(false);
    }
    // Migrate legacy entries to unattributed v2 entries.
    for fp in std::mem::take(&mut loaded.legacy) {
        loaded.map.entry(fp).or_default();
    }
    let tags = loaded.map.entry(fingerprint.to_owned()).or_default();
    if !tags.iter().any(|t| t == provider_id) {
        tags.push(provider_id.to_owned());
        tags.sort();
    }
    crate::artifacts::write_json(
        &path,
        &GrantsV2 {
            version: 2,
            fingerprints: loaded.map,
        },
    )?;
    Ok(!already)
}

/// Remove entries tagged for `provider` plus the recomputable legacy entry
/// for that provider. Other providers' entries are preserved.
pub(crate) fn revoke_provider(
    root: &Utf8Path,
    provider: HarnessKind,
    recomputable: Option<&str>,
) -> Result<bool> {
    let path = review_path(root)?;
    if !path.try_exists()? {
        return Ok(false);
    }
    let _lock = lock_trust(&path, "Review")?;
    let mut loaded = load_at(&path)?;
    let provider_id = provider.harness_id();
    let mut removed = false;
    if let Some(fp) = recomputable
        && loaded.legacy.remove(fp)
    {
        removed = true;
    }
    let mut kept = BTreeMap::new();
    for (fp, tags) in loaded.map {
        if tags.is_empty() && recomputable == Some(fp.as_str()) {
            removed = true;
            continue;
        }
        let had_provider = tags.iter().any(|t| t == provider_id);
        if had_provider {
            removed = true;
        }
        let remaining: Vec<String> = tags
            .iter()
            .filter(|t| t.as_str() != provider_id)
            .cloned()
            .collect();
        // Keep entries still tagged for others, plus unattributed
        // legacy-migrated entries (empty tags).
        if !remaining.is_empty() || tags.is_empty() {
            kept.insert(fp, remaining);
        }
    }
    if !removed {
        return Ok(false);
    }
    // Preserve any untouched legacy entries as unattributed v2 entries.
    for fp in loaded.legacy {
        kept.entry(fp).or_default();
    }
    crate::artifacts::write_json(
        &path,
        &GrantsV2 {
            version: 2,
            fingerprints: kept,
        },
    )?;
    Ok(true)
}

/// Clear every entry for one provider and report whether anything changed.
/// Used by `revoke all` for that provider.
pub(crate) fn revoke_all_for_provider(
    root: &Utf8Path,
    provider: HarnessKind,
    recomputable: Option<&str>,
) -> Result<bool> {
    revoke_provider(root, provider, recomputable)
}

pub(crate) fn provider_trusted(
    root: &Utf8Path,
    provider: HarnessKind,
    recomputable: Option<&str>,
) -> Result<bool> {
    let loaded = load(root)?;
    Ok(loaded.count_for(provider.harness_id(), recomputable) > 0)
}

pub(crate) fn ensure_review_full_access(
    config: &crate::harness_config::ForgraConfig,
) -> Result<()> {
    use crate::harness_adapters::ApprovalPolicy;
    use crate::harness_config::profile_for_role_or_default;
    ensure!(
        profile_for_role_or_default(config, ROLE).approval_policy
            == Some(ApprovalPolicy::FullAccess),
        "Review High does not request Full Access; nothing was written"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::temp_git_repo;

    #[test]
    fn legacy_entries_stay_trusted_and_tags_are_provider_specific() -> Result<()> {
        let (_t, root) = temp_git_repo();
        let path = review_path(&root)?;
        // Legacy v1
        crate::artifacts::write_json(
            &path,
            &serde_json::json!({"version":1,"fingerprints":["legacy-fp"]}),
        )?;
        let loaded = load(&root)?;
        assert!(loaded.trusted("legacy-fp", "codex"));
        assert!(loaded.trusted("legacy-fp", "opencode"));
        // Grant for codex migrates legacy to unattributed.
        grant(&root, "codex-fp", HarnessKind::Codex)?;
        let loaded = load(&root)?;
        assert!(loaded.trusted("codex-fp", "codex"));
        assert!(!loaded.trusted("codex-fp", "opencode"));
        assert!(loaded.trusted("legacy-fp", "opencode"));
        // Grant for opencode, then revoke codex only.
        grant(&root, "codex-fp", HarnessKind::OpenCode)?;
        assert!(loaded_trusted(&root, "codex-fp", "opencode"));
        revoke_provider(&root, HarnessKind::Codex, Some("legacy-fp"))?;
        assert!(!loaded_trusted(&root, "codex-fp", "codex"));
        assert!(loaded_trusted(&root, "codex-fp", "opencode"));
        // legacy-fp was recomputable for codex, so it is gone.
        assert!(!loaded_trusted(&root, "legacy-fp", "opencode"));
        Ok(())
    }

    fn loaded_trusted(root: &Utf8Path, fp: &str, provider: &str) -> bool {
        load(root).unwrap().trusted(fp, provider)
    }
}
