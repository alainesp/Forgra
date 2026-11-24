use std::collections::BTreeSet;
use std::fmt;
use std::fs;
use std::io::Write;
use std::process::Stdio;

use anyhow::{Context, Result, anyhow, bail};
use camino::{Utf8Path, Utf8PathBuf};

use crate::artifacts::utf8_path_buf;

use super::commands::{
    GitCommandOutput, checked_git_output_with_index, git_command, run_git_at,
    run_git_at_with_index, run_git_bytes_at, run_git_checked_at, run_git_raw_at, run_git_status_at,
};
use super::repo::GitRepo;
use super::status::{
    parse_git_name_status_z_paths, parse_nul_terminated_paths, run_git_nul_path_list,
};

pub(crate) const UNTRACKED_PATH_CAPTURE_BUDGET_BYTES: usize = 24 * 1024;
const UNTRACKED_PATH_DIAGNOSTIC_LIMIT: usize = 10;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct UntrackedPathCaptureBudgetExceeded {
    pub(crate) path_count: usize,
    pub(crate) measured_bytes: usize,
    pub(crate) limit_bytes: usize,
    pub(crate) sample_paths: Vec<String>,
}

impl fmt::Display for UntrackedPathCaptureBudgetExceeded {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "patch capture rejected {} non-ignored untracked paths totaling {} UTF-8 bytes; the limit is {} bytes; first {} sorted paths: {}",
            self.path_count,
            self.measured_bytes,
            self.limit_bytes,
            self.sample_paths.len(),
            self.sample_paths.join(", ")
        )
    }
}

impl std::error::Error for UntrackedPathCaptureBudgetExceeded {}

impl GitRepo {
    pub(crate) fn diff_binary(worktree: &Utf8Path) -> Result<String> {
        mark_untracked_intent_to_add(worktree)?;
        run_git_at(worktree, ["diff", "--binary", "HEAD", "--"])
    }

    pub(crate) fn diff_binary_without_index_mutation(worktree: &Utf8Path) -> Result<String> {
        let mut temp_dir_builder = tempfile::Builder::new();
        temp_dir_builder.prefix("forgra-git-index-");
        let temp_dir = if let Some(parent) = worktree.parent() {
            temp_dir_builder.tempdir_in(parent)
        } else {
            temp_dir_builder.tempdir()
        }
        .with_context(|| "creating temporary git index directory outside worktree")?;
        let temp_index = utf8_path_buf(temp_dir.path().join("index"), "temporary git index path")?;
        let index = git_index_path_at(worktree)?;
        fs::copy(&index, &temp_index)
            .with_context(|| format!("copying git index {index} to temporary index"))?;
        mark_untracked_intent_to_add_with_index(worktree, &temp_index)?;
        run_git_at_with_index(worktree, ["diff", "--binary", "HEAD", "--"], &temp_index)
    }

    pub(crate) fn changed_files(worktree: &Utf8Path) -> Result<Vec<String>> {
        mark_untracked_intent_to_add(worktree)?;
        let output = run_git_bytes_at(worktree, ["diff", "--name-status", "-z", "HEAD", "--"])?;
        Ok(parse_git_name_status_z_paths(&output).into_iter().collect())
    }

    pub(crate) fn added_or_modified_files(worktree: &Utf8Path) -> Result<Vec<String>> {
        let untracked = untracked_paths(worktree)?;
        enforce_untracked_path_capture_budget(&untracked)?;
        let mut paths = run_git_nul_path_list(
            worktree,
            [
                "diff",
                "--no-renames",
                "--diff-filter=AMT",
                "--name-only",
                "-z",
                "HEAD",
                "--",
            ],
        )?;
        paths.extend(untracked);
        Ok(paths)
    }

