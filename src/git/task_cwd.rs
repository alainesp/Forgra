use std::fs;

use anyhow::{Context, Result, bail};
use camino::{Utf8Path, Utf8PathBuf};

pub(crate) fn mirrored_task_process_cwd(
    repo_root: &Utf8Path,
    worktree_root: &Utf8Path,
    target: &Utf8Path,
) -> Result<Utf8PathBuf> {
    let relative = task_target_relative_path(repo_root, target)?;
    let cwd = worktree_root.join(&relative);
    ensure_task_process_cwd(&cwd)?;
    Ok(cwd)
}

pub(crate) fn ensure_task_process_cwd(cwd: &Utf8Path) -> Result<()> {
    if cwd.exists() {
        if !cwd.is_dir() {
            bail!("mirrored task cwd is not a directory: {cwd}");
        }
    } else {
        fs::create_dir_all(cwd).with_context(|| format!("creating mirrored task cwd {cwd}"))?;
    }
    Ok(())
}

pub(crate) fn existing_task_process_cwd(
    repo_root: &Utf8Path,
    target: &Utf8Path,
) -> Result<Utf8PathBuf> {
    let relative = task_target_relative_path(repo_root, target)?;
    let cwd = repo_root.join(&relative);
    if !cwd.is_dir() {
        bail!("task launch cwd no longer exists in target checkout: {cwd}");
    }
    Ok(cwd)
}

fn task_target_relative_path(repo_root: &Utf8Path, target: &Utf8Path) -> Result<Utf8PathBuf> {
    let relative = target.strip_prefix(repo_root).with_context(|| {
        format!("task target '{target}' is not inside repository root '{repo_root}'")
    })?;
    Ok(relative.to_path_buf())
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::{existing_task_process_cwd, mirrored_task_process_cwd};

    #[test]
    fn mirrored_task_cwd_maps_nested_target_and_creates_missing_directory() {
        let (_repo_temp, repo_root) = crate::test_support::temp_utf8_dir();
        let (_worktree_temp, worktree_root) = crate::test_support::temp_utf8_dir();
        let target = repo_root.join("packages/app");
        fs::create_dir_all(&target).unwrap();

        let cwd = mirrored_task_process_cwd(&repo_root, &worktree_root, &target).unwrap();

        assert_eq!(cwd, worktree_root.join("packages/app"));
        assert!(cwd.is_dir());
    }

    #[test]
    fn task_cwd_mapping_rejects_targets_outside_repository() {
        let (_repo_temp, repo_root) = crate::test_support::temp_utf8_dir();
        let (_outside_temp, outside) = crate::test_support::temp_utf8_dir();
        let (_worktree_temp, worktree_root) = crate::test_support::temp_utf8_dir();

        let error = mirrored_task_process_cwd(&repo_root, &worktree_root, &outside).unwrap_err();

        assert!(error.to_string().contains("is not inside repository root"));
    }

    #[test]
    fn mirrored_task_cwd_rejects_existing_non_directory() {
        let (_repo_temp, repo_root) = crate::test_support::temp_utf8_dir();
        let (_worktree_temp, worktree_root) = crate::test_support::temp_utf8_dir();
        let target = repo_root.join("nested");
        fs::create_dir_all(&target).unwrap();
        fs::write(worktree_root.join("nested"), "not a directory").unwrap();

        let error = mirrored_task_process_cwd(&repo_root, &worktree_root, &target).unwrap_err();

        assert!(
            error
                .to_string()
                .contains("mirrored task cwd is not a directory")
        );
    }

    #[test]
    fn existing_task_cwd_rejects_disappeared_nested_target() {
        let (_repo_temp, repo_root) = crate::test_support::temp_utf8_dir();
        let target = repo_root.join("removed/nested");

        let error = existing_task_process_cwd(&repo_root, &target).unwrap_err();

        assert!(
            error
                .to_string()
                .contains("task launch cwd no longer exists in target checkout")
        );
    }
}
