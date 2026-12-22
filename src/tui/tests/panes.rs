use super::*;

#[test]
fn rate_limit_survives_tab_close_and_clears_on_step_change_and_cancel() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let (key, id) = seed_detached_active_task(&mut app, &root, "first");
    let (other, _) = seed_detached_active_task(&mut app, &root, "second");
    app.open_or_focus_active_task_output(key);
    app.close_active_tab();
    assert!(app.active_tasks[&key].detached);
    let start = Instant::now();
    send_rate_limit(&mut app, key, "plan", Some(start));
    send_rate_limit(&mut app, key, "plan", Some(start + Duration::from_secs(1)));
    assert_eq!(app.active_tasks[&key].rate_limit_started_at, Some(start));
    assert!(app.active_tasks[&other].rate_limit_started_at.is_none());
    assert!(app.active_tasks[&key].log_tail.is_empty());
    assert!(app.active_tasks[&key].terminal.raw_bytes().is_empty());
    let dashboard = render_to_text(&mut app, 180, 40);
    assert_eq!(dashboard.matches("Rate limited").count(), 1, "{dashboard}");
    send_step_started(&mut app, key, id);
    assert!(app.active_tasks[&key].rate_limit_started_at.is_none());
    send_rate_limit(&mut app, key, "plan", Some(start));
    assert!(app.active_tasks[&key].rate_limit_started_at.is_none());
    send_rate_limit(&mut app, key, "step", Some(start));
    send_rate_limit(&mut app, key, "plan", None);
    assert_eq!(app.active_tasks[&key].rate_limit_started_at, Some(start));
    app.abort_all_active_tasks();
    send_rate_limit(&mut app, key, "step", Some(start));
    assert!(app.active_tasks[&key].rate_limit_started_at.is_none());
    assert!(app.active_tasks[&key].cancellation_token.is_cancelled());
}

