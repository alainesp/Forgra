use super::*;
use crate::artifacts::write_atomic_text_noclobber;
use crate::diagnostic::{Origin, evidence};
use crate::launch_manifest::{
    TuiLaunchManifest, read_tui_launch_manifest, tui_launch_manifest_path,
};
use anyhow::ensure;
use tokio_util::sync::CancellationToken;

pub(super) mod repair;

pub(crate) const REPORT: &str = "fix-report.md";
const REPAIR: &str = "fix-repair.md";

pub(crate) fn repair_pending(root: &Utf8Path) -> bool {
    root.join(REPAIR).is_file() && !root.join(REPORT).exists()
}

#[derive(Debug, Clone)]
pub(crate) struct Review {
    pub title: &'static str,
    pub markdown: String,
    pub approve: mpsc::Sender<()>,
}

type Reviewer<'a> = &'a (dyn Fn(Review) + Sync);

async fn request_review(
    title: &'static str,
    markdown: String,
    review: Reviewer<'_>,
    token: &CancellationToken,
) -> Result<()> {
    let (approve, mut answer) = mpsc::channel(1);
    review(Review {
        title,
        markdown,
        approve,
    });
    tokio::select! {
        _ = token.cancelled() => bail!("Fix cancelled"),
        result = answer.recv() => result.context("Review declined. The original snapshot was preserved."),
    }
}

