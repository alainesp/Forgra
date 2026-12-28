use super::*;

fn recording_executor(root: Utf8PathBuf, order: Arc<Mutex<Vec<Uuid>>>) -> QueueExecutor {
    QueueExecutor::new(root, HarnessAdapterMap::new()).with_before_execute_item(move |item| {
        order.lock().expect("execution order lock").push(item.id);
    })
}

fn write_manual_item(
    store: &QueueStore,
    kind: QueueItemKind,
    status: QueueItemStatus,
) -> QueueItem {
    let mut item = QueueItem::new(
        kind,
        QueueItemSource::User {
            label: "/git".to_owned(),
        },
    );
    item.status = status;
    item.error = Some("manual test state".to_owned());
    store.write_item(&item).unwrap();
    item
}

fn blocked_git_head(store: &QueueStore) -> QueueItem {
    write_manual_item(
        store,
        QueueItemKind::GitCommand {
            args: vec!["status".to_owned()],
            queue_commit: false,
            stage_all: false,
        },
        QueueItemStatus::Blocked,
    )
}

fn set_item_status(store: &QueueStore, id: Uuid, status: QueueItemStatus) {
    let mut item = store.read_item(id).unwrap();
    item.status = status;
    item.touch();
    store.write_item(&item).unwrap();
}

fn groups(store: &QueueStore) -> Vec<QueuePriorityGroup> {
    let mut groups = store.read_state().unwrap().priority_groups;
    groups.sort_by_key(|group| group.sequence);
    groups
}

#[tokio::test]
async fn priority_groups_run_before_ordinary_in_fifo_order() {
    let (_temp, root) = temp_git_repo();
    let store = QueueStore::new(root.clone());
    let ordinary = enqueue_git_command(&root, vec!["status".to_owned()], false).unwrap();
    let first = enqueue_priority_git_command(
        &root,
        vec![
            "commit".to_owned(),
            "--allow-empty".to_owned(),
            "-m".to_owned(),
            "one".to_owned(),
        ],
        false,
    )
    .unwrap();
    let second = enqueue_priority_git_command(
        &root,
        vec![
            "commit".to_owned(),
            "--allow-empty".to_owned(),
            "-m".to_owned(),
            "two".to_owned(),
        ],
        false,
    )
    .unwrap();

    let listed = store.list_items().unwrap();
    assert_eq!(listed[0].id, groups(&store)[0].remote_sync_id.unwrap());
    assert_eq!(listed[1].id, first);
    assert_eq!(listed[3].id, second);
    assert_eq!(listed[4].id, ordinary);

    let order = Arc::new(Mutex::new(Vec::new()));
    let report = recording_executor(root.clone(), order.clone())
        .drain()
        .await
        .unwrap();
    assert_eq!(report.processed, 5);
    assert!(report.blocked.is_none());
    let executed = order.lock().unwrap().clone();
    assert_eq!(executed[0], groups(&store)[0].remote_sync_id.unwrap());
    assert_eq!(executed[1], first);
    assert_eq!(executed[2], groups(&store)[1].remote_sync_id.unwrap());
    assert_eq!(executed[3], second);
    assert_eq!(executed[4], ordinary);
    for id in [first, second, ordinary] {
        assert_eq!(
            store.read_item(id).unwrap().status,
            QueueItemStatus::Succeeded
        );
    }
    assert!(store.read_state().unwrap().priority_episode.is_none());
}

#[test]
fn ordinary_enqueue_path_creates_no_priority_group() {
    let (_temp, root) = temp_git_repo();
    let git_id = enqueue_git_command(
        &root,
        vec![
            "commit".to_owned(),
            "--allow-empty".to_owned(),
            "-m".to_owned(),
            "ordinary".to_owned(),
        ],
        false,
    )
    .unwrap();
    let store = QueueStore::new(root);
    let state = store.read_state().unwrap();
    assert!(state.priority_groups.is_empty());
    assert!(state.priority_episode.is_none());
    let listed = store.list_items().unwrap();
    assert_eq!(listed.len(), 2);
    assert_eq!(listed[1].id, git_id);
}

#[tokio::test]
async fn running_item_finishes_before_priority_starts() {
    let (_temp, root) = temp_git_repo();
    let store = QueueStore::new(root.clone());
    let running = write_manual_item(
        &store,
        QueueItemKind::GitCommand {
            args: vec!["status".to_owned()],
            queue_commit: false,
            stage_all: false,
        },
        QueueItemStatus::Running,
    );
    let priority = enqueue_priority_git_command(&root, vec!["status".to_owned()], false).unwrap();

    let report = QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
        .drain()
        .await
        .unwrap();
    assert_eq!(report.processed, 0);
    assert_eq!(report.blocked.expect("running item").id, running.id);
    assert_eq!(
        store.read_item(priority).unwrap().status,
        QueueItemStatus::Pending
    );

    set_item_status(&store, running.id, QueueItemStatus::Succeeded);
    let report = QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
        .drain()
        .await
        .unwrap();
    assert_eq!(report.processed, 1);
    assert_eq!(
        store.read_item(priority).unwrap().status,
        QueueItemStatus::Succeeded
    );
}

#[tokio::test]
async fn only_literal_blocked_heads_are_bypassed() {
    for status in [
        QueueItemStatus::Failed,
        QueueItemStatus::Conflict,
        QueueItemStatus::ConfirmationRequired,
        QueueItemStatus::WaitingForUser,
        QueueItemStatus::Interrupted,
    ] {
        let (_temp, root) = temp_git_repo();
        let store = QueueStore::new(root.clone());
        let head = write_manual_item(
            &store,
            QueueItemKind::GitCommand {
                args: vec!["status".to_owned()],
                queue_commit: false,
                stage_all: false,
            },
            status,
        );
        let priority =
            enqueue_priority_git_command(&root, vec!["status".to_owned()], false).unwrap();
        let report = QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
            .drain()
            .await
            .unwrap();
        assert_eq!(report.processed, 0, "{status:?}");
        assert_eq!(
            report.blocked.expect("head blocks").id,
            head.id,
            "{status:?}"
        );
        assert_eq!(
            store.read_item(priority).unwrap().status,
            QueueItemStatus::Pending,
            "{status:?}"
        );
    }
}

