//! Shared test temporary directory with repo-local root, Windows
//! read-only-safe teardown, Git ceiling helpers, and hard-linked shim staging.
//!
//! Included by `src/test_support.rs`, `tests/support/mod.rs`,
//! `tests/fixtures/build.rs`, and `tests/fixtures/integration.rs` so every
//! test and build-time temporary directory uses the same root and cleanup path.
//! It depends only on `std` and `tempfile`.

use std::env;
use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
#[cfg(windows)]
use std::time::Duration;

static TEST_TEMP_ROOT: OnceLock<PathBuf> = OnceLock::new();
static STAGED_FAKE_HARNESS: OnceLock<PathBuf> = OnceLock::new();
static STAGE_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Resolves and creates the shared repo-local root for test temporary
/// directories (`<target_dir>/tmp`). When running inside a Forgra-managed
/// worktree, hoists out of the worktree to `<owner>/target/tmp` (when
/// `<owner>/Cargo.toml` exists, keeping `.forgra` out of test paths that hit
/// sensitive-component checks) or `<owner>/.forgra/tmp/tests` otherwise. Falls
/// back cleanly to `std::env::temp_dir()` when no repo target directory is
/// present on disk (for example in archived nextest runs on another host).
pub fn test_temp_root() -> PathBuf {
    TEST_TEMP_ROOT.get_or_init(resolve_test_temp_root).clone()
}

fn resolve_test_temp_root() -> PathBuf {
    if let Some(candidate) = resolve_repo_target_temp_candidate() {
        let chosen = hoist_if_inside_forgra_worktree(&candidate).unwrap_or(candidate);
        if fs::create_dir_all(&chosen).is_ok() {
            return canonical_non_verbatim(&chosen);
        }
    }
    canonical_non_verbatim(&env::temp_dir())
}

fn resolve_repo_target_temp_candidate() -> Option<PathBuf> {
    if let Some(dir) = env::var_os("CARGO_TARGET_TMPDIR").filter(|value| !value.is_empty()) {
        return Some(PathBuf::from(dir));
    }
    if let Some(dir) = env::var_os("CARGO_TARGET_DIR").filter(|value| !value.is_empty()) {
        return Some(PathBuf::from(dir).join("tmp"));
    }
    let out_dir = env::var_os("OUT_DIR")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| option_env!("OUT_DIR").map(PathBuf::from))?;
    let target_dir = target_dir_from_out_dir(&out_dir)?;
    if target_dir.is_dir() {
        return Some(target_dir.join("tmp"));
    }
    None
}

fn target_dir_from_out_dir(out_dir: &Path) -> Option<PathBuf> {
    // OUT_DIR is <target_dir>/<profile>/build/<pkg>-<hash>/out or
    // <target_dir>/<profile>/build/<pkg>/<hash>/out (or with <triple> between
    // <target_dir> and <profile>).
    let build_dir = out_dir
        .ancestors()
        .skip(1)
        .find(|ancestor| ancestor.file_name().is_some_and(|name| name == "build"))?;
    let profile_dir = build_dir.parent()?;
    let target_dir = profile_dir.parent()?;
    Some(target_dir.to_path_buf())
}

fn hoist_if_inside_forgra_worktree(path: &Path) -> Option<PathBuf> {
    for ancestor in path.ancestors() {
        if ancestor == path || ancestor.file_name().is_none_or(|name| name != "worktrees") {
            continue;
        }
        let forgra_dir = ancestor.parent()?;
        if forgra_dir.file_name().is_none_or(|name| name != ".forgra") {
            continue;
        }
        let mut rest = path.strip_prefix(ancestor).ok()?.components();
        let _first = rest.next()?;
        let _second = rest.next()?;
        let owner = forgra_dir.parent()?;
        if owner.join("Cargo.toml").is_file() {
            return Some(owner.join("target").join("tmp"));
        }
        if owner.join(".forgra").is_dir() {
            return Some(owner.join(".forgra").join("tmp").join("tests"));
        }
    }
    None
}

fn strip_verbatim(path: PathBuf) -> PathBuf {
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};

        let mut components = path.components();
        if let Some(Component::Prefix(prefix)) = components.next()
            && let Prefix::VerbatimDisk(disk) = prefix.kind()
        {
            let mut normalized = PathBuf::from(format!("{}:\\", char::from(disk)));
            for component in components {
                if !matches!(component, Component::RootDir) {
                    normalized.push(component.as_os_str());
                }
            }
            return normalized;
        }
    }
    path
}

fn canonical_non_verbatim(path: &Path) -> PathBuf {
    strip_verbatim(fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf()))
}

fn path_compare_key(path: &Path) -> String {
    let text = strip_verbatim(path.to_path_buf())
        .to_string_lossy()
        .replace('\\', "/");
    let trimmed = text.trim_end_matches('/');
    if cfg!(windows) {
        trimmed.to_ascii_lowercase()
    } else {
        trimmed.to_owned()
    }
}

