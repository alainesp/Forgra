use super::*;

#[test]
fn runnable_pending_scan_uses_queue_drain_state() {
    fn item_with_status(status: QueueItemStatus) -> QueueItem {
        let mut item = QueueItem::new(
            QueueItemKind::GitCommand {
                args: vec!["status".to_owned()],
                queue_commit: false,
                stage_all: false,
            },
            QueueItemSource::User {
                label: "status".to_owned(),
            },
        );
        item.status = status;
        item
    }

    assert!(has_runnable_pending_item(&[
        item_with_status(QueueItemStatus::Succeeded),
        item_with_status(QueueItemStatus::Pending),
    ]));
    assert!(has_runnable_pending_item(&[
        item_with_status(QueueItemStatus::Reworked),
        item_with_status(QueueItemStatus::Pending),
    ]));
    assert!(!has_runnable_pending_item(&[
        item_with_status(QueueItemStatus::Cancelled),
        item_with_status(QueueItemStatus::Blocked),
        item_with_status(QueueItemStatus::Pending),
    ]));
    assert!(!has_runnable_pending_item(&[
        item_with_status(QueueItemStatus::Succeeded),
        item_with_status(QueueItemStatus::Conflict),
        item_with_status(QueueItemStatus::Pending),
    ]));
    assert!(!has_runnable_pending_item(&[
        item_with_status(QueueItemStatus::Succeeded),
        item_with_status(QueueItemStatus::Cancelled),
    ]));
}

#[test]
fn reconcile_pending_delivery_racing_with_enqueue_keeps_one_delivery_item() {
    let (_temp, root) = temp_git_repo();
    let (_store, metadata) =
        completed_delivery_reconciliation_fixture(&root, TaskStatus::CompletedPendingDelivery);
    let task_id = metadata.id;
    let queue_store = QueueStore::new(root.clone());
    queue_store.ensure().unwrap();
    let lock = queue_store.acquire_task_delivery_enqueue_lock().unwrap();
    let start = Arc::new(Barrier::new(3));
    let enqueue = {
        let root = root.clone();
        let start = start.clone();
        std::thread::spawn(move || {
            start.wait();
            enqueue_task_commit(&root, task_id, crate::artifacts::FINAL_PATCH_SELECTOR)
        })
    };
    let reconcile = {
        let root = root.clone();
        let start = start.clone();
        std::thread::spawn(move || {
            start.wait();
            reconcile_pending_task_deliveries(&root)
        })
    };

    start.wait();
    std::thread::sleep(Duration::from_millis(50));
    drop(lock);

    let enqueue_id = enqueue.join().expect("enqueue thread").unwrap();
    let report = reconcile.join().expect("reconcile thread").unwrap();
    assert!(report.errors.is_empty());
    assert!(report.enqueued <= 1);
    assert_eq!(report.marked_completed, 1);
    let stored = ArtifactStore::open(&root, task_id)
        .unwrap()
        .read_metadata()
        .unwrap();
    assert_eq!(stored.status, TaskStatus::Completed);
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
    assert_eq!(delivery_items[0].id, enqueue_id);
}

#[test]
fn reconcile_pending_deliveries_skips_unmarked_task_directories() {
    let (_temp, root) = temp_git_repo();
    let legacy_task_dir = tasks_root(&root).join("legacy-task");
    fs::create_dir_all(&legacy_task_dir).unwrap();
    let legacy_metadata_path = task_metadata_path(&legacy_task_dir);
    write_json(&legacy_metadata_path, &json!({ "legacy": true })).unwrap();
    let original = fs::read_to_string(&legacy_metadata_path).unwrap();

    let report = reconcile_pending_task_deliveries(&root).unwrap();

    assert_eq!(report, TaskDeliveryReconciliationReport::default());
    assert_eq!(fs::read_to_string(&legacy_metadata_path).unwrap(), original);
}