#[tokio::test]
async fn blocked_head_is_bypassed_and_retried_after_priority() {
    let (_temp, root) = temp_git_repo();
    let store = QueueStore::new(root.clone());
    let head = blocked_git_head(&store);
    let priority = enqueue_priority_git_command(&root, vec!["status".to_owned()], false).unwrap();

    let order = Arc::new(Mutex::new(Vec::new()));
    let report = recording_executor(root.clone(), order.clone())
        .drain()
        .await
        .unwrap();
    assert_eq!(report.processed, 2);
    assert!(report.blocked.is_none());
    assert_eq!(
        order.lock().unwrap().as_slice(),
        [priority, head.id].as_slice()
    );
    assert_eq!(
        store.read_item(head.id).unwrap().status,
        QueueItemStatus::Succeeded
    );
    assert!(store.read_state().unwrap().priority_episode.is_none());
}

#[tokio::test]
async fn head_blocked_after_submission_is_bypassed_and_retried() {
    let (_temp, root) = temp_git_repo();
    let store = QueueStore::new(root.clone());
    let ordinary = enqueue_git_command(&root, vec!["status".to_owned()], false).unwrap();
    let priority = enqueue_priority_git_command(&root, vec!["status".to_owned()], false).unwrap();
    set_item_status(&store, ordinary, QueueItemStatus::Blocked);

    let report = QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
        .drain()
        .await
        .unwrap();
    assert_eq!(report.processed, 2);
    assert_eq!(
        store.read_item(priority).unwrap().status,
        QueueItemStatus::Succeeded
    );
    assert_eq!(
        store.read_item(ordinary).unwrap().status,
        QueueItemStatus::Succeeded
    );
}

#[tokio::test]
async fn blocked_prerequisite_blocks_group_then_later_group_retries_it() {
    let (_temp, root) = temp_git_repo();
    let store = QueueStore::new(root.clone());
    let first = enqueue_priority_git_command(
        &root,
        vec![
            "commit".to_owned(),
            "--allow-empty".to_owned(),
            "-m".to_owned(),
            "first".to_owned(),
        ],
        false,
    )
    .unwrap();
    let first_sync = groups(&store)[0].remote_sync_id.unwrap();
    set_item_status(&store, first_sync, QueueItemStatus::Blocked);

    let report = QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
        .drain()
        .await
        .unwrap();
    assert_eq!(report.processed, 0);
    assert_eq!(report.blocked.expect("blocked sync").id, first_sync);
    assert_eq!(
        store.read_item(first).unwrap().status,
        QueueItemStatus::Pending
    );

    let second = enqueue_priority_git_command(&root, vec!["status".to_owned()], false).unwrap();
    let order = Arc::new(Mutex::new(Vec::new()));
    let report = recording_executor(root.clone(), order.clone())
        .drain()
        .await
        .unwrap();
    assert!(report.blocked.is_none(), "{report:?}");
    assert_eq!(
        order.lock().unwrap().as_slice(),
        [second, first_sync, first].as_slice()
    );
    assert_eq!(
        store.read_item(first).unwrap().status,
        QueueItemStatus::Succeeded
    );
}

#[tokio::test]
async fn retry_stops_at_first_reblocked_item() {
    let (_temp, root) = temp_git_repo();
    fs::write(root.join("README.md"), "dirty\n").unwrap();
    let store = QueueStore::new(root.clone());
    let first = enqueue_priority_git_command(
        &root,
        vec![
            "commit".to_owned(),
            "--allow-empty".to_owned(),
            "-m".to_owned(),
            "first".to_owned(),
        ],
        false,
    )
    .unwrap();
    let first_sync = groups(&store)[0].remote_sync_id.unwrap();
    {
        let mut sync = store.read_item(first_sync).unwrap();
        if let QueueItemKind::RemoteSync { allow_dirty, .. } = &mut sync.kind {
            *allow_dirty = false;
        }
        sync.status = QueueItemStatus::Blocked;
        sync.touch();
        store.write_item(&sync).unwrap();
    }
    let head = write_manual_item(
        &store,
        QueueItemKind::RemoteSync {
            reason: "ordinary sync".to_owned(),
            allow_dirty: false,
        },
        QueueItemStatus::Blocked,
    );
    let second = enqueue_priority_git_command(&root, vec!["status".to_owned()], false).unwrap();

    let report = QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
        .drain()
        .await
        .unwrap();
    assert_eq!(report.processed, 2);
    assert_eq!(report.blocked.expect("reblocked sync").id, first_sync);
    assert_eq!(
        store.read_item(second).unwrap().status,
        QueueItemStatus::Succeeded
    );
    assert_eq!(
        store.read_item(first).unwrap().status,
        QueueItemStatus::Pending
    );
    let stored_head = store.read_item(head.id).unwrap();
    assert_eq!(stored_head.status, QueueItemStatus::Blocked);
    assert!(stored_head.started_at.is_none());
    assert!(store.read_state().unwrap().priority_episode.is_none());
}

#[tokio::test]
async fn priority_failure_suppresses_bypass_retry() {
    let (_temp, root) = temp_git_repo();
    let store = QueueStore::new(root.clone());
    let head = blocked_git_head(&store);
    let priority = enqueue_priority_git_command(
        &root,
        vec![
            "rev-parse".to_owned(),
            "--verify".to_owned(),
            "does-not-exist".to_owned(),
        ],
        false,
    )
    .unwrap();

    let report = QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
        .drain()
        .await
        .unwrap();
    assert_eq!(report.processed, 1);
    let blocker = report.blocked.expect("priority failure");
    assert_eq!(blocker.id, priority);
    assert_eq!(blocker.status, QueueItemStatus::Failed);
    let stored_head = store.read_item(head.id).unwrap();
    assert_eq!(stored_head.status, QueueItemStatus::Blocked);
    assert!(stored_head.started_at.is_none());
    assert!(store.read_state().unwrap().priority_episode.is_none());
}

