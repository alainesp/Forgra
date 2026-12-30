use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs;
use std::io::Write;
use std::process::Stdio;

use anyhow::{Context, Result, anyhow, bail, ensure};
use camino::{Utf8Path, Utf8PathBuf};

use crate::artifacts::utf8_path_buf;
use crate::line_diff::line_diff_stats;
use crate::workflows::types::ImplementationFileLineStats;

use super::commands::{
    GitCommandOutput, checked_git_output_with_index, git_command, git_output, git_with_input_file,
    run_git_at, run_git_at_with_index, run_git_bytes_at, run_git_bytes_at_with_index,
    run_git_checked_at, run_git_raw_at, run_git_status_at,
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

pub(crate) struct WorktreeCapture {
    pub(crate) patch: Vec<u8>,
    pub(crate) changed_files: Vec<String>,
    pub(crate) old_oids: BTreeMap<String, String>,
}

#[derive(Clone, Copy)]
pub(crate) enum ReplayPatch<'a> {
    Bytes(&'a [u8]),
    File(&'a Utf8Path),
}

pub(crate) fn is_blank_patch(bytes: &[u8]) -> bool {
    bytes.iter().all(u8::is_ascii_whitespace)
}

struct PreparedRefactorIndex {
    _temp: tempfile::TempDir,
    index: Utf8PathBuf,
    accepted_tree: String,
}

impl GitRepo {
    fn prepare_refactor_index(
        worktree: &Utf8Path,
        baseline: &Utf8Path,
    ) -> Result<PreparedRefactorIndex> {
        let temp = tempfile::tempdir()?;
        let index = utf8_path_buf(temp.path().join("index"), "baseline index")?;
        run_git_at_with_index(worktree, ["read-tree", "HEAD"], &index)?;
        run_git_at_with_index(worktree, ["apply", "--cached", baseline.as_str()], &index)?;
        let accepted_tree = run_git_at_with_index(worktree, ["write-tree"], &index)?
            .trim()
            .to_owned();
        mark_untracked_intent_to_add_with_index(worktree, &index)?;
        // Files newly created by Implement may already be tracked in the real index.
        run_git_at_with_index(worktree, ["add", "-A", "--", "."], &index)?;
        Ok(PreparedRefactorIndex {
            _temp: temp,
            index,
            accepted_tree,
        })
    }

    fn refactor_patch_from_index(
        worktree: &Utf8Path,
        prepared: &PreparedRefactorIndex,
    ) -> Result<Vec<u8>> {
        run_git_bytes_at_with_index(
            worktree,
            [
                "diff",
                "--cached",
                "--binary",
                "--find-renames",
                prepared.accepted_tree.as_str(),
                "--",
            ],
            &prepared.index,
        )
    }

    pub(crate) fn refactor_delta(worktree: &Utf8Path, baseline: &Utf8Path) -> Result<Vec<u8>> {
        let prepared = Self::prepare_refactor_index(worktree, baseline)?;
        Self::refactor_patch_from_index(worktree, &prepared)
    }

    pub(crate) fn refactor_capture(
        worktree: &Utf8Path,
        baseline: &Utf8Path,
    ) -> Result<(Vec<u8>, Option<Vec<ImplementationFileLineStats>>)> {
        let prepared = Self::prepare_refactor_index(worktree, baseline)?;
        let patch = Self::refactor_patch_from_index(worktree, &prepared)?;
        let file_line_stats = collect_refactor_file_line_stats(worktree, &prepared, &patch).ok();
        Ok((patch, file_line_stats))
    }

    pub(crate) fn reverse_refactor(worktree: &Utf8Path, delta: &Utf8Path) -> Result<()> {
        run_git_status_at(worktree, ["apply", "--reverse", delta.as_str()])?;
        Ok(())
    }
    pub(crate) fn diff_binary(worktree: &Utf8Path) -> Result<Vec<u8>> {
        mark_untracked_intent_to_add(worktree)?;
        run_git_bytes_at(worktree, ["diff", "--binary", "HEAD", "--"])
    }

    pub(crate) fn diff_binary_without_index_mutation(worktree: &Utf8Path) -> Result<Vec<u8>> {
        Self::with_isolated_index(worktree, |index| {
            run_git_bytes_at_with_index(worktree, ["diff", "--binary", "HEAD", "--"], index)
        })
    }

    pub(super) fn with_isolated_index<T>(
        worktree: &Utf8Path,
        read: impl FnOnce(&Utf8Path) -> Result<T>,
    ) -> Result<T> {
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
        read(&temp_index)
    }

    pub(crate) fn changed_files(worktree: &Utf8Path) -> Result<Vec<String>> {
        mark_untracked_intent_to_add(worktree)?;
        let output = run_git_bytes_at(worktree, ["diff", "--name-status", "-z", "HEAD", "--"])?;
        Ok(parse_git_name_status_z_paths(&output).into_iter().collect())
    }

    /// Shared worktree capture: intent-to-add once, `HEAD` resolved once, one
    /// raw diff for changed/renamed paths and old object IDs, one binary
    /// patch. Produces the same patch bytes and file list as consecutive
    /// `diff_binary` + `changed_files` calls against the real index.
    pub(crate) fn capture_worktree(worktree: &Utf8Path) -> Result<WorktreeCapture> {
        mark_untracked_intent_to_add(worktree)?;
        let head = run_git_at(worktree, ["rev-parse", "--verify", "HEAD"])?
            .trim()
            .to_owned();
        let raw = run_git_bytes_at(
            worktree,
            ["diff", "--raw", "-z", "--no-abbrev", head.as_str(), "--"],
        )?;
        let entries = super::parse_raw_diff_entries(&raw);
        let mut changed = BTreeSet::new();
        let mut old_oids = BTreeMap::new();
        for entry in entries {
            let old_oid = entry.has_old_blob().then_some(entry.old_oid);
            for path in &entry.paths {
                changed.insert(path.clone());
            }
            if let Some(oid) = old_oid {
                for path in &entry.paths {
                    old_oids.insert(path.clone(), oid.clone());
                }
            }
        }
        let patch = run_git_bytes_at(worktree, ["diff", "--binary", head.as_str(), "--"])?;
        Ok(WorktreeCapture {
            patch,
            changed_files: changed.into_iter().collect(),
            old_oids,
        })
    }

    pub(crate) fn capture_worktree_changes(worktree: &Utf8Path) -> Result<(Vec<u8>, Vec<String>)> {
        let capture = Self::capture_worktree(worktree)?;
        Ok((capture.patch, capture.changed_files))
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

    /// Read-only check: true when `patch` is already applied in `worktree`.
    pub(crate) fn check_reverse_patch_applied_at(
        worktree: &Utf8Path,
        patch: &[u8],
    ) -> Result<bool> {
        let mut child = git_command(worktree)
            .args(["apply", "--reverse", "--check", "-"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .with_context(|| "running git apply --reverse --check from stdin")?;
        let mut stdin = child
            .stdin
            .take()
            .ok_or_else(|| anyhow!("git apply stdin was not available"))?;
        stdin
            .write_all(patch)
            .with_context(|| "writing patch to git apply --reverse --check stdin")?;
        drop(stdin);
        let output = child
            .wait_with_output()
            .with_context(|| "waiting for git apply --reverse --check")?;
        Ok(output.status.success())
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
        patch: &[u8],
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
            .write_all(patch)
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

    /// Only for isolated, freshly reset workflow and rehearsal worktrees.
    pub(crate) fn replay_patch_at(
        worktree: &Utf8Path,
        target_head: &str,
        patch: ReplayPatch<'_>,
        scope: &BTreeSet<String>,
    ) -> Result<(GitCommandOutput, Vec<String>)> {
        let mut apply = match patch {
            ReplayPatch::Bytes(bytes) => Self::apply_patch_three_way_stdin_at(worktree, bytes)?,
            ReplayPatch::File(path) => Self::apply_patch_three_way_at(worktree, path)?,
        };
        if apply.success {
            return Ok((apply, Vec::new()));
        }
        let conflicts = Self::conflicted_paths_at(worktree)?;
        if !conflicts.is_empty() {
            return Ok((apply, conflicts));
        }

        // A missing preimage can abort the entire apply, including other files
        // for which Git already reported content conflicts on stderr.
        let conflicts = match reconstruct_merge(worktree, target_head, patch, scope) {
            Ok(paths) => {
                apply.success = paths.is_empty();
                apply.status_code = Some(if apply.success { 0 } else { 1 });
                apply.stderr.push_str(&format!(
                    "\nReconstructed patch with git merge-tree ({} unmerged paths).\n",
                    paths.len()
                ));
                paths
            }
            Err(error) => {
                apply.stderr.push_str(&format!(
                    "\nPatch replay reconstruction failed: {error:#}\n"
                ));
                Vec::new()
            }
        };
        Ok((apply, conflicts))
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
        let patch = fs::read(patch_path)
            .with_context(|| format!("reading patch touched paths from {patch_path}"))?;
        Ok(Self::patch_touched_paths_from_bytes(&patch))
    }

    pub(crate) fn patch_touched_paths_from_bytes(patch: &[u8]) -> BTreeSet<String> {
        patch_touched_paths_from_bytes(patch)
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

    #[cfg(test)]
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

fn ensure_replay_base(worktree: &Utf8Path, head: &str) -> Result<()> {
    GitRepo::ensure_head_at(worktree, head, "patch replay worktree")?;
    let status = run_git_bytes_at(
        worktree,
        [
            "status",
            "--porcelain",
            "-z",
            "--untracked-files=all",
            "--ignore-submodules=none",
        ],
    )?;
    ensure!(status.is_empty(), "patch replay worktree is not clean");
    Ok(())
}

struct TreeChange {
    before: String,
    after: String,
    added: bool,
}

fn tree_changes(worktree: &Utf8Path, from: &str, to: &str) -> Result<BTreeMap<String, TreeChange>> {
    let output = run_git_bytes_at(
        worktree,
        [
            "diff-tree",
            "-r",
            "--raw",
            "--no-abbrev",
            "--no-renames",
            "--ignore-submodules=none",
            "-z",
            from,
            to,
            "--",
        ],
    )?;
    let mut changes = BTreeMap::new();
    let mut fields = std::str::from_utf8(&output)?.split_terminator('\0');
    while let Some(header) = fields.next() {
        let path = fields.next().context("incomplete tree diff")?;
        let parts = header.split(' ').collect::<Vec<_>>();
        let [_, _, before, after, status] = parts.as_slice() else {
            bail!("unexpected tree diff record {header}");
        };
        ensure!(
            matches!(*status, "A" | "M" | "D" | "T"),
            "unexpected tree diff status {status}"
        );
        changes.insert(
            path.to_owned(),
            TreeChange {
                before: (*before).to_owned(),
                after: (*after).to_owned(),
                added: *status == "A",
            },
        );
    }
    Ok(changes)
}

fn complete_ancestor(
    worktree: &Utf8Path,
    index: &Utf8Path,
    head: &str,
    scope: &BTreeSet<String>,
) -> Result<String> {
    // The fake index only has preimages. Carry unrelated files through both
    // synthetic trees so a patch directory rename cannot relocate them.
    // Keep possible target renames visible to merge-tree and the scope check.
    let sparse = run_git_at_with_index(worktree, ["write-tree"], index)?;
    let renames = run_git_bytes_at(
        worktree,
        [
            "diff-tree",
            "-r",
            "-M",
            "--diff-filter=R",
            "--name-only",
            "-z",
            sparse.trim(),
            head,
            "--",
        ],
    )?;
    let destinations = std::str::from_utf8(&renames)?.split_terminator('\0');
    let preimages = checked_git_output_with_index(worktree, ["ls-files", "-s", "-z"], index)?;
    let info = index.with_file_name("preimages");
    let mut file = fs::File::create(&info)?;
    let zero = "0".repeat(head.len());
    for path in scope.iter().map(String::as_str).chain(destinations) {
        write!(file, "0 {zero}\t{path}\0")?;
    }
    file.write_all(&preimages.stdout)?;
    drop(file);
    run_git_at_with_index(worktree, ["read-tree", head], index)?;
    git_with_input_file(
        worktree,
        ["update-index", "-z", "--index-info"],
        fs::File::open(info)?,
        Some(index),
    )?;
    run_git_at_with_index(worktree, ["write-tree"], index)
}

fn verify_reconstructed_patch(
    patch: &[u8],
    scope: &BTreeSet<String>,
    changes: &BTreeMap<String, TreeChange>,
) -> Result<()> {
    ensure!(
        changes.keys().eq(scope),
        "reconstructed changes do not match the original patch scope"
    );
    // Git accepts a patch truncated between hunks. Check each advertised
    // blob against the actual tree, including abbreviated IDs and renames.
    let patch = patch
        .strip_prefix(b"diff --git ")
        .context("missing Git patch header")?;
    for section in split_patch_sections(patch) {
        let mut lines = section
            .split(|&b| b == b'\n')
            .map(|line| line.strip_suffix(b"\r").unwrap_or(line));
        let header = std::str::from_utf8(lines.next().context("missing diff paths")?)
            .context("invalid Git patch paths")?;
        let paths = diff_git_path_tokens(header);
        let [from, to] = paths.as_slice() else {
            bail!("invalid Git patch paths");
        };
        let from = normalize_patch_path(from, true).context("missing source path")?;
        let to = normalize_patch_path(to, true).context("missing destination path")?;
        let before = &changes.get(&from).context("missing source change")?.before;
        let after = &changes
            .get(&to)
            .context("missing destination change")?
            .after;
        let mut indexed = false;
        for line in
            lines.take_while(|line| !line.starts_with(b"@@") && *line != b"GIT binary patch")
        {
            if let Some(index) = line.strip_prefix(b"index ") {
                let index = std::str::from_utf8(index).context("invalid patch index header")?;
                let (old, new) = index
                    .split_whitespace()
                    .next()
                    .and_then(|ids| ids.split_once(".."))
                    .context("invalid patch index header")?;
                ensure!(
                    !indexed && old.len() >= 4 && before.starts_with(old),
                    "invalid patch preimage for {from}"
                );
                ensure!(
                    new.len() >= 4 && after.starts_with(new),
                    "reconstructed postimage does not match patch for {to}"
                );
                indexed = true;
            }
        }
        // Pure renames and mode changes have no index header.
        ensure!(
            indexed || before == after,
            "missing patch postimage for {to}"
        );
    }
    Ok(())
}

fn split_patch_sections(patch: &[u8]) -> impl Iterator<Item = &[u8]> {
    let mut rest = Some(patch);
    std::iter::from_fn(move || {
        let current = rest?;
        match current
            .windows(b"\ndiff --git ".len())
            .position(|window| window == b"\ndiff --git ")
        {
            Some(offset) => {
                rest = Some(&current[offset + 1..]);
                Some(&current[..offset])
            }
            None => {
                rest = None;
                Some(current)
            }
        }
    })
}

fn reconstruct_merge(
    worktree: &Utf8Path,
    head: &str,
    patch: ReplayPatch<'_>,
    scope: &BTreeSet<String>,
) -> Result<Vec<String>> {
    ensure_replay_base(worktree, head)?;
    ensure!(!scope.is_empty(), "missing patch scope");
    for path in scope {
        ensure!(
            !path.contains(['\\', '\0']) && !path.split('/').any(|p| matches!(p, "" | "." | "..")),
            "unsafe patch path {path:?}"
        );
        let relative = Utf8Path::new(path);
        super::recovery::validate_relative(relative)?;
        ensure!(
            !super::recovery::has_non_directory_parent(worktree, relative)
                && !worktree.join(path).is_dir(),
            "file/directory collision at patch path {path}"
        );
    }

    let temp = tempfile::Builder::new()
        .prefix("forgra-replay-")
        .tempdir()?;
    let dir = utf8_path_buf(temp.path().to_owned(), "temporary replay directory")?;
    let index = dir.join("index");
    let input = dir.join("original.patch");
    match patch {
        ReplayPatch::Bytes(bytes) => fs::write(&input, bytes)?,
        ReplayPatch::File(path) => {
            fs::copy(path, &input)?;
        }
    }
    run_git_status_at(
        worktree,
        [
            "apply",
            &format!("--build-fake-ancestor={index}"),
            input.as_str(),
        ],
    )
    .context("building temporary ancestor index")?;
    let base = complete_ancestor(worktree, &index, head, scope)?;
    run_git_at_with_index(worktree, ["apply", "--cached", input.as_str()], &index)
        .context("applying complete patch to ancestor index")?;
    let patched = run_git_at_with_index(worktree, ["write-tree"], &index)?;
    verify_reconstructed_patch(
        &fs::read(&input)?,
        scope,
        &tree_changes(worktree, base.trim(), patched.trim())?,
    )?;

    let output = git_output(
        worktree,
        [
            "merge-tree",
            "--write-tree",
            "-z",
            "--no-messages",
            &format!("--merge-base={}", base.trim()),
            head,
            patched.trim(),
        ],
    )?;
    let (tree, stages, conflicts) = parse_tree_merge(&output, scope, head.len())?;
    let changes = tree_changes(worktree, head, tree)?;
    let backup = dir.join("backup");
    for (path, change) in &changes {
        ensure!(
            scope.contains(path),
            "merged path outside original patch scope: {path}"
        );
        // read-tree can silently overwrite ignored files in a recycled slot.
        if change.added {
            ensure!(
                matches!(fs::symlink_metadata(worktree.join(path)), Err(e) if e.kind() == std::io::ErrorKind::NotFound),
                "cannot safely add merged path {path}"
            );
        } else {
            super::recovery::copy_entry(&worktree.join(path), &backup.join(path))?;
        }
    }

    // Drop stage zero before restoring Git's exact higher-stage records.
    let info = dir.join("index-info");
    if !conflicts.is_empty() {
        let mut file = fs::File::create(&info)?;
        let zero = "0".repeat(head.len());
        for path in &conflicts {
            write!(file, "0 {zero}\t{path}\0")?;
        }
        file.write_all(stages.as_bytes())?;
    }

    ensure_replay_base(worktree, head)?;
    let checkout = || -> Result<()> {
        run_git_status_at(worktree, ["read-tree", "-m", "-u", head, tree])
            .context("checking out reconstructed merge")?;
        if !conflicts.is_empty() {
            git_with_input_file(
                worktree,
                ["update-index", "-z", "--index-info"],
                fs::File::open(info)?,
                None,
            )
            .context("restoring merge conflict stages")?;
            ensure!(
                run_git_bytes_at(worktree, ["ls-files", "-u", "-z"])? == stages.as_bytes(),
                "incomplete conflict stages after merge"
            );
        }
        GitRepo::ensure_head_at(worktree, head, "patch replay worktree")
    };
    if let Err(error) = checkout() {
        rollback_checkout(worktree, head, &changes, &backup)
            .with_context(|| format!("rollback failed after {error:#}"))?;
        return Err(error);
    }
    Ok(conflicts.into_iter().collect())
}

fn rollback_checkout(
    worktree: &Utf8Path,
    head: &str,
    changes: &BTreeMap<String, TreeChange>,
    backup: &Utf8Path,
) -> Result<()> {
    // read-tree can write files before committing its index. Restore the
    // verified paths directly, without rerunning a failing checkout filter.
    GitRepo::ensure_head_at(worktree, head, "patch replay worktree")?;
    for (path, change) in changes {
        let dest = worktree.join(path);
        ensure!(
            !super::recovery::has_non_directory_parent(worktree, Utf8Path::new(path)),
            "unsafe parent while restoring {path}"
        );
        match super::recovery::remove_working_file(&dest) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            result => result?,
        }
        if !change.added {
            super::recovery::copy_entry(&backup.join(path), &dest)?;
        }
    }
    run_git_status_at(worktree, ["read-tree", "--reset", head])?;
    ensure_replay_base(worktree, head)
}

fn parse_tree_merge<'a>(
    output: &'a std::process::Output,
    scope: &BTreeSet<String>,
    oid_len: usize,
) -> Result<(&'a str, &'a str, BTreeSet<String>)> {
    ensure!(
        matches!(output.status.code(), Some(0 | 1)),
        "git merge-tree with an explicit base requires Git 2.45 or newer: {}",
        String::from_utf8_lossy(&output.stderr).trim()
    );
    let (tree, stages) = std::str::from_utf8(&output.stdout)?
        .split_once('\0')
        .context("missing merge-tree result (direct tree merging requires Git 2.45 or newer)")?;
    let valid_oid = |s: &str| s.len() == oid_len && s.bytes().all(|b| b.is_ascii_hexdigit());
    ensure!(valid_oid(tree), "invalid merge-tree result");
    ensure!(
        if output.status.success() {
            stages.is_empty()
        } else {
            stages.ends_with('\0')
        },
        "merge-tree status and conflict stages disagree"
    );
    let mut conflicts = BTreeSet::new();
    for record in stages.split_terminator('\0') {
        let (fields, path) = record
            .split_once('\t')
            .context("invalid merge-tree record")?;
        let fields = fields.split(' ').collect::<Vec<_>>();
        ensure!(
            matches!(&fields[..], ["100644" | "100755" | "120000", oid, "1" | "2" | "3"] if valid_oid(oid)),
            "invalid or unsupported merge-tree stage"
        );
        ensure!(
            scope.contains(path),
            "conflict outside original patch scope: {path}"
        );
        conflicts.insert(path.to_owned());
    }
    Ok((tree, stages, conflicts))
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

pub(crate) fn bytes_to_text_lines(bytes: Vec<u8>) -> Option<Vec<String>> {
    if bytes.contains(&0) {
        return None;
    }
    String::from_utf8(bytes)
        .ok()
        .map(|text| text.lines().map(str::to_owned).collect())
}

pub(crate) fn implementation_file_line_stats_from_lines(
    path: &str,
    old_lines: &[String],
    new_lines: &[String],
) -> ImplementationFileLineStats {
    let stats = line_diff_stats(old_lines, new_lines);
    ImplementationFileLineStats {
        path: path.to_owned(),
        deleted: stats.deleted,
        added: stats.added,
        modified: stats.modified,
    }
}

fn zero_line_stats(path: &str) -> ImplementationFileLineStats {
    ImplementationFileLineStats {
        path: path.to_owned(),
        deleted: 0,
        added: 0,
        modified: 0,
    }
}

fn refactor_line_stats_from_bytes(
    old_path: Option<&str>,
    new_path: Option<&str>,
    old: Option<Vec<u8>>,
    new: Option<Vec<u8>>,
) -> Option<ImplementationFileLineStats> {
    // Only an absent side in the change record means empty content; a failed
    // batch read for a present side yields no stats for that file.
    let old = old?;
    let new = new?;
    let path = new_path.or(old_path)?;
    if old == new {
        return Some(zero_line_stats(path));
    }
    Some(implementation_file_line_stats_from_lines(
        path,
        &bytes_to_text_lines(old)?,
        &bytes_to_text_lines(new)?,
    ))
}

#[derive(Clone)]
struct RefactorStatSide {
    old_path: Option<String>,
    new_path: Option<String>,
    old_oid: Option<String>,
    new_oid: Option<String>,
}

fn collect_refactor_file_line_stats(
    worktree: &Utf8Path,
    prepared: &PreparedRefactorIndex,
    patch: &[u8],
) -> Result<Vec<ImplementationFileLineStats>> {
    let output = checked_git_output_with_index(
        worktree,
        [
            "diff",
            "--cached",
            "--raw",
            "-z",
            "--no-abbrev",
            "--find-renames",
            prepared.accepted_tree.as_str(),
            "--",
        ],
        &prepared.index,
    )?;
    let entries = super::parse_raw_diff_entries(&output.stdout);
    let sides = entries
        .into_iter()
        .filter_map(|entry| {
            let has_old_blob = entry.has_old_blob();
            let has_new_blob = entry.has_new_blob();
            let (old_path, new_path) =
                match (entry.status.as_bytes().first(), entry.paths.as_slice()) {
                    (Some(b'A'), [path]) => (None, Some(path.clone())),
                    (Some(b'D'), [path]) => (Some(path.clone()), None),
                    (Some(b'M' | b'T'), [path]) => (Some(path.clone()), Some(path.clone())),
                    (Some(b'R'), [from, to]) => (Some(from.clone()), Some(to.clone())),
                    _ => return None,
                };
            Some(RefactorStatSide {
                old_path,
                new_path,
                old_oid: has_old_blob.then_some(entry.old_oid),
                new_oid: has_new_blob.then_some(entry.new_oid),
            })
        })
        .collect::<Vec<_>>();
    // Fetch every affected blob through one OID-only cat-file process.
    let mut oid_indices = BTreeMap::<String, usize>::new();
    let mut specs = Vec::new();
    let mut register = |oid: &Option<String>| -> Option<usize> {
        let oid = oid.as_ref()?;
        let next = specs.len();
        Some(*oid_indices.entry(oid.clone()).or_insert_with(|| {
            specs.push(oid.clone());
            next
        }))
    };
    let indices = sides
        .iter()
        .map(|side| (register(&side.old_oid), register(&side.new_oid)))
        .collect::<Vec<_>>();
    let timeout = crate::bounded_process::LOCAL_GIT_TIMEOUT;
    let objects =
        super::context::cat_file_batch_at(worktree, &specs, u64::MAX, timeout).unwrap_or_default();
    let take_blob = |index: Option<usize>| match index.and_then(|index| objects.get(index)) {
        Some(super::context::BatchObject::Object { bytes, .. }) => Some(bytes.clone()),
        _ => None,
    };
    let mut stats_by_path = BTreeMap::new();
    for (side, (old_index, new_index)) in sides.iter().zip(indices) {
        let old_bytes = if side.old_path.is_none() {
            Some(Vec::new())
        } else {
            take_blob(old_index)
        };
        let new_bytes = if side.new_path.is_none() {
            Some(Vec::new())
        } else {
            take_blob(new_index)
        };
        let stats = refactor_line_stats_from_bytes(
            side.old_path.as_deref(),
            side.new_path.as_deref(),
            old_bytes,
            new_bytes,
        );
        if let Some(stats) = stats {
            if let (Some(from), Some(to)) = (side.old_path.as_deref(), side.new_path.as_deref())
                && from != to
            {
                stats_by_path.insert(from.to_owned(), zero_line_stats(from));
            }
            stats_by_path.insert(stats.path.clone(), stats);
        }
    }
    let changed_files = GitRepo::patch_touched_paths_from_bytes(patch);
    Ok(changed_files
        .into_iter()
        .filter_map(|path| stats_by_path.remove(&path))
        .collect())
}

pub(super) fn mark_untracked_intent_to_add(worktree: &Utf8Path) -> Result<()> {
    let untracked = untracked_paths(worktree)?;
    enforce_untracked_path_capture_budget(&untracked)?;
    if untracked.is_empty() {
        return Ok(());
    }

    let mut args = vec!["--literal-pathspecs", "add", "-N", "--"];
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

    let mut args = vec!["--literal-pathspecs", "add", "-N", "--"];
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

fn patch_touched_paths_from_bytes(patch: &[u8]) -> BTreeSet<String> {
    let mut paths = BTreeSet::new();
    let mut in_body = false;
    for raw_line in patch.split(|&b| b == b'\n') {
        let line = raw_line.strip_suffix(b"\r").unwrap_or(raw_line);
        if let Some(rest) = line.strip_prefix(b"diff --git ") {
            in_body = false;
            if let Ok(rest) = std::str::from_utf8(rest) {
                for token in diff_git_path_tokens(rest) {
                    if let Some(path) = normalize_patch_path(&token, true) {
                        paths.insert(path);
                    }
                }
            }
        } else if in_body || line.starts_with(b"@@") || line == b"GIT binary patch" {
            in_body = true;
        } else if let Some(rest) = line
            .strip_prefix(b"--- ")
            .or_else(|| line.strip_prefix(b"+++ "))
            && let Ok(rest) = std::str::from_utf8(rest)
            && let Some(path) = normalize_patch_path(rest, true)
        {
            paths.insert(path);
        } else if let Some(rest) = line
            .strip_prefix(b"rename from ")
            .or_else(|| line.strip_prefix(b"rename to "))
            .or_else(|| line.strip_prefix(b"copy from "))
            .or_else(|| line.strip_prefix(b"copy to "))
            && let Ok(rest) = std::str::from_utf8(rest)
            && let Some(path) = normalize_patch_path(rest, false)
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
mod tests {
    use std::collections::BTreeSet;
    use std::fs;

    use crate::artifacts::FORGRA_DIR;
    use crate::git::commands::run_git_at;
    use crate::git::test_support::temp_git_repo;
    use crate::test_support;
    use uuid::Uuid;

    use super::*;

    #[cfg(unix)]
    #[test]
    fn refactor_stats_record_zero_for_mode_only_changes() -> Result<()> {
        use std::os::unix::fs::PermissionsExt;

        let (_temp, repo) = temp_git_repo();
        let root = &repo.root;
        let baseline = root
            .parent()
            .unwrap()
            .join(format!("{}.patch", uuid::Uuid::new_v4()));
        fs::write(root.join("script.sh"), "echo hi\n")?;
        let accepted = GitRepo::diff_binary_without_index_mutation(root)?;
        fs::write(&baseline, &accepted)?;
        fs::set_permissions(root.join("script.sh"), fs::Permissions::from_mode(0o755))?;
        let (patch, stats) = GitRepo::refactor_capture(root, &baseline)?;
        let text = String::from_utf8_lossy(&patch);
        assert!(text.contains("100644") && text.contains("100755"), "{text}");
        assert_eq!(
            stats.expect("mode-only stats").as_slice(),
            &[ImplementationFileLineStats {
                path: "script.sh".to_owned(),
                deleted: 0,
                added: 0,
                modified: 0,
            }]
        );
        fs::remove_file(baseline)?;
        Ok(())
    }
    #[test]
    fn reverse_check_detects_already_applied_patch() -> Result<()> {
        let (_temp, repo) = temp_git_repo();
        let root = &repo.root;
        fs::write(root.join("tracked.txt"), "one\n")?;
        run_git_at(root, ["add", "tracked.txt"])?;
        run_git_at(root, ["commit", "-m", "initial"])?;
        fs::write(root.join("tracked.txt"), "two\n")?;
        let patch = GitRepo::diff_binary(root)?;
        assert!(!is_blank_patch(&patch));
        assert!(GitRepo::check_reverse_patch_applied_at(root, &patch)?);
        run_git_at(root, ["checkout", "--", "tracked.txt"])?;
        assert!(!GitRepo::check_reverse_patch_applied_at(root, &patch)?);
        assert!(!GitRepo::check_reverse_patch_applied_at(
            root,
            b"not a patch"
        )?);
        Ok(())
    }

    #[test]
    fn replay_rejects_unsupported_merge_tree_and_invalid_stage_output() {
        let (_temp, repo) = temp_git_repo();
        let scope = BTreeSet::from(["README.md".to_owned()]);
        let mut output = git_output(&repo.root, ["merge-tree", "--unknown-option"]).unwrap();
        let error = parse_tree_merge(&output, &scope, 40).unwrap_err();
        assert!(error.to_string().contains("Git 2.45"));

        output.status = git_output(&repo.root, ["diff", "--quiet", "HEAD", "HEAD"])
            .unwrap()
            .status;
        let oid = "1".repeat(40);
        output.stdout = format!("{oid}\0").into_bytes();
        assert!(parse_tree_merge(&output, &scope, 40).is_ok());
        fs::write(repo.root.join("README.md"), "new\n").unwrap();
        output.status = git_output(&repo.root, ["diff", "--quiet"]).unwrap().status;
        for stages in ["", "broken\0", "100644 123 1\tREADME.md\0"] {
            output.stdout = format!("{oid}\0{stages}").into_bytes();
            assert!(parse_tree_merge(&output, &scope, 40).is_err());
        }
        output.stdout = format!("{oid}\x00100644 {oid} 2\toutside\0").into_bytes();
        let error = parse_tree_merge(&output, &scope, 40).unwrap_err();
        assert!(error.to_string().contains("outside original patch scope"));
    }

    #[test]
    fn decodes_git_c_style_quoted_paths_bytewise() {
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

    #[test]
    fn patch_touched_paths_decode_quoted_headers_and_preserve_backslashes() {
        let paths = GitRepo::patch_touched_paths_from_bytes(
            b"diff --git \"a/tab\\tquote\\\"slash\\\\control\\001\" \"b/tab\\tquote\\\"slash\\\\control\\001\"\n\
             --- \"a/tab\\tquote\\\"slash\\\\control\\001\"\n\
             +++ \"b/tab\\tquote\\\"slash\\\\control\\001\"\n",
        );
        assert_eq!(
            paths,
            BTreeSet::from(["tab\tquote\"slash\\control\u{1}".to_owned()])
        );
    }

    #[test]
    fn patch_touched_paths_parse_unquoted_spaces_and_b_prefix_text() {
        let paths = GitRepo::patch_touched_paths_from_bytes(
            b"diff --git a/dir/a b/file name.txt b/dir/a b/file name.txt\n\
             --- a/dir/a b/file name.txt\n\
             +++ b/dir/a b/file name.txt\n",
        );
        assert_eq!(paths, BTreeSet::from(["dir/a b/file name.txt".to_owned()]));
    }

    #[test]
    fn patch_touched_paths_include_rename_and_copy_old_and_new_paths() {
        let paths = GitRepo::patch_touched_paths_from_bytes(
            b"diff --git a/old name.txt b/new name.txt\n\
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

    #[test]
    fn git_path_helpers_handle_spaced_and_non_ascii_filenames() {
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

    #[test]
    fn non_utf8_patch_capture_and_operations_are_byte_exact() -> Result<()> {
        let (_temp, repo) = temp_git_repo();
        let root = &repo.root;
        let base = b"caf\xe9 \xa9 \xab\xbb\n";
        let modified = b"caf\xe9 \xa9 \xab\xbb changed\n";
        fs::write(root.join("legacy.txt"), base)?;
        test_support::commit_all(root, "base");
        fs::write(root.join("legacy.txt"), modified)?;

        let diff = GitRepo::diff_binary(root)?;
        assert!(diff.contains(&0xa9) && diff.contains(&0xab) && diff.contains(&0xbb));
        let capture = GitRepo::capture_worktree(root)?;
        assert_eq!(capture.patch, diff);
        assert_eq!(GitRepo::capture_worktree_changes(root)?.0, diff);
        assert_eq!(GitRepo::diff_binary_without_index_mutation(root)?, diff);
        assert_eq!(
            GitRepo::patch_touched_paths_from_bytes(&diff),
            BTreeSet::from(["legacy.txt".to_owned()])
        );

        let patch_path = root
            .parent()
            .unwrap()
            .join(format!("non-utf8-{}.patch", Uuid::new_v4()));
        fs::write(&patch_path, &diff)?;
        assert_eq!(
            GitRepo::patch_touched_paths(&patch_path)?,
            BTreeSet::from(["legacy.txt".to_owned()])
        );
        assert!(GitRepo::check_reverse_patch_applied_at(root, &diff)?);
        run_git_at(root, ["checkout", "--", "legacy.txt"])?;
        assert!(!GitRepo::check_reverse_patch_applied_at(root, &diff)?);
        let applied = GitRepo::apply_patch_clean_at(root, &patch_path)?;
        assert!(applied.success, "{}", applied.stderr);
        assert_eq!(fs::read(root.join("legacy.txt"))?, modified);
        run_git_at(root, ["checkout", "--", "legacy.txt"])?;
        let applied = GitRepo::apply_patch_three_way_stdin_at(root, &diff)?;
        assert!(applied.success, "{}", applied.stderr);
        assert_eq!(fs::read(root.join("legacy.txt"))?, modified);
        fs::remove_file(patch_path)?;
        Ok(())
    }

    #[test]
    fn patch_touched_paths_skip_non_utf8_hunk_bodies_and_accept_crlf_headers() {
        let patch = b"diff --git a/legacy.txt b/legacy.txt\r\n\
            --- a/legacy.txt\r\n\
            +++ b/legacy.txt\r\n\
            @@ -1 +1 @@\r\n\
            -\xff\r\n\
            +\xfe\r\n";
        assert_eq!(
            GitRepo::patch_touched_paths_from_bytes(patch),
            BTreeSet::from(["legacy.txt".to_owned()])
        );
    }

    #[test]
    fn non_utf8_replay_patch_direct_and_reconstruct_merge() -> Result<()> {
        let (_temp, repo) = temp_git_repo();
        let root = &repo.root;
        let base = b"caf\xe9 \xa9 \xab\xbb\n";
        let modified = b"caf\xe9 \xa9 \xab\xbb changed\n";
        fs::write(root.join("legacy.txt"), base)?;
        fs::write(root.join("keep.txt"), "keep\n")?;
        test_support::commit_all(root, "base");
        fs::write(root.join("legacy.txt"), modified)?;
        let patch = GitRepo::diff_binary(root)?;
        let scope = GitRepo::patch_touched_paths_from_bytes(&patch);
        let worktree = repo.create_worktree(Uuid::new_v4(), "replay")?;
        let head = GitRepo::head_sha_at(&worktree)?;

        let (apply, conflicts) =
            GitRepo::replay_patch_at(&worktree, &head, ReplayPatch::Bytes(&patch), &scope)?;
        assert!(apply.success, "{}", apply.stderr);
        assert!(conflicts.is_empty());
        assert_eq!(fs::read(worktree.join("legacy.txt"))?, modified);

        GitRepo::reset_worktree_to(&worktree, &head)?;
        let conflicts = reconstruct_merge(&worktree, &head, ReplayPatch::Bytes(&patch), &scope)?;
        assert!(conflicts.is_empty());
        assert_eq!(fs::read(worktree.join("legacy.txt"))?, modified);
        Ok(())
    }

    #[test]
    fn refactor_capture_delta_and_reverse_handle_non_utf8_edits() -> Result<()> {
        let (_temp, repo) = temp_git_repo();
        let root = &repo.root;
        fs::write(root.join("legacy.txt"), b"caf\xe9 \xa9 \xab\xbb\n")?;
        test_support::commit_all(root, "base");
        fs::write(root.join("legacy.txt"), b"caf\xe9 \xa9 \xab\xbb impl\n")?;
        let accepted = GitRepo::diff_binary_without_index_mutation(root)?;
        let baseline = root
            .parent()
            .unwrap()
            .join(format!("refactor-base-{}.patch", Uuid::new_v4()));
        let delta_path = root
            .parent()
            .unwrap()
            .join(format!("refactor-delta-{}.patch", Uuid::new_v4()));
        fs::write(&baseline, &accepted)?;

        let utf8 = "café © « »\n".as_bytes();
        fs::write(root.join("legacy.txt"), utf8)?;
        let (capture, _) = GitRepo::refactor_capture(root, &baseline)?;
        assert_eq!(capture, GitRepo::refactor_delta(root, &baseline)?);
        assert!(!capture.is_empty());
        fs::write(&delta_path, &capture)?;
        GitRepo::reverse_refactor(root, &delta_path)?;
        assert_eq!(
            fs::read(root.join("legacy.txt"))?,
            b"caf\xe9 \xa9 \xab\xbb impl\n"
        );

        fs::write(root.join("legacy.txt"), b"caf\xe9 \xa9 \xab\xbb impl2\n")?;
        let (capture, _) = GitRepo::refactor_capture(root, &baseline)?;
        assert!(capture.contains(&0xa9) && capture.contains(&0xab) && capture.contains(&0xbb));
        fs::write(&delta_path, &capture)?;
        GitRepo::reverse_refactor(root, &delta_path)?;
        assert_eq!(
            fs::read(root.join("legacy.txt"))?,
            b"caf\xe9 \xa9 \xab\xbb impl\n"
        );
        fs::remove_file(baseline)?;
        fs::remove_file(delta_path)?;
        Ok(())
    }

    #[test]
    fn capture_worktree_changes_matches_separate_capture_and_file_list() {
        let (_temp, repo) = temp_git_repo();
        let root = &repo.root;
        fs::create_dir_all(root.join("dir with space")).unwrap();
        fs::write(root.join("old name.txt"), "old\n").unwrap();
        fs::write(root.join("dir with space/keep.txt"), "keep\n").unwrap();
        fs::write(root.join("binary.dat"), [0u8, 1, 2, 3]).unwrap();
        test_support::commit_all(root, "base");
        fs::rename(root.join("old name.txt"), root.join("new name.txt")).unwrap();
        fs::write(root.join("new name.txt"), "new content\n").unwrap();
        fs::write(root.join("dir with space/keep.txt"), "changed\n").unwrap();
        fs::write(root.join("quote'name.txt"), "quoted\n").unwrap();
        #[cfg(unix)]
        fs::write(root.join("new\nline.txt"), "line\n").unwrap();
        fs::write(root.join("binary.dat"), [0u8, 9, 8, 7]).unwrap();

        let (patch, changed) = GitRepo::capture_worktree_changes(root).unwrap();
        assert_eq!(patch, GitRepo::diff_binary(root).unwrap());
        assert_eq!(changed, GitRepo::changed_files(root).unwrap());
        assert!(changed.contains(&"old name.txt".to_owned()));
        assert!(changed.contains(&"new name.txt".to_owned()));
        assert!(changed.contains(&"quote'name.txt".to_owned()));
        #[cfg(unix)]
        assert!(changed.contains(&"new\nline.txt".to_owned()));
    }

    #[test]
    fn creates_worktree_generates_patch_and_applies_explicitly() {
        let (_temp, repo) = temp_git_repo();
        let task_id = Uuid::new_v4();
        let worktree = repo.create_worktree(task_id, "implement").unwrap();
        assert!(worktree.as_str().contains(FORGRA_DIR));
        let exclude =
            fs::read_to_string(repo.root.join(".git").join("info").join("exclude")).unwrap();
        assert!(exclude.contains(".forgra/"));
        fs::write(worktree.join("README.md"), "changed\n").unwrap();

        let patch = GitRepo::diff_binary(&worktree).unwrap();
        assert!(String::from_utf8_lossy(&patch).contains("README.md"));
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

    #[test]
    fn non_mutating_patch_capture_includes_untracked_without_changing_index() {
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

        let patch = String::from_utf8_lossy(&patch);
        assert!(patch.contains("README.md"));
        assert!(patch.contains("new.txt"));
        assert!(!patch.contains("ignored.dat"));
        assert_eq!(after_status, before_status);
        assert_eq!(after_index, before_index);
        assert!(after_status.contains(" M README.md"));
        assert!(after_status.contains("?? new.txt"));
    }

    #[test]
    fn apply_rejects_dirty_target_before_conflict() {
        let (_temp, repo) = temp_git_repo();
        let patch_path = repo.root.join("patch.diff");
        fs::write(&patch_path, "diff --git a/README.md b/README.md\n").unwrap();
        fs::write(repo.root.join("README.md"), "dirty\n").unwrap();

        let err = repo.apply_patch(&patch_path).unwrap_err().to_string();
        assert!(err.contains("uncommitted changes"));
    }

    #[test]
    fn patch_helpers_report_missing_files_and_clean_conflicts() {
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
    #[test]
    fn reset_worktree_removes_long_windows_paths_without_persisting_config() {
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

    #[test]
    fn capture_handles_untracked_bracket_glob_filenames_literally() {
        let (_temp, repo) = temp_git_repo();
        let nested = repo.root.join("app").join("[id]");
        fs::create_dir_all(&nested).unwrap();
        fs::write(
            nested.join("page.tsx"),
            "export default function Page() {}\n",
        )
        .unwrap();

        let patch = GitRepo::diff_binary(&repo.root).unwrap();
        let text = String::from_utf8_lossy(&patch);
        assert!(text.contains("app/[id]/page.tsx"), "{text}");
        let changed = GitRepo::changed_files(&repo.root).unwrap();
        assert_eq!(changed, ["app/[id]/page.tsx"]);

        // Untracked `sample[1].txt` alongside existing tracked `sample1.txt`
        // must be captured literally rather than matched as a glob.
        let (_temp2, repo2) = temp_git_repo();
        fs::write(repo2.root.join("sample1.txt"), "tracked\n").unwrap();
        test_support::commit_all(&repo2.root, "add sample1");
        fs::write(repo2.root.join("sample[1].txt"), "untracked bracket\n").unwrap();

        let patch2 = GitRepo::diff_binary(&repo2.root).unwrap();
        let text2 = String::from_utf8_lossy(&patch2);
        assert!(text2.contains("sample[1].txt"), "{text2}");
        let changed2 = GitRepo::changed_files(&repo2.root).unwrap();
        assert_eq!(changed2, ["sample[1].txt"]);
    }
}
