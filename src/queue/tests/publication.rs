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
