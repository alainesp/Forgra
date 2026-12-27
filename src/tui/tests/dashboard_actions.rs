use super::*;

#[test]
fn checkout_gate_group_dashboard_resume_preserves_cli_recovery() {
    let (_temp, root) = temp_git_root();
    let mut task = queued_recent_task(&root, "group", OffsetDateTime::UNIX_EPOCH);
    task.metadata.status = TaskStatus::Stopped;
    task.metadata.kind = TaskKind::SubtaskGroup {
        title: "group".into(),
    };
    let store = ArtifactStore::open(&root, task.metadata.id).unwrap();
    store.replace_metadata(&task.metadata).unwrap();
    let (mut app, tx, _) = test_app_with_channels(root);
    assert!(app.launch_resume_task(task.metadata.id, &tx).is_err());
    assert_eq!(store.read_metadata().unwrap().status, TaskStatus::Stopped);
}

#[test]
fn dashboard_height_shortcut_keeps_title_only_and_clears_wordmark_animation() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    clear_startup_tab(&mut app);
    app.focus_pane = FocusPane::Main;
    app.terminal_focused = false;
    app.open_core_tab(MainView::Dashboard);
    let now = Instant::now();

    render_to_buffer(&mut app, 120, 28);
    assert!(app.dashboard_empty_wordmark_animating);
    assert_eq!(
        app.next_animation_redraw_at(now),
        Some(now + Duration::from_millis(250))
    );

    let mut terminal = Terminal::new(TestBackend::new(40, 12)).unwrap();
    terminal
        .draw(|frame| {
            let pane = Rect::new(0, 0, 30, 4);
            app.render_dashboard_for_view(frame, pane, 1, 1, MainView::Dashboard, true);
        })
        .unwrap();
    let text = buffer_to_text(terminal.backend().buffer());
    assert!(text.contains("Tasks"), "{text}");
    assert!(!text.contains(&format!("v{} beta", env!("CARGO_PKG_VERSION"))));
    assert!(!text.contains('█'));
    assert!(!app.dashboard_empty_wordmark_animating);
    assert_eq!(app.next_animation_redraw_at(now), None);
}

#[test]
fn archived_tasks_navigation_keeps_dashboard_selection_separate() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, _) = test_app_with_channels(root.clone());
    let mut fresh = dashboard_recent_task(&root, "fresh-dashboard", TaskStatus::Completed);
    fresh.metadata.updated_at = OffsetDateTime::now_utc();
    let fresh_id = fresh.metadata.id;
    let old = OffsetDateTime::now_utc() - time::Duration::hours(24);
    let mut first = dashboard_recent_task(&root, "archived-first", TaskStatus::Completed);
    first.metadata.updated_at = old + time::Duration::minutes(1);
    let first_id = first.metadata.id;
    let mut second = dashboard_recent_task(&root, "archived-second", TaskStatus::Completed);
    second.metadata.updated_at = old + time::Duration::minutes(2);
    let second_id = second.metadata.id;
    app.recent_tasks = vec![fresh, first, second];
    app.selected_task_card = Some(TaskCardSelection::Recent(fresh_id));
    app.open_core_tab(MainView::ArchivedTasks);

    render_to_text(&mut app, 180, 34);
    assert_eq!(
        app.archived_task_card,
        Some(TaskCardSelection::Recent(second_id))
    );

    drive_core_tab_key(
        &mut app,
        MainView::ArchivedTasks,
        KeyEvent::new(KeyCode::Right, KeyModifiers::NONE),
        &app_tx,
    );

    assert_eq!(
        app.selected_task_card,
        Some(TaskCardSelection::Recent(fresh_id))
    );
    assert_eq!(
        app.archived_task_card,
        Some(TaskCardSelection::Recent(first_id))
    );
}

#[test]
fn dashboard_stopped_run_with_stale_running_step_freezes_timer_and_can_resume() {
    let (_temp, root) = temp_root();
    let started_at = OffsetDateTime::UNIX_EPOCH;
    let updated_at = started_at + time::Duration::seconds(125);
    let mut metadata = TaskMetadata::new(
        "stale stopped task",
        root.clone(),
        None,
        TaskKind::Workflow,
        1,
    );
    metadata.status = TaskStatus::Stopped;
    metadata.updated_at = updated_at;
    metadata.steps = vec![StepTaskMetadata {
        id: "recovered".to_owned(),
        harness: Some(HarnessKind::FakeCodex),
        mode: StepMode::ReadOnly,
        status: StepStatus::Running,
        pending_question: None,
        attempts: 1,
        worktree: None,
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
        started_at: Some(started_at),
        completed_at: None,
    }];
    let task_id = metadata.id;
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    let mut app = test_app(root);
    app.dashboard_max_age_hours = 0;
    app.dashboard_max_age_hours_config = Some(0);
    app.icon_mode = IconMode::Ascii;
    app.recent_tasks = vec![RecentTask {
        metadata,
        task_dir: store.root().to_path_buf(),
    }];

    let buffer = render_to_buffer(&mut app, 120, 28);
    let text = buffer_to_text(&buffer);
    let label = text_position(&buffer, "recovered").unwrap();
    let resume = main_hit(&app, |kind| {
        matches!(
            kind,
            MainContentHitKind::DashboardAction {
                selection: TaskCardSelection::Recent(id),
                action: DashboardCardAction::Resume,
            } if *id == task_id
        )
    });

    assert!(text.contains("2m05s"));
    assert!(text.contains(" r resume "));
    assert_eq!(buffer[label].fg, app.palette.warning);
    assert_ne!(buffer[label].fg, app.palette.accent);
    assert!(!buffer[label].modifier.contains(Modifier::BOLD));
    assert!(resume.area.width > 0);
}

#[test]
fn dashboard_running_status_label_uses_warning_after_retry_attempt() {
    let (_temp, root) = temp_root();
    let mut run = dashboard_recent_task(&root, "retry status color", TaskStatus::Running);
    run.metadata.steps[0].status = StepStatus::Running;
    run.metadata.steps[0].attempts = 2;
    let mut app = test_app(root);
    app.recent_tasks = vec![run];

    let buffer = render_to_buffer(&mut app, 100, 24);
    let status = text_position(&buffer, "RUNNING").unwrap();

    assert_eq!(buffer[status].fg, app.palette.warning);
}

#[test]
fn dashboard_committed_run_with_retained_patch_is_done_without_apply_action() {
    let (_temp, root) = temp_root();
    let now = OffsetDateTime::now_utc();
    let created_at = now - time::Duration::hours(1);
    let mut apply_ready =
        dashboard_recent_task(&root, "alpha finished with patch", TaskStatus::Completed);
    set_dashboard_card_sort_times(
        &mut apply_ready,
        Some(now - time::Duration::minutes(1)),
        created_at,
        now,
    );
    let apply_ready_id = apply_ready.metadata.id;
    write_dashboard_final_patch(&apply_ready);
    let mut running = dashboard_recent_task(&root, "beta running", TaskStatus::Running);
    set_dashboard_card_sort_times(&mut running, Some(now), created_at, now);
    let running_id = running.metadata.id;
    let mut committed = dashboard_recent_task(&root, "gamma committed", TaskStatus::Completed);
    set_dashboard_card_sort_times(
        &mut committed,
        Some(now - time::Duration::minutes(2)),
        created_at,
        now,
    );
    let committed_id = committed.metadata.id;
    mark_recent_task_committed(&mut committed);
    write_dashboard_final_patch(&committed);
    let mut app = test_app(root);
    app.set_side_panel_visible(false);
    app.recent_tasks = vec![apply_ready, running, committed];

    let buffer = render_to_buffer(&mut app, 220, 34);
    let text = buffer_to_text(&buffer);
    let running_card = main_hit_with_scope(
        &app,
        TaskDetailHitScope::Dashboard,
        |kind| matches!(kind, MainContentHitKind::DashboardCard(TaskCardSelection::Recent(id)) if *id == running_id),
    );
    let apply_ready_card = main_hit_with_scope(
        &app,
        TaskDetailHitScope::Dashboard,
        |kind| matches!(kind, MainContentHitKind::DashboardCard(TaskCardSelection::Recent(id)) if *id == apply_ready_id),
    );
    let committed_card = main_hit_with_scope(
        &app,
        TaskDetailHitScope::Dashboard,
        |kind| matches!(kind, MainContentHitKind::DashboardCard(TaskCardSelection::Recent(id)) if *id == committed_id),
    );
    let done_heading = text_position(&buffer, "Done").expect("done heading");

    assert!(text.contains("COMMITTED"), "{text}");
    assert!(!dashboard_action_hit_exists(
        &app,
        TaskCardSelection::Recent(committed_id),
        DashboardCardAction::Apply
    ));
    assert!(running_card.area.y < done_heading.1);
    assert!(apply_ready_card.area.y < done_heading.1);
    assert!(committed_card.area.y > done_heading.1);
}

