use super::*;

#[tokio::test]
async fn chat_transfer_recovers_dead_queue_worker_before_drain() {
    check_dead_pid_recovery(true).await;
}

#[tokio::test]
async fn checkout_gate_cancel_between_selection_and_claim_wins() {
    let (_temp, root) = temp_git_repo();
    let queue = QueueStore::new(root.clone());
    let id = enqueue_git_command(&root, vec!["status".into()], false).unwrap();
    let executor = QueueExecutor::new(root, HarnessAdapterMap::new());
    let report = executor
        .drain_while(|| {
            queue.cancel_item(id).unwrap();
            true
        })
        .await
        .unwrap();
    assert_eq!(report.processed, 0);
    assert_eq!(
        queue.read_item(id).unwrap().status,
        QueueItemStatus::Cancelled
    );
}

#[test]
fn checkout_gate_automatic_retirement_preserves_failed_retry() {
    let (_temp, root) = temp_git_repo();
    let (store, mut metadata) =
        completed_delivery_reconciliation_fixture(&root, TaskStatus::Completed);
    let id = enqueue_task_commit(&root, metadata.id, "final").unwrap();
    let queue = QueueStore::new(root.clone());
    let mut item = queue.read_item(id).unwrap();
    {
        let _lock = store.acquire_execution_lock().unwrap();
        crate::checkout_gate::admit(&store, &metadata, &Default::default()).unwrap();
        assert!(queue.delivery_execution_busy(&item).unwrap());
        assert!(queue.cancel_item(id).is_err());
        assert!(queue.retry_item(id).is_err());
    }
    item.mark_running();
    queue.write_item(&item).unwrap();
    {
        let _lock = store.acquire_execution_lock().unwrap();
        let error =
            crate::checkout_gate::admit(&store, &metadata, &Default::default()).unwrap_err();
        assert!(error.is::<crate::checkout_gate::Deferred>());
    }
    item.mark_cancelled();
    queue.write_item(&item).unwrap();
    store
        .set_task_status(&mut metadata, TaskStatus::Failed)
        .unwrap();
    assert!(
        crate::checkout_gate::live_owner_ids(&root, &root)
            .unwrap()
            .contains(&metadata.id)
    );
    assert!(crate::checkout_gate::owns(&root, &metadata).unwrap());
}

#[test]
fn checkout_gate_recovers_cancel_before_ledger_update() {
    let (_temp, root) = temp_git_repo();
    let (_, metadata) = completed_delivery_reconciliation_fixture(&root, TaskStatus::Completed);
    let queue = QueueStore::new(root.clone());
    let id = enqueue_task_commit(&root, metadata.id, "final").unwrap();
    let mut item = queue.read_item(id).unwrap();
    item.cancelled_by_user = true;
    item.mark_cancelled();
    queue.write_item(&item).unwrap();
    crate::checkout_gate::check_snapshot(&root, &root).unwrap();
    assert!(crate::checkout_gate::cancelled(&root, &metadata).unwrap());
    queue.retry_item(id).unwrap();
    assert!(
        crate::checkout_gate::live_owner_ids(&root, &root)
            .unwrap()
            .contains(&metadata.id)
    );
    assert!(crate::checkout_gate::stop(&root, metadata.id).is_err());
    let cutoff = OffsetDateTime::now_utc() + time::Duration::days(1);
    assert_eq!(
        crate::task_runner::cleanup_tasks_older_than(&root, cutoff).unwrap(),
        0
    );
    assert!(
        ArtifactStore::open(&root, metadata.id)
            .unwrap()
            .final_patch_path()
            .exists()
    );
}

#[test]
fn checkout_gate_deleted_unrelated_checkout_does_not_block_migration() {
    let (_temp, root) = temp_git_repo();
    let other = tempfile::tempdir().unwrap();
    let (store, mut metadata) =
        completed_delivery_reconciliation_fixture(&root, TaskStatus::CompletedPendingDelivery);
    metadata.target = Utf8PathBuf::from_path_buf(other.path().join("deleted")).unwrap();
    store.replace_metadata(&metadata).unwrap();
    crate::checkout_gate::check_snapshot(&root, &root).unwrap();
}

#[test]
fn checkout_gate_deliberate_cancel_survives_reconciliation_and_retry_blocks_again() {
    let (_temp, root) = temp_git_repo();
    let (_, metadata) =
        completed_delivery_reconciliation_fixture(&root, TaskStatus::CompletedPendingDelivery);
    let queue = QueueStore::new(root.clone());
    let item =
        enqueue_task_commit(&root, metadata.id, crate::artifacts::FINAL_PATCH_SELECTOR).unwrap();
    assert!(
        crate::checkout_gate::live_owner_ids(&root, &root)
            .unwrap()
            .contains(&metadata.id)
    );
    queue.cancel_item(item).unwrap();
    assert_eq!(
        reconcile_pending_task_deliveries(&root).unwrap().enqueued,
        0
    );
    crate::checkout_gate::check_snapshot(&root, &root).unwrap();
    assert!(
        !crate::checkout_gate::live_owner_ids(&root, &root)
            .unwrap()
            .contains(&metadata.id)
    );
    assert!(enqueue_task_delivery_from_metadata(&root, &metadata, "final").is_err());
    let replacement = enqueue_task_commit(&root, metadata.id, "final").unwrap();
    assert!(queue.retry_item(item).is_err());
    queue.cancel_item(item).unwrap();
    assert!(
        crate::checkout_gate::live_owner_ids(&root, &root)
            .unwrap()
            .contains(&metadata.id)
    );
    queue.cancel_item(replacement).unwrap();
    queue.retry_item(item).unwrap();
    assert!(
        crate::checkout_gate::live_owner_ids(&root, &root)
            .unwrap()
            .contains(&metadata.id)
    );
}

#[test]
fn reconcile_pending_delivery_with_cancelled_item_reenqueues_delivery() {
    let (_temp, root) = temp_git_repo();
    let (_store, metadata) =
        completed_delivery_reconciliation_fixture(&root, TaskStatus::CompletedPendingDelivery);
    let queue_store = QueueStore::new(root.clone());
    let mut prior = QueueItem::new(
        QueueItemKind::TaskDelivery {
            task_id: metadata.id,
            step: crate::artifacts::FINAL_PATCH_SELECTOR.to_owned(),
            destination: QueueTaskDeliveryDestination::CurrentBranch { push: None },
        },
        QueueItemSource::Task {
            task_id: metadata.id,
        },
    );
    prior.status = QueueItemStatus::Cancelled;
    queue_store.write_item(&prior).unwrap();

    let report = reconcile_pending_task_deliveries(&root).unwrap();

    assert_eq!(report.enqueued, 1);
    assert_eq!(report.marked_completed, 1);
    assert_eq!(report.skipped_prior_delivery, 0);
    let stored = ArtifactStore::open(&root, metadata.id)
        .unwrap()
        .read_metadata()
        .unwrap();
    assert_eq!(stored.status, TaskStatus::Completed);
    assert_eq!(queue_store.list_items().unwrap().len(), 3);
}

