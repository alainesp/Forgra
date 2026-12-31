use std::fs::{self, File, OpenOptions, TryLockError};

use serde::{Deserialize, Serialize};

use super::*;

const TUI_OWNER_LOCK_FILE: &str = "tui-owner.lock";
const TUI_OWNER_INFO_FILE: &str = "tui-owner.json";
const PASSIVE_TUI_WARNING: &str =
    "This TUI is passive because another Forgra TUI owns this workspace.";

#[derive(Debug)]
pub(super) struct TuiOwnerLock {
    _file: File,
    owner_path: Utf8PathBuf,
}

#[derive(Debug)]
pub(super) struct TuiOwnershipAttempt {
    pub(super) owner: Option<TuiOwnerLock>,
    pub(super) warning: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub(in crate::tui) struct TuiOwnerInfo {
    pub(in crate::tui) pid: u32,
    pub(in crate::tui) executable: Option<String>,
    pub(in crate::tui) cwd: String,
    pub(in crate::tui) started_at: OffsetDateTime,
}

impl TuiOwnerLock {
    pub(super) fn acquire(base: &Utf8Path, cwd: &Utf8Path) -> TuiOwnershipAttempt {
        match Self::try_acquire(base, cwd) {
            Ok(Some(owner)) => TuiOwnershipAttempt {
                owner: Some(owner),
                warning: None,
            },
            Ok(None) => TuiOwnershipAttempt {
                owner: None,
                warning: Some(format!(
                    "{PASSIVE_TUI_WARNING} Task launch, resume, stop, queue mutation, model refresh, and worktree prune are disabled."
                )),
            },
            Err(error) => TuiOwnershipAttempt {
                owner: None,
                warning: Some(format!(
                    "{PASSIVE_TUI_WARNING} Workspace ownership could not be acquired: {error:#}"
                )),
            },
        }
    }

    pub(super) fn acquire_with_repo(
        base: &Utf8Path,
        cwd: &Utf8Path,
        repo: Option<&GitRepo>,
    ) -> TuiOwnershipAttempt {
        match Self::try_acquire_with_repo(base, cwd, repo) {
            Ok(Some(owner)) => TuiOwnershipAttempt {
                owner: Some(owner),
                warning: None,
            },
            Ok(None) => TuiOwnershipAttempt {
                owner: None,
                warning: Some(format!(
                    "{PASSIVE_TUI_WARNING} Task launch, resume, stop, queue mutation, model refresh, and worktree prune are disabled."
                )),
            },
            Err(error) => TuiOwnershipAttempt {
                owner: None,
                warning: Some(format!(
                    "{PASSIVE_TUI_WARNING} Workspace ownership could not be acquired: {error:#}"
                )),
            },
        }
    }

    pub(super) fn try_acquire(base: &Utf8Path, cwd: &Utf8Path) -> Result<Option<Self>> {
        ensure_forgra_runtime_ignored(base)?;
        Self::try_acquire_locked(base, cwd)
    }

    fn try_acquire_with_repo(
        base: &Utf8Path,
        cwd: &Utf8Path,
        repo: Option<&GitRepo>,
    ) -> Result<Option<Self>> {
        if let Some(repo) = repo {
            repo.ensure_forgra_excluded()
                .with_context(|| format!("ensuring .forgra/ is ignored for {}", repo.root))?;
        }
        Self::try_acquire_locked(base, cwd)
    }

    fn try_acquire_locked(base: &Utf8Path, cwd: &Utf8Path) -> Result<Option<Self>> {
        let dir = forgra_root(base);
        fs::create_dir_all(&dir).with_context(|| format!("creating TUI owner directory {dir}"))?;
        let lock_path = dir.join(TUI_OWNER_LOCK_FILE);
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&lock_path)
            .with_context(|| format!("opening TUI owner lock {lock_path}"))?;
        match file.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => return Ok(None),
            Err(TryLockError::Error(error)) => {
                return Err(error).with_context(|| format!("locking TUI owner lock {lock_path}"));
            }
        }

        let owner_path = dir.join(TUI_OWNER_INFO_FILE);
        report_stale_owner_if_present(base, cwd, &owner_path);
        let owner = Self {
            _file: file,
            owner_path,
        };
        owner.write_info(cwd)?;
        Ok(Some(owner))
    }

    fn write_info(&self, cwd: &Utf8Path) -> Result<()> {
        let executable = std::env::current_exe()
            .ok()
            .map(|path| path.display().to_string());
        let info = TuiOwnerInfo {
            pid: std::process::id(),
            executable,
            cwd: cwd.to_string(),
            started_at: OffsetDateTime::now_utc(),
        };
        crate::artifacts::write_json(&self.owner_path, &info)
            .with_context(|| format!("writing TUI owner info {}", self.owner_path))
    }
}

impl TuiOwnerInfo {
    fn into_previous_owner(self) -> crate::crash::PreviousTuiOwner {
        crate::crash::PreviousTuiOwner {
            pid: Some(self.pid),
            executable: self.executable,
            cwd: Some(self.cwd),
            started_at: Some(self.started_at.to_string()),
        }
    }
}

fn report_stale_owner_if_present(base: &Utf8Path, cwd: &Utf8Path, owner_path: &Utf8Path) {
    if !owner_path.is_file() {
        return;
    }
    let previous = crate::artifacts::read_json::<TuiOwnerInfo>(owner_path)
        .map(TuiOwnerInfo::into_previous_owner)
        .unwrap_or_default();
    let _ = crate::crash::report_tui_owner_lost(base, cwd, previous);
}

impl Drop for TuiOwnerLock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.owner_path);
    }
}

fn ensure_forgra_runtime_ignored(base: &Utf8Path) -> Result<()> {
    let Some(repo) = GitRepo::discover(base)
        .with_context(|| format!("discovering git repository for {base}"))?
    else {
        return Ok(());
    };
    repo.ensure_forgra_excluded()
        .with_context(|| format!("ensuring .forgra/ is ignored for {}", repo.root))
}
