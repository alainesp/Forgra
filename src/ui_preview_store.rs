//! Durable storage, isolated before/after worktree preparation, image
//! ingestion, cache lookup, and bounded retention for UI previews under
//! `.forgra/ui-previews/<id>/`. All operations here touch disk and must run
//! on background workers, never on the TUI UI thread.
use std::collections::BTreeSet;
use std::fs;

use anyhow::{Context, Result, bail, ensure};
use camino::{Utf8Path, Utf8PathBuf};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::artifacts::{ArtifactStore, write_atomic_bytes_noclobber, write_json};
use crate::git::GitRepo;
use crate::hashing::sha256_hex;
use crate::path_containment::ContainmentRoots;
use crate::ui_preview_types::{
    UiCaptureKind, UiChangeItem, UiChangeSource, UiChangesPreviewResult, valid_relative_path,
};
use crate::workflows::types::HarnessKind;

pub const UI_PREVIEW_TIMEOUT_SECS: u64 = 60 * 60;
pub const UI_PREVIEW_MAX_RETAINED: usize = 20;
const EMPTY_TREE: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";
const DIFF_TEXT_LIMIT: usize = 192 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum UiPreviewSourceSpec {
    CurrentChanges {
        repo_root: Utf8PathBuf,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        custom_instructions: Option<String>,
    },
    BaseBranch {
        repo_root: Utf8PathBuf,
        ref_name: String,
        merge_base: String,
    },
    Commit {
        repo_root: Utf8PathBuf,
        sha: String,
    },
    TaskStep {
        task_id: Uuid,
        step_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        execution_sequence: Option<u32>,
        title_hint: String,
    },
}

impl UiPreviewSourceSpec {
    pub fn canonical(&self) -> String {
        match self {
            Self::CurrentChanges {
                repo_root,
                custom_instructions,
            } => format!(
                "current:{}:{}",
                repo_root,
                custom_instructions.clone().unwrap_or_default()
            ),
            Self::BaseBranch {
                repo_root,
                ref_name,
                merge_base,
            } => format!("base:{repo_root}:{ref_name}:{merge_base}"),
            Self::Commit { repo_root, sha } => format!("commit:{repo_root}:{sha}"),
            Self::TaskStep {
                task_id,
                step_id,
                execution_sequence,
                ..
            } => format!(
                "task:{task_id}:{step_id}:{}",
                execution_sequence.map_or_else(String::new, |n| n.to_string())
            ),
        }
    }

    pub fn target_label(&self) -> String {
        match self {
            Self::CurrentChanges { .. } => "Current".into(),
            Self::BaseBranch { ref_name, .. } => short_ref(ref_name),
            Self::Commit { sha, .. } => sha.chars().take(7).collect(),
            Self::TaskStep { title_hint, .. } if !title_hint.trim().is_empty() => {
                title_hint.clone()
            }
            Self::TaskStep { task_id, .. } => {
                format!(
                    "Task {}",
                    task_id.to_string().chars().take(8).collect::<String>()
                )
            }
        }
    }
}

