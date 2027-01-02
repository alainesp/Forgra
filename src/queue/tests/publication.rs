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
        remote_status: None,
        remote_assignees: Vec::new(),
        locally_created: false,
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
        remote_status: None,
        remote_assignees: Vec::new(),
        locally_created: false,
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
            claim_on_start: true,
            create_for_local_tasks: true,
            backlog_statuses: Vec::new(),
            in_progress_status: None,
            backlog_label: None,
            in_progress_label: None,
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
            remote_status: None,
            remote_assignees: Vec::new(),
            locally_created: false,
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
            remote_status: None,
            remote_assignees: Vec::new(),
            locally_created: false,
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
        remote_status: None,
        remote_assignees: Vec::new(),
        locally_created: false,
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

fn queue_test_png_bytes(rgb: [u8; 3]) -> Vec<u8> {
    let image = image::RgbaImage::from_pixel(2, 2, image::Rgba([rgb[0], rgb[1], rgb[2], 255]));
    let mut bytes = Vec::new();
    image::DynamicImage::ImageRgba8(image)
        .write_to(
            &mut std::io::Cursor::new(&mut bytes),
            image::ImageFormat::Png,
        )
        .unwrap();
    bytes
}

fn seed_git_step_snapshot_for_queue_task(
    root: &Utf8Path,
    store: &ArtifactStore,
    metadata: &mut TaskMetadata,
    diff_digest: String,
    summary: &str,
    changes: Vec<crate::ui_preview_store::UiPreviewChangeRecord>,
    image_files: &[(&str, &[u8])],
) -> (Uuid, Utf8PathBuf) {
    let preview_id = Uuid::new_v4();
    let seq = metadata.record_step_execution_start("git", 1, OffsetDateTime::UNIX_EPOCH);
    let exec_dir = metadata.execution(seq).unwrap().execution_dir.clone();
    let snapshot_rel = format!("{exec_dir}/ui-preview");
    let snapshot_abs = store.root().join(&snapshot_rel);
    let cache_images = crate::ui_preview_store::preview_images_dir(root, preview_id);
    fs::create_dir_all(&cache_images).unwrap();
    for (filename, bytes) in image_files {
        fs::write(cache_images.join(filename), bytes).unwrap();
    }
    let record = crate::ui_preview_store::UiPreviewRecord {
        version: 1,
        id: preview_id,
        created_at: OffsetDateTime::UNIX_EPOCH,
        cache_key: format!("queue-key-{preview_id}"),
        source: crate::ui_preview_store::UiPreviewSourceSpec::TaskStep {
            task_id: metadata.id,
            step_id: "git".into(),
            execution_sequence: Some(seq),
            title_hint: "git".into(),
        },
        title: "UI Preview".into(),
        target_label: "git".into(),
        changed_files: vec!["README.md".into()],
        summary: summary.to_owned(),
        changes: changes.clone(),
        usage: crate::ui_preview_store::UiPreviewUsageSummary {
            harness: HarnessKind::Antigravity,
            requested_model: None,
            confirmed_model: None,
            requested_effort: None,
            confirmed_effort: None,
            input_tokens: None,
            output_tokens: None,
            cached_input_tokens: None,
            cost_usd: None,
            elapsed_ms: 1,
        },
        warnings: vec![],
        diff_digest: diff_digest.clone(),
        prompt_hash: "p".into(),
        role_fingerprint: "r".into(),
    };
    crate::ui_preview_store::save_preview(root, &record).unwrap();
    crate::ui_preview_store::save_task_ui_preview_snapshot(&snapshot_abs, &record, &cache_images)
        .unwrap();
    metadata
        .step_executions
        .iter_mut()
        .find(|e| e.sequence == seq)
        .unwrap()
        .ui_preview = Some(crate::artifacts::TaskUiPreviewRef {
        preview_id,
        snapshot_dir: snapshot_rel,
        diff_digest,
        change_count: changes.len(),
        summary: summary.to_owned(),
        cache_hit: false,
        warning: None,
    });
    store.replace_metadata(metadata).unwrap();
    (preview_id, snapshot_abs)
}

fn seed_one_image_pr_snapshot(
    root: &Utf8Path,
    readme: &str,
    title: &str,
    summary: &str,
    bytes: &[u8],
    extension: &str,
) -> (ArtifactStore, TaskMetadata, String, String, Utf8PathBuf) {
    let base_head = GitRepo::require(root).unwrap().head_sha().unwrap();
    let (store, mut metadata, patch_bytes) = completed_git_diff_delivery_fixture(root, readme);
    metadata.git_commit = None;
    metadata.pull_request = None;
    let diff_digest =
        crate::ui_preview_store::diff_digest_for_patch(Some(&base_head), &patch_bytes);
    let digest = crate::hashing::sha256_hex(bytes);
    let filename = format!("{digest}.{extension}");
    let change = crate::ui_preview_store::UiPreviewChangeRecord {
        title: title.into(),
        description: "Seeded change.".into(),
        sources: vec![],
        before: crate::ui_preview_store::UiPreviewImageSlot::NotApplicable,
        after: crate::ui_preview_store::UiPreviewImageSlot::Available(
            crate::ui_preview_store::UiPreviewImageAsset {
                filename: filename.clone(),
                digest: digest.clone(),
                extension: extension.into(),
                width: 2,
                height: 2,
                size: bytes.len() as u64,
                previewable: true,
                capture_kind: crate::ui_preview_types::UiCaptureKind::Screenshot,
                note: Some("desktop".into()),
                original_relative_path: format!("after.{extension}"),
            },
        ),
    };
    let (_preview_id, snapshot_abs) = seed_git_step_snapshot_for_queue_task(
        root,
        &store,
        &mut metadata,
        diff_digest,
        summary,
        vec![change],
        &[(&filename, bytes)],
    );
    (store, metadata, filename, digest, snapshot_abs)
}

