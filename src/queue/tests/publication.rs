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
        label_colors: Default::default(),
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
        label_colors: Default::default(),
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
        label_colors: Default::default(),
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
        label_colors: Default::default(),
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

fn save_github_tracker_config_for_push(root: &Utf8Path, connector_id: &str, enabled: bool) {
    let mut config = crate::connectors::ConnectorConfig::default();
    config.trackers.insert(
        connector_id.to_owned(),
        crate::connectors::TrackerConnectorConfig {
            enabled,
            provider: TrackerProvider::GitHub,
            sync_interval_minutes: 15,
            default_workflow_id: "ask".to_owned(),
            auto_start_label: None,
            repo: Some(repo_slug("owner/repo")),
            team: None,
            team_id: None,
            default_issue_create_labels: Vec::new(),
            default_create_labels: Vec::new(),
            site_url: None,
            project_key: None,
            sync_jql: None,
            issue_type: None,
            create_fields: std::collections::BTreeMap::new(),
        },
    );
    crate::connectors::save_connector_config(root, &config).unwrap();
}

fn link_github_issue_for_direct_push(metadata: &mut TaskMetadata) {
    let github = GitHubTaskSource {
        repo: repo_slug("owner/repo"),
        issue_id: 1001,
        issue_number: 42,
        issue_url: "https://github.com/owner/repo/issues/42".to_owned(),
        original_labels: Vec::new(),
        labels: Vec::new(),
        label_colors: Default::default(),
    };
    metadata.tracker_source = Some(TrackerItemSource::from_github_task_source(
        Some("github".to_owned()),
        &github,
    ));
    metadata.github_source = Some(github);
}

fn direct_push_setup(root: &Utf8Path) -> (ArtifactStore, TaskMetadata, String, String) {
    configure_local_origin(root);
    let branch = current_branch(root);
    let (store, mut metadata) = completed_task_delivery_fixture(root, "delivered\n");
    let sha = GitRepo::require(root).unwrap().head_sha().unwrap();
    metadata.git_commit = Some(TaskGitCommit {
        sha: sha.clone(),
        subject: Some("delivered".to_owned()),
        branch: None,
        committed_at: OffsetDateTime::now_utc(),
    });
    metadata.pull_request = None;
    link_github_issue_for_direct_push(&mut metadata);
    store.replace_metadata(&metadata).unwrap();
    save_github_tracker_config_for_push(root, "github", true);
    (store, metadata, sha, branch)
}

fn enqueue_remote_push_for_test(root: &Utf8Path, task_id: Uuid, sha: &str, branch: &str) -> Uuid {
    let item = QueueItem::new(
        QueueItemKind::RemotePush {
            task_id,
            apply_item_id: Uuid::new_v4(),
            target: RemotePushTarget {
                commit: sha.to_owned(),
                branch: PushBranch::Resolved(RemoteBranch {
                    remote: "origin".to_owned(),
                    branch_ref: format!("refs/heads/{branch}"),
                }),
            },
        },
        QueueItemSource::System {
            reason: "test direct push".to_owned(),
        },
    );
    let item_id = item.id;
    QueueStore::new(root.to_path_buf())
        .write_item(&item)
        .unwrap();
    item_id
}

fn direct_push_executor(root: &Utf8Path, api: Arc<ReusingGitHubApiForQueue>) -> QueueExecutor {
    QueueExecutor::new(root.to_path_buf(), HarnessAdapterMap::new()).with_github_api(api)
}

