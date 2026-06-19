use super::*;

fn drive_core_tab_key(
    app: &mut TuiApp,
    view: MainView,
    key: KeyEvent,
    app_tx: &mpsc::UnboundedSender<TuiMessage>,
) {
    let (log_tx, _) = mpsc::unbounded_channel();
    if app.active_core_view() != Some(view) {
        app.open_core_tab(view);
    }
    app.focus_pane = FocusPane::Main;
    app.handle_key(key, app_tx, &log_tx).unwrap();
}

#[test]
fn startup_opens_welcome_with_focused_composer() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();

    assert_eq!(app.active_tab, 0);
    assert_eq!(app.next_tab_id, 2);
    assert!(app.command_palette.is_none());
    assert_eq!(app.focus_pane, FocusPane::Composer);
    assert_eq!(app.composer.focus, ComposerFocus::Prompt);
    assert_eq!(app.selected_workflow, 0);
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Core(MainView::Dashboard))
    ));

    let buffer = render_to_buffer(&mut app, 100, 24);
    let text = buffer_to_text(&buffer);
    assert!(text.contains("Dashboard"));
    assert!(!text.contains("Architecture"));
    assert!(text.contains("Ask Forgra to work on this repository"));
    assert!(text.contains("Workflow: plan_implement_review"));
    assert!(!text.contains("[Workflow]"));
    assert!(!text.contains("[plan_implement_review]"));
    assert!(!text.contains("[Model:"));
    assert!(!text.contains("[Effort:"));
    assert!(!text.contains("Built-in workflows"));
    let composer = app.layout.composer.unwrap();
    let main_content = app.layout.main_content.unwrap();
    let side_panel = app.layout.side_panel.unwrap();
    assert_eq!(composer.x, main_content.x);
    assert_eq!(composer.width, main_content.width);
    assert!(composer.x > side_panel.x.saturating_add(side_panel.width));
    assert_eq!(composer.height, COMPOSER_WORKFLOW_HEIGHT);
    let splitter_x = app.layout.side_splitter_x.unwrap();
    for y in 0..side_panel.height {
        assert_eq!(buffer[(splitter_x, y)].symbol(), " ");
    }
}

#[test]
fn dashboard_renders_task_card_feed_without_old_sections() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();

    let text = render_to_text(&mut app, 130, 32);

    assert!(!text.contains("Architecture"));
    assert!(text.contains("Tasks"));
    assert!(text.contains("No workflow tasks yet"));
    assert!(!text.contains("Review / Apply"));
    assert!(!text.contains("Blocked"));
    assert!(!text.contains("Done"));
    assert!(!text.contains("Selected task"));
    assert!(!text.contains("Queue"));
    assert!(!text.contains("Launcher"));
    assert!(!text.contains("Selected workflow"));
    assert!(!text.contains("Git review"));
    assert!(!text.contains("Status"));
}

#[test]
fn dashboard_and_archived_tasks_fold_subtask_children_into_parent_card() {
    let AppFixture { workspace, mut app } = AppFixture::new();
    let root = workspace.root.clone();
    let (mut parent, mut first, mut second) = dashboard_subtask_group_tasks(
        &root,
        TaskStatus::Running,
        TaskStatus::Completed,
        TaskStatus::Running,
    );
    let parent_id = parent.metadata.id;
    let second_id = second.metadata.id;
    app.recent_tasks = vec![first.clone(), parent.clone(), second.clone()];

    let cards = app.dashboard_cards();
    assert_eq!(cards.len(), 1);
    assert_eq!(cards[0].selection, TaskCardSelection::Recent(parent_id));
    let text = render_to_text(&mut app, 140, 32);
    assert!(text.contains("Parent task"), "{text}");
    assert!(text.contains("2/2"), "{text}");
    assert!(text.contains("RUNNING"), "{text}");
    assert!(text.contains("current"), "{text}");
    assert!(!text.contains("done"), "{text}");

    let step = main_hit_with_scope(&app, TaskDetailHitScope::Dashboard, |kind| {
        matches!(
            kind,
            MainContentHitKind::DashboardStepOutput {
                selection: TaskCardSelection::Recent(id),
                step_index: 0,
            } if *id == parent_id
        )
    });
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        step.area.x,
        step.area.y,
    ));
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Task(tab)) if tab.task_id == second_id
    ));

    let old = OffsetDateTime::now_utc() - time::Duration::hours(24);
    parent.metadata.status = TaskStatus::Completed;
    first.metadata.status = TaskStatus::Completed;
    second.metadata.status = TaskStatus::Completed;
    second.metadata.steps[0].status = StepStatus::Completed;
    parent.metadata.updated_at = old;
    first.metadata.updated_at = old;
    second.metadata.updated_at = old;
    app.recent_tasks = vec![parent, first, second];
    let archived_cards = app.archived_task_cards();
    assert_eq!(archived_cards.len(), 1);
    assert_eq!(
        archived_cards[0].selection,
        TaskCardSelection::Recent(parent_id)
    );
    app.open_core_tab(MainView::ArchivedTasks);
    let archived_text = render_to_text(&mut app, 140, 32);
    assert!(archived_text.contains("Parent task"), "{archived_text}");
    assert!(archived_text.contains("2/2"), "{archived_text}");
}

#[test]
fn dashboard_folded_stale_subtask_parent_with_running_child_uses_child_for_active_card() {
    let AppFixture { workspace, mut app } = AppFixture::new();
    let root = workspace.root.clone();
    app.side_panel_visible = false;
    let (mut parent, mut first, mut second) = dashboard_subtask_group_tasks(
        &root,
        TaskStatus::Completed,
        TaskStatus::Completed,
        TaskStatus::Running,
    );
    let parent_id = parent.metadata.id;
    let second_id = second.metadata.id;
    let old = OffsetDateTime::now_utc() - time::Duration::hours(24);
    parent.metadata.created_at = old;
    parent.metadata.updated_at = old;
    first.metadata.created_at = old;
    first.metadata.updated_at = old;
    second.metadata.updated_at = OffsetDateTime::now_utc();
    let task_key = insert_scheduler_task(
        &mut app,
        &second,
        super::scheduler::ActiveTaskPhase::Running,
    );
    app.recent_tasks = vec![parent, first, second];

    let cards = app.dashboard_cards();
    assert_eq!(cards.len(), 1);
    assert_eq!(cards[0].selection, TaskCardSelection::Recent(parent_id));
    assert!(
        !cards
            .iter()
            .any(|card| matches!(card.selection, TaskCardSelection::Active(_)))
    );

    let buffer = render_to_buffer(&mut app, 180, 36);
    let text = buffer_to_text(&buffer);
    let active_heading = text_position(&buffer, "Active").expect("active heading");
    let parent_card = main_hit_with_scope(&app, TaskDetailHitScope::Dashboard, |kind| {
        matches!(
            kind,
            MainContentHitKind::DashboardCard(TaskCardSelection::Recent(id)) if *id == parent_id
        )
    });

    assert!(active_heading.1 < parent_card.area.y);
    assert!(text.contains("Parent task"), "{text}");
    assert!(text.contains("RUNNING"), "{text}");
    assert!(text.contains(&short_task_id(second_id)), "{text}");
    assert!(!app.layout.main_content_hits.iter().any(|hit| matches!(
        hit.kind,
        MainContentHitKind::DashboardCard(TaskCardSelection::Active(key)) if key == task_key
    )));
}

#[test]
fn dashboard_and_archived_subtask_group_cards_sum_child_costs() {
    let AppFixture { workspace, mut app } = AppFixture::new();
    let root = workspace.root.clone();
    let (mut parent, mut first, mut second) = dashboard_subtask_group_tasks(
        &root,
        TaskStatus::Completed,
        TaskStatus::Completed,
        TaskStatus::Completed,
    );
    let parent_id = parent.metadata.id;
    let second_id = second.metadata.id;
    first.metadata.steps = vec![dashboard_priced_step(
        "done",
        Some(HarnessKind::FakeCodex),
        "gpt-5.3-codex",
        StepUsageMetrics {
            tokens_read: 1_000_000,
            ..StepUsageMetrics::default()
        },
    )];
    second.metadata.steps = vec![dashboard_priced_step(
        "current",
        Some(HarnessKind::FakeCodex),
        "gpt-5.3-codex",
        StepUsageMetrics {
            tokens_read: 2_000_000,
            ..StepUsageMetrics::default()
        },
    )];
    app.recent_tasks = vec![first.clone(), parent.clone(), second.clone()];

    let cards = app.dashboard_cards();

    assert_eq!(cards.len(), 1);
    assert_eq!(cards[0].selection, TaskCardSelection::Recent(parent_id));
    let text = render_to_text(&mut app, 160, 32);
    assert!(
        text.contains(&format!("{}  0s  $5.25", short_task_id(second_id))),
        "{text}"
    );
    assert!(
        !text.contains(&format!("{}  0s  $3.50", short_task_id(second_id))),
        "{text}"
    );

    let old = OffsetDateTime::now_utc() - time::Duration::hours(24);
    parent.metadata.updated_at = old;
    first.metadata.updated_at = old;
    second.metadata.updated_at = old;
    app.recent_tasks = vec![parent, first, second];

    let archived_cards = app.archived_task_cards();

    assert_eq!(archived_cards.len(), 1);
    app.open_core_tab(MainView::ArchivedTasks);
    let archived_text = render_to_text(&mut app, 160, 32);
    assert!(
        archived_text.contains(&format!("{}  0s  $5.25", short_task_id(second_id))),
        "{archived_text}"
    );
}

#[test]
fn parent_task_detail_lists_ordered_subtasks_and_parent_card_opens_parent() {
    let AppFixture { workspace, mut app } = AppFixture::new();
    let root = workspace.root.clone();
    let (parent, first, second) = dashboard_subtask_group_tasks(
        &root,
        TaskStatus::Running,
        TaskStatus::Completed,
        TaskStatus::WaitingForUser,
    );
    let parent_id = parent.metadata.id;
    let first_id = first.metadata.id;
    let second_id = second.metadata.id;
    app.recent_tasks = vec![parent, first, second];
    app.selected_task_card = Some(TaskCardSelection::Recent(parent_id));

    app.open_selected_dashboard_task();
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Task(tab)) if tab.task_id == parent_id
    ));
    let text = render_to_text(&mut app, 140, 36);

    assert!(text.contains("Subtasks"), "{text}");
    assert!(text.contains("1. completed  first child"), "{text}");
    assert!(text.contains(&short_task_id(first_id)), "{text}");
    assert!(text.contains("2. waiting-for-user  second child"), "{text}");
    assert!(text.contains(&short_task_id(second_id)), "{text}");
}

#[test]
fn dashboard_parent_card_keyboard_abort_targets_current_active_child() {
    let AppFixture { workspace, mut app } = AppFixture::new();
    let root = workspace.root.clone();
    let (parent, first, second) = dashboard_subtask_group_tasks(
        &root,
        TaskStatus::Running,
        TaskStatus::Completed,
        TaskStatus::Running,
    );
    let parent_id = parent.metadata.id;
    let second_id = second.metadata.id;
    let second_task_dir = second.task_dir.clone();
    app.recent_tasks = vec![parent, first, second];

    let (task_key, _) = seed_active_task_tab(&mut app, "second child");
    let active = app.active_tasks.get_mut(&task_key).unwrap();
    active.task_id = Some(second_id);
    active.task_dir = Some(second_task_dir);
    app.selected_task_card = Some(TaskCardSelection::Recent(parent_id));

    app.confirm_abort_selected_dashboard_task();

    assert!(matches!(
        app.confirmation.as_ref().map(|(_, action)| action),
        Some(ConfirmAction::AbortTask {
            task_key: key,
            suppress_step_failure_dialog_on_finish: true,
        }) if *key == task_key
    ));
    assert!(app.error_message.is_none());
}

#[test]
fn dashboard_hides_old_terminal_recent_tasks_before_card_cap() {
    let AppFixture { workspace, mut app } = AppFixture::new();
    let root = workspace.root.clone();
    let old = OffsetDateTime::now_utc() - time::Duration::hours(13);
    let recent = OffsetDateTime::now_utc() - time::Duration::minutes(30);
    app.recent_tasks = (0..25)
        .map(|index| {
            let mut run = dashboard_recent_task(
                &root,
                &format!("old-completed-{index}"),
                TaskStatus::Completed,
            );
            run.metadata.updated_at = old;
            run
        })
        .chain(std::iter::once({
            let mut run = dashboard_recent_task(&root, "fresh-completed", TaskStatus::Completed);
            run.metadata.updated_at = recent;
            run
        }))
        .collect();

    let text = render_to_text(&mut app, 180, 32);

    assert!(text.contains("Fresh-completed"));
    assert!(!text.contains("Old-completed"));
}

#[test]
fn dashboard_cards_sort_within_groups_by_first_step_started_at() {
    let AppFixture { workspace, mut app } = AppFixture::new();
    let root = workspace.root.clone();
    app.side_panel_visible = false;
    app.dashboard_max_age_hours = 0;
    app.dashboard_max_age_hours_config = Some(0);
    let now = OffsetDateTime::now_utc();
    let created_at = now - time::Duration::hours(6);

    let mut running = dashboard_recent_task(&root, "running older start", TaskStatus::Running);
    set_dashboard_card_sort_times(
        &mut running,
        Some(now - time::Duration::hours(3)),
        created_at,
        now,
    );
    let running_id = running.metadata.id;

    let mut failed = dashboard_recent_task(&root, "failed newer start", TaskStatus::Failed);
    set_dashboard_card_sort_times(
        &mut failed,
        Some(now - time::Duration::hours(1)),
        created_at,
        now - time::Duration::hours(4),
    );
    let failed_id = failed.metadata.id;

    let mut completed =
        dashboard_recent_task(&root, "completed older done start", TaskStatus::Completed);
    set_dashboard_card_sort_times(
        &mut completed,
        Some(now - time::Duration::hours(4)),
        created_at,
        now,
    );
    let completed_id = completed.metadata.id;

    let mut applied =
        dashboard_recent_task(&root, "applied newer done start", TaskStatus::Completed);
    set_dashboard_card_sort_times(
        &mut applied,
        Some(now - time::Duration::hours(2)),
        created_at,
        now - time::Duration::hours(5),
    );
    let applied_id = applied.metadata.id;

    app.recent_tasks = vec![running, completed, failed, applied];
    render_to_text(&mut app, 220, 34);

    assert_eq!(
        dashboard_card_ids_in_visual_order(&app, TaskDetailHitScope::Dashboard),
        vec![failed_id, running_id, applied_id, completed_id]
    );
}

#[test]
fn dashboard_cards_fall_back_to_created_at_when_first_step_has_no_started_at() {
    let AppFixture { workspace, mut app } = AppFixture::new();
    let root = workspace.root.clone();
    app.side_panel_visible = false;
    app.dashboard_max_age_hours = 0;
    app.dashboard_max_age_hours_config = Some(0);
    let now = OffsetDateTime::now_utc();

    let mut older_created = dashboard_recent_task(&root, "older created", TaskStatus::Running);
    set_dashboard_card_sort_times(
        &mut older_created,
        None,
        now - time::Duration::hours(3),
        now,
    );
    let older_id = older_created.metadata.id;

    let mut newer_created = dashboard_recent_task(&root, "newer created", TaskStatus::Failed);
    set_dashboard_card_sort_times(
        &mut newer_created,
        None,
        now - time::Duration::hours(1),
        now - time::Duration::hours(4),
    );
    let newer_id = newer_created.metadata.id;

    app.recent_tasks = vec![older_created, newer_created];
    render_to_text(&mut app, 180, 30);

    assert_eq!(
        dashboard_card_ids_in_visual_order(&app, TaskDetailHitScope::Dashboard),
        vec![newer_id, older_id]
    );
}

#[test]
fn dashboard_queued_section_is_hidden_until_queued_cards_exist() {
    let AppFixture {
        workspace,
        app: mut unfinished,
    } = AppFixture::new();
    let root = workspace.root.clone();
    unfinished.side_panel_visible = false;
    unfinished.recent_tasks = vec![dashboard_recent_task(
        &root,
        "plain running",
        TaskStatus::Running,
    )];

    let text = render_to_text(&mut unfinished, 160, 30);
    assert!(!text.contains("Queued"));
    assert!(text.contains("Active"));

    let mut persisted = test_app(root.clone());
    persisted.side_panel_visible = false;
    persisted.recent_tasks = vec![dashboard_recent_task(
        &root,
        "waiting dependency",
        TaskStatus::WaitingForDependencies,
    )];

    let text = render_to_text(&mut persisted, 160, 30);
    assert!(text.contains("Queued"));
    assert!(!text.contains("Active"));

    let mut fallback = test_app(root.clone());
    fallback.side_panel_visible = false;
    let task_key = fallback.allocate_task_key();
    fallback.active_tasks.insert(
        task_key,
        ActiveTask::queued(
            uuid::Uuid::new_v4(),
            root.join("metadata-pending-run"),
            "metadata pending".to_owned(),
            None,
            None,
            HarnessTerminalSize::default(),
            true,
        ),
    );

    let text = render_to_text(&mut fallback, 160, 30);
    assert!(text.contains("Queued"));
    assert!(text.contains("metadata pending"));
}

#[test]
fn dashboard_runner_queued_active_task_appears_under_queued() {
    let AppFixture { workspace, mut app } = AppFixture::new();
    let root = workspace.root.clone();
    app.side_panel_visible = false;
    let stale_running = dashboard_recent_task(&root, "runner slot wait", TaskStatus::Running);
    app.recent_tasks = vec![stale_running.clone()];
    let task_key = insert_scheduler_task(
        &mut app,
        &stale_running,
        super::scheduler::ActiveTaskPhase::Queued,
    );

    let buffer = render_to_buffer(&mut app, 180, 34);
    let text = buffer_to_text(&buffer);
    let queued_heading = text_position(&buffer, "Queued").expect("queued heading");
    let card = main_hit_with_scope(&app, TaskDetailHitScope::Dashboard, |kind| {
        matches!(
            kind,
            MainContentHitKind::DashboardCard(TaskCardSelection::Active(key)) if *key == task_key
        )
    });

    assert!(queued_heading.1 < card.area.y);
    assert!(!text.contains("Active"));
}

