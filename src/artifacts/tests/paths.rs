use std::path::PathBuf;

use crate::test_support::temp_utf8_dir;

use super::*;

#[test]
fn runtime_root_helpers_share_forgra_layout() {
    let base = Utf8PathBuf::from("repo");
    let task_id = Uuid::nil();

    let runtime = base.join(".forgra");
    let task = runtime.join("tasks").join(task_id.to_string());
    let worktrees = runtime.join("worktrees");
    let task_worktrees = worktrees.join(task_id.to_string());

    assert_eq!(forgra_root(&base), runtime);
    assert_eq!(tasks_root(&base), runtime.join("tasks"));
    assert_eq!(task_root(&base, task_id), task);
    assert_eq!(task_metadata_path(&task), task.join("task.json"));
    for (execution, file) in [
        ("01-plan", "stdout.log"),
        ("01-plan", "stderr.log"),
        ("01-plan", "transcript.md"),
        ("05-git", "harness-invocations.json"),
    ] {
        let path = task_execution_file_path(&task, execution, file);
        assert_eq!(path, task.join(execution).join(file));
        assert_eq!(
            relative_to_task(&task, &path),
            format!("{execution}/{file}")
        );
    }
    assert_eq!(worktrees_root(&base, task_id), task_worktrees);
    assert_eq!(
        worktree_root(&base, task_id, "implement"),
        task_worktrees.join("implement")
    );
    assert_eq!(worktree_pool_root(&base), worktrees.join("pool"));
}

#[test]
fn current_utf8_dir_returns_current_directory() {
    let _env = crate::test_support::ENV_LOCK.lock().unwrap();
    assert_eq!(
        current_utf8_dir().unwrap().as_std_path(),
        std::env::current_dir().unwrap()
    );
}

#[cfg(windows)]
#[test]
fn normalize_existing_dir_downgrades_local_verbatim_disk_paths() {
    let (_temp, target) = temp_utf8_dir();
    let verbatim = Utf8PathBuf::from(format!(r"\\?\{}", target));

    let normalized = normalize_existing_dir(&verbatim, "target").unwrap();

    assert!(!normalized.as_str().starts_with(r"\\?\"));
    assert_eq!(
        fs::canonicalize(normalized.as_std_path()).unwrap(),
        fs::canonicalize(target.as_std_path()).unwrap()
    );
}

#[test]
fn artifact_paths_cover_fallbacks_and_directory_errors() {
    let (_temp, target) = temp_utf8_dir();

    let file_path = target.join("not-a-dir");
    fs::write(&file_path, "file").unwrap();
    assert!(
        normalize_existing_dir(&file_path, "target")
            .unwrap_err()
            .to_string()
            .contains("must be a directory")
    );

    assert_eq!(
        process_safe_path(PathBuf::from("plain")),
        PathBuf::from("plain")
    );
    assert_eq!(
        relative_to_task(&target, Utf8Path::new("outside/file.txt")),
        "outside/file.txt"
    );
}
