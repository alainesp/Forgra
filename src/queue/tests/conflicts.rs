use super::*;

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

#[tokio::test]
async fn task_delivery_conflict_answer_preserves_rehearsal_and_completes_with_push() {
    let (_temp, root) = temp_git_repo();
    configure_local_origin(&root);
    let branch = current_branch(&root);
    crate::git::run_git_checked_at(&root, ["push", "-u", "origin", branch.as_str()]).unwrap();

    // Create a completed task patch against the earlier README.md, then advance
    // target README.md so delivery rehearsal hits a three-way conflict.
    let (store, metadata) = completed_task_delivery_fixture(&root, "task side\n");
    commit_readme(&root, "target side\n", "advance target");
    crate::checkout_gate::register(&root, &metadata).unwrap();

    let item_id = enqueue_task_commit_with_delivery(
        &root,
        metadata.id,
        crate::artifacts::FINAL_PATCH_SELECTOR,
        Some(TaskDeliveryOptions::current_branch(true)),
    )
    .unwrap();

    let fake = Arc::new(FakeHarnessAdapter::with_actions([
        (
            "queue_conflict_resolution".to_owned(),
            vec![
                FakeAction::ask_user(crate::harness_adapters::HarnessUserQuestion {
                    explain: None,
                    kind: crate::harness_adapters::HarnessQuestionKind::Clarification,
                    question: "Keep both sides?".into(),
                    options: vec![],
                    restored_indices: Vec::new(),
                }),
                FakeAction::json_with_effects(
                    resolved_response("combined both sides"),
                    [crate::harness_adapters::FakeEffect::write_file_and_stage(
                        "README.md".to_owned(),
                        "combined both sides\n".to_owned(),
                    )],
                ),
            ],
        ),
        (
            "queue_commit_message".to_owned(),
            vec![FakeAction::json(json!({
                "subject": "Apply resolved task",
                "body": null
            }))],
        ),
    ]));
    let mut adapters = HarnessAdapterMap::new();
    adapters.insert(HarnessKind::Codex, fake);
    let executor = QueueExecutor::new(root.clone(), adapters);

    let first = executor.drain().await.unwrap();
    assert_eq!(
        first.blocked.as_ref().map(|item| item.status),
        Some(QueueItemStatus::WaitingForUser),
        "{first:?}"
    );
    let paused = executor.store.read_item(item_id).unwrap();
    assert!(paused.task_delivery_rehearsal.is_some());

    let answered = executor
        .store
        .answer_conflict_question(item_id, "Keep both sides")
        .unwrap();
    assert_eq!(answered.status, QueueItemStatus::Pending);
    let rehearsal = answered
        .task_delivery_rehearsal
        .as_ref()
        .expect("rehearsal preserved across conflict answer");
    assert!(rehearsal.failure_reason.is_none());
    assert!(rehearsal.rehearsed_patch_path.is_none());
    assert!(!rehearsal.target_replay_started);
    assert!(rehearsal.base_head.is_some());
    assert!(rehearsal.pooled_worktree_path.is_some());

    let second = executor.drain().await.unwrap();
    assert!(second.blocked.is_none(), "{second:?}");
    assert_eq!(
        fs::read_to_string(root.join("README.md")).unwrap(),
        "combined both sides\n"
    );
    let updated_task = store.read_metadata().unwrap();
    assert!(updated_task.git_commit.is_some());
    assert!(!crate::checkout_gate::owns(&root, &updated_task).unwrap());
    let finished = executor.store.read_item(item_id).unwrap();
    let finished_rehearsal = finished
        .task_delivery_rehearsal
        .as_ref()
        .expect("completed item retains task_delivery_rehearsal");
    assert!(finished_rehearsal.target_head_ref.is_some());
    assert!(finished_rehearsal.rehearsed_patch_path.is_some());
    assert!(finished_rehearsal.target_replay_started);
    let items = executor.store.list_items().unwrap();
    assert!(
        items
            .iter()
            .any(|item| matches!(item.kind, QueueItemKind::RemotePush { .. })
                && item.status == QueueItemStatus::Succeeded),
        "{items:?}"
    );
}

#[tokio::test]
async fn task_delivery_conflict_resume_reconstructs_missing_rehearsal_metadata() {
    let (_temp, root) = temp_git_repo();
    let (store, metadata) = completed_task_delivery_fixture(&root, "task side\n");
    commit_readme(&root, "target side\n", "advance target");

    let item_id = enqueue_task_commit_with_delivery(
        &root,
        metadata.id,
        crate::artifacts::FINAL_PATCH_SELECTOR,
        Some(TaskDeliveryOptions::current_branch(false)),
    )
    .unwrap();
    let fake = Arc::new(FakeHarnessAdapter::with_actions([
        (
            "queue_conflict_resolution".to_owned(),
            vec![
                FakeAction::ask_user(crate::harness_adapters::HarnessUserQuestion {
                    explain: None,
                    kind: crate::harness_adapters::HarnessQuestionKind::Clarification,
                    question: "Confirm resolution?".into(),
                    options: vec![],
                    restored_indices: Vec::new(),
                }),
                FakeAction::json_with_effects(
                    resolved_response("reconstructed rehearsal"),
                    [crate::harness_adapters::FakeEffect::write_file_and_stage(
                        "README.md".to_owned(),
                        "reconstructed rehearsal\n".to_owned(),
                    )],
                ),
            ],
        ),
        (
            "queue_commit_message".to_owned(),
            vec![FakeAction::json(json!({
                "subject": "Apply reconstructed task",
                "body": null
            }))],
        ),
    ]));
    let mut adapters = HarnessAdapterMap::new();
    adapters.insert(HarnessKind::Codex, fake);
    let executor = QueueExecutor::new(root.clone(), adapters);

    let first = executor.drain().await.unwrap();
    assert_eq!(
        first.blocked.as_ref().map(|item| item.status),
        Some(QueueItemStatus::WaitingForUser),
        "{first:?}"
    );

    // Simulate a legacy persisted item whose `task_delivery_rehearsal` was wiped.
    let mut persisted = executor.store.read_item(item_id).unwrap();
    persisted.task_delivery_rehearsal = None;
    executor.store.write_item(&persisted).unwrap();

    let confirmed = executor.store.confirm_item(item_id).unwrap();
    assert_eq!(confirmed.status, QueueItemStatus::Pending);

    let second = executor.drain().await.unwrap();
    assert!(second.blocked.is_none(), "{second:?}");
    assert_eq!(
        fs::read_to_string(root.join("README.md")).unwrap(),
        "reconstructed rehearsal\n"
    );
    assert!(store.read_metadata().unwrap().git_commit.is_some());
    let finished = executor.store.read_item(item_id).unwrap();
    assert_eq!(finished.status, QueueItemStatus::Succeeded);
    assert!(finished.task_delivery_rehearsal.is_some());
}