#[test]
fn reconcile_pending_delivery_with_existing_item_completes_without_duplicate() {
    let (_temp, root) = temp_git_repo();
    let (_store, metadata) =
        completed_delivery_reconciliation_fixture(&root, TaskStatus::CompletedPendingDelivery);
    let queue_store = QueueStore::new(root.clone());
    let prior = QueueItem::new(
        QueueItemKind::TaskDelivery {
            task_id: metadata.id,
            step: crate::artifacts::FINAL_PATCH_SELECTOR.to_owned(),
            destination: QueueTaskDeliveryDestination::CurrentBranch { push: None },
        },
        QueueItemSource::Task {
            task_id: metadata.id,
        },
    );
    queue_store.write_item(&prior).unwrap();

    let report = reconcile_pending_task_deliveries(&root).unwrap();

    assert_eq!(report.enqueued, 0);
    assert_eq!(report.marked_completed, 1);
    assert_eq!(report.skipped_prior_delivery, 1);
    let stored = ArtifactStore::open(&root, metadata.id)
        .unwrap()
        .read_metadata()
        .unwrap();
    assert_eq!(stored.status, TaskStatus::Completed);
    assert_eq!(queue_store.list_items().unwrap().len(), 1);
}

#[test]
fn reconcile_ignores_completed_delivery_without_pending_status() {
    let (_temp, root) = temp_git_repo();
    let (_store, metadata) =
        completed_delivery_reconciliation_fixture(&root, TaskStatus::Completed);

    let report = reconcile_pending_task_deliveries(&root).unwrap();

    assert_eq!(report.enqueued, 0);
    assert_eq!(report.marked_completed, 0);
    assert_eq!(report.skipped_prior_delivery, 0);
    assert!(report.errors.is_empty());
    let stored = ArtifactStore::open(&root, metadata.id)
        .unwrap()
        .read_metadata()
        .unwrap();
    assert_eq!(stored.status, TaskStatus::Completed);
    assert!(QueueStore::new(root).list_items().unwrap().is_empty());
}

#[test]
fn enqueue_task_commit_copies_task_step_warnings() {
    let (_temp, root) = temp_git_repo();
    let step = Step::tool::<RunTestsResult>(
        "tests",
        ToolSpec::RunTests { commands: vec![] },
        Vec::new(),
        StepMode::ReadOnly,
    )
    .unwrap();
    let mut metadata = TaskMetadata::new("workflow", root.clone(), None, TaskKind::Workflow, 1);
    metadata.status = TaskStatus::Completed;
    metadata.steps = vec![crate::artifacts::StepTaskMetadata::pending(&step)];
    metadata.steps[0]
        .warnings
        .push("read-only step changed files".to_owned());
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    fs::create_dir_all(store.final_patch_path().parent().unwrap()).unwrap();
    fs::write(
        store.final_patch_path(),
        "diff --git a/README.md b/README.md\n",
    )
    .unwrap();

    enqueue_task_commit(&root, metadata.id, crate::artifacts::FINAL_PATCH_SELECTOR).unwrap();

    let items = QueueStore::new(root).list_items().unwrap();
    let apply = items
        .iter()
        .find(|item| matches!(item.kind, QueueItemKind::TaskDelivery { .. }))
        .expect("task apply item");
    assert_eq!(apply.warnings, ["read-only step changed files"]);
    assert!(!apply.needs_confirmation());
}

#[test]
fn enqueue_task_commit_rejects_legacy_read_only_warning_without_override() {
    let (_temp, root) = temp_git_repo();
    let step = Step::tool::<RunTestsResult>(
        "tests",
        ToolSpec::RunTests { commands: vec![] },
        Vec::new(),
        StepMode::ReadOnly,
    )
    .unwrap();
    let mut metadata = TaskMetadata::new("workflow", root.clone(), None, TaskKind::Workflow, 1);
    metadata.status = TaskStatus::Completed;
    metadata.set_test_graph(WorkflowGraph::new(vec![step.clone()]).unwrap());
    metadata.steps = vec![crate::artifacts::StepTaskMetadata::pending(&step)];
    metadata.steps[0].warnings.push(
        "read-only step 'tests' modified git-visible files in the workflow worktree: 1 created, 0 modified, 0 deleted"
            .to_owned(),
    );
    ArtifactStore::create(&root, &metadata).unwrap();

    let error = enqueue_task_commit(&root, metadata.id, crate::artifacts::FINAL_PATCH_SELECTOR)
        .unwrap_err();

    assert!(format!("{error:#}").contains("read-only mutation warnings"));
    assert!(QueueStore::new(root).list_items().unwrap().is_empty());
}

