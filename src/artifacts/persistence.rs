#[cfg(test)]
use std::cell::RefCell;
use std::fs;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
#[cfg(windows)]
use std::{thread, time::Duration};

use anyhow::{Context, Result};
use tempfile::{Builder as TempFileBuilder, NamedTempFile};

#[cfg(windows)]
const WINDOWS_PERSIST_RETRY_DELAYS_MS: [u64; 7] = [10, 25, 50, 100, 200, 400, 800];

#[cfg(test)]
type BeforePersistFaultHook = Box<dyn Fn(&Path) -> Result<()>>;

#[cfg(test)]
thread_local! {
    static BEFORE_PERSIST_FAULT_HOOK: RefCell<Option<BeforePersistFaultHook>> =
        RefCell::new(None);
}

#[cfg(test)]
pub(crate) struct PersistenceFaultGuard {
    previous: Option<BeforePersistFaultHook>,
}

#[cfg(test)]
impl Drop for PersistenceFaultGuard {
    fn drop(&mut self) {
        BEFORE_PERSIST_FAULT_HOOK.with(|hook| {
            *hook.borrow_mut() = self.previous.take();
        });
    }
}

#[cfg(test)]
pub(crate) fn set_before_persist_fault_hook(
    hook: impl Fn(&Path) -> Result<()> + 'static,
) -> PersistenceFaultGuard {
    let previous = BEFORE_PERSIST_FAULT_HOOK.with(|slot| slot.borrow_mut().replace(Box::new(hook)));
    PersistenceFaultGuard { previous }
}

pub(crate) fn write_atomic_text(path: impl AsRef<Path>, text: &str) -> Result<()> {
    write_atomic_bytes(path, text.as_bytes())
}

pub(crate) fn write_atomic_bytes(path: impl AsRef<Path>, bytes: &[u8]) -> Result<()> {
    let path = path.as_ref();
    // Workflow starts can stage retry evidence before publishing the execution.
    // Never replace an earlier attempt's evidence, even if publication fails.
    if super::paths::is_execution_retry_file(path) {
        anyhow::ensure!(
            write_atomic_bytes_noclobber(path, bytes)?,
            "retry evidence already exists at {}",
            path.display()
        );
        return Ok(());
    }
    stage_atomic_bytes(path, bytes, persist_temp_file_replace)
}

pub(crate) fn write_atomic_text_noclobber(path: impl AsRef<Path>, text: &str) -> Result<bool> {
    write_atomic_bytes_noclobber(path, text.as_bytes())
}

pub(crate) fn write_atomic_bytes_noclobber(path: impl AsRef<Path>, bytes: &[u8]) -> Result<bool> {
    stage_atomic_bytes(path.as_ref(), bytes, persist_temp_file_noclobber)
}

fn stage_atomic_bytes<T>(
    path: &Path,
    bytes: &[u8],
    persist: impl FnOnce(NamedTempFile, &Path) -> io::Result<T>,
) -> Result<T> {
    #[cfg(test)]
    crate::tui::guarded_fs::check();
    let parent = CreatedParentGuard::prepare(path)?;
    let mut file = temp_file_for(path, ".forgra-write-")
        .with_context(|| format!("creating temporary file for {}", path.display()))?;
    file.write_all(bytes)
        .with_context(|| format!("writing temporary file for {}", path.display()))?;
    let result = finalize_temp_file(file, path, persist)?;
    parent.commit();
    Ok(result)
}

pub(crate) fn copy_file_atomic(
    source: impl AsRef<Path>,
    destination: impl AsRef<Path>,
) -> Result<u64> {
    let source = source.as_ref();
    let destination = destination.as_ref();
    let parent = CreatedParentGuard::prepare(destination)?;
    let mut source_file =
        fs::File::open(source).with_context(|| format!("opening {}", source.display()))?;
    let mut file = temp_file_for(destination, ".forgra-copy-")
        .with_context(|| format!("creating temporary file for {}", destination.display()))?;
    let bytes = io::copy(&mut source_file, file.as_file_mut()).with_context(|| {
        format!(
            "copying {} to temporary file for {}",
            source.display(),
            destination.display()
        )
    })?;
    finalize_temp_file(file, destination, persist_temp_file_replace)?;
    parent.commit();
    Ok(bytes)
}

struct CreatedParentGuard {
    created: Option<PathBuf>,
}

impl CreatedParentGuard {
    fn prepare(path: &Path) -> Result<Self> {
        let Some(parent) = non_empty_parent(path) else {
            return Ok(Self { created: None });
        };
        if parent.exists() {
            return Ok(Self { created: None });
        }
        fs::create_dir_all(parent)?;
        Ok(Self {
            created: Some(parent.to_path_buf()),
        })
    }

    fn commit(mut self) {
        self.created = None;
    }
}

impl Drop for CreatedParentGuard {
    fn drop(&mut self) {
        let Some(parent) = self.created.as_deref() else {
            return;
        };
        if fs::read_dir(parent).is_ok_and(|mut entries| entries.next().is_none()) {
            let _ = fs::remove_dir(parent);
        }
    }
}

pub(super) fn ensure_parent_dir(path: &Path) -> Result<()> {
    let Some(parent) = non_empty_parent(path) else {
        return Ok(());
    };
    fs::create_dir_all(parent)?;
    Ok(())
}

