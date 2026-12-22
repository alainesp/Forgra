use super::*;

#[test]
fn apply_shortcut_allows_cancelled_and_reworked_apply_items() {
    for status in [QueueItemStatus::Cancelled, QueueItemStatus::Reworked] {
        let (_temp, root) = temp_root();
        init_git_repo(&root);
        let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
        let run = persist_dashboard_recent_task(
            &root,
            dashboard_recent_task(&root, &format!("retry-{status:?}"), TaskStatus::Completed),
        );
        let task_id = run.metadata.id;
        write_dashboard_final_patch(&run);
        write_task_delivery_queue_item(&root, task_id, status);
        app.refresh_queue();
        app.recent_tasks = vec![run];
        project_fixture_tasks(&mut app);
        app.selected_task_card = Some(TaskCardSelection::Recent(task_id));

        drive_core_tab_key(
            &mut app,
            MainView::Dashboard,
            KeyEvent::new(KeyCode::Char('p'), KeyModifiers::NONE),
            &app_tx,
        );

        assert!(matches!(
            app.confirmation.as_ref().map(|(_, action)| action),
            Some(ConfirmAction::ApplyFinal { task_id: id }) if *id == task_id
        ));
        let action = app.confirmation.take().unwrap().1;
        let should_quit = app.execute_confirmed(action, &app_tx, &log_tx).unwrap();
        assert!(!should_quit);
        assert_eq!(
            app.queue_items
                .iter()
                .filter(|item| {
                    matches!(item.kind, QueueItemKind::TaskDelivery { task_id: item_task_id, .. } if item_task_id == task_id)
                })
                .count(),
            2,
            "{status:?}"
        );
    }
}

