//! An isolated resolver can propose additional edits. Only an explicit
//! checkpoint decision can admit them into a workflow patch.
use super::*;
use crate::artifacts::{
    ConflictReview, ConflictReviewDecision as Decision, write_atomic_text, write_json,
};
use anyhow::ensure;
use sha2::{Digest, Sha256};

const PROPOSAL: &str = "conflict-scope.json";
const ORIGINAL: &str = "scope-input.patch";
const FEEDBACK: &str = "scope-retry.txt";
const LEGACY_ERROR: &str = "conflict resolver edited paths outside original patch scope:";

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(super) enum Phase {
    Refresh,
    Preflight,
    Git,
}

#[derive(Serialize, Deserialize)]
struct Proposal {
    task: Uuid,
    step: String,
    parent_execution: u32,
    execution: u32,
    phase: Phase,
    head: String,
    original_sha256: [u8; 32],
    resolution_sha256: [u8; 32],
    conflicts: Vec<String>,
    paths: Vec<String>,
    summary: String,
    status: String,
    diff: String,
}

fn state(metadata: &TaskMetadata, step: &str) -> Option<ConflictReview> {
    metadata.step(step)?.retry_state.conflict_review
}

pub(super) fn pending(metadata: &TaskMetadata, step: &str) -> bool {
    state(metadata, step).is_some_and(|r| r.decision == Decision::Pending)
}

pub(super) fn active(metadata: &TaskMetadata, step: &str) -> bool {
    state(metadata, step).is_some()
}

fn directory(
    root: &Utf8Path,
    metadata: &TaskMetadata,
    step: &str,
    execution: u32,
) -> Result<Utf8PathBuf> {
    let record = metadata
        .step_executions
        .iter()
        .find(|r| {
            r.sequence == execution
                && r.role == Some(HarnessRole::ConflictResolution)
                && r.step_id == conflict_resolution_transcript_step_id(step)
                && r.completed_at.is_some()
        })
        .context("missing completed conflict resolution execution")?;
    Ok(root.join(&record.execution_dir))
}

fn digest(data: impl AsRef<[u8]>) -> [u8; 32] {
    Sha256::digest(data).into()
}

fn replay_parent(metadata: &TaskMetadata, step: &str, review: ConflictReview) -> Result<u32> {
    let parent = metadata
        .step_executions
        .iter()
        .rev()
        .find(|r| r.step_id == step && r.sequence < review.execution)
        .context("missing conflict replay execution")?;
    ensure!(
        metadata
            .latest_step_execution(step)
            .is_some_and(|r| r.sequence == review.repair_execution.unwrap_or(parent.sequence)),
        "review does not belong to the current execution"
    );
    Ok(parent.sequence)
}

fn load(root: &Utf8Path, metadata: &TaskMetadata, step: &str) -> Result<(Proposal, Utf8PathBuf)> {
    let review = state(metadata, step).context("missing conflict review")?;
    let dir = directory(root, metadata, step, review.execution)?;
    let bytes = fs::read(dir.join(PROPOSAL))?;
    ensure!(
        digest(&bytes) == review.digest,
        "saved conflict proposal changed"
    );
    let proposal: Proposal = serde_json::from_slice(&bytes)?;
    ensure!(
        proposal.task == metadata.id
            && proposal.step == step
            && proposal.execution == review.execution
            && proposal.parent_execution == replay_parent(metadata, step, review)?,
        "review does not belong to the current execution"
    );
    Ok((proposal, dir))
}

pub(crate) fn conflict_review_text(
    root: &Utf8Path,
    metadata: &TaskMetadata,
    step: &str,
) -> Result<String> {
    let (p, _) = load(root, metadata, step)?;
    let text = format!(
        "{}\n\nOriginal conflicts\n{}\n\nGit status\n{}\n\nExtra changes ({})\n{}\n\n{}",
        p.summary,
        p.conflicts.join("\n"),
        p.status.trim_end(),
        p.paths.len(),
        p.paths.join("\n"),
        p.diff
    );
    let mut display = String::with_capacity(text.len());
    for c in text.chars() {
        if c.is_control() && !matches!(c, '\n' | '\t') {
            display.extend(c.escape_default());
        } else {
            display.push(c);
        }
    }
    Ok(display)
}

