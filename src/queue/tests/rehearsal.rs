use super::*;

#[test]
fn checkout_gate_migrates_rework_and_recovers_empty_completion() {
    let (_temp, root) = temp_git_repo();
    let (store, mut metadata) =
        completed_delivery_reconciliation_fixture(&root, TaskStatus::Running);
    let mut item = QueueItem::new(
        QueueItemKind::TaskDelivery {
            task_id: metadata.id,
            step: "final".into(),
            destination: QueueTaskDeliveryDestination::current_branch_default_push(),
        },
        QueueItemSource::Task {
            task_id: metadata.id,
        },
    );
    item.status = QueueItemStatus::Reworked;
    QueueStore::new(root.clone()).write_item(&item).unwrap();
    assert!(crate::checkout_gate::owns(&root, &metadata).unwrap());
    store
        .set_task_status(&mut metadata, TaskStatus::Completed)
        .unwrap();
    assert!(
        crate::checkout_gate::live_owner_ids(&root, &root)
            .unwrap()
            .contains(&metadata.id)
    );
    store.write_final_patch("").unwrap();
    assert!(
        !crate::checkout_gate::live_owner_ids(&root, &root)
            .unwrap()
            .contains(&metadata.id)
    );
    crate::checkout_gate::check_snapshot(&root, &root).unwrap();
}

#[test]
fn enqueue_task_commit_ignores_reworked_prior_apply_item() {
    let (_temp, root) = temp_git_repo();
    let (_task_store, metadata) = completed_task_delivery_fixture(&root, "fresh delivery\n");
    let task_id = metadata.id;
    let store = QueueStore::new(root.clone());
    let mut reworked = QueueItem::new(
        QueueItemKind::TaskDelivery {
            task_id,
            step: "implement".to_owned(),
            destination: QueueTaskDeliveryDestination::CurrentBranch { push: None },
        },
        QueueItemSource::Task { task_id },
    );
    reworked.status = QueueItemStatus::Reworked;
    reworked.phase = QueuePhase::Completed;
    let reworked_id = reworked.id;
    store.write_item(&reworked).unwrap();

    let fresh_id =
        enqueue_task_commit(&root, task_id, crate::artifacts::FINAL_PATCH_SELECTOR).unwrap();

    assert_ne!(fresh_id, reworked_id);
    let items = store.list_items().unwrap();
    assert_eq!(items.len(), 3);
    assert_eq!(
        items
            .iter()
            .filter(|item| matches!(item.kind, QueueItemKind::RemoteSync { .. }))
            .count(),
        1
    );
    let apply_items = items
        .iter()
        .filter(|item| {
            matches!(item.kind, QueueItemKind::TaskDelivery { task_id: item_task_id, .. } if item_task_id == task_id)
        })
        .collect::<Vec<_>>();
    assert_eq!(apply_items.len(), 2);
    assert!(
        apply_items
            .iter()
            .any(|item| { item.id == reworked_id && item.status == QueueItemStatus::Reworked })
    );
    let fresh = apply_items
        .iter()
        .find(|item| item.id == fresh_id)
        .expect("fresh task apply item");
    assert_eq!(fresh.status, QueueItemStatus::Pending);
    assert_eq!(fresh.phase, QueuePhase::Queued);
}