#[test]
fn dashboard_pr_created_run_with_retained_patch_is_done_without_apply_action() {
    let (_temp, root) = temp_root();
    let now = OffsetDateTime::now_utc();
    let created_at = now - time::Duration::hours(1);
    let mut running = dashboard_recent_task(&root, "alpha running", TaskStatus::Running);
    set_dashboard_card_sort_times(&mut running, Some(now), created_at, now);
    let running_id = running.metadata.id;
    let mut pr_created = dashboard_recent_task(&root, "beta pr created", TaskStatus::Completed);
    set_dashboard_card_sort_times(
        &mut pr_created,
        Some(now - time::Duration::minutes(1)),
        created_at,
        now,
    );
    let pr_created_id = pr_created.metadata.id;
    mark_recent_task_pr_created(&mut pr_created);
    write_dashboard_final_patch(&pr_created);
    let mut app = test_app(root);
    app.set_side_panel_visible(false);
    app.recent_tasks = vec![running, pr_created];

    let buffer = render_to_buffer(&mut app, 180, 32);
    let text = buffer_to_text(&buffer);
    let running_card = main_hit_with_scope(
        &app,
        TaskDetailHitScope::Dashboard,
        |kind| matches!(kind, MainContentHitKind::DashboardCard(TaskCardSelection::Recent(id)) if *id == running_id),
    );
    let pr_created_card = main_hit_with_scope(
        &app,
        TaskDetailHitScope::Dashboard,
        |kind| matches!(kind, MainContentHitKind::DashboardCard(TaskCardSelection::Recent(id)) if *id == pr_created_id),
    );
    let done_heading = text_position(&buffer, "Done").expect("done heading");

    assert!(text.contains("PR-CREATED"), "{text}");
    assert!(!dashboard_action_hit_exists(
        &app,
        TaskCardSelection::Recent(pr_created_id),
        DashboardCardAction::Apply
    ));
    assert!(running_card.area.y < done_heading.1);
    assert!(pr_created_card.area.y > done_heading.1);
}

#[test]
fn dashboard_blocked_run_uses_error_border_over_retry_and_selection() {
    let (_temp, root) = temp_root();
    let mut run = dashboard_recent_task(&root, "blocked retry", TaskStatus::Blocked);
    run.metadata.steps[0].attempts = 2;
    let mut app = test_app(root);
    app.recent_tasks = vec![run];

    let buffer = render_to_buffer(&mut app, 100, 24);
    let card = main_hit(&app, |kind| {
        matches!(
            kind,
            MainContentHitKind::DashboardCard(TaskCardSelection::Recent(_))
        )
    });

    assert_eq!(buffer[(card.area.x, card.area.y)].fg, app.palette.error);
    assert_eq!(
        buffer[(card.area.x + 1, card.area.y + 2)].fg,
        app.palette.error
    );
    assert_ne!(buffer[(card.area.x, card.area.y)].fg, app.palette.warning);
    assert_ne!(buffer[(card.area.x, card.area.y)].fg, app.palette.accent);
}

#[test]
fn dashboard_action_hitboxes_stop_before_right_inner_padding() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    app.set_side_panel_visible(false);
    app.icon_mode = IconMode::Ascii;
    app.recent_tasks = vec![dashboard_recent_task(
        &root,
        "action padding hitbox",
        TaskStatus::Completed,
    )];

    render_to_buffer(&mut app, 80, 24);
    let card = main_hit(&app, |kind| {
        matches!(
            kind,
            MainContentHitKind::DashboardCard(TaskCardSelection::Recent(_))
        )
    });
    let right_padding_start = card.area.x + card.area.width - 3;

    let action_hits = app
        .layout
        .main_content_hits
        .iter()
        .filter(|hit| {
            matches!(
                hit.kind,
                MainContentHitKind::DashboardAction {
                    selection: TaskCardSelection::Recent(_),
                    ..
                }
            )
        })
        .collect::<Vec<_>>();
    assert!(!action_hits.is_empty());

    for hit in action_hits {
        assert!(
            hit.area.x + hit.area.width <= right_padding_start,
            "action hitbox {hit:?} extended into right padding starting at x={right_padding_start}"
        );
    }
}

