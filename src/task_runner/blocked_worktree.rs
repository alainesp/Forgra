use super::*;
use crate::artifacts::BlockedWorktreeRecovery;
use crate::git::recovery;

/// Called under the execution lock.
pub(crate) fn save_and_release(
    store: &ArtifactStore,
    metadata: &mut TaskMetadata,
    repo: &GitRepo,
) -> Result<()> {
    save_snapshot(store, metadata, repo, None, None)?;
    finish_release(store, metadata, repo)
}

pub(crate) fn save_snapshot(
    store: &ArtifactStore,
    metadata: &mut TaskMetadata,
    repo: &GitRepo,
    preview: Option<&crate::git::chat::Snapshot>,
    changes: Option<(&str, &str)>,
) -> Result<()> {
    if metadata.worktree_recovery.is_none() {
        let paths: BTreeSet<_> = metadata
            .steps
            .iter()
            .filter_map(|s| s.worktree.clone())
            .collect();
        anyhow::ensure!(
            paths.len() <= 1,
            "multiple retained worktrees require manual inspection"
        );
        let Some(path) = paths.into_iter().next() else {
            return Ok(());
        };
        let release_step = retained_worktree_owner(metadata, repo, &path)?;
        let temp = tempfile::Builder::new()
            .prefix("blocked-worktree-")
            .tempdir_in(store.root())?;
        let directory = utf8_path_buf(temp.path().to_owned(), "worktree recovery directory")?;
        if let Some((base, patch)) = changes {
            crate::artifacts::write_atomic_text(directory.join("chat.patch"), patch)?;
            recovery::capture_chat(&path, &directory, metadata.id, base)
        } else {
            recovery::capture(&path, &directory, metadata.id)
        }
        .with_context(|| format!("saving blocked worktree {path}"))?;
        let folder = directory.join("files");
        let steps = metadata
            .steps
            .iter()
            .filter(|s| s.worktree.as_ref() == Some(&path))
            .map(|s| s.id.clone())
            .collect();
        metadata.worktree_recovery = Some(BlockedWorktreeRecovery {
            folder: folder.clone(),
            steps,
            pending_release: Some(path.clone()),
            release_step: Some(release_step),
            restore_step: None,
            restore_in_progress: false,
        });
        for step in &mut metadata.steps {
            if let Some(error) = &mut step.error
                && error.contains("patch capture rejected")
            {
                *error = format!(
                    "{}. Remove or ignore generated files in {folder}, then resume the task",
                    error
                        .split(". Remove or ignore generated files")
                        .next()
                        .unwrap_or(error)
                );
            }
        }
        // Publish the snapshot before relinquishing either the lease or the checkout.
        store.publish_runtime_metadata(metadata, |meta| {
            if let Some(preview) = preview {
                preview.verify(&path)?;
            }
            if let Some((_, patch)) = changes {
                let last = meta
                    .steps
                    .iter()
                    .rposition(|s| {
                        s.harness.is_some()
                            && s.mode == StepMode::Mutating
                            && (s.id != "refactor" || s.retry_state.no_change.is_some())
                    })
                    .context("Missing implementation")?;
                let implementation = &mut meta.steps[last];
                implementation.retry_state.delivery_rework_execution = None;
                if !patch.trim().is_empty() && implementation.retry_state.no_change.take().is_some()
                {
                    implementation.status = StepStatus::Completed;
                    implementation.pending_question = None;
                    implementation.error = None;
                }
                // Reset after merging user fields and persisted question pointers.
                for step in &mut meta.steps[last + 1..] {
                    if step.id == "refactor" && step.status == StepStatus::Completed {
                        continue;
                    }
                    step.reset_for_retry();
                }
            }
            Ok(())
        })?;
        let _directory = temp.keep();
    }
    Ok(())
}

