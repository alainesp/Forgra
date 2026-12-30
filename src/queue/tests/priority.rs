use super::*;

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

fn set_item_status(store: &QueueStore, id: Uuid, status: QueueItemStatus) {
    let mut item = store.read_item(id).unwrap();
    item.status = status;
    item.touch();
    store.write_item(&item).unwrap();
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
async fn cancelling_failed_priority_remote_sync_cancels_paired_git_and_unblocks_ordinary_work() {
    let (_temp, root) = temp_git_repo();
    let store = QueueStore::new(root.clone());
    let ordinary_id = enqueue_git_command(&root, vec!["status".to_owned()], false).unwrap();
    let git_id = enqueue_priority_git_command(
        &root,
        vec![
            "commit".to_owned(),
            "--allow-empty".to_owned(),
            "-m".to_owned(),
            "priority".to_owned(),
        ],
        false,
    )
    .unwrap();
    let sync_id = store
        .read_state()
        .unwrap()
        .priority_groups
        .iter()
        .find(|group| group.git_command_id == git_id)
        .and_then(|group| group.remote_sync_id)
        .expect("priority remote sync prerequisite");

    // Refuses to cancel sync if its paired git command is Running.
    set_item_status(&store, sync_id, QueueItemStatus::Failed);
    set_item_status(&store, git_id, QueueItemStatus::Running);
    assert!(store.cancel_item(sync_id).is_err());

    // Cancelling the failed RemoteSync cascade-cancels the paired non-running
    // GitCommand, closes the priority episode, and lets ordinary work drain.
    set_item_status(&store, git_id, QueueItemStatus::Pending);
    let cancelled_sync = store.cancel_item(sync_id).unwrap();
    assert_eq!(cancelled_sync.status, QueueItemStatus::Cancelled);
    assert_eq!(
        store.read_item(git_id).unwrap().status,
        QueueItemStatus::Cancelled
    );
    assert!(store.read_state().unwrap().priority_episode.is_none());

    let report = QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
        .drain()
        .await
        .unwrap();
    assert!(report.blocked.is_none(), "{report:?}");
    assert_eq!(
        store.read_item(ordinary_id).unwrap().status,
        QueueItemStatus::Succeeded
    );
}