#[test]
fn dashboard_step_output_hitboxes_stop_before_right_inner_padding() {
    let (_temp, root) = temp_root();
    let mut run = dashboard_recent_task(&root, "artifact padding hitbox", TaskStatus::Completed);
    run.metadata.steps = vec![StepTaskMetadata {
        id: "very_long_artifact_step_label".to_owned(),
        harness: Some(HarnessKind::FakeCodex),
        mode: StepMode::ReadOnly,
        status: StepStatus::Completed,
        pending_question: None,
        attempts: 1,
        worktree: None,
        artifact: Some("artifacts/very_long_artifact_step_label.json".to_owned()),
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
    let task_id = run.metadata.id;
    let mut app = test_app(root);
    app.set_side_panel_visible(false);
    app.icon_mode = IconMode::Ascii;
    app.recent_tasks = vec![run];

    render_to_buffer(&mut app, 80, 25);
    let card = main_hit(&app, |kind| {
        matches!(
            kind,
            MainContentHitKind::DashboardCard(TaskCardSelection::Recent(id)) if *id == task_id
        )
    });
    let output = main_hit(&app, |kind| {
        matches!(
            kind,
            MainContentHitKind::DashboardStepOutput {
                selection: TaskCardSelection::Recent(id),
                step_index: 0,
            } if *id == task_id
        )
    });
    let right_padding_start = card.area.x + card.area.width - 3;

    assert!(
        output.area.x + output.area.width <= right_padding_start,
        "step output hitbox {output:?} extended into right padding starting at x={right_padding_start}"
    );
}

#[test]
fn dashboard_cleanup_action_uses_trash_icon_and_aligned_hitbox() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    app.icon_mode = IconMode::Unicode;
    app.recent_tasks = vec![dashboard_recent_task(
        &root,
        "trash-action",
        TaskStatus::Completed,
    )];

    let buffer = render_to_buffer(&mut app, 120, 24);
    let text = buffer_to_text(&buffer);
    let cleanup = main_hit(&app, |kind| {
        matches!(
            kind,
            MainContentHitKind::DashboardAction {
                action: DashboardCardAction::Cleanup,
                ..
            }
        )
    });
    let hit_text = buffer_row_text(&buffer, cleanup.area.y, cleanup.area.x, cleanup.area.width);

    assert!(text.contains(" 🗑︎ clean "));
    assert!(!text.contains("[⌫ clean]"));
    assert!(hit_text.contains(" 🗑︎ clean "));
    assert_eq!(
        cleanup.area.width,
        unicode_width::UnicodeWidthStr::width(" 🗑︎ clean ") as u16
    );
}

#[test]
fn dashboard_active_blocked_cleanup_resolves_task_id_and_clears_stale_active() {
    let (_temp, root) = temp_root();
    let run = reworkable_tests_blocked_task(&root);
    let task_id = run.metadata.id;
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    app.icon_mode = IconMode::Ascii;
    app.recent_tasks = vec![run.clone()];
    let task_key = insert_scheduler_task(
        &mut app,
        &run,
        super::super::scheduler::ActiveTaskPhase::Running,
    );
    app.selected_task_card = Some(TaskCardSelection::Active(task_key));
    app.open_core_tab(MainView::Dashboard);
    render_to_text(&mut app, 130, 24);
    let cleanup = main_hit(&app, |kind| {
        matches!(
            kind,
            MainContentHitKind::DashboardAction {
                selection: TaskCardSelection::Active(key),
                action: DashboardCardAction::Cleanup,
            } if *key == task_key
        )
    });

    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            cleanup.area.x,
            cleanup.area.y,
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert!(matches!(
        app.confirmation.as_ref().map(|(_, action)| action),
        Some(ConfirmAction::CleanupSelected { task_id: id }) if *id == task_id
    ));
    let action = app.confirmation.take().expect("cleanup confirmation").1;
    assert!(!app.execute_confirmed(action, &app_tx, &log_tx).unwrap());
    assert!(!app.active_tasks.contains_key(&task_key));
    assert!(
        app.active_tasks
            .values()
            .all(|active| active.task_id != Some(task_id))
    );
    assert!(ArtifactStore::open(&root, task_id).is_err());

    app.open_core_tab(MainView::Dashboard);
    render_to_text(&mut app, 130, 24);
    assert!(!app.layout.main_content_hits.iter().any(|hit| matches!(
        hit.kind,
        MainContentHitKind::DashboardCard(TaskCardSelection::Active(key)) if key == task_key
    )));
}

#[test]
fn dashboard_cleanup_refuses_active_execution_owner_and_keeps_task_until_retry() {
    let (_temp, root) = temp_root();
    let mut metadata = TaskMetadata::new("test", root.clone(), None, TaskKind::Workflow, 1);
    metadata.status = TaskStatus::Stopped;
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    let task_id = metadata.id;
    let run = RecentTask {
        metadata,
        task_dir: store.root().to_path_buf(),
    };
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    app.recent_tasks = vec![run.clone()];
    let task_key = insert_scheduler_task(
        &mut app,
        &run,
        super::super::scheduler::ActiveTaskPhase::Running,
    );
    let execution_lock = store.try_acquire_execution_lock().unwrap().unwrap();

    assert!(
        !app.execute_confirmed(ConfirmAction::CleanupSelected { task_id }, &app_tx, &log_tx,)
            .unwrap()
    );
    assert!(
        app.error_message
            .as_deref()
            .is_some_and(|message| message.contains("active execution owner"))
    );
    assert!(store.root().exists());
    assert!(app.active_tasks.contains_key(&task_key));

    drop(execution_lock);
    app.error_message = None;
    assert!(
        !app.execute_confirmed(ConfirmAction::CleanupSelected { task_id }, &app_tx, &log_tx,)
            .unwrap()
    );
    assert!(app.error_message.is_none());
    assert!(!store.root().exists());
    assert!(!app.active_tasks.contains_key(&task_key));
}

#[test]
fn dashboard_active_blocked_resume_clears_stale_active_and_enqueues_resume() {
    let (_temp, root) = temp_root();
    let run = reworkable_git_conflict_blocked_task(&root);
    let task_id = run.metadata.id;
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    app.icon_mode = IconMode::Ascii;
    app.max_active_tasks = 0;
    app.recent_tasks = vec![run.clone()];
    let stale_key = insert_scheduler_task(
        &mut app,
        &run,
        super::super::scheduler::ActiveTaskPhase::Running,
    );
    app.selected_task_card = Some(TaskCardSelection::Active(stale_key));
    app.open_core_tab(MainView::Dashboard);
    render_to_text(&mut app, 130, 24);
    let resume = main_hit(&app, |kind| {
        matches!(
            kind,
            MainContentHitKind::DashboardAction {
                selection: TaskCardSelection::Active(key),
                action: DashboardCardAction::Resume,
            } if *key == stale_key
        )
    });

    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            resume.area.x,
            resume.area.y,
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert!(app.confirmation.is_none());
    assert!(app.error_message.is_none());
    assert_eq!(
        app.status_message.as_deref(),
        Some(format!("queued resume {task_id}").as_str())
    );
    assert!(!app.active_tasks.contains_key(&stale_key));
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
fn dashboard_r_shortcut_refreshes_instead_of_resuming_blocked_run() {
    let (_temp, root) = temp_root();
    let run = reworkable_git_conflict_blocked_task(&root);
    let task_id = run.metadata.id;
    let (mut app, app_tx, _) = test_app_with_channels(root.clone());
    app.max_active_tasks = 0;
    app.recent_tasks = vec![run];
    app.selected_task_card = Some(TaskCardSelection::Recent(task_id));

    drive_core_tab_key(
        &mut app,
        MainView::Dashboard,
        KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE),
        &app_tx,
    );

    assert!(app.confirmation.is_none());
    assert!(app.error_message.is_none());
    assert_eq!(
        app.status_message.as_deref(),
        Some("project state refreshed")
    );
    assert!(app.active_tasks.is_empty());
    let store = ArtifactStore::open(&root, task_id).unwrap();
    assert_eq!(store.read_metadata().unwrap().status, TaskStatus::Blocked);
}

#[test]
fn dashboard_visible_active_live_question_hides_resume_action() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    let (task_key, _) = seed_active_task_tab(&mut app, "test");
    let task_id = uuid::Uuid::new_v4();
    let (answer_tx, _answer_rx) = mpsc::unbounded_channel();
    seed_live_user_question(
        &mut app,
        task_key,
        task_id,
        answer_tx,
        "Choose.",
        vec![UserQuestionOption {
            label: "Proceed".to_owned(),
            description: String::new(),
            recommended: true,
        }],
    );
    app.open_core_tab(MainView::Dashboard);

    render_to_text(&mut app, 110, 24);

    assert_eq!(
        app.visible_dashboard_user_question_dialog_owner(),
        Some(TaskCardSelection::Active(task_key))
    );
    assert!(!dashboard_action_hit_exists(
        &app,
        TaskCardSelection::Active(task_key),
        DashboardCardAction::Resume
    ));
    assert!(dashboard_action_hit_exists(
        &app,
        TaskCardSelection::Active(task_key),
        DashboardCardAction::Abort
    ));
}

#[test]
fn dashboard_resume_action_includes_runnable_blocked_tasks_only() {
    let (_temp, root) = temp_root();
    let tests = reworkable_tests_blocked_task(&root);
    let tests_id = tests.metadata.id;
    let review = reworkable_review_blocked_task(&root);
    let review_id = review.metadata.id;
    let mut dependency = queued_recent_task(
        &root,
        "dependency blocked",
        OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(1),
    );
    dependency.metadata.status = TaskStatus::Blocked;
    dependency.metadata.depends_on = vec![uuid::Uuid::new_v4()];
    write_json(
        task_metadata_path(&dependency.task_dir),
        &dependency.metadata,
    )
    .unwrap();
    let dependency_id = dependency.metadata.id;
    let mut pre_execution = queued_mutating_recent_task(
        &root,
        "pre-execution blocked",
        OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(2),
        "change same parser",
        "# Plan\nUpdate src/lib.rs",
    );
    pre_execution.metadata.status = TaskStatus::Blocked;
    write_json(
        task_metadata_path(&pre_execution.task_dir),
        &pre_execution.metadata,
    )
    .unwrap();
    write_resume_manifest(&pre_execution);
    let pre_execution_id = pre_execution.metadata.id;
    let git = reworkable_git_conflict_blocked_task(&root);
    let git_id = git.metadata.id;
    let stale_head = stale_head_blocked_task(&root);
    let stale_head_id = stale_head.metadata.id;
    let generic = dashboard_recent_task(&root, "generic blocked", TaskStatus::Blocked);
    let generic_id = generic.metadata.id;
    let mut app = test_app(root);
    app.icon_mode = IconMode::Ascii;
    app.recent_tasks = vec![
        tests,
        review,
        dependency,
        pre_execution,
        git,
        stale_head,
        generic,
    ];
    app.open_core_tab(MainView::Dashboard);

    let text = render_to_text(&mut app, 160, 80);

    assert!(text.contains("resume"));
    assert!(app.layout.main_content_hits.iter().any(|hit| matches!(
        hit.kind,
        MainContentHitKind::DashboardAction {
            selection: TaskCardSelection::Recent(id),
            action: DashboardCardAction::Resume
        } if id == tests_id
    )));
    assert!(app.layout.main_content_hits.iter().any(|hit| matches!(
        hit.kind,
        MainContentHitKind::DashboardAction {
            selection: TaskCardSelection::Recent(id),
            action: DashboardCardAction::Resume
        } if id == review_id
    )));
    assert!(app.layout.main_content_hits.iter().any(|hit| matches!(
        hit.kind,
        MainContentHitKind::DashboardAction {
            selection: TaskCardSelection::Recent(id),
            action: DashboardCardAction::Resume
        } if id == dependency_id
    )));
    assert!(app.layout.main_content_hits.iter().any(|hit| matches!(
        hit.kind,
        MainContentHitKind::DashboardAction {
            selection: TaskCardSelection::Recent(id),
            action: DashboardCardAction::Resume
        } if id == pre_execution_id
    )));
    assert!(app.layout.main_content_hits.iter().any(|hit| matches!(
        hit.kind,
        MainContentHitKind::DashboardAction {
            selection: TaskCardSelection::Recent(id),
            action: DashboardCardAction::Resume
        } if id == git_id
    )));
    assert!(app.layout.main_content_hits.iter().any(|hit| matches!(
        hit.kind,
        MainContentHitKind::DashboardAction {
            selection: TaskCardSelection::Recent(id),
            action: DashboardCardAction::Resume
        } if id == stale_head_id
    )));
    assert!(!app.layout.main_content_hits.iter().any(|hit| matches!(
        hit.kind,
        MainContentHitKind::DashboardAction {
            selection: TaskCardSelection::Recent(id),
            action: DashboardCardAction::Resume
        } if id == generic_id
    )));
}

