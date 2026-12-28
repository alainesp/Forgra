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
