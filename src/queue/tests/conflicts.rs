use super::*;

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn remote_sync_rebase_conflict_ai_recovers_and_continues() {
    let (_temp, root) = temp_git_repo();
    configure_remote_with_conflicting_update(&root);
    commit_readme(&root, "local side\n", "local side");
    let store = QueueStore::new(root.clone());
    store.ensure().unwrap();
    enqueue_remote_sync(
        &store,
        "test remote sync".to_owned(),
        false,
        QueueItemSource::System {
            reason: "test".to_owned(),
        },
    )
    .unwrap();

    let question = |text: &str| HarnessUserQuestion {
        explain: None,
        kind: crate::harness_adapters::HarnessQuestionKind::CodexAppServerUserInput,
        question: text.to_owned(),
        options: vec![],
        restored_indices: Vec::new(),
    };
    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "queue_conflict_resolution".to_owned(),
        vec![
            FakeAction::ask_user(crate::harness_adapters::HarnessQuestionBatch {
                first: question("Keep the remote wording?"),
                remaining: [question("Which title?")].into(),
            }),
            FakeAction::json_with_effects(
                resolved_response("resolved remote rebase"),
                [FakeEffect::write_file_and_stage(
                    "README.md".to_owned(),
                    "resolved remote\n".to_owned(),
                )],
            ),
        ],
    )]));
    let mut adapters = HarnessAdapterMap::new();
    adapters.insert(HarnessKind::Codex, fake.clone());

    let executor = QueueExecutor::new(root.clone(), adapters);
    let pause = executor
        .drain()
        .await
        .unwrap()
        .blocked
        .expect("paused resolver");
    let queue = QueueStore::new(root.clone());
    assert_eq!(
        queue.read_item(pause.id).unwrap().status,
        QueueItemStatus::WaitingForUser
    );
    let second = queue
        .answer_conflict_question(pause.id, "Keep the remote wording.")
        .unwrap();
    assert_eq!(second.status, QueueItemStatus::WaitingForUser);
    assert_eq!(second.phase, QueuePhase::WaitingForUser);
    assert_eq!(second.error.as_deref().unwrap().trim(), "Which title?");
    assert!(
        second
            .conflict_resolution
            .unwrap()
            .question_answer
            .is_none()
    );
    assert!(executor.drain().await.unwrap().blocked.is_some());
    assert_eq!(fake.requests().len(), 1);
    QueueStore::new(root.clone())
        .answer_conflict_question(pause.id, "Use the local title.")
        .unwrap();
    let report = executor.drain().await.unwrap();

    assert_eq!(report.processed, 1);
    assert!(report.blocked.is_none());
    assert_eq!(
        fs::read_to_string(root.join("README.md")).unwrap(),
        "resolved remote\n"
    );
    let repo = GitRepo::require(&root).unwrap();
    assert!(
        repo.is_clean().unwrap(),
        "{}",
        repo.status_porcelain().unwrap()
    );
    let item = store.list_items().unwrap().remove(0);
    assert!(item.ai_conflict_recovery_attempted);
    assert_eq!(item.status, QueueItemStatus::Succeeded);
    let requests = fake.requests();
    assert_eq!(requests.len(), 2);
    assert!(requests[1].prompt.contains("Keep the remote wording."));
    assert!(requests[1].prompt.contains("Which title?"));
    assert!(requests[1].prompt.contains("Use the local title."));
    assert_eq!(requests[0].cwd, root);
    assert!(requests[0].prompt.contains("remote sync rebase"));
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn queued_git_known_conflicts_ai_recover_and_continue() {
    let case = DirectGitConflictCase::Merge;
    let (_temp, root) = temp_git_repo();
    let args = prepare_direct_git_conflict(&root, case);
    enqueue_git_command(&root, args.clone(), false).unwrap();
    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "queue_conflict_resolution".to_owned(),
        vec![
            FakeAction::ask_user(crate::harness_adapters::HarnessUserQuestion {
                explain: None,
                kind: crate::harness_adapters::HarnessQuestionKind::Clarification,
                question: "Keep the remote wording?".into(),
                options: vec![],
                restored_indices: Vec::new(),
            }),
            FakeAction::json_with_effects(
                resolved_response(case.label()),
                [FakeEffect::write_file_and_stage(
                    "README.md".to_owned(),
                    format!("resolved {}\n", case.label()),
                )],
            ),
        ],
    )]));
    let mut adapters = HarnessAdapterMap::new();
    adapters.insert(HarnessKind::Codex, fake.clone());

    let executor = QueueExecutor::new(root.clone(), adapters);
    let pause = executor
        .drain()
        .await
        .unwrap()
        .blocked
        .expect("paused resolver");
    let queue = QueueStore::new(root.clone());
    assert_eq!(
        queue.read_item(pause.id).unwrap().status,
        QueueItemStatus::WaitingForUser
    );
    queue
        .answer_conflict_question(pause.id, "Keep the remote wording.")
        .unwrap();
    let report = executor.drain().await.unwrap();

    if let Some(blocked) = report.blocked.as_ref() {
        let item = QueueStore::new(root.clone()).read_item(blocked.id).unwrap();
        panic!("{} blocked: {blocked:?}; item: {item:?}", case.label());
    }
    assert_eq!(
        fs::read_to_string(root.join("README.md")).unwrap(),
        format!("resolved {}\n", case.label())
    );
    let repo = GitRepo::require(&root).unwrap();
    assert!(
        repo.is_clean().unwrap(),
        "{}",
        repo.status_porcelain().unwrap()
    );
    let git_item = QueueStore::new(root.clone())
        .list_items()
        .unwrap()
        .into_iter()
        .find(|item| matches!(&item.kind, QueueItemKind::GitCommand { args: item_args, .. } if item_args == &args))
        .expect("git queue item");
    assert_eq!(git_item.status, QueueItemStatus::Succeeded);
    assert!(git_item.ai_conflict_recovery_attempted);
    let requests = fake.requests();
    assert_eq!(requests.len(), 2);
    assert!(requests[1].prompt.contains("Keep the remote wording."));
    assert_eq!(requests[0].cwd, root);
    assert!(requests[0].prompt.contains(case.label()));
    assert!(requests[0].prompt.contains("## Objective"));
    assert!(requests[0].prompt.contains("## Context"));
    assert!(requests[0].prompt.contains("Source context:"));
    assert!(
        requests[0]
            .prompt
            .contains(&format!("git {}", args.join(" ")))
    );
    assert!(
        requests[0]
            .prompt
            .contains("Conflicted paths:\n- README.md")
    );
    assert!(requests[0].prompt.contains("Allowed edit paths:"));
    assert!(!requests[0].prompt.contains("Conflict diff:"));
    assert!(!requests[0].prompt.contains("diff --cc README.md"));
    assert!(!requests[0].prompt.contains("Task intent:"));
    assert!(!requests[0].prompt.contains("Implementation result:"));
    assert!(!requests[0].prompt.contains("Patch-touched paths:"));
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn direct_conflict_scope_allows_cleanly_applied_paths_from_operation() {
    let (_temp, root) = temp_git_repo();
    let base_branch = current_branch(&root);
    crate::git::run_git_checked_at(&root, ["checkout", "-b", "merge-side"]).unwrap();
    fs::write(root.join("README.md"), "merge side\n").unwrap();
    fs::write(root.join("CLEAN.txt"), "cleanly applied\n").unwrap();
    crate::git::run_git_checked_at(&root, ["add", "README.md", "CLEAN.txt"]).unwrap();
    crate::git::run_git_checked_at(&root, ["commit", "-m", "merge side"]).unwrap();
    crate::git::run_git_checked_at(&root, ["checkout", base_branch.as_str()]).unwrap();
    commit_readme(&root, "target side\n", "target side");
    let args = vec!["merge".to_owned(), "merge-side".to_owned()];
    enqueue_git_command(&root, args.clone(), false).unwrap();

    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "queue_conflict_resolution".to_owned(),
        vec![FakeAction::json_with_effects(
            resolved_response("resolved merge with clean path"),
            [FakeEffect::write_file_and_stage(
                "README.md".to_owned(),
                "resolved merge\n".to_owned(),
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
    let repo = GitRepo::require(&root).unwrap();
    assert!(
        repo.is_clean().unwrap(),
        "{}",
        repo.status_porcelain().unwrap()
    );
    assert_eq!(
        fs::read_to_string(root.join("README.md")).unwrap(),
        "resolved merge\n"
    );
    assert_eq!(
        fs::read_to_string(root.join("CLEAN.txt")).unwrap(),
        "cleanly applied\n"
    );
    let git_item = QueueStore::new(root.clone())
        .list_items()
        .unwrap()
        .into_iter()
        .find(|item| matches!(&item.kind, QueueItemKind::GitCommand { args: item_args, .. } if item_args == &args))
        .expect("merge queue item");
    assert_eq!(git_item.status, QueueItemStatus::Succeeded);
    assert!(git_item.ai_conflict_recovery_attempted);
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn direct_conflict_scope_rejects_cleanly_applied_path_mutation() {
    let (_temp, root) = temp_git_repo();
    let base_branch = current_branch(&root);
    crate::git::run_git_checked_at(&root, ["checkout", "-b", "merge-side"]).unwrap();
    fs::write(root.join("README.md"), "merge side\n").unwrap();
    fs::write(root.join("CLEAN.txt"), "cleanly applied\n").unwrap();
    crate::git::run_git_checked_at(&root, ["add", "README.md", "CLEAN.txt"]).unwrap();
    crate::git::run_git_checked_at(&root, ["commit", "-m", "merge side"]).unwrap();
    crate::git::run_git_checked_at(&root, ["checkout", base_branch.as_str()]).unwrap();
    commit_readme(&root, "target side\n", "target side");
    let args = vec!["merge".to_owned(), "merge-side".to_owned()];
    enqueue_git_command(&root, args, false).unwrap();

    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "queue_conflict_resolution".to_owned(),
        vec![FakeAction::json_with_effects(
            resolved_response("resolved merge with clean path mutation"),
            [
                FakeEffect::write_file_and_stage(
                    "README.md".to_owned(),
                    "resolved merge\n".to_owned(),
                ),
                FakeEffect::write_file_and_stage(
                    "CLEAN.txt".to_owned(),
                    "resolver changed clean path\n".to_owned(),
                ),
            ],
        )],
    )]));
    let mut adapters = HarnessAdapterMap::new();
    adapters.insert(HarnessKind::Codex, fake);

    let report = QueueExecutor::new(root.clone(), adapters)
        .drain()
        .await
        .unwrap();

    let blocked = report.blocked.expect("blocked queue item");
    assert_eq!(blocked.status, QueueItemStatus::Conflict);
    assert_eq!(
        blocked.error.as_deref(),
        Some(AI_CONFLICT_RECOVERY_FAILED_ERROR)
    );
    let item = QueueStore::new(root.clone()).read_item(blocked.id).unwrap();
    assert!(
        item.conflict_resolution
            .as_ref()
            .and_then(|metadata| metadata.failure_reason.as_deref())
            .is_some_and(|failure| failure.contains("CLEAN.txt"))
    );
    assert_eq!(
        fs::read_to_string(root.join("CLEAN.txt")).unwrap(),
        "resolver changed clean path\n"
    );
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn direct_conflict_scope_rejects_preexisting_dirty_path_mutation() {
    let (_temp, root) = temp_git_repo();
    fs::write(root.join("DIRTY.txt"), "original dirty file\n").unwrap();
    commit_all(&root, "add dirty file");
    let args = prepare_direct_git_conflict(&root, DirectGitConflictCase::Merge);
    fs::write(root.join("DIRTY.txt"), "preexisting dirty\n").unwrap();
    enqueue_git_command(&root, args, false).unwrap();

    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "queue_conflict_resolution".to_owned(),
        vec![FakeAction::json_with_effects(
            resolved_response("resolved merge with dirty path mutation"),
            [
                FakeEffect::write_file_and_stage(
                    "README.md".to_owned(),
                    "resolved merge\n".to_owned(),
                ),
                FakeEffect::write_file_and_stage(
                    "DIRTY.txt".to_owned(),
                    "resolver changed dirty path\n".to_owned(),
                ),
            ],
        )],
    )]));
    let mut adapters = HarnessAdapterMap::new();
    adapters.insert(HarnessKind::Codex, fake);

    let report = QueueExecutor::new(root.clone(), adapters)
        .drain()
        .await
        .unwrap();

    let blocked = report.blocked.expect("blocked queue item");
    assert_eq!(blocked.status, QueueItemStatus::Conflict);
    assert_eq!(
        blocked.error.as_deref(),
        Some(AI_CONFLICT_RECOVERY_FAILED_ERROR)
    );
    let item = QueueStore::new(root.clone()).read_item(blocked.id).unwrap();
    assert!(
        item.conflict_resolution
            .as_ref()
            .and_then(|metadata| metadata.failure_reason.as_deref())
            .is_some_and(|failure| failure.contains("DIRTY.txt"))
    );
    assert_eq!(
        fs::read_to_string(root.join("DIRTY.txt")).unwrap(),
        "resolver changed dirty path\n"
    );
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn queued_git_apply_three_way_recovery_requires_staged_original_conflict_path() {
    let (_temp, root) = temp_git_repo();
    let patch_path = prepare_apply_three_way_conflict_patch(&root, "apply side\n", "target side\n");
    let args = vec![
        "apply".to_owned(),
        "--3way".to_owned(),
        patch_path.to_string(),
    ];
    enqueue_git_command(&root, args, false).unwrap();

    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "queue_conflict_resolution".to_owned(),
        vec![FakeAction::json_with_effects(
            resolved_response("reset without staged resolution"),
            [FakeEffect::run_git(vec![
                "reset".to_owned(),
                "--hard".to_owned(),
                "HEAD".to_owned(),
            ])],
        )],
    )]));
    let mut adapters = HarnessAdapterMap::new();
    adapters.insert(HarnessKind::Codex, fake);

    let report = QueueExecutor::new(root.clone(), adapters)
        .drain()
        .await
        .unwrap();

    let blocked = report.blocked.expect("blocked queue item");
    assert_eq!(blocked.status, QueueItemStatus::Conflict);
    assert_eq!(
        blocked.error.as_deref(),
        Some(AI_CONFLICT_RECOVERY_FAILED_ERROR)
    );
    let item = QueueStore::new(root.clone()).read_item(blocked.id).unwrap();
    assert_eq!(
        item.ai_conflict_recovery_conflicted_paths,
        vec!["README.md".to_owned()]
    );
    assert!(
        item.conflict_resolution
            .as_ref()
            .and_then(|metadata| metadata.failure_reason.as_deref())
            .is_some_and(|failure| failure.contains("requires staged resolutions"))
    );
    assert!(
        GitRepo::require(&root)
            .unwrap()
            .conflicted_paths()
            .unwrap()
            .is_empty()
    );
    assert!(
        staged_files(&GitRepo::require(&root).unwrap())
            .unwrap()
            .is_empty()
    );
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn direct_conflict_recovery_failure_preserves_conflict_state() {
    let (_temp, root) = temp_git_repo();
    let patch_path = prepare_apply_three_way_conflict_patch(&root, "apply side\n", "target side\n");
    let args = vec![
        "apply".to_owned(),
        "--3way".to_owned(),
        patch_path.to_string(),
    ];
    enqueue_git_command(&root, args, false).unwrap();

    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "queue_conflict_resolution".to_owned(),
        vec![FakeAction::json(resolved_response("claimed resolved"))],
    )]));
    let mut adapters = HarnessAdapterMap::new();
    adapters.insert(HarnessKind::Codex, fake.clone());

    let report = QueueExecutor::new(root.clone(), adapters)
        .drain()
        .await
        .unwrap();

    let blocked = report.blocked.expect("blocked queue item");
    assert_eq!(blocked.status, QueueItemStatus::Conflict);
    assert_eq!(
        blocked.error.as_deref(),
        Some(AI_CONFLICT_RECOVERY_FAILED_ERROR)
    );
    let item = QueueStore::new(root.clone()).read_item(blocked.id).unwrap();
    assert!(item.ai_conflict_recovery_attempted);
    assert_eq!(fake.requests().len(), 1);
    assert!(
        item.conflict_resolution
            .as_ref()
            .and_then(|metadata| metadata.failure_reason.as_deref())
            .is_some()
    );
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn direct_conflict_answer_requires_the_saved_merge_head() {
    let (_temp, root) = temp_git_repo();
    let args = prepare_direct_git_conflict(&root, DirectGitConflictCase::Merge);
    let queued = enqueue_git_command(&root, args.clone(), false).unwrap();
    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "queue_conflict_resolution".to_owned(),
        vec![FakeAction::ask_user(
            crate::harness_adapters::HarnessUserQuestion {
                explain: None,
                kind: crate::harness_adapters::HarnessQuestionKind::Clarification,
                question: "Which wording?".into(),
                options: vec![],
                restored_indices: Vec::new(),
            },
        )],
    )]));
    let mut adapters = HarnessAdapterMap::new();
    adapters.insert(HarnessKind::Codex, fake.clone());
    let executor = QueueExecutor::new(root.clone(), adapters);
    let report = executor.drain().await.unwrap();
    assert_eq!(
        report.blocked.unwrap().status,
        QueueItemStatus::WaitingForUser
    );
    let mut item = executor
        .store
        .answer_conflict_question(queued, "Keep target wording")
        .unwrap();
    let repo = GitRepo::require(&root).unwrap();
    let saved = item
        .conflict_resolution
        .as_mut()
        .unwrap()
        .direct_target
        .as_mut()
        .unwrap();
    assert_eq!(
        saved.identity,
        DirectConflictOperation::Merge.identity(&repo).unwrap()
    );
    saved.identity = Some("other paused merge".into());
    let error = executor
        .try_continue_existing_direct_target_resolution(&mut item, &repo, Some(&args))
        .await
        .unwrap_err();
    assert!(error.to_string().contains("no longer matches"));
    assert_eq!(fake.requests().len(), 1);
    assert!(!repo.conflicted_paths().unwrap().is_empty());
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn direct_conflict_continue_failure_blocks_for_manual_retry() {
    let (_temp, root) = temp_git_repo();
    let args = prepare_direct_git_conflict(&root, DirectGitConflictCase::Merge);
    enqueue_git_command(&root, args, false).unwrap();
    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "queue_conflict_resolution".to_owned(),
        vec![FakeAction::json_with_effects(
            resolved_response("resolved then locked"),
            [
                FakeEffect::write_file_and_stage(
                    "README.md".to_owned(),
                    "resolved then lock\n".to_owned(),
                ),
                FakeEffect::lock_git_index(),
            ],
        )],
    )]));
    let mut adapters = HarnessAdapterMap::new();
    adapters.insert(HarnessKind::Codex, fake);

    let report = QueueExecutor::new(root.clone(), adapters)
        .drain()
        .await
        .unwrap();

    let blocked = report.blocked.expect("blocked queue item");
    assert_eq!(blocked.status, QueueItemStatus::Conflict);
    assert_eq!(
        blocked.error.as_deref(),
        Some(AI_CONFLICT_RECOVERY_FAILED_ERROR)
    );
    let item = QueueStore::new(root.clone()).read_item(blocked.id).unwrap();
    assert!(
        item.conflict_resolution
            .as_ref()
            .and_then(|metadata| metadata.failure_reason.as_deref())
            .is_some_and(|failure| failure.contains("--continue failed"))
    );
    remove_file_if_exists(git_index_lock_path(&root)).unwrap();
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn direct_conflict_retry_continues_manual_resolution_without_ai() {
    let (_temp, root) = temp_git_repo();
    let patch_path = prepare_apply_three_way_conflict_patch(&root, "apply side\n", "target side\n");
    let args = vec![
        "apply".to_owned(),
        "--3way".to_owned(),
        patch_path.to_string(),
    ];
    enqueue_git_command(&root, args, false).unwrap();

    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "queue_conflict_resolution".to_owned(),
        vec![FakeAction::fail("resolver unavailable".to_owned())],
    )]));
    let mut adapters = HarnessAdapterMap::new();
    adapters.insert(HarnessKind::Codex, fake.clone());
    let first_report = QueueExecutor::new(root.clone(), adapters)
        .drain()
        .await
        .unwrap();
    let blocked = first_report.blocked.expect("blocked queue item");

    fs::write(root.join("README.md"), "manual resolution\n").unwrap();
    crate::git::run_git_checked_at(&root, ["add", "--", "README.md"]).unwrap();
    let queue_store = QueueStore::new(root.clone());
    let retried = queue_store.retry_item(blocked.id).unwrap();
    assert!(retried.ai_conflict_recovery_attempted);

    let retry_report = QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
        .drain()
        .await
        .unwrap();

    assert!(retry_report.blocked.is_none());
    assert_eq!(fake.requests().len(), 1);
    let item = queue_store.read_item(blocked.id).unwrap();
    assert_eq!(item.status, QueueItemStatus::Succeeded);
    assert_eq!(
        fs::read_to_string(root.join("README.md")).unwrap(),
        "manual resolution\n"
    );
    assert_eq!(
        staged_files(&GitRepo::require(&root).unwrap()).unwrap(),
        vec!["README.md".to_owned()]
    );
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn task_delivery_conflict_resolution_uses_isolated_worktree_and_commits() {
    check_delivery_conflict(false).await;
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn task_delivery_nested_conflict_resolution_uses_mirrored_cwd_and_full_writable_root() {
    let (_temp, root) = temp_git_repo();
    fs::create_dir_all(root.join("pkg")).unwrap();
    fs::write(root.join("pkg/README.md"), "base\n").unwrap();
    commit_all(&root, "add nested readme");
    let (store, mut metadata) =
        completed_task_delivery_path_fixture(&root, "pkg/README.md", "task side\n");
    metadata.target = root.join("pkg");
    metadata.input = Some(WorkflowInput {
        user_prompt: "nested conflict".to_owned(),
        target: metadata.target.clone(),
        input: None,
        image_attachments: Vec::new(),
    });
    store.replace_metadata(&metadata).unwrap();
    fs::write(root.join("pkg/README.md"), "target side\n").unwrap();
    commit_all(&root, "advance nested target");
    enqueue_task_commit(&root, metadata.id, crate::artifacts::FINAL_PATCH_SELECTOR).unwrap();

    let fake = Arc::new(FakeHarnessAdapter::with_actions([
        (
            "queue_conflict_resolution".to_owned(),
            vec![FakeAction::json_with_effects(
                json!({
                    "resolved": true,
                    "remaining_paths": [],
                    "blocker": null,
                    "summary": "resolved nested README"
                }),
                [FakeEffect::write_file_and_stage(
                    "README.md".to_owned(),
                    "resolved nested\n".to_owned(),
                )],
            )],
        ),
        (
            "queue_commit_message".to_owned(),
            vec![FakeAction::json(json!({
                "subject": "Resolve nested queued apply",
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
    assert_eq!(
        fs::read_to_string(root.join("pkg/README.md")).unwrap(),
        "resolved nested\n"
    );
    let item = QueueStore::new(root.clone())
        .list_items()
        .unwrap()
        .into_iter()
        .find(|item| {
            matches!(item.kind, QueueItemKind::TaskDelivery { task_id, .. } if task_id == metadata.id)
        })
        .expect("task apply item");
    let resolver_worktree = item
        .conflict_resolution
        .as_ref()
        .and_then(|conflict| conflict.pooled_worktree_path.as_ref())
        .expect("resolver worktree");
    let requests = fake.requests();
    let resolver_request = requests
        .iter()
        .find(|request| request.step_id == "queue_conflict_resolution")
        .expect("resolver request");
    assert_eq!(resolver_request.cwd, resolver_worktree.join("pkg"));
    assert_eq!(requests.len(), 2);
    for request in &requests {
        assert_eq!(request.catalog_root.as_ref(), Some(&root));
    }
    assert_eq!(
        resolver_request.workspace_writable_root.as_ref(),
        Some(resolver_worktree)
    );
    assert!(
        resolver_request
            .prompt
            .contains("Conflicted paths:\n- pkg/README.md")
    );
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn failed_queue_conflict_resolution_preserves_pool_and_leaves_target_clean() {
    let (_temp, root) = temp_git_repo();
    let (store, metadata) = completed_task_delivery_fixture(&root, "run side\n");
    fs::write(root.join("README.md"), "target side\n").unwrap();
    commit_all(&root, "advance target");
    let repo = GitRepo::require(&root).unwrap();
    let base_head = repo.head_sha().unwrap();
    let queue_store = QueueStore::new(root.clone());
    let mut item = QueueItem::new(
        QueueItemKind::TaskDelivery {
            task_id: metadata.id,
            step: crate::artifacts::FINAL_PATCH_SELECTOR.to_owned(),
            destination: QueueTaskDeliveryDestination::CurrentBranch { push: None },
        },
        QueueItemSource::Task {
            task_id: metadata.id,
        },
    );
    let resolver_step = queue_resolver_pool_step_id(item.id);
    let resolver_worktree = repo
        .acquire_resolver_worktree(metadata.id, &resolver_step, &base_head)
        .unwrap();
    let patch_path = store
        .patch_path_for_step(&metadata, crate::artifacts::FINAL_PATCH_SELECTOR)
        .unwrap();
    let apply = GitRepo::apply_patch_three_way_at(&resolver_worktree, &patch_path).unwrap();
    assert!(!apply.success);
    item.status = QueueItemStatus::Conflict;
    item.phase = QueuePhase::ResolvingConflicts;
    item.error = Some(AI_CONFLICT_RECOVERY_FAILED_ERROR.to_owned());
    item.task_delivery_rehearsal = Some(QueueTaskDeliveryRehearsalMetadata {
        base_head: Some(base_head.clone()),
        attempt_count: 1,
        pooled_worktree_path: Some(resolver_worktree.clone()),
        rehearsed_patch_path: None,
        failure_reason: Some("conflicts remain after AI resolution attempt".to_owned()),
        target_head_ref: None,
        target_replay_started: false,
    });
    item.conflict_resolution = Some(QueueConflictResolutionMetadata {
        base_head: Some(base_head),
        attempt_count: 1,
        pooled_worktree_path: Some(resolver_worktree.clone()),
        resolved_patch_path: None,
        failure_reason: Some("conflicts remain after AI resolution attempt".to_owned()),
        ..Default::default()
    });
    queue_store.write_item(&item).unwrap();
    assert_eq!(
        fs::read_to_string(root.join("README.md")).unwrap(),
        "target side\n"
    );
    assert!(GitRepo::require(&root).unwrap().is_clean().unwrap());

    let item = queue_store.read_item(item.id).unwrap();
    let conflict = item
        .conflict_resolution
        .as_ref()
        .expect("conflict metadata");
    assert!(conflict.failure_reason.is_some());
    let resolver_worktree = conflict
        .pooled_worktree_path
        .as_ref()
        .expect("resolver worktree path")
        .clone();
    assert!(resolver_worktree.exists());
    assert!(GitRepo::conflicted_paths_at(&root).unwrap().is_empty());
    assert!(
        GitRepo::conflicted_paths_at(&resolver_worktree)
            .unwrap()
            .contains(&"README.md".to_owned())
    );
    let slot_id = resolver_worktree.file_name().expect("pool slot id");
    let lease_path = resolver_worktree
        .parent()
        .expect("pool root")
        .join(format!("{slot_id}.lease"));
    assert!(lease_path.exists());

    fs::write(resolver_worktree.join("README.md"), "manual resolution\n").unwrap();
    crate::git::run_git_checked_at(&resolver_worktree, ["add", "--", "README.md"]).unwrap();
    let retried = queue_store.retry_item(item.id).unwrap();
    assert!(retried.conflict_resolution.is_some());
    assert!(lease_path.exists());

    let retry_fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "queue_commit_message".to_owned(),
        vec![FakeAction::json(json!({
            "subject": "Apply manual conflict resolution",
            "body": null
        }))],
    )]));
    let mut retry_adapters = HarnessAdapterMap::new();
    retry_adapters.insert(HarnessKind::Codex, retry_fake.clone());
    let retry_report = QueueExecutor::new(root.clone(), retry_adapters)
        .drain()
        .await
        .unwrap();

    assert!(retry_report.blocked.is_none());
    assert_eq!(
        fs::read_to_string(root.join("README.md")).unwrap(),
        "manual resolution\n"
    );
    let repo = GitRepo::require(&root).unwrap();
    assert!(
        repo.is_clean().unwrap(),
        "{}",
        repo.status_porcelain().unwrap()
    );
    assert_eq!(
        queue_store.read_item(item.id).unwrap().status,
        QueueItemStatus::Succeeded
    );
    assert_eq!(
        retry_fake
            .requests()
            .iter()
            .filter(|request| request.step_id == "queue_conflict_resolution")
            .count(),
        0
    );
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn task_delivery_retry_releases_stale_retained_conflict_and_rehearses_current_head() {
    let (_temp, root) = temp_git_repo();
    let (_store, metadata) = completed_task_delivery_fixture(&root, "run side\n");
    fs::write(root.join("README.md"), "target side\n").unwrap();
    commit_all(&root, "advance target");
    let stale_base_head = GitRepo::require(&root).unwrap().head_sha().unwrap();
    let queue_store = QueueStore::new(root.clone());
    let mut item = QueueItem::new(
        QueueItemKind::TaskDelivery {
            task_id: metadata.id,
            step: crate::artifacts::FINAL_PATCH_SELECTOR.to_owned(),
            destination: QueueTaskDeliveryDestination::CurrentBranch { push: None },
        },
        QueueItemSource::Task {
            task_id: metadata.id,
        },
    );
    let stale_worktree = GitRepo::require(&root)
        .unwrap()
        .acquire_pooled_worktree(metadata.id, &queue_resolver_pool_step_id(item.id))
        .unwrap();
    item.status = QueueItemStatus::Conflict;
    item.phase = QueuePhase::ResolvingConflicts;
    item.error = Some(AI_CONFLICT_RECOVERY_FAILED_ERROR.to_owned());
    item.task_delivery_rehearsal = Some(QueueTaskDeliveryRehearsalMetadata {
        base_head: Some(stale_base_head.clone()),
        attempt_count: 1,
        pooled_worktree_path: Some(stale_worktree.clone()),
        rehearsed_patch_path: None,
        failure_reason: Some("conflicts remain after AI resolution attempt".to_owned()),
        target_head_ref: None,
        target_replay_started: false,
    });
    item.conflict_resolution = Some(QueueConflictResolutionMetadata {
        base_head: Some(stale_base_head),
        attempt_count: 1,
        pooled_worktree_path: Some(stale_worktree.clone()),
        resolved_patch_path: None,
        failure_reason: Some("conflicts remain after AI resolution attempt".to_owned()),
        ..Default::default()
    });
    queue_store.write_item(&item).unwrap();
    assert_pool_slot_leased_to(
        &stale_worktree,
        metadata.id,
        &queue_resolver_pool_step_id(item.id),
    );

    fs::write(root.join("README.md"), "initial\n").unwrap();
    commit_all(&root, "restore target base");
    queue_store.retry_item(item.id).unwrap();

    let retry_fake = Arc::new(FakeHarnessAdapter::with_actions([
        (
            "queue_conflict_resolution".to_owned(),
            vec![FakeAction::fail("second AI should not run".to_owned())],
        ),
        (
            "queue_commit_message".to_owned(),
            vec![FakeAction::json(json!({
                "subject": "Apply after stale retained conflict",
                "body": null
            }))],
        ),
    ]));
    let mut retry_adapters = HarnessAdapterMap::new();
    retry_adapters.insert(HarnessKind::Codex, retry_fake.clone());
    let retry_report = QueueExecutor::new(root.clone(), retry_adapters)
        .drain()
        .await
        .unwrap();

    assert!(retry_report.blocked.is_none());
    assert_eq!(
        fs::read_to_string(root.join("README.md")).unwrap(),
        "run side\n"
    );
    let repo = GitRepo::require(&root).unwrap();
    assert!(
        repo.is_clean().unwrap(),
        "{}",
        repo.status_porcelain().unwrap()
    );
    assert_pool_slot_idle(&stale_worktree);
    let requests = retry_fake.requests();
    assert_eq!(
        requests
            .iter()
            .filter(|request| request.step_id == "queue_conflict_resolution")
            .count(),
        0
    );
    assert_eq!(
        requests
            .iter()
            .filter(|request| request.step_id == "queue_commit_message")
            .count(),
        1
    );
    let logs = queue_store.read_logs(item.id).unwrap();
    assert!(logs.contains("preserved task delivery conflict base HEAD"));
    assert!(logs.contains("retrying task delivery rehearsal"));
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn queue_test_out_of_scope_resolver_edit_blocks_before_target_apply() {
    let (_temp, root) = temp_git_repo();
    let (_store, metadata) = completed_task_delivery_fixture(&root, "run side\n");
    fs::write(root.join("README.md"), "target side\n").unwrap();
    commit_all(&root, "advance target");

    let config_path = root.join(".forgra").join("config.json");
    fs::write(
        &config_path,
        serde_json::to_string_pretty(&json!({
            "queue": {
                "tests": [[
                    "git",
                    "mv",
                    "-f",
                    "README.md",
                    "OUT_OF_SCOPE.txt"
                ]]
            }
        }))
        .unwrap(),
    )
    .unwrap();
    enqueue_task_commit(&root, metadata.id, crate::artifacts::FINAL_PATCH_SELECTOR).unwrap();

    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "queue_conflict_resolution".to_owned(),
        vec![FakeAction::json_with_effects(
            json!({
                "resolved": true,
                    "remaining_paths": [],
                    "blocker": null,
                "summary": "resolved README"
            }),
            [FakeEffect::write_file_and_stage(
                "README.md".to_owned(),
                "resolved\n".to_owned(),
            )],
        )],
    )]));
    let mut adapters = HarnessAdapterMap::new();
    adapters.insert(HarnessKind::Codex, fake);

    let report = QueueExecutor::new(root.clone(), adapters)
        .drain()
        .await
        .unwrap();

    let blocked = report.blocked.expect("blocked queue item");
    assert_eq!(blocked.status, QueueItemStatus::Conflict);
    assert!(
        blocked
            .error
            .as_deref()
            .is_some_and(|error| error == AI_CONFLICT_RECOVERY_FAILED_ERROR)
    );
    assert_eq!(
        fs::read_to_string(root.join("README.md")).unwrap(),
        "target side\n"
    );
    assert!(!root.join("OUT_OF_SCOPE.txt").exists());
    assert!(GitRepo::require(&root).unwrap().is_clean().unwrap());

    let queue_store = QueueStore::new(root.clone());
    let item = queue_store.read_item(blocked.id).unwrap();
    let conflict = item
        .conflict_resolution
        .as_ref()
        .expect("conflict metadata");
    assert!(conflict.resolved_patch_path.is_none());
    assert!(
        conflict
            .failure_reason
            .as_deref()
            .is_some_and(|failure| failure.contains("OUT_OF_SCOPE.txt"))
    );
}

#[test]
fn direct_conflict_operation_classifies_known_states_and_apply_three_way() {
    struct Case {
        states: &'static [&'static str],
        args: &'static [&'static str],
        expected: Option<DirectConflictOperation>,
    }

    for case in [
        Case {
            states: &["CHERRY_PICK_HEAD"],
            args: &["status"],
            expected: Some(DirectConflictOperation::CherryPick),
        },
        Case {
            states: &["REVERT_HEAD"],
            args: &["status"],
            expected: Some(DirectConflictOperation::Revert),
        },
        Case {
            states: &["MERGE_HEAD"],
            args: &["status"],
            expected: Some(DirectConflictOperation::Merge),
        },
        Case {
            states: &["rebase-merge"],
            args: &["status"],
            expected: Some(DirectConflictOperation::Rebase),
        },
        Case {
            states: &["rebase-apply"],
            args: &["rebase", "upstream"],
            expected: Some(DirectConflictOperation::Rebase),
        },
        Case {
            states: &["rebase-apply"],
            args: &["am", "--3way", "patch.mbox"],
            expected: Some(DirectConflictOperation::Am),
        },
        Case {
            states: &[],
            args: &["apply", "--3way", "task.patch"],
            expected: Some(DirectConflictOperation::ApplyThreeWay),
        },
        Case {
            states: &[],
            args: &["status"],
            expected: None,
        },
    ] {
        let args = case
            .args
            .iter()
            .map(|arg| (*arg).to_owned())
            .collect::<Vec<_>>();
        let operation = direct_conflict_operation_from_state(Some(&args), |path| {
            Ok(case.states.contains(&path))
        })
        .unwrap();
        assert_eq!(operation, case.expected);
    }

    assert_eq!(DirectConflictOperation::Merge.label(), "merge");
    assert_eq!(
        DirectConflictOperation::CherryPick.continue_args().unwrap(),
        &["-c", "core.editor=true", "cherry-pick", "--continue"]
    );
    assert!(
        DirectConflictOperation::ApplyThreeWay
            .continue_args()
            .is_none()
    );
}