#[tokio::test]
async fn current_branch_remote_push_closes_github_issue_and_cleans_backlog() {
    let (_temp, root) = temp_git_repo();
    let (store, metadata, sha, branch) = direct_push_setup(&root);
    let task_id = metadata.id;
    // A lingering pending Backlog copy for the same issue.
    let backlog_id = Uuid::new_v4();
    let created_at = OffsetDateTime::now_utc();
    crate::connectors::seed_backlog(
        &root,
        vec![crate::connectors::ConnectorBacklogItem {
            id: backlog_id,
            created_at,
            title: "Issue 42".to_owned(),
            prompt: "prompt".to_owned(),
            workflow_id: "ask".to_owned(),
            depends_on: Vec::new(),
            image_attachments: Vec::new(),
            labels: Vec::new(),
            source: metadata.tracker_source.clone(),
            github: Some(crate::github::GitHubBacklogSource {
                repo: repo_slug("owner/repo"),
                issue_id: 1001,
                issue_number: 42,
                issue_url: "https://github.com/owner/repo/issues/42".to_owned(),
                original_labels: Vec::new(),
                synced_at: created_at,
            }),
        }],
    )
    .unwrap();
    let api = Arc::new(ReusingGitHubApiForQueue::default());
    let item_id = enqueue_remote_push_for_test(&root, task_id, &sha, &branch);
    let executor = direct_push_executor(&root, api.clone());

    let report = executor.drain().await.unwrap();

    assert!(report.blocked.is_none(), "{report:?}");
    assert!(report.warnings.is_empty(), "{report:?}");
    let closed = api.closed_issues.lock().unwrap().clone();
    assert_eq!(closed, vec![(repo_slug("owner/repo"), 42)]);
    let comments = api.issue_comments.lock().unwrap().clone();
    assert_eq!(comments.len(), 1);
    assert!(comments[0].2.contains(&sha), "{}", comments[0].2);
    assert!(comments[0].2.contains(&branch), "{}", comments[0].2);
    assert!(
        comments[0].2.contains(&task_id.to_string()),
        "{}",
        comments[0].2
    );
    let item = executor.store.read_item(item_id).unwrap();
    assert_eq!(item.status, QueueItemStatus::Succeeded);
    let updated = store.read_metadata().unwrap();
    let closure = updated.github_issue_closure.expect("closure recorded");
    assert_eq!(closure.issue_number, 42);
    assert_eq!(closure.issue_id, Some(1001));
    assert_eq!(closure.commit_sha, sha);
    assert_eq!(closure.branch, branch);
    assert!(closure.comment_url.is_some(), "{closure:?}");
    let state = load_connector_state(&root, "github").unwrap();
    let link = state.closed_issue_links.get(&task_id).expect("closed link");
    assert_eq!(link.issue_number, 42);
    assert_eq!(link.comment_url, closure.comment_url);
    assert!(
        !crate::artifacts::task_root(&root, backlog_id)
            .try_exists()
            .unwrap()
    );
    let logs = executor.store.read_logs(item_id).unwrap();
    assert!(logs.contains("closed GitHub issue owner/repo#42"), "{logs}");
}

#[tokio::test]
async fn current_branch_remote_push_works_on_non_default_branch() {
    let (_temp, root) = temp_git_repo();
    crate::git::run_git_checked_at(&root, ["checkout", "-b", "feature/direct-push"]).unwrap();
    let (store, metadata, sha, branch) = direct_push_setup(&root);
    assert_eq!(branch, "feature/direct-push");
    let api = Arc::new(ReusingGitHubApiForQueue::default());
    enqueue_remote_push_for_test(&root, metadata.id, &sha, &branch);
    let executor = direct_push_executor(&root, api.clone());

    let report = executor.drain().await.unwrap();

    assert!(report.blocked.is_none(), "{report:?}");
    assert_eq!(api.closed_issues.lock().unwrap().len(), 1);
    let comments = api.issue_comments.lock().unwrap().clone();
    assert!(
        comments[0].2.contains("feature/direct-push"),
        "{}",
        comments[0].2
    );
    let updated = store.read_metadata().unwrap();
    assert_eq!(
        updated.github_issue_closure.unwrap().branch,
        "feature/direct-push"
    );
}

#[tokio::test]
async fn legacy_tracker_only_remote_push_closes_github_issue() {
    let (_temp, root) = temp_git_repo();
    let (store, mut metadata, sha, branch) = direct_push_setup(&root);
    metadata.github_source = None;
    store.replace_metadata(&metadata).unwrap();
    let api = Arc::new(ReusingGitHubApiForQueue::default());
    enqueue_remote_push_for_test(&root, metadata.id, &sha, &branch);
    let executor = direct_push_executor(&root, api.clone());

    let report = executor.drain().await.unwrap();

    assert!(report.blocked.is_none(), "{report:?}");
    assert_eq!(
        api.closed_issues.lock().unwrap().clone(),
        vec![(repo_slug("owner/repo"), 42)]
    );
    assert!(
        store
            .read_metadata()
            .unwrap()
            .github_issue_closure
            .is_some()
    );
}