pub(crate) fn saved_directory(
    store: &ArtifactStore,
    saved: &BlockedWorktreeRecovery,
) -> Result<Utf8PathBuf> {
    let directory = saved
        .folder
        .parent()
        .context("missing recovery directory")?
        .to_owned();
    anyhow::ensure!(
        directory.parent() == Some(store.root())
            && directory
                .file_name()
                .is_some_and(|n| n.starts_with("blocked-worktree-"))
            && saved.folder == directory.join("files")
            && fs::symlink_metadata(&directory)?.file_type().is_dir(),
        "invalid task recovery directory {directory}"
    );
    for name in ["index", "head", "objects.pack"] {
        anyhow::ensure!(
            fs::symlink_metadata(directory.join(name))?
                .file_type()
                .is_file(),
            "invalid recovery file {name}"
        );
    }
    anyhow::ensure!(
        fs::symlink_metadata(&saved.folder)?.file_type().is_dir(),
        "missing editable recovery folder"
    );
    Ok(directory)
}

pub(crate) fn finish_release(
    store: &ArtifactStore,
    metadata: &mut TaskMetadata,
    repo: &GitRepo,
) -> Result<()> {
    let Some(saved) = &metadata.worktree_recovery else {
        return Ok(());
    };
    let Some(source) = saved.pending_release.as_ref() else {
        return Ok(());
    };
    let directory = saved_directory(store, saved)?;
    // The published snapshot selects the patch. Replay is idempotent if
    // publication of the final patch or release was interrupted.
    let patch = directory.join("chat.patch");
    if patch.try_exists()? {
        store.write_final_patch(&fs::read_to_string(patch)?)?;
        // Only retire transient replay inputs after the edited snapshot is durable.
        // Both same-execution Resume and a new attempt must capture the restored files.
        if let Some(step) = metadata.steps.iter().rfind(|s| {
            s.harness.is_some()
                && s.mode == StepMode::Mutating
                && (s.id != "refactor" || s.retry_state.no_change.is_some())
        }) && let Some(execution) = metadata.latest_step_execution(&step.id)
        {
            let dir = store.root().join(&execution.execution_dir);
            crate::artifacts::remove_file_if_exists(dir.join(RETRY_PREFLIGHT_PATCH))?;
            crate::artifacts::remove_file_if_exists(dir.join(PENDING_CONFLICT))?;
        }
    }
    repo.release_saved_worktree(
        source,
        metadata.id,
        saved
            .release_step
            .as_deref()
            .unwrap_or(TASK_WORKTREE_STEP_ID),
    )?;
    for step in &mut metadata.steps {
        if step.worktree.as_ref() == Some(source) {
            step.worktree = None;
        }
    }
    let saved = metadata.worktree_recovery.as_mut().unwrap();
    saved.pending_release = None;
    saved.release_step = None;
    metadata.worktree_recovery_error = None;
    store.write_runtime_metadata_preserving_user_fields(metadata)
}

pub(crate) fn block(
    store: &ArtifactStore,
    metadata: &mut TaskMetadata,
    owner: Option<&CodexProcessOwner>,
) -> Result<()> {
    store.set_task_status(metadata, TaskStatus::Blocked)?;
    if !needs_worktree_check(metadata) {
        return Ok(());
    }
    let result = (|| {
        if let Some(owner) = owner {
            owner.shutdown_worker()?;
        }
        save_and_release(store, metadata, &GitRepo::require(&metadata.target)?)
    })();
    record_error(store, metadata, result)
}

fn record_error(
    store: &ArtifactStore,
    metadata: &mut TaskMetadata,
    result: Result<()>,
) -> Result<()> {
    if let Err(error) = result {
        // Re-read in case publication, or the final write after release, failed.
        *metadata = store.read_metadata()?;
        let message = format!("{error:#}");
        if metadata.worktree_recovery_error.as_ref() != Some(&message) {
            metadata.worktree_recovery_error = Some(message);
            store.write_runtime_metadata_preserving_user_fields(metadata)?;
        }
    }
    Ok(())
}

