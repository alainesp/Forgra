use super::*;

fn subtask_details_badge_hit(app: &mut TuiApp, width: u16, height: u16) -> MainContentHit {
    let _ = render_to_buffer(app, width, height);
    main_hit_with_scope(app, TaskDetailHitScope::Dashboard, |kind| {
        matches!(kind, MainContentHitKind::DashboardSubtaskBadge { .. })
    })
}

fn subtask_details_open_from_badge(app: &mut TuiApp, width: u16, height: u16) {
    let badge = subtask_details_badge_hit(app, width, height);
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        badge.area.x,
        badge.area.y,
    ));
    assert!(app.subtask_details.is_some());
}

#[test]
fn subtask_details_unstarted_rows_show_dashes_and_cannot_open_output() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let (mut parent, mut first, mut second) = dashboard_subtask_group_tasks(
        &root,
        TaskStatus::WaitingForDependencies,
        TaskStatus::Queued,
        TaskStatus::WaitingForDependencies,
    );
    let parent_id = parent.metadata.id;
    let first_id = first.metadata.id;
    parent.metadata.step_executions.clear();
    for child in [&mut first, &mut second] {
        child.metadata.steps[0].started_at = None;
        child.metadata.steps[0].completed_at = None;
        child.metadata.steps[0].attempts = 2;
        child.metadata.steps[0].status = StepStatus::Pending;
        child.metadata.step_executions.clear();
    }
    let parent = persist_dashboard_recent_task(&root, parent);
    let first = persist_dashboard_recent_task(&root, first);
    let second = persist_dashboard_recent_task(&root, second);
    app.recent_tasks = vec![parent, first, second];

    let details = app
        .dashboard_subtask_details(
            TaskCardSelection::Recent(parent_id),
            OffsetDateTime::now_utc(),
        )
        .expect("details");
    assert_eq!(details.completed, 0);
    assert_eq!(details.total, 3);
    assert_eq!(details.rows.len(), 3);
    assert!(
        details
            .rows
            .iter()
            .all(|row| !row.started && row.cost == "—" && row.elapsed == "—")
    );
    assert!(!app.dashboard_subtask_activation_allowed(
        TaskCardSelection::Recent(parent_id),
        first_id,
        OffsetDateTime::now_utc(),
    ));

    subtask_details_open_from_badge(&mut app, 140, 32);
    let (app_tx, log_tx) = test_channels();
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.subtask_details.is_some());
    assert!(!matches!(active_tab_kind(&app), Some(MainTabKind::Task(_))));
}

#[test]
fn subtask_details_archived_parallel_group_preserves_costs_and_badge_bounds() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let (mut parent, mut first, mut second) = dashboard_subtask_group_tasks(
        &root,
        TaskStatus::Completed,
        TaskStatus::Completed,
        TaskStatus::Completed,
    );
    let old = OffsetDateTime::now_utc() - time::Duration::hours(24);
    parent.metadata.updated_at = old;
    parent.metadata.subtasks.as_mut().unwrap().parallel = true;
    second
        .metadata
        .parent_subtask
        .as_mut()
        .unwrap()
        .previous_sibling_id = None;
    for (child, id, tokens_read) in [
        (&mut first, "done", 1_000_000),
        (&mut second, "current", 2_000_000),
    ] {
        child.metadata.updated_at = old;
        let mut step = dashboard_priced_step(
            id,
            Some(HarnessKind::FakeCodex),
            "gpt-5.3-codex",
            StepUsageMetrics {
                tokens_read,
                ..Default::default()
            },
        );
        step.started_at = Some(old - time::Duration::seconds(42));
        step.completed_at = Some(old);
        child.metadata.steps = vec![step];
    }
    app.recent_tasks = vec![second, parent, first];
    app.open_core_tab(MainView::ArchivedTasks);
    for mode in [IconMode::Ascii, IconMode::Unicode, IconMode::Nerd] {
        app.icon_mode = mode;
        let buffer = render_to_buffer(&mut app, 160, 32);
        assert!(buffer_to_text(&buffer).contains("~$5.25"));
        let hit = main_hit_with_scope(&app, TaskDetailHitScope::ArchivedTasks, |kind| {
            matches!(kind, MainContentHitKind::DashboardSubtaskBadge { .. })
        });
        assert_eq!(hit.area.width, 3);
        for x in hit.area.x - 1..=hit.area.right() {
            assert_eq!(
                buffer[(x, hit.area.y)]
                    .modifier
                    .contains(Modifier::UNDERLINED),
                (hit.area.x..hit.area.right()).contains(&x)
            );
        }
        app.handle_mouse_event(mouse(
            MouseEventKind::Down(MouseButton::Left),
            hit.area.right() - 1,
            hit.area.y,
        ));
        let frame = render_to_text(&mut app, 160, 32);
        for expected in ["3 of 3 complete", "$1.75", "$3.50", "42s"] {
            assert!(frame.contains(expected), "{frame}");
        }
        app.subtask_details_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
    }
}