#[tokio::test]
async fn task_pr_executor_cancels_obsolete_incomplete_subtask_group_item_created_directly() {
    let (_temp, root) = temp_git_repo();
    let mut metadata = TaskMetadata::new(
        "workflow",
        root.clone(),
        None,
        TaskKind::SubtaskGroup {
            title: "parent".to_owned(),
        },
        1,
    );
    metadata.status = TaskStatus::Running;
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    fs::create_dir_all(store.final_patch_path().parent().unwrap()).unwrap();
    fs::write(
        store.final_patch_path(),
        "diff --git a/README.md b/README.md\n",
    )
    .unwrap();
    let queue_store = QueueStore::new(root.clone());
    let item = QueueItem::new(
        QueueItemKind::TaskDelivery {
            task_id: metadata.id,
            step: crate::artifacts::FINAL_PATCH_SELECTOR.to_owned(),
            destination: QueueTaskDeliveryDestination::PullRequest {
                branch: None,
                base_branch: None,
            },
        },
        QueueItemSource::Task {
            task_id: metadata.id,
        },
    );
    let item_id = item.id;
    queue_store.write_item(&item).unwrap();

    let report = QueueExecutor::new(root, HarnessAdapterMap::new())
        .drain()
        .await
        .unwrap();

    assert!(report.blocked.is_none());
    let cancelled = queue_store.read_item(item_id).unwrap();
    assert_eq!(cancelled.status, QueueItemStatus::Cancelled);
    assert!(
        cancelled
            .warnings
            .iter()
            .any(|warning| warning.contains("not delivery-ready"))
    );
}

#[tokio::test]
async fn stale_task_delivery_for_running_workflow_is_cancelled() {
    let (_temp, root) = temp_git_repo();
    let (store, mut metadata) = completed_task_delivery_fixture(&root, "run side\n");
    metadata.status = TaskStatus::Running;
    store.replace_metadata(&metadata).unwrap();
    let queue_store = QueueStore::new(root.clone());
    let item = QueueItem::new(
        QueueItemKind::TaskDelivery {
            task_id: metadata.id,
            step: crate::artifacts::FINAL_PATCH_SELECTOR.to_owned(),
            destination: QueueTaskDeliveryDestination::CurrentBranch { push: None },
        },
        QueueItemSource::Task {
            task_id: metadata.id,
        },
    );
    let item_id = item.id;
    queue_store.write_item(&item).unwrap();

    let report = QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
        .drain()
        .await
        .unwrap();

    assert_eq!(report.processed, 1);
    assert!(report.blocked.is_none());
    let cancelled = queue_store.read_item(item_id).unwrap();
    assert_eq!(cancelled.status, QueueItemStatus::Cancelled);
    assert!(
        cancelled
            .warnings
            .iter()
            .any(|warning| warning.contains("not delivery-ready"))
    );
    assert_eq!(
        fs::read_to_string(root.join("README.md")).unwrap(),
        "initial\n"
    );
}

#[tokio::test]
async fn stale_task_delivery_for_missing_task_is_blocked() {
    for destination in [
        QueueTaskDeliveryDestination::CurrentBranch { push: None },
        QueueTaskDeliveryDestination::PullRequest {
            branch: Some("forgra/missing-task".to_owned()),
            base_branch: Some("main".to_owned()),
        },
    ] {
        let (_temp, root) = temp_git_repo();
        let task_id = Uuid::new_v4();
        let queue_store = QueueStore::new(root.clone());
        let item = QueueItem::new(
            QueueItemKind::TaskDelivery {
                task_id,
                step: crate::artifacts::FINAL_PATCH_SELECTOR.to_owned(),
                destination: destination.clone(),
            },
            QueueItemSource::Task { task_id },
        );
        let item_id = item.id;
        queue_store.write_item(&item).unwrap();

        let report = QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
            .drain()
            .await
            .unwrap();

        assert_eq!(report.processed, 1, "{destination:?}");
        let blocked = report
            .blocked
            .unwrap_or_else(|| panic!("missing task should block {destination:?}"));
        assert_eq!(blocked.id, item_id);
        assert_eq!(blocked.status, QueueItemStatus::Blocked);
        assert!(
            blocked
                .error
                .as_deref()
                .is_some_and(|error| error.contains("missing"))
        );
        let stored = queue_store.read_item(item_id).unwrap();
        assert_eq!(stored.status, QueueItemStatus::Blocked);
    }
}