pub(super) fn decide(
    store: &ArtifactStore,
    metadata: &mut TaskMetadata,
    step: &Step,
    retry: Option<&str>,
) -> Result<()> {
    ensure!(pending(metadata, &step.id), "no pending extra changes");
    save_decision(store, metadata, step, retry)
}

pub(super) fn retry_blocked(
    store: &ArtifactStore,
    metadata: &mut TaskMetadata,
    step: &Step,
) -> Result<()> {
    ensure!(
        !pending(metadata, &step.id) || load(store.root(), metadata, &step.id).is_err(),
        "use the extra changes checkpoint to approve, retry or stop the resolution"
    );
    save_decision(store, metadata, step, Some(""))
}

fn retry_input(
    store: &ArtifactStore,
    metadata: &TaskMetadata,
    step: &Step,
    review: ConflictReview,
) -> Result<(String, Utf8PathBuf)> {
    let parent = replay_parent(metadata, &step.id, review)?;
    let dir = directory(store.root(), metadata, &step.id, review.execution)?;
    let original = fs::read_to_string(dir.join(ORIGINAL))?;
    let expected = if let Some(hash) = review.original_sha256 {
        hash
    } else if let Ok((proposal, _)) = load(store.root(), metadata, &step.id) {
        proposal.original_sha256
    } else {
        // Older metadata has no independent hash. Require a second durable
        // copy of the input. The restored worktree is never a retry source.
        let path = match phase_for(step) {
            Phase::Git => git_step_original_patch_path(store, step),
            Phase::Refresh => store.final_patch_path(),
            Phase::Preflight => store.execution(parent)?.root().join(RETRY_PREFLIGHT_PATCH),
        };
        digest(fs::read(path).context("missing original replay input")?)
    };
    ensure!(
        !original.is_empty() && digest(&original) == expected,
        "original conflict input changed"
    );
    Ok((original, dir))
}

fn save_decision(
    store: &ArtifactStore,
    metadata: &mut TaskMetadata,
    step: &Step,
    retry: Option<&str>,
) -> Result<()> {
    let mut review = state(metadata, &step.id).context("missing conflict review")?;
    if let Some(feedback) = retry {
        let (original, dir) = retry_input(store, metadata, step, review)?;
        write_atomic_text(dir.join(FEEDBACK), &redact_secrets(feedback))?;
        review.original_sha256 = Some(digest(original));
        review.decision = Decision::Retry;
    } else {
        load(store.root(), metadata, &step.id)?;
        review.decision = Decision::Approved;
    }
    // Keep the marker throughout capture and publication. The durable review
    // now owns recovery, so a retry must start without the suspended resolver.
    let execution = store.latest_execution(&step.id)?;
    crate::artifacts::remove_file_if_exists(execution.root().join(PENDING_CONFLICT))?;
    // Runtime metadata writes deliberately preserve the on-disk question
    // pointer. Commit the decision and clear that pointer in one transaction.
    *metadata = store.mutate_current_metadata(|current| {
        ensure!(
            state(current, &step.id) == state(metadata, &step.id),
            "conflict review changed"
        );
        let meta = current.step_mut(&step.id)?;
        meta.retry_state.conflict_review = Some(review);
        meta.status = StepStatus::Running;
        meta.pending_question = None;
        meta.error = None;
        meta.completed_at = None;
        current.set_status(TaskStatus::Stopped);
        Ok(true)
    })?;
    store.append_history_event(
        "conflict_scope_decision",
        &format!(
            "Resolution execution {}. Extra changes {:?}.",
            review.execution, review.decision
        ),
        Some(&step.id),
    )?;
    store.sync_parent_subtask(metadata)
}

pub(super) fn scope(store: &ArtifactStore, metadata: &TaskMetadata, step: &Step) -> Result<String> {
    if let Some(review) = state(metadata, &step.id)
        && review.decision == Decision::Retry
    {
        let dir = directory(store.root(), metadata, &step.id, review.execution)?;
        let feedback = fs::read_to_string(dir.join(FEEDBACK))?;
        return Ok(format!(
            "The user declined extra changes. Edit ONLY the original patch paths. This supersedes all earlier answers. Do not run tests.\nRetry feedback: {feedback}"
        ));
    }
    Ok("Prefer the original patch paths. If resolving the conflict requires other text files, prepare just those necessary edits here and explain them in the summary. Forgra will ask the user to review their diff. Do not ask for permission to expand scope in chat. Do not run workflow tests.".into())
}

