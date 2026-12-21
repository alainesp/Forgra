use super::*;
use crate::artifacts::BlockedWorktreeRecovery;

// Run the normal Implement adapter and rework transition on a private artifact
// store. Nothing in the original execution tree is a writable input.
fn copy_execution(source: &Utf8Path, destination: &Utf8Path) -> Result<()> {
    ensure!(
        fs::symlink_metadata(source)?.file_type().is_dir(),
        "Invalid execution directory"
    );
    fs::create_dir_all(destination)?;
    for entry in source.read_dir_utf8()? {
        let entry = entry?;
        let dest = destination.join(entry.file_name());
        let kind = entry.file_type()?;
        if kind.is_dir() {
            copy_execution(entry.path(), &dest)?;
        } else {
            ensure!(kind.is_file(), "Unsupported execution file");
            crate::artifacts::copy_file_atomic(entry.path(), dest)?;
        }
    }
    Ok(())
}

pub(super) struct Checkout {
    saved: BlockedWorktreeRecovery,
    pub(super) directory: Utf8PathBuf,
    digest: String,
    _temporary: Option<tempfile::TempDir>,
}

impl Checkout {
    pub(super) fn load(source: &ArtifactStore, m: &TaskMetadata, repo: &GitRepo) -> Result<Self> {
        ensure!(
            m.steps
                .iter()
                .all(|s| s.pending_question.is_none() && s.retry_state.conflict_review.is_none()),
            "A saved decision needs attention."
        );
        let mut temporary = None;
        let saved = if let Some(saved) = &m.worktree_recovery {
            ensure!(
                !saved.restore_in_progress
                    && saved.pending_release.is_none()
                    && m.steps.iter().all(|s| s.worktree.is_none()),
                "Worktree recovery is incomplete."
            );
            saved.clone()
        } else {
            ensure!(m.status == TaskStatus::Failed, "No saved checkout.");
            let path = single_retained_worktree(m).context("No single retained checkout")?;
            ensure!(
                m.steps
                    .iter()
                    .filter_map(|s| s.worktree.as_ref())
                    .all(|p| p == &path),
                "Ambiguous checkout"
            );
            let owner = retained_worktree_owner(m, repo, &path)?;
            let temp = tempfile::Builder::new()
                .prefix("blocked-worktree-")
                .tempdir_in(source.root())?;
            let dir = utf8_path_buf(temp.path().to_owned(), "retained checkout")?;
            crate::git::recovery::capture_files(&path, &dir)?;
            temporary = Some(temp);
            BlockedWorktreeRecovery {
                folder: dir.join("files"),
                steps: m
                    .steps
                    .iter()
                    .filter(|s| s.worktree.is_some())
                    .map(|s| s.id.clone())
                    .collect(),
                pending_release: Some(path),
                release_step: Some(owner),
                restore_in_progress: false,
                restore_step: None,
            }
        };
        let directory = blocked_worktree::saved_directory(source, &saved)?;
        let digest = snapshot_digest(&directory, &BTreeSet::new(), None)?;
        Ok(Self {
            saved,
            directory,
            digest,
            _temporary: temporary,
        })
    }

    pub(super) fn validate(&self, m: &TaskMetadata) -> Result<()> {
        if let Some(path) = &self.saved.pending_release {
            let repo = GitRepo::require(&m.target)?;
            ensure!(
                Some(retained_worktree_owner(m, &repo, path)?) == self.saved.release_step,
                "Checkout owner changed"
            );
            let check =
                tempfile::tempdir_in(self.directory.parent().context("Missing task directory")?)?;
            let dir = utf8_path_buf(check.path().to_owned(), "checkout verification")?;
            crate::git::recovery::capture_files(path, &dir)?;
            ensure!(
                snapshot_digest(&dir, &BTreeSet::new(), None)? == self.digest,
                "Retained checkout changed"
            );
        }
        ensure!(
            snapshot_digest(&self.directory, &BTreeSet::new(), None)? == self.digest,
            "Saved checkout changed"
        );
        Ok(())
    }
}

