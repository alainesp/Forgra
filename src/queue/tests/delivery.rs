use super::*;

#[test]
fn queue_item_json_uses_task_delivery_and_rejects_legacy_kinds() {
    let task_id = Uuid::new_v4();

    assert!(
        serde_json::from_value::<QueueItemKind>(json!({
            "type": "task_commit",
            "run_id": task_id,
            "step": "final"
        }))
        .is_err()
    );

    assert!(
        serde_json::from_value::<QueueItemKind>(json!({
            "type": "task_commit",
            "task_id": task_id,
            "step": "final"
        }))
        .is_err()
    );

    assert!(
        serde_json::from_value::<QueueItemKind>(json!({
            "type": "task_pull_request",
            "run_id": task_id,
            "step": "final"
        }))
        .is_err()
    );

    assert!(
        serde_json::from_value::<QueueItemKind>(json!({
            "type": "task_pull_request",
            "task_id": task_id,
            "step": "final",
            "branch": "forgra/task-test",
            "base_branch": "main"
        }))
        .is_err()
    );

    assert!(
        serde_json::from_value::<QueueItemKind>(json!({
            "type": "remote_push",
            "run_id": task_id
        }))
        .is_err()
    );

    assert!(
        serde_json::from_value::<QueueItemSource>(json!({
            "type": "task",
            "run_id": task_id
        }))
        .is_err()
    );

    let source: QueueItemSource = serde_json::from_value(json!({
        "type": "task",
        "task_id": task_id
    }))
    .expect("task source");
    assert!(matches!(
        source,
        QueueItemSource::Task {
            task_id: parsed_task_id,
        } if parsed_task_id == task_id
    ));

    let value = serde_json::to_value(QueueItemKind::TaskDelivery {
        task_id,
        step: "final".to_owned(),
        destination: QueueTaskDeliveryDestination::CurrentBranch { push: None },
    })
    .expect("task delivery json");
    assert_eq!(value["type"], json!("task_delivery"));
    assert_eq!(value["task_id"], json!(task_id));
    assert_eq!(value["destination"]["type"], json!("current_branch"));
    assert!(value.get("run_id").is_none());
}

#[test]
fn classifies_git_commands() {
    let cases: &[(&[&str], GitCommandClass)] = &[
        (&["checkout", "--", "."], GitCommandClass::HighRisk),
        (
            &["checkout", "--pathspec-from-file=paths.txt"],
            GitCommandClass::HighRisk,
        ),
        (
            &["checkout", "--pathspec-from-file", "paths.txt"],
            GitCommandClass::HighRisk,
        ),
        (&["checkout", "-qf", "main"], GitCommandClass::HighRisk),
        (
            &["checkout", "-fB", "review-branch"],
            GitCommandClass::HighRisk,
        ),
        (&["restore", "."], GitCommandClass::HighRisk),
        (
            &["restore", "--pathspec-from-file=paths.txt"],
            GitCommandClass::HighRisk,
        ),
        (
            &["restore", "--pathspec-from-file", "paths.txt"],
            GitCommandClass::HighRisk,
        ),
        (&["rm", "-r"], GitCommandClass::HighRisk),
        (
            &["update-ref", "-d", "refs/heads/old"],
            GitCommandClass::HighRisk,
        ),
        (&["worktree", "remove", "../old"], GitCommandClass::HighRisk),
        (&["config", "user.name", "Alice"], GitCommandClass::HighRisk),
        (&["config", "edit", "--local"], GitCommandClass::HighRisk),
        (&["push", "--force-with-lease"], GitCommandClass::HighRisk),
        (&["reset", "--hard"], GitCommandClass::HighRisk),
        (&["status"], GitCommandClass::ReadOnly),
        (&["diff"], GitCommandClass::ReadOnly),
        (&["show"], GitCommandClass::ReadOnly),
        (&["log"], GitCommandClass::ReadOnly),
        (&["branch", "-vv"], GitCommandClass::ReadOnly),
        (&["remote", "-v"], GitCommandClass::ReadOnly),
        (&["remote", "show", "origin"], GitCommandClass::ReadOnly),
        (
            &["config", "--show-origin", "--get", "user.name"],
            GitCommandClass::ReadOnly,
        ),
        (
            &[
                "config",
                "--get-urlmatch",
                "section.url",
                "https://example.com",
            ],
            GitCommandClass::ReadOnly,
        ),
        (
            &["config", "--get-regexp", "name", "value_regex"],
            GitCommandClass::ReadOnly,
        ),
        (&["worktree", "list"], GitCommandClass::ReadOnly),
        (&["checkout", "main"], GitCommandClass::Mutating),
        (&["checkout", "README.md"], GitCommandClass::Mutating),
        (&["push"], GitCommandClass::Mutating),
        (&["reset", "--mixed"], GitCommandClass::Mutating),
        (&["commit", "-m", "x"], GitCommandClass::Mutating),
    ];

    for (args, expected) in cases {
        let args = args.iter().map(|arg| (*arg).to_owned()).collect::<Vec<_>>();
        assert_eq!(
            classify_git_command(&args),
            *expected,
            "git {}",
            args.join(" ")
        );
    }
}

#[test]
fn git_commit_stage_all_flag_is_forgra_handled() {
    let parsed = parse_git_queue_command(vec![
        "commit".to_owned(),
        "--stage-all".to_owned(),
        "-m".to_owned(),
        "ship it".to_owned(),
    ]);

    assert!(parsed.stage_all);
    assert!(!parsed.queue_commit);
    assert_eq!(parsed.args, vec!["commit", "-m", "ship it"]);

    let non_commit = parse_git_queue_command(vec!["stash".to_owned(), "--stage-all".to_owned()]);
    assert!(!non_commit.stage_all);
    assert_eq!(non_commit.args, vec!["stash", "--stage-all"]);

    let message_value = parse_git_queue_command(vec![
        "commit".to_owned(),
        "-m".to_owned(),
        "--stage-all".to_owned(),
    ]);
    assert!(!message_value.stage_all);
    assert_eq!(message_value.args, vec!["commit", "-m", "--stage-all"]);

    let path_value = parse_git_queue_command(vec![
        "commit".to_owned(),
        "--".to_owned(),
        "--stage-all".to_owned(),
    ]);
    assert!(!path_value.stage_all);
    assert_eq!(path_value.args, vec!["commit", "--", "--stage-all"]);
}

