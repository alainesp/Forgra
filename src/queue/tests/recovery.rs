use super::*;

#[tokio::test]
async fn chat_transfer_recovers_dead_queue_worker_before_drain() {
    check_dead_pid_recovery(true).await;
}

#[test]
fn checkout_gate_deleted_unrelated_checkout_does_not_block_migration() {
    let (_temp, root) = temp_git_repo();
    let other = crate::test_support::TestTempDir::new().unwrap();
    let (store, mut metadata) =
        completed_delivery_reconciliation_fixture(&root, TaskStatus::CompletedPendingDelivery);
    metadata.target = Utf8PathBuf::from_path_buf(other.path().join("deleted")).unwrap();
    store.replace_metadata(&metadata).unwrap();
    crate::checkout_gate::check_snapshot(&root, &root).unwrap();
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