#[test]
fn enqueue_task_commit_copies_read_only_warning_with_override() {
    let (_temp, root) = temp_git_repo();
    let step = Step::tool::<RunTestsResult>(
        "tests",
        ToolSpec::RunTests { commands: vec![] },
        Vec::new(),
        StepMode::ReadOnly,
    )
    .unwrap()
    .with_allow_read_only_mutations(true);
    let warning =
        "read-only step 'tests' modified git-visible files in the workflow worktree: 1 created, 0 modified, 0 deleted"
            .to_owned();
    let mut metadata = TaskMetadata::new("workflow", root.clone(), None, TaskKind::Workflow, 1);
    metadata.status = TaskStatus::Completed;
    metadata.set_test_graph(WorkflowGraph::new(vec![step.clone()]).unwrap());
    metadata.steps = vec![crate::artifacts::StepTaskMetadata::pending(&step)];
    metadata.steps[0].warnings.push(warning.clone());
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    fs::create_dir_all(store.final_patch_path().parent().unwrap()).unwrap();
    fs::write(
        store.final_patch_path(),
        "diff --git a/README.md b/README.md\n",
    )
    .unwrap();

    enqueue_task_commit(&root, metadata.id, crate::artifacts::FINAL_PATCH_SELECTOR).unwrap();

    let items = QueueStore::new(root).list_items().unwrap();
    let apply = items
        .iter()
        .find(|item| matches!(item.kind, QueueItemKind::TaskDelivery { .. }))
        .expect("task apply item");
    assert_eq!(apply.warnings, [warning]);
}

#[test]
fn enqueue_task_commit_rejects_incomplete_workflow_task() {
    let (_temp, root) = temp_git_repo();
    let mut metadata = TaskMetadata::new("workflow", root.clone(), None, TaskKind::Workflow, 1);
    metadata.status = TaskStatus::Running;
    ArtifactStore::create(&root, &metadata).unwrap();

    let error = enqueue_task_commit(&root, metadata.id, crate::artifacts::FINAL_PATCH_SELECTOR)
        .unwrap_err();

    assert!(format!("{error:#}").contains("not ready for delivery"));
    assert!(QueueStore::new(root).list_items().unwrap().is_empty());
}

#[test]
fn enqueue_task_commit_rejects_missing_task_without_queue_item() {
    let (_temp, root) = temp_git_repo();
    let task_id = Uuid::new_v4();

    let error =
        enqueue_task_commit(&root, task_id, crate::artifacts::FINAL_PATCH_SELECTOR).unwrap_err();

    assert!(format!("{error:#}").contains("task"));
    assert!(format!("{error:#}").contains("missing"));
    assert!(QueueStore::new(root).list_items().unwrap().is_empty());
}

#[test]
fn enqueue_task_delivery_rejects_patchless_completed_workflow_without_queue_item() {
    let (_temp, root) = temp_git_repo();
    let mut metadata = TaskMetadata::new("workflow", root.clone(), None, TaskKind::Workflow, 1);
    metadata.status = TaskStatus::Completed;
    ArtifactStore::create(&root, &metadata).unwrap();

    let commit_error =
        enqueue_task_commit(&root, metadata.id, crate::artifacts::FINAL_PATCH_SELECTOR)
            .unwrap_err();
    assert!(format!("{commit_error:#}").contains("deliverable final.patch"));
    assert!(
        QueueStore::new(root.clone())
            .list_items()
            .unwrap()
            .is_empty()
    );

    let pr_error = enqueue_task_pr(
        &root,
        metadata.id,
        crate::artifacts::FINAL_PATCH_SELECTOR,
        Some("forgra/patchless".to_owned()),
        Some("main".to_owned()),
    )
    .unwrap_err();
    assert!(format!("{pr_error:#}").contains("deliverable final.patch"));
    assert!(QueueStore::new(root).list_items().unwrap().is_empty());
}