#[test]
fn remote_push_after_apply_inserts_new_push_for_reworked_reapply() {
    let (_temp, root) = temp_git_repo();
    let store = QueueStore::new(root.clone());
    let task_id = Uuid::new_v4();
    let now = OffsetDateTime::now_utc();
    let mut reworked = QueueItem::new(
        QueueItemKind::TaskDelivery {
            task_id,
            step: "implement".to_owned(),
            destination: QueueTaskDeliveryDestination::CurrentBranch { push: None },
        },
        QueueItemSource::Task { task_id },
    );
    reworked.status = QueueItemStatus::Reworked;
    reworked.phase = QueuePhase::Completed;
    reworked.created_at = now;
    reworked.updated_at = now;
    store.write_item(&reworked).unwrap();

    let mut old_push = QueueItem::new(
        QueueItemKind::RemotePush {
            task_id,
            apply_item_id: reworked.id,
            target: RemotePushTarget::from_delivery("refs/heads/main", &"a".repeat(40)),
        },
        QueueItemSource::System {
            reason: "after delivering task".to_owned(),
        },
    );
    old_push.status = QueueItemStatus::Succeeded;
    old_push.phase = QueuePhase::Completed;
    old_push.created_at = now + time::Duration::seconds(1);
    old_push.updated_at = old_push.created_at;
    store.write_item(&old_push).unwrap();

    let mut fresh = QueueItem::new(
        QueueItemKind::TaskDelivery {
            task_id,
            step: crate::artifacts::FINAL_PATCH_SELECTOR.to_owned(),
            destination: QueueTaskDeliveryDestination::CurrentBranch { push: None },
        },
        QueueItemSource::Task { task_id },
    );
    fresh.created_at = now + time::Duration::seconds(2);
    fresh.updated_at = fresh.created_at;
    fresh.task_delivery_rehearsal = Some(QueueTaskDeliveryRehearsalMetadata {
        target_head_ref: Some("refs/heads/main".to_owned()),
        ..Default::default()
    });
    let fresh_id = fresh.id;
    store.write_item(&fresh).unwrap();

    let mut later = QueueItem::new(
        QueueItemKind::GitCommand {
            args: vec!["status".to_owned()],
            queue_commit: false,
            stage_all: false,
        },
        QueueItemSource::User {
            label: "/git".to_owned(),
        },
    );
    later.created_at = now + time::Duration::seconds(3);
    later.updated_at = later.created_at;
    store.write_item(&later).unwrap();

    let executor = QueueExecutor::new(root.clone(), HarnessAdapterMap::new()).with_options(
        QueueExecutorOptions {
            remote_push_after_task_delivery: true,
            ..QueueExecutorOptions::default()
        },
    );
    let repo = GitRepo::require(&root).unwrap();
    let commit = repo.head_sha().unwrap();
    executor.record_delivery_push(&fresh, &commit).unwrap();
    executor.record_delivery_push(&fresh, &commit).unwrap();

    let items = store.list_items().unwrap();
    let fresh_index = items
        .iter()
        .position(|item| item.id == fresh_id)
        .expect("fresh task apply");
    assert!(matches!(
        items[fresh_index + 1].kind,
        QueueItemKind::RemotePush {
            task_id: item_task_id,
            apply_item_id, ..
        } if item_task_id == task_id && apply_item_id == fresh_id
    ));
    assert_eq!(items[fresh_index + 1].status, QueueItemStatus::Pending);
    assert_eq!(
        items
            .iter()
            .filter(|item| {
                matches!(
                    item.kind,
                    QueueItemKind::RemotePush {
                        task_id: item_task_id,
                        apply_item_id, ..
                    } if item_task_id == task_id && apply_item_id == fresh_id
                )
            })
            .count(),
        1
    );
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn task_delivery_rehearses_tests_and_commit_message_in_pool_before_target_replay() {
    let (_temp, root) = temp_git_repo();
    let (_store, metadata) = completed_task_delivery_fixture(&root, "rehearsed happy\n");
    let command = assert_target_clean_and_print_cwd_command(&root, "target-clean-check");
    write_queue_tests_config(&root, vec![command]);
    fs::write(
        root.join(".forgra/tui.json"),
        r#"{"onboarding":{"model_preset":"cheap"}}"#,
    )
    .unwrap();
    enqueue_task_commit(&root, metadata.id, crate::artifacts::FINAL_PATCH_SELECTOR).unwrap();

    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "queue_commit_message".to_owned(),
        vec![FakeAction::json(json!({
            "subject": "Apply rehearsed change",
            "body": null
        }))],
    )]));
    let mut adapters = HarnessAdapterMap::new();
    adapters.insert(HarnessKind::Codex, fake.clone());

    let report = QueueExecutor::new(root.clone(), adapters)
        .drain()
        .await
        .unwrap();

    assert_eq!(report.processed, 2);
    assert!(report.blocked.is_none());
    assert_eq!(
        fs::read_to_string(root.join("README.md")).unwrap(),
        "rehearsed happy\n"
    );
    let repo = GitRepo::require(&root).unwrap();
    assert!(
        repo.is_clean().unwrap(),
        "{}",
        repo.status_porcelain().unwrap()
    );

    let queue_store = QueueStore::new(root.clone());
    let item = queue_store
        .list_items()
        .unwrap()
        .into_iter()
        .find(|item| {
            matches!(item.kind, QueueItemKind::TaskDelivery { task_id, .. } if task_id == metadata.id)
        })
        .expect("task apply item");
    let rehearsal = item.task_delivery_rehearsal.expect("rehearsal metadata");
    let rehearsal_worktree = rehearsal
        .pooled_worktree_path
        .as_ref()
        .expect("rehearsal worktree");
    assert_ne!(rehearsal_worktree, &root);
    assert!(rehearsal_worktree.as_str().contains(".forgra"));
    assert!(rehearsal_worktree.as_str().contains("pool"));
    assert!(
        rehearsal
            .rehearsed_patch_path
            .as_ref()
            .is_some_and(|path| path.exists())
    );
    assert_pool_slot_idle(rehearsal_worktree);

    let logs = queue_store.read_logs(item.id).unwrap();
    assert!(logs.contains(rehearsal_worktree.as_str()));
    assert!(logs.contains("target-clean-check"));
    let requests = fake.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].step_id, "queue_commit_message");
    assert_eq!(requests[0].options.model.as_deref(), Some("gpt-6-luna"));
    assert_eq!(requests[0].options.effort.as_deref(), Some("high"));
    assert!(requests[0].prompt.contains("subject must agree"));
    assert!(requests[0].prompt.contains("README.md"));
    assert_eq!(&requests[0].cwd, rehearsal_worktree);
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn task_delivery_nested_target_uses_mirrored_cwd_for_rehearsal_tests_and_agents() {
    let (_temp, root) = temp_git_repo();
    fs::create_dir_all(root.join("pkg")).unwrap();
    fs::write(root.join("pkg/README.md"), "base\n").unwrap();
    commit_all(&root, "add nested readme");
    let (store, mut metadata) =
        completed_task_delivery_path_fixture(&root, "pkg/README.md", "nested task\n");
    metadata.target = root.join("pkg");
    metadata.input = Some(WorkflowInput {
        user_prompt: "nested task".to_owned(),
        target: metadata.target.clone(),
        input: None,
        image_attachments: Vec::new(),
    });
    store.replace_metadata(&metadata).unwrap();
    let command = print_working_directory_command(&root, "nested-cwd-check");
    write_queue_tests_config(&root, vec![command]);
    enqueue_task_commit(&root, metadata.id, crate::artifacts::FINAL_PATCH_SELECTOR).unwrap();

    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "queue_commit_message".to_owned(),
        vec![FakeAction::json(json!({
            "subject": "Apply nested task",
            "body": null
        }))],
    )]));
    let mut adapters = HarnessAdapterMap::new();
    adapters.insert(HarnessKind::Codex, fake.clone());

    let report = QueueExecutor::new(root.clone(), adapters)
        .drain()
        .await
        .unwrap();

    assert!(report.blocked.is_none());
    assert_eq!(
        fs::read_to_string(root.join("pkg/README.md")).unwrap(),
        "nested task\n"
    );
    let item = QueueStore::new(root.clone())
        .list_items()
        .unwrap()
        .into_iter()
        .find(|item| {
            matches!(item.kind, QueueItemKind::TaskDelivery { task_id, .. } if task_id == metadata.id)
        })
        .expect("task apply item");
    let rehearsal_worktree = item
        .task_delivery_rehearsal
        .as_ref()
        .and_then(|rehearsal| rehearsal.pooled_worktree_path.as_ref())
        .expect("rehearsal worktree");
    let requests = fake.requests();
    assert_eq!(requests[0].step_id, "queue_commit_message");
    assert_eq!(requests[0].cwd, rehearsal_worktree.join("pkg"));
    let logs = QueueStore::new(root.clone()).read_logs(item.id).unwrap();
    let normalized_logs = logs.replace('\\', "/");
    assert!(normalized_logs.contains("/.forgra/worktrees/"));
    assert!(normalized_logs.contains("/pkg"));
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn task_delivery_in_scope_queue_test_mutation_is_included_in_rehearsed_patch() {
    let (_temp, root) = temp_git_repo();
    let (_store, metadata) = completed_task_delivery_fixture(&root, "before check mutation\n");
    let command = mutate_rehearsal_file_command(
        &root,
        "mutate-readme-check",
        "README.md",
        "after check mutation\n",
    );
    write_queue_tests_config(&root, vec![command]);
    enqueue_task_commit(&root, metadata.id, crate::artifacts::FINAL_PATCH_SELECTOR).unwrap();

    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "queue_commit_message".to_owned(),
        vec![FakeAction::json(json!({
            "subject": "Include queue test mutation",
            "body": null
        }))],
    )]));
    let mut adapters = HarnessAdapterMap::new();
    adapters.insert(HarnessKind::Codex, fake);

    let report = QueueExecutor::new(root.clone(), adapters)
        .drain()
        .await
        .unwrap();

    assert!(report.blocked.is_none());
    let readme = fs::read_to_string(root.join("README.md"))
        .unwrap()
        .replace("\r\n", "\n");
    assert_eq!(readme, "after check mutation\n");

    let queue_store = QueueStore::new(root.clone());
    let item = queue_store
        .list_items()
        .unwrap()
        .into_iter()
        .find(|item| {
            matches!(item.kind, QueueItemKind::TaskDelivery { task_id, .. } if task_id == metadata.id)
        })
        .expect("task apply item");
    let patch_path = item
        .task_delivery_rehearsal
        .as_ref()
        .and_then(|rehearsal| rehearsal.rehearsed_patch_path.as_ref())
        .expect("rehearsed patch");
    let patch = fs::read_to_string(patch_path).unwrap();
    assert!(patch.contains("after check mutation"));
}

