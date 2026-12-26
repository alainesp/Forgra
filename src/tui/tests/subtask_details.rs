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

fn subtask_details_row_cell(
    buffer: &Buffer,
    body_area: Rect,
    scroll: usize,
    viewport_height: usize,
    row_ranges: &[(usize, usize)],
    row: usize,
    needle: &str,
) -> (Color, Color, Modifier) {
    let (start, end) = row_ranges[row];
    for line in start..end {
        if line < scroll || line >= scroll.saturating_add(viewport_height) {
            continue;
        }
        let y = body_area.y + (line - scroll) as u16;
        let text = buffer_row_text(buffer, y, body_area.x, body_area.width);
        if let Some(offset) = text.find(needle) {
            let column = UnicodeWidthStr::width(&text[..offset]);
            let x = body_area.x + u16::try_from(column).expect("column fits in u16");
            let cell = &buffer[(x, y)];
            return (cell.fg, cell.bg, cell.modifier);
        }
    }
    panic!("{needle:?} not found in subtask row {row}");
}

#[test]
fn subtask_details_badge_opens_dialog_and_enter_opens_output() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let (parent, mut first, mut second) = dashboard_subtask_group_tasks(
        &root,
        TaskStatus::Running,
        TaskStatus::Completed,
        TaskStatus::Running,
    );
    let second_id = second.metadata.id;
    let parent_id = parent.metadata.id;
    first.metadata.steps[0].started_at = Some(OffsetDateTime::UNIX_EPOCH);
    first.metadata.steps[0].completed_at = Some(OffsetDateTime::UNIX_EPOCH);
    second.metadata.steps[0].started_at = Some(OffsetDateTime::UNIX_EPOCH);
    let parent = persist_dashboard_recent_task(&root, parent);
    let first = persist_dashboard_recent_task(&root, first);
    let second = persist_dashboard_recent_task(&root, second);
    app.recent_tasks = vec![second, parent, first];

    let rendered = render_to_buffer(&mut app, 140, 32);
    let badge = main_hit_with_scope(&app, TaskDetailHitScope::Dashboard, |kind| {
        matches!(kind, MainContentHitKind::DashboardSubtaskBadge { .. })
    });
    let badge_text = buffer_row_text(&rendered, badge.area.y, badge.area.x, badge.area.width);
    assert_eq!(badge_text, "2/3");
    assert!(
        rendered[(badge.area.x, badge.area.y)]
            .modifier
            .contains(Modifier::UNDERLINED)
    );
    assert!(
        !rendered[(badge.area.x.saturating_sub(1), badge.area.y)]
            .modifier
            .contains(Modifier::UNDERLINED)
    );
    assert!(matches!(
        badge.kind,
        MainContentHitKind::DashboardSubtaskBadge {
            selection: TaskCardSelection::Recent(id),
            child_id: Some(child)
        } if id == parent_id && child == second_id
    ));

    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        badge.area.x,
        badge.area.y,
    ));
    let dialog = app.subtask_details.as_ref().expect("dialog");
    assert_eq!(dialog.highlighted_child(), Some(second_id));
    assert_eq!(
        app.selected_task_card,
        Some(TaskCardSelection::Recent(parent_id))
    );
    assert_eq!(app.dashboard_focus, DashboardFocus::Timeline);

    let buffer = render_to_buffer(&mut app, 140, 32);
    let text = buffer_to_text(&buffer);
    assert!(text.contains("Tasks · 1 of 3 complete"), "{text}");
    assert!(text.contains("Parent · Parent task"), "{text}");
    assert!(text.contains("Title"), "{text}");
    assert!(text.contains("Status"), "{text}");
    assert!(text.contains("Cost"), "{text}");
    assert!(text.contains("Time"), "{text}");
    assert!(text.contains("first child"), "{text}");
    assert!(text.contains("second child"), "{text}");
    assert!(text.contains("Completed"), "{text}");
    assert!(text.contains("Running · Current"), "{text}");
    assert!(text.contains("Enter Open output · Esc Close"), "{text}");

    let (app_tx, log_tx) = test_channels();
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.subtask_details.is_none());
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Task(tab)) if tab.task_id == second_id
    ));
    let output = app.active_pane_tab_id();
    let count = app.tabs.len();
    app.activate_tab_by_id(badge.tab_id);
    subtask_details_open_from_badge(&mut app, 160, 34);
    app.subtask_details_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert_eq!(app.active_pane_tab_id(), output);
    assert_eq!(app.tabs.len(), count);
}

#[test]
fn subtask_details_escape_preserves_parent_selection() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let (parent, first, second) = dashboard_subtask_group_tasks(
        &root,
        TaskStatus::Running,
        TaskStatus::Completed,
        TaskStatus::Running,
    );
    let parent_id = parent.metadata.id;
    app.recent_tasks = vec![first, parent, second];
    subtask_details_open_from_badge(&mut app, 140, 32);
    let (app_tx, log_tx) = test_channels();
    app.handle_key(
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.subtask_details.is_none());
    assert_eq!(
        app.selected_task_card,
        Some(TaskCardSelection::Recent(parent_id))
    );
}

