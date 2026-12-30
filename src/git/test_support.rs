use camino::Utf8Path;

use super::repo::GitRepo;

pub(super) fn temp_git_repo() -> (crate::test_support::TestTempDir, GitRepo) {
    let (temp, root) = crate::test_support::temp_git_repo();
    (temp, GitRepo::require(&root).unwrap())
}

pub(super) fn assert_same_path(actual: &Utf8Path, expected: &Utf8Path) {
    assert_eq!(
        actual.canonicalize_utf8().unwrap(),
        expected.canonicalize_utf8().unwrap()
    );
}