#[tokio::test]
async fn confirmation_suspends_episode_and_success_resumes_retries() {
    let (_temp, root) = temp_git_repo();
    let store = QueueStore::new(root.clone());
    let head = blocked_git_head(&store);
    let priority = enqueue_priority_git_command(
        &root,
        vec!["checkout".to_owned(), "--".to_owned(), ".".to_owned()],
        false,
    )
    .unwrap();

    let report = QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
        .drain()
        .await
        .unwrap();
    assert_eq!(report.processed, 2);
    assert_eq!(
        report.blocked.expect("confirmation").status,
        QueueItemStatus::ConfirmationRequired
    );
    let episode = store
        .read_state()
        .unwrap()
        .priority_episode
        .expect("episode suspended");
    assert!(episode.suspended_for_confirmation);
    assert!(episode.bypassed_item_ids.contains(&head.id));
    assert_eq!(
        store.read_item(head.id).unwrap().status,
        QueueItemStatus::Blocked
    );

    store.confirm_item(priority).unwrap();
    let report = QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
        .drain()
        .await
        .unwrap();
    assert_eq!(report.processed, 2);
    assert_eq!(
        store.read_item(priority).unwrap().status,
        QueueItemStatus::Succeeded
    );
    assert_eq!(
        store.read_item(head.id).unwrap().status,
        QueueItemStatus::Succeeded
    );
    assert!(store.read_state().unwrap().priority_episode.is_none());
}

#[tokio::test]
async fn failure_after_confirmation_ends_episode_without_retry() {
    let (_temp, root) = temp_git_repo();
    let store = QueueStore::new(root.clone());
    let head = blocked_git_head(&store);
    let priority = enqueue_priority_git_command(
        &root,
        vec![
            "reset".to_owned(),
            "--hard".to_owned(),
            "does-not-exist".to_owned(),
        ],
        false,
    )
    .unwrap();

    let report = QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
        .drain()
        .await
        .unwrap();
    assert_eq!(
        report.blocked.expect("confirmation").status,
        QueueItemStatus::ConfirmationRequired
    );
    store.confirm_item(priority).unwrap();
    let report = QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
        .drain()
        .await
        .unwrap();
    assert_eq!(report.processed, 1);
    assert_eq!(
        store.read_item(priority).unwrap().status,
        QueueItemStatus::Failed
    );
    let stored_head = store.read_item(head.id).unwrap();
    assert_eq!(stored_head.status, QueueItemStatus::Blocked);
    assert!(stored_head.started_at.is_none());
    assert!(store.read_state().unwrap().priority_episode.is_none());
}

#[tokio::test]
async fn paused_priority_runs_but_retries_and_ordinary_wait() {
    let (_temp, root) = temp_git_repo();
    let store = QueueStore::new(root.clone());
    let head = blocked_git_head(&store);
    let ordinary = enqueue_git_command(&root, vec!["status".to_owned()], false).unwrap();
    let priority = enqueue_priority_git_command(&root, vec!["status".to_owned()], false).unwrap();
    store.set_paused(true).unwrap();

    let report = QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
        .drain()
        .await
        .unwrap();
    assert_eq!(report.processed, 1);
    assert_eq!(
        store.read_item(priority).unwrap().status,
        QueueItemStatus::Succeeded
    );
    assert_eq!(
        store.read_item(head.id).unwrap().status,
        QueueItemStatus::Blocked
    );
    assert_eq!(
        store.read_item(ordinary).unwrap().status,
        QueueItemStatus::Pending
    );
    let episode = store
        .read_state()
        .unwrap()
        .priority_episode
        .expect("retry obligation survives pause");
    assert_eq!(episode.bypassed_item_ids, vec![head.id]);

    store.set_paused(false).unwrap();
    let report = QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
        .drain()
        .await
        .unwrap();
    assert_eq!(report.processed, 2);
    assert_eq!(
        store.read_item(head.id).unwrap().status,
        QueueItemStatus::Succeeded
    );
    assert_eq!(
        store.read_item(ordinary).unwrap().status,
        QueueItemStatus::Succeeded
    );
}

#[tokio::test]
async fn new_episode_after_close_retries_blocked_head_again() {
    let (_temp, root) = temp_git_repo();
    fs::write(root.join("README.md"), "dirty\n").unwrap();
    let store = QueueStore::new(root.clone());
    let head = write_manual_item(
        &store,
        QueueItemKind::RemoteSync {
            reason: "ordinary sync".to_owned(),
            allow_dirty: false,
        },
        QueueItemStatus::Blocked,
    );
    enqueue_priority_git_command(&root, vec!["status".to_owned()], false).unwrap();
    let report = QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
        .drain()
        .await
        .unwrap();
    assert_eq!(report.blocked.expect("head reblocks").id, head.id);
    assert!(store.read_state().unwrap().priority_episode.is_none());

    run_git_at(&root, ["checkout", "--", "README.md"]).unwrap();
    enqueue_priority_git_command(&root, vec!["status".to_owned()], false).unwrap();
    let report = QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
        .drain()
        .await
        .unwrap();
    assert!(report.blocked.is_none(), "{report:?}");
    assert_eq!(
        store.read_item(head.id).unwrap().status,
        QueueItemStatus::Succeeded
    );
}