#[test]
fn subtask_details_plan_group_retry_respects_prefix_and_generation() {
    use crate::artifacts::{GroupPhase, GroupResult, PlanGroup, PlanMember};

    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let (mut parent, mut first, mut second) = dashboard_subtask_group_tasks(
        &root,
        TaskStatus::WaitingForDependencies,
        TaskStatus::Completed,
        TaskStatus::WaitingForDependencies,
    );
    let parent_id = parent.metadata.id;
    let first_id = first.metadata.id;
    let second_id = second.metadata.id;
    parent.metadata.kind = TaskKind::Workflow;
    parent.metadata.workflow_id = "plan_implement_review".into();
    parent.metadata.step_executions.clear();
    let first_result = GroupResult {
        base_head: "base".into(),
        id: first_id,
        generation: 1,
        predecessor: None,
        implementation: 1,
        tests: 2,
        review: None,
        git: None,
        digest: "digest".into(),
        empty: false,
    };
    let subtasks = parent.metadata.subtasks.as_mut().unwrap();
    subtasks.workflow = Some(PlanGroup {
        sequence: 1,
        attempt: 1,
        question: Some("q".into()),
        markdown_digest: "m".into(),
        review_override: None,
        assessment_digest: "a".into(),
        outcomes: vec!["one".into(), "two".into()],
        generation: 2,
        prepared: 2,
        phase: GroupPhase::Executing,
        pause: None,
        answer_order: None,
        serial_predecessors: Vec::new(),
        results: vec![first_result],
        superseded: Vec::new(),
        retry_input: None,
        integration: None,
        instructions: String::new(),
    });
    first.metadata.parent_subtask.as_mut().unwrap().workflow = Some(PlanMember {
        completion: None,
        retry_input: None,
        superseded_through: 0,
        inherited_digest: None,
        refreshed_digest: None,
        review_override: None,
        outcome: "one".into(),
        generation: 1,
    });
    second.metadata.steps[0].started_at = None;
    second.metadata.steps[0].completed_at = None;
    second.metadata.steps[0].status = StepStatus::Pending;
    second.metadata.steps[0].attempts = 1;
    second.metadata.step_executions.clear();
    let old = second
        .metadata
        .record_step_execution_start("done", 1, OffsetDateTime::UNIX_EPOCH);
    second
        .metadata
        .step_executions
        .retain(|e| e.sequence == old);
    second.metadata.parent_subtask.as_mut().unwrap().workflow = Some(PlanMember {
        completion: None,
        retry_input: None,
        superseded_through: old,
        inherited_digest: None,
        refreshed_digest: None,
        review_override: None,
        outcome: "two".into(),
        generation: 2,
    });

    let parent = persist_dashboard_recent_task(&root, parent);
    let first = persist_dashboard_recent_task(&root, first);
    let second = persist_dashboard_recent_task(&root, second);
    app.recent_tasks = vec![first, parent, second];

    let details = app
        .dashboard_subtask_details(
            TaskCardSelection::Recent(parent_id),
            OffsetDateTime::now_utc(),
        )
        .expect("details");
    assert_eq!(details.completed, 1);
    assert_eq!(details.total, 3);
    assert!(details.rows[0].available && details.rows[0].completed);
    assert!(details.rows[1].available);
    assert_eq!(details.rows.len(), 3);
    assert_eq!(details.rows[2].task_id, parent_id);
    assert_eq!(details.rows[2].index, 3);
    assert!(
        details.rows[2].title.starts_with("Parent · "),
        "{}",
        details.rows[2].title
    );
    assert_eq!(details.rows[2].status, "Waiting for dependencies");
    assert!(!details.rows[2].started);
    assert_eq!(details.rows[2].cost, "—");
    assert_eq!(details.rows[2].elapsed, "—");
    assert!(!details.rows[1].started);
    assert_eq!(details.rows[1].cost, "—");
    assert!(!app.dashboard_subtask_activation_allowed(
        TaskCardSelection::Recent(parent_id),
        second_id,
        OffsetDateTime::now_utc(),
    ));

    let stale = app
        .recent_tasks
        .iter_mut()
        .find(|run| run.metadata.id == second_id)
        .unwrap();
    stale.metadata.record_step_execution_start(
        "done",
        2,
        OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(1),
    );
    let details = app
        .dashboard_subtask_details(
            TaskCardSelection::Recent(parent_id),
            OffsetDateTime::now_utc(),
        )
        .expect("details");
    assert!(details.rows[1].started);
    assert!(app.dashboard_subtask_activation_allowed(
        TaskCardSelection::Recent(parent_id),
        second_id,
        OffsetDateTime::now_utc(),
    ));
    let second = &mut app.recent_tasks[2].metadata;
    second.status = TaskStatus::Completed;
    second
        .parent_subtask
        .as_mut()
        .unwrap()
        .workflow
        .as_mut()
        .unwrap()
        .generation = 1;
    let selection = TaskCardSelection::Recent(parent_id);
    let details = app
        .dashboard_subtask_details(selection, OffsetDateTime::now_utc())
        .unwrap();
    assert_eq!(details.completed, 1);
    assert_eq!(details.rows[1].status, "Unavailable");

    for (phase, pause, badge_text, highlighted) in [
        (GroupPhase::Preparing, None, "2/3 · Preparing", second_id),
        (
            GroupPhase::Executing,
            Some("paused".into()),
            "2/3 · Paused",
            second_id,
        ),
        (
            GroupPhase::Invalidating,
            None,
            "2/3 · Invalidating",
            second_id,
        ),
        (
            GroupPhase::Integrating,
            None,
            "3/3 · Integrating",
            parent_id,
        ),
    ] {
        let group = app.recent_tasks[1]
            .metadata
            .subtasks
            .as_mut()
            .unwrap()
            .workflow
            .as_mut()
            .unwrap();
        group.phase = phase;
        group.pause = pause;
        app.dashboard_frame_cache.clear();
        let badge = subtask_details_badge_hit(&mut app, 140, 32);
        assert!(matches!(
            badge.kind,
            MainContentHitKind::DashboardSubtaskBadge { child_id: Some(id), .. } if id == highlighted
        ));
        assert_eq!(badge.area.width as usize, badge_text.chars().count());
        let buffer = render_to_buffer(&mut app, 140, 32);
        assert_eq!(
            buffer_row_text(&buffer, badge.area.y, badge.area.x, badge.area.width),
            badge_text
        );
        subtask_details_open_from_badge(&mut app, 140, 32);
        assert_eq!(
            app.subtask_details.as_ref().unwrap().highlighted_child(),
            Some(highlighted)
        );
        // The highlighted child is stale and the parent has no execution
        // output in this fixture, so Enter must not open anything.
        app.subtask_details_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(app.subtask_details.is_some());
        app.subtask_details_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
    }
}