#[test]
fn dashboard_step_output_click_opens_output_artifacts_for_step() {
    let (_temp, root) = temp_root();
    let run = reworkable_tests_blocked_task(&root);
    let task_id = run.metadata.id;
    let mut app = test_app(root);
    app.icon_mode = IconMode::Ascii;
    app.recent_tasks = vec![run];
    app.open_core_tab(MainView::Dashboard);
    render_to_text(&mut app, 130, 28);
    let tests_hit = main_hit(&app, |kind| {
        matches!(
            kind,
            MainContentHitKind::DashboardStepOutput {
                selection: TaskCardSelection::Recent(id),
                step_index: 1
            } if *id == task_id
        )
    });

    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        tests_hit.area.x,
        tests_hit.area.y,
    ));
    render_to_text(&mut app, 170, 24);

    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Task(tab))
            if tab.task_id == task_id
                && tab.output.focus == TaskOutputFocus::Content
    ));
}

#[test]
fn dashboard_review_rework_opens_latest_implement_output_and_original_review() {
    let (_temp, root) = temp_root();
    let mut run = reworkable_review_blocked_task(&root);
    let id = run.metadata.id;
    crate::task_runner::reject_plan_approval(&root, id, "review", "fix it").unwrap();
    let store = ArtifactStore::open(&root, id).unwrap();
    run.metadata = store.read_metadata().unwrap();
    let now = OffsetDateTime::now_utc();
    let implement = run.metadata.step_mut("implement").unwrap();
    implement.mark_running(None);
    let attempt = implement.attempts;
    let sequence = run
        .metadata
        .record_step_execution_start("implement", attempt, now);
    let output = "03-implement/output.json";
    run.metadata
        .step_mut("implement")
        .unwrap()
        .mark_completed(output.into());
    run.metadata.complete_step_execution(sequence, now);
    store.replace_metadata(&run.metadata).unwrap();
    let transcript = "03-implement/transcript.md";
    fs::create_dir_all(run.task_dir.join("03-implement")).unwrap();
    fs::write(
        run.task_dir.join(transcript),
        encoded_transcript(&TranscriptEvent::agent("Revising implementation")),
    )
    .unwrap();

    let mut app = test_app(root);
    app.recent_tasks = vec![run];
    let card = TaskCardSelection::Recent(id);
    let assert_selected = |app: &mut TuiApp, step: &str, expected: &str| {
        let state = app
            .task_output_state_for_tab(app.active_tab_id().unwrap())
            .unwrap();
        assert!(matches!(
            &state.entries[state.selected_output],
            TaskOutputEntry::File { step_id, path, .. } if step_id == step && path == expected
        ));
    };

    app.open_core_tab(MainView::Dashboard);
    app.open_dashboard_step_output(card, 0);
    let preview = app.pending_completion_result_dialog().unwrap();
    assert_eq!(preview.execution, Some(sequence));
    assert!(matches!(preview.result, CompletionResult::Unavailable(_)));
    app.handle_completion_result_dialog_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    let browser = app.active_tab_id().unwrap();
    assert_selected(&mut app, "implement", transcript);

    write_json(
        store.root().join(output),
        &json!({
            "summary": "Revised implementation",
            "validation_summary": "Checked",
            "changed_files": [],
            "file_line_stats": null,
            "patch_artifact": null
        }),
    )
    .unwrap();
    app.open_core_tab(MainView::Dashboard);
    app.open_dashboard_step_output(card, 0);
    let preview = app.pending_completion_result_dialog().unwrap();
    assert_eq!(preview.title, "Implement");
    assert!(matches!(
        &preview.result,
        CompletionResult::Implementation(result, _) if result.summary == "Revised implementation"
    ));
    app.handle_completion_result_dialog_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert_eq!(app.active_tab_id(), Some(browser));
    assert_selected(&mut app, "implement", output);

    app.open_core_tab(MainView::Dashboard);
    app.open_dashboard_step_output(card, 1);
    assert_selected(&mut app, "review", "02-review/output.json");
}

#[test]
fn dashboard_no_output_step_preview_opens_default_task_output() {
    let (_temp, root) = temp_root();
    let mut metadata = TaskMetadata::new("mixed output", root.clone(), None, TaskKind::Workflow, 1);
    metadata.status = TaskStatus::Completed;
    metadata.steps = vec![
        StepTaskMetadata {
            id: "plan".to_owned(),
            harness: Some(HarnessKind::FakeCodex),
            mode: StepMode::ReadOnly,
            status: StepStatus::Completed,
            pending_question: None,
            attempts: 1,
            worktree: None,
            artifact: Some("artifacts/plan.json".to_owned()),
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
        },
        StepTaskMetadata {
            id: "review".to_owned(),
            harness: Some(HarnessKind::FakeCodex),
            mode: StepMode::ReadOnly,
            status: StepStatus::Completed,
            pending_question: None,
            attempts: 1,
            worktree: None,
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
        },
    ];
    record_test_step_executions(&mut metadata);
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    write_json(
        store.artifact_path("plan"),
        &serde_json::json!({"summary": "default output"}),
    )
    .unwrap();
    let task_id = metadata.id;
    let run = RecentTask {
        task_dir: store.root().to_path_buf(),
        metadata,
    };
    let mut app = test_app(root);
    app.icon_mode = IconMode::Ascii;
    app.recent_tasks = vec![run];
    app.open_core_tab(MainView::Dashboard);
    render_to_text(&mut app, 130, 25);
    let review_hit = main_hit(&app, |kind| {
        matches!(
            kind,
            MainContentHitKind::DashboardStepOutput {
                selection: TaskCardSelection::Recent(id),
                step_index: 1
            } if *id == task_id
        )
    });

    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        review_hit.area.x,
        review_hit.area.y,
    ));

    let text = render_to_text(&mut app, 130, 25);
    assert!(text.contains("Result unavailable"), "{text}");
    app.handle_completion_result_dialog_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Task(tab))
            if tab.task_id == task_id
                && tab.output.expanded_folders.contains("exec:1")
                && !tab.output.expanded_folders.contains("exec:2")
                && tab.output.selected == 2
                && tab.output.focus == TaskOutputFocus::Content
    ));
}

#[test]
fn dashboard_truncation_step_tokens_are_not_clickable() {
    let (_temp, root) = temp_root();
    let mut run = dashboard_recent_task(&root, "truncated steps", TaskStatus::Completed);
    run.metadata.steps = (0..10)
        .map(|index| StepTaskMetadata {
            id: format!("very_long_step_name_{index}"),
            harness: Some(HarnessKind::FakeCodex),
            mode: StepMode::ReadOnly,
            status: StepStatus::Completed,
            pending_question: None,
            attempts: 1,
            worktree: None,
            artifact: Some(format!("artifacts/very_long_step_name_{index}.json")),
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
        })
        .collect();
    let mut app = test_app(root);
    app.set_side_panel_visible(false);
    app.icon_mode = IconMode::Ascii;
    app.recent_tasks = vec![run];

    render_to_text(&mut app, 64, 20);

    let step_hits = app
        .layout
        .main_content_hits
        .iter()
        .filter(|hit| matches!(hit.kind, MainContentHitKind::DashboardStepOutput { .. }))
        .count();
    assert!(step_hits < 10);
    assert!(!app.layout.main_content_hits.iter().any(|hit| {
        matches!(
            hit.kind,
            MainContentHitKind::DashboardStepOutput {
                step_index: usize::MAX,
                ..
            }
        )
    }));
}