#[test]
fn dashboard_active_heading_sticks_after_scrolling_past_natural_heading() {
    let AppFixture { workspace, mut app } = AppFixture::new();
    let root = workspace.root.clone();
    app.side_panel_visible = false;
    let queued = dashboard_recent_task(&root, "queued sticky", TaskStatus::Queued);
    let active = dashboard_recent_task(&root, "active sticky", TaskStatus::Running);
    let active_id = active.metadata.id;
    app.recent_tasks = vec![queued, active];

    render_to_buffer(&mut app, 180, 36);
    let cards = app.dashboard_cards();
    let active_index = cards
        .iter()
        .position(|card| card.selection == TaskCardSelection::Recent(active_id))
        .expect("active card index");
    let active_row = app.dashboard_card_rows[active_index];
    app.selected_task_card = Some(TaskCardSelection::Recent(active_id));
    app.dashboard_scroll = active_row;

    let buffer = render_to_buffer(&mut app, 180, 24);
    let text = buffer_to_text(&buffer);
    let active_heading = text_position(&buffer, "Active").expect("sticky active heading");
    let active_card = main_hit_with_scope(&app, TaskDetailHitScope::Dashboard, |kind| {
        matches!(
            kind,
            MainContentHitKind::DashboardCard(TaskCardSelection::Recent(id)) if *id == active_id
        )
    });

    assert!(active_heading.1 < active_card.area.y);
    assert!(text.contains("Active sticky"), "{text}");
}

#[test]
fn dashboard_serial_blocked_active_task_appears_under_queued() {
    let AppFixture { workspace, mut app } = AppFixture::new();
    let root = workspace.root.clone();
    app.side_panel_visible = false;
    let running = dashboard_recent_task(&root, "already running", TaskStatus::Running);
    let mut serial = dashboard_recent_task(&root, "serial wait", TaskStatus::Running);
    serial.metadata.serial = true;
    app.recent_tasks = vec![running.clone(), serial.clone()];
    let running_key = insert_scheduler_task(
        &mut app,
        &running,
        super::scheduler::ActiveTaskPhase::Running,
    );
    let serial_key =
        insert_scheduler_task(&mut app, &serial, super::scheduler::ActiveTaskPhase::Queued);

    let buffer = render_to_buffer(&mut app, 180, 42);
    let queued_heading = text_position(&buffer, "Queued").expect("queued heading");
    let active_heading = text_position(&buffer, "Active").expect("active heading");
    let serial_card = main_hit_with_scope(&app, TaskDetailHitScope::Dashboard, |kind| {
        matches!(
            kind,
            MainContentHitKind::DashboardCard(TaskCardSelection::Active(key)) if *key == serial_key
        )
    });
    let running_card = main_hit_with_scope(&app, TaskDetailHitScope::Dashboard, |kind| {
        matches!(
            kind,
            MainContentHitKind::DashboardCard(TaskCardSelection::Active(key)) if *key == running_key
        )
    });

    assert!(queued_heading.1 < serial_card.area.y);
    assert!(serial_card.area.y < active_heading.1);
    assert!(active_heading.1 < running_card.area.y);
}

#[test]
fn dashboard_dependency_waiting_task_appears_under_queued() {
    let AppFixture { workspace, mut app } = AppFixture::new();
    let root = workspace.root.clone();
    app.side_panel_visible = false;
    let waiting =
        dashboard_recent_task(&root, "dependency wait", TaskStatus::WaitingForDependencies);
    let waiting_id = waiting.metadata.id;
    app.recent_tasks = vec![waiting];

    let buffer = render_to_buffer(&mut app, 180, 34);
    let text = buffer_to_text(&buffer);
    let queued_heading = text_position(&buffer, "Queued").expect("queued heading");
    let card = main_hit_with_scope(&app, TaskDetailHitScope::Dashboard, |kind| {
        matches!(
            kind,
            MainContentHitKind::DashboardCard(TaskCardSelection::Recent(id)) if *id == waiting_id
        )
    });

    assert!(queued_heading.1 < card.area.y);
    assert!(!text.contains("Active"));
}

#[test]
fn dashboard_queued_cards_render_fifo_above_active_and_done() {
    let AppFixture { workspace, mut app } = AppFixture::new();
    let root = workspace.root.clone();
    app.side_panel_visible = false;
    app.dashboard_max_age_hours = 0;
    app.dashboard_max_age_hours_config = Some(0);
    let now = OffsetDateTime::now_utc();

    let mut older_queued = dashboard_recent_task(&root, "oldest queued", TaskStatus::Queued);
    set_dashboard_card_sort_times(
        &mut older_queued,
        Some(now - time::Duration::hours(2)),
        now - time::Duration::hours(3),
        now - time::Duration::hours(1),
    );
    let older_queued_id = older_queued.metadata.id;

    let mut newer_queued = dashboard_recent_task(&root, "newer queued", TaskStatus::Queued);
    set_dashboard_card_sort_times(
        &mut newer_queued,
        Some(now),
        now - time::Duration::hours(1),
        now,
    );
    let newer_queued_id = newer_queued.metadata.id;

    let mut running = dashboard_recent_task(&root, "running work", TaskStatus::Running);
    set_dashboard_card_sort_times(
        &mut running,
        Some(now + time::Duration::minutes(1)),
        now - time::Duration::hours(4),
        now,
    );
    let running_id = running.metadata.id;

    let mut applied = dashboard_recent_task(&root, "applied work", TaskStatus::Completed);
    set_dashboard_card_sort_times(
        &mut applied,
        Some(now + time::Duration::minutes(2)),
        now - time::Duration::hours(5),
        now,
    );
    let applied_id = applied.metadata.id;

    app.recent_tasks = vec![newer_queued, running, applied, older_queued];

    let buffer = render_to_buffer(&mut app, 240, 60);
    let queued_heading = text_position(&buffer, "Queued").expect("queued heading");
    let active_heading = text_position(&buffer, "Active").expect("active heading");
    let done_heading = text_position(&buffer, "Done").expect("done heading");
    let older_card = main_hit_with_scope(
        &app,
        TaskDetailHitScope::Dashboard,
        |kind| matches!(kind, MainContentHitKind::DashboardCard(TaskCardSelection::Recent(id)) if *id == older_queued_id),
    );
    let running_card = main_hit_with_scope(
        &app,
        TaskDetailHitScope::Dashboard,
        |kind| matches!(kind, MainContentHitKind::DashboardCard(TaskCardSelection::Recent(id)) if *id == running_id),
    );
    let applied_card = main_hit_with_scope(
        &app,
        TaskDetailHitScope::Dashboard,
        |kind| matches!(kind, MainContentHitKind::DashboardCard(TaskCardSelection::Recent(id)) if *id == applied_id),
    );

    assert_eq!(
        dashboard_card_ids_in_visual_order(&app, TaskDetailHitScope::Dashboard),
        vec![older_queued_id, newer_queued_id, running_id, applied_id]
    );
    assert!(queued_heading.1 < older_card.area.y);
    assert!(older_card.area.y < active_heading.1);
    assert!(active_heading.1 < running_card.area.y);
    assert!(running_card.area.y < done_heading.1);
    assert!(done_heading.1 < applied_card.area.y);
}

#[test]
fn dashboard_active_heading_is_shown_without_queued_cards() {
    let AppFixture { workspace, mut app } = AppFixture::new();
    let root = workspace.root.clone();
    app.side_panel_visible = false;
    let running = dashboard_recent_task(&root, "running work", TaskStatus::Running);
    let applied = dashboard_recent_task(&root, "applied work", TaskStatus::Completed);
    app.recent_tasks = vec![running, applied];

    let text = render_to_text(&mut app, 180, 34);
    assert!(!text.contains("Queued"));
    assert!(text.contains("Active"));
    assert!(text.contains("Done"));
}

#[test]
fn dashboard_keeps_old_active_and_non_terminal_recent_tasks() {
    let AppFixture { workspace, mut app } = AppFixture::new();
    let root = workspace.root.clone();
    let old = OffsetDateTime::now_utc() - time::Duration::hours(24);
    let visible_statuses = [
        TaskStatus::Running,
        TaskStatus::WaitingForUser,
        TaskStatus::Blocked,
        TaskStatus::Queued,
    ];
    app.recent_tasks = visible_statuses
        .iter()
        .map(|status| {
            let mut run = dashboard_recent_task(
                &root,
                &format!("old-{}", task_status_label(*status)),
                *status,
            );
            run.metadata.updated_at = old;
            run
        })
        .collect();
    let mut active_task = dashboard_recent_task(&root, "old-active", TaskStatus::Completed);
    active_task.metadata.updated_at = old - time::Duration::hours(24);
    let active_task_id = active_task.metadata.id;
    let active_task_dir = active_task.task_dir.clone();
    app.recent_tasks.push(active_task);
    let task_key = app.allocate_task_key();
    app.active_tasks.insert(
        task_key,
        ActiveTask::queued(
            active_task_id,
            active_task_dir,
            "old-active".to_owned(),
            None,
            None,
            HarnessTerminalSize::default(),
            true,
        ),
    );

    let text = render_to_text(&mut app, 180, 36);

    assert!(text.contains("Old-running"));
    assert!(text.contains("Old-waiting-for-user"));
    assert!(text.contains("Old-blocked"));
    assert!(text.contains("Old-queued"));
    assert!(!text.contains("Old-completed"));
    assert!(text.contains("Old-active"));
}

#[test]
fn dashboard_age_filter_can_be_disabled() {
    let AppFixture { workspace, mut app } = AppFixture::new();
    let root = workspace.root.clone();
    app.dashboard_max_age_hours = 0;
    app.dashboard_max_age_hours_config = Some(0);
    let mut run = dashboard_recent_task(&root, "ancient-completed", TaskStatus::Completed);
    run.metadata.updated_at = OffsetDateTime::UNIX_EPOCH;
    app.recent_tasks = vec![run];

    let text = render_to_text(&mut app, 120, 24);

    assert!(text.contains("Ancient-completed"));
}

#[test]
fn dashboard_empty_state_distinguishes_filtered_history() {
    let AppFixture { workspace, mut app } = AppFixture::new();
    let root = workspace.root.clone();
    let mut run = dashboard_recent_task(&root, "old-completed", TaskStatus::Completed);
    run.metadata.updated_at = OffsetDateTime::now_utc() - time::Duration::hours(13);
    app.recent_tasks = vec![run];

    let text = render_to_text(&mut app, 120, 24);

    assert!(text.contains("No dashboard tasks in the last 1h"));
    assert!(!text.contains("No workflow tasks yet"));
}

#[test]
fn archived_tasks_show_old_completed_delivery_complete_tasks_only() {
    let AppFixture { workspace, mut app } = AppFixture::new();
    let root = workspace.root.clone();
    let old = OffsetDateTime::now_utc() - time::Duration::hours(13);
    let recent = OffsetDateTime::now_utc() - time::Duration::minutes(30);
    let mut archived = dashboard_recent_task(&root, "archived-completed", TaskStatus::Completed);
    archived.metadata.updated_at = old;
    let archived_id = archived.metadata.id;
    let mut fresh = dashboard_recent_task(&root, "fresh-completed", TaskStatus::Completed);
    fresh.metadata.updated_at = recent;
    let mut visible_running = dashboard_recent_task(&root, "old-running", TaskStatus::Running);
    visible_running.metadata.updated_at = old;
    let mut failed = dashboard_recent_task(&root, "old-failed", TaskStatus::Failed);
    failed.metadata.updated_at = old;
    let mut stopped = dashboard_recent_task(&root, "old-stopped", TaskStatus::Stopped);
    stopped.metadata.updated_at = old;
    app.recent_tasks = vec![archived, fresh, visible_running, failed, stopped];
    app.open_core_tab(MainView::ArchivedTasks);

    let text = render_to_text(&mut app, 160, 30);
    let archived_card = main_hit_with_scope(&app, TaskDetailHitScope::ArchivedTasks, |kind| {
        matches!(
            kind,
            MainContentHitKind::DashboardCard(TaskCardSelection::Recent(id))
                if *id == archived_id
        )
    });

    assert!(text.contains("Archived-completed"));
    assert!(!text.contains("Fresh-completed"));
    assert!(!text.contains("Old-running"));
    assert!(!text.contains("Old-failed"));
    assert!(!text.contains("Old-stopped"));
    assert!(archived_card.area.width > 0);
}

#[test]
fn archived_tasks_empty_when_dashboard_age_filter_is_disabled() {
    let AppFixture { workspace, mut app } = AppFixture::new();
    let root = workspace.root.clone();
    app.dashboard_max_age_hours = 0;
    app.dashboard_max_age_hours_config = Some(0);
    let mut run = dashboard_recent_task(&root, "ancient-completed", TaskStatus::Completed);
    run.metadata.updated_at = OffsetDateTime::UNIX_EPOCH;
    app.recent_tasks = vec![run];
    app.open_core_tab(MainView::ArchivedTasks);

    let text = render_to_text(&mut app, 120, 24);

    assert!(text.contains("No archived tasks"));
    assert!(!text.contains("Ancient-completed"));
    assert!(!app.layout.main_content_hits.iter().any(|hit| {
        hit.scope == TaskDetailHitScope::ArchivedTasks
            && matches!(hit.kind, MainContentHitKind::DashboardCard(_))
    }));
}

#[test]
fn archived_tasks_require_completed_delivery_complete_tasks() {
    let AppFixture { workspace, mut app } = AppFixture::new();
    let root = workspace.root.clone();
    let old = OffsetDateTime::now_utc() - time::Duration::hours(24);

    let mut read_only = dashboard_recent_task(&root, "old read only", TaskStatus::Completed);
    read_only.metadata.updated_at = old;
    let read_only_id = read_only.metadata.id;

    let mut apply_ready = dashboard_recent_task(&root, "old apply ready", TaskStatus::Completed);
    apply_ready.metadata.updated_at = old;
    let apply_ready_id = apply_ready.metadata.id;
    write_dashboard_final_patch(&apply_ready);

    let mut committed = dashboard_recent_task(&root, "old committed patch", TaskStatus::Completed);
    write_dashboard_final_patch(&committed);
    mark_recent_task_committed(&mut committed);
    committed.metadata.updated_at = old;
    let committed_id = committed.metadata.id;

    let mut pull_request =
        dashboard_recent_task(&root, "old pull request patch", TaskStatus::Completed);
    write_dashboard_final_patch(&pull_request);
    mark_recent_task_committed(&mut pull_request);
    mark_recent_task_pull_request(&mut pull_request);
    pull_request.metadata.updated_at = old;
    let pull_request_id = pull_request.metadata.id;

    let no_patch_mutating =
        completed_mutating_recent_task_without_final_patch(&root, "old no patch mutating", old);
    let no_patch_mutating_id = no_patch_mutating.metadata.id;

    let mut failed = dashboard_recent_task(&root, "old failed", TaskStatus::Failed);
    failed.metadata.updated_at = old;
    let failed_id = failed.metadata.id;

    let mut stopped = dashboard_recent_task(&root, "old stopped", TaskStatus::Stopped);
    stopped.metadata.updated_at = old;
    let stopped_id = stopped.metadata.id;

    app.recent_tasks = vec![
        read_only,
        apply_ready,
        committed,
        pull_request,
        no_patch_mutating,
        failed,
        stopped,
    ];

    let dashboard_ids = dashboard_card_recent_ids(&app.dashboard_cards());
    let archived_ids = dashboard_card_recent_ids(&app.archived_task_cards());

    assert!(archived_ids.contains(&read_only_id));
    assert!(archived_ids.contains(&committed_id));
    assert!(archived_ids.contains(&pull_request_id));
    assert!(archived_ids.contains(&no_patch_mutating_id));
    assert!(!archived_ids.contains(&apply_ready_id));
    assert!(!archived_ids.contains(&failed_id));
    assert!(!archived_ids.contains(&stopped_id));

    assert!(dashboard_ids.contains(&apply_ready_id));
    assert!(dashboard_ids.contains(&failed_id));
    assert!(dashboard_ids.contains(&stopped_id));
    assert!(!dashboard_ids.contains(&read_only_id));
    assert!(!dashboard_ids.contains(&committed_id));
    assert!(!dashboard_ids.contains(&pull_request_id));
    assert!(!dashboard_ids.contains(&no_patch_mutating_id));
}

#[test]
fn archived_tasks_age_by_metadata_updated_at_only() {
    let AppFixture { workspace, mut app } = AppFixture::new();
    let root = workspace.root.clone();
    let now = OffsetDateTime::now_utc();
    let old = now - time::Duration::hours(24);
    let recent = now - time::Duration::minutes(30);

    let mut run = dashboard_recent_task(&root, "recently updated old work", TaskStatus::Completed);
    run.metadata.created_at = old;
    run.metadata.updated_at = recent;
    run.metadata.steps[0].started_at = Some(old);
    run.metadata.steps[0].completed_at = Some(old);
    write_dashboard_final_patch(&run);
    mark_recent_task_committed(&mut run);
    run.metadata.git_commit.as_mut().unwrap().committed_at = old;
    let task_id = run.metadata.id;
    app.recent_tasks = vec![run];

    assert!(dashboard_card_recent_ids(&app.dashboard_cards()).contains(&task_id));
    assert!(!dashboard_card_recent_ids(&app.archived_task_cards()).contains(&task_id));
}

