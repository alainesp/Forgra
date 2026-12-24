use super::*;

#[test]
fn dashboard_git_tool_step_uses_commit_message_audit_cost() {
    let (_temp, root) = temp_root();
    init_git_repo(&root);
    let usage = StepUsageMetrics {
        tokens_read: 1_000_000,
        ..StepUsageMetrics::default()
    };
    let mut metadata = TaskMetadata::new(
        "git audit cost",
        root.clone(),
        Some(WorkflowInput {
            user_prompt: "render git audit cost".to_owned(),
            target: root.clone(),
            input: None,
            image_attachments: Vec::new(),
        }),
        TaskKind::Workflow,
        1,
    );
    metadata.status = TaskStatus::Completed;
    metadata.steps = vec![dashboard_priced_step("git", None, "gpt-5.3-codex", usage)];
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    store
        .write_harness_invocations(
            "git",
            &[dashboard_harness_invocation_audit(
                "git",
                1,
                HarnessInvocationStatus::Completed,
                "gpt-5.3-codex",
                usage,
            )],
        )
        .unwrap();
    let mut app = test_app(root);
    app.icon_mode = IconMode::Ascii;
    app.recent_tasks = vec![RecentTask {
        metadata: store.read_metadata().unwrap(),
        task_dir: store.root().to_path_buf(),
    }];

    let buffer = render_to_buffer(&mut app, 120, 28);
    let git = text_position(&buffer, "+ git").unwrap();
    let cost = text_position_in_row(&buffer, "~$1.75", git.1 + 1).unwrap();

    assert_eq!(cost.0, git.0 + 2);
    assert_eq!(cost.1, git.1 + 1);
}

#[test]
fn dashboard_git_tool_step_sums_mixed_invocation_audit_costs() {
    let (_temp, root) = temp_root();
    init_git_repo(&root);
    let conflict_usage = StepUsageMetrics {
        tokens_read: 1_000_000,
        ..StepUsageMetrics::default()
    };
    let commit_usage = StepUsageMetrics {
        tokens_read: 2_000_000,
        ..StepUsageMetrics::default()
    };
    let mut metadata = TaskMetadata::new(
        "git mixed audit cost",
        root.clone(),
        Some(WorkflowInput {
            user_prompt: "render mixed git audit cost".to_owned(),
            target: root.clone(),
            input: None,
            image_attachments: Vec::new(),
        }),
        TaskKind::Workflow,
        1,
    );
    metadata.status = TaskStatus::Completed;
    metadata.steps = vec![dashboard_priced_step(
        "git",
        None,
        "gpt-5.3-codex",
        StepUsageMetrics {
            tokens_read: 3_000_000,
            ..StepUsageMetrics::default()
        },
    )];
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    store
        .write_harness_invocations(
            "git",
            &[
                dashboard_harness_invocation_audit(
                    "git_conflict_resolution",
                    1,
                    HarnessInvocationStatus::Failed,
                    "gpt-5.3-codex",
                    conflict_usage,
                ),
                dashboard_harness_invocation_audit(
                    "git",
                    2,
                    HarnessInvocationStatus::Completed,
                    "gpt-5.3-codex",
                    commit_usage,
                ),
            ],
        )
        .unwrap();
    let mut app = test_app(root);
    app.icon_mode = IconMode::Ascii;
    app.recent_tasks = vec![RecentTask {
        metadata: store.read_metadata().unwrap(),
        task_dir: store.root().to_path_buf(),
    }];

    let buffer = render_to_buffer(&mut app, 120, 28);
    let git = text_position(&buffer, "+ git").unwrap();
    let cost = text_position_in_row(&buffer, "~$5.25", git.1 + 1).unwrap();

    assert_eq!(cost.0, git.0 + 2);
    assert_eq!(cost.1, git.1 + 1);
}

#[test]
fn dashboard_git_queued_task_delivery_does_not_create_queued_section() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    app.icon_mode = IconMode::Ascii;
    app.set_side_panel_visible(false);

    let pending_delivery = dashboard_recent_task(&root, "pending delivery", TaskStatus::Completed);
    let pending_delivery_id = pending_delivery.metadata.id;
    write_dashboard_final_patch(&pending_delivery);
    write_task_delivery_queue_item(&root, pending_delivery_id, QueueItemStatus::Pending);

    let applied = dashboard_recent_task(&root, "already applied", TaskStatus::Completed);
    let applied_id = applied.metadata.id;
    app.refresh_queue();
    app.recent_tasks = vec![pending_delivery, applied];

    let buffer = render_to_buffer(&mut app, 180, 32);
    let text = buffer_to_text(&buffer);
    let git_queued = text_position(&buffer, "GIT-QUEUED").expect("git queued status label");
    let git_heading = text_position(&buffer, "Git").expect("git heading");
    let done_heading = text_position(&buffer, "Done").expect("done heading");
    let pending_delivery_card = main_hit_with_scope(
        &app,
        TaskDetailHitScope::Dashboard,
        |kind| matches!(kind, MainContentHitKind::DashboardCard(TaskCardSelection::Recent(id)) if *id == pending_delivery_id),
    );
    let applied_card = main_hit_with_scope(
        &app,
        TaskDetailHitScope::Dashboard,
        |kind| matches!(kind, MainContentHitKind::DashboardCard(TaskCardSelection::Recent(id)) if *id == applied_id),
    );

    assert!(text.contains("GIT-QUEUED"), "{text}");
    assert_eq!(buffer[git_queued].fg, ThemePalette::default().success);
    assert!(!text.contains("Queued"), "{text}");
    assert!(!text.contains("Active"), "{text}");
    assert!(git_heading.1 < pending_delivery_card.area.y);
    assert!(pending_delivery_card.area.y < done_heading.1);
    assert!(done_heading.1 < applied_card.area.y);
}

#[test]
fn dashboard_git_queued_retry_run_preserves_warning_status_and_border() {
    let (_temp, root) = temp_root();
    let mut run = dashboard_recent_task(&root, "queued retry", TaskStatus::Completed);
    run.metadata.steps[0].attempts = 2;
    let task_id = run.metadata.id;
    write_dashboard_final_patch(&run);
    write_task_delivery_queue_item(&root, task_id, QueueItemStatus::Pending);
    let mut app = test_app(root);
    app.refresh_queue();
    app.recent_tasks = vec![run];

    let buffer = render_to_buffer(&mut app, 120, 28);
    let status = text_position(&buffer, "GIT-QUEUED").expect("queue status label");
    let card = main_hit_with_scope(
        &app,
        TaskDetailHitScope::Dashboard,
        |kind| matches!(kind, MainContentHitKind::DashboardCard(TaskCardSelection::Recent(id)) if *id == task_id),
    );

    assert_eq!(buffer[status].fg, app.palette.warning);
    assert_eq!(buffer[(card.area.x, card.area.y)].fg, app.palette.warning);
}

#[test]
fn dashboard_git_section_headings_order_hidden_sections_sticky_and_navigation() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    app.set_side_panel_visible(false);
    let queued = dashboard_recent_task(&root, "alpha waiting", TaskStatus::WaitingForDependencies);
    let active = dashboard_recent_task(&root, "beta working", TaskStatus::Running);
    let git = dashboard_recent_task(&root, "gamma delivering", TaskStatus::Completed);
    let git_id = git.metadata.id;
    write_dashboard_final_patch(&git);
    let git_item = write_task_delivery_queue_item(&root, git_id, QueueItemStatus::Pending);
    let mut favorite = dashboard_recent_task(&root, "delta pinned", TaskStatus::Completed);
    favorite.metadata.favorite = true;
    let done = dashboard_recent_task(&root, "epsilon finished", TaskStatus::Completed);
    let queued_id = queued.metadata.id;
    let active_id = active.metadata.id;
    let favorite_id = favorite.metadata.id;
    let done_id = done.metadata.id;
    app.recent_tasks = vec![queued, active, git, favorite, done];
    app.queue_items = vec![git_item];

    let buffer = render_to_buffer(&mut app, 40, 90);
    let text = buffer_to_text(&buffer);
    let rows = ["Queued", "Active", "Git", "Favorite", "Done"].map(|label| {
        text_position(&buffer, label)
            .unwrap_or_else(|| panic!("missing {label} heading: {text}"))
            .1
    });
    assert!(
        rows.windows(2).all(|pair| pair[0] < pair[1]),
        "{rows:?}: {text}"
    );
    assert_eq!(
        app.selected_task_card,
        Some(TaskCardSelection::Recent(queued_id))
    );
    for expected in [active_id, git_id, favorite_id, done_id] {
        app.move_dashboard_selection(1);
        assert_eq!(
            app.selected_task_card,
            Some(TaskCardSelection::Recent(expected))
        );
    }
    for expected in [favorite_id, git_id, active_id, queued_id] {
        app.move_dashboard_selection(-1);
        assert_eq!(
            app.selected_task_card,
            Some(TaskCardSelection::Recent(expected))
        );
    }

    let cards = app.dashboard_cards();
    let git_index = cards
        .iter()
        .position(|card| card.selection == TaskCardSelection::Recent(git_id))
        .expect("git card index");
    let git_row = app.dashboard_card_rows[git_index];
    app.selected_task_card = Some(TaskCardSelection::Recent(git_id));
    app.dashboard_scroll = git_row;
    let buffer = render_to_buffer(&mut app, 40, 24);
    let text = buffer_to_text(&buffer);
    let git_heading = text_position(&buffer, "Git").expect("sticky git heading");
    let git_card = main_hit_with_scope(
        &app,
        TaskDetailHitScope::Dashboard,
        |kind| matches!(kind, MainContentHitKind::DashboardCard(TaskCardSelection::Recent(id)) if *id == git_id),
    );
    assert!(git_heading.1 < git_card.area.y, "{text}");

    let mut only_git = test_app(root);
    only_git.set_side_panel_visible(false);
    only_git.recent_tasks = vec![app.recent_tasks[2].clone()];
    only_git.queue_items = app.queue_items.clone();
    let text = render_to_text(&mut only_git, 120, 30);
    assert!(text.contains("Git"), "{text}");
    for hidden in ["Queued", "Active", "Favorite", "Done"] {
        assert!(!text.contains(hidden), "{hidden}: {text}");
    }
}

#[test]
fn dashboard_git_section_tracks_delivery_states_and_transitions() {
    let (_temp, root) = temp_root();
    let mut run = dashboard_recent_task(&root, "delivery transitions", TaskStatus::Completed);
    run.metadata.favorite = true;
    let id = run.metadata.id;
    write_dashboard_final_patch(&run);
    let item = write_task_delivery_queue_item(&root, id, QueueItemStatus::Pending);
    let mut app = test_app(root.clone());
    app.set_side_panel_visible(false);
    app.recent_tasks = vec![run];
    app.queue_items = vec![item];
    project_fixture_tasks(&mut app);

    for (status, label) in [
        (QueueItemStatus::Pending, "GIT-QUEUED"),
        (QueueItemStatus::Running, "APPLYING"),
        (QueueItemStatus::Failed, "QUEUE-BLOCKED"),
        (QueueItemStatus::Blocked, "QUEUE-BLOCKED"),
        (QueueItemStatus::Conflict, "QUEUE-BLOCKED"),
        (QueueItemStatus::ConfirmationRequired, "QUEUE-BLOCKED"),
        (QueueItemStatus::WaitingForUser, "QUEUE-BLOCKED"),
        (QueueItemStatus::Interrupted, "QUEUE-BLOCKED"),
    ] {
        app.queue_items[0].status = status;
        let text = render_to_text(&mut app, 140, 30);
        assert!(text.contains("Git"), "{status:?}: {text}");
        assert!(text.contains(label), "{status:?}: {text}");
        assert!(!text.contains("Favorite"), "{status:?}: {text}");
        assert_eq!(dashboard_card_recent_ids(&app.dashboard_cards()), vec![id]);
    }

    app.queue_items[0].status = QueueItemStatus::Blocked;
    assert!(render_to_text(&mut app, 140, 30).contains("QUEUE-BLOCKED"));
    app.queue_items[0].status = QueueItemStatus::Pending;
    assert!(render_to_text(&mut app, 140, 30).contains("GIT-QUEUED"));

    app.queue_items[0].status = QueueItemStatus::Cancelled;
    let text = render_to_text(&mut app, 140, 30);
    assert!(!text.contains("Git"), "{text}");
    assert!(text.contains("Active"), "{text}");
    assert!(text.contains("COMMIT-READY"), "{text}");
    assert!(!text.contains("Favorite"), "{text}");

    app.queue_items[0].status = QueueItemStatus::Reworked;
    app.recent_tasks[0].metadata.status = TaskStatus::Running;
    let text = render_to_text(&mut app, 140, 30);
    assert!(!text.contains("Git"), "{text}");
    assert!(text.contains("Active"), "{text}");
    assert!(text.contains("RUNNING"), "{text}");

    app.recent_tasks[0].metadata.status = TaskStatus::Completed;
    app.queue_items[0].status = QueueItemStatus::Succeeded;
    mark_recent_task_committed(&mut app.recent_tasks[0]);
    let text = render_to_text(&mut app, 140, 30);
    assert!(!text.contains("Git"), "{text}");
    assert!(text.contains("Favorite"), "{text}");
    assert!(text.contains("COMMITTED"), "{text}");
    assert!(!text.contains("Done"), "{text}");
}

#[test]
fn dashboard_git_section_orders_by_queue_position_not_task_start_time() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    app.set_side_panel_visible(false);
    let now = OffsetDateTime::now_utc();
    let mut runs = Vec::new();
    let mut items = Vec::new();
    let mut ids = Vec::new();
    for (index, name) in ["task a", "task b", "task c"].into_iter().enumerate() {
        let mut run = dashboard_recent_task(&root, name, TaskStatus::Completed);
        let at = now - time::Duration::minutes(index as i64 * 10);
        set_dashboard_card_sort_times(&mut run, Some(at), at, at);
        set_dashboard_card_completion_time(&mut run, at);
        ids.push(run.metadata.id);
        write_dashboard_final_patch(&run);
        items.push(write_task_delivery_queue_item(
            &root,
            run.metadata.id,
            QueueItemStatus::Pending,
        ));
        runs.push(run);
    }
    app.recent_tasks = runs;
    app.queue_items = vec![items[2].clone(), items[0].clone(), items[1].clone()];

    let buffer = render_to_buffer(&mut app, 40, 60);
    assert!(buffer_to_text(&buffer).contains("GIT-QUEUED"));
    assert_eq!(
        dashboard_card_recent_ids(&app.dashboard_cards()),
        vec![ids[2], ids[0], ids[1]]
    );
    assert_eq!(
        dashboard_card_ids_in_visual_order(&app, TaskDetailHitScope::Dashboard),
        vec![ids[2], ids[0], ids[1]]
    );

    app.queue_items = vec![items[1].clone(), items[2].clone(), items[0].clone()];
    let _ = render_to_buffer(&mut app, 40, 60);
    assert_eq!(
        dashboard_card_recent_ids(&app.dashboard_cards()),
        vec![ids[1], ids[2], ids[0]]
    );
    assert_eq!(
        dashboard_card_ids_in_visual_order(&app, TaskDetailHitScope::Dashboard),
        vec![ids[1], ids[2], ids[0]]
    );
}