#[tokio::test]
async fn priority_submitted_during_drain_runs_before_next_ordinary() {
    let (_temp, root) = temp_git_repo();
    let store = QueueStore::new(root.clone());
    let first = enqueue_git_command(&root, vec!["status".to_owned()], false).unwrap();
    let second = enqueue_git_command(&root, vec!["status".to_owned()], false).unwrap();
    let priority_id = Arc::new(Mutex::new(None::<Uuid>));
    let hook_priority_id = priority_id.clone();
    let hook_root = root.clone();
    let order = Arc::new(Mutex::new(Vec::new()));
    let hook_order = order.clone();
    let executor = QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
        .with_before_execute_item(move |item| {
            hook_order.lock().expect("order lock").push(item.id);
            if item.id == first {
                let queued =
                    enqueue_priority_git_command(&hook_root, vec!["status".to_owned()], false)
                        .unwrap();
                *hook_priority_id.lock().expect("priority id lock") = Some(queued);
            }
        });
    let report = executor.drain().await.unwrap();
    assert_eq!(report.processed, 3);
    let priority = priority_id.lock().unwrap().expect("priority queued");
    assert_eq!(
        order.lock().unwrap().as_slice(),
        [first, priority, second].as_slice()
    );
    assert_eq!(
        store.read_item(priority).unwrap().status,
        QueueItemStatus::Succeeded
    );
}

#[tokio::test]
async fn manual_retry_of_bypassed_target_consumes_episode_retry() {
    let (_temp, root) = temp_git_repo();
    let store = QueueStore::new(root.clone());
    let head = blocked_git_head(&store);
    enqueue_priority_git_command(&root, vec!["status".to_owned()], false).unwrap();
    store.set_paused(true).unwrap();
    let report = QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
        .drain()
        .await
        .unwrap();
    assert_eq!(report.processed, 1);

    store.retry_item(head.id).unwrap();
    let episode = store
        .read_state()
        .unwrap()
        .priority_episode
        .expect("episode still recorded");
    assert!(episode.retried_item_ids.contains(&head.id));
    assert!(!episode.bypassed_item_ids.contains(&head.id));

    store.set_paused(false).unwrap();
    let report = QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
        .drain()
        .await
        .unwrap();
    assert_eq!(report.processed, 1);
    assert_eq!(
        store.read_item(head.id).unwrap().status,
        QueueItemStatus::Succeeded
    );
    assert!(store.read_state().unwrap().priority_episode.is_none());
}

#[test]
fn old_queue_records_load_as_ordinary() {
    let (_temp, root) = temp_git_repo();
    let store = QueueStore::new(root.clone());
    store.ensure().unwrap();
    fs::write(store.state_path(), "{\"paused\":true}\n").unwrap();
    let state = store.read_state().unwrap();
    assert!(state.paused);
    assert!(state.priority_groups.is_empty());
    assert!(state.priority_episode.is_none());

    let item = write_manual_item(
        &store,
        QueueItemKind::GitCommand {
            args: vec!["status".to_owned()],
            queue_commit: false,
            stage_all: false,
        },
        QueueItemStatus::Pending,
    );
    let listed = store.list_items().unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, item.id);
}

#[tokio::test]
async fn incomplete_priority_groups_fail_closed() {
    // Missing git command member.
    let (_temp, root) = temp_git_repo();
    let store = QueueStore::new(root.clone());
    let ordinary = enqueue_git_command(&root, vec!["status".to_owned()], false).unwrap();
    store
        .mutate_queue_state(|state| {
            state.priority_groups.push(QueuePriorityGroup {
                id: Uuid::new_v4(),
                sequence: 1,
                episode_id: Uuid::new_v4(),
                remote_sync_id: None,
                git_command_id: Uuid::new_v4(),
            });
            state.next_priority_sequence = 1;
            Ok(())
        })
        .unwrap();
    assert!(!store.has_eligible_queue_work());
    let result = QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
        .drain()
        .await;
    assert!(result.is_err());
    assert_eq!(
        store.read_item(ordinary).unwrap().status,
        QueueItemStatus::Pending
    );

    // Missing remote sync prerequisite.
    let (_temp, root) = temp_git_repo();
    let store = QueueStore::new(root.clone());
    let git_id = enqueue_priority_git_command(
        &root,
        vec![
            "commit".to_owned(),
            "--allow-empty".to_owned(),
            "-m".to_owned(),
            "x".to_owned(),
        ],
        false,
    )
    .unwrap();
    let sync_id = groups(&store)[0].remote_sync_id.unwrap();
    fs::remove_file(store.item_path(sync_id)).unwrap();
    let result = QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
        .drain()
        .await;
    assert!(result.is_err());
    assert_eq!(
        store.read_item(git_id).unwrap().status,
        QueueItemStatus::Pending
    );
}

#[tokio::test]
async fn restart_recovers_groups_and_retry_obligations() {
    let (_temp, root) = temp_git_repo();
    let head_id;
    {
        let store = QueueStore::new(root.clone());
        let head = blocked_git_head(&store);
        head_id = head.id;
        enqueue_priority_git_command(&root, vec!["status".to_owned()], false).unwrap();
        store.set_paused(true).unwrap();
        let report = QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
            .drain()
            .await
            .unwrap();
        assert_eq!(report.processed, 1);
    }

    let store = QueueStore::new(root.clone());
    let state = store.read_state().unwrap();
    assert_eq!(state.priority_groups.len(), 1);
    let episode = state.priority_episode.expect("persisted episode");
    assert_eq!(episode.bypassed_item_ids, vec![head_id]);

    store.set_paused(false).unwrap();
    let report = QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
        .drain()
        .await
        .unwrap();
    assert_eq!(report.processed, 1);
    assert_eq!(
        store.read_item(head_id).unwrap().status,
        QueueItemStatus::Succeeded
    );
}

#[test]
fn active_priority_items_sort_first_completed_return_to_created_order() {
    let (_temp, root) = temp_git_repo();
    let store = QueueStore::new(root.clone());
    let mut ordinary = write_manual_item(
        &store,
        QueueItemKind::GitCommand {
            args: vec!["status".to_owned()],
            queue_commit: false,
            stage_all: false,
        },
        QueueItemStatus::Pending,
    );
    ordinary.created_at = OffsetDateTime::UNIX_EPOCH;
    store.write_item(&ordinary).unwrap();
    let priority = enqueue_priority_git_command(&root, vec!["status".to_owned()], false).unwrap();

    let listed = store.list_items().unwrap();
    assert_eq!(listed[0].id, priority);
    assert_eq!(listed[1].id, ordinary.id);

    set_item_status(&store, priority, QueueItemStatus::Succeeded);
    let listed = store.list_items().unwrap();
    assert_eq!(listed[0].id, ordinary.id);
    assert_eq!(listed[1].id, priority);
}