#[test]
fn enqueue_rejects_child_subtask_for_commit_and_pr() {
    let (_temp, root) = temp_git_repo();
    let mut metadata = TaskMetadata::new("workflow", root.clone(), None, TaskKind::Workflow, 1);
    metadata.status = TaskStatus::Completed;
    metadata.parent_subtask = Some(crate::artifacts::TaskParentSubtask {
        workflow: None,
        parent_task_id: Uuid::new_v4(),
        index: 1,
        total: 2,
        title: "child".to_owned(),
        previous_sibling_id: None,
    });
    ArtifactStore::create(&root, &metadata).unwrap();

    let step = crate::artifacts::FINAL_PATCH_SELECTOR;
    let commit = enqueue_task_commit(&root, metadata.id, step).unwrap_err();
    assert!(format!("{commit:#}").contains("child subtask patches"));

    let pr = enqueue_task_pr(
        &root,
        metadata.id,
        step,
        Some("forgra/subtask-child".to_owned()),
        Some("main".to_owned()),
    )
    .unwrap_err();
    assert!(format!("{pr:#}").contains("child subtask patches"));
    assert!(QueueStore::new(root).list_items().unwrap().is_empty());
}

#[test]
fn enqueue_task_commit_rejects_incomplete_subtask_group_parent() {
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

    let error = enqueue_task_commit(&root, metadata.id, crate::artifacts::FINAL_PATCH_SELECTOR)
        .unwrap_err();

    assert!(format!("{error:#}").contains("after all child subtasks complete"));
    assert!(QueueStore::new(root).list_items().unwrap().is_empty());
}

#[test]
fn enqueue_task_commit_rejects_completed_subtask_group_parent_without_final_patch() {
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
    metadata.status = TaskStatus::Completed;
    ArtifactStore::create(&root, &metadata).unwrap();

    let error = enqueue_task_commit(&root, metadata.id, crate::artifacts::FINAL_PATCH_SELECTOR)
        .unwrap_err();

    assert!(format!("{error:#}").contains("before a parent final patch exists"));
    assert!(QueueStore::new(root).list_items().unwrap().is_empty());
}

#[test]
fn enqueue_task_commit_accepts_completed_subtask_group_parent_with_final_patch() {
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
    metadata.status = TaskStatus::Completed;
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    fs::create_dir_all(store.final_patch_path().parent().unwrap()).unwrap();
    fs::write(
        store.final_patch_path(),
        "diff --git a/README.md b/README.md\n",
    )
    .unwrap();

    enqueue_task_commit(&root, metadata.id, crate::artifacts::FINAL_PATCH_SELECTOR).unwrap();

    let items = QueueStore::new(root).list_items().unwrap();
    assert_eq!(items.len(), 2);
    assert!(matches!(items[0].kind, QueueItemKind::RemoteSync { .. }));
    assert!(matches!(items[1].kind, QueueItemKind::TaskDelivery { .. }));
}

#[test]
fn enqueue_task_pr_rejects_incomplete_subtask_group_parent() {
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
    metadata.status = TaskStatus::WaitingForDependencies;
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    fs::create_dir_all(store.final_patch_path().parent().unwrap()).unwrap();
    fs::write(
        store.final_patch_path(),
        "diff --git a/README.md b/README.md\n",
    )
    .unwrap();

    let error = enqueue_task_pr(
        &root,
        metadata.id,
        crate::artifacts::FINAL_PATCH_SELECTOR,
        Some("forgra/subtask-parent".to_owned()),
        Some("main".to_owned()),
    )
    .unwrap_err();

    assert!(format!("{error:#}").contains("after all child subtasks complete"));
    assert!(QueueStore::new(root).list_items().unwrap().is_empty());
}