#[test]
fn doctor_pane_delete_hits_stay_on_button_after_long_crash_rows() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.doctor_pending = false;
    app.doctor_report = Some(DoctorReport {
        tools: Vec::new(),
        harnesses: Vec::new(),
        config_trust_warnings: Vec::new(),
        recent_crashes: vec![
            CrashSummary {
                path: format!(".forgra/crashes/{}.md", "a".repeat(220)),
                timestamp_utc: "1970-01-01T00:00:00Z".to_owned(),
                unix_ms: 1,
                pid: 2,
                kind: "panic".to_owned(),
                summary: "first".to_owned(),
            },
            CrashSummary {
                path: ".forgra/crashes/3-4.md".to_owned(),
                timestamp_utc: "1970-01-01T00:00:03Z".to_owned(),
                unix_ms: 3,
                pid: 4,
                kind: "tui_error".to_owned(),
                summary: "second".to_owned(),
            },
        ],
    });
    app.open_core_tab(MainView::Doctor);

    let buffer = render_to_buffer(&mut app, 100, 40);
    let delete_hits = app
        .layout
        .main_content_hits
        .iter()
        .filter_map(|hit| match hit.kind {
            MainContentHitKind::DoctorCrashDelete(index) => Some((index, hit.clone())),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(delete_hits.len(), 2);
    let second_hit = &delete_hits[1].1;

    let second_row = buffer_row_text(&buffer, second_hit.area.y, 0, buffer.area.width);
    assert!(
        second_row.contains("[ Delete ]") && second_row.contains("second"),
        "{second_row}\n{}",
        buffer_to_text(&buffer)
    );
}

#[test]
fn command_palette_defaults_include_core_and_pane_commands() {
    let (_temp, root) = temp_root();
    fs::write(root.join("README.md"), "hello\n").unwrap();
    write_task(
        &root,
        "older",
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    let app = test_app(root);

    let labels = app
        .palette_entries("")
        .into_iter()
        .map(|entry| entry.label)
        .collect::<Vec<_>>();

    assert_eq!(
        labels,
        [
            "Dashboard",
            "Archived Tasks",
            "Charts",
            "Queue",
            "Refresh providers",
            "Doctor",
            "Settings",
            "Harness Limits",
            "Split pane right",
            "Split pane down",
            "Focus pane left",
            "Focus pane right",
            "Focus pane up",
            "Focus pane down",
            "Close pane"
        ]
    );
    assert!(app.palette_entries("browse opencode sessions").is_empty());
    let opencode = app
        .palette_entries("opencode")
        .into_iter()
        .map(|entry| entry.label)
        .collect::<Vec<_>>();
    assert_eq!(opencode, ["Harness Limits"]);
    assert_eq!(
        app.palette_entries("opencode harness limits")
            .into_iter()
            .map(|entry| entry.label)
            .collect::<Vec<_>>(),
        ["Harness Limits"]
    );
}

#[tokio::test(flavor = "current_thread")]
async fn raw_paste_split_across_batches_waits_for_later_plain_enter() {
    let (_temp, root) = temp_git_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    let mut guard = ComposerPlainEnterPasteGuard::default();
    let now = Instant::now();

    handle_guarded_terminal_events_at(
        &mut app,
        &app_tx,
        &log_tx,
        ordinary_text_key_events("one\n"),
        &mut guard,
        now,
    );

    assert_eq!(app.composer.prompt, "one");
    assert!(app.active_tasks.is_empty());

    handle_guarded_terminal_events_at(
        &mut app,
        &app_tx,
        &log_tx,
        ordinary_text_key_events("two"),
        &mut guard,
        now + Duration::from_millis(75),
    );

    assert_eq!(app.composer.prompt, "one\ntwo");
    assert!(app.active_tasks.is_empty());

    handle_guarded_terminal_events_at(
        &mut app,
        &app_tx,
        &log_tx,
        vec![Event::Key(KeyEvent::new(
            KeyCode::Enter,
            KeyModifiers::NONE,
        ))],
        &mut guard,
        now + Duration::from_millis(75) + COMPOSER_PASTE_ENTER_GUARD + Duration::from_millis(1),
    );

    assert_eq!(app.active_tasks.len(), 1);
    app.active_tasks
        .values()
        .next()
        .unwrap()
        .cancellation_token
        .cancel();
}

#[test]
fn ctrl_w_closes_tab_and_palette_reopens_core_tab() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);

    app.handle_key(ctrl_key('w'), &app_tx, &log_tx).unwrap();
    assert!(app.tabs.is_empty());

    app.handle_key(ctrl_key('p'), &app_tx, &log_tx).unwrap();
    app.handle_key(
        KeyEvent::new(KeyCode::Char('d'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    app.handle_key(
        KeyEvent::new(KeyCode::Char('o'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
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
fn ctrl_tab_switches_between_main_tabs() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);

    app.open_core_tab(MainView::Charts);
    app.open_core_tab(MainView::Doctor);
    assert_eq!(app.active_tab, 2);

    app.handle_key(
        KeyEvent::new(KeyCode::BackTab, KeyModifiers::CONTROL),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Core(MainView::Charts))
    ));
}

#[test]
fn normal_side_panel_and_split_shortcuts_route_at_shell_level() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.open_core_tab(MainView::Settings);
    app.focus_pane = FocusPane::Main;

    app.handle_key(ctrl_key('e'), &app_tx, &log_tx).unwrap();
    assert_eq!(app.focus_pane, FocusPane::Side);
    assert_eq!(app.active_side_panel, SidePanel::Explorer);

    app.handle_key(
        KeyEvent::new(KeyCode::F(6), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.focus_pane, FocusPane::Main);

    app.handle_key(ctrl_key('g'), &app_tx, &log_tx).unwrap();
    assert_eq!(app.focus_pane, FocusPane::Side);
    assert_eq!(app.active_side_panel, SidePanel::Git);

    app.handle_key(ctrl_key('b'), &app_tx, &log_tx).unwrap();
    assert!(!app.side_panel_visible);
    assert_eq!(app.focus_pane, FocusPane::Main);

    app.handle_key(ctrl_key('b'), &app_tx, &log_tx).unwrap();
    assert!(app.side_panel_visible);
    render_to_text(&mut app, 140, 40);
    let panes = app.pane_tree.leaf_count();

    app.handle_key(alt_key(KeyCode::Char('-')), &app_tx, &log_tx)
        .unwrap();

    assert_eq!(app.pane_tree.leaf_count(), panes + 1);
}

#[test]
fn split_right_renders_pane_tab_strips_and_focused_outer_border() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.open_core_tab(MainView::Settings);
    app.open_core_tab(MainView::Doctor);
    render_to_text(&mut app, 140, 30);

    app.handle_key(alt_key(KeyCode::Char('\\')), &app_tx, &log_tx)
        .unwrap();
    let buffer = render_to_buffer(&mut app, 140, 30);
    let text = buffer_to_text(&buffer);

    assert_eq!(app.pane_tree.leaf_count(), 2);
    assert_eq!(app.layout.pane_hits.len(), 2);
    assert!(text.contains(" Doctor"));
    assert!(text.contains(" Settings"));
    let active = app
        .layout
        .pane_hits
        .iter()
        .find(|pane| pane.id == app.active_pane_id)
        .unwrap();
    assert_eq!(
        buffer[(active.area.x, active.area.y)].fg,
        app.palette.accent
    );
}

#[test]
fn split_down_renders_stacked_panes() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.open_core_tab(MainView::Settings);
    app.open_core_tab(MainView::Doctor);
    render_to_text(&mut app, 140, 40);

    app.split_active_pane_down();
    render_to_text(&mut app, 140, 40);

    assert_eq!(app.layout.pane_hits.len(), 2);
    assert!(
        app.layout.pane_hits[1].area.y
            >= app.layout.pane_hits[0]
                .area
                .y
                .saturating_add(app.layout.pane_hits[0].area.height)
    );
}

#[test]
fn auto_open_chooses_largest_visible_pane() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.open_core_tab(MainView::Settings);
    app.open_core_tab(MainView::Doctor);
    // Leave a remainder for the right pane and room to split it horizontally.
    // Otherwise equal areas favor the active pane, or a vertical split moves the divider.
    render_to_text(&mut app, 397, 28);
    app.split_active_pane_right();
    render_to_text(&mut app, 397, 28);
    let left_pane = app
        .layout
        .pane_hits
        .iter()
        .find(|pane| pane.id != app.active_pane_id)
        .unwrap()
        .id;
    app.focus_pane(left_pane);
    app.split_active_pane_down();
    render_to_text(&mut app, 397, 28);
    let largest = app
        .layout
        .pane_hits
        .iter()
        .max_by_key(|pane| u32::from(pane.area.width) * u32::from(pane.area.height))
        .unwrap()
        .area;
    let small_pane = app
        .layout
        .pane_hits
        .iter()
        .find(|pane| pane.area.height < largest.height)
        .unwrap()
        .id;
    app.focus_pane(small_pane);
    app.push_tab_auto_panel(MainTabKind::Core(MainView::Queue));
    assert_eq!(app.pane_tree.leaf_count(), 4);
    render_to_text(&mut app, 397, 28);
    let active = app
        .layout
        .pane_hits
        .iter()
        .find(|pane| pane.id == app.active_pane_id)
        .unwrap()
        .area;

    assert!(active.x >= largest.x);
    assert!(active.x < largest.x.saturating_add(largest.width));
}

#[test]
fn auto_open_prefers_active_pane_on_equal_area_tie() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.open_core_tab(MainView::Settings);
    app.open_core_tab(MainView::Doctor);
    render_to_text(&mut app, 160, 34);
    app.split_active_pane_right();
    render_to_text(&mut app, 160, 34);
    let left_pane = app
        .layout
        .pane_hits
        .iter()
        .find(|pane| pane.id != app.active_pane_id)
        .unwrap()
        .id;
    app.focus_pane(left_pane);
    let target = app
        .layout
        .pane_hits
        .iter()
        .find(|pane| pane.id == left_pane)
        .unwrap()
        .area;

    app.push_tab_auto_panel(MainTabKind::Core(MainView::Queue));
    render_to_text(&mut app, 160, 34);
    let active = app
        .layout
        .pane_hits
        .iter()
        .find(|pane| pane.id == app.active_pane_id)
        .unwrap()
        .area;

    assert!(active.x >= target.x);
    assert!(active.x < target.x.saturating_add(target.width));
}