#[tokio::test]
async fn second_remote_push_after_closure_makes_no_api_calls() {
    let (_temp, root) = temp_git_repo();
    let (_store, metadata, sha, branch) = direct_push_setup(&root);
    let api = Arc::new(ReusingGitHubApiForQueue::default());
    enqueue_remote_push_for_test(&root, metadata.id, &sha, &branch);
    let executor = direct_push_executor(&root, api.clone());
    executor.drain().await.unwrap();
    assert_eq!(api.closed_issues.lock().unwrap().len(), 1);

    let second_item_id = enqueue_remote_push_for_test(&root, metadata.id, &sha, &branch);
    let second = direct_push_executor(&root, api.clone())
        .drain()
        .await
        .unwrap();

    assert!(second.warnings.is_empty(), "{second:?}");
    assert_eq!(api.closed_issues.lock().unwrap().len(), 1);
    assert_eq!(api.issue_comments.lock().unwrap().len(), 1);
    let logs = executor.store.read_logs(second_item_id).unwrap();
    assert!(logs.contains("already closed by Forgra"), "{logs}");
}

#[test]
fn push_to_different_github_repo_skips_closing_with_warning() {
    let (_temp, root) = temp_git_repo();
    let (store, metadata, sha, branch) = direct_push_setup(&root);
    crate::git::run_git_checked_at(
        &root,
        [
            "remote",
            "set-url",
            "--push",
            "origin",
            "https://github.com/fork-owner/fork-repo.git",
        ],
    )
    .unwrap();
    let api = Arc::new(ReusingGitHubApiForQueue::default());
    let executor = direct_push_executor(&root, api.clone());
    let repo = GitRepo::require(&root).unwrap();
    let mut item = QueueItem::new(
        QueueItemKind::RemotePush {
            task_id: metadata.id,
            apply_item_id: Uuid::new_v4(),
            target: RemotePushTarget {
                commit: sha.clone(),
                branch: PushBranch::Resolved(RemoteBranch {
                    remote: "origin".to_owned(),
                    branch_ref: format!("refs/heads/{branch}"),
                }),
            },
        },
        QueueItemSource::System {
            reason: "test".to_owned(),
        },
    );
    executor.store.write_item(&item).unwrap();

    let warnings = executor.maybe_close_github_issue_after_push(
        &mut item, &repo, &store, &metadata, "origin", &branch, &sha,
    );

    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(
        warnings[0].contains("fork-owner/fork-repo"),
        "{}",
        warnings[0]
    );
    assert!(api.closed_issues.lock().unwrap().is_empty());
    assert!(api.issue_comments.lock().unwrap().is_empty());
    assert!(item.warnings.iter().any(|w| w.contains("push remote")));
    let persisted = executor.store.read_item(item.id).unwrap();
    assert!(persisted.warnings.iter().any(|w| w.contains("push remote")));
    let logs = executor.store.read_logs(item.id).unwrap();
    assert!(logs.contains("fork-owner/fork-repo"), "{logs}");
}

#[tokio::test]
async fn disabled_github_connector_skips_closing_without_warning() {
    let (_temp, root) = temp_git_repo();
    let (store, metadata, sha, branch) = direct_push_setup(&root);
    save_github_tracker_config_for_push(&root, "github", false);
    let api = Arc::new(ReusingGitHubApiForQueue::default());
    let item_id = enqueue_remote_push_for_test(&root, metadata.id, &sha, &branch);
    let executor = direct_push_executor(&root, api.clone());

    let report = executor.drain().await.unwrap();

    assert!(report.blocked.is_none(), "{report:?}");
    assert!(report.warnings.is_empty(), "{report:?}");
    assert!(api.closed_issues.lock().unwrap().is_empty());
    assert!(api.issue_comments.lock().unwrap().is_empty());
    assert!(
        store
            .read_metadata()
            .unwrap()
            .github_issue_closure
            .is_none()
    );
    let logs = executor.store.read_logs(item_id).unwrap();
    assert!(logs.contains("disabled"), "{logs}");
}