#[test]
fn cancelling_active_task_delivery_errors_when_matching_item_is_running() {
    let (_temp, root) = temp_git_repo();
    let task_id = Uuid::new_v4();
    let store = QueueStore::new(root.clone());
    let mut running = QueueItem::new(
        QueueItemKind::TaskDelivery {
            task_id,
            step: crate::artifacts::FINAL_PATCH_SELECTOR.to_owned(),
            destination: QueueTaskDeliveryDestination::CurrentBranch { push: None },
        },
        QueueItemSource::Task { task_id },
    );
    running.status = QueueItemStatus::Running;
    let running_id = running.id;
    store.write_item(&running).unwrap();

    let pending = QueueItem::new(
        QueueItemKind::TaskDelivery {
            task_id,
            step: crate::artifacts::FINAL_PATCH_SELECTOR.to_owned(),
            destination: QueueTaskDeliveryDestination::PullRequest {
                branch: None,
                base_branch: None,
            },
        },
        QueueItemSource::Task { task_id },
    );
    let pending_id = pending.id;
    store.write_item(&pending).unwrap();

    let error =
        cancel_active_task_delivery_items_for_task(&root, task_id, "stale patch").unwrap_err();

    assert!(format!("{error:#}").contains("delivery queue item(s) are running"));
    assert_eq!(
        store.read_item(running_id).unwrap().status,
        QueueItemStatus::Running
    );
    assert_eq!(
        store.read_item(pending_id).unwrap().status,
        QueueItemStatus::Pending
    );
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[cfg(unix)]
#[tokio::test]
async fn alias_target_recovers_isolated_unicode_worktree_and_delivers_through_queue() {
    let (_temp, root) = temp_git_repo();
    let (_aliases, aliases) = temp_utf8_dir();
    let alias = aliases.join("temporary alias");
    std::os::unix::fs::symlink(&root, &alias).unwrap();
    let package = "資料 folder";
    let path = format!("{package}/file name.txt");
    fs::create_dir(root.join(package)).unwrap();
    fs::write(root.join(&path), "base\n").unwrap();
    commit_all(&root, "add nested file");
    let target = alias.join(package);
    let repo = GitRepo::require(&target).unwrap();
    let id = Uuid::new_v4();
    let worktree = repo.create_worktree(id, "implement").unwrap();
    let cwd = mirrored_task_process_cwd(&repo.root, &worktree, &target).unwrap();
    assert_eq!(cwd, worktree.join(package));
    fs::write(cwd.join("file name.txt"), "recovered\n").unwrap();
    let snapshot = aliases.join("recovery files");
    fs::create_dir(&snapshot).unwrap();
    crate::git::recovery::capture(&worktree, &snapshot, id).unwrap();
    let restored = repo.create_worktree(id, "restore").unwrap();
    crate::git::recovery::restore(&restored, &snapshot).unwrap();
    crate::git::recovery::release_head(&root, id).unwrap();
    assert_eq!(
        fs::read_to_string(restored.join(&path)).unwrap(),
        "recovered\n"
    );
    assert_eq!(fs::read_to_string(root.join(&path)).unwrap(), "base\n");
    repo.ensure_clean().unwrap();

    let (store, mut metadata) = completed_task_delivery_path_fixture(&root, &path, "recovered\n");
    metadata.target = target;
    store
        .write_final_patch(&GitRepo::diff_binary(&restored).unwrap())
        .unwrap();
    store.replace_metadata(&metadata).unwrap();
    enqueue_task_commit_with_delivery(
        &root,
        metadata.id,
        crate::artifacts::FINAL_PATCH_SELECTOR,
        Some(TaskDeliveryOptions::current_branch(false)),
    )
    .unwrap();
    let report = QueueExecutor::new(root.clone(), commit_message_adapters("Recover file", None))
        .drain()
        .await
        .unwrap();
    assert!(report.blocked.is_none(), "{report:?}");
    assert_eq!(fs::read_to_string(root.join(path)).unwrap(), "recovered\n");
    repo.ensure_clean().unwrap();
}

#[test]
fn task_delivery_stale_target_head_retries_once_against_new_head() {
    let (_temp, root) = temp_git_repo();
    let executor = QueueExecutor::new(root.clone(), HarnessAdapterMap::new());
    let task_id = Uuid::new_v4();
    let mut item = QueueItem::new(
        QueueItemKind::TaskDelivery {
            task_id,
            step: crate::artifacts::FINAL_PATCH_SELECTOR.to_owned(),
            destination: QueueTaskDeliveryDestination::CurrentBranch { push: None },
        },
        QueueItemSource::Task { task_id },
    );
    item.task_delivery_rehearsal = Some(QueueTaskDeliveryRehearsalMetadata {
        base_head: Some("old-head".to_owned()),
        attempt_count: 1,
        pooled_worktree_path: Some(root.join(".forgra/worktrees/pool/slot-1")),
        rehearsed_patch_path: None,
        failure_reason: None,
        target_head_ref: None,
        target_replay_started: false,
    });
    executor.store.write_item(&item).unwrap();
    let mut stale_retries = 0;
    let mut attempt_count = 1;

    executor
        .retry_or_block_stale_task_delivery(
            &mut item,
            &mut stale_retries,
            &mut attempt_count,
            "old-head".to_owned(),
            "new-head".to_owned(),
            "rehearsal",
        )
        .unwrap();

    assert_eq!(stale_retries, 1);
    assert_eq!(attempt_count, 2);
    assert!(item.task_delivery_rehearsal.is_none());
    assert_eq!(
        executor.store.read_logs(item.id).unwrap(),
        "target HEAD changed from old-head to new-head during rehearsal; retrying task delivery rehearsal\n"
    );
}

#[test]
fn task_delivery_final_replay_stale_target_head_retries_once() {
    let (_temp, root) = temp_git_repo();
    let repo = GitRepo::require(&root).unwrap();
    let base_head = repo.head_sha().unwrap();
    crate::git::run_git_checked_at(
        &root,
        [
            "commit",
            "--allow-empty",
            "-m",
            "advance target before final replay",
        ],
    )
    .unwrap();
    let actual_head = repo.head_sha().unwrap();
    let task_id = Uuid::new_v4();
    let mut item = QueueItem::new(
        QueueItemKind::TaskDelivery {
            task_id,
            step: crate::artifacts::FINAL_PATCH_SELECTOR.to_owned(),
            destination: QueueTaskDeliveryDestination::CurrentBranch { push: None },
        },
        QueueItemSource::Task { task_id },
    );
    let patch_path = root.join(".forgra").join("unused.patch");
    fs::create_dir_all(patch_path.parent().unwrap()).unwrap();
    fs::write(&patch_path, "diff --git a/README.md b/README.md\n").unwrap();
    let rehearsal = TaskDeliveryRehearsal {
        base_head: base_head.clone(),
        worktree_path: root.clone(),
        rehearsed_patch_path: patch_path,
        commit_message: QueueCommitMessage {
            subject: "Apply after final replay retry".to_owned(),
            body: None,
        },
    };

    let outcome = QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
        .apply_rehearsed_run_patch_to_target(&mut item, &repo, &rehearsal)
        .unwrap();

    assert!(matches!(
        outcome,
        TaskDeliveryTargetReplayOutcome::StaleTargetHead { expected, actual }
            if expected == base_head && actual == actual_head
    ));
    assert_eq!(item.phase, QueuePhase::CheckClean);
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn task_delivery_recovers_already_applied_started_replay() {
    let (_temp, root) = temp_git_repo();
    let (store, metadata) = completed_workflow_apply_fixture(&root, "after stage lock retry\n");
    let (queue_store, item_id, _) = persist_dirty_started_replay_queue_item(
        &root,
        &store,
        &metadata,
        "Recover started replay",
        Some("Recovered body"),
    );
    assert_eq!(store.read_metadata().unwrap().status, TaskStatus::Completed);

    let retry_report = QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
        .drain()
        .await
        .unwrap();

    assert_eq!(retry_report.processed, 1);
    assert!(retry_report.blocked.is_none());
    let repo = GitRepo::require(&root).unwrap();
    assert!(
        repo.is_clean().unwrap(),
        "{}",
        repo.status_porcelain().unwrap()
    );
    assert_eq!(store.read_metadata().unwrap().status, TaskStatus::Completed);
    let subject = crate::git::run_git_at(&root, ["log", "-1", "--pretty=%s"]).unwrap();
    assert_eq!(subject.trim(), "Recover started replay");
    let body = crate::git::run_git_at(&root, ["log", "-1", "--pretty=%b"]).unwrap();
    assert!(body.contains("Recovered body"));
    let final_item = queue_store.read_item(item_id).unwrap();
    assert_eq!(final_item.status, QueueItemStatus::Succeeded);
    let logs = queue_store.read_logs(item_id).unwrap();
    assert!(logs.contains("recovered already-applied task delivery patch"));
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn task_delivery_recovers_clean_post_commit_crash_without_replay() {
    let (_temp, root) = temp_git_repo();
    let repo = GitRepo::require(&root).unwrap();
    let base_head = repo.head_sha().unwrap();
    let (store, metadata) = completed_workflow_apply_fixture(&root, "post commit recovery\n");
    let patch_path = store
        .patch_path_for_step(&metadata, crate::artifacts::FINAL_PATCH_SELECTOR)
        .unwrap();
    let (queue_store, item_id, rehearsed_patch_path) = persist_started_replay_queue_item(
        &root,
        metadata.id,
        &base_head,
        &patch_path,
        Some("Queued generated subject"),
        true,
    );

    let apply = GitRepo::apply_patch_clean_at(&root, &rehearsed_patch_path).unwrap();
    assert!(apply.success, "{}", apply.stderr);
    repo.stage_all().unwrap();
    repo.commit("Actual target subject", Some("Actual body"))
        .unwrap();
    let committed_head = repo.head_sha().unwrap();
    let committed_at = head_commit_time(&root);
    let committed_snapshot = status_and_index_snapshot(&root);
    assert!(repo.is_clean().unwrap());
    assert_eq!(store.read_metadata().unwrap().git_commit, None);

    assert_eq!(queue_store.recover_interrupted().unwrap(), 1);
    let retried = queue_store.retry_item(item_id).unwrap();
    assert_eq!(retried.status, QueueItemStatus::Pending);
    assert!(
        retried
            .task_delivery_rehearsal
            .as_ref()
            .is_some_and(|rehearsal| rehearsal.target_replay_started
                && rehearsal.base_head.as_deref() == Some(base_head.as_str())
                && rehearsal.rehearsed_patch_path.as_ref() == Some(&rehearsed_patch_path))
    );

    let report = QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
        .drain()
        .await
        .unwrap();

    assert_eq!(report.processed, 1);
    assert!(report.blocked.is_none());
    assert_eq!(repo.head_sha().unwrap(), committed_head);
    assert_eq!(status_and_index_snapshot(&root), committed_snapshot);
    assert!(repo.is_clean().unwrap());
    let final_item = queue_store.read_item(item_id).unwrap();
    assert_eq!(final_item.status, QueueItemStatus::Succeeded);
    let delivered = store.read_metadata().unwrap();
    assert_eq!(delivered.status, TaskStatus::Completed);
    let git_commit = delivered.git_commit.expect("git commit metadata");
    assert_eq!(git_commit.sha, committed_head);
    assert_eq!(
        git_commit.subject.as_deref(),
        Some("Queued generated subject")
    );
    assert_eq!(git_commit.branch, None);
    assert_eq!(git_commit.committed_at, committed_at);
    assert_eq!(delivered.pull_request, None);
    let actual_subject = crate::git::run_git_at(&root, ["log", "-1", "--pretty=%s"]).unwrap();
    assert_eq!(actual_subject.trim(), "Actual target subject");
    let logs = queue_store.read_logs(item_id).unwrap();
    assert!(logs.contains("recovered already-committed task delivery patch"));

    let mut dependent = TaskMetadata::new("workflow", root.clone(), None, TaskKind::Workflow, 1);
    dependent.depends_on = vec![metadata.id];
    let evaluation = evaluate_task_dependencies(&root, &dependent);
    assert!(matches!(
        evaluation.dependencies[0].state,
        TaskDependencyState::Satisfied(ref detail) if detail == "committed to target"
    ));
    assert!(evaluation.is_satisfied());
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn task_delivery_recovery_blocks_clean_post_commit_mismatch_without_mutating_target() {
    enum Case {
        NonDirectChild,
        DiffMismatch,
    }

    for case in [Case::NonDirectChild, Case::DiffMismatch] {
        let (_temp, root) = temp_git_repo();
        let repo = GitRepo::require(&root).unwrap();
        let base_head = repo.head_sha().unwrap();
        let (store, metadata) = completed_workflow_apply_fixture(&root, "expected recovery\n");
        let patch_path = store
            .patch_path_for_step(&metadata, crate::artifacts::FINAL_PATCH_SELECTOR)
            .unwrap();
        let (queue_store, item_id, _) = persist_started_replay_queue_item(
            &root,
            metadata.id,
            &base_head,
            &patch_path,
            Some("Should not recover mismatch"),
            false,
        );

        let expected_error = match case {
            Case::NonDirectChild => {
                fs::write(root.join("README.md"), "first target advance\n").unwrap();
                commit_all(&root, "first target advance");
                fs::write(root.join("README.md"), "second target advance\n").unwrap();
                commit_all(&root, "second target advance");
                "does not match recorded base HEAD"
            }
            Case::DiffMismatch => {
                fs::write(root.join("README.md"), "different direct child\n").unwrap();
                commit_all(&root, "different direct child");
                "differs from the committed target diff"
            }
        };
        let before_head = repo.head_sha().unwrap();
        let before_snapshot = status_and_index_snapshot(&root);
        assert!(repo.is_clean().unwrap());

        let report = QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
            .drain()
            .await
            .unwrap();

        let blocked = report.blocked.expect("blocked queue item");
        assert_eq!(blocked.status, QueueItemStatus::Blocked);
        assert!(
            blocked
                .error
                .as_deref()
                .is_some_and(|error| error.contains(expected_error)),
            "{blocked:?}"
        );
        assert_eq!(repo.head_sha().unwrap(), before_head);
        assert_eq!(status_and_index_snapshot(&root), before_snapshot);
        assert!(repo.is_clean().unwrap());
        assert_eq!(store.read_metadata().unwrap().git_commit, None);
        let final_item = queue_store.read_item(item_id).unwrap();
        assert_eq!(final_item.status, QueueItemStatus::Blocked);
        let logs = queue_store.read_logs(item_id).unwrap();
        assert!(logs.contains(expected_error));
    }
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn task_delivery_recovery_dirty_diff_mismatch_preserves_untracked_index_state() {
    let (_temp, root) = temp_git_repo();
    let (store, metadata) =
        completed_task_delivery_new_file_fixture(&root, "NEW.txt", "from task\n");
    let (queue_store, item_id, rehearsed_patch_path) = persist_dirty_started_replay_queue_item(
        &root,
        &store,
        &metadata,
        "Do not recover changed patch",
        None,
    );
    assert_eq!(
        fs::read_to_string(root.join("NEW.txt")).unwrap(),
        "from task\n"
    );
    let patch = fs::read_to_string(&rehearsed_patch_path).unwrap();
    let tampered_patch = tamper_new_file_patch_index_line(&patch);
    assert_ne!(tampered_patch, patch);
    fs::write(&rehearsed_patch_path, tampered_patch).unwrap();
    let reverse = run_git_raw_at(
        &root,
        [
            "apply",
            "--reverse",
            "--check",
            rehearsed_patch_path.as_str(),
        ],
    )
    .unwrap();
    assert!(reverse.success, "{}", reverse.stderr);

    let before_snapshot = status_and_index_snapshot(&root);
    assert!(before_snapshot.0.contains("?? NEW.txt"));
    assert!(before_snapshot.1.lines().any(|line| line == "NEW.txt"));

    let retry_report = QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
        .drain()
        .await
        .unwrap();

    let blocked_after_retry = retry_report.blocked.expect("blocked after retry");
    assert_eq!(blocked_after_retry.status, QueueItemStatus::Blocked);
    assert!(
        blocked_after_retry
            .error
            .as_deref()
            .is_some_and(|error| error.contains("preserved rehearsed patch differs"))
    );
    assert_eq!(status_and_index_snapshot(&root), before_snapshot);
    assert_eq!(store.read_metadata().unwrap().status, TaskStatus::Completed);
    let final_item = queue_store.read_item(item_id).unwrap();
    assert_eq!(final_item.status, QueueItemStatus::Blocked);
    let logs = queue_store.read_logs(item_id).unwrap();
    assert!(logs.contains("preserved rehearsed patch differs from the dirty target diff"));
    assert!(!logs.contains("reverse patch validation failed"));
}

#[tokio::test]
async fn truncated_preserved_rehearsed_patch_blocks_started_replay_recovery() {
    let (_temp, root) = temp_git_repo();
    let (store, metadata) =
        completed_task_delivery_new_file_fixture(&root, "NEW.txt", "from task\n");
    let (queue_store, item_id, rehearsed_patch_path) = persist_dirty_started_replay_queue_item(
        &root,
        &store,
        &metadata,
        "Do not commit truncated patch",
        None,
    );
    fs::write(&rehearsed_patch_path, "diff --git a/NEW.txt b/NEW.txt\n").unwrap();

    let before_head = GitRepo::require(&root).unwrap().head_sha().unwrap();
    let before_snapshot = status_and_index_snapshot(&root);
    assert!(before_snapshot.0.contains("?? NEW.txt"));

    let retry_report = QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
        .drain()
        .await
        .unwrap();

    let blocked_after_retry = retry_report.blocked.expect("blocked after retry");
    assert_eq!(blocked_after_retry.status, QueueItemStatus::Blocked);
    assert!(
        blocked_after_retry
            .error
            .as_deref()
            .is_some_and(|error| error.contains("preserved rehearsed patch failed reverse-check"))
    );
    assert_eq!(
        GitRepo::require(&root).unwrap().head_sha().unwrap(),
        before_head
    );
    assert_eq!(status_and_index_snapshot(&root), before_snapshot);
    assert_eq!(store.read_metadata().unwrap().status, TaskStatus::Completed);

    let final_item = queue_store.read_item(item_id).unwrap();
    let rehearsal = final_item
        .task_delivery_rehearsal
        .as_ref()
        .expect("rehearsal metadata");
    assert_eq!(rehearsal.attempt_count, 1);
    assert!(rehearsal.target_replay_started);
    let logs = queue_store.read_logs(item_id).unwrap();
    assert!(logs.contains("preserved rehearsed patch failed reverse-check"));
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn queued_git_apply_three_way_recovery_completes_staged_without_continue() {
    let (_temp, root) = temp_git_repo();
    let patch_path = prepare_apply_three_way_conflict_patch(&root, "apply side\n", "target side\n");
    let args = vec![
        "apply".to_owned(),
        "--3way".to_owned(),
        patch_path.to_string(),
    ];
    enqueue_git_command(&root, args.clone(), false).unwrap();

    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "queue_conflict_resolution".to_owned(),
        vec![FakeAction::json_with_effects(
            resolved_response("resolved apply"),
            [FakeEffect::write_file_and_stage(
                "README.md".to_owned(),
                "resolved apply\n".to_owned(),
            )],
        )],
    )]));
    let mut adapters = HarnessAdapterMap::new();
    adapters.insert(HarnessKind::Codex, fake);

    let report = QueueExecutor::new(root.clone(), adapters)
        .drain()
        .await
        .unwrap();

    assert!(report.blocked.is_none());
    assert_eq!(report.processed, 2);
    assert_eq!(
        fs::read_to_string(root.join("README.md")).unwrap(),
        "resolved apply\n"
    );
    assert_eq!(
        staged_files(&GitRepo::require(&root).unwrap()).unwrap(),
        vec!["README.md".to_owned()]
    );
    let item = QueueStore::new(root.clone())
        .list_items()
        .unwrap()
        .into_iter()
        .find(|item| matches!(&item.kind, QueueItemKind::GitCommand { args: item_args, .. } if item_args == &args))
        .expect("apply queue item");
    assert_eq!(item.status, QueueItemStatus::Succeeded);
    assert!(item.ai_conflict_recovery_attempted);
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn task_delivery_retry_after_failed_ai_recovery_does_not_invoke_ai_again() {
    let (_temp, root) = temp_git_repo();
    let (_store, metadata) = completed_task_delivery_fixture(&root, "run side\n");
    fs::write(root.join("README.md"), "target side\n").unwrap();
    commit_all(&root, "advance target");
    enqueue_task_commit(&root, metadata.id, crate::artifacts::FINAL_PATCH_SELECTOR).unwrap();

    let first_fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "queue_conflict_resolution".to_owned(),
        vec![FakeAction::json(resolved_response("claimed resolved"))],
    )]));
    let mut first_adapters = HarnessAdapterMap::new();
    first_adapters.insert(HarnessKind::Codex, first_fake.clone());
    let first_report = QueueExecutor::new(root.clone(), first_adapters)
        .drain()
        .await
        .unwrap();
    let blocked = first_report.blocked.expect("blocked queue item");
    assert_eq!(blocked.status, QueueItemStatus::Conflict);
    assert_eq!(first_fake.requests().len(), 1);

    let queue_store = QueueStore::new(root.clone());
    let retried = queue_store.retry_item(blocked.id).unwrap();
    assert!(retried.ai_conflict_recovery_attempted);
    let second_fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "queue_conflict_resolution".to_owned(),
        vec![FakeAction::json_with_effects(
            resolved_response("would resolve"),
            [FakeEffect::write_file_and_stage(
                "README.md".to_owned(),
                "would resolve\n".to_owned(),
            )],
        )],
    )]));
    let mut second_adapters = HarnessAdapterMap::new();
    second_adapters.insert(HarnessKind::Codex, second_fake.clone());
    let second_report = QueueExecutor::new(root.clone(), second_adapters)
        .drain()
        .await
        .unwrap();

    let blocked_again = second_report.blocked.expect("blocked after retry");
    assert_eq!(blocked_again.status, QueueItemStatus::Conflict);
    assert!(second_fake.requests().is_empty());
    let item = queue_store.read_item(blocked.id).unwrap();
    assert!(item.ai_conflict_recovery_attempted);
    assert_eq!(item.status, QueueItemStatus::Conflict);
    assert_eq!(
        item.error.as_deref(),
        Some(AI_CONFLICT_RECOVERY_FAILED_ERROR)
    );
    assert!(
        item.conflict_resolution
            .as_ref()
            .and_then(|metadata| metadata.pooled_worktree_path.as_ref())
            .is_some()
    );
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn queue_commit_recovery_skips_commit_message_when_continue_already_committed() {
    let (_temp, root) = temp_git_repo();
    let args = prepare_direct_git_conflict(&root, DirectGitConflictCase::Merge);
    enqueue_git_command(&root, args, true).unwrap();
    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "queue_conflict_resolution".to_owned(),
        vec![FakeAction::json_with_effects(
            resolved_response("resolved merge commit"),
            [FakeEffect::write_file_and_stage(
                "README.md".to_owned(),
                "resolved merge commit\n".to_owned(),
            )],
        )],
    )]));
    let mut adapters = HarnessAdapterMap::new();
    adapters.insert(HarnessKind::Codex, fake.clone());

    let report = QueueExecutor::new(root.clone(), adapters)
        .drain()
        .await
        .unwrap();

    assert!(report.blocked.is_none());
    let repo = GitRepo::require(&root).unwrap();
    assert!(
        repo.is_clean().unwrap(),
        "{}",
        repo.status_porcelain().unwrap()
    );
    assert_eq!(
        fake.requests()
            .iter()
            .filter(|request| request.step_id == "queue_commit_message")
            .count(),
        0
    );
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn queue_commit_recovery_commits_staged_apply_three_way_resolution() {
    let (_temp, root) = temp_git_repo();
    let patch_path = prepare_apply_three_way_conflict_patch(&root, "apply side\n", "target side\n");
    let args = vec![
        "apply".to_owned(),
        "--3way".to_owned(),
        patch_path.to_string(),
    ];
    enqueue_git_command(&root, args, true).unwrap();
    let fake = Arc::new(FakeHarnessAdapter::with_actions([
        (
            "queue_conflict_resolution".to_owned(),
            vec![FakeAction::json_with_effects(
                resolved_response("resolved queue commit"),
                [FakeEffect::write_file_and_stage(
                    "README.md".to_owned(),
                    "resolved queue commit\n".to_owned(),
                )],
            )],
        ),
        (
            "queue_commit_message".to_owned(),
            vec![FakeAction::json(json!({
                "subject": "Commit recovered apply",
                "body": null
            }))],
        ),
    ]));
    let mut adapters = HarnessAdapterMap::new();
    adapters.insert(HarnessKind::Codex, fake.clone());

    let report = QueueExecutor::new(root.clone(), adapters)
        .drain()
        .await
        .unwrap();

    assert!(report.blocked.is_none());
    assert!(GitRepo::require(&root).unwrap().is_clean().unwrap());
    let subject = crate::git::run_git_at(&root, ["log", "-1", "--pretty=%s"]).unwrap();
    assert_eq!(subject.trim(), "Commit recovered apply");
    assert_eq!(
        fake.requests()
            .iter()
            .filter(|request| request.step_id == "queue_commit_message")
            .count(),
        1
    );
}