#[test]
fn split_rejects_panes_below_minimum_size() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.open_core_tab(MainView::Settings);
    render_to_text(&mut app, 50, 18);

    app.handle_key(alt_key(KeyCode::Char('\\')), &app_tx, &log_tx)
        .unwrap();

    assert_eq!(app.pane_tree.leaf_count(), 1);
    assert_eq!(
        app.error_message.as_deref(),
        Some("pane is too small to split")
    );
}

#[test]
fn pane_layouts_size_by_leaf_count_and_give_remainder_to_second_branch() {
    let mut tree = PaneNode::leaf(1);
    assert!(
        tree.split_pane(1, PaneAxis::Horizontal, 2, PaneSplitSource::PlaceTab(20))
            .is_some()
    );
    assert!(
        tree.split_pane(2, PaneAxis::Horizontal, 3, PaneSplitSource::PlaceTab(30))
            .is_some()
    );

    let layouts = pane_layouts(
        &tree,
        Rect {
            x: 0,
            y: 0,
            width: 100,
            height: 20,
        },
    );

    assert_eq!(layouts.len(), 3);
    assert_eq!(layouts[0].id, 1);
    assert_eq!(layouts[0].area.x, 0);
    assert_eq!(layouts[0].area.width, 33);
    assert_eq!(layouts[1].id, 2);
    assert_eq!(layouts[1].area.x, 33);
    assert_eq!(layouts[1].area.width, 33);
    assert_eq!(layouts[2].id, 3);
    assert_eq!(layouts[2].area.x, 66);
    assert_eq!(layouts[2].area.width, 34);
    assert_eq!(layouts[2].tab_strip.y, layouts[2].area.y.saturating_add(1));
    assert_eq!(layouts[2].tab_strip.x, layouts[2].area.x.saturating_add(1));
    assert_eq!(
        layouts[2].content.y,
        layouts[2]
            .tab_strip
            .y
            .saturating_add(layouts[2].tab_strip.height)
    );
}

#[test]
fn split_rejects_empty_pane() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    clear_startup_tab(&mut app);
    render_to_text(&mut app, 140, 30);

    app.split_active_pane_right();

    assert_eq!(app.pane_tree.leaf_count(), 1);
    assert_eq!(app.error_message.as_deref(), Some("no tab to split"));
}

#[test]
fn split_moves_active_tab_to_new_focused_pane() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    let dashboard_id = app.active_tab_id().unwrap();
    app.open_core_tab(MainView::Settings);
    let workflows_id = app.active_tab_id().unwrap();
    app.open_core_tab(MainView::Doctor);
    let doctor_id = app.active_tab_id().unwrap();
    render_to_text(&mut app, 140, 30);

    app.split_active_pane_right();
    render_to_text(&mut app, 140, 30);

    assert_eq!(app.pane_tree.leaf_count(), 2);
    assert_eq!(app.active_pane_tab_id(), Some(doctor_id));
    assert_eq!(
        app.pane_tree.tab_ids_for_pane(app.active_pane_id).unwrap(),
        &[doctor_id]
    );
    let source = app
        .layout
        .pane_hits
        .iter()
        .find(|pane| pane.id != app.active_pane_id)
        .unwrap();
    assert_eq!(
        app.pane_tree.tab_ids_for_pane(source.id).unwrap(),
        &[dashboard_id, workflows_id]
    );
}

#[test]
fn opening_matching_tab_reuses_only_focused_pane() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.open_core_tab(MainView::Settings);
    app.open_core_tab(MainView::Doctor);
    render_to_text(&mut app, 140, 30);
    app.split_active_pane_right();
    render_to_text(&mut app, 140, 30);
    let source_pane = app
        .layout
        .pane_hits
        .iter()
        .find(|pane| pane.id != app.active_pane_id)
        .unwrap()
        .id;
    app.focus_pane(source_pane);

    app.open_core_tab(MainView::Doctor);

    assert_eq!(
        app.tabs
            .iter()
            .filter(|tab| matches!(tab.kind, MainTabKind::Core(MainView::Doctor)))
            .count(),
        2
    );
    assert_eq!(app.active_pane_id, source_pane);
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Core(MainView::Doctor))
    ));
}

#[test]
fn activating_visible_tab_focuses_existing_pane() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.open_core_tab(MainView::Settings);
    app.open_core_tab(MainView::Doctor);
    render_to_text(&mut app, 140, 30);
    app.split_active_pane_right();
    render_to_text(&mut app, 140, 30);
    let doctor_id = app
        .tabs
        .iter()
        .find(|tab| matches!(tab.kind, MainTabKind::Core(MainView::Doctor)))
        .unwrap()
        .id;
    let doctor_pane = app.pane_tree.pane_for_tab(doctor_id).unwrap();

    app.activate_tab_by_id(doctor_id);

    assert_eq!(app.pane_tree.leaf_count(), 2);
    assert_eq!(app.active_pane_id, doctor_pane);
    assert_eq!(app.active_pane_tab_id(), Some(doctor_id));
}

#[test]
fn activating_existing_tab_updates_focused_pane_selection() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.open_core_tab(MainView::Settings);
    let workflows_id = app.active_tab_id().unwrap();
    app.open_core_tab(MainView::Doctor);

    app.activate_tab_by_id(workflows_id);

    assert_eq!(app.active_pane_tab_id(), Some(workflows_id));
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Core(MainView::Settings))
    ));
}