#[test]
fn subtask_details_narrow_unicode_and_tiny_areas_are_safe() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let (mut parent, mut first, second) = dashboard_subtask_group_tasks(
        &root,
        TaskStatus::Running,
        TaskStatus::Completed,
        TaskStatus::Running,
    );
    let first_id = first.metadata.id;
    let title = "Build café combining e\u{301} with a very long title that must wrap";
    first.metadata.parent_subtask.as_mut().unwrap().title = title.into();
    parent.metadata.subtasks.as_mut().unwrap().children[0].title = title.into();
    let parent = persist_dashboard_recent_task(&root, parent);
    let first = persist_dashboard_recent_task(&root, first);
    let second = persist_dashboard_recent_task(&root, second);
    app.recent_tasks = vec![first, parent, second];
    subtask_details_open_from_badge(&mut app, 120, 32);
    for (width, height) in [(1, 1), (2, 2), (5, 3), (12, 5), (28, 8), (36, 10), (80, 24)] {
        let _ = render_to_buffer(&mut app, width, height);
    }
    let buffer = render_to_buffer(&mut app, 44, 18);
    let text = buffer_to_text(&buffer);
    assert!(text.contains("very long title"), "{text}");
    let dialog = app.subtask_details.as_ref().unwrap();
    let rendered = dialog.rendered.as_ref().unwrap();
    let (start, end) = rendered.row_ranges[0];
    assert!(end > start, "{start} {end}");
    let click_row = rendered.body_area.y + 1;
    if click_row < rendered.body_area.y + rendered.body_area.height {
        app.handle_mouse_event(mouse(
            MouseEventKind::Down(MouseButton::Left),
            rendered.body_area.x + 1,
            click_row,
        ));
        assert!(matches!(
            active_tab_kind(&app),
            Some(MainTabKind::Task(tab)) if tab.task_id == first_id
        ));
    }
}

