use super::*;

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
