//! Shared test temporary directory with Windows read-only-safe teardown.
//!
//! Included by `src/test_support.rs`, `tests/support/mod.rs`, and
//! `tests/fixtures/build.rs` so every test and build-time temporary directory
//! uses the same cleanup path. It depends only on `std` and `tempfile`.

use std::io;
use std::path::Path;

#[cfg(windows)]
use std::fs;
#[cfg(windows)]
use std::time::Duration;

pub struct TestTempDir(Option<tempfile::TempDir>);

impl TestTempDir {
    pub fn new() -> io::Result<Self> {
        Ok(Self(Some(tempfile::tempdir()?)))
    }
}

impl std::ops::Deref for TestTempDir {
    type Target = tempfile::TempDir;

    fn deref(&self) -> &Self::Target {
        self.0.as_ref().expect("TestTempDir already dropped")
    }
}

impl AsRef<Path> for TestTempDir {
    fn as_ref(&self) -> &Path {
        self.path()
    }
}

impl Drop for TestTempDir {
    fn drop(&mut self) {
        #[cfg(not(windows))]
        {
            let _ = self.0.take();
        }
        #[cfg(windows)]
        {
            let Some(dir) = self.0.take() else {
                return;
            };
            remove_dir_all_windows(&dir.keep());
        }
    }
}

#[cfg(windows)]
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;

#[cfg(windows)]
fn is_reparse_point_or_symlink(meta: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;

    meta.file_type().is_symlink() || (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0)
}

#[cfg(windows)]
#[allow(clippy::permissions_set_readonly_false)]
fn clear_readonly_if_needed(path: &Path, meta: &fs::Metadata) {
    if meta.permissions().readonly() {
        let mut permissions = meta.permissions();
        permissions.set_readonly(false);
        let _ = fs::set_permissions(path, permissions);
    }
}

#[cfg(windows)]
#[allow(dead_code)]
pub fn clear_readonly_recursive(dir: &Path) {
    let Ok(meta) = fs::symlink_metadata(dir) else {
        return;
    };
    if is_reparse_point_or_symlink(&meta) || !meta.is_dir() {
        return;
    }
    clear_readonly_if_needed(dir, &meta);
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if file_type.is_symlink() {
            continue;
        }
        let entry_path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&entry_path) else {
            continue;
        };
        if is_reparse_point_or_symlink(&meta) {
            continue;
        }
        if meta.is_dir() {
            clear_readonly_recursive(&entry_path);
        } else {
            clear_readonly_if_needed(&entry_path, &meta);
        }
    }
}

#[cfg(windows)]
fn is_retryable_windows_remove_error(err: &io::Error) -> bool {
    err.kind() == io::ErrorKind::PermissionDenied
        || matches!(err.raw_os_error(), Some(5 | 32 | 33 | 145))
}

#[cfg(windows)]
fn remove_dir_all_windows(path: &Path) {
    match fs::remove_dir_all(path) {
        Ok(()) => return,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return,
        Err(_) => {}
    }
    clear_readonly_recursive(path);
    const RETRY_DELAYS_MS: [u64; 3] = [10, 25, 50];
    for delay_ms in RETRY_DELAYS_MS {
        match fs::remove_dir_all(path) {
            Ok(()) => return,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return,
            Err(err) if is_retryable_windows_remove_error(&err) => {
                std::thread::sleep(Duration::from_millis(delay_ms));
                clear_readonly_recursive(path);
            }
            Err(_) => return,
        }
    }
    let _ = fs::remove_dir_all(path);
}