#[tokio::test]
async fn task_delivery_recovery_refuses_extra_dirty_paths() {
    let (_temp, root) = temp_git_repo();
    let (store, metadata) = completed_task_delivery_fixture(&root, "patch plus extra path\n");
    let initial_head = GitRepo::require(&root).unwrap().head_sha().unwrap();
    let (queue_store, item_id, _) = persist_dirty_started_replay_queue_item(
        &root,
        &store,
        &metadata,
        "Should not recover extra",
        None,
    );
    fs::write(root.join("UNRELATED.txt"), "extra\n").unwrap();

    let retry_report = QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
        .drain()
        .await
        .unwrap();

    let blocked_after_retry = retry_report.blocked.expect("blocked after retry");
    assert_eq!(blocked_after_retry.status, QueueItemStatus::Blocked);
    assert!(
        blocked_after_retry
            .error
            .as_deref()
            .is_some_and(|error| error.contains("dirty paths outside patch scope"))
    );
    let repo = GitRepo::require(&root).unwrap();
    assert_eq!(repo.head_sha().unwrap(), initial_head);
    assert_eq!(store.read_metadata().unwrap().status, TaskStatus::Completed);
    assert!(!repo.is_clean().unwrap());
    let logs = queue_store.read_logs(item_id).unwrap();
    assert!(logs.contains("dirty paths outside patch scope: UNRELATED.txt"));
}