#[test]
fn concurrent_priority_enqueues_keep_unique_fifo_groups() {
    let (_temp, root) = temp_git_repo();
    let mut handles = Vec::new();
    for _ in 0..4 {
        let thread_root = root.clone();
        handles.push(std::thread::spawn(move || {
            for _ in 0..5 {
                enqueue_priority_git_command(&thread_root, vec!["status".to_owned()], false)
                    .unwrap();
            }
        }));
    }
    for handle in handles {
        handle.join().unwrap();
    }
    let store = QueueStore::new(root);
    let mut sequences: Vec<u64> = groups(&store).iter().map(|group| group.sequence).collect();
    sequences.sort_unstable();
    assert_eq!(sequences, (1..=20).collect::<Vec<_>>());
    let state = store.read_state().unwrap();
    assert_eq!(state.priority_episode.expect("episode").group_ids.len(), 20);
    for group in &state.priority_groups {
        assert_eq!(
            store.read_item(group.git_command_id).unwrap().status,
            QueueItemStatus::Pending
        );
    }
}

#[tokio::test]
async fn running_ordinary_item_that_blocks_is_bypassed_and_retried() {
    let (_temp, root) = temp_git_repo();
    fs::write(root.join("README.md"), "dirty\n").unwrap();
    let store = QueueStore::new(root.clone());
    let ordinary = write_manual_item(
        &store,
        QueueItemKind::RemoteSync {
            reason: "ordinary sync".to_owned(),
            allow_dirty: false,
        },
        QueueItemStatus::Pending,
    );
    let priority = Arc::new(Mutex::new(None::<Uuid>));
    let priority_hook = priority.clone();
    let ordinary_runs = Arc::new(AtomicUsize::new(0));
    let runs_hook = ordinary_runs.clone();
    let hook_root = root.clone();
    let order = Arc::new(Mutex::new(Vec::new()));
    let order_hook = order.clone();
    let executor = QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
        .with_before_execute_item(move |item| {
            order_hook.lock().expect("order lock").push(item.id);
            if item.id == ordinary.id {
                match runs_hook.fetch_add(1, Ordering::SeqCst) {
                    0 => {
                        *priority_hook.lock().expect("priority lock") = Some(
                            enqueue_priority_git_command(
                                &hook_root,
                                vec!["status".to_owned()],
                                false,
                            )
                            .unwrap(),
                        );
                    }
                    1 => {
                        run_git_at(&hook_root, ["checkout", "--", "README.md"]).unwrap();
                    }
                    _ => {}
                }
            }
        });

    let report = executor.drain().await.unwrap();
    let priority = priority
        .lock()
        .expect("priority lock")
        .expect("priority queued");
    assert_eq!(report.processed, 3, "{report:?}");
    assert!(report.blocked.is_none(), "{report:?}");
    assert_eq!(
        order.lock().unwrap().as_slice(),
        [ordinary.id, priority, ordinary.id].as_slice()
    );
    assert_eq!(
        store.read_item(priority).unwrap().status,
        QueueItemStatus::Succeeded
    );
    assert_eq!(
        store.read_item(ordinary.id).unwrap().status,
        QueueItemStatus::Succeeded
    );
    assert!(store.read_state().unwrap().priority_episode.is_none());
}

#[tokio::test]
async fn blocked_priority_command_and_ordinary_head_retry_in_queue_order() {
    let (_temp, root) = temp_git_repo();
    let store = QueueStore::new(root.clone());
    let head = blocked_git_head(&store);
    let blocked_priority =
        enqueue_priority_git_command(&root, vec!["status".to_owned()], false).unwrap();
    set_item_status(&store, blocked_priority, QueueItemStatus::Blocked);
    store.close_priority_episode().unwrap();
    let newer = enqueue_priority_git_command(&root, vec!["status".to_owned()], false).unwrap();

    let order = Arc::new(Mutex::new(Vec::new()));
    let report = recording_executor(root.clone(), order.clone())
        .drain()
        .await
        .unwrap();
    assert_eq!(report.processed, 3, "{report:?}");
    assert!(report.blocked.is_none(), "{report:?}");
    assert_eq!(
        order.lock().unwrap().as_slice(),
        [newer, blocked_priority, head.id].as_slice()
    );
    for id in [newer, blocked_priority, head.id] {
        assert_eq!(
            store.read_item(id).unwrap().status,
            QueueItemStatus::Succeeded
        );
    }
    assert!(store.read_state().unwrap().priority_episode.is_none());
}

#[tokio::test]
async fn cancelling_bypassed_priority_target_keeps_other_retry_obligations() {
    let (_temp, root) = temp_git_repo();
    let store = QueueStore::new(root.clone());
    let head = blocked_git_head(&store);
    let blocked_priority =
        enqueue_priority_git_command(&root, vec!["status".to_owned()], false).unwrap();
    set_item_status(&store, blocked_priority, QueueItemStatus::Blocked);
    store.close_priority_episode().unwrap();
    enqueue_priority_git_command(&root, vec!["status".to_owned()], false).unwrap();
    store.set_paused(true).unwrap();

    let report = QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
        .drain()
        .await
        .unwrap();
    assert_eq!(report.processed, 1);
    let episode = store.read_state().unwrap().priority_episode.unwrap();
    assert_eq!(episode.bypassed_item_ids, vec![blocked_priority, head.id]);

    store.cancel_item(blocked_priority).unwrap();
    let episode = store
        .read_state()
        .unwrap()
        .priority_episode
        .expect("remaining retry obligation");
    assert_eq!(episode.bypassed_item_ids, vec![head.id]);
    assert!(episode.retried_item_ids.is_empty());

    store.set_paused(false).unwrap();
    let report = QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
        .drain()
        .await
        .unwrap();
    assert_eq!(report.processed, 1);
    assert!(report.blocked.is_none(), "{report:?}");
    assert_eq!(
        store.read_item(head.id).unwrap().status,
        QueueItemStatus::Succeeded
    );
    assert!(store.read_state().unwrap().priority_episode.is_none());
}