#[test]
fn archived_tasks_have_no_dashboard_card_cap_and_sort_newest_first() {
    let AppFixture { workspace, mut app } = AppFixture::new();
    let root = workspace.root.clone();
    let base = OffsetDateTime::now_utc() - time::Duration::hours(36);
    let mut newest_id = None;
    app.recent_tasks = (0..26)
        .map(|index| {
            let mut run = dashboard_recent_task(
                &root,
                &format!("archived-task-{index:02}"),
                TaskStatus::Completed,
            );
            set_dashboard_card_sort_times(
                &mut run,
                Some(base + time::Duration::minutes(index)),
                base - time::Duration::hours(1),
                base + time::Duration::minutes(25 - index),
            );
            if index == 25 {
                newest_id = Some(run.metadata.id);
            }
            run
        })
        .collect();
    app.open_core_tab(MainView::ArchivedTasks);

    let all_cards = app.archived_task_cards();
    assert_eq!(all_cards.len(), 26);
    assert!(matches!(
        all_cards.first().map(|card| card.selection),
        Some(TaskCardSelection::Recent(id)) if Some(id) == newest_id
    ));

    render_to_text(&mut app, 220, 80);
    let mut cards = app
        .layout
        .main_content_hits
        .iter()
        .filter(|hit| {
            hit.scope == TaskDetailHitScope::ArchivedTasks
                && matches!(hit.kind, MainContentHitKind::DashboardCard(_))
        })
        .cloned()
        .collect::<Vec<_>>();
    cards.sort_by_key(|hit| (hit.area.y, hit.area.x));

    assert!(matches!(
        cards.first().map(|hit| hit.kind),
        Some(MainContentHitKind::DashboardCard(TaskCardSelection::Recent(id)))
            if Some(id) == newest_id
    ));
}

#[test]
fn archived_tasks_omit_dashboard_section_grouping() {
    let AppFixture { workspace, mut app } = AppFixture::new();
    let root = workspace.root.clone();
    let old = OffsetDateTime::now_utc() - time::Duration::hours(24);
    let mut apply_ready =
        dashboard_recent_task(&root, "archived apply ready", TaskStatus::Completed);
    apply_ready.metadata.updated_at = old;
    let apply_ready_id = apply_ready.metadata.id;
    write_dashboard_final_patch(&apply_ready);
    let mut patchless = dashboard_recent_task(&root, "archived patchless", TaskStatus::Completed);
    patchless.metadata.updated_at = old + time::Duration::minutes(1);
    let mut committed = dashboard_recent_task(&root, "archived committed", TaskStatus::Completed);
    write_dashboard_final_patch(&committed);
    mark_recent_task_committed(&mut committed);
    committed.metadata.updated_at = old + time::Duration::minutes(2);
    app.recent_tasks = vec![apply_ready, patchless, committed];
    app.open_core_tab(MainView::ArchivedTasks);

    let text = render_to_text(&mut app, 180, 34);

    assert!(!text.contains("Archived apply ready"));
    assert!(text.contains("Archived patchless"));
    assert!(text.contains("Archived committed"));
    assert!(dashboard_card_recent_ids(&app.dashboard_cards()).contains(&apply_ready_id));
    assert!(!text.contains("Queued"));
    assert!(!text.contains("Active"));
    assert!(!text.contains("Done"));
}

#[test]
fn archived_tasks_navigation_keeps_dashboard_selection_separate() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx,
        log_tx: _,
    } = ChannelAppFixture::new();
    let root = workspace.root.clone();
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
fn archived_tasks_l_shortcut_does_not_open_label_editor_for_card() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx,
        log_tx: _,
    } = ChannelAppFixture::new();
    let root = workspace.root.clone();
    app.icon_mode = IconMode::Ascii;
    let mut archived = dashboard_recent_task(&root, "archived-card", TaskStatus::Completed);
    archived.metadata.updated_at = OffsetDateTime::now_utc() - time::Duration::hours(24);
    archived.metadata.labels = vec!["review".to_owned()];
    let archived_id = archived.metadata.id;
    app.recent_tasks = vec![archived];
    app.open_core_tab(MainView::ArchivedTasks);

    let buffer = render_to_buffer(&mut app, 140, 30);
    let text = buffer_to_text(&buffer);
    let action_hit_texts = app
        .layout
        .main_content_hits
        .iter()
        .filter_map(|hit| match hit.kind {
            MainContentHitKind::DashboardAction {
                selection: TaskCardSelection::Recent(id),
                ..
            } if id == archived_id && hit.scope == TaskDetailHitScope::ArchivedTasks => Some(
                buffer_row_text(&buffer, hit.area.y, hit.area.x, hit.area.width),
            ),
            _ => None,
        })
        .collect::<Vec<_>>();

    assert_eq!(
        app.archived_task_card,
        Some(TaskCardSelection::Recent(archived_id))
    );
    assert!(text.contains("#review"));
    assert!(!text.contains(" l label "));
    assert!(!action_hit_texts.is_empty());
    assert!(
        action_hit_texts
            .iter()
            .all(|hit_text| !hit_text.contains("label"))
    );

    drive_core_tab_key(
        &mut app,
        MainView::ArchivedTasks,
        KeyEvent::new(KeyCode::Char('l'), KeyModifiers::NONE),
        &app_tx,
    );

    assert!(app.task_label_editor.is_none());
}

#[test]
fn archived_tasks_blocked_run_is_not_resume_eligible_and_r_refreshes() {
    let (_temp, root) = temp_root();
    let run = reworkable_git_conflict_blocked_task(&root);
    let task_id = run.metadata.id;
    let (mut app, app_tx, _) = test_app_with_channels(root);
    app.recent_tasks = vec![run.clone()];
    app.archived_task_card = Some(TaskCardSelection::Recent(task_id));

    assert!(dashboard_task_card_resume_action_available(&run));
    assert!(!archived_task_card_resume_action_available(&run));

    app.activate_archived_task_card_action(
        TaskCardSelection::Recent(task_id),
        DashboardCardAction::Resume,
        &app_tx,
    );

    assert!(app.active_tasks.is_empty());
    assert_eq!(
        app.error_message.as_deref(),
        Some("select a stopped, failed, or waiting task")
    );

    app.error_message = None;
    drive_core_tab_key(
        &mut app,
        MainView::ArchivedTasks,
        KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE),
        &app_tx,
    );

    assert!(app.active_tasks.is_empty());
    assert!(app.error_message.is_none());
    assert_eq!(
        app.status_message.as_deref(),
        Some("project state refreshed")
    );
}

#[test]
fn archived_task_card_mouse_actions_update_archive_selection_only() {
    let AppFixture { workspace, mut app } = AppFixture::new();
    let root = workspace.root.clone();
    let fresh = dashboard_recent_task(&root, "fresh-dashboard", TaskStatus::Completed);
    let fresh_id = fresh.metadata.id;
    let mut archived = dashboard_recent_task(&root, "archived-cleanup", TaskStatus::Completed);
    archived.metadata.updated_at = OffsetDateTime::now_utc() - time::Duration::hours(24);
    let archived_id = archived.metadata.id;
    app.recent_tasks = vec![fresh, archived];
    app.selected_task_card = Some(TaskCardSelection::Recent(fresh_id));
    app.open_core_tab(MainView::ArchivedTasks);
    render_to_text(&mut app, 140, 30);
    let cleanup = main_hit_with_scope(&app, TaskDetailHitScope::ArchivedTasks, |kind| {
        matches!(
            kind,
            MainContentHitKind::DashboardAction {
                selection: TaskCardSelection::Recent(id),
                action: DashboardCardAction::Cleanup,
            } if *id == archived_id
        )
    });

    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        cleanup.area.x,
        cleanup.area.y,
    ));

    assert_eq!(
        app.selected_task_card,
        Some(TaskCardSelection::Recent(fresh_id))
    );
    assert_eq!(
        app.archived_task_card,
        Some(TaskCardSelection::Recent(archived_id))
    );
    assert!(matches!(
        app.confirmation.as_ref().map(|(_, action)| action),
        Some(ConfirmAction::CleanupSelected { task_id }) if *task_id == archived_id
    ));
}

#[test]
fn archived_task_cleanup_action_defers_confirmation_until_dashboard_reveal() {
    let AppFixture { workspace, mut app } = AppFixture::new();
    let root = workspace.root.clone();
    let mut archived = dashboard_recent_task(&root, "archived-cleanup", TaskStatus::Completed);
    archived.metadata.updated_at = OffsetDateTime::now_utc() - time::Duration::hours(24);
    let archived_id = archived.metadata.id;
    app.recent_tasks = vec![archived];
    app.open_core_tab(MainView::ArchivedTasks);
    render_to_text(&mut app, 140, 30);
    let cleanup = main_hit_with_scope(&app, TaskDetailHitScope::ArchivedTasks, |kind| {
        matches!(
            kind,
            MainContentHitKind::DashboardAction {
                selection: TaskCardSelection::Recent(id),
                action: DashboardCardAction::Cleanup,
            } if *id == archived_id
        )
    });

    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        cleanup.area.x,
        cleanup.area.y,
    ));

    let text = render_to_text(&mut app, 140, 30);
    assert!(text.contains("Confirmation waiting"), "{text}");
    assert!(!text.contains("Confirm cleanup?"), "{text}");
    assert!(!text.contains("[ Confirm ]"), "{text}");
    assert!(app.layout.composer_dialog_notice_hit.is_some());
    assert!(app.layout.confirmation_button_hits.is_empty());
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Core(MainView::ArchivedTasks))
    ));

    app.reveal_pending_modal_dialogs();
    let text = render_to_text(&mut app, 140, 30);
    assert!(text.contains("Confirm cleanup?"), "{text}");
    assert!(text.contains("[ Confirm ]"), "{text}");
    assert!(text.contains("[ Cancel ]"), "{text}");
    assert!(!text.contains("Confirmation waiting"), "{text}");
    assert!(
        confirmation_button_hit(&app, ConfirmationButton::Confirm)
            .area
            .width
            > 0
    );
    assert!(
        confirmation_button_hit(&app, ConfirmationButton::Cancel)
            .area
            .width
            > 0
    );
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Core(MainView::Dashboard))
    ));
}

#[test]
fn dashboard_task_delivery_queue_item_keeps_old_apply_ready_run_visible() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx: _app_tx,
        log_tx: _,
    } = ChannelAppFixture::new();
    let root = workspace.root.clone();
    app.icon_mode = IconMode::Ascii;
    let mut run = dashboard_recent_task(&root, "old queued", TaskStatus::Completed);
    run.metadata.updated_at = OffsetDateTime::now_utc() - time::Duration::hours(24);
    let task_id = run.metadata.id;
    write_dashboard_final_patch(&run);
    write_task_delivery_queue_item(&root, task_id, QueueItemStatus::Interrupted);
    app.refresh_queue();
    app.recent_tasks = vec![run];

    let text = render_to_text(&mut app, 160, 30);
    assert!(dashboard_card_recent_ids(&app.dashboard_cards()).contains(&task_id));
    assert!(!dashboard_card_recent_ids(&app.archived_task_cards()).contains(&task_id));
    assert!(text.contains("QUEUE-BLOCKED"), "{text}");
    assert!(text.contains(" o queue "), "{text}");
    assert!(!text.contains(" p apply "), "{text}");
    let queue = main_hit_with_scope(&app, TaskDetailHitScope::Dashboard, |kind| {
        matches!(
            kind,
            MainContentHitKind::DashboardAction {
                selection: TaskCardSelection::Recent(id),
                action: DashboardCardAction::Queue,
            } if *id == task_id
        )
    });
    assert!(!dashboard_action_hit_exists(
        &app,
        TaskCardSelection::Recent(task_id),
        DashboardCardAction::Apply
    ));

    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        queue.area.x,
        queue.area.y,
    ));

    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Core(MainView::Queue))
    ));
}

#[test]
fn archived_task_card_double_click_and_step_click_open_task_output() {
    let AppFixture { workspace, mut app } = AppFixture::new();
    let root = workspace.root.clone();
    let mut fresh = dashboard_recent_task(&root, "fresh-dashboard", TaskStatus::Completed);
    fresh.metadata.updated_at = OffsetDateTime::now_utc();
    let fresh_id = fresh.metadata.id;
    let mut archived = dashboard_recent_task(&root, "archived-output", TaskStatus::Completed);
    archived.metadata.updated_at = OffsetDateTime::now_utc() - time::Duration::hours(24);
    let archived_id = archived.metadata.id;
    app.recent_tasks = vec![fresh, archived];
    app.selected_task_card = Some(TaskCardSelection::Recent(fresh_id));
    app.open_core_tab(MainView::ArchivedTasks);
    render_to_text(&mut app, 140, 30);
    let card = main_hit_with_scope(&app, TaskDetailHitScope::ArchivedTasks, |kind| {
        matches!(
            kind,
            MainContentHitKind::DashboardCard(TaskCardSelection::Recent(id)) if *id == archived_id
        )
    });

    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        card.area.x,
        card.area.y,
    ));
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        card.area.x,
        card.area.y,
    ));

    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Task(tab)) if tab.task_id == archived_id
    ));
    assert_eq!(
        app.selected_task_card,
        Some(TaskCardSelection::Recent(fresh_id))
    );

    app.open_core_tab(MainView::ArchivedTasks);
    render_to_text(&mut app, 140, 30);
    let step = main_hit_with_scope(&app, TaskDetailHitScope::ArchivedTasks, |kind| {
        matches!(
            kind,
            MainContentHitKind::DashboardStepOutput {
                selection: TaskCardSelection::Recent(id),
                step_index: 0,
            } if *id == archived_id
        )
    });
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        step.area.x,
        step.area.y,
    ));

    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Task(tab)) if tab.task_id == archived_id
    ));
    assert_eq!(
        app.selected_task_card,
        Some(TaskCardSelection::Recent(fresh_id))
    );
}

#[test]
fn dashboard_focus_stays_on_card_feed() {
    assert_eq!(DashboardFocus::Timeline.next(), DashboardFocus::Timeline);
    assert_eq!(
        DashboardFocus::Timeline.previous(),
        DashboardFocus::Timeline
    );
}

#[test]
fn task_display_name_prefers_commit_subject_from_artifacts() {
    let (_temp, root) = temp_root();
    let mut metadata = TaskMetadata::new(
        "test",
        root.clone(),
        Some(WorkflowInput {
            user_prompt: "Implement dashboard cards with a longer user prompt".to_owned(),
            target: root.clone(),
            input: None,
            image_attachments: Vec::new(),
        }),
        TaskKind::Workflow,
        1,
    );
    mark_legacy_task_metadata(&mut metadata);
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
            artifact: Some("artifacts/plan.md".to_owned()),
            patch: None,
            auxiliary_artifacts: Vec::new(),
            warnings: Vec::new(),
            latest_harness_invocation: None,
            usage: crate::artifacts::StepUsageMetrics::default(),
            retry_state: Default::default(),
            error: None,
            accumulated_elapsed_ms: 0,
            started_at: None,
            completed_at: None,
        },
        StepTaskMetadata {
            id: "git".to_owned(),
            harness: Some(HarnessKind::FakeCodex),
            mode: StepMode::ReadOnly,
            status: StepStatus::Completed,
            pending_question: None,
            attempts: 1,
            worktree: None,
            artifact: Some("artifacts/git.json".to_owned()),
            patch: None,
            auxiliary_artifacts: Vec::new(),
            warnings: Vec::new(),
            latest_harness_invocation: None,
            usage: crate::artifacts::StepUsageMetrics::default(),
            retry_state: Default::default(),
            error: None,
            accumulated_elapsed_ms: 0,
            started_at: None,
            completed_at: None,
        },
    ];
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    store
        .write_markdown_artifact("plan", "Dashboard card plan that should lose")
        .unwrap();
    write_json(
        store.artifact_path("git"),
        &serde_json::json!({
            "subject": "Render dashboard cards",
            "body": null
        }),
    )
    .unwrap();
    let run = RecentTask {
        metadata,
        task_dir: store.root().to_path_buf(),
    };

    assert_eq!(task_display_name(&run), "Render dashboard cards");
}

#[test]
fn task_display_name_prefers_checkpoint_plan_over_plan_role_utility_markdown() {
    let (_temp, root) = temp_root();
    let utility_step = Step::harness_markdown(
        "ask",
        HarnessKind::FakeCodex,
        "ask",
        Vec::new(),
        StepMode::ReadOnly,
        Duration::from_secs(1),
        PermissionPosture::ReadOnly,
    )
    .unwrap()
    .with_harness_role(HarnessRole::WorkflowPlan)
    .without_checkpoint();
    let plan_step = Step::harness_markdown(
        "plan",
        HarnessKind::FakeCodex,
        "plan",
        Vec::new(),
        StepMode::ReadOnly,
        Duration::from_secs(1),
        PermissionPosture::ReadOnly,
    )
    .unwrap()
    .with_harness_role(HarnessRole::WorkflowPlan);
    let graph = WorkflowGraph::new(vec![utility_step, plan_step]).unwrap();
    let mut metadata = TaskMetadata::new(
        "test",
        root.clone(),
        Some(WorkflowInput {
            user_prompt: "Fallback prompt".to_owned(),
            target: root.clone(),
            input: None,
            image_attachments: Vec::new(),
        }),
        TaskKind::Workflow,
        1,
    );
    mark_legacy_task_metadata(&mut metadata);
    metadata.status = TaskStatus::Completed;
    metadata.steps = graph
        .steps()
        .iter()
        .map(StepTaskMetadata::pending)
        .collect();
    for step in &mut metadata.steps {
        step.status = StepStatus::Completed;
        step.artifact = Some(format!("artifacts/{}.md", step.id));
    }
    metadata.graph = Some(graph);
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    store
        .write_markdown_artifact("ask", "# Utility Answer Title\n")
        .unwrap();
    store
        .write_markdown_artifact("plan", "Checkpoint plan title\n")
        .unwrap();
    let run = RecentTask {
        metadata,
        task_dir: store.root().to_path_buf(),
    };

    assert_eq!(task_display_name(&run), "Checkpoint plan title");
}