#[test]
fn queue_status_drain_state_is_one_classification() {
    for (status, drain_state) in [
        (QueueItemStatus::Succeeded, QueueDrainState::Completed),
        (QueueItemStatus::Reworked, QueueDrainState::Completed),
        (QueueItemStatus::Cancelled, QueueDrainState::Completed),
        (QueueItemStatus::Pending, QueueDrainState::Runnable),
        (QueueItemStatus::Running, QueueDrainState::Blocked),
        (QueueItemStatus::Failed, QueueDrainState::Blocked),
        (QueueItemStatus::Blocked, QueueDrainState::Blocked),
        (QueueItemStatus::Conflict, QueueDrainState::Blocked),
        (
            QueueItemStatus::ConfirmationRequired,
            QueueDrainState::Blocked,
        ),
        (QueueItemStatus::Interrupted, QueueDrainState::Blocked),
    ] {
        assert_eq!(status.drain_state(), drain_state);
    }
}

#[test]
fn queue_item_high_risk_is_derived_from_git_args() {
    for args in [
        vec!["checkout".to_owned(), "--".to_owned(), ".".to_owned()],
        vec![
            "checkout".to_owned(),
            "--pathspec-from-file=paths.txt".to_owned(),
        ],
        vec!["restore".to_owned(), ".".to_owned()],
        vec![
            "restore".to_owned(),
            "--pathspec-from-file=paths.txt".to_owned(),
        ],
        vec!["rm".to_owned(), "-r".to_owned(), "README.md".to_owned()],
        vec![
            "update-ref".to_owned(),
            "-d".to_owned(),
            "refs/heads/old".to_owned(),
        ],
        vec![
            "worktree".to_owned(),
            "remove".to_owned(),
            "../old".to_owned(),
        ],
        vec![
            "config".to_owned(),
            "user.name".to_owned(),
            "Alice".to_owned(),
        ],
        vec![
            "checkout".to_owned(),
            "-fB".to_owned(),
            "review-branch".to_owned(),
        ],
        vec!["config".to_owned(), "edit".to_owned(), "--local".to_owned()],
    ] {
        let item = QueueItem::new(
            QueueItemKind::GitCommand {
                args,
                queue_commit: false,
                stage_all: false,
            },
            QueueItemSource::User {
                label: "/git".to_owned(),
            },
        );
        assert!(item.is_high_risk(), "{}", item.title());
        assert!(item.needs_confirmation(), "{}", item.title());
    }

    let item = QueueItem::new(
        QueueItemKind::GitCommand {
            args: vec!["checkout".to_owned(), "--".to_owned(), ".".to_owned()],
            queue_commit: false,
            stage_all: false,
        },
        QueueItemSource::User {
            label: "/git".to_owned(),
        },
    );
    let mut stale_value = serde_json::to_value(&item).unwrap();
    stale_value["high_risk"] = json!(false);
    assert!(serde_json::from_value::<QueueItem>(stale_value).is_err());
    assert!(item.is_high_risk());
    assert!(item.needs_confirmation());

    let safe_item = QueueItem::new(
        QueueItemKind::GitCommand {
            args: vec!["status".to_owned()],
            queue_commit: false,
            stage_all: false,
        },
        QueueItemSource::User {
            label: "status".to_owned(),
        },
    );
    assert!(!safe_item.is_high_risk());
    assert!(!safe_item.needs_confirmation());
}

#[test]
fn prior_task_delivery_detection_counts_any_delivery_item_only() {
    let (_temp, root) = temp_git_repo();
    let queue_store = QueueStore::new(root.clone());
    let cancelled_task = Uuid::new_v4();
    let reworked_task = Uuid::new_v4();
    let remote_sync_only_task = Uuid::new_v4();

    let mut cancelled = QueueItem::new(
        QueueItemKind::TaskDelivery {
            task_id: cancelled_task,
            step: crate::artifacts::FINAL_PATCH_SELECTOR.to_owned(),
            destination: QueueTaskDeliveryDestination::CurrentBranch { push: None },
        },
        QueueItemSource::Task {
            task_id: cancelled_task,
        },
    );
    cancelled.status = QueueItemStatus::Cancelled;
    queue_store.write_item(&cancelled).unwrap();

    let mut reworked = QueueItem::new(
        QueueItemKind::TaskDelivery {
            task_id: reworked_task,
            step: crate::artifacts::FINAL_PATCH_SELECTOR.to_owned(),
            destination: QueueTaskDeliveryDestination::PullRequest {
                branch: None,
                base_branch: None,
            },
        },
        QueueItemSource::Task {
            task_id: reworked_task,
        },
    );
    reworked.status = QueueItemStatus::Reworked;
    queue_store.write_item(&reworked).unwrap();

    let remote_sync = QueueItem::new(
        QueueItemKind::RemoteSync {
            reason: format!("before delivering completed task {remote_sync_only_task}"),
            allow_dirty: false,
        },
        QueueItemSource::System {
            reason: format!("task {remote_sync_only_task}"),
        },
    );
    queue_store.write_item(&remote_sync).unwrap();

    assert!(task_has_any_prior_delivery_item(&root, cancelled_task).unwrap());
    assert!(task_has_any_prior_delivery_item(&root, reworked_task).unwrap());
    assert!(!task_has_any_prior_delivery_item(&root, remote_sync_only_task).unwrap());
}

#[test]
fn scrub_obsolete_codex_trust_warnings_preserves_current_role_and_unrelated_warnings() {
    let (_temp, root) = temp_git_repo();
    write_codex_trust_queue_config(
        &root,
        r#"{
                "harness_profiles": {
                    "plan-danger": {
                        "harness": "codex",
                        "approval_policy": "full_access"
                    },
                    "review-danger": {
                        "harness": "codex",
                        "approval_policy": "full_access"
                    }
                },
                "roles": {
                    "plan": "plan-danger",
                    "review": "review-danger"
                }
            }"#,
    );
    let config = load_validated_forgra_config(&root).unwrap();
    let before = crate::codex_trust::evaluate_codex_trust(&root, &config).unwrap();
    let plan_warning = before.role_warning(HarnessRole::WorkflowPlan).unwrap();
    let review_warning = before.role_warning(HarnessRole::ReviewHigh).unwrap();
    crate::codex_trust::trust_codex_profile(&root, &config, "plan-danger").unwrap();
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
    item.status = QueueItemStatus::Succeeded;
    item.phase = QueuePhase::Completed;
    item.warnings = vec![
        plan_warning,
        "unrelated warning".to_owned(),
        review_warning.clone(),
    ];
    let item_id = item.id;
    store.write_item(&item).unwrap();

    assert_eq!(
        store
            .scrub_obsolete_codex_trust_warnings(&evaluation)
            .unwrap(),
        1
    );

    let stored = store.read_item(item_id).unwrap();
    assert_eq!(stored.status, QueueItemStatus::Succeeded);
    assert_eq!(
        stored.warnings,
        ["unrelated warning".to_owned(), review_warning]
    );
}