#[tokio::test]
async fn close_failure_keeps_remote_push_succeeded_with_warning() {
    let (_temp, root) = temp_git_repo();
    let (store, metadata, sha, branch) = direct_push_setup(&root);
    let api = Arc::new(ReusingGitHubApiForQueue {
        close_issue_error: Some("boom GITHUB_TOKEN=supersecretvalue".to_owned()),
        ..ReusingGitHubApiForQueue::default()
    });
    let item_id = enqueue_remote_push_for_test(&root, metadata.id, &sha, &branch);
    let executor = direct_push_executor(&root, api.clone());

    let report = executor.drain().await.unwrap();

    assert!(report.blocked.is_none(), "{report:?}");
    assert_eq!(report.warnings.len(), 1, "{report:?}");
    assert!(report.warnings[0].contains("failed to close GitHub issue owner/repo#42"));
    assert!(!report.warnings[0].contains("supersecretvalue"));
    assert!(api.issue_comments.lock().unwrap().is_empty());
    assert!(
        store
            .read_metadata()
            .unwrap()
            .github_issue_closure
            .is_none()
    );
    let item = executor.store.read_item(item_id).unwrap();
    assert_eq!(item.status, QueueItemStatus::Succeeded);
    assert!(item.warnings.iter().any(|w| w.contains("failed to close")));
}

#[tokio::test]
async fn comment_failure_after_close_persists_closure_with_partial_warning() {
    let (_temp, root) = temp_git_repo();
    let (store, metadata, sha, branch) = direct_push_setup(&root);
    let task_id = metadata.id;
    let api = Arc::new(ReusingGitHubApiForQueue {
        create_issue_comment_error: Some("comment boom".to_owned()),
        ..ReusingGitHubApiForQueue::default()
    });
    enqueue_remote_push_for_test(&root, task_id, &sha, &branch);
    let executor = direct_push_executor(&root, api.clone());

    let report = executor.drain().await.unwrap();

    assert!(report.blocked.is_none(), "{report:?}");
    assert_eq!(api.closed_issues.lock().unwrap().len(), 1);
    assert!(
        report
            .warnings
            .iter()
            .any(|w| w.contains("posting closing comment failed")),
        "{report:?}"
    );
    let updated = store.read_metadata().unwrap();
    let closure = updated.github_issue_closure.expect("closure persisted");
    assert!(closure.comment_url.is_none());
    let state = load_connector_state(&root, "github").unwrap();
    let link = state.closed_issue_links.get(&task_id).expect("closed link");
    assert!(link.comment_url.is_none());
}

#[tokio::test]
async fn remote_push_for_non_github_and_plain_tasks_makes_no_github_calls() {
    let cases = [
        Some(TrackerItemSource {
            connector_id: Some("linear-main".to_owned()),
            provider: TrackerProvider::Linear,
            remote_id: "issue-1".to_owned(),
            remote_key: "ENG-42".to_owned(),
            url: "https://linear.app/acme/issue/ENG-42".to_owned(),
            original_labels: Vec::new(),
            labels: Vec::new(),
            label_colors: Default::default(),
        }),
        Some(TrackerItemSource {
            connector_id: Some("jira-main".to_owned()),
            provider: TrackerProvider::Jira,
            remote_id: "10042".to_owned(),
            remote_key: "FGR-42".to_owned(),
            url: "https://example.atlassian.net/browse/FGR-42".to_owned(),
            original_labels: Vec::new(),
            labels: Vec::new(),
            label_colors: Default::default(),
        }),
        None,
    ];
    for source in cases {
        let (_temp, root) = temp_git_repo();
        let (store, mut metadata, sha, branch) = direct_push_setup(&root);
        metadata.tracker_source = source;
        metadata.github_source = None;
        store.replace_metadata(&metadata).unwrap();
        let api = Arc::new(ReusingGitHubApiForQueue::default());
        enqueue_remote_push_for_test(&root, metadata.id, &sha, &branch);
        let executor = direct_push_executor(&root, api.clone());

        let report = executor.drain().await.unwrap();

        assert!(report.blocked.is_none(), "{report:?}");
        assert!(report.warnings.is_empty(), "{report:?}");
        assert!(api.closed_issues.lock().unwrap().is_empty());
        assert!(api.issue_comments.lock().unwrap().is_empty());
    }
}