pub(super) fn finish(
    store: &ArtifactStore,
    metadata: &mut TaskMetadata,
    step: &Step,
) -> Result<()> {
    if metadata
        .step_mut(&step.id)?
        .retry_state
        .conflict_review
        .take()
        .is_some()
    {
        store.write_runtime_metadata_preserving_user_fields(metadata)?;
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub(super) fn propose(
    store: &ArtifactStore,
    metadata: &mut TaskMetadata,
    step: &Step,
    cwd: &Utf8Path,
    phase: Phase,
    head: &str,
    original: &str,
    conflicts: &[String],
    summary: &str,
    execution: u32,
) -> Result<bool> {
    let allowed = GitRepo::patch_touched_paths_from_text(original);
    if state(metadata, &step.id).is_some_and(|r| r.decision == Decision::Retry) {
        GitRepo::validate_changed_paths_in_scope(cwd, &allowed).context(
            "Resolver retry exceeded the original scope. Saved edits require manual recovery",
        )?;
        return Ok(false);
    }
    let Some(extra) = GitRepo::extra_changes(cwd, &allowed)
        .context("Cannot review extra changes. Inspect the saved worktree")?
    else {
        return Ok(false);
    };
    validate_changed_files_for_step(step, &extra.paths)?;
    let diff = redact_secrets(&extra.diff);
    ensure!(
        diff == extra.diff,
        "Extra changes require redaction and cannot be fully reviewed. Inspect the saved worktree"
    );
    let dir = directory(store.root(), metadata, &step.id, execution)?;
    let proposal = Proposal {
        task: metadata.id,
        step: step.id.clone(),
        execution,
        parent_execution: metadata
            .latest_step_execution(&step.id)
            .context("missing parent execution")?
            .sequence,
        phase,
        head: head.to_owned(),
        original_sha256: digest(original),
        resolution_sha256: extra.digest,
        conflicts: conflicts.to_vec(),
        paths: extra.paths,
        summary: redact_secrets(summary),
        diff,
        status: redact_secrets(&crate::git::run_git_at(cwd, ["status", "--porcelain=v1"])?),
    };
    write_atomic_text(dir.join(ORIGINAL), original)?;
    let path = dir.join(PROPOSAL);
    write_json(&path, &proposal)?;
    let relative = path.strip_prefix(store.root())?.as_str().replace('\\', "/");
    metadata.add_step_execution_artifact_path(execution, relative.clone());
    metadata.ensure_step_auxiliary_artifact(
        &step.id,
        PROPOSAL,
        relative,
        StepAuxiliaryArtifactKind::Output,
    )?;
    let retry = &mut metadata.step_mut(&step.id)?.retry_state;
    retry.conflict_review = Some(ConflictReview {
        execution,
        digest: digest(fs::read(&path)?),
        decision: Decision::Pending,
        original_sha256: Some(proposal.original_sha256),
        repair_execution: None,
    });
    retry.recover_conflict_review = false;
    queue_checkpoint(
        store,
        metadata,
        step,
        "Approve the resolution including these extra edits, retry within the original scope, or stop.",
        UserQuestionPresentation::ConflictScopeApproval {
            step: step.id.clone(),
        },
    )?;
    Ok(true)
}

pub(super) enum Continuation {
    Normal,
    Approved,
    Replay(String),
}

pub(super) fn continuation(
    store: &ArtifactStore,
    metadata: &mut TaskMetadata,
    step: &Step,
    cwd: &Utf8Path,
    repo: &GitRepo,
    phase: Phase,
) -> Result<Continuation> {
    let Some(review) = state(metadata, &step.id) else {
        return Ok(Continuation::Normal);
    };
    if review.decision == Decision::Retry {
        let (original, _) = retry_input(store, metadata, step, review)?;
        return Ok(Continuation::Replay(original));
    }
    let (p, dir) = load(store.root(), metadata, &step.id)?;
    ensure!(p.phase == phase, "wrong conflict review phase");
    let original = fs::read_to_string(dir.join(ORIGINAL))?;
    ensure!(
        digest(&original) == p.original_sha256,
        "original conflict input changed"
    );
    ensure!(
        review.decision != Decision::Pending,
        "review the extra edits before continuing"
    );
    if review.decision == Decision::Approved {
        if repo.head_sha()? == p.head {
            // If validation fails the block must reopen the review, never a
            // generic failure checkpoint where Continue could skip the step.
            let decision = &mut metadata
                .step_mut(&step.id)?
                .retry_state
                .conflict_review
                .as_mut()
                .context("missing approval")?
                .decision;
            *decision = Decision::Pending;
            validate_resolution(cwd, &p, &original)?;
            *decision = Decision::Approved;
            return Ok(Continuation::Approved);
        }
        metadata
            .step_mut(&step.id)?
            .retry_state
            .conflict_review
            .as_mut()
            .context("missing approval")?
            .decision = Decision::Replay;
        store.write_runtime_metadata_preserving_user_fields(metadata)?;
    }
    Ok(Continuation::Replay(original))
}

fn validate_resolution(cwd: &Utf8Path, p: &Proposal, original: &str) -> Result<()> {
    validate_resolved_index(cwd, &p.head)?;
    let allowed = GitRepo::patch_touched_paths_from_text(original);
    ensure!(
        GitRepo::extra_changes(cwd, &allowed)?.is_some_and(|extra| {
            extra.digest == p.resolution_sha256 && extra.paths == p.paths && extra.diff == p.diff
        }),
        "resolution changed after review. Retry from the original patch"
    );
    Ok(())
}

pub(super) fn validate_git_capture(
    store: &ArtifactStore,
    metadata: &TaskMetadata,
    step: &Step,
    cwd: &Utf8Path,
) -> Result<()> {
    if state(metadata, &step.id).is_some_and(|r| r.decision == Decision::Approved) {
        let (p, dir) = load(store.root(), metadata, &step.id)?;
        let original = fs::read_to_string(dir.join(ORIGINAL))?;
        ensure!(
            digest(&original) == p.original_sha256,
            "original conflict input changed"
        );
        validate_resolution(cwd, &p, &original)?;
    }
    Ok(())
}

// Older runs removed pending-conflict.json before scope validation. Match the
// completed resolver to its parent attempt; never parse a question into a grant.
pub(super) fn recoverable(metadata: &TaskMetadata) -> Option<String> {
    let step = metadata.steps.iter().find(|s| {
        s.status == StepStatus::Blocked
            && s.retry_state.conflict_review.is_none()
            && s.error
                .as_deref()
                .is_some_and(|e| e.starts_with(LEGACY_ERROR))
    })?;
    let resolver = metadata.step_executions.last()?;
    (metadata.status == TaskStatus::Blocked
        && (metadata.worktree_recovery.is_some() || step.worktree.is_some())
        && resolver.step_id == conflict_resolution_transcript_step_id(&step.id)
        && resolver.completed_at.is_some()
        && resolver.role == Some(HarnessRole::ConflictResolution)
        && metadata.latest_step_execution(&step.id)?.sequence < resolver.sequence)
        .then(|| step.id.clone())
}

fn phase_for(step: &Step) -> Phase {
    if workflow_implement_preflight_applies(step) {
        Phase::Preflight
    } else if workflow_lifecycle_refresh_applies(step) {
        Phase::Refresh
    } else {
        Phase::Git
    }
}

pub(super) fn recover(
    store: &ArtifactStore,
    metadata: &mut TaskMetadata,
    step: &Step,
    cwd: &Utf8Path,
    repo: &GitRepo,
    only: bool,
) -> Result<bool> {
    let head = GitRepo::head_sha_at(cwd)?;
    let phase = phase_for(step);
    if repo.head_sha()? != head {
        ensure!(!only, "target HEAD moved. A fresh replay is required");
        let s = metadata.step_mut(&step.id)?;
        s.retry_state.recover_conflict_review = false;
        s.reset_for_resume();
        store.write_runtime_metadata_preserving_user_fields(metadata)?;
        return Ok(false);
    }
    validate_resolved_index(cwd, &head)?;
    let execution = latest_conflict_resolution_execution_sequence(metadata, &step.id)
        .context("missing resolver execution")?;
    let dir = directory(store.root(), metadata, &step.id, execution)?;
    let parent = store.latest_execution(&step.id)?.root().to_owned();
    let (input, output, log) = match phase {
        Phase::Refresh => (
            store.final_patch_path(),
            WORKTREE_REFRESH_CONFLICT_OUTPUT_FILE,
            WORKTREE_REFRESH_GIT_APPLY_LOG,
        ),
        Phase::Preflight => (
            parent.join(RETRY_PREFLIGHT_PATCH),
            DEFAULT_CONFLICT_RESOLUTION_ARTIFACTS.output,
            "git_apply.log",
        ),
        Phase::Git => (
            git_step_original_patch_path(store, step),
            DEFAULT_CONFLICT_RESOLUTION_ARTIFACTS.output,
            "git_apply.log",
        ),
    };
    let result: ConflictResolutionResult = read_json(dir.join(output))?;
    let original = fs::read_to_string(&input)
        .with_context(|| format!("reading saved resolver input {input}"))?;
    let allowed = GitRepo::patch_touched_paths_from_text(&original);
    let conflicts = fs::read_to_string(dir.join(log))?
        .lines()
        .filter_map(|l| l.strip_prefix("U "))
        .filter(|p| allowed.contains(*p))
        .map(str::to_owned)
        .collect::<Vec<_>>();
    ensure!(
        result.resolved && !conflicts.is_empty(),
        "no complete saved resolution with verifiable conflicts"
    );
    validate_conflict_resolution_contract(&result, &conflicts).map_err(|e| anyhow!(e))?;
    ensure!(
        propose(
            store,
            metadata,
            step,
            cwd,
            phase,
            &head,
            &original,
            &conflicts,
            &result.summary,
            execution
        )?,
        "no extra changes remain to review"
    );
    Ok(true)
}

pub(crate) fn pending_conflict_checkpoint<'a>(
    root: &Utf8Path,
    metadata: &'a TaskMetadata,
) -> Option<&'a str> {
    let step = metadata.steps.iter().find(|s| {
        s.retry_state
            .conflict_review
            .is_some_and(|review| review.decision == Decision::Pending)
    })?;
    match (metadata.status, step.status, &step.pending_question) {
        (TaskStatus::Blocked, StepStatus::Blocked, None) => Some(&step.id),
        (TaskStatus::WaitingForUser, StepStatus::WaitingForUser, Some(path)) => {
            let question: QueuedUserQuestion = read_json(root.join(path)).ok()?;
            let UserQuestionPresentation::ConflictScopeApproval { step: owner } =
                question.presentation
            else {
                return None;
            };
            (question.task_id == metadata.id && question.step_id == step.id && owner == step.id)
                .then_some(&step.id)
        }
        _ => None,
    }
}