#[test]
fn subtask_details_guarded_rendering_navigation_and_resize_do_not_load_projections() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let (parent, first, second) = dashboard_subtask_group_tasks(
        &root,
        TaskStatus::Running,
        TaskStatus::Completed,
        TaskStatus::Running,
    );
    app.recent_tasks = vec![first, parent, second];
    let (app_tx, log_tx) = test_channels();

    app.split_active_pane_right();
    app.open_core_tab(MainView::Dashboard);
    super::super::projections::project_fixture_tasks(&mut app);
    reset_projection_load_counts();
    let guard = super::super::guarded_fs::forbid_io();
    let _ = render_to_buffer(&mut app, 160, 32);
    let badge = main_hit_with_scope(&app, TaskDetailHitScope::Dashboard, |kind| {
        matches!(kind, MainContentHitKind::DashboardSubtaskBadge { .. })
    });
    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            badge.area.x,
            badge.area.y,
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.subtask_details.is_some());
    let mut popup_width = |height| {
        render_to_buffer(&mut app, 200, height);
        app.subtask_details
            .as_ref()
            .unwrap()
            .rendered
            .as_ref()
            .unwrap()
            .popup
            .width
    };
    assert_eq!(popup_width(110), popup_width(40));
    assert!(popup_width(110) < 180);
    let _ = render_to_buffer(&mut app, 120, 32);
    app.handle_key(
        KeyEvent::new(KeyCode::Down, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    app.handle_key(
        KeyEvent::new(KeyCode::Home, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let body = app
        .subtask_details
        .as_ref()
        .unwrap()
        .rendered
        .as_ref()
        .unwrap()
        .body_area;
    let _ = handle_terminal_event(&mut app, &app_tx, &log_tx, Event::Resize(90, 24)).unwrap();
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        body.x,
        body.y,
    ));
    assert!(app.subtask_details.as_ref().unwrap().rendered.is_none());
    let _ = render_to_buffer(&mut app, 90, 24);
    app.handle_paste("ignored text").unwrap();
    assert!(app.composer.prompt.is_empty());
    let chosen = app.subtask_details.as_ref().unwrap().highlighted_child();
    let tasks = app.recent_tasks.clone();
    for (stale, result, missing) in [
        (true, Ok(Box::default()), false),
        (false, Err("refresh failed".to_owned()), false),
        (
            false,
            Ok(Box::new(TaskDashboardSnapshot {
                tasks: tasks[1..].to_vec(),
                ..Default::default()
            })),
            true,
        ),
        (
            false,
            Ok(Box::new(TaskDashboardSnapshot {
                tasks,
                ..Default::default()
            })),
            false,
        ),
    ] {
        let generation = app.task_dashboard_projection.begin_refresh().unwrap();
        if stale {
            app.invalidate_task_dashboard_projection(None);
        }
        let _ = render_to_buffer(&mut app, 160, 32);
        app.handle_projection_message(
            TuiProjectionMessage::TaskDashboard { generation, result },
            None,
        );
        let frame = render_to_text(&mut app, 160, 32);
        assert_eq!(frame.contains("Unavailable"), missing, "{frame}");
        assert_eq!(
            app.subtask_details.as_ref().unwrap().highlighted_child(),
            chosen
        );
        if missing {
            app.subtask_details_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
            assert!(app.subtask_details.is_some());
        }
    }
    app.handle_mouse_event(mouse(MouseEventKind::Down(MouseButton::Left), 0, 0));
    assert!(app.subtask_details.is_none());
    app.focus_pane = FocusPane::Composer;
    app.handle_key(
        KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.composer.prompt, "x");
    assert_eq!(projection_load_count(), 0);
    assert_eq!(dashboard_audit_load_count(), 0);
    drop(guard);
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

#[test]
fn subtask_details_status_follows_interrupted_execution_and_terminal_time() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let (parent, mut first, second) = dashboard_subtask_group_tasks(
        &root,
        TaskStatus::Running,
        TaskStatus::Running,
        TaskStatus::Queued,
    );
    let selection = TaskCardSelection::Recent(parent.metadata.id);
    let start = OffsetDateTime::UNIX_EPOCH;
    first.metadata.steps[0].id = "rework-3".into();
    first.metadata.steps[0].started_at = Some(start);
    first.metadata.steps[0].completed_at = Some(start + time::Duration::seconds(12));
    first.metadata.updated_at = start + time::Duration::seconds(20);
    first.metadata.step_executions.clear();
    first
        .metadata
        .record_step_execution_start("rework-3", 1, start);
    app.recent_tasks = vec![first, second, parent];
    let now = start + time::Duration::seconds(31);
    for (status, step, label) in [
        (TaskStatus::Running, StepStatus::Running, "Running"),
        (
            TaskStatus::WaitingForUser,
            StepStatus::WaitingForUser,
            "Waiting for user",
        ),
        (TaskStatus::Failed, StepStatus::Failed, "Failed"),
        (TaskStatus::Blocked, StepStatus::Blocked, "Blocked"),
        (TaskStatus::Stopped, StepStatus::Failed, "Stopped"),
        (TaskStatus::Stopped, StepStatus::Blocked, "Stopped"),
    ] {
        app.recent_tasks[0].metadata.status = status;
        app.recent_tasks[0].metadata.steps[0].status = step;
        let details = app.dashboard_subtask_details(selection, now).unwrap();
        let row = &details.rows[0];
        assert_eq!(row.status, format!("{label} · Rework #3"));
        assert!(row.started);
        if status == TaskStatus::Running {
            assert_eq!(row.elapsed, "31s");
        } else if matches!(status, TaskStatus::Stopped | TaskStatus::Failed) {
            assert_eq!(row.elapsed, "12s");
        }
    }
}

#[test]
fn subtask_details_oversized_row_scrolls_and_stale_input_is_consumed() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let (mut parent, mut first, second) = dashboard_subtask_group_tasks(
        &root,
        TaskStatus::Running,
        TaskStatus::Running,
        TaskStatus::Queued,
    );
    let title = "wide 界 words ".repeat(100);
    first.metadata.parent_subtask.as_mut().unwrap().title = title.clone();
    parent.metadata.subtasks.as_mut().unwrap().children[0].title = title;
    let first_id = first.metadata.id;
    let second_id = second.metadata.id;
    let parent_id = parent.metadata.id;
    app.recent_tasks = vec![first, second, parent];
    subtask_details_open_from_badge(&mut app, 140, 32);
    let _ = render_to_buffer(&mut app, 44, 12);
    let dialog = app.subtask_details.as_ref().unwrap();
    let rendered = dialog.rendered.as_ref().unwrap();
    let height = rendered.viewport_height;
    assert!(height > 0 && rendered.row_ranges[0].1 > 2 * height);
    let (x, y) = (rendered.body_area.x, rendered.body_area.y);
    app.subtask_details_key(KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE));
    let _ = render_to_buffer(&mut app, 44, 12);
    assert_eq!(app.subtask_details.as_ref().unwrap().scroll, height);
    app.subtask_details_key(KeyEvent::new(KeyCode::PageUp, KeyModifiers::NONE));
    assert_eq!(app.subtask_details.as_ref().unwrap().scroll, 0);
    app.handle_mouse_event(mouse(MouseEventKind::ScrollDown, x, y));
    assert!(app.subtask_details.as_ref().unwrap().scroll > 0);
    for (key, id) in [
        (KeyCode::End, parent_id),
        (KeyCode::Left, second_id),
        (KeyCode::Right, parent_id),
        (KeyCode::Home, first_id),
        (KeyCode::Down, second_id),
        (KeyCode::Down, parent_id),
        (KeyCode::Up, second_id),
        (KeyCode::Up, first_id),
    ] {
        app.subtask_details_key(KeyEvent::new(key, KeyModifiers::NONE));
        let _ = render_to_buffer(&mut app, 44, 12);
        assert_eq!(
            app.subtask_details.as_ref().unwrap().highlighted_child(),
            Some(id)
        );
    }
    app.recent_tasks.pop();
    app.handle_paste("stale paste").unwrap();
    assert!(app.subtask_details.is_none());
    assert!(app.composer.prompt.is_empty());
}