#[tokio::test]
async fn task_delivery_executor_blocks_child_subtask_item_created_directly() {
    let (_temp, root) = temp_git_repo();
    let (store, mut metadata) = completed_task_delivery_fixture(&root, "run side\n");
    metadata.parent_subtask = Some(crate::artifacts::TaskParentSubtask {
        workflow: None,
        parent_task_id: Uuid::new_v4(),
        index: 1,
        total: 2,
        title: "child".to_owned(),
        previous_sibling_id: None,
    });
    store.replace_metadata(&metadata).unwrap();
    let queue_store = QueueStore::new(root.clone());
    let item = QueueItem::new(
        QueueItemKind::TaskDelivery {
            task_id: metadata.id,
            step: crate::artifacts::FINAL_PATCH_SELECTOR.to_owned(),
            destination: QueueTaskDeliveryDestination::CurrentBranch { push: None },
        },
        QueueItemSource::Task {
            task_id: metadata.id,
        },
    );
    queue_store.write_item(&item).unwrap();

    let report = QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
        .drain()
        .await
        .unwrap();

    let blocked = report.blocked.expect("blocked child apply item");
    assert_eq!(blocked.status, QueueItemStatus::Blocked);
    assert!(
        blocked
            .error
            .as_deref()
            .is_some_and(|error| error.contains("child subtask patches"))
    );
    assert_eq!(
        fs::read_to_string(root.join("README.md")).unwrap(),
        "initial\n"
    );
}

#[test]
fn queue_append_log_redacts_secret_values() {
    let (_temp, root) = temp_git_repo();
    let store = QueueStore::new(root);
    let id = Uuid::new_v4();

    store
        .append_log(
            id,
            "remote output Authorization: Bearer ghp_abcdefghijklmnopqrstuvwxyz1234567890",
        )
        .unwrap();

    let logs = store.read_logs(id).unwrap();
    assert_eq!(logs, "remote output Authorization: Bearer [REDACTED]\n");
    assert!(!logs.contains("ghp_abcdefghijklmnopqrstuvwxyz1234567890"));
}

#[test]
fn queue_write_item_redacts_git_command_args_in_item_json() {
    let (_temp, root) = temp_git_repo();
    let store = QueueStore::new(root);
    let token = "ghp_abcdefghijklmnopqrstuvwxyz1234567890";
    let item = QueueItem::new(
        QueueItemKind::GitCommand {
            args: vec![
                "-c".to_owned(),
                format!("http.extraHeader=Authorization: Bearer {token}"),
                "fetch".to_owned(),
                format!("https://{token}@github.com/owner/repo.git"),
            ],
            queue_commit: false,
            stage_all: false,
        },
        QueueItemSource::User {
            label: format!("/git fetch https://{token}@github.com/owner/repo.git"),
        },
    );
    let item_id = item.id;

    store.write_item(&item).unwrap();

    let item_json = fs::read_to_string(store.item_path(item_id)).unwrap();
    assert!(!item_json.contains(token));
    assert!(item_json.contains("http.extraHeader=Authorization: Bearer [REDACTED]"));
    assert!(item_json.contains("https://[REDACTED]@github.com/owner/repo.git"));

    let stored = store.read_item(item_id).unwrap();
    let QueueItemKind::GitCommand { args, .. } = stored.kind else {
        panic!("expected git command item");
    };
    assert_eq!(
        args,
        vec![
            "-c".to_owned(),
            "http.extraHeader=Authorization: Bearer [REDACTED]".to_owned(),
            "fetch".to_owned(),
            "https://[REDACTED]@github.com/owner/repo.git".to_owned(),
        ]
    );
}

#[test]
fn queue_blocked_item_from_item_redacts_command_title_and_error() {
    let token = "ghp_abcdefghijklmnopqrstuvwxyz1234567890";
    let mut item = QueueItem::new(
        QueueItemKind::GitCommand {
            args: vec![
                "-c".to_owned(),
                format!("http.extraHeader=Authorization: Bearer {token}"),
                "fetch".to_owned(),
                "https://user:password@example.com/owner/repo.git".to_owned(),
            ],
            queue_commit: false,
            stage_all: false,
        },
        QueueItemSource::User {
            label: "/git fetch".to_owned(),
        },
    );
    item.status = QueueItemStatus::Failed;
    item.phase = QueuePhase::RunningGit;
    item.error = Some(format!(
        "git command failed: Authorization: Bearer {token}\nhttps://user:password@example.com/owner/repo.git"
    ));

    let blocked = QueueBlockedItem::from_item(&item);

    assert!(blocked.title.contains("Authorization: Bearer [REDACTED]"));
    assert!(
        blocked
            .title
            .contains("https://[REDACTED]@example.com/owner/repo.git")
    );
    assert!(!blocked.title.contains(token));
    assert!(!blocked.title.contains("user:password"));
    let error = blocked.error.as_deref().expect("blocked error");
    assert!(error.contains("Authorization: Bearer [REDACTED]"));
    assert!(error.contains("https://[REDACTED]@example.com/owner/repo.git"));
    assert!(!error.contains(token));
    assert!(!error.contains("user:password"));
}

#[tokio::test]
async fn successful_drain_reports_processed_items_without_blocker() {
    let (_temp, root) = temp_git_repo();
    enqueue_git_command(&root, vec!["status".to_owned()], false).unwrap();

    let report = QueueExecutor::new(root, HarnessAdapterMap::new())
        .drain()
        .await
        .unwrap();

    assert_eq!(report.processed, 1);
    assert!(report.blocked.is_none());
}

