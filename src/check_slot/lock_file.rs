use std::fs::{self, File, TryLockError};
use std::io::{self, Read, Seek, Write};
use std::path::Path;

use uuid::Uuid;

pub const HELD_SLOT_ENV: &str = "FORGRA_HELD_CHECK_SLOT";

/// Shared by the task runner and Forgra's repository-local Cargo helper.
pub struct SlotFile {
    pub owner: Uuid,
    file: File,
}

impl SlotFile {
    pub fn open(common_dir: &Path) -> io::Result<Self> {
        let state = common_dir.join(".forgra");
        fs::create_dir_all(&state)?;
        let path = state.join("checks.lock");
        let file = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)?;
        Ok(Self {
            file,
            owner: Uuid::nil(),
        })
    }

    pub fn try_acquire(&mut self) -> io::Result<bool> {
        let inherited = std::env::var(HELD_SLOT_ENV)
            .ok()
            .and_then(|value| value.parse().ok());
        self.try_acquire_for(inherited)
    }

    pub(super) fn try_acquire_for(&mut self, inherited: Option<Uuid>) -> io::Result<bool> {
        // Only an exclusive holder can start a batch. Every member, including a
        // nested helper, pins that batch with a shared lock until its work ends.
        let owner = match self.file.try_lock() {
            Ok(()) => {
                let owner = Uuid::new_v4();
                self.file.rewind()?;
                self.file.write_all(owner.as_bytes())?;
                self.file.unlock()?;
                owner
            }
            Err(TryLockError::WouldBlock) => match inherited {
                Some(owner) => owner,
                None => return Ok(false),
            },
            Err(TryLockError::Error(error)) => return Err(error),
        };
        match self.file.try_lock_shared() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => return Ok(false),
            Err(TryLockError::Error(error)) => return Err(error),
        }
        // Another batch could have won the gap between the exclusive and shared
        // locks. Compare the UUID only after acquiring the shared lock.
        self.file.rewind()?;
        let mut current = [0; 16];
        match self.file.read_exact(&mut current) {
            Ok(()) if owner.as_bytes() == &current => {
                self.owner = owner;
                return Ok(true);
            }
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => {}
            Err(e) => return Err(e),
        }
        self.file.unlock()?;
        Ok(false)
    }
}

#[cfg(unix)]
impl std::os::fd::AsFd for SlotFile {
    fn as_fd(&self) -> std::os::fd::BorrowedFd<'_> {
        self.file.as_fd()
    }
}