#[test]
fn dashboard_git_section_keeps_old_starred_and_extra_deliveries_outside_limit() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    app.set_side_panel_visible(false);
    let now = OffsetDateTime::now_utc();
    let old = now - time::Duration::hours(24);
    let mut recent = Vec::new();
    let mut items = Vec::new();
    let mut git_ids = Vec::new();
    for index in 0..30 {
        let mut run = dashboard_recent_task(
            &root,
            &format!("old delivery {index}"),
            TaskStatus::Completed,
        );
        if index == 7 {
            run.metadata.favorite = true;
        }
        let at = old + time::Duration::seconds(index);
        set_dashboard_card_sort_times(&mut run, Some(at), old, at);
        set_dashboard_card_completion_time(&mut run, at);
        write_dashboard_final_patch(&run);
        git_ids.push(run.metadata.id);
        items.push(write_task_delivery_queue_item(
            &root,
            run.metadata.id,
            QueueItemStatus::Pending,
        ));
        recent.push(run);
    }
    let mut done_ids = Vec::new();
    for index in 0..25 {
        let mut run = dashboard_recent_task(
            &root,
            &format!("recent done {index}"),
            TaskStatus::Completed,
        );
        let at = now - time::Duration::minutes(index);
        set_dashboard_card_sort_times(&mut run, Some(at), at, at);
        set_dashboard_card_completion_time(&mut run, at);
        done_ids.push(run.metadata.id);
        recent.push(run);
    }
    app.recent_tasks = recent;
    app.queue_items = items;

    let ids = dashboard_card_recent_ids(&app.dashboard_cards());
    assert_eq!(ids.len(), 54);
    assert_eq!(&ids[..30], &git_ids[..]);
    assert_eq!(done_ids.iter().filter(|id| ids.contains(id)).count(), 24);
    assert!(ids.contains(&git_ids[7]));
    assert!(app.archived_task_cards().is_empty());

    let mut only_starred = test_app(root);
    only_starred.set_side_panel_visible(false);
    only_starred.recent_tasks = vec![app.recent_tasks[7].clone()];
    only_starred.queue_items = app.queue_items[7..8].to_vec();
    let text = render_to_text(&mut only_starred, 140, 30);
    assert!(text.contains("Git"), "{text}");
    assert!(text.contains("GIT-QUEUED"), "{text}");
    assert!(!text.contains("Favorite"), "{text}");
}

#[test]
fn dashboard_git_section_folds_groups_and_keeps_delivery_actions() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, _) = test_app_with_channels(root.clone());
    app.set_side_panel_visible(false);
    let (parent, first, second) = dashboard_subtask_group_tasks(
        &root,
        TaskStatus::Completed,
        TaskStatus::Completed,
        TaskStatus::Completed,
    );
    let parent_id = parent.metadata.id;
    write_dashboard_final_patch(&parent);
    let item = write_task_delivery_queue_item(&root, parent_id, QueueItemStatus::Pending);
    let item_id = item.id;
    app.recent_tasks = vec![parent, first, second];
    app.queue_items = vec![item];
    project_fixture_tasks(&mut app);

    for (status, label) in [
        (QueueItemStatus::Pending, "GIT-QUEUED"),
        (QueueItemStatus::Running, "APPLYING"),
        (QueueItemStatus::Conflict, "QUEUE-BLOCKED"),
    ] {
        app.queue_items[0].status = status;
        let text = render_to_text(&mut app, 180, 32);
        assert!(text.contains(label), "{status:?}: {text}");
        assert!(text.contains("Parent task"), "{status:?}: {text}");
        assert!(text.contains("3/3"), "{status:?}: {text}");
        assert!(text.contains("current"), "{status:?}: {text}");
        assert!(!text.contains("COMMITTED"), "{status:?}: {text}");
        assert_eq!(
            dashboard_card_recent_ids(&app.dashboard_cards()),
            vec![parent_id]
        );
    }

    app.queue_items[0].status = QueueItemStatus::Conflict;
    let _ = render_to_buffer(&mut app, 180, 32);
    main_hit_with_scope(&app, TaskDetailHitScope::Dashboard, |kind| {
        matches!(
            kind,
            MainContentHitKind::DashboardAction {
                selection: TaskCardSelection::Recent(id),
                action: DashboardCardAction::Queue,
            } if *id == parent_id
        )
    });
    main_hit_with_scope(&app, TaskDetailHitScope::Dashboard, |kind| {
        matches!(
            kind,
            MainContentHitKind::DashboardAction {
                action: DashboardCardAction::Fix(origin),
                ..
            } if origin.source == parent_id
        )
    });

    drive_core_tab_key(
        &mut app,
        MainView::Dashboard,
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
    );
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Task(tab)) if tab.task_id == parent_id
    ));

    app.activate_dashboard_card_action(
        TaskCardSelection::Recent(parent_id),
        DashboardCardAction::Queue,
        &app_tx,
    );
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Core(MainView::Queue))
    ));
    assert_eq!(app.queue_items[app.selected_queue_item].id, item_id);

    drive_core_tab_key(
        &mut app,
        MainView::Dashboard,
        KeyEvent::new(KeyCode::Char('o'), KeyModifiers::NONE),
        &app_tx,
    );
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Core(MainView::Queue))
    ));
    assert_eq!(app.queue_items[app.selected_queue_item].id, item_id);
}

#[test]
fn dashboard_git_section_renders_without_io_across_lightweight_queue_refreshes() {
    let (_temp, root) = temp_git_root();
    let run = dashboard_recent_task(&root, "cold warm delivery", TaskStatus::Completed);
    let id = run.metadata.id;
    write_dashboard_final_patch(&run);
    let item = write_task_delivery_queue_item(&root, id, QueueItemStatus::Pending);
    let mut app = test_app(root.clone());
    app.set_side_panel_visible(false);
    app.recent_tasks = vec![run];
    app.queue_items = vec![item.clone()];

    let assert_render = |app: &mut TuiApp, label: &str| {
        let _guard = super::super::guarded_fs::forbid_io();
        for _ in 0..2 {
            let text = render_to_text(app, 140, 30);
            assert!(text.contains("Git"), "{label}: {text}");
            assert!(text.contains(label), "{label}: {text}");
        }
    };
    assert_render(&mut app, "GIT-QUEUED");

    update_task_delivery_queue_item_status(&root, item.id, QueueItemStatus::Running);
    app.refresh_queue_lightweight();
    assert_render(&mut app, "APPLYING");

    let mut blocked =
        update_task_delivery_queue_item_status(&root, item.id, QueueItemStatus::Conflict);
    blocked.error = Some("apply conflicted".to_owned());
    QueueStore::new(root.clone()).write_item(&blocked).unwrap();
    app.refresh_queue_lightweight();
    assert_render(&mut app, "QUEUE-BLOCKED");
}

#[test]
fn git_file_status_diff_labels_are_status_metadata() {
    let palette = ThemePalette::default();
    for (status, group_title, label, color, bold) in [
        (
            GitFileStatus::Staged,
            "Staged",
            "staged",
            palette.success,
            false,
        ),
        (
            GitFileStatus::Unstaged,
            "Unstaged",
            "unstaged",
            palette.warning,
            false,
        ),
        (
            GitFileStatus::Untracked,
            "Untracked",
            "untracked",
            palette.accent,
            false,
        ),
        (
            GitFileStatus::Renamed,
            "Renamed",
            "renamed",
            palette.renamed,
            false,
        ),
        (
            GitFileStatus::Deleted,
            "Deleted",
            "deleted",
            palette.error,
            false,
        ),
        (
            GitFileStatus::Conflict,
            "Conflicts",
            "conflict",
            palette.error,
            true,
        ),
    ] {
        let style = git_status_style(Some(status), palette);
        assert_eq!(status.group_title(), group_title);
        assert_eq!(status.diff_label(), label);
        assert_eq!(style.fg, Some(color));
        assert_eq!(style.add_modifier.contains(Modifier::BOLD), bold);
    }
}