#[test]
fn dashboard_step_output_repeated_click_reuses_task_output_tab() {
    let (_temp, root) = temp_root();
    let run = reworkable_tests_blocked_task(&root);
    let task_id = run.metadata.id;
    let mut app = test_app(root);
    app.icon_mode = IconMode::Ascii;
    app.recent_tasks = vec![run];
    app.open_core_tab(MainView::Dashboard);
    render_to_text(&mut app, 130, 28);
    let tests_hit = main_hit(&app, |kind| {
        matches!(
            kind,
            MainContentHitKind::DashboardStepOutput {
                selection: TaskCardSelection::Recent(id),
                step_index: 1
            } if *id == task_id
        )
    });

    for _ in 0..2 {
        app.handle_mouse_event(mouse(
            MouseEventKind::Down(MouseButton::Left),
            tests_hit.area.x,
            tests_hit.area.y,
        ));
    }

    let task_tabs = app
        .tabs
        .iter()
        .filter(|tab| matches!(&tab.kind, MainTabKind::Task(run) if run.task_id == task_id))
        .count();
    assert_eq!(task_tabs, 1);
}

#[test]
fn dashboard_d_still_opens_doctor() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.focus_pane = FocusPane::Main;

    app.handle_key(
        KeyEvent::new(KeyCode::Char('d'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Core(MainView::Doctor))
    ));
}

#[test]
fn dashboard_resume_reopens_hidden_checkpoint_dialogs() {
    for (presentation, title) in [
        (
            UserQuestionPresentation::Checkpoint {
                step: "implement".to_owned(),
            },
            "Workflow Checkpoint",
        ),
        (
            UserQuestionPresentation::Checkpoint {
                step: "tests".to_owned(),
            },
            "Tests",
        ),
        (
            UserQuestionPresentation::Failure {
                step: "approval".to_owned(),
            },
            "Step Failure",
        ),
        (
            UserQuestionPresentation::Checkpoint {
                step: "gate".to_owned(),
            },
            "Workflow Checkpoint",
        ),
        (
            UserQuestionPresentation::PlanApproval {
                plan_step: "plan".to_owned(),
            },
            "Plan Checkpoint",
        ),
        (
            UserQuestionPresentation::ReviewApproval {
                review_step: "review".to_owned(),
            },
            "! Review found blocking issues",
        ),
        (
            UserQuestionPresentation::GitConflictResolution {
                step: "git".to_owned(),
            },
            "Conflict Resolution",
        ),
    ] {
        let (_temp, root) = temp_root();
        let run = waiting_question_task_with_id(
            &root,
            None,
            "checkpoint",
            "approval",
            "Continue?",
            presentation,
            OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
        );
        let (mut app, app_tx, log_tx) = test_app_with_channels(root);
        app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));

        let text = render_to_text(&mut app, 170, 30);
        assert!(text.contains(title));
        let selection = TaskCardSelection::Recent(run.metadata.id);
        let press = |app: &mut TuiApp, code| {
            app.handle_key(KeyEvent::new(code, KeyModifiers::NONE), &app_tx, &log_tx)
                .unwrap();
        };
        let retry = title != "Conflict Resolution";
        if retry {
            press(&mut app, KeyCode::Char('r'));
            app.handle_paste("draft").unwrap();
            press(&mut app, KeyCode::Left);
        }
        for _ in 0..2 {
            press(&mut app, KeyCode::Esc);
            assert!(app.pending_user_question_dialog().is_none());
            assert!(app.plan_approval_feedback.is_none());
            app.refresh_tasks();
            assert!(!render_to_text(&mut app, 170, 30).contains(title));
            click_dashboard_resume(&mut app, selection, &app_tx, &log_tx);
            assert!(app.plan_approval_feedback.is_none());
            if retry {
                press(&mut app, KeyCode::Char('r'));
                let edit = &app.plan_approval_feedback.as_ref().unwrap().edit;
                assert_eq!(edit.text, "draft");
                assert_eq!(edit.cursor, 4);
            }
        }
        let text = render_to_text(&mut app, 170, 30);
        assert!(app.confirmation.is_none());
        assert!(app.active_tasks.is_empty());
        assert!(text.contains(title));
    }
}

#[test]
fn dashboard_resume_reopens_blocked_tests_and_review_dialogs() {
    for (kind, expected) in [
        (
            "tests",
            UserQuestionPresentation::Checkpoint {
                step: "tests".to_owned(),
            },
        ),
        (
            "review",
            UserQuestionPresentation::ReviewApproval {
                review_step: "review".to_owned(),
            },
        ),
    ] {
        let (_temp, root) = temp_root();
        let run = match kind {
            "tests" => reworkable_tests_blocked_task(&root),
            "review" => reworkable_review_blocked_task(&root),
            _ => unreachable!(),
        };
        let (mut app, app_tx, log_tx) = test_app_with_channels(root);
        app.recent_tasks = vec![run.clone()];
        let selection = TaskCardSelection::Recent(run.metadata.id);
        app.selected_task_card = Some(selection);
        click_dashboard_resume(&mut app, selection, &app_tx, &log_tx);
        app.handle_key(
            KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
        assert!(app.pending_user_question_dialog().is_none());
        click_dashboard_resume(&mut app, selection, &app_tx, &log_tx);
        let dialog = app
            .pending_user_question_dialog()
            .expect("blocked checkpoint dialog");

        assert_eq!(dialog.task_id, run.metadata.id);
        assert_eq!(dialog.presentation, expected);
        assert!(app.active_tasks.is_empty());
    }
}

#[tokio::test]
async fn fix_queue_preserves_selection_and_draft_and_reuses_pending_investigation() {
    let (_temp, root) = temp_git_root();
    let (mut app, tx, logs) = test_app_with_channels(root.clone());
    let (id, _) = write_step_error_task(
        &root,
        "test",
        TaskStatus::Failed,
        &[("implement", Some("token=verysecretvalue"))],
    );
    app.refresh_tasks();
    app.selected_task_card = Some(TaskCardSelection::Recent(id));
    app.queue_items = vec![write_task_delivery_queue_item(
        &root,
        id,
        QueueItemStatus::Conflict,
    )];
    app.open_core_tab(MainView::Queue);
    app.composer.prompt = "draft".into();
    let mut catalog = crate::prompt_catalog::PromptCatalog::load_from_owner(&root).unwrap();
    catalog
        .save_override(
            "tui.task.why",
            "Explain carefully {{source_prompt}}".into(),
            vec![],
        )
        .unwrap();
    let before = fs::read(task_metadata_path(&task_root(&root, id))).unwrap();
    {
        let _guard = super::super::guarded_fs::forbid_io();
        for width in [55, 55, 140, 140] {
            assert!(render_to_text(&mut app, width, 32).contains("[ F Fix ]"));
        }
    }
    let origin = app.queue_fix().unwrap();
    let area = main_hit_with_scope(
        &app,
        TaskDetailHitScope::Tab,
        |kind| matches!(kind, MainContentHitKind::QueueAction(QueueAction::Fix(o)) if *o == origin),
    )
    .area;
    let mut passive = test_app(root.clone());
    assert!(!passive.launch_fix(Some(origin), &tx));
    assert_passive_error(&passive);
    assert_eq!(origin.pending(&root).unwrap(), None);
    drop(passive);
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        area.x,
        area.y,
    ));
    let ask = origin.pending(&root).unwrap().unwrap();
    let m = ArtifactStore::open(&root, ask)
        .unwrap()
        .read_metadata()
        .unwrap();
    assert!(m.title.starts_with("Fix failure in"));
    assert!(m.prompt.contains("Explain carefully"));
    let manifest =
        crate::launch_manifest::read_tui_launch_manifest(&task_root(&root, ask)).unwrap();
    assert_eq!(
        manifest.workflow_options().unwrap().diagnostic,
        Some(origin)
    );
    assert!(crate::diagnostic::Origin::workflow(&m).is_none());
    app.status_message = None;
    assert!(m.prompt.contains("[unavailable]"));
    assert!(!m.prompt.contains("verysecretvalue"));
    assert_eq!(app.selected_task_card, Some(TaskCardSelection::Recent(id)));
    app.focus_pane = FocusPane::Main;
    app.handle_key(
        KeyEvent::new(KeyCode::Char('F'), KeyModifiers::SHIFT),
        &tx,
        &logs,
    )
    .unwrap();
    assert!(
        app.status_message
            .as_ref()
            .unwrap()
            .contains(&ask.to_string())
    );
    assert_eq!(app.composer.prompt, "draft");
    let task_key = app.active_task_key_for_task_id(ask).unwrap();
    let task_dir = task_root(&root, ask);
    app.handle_task_event(
        task_key,
        TaskEvent::Started {
            task_id: ask,
            task_dir: task_dir.clone(),
        },
    );
    assert_eq!(app.selected_task_card, Some(TaskCardSelection::Recent(id)));
    app.handle_tui_message(TuiMessage::Task(TuiTaskMessage::Finished {
        task_key,
        result: Ok(crate::task_runner::TaskOutcome {
            task_id: ask,
            status: TaskStatus::Completed,
            task_dir,
        }),
    }));
    assert_eq!(app.selected_task_card, Some(TaskCardSelection::Recent(id)));
    drop(app);
    let mut restarted = test_app(root.clone());
    assert!(restarted.launch_fix(Some(origin), &tx));
    assert!(restarted.status_message.unwrap().contains(&ask.to_string()));
    assert_eq!(
        before,
        fs::read(task_metadata_path(&task_root(&root, id))).unwrap()
    );
}