#[test]
fn enqueue_task_delivery_from_metadata_legacy_tracker_pr_defers_branch() {
    let (_temp, root) = temp_git_repo();
    let mut config = crate::connectors::ConnectorConfig {
        default_code_host: Some("github".to_owned()),
        ..Default::default()
    };
    config.code_hosts.insert(
        "github".to_owned(),
        crate::connectors::CodeHostConnectorConfig {
            enabled: true,
            provider: crate::connectors::CodeHostProvider::GitHub,
            repo: Some(repo_slug("owner/repo")),
            pr_mode: crate::github::GitHubPrMode::PullRequest,
            base_branch: Some("main".to_owned()),
        },
    );
    crate::connectors::save_connector_config(&root, &config).unwrap();

    let (store, mut metadata) = completed_task_delivery_fixture(&root, "legacy pr\n");
    metadata.git_delivery = None;
    metadata.title = "Metadata title must not pin the branch".to_owned();
    metadata.input = Some(crate::workflows::types::WorkflowInput {
        user_prompt: "Remote issue preamble must not pin the branch\nActual change".to_owned(),
        target: root.clone(),
        input: None,
        image_attachments: Vec::new(),
    });
    metadata.tracker_source = Some(TrackerItemSource {
        connector_id: Some("linear-main".to_owned()),
        provider: TrackerProvider::Linear,
        remote_id: "issue-1".to_owned(),
        remote_key: "ENG-42".to_owned(),
        url: "https://linear.app/acme/issue/ENG-42".to_owned(),
        original_labels: Vec::new(),
        labels: Vec::new(),
        label_colors: Default::default(),
        remote_status: None,
        remote_assignees: Vec::new(),
        locally_created: false,
    });
    store.replace_metadata(&metadata).unwrap();

    let item_id = enqueue_task_delivery_from_metadata(
        &root,
        &metadata,
        crate::artifacts::FINAL_PATCH_SELECTOR,
    )
    .unwrap();

    let items = QueueStore::new(root).list_items().unwrap();
    let delivery = items
        .iter()
        .find(|item| item.id == item_id)
        .expect("delivery item");
    let QueueItemKind::TaskDelivery { destination, .. } = &delivery.kind else {
        panic!("expected task delivery item, got {:?}", delivery.kind);
    };
    let QueueTaskDeliveryDestination::PullRequest {
        branch,
        base_branch,
    } = destination
    else {
        panic!("expected pull request destination, got {destination:?}");
    };
    assert_eq!(*branch, None);
    assert_eq!(base_branch.as_deref(), Some("main"));
}

#[test]
fn enqueue_git_items_write_initial_logs() {
    let (_temp, root) = temp_git_repo();
    let git_id = enqueue_git_command(&root, vec!["status".to_owned()], false).unwrap();
    let commit_id = enqueue_selected_paths_commit(&root, vec!["README.md".to_owned()]).unwrap();
    let store = QueueStore::new(root);

    assert_eq!(store.read_logs(git_id).unwrap(), "queued git command\n");
    assert_eq!(
        store.read_logs(commit_id).unwrap(),
        "queued selected-path commit\n"
    );
}

#[tokio::test]
async fn drain_reports_existing_blocker_before_pending_items() {
    let (_temp, root) = temp_git_repo();
    let store = QueueStore::new(root.clone());
    let now = OffsetDateTime::now_utc();
    let mut blocked = QueueItem::new(
        QueueItemKind::RemoteSync {
            reason: "before apply".to_owned(),
            allow_dirty: false,
        },
        QueueItemSource::System {
            reason: "test".to_owned(),
        },
    );
    blocked.status = QueueItemStatus::Conflict;
    blocked.phase = QueuePhase::Rebase;
    blocked.error = Some("remote rebase conflicted".to_owned());
    blocked.created_at = now;
    blocked.updated_at = now;
    let blocked_id = blocked.id;
    store.write_item(&blocked).unwrap();

    let mut pending = QueueItem::new(
        QueueItemKind::GitCommand {
            args: vec!["status".to_owned()],
            queue_commit: false,
            stage_all: false,
        },
        QueueItemSource::User {
            label: "status".to_owned(),
        },
    );
    pending.created_at = now + ::time::Duration::seconds(1);
    pending.updated_at = pending.created_at;
    let pending_id = pending.id;
    store.write_item(&pending).unwrap();

    let report = QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
        .drain()
        .await
        .unwrap();

    assert_eq!(report.processed, 0);
    let blocker = report.blocked.unwrap();
    assert_eq!(blocker.id, blocked_id);
    assert_eq!(blocker.status, QueueItemStatus::Conflict);
    assert_eq!(blocker.phase, QueuePhase::Rebase);
    assert_eq!(blocker.error.as_deref(), Some("remote rebase conflicted"));
    assert_eq!(
        store.read_item(pending_id).unwrap().status,
        QueueItemStatus::Pending
    );
}