#[tokio::test]
async fn task_delivery_recovery_ignores_dirty_target_without_started_replay() {
    let (_temp, root) = temp_git_repo();
    let (store, metadata) = completed_task_delivery_fixture(&root, "manually applied\n");
    let initial_head = GitRepo::require(&root).unwrap().head_sha().unwrap();
    let item_id =
        enqueue_task_commit(&root, metadata.id, crate::artifacts::FINAL_PATCH_SELECTOR).unwrap();
    let queue_store = QueueStore::new(root.clone());
    for mut item in queue_store.list_items().unwrap() {
        if matches!(item.kind, QueueItemKind::RemoteSync { .. }) {
            item.mark_finished(QueueItemStatus::Succeeded);
            queue_store.write_item(&item).unwrap();
        }
    }
    let patch_path = store
        .patch_path_for_step(&metadata, crate::artifacts::FINAL_PATCH_SELECTOR)
        .unwrap();
    let apply = GitRepo::apply_patch_clean_at(&root, &patch_path).unwrap();
    assert!(apply.success);

    let mut item = queue_store.read_item(item_id).unwrap();
    item.generated_commit_message = Some(QueueCommitMessage {
        subject: "Do not recover manual patch".to_owned(),
        body: None,
    });
    queue_store.write_item(&item).unwrap();

    let report = QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
        .drain()
        .await
        .unwrap();

    let blocked = report.blocked.expect("blocked queue item");
    assert_eq!(blocked.status, QueueItemStatus::Blocked);
    assert!(
        blocked
            .error
            .as_deref()
            .is_some_and(|error| error.contains("uncommitted changes"))
    );
    let repo = GitRepo::require(&root).unwrap();
    assert_eq!(repo.head_sha().unwrap(), initial_head);
    assert!(!repo.is_clean().unwrap());
    assert_eq!(store.read_metadata().unwrap().status, TaskStatus::Completed);
    let final_item = queue_store.read_item(item_id).unwrap();
    assert_eq!(final_item.status, QueueItemStatus::Blocked);
    assert!(final_item.task_delivery_rehearsal.is_none());
    let logs = queue_store.read_logs(item_id).unwrap();
    assert!(!logs.contains("recovered already-applied task delivery patch"));
}