#[test]
fn ctrl_tab_cycles_only_within_focused_pane() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.open_core_tab(MainView::Settings);
    app.open_core_tab(MainView::Doctor);
    render_to_text(&mut app, 140, 30);
    app.split_active_pane_right();
    render_to_text(&mut app, 140, 30);
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Core(MainView::Doctor))
    ));

    app.handle_key(
        KeyEvent::new(KeyCode::Tab, KeyModifiers::CONTROL),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Core(MainView::Doctor))
    ));
    let doctor_id = app.active_tab_id().unwrap();
    assert_eq!(
        app.pane_tree.pane_for_tab(doctor_id),
        Some(app.active_pane_id)
    );
}

#[test]
fn alt_arrow_focuses_neighbor_and_alt_w_closes_pane_only() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.open_core_tab(MainView::Settings);
    app.open_core_tab(MainView::Doctor);
    render_to_text(&mut app, 140, 30);
    app.handle_key(alt_key(KeyCode::Char('\\')), &app_tx, &log_tx)
        .unwrap();
    render_to_text(&mut app, 140, 30);
    let tabs_before = app.tabs.len();
    let right_pane = app.active_pane_id;

    app.handle_key(alt_key(KeyCode::Left), &app_tx, &log_tx)
        .unwrap();
    assert_ne!(app.active_pane_id, right_pane);

    app.handle_key(alt_key(KeyCode::Right), &app_tx, &log_tx)
        .unwrap();
    assert_eq!(app.active_pane_id, right_pane);
    app.handle_key(alt_key(KeyCode::Char('w')), &app_tx, &log_tx)
        .unwrap();

    assert_eq!(app.pane_tree.leaf_count(), 1);
    assert_eq!(app.tabs.len(), tabs_before - 1);
}

#[test]
fn ctrl_w_closes_focused_tab_and_removes_split_pane() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.open_core_tab(MainView::Settings);
    app.open_core_tab(MainView::Doctor);
    render_to_text(&mut app, 140, 30);
    app.split_active_pane_right();
    render_to_text(&mut app, 140, 30);
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Core(MainView::Doctor))
    ));

    app.handle_key(ctrl_key('w'), &app_tx, &log_tx).unwrap();

    assert_eq!(app.pane_tree.leaf_count(), 1);
    assert_eq!(app.tabs.len(), 2);
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Core(MainView::Settings))
    ));
}

#[test]
fn side_panel_overrides_survive_cutoff_crossing() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    let (app_tx, log_tx) = test_channels();
    render_to_buffer(&mut app, 90, 24);
    assert_eq!(app.focus_pane, FocusPane::Composer);
    app.handle_key(ctrl_key('e'), &app_tx, &log_tx).unwrap();
    for (width, height) in [
        (90, 24),
        (90, 30),
        (115, 30),
        (116, 30),
        (115, 24),
        (39, 24),
    ] {
        render_to_buffer(&mut app, width, height);
        assert!(app.layout.side_panel.is_some());
        assert_eq!(app.focus_pane, FocusPane::Side);
    }
    render_to_buffer(&mut app, 38, 24);
    assert!(app.layout.side_panel.is_none());
    assert_eq!(app.focus_pane, FocusPane::Main);
    app.focus_pane = FocusPane::Composer;
    render_to_buffer(&mut app, 116, 24);
    assert_eq!(app.focus_pane, FocusPane::Composer);
    app.handle_key(ctrl_key('b'), &app_tx, &log_tx).unwrap();
    for (width, height) in [(116, 24), (116, 32), (160, 32), (115, 32)] {
        render_to_buffer(&mut app, width, height);
        assert!(app.layout.side_panel.is_none());
    }
    render_to_buffer(&mut app, 116, 24);
    assert!(app.layout.side_panel.is_none());
}

#[test]
fn side_panel_resize_precedes_shortcut_in_same_input_batch() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    render_to_buffer(&mut app, 160, 24);

    let events = vec![Event::Resize(90, 24), Event::Key(ctrl_key('e'))];
    handle_terminal_event_batch_direct(&mut app, &app_tx, &log_tx, events, Instant::now()).unwrap();
    render_to_buffer(&mut app, 90, 24);
    assert!(app.layout.side_panel.is_some());
    assert_eq!(app.active_side_panel, SidePanel::Explorer);
    assert_eq!(app.focus_pane, FocusPane::Side);

    let events = vec![Event::Resize(160, 24), Event::Key(ctrl_key('b'))];
    handle_terminal_event_batch_direct(&mut app, &app_tx, &log_tx, events, Instant::now()).unwrap();
    render_to_buffer(&mut app, 160, 24);
    assert!(app.layout.side_panel.is_none());
    assert_eq!(app.focus_pane, FocusPane::Main);
}