#[test]
fn task_display_name_truncates_long_prompt_plan_and_commit_titles() {
    let (_temp, root) = temp_root();
    let prompt_tail = "hidden prompt tail used for palette matching";
    let prompt_run = dashboard_recent_task(
        &root,
        &format!(
            "Implement a very long prompt-derived workflow title that exceeds sixty columns {prompt_tail}"
        ),
        TaskStatus::Completed,
    );

    assert_truncated_task_title(&prompt_run, prompt_tail);

    let mut plan_metadata = TaskMetadata::new(
        "plan-run",
        root.clone(),
        Some(WorkflowInput {
            user_prompt: "fallback prompt".to_owned(),
            target: root.clone(),
            input: None,
            image_attachments: Vec::new(),
        }),
        TaskKind::Workflow,
        1,
    );
    plan_metadata.status = TaskStatus::Completed;
    plan_metadata.steps = vec![StepTaskMetadata {
        id: "plan".to_owned(),
        harness: Some(HarnessKind::FakeCodex),
        mode: StepMode::ReadOnly,
        status: StepStatus::Completed,
        pending_question: None,
        attempts: 1,
        worktree: None,
        artifact: Some("artifacts/plan.md".to_owned()),
        patch: None,
        auxiliary_artifacts: Vec::new(),
        warnings: Vec::new(),
        latest_harness_invocation: None,
        usage: crate::artifacts::StepUsageMetrics::default(),
        retry_state: Default::default(),
        error: None,
        accumulated_elapsed_ms: 0,
        started_at: None,
        completed_at: None,
    }];
    let plan_store = ArtifactStore::create(&root, &plan_metadata).unwrap();
    let plan_tail = "hidden plan tail used for palette matching";
    plan_store
        .write_markdown_artifact(
            "plan",
            &format!(
                "Implement a very long plan-derived workflow title that exceeds sixty columns {plan_tail}"
            ),
        )
        .unwrap();
    let plan_run = RecentTask {
        metadata: plan_metadata,
        task_dir: plan_store.root().to_path_buf(),
    };

    assert_truncated_task_title(&plan_run, plan_tail);

    let mut commit_metadata = TaskMetadata::new(
        "commit-run",
        root.clone(),
        Some(WorkflowInput {
            user_prompt: "fallback prompt".to_owned(),
            target: root.clone(),
            input: None,
            image_attachments: Vec::new(),
        }),
        TaskKind::Workflow,
        1,
    );
    commit_metadata.status = TaskStatus::Completed;
    commit_metadata.steps = vec![StepTaskMetadata {
        id: "git".to_owned(),
        harness: Some(HarnessKind::FakeCodex),
        mode: StepMode::ReadOnly,
        status: StepStatus::Completed,
        pending_question: None,
        attempts: 1,
        worktree: None,
        artifact: Some("artifacts/git.json".to_owned()),
        patch: None,
        auxiliary_artifacts: Vec::new(),
        warnings: Vec::new(),
        latest_harness_invocation: None,
        usage: crate::artifacts::StepUsageMetrics::default(),
        retry_state: Default::default(),
        error: None,
        accumulated_elapsed_ms: 0,
        started_at: None,
        completed_at: None,
    }];
    let commit_store = ArtifactStore::create(&root, &commit_metadata).unwrap();
    let commit_tail = "hidden commit tail used for palette matching";
    write_json(
        commit_store.artifact_path("git"),
        &serde_json::json!({
            "subject": format!(
                "Implement a very long commit-derived workflow title that exceeds sixty columns {commit_tail}"
            ),
            "body": null
        }),
    )
    .unwrap();
    let commit_run = RecentTask {
        metadata: commit_metadata,
        task_dir: commit_store.root().to_path_buf(),
    };

    assert_truncated_task_title(&commit_run, commit_tail);
}

#[test]
fn task_display_name_sanitizes_prompt_plan_and_commit_titles() {
    let (_temp, root) = temp_root();
    let prompt_run = dashboard_recent_task(
        &root,
        "Fix \x1b[1;40Hdashboard\x1b[?2004h cards",
        TaskStatus::Completed,
    );

    let (plan_run, _) = single_artifact_recent_task(
        &root,
        "plan",
        "artifacts/plan.md",
        "Plan \x1b[1;40HTitle^[[2K\n",
    );
    let (commit_run, _) = single_artifact_recent_task(
        &root,
        "git",
        "artifacts/git.json",
        "{\"subject\":\"Commit \\u001b[1;40HTitle\\u001b[?2004h\",\"body\":null}\n",
    );

    for (name, expected) in [
        (task_display_name(&prompt_run), "Fix dashboard cards"),
        (task_display_name(&plan_run), "Plan Title"),
        (task_display_name(&commit_run), "Commit Title"),
    ] {
        assert_eq!(name, expected);
        assert!(!name.contains('\x1b'), "{name:?}");
        assert!(!name.contains("40H"), "{name:?}");
        assert!(!name.contains("?2004h"), "{name:?}");
        assert!(!name.contains("2K"), "{name:?}");
    }
}

#[test]
fn suggest_features_blank_or_missing_prompt_uses_display_title_only() {
    let (_temp, root) = temp_root();
    let mut blank_run = dashboard_recent_task(
        &root,
        crate::workflows::SUGGEST_FEATURES_WORKFLOW_ID,
        TaskStatus::Completed,
    );
    blank_run.metadata.input.as_mut().unwrap().user_prompt = " \n\t ".to_owned();
    let mut missing_run = dashboard_recent_task(
        &root,
        crate::workflows::SUGGEST_FEATURES_WORKFLOW_ID,
        TaskStatus::Completed,
    );
    missing_run.metadata.input = None;
    let active_blank = ActiveTask::queued(
        uuid::Uuid::new_v4(),
        root.join("blank-active"),
        crate::workflows::SUGGEST_FEATURES_WORKFLOW_ID.to_owned(),
        Some(" \n\t ".to_owned()),
        None,
        HarnessTerminalSize::default(),
        true,
    );
    let active_missing = ActiveTask::queued(
        uuid::Uuid::new_v4(),
        root.join("missing-active"),
        crate::workflows::SUGGEST_FEATURES_WORKFLOW_ID.to_owned(),
        None,
        None,
        HarnessTerminalSize::default(),
        true,
    );

    assert_eq!(
        task_display_name(&blank_run),
        SUGGEST_FEATURES_EMPTY_TASK_TITLE
    );
    assert_eq!(
        task_display_name(&missing_run),
        SUGGEST_FEATURES_EMPTY_TASK_TITLE
    );
    assert_eq!(
        active_task_display_name(&active_blank, None),
        SUGGEST_FEATURES_EMPTY_TASK_TITLE
    );
    assert_eq!(
        active_task_display_name(&active_missing, None),
        SUGGEST_FEATURES_EMPTY_TASK_TITLE
    );
}

#[test]
fn dashboard_card_renders_name_actions_and_step_strip() {
    let AppFixture { workspace, mut app } = AppFixture::new();
    let root = workspace.root.clone();
    let mut metadata = TaskMetadata::new(
        "test",
        root.clone(),
        Some(WorkflowInput {
            user_prompt: "Render dashboard cards".to_owned(),
            target: root.clone(),
            input: None,
            image_attachments: Vec::new(),
        }),
        TaskKind::Workflow,
        1,
    );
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
            artifact: Some("artifacts/plan.md".to_owned()),
            patch: None,
            auxiliary_artifacts: Vec::new(),
            warnings: Vec::new(),
            latest_harness_invocation: None,
            usage: crate::artifacts::StepUsageMetrics::default(),
            retry_state: Default::default(),
            error: None,
            accumulated_elapsed_ms: 0,
            started_at: None,
            completed_at: None,
        },
        StepTaskMetadata {
            id: "implement".to_owned(),
            harness: Some(HarnessKind::FakeCodex),
            mode: StepMode::Mutating,
            status: StepStatus::Pending,
            pending_question: None,
            attempts: 1,
            worktree: None,
            artifact: None,
            patch: Some("patches/implement.patch".to_owned()),
            auxiliary_artifacts: Vec::new(),
            warnings: Vec::new(),
            latest_harness_invocation: None,
            usage: crate::artifacts::StepUsageMetrics::default(),
            retry_state: Default::default(),
            error: None,
            accumulated_elapsed_ms: 0,
            started_at: None,
            completed_at: None,
        },
    ];
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    store
        .write_markdown_artifact("plan", "# Dashboard Cards\n- one")
        .unwrap();
    fs::create_dir_all(store.root().join("patches")).unwrap();
    fs::write(store.root().join("patches").join("final.patch"), "diff").unwrap();
    app.icon_mode = IconMode::Ascii;
    app.recent_tasks = vec![RecentTask {
        metadata,
        task_dir: store.root().to_path_buf(),
    }];

    let buffer = render_to_buffer(&mut app, 130, 28);
    let text = buffer_to_text(&buffer);
    let card = main_hit(&app, |kind| {
        matches!(
            kind,
            MainContentHitKind::DashboardCard(TaskCardSelection::Recent(id))
                if *id == app.recent_tasks[0].metadata.id
        )
    });

    assert_eq!(card.area.height, 7);
    assert_eq!(buffer[(card.area.x, card.area.y)].symbol(), "┌");
    assert_eq!(buffer[(card.area.x, card.area.y)].fg, app.palette.success);
    assert_ne!(
        buffer[(card.area.x, card.area.y)].bg,
        app.palette.selection_bg
    );
    assert!(text.contains("Dashboard Cards"));
    assert!(!text.contains("Render dashboard cards | Dashboard Cards"));
    assert!(!text.contains("> Dashboard Cards"));
    let title_position = text_position(&buffer, "Dashboard Cards").unwrap();
    let title_cell = &buffer[title_position];
    assert_eq!(title_cell.fg, app.palette.accent);
    assert!(title_cell.modifier.contains(Modifier::BOLD));
    assert_eq!(
        buffer[text_position(&buffer, "implement").unwrap()].fg,
        app.palette.warning
    );
    assert!(!text.contains("actions [o]"));
    assert!(!text.contains(" term "));
    assert!(!text.contains("[open]"));
    assert!(!text.contains("[log]"));
    assert!(text.contains(" p apply "));
    assert!(text.contains("+ plan -> R implement"));
}

#[test]
fn dashboard_card_title_sanitizes_terminal_controls() {
    let AppFixture { workspace, mut app } = AppFixture::new();
    let root = workspace.root.clone();
    app.icon_mode = IconMode::Ascii;
    app.recent_tasks = vec![dashboard_recent_task(
        &root,
        "render \x1b[1;40Hdashboard\x1b[?2004h^[[2K card",
        TaskStatus::Completed,
    )];

    let text = render_to_text(&mut app, 130, 24);

    assert!(text.contains("Render dashboard card"), "{text}");
    assert!(!text.contains("40H"), "{text}");
    assert!(!text.contains("?2004h"), "{text}");
    assert!(!text.contains("2K"), "{text}");
    assert!(!text.contains('\x1b'), "{text}");
}

#[test]
fn dashboard_card_capitalizes_title_separator_and_timer_labels() {
    let (_temp, root) = temp_root();
    let started_at = OffsetDateTime::UNIX_EPOCH;
    let completed_at = started_at + time::Duration::seconds(184);
    let mut metadata = TaskMetadata::new(
        "test",
        root.clone(),
        Some(WorkflowInput {
            user_prompt: "render dashboard timers".to_owned(),
            target: root.clone(),
            input: None,
            image_attachments: Vec::new(),
        }),
        TaskKind::Workflow,
        1,
    );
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
            artifact: Some("artifacts/plan.md".to_owned()),
            patch: None,
            auxiliary_artifacts: Vec::new(),
            warnings: Vec::new(),
            latest_harness_invocation: None,
            usage: crate::artifacts::StepUsageMetrics::default(),
            retry_state: Default::default(),
            error: None,
            accumulated_elapsed_ms: 0,
            started_at: Some(started_at),
            completed_at: Some(completed_at),
        },
        StepTaskMetadata {
            id: "review".to_owned(),
            harness: Some(HarnessKind::FakeCodex),
            mode: StepMode::ReadOnly,
            status: StepStatus::Pending,
            pending_question: None,
            attempts: 0,
            worktree: None,
            artifact: None,
            patch: None,
            auxiliary_artifacts: Vec::new(),
            warnings: Vec::new(),
            latest_harness_invocation: None,
            usage: crate::artifacts::StepUsageMetrics::default(),
            retry_state: Default::default(),
            error: None,
            accumulated_elapsed_ms: 0,
            started_at: None,
            completed_at: None,
        },
    ];
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    store
        .write_markdown_artifact("plan", "# dashboard timer")
        .unwrap();
    let mut app = test_app(root);
    app.icon_mode = IconMode::Ascii;
    app.recent_tasks = vec![RecentTask {
        metadata,
        task_dir: store.root().to_path_buf(),
    }];

    let buffer = render_to_buffer(&mut app, 120, 28);
    let text = buffer_to_text(&buffer);
    let card = main_hit(&app, |kind| {
        matches!(
            kind,
            MainContentHitKind::DashboardCard(TaskCardSelection::Recent(_))
        )
    });
    let separator = buffer_row_text(
        &buffer,
        card.area.y + 2,
        card.area.x + 1,
        card.area.width.saturating_sub(2),
    );

    assert!(text.contains("Dashboard timer"));
    assert!(!text.contains("dashboard timer"));
    assert!(separator.chars().all(|ch| ch == '─'));
    assert_eq!(
        buffer[(card.area.x + 1, card.area.y + 2)].fg,
        buffer[(card.area.x, card.area.y)].fg
    );
    assert!(text.contains("+ plan"));
    assert!(text.contains(". review"));
    assert!(!text.contains("+ plan 3m04s"));
    let plan = text_position(&buffer, "plan").unwrap();
    let timer = text_position_in_row(&buffer, "3m04s", plan.1 + 1).unwrap();
    assert_eq!(timer.0, plan.0);
    assert_eq!(timer.1, plan.1 + 1);
}

#[test]
fn dashboard_card_shows_accumulated_timer_for_pending_retry_step() {
    let (_temp, root) = temp_root();
    let mut metadata = TaskMetadata::new(
        "test",
        root.clone(),
        Some(WorkflowInput {
            user_prompt: "render retry timers".to_owned(),
            target: root.clone(),
            input: None,
            image_attachments: Vec::new(),
        }),
        TaskKind::Workflow,
        1,
    );
    metadata.status = TaskStatus::Stopped;
    metadata.steps = vec![StepTaskMetadata {
        id: "implement".to_owned(),
        harness: Some(HarnessKind::FakeCodex),
        mode: StepMode::Mutating,
        status: StepStatus::Pending,
        pending_question: None,
        attempts: 1,
        worktree: None,
        artifact: None,
        patch: None,
        auxiliary_artifacts: Vec::new(),
        warnings: Vec::new(),
        latest_harness_invocation: None,
        usage: crate::artifacts::StepUsageMetrics::default(),
        retry_state: Default::default(),
        error: None,
        accumulated_elapsed_ms: 125_000,
        started_at: None,
        completed_at: None,
    }];
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    let mut app = test_app(root);
    app.icon_mode = IconMode::Ascii;
    app.recent_tasks = vec![RecentTask {
        metadata,
        task_dir: store.root().to_path_buf(),
    }];

    let buffer = render_to_buffer(&mut app, 120, 28);
    let text = buffer_to_text(&buffer);

    assert!(text.contains("R implement"));
    let label = text_position(&buffer, "implement").unwrap();
    let timer = text_position(&buffer, "2m05s").unwrap();
    assert_eq!(timer.0, label.0);
    assert_eq!(timer.1, label.1 + 1);
}

#[test]
fn dashboard_card_shows_aligned_agentic_cost_cells() {
    let (_temp, root) = temp_root();
    init_git_repo(&root);
    let mut metadata = TaskMetadata::new(
        "cost cells",
        root.clone(),
        Some(WorkflowInput {
            user_prompt: "render dashboard cost cells".to_owned(),
            target: root.clone(),
            input: None,
            image_attachments: Vec::new(),
        }),
        TaskKind::Workflow,
        1,
    );
    metadata.status = TaskStatus::Completed;
    metadata.steps = vec![
        dashboard_priced_step(
            "plan",
            Some(HarnessKind::FakeCodex),
            "gpt-5.3-codex",
            StepUsageMetrics {
                tokens_read: 1_000_000,
                ..StepUsageMetrics::default()
            },
        ),
        dashboard_priced_step(
            "tool",
            None,
            "gpt-5.3-codex",
            StepUsageMetrics {
                tokens_read: 1_000_000,
                ..StepUsageMetrics::default()
            },
        ),
    ];
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    let mut app = test_app(root);
    app.icon_mode = IconMode::Ascii;
    app.recent_tasks = vec![RecentTask {
        metadata,
        task_dir: store.root().to_path_buf(),
    }];

    let buffer = render_to_buffer(&mut app, 120, 28);
    let text = buffer_to_text(&buffer);
    let plan = text_position(&buffer, "plan").unwrap();
    let tool = text_position(&buffer, "tool").unwrap();
    let cost = text_position_in_row(&buffer, "$1.75", plan.1 + 1).unwrap();

    assert!(text.contains("+ plan  -> + tool"));
    assert_eq!(cost.0, plan.0);
    assert_eq!(cost.1, plan.1 + 1);
    assert_eq!(buffer_row_text(&buffer, cost.1, tool.0, 4), "    ");
}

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
        metadata,
        task_dir: store.root().to_path_buf(),
    }];

    let buffer = render_to_buffer(&mut app, 120, 28);
    let git = text_position(&buffer, "+ git").unwrap();
    let cost = text_position_in_row(&buffer, "$1.75", git.1 + 1).unwrap();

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
        metadata,
        task_dir: store.root().to_path_buf(),
    }];

    let buffer = render_to_buffer(&mut app, 120, 28);
    let git = text_position(&buffer, "+ git").unwrap();
    let cost = text_position_in_row(&buffer, "$5.25", git.1 + 1).unwrap();

    assert_eq!(cost.0, git.0 + 2);
    assert_eq!(cost.1, git.1 + 1);
}