#[test]
fn task_delivery_repeated_stale_target_head_blocks_after_retry() {
    let (_temp, root) = temp_git_repo();
    let executor = QueueExecutor::new(root.clone(), HarnessAdapterMap::new());
    let task_id = Uuid::new_v4();
    let mut item = QueueItem::new(
        QueueItemKind::TaskDelivery {
            task_id,
            step: crate::artifacts::FINAL_PATCH_SELECTOR.to_owned(),
            destination: QueueTaskDeliveryDestination::CurrentBranch { push: None },
        },
        QueueItemSource::Task { task_id },
    );
    item.task_delivery_rehearsal = Some(QueueTaskDeliveryRehearsalMetadata {
        base_head: Some("old".to_owned()),
        attempt_count: 1,
        pooled_worktree_path: Some(root.join(".forgra/worktrees/pool/slot-1")),
        rehearsed_patch_path: None,
        failure_reason: None,
        target_head_ref: None,
        target_replay_started: false,
    });
    executor.store.write_item(&item).unwrap();
    let mut stale_retries = 0;
    let mut attempt_count = 1;

    executor
        .retry_or_block_stale_task_delivery(
            &mut item,
            &mut stale_retries,
            &mut attempt_count,
            "old".to_owned(),
            "new".to_owned(),
            "rehearsal",
        )
        .unwrap();
    assert_eq!(stale_retries, 1);
    assert_eq!(attempt_count, 2);
    assert_eq!(item.status, QueueItemStatus::Pending);
    assert!(item.task_delivery_rehearsal.is_none());
    assert!(
        executor
            .store
            .read_logs(item.id)
            .unwrap()
            .contains("retrying task delivery rehearsal")
    );
    item.task_delivery_rehearsal = Some(QueueTaskDeliveryRehearsalMetadata {
        base_head: Some("new".to_owned()),
        attempt_count: 2,
        pooled_worktree_path: Some(root.join(".forgra/worktrees/pool/slot-1")),
        rehearsed_patch_path: None,
        failure_reason: None,
        target_head_ref: None,
        target_replay_started: false,
    });

    let error = executor
        .retry_or_block_stale_task_delivery(
            &mut item,
            &mut stale_retries,
            &mut attempt_count,
            "new".to_owned(),
            "newer".to_owned(),
            "final target replay",
        )
        .unwrap_err();
    assert!(format!("{error:#}").contains("retry limit exceeded"));
    assert_eq!(item.status, QueueItemStatus::Blocked);
    assert!(
        item.error
            .as_deref()
            .is_some_and(|error| error.contains("retry limit exceeded"))
    );
    assert_eq!(
        item.task_delivery_rehearsal
            .as_ref()
            .and_then(|rehearsal| rehearsal.failure_reason.as_deref()),
        Some("target HEAD changed from new to newer during final target replay")
    );
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn task_delivery_blocks_when_stale_retry_removes_original_target_cwd() {
    let (_temp, root) = temp_git_repo();
    fs::create_dir_all(root.join("pkg")).unwrap();
    fs::write(root.join("pkg/README.md"), "base\n").unwrap();
    commit_all(&root, "add nested readme");
    let (store, mut metadata) =
        completed_task_delivery_path_fixture(&root, "pkg/README.md", "task side\n");
    metadata.target = root.join("pkg");
    metadata.input = Some(WorkflowInput {
        user_prompt: "nested target removed during retry".to_owned(),
        target: metadata.target.clone(),
        input: None,
        image_attachments: Vec::new(),
    });
    store.replace_metadata(&metadata).unwrap();
    let marker = root.join(".forgra").join("remove-nested-once.marker");
    let command = remove_nested_target_once_command(
        &root,
        "remove-nested-once-check",
        &marker,
        "pkg",
        "pkg/README.md",
    );
    write_queue_tests_config(&root, vec![command]);
    enqueue_task_commit(&root, metadata.id, crate::artifacts::FINAL_PATCH_SELECTOR).unwrap();

    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "queue_commit_message".to_owned(),
        vec![FakeAction::json(json!({
            "subject": "Discarded stale nested message",
            "body": null
        }))],
    )]));
    let mut adapters = HarnessAdapterMap::new();
    adapters.insert(HarnessKind::Codex, fake.clone());

    let report = QueueExecutor::new(root.clone(), adapters)
        .drain()
        .await
        .unwrap();

    let blocked = report.blocked.expect("blocked queue item");
    assert_eq!(blocked.status, QueueItemStatus::Blocked);
    assert!(
        blocked
            .error
            .as_deref()
            .is_some_and(|error| error.contains("task launch cwd no longer exists"))
    );
    assert!(!metadata.target.exists());
    assert_eq!(
        fake.requests()
            .iter()
            .filter(|request| request.step_id == "queue_commit_message")
            .count(),
        1
    );
    let logs = QueueStore::new(root.clone()).read_logs(blocked.id).unwrap();
    assert!(logs.contains("retrying task delivery rehearsal"));
    assert!(GitRepo::require(&root).unwrap().is_clean().unwrap());
}