#[test]
fn hidden_side_panel_rejects_input_before_redraw() {
    let (_temp, root) = temp_root();
    fs::write(root.join("README.md"), "hello").unwrap();
    let mut app = test_app(root);
    let (app_tx, log_tx) = test_channels();
    app.reveal_side_panel(SidePanel::Explorer);
    render_to_buffer(&mut app, 100, 24);
    let x = app.layout.side_panel.unwrap().x;
    let y = app.layout.explorer_row_hits[0].y;
    let divider = app.layout.side_splitter_x.unwrap();
    app.handle_key(ctrl_key('b'), &app_tx, &log_tx).unwrap();
    app.handle_key(
        KeyEvent::new(KeyCode::F(6), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.focus_pane, FocusPane::Main);
    app.handle_mouse_event(mouse(MouseEventKind::Down(MouseButton::Left), x, y));
    assert_ne!(app.focus_pane, FocusPane::Side);
    app.handle_mouse_event(mouse(MouseEventKind::Down(MouseButton::Left), divider, y));
    assert!(!app.mouse.resizing_side_panel);
}

#[test]
fn side_panel_restart_preserves_visibility_and_focus() {
    for (panel, item, shortcut) in [
        (SidePanel::Explorer, ActivityRailItem::Explorer, 'e'),
        (SidePanel::Git, ActivityRailItem::Git, 'g'),
        (SidePanel::Backlog, ActivityRailItem::Backlog, 'b'),
    ] {
        let (_temp, root) = temp_root();
        let (mut app, tx, logs) = test_app_with_channels(root.clone());
        render_to_buffer(&mut app, 160, 30);
        app.reveal_side_panel(panel);
        assert_eq!(app.side_panel_override, None);
        for (index, open) in [false, true, false, true].into_iter().enumerate() {
            app.writer = Some(WorkspaceWriter::start(root.clone()));
            if index == 0 || index == 3 {
                app.handle_key(ctrl_key(if open { shortcut } else { 'b' }), &tx, &logs)
                    .unwrap();
            } else {
                click_activity_rail_item(&mut app, item);
            }
            assert_eq!(app.side_panel_override, Some(open), "{panel:?} {index}");
            app.persist_tui_state_if_changed();
            app.flush_workspace_writer().unwrap();
            drop(app);
            app = test_app(root.clone());
            assert_eq!(app.side_panel_override, Some(open));
            assert_eq!(app.active_side_panel, panel);
            let _guard = super::super::guarded_fs::forbid_io();
            for width in [160, 160, 90, 38, 39] {
                render_to_buffer(&mut app, width, 30);
                assert_eq!(app.side_panel_visible, open && width >= 39);
                let focused = index == 1 || (index == 3 && shortcut != 'b');
                assert_eq!(app.focus_pane == FocusPane::Side, focused && width >= 90);
            }
        }
    }
}

#[test]
fn side_panel_legacy_hide_requires_both_flags() {
    let (_temp, root) = temp_root();
    for auto in [None, Some(true), Some(false)] {
        save_tui_state(
            &root,
            TuiState {
                side_panel_visible: Some(false),
                side_panel_auto_hidden: auto,
                ..TuiState::default()
            },
        )
        .unwrap();
        let mut app = test_app(root.clone());
        app.reconcile_side_panel(160);
        assert_eq!(app.side_panel_visible, auto != Some(false));
    }
}

#[test]
fn side_panel_pending_reveal_waits_for_physical_minimum() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    let (app_tx, log_tx) = test_channels();
    render_to_buffer(&mut app, 38, 24);
    app.handle_key(ctrl_key('g'), &app_tx, &log_tx).unwrap();
    let buffer = render_to_buffer(&mut app, 38, 24);
    assert!(app.layout.side_panel.is_none());
    assert_ne!(app.focus_pane, FocusPane::Side);
    assert!(!activity_rail_item_is_active(
        &app,
        &buffer,
        ActivityRailItem::Git
    ));
    render_to_buffer(&mut app, 39, 24);
    assert!(app.layout.side_panel.is_some());
    assert_eq!(app.active_side_panel, SidePanel::Git);
    assert_eq!(app.focus_pane, FocusPane::Composer);
}

#[test]
fn manual_side_panel_reveal_clears_auto_hidden_state() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.open_core_tab(MainView::Settings);
    while app.pane_tree.leaf_count() < 5 {
        render_to_text(&mut app, 220, 60);
        app.push_tab_auto_panel(MainTabKind::Core(MainView::Doctor));
    }
    assert!(!app.side_panel_visible);
    assert!(app.side_panel_auto_hidden());

    app.reveal_side_panel(SidePanel::Git);
    app.restore_auto_hidden_side_panel_if_room();

    assert!(app.side_panel_visible);
    assert!(!app.side_panel_auto_hidden());
    assert_eq!(app.active_side_panel, SidePanel::Git);

    app.set_side_panel_visible(false);
    app.restore_auto_hidden_side_panel_if_room();
    assert!(!app.side_panel_visible);
}

#[test]
fn side_panel_crowding_respects_width_and_manual_hides() {
    for manual_hide in [true, false] {
        let (_temp, root) = temp_root();
        let mut app = test_app(root);
        app.open_core_tab(MainView::Settings);
        app.open_core_tab(MainView::Doctor);
        for axis in [
            PaneAxis::Horizontal,
            PaneAxis::Vertical,
            PaneAxis::Horizontal,
        ] {
            render_to_buffer(&mut app, 320, 80);
            app.split_active_pane(axis);
        }
        render_to_buffer(&mut app, 320, 80);
        app.set_side_panel_visible(!manual_hide);
        app.split_active_pane_down();
        assert_eq!(app.pane_tree.leaf_count(), 5);
        assert_eq!(app.side_panel_visible, !manual_hide);
        if !manual_hide {
            render_to_buffer(&mut app, 90, 40);
        }
        app.force_close_pane(app.active_pane_id);
        assert_eq!(app.pane_tree.leaf_count(), 4);
        assert_eq!(app.side_panel_visible, !manual_hide);
        render_to_buffer(&mut app, 160, 40);
        assert_eq!(app.side_panel_visible, !manual_hide);
    }
}

#[test]
fn manual_splits_trigger_side_panel_crowding_rules() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.open_core_tab(MainView::Settings);
    app.open_core_tab(MainView::Doctor);
    for axis in [
        PaneAxis::Horizontal,
        PaneAxis::Vertical,
        PaneAxis::Horizontal,
        PaneAxis::Vertical,
    ] {
        render_to_text(&mut app, 320, 80);
        app.split_active_pane(axis);
    }

    assert_eq!(app.pane_tree.leaf_count(), 5);
    assert!(!app.side_panel_visible);
    assert!(app.side_panel_auto_hidden());

    app.force_close_pane(app.active_pane_id);

    assert_eq!(app.pane_tree.leaf_count(), 4);
    assert!(app.side_panel_visible);
    assert!(!app.side_panel_auto_hidden());
}

