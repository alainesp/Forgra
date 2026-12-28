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
