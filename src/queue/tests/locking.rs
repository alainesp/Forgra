use super::*;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn concurrent_queue_drain_returns_busy_and_only_one_executor_runs_item() {
    let (_temp, root) = temp_git_repo();
    let store = QueueStore::new(root.clone());
    let item = QueueItem::new(
        QueueItemKind::GitCommand {
            args: vec!["status".to_owned()],
            queue_commit: false,
            stage_all: false,
        },
        QueueItemSource::User {
            label: "/git".to_owned(),
        },
    );
    let item_id = item.id;
    store.write_item(&item).unwrap();
    let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let entered_tx = Mutex::new(Some(entered_tx));
    let release_rx = Mutex::new(release_rx);
    let first_root = root.clone();
    let first = tokio::spawn(async move {
        QueueExecutor::new(first_root, HarnessAdapterMap::new())
            .with_before_execute_item(move |_| {
                if let Some(tx) = entered_tx.lock().expect("entered lock").take() {
                    tx.send(()).unwrap();
                }
                release_rx
                    .lock()
                    .expect("release lock")
                    .recv_timeout(Duration::from_secs(60))
                    .expect("second drain should return while the first is running");
            })
            .drain()
            .await
            .unwrap()
    });
    entered_rx
        .await
        .expect("first drain entered execution hook");

    let busy = QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
        .drain()
        .await
        .unwrap();

    assert!(busy.busy.is_some());
    assert_eq!(busy.processed, 0);
    assert!(busy.blocked.is_none());
    release_tx.send(()).unwrap();
    let first_report = first.await.unwrap();
    assert_eq!(first_report.processed, 1);
    assert!(first_report.busy.is_none());
    let log = store.read_logs(item_id).unwrap();
    assert_eq!(log.matches("started").count(), 1);
    assert_eq!(
        store.read_item(item_id).unwrap().status,
        QueueItemStatus::Succeeded
    );
}

#[tokio::test]
async fn dead_pid_drain_lock_is_recovered_and_pending_item_drains() {
    let (_temp, root) = temp_git_repo();
    let store = QueueStore::new(root.clone());
    write_test_drain_lock(
        &store,
        json!({
            "pid": dead_test_pid(),
            "started_at": format_lock_timestamp(OffsetDateTime::now_utc()),
            "token": "dead-owner"
        }),
    );
    let item = QueueItem::new(
        QueueItemKind::GitCommand {
            args: vec!["status".to_owned()],
            queue_commit: false,
            stage_all: false,
        },
        QueueItemSource::User {
            label: "/git".to_owned(),
        },
    );
    let item_id = item.id;
    store.write_item(&item).unwrap();

    let report = QueueExecutor::new(root, HarnessAdapterMap::new())
        .drain()
        .await
        .unwrap();

    assert_eq!(report.processed, 1);
    assert!(report.busy.is_none());
    assert!(!store.drain_lock_path().exists());
    assert_eq!(
        store.read_item(item_id).unwrap().status,
        QueueItemStatus::Succeeded
    );
}

#[tokio::test]
async fn dead_pid_drain_lock_recovers_running_items_to_interrupted() {
    check_dead_pid_recovery(false).await;
}

#[tokio::test]
async fn pidless_young_drain_lock_reports_busy() {
    let (_temp, root) = temp_git_repo();
    let store = QueueStore::new(root.clone());
    write_test_drain_lock(
        &store,
        json!({
            "started_at": format_lock_timestamp(OffsetDateTime::now_utc()),
            "token": "missing-pid"
        }),
    );

    let report = QueueExecutor::new(root, HarnessAdapterMap::new())
        .drain()
        .await
        .unwrap();

    let busy = report.busy.expect("busy report");
    assert_eq!(busy.pid, None);
    assert!(busy.diagnostic.contains("no usable pid"));
    assert!(store.drain_lock_path().exists());
}

