use super::*;

#[test]
fn enqueue_task_commit_persists_remote_sync_then_apply() {
    let (_temp, root) = temp_git_repo();
    let (_store, metadata) = completed_task_delivery_fixture(&root, "queued delivery\n");
    let task_id = metadata.id;
    enqueue_task_commit(&root, task_id, crate::artifacts::FINAL_PATCH_SELECTOR).unwrap();
    let store = QueueStore::new(root);
    let items = store.list_items().unwrap();
    assert_eq!(items.len(), 2);
    assert!(matches!(items[0].kind, QueueItemKind::RemoteSync { .. }));
    assert!(matches!(items[1].kind, QueueItemKind::TaskDelivery { .. }));
    assert_eq!(
        store.read_logs(items[0].id).unwrap(),
        "queued remote sync\n"
    );
    assert_eq!(
        store.read_logs(items[1].id).unwrap(),
        "queued task delivery\n"
    );
}

#[test]
fn enqueue_task_pr_persists_remote_sync_then_pr_apply_and_dedupes() {
    let (_temp, root) = temp_git_repo();
    let (_store, metadata) = completed_task_delivery_fixture(&root, "queued pr\n");
    let task_id = metadata.id;
    let first = enqueue_task_pr(
        &root,
        task_id,
        crate::artifacts::FINAL_PATCH_SELECTOR,
        Some("forgra/task-test".to_owned()),
        Some("main".to_owned()),
    )
    .unwrap();
    let second = enqueue_task_pr(
        &root,
        task_id,
        crate::artifacts::FINAL_PATCH_SELECTOR,
        Some("forgra/task-test".to_owned()),
        Some("main".to_owned()),
    )
    .unwrap();

    assert_eq!(first, second);
    let items = QueueStore::new(root).list_items().unwrap();
    assert_eq!(items.len(), 2);
    assert!(matches!(items[0].kind, QueueItemKind::RemoteSync { .. }));
    assert!(matches!(items[1].kind, QueueItemKind::TaskDelivery { .. }));
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn issue_delivery_defaults_to_pushing_the_current_branch() {
    use crate::runtime_config::tui_document::read_remote_push_after_task_delivery;

    let (_temp, root) = temp_git_repo();
    let remote = configure_local_origin(&root);
    run_git_checked_at(&root, ["push", "-u", "origin", "HEAD"]).unwrap();
    let branch = current_branch(&root);
    let original = GitRepo::require(&root).unwrap().head_sha().unwrap();
    run_git_checked_at(&root, ["checkout", "-b", "unrelated"]).unwrap();
    run_git_checked_at(&root, ["push", "origin", "unrelated"]).unwrap();
    commit_readme(
        &root,
        "private local change\n",
        "Keep unrelated commit local",
    );
    run_git_checked_at(&root, ["checkout", &branch]).unwrap();
    run_git_checked_at(&root, ["config", "push.default", "matching"]).unwrap();
    fs::write(
        forgra_root(&root).join("tui.json"),
        r#"{"connectors":{"code_hosts":{"github":{"enabled":true,"provider":"github","repo":"owner/repo"}}}}"#,
    )
    .unwrap();
    let (store, mut metadata) = completed_task_delivery_fixture(&root, "issue change\n");
    metadata.tracker_source = Some(TrackerItemSource {
        connector_id: Some("issues".to_owned()),
        provider: TrackerProvider::GitHub,
        remote_id: "1001".to_owned(),
        remote_key: "42".to_owned(),
        url: "https://github.com/owner/repo/issues/42".to_owned(),
        original_labels: Vec::new(),
        labels: Vec::new(),
    });
    store.replace_metadata(&metadata).unwrap();
    let first_item = enqueue_git_command(&root, vec!["status".to_owned()], false).unwrap();
    let enqueue_root = root.clone();
    let api = Arc::new(CapturingGitHubApiForQueue::default());
    let report = QueueExecutor::new(root.clone(), commit_message_adapters("Deliver issue", None))
        .with_before_execute_item(move |item| {
            if item.id == first_item {
                enqueue_task_delivery_from_metadata(
                    &enqueue_root,
                    &metadata,
                    crate::artifacts::FINAL_PATCH_SELECTOR,
                )
                .unwrap();
            }
        })
        .with_github_api(api.clone())
        .with_options(QueueExecutorOptions {
            remote_push_after_task_delivery: read_remote_push_after_task_delivery(&root).unwrap(),
            ..QueueExecutorOptions::default()
        })
        .drain()
        .await
        .unwrap();

    assert!(report.blocked.is_none(), "{report:?}");
    assert!(api.payloads().is_empty());
    let delivered = store.read_metadata().unwrap();
    assert!(delivered.pull_request.is_none());
    assert_eq!(
        run_git_at(&remote, ["rev-parse", "refs/heads/unrelated"])
            .unwrap()
            .trim(),
        original
    );
    let sha = delivered.git_commit.unwrap().sha;
    assert_eq!(current_branch(&root), branch);
    assert_eq!(GitRepo::require(&root).unwrap().head_sha().unwrap(), sha);
    assert_eq!(
        fs::read_to_string(root.join("README.md")).unwrap(),
        "issue change\n"
    );
    assert_eq!(
        run_git_at(&remote, ["rev-parse", &format!("refs/heads/{branch}")])
            .unwrap()
            .trim(),
        sha
    );
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn disabled_remote_push_option_creates_no_push_item() {
    let (_temp, root) = temp_git_repo();
    let (_store, metadata) = completed_task_delivery_fixture(&root, "no push\n");
    enqueue_task_commit(&root, metadata.id, crate::artifacts::FINAL_PATCH_SELECTOR).unwrap();
    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "queue_commit_message".to_owned(),
        vec![FakeAction::json(json!({
            "subject": "Apply without push",
            "body": null
        }))],
    )]));
    let mut adapters = HarnessAdapterMap::new();
    adapters.insert(HarnessKind::Codex, fake);

    QueueExecutor::new(root.clone(), adapters)
        .drain()
        .await
        .unwrap();

    let items = QueueStore::new(root).list_items().unwrap();
    assert!(
        items
            .iter()
            .all(|item| !matches!(item.kind, QueueItemKind::RemotePush { .. }))
    );
}