#[test]
fn pane_tab_removal_keeps_selection_rule_shared() {
    let mut tree = PaneNode::leaf(1);
    tree.set_active_tab_for_pane(1, Some(10));
    tree.set_active_tab_for_pane(1, Some(20));
    tree.set_active_tab_for_pane(1, Some(30));
    assert_eq!(tree.tab_id_for_pane(1), Some(30));

    assert_eq!(
        tree.remove_tab(20),
        Some(PaneTabRemoval {
            pane_id: 1,
            tab_id: 20,
            was_active: false,
        })
    );
    assert_eq!(tree.tab_ids_for_pane(1).unwrap(), &[10, 30]);
    assert_eq!(tree.tab_id_for_pane(1), Some(30));

    assert_eq!(
        tree.split_pane(1, PaneAxis::Horizontal, 2, PaneSplitSource::MoveActiveTab),
        Some(PaneSplitResult {
            source_pane_id: 1,
            new_pane_id: 2,
            tab_id: 30,
        })
    );
    assert_eq!(tree.tab_ids_for_pane(1).unwrap(), &[10]);
    assert_eq!(tree.tab_id_for_pane(1), Some(10));
    assert_eq!(tree.tab_id_for_pane(2), Some(30));
}

#[test]
fn inactive_terminal_split_renders_but_only_focused_terminal_captures_keys() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    clear_startup_tab(&mut app);
    let written = Arc::new(Mutex::new(Vec::new()));
    app.open_core_tab(MainView::Settings);
    let mut terminal = process_stub(&root, "terminal");
    terminal.writer = Some(recording_writer(written.clone()));
    let terminal_id = app.push_tab(MainTabKind::Process(Box::new(terminal)));
    app.switch_tab_previous();
    render_to_text(&mut app, 140, 30);
    app.handle_key(alt_key(KeyCode::Char('\\')), &app_tx, &log_tx)
        .unwrap();
    let buffer = process_tab_ref(&app, terminal_id).output_buffer.clone();
    push_shared_output(&buffer, b"terminal-ready\r\n");
    app.handle_tui_message(TuiMessage::Session(TuiSessionMessage::OutputReady(
        TuiSessionOutputTarget::Process {
            tab_id: terminal_id,
        },
    )));
    render_to_text(&mut app, 140, 30);
    let workflow_pane = app.active_pane_id;
    let terminal_pane = app
        .layout
        .pane_hits
        .iter()
        .find(|pane| pane.id != workflow_pane)
        .unwrap()
        .id;
    app.focus_pane(workflow_pane);
    let inactive_text = render_to_text(&mut app, 140, 30);

    assert!(inactive_text.contains("terminal-ready"));
    assert!(app.layout.side_panel.is_some());
    assert!(app.layout.composer.is_some());
    app.handle_key(
        KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(written.lock().unwrap().is_empty());

    app.focus_pane(terminal_pane);
    app.handle_key(
        KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    render_to_text(&mut app, 140, 30);

    assert_eq!(&*written.lock().unwrap(), b"x");
    assert!(app.layout.side_panel.is_some());
    assert!(app.layout.composer.is_some());
}

#[test]
fn mouse_click_focuses_pane_under_cursor() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.open_core_tab(MainView::Settings);
    app.open_core_tab(MainView::Doctor);
    render_to_text(&mut app, 140, 30);
    app.split_active_pane_right();
    render_to_text(&mut app, 140, 30);
    let inactive = app
        .layout
        .pane_hits
        .iter()
        .find(|pane| pane.id != app.active_pane_id)
        .cloned()
        .unwrap();

    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        inactive.content.x.saturating_add(1),
        inactive.content.y.saturating_add(1),
    ));

    assert_eq!(app.active_pane_id, inactive.id);
    assert_eq!(app.active_pane_tab_id(), inactive.tab_id);
}