#[tokio::test]
async fn malformed_old_drain_lock_is_recovered() {
    let (_temp, root) = temp_git_repo();
    let store = QueueStore::new(root.clone());
    write_test_drain_lock(
        &store,
        json!({
            "pid": "not-a-pid",
            "started_at": format_lock_timestamp(
                OffsetDateTime::now_utc() - time::Duration::hours(2)
            ),
            "token": "malformed-pid"
        }),
    );
    let item = QueueItem::new(
        QueueItemKind::GitCommand {
            args: vec!["status".to_owned()],
            queue_commit: false,
            stage_all: false,
        },
        QueueItemSource::User {
            label: "/git".to_owned(),
        },
    );
    store.write_item(&item).unwrap();

    let report = QueueExecutor::new(root, HarnessAdapterMap::new())
        .drain()
        .await
        .unwrap();

    assert_eq!(report.processed, 1);
    assert!(report.busy.is_none());
    assert!(!store.drain_lock_path().exists());
}

#[test]
fn concurrent_task_delivery_enqueue_returns_one_delivery_item() {
    let (_temp, root) = temp_git_repo();
    let (_store, metadata) = completed_task_delivery_fixture(&root, "concurrent delivery\n");
    let task_id = metadata.id;
    let queue_store = QueueStore::new(root.clone());
    queue_store.ensure().unwrap();
    let lock = queue_store.acquire_task_delivery_enqueue_lock().unwrap();
    const CALLER_COUNT: usize = 8;
    let start = Arc::new(Barrier::new(CALLER_COUNT + 1));
    let handles = (0..CALLER_COUNT)
        .map(|_| {
            let root = root.clone();
            let start = start.clone();
            std::thread::spawn(move || {
                start.wait();
                enqueue_task_commit(&root, task_id, crate::artifacts::FINAL_PATCH_SELECTOR)
            })
        })
        .collect::<Vec<_>>();

    start.wait();
    std::thread::sleep(Duration::from_millis(50));
    drop(lock);

    let ids = handles
        .into_iter()
        .map(|handle| handle.join().expect("enqueue thread").unwrap())
        .collect::<Vec<_>>();
    let delivery_item_id = ids[0];
    assert!(ids.iter().all(|id| *id == delivery_item_id));
    let items = queue_store.list_items().unwrap();
    assert_eq!(
        items
            .iter()
            .filter(|item| matches!(item.kind, QueueItemKind::RemoteSync { .. }))
            .count(),
        1
    );
    let delivery_items = items
        .iter()
        .filter(|item| task_delivery_queue_item_matches(item, task_id))
        .collect::<Vec<_>>();
    assert_eq!(delivery_items.len(), 1);
    assert_eq!(delivery_items[0].id, delivery_item_id);
}

#[test]
fn checkout_gate_migrates_missing_owner_until_cancel_and_release() {
    let (_temp, root) = temp_git_repo();
    fs::create_dir_all(crate::artifacts::tasks_root(&root)).unwrap();
    let task_id = Uuid::new_v4();
    let queue = QueueStore::new(root.clone());
    let item = QueueItem::new(
        QueueItemKind::TaskDelivery {
            task_id,
            step: "final".into(),
            destination: QueueTaskDeliveryDestination::current_branch_default_push(),
        },
        QueueItemSource::Task { task_id },
    );
    queue.write_item(&item).unwrap();
    assert!(
        crate::checkout_gate::live_owner_ids(&root, &root)
            .unwrap()
            .contains(&task_id)
    );
    assert!(crate::checkout_gate::release_orphan(&root, task_id).is_err());
    queue.cancel_item(item.id).unwrap();
    assert!(
        crate::checkout_gate::live_owner_ids(&root, &root)
            .unwrap()
            .contains(&task_id)
    );
    crate::checkout_gate::release_orphan(&root, task_id).unwrap();
    assert!(
        !crate::checkout_gate::live_owner_ids(&root, &root)
            .unwrap()
            .contains(&task_id)
    );
    crate::checkout_gate::check_snapshot(&root, &root).unwrap();
}

