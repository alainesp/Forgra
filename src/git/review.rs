//! Capture what the resolver actually changed, independently of its report.
use std::collections::BTreeSet;
use std::fs;

use anyhow::{Context, Result, ensure};
use camino::Utf8Path;
use sha2::{Digest, Sha256};

use super::{GitRepo, run_git_bytes_at};

pub(crate) const REVIEW_FILE_LIMIT: u64 = 256 * 1024;

pub(crate) struct ExtraChanges {
    pub paths: Vec<String>,
    pub diff: String,
    pub digest: [u8; 32],
}

fn check_text(bytes: &[u8], name: &str) -> Result<()> {
    ensure!(
        bytes.len() as u64 <= REVIEW_FILE_LIMIT,
        "{name} exceeds the 256 KiB review limit"
    );
    ensure!(
        !bytes.contains(&0) && std::str::from_utf8(bytes).is_ok(),
        "{name} is binary or not UTF-8"
    );
    Ok(())
}

impl GitRepo {
    fn resolution_digest(cwd: &Utf8Path) -> Result<[u8; 32]> {
        // Include all changes, including files in the original patch. An altered
        // resolution must never inherit an earlier decision.
        let patch = run_git_bytes_at(
            cwd,
            [
                "diff",
                "--binary",
                "--full-index",
                "--no-renames",
                "--no-color",
                "--no-ext-diff",
                "--no-textconv",
                "HEAD",
                "--",
            ],
        )?;
        Ok(Sha256::digest(patch).into())
    }

    pub(crate) fn extra_changes(
        cwd: &Utf8Path,
        allowed: &BTreeSet<String>,
    ) -> Result<Option<ExtraChanges>> {
        // Includes intent-to-add for non-ignored untracked files, subject to the
        // same capture budget as normal workflow patches.
        super::patch::mark_untracked_intent_to_add(cwd)?;
        // Treat a rename as delete + add so a rename crossing the boundary
        // cannot hide either side behind a pathspec or similarity threshold.
        let raw = run_git_bytes_at(
            cwd,
            [
                "diff",
                "--raw",
                "--no-renames",
                "--no-abbrev",
                "-z",
                "HEAD",
                "--",
            ],
        )?;
        let mut fields = std::str::from_utf8(&raw)?.split_terminator('\0');
        let mut paths = Vec::new();
        while let Some(header) = fields.next() {
            let name = fields.next().context("missing path in git diff")?;
            if allowed.contains(name) {
                continue;
            }
            let mut parts = header.trim_start_matches(':').split_whitespace();
            let old = parts.next().context("missing original mode")?;
            let new = parts.next().context("missing new mode")?;
            let blob = parts.next().context("missing original object")?;
            ensure!(
                [old, new]
                    .iter()
                    .all(|m| matches!(*m, "100644" | "100755" | "000000")),
                "special file {name} requires manual recovery"
            );
            if old != "000000" {
                let size = run_git_bytes_at(cwd, ["cat-file", "-s", blob])?;
                ensure!(
                    std::str::from_utf8(&size)?.trim().parse::<u64>()? <= REVIEW_FILE_LIMIT,
                    "{name} exceeds the 256 KiB review limit"
                );
                check_text(&run_git_bytes_at(cwd, ["cat-file", "blob", blob])?, name)?;
            }
            if new != "000000" {
                let path = cwd.join(name);
                let meta = fs::symlink_metadata(&path)
                    .with_context(|| format!("reading {name} for review"))?;
                ensure!(
                    meta.file_type().is_file()
                        && !super::recovery::has_non_directory_parent(cwd, Utf8Path::new(name)),
                    "special file {name} requires manual recovery"
                );
                ensure!(
                    meta.len() <= REVIEW_FILE_LIMIT,
                    "{name} exceeds the 256 KiB review limit"
                );
                check_text(
                    &fs::read(&path).with_context(|| format!("reading {name} for review"))?,
                    name,
                )?;
            }
            paths.push(name.to_owned());
        }
        if paths.is_empty() {
            return Ok(None);
        }
        // Only materialize a binary patch after every extra file passed the
        // size and text checks. Bracket rendering with the full digest.
        let digest = Self::resolution_digest(cwd)?;
        let mut diff = String::new();
        for name in &paths {
            let bytes = run_git_bytes_at(
                cwd,
                [
                    "--literal-pathspecs",
                    "diff",
                    "--no-color",
                    "--no-renames",
                    "--no-ext-diff",
                    "--no-textconv",
                    "--unified=3",
                    "HEAD",
                    "--",
                    name,
                ],
            )?;
            let text = std::str::from_utf8(&bytes)?;
            ensure!(
                !text.is_empty()
                    && !text
                        .lines()
                        .any(|l| l.starts_with("Binary files ") || l == "GIT binary patch"),
                "cannot render the complete text diff for {name}"
            );
            diff.push_str(text);
        }
        ensure!(
            Self::resolution_digest(cwd)? == digest,
            "resolution changed during review capture"
        );
        Ok(Some(ExtraChanges {
            paths,
            diff,
            digest,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::test_support::temp_git_repo;
    use crate::test_support::commit_all;

    #[test]
    fn conflict_scope_review_captures_add_delete_rename_and_literal_names() {
        let (_temp, repo) = temp_git_repo();
        let root = &repo.root;
        fs::write(root.join("old file"), "renamed\n").unwrap();
        fs::write(root.join("remove"), "delete me\n").unwrap();
        commit_all(root, "base");
        fs::rename(root.join("old file"), root.join("new file")).unwrap();
        fs::write(root.join("file[1]"), "extra\n").unwrap();
        fs::remove_file(root.join("remove")).unwrap();
        fs::write(root.join("README.md"), "inside\n").unwrap();
        let allowed = BTreeSet::from(["README.md".to_owned()]);
        let review = GitRepo::extra_changes(root, &allowed).unwrap().unwrap();
        assert_eq!(review.paths, ["file[1]", "new file", "old file", "remove"]);
        for line in ["+extra", "+renamed", "-renamed", "-delete me"] {
            assert!(review.diff.contains(line));
        }
        assert!(!review.diff.contains("+inside"));
        assert!(GitRepo::validate_changed_paths_in_scope(root, &allowed).is_err());
    }

    #[test]
    fn conflict_scope_review_refuses_non_text_and_oversized_changes() {
        let (_temp, repo) = temp_git_repo();
        for bytes in [
            vec![0, 1],
            vec![255],
            vec![b'x'; REVIEW_FILE_LIMIT as usize + 1],
        ] {
            fs::write(repo.root.join("extra"), bytes).unwrap();
            let error = GitRepo::extra_changes(&repo.root, &BTreeSet::new())
                .err()
                .unwrap();
            assert!(error.to_string().contains("extra"));
        }
    }
}
