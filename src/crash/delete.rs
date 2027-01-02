use std::fs;
use std::io;
#[cfg(test)]
use std::path::Path;

use anyhow::{Context, Result, bail};
use camino::{Utf8Path, Utf8PathBuf};

use crate::path_containment::{ContainmentRoots, normalize_untrusted_path_allowing_absolute};

use super::crashes_dir;
use super::types::CrashDeleteOutcome;

pub fn delete_crash_report(base_dir: &Utf8Path, report_path: &str) -> Result<CrashDeleteOutcome> {
    let target = validated_crash_report_delete_path(base_dir, report_path)?;
    match fs::remove_file(&target) {
        Ok(()) => Ok(CrashDeleteOutcome::Deleted),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            Ok(CrashDeleteOutcome::AlreadyRemoved)
        }
        Err(error) => Err(error).with_context(|| format!("delete crash report {target}")),
    }
}

fn validated_crash_report_delete_path(
    base_dir: &Utf8Path,
    report_path: &str,
) -> Result<Utf8PathBuf> {
    let input = Utf8Path::new(report_path);
    let normalized = normalize_untrusted_path_allowing_absolute(input)
        .with_context(|| format!("invalid crash report path: {input}"))?;
    if !normalized
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("md"))
    {
        bail!("crash reports must be Markdown files under .forgra/crashes");
    }

    let target = if normalized.is_absolute() {
        normalized
    } else {
        base_dir.join(normalized)
    };
    let crashes = crashes_dir(base_dir);
    let relative = target
        .strip_prefix(&crashes)
        .ok()
        .filter(|path| !path.as_str().is_empty())
        .ok_or_else(|| anyhow::anyhow!("crash report path is outside .forgra/crashes"))?;

    if crashes
        .try_exists()
        .with_context(|| format!("resolve crash report directory {crashes}"))?
    {
        let roots =
            ContainmentRoots::from_existing_dirs([(crashes.as_path(), "crash report directory")])?;
        return roots.resolve_relative_or_missing(&crashes, relative, "crash report");
    }

    let roots = ContainmentRoots::from_existing_dirs([(base_dir, "crash report storage root")])?;
    let relative = target
        .strip_prefix(base_dir)
        .map_err(|_| anyhow::anyhow!("crash report path is outside .forgra/crashes"))?;
    roots.resolve_relative_or_missing(base_dir, relative, "crash report")
}

#[cfg(test)]
mod tests {
    use super::*;
    use camino::Utf8PathBuf;
    fn tempdir() -> std::io::Result<crate::test_support::TestTempDir> {
        crate::test_support::TestTempDir::new()
    }

    #[cfg(unix)]
    fn create_test_dir_symlink(target: &Path, link: &Path) -> std::io::Result<()> {
        std::os::unix::fs::symlink(target, link)
    }

    #[cfg(windows)]
    fn create_test_dir_symlink(target: &Path, link: &Path) -> std::io::Result<()> {
        std::os::windows::fs::symlink_dir(target, link)
    }

    #[cfg(unix)]
    fn create_test_file_symlink(target: &Path, link: &Path) -> std::io::Result<()> {
        std::os::unix::fs::symlink(target, link)
    }

    #[cfg(windows)]
    fn create_test_file_symlink(target: &Path, link: &Path) -> std::io::Result<()> {
        std::os::windows::fs::symlink_file(target, link)
    }

    #[test]
    fn crash_report_delete_removes_valid_report() {
        let temp = tempdir().unwrap();
        let root = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
        let crashes = crashes_dir(&root);
        fs::create_dir_all(&crashes).unwrap();
        let absolute_report = crashes.join("7-99.md");
        let relative_report = crashes.join("8-100.MD");
        fs::write(&absolute_report, "crash").unwrap();
        fs::write(&relative_report, "crash").unwrap();

        let absolute_outcome = delete_crash_report(&root, absolute_report.as_str()).unwrap();
        let relative_outcome = delete_crash_report(&root, ".forgra/crashes/8-100.MD").unwrap();

        assert_eq!(absolute_outcome, CrashDeleteOutcome::Deleted);
        assert_eq!(relative_outcome, CrashDeleteOutcome::Deleted);
        assert!(!absolute_report.exists());
        assert!(!relative_report.exists());
    }

    #[test]
    fn crash_report_delete_rejects_outside_and_non_markdown_paths() {
        let temp = tempdir().unwrap();
        let root = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
        let crashes = crashes_dir(&root);
        fs::create_dir_all(&crashes).unwrap();

        let outside = root.join(".forgra").join("outside.md");
        let non_markdown = crashes.join("7-99.txt");

        assert!(delete_crash_report(&root, outside.as_str()).is_err());
        assert!(delete_crash_report(&root, non_markdown.as_str()).is_err());
    }

    #[test]
    fn crash_report_delete_rejects_symlinked_parent_escape() {
        let temp = tempdir().unwrap();
        let root = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
        let crashes = crashes_dir(&root);
        let outside = root.join("outside");
        fs::create_dir_all(&crashes).unwrap();
        fs::create_dir_all(&outside).unwrap();
        let outside_report = outside.join("outside.md");
        fs::write(&outside_report, "outside").unwrap();
        let link = crashes.join("link");
        if create_test_dir_symlink(outside.as_std_path(), link.as_std_path()).is_err() {
            return;
        }

        let result = delete_crash_report(&root, link.join("outside.md").as_str());

        assert!(result.is_err());
        assert!(outside_report.exists());

        let missing_result =
            delete_crash_report(&root, link.join("missing").join("outside.md").as_str());

        assert!(missing_result.is_err());
    }

    #[test]
    fn crash_report_delete_rejects_parent_components() {
        let temp = tempdir().unwrap();
        let root = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
        let crashes = crashes_dir(&root);
        fs::create_dir_all(crashes.join("nested")).unwrap();
        let report = crashes.join("report.md");
        fs::write(&report, "crash").unwrap();

        let result = delete_crash_report(&root, ".forgra/crashes/nested/../report.md");

        assert!(result.is_err());
        assert!(report.exists());
    }

    #[test]
    fn crash_report_delete_rejects_external_file_symlink() {
        let temp = tempdir().unwrap();
        let root = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
        let crashes = crashes_dir(&root);
        fs::create_dir_all(&crashes).unwrap();
        let outside_report = root.join("outside.md");
        fs::write(&outside_report, "outside").unwrap();
        let link = crashes.join("linked.md");
        if create_test_file_symlink(outside_report.as_std_path(), link.as_std_path()).is_err() {
            return;
        }

        let result = delete_crash_report(&root, link.as_str());

        assert!(result.is_err());
        assert!(outside_report.exists());
        assert!(link.symlink_metadata().is_ok());
    }

    #[test]
    fn crash_report_delete_treats_missing_in_scope_path_as_removed() {
        let temp = tempdir().unwrap();
        let root = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
        let missing = crashes_dir(&root).join("missing.md");

        let outcome = delete_crash_report(&root, missing.as_str()).unwrap();

        assert_eq!(outcome, CrashDeleteOutcome::AlreadyRemoved);
    }
}
