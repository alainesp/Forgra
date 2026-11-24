mod lock_file;

pub(crate) use lock_file::{HELD_SLOT_ENV, SlotFile};
use std::time::Duration;

use anyhow::{Context, Result};
use camino::Utf8Path;

use crate::git::GitRepo;

pub(crate) async fn acquire(repo: &GitRepo) -> Result<SlotFile> {
    acquire_in(&repo.common_dir()?).await
}

pub(crate) async fn acquire_for_commands(
    repo: Option<&GitRepo>,
    cwd: &Utf8Path,
) -> Result<Option<SlotFile>> {
    if let Some(repo) = repo {
        return acquire(repo).await.map(Some);
    }
    let Some(common_dir) = GitRepo::discover_common_dir(cwd)? else {
        return Ok(None);
    };
    acquire_in(&common_dir).await.map(Some)
}

/// Closing the handle, including on process exit, releases the slot to other Forgra processes.
async fn acquire_in(common_dir: &Utf8Path) -> Result<SlotFile> {
    let mut slot = SlotFile::open(common_dir.as_std_path())
        .with_context(|| format!("opening check suite slot in {common_dir}"))?;
    while !slot
        .try_acquire()
        .with_context(|| format!("locking check suite slot in {common_dir}"))?
    {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    Ok(slot)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nested_checks_pin_their_batch_and_stale_owners_wait() {
        let dir = tempfile::tempdir().unwrap();
        let open = || SlotFile::open(dir.path()).unwrap();
        let mut first = open();
        assert!(first.try_acquire_for(None).unwrap());
        let first_owner = first.owner;
        let mut nested = open();
        assert!(nested.try_acquire_for(Some(first_owner)).unwrap());
        drop(first);
        let mut second = open();
        assert!(!second.try_acquire_for(None).unwrap());
        drop(nested);
        assert!(second.try_acquire_for(None).unwrap());
        let mut late = open();
        assert!(!late.try_acquire_for(Some(first_owner)).unwrap());
        assert!(late.try_acquire_for(Some(second.owner)).unwrap());
    }
}