#[test]
fn conflict_resolution_button_focus_skips_retry_when_not_visible() {
    let (_block_temp, block_root) = temp_root();
    let block_run = waiting_question_task_with_id(
        &block_root,
        None,
        "checkpoint",
        "git",
        "Conflict resolution completed. Continue or stop the workflow.",
        UserQuestionPresentation::GitConflictResolution {
            step: "git".to_owned(),
        },
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    let block_store = ArtifactStore::find_from(&block_root, block_run.metadata.id).unwrap();
    let (mut app, app_tx, log_tx) = test_app_with_channels(block_root);
    app.selected_task_card = Some(TaskCardSelection::Recent(block_run.metadata.id));

    render_to_buffer(&mut app, 100, 30);
    app.handle_key(
        KeyEvent::new(KeyCode::Right, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let buffer = render_to_buffer(&mut app, 100, 30);
    assert_button_focused(
        &buffer,
        &app,
        approval_button_hit(&app, ApprovalButton::Block).area,
    );
    assert!(
        !app.layout
            .approval_button_hits
            .iter()
            .any(|hit| hit.button == ApprovalButton::Retry)
    );
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let blocked = block_store.read_metadata().unwrap();
    assert_eq!(blocked.status, TaskStatus::Blocked);

    let (_continue_temp, continue_root) = temp_root();
    let continue_run = waiting_question_task_with_id(
        &continue_root,
        None,
        "checkpoint",
        "git",
        "Conflict resolution completed. Continue or stop the workflow.",
        UserQuestionPresentation::GitConflictResolution {
            step: "git".to_owned(),
        },
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    let continue_store =
        ArtifactStore::find_from(&continue_root, continue_run.metadata.id).unwrap();
    let (mut app, app_tx, log_tx) = test_app_with_channels(continue_root);
    app.max_active_tasks = 0;
    app.selected_task_card = Some(TaskCardSelection::Recent(continue_run.metadata.id));

    render_to_buffer(&mut app, 100, 30);
    app.handle_key(
        KeyEvent::new(KeyCode::Right, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    app.handle_key(
        KeyEvent::new(KeyCode::Left, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let buffer = render_to_buffer(&mut app, 100, 30);
    assert_button_focused(
        &buffer,
        &app,
        approval_button_hit(&app, ApprovalButton::Continue).area,
    );
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let accepted = continue_store.read_metadata().unwrap();
    assert_eq!(accepted.status, TaskStatus::Queued);
    assert!(!continue_store.question_path("git").exists());
}

#[test]
fn long_step_failure_reason_scrolls_with_keys_and_mouse_wheel() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    let reason = numbered_plan_lines(80).replace("plan body", "failure reason");
    let (task_id, task_dir) = write_step_error_task(
        &root,
        "long failure",
        TaskStatus::Failed,
        &[("implement", Some(&reason))],
    );
    let task_key = seed_active_task_for_finished_task(&mut app, task_id, task_dir.clone());
    finish_task_ok(&mut app, task_key, task_id, task_dir, TaskStatus::Failed);
    show_dashboard_for_modal(&mut app);

    render_to_text(&mut app, 100, 20);
    let body = app
        .layout
        .step_failure_body_hit
        .clone()
        .expect("failure body hit");
    assert!(body.max_scroll > 0);
    assert!(body.row_count > body.viewport_height as usize);

    app.handle_key(
        KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let scroll_after_key = app
        .pending_step_failure_dialog()
        .map(|dialog| dialog.body_scroll)
        .unwrap_or(0);
    assert!(scroll_after_key > 0);

    app.handle_mouse_event(mouse(
        MouseEventKind::ScrollDown,
        body.content_area.x,
        body.content_area.y,
    ));
    let scroll_after_mouse = app
        .pending_step_failure_dialog()
        .map(|dialog| dialog.body_scroll)
        .unwrap_or(0);
    assert!(scroll_after_mouse > scroll_after_key);
}

#[test]
fn doctor_crash_delete_click_removes_missing_stale_row() {
    let (_temp, root) = temp_root();
    let missing_path = forgra_root(&root).join("crashes").join("missing.md");
    let mut app = test_app(root);
    app.doctor_pending = false;
    app.doctor_report = Some(DoctorReport {
        tools: Vec::new(),
        harnesses: Vec::new(),
        config_trust_warnings: Vec::new(),
        recent_crashes: vec![CrashSummary {
            path: missing_path.to_string(),
            timestamp_utc: "now".to_owned(),
            unix_ms: 1,
            pid: 44,
            kind: "panic".to_owned(),
            summary: "stale".to_owned(),
        }],
    });
    app.crash_warning = Some("Recent Forgra crash reports".to_owned());
    app.open_core_tab(MainView::Doctor);
    render_to_text(&mut app, 100, 24);
    let hit = main_hit(&app, |kind| {
        matches!(kind, MainContentHitKind::DoctorCrashDelete(0))
    });

    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        hit.area.x,
        hit.area.y,
    ));

    assert!(
        app.doctor_report
            .as_ref()
            .unwrap()
            .recent_crashes
            .is_empty()
    );
    assert!(app.crash_warning.is_none());
    assert!(app.confirmation.is_none());
    assert_eq!(
        app.status_message.as_deref(),
        Some("crash report already removed")
    );
}

#[test]
fn mouse_single_click_commits_command_palette() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.command_palette = Some(CommandPalette {
        query: "settings".to_owned(),
        selected: 0,
    });
    render_to_text(&mut app, 120, 28);
    let settings = popover_hit(&app, |kind| {
        matches!(kind, PopoverHitKind::CommandPaletteEntry(0))
    });
    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            settings.area.x,
            settings.area.y,
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert!(app.command_palette.is_none());
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Core(MainView::Settings))
    ));
}

#[test]
fn outside_click_dismisses_picker_popovers_without_committing_typed_values() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());

    app.command_palette = Some(CommandPalette {
        query: "settings".to_owned(),
        selected: 0,
    });
    render_to_text(&mut app, 120, 28);
    app.handle_mouse_event_with_channels(
        mouse(MouseEventKind::Down(MouseButton::Left), 0, 0),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.command_palette.is_none());
    assert!(!matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Core(MainView::Settings))
    ));

    app.open_core_tab(MainView::Settings);
    app.settings.selection = SettingsSelection::Role(0);
    app.settings.selected_column = SettingsColumn::Model;
    app.settings.popover = Some(SettingsPopover::Model {
        value: "typed-settings-model".to_owned(),
        selected_entry: None,
    });
    render_to_text(&mut app, 120, 28);
    app.handle_mouse_event_with_channels(
        mouse(MouseEventKind::Down(MouseButton::Left), 0, 0),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.settings.popover.is_none());
    assert!(fs::read_to_string(forgra_config_path(&root)).is_err());

    app.set_shared_composer_expanded(true);
    app.composer.mode = ComposerMode::Interactive;
    app.composer.focus = ComposerFocus::Model;
    app.composer.popover = Some(ComposerPopover::Model {
        value: "typed-composer-model".to_owned(),
        open_effort_after_selection: false,
        selected_preset: None,
    });
    render_to_text(&mut app, 120, 28);
    app.handle_mouse_event_with_channels(
        mouse(MouseEventKind::Down(MouseButton::Left), 0, 0),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.composer.popover.is_none());
    assert!(
        app.composer
            .targets
            .get(&InteractiveHarness::Codex)
            .and_then(|target| target.model.as_deref())
            .is_none()
    );

    app.composer.prompt = "/t".to_owned();
    app.composer.slash_completion = Some(SlashCommandCompletion { selected: 0 });
    render_to_text(&mut app, 120, 28);
    app.handle_mouse_event_with_channels(
        mouse(MouseEventKind::Down(MouseButton::Left), 0, 0),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.composer.prompt, "/t");
    assert!(app.composer.slash_completion.is_none());
}