// Keep the diagnostic history independent of the source graph and retry counters.
pub(super) fn retain_attempt(ask: &ArtifactStore, original: &TaskMetadata) -> Result<()> {
    let root = crate::artifacts::task_root(ask.root(), original.id);
    if !root.try_exists()? {
        return Ok(());
    }
    let stage = ArtifactStore::open(ask.root(), original.id)?;
    let staged = stage.read_metadata()?;
    let new = staged
        .step_executions
        .get(original.step_executions.len()..)
        .context("Missing staged history")?;
    if new.is_empty() {
        return Ok(());
    }
    ask.mutate_current_metadata(|diagnostic| {
        let mut sequence = diagnostic
            .step_executions
            .iter()
            .map(|e| e.sequence)
            .max()
            .unwrap_or(0);
        let mut numbers = BTreeMap::new();
        for execution in new {
            sequence = sequence
                .checked_add(1)
                .context("Execution numbers exhausted")?;
            numbers.insert(execution.sequence, sequence);
        }
        for mut execution in new.iter().cloned() {
            let from = stage.root().join(&execution.execution_dir);
            let audit = stage
                .execution(execution.sequence)?
                .harness_invocations_path();
            if audit.try_exists()? {
                let invocations: Vec<HarnessInvocationAudit> = read_json(audit)?;
                let step = diagnostic.step_mut("ask")?;
                step.usage
                    .saturating_add_assign(aggregate_step_usage(&invocations));
                step.request_usage
                    .extend(invocations.into_iter().flat_map(|i| i.request_usage));
            }
            execution.sequence = numbers[&execution.sequence];
            for request in &mut execution.requests {
                request.owner = *numbers
                    .get(&request.owner)
                    .context("Missing repair request owner")?;
            }
            for (_, destination) in &mut execution.transcript_routes {
                *destination = *numbers
                    .get(destination)
                    .context("Missing repair transcript")?;
            }
            if ask.root().join(&execution.execution_dir).try_exists()? {
                let old = execution.execution_dir;
                execution.execution_dir = format!("{:02}-fix-{old}", execution.sequence);
                for path in &mut execution.artifact_paths {
                    *path = path.replacen(&old, &execution.execution_dir, 1);
                }
            }
            copy_execution(&from, &ask.root().join(&execution.execution_dir))?;
            diagnostic.step_executions.push(execution);
        }
        diagnostic.touch();
        Ok(true)
    })?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn publish(
    source: &ArtifactStore,
    stage: &ArtifactStore,
    original: &TaskMetadata,
    next: &TaskMetadata,
    repo: &GitRepo,
    head: &str,
    token: &CancellationToken,
    patch: Option<&str>,
    history: Option<Utf8PathBuf>,
    validate: impl Fn() -> Result<()>,
) -> Result<()> {
    source.with_locked_metadata(|current| {
        ensure!(
            serde_json::to_value(&current)? == serde_json::to_value(original)?,
            "Source changed before publication"
        );
        let check = || -> Result<()> {
            ensure!(
                !token.is_cancelled() && repo.head_sha()? == head,
                "Fix cancelled or target changed"
            );
            Ok(())
        };
        check()?;
        validate()?;
        source.publish_fix_locked(stage, original, next, patch, history, head, check)
    })?;
    source.sync_parent_subtask(next)
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn attempt(
    runner: &TaskRunner,
    ask: &ArtifactStore,
    source: &ArtifactStore,
    original: &TaskMetadata,
    repo: &GitRepo,
    path: &Utf8Path,
    settings: GraphExecutionSettings,
    tests: &Step,
    failed: &[Vec<String>],
    checkout: &Checkout,
    control: &TaskControl,
    review: Reviewer<'_>,
    progress: Progress<'_>,
) -> Result<String> {
    let token = &control.cancellation_token;
    ensure!(
        original.workflow_id == "plan_implement_review"
            && original.kind == TaskKind::Workflow
            && matches!(original.status, TaskStatus::Blocked | TaskStatus::Failed),
        "Tests require manual recovery for this workflow."
    );
    let head = repo.head_sha()?;
    let mut before = GitRepo::diff_binary_without_index_mutation(path)?;
    let scope = GitRepo::patch_touched_paths_from_text(&before);
    if GitRepo::head_sha_at(path)? != head {
        GitRepo::reset_worktree_to(path, &head)?;
        if !before.is_empty() {
            let (apply, _) =
                GitRepo::replay_patch_at(path, &head, ReplayPatch::Text(&before), &scope)?;
            ensure!(
                apply.success,
                "Saved Tests changes conflict with current HEAD."
            );
            validate_workflow_conflict_resolution(path, &head, &scope)?;
        }
        before = GitRepo::diff_binary_without_index_mutation(path)?;
    }
    let cwd = &mirrored_task_process_cwd(&repo.root, path, &original.target)?;
    let (stage, mut m) = stage_task(ask, source, original)?;
    stage.write_final_patch(&before)?;
    let graph = m.runtime_graph().context("Missing runtime graph")?;
    let feedback = PromptCatalog::load_from_owner(&source.storage_base()?)?.render(
        "tui.task.repair",
        None,
        &PromptValues::new().with(
            "source_prompt",
            format!(
                "The saved checks failed again. Changes outside {scope:?} require user review."
            ),
        ),
    )?;
    let result = prepare_task_test_rework(
        &stage,
        &mut m,
        &graph,
        TaskTestReworkRequest::ManualCheckpointRejection {
            tests_step: &tests.id,
            feedback: &feedback,
        },
    )?;
    ensure!(
        matches!(result, TaskTestReworkOutcome::Applied(_)),
        "No Tests rework is available"
    );
    let graph = m.runtime_graph().context("Missing Rework graph")?;
    let id = m.active_implementation().to_owned();
    ensure!(
        id != original.active_implementation(),
        "Missing numbered Rework"
    );
    let mut step = graph.step(&id).context("Missing Rework step")?.clone();
    step.retries.process_retries = 0;
    step.retries.structured_repair_retries = 0;
    let mut options = execution_options(settings, &m, cwd)?;
    m.step_mut(&id)?.worktree = Some(path.to_owned());
    stage.set_task_status(&mut m, TaskStatus::Running)?;
    ensure!(!token.is_cancelled(), "Fix cancelled");
    let disposition = runner
        .execute_harness_step(
            &step,
            &graph,
            &stage,
            &mut m,
            repo,
            path,
            cwd,
            control,
            &mut options,
            &mut 0,
        )
        .await?;
    let manual = options.run_options.resolved_step_automation(&step) == StepAutomationMode::Manual;
    ensure!(
        matches!(
            (manual, disposition),
            (true, StepDisposition::WaitingForUser) | (false, StepDisposition::Continue)
        ) && step_has_successful_artifact(&stage, &m, &step),
        "Implement did not produce a verified result"
    );
    GitRepo::ensure_head_at(path, &head, "Fix implementation")?;
    let reviewed = review_extra(path, &scope, &step, review, token).await?;
    progress("Verifying");
    let guard = ReadOnlyWorktreeGuard::capture(path)?;
    ensure!(guard.baseline_patch != before, "Implement made no changes");
    let artifact = stage.read_artifact(&id)?;
    let summary = artifact["summary"]
        .as_str()
        .context("Missing repair summary")?;
    let paths = GitRepo::patch_touched_paths_from_text(&guard.baseline_patch);
    let changes = format!("{id}. {summary}\n\nChanged paths: {paths:?}");
    let result = run_test_commands(
        cwd,
        failed,
        token,
        &options.project_environment,
        TestRunOptions::workflow(step_timeout_or_default(tests)),
        |_| Ok(()),
    )
    .await
    .with_context(|| format!("Verification failed for {changes}"))?;
    ensure!(
        result.passed
            && guard
                .detect_warning("Fix verification", &tests.id, 1)?
                .is_none(),
        "Repair failed verification. The saved checkout was preserved.\n\nAttempted {changes}\n\n{}",
        checks_summary(&result)
    );
    GitRepo::ensure_head_at(path, &head, "Fix verification")?;
    ensure!(
        GitRepo::extra_changes(path, &scope)?.map(|change| change.digest) == reviewed,
        "Repair changed during verification."
    );
    let temp = tempfile::Builder::new()
        .prefix("blocked-worktree-")
        .tempdir_in(source.root())?;
    let next = utf8_path_buf(temp.path().to_owned(), "verified repair")?;
    ensure!(
        crate::git::recovery::capture_files(path, &next)?.trim() == head,
        "Repair HEAD changed during capture"
    );
    let mut recovery = checkout.saved.clone();
    recovery.folder = next.join("files");
    recovery.steps.push(id.clone());
    if manual {
        (_, m) = mark_checkpoint_dismissed(ask.root(), m.id, &id, CheckpointSource::Command)?;
        m.set_status(TaskStatus::Blocked);
        ensure!(
            matches!(
                actionable_blocked_task_recovery(&stage, &m),
                Some(ActionableBlockedTaskRecovery::Checkpoint { .. })
            ),
            "Cannot reopen implementation approval"
        );
    } else {
        m.set_status(TaskStatus::Stopped);
    }
    m.worktree_recovery = Some(recovery);
    m.step_mut(&id)?.worktree = None;
    ensure!(
        m.step_executions.len() == original.step_executions.len() + 1,
        "Unexpected additional executions"
    );
    let patch = if m.no_change().is_some() && !stage.final_patch_path().try_exists()? {
        String::new()
    } else {
        fs::read_to_string(stage.final_patch_path())?
    };
    ensure!(
        patch == guard.baseline_patch,
        "The verified repair changed."
    );
    let record = stage
        .latest_test_rework(&id)?
        .context("Missing Tests history")?;
    let history = stage.test_rework_path(record.index)?;
    let history = history.strip_prefix(stage.root())?.to_owned();
    let report = format!("Verified {changes}\n\n{}", checks_summary(&result));
    m.parent_subtask.clone_from(&original.parent_subtask);
    let _verified = temp.keep();
    publish(
        source,
        &stage,
        original,
        &m,
        repo,
        &head,
        token,
        Some(&patch),
        Some(history),
        || checkout.validate(original),
    )?;
    Ok(report)
}

fn stage_task(
    ask: &ArtifactStore,
    source: &ArtifactStore,
    original: &TaskMetadata,
) -> Result<(ArtifactStore, TaskMetadata)> {
    let mut m = original.clone();
    // Private status updates must never synchronize the real group parent.
    m.parent_subtask = None;
    m.worktree_recovery = None;
    m.worktree_recovery_error = None;
    for step in &mut m.steps {
        step.worktree = None;
    }
    let stage = ArtifactStore::create(ask.root(), &m)?;
    if m.input
        .as_ref()
        .is_some_and(|i| !i.image_attachments.is_empty())
    {
        workflow_image_attachments_for_request(source, &m)?;
        copy_execution(&source.attachments_dir(), &stage.attachments_dir())?;
    }
    if source.root().join("history").try_exists()? {
        copy_execution(
            &source.root().join("history"),
            &stage.root().join("history"),
        )?;
    }
    for execution in &m.step_executions {
        let dir = &execution.execution_dir;
        let from = source.root().join(dir);
        if from.try_exists()? {
            copy_execution(&from, &stage.root().join(dir))?;
        }
    }
    Ok((stage, m))
}

fn execution_options(
    settings: GraphExecutionSettings,
    m: &TaskMetadata,
    cwd: &Utf8Path,
) -> Result<GraphExecutionOptions> {
    let environment =
        resolve_project_environment(cwd, &settings.harness_config.project_environment);
    ensure!(
        environment.warning.is_none(),
        "Cannot verify project environment"
    );
    let owner = CodexProcessPool::global()
        .acquire_owner_with_environment(cwd, environment.environment.clone())?;
    Ok(GraphExecutionOptions {
        fix_only: true,
        retry_step: None,
        recover_original_patch_step: None,
        run_options: restore_task_options(m),
        harness_config: settings.harness_config,
        codex_trust: settings.codex_trust,
        opencode_trust: settings.opencode_trust,
        catalog_root: settings.catalog_root,
        model_catalog: settings.model_catalog,
        worktrees: settings.worktrees,
        project_environment: environment.environment,
        codex_process_owner: Some(owner),
    })
}

async fn review_extra(
    path: &Utf8Path,
    scope: &BTreeSet<String>,
    step: &Step,
    review: Reviewer<'_>,
    token: &CancellationToken,
) -> Result<Option<[u8; 32]>> {
    let extra = GitRepo::extra_changes(path, scope)?;
    if let Some(change) = &extra {
        validate_changed_files_for_step(step, &change.paths)?;
        ensure!(
            redact_secrets(&change.diff) == change.diff && !change.diff.contains("```"),
            "Cannot show the complete extra diff safely."
        );
        request_review(
            "Review extra changes",
            format!("Approve the repair including the following changes outside the original paths, or close to decline.\n\n```diff\n{}\n```", change.diff),
            review, token,
        ).await?;
    }
    let reviewed = extra.map(|change| change.digest);
    ensure!(
        GitRepo::extra_changes(path, scope)?.map(|change| change.digest) == reviewed,
        "Repair changed after review."
    );
    Ok(reviewed)
}

fn replay_input(
    source: &ArtifactStore,
    m: &TaskMetadata,
    step: &Step,
    checkout: &Checkout,
) -> Result<String> {
    if matches!(step.tool_spec(), Some(ToolSpec::Git { .. })) {
        let input = git_step_original_patch_path(source, step);
        if input.try_exists()? {
            return Ok(fs::read_to_string(input)?);
        }
    } else if let Some(execution) = m.latest_step_execution(&step.id) {
        let dir = source.root().join(&execution.execution_dir);
        let pending = dir.join(PENDING_CONFLICT);
        if pending.try_exists()? {
            return read_json::<PendingPatchConflict>(pending)?
                .original_patch
                .context("Missing paused replay patch");
        }
        if workflow_implement_preflight_applies(step)
            && let Some(patch) = read_optional_preflight_patch(&dir.join(RETRY_PREFLIGHT_PATCH))?
        {
            return Ok(patch);
        }
    }
    if strict_read_only_step(step) && workflow_lifecycle_refresh_applies(step) {
        return read_durable_task_patch(source);
    }
    isolated(&GitRepo::require(&m.target)?, m.id, |path| {
        crate::git::recovery::restore(path, &checkout.directory)?;
        ensure!(
            GitRepo::conflicted_paths_at(path)?.is_empty(),
            "Missing original patch for conflicted checkout"
        );
        GitRepo::diff_binary_without_index_mutation(path)
    })
}

#[allow(clippy::too_many_arguments)]
pub(in crate::task_runner) async fn resolve(
    runner: &TaskRunner,
    ask: &ArtifactStore,
    source: &ArtifactStore,
    original: &TaskMetadata,
    id: &str,
    control: &TaskControl,
    review: Reviewer<'_>,
    progress: Progress<'_>,
) -> Result<String> {
    let token = &control.cancellation_token;
    let repo = GitRepo::require(&original.target)?;
    let graph = original.runtime_graph().context("Missing graph")?;
    let step = graph.step(id).context("Missing Git step")?;
    let git_step = matches!(step.tool_spec(), Some(ToolSpec::Git { .. }));
    let checkout = Checkout::load(source, original, &repo)?;
    let patch = replay_input(source, original, step, &checkout)?;
    let validate = || -> Result<()> {
        checkout.validate(original)?;
        ensure!(
            patch == replay_input(source, original, step, &checkout)?,
            "Saved replay input changed"
        );
        Ok(())
    };
    let scope = GitRepo::patch_touched_paths_from_text(&patch);
    ensure!(!scope.is_empty(), "No saved Git patch scope");
    let head = repo.head_sha()?;
    let name = format!("run-{}", Uuid::new_v4());
    let path = repo.create_worktree(original.id, &name)?;
    let result = async {
        progress("Verifying");
        GitRepo::ensure_head_at(&path, &head, "Fix Git replay")?;
        let (apply, conflicts) =
            GitRepo::replay_patch_at(&path, &head, ReplayPatch::Text(&patch), &scope)?;
        if apply.success {
            validate_workflow_conflict_resolution(&path, &head, &scope)?;
            validate()?;
            ensure!(
                repo.head_sha()? == head
                    && !token.is_cancelled()
                    && serde_json::to_value(source.read_metadata()?)?
                        == serde_json::to_value(original)?,
                "Saved Git input or target changed during replay"
            );
            if workflow_implement_preflight_applies(step)
                || (strict_read_only_step(step)
                    && !git_step
                    && read_durable_task_patch(source)? != patch)
            {
                let mut next = original.clone();
                next.step_mut(id)?.reset_for_resume();
                next.set_status(TaskStatus::Stopped);
                publish(
                    source,
                    source,
                    original,
                    &next,
                    &repo,
                    &head,
                    token,
                    Some(&patch),
                    None,
                    validate,
                )?;
            }
            return Ok(format!(
                "The saved patch now replays cleanly against {head}. Changed paths: {scope:?}"
            ));
        }
        progress("Fixing");
        ensure!(
            !conflicts.is_empty(),
            "Git rejected the saved patch without identifiable conflicts."
        );
        let (stage, mut m) = stage_task(ask, source, original)?;
        let settings = load_graph_execution_settings(&repo.root, &source.storage_base()?)?;
        let cwd = mirrored_task_process_cwd(&repo.root, &path, &m.target)?;
        let options = execution_options(settings, &m, &cwd)?;
        stage.set_task_status(&mut m, TaskStatus::Running)?;
        mark_step_running(&stage, &mut m, step, &path, None)?;
        stage.write_execution_patch_file(id, "original.patch", &patch)?;
        ensure!(!token.is_cancelled(), "Fix cancelled");
        let outcome = if git_step {
            runner
                .run_git_conflict_resolution(
                    step,
                    &graph,
                    &stage,
                    &mut m,
                    &path,
                    &cwd,
                    &head,
                    &conflicts,
                    &scope,
                    Some(&patch),
                    &apply.stderr,
                    None,
                    control,
                    &options,
                )
                .await?
        } else if workflow_implement_preflight_applies(step) {
            runner
                .run_implement_preflight_conflict_resolution(
                    step,
                    &graph,
                    &stage,
                    &mut m,
                    &path,
                    &cwd,
                    &head,
                    &conflicts,
                    &scope,
                    &patch,
                    &apply.stderr,
                    None,
                    control,
                    &options,
                )
                .await?
        } else {
            runner
                .run_worktree_refresh_conflict_resolution(
                    step,
                    &graph,
                    &stage,
                    &mut m,
                    &path,
                    &cwd,
                    &head,
                    &conflicts,
                    &scope,
                    &patch,
                    &apply.stderr,
                    None,
                    control,
                    &options,
                )
                .await?
        };
        ensure!(
            outcome.resolution.resolved,
            "The resolver could not verify a resolution. {}",
            outcome.resolution.summary
        );
        validate_resolved_index(&path, &head)?;
        let reviewed = review_extra(&path, &scope, step, review, token).await?;
        progress("Verifying");
        let guard = ReadOnlyWorktreeGuard::capture(&path)?;
        let (checks, timeout_step) = match step.tool_spec() {
            Some(ToolSpec::Git {
                tests_step,
                commands,
            }) => (
                options
                    .run_options
                    .run_test_commands_for_step(tests_step)
                    .unwrap_or(commands),
                graph.step(tests_step).unwrap_or(step),
            ),
            _ => {
                // A resolver can change code after Tests already completed.
                let tests = workflow_tests_step(&graph).unwrap_or(step);
                (configured_tests(tests, &m), tests)
            }
        };
        let paths = GitRepo::patch_touched_paths_from_text(&guard.baseline_patch);
        let changes = format!("{}\n\nChanged paths: {paths:?}", outcome.resolution.summary);
        let tests = run_test_commands(
            &cwd,
            checks,
            token,
            &options.project_environment,
            TestRunOptions::workflow(step_timeout_or_default(timeout_step)),
            |_| Ok(()),
        )
        .await
        .with_context(|| format!("Git verification failed for {changes}"))?;
        validate_resolved_index(&path, &head)?;
        ensure!(
            tests.passed
                && guard
                    .detect_warning("Fix Git verification", id, 1)?
                    .is_none()
                && GitRepo::extra_changes(&path, &scope)?.map(|e| e.digest) == reviewed,
            "Git resolution failed verification.\n\nAttempted resolution: {changes}\n\n{}",
            checks_summary(&tests)
        );
        m.step_mut(id)?.worktree = None;
        if git_step {
            record_git_conflict_resolution_checkpoint(
                &stage,
                &mut m,
                step,
                &path,
                &outcome.resolution,
                &conflicts,
            )?;
            m.step_mut(id)?
                .mark_blocked("conflict resolution blocked the workflow".into());
            m.set_status(TaskStatus::Blocked);
            ensure!(
                matches!(
                    actionable_blocked_task_recovery(&stage, &m),
                    Some(ActionableBlockedTaskRecovery::Checkpoint {
                        presentation: UserQuestionPresentation::GitConflictResolution { .. },
                        ..
                    })
                ),
                "Missing resolution continuation"
            );
        } else {
            m.step_mut(id)?.reset_for_resume();
            m.set_status(TaskStatus::Stopped);
            if workflow_implement_preflight_applies(step) {
                let retry = stage
                    .latest_execution(id)?
                    .root()
                    .join(RETRY_PREFLIGHT_PATCH);
                // mark_step_running copied the old preflight input to this private
                // execution. Resume must carry forward the verified resolution.
                crate::artifacts::remove_file_if_exists(&retry)?;
                crate::artifacts::write_atomic_text(retry, &guard.baseline_patch)?;
                m.step_mut(id)?.retry_state.delivery_rework_execution = None;
            }
        }
        let temp = tempfile::Builder::new()
            .prefix("blocked-worktree-")
            .tempdir_in(source.root())?;
        let next = utf8_path_buf(temp.path().to_owned(), "verified resolution")?;
        ensure!(
            crate::git::recovery::capture_files(&path, &next)?.trim() == head,
            "Resolution HEAD changed during capture"
        );
        let mut recovery = checkout.saved.clone();
        recovery.folder = next.join("files");
        if !recovery.steps.iter().any(|s| s == id) {
            recovery.steps.push(id.to_owned());
        }
        m.worktree_recovery = Some(recovery);
        m.parent_subtask.clone_from(&original.parent_subtask);
        let _verified = temp.keep();
        publish(
            source,
            &stage,
            original,
            &m,
            &repo,
            &head,
            token,
            (!git_step).then_some(guard.baseline_patch.as_str()),
            None,
            validate,
        )?;
        Ok(format!(
            "Resolved and verified the saved patch against {head}. {changes}\n\n{}",
            checks_summary(&tests)
        ))
    }
    .await;
    repo.discard_restore_destination(&path, original.id, &name)?;
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fix_publication_rolls_back_execution_history_and_patch_before_retry() -> Result<()> {
        let (_temp, target) = crate::test_support::temp_git_repo();
        let repo = GitRepo::require(&target)?;
        let head = repo.head_sha()?;
        let original = TaskMetadata::new("test", target.clone(), None, TaskKind::Workflow, 1);
        let source = ArtifactStore::create(&target, &original)?;
        let stage = ArtifactStore::create(source.root(), &original)?;
        source.write_final_patch("original")?;
        let mut next = original.clone();
        next.record_step_execution_start("git", 1, OffsetDateTime::now_utc());
        next.record_step_execution_start("git_conflict_resolution", 1, OffsetDateTime::now_utc());
        for e in &next.step_executions {
            fs::create_dir(stage.root().join(&e.execution_dir))?;
        }
        let history = Utf8PathBuf::from("record");
        fs::write(stage.root().join(&history), "history")?;
        let commit = |candidate: &TaskMetadata| {
            publish(
                &source,
                &stage,
                &original,
                candidate,
                &repo,
                &head,
                &CancellationToken::new(),
                Some("verified"),
                Some(history.clone()),
                || Ok(()),
            )
        };
        let mut invalid = next.clone();
        invalid.id = Uuid::new_v4();
        assert!(commit(&invalid).is_err());
        assert_eq!(read_durable_task_patch(&source)?, "original");
        assert!(!source.root().join(&history).try_exists()?);
        for e in &next.step_executions {
            assert!(!source.root().join(&e.execution_dir).try_exists()?);
        }
        commit(&next)?;
        assert_eq!(read_durable_task_patch(&source)?, "verified");
        assert_eq!(source.read_metadata()?.step_executions.len(), 2);
        Ok(())
    }

    #[test]
    fn fix_interrupted_publication_restores_patch_history_and_head_before_retry() -> Result<()> {
        let (_temp, target) = crate::test_support::temp_git_repo();
        let repo = GitRepo::require(&target)?;
        let mut original = TaskMetadata::new("test", target.clone(), None, TaskKind::Workflow, 1);
        original.record_step_execution_start("tests", 1, OffsetDateTime::now_utc());
        let source = ArtifactStore::create(&target, &original)?;
        let stage = ArtifactStore::create(source.root(), &original)?;
        source.write_final_patch("original")?;
        let original_head = repo.head_sha()?;
        let reference = format!("refs/forgra/recovery/{}", original.id);
        crate::git::run_git_status_at(&target, ["update-ref", &reference, &original_head])?;
        crate::git::run_git_status_at(&target, ["commit", "--allow-empty", "-m", "advance"])?;
        let head = repo.head_sha()?;
        let mut next = original.clone();
        next.record_step_execution_start("rework-1", 1, OffsetDateTime::now_utc());
        let execution = &next.step_executions[1].execution_dir;
        let tests = &original.step_executions[0].execution_dir;
        fs::create_dir(stage.root().join(execution))?;
        fs::create_dir(stage.root().join(tests))?;
        fs::create_dir(source.root().join(tests))?;
        let history = Utf8Path::new(tests).join("test-rework-0001.json");
        let record = crate::artifacts::TestRework {
            index: 1,
            tests_step: "tests".into(),
            implement_step: "rework-1".into(),
            feedback: String::new(),
            automatic: false,
            tests: serde_json::json!({"passed":false, "summary":"failed", "commands":[]}),
            requested_at: OffsetDateTime::now_utc(),
        };
        crate::artifacts::write_json(stage.root().join(&history), &record)?;
        next.worktree_recovery = Some(BlockedWorktreeRecovery {
            folder: source.root().join("blocked-worktree-next/files"),
            steps: vec!["rework-1".into()],
            pending_release: None,
            release_step: None,
            restore_in_progress: false,
            restore_step: None,
        });
        let commit = || {
            publish(
                &source,
                &stage,
                &original,
                &next,
                &repo,
                &head,
                &CancellationToken::new(),
                Some("replacement"),
                Some(history.clone()),
                || Ok(()),
            )
        };
        let metadata = source.metadata_path();
        let fault = crate::artifacts::set_before_persist_fault_hook(move |path| {
            assert_ne!(path, metadata.as_std_path(), "interrupted before commit");
            Ok(())
        });
        assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(commit)).is_err());
        drop(fault);
        assert!(source.fix_publication_pending()?);
        assert_eq!(read_durable_task_patch(&source)?, "replacement");
        let protected = || crate::git::run_git_at(&target, ["rev-parse", &reference]);
        assert_eq!(protected()?.trim(), original_head);
        let reopened = ArtifactStore::open(&target, original.id)?;
        let owner = reopened.acquire_execution_lock()?;
        assert!(!reopened.fix_publication_pending()?);
        assert_eq!(read_durable_task_patch(&reopened)?, "original");
        assert_eq!(protected()?.trim(), original_head);
        assert!(stage.root().join(execution).is_dir());
        assert!(stage.root().join(&history).is_file());
        // A failed ref handoff after commit must roll forward on restart.
        let ref_lock = target.join(".git").join(format!("{reference}.lock"));
        fs::write(&ref_lock, "")?;
        assert!(commit().is_err());
        assert!(source.fix_publication_pending()?);
        assert_eq!(source.read_metadata()?.step_executions.len(), 2);
        assert_eq!(protected()?.trim(), original_head);
        assert_eq!(
            crate::git::run_git_at(
                &target,
                ["rev-parse", &format!("refs/forgra/fix/{}", original.id)]
            )?
            .trim(),
            head
        );
        drop(owner);
        fs::remove_file(ref_lock)?;
        let _owner = reopened.acquire_execution_lock()?;
        assert!(!reopened.fix_publication_pending()?);
        assert_eq!(protected()?.trim(), head);
        assert_eq!(read_durable_task_patch(&reopened)?, "replacement");
        assert!(reopened.root().join(execution).is_dir());
        assert!(reopened.root().join(history).is_file());
        Ok(())
    }

    #[test]
    fn fix_snapshot_copies_link_without_following_its_target() -> Result<()> {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let source = root.join("source");
        let dest = root.join("dest");
        fs::create_dir_all(source.join("files"))?;
        let link = source.join("files/link");
        #[cfg(unix)]
        std::os::unix::fs::symlink("missing", &link)?;
        #[cfg(windows)]
        if let Err(error) = std::os::windows::fs::symlink_file("missing", &link) {
            if error.raw_os_error() == Some(1314) {
                return Ok(());
            }
            return Err(error.into());
        }
        let digest = snapshot_digest(&source, &BTreeSet::new(), Some(&dest))?;
        assert_eq!(
            fs::read_link(dest.join("files/link"))?,
            std::path::Path::new("missing")
        );
        assert_eq!(digest, snapshot_digest(&dest, &BTreeSet::new(), None)?);
        Ok(())
    }
}