#[test]
fn dashboard_task_actions_still_prompt_for_cleanup_and_abort() {
    let (_temp, root) = temp_root();
    let mut metadata = TaskMetadata::new("test", root.clone(), None, TaskKind::Workflow, 1);
    metadata.status = TaskStatus::Stopped;
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    let task_id = metadata.id;
    let mut app = test_app(root);
    app.recent_tasks = vec![RecentTask {
        metadata,
        task_dir: store.root().to_path_buf(),
    }];
    app.selected_task_card = Some(TaskCardSelection::Recent(task_id));

    app.confirm_cleanup_selected_run();
    assert!(matches!(
        app.confirmation.as_ref().map(|(_, action)| action),
        Some(ConfirmAction::CleanupSelected { task_id: id }) if *id == task_id
    ));

    app.confirmation = None;
    let (task_key, _) = seed_active_task_tab(&mut app, "test");
    app.active_tasks.get_mut(&task_key).unwrap().task_id = Some(task_id);
    app.selected_task_card = Some(TaskCardSelection::Active(task_key));
    app.confirm_abort_selected_task();
    assert!(matches!(
        app.confirmation.as_ref().map(|(_, action)| action),
        Some(ConfirmAction::AbortTask { task_key: key, .. }) if *key == task_key
    ));
}

#[test]
fn dashboard_resume_waiting_run_reopens_hidden_user_input_without_launching() {
    let (_temp, root) = temp_root();
    let mut metadata = TaskMetadata::new("ask", root.clone(), None, TaskKind::Workflow, 1);
    metadata.status = TaskStatus::WaitingForUser;
    metadata.steps = vec![StepTaskMetadata {
        id: "confirm".to_owned(),
        harness: Some(HarnessKind::FakeCodex),
        mode: StepMode::ReadOnly,
        status: StepStatus::WaitingForUser,
        pending_question: None,
        attempts: 0,
        worktree: None,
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
    let task_id = metadata.id;
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    store
        .write_question(
            "confirm",
            &serde_json::json!({
                "task_id": task_id,
                "step_id": "confirm",
                "presentation": UserQuestionPresentation::Question,
                "question": "Approve?",
                "options": [
                    {"label": "Proceed", "description": "Continue."}
                ],
                "output_schema": {"type": "object"}
            }),
        )
        .unwrap();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.selected_task_card = Some(TaskCardSelection::Recent(task_id));

    render_to_text(&mut app, 100, 30);
    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.pending_user_question_dialog().is_none());

    app.composer.prompt = "keep this".into();
    drive_core_tab_key(
        &mut app,
        MainView::Dashboard,
        KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE),
        &app_tx,
    );
    let text = render_to_text(&mut app, 100, 30);

    assert_eq!(app.composer.prompt, "keep this");
    assert!(app.confirmation.is_none());
    assert!(app.active_tasks.is_empty());
    assert!(text.contains("Question"));
    assert!(text.contains("Approve?"));
}

