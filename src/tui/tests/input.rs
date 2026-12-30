use super::*;

#[test]
fn doctor_crash_delete_click_removes_missing_stale_row() {
    let (_temp, root) = temp_root();
    let missing_path = forgra_root(&root).join("crashes").join("missing.md");
    let mut app = test_app(root);
    app.doctor_pending = false;
    app.doctor_report = Some(DoctorReport {
        tools: Vec::new(),
        harnesses: Vec::new(),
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
fn shell_navigation_shortcuts_dismiss_settings_and_composer_popovers() {
    let (_temp, root) = temp_git_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.open_core_tab(MainView::Dashboard);
    app.open_core_tab(MainView::Settings);
    app.set_side_panel_visible(true);

    for key in [
        KeyEvent::new(KeyCode::Tab, KeyModifiers::CONTROL),
        KeyEvent::new(KeyCode::Char('e'), KeyModifiers::CONTROL),
        KeyEvent::new(KeyCode::Char('g'), KeyModifiers::CONTROL),
        KeyEvent::new(KeyCode::F(6), KeyModifiers::NONE),
        KeyEvent::new(KeyCode::Char('p'), KeyModifiers::CONTROL),
        KeyEvent::new(KeyCode::Char('w'), KeyModifiers::CONTROL),
    ] {
        app.open_core_tab(MainView::Settings);
        app.focus_pane = FocusPane::Main;
        app.settings.popover = Some(SettingsPopover::Harness { selected: 0 });
        assert!(app.non_footer_transient_overlay_open());
        app.handle_key(key, &app_tx, &log_tx).unwrap();
        assert!(
            app.settings.popover.is_none(),
            "settings popover must close on {key:?}"
        );
        app.command_palette = None;
        assert!(!app.non_footer_transient_overlay_open(), "{key:?}");
    }

    for key in [
        KeyEvent::new(KeyCode::Char('e'), KeyModifiers::CONTROL),
        KeyEvent::new(KeyCode::Char('g'), KeyModifiers::CONTROL),
        KeyEvent::new(KeyCode::F(6), KeyModifiers::NONE),
        KeyEvent::new(KeyCode::Char('i'), KeyModifiers::CONTROL),
        KeyEvent::new(KeyCode::Char('p'), KeyModifiers::CONTROL),
    ] {
        app.open_core_tab(MainView::Dashboard);
        app.set_shared_composer_expanded(true);
        app.focus_pane = FocusPane::Composer;
        app.composer.popover = Some(ComposerPopover::Mode { selected: 0 });
        assert!(app.non_footer_transient_overlay_open());
        app.handle_key(key, &app_tx, &log_tx).unwrap();
        assert!(
            app.composer.popover.is_none(),
            "composer popover must close on {key:?}"
        );
        app.command_palette = None;
        assert!(!app.non_footer_transient_overlay_open(), "{key:?}");
    }
}

#[test]
fn paste_routes_to_branch_picker_normalizes_project_picker_and_does_not_leak_behind_overlays() {
    let (_temp, root) = temp_git_root();
    let (mut app, app_tx, _log_tx) = test_app_with_channels(root);
    app.set_shared_composer_expanded(true);
    app.focus_pane = FocusPane::Composer;
    app.composer.focus = ComposerFocus::Prompt;
    app.composer.clear_prompt();

    // 1. Branch picker consumes single-line normalized paste without leaking to composer.
    app.open_branch_picker(Rect::new(0, 0, 20, 1));
    app.handle_paste("feat/\r\nbranch").unwrap();
    assert_eq!(app.branch_picker.as_ref().unwrap().query, "feat/ branch");
    assert!(app.composer.prompt.is_empty());
    app.branch_picker = None;

    // 2. Project picker normalizes multiline paste out of `query`.
    app.open_project_picker(Rect::new(0, 0, 20, 1), &app_tx);
    app.handle_paste("my\r\nproject\nname").unwrap();
    assert_eq!(
        app.project_picker.as_ref().unwrap().query,
        "my project name"
    );
    assert!(app.composer.prompt.is_empty());
    app.project_picker = None;

    // 3. Charts picker, Harness Limits overlay, and Recovery picker consume paste without leaking.
    app.activate_charts_filter(ChartsFilterKind::Time);
    assert!(app.charts.picker.is_some());
    app.handle_paste("should not leak").unwrap();
    assert!(app.composer.prompt.is_empty());
    app.charts.picker = None;

    app.open_limits_view(Rect::new(0, 0, 20, 1), LimitsView::Overview);
    app.handle_paste("should not leak").unwrap();
    assert!(app.composer.prompt.is_empty());
    app.harness_limits_overlay = None;

    app.recovery_picker = Some((uuid::Uuid::new_v4(), 0));
    app.handle_paste("should not leak").unwrap();
    assert!(app.composer.prompt.is_empty());
    app.recovery_picker = None;
}