#[test]
fn dashboard_card_grows_for_timer_and_cost_without_hitbox_regression() {
    let (_temp, root) = temp_root();
    init_git_repo(&root);
    let started_at = OffsetDateTime::UNIX_EPOCH;
    let completed_at = started_at + time::Duration::seconds(64);
    let mut metadata = TaskMetadata::new(
        "timer cost",
        root.clone(),
        Some(WorkflowInput {
            user_prompt: "render timer and cost".to_owned(),
            target: root.clone(),
            input: None,
            image_attachments: Vec::new(),
        }),
        TaskKind::Workflow,
        1,
    );
    metadata.status = TaskStatus::Completed;
    let mut step = dashboard_priced_step(
        "implement",
        Some(HarnessKind::FakeCodex),
        "gpt-5.3-codex",
        StepUsageMetrics {
            tokens_read: 1_000_000,
            ..StepUsageMetrics::default()
        },
    );
    step.started_at = Some(started_at);
    step.completed_at = Some(completed_at);
    step.artifact = Some("artifacts/implement.json".to_owned());
    metadata.steps = vec![step];
    let task_id = metadata.id;
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    let mut app = test_app(root);
    app.side_panel_visible = false;
    app.icon_mode = IconMode::Ascii;
    app.recent_tasks = vec![RecentTask {
        metadata,
        task_dir: store.root().to_path_buf(),
    }];

    let buffer = render_to_buffer(&mut app, 80, 28);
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
    let label = text_position(&buffer, "implement").unwrap();
    let timer = text_position_in_row(&buffer, "1m04s", label.1 + 1).unwrap();
    let cost = text_position_in_row(&buffer, "$1.75", label.1 + 2).unwrap();
    let right_padding_start = card.area.x + card.area.width - 3;

    assert_eq!(card.area.height, 9);
    assert_eq!(timer.0, label.0);
    assert_eq!(timer.1, label.1 + 1);
    assert_eq!(cost.0, label.0);
    assert_eq!(cost.1, label.1 + 2);
    assert_eq!(output.area.y, label.1);
    assert_eq!(output.area.height, 1);
    assert!(output.area.x + output.area.width <= right_padding_start);
    for x in [
        card.area.x + card.area.width - 3,
        card.area.x + card.area.width - 2,
    ] {
        assert_eq!(buffer[(x, cost.1)].symbol(), " ");
    }
}

#[test]
fn dashboard_card_status_metadata_shows_aggregate_instead_of_datetime() {
    let (_temp, root) = temp_root();
    let started_at = OffsetDateTime::UNIX_EPOCH + time::Duration::days(1);
    let updated_at = started_at + time::Duration::minutes(10);
    let mut metadata = TaskMetadata::new(
        "aggregate dashboard metadata",
        root.clone(),
        Some(WorkflowInput {
            user_prompt: "render aggregate dashboard metadata".to_owned(),
            target: root.clone(),
            input: None,
            image_attachments: Vec::new(),
        }),
        TaskKind::Workflow,
        1,
    );
    metadata.status = TaskStatus::Completed;
    metadata.updated_at = updated_at;
    let mut plan = dashboard_priced_step(
        "plan",
        Some(HarnessKind::FakeCodex),
        "gpt-5.3-codex",
        StepUsageMetrics {
            tokens_read: 1_000_000,
            ..StepUsageMetrics::default()
        },
    );
    plan.started_at = Some(started_at + time::Duration::seconds(10));
    plan.completed_at = Some(started_at + time::Duration::seconds(30));
    let mut checks =
        dashboard_priced_step("checks", None, "gpt-5.3-codex", StepUsageMetrics::default());
    checks.started_at = Some(started_at + time::Duration::seconds(50));
    checks.completed_at = Some(started_at + time::Duration::seconds(74));
    metadata.steps = vec![plan, checks];
    let task_id = metadata.id;
    let datetime = format_time(metadata.updated_at);
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    let mut app = test_app(root);
    app.dashboard_max_age_hours = 0;
    app.dashboard_max_age_hours_config = Some(0);
    app.icon_mode = IconMode::Ascii;
    app.recent_tasks = vec![RecentTask {
        metadata,
        task_dir: store.root().to_path_buf(),
    }];

    let text = render_to_text(&mut app, 140, 28);

    assert!(text.contains(&format!("{}  1m04s  $1.75", short_task_id(task_id))));
    assert!(!text.contains(&datetime));
    assert!(!text.contains("ctx "));
}

#[test]
fn archived_task_card_status_metadata_shows_aggregate_instead_of_datetime() {
    let (_temp, root) = temp_root();
    let started_at = OffsetDateTime::UNIX_EPOCH + time::Duration::days(2);
    let updated_at = started_at + time::Duration::minutes(10);
    let mut metadata = TaskMetadata::new(
        "aggregate archived metadata",
        root.clone(),
        Some(WorkflowInput {
            user_prompt: "render aggregate archived metadata".to_owned(),
            target: root.clone(),
            input: None,
            image_attachments: Vec::new(),
        }),
        TaskKind::Workflow,
        1,
    );
    metadata.status = TaskStatus::Completed;
    metadata.updated_at = updated_at;
    let mut step = dashboard_priced_step(
        "plan",
        Some(HarnessKind::FakeCodex),
        "gpt-5.3-codex",
        StepUsageMetrics::default(),
    );
    step.started_at = Some(started_at);
    step.completed_at = Some(started_at + time::Duration::seconds(64));
    metadata.steps = vec![step];
    let task_id = metadata.id;
    let datetime = format_time(metadata.updated_at);
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    let mut app = test_app(root);
    app.icon_mode = IconMode::Ascii;
    app.recent_tasks = vec![RecentTask {
        metadata,
        task_dir: store.root().to_path_buf(),
    }];
    app.open_core_tab(MainView::ArchivedTasks);

    let text = render_to_text(&mut app, 140, 28);

    assert!(text.contains(&format!("{}  1m04s  $--", short_task_id(task_id))));
    assert!(!text.contains(&datetime));
}

#[test]
fn dashboard_and_archived_task_cards_hide_serial_prefix_for_done_statuses() {
    let (_temp, root) = temp_root();
    let mut dashboard_task =
        dashboard_recent_task(&root, "serial dashboard", TaskStatus::Completed);
    dashboard_task.metadata.serial = true;
    let mut applied_run = dashboard_recent_task(&root, "serial applied", TaskStatus::Completed);
    applied_run.metadata.serial = true;
    mark_recent_task_committed(&mut applied_run);
    let mut running_run = dashboard_recent_task(&root, "serial running", TaskStatus::Running);
    running_run.metadata.serial = true;
    let mut dashboard_app = test_app(root.clone());
    dashboard_app.dashboard_max_age_hours = 0;
    dashboard_app.dashboard_max_age_hours_config = Some(0);
    dashboard_app.recent_tasks = vec![dashboard_task, applied_run, running_run];

    let dashboard_text = render_to_text(&mut dashboard_app, 220, 38);

    assert!(dashboard_text.contains("COMPLETED"));
    assert!(dashboard_text.contains("COMMITTED"));
    assert!(dashboard_text.contains("SERIAL RUNNING"));
    assert!(!dashboard_text.contains("SERIAL COMPLETED"));
    assert!(!dashboard_text.contains("SERIAL COMMITTED"));

    let mut archived_task = dashboard_recent_task(&root, "serial archived", TaskStatus::Completed);
    archived_task.metadata.serial = true;
    archived_task.metadata.updated_at = OffsetDateTime::UNIX_EPOCH;
    let mut archived_applied =
        dashboard_recent_task(&root, "serial archived applied", TaskStatus::Completed);
    archived_applied.metadata.serial = true;
    mark_recent_task_committed(&mut archived_applied);
    archived_applied.metadata.updated_at = OffsetDateTime::UNIX_EPOCH;
    let mut archived_app = test_app(root);
    archived_app.recent_tasks = vec![archived_task, archived_applied];
    archived_app.open_core_tab(MainView::ArchivedTasks);

    let archived_text = render_to_text(&mut archived_app, 180, 34);

    assert!(archived_text.contains("COMPLETED"));
    assert!(archived_text.contains("COMMITTED"));
    assert!(!archived_text.contains("SERIAL COMPLETED"));
    assert!(!archived_text.contains("SERIAL COMMITTED"));
}

#[test]
fn task_detail_metadata_includes_serial_state() {
    let (_temp, root) = temp_root();
    let mut run = dashboard_recent_task(&root, "serial detail", TaskStatus::Completed);
    run.metadata.serial = true;
    let mut app = test_app(root);
    let backend = TestBackend::new(100, 20);
    let mut terminal = Terminal::new(backend).unwrap();

    terminal
        .draw(|frame| {
            app.render_task_detail_content(
                frame,
                frame.area(),
                RunDetailRender {
                    hit: ContentHitContext {
                        pane_id: 1,
                        tab_id: 1,
                        scope: TaskDetailHitScope::Tab,
                    },
                    run: Some(&run),
                    selected_step: 0,
                    detail_focus: DetailFocus::Steps,
                    title: "Task",
                    pane_focused: true,
                },
            );
        })
        .unwrap();

    let text = buffer_to_text(terminal.backend().buffer());

    assert!(text.contains("serial: true"));
}

#[test]
fn task_detail_shows_open_queue_for_queued_apply_item() {
    let (_temp, root) = temp_root();
    let run = dashboard_recent_task(&root, "queued detail", TaskStatus::Completed);
    let task_id = run.metadata.id;
    write_task_delivery_queue_item(&root, task_id, QueueItemStatus::Pending);
    let mut app = test_app(root);
    app.refresh_queue();
    let backend = TestBackend::new(100, 20);
    let mut terminal = Terminal::new(backend).unwrap();

    terminal
        .draw(|frame| {
            app.render_task_detail_content(
                frame,
                frame.area(),
                RunDetailRender {
                    hit: ContentHitContext {
                        pane_id: 1,
                        tab_id: 1,
                        scope: TaskDetailHitScope::Tab,
                    },
                    run: Some(&run),
                    selected_step: 0,
                    detail_focus: DetailFocus::Queue,
                    title: "Task",
                    pane_focused: true,
                },
            );
        })
        .unwrap();

    let text = buffer_to_text(terminal.backend().buffer());

    assert!(text.contains("status: git-queued"), "{text}");
    assert!(text.contains("Open Queue"), "{text}");
    assert!(!text.contains("Apply final patch"), "{text}");
    assert!(
        app.layout
            .main_content_hits
            .iter()
            .any(|hit| { matches!(hit.kind, MainContentHitKind::RunAction(DetailFocus::Queue)) })
    );
}

#[test]
fn task_detail_shows_open_queue_for_succeeded_apply_item_on_applied_run() {
    let (_temp, root) = temp_root();
    let mut run = dashboard_recent_task(&root, "applied queued detail", TaskStatus::Completed);
    mark_recent_task_committed(&mut run);
    let task_id = run.metadata.id;
    write_task_delivery_queue_item(&root, task_id, QueueItemStatus::Succeeded);
    let mut app = test_app(root);
    app.refresh_queue();
    let backend = TestBackend::new(100, 20);
    let mut terminal = Terminal::new(backend).unwrap();

    terminal
        .draw(|frame| {
            app.render_task_detail_content(
                frame,
                frame.area(),
                RunDetailRender {
                    hit: ContentHitContext {
                        pane_id: 1,
                        tab_id: 1,
                        scope: TaskDetailHitScope::Tab,
                    },
                    run: Some(&run),
                    selected_step: 0,
                    detail_focus: DetailFocus::Queue,
                    title: "Task",
                    pane_focused: true,
                },
            );
        })
        .unwrap();

    let text = buffer_to_text(terminal.backend().buffer());

    assert!(text.contains("status: committed"), "{text}");
    assert!(!text.contains("Open Queue"), "{text}");
    assert!(!text.contains("Apply final patch"), "{text}");
}

#[test]
fn dashboard_card_aggregate_cost_marks_partial_and_no_cost_cases() {
    let (_temp, root) = temp_root();
    let started_at = OffsetDateTime::UNIX_EPOCH + time::Duration::days(3);

    let mut partial_metadata = TaskMetadata::new(
        "partial aggregate cost",
        root.clone(),
        Some(WorkflowInput {
            user_prompt: "partial aggregate cost".to_owned(),
            target: root.clone(),
            input: None,
            image_attachments: Vec::new(),
        }),
        TaskKind::Workflow,
        1,
    );
    partial_metadata.status = TaskStatus::Completed;
    partial_metadata.updated_at = started_at + time::Duration::minutes(5);
    let mut priced = dashboard_priced_step(
        "plan",
        Some(HarnessKind::FakeCodex),
        "gpt-5.3-codex",
        StepUsageMetrics {
            tokens_read: 1_000_000,
            ..StepUsageMetrics::default()
        },
    );
    priced.started_at = Some(started_at);
    priced.completed_at = Some(started_at + time::Duration::seconds(64));
    let unpriced = dashboard_priced_step(
        "review",
        Some(HarnessKind::FakeCodex),
        "gpt-5.3-codex",
        StepUsageMetrics::default(),
    );
    partial_metadata.steps = vec![priced, unpriced];
    let partial_id = partial_metadata.id;
    let partial_store = ArtifactStore::create(&root, &partial_metadata).unwrap();

    let mut no_cost_metadata = TaskMetadata::new(
        "missing aggregate cost",
        root.clone(),
        Some(WorkflowInput {
            user_prompt: "missing aggregate cost".to_owned(),
            target: root.clone(),
            input: None,
            image_attachments: Vec::new(),
        }),
        TaskKind::Workflow,
        1,
    );
    no_cost_metadata.status = TaskStatus::Completed;
    no_cost_metadata.updated_at = started_at + time::Duration::minutes(6);
    no_cost_metadata.steps = vec![dashboard_priced_step(
        "plan",
        Some(HarnessKind::FakeCodex),
        "gpt-5.3-codex",
        StepUsageMetrics::default(),
    )];
    let no_cost_id = no_cost_metadata.id;
    let no_cost_store = ArtifactStore::create(&root, &no_cost_metadata).unwrap();

    let mut app = test_app(root);
    app.dashboard_max_age_hours = 0;
    app.dashboard_max_age_hours_config = Some(0);
    app.icon_mode = IconMode::Ascii;
    app.recent_tasks = vec![
        RecentTask {
            metadata: partial_metadata,
            task_dir: partial_store.root().to_path_buf(),
        },
        RecentTask {
            metadata: no_cost_metadata,
            task_dir: no_cost_store.root().to_path_buf(),
        },
    ];

    let text = render_to_text(&mut app, 160, 32);

    assert!(text.contains(&format!("{}  1m04s  $1.75+", short_task_id(partial_id))));
    assert!(text.contains(&format!("{}  0s  $--", short_task_id(no_cost_id))));
}