#[test]
fn retry_preserves_rehearsed_patch_after_target_replay_started() {
    let (_temp, root) = temp_git_repo();
    let queue_store = QueueStore::new(root.clone());
    let patch_path = queue_store.rehearsed_patch_path(Uuid::new_v4(), 1);
    fs::create_dir_all(patch_path.parent().unwrap()).unwrap();
    fs::write(&patch_path, "diff --git a/README.md b/README.md\n").unwrap();

    let task_id = Uuid::new_v4();
    let mut metadata = crate::artifacts::TaskMetadata::new(
        "ask",
        root.clone(),
        None,
        crate::artifacts::TaskKind::Workflow,
        1,
    );
    metadata.id = task_id;
    metadata.status = crate::artifacts::TaskStatus::Completed;
    crate::artifacts::ArtifactStore::create(&root, &metadata).unwrap();
    let mut item = QueueItem::new(
        QueueItemKind::TaskDelivery {
            task_id,
            step: crate::artifacts::FINAL_PATCH_SELECTOR.to_owned(),
            destination: QueueTaskDeliveryDestination::CurrentBranch { push: None },
        },
        QueueItemSource::Task { task_id },
    );
    item.status = QueueItemStatus::Blocked;
    item.phase = QueuePhase::Staging;
    item.error = Some("index lock".to_owned());
    item.task_delivery_rehearsal = Some(QueueTaskDeliveryRehearsalMetadata {
        base_head: Some("HEAD".to_owned()),
        attempt_count: 1,
        pooled_worktree_path: Some(root.join(".forgra").join("worktrees").join("pooled")),
        rehearsed_patch_path: Some(patch_path.clone()),
        failure_reason: Some("staging failed".to_owned()),
        target_head_ref: Some(format!("refs/heads/{}", current_branch(&root))),
        target_replay_started: true,
    });
    queue_store.write_item(&item).unwrap();

    let retried = queue_store.retry_item(item.id).unwrap();

    assert_eq!(retried.status, QueueItemStatus::Pending);
    assert!(retried.error.is_none());
    assert!(patch_path.exists());
    let rehearsal = retried
        .task_delivery_rehearsal
        .as_ref()
        .expect("preserved rehearsal metadata");
    assert!(rehearsal.target_replay_started);
    assert_eq!(rehearsal.rehearsed_patch_path.as_ref(), Some(&patch_path));
    assert!(rehearsal.pooled_worktree_path.is_none());
    assert!(rehearsal.failure_reason.is_none());
}

#[test]
fn running_items_recover_as_interrupted() {
    let (_temp, root) = temp_git_repo();
    let store = QueueStore::new(root);
    let mut item = QueueItem::new(
        QueueItemKind::GitCommand {
            args: vec!["status".to_owned()],
            queue_commit: false,
            stage_all: false,
        },
        QueueItemSource::User {
            label: "test".to_owned(),
        },
    );
    item.status = QueueItemStatus::Running;
    store.write_item(&item).unwrap();

    assert_eq!(store.recover_interrupted().unwrap(), 1);
    let recovered = store.read_item(item.id).unwrap();
    assert_eq!(recovered.status, QueueItemStatus::Interrupted);
}

