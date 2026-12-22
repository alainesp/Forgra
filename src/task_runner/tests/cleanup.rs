use super::*;

#[test]
fn checkout_gate_orphan_rejects_live_forced_cleanup_owner() {
    use crate::checkout_gate as gate;
    let (_temp, target) = temp_git_repo();
    let metadata = TaskMetadata::new("ask", target.clone(), None, TaskKind::Workflow, 1);
    let store = ArtifactStore::create(&target, &metadata).unwrap();
    let lock = store.acquire_execution_lock().unwrap();
    gate::register(&target, &metadata).unwrap();
    cleanup_task_forced(&target, metadata.id).unwrap();
    gate::release_orphan(&target, metadata.id).unwrap_err();
    drop(lock);
    gate::release_orphan(&target, metadata.id).unwrap();
    gate::check_snapshot(&target, &target).unwrap();
}

#[tokio::test]
async fn fix_cleanup_requires_exact_approval_and_preserves_original_snapshot() -> Result<()> {
    let (_temp, target) = temp_git_repo();
    let repo = GitRepo::require(&target)?;
    let store = create_blocked_tests_checkpoint(&target);
    let mut task = store.read_metadata()?;
    let path = repo.create_worktree(task.id, TASK_WORKTREE_STEP_ID)?;
    write_untracked_paths_with_measured_size(&path, 24 * 1024 + 1);
    fs::write(path.join("keep.txt"), "saved")?;
    task.step_mut("tests")?.error = Some("patch capture rejected".into());
    task.step_mut("tests")?.worktree = Some(path);
    store.replace_metadata(&task)?;
    blocked_worktree::reconcile(&store)?;
    let mut task = store.read_metadata()?;
    task.worktree_recovery.as_mut().unwrap().restore_in_progress = true;
    store.replace_metadata(&task)?;
    let old = task.worktree_recovery.as_ref().unwrap().folder.clone();
    let token = CancellationToken::new();
    let declined = fix::recover(
        &fake_builtin_runner(Arc::new(FakeHarnessAdapter::default())),
        &create_blocked_plan_checkpoint(&target),
        &store,
        &task,
        &TaskControl::default(),
        &|review| {
            assert!(review.markdown.contains("generated-0000"));
            assert!(!review.markdown.contains("keep.txt"));
        },
        &|_| {},
    )
    .await;
    assert!(declined.unwrap_err().to_string().contains("declined"));
    let task = store.read_metadata()?;
    assert!(!task.worktree_recovery.as_ref().unwrap().restore_in_progress);
    let stale = fix::cleanup(
        &store,
        &task,
        &|review| {
            fs::write(old.join("keep.txt"), "edited").unwrap();
            review.approve.try_send(()).unwrap();
        },
        &token,
        &|_| {},
    )
    .await;
    assert!(stale.is_err());
    assert_eq!(
        store.read_metadata()?.worktree_recovery.unwrap().folder,
        old
    );
    fix::cleanup(
        &store,
        &task,
        &|review| review.approve.try_send(()).unwrap(),
        &token,
        &|_| {},
    )
    .await?;
    let new = store.read_metadata()?.worktree_recovery.unwrap().folder;
    assert_ne!(old, new);
    assert_eq!(fs::read_to_string(new.join("keep.txt"))?, "edited");
    for entry in fs::read_dir(old)? {
        let entry = entry?;
        let name = entry.file_name();
        let destination = new.join(name.to_str().unwrap());
        if name.to_string_lossy().starts_with("generated-") {
            assert!(!destination.exists());
        } else {
            assert_eq!(fs::read(destination)?, fs::read(entry.path())?);
        }
    }
    Ok(())
}