#[tokio::test]
async fn cancelling_suspended_priority_ends_episode_without_retry() {
    let (_temp, root) = temp_git_repo();
    let store = QueueStore::new(root.clone());
    let head = blocked_git_head(&store);
    let priority = enqueue_priority_git_command(
        &root,
        vec!["checkout".to_owned(), "--".to_owned(), ".".to_owned()],
        false,
    )
    .unwrap();

    let report = QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
        .drain()
        .await
        .unwrap();
    assert_eq!(
        report.blocked.expect("confirmation").status,
        QueueItemStatus::ConfirmationRequired
    );
    store.cancel_item(priority).unwrap();
    assert!(store.read_state().unwrap().priority_episode.is_none());

    let report = QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
        .drain()
        .await
        .unwrap();
    assert_eq!(report.processed, 0);
    assert_eq!(report.blocked.expect("blocked head").id, head.id);
    assert_eq!(
        store.read_item(head.id).unwrap().status,
        QueueItemStatus::Blocked
    );
    assert!(store.read_item(head.id).unwrap().started_at.is_none());
}

#[tokio::test]
async fn later_priority_commands_wait_behind_confirmation() {
    let (_temp, root) = temp_git_repo();
    let store = QueueStore::new(root.clone());
    let head = blocked_git_head(&store);
    let first = enqueue_priority_git_command(
        &root,
        vec!["checkout".to_owned(), "--".to_owned(), ".".to_owned()],
        false,
    )
    .unwrap();
    let first_sync = groups(&store)[0].remote_sync_id.unwrap();
    let second = enqueue_priority_git_command(&root, vec!["status".to_owned()], false).unwrap();

    let order = Arc::new(Mutex::new(Vec::new()));
    let executor = recording_executor(root.clone(), order.clone());
    let report = executor.drain().await.unwrap();
    assert_eq!(
        report.blocked.expect("confirmation").status,
        QueueItemStatus::ConfirmationRequired
    );
    assert_eq!(
        order.lock().unwrap().as_slice(),
        [first_sync, first].as_slice()
    );
    assert_eq!(
        store.read_item(second).unwrap().status,
        QueueItemStatus::Pending
    );

    store.confirm_item(first).unwrap();
    let report = executor.drain().await.unwrap();
    assert_eq!(report.processed, 3, "{report:?}");
    assert!(report.blocked.is_none(), "{report:?}");
    for id in [first, second, head.id] {
        assert_eq!(
            store.read_item(id).unwrap().status,
            QueueItemStatus::Succeeded
        );
    }
    assert_eq!(
        &order.lock().unwrap()[2..],
        [first, second, head.id].as_slice()
    );
    assert!(store.read_state().unwrap().priority_episode.is_none());
}

#[tokio::test]
async fn paused_priority_prerequisite_runs_before_command_and_retries_wait() {
    let (_temp, root) = temp_git_repo();
    let store = QueueStore::new(root.clone());
    let head = blocked_git_head(&store);
    let ordinary = enqueue_git_command(&root, vec!["status".to_owned()], false).unwrap();
    let priority = enqueue_priority_git_command(
        &root,
        vec![
            "commit".to_owned(),
            "--allow-empty".to_owned(),
            "-m".to_owned(),
            "paused priority".to_owned(),
        ],
        false,
    )
    .unwrap();
    let sync_id = groups(&store)[0].remote_sync_id.unwrap();
    store.set_paused(true).unwrap();

    let report = QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
        .drain()
        .await
        .unwrap();
    assert_eq!(report.processed, 2, "{report:?}");
    assert_eq!(
        store.read_item(sync_id).unwrap().status,
        QueueItemStatus::Succeeded
    );
    assert_eq!(
        store.read_item(priority).unwrap().status,
        QueueItemStatus::Succeeded
    );
    assert_eq!(
        store.read_item(head.id).unwrap().status,
        QueueItemStatus::Blocked
    );
    assert_eq!(
        store.read_item(ordinary).unwrap().status,
        QueueItemStatus::Pending
    );
    let episode = store.read_state().unwrap().priority_episode.unwrap();
    assert_eq!(episode.bypassed_item_ids, vec![head.id]);

    store.set_paused(false).unwrap();
    let report = QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
        .drain()
        .await
        .unwrap();
    assert_eq!(report.processed, 2, "{report:?}");
    assert_eq!(
        store.read_item(head.id).unwrap().status,
        QueueItemStatus::Succeeded
    );
    assert_eq!(
        store.read_item(ordinary).unwrap().status,
        QueueItemStatus::Succeeded
    );
}

#[tokio::test]
async fn new_priority_work_before_retry_runs_before_retry_target() {
    let (_temp, root) = temp_git_repo();
    let store = QueueStore::new(root.clone());
    let head = blocked_git_head(&store);
    enqueue_priority_git_command(&root, vec!["status".to_owned()], false).unwrap();
    store.set_paused(true).unwrap();
    let report = QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
        .drain()
        .await
        .unwrap();
    assert_eq!(report.processed, 1);

    let second = enqueue_priority_git_command(&root, vec!["status".to_owned()], false).unwrap();
    let episode = store.read_state().unwrap().priority_episode.unwrap();
    assert_eq!(episode.group_ids.len(), 2);
    assert_eq!(episode.bypassed_item_ids, vec![head.id]);

    store.set_paused(false).unwrap();
    let order = Arc::new(Mutex::new(Vec::new()));
    let report = recording_executor(root.clone(), order.clone())
        .drain()
        .await
        .unwrap();
    assert_eq!(report.processed, 2, "{report:?}");
    assert_eq!(
        order.lock().unwrap().as_slice(),
        [second, head.id].as_slice()
    );
    assert!(store.read_state().unwrap().priority_episode.is_none());
}

