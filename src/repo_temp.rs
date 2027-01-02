//! Repo-local temporary directory resolution, child environment injection, and
//! bounded stale-entry cleanup under `<state_root>/.forgra/tmp`.
//!
//! Resolves repository state roots purely from filesystem structure so path
//! resolution never spawns extra `git` processes.

use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, SystemTime};

use camino::{Utf8Path, Utf8PathBuf};

use crate::artifacts::{FORGRA_DIR, UI_PREVIEWS_DIR, current_utf8_dir, forgra_root, tmp_root};

pub(crate) const FORGRA_TMPDIR_ENV: &str = "FORGRA_TMPDIR";
pub(crate) const STALE_TMP_GRACE_PERIOD: Duration = Duration::from_secs(24 * 60 * 60);
const STALE_TRAVERSAL_MAX_DEPTH: usize = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RepoTempMode {
    /// Lazily create `<state_root>/.forgra/tmp` whenever `state_root` resolves
    /// to a Git repository.
    CreateIfRepo,
    /// Reuse `<state_root>/.forgra/tmp` only when `<state_root>/.forgra`
    /// already exists; fall back to `std::env::temp_dir()` otherwise so
    /// read-only probes never seed `.forgra/` in uninitialized repos.
    ExistingForgraOnly,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ProbeTempContext {
    pub(crate) state_root: Option<Utf8PathBuf>,
    pub(crate) mode: RepoTempMode,
}

impl Default for ProbeTempContext {
    fn default() -> Self {
        Self::none()
    }
}

impl ProbeTempContext {
    pub(crate) fn none() -> Self {
        Self {
            state_root: None,
            mode: RepoTempMode::ExistingForgraOnly,
        }
    }

    pub(crate) fn owning(root: impl Into<Utf8PathBuf>) -> Self {
        Self {
            state_root: Some(root.into()),
            mode: RepoTempMode::CreateIfRepo,
        }
    }

    pub(crate) fn existing_only(root: impl Into<Utf8PathBuf>) -> Self {
        Self {
            state_root: Some(root.into()),
            mode: RepoTempMode::ExistingForgraOnly,
        }
    }

    pub(crate) fn for_owner(root: impl Into<Utf8PathBuf>, owns_workspace: bool) -> Self {
        if owns_workspace {
            Self::owning(root)
        } else {
            Self::existing_only(root)
        }
    }

    pub(crate) fn for_current_dir_existing_only() -> Self {
        let state_root = current_utf8_dir()
            .ok()
            .and_then(|cwd| resolve_state_root_fast(&cwd));
        Self {
            state_root,
            mode: RepoTempMode::ExistingForgraOnly,
        }
    }

    pub(crate) fn apply_tokio(&self, cmd: &mut tokio::process::Command) {
        apply_repo_temp_env_tokio(cmd, self.state_root.as_deref(), self.mode);
    }

    pub(crate) fn apply_std(&self, cmd: &mut std::process::Command) {
        apply_repo_temp_env_std(cmd, self.state_root.as_deref(), self.mode);
    }
}

/// Pure-filesystem repository state root resolution (zero `git` spawns).
///
/// Recognizes Forgra-managed worktrees (`<owner>/.forgra/worktrees/<a/b>`),
/// UI preview worktrees (`<owner>/.forgra/ui-previews/<id>/...`), direct
/// `.git` directories, and linked-worktree `.git` gitfiles (`gitdir:` +
/// optional `commondir`). Honors `GIT_CEILING_DIRECTORIES` (and the active
/// test temp root in `#[cfg(test)]`) so non-Git paths never escape ceilings.
pub(crate) fn resolve_state_root_fast(path: &Utf8Path) -> Option<Utf8PathBuf> {
    let normalized = normalize_input_path(path);
    let path = normalized.as_path();
    let ceilings = active_ceilings(path.as_std_path());

    // 1. Check Forgra-managed worktree or UI-preview ancestry first so slots
    // under `<owner>/.forgra/{worktrees,ui-previews}/...` always map to
    // `<owner>` rather than creating nested `.forgra/tmp` inside a slot.
    if let Some(owner) = managed_owner_ancestry(path, &ceilings) {
        return Some(owner);
    }

    // 2. Walk ancestors for a direct `.git` directory or `.git` gitfile.
    for ancestor in path.ancestors() {
        if !within_ceilings(ancestor.as_std_path(), &ceilings) {
            break;
        }
        let dot_git = ancestor.join(".git");
        let Ok(meta) = fs::symlink_metadata(&dot_git) else {
            continue;
        };
        if meta.is_dir() {
            return Some(strip_verbatim_utf8(ancestor.to_path_buf()));
        }
        if meta.is_file() {
            if let Some(owner) = resolve_gitfile_owner(ancestor, &dot_git, &ceilings) {
                return Some(owner);
            }
            return Some(strip_verbatim_utf8(ancestor.to_path_buf()));
        }
    }

    None
}

fn managed_owner_ancestry(path: &Utf8Path, ceilings: &[String]) -> Option<Utf8PathBuf> {
    for ancestor in path.ancestors() {
        if ancestor == path {
            continue;
        }
        let Some(name) = ancestor.file_name() else {
            continue;
        };
        if name != "worktrees" && name != UI_PREVIEWS_DIR {
            continue;
        }
        let Some(forgra_dir) = ancestor.parent() else {
            continue;
        };
        if forgra_dir.file_name() != Some(FORGRA_DIR) {
            continue;
        }
        let Some(owner) = forgra_dir.parent() else {
            continue;
        };
        if !within_ceilings(owner.as_std_path(), ceilings) {
            continue;
        }
        let Ok(relative) = path.strip_prefix(ancestor) else {
            continue;
        };
        let mut components = relative.components();
        let valid_depth = if name == "worktrees" {
            components.next().is_some() && components.next().is_some()
        } else {
            components.next().is_some()
        };
        if !valid_depth {
            continue;
        }
        if owner.join(".git").exists() || forgra_dir.is_dir() {
            return Some(strip_verbatim_utf8(owner.to_path_buf()));
        }
    }
    None
}

fn resolve_gitfile_owner(
    worktree_root: &Utf8Path,
    dot_git: &Utf8Path,
    ceilings: &[String],
) -> Option<Utf8PathBuf> {
    let contents = fs::read_to_string(dot_git).ok()?;
    let gitdir_raw = contents
        .lines()
        .find_map(|line| line.trim().strip_prefix("gitdir:"))?
        .trim();
    if gitdir_raw.is_empty() {
        return None;
    }
    let gitdir_path = resolve_relative_std(worktree_root.as_std_path(), Path::new(gitdir_raw));
    let common_dir = match fs::read_to_string(gitdir_path.join("commondir")) {
        Ok(text) => {
            let trimmed = text.trim();
            if trimmed.is_empty() {
                gitdir_path
            } else {
                resolve_relative_std(&gitdir_path, Path::new(trimmed))
            }
        }
        Err(_) => gitdir_path,
    };
    let common_dir = canonical_or_lexical(&common_dir);
    if common_dir.file_name().is_some_and(|name| name == ".git")
        && let Some(owner) = common_dir.parent()
        && within_ceilings(owner, ceilings)
        && let Ok(owner_utf8) = Utf8PathBuf::from_path_buf(strip_verbatim(owner.to_path_buf()))
    {
        return Some(owner_utf8);
    }
    None
}

fn resolve_relative_std(base: &Path, raw: &Path) -> PathBuf {
    let joined = if raw.is_absolute() {
        raw.to_path_buf()
    } else {
        base.join(raw)
    };
    lexical_normalize(&joined)
}

fn canonical_or_lexical(path: &Path) -> PathBuf {
    strip_verbatim(fs::canonicalize(path).unwrap_or_else(|_| lexical_normalize(path)))
}

fn normalize_std_path(path: &Path) -> PathBuf {
    let std_path = if path.is_absolute() {
        path.to_path_buf()
    } else if let Ok(cwd) = std::env::current_dir() {
        cwd.join(path)
    } else {
        path.to_path_buf()
    };
    strip_verbatim(lexical_normalize(&std_path))
}

fn normalize_input_path(path: &Utf8Path) -> Utf8PathBuf {
    let normalized = normalize_std_path(path.as_std_path());
    Utf8PathBuf::from_path_buf(normalized).unwrap_or_else(|_| path.to_path_buf())
}

fn lexical_normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push(component.as_os_str());
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

fn strip_verbatim(path: PathBuf) -> PathBuf {
    #[cfg(windows)]
    {
        use std::path::Prefix;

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

fn strip_verbatim_utf8(path: Utf8PathBuf) -> Utf8PathBuf {
    let stripped = strip_verbatim(path.into_std_path_buf());
    Utf8PathBuf::from_path_buf(stripped).expect("stripped UTF-8 path remains valid UTF-8")
}

fn normalized_path_key(path: &Path) -> String {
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

fn path_is_strictly_under(path_key: &str, ceiling_key: &str) -> bool {
    path_key.len() > ceiling_key.len()
        && path_key.starts_with(ceiling_key)
        && path_key.as_bytes().get(ceiling_key.len()) == Some(&b'/')
}

fn path_is_under_or_equal(path_key: &str, ceiling_key: &str) -> bool {
    path_key == ceiling_key || path_is_strictly_under(path_key, ceiling_key)
}

fn active_ceilings(path: &Path) -> Vec<String> {
    let path_key = normalized_path_key(path);
    let mut ceilings = Vec::new();
    let mut push_if_active = |candidate: PathBuf| {
        if candidate.as_os_str().is_empty() {
            return;
        }
        let key = normalized_path_key(&candidate);
        if !key.is_empty() && path_is_under_or_equal(&path_key, &key) && !ceilings.contains(&key) {
            ceilings.push(key);
        }
    };
    if let Some(raw) = std::env::var_os("GIT_CEILING_DIRECTORIES") {
        for entry in std::env::split_paths(&raw) {
            push_if_active(entry);
        }
    }
    #[cfg(test)]
    {
        push_if_active(crate::test_support::test_temp_root());
    }
    ceilings
}

fn within_ceilings(candidate: &Path, ceilings: &[String]) -> bool {
    if ceilings.is_empty() {
        return true;
    }
    let key = normalized_path_key(candidate);
    ceilings
        .iter()
        .all(|ceiling| path_is_strictly_under(&key, ceiling))
}

#[cfg(test)]
pub(crate) fn active_test_temp_ceiling(path: &Path) -> Option<String> {
    let root_key = normalized_path_key(&crate::test_support::test_temp_root());
    let path_key = normalized_path_key(path);
    path_is_under_or_equal(&path_key, &root_key).then_some(root_key)
}

#[cfg(test)]
pub(crate) fn is_strictly_under_ceiling(candidate: &Path, ceiling: &str) -> bool {
    let key = normalized_path_key(candidate);
    path_is_strictly_under(&key, ceiling)
}

/// Resolves an explicit repo-local or `FORGRA_TMPDIR` temp directory, returning
/// `None` when the caller should fall back to the inherited/system temp dir.
pub(crate) fn resolve_repo_temp_dir_override(
    state_root: Option<&Utf8Path>,
    mode: RepoTempMode,
) -> Option<PathBuf> {
    if let Some(override_dir) =
        std::env::var_os(FORGRA_TMPDIR_ENV).filter(|value| !value.is_empty())
    {
        let dir = strip_verbatim(PathBuf::from(override_dir));
        if let Err(error) = fs::create_dir_all(&dir) {
            tracing::warn!(
                "Could not create {FORGRA_TMPDIR_ENV} dir {}: {error:#}",
                dir.display()
            );
            return None;
        }
        return Some(dir);
    }
    let root = state_root?;
    let owner = resolve_state_root_fast(root)?;
    match mode {
        RepoTempMode::CreateIfRepo => {}
        RepoTempMode::ExistingForgraOnly => {
            if !forgra_root(&owner).is_dir() {
                return None;
            }
        }
    }
    let dir = strip_verbatim(tmp_root(&owner).into_std_path_buf());
    if let Err(error) = fs::create_dir_all(&dir) {
        tracing::warn!(
            "Could not create repo temp dir {}: {error:#}",
            dir.display()
        );
        return None;
    }
    Some(dir)
}

#[cfg(test)]
fn resolve_repo_temp_dir(state_root: Option<&Utf8Path>, mode: RepoTempMode) -> PathBuf {
    resolve_repo_temp_dir_override(state_root, mode).unwrap_or_else(std::env::temp_dir)
}

/// Creates a temporary directory for internal Git operations (isolated index,
/// refactor capture, merge-tree replay) inside `<owner>/.forgra/tmp` whenever
/// that location cannot appear as an untracked directory in `worktree` (either
/// `worktree` is a separate worktree or `.forgra/` is excluded in
/// `.git/info/exclude`). Otherwise falls back to `worktree.parent()` or
/// `std::env::temp_dir()`.
pub(crate) fn tempdir_for_git_worktree(
    worktree: &Utf8Path,
    prefix: &str,
) -> io::Result<tempfile::TempDir> {
    if let Some(dir) = resolve_git_worktree_temp_parent(worktree)
        && let Ok(temp) = tempfile::Builder::new().prefix(prefix).tempdir_in(&dir)
    {
        return Ok(temp);
    }
    if let Some(parent) = worktree.parent()
        && let Ok(temp) = tempfile::Builder::new().prefix(prefix).tempdir_in(parent)
    {
        return Ok(temp);
    }
    tempfile::Builder::new().prefix(prefix).tempdir()
}

fn resolve_git_worktree_temp_parent(worktree: &Utf8Path) -> Option<PathBuf> {
    let normalized_worktree = normalize_input_path(worktree);
    let worktree_key = normalized_path_key(normalized_worktree.as_std_path());
    if let Some(override_dir) =
        std::env::var_os(FORGRA_TMPDIR_ENV).filter(|value| !value.is_empty())
    {
        let dir = normalize_std_path(Path::new(&override_dir));
        let dir_key = normalized_path_key(&dir);
        if !path_is_under_or_equal(&dir_key, &worktree_key) {
            fs::create_dir_all(&dir).ok()?;
            return Some(dir);
        }
    }
    let owner = resolve_state_root_fast(&normalized_worktree)?;
    let candidate = strip_verbatim(tmp_root(&owner).into_std_path_buf());
    let candidate_key = normalized_path_key(&candidate);
    if path_is_under_or_equal(&candidate_key, &worktree_key) && !forgra_is_excluded(&owner) {
        return None;
    }
    fs::create_dir_all(&candidate).ok()?;
    Some(candidate)
}

fn forgra_is_excluded(owner: &Utf8Path) -> bool {
    let exclude = owner.join(".git/info/exclude");
    fs::read_to_string(exclude)
        .map(|text| text.lines().any(|line| line.trim() == ".forgra/"))
        .unwrap_or(false)
}

pub(crate) fn apply_temp_env_tokio(cmd: &mut tokio::process::Command, dir: &Path) {
    cmd.env("TEMP", dir).env("TMP", dir);
    #[cfg(unix)]
    cmd.env("TMPDIR", dir);
}

pub(crate) fn apply_temp_env_std(cmd: &mut std::process::Command, dir: &Path) {
    cmd.env("TEMP", dir).env("TMP", dir);
    #[cfg(unix)]
    cmd.env("TMPDIR", dir);
}

pub(crate) fn apply_temp_env_pty(cmd: &mut portable_pty::CommandBuilder, dir: &Path) {
    cmd.env("TEMP", dir);
    cmd.env("TMP", dir);
    #[cfg(unix)]
    cmd.env("TMPDIR", dir);
}

pub(crate) fn apply_repo_temp_env_tokio(
    cmd: &mut tokio::process::Command,
    state_root: Option<&Utf8Path>,
    mode: RepoTempMode,
) {
    if let Some(dir) = resolve_repo_temp_dir_override(state_root, mode) {
        apply_temp_env_tokio(cmd, &dir);
    }
}

pub(crate) fn apply_repo_temp_env_std(
    cmd: &mut std::process::Command,
    state_root: Option<&Utf8Path>,
    mode: RepoTempMode,
) {
    if let Some(dir) = resolve_repo_temp_dir_override(state_root, mode) {
        apply_temp_env_std(cmd, &dir);
    }
}

pub(crate) fn apply_repo_temp_env_pty(
    cmd: &mut portable_pty::CommandBuilder,
    state_root: Option<&Utf8Path>,
    mode: RepoTempMode,
) {
    if let Some(dir) = resolve_repo_temp_dir_override(state_root, mode) {
        apply_temp_env_pty(cmd, &dir);
    }
}

/// Removes immediate entries under `<state_root>/.forgra/tmp` whose entry and
/// non-symlink descendants (up to bounded depth) are all strictly older than
/// `max_age`. Best-effort: never follows symlinks or Windows reparse points,
/// preserves busy/in-use entries, and returns the count of removed entries.
pub(crate) fn cleanup_stale_repo_temp(state_root: &Utf8Path, max_age: Duration) -> usize {
    cleanup_stale_repo_temp_at(state_root, SystemTime::now(), max_age)
}

pub(crate) fn cleanup_stale_repo_temp_at(
    state_root: &Utf8Path,
    now: SystemTime,
    max_age: Duration,
) -> usize {
    let Some(cutoff) = now.checked_sub(max_age) else {
        return 0;
    };
    let root = tmp_root(state_root);
    let Ok(entries) = fs::read_dir(&root) else {
        return 0;
    };
    let mut removed = 0;
    for entry in entries.flatten() {
        let entry_path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&entry_path) else {
            continue;
        };
        if is_symlink_or_reparse(&meta) {
            continue;
        }
        if !entry_tree_is_stale(&entry_path, &meta, cutoff, STALE_TRAVERSAL_MAX_DEPTH) {
            continue;
        }
        if remove_stale_entry(&entry_path, &meta) {
            removed += 1;
        }
    }
    removed
}

fn is_symlink_or_reparse(meta: &fs::Metadata) -> bool {
    if meta.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return true;
        }
    }
    false
}

fn is_older_than(meta: &fs::Metadata, cutoff: SystemTime) -> bool {
    meta.modified().is_ok_and(|modified| modified < cutoff)
}

fn entry_tree_is_stale(
    path: &Path,
    meta: &fs::Metadata,
    cutoff: SystemTime,
    remaining_depth: usize,
) -> bool {
    if !is_older_than(meta, cutoff) {
        return false;
    }
    if !meta.is_dir() {
        return true;
    }
    if remaining_depth == 0 {
        return false;
    }
    let Ok(entries) = fs::read_dir(path) else {
        return false;
    };
    for entry in entries {
        let Ok(entry) = entry else {
            return false;
        };
        let child_path = entry.path();
        let Ok(child_meta) = fs::symlink_metadata(&child_path) else {
            return false;
        };
        if is_symlink_or_reparse(&child_meta) {
            // Never traverse symlinks/junctions; check only the link entry's own timestamp.
            if !is_older_than(&child_meta, cutoff) {
                return false;
            }
            continue;
        }
        if !entry_tree_is_stale(&child_path, &child_meta, cutoff, remaining_depth - 1) {
            return false;
        }
    }
    true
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
fn clear_readonly_non_reparse(dir: &Path, remaining_depth: usize) {
    let Ok(meta) = fs::symlink_metadata(dir) else {
        return;
    };
    if is_symlink_or_reparse(&meta) || !meta.is_dir() {
        return;
    }
    clear_readonly_if_needed(dir, &meta);
    if remaining_depth == 0 {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let child_path = entry.path();
        let Ok(child_meta) = fs::symlink_metadata(&child_path) else {
            continue;
        };
        if is_symlink_or_reparse(&child_meta) {
            continue;
        }
        if child_meta.is_dir() {
            clear_readonly_non_reparse(&child_path, remaining_depth - 1);
        } else {
            clear_readonly_if_needed(&child_path, &child_meta);
        }
    }
}

fn remove_stale_entry(path: &Path, meta: &fs::Metadata) -> bool {
    if meta.is_dir() {
        #[cfg(windows)]
        clear_readonly_non_reparse(path, STALE_TRAVERSAL_MAX_DEPTH);
        fs::remove_dir_all(path).is_ok()
    } else {
        match fs::remove_file(path) {
            Ok(()) => true,
            #[cfg(windows)]
            Err(err) if err.kind() == io::ErrorKind::PermissionDenied => {
                clear_readonly_if_needed(path, meta);
                fs::remove_file(path).is_ok()
            }
            Err(_) => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{ENV_LOCK, TestTempDir, temp_git_repo, temp_utf8_dir};

    #[test]
    fn resolves_state_root_for_main_subdir_worktrees_and_ui_previews() {
        let (_temp, repo_root) = temp_git_repo();
        let nested = repo_root.join("crates/app/src");
        fs::create_dir_all(&nested).unwrap();

        let expected = strip_verbatim_utf8(repo_root.clone());
        assert_eq!(resolve_state_root_fast(&repo_root), Some(expected.clone()));
        assert_eq!(resolve_state_root_fast(&nested), Some(expected.clone()));

        let pooled = repo_root.join(".forgra/worktrees/pool/slot-1/sub");
        fs::create_dir_all(&pooled).unwrap();
        assert_eq!(resolve_state_root_fast(&pooled), Some(expected.clone()));

        let task_wt = repo_root.join(".forgra/worktrees/task-123/implement/sub");
        fs::create_dir_all(&task_wt).unwrap();
        assert_eq!(resolve_state_root_fast(&task_wt), Some(expected.clone()));

        let preview = repo_root.join(".forgra/ui-previews/preview-1/after/src");
        fs::create_dir_all(&preview).unwrap();
        assert_eq!(resolve_state_root_fast(&preview), Some(expected.clone()));

        // Linked worktree outside .forgra/worktrees using a `.git` gitfile.
        let repo = crate::git::GitRepo::require(&repo_root).unwrap();
        let linked = repo
            .create_worktree(uuid::Uuid::new_v4(), "implement")
            .unwrap();
        assert_eq!(resolve_state_root_fast(&linked), Some(expected.clone()));

        // Also test an external gitfile outside .forgra/worktrees pointing into .git/worktrees.
        let (_ext_temp, ext_root) = temp_utf8_dir();
        let ext_wt = ext_root.join("linked-wt");
        let git_wt_admin = repo_root.join(".git/worktrees/ext-wt");
        fs::create_dir_all(&git_wt_admin).unwrap();
        fs::write(git_wt_admin.join("commondir"), "../..\n").unwrap();
        fs::create_dir_all(ext_wt.join("deep")).unwrap();
        fs::write(
            ext_wt.join(".git"),
            format!("gitdir: {}\n", git_wt_admin.as_str()),
        )
        .unwrap();
        assert_eq!(
            resolve_state_root_fast(&ext_wt.join("deep")),
            Some(expected)
        );
    }

    #[test]
    fn non_git_paths_return_none_and_do_not_create_forgra_tmp() {
        let _lock = ENV_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let prev = std::env::var_os(FORGRA_TMPDIR_ENV);
        // SAFETY: Serialized by ENV_LOCK.
        unsafe { std::env::remove_var(FORGRA_TMPDIR_ENV) };

        let (_temp, root) = temp_utf8_dir();
        let plain = root.join("plain");
        fs::create_dir_all(&plain).unwrap();

        assert_eq!(resolve_state_root_fast(&plain), None);
        assert_eq!(
            resolve_repo_temp_dir_override(Some(&plain), RepoTempMode::CreateIfRepo),
            None
        );
        assert_eq!(
            resolve_repo_temp_dir(Some(&plain), RepoTempMode::CreateIfRepo),
            std::env::temp_dir()
        );
        assert!(!plain.join(".forgra").exists());

        // Restore FORGRA_TMPDIR if previously set.
        if let Some(prev) = prev {
            // SAFETY: Serialized by ENV_LOCK.
            unsafe { std::env::set_var(FORGRA_TMPDIR_ENV, prev) };
        }
    }

    #[test]
    fn existing_forgra_only_mode_never_seeds_uninitialized_repo() {
        let _lock = ENV_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let prev = std::env::var_os(FORGRA_TMPDIR_ENV);
        // SAFETY: Serialized by ENV_LOCK.
        unsafe { std::env::remove_var(FORGRA_TMPDIR_ENV) };

        let (_temp, repo_root) = temp_git_repo();
        assert!(!forgra_root(&repo_root).exists());

        assert_eq!(
            resolve_repo_temp_dir_override(Some(&repo_root), RepoTempMode::ExistingForgraOnly),
            None
        );
        assert!(!forgra_root(&repo_root).exists());

        fs::create_dir_all(forgra_root(&repo_root)).unwrap();
        let resolved =
            resolve_repo_temp_dir_override(Some(&repo_root), RepoTempMode::ExistingForgraOnly)
                .unwrap();
        assert_eq!(resolved, tmp_root(&repo_root).into_std_path_buf());
        assert!(resolved.is_dir());

        if let Some(prev) = prev {
            // SAFETY: Serialized by ENV_LOCK.
            unsafe { std::env::set_var(FORGRA_TMPDIR_ENV, prev) };
        }
    }

    #[test]
    fn forgra_tmpdir_env_overrides_repo_temp_and_explicit_project_env_wins() {
        let _lock = ENV_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let prev = std::env::var_os(FORGRA_TMPDIR_ENV);
        let (_override_temp, override_root) = temp_utf8_dir();
        let custom = override_root.join("custom-tmp");
        // SAFETY: Serialized by ENV_LOCK.
        unsafe { std::env::set_var(FORGRA_TMPDIR_ENV, custom.as_str()) };

        let (_repo_temp, repo_root) = temp_git_repo();
        let resolved = resolve_repo_temp_dir(Some(&repo_root), RepoTempMode::CreateIfRepo);
        assert_eq!(resolved, custom.clone().into_std_path_buf());
        assert!(custom.is_dir());

        let mut cmd = std::process::Command::new("dummy");
        apply_repo_temp_env_std(&mut cmd, Some(&repo_root), RepoTempMode::CreateIfRepo);
        let project_env = crate::project_environment::ProjectCommandEnvironment::for_test_vars(&[
            ("TEMP", "explicit-temp"),
            ("TMP", "explicit-tmp"),
        ]);
        project_env.apply_to_std_command(&mut cmd);

        let envs: std::collections::BTreeMap<String, String> = cmd
            .get_envs()
            .filter_map(|(k, v)| {
                Some((
                    k.to_string_lossy().into_owned(),
                    v?.to_string_lossy().into_owned(),
                ))
            })
            .collect();
        assert_eq!(envs.get("TEMP").map(String::as_str), Some("explicit-temp"));
        assert_eq!(envs.get("TMP").map(String::as_str), Some("explicit-tmp"));

        // Restore env.
        // SAFETY: Serialized by ENV_LOCK.
        unsafe {
            match prev {
                Some(val) => std::env::set_var(FORGRA_TMPDIR_ENV, val),
                None => std::env::remove_var(FORGRA_TMPDIR_ENV),
            }
        }
    }

    #[test]
    fn cleanup_stale_repo_temp_respects_grace_period_fresh_descendants_and_links() {
        let (_temp, repo_root) = temp_git_repo();
        let tmp = tmp_root(&repo_root);
        fs::create_dir_all(&tmp).unwrap();

        let now = SystemTime::now();
        let old = now - Duration::from_secs(48 * 60 * 60);
        let fresh = now - Duration::from_secs(60);

        // 1. Stale top-level file -> removed.
        let stale_file = tmp.join("stale.txt");
        fs::write(&stale_file, "old").unwrap();
        fs::File::options()
            .write(true)
            .open(&stale_file)
            .unwrap()
            .set_modified(old)
            .unwrap();

        // 2. Stale directory with only stale descendants -> removed.
        let stale_dir = tmp.join("stale-dir");
        fs::create_dir_all(stale_dir.join("nested")).unwrap();
        let stale_nested = stale_dir.join("nested/file.txt");
        fs::write(&stale_nested, "old").unwrap();
        fs::File::options()
            .write(true)
            .open(&stale_nested)
            .unwrap()
            .set_modified(old)
            .unwrap();

        // 3. Directory with a fresh descendant -> preserved.
        let mixed_dir = tmp.join("mixed-dir");
        fs::create_dir_all(mixed_dir.join("nested")).unwrap();
        let fresh_nested = mixed_dir.join("nested/fresh.txt");
        fs::write(&fresh_nested, "new").unwrap();
        fs::File::options()
            .write(true)
            .open(&fresh_nested)
            .unwrap()
            .set_modified(fresh)
            .unwrap();

        // 4. External target referenced via junction/symlink inside tmp -> never traversed or deleted.
        let outside = TestTempDir::new().unwrap();
        let outside_file = outside.path().join("keep.txt");
        fs::write(&outside_file, "keep").unwrap();
        fs::File::options()
            .write(true)
            .open(&outside_file)
            .unwrap()
            .set_modified(old)
            .unwrap();

        #[cfg(windows)]
        {
            let junction = tmp.join("external-junction");
            let status = std::process::Command::new("cmd.exe")
                .args(["/d", "/c", "mklink", "/J"])
                .arg(junction.as_std_path())
                .arg(outside.path())
                .status()
                .unwrap();
            assert!(status.success());
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(outside.path(), tmp.join("external-symlink")).unwrap();
        }

        // Advance `now` by 25 hours so directories created just now become older
        // than the 24h cutoff except `mixed_dir` whose fresh child is refreshed.
        let future_now = now + Duration::from_secs(25 * 60 * 60);
        fs::File::options()
            .write(true)
            .open(&fresh_nested)
            .unwrap()
            .set_modified(future_now - Duration::from_secs(60))
            .unwrap();

        let removed = cleanup_stale_repo_temp_at(&repo_root, future_now, STALE_TMP_GRACE_PERIOD);
        assert_eq!(removed, 2);
        assert!(!stale_file.exists());
        assert!(!stale_dir.exists());
        assert!(mixed_dir.is_dir());
        assert!(fresh_nested.is_file());
        assert!(outside_file.is_file());
    }

    #[test]
    fn tempdir_for_git_worktree_uses_forgra_tmp_safely() {
        let (_temp, repo_root) = temp_git_repo();
        let expected_tmp = tmp_root(&repo_root).into_std_path_buf();

        // Before .forgra/ is excluded, tempdir_for_git_worktree keeps main-checkout
        // scratch outside the worktree so git status stays clean.
        let unexcluded = tempdir_for_git_worktree(&repo_root, "git-idx-").unwrap();
        assert!(!unexcluded.path().starts_with(repo_root.as_std_path()));
        drop(unexcluded);

        // Once .forgra/ is excluded, tempdir_for_git_worktree uses <repo>/.forgra/tmp.
        fs::write(repo_root.join(".git/info/exclude"), ".forgra/\n").unwrap();
        let excluded = tempdir_for_git_worktree(&repo_root, "git-idx-").unwrap();
        assert_eq!(
            normalized_path_key(excluded.path().parent().unwrap()),
            normalized_path_key(&expected_tmp)
        );
        drop(excluded);

        // Pooled worktrees always resolve <owner>/.forgra/tmp (outside the worktree).
        let slot = repo_root.join(".forgra/worktrees/pool/slot-1");
        fs::create_dir_all(&slot).unwrap();
        let pooled = tempdir_for_git_worktree(&slot, "git-pool-").unwrap();
        assert_eq!(
            normalized_path_key(pooled.path().parent().unwrap()),
            normalized_path_key(&expected_tmp)
        );
    }

    #[cfg(windows)]
    #[test]
    fn cleanup_stale_repo_temp_tolerates_busy_entries() {
        use std::os::windows::fs::OpenOptionsExt;

        let (_temp, repo_root) = temp_git_repo();
        let tmp = tmp_root(&repo_root);
        fs::create_dir_all(&tmp).unwrap();

        let now = SystemTime::now();
        let old = now - Duration::from_secs(48 * 60 * 60);

        let busy_file = tmp.join("busy.tmp");
        fs::write(&busy_file, "locked").unwrap();
        let stale_file = tmp.join("removable.tmp");
        fs::write(&stale_file, "stale").unwrap();
        fs::File::options()
            .write(true)
            .open(&stale_file)
            .unwrap()
            .set_modified(old)
            .unwrap();
        // Hold exclusive access (share_mode = 0) so deletion gets a sharing violation.
        let busy_handle = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .share_mode(0)
            .open(&busy_file)
            .unwrap();
        busy_handle.set_modified(old).unwrap();

        let removed = cleanup_stale_repo_temp_at(&repo_root, now, STALE_TMP_GRACE_PERIOD);
        assert_eq!(removed, 1);
        assert!(!stale_file.exists());
        assert!(busy_file.exists());
        drop(busy_handle);
    }
}