#[test]
fn dashboard_resume_persisted_waiting_run_with_draft_reveals_question_without_launching() {
    let (_temp, root) = temp_root();
    let run = waiting_question_task_with_id(
        &root,
        None,
        "ask",
        "confirm",
        "Persisted question after restart?",
        UserQuestionPresentation::Question,
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    let task_id = run.metadata.id;
    let store = ArtifactStore::open(&root, task_id).unwrap();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    app.selected_task_card = Some(TaskCardSelection::Recent(task_id));
    app.composer.prompt = "keep this draft".to_owned();
    app.composer.cursor = app.composer.prompt.len();

    let text = render_to_text(&mut app, 100, 30);
    assert!(text.contains("Question waiting"), "{text}");
    assert!(
        !text.contains("Persisted question after restart?"),
        "{text}"
    );
    assert!(dashboard_action_hit_exists(
        &app,
        TaskCardSelection::Recent(task_id),
        DashboardCardAction::Resume
    ));
    let resume = main_hit(&app, |kind| {
        matches!(
            kind,
            MainContentHitKind::DashboardAction {
                selection: TaskCardSelection::Recent(id),
                action: DashboardCardAction::Resume,
            } if *id == task_id
        )
    });

    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            resume.area.x,
            resume.area.y,
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let text = render_to_text(&mut app, 100, 30);

    assert!(app.confirmation.is_none());
    assert!(app.active_tasks.is_empty());
    assert_eq!(
        store.read_metadata().unwrap().status,
        TaskStatus::WaitingForUser
    );
    assert!(store.question_path("confirm").exists());
    assert!(text.contains("Question"));
    assert!(text.contains("Persisted question after restart?"));
    assert!(!text.contains("Question waiting"), "{text}");
}

#[tokio::test]
async fn dashboard_resume_stopped_and_failed_tasks_launches_without_confirmation() {
    for status in [TaskStatus::Stopped, TaskStatus::Failed] {
        let (_temp, root) = temp_root();
        let mut metadata = TaskMetadata::new("test", root.clone(), None, TaskKind::Workflow, 1);
        metadata.status = status;
        let task_id = metadata.id;
        let store = ArtifactStore::create(&root, &metadata).unwrap();
        let (mut app, app_tx, _) = test_app_with_channels(root);
        app.recent_tasks = vec![RecentTask {
            metadata,
            task_dir: store.root().to_path_buf(),
        }];
        app.selected_task_card = Some(TaskCardSelection::Recent(task_id));

        app.resume_selected_dashboard_task(&app_tx);

        assert!(app.confirmation.is_none());
        let active = app
            .active_tasks
            .values()
            .find(|active| active.task_id == Some(task_id))
            .expect("resumed run");
        assert!(active.detached);
        assert_eq!(active.tab_id, None);
        assert!(
            !app.tabs
                .iter()
                .any(|tab| matches!(tab.kind, MainTabKind::ActiveTask(_)))
        );
    }
}

#[tokio::test]
async fn dashboard_resume_stopped_graphless_workflow_rebuilds_start_manifest() {
    let (_temp, root) = temp_git_root();
    let (dependency, _) = write_completed_ask_task(&root, "ask", "Dependency", "# Done");
    let input = WorkflowInput {
        user_prompt: "Recover graphless resume".to_owned(),
        target: root.clone(),
        input: None,
        image_attachments: Vec::new(),
    };
    let mut metadata = TaskMetadata::new("ask", root.clone(), Some(input), TaskKind::Workflow, 1);
    metadata.status = TaskStatus::Stopped;
    metadata.depends_on = vec![dependency];
    metadata.labels = vec!["resume-label".to_owned()];
    metadata.favorite = true;
    let task_id = metadata.id;
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    let (mut app, app_tx, _) = test_app_with_channels(root.clone());
    app.max_active_tasks = 0;
    app.recent_tasks = vec![RecentTask {
        metadata,
        task_dir: store.root().to_path_buf(),
    }];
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
        .find(|active| active.task_id == Some(task_id))
        .expect("resumed graphless run");
    let queued_metadata = read_active_task_metadata(active);
    assert_eq!(queued_metadata.status, TaskStatus::Queued);
    assert_eq!(queued_metadata.depends_on, [dependency]);
    assert_eq!(queued_metadata.labels, ["resume-label"]);
    assert!(queued_metadata.favorite);
    assert!(queued_metadata.graph.is_some());
    assert!(!queued_metadata.steps.is_empty());
    assert!(
        queued_metadata
            .steps
            .iter()
            .all(|step| step.status == StepStatus::Pending)
    );

    let manifest_value: serde_json::Value = read_json(
        super::super::scheduler::tui_launch_manifest_path(active.task_dir.as_ref().unwrap()),
    )
    .unwrap();
    assert_eq!(manifest_value["operation"], "start");
    assert_eq!(manifest_value["workflow_id"], "ask");
    assert_eq!(manifest_value["options"]["depends_on"], json!([dependency]));
    assert_eq!(manifest_value["options"]["labels"], json!(["resume-label"]));
}

#[tokio::test]
async fn dashboard_resume_stale_head_blocked_run_resets_step_after_admission() {
    let (_temp, root) = temp_root();
    let run = stale_head_blocked_task(&root);
    let task_id = run.metadata.id;
    init_git_repo(&root);
    let blocked = run.metadata.step("review").unwrap().clone();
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
    let metadata = store.read_metadata().unwrap();
    let queued = metadata.step("review").unwrap();
    assert_eq!(queued.status, StepStatus::Blocked);
    assert_eq!(queued.error, blocked.error);
    assert_eq!(queued.artifact, blocked.artifact);
    crate::checkout_gate::admit(&store, &metadata, &TaskControl::default()).unwrap();
    let graph = metadata.graph.clone().unwrap();
    let mut metadata = metadata;
    crate::task_runner::prepare_blocked_resume_rework(&store, &mut metadata, &graph).unwrap();
    assert_eq!(metadata.status, TaskStatus::Queued);
    let review = metadata.step("review").unwrap();
    assert_eq!(review.status, StepStatus::Pending);
    assert_eq!(review.error, None);
    assert_eq!(review.artifact, None);
    assert_eq!(
        review.retry_state.lifecycle_refresh_stale_head_retries_used,
        1
    );
}

#[tokio::test]
async fn automatic_split_dashboard_resume_queues_without_approval() {
    let (_temp, root) = temp_git_root();
    let mut run = waiting_question_task_with_id(
        &root,
        None,
        "plan_implement_review",
        "plan",
        "Approve?",
        UserQuestionPresentation::PlanApproval {
            plan_step: "plan".into(),
        },
        OffsetDateTime::now_utc(),
    );
    run.metadata.mark_test_split_failure();
    run.metadata.status = TaskStatus::Blocked;
    let id = run.metadata.id;
    write_json(task_metadata_path(&run.task_dir), &run.metadata).unwrap();
    let (mut app, tx, _) = test_app_with_channels(root);
    app.max_active_tasks = 0;
    app.recent_tasks = vec![run];
    app.selected_task_card = Some(TaskCardSelection::Recent(id));
    project_fixture_tasks(&mut app);
    {
        let _guard = crate::tui::guarded_fs::forbid_io();
        for _ in 0..2 {
            render_to_text(&mut app, 140, 46);
        }
    }
    app.resume_selected_dashboard_task(&tx);
    assert!(app.pending_user_question_dialog().is_none());
    assert!(
        app.active_tasks
            .values()
            .any(|active| active.task_id == Some(id)),
        "{:?}",
        app.error_message
    );
}

#[tokio::test]
async fn dashboard_resume_lifecycle_refresh_scope_blocked_run_resets_step_after_admission() {
    let (_temp, root) = temp_root();
    let run = lifecycle_refresh_scope_blocked_task(&root);
    let task_id = run.metadata.id;
    init_git_repo(&root);
    let blocked = run.metadata.step("tests").unwrap().clone();
    let (mut app, app_tx, _) = test_app_with_channels(root.clone());
    app.max_active_tasks = 0;
    app.recent_tasks = vec![run];
    app.selected_task_card = Some(TaskCardSelection::Recent(task_id));

    app.resume_selected_dashboard_task(&app_tx);

    assert!(app.confirmation.is_none());
    assert!(app.pending_user_question_dialog().is_none());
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
    let metadata = store.read_metadata().unwrap();
    let queued = metadata.step("tests").unwrap();
    assert_eq!(queued.status, StepStatus::Blocked);
    assert_eq!(queued.error, blocked.error);
    assert_eq!(queued.artifact, blocked.artifact);
    crate::checkout_gate::admit(&store, &metadata, &TaskControl::default()).unwrap();
    let graph = metadata.graph.clone().unwrap();
    let mut metadata = metadata;
    crate::task_runner::prepare_blocked_resume_rework(&store, &mut metadata, &graph).unwrap();
    assert_eq!(metadata.status, TaskStatus::Queued);
    let implement = metadata.step("implement").unwrap();
    assert_eq!(implement.status, StepStatus::Completed);
    assert!(
        implement
            .artifact
            .as_deref()
            .is_some_and(|path| path.ends_with("/output.json"))
    );
    assert!(
        implement
            .patch
            .as_deref()
            .is_some_and(|path| path.ends_with("/patch.patch"))
    );
    assert!(store.artifact_path("implement").exists());
    assert!(store.patch_path("implement").exists());
    let tests = metadata.step("tests").unwrap();
    assert_eq!(tests.status, StepStatus::Pending);
    assert_eq!(tests.error, None);
    assert_eq!(tests.artifact, None);
    assert!(!store.question_path("tests").exists());
    assert!(store.artifact_path("tests").exists());
}

#[tokio::test]
async fn dashboard_resume_live_answer_channel_closed_blocked_run_resets_step_after_admission() {
    let (_temp, root) = temp_root();
    let run = live_answer_channel_closed_blocked_task(&root);
    let task_id = run.metadata.id;
    init_git_repo(&root);
    let blocked = run.metadata.step("plan").unwrap().clone();
    let (mut app, app_tx, _) = test_app_with_channels(root.clone());
    app.max_active_tasks = 0;
    app.recent_tasks = vec![run];
    app.selected_task_card = Some(TaskCardSelection::Recent(task_id));

    app.resume_selected_dashboard_task(&app_tx);

    assert!(app.confirmation.is_none());
    assert!(app.pending_user_question_dialog().is_none());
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
    let metadata = store.read_metadata().unwrap();
    let queued = metadata.step("plan").unwrap();
    assert_eq!(queued.status, StepStatus::Blocked);
    assert_eq!(queued.error, blocked.error);
    assert_eq!(queued.artifact, blocked.artifact);
    crate::checkout_gate::admit(&store, &metadata, &TaskControl::default()).unwrap();
    let graph = metadata.graph.clone().unwrap();
    let mut metadata = metadata;
    crate::task_runner::prepare_blocked_resume_rework(&store, &mut metadata, &graph).unwrap();
    assert_eq!(metadata.status, TaskStatus::Queued);
    let plan = metadata.step("plan").unwrap();
    assert_eq!(plan.status, StepStatus::Pending);
    assert_eq!(plan.error, None);
    assert_eq!(plan.artifact, None);
    assert!(!store.question_path("plan").exists());
    let answers = store.step_user_answers("plan").unwrap();
    assert_eq!(answers.len(), 1);
    assert_eq!(answers[0].answer["answer"], "Behavior-preserving");
}

#[test]
fn deferred_dashboard_modal_opens_after_dashboard_becomes_visible() {
    let (_temp, root) = temp_root();
    let (mut app, _app_tx, _log_tx) = test_app_with_channels(root);
    let (task_key, _) = seed_active_task_tab(&mut app, "question");
    let task_id = uuid::Uuid::new_v4();
    seed_live_user_question(
        &mut app,
        task_key,
        task_id,
        mpsc::unbounded_channel().0,
        "Choose.",
        vec![UserQuestionOption {
            label: "Proceed".to_owned(),
            description: String::new(),
            recommended: true,
        }],
    );
    app.open_core_tab(MainView::Settings);

    let hidden_text = render_to_text(&mut app, 100, 30);
    assert!(hidden_text.contains("Question waiting"), "{hidden_text}");
    assert!(!hidden_text.contains("Choose."), "{hidden_text}");

    app.open_core_tab(MainView::Dashboard);
    let dashboard_text = render_to_text(&mut app, 100, 30);

    assert!(dashboard_text.contains("Choose."), "{dashboard_text}");
    assert!(
        !dashboard_text.contains("Question waiting"),
        "{dashboard_text}"
    );
    assert!(!app.layout.user_question_option_hits.is_empty());
}

#[test]
fn dashboard_queue_warning_hit_stops_at_the_inner_pane_edge() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.queue_warning = Some("⚠ Queue blocked at a1b2c3d4".to_owned());
    let mut terminal = Terminal::new(TestBackend::new(40, 20)).unwrap();
    for width in [12, 4] {
        app.layout.main_content_hits.clear();
        terminal
            .draw(|frame| {
                let pane = Rect::new(5, 2, width, 15);
                app.render_dashboard_for_view(frame, pane, 1, 1, MainView::Dashboard, true);
            })
            .unwrap();
        let hit = app
            .layout
            .main_content_hits
            .iter()
            .find(|hit| matches!(hit.kind, MainContentHitKind::WarningOpenQueue));
        if width == 4 {
            assert!(hit.is_none());
        } else {
            let area = hit.unwrap().area;
            assert_eq!(area, Rect::new(8, 3, 8, 1));
            let buffer = terminal.backend().buffer();
            assert_eq!(buffer_area_text(buffer, area), "[ Queue ");
        }
    }
}