pub(crate) fn remove_file_if_exists(path: impl AsRef<Path>) -> Result<()> {
    let path = path.as_ref();
    match fs::remove_file(path) {
        Ok(()) => {
            sync_parent_dir_best_effort(path);
            Ok(())
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error).with_context(|| format!("removing {}", path.display())),
    }
}

pub(crate) fn sync_parent_dir_best_effort(path: &Path) {
    #[cfg(windows)]
    {
        // Opening a directory for `sync_all` on Windows fails with
        // ERROR_ACCESS_DENIED; directory metadata durability is handled by
        // the filesystem once the atomic rename has completed.
        let _ = path;
    }
    #[cfg(not(windows))]
    {
        let Some(parent) = non_empty_parent(path) else {
            return;
        };
        match fs::OpenOptions::new().read(true).open(parent) {
            Ok(dir) => {
                if let Err(error) = dir.sync_all() {
                    tracing::debug!(
                        "best-effort parent directory sync failed for {}: {error}",
                        parent.display()
                    );
                }
            }
            Err(error) => {
                tracing::debug!(
                    "best-effort parent directory open failed for {}: {error}",
                    parent.display()
                );
            }
        }
    }
}

fn temp_file_for(path: &Path, prefix: &str) -> io::Result<NamedTempFile> {
    let parent = temp_parent_dir(path);
    // tempfile passes both names directly to Win32. Use the extended-length
    // parent for both sides of the rename, including a not-yet-created target.
    #[cfg(windows)]
    let parent = fs::canonicalize(parent)?;
    TempFileBuilder::new()
        .prefix(prefix)
        .suffix(".tmp")
        .tempfile_in(parent)
}

fn finalize_temp_file<T>(
    mut file: NamedTempFile,
    path: &Path,
    persist: impl FnOnce(NamedTempFile, &Path) -> io::Result<T>,
) -> Result<T> {
    file.flush()
        .with_context(|| format!("flushing temporary file for {}", path.display()))?;
    file.as_file()
        .sync_all()
        .with_context(|| format!("syncing temporary file for {}", path.display()))?;
    maybe_fail_before_persist(path)?;
    let result = persist(file, path).with_context(|| format!("persisting {}", path.display()))?;
    sync_parent_dir_best_effort(path);
    Ok(result)
}

fn temp_parent_dir(path: &Path) -> &Path {
    non_empty_parent(path).unwrap_or_else(|| Path::new("."))
}

fn non_empty_parent(path: &Path) -> Option<&Path> {
    path.parent()
        .filter(|parent| !parent.as_os_str().is_empty())
}

#[cfg(test)]
fn maybe_fail_before_persist(path: &Path) -> Result<()> {
    let path = PathBuf::from(path);
    BEFORE_PERSIST_FAULT_HOOK.with(|hook| {
        let hook = hook.borrow();
        if let Some(hook) = hook.as_ref() {
            hook(&path)
        } else {
            Ok(())
        }
    })
}

#[cfg(not(test))]
fn maybe_fail_before_persist(_path: &Path) -> Result<()> {
    Ok(())
}

fn persist_temp_file_replace(file: NamedTempFile, path: &Path) -> io::Result<()> {
    persist_temp_file_with_retry(file, path, |file, path| file.persist(path).map(|_| ()))
}

fn persist_temp_file_noclobber(file: NamedTempFile, path: &Path) -> io::Result<bool> {
    match persist_temp_file_with_retry(file, path, |file, path| {
        file.persist_noclobber(path).map(|_| ())
    }) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(false),
        Err(error) => Err(error),
    }
}

#[cfg(windows)]
fn persist_temp_file_with_retry<T>(
    mut file: NamedTempFile,
    path: &Path,
    mut persist: impl FnMut(NamedTempFile, &Path) -> Result<T, tempfile::PersistError>,
) -> io::Result<T> {
    let name = path.file_name().ok_or(io::ErrorKind::InvalidInput)?;
    let destination = file.path().with_file_name(name);
    let mut retry_delays = WINDOWS_PERSIST_RETRY_DELAYS_MS.into_iter();
    loop {
        match persist(file, &destination) {
            Ok(result) => return Ok(result),
            Err(error) => {
                let io_error = error.error;
                file = error.file;
                if !is_windows_transient_replace_error(&io_error) {
                    return Err(io_error);
                }
                let Some(delay_ms) = retry_delays.next() else {
                    return Err(io_error);
                };
                thread::sleep(Duration::from_millis(delay_ms));
            }
        }
    }
}

#[cfg(not(windows))]
fn persist_temp_file_with_retry<T>(
    file: NamedTempFile,
    path: &Path,
    mut persist: impl FnMut(NamedTempFile, &Path) -> Result<T, tempfile::PersistError>,
) -> io::Result<T> {
    persist(file, path).map_err(|error| error.error)
}

#[cfg(windows)]
fn is_windows_transient_replace_error(error: &io::Error) -> bool {
    matches!(error.raw_os_error(), Some(5 | 32)) || error.kind() == io::ErrorKind::PermissionDenied
}

#[cfg(test)]
#[path = "tests/persistence.rs"]
mod ownership_tests;