#[test]
fn commit_message_checkpoint_matches_git_preview_title_and_body() {
    let expected_body = "Fix issue\n\nDetails\nSecond line";
    let (_temp, root) = temp_root();
    let run = waiting_question_task_with_id(
        &root,
        None,
        "checkpoint",
        "git",
        "Step completed. Continue, retry, or stop the workflow.",
        UserQuestionPresentation::Checkpoint {
            step: "git".to_owned(),
        },
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    write_json(
        step_artifact_path(&run, "git"),
        &json!({"subject": "Fix issue", "body": "Details\nSecond line"}),
    )
    .unwrap();
    let question_path = pending_question_path(&run, "git");
    let mut question: serde_json::Value = read_json(&question_path).unwrap();
    question["output_schema"] = json!({
        "title": "CommitMessage",
        "type": "object"
    });
    write_json(&question_path, &question).unwrap();

    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
    let buffer = render_to_buffer(&mut app, 120, 30);
    let text = buffer_to_text(&buffer);
    assert!(text.contains("Git Commit Message"), "{text}");
    assert!(text.contains("Fix issue"), "{text}");
    assert!(!text.contains('{'), "{text}");
    assert!(!text.contains("}"), "{text}");
    assert!(!text.contains("\"subject\""), "{text}");
    assert!(!text.contains("\"body\""), "{text}");
    let body_area = app
        .layout
        .approval_body_hit
        .as_ref()
        .expect("checkpoint body")
        .text_area;
    let (x, y) = text_position_in_area(&buffer, body_area, "Fix issue").expect("subject");
    assert!(buffer[(x, y)].modifier.contains(Modifier::BOLD));
    let (body_x, body_y) = text_position_in_area(&buffer, body_area, "Details").expect("body");
    assert!(!buffer[(body_x, body_y)].modifier.contains(Modifier::BOLD));
    assert_eq!(body_y, y + 2);

    app.handle_key(ctrl_key('a'), &app_tx, &log_tx).unwrap();
    app.handle_key(ctrl_key('c'), &app_tx, &log_tx).unwrap();
    let checkpoint_copy = take_test_clipboard_text().expect("checkpoint body copy");
    assert_eq!(checkpoint_copy, expected_body);

    let (_preview_temp, preview_root) = temp_root();
    let (preview_run, _) = single_artifact_recent_task(
        &preview_root,
        "git",
        "output.json",
        &json!({"subject": "Fix issue", "body": "Details\nSecond line"}).to_string(),
    );
    let (mut preview_app, preview_tx, preview_logs) = test_app_with_channels(preview_root);
    preview_app.show_step_preview(CompletionResultDialog::for_step(
        &preview_run,
        "git",
        Some(&preview_run.metadata.step_executions[0]),
        None,
    ));
    let preview_text = render_to_text(&mut preview_app, 120, 30);
    assert!(
        preview_text.contains("Git Commit Message"),
        "{preview_text}"
    );
    preview_app
        .handle_key(ctrl_key('a'), &preview_tx, &preview_logs)
        .unwrap();
    preview_app
        .handle_key(ctrl_key('c'), &preview_tx, &preview_logs)
        .unwrap();
    assert_eq!(take_test_clipboard_text().as_deref(), Some(expected_body));
    assert_eq!(checkpoint_copy, expected_body);
}

#[test]
fn stopped_git_commit_message_checkpoint_uses_saved_graph_schema() {
    let (_temp, root) = temp_root();
    let run = blocked_commit_message_checkpoint_task(&root, "git");
    let (mut app, app_tx, _log_tx) = test_app_with_channels(root);
    app.recent_tasks = vec![run.clone()];
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
    app.resume_selected_dashboard_task(&app_tx);

    let buffer = render_to_buffer(&mut app, 120, 30);
    let text = buffer_to_text(&buffer);
    assert!(text.contains("Git Commit Message"), "{text}");
    assert!(text.contains("Fix issue"), "{text}");
    assert!(text.contains("Details"), "{text}");
    assert!(text.contains("Second line"), "{text}");
    assert!(!text.contains('{'), "{text}");
    assert!(!text.contains("}"), "{text}");
    let body_area = app
        .layout
        .approval_body_hit
        .as_ref()
        .expect("checkpoint body")
        .text_area;
    let (x, y) = text_position_in_area(&buffer, body_area, "Fix issue").expect("subject");
    assert!(buffer[(x, y)].modifier.contains(Modifier::BOLD));
    let (body_x, body_y) = text_position_in_area(&buffer, body_area, "Details").expect("body");
    assert!(!buffer[(body_x, body_y)].modifier.contains(Modifier::BOLD));
    assert_eq!(body_y, y + 2);
}

#[test]
fn non_git_commit_message_checkpoint_uses_saved_output_schema() {
    let (_temp, root) = temp_root();
    let run = waiting_question_task_with_id(
        &root,
        None,
        "checkpoint",
        "deliver",
        "Step completed. Continue, retry, or stop the workflow.",
        UserQuestionPresentation::Checkpoint {
            step: "deliver".to_owned(),
        },
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    write_json(
        step_artifact_path(&run, "deliver"),
        &json!({"subject": "Deliver change", "body": "Ship the result"}),
    )
    .unwrap();
    let mut metadata = run.metadata;
    let step = Step::harness::<CommitMessage>(
        "deliver",
        HarnessKind::FakeCodex,
        "deliver",
        Vec::new(),
        StepMode::ReadOnly,
        Duration::from_secs(1),
        PermissionPosture::ReadOnly,
    )
    .unwrap();
    metadata.set_test_graph(WorkflowGraph::new(vec![step]).unwrap());
    let store = ArtifactStore::find_from(&root, metadata.id).unwrap();
    store.replace_metadata(&metadata).unwrap();

    let (mut app, _app_tx, _log_tx) = test_app_with_channels(root);
    app.selected_task_card = Some(TaskCardSelection::Recent(metadata.id));
    let buffer = render_to_buffer(&mut app, 120, 30);
    let text = buffer_to_text(&buffer);
    assert!(text.contains("Git Commit Message"), "{text}");
    assert!(text.contains("Deliver change"), "{text}");
    assert!(text.contains("Ship the result"), "{text}");
    assert!(!text.contains('{'), "{text}");
    assert!(!text.contains("\"subject\""), "{text}");
    let body_area = app
        .layout
        .approval_body_hit
        .as_ref()
        .expect("checkpoint body")
        .text_area;
    let (x, y) = text_position_in_area(&buffer, body_area, "Deliver change").expect("subject");
    assert!(buffer[(x, y)].modifier.contains(Modifier::BOLD));
}

#[test]
fn implementation_checkpoint_view_diffs_shortcut_opens_agent_worktree_tabs() {
    let (_temp, root) = temp_git_root();
    let mut run = implementation_checkpoint_task(&root, &["tracked.txt", "new.txt", "tracked.txt"]);
    let (store, worktree) = attach_implementation_worktree(&root, &mut run);
    fs::write(worktree.join("tracked.txt"), "changed\n").unwrap();
    fs::write(worktree.join("new.txt"), "new\n").unwrap();

    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
    app.handle_key(
        KeyEvent::new(KeyCode::Char('v'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    let diff_tabs = app
        .tabs
        .iter()
        .filter_map(|tab| match &tab.kind {
            MainTabKind::GitDiff(diff) => Some(diff),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(diff_tabs.len(), 2);
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::GitDiff(GitDiffTab {
            target: GitDiffTarget::AgentWorktree(target),
            ..
        })) if target.path == "tracked.txt"
    ));
    finish_diff_loads(&mut app);
    let document = match active_tab_kind(&app) {
        Some(MainTabKind::GitDiff(GitDiffTab {
            content: GitDiffContent::Diff(document),
            ..
        })) => document,
        other => panic!("expected active agent diff tab, got {other:?}"),
    };
    assert_eq!(document.left_title, "HEAD:tracked.txt");
    assert!(document.right_title.starts_with("snapshot implement #"));
    assert_side_text(document, DiffSideForTest::Left, &["base"]);
    assert_side_text(document, DiffSideForTest::Right, &["changed"]);

    let metadata = store.read_metadata().unwrap();
    assert_eq!(metadata.status, TaskStatus::WaitingForUser);
    assert_eq!(
        metadata.step("implement").unwrap().status,
        StepStatus::WaitingForUser
    );
    assert!(store.question_path("implement").exists());

    let state = capture_tui_state(&app);
    assert!(
        !state
            .tabs
            .iter()
            .any(|tab| matches!(tab.kind, WorkspaceTabKindState::GitDiff { .. }))
    );
}

#[tokio::test]
async fn dashboard_resume_git_conflict_blocked_run_enqueues_without_confirmation() {
    let (_temp, root) = temp_root();
    let run = reworkable_git_conflict_blocked_task(&root);
    let task_id = run.metadata.id;
    let (mut app, app_tx, _) = test_app_with_channels(root.clone());
    app.max_active_tasks = 0;
    app.recent_tasks = vec![run];
    app.selected_task_card = Some(TaskCardSelection::Recent(task_id));

    app.resume_selected_dashboard_task(&app_tx);

    assert!(app.confirmation.is_none());
    assert!(app.error_message.is_none());
    assert_eq!(
        app.status_message.as_deref(),
        Some(format!("queued resume {task_id}").as_str())
    );
    let active = app
        .active_tasks
        .values()
        .find(|active| {
            active.task_id == Some(task_id)
                && active.phase == super::super::scheduler::ActiveTaskPhase::Queued
        })
        .expect("queued resume");
    assert!(active.detached);
    assert_eq!(active.tab_id, None);
    let store = ArtifactStore::open(&root, task_id).unwrap();
    assert_eq!(store.read_metadata().unwrap().status, TaskStatus::Queued);
}

#[test]
fn nested_git_directory_preserves_launch_dir_and_repo_state() {
    let (_temp, root) = temp_git_root();
    let nested = root.join("src/nested");
    fs::create_dir_all(&nested).unwrap();
    write_tui_config(&root, r#"{"icons":"ascii"}"#);
    write_task(
        &root,
        "repo-state-run",
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    let queue_item = test_queue_item("repo-state-queue");
    QueueStore::new(root.clone())
        .write_item(&queue_item)
        .unwrap();

    let app = test_app(nested.clone());

    assert_eq!(
        fs::canonicalize(app.base_dir.as_std_path()).unwrap(),
        fs::canonicalize(nested.as_std_path()).unwrap()
    );
    assert_eq!(
        fs::canonicalize(app.state_dir.as_std_path()).unwrap(),
        fs::canonicalize(root.as_std_path()).unwrap()
    );
    assert_eq!(
        app.git_dir
            .as_ref()
            .map(|path| fs::canonicalize(path.as_std_path()).unwrap()),
        Some(fs::canonicalize(root.as_std_path()).unwrap())
    );
    assert_eq!(app.explorer.root, app.base_dir);
    assert_eq!(app.target_input, app.base_dir.to_string());
    assert_eq!(app.icon_mode, IconMode::Ascii);
    assert!(
        app.recent_tasks
            .iter()
            .any(|run| run.metadata.workflow_id == "repo-state-run")
    );
    assert!(app.queue_items.iter().any(|item| item.id == queue_item.id));
}

#[test]
fn nested_pooled_worktree_directory_uses_owner_state_and_worktree_git_root() {
    let (_temp, root) = temp_git_root();
    let repo = GitRepo::require(&root).unwrap();
    let worktree = repo
        .acquire_pooled_worktree(uuid::Uuid::new_v4(), "implement")
        .unwrap();
    let nested = worktree.join("src/nested");
    fs::create_dir_all(&nested).unwrap();
    write_tui_config(&root, r#"{"icons":"ascii"}"#);
    write_task(
        &root,
        "owner-state-run",
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    let queue_item = test_queue_item("owner-state-queue");
    QueueStore::new(root.clone())
        .write_item(&queue_item)
        .unwrap();

    let app = test_app(nested.clone());

    assert_same_path(&app.base_dir, &nested);
    assert_same_path(&app.state_dir, &root);
    assert_eq!(
        app.git_dir
            .as_deref()
            .map(|path| { fs::canonicalize(path.as_std_path()).unwrap() }),
        Some(fs::canonicalize(worktree.as_std_path()).unwrap())
    );
    assert_eq!(app.explorer.root, app.base_dir);
    assert_eq!(app.target_input, app.base_dir.to_string());
    assert_eq!(app.icon_mode, IconMode::Ascii);
    assert!(
        app.recent_tasks
            .iter()
            .any(|run| run.metadata.workflow_id == "owner-state-run")
    );
    assert!(app.queue_items.iter().any(|item| item.id == queue_item.id));
}

#[test]
fn task_output_actions_open_artifacts_folder_by_mouse_and_keyboard_when_worktree_exists() {
    let (_temp, root) = temp_root();
    take_test_opened_artifacts_folder();
    let (mut run, _) = single_artifact_recent_task(&root, "data", "artifacts/data.json", "raw\n");
    let _worktree = retain_step_worktree(&mut run, &root, "data");
    let task_id = run.metadata.id;
    let artifacts_dir = canonical_file_manager_dir(&run.task_dir.join("01-data")).unwrap();
    let (app_tx, _) = test_channels();
    let mut app = test_app(root);
    app.recent_tasks = vec![run];
    app.open_task_tab(task_id);
    render_to_text(&mut app, 130, 18);

    let folder = task_output_action_hit(&app, TaskOutputAction::OpenArtifactsFolder);
    assert!(folder.enabled);
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        folder.area.x,
        folder.area.y,
    ));
    assert_eq!(
        take_test_opened_artifacts_folder(),
        Some(artifacts_dir.clone())
    );
    assert_eq!(
        app.status_message.as_deref(),
        Some("opened artifacts folder")
    );

    app.handle_tabbed_task_details_key(
        KeyEvent::new(KeyCode::Char('o'), KeyModifiers::NONE),
        &app_tx,
    );
    assert_eq!(take_test_opened_artifacts_folder(), Some(artifacts_dir));
    assert_eq!(
        app.status_message.as_deref(),
        Some("opened artifacts folder")
    );
}

#[test]
fn task_output_actions_open_artifacts_folder_when_worktree_missing() {
    let (_temp, root) = temp_root();
    take_test_opened_artifacts_folder();
    let (mut run, _) = single_artifact_recent_task(&root, "data", "artifacts/data.json", "raw\n");
    run.metadata.steps[0].worktree = Some(root.join("missing-worktree"));
    let artifacts_dir = canonical_file_manager_dir(&run.task_dir.join("01-data")).unwrap();
    let task_id = run.metadata.id;
    let (app_tx, _) = test_channels();
    let mut app = test_app(root);
    app.recent_tasks = vec![run];
    app.open_task_tab(task_id);
    render_to_text(&mut app, 130, 18);

    app.handle_tabbed_task_details_key(
        KeyEvent::new(KeyCode::Char('o'), KeyModifiers::NONE),
        &app_tx,
    );
    assert_eq!(take_test_opened_artifacts_folder(), Some(artifacts_dir));
    assert_eq!(
        app.status_message.as_deref(),
        Some("opened artifacts folder")
    );
}

#[test]
fn task_output_actions_disable_folder_without_artifacts_even_with_worktree() {
    let (_temp, root) = temp_root();
    take_test_opened_artifacts_folder();
    let worktree = root.join("existing-worktree");
    fs::create_dir_all(&worktree).unwrap();
    let mut metadata = TaskMetadata::new("test", root.clone(), None, TaskKind::Workflow, 1);
    metadata.status = TaskStatus::Completed;
    metadata.steps = vec![StepTaskMetadata {
        id: "data".to_owned(),
        harness: Some(HarnessKind::FakeCodex),
        mode: StepMode::ReadOnly,
        status: StepStatus::Completed,
        pending_question: None,
        attempts: 1,
        worktree: Some(worktree),
        artifact: None,
        patch: None,
        auxiliary_artifacts: Vec::new(),
        warnings: Vec::new(),
        latest_harness_invocation: None,
        usage: crate::artifacts::StepUsageMetrics::default(),
        request_usage: Vec::new(),
        eta_threshold_reached: false,
        explanation_usage: Vec::new(),
        retry_state: Default::default(),
        error: None,
        accumulated_elapsed_ms: 0,
        started_at: None,
        completed_at: None,
    }];
    record_test_step_executions(&mut metadata);
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    let task_id = metadata.id;
    let mut app = test_app(root);
    app.recent_tasks = vec![RecentTask {
        metadata,
        task_dir: store.root().to_path_buf(),
    }];
    app.open_task_tab(task_id);
    render_to_text(&mut app, 130, 18);

    let folder = task_output_action_hit(&app, TaskOutputAction::OpenArtifactsFolder);
    assert!(!folder.enabled);
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        folder.area.x,
        folder.area.y,
    ));
    assert!(take_test_opened_artifacts_folder().is_none());
    assert!(app.status_message.is_none());
    assert!(app.error_message.is_none());
}

#[test]
fn custom_footer_fields_do_not_append_worktrees() {
    let (_temp, root) = temp_root();
    write_tui_config(&root, r#"{"footer":{"fields":["workspace"]}}"#);
    let mut app = test_app(root);

    let text = render_to_text(&mut app, 80, 10);
    let footer = text.lines().nth(9).unwrap();

    assert!(footer.contains(&workspace_name(&app.base_dir)));
    assert!(!footer.contains("worktrees"));
    assert_eq!(app.footer_config.fields, [FooterField::Workspace]);
    assert!(app.footer_config.right_fields.is_empty());
}

#[test]
fn footer_worktree_status_counts_retained_leased_and_idle_slots() {
    let (_temp, root) = temp_root();
    assert_eq!(forgra_worktree_counts(&root), WorktreeCounts::default());

    let running_run = uuid::Uuid::new_v4();
    let completed_run = uuid::Uuid::new_v4();
    let stale_run = uuid::Uuid::new_v4();
    write_task_with_id(&root, running_run, "running", TaskStatus::Running);
    write_task_with_id(&root, completed_run, "completed", TaskStatus::Completed);
    let worktrees_root = forgra_root(&root).join("worktrees");
    fs::create_dir_all(
        worktrees_root
            .join(running_run.to_string())
            .join("implement"),
    )
    .unwrap();
    fs::create_dir_all(
        worktrees_root
            .join(completed_run.to_string())
            .join("review"),
    )
    .unwrap();
    fs::create_dir_all(worktrees_root.join("not-a-run").join("ignored")).unwrap();
    write_pool_slot(&root, "leased-by-metadata", Some(running_run), None);
    write_pool_slot(&root, "leased-by-file", None, Some(running_run));
    write_pool_slot(&root, "stale-owner", Some(stale_run), None);
    write_pool_slot(&root, "idle-slot", None, None);
    fs::write(
        worktree_pool_root(&root).join("orphan-metadata.json"),
        serde_json::json!({
            "id": "orphan-metadata",
            "owner": {
                "task_id": stale_run,
                "step_id": "implement"
            },
        })
        .to_string(),
    )
    .unwrap();
    fs::write(
        worktree_pool_root(&root).join("orphan-lease.lease"),
        serde_json::json!({
            "task_id": stale_run,
            "step_id": "implement"
        })
        .to_string(),
    )
    .unwrap();

    let counts = forgra_worktree_counts(&root);
    assert_eq!(
        counts,
        WorktreeCounts {
            active: 3,
            idle: 1,
            retained: 2
        }
    );

    let app = test_app(root);
    let footer = app.footer_field(FooterField::Worktrees).unwrap();
    assert_eq!(footer, ("worktrees 5/6".to_owned(), FooterTone::Warning));
}

#[test]
fn footer_worktree_status_displays_stale_retained_worktree() {
    let (_temp, root) = temp_root();
    let stale_run = uuid::Uuid::new_v4();
    fs::create_dir_all(
        forgra_root(&root)
            .join("worktrees")
            .join(stale_run.to_string())
            .join("implement"),
    )
    .unwrap();

    assert_eq!(
        forgra_worktree_counts(&root),
        WorktreeCounts {
            active: 0,
            idle: 0,
            retained: 1
        }
    );
    let app = test_app(root);
    assert_eq!(
        app.footer_field(FooterField::Worktrees).unwrap(),
        ("worktrees 1/1".to_owned(), FooterTone::Warning)
    );
}

#[test]
fn footer_worktree_status_ignores_readonly_active_tasks_without_worktrees() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);

    seed_active_task_tab(&mut app, "readonly");

    assert_eq!(
        forgra_worktree_counts(&app.base_dir),
        WorktreeCounts::default()
    );
    assert_eq!(
        app.footer_field(FooterField::Worktrees).unwrap(),
        ("worktrees 0/0".to_owned(), FooterTone::Muted)
    );
}

#[test]
fn footer_worktree_status_suppresses_small_cached_idle_reclaimable_size() {
    let (_temp, root) = temp_root();
    write_pool_slot(&root, "idle-slot", None, None);
    let cache_file = worktree_pool_root(&root)
        .join("idle-slot")
        .join("target")
        .join("cache.bin");
    fs::create_dir_all(cache_file.parent().unwrap()).unwrap();
    fs::write(&cache_file, vec![1_u8; 2048]).unwrap();
    let mut app = test_app(root);
    app.refresh_project_state();

    assert_eq!(
        app.footer_field(FooterField::Worktrees).unwrap(),
        ("worktrees 0/1".to_owned(), FooterTone::Muted)
    );

    fs::write(&cache_file, vec![1_u8; 4096]).unwrap();
    assert_eq!(
        app.footer_field(FooterField::Worktrees).unwrap(),
        ("worktrees 0/1".to_owned(), FooterTone::Muted)
    );

    app.refresh_project_state();
    assert_eq!(
        app.footer_field(FooterField::Worktrees).unwrap(),
        ("worktrees 0/1".to_owned(), FooterTone::Muted)
    );
}

#[test]
fn footer_worktree_status_only_shows_idle_size_above_threshold() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    let threshold = 50_u64 * 1024 * 1024 * 1024;

    app.worktree_snapshot = WorktreeSnapshot {
        counts: WorktreeCounts {
            idle: 1,
            ..Default::default()
        },
        idle_reclaimable_bytes: Some(threshold),
    };
    assert_eq!(
        app.footer_field(FooterField::Worktrees).unwrap(),
        ("worktrees 0/1".to_owned(), FooterTone::Muted)
    );

    app.worktree_snapshot.idle_reclaimable_bytes = Some(threshold + 1);
    assert_eq!(
        app.footer_field(FooterField::Worktrees).unwrap(),
        ("worktrees 0/1 idle 50.0 GB".to_owned(), FooterTone::Muted)
    );
}

#[test]
fn worktree_footer_click_anchors_prune_confirmation_near_footer() {
    let (_temp, root) = temp_root();
    write_pool_slot(&root, "idle-slot", None, None);
    let mut app = test_app(root);
    app.refresh_project_state();
    render_to_buffer(&mut app, 100, 24);
    let footer_hit = app
        .layout
        .footer_field_hits
        .iter()
        .find(|hit| hit.field == FooterField::Worktrees)
        .copied()
        .expect("worktree footer hit");

    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        footer_hit.area.x,
        footer_hit.area.y,
    ));

    assert!(app.confirmation.is_some());
    assert_eq!(
        app.worktree_prune_confirmation_anchor,
        Some(footer_hit.area)
    );
    let buffer = render_to_buffer(&mut app, 100, 24);
    let footer_y = buffer.area.height.saturating_sub(1);
    let confirm = confirmation_button_hit(&app, ConfirmationButton::Confirm);
    let cancel = confirmation_button_hit(&app, ConfirmationButton::Cancel);
    assert!(confirm.area.y < footer_y);
    assert!(cancel.area.y < footer_y);
    let x = footer_hit.area.x + footer_hit.area.width / 2;
    assert_eq!(buffer_column_text(&buffer, footer_y - 2, x, 2), "││");

    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        cancel.area.x,
        cancel.area.y,
    ));

    assert!(app.confirmation.is_none());
    assert!(app.worktree_prune_confirmation_anchor.is_none());
}

