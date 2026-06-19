use std::path::PathBuf;

use tempfile::tempdir;
use uuid::Uuid;

use crate::artifacts::{ArtifactStore, TaskKind, TaskMetadata};

use super::*;

#[test]
fn runtime_root_helpers_share_forgra_layout() {
    let base = Utf8PathBuf::from("repo");
    let task_id = Uuid::nil();

    assert_eq!(forgra_root(&base), base.join(FORGRA_DIR));
    assert_eq!(tasks_root(&base), forgra_root(&base).join(TASKS_DIR));
    assert_eq!(
        task_root(&base, task_id),
        tasks_root(&base).join(task_id.to_string())
    );
    assert_eq!(
        task_metadata_path(&task_root(&base, task_id)),
        task_root(&base, task_id).join(TASK_METADATA_FILE)
    );
    assert_eq!(
        task_execution_file_path(&task_root(&base, task_id), "01-plan", "stdout.log"),
        task_root(&base, task_id).join("01-plan").join("stdout.log")
    );
    assert_eq!(
        task_execution_file_path(&task_root(&base, task_id), "01-plan", "stderr.log"),
        task_root(&base, task_id).join("01-plan").join("stderr.log")
    );
    assert_eq!(
        task_execution_file_path(&task_root(&base, task_id), "01-plan", "transcript.md"),
        task_root(&base, task_id)
            .join("01-plan")
            .join("transcript.md")
    );
    assert_eq!(
        task_execution_file_path(
            &task_root(&base, task_id),
            "05-git",
            "harness-invocations.json",
        ),
        task_root(&base, task_id)
            .join("05-git")
            .join("harness-invocations.json")
    );
    assert_eq!(
        worktrees_root(&base, task_id),
        forgra_root(&base)
            .join(WORKTREES_DIR)
            .join(task_id.to_string())
    );
    assert_eq!(
        worktree_root(&base, task_id, "implement"),
        worktrees_root(&base, task_id).join("implement")
    );
    assert_eq!(
        worktree_pool_root(&base),
        forgra_root(&base).join(WORKTREES_DIR).join("pool")
    );
}

#[test]
fn current_utf8_dir_returns_current_directory() {
    assert!(current_utf8_dir().unwrap().is_dir());
}

#[cfg(windows)]
#[test]
fn normalize_existing_dir_downgrades_local_verbatim_disk_paths() {
    let temp = tempdir().unwrap();
    let target = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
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
    let temp = tempdir().unwrap();
    let target = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
    let metadata = TaskMetadata::new("test", target.clone(), None, TaskKind::Workflow, 1);
    let store = ArtifactStore::create(&target, &metadata).unwrap();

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
        relative_to_task(store.root(), Utf8Path::new("outside/file.txt")),
        "outside/file.txt"
    );
}