#[test]
fn scrub_obsolete_codex_trust_warnings_skips_when_queue_drain_is_busy() {
    let (_temp, root) = temp_git_repo();
    write_codex_trust_queue_config(
        &root,
        r#"{
                "harness_profiles": {
                    "danger": {
                        "harness": "codex",
                        "approval_policy": "full_access"
                    }
                },
                "roles": {
                    "plan": "danger"
                }
            }"#,
    );
    let config = load_validated_forgra_config(&root).unwrap();
    let before = crate::codex_trust::evaluate_codex_trust(&root, &config).unwrap();
    let warning = before.role_warning(HarnessRole::WorkflowPlan).unwrap();
    crate::codex_trust::trust_codex_profile(&root, &config, "danger").unwrap();
    let evaluation = crate::codex_trust::evaluate_codex_trust(&root, &config).unwrap();
    let store = QueueStore::new(root);
    let mut item = QueueItem::new(
        QueueItemKind::GitCommand {
            args: vec!["status".to_owned()],
            queue_commit: false,
            stage_all: false,
        },
        QueueItemSource::User {
            label: "/git".to_owned(),
        },
    );
    item.warnings = vec![warning.clone()];
    let item_id = item.id;
    store.write_item(&item).unwrap();
    write_test_drain_lock(
        &store,
        json!({
            "pid": std::process::id(),
            "started_at": format_lock_timestamp(OffsetDateTime::now_utc()),
            "token": "busy-test"
        }),
    );

    assert_eq!(
        store
            .scrub_obsolete_codex_trust_warnings(&evaluation)
            .unwrap(),
        0
    );

    let stored = store.read_item(item_id).unwrap();
    assert_eq!(stored.warnings, [warning]);
    assert!(store.drain_lock_path().exists());
}

#[tokio::test]
async fn completed_queue_cleanup_releases_stale_owner_not_stored_path() {
    let (_temp, root) = temp_git_repo();
    let repo = GitRepo::require(&root).unwrap();
    let queue_store = QueueStore::new(root.clone());
    let task_id = Uuid::new_v4();
    let mut item = QueueItem::new(
        QueueItemKind::TaskDelivery {
            task_id,
            step: crate::artifacts::FINAL_PATCH_SELECTOR.to_owned(),
            destination: QueueTaskDeliveryDestination::CurrentBranch { push: None },
        },
        QueueItemSource::Task { task_id },
    );
    let resolver_step = queue_resolver_pool_step_id(item.id);
    let leaked_worktree = repo
        .acquire_pooled_worktree(task_id, &resolver_step)
        .unwrap();
    let reused_task_id = Uuid::new_v4();
    let reused_step = "different-owner";
    let reused_worktree = repo
        .acquire_pooled_worktree(reused_task_id, reused_step)
        .unwrap();
    item.task_delivery_rehearsal = Some(QueueTaskDeliveryRehearsalMetadata {
        base_head: Some(repo.head_sha().unwrap()),
        attempt_count: 1,
        pooled_worktree_path: Some(reused_worktree.clone()),
        rehearsed_patch_path: None,
        failure_reason: None,
        target_head_ref: None,
        target_replay_started: false,
    });
    item.mark_finished(QueueItemStatus::Succeeded);
    queue_store.write_item(&item).unwrap();
    assert_pool_slot_leased_to(&leaked_worktree, task_id, &resolver_step);
    assert_pool_slot_leased_to(&reused_worktree, reused_task_id, reused_step);

    let report = QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
        .drain()
        .await
        .unwrap();

    assert_eq!(report.processed, 0);
    assert!(report.blocked.is_none());
    assert_pool_slot_idle(&leaked_worktree);
    assert_pool_slot_leased_to(&reused_worktree, reused_task_id, reused_step);
    repo.release_pooled_worktree(&reused_worktree, reused_task_id, reused_step)
        .unwrap();
}