#[tokio::test]
async fn worktree_footer_confirm_action_prunes_idle_pooled_slots() {
    let (_temp, root) = temp_git_root();
    let repo = crate::git::GitRepo::require(&root).unwrap();
    let task_id = uuid::Uuid::new_v4();
    let worktree = repo.acquire_pooled_worktree(task_id, "implement").unwrap();
    fs::create_dir_all(worktree.join("target")).unwrap();
    fs::write(worktree.join("target").join("cache.bin"), vec![1_u8; 1024]).unwrap();
    repo.release_pooled_worktree(&worktree, task_id, "implement")
        .unwrap();
    let mut app = test_app(root);
    app.refresh_project_state();

    app.confirm_prune_idle_worktrees();
    let (message, action) = app.confirmation.take().unwrap();
    assert!(message.contains("Prune 1 idle pooled worktree slot(s)"));
    assert!(message.contains("Active, waiting, retained, and per-task worktrees"));
    assert!(matches!(action, ConfirmAction::PruneIdleWorktrees));

    let (app_tx, mut app_rx) = mpsc::unbounded_channel();
    let (log_tx, _) = mpsc::unbounded_channel();
    app.execute_confirmed(action, &app_tx, &log_tx).unwrap();

    assert!(app.worktree_prune_pending);
    assert_eq!(
        app.status_message.as_deref(),
        Some("pruning idle worktrees...")
    );
    let message = tokio::time::timeout(Duration::from_secs(5), app_rx.recv())
        .await
        .expect("prune worker finished")
        .expect("prune worker message");
    if let TuiMessage::WorktreePruneFinished { result: Ok(report) } = &message {
        assert_eq!(report.slot_count, 1);
        assert_eq!(report.failed_count, 0);
        assert!(report.reclaimed_bytes >= 1024);
    } else {
        panic!("expected successful worktree prune message");
    }
    app.handle_tui_message(message);

    assert!(!worktree.exists());
    assert!(!app.worktree_prune_pending);
    assert_eq!(app.worktree_snapshot.counts.idle, 0);
    assert!(
        app.status_message
            .as_deref()
            .is_some_and(|message| message.contains("pruned 1 idle pooled worktree slot"))
    );
}

#[test]
fn worktree_prune_finished_reports_blocked_slots() {
    let (_temp, root) = temp_root();
    let blocked_path = root.join(".forgra/worktrees/pool/blocked-slot");
    let mut app = test_app(root);
    app.worktree_prune_pending = true;
    app.handle_tui_message(TuiMessage::WorktreePruneFinished {
        result: Ok(WorktreePruneReport {
            dry_run: false,
            slots: Vec::new(),
            slot_count: 0,
            reclaimed_bytes: 0,
            failures: vec![crate::git::WorktreePruneFailure {
                slot_id: "blocked-slot".to_owned(),
                path: blocked_path,
                error: "access denied".to_owned(),
            }],
            failed_count: 1,
        }),
    });

    assert!(!app.worktree_prune_pending);
    assert!(
        app.status_message
            .as_deref()
            .is_some_and(|message| message.contains("1 blocked"))
    );
    assert!(app.worktree_warning.as_deref().is_some_and(
        |message| message.contains("blocked-slot") && message.contains("access denied")
    ));
}

#[test]
fn null_git_preferences_preserve_saved_pull_request_delivery() {
    for git in [
        serde_json::Value::Null,
        json!({"remote_push_after_task_delivery": null}),
    ] {
        let (_temp, root) = temp_root();
        write_tui_config(
            &root,
            &json!({
                "git": git,
                "connectors": {"code_hosts": {"github": {
                    "provider": "github", "enabled": true, "pr_mode": "pull_request"
                }}}
            })
            .to_string(),
        );
        let app = test_app(root);
        assert!(!app.remote_push_after_task_delivery);
        assert_eq!(
            app.effective_workflow_git_delivery("ask"),
            TaskDeliveryOptions::pull_request()
        );
    }
}

#[test]
fn git_porcelain_is_grouped_for_display() {
    let status = parse_git_status_porcelain_z(
        b"## main...origin/main\0M  staged.rs\0 M unstaged.rs\0?? new.rs\0R  new.rs\0old.rs\0 D deleted.rs\0UU conflict.rs\0",
    );

    assert_eq!(status.branch.as_deref(), Some("main"));
    assert_eq!(
        status.groups.staged,
        [
            GitChangeEntry::new(GitFileStatus::Staged, "staged.rs"),
            GitChangeEntry::renamed(GitFileStatus::Staged, "new.rs", "old.rs"),
        ]
    );
    assert_eq!(
        status.groups.unstaged,
        [
            GitChangeEntry::new(GitFileStatus::Unstaged, "unstaged.rs"),
            GitChangeEntry::new(GitFileStatus::Unstaged, "deleted.rs"),
        ]
    );
    assert_eq!(
        status.groups.untracked,
        [GitChangeEntry::new(GitFileStatus::Untracked, "new.rs")]
    );
    assert_eq!(
        status.groups.conflicts,
        [GitChangeEntry::new(GitFileStatus::Conflict, "conflict.rs")]
    );

    let lines = git_panel_rows(&status)
        .iter()
        .map(GitPanelRow::text)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(lines.contains("Staged"));
    assert!(lines.contains("Unstaged"));
    assert!(lines.contains("Untracked"));
    assert!(!lines.contains("Renamed"));
    assert!(!lines.contains("Deleted"));
    assert_eq!(status.groups.changed_count(), 5);
    assert!(lines.contains("Conflicts"));
}

#[test]
fn git_porcelain_z_preserves_special_paths_and_escapes_labels_only() {
    let status = parse_git_status_porcelain_z(
        b"## feature/special\0 M file with space.txt\0R  new name with space.txt\0old name with space.txt\0?? literal -> marker.txt\0 M tab\tpath.txt\0 M line\npath.txt\0 M unit\x1fseparator.txt\0",
    );

    assert_eq!(status.branch.as_deref(), Some("feature/special"));
    assert!(
        status
            .groups
            .unstaged
            .iter()
            .any(|entry| { entry.path == "file with space.txt" && entry.old_path.is_none() })
    );
    assert!(
        status
            .groups
            .untracked
            .iter()
            .any(|entry| { entry.path == "literal -> marker.txt" && entry.old_path.is_none() })
    );
    assert!(status.groups.staged.iter().any(|entry| {
        entry.path == "new name with space.txt"
            && entry.old_path.as_deref() == Some("old name with space.txt")
    }));

    let lines = git_panel_rows(&status)
        .iter()
        .map(GitPanelRow::text)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(lines.contains("file with space.txt"));
    assert!(lines.contains("old name with space.txt -> new name with space.txt"));
    assert!(lines.contains("literal -> marker.txt"));
    assert!(lines.contains("tab\\tpath.txt"));
    assert!(lines.contains("line\\npath.txt"));
    assert!(lines.contains("unit\\x1fseparator.txt"));
}

#[test]
fn git_stash_list_parses_refs_and_subjects() {
    let stashes = parse_git_stash_list(concat!(
        "abc\x1fstash@{0}\x1fWIP on main: first\n",
        "def\x1fstash@{12}\x1fon feature: second\n",
        "abc\x1fnot-a-stash\x1fignored\n",
    ));

    assert_eq!(
        stashes,
        vec![
            GitStashEntry {
                oid: "abc".to_owned(),
                reference: "stash@{0}".to_owned(),
                index: 0,
                subject: "WIP on main: first".to_owned(),
            },
            GitStashEntry {
                oid: "def".to_owned(),
                reference: "stash@{12}".to_owned(),
                index: 12,
                subject: "on feature: second".to_owned(),
            },
        ]
    );
}

#[test]
fn git_history_parses_refs_and_graph_prefixes() {
    let refs = parse_git_history_refs(concat!(
        "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\x1f\x1frefs/heads/main\x1fmain\n",
        "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb\x1f\x1frefs/remotes/origin/main\x1forigin/main\n",
        "cccccccccccccccccccccccccccccccccccccccc\x1faaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\x1frefs/tags/v1\x1fv1\n",
        "dddddddddddddddddddddddddddddddddddddddd\x1f\x1frefs/remotes/origin/HEAD\x1forigin/HEAD\n",
        "malformed\n",
    ));
    let commits = parse_git_history_log(
        concat!(
            "* \x1faaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\x1faaaaaaa\x1fmain subject\n",
            "| * \x1fbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb\x1fbbbbbbb\x1fremote subject\n",
            "not a commit line\n",
        ),
        &refs,
        &BTreeMap::from([
            ("a".repeat(40), GitHistoryCommitStatus::LocalOnly),
            ("b".repeat(40), GitHistoryCommitStatus::UpstreamOnly),
        ]),
    );

    assert_eq!(commits.len(), 2);
    assert_eq!(commits[0].status, GitHistoryCommitStatus::LocalOnly);
    assert_eq!(
        commits[0]
            .refs
            .iter()
            .map(|reference| (&reference.name, reference.kind))
            .collect::<Vec<_>>(),
        vec![
            (&"main".to_owned(), GitHistoryRefKind::Local),
            (&"v1".to_owned(), GitHistoryRefKind::Tag),
        ]
    );
    assert!(
        commits[1]
            .refs
            .iter()
            .any(|reference| reference.kind == GitHistoryRefKind::Remote)
    );
    assert_eq!(commits[1].status, GitHistoryCommitStatus::UpstreamOnly);
    assert!(parse_git_history_refs("").is_empty());
}

#[test]
fn git_commit_file_status_z_preserves_paths_and_rename_order() {
    let files = parse_git_commit_file_status_z(
        b"M\0file with space.txt\0R100\0old name with space.txt\0new name with space.txt\0A\0literal -> marker.txt\0D\0tab\tgone.txt\0",
        "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        "aaaaaaa",
        Some("bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"),
        Some("bbbbbbb"),
    );

    assert_eq!(
        files
            .iter()
            .map(|file| (file.status, file.old_path.as_deref(), file.path.as_str()))
            .collect::<Vec<_>>(),
        vec![
            (GitCommitFileStatus::Modified, None, "file with space.txt"),
            (
                GitCommitFileStatus::Renamed,
                Some("old name with space.txt"),
                "new name with space.txt",
            ),
            (GitCommitFileStatus::Added, None, "literal -> marker.txt"),
            (GitCommitFileStatus::Deleted, None, "tab\tgone.txt"),
        ]
    );
    assert_eq!(
        files[1].display_path(),
        "old name with space.txt -> new name with space.txt"
    );
    assert_eq!(files[3].display_path(), "tab\\tgone.txt");
}

#[test]
fn git_history_splitter_defaults_and_persists_drag_changes() {
    let area = Rect {
        x: 0,
        y: 0,
        width: 40,
        height: 21,
    };
    let (status, splitter, history) = git_panel_split_areas(area, 50);
    assert_eq!(status.height, 10);
    assert_eq!(splitter.y, 10);
    assert_eq!(splitter.height, 0);
    assert_eq!(history.y, status.y.saturating_add(status.height));
    assert_eq!(history.y, splitter.y);
    assert_eq!(history.height, 11);

    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    app.reveal_side_panel(SidePanel::Git);
    let buffer = render_to_buffer(&mut app, 100, 24);
    let panel = app.layout.side_panel.unwrap();
    let x = panel.x + 2;
    let splitter_y = app.layout.git_history_splitter_y.unwrap();
    let history_border_text = buffer_row_text(&buffer, splitter_y, panel.x, panel.width);

    assert!(history_border_text.contains("History"));
    assert!(!history_border_text.chars().all(|ch| ch == ' '));

    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        x,
        splitter_y,
    ));
    app.handle_mouse_event(mouse(
        MouseEventKind::Drag(MouseButton::Left),
        x,
        splitter_y.saturating_add(3),
    ));
    app.handle_mouse_event(mouse(
        MouseEventKind::Up(MouseButton::Left),
        x,
        splitter_y.saturating_add(3),
    ));
    let (state, warning) = load_tui_state(&root);

    assert!(warning.is_none());
    assert_eq!(
        state.git_history_height_percent,
        Some(app.git_history_height_percent)
    );
}

#[test]
fn git_history_uses_head_when_upstream_is_missing() {
    let (_temp, root) = temp_git_root();

    let history = load_git_history(&root);
    let subjects = history
        .commits
        .iter()
        .map(|commit| commit.subject.as_str())
        .collect::<Vec<_>>();

    assert!(
        history.error.is_none(),
        "history error: {:?}",
        history.error
    );
    assert_eq!(subjects, vec!["initial"]);
}