#[tokio::test(flavor = "current_thread")]
async fn rapid_ordinary_key_paste_newlines_do_not_submit_per_line() {
    let (_temp, root) = temp_git_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    let mut guard = ComposerPlainEnterPasteGuard::default();
    let now = Instant::now();

    for event in ordinary_text_key_events("one\ntwo\nthree") {
        for event in guard.push_event(&mut app, event, now) {
            handle_terminal_event(&mut app, &app_tx, &log_tx, event).unwrap();
        }
    }

    assert_eq!(app.composer.prompt, "one\ntwo\nthree");
    assert!(app.active_tasks.is_empty());

    let submit_at = now + COMPOSER_PASTE_ENTER_GUARD + Duration::from_millis(1);
    for event in guard.push_event(
        &mut app,
        Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
        submit_at,
    ) {
        handle_terminal_event(&mut app, &app_tx, &log_tx, event).unwrap();
    }

    assert_eq!(app.active_tasks.len(), 1);
    app.active_tasks
        .values()
        .next()
        .unwrap()
        .cancellation_token
        .cancel();
}

#[test]
fn command_palette_paste_is_single_line_and_does_not_select() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.command_palette = Some(CommandPalette {
        query: "go".to_owned(),
        selected: 3,
    });

    app.handle_paste(" to\r\nsettings\u{7}").unwrap();

    let palette = app.command_palette.as_ref().unwrap();
    assert_eq!(palette.query, "go to settings");
    assert_eq!(palette.selected, 0);
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Core(MainView::Dashboard))
    ));
}

#[test]
fn running_process_focus_shortcuts_do_not_write_to_pty() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    let written = Arc::new(Mutex::new(Vec::new()));
    let mut tab = process_stub(&root, "terminal");
    tab.writer = Some(recording_writer(written.clone()));
    let process_id = app.push_tab(MainTabKind::Process(Box::new(tab)));

    app.handle_key(ctrl_key('i'), &app_tx, &log_tx).unwrap();
    assert_eq!(app.focus_pane, FocusPane::Composer);
    assert!(app.command_palette.is_none());
    assert!(app.confirmation.is_none());
    assert_eq!(&*written.lock().unwrap(), b"");
    app.focus_pane = FocusPane::Main;

    app.handle_key(ctrl_key('e'), &app_tx, &log_tx).unwrap();
    assert_eq!(app.focus_pane, FocusPane::Side);
    assert_eq!(app.active_side_panel, SidePanel::Explorer);
    assert_eq!(&*written.lock().unwrap(), b"");
    app.focus_pane = FocusPane::Main;

    app.handle_key(ctrl_key('g'), &app_tx, &log_tx).unwrap();
    assert_eq!(app.focus_pane, FocusPane::Side);
    assert_eq!(app.active_side_panel, SidePanel::Git);
    assert_eq!(&*written.lock().unwrap(), b"");
    app.focus_pane = FocusPane::Main;

    app.set_side_panel_visible(true);
    app.handle_key(
        KeyEvent::new(KeyCode::F(6), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.focus_pane, FocusPane::Side);
    assert_eq!(&*written.lock().unwrap(), b"");
    app.focus_pane = FocusPane::Main;

    app.handle_key(ctrl_key('b'), &app_tx, &log_tx).unwrap();
    assert!(!app.side_panel_visible);
    assert_eq!(app.focus_pane, FocusPane::Main);
    assert_eq!(&*written.lock().unwrap(), b"");
    app.set_side_panel_visible(true);

    app.activate_tab_by_id(process_id);
    app.handle_key(
        KeyEvent::new(KeyCode::BackTab, KeyModifiers::CONTROL),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_ne!(app.active_pane_tab_id(), Some(process_id));
    assert_eq!(&*written.lock().unwrap(), b"");

    app.activate_tab_by_id(process_id);
    app.handle_key(
        KeyEvent::new(KeyCode::Tab, KeyModifiers::CONTROL),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_ne!(app.active_pane_tab_id(), Some(process_id));
    assert_eq!(&*written.lock().unwrap(), b"");

    app.activate_tab_by_id(process_id);
    render_to_text(&mut app, 140, 30);
    app.split_active_pane_right();
    render_to_text(&mut app, 140, 30);
    let process_pane = app.active_pane_id;
    let split_pane_count = app.pane_tree.leaf_count();
    app.handle_key(alt_key(KeyCode::Left), &app_tx, &log_tx)
        .unwrap();
    assert_ne!(app.active_pane_id, process_pane);
    assert_eq!(app.pane_tree.leaf_count(), split_pane_count);
    assert_eq!(&*written.lock().unwrap(), b"");

    app.focus_pane(process_pane);
    app.handle_key(alt_key(KeyCode::Char('w')), &app_tx, &log_tx)
        .unwrap();
    assert!(matches!(
        app.confirmation.as_ref().map(|(_, action)| action),
        Some(ConfirmAction::ClosePane { pane_id }) if *pane_id == process_pane
    ));
    assert_eq!(&*written.lock().unwrap(), b"");

    app.confirmation = None;
    app.handle_key(ctrl_key('w'), &app_tx, &log_tx).unwrap();
    assert!(matches!(
        app.confirmation.as_ref().map(|(_, action)| action),
        Some(ConfirmAction::KillProcess { tab_id }) if *tab_id == process_id
    ));
    assert_eq!(&*written.lock().unwrap(), b"");
}