#[test]
fn task_delivery_in_scope_unusual_path_queue_test_mutation_passes_scope_validation() {
    let (_temp, root) = temp_git_repo();
    let path = "dir/a b/file name.txt";
    let patch = fast_new_file_patch(&root, path, "after check mutation\n");
    let touched_paths = GitRepo::patch_touched_paths_from_text(&patch);
    assert!(touched_paths.contains(path));

    fs::create_dir_all(root.join("dir/a b")).unwrap();
    fs::write(root.join(path), "after check mutation\n").unwrap();
    GitRepo::validate_changed_paths_in_scope(&root, &touched_paths).unwrap();
    fs::write(root.join("outside.txt"), "outside patch").unwrap();
    let error = GitRepo::validate_changed_paths_in_scope(&root, &touched_paths).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("outside original patch scope: outside.txt")
    );
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn task_delivery_out_of_scope_queue_test_mutation_blocks_before_target_apply() {
    let (_temp, root) = temp_git_repo();
    let initial_readme = fs::read_to_string(root.join("README.md")).unwrap();
    let (_store, metadata) = completed_task_delivery_fixture(&root, "before outside mutation\n");
    let command = mutate_rehearsal_file_command(
        &root,
        "mutate-out-of-scope-check",
        "OUT_OF_SCOPE.txt",
        "outside\n",
    );
    write_queue_tests_config(&root, vec![command]);
    enqueue_task_commit(&root, metadata.id, crate::artifacts::FINAL_PATCH_SELECTOR).unwrap();

    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "queue_commit_message".to_owned(),
        vec![FakeAction::json(json!({
            "subject": "Should not be used",
            "body": null
        }))],
    )]));
    let mut adapters = HarnessAdapterMap::new();
    adapters.insert(HarnessKind::Codex, fake);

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
            .is_some_and(|error| error.contains("OUT_OF_SCOPE.txt"))
    );
    assert_eq!(
        fs::read_to_string(root.join("README.md")).unwrap(),
        initial_readme
    );
    assert!(!root.join("OUT_OF_SCOPE.txt").exists());
    assert!(GitRepo::require(&root).unwrap().is_clean().unwrap());

    let item = QueueStore::new(root.clone()).read_item(blocked.id).unwrap();
    let rehearsal = item.task_delivery_rehearsal.expect("rehearsal metadata");
    assert!(rehearsal.rehearsed_patch_path.is_none());
    assert!(
        rehearsal
            .failure_reason
            .as_deref()
            .is_some_and(|reason| reason.contains("OUT_OF_SCOPE.txt"))
    );
    assert!(item.conflict_resolution.is_none());
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn task_delivery_queue_test_failure_reworks_run_and_unblocks_later_items() {
    let (_temp, root) = temp_git_repo();
    let initial_head = GitRepo::require(&root).unwrap().head_sha().unwrap();
    let initial_readme = fs::read_to_string(root.join("README.md")).unwrap();
    let (store, mut metadata) = completed_workflow_apply_fixture(&root, "queue test change\n");
    let submitted = fs::read(store.final_patch_path()).unwrap();
    let runtime_options = crate::task_options::TaskOptions::default()
        .with_labels(["preserved-runtime-option".to_owned()])
        .with_automation(crate::workflows::types::TaskAutomationMode::Automatic);
    metadata.runtime_options = Some(runtime_options.clone());
    store.replace_metadata(&metadata).unwrap();
    let serial_predecessor = Uuid::new_v4();
    let existing_manifest = crate::launch_manifest::TuiLaunchManifest::start_workflow(
        metadata.workflow_id.clone(),
        WorkflowInput {
            user_prompt: "original launch".to_owned(),
            target: root.clone(),
            input: None,
            image_attachments: Vec::new(),
        },
        metadata.jobs,
        crate::task_options::TaskOptions::default(),
    )
    .with_serial_predecessors([serial_predecessor]);
    crate::launch_manifest::write_tui_launch_manifest(store.root(), &existing_manifest).unwrap();
    fs::create_dir_all(root.join(".forgra")).unwrap();
    fs::write(
        root.join(".forgra").join("config.json"),
        serde_json::to_string_pretty(&json!({
            "queue": {
                "tests": [
                    ["git", "diff", format!("--output={}", store.final_patch_path()), "--", "absent.txt"],
                    ["git", "diff", "--cached", "--exit-code", "--", "README.md"]
                ]
            }
        }))
        .unwrap(),
    )
    .unwrap();
    enqueue_task_commit(&root, metadata.id, crate::artifacts::FINAL_PATCH_SELECTOR).unwrap();
    enqueue_git_command(&root, vec!["status".to_owned()], false).unwrap();

    let report = QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
        .drain()
        .await
        .unwrap();

    assert_eq!(report.reworked_task_ids, vec![metadata.id]);
    assert_eq!(report.processed, 3);
    assert!(report.blocked.is_none());
    let repo = GitRepo::require(&root).unwrap();
    assert_eq!(repo.head_sha().unwrap(), initial_head);
    assert_eq!(
        fs::read_to_string(root.join("README.md")).unwrap(),
        initial_readme
    );
    assert!(repo.is_clean().unwrap());
    let queue_store = QueueStore::new(root.clone());
    let items = queue_store.list_items().unwrap();
    let apply_item = items
        .iter()
        .find(|item| {
            matches!(item.kind, QueueItemKind::TaskDelivery { task_id, .. } if task_id == metadata.id)
        })
        .expect("task apply item");
    assert!(
        !queue_store
            .read_logs(apply_item.id)
            .unwrap()
            .contains("resetting target")
    );

    assert_eq!(apply_item.status, QueueItemStatus::Reworked);
    assert_eq!(apply_item.phase, QueuePhase::Completed);
    assert!(
        apply_item
            .error
            .as_deref()
            .is_some_and(|error| error.contains("queued for rework"))
    );
    let git_item = items
        .iter()
        .find(|item| {
            matches!(
                &item.kind,
                QueueItemKind::GitCommand { args, .. } if args == &vec!["status".to_owned()]
            )
        })
        .expect("later git item");
    assert_eq!(git_item.status, QueueItemStatus::Succeeded);

    let reworked = store.read_metadata().unwrap();
    assert!(fs::read(store.final_patch_path()).unwrap().is_empty());
    let source = reworked
        .step("implement")
        .unwrap()
        .retry_state
        .delivery_rework_execution
        .unwrap();
    assert_eq!(
        fs::read(
            store
                .execution(source)
                .unwrap()
                .delivery_rework_patch_path()
        )
        .unwrap(),
        submitted
    );
    assert_eq!(reworked.status, TaskStatus::Queued);
    let launch_manifest = crate::launch_manifest::read_tui_launch_manifest(store.root()).unwrap();
    assert_eq!(launch_manifest.workflow_options(), Some(&runtime_options));
    assert_eq!(launch_manifest.serial_predecessors(), [serial_predecessor]);
    assert!(matches!(
        launch_manifest.operation,
        crate::launch_manifest::TuiLaunchOperation::Resume { .. }
    ));
    for step_id in ["implement", "tests", "git"] {
        let step = reworked.step(step_id).unwrap();
        assert_eq!(step.status, crate::artifacts::StepStatus::Pending);
        assert!(step.artifact.is_none());
        assert!(step.patch.is_none());
    }

    let test_rework = store
        .latest_test_rework("implement")
        .unwrap()
        .expect("test rework");
    assert_eq!(test_rework.tests_step, "tests");
    assert_eq!(test_rework.implement_step, "implement");
    assert!(!test_rework.automatic);
    let tests: RunTestsResult = serde_json::from_value(test_rework.tests.clone()).unwrap();
    assert!(!tests.passed);
    assert_eq!(
        tests.commands[1].command,
        vec!["git", "diff", "--cached", "--exit-code", "--", "README.md"]
    );
    assert!(tests.commands[1].stdout.contains("queue test change"));
    assert!(test_rework.feedback.is_empty());
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn task_delivery_missing_nextest_queue_test_blocks_without_rework() {
    let (_temp, root) = temp_git_repo();
    let initial_head = GitRepo::require(&root).unwrap().head_sha().unwrap();
    let initial_readme = fs::read_to_string(root.join("README.md")).unwrap();
    let (store, metadata) = completed_workflow_apply_fixture(&root, "queue test change\n");
    let command = write_queue_test_script(
        &root,
        "missing-nextest-check",
        "echo error: no such command: `nextest` 1>&2\r\nexit /b 101".to_owned(),
        "echo 'error: no such command: `nextest`' >&2\nexit 101".to_owned(),
    );
    write_queue_tests_config(&root, vec![command]);
    enqueue_task_commit(&root, metadata.id, crate::artifacts::FINAL_PATCH_SELECTOR).unwrap();
    enqueue_git_command(&root, vec!["status".to_owned()], false).unwrap();

    let report = QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
        .drain()
        .await
        .unwrap();

    assert!(report.reworked_task_ids.is_empty());
    let blocked = report.blocked.expect("blocked queue item");
    assert_eq!(blocked.status, QueueItemStatus::Blocked);
    assert!(
        blocked
            .error
            .as_deref()
            .is_some_and(|error| error.contains("infrastructure/tooling"))
    );
    assert!(
        blocked
            .error
            .as_deref()
            .is_some_and(|error| error.contains("nextest"))
    );

    let repo = GitRepo::require(&root).unwrap();
    assert_eq!(repo.head_sha().unwrap(), initial_head);
    assert_eq!(
        fs::read_to_string(root.join("README.md")).unwrap(),
        initial_readme
    );
    assert!(repo.is_clean().unwrap());
    assert_eq!(store.read_metadata().unwrap().status, TaskStatus::Completed);
    assert!(store.test_reworks_for_step("tests").unwrap().is_empty());

    let queue_store = QueueStore::new(root.clone());
    let items = queue_store.list_items().unwrap();
    let apply_item = items
        .iter()
        .find(|item| {
            matches!(item.kind, QueueItemKind::TaskDelivery { task_id, .. } if task_id == metadata.id)
        })
        .expect("task apply item");
    assert_eq!(apply_item.status, QueueItemStatus::Blocked);
    assert!(
        apply_item
            .error
            .as_deref()
            .is_some_and(|error| error.contains("nextest"))
    );
    let git_item = items
        .iter()
        .find(|item| {
            matches!(
                &item.kind,
                QueueItemKind::GitCommand { args, .. } if args == &vec!["status".to_owned()]
            )
        })
        .expect("later git item");
    assert_eq!(git_item.status, QueueItemStatus::Pending);

    let logs = queue_store.read_logs(apply_item.id).unwrap();
    assert!(logs.contains("target was not changed"));
    assert!(!logs.contains("queued for rework"));
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn task_delivery_queue_test_artifacts_redact_command_stdout_stderr() {
    let (_temp, root) = temp_git_repo();
    let (store, metadata) = completed_workflow_apply_fixture(&root, "queue secret check\n");
    let mut command = write_queue_test_script(
        &root,
        "secret-failing-check",
        "echo stdout GITHUB_TOKEN=queue-secret-value\r\necho stderr Authorization: Basic QWxhZGRpbjpvcGVuIHNlc2FtZQ== 1>&2\r\nexit /b 1".to_owned(),
        "echo 'stdout GITHUB_TOKEN=queue-secret-value'\necho 'stderr Authorization: Basic QWxhZGRpbjpvcGVuIHNlc2FtZQ==' >&2\nexit 1".to_owned(),
    );
    command.push("--api-key=plain-secret-value".to_owned());
    write_queue_tests_config(&root, vec![command]);
    enqueue_task_commit(&root, metadata.id, crate::artifacts::FINAL_PATCH_SELECTOR).unwrap();

    let report = QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
        .drain()
        .await
        .unwrap();

    assert_eq!(report.reworked_task_ids, vec![metadata.id]);
    let test_rework = store
        .latest_test_rework("implement")
        .unwrap()
        .expect("test rework");
    let tests: RunTestsResult = serde_json::from_value(test_rework.tests.clone()).unwrap();
    let result = &tests.commands[0];
    assert!(
        result
            .command
            .iter()
            .any(|arg| arg == "--api-key=[REDACTED]")
    );
    assert!(result.stdout.contains("GITHUB_TOKEN=[REDACTED]"));
    assert!(result.stderr.contains("Authorization: Basic [REDACTED]"));
    let persisted_tests = serde_json::to_string(&test_rework.tests).unwrap();
    for secret in [
        "plain-secret-value",
        "queue-secret-value",
        "QWxhZGRpbjpvcGVuIHNlc2FtZQ==",
    ] {
        assert!(!persisted_tests.contains(secret), "{persisted_tests}");
    }

    let queue_store = QueueStore::new(root.clone());
    let apply_item = queue_store
        .list_items()
        .unwrap()
        .into_iter()
        .find(|item| {
            matches!(item.kind, QueueItemKind::TaskDelivery { task_id, .. } if task_id == metadata.id)
        })
        .expect("task apply item");
    let logs = queue_store.read_logs(apply_item.id).unwrap();
    assert!(logs.contains("--api-key=[REDACTED]"));
    assert!(logs.contains("GITHUB_TOKEN=[REDACTED]"));
    assert!(logs.contains("Authorization: Basic [REDACTED]"));
    assert!(!logs.contains("plain-secret-value"), "{logs}");
    assert!(!logs.contains("queue-secret-value"), "{logs}");
    assert!(!logs.contains("QWxhZGRpbjpvcGVuIHNlc2FtZQ=="), "{logs}");
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn task_delivery_queue_test_failure_stops_after_rework_when_requested() {
    let (_temp, root) = temp_git_repo();
    let (store, metadata) = completed_workflow_apply_fixture(&root, "queue test change\n");
    write_queue_tests_config(
        &root,
        vec![vec![
            "git".to_owned(),
            "diff".to_owned(),
            "--cached".to_owned(),
            "--exit-code".to_owned(),
            "--".to_owned(),
            "README.md".to_owned(),
        ]],
    );
    enqueue_task_commit(&root, metadata.id, crate::artifacts::FINAL_PATCH_SELECTOR).unwrap();
    enqueue_git_command(&root, vec!["status".to_owned()], false).unwrap();

    let report = QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
        .with_options(QueueExecutorOptions {
            stop_after_rework: true,
            ..QueueExecutorOptions::default()
        })
        .drain()
        .await
        .unwrap();

    assert_eq!(report.reworked_task_ids, vec![metadata.id]);
    assert_eq!(report.processed, 2);
    assert!(report.blocked.is_none());

    let items = QueueStore::new(root).list_items().unwrap();
    let apply_item = items
        .iter()
        .find(|item| {
            matches!(item.kind, QueueItemKind::TaskDelivery { task_id, .. } if task_id == metadata.id)
        })
        .expect("task apply item");
    assert_eq!(apply_item.status, QueueItemStatus::Reworked);

    let git_item = items
        .iter()
        .find(|item| {
            matches!(
                &item.kind,
                QueueItemKind::GitCommand { args, .. } if args == &vec!["status".to_owned()]
            )
        })
        .expect("later git item");
    assert_eq!(git_item.status, QueueItemStatus::Pending);
    assert_eq!(store.read_metadata().unwrap().status, TaskStatus::Queued);
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn task_delivery_failed_queue_test_target_mutation_blocks_queue() {
    let (_temp, root) = temp_git_repo();
    let initial_head = GitRepo::require(&root).unwrap().head_sha().unwrap();
    let (store, metadata) = completed_workflow_apply_fixture(&root, "queue test change\n");
    let command = mutate_target_readme_and_fail_command(
        &root,
        "mutate-target-and-fail-check",
        "target check mutation",
    );
    write_queue_tests_config(&root, vec![command]);
    enqueue_task_commit(&root, metadata.id, crate::artifacts::FINAL_PATCH_SELECTOR).unwrap();
    enqueue_git_command(&root, vec!["status".to_owned()], false).unwrap();

    let report = QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
        .drain()
        .await
        .unwrap();

    assert!(report.reworked_task_ids.is_empty());
    assert_eq!(report.processed, 2);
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
    assert_eq!(
        fs::read_to_string(root.join("README.md"))
            .unwrap()
            .replace("\r\n", "\n"),
        "target check mutation\n"
    );

    let queue_store = QueueStore::new(root.clone());
    let items = queue_store.list_items().unwrap();
    let apply_item = items
        .iter()
        .find(|item| {
            matches!(item.kind, QueueItemKind::TaskDelivery { task_id, .. } if task_id == metadata.id)
        })
        .expect("task apply item");
    assert_eq!(apply_item.status, QueueItemStatus::Blocked);
    assert!(
        apply_item
            .task_delivery_rehearsal
            .as_ref()
            .and_then(|rehearsal| rehearsal.failure_reason.as_deref())
            .is_some_and(|reason| reason.contains("uncommitted changes"))
    );
    let git_item = items
        .iter()
        .find(|item| {
            matches!(
                &item.kind,
                QueueItemKind::GitCommand { args, .. } if args == &vec!["status".to_owned()]
            )
        })
        .expect("later git item");
    assert_eq!(git_item.status, QueueItemStatus::Pending);
    assert_eq!(store.read_metadata().unwrap().status, TaskStatus::Completed);
}

#[test]
fn queue_test_failure_classifies_missing_nextest_as_infrastructure() {
    let tests = failed_queue_tests(
        vec!["cargo", "nextest", "run"],
        Some(101),
        "",
        "error: no such command: `nextest`\n\nhelp: a command with a similar name exists: `test`",
    );

    match classify_queue_test_failure(&tests) {
        Some(QueueTestFailureClassification::Infrastructure { reason }) => {
            assert!(reason.contains("nextest"), "{reason}");
        }
        other => panic!("expected infrastructure classification, got {other:?}"),
    }
}

#[test]
fn queue_test_failure_classifies_timeout_as_infrastructure() {
    let tests = failed_queue_tests(
        vec!["cargo", "nextest", "run"],
        None,
        "",
        "queue tests timed out after 1 seconds",
    );

    match classify_queue_test_failure(&tests) {
        Some(QueueTestFailureClassification::Infrastructure { reason }) => {
            assert!(reason.contains("timed out"), "{reason}");
        }
        other => panic!("expected infrastructure classification, got {other:?}"),
    }
}

#[test]
fn queue_test_failure_classifies_launch_failure_as_infrastructure() {
    let tests = failed_queue_tests(
        vec!["missing-check-binary"],
        None,
        "",
        "failed to launch queue test 'missing-check-binary': program not found",
    );

    assert!(matches!(
        classify_queue_test_failure(&tests),
        Some(QueueTestFailureClassification::Infrastructure { .. })
    ));
}

#[test]
fn queue_test_failure_classifies_validation_failures_as_code() {
    let cases = [
        failed_queue_tests(
            vec!["cargo", "fmt", "--check"],
            Some(1),
            "Diff in src/lib.rs:1:\n",
            "",
        ),
        failed_queue_tests(
            vec!["cargo", "clippy", "--all-targets", "--", "-D", "warnings"],
            Some(101),
            "",
            "error: this lint should be fixed\n",
        ),
        failed_queue_tests(
            vec!["cargo", "nextest", "run"],
            Some(100),
            "test failing_test ... FAILED\n",
            "",
        ),
    ];

    for tests in cases {
        assert_eq!(
            classify_queue_test_failure(&tests),
            Some(QueueTestFailureClassification::Code)
        );
    }
}

#[tokio::test]
async fn queue_test_timeout_is_failed_test_result() {
    let (_temp, root) = temp_git_repo();
    let command = write_queue_test_script(
        &root,
        "hanging-queue-check",
        "ping -n 6 127.0.0.1 >nul\r\nexit /b 0".to_owned(),
        "sleep 5\nexit 0".to_owned(),
    );
    let config = ForgraConfig {
        queue: crate::harness_config::QueueConfig {
            tests: vec![command.clone()],
            test_timeout_seconds: 1,
        },
        ..ForgraConfig::default()
    };
    let executor = QueueExecutor::new(root.clone(), HarnessAdapterMap::new());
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

    let tests = executor
        .run_queue_tests_collect(&mut item, &root, &config)
        .await
        .unwrap();

    assert!(!tests.passed);
    assert_eq!(tests.commands.len(), 1);
    assert_eq!(tests.commands[0].command, command);
    assert_eq!(tests.commands[0].status_code, None);
    assert!(!tests.commands[0].success);
    assert!(
        tests.commands[0]
            .stderr
            .contains("queue tests timed out after 1 seconds")
    );
    assert!(matches!(
        classify_queue_test_failure(&tests),
        Some(QueueTestFailureClassification::Infrastructure { .. })
    ));
}

#[tokio::test]
async fn queue_test_launch_failure_is_failed_test_result() {
    let (_temp, root) = temp_git_repo();
    let command = vec!["forgra-definitely-missing-queue-check".to_owned()];
    let config = ForgraConfig {
        queue: crate::harness_config::QueueConfig {
            tests: vec![command.clone()],
            test_timeout_seconds: 30,
        },
        ..ForgraConfig::default()
    };
    let executor = QueueExecutor::new(root.clone(), HarnessAdapterMap::new());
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

    let tests = executor
        .run_queue_tests_collect(&mut item, &root, &config)
        .await
        .unwrap();

    assert!(!tests.passed);
    assert_eq!(tests.commands.len(), 1);
    assert_eq!(tests.commands[0].command, command);
    assert_eq!(tests.commands[0].status_code, None);
    assert!(tests.commands[0].stderr.contains("failed to launch"));
    assert!(matches!(
        classify_queue_test_failure(&tests),
        Some(QueueTestFailureClassification::Infrastructure { .. })
    ));
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn task_delivery_reconstructs_modify_delete_in_rehearsal() {
    check_delivery_conflict(true).await;
}