pub(crate) fn reconcile(store: &ArtifactStore) -> Result<()> {
    let Some(_lock) = store.try_acquire_execution_lock()? else {
        return Ok(());
    };
    let mut metadata = store.read_metadata()?;
    if needs_reconciliation(&metadata) {
        let result = GitRepo::require(&metadata.target).and_then(|repo| {
            save_and_release(store, &mut metadata, &repo)?;
            if metadata
                .worktree_recovery
                .as_ref()
                .is_some_and(|s| s.restore_in_progress)
            {
                metadata.worktree_recovery_error = Some(
                    "Worktree restoration was interrupted. Resume to restore the saved files."
                        .to_owned(),
                );
            }
            discard_interrupted_restore(store, &mut metadata, &repo)
        });
        record_error(store, &mut metadata, result)?;
    }
    Ok(())
}

pub(crate) fn needs_reconciliation(metadata: &TaskMetadata) -> bool {
    metadata.status == TaskStatus::Blocked
        && metadata.worktree_recovery_error.is_none()
        && needs_worktree_check(metadata)
}

fn needs_worktree_check(metadata: &TaskMetadata) -> bool {
    metadata.steps.iter().any(|s| s.worktree.is_some())
        || metadata
            .worktree_recovery
            .as_ref()
            .is_some_and(|s| s.restore_in_progress || s.pending_release.is_some())
}

fn discard_interrupted_restore(
    store: &ArtifactStore,
    metadata: &mut TaskMetadata,
    repo: &GitRepo,
) -> Result<()> {
    if let Some(saved) = &mut metadata.worktree_recovery
        && saved.restore_in_progress
    {
        let step = saved
            .restore_step
            .as_deref()
            .unwrap_or(TASK_WORKTREE_STEP_ID);
        if let Some(path) = repo.restoring_worktree(metadata.id, step)? {
            repo.discard_restore_destination(&path, metadata.id, step)?;
        }
        saved.restore_in_progress = false;
        saved.restore_step = None;
        store.write_runtime_metadata_preserving_user_fields(metadata)?;
    }
    Ok(())
}

pub(super) fn finish_without_execution(
    store: &ArtifactStore,
    metadata: &mut TaskMetadata,
    repo: &GitRepo,
    graph: &WorkflowGraph,
) -> Result<()> {
    save_and_release(store, metadata, repo)?;
    discard_interrupted_restore(store, metadata, repo)?;
    let directory = metadata
        .worktree_recovery
        .as_ref()
        .map(|saved| saved_directory(store, saved))
        .transpose()?;
    metadata.worktree_recovery = None;
    metadata.worktree_recovery_error = None;
    publish_completion(graph, store, metadata)?;
    if let Some(directory) = directory {
        remove_snapshot(store, &directory, repo)?;
    }
    Ok(())
}

/// Called under the execution lock after an isolated restore has succeeded.
pub(crate) fn reconcile_verified_snapshot(
    store: &ArtifactStore,
    metadata: &mut TaskMetadata,
    repo: &GitRepo,
) -> Result<()> {
    finish_release(store, metadata, repo)?;
    discard_interrupted_restore(store, metadata, repo)
}

pub(super) fn acquire(
    store: &ArtifactStore,
    metadata: &mut TaskMetadata,
    repo: &GitRepo,
    config: &WorktreeConfig,
) -> Result<Utf8PathBuf> {
    acquire_inner(store, metadata, repo, config, false)
}

pub(crate) fn borrow_chat(
    store: &ArtifactStore,
    metadata: &mut TaskMetadata,
    repo: &GitRepo,
) -> Result<Utf8PathBuf> {
    anyhow::ensure!(
        !metadata.in_plan_group(),
        "Plan group worktrees cannot be borrowed"
    );
    if metadata.worktree_recovery.is_none() {
        let retained = single_retained_worktree(metadata).context("No retained worktree")?;
        retained_worktree_owner(metadata, repo, &retained)?;
        if retained.starts_with(repo.root.join(".forgra/worktrees/pool")) {
            return Ok(retained);
        }
        save_and_release(store, metadata, repo)?;
    }
    acquire_inner(store, metadata, repo, &WorktreeConfig { reuse: true }, true)
}