#[test]
fn dashboard_card_aggregate_cost_and_ctx_use_harness_audit_data() {
    let (_temp, root) = temp_root();
    let started_at = OffsetDateTime::UNIX_EPOCH + time::Duration::days(4);
    let audit_usage = StepUsageMetrics {
        context_window_compactions: 2,
        tokens_read: 1_000_000,
        ..StepUsageMetrics::default()
    };
    let mut metadata = TaskMetadata::new(
        "audit aggregate metadata",
        root.clone(),
        Some(WorkflowInput {
            user_prompt: "audit aggregate metadata".to_owned(),
            target: root.clone(),
            input: None,
            image_attachments: Vec::new(),
        }),
        TaskKind::Workflow,
        1,
    );
    metadata.status = TaskStatus::Completed;
    metadata.updated_at = started_at + time::Duration::minutes(10);
    let mut step = dashboard_priced_step(
        "plan",
        Some(HarnessKind::FakeCodex),
        "gpt-5.3-codex",
        StepUsageMetrics {
            context_window_compactions: 99,
            tokens_read: 9_000_000,
            ..StepUsageMetrics::default()
        },
    );
    step.started_at = Some(started_at);
    step.completed_at = Some(started_at + time::Duration::seconds(64));
    metadata.steps = vec![step];
    let task_id = metadata.id;
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    store
        .write_harness_invocations(
            "plan",
            &[dashboard_harness_invocation_audit(
                "plan",
                1,
                HarnessInvocationStatus::Completed,
                "gpt-5.3-codex",
                audit_usage,
            )],
        )
        .unwrap();
    let mut app = test_app(root);
    app.dashboard_max_age_hours = 0;
    app.dashboard_max_age_hours_config = Some(0);
    app.icon_mode = IconMode::Ascii;
    app.recent_tasks = vec![RecentTask {
        metadata,
        task_dir: store.root().to_path_buf(),
    }];

    let text = render_to_text(&mut app, 150, 28);

    assert!(text.contains(&format!("{}  1m04s  $1.75  ctx 2", short_task_id(task_id))));
    assert!(!text.contains("ctx 99"));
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
fn dashboard_card_grid_reserves_symmetric_horizontal_inset() {
    let (_temp, root) = temp_root();
    let mut run = dashboard_recent_task(&root, "dashboard wide grid card", TaskStatus::Completed);
    let template = run.metadata.steps[0].clone();
    run.metadata.steps = (0..8)
        .map(|index| {
            let mut step = template.clone();
            step.id = format!("wide_step_label_{index}");
            step
        })
        .collect();
    let mut app = test_app(root);
    app.recent_tasks = vec![run];

    render_to_buffer(&mut app, 90, 24);
    let content = app.layout.main_content.expect("main content");
    let inner = inner_panel_rect(content);
    let card = main_hit(&app, |kind| {
        matches!(
            kind,
            MainContentHitKind::DashboardCard(TaskCardSelection::Recent(_))
        )
    });

    let left_inset = card.area.x.saturating_sub(inner.x);
    let right_inset = inner
        .x
        .saturating_add(inner.width)
        .saturating_sub(card.area.x.saturating_add(card.area.width));

    assert!(left_inset > 0);
    assert_eq!(
        left_inset, right_inset,
        "dashboard card gutters should be symmetric"
    );
}

#[test]
fn dashboard_retry_passed_run_uses_warning_card_and_step_color() {
    let (_temp, root) = temp_root();
    let mut run = dashboard_recent_task(&root, "retry passed", TaskStatus::Completed);
    run.metadata.steps[0].attempts = 2;
    let mut app = test_app(root);
    app.recent_tasks = vec![run];

    let buffer = render_to_buffer(&mut app, 100, 25);
    let card = main_hit(&app, |kind| {
        matches!(
            kind,
            MainContentHitKind::DashboardCard(TaskCardSelection::Recent(_))
        )
    });
    let step = text_position(&buffer, "step").unwrap();

    assert_eq!(buffer[(card.area.x, card.area.y)].fg, app.palette.warning);
    assert_eq!(
        buffer[(card.area.x + 1, card.area.y + 2)].fg,
        app.palette.warning
    );
    assert_eq!(buffer[step].fg, app.palette.warning);
}

#[test]
fn dashboard_running_status_label_uses_accent_for_normal_task() {
    let (_temp, root) = temp_root();
    let mut run = dashboard_recent_task(&root, "normal status color", TaskStatus::Running);
    run.metadata.steps[0].status = StepStatus::Running;
    run.metadata.steps[0].attempts = 1;
    let mut app = test_app(root);
    app.recent_tasks = vec![run];

    let buffer = render_to_buffer(&mut app, 100, 24);
    let status = text_position(&buffer, "RUNNING").unwrap();

    assert_eq!(buffer[status].fg, app.palette.accent);
    assert_ne!(buffer[status].fg, app.palette.warning);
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
fn dashboard_non_running_status_label_uses_shared_status_color() {
    let AppFixture { workspace, mut app } = AppFixture::new();
    let root = workspace.root.clone();
    app.recent_tasks = vec![dashboard_recent_task(
        &root,
        "nonrunning status color",
        TaskStatus::Failed,
    )];

    let buffer = render_to_buffer(&mut app, 100, 24);
    let status = text_position(&buffer, "FAILED").unwrap();

    assert_eq!(
        buffer[status].fg,
        status_color(TaskStatus::Failed, app.palette)
    );
}

#[test]
fn dashboard_clean_completed_and_applied_tasks_use_success_card_border() {
    let (_temp, root) = temp_root();
    let completed = dashboard_recent_task(&root, "clean completed", TaskStatus::Completed);
    let mut applied = dashboard_recent_task(&root, "clean applied", TaskStatus::Completed);
    mark_recent_task_committed(&mut applied);
    let mut app = test_app(root);
    app.recent_tasks = vec![completed, applied];

    let buffer = render_to_buffer(&mut app, 160, 40);
    let mut cards = app
        .layout
        .main_content_hits
        .iter()
        .filter(|hit| matches!(hit.kind, MainContentHitKind::DashboardCard(_)))
        .cloned()
        .collect::<Vec<_>>();
    cards.sort_by_key(|hit| (hit.area.y, hit.area.x));

    assert_eq!(cards.len(), 2);
    for card in cards {
        assert_eq!(buffer[(card.area.x, card.area.y)].fg, app.palette.success);
    }
    assert!(buffer_to_text(&buffer).contains("COMMITTED"));
}

#[test]
fn dashboard_done_cards_render_below_unfinished_cards_with_heading() {
    let (_temp, root) = temp_root();
    let now = OffsetDateTime::now_utc();
    let created_at = now - time::Duration::hours(1);
    let mut apply_ready_completed =
        dashboard_recent_task(&root, "alpha finished with patch", TaskStatus::Completed);
    set_dashboard_card_sort_times(
        &mut apply_ready_completed,
        Some(now - time::Duration::minutes(2)),
        created_at,
        now,
    );
    let apply_ready_completed_id = apply_ready_completed.metadata.id;
    write_dashboard_final_patch(&apply_ready_completed);
    let mut running = dashboard_recent_task(&root, "beta running", TaskStatus::Running);
    set_dashboard_card_sort_times(&mut running, Some(now), created_at, now);
    let running_id = running.metadata.id;
    let mut applied = dashboard_recent_task(&root, "gamma applied", TaskStatus::Completed);
    set_dashboard_card_sort_times(
        &mut applied,
        Some(now - time::Duration::minutes(3)),
        created_at,
        now,
    );
    let applied_id = applied.metadata.id;
    let mut patchless_completed = dashboard_recent_task(
        &root,
        "epsilon finished without patch",
        TaskStatus::Completed,
    );
    set_dashboard_card_sort_times(
        &mut patchless_completed,
        Some(now - time::Duration::minutes(4)),
        created_at,
        now,
    );
    let patchless_completed_id = patchless_completed.metadata.id;
    let mut failed = dashboard_recent_task(&root, "delta failed", TaskStatus::Failed);
    set_dashboard_card_sort_times(
        &mut failed,
        Some(now - time::Duration::minutes(1)),
        created_at,
        now,
    );
    let failed_id = failed.metadata.id;
    let mut app = test_app(root);
    app.side_panel_visible = false;
    app.recent_tasks = vec![
        apply_ready_completed,
        running,
        applied,
        patchless_completed,
        failed,
    ];

    let buffer = render_to_buffer(&mut app, 220, 34);
    let running_card = main_hit_with_scope(
        &app,
        TaskDetailHitScope::Dashboard,
        |kind| matches!(kind, MainContentHitKind::DashboardCard(TaskCardSelection::Recent(id)) if *id == running_id),
    );
    let failed_card = main_hit_with_scope(
        &app,
        TaskDetailHitScope::Dashboard,
        |kind| matches!(kind, MainContentHitKind::DashboardCard(TaskCardSelection::Recent(id)) if *id == failed_id),
    );
    let apply_ready_completed_card = main_hit_with_scope(
        &app,
        TaskDetailHitScope::Dashboard,
        |kind| matches!(kind, MainContentHitKind::DashboardCard(TaskCardSelection::Recent(id)) if *id == apply_ready_completed_id),
    );
    let applied_card = main_hit_with_scope(
        &app,
        TaskDetailHitScope::Dashboard,
        |kind| matches!(kind, MainContentHitKind::DashboardCard(TaskCardSelection::Recent(id)) if *id == applied_id),
    );
    let patchless_completed_card = main_hit_with_scope(
        &app,
        TaskDetailHitScope::Dashboard,
        |kind| matches!(kind, MainContentHitKind::DashboardCard(TaskCardSelection::Recent(id)) if *id == patchless_completed_id),
    );
    let done_heading = text_position(&buffer, "Done").expect("done heading");

    assert_eq!(running_card.area.y, failed_card.area.y);
    assert!(running_card.area.y < done_heading.1);
    assert!(failed_card.area.y < done_heading.1);
    assert!(apply_ready_completed_card.area.y < done_heading.1);
    assert!(applied_card.area.y > done_heading.1);
    assert!(patchless_completed_card.area.y > done_heading.1);

    let mut cards = app
        .layout
        .main_content_hits
        .iter()
        .filter_map(|hit| match hit.kind {
            MainContentHitKind::DashboardCard(TaskCardSelection::Recent(id))
                if hit.scope == TaskDetailHitScope::Dashboard =>
            {
                Some((hit.area.y, hit.area.x, id))
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    cards.sort_by_key(|(y, x, _)| (*y, *x));
    assert_eq!(
        cards.into_iter().map(|(_, _, id)| id).collect::<Vec<_>>(),
        vec![
            running_id,
            failed_id,
            apply_ready_completed_id,
            applied_id,
            patchless_completed_id,
        ]
    );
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
    app.side_panel_visible = false;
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
    app.side_panel_visible = false;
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
fn dashboard_delivered_metadata_overrides_stale_failed_delivery_item() {
    let AppFixture { workspace, mut app } = AppFixture::new();
    let root = workspace.root.clone();
    app.icon_mode = IconMode::Ascii;
    app.side_panel_visible = false;

    let running = dashboard_recent_task(&root, "alpha running", TaskStatus::Running);
    let running_id = running.metadata.id;
    let mut committed = dashboard_recent_task(&root, "beta committed", TaskStatus::Completed);
    let committed_id = committed.metadata.id;
    mark_recent_task_committed(&mut committed);
    write_dashboard_final_patch(&committed);
    write_task_delivery_queue_item(&root, committed_id, QueueItemStatus::Failed);
    app.refresh_queue();
    app.recent_tasks = vec![running, committed];

    let buffer = render_to_buffer(&mut app, 180, 32);
    let text = buffer_to_text(&buffer);
    let running_card = main_hit_with_scope(
        &app,
        TaskDetailHitScope::Dashboard,
        |kind| matches!(kind, MainContentHitKind::DashboardCard(TaskCardSelection::Recent(id)) if *id == running_id),
    );
    let committed_card = main_hit_with_scope(
        &app,
        TaskDetailHitScope::Dashboard,
        |kind| matches!(kind, MainContentHitKind::DashboardCard(TaskCardSelection::Recent(id)) if *id == committed_id),
    );
    let done_heading = text_position(&buffer, "Done").expect("done heading");

    assert!(!text.contains("QUEUE-BLOCKED"), "{text}");
    assert!(running_card.area.y < done_heading.1);
    assert!(committed_card.area.y > done_heading.1);
}

#[test]
fn dashboard_task_delivery_queue_items_replace_apply_presentation() {
    for (queue_status, workflow_id, label, color) in [
        (
            QueueItemStatus::Pending,
            "queued pending",
            "GIT-QUEUED",
            ThemePalette::default().success,
        ),
        (
            QueueItemStatus::Running,
            "queued running",
            "APPLYING",
            ThemePalette::default().warning,
        ),
        (
            QueueItemStatus::Conflict,
            "queued conflict",
            "QUEUE-BLOCKED",
            ThemePalette::default().error,
        ),
    ] {
        let ChannelAppFixture {
            workspace,
            mut app,
            app_tx,
            log_tx: _,
        } = ChannelAppFixture::new();
        let root = workspace.root.clone();
        app.icon_mode = IconMode::Ascii;
        app.side_panel_visible = false;
        let queued = dashboard_recent_task(&root, workflow_id, TaskStatus::Completed);
        let queued_id = queued.metadata.id;
        write_dashboard_final_patch(&queued);
        let applied = dashboard_recent_task(&root, "already applied", TaskStatus::Completed);
        let applied_id = applied.metadata.id;
        write_task_delivery_queue_item(&root, queued_id, queue_status);
        app.refresh_queue();
        app.recent_tasks = vec![queued, applied];
        app.selected_task_card = Some(TaskCardSelection::Recent(queued_id));

        let buffer = render_to_buffer(&mut app, 180, 32);
        let text = buffer_to_text(&buffer);
        let status = text_position(&buffer, label).expect("queue status label");
        let queued_card = main_hit_with_scope(
            &app,
            TaskDetailHitScope::Dashboard,
            |kind| matches!(kind, MainContentHitKind::DashboardCard(TaskCardSelection::Recent(id)) if *id == queued_id),
        );
        let applied_card = main_hit_with_scope(
            &app,
            TaskDetailHitScope::Dashboard,
            |kind| matches!(kind, MainContentHitKind::DashboardCard(TaskCardSelection::Recent(id)) if *id == applied_id),
        );
        let done_heading = text_position(&buffer, "Done").expect("done heading");

        assert_eq!(buffer[status].fg, color, "{label}");
        assert!(text.contains(" o queue "), "{text}");
        assert!(!text.contains(" p apply "), "{text}");
        assert!(dashboard_action_hit_exists(
            &app,
            TaskCardSelection::Recent(queued_id),
            DashboardCardAction::Queue
        ));
        assert!(!dashboard_action_hit_exists(
            &app,
            TaskCardSelection::Recent(queued_id),
            DashboardCardAction::Apply
        ));
        assert!(queued_card.area.y < done_heading.1, "{label}");
        assert!(applied_card.area.y > done_heading.1, "{label}");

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
    }
}

#[test]
fn dashboard_task_delivery_card_updates_after_lightweight_queue_reload() {
    let AppFixture { workspace, mut app } = AppFixture::git();
    let root = workspace.root.clone();
    app.icon_mode = IconMode::Ascii;
    app.side_panel_visible = false;
    app.queue_worker_active = true;
    app.selected_queue_item = 99;
    let queued = dashboard_recent_task(&root, "lightweight queue", TaskStatus::Completed);
    let queued_id = queued.metadata.id;
    write_dashboard_final_patch(&queued);
    let item = write_task_delivery_queue_item(&root, queued_id, QueueItemStatus::Pending);
    app.refresh_queue();
    app.recent_tasks = vec![queued];

    let queued_text = render_to_text(&mut app, 180, 32);
    assert!(queued_text.contains("GIT-QUEUED"), "{queued_text}");

    update_task_delivery_queue_item_status(&root, item.id, QueueItemStatus::Running);
    app.refresh_queue_lightweight();
    let applying_text = render_to_text(&mut app, 180, 32);
    assert!(app.queue_worker_active);
    assert_eq!(app.selected_queue_item, 0);
    assert!(applying_text.contains("APPLYING"), "{applying_text}");
    assert!(!applying_text.contains("GIT-QUEUED"), "{applying_text}");

    let mut blocked =
        update_task_delivery_queue_item_status(&root, item.id, QueueItemStatus::Conflict);
    blocked.error = Some("apply conflicted".to_owned());
    QueueStore::new(root.clone()).write_item(&blocked).unwrap();
    app.refresh_queue_lightweight();
    let blocked_text = render_to_text(&mut app, 180, 32);
    assert!(blocked_text.contains("QUEUE-BLOCKED"), "{blocked_text}");
    assert!(app.queue_warning.as_deref().is_some_and(|warning| {
        warning.contains("Queue blocked") && warning.contains("apply conflicted")
    }));

    update_task_delivery_queue_item_status(&root, item.id, QueueItemStatus::Succeeded);
    mark_recent_task_committed(&mut app.recent_tasks[0]);
    app.refresh_queue_lightweight();
    let done_text = render_to_text(&mut app, 180, 32);
    assert!(done_text.contains("COMMITTED"), "{done_text}");
    assert!(!done_text.contains("QUEUE-BLOCKED"), "{done_text}");
    assert!(app.queue_warning.is_none());
}

#[test]
fn dashboard_git_queued_task_delivery_does_not_create_queued_section() {
    let AppFixture { workspace, mut app } = AppFixture::new();
    let root = workspace.root.clone();
    app.icon_mode = IconMode::Ascii;
    app.side_panel_visible = false;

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
    let active_heading = text_position(&buffer, "Active").expect("active heading");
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
    assert!(active_heading.1 < pending_delivery_card.area.y);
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
fn dashboard_done_heading_is_shown_for_done_only_cards_and_omitted_without_done_cards() {
    let AppFixture {
        workspace,
        app: mut done_only,
    } = AppFixture::new();
    let root = workspace.root.clone();
    done_only.side_panel_visible = false;
    done_only.recent_tasks = vec![
        dashboard_recent_task(&root, "alpha applied", TaskStatus::Completed),
        dashboard_recent_task(&root, "beta applied", TaskStatus::Completed),
        dashboard_recent_task(&root, "gamma finished", TaskStatus::Completed),
    ];

    let first_done_selection = done_only.dashboard_cards()[0].selection;
    let done_only_buffer = render_to_buffer(&mut done_only, 180, 28);
    let done_heading = text_position(&done_only_buffer, "Done").expect("done heading");
    let first_done_card = main_hit_with_scope(
        &done_only,
        TaskDetailHitScope::Dashboard,
        |kind| {
            matches!(
                kind,
                MainContentHitKind::DashboardCard(selection)
                    if *selection == first_done_selection
            )
        },
    );
    assert!(done_heading.1 < first_done_card.area.y);

    let mut unfinished_only = test_app(root.clone());
    unfinished_only.side_panel_visible = false;
    let apply_ready_completed =
        dashboard_recent_task(&root, "gamma finished", TaskStatus::Completed);
    write_dashboard_final_patch(&apply_ready_completed);
    unfinished_only.recent_tasks = vec![
        dashboard_recent_task(&root, "alpha running", TaskStatus::Running),
        dashboard_recent_task(&root, "beta failed", TaskStatus::Failed),
        apply_ready_completed,
    ];

    let unfinished_only_text = render_to_text(&mut unfinished_only, 180, 28);
    assert!(!unfinished_only_text.contains("Done"));
}

#[test]
fn dashboard_done_heading_is_shown_for_completed_interactive_session() {
    let AppFixture { workspace, mut app } = AppFixture::new();
    let root = workspace.root.clone();
    app.side_panel_visible = false;
    let mut record = InteractiveSessionRecord::new(
        InteractiveHarness::Codex,
        "Completed Codex session".to_owned(),
        root,
        None,
        Vec::new(),
        Vec::new(),
        0,
    );
    record.mark_terminal(InteractiveSessionStatus::Completed);
    let session_id = record.id;
    app.interactive_sessions = vec![record];

    let buffer = render_to_buffer(&mut app, 180, 28);
    let done_heading = text_position(&buffer, "Done").expect("done heading");
    let session_card = main_hit_with_scope(&app, TaskDetailHitScope::Dashboard, |kind| {
        matches!(
            kind,
            MainContentHitKind::DashboardCard(TaskCardSelection::Session(id))
                if *id == session_id
        )
    });

    assert!(done_heading.1 < session_card.area.y);
}

#[test]
fn dashboard_up_down_navigation_skips_done_heading_row() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx,
        log_tx: _,
    } = ChannelAppFixture::new();
    let root = workspace.root.clone();
    app.side_panel_visible = false;
    let now = OffsetDateTime::now_utc();
    let created_at = now - time::Duration::hours(1);
    let mut running = dashboard_recent_task(&root, "alpha running", TaskStatus::Running);
    set_dashboard_card_sort_times(&mut running, Some(now), created_at, now);
    let mut failed = dashboard_recent_task(&root, "beta failed", TaskStatus::Failed);
    set_dashboard_card_sort_times(
        &mut failed,
        Some(now - time::Duration::minutes(1)),
        created_at,
        now,
    );
    let mut completed = dashboard_recent_task(&root, "gamma finished", TaskStatus::Completed);
    set_dashboard_card_sort_times(
        &mut completed,
        Some(now - time::Duration::minutes(2)),
        created_at,
        now,
    );
    let completed_id = completed.metadata.id;
    write_dashboard_final_patch(&completed);
    let mut patchless_completed = dashboard_recent_task(
        &root,
        "epsilon finished without patch",
        TaskStatus::Completed,
    );
    set_dashboard_card_sort_times(
        &mut patchless_completed,
        Some(now - time::Duration::minutes(3)),
        created_at,
        now,
    );
    let patchless_completed_id = patchless_completed.metadata.id;
    let mut applied = dashboard_recent_task(&root, "delta applied", TaskStatus::Completed);
    set_dashboard_card_sort_times(
        &mut applied,
        Some(now - time::Duration::minutes(4)),
        created_at,
        now,
    );
    let applied_id = applied.metadata.id;
    app.recent_tasks = vec![running, failed, completed, patchless_completed, applied];
    app.selected_task_card = Some(TaskCardSelection::Recent(completed_id));

    let buffer = render_to_buffer(&mut app, 90, 80);
    let completed_card = main_hit_with_scope(
        &app,
        TaskDetailHitScope::Dashboard,
        |kind| matches!(kind, MainContentHitKind::DashboardCard(TaskCardSelection::Recent(id)) if *id == completed_id),
    );
    let patchless_completed_card = main_hit_with_scope(
        &app,
        TaskDetailHitScope::Dashboard,
        |kind| matches!(kind, MainContentHitKind::DashboardCard(TaskCardSelection::Recent(id)) if *id == patchless_completed_id),
    );
    let applied_card = main_hit_with_scope(
        &app,
        TaskDetailHitScope::Dashboard,
        |kind| matches!(kind, MainContentHitKind::DashboardCard(TaskCardSelection::Recent(id)) if *id == applied_id),
    );
    let done_heading = text_position(&buffer, "Done").expect("done heading");
    assert!(
        completed_card.area.y < done_heading.1 && done_heading.1 < patchless_completed_card.area.y,
        "expected a non-card heading row between completed and applied cards"
    );
    assert!(applied_card.area.y >= patchless_completed_card.area.y);

    drive_core_tab_key(
        &mut app,
        MainView::Dashboard,
        KeyEvent::new(KeyCode::Down, KeyModifiers::NONE),
        &app_tx,
    );
    assert_eq!(
        app.selected_task_card,
        Some(TaskCardSelection::Recent(patchless_completed_id))
    );

    drive_core_tab_key(
        &mut app,
        MainView::Dashboard,
        KeyEvent::new(KeyCode::Up, KeyModifiers::NONE),
        &app_tx,
    );
    assert_eq!(
        app.selected_task_card,
        Some(TaskCardSelection::Recent(completed_id))
    );
}

#[test]
fn archived_tasks_do_not_use_dashboard_done_grouping() {
    let (_temp, root) = temp_root();
    let old = OffsetDateTime::now_utc() - time::Duration::hours(48);
    let mut completed = dashboard_recent_task(&root, "archive completed", TaskStatus::Completed);
    set_dashboard_card_sort_times(
        &mut completed,
        Some(old + time::Duration::minutes(2)),
        old,
        old + time::Duration::minutes(1),
    );
    let completed_id = completed.metadata.id;
    let mut committed = dashboard_recent_task(&root, "archive committed", TaskStatus::Completed);
    set_dashboard_card_sort_times(
        &mut committed,
        Some(old + time::Duration::minutes(1)),
        old,
        old + time::Duration::minutes(2),
    );
    write_dashboard_final_patch(&committed);
    mark_recent_task_committed(&mut committed);
    committed.metadata.updated_at = old + time::Duration::minutes(2);
    let committed_id = committed.metadata.id;
    let mut app = test_app(root);
    app.side_panel_visible = false;
    app.recent_tasks = vec![committed, completed];
    app.open_core_tab(MainView::ArchivedTasks);

    let text = render_to_text(&mut app, 220, 34);
    let mut cards = app
        .layout
        .main_content_hits
        .iter()
        .filter_map(|hit| match hit.kind {
            MainContentHitKind::DashboardCard(TaskCardSelection::Recent(id))
                if hit.scope == TaskDetailHitScope::ArchivedTasks =>
            {
                Some((hit.area.y, hit.area.x, id))
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    cards.sort_by_key(|(y, x, _)| (*y, *x));

    assert!(!text.contains("Done"));
    assert_eq!(cards.len(), 2);
    assert_eq!(cards[0].2, completed_id);
    assert_eq!(cards[1].2, committed_id);
    assert_eq!(cards[0].0, cards[1].0);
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
fn dashboard_cards_render_compact_columns_and_hitboxes() {
    let AppFixture { workspace, mut app } = AppFixture::new();
    let root = workspace.root.clone();
    app.recent_tasks = (0..6)
        .map(|index| {
            dashboard_recent_task(&root, &format!("grid-task-{index}"), TaskStatus::Completed)
        })
        .collect();

    let buffer = render_to_buffer(&mut app, 180, 34);
    let mut cards = app
        .layout
        .main_content_hits
        .iter()
        .filter(|hit| matches!(hit.kind, MainContentHitKind::DashboardCard(_)))
        .cloned()
        .collect::<Vec<_>>();
    cards.sort_by_key(|hit| (hit.area.y, hit.area.x));

    assert!(cards.len() >= 2);
    assert_eq!(cards[0].area.y, cards[1].area.y);
    assert!(cards[1].area.x > cards[0].area.x);
    assert!(cards[0].area.width >= 28);
    assert!(cards[0].area.width <= 120);
    assert_eq!(buffer[(cards[0].area.x, cards[0].area.y)].symbol(), "┌");
    assert_eq!(
        buffer[(cards[0].area.x + cards[0].area.width - 1, cards[0].area.y)].symbol(),
        "┐"
    );
}

#[test]
fn dashboard_card_width_grows_to_content_cap() {
    let (_temp, root) = temp_root();
    let mut metadata = TaskMetadata::new(
        "wide",
        root.clone(),
        Some(WorkflowInput {
            user_prompt: "wide dashboard card".to_owned(),
            target: root.clone(),
            input: None,
            image_attachments: Vec::new(),
        }),
        TaskKind::Workflow,
        1,
    );
    metadata.status = TaskStatus::Completed;
    metadata.steps = vec![StepTaskMetadata {
        id: "git".to_owned(),
        harness: Some(HarnessKind::FakeCodex),
        mode: StepMode::ReadOnly,
        status: StepStatus::Completed,
        pending_question: None,
        attempts: 1,
        worktree: None,
        artifact: Some("artifacts/git.json".to_owned()),
        patch: None,
        auxiliary_artifacts: Vec::new(),
        warnings: Vec::new(),
        latest_harness_invocation: None,
        usage: crate::artifacts::StepUsageMetrics::default(),
        retry_state: Default::default(),
        error: None,
        accumulated_elapsed_ms: 0,
        started_at: None,
        completed_at: None,
    }];
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    let subject = "界".repeat(80);
    write_json(
        store.artifact_path("git"),
        &serde_json::json!({
            "subject": subject,
            "body": null
        }),
    )
    .unwrap();
    let mut app = test_app(root);
    app.recent_tasks = vec![RecentTask {
        metadata,
        task_dir: store.root().to_path_buf(),
    }];

    render_to_text(&mut app, 180, 24);
    let card = main_hit(&app, |kind| {
        matches!(
            kind,
            MainContentHitKind::DashboardCard(TaskCardSelection::Recent(_))
        )
    });

    assert!(card.area.width < 120);
}

#[test]
fn dashboard_card_title_truncates_to_inner_width_with_ellipsis() {
    let (_temp, root) = temp_root();
    let mut metadata = TaskMetadata::new(
        "wide-title",
        root.clone(),
        Some(WorkflowInput {
            user_prompt: "short prompt".to_owned(),
            target: root.clone(),
            input: None,
            image_attachments: Vec::new(),
        }),
        TaskKind::Workflow,
        1,
    );
    metadata.status = TaskStatus::Completed;
    metadata.steps = vec![StepTaskMetadata {
        id: "git".to_owned(),
        harness: Some(HarnessKind::FakeCodex),
        mode: StepMode::ReadOnly,
        status: StepStatus::Completed,
        pending_question: None,
        attempts: 1,
        worktree: None,
        artifact: Some("artifacts/git.json".to_owned()),
        patch: None,
        auxiliary_artifacts: Vec::new(),
        warnings: Vec::new(),
        latest_harness_invocation: None,
        usage: crate::artifacts::StepUsageMetrics::default(),
        retry_state: Default::default(),
        error: None,
        accumulated_elapsed_ms: 0,
        started_at: None,
        completed_at: None,
    }];
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    let subject =
        "Implement dashboard card title rendering across the available width without shrinking "
            .repeat(3);
    write_json(
        store.artifact_path("git"),
        &serde_json::json!({
            "subject": subject,
            "body": null
        }),
    )
    .unwrap();
    let mut app = test_app(root);
    app.recent_tasks = vec![RecentTask {
        metadata,
        task_dir: store.root().to_path_buf(),
    }];

    let buffer = render_to_buffer(&mut app, 180, 24);
    let card = main_hit(&app, |kind| {
        matches!(
            kind,
            MainContentHitKind::DashboardCard(TaskCardSelection::Recent(_))
        )
    });
    let title_row = buffer_row_text(
        &buffer,
        card.area.y + 1,
        card.area.x + 1,
        card.area.width.saturating_sub(2),
    );

    assert!(card.area.width < 120);
    assert!(title_row.contains("…"));
    assert!(!title_row.contains(&subject));
    assert!(UnicodeWidthStr::width(title_row.trim_end()) <= usize::from(card.area.width - 2));
}

#[test]
fn dashboard_status_row_right_aligns_status_and_truncates_metadata_first() {
    let (_temp, root) = temp_root();
    let mut run = dashboard_recent_task(
        &root,
        "metadata should truncate first",
        TaskStatus::WaitingForUser,
    );
    run.metadata.updated_at = OffsetDateTime::from_unix_timestamp(86_400 * 365).unwrap();
    let task_id = run.metadata.id;
    let mut app = test_app(root);
    app.recent_tasks = vec![run];

    let buffer = render_to_buffer(&mut app, 36, 24);
    let card = main_hit(&app, |kind| {
        matches!(
            kind,
            MainContentHitKind::DashboardCard(TaskCardSelection::Recent(id)) if *id == task_id
        )
    });
    let row = buffer_row_text(
        &buffer,
        card.area.y + 3,
        card.area.x + 1,
        card.area.width.saturating_sub(2),
    );

    assert!(row.trim_end().ends_with("WAITING-FOR-USER"));
    assert!(row.contains('…'));
    assert!(!row.starts_with("  waiting"));
}

#[test]
fn dashboard_card_content_keeps_right_inner_padding_blank() {
    let (_temp, root) = temp_root();
    let mut run = dashboard_recent_task(
        &root,
        &"long dashboard title ".repeat(8),
        TaskStatus::WaitingForUser,
    );
    run.metadata.steps = (0..6)
        .map(|index| StepTaskMetadata {
            id: format!("very_long_step_label_{index}"),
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
            retry_state: Default::default(),
            error: None,
            accumulated_elapsed_ms: 0,
            started_at: None,
            completed_at: None,
        })
        .collect();
    let task_id = run.metadata.id;
    let mut app = test_app(root);
    app.side_panel_visible = false;
    app.icon_mode = IconMode::Ascii;
    app.recent_tasks = vec![run];

    let buffer = render_to_buffer(&mut app, 80, 28);
    let card = main_hit(&app, |kind| {
        matches!(
            kind,
            MainContentHitKind::DashboardCard(TaskCardSelection::Recent(id)) if *id == task_id
        )
    });
    let right_padding_columns = [
        card.area.x + card.area.width - 3,
        card.area.x + card.area.width - 2,
    ];

    for y in [card.area.y + 1, card.area.y + 3, card.area.y + 5] {
        for x in right_padding_columns {
            assert_eq!(
                buffer[(x, y)].symbol(),
                " ",
                "expected blank right padding at ({x}, {y})"
            );
        }
    }

    assert_ne!(
        buffer[(right_padding_columns[0], card.area.y + 2)].symbol(),
        " ",
        "the title separator should remain full-width card chrome"
    );
}

#[test]
fn dashboard_action_hitboxes_stop_before_right_inner_padding() {
    let AppFixture { workspace, mut app } = AppFixture::new();
    let root = workspace.root.clone();
    app.side_panel_visible = false;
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
        retry_state: Default::default(),
        error: None,
        accumulated_elapsed_ms: 0,
        started_at: None,
        completed_at: None,
    }];
    let task_id = run.metadata.id;
    let mut app = test_app(root);
    app.side_panel_visible = false;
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
fn dashboard_arrow_keys_follow_row_major_grid() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx,
        log_tx: _,
    } = ChannelAppFixture::new();
    let root = workspace.root.clone();
    let ids = (0..8).map(|_| uuid::Uuid::new_v4()).collect::<Vec<_>>();
    app.recent_tasks = ids
        .iter()
        .enumerate()
        .map(|(index, id)| {
            let mut run =
                dashboard_recent_task(&root, &format!("nav-task-{index}"), TaskStatus::Completed);
            run.metadata.id = *id;
            run.task_dir = task_root(&root, *id);
            let now = OffsetDateTime::now_utc();
            set_dashboard_card_sort_times(
                &mut run,
                Some(now - time::Duration::minutes(index as i64)),
                now - time::Duration::hours(1),
                now,
            );
            run
        })
        .collect();
    app.selected_task_card = Some(TaskCardSelection::Recent(ids[0]));
    render_to_text(&mut app, 180, 34);
    let columns = app.dashboard_columns;
    assert!(columns >= 2);

    drive_core_tab_key(
        &mut app,
        MainView::Dashboard,
        KeyEvent::new(KeyCode::Right, KeyModifiers::NONE),
        &app_tx,
    );
    assert_eq!(
        app.selected_task_card,
        Some(TaskCardSelection::Recent(ids[1]))
    );

    drive_core_tab_key(
        &mut app,
        MainView::Dashboard,
        KeyEvent::new(KeyCode::Down, KeyModifiers::NONE),
        &app_tx,
    );
    assert_eq!(
        app.selected_task_card,
        Some(TaskCardSelection::Recent(ids[1 + columns]))
    );

    drive_core_tab_key(
        &mut app,
        MainView::Dashboard,
        KeyEvent::new(KeyCode::Left, KeyModifiers::NONE),
        &app_tx,
    );
    assert_eq!(
        app.selected_task_card,
        Some(TaskCardSelection::Recent(ids[columns]))
    );

    drive_core_tab_key(
        &mut app,
        MainView::Dashboard,
        KeyEvent::new(KeyCode::Up, KeyModifiers::NONE),
        &app_tx,
    );
    assert_eq!(
        app.selected_task_card,
        Some(TaskCardSelection::Recent(ids[0]))
    );
}

#[test]
fn dashboard_up_down_navigation_uses_nearest_card_center_in_visual_row() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx,
        log_tx: _,
    } = ChannelAppFixture::new();
    let root = workspace.root.clone();
    app.side_panel_visible = false;
    let ids = (0..7).map(|_| uuid::Uuid::new_v4()).collect::<Vec<_>>();
    app.recent_tasks = ids
        .iter()
        .enumerate()
        .map(|(index, id)| {
            let prompt = if index == 1 {
                "wide dashboard navigation card ".repeat(6)
            } else {
                format!("n{index}")
            };
            let mut run = dashboard_recent_task(&root, &prompt, TaskStatus::Completed);
            run.metadata.id = *id;
            run.task_dir = task_root(&root, *id);
            let now = OffsetDateTime::now_utc();
            set_dashboard_card_sort_times(
                &mut run,
                Some(now - time::Duration::minutes(index as i64)),
                now - time::Duration::hours(1),
                now,
            );
            run
        })
        .collect();
    app.selected_task_card = Some(TaskCardSelection::Recent(ids[1]));

    render_to_text(&mut app, 160, 34);
    let current_row = app.dashboard_card_rows[1];
    let current_center = app.dashboard_card_centers[1];
    let expected_index = app
        .dashboard_card_rows
        .iter()
        .enumerate()
        .filter_map(|(index, row)| {
            (*row == current_row + 1).then_some((
                app.dashboard_card_centers[index].abs_diff(current_center),
                index,
            ))
        })
        .min_by_key(|(distance, _)| *distance)
        .map(|(_, index)| index)
        .expect("nearest card in next visual row");
    let expected = TaskCardSelection::Recent(ids[expected_index]);

    drive_core_tab_key(
        &mut app,
        MainView::Dashboard,
        KeyEvent::new(KeyCode::Down, KeyModifiers::NONE),
        &app_tx,
    );
    assert_eq!(app.selected_task_card, Some(expected));

    drive_core_tab_key(
        &mut app,
        MainView::Dashboard,
        KeyEvent::new(KeyCode::Up, KeyModifiers::NONE),
        &app_tx,
    );
    assert_eq!(
        app.selected_task_card,
        Some(TaskCardSelection::Recent(ids[1]))
    );
}

#[test]
fn dashboard_cleanup_action_uses_trash_icon_and_aligned_hitbox() {
    let AppFixture { workspace, mut app } = AppFixture::new();
    let root = workspace.root.clone();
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
fn dashboard_card_actions_right_align_rendering_and_hitboxes() {
    let (_temp, root) = temp_root();
    let mut run = dashboard_recent_task(&root, "right-aligned-actions", TaskStatus::Completed);
    run.metadata.labels = vec!["review".to_owned()];
    let task_id = run.metadata.id;
    fs::create_dir_all(run.task_dir.join("patches")).unwrap();
    fs::write(run.task_dir.join("patches").join("final.patch"), "diff").unwrap();
    let mut app = test_app(root);
    app.icon_mode = IconMode::Ascii;
    app.recent_tasks = vec![run];

    let buffer = render_to_buffer(&mut app, 120, 28);
    let text = buffer_to_text(&buffer);
    let card = main_hit(&app, |kind| {
        matches!(
            kind,
            MainContentHitKind::DashboardCard(TaskCardSelection::Recent(id)) if *id == task_id
        )
    });
    let cleanup = main_hit(&app, |kind| {
        matches!(
            kind,
            MainContentHitKind::DashboardAction {
                selection: TaskCardSelection::Recent(id),
                action: DashboardCardAction::Cleanup,
            } if *id == task_id
        )
    });
    let content_x = card.area.x + 1;
    let inner_width = card.area.width.saturating_sub(2);
    let content_width = inner_width.saturating_sub(2);
    let row = buffer_row_text(&buffer, cleanup.area.y, content_x, inner_width);
    let apply_x = row.find(" p apply ").expect("apply action");
    let cleanup_x = row.find(" c clean ").expect("cleanup action");
    let action_hit_texts = app
        .layout
        .main_content_hits
        .iter()
        .filter_map(|hit| match hit.kind {
            MainContentHitKind::DashboardAction {
                selection: TaskCardSelection::Recent(id),
                ..
            } if id == task_id => Some(buffer_row_text(
                &buffer,
                hit.area.y,
                hit.area.x,
                hit.area.width,
            )),
            _ => None,
        })
        .collect::<Vec<_>>();

    assert!(text.contains("#review"));
    assert!(!row.contains(" l label "));
    assert!(!action_hit_texts.is_empty());
    assert!(
        action_hit_texts
            .iter()
            .all(|hit_text| !hit_text.contains("label"))
    );
    assert!(apply_x < cleanup_x);
    assert_eq!(cleanup_x + " c clean ".len(), usize::from(content_width));
    assert_eq!(
        cleanup.area.x.saturating_add(cleanup.area.width),
        content_x.saturating_add(content_width)
    );

    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        cleanup.area.x + cleanup.area.width - 1,
        cleanup.area.y,
    ));
    assert!(matches!(
        app.confirmation.as_ref().map(|(_, action)| action),
        Some(ConfirmAction::CleanupSelected { task_id: id }) if *id == task_id
    ));
}

#[test]
fn dashboard_active_waiting_task_card_shows_resume_action() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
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
    app.dismissed_user_questions
        .insert(UserQuestionKey::question(task_id, "plan"));
    app.open_core_tab(MainView::Dashboard);

    let text = render_to_text(&mut app, 110, 24);

    assert!(text.contains("resume"));
    assert!(app.layout.main_content_hits.iter().any(|hit| matches!(
        hit.kind,
        MainContentHitKind::DashboardAction {
            selection: TaskCardSelection::Active(key),
            action: DashboardCardAction::Resume
        } if key == task_key
    )));
}

#[test]
fn dashboard_active_reworkable_blocked_task_card_shows_resume_and_clean_actions() {
    let (_temp, root) = temp_root();
    let run = reworkable_git_conflict_blocked_task(&root);
    let mut app = test_app(root);
    app.icon_mode = IconMode::Ascii;
    app.recent_tasks = vec![run.clone()];
    let task_key =
        insert_scheduler_task(&mut app, &run, super::scheduler::ActiveTaskPhase::Running);
    app.selected_task_card = Some(TaskCardSelection::Active(task_key));
    app.open_core_tab(MainView::Dashboard);

    let text = render_to_text(&mut app, 130, 24);

    assert!(text.contains("resume"));
    assert!(text.contains("clean"));
    assert!(dashboard_action_hit_exists(
        &app,
        TaskCardSelection::Active(task_key),
        DashboardCardAction::Resume
    ));
    assert!(dashboard_action_hit_exists(
        &app,
        TaskCardSelection::Active(task_key),
        DashboardCardAction::Cleanup
    ));
    assert!(!dashboard_action_hit_exists(
        &app,
        TaskCardSelection::Active(task_key),
        DashboardCardAction::Abort
    ));

    let mut actions = app
        .layout
        .main_content_hits
        .iter()
        .filter_map(|hit| match hit.kind {
            MainContentHitKind::DashboardAction {
                selection: TaskCardSelection::Active(key),
                action,
            } if key == task_key => Some((hit.area.y, hit.area.x, action)),
            _ => None,
        })
        .collect::<Vec<_>>();
    actions.sort_by_key(|(y, x, _)| (*y, *x));
    assert_eq!(
        actions.first().map(|(_, _, action)| *action),
        Some(DashboardCardAction::Resume)
    );
}

#[test]
fn dashboard_active_generic_blocked_task_card_shows_clean_only() {
    let (_temp, root) = temp_root();
    let run = dashboard_recent_task(&root, "generic active blocked", TaskStatus::Blocked);
    let mut app = test_app(root);
    app.icon_mode = IconMode::Ascii;
    app.recent_tasks = vec![run.clone()];
    let task_key =
        insert_scheduler_task(&mut app, &run, super::scheduler::ActiveTaskPhase::Running);
    app.selected_task_card = Some(TaskCardSelection::Active(task_key));
    app.open_core_tab(MainView::Dashboard);

    let text = render_to_text(&mut app, 130, 24);

    assert!(text.contains("clean"));
    assert!(dashboard_action_hit_exists(
        &app,
        TaskCardSelection::Active(task_key),
        DashboardCardAction::Cleanup
    ));
    assert!(!dashboard_action_hit_exists(
        &app,
        TaskCardSelection::Active(task_key),
        DashboardCardAction::Abort
    ));
    assert!(!dashboard_action_hit_exists(
        &app,
        TaskCardSelection::Active(task_key),
        DashboardCardAction::Resume
    ));
}

#[test]
fn dashboard_active_blocked_cleanup_resolves_task_id_and_clears_stale_active() {
    let (_temp, root) = temp_root();
    let run = reworkable_checks_blocked_task(&root);
    let task_id = run.metadata.id;
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    app.icon_mode = IconMode::Ascii;
    app.recent_tasks = vec![run.clone()];
    let task_key =
        insert_scheduler_task(&mut app, &run, super::scheduler::ActiveTaskPhase::Running);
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
fn dashboard_active_blocked_resume_clears_stale_active_and_enqueues_resume() {
    let (_temp, root) = temp_root();
    let run = reworkable_git_conflict_blocked_task(&root);
    let task_id = run.metadata.id;
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    app.icon_mode = IconMode::Ascii;
    app.max_active_tasks = 0;
    app.recent_tasks = vec![run.clone()];
    let stale_key =
        insert_scheduler_task(&mut app, &run, super::scheduler::ActiveTaskPhase::Running);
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
                && active.phase == super::scheduler::ActiveTaskPhase::Queued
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
fn dashboard_visible_recent_waiting_dialog_hides_only_owner_resume_action() {
    for (presentation, label) in [
        (UserQuestionPresentation::Question, "question"),
        (
            UserQuestionPresentation::Checkpoint {
                step: "gate".to_owned(),
            },
            "checkpoint",
        ),
        (
            UserQuestionPresentation::PlanApproval {
                plan_step: "plan".to_owned(),
            },
            "plan",
        ),
        (
            UserQuestionPresentation::ReviewApproval {
                review_step: "review".to_owned(),
            },
            "review",
        ),
        (
            UserQuestionPresentation::Failure {
                step: "approval".to_owned(),
            },
            "failure",
        ),
        (
            UserQuestionPresentation::GitConflictResolution {
                step: "git".to_owned(),
            },
            "conflict",
        ),
    ] {
        let (_temp, root) = temp_root();
        let owner = waiting_question_task_with_id(
            &root,
            None,
            label,
            "approval",
            "Visible waiting dialog?",
            presentation,
            OffsetDateTime::UNIX_EPOCH + time::Duration::days(2),
        );
        let owner_id = owner.metadata.id;
        let other = waiting_question_task_with_id(
            &root,
            None,
            "other",
            "ask",
            "Other waiting dialog?",
            UserQuestionPresentation::Question,
            OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
        );
        let other_id = other.metadata.id;
        let mut app = test_app(root);
        app.recent_tasks = vec![owner, other];
        app.selected_task_card = Some(TaskCardSelection::Recent(owner_id));

        render_to_text(&mut app, 140, 34);

        assert_eq!(
            app.visible_dashboard_user_question_dialog_owner(),
            Some(TaskCardSelection::Recent(owner_id)),
            "{label}"
        );
        assert!(
            !dashboard_action_hit_exists(
                &app,
                TaskCardSelection::Recent(owner_id),
                DashboardCardAction::Resume
            ),
            "{label}"
        );
        assert!(
            dashboard_action_hit_exists(
                &app,
                TaskCardSelection::Recent(other_id),
                DashboardCardAction::Resume
            ),
            "{label}"
        );
        assert!(
            dashboard_action_hit_exists(
                &app,
                TaskCardSelection::Recent(owner_id),
                DashboardCardAction::Cleanup
            ),
            "{label}"
        );
    }
}

#[test]
fn dashboard_visible_active_live_question_hides_resume_action() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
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
    let checks = reworkable_checks_blocked_task(&root);
    let checks_id = checks.metadata.id;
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
        checks,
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
        } if id == checks_id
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
fn task_step_executor_label_uses_graph_step_kind_over_legacy_harness_metadata() {
    let (_temp, root) = temp_root();
    let checks = reworkable_checks_blocked_task(&root);

    assert_eq!(
        task_step_executor_label(&checks, checks.metadata.step("implement").unwrap()),
        "FakeCodex"
    );
    assert_eq!(
        task_step_executor_label(&checks, checks.metadata.step("checks").unwrap()),
        "Tool"
    );

    use crate::workflows::types::{GateResult, Step};
    let ask = Step::ask_user::<GateResult>("confirm", "Continue?", Vec::new()).unwrap();
    let graph = WorkflowGraph::new(vec![ask]).unwrap();
    let mut metadata = TaskMetadata::new("ask", root.clone(), None, TaskKind::Workflow, 1);
    metadata.graph = Some(graph);
    metadata.steps = vec![StepTaskMetadata {
        id: "confirm".to_owned(),
        harness: Some(HarnessKind::Codex),
        mode: StepMode::ReadOnly,
        status: StepStatus::WaitingForUser,
        pending_question: None,
        attempts: 1,
        worktree: None,
        artifact: None,
        patch: None,
        auxiliary_artifacts: Vec::new(),
        warnings: Vec::new(),
        latest_harness_invocation: None,
        usage: crate::artifacts::StepUsageMetrics::default(),
        retry_state: Default::default(),
        error: None,
        accumulated_elapsed_ms: 0,
        started_at: None,
        completed_at: None,
    }];
    let ask_run = RecentTask {
        task_dir: root,
        metadata,
    };

    assert_eq!(
        task_step_executor_label(&ask_run, ask_run.metadata.step("confirm").unwrap()),
        "User input"
    );
}

#[test]
fn dashboard_step_output_click_opens_output_artifacts_for_step() {
    let (_temp, root) = temp_root();
    let run = reworkable_checks_blocked_task(&root);
    let task_id = run.metadata.id;
    let mut app = test_app(root);
    app.icon_mode = IconMode::Ascii;
    app.recent_tasks = vec![run];
    app.open_core_tab(MainView::Dashboard);
    render_to_text(&mut app, 130, 28);
    let checks_hit = main_hit(&app, |kind| {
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
        checks_hit.area.x,
        checks_hit.area.y,
    ));
    render_to_text(&mut app, 170, 24);

    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Task(tab))
            if tab.task_id == task_id
                && tab.output_focus == TaskOutputFocus::Content
    ));
}