#[test]
fn git_history_empty_repo_without_head_returns_empty_history() {
    let (_temp, root) = temp_root();
    init_git_repo(&root);

    let history = try_load_git_history(&root).unwrap();

    assert!(history.error.is_none());
    assert!(history.commits.is_empty());
}

#[test]
fn git_history_upstream_ancestor_commits_use_normal_text_color() {
    let (_temp, root) = temp_git_root();
    fs::write(root.join("tracked.txt"), "shared tip\n").unwrap();
    commit_all(&root, "shared upstream tip");
    let branch = update_origin_tracking_ref_to_head(&root);
    configure_origin_upstream(&root, &branch);
    fs::write(root.join("tracked.txt"), "local only\n").unwrap();
    commit_all(&root, "local only");

    let history = load_git_history(&root);

    assert!(
        history.error.is_none(),
        "history error: {:?}",
        history.error
    );
    let ancestor = history
        .commits
        .iter()
        .find(|commit| commit.subject == "initial")
        .unwrap();
    assert_eq!(ancestor.status, GitHistoryCommitStatus::Unmarked);
    let local = history
        .commits
        .iter()
        .find(|commit| commit.subject == "local only")
        .unwrap();
    assert_eq!(local.status, GitHistoryCommitStatus::LocalOnly);
}

#[test]
fn git_history_without_upstream_never_marks_ahead() {
    let (_temp, root) = temp_git_root();
    fs::write(root.join("tracked.txt"), "remote label tip\n").unwrap();
    commit_all(&root, "remote label tip");
    update_origin_tracking_ref_to_head(&root);
    fs::write(root.join("tracked.txt"), "local only\n").unwrap();
    commit_all(&root, "local only");

    let history = load_git_history(&root);

    assert!(
        history.error.is_none(),
        "history error: {:?}",
        history.error
    );
    let remote_tip = history
        .commits
        .iter()
        .find(|commit| commit.subject == "remote label tip")
        .unwrap();
    assert!(
        remote_tip
            .refs
            .iter()
            .any(|r| r.kind == GitHistoryRefKind::Remote)
    );
    assert!(
        history
            .commits
            .iter()
            .all(|c| c.status == GitHistoryCommitStatus::Unmarked)
    );
}

#[test]
fn git_history_caps_visible_commits_at_50() {
    let (_temp, root) = temp_git_root();
    for index in 0..60 {
        let message = format!("commit {index:02}");
        crate::git::run_git_status_at(&root, ["commit", "--allow-empty", "-m", message.as_str()])
            .unwrap();
    }

    let history = load_git_history(&root);

    assert!(
        history.error.is_none(),
        "history error: {:?}",
        history.error
    );
    assert_eq!(history.commits.len(), 50);
    assert!(
        history
            .commits
            .iter()
            .any(|commit| commit.subject == "commit 59")
    );
    assert!(
        !history
            .commits
            .iter()
            .any(|commit| commit.subject == "initial")
    );
}

#[test]
fn git_history_expand_caches_files_and_opens_committed_diff() {
    let (_temp, root) = temp_git_root();
    fs::write(root.join("tracked.txt"), "changed\n").unwrap();
    fs::write(root.join("new.txt"), "new\n").unwrap();
    fs::remove_file(root.join("delete_me.txt")).unwrap();
    crate::git::run_git_status_at(&root, ["mv", "rename_old.txt", "rename_new.txt"]).unwrap();
    commit_all(&root, "mixed changes");
    crate::git::run_git_status_at(&root, ["update-ref", "refs/remotes/origin/main", "HEAD"])
        .unwrap();
    let mut app = test_app(root);
    app.active_side_panel = SidePanel::Git;
    app.focus_pane = FocusPane::Side;
    app.git_panel_focus = GitPanelFocus::History;

    app.git_history_selected_line = app
        .git_history
        .commits
        .iter()
        .position(|commit| commit.subject == "mixed changes")
        .unwrap();
    app.activate_selected_git_history_row(false);
    finish_diff_loads(&mut app);
    let expanded = app.git_history_expanded_commit.clone().unwrap();
    let files = app.git_history_file_cache.get(&expanded).unwrap();
    assert!(
        files
            .iter()
            .any(|file| file.status == GitCommitFileStatus::Modified && file.path == "tracked.txt")
    );
    assert!(
        files
            .iter()
            .any(|file| file.status == GitCommitFileStatus::Added && file.path == "new.txt")
    );
    assert!(files.iter().any(|file| file.status == GitCommitFileStatus::Deleted && file.path == "delete_me.txt"));
    assert!(files.iter().any(|file| {
        file.status == GitCommitFileStatus::Renamed
            && file.old_path.as_deref() == Some("rename_old.txt")
            && file.path == "rename_new.txt"
    }));
    assert!(
        app.git_history
            .commits
            .iter()
            .find(|commit| commit.sha == expanded)
            .is_some_and(|c| c.refs.iter().any(|r| r.kind == GitHistoryRefKind::Remote))
    );

    app.git_history_selected_line += 1 + files
        .iter()
        .position(|file| file.path == "tracked.txt")
        .unwrap();
    app.activate_selected_git_history_row(true);

    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::GitDiff(diff))
            if matches!(&diff.target, GitDiffTarget::CommitFile(file) if file.path == "tracked.txt")
    ));
    finish_diff_loads(&mut app);
    let text = render_to_text(&mut app, 120, 24);
    assert!(text.contains("tracked.txt"));
    assert!(text.contains("base"));
    assert!(text.contains("changed"));
}

#[test]
fn git_history_committed_diff_opens_decoded_spaced_rename_path() {
    let (_temp, root) = temp_git_root();
    let old_path = "history old name.txt";
    let new_path = "history new name.txt";
    fs::write(root.join(old_path), "history rename\n").unwrap();
    crate::git::run_git_status_at(&root, ["add", old_path]).unwrap();
    commit_all(&root, "add history spaced source");
    crate::git::run_git_status_at(&root, ["mv", old_path, new_path]).unwrap();
    commit_all(&root, "rename spaced history file");
    let mut app = test_app(root);
    app.active_side_panel = SidePanel::Git;
    app.focus_pane = FocusPane::Side;
    app.git_panel_focus = GitPanelFocus::History;

    app.git_history_selected_line = app
        .git_history
        .commits
        .iter()
        .position(|commit| commit.subject == "rename spaced history file")
        .unwrap();
    app.activate_selected_git_history_row(false);
    finish_diff_loads(&mut app);
    let expanded = app.git_history_expanded_commit.clone().unwrap();
    let files = app.git_history_file_cache.get(&expanded).unwrap();
    assert!(files.iter().any(|file| {
        file.status == GitCommitFileStatus::Renamed
            && file.old_path.as_deref() == Some(old_path)
            && file.path == new_path
    }));

    app.git_history_selected_line +=
        1 + files.iter().position(|file| file.path == new_path).unwrap();
    app.activate_selected_git_history_row(true);

    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::GitDiff(diff))
            if matches!(
                &diff.target,
                GitDiffTarget::CommitFile(file)
                    if file.path == new_path && file.old_path.as_deref() == Some(old_path)
            )
    ));
    finish_diff_loads(&mut app);
    let text = render_to_text(&mut app, 120, 24);
    assert!(text.contains(old_path), "{text}");
    assert!(text.contains(new_path), "{text}");
    assert!(text.contains("history rename"), "{text}");
}

#[test]
fn git_history_refresh_preserves_expanded_file_rows() {
    let (_temp, root) = temp_git_root();
    fs::write(root.join("tracked.txt"), "changed\n").unwrap();
    commit_all(&root, "keep expanded files");
    let mut app = test_app(root);
    app.git_panel_focus = GitPanelFocus::History;
    app.git_history_selected_line = app
        .git_history
        .commits
        .iter()
        .position(|commit| commit.subject == "keep expanded files")
        .unwrap();

    app.activate_selected_git_history_row(false);
    finish_diff_loads(&mut app);
    let expanded = app.git_history_expanded_commit.clone().unwrap();
    assert!(app.git_history_file_cache.contains_key(&expanded));

    app.refresh_project_state();
    assert_eq!(
        app.git_history_expanded_commit.as_deref(),
        Some(expanded.as_str())
    );
    assert!(app.git_history_file_cache.contains_key(&expanded));
    assert!(
        app.git_history_file_cache[&expanded]
            .iter()
            .any(|file| file.path == "tracked.txt")
    );
    assert!(app.pending_history.is_none());
}

#[test]
fn git_history_refresh_collapses_expanded_commit_that_disappears() {
    let (_temp, root) = temp_git_root();
    fs::write(root.join("tracked.txt"), "changed\n").unwrap();
    commit_all(&root, "drop expanded commit");
    let mut app = test_app(root.clone());
    app.git_panel_focus = GitPanelFocus::History;
    app.git_history_selected_line = app
        .git_history
        .commits
        .iter()
        .position(|commit| commit.subject == "drop expanded commit")
        .unwrap();

    app.activate_selected_git_history_row(false);
    finish_diff_loads(&mut app);
    let expanded = app.git_history_expanded_commit.clone().unwrap();
    assert!(app.git_history_file_cache.contains_key(&expanded));

    crate::git::run_git_status_at(&root, ["reset", "--hard", "HEAD~1"]).unwrap();
    app.refresh_project_state();

    assert_eq!(app.git_history_expanded_commit, None);
    assert!(!app.git_history_file_cache.contains_key(&expanded));
    assert!(
        app.git_history
            .commits
            .iter()
            .all(|commit| commit.sha != expanded)
    );
}

#[test]
fn explorer_and_git_side_panels_render() {
    let (_temp, root) = temp_root();
    fs::write(root.join("README.md"), "hello\n").unwrap();
    let mut app = test_app(root);
    app.icon_mode = IconMode::Ascii;
    app.explorer.selected = app
        .explorer
        .rows
        .iter()
        .position(|row| row.name == "README.md")
        .unwrap();

    app.set_side_panel_visible(true);
    let explorer = render_to_text(&mut app, 100, 20);
    assert!(explorer.contains("Explorer"));
    assert!(explorer.contains("README.md"));
    let explorer_lines = explorer.lines().collect::<Vec<_>>();
    let explorer_selected = explorer_lines[app
        .layout
        .explorer_row_hits
        .iter()
        .find(|hit| hit.index == app.explorer.selected)
        .unwrap()
        .y as usize];
    assert!(explorer_selected.contains("[F] README.md"));
    assert!(!explorer_selected.contains("> [F] README.md"));

    app.active_side_panel = SidePanel::Git;
    let git = render_to_text(&mut app, 100, 20);
    assert!(git.contains("Git"));
    assert!(git.contains("Git unavailable"));
    assert!(git.contains("r Retry"));
    assert!(!git.contains("Working tree clean"));
}

#[test]
fn command_palette_includes_changed_git_files() {
    let (_temp, root) = temp_git_root();
    fs::write(root.join("tracked.txt"), "changed\n").unwrap();
    let app = test_app(root);

    let entries = app.palette_entries("");

    assert!(entries.iter().any(|entry| matches!(
        &entry.kind,
        PaletteEntryKind::GitChange(change)
            if change.path == "tracked.txt" && change.status == GitFileStatus::Unstaged
    )));
}

#[tokio::test]
async fn chat_worktree_task_choices_keep_identity_and_use_cached_titles() {
    let (_tmp, root) = temp_git_root();
    let repo = crate::git::GitRepo::require(&root).unwrap();
    let mut app = test_app(root.clone());
    app.open_chat_draft(InteractiveHarness::Codex, InteractivePreset::Default, 0);
    let mut task = queued_mutating_recent_task(
        &root,
        "plan_implement_review",
        OffsetDateTime::UNIX_EPOCH,
        "A very long shared prefix that would otherwise hide the ID and task status",
        "# A plan title from disk",
    );
    let id = task.metadata.id;
    task.metadata.status = TaskStatus::Stopped;
    task.metadata.step_mut("implement").unwrap().worktree =
        Some(repo.acquire_pooled_worktree(id, "run").unwrap());
    ArtifactStore::open(&root, id)
        .unwrap()
        .replace_metadata(&task.metadata)
        .unwrap();
    app.recent_tasks.push(task);
    let (tx, mut rx) = mpsc::unbounded_channel();
    for _ in 0..2 {
        {
            let _guard = super::super::guarded_fs::forbid_io();
            app.open_tree(&tx);
            let _ = render_to_buffer(&mut app, 34, 24);
        }
        app.handle_tui_message(receive_tui_message(&mut rx).await);
        let _guard = super::super::guarded_fs::forbid_io();
        let text = render_to_text(&mut app, 34, 24);
        assert!(
            text.contains(&format!("{:.8}  Stopped", id.to_string())),
            "{text}"
        );
        app.tree_key(KeyCode::Esc);
    }
}

#[tokio::test]
async fn chat_worktree_mentions_and_writers_follow_the_current_checkout() {
    let (_tmp, root) = temp_git_root();
    fs::write(root.join("only-root"), "root").unwrap();
    let mut app = test_app(root);
    let (tx, mut rx) = mpsc::unbounded_channel();
    app.open_chat_draft(InteractiveHarness::Codex, InteractivePreset::Plan, 0);
    let other = app.active_pane_tab_id().unwrap();
    app.open_chat_draft(InteractiveHarness::Codex, InteractivePreset::Default, 0);
    let mut review = codex_launch_options("review");
    review.preset = InteractivePreset::Review;
    {
        let tab = app.codex_session_tab_mut_by_id(other).unwrap();
        tab.status = CodexSessionStatus::Running;
        tab.active_options = Some(review.clone());
    }
    app.open_tree(&tx);
    app.handle_tui_message(receive_tui_message(&mut rx).await);
    app.tree_key(KeyCode::Enter);
    app.tree_key(KeyCode::Enter);
    app.handle_tui_message(receive_tui_message(&mut rx).await);
    let slot = app.focused_chat().unwrap().cwd.clone();
    assert_ne!(slot, app.state_dir);
    app.handle_tui_message(receive_tui_message(&mut rx).await);
    fs::write(slot.join("only-slot"), "slot").unwrap();
    {
        let mut chat = codex_session_stub("Linked chat");
        chat.session_id = app.focused_chat().unwrap().session_id;
        chat.cwd = slot.clone();
        chat.semantic_transcript = vec![TranscriptEvent::agent("[view-slot](only-slot)")];
        chat.semantic_transcript_version = 1;
        let mut app = test_app(app.state_dir.clone());
        push_chat_fold_session(&mut app, chat);
        let buffer = render_to_buffer(&mut app, 110, 32);
        let (x, y) = text_position(&buffer, "view-slot").unwrap();
        assert!(app.activate_document_link(x, y));
        assert!(
            matches!(active_tab_kind(&app),Some(MainTabKind::File(f)) if f.path==slot.join("only-slot")&&f.link_scope.is_some()),
            "{:?}",
            app.error_message
        );
        app.close_active_tab();
    }
    app.invalidate_repository_index_projection(Some(&tx));
    app.handle_tui_message(receive_tui_message(&mut rx).await);
    app.composer.set_prompt("@only-".into());
    {
        let _guard = super::super::guarded_fs::forbid_io();
        for _ in 0..2 {
            app.refresh_file_completion(false);
            let matches = &app.composer.file_completion.as_ref().unwrap().matches;
            assert_eq!(matches.len(), 1);
            assert_eq!(matches[0].path, "only-slot");
        }
    }
    app.open_tree(&tx);
    app.handle_tui_message(receive_tui_message(&mut rx).await);
    review.harness_options.approval_policy = Some(ApprovalPolicy::FullAccess);
    app.codex_session_tab_mut_by_id(other)
        .unwrap()
        .active_options = Some(review);
    app.tree_key(KeyCode::Enter);
    app.handle_tui_message(receive_tui_message(&mut rx).await);
    assert!(
        app.error_message
            .as_deref()
            .unwrap_or_default()
            .contains("writable chat")
    );
    assert_eq!(app.focused_chat().unwrap().cwd, slot);
    assert!(!app.state_dir.join("only-slot").exists());
}