    pub(crate) fn added_or_modified_files_since_patch(
        worktree: &Utf8Path,
        inherited_patch: Option<&Utf8Path>,
    ) -> Result<Vec<String>> {
        let Some(patch_path) = inherited_patch else {
            return Self::added_or_modified_files(worktree);
        };
        if fs::read(patch_path)
            .with_context(|| format!("reading inherited parent patch {patch_path}"))?
            .iter()
            .all(u8::is_ascii_whitespace)
        {
            return Self::added_or_modified_files(worktree);
        }
        let mut temp_dir_builder = tempfile::Builder::new();
        temp_dir_builder.prefix("forgra-git-index-");
        let temp_dir = if let Some(parent) = worktree.parent() {
            temp_dir_builder.tempdir_in(parent)
        } else {
            temp_dir_builder.tempdir()
        }
        .with_context(|| "creating temporary git index directory outside worktree")?;
        let temp_index = utf8_path_buf(temp_dir.path().join("index"), "temporary git index path")?;
        checked_git_output_with_index(worktree, ["read-tree", "HEAD"], &temp_index)?;
        checked_git_output_with_index(
            worktree,
            ["apply", "--cached", patch_path.as_str()],
            &temp_index,
        )
        .or_else(|_| {
            checked_git_output_with_index(worktree, ["read-tree", "HEAD"], &temp_index)?;
            checked_git_output_with_index(
                worktree,
                ["apply", "--cached", "--3way", patch_path.as_str()],
                &temp_index,
            )
        })
        .with_context(|| {
            format!("replaying inherited parent patch {patch_path} into temporary index")
        })?;
        let untracked_out = checked_git_output_with_index(
            worktree,
            ["ls-files", "--others", "--exclude-standard", "-z"],
            &temp_index,
        )?;
        let untracked = parse_nul_terminated_paths(&untracked_out.stdout)
            .into_iter()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect::<Vec<_>>();
        enforce_untracked_path_capture_budget(&untracked)?;
        let diff_out = checked_git_output_with_index(
            worktree,
            [
                "diff",
                "--no-renames",
                "--diff-filter=AMT",
                "--name-only",
                "-z",
                "--",
            ],
            &temp_index,
        )?;
        let mut paths = parse_nul_terminated_paths(&diff_out.stdout)
            .into_iter()
            .collect::<BTreeSet<_>>();
        paths.extend(untracked);
        Ok(paths.into_iter().collect())
    }

    pub(crate) fn reset_worktree_to(worktree: &Utf8Path, commit: &str) -> Result<()> {
        run_git_status_at(worktree, ["reset", "--hard", commit])?;
        run_git_status_at(worktree, ["clean", "-ffd"])?;
        Ok(())
    }

    pub(crate) fn apply_patch_three_way_at(
        worktree: &Utf8Path,
        patch_path: &Utf8Path,
    ) -> Result<GitCommandOutput> {
        ensure_patch_exists(patch_path)?;
        run_git_raw_at(worktree, ["apply", "--3way", patch_path.as_str()])
            .with_context(|| format!("applying patch {patch_path} with --3way"))
    }

    pub(crate) fn check_apply_patch_at(
        worktree: &Utf8Path,
        patch_path: &Utf8Path,
    ) -> Result<GitCommandOutput> {
        ensure_patch_exists(patch_path)?;
        run_git_raw_at(worktree, ["apply", "--check", patch_path.as_str()])
            .with_context(|| format!("checking patch {patch_path}"))
    }

    pub(crate) fn apply_patch_clean_at(
        worktree: &Utf8Path,
        patch_path: &Utf8Path,
    ) -> Result<GitCommandOutput> {
        let check = Self::check_apply_patch_at(worktree, patch_path)?;
        if !check.success {
            return Ok(check);
        }
        run_git_raw_at(worktree, ["apply", patch_path.as_str()])
            .with_context(|| format!("applying patch {patch_path}"))
    }