#[test]
fn queue_tab_supports_selection_and_refresh() {
    let (_temp, root) = temp_root();
    let first = write_blocked_queue_item(&root);
    let store = QueueStore::new(root.clone());
    let mut second = test_queue_item("status");
    second.status = QueueItemStatus::Pending;
    let second_id = second.id;
    store.write_item(&second).unwrap();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.open_core_tab(MainView::Queue);
    let text = render_to_text(&mut app, 140, 24);

    assert!(text.contains("Queue"), "{text}");
    assert!(text.contains(&first.id.to_string()[..8]), "{text}");

    app.handle_key(
        KeyEvent::new(KeyCode::Down, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.selected_queue_item, 1);
    let text = render_to_text(&mut app, 140, 40);
    assert!(text.contains(&second_id.to_string()[..8]), "{text}");

    store.cancel_item(second_id).unwrap();
    app.handle_key(
        KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.status_message.as_deref(), Some("queue refreshed"));
    assert_eq!(
        app.queue_items
            .iter()
            .find(|item| item.id == second_id)
            .map(|item| item.status),
        Some(QueueItemStatus::Cancelled)
    );
}

#[test]
fn queue_tab_marks_conflict_rows_with_conflict_icon() {
    let (_temp, root) = temp_root();
    let conflict = write_blocked_queue_item(&root);
    let mut app = test_app(root);
    app.icon_mode = IconMode::Unicode;
    app.open_core_tab(MainView::Queue);

    let text = render_to_text(&mut app, 140, 24);

    assert!(text.contains("⚠ conflict"), "{text}");
    assert!(text.contains(&conflict.id.to_string()[..8]), "{text}");
    assert_eq!(
        crate::tui::queue_status::queue_conflict_icon(
            QueueItemStatus::Running,
            QueuePhase::ResolvingConflicts,
            IconMode::Unicode,
        ),
        Some("⚠")
    );
}

#[test]
fn queue_tab_renders_recovery_lines_and_row_hitbox_height() {
    let (_temp, root) = temp_root();
    let store = QueueStore::new(root.clone());
    let mut item = write_blocked_queue_item(&root);
    item.status = QueueItemStatus::Blocked;
    item.phase = QueuePhase::Queued;
    item.error = None;
    item.task_delivery_rehearsal = Some(QueueTaskDeliveryRehearsalMetadata {
        base_head: Some("base".to_owned()),
        attempt_count: 1,
        pooled_worktree_path: Some("pool/rehearsal".into()),
        rehearsed_patch_path: Some(".forgra/queue/rehearsed.patch".into()),
        failure_reason: Some("queue test failed".to_owned()),
        target_head_ref: None,
        target_replay_started: false,
    });
    item.conflict_resolution = Some(QueueConflictResolutionMetadata {
        base_head: Some("base".to_owned()),
        attempt_count: 1,
        pooled_worktree_path: Some("pool/rehearsal".into()),
        resolved_patch_path: Some(".forgra/queue/resolved.patch".into()),
        failure_reason: Some("queue test failed".to_owned()),
        ..Default::default()
    });
    item.ai_conflict_recovery_conflicted_paths = vec!["README.md".to_owned()];
    store.write_item(&item).unwrap();

    let mut app = test_app(root);
    app.open_core_tab(MainView::Queue);
    let text = render_to_text(&mut app, 140, 30);

    assert!(text.contains("retained_worktree: pool/rehearsal"), "{text}");
    assert!(text.contains("conflicted_path: README.md"), "{text}");
    assert!(text.contains("failure_reason: queue test failed"), "{text}");
    assert!(
        text.contains("rehearsed_patch: .forgra/queue/rehearsed.patch"),
        "{text}"
    );
    assert!(
        text.contains("resolved_patch: .forgra/queue/resolved.patch"),
        "{text}"
    );
    assert!(
        text.contains(&format!("next: forgra queue retry {}", item.id)),
        "{text}"
    );
    assert!(
        text.contains(&format!("next: forgra queue cancel {}", item.id)),
        "{text}"
    );
    assert!(
        text.contains(&format!("next: forgra queue logs {}", item.id)),
        "{text}"
    );

    let row = main_hit(&app, |kind| {
        matches!(kind, MainContentHitKind::QueueItem(0))
    });
    assert_eq!(row.area.height, 9);
}

#[test]
fn queue_tab_renders_action_buttons_and_clicks_confirm() {
    let (_temp, root) = temp_root();
    let store = QueueStore::new(root.clone());
    let mut item = test_queue_item("reset");
    item.status = QueueItemStatus::ConfirmationRequired;
    if let QueueItemKind::GitCommand { args, .. } = &mut item.kind {
        *args = vec!["reset".to_owned(), "--hard".to_owned()];
    }
    let item_id = item.id;
    store.write_item(&item).unwrap();
    let mut app = test_app(root);
    app.open_core_tab(MainView::Queue);

    let text = render_to_text(&mut app, 140, 24);
    assert!(text.contains("[ Retry ]"));
    assert!(text.contains("[ Confirm ]"));
    assert!(text.contains("[ Cancel ]"));
    assert!(text.contains("[ Refresh ]"));

    let confirm = main_hit(&app, |kind| {
        matches!(kind, MainContentHitKind::QueueAction(QueueAction::Confirm))
    });
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        confirm.area.x,
        confirm.area.y,
    ));

    let confirmed = store.read_item(item_id).unwrap();
    assert_eq!(confirmed.status, QueueItemStatus::Pending);
    assert!(confirmed.confirmed);
}

#[test]
fn queue_tab_row_click_selects_queue_item() {
    let (_temp, root) = temp_root();
    let store = QueueStore::new(root.clone());
    let first = test_queue_item("first");
    let second = test_queue_item("second");
    store.write_item(&first).unwrap();
    store.write_item(&second).unwrap();
    let mut app = test_app(root);
    app.open_core_tab(MainView::Queue);
    render_to_text(&mut app, 140, 24);

    let row = main_hit(&app, |kind| {
        matches!(kind, MainContentHitKind::QueueItem(1))
    });
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        row.area.x,
        row.area.y,
    ));

    assert_eq!(app.selected_queue_item, 1);
}

#[test]
fn mouse_wheel_scrolls_pane_under_cursor_without_focusing_it() {
    let (_temp, root) = temp_root();
    let first = root.join("first.txt");
    let second = root.join("second.txt");
    fs::write(&first, numbered_lines("first", 40)).unwrap();
    fs::write(&second, numbered_lines("second", 40)).unwrap();
    let mut app = test_app(root);
    app.open_file_tab(first.clone());
    app.open_file_tab(second.clone());
    render_to_text(&mut app, 140, 30);
    app.split_active_pane_right();
    render_to_text(&mut app, 140, 30);
    let active_pane = app.active_pane_id;
    let inactive = app
        .layout
        .pane_hits
        .iter()
        .find(|pane| pane.id != active_pane)
        .cloned()
        .unwrap();

    app.handle_mouse_event(mouse(
        MouseEventKind::ScrollDown,
        inactive.content.x.saturating_add(1),
        inactive.content.y.saturating_add(1),
    ));

    assert_eq!(app.active_pane_id, active_pane);
    assert_eq!(file_tab_scroll(&app, &first), Some(3));
    assert_eq!(file_tab_scroll(&app, &second), Some(0));
}

#[test]
fn closing_running_tab_detaches_without_cancelling() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    let (task_key, _) = seed_active_task_tab(&mut app, "implement-review");

    app.close_active_tab();

    let active = app.active_tasks.get(&task_key).unwrap();
    assert!(active.tab_id.is_none());
    assert!(active.detached);
    assert!(!active.cancellation_token.is_cancelled());
}