#[tokio::test]
async fn unmarked_task_is_unknown_to_resume_retry_cleanup_and_delivery() {
    let (_temp, target) = temp_git_repo();
    let metadata = TaskMetadata::new("legacy", target.clone(), None, TaskKind::Workflow, 1);
    let store = ArtifactStore::create(&target, &metadata).unwrap();
    let mut value = serde_json::to_value(&metadata).unwrap();
    value.as_object_mut().unwrap().remove("storage_layout");
    crate::artifacts::write_json(store.metadata_path(), &value).unwrap();
    let runner = fake_runner(
        Box::new(TestWorkflow { mutating: false }),
        Arc::new(FakeHarnessAdapter::new()),
    );

    assert!(runner.resume(&target, metadata.id).await.is_err());
    assert!(
        runner
            .retry_step(&target, metadata.id, "plan")
            .await
            .is_err()
    );
    assert!(cleanup_task(&target, metadata.id).is_err());
    assert_eq!(
        cleanup_tasks_older_than(
            &target,
            OffsetDateTime::now_utc() + time::Duration::seconds(1),
        )
        .unwrap(),
        0
    );
    assert!(matches!(
        crate::task_delivery::classify_task_delivery(&target, metadata.id),
        crate::task_delivery::TaskDeliveryState::Problem(_)
    ));
    assert!(store.root().exists());
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn oversized_untracked_capture_blocks_without_retry_and_resumes_after_cleanup() {
    let (_temp, target) = temp_git_repo();
    let implement =
        mutating_step::<ImplementationResult>("implement", HarnessKind::FakeCodex, Vec::new())
            .unwrap()
            .with_harness_role(HarnessRole::WorkflowImplement);
    let adapter = Arc::new(ScriptedHarnessAdapter::with_actions([(
        "implement".into(),
        vec![
            scripted_action(|request| {
                write_untracked_paths_with_measured_size(&request.cwd, 24 * 1024 + 1);
                scripted_json_response(json!({
                    "changed_files": [],
                    "summary": "generated too many paths",
                    "validation_summary": "not run"
                }))
            }),
            scripted_action(|request| {
                fs::write(request.cwd.join("README.md"), "implemented after cleanup\n")?;
                scripted_json_response(json!({
                    "changed_files": [],
                    "summary": "implementation complete",
                    "validation_summary": "not run"
                }))
            }),
        ],
    )]));
    let runner = scripted_runner(Box::new(SingleStepWorkflow { step: implement }), adapter);

    let blocked = runner
        .start(
            "single",
            WorkflowInput {
                user_prompt: "test".into(),
                target: target.clone(),
                input: None,
                image_attachments: Vec::new(),
            },
            1,
        )
        .await
        .unwrap();

    assert_eq!(blocked.status, TaskStatus::Blocked);
    let store = ArtifactStore::open(&target, blocked.task_id).unwrap();
    let metadata = store.read_metadata().unwrap();
    let step = metadata.step("implement").unwrap();
    assert_eq!(step.status, StepStatus::Blocked);
    let error = step.error.as_deref().unwrap();
    assert!(error.contains("patch capture rejected"));
    assert!(error.contains("24577 UTF-8 bytes"));
    assert!(error.contains("limit is 24576 bytes"));
    assert_eq!(step.attempts, 1);
    assert_eq!(step.retry_state.structured_repair_retries_used, 0);
    assert!(
        store
            .failure_retries_for_step("implement")
            .unwrap()
            .is_empty()
    );
    assert!(step.worktree.is_none());
    let worktree = &metadata.worktree_recovery.as_ref().unwrap().folder;
    assert!(error.contains(worktree.as_str()));
    assert!(matches!(
        actionable_blocked_task_recovery(&store, &metadata),
        Some(ActionableBlockedTaskRecovery::PatchCaptureCleanup { step_id })
            if step_id == "implement"
    ));

    remove_generated_untracked_paths(worktree);
    let completed = runner.resume(&target, blocked.task_id).await.unwrap();

    assert_eq!(completed.status, TaskStatus::Completed);
    let patch = fs::read_to_string(store.final_patch_path()).unwrap();
    assert!(patch.contains("implemented after cleanup"));
    assert!(!patch.contains("generated-"));
}

#[test]
fn cleanup_selected_and_older_than_preserve_running_tasks() {
    let (_temp, target) = temp_git_repo();
    let repo = GitRepo::require(&target).unwrap();
    let old = OffsetDateTime::now_utc() - time::Duration::days(10);

    let mut running = TaskMetadata::new("running", target.clone(), None, TaskKind::Workflow, 1);
    running.status = TaskStatus::Running;
    running.updated_at = old;
    ArtifactStore::create(&target, &running).unwrap();

    let mut completed = TaskMetadata::new("completed", target.clone(), None, TaskKind::Workflow, 1);
    completed.status = TaskStatus::Completed;
    completed.updated_at = old;
    let completed_worktree = repo.create_worktree(completed.id, "implement").unwrap();
    ArtifactStore::create(&target, &completed).unwrap();

    let error = cleanup_task(&target, running.id).unwrap_err().to_string();
    assert!(error.contains("refusing to clean running task"));

    let removed =
        cleanup_tasks_older_than(&target, OffsetDateTime::now_utc() - time::Duration::days(1))
            .unwrap();
    assert_eq!(removed, 1);
    assert!(ArtifactStore::open(&target, running.id).is_ok());
    assert!(ArtifactStore::open(&target, completed.id).is_err());
    assert!(completed_worktree.exists());
}

#[test]
fn cleanup_refuses_terminal_task_with_active_execution_owner_then_allows_retry() {
    let (_temp, target) = temp_git_repo();
    let mut metadata = TaskMetadata::new("stopped", target.clone(), None, TaskKind::Workflow, 1);
    metadata.status = TaskStatus::Stopped;
    let store = ArtifactStore::create(&target, &metadata).unwrap();
    let execution_lock = store.try_acquire_execution_lock().unwrap().unwrap();

    let error = cleanup_task(&target, metadata.id).unwrap_err().to_string();
    assert_eq!(
        error,
        format!(
            "refusing to clean task '{}' while it has an active execution owner; wait for the task to finish and retry",
            metadata.id
        )
    );
    assert!(store.root().exists());

    drop(execution_lock);
    cleanup_task(&target, metadata.id).unwrap();
    assert!(!store.root().exists());
}

#[test]
fn age_cleanup_skips_terminal_task_with_active_execution_owner() {
    let (_temp, target) = temp_git_repo();
    let old = OffsetDateTime::now_utc() - time::Duration::days(10);

    let mut busy = TaskMetadata::new("busy", target.clone(), None, TaskKind::Workflow, 1);
    busy.status = TaskStatus::Stopped;
    busy.updated_at = old;
    let busy_store = ArtifactStore::create(&target, &busy).unwrap();
    let execution_lock = busy_store.try_acquire_execution_lock().unwrap().unwrap();

    let mut eligible = TaskMetadata::new("eligible", target.clone(), None, TaskKind::Workflow, 1);
    eligible.status = TaskStatus::Completed;
    eligible.updated_at = old;
    ArtifactStore::create(&target, &eligible).unwrap();

    let removed =
        cleanup_tasks_older_than(&target, OffsetDateTime::now_utc() - time::Duration::days(1))
            .unwrap();
    assert_eq!(removed, 1);
    assert!(busy_store.root().exists());
    assert!(ArtifactStore::open(&target, eligible.id).is_err());

    drop(execution_lock);
    cleanup_task(&target, busy.id).unwrap();
    assert!(!busy_store.root().exists());
}

#[test]
fn cleanup_preserves_per_run_worktree_directory() {
    let (_temp, target) = temp_git_repo();
    let repo = GitRepo::require(&target).unwrap();
    let mut metadata = TaskMetadata::new("completed", target.clone(), None, TaskKind::Workflow, 1);
    metadata.status = TaskStatus::Completed;
    let worktree = repo.create_worktree(metadata.id, "implement").unwrap();
    ArtifactStore::create(&target, &metadata).unwrap();

    cleanup_task(&target, metadata.id).unwrap();

    assert!(ArtifactStore::open(&target, metadata.id).is_err());
    assert!(worktree.exists());
}

#[test]
fn cleanup_releases_non_running_pooled_worktree_without_removing_directory() {
    let (_temp, target) = temp_git_repo();
    let repo = GitRepo::require(&target).unwrap();
    let mut metadata = TaskMetadata::new("completed", target.clone(), None, TaskKind::Workflow, 1);
    metadata.status = TaskStatus::Completed;
    let worktree = repo
        .acquire_pooled_worktree(metadata.id, "implement")
        .unwrap();
    ArtifactStore::create(&target, &metadata).unwrap();

    cleanup_task(&target, metadata.id).unwrap();

    assert!(ArtifactStore::open(&target, metadata.id).is_err());
    assert!(worktree.exists());
    assert_eq!(pooled_worktree_dir_count(&target), 1);

    let next = repo
        .acquire_pooled_worktree(Uuid::new_v4(), "implement")
        .unwrap();
    assert_eq!(next, worktree);
}

#[test]
fn force_cleanup_removes_running_run_but_preserves_retained_pool_lease() {
    let (_temp, target) = temp_git_repo();
    let repo = GitRepo::require(&target).unwrap();
    let step =
        mutating_step::<ImplementationResult>("implement", HarnessKind::FakeCodex, vec![]).unwrap();
    let mut metadata = TaskMetadata::new("running", target.clone(), None, TaskKind::Workflow, 1);
    metadata.status = TaskStatus::Running;
    metadata.steps = vec![StepTaskMetadata::pending(&step)];
    let worktree = repo
        .acquire_pooled_worktree(metadata.id, "implement")
        .unwrap();
    metadata
        .update_step("implement", |step| {
            step.mark_running(Some(worktree.clone()));
        })
        .unwrap();
    ArtifactStore::create(&target, &metadata).unwrap();

    let error = cleanup_task(&target, metadata.id).unwrap_err().to_string();
    assert!(error.contains("refusing to clean running task"));

    cleanup_task_forced(&target, metadata.id).unwrap();
    assert!(ArtifactStore::open(&target, metadata.id).is_err());
    assert!(worktree.exists());

    let next = repo
        .acquire_pooled_worktree(Uuid::new_v4(), "implement")
        .unwrap();
    assert_ne!(next, worktree);
    assert!(worktree.exists());
}

#[test]
fn force_cleanup_of_busy_terminal_task_preserves_retained_pool_lease() {
    let (_temp, target) = temp_git_repo();
    let repo = GitRepo::require(&target).unwrap();
    let mut metadata = TaskMetadata::new("stopped", target.clone(), None, TaskKind::Workflow, 1);
    metadata.status = TaskStatus::Stopped;
    let worktree = repo
        .acquire_pooled_worktree(metadata.id, "implement")
        .unwrap();
    let store = ArtifactStore::create(&target, &metadata).unwrap();
    let execution_lock = store.try_acquire_execution_lock().unwrap().unwrap();

    cleanup_task_forced(&target, metadata.id).unwrap();
    assert!(!store.root().exists());
    assert!(worktree.exists());

    let next = repo
        .acquire_pooled_worktree(Uuid::new_v4(), "implement")
        .unwrap();
    assert_ne!(next, worktree);
    assert!(worktree.exists());

    drop(execution_lock);
}