#[tokio::test]
async fn high_risk_git_checkout_waits_for_confirmation_without_running() {
    let (_temp, root) = temp_git_repo();
    fs::write(root.join("README.md"), "dirty\n").unwrap();
    let store = QueueStore::new(root.clone());
    let item = QueueItem::new(
        QueueItemKind::GitCommand {
            args: vec!["checkout".to_owned(), "--".to_owned(), ".".to_owned()],
            queue_commit: false,
            stage_all: false,
        },
        QueueItemSource::User {
            label: "/git".to_owned(),
        },
    );
    let item_id = item.id;
    store.write_item(&item).unwrap();

    let report = QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
        .drain()
        .await
        .unwrap();

    assert_eq!(report.processed, 1);
    let blocker = report.blocked.expect("checkout waits for confirmation");
    assert_eq!(blocker.id, item_id);
    assert_eq!(blocker.status, QueueItemStatus::ConfirmationRequired);
    assert_eq!(blocker.phase, QueuePhase::WaitingForConfirmation);
    assert_eq!(
        blocker.error.as_deref(),
        Some("high-risk git command requires explicit confirmation")
    );
    assert_eq!(
        fs::read_to_string(root.join("README.md")).unwrap(),
        "dirty\n"
    );

    let stored = store.read_item(item_id).unwrap();
    assert_eq!(stored.status, QueueItemStatus::ConfirmationRequired);
    assert_eq!(stored.phase, QueuePhase::WaitingForConfirmation);
    assert!(!stored.confirmed);
}

#[tokio::test]
async fn duplicate_task_delivery_after_existing_commit_is_noop() {
    let (_temp, root) = temp_git_repo();
    let (task_store, mut metadata) = completed_task_delivery_fixture(&root, "already delivered\n");
    let delivered_sha = GitRepo::require(&root).unwrap().head_sha().unwrap();
    metadata.git_commit = Some(TaskGitCommit {
        sha: delivered_sha,
        subject: Some("Already delivered".to_owned()),
        branch: None,
        committed_at: OffsetDateTime::now_utc(),
    });
    task_store.replace_metadata(&metadata).unwrap();

    let queue_store = QueueStore::new(root.clone());
    let item = QueueItem::new(
        QueueItemKind::TaskDelivery {
            task_id: metadata.id,
            step: crate::artifacts::FINAL_PATCH_SELECTOR.to_owned(),
            destination: QueueTaskDeliveryDestination::CurrentBranch { push: None },
        },
        QueueItemSource::Task {
            task_id: metadata.id,
        },
    );
    let item_id = item.id;
    queue_store.write_item(&item).unwrap();

    let report = QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
        .drain()
        .await
        .unwrap();

    assert_eq!(report.processed, 1);
    assert!(report.blocked.is_none());
    let stored = queue_store.read_item(item_id).unwrap();
    assert_eq!(stored.status, QueueItemStatus::Succeeded);
    assert!(stored.warnings.iter().any(|warning| {
        warning.contains("already delivered") && warning.contains("duplicate queue item")
    }));
    assert!(
        queue_store
            .read_logs(item_id)
            .unwrap()
            .contains("skipping duplicate queue item")
    );
}