#[test]
fn task_commit_delivery_push_setting_overrides_global_push_default() {
    let (_temp, root) = temp_git_repo();
    let store = QueueStore::new(root.clone());
    let task_id = Uuid::new_v4();
    let repo = GitRepo::require(&root).unwrap();
    let commit = repo.head_sha().unwrap();

    let explicit_off = QueueItem::new(
        QueueItemKind::TaskDelivery {
            task_id,
            step: crate::artifacts::FINAL_PATCH_SELECTOR.to_owned(),
            destination: QueueTaskDeliveryDestination::CurrentBranch { push: Some(false) },
        },
        QueueItemSource::Task { task_id },
    );
    store.write_item(&explicit_off).unwrap();
    QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
        .with_options(QueueExecutorOptions {
            remote_push_after_task_delivery: true,
            ..QueueExecutorOptions::default()
        })
        .record_delivery_push(&explicit_off, &commit)
        .unwrap();
    assert!(
        store
            .list_items()
            .unwrap()
            .iter()
            .all(|item| !matches!(item.kind, QueueItemKind::RemotePush { .. }))
    );

    store.cancel_item(explicit_off.id).unwrap();
    let mut explicit_on = QueueItem::new(
        QueueItemKind::TaskDelivery {
            task_id,
            step: crate::artifacts::FINAL_PATCH_SELECTOR.to_owned(),
            destination: QueueTaskDeliveryDestination::CurrentBranch { push: Some(true) },
        },
        QueueItemSource::Task { task_id },
    );
    explicit_on.task_delivery_rehearsal = Some(QueueTaskDeliveryRehearsalMetadata {
        target_head_ref: Some("refs/heads/main".to_owned()),
        ..Default::default()
    });
    let explicit_on_id = explicit_on.id;
    store.write_item(&explicit_on).unwrap();
    QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
        .record_delivery_push(&explicit_on, &commit)
        .unwrap();
    let items = store.list_items().unwrap();
    assert!(items.iter().any(|item| {
        matches!(
            item.kind,
            QueueItemKind::RemotePush {
                task_id: item_task_id,
                apply_item_id, ..
            } if item_task_id == task_id && apply_item_id == explicit_on_id
        )
    }));
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn enabled_remote_push_option_inserts_push_after_task_delivery_before_later_work() {
    let (_temp, root) = temp_git_repo();
    let store = QueueStore::new(root.clone());
    let (_, metadata) = completed_task_delivery_fixture(&root, "delivered change\n");
    let task_id = metadata.id;
    let now = OffsetDateTime::now_utc();
    let mut apply = QueueItem::new(
        QueueItemKind::TaskDelivery {
            task_id,
            step: crate::artifacts::FINAL_PATCH_SELECTOR.to_owned(),
            destination: QueueTaskDeliveryDestination::CurrentBranch { push: None },
        },
        QueueItemSource::Task { task_id },
    );
    apply.created_at = now;
    apply.updated_at = now;
    store.write_item(&apply).unwrap();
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
    later.created_at = now + time::Duration::seconds(10);
    later.updated_at = later.created_at;
    store.write_item(&later).unwrap();
    assert!(
        crate::checkout_gate::live_owner_ids(&root, &root)
            .unwrap()
            .contains(&task_id)
    );

    let report = QueueExecutor::new(root.clone(), commit_message_adapters("Deliver task", None))
        .with_options(QueueExecutorOptions {
            remote_push_after_task_delivery: true,
            ..QueueExecutorOptions::default()
        })
        .drain()
        .await
        .unwrap();

    assert_eq!(report.processed, 2);
    assert_eq!(report.blocked.unwrap().phase, QueuePhase::Pushing);
    crate::checkout_gate::check_snapshot(&root, &root).unwrap();
    let items = QueueStore::new(root).list_items().unwrap();
    assert!(matches!(items[0].kind, QueueItemKind::TaskDelivery { .. }));
    assert!(matches!(
        items[1].kind,
        QueueItemKind::RemotePush {
            task_id: item_task_id,
            apply_item_id, ..
        } if item_task_id == task_id && apply_item_id == apply.id
    ));
    assert!(matches!(items[2].kind, QueueItemKind::GitCommand { .. }));
    assert_eq!(items[1].status, QueueItemStatus::Blocked);
    assert_eq!(items[2].status, QueueItemStatus::Pending);
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn remote_push_after_apply_skips_duplicate_active_delivery_item() {
    let (_temp, root) = temp_git_repo();
    let store = QueueStore::new(root.clone());
    let (_, metadata) = completed_task_delivery_fixture(&root, "deliver once\n");
    configure_local_origin(&root);
    let task_id = metadata.id;
    let now = OffsetDateTime::now_utc();
    let mut first = QueueItem::new(
        QueueItemKind::TaskDelivery {
            task_id,
            step: crate::artifacts::FINAL_PATCH_SELECTOR.to_owned(),
            destination: QueueTaskDeliveryDestination::CurrentBranch { push: None },
        },
        QueueItemSource::Task { task_id },
    );
    first.created_at = now;
    first.updated_at = now;
    let first_id = first.id;
    store.write_item(&first).unwrap();

    let mut duplicate = QueueItem::new(
        QueueItemKind::TaskDelivery {
            task_id,
            step: crate::artifacts::FINAL_PATCH_SELECTOR.to_owned(),
            destination: QueueTaskDeliveryDestination::CurrentBranch { push: None },
        },
        QueueItemSource::Task { task_id },
    );
    duplicate.created_at = now + time::Duration::seconds(1);
    duplicate.updated_at = duplicate.created_at;
    let duplicate_id = duplicate.id;
    store.write_item(&duplicate).unwrap();

    let report = QueueExecutor::new(root, commit_message_adapters("Deliver task", None))
        .with_options(QueueExecutorOptions {
            remote_push_after_task_delivery: true,
            ..QueueExecutorOptions::default()
        })
        .drain()
        .await
        .unwrap();

    assert!(report.blocked.is_none(), "{report:?}");
    assert_eq!(report.processed, 3);
    let pushes = store
        .list_items()
        .unwrap()
        .into_iter()
        .filter_map(|item| match item.kind {
            QueueItemKind::RemotePush { apply_item_id, .. } => Some(apply_item_id),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(pushes, vec![first_id]);
    assert!(!pushes.contains(&duplicate_id));
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn remote_push_after_apply_pushes_to_configured_upstream() {
    let (_temp, root) = temp_git_repo();
    let (_remote_temp, remote_root) = temp_utf8_dir();
    run_git_checked_at(&remote_root, ["init", "--bare"]).unwrap();
    run_git_checked_at(&root, ["remote", "add", "origin", remote_root.as_str()]).unwrap();
    run_git_checked_at(
        &root,
        ["push", "-u", "origin", "HEAD:refs/heads/integration"],
    )
    .unwrap();
    run_git_checked_at(&root, ["config", "push.default", "upstream"]).unwrap();
    fs::write(root.join("README.md"), "pushed change\n").unwrap();
    commit_all(&root, "Apply and push");
    let repo = GitRepo::require(&root).unwrap();
    let mut metadata = TaskMetadata::new("workflow", root.clone(), None, TaskKind::Workflow, 1);
    metadata.status = TaskStatus::Completed;
    metadata.git_commit = Some(TaskGitCommit {
        sha: repo.head_sha().unwrap(),
        subject: Some("Apply and push".to_owned()),
        branch: None,
        committed_at: OffsetDateTime::now_utc(),
    });
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    let queue_store = QueueStore::new(root.clone());
    let push = QueueItem::new(
        QueueItemKind::RemotePush {
            task_id: metadata.id,
            apply_item_id: Uuid::new_v4(),
            target: RemotePushTarget::from_delivery(
                run_git_at(&root, ["symbolic-ref", "HEAD"]).unwrap().trim(),
                &repo.head_sha().unwrap(),
            ),
        },
        QueueItemSource::System {
            reason: "test".to_owned(),
        },
    );
    let push_id = push.id;
    queue_store.write_item(&push).unwrap();

    let report = QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
        .drain()
        .await
        .unwrap();

    assert_eq!(report.processed, 1);
    assert!(report.blocked.is_none());
    assert_eq!(store.read_metadata().unwrap().status, TaskStatus::Completed);
    let head = crate::git::run_git_at(&root, ["rev-parse", "HEAD"]).unwrap();
    let upstream = crate::git::run_git_at(&root, ["rev-parse", "@{upstream}"]).unwrap();
    assert_eq!(head.trim(), upstream.trim());
    let push = queue_store.read_item(push_id).unwrap();
    let QueueItemKind::RemotePush { target, .. } = &push.kind else {
        panic!("expected a pinned push target");
    };
    assert_eq!(target.commit, head.trim());
    assert_eq!(
        target.branch,
        PushBranch::Resolved(RemoteBranch {
            remote: "origin".to_owned(),
            branch_ref: "refs/heads/integration".to_owned(),
        })
    );
    assert_eq!(
        run_git_at(
            &remote_root,
            ["for-each-ref", "--format=%(refname)", "refs/heads/"]
        )
        .unwrap()
        .trim(),
        "refs/heads/integration"
    );
    assert_eq!(push.status, QueueItemStatus::Succeeded);
    assert_eq!(push.phase, QueuePhase::Completed);
}

#[test]
fn remote_push_uses_the_delivery_branch_refspec() {
    let (_temp, root) = temp_git_repo();
    configure_local_origin(&root);
    let branch = current_branch(&root);
    run_git_checked_at(
        &root,
        [
            "config",
            "remote.origin.push",
            "refs/heads/*:refs/heads/published/*",
        ],
    )
    .unwrap();
    run_git_checked_at(&root, ["checkout", "-b", "other"]).unwrap();
    let resolved = RemoteBranch::for_delivery(
        &GitRepo::require(&root).unwrap(),
        &format!("refs/heads/{branch}"),
    )
    .unwrap();
    assert_eq!(resolved.remote, "origin");
    assert_eq!(
        resolved.branch_ref,
        format!("refs/heads/published/{branch}")
    );
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[test]
fn remote_push_blocks_parent_with_unpublished_submodule_commit() {
    let (_temp, root) = temp_git_repo();
    let remote = configure_local_origin(&root);
    let (_sub_temp, submodule_origin) = temp_git_repo();
    run_git_checked_at(
        &root,
        [
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            submodule_origin.as_str(),
            "dependency",
        ],
    )
    .unwrap();
    commit_all(&root, "Add dependency");
    run_git_checked_at(&root, ["push", "-u", "origin", "HEAD"]).unwrap();
    let branch = current_branch(&root);
    let branch_ref = format!("refs/heads/{branch}");
    let repo = GitRepo::require(&root).unwrap();
    let original = repo.head_sha().unwrap();
    let submodule = root.join("dependency");
    run_git_checked_at(
        &submodule,
        [
            "-c",
            "user.name=Test User",
            "-c",
            "user.email=test@example.com",
            "commit",
            "--allow-empty",
            "-m",
            "Unpublished dependency",
        ],
    )
    .unwrap();
    commit_all(&root, "Update dependency");
    run_git_checked_at(&root, ["config", "push.recurseSubmodules", "check"]).unwrap();
    let commit = TaskGitCommit {
        sha: repo.head_sha().unwrap(),
        subject: None,
        branch: None,
        committed_at: OffsetDateTime::now_utc(),
    };
    let target = RemotePushTarget {
        commit: commit.sha.clone(),
        branch: PushBranch::Resolved(RemoteBranch::for_delivery(&repo, &branch_ref).unwrap()),
    };
    let output = target.push(&repo, &commit).unwrap();
    assert!(!output.success, "{output:?}");
    assert_eq!(
        run_git_at(&remote, ["rev-parse", &branch_ref])
            .unwrap()
            .trim(),
        original
    );
    run_git_checked_at(&submodule, ["push", "origin", "HEAD:refs/heads/published"]).unwrap();
    let output = target.push(&repo, &commit).unwrap();
    assert!(output.success, "{output:?}");
    assert_eq!(
        run_git_at(&remote, ["rev-parse", &branch_ref])
            .unwrap()
            .trim(),
        commit.sha
    );
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn task_branch_delivery_pushes_branch_when_enabled() {
    let (_temp, root) = temp_git_repo();
    let target_head = GitRepo::require(&root).unwrap().head_sha().unwrap();
    let target_branch = current_branch(&root);
    let (_remote_temp, remote_root) = temp_utf8_dir();
    run_git_checked_at(&remote_root, ["init", "--bare"]).unwrap();
    run_git_checked_at(&root, ["remote", "add", "origin", remote_root.as_str()]).unwrap();
    let (store, metadata) = completed_task_delivery_fixture(&root, "pushed task branch\n");
    enqueue_task_commit_with_delivery(
        &root,
        metadata.id,
        crate::artifacts::FINAL_PATCH_SELECTOR,
        Some(TaskDeliveryOptions::task_branch(true)),
    )
    .unwrap();
    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "queue_commit_message".to_owned(),
        vec![FakeAction::json(json!({
            "subject": "Push task branch",
            "body": null
        }))],
    )]));
    let mut adapters = HarnessAdapterMap::new();
    adapters.insert(HarnessKind::Codex, fake);

    let report = QueueExecutor::new(root.clone(), adapters)
        .drain()
        .await
        .unwrap();

    assert_eq!(report.processed, 2);
    assert!(report.blocked.is_none());
    let delivered = store.read_metadata().unwrap();
    assert_eq!(delivered.status, TaskStatus::Completed);
    assert!(!crate::checkout_gate::owns(&root, &delivered).unwrap());
    let commit = delivered.git_commit.as_ref().expect("task branch commit");
    let branch = commit.branch.as_ref().expect("task branch name");
    assert_eq!(
        crate::git::run_git_at(&remote_root, ["rev-parse", &format!("refs/heads/{branch}")])
            .unwrap()
            .trim(),
        commit.sha
    );
    assert_eq!(
        GitRepo::require(&root).unwrap().head_sha().unwrap(),
        target_head
    );
    assert_eq!(current_branch(&root), target_branch);
    assert_eq!(
        fs::read_to_string(root.join("README.md")).unwrap(),
        "initial\n"
    );
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn invalid_push_remote_can_be_repaired_after_delivery_on_another_checkout() {
    let (_temp, root) = temp_git_repo();
    let remote = configure_local_origin(&root);
    run_git_checked_at(
        &root,
        ["push", "-u", "origin", "HEAD:refs/heads/integration"],
    )
    .unwrap();
    run_git_checked_at(&root, ["config", "push.default", "upstream"]).unwrap();
    run_git_checked_at(&root, ["config", "remote.pushDefault", "missing"]).unwrap();
    let (tasks, metadata) = completed_task_delivery_fixture(&root, "deliver locally\n");
    let apply_id = enqueue_task_commit_with_delivery(
        &root,
        metadata.id,
        crate::artifacts::FINAL_PATCH_SELECTOR,
        Some(TaskDeliveryOptions::current_branch(true)),
    )
    .unwrap();
    let queue = QueueStore::new(root.clone());
    let report = QueueExecutor::new(
        root.clone(),
        commit_message_adapters("Deliver locally", None),
    )
    .drain()
    .await
    .unwrap();
    let blocked = report.blocked.expect("publication must block");
    assert_eq!(blocked.phase, QueuePhase::Pushing);
    assert_eq!(blocked.status, QueueItemStatus::Blocked);
    assert_eq!(
        queue.read_item(apply_id).unwrap().status,
        QueueItemStatus::Succeeded
    );
    let delivered = tasks.read_metadata().unwrap();
    assert_eq!(delivered.status, TaskStatus::Completed);
    let commit = delivered.git_commit.unwrap().sha;

    run_git_checked_at(&root, ["checkout", "-b", "other-branch"]).unwrap();
    run_git_checked_at(&root, ["config", "--unset", "remote.pushDefault"]).unwrap();
    queue.retry_item(blocked.id).unwrap();
    let retry = QueueExecutor::new(root, HarnessAdapterMap::new())
        .drain()
        .await
        .unwrap();
    assert!(retry.blocked.is_none(), "{retry:?}");
    assert_eq!(retry.processed, 1);
    assert_eq!(
        run_git_at(
            &remote,
            [
                "for-each-ref",
                "--format=%(refname) %(objectname)",
                "refs/heads/"
            ]
        )
        .unwrap()
        .trim(),
        format!("refs/heads/integration {commit}")
    );
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn remote_push_failure_blocks_and_retry_reruns_only_push() {
    let (_temp, root) = temp_git_repo();
    let branch = current_branch(&root);
    let (task_store, metadata) = completed_task_delivery_fixture(&root, "delivered change\n");
    enqueue_task_commit_with_delivery(
        &root,
        metadata.id,
        crate::artifacts::FINAL_PATCH_SELECTOR,
        Some(TaskDeliveryOptions::current_branch(true)),
    )
    .unwrap();
    let store = QueueStore::new(root.clone());
    let first_report =
        QueueExecutor::new(root.clone(), commit_message_adapters("Deliver task", None))
            .drain()
            .await
            .unwrap();
    let delivered = task_store.read_metadata().unwrap().git_commit.unwrap().sha;
    let blocked = first_report.blocked.expect("blocked push");
    let push_id = blocked.id;
    assert_eq!(blocked.status, QueueItemStatus::Blocked);
    assert_eq!(blocked.phase, QueuePhase::Pushing);
    let first_logs = store.read_logs(push_id).unwrap();
    assert!(first_logs.contains("phase: Pushing"));
    assert!(!first_logs.contains("ApplyingPatch"));

    let (_remote_temp, remote_root) = temp_utf8_dir();
    run_git_checked_at(&remote_root, ["init", "--bare"]).unwrap();
    run_git_checked_at(&root, ["remote", "add", "origin", remote_root.as_str()]).unwrap();
    commit_readme(&root, "later local change\n", "Keep local");
    run_git_checked_at(&root, ["checkout", "-b", "other-branch"]).unwrap();
    run_git_checked_at(&root, ["config", "remote.pushDefault", "other-remote"]).unwrap();
    let mut retry = task_store.read_metadata().unwrap();
    crate::task_runner::archive_previous_delivery(&task_store, &mut retry).unwrap();
    task_store
        .set_task_status(&mut retry, TaskStatus::Running)
        .unwrap();
    store.retry_item(push_id).unwrap();

    let retry_report = QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
        .drain()
        .await
        .unwrap();

    assert_eq!(retry_report.processed, 1);
    assert!(retry_report.blocked.is_none());
    assert_eq!(
        run_git_at(&remote_root, ["rev-parse", &format!("refs/heads/{branch}")])
            .unwrap()
            .trim(),
        delivered
    );
    assert_eq!(
        run_git_at(
            &remote_root,
            ["for-each-ref", "--format=%(refname)", "refs/heads/"]
        )
        .unwrap()
        .trim(),
        format!("refs/heads/{branch}")
    );
    let final_item = store.read_item(push_id).unwrap();
    assert_eq!(final_item.status, QueueItemStatus::Succeeded);
    assert_eq!(
        store
            .read_logs(push_id)
            .unwrap()
            .matches("phase: Pushing")
            .count(),
        2
    );
}

#[tokio::test]
async fn remote_push_skips_with_warning_when_run_is_not_applied() {
    let (_temp, root) = temp_git_repo();
    let mut metadata = TaskMetadata::new("workflow", root.clone(), None, TaskKind::Workflow, 1);
    metadata.status = TaskStatus::Completed;
    ArtifactStore::create(&root, &metadata).unwrap();
    let store = QueueStore::new(root.clone());
    let push = QueueItem::new(
        QueueItemKind::RemotePush {
            task_id: metadata.id,
            apply_item_id: Uuid::new_v4(),
            target: RemotePushTarget::from_delivery("refs/heads/main", &"a".repeat(40)),
        },
        QueueItemSource::System {
            reason: "test".to_owned(),
        },
    );
    let push_id = push.id;
    store.write_item(&push).unwrap();

    let report = QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
        .drain()
        .await
        .unwrap();

    assert_eq!(report.processed, 1);
    assert!(report.blocked.is_none());
    let item = store.read_item(push_id).unwrap();
    assert_eq!(item.status, QueueItemStatus::Succeeded);
    assert!(item.warnings.iter().any(|warning| {
        warning.contains("remote push skipped") && warning.contains("Completed")
    }));
    assert!(
        store
            .read_logs(push_id)
            .unwrap()
            .contains("remote push skipped")
    );
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn remote_push_option_ignores_manual_git_and_selected_path_commits() {
    let (_temp, root) = temp_git_repo();
    fs::write(root.join("README.md"), "selected path change\n").unwrap();
    enqueue_git_command(&root, vec!["status".to_owned()], false).unwrap();
    enqueue_selected_paths_commit(&root, vec!["README.md".to_owned()]).unwrap();
    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "queue_commit_message".to_owned(),
        vec![FakeAction::json(json!({
            "subject": "Commit selected path",
            "body": null
        }))],
    )]));
    let mut adapters = HarnessAdapterMap::new();
    adapters.insert(HarnessKind::Codex, fake);

    let report = QueueExecutor::new(root.clone(), adapters)
        .with_options(QueueExecutorOptions {
            remote_push_after_task_delivery: true,
            ..QueueExecutorOptions::default()
        })
        .drain()
        .await
        .unwrap();

    assert_eq!(report.processed, 3);
    assert!(report.blocked.is_none());
    let items = QueueStore::new(root).list_items().unwrap();
    assert!(
        items
            .iter()
            .all(|item| !matches!(item.kind, QueueItemKind::RemotePush { .. }))
    );
}

#[test]
fn task_pr_blocks_when_origin_push_github_repo_differs_from_pr_repo() {
    let (_temp, root) = temp_git_repo();
    configure_local_origin(&root);
    crate::git::run_git_checked_at(
        &root,
        [
            "remote",
            "set-url",
            "--push",
            "origin",
            "https://github.com/origin-owner/origin-repo.git",
        ],
    )
    .unwrap();
    let executor = QueueExecutor::new(root.clone(), HarnessAdapterMap::new());
    let repo = GitRepo::require(&root).unwrap();
    let task_id = Uuid::new_v4();
    let mut item = QueueItem::new(
        QueueItemKind::TaskDelivery {
            task_id,
            step: crate::artifacts::FINAL_PATCH_SELECTOR.to_owned(),
            destination: QueueTaskDeliveryDestination::PullRequest {
                branch: Some("forgra/mismatch".to_owned()),
                base_branch: None,
            },
        },
        QueueItemSource::Task { task_id },
    );

    let error = executor
        .validate_pr_origin_push_repo(&mut item, &repo, &repo_slug("target-owner/target-repo"))
        .unwrap_err();
    let error = format!("{error:#}");
    assert!(error.contains("target-owner/target-repo"));
    assert!(error.contains("origin-owner/origin-repo"));
    assert_eq!(item.status, QueueItemStatus::Blocked);
    assert!(
        item.error
            .as_deref()
            .is_some_and(|error| error.contains("origin-owner/origin-repo"))
    );
    assert_eq!(
        fs::read_to_string(root.join("README.md")).unwrap(),
        "initial\n"
    );
    assert!(GitRepo::require(&root).unwrap().is_clean().unwrap());
}

#[test]
fn task_pr_body_only_closes_github_issue_from_same_target_repo() {
    let task_id = Uuid::parse_str("aaaaaaaa-aaaa-4aaa-aaaa-aaaaaaaaaaaa").unwrap();
    let target_repo = repo_slug("target-owner/target-repo");
    let github_source = GitHubTaskSource {
        repo: target_repo.clone(),
        issue_id: 1001,
        issue_number: 42,
        issue_url: "https://github.com/target-owner/target-repo/issues/42".to_owned(),
        original_labels: Vec::new(),
        labels: Vec::new(),
    };
    let github_tracker = TrackerItemSource::from_github_task_source(
        Some(crate::connectors::DEFAULT_GITHUB_CONNECTOR_ID.to_owned()),
        &github_source,
    );
    let same_repo_closing =
        github_closing_issue_for_pr(Some(&github_tracker), Some(&github_source), &target_repo);
    let same_repo_body = tracker_pr_body_with_github_closing_issue(
        task_id,
        Some("Commit details"),
        Some(&github_tracker),
        same_repo_closing.as_deref(),
    );
    assert_eq!(
        same_repo_body,
        format!(
            "Commit details\n\nForgra task: {task_id}\n\nTracker: https://github.com/target-owner/target-repo/issues/42\n\nCloses #42"
        )
    );

    let other_github_source = GitHubTaskSource {
        repo: repo_slug("other-owner/other-repo"),
        issue_id: 1002,
        issue_number: 43,
        issue_url: "https://github.com/other-owner/other-repo/issues/43".to_owned(),
        original_labels: Vec::new(),
        labels: Vec::new(),
    };
    let other_github_tracker = TrackerItemSource::from_github_task_source(
        Some(crate::connectors::DEFAULT_GITHUB_CONNECTOR_ID.to_owned()),
        &other_github_source,
    );
    let different_repo_closing = github_closing_issue_for_pr(
        Some(&other_github_tracker),
        Some(&other_github_source),
        &target_repo,
    );
    let different_repo_body = tracker_pr_body_with_github_closing_issue(
        task_id,
        Some("Commit details"),
        Some(&other_github_tracker),
        different_repo_closing.as_deref(),
    );
    assert_eq!(
        different_repo_body,
        format!(
            "Commit details\n\nForgra task: {task_id}\n\nTracker: https://github.com/other-owner/other-repo/issues/43"
        )
    );

    let linear_tracker = TrackerItemSource {
        connector_id: Some("linear-main".to_owned()),
        provider: TrackerProvider::Linear,
        remote_id: "lin-1".to_owned(),
        remote_key: "ENG-42".to_owned(),
        url: "https://linear.app/acme/issue/ENG-42/fix".to_owned(),
        original_labels: Vec::new(),
        labels: Vec::new(),
    };
    let linear_body = tracker_pr_body_with_github_closing_issue(
        task_id,
        Some("Commit details"),
        Some(&linear_tracker),
        None,
    );
    assert_eq!(
        linear_body,
        format!(
            "Commit details\n\nForgra task: {task_id}\n\nTracker: https://linear.app/acme/issue/ENG-42/fix"
        )
    );

    let jira_tracker = TrackerItemSource {
        connector_id: Some("jira-main".to_owned()),
        provider: TrackerProvider::Jira,
        remote_id: "10001".to_owned(),
        remote_key: "FGR-7".to_owned(),
        url: "https://example.atlassian.net/browse/FGR-7".to_owned(),
        original_labels: Vec::new(),
        labels: Vec::new(),
    };
    let jira_body = tracker_pr_body_with_github_closing_issue(
        task_id,
        Some("Commit details"),
        Some(&jira_tracker),
        None,
    );
    assert_eq!(
        jira_body,
        format!(
            "Commit details\n\nForgra task: {task_id}\n\nTracker: https://example.atlassian.net/browse/FGR-7"
        )
    );
}

#[test]
fn task_pr_blocks_on_push_failure_without_touching_target() {
    let (_temp, root) = temp_git_repo();
    let repo = GitRepo::require(&root).unwrap();
    let task_id = Uuid::new_v4();
    let queue_store = QueueStore::new(root.clone());
    let mut item = QueueItem::new(
        QueueItemKind::TaskDelivery {
            task_id,
            step: crate::artifacts::FINAL_PATCH_SELECTOR.to_owned(),
            destination: QueueTaskDeliveryDestination::PullRequest {
                branch: Some("forgra/issue-10-run-side".to_owned()),
                base_branch: Some("main".to_owned()),
            },
        },
        QueueItemSource::Task { task_id },
    );
    let rehearsal_worktree = repo
        .acquire_pooled_worktree(task_id, &queue_resolver_pool_step_id(item.id))
        .unwrap();
    item.status = QueueItemStatus::Blocked;
    item.error = Some("git push failed: missing remote".to_owned());
    item.task_delivery_rehearsal = Some(QueueTaskDeliveryRehearsalMetadata {
        base_head: Some(repo.head_sha().unwrap()),
        attempt_count: 1,
        pooled_worktree_path: Some(rehearsal_worktree.clone()),
        rehearsed_patch_path: None,
        failure_reason: None,
        target_head_ref: None,
        target_replay_started: false,
    });
    queue_store.write_item(&item).unwrap();
    assert_pool_slot_leased_to(
        &rehearsal_worktree,
        task_id,
        &queue_resolver_pool_step_id(item.id),
    );

    let cancelled = queue_store.cancel_item(item.id).unwrap();
    assert_eq!(cancelled.status, QueueItemStatus::Cancelled);
    assert!(cancelled.task_delivery_rehearsal.is_some());
    assert_pool_slot_idle(&rehearsal_worktree);
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn task_pr_push_failure_redacts_live_blocker_and_persisted_artifacts() {
    let (_temp, root) = temp_git_repo();
    let remote = configure_local_origin(&root);
    write_default_code_host_config(&root, "owner/repo", Some("main"));
    let token = "ghp_abcdefghijklmnopqrstuvwxyz1234567890";
    let secret_url = "https://user:password@example.com/private.git";
    write_failing_pre_receive_hook(&remote, token, secret_url);
    let (_store, metadata) = completed_task_delivery_fixture(&root, "redacted PR\n");
    enqueue_task_pr(
        &root,
        metadata.id,
        crate::artifacts::FINAL_PATCH_SELECTOR,
        Some("forgra/redacted-pr".to_owned()),
        Some("main".to_owned()),
    )
    .unwrap();

    let report = QueueExecutor::new(
        root.clone(),
        commit_message_adapters("Apply redacted PR", None),
    )
    .with_github_api(Arc::new(FakeGitHubApiForQueue))
    .drain()
    .await
    .unwrap();

    let blocked = report.blocked.expect("blocked PR item");
    assert_eq!(blocked.status, QueueItemStatus::Blocked);
    let error = blocked.error.as_deref().expect("blocked error");
    assert!(error.contains("git push failed"));
    assert!(error.contains("Authorization: Bearer [REDACTED]"));
    assert!(error.contains("https://[REDACTED]@example.com/private.git"));
    assert!(!error.contains(token));
    assert!(!error.contains("user:password"));
    assert_eq!(
        fs::read_to_string(root.join("README.md")).unwrap(),
        "initial\n"
    );
    assert!(GitRepo::require(&root).unwrap().is_clean().unwrap());

    let queue_store = QueueStore::new(root.clone());
    let blocked_item = queue_store.read_item(blocked.id).unwrap();
    let rehearsal_worktree = blocked_item
        .task_delivery_rehearsal
        .as_ref()
        .and_then(|rehearsal| rehearsal.pooled_worktree_path.as_ref())
        .expect("blocked PR rehearsal worktree")
        .clone();
    assert_pool_slot_leased_to(
        &rehearsal_worktree,
        metadata.id,
        &queue_resolver_pool_step_id(blocked.id),
    );
    let cancelled = queue_store.cancel_item(blocked.id).unwrap();
    assert_eq!(cancelled.status, QueueItemStatus::Cancelled);
    assert!(cancelled.task_delivery_rehearsal.is_some());
    assert_pool_slot_idle(&rehearsal_worktree);

    let item_json = fs::read_to_string(queue_store.item_path(blocked.id)).unwrap();
    assert!(item_json.contains("Authorization: Bearer [REDACTED]"));
    assert!(item_json.contains("https://[REDACTED]@example.com/private.git"));
    assert!(!item_json.contains(token));
    assert!(!item_json.contains("user:password"));

    let logs = queue_store.read_logs(blocked.id).unwrap();
    assert!(logs.contains("Authorization: Bearer [REDACTED]"));
    assert!(logs.contains("https://[REDACTED]@example.com/private.git"));
    assert!(!logs.contains(token));
    assert!(!logs.contains("user:password"));
}