#[tokio::test]
async fn current_branch_task_delivery_with_remote_sync_closes_issue_without_sync_warnings() {
    let (_temp, root) = temp_git_repo();
    configure_local_origin(&root);
    let branch = current_branch(&root);
    let (store, mut metadata) = completed_task_delivery_fixture(&root, "delivered via queue\n");
    metadata.git_commit = None;
    metadata.pull_request = None;
    link_github_issue_for_direct_push(&mut metadata);
    let task_id = metadata.id;
    store.replace_metadata(&metadata).unwrap();
    save_github_tracker_config_for_push(&root, "github", true);

    // Enqueues RemoteSync (which warns on the item because no upstream is configured)
    // followed by current-branch TaskDelivery, which enqueues RemotePush automatically.
    enqueue_task_commit(&root, task_id, crate::artifacts::FINAL_PATCH_SELECTOR).unwrap();
    let api = Arc::new(ReusingGitHubApiForQueue::default());
    let executor = QueueExecutor::new(
        root.clone(),
        commit_message_adapters("Deliver GitHub issue 42", None),
    )
    .with_options(QueueExecutorOptions {
        remote_push_after_task_delivery: true,
        ..QueueExecutorOptions::default()
    })
    .with_github_api(api.clone());

    let report = executor.drain().await.unwrap();

    assert!(report.blocked.is_none(), "{report:?}");
    assert_eq!(report.processed, 3, "{report:?}");
    // RemoteSync's "no upstream configured" item warning must not pollute QueueDrainReport.warnings.
    assert!(report.warnings.is_empty(), "{report:?}");
    let items = executor.store.list_items().unwrap();
    let sync_item = items
        .iter()
        .find(|item| matches!(item.kind, QueueItemKind::RemoteSync { .. }))
        .expect("remote sync item");
    assert!(
        sync_item
            .warnings
            .iter()
            .any(|warning| warning.contains("no upstream configured")),
        "{:?}",
        sync_item.warnings
    );
    assert_eq!(
        api.closed_issues.lock().unwrap().as_slice(),
        &[(repo_slug("owner/repo"), 42)]
    );
    let updated = store.read_metadata().unwrap();
    let sha = updated.git_commit.expect("delivered commit").sha;
    let closure = updated.github_issue_closure.expect("issue closure");
    assert_eq!(closure.commit_sha, sha);
    assert_eq!(closure.branch, branch);
    assert!(closure.comment_url.is_some());
}

#[tokio::test]
async fn task_branch_push_without_pr_does_not_close_github_issue() {
    let (_temp, root) = temp_git_repo();
    configure_local_origin(&root);
    let (store, mut metadata) = completed_task_delivery_fixture(&root, "branch push\n");
    metadata.git_commit = None;
    metadata.pull_request = None;
    link_github_issue_for_direct_push(&mut metadata);
    let task_id = metadata.id;
    store.replace_metadata(&metadata).unwrap();
    save_github_tracker_config_for_push(&root, "github", true);

    let item = QueueItem::new(
        QueueItemKind::TaskDelivery {
            task_id,
            step: crate::artifacts::FINAL_PATCH_SELECTOR.to_owned(),
            destination: QueueTaskDeliveryDestination::TaskBranch { push: true },
        },
        QueueItemSource::Task { task_id },
    );
    QueueStore::new(root.clone()).write_item(&item).unwrap();

    let api = Arc::new(ReusingGitHubApiForQueue::default());
    let executor = QueueExecutor::new(
        root.clone(),
        commit_message_adapters("Push task branch without PR", None),
    )
    .with_options(QueueExecutorOptions {
        remote_push_after_task_delivery: true,
        ..QueueExecutorOptions::default()
    })
    .with_github_api(api.clone());

    let report = executor.drain().await.unwrap();

    assert!(report.blocked.is_none(), "{report:?}");
    assert!(report.warnings.is_empty(), "{report:?}");
    assert_eq!(report.processed, 1, "{report:?}");
    assert!(api.closed_issues.lock().unwrap().is_empty());
    assert!(api.issue_comments.lock().unwrap().is_empty());
    let updated = store.read_metadata().unwrap();
    assert!(updated.git_commit.is_some());
    assert!(updated.github_issue_closure.is_none());
}

fn noisy_delivery_fixture(
    root: &Utf8Path,
    content: &str,
    tracker_source: Option<TrackerItemSource>,
) -> (ArtifactStore, TaskMetadata) {
    let (store, mut metadata) = completed_task_delivery_fixture(root, content);
    metadata.git_commit = None;
    metadata.pull_request = None;
    metadata.title = "Title must not slugify".to_owned();
    metadata.input = Some(crate::workflows::types::WorkflowInput {
        user_prompt: "Remote issue preamble must not slugify into a branch\nActual change"
            .to_owned(),
        target: root.to_path_buf(),
        input: None,
        image_attachments: Vec::new(),
    });
    metadata.tracker_source = tracker_source;
    store.replace_metadata(&metadata).unwrap();
    (store, metadata)
}