#[test]
fn dashboard_queue_warning_leads_other_warnings_and_keeps_doctor_hit_aligned() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.git_warning = Some("Git unavailable".to_owned());
    app.queue_warning = Some("Queue refresh failed".to_owned());
    app.backlog_warning = Some("Backlog unavailable".to_owned());
    app.crash_warning = Some("Recent crash".to_owned());

    let buffer = render_to_buffer(&mut app, 140, 34);
    let top = row_containing(&buffer, "Warnings").unwrap();
    assert_eq!(
        row_containing(&buffer, "[ Queue refresh ] failed"),
        Some(top + 1)
    );
    assert_eq!(row_containing(&buffer, "Git unavailable"), Some(top + 2));
    assert_eq!(
        row_containing(&buffer, "Backlog unavailable"),
        Some(top + 3)
    );
    let doctor = main_hit(&app, |kind| {
        matches!(kind, MainContentHitKind::WarningOpenDoctor)
    });
    assert_eq!(doctor.area.y, top + 4);
    assert_eq!(buffer_area_text(&buffer, doctor.area), "[ Open Doctor ]");

    app.open_core_tab(MainView::ArchivedTasks);
    let buffer = render_to_buffer(&mut app, 140, 34);
    let top = row_containing(&buffer, "Warnings").unwrap();
    assert_eq!(row_containing(&buffer, "Git unavailable"), Some(top + 1));
    assert_eq!(
        row_containing(&buffer, "Queue refresh failed"),
        Some(top + 2)
    );
    assert!(
        !app.layout
            .main_content_hits
            .iter()
            .any(|hit| matches!(hit.kind, MainContentHitKind::WarningOpenQueue))
    );
}

#[test]
fn dashboard_without_queue_warning_hides_open_queue_button() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);

    let text = render_to_text(&mut app, 140, 34);

    assert!(!text.contains("[ Open Queue ]"));
    assert!(
        !app.layout
            .main_content_hits
            .iter()
            .any(|hit| matches!(hit.kind, MainContentHitKind::WarningOpenQueue))
    );
}

#[test]
fn dashboard_open_queue_button_opens_queue_in_new_pane() {
    let (_temp, root) = temp_root();
    let blocker = write_blocked_queue_item(&root);
    let mut completed = test_queue_item("done");
    completed.status = QueueItemStatus::Succeeded;
    completed.created_at = blocker.created_at - time::Duration::seconds(1);
    let store = QueueStore::new(root.clone());
    store.write_item(&completed).unwrap();
    let mut app = test_app(root);
    render_to_text(&mut app, 160, 34);
    let hit = main_hit(&app, |kind| {
        matches!(kind, MainContentHitKind::WarningOpenQueue)
    });

    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        hit.area.x,
        hit.area.y,
    ));

    assert_eq!(app.pane_tree.leaf_count(), 2);
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Core(MainView::Queue))
    ));

    let text = render_to_text(&mut app, 160, 34);
    assert!(text.contains("Queue"));
    assert!(text.contains("remote sync"));
    assert!(text.contains("remote rebase conflicted"));

    let queue_tab_id = app.tabs[app.active_tab].id;
    app.selected_queue_item = 0;
    let hit = main_hit(&app, |kind| {
        matches!(kind, MainContentHitKind::WarningOpenQueue)
    });
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        hit.area.right() - 1,
        hit.area.y,
    ));
    assert_eq!(app.tabs[app.active_tab].id, queue_tab_id);
    assert_eq!(app.pane_tree.leaf_count(), 2);
    assert_eq!(app.queue_items[app.selected_queue_item].id, blocker.id);
}

#[test]
fn dashboard_open_queue_button_falls_back_to_active_pane_when_max_reached() {
    let (_temp, root) = temp_root();
    write_tui_config(&root, r#"{"panes":{"max_auto_open":1}}"#);
    write_blocked_queue_item(&root);
    let mut app = test_app(root);
    render_to_text(&mut app, 160, 34);
    let hit = main_hit(&app, |kind| {
        matches!(kind, MainContentHitKind::WarningOpenQueue)
    });

    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        hit.area.x,
        hit.area.y,
    ));

    assert_eq!(app.pane_tree.leaf_count(), 1);
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Core(MainView::Queue))
    ));
}

#[test]
fn dashboard_open_queue_button_falls_back_to_active_pane_when_too_small() {
    let (_temp, root) = temp_root();
    write_blocked_queue_item(&root);
    let mut app = test_app(root);
    render_to_text(&mut app, 50, 18);
    let hit = main_hit(&app, |kind| {
        matches!(kind, MainContentHitKind::WarningOpenQueue)
    });

    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        hit.area.x,
        hit.area.y,
    ));

    assert_eq!(app.pane_tree.leaf_count(), 1);
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Core(MainView::Queue))
    ));
}

#[test]
fn dashboard_queue_actions_report_missing_selection() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, _) = test_app_with_channels(root);

    app.retry_selected_queue_item(&app_tx);
    assert_eq!(
        app.error_message.as_deref(),
        Some("select a queue item to retry")
    );

    app.error_message = None;
    app.cancel_selected_queue_item();
    assert_eq!(
        app.error_message.as_deref(),
        Some("select a queue item to cancel")
    );

    app.error_message = None;
    app.confirm_selected_queue_item();
    assert_eq!(app.error_message.as_deref(), Some("select a queue item"));
}

#[test]
fn dashboard_queue_actions_mutate_selected_item() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, _) = test_app_with_channels(root.clone());
    let store = QueueStore::new(root.clone());
    let git_id = enqueue_git_command(&root, vec!["status".to_owned()], false).unwrap();

    app.refresh_queue();
    app.selected_queue_item = 0;
    app.cancel_selected_queue_item();

    let expected = format!("cancelled queue item {git_id}");
    assert_eq!(app.status_message.as_deref(), Some(expected.as_str()));
    assert_eq!(
        store.read_item(git_id).unwrap().status,
        QueueItemStatus::Cancelled
    );

    app.retry_selected_queue_item(&app_tx);
    let expected = format!("retry queued for {git_id}");
    assert_eq!(app.status_message.as_deref(), Some(expected.as_str()));
    assert_eq!(
        store.read_item(git_id).unwrap().status,
        QueueItemStatus::Pending
    );

    let mut item = test_queue_item("reset");
    item.status = QueueItemStatus::ConfirmationRequired;
    if let QueueItemKind::GitCommand { args, .. } = &mut item.kind {
        *args = vec!["reset".to_owned(), "--hard".to_owned()];
    }
    let confirm_id = item.id;
    store.write_item(&item).unwrap();
    app.refresh_queue();
    app.selected_queue_item = app
        .queue_items
        .iter()
        .position(|item| item.id == confirm_id)
        .unwrap();
    app.confirm_selected_queue_item();

    let expected = format!("confirmed queue item {confirm_id}");
    assert_eq!(app.status_message.as_deref(), Some(expected.as_str()));
    let confirmed = store.read_item(confirm_id).unwrap();
    assert_eq!(confirmed.status, QueueItemStatus::Pending);
    assert!(confirmed.confirmed);
}