#[tokio::test]
async fn restart_preserves_confirmation_suspension_and_resumes_after_confirm() {
    let (_temp, root) = temp_git_repo();
    let head_id;
    let priority;
    {
        let store = QueueStore::new(root.clone());
        let head = blocked_git_head(&store);
        head_id = head.id;
        priority = enqueue_priority_git_command(
            &root,
            vec!["checkout".to_owned(), "--".to_owned(), ".".to_owned()],
            false,
        )
        .unwrap();
        let report = QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
            .drain()
            .await
            .unwrap();
        assert_eq!(
            report.blocked.expect("confirmation").status,
            QueueItemStatus::ConfirmationRequired
        );
    }

    let store = QueueStore::new(root.clone());
    let episode = store.read_state().unwrap().priority_episode.unwrap();
    assert!(episode.suspended_for_confirmation);
    assert_eq!(episode.bypassed_item_ids, vec![head_id]);

    let report = QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
        .drain()
        .await
        .unwrap();
    assert_eq!(report.processed, 0);
    assert_eq!(
        report.blocked.expect("confirmation").status,
        QueueItemStatus::ConfirmationRequired
    );
    assert_eq!(
        store.read_item(head_id).unwrap().status,
        QueueItemStatus::Blocked
    );

    store.confirm_item(priority).unwrap();
    let report = QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
        .drain()
        .await
        .unwrap();
    assert_eq!(report.processed, 2, "{report:?}");
    assert!(report.blocked.is_none(), "{report:?}");
    assert_eq!(
        store.read_item(priority).unwrap().status,
        QueueItemStatus::Succeeded
    );
    assert_eq!(
        store.read_item(head_id).unwrap().status,
        QueueItemStatus::Succeeded
    );
    assert!(store.read_state().unwrap().priority_episode.is_none());
}

#[tokio::test]
async fn mutating_priority_group_without_required_sync_fails_closed() {
    let (_temp, root) = temp_git_repo();
    let store = QueueStore::new(root.clone());
    let git = write_manual_item(
        &store,
        QueueItemKind::GitCommand {
            args: vec!["commit".to_owned(), "-m".to_owned(), "x".to_owned()],
            queue_commit: false,
            stage_all: false,
        },
        QueueItemStatus::Pending,
    );
    store
        .mutate_queue_state(|state| {
            state.priority_groups.push(QueuePriorityGroup {
                id: Uuid::new_v4(),
                sequence: 1,
                episode_id: Uuid::new_v4(),
                remote_sync_id: None,
                git_command_id: git.id,
            });
            state.next_priority_sequence = 1;
            Ok(())
        })
        .unwrap();
    assert!(!store.has_eligible_queue_work());
    let result = QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
        .drain()
        .await;
    assert!(result.is_err());
    assert_eq!(
        store.read_item(git.id).unwrap().status,
        QueueItemStatus::Pending
    );
}

#[tokio::test]
async fn only_blocked_earlier_priority_groups_can_be_bypassed() {
    for status in [
        QueueItemStatus::Failed,
        QueueItemStatus::Conflict,
        QueueItemStatus::ConfirmationRequired,
        QueueItemStatus::WaitingForUser,
        QueueItemStatus::Interrupted,
    ] {
        let (_temp, root) = temp_git_repo();
        let store = QueueStore::new(root.clone());
        let earlier =
            enqueue_priority_git_command(&root, vec!["status".to_owned()], false).unwrap();
        set_item_status(&store, earlier, status);
        store.close_priority_episode().unwrap();
        let later = enqueue_priority_git_command(&root, vec!["status".to_owned()], false).unwrap();

        let report = QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
            .drain()
            .await
            .unwrap();
        assert_eq!(report.processed, 0, "{status:?}");
        let blocker = report.blocked.expect("earlier priority blocker");
        assert_eq!(blocker.id, earlier, "{status:?}");
        assert_eq!(blocker.status, status, "{status:?}");
        assert_eq!(
            store.read_item(later).unwrap().status,
            QueueItemStatus::Pending,
            "{status:?}"
        );
    }
}

#[tokio::test]
async fn priority_enqueued_during_selection_is_claimed_before_ordinary_item() {
    let (_temp, root) = temp_git_repo();
    let first = enqueue_git_command(&root, vec!["status".to_owned()], false).unwrap();
    let second = enqueue_git_command(&root, vec!["status".to_owned()], false).unwrap();
    let priority = Arc::new(Mutex::new(None::<Uuid>));
    let slot = priority.clone();
    let hook_root = root.clone();
    let order = Arc::new(Mutex::new(Vec::new()));
    let executor = QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
        .with_before_execute_item({
            let order = order.clone();
            move |item| order.lock().expect("order lock").push(item.id)
        });
    let report = executor
        .drain_while(|| {
            let mut slot = slot.lock().expect("priority slot");
            if slot.is_none() {
                *slot = Some(
                    enqueue_priority_git_command(&hook_root, vec!["status".to_owned()], false)
                        .unwrap(),
                );
            }
            true
        })
        .await
        .unwrap();
    let priority = priority.lock().expect("priority slot").expect("queued");
    assert_eq!(report.processed, 3, "{report:?}");
    assert_eq!(
        order.lock().unwrap().as_slice(),
        [priority, first, second].as_slice()
    );
}