fn linear_tracker_source() -> TrackerItemSource {
    TrackerItemSource {
        connector_id: Some("linear-main".to_owned()),
        provider: TrackerProvider::Linear,
        remote_id: "issue-1".to_owned(),
        remote_key: "ENG-42".to_owned(),
        url: "https://linear.app/acme/issue/ENG-42".to_owned(),
        original_labels: Vec::new(),
        labels: Vec::new(),
        label_colors: Default::default(),
    }
}

fn save_github_code_host_pr_config(root: &Utf8Path) {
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
    crate::connectors::save_connector_config(root, &config).unwrap();
}

fn write_task_delivery_item(
    root: &Utf8Path,
    task_id: Uuid,
    destination: QueueTaskDeliveryDestination,
) -> Uuid {
    let item = QueueItem::new(
        QueueItemKind::TaskDelivery {
            task_id,
            step: crate::artifacts::FINAL_PATCH_SELECTOR.to_owned(),
            destination,
        },
        QueueItemSource::Task { task_id },
    );
    let item_id = item.id;
    QueueStore::new(root.to_path_buf())
        .write_item(&item)
        .unwrap();
    item_id
}

fn assert_remote_branch(root: &Utf8Path, branch: &str) {
    let listed = crate::git::run_git_at(root, ["ls-remote", "origin", branch]).unwrap();
    assert!(
        listed.contains(&format!("refs/heads/{branch}")),
        "remote branches:\n{listed}"
    );
}

fn assert_local_branch(root: &Utf8Path, branch: &str) {
    let ref_name = format!("refs/heads/{branch}");
    let verified = crate::git::run_git_at(root, ["rev-parse", "--verify", &ref_name]).unwrap();
    assert!(!verified.trim().is_empty());
}

#[tokio::test]
async fn task_branch_delivery_uses_commit_subject_for_local_and_tracker_branches() {
    for tracker_source in [None, Some(linear_tracker_source())] {
        let (_temp, root) = temp_git_repo();
        configure_local_origin(&root);
        let (store, metadata) = noisy_delivery_fixture(&root, "branch subject\n", tracker_source);
        let task_id = metadata.id;
        let expected = match &metadata.tracker_source {
            Some(_) => "forgra/linear-eng-42-fix-the-branch-delivery".to_owned(),
            None => format!(
                "forgra/task-{}-fix-the-branch-delivery",
                &task_id.to_string()[..8]
            ),
        };

        write_task_delivery_item(
            &root,
            task_id,
            QueueTaskDeliveryDestination::TaskBranch { push: true },
        );
        let executor = QueueExecutor::new(
            root.clone(),
            commit_message_adapters("Fix the branch delivery", None),
        );

        let report = executor.drain().await.unwrap();

        assert!(report.blocked.is_none(), "{report:?}");
        let updated = store.read_metadata().unwrap();
        let commit = updated.git_commit.expect("task branch commit");
        assert_eq!(commit.branch.as_deref(), Some(expected.as_str()));
        assert_eq!(commit.subject.as_deref(), Some("Fix the branch delivery"));
        assert_local_branch(&root, &expected);
        assert_remote_branch(&root, &expected);
    }
}

#[tokio::test]
async fn pull_request_delivery_with_none_branch_uses_commit_subject() {
    for (tracker_source, requested_branch) in [
        (None, None),
        (Some(linear_tracker_source()), None),
        (None, Some("   ".to_owned())),
    ] {
        let (_temp, root) = temp_git_repo();
        configure_local_origin(&root);
        save_github_code_host_pr_config(&root);
        let (store, metadata) = noisy_delivery_fixture(&root, "pr subject\n", tracker_source);
        let task_id = metadata.id;
        let expected = match &metadata.tracker_source {
            Some(_) => "forgra/linear-eng-42-create-the-pull-request".to_owned(),
            None => format!(
                "forgra/task-{}-create-the-pull-request",
                &task_id.to_string()[..8]
            ),
        };

        write_task_delivery_item(
            &root,
            task_id,
            QueueTaskDeliveryDestination::PullRequest {
                branch: requested_branch,
                base_branch: None,
            },
        );
        let api = Arc::new(ReusingGitHubApiForQueue::default());
        let executor = QueueExecutor::new(
            root.clone(),
            commit_message_adapters("Create the pull request", None),
        )
        .with_github_api(api.clone());

        let report = executor.drain().await.unwrap();

        assert!(report.blocked.is_none(), "{report:?}");
        let updated = store.read_metadata().unwrap();
        let commit = updated.git_commit.expect("pr commit");
        assert_eq!(commit.branch.as_deref(), Some(expected.as_str()));
        assert_eq!(commit.subject.as_deref(), Some("Create the pull request"));
        let pull_request = updated.pull_request.expect("pull request link");
        assert_eq!(pull_request.branch, expected);
        assert!(api.pulls.lock().unwrap().contains_key(&expected));
        assert_remote_branch(&root, &expected);
    }
}