    pub(crate) fn apply_patch_three_way_stdin_at(
        worktree: &Utf8Path,
        patch: &str,
    ) -> Result<GitCommandOutput> {
        let mut child = git_command(worktree)
            .args(["apply", "--3way", "-"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .with_context(|| "running git apply --3way from stdin")?;
        let mut stdin = child
            .stdin
            .take()
            .ok_or_else(|| anyhow!("git apply stdin was not available"))?;
        stdin
            .write_all(patch.as_bytes())
            .with_context(|| "writing patch to git apply stdin")?;
        drop(stdin);

        let output = child
            .wait_with_output()
            .with_context(|| "waiting for git apply --3way")?;
        Ok(GitCommandOutput {
            status_code: output.status.code(),
            stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
            success: output.status.success(),
        })
    }

    pub(crate) fn conflicted_paths_at(worktree: &Utf8Path) -> Result<Vec<String>> {
        run_git_nul_path_list(worktree, ["diff", "--name-only", "-z", "--diff-filter=U"])
    }

    pub(crate) fn head_sha_at(worktree: &Utf8Path) -> Result<String> {
        Ok(run_git_at(worktree, ["rev-parse", "HEAD"])?
            .trim()
            .to_owned())
    }

    pub(crate) fn ensure_head_at(worktree: &Utf8Path, expected: &str, label: &str) -> Result<()> {
        let actual = Self::head_sha_at(worktree)?;
        if actual != expected {
            bail!("{label} HEAD changed from {expected} to {actual}");
        }
        Ok(())
    }

    pub(crate) fn patch_touched_paths(patch_path: &Utf8Path) -> Result<BTreeSet<String>> {
        ensure_patch_exists(patch_path)?;
        let patch = fs::read_to_string(patch_path)
            .with_context(|| format!("reading patch touched paths from {patch_path}"))?;
        Ok(Self::patch_touched_paths_from_text(&patch))
    }

    pub(crate) fn patch_touched_paths_from_text(patch: &str) -> BTreeSet<String> {
        patch_touched_paths_from_text(patch)
    }

    pub(crate) fn validate_changed_paths_in_scope(
        worktree: &Utf8Path,
        allowed_paths: &BTreeSet<String>,
    ) -> Result<Vec<String>> {
        let changed = Self::changed_files(worktree)?;
        let outside = changed
            .iter()
            .filter(|path| !allowed_paths.contains(*path))
            .cloned()
            .collect::<Vec<_>>();
        if !outside.is_empty() {
            bail!(
                "conflict resolver edited paths outside original patch scope: {}",
                outside.join(", ")
            );
        }
        Ok(changed)
    }

    pub(crate) fn apply_patch(&self, patch_path: &Utf8Path) -> Result<()> {
        self.ensure_clean()?;
        ensure_patch_exists(patch_path)?;

        self.git_status(["apply", "--check", patch_path.as_str()])
            .with_context(|| format!("patch does not apply cleanly: {patch_path}"))?;
        self.git_status(["apply", patch_path.as_str()])
            .with_context(|| format!("applying patch {patch_path}"))?;
        Ok(())
    }

    pub(crate) fn head_sha(&self) -> Result<String> {
        Ok(self.git_stdout(["rev-parse", "HEAD"])?.trim().to_owned())
    }

    pub(crate) fn conflicted_paths(&self) -> Result<Vec<String>> {
        run_git_nul_path_list(&self.root, ["diff", "--name-only", "-z", "--diff-filter=U"])
    }
}

fn untracked_paths(worktree: &Utf8Path) -> Result<Vec<String>> {
    let untracked_bytes = run_git_bytes_at(
        worktree,
        ["ls-files", "--others", "--exclude-standard", "-z"],
    )?;
    let mut paths = parse_nul_terminated_paths(&untracked_bytes);
    paths.sort();
    Ok(paths)
}

fn enforce_untracked_path_capture_budget(untracked: &[String]) -> Result<()> {
    let measured_bytes = untracked.iter().fold(0_usize, |total, path| {
        total.saturating_add(path.len().saturating_add(1))
    });
    if measured_bytes <= UNTRACKED_PATH_CAPTURE_BUDGET_BYTES {
        return Ok(());
    }
    Err(UntrackedPathCaptureBudgetExceeded {
        path_count: untracked.len(),
        measured_bytes,
        limit_bytes: UNTRACKED_PATH_CAPTURE_BUDGET_BYTES,
        sample_paths: untracked
            .iter()
            .take(UNTRACKED_PATH_DIAGNOSTIC_LIMIT)
            .cloned()
            .collect(),
    }
    .into())
}

fn mark_untracked_intent_to_add(worktree: &Utf8Path) -> Result<()> {
    let untracked = untracked_paths(worktree)?;
    enforce_untracked_path_capture_budget(&untracked)?;
    if untracked.is_empty() {
        return Ok(());
    }

    let mut args = vec!["add", "-N", "--"];
    args.extend(untracked.iter().map(String::as_str));
    run_git_checked_at(worktree, &args).map(|_| ())
}

fn mark_untracked_intent_to_add_with_index(
    worktree: &Utf8Path,
    index_path: &Utf8Path,
) -> Result<()> {
    let untracked = untracked_paths(worktree)?;
    enforce_untracked_path_capture_budget(&untracked)?;
    if untracked.is_empty() {
        return Ok(());
    }

    let mut args = vec!["add", "-N", "--"];
    args.extend(untracked.iter().map(String::as_str));
    checked_git_output_with_index(worktree, &args, index_path).map(|_| ())
}

pub(super) fn git_index_path_at(worktree: &Utf8Path) -> Result<Utf8PathBuf> {
    let path =
        Utf8PathBuf::from(run_git_at(worktree, ["rev-parse", "--git-path", "index"])?.trim());
    Ok(if path.is_absolute() {
        path
    } else {
        worktree.join(path)
    })
}

fn ensure_patch_exists(patch_path: &Utf8Path) -> Result<()> {
    if !patch_path.exists() {
        bail!("patch file does not exist: {patch_path}");
    }
    Ok(())
}

fn patch_touched_paths_from_text(patch: &str) -> BTreeSet<String> {
    let mut paths = BTreeSet::new();
    for line in patch.lines() {
        if let Some(rest) = line.strip_prefix("diff --git ") {
            for token in diff_git_path_tokens(rest) {
                if let Some(path) = normalize_patch_path(&token, true) {
                    paths.insert(path);
                }
            }
        } else if let Some(path) = line
            .strip_prefix("--- ")
            .or_else(|| line.strip_prefix("+++ "))
            .and_then(|rest| normalize_patch_path(rest, true))
        {
            paths.insert(path);
        } else if let Some(path) = line
            .strip_prefix("rename from ")
            .or_else(|| line.strip_prefix("rename to "))
            .or_else(|| line.strip_prefix("copy from "))
            .or_else(|| line.strip_prefix("copy to "))
            .and_then(|rest| normalize_patch_path(rest, false))
        {
            paths.insert(path);
        }
    }
    paths
}

fn diff_git_path_tokens(input: &str) -> Vec<String> {
    let input = input.trim();
    if input.is_empty() {
        return Vec::new();
    }

    if let Some(paths) = split_unquoted_diff_git_paths(input) {
        return vec![paths.0, paths.1];
    }

    split_patch_path_tokens(input).into_iter().take(2).collect()
}

fn split_unquoted_diff_git_paths(input: &str) -> Option<(String, String)> {
    if !input.starts_with("a/") || input.starts_with('"') {
        return None;
    }

    let mut candidates = Vec::new();
    let mut search_from = 0;
    while let Some(offset) = input[search_from..].find(" b/") {
        let separator = search_from + offset;
        let right_start = separator + 1;
        let right = &input[right_start..];
        if right.starts_with("b/") {
            candidates.push((input[..separator].to_owned(), right.to_owned()));
        }
        search_from = right_start;
    }

    if candidates.is_empty() {
        return None;
    }
    if let Some(candidate) = candidates
        .iter()
        .find(|(old, new)| normalize_patch_path(old, true) == normalize_patch_path(new, true))
    {
        return Some(candidate.clone());
    }
    (candidates.len() == 1).then(|| candidates.remove(0))
}

fn split_patch_path_tokens(input: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let bytes = input.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        while index < bytes.len() && bytes[index].is_ascii_whitespace() {
            index += 1;
        }
        if index >= bytes.len() {
            break;
        }
        if bytes[index] == b'"' {
            let start = index;
            index += 1;
            let mut escaped = false;
            while index < bytes.len() {
                let byte = bytes[index];
                index += 1;
                if escaped {
                    escaped = false;
                    continue;
                }
                if byte == b'\\' {
                    escaped = true;
                    continue;
                }
                if byte == b'"' {
                    break;
                }
            }
            tokens.push(input[start..index].to_owned());
        } else {
            let start = index;
            while index < bytes.len() && !bytes[index].is_ascii_whitespace() {
                index += 1;
            }
            tokens.push(input[start..index].to_owned());
        }
    }
    tokens
}

fn normalize_patch_path(path: &str, strip_diff_prefix: bool) -> Option<String> {
    let mut path = path.trim();
    if path == "/dev/null" || path.is_empty() {
        return None;
    }
    let decoded;
    if path.starts_with('"') {
        decoded = decode_git_c_style_quoted_path(path);
        path = decoded.as_str();
    }
    let path = if strip_diff_prefix {
        path.strip_prefix("a/")
            .or_else(|| path.strip_prefix("b/"))
            .unwrap_or(path)
    } else {
        path
    };
    (!path.is_empty()).then(|| path.to_owned())
}

pub(crate) fn decode_git_c_style_quoted_path(path: &str) -> String {
    let bytes = path.trim().as_bytes();
    let inner = if bytes.first() == Some(&b'"') {
        let end = closing_quote_index(bytes).unwrap_or(bytes.len());
        &bytes[1..end]
    } else {
        bytes
    };
    decode_git_c_style_escaped_bytes(inner)
}

fn closing_quote_index(bytes: &[u8]) -> Option<usize> {
    let mut index = 1;
    while index < bytes.len() {
        match bytes[index] {
            b'\\' => index += 2,
            b'"' => return Some(index),
            _ => index += 1,
        }
    }
    None
}

fn decode_git_c_style_escaped_bytes(input: &[u8]) -> String {
    let mut decoded = Vec::with_capacity(input.len());
    let mut index = 0;
    while index < input.len() {
        let byte = input[index];
        if byte != b'\\' {
            decoded.push(byte);
            index += 1;
            continue;
        }

        let Some(next) = input.get(index + 1).copied() else {
            decoded.push(b'\\');
            index += 1;
            continue;
        };

        match next {
            b'a' => {
                decoded.push(0x07);
                index += 2;
            }
            b'b' => {
                decoded.push(0x08);
                index += 2;
            }
            b'f' => {
                decoded.push(0x0c);
                index += 2;
            }
            b'n' => {
                decoded.push(b'\n');
                index += 2;
            }
            b'r' => {
                decoded.push(b'\r');
                index += 2;
            }
            b't' => {
                decoded.push(b'\t');
                index += 2;
            }
            b'v' => {
                decoded.push(0x0b);
                index += 2;
            }
            b'\\' | b'"' => {
                decoded.push(next);
                index += 2;
            }
            b'0'..=b'7'
                if index + 3 < input.len()
                    && input[index + 2].is_ascii_digit()
                    && input[index + 2] <= b'7'
                    && input[index + 3].is_ascii_digit()
                    && input[index + 3] <= b'7' =>
            {
                let value = u16::from(next - b'0') * 64
                    + u16::from(input[index + 2] - b'0') * 8
                    + u16::from(input[index + 3] - b'0');
                if let Ok(value) = u8::try_from(value) {
                    decoded.push(value);
                    index += 4;
                } else {
                    decoded.push(b'\\');
                    decoded.push(next);
                    index += 2;
                }
            }
            b'0'..=b'7' => {
                decoded.push(b'\\');
                decoded.push(next);
                index += 2;
            }
            _ => {
                decoded.push(b'\\');
                decoded.push(next);
                index += 2;
            }
        }
    }

    String::from_utf8_lossy(&decoded).into_owned()
}

#[cfg(test)]
pub(super) mod tests {
    use std::collections::BTreeSet;
    use std::fs;