struct QueueFakeUiPreviewAdapter {
    calls: Arc<AtomicUsize>,
    fail: bool,
    summary: String,
    png_rgb: [u8; 3],
}

#[async_trait::async_trait]
impl crate::harness_adapters::HarnessAdapter for QueueFakeUiPreviewAdapter {
    async fn execute(
        &self,
        request: crate::harness_adapters::HarnessRequest,
    ) -> Result<crate::harness_adapters::HarnessResponse> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        if self.fail {
            bail!("preview failed GITHUB_TOKEN=supersecretqueue");
        }
        let output_dir = request
            .execution
            .workspace
            .extra_writable_roots
            .first()
            .expect("output_dir")
            .clone();
        fs::write(
            output_dir.join("after.png"),
            queue_test_png_bytes(self.png_rgb),
        )?;
        Ok(crate::harness_adapters::HarnessResponse {
            stdout: String::new(),
            stderr: String::new(),
            final_prompt: None,
            output: Some(crate::harness_adapters::HarnessOutput::Json(json!({
                "summary": self.summary,
                "changes": [{
                    "title": "Refreshed card",
                    "description": "Updated after queue run.",
                    "sources": [{"path": "README.md", "start_line": 1, "end_line": 1}],
                    "before_image": null,
                    "after_image": {
                        "path": "after.png",
                        "capture_kind": "mockup",
                        "note": "queue capture"
                    }
                }]
            }))),
            usage: Default::default(),
            request_usage: vec![],
            user_question: None,
            actual_invocation: None,
        })
    }
}

/// Build a completed task delivery fixture whose saved patch was captured
/// with real `git diff --binary HEAD --`, matching `execute_git_tool_step`'s
/// `GitRepo::capture_worktree_changes` byte-for-byte.
fn completed_git_diff_delivery_fixture(
    root: &Utf8Path,
    readme_contents: &str,
) -> (ArtifactStore, TaskMetadata, Vec<u8>) {
    let original = fs::read(root.join("README.md")).unwrap();
    fs::write(root.join("README.md"), readme_contents).unwrap();
    let real_patch = GitRepo::diff_binary_without_index_mutation(root).unwrap();
    fs::write(root.join("README.md"), original).unwrap();
    let (store, metadata) = completed_task_delivery_fixture(root, readme_contents);
    store
        .write_patch_artifacts("implement", &real_patch)
        .unwrap();
    (store, metadata, real_patch)
}