#[test]
fn task_branch_delivery_commits_without_touching_target_checkout() {
    let (_temp, root) = temp_utf8_dir();
    let task_id = Uuid::parse_str("aaaaaaaa-aaaa-4aaa-aaaa-aaaaaaaaaaaa").unwrap();
    let mut metadata = TaskMetadata::new("workflow", root, None, TaskKind::Workflow, 1);
    metadata.id = task_id;

    assert_eq!(
        generated_task_branch(&metadata, "Apply on task branch"),
        "forgra/task-aaaaaaaa"
    );
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn selected_paths_commit_blocks_unrelated_prestaged_file_without_staging_selection() {
    let (_temp, root) = temp_git_repo();
    fs::write(root.join("README.md"), "selected change\n").unwrap();
    fs::write(root.join("unrelated.txt"), "unrelated\n").unwrap();
    crate::git::run_git_checked_at(&root, ["add", "unrelated.txt"]).unwrap();
    enqueue_selected_paths_commit(&root, vec!["README.md".to_owned()]).unwrap();

    let report = QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
        .drain()
        .await
        .unwrap();

    let blocked = report.blocked.expect("blocked selected-path commit");
    assert_eq!(blocked.status, QueueItemStatus::Blocked);
    assert!(
        blocked
            .error
            .as_deref()
            .is_some_and(|error| error.contains("unrelated.txt")),
        "{blocked:?}"
    );
    let status = crate::git::run_git_at(&root, ["status", "--porcelain"]).unwrap();
    assert!(status.contains(" M README.md"), "{status}");
    assert!(status.contains("A  unrelated.txt"), "{status}");
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn selected_paths_commit_stages_and_commits_untracked_file() {
    let (_temp, root) = temp_git_repo();
    fs::write(root.join("new.txt"), "new\n").unwrap();
    enqueue_selected_paths_commit(&root, vec!["new.txt".to_owned()]).unwrap();

    let report = QueueExecutor::new(
        root.clone(),
        selected_path_commit_adapters("Add selected file"),
    )
    .drain()
    .await
    .unwrap();

    assert!(report.blocked.is_none(), "{report:?}");
    let log = crate::git::run_git_at(&root, ["log", "-1", "--pretty=%s"]).unwrap();
    assert_eq!(log.trim(), "Add selected file");
    let status = crate::git::run_git_at(&root, ["status", "--porcelain"]).unwrap();
    assert!(status.trim().is_empty(), "{status}");
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn selected_paths_commit_commits_rename_when_old_and_new_paths_are_selected() {
    let (_temp, root) = temp_git_repo();
    fs::rename(root.join("README.md"), root.join("README-renamed.md")).unwrap();
    enqueue_selected_paths_commit(
        &root,
        vec!["README.md".to_owned(), "README-renamed.md".to_owned()],
    )
    .unwrap();

    let report = QueueExecutor::new(root.clone(), selected_path_commit_adapters("Rename readme"))
        .drain()
        .await
        .unwrap();

    assert!(report.blocked.is_none(), "{report:?}");
    let status = crate::git::run_git_at(&root, ["status", "--porcelain"]).unwrap();
    assert!(status.trim().is_empty(), "{status}");
    let changed = crate::git::run_git_at(
        &root,
        [
            "diff-tree",
            "--no-commit-id",
            "--name-status",
            "-r",
            "-M",
            "HEAD",
        ],
    )
    .unwrap();
    assert!(changed.contains("README.md"), "{changed}");
    assert!(changed.contains("README-renamed.md"), "{changed}");
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn selected_paths_commit_handles_staged_removals_and_rename_edits() {
    for rename in [false, true] {
        let (_temp, root) = temp_git_repo();
        let mut paths = vec!["README.md".to_owned()];
        if rename {
            run_git_at(&root, ["mv", "README.md", "new.md"]).unwrap();
            fs::write(root.join("new.md"), "whole file\n").unwrap();
            paths.push("new.md".to_owned());
        } else {
            run_git_at(&root, ["rm", "README.md"]).unwrap();
        }
        enqueue_selected_paths_commit(&root, paths).unwrap();
        let report = QueueExecutor::new(
            root.clone(),
            selected_path_commit_adapters("Remove original readme"),
        )
        .drain()
        .await
        .unwrap();
        assert!(report.blocked.is_none(), "{report:?}");
        assert!(
            run_git_at(&root, ["status", "--porcelain"])
                .unwrap()
                .is_empty()
        );
        assert!(
            run_git_at(&root, ["ls-tree", "HEAD", "README.md"])
                .unwrap()
                .is_empty()
        );
        if rename {
            assert_eq!(
                run_git_at(&root, ["show", "HEAD:new.md"]).unwrap(),
                "whole file\n"
            );
        }
    }
}

#[cfg(unix)]
#[tokio::test]
async fn selected_paths_commit_pathspec_magic_filename_does_not_broaden_staging() {
    let (_temp, root) = temp_git_repo();
    let magic = ":(glob)*.txt";
    fs::write(root.join(magic), "magic\n").unwrap();
    fs::write(root.join("other.txt"), "other\n").unwrap();
    enqueue_selected_paths_commit(&root, vec![magic.to_owned()]).unwrap();

    let report = QueueExecutor::new(
        root.clone(),
        selected_path_commit_adapters("Add magic filename"),
    )
    .drain()
    .await
    .unwrap();

    assert!(report.blocked.is_none(), "{report:?}");
    let committed =
        crate::git::run_git_at(&root, ["show", "--name-only", "--format=", "HEAD"]).unwrap();
    assert!(committed.lines().any(|line| line == magic), "{committed}");
    let status = crate::git::run_git_at(&root, ["status", "--porcelain"]).unwrap();
    assert!(status.contains("?? other.txt"), "{status}");
    assert!(!status.contains(magic), "{status}");
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn selected_paths_commit_runs_and_commits() {
    let (_temp, root) = temp_git_repo();
    fs::write(root.join("README.md"), "changed\n").unwrap();
    let id = enqueue_selected_paths_commit(&root, vec!["README.md".to_owned()]).unwrap();

    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "queue_commit_message".to_owned(),
        vec![FakeAction::json(json!({
            "subject": "Update readme",
            "body": "Test body"
        }))],
    )]));
    let mut adapters = HarnessAdapterMap::new();
    adapters.insert(HarnessKind::Codex, fake.clone());

    let queue = QueueStore::new(root.clone());
    queue.recover_interrupted().unwrap();
    let executor = QueueExecutor::new(root.clone(), adapters);
    let path = crate::runtime_config::tui_document::tui_config_path(&root);
    let stale = r#"{"workflow_overrides":{"ask":{"ask":{"harness":"fake_claude"}}}}"#;
    fs::write(&path, stale).unwrap();
    let error = executor.drain().await.unwrap_err();
    assert!(format!("{error:#}").contains("workflow_overrides.ask.ask.harness"));
    assert_eq!(
        queue.read_item(id).unwrap().status,
        QueueItemStatus::Pending
    );
    assert_eq!(fs::read_to_string(&path).unwrap(), stale);
    assert!(fake.requests().is_empty());
    fs::write(path, "{}").unwrap();
    executor.drain().await.unwrap();
    let log = crate::git::run_git_at(&root, ["log", "-1", "--pretty=%s"]).unwrap();
    assert_eq!(log.trim(), "Update readme");
    let requests = fake.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].harness_role, Some(HarnessRole::Git));
    assert!(requests[0].timeout.is_zero());
    assert_eq!(requests[0].options.model.as_deref(), Some("gpt-6.3-astra"));
    assert_eq!(requests[0].options.effort.as_deref(), Some("low"));
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn git_commit_stage_all_stages_before_running_commit() {
    let (_temp, root) = temp_git_repo();
    fs::write(root.join("README.md"), "changed\n").unwrap();
    fs::write(root.join("new.txt"), "new\n").unwrap();
    enqueue_git_command_with_stage_all(
        &root,
        vec!["commit".to_owned(), "-m".to_owned(), "Stage all".to_owned()],
        false,
        true,
    )
    .unwrap();

    QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
        .drain()
        .await
        .unwrap();

    let subject = crate::git::run_git_at(&root, ["log", "-1", "--pretty=%s"]).unwrap();
    assert_eq!(subject.trim(), "Stage all");
    assert!(
        crate::git::run_git_at(&root, ["status", "--porcelain"])
            .unwrap()
            .trim()
            .is_empty()
    );
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn task_delivery_uses_workflow_final_commit_message() {
    let (_temp, root) = temp_git_repo();
    let repo = GitRepo::require(&root).unwrap();
    let graph = WorkflowGraph::builder()
        .steps([
            Step::harness::<ImplementationResult>(
                "implement",
                HarnessKind::FakeCodex,
                "implement",
                Vec::new(),
                StepMode::Mutating,
                Duration::from_secs(1),
                PermissionPosture::WorkspaceWrite,
            )
            .unwrap(),
            Step::tool::<RunTestsResult>(
                "tests",
                ToolSpec::RunTests { commands: vec![] },
                vec!["implement".into()],
                StepMode::ReadOnly,
            )
            .unwrap(),
            Step::git_tool(
                "git",
                "tests",
                vec![],
                "workflow.plan_implement_review.git",
                vec!["implement".into(), "tests".into()],
                Duration::from_secs(1),
            )
            .unwrap(),
        ])
        .final_step("git")
        .build()
        .unwrap();
    let mut metadata = TaskMetadata::new(
        "workflow",
        root.clone(),
        Some(crate::workflows::types::WorkflowInput {
            user_prompt: "change readme".to_owned(),
            target: root.clone(),
            input: None,
            image_attachments: Vec::new(),
        }),
        TaskKind::Workflow,
        1,
    );
    metadata.status = TaskStatus::Completed;
    metadata.set_test_graph(graph.clone());
    let worktree = repo.create_worktree(metadata.id, "implement").unwrap();
    fs::write(worktree.join("README.md"), "workflow message\n").unwrap();
    let patch = GitRepo::diff_binary(&worktree).unwrap();
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    let patch_rel = store.write_patch_artifacts("git", &patch).unwrap().unwrap();
    metadata.steps = graph
        .steps()
        .iter()
        .map(crate::artifacts::StepTaskMetadata::pending)
        .collect();
    metadata.step_mut("git").unwrap().patch = Some(patch_rel);
    store.replace_metadata(&metadata).unwrap();
    let git_schema = &graph.step("git").unwrap().output_schema;
    store
        .write_artifact(
            "git",
            &json!({
                "subject": "Use workflow message",
                "body": "From git artifact"
            }),
            git_schema,
        )
        .unwrap();
    enqueue_task_commit(&root, metadata.id, crate::artifacts::FINAL_PATCH_SELECTOR).unwrap();

    QueueStore::new(root.clone()).recover_interrupted().unwrap();
    QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
        .drain()
        .await
        .unwrap();

    let subject = crate::git::run_git_at(&root, ["log", "-1", "--pretty=%s"]).unwrap();
    assert_eq!(subject.trim(), "Use workflow message");
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn task_delivery_uses_recorded_workflow_commit_message_artifact() {
    let (_temp, root) = temp_git_repo();
    let repo = GitRepo::require(&root).unwrap();
    let graph = WorkflowGraph::builder()
        .steps([
            Step::harness::<ImplementationResult>(
                "implement",
                HarnessKind::FakeCodex,
                "implement",
                Vec::new(),
                StepMode::Mutating,
                Duration::from_secs(1),
                PermissionPosture::WorkspaceWrite,
            )
            .unwrap(),
            Step::tool::<RunTestsResult>(
                "tests",
                ToolSpec::RunTests { commands: vec![] },
                vec!["implement".into()],
                StepMode::ReadOnly,
            )
            .unwrap(),
            Step::git_tool(
                "git",
                "tests",
                vec![],
                "workflow.plan_implement_review.git",
                vec!["implement".into(), "tests".into()],
                Duration::from_secs(1),
            )
            .unwrap(),
        ])
        .final_step("git")
        .build()
        .unwrap();
    let mut metadata = TaskMetadata::new(
        "workflow",
        root.clone(),
        Some(crate::workflows::types::WorkflowInput {
            user_prompt: "change readme".to_owned(),
            target: root.clone(),
            input: None,
            image_attachments: Vec::new(),
        }),
        TaskKind::Workflow,
        1,
    );
    metadata.status = TaskStatus::Completed;
    metadata.set_test_graph(graph.clone());
    let worktree = repo.create_worktree(metadata.id, "implement").unwrap();
    fs::write(worktree.join("README.md"), "recorded artifact message\n").unwrap();
    let patch = GitRepo::diff_binary(&worktree).unwrap();
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    let patch_rel = store.write_patch_artifacts("git", &patch).unwrap().unwrap();
    metadata.steps = graph
        .steps()
        .iter()
        .map(crate::artifacts::StepTaskMetadata::pending)
        .collect();
    metadata.step_mut("git").unwrap().patch = Some(patch_rel);
    let artifact_rel = "artifacts/git/attempt-01/output.json";
    let artifact_path = store.root().join(artifact_rel);
    write_json(
        &artifact_path,
        &json!({
            "subject": "Use recorded workflow message",
            "body": "From recorded artifact"
        }),
    )
    .unwrap();
    metadata.step_mut("git").unwrap().artifact = Some(artifact_rel.to_owned());
    store.replace_metadata(&metadata).unwrap();
    assert!(store.latest_execution("git").is_err());
    enqueue_task_commit(&root, metadata.id, crate::artifacts::FINAL_PATCH_SELECTOR).unwrap();

    QueueStore::new(root.clone()).recover_interrupted().unwrap();
    QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
        .drain()
        .await
        .unwrap();

    let subject = crate::git::run_git_at(&root, ["log", "-1", "--pretty=%s"]).unwrap();
    assert_eq!(subject.trim(), "Use recorded workflow message");
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn queued_git_does_not_continue_unrelated_manual_git_state_without_ai_attempt() {
    let (_temp, root) = temp_git_repo();
    let base_branch = current_branch(&root);
    crate::git::run_git_checked_at(&root, ["checkout", "-b", "clean-side"]).unwrap();
    fs::write(root.join("CLEAN.txt"), "clean side\n").unwrap();
    crate::git::run_git_checked_at(&root, ["add", "CLEAN.txt"]).unwrap();
    crate::git::run_git_checked_at(&root, ["commit", "-m", "clean side"]).unwrap();
    crate::git::run_git_checked_at(&root, ["checkout", base_branch.as_str()]).unwrap();
    let head_before_merge = GitRepo::require(&root).unwrap().head_sha().unwrap();
    crate::git::run_git_checked_at(&root, ["merge", "--no-commit", "--no-ff", "clean-side"])
        .unwrap();
    let repo = GitRepo::require(&root).unwrap();
    assert!(git_state_path_exists(&repo, "MERGE_HEAD").unwrap());

    let args = vec!["status".to_owned(), "--short".to_owned()];
    enqueue_git_command(&root, args.clone(), false).unwrap();

    let report = QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
        .drain()
        .await
        .unwrap();

    assert!(report.blocked.is_none());
    let repo = GitRepo::require(&root).unwrap();
    assert_eq!(repo.head_sha().unwrap(), head_before_merge);
    assert!(git_state_path_exists(&repo, "MERGE_HEAD").unwrap());
    let item = QueueStore::new(root.clone())
        .list_items()
        .unwrap()
        .into_iter()
        .find(|item| matches!(&item.kind, QueueItemKind::GitCommand { args: item_args, .. } if item_args == &args))
        .expect("status queue item");
    assert_eq!(item.status, QueueItemStatus::Succeeded);
    assert!(!item.ai_conflict_recovery_attempted);
}

#[test]
fn queue_phase_rejects_obsolete_names() {
    assert!(serde_json::from_str::<QueuePhase>(r#""checks""#).is_err());
    assert_eq!(serde_json::to_value(QueuePhase::Tests).unwrap(), "tests");
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn task_delivery_rejects_empty_reconstructed_merge_without_ai() {
    let (_temp, root) = temp_git_repo();
    if !crate::test_support::supports_direct_tree_merge(&root) {
        return;
    }
    let (store, metadata) = completed_task_delivery_fixture(&root, "unused\n");
    fs::remove_file(root.join("README.md")).unwrap();
    let deletion = GitRepo::diff_binary(&root).unwrap();
    fs::write(store.final_patch_path(), deletion).unwrap();
    commit_all(&root, "already deleted");
    let repo = GitRepo::require(&root).unwrap();
    let head = repo.head_sha().unwrap();
    enqueue_task_commit(&root, metadata.id, crate::artifacts::FINAL_PATCH_SELECTOR).unwrap();
    let fake = Arc::new(FakeHarnessAdapter::new());
    let mut adapters = HarnessAdapterMap::new();
    adapters.insert(HarnessKind::Codex, fake.clone());
    let report = QueueExecutor::new(root.clone(), adapters)
        .drain()
        .await
        .unwrap();
    let item = report.blocked.unwrap();
    assert_eq!(
        item.error.as_deref(),
        Some("rehearsed patch produced no changes")
    );
    assert!(fake.calls().is_empty());
    let item = QueueStore::new(root.clone()).read_item(item.id).unwrap();
    assert!(item.conflict_resolution.is_none());
    assert_eq!(repo.head_sha().unwrap(), head);
    repo.ensure_clean().unwrap();
}

#[tokio::test]
async fn queue_intent_ambiguity_waits_durably_and_accepts_an_answer() {
    let (_temp, root) = temp_git_repo();
    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "queue_conflict_resolution".to_owned(),
        vec![FakeAction::json(json!({
            "resolved": false,
            "summary": "intent is ambiguous",
            "remaining_paths": ["README.md"],
            "blocker": {
                "kind": "intent_ambiguity",
                "summary": "both versions are plausible",
                "question": "Should README keep the target wording or the task wording?"
            }
        }))],
    )]));
    let mut adapters = HarnessAdapterMap::new();
    adapters.insert(HarnessKind::Codex, fake);
    let executor = QueueExecutor::new(root.clone(), adapters);
    let repo = GitRepo::require(&root).unwrap();
    let mut item = QueueItem::new(
        QueueItemKind::GitCommand {
            args: vec!["status".to_owned()],
            queue_commit: false,
            stage_all: false,
        },
        QueueItemSource::User {
            label: "test ambiguity".to_owned(),
        },
    );
    item.status = QueueItemStatus::Running;
    item.phase = QueuePhase::ResolvingConflicts;
    item.conflict_resolution = Some(QueueConflictResolutionMetadata {
        base_head: Some(repo.head_sha().unwrap()),
        attempt_count: 1,
        pooled_worktree_path: None,
        resolved_patch_path: None,
        failure_reason: None,
        ..Default::default()
    });
    executor.store.write_item(&item).unwrap();
    let context = QueueConflictResolutionContext {
        title: "Resolve README conflict".to_owned(),
        scope: "Only resolve README.md".to_owned(),
        source: "test conflict".to_owned(),
        task_context: None,
        target_head: repo.head_sha().unwrap(),
        conflicts: vec!["README.md".to_owned()],
        git_output: "conflict fixture".to_owned(),
    };

    let error = executor
        .run_queue_conflict_resolution_harness(&mut item, &repo, &root, &root, &context)
        .await
        .unwrap_err();
    assert!(error.to_string().contains("waiting for a user answer"));
    assert_eq!(item.status, QueueItemStatus::WaitingForUser);
    assert_eq!(item.phase, QueuePhase::WaitingForUser);
    assert_eq!(
        item.conflict_resolution
            .as_ref()
            .and_then(|metadata| metadata.pending_question.as_deref()),
        Some("Should README keep the target wording or the task wording?")
    );

    let answered = executor
        .store
        .answer_conflict_question(item.id, "Keep the task wording.")
        .unwrap();
    assert_eq!(answered.status, QueueItemStatus::Pending);
    assert_eq!(
        answered
            .conflict_resolution
            .as_ref()
            .and_then(|metadata| metadata.question_answer.as_deref()),
        Some("Keep the task wording.")
    );
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn task_delivery_blocks_when_original_target_cwd_no_longer_exists() {
    let (_temp, root) = temp_git_repo();
    fs::create_dir_all(root.join("pkg")).unwrap();
    fs::write(root.join("pkg/README.md"), "base\n").unwrap();
    commit_all(&root, "add nested readme");
    let (store, mut metadata) =
        completed_task_delivery_path_fixture(&root, "pkg/README.md", "task side\n");
    metadata.target = root.join("pkg");
    metadata.input = Some(WorkflowInput {
        user_prompt: "nested target removed".to_owned(),
        target: metadata.target.clone(),
        input: None,
        image_attachments: Vec::new(),
    });
    store.replace_metadata(&metadata).unwrap();
    fs::remove_file(root.join("pkg/README.md")).unwrap();
    crate::git::run_git_status_at(&root, ["add", "--", "pkg/README.md"]).unwrap();
    crate::git::run_git_status_at(&root, ["commit", "-m", "remove nested cwd"]).unwrap();
    fs::remove_dir(root.join("pkg")).unwrap();
    assert!(!metadata.target.exists());
    enqueue_task_commit(&root, metadata.id, crate::artifacts::FINAL_PATCH_SELECTOR).unwrap();

    let report = QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
        .drain()
        .await
        .unwrap();

    let blocked = report.blocked.expect("blocked queue item");
    assert_eq!(blocked.status, QueueItemStatus::Blocked);
    assert!(
        blocked
            .error
            .as_deref()
            .is_some_and(|error| error.contains("task launch cwd no longer exists"))
    );
    assert!(GitRepo::require(&root).unwrap().is_clean().unwrap());
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn role_override_constructor_applies_to_queue_commit_message() {
    let (_temp, root) = temp_git_repo();
    fs::write(root.join("README.md"), "changed\n").unwrap();
    enqueue_selected_paths_commit(&root, vec!["README.md".to_owned()]).unwrap();

    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "queue_commit_message".to_owned(),
        vec![FakeAction::json(json!({
            "subject": "Update readme",
            "body": null
        }))],
    )]));
    let mut adapters = HarnessAdapterMap::new();
    adapters.insert(HarnessKind::Antigravity, fake.clone());

    QueueStore::new(root.clone()).recover_interrupted().unwrap();
    QueueExecutor::with_role_overrides(
        root.clone(),
        adapters,
        BTreeMap::from([(
            HarnessRole::Git,
            HarnessProfile {
                opencode_agent: None,
                harness: HarnessKind::Antigravity,
                model: Some("Gemini 4 Neon".to_owned()),
                effort: Some("High".to_owned()),
                codex_service_tier: None,
                codex_sandbox: None,
                approval_policy: None,
            },
        )]),
    )
    .drain()
    .await
    .unwrap();

    let requests = fake.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].harness, HarnessKind::Antigravity);
    // The legacy role override resolves to the current catalog name.
    assert_eq!(requests[0].options.model.as_deref(), Some("Gemini Neon"));
    assert_eq!(requests[0].options.effort.as_deref(), Some("High"));
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn task_pr_payload_uses_configured_repo_branch_head_title_and_body() {
    let (_temp, root) = temp_git_repo();
    configure_local_origin(&root);
    write_default_code_host_config(&root, "target-owner/target-repo", Some("main"));
    let (store, metadata) = completed_task_delivery_fixture(&root, "payload PR\n");
    let api = Arc::new(CapturingGitHubApiForQueue::default());

    let report = run_pr_queue_with_capture(
        &root,
        metadata.id,
        "forgra/task-payload",
        None,
        "Apply payload PR",
        Some("Payload body"),
        api.clone(),
    )
    .await;

    assert!(report.blocked.is_none());
    let payloads = api.payloads();
    assert_eq!(payloads.len(), 1);
    let payload = &payloads[0];
    assert_eq!(payload.repo, repo_slug("target-owner/target-repo"));
    crate::checkout_gate::check_snapshot(&root, &root).unwrap();
    assert_eq!(payload.head, "forgra/task-payload");
    assert_eq!(payload.base, "main");
    assert_eq!(payload.title, "Apply payload PR");
    assert_eq!(
        payload.body,
        format!("Payload body\n\nForgra task: {}", metadata.id)
    );
    let delivered = store.read_metadata().unwrap();
    assert_eq!(delivered.status, TaskStatus::Completed);
    assert!(delivered.pull_request.is_some());
    assert!(
        delivered
            .git_commit
            .as_ref()
            .is_some_and(|commit| commit.branch.as_deref() == Some("forgra/task-payload"))
    );
}

