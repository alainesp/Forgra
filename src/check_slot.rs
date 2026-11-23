use std::fs::{self, File, TryLockError};
use std::time::Duration;

use anyhow::{Context, Result};
use camino::Utf8Path;

use crate::artifacts::forgra_root;
use crate::git::GitRepo;

pub(crate) async fn acquire(repo: &GitRepo) -> Result<File> {
    acquire_in(&repo.common_dir()?).await
}

pub(crate) async fn acquire_for_commands(
    repo: Option<&GitRepo>,
    cwd: &Utf8Path,
) -> Result<Option<File>> {
    if let Some(repo) = repo {
        return acquire(repo).await.map(Some);
    }
    let Some(common_dir) = GitRepo::discover_common_dir(cwd)? else {
        return Ok(None);
    };
    acquire_in(&common_dir).await.map(Some)
}

/// Closing the handle, including on process exit, releases the slot to other Forgra processes.
async fn acquire_in(common_dir: &Utf8Path) -> Result<File> {
    let state = forgra_root(common_dir);
    fs::create_dir_all(&state)?;
    let path = state.join("checks.lock");
    let file = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&path)
        .with_context(|| format!("opening check suite lock {path}"))?;
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(file),
            Err(TryLockError::WouldBlock) => tokio::time::sleep(Duration::from_millis(100)).await,
            Err(TryLockError::Error(error)) => {
                return Err(error).with_context(|| format!("locking check suite slot {path}"));
            }
        }
    }
}