#[test]
fn subtask_details_hidden_approval_stays_pending_until_revealed() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let (parent, first, second) = dashboard_subtask_group_tasks(
        &root,
        TaskStatus::Running,
        TaskStatus::Running,
        TaskStatus::Queued,
    );
    let approval = waiting_question_task_with_id(
        &root,
        None,
        "test",
        "plan",
        "Approve?",
        UserQuestionPresentation::PlanApproval {
            plan_step: "plan".into(),
        },
        OffsetDateTime::now_utc(),
    );
    let id = approval.metadata.id;
    app.recent_tasks = vec![first, second, parent, approval];
    project_fixture_tasks(&mut app);
    app.composer.prompt = "draft".into();
    reset_projection_load_counts();
    let _guard = super::super::guarded_fs::forbid_io();
    subtask_details_open_from_badge(&mut app, 160, 42);
    let _ = render_to_buffer(&mut app, 160, 42);
    assert!(app.subtask_details.is_some());
    assert!(app.pending_workflow_prompt(id).is_some());
    app.composer.prompt.clear();
    let _ = render_to_buffer(&mut app, 160, 42);
    assert!(app.subtask_details.is_none());
    assert!(app.pending_workflow_prompt(id).is_some());
    assert_eq!(projection_load_count(), 0);
    assert_eq!(dashboard_audit_load_count(), 0);
}

#[test]
fn subtask_details_parent_row_is_final_and_opens_parent_output() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let (mut parent, first, second) = dashboard_subtask_group_tasks(
        &root,
        TaskStatus::CompletedPendingDelivery,
        TaskStatus::Completed,
        TaskStatus::Completed,
    );
    let parent_id = parent.metadata.id;
    let first_id = first.metadata.id;
    let second_id = second.metadata.id;
    let mut parent_step = dashboard_priced_step(
        "aggregate",
        Some(HarnessKind::FakeCodex),
        "gpt-5.3-codex",
        StepUsageMetrics {
            tokens_read: 1_000_000,
            ..Default::default()
        },
    );
    parent_step.started_at = Some(OffsetDateTime::UNIX_EPOCH);
    parent_step.completed_at = Some(OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(42));
    parent.metadata.steps = vec![parent_step];
    let parent = persist_dashboard_recent_task(&root, parent);
    let first = persist_dashboard_recent_task(&root, first);
    let second = persist_dashboard_recent_task(&root, second);
    app.recent_tasks = vec![first, parent, second];

    let buffer = render_to_buffer(&mut app, 140, 32);
    let badge = main_hit_with_scope(&app, TaskDetailHitScope::Dashboard, |kind| {
        matches!(kind, MainContentHitKind::DashboardSubtaskBadge { .. })
    });
    assert_eq!(
        buffer_row_text(&buffer, badge.area.y, badge.area.x, badge.area.width),
        "3/3"
    );
    assert!(matches!(
        badge.kind,
        MainContentHitKind::DashboardSubtaskBadge { child_id: Some(id), .. } if id == parent_id
    ));
    let dashboard_tab = badge.tab_id;

    let details = app
        .dashboard_subtask_details(
            TaskCardSelection::Recent(parent_id),
            OffsetDateTime::now_utc(),
        )
        .expect("details");
    assert_eq!(details.completed, 2);
    assert_eq!(details.total, 3);
    let parent_row = &details.rows[2];
    assert_eq!(parent_row.task_id, parent_id);
    assert_eq!(parent_row.index, 3);
    assert_eq!(parent_row.title, "Parent · Parent task");
    assert_eq!(parent_row.status, "Pending delivery");
    assert!(parent_row.started && parent_row.available && !parent_row.completed);
    assert_eq!(parent_row.cost, "~$1.75");
    assert_eq!(parent_row.elapsed, "42s");

    subtask_details_open_from_badge(&mut app, 160, 34);
    assert_eq!(
        app.subtask_details.as_ref().unwrap().highlighted_child(),
        Some(parent_id)
    );
    let text = buffer_to_text(&render_to_buffer(&mut app, 160, 34));
    assert!(text.contains("Tasks · 2 of 3 complete"), "{text}");
    assert!(text.contains("Parent · Parent task"), "{text}");
    assert!(text.contains("Pending delivery"), "{text}");

    // Keyboard: Home goes to the first child, Down twice reaches the parent.
    for (key, id) in [
        (KeyCode::Home, first_id),
        (KeyCode::Down, second_id),
        (KeyCode::Down, parent_id),
    ] {
        app.subtask_details_key(KeyEvent::new(key, KeyModifiers::NONE));
        assert_eq!(
            app.subtask_details.as_ref().unwrap().highlighted_child(),
            Some(id)
        );
    }
    app.subtask_details_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert!(app.subtask_details.is_none());
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Task(tab)) if tab.task_id == parent_id
    ));

    // Mouse: clicking the parent row also opens the parent output.
    app.activate_tab_by_id(dashboard_tab);
    subtask_details_open_from_badge(&mut app, 160, 34);
    let _ = render_to_buffer(&mut app, 160, 34);
    let rendered = app
        .subtask_details
        .as_ref()
        .unwrap()
        .rendered
        .clone()
        .unwrap();
    let (start, _) = rendered.row_ranges[2];
    let y = rendered.body_area.y + (start - rendered.scroll) as u16;
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        rendered.body_area.x + 1,
        y,
    ));
    assert!(app.subtask_details.is_none());
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Task(tab)) if tab.task_id == parent_id
    ));

    // Completion counts the parent only once its status is Completed.
    let parent_run = app
        .recent_tasks
        .iter_mut()
        .find(|run| run.metadata.id == parent_id)
        .unwrap();
    parent_run.metadata.status = TaskStatus::Completed;
    let details = app
        .dashboard_subtask_details(
            TaskCardSelection::Recent(parent_id),
            OffsetDateTime::now_utc(),
        )
        .expect("details");
    assert_eq!(details.completed, 3);
    assert!(details.rows[2].completed);
}