fn short_ref(ref_name: &str) -> String {
    if let Some(short) = ref_name.strip_prefix("refs/heads/") {
        return short.to_owned();
    }
    if let Some(short) = ref_name.strip_prefix("refs/remotes/") {
        return short
            .split_once('/')
            .map_or(short.to_owned(), |(_, rest)| rest.to_owned());
    }
    ref_name.to_owned()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UiPreviewImageAsset {
    pub filename: String,
    pub digest: String,
    pub extension: String,
    pub width: u32,
    pub height: u32,
    pub size: u64,
    pub previewable: bool,
    pub capture_kind: UiCaptureKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    pub original_relative_path: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum UiPreviewImageSlot {
    Available(UiPreviewImageAsset),
    Unavailable {
        reason: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        capture_kind: Option<UiCaptureKind>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        note: Option<String>,
    },
    NotApplicable,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UiPreviewChangeRecord {
    pub title: String,
    pub description: String,
    pub sources: Vec<UiChangeSource>,
    pub before: UiPreviewImageSlot,
    pub after: UiPreviewImageSlot,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UiPreviewUsageSummary {
    pub harness: HarnessKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requested_model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirmed_model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requested_effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirmed_effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cached_input_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_usd: Option<f64>,
    pub elapsed_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UiPreviewRecord {
    pub version: u32,
    pub id: Uuid,
    pub created_at: OffsetDateTime,
    pub cache_key: String,
    pub source: UiPreviewSourceSpec,
    pub title: String,
    pub target_label: String,
    pub changed_files: Vec<String>,
    pub summary: String,
    pub changes: Vec<UiPreviewChangeRecord>,
    pub usage: UiPreviewUsageSummary,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
    /// Diff digest of the previewed change (empty on legacy records).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub diff_digest: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub prompt_hash: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub role_fingerprint: String,
}

pub fn preview_record_path(base: &Utf8Path, preview_id: Uuid) -> Utf8PathBuf {
    crate::artifacts::ui_preview_dir(base, preview_id).join("preview.json")
}

pub fn preview_images_dir(base: &Utf8Path, preview_id: Uuid) -> Utf8PathBuf {
    crate::artifacts::ui_preview_dir(base, preview_id).join("images")
}

fn validate_preview_record(record: &UiPreviewRecord) -> Result<()> {
    ensure!(
        record.version == 1,
        "Unsupported UI preview version {}",
        record.version
    );
    for change in &record.changes {
        for source in &change.sources {
            ensure!(
                valid_relative_path(&source.path)
                    && source.start_line >= 1
                    && source.end_line.is_none_or(|end| end >= source.start_line),
                "Invalid UI preview source reference {:?}",
                source.path
            );
        }
        for slot in [&change.before, &change.after] {
            if let UiPreviewImageSlot::Available(asset) = slot {
                ensure!(
                    asset.digest.len() == 64
                        && asset.digest.bytes().all(|b| b.is_ascii_hexdigit())
                        && asset.filename == format!("{}.{}", asset.digest, asset.extension)
                        && matches!(
                            asset.extension.as_str(),
                            "png" | "jpg" | "webp" | "gif" | "bmp"
                        ),
                    "Invalid UI preview image metadata {:?}",
                    asset.filename
                );
            }
        }
    }
    Ok(())
}

pub fn load_preview(base: &Utf8Path, preview_id: Uuid) -> Result<UiPreviewRecord> {
    let record: UiPreviewRecord =
        crate::artifacts::read_json(preview_record_path(base, preview_id))?;
    validate_preview_record(&record)?;
    ensure!(
        record.id == preview_id,
        "UI preview record ID {} does not match directory {}",
        record.id,
        preview_id
    );
    Ok(record)
}

pub fn save_preview(base: &Utf8Path, record: &UiPreviewRecord) -> Result<()> {
    let dir = crate::artifacts::ui_preview_dir(base, record.id);
    fs::create_dir_all(&dir)?;
    write_json(preview_record_path(base, record.id), record)
}

pub fn compute_cache_key(
    canonical_source: &str,
    digest: &str,
    prompt_hash: &str,
    role_fingerprint: &str,
) -> String {
    sha256_hex(
        format!("{canonical_source}\n{digest}\n{prompt_hash}\n{role_fingerprint}").as_bytes(),
    )
}

fn hash_parts(parts: &[&[u8]]) -> String {
    let mut hasher = Sha256::new();
    for part in parts {
        hasher.update(part);
        hasher.update(b"\n");
    }
    format!("{:x}", hasher.finalize())
}

fn git_text(dir: &Utf8Path, args: &[&str]) -> Result<String> {
    let output = crate::git::run_git_raw_with_env_at(
        dir,
        args,
        [("GIT_OPTIONAL_LOCKS", "0"), ("GIT_NO_LAZY_FETCH", "1")],
    )?;
    ensure!(
        output.success,
        "git {} failed: {}",
        args.join(" "),
        output.stderr.trim()
    );
    Ok(output.stdout.trim_end().to_owned())
}

pub fn repo_root_of(dir: &Utf8Path) -> Result<Utf8PathBuf> {
    let root = git_text(dir, &["rev-parse", "--show-toplevel"])?;
    Ok(Utf8PathBuf::from(root))
}

fn head_rev(dir: &Utf8Path) -> Option<String> {
    git_text(dir, &["rev-parse", "--verify", "HEAD"])
        .ok()
        .filter(|s| !s.is_empty())
}

fn unborn_head_files(dir: &Utf8Path) -> Result<Vec<(String, Vec<u8>)>> {
    let raw = git_stdout_bytes(
        dir,
        &["status", "--porcelain=v1", "-z", "--untracked-files=all"],
    )?;
    let roots = ContainmentRoots::from_existing_dirs([(dir, "repository")])?;
    let mut files = Vec::new();
    let mut parts = raw.split(|&b| b == 0).filter(|part| !part.is_empty());
    while let Some(entry) = parts.next() {
        let Some(status) = entry.get(..2) else {
            continue;
        };
        if matches!(status[0], b'R' | b'C') {
            let _ = parts.next();
        }
        let Some(path_bytes) = entry.get(3..) else {
            continue;
        };
        let Ok(path) = std::str::from_utf8(path_bytes) else {
            continue;
        };
        if !valid_relative_path(path) || path == ".forgra" || path.starts_with(".forgra/") {
            continue;
        }
        let Ok(resolved) =
            roots.resolve_existing_relative_file(dir, Utf8Path::new(path), "working tree file")
        else {
            continue;
        };
        let bytes = fs::read(&resolved)?;
        files.push((path.to_owned(), bytes));
    }
    files.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(files)
}

fn working_patch(dir: &Utf8Path) -> Result<Vec<u8>> {
    if head_rev(dir).is_none() {
        return Ok(Vec::new());
    }
    GitRepo::diff_binary_without_index_mutation(dir)
}

fn git_stdout_bytes(dir: &Utf8Path, args: &[&str]) -> Result<Vec<u8>> {
    let mut command = std::process::Command::new("git");
    crate::repo_temp::apply_repo_temp_env_std(
        &mut command,
        Some(dir),
        crate::repo_temp::RepoTempMode::ExistingForgraOnly,
    );
    #[cfg(test)]
    command.env(
        "GIT_CEILING_DIRECTORIES",
        crate::test_support::git_ceiling_directories_value(),
    );
    let output = command
        .args(args)
        .current_dir(dir.as_std_path())
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_NO_LAZY_FETCH", "1")
        .output()
        .with_context(|| format!("running git {}", args.join(" ")))?;
    ensure!(
        output.status.success(),
        "git {} failed: {}",
        args.join(" "),
        String::from_utf8_lossy(&output.stderr).trim()
    );
    Ok(output.stdout)
}

fn git_diff_no_index(before_dir: &Utf8Path, after_dir: &Utf8Path) -> Result<Vec<u8>> {
    let mut command = std::process::Command::new("git");
    crate::repo_temp::apply_repo_temp_env_std(
        &mut command,
        Some(after_dir),
        crate::repo_temp::RepoTempMode::ExistingForgraOnly,
    );
    #[cfg(test)]
    command.env(
        "GIT_CEILING_DIRECTORIES",
        crate::test_support::git_ceiling_directories_value(),
    );
    let output = command
        .args([
            "diff",
            "--no-index",
            "--no-ext-diff",
            before_dir.as_str(),
            after_dir.as_str(),
        ])
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_NO_LAZY_FETCH", "1")
        .output()
        .context("running git diff --no-index")?;
    // `git diff --no-index` exits with 0 (identical) or 1 (differences found).
    ensure!(
        matches!(output.status.code(), Some(0 | 1)),
        "git diff --no-index failed: {}",
        String::from_utf8_lossy(&output.stderr).trim()
    );
    Ok(output.stdout)
}

#[derive(Debug, Clone)]
pub struct SourceDigest {
    pub digest: String,
    pub repo_root: Utf8PathBuf,
}

enum TaskPreviewInput {
    LiveWorktree {
        repo_root: Utf8PathBuf,
        head: String,
        patch: Vec<u8>,
    },
    SavedPatch {
        repo_root: Utf8PathBuf,
        base_rev: Option<String>,
        patch: Vec<u8>,
    },
    DeliveredCommit {
        repo_root: Utf8PathBuf,
        before_rev: Option<String>,
        after_rev: String,
        diff: Vec<u8>,
    },
}

const NO_TASK_SOURCE: &str =
    "No worktree or saved patch is available to preview UI changes for this task";

fn non_empty_patch_bytes(path: &Utf8Path) -> Option<Vec<u8>> {
    if !path.is_file() {
        return None;
    }
    fs::read(path).ok().filter(|bytes| !bytes.is_empty())
}

fn execution_patch_bytes(
    store: &ArtifactStore,
    metadata: &crate::artifacts::TaskMetadata,
    step_id: &str,
    execution_sequence: Option<u32>,
) -> Option<Vec<u8>> {
    let roots = ContainmentRoots::from_existing_dirs([(store.root(), "task directory")]).ok()?;
    let read_exec = |execution_dir: &str| -> Option<Vec<u8>> {
        let rel = Utf8Path::new(execution_dir).join("patch.patch");
        let path = roots
            .resolve_existing_relative_file(store.root(), &rel, "execution patch")
            .ok()?;
        non_empty_patch_bytes(&path)
    };
    match execution_sequence {
        Some(seq) => {
            if let Some(exec) = metadata.execution(seq) {
                if exec.step_id == step_id
                    && let Some(bytes) = read_exec(&exec.execution_dir)
                {
                    return Some(bytes);
                }
                // Review steps do not emit their own patch; use the latest
                // preceding implementation/rework/refactor execution patch.
                if let Some(bytes) = metadata
                    .step_executions
                    .iter()
                    .rev()
                    .filter(|record| record.sequence < seq)
                    .find_map(|record| read_exec(&record.execution_dir))
                {
                    return Some(bytes);
                }
            }
        }
        None => {
            if let Ok(path) = store.patch_path_for_step(metadata, step_id)
                && let Some(bytes) = non_empty_patch_bytes(&path)
            {
                return Some(bytes);
            }
        }
    }
    if let Some(bytes) = non_empty_patch_bytes(&store.final_patch_path()) {
        return Some(bytes);
    }
    metadata
        .step_executions
        .iter()
        .rev()
        .find_map(|record| read_exec(&record.execution_dir))
}

fn resolve_task_input(
    base: &Utf8Path,
    task_id: Uuid,
    step_id: &str,
    execution_sequence: Option<u32>,
) -> Result<TaskPreviewInput> {
    let store = ArtifactStore::open(base, task_id)
        .with_context(|| format!("opening task {task_id} for UI preview"))?;
    let metadata = store.read_metadata()?;
    let repo_root = repo_root_of(&metadata.target)
        .with_context(|| "resolving the task target repository for UI preview")?;
    let repo = GitRepo::discover(&repo_root).ok().flatten();
    let mut candidates: Vec<Utf8PathBuf> = Vec::new();
    if let Some(step_wt) = metadata
        .step(step_id)
        .and_then(|step| step.worktree.clone())
        .filter(|path| path.exists())
    {
        candidates.push(step_wt);
    }
    for step in &metadata.steps {
        if let Some(wt) = &step.worktree
            && wt.exists()
            && !candidates.contains(wt)
        {
            candidates.push(wt.clone());
        }
    }
    let live_worktree = candidates.into_iter().find(|candidate| {
        repo.as_ref().is_some_and(|repo| {
            crate::task_runner::retained_worktree_owner(&metadata, repo, candidate).is_ok()
        })
    });

    let prefer_saved_execution = step_id == "refactor"
        || metadata
            .step(step_id)
            .is_some_and(|step| step.retry_state.rework.is_some())
        || (execution_sequence.is_some()
            && execution_sequence
                != metadata
                    .latest_step_execution(step_id)
                    .map(|exec| exec.sequence));

    if !prefer_saved_execution
        && let Some(live) = &live_worktree
        && let Some(head) = head_rev(live)
        && let Ok(patch) = GitRepo::diff_binary_without_index_mutation(live)
        && !patch.is_empty()
    {
        return Ok(TaskPreviewInput::LiveWorktree {
            repo_root,
            head,
            patch,
        });
    }

    let delivered_sha = metadata
        .git_commit
        .as_ref()
        .or_else(|| metadata.previous_deliveries.last().map(|d| &d.commit))
        .and_then(|commit| {
            git_text(
                &repo_root,
                &[
                    "rev-parse",
                    "--verify",
                    "--end-of-options",
                    &format!("{}^{{commit}}", commit.sha),
                ],
            )
            .ok()
        });

    if let Some(patch) = execution_patch_bytes(&store, &metadata, step_id, execution_sequence) {
        let base_rev = if let Some(sha) = &delivered_sha {
            git_text(&repo_root, &["rev-parse", "--verify", &format!("{sha}^1")]).ok()
        } else {
            Some(head_rev(&repo_root).context(NO_TASK_SOURCE)?)
        };
        return Ok(TaskPreviewInput::SavedPatch {
            repo_root,
            base_rev,
            patch,
        });
    }

    if let Some(live) = &live_worktree
        && let Some(head) = head_rev(live)
        && let Ok(patch) = GitRepo::diff_binary_without_index_mutation(live)
        && !patch.is_empty()
    {
        return Ok(TaskPreviewInput::LiveWorktree {
            repo_root,
            head,
            patch,
        });
    }

    if let Some(after_rev) = delivered_sha {
        let before_rev = git_text(
            &repo_root,
            &["rev-parse", "--verify", &format!("{after_rev}^1")],
        )
        .ok();
        let before_ref = before_rev.as_deref().unwrap_or(EMPTY_TREE);
        let diff = git_stdout_bytes(
            &repo_root,
            &[
                "diff",
                "--binary",
                "--no-ext-diff",
                before_ref,
                &after_rev,
                "--",
            ],
        )?;
        ensure!(!diff.is_empty(), "No task changes to preview");
        return Ok(TaskPreviewInput::DeliveredCommit {
            repo_root,
            before_rev,
            after_rev,
            diff,
        });
    }

    bail!("{NO_TASK_SOURCE}");
}

fn validate_base_branch_ref(ref_name: &str) -> Result<()> {
    ensure!(
        ref_name.starts_with("refs/heads/") || ref_name.starts_with("refs/remotes/"),
        "Select a local or cached remote branch"
    );
    Ok(())
}

fn ensure_forgra_excluded_for_repo(root: &Utf8Path) {
    if let Some(repo) = GitRepo::discover(root).ok().flatten() {
        let _ = repo.ensure_forgra_excluded();
    }
}

pub fn source_digest(base: &Utf8Path, source: &UiPreviewSourceSpec) -> Result<SourceDigest> {
    match source {
        UiPreviewSourceSpec::CurrentChanges { repo_root, .. } => {
            let root = repo_root_of(repo_root)?;
            ensure_forgra_excluded_for_repo(&root);
            if let Some(head) = head_rev(&root) {
                let patch = working_patch(&root)?;
                ensure!(!patch.is_empty(), "No current changes to preview");
                Ok(SourceDigest {
                    digest: hash_parts(&[head.as_bytes(), &patch]),
                    repo_root: root,
                })
            } else {
                let files = unborn_head_files(&root)?;
                ensure!(!files.is_empty(), "No current changes to preview");
                let mut hasher = Sha256::new();
                hasher.update(b"unborn\n");
                for (path, bytes) in &files {
                    hasher.update(path.as_bytes());
                    hasher.update(b"\0");
                    hasher.update(bytes);
                    hasher.update(b"\n");
                }
                Ok(SourceDigest {
                    digest: format!("{:x}", hasher.finalize()),
                    repo_root: root,
                })
            }
        }
        UiPreviewSourceSpec::BaseBranch {
            repo_root,
            ref_name,
            merge_base,
        } => {
            validate_base_branch_ref(ref_name)?;
            let root = repo_root_of(repo_root)?;
            ensure_forgra_excluded_for_repo(&root);
            let tip = git_text(&root, &["show-ref", "--verify", "--hash", ref_name])
                .context("Base branch unavailable. Choose another branch")?;
            let base_rev = if merge_base.trim().is_empty() {
                git_text(&root, &["merge-base", "HEAD", &tip])
                    .context("No merge base. Choose a branch sharing history with HEAD")?
            } else {
                merge_base.clone()
            };
            let committed = git_stdout_bytes(
                &root,
                &["diff", "--binary", "--no-ext-diff", &base_rev, "HEAD", "--"],
            )?;
            let working = working_patch(&root)?;
            ensure!(
                !committed.is_empty() || !working.is_empty(),
                "No changes to preview against {}",
                short_ref(ref_name)
            );
            Ok(SourceDigest {
                digest: hash_parts(&[base_rev.as_bytes(), &committed, &working]),
                repo_root: root,
            })
        }
        UiPreviewSourceSpec::Commit { repo_root, sha } => {
            let root = repo_root_of(repo_root)?;
            let full = git_text(
                &root,
                &[
                    "rev-parse",
                    "--verify",
                    "--end-of-options",
                    &format!("{sha}^{{commit}}"),
                ],
            )
            .context("Unknown or ambiguous commit")?;
            let parent = git_text(&root, &["rev-parse", "--verify", &format!("{full}^1")])
                .unwrap_or_else(|_| EMPTY_TREE.to_owned());
            let diff = git_stdout_bytes(
                &root,
                &["diff", "--binary", "--no-ext-diff", &parent, &full, "--"],
            )?;
            ensure!(
                !diff.is_empty(),
                "Commit {} has no changes to preview",
                &full[..full.len().min(12)]
            );
            Ok(SourceDigest {
                digest: hash_parts(&[parent.as_bytes(), full.as_bytes(), &diff]),
                repo_root: root,
            })
        }
        UiPreviewSourceSpec::TaskStep {
            task_id,
            step_id,
            execution_sequence,
            ..
        } => match resolve_task_input(base, *task_id, step_id, *execution_sequence)? {
            TaskPreviewInput::LiveWorktree {
                repo_root,
                head,
                patch,
            } => Ok(SourceDigest {
                digest: hash_parts(&[head.as_bytes(), &patch]),
                repo_root,
            }),
            TaskPreviewInput::SavedPatch {
                repo_root,
                base_rev,
                patch,
            } => Ok(SourceDigest {
                digest: hash_parts(&[base_rev.as_deref().unwrap_or(EMPTY_TREE).as_bytes(), &patch]),
                repo_root,
            }),
            TaskPreviewInput::DeliveredCommit {
                repo_root,
                before_rev,
                after_rev,
                diff,
            } => Ok(SourceDigest {
                digest: hash_parts(&[
                    before_rev.as_deref().unwrap_or(EMPTY_TREE).as_bytes(),
                    after_rev.as_bytes(),
                    &diff,
                ]),
                repo_root,
            }),
        },
    }
}

/// Explicit `(repo_root, base_rev, patch)` preview input used by the
/// workflow `git` step and queue PR delivery in place of a
/// [`UiPreviewSourceSpec`].
#[derive(Debug, Clone)]
pub struct TaskPatchPreviewInput {
    pub repo_root: Utf8PathBuf,
    pub base_rev: Option<String>,
    pub patch: Vec<u8>,
    pub target_label: String,
}

pub struct PreparedPreviewWorkspace {
    pub preview_id: Uuid,
    pub workspace_root: Utf8PathBuf,
    pub before_dir: Utf8PathBuf,
    pub after_dir: Utf8PathBuf,
    pub output_dir: Utf8PathBuf,
    pub repo_root: Utf8PathBuf,
    pub target_label: String,
    pub changed_files: Vec<String>,
    pub diff_text: String,
    cleaned: bool,
}

impl Drop for PreparedPreviewWorkspace {
    fn drop(&mut self) {
        if !self.cleaned {
            let _ = self.cleanup_inner();
        }
    }
}

impl PreparedPreviewWorkspace {
    pub fn cleanup(mut self) {
        let _ = self.cleanup_inner();
        self.cleaned = true;
    }

    fn cleanup_inner(&mut self) -> Result<()> {
        if self.cleaned {
            return Ok(());
        }
        self.cleaned = true;
        for dir in [&self.before_dir, &self.after_dir] {
            if dir.join(".git").exists() {
                let _ = git_text(
                    &self.repo_root,
                    &["worktree", "remove", "--force", dir.as_str()],
                );
            }
        }
        if self.workspace_root.exists() {
            fs::remove_dir_all(&self.workspace_root)?;
        }
        let _ = git_text(&self.repo_root, &["worktree", "prune"]);
        Ok(())
    }
}

fn add_worktree(repo_root: &Utf8Path, path: &Utf8Path, rev: Option<&str>) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    match rev {
        Some(rev) => {
            git_text(
                repo_root,
                &["worktree", "add", "--detach", path.as_str(), rev],
            )
            .with_context(|| format!("creating preview worktree at {path}"))?;
        }
        None => {
            fs::create_dir_all(path)?;
        }
    }
    Ok(())
}

fn apply_patch_bytes(after_dir: &Utf8Path, patch: &[u8]) -> Result<()> {
    if patch.is_empty() {
        return Ok(());
    }
    let output = GitRepo::apply_patch_three_way_stdin_at(after_dir, patch)?;
    ensure!(
        output.success,
        "applying preview changes into the isolated after worktree failed: {}",
        output.stderr.trim()
    );
    Ok(())
}

fn bounded_diff_text(bytes: Vec<u8>) -> String {
    let text = String::from_utf8_lossy(&bytes).into_owned();
    if text.len() <= DIFF_TEXT_LIMIT {
        return text;
    }
    let mut end = DIFF_TEXT_LIMIT;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    format!(
        "{}\n[… diff truncated at {} bytes …]",
        &text[..end],
        DIFF_TEXT_LIMIT
    )
}

/// Mark untracked files intent-to-add inside the disposable `after_dir` so
/// subsequent `git diff <base_rev> --` includes newly added files too, then
/// return changed file paths and bounded unified diff against `base_rev`.
fn disposable_after_diff_and_files(
    after_dir: &Utf8Path,
    base_rev: &str,
) -> Result<(String, Vec<String>)> {
    let _ = git_text(after_dir, &["add", "-N", "--", "."]);
    let names = git_text(
        after_dir,
        &["diff", "--name-only", "--no-ext-diff", base_rev, "--"],
    )?;
    let changed_files = names
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(str::to_owned)
        .collect();
    let diff = bounded_diff_text(git_stdout_bytes(
        after_dir,
        &["diff", "--no-ext-diff", base_rev, "--"],
    )?);
    Ok((diff, changed_files))
}

pub fn prepare_preview_workspace(
    base: &Utf8Path,
    preview_id: Uuid,
    source: &UiPreviewSourceSpec,
) -> Result<PreparedPreviewWorkspace> {
    let preview_dir = crate::artifacts::ui_preview_dir(base, preview_id);
    let workspace_root = preview_dir.join("workspace");
    if workspace_root.exists() {
        fs::remove_dir_all(&workspace_root)?;
    }
    fs::create_dir_all(&workspace_root)?;
    let before_dir = workspace_root.join("before");
    let after_dir = workspace_root.join("after");
    let output_dir = workspace_root.join("images");
    fs::create_dir_all(&output_dir)?;

    let (repo_root, diff_text, changed_files) = match source {
        UiPreviewSourceSpec::CurrentChanges { repo_root, .. } => {
            let root = repo_root_of(repo_root)?;
            ensure_forgra_excluded_for_repo(&root);
            if let Some(head) = head_rev(&root) {
                let patch = working_patch(&root)?;
                ensure!(!patch.is_empty(), "No current changes to preview");
                add_worktree(&root, &before_dir, Some(&head))?;
                add_worktree(&root, &after_dir, Some(&head))?;
                apply_patch_bytes(&after_dir, &patch)?;
                let (diff, files) = disposable_after_diff_and_files(&after_dir, "HEAD")?;
                (root, diff, files)
            } else {
                let files = unborn_head_files(&root)?;
                ensure!(!files.is_empty(), "No current changes to preview");
                add_worktree(&root, &before_dir, None)?;
                add_worktree(&root, &after_dir, None)?;
                let mut changed = Vec::with_capacity(files.len());
                for (rel, bytes) in files {
                    let dest = after_dir.join(&rel);
                    if let Some(parent) = dest.parent() {
                        fs::create_dir_all(parent)?;
                    }
                    fs::write(&dest, bytes)?;
                    changed.push(rel);
                }
                let diff = bounded_diff_text(git_diff_no_index(&before_dir, &after_dir)?);
                (root, diff, changed)
            }
        }
        UiPreviewSourceSpec::BaseBranch {
            repo_root,
            ref_name,
            merge_base,
        } => {
            validate_base_branch_ref(ref_name)?;
            let root = repo_root_of(repo_root)?;
            ensure_forgra_excluded_for_repo(&root);
            let tip = git_text(&root, &["show-ref", "--verify", "--hash", ref_name])
                .context("Base branch unavailable. Choose another branch")?;
            let base_rev = if merge_base.trim().is_empty() {
                git_text(&root, &["merge-base", "HEAD", &tip])
                    .context("No merge base. Choose a branch sharing history with HEAD")?
            } else {
                merge_base.clone()
            };
            let committed = git_stdout_bytes(
                &root,
                &["diff", "--binary", "--no-ext-diff", &base_rev, "HEAD", "--"],
            )?;
            let working = working_patch(&root)?;
            ensure!(
                !committed.is_empty() || !working.is_empty(),
                "No changes to preview against {}",
                short_ref(ref_name)
            );
            add_worktree(&root, &before_dir, Some(&base_rev))?;
            add_worktree(&root, &after_dir, Some("HEAD"))?;
            apply_patch_bytes(&after_dir, &working)?;
            let (diff, files) = disposable_after_diff_and_files(&after_dir, &base_rev)?;
            (root, diff, files)
        }
        UiPreviewSourceSpec::Commit { repo_root, sha } => {
            let root = repo_root_of(repo_root)?;
            ensure_forgra_excluded_for_repo(&root);
            let full = git_text(
                &root,
                &[
                    "rev-parse",
                    "--verify",
                    "--end-of-options",
                    &format!("{sha}^{{commit}}"),
                ],
            )
            .context("Unknown or ambiguous commit")?;
            let parent = git_text(&root, &["rev-parse", "--verify", &format!("{full}^1")]).ok();
            let before_rev = parent.as_deref().unwrap_or(EMPTY_TREE);
            let diff = bounded_diff_text(git_stdout_bytes(
                &root,
                &["diff", "--no-ext-diff", before_rev, &full, "--"],
            )?);
            let names = git_text(
                &root,
                &[
                    "diff",
                    "--name-only",
                    "--no-ext-diff",
                    before_rev,
                    &full,
                    "--",
                ],
            )?;
            add_worktree(&root, &before_dir, parent.as_deref())?;
            add_worktree(&root, &after_dir, Some(&full))?;
            (
                root,
                diff,
                names
                    .lines()
                    .filter(|l| !l.trim().is_empty())
                    .map(str::to_owned)
                    .collect(),
            )
        }
        UiPreviewSourceSpec::TaskStep {
            task_id,
            step_id,
            execution_sequence,
            ..
        } => match resolve_task_input(base, *task_id, step_id, *execution_sequence)? {
            TaskPreviewInput::LiveWorktree {
                repo_root,
                head,
                patch,
            } => {
                ensure_forgra_excluded_for_repo(&repo_root);
                add_worktree(&repo_root, &before_dir, Some(&head))?;
                add_worktree(&repo_root, &after_dir, Some(&head))?;
                apply_patch_bytes(&after_dir, &patch)?;
                let (diff, files) = disposable_after_diff_and_files(&after_dir, "HEAD")?;
                (repo_root, diff, files)
            }
            TaskPreviewInput::SavedPatch {
                repo_root,
                base_rev,
                patch,
            } => {
                ensure_forgra_excluded_for_repo(&repo_root);
                let (diff, files) = apply_saved_patch_to_preview_worktrees(
                    &repo_root,
                    &before_dir,
                    &after_dir,
                    base_rev.as_deref(),
                    &patch,
                )?;
                (repo_root, diff, files)
            }
            TaskPreviewInput::DeliveredCommit {
                repo_root,
                before_rev,
                after_rev,
                ..
            } => {
                ensure_forgra_excluded_for_repo(&repo_root);
                let before_ref = before_rev.as_deref().unwrap_or(EMPTY_TREE);
                let diff = bounded_diff_text(git_stdout_bytes(
                    &repo_root,
                    &["diff", "--no-ext-diff", before_ref, &after_rev, "--"],
                )?);
                let names = git_text(
                    &repo_root,
                    &[
                        "diff",
                        "--name-only",
                        "--no-ext-diff",
                        before_ref,
                        &after_rev,
                        "--",
                    ],
                )?;
                add_worktree(&repo_root, &before_dir, before_rev.as_deref())?;
                add_worktree(&repo_root, &after_dir, Some(&after_rev))?;
                (
                    repo_root,
                    diff,
                    names
                        .lines()
                        .filter(|l| !l.trim().is_empty())
                        .map(str::to_owned)
                        .collect(),
                )
            }
        },
    };

    Ok(PreparedPreviewWorkspace {
        preview_id,
        workspace_root,
        before_dir,
        after_dir,
        output_dir,
        repo_root,
        target_label: source.target_label(),
        changed_files,
        diff_text,
        cleaned: false,
    })
}

fn apply_saved_patch_to_preview_worktrees(
    repo_root: &Utf8Path,
    before_dir: &Utf8Path,
    after_dir: &Utf8Path,
    base_rev: Option<&str>,
    patch: &[u8],
) -> Result<(String, Vec<String>)> {
    add_worktree(repo_root, before_dir, base_rev)?;
    add_worktree(repo_root, after_dir, base_rev)?;
    if base_rev.is_some() {
        apply_patch_bytes(after_dir, patch)?;
        disposable_after_diff_and_files(after_dir, "HEAD")
    } else {
        // Saved patch created against an empty root baseline.
        let output = std::process::Command::new("git")
            .args(["apply", "--unsafe-paths", "-"])
            .current_dir(after_dir.as_std_path())
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .and_then(|mut child| {
                use std::io::Write;
                if let Some(mut stdin) = child.stdin.take() {
                    stdin.write_all(patch)?;
                }
                child.wait_with_output()
            })
            .context("applying saved task patch onto empty baseline")?;
        ensure!(
            output.status.success(),
            "applying saved task patch failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
        let diff = bounded_diff_text(git_diff_no_index(before_dir, after_dir)?);
        let mut files = Vec::new();
        for line in String::from_utf8_lossy(patch).lines() {
            if let Some(path) = line.strip_prefix("+++ b/")
                && !path.is_empty()
            {
                files.push(path.to_owned());
            }
        }
        files.sort();
        files.dedup();
        Ok((diff, files))
    }
}

/// Diff digest for an explicit `(base_rev, patch)` pair, matching the
/// digest a saved-patch task preview computes for the same inputs.
pub fn diff_digest_for_patch(base_rev: Option<&str>, patch: &[u8]) -> String {
    hash_parts(&[base_rev.unwrap_or(EMPTY_TREE).as_bytes(), patch])
}

/// Cross-step cache lookup for the same task, keyed by
/// `(task_id, diff_digest, prompt_hash, role_fingerprint)` so a preview
/// produced for one step of a task (e.g. `implement` or `review`) is
/// reused by another step (`git`) or queue PR delivery when the final
/// diff, prompt, and role profile are identical. Never matches other
/// tasks, custom-instruction previews, or records missing prompt/role
/// fingerprints.
pub fn find_cached_task_preview_by_diff(
    base: &Utf8Path,
    task_id: Uuid,
    diff_digest: &str,
    prompt_hash: &str,
    role_fingerprint: &str,
) -> Option<UiPreviewRecord> {
    if diff_digest.is_empty() || prompt_hash.is_empty() || role_fingerprint.is_empty() {
        return None;
    }
    let root = crate::artifacts::ui_previews_root(base);
    if !root.exists() {
        return None;
    }
    let mut best: Option<UiPreviewRecord> = None;
    for entry in fs::read_dir(&root).ok()? {
        let Ok(entry) = entry else { continue };
        let Ok(id) = Uuid::parse_str(&entry.file_name().to_string_lossy()) else {
            continue;
        };
        let Ok(record) = load_preview(base, id) else {
            continue;
        };
        let same_task = matches!(
            &record.source,
            UiPreviewSourceSpec::TaskStep {
                task_id: record_task_id,
                ..
            } if *record_task_id == task_id
        );
        if !same_task {
            continue;
        }
        if record.diff_digest != diff_digest
            || record.prompt_hash != prompt_hash
            || record.role_fingerprint != role_fingerprint
        {
            continue;
        }
        if !preview_images_present(&preview_images_dir(base, record.id), &record) {
            continue;
        }
        if best
            .as_ref()
            .is_none_or(|current| record.created_at >= current.created_at)
        {
            best = Some(record);
        }
    }
    best
}

pub fn preview_images_present(images_dir: &Utf8Path, record: &UiPreviewRecord) -> bool {
    record.changes.iter().all(|change| {
        [&change.before, &change.after]
            .iter()
            .all(|slot| match slot {
                UiPreviewImageSlot::Available(asset) => images_dir.join(&asset.filename).is_file(),
                _ => true,
            })
    })
}

fn copy_validated_preview_images(
    record: &UiPreviewRecord,
    images_src_dir: &Utf8Path,
    images_dest_dir: &Utf8Path,
) -> Result<()> {
    validate_preview_record(record)?;
    fs::create_dir_all(images_dest_dir)?;
    for change in &record.changes {
        for slot in [&change.before, &change.after] {
            if let UiPreviewImageSlot::Available(asset) = slot {
                let src = images_src_dir.join(&asset.filename);
                ensure!(
                    src.is_file(),
                    "UI preview image {} is missing from {images_src_dir}",
                    asset.filename
                );
                let bytes =
                    fs::read(&src).with_context(|| format!("reading UI preview image {src}"))?;
                ensure!(
                    sha256_hex(&bytes) == asset.digest,
                    "UI preview image {} digest mismatch",
                    asset.filename
                );
                let dest = images_dest_dir.join(&asset.filename);
                match write_atomic_bytes_noclobber(&dest, &bytes)? {
                    true => {}
                    false => {
                        let existing = fs::read(&dest)
                            .with_context(|| format!("verifying existing image {dest}"))?;
                        ensure!(
                            sha256_hex(&existing) == asset.digest,
                            "existing UI preview image {} is corrupt",
                            asset.filename
                        );
                    }
                }
            }
        }
    }
    Ok(())
}

/// Save a task-owned snapshot of a preview (record + validated images)
/// under `dest_dir` (the task git execution's `ui-preview/` directory).
/// Queue PR delivery reads this snapshot first so the bounded
/// `.forgra/ui-previews/` retention can never evict images that a pending
/// PR still needs. Returns `dest_dir`.
pub fn save_task_ui_preview_snapshot(
    dest_dir: &Utf8Path,
    record: &UiPreviewRecord,
    images_src_dir: &Utf8Path,
) -> Result<Utf8PathBuf> {
    copy_validated_preview_images(record, images_src_dir, &dest_dir.join("images"))?;
    crate::artifacts::write_json(dest_dir.join("preview.json"), record)?;
    Ok(dest_dir.to_path_buf())
}

/// Load a task-owned UI preview snapshot written by
/// [`save_task_ui_preview_snapshot`]. Returns the record and its images
/// directory.
pub fn load_task_ui_preview_snapshot(
    dest_dir: &Utf8Path,
) -> Result<(UiPreviewRecord, Utf8PathBuf)> {
    let record: UiPreviewRecord = crate::artifacts::read_json(dest_dir.join("preview.json"))?;
    validate_preview_record(&record)?;
    Ok((record, dest_dir.join("images")))
}

/// Restore a task-owned UI preview snapshot back into `.forgra/ui-previews/<id>/`
/// so the UI Preview tab can display its images even after global LRU pruning
/// evicted the original cache entry.
pub fn restore_preview_from_snapshot(
    base: &Utf8Path,
    snapshot_dir: &Utf8Path,
) -> Result<UiPreviewRecord> {
    let (record, images_src) = load_task_ui_preview_snapshot(snapshot_dir)?;
    copy_validated_preview_images(&record, &images_src, &preview_images_dir(base, record.id))?;
    save_preview(base, &record)?;
    Ok(record)
}

/// Prepare isolated before/after worktrees for an explicit patch applied
/// on `base_rev` in `repo_root`. Used by the workflow `git` step (exact
/// `final.patch` against the worktree HEAD) and by queue PR delivery
/// (rehearsed patch against the target base) without mutating either
/// source worktree.
pub fn prepare_preview_workspace_for_patch(
    base: &Utf8Path,
    preview_id: Uuid,
    repo_root: &Utf8Path,
    base_rev: Option<&str>,
    patch: &[u8],
    target_label: &str,
) -> Result<PreparedPreviewWorkspace> {
    let root = repo_root_of(repo_root)?;
    ensure_forgra_excluded_for_repo(&root);
    ensure!(!patch.is_empty(), "No changes to preview");
    let preview_dir = crate::artifacts::ui_preview_dir(base, preview_id);
    let workspace_root = preview_dir.join("workspace");
    if workspace_root.exists() {
        fs::remove_dir_all(&workspace_root)?;
    }
    fs::create_dir_all(&workspace_root)?;
    let before_dir = workspace_root.join("before");
    let after_dir = workspace_root.join("after");
    let output_dir = workspace_root.join("images");
    fs::create_dir_all(&output_dir)?;
    let (diff_text, changed_files) =
        apply_saved_patch_to_preview_worktrees(&root, &before_dir, &after_dir, base_rev, patch)?;
    Ok(PreparedPreviewWorkspace {
        preview_id,
        workspace_root,
        before_dir,
        after_dir,
        output_dir,
        repo_root: root,
        target_label: target_label.to_owned(),
        changed_files,
        diff_text,
        cleaned: false,
    })
}

fn git_repo_for_worktree(worktree_dir: &Utf8Path) -> Option<Utf8PathBuf> {
    let dot_git = worktree_dir.join(".git");
    let text = fs::read_to_string(&dot_git).ok()?;
    let gitdir = text.trim().strip_prefix("gitdir:")?.trim();
    let gitdir_path = Utf8Path::new(gitdir);
    // `.git/worktrees/<name>` -> parent is `worktrees`, parent is `.git`, parent is repo root.
    let worktrees_dir = gitdir_path.parent()?;
    if worktrees_dir.file_name() != Some("worktrees") {
        return None;
    }
    let common_git_dir = worktrees_dir.parent()?;
    common_git_dir.parent().map(Utf8Path::to_owned)
}

/// Remove stale preview workspaces left by crashed runs on startup, pruning
/// any registered git worktree metadata and empty orphaned preview directories.
pub fn cleanup_stale_workspaces(base: &Utf8Path, active_ids: &BTreeSet<Uuid>) -> Result<()> {
    let root = crate::artifacts::ui_previews_root(base);
    if !root.exists() {
        return Ok(());
    }
    let mut repos_to_prune = BTreeSet::new();
    if let Ok(repo_root) = repo_root_of(base) {
        repos_to_prune.insert(repo_root);
    }
    for entry in fs::read_dir(&root)? {
        let entry = entry?;
        let Ok(id) = Uuid::parse_str(&entry.file_name().to_string_lossy()) else {
            continue;
        };
        if active_ids.contains(&id) {
            continue;
        }
        let preview_dir = crate::artifacts::ui_preview_dir(base, id);
        let workspace = preview_dir.join("workspace");
        if workspace.exists() {
            for sub in ["before", "after"] {
                let wt = workspace.join(sub);
                if let Some(repo) = git_repo_for_worktree(&wt) {
                    let _ = git_text(&repo, &["worktree", "remove", "--force", wt.as_str()]);
                    repos_to_prune.insert(repo);
                }
            }
            let _ = fs::remove_dir_all(&workspace);
            if !preview_record_path(base, id).exists() {
                let _ = fs::remove_dir_all(&preview_dir);
            }
        }
    }
    for repo in repos_to_prune {
        let _ = git_text(&repo, &["worktree", "prune"]);
    }
    Ok(())
}

fn ingest_one(
    base: &Utf8Path,
    preview_id: Uuid,
    output_dir: &Utf8Path,
    image: &crate::ui_preview_types::UiChangeImage,
) -> UiPreviewImageSlot {
    let unavailable = |reason: String| UiPreviewImageSlot::Unavailable {
        reason: truncate_reason(&reason),
        capture_kind: Some(image.capture_kind),
        note: image.note.clone(),
    };
    if !valid_relative_path(&image.path) {
        return unavailable("Invalid preview image path".into());
    }
    let resolved = output_dir.join(&image.path);
    let validated = match crate::tui::image_history::read_and_validate_image(output_dir, &resolved)
    {
        Ok(validated) => validated,
        Err(error) => return unavailable(format!("{error:#}")),
    };
    if !validated.preview {
        return unavailable("Image exceeds decoding limits".into());
    }
    let dest_dir = preview_images_dir(base, preview_id);
    if let Err(error) = fs::create_dir_all(&dest_dir) {
        return unavailable(format!("{error:#}"));
    }
    let dest = dest_dir.join(&validated.filename);
    match write_atomic_bytes_noclobber(&dest, &validated.bytes) {
        Ok(true) => {}
        Ok(false) => {
            // Already stored; verify the existing blob matches.
            match fs::read(&dest) {
                Ok(existing) if sha256_hex(&existing) == validated.digest => {}
                _ => return unavailable("Stored preview image is corrupt".into()),
            }
        }
        Err(error) => return unavailable(format!("{error:#}")),
    }
    UiPreviewImageSlot::Available(UiPreviewImageAsset {
        filename: validated.filename,
        digest: validated.digest,
        extension: validated.extension,
        width: validated.width,
        height: validated.height,
        size: validated.size,
        previewable: validated.preview,
        capture_kind: image.capture_kind,
        note: image.note.clone(),
        original_relative_path: image.path.clone(),
    })
}

fn truncate_reason(reason: &str) -> String {
    let one_line = reason.replace(['\n', '\r'], " ");
    if one_line.chars().count() <= 300 {
        one_line
    } else {
        one_line.chars().take(300).collect()
    }
}

pub fn ingest_images(
    base: &Utf8Path,
    preview_id: Uuid,
    output_dir: &Utf8Path,
    result: &UiChangesPreviewResult,
) -> Vec<UiPreviewChangeRecord> {
    result
        .changes
        .iter()
        .map(|item: &UiChangeItem| UiPreviewChangeRecord {
            title: item.title.clone(),
            description: item.description.clone(),
            sources: item.sources.clone(),
            before: match &item.before_image {
                Some(image) => ingest_one(base, preview_id, output_dir, image),
                None => UiPreviewImageSlot::NotApplicable,
            },
            after: match &item.after_image {
                Some(image) => ingest_one(base, preview_id, output_dir, image),
                None => UiPreviewImageSlot::NotApplicable,
            },
        })
        .collect()
}

pub fn find_cached_preview(base: &Utf8Path, cache_key: &str) -> Option<UiPreviewRecord> {
    let root = crate::artifacts::ui_previews_root(base);
    if !root.exists() {
        return None;
    }
    let mut best: Option<UiPreviewRecord> = None;
    for entry in fs::read_dir(&root).ok()? {
        let Ok(entry) = entry else {
            continue;
        };
        let Ok(id) = Uuid::parse_str(&entry.file_name().to_string_lossy()) else {
            continue;
        };
        let Ok(record) = load_preview(base, id) else {
            continue;
        };
        if record.cache_key != cache_key {
            continue;
        }
        let images_present = record.changes.iter().all(|change| {
            [&change.before, &change.after]
                .iter()
                .all(|slot| match slot {
                    UiPreviewImageSlot::Available(asset) => preview_images_dir(base, record.id)
                        .join(&asset.filename)
                        .is_file(),
                    _ => true,
                })
        });
        if !images_present {
            continue;
        }
        if best
            .as_ref()
            .is_none_or(|current| record.created_at >= current.created_at)
        {
            best = Some(record);
        }
    }
    best
}

pub fn prune_old_previews(
    base: &Utf8Path,
    keep_ids: &BTreeSet<Uuid>,
    max_retained: usize,
) -> Result<()> {
    let root = crate::artifacts::ui_previews_root(base);
    if !root.exists() {
        return Ok(());
    }
    let mut records: Vec<UiPreviewRecord> = Vec::new();
    for entry in fs::read_dir(&root)? {
        let entry = entry?;
        let Ok(id) = Uuid::parse_str(&entry.file_name().to_string_lossy()) else {
            continue;
        };
        if let Ok(record) = load_preview(base, id) {
            records.push(record);
        }
    }
    records.sort_by_key(|record| record.created_at);
    let mut remaining = records.len();
    for record in &records {
        if remaining <= max_retained {
            break;
        }
        if keep_ids.contains(&record.id) {
            continue;
        }
        let _ = fs::remove_dir_all(crate::artifacts::ui_preview_dir(base, record.id));
        remaining -= 1;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::temp_utf8_dir;
    use crate::ui_preview_types::{UiChangeImage, UiChangeItem, UiChangesPreviewResult};
    use std::io::Cursor;
    use std::process::Command;

    fn git(dir: &Utf8Path, args: &[&str]) {
        let output = Command::new("git")
            .args(args)
            .current_dir(dir.as_std_path())
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    fn init_repo() -> (crate::test_support::TestTempDir, Utf8PathBuf) {
        let (temp, root) = temp_utf8_dir();
        git(&root, &["init", "-q"]);
        git(&root, &["config", "user.email", "test@example.invalid"]);
        git(&root, &["config", "user.name", "Test"]);
        fs::write(root.join("file.txt"), "before\n").unwrap();
        git(&root, &["add", "."]);
        git(&root, &["commit", "-qm", "initial"]);
        (temp, root)
    }

    fn png_bytes() -> Vec<u8> {
        let image = image::RgbaImage::from_pixel(2, 2, image::Rgba([255, 0, 0, 255]));
        let mut bytes = Vec::new();
        image::DynamicImage::ImageRgba8(image)
            .write_to(&mut Cursor::new(&mut bytes), image::ImageFormat::Png)
            .unwrap();
        bytes
    }

    #[test]
    fn current_changes_prepare_isolated_snapshot_without_touching_index() {
        let (_temp, root) = init_repo();
        fs::write(root.join("file.txt"), "after\n").unwrap();
        fs::write(root.join("new.txt"), "untracked\n").unwrap();
        let index_before = fs::read(root.join(".git").join("index")).unwrap();
        let id = Uuid::new_v4();
        let source = UiPreviewSourceSpec::CurrentChanges {
            repo_root: root.clone(),
            custom_instructions: None,
        };
        let prepared = prepare_preview_workspace(&root, id, &source).unwrap();
        assert_eq!(
            fs::read_to_string(prepared.before_dir.join("file.txt")).unwrap(),
            "before\n"
        );
        assert_eq!(
            fs::read_to_string(prepared.after_dir.join("file.txt")).unwrap(),
            "after\n"
        );
        assert_eq!(
            fs::read_to_string(prepared.after_dir.join("new.txt")).unwrap(),
            "untracked\n"
        );
        assert!(prepared.changed_files.contains(&"file.txt".to_string()));
        assert!(prepared.changed_files.contains(&"new.txt".to_string()));
        assert!(
            prepared.diff_text.contains("untracked"),
            "new untracked file should appear in diff: {}",
            prepared.diff_text
        );
        assert!(prepared.output_dir.is_dir());
        prepared.cleanup();
        let index_after = fs::read(root.join(".git").join("index")).unwrap();
        assert_eq!(index_before, index_after, "real index must be untouched");
    }

    #[test]
    fn current_changes_handles_unborn_head() {
        let (_temp, root) = temp_utf8_dir();
        git(&root, &["init", "-q"]);
        fs::write(root.join("index.html"), "<h1>Hello</h1>\n").unwrap();
        let source = UiPreviewSourceSpec::CurrentChanges {
            repo_root: root.clone(),
            custom_instructions: None,
        };
        let digest = source_digest(&root, &source).unwrap();
        assert!(!digest.digest.is_empty());
        let prepared = prepare_preview_workspace(&root, Uuid::new_v4(), &source).unwrap();
        assert!(!prepared.before_dir.join("index.html").exists());
        assert_eq!(
            fs::read_to_string(prepared.after_dir.join("index.html")).unwrap(),
            "<h1>Hello</h1>\n"
        );
        assert_eq!(prepared.changed_files, vec!["index.html".to_owned()]);
        assert!(
            prepared.diff_text.contains("<h1>Hello</h1>"),
            "{}",
            prepared.diff_text
        );
        prepared.cleanup();
    }

    #[test]
    fn base_branch_combines_committed_and_working_changes_against_merge_base() {
        let (_temp, root) = init_repo();
        let base_branch = git_text(&root, &["symbolic-ref", "HEAD"]).unwrap();
        git(&root, &["checkout", "-qb", "feature"]);
        fs::write(root.join("file.txt"), "committed change\n").unwrap();
        git(&root, &["add", "file.txt"]);
        git(&root, &["commit", "-qm", "feature commit"]);
        fs::write(root.join("wip.txt"), "working change\n").unwrap();

        let source = UiPreviewSourceSpec::BaseBranch {
            repo_root: root.clone(),
            ref_name: base_branch,
            merge_base: String::new(),
        };
        let prepared = prepare_preview_workspace(&root, Uuid::new_v4(), &source).unwrap();
        assert_eq!(
            fs::read_to_string(prepared.before_dir.join("file.txt")).unwrap(),
            "before\n"
        );
        assert_eq!(
            fs::read_to_string(prepared.after_dir.join("file.txt")).unwrap(),
            "committed change\n"
        );
        assert_eq!(
            fs::read_to_string(prepared.after_dir.join("wip.txt")).unwrap(),
            "working change\n"
        );
        assert!(prepared.changed_files.contains(&"file.txt".to_owned()));
        assert!(prepared.changed_files.contains(&"wip.txt".to_owned()));
        assert!(prepared.diff_text.contains("committed change"));
        assert!(prepared.diff_text.contains("working change"));
        prepared.cleanup();
    }

    #[test]
    fn task_step_supports_live_worktree_saved_patch_and_delivered_commit() {
        use crate::artifacts::{StepTaskMetadata, TaskGitCommit, TaskKind, TaskMetadata};
        use crate::workflows::types::Step;

        let (_temp, root) = init_repo();
        let mut task = TaskMetadata::new(
            "plan_implement_review",
            root.clone(),
            None,
            TaskKind::Workflow,
            1,
        );
        let step =
            Step::ask_user::<crate::workflows::types::GateResult>("implement", "Implement", vec![])
                .unwrap();
        task.steps.push(StepTaskMetadata::pending(&step));
        let exec_seq = task.record_step_execution_start("implement", 1, OffsetDateTime::UNIX_EPOCH);
        let exec_dir_rel = task.execution(exec_seq).unwrap().execution_dir.clone();
        let store = ArtifactStore::create(&root, &task).unwrap();

        // Capture a real saved patch and then deliver it as a commit (plus an
        // extra commit on top) so HEAD has moved past the task's base commit.
        fs::write(root.join("file.txt"), "from task\n").unwrap();
        let patch = GitRepo::diff_binary_without_index_mutation(&root).unwrap();
        let exec_dir = store.root().join(&exec_dir_rel);
        fs::create_dir_all(&exec_dir).unwrap();
        fs::write(exec_dir.join("patch.patch"), &patch).unwrap();
        git(&root, &["add", "file.txt"]);
        git(&root, &["commit", "-qm", "delivered task"]);
        let delivered_sha = git_text(&root, &["rev-parse", "HEAD"]).unwrap();
        fs::write(root.join("later.txt"), "subsequent commit\n").unwrap();
        git(&root, &["add", "later.txt"]);
        git(&root, &["commit", "-qm", "later work"]);

        task.git_commit = Some(TaskGitCommit {
            sha: delivered_sha,
            subject: Some("delivered task".into()),
            branch: None,
            committed_at: OffsetDateTime::UNIX_EPOCH,
        });
        store.replace_metadata(&task).unwrap();

        let source = UiPreviewSourceSpec::TaskStep {
            task_id: task.id,
            step_id: "implement".into(),
            execution_sequence: Some(exec_seq),
            title_hint: "implement".into(),
        };
        let prepared = prepare_preview_workspace(&root, Uuid::new_v4(), &source).unwrap();
        assert_eq!(
            fs::read_to_string(prepared.before_dir.join("file.txt")).unwrap(),
            "before\n"
        );
        assert_eq!(
            fs::read_to_string(prepared.after_dir.join("file.txt")).unwrap(),
            "from task\n"
        );
        assert!(!prepared.after_dir.join("later.txt").exists());
        prepared.cleanup();

        // Also works for a review step execution falling back to the preceding
        // implementation execution patch.
        let review_seq = task.record_step_execution_start("review", 1, OffsetDateTime::UNIX_EPOCH);
        store.replace_metadata(&task).unwrap();
        let review_source = UiPreviewSourceSpec::TaskStep {
            task_id: task.id,
            step_id: "review".into(),
            execution_sequence: Some(review_seq),
            title_hint: "review".into(),
        };
        let review_prepared =
            prepare_preview_workspace(&root, Uuid::new_v4(), &review_source).unwrap();
        assert_eq!(
            fs::read_to_string(review_prepared.after_dir.join("file.txt")).unwrap(),
            "from task\n"
        );
        review_prepared.cleanup();
    }

    #[test]
    fn clean_repo_is_rejected_for_current_changes() {
        let (_temp, root) = init_repo();
        let source = UiPreviewSourceSpec::CurrentChanges {
            repo_root: root.clone(),
            custom_instructions: None,
        };
        let error = source_digest(&root, &source).unwrap_err().to_string();
        assert!(error.contains("No current changes"), "{error}");
    }

    #[test]
    fn commit_preview_covers_root_commit_with_empty_before() {
        let (_temp, root) = init_repo();
        let sha = git_text(&root, &["rev-parse", "HEAD"]).unwrap();
        let id = Uuid::new_v4();
        let source = UiPreviewSourceSpec::Commit {
            repo_root: root.clone(),
            sha: sha.clone(),
        };
        let prepared = prepare_preview_workspace(&root, id, &source).unwrap();
        assert!(!prepared.before_dir.join("file.txt").exists());
        assert_eq!(
            fs::read_to_string(prepared.after_dir.join("file.txt")).unwrap(),
            "before\n"
        );
        prepared.cleanup();
    }

    #[test]
    fn image_ingestion_validates_and_rejects_escapes() {
        let (_temp, root) = init_repo();
        let id = Uuid::new_v4();
        let output = root.join("images");
        fs::create_dir_all(&output).unwrap();
        fs::write(output.join("ok.png"), png_bytes()).unwrap();
        fs::write(output.join("bad.png"), b"not an image").unwrap();
        let result = UiChangesPreviewResult {
            summary: "One change.".into(),
            changes: vec![
                UiChangeItem {
                    title: "Kept".into(),
                    description: "Valid image.".into(),
                    sources: vec![],
                    before_image: Some(UiChangeImage {
                        path: "ok.png".into(),
                        capture_kind: UiCaptureKind::Screenshot,
                        note: None,
                    }),
                    after_image: None,
                },
                UiChangeItem {
                    title: "Bad".into(),
                    description: "Corrupt image.".into(),
                    sources: vec![],
                    before_image: Some(UiChangeImage {
                        path: "bad.png".into(),
                        capture_kind: UiCaptureKind::Mockup,
                        note: None,
                    }),
                    after_image: Some(UiChangeImage {
                        path: "../escape.png".into(),
                        capture_kind: UiCaptureKind::Mockup,
                        note: None,
                    }),
                },
            ],
        };
        let records = ingest_images(&root, id, &output, &result);
        assert!(matches!(
            records[0].before,
            UiPreviewImageSlot::Available(_)
        ));
        assert!(matches!(
            records[0].after,
            UiPreviewImageSlot::NotApplicable
        ));
        assert!(matches!(
            records[1].before,
            UiPreviewImageSlot::Unavailable { .. }
        ));
        assert!(matches!(
            records[1].after,
            UiPreviewImageSlot::Unavailable { .. }
        ));
    }

    #[test]
    fn cache_lookup_and_prune_keep_newest_and_protected() {
        let (_temp, root) = init_repo();
        let mut ids = Vec::new();
        for index in 0..3 {
            let id = Uuid::new_v4();
            ids.push(id);
            let record = UiPreviewRecord {
                version: 1,
                id,
                created_at: OffsetDateTime::from_unix_timestamp(1_700_000_000 + index).unwrap(),
                cache_key: format!("key-{index}"),
                source: UiPreviewSourceSpec::CurrentChanges {
                    repo_root: root.clone(),
                    custom_instructions: None,
                },
                title: "UI Preview".into(),
                target_label: "Current".into(),
                changed_files: vec![],
                summary: "s".into(),
                changes: vec![],
                usage: UiPreviewUsageSummary {
                    harness: HarnessKind::Codex,
                    requested_model: None,
                    confirmed_model: None,
                    requested_effort: None,
                    confirmed_effort: None,
                    input_tokens: None,
                    output_tokens: None,
                    cached_input_tokens: None,
                    cost_usd: None,
                    elapsed_ms: 1,
                },
                warnings: vec![],
                diff_digest: format!("digest-{index}"),
                prompt_hash: "prompt".into(),
                role_fingerprint: "role".into(),
            };
            save_preview(&root, &record).unwrap();
        }
        // Stray non-UUID files under `.forgra/ui-previews/` must not abort cache lookup.
        fs::write(
            crate::artifacts::ui_previews_root(&root).join(".DS_Store"),
            b"stray",
        )
        .unwrap();
        assert!(find_cached_preview(&root, "key-1").is_some());
        assert!(find_cached_preview(&root, "missing").is_none());
        let keep: BTreeSet<Uuid> = [ids[0]].into_iter().collect();
        prune_old_previews(&root, &keep, 2).unwrap();
        assert!(
            preview_record_path(&root, ids[0]).exists(),
            "protected oldest entry must be kept"
        );
        assert!(
            !preview_record_path(&root, ids[1]).exists(),
            "oldest unprotected entry must be pruned to honor retention limit"
        );
        assert!(preview_record_path(&root, ids[2]).exists(), "newest kept");

        // Stale crashed workspace cleanup removes orphaned worktree dirs and
        // directories without preview.json while keeping active runs untouched.
        let orphan_id = Uuid::new_v4();
        let active_id = Uuid::new_v4();
        let orphan_ws = crate::artifacts::ui_preview_dir(&root, orphan_id).join("workspace");
        let active_ws = crate::artifacts::ui_preview_dir(&root, active_id).join("workspace");
        fs::create_dir_all(&orphan_ws).unwrap();
        fs::create_dir_all(&active_ws).unwrap();
        cleanup_stale_workspaces(&root, &[active_id].into_iter().collect()).unwrap();
        assert!(!crate::artifacts::ui_preview_dir(&root, orphan_id).exists());
        assert!(active_ws.exists());
    }

    #[test]
    fn task_cache_lookup_scopes_to_same_task_and_validates_fingerprints() {
        let (_temp, root) = init_repo();
        let task_a = Uuid::new_v4();
        let task_b = Uuid::new_v4();
        let diff_digest = "a".repeat(64);
        let mk_record =
            |id, source, diff_digest: &str, prompt_hash: &str, role_fp: &str| UiPreviewRecord {
                version: 1,
                id,
                created_at: OffsetDateTime::from_unix_timestamp(1_700_000_000).unwrap(),
                cache_key: format!("key-{id}"),
                source,
                title: "UI Preview".into(),
                target_label: "step".into(),
                changed_files: vec![],
                summary: "ok".into(),
                changes: vec![],
                usage: UiPreviewUsageSummary {
                    harness: HarnessKind::Codex,
                    requested_model: None,
                    confirmed_model: None,
                    requested_effort: None,
                    confirmed_effort: None,
                    input_tokens: None,
                    output_tokens: None,
                    cached_input_tokens: None,
                    cost_usd: None,
                    elapsed_ms: 1,
                },
                warnings: vec![],
                diff_digest: diff_digest.to_owned(),
                prompt_hash: prompt_hash.to_owned(),
                role_fingerprint: role_fp.to_owned(),
            };

        // Custom-instruction preview and another task's preview share the same
        // diff/prompt/role, plus a legacy task preview with empty prompt_hash.
        let custom_id = Uuid::new_v4();
        save_preview(
            &root,
            &mk_record(
                custom_id,
                UiPreviewSourceSpec::CurrentChanges {
                    repo_root: root.clone(),
                    custom_instructions: Some("dark mode only".into()),
                },
                &diff_digest,
                "prompt-1",
                "role-1",
            ),
        )
        .unwrap();
        let other_task_id = Uuid::new_v4();
        save_preview(
            &root,
            &mk_record(
                other_task_id,
                UiPreviewSourceSpec::TaskStep {
                    task_id: task_b,
                    step_id: "review".into(),
                    execution_sequence: Some(1),
                    title_hint: "review".into(),
                },
                &diff_digest,
                "prompt-1",
                "role-1",
            ),
        )
        .unwrap();
        let legacy_task_a_id = Uuid::new_v4();
        save_preview(
            &root,
            &mk_record(
                legacy_task_a_id,
                UiPreviewSourceSpec::TaskStep {
                    task_id: task_a,
                    step_id: "implement".into(),
                    execution_sequence: Some(1),
                    title_hint: "implement".into(),
                },
                &diff_digest,
                "",
                "role-1",
            ),
        )
        .unwrap();

        // None of those should match task_a for ("prompt-1", "role-1").
        assert!(
            find_cached_task_preview_by_diff(&root, task_a, &diff_digest, "prompt-1", "role-1")
                .is_none()
        );

        // Saving a valid preview for task_a's review step hits for task_a only.
        let review_id = Uuid::new_v4();
        save_preview(
            &root,
            &mk_record(
                review_id,
                UiPreviewSourceSpec::TaskStep {
                    task_id: task_a,
                    step_id: "review".into(),
                    execution_sequence: Some(2),
                    title_hint: "review".into(),
                },
                &diff_digest,
                "prompt-1",
                "role-1",
            ),
        )
        .unwrap();
        let hit =
            find_cached_task_preview_by_diff(&root, task_a, &diff_digest, "prompt-1", "role-1")
                .expect("expected cross-step cache hit for same task");
        assert_eq!(hit.id, review_id);
        assert!(
            find_cached_task_preview_by_diff(&root, task_a, &diff_digest, "prompt-2", "role-1")
                .is_none(),
            "prompt change must miss"
        );
        assert!(
            find_cached_task_preview_by_diff(&root, task_a, &diff_digest, "prompt-1", "role-2")
                .is_none(),
            "role change must miss"
        );
    }

    #[test]
    fn task_snapshot_validates_survives_cache_eviction_and_restores() {
        let (_temp, root) = init_repo();
        let preview_id = Uuid::new_v4();
        let png_bytes = png_bytes();
        let digest = sha256_hex(&png_bytes);
        let filename = format!("{digest}.png");
        let cache_images = preview_images_dir(&root, preview_id);
        fs::create_dir_all(&cache_images).unwrap();
        fs::write(cache_images.join(&filename), &png_bytes).unwrap();

        let record = UiPreviewRecord {
            version: 1,
            id: preview_id,
            created_at: OffsetDateTime::from_unix_timestamp(1_700_000_000).unwrap(),
            cache_key: "snap-key".into(),
            source: UiPreviewSourceSpec::TaskStep {
                task_id: Uuid::new_v4(),
                step_id: "git".into(),
                execution_sequence: Some(1),
                title_hint: "git".into(),
            },
            title: "UI Preview".into(),
            target_label: "git".into(),
            changed_files: vec!["ui.txt".into()],
            summary: "Snapshot summary".into(),
            changes: vec![UiPreviewChangeRecord {
                title: "Header".into(),
                description: "Updated".into(),
                sources: vec![UiChangeSource {
                    path: "ui.txt".into(),
                    start_line: 1,
                    end_line: Some(2),
                }],
                before: UiPreviewImageSlot::NotApplicable,
                after: UiPreviewImageSlot::Available(UiPreviewImageAsset {
                    filename: filename.clone(),
                    digest: digest.clone(),
                    extension: "png".into(),
                    width: 1,
                    height: 1,
                    size: png_bytes.len() as u64,
                    previewable: true,
                    capture_kind: UiCaptureKind::Screenshot,
                    note: None,
                    original_relative_path: "after.png".into(),
                }),
            }],
            usage: UiPreviewUsageSummary {
                harness: HarnessKind::Codex,
                requested_model: None,
                confirmed_model: None,
                requested_effort: None,
                confirmed_effort: None,
                input_tokens: None,
                output_tokens: None,
                cached_input_tokens: None,
                cost_usd: None,
                elapsed_ms: 1,
            },
            warnings: vec![],
            diff_digest: "d".repeat(64),
            prompt_hash: "p".into(),
            role_fingerprint: "r".into(),
        };
        save_preview(&root, &record).unwrap();

        let snapshot_dir = root.join("task-snapshot");
        save_task_ui_preview_snapshot(&snapshot_dir, &record, &cache_images).unwrap();

        // Corrupt image metadata (path traversal) is rejected before writing.
        let mut bad = record.clone();
        if let UiPreviewImageSlot::Available(asset) = &mut bad.changes[0].after {
            asset.filename = "../evil.png".into();
        }
        assert!(
            save_task_ui_preview_snapshot(&root.join("bad-snap"), &bad, &cache_images).is_err()
        );

        // Simulate global 20-preview LRU eviction wiping `.forgra/ui-previews/`.
        fs::remove_dir_all(crate::artifacts::ui_previews_root(&root)).unwrap();
        assert!(load_preview(&root, preview_id).is_err());

        // Task-owned snapshot survives and restores seamlessly back to cache.
        let (loaded, loaded_images) = load_task_ui_preview_snapshot(&snapshot_dir).unwrap();
        assert_eq!(loaded.id, preview_id);
        assert!(preview_images_present(&loaded_images, &loaded));

        let restored = restore_preview_from_snapshot(&root, &snapshot_dir).unwrap();
        assert_eq!(restored.id, preview_id);
        assert!(load_preview(&root, preview_id).is_ok());
        assert!(preview_images_present(
            &preview_images_dir(&root, preview_id),
            &restored
        ));
    }
}
