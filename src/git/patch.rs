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
    run_git_at, run_git_at_with_index, run_git_bytes_at, run_git_checked_at, run_git_raw_at,
    run_git_status_at,
};
use super::repo::GitRepo;
use super::status::{
    parse_git_name_status_z, parse_git_name_status_z_paths, parse_nul_terminated_paths,
    run_git_nul_path_list,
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

#[derive(Clone, Copy)]
pub(crate) enum ReplayPatch<'a> {
    Text(&'a str),
    File(&'a Utf8Path),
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
    ) -> Result<String> {
        run_git_at_with_index(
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

    pub(crate) fn refactor_delta(worktree: &Utf8Path, baseline: &Utf8Path) -> Result<String> {
        let prepared = Self::prepare_refactor_index(worktree, baseline)?;
        Self::refactor_patch_from_index(worktree, &prepared)
    }

    pub(crate) fn refactor_capture(
        worktree: &Utf8Path,
        baseline: &Utf8Path,
    ) -> Result<(String, Option<Vec<ImplementationFileLineStats>>)> {
        let prepared = Self::prepare_refactor_index(worktree, baseline)?;
        let patch = Self::refactor_patch_from_index(worktree, &prepared)?;
        let file_line_stats = collect_refactor_file_line_stats(worktree, &prepared, &patch).ok();
        Ok((patch, file_line_stats))
    }

    pub(crate) fn reverse_refactor(worktree: &Utf8Path, delta: &Utf8Path) -> Result<()> {
        run_git_status_at(worktree, ["apply", "--reverse", delta.as_str()])?;
        Ok(())
    }
    pub(crate) fn diff_binary(worktree: &Utf8Path) -> Result<String> {
        mark_untracked_intent_to_add(worktree)?;
        run_git_at(worktree, ["diff", "--binary", "HEAD", "--"])
    }

    pub(crate) fn diff_binary_without_index_mutation(worktree: &Utf8Path) -> Result<String> {
        Self::with_isolated_index(worktree, |index| {
            run_git_at_with_index(worktree, ["diff", "--binary", "HEAD", "--"], index)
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

    /// Only for isolated, freshly reset workflow and rehearsal worktrees.
    pub(crate) fn replay_patch_at(
        worktree: &Utf8Path,
        target_head: &str,
        patch: ReplayPatch<'_>,
        scope: &BTreeSet<String>,
    ) -> Result<(GitCommandOutput, Vec<String>)> {
        let mut apply = match patch {
            ReplayPatch::Text(text) => Self::apply_patch_three_way_stdin_at(worktree, text)?,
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
    patch: &str,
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
        .strip_prefix("diff --git ")
        .context("missing Git patch header")?;
    for section in patch.split("\ndiff --git ") {
        let mut lines = section.lines();
        let paths = diff_git_path_tokens(lines.next().context("missing diff paths")?);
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
        for line in lines.take_while(|line| !line.starts_with("@@") && *line != "GIT binary patch")
        {
            if let Some(index) = line.strip_prefix("index ") {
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
        ReplayPatch::Text(text) => fs::write(&input, text)?,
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
        &fs::read_to_string(&input)?,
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

fn read_refactor_accepted_blob(
    worktree: &Utf8Path,
    accepted_tree: &str,
    path: &str,
) -> Result<Vec<u8>> {
    let spec = format!("{accepted_tree}:{path}");
    run_git_bytes_at(worktree, ["cat-file", "blob", spec.as_str()])
}

fn read_refactor_index_blob(worktree: &Utf8Path, index: &Utf8Path, path: &str) -> Result<Vec<u8>> {
    let spec = format!(":0:{path}");
    Ok(checked_git_output_with_index(worktree, ["cat-file", "blob", spec.as_str()], index)?.stdout)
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

fn refactor_line_stats(
    worktree: &Utf8Path,
    prepared: &PreparedRefactorIndex,
    old_path: Option<&str>,
    new_path: Option<&str>,
) -> Option<ImplementationFileLineStats> {
    // Only an absent side in the change record means empty content.
    let old = match old_path {
        Some(path) => read_refactor_accepted_blob(worktree, &prepared.accepted_tree, path).ok()?,
        None => Vec::new(),
    };
    let new = match new_path {
        Some(path) => read_refactor_index_blob(worktree, &prepared.index, path).ok()?,
        None => Vec::new(),
    };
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

fn collect_refactor_file_line_stats(
    worktree: &Utf8Path,
    prepared: &PreparedRefactorIndex,
    patch: &str,
) -> Result<Vec<ImplementationFileLineStats>> {
    let output = checked_git_output_with_index(
        worktree,
        [
            "diff",
            "--cached",
            "--name-status",
            "-z",
            "--find-renames",
            prepared.accepted_tree.as_str(),
            "--",
        ],
        &prepared.index,
    )?;
    let entries = parse_git_name_status_z(&output.stdout);
    let mut stats_by_path = BTreeMap::new();
    for entry in entries {
        let (old, new) = match (entry.status.as_bytes().first(), entry.paths.as_slice()) {
            (Some(b'A'), [path]) => (None, Some(path.as_str())),
            (Some(b'D'), [path]) => (Some(path.as_str()), None),
            (Some(b'M' | b'T'), [path]) => (Some(path.as_str()), Some(path.as_str())),
            (Some(b'R'), [from, to]) => (Some(from.as_str()), Some(to.as_str())),
            _ => continue,
        };
        if let Some(stats) = refactor_line_stats(worktree, prepared, old, new) {
            if let (Some(from), Some(to)) = (old, new)
                && from != to
            {
                stats_by_path.insert(from.to_owned(), zero_line_stats(from));
            }
            stats_by_path.insert(stats.path.clone(), stats);
        }
    }
    let changed_files = GitRepo::patch_touched_paths_from_text(patch);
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

fn patch_touched_paths_from_text(patch: &str) -> BTreeSet<String> {
    let mut paths = BTreeSet::new();
    let mut in_body = false;
    for line in patch.lines() {
        if let Some(rest) = line.strip_prefix("diff --git ") {
            in_body = false;
            for token in diff_git_path_tokens(rest) {
                if let Some(path) = normalize_patch_path(&token, true) {
                    paths.insert(path);
                }
            }
        } else if in_body || line.starts_with("@@") || line == "GIT binary patch" {
            in_body = true;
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
mod tests {
    use std::collections::BTreeSet;
    use std::fs;

    use crate::artifacts::FORGRA_DIR;
    use crate::git::commands::run_git_at;
    use crate::git::test_support::temp_git_repo;
    use crate::test_support;
    use uuid::Uuid;

    use super::*;

    fn replay(repo: &GitRepo, patch: &str) -> (GitCommandOutput, Vec<String>) {
        GitRepo::replay_patch_at(
            &repo.root,
            &repo.head_sha().unwrap(),
            ReplayPatch::Text(patch),
            &GitRepo::patch_touched_paths_from_text(patch),
        )
        .unwrap()
    }

    fn stats_tuples(stats: &[ImplementationFileLineStats]) -> Vec<(&str, u32, u32, u32)> {
        stats
            .iter()
            .map(|stats| {
                (
                    stats.path.as_str(),
                    stats.deleted,
                    stats.added,
                    stats.modified,
                )
            })
            .collect()
    }

    #[test]
    fn refactor_patch_roundtrip() -> Result<()> {
        let (_temp, repo) = temp_git_repo();
        let root = &repo.root;
        let baseline = root
            .parent()
            .unwrap()
            .join(format!("{}.patch", uuid::Uuid::new_v4()));
        fs::write(root.join("README.md"), "accepted\n")?;
        let accepted = GitRepo::diff_binary_without_index_mutation(root)?;
        fs::write(&baseline, &accepted)?;
        assert!(GitRepo::refactor_delta(root, &baseline)?.is_empty());
        let (delta, stats) = GitRepo::refactor_capture(root, &baseline)?;
        assert!(delta.is_empty());
        assert_eq!(stats, Some(Vec::new()));
        fs::write(root.join("README.md"), "accepted\nadded\n")?;
        let (delta, stats) = GitRepo::refactor_capture(root, &baseline)?;
        assert!(delta.contains("+added"));
        assert_eq!(
            stats.expect("stats").as_slice(),
            &[ImplementationFileLineStats {
                path: "README.md".to_owned(),
                deleted: 0,
                added: 1,
                modified: 0,
            }]
        );
        fs::write(root.join("README.md"), "improved\n")?;
        let delta = GitRepo::refactor_delta(root, &baseline)?;
        assert!(delta.contains("-accepted") && delta.contains("+improved"));
        GitRepo::reset_worktree_to(root, "HEAD")?;
        let erased = GitRepo::refactor_delta(root, &baseline)?;
        fs::write(&baseline, erased)?;
        GitRepo::reverse_refactor(root, &baseline)?;
        assert_eq!(GitRepo::diff_binary(root)?, accepted);
        fs::remove_file(baseline)?;
        Ok(())
    }

    #[test]
    fn refactor_stats_compare_accepted_tree_and_index_for_all_change_kinds() -> Result<()> {
        let (_temp, repo) = temp_git_repo();
        let root = &repo.root;
        let baseline = root
            .parent()
            .unwrap()
            .join(format!("{}.patch", uuid::Uuid::new_v4()));
        fs::write(root.join("modify.txt"), "keep\nold-a\nold-b\n")?;
        fs::create_dir_all(root.join("dir"))?;
        fs::write(root.join("dir/caf\u{e9} name.txt"), "one\ntwo\n")?;
        fs::write(root.join("delete.txt"), "gone\nline\n")?;
        fs::write(
            root.join("old name.txt"),
            (0..10).map(|i| format!("line {i}\n")).collect::<String>(),
        )?;
        fs::write(root.join("pure-old.txt"), "same\ncontent\n")?;
        fs::write(root.join("empty.txt"), "")?;
        let accepted = GitRepo::diff_binary_without_index_mutation(root)?;
        fs::write(&baseline, &accepted)?;

        fs::write(root.join("modify.txt"), "keep\nold-a updated\n")?;
        fs::write(root.join("dir/caf\u{e9} name.txt"), "one\ntwo\nthree\n")?;
        fs::remove_file(root.join("delete.txt"))?;
        fs::write(root.join("added.txt"), "new one\nnew two\n")?;
        fs::write(root.join("empty-new.txt"), "")?;
        fs::write(root.join("empty.txt"), "filled\n")?;
        let mut renamed = (0..10).map(|i| format!("line {i}\n")).collect::<String>();
        renamed = renamed.replace("line 4", "changed line 4");
        fs::remove_file(root.join("old name.txt"))?;
        fs::write(root.join("new name.txt"), renamed)?;
        fs::rename(root.join("pure-old.txt"), root.join("pure-new.txt"))?;

        let (patch, stats) = GitRepo::refactor_capture(root, &baseline)?;
        assert!(patch.contains("rename from old name.txt"), "{patch}");
        assert!(patch.contains("rename to new name.txt"), "{patch}");
        assert!(patch.contains("rename from pure-old.txt"), "{patch}");
        let stats = stats.expect("stats");
        let paths = stats.iter().map(|s| s.path.as_str()).collect::<Vec<_>>();
        let mut sorted = paths.clone();
        sorted.sort();
        sorted.dedup();
        assert_eq!(paths, sorted, "stats follow sorted changed paths");
        let by_path = |path: &str| {
            stats
                .iter()
                .find(|stats| stats.path == path)
                .unwrap_or_else(|| panic!("missing stats for {path}: {stats:?}"))
        };
        let modify = by_path("modify.txt");
        assert_eq!((modify.deleted, modify.added, modify.modified), (1, 0, 1));
        let unicode = by_path("dir/caf\u{e9} name.txt");
        assert_eq!(
            (unicode.deleted, unicode.added, unicode.modified),
            (0, 1, 0)
        );
        let deleted = by_path("delete.txt");
        assert_eq!(
            (deleted.deleted, deleted.added, deleted.modified),
            (2, 0, 0)
        );
        let added = by_path("added.txt");
        assert_eq!((added.deleted, added.added, added.modified), (0, 2, 0));
        let empty = by_path("empty-new.txt");
        assert_eq!((empty.deleted, empty.added, empty.modified), (0, 0, 0));
        let filled = by_path("empty.txt");
        assert_eq!((filled.deleted, filled.added, filled.modified), (0, 1, 0));
        let old = by_path("old name.txt");
        assert_eq!((old.deleted, old.added, old.modified), (0, 0, 0));
        let new = by_path("new name.txt");
        assert_eq!((new.deleted, new.added, new.modified), (0, 0, 1));
        let pure_old = by_path("pure-old.txt");
        assert_eq!(
            (pure_old.deleted, pure_old.added, pure_old.modified),
            (0, 0, 0)
        );
        let pure_new = by_path("pure-new.txt");
        assert_eq!(
            (pure_new.deleted, pure_new.added, pure_new.modified),
            (0, 0, 0)
        );
        fs::remove_file(baseline)?;
        Ok(())
    }

    #[test]
    fn refactor_stats_omit_uncountable_entries_without_fabricated_zeros() -> Result<()> {
        let (_temp, repo) = temp_git_repo();
        let root = &repo.root;
        let baseline = root
            .parent()
            .unwrap()
            .join(format!("{}.patch", uuid::Uuid::new_v4()));
        fs::write(root.join("text.txt"), "accepted\n")?;
        fs::write(root.join("binary.dat"), [0_u8, 1, 2])?;
        fs::write(root.join("invalid.txt"), [0xff_u8, 0xfe])?;
        let accepted = GitRepo::diff_binary_without_index_mutation(root)?;
        fs::write(&baseline, &accepted)?;

        fs::write(root.join("text.txt"), "accepted\nrefactored\n")?;
        fs::write(root.join("binary.dat"), [0_u8, 1, 2, 3])?;
        fs::write(root.join("invalid.txt"), [0xff_u8, 0xfe, 0xfd])?;
        let prepared = GitRepo::prepare_refactor_index(root, &baseline)?;
        for (old, new) in [("missing", "text.txt"), ("text.txt", "missing")] {
            assert!(refactor_line_stats(root, &prepared, Some(old), Some(new)).is_none());
        }
        let (patch, stats) = GitRepo::refactor_capture(root, &baseline)?;
        assert!(patch.contains("binary.dat"));
        assert!(patch.contains("invalid.txt"));
        let stats = stats.expect("partial stats remain available");
        assert_eq!(
            stats_tuples(&stats),
            vec![("text.txt", 0, 1, 0)],
            "binary and invalid UTF-8 entries are omitted"
        );

        fs::write(root.join("text.txt"), "accepted\n")?;
        let (patch, stats) = GitRepo::refactor_capture(root, &baseline)?;
        assert!(patch.contains("binary.dat") && patch.contains("invalid.txt"));
        assert_eq!(stats, Some(Vec::new()), "no fabricated zero counts");
        fs::remove_file(baseline)?;
        Ok(())
    }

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
        assert!(
            patch.contains("100644") && patch.contains("100755"),
            "{patch}"
        );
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
    fn replay_reconstructs_modify_delete_and_preserves_patch_rename() {
        let (_temp, repo) = temp_git_repo();
        let root = &repo.root;
        fs::write(root.join("old file"), "keep this\n").unwrap();
        test_support::commit_all(root, "add rename source");
        fs::rename(root.join("old file"), root.join("new file")).unwrap();
        fs::write(root.join("README.md"), "modified\n").unwrap();
        let patch = GitRepo::diff_binary(root).unwrap();
        assert!(patch.contains("rename from old file"));
        GitRepo::reset_worktree_to(root, "HEAD").unwrap();
        fs::remove_file(root.join("README.md")).unwrap();
        test_support::commit_all(root, "delete");
        let (apply, conflicts) = replay(&repo, &patch);
        assert!(!apply.success);
        if !test_support::supports_direct_tree_merge(root) {
            assert!(apply.stderr.contains("Git 2.45"), "{apply:?}");
            assert!(conflicts.is_empty());
            repo.ensure_clean().unwrap();
            return;
        }
        assert_eq!(conflicts, ["README.md"], "{apply:?}");
        assert_eq!(
            fs::read_to_string(root.join("README.md")).unwrap(),
            "modified\n"
        );
        assert!(!root.join("old file").exists());
        assert_eq!(
            fs::read_to_string(root.join("new file")).unwrap(),
            "keep this\n"
        );
        let entries = run_git_at(root, ["ls-files", "-u"]).unwrap();
        assert!(entries.contains(" 1\tREADME.md"));
        assert!(entries.contains(" 3\tREADME.md"));
        assert!(!entries.contains(" 2\tREADME.md"));
    }

    #[test]
    fn replay_rejects_truncation_after_a_complete_hunk() {
        let (_temp, repo) = temp_git_repo();
        let root = &repo.root;
        let padding = "unchanged\n".repeat(16);
        let original = format!("first\n{padding}last\n");
        fs::write(root.join("two"), &original).unwrap();
        test_support::commit_all(root, "seed two hunks");
        fs::remove_file(root.join("README.md")).unwrap();
        fs::write(root.join("two"), format!("one\n{padding}two\n")).unwrap();
        let patch = GitRepo::diff_binary(root).unwrap();
        let (truncated, _) = patch.rsplit_once("\n@@ -").unwrap();
        assert!(truncated.contains("+one") && !truncated.contains("+two"));
        GitRepo::reset_worktree_to(root, "HEAD").unwrap();
        fs::remove_file(root.join("README.md")).unwrap();
        test_support::commit_all(root, "already deleted");

        let (apply, conflicts) = replay(&repo, &format!("{truncated}\n"));
        assert!(!apply.success && conflicts.is_empty(), "{apply:?}");
        assert!(apply.stderr.contains("postimage"), "{apply:?}");
        assert_eq!(fs::read_to_string(root.join("two")).unwrap(), original);
        repo.ensure_clean().unwrap();
    }

    #[test]
    fn replay_preserves_untouched_sibling_of_renamed_file() {
        let (_temp, repo) = temp_git_repo();
        let root = &repo.root;
        if !test_support::supports_direct_tree_merge(root) {
            return;
        }
        fs::create_dir(root.join("src")).unwrap();
        fs::write(root.join("src/x"), "moving\n").unwrap();
        fs::write(root.join("src/y"), "unrelated\n").unwrap();
        fs::write(root.join("README.md"), "-- Previous\n").unwrap();
        test_support::commit_all(root, "seed siblings");
        fs::create_dir(root.join("lib")).unwrap();
        fs::rename(root.join("src/x"), root.join("lib/x")).unwrap();
        fs::write(root.join("README.md"), "++ Next\n").unwrap();
        let patch = GitRepo::diff_binary(root).unwrap();
        assert!(patch.contains("rename from src/x"));
        assert!(patch.contains("--- Previous\n+++ Next"));
        assert_eq!(
            GitRepo::patch_touched_paths_from_text(&patch),
            BTreeSet::from(["README.md".into(), "src/x".into(), "lib/x".into()])
        );
        GitRepo::reset_worktree_to(root, "HEAD").unwrap();
        fs::remove_file(root.join("README.md")).unwrap();
        test_support::commit_all(root, "delete on target");
        let (apply, conflicts) = replay(&repo, &patch);
        assert_eq!(conflicts, ["README.md"], "{apply:?}");
        assert_eq!(
            fs::read_to_string(root.join("src/y")).unwrap(),
            "unrelated\n"
        );
        assert!(!root.join("lib/y").exists());
        assert!(!root.join("src/x").exists());
        assert_eq!(fs::read_to_string(root.join("lib/x")).unwrap(), "moving\n");
    }

    #[test]
    fn replay_rolls_back_partial_checkout_when_required_smudge_fails() {
        let (_temp, repo) = temp_git_repo();
        let root = &repo.root;
        if !test_support::supports_direct_tree_merge(root) {
            return;
        }
        fs::write(root.join("before"), "original\n").unwrap();
        fs::write(root.join("z-broken"), "original last\n").unwrap();
        test_support::commit_all(root, "seed checkout");
        fs::remove_file(root.join("README.md")).unwrap();
        fs::write(root.join("added"), "new\n").unwrap();
        fs::write(root.join("before"), "modified\n").unwrap();
        fs::write(root.join("z-broken"), "modified last\n").unwrap();
        let patch = GitRepo::diff_binary(root).unwrap();
        GitRepo::reset_worktree_to(root, "HEAD").unwrap();
        fs::remove_file(root.join("README.md")).unwrap();
        test_support::commit_all(root, "already deleted");
        fs::create_dir_all(root.join(".git/info")).unwrap();
        fs::write(root.join(".git/info/attributes"), "z-broken filter=fail\n").unwrap();
        for (key, value) in [
            ("filter.fail.clean", "cat"),
            ("filter.fail.smudge", "echo ran > .git/smudge-ran; exit 1"),
            ("filter.fail.required", "true"),
        ] {
            run_git_status_at(root, ["config", key, value]).unwrap();
        }

        let (apply, conflicts) = replay(&repo, &patch);
        assert!(!apply.success && conflicts.is_empty(), "{apply:?}");
        assert!(
            apply.stderr.contains("checking out reconstructed merge"),
            "{apply:?}"
        );
        assert!(root.join(".git/smudge-ran").exists());
        assert!(!root.join("added").exists());
        assert_eq!(
            fs::read_to_string(root.join("before")).unwrap(),
            "original\n"
        );
        assert_eq!(
            fs::read_to_string(root.join("z-broken")).unwrap(),
            "original last\n"
        );
        repo.ensure_clean().unwrap();
    }

    #[test]
    fn replay_already_deleted_path_merges_cleanly_with_other_edits() {
        let (_temp, repo) = temp_git_repo();
        let root = &repo.root;
        if !test_support::supports_direct_tree_merge(root) {
            return;
        }
        fs::remove_file(root.join("README.md")).unwrap();
        fs::write(root.join("added"), "addition\n").unwrap();
        let patch = GitRepo::diff_binary(root).unwrap();
        GitRepo::reset_worktree_to(root, "HEAD").unwrap();
        fs::remove_file(root.join("README.md")).unwrap();
        fs::write(root.join("target"), "unrelated\n").unwrap();
        test_support::commit_all(root, "already deleted");
        let (apply, conflicts) = replay(&repo, &patch);
        assert!(apply.success && conflicts.is_empty(), "{apply:?}");
        assert!(apply.stderr.contains("merge-tree"));
        assert_eq!(GitRepo::changed_files(root).unwrap(), ["added"]);
        assert_eq!(
            fs::read_to_string(root.join("added")).unwrap(),
            "addition\n"
        );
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
    fn replay_refuses_target_rename_outside_scope_and_ignored_collisions() {
        let (_temp, repo) = temp_git_repo();
        let root = &repo.root;
        if !test_support::supports_direct_tree_merge(root) {
            return;
        }
        fs::write(root.join("README.md"), "change\n").unwrap();
        fs::write(root.join("added"), "task\n").unwrap();
        let patch = GitRepo::diff_binary(root).unwrap();
        GitRepo::reset_worktree_to(root, "HEAD").unwrap();
        fs::rename(root.join("README.md"), root.join("outside")).unwrap();
        test_support::commit_all(root, "rename on target");
        let (apply, conflicts) = replay(&repo, &patch);
        assert!(!apply.success && conflicts.is_empty(), "{apply:?}");
        assert!(
            apply.stderr.contains("outside original patch scope"),
            "{apply:?}"
        );
        repo.ensure_clean().unwrap();

        fs::remove_file(root.join("outside")).unwrap();
        test_support::commit_all(root, "delete on target");
        fs::create_dir_all(root.join(".git/info")).unwrap();
        fs::write(root.join(".git/info/exclude"), "added\n").unwrap();
        fs::write(root.join("added"), "ignored\n").unwrap();
        let (apply, conflicts) = replay(&repo, &patch);
        assert!(!apply.success && conflicts.is_empty(), "{apply:?}");
        assert!(apply.stderr.contains("cannot safely add"), "{apply:?}");
        assert_eq!(fs::read_to_string(root.join("added")).unwrap(), "ignored\n");
        repo.ensure_clean().unwrap();
    }

    #[test]
    fn replay_refuses_unsafe_incomplete_and_dirty_reconstruction() {
        let (_temp, repo) = temp_git_repo();
        let root = &repo.root;
        let original = repo.head_sha().unwrap();
        fs::write(root.join("README.md"), "change\n").unwrap();
        let patch = GitRepo::diff_binary(root).unwrap();
        fs::remove_file(root.join("README.md")).unwrap();
        test_support::commit_all(root, "deleted");
        let oid = patch
            .split_once("index ")
            .unwrap()
            .1
            .split_once("..")
            .unwrap()
            .0;
        for invalid in [
            patch.replace(oid, &"f".repeat(40)),
            patch.replace("README.md", "../outside"),
            patch.replace("README.md", ".forgra/private"),
            patch.replace("@@", "@bad@"),
            format!("{patch}diff --git a/missing b/missing\n"),
        ] {
            let (apply, conflicts) = replay(&repo, &invalid);
            assert!(!apply.success && conflicts.is_empty(), "{apply:?}");
            assert!(apply.stderr.contains("reconstruction failed"), "{apply:?}");
            repo.ensure_clean().unwrap();
        }

        let (apply, conflicts) = GitRepo::replay_patch_at(
            root,
            &original,
            ReplayPatch::Text(&patch),
            &GitRepo::patch_touched_paths_from_text(&patch),
        )
        .unwrap();
        assert!(conflicts.is_empty() && apply.stderr.contains("HEAD changed"));
        fs::write(root.join("local"), "keep\n").unwrap();
        let (apply, conflicts) = replay(&repo, &patch);
        assert!(conflicts.is_empty() && apply.stderr.contains("not clean"));
        assert_eq!(fs::read_to_string(root.join("local")).unwrap(), "keep\n");
        assert!(!root.join("README.md").exists());
    }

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

    #[test]
    fn patch_touched_paths_parse_unquoted_spaces_and_b_prefix_text() {
        let paths = GitRepo::patch_touched_paths_from_text(
            "diff --git a/dir/a b/file name.txt b/dir/a b/file name.txt\n\
             --- a/dir/a b/file name.txt\n\
             +++ b/dir/a b/file name.txt\n",
        );
        assert_eq!(paths, BTreeSet::from(["dir/a b/file name.txt".to_owned()]));
    }

    #[test]
    fn patch_touched_paths_include_rename_and_copy_old_and_new_paths() {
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

    #[test]
    fn patch_capture_includes_untracked_nonignored_files() {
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

        assert!(patch.contains("README.md"));
        assert!(patch.contains("new.txt"));
        assert!(!patch.contains("ignored.dat"));
        assert_eq!(after_status, before_status);
        assert_eq!(after_index, before_index);
        assert!(after_status.contains(" M README.md"));
        assert!(after_status.contains("?? new.txt"));
    }

    #[test]
    fn untracked_path_capture_budget_accepts_limit_and_rejects_one_above() {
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
}