#[test]
fn subtask_details_plan_badge_tracks_preparation_integration_and_verified() {
    use crate::artifacts::{GroupPhase, GroupResult, PlanGroup, PlanMember};

    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let (mut parent, mut first, mut second) = dashboard_subtask_group_tasks(
        &root,
        TaskStatus::Running,
        TaskStatus::Completed,
        TaskStatus::Completed,
    );
    let parent_id = parent.metadata.id;
    let first_id = first.metadata.id;
    let second_id = second.metadata.id;
    parent.metadata.kind = TaskKind::Workflow;
    parent.metadata.workflow_id = "plan_implement_review".into();
    let result = |id, generation| GroupResult {
        base_head: "base".into(),
        id,
        generation,
        predecessor: None,
        implementation: 1,
        tests: 2,
        review: None,
        git: None,
        digest: "digest".into(),
        empty: false,
    };
    let member = |outcome: &str| PlanMember {
        completion: None,
        retry_input: None,
        superseded_through: 0,
        inherited_digest: None,
        refreshed_digest: None,
        review_override: None,
        outcome: outcome.into(),
        generation: 1,
    };
    first.metadata.parent_subtask.as_mut().unwrap().workflow = Some(member("one"));
    second.metadata.parent_subtask.as_mut().unwrap().workflow = Some(member("two"));
    let mut parent_step = dashboard_priced_step(
        "plan",
        Some(HarnessKind::FakeCodex),
        "gpt-5.3-codex",
        StepUsageMetrics {
            tokens_read: 1_000_000,
            ..Default::default()
        },
    );
    parent_step.status = StepStatus::Running;
    parent_step.started_at = Some(OffsetDateTime::UNIX_EPOCH);
    parent.metadata.steps = vec![parent_step];
    parent.metadata.subtasks.as_mut().unwrap().workflow = Some(PlanGroup {
        sequence: 1,
        attempt: 1,
        question: Some("q".into()),
        markdown_digest: "m".into(),
        review_override: None,
        assessment_digest: "a".into(),
        outcomes: vec!["one".into(), "two".into()],
        generation: 1,
        prepared: 2,
        phase: GroupPhase::Preparing,
        pause: None,
        answer_order: None,
        serial_predecessors: Vec::new(),
        results: Vec::new(),
        superseded: Vec::new(),
        retry_input: None,
        integration: None,
        instructions: String::new(),
    });
    let parent = persist_dashboard_recent_task(&root, parent);
    let first = persist_dashboard_recent_task(&root, first);
    let second = persist_dashboard_recent_task(&root, second);
    app.recent_tasks = vec![first, parent, second];

    let badge_text = |app: &mut TuiApp| {
        app.dashboard_frame_cache.clear();
        let badge = subtask_details_badge_hit(app, 140, 32);
        let buffer = render_to_buffer(app, 140, 32);
        (
            buffer_row_text(&buffer, badge.area.y, badge.area.x, badge.area.width),
            badge,
        )
    };

    let (text, badge) = badge_text(&mut app);
    assert_eq!(text, "1/3 · Preparing");
    assert!(matches!(
        badge.kind,
        MainContentHitKind::DashboardSubtaskBadge { child_id: Some(id), .. } if id == first_id
    ));
    subtask_details_open_from_badge(&mut app, 140, 32);
    assert_eq!(
        app.subtask_details.as_ref().unwrap().highlighted_child(),
        Some(first_id)
    );
    app.subtask_details_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));

    let group = app.recent_tasks[1]
        .metadata
        .subtasks
        .as_mut()
        .unwrap()
        .workflow
        .as_mut()
        .unwrap();
    group.results = vec![result(first_id, 1), result(second_id, 1)];
    group.phase = GroupPhase::Integrating;

    let (text, badge) = badge_text(&mut app);
    let dashboard_tab = badge.tab_id;
    assert_eq!(text, "3/3 · Integrating");
    assert!(matches!(
        badge.kind,
        MainContentHitKind::DashboardSubtaskBadge { child_id: Some(id), .. } if id == parent_id
    ));
    let details = app
        .dashboard_subtask_details(
            TaskCardSelection::Recent(parent_id),
            OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(31),
        )
        .expect("details");
    assert_eq!(details.completed, 2);
    assert_eq!(details.total, 3);
    let parent_row = &details.rows[2];
    assert!(
        parent_row.title.starts_with("Parent · "),
        "{}",
        parent_row.title
    );
    assert!(
        parent_row.status.starts_with("Running · "),
        "{}",
        parent_row.status
    );
    assert!(parent_row.started && !parent_row.completed);
    assert_eq!(parent_row.cost, "~$1.75");
    assert_eq!(parent_row.elapsed, "31s");

    subtask_details_open_from_badge(&mut app, 140, 32);
    assert_eq!(
        app.subtask_details.as_ref().unwrap().highlighted_child(),
        Some(parent_id)
    );
    let text = render_to_text(&mut app, 160, 34);
    assert!(text.contains("Tasks · 2 of 3 complete"), "{text}");
    // The parent's saved Plan output opens from its row.
    app.subtask_details_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert!(app.subtask_details.is_none());
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Task(tab)) if tab.task_id == parent_id
    ));

    app.activate_tab_by_id(dashboard_tab);
    let parent_run = app
        .recent_tasks
        .iter_mut()
        .find(|run| run.metadata.id == parent_id)
        .unwrap();
    parent_run.metadata.status = TaskStatus::CompletedPendingDelivery;
    parent_run
        .metadata
        .subtasks
        .as_mut()
        .unwrap()
        .workflow
        .as_mut()
        .unwrap()
        .phase = GroupPhase::Verified;
    let (text, badge) = badge_text(&mut app);
    assert_eq!(text, "3/3");
    assert!(matches!(
        badge.kind,
        MainContentHitKind::DashboardSubtaskBadge { child_id: Some(id), .. } if id == parent_id
    ));
    subtask_details_open_from_badge(&mut app, 140, 32);
    assert_eq!(
        app.subtask_details.as_ref().unwrap().highlighted_child(),
        Some(parent_id)
    );
    app.subtask_details_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
    let details = app
        .dashboard_subtask_details(
            TaskCardSelection::Recent(parent_id),
            OffsetDateTime::now_utc(),
        )
        .expect("details");
    assert_eq!(details.completed, 2);
    assert_eq!(details.rows[2].status, "Pending delivery");
    assert!(!details.rows[2].completed);
}

