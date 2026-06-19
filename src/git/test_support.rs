use camino::Utf8Path;
use uuid::Uuid;

use crate::artifacts::{ArtifactStore, TaskKind, TaskMetadata, TaskStatus};

use super::repo::GitRepo;

pub(super) fn temp_git_repo() -> (tempfile::TempDir, GitRepo) {
    let (temp, root) = crate::test_support::temp_git_repo();
    (temp, GitRepo::require(&root).unwrap())
}

pub(super) fn write_task_status(root: &Utf8Path, task_id: Uuid, status: TaskStatus) {
    let mut metadata =
        TaskMetadata::new("workflow", root.to_path_buf(), None, TaskKind::Workflow, 1);
    metadata.id = task_id;
    metadata.status = status;
    ArtifactStore::create(root, &metadata).unwrap();
}

pub(super) fn assert_same_path(actual: &Utf8Path, expected: &Utf8Path) {
    assert_eq!(
        actual.canonicalize_utf8().unwrap(),
        expected.canonicalize_utf8().unwrap()
    );
}