#[test]
fn chat_worktree_native_failure_preserves_prompt_and_offers_handoff() {
    let (_tmp, root) = temp_git_root();
    let (mut app, tx, _) = test_app_with_channels(root);
    app.captured_chat_launches = Some(Vec::new());
    app.open_chat_draft(InteractiveHarness::Codex, InteractivePreset::Default, 0);
    let tab = app.active_pane_tab_id().unwrap();
    let mut record = InteractiveSessionRecord::new(
        InteractiveHarness::Codex,
        "chat".into(),
        app.state_dir.clone(),
        None,
        vec![],
        vec![],
        tab,
    );
    record.id = app.focused_chat().unwrap().session_id;
    app.add_interactive_session(record).unwrap();
    let chat = app.codex_session_tab_mut_by_id(tab).unwrap();
    chat.is_draft = false;
    chat.thread_id = Some("native".into());
    assert!(!app.can_handoff());
    app.composer.set_prompt("unsent".into());
    assert!(app.submit_focused_codex_session_turn(codex_launch_options("unsent"), &tx));
    app.composer.clear_prompt();
    app.handle_codex_session_event(
        tab,
        CodexSessionEvent::Failed {
            error: "native resume failed".into(),
        },
    );
    assert!(app.can_handoff());
    assert_eq!(app.composer.prompt, "unsent");
    assert_eq!(app.captured_chat_launches.as_ref().unwrap().len(), 1);
    let id = app.focused_chat().unwrap().session_id;
    let metadata = interactive_session_metadata_path(&app.state_dir, id);
    app.update_interactive_session(id, |r| r.pending_handoff = Some("prior exchange".into()));
    for event in [
        CodexSessionEvent::Failed {
            error: "before submission".into(),
        },
        CodexSessionEvent::EmptyReview,
    ] {
        assert!(app.submit_focused_codex_session_turn(codex_launch_options("retry"), &tx));
        app.handle_codex_session_event(tab, event);
        assert_eq!(
            read_interactive_session(&metadata)
                .unwrap()
                .pending_handoff
                .as_deref(),
            Some("prior exchange")
        );
    }
    let mut compact = codex_launch_options("/compact");
    compact.compact = true;
    assert!(app.submit_focused_codex_session_turn(compact, &tx));
    app.handle_codex_session_event(tab, CodexSessionEvent::PromptSent);
    app.handle_codex_session_event(tab, CodexSessionEvent::Stopped);
    assert!(
        read_interactive_session(&metadata)
            .unwrap()
            .pending_handoff
            .is_some()
    );
    assert!(app.submit_focused_codex_session_turn(codex_launch_options("send"), &tx));
    app.handle_codex_session_event(tab, CodexSessionEvent::PromptSent);
    assert!(
        read_interactive_session(&metadata)
            .unwrap()
            .pending_handoff
            .is_none()
    );
}

#[test]
fn chat_worktree_draft_header_is_disk_free_and_clickable() {
    fn receive(app: &mut TuiApp, rx: &mut mpsc::UnboundedReceiver<TuiMessage>) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        loop {
            if let Ok(message) = rx.try_recv() {
                let switched = matches!(message, TuiMessage::ChatTree(_));
                app.handle_tui_message(message);
                if switched {
                    return;
                }
            }
            assert!(
                std::time::Instant::now() < deadline,
                "{:?}",
                app.error_message
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }
    for harness in InteractiveHarness::all() {
        let (_temp, root) = writable_chat_root(harness);
        let (mut app, tx, logs) = test_app_with_channels(root);
        app.open_chat_draft(harness, InteractivePreset::Plan, 0);
        for mode in [IconMode::Ascii, IconMode::Unicode, IconMode::Nerd] {
            app.icon_mode = mode;
            let _guard = super::super::guarded_fs::forbid_io();
            for width in [120, 36, 36] {
                let _ = render_to_buffer(&mut app, width, 28);
                let hit = app.tree.hit.expect("worktree control");
                assert_eq!(hit.right(), app.layout.composer.unwrap().right());
                assert!(
                    app.layout
                        .composer_control_hits
                        .iter()
                        .all(|other| other.x_end < hit.x)
                );
            }
            app.handle_key(
                KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE),
                &tx,
                &logs,
            )
            .unwrap();
        }
        let hit = app.tree.hit.unwrap();
        let (tx, mut rx) = mpsc::unbounded_channel();
        let original = app.focused_chat().unwrap().clone();
        let prompt = app.composer.prompt.clone();
        app.handle_mouse_event_with_channels(
            mouse(MouseEventKind::Down(MouseButton::Left), hit.x, hit.y),
            &tx,
            &logs,
        )
        .unwrap();
        assert!(app.tree.open);
        receive(&mut app, &mut rx);
        assert!(app.tree.open, "{:?}", app.error_message);
        let generation = app.task_dashboard_projection.requested_generation();
        app.tree.key(KeyCode::Enter);
        receive(&mut app, &mut rx);
        assert!(!app.tree.open, "{:?}", app.error_message);
        assert!(app.task_dashboard_projection.requested_generation() > generation);
        let chat = app.focused_chat().unwrap();
        assert_eq!(chat.session_id, original.session_id);
        assert_ne!(chat.cwd, original.cwd);
        assert_eq!(app.composer.prompt, prompt);
        let slot = chat.cwd.clone();
        let tab = app.active_pane_tab_id().unwrap();
        app.captured_chat_launches = Some(Vec::new());
        let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
        app.handle_key(enter, &tx, &logs).unwrap();
        assert!(app.tree.open);
        assert!(app.captured_chat_launches.as_ref().unwrap().is_empty());
        receive(&mut app, &mut rx);
        let first = app.focused_chat().unwrap().session_id;
        assert!(app.in_chat_tree(first));
        app.handle_codex_session_event(
            tab,
            CodexSessionEvent::Failed {
                error: "startup failed".into(),
            },
        );
        receive(&mut app, &mut rx);
        assert_eq!(app.composer.prompt, prompt);
        assert!(app.in_chat_tree(original.session_id));
        app.handle_key(enter, &tx, &logs).unwrap();
        receive(&mut app, &mut rx);
        let second = app.focused_chat().unwrap().session_id;
        assert_ne!(first, second);
        assert!(app.in_chat_tree(second));
        assert_eq!(
            app.interactive_sessions
                .iter()
                .filter(|r| r.id == first)
                .count(),
            1
        );
        app.handle_codex_session_event(tab, CodexSessionEvent::EmptyReview);
        receive(&mut app, &mut rx);
        assert!(app.in_chat_tree(app.focused_chat().unwrap().session_id));
        std::fs::write(slot.join("discard"), "unsaved").unwrap();
        let tab = app.active_pane_tab_id().unwrap();
        app.close_tab_by_id(tab);
        receive(&mut app, &mut rx);
        app.tree.key(KeyCode::Down);
        app.tree.key(KeyCode::Enter);
        app.tree.key(KeyCode::Enter);
        assert!(!app.tree.open);
        assert_eq!(app.focused_chat().unwrap().cwd, slot);
        assert!(slot.join("discard").exists());
        app.open_tree(&tx);
        receive(&mut app, &mut rx);
        app.tree.key(KeyCode::Down);
        app.tree.key(KeyCode::Enter);
        app.tree.key(KeyCode::Up);
        app.tree.key(KeyCode::Enter);
        receive(&mut app, &mut rx);
        assert_eq!(app.focused_chat().unwrap().cwd, original.cwd);
        assert!(!original.cwd.join("discard").exists());
    }
}

#[tokio::test]
async fn chat_worktree_clean_and_dirty_previews_omit_directories_and_size_to_content() {
    let (_tmp, root) = temp_git_root();
    let (mut app, _tx, _logs) = test_app_with_channels(root.clone());
    app.open_chat_draft(InteractiveHarness::Codex, InteractivePreset::Default, 0);
    let (switch_tx, mut rx) = mpsc::unbounded_channel();
    open_chat_worktree_preview(&mut app, &switch_tx, &mut rx).await;
    {
        let _guard = super::super::guarded_fs::forbid_io();
        let cold = render_to_buffer(&mut app, 80, 24);
        let warm = render_to_buffer(&mut app, 80, 24);
        let rect = chat_worktree_dialog_rect(&cold);
        assert_eq!(rect, chat_worktree_dialog_rect(&warm));
        assert_eq!((rect.width, rect.height), (17, 4));
        let rows = chat_worktree_dialog_rows(&cold, rect);
        assert_eq!(rows[0], "┌ Chat worktree ┐");
        assert_eq!(rows[1], "│> New worktree │");
        assert_eq!(rows[2], "│  Cancel       │");
        assert_eq!(rows[3], "└───────────────┘");
        let text = rows.join("\n");
        assert!(!text.contains("changed paths"), "{text}");
        assert!(!text.contains("Transferring worktree ownership"), "{text}");
    }
    app.tree_key(KeyCode::Esc);
    assert!(!app.tree.open);

    fs::write(root.join("tracked.txt"), "dirty\n").unwrap();
    fs::write(root.join("notes.txt"), "new\n").unwrap();
    open_chat_worktree_preview(&mut app, &switch_tx, &mut rx).await;
    {
        let _guard = super::super::guarded_fs::forbid_io();
        let buffer = render_to_buffer(&mut app, 80, 24);
        let rect = chat_worktree_dialog_rect(&buffer);
        let rows = chat_worktree_dialog_rows(&buffer, rect);
        let text = rows.join("\n");
        assert!(text.contains("2 changed paths"), "{text}");
        assert!(text.contains("notes.txt"), "{text}");
        assert!(text.contains("tracked.txt"), "{text}");
        assert!(!text.contains(root.as_str()), "{text}");
        assert!(!text.contains("Transferring worktree ownership"), "{text}");
        assert!(rect.height > 4, "{rect:?}");
        assert!(
            rows[3].chars().all(|ch| ch == '│' || ch == ' '),
            "expected empty separator row: {rows:?}"
        );
        assert!(rows[4].contains("2 changed paths"), "{rows:?}");
    }
    let anchor = app.tree.anchor.expect("header anchor");
    app.tree_key(KeyCode::Enter);
    let buffer = render_to_buffer(&mut app, 80, 24);
    let rect = chat_worktree_dialog_rect(&buffer);
    assert_eq!(rect.x + rect.width, anchor.x + anchor.width);
    assert_eq!(rect.y + rect.height, anchor.y);
    let text = chat_worktree_dialog_text(&buffer);
    assert!(text.contains("Switch without moving changes"), "{text}");
    assert!(text.contains("Move changes to worktree"), "{text}");

    app.tree_key(KeyCode::Down);
    let buffer = render_to_buffer(&mut app, 80, 24);
    let text = chat_worktree_dialog_text(&buffer);
    assert!(text.contains("> Move changes to worktree"), "{text}");
    app.tree_key(KeyCode::Enter);
    let buffer = render_to_buffer(&mut app, 80, 24);
    let rect = chat_worktree_dialog_rect(&buffer);
    assert_eq!(rect.x + rect.width, anchor.x + anchor.width);
    assert_eq!(rect.y + rect.height, anchor.y);
    let text = chat_worktree_dialog_text(&buffer);
    assert!(
        text.contains("Move and clean root including untracked files"),
        "{text}"
    );
    assert!(text.contains("> Cancel"), "{text}");
    app.tree_key(KeyCode::Esc);
    assert!(!app.tree.open);
}

#[tokio::test]
async fn chat_worktree_button_and_palette_open_anchored_across_icon_modes() {
    let (_tmp, root) = temp_git_root();
    let (mut app, _tx, logs) = test_app_with_channels(root);
    app.open_chat_draft(InteractiveHarness::Codex, InteractivePreset::Default, 0);
    let (switch_tx, mut rx) = mpsc::unbounded_channel();
    let modes = [IconMode::Ascii, IconMode::Unicode, IconMode::Nerd];
    let mut buttons = Vec::new();
    for mode in modes {
        app.icon_mode = mode;
        let buffer = render_to_buffer(&mut app, 96, 26);
        let hit = app.tree.hit.expect("header worktree button");
        let icon = match mode {
            IconMode::Ascii => "@",
            IconMode::Unicode => "\u{2442}",
            IconMode::Nerd => "\u{f126}",
        };
        assert_eq!(app.tree.anchor, Some(hit));
        assert_eq!(hit.width, super::super::display_width(icon) as u16);
        assert!(buffer_to_text(&buffer).contains(icon));
        assert_eq!(hit.right(), app.layout.composer.unwrap().right());
        buttons.push((mode, icon, hit));
    }
    let (first_mode, _, first_hit) = buttons[0];
    app.icon_mode = first_mode;
    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            first_hit.x,
            first_hit.y,
        ),
        &switch_tx,
        &logs,
    )
    .unwrap();
    assert!(app.tree.open);
    assert!(app.tree.hit.is_none());
    receive_chat_tree_update(&mut app, &mut rx).await;
    {
        let _guard = super::super::guarded_fs::forbid_io();
        for (mode, icon, hit) in &buttons {
            app.icon_mode = *mode;
            let cold = render_to_buffer(&mut app, 96, 26);
            let warm = render_to_buffer(&mut app, 96, 26);
            assert_eq!(app.tree.anchor, Some(*hit));
            assert!(app.tree.hit.is_none());
            let rect = chat_worktree_dialog_rect(&cold);
            assert_eq!(rect, chat_worktree_dialog_rect(&warm));
            assert_eq!(rect.x + rect.width, hit.x + hit.width);
            assert_eq!(rect.y + rect.height, hit.y);
            assert!(buffer_to_text(&cold).contains(*icon));
            assert!(!chat_worktree_dialog_text(&cold).contains("changed paths"));
        }
    }
    app.tree_key(KeyCode::Esc);
    assert!(!app.tree.open);

    let (_, icon, hit) = buttons[1];
    app.icon_mode = IconMode::Unicode;
    let buffer = render_to_buffer(&mut app, 96, 26);
    assert!(buffer_to_text(&buffer).contains(icon));
    app.command_palette = Some(CommandPalette {
        query: "Switch chat worktree".into(),
        selected: 0,
    });
    {
        let _guard = super::super::guarded_fs::forbid_io();
        let _ = render_to_buffer(&mut app, 96, 26);
    }
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &switch_tx,
        &logs,
    )
    .unwrap();
    assert!(app.command_palette.is_none());
    assert!(app.tree.open);
    receive_chat_tree_update(&mut app, &mut rx).await;
    {
        let _guard = super::super::guarded_fs::forbid_io();
        let buffer = render_to_buffer(&mut app, 96, 26);
        let rect = chat_worktree_dialog_rect(&buffer);
        assert_eq!(rect.x + rect.width, hit.x + hit.width);
        assert_eq!(rect.y + rect.height, hit.y);
    }
    app.tree_key(KeyCode::Esc);
    assert!(!app.tree.open);
}