#[test]
fn subtask_details_single_child_group_counts_parent_last() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let (mut parent, mut first, _second) = dashboard_subtask_group_tasks(
        &root,
        TaskStatus::Running,
        TaskStatus::Running,
        TaskStatus::Running,
    );
    let parent_id = parent.metadata.id;
    let first_id = first.metadata.id;
    parent
        .metadata
        .subtasks
        .as_mut()
        .unwrap()
        .children
        .truncate(1);
    first.metadata.parent_subtask.as_mut().unwrap().total = 1;
    app.recent_tasks = vec![first, parent];

    let badge = subtask_details_badge_hit(&mut app, 140, 32);
    let buffer = render_to_buffer(&mut app, 140, 32);
    assert_eq!(
        buffer_row_text(&buffer, badge.area.y, badge.area.x, badge.area.width),
        "1/2"
    );
    assert!(matches!(
        badge.kind,
        MainContentHitKind::DashboardSubtaskBadge { child_id: Some(id), .. } if id == first_id
    ));
    let details = app
        .dashboard_subtask_details(
            TaskCardSelection::Recent(parent_id),
            OffsetDateTime::now_utc(),
        )
        .expect("details");
    assert_eq!(details.total, 2);
    assert_eq!(details.completed, 0);
    assert_eq!(details.rows.len(), 2);
    assert_eq!(details.rows[1].task_id, parent_id);
    assert_eq!(details.rows[1].index, 2);
    assert_eq!(details.rows[1].title, "Parent · Parent task");

    for run in &mut app.recent_tasks {
        run.metadata.status = TaskStatus::Completed;
    }
    app.dashboard_frame_cache.clear();
    let badge = subtask_details_badge_hit(&mut app, 140, 32);
    let buffer = render_to_buffer(&mut app, 140, 32);
    assert_eq!(
        buffer_row_text(&buffer, badge.area.y, badge.area.x, badge.area.width),
        "2/2"
    );
    assert!(matches!(
        badge.kind,
        MainContentHitKind::DashboardSubtaskBadge { child_id: Some(id), .. } if id == parent_id
    ));
    let details = app
        .dashboard_subtask_details(
            TaskCardSelection::Recent(parent_id),
            OffsetDateTime::now_utc(),
        )
        .expect("details");
    assert_eq!(details.completed, 2);
    assert!(details.rows[1].completed);
    subtask_details_open_from_badge(&mut app, 140, 32);
    assert_eq!(
        app.subtask_details.as_ref().unwrap().highlighted_child(),
        Some(parent_id)
    );
    let text = render_to_text(&mut app, 140, 32);
    assert!(text.contains("Tasks · 2 of 2 complete"), "{text}");
}