fn acquire_inner(
    store: &ArtifactStore,
    metadata: &mut TaskMetadata,
    repo: &GitRepo,
    config: &WorktreeConfig,
    chat: bool,
) -> Result<Utf8PathBuf> {
    let original = metadata.status;
    if metadata.worktree_recovery.is_none() && metadata.worktree_recovery_error.is_some() {
        save_and_release(store, metadata, repo)?;
    }
    reconcile_verified_snapshot(store, metadata, repo)?;
    let Some(saved) = metadata.worktree_recovery.as_mut() else {
        return run_worktree(metadata, repo, config);
    };
    let directory = saved_directory(store, saved)?;
    let steps = saved.steps.clone();
    let dedicated = crate::artifacts::worktree_root(&repo.root, metadata.id, TASK_WORKTREE_STEP_ID);
    let step = if !config.reuse
        && dedicated.try_exists()?
        && !repo.owns_task_worktree(&dedicated, metadata.id, TASK_WORKTREE_STEP_ID)?
    {
        format!("run-{}", Uuid::new_v4())
    } else {
        TASK_WORKTREE_STEP_ID.to_owned()
    };
    // Publish intent before acquisition so discovery can find even a partially
    // claimed destination by its exact task/run owner after a crash.
    saved.restore_in_progress = true;
    saved.restore_step = Some(step.clone());
    metadata.worktree_recovery_error = None;
    store.set_task_status(metadata, if chat { original } else { TaskStatus::Blocked })?;
    let mut worktree = match repo.restoring_worktree(metadata.id, &step)? {
        Some(existing) => existing,
        None if config.reuse => repo.acquire_recovery_slot(metadata.id, &step)?,
        None => repo.create_worktree(metadata.id, &step)?,
    };
    let mut restored = recovery::restore(&worktree, &directory);
    if restored
        .as_ref()
        .is_err_and(|e| e.is::<recovery::DestinationCollision>())
    {
        repo.discard_restore_destination(&worktree, metadata.id, &step)?;
        worktree = if config.reuse {
            repo.create_fresh_recovery_slot(metadata.id, &step)?
        } else {
            repo.create_worktree(metadata.id, &step)?
        };
        restored = recovery::restore(&worktree, &directory);
    }
    if let Err(error) = restored {
        discard_interrupted_restore(store, metadata, repo)
            .with_context(|| format!("releasing worktree after recovery failed: {error:#}"))?;
        return Err(error).context("restoring saved blocked worktree");
    }
    for step in &mut metadata.steps {
        if steps.contains(&step.id) {
            step.worktree = Some(worktree.clone());
        }
    }
    metadata.worktree_recovery = None;
    metadata.worktree_recovery_error = None;
    if let Err(error) =
        store.set_task_status(metadata, if chat { original } else { TaskStatus::Running })
    {
        *metadata = store.read_metadata()?;
        return Err(error);
    }
    remove_snapshot(store, &directory, repo)?;
    Ok(worktree)
}

fn remove_snapshot(store: &ArtifactStore, directory: &Utf8Path, repo: &GitRepo) -> Result<()> {
    if let Err(error) = recovery::release_head(&repo.root, store.task_id()) {
        store.append_history_event(
            "worktree_recovery_cleanup",
            &format!("Could not release saved HEAD: {error:#}"),
            None,
        )?;
    }
    if let Err(error) = fs::remove_dir_all(directory) {
        store.append_history_event(
            "worktree_recovery_cleanup",
            &format!("Could not remove recovery snapshot {directory}: {error}"),
            None,
        )?;
    }
    Ok(())
}