#[test]
fn dashboard_no_output_step_click_opens_default_task_output() {
    let (_temp, root) = temp_root();
    let mut metadata = TaskMetadata::new("mixed output", root.clone(), None, TaskKind::Workflow, 1);
    mark_legacy_task_metadata(&mut metadata);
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
            retry_state: Default::default(),
            error: None,
            accumulated_elapsed_ms: 0,
            started_at: None,
            completed_at: None,
        },
    ];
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

    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Task(tab))
            if tab.task_id == task_id
                && tab.expanded_output_steps.contains("plan")
                && !tab.expanded_output_steps.contains("review")
                && tab.selected_output == 1
                && tab.output_focus == TaskOutputFocus::Content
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
            retry_state: Default::default(),
            error: None,
            accumulated_elapsed_ms: 0,
            started_at: None,
            completed_at: None,
        })
        .collect();
    let mut app = test_app(root);
    app.side_panel_visible = false;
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
    let run = reworkable_checks_blocked_task(&root);
    let task_id = run.metadata.id;
    let mut app = test_app(root);
    app.icon_mode = IconMode::Ascii;
    app.recent_tasks = vec![run];
    app.open_core_tab(MainView::Dashboard);
    render_to_text(&mut app, 130, 28);
    let checks_hit = main_hit(&app, |kind| {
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
            checks_hit.area.x,
            checks_hit.area.y,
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
fn task_display_name_uses_prompt_plan_then_commit_priority() {
    assert_eq!(
        composed_task_display_name("Implement dashboard cards", None, None),
        "Implement dashboard cards"
    );
    assert_eq!(
        composed_task_display_name(
            "Implement dashboard cards",
            Some("Dashboard Task Cards"),
            None,
        ),
        "Dashboard Task Cards"
    );
    assert_eq!(
        composed_task_display_name(
            "Implement dashboard cards",
            Some("Dashboard Task Cards"),
            Some("Render dashboard task cards"),
        ),
        "Render dashboard task cards"
    );
    assert_eq!(
        composed_task_display_name(
            "Implement dashboard cards",
            Some("Dashboard Task Cards"),
            Some("\x1b[1;40H"),
        ),
        "untitled"
    );
}

#[test]
fn task_status_presentation_is_single_sourced() {
    let palette = ThemePalette::default();
    for (status, label, tone, color) in [
        (
            TaskStatus::Backlog,
            "backlog",
            FooterTone::Warning,
            palette.warning,
        ),
        (
            TaskStatus::Running,
            "running",
            FooterTone::Warning,
            palette.warning,
        ),
        (
            TaskStatus::WaitingForDependencies,
            "waiting-for-dependencies",
            FooterTone::Warning,
            palette.warning,
        ),
        (
            TaskStatus::WaitingForUser,
            "waiting-for-user",
            FooterTone::Warning,
            palette.warning,
        ),
        (
            TaskStatus::Blocked,
            "blocked",
            FooterTone::Error,
            palette.error,
        ),
        (
            TaskStatus::Stopped,
            "stopped",
            FooterTone::Error,
            palette.error,
        ),
        (
            TaskStatus::Failed,
            "failed",
            FooterTone::Error,
            palette.error,
        ),
        (
            TaskStatus::Completed,
            "completed",
            FooterTone::Success,
            palette.success,
        ),
        (
            TaskStatus::Queued,
            "queued",
            FooterTone::Success,
            palette.success,
        ),
    ] {
        assert_eq!(task_status_label(status), label);
        assert_eq!(task_status_tone(status), tone);
        assert_eq!(status_color(status, palette), color);
    }
}

#[test]
fn task_label_spans_use_configured_colors_and_muted_unknowns() {
    let palette = ThemePalette::default();
    let definitions = vec![crate::labels::ConfiguredLabel {
        name: "review".to_owned(),
        color: Color::Yellow,
    }];
    let labels = vec!["Review".to_owned(), "unknown".to_owned()];

    let spans = task_label_spans(&labels, &definitions, palette);

    assert_eq!(spans[0].content.as_ref(), "#Review");
    assert_eq!(spans[0].style.fg, Some(Color::Yellow));
    assert!(spans[0].style.add_modifier.contains(Modifier::BOLD));
    assert_eq!(spans[2].content.as_ref(), "#unknown");
    assert_eq!(spans[2].style.fg, Some(palette.muted));
}

#[test]
fn task_label_editor_saves_active_task_labels_and_reports_errors() {
    let (_temp, root) = temp_root();
    let run = dashboard_recent_task(&root, "label edit", TaskStatus::Running);
    let task_id = run.metadata.id;
    ArtifactStore::create(&root, &run.metadata).unwrap();
    let mut app = test_app(root.clone());
    let (task_key, _) = seed_active_task_tab(&mut app, "label edit");
    attach_active_task_tab_to_recent_task(&mut app, task_key, run);

    app.open_label_editor_for_task_selection(TaskCardSelection::Active(task_key));
    assert!(app.task_label_editor.is_some());
    app.handle_paste("review, blocked Review").unwrap();
    app.handle_task_label_editor_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));

    assert!(app.task_label_editor.is_none());
    let metadata: TaskMetadata = read_json(task_metadata_path(&task_root(&root, task_id))).unwrap();
    assert_eq!(metadata.labels, vec!["review", "blocked"]);
    assert_eq!(
        app.recent_tasks[0].metadata.labels,
        vec!["review", "blocked"]
    );
    assert_eq!(
        app.status_message.as_deref(),
        Some(format!("task {task_id} labels: #review #blocked").as_str())
    );

    app.open_task_label_editor(task_id);
    if let Some(editor) = app.task_label_editor.as_mut() {
        editor.edit.text = "bad=value".to_owned();
        editor.edit.cursor = editor.edit.text.len();
    }
    app.handle_task_label_editor_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));

    assert!(app.task_label_editor.is_some());
    assert!(app.error_message.as_deref().unwrap().contains("equals"));
    app.handle_task_label_editor_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
    assert!(app.task_label_editor.is_none());
    let metadata: TaskMetadata = read_json(task_metadata_path(&task_root(&root, task_id))).unwrap();
    assert_eq!(metadata.labels, vec!["review", "blocked"]);
}

