//! File handling shared by repository trust records. Each provider owns its schema and policy.
use std::fs::{self, File, TryLockError};
use std::io;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use camino::{Utf8Path, Utf8PathBuf};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::artifacts::read_json;
use crate::workflows::types::HarnessKind;

pub(crate) fn trust_path(root: &Utf8Path, harness: HarnessKind) -> Result<Utf8PathBuf> {
    let context = crate::git::RepoContext::resolve(root)
        .with_context(|| {
            format!(
                "resolving {} trust path for '{root}'",
                harness.display_name()
            )
        })?
        .with_context(|| format!("'{root}' is not a git repository"))?;
    Ok(context.trust_path(harness))
}

pub(crate) fn read_trust_json(path: &Utf8Path) -> Result<Option<Value>> {
    read_optional_trust(path)
}

pub(crate) fn read_optional_trust<T: serde::de::DeserializeOwned>(
    path: &Utf8Path,
) -> Result<Option<T>> {
    match read_json(path) {
        Err(error)
            if error
                .downcast_ref::<io::Error>()
                .is_some_and(|error| error.kind() == io::ErrorKind::NotFound) =>
        {
            Ok(None)
        }
        result => result.map(Some),
    }
}

pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

/// Canonical repository identity: SHA-256 over a domain-separated record of
/// the provider id and the canonical Git common directory. Worktrees sharing
/// a common dir therefore share one identity, while different repositories
/// (and different providers' records) do not collide.
pub(crate) fn repository_identity(root: &Utf8Path, harness: HarnessKind) -> Result<String> {
    let common = canonical_common_dir(root)?;
    Ok(repository_identity_for_common_dir(&common, harness))
}

/// Identity from an already-resolved canonical common directory, so callers
/// holding a pre-resolved trust path need no further Git invocation.
pub(crate) fn repository_identity_for_common_dir(
    common: &Utf8Path,
    harness: HarnessKind,
) -> String {
    let common = common
        .canonicalize_utf8()
        .unwrap_or_else(|_| common.to_owned());
    sha256_hex(
        serde_json::json!(["forgra-trust", 2, harness.harness_id(), common.as_str()])
            .to_string()
            .as_bytes(),
    )
}

/// Common directory recovered from a resolved trust path
/// (`<common>/info/forgra-<provider>-trust.json`).
pub(crate) fn trust_path_common_dir(path: &Utf8Path) -> Option<Utf8PathBuf> {
    path.parent()?.parent().map(Utf8Path::to_path_buf)
}

/// Canonical common-dir path string for identity comparisons. Git reports a
/// lexical absolute path, so resolve symlinks and Windows path casing when the
/// directory exists; worktrees sharing a common dir then produce one identity.
pub(crate) fn canonical_common_dir(root: &Utf8Path) -> Result<Utf8PathBuf> {
    let common = crate::git::GitRepo::require(root)?.common_dir()?;
    Ok(common.canonicalize_utf8().unwrap_or(common))
}

/// True when a legacy `root`-bound record resolves to a worktree sharing the
/// same canonical common dir as `root`. Corrupt/missing paths fail closed.
pub(crate) fn legacy_root_shares_common_dir(root: &Utf8Path, legacy_root: &Utf8Path) -> bool {
    let Ok(expected) = canonical_common_dir(root) else {
        return false;
    };
    if legacy_root == root {
        return true;
    }
    canonical_common_dir(legacy_root).is_ok_and(|common| common == expected)
}

// Atomic replacement changes the data file's identity. All writers lock the same
// persistent sibling across the entire read, update and replacement or removal.
pub(crate) fn lock_trust(path: &Utf8Path, provider: &str) -> Result<File> {
    let lock_path = path.with_extension("lock");
    if let Some(parent) = lock_path.parent() {
        fs::create_dir_all(parent).with_context(|| format!("creating {parent}"))?;
    }
    let file = File::options()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(&lock_path)
        .with_context(|| format!("opening {provider} trust lock at {lock_path}"))?;
    let deadline = Instant::now() + Duration::from_millis(250);
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(file),
            Err(TryLockError::WouldBlock) => {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    bail!("{provider} trust is busy at {lock_path}, retry the update");
                }
                std::thread::sleep(remaining.min(Duration::from_millis(10)));
            }
            Err(TryLockError::Error(error)) => {
                return Err(error).with_context(|| format!("locking {lock_path}"));
            }
        }
    }
}