/// Returns a `GIT_CEILING_DIRECTORIES` value that prevents Git invoked from
/// inside `test_temp_root()` from discovering Forgra's own repository.
pub fn git_ceiling_directories_value() -> OsString {
    let root = test_temp_root();
    let root_key = path_compare_key(&root);
    match env::var_os("GIT_CEILING_DIRECTORIES") {
        Some(existing) if !existing.is_empty() => {
            let mut entries: Vec<PathBuf> = env::split_paths(&existing).collect();
            if !entries
                .iter()
                .any(|entry| path_compare_key(entry) == root_key)
            {
                entries.push(root);
            }
            env::join_paths(entries).unwrap_or(existing)
        }
        _ => root.into_os_string(),
    }
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for &byte in bytes {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

/// Materializes one immutable copy of the fake harness binary under
/// `<test_temp_root>/shims/` using content addressing and atomic noclobber
/// linking so parallel test processes reuse the same inode with zero per-test
/// executable writes.
pub fn stage_fake_harness_base(bytes: &[u8]) -> io::Result<PathBuf> {
    if let Some(existing) = STAGED_FAKE_HARNESS.get()
        && fs::metadata(existing)
            .is_ok_and(|meta| meta.is_file() && meta.len() == bytes.len() as u64)
    {
        return Ok(existing.clone());
    }
    let shims_dir = test_temp_root().join("shims");
    fs::create_dir_all(&shims_dir)?;
    let hash = fnv1a_64(bytes);
    let staged = shims_dir.join(format!(
        "fake-harness-{}-{hash:016x}{}",
        bytes.len(),
        env::consts::EXE_SUFFIX
    ));
    if !fs::metadata(&staged).is_ok_and(|meta| meta.is_file() && meta.len() == bytes.len() as u64) {
        let seq = STAGE_COUNTER.fetch_add(1, Ordering::Relaxed);
        let tmp = shims_dir.join(format!(
            ".stage-{}-{seq}{}",
            std::process::id(),
            env::consts::EXE_SUFFIX
        ));
        fs::write(&tmp, bytes)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&tmp, fs::Permissions::from_mode(0o755))?;
        }
        match fs::hard_link(&tmp, &staged) {
            Ok(()) => {
                let _ = fs::remove_file(&tmp);
            }
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {
                let _ = fs::remove_file(&tmp);
            }
            Err(_) => {
                if fs::rename(&tmp, &staged).is_err() {
                    let _ = fs::remove_file(&tmp);
                    if !fs::metadata(&staged)
                        .is_ok_and(|meta| meta.is_file() && meta.len() == bytes.len() as u64)
                    {
                        fs::write(&staged, bytes)?;
                        #[cfg(unix)]
                        {
                            use std::os::unix::fs::PermissionsExt;
                            fs::set_permissions(&staged, fs::Permissions::from_mode(0o755))?;
                        }
                    }
                }
            }
        }
    }
    let _ = STAGED_FAKE_HARNESS.set(staged.clone());
    Ok(staged)
}

/// Hard-links the pre-staged fake harness binary into `dir` under `name`
/// (appending `EXE_SUFFIX` if not already present), falling back to `fs::copy`
/// only when hard-linking is unsupported (e.g. cross-device).
pub fn link_fake_harness(dir: &Path, name: &str, bytes: &[u8]) -> io::Result<PathBuf> {
    let base = stage_fake_harness_base(bytes)?;
    let suffix = env::consts::EXE_SUFFIX;
    let file_name = if !suffix.is_empty()
        && name
            .to_ascii_lowercase()
            .ends_with(&suffix.to_ascii_lowercase())
    {
        name.to_owned()
    } else {
        format!("{name}{suffix}")
    };
    let target = dir.join(file_name);
    let link_result = match fs::hard_link(&base, &target) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {
            // Unlink before retrying so an existing hard link to `base` can
            // never be truncated in place by a fallback copy.
            let _ = fs::remove_file(&target);
            fs::hard_link(&base, &target)
        }
        Err(err) => Err(err),
    };
    if link_result.is_err() {
        let _ = fs::remove_file(&target);
        fs::copy(&base, &target)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&target, fs::Permissions::from_mode(0o755))?;
        }
    }
    Ok(target)
}

pub struct TestTempDir(Option<tempfile::TempDir>);

impl TestTempDir {
    pub fn new() -> io::Result<Self> {
        let root = test_temp_root();
        let dir = tempfile::Builder::new()
            .prefix("t")
            .tempdir_in(&root)
            .or_else(|_| tempfile::Builder::new().prefix("t").tempdir())?;
        Ok(Self(Some(dir)))
    }

    pub fn new_in_system_temp() -> io::Result<Self> {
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