#[tokio::test]
async fn chat_worktree_dirty_binding_preview_confirmation_and_centered_returns() {
    let (_temp, mut app, switch_tx, mut rx) = app_with_dirty_chat_worktree_binding().await;
    let slot = app.focused_chat().unwrap().cwd.clone();
    open_chat_worktree_preview(&mut app, &switch_tx, &mut rx).await;
    let buffer = render_to_buffer(&mut app, 100, 28);
    let anchor = app.tree.anchor.expect("header anchor");
    let rect = chat_worktree_dialog_rect(&buffer);
    assert_eq!(rect.x + rect.width, anchor.x + anchor.width);
    assert_eq!(rect.y + rect.height, anchor.y);
    let text = chat_worktree_dialog_text(&buffer);
    assert!(text.contains("│New"), "{text}");
    assert!(text.contains("Return will save HEAD as"), "{text}");
    assert!(text.contains("refs/forgra/chat/"), "{text}");
    assert!(text.contains("1 changed paths"), "{text}");
    assert!(text.contains("dirty.txt"), "{text}");
    assert!(!text.contains("committed.txt"), "{text}");
    assert!(!text.contains(&slot.to_string()), "{text}");
    assert!(!text.contains("Transferring worktree ownership"), "{text}");
    assert!(text.contains("Copy changes to root and return"), "{text}");
    assert!(text.contains("Return without copying"), "{text}");

    app.tree_key(KeyCode::Down);
    let buffer = render_to_buffer(&mut app, 100, 28);
    let text = chat_worktree_dialog_text(&buffer);
    assert!(text.contains("> Return without copying"), "{text}");
    app.tree_key(KeyCode::Enter);
    let buffer = render_to_buffer(&mut app, 100, 28);
    let rect = chat_worktree_dialog_rect(&buffer);
    assert_eq!(rect.x + rect.width, anchor.x + anchor.width);
    assert_eq!(rect.y + rect.height, anchor.y);
    let text = chat_worktree_dialog_text(&buffer);
    assert!(text.contains("Discard fresh worktree edits"), "{text}");
    assert!(text.contains("> Cancel"), "{text}");
    app.tree_key(KeyCode::Esc);
    assert!(!app.tree.open);

    let tab = app.active_pane_tab_id().unwrap();
    app.close_tab_by_id(tab);
    receive_chat_tree_update(&mut app, &mut rx).await;
    assert!(app.tree.open);
    let buffer = render_to_buffer(&mut app, 100, 28);
    let rect = chat_worktree_dialog_rect(&buffer);
    assert_eq!(rect.x, (100 - rect.width) / 2);
    assert_eq!(rect.y, (28 - rect.height) / 2);
    let text = chat_worktree_dialog_text(&buffer);
    assert!(text.contains("│New"), "{text}");
    assert!(text.contains("1 changed paths"), "{text}");
    assert!(text.contains("dirty.txt"), "{text}");
    assert!(!text.contains(&slot.to_string()), "{text}");
    app.tree_key(KeyCode::Esc);
    assert!(!app.tree.open);
    assert!(app.tab_by_id(tab).is_some());

    assert!(!app.request_quit());
    receive_chat_tree_update(&mut app, &mut rx).await;
    assert!(app.tree.open);
    let buffer = render_to_buffer(&mut app, 100, 28);
    let rect = chat_worktree_dialog_rect(&buffer);
    assert_eq!(rect.x, (100 - rect.width) / 2);
    assert_eq!(rect.y, (28 - rect.height) / 2);
    app.tree_key(KeyCode::Esc);
    assert!(!app.tree.open);
    assert!(app.pending_quit.is_none());
}

#[tokio::test]
async fn chat_worktree_dialog_tracks_resize_and_overlaps_split_panes() {
    let (_tmp, root) = temp_git_root();
    let long_path = format!("nested/{}/changed.txt", "segment".repeat(9));
    let path = root.join(&long_path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, "dirty\n").unwrap();
    let (mut app, _tx, _logs) = test_app_with_channels(root);
    app.open_chat_draft(InteractiveHarness::Codex, InteractivePreset::Default, 0);
    let _ = render_to_buffer(&mut app, 120, 30);
    app.split_active_pane_right();
    assert_eq!(app.pane_tree.leaf_count(), 2);
    let _ = render_to_buffer(&mut app, 120, 30);
    let (switch_tx, mut rx) = mpsc::unbounded_channel();
    open_chat_worktree_preview(&mut app, &switch_tx, &mut rx).await;
    let buffer = render_to_buffer(&mut app, 120, 30);
    let anchor = app.tree.anchor.expect("split header anchor");
    let rect = chat_worktree_dialog_rect(&buffer);
    assert_eq!(rect.x + rect.width, anchor.x + anchor.width);
    assert_eq!(rect.y + rect.height, anchor.y);
    assert!(rect.width > 17 && rect.width <= 90);
    assert!(rect.height <= 24);
    let old_anchor = anchor;
    let pane_areas = app
        .layout
        .pane_hits
        .iter()
        .map(|pane| pane.area)
        .collect::<Vec<_>>();
    assert_eq!(pane_areas.len(), 2);
    let left = *pane_areas.iter().min_by_key(|area| area.x).unwrap();
    let right = *pane_areas.iter().max_by_key(|area| area.x).unwrap();
    assert!(rect.x < right.x, "dialog should cross the split boundary");
    assert!(rects_intersect(rect, left), "{rect:?} {pane_areas:?}");
    assert!(rects_intersect(rect, right), "{rect:?} {pane_areas:?}");
    {
        let _guard = super::super::guarded_fs::forbid_io();
        let cold = render_to_buffer(&mut app, 60, 16);
        let warm = render_to_buffer(&mut app, 60, 16);
        let anchor = app.tree.anchor.expect("refreshed header anchor");
        assert_ne!(anchor, old_anchor);
        let cold_rect = chat_worktree_dialog_rect(&cold);
        let warm_rect = chat_worktree_dialog_rect(&warm);
        assert_eq!(cold_rect, warm_rect);
        assert!(cold_rect.x + cold_rect.width <= 60);
        assert!(cold_rect.y + cold_rect.height <= 16);
        assert_eq!(cold_rect.x + cold_rect.width, anchor.x + anchor.width);
        let area_bottom = 16u16;
        let anchor_bottom = anchor.y + anchor.height;
        let above = anchor.y;
        let below = area_bottom.saturating_sub(anchor_bottom);
        let expected_y = if above >= cold_rect.height {
            anchor.y - cold_rect.height
        } else if below > above {
            anchor_bottom.min(area_bottom - cold_rect.height)
        } else {
            anchor.y.saturating_sub(cold_rect.height)
        };
        assert_eq!(cold_rect.y, expected_y);
    }
    app.tree_key(KeyCode::Esc);
    assert!(!app.tree.open);
}

#[test]
fn chat_draft_git_prefill_is_delivered_to_dashboard() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    let dashboard = app.active_pane_tab_id().unwrap();
    app.open_chat_draft(InteractiveHarness::Codex, InteractivePreset::Plan, 0);
    app.composer.set_prompt("keep this".into());
    app.apply_generated_commit_prefill(GeneratedGitCommitPrefill {
        warnings: vec!["Warning: provider reported effort low".into()],
        scope: GeneratedCommitScope::Staged,
        message: crate::queue::QueueCommitMessage {
            subject: "example".into(),
            body: None,
        },
        command: "/git commit -m example".into(),
    });
    assert_eq!(app.composer.prompt, "keep this");
    assert_eq!(
        app.status_message.as_deref(),
        Some("Warning: provider reported effort low")
    );
    app.activate_tab_by_id(dashboard);
    assert_eq!(app.composer.prompt, "/git commit -m example");
}

#[tokio::test]
async fn chat_worktree_failed_fresh_recovers_input_in_replacement() {
    let (_tmp, root) = temp_git_root();
    let (mut app, tx, logs) = test_app_with_channels(root);
    app.captured_chat_launches = Some(vec![]);
    app.open_chat_draft(
        InteractiveHarness::Antigravity,
        InteractivePreset::Default,
        0,
    );
    let origin = app.active_pane_tab_id().unwrap();
    let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
    app.composer.set_prompt("first".into());
    app.handle_key(enter, &tx, &logs).unwrap();
    app.handle_codex_session_event(origin, CodexSessionEvent::PromptSent);
    app.codex_session_tab_mut_by_id(origin).unwrap().status = CodexSessionStatus::Idle;
    let (switch_tx, mut rx) = mpsc::unbounded_channel();
    app.open_tree(&switch_tx);
    app.handle_tui_message(receive_tui_message(&mut rx).await);
    app.tree_key(KeyCode::Enter);
    app.handle_tui_message(receive_tui_message(&mut rx).await);
    let slot = app.focused_chat().unwrap().cwd.clone();
    assert_ne!(slot, app.state_dir);
    app.composer.set_prompt("/fresh second".into());
    app.handle_key(enter, &tx, &logs).unwrap();
    while app.tree.open {
        app.handle_tui_message(receive_tui_message(&mut rx).await);
    }
    let linked = app.active_pane_tab_id().unwrap();
    assert_ne!(linked, origin);
    app.handle_codex_session_event(
        linked,
        CodexSessionEvent::Failed {
            error: "startup failed".into(),
        },
    );
    let chat = app.focused_chat().unwrap();
    assert_eq!(chat.cwd, slot);
    super::super::chat_tree::check_launch(&app.state_dir, chat.session_id, &slot).unwrap();
    assert_eq!(app.composer.prompt, "second");
    assert_eq!(app.captured_chat_launches.as_ref().unwrap().len(), 2);
    app.activate_tab_by_id(origin);
    assert_eq!(app.focused_chat().unwrap().cwd, app.state_dir);
    assert!(app.composer.prompt.is_empty());
}

#[test]
fn git_slash_args_parse_shell_words_and_default_to_status() {
    assert_eq!(parse_git_args("").unwrap(), vec!["status"]);
    assert_eq!(
        parse_git_args(r#"commit -m "hello world""#).unwrap(),
        vec!["commit", "-m", "hello world"]
    );
    assert!(parse_git_args(r#""unterminated"#).is_err());

    let parsed = crate::queue::parse_git_queue_command(
        parse_git_args(r#"--queue-commit add "space name.txt""#).unwrap(),
    );
    assert!(parsed.queue_commit);
    assert!(!parsed.stage_all);
    assert_eq!(parsed.args, vec!["add", "space name.txt"]);
}

#[test]
fn explorer_allows_symlink_to_file_inside_git_root_and_stores_canonical_target() {
    let (_temp, root) = temp_git_root();
    let nested = root.join("nested");
    fs::create_dir_all(&nested).unwrap();
    let target = root.join("shared.rs");
    fs::write(&target, "fn shared() {}\n").unwrap();
    let link = nested.join("shared-link.rs");
    if !create_file_symlink_if_supported(&target, &link) {
        return;
    }

    let mut app = test_app(nested.clone());
    app.explorer.selected = app
        .explorer
        .rows
        .iter()
        .position(|row| row.path == link)
        .unwrap();

    app.handle_explorer_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));

    let opened = app
        .tabs
        .iter()
        .find_map(|tab| match &tab.kind {
            MainTabKind::File(file) => Some(file),
            _ => None,
        })
        .expect("file tab opened");
    assert_same_path(&opened.path, &target);
    assert_ne!(&opened.path, &link);
    assert!(app.error_message.is_none());
}

#[test]
fn mouse_double_click_on_git_file_opens_diff_tab() {
    let (_temp, root) = temp_git_root();
    fs::write(root.join("tracked.txt"), "changed\n").unwrap();
    let mut app = test_app(root);
    app.reveal_side_panel(SidePanel::Git);
    render_to_text(&mut app, 100, 20);
    let row = app
        .layout
        .git_row_hits
        .iter()
        .find(|hit| {
            git_panel_rows(&app.git_status)
                .get(hit.index)
                .and_then(|row| row.entry())
                .is_some_and(|entry| entry.path == "tracked.txt")
        })
        .cloned()
        .unwrap();
    let x = app.layout.side_panel.unwrap().x + 2;

    app.handle_mouse_event(mouse(MouseEventKind::Down(MouseButton::Left), x, row.y));
    let id = app.active_tab_id().unwrap();
    assert!(app.tab_by_id(id).unwrap().preview);
    assert_eq!(app.focus_pane, FocusPane::Main);
    app.handle_mouse_event(mouse(MouseEventKind::Down(MouseButton::Left), x, row.y));
    assert_eq!(app.active_tab_id(), Some(id));
    assert!(!app.tab_by_id(id).unwrap().preview);

    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::GitDiff(diff))
            if matches!(&diff.target, GitDiffTarget::Worktree(entry) if entry.path == "tracked.txt")
    ));
}

