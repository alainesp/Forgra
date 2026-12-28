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
