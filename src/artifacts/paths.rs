use super::*;

pub const FORGRA_DIR: &str = ".forgra";
pub const FINAL_PATCH_SELECTOR: &str = "final";
pub(super) const TASKS_DIR: &str = "tasks";
pub(super) const WORKTREES_DIR: &str = "worktrees";
pub(super) const ATTACHMENTS_DIR: &str = "attachments";
pub(super) const HISTORY_DIR: &str = "history";
pub(super) const TASK_METADATA_FILE: &str = "task.json";
pub(super) const FINAL_PATCH_FILE: &str = "final.patch";

pub fn task_root(base: &Utf8Path, task_id: Uuid) -> Utf8PathBuf {
    tasks_root(base).join(task_id.to_string())
}

pub fn forgra_root(base: &Utf8Path) -> Utf8PathBuf {
    base.join(FORGRA_DIR)
}

pub fn task_metadata_path(task_dir: &Utf8Path) -> Utf8PathBuf {
    task_dir.join(TASK_METADATA_FILE)
}

pub(crate) fn task_execution_path(task_dir: &Utf8Path, execution_dir: &str) -> Utf8PathBuf {
    debug_assert_valid_execution_dir(execution_dir);
    task_dir.join(execution_dir)
}

pub(crate) fn task_execution_file_path(
    task_dir: &Utf8Path,
    execution_dir: &str,
    file_name: &str,
) -> Utf8PathBuf {
    debug_assert!(!file_name.contains(['/', '\\']));
    task_execution_path(task_dir, execution_dir).join(file_name)
}

pub(super) fn task_attachments_dir(task_dir: &Utf8Path) -> Utf8PathBuf {
    task_dir.join(ATTACHMENTS_DIR)
}

pub(super) fn task_final_patch_path(task_dir: &Utf8Path) -> Utf8PathBuf {
    task_dir.join(FINAL_PATCH_FILE)
}

pub(super) fn task_history_dir(task_dir: &Utf8Path) -> Utf8PathBuf {
    task_dir.join(HISTORY_DIR)
}

pub fn tasks_root(base: &Utf8Path) -> Utf8PathBuf {
    forgra_root(base).join(TASKS_DIR)
}

pub fn worktree_root(base: &Utf8Path, task_id: Uuid, step_id: &str) -> Utf8PathBuf {
    debug_assert_valid_step_path_component(step_id);
    worktrees_root(base, task_id).join(step_id)
}

pub fn worktrees_root(base: &Utf8Path, task_id: Uuid) -> Utf8PathBuf {
    worktrees_base_root(base).join(task_id.to_string())
}

pub fn worktree_pool_root(base: &Utf8Path) -> Utf8PathBuf {
    worktrees_base_root(base).join("pool")
}

fn worktrees_base_root(base: &Utf8Path) -> Utf8PathBuf {
    forgra_root(base).join(WORKTREES_DIR)
}

pub fn normalize_existing_dir(path: &Utf8Path, label: &str) -> Result<Utf8PathBuf> {
    let canonical =
        fs::canonicalize(path).with_context(|| format!("{label} path does not exist: {path}"))?;
    let utf8 = utf8_path_buf(process_safe_path(canonical), &format!("{label} path"))?;
    if !utf8.is_dir() {
        bail!("{label} must be a directory: {utf8}");
    }
    Ok(utf8)
}

pub(super) fn process_safe_path(path: PathBuf) -> PathBuf {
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

pub fn current_utf8_dir() -> Result<Utf8PathBuf> {
    utf8_path_buf(std::env::current_dir()?, "current directory")
}

pub fn utf8_path_buf(path: PathBuf, label: &str) -> Result<Utf8PathBuf> {
    Utf8PathBuf::from_path_buf(path)
        .map_err(|path| anyhow!("{label} is not valid UTF-8: {}", path.display()))
}

pub(super) fn relative_to_task(root: &Utf8Path, path: &Utf8Path) -> String {
    path.strip_prefix(root).map_or_else(
        |_| path.as_str().to_owned(),
        |path| path.as_str().replace('\\', "/"),
    )
}

fn debug_assert_valid_step_path_component(step_id: &str) {
    debug_assert!(
        crate::id_validation::validate_step_id(step_id).is_ok(),
        "invalid step path component: {step_id:?}"
    );
}

fn debug_assert_valid_execution_dir(execution_dir: &str) {
    debug_assert!(
        !execution_dir.is_empty()
            && !execution_dir.contains('/')
            && !execution_dir.contains('\\')
            && execution_dir != "."
            && execution_dir != "..",
        "invalid execution directory: {execution_dir:?}"
    );
}

#[cfg(test)]
#[path = "tests/paths.rs"]
mod ownership_tests;