#[test]
fn process_killed_tab_ignores_late_exit_and_reader_error_statuses() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let tab_id = app.next_tab_id;
    let tab = process_stub(&root, "terminal command");
    app.push_tab_with_id(tab_id, MainTabKind::Process(Box::new(tab)));
    let index = app.tab_index_by_id(tab_id).unwrap();
    if let MainTabKind::Process(tab) = &mut app.tabs[index].kind {
        kill_running_process(tab).unwrap();
    }
    app.error_message = None;

    app.handle_tui_message(TuiMessage::ProcessExited {
        tab_id,
        result: Ok(success_pty_exit()),
    });
    assert!(app.tabs.iter().any(|tab| tab.id == tab_id));
    assert_process_tab_killed(&app, tab_id);
    assert_eq!(app.error_message, None);

    app.handle_tui_message(TuiMessage::ProcessExited {
        tab_id,
        result: Ok(failed_pty_exit(9)),
    });
    assert_process_tab_killed(&app, tab_id);
    assert_eq!(app.error_message, None);

    app.handle_tui_message(TuiMessage::ProcessExited {
        tab_id,
        result: Err("terminal wait failed: boom".to_owned()),
    });
    assert_process_tab_killed(&app, tab_id);
    assert_eq!(app.error_message, None);

    let output_buffer = process_tab_ref(&app, tab_id).output_buffer.clone();
    push_shared_output(&output_buffer, b"late killed process output\r\n");
    app.handle_tui_message(TuiMessage::ProcessPtyReaderFinished {
        tab_id,
        result: Err("terminal read failed: boom".to_owned()),
    });
    assert_process_tab_killed(&app, tab_id);
    assert_eq!(app.error_message, None);
    let text = render_to_text(&mut app, 100, 20);
    assert!(text.contains("late killed process output"), "{text}");
    assert!(!text.contains("code 9"), "{text}");
    assert!(!text.contains("terminal read failed: boom"), "{text}");
}

#[test]
fn side_panel_width_state_round_trips() {
    let (_temp, root) = temp_root();

    save_tui_state(
        &root,
        TuiState {
            side_panel_width: Some(41),
            ..TuiState::default()
        },
    )
    .unwrap();
    let app = test_app(root.clone());
    let (state, warning) = load_tui_state(&root);

    assert!(warning.is_none());
    assert_eq!(state.side_panel_width, Some(41));
    assert_eq!(app.side_panel_width, 41);
}

#[test]
fn mouse_click_on_tab_close_button_closes_tab() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.open_core_tab(MainView::Settings);
    app.open_core_tab(MainView::Queue);
    render_to_text(&mut app, 100, 20);
    let first_hit = app.layout.tab_hits[0].clone();

    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        first_hit.close_x,
        pane_tab_strip(&app, first_hit.pane_id).y,
    ));

    assert_eq!(app.tabs.len(), 2);
    assert!(!app.tabs.iter().any(|tab| tab.id == first_hit.id));
}

#[test]
fn mouse_drag_resizes_side_panel_and_persists_state() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    render_to_text(&mut app, 120, 24);
    let splitter_x = app.layout.side_splitter_x.unwrap();

    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        splitter_x,
        1,
    ));
    app.handle_mouse_event(mouse(MouseEventKind::Drag(MouseButton::Left), 45, 1));
    app.handle_mouse_event(mouse(MouseEventKind::Up(MouseButton::Left), 45, 1));
    let (state, warning) = load_tui_state(&root);

    assert!(warning.is_none());
    assert_eq!(app.side_panel_width, 42);
    assert_eq!(state.side_panel_width, Some(42));
    assert_eq!(state.side_panel_override, None);
    for width in [120, 115, 125, 126] {
        render_to_buffer(&mut app, width, 24);
        assert_eq!(app.layout.side_panel.unwrap().width, 42);
    }
    render_to_buffer(&mut app, 125, 24);
    assert!(app.layout.side_panel.is_none());
    let mut restarted = test_app(root);
    render_to_buffer(&mut restarted, 120, 24);
    assert!(restarted.layout.side_panel.is_none());
}

#[test]
fn mouse_drag_reorders_tabs() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.close_active_tab();
    app.open_core_tab(MainView::Settings);
    app.open_core_tab(MainView::Queue);
    app.open_core_tab(MainView::Doctor);
    render_to_text(&mut app, 120, 24);
    let first = app.layout.tab_hits[0].clone();
    let third = app.layout.tab_hits[2].clone();
    let y = pane_tab_strip(&app, first.pane_id).y;

    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        first.x_start,
        y,
    ));
    app.handle_mouse_event(mouse(
        MouseEventKind::Drag(MouseButton::Left),
        third.x_start,
        y,
    ));

    let tab_ids = app
        .pane_tree
        .tab_ids_for_pane(first.pane_id)
        .unwrap()
        .to_vec();
    assert!(matches!(
        app.tabs
            .iter()
            .find(|tab| tab.id == tab_ids[0])
            .map(|tab| &tab.kind),
        Some(MainTabKind::Core(MainView::Queue))
    ));
    assert!(matches!(
        app.tabs
            .iter()
            .find(|tab| tab.id == tab_ids[1])
            .map(|tab| &tab.kind),
        Some(MainTabKind::Core(MainView::Settings))
    ));
}

#[test]
fn mouse_drag_moves_tab_to_other_pane_and_collapses_empty_source() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    clear_startup_tab(&mut app);
    app.open_core_tab(MainView::Settings);
    let workflows_id = app.active_tab_id().unwrap();
    app.open_core_tab(MainView::Doctor);
    let doctor_id = app.active_tab_id().unwrap();
    render_to_text(&mut app, 140, 30);
    app.split_active_pane_right();
    render_to_text(&mut app, 140, 30);
    let workflows_hit = app
        .layout
        .tab_hits
        .iter()
        .find(|hit| hit.id == workflows_id)
        .cloned()
        .unwrap();
    let doctor_hit = app
        .layout
        .tab_hits
        .iter()
        .find(|hit| hit.id == doctor_id)
        .cloned()
        .unwrap();

    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        workflows_hit.x_start,
        pane_tab_strip(&app, workflows_hit.pane_id).y,
    ));
    app.handle_mouse_event(mouse(
        MouseEventKind::Drag(MouseButton::Left),
        doctor_hit.x_start,
        pane_tab_strip(&app, doctor_hit.pane_id).y,
    ));

    assert_eq!(app.pane_tree.leaf_count(), 1);
    let remaining = app.pane_tree.first_leaf_id();
    assert_eq!(
        app.pane_tree.tab_ids_for_pane(remaining).unwrap(),
        &[workflows_id, doctor_id]
    );
}
