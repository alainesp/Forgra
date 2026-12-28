use super::*;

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