pub(crate) async fn finish(
    base: &Utf8Path,
    attempt: Uuid,
    origin: Origin,
    target: &Utf8Path,
    control: &TaskControl,
    progress: impl Fn(&'static str) + Sync,
    review: Reviewer<'_>,
) -> Result<()> {
    let token = &control.cancellation_token;
    let ask = ArtifactStore::open(base, attempt)?;
    let marker = ask.root().join("fix-source.json");
    if !marker.try_exists()? {
        return Ok(());
    }
    let _attempt_lock = ask.acquire_execution_lock()?;
    let (requested, version): (Origin, OffsetDateTime) = read_json(marker)?;
    let diagnostic = ask.read_metadata()?;
    ensure!(
        requested == origin && crate::diagnostic::origin(&diagnostic) == Some(origin),
        "Investigation changed"
    );
    let source = ArtifactStore::open(base, origin.source)?;
    if ask.root().join(REPORT).try_exists()? {
        return copy_report(&ask, &source);
    }
    let _lock = source
        .try_acquire_execution_lock()?
        .context("Source is busy")?;
    if ask.root().join(REPAIR).try_exists()? {
        return interrupted_report(&ask, &source, origin);
    }
    let (m, item) = origin.validate(base, target)?;
    ensure!(
        version == m.updated_at,
        "Source changed during investigation"
    );
    let analysis = if diagnostic.status == TaskStatus::Completed {
        ask.read_markdown_artifact("ask").ok()
    } else {
        None
    };
    let facts = evidence(base, &m, item.as_ref());
    ensure!(!token.is_cancelled(), "Fix cancelled");
    ensure!(
        write_atomic_text_noclobber(ask.root().join(REPAIR), &redact_secrets(&facts))?,
        "Fix recovery already started"
    );
    let outcome = if let Some(id) = origin.item {
        format!(
            "Delivery remains under queue control. Open Queue for {id} to review the failure before retrying."
        )
    } else {
        progress("Fixing");
        let runner = TaskRunner::new(
            crate::workflows::built_in_registry()?,
            HarnessAdapterMap::real(),
        );
        let result = recover(&runner, &ask, &source, &m, control, review, &progress).await;
        let result = result.and_then(|summary| {
            ensure!(!token.is_cancelled(), "Fix cancelled");
            let current = source.read_metadata()?;
            let graph = TaskRunner::validated_resume_graph(&source, &current)?;
            ensure!(
                actionable_blocked_task_recovery(&source, &current).is_some()
                    || (matches!(current.status, TaskStatus::Failed | TaskStatus::Stopped)
                        && graph.steps().iter().any(|step| {
                            current.step(&step.id).is_some()
                                && should_run_step(&current, &step.id, None)
                        })),
                "Missing verified continuation"
            );
            Ok((current, summary))
        });
        match result {
            Ok((current, summary)) => {
                crate::artifacts::write_atomic_text(
                    source.root().join("fix-ready.json"),
                    &serde_json::to_string(&(current.id, current.updated_at))?,
                )?;
                progress("Ready to resume");
                format!("Ready to resume. {summary} Select Resume to continue.")
            }
            Err(error) => format!("Automatic recovery could not be verified. {error:#}"),
        }
    };
    let (actions, fallback) = if origin.item.is_some() {
        (
            "Shift+F Try Again | Q Open Queue | Ask follow-up | Esc Close",
            "Explain was unavailable. The root cause is uncertain. Review the recorded evidence before trying again.",
        )
    } else {
        (
            "Ask follow-up | Esc Close",
            "Explain was unavailable. The root cause is uncertain. Review the recorded evidence.",
        )
    };
    let report = format!(
        "{actions}\n\n# Fix investigation for {}\n\n## Repair, verification and next actions\n\n{outcome}\n\n## Failure and supporting evidence\n\n{facts}\n\n## Likely cause and remaining blockers\n\n{}",
        m.id,
        analysis.as_deref().unwrap_or(fallback)
    );
    save_report(&ask, &source, &report)
}

type Progress<'a> = &'a (dyn Fn(&'static str) + Sync);

pub(super) async fn recover(
    runner: &TaskRunner,
    ask: &ArtifactStore,
    source: &ArtifactStore,
    original: &TaskMetadata,
    control: &TaskControl,
    review: Reviewer<'_>,
    progress: Progress<'_>,
) -> Result<String> {
    use ActionableBlockedTaskRecovery::*;
    ensure!(
        original.automatic_split_recovery().is_none(),
        "Use Resume in the owning TUI to recover the automatic Plan split"
    );
    ensure!(
        !original.in_plan_group(),
        "Use the Plan group recovery actions"
    );
    let token = &control.cancellation_token;
    let base = source.storage_base()?;
    ensure!(
        evaluate_task_dependencies(&base, original).is_satisfied(),
        "Resolve the blocking dependency first."
    );
    let graph = TaskRunner::validated_resume_graph(source, original)?;
    let mut m = original.clone();
    let retry_capture = m.status == TaskStatus::Blocked
        && m.worktree_recovery.is_none()
        && m.worktree_recovery_error.is_some();
    if retry_capture {
        ensure!(
            !token.is_cancelled()
                && single_retained_worktree(&m).is_some()
                && serde_json::to_value(source.read_metadata()?)? == serde_json::to_value(&m)?,
            "Cannot verify the retained checkout for capture."
        );
        let repo = GitRepo::require(&m.target)?;
        blocked_worktree::save_and_release(source, &mut m, &repo)?;
    }
    if retry_capture
        || m.worktree_recovery.as_ref().is_some_and(|s| {
            s.restore_in_progress
                || s.pending_release.is_some()
                || m.worktree_recovery_error.is_some()
        })
    {
        progress("Verifying");
        reconcile_snapshot(source, &m, token)?;
        m = source.read_metadata()?;
    }
    // Failed runs can retain a live checkout. Classify their evidence using
    // the same step and checkpoint rules without changing the saved status.
    let mut paused = m.clone();
    paused.status = TaskStatus::Blocked;
    let action = preflight_recovery(source, &m, &graph)?
        .or_else(|| actionable_blocked_task_recovery(source, &paused));
    let result = match action {
        Some(
            GitConflictRecovery { step_id }
            | StaleHeadReplay { step_id }
            | LifecycleRefreshReplayFailure { step_id },
        ) => repair::resolve(runner, ask, source, &m, &step_id, control, review, progress).await,
        Some(PatchCaptureCleanup { .. }) if m.status == TaskStatus::Blocked => {
            cleanup(source, &m, review, token, progress)
                .await
                .map(str::to_owned)
        }
        Some(Checkpoint { step_id, .. }) => {
            verify_saved_tests(&base, source, &m, &step_id, control, progress).await
        }
        Some(LiveAnswerChannelClosed { .. }) => {
            bail!("Use Resume to reopen the interrupted conversation.")
        }
        _ => {
            progress("Verifying");
            if m.worktree_recovery.is_some() {
                restore_patch(source, &m)?;
            }
            let summary = if !tui_launch_manifest_path(source.root()).try_exists()? {
                restore_manifest(source, &m, token)?;
                "Reconstructed the missing launch manifest and verified the saved continuation."
                    .to_owned()
            } else {
                ensure!(
                    m.status == TaskStatus::Blocked
                        && m.worktree_recovery.is_some()
                        && matches!(action, Some(PreExecution | Dependency)),
                    "Review the existing continuation."
                );
                "Restored and verified the saved checkout in isolation.".to_owned()
            };
            ensure!(
                serde_json::to_value(source.read_metadata()?)? == serde_json::to_value(&m)?,
                "Source changed during verification"
            );
            Ok(summary)
        }
    };
    if let Err(error) = &result
        && !source.fix_publication_pending()?
    {
        repair::retain_attempt(ask, &m)
            .with_context(|| format!("{error:#}\n\nCould not retain the repair execution"))?;
    }
    result
}

// A failed Implement preflight is distinct from a rejected implementation.
// Only Fix can rehearse the saved replay without answering a checkpoint.
fn preflight_recovery(
    store: &ArtifactStore,
    metadata: &TaskMetadata,
    graph: &WorkflowGraph,
) -> Result<Option<ActionableBlockedTaskRecovery>> {
    for saved in &metadata.steps {
        if !matches!(saved.status, StepStatus::Blocked | StepStatus::Failed)
            || !graph
                .step(&saved.id)
                .is_some_and(workflow_implement_preflight_applies)
            || saved.retry_state.conflict_review.is_some()
            || saved.pending_question.is_some()
        {
            continue;
        }
        let Some(execution) = metadata.latest_step_execution(&saved.id) else {
            continue;
        };
        let dir = store.root().join(&execution.execution_dir);
        let error = saved
            .error
            .as_deref()
            .unwrap_or_default()
            .to_ascii_lowercase();
        if (error.contains("implementation preflight patch replay failed")
            || error.contains("implementation preflight conflict-resolution")
            || error.contains("conflicts remain after ai resolution attempt"))
            && (dir.join(PENDING_CONFLICT).try_exists()?
                || dir.join(RETRY_PREFLIGHT_PATCH).try_exists()?)
        {
            return Ok(Some(ActionableBlockedTaskRecovery::GitConflictRecovery {
                step_id: saved.id.clone(),
            }));
        }
    }
    Ok(None)
}

// A failed preparation has no runnable launch manifest or agent execution.
pub(crate) fn local_attempt(
    base: &Utf8Path,
    input: WorkflowInput,
    options: &TaskOptions,
    error: &anyhow::Error,
) -> Result<TaskOutcome> {
    let graph = crate::workflows::built_in_registry()?
        .require("ask")?
        .graph(&input)?;
    let mut m = TaskMetadata::new(
        "ask",
        input.target.clone(),
        Some(input),
        TaskKind::Workflow,
        1,
    );
    options.apply_to_fresh_metadata(&mut m)?;
    m.steps = graph
        .steps()
        .iter()
        .map(StepTaskMetadata::pending)
        .collect();
    m.prompt_snapshot = Some(Box::new(PromptCatalog::compiled_ask_snapshot()?));
    m.graph = Some(graph);
    m.step_mut("ask")?.error = Some(redact_secrets(&format!("{error:#}")));
    m.set_status(TaskStatus::Blocked);
    crate::diagnostic::validate_graph(&m)?;
    let store = ArtifactStore::create(base, &m)?;
    Ok(TaskOutcome::from_store(&store, &m))
}

pub(crate) fn preparation_report(
    base: &Utf8Path,
    attempt: Uuid,
    source: &TaskMetadata,
    facts: &str,
) -> Result<()> {
    let ask = ArtifactStore::open(base, attempt)?;
    let diagnostic = ask.read_metadata()?;
    let reason = diagnostic
        .steps
        .iter()
        .find_map(|s| s.error.as_deref())
        .or(diagnostic.dependency_blocker.as_deref())
        .unwrap_or("The cause is uncertain.");
    let advice = if crate::diagnostic::origin(&diagnostic).is_some_and(|o| o.item.is_some()) {
        "Review the blocker and try again."
    } else {
        "Review the blocker."
    };
    save_report(
        &ask,
        &ArtifactStore::open(base, source.id)?,
        &format!(
            "# Fix investigation for {}\n\nExplain was blocked during preparation. {reason}\n\nNo repair or verification ran. {advice}\n\n## Failure and supporting evidence\n\n{facts}",
            source.id
        ),
    )
}

fn save_report(ask: &ArtifactStore, source: &ArtifactStore, text: &str) -> Result<()> {
    let report = redact_secrets(text);
    ensure!(
        write_atomic_text_noclobber(ask.root().join(REPORT), &report)?
            || fs::read_to_string(ask.root().join(REPORT))? == report,
        "Attempt already has a different report"
    );
    copy_report(ask, source)
}

fn copy_report(ask: &ArtifactStore, source: &ArtifactStore) -> Result<()> {
    let report = fs::read_to_string(ask.root().join(REPORT))?;
    let path = source.root().join(format!("fix-{}.md", ask.task_id()));
    ensure!(
        write_atomic_text_noclobber(&path, &report)? || fs::read_to_string(path)? == report,
        "Source already has a different report"
    );
    Ok(())
}

fn interrupted_report(ask: &ArtifactStore, source: &ArtifactStore, origin: Origin) -> Result<()> {
    let facts = fs::read_to_string(ask.root().join(REPAIR))?;
    let action = if origin.item.is_some() {
        "Resume or Try Again"
    } else {
        "Resume"
    };
    save_report(
        ask,
        source,
        &format!(
            "# Fix investigation for {}\n\nFix was interrupted during repair or verification. The result is uncertain. No request was resent. Review the saved task and any pending approval before choosing {action}.\n\n## Failure and supporting evidence\n\n{facts}",
            source.task_id()
        ),
    )
}

// Only the workspace owner reconciles abandoned attempts. Never re-enter an
// adapter or repeat an approval when the outcome of a request is unknown.
pub(crate) fn reconcile_attempt(base: &Utf8Path, m: &TaskMetadata) -> Result<bool> {
    let Some(origin) = crate::diagnostic::origin(m) else {
        return Ok(false);
    };
    let root = crate::artifacts::task_root(base, m.id);
    let source_root = crate::artifacts::task_root(base, origin.source);
    if !root.join("fix-source.json").try_exists()?
        || !source_root.try_exists()?
        || source_root.join(format!("fix-{}.md", m.id)).try_exists()?
        || !(root.join(REPORT).try_exists()? || root.join(REPAIR).try_exists()?)
    {
        return Ok(false);
    }
    let ask = ArtifactStore::open(base, m.id)?;
    let Some(_owner) = ask.try_acquire_execution_lock()? else {
        return Ok(false);
    };
    let source = ArtifactStore::open(base, origin.source)?;
    let Some(_source_owner) = source.try_acquire_execution_lock()? else {
        return Ok(false);
    };
    if root.join(REPORT).try_exists()? {
        copy_report(&ask, &source)?;
    } else {
        interrupted_report(&ask, &source, origin)?;
    }
    Ok(true)
}

pub(super) fn restore_manifest(
    store: &ArtifactStore,
    m: &TaskMetadata,
    token: &CancellationToken,
) -> Result<()> {
    ensure!(
        m.automatic_split_recovery().is_none(),
        "Use Resume in the owning TUI to recover the automatic Plan split"
    );
    ensure!(
        m.status == TaskStatus::Blocked && m.kind == TaskKind::Workflow,
        "No supported blocked continuation."
    );
    ensure!(
        m.parent_subtask.is_none()
            && m.subtasks.is_none()
            && evaluate_task_dependencies(&store.storage_base()?, m).is_satisfied(),
        "Review dependencies and serial ordering first."
    );
    ensure!(
        m.worktree_recovery_error.is_none() && m.steps.iter().all(|s| s.worktree.is_none()),
        "Review saved worktree recovery before continuing."
    );
    ensure!(
        m.step_executions.is_empty()
            && m.steps
                .iter()
                .all(|s| matches!(s.status, StepStatus::Pending | StepStatus::Skipped)),
        "Execution history requires step-specific recovery. Review the failed step and any pending decisions."
    );
    let path = tui_launch_manifest_path(store.root());
    ensure!(
        !path.try_exists()?,
        "A launch manifest already exists. Review the existing Resume action."
    );
    let graph = m.runtime_graph().context("Missing workflow graph")?;
    graph.validate()?;
    let snapshot = m
        .prompt_snapshot
        .as_ref()
        .context("Missing prompt snapshot")?;
    ensure!(
        m.input.as_ref().is_some_and(|i| i.target == m.target) && m.jobs > 0,
        "Missing or inconsistent input"
    );
    ensure!(
        m.steps.len() == graph.steps().len()
            && m.steps.iter().any(|s| s.status == StepStatus::Pending),
        "Ambiguous next step"
    );
    for step in graph.steps() {
        ensure!(m.step(&step.id).is_some(), "Missing saved step {}", step.id);
        ensure!(
            step.prompt_catalog_id.is_empty()
                || snapshot.templates.contains_key(&step.prompt_catalog_id),
            "Missing saved prompt for {}",
            step.id
        );
        validate_delivery_rework(store, m, &graph, step)?;
    }
    GitRepo::discover(&m.target)?.context("Target repository unavailable")?;
    let options = m
        .runtime_options
        .clone()
        .context("Missing runtime options")?;
    ensure!(
        options.is_serial() == m.serial && options.depends_on() == m.depends_on,
        "Inconsistent launch prerequisites"
    );
    let manifest = TuiLaunchManifest::resume_workflow(options);
    let json = serde_json::to_string_pretty(&manifest)?;
    ensure!(
        serde_json::to_value(store.read_metadata()?)? == serde_json::to_value(m)?
            && !token.is_cancelled(),
        "Source changed or Fix cancelled"
    );
    ensure!(
        write_atomic_text_noclobber(&path, &json)?,
        "Launch changed during verification"
    );
    ensure!(
        serde_json::to_value(read_tui_launch_manifest(store.root())?)?
            == serde_json::to_value(manifest)?
            && matches!(
                actionable_blocked_task_recovery(store, m),
                Some(
                    ActionableBlockedTaskRecovery::PreExecution
                        | ActionableBlockedTaskRecovery::Dependency
                )
            ),
        "Resume validation failed"
    );
    Ok(())
}

fn isolated<T>(
    repo: &GitRepo,
    id: Uuid,
    operation: impl FnOnce(&Utf8Path) -> Result<T>,
) -> Result<T> {
    let step = format!("fix-{}", Uuid::new_v4());
    let path = repo.create_worktree(id, &step)?;
    let result = operation(&path);
    repo.discard_restore_destination(&path, id, &step)?;
    result
}

pub(super) fn reconcile_snapshot(
    store: &ArtifactStore,
    m: &TaskMetadata,
    token: &CancellationToken,
) -> Result<()> {
    let saved = m
        .worktree_recovery
        .as_ref()
        .context("No recovery snapshot")?;
    let directory = blocked_worktree::saved_directory(store, saved)?;
    let digest = snapshot_digest(&directory, &BTreeSet::new(), None)?;
    // Patch size limits apply to capture, after any approved cleanup.
    verify_restore(store, m, |_| Ok(()))?;
    let mut current = store.read_metadata()?;
    ensure!(
        !token.is_cancelled()
            && snapshot_digest(&directory, &BTreeSet::new(), None)? == digest
            && serde_json::to_value(&current)? == serde_json::to_value(m)?,
        "Recovery changed during restoration."
    );
    blocked_worktree::reconcile_verified_snapshot(
        store,
        &mut current,
        &GitRepo::require(&m.target)?,
    )?;
    if current.worktree_recovery_error.is_some() {
        current.worktree_recovery_error = None;
        store.write_runtime_metadata_preserving_user_fields(&mut current)?;
    }
    Ok(())
}

pub(super) fn restore_patch(store: &ArtifactStore, m: &TaskMetadata) -> Result<Vec<u8>> {
    verify_restore(store, m, GitRepo::diff_binary_without_index_mutation)
}

fn verify_restore<T>(
    store: &ArtifactStore,
    m: &TaskMetadata,
    verify: impl FnOnce(&Utf8Path) -> Result<T>,
) -> Result<T> {
    let repo = GitRepo::require(&m.target)?;
    let saved = m
        .worktree_recovery
        .as_ref()
        .context("No saved worktree to verify.")?;
    let directory = blocked_worktree::saved_directory(store, saved)?;
    isolated(&repo, m.id, |path| {
        crate::git::recovery::restore(path, &directory)?;
        GitRepo::ensure_head_at(
            path,
            fs::read_to_string(directory.join("head"))?.trim(),
            "saved checkout",
        )?;
        verify(path)
    })
}

// A failed Tests checkpoint still belongs to the user. Reproduction must never
// answer it or write a replacement Tests artifact.
pub(super) async fn verify_saved_tests(
    base: &Utf8Path,
    store: &ArtifactStore,
    m: &TaskMetadata,
    step_id: &str,
    control: &TaskControl,
    progress: Progress<'_>,
) -> Result<String> {
    let token = &control.cancellation_token;
    let graph = m.runtime_graph().context("Missing graph")?;
    let step = graph.step(step_id).context("Missing checkpoint step")?;
    let Some(ToolSpec::RunTests { commands }) = step.tool_spec() else {
        bail!("A decision is pending. Open Resume to review it.");
    };
    let options = m
        .runtime_options
        .as_ref()
        .context("Missing saved test settings")?;
    let configured = options
        .run_test_commands_for_step(step_id)
        .unwrap_or(commands);
    let prior: RunTestsResult = serde_json::from_value(store.read_artifact(step_id)?)?;
    ensure!(
        !prior.passed && prior.commands.len() <= configured.len(),
        "Review the saved Tests decision."
    );
    let mut failed = Vec::new();
    for (result, command) in prior.commands.iter().zip(configured) {
        ensure!(
            &result.command == command,
            "Saved test commands disagree with the failed execution."
        );
        if !result.success {
            failed.push(command.clone());
        }
    }
    ensure!(!failed.is_empty(), "No failed command could be verified.");
    progress("Verifying");
    let repo = GitRepo::require(&m.target)?;
    let checkout = repair::Checkout::load(store, m, &repo)?;
    let directory = &checkout.directory;
    let settings = load_graph_execution_settings(&repo.root, base)?;
    let name = format!("run-{}", Uuid::new_v4());
    let path = repo.create_worktree(m.id, &name)?;
    let result = async {
        crate::git::recovery::restore(&path, directory)?;
        let guard = ReadOnlyWorktreeGuard::capture(&path)?;
        let cwd = mirrored_task_process_cwd(&repo.root, &path, &m.target)?;
        let env = resolve_project_environment(&cwd, &settings.harness_config.project_environment);
        ensure!(env.warning.is_none(), "Project environment could not be verified.");
        let tests = run_test_commands(
            &cwd,
            &failed,
            token,
            &env.environment,
            TestRunOptions::workflow(step_timeout_or_default(step)),
            |_| Ok(()),
        ).await?;
        GitRepo::ensure_head_at(&path, &guard.worktree_head, "Fix verification")?;
        ensure!(guard.detect_warning("Fix verification", step_id, 1)?.is_none(), "Verification changed tracked or untracked files. Discarded the rehearsal.");
        checkout.validate(m)?;
        ensure!(!token.is_cancelled(), "Fix cancelled");
        ensure!(
            serde_json::to_value(store.read_metadata()?)? == serde_json::to_value(m)?,
            "Source changed during verification"
        );
        ensure!(
            tests.passed,
            "The failed checks still reproduce.\n\n{}",
            checks_summary(&tests)
        );
        Ok(format!("The previously failed checks passed without edits. The original Tests checkpoint still requires your decision.\n\n{}", checks_summary(&tests)))
    }.await;
    repo.discard_restore_destination(&path, m.id, &name)?;
    result
}

// Only a proposal calculated from the restored index can authorize cleanup.
// Keep the old directory as a backup and swap the metadata pointer last.
pub(super) async fn cleanup(
    store: &ArtifactStore,
    m: &TaskMetadata,
    review: Reviewer<'_>,
    token: &CancellationToken,
    progress: Progress<'_>,
) -> Result<&'static str> {
    let saved = m
        .worktree_recovery
        .as_ref()
        .context("No saved snapshot for cleanup")?;
    ensure!(
        !saved.restore_in_progress && saved.pending_release.is_none(),
        "Finish interrupted worktree recovery first."
    );
    let original = blocked_worktree::saved_directory(store, saved)?;
    let repo = GitRepo::require(&m.target)?;
    progress("Verifying");
    let candidates = isolated(&repo, m.id, |path| {
        crate::git::recovery::restore(path, &original)?;
        match GitRepo::diff_binary_without_index_mutation(path) {
            Ok(_) => return Ok(BTreeSet::new()),
            Err(e) if e.is::<UntrackedPathCaptureBudgetExceeded>() => {}
            Err(e) => return Err(e),
        }
        let raw = crate::git::run_git_bytes_at(
            path,
            ["ls-files", "--others", "--exclude-standard", "-z"],
        )?;
        let paths: BTreeSet<_> = std::str::from_utf8(&raw)?
            .split_terminator('\0')
            .filter(|p| is_generated_cleanup_candidate(p))
            .map(str::to_owned)
            .collect();
        ensure!(
            !paths.is_empty(),
            "No generated files could be identified safely."
        );
        Ok(paths)
    })?;
    if candidates.is_empty() {
        return Ok("Patch capture succeeded without cleanup.");
    }
    progress("Fixing");
    let digest = snapshot_digest(&original, &candidates, None)?;
    let list = serde_json::to_string_pretty(&candidates)?;
    ensure!(
        redact_secrets(&list) == list && !list.contains("```"),
        "Cannot safely display all suspected paths."
    );
    request_review(
        "Review generated files",
        format!("Approve cleanup to omit these exact untracked files from a new snapshot. The original folder remains as a backup. Close to decline.\n\n```json\n{list}\n```"),
        review, token,
    ).await?;
    let temp = tempfile::Builder::new()
        .prefix("blocked-worktree-")
        .tempdir_in(store.root())?;
    let directory = utf8_path_buf(temp.path().to_owned(), "cleanup snapshot")?;
    progress("Verifying");
    ensure!(
        snapshot_digest(&original, &candidates, Some(&directory))? == digest,
        "Snapshot changed during cleanup"
    );
    isolated(&repo, m.id, |path| {
        crate::git::recovery::restore(path, &directory)?;
        GitRepo::diff_binary_without_index_mutation(path)?;
        Ok(())
    })?;
    ensure!(
        snapshot_digest(&original, &candidates, None)? == digest,
        "Snapshot changed during verification"
    );
    // Retain the candidate even on an uncertain metadata write.
    let _candidate = temp.keep();
    store.mutate_current_metadata(|current| {
        ensure!(
            !token.is_cancelled() && serde_json::to_value(&*current)? == serde_json::to_value(m)?,
            "Source changed or cleanup cancelled"
        );
        ensure!(
            matches!(
                actionable_blocked_task_recovery(store, current),
                Some(ActionableBlockedTaskRecovery::PatchCaptureCleanup { .. })
            ),
            "Cleanup no longer applicable"
        );
        let folder = directory.join("files");
        current
            .worktree_recovery
            .as_mut()
            .context("Missing snapshot")?
            .folder = folder.clone();
        for step in &mut current.steps {
            if let Some(error) = &mut step.error {
                *error = error.replace(saved.folder.as_str(), folder.as_str());
            }
        }
        Ok(true)
    })?;
    Ok(
        "Omitted the approved generated files from a new snapshot and verified patch capture. The original snapshot is retained.",
    )
}

pub(super) fn is_generated_cleanup_candidate(path: &str) -> bool {
    if path.starts_with("generated-") {
        return true;
    }
    let components: Vec<&str> = path.split('/').collect();
    if components.len() < 2 {
        return false;
    }
    let directories = &components[..components.len() - 1];
    if directories.iter().any(|component| {
        matches!(
            *component,
            "CMakeFiles" | "__pycache__" | "node_modules" | "target" | "build" | "dist"
        )
    }) {
        return true;
    }
    let mut seen_out = false;
    for component in directories {
        if *component == "out" {
            seen_out = true;
        } else if seen_out && component.starts_with("build-") {
            return true;
        }
    }
    false
}

fn snapshot_digest(
    source: &Utf8Path,
    omit: &BTreeSet<String>,
    destination: Option<&Utf8Path>,
) -> Result<String> {
    use sha2::{Digest, Sha256};
    let mut digest = Sha256::new();
    digest.update(serde_json::to_vec(omit)?);
    let mut pending = BTreeSet::from([Utf8PathBuf::new()]);
    let mut matched = 0;
    while let Some(relative) = pending.pop_first() {
        let path = source.join(&relative);
        let meta = fs::symlink_metadata(&path)?;
        let name = relative.as_str().replace('\\', "/");
        digest.update(serde_json::to_vec(&name)?);
        if meta.is_symlink() {
            ensure!(name.starts_with("files/"), "Invalid snapshot link");
            digest.update(b"link");
            digest.update(serde_json::to_vec(
                fs::read_link(&path)?.as_os_str().as_encoded_bytes(),
            )?);
            if let Some(root) = destination {
                crate::git::recovery::copy_entry(&path, &root.join(&relative))?;
            }
        } else if meta.file_type().is_dir() {
            digest.update(b"directory");
            if let Some(root) = destination {
                fs::create_dir_all(root.join(&relative))?;
            }
            for entry in fs::read_dir(&path)? {
                let name = entry?
                    .file_name()
                    .into_string()
                    .map_err(|_| anyhow!("Invalid snapshot path"))?;
                ensure!(!name.contains('\\'), "Unsupported path in snapshot");
                pending.insert(relative.join(name));
            }
        } else {
            ensure!(
                meta.file_type().is_file(),
                "Unsupported snapshot entry {relative}"
            );
            digest.update(b"file");
            let mut hash = Sha256::new();
            io::copy(&mut fs::File::open(&path)?, &mut hash)?;
            digest.update(hash.finalize());
            if name
                .strip_prefix("files/")
                .is_some_and(|p| omit.contains(p))
            {
                matched += 1;
            } else if let Some(root) = destination {
                let dest = root.join(&relative);
                crate::artifacts::copy_file_atomic(&path, &dest)?;
                fs::set_permissions(dest, meta.permissions())?;
            }
        }
    }
    ensure!(
        matched == omit.len(),
        "Generated files changed before approval"
    );
    Ok(format!("{:x}", digest.finalize()))
}

fn checks_summary(tests: &RunTestsResult) -> String {
    let mut summary = tests.summary.clone();
    for command in &tests.commands {
        summary.push_str(&format!(
            "\n- {} `{}` (exit {})",
            if command.success { "Passed" } else { "Failed" },
            command.command.join(" "),
            command
                .status_code
                .map_or_else(|| "unavailable".to_owned(), |code| code.to_string())
        ));
        if !command.success {
            for output in [&command.stdout, &command.stderr] {
                if !output.trim().is_empty() {
                    summary.push_str("\n\n");
                    summary.push_str(&crate::diagnostic::log_excerpt(output));
                }
            }
        }
    }
    summary
}

#[cfg(test)]
mod cleanup_tests {
    use super::is_generated_cleanup_candidate;
    use super::*;
    use crate::artifacts::{
        BlockedWorktreeRecovery, StepStatus, StepTaskMetadata, TaskKind, TaskMetadata, TaskStatus,
        utf8_path_buf,
    };
    use crate::git::GitRepo;
    use crate::workflows::types::{
        HarnessKind, ImplementationResult, PermissionPosture, RunTestsResult, Step, StepMode,
        TestCommandResult, ToolSpec, WorkflowGraph,
    };

    #[test]
    fn cleanup_matches_generated_directory_components() {
        for path in [
            "generated-report.txt",
            "target/debug/app.o",
            "dist/bundle.js",
            "build/output.bin",
            "node_modules/pkg/index.js",
            "__pycache__/mod.pyc",
            "SIMDLib/generate/pkware_securezip/out/build-clang/CMakeFiles/obj.o",
            "foo/out/build-clang/main.o",
            "src/nested/target/debug/lib.rlib",
            "a/b/node_modules/left-pad/index.js",
            "deep/CMakeFiles/CMakeCache.txt",
            "out/build-release/nested/file.o",
        ] {
            assert!(is_generated_cleanup_candidate(path), "{path}");
        }
    }

    #[test]
    fn cleanup_ignores_source_files_and_filename_components() {
        for path in [
            "src/build_helpers.rs",
            "foo/out/build-clang-config.txt",
            "src/main.rs",
            "build",
            "target",
            "notes/distribution.md",
            "src/outside/build-clang/main.c",
            "rebuild/file.txt",
            "mybuild/file.o",
        ] {
            assert!(!is_generated_cleanup_candidate(path), "{path}");
        }
    }

    #[tokio::test]
    async fn cleanup_rehearses_approved_generated_omission_from_over_budget_snapshot() -> Result<()>
    {
        let (_temp, target) = crate::test_support::temp_git_repo();
        let implement = Step::harness::<ImplementationResult>(
            "implement",
            HarnessKind::FakeCodex,
            "workflow.plan_implement_review.implement",
            Vec::new(),
            StepMode::Mutating,
            Duration::from_secs(1),
            PermissionPosture::WorkspaceWrite,
        )?
        .with_harness_role(HarnessRole::WorkflowImplement);
        let mut metadata = TaskMetadata::new("single", target.clone(), None, TaskKind::Workflow, 1);
        metadata.status = TaskStatus::Blocked;
        metadata.set_test_graph(WorkflowGraph::new(vec![implement.clone()])?);
        let mut step_meta = StepTaskMetadata::pending(&implement);
        step_meta.status = StepStatus::Blocked;
        step_meta.error = Some(
            "patch capture rejected 800 non-ignored untracked paths totaling 32000 UTF-8 bytes; the limit is 24576 bytes; first 10 sorted paths: out/build-clang/CMakeFiles/file-0000.o".into(),
        );
        metadata.steps = vec![step_meta];
        let store = ArtifactStore::create(&target, &metadata)?;
        let repo = GitRepo::require(&target)?;
        let worktree = repo.create_worktree(metadata.id, TASK_WORKTREE_STEP_ID)?;
        let generated = worktree.join("out/build-clang/CMakeFiles");
        fs::create_dir_all(&generated)?;
        for index in 0..800 {
            fs::write(generated.join(format!("file-{index:04}.o")), "x")?;
        }
        let source_file = worktree.join("src/build_helpers.rs");
        fs::create_dir_all(source_file.parent().unwrap())?;
        fs::write(&source_file, "pub fn helper() {}\n")?;
        let snapshot = tempfile::Builder::new()
            .prefix("blocked-worktree-")
            .tempdir_in(store.root())?;
        let directory = utf8_path_buf(snapshot.path().to_owned(), "cleanup snapshot")?;
        crate::git::recovery::capture(&worktree, &directory, metadata.id)?;
        let original_folder = directory.join("files");
        let _kept = snapshot.keep();
        metadata.worktree_recovery = Some(BlockedWorktreeRecovery {
            folder: original_folder.clone(),
            steps: vec!["implement".into()],
            pending_release: None,
            release_step: None,
            restore_step: None,
            restore_in_progress: false,
        });
        store.replace_metadata(&metadata)?;

        let reviewed = Arc::new(std::sync::Mutex::new(None));
        let reviewed_for_callback = reviewed.clone();
        let review = move |request: Review| {
            *reviewed_for_callback.lock().unwrap() = Some(request.markdown);
            let _ = request.approve.try_send(());
        };
        let progress = |_step: &'static str| {};
        let token = CancellationToken::new();
        let summary = cleanup(&store, &metadata, &review, &token, &progress).await?;

        assert!(
            summary.contains("Omitted the approved generated files"),
            "{summary}"
        );
        let reviewed = reviewed.lock().unwrap().clone().expect("review prompt");
        assert!(
            reviewed.contains("out/build-clang/CMakeFiles/file-0000.o"),
            "{reviewed}"
        );
        assert!(!reviewed.contains("src/build_helpers.rs"), "{reviewed}");
        let updated = store.read_metadata()?;
        let saved = updated.worktree_recovery.as_ref().expect("saved recovery");
        assert_ne!(saved.folder, original_folder);
        assert!(
            original_folder
                .join("out/build-clang/CMakeFiles/file-0000.o")
                .is_file()
        );
        assert!(
            !saved
                .folder
                .join("out/build-clang/CMakeFiles/file-0000.o")
                .exists()
        );
        assert!(saved.folder.join("src/build_helpers.rs").is_file());
        Ok(())
    }

    fn test_shell_command(message: &str, exit_code: u8) -> Vec<String> {
        #[cfg(windows)]
        {
            vec![
                "cmd.exe".into(),
                "/C".into(),
                format!("echo {message} & exit /b {exit_code}"),
            ]
        }
        #[cfg(not(windows))]
        {
            vec![
                "sh".into(),
                "-c".into(),
                format!("echo {message}; exit {exit_code}"),
            ]
        }
    }

    fn blocked_tests_store(
        command: Vec<String>,
    ) -> Result<(
        crate::test_support::TestTempDir,
        Utf8PathBuf,
        ArtifactStore,
        TaskMetadata,
    )> {
        let (temp, target) = crate::test_support::temp_git_repo();
        let tests = Step::tool::<RunTestsResult>(
            "tests",
            ToolSpec::RunTests {
                commands: vec![command.clone()],
            },
            Vec::new(),
            StepMode::ReadOnly,
        )?;
        let mut metadata = TaskMetadata::new(
            "plan_implement_review",
            target.clone(),
            None,
            TaskKind::Workflow,
            1,
        );
        metadata.status = TaskStatus::Blocked;
        metadata.set_test_graph(WorkflowGraph::new(vec![tests.clone()])?);
        let mut step_meta = StepTaskMetadata::pending(&tests);
        step_meta.status = StepStatus::Blocked;
        metadata.steps = vec![step_meta];
        metadata.runtime_options = Some(crate::task_options::TaskOptions::default());
        let store = ArtifactStore::create(&target, &metadata)?;
        store.write_artifact(
            "tests",
            &serde_json::to_value(RunTestsResult {
                passed: false,
                summary: "tests failed".into(),
                commands: vec![TestCommandResult {
                    command,
                    status_code: Some(1),
                    success: false,
                    stdout: "recorded failure".into(),
                    stderr: String::new(),
                }],
            })?,
            &serde_json::json!({"type": "object"}),
        )?;
        metadata = store.read_metadata()?;
        let repo = GitRepo::require(&target)?;
        let worktree = repo.create_worktree(metadata.id, TASK_WORKTREE_STEP_ID)?;
        let snapshot = tempfile::Builder::new()
            .prefix("blocked-worktree-")
            .tempdir_in(store.root())?;
        let directory = utf8_path_buf(snapshot.path().to_owned(), "blocked tests snapshot")?;
        crate::git::recovery::capture(&worktree, &directory, metadata.id)?;
        let _kept = snapshot.keep();
        metadata.worktree_recovery = Some(BlockedWorktreeRecovery {
            folder: directory.join("files"),
            steps: vec!["tests".into()],
            pending_release: None,
            release_step: None,
            restore_step: None,
            restore_in_progress: false,
        });
        store.replace_metadata(&metadata)?;
        Ok((temp, target, store, metadata))
    }

    #[tokio::test]
    async fn verify_saved_tests_persistent_failure_leaves_checkpoint_unchanged() -> Result<()> {
        let (_temp, _target, store, metadata) =
            blocked_tests_store(test_shell_command("persistent-failure", 1))?;
        let before = store.read_metadata()?;
        let before_artifact = store.read_artifact("tests")?;
        let control = TaskControl::default();
        let progress = |_step: &'static str| {};
        let base = store.storage_base()?;

        let error = verify_saved_tests(&base, &store, &metadata, "tests", &control, &progress)
            .await
            .expect_err("persistent failure should still reproduce");
        let message = format!("{error:#}");
        assert!(
            message.contains("The failed checks still reproduce."),
            "{message}"
        );
        assert!(message.contains("persistent-failure"), "{message}");

        let after = store.read_metadata()?;
        assert_eq!(
            serde_json::to_value(&before)?,
            serde_json::to_value(&after)?,
            "persistent failure must not stage or publish a rework"
        );
        assert_eq!(after.step_executions.len(), before.step_executions.len());
        assert_eq!(store.read_artifact("tests")?, before_artifact);
        assert!(!store.root().join("history").exists());
        Ok(())
    }

    #[tokio::test]
    async fn verify_saved_tests_transient_failure_leaves_checkpoint_unchanged() -> Result<()> {
        let (_temp, _target, store, metadata) =
            blocked_tests_store(test_shell_command("transient-pass", 0))?;
        let before = store.read_metadata()?;
        let before_artifact = store.read_artifact("tests")?;
        let control = TaskControl::default();
        let progress = |_step: &'static str| {};
        let base = store.storage_base()?;

        let summary =
            verify_saved_tests(&base, &store, &metadata, "tests", &control, &progress).await?;
        assert!(
            summary.contains(
                "The previously failed checks passed without edits. The original Tests checkpoint still requires your decision."
            ),
            "{summary}"
        );
        assert!(summary.contains("Passed"), "{summary}");

        let after = store.read_metadata()?;
        assert_eq!(
            serde_json::to_value(&before)?,
            serde_json::to_value(&after)?,
            "transient failure must leave the saved checkpoint unchanged"
        );
        assert_eq!(after.step_executions.len(), before.step_executions.len());
        assert_eq!(store.read_artifact("tests")?, before_artifact);
        assert!(!store.root().join("history").exists());
        Ok(())
    }
}