    use crate::artifacts::FORGRA_DIR;
    use crate::git::commands::run_git_at;
    use crate::git::test_support::temp_git_repo;
    use crate::test_support;
    use uuid::Uuid;

    use super::*;

    fn write_untracked_paths_with_measured_size(root: &Utf8Path, measured_bytes: usize) {
        const PATH_CONTRIBUTION: usize = 96;
        let mut remaining = measured_bytes;
        let mut index = 0_usize;
        while remaining > 0 {
            let contribution = if remaining < PATH_CONTRIBUTION + 6 {
                remaining
            } else if remaining % PATH_CONTRIBUTION < 6 {
                PATH_CONTRIBUTION
            } else {
                remaining.min(PATH_CONTRIBUTION)
            };
            assert!(contribution >= 6);
            let prefix = format!("{index:04}-");
            let path = format!("{prefix}{}", "x".repeat(contribution - 1 - prefix.len()));
            fs::write(root.join(&path), []).unwrap();
            remaining -= contribution;
            index += 1;
        }
        let paths = untracked_paths(root).unwrap();
        assert_eq!(
            paths.iter().map(|path| path.len() + 1).sum::<usize>(),
            measured_bytes
        );
    }

    pub(in crate::git) fn decodes_git_c_style_quoted_paths_bytewise() {
        assert_eq!(
            decode_git_c_style_quoted_path(r#""tabs\tquotes\"slash\\controls\a\b\f\n\r\v""#),
            "tabs\tquotes\"slash\\controls\u{7}\u{8}\u{c}\n\r\u{b}"
        );
        assert_eq!(
            decode_git_c_style_quoted_path(r#""octal\040bytes\303\251""#),
            "octal bytes\u{e9}"
        );
        assert_eq!(
            decode_git_c_style_quoted_path(r#""unknown\qshort\30trail\"#),
            r#"unknown\qshort\30trail\"#
        );
        assert_eq!(
            decode_git_c_style_quoted_path(r#""literal\\backslash""#),
            r#"literal\backslash"#
        );
    }

    pub(in crate::git) fn patch_touched_paths_decode_quoted_headers_and_preserve_backslashes() {
        let paths = GitRepo::patch_touched_paths_from_text(
            "diff --git \"a/tab\\tquote\\\"slash\\\\control\\001\" \"b/tab\\tquote\\\"slash\\\\control\\001\"\n\
             --- \"a/tab\\tquote\\\"slash\\\\control\\001\"\n\
             +++ \"b/tab\\tquote\\\"slash\\\\control\\001\"\n",
        );
        assert_eq!(
            paths,
            BTreeSet::from(["tab\tquote\"slash\\control\u{1}".to_owned()])
        );
    }

    pub(in crate::git) fn patch_touched_paths_parse_unquoted_spaces_and_b_prefix_text() {
        let paths = GitRepo::patch_touched_paths_from_text(
            "diff --git a/dir/a b/file name.txt b/dir/a b/file name.txt\n\
             --- a/dir/a b/file name.txt\n\
             +++ b/dir/a b/file name.txt\n",
        );
        assert_eq!(paths, BTreeSet::from(["dir/a b/file name.txt".to_owned()]));
    }

    pub(in crate::git) fn patch_touched_paths_include_rename_and_copy_old_and_new_paths() {
        let paths = GitRepo::patch_touched_paths_from_text(
            "diff --git a/old name.txt b/new name.txt\n\
             similarity index 100%\n\
             rename from old name.txt\n\
             rename to new name.txt\n\
             diff --git \"a/source\\040file.txt\" \"b/copy\\040file.txt\"\n\
             copy from source file.txt\n\
             copy to copy file.txt\n",
        );
        assert_eq!(
            paths,
            BTreeSet::from([
                "copy file.txt".to_owned(),
                "new name.txt".to_owned(),
                "old name.txt".to_owned(),
                "source file.txt".to_owned(),
            ])
        );
    }

    pub(in crate::git) fn git_path_helpers_handle_spaced_and_non_ascii_filenames() {
        let (_temp, repo) = temp_git_repo();
        let path = "dir/spaced caf\u{e9}.txt";
        fs::create_dir_all(repo.root.join("dir")).unwrap();
        fs::write(repo.root.join(path), "initial\n").unwrap();
        test_support::commit_all(&repo.root, "add unusual path");

        fs::write(repo.root.join(path), "changed\n").unwrap();

        let changed = GitRepo::changed_files(&repo.root).unwrap();
        assert_eq!(changed, vec![path.to_owned()]);
        assert_eq!(
            repo.dirty_paths().unwrap(),
            BTreeSet::from([path.to_owned()])
        );
        assert_eq!(
            GitRepo::validate_changed_paths_in_scope(
                &repo.root,
                &BTreeSet::from([path.to_owned()])
            )
            .unwrap(),
            vec![path.to_owned()]
        );
        assert!(
            GitRepo::validate_changed_paths_in_scope(&repo.root, &BTreeSet::new())
                .unwrap_err()
                .to_string()
                .contains(path)
        );
    }

    pub(in crate::git) fn creates_worktree_generates_patch_and_applies_explicitly() {
        let (_temp, repo) = temp_git_repo();
        let task_id = Uuid::new_v4();
        let worktree = repo.create_worktree(task_id, "implement").unwrap();
        assert!(worktree.as_str().contains(FORGRA_DIR));
        let exclude =
            fs::read_to_string(repo.root.join(".git").join("info").join("exclude")).unwrap();
        assert!(exclude.contains(".forgra/"));
        fs::write(worktree.join("README.md"), "changed\n").unwrap();

        let patch = GitRepo::diff_binary(&worktree).unwrap();
        assert!(patch.contains("README.md"));
        let changed = GitRepo::changed_files(&worktree).unwrap();
        assert_eq!(changed, ["README.md"]);

        let patch_path = repo.root.join(FORGRA_DIR).join("test.patch");
        fs::create_dir_all(patch_path.parent().unwrap()).unwrap();
        fs::write(&patch_path, patch).unwrap();
        repo.apply_patch(&patch_path).unwrap();
        assert_eq!(
            fs::read_to_string(repo.root.join("README.md")).unwrap(),
            "changed\n"
        );
    }

    pub(in crate::git) fn patch_capture_includes_untracked_nonignored_files() {
        let (_temp, repo) = temp_git_repo();
        fs::write(repo.root.join(".gitignore"), "ignored.dat\n").unwrap();
        test_support::commit_all(&repo.root, "ignore runtime file");

        let worktree = repo.create_worktree(Uuid::new_v4(), "implement").unwrap();
        fs::write(worktree.join("new.txt"), "new text\n").unwrap();
        fs::write(worktree.join("image.bin"), [0_u8, 1, 2, 255]).unwrap();
        fs::write(worktree.join("ignored.dat"), "cache\n").unwrap();

        let patch = GitRepo::diff_binary(&worktree).unwrap();
        let changed = GitRepo::changed_files(&worktree).unwrap();

        assert!(changed.contains(&"new.txt".to_owned()));
        assert!(changed.contains(&"image.bin".to_owned()));
        assert!(!changed.contains(&"ignored.dat".to_owned()));
        assert!(patch.contains("new.txt"));
        assert!(patch.contains("image.bin"));
        assert!(!patch.contains("ignored.dat"));

        let patch_path = repo.root.join(FORGRA_DIR).join("untracked.patch");
        fs::create_dir_all(patch_path.parent().unwrap()).unwrap();
        fs::write(&patch_path, patch).unwrap();
        repo.apply_patch(&patch_path).unwrap();

        assert_eq!(
            fs::read_to_string(repo.root.join("new.txt")).unwrap(),
            "new text\n"
        );
        assert_eq!(
            fs::read(repo.root.join("image.bin")).unwrap(),
            vec![0_u8, 1, 2, 255]
        );
        assert!(!repo.root.join("ignored.dat").exists());
    }

    pub(in crate::git) fn non_mutating_patch_capture_includes_untracked_without_changing_index() {
        let (_temp, repo) = temp_git_repo();
        fs::write(repo.root.join(".gitignore"), "ignored.dat\n").unwrap();
        test_support::commit_all(&repo.root, "ignore runtime file");
        fs::write(repo.root.join("README.md"), "changed\n").unwrap();
        fs::write(repo.root.join("new.txt"), "new text\n").unwrap();
        fs::write(repo.root.join("ignored.dat"), "cache\n").unwrap();

        let before_status = repo.status_porcelain().unwrap();
        let before_index = run_git_at(
            &repo.root,
            ["ls-files", "--stage", "--others", "--exclude-standard"],
        )
        .unwrap();

        let patch = GitRepo::diff_binary_without_index_mutation(&repo.root).unwrap();

        let after_status = repo.status_porcelain().unwrap();
        let after_index = run_git_at(
            &repo.root,
            ["ls-files", "--stage", "--others", "--exclude-standard"],
        )
        .unwrap();

        assert!(patch.contains("README.md"));
        assert!(patch.contains("new.txt"));
        assert!(!patch.contains("ignored.dat"));
        assert_eq!(after_status, before_status);
        assert_eq!(after_index, before_index);
        assert!(after_status.contains(" M README.md"));
        assert!(after_status.contains("?? new.txt"));
    }

    pub(in crate::git) fn untracked_path_capture_budget_accepts_limit_and_rejects_one_above() {
        let (_at_limit_temp, at_limit_repo) = temp_git_repo();
        write_untracked_paths_with_measured_size(
            &at_limit_repo.root,
            UNTRACKED_PATH_CAPTURE_BUDGET_BYTES,
        );
        GitRepo::diff_binary(&at_limit_repo.root).unwrap();

        let (_over_limit_temp, over_limit_repo) = temp_git_repo();
        write_untracked_paths_with_measured_size(
            &over_limit_repo.root,
            UNTRACKED_PATH_CAPTURE_BUDGET_BYTES + 1,
        );
        let before_index = run_git_at(&over_limit_repo.root, ["ls-files", "--stage"]).unwrap();

        let error = GitRepo::diff_binary(&over_limit_repo.root).unwrap_err();
        let diagnostic = error
            .downcast_ref::<UntrackedPathCaptureBudgetExceeded>()
            .expect("typed untracked path budget diagnostic");
        assert_eq!(diagnostic.measured_bytes, 24 * 1024 + 1);
        assert_eq!(diagnostic.limit_bytes, 24 * 1024);
        assert_eq!(diagnostic.sample_paths.len(), 10);
        assert!(diagnostic.sample_paths.is_sorted());
        assert_eq!(
            diagnostic.path_count,
            untracked_paths(&over_limit_repo.root).unwrap().len()
        );
        let after_index = run_git_at(&over_limit_repo.root, ["ls-files", "--stage"]).unwrap();
        assert_eq!(after_index, before_index, "index must not be mutated");
    }

    pub(in crate::git) fn apply_rejects_dirty_target_before_conflict() {
        let (_temp, repo) = temp_git_repo();
        let patch_path = repo.root.join("patch.diff");
        fs::write(&patch_path, "diff --git a/README.md b/README.md\n").unwrap();
        fs::write(repo.root.join("README.md"), "dirty\n").unwrap();

        let err = repo.apply_patch(&patch_path).unwrap_err().to_string();
        assert!(err.contains("uncommitted changes"));
    }

    pub(in crate::git) fn patch_helpers_report_missing_files_and_clean_conflicts() {
        let (_temp, repo) = temp_git_repo();
        assert!(repo.conflicted_paths().unwrap().is_empty());
        let missing_patch = repo.root.join("missing.patch");

        assert!(
            repo.apply_patch(&missing_patch)
                .unwrap_err()
                .to_string()
                .contains("does not exist")
        );
        assert!(
            GitRepo::apply_patch_three_way_at(&repo.root, &missing_patch)
                .unwrap_err()
                .to_string()
                .contains("does not exist")
        );
    }

    #[cfg(windows)]
    pub(in crate::git) fn reset_worktree_removes_long_windows_paths_without_persisting_config() {
        let (_temp, repo) = temp_git_repo();
        let mut long_directory = repo.root.join("long-path-reset");
        let mut segment = 0_u8;
        while long_directory.join("remove-me.txt").as_str().len() <= 300 {
            long_directory = long_directory.join(format!("{segment:02}-{}", "x".repeat(60)));
            segment += 1;
        }
        let long_file = long_directory.join("remove-me.txt");
        fs::create_dir_all(&long_directory).unwrap();
        fs::write(&long_file, "remove me\n").unwrap();
        assert!(long_file.as_str().len() > 260, "{long_file}");

        GitRepo::reset_worktree_to(&repo.root, "HEAD").unwrap();

        assert!(!repo.root.join("long-path-reset").exists());
        let persisted = run_git_raw_at(
            &repo.root,
            ["config", "--local", "--get-all", "core.longPaths"],
        )
        .unwrap();
        assert!(!persisted.success);
        assert!(persisted.stdout.trim().is_empty());
    }
}