#[test]
fn subtask_details_selected_status_matches_title_across_layouts_and_themes() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let (parent, first, second) = dashboard_subtask_group_tasks(
        &root,
        TaskStatus::Running,
        TaskStatus::Completed,
        TaskStatus::Running,
    );
    let parent_id = parent.metadata.id;
    let first_id = first.metadata.id;
    let second_id = second.metadata.id;
    app.recent_tasks = vec![first, parent, second];
    super::super::projections::project_fixture_tasks(&mut app);

    let titles = ["first child", "second child", "Parent task"];
    let row_ids = [first_id, second_id, parent_id];

    for palette in [
        ThemePalette::default_theme(),
        ThemePalette::dark(),
        ThemePalette::light(),
        ThemePalette::high_contrast(),
    ] {
        app.palette = palette;
        let details = app
            .dashboard_subtask_details(
                TaskCardSelection::Recent(parent_id),
                OffsetDateTime::now_utc(),
            )
            .expect("details");
        let status_colors: Vec<Color> = details
            .rows
            .iter()
            .map(|row| row.status_color.expect("status color"))
            .collect();
        let status_words: Vec<String> = details
            .rows
            .iter()
            .map(|row| {
                row.status
                    .split('·')
                    .next()
                    .expect("status word")
                    .trim()
                    .to_owned()
            })
            .collect();

        {
            let _guard = super::super::guarded_fs::forbid_io();
            reset_projection_load_counts();
            subtask_details_open_from_badge(&mut app, 160, 34);

            // Wide (160) and compact (44) layouts. Each state is rendered
            // twice so both the cold (first) and warm (cached) paints are
            // checked without any projection/disk loads on the UI thread.
            for (width, height) in [(160, 34), (44, 24)] {
                for (key, selected, restored) in [
                    (KeyCode::Home, 0usize, Some(1usize)),
                    (KeyCode::Down, 1usize, Some(0usize)),
                    (KeyCode::Down, 2usize, Some(1usize)),
                ] {
                    app.subtask_details_key(KeyEvent::new(key, KeyModifiers::NONE));
                    assert_eq!(
                        app.subtask_details.as_ref().unwrap().highlighted_child(),
                        Some(row_ids[selected]),
                        "selection at {width}x{height} row {selected}"
                    );
                    for _ in 0..2 {
                        let buffer = render_to_buffer(&mut app, width, height);
                        let rendered = app
                            .subtask_details
                            .as_ref()
                            .unwrap()
                            .rendered
                            .clone()
                            .expect("rendered layout");
                        let cell = |row: usize, needle: &str| {
                            subtask_details_row_cell(
                                &buffer,
                                rendered.body_area,
                                rendered.scroll,
                                rendered.viewport_height,
                                &rendered.row_ranges,
                                row,
                                needle,
                            )
                        };

                        let title_cell = cell(selected, titles[selected]);
                        let status_cell = cell(selected, &status_words[selected]);
                        assert_eq!(
                            status_cell.0, title_cell.0,
                            "selected status fg must match title fg at {width}x{height}"
                        );
                        assert_eq!(
                            status_cell.1, title_cell.1,
                            "selected status bg must match title bg at {width}x{height}"
                        );
                        assert_eq!(status_cell.0, palette.selection_fg);
                        assert_eq!(status_cell.1, palette.selection_bg);
                        assert!(title_cell.2.contains(Modifier::BOLD));
                        assert!(status_cell.2.contains(Modifier::BOLD));
                        assert_eq!(status_cell.2, title_cell.2);

                        if let Some(restored_row) = restored {
                            let restored_cell = cell(restored_row, &status_words[restored_row]);
                            assert_eq!(
                                restored_cell.0, status_colors[restored_row],
                                "deselected status color must be restored at {width}x{height}"
                            );
                            assert_eq!(restored_cell.1, Color::Reset);
                            assert!(!restored_cell.2.contains(Modifier::BOLD));
                        }
                    }
                }
            }

            app.subtask_details_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
            assert!(app.subtask_details.is_none());
            assert_eq!(projection_load_count(), 0);
            assert_eq!(dashboard_audit_load_count(), 0);
        }
    }
}