#[tokio::test]
async fn chat_worktree_background_plan_implementation_takes_the_lease() {
    let (_tmp, root) = temp_git_root();
    let (mut app, tx, _logs, origin) = open_test_standalone_plan(root);
    let (switch_tx, mut rx) = mpsc::unbounded_channel();
    app.open_tree(&switch_tx);
    app.handle_tui_message(receive_tui_message(&mut rx).await);
    app.tree_key(KeyCode::Enter);
    app.handle_tui_message(receive_tui_message(&mut rx).await);
    let slot = app.focused_chat().unwrap().cwd.clone();
    assert_ne!(slot, app.state_dir);
    plan_number_key(&mut app, &tx, '2');
    let deadline = app.pending_plan_choice.as_ref().unwrap().deadline;
    app.open_tree(&switch_tx);
    assert!(!app.tree.open);
    app.open_core_tab(MainView::Dashboard);
    app.service_pending_plan_choice(deadline, &tx).unwrap();
    assert!(app.tree.open);
    while app.tree.open {
        app.handle_tui_message(receive_tui_message(&mut rx).await);
    }
    let source = app.codex_session_tab_ref_by_id(origin).unwrap();
    assert_eq!(source.cwd, app.state_dir);
    assert!(!app.in_chat_tree(source.session_id));
    let target = app.interactive_sessions.last().unwrap();
    assert_eq!(target.cwd, slot);
    assert!(app.in_chat_tree(target.id));
    super::super::chat_tree::check_launch(&app.state_dir, target.id, &slot).unwrap();
    let inventory = crate::git::GitRepo::require(&app.state_dir)
        .unwrap()
        .worktree_inventory(false)
        .unwrap();
    let owner = inventory
        .pooled_slots
        .iter()
        .find(|s| s.path == slot)
        .unwrap();
    assert_eq!(owner.lease_owner.as_ref().unwrap().chat_id, Some(target.id));
    assert_eq!(
        owner.metadata_owner.as_ref().unwrap().chat_id,
        Some(target.id)
    );
}

#[test]
fn markdown_task_link_requires_worktree_until_completed_from_subdirectory() {
    let (_temp, root) = temp_git_root();
    let subdir = root.join("nested");
    fs::create_dir(&subdir).unwrap();
    let (id, task_dir) =
        write_completed_ask_task(&root, "ask", "Question", "[tracked](tracked.txt)");
    let mut app = test_app(subdir);
    let key = seed_active_task_for_finished_task(&mut app, id, task_dir.clone());
    finish_task_ok(&mut app, key, id, task_dir, TaskStatus::Completed);
    show_dashboard_for_modal(&mut app);
    let origin = app.active_tab_id();
    let buffer = render_to_buffer(&mut app, 100, 24);
    let (x, y) = text_position(&buffer, "tracked").unwrap();
    let store = ArtifactStore::find_from(&root, id).unwrap();
    let mut metadata = store.read_metadata().unwrap();
    store
        .set_task_status(&mut metadata, TaskStatus::Blocked)
        .unwrap();
    assert!(app.activate_document_link(x, y));
    assert_eq!(app.active_tab_id(), origin);
    assert!(
        app.error_message
            .take()
            .unwrap()
            .contains("worktree unavailable")
    );
    store
        .set_task_status(&mut metadata, TaskStatus::Completed)
        .unwrap();
    assert!(app.activate_document_link(x, y));
    let Some(MainTabKind::File(tab)) = active_tab_kind(&app) else {
        panic!("{:?}", app.error_message)
    };
    assert!(tab.title.contains("current checkout"));
    assert_same_path(&tab.path, &root.join("tracked.txt"));
}

#[test]
fn markdown_ask_link_from_managed_checkout_requires_owned_task_worktree() {
    let (_temp, root) = temp_git_root();
    let repo = GitRepo::require(&root).unwrap();
    let checkout = repo
        .acquire_pooled_worktree(uuid::Uuid::new_v4(), "run")
        .unwrap();
    let (id, _) = write_completed_ask_task(&root, "ask", "Question", "Answer");
    let tree = repo.acquire_pooled_worktree(id, "run").unwrap();
    let store = ArtifactStore::find_from(&root, id).unwrap();
    let mut metadata = store.read_metadata().unwrap();
    metadata.steps[0].worktree = Some(tree.clone());
    store.replace_metadata(&metadata).unwrap();

    let mut app = test_app(checkout.clone());
    assert_same_path(&app.state_dir, &root);
    assert_same_path(app.git_base_dir(), &checkout);
    let mut session = codex_session_stub("Ask");
    session.cwd = root;
    session.ask = crate::tui::ask_chat::ask_execution(&metadata);
    assert!(session.ask.is_some());
    session.semantic_transcript = vec![TranscriptEvent::agent("[taskfile](tracked.txt)")];
    session.semantic_transcript_version = 1;
    let origin = push_chat_fold_session(&mut app, session);
    let buffer = render_to_buffer(&mut app, 100, 24);
    let (x, y) = text_position(&buffer, "taskfile").unwrap();
    assert!(app.activate_document_link(x, y));
    let Some(MainTabKind::File(tab)) = active_tab_kind(&app) else {
        panic!("{:?}", app.error_message)
    };
    assert_same_path(&tab.path, &tree.join("tracked.txt"));
    app.close_active_tab();
    repo.release_pooled_worktree(&tree, id, "run").unwrap();
    let buffer = render_to_buffer(&mut app, 100, 24);
    let (x, y) = text_position(&buffer, "taskfile").unwrap();
    assert!(app.activate_document_link(x, y));
    assert_eq!(app.active_tab_id(), Some(origin));
    assert!(app.error_message.is_some());
}

#[test]
fn markdown_reused_task_worktree_opens_current_checkout() {
    let (_temp, root) = temp_git_root();
    let (id, task_dir) =
        write_completed_ask_task(&root, "ask", "Question", "[tracked](tracked.txt)");
    let repo = GitRepo::require(&root).unwrap();
    let tree = repo.acquire_pooled_worktree(id, "run").unwrap();
    let mut metadata = ArtifactStore::find_from(&root, id)
        .unwrap()
        .read_metadata()
        .unwrap();
    metadata.steps[0].worktree = Some(tree.clone());
    write_json(task_metadata_path(&task_dir), &metadata).unwrap();
    crate::git::run_git_status_at(&root, ["branch", "feature"]).unwrap();
    fs::write(tree.join("tracked.txt"), "original task").unwrap();
    let (mut app, tx, logs) = test_app_with_channels(root.clone());
    let key = seed_active_task_for_finished_task(&mut app, id, task_dir.clone());
    finish_task_ok(&mut app, key, id, task_dir, TaskStatus::Completed);
    show_dashboard_for_modal(&mut app);
    let buffer = render_to_buffer(&mut app, 100, 24);
    let (x, y) = text_position(&buffer, "tracked").unwrap();
    assert!(app.activate_document_link(x, y));
    repo.release_pooled_worktree(&tree, id, "run").unwrap();
    let reused = repo
        .acquire_pooled_worktree(uuid::Uuid::new_v4(), "run")
        .unwrap();
    assert_same_path(&tree, &reused);
    fs::write(reused.join("tracked.txt"), "other task").unwrap();
    app.open_branch_picker(branch_picker_test_anchor());
    for code in "feature".chars().map(KeyCode::Char).chain([KeyCode::Enter]) {
        app.handle_key(KeyEvent::new(code, KeyModifiers::NONE), &tx, &logs)
            .unwrap();
    }
    assert_eq!(current_git_branch(&root), "feature");
    let Some(MainTabKind::File(tab)) = active_tab_kind(&app) else {
        panic!("{:?}", app.error_message)
    };
    assert!(matches!(&tab.content, FileContent::Text(lines) if lines == &["original task"]));
    app.close_active_tab();
    let buffer = render_to_buffer(&mut app, 100, 24);
    let (x, y) = text_position(&buffer, "tracked").unwrap();
    let mut event = mouse(MouseEventKind::Down(MouseButton::Left), x, y);
    event.modifiers = KeyModifiers::CONTROL;
    app.handle_mouse_event(event);
    let Some(MainTabKind::File(tab)) = active_tab_kind(&app) else {
        panic!("{:?}", app.error_message)
    };
    assert!(tab.title.contains("current checkout"));
    assert!(
        matches!(&tab.content,FileContent::Text(lines) if lines.first().is_some_and(|l|l=="base"))
    );
    app.close_active_tab();
    assert!(render_to_text(&mut app, 100, 24).contains("tracked"));
}

#[test]
fn markdown_running_nested_repository_links_use_target_worktree() {
    let (_temp, root) = temp_git_root();
    let nested = root.join("nested");
    let target = nested.join("src");
    fs::create_dir_all(&target).unwrap();
    init_git_repo(&nested);
    fs::write(target.join("doc.md"), "checkout").unwrap();
    commit_all(&nested, "initial");
    let (id, task_dir) = write_completed_ask_task(&root, "ask", "Question", "[nestedpage](doc.md)");
    let repo = GitRepo::require(&target).unwrap();
    let tree = repo.acquire_pooled_worktree(id, "run").unwrap();
    let page = tree.join("src/doc.md");
    fs::write(&page, "running").unwrap();
    let store = ArtifactStore::find_from(&root, id).unwrap();
    let mut metadata = store.read_metadata().unwrap();
    metadata.target = target;
    metadata.steps[0].worktree = Some(tree);
    write_json(task_metadata_path(&task_dir), &metadata).unwrap();
    let mut app = test_app(root);
    let key = seed_active_task_for_finished_task(&mut app, id, task_dir.clone());
    finish_task_ok(&mut app, key, id, task_dir, TaskStatus::Completed);
    show_dashboard_for_modal(&mut app);
    let buffer = render_to_buffer(&mut app, 100, 24);
    let (x, y) = text_position(&buffer, "nestedpage").unwrap();
    store
        .set_task_status(&mut metadata, TaskStatus::Running)
        .unwrap();
    assert!(app.activate_document_link(x, y));
    let Some(MainTabKind::File(tab)) = active_tab_kind(&app) else {
        panic!("{:?}", app.error_message)
    };
    assert_same_path(&tab.path, &page);
}

#[test]
fn markdown_task_worktree_chained_links_keep_document_directory() {
    let (_temp, root) = temp_git_root();
    let (id, task_dir) =
        write_completed_ask_task(&root, "ask", "Question", "[openpage](docs/read.md)");
    let repo = GitRepo::require(&root).unwrap();
    let tree = repo.acquire_pooled_worktree(id, "run").unwrap();
    let mut metadata = ArtifactStore::find_from(&root, id)
        .unwrap()
        .read_metadata()
        .unwrap();
    metadata.steps[0].worktree = Some(tree.clone());
    write_json(task_metadata_path(&task_dir), &metadata).unwrap();
    fs::create_dir_all(tree.join("docs")).unwrap();
    fs::write(
        tree.join("docs/read.md"),
        "[sibling](other.md) [section](#details) [history](transcript.md)\n\n## Details",
    )
    .unwrap();
    fs::write(tree.join("docs/other.md"), "Worktree").unwrap();
    fs::write(
        tree.join("docs/transcript.md"),
        encoded_transcript(&TranscriptEvent::agent("Snapshot")),
    )
    .unwrap();
    let mut app = test_app(root);
    let key = seed_active_task_for_finished_task(&mut app, id, task_dir.clone());
    finish_task_ok(&mut app, key, id, task_dir, TaskStatus::Completed);
    show_dashboard_for_modal(&mut app);
    for label in ["openpage", "section", "history", "sibling"] {
        let buffer = render_to_buffer(&mut app, 100, 24);
        let (x, y) = text_position(&buffer, label).unwrap();
        let origin = app.active_tab_id();
        assert!(app.activate_document_link(x, y));
        assert_ne!(app.active_tab_id(), origin, "{:?}", app.error_message);
        if label == "history" {
            let Some(MainTabKind::File(tab)) = active_tab_kind(&app) else {
                panic!()
            };
            assert!(tab.transcript_max_scroll.is_none());
            assert!(matches!(&tab.content, FileContent::Text(lines) if !lines.is_empty()));
        }
        if matches!(label, "section" | "history") {
            app.close_active_tab();
        }
    }
    repo.release_pooled_worktree(&tree, id, "run").unwrap();
    let next = repo
        .acquire_pooled_worktree(uuid::Uuid::new_v4(), "run")
        .unwrap();
    assert_same_path(&tree, &next);
    fs::create_dir_all(next.join("docs")).unwrap();
    fs::write(next.join("docs/other.md"), "Replacement").unwrap();
    fs::write(next.join("docs/read.md"), "## Replacement").unwrap();
    app.reload_branch_tabs(None);
    assert!(render_to_text(&mut app, 100, 24).contains("Worktree"));
    app.close_active_tab();
    let origin = app.active_tab_id();
    for label in ["section", "sibling"] {
        let buffer = render_to_buffer(&mut app, 100, 24);
        let (x, y) = text_position(&buffer, label).unwrap();
        assert!(app.activate_document_link(x, y));
        if label == "section" {
            assert_ne!(app.active_tab_id(), origin);
            assert!(render_to_text(&mut app, 100, 24).contains("Details"));
            app.close_active_tab();
        } else {
            assert_eq!(app.active_tab_id(), origin);
            assert!(app.error_message.take().is_some());
        }
    }
}

#[test]
fn markdown_pending_delivery_lease_change_cancels_reveal() {
    use super::super::markdown::navigation::Request;
    let (_temp, root) = temp_git_root();
    let (id, task_dir) = write_completed_ask_task(&root, "ask", "Question", "[package](build.zip)");
    let repo = GitRepo::require(&root).unwrap();
    let tree = repo.acquire_pooled_worktree(id, "run").unwrap();
    let store = ArtifactStore::find_from(&root, id).unwrap();
    let mut meta = store.read_metadata().unwrap();
    meta.steps[0].worktree = Some(tree.clone());
    meta.status = TaskStatus::CompletedPendingDelivery;
    write_json(task_metadata_path(&task_dir), &meta).unwrap();
    fs::write(tree.join("build.zip"), b"PK\0").unwrap();
    let mut app = test_app(root);
    let key = seed_active_task_for_finished_task(&mut app, id, task_dir.clone());
    finish_task_ok(&mut app, key, id, task_dir, TaskStatus::Completed);
    show_dashboard_for_modal(&mut app);
    let origin = app.active_tab_id();
    let (x, y) = text_position(&render_to_buffer(&mut app, 100, 24), "package").unwrap();
    store.replace_metadata(&meta).unwrap();
    let bytes = fs::read(store.metadata_path()).unwrap();
    let (tx, mut rx) = mpsc::unbounded_channel();
    app.runtime_tx = Some(tx);
    let (send, calls) = std::sync::mpsc::channel();
    let (resume, wait) = std::sync::mpsc::channel();
    assert!(app.activate_document_link_with(x, y, move |request| {
        send.send(request.clone()).unwrap();
        if matches!(request, Request::Registered(_)) {
            wait.recv().unwrap();
        }
        anyhow::bail!("failed open")
    }));
    assert_eq!(
        calls.recv().unwrap(),
        Request::Registered(tree.join("build.zip"))
    );
    repo.release_pooled_worktree(&tree, id, "run").unwrap();
    let next = repo
        .acquire_pooled_worktree(uuid::Uuid::new_v4(), "run")
        .unwrap();
    assert_same_path(&tree, &next);
    fs::write(next.join("build.zip"), "new owner").unwrap();
    resume.send(()).unwrap();
    app.runtime_tx = None;
    assert!(
        matches!(rx.blocking_recv(),Some(TuiMessage::LinkError(e)) if e.contains("Reveal failed"))
    );
    assert!(calls.recv().is_err());
    assert_eq!(app.active_tab_id(), origin);
    assert_eq!(fs::read(store.metadata_path()).unwrap(), bytes);
}
