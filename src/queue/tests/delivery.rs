use super::*;
use crate::github::create_or_update_pull_request;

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

#[test]
fn task_branch_delivery_commits_without_touching_target_checkout() {
    let (_temp, root) = temp_utf8_dir();
    let task_id = Uuid::parse_str("aaaaaaaa-aaaa-4aaa-aaaa-aaaaaaaaaaaa").unwrap();
    let mut metadata = TaskMetadata::new("workflow", root, None, TaskKind::Workflow, 1);
    metadata.id = task_id;

    assert_eq!(
        generated_task_branch(&metadata, "Apply on task branch"),
        "forgra/task-aaaaaaaa-apply-on-task-branch"
    );
}

#[test]
fn generated_task_branch_uses_commit_subject_not_user_prompt_or_title() {
    let (_temp, root) = temp_utf8_dir();
    let task_id = Uuid::parse_str("aaaaaaaa-aaaa-4aaa-aaaa-aaaaaaaaaaaa").unwrap();
    let noisy_prompt = "Remote issue ABC-123: investigate this preamble\nFix the actual bug";
    let make_metadata = |root: &Utf8Path| {
        let mut metadata = TaskMetadata::new(
            "workflow",
            root.to_path_buf(),
            Some(crate::workflows::types::WorkflowInput {
                user_prompt: noisy_prompt.to_owned(),
                target: root.to_path_buf(),
                input: None,
                image_attachments: Vec::new(),
            }),
            TaskKind::Workflow,
            1,
        );
        metadata.id = task_id;
        metadata.title = "Metadata title must not be slugged".to_owned();
        metadata
    };

    let local = make_metadata(&root);
    assert_eq!(
        generated_task_branch(&local, "Apply on task branch"),
        "forgra/task-aaaaaaaa-apply-on-task-branch"
    );
    assert_eq!(
        generated_task_branch(&local, "修正バグ"),
        "forgra/task-aaaaaaaa"
    );
    assert_eq!(generated_task_branch(&local, "..."), "forgra/task-aaaaaaaa");

    let mut tracker = make_metadata(&root);
    tracker.tracker_source = Some(TrackerItemSource {
        connector_id: Some("linear".to_owned()),
        provider: TrackerProvider::Linear,
        remote_id: "issue-id".to_owned(),
        remote_key: "ABC-123".to_owned(),
        url: "https://linear.app/acme/issue/ABC-123".to_owned(),
        original_labels: Vec::new(),
        labels: Vec::new(),
        label_colors: Default::default(),
        remote_status: None,
        remote_assignees: Vec::new(),
        locally_created: false,
    });
    assert_eq!(
        generated_task_branch(&tracker, "Fix the UI bug"),
        "forgra/linear-abc-123-fix-the-ui-bug"
    );
    assert_eq!(
        generated_task_branch(&tracker, "修正バグ"),
        "forgra/linear-abc-123"
    );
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
        commit_message_adapters("Add magic filename", None),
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

#[test]
fn queue_phase_rejects_obsolete_names() {
    assert!(serde_json::from_str::<QueuePhase>(r#""checks""#).is_err());
    assert_eq!(serde_json::to_value(QueuePhase::Tests).unwrap(), "tests");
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
            attachments: None,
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
            attachments: None,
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

#[tokio::test]
async fn live_checkout_commit_message_supports_unborn_head_large_untracked_and_concurrent_edits() {
    // 1. Unborn HEAD (initial commit): CheckoutChangeObserver and queue staged commit succeed.
    let (_temp_unborn, unborn_root) = temp_utf8_dir();
    crate::git::run_git_checked_at(&unborn_root, ["init"]).unwrap();
    crate::git::run_git_checked_at(&unborn_root, ["config", "user.email", "test@example.com"])
        .unwrap();
    crate::git::run_git_checked_at(&unborn_root, ["config", "user.name", "Test User"]).unwrap();
    fs::write(unborn_root.join("init.txt"), "initial\n").unwrap();
    crate::git::run_git_checked_at(&unborn_root, ["add", "init.txt"]).unwrap();
    let observer = crate::task_runner::CheckoutChangeObserver::capture(&unborn_root).unwrap();
    assert_eq!(
        observer
            .detect_warning("Commit message generation")
            .unwrap(),
        None
    );
    enqueue_git_command(
        &unborn_root,
        vec!["add".to_owned(), "init.txt".to_owned()],
        true,
    )
    .unwrap();
    let report = QueueExecutor::new(
        unborn_root.clone(),
        commit_message_adapters("Initial commit", None),
    )
    .drain()
    .await
    .unwrap();
    assert!(report.blocked.is_none(), "{report:?}");
    let subject = crate::git::run_git_at(&unborn_root, ["log", "-1", "--format=%s"]).unwrap();
    assert_eq!(subject.trim(), "Initial commit");

    // 2. >24 KiB of unrelated untracked path names do not block committing one selected file.
    let (_temp_many, many_root) = temp_git_repo();
    let untracked_dir = many_root.join("untracked_bulk");
    fs::create_dir_all(&untracked_dir).unwrap();
    let mut total_path_bytes = 0usize;
    let mut idx = 0usize;
    while total_path_bytes <= 25 * 1024 {
        let rel = format!("untracked_bulk/unrelated_file_name_padding_{idx:04}.txt");
        total_path_bytes += rel.len() + 1;
        fs::write(many_root.join(&rel), "x").unwrap();
        idx += 1;
    }
    fs::write(many_root.join("README.md"), "updated tracked\n").unwrap();
    enqueue_selected_paths_commit(&many_root, vec!["README.md".to_owned()]).unwrap();
    let report = QueueExecutor::new(
        many_root.clone(),
        commit_message_adapters("Update README with bulk untracked", None),
    )
    .drain()
    .await
    .unwrap();
    assert!(report.blocked.is_none(), "{report:?}");
    let committed =
        crate::git::run_git_at(&many_root, ["show", "--name-only", "--format=", "HEAD"]).unwrap();
    assert!(
        committed.lines().any(|line| line == "README.md"),
        "{committed}"
    );

    // 3. Concurrent edit during commit-message generation warns without resetting staged changes.
    let (_temp_edit, edit_root) = temp_git_repo();
    fs::write(edit_root.join("README.md"), "staged content\n").unwrap();
    fs::write(edit_root.join("unstaged_note.txt"), "keep me\n").unwrap();
    let item_id = enqueue_git_command(
        &edit_root,
        vec!["add".to_owned(), "README.md".to_owned()],
        true,
    )
    .unwrap();
    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "queue_commit_message".to_owned(),
        vec![FakeAction::json_with_effects(
            json!({"subject": "Keep staged changes", "body": null}),
            [crate::harness_adapters::FakeEffect::write_file(
                "concurrent.txt".to_owned(),
                "touched during generation\n".to_owned(),
            )],
        )],
    )]));
    let mut adapters = HarnessAdapterMap::new();
    adapters.insert(HarnessKind::Codex, fake);
    let report = QueueExecutor::new(edit_root.clone(), adapters)
        .drain()
        .await
        .unwrap();
    assert!(report.blocked.is_none(), "{report:?}");
    assert_eq!(
        fs::read_to_string(edit_root.join("unstaged_note.txt")).unwrap(),
        "keep me\n"
    );
    assert_eq!(
        fs::read_to_string(edit_root.join("concurrent.txt")).unwrap(),
        "touched during generation\n"
    );
    let log = fs::read_to_string(QueueStore::new(edit_root.clone()).log_path(item_id)).unwrap();
    assert!(
        log.contains("modified git-visible files in the live checkout"),
        "{log}"
    );
    let subject = crate::git::run_git_at(&edit_root, ["log", "-1", "--format=%s"]).unwrap();
    assert_eq!(subject.trim(), "Keep staged changes");
}