#[tokio::test]
async fn pull_request_delivery_honors_explicit_branch() {
    let (_temp, root) = temp_git_repo();
    configure_local_origin(&root);
    save_github_code_host_pr_config(&root);
    let (store, metadata) = noisy_delivery_fixture(&root, "explicit pr\n", None);
    let task_id = metadata.id;

    write_task_delivery_item(
        &root,
        task_id,
        QueueTaskDeliveryDestination::PullRequest {
            branch: Some("  forgra/explicit-branch  ".to_owned()),
            base_branch: None,
        },
    );
    let api = Arc::new(ReusingGitHubApiForQueue::default());
    let executor = QueueExecutor::new(
        root.clone(),
        commit_message_adapters("Subject must not override explicit", None),
    )
    .with_github_api(api.clone());

    let report = executor.drain().await.unwrap();

    assert!(report.blocked.is_none(), "{report:?}");
    let updated = store.read_metadata().unwrap();
    assert_eq!(
        updated.git_commit.expect("pr commit").branch.as_deref(),
        Some("forgra/explicit-branch")
    );
    assert_eq!(
        updated.pull_request.expect("pull request link").branch,
        "forgra/explicit-branch"
    );
    assert!(
        api.pulls
            .lock()
            .unwrap()
            .contains_key("forgra/explicit-branch")
    );
    assert_remote_branch(&root, "forgra/explicit-branch");
}

#[tokio::test]
async fn task_branch_retry_reuses_persisted_commit_message_and_branch() {
    let (_temp, root) = temp_git_repo();
    let remote = configure_local_origin(&root);
    let (store, metadata) = noisy_delivery_fixture(&root, "retry branch\n", None);
    let task_id = metadata.id;
    let expected = format!(
        "forgra/task-{}-retry-the-branch-delivery",
        &task_id.to_string()[..8]
    );

    let item_id = write_task_delivery_item(
        &root,
        task_id,
        QueueTaskDeliveryDestination::TaskBranch { push: true },
    );

    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "queue_commit_message".to_owned(),
        vec![FakeAction::json(json!({
            "subject": "Retry the branch delivery",
            "body": null
        }))],
    )]));
    let mut adapters = HarnessAdapterMap::new();
    adapters.insert(HarnessKind::Codex, fake.clone());

    // Break the push remote so the first attempt blocks after the commit
    // message has been generated and persisted on the queue item.
    let broken = root.join(".forgra").join("missing-origin.git");
    crate::git::run_git_checked_at(&root, ["remote", "set-url", "origin", broken.as_str()])
        .unwrap();
    let first = QueueExecutor::new(root.clone(), adapters.clone())
        .drain()
        .await
        .unwrap();
    assert!(first.blocked.is_some(), "{first:?}");
    let blocked_item = QueueStore::new(root.clone()).read_item(item_id).unwrap();
    assert_eq!(
        blocked_item
            .generated_commit_message
            .expect("persisted commit message")
            .subject,
        "Retry the branch delivery"
    );
    assert_eq!(fake.calls(), ["queue_commit_message"]);

    crate::git::run_git_checked_at(&root, ["remote", "set-url", "origin", remote.as_str()])
        .unwrap();
    QueueStore::new(root.clone()).retry_item(item_id).unwrap();

    let second = QueueExecutor::new(root.clone(), adapters)
        .drain()
        .await
        .unwrap();

    assert!(second.blocked.is_none(), "{second:?}");
    assert_eq!(fake.calls(), ["queue_commit_message"]);
    let updated = store.read_metadata().unwrap();
    assert_eq!(
        updated
            .git_commit
            .expect("task branch commit")
            .branch
            .as_deref(),
        Some(expected.as_str())
    );
    assert_remote_branch(&root, &expected);
    let logs = QueueStore::new(root.clone()).read_logs(item_id).unwrap();
    assert!(
        logs.contains("reusing persisted queue commit message"),
        "{logs}"
    );
}