pub(crate) fn prepare_conflict_review_only(base: &Utf8Path, task: Uuid) -> Result<TaskOutcome> {
    let store = ArtifactStore::find_from(base, task)?;
    let _lock = store.acquire_execution_lock()?;
    let mut metadata = store.read_metadata()?;
    if let Some(step) = pending_conflict_checkpoint(store.root(), &metadata) {
        load(store.root(), &metadata, step)?;
        return Ok(TaskOutcome::from_store(&store, &metadata));
    }
    let id = recoverable(&metadata).context("task has no eligible saved conflict resolution")?;
    let step = metadata
        .graph
        .as_ref()
        .and_then(|g| g.step(&id))
        .context("missing saved graph step")?
        .clone();
    let repo = GitRepo::require(&metadata.target)?;
    if let Some(saved) = metadata.worktree_recovery.as_ref() {
        let head = fs::read_to_string(
            saved
                .folder
                .parent()
                .context("missing recovery folder")?
                .join("head"),
        )?;
        ensure!(
            repo.head_sha()? == head.trim(),
            "target HEAD moved. A fresh replay is required"
        );
    }
    let config = load_validated_forgra_config(&repo.root)?.worktrees;
    let cwd = blocked_worktree::acquire(&store, &mut metadata, &repo, &config)?;
    if let Err(error) = recover(&store, &mut metadata, &step, &cwd, &repo, true) {
        blocked_worktree::block(&store, &mut metadata, None)?;
        return Err(error);
    }
    Ok(TaskOutcome::from_store(&store, &metadata))
}