#[test]
fn step_status_colors_use_shared_status_color_roles() {
    let palette = ThemePalette::default();
    for (status, color) in [
        (StepStatus::Pending, palette.warning),
        (StepStatus::Running, palette.warning),
        (StepStatus::Completed, palette.success),
        (StepStatus::Failed, palette.error),
        (StepStatus::Skipped, palette.skipped),
    ] {
        assert_eq!(step_color(status, palette), color);
    }
}

#[test]
fn run_timestamp_format_drops_fractional_seconds() {
    let timestamp = OffsetDateTime::from_unix_timestamp(1)
        .unwrap()
        .replace_nanosecond(987_654_321)
        .unwrap();

    let formatted = format_time(timestamp);

    assert_eq!(formatted, "1970-01-01T00:00:01");
    assert!(!formatted.contains('.'));
    assert!(!formatted.contains("+00:00"));
}

#[test]
fn dashboard_g_no_longer_opens_git_diff() {
    let (_temp, root) = temp_git_root();
    fs::write(root.join("tracked.txt"), "changed\n").unwrap();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.focus_pane = FocusPane::Main;

    app.handle_key(
        KeyEvent::new(KeyCode::Char('g'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert!(
        app.tabs
            .iter()
            .all(|tab| !matches!(tab.kind, MainTabKind::GitDiff(_)))
    );
}

#[test]
fn dashboard_d_still_opens_doctor() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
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