#[test]
fn priority_enqueue_waits_for_enqueue_lock_and_publishes_complete_group() {
    let (_temp, root) = temp_git_repo();
    let store = QueueStore::new(root.clone());
    store.ensure().unwrap();
    let lock = store.acquire_task_delivery_enqueue_lock().unwrap();
    let thread_root = root.clone();
    let handle = std::thread::spawn(move || {
        enqueue_priority_git_command(
            &thread_root,
            vec![
                "commit".to_owned(),
                "--allow-empty".to_owned(),
                "-m".to_owned(),
                "atomic".to_owned(),
            ],
            false,
        )
    });
    std::thread::sleep(std::time::Duration::from_millis(50));
    assert!(store.read_state().unwrap().priority_groups.is_empty());
    assert!(store.list_items().unwrap().is_empty());
    drop(lock);
    let git_id = handle.join().unwrap().unwrap();

    let state = store.read_state().unwrap();
    assert_eq!(state.priority_groups.len(), 1);
    let group = &state.priority_groups[0];
    assert_eq!(group.git_command_id, git_id);
    let sync_id = group.remote_sync_id.expect("required prerequisite");
    assert_eq!(
        state.priority_episode.expect("episode").group_ids,
        vec![group.id]
    );
    let items = store.list_items().unwrap();
    assert_eq!(items.len(), 2);
    assert_eq!(items[0].id, sync_id);
    assert_eq!(items[1].id, git_id);
    assert!(
        items
            .iter()
            .all(|item| item.status == QueueItemStatus::Pending)
    );
}

#[tokio::test]
async fn persisted_priority_block_suppresses_episode_retries() {
    let (_temp, root) = temp_git_repo();
    let store = QueueStore::new(root.clone());
    let head = blocked_git_head(&store);
    let priority = enqueue_priority_git_command(&root, vec!["status".to_owned()], false).unwrap();
    store.set_paused(true).unwrap();
    let report = QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
        .drain()
        .await
        .unwrap();
    assert_eq!(report.processed, 1);
    let episode = store.read_state().unwrap().priority_episode.unwrap();
    assert_eq!(episode.bypassed_item_ids, vec![head.id]);

    // Simulate a persisted block outcome whose episode update was lost.
    set_item_status(&store, priority, QueueItemStatus::Blocked);
    store.set_paused(false).unwrap();
    let report = QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
        .drain()
        .await
        .unwrap();
    assert_eq!(report.processed, 0, "{report:?}");
    assert_eq!(report.blocked.expect("priority block").id, priority);
    assert_eq!(
        store.read_item(head.id).unwrap().status,
        QueueItemStatus::Blocked
    );
    assert!(store.read_item(head.id).unwrap().started_at.is_none());
    assert!(store.read_state().unwrap().priority_episode.is_none());
}

#[test]
fn set_paused_preserves_priority_schedule() {
    let (_temp, root) = temp_git_repo();
    let store = QueueStore::new(root.clone());
    enqueue_priority_git_command(
        &root,
        vec![
            "commit".to_owned(),
            "--allow-empty".to_owned(),
            "-m".to_owned(),
            "preserve".to_owned(),
        ],
        false,
    )
    .unwrap();
    let before = store.read_state().unwrap();
    let state = store.set_paused(true).unwrap();
    assert!(state.paused);
    assert_eq!(state.priority_groups, before.priority_groups);
    assert_eq!(state.priority_episode, before.priority_episode);
    assert_eq!(state.next_priority_sequence, before.next_priority_sequence);
}

#[tokio::test]
async fn interrupted_priority_command_is_not_bypassed_until_cancelled() {
    let (_temp, root) = temp_git_repo();
    let store = QueueStore::new(root.clone());
    let first = enqueue_priority_git_command(&root, vec!["status".to_owned()], false).unwrap();
    set_item_status(&store, first, QueueItemStatus::Running);
    assert_eq!(store.recover_interrupted().unwrap(), 1);
    assert_eq!(
        store.read_item(first).unwrap().status,
        QueueItemStatus::Interrupted
    );
    assert!(store.read_state().unwrap().priority_episode.is_none());

    let later = enqueue_priority_git_command(&root, vec!["status".to_owned()], false).unwrap();
    let report = QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
        .drain()
        .await
        .unwrap();
    assert_eq!(report.processed, 0);
    let blocker = report.blocked.expect("interrupted priority blocker");
    assert_eq!(blocker.id, first);
    assert_eq!(blocker.status, QueueItemStatus::Interrupted);
    assert_eq!(
        store.read_item(later).unwrap().status,
        QueueItemStatus::Pending
    );

    store.cancel_item(first).unwrap();
    let report = QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
        .drain()
        .await
        .unwrap();
    assert_eq!(report.processed, 1, "{report:?}");
    assert!(report.blocked.is_none(), "{report:?}");
    assert_eq!(
        store.read_item(later).unwrap().status,
        QueueItemStatus::Succeeded
    );
}

#[tokio::test]
async fn cancelling_bypassed_ordinary_target_keeps_priority_retry_obligation() {
    let (_temp, root) = temp_git_repo();
    let store = QueueStore::new(root.clone());
    let head = blocked_git_head(&store);
    let blocked_priority =
        enqueue_priority_git_command(&root, vec!["status".to_owned()], false).unwrap();
    set_item_status(&store, blocked_priority, QueueItemStatus::Blocked);
    store.close_priority_episode().unwrap();
    enqueue_priority_git_command(&root, vec!["status".to_owned()], false).unwrap();
    store.set_paused(true).unwrap();
    let report = QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
        .drain()
        .await
        .unwrap();
    assert_eq!(report.processed, 1);
    assert_eq!(
        store
            .read_state()
            .unwrap()
            .priority_episode
            .unwrap()
            .bypassed_item_ids,
        vec![blocked_priority, head.id]
    );

    store.cancel_item(head.id).unwrap();
    let episode = store
        .read_state()
        .unwrap()
        .priority_episode
        .expect("priority retry remains");
    assert_eq!(episode.bypassed_item_ids, vec![blocked_priority]);

    store.set_paused(false).unwrap();
    let report = QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
        .drain()
        .await
        .unwrap();
    assert_eq!(report.processed, 1, "{report:?}");
    assert!(report.blocked.is_none(), "{report:?}");
    assert_eq!(
        store.read_item(blocked_priority).unwrap().status,
        QueueItemStatus::Succeeded
    );
    assert!(store.read_state().unwrap().priority_episode.is_none());
}