#[test]
fn task_pr_base_branch_precedence_uses_requested_configured_then_repo_default() {
    let mut default_branch_calls = 0;
    for (requested_base, configured_base, expected_base) in [
        (
            Some("requested-base"),
            Some("configured-base"),
            "requested-base",
        ),
        (None, Some("configured-base"), "configured-base"),
        (None, None, "repo-default"),
    ] {
        let selected = select_task_pr_base_branch(
            requested_base.map(str::to_owned),
            configured_base.map(str::to_owned),
            || {
                default_branch_calls += 1;
                Ok("repo-default".to_owned())
            },
        )
        .unwrap();
        assert_eq!(selected, expected_base);
    }
    assert_eq!(default_branch_calls, 1);
}

#[test]
fn task_pr_reuses_branch_without_leaving_it_checked_out_in_pool() {
    let (_temp, root) = temp_utf8_dir();
    let api = ReusingGitHubApiForQueue::default();
    let repo = repo_slug("owner/repo");
    let branch = "forgra/issue-10-run-side".to_owned();
    let first_task_id = Uuid::new_v4();
    let second_task_id = Uuid::new_v4();

    let first = create_or_update_pull_request(
        &root,
        &api,
        UpsertGitHubPullRequest {
            code_host_connector_id: "github-prs".to_owned(),
            task_id: first_task_id,
            repo: repo.clone(),
            branch: branch.clone(),
            base_branch: "main".to_owned(),
            title: "Apply first PR".to_owned(),
            body: "first body".to_owned(),
        },
    )
    .unwrap();
    let second = create_or_update_pull_request(
        &root,
        &api,
        UpsertGitHubPullRequest {
            code_host_connector_id: "github-prs".to_owned(),
            task_id: second_task_id,
            repo: repo.clone(),
            branch: branch.clone(),
            base_branch: "main".to_owned(),
            title: "Apply second PR".to_owned(),
            body: "second body".to_owned(),
        },
    )
    .unwrap();

    assert_eq!(first.number, second.number);
    assert_eq!(api.creates.load(Ordering::SeqCst), 1);
    assert_eq!(api.updates.load(Ordering::SeqCst), 1);
    let pr_state = load_connector_state(&root, "github-prs").unwrap();
    assert_eq!(pr_state.created_pr_links.len(), 2);
    assert_eq!(
        pr_state
            .created_pr_links
            .get(&first_task_id)
            .map(|link| link.branch.as_str()),
        Some(branch.as_str())
    );
    assert_eq!(
        pr_state
            .created_pr_links
            .get(&second_task_id)
            .map(|link| link.branch.as_str()),
        Some(branch.as_str())
    );
}

#[tokio::test]
async fn obsolete_delivery_selector_pauses_queue_before_git() {
    let (_temp, root) = temp_git_repo();
    let store = QueueStore::new(root.clone());
    let task_id = Uuid::new_v4();
    assert!(enqueue_task_commit(&root, task_id, "checks").is_err());
    assert!(store.list_items().unwrap().is_empty());
    let item = QueueItem::new(
        QueueItemKind::TaskDelivery {
            task_id,
            step: "final".into(),
            destination: QueueTaskDeliveryDestination::current_branch_default_push(),
        },
        QueueItemSource::Task { task_id },
    );
    store.write_item(&item).unwrap();
    let path = store.item_path(item.id);
    let mut value: serde_json::Value = read_json(&path).unwrap();
    value["kind"]["step"] = json!("checks");
    write_json(&path, &value).unwrap();
    let bytes = fs::read(&path).unwrap();
    let error = QueueExecutor::new(root, HarnessAdapterMap::new())
        .drain()
        .await
        .unwrap_err();
    assert!(error.to_string().contains("checks"));
    assert_eq!(fs::read(path).unwrap(), bytes);
}