#[test]
fn corrupt_queue_item_is_quarantined_by_listing() {
    let (_temp, root) = temp_git_repo();
    let store = QueueStore::new(root);
    let good = QueueItem::new(
        QueueItemKind::GitCommand {
            args: vec!["status".to_owned()],
            queue_commit: false,
            stage_all: false,
        },
        QueueItemSource::User {
            label: "good".to_owned(),
        },
    );
    store.write_item(&good).unwrap();
    let corrupt_id = Uuid::new_v4();
    fs::write(store.item_path(corrupt_id), "{").unwrap();

    assert!(store.read_item(corrupt_id).is_err());
    let items = store.list_items().unwrap();

    assert_eq!(items.len(), 1);
    assert_eq!(items[0].id, good.id);
    assert!(has_quarantined_file(
        &store.items_dir(),
        &format!("{corrupt_id}.json")
    ));
}

#[tokio::test]
async fn unsupported_started_replay_cannot_recover_or_change_checkout() {
    let (_temp, root) = temp_git_repo();
    let (store, metadata) = completed_workflow_apply_fixture(&root, "incomplete replay\n");
    let (queue, id, _) = persist_dirty_started_replay_queue_item(
        &root,
        &store,
        &metadata,
        "Incomplete replay",
        None,
    );
    let path = queue.item_path(id);
    let item: serde_json::Value = read_json(&path).unwrap();
    let repo = GitRepo::require(&root).unwrap();
    let head = repo.head_sha().unwrap();
    let snapshot = status_and_index_snapshot(&root);
    for field in ["target_head_ref", "base_head", "rehearsed_patch_path"] {
        let mut value = item.clone();
        value["task_delivery_rehearsal"]
            .as_object_mut()
            .unwrap()
            .remove(field)
            .unwrap();
        write_json(&path, &value).unwrap();
        let bytes = fs::read(&path).unwrap();
        let error = queue.read_item(id).unwrap_err();
        assert!(error.is::<crate::artifacts::UnsupportedRecord>());
        assert!(error.to_string().contains(field));
        assert!(queue.recover_interrupted().is_err());
        assert!(
            QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
                .drain()
                .await
                .is_err()
        );
        assert_eq!(fs::read(&path).unwrap(), bytes);
        assert_eq!(repo.head_sha().unwrap(), head);
        assert_eq!(status_and_index_snapshot(&root), snapshot);
    }
}

#[tokio::test]
async fn queued_git_commit_retry_validates_settings_before_staging_or_git() {
    let (_temp, root) = temp_git_repo();
    let store = QueueStore::new(root.clone());
    let mut item = QueueItem::new(
        QueueItemKind::GitCommand {
            args: vec!["branch".into(), "unexpected".into()],
            queue_commit: true,
            stage_all: true,
        },
        QueueItemSource::User {
            label: "retry".into(),
        },
    );
    item.status = QueueItemStatus::Failed;
    store.write_item(&item).unwrap();
    store.retry_item(item.id).unwrap();
    write_json(
        crate::artifacts::forgra_root(&root).join("config.json"),
        &json!({"queue":{"checks":[]}}),
    )
    .unwrap();
    fs::write(root.join("example.txt"), "unstaged").unwrap();
    let before = status_and_index_snapshot(&root);
    let error = QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
        .drain()
        .await
        .unwrap_err();
    assert!(format!("{error:#}").contains("checks"));
    assert_eq!(status_and_index_snapshot(&root), before);
    assert!(!root.join(".git/refs/heads/unexpected").exists());
    assert_eq!(
        store.read_item(item.id).unwrap().status,
        QueueItemStatus::Pending
    );
}

#[tokio::test]
async fn unsupported_item_prevents_recovery_and_git_without_hiding_valid_items() {
    let (_temp, root) = temp_git_repo();
    let store = QueueStore::new(root.clone());
    let pending_item = QueueItem::new(
        QueueItemKind::GitCommand {
            args: vec!["branch".into(), "unexpected".into()],
            queue_commit: false,
            stage_all: false,
        },
        QueueItemSource::User {
            label: "pending".into(),
        },
    );
    store.write_item(&pending_item).unwrap();
    let pending = pending_item.id;
    let invalid = enqueue_git_command(&root, vec!["status".into()], false).unwrap();
    let path = store.item_path(invalid);
    let item = store.read_item(invalid).unwrap();
    let mut value: serde_json::Value = read_json(&path).unwrap();
    value["kind"]["unknown"] = json!(true);
    write_json(&path, &value).unwrap();
    let bytes = fs::read(&path).unwrap();
    assert!(
        store
            .read_item(invalid)
            .unwrap_err()
            .is::<crate::artifacts::UnsupportedRecord>()
    );
    assert!(store.write_item(&item).is_err());
    assert!(store.recover_interrupted().is_err());
    let error = QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
        .drain()
        .await
        .unwrap_err();
    assert!(format!("{error:#}").contains(path.as_str()));
    let items = store.list_items().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].id, pending);
    assert_eq!(items[0].status, QueueItemStatus::Pending);
    assert!(!root.join(".git/refs/heads/unexpected").exists());
    assert_eq!(fs::read(&path).unwrap(), bytes);
}

#[tokio::test]
async fn drain_stops_when_queue_item_corruption_is_quarantined() {
    let (_temp, root) = temp_git_repo();
    let store = QueueStore::new(root.clone());
    let pending = QueueItem::new(
        QueueItemKind::GitCommand {
            args: vec!["status".to_owned()],
            queue_commit: false,
            stage_all: false,
        },
        QueueItemSource::User {
            label: "pending".to_owned(),
        },
    );
    store.write_item(&pending).unwrap();
    let corrupt_id = Uuid::new_v4();
    fs::write(store.item_path(corrupt_id), "{").unwrap();

    let error = QueueExecutor::new(root, HarnessAdapterMap::new())
        .drain()
        .await
        .unwrap_err();

    assert!(format!("{error:#}").contains("corrupt queue item"));
    assert_eq!(
        store.read_item(pending.id).unwrap().status,
        QueueItemStatus::Pending
    );
    assert!(has_quarantined_file(
        &store.items_dir(),
        &format!("{corrupt_id}.json")
    ));
}

#[test]
fn corrupt_queue_state_returns_default_and_quarantines_file() {
    let (_temp, root) = temp_git_repo();
    let store = QueueStore::new(root);
    fs::create_dir_all(store.root()).unwrap();
    fs::write(store.state_path(), "{").unwrap();

    let state = store.read_state().unwrap();

    assert_eq!(state, QueueState::default());
    assert!(!store.state_path().exists());
    assert!(has_quarantined_file(&store.root(), "state.json"));
}