fn save_github_code_host_config_for_pr(root: &Utf8Path) {
    let mut config = crate::connectors::ConnectorConfig::default();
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

fn configure_queue_ui_preview_role(root: &Utf8Path) {
    let config_dir = root.join(".forgra");
    fs::create_dir_all(&config_dir).unwrap();
    fs::write(
        config_dir.join("config.json"),
        json!({
            "harness_profiles": {
                "preview": {"harness": "antigravity", "model": "test-preview"}
            },
            "roles": {"ui_preview": "preview"}
        })
        .to_string(),
    )
    .unwrap();
}

#[tokio::test]
async fn task_pr_delivery_uploads_snapshot_after_cache_eviction_and_updates_pr() {
    let (_temp, root) = temp_git_repo();
    let bare = configure_local_origin(&root);
    save_github_code_host_config_for_pr(&root);
    let base_head = GitRepo::require(&root).unwrap().head_sha().unwrap();
    let (store, mut metadata, patch_bytes) =
        completed_git_diff_delivery_fixture(&root, "pr preview v1\n");
    metadata.git_commit = None;
    metadata.pull_request = None;
    let diff_digest =
        crate::ui_preview_store::diff_digest_for_patch(Some(&base_head), &patch_bytes);

    let png1 = queue_test_png_bytes([10, 20, 30]);
    let digest1 = crate::hashing::sha256_hex(&png1);
    let filename1 = format!("{digest1}.png");
    let change1 = crate::ui_preview_store::UiPreviewChangeRecord {
        title: "Hero banner".into(),
        description: "Refreshes hero layout.".into(),
        sources: vec![crate::ui_preview_types::UiChangeSource {
            path: "README.md".into(),
            start_line: 1,
            end_line: Some(1),
        }],
        before: crate::ui_preview_store::UiPreviewImageSlot::NotApplicable,
        after: crate::ui_preview_store::UiPreviewImageSlot::Available(
            crate::ui_preview_store::UiPreviewImageAsset {
                filename: filename1.clone(),
                digest: digest1.clone(),
                extension: "png".into(),
                width: 2,
                height: 2,
                size: png1.len() as u64,
                previewable: true,
                capture_kind: crate::ui_preview_types::UiCaptureKind::Screenshot,
                note: Some("desktop".into()),
                original_relative_path: "after.png".into(),
            },
        ),
    };
    seed_git_step_snapshot_for_queue_task(
        &root,
        &store,
        &mut metadata,
        diff_digest.clone(),
        "Hero updated.",
        vec![change1],
        &[(&filename1, &png1)],
    );

    // Wipe global `.forgra/ui-previews/` cache to prove task-owned snapshot survives LRU eviction.
    fs::remove_dir_all(crate::artifacts::ui_previews_root(&root)).unwrap();

    let api = Arc::new(ReusingGitHubApiForQueue::default());
    enqueue_task_pr(
        &root,
        metadata.id,
        crate::artifacts::FINAL_PATCH_SELECTOR,
        Some("forgra/ui-preview-test".into()),
        Some("main".into()),
    )
    .unwrap();
    let report = QueueExecutor::new(
        root.clone(),
        commit_message_adapters("Update hero", Some("Commit body details.")),
    )
    .with_github_api(api.clone())
    .drain()
    .await
    .unwrap();
    assert!(report.blocked.is_none(), "{report:?}");
    assert!(report.warnings.is_empty(), "{report:?}");
    assert_eq!(api.creates.load(Ordering::SeqCst), 1);

    let attach_requests = api.attach_requests.lock().unwrap().clone();
    assert_eq!(attach_requests.len(), 1);
    assert_eq!(attach_requests[0].attachments.len(), 1);
    assert_eq!(attach_requests[0].attachments[0].filename, filename1);
    let body = &attach_requests[0].body;
    assert!(
        body.starts_with("Commit body details.\n\n## UI Preview"),
        "{body}"
    );
    assert!(body.contains("Hero updated."), "{body}");
    assert!(body.contains("Screenshot · desktop"), "{body}");
    assert!(body.contains(&format!("](./{filename1})")), "{body}");
    assert!(body.contains("`README.md:1`"), "{body}");
    assert!(
        body.contains(&format!("Forgra task: {}", metadata.id)),
        "{body}"
    );
    let live = api
        .live_bodies
        .lock()
        .unwrap()
        .get(&1)
        .cloned()
        .expect("live PR body");
    assert!(
        live.contains(&format!(
            "https://github.com/user-attachments/assets/{filename1}"
        )),
        "{live}"
    );
    let assets_branch =
        crate::git::run_git_at(&bare, ["branch", "--list", "forgra-ui-previews"]).unwrap();
    assert!(
        assets_branch.trim().is_empty(),
        "no assets branch must be created: {assets_branch}"
    );

    // Updating an existing open PR from a follow-up task on the same branch
    // re-attaches v2 images via `gh pr edit --attach` in place.
    let (store2, mut metadata2, patch_bytes2) =
        completed_git_diff_delivery_fixture(&root, "pr preview v2\n");
    metadata2.git_commit = None;
    metadata2.pull_request = None;
    let diff_digest2 =
        crate::ui_preview_store::diff_digest_for_patch(Some(&base_head), &patch_bytes2);
    let png2 = queue_test_png_bytes([200, 100, 50]);
    let digest2 = crate::hashing::sha256_hex(&png2);
    let filename2 = format!("{digest2}.png");
    let change2 = crate::ui_preview_store::UiPreviewChangeRecord {
        title: "Hero v2".into(),
        description: "Second revision.".into(),
        sources: vec![],
        before: crate::ui_preview_store::UiPreviewImageSlot::NotApplicable,
        after: crate::ui_preview_store::UiPreviewImageSlot::Available(
            crate::ui_preview_store::UiPreviewImageAsset {
                filename: filename2.clone(),
                digest: digest2.clone(),
                extension: "png".into(),
                width: 2,
                height: 2,
                size: png2.len() as u64,
                previewable: true,
                capture_kind: crate::ui_preview_types::UiCaptureKind::Mockup,
                note: None,
                original_relative_path: "after2.png".into(),
            },
        ),
    };
    seed_git_step_snapshot_for_queue_task(
        &root,
        &store2,
        &mut metadata2,
        diff_digest2,
        "Hero revised.",
        vec![change2],
        &[(&filename2, &png2)],
    );
    enqueue_task_pr(
        &root,
        metadata2.id,
        crate::artifacts::FINAL_PATCH_SELECTOR,
        Some("forgra/ui-preview-test".into()),
        Some("main".into()),
    )
    .unwrap();
    let report2 = QueueExecutor::new(
        root.clone(),
        commit_message_adapters("Update hero v2", None),
    )
    .with_github_api(api.clone())
    .drain()
    .await
    .unwrap();
    assert!(report2.blocked.is_none(), "{report2:?}");
    assert!(report2.warnings.is_empty(), "{report2:?}");
    assert_eq!(api.updates.load(Ordering::SeqCst), 1);
    let attach_requests2 = api.attach_requests.lock().unwrap().clone();
    assert_eq!(attach_requests2.len(), 2);
    assert!(
        attach_requests2[1].body.contains("Hero revised."),
        "{}",
        attach_requests2[1].body
    );
    assert!(
        attach_requests2[1]
            .body
            .contains(&format!("](./{filename2})"))
    );
    let live2 = api
        .live_bodies
        .lock()
        .unwrap()
        .get(&1)
        .cloned()
        .expect("live PR body after update");
    assert!(
        live2.contains(&format!(
            "https://github.com/user-attachments/assets/{filename2}"
        )),
        "{live2}"
    );
    let assets_branch2 =
        crate::git::run_git_at(&bare, ["branch", "--list", "forgra-ui-previews"]).unwrap();
    assert!(
        assets_branch2.trim().is_empty(),
        "no assets branch must be created: {assets_branch2}"
    );
}

#[tokio::test]
async fn task_pr_delivery_empty_changes_omits_section_and_skips_attachments() {
    let (_temp, root) = temp_git_repo();
    let bare = configure_local_origin(&root);
    save_github_code_host_config_for_pr(&root);
    let base_head = GitRepo::require(&root).unwrap().head_sha().unwrap();
    let (store, mut metadata, patch_bytes) =
        completed_git_diff_delivery_fixture(&root, "backend only\n");
    metadata.git_commit = None;
    metadata.pull_request = None;
    let diff_digest =
        crate::ui_preview_store::diff_digest_for_patch(Some(&base_head), &patch_bytes);
    seed_git_step_snapshot_for_queue_task(
        &root,
        &store,
        &mut metadata,
        diff_digest,
        "No user-visible UI changes.",
        vec![],
        &[],
    );

    let api = Arc::new(ReusingGitHubApiForQueue::default());
    enqueue_task_pr(
        &root,
        metadata.id,
        crate::artifacts::FINAL_PATCH_SELECTOR,
        Some("forgra/no-ui".into()),
        Some("main".into()),
    )
    .unwrap();
    let report = QueueExecutor::new(
        root.clone(),
        commit_message_adapters("Backend change", None),
    )
    .with_github_api(api.clone())
    .drain()
    .await
    .unwrap();
    assert!(report.blocked.is_none(), "{report:?}");
    let body = &api.recorded_bodies.lock().unwrap()[0];
    assert!(!body.contains("## UI Preview"), "{body}");
    assert!(
        api.attach_requests.lock().unwrap().is_empty(),
        "empty preview must use plain gh api without attachments"
    );
    assert_eq!(api.creates.load(Ordering::SeqCst), 1);
    let branch = crate::git::run_git_at(&bare, ["branch", "--list", "forgra-ui-previews"]).unwrap();
    assert!(
        branch.trim().is_empty(),
        "assets branch must not be created: {branch}"
    );
}

#[tokio::test]
async fn task_pr_delivery_on_demand_preview_conflict_fallback_and_upload_failure() {
    // 1. Non-PR task later published via `forgra task pr create` runs preview on-demand.
    {
        let (_temp, root) = temp_git_repo();
        let _bare = configure_local_origin(&root);
        save_github_code_host_config_for_pr(&root);
        configure_queue_ui_preview_role(&root);
        let (_store, metadata) = completed_task_delivery_fixture(&root, "on-demand ui\n");
        let calls = Arc::new(AtomicUsize::new(0));
        let mut adapters = commit_message_adapters("On demand PR", None);
        adapters.insert(
            HarnessKind::Antigravity,
            Arc::new(QueueFakeUiPreviewAdapter {
                calls: calls.clone(),
                fail: false,
                summary: "On-demand queue summary.".into(),
                png_rgb: [1, 2, 3],
            }),
        );
        let api = Arc::new(ReusingGitHubApiForQueue::default());
        enqueue_task_pr(
            &root,
            metadata.id,
            crate::artifacts::FINAL_PATCH_SELECTOR,
            Some("forgra/on-demand".into()),
            Some("main".into()),
        )
        .unwrap();
        let report = QueueExecutor::new(root.clone(), adapters)
            .with_github_api(api.clone())
            .drain()
            .await
            .unwrap();
        assert!(report.blocked.is_none(), "{report:?}");
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        let attach_requests = api.attach_requests.lock().unwrap().clone();
        assert_eq!(attach_requests.len(), 1);
        let body = &attach_requests[0].body;
        assert!(body.contains("## UI Preview"), "{body}");
        assert!(body.contains("On-demand queue summary."), "{body}");
        assert!(body.contains("Mockup · queue capture"), "{body}");
    }

    // 2. Stale git-step digest (conflict edits changed patch) refreshes; if refresh fails,
    // falls back to earlier git-step preview with redacted warning + PR note.
    {
        let (_temp, root) = temp_git_repo();
        let _bare = configure_local_origin(&root);
        save_github_code_host_config_for_pr(&root);
        configure_queue_ui_preview_role(&root);
        let (store, mut metadata) = completed_task_delivery_fixture(&root, "post-conflict\n");
        let png = queue_test_png_bytes([9, 8, 7]);
        let digest = crate::hashing::sha256_hex(&png);
        let filename = format!("{digest}.png");
        let change = crate::ui_preview_store::UiPreviewChangeRecord {
            title: "Earlier preview".into(),
            description: "Captured before conflict.".into(),
            sources: vec![],
            before: crate::ui_preview_store::UiPreviewImageSlot::NotApplicable,
            after: crate::ui_preview_store::UiPreviewImageSlot::Available(
                crate::ui_preview_store::UiPreviewImageAsset {
                    filename: filename.clone(),
                    digest: digest.clone(),
                    extension: "png".into(),
                    width: 2,
                    height: 2,
                    size: png.len() as u64,
                    previewable: true,
                    capture_kind: crate::ui_preview_types::UiCaptureKind::Screenshot,
                    note: None,
                    original_relative_path: "a.png".into(),
                },
            ),
        };
        seed_git_step_snapshot_for_queue_task(
            &root,
            &store,
            &mut metadata,
            "stale-digest-before-conflict".into(),
            "Pre-conflict summary.",
            vec![change],
            &[(&filename, &png)],
        );
        let calls = Arc::new(AtomicUsize::new(0));
        let mut adapters = commit_message_adapters("Conflict fallback PR", None);
        adapters.insert(
            HarnessKind::Antigravity,
            Arc::new(QueueFakeUiPreviewAdapter {
                calls: calls.clone(),
                fail: true,
                summary: String::new(),
                png_rgb: [0, 0, 0],
            }),
        );
        let api = Arc::new(ReusingGitHubApiForQueue::default());
        let item_id = enqueue_task_pr(
            &root,
            metadata.id,
            crate::artifacts::FINAL_PATCH_SELECTOR,
            Some("forgra/conflict-fallback".into()),
            Some("main".into()),
        )
        .unwrap();
        let executor = QueueExecutor::new(root.clone(), adapters).with_github_api(api.clone());
        let report = executor.drain().await.unwrap();
        assert!(report.blocked.is_none(), "{report:?}");
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        let item = executor.store.read_item(item_id).unwrap();
        assert!(
            item.warnings
                .iter()
                .any(|w| w.contains("falling back to the earlier git-step UI preview")),
            "{:?}",
            item.warnings
        );
        assert!(
            report
                .warnings
                .iter()
                .any(|w| w.contains("falling back to the earlier git-step UI preview")),
            "queue drain report must surface warning for TUI banner: {:?}",
            report.warnings
        );
        assert!(
            item.warnings
                .iter()
                .all(|w| !w.contains("supersecretqueue"))
                && report
                    .warnings
                    .iter()
                    .all(|w| !w.contains("supersecretqueue")),
            "secrets must be redacted: {:?} / {:?}",
            item.warnings,
            report.warnings
        );
        let attach_requests = api.attach_requests.lock().unwrap().clone();
        assert_eq!(attach_requests.len(), 1);
        let body = &attach_requests[0].body;
        assert!(body.contains("Pre-conflict summary."), "{body}");
        assert!(
            body.contains("conflict resolution occurred after this preview was captured"),
            "{body}"
        );
        assert!(body.contains(&format!("](./{filename})")), "{body}");
    }

    // 3. Asset upload failure records a non-blocking warning and publishes text-only PR details.
    {
        let (_temp, root) = temp_git_repo();
        let _bare = configure_local_origin(&root);
        save_github_code_host_config_for_pr(&root);
        let base_head = GitRepo::require(&root).unwrap().head_sha().unwrap();
        let (store, mut metadata, patch_bytes) =
            completed_git_diff_delivery_fixture(&root, "upload fail\n");
        let diff_digest =
            crate::ui_preview_store::diff_digest_for_patch(Some(&base_head), &patch_bytes);
        let png = queue_test_png_bytes([4, 5, 6]);
        let digest = crate::hashing::sha256_hex(&png);
        let filename = format!("{digest}.png");
        let change = crate::ui_preview_store::UiPreviewChangeRecord {
            title: "Text fallback panel".into(),
            description: "Still described even if upload fails.".into(),
            sources: vec![],
            before: crate::ui_preview_store::UiPreviewImageSlot::NotApplicable,
            after: crate::ui_preview_store::UiPreviewImageSlot::Available(
                crate::ui_preview_store::UiPreviewImageAsset {
                    filename: filename.clone(),
                    digest: digest.clone(),
                    extension: "png".into(),
                    width: 2,
                    height: 2,
                    size: png.len() as u64,
                    previewable: true,
                    capture_kind: crate::ui_preview_types::UiCaptureKind::Screenshot,
                    note: Some("panel".into()),
                    original_relative_path: "p.png".into(),
                },
            ),
        };
        let (_preview_id, snapshot_abs) = seed_git_step_snapshot_for_queue_task(
            &root,
            &store,
            &mut metadata,
            diff_digest,
            "Fallback summary.",
            vec![change],
            &[(&filename, &png)],
        );
        // Corrupt the stored snapshot image so staging validation fails deterministically.
        fs::write(snapshot_abs.join("images").join(&filename), b"corrupt").unwrap();

        let api = Arc::new(ReusingGitHubApiForQueue::default());
        let item_id = enqueue_task_pr(
            &root,
            metadata.id,
            crate::artifacts::FINAL_PATCH_SELECTOR,
            Some("forgra/upload-fallback".into()),
            Some("main".into()),
        )
        .unwrap();
        let executor =
            QueueExecutor::new(root.clone(), commit_message_adapters("Text fallback", None))
                .with_github_api(api.clone());
        let report = executor.drain().await.unwrap();
        assert!(report.blocked.is_none(), "{report:?}");
        let item = executor.store.read_item(item_id).unwrap();
        assert!(
            item.warnings
                .iter()
                .any(|w| w.contains("UI preview images could not be uploaded")),
            "{:?}",
            item.warnings
        );
        assert!(
            report
                .warnings
                .iter()
                .any(|w| w.contains("UI preview images could not be uploaded")),
            "upload failure warning must surface in QueueDrainReport.warnings: {:?}",
            report.warnings
        );
        let body = &api.recorded_bodies.lock().unwrap()[0];
        assert!(body.contains("## UI Preview"), "{body}");
        assert!(
            body.contains("Preview images could not be uploaded"),
            "{body}"
        );
        assert!(body.contains("Text fallback panel"), "{body}");
        assert!(!body.contains("![After:"), "{body}");
    }
}

#[tokio::test]
async fn task_pr_delivery_attach_total_failure_falls_back_without_duplicate() {
    let (_temp, root) = temp_git_repo();
    let _bare = configure_local_origin(&root);
    save_github_code_host_config_for_pr(&root);
    let png = queue_test_png_bytes([11, 22, 33]);
    let (_store, metadata, filename, _digest, _snapshot) = seed_one_image_pr_snapshot(
        &root,
        "attach total fail\n",
        "Panel",
        "Panel summary.",
        &png,
        "png",
    );
    let fake = ReusingGitHubApiForQueue {
        attach_error: Some(
            "create GitHub pull request with attachments failed (gh exit 1): unknown flag: --attach; upgrade GitHub CLI ('gh') to v2.99.0 or newer to attach PR UI preview images"
                .to_owned(),
        ),
        ..Default::default()
    };
    let api = Arc::new(fake);
    let item_id = enqueue_task_pr(
        &root,
        metadata.id,
        crate::artifacts::FINAL_PATCH_SELECTOR,
        Some("forgra/attach-total-fail".into()),
        Some("main".into()),
    )
    .unwrap();
    let executor = QueueExecutor::new(
        root.clone(),
        commit_message_adapters("Attach fallback", None),
    )
    .with_github_api(api.clone());
    let report = executor.drain().await.unwrap();
    assert!(report.blocked.is_none(), "{report:?}");
    assert_eq!(api.attach_requests.lock().unwrap().len(), 1);
    assert_eq!(
        api.creates.load(Ordering::SeqCst),
        1,
        "fallback gh api create only"
    );
    assert_eq!(api.pulls.lock().unwrap().len(), 1, "no duplicate PR");
    let body = &api.recorded_bodies.lock().unwrap()[0];
    assert!(body.contains("## UI Preview"), "{body}");
    assert!(
        body.contains("_Preview images could not be uploaded; showing change details only._"),
        "{body}"
    );
    assert!(!body.contains(&format!("](./{filename})")), "{body}");
    let item = executor.store.read_item(item_id).unwrap();
    assert!(
        item.warnings
            .iter()
            .any(|w| w.contains("UI preview images could not be uploaded") && w.contains("2.99.0")),
        "{:?}",
        item.warnings
    );
    assert!(
        report
            .warnings
            .iter()
            .any(|w| w.contains("UI preview images could not be uploaded")),
        "{:?}",
        report.warnings
    );
}

#[tokio::test]
async fn task_pr_delivery_attach_partial_failure_cleans_up_unrewritten_links() {
    let (_temp, root) = temp_git_repo();
    let _bare = configure_local_origin(&root);
    save_github_code_host_config_for_pr(&root);
    let base_head = GitRepo::require(&root).unwrap().head_sha().unwrap();
    let (store, mut metadata, patch_bytes) =
        completed_git_diff_delivery_fixture(&root, "attach partial\n");
    metadata.git_commit = None;
    metadata.pull_request = None;
    let diff_digest =
        crate::ui_preview_store::diff_digest_for_patch(Some(&base_head), &patch_bytes);
    let png_before = queue_test_png_bytes([1, 0, 0]);
    let png_after = queue_test_png_bytes([0, 0, 1]);
    let digest_before = crate::hashing::sha256_hex(&png_before);
    let digest_after = crate::hashing::sha256_hex(&png_after);
    let filename_before = format!("{digest_before}.png");
    let filename_after = format!("{digest_after}.png");
    let asset = |digest: &str, filename: &str, bytes: &[u8]| {
        crate::ui_preview_store::UiPreviewImageSlot::Available(
            crate::ui_preview_store::UiPreviewImageAsset {
                filename: filename.to_owned(),
                digest: digest.to_owned(),
                extension: "png".into(),
                width: 2,
                height: 2,
                size: bytes.len() as u64,
                previewable: true,
                capture_kind: crate::ui_preview_types::UiCaptureKind::Screenshot,
                note: None,
                original_relative_path: filename.to_owned(),
            },
        )
    };
    let change = crate::ui_preview_store::UiPreviewChangeRecord {
        title: "Pair".into(),
        description: "Before and after.".into(),
        sources: vec![],
        before: asset(&digest_before, &filename_before, &png_before),
        after: asset(&digest_after, &filename_after, &png_after),
    };
    seed_git_step_snapshot_for_queue_task(
        &root,
        &store,
        &mut metadata,
        diff_digest,
        "Pair summary.",
        vec![change],
        &[
            (&filename_before, &png_before),
            (&filename_after, &png_after),
        ],
    );
    let fake = ReusingGitHubApiForQueue {
        partial_attachment_failure: true,
        ..Default::default()
    };
    let api = Arc::new(fake);
    let item_id = enqueue_task_pr(
        &root,
        metadata.id,
        crate::artifacts::FINAL_PATCH_SELECTOR,
        Some("forgra/attach-partial".into()),
        Some("main".into()),
    )
    .unwrap();
    let executor = QueueExecutor::new(
        root.clone(),
        commit_message_adapters("Partial attach", None),
    )
    .with_github_api(api.clone());
    let report = executor.drain().await.unwrap();
    assert!(report.blocked.is_none(), "{report:?}");
    assert_eq!(api.creates.load(Ordering::SeqCst), 1);
    assert_eq!(
        api.updates.load(Ordering::SeqCst),
        1,
        "cleanup PATCH via gh api"
    );
    let live = api
        .live_bodies
        .lock()
        .unwrap()
        .get(&1)
        .cloned()
        .expect("live PR body");
    assert!(
        live.contains(&format!(
            "https://github.com/user-attachments/assets/{filename_before}"
        )),
        "uploaded image stays intact: {live}"
    );
    assert!(!live.contains(&format!("./{filename_after}")), "{live}");
    assert!(
        live.contains("_Image unavailable (upload failed)_"),
        "unrewritten link cleaned up: {live}"
    );
    let item = executor.store.read_item(item_id).unwrap();
    assert!(
        item.warnings
            .iter()
            .all(|w| !w.contains("supersecretattach")),
        "warnings redacted: {:?}",
        item.warnings
    );
    assert!(
        report
            .warnings
            .iter()
            .any(|w| w.contains("UI preview images could not be uploaded")),
        "{:?}",
        report.warnings
    );
}

#[tokio::test]
async fn task_pr_delivery_attach_disconnect_after_create_links_existing_pr() {
    let (_temp, root) = temp_git_repo();
    let _bare = configure_local_origin(&root);
    save_github_code_host_config_for_pr(&root);
    let png = queue_test_png_bytes([44, 55, 66]);
    let (_store, metadata, filename, _digest, _snapshot) = seed_one_image_pr_snapshot(
        &root,
        "attach disconnect\n",
        "Panel",
        "Disconnect summary.",
        &png,
        "png",
    );
    let fake = ReusingGitHubApiForQueue {
        disconnect_after_create: true,
        ..Default::default()
    };
    let api = Arc::new(fake);
    let item_id = enqueue_task_pr(
        &root,
        metadata.id,
        crate::artifacts::FINAL_PATCH_SELECTOR,
        Some("forgra/attach-disconnect".into()),
        Some("main".into()),
    )
    .unwrap();
    let executor = QueueExecutor::new(root.clone(), commit_message_adapters("Disconnect PR", None))
        .with_github_api(api.clone());
    let report = executor.drain().await.unwrap();
    assert!(report.blocked.is_none(), "{report:?}");
    assert_eq!(
        api.creates.load(Ordering::SeqCst),
        1,
        "no duplicate PR create"
    );
    assert_eq!(api.pulls.lock().unwrap().len(), 1);
    let live = api
        .live_bodies
        .lock()
        .unwrap()
        .get(&1)
        .cloned()
        .expect("live PR body");
    assert!(
        live.contains(&format!(
            "https://github.com/user-attachments/assets/{filename}"
        )),
        "{live}"
    );
    let item = executor.store.read_item(item_id).unwrap();
    assert!(
        item.warnings
            .iter()
            .any(|w| w.contains("UI preview images could not be uploaded")),
        "{:?}",
        item.warnings
    );
    let state =
        load_connector_state(&root, crate::connectors::DEFAULT_GITHUB_CONNECTOR_ID).unwrap();
    assert_eq!(state.created_pr_links.len(), 1);
}

#[tokio::test]
async fn task_pr_delivery_bmp_asset_transcoded_to_png_attachment() {
    let (_temp, root) = temp_git_repo();
    let _bare = configure_local_origin(&root);
    save_github_code_host_config_for_pr(&root);
    let bmp_image = image::RgbaImage::from_pixel(2, 2, image::Rgba([12, 34, 56, 255]));
    let mut bmp_bytes = Vec::new();
    image::DynamicImage::ImageRgba8(bmp_image)
        .write_to(
            &mut std::io::Cursor::new(&mut bmp_bytes),
            image::ImageFormat::Bmp,
        )
        .unwrap();
    let (_store, metadata, _filename, digest, snapshot_abs) = seed_one_image_pr_snapshot(
        &root,
        "bmp preview\n",
        "Bmp panel",
        "Bmp summary.",
        &bmp_bytes,
        "bmp",
    );
    let api = Arc::new(ReusingGitHubApiForQueue::default());
    enqueue_task_pr(
        &root,
        metadata.id,
        crate::artifacts::FINAL_PATCH_SELECTOR,
        Some("forgra/bmp-preview".into()),
        Some("main".into()),
    )
    .unwrap();
    let report = QueueExecutor::new(root.clone(), commit_message_adapters("Bmp PR", None))
        .with_github_api(api.clone())
        .drain()
        .await
        .unwrap();
    assert!(report.blocked.is_none(), "{report:?}");
    let attach_requests = api.attach_requests.lock().unwrap().clone();
    assert_eq!(attach_requests.len(), 1);
    assert_eq!(attach_requests[0].attachments.len(), 1);
    assert_eq!(
        attach_requests[0].attachments[0].filename,
        format!("{digest}.png")
    );
    assert!(
        attach_requests[0]
            .body
            .contains(&format!("](./{digest}.png)")),
        "{}",
        attach_requests[0].body
    );
    assert_eq!(
        fs::read(snapshot_abs.join("images").join(format!("{digest}.bmp"))).unwrap(),
        bmp_bytes,
        "saved snapshot must stay untouched"
    );
}

#[tokio::test]
async fn task_pr_delivery_over_fifty_images_caps_attachments() {
    let (_temp, root) = temp_git_repo();
    let _bare = configure_local_origin(&root);
    save_github_code_host_config_for_pr(&root);
    let base_head = GitRepo::require(&root).unwrap().head_sha().unwrap();
    let (store, mut metadata, patch_bytes) =
        completed_git_diff_delivery_fixture(&root, "many images\n");
    metadata.git_commit = None;
    metadata.pull_request = None;
    let diff_digest =
        crate::ui_preview_store::diff_digest_for_patch(Some(&base_head), &patch_bytes);
    let mut files: Vec<(String, Vec<u8>)> = Vec::new();
    let mut changes = Vec::new();
    for index in 0..51u8 {
        let png = queue_test_png_bytes([index, index.wrapping_mul(3), index.wrapping_mul(7)]);
        let digest = crate::hashing::sha256_hex(&png);
        let filename = format!("{digest}.png");
        files.push((filename.clone(), png.clone()));
        changes.push(crate::ui_preview_store::UiPreviewChangeRecord {
            title: format!("Change {index}"),
            description: "D".into(),
            sources: vec![],
            before: crate::ui_preview_store::UiPreviewImageSlot::NotApplicable,
            after: crate::ui_preview_store::UiPreviewImageSlot::Available(
                crate::ui_preview_store::UiPreviewImageAsset {
                    filename: filename.clone(),
                    digest,
                    extension: "png".into(),
                    width: 2,
                    height: 2,
                    size: png.len() as u64,
                    previewable: true,
                    capture_kind: crate::ui_preview_types::UiCaptureKind::Screenshot,
                    note: None,
                    original_relative_path: filename,
                },
            ),
        });
    }
    let file_refs: Vec<(&str, &[u8])> = files
        .iter()
        .map(|(name, bytes)| (name.as_str(), bytes.as_slice()))
        .collect();
    seed_git_step_snapshot_for_queue_task(
        &root,
        &store,
        &mut metadata,
        diff_digest,
        "Many images summary.",
        changes,
        &file_refs,
    );
    let api = Arc::new(ReusingGitHubApiForQueue::default());
    enqueue_task_pr(
        &root,
        metadata.id,
        crate::artifacts::FINAL_PATCH_SELECTOR,
        Some("forgra/many-images".into()),
        Some("main".into()),
    )
    .unwrap();
    let report = QueueExecutor::new(root.clone(), commit_message_adapters("Many PR", None))
        .with_github_api(api.clone())
        .drain()
        .await
        .unwrap();
    assert!(report.blocked.is_none(), "{report:?}");
    let attach_requests = api.attach_requests.lock().unwrap().clone();
    assert_eq!(attach_requests.len(), 1);
    assert_eq!(attach_requests[0].attachments.len(), 50);
    assert!(
        attach_requests[0]
            .body
            .contains("_Image unavailable (PR attachment limit reached)_"),
        "{}",
        attach_requests[0].body
    );
    assert!(
        report.warnings.iter().any(|w| w.contains("50")),
        "{:?}",
        report.warnings
    );
}

#[tokio::test]
async fn locally_created_tracker_tasks_inherit_branch_pr_body_and_github_direct_push_closure() {
    // 1. Locally created GitHub task: branch naming, PR body Tracker: + Closes #, and direct-push closure.
    let (_temp, root) = temp_git_repo();
    save_github_tracker_config_for_push(&root, "github", true);
    let (store, mut metadata, sha, branch) = direct_push_setup(&root);
    let github = GitHubTaskSource {
        repo: repo_slug("owner/repo"),
        issue_id: 2020,
        issue_number: 77,
        issue_url: "https://github.com/owner/repo/issues/77".to_owned(),
        original_labels: vec!["forgra".to_owned()],
        labels: vec!["forgra".to_owned()],
        label_colors: Default::default(),
    };
    let mut gh_source =
        TrackerItemSource::from_github_task_source(Some("github".to_owned()), &github);
    gh_source.locally_created = true;
    metadata.tracker_source = Some(gh_source.clone());
    metadata.github_source = Some(github);
    store.replace_metadata(&metadata).unwrap();

    assert_eq!(
        generated_task_branch(&metadata, "Fix login retry"),
        "forgra/github-77-fix-login-retry"
    );
    let pr_body = tracker_pr_body_with_github_closing_issue(
        metadata.id,
        Some("Details"),
        Some(&gh_source),
        Some("77"),
    );
    assert!(pr_body.contains("Tracker: https://github.com/owner/repo/issues/77"));
    assert!(pr_body.contains("Closes #77"));

    let api = Arc::new(ReusingGitHubApiForQueue::default());
    enqueue_remote_push_for_test(&root, metadata.id, &sha, &branch);
    let report = direct_push_executor(&root, api.clone())
        .drain()
        .await
        .unwrap();
    assert!(report.blocked.is_none(), "{report:?}");
    assert_eq!(api.closed_issues.lock().unwrap().len(), 1);
    assert_eq!(api.closed_issues.lock().unwrap()[0].1, 77);
    assert_eq!(api.issue_comments.lock().unwrap().len(), 1);

    // 2. Locally created Linear & Jira tasks: tracker branch name + PR Tracker: link, no GitHub close.
    for (provider, connector_id, remote_id, remote_key, url, expected_branch) in [
        (
            TrackerProvider::Linear,
            "linear-main",
            "lin-77",
            "ENG-77",
            "https://linear.app/acme/issue/ENG-77",
            "forgra/linear-eng-77-fix-login-retry",
        ),
        (
            TrackerProvider::Jira,
            "jira-main",
            "10077",
            "FGR-77",
            "https://example.atlassian.net/browse/FGR-77",
            "forgra/jira-fgr-77-fix-login-retry",
        ),
    ] {
        let (_temp, root) = temp_git_repo();
        let (store, mut metadata, sha, branch) = direct_push_setup(&root);
        let source = TrackerItemSource {
            connector_id: Some(connector_id.to_owned()),
            provider,
            remote_id: remote_id.to_owned(),
            remote_key: remote_key.to_owned(),
            url: url.to_owned(),
            original_labels: Vec::new(),
            labels: Vec::new(),
            label_colors: Default::default(),
            remote_status: None,
            remote_assignees: Vec::new(),
            locally_created: true,
        };
        metadata.tracker_source = Some(source.clone());
        metadata.github_source = None;
        store.replace_metadata(&metadata).unwrap();
        assert_eq!(
            generated_task_branch(&metadata, "Fix login retry"),
            expected_branch
        );
        let body = tracker_pr_body_with_github_closing_issue(
            metadata.id,
            Some("Details"),
            Some(&source),
            None,
        );
        assert!(body.contains(&format!("Tracker: {url}")));
        assert!(!body.contains("Closes #"));

        let api = Arc::new(ReusingGitHubApiForQueue::default());
        enqueue_remote_push_for_test(&root, metadata.id, &sha, &branch);
        let report = direct_push_executor(&root, api.clone())
            .drain()
            .await
            .unwrap();
        assert!(report.blocked.is_none(), "{report:?}");
        assert!(api.closed_issues.lock().unwrap().is_empty());
    }
}
