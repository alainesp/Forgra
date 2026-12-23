//! File handling shared by repository trust records. Each provider owns its schema and policy.
use std::fs::{self, File, TryLockError};
use std::io;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use camino::{Utf8Path, Utf8PathBuf};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::artifacts::read_json;
use crate::git::run_git_at;
use crate::workflows::types::HarnessKind;

pub(crate) fn trust_path(root: &Utf8Path, harness: HarnessKind) -> Result<Utf8PathBuf> {
    let file = format!("info/forgra-{}-trust.json", harness.command_name());
    let path = run_git_at(root, ["rev-parse", "--git-path", &file]).with_context(|| {
        format!(
            "resolving {} trust path for '{root}'",
            harness.display_name()
        )
    })?;
    Ok(root.join(path.trim()))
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
