use super::*;

pub const FORGRA_DIR: &str = ".forgra";
pub const FINAL_PATCH_SELECTOR: &str = "final";
pub(super) const TASKS_DIR: &str = "tasks";
pub(super) const WORKTREES_DIR: &str = "worktrees";
pub(super) const ATTACHMENTS_DIR: &str = "attachments";
pub(super) const HISTORY_DIR: &str = "history";
pub(super) const TMP_DIR: &str = "tmp";
pub const UI_PREVIEWS_DIR: &str = "ui-previews";
pub const PLAN_VISUALS_DIR: &str = "plan-visuals";
pub const EXPLAIN_VISUALS_DIR: &str = "explain-visuals";
pub(super) const TASK_METADATA_FILE: &str = "task.json";
pub(super) const FINAL_PATCH_FILE: &str = "final.patch";
pub(super) const RETRY_PREFLIGHT_PATCH: &str = "retry-preflight.patch";
pub(super) const IMPLEMENTATION_RETRY_INPUT: &str = "implementation-retry.json";

pub(super) fn is_execution_retry_file(path: &std::path::Path) -> bool {
    matches!(
        path.file_name().and_then(|name| name.to_str()),
        Some(RETRY_PREFLIGHT_PATCH | IMPLEMENTATION_RETRY_INPUT)
    ) && path
        .ancestors()
        .nth(3)
        .is_some_and(|dir| dir.ends_with(".forgra/tasks"))
}

pub fn ui_previews_root(base: &Utf8Path) -> Utf8PathBuf {
    forgra_root(base).join(UI_PREVIEWS_DIR)
}

pub fn ui_preview_dir(base: &Utf8Path, preview_id: Uuid) -> Utf8PathBuf {
    ui_previews_root(base).join(preview_id.to_string())
}

pub fn plan_visuals_root(base: &Utf8Path) -> Utf8PathBuf {
    forgra_root(base).join(PLAN_VISUALS_DIR)
}

pub fn plan_visual_dir(base: &Utf8Path, visual_id: Uuid) -> Utf8PathBuf {
    plan_visuals_root(base).join(visual_id.to_string())
}

pub fn explain_visuals_root(base: &Utf8Path) -> Utf8PathBuf {
    forgra_root(base).join(EXPLAIN_VISUALS_DIR)
}

pub fn explain_visual_dir(base: &Utf8Path, visual_id: Uuid) -> Utf8PathBuf {
    explain_visuals_root(base).join(visual_id.to_string())
}

pub fn task_root(base: &Utf8Path, task_id: Uuid) -> Utf8PathBuf {
    tasks_root(base).join(task_id.to_string())
}

pub fn forgra_root(base: &Utf8Path) -> Utf8PathBuf {
    base.join(FORGRA_DIR)
}

pub fn tmp_root(base: &Utf8Path) -> Utf8PathBuf {
    forgra_root(base).join(TMP_DIR)
}

pub fn task_metadata_path(task_dir: &Utf8Path) -> Utf8PathBuf {
    task_dir.join(TASK_METADATA_FILE)
}

pub(crate) fn task_execution_path(task_dir: &Utf8Path, execution_dir: &str) -> Utf8PathBuf {
    debug_assert!(is_execution_directory(execution_dir));
    task_dir.join(execution_dir)
}

pub(crate) fn task_execution_file_path(
    task_dir: &Utf8Path,
    execution_dir: &str,
    file_name: &str,
) -> Utf8PathBuf {
    debug_assert!(is_safe_component(file_name));
    task_execution_path(task_dir, execution_dir).join(file_name)
}

pub(super) fn task_attachments_dir(task_dir: &Utf8Path) -> Utf8PathBuf {
    task_dir.join(ATTACHMENTS_DIR)
}

pub(crate) fn task_final_patch_path(task_dir: &Utf8Path) -> Utf8PathBuf {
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

fn is_safe_component(name: &str) -> bool {
    if name.is_empty()
        || name.trim() != name
        || name.ends_with('.')
        || name.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|'])
        || name.chars().any(char::is_control)
    {
        return false;
    }
    // Keep files portable to Windows, where device names also match with extensions.
    let stem = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_lowercase();
    !matches!(stem.as_str(), "con" | "prn" | "aux" | "nul")
        && !matches!(
            stem.as_bytes(),
            [b'c', b'o', b'm', b'1'..=b'9'] | [b'l', b'p', b't', b'1'..=b'9']
        )
}

pub(super) fn is_execution_directory(name: &str) -> bool {
    is_safe_component(name)
        && !matches!(
            name.to_ascii_lowercase().as_str(),
            HISTORY_DIR
                | ATTACHMENTS_DIR
                | TASK_METADATA_FILE
                | FINAL_PATCH_FILE
                | ".corrupt"
                | "execution.lock"
                | "tracker-plan-sync.lock"
        )
}

pub(super) fn validate_auxiliary_name(name: &str) -> Result<()> {
    if name.contains(['/', '\\']) {
        bail!("artifact file name cannot contain path separators: {name}");
    }
    if !is_safe_component(name) {
        bail!("invalid artifact file name: {name:?}");
    }
    let lower = name.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "prompt.md"
            | "stdout.log"
            | "stderr.log"
            | "transcript.md"
            | "classification.md"
            | "labeling.md"
            | "harness-invocations.json"
            | "output.json"
            | "output.md"
            | "replan.md"
            | "plan.md"
            | "patch.patch"
            | "delivery-rework.patch"
            | RETRY_PREFLIGHT_PATCH
            | FINAL_PATCH_FILE
            | "inherited.patch"
            | "pending-conflict.json"
            | "pending-conflict.patch"
            | "scope-input.patch"
            | "scope-retry.txt"
            | "conflict-scope.json"
            | IMPLEMENTATION_RETRY_INPUT
            | ".corrupt"
    ) || matches!(
        super::records::numbered_json_name(&lower),
        Some((
            PlanRevision::PREFIX
                | ReviewRework::PREFIX
                | "check-rework"
                | TestRework::PREFIX
                | FailureRetry::PREFIX
                | StepRetryFeedback::PREFIX
                | StepUserAnswer::PREFIX
                | "question"
                | "event",
            _
        ))
    ) {
        bail!("reserved artifact file name: {name}");
    }
    Ok(())
}

#[cfg(test)]
#[path = "tests/paths.rs"]
mod ownership_tests;
