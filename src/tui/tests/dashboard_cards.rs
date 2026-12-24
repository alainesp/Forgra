use super::*;

#[test]
fn dashboard_and_archived_tasks_fold_subtask_children_into_parent_card() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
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
    assert!(text.contains("2/3"), "{text}");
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
    assert!(archived_text.contains("3/3"), "{archived_text}");
}

#[test]
fn dashboard_folded_stale_subtask_parent_with_running_child_uses_child_for_active_card() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    app.set_side_panel_visible(false);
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
        super::super::scheduler::ActiveTaskPhase::Running,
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
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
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
        text.contains(&format!("{}  0s  ~$5.25", short_task_id(second_id))),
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
        archived_text.contains(&format!("{}  0s  ~$5.25", short_task_id(second_id))),
        "{archived_text}"
    );
}

#[test]
fn dashboard_parent_card_keyboard_abort_targets_current_active_child() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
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
fn dashboard_cards_hide_backlog_status_items() {
    let (_temp, root) = temp_root();
    let item = add_backlog_item(
        &root,
        "Backlog-only dashboard item".to_owned(),
        "ask".to_owned(),
        Vec::new(),
        &[],
    )
    .unwrap();
    let app = test_app(root);

    assert!(
        app.backlog_items
            .iter()
            .any(|backlog| backlog.id == item.id)
    );
    assert!(
        app.recent_tasks.iter().any(|run| {
            run.metadata.id == item.id && run.metadata.status == TaskStatus::Backlog
        })
    );
    assert!(!dashboard_card_recent_ids(&app.dashboard_cards()).contains(&item.id));
}

#[test]
fn dashboard_cards_sort_within_groups_by_first_step_started_at() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    app.set_side_panel_visible(false);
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
    set_dashboard_card_completion_time(&mut completed, now - time::Duration::hours(4));
    let completed_id = completed.metadata.id;

    let mut applied =
        dashboard_recent_task(&root, "applied newer done start", TaskStatus::Completed);
    set_dashboard_card_sort_times(
        &mut applied,
        Some(now - time::Duration::hours(2)),
        created_at,
        now - time::Duration::hours(5),
    );
    set_dashboard_card_completion_time(&mut applied, now - time::Duration::hours(2));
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
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    app.set_side_panel_visible(false);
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
fn dashboard_done_cards_sort_by_finish_time_and_delivery() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    app.set_side_panel_visible(false);
    app.dashboard_max_age_hours = 0;
    app.dashboard_max_age_hours_config = Some(0);
    let now = OffsetDateTime::now_utc();
    let created_at = now - time::Duration::hours(10);

    let mut old_start_recent_finish =
        dashboard_recent_task(&root, "old start recent finish", TaskStatus::Completed);
    set_dashboard_card_sort_times(
        &mut old_start_recent_finish,
        Some(now - time::Duration::hours(5)),
        created_at,
        now - time::Duration::hours(5),
    );
    set_dashboard_card_completion_time(
        &mut old_start_recent_finish,
        now - time::Duration::hours(1),
    );
    let old_start_id = old_start_recent_finish.metadata.id;

    let mut new_start_old_finish =
        dashboard_recent_task(&root, "new start old finish", TaskStatus::Completed);
    set_dashboard_card_sort_times(
        &mut new_start_old_finish,
        Some(now - time::Duration::minutes(30)),
        created_at,
        now - time::Duration::hours(3),
    );
    set_dashboard_card_completion_time(&mut new_start_old_finish, now - time::Duration::hours(3));
    let new_start_id = new_start_old_finish.metadata.id;

    let mut multi_step = dashboard_recent_task(&root, "multi step finish", TaskStatus::Completed);
    set_dashboard_card_sort_times(
        &mut multi_step,
        Some(now - time::Duration::minutes(20)),
        created_at,
        now - time::Duration::hours(6),
    );
    let mut later_step = multi_step.metadata.steps[0].clone();
    later_step.id = "later".to_owned();
    multi_step.metadata.steps[0].completed_at = Some(now - time::Duration::hours(6));
    later_step.completed_at = Some(now - time::Duration::minutes(150));
    multi_step.metadata.steps.push(later_step);
    multi_step.metadata.step_executions.clear();
    let multi_step_id = multi_step.metadata.id;

    let mut delayed_delivery =
        dashboard_recent_task(&root, "delayed delivery", TaskStatus::Completed);
    set_dashboard_card_sort_times(
        &mut delayed_delivery,
        Some(now - time::Duration::hours(2)),
        created_at,
        now - time::Duration::hours(4),
    );
    set_dashboard_card_completion_time(&mut delayed_delivery, now - time::Duration::hours(4));
    mark_recent_task_committed_at(&mut delayed_delivery, now - time::Duration::minutes(20));
    let delayed_delivery_id = delayed_delivery.metadata.id;

    let mut pull_request =
        dashboard_recent_task(&root, "pull request delivery", TaskStatus::Completed);
    set_dashboard_card_sort_times(
        &mut pull_request,
        Some(now - time::Duration::minutes(90)),
        created_at,
        now - time::Duration::hours(5),
    );
    set_dashboard_card_completion_time(&mut pull_request, now - time::Duration::hours(5));
    mark_recent_task_committed_at(&mut pull_request, now - time::Duration::minutes(15));
    mark_recent_task_pr_created_at(&mut pull_request, now - time::Duration::minutes(10));
    let pull_request_id = pull_request.metadata.id;

    app.recent_tasks = vec![
        old_start_recent_finish,
        new_start_old_finish,
        multi_step,
        delayed_delivery,
        pull_request,
    ];
    render_to_text(&mut app, 240, 80);

    assert_eq!(
        dashboard_card_ids_in_visual_order(&app, TaskDetailHitScope::Dashboard),
        vec![
            pull_request_id,
            delayed_delivery_id,
            old_start_id,
            multi_step_id,
            new_start_id,
        ]
    );
}

#[test]
fn dashboard_done_cards_use_folded_group_delivery_or_latest_child_completion() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    app.set_side_panel_visible(false);
    app.dashboard_max_age_hours = 0;
    app.dashboard_max_age_hours_config = Some(0);
    let now = OffsetDateTime::now_utc();
    let created_at = now - time::Duration::hours(10);

    let (mut parent, mut first, mut second) = dashboard_subtask_group_tasks(
        &root,
        TaskStatus::Completed,
        TaskStatus::Completed,
        TaskStatus::Completed,
    );
    parent.metadata.created_at = created_at;
    parent.metadata.updated_at = now - time::Duration::hours(5);
    first.metadata.created_at = created_at;
    first.metadata.updated_at = now - time::Duration::hours(4);
    set_dashboard_card_sort_times(
        &mut first,
        Some(now - time::Duration::hours(7)),
        created_at,
        now - time::Duration::hours(4),
    );
    set_dashboard_card_completion_time(&mut first, now - time::Duration::hours(4));
    second.metadata.created_at = created_at;
    second.metadata.updated_at = now - time::Duration::minutes(30);
    set_dashboard_card_sort_times(
        &mut second,
        Some(now - time::Duration::hours(6)),
        created_at,
        now - time::Duration::minutes(30),
    );
    set_dashboard_card_completion_time(&mut second, now - time::Duration::minutes(30));
    let parent_id = parent.metadata.id;

    let mut regular = dashboard_recent_task(&root, "regular workflow", TaskStatus::Completed);
    set_dashboard_card_sort_times(
        &mut regular,
        Some(now - time::Duration::minutes(20)),
        created_at,
        now - time::Duration::hours(1),
    );
    set_dashboard_card_completion_time(&mut regular, now - time::Duration::hours(1));
    let regular_id = regular.metadata.id;

    app.recent_tasks = vec![regular, parent, first, second];
    render_to_text(&mut app, 220, 50);
    assert_eq!(
        dashboard_card_ids_in_visual_order(&app, TaskDetailHitScope::Dashboard),
        vec![parent_id, regular_id]
    );

    let group = app
        .recent_tasks
        .iter_mut()
        .find(|run| run.metadata.id == parent_id)
        .unwrap();
    group.metadata.git_commit = Some(TaskGitCommit {
        sha: "1111111111111111111111111111111111111111".to_owned(),
        subject: Some("deliver group".to_owned()),
        branch: None,
        committed_at: now - time::Duration::hours(2),
    });
    render_to_text(&mut app, 220, 50);
    assert_eq!(
        dashboard_card_ids_in_visual_order(&app, TaskDetailHitScope::Dashboard),
        vec![regular_id, parent_id]
    );
}

#[test]
fn dashboard_done_cards_mix_workflows_and_standalone_chats() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    app.set_side_panel_visible(false);
    app.dashboard_max_age_hours = 0;
    app.dashboard_max_age_hours_config = Some(0);
    let now = OffsetDateTime::now_utc();
    let created_at = now - time::Duration::hours(10);

    let mut workflow = dashboard_recent_task(&root, "workflow finish", TaskStatus::Completed);
    set_dashboard_card_sort_times(
        &mut workflow,
        Some(now - time::Duration::hours(5)),
        created_at,
        now - time::Duration::hours(2),
    );
    set_dashboard_card_completion_time(&mut workflow, now - time::Duration::hours(2));
    let workflow_id = workflow.metadata.id;

    let older_chat = completed_dashboard_session(
        &root,
        "Older chat",
        now - time::Duration::hours(4),
        now - time::Duration::hours(1),
    );
    let newer_chat = completed_dashboard_session(
        &root,
        "Newer chat",
        now - time::Duration::hours(6),
        now - time::Duration::minutes(30),
    );
    let failed_chat = {
        let mut record = InteractiveSessionRecord::new(
            InteractiveHarness::Codex,
            "Failed chat".to_owned(),
            root.clone(),
            None,
            Vec::new(),
            Vec::new(),
            0,
        );
        record.mark_terminal(InteractiveSessionStatus::Failed);
        record
    };
    let failed_id = failed_chat.id;

    app.recent_tasks = vec![workflow];
    app.interactive_sessions = vec![older_chat.clone(), newer_chat.clone(), failed_chat];
    render_to_text(&mut app, 220, 60);

    assert_eq!(
        dashboard_card_selections_in_visual_order(&app, TaskDetailHitScope::Dashboard),
        vec![
            TaskCardSelection::Session(failed_id),
            TaskCardSelection::Session(newer_chat.id),
            TaskCardSelection::Session(older_chat.id),
            TaskCardSelection::Recent(workflow_id),
        ]
    );
}

#[test]
fn dashboard_ask_done_cards_use_latest_terminal_reply_and_workflow_completion() {
    let (_temp, root) = temp_root();
    let now = OffsetDateTime::now_utc();
    let created_at = now - time::Duration::hours(10);
    let workflow_completed_at = now - time::Duration::hours(5);
    let (ask_id, _) = write_completed_ask_task(&root, "ask", "Question", "Answer");
    let store = ArtifactStore::open(&root, ask_id).unwrap();
    let mut metadata = store.read_metadata().unwrap();
    metadata.created_at = created_at;
    metadata.updated_at = workflow_completed_at;
    for step in &mut metadata.steps {
        step.started_at = Some(created_at);
        step.completed_at = Some(workflow_completed_at);
    }
    for execution in &mut metadata.step_executions {
        execution.started_at = created_at;
        execution.completed_at = Some(workflow_completed_at);
    }
    store.replace_metadata(&metadata).unwrap();

    let mut app = test_app(root.clone());
    app.set_side_panel_visible(false);
    app.dashboard_max_age_hours = 0;
    app.dashboard_max_age_hours_config = Some(0);

    let mut failed_conversation = dashboard_ask_conversation(
        &root,
        ask_id,
        InteractiveSessionStatus::Failed,
        now - time::Duration::hours(2),
    );
    push_dashboard_ask_reply(
        &mut failed_conversation,
        InteractiveSessionTurnStatus::Failed,
        now - time::Duration::hours(2),
    );
    let mut stopped_conversation = dashboard_ask_conversation(
        &root,
        ask_id,
        InteractiveSessionStatus::Killed,
        now - time::Duration::hours(3),
    );
    push_dashboard_ask_reply(
        &mut stopped_conversation,
        InteractiveSessionTurnStatus::Killed,
        now - time::Duration::hours(3),
    );
    app.interactive_sessions = vec![failed_conversation, stopped_conversation];

    let mut regular = dashboard_recent_task(&root, "regular workflow", TaskStatus::Completed);
    set_dashboard_card_sort_times(
        &mut regular,
        Some(now - time::Duration::hours(3)),
        created_at,
        now - time::Duration::hours(1),
    );
    set_dashboard_card_completion_time(&mut regular, now - time::Duration::hours(1));
    let regular_id = regular.metadata.id;
    let mut sentinel = dashboard_recent_task(&root, "sentinel workflow", TaskStatus::Completed);
    set_dashboard_card_sort_times(
        &mut sentinel,
        Some(now - time::Duration::hours(2)),
        created_at,
        now - time::Duration::minutes(15),
    );
    set_dashboard_card_completion_time(&mut sentinel, now - time::Duration::minutes(15));
    let sentinel_id = sentinel.metadata.id;
    app.recent_tasks.push(regular);
    app.recent_tasks.push(sentinel);

    render_to_text(&mut app, 220, 70);
    assert_eq!(
        dashboard_card_ids_in_visual_order(&app, TaskDetailHitScope::Dashboard),
        vec![sentinel_id, regular_id, ask_id]
    );

    push_dashboard_ask_reply(
        &mut app.interactive_sessions[1],
        InteractiveSessionTurnStatus::Killed,
        now - time::Duration::minutes(30),
    );
    render_to_text(&mut app, 220, 70);
    assert_eq!(
        dashboard_card_ids_in_visual_order(&app, TaskDetailHitScope::Dashboard),
        vec![sentinel_id, ask_id, regular_id]
    );

    let mut opened =
        dashboard_ask_conversation(&root, ask_id, InteractiveSessionStatus::Completed, now);
    opened.completed_at = Some(now);
    app.interactive_sessions.push(opened);
    render_to_text(&mut app, 220, 70);
    assert_eq!(
        dashboard_card_ids_in_visual_order(&app, TaskDetailHitScope::Dashboard),
        vec![sentinel_id, ask_id, regular_id]
    );

    let ask = app
        .recent_tasks
        .iter_mut()
        .find(|run| run.metadata.id == ask_id)
        .unwrap();
    for step in &mut ask.metadata.steps {
        step.completed_at = Some(now - time::Duration::minutes(5));
    }
    for execution in &mut ask.metadata.step_executions {
        execution.completed_at = Some(now - time::Duration::minutes(5));
    }
    render_to_text(&mut app, 220, 70);
    assert_eq!(
        dashboard_card_ids_in_visual_order(&app, TaskDetailHitScope::Dashboard),
        vec![ask_id, sentinel_id, regular_id]
    );
}

#[test]
fn dashboard_done_cards_fall_back_to_updated_at_and_break_ties_deterministically() {
    let (_temp, root) = temp_root();
    let now = OffsetDateTime::now_utc();
    let created_at = now - time::Duration::hours(10);

    let mut app = test_app(root.clone());
    app.set_side_panel_visible(false);
    app.dashboard_max_age_hours = 0;
    app.dashboard_max_age_hours_config = Some(0);

    let mut fallback = dashboard_recent_task(&root, "fallback workflow", TaskStatus::Completed);
    set_dashboard_card_sort_times(
        &mut fallback,
        Some(now - time::Duration::hours(10)),
        created_at,
        now - time::Duration::hours(3),
    );
    fallback.metadata.steps[0].completed_at = None;
    fallback.metadata.step_executions.clear();
    let fallback_id = fallback.metadata.id;

    let mut explicit = dashboard_recent_task(&root, "explicit workflow", TaskStatus::Completed);
    set_dashboard_card_sort_times(
        &mut explicit,
        Some(now - time::Duration::hours(8)),
        created_at,
        now - time::Duration::hours(4),
    );
    set_dashboard_card_completion_time(&mut explicit, now - time::Duration::hours(1));
    let explicit_id = explicit.metadata.id;

    let mut legacy_chat = completed_dashboard_session(
        &root,
        "Legacy chat",
        now - time::Duration::hours(9),
        now - time::Duration::hours(2),
    );
    legacy_chat.completed_at = None;
    legacy_chat.updated_at = now - time::Duration::hours(2);

    app.recent_tasks = vec![fallback, explicit];
    app.interactive_sessions = vec![legacy_chat.clone()];
    assert_eq!(
        app.dashboard_cards()
            .into_iter()
            .map(|card| card.selection)
            .collect::<Vec<_>>(),
        vec![
            TaskCardSelection::Recent(explicit_id),
            TaskCardSelection::Session(legacy_chat.id),
            TaskCardSelection::Recent(fallback_id),
        ]
    );

    let mut tied = test_app(root.clone());
    tied.set_side_panel_visible(false);
    tied.dashboard_max_age_hours = 0;
    tied.dashboard_max_age_hours_config = Some(0);
    let finish = now - time::Duration::hours(1);
    let make_tied = |name: &str, id: u128, start: OffsetDateTime, created: OffsetDateTime| {
        let mut run = dashboard_recent_task(&root, name, TaskStatus::Completed);
        run.metadata.id = uuid::Uuid::from_u128(id);
        run.task_dir = task_root(&root, run.metadata.id);
        set_dashboard_card_sort_times(&mut run, Some(start), created, now);
        set_dashboard_card_completion_time(&mut run, finish);
        run
    };
    let older_start = make_tied(
        "older start",
        1,
        now - time::Duration::hours(5),
        now - time::Duration::hours(6),
    );
    let same_start_older_created = make_tied(
        "same start older created",
        2,
        now - time::Duration::hours(2),
        now - time::Duration::hours(6),
    );
    let same_start_newer_created_small_id = make_tied(
        "same start newer created small id",
        3,
        now - time::Duration::hours(2),
        now - time::Duration::hours(3),
    );
    let same_start_newer_created_large_id = make_tied(
        "same start newer created large id",
        4,
        now - time::Duration::hours(2),
        now - time::Duration::hours(3),
    );
    tied.recent_tasks = vec![
        older_start,
        same_start_older_created,
        same_start_newer_created_small_id,
        same_start_newer_created_large_id,
    ];
    let expected = [4, 3, 2, 1]
        .into_iter()
        .map(uuid::Uuid::from_u128)
        .collect::<Vec<_>>();
    assert_eq!(dashboard_card_recent_ids(&tied.dashboard_cards()), expected);
    render_to_text(&mut tied, 220, 70);
    assert_eq!(
        dashboard_card_ids_in_visual_order(&tied, TaskDetailHitScope::Dashboard),
        expected
    );
}

#[test]
fn dashboard_done_cards_cap_preserves_active_and_fills_by_finish_time() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    app.set_side_panel_visible(false);
    app.dashboard_max_age_hours = 0;
    app.dashboard_max_age_hours_config = Some(0);
    let now = OffsetDateTime::now_utc();
    let created_at = now - time::Duration::hours(120);

    let mut active_newer = dashboard_recent_task(&root, "active newer", TaskStatus::Running);
    set_dashboard_card_sort_times(
        &mut active_newer,
        Some(now - time::Duration::hours(2)),
        created_at,
        now - time::Duration::hours(2),
    );
    let active_newer_id = active_newer.metadata.id;
    let mut active_older = dashboard_recent_task(&root, "active older", TaskStatus::Running);
    set_dashboard_card_sort_times(
        &mut active_older,
        Some(now - time::Duration::hours(3)),
        created_at,
        now - time::Duration::hours(3),
    );
    let active_older_id = active_older.metadata.id;

    let mut long_running =
        dashboard_recent_task(&root, "long running finish", TaskStatus::Completed);
    set_dashboard_card_sort_times(
        &mut long_running,
        Some(now - time::Duration::hours(100)),
        created_at,
        now - time::Duration::hours(90),
    );
    set_dashboard_card_completion_time(&mut long_running, now - time::Duration::minutes(1));
    let long_running_id = long_running.metadata.id;

    let mut other_done = Vec::new();
    let mut other_ids = Vec::new();
    for index in 0..24 {
        let mut run =
            dashboard_recent_task(&root, &format!("newer done {index}"), TaskStatus::Completed);
        set_dashboard_card_sort_times(
            &mut run,
            Some(now - time::Duration::minutes(index as i64 + 1)),
            created_at,
            now - time::Duration::hours(index as i64 + 2),
        );
        set_dashboard_card_completion_time(&mut run, now - time::Duration::hours(index as i64 + 2));
        other_ids.push(run.metadata.id);
        other_done.push(run);
    }
    let exempt_chat = completed_dashboard_session(
        &root,
        "Exempt chat",
        now - time::Duration::hours(5),
        now - time::Duration::minutes(30),
    );

    let mut recent = vec![active_newer, active_older, long_running];
    recent.extend(other_done);
    app.recent_tasks = recent;
    app.interactive_sessions = vec![exempt_chat.clone()];

    let mut expected = vec![
        TaskCardSelection::Recent(active_newer_id),
        TaskCardSelection::Recent(active_older_id),
        TaskCardSelection::Recent(long_running_id),
        TaskCardSelection::Session(exempt_chat.id),
    ];
    expected.extend(
        other_ids[..21]
            .iter()
            .map(|id| TaskCardSelection::Recent(*id)),
    );
    let cards = app.dashboard_cards();
    assert_eq!(cards.len(), 25);
    assert_eq!(
        cards.iter().map(|card| card.selection).collect::<Vec<_>>(),
        expected
    );

    render_to_buffer(&mut app, 300, 220);
    let mut expected_recent = vec![active_newer_id, active_older_id, long_running_id];
    expected_recent.extend_from_slice(&other_ids[..21]);
    assert_eq!(
        dashboard_card_ids_in_visual_order(&app, TaskDetailHitScope::Dashboard),
        expected_recent
    );
}

#[test]
fn dashboard_other_sections_and_archived_order_stay_unchanged_without_io() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    app.set_side_panel_visible(false);
    app.dashboard_max_age_hours = 12;
    app.dashboard_max_age_hours_config = Some(12);
    let now = OffsetDateTime::now_utc();
    let created_at = now - time::Duration::hours(10);
    let old = now - time::Duration::hours(24);

    let mut queued_old = dashboard_recent_task(&root, "queued old", TaskStatus::Queued);
    set_dashboard_card_sort_times(&mut queued_old, None, now - time::Duration::hours(3), now);
    set_dashboard_card_completion_time(&mut queued_old, now - time::Duration::minutes(10));
    let queued_old_id = queued_old.metadata.id;
    let mut queued_new = dashboard_recent_task(&root, "queued new", TaskStatus::Queued);
    set_dashboard_card_sort_times(&mut queued_new, None, now - time::Duration::hours(1), now);
    set_dashboard_card_completion_time(&mut queued_new, now - time::Duration::hours(2));
    let queued_new_id = queued_new.metadata.id;

    let mut active_older = dashboard_recent_task(&root, "active older", TaskStatus::Failed);
    set_dashboard_card_sort_times(
        &mut active_older,
        Some(now - time::Duration::hours(4)),
        created_at,
        now - time::Duration::hours(4),
    );
    set_dashboard_card_completion_time(&mut active_older, now - time::Duration::minutes(10));
    let active_older_id = active_older.metadata.id;
    let mut active_newer = dashboard_recent_task(&root, "active newer", TaskStatus::Failed);
    set_dashboard_card_sort_times(
        &mut active_newer,
        Some(now - time::Duration::hours(1)),
        created_at,
        now - time::Duration::hours(1),
    );
    set_dashboard_card_completion_time(&mut active_newer, now - time::Duration::hours(5));
    let active_newer_id = active_newer.metadata.id;

    let mut favorite_old = dashboard_recent_task(&root, "favorite old", TaskStatus::Completed);
    favorite_old.metadata.favorite = true;
    set_dashboard_card_sort_times(
        &mut favorite_old,
        Some(now - time::Duration::hours(5)),
        created_at,
        now - time::Duration::hours(1),
    );
    set_dashboard_card_completion_time(&mut favorite_old, now - time::Duration::minutes(10));
    let favorite_old_id = favorite_old.metadata.id;
    let mut favorite_new = dashboard_recent_task(&root, "favorite new", TaskStatus::Completed);
    favorite_new.metadata.favorite = true;
    set_dashboard_card_sort_times(
        &mut favorite_new,
        Some(now - time::Duration::hours(2)),
        created_at,
        now - time::Duration::hours(2),
    );
    set_dashboard_card_completion_time(&mut favorite_new, now - time::Duration::hours(3));
    let favorite_new_id = favorite_new.metadata.id;

    let mut done_new_start = dashboard_recent_task(&root, "done new start", TaskStatus::Completed);
    set_dashboard_card_sort_times(
        &mut done_new_start,
        Some(now - time::Duration::minutes(10)),
        created_at,
        now - time::Duration::hours(1),
    );
    set_dashboard_card_completion_time(&mut done_new_start, now - time::Duration::hours(4));
    let done_new_start_id = done_new_start.metadata.id;
    let mut done_old_start = dashboard_recent_task(&root, "done old start", TaskStatus::Completed);
    set_dashboard_card_sort_times(
        &mut done_old_start,
        Some(now - time::Duration::hours(7)),
        created_at,
        now - time::Duration::hours(2),
    );
    set_dashboard_card_completion_time(&mut done_old_start, now - time::Duration::hours(2));
    let done_old_start_id = done_old_start.metadata.id;

    let mut archived_new_start =
        dashboard_recent_task(&root, "archived new start", TaskStatus::Completed);
    set_dashboard_card_sort_times(
        &mut archived_new_start,
        Some(old + time::Duration::minutes(10)),
        old - time::Duration::hours(1),
        old,
    );
    set_dashboard_card_completion_time(&mut archived_new_start, old + time::Duration::minutes(30));
    let archived_new_start_id = archived_new_start.metadata.id;
    let mut archived_old_start =
        dashboard_recent_task(&root, "archived old start", TaskStatus::Completed);
    set_dashboard_card_sort_times(
        &mut archived_old_start,
        Some(old + time::Duration::minutes(1)),
        old - time::Duration::hours(1),
        old,
    );
    set_dashboard_card_completion_time(&mut archived_old_start, old + time::Duration::hours(5));
    let archived_old_start_id = archived_old_start.metadata.id;

    app.recent_tasks = vec![
        queued_new,
        done_new_start,
        favorite_old,
        active_older,
        archived_old_start,
        queued_old,
        done_old_start,
        favorite_new,
        archived_new_start,
        active_newer,
    ];
    app.open_core_tab(MainView::Dashboard);

    let expected_dashboard = vec![
        TaskCardSelection::Recent(queued_old_id),
        TaskCardSelection::Recent(queued_new_id),
        TaskCardSelection::Recent(active_newer_id),
        TaskCardSelection::Recent(active_older_id),
        TaskCardSelection::Recent(favorite_new_id),
        TaskCardSelection::Recent(favorite_old_id),
        TaskCardSelection::Recent(done_old_start_id),
        TaskCardSelection::Recent(done_new_start_id),
    ];
    {
        let _guard = super::super::guarded_fs::forbid_io();
        let cold = buffer_to_text(&render_to_buffer(&mut app, 260, 120));
        assert_eq!(
            dashboard_card_selections_in_visual_order(&app, TaskDetailHitScope::Dashboard),
            expected_dashboard
        );
        let warm = buffer_to_text(&render_to_buffer(&mut app, 260, 120));
        assert_eq!(
            dashboard_card_selections_in_visual_order(&app, TaskDetailHitScope::Dashboard),
            expected_dashboard
        );
        assert_eq!(cold, warm);
    }

    app.open_core_tab(MainView::ArchivedTasks);
    {
        let _guard = super::super::guarded_fs::forbid_io();
        let cold = buffer_to_text(&render_to_buffer(&mut app, 220, 80));
        assert_eq!(
            dashboard_card_selections_in_visual_order(&app, TaskDetailHitScope::ArchivedTasks),
            vec![
                TaskCardSelection::Recent(archived_new_start_id),
                TaskCardSelection::Recent(archived_old_start_id),
            ]
        );
        let warm = buffer_to_text(&render_to_buffer(&mut app, 220, 80));
        assert_eq!(
            dashboard_card_selections_in_visual_order(&app, TaskDetailHitScope::ArchivedTasks),
            vec![
                TaskCardSelection::Recent(archived_new_start_id),
                TaskCardSelection::Recent(archived_old_start_id),
            ]
        );
        assert_eq!(cold, warm);
    }
}

#[test]
fn dashboard_queued_section_is_hidden_until_queued_cards_exist() {
    let (_temp, root) = temp_root();
    let mut unfinished = test_app(root.clone());
    unfinished.set_side_panel_visible(false);
    unfinished.recent_tasks = vec![dashboard_recent_task(
        &root,
        "plain running",
        TaskStatus::Running,
    )];

    let text = render_to_text(&mut unfinished, 160, 30);
    assert!(!text.contains("Queued"));
    assert!(text.contains("Active"));

    let mut persisted = test_app(root.clone());
    persisted.set_side_panel_visible(false);
    persisted.recent_tasks = vec![dashboard_recent_task(
        &root,
        "waiting dependency",
        TaskStatus::WaitingForDependencies,
    )];

    let text = render_to_text(&mut persisted, 160, 30);
    assert!(text.contains("Queued"));
    assert!(!text.contains("Active"));

    let mut fallback = test_app(root.clone());
    fallback.set_side_panel_visible(false);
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
fn dashboard_active_heading_sticks_after_scrolling_past_natural_heading() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    app.set_side_panel_visible(false);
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
fn dashboard_queued_cards_render_fifo_above_active_and_done() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    app.set_side_panel_visible(false);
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
    set_dashboard_card_completion_time(&mut applied, now + time::Duration::minutes(2));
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
fn dashboard_age_filter_can_be_disabled() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    app.dashboard_max_age_hours = 0;
    app.dashboard_max_age_hours_config = Some(0);
    let mut run = dashboard_recent_task(&root, "ancient-completed", TaskStatus::Completed);
    run.metadata.updated_at = OffsetDateTime::UNIX_EPOCH;
    app.recent_tasks = vec![run];

    let text = render_to_text(&mut app, 120, 24);

    assert!(text.contains("Ancient-completed"));
}

#[test]
fn archived_tasks_empty_when_dashboard_age_filter_is_disabled() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    app.dashboard_max_age_hours = 0;
    app.dashboard_max_age_hours_config = Some(0);
    let mut run = dashboard_recent_task(&root, "ancient-completed", TaskStatus::Completed);
    run.metadata.updated_at = OffsetDateTime::UNIX_EPOCH;
    app.recent_tasks = vec![run];
    app.open_core_tab(MainView::ArchivedTasks);

    let text = render_to_text(&mut app, 120, 24);

    assert!(text.contains("No archived tasks"));
    assert!(!text.contains("Ancient-completed"));
    assert!(!text.contains('█'));
    assert!(!text.contains(&format!("v{}", env!("CARGO_PKG_VERSION"))));
    assert!(!app.layout.main_content_hits.iter().any(|hit| {
        hit.scope == TaskDetailHitScope::ArchivedTasks
            && matches!(hit.kind, MainContentHitKind::DashboardCard(_))
    }));
}

#[test]
fn archived_tasks_have_no_dashboard_card_cap_and_sort_newest_first() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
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
            set_dashboard_card_completion_time(
                &mut run,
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
fn dashboard_task_card_favorite_action_toggles_with_mouse_and_keyboard() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, _) = test_app_with_channels(root.clone());
    app.icon_mode = IconMode::Ascii;
    let run = persist_dashboard_recent_task(
        &root,
        dashboard_recent_task(&root, "star dashboard", TaskStatus::Completed),
    );
    let task_id = run.metadata.id;
    app.recent_tasks = vec![run];
    app.selected_task_card = Some(TaskCardSelection::Recent(task_id));

    let buffer = render_to_buffer(&mut app, 130, 28);
    let card = main_hit_with_scope(&app, TaskDetailHitScope::Dashboard, |kind| {
        matches!(
            kind,
            MainContentHitKind::DashboardCard(TaskCardSelection::Recent(id)) if *id == task_id
        )
    });
    assert_card_text_omits_favorite_label(&buffer, &card);
    let favorite = main_hit_with_scope(&app, TaskDetailHitScope::Dashboard, |kind| {
        matches!(
            kind,
            MainContentHitKind::DashboardAction {
                selection: TaskCardSelection::Recent(id),
                action: DashboardCardAction::Favorite(false),
            } if *id == task_id
        )
    });
    assert_eq!(favorite.area.y, card.area.y.saturating_add(1));
    assert_eq!(favorite.area.width, 1);
    assert_eq!(
        favorite.area.x,
        card.area
            .x
            .saturating_add(card.area.width)
            .saturating_sub(3)
            .saturating_sub(favorite.area.width)
    );
    assert_eq!(buffer[(favorite.area.x, favorite.area.y)].symbol(), "f");

    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        favorite.area.x,
        favorite.area.y,
    ));

    let metadata: TaskMetadata = read_json(task_metadata_path(&task_root(&root, task_id))).unwrap();
    assert!(metadata.favorite);
    assert!(app.recent_task(task_id).unwrap().metadata.favorite);

    let buffer = render_to_buffer(&mut app, 130, 28);
    assert_card_text_omits_favorite_label(&buffer, &card);
    let favorite = main_hit_with_scope(&app, TaskDetailHitScope::Dashboard, |kind| {
        matches!(
            kind,
            MainContentHitKind::DashboardAction {
                selection: TaskCardSelection::Recent(id),
                action: DashboardCardAction::Favorite(true),
            } if *id == task_id
        )
    });
    assert_eq!(favorite.area.y, card.area.y.saturating_add(1));
    assert_eq!(buffer[(favorite.area.x, favorite.area.y)].symbol(), "*");

    drive_core_tab_key(
        &mut app,
        MainView::Dashboard,
        KeyEvent::new(KeyCode::Char('f'), KeyModifiers::NONE),
        &app_tx,
    );

    let metadata: TaskMetadata = read_json(task_metadata_path(&task_root(&root, task_id))).unwrap();
    assert!(!metadata.favorite);
    assert!(!app.recent_task(task_id).unwrap().metadata.favorite);
    assert_eq!(
        app.selected_task_card,
        Some(TaskCardSelection::Recent(task_id))
    );
    let buffer = render_to_buffer(&mut app, 130, 28);
    assert!(text_position(&buffer, "Done").is_some());
    assert!(text_position(&buffer, "Favorite").is_none());
}

#[test]
fn dashboard_favorites_sort_newest_first_and_leave_archive() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let base = OffsetDateTime::now_utc() - time::Duration::hours(36);
    let make_run = |name: &str, favorite: bool, minutes: i64| {
        let mut run = dashboard_recent_task(&root, name, TaskStatus::Completed);
        run.metadata.favorite = favorite;
        let at = base + time::Duration::minutes(minutes);
        set_dashboard_card_sort_times(&mut run, Some(at), at, at);
        set_dashboard_card_completion_time(&mut run, at);
        run
    };
    let favorite_old = make_run("favorite old", true, 1);
    let favorite_new = make_run("favorite new", true, 3);
    let ordinary_old = make_run("ordinary old", false, 2);
    let ordinary_new = make_run("ordinary new", false, 4);
    let favorite_old_id = favorite_old.metadata.id;
    let favorite_new_id = favorite_new.metadata.id;
    let ordinary_old_id = ordinary_old.metadata.id;
    let ordinary_new_id = ordinary_new.metadata.id;
    app.recent_tasks = vec![ordinary_new, favorite_old, ordinary_old, favorite_new];

    assert_eq!(
        dashboard_card_recent_ids(&app.archived_task_cards()),
        vec![ordinary_new_id, ordinary_old_id]
    );
    assert_eq!(
        dashboard_card_recent_ids(&app.dashboard_cards()),
        vec![favorite_new_id, favorite_old_id]
    );
}

#[test]
fn dashboard_favorite_waits_for_delivery_and_group_completion() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let empty = render_to_text(&mut app, 150, 30);
    assert!(!empty.contains("No workflow tasks yet"));
    assert!(empty.contains(&format!("v{}", env!("CARGO_PKG_VERSION"))));
    assert!(!empty.contains("Favorite"));
    let mut pending = dashboard_recent_task(&root, "pending", TaskStatus::Completed);
    pending.metadata.favorite = true;
    write_dashboard_final_patch(&pending);
    let (mut parent, first, second) = dashboard_subtask_group_tasks(
        &root,
        TaskStatus::Running,
        TaskStatus::Completed,
        TaskStatus::Running,
    );
    parent.metadata.favorite = true;
    let parent_id = parent.metadata.id;
    app.recent_tasks = vec![pending, parent, first, second];
    project_fixture_tasks(&mut app);
    let text = render_to_text(&mut app, 150, 48);
    assert!(
        text.contains("Active") && !text.contains("Favorite"),
        "{text}"
    );
    assert_eq!(app.dashboard_cards().len(), 2);

    mark_recent_task_committed(&mut app.recent_tasks[0]);
    app.recent_tasks[1].metadata.status = TaskStatus::Completed;
    app.recent_tasks[3].metadata.status = TaskStatus::Completed;
    project_fixture_tasks(&mut app);
    let text = render_to_text(&mut app, 150, 48);
    assert!(
        text.contains("Favorite") && !text.contains("Active"),
        "{text}"
    );
    let ids = dashboard_card_recent_ids(&app.dashboard_cards());
    assert_eq!(ids.len(), 2);
    assert!(ids.contains(&parent_id));
}

#[test]
fn dashboard_favorite_ask_is_active_only_during_reply() {
    let (_temp, root) = temp_root();
    let (id, _) = write_completed_ask_task(&root, "ask", "Original", "Answer");
    let mut app = test_app(root);
    app.continue_ask(id);
    app.open_core_tab(MainView::Dashboard);
    app.recent_tasks[0].metadata.favorite = true;
    app.interactive_sessions[0].push_running_turn(None, None);
    let text = render_to_text(&mut app, 150, 32);
    assert!(
        text.contains("Active") && !text.contains("Favorite"),
        "{text}"
    );
    app.interactive_sessions[0].mark_terminal(InteractiveSessionStatus::Completed);
    let text = render_to_text(&mut app, 150, 32);
    assert!(text.contains("Favorite"), "{text}");
    assert_eq!(dashboard_card_recent_ids(&app.dashboard_cards()), vec![id]);
}

#[test]
fn dashboard_favorite_sections_navigation_and_sticky_heading_without_io() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    app.set_side_panel_visible(false);
    let mut queued = dashboard_recent_task(&root, "waiting", TaskStatus::Queued);
    queued.metadata.favorite = true;
    let mut active = dashboard_recent_task(&root, "working", TaskStatus::Running);
    active.metadata.favorite = true;
    let mut starred = dashboard_recent_task(&root, "pinned", TaskStatus::Completed);
    starred.metadata.favorite = true;
    let done = dashboard_recent_task(&root, "ordinary", TaskStatus::Completed);
    app.recent_tasks = vec![queued, active, starred, done];
    let _guard = super::super::guarded_fs::forbid_io();
    for _ in 0..2 {
        let buffer = render_to_buffer(&mut app, 150, 70);
        let rows = ["Queued", "Active", "Favorite", "Done"]
            .map(|label| text_position(&buffer, label).unwrap().1);
        assert!(rows.windows(2).all(|pair| pair[0] < pair[1]));
    }
    for (delta, index) in [(1, 1), (1, 2), (1, 3), (-1, 2)] {
        app.move_dashboard_selection(delta);
        assert_eq!(
            app.selected_task_card,
            Some(TaskCardSelection::Recent(
                app.recent_tasks[index].metadata.id
            ))
        );
    }
    app.dashboard_scroll = app.dashboard_card_rows[2];
    let buffer = render_to_buffer(&mut app, 150, 24);
    assert!(
        text_position(&buffer, "Favorite").unwrap().1 < text_position(&buffer, "Pinned").unwrap().1
    );
}

#[test]
fn dashboard_favorites_survive_refresh_and_restart_outside_regular_limit() {
    let (_temp, root) = temp_root();
    let mut favorites = Vec::new();
    for index in 0..51 {
        let mut run = dashboard_recent_task(&root, &format!("task {index}"), TaskStatus::Completed);
        if index < 26 {
            run.metadata.favorite = true;
            run.metadata.updated_at -= time::Duration::days(10);
            favorites.push(run.metadata.id);
        }
        persist_dashboard_recent_task(&root, run);
    }
    for _ in 0..2 {
        let mut app = test_app(root.clone());
        app.refresh_tasks();
        let ids = dashboard_card_recent_ids(&app.dashboard_cards());
        assert_eq!(ids.len(), 50);
        assert!(favorites.iter().all(|id| ids[..26].contains(id)));
        assert!(app.archived_task_cards().is_empty());
    }
}

#[test]
fn dashboard_favorite_selection_follows_neighbors_and_disabled_archive() {
    let (_temp, root) = temp_root();
    for index in 0..3 {
        let mut run = dashboard_recent_task(&root, &format!("old {index}"), TaskStatus::Completed);
        run.metadata.updated_at -= time::Duration::days(10);
        persist_dashboard_recent_task(&root, run);
    }
    let mut app = test_app(root);
    let cards = app.archived_task_cards();
    app.archived_task_card = Some(cards[1].selection);
    app.toggle_selected_archived_task_favorite();
    assert_eq!(app.archived_task_card, Some(cards[2].selection));
    app.toggle_selected_archived_task_favorite();
    assert_eq!(app.archived_task_card, Some(cards[0].selection));
    let cards = app.dashboard_cards();
    app.selected_task_card = Some(cards[0].selection);
    app.toggle_selected_dashboard_favorite();
    assert_eq!(app.selected_task_card, Some(cards[1].selection));
    app.dashboard_max_age_hours = 0;
    app.toggle_selected_dashboard_favorite();
    assert_eq!(app.selected_task_card, Some(cards[1].selection));
    assert_eq!(app.dashboard_cards().len(), 3);
    assert!(app.archived_task_cards().is_empty());
}

#[test]
fn dashboard_card_title_sanitizes_terminal_controls() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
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
        request_usage: Vec::new(),
        eta_threshold_reached: false,
        explanation_usage: Vec::new(),
        retry_state: Default::default(),
        error: None,
        accumulated_elapsed_ms: 125_000,
        started_at: None,
        completed_at: None,
    }];
    record_test_step_executions(&mut metadata);
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    let mut app = test_app(root);
    app.icon_mode = IconMode::Ascii;
    app.recent_tasks = vec![RecentTask {
        metadata: store.read_metadata().unwrap(),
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
        metadata: store.read_metadata().unwrap(),
        task_dir: store.root().to_path_buf(),
    }];

    let buffer = render_to_buffer(&mut app, 120, 28);
    let text = buffer_to_text(&buffer);
    let plan = text_position(&buffer, "plan").unwrap();
    let tool = text_position(&buffer, "tool").unwrap();
    let cost = text_position_in_row(&buffer, "~$1.75", plan.1 + 1).unwrap();

    assert!(text.contains("+ plan   -> + tool"), "{text}");
    assert_eq!(cost.0, plan.0);
    assert_eq!(cost.1, plan.1 + 1);
    assert_eq!(buffer_row_text(&buffer, cost.1, tool.0, 4), "    ");
}

#[test]
fn opencode_archived_dashboard_prices_saved_usage_without_render_io() {
    let (_temp, root) = temp_root();
    let model = "opencode-go/deepseek-v4.1-flash";
    let request = |turn: &str, input, cached, output| crate::artifacts::RequestUsageRecord {
        provider: Some("opencode".into()),
        turn_id: Some(turn.into()),
        model_id: Some(model.into()),
        model: Some("OpenCode Go / DeepSeek V4.1 Flash 1214".into()),
        input_tokens: input,
        cached_input_tokens: cached,
        output_tokens: output,
        reported_turn_usd: Some(0.into()),
        incomplete_reasons: vec!["request_boundaries_unknown".into()],
        ..Default::default()
    };
    // All five invocation counters saved by archived task 7e5c4a2a.
    let mut metadata = dashboard_recent_task(&root, "cost", TaskStatus::Completed).metadata;
    metadata.acp_backed = true;
    metadata.steps.clear();
    for (id, requests) in [
        (
            "plan",
            vec![
                request("plan", 130_377, 3_881_600, 10_869),
                request("followup", 5_952, 256, 114),
            ],
        ),
        (
            "implement",
            vec![request("implement", 460_214, 31_215_744, 60_593)],
        ),
        (
            "review",
            vec![request("review", 187_991, 14_506_368, 12_236)],
        ),
        ("git", vec![request("git", 29_721, 0, 168)]),
    ] {
        let mut usage = StepUsageMetrics::default();
        for record in &requests {
            usage.saturating_add_assign(record.usage());
        }
        let mut step = dashboard_priced_step(id, Some(HarnessKind::OpenCode), model, usage);
        step.request_usage = requests;
        let latest = step.latest_harness_invocation.as_mut().unwrap();
        latest.actual_provider = Some("opencode".into());
        latest.request_usage = vec![step.request_usage.last().unwrap().clone()];
        latest.usage = latest.request_usage[0].usage();
        latest.invocation_index = step.request_usage.len() as u32;
        metadata.steps.push(step);
    }
    record_test_step_executions(&mut metadata);
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    store.write_prompt("plan", "saved prompt").unwrap();
    let mut app = test_app(root);
    app.refresh_tasks();
    let projected = &app.dashboard_task_projections[&metadata.id].cost;
    assert!((projected.known_usd - 0.642_676_308).abs() < 1e-12);
    let observation = LimitWindowObservation {
        kind: LimitWindowKind::FiveHour,
        used_percent: 50.0,
        resets_at_epoch_secs: None,
        observed_at: OffsetDateTime::UNIX_EPOCH,
    };
    let spend = observation.spend(
        &app.limit_tasks([]),
        &[],
        HarnessKind::OpenCode,
        OffsetDateTime::UNIX_EPOCH,
        super::super::PricingPeriod::Verified,
    );
    assert_eq!(spend, 0.0);
    app.refresh_chart_cache();
    let totals = &app.charts.cached_aggregation().unwrap().totals;
    assert!((totals.known_cost_usd - 0.642_676_308).abs() < 1e-12);
    assert!(totals.cost_incomplete);
    for view in [MainView::Dashboard, MainView::ArchivedTasks] {
        if view == MainView::ArchivedTasks {
            app.recent_tasks[0].metadata.updated_at -= time::Duration::days(2);
        }
        app.open_core_tab(view);
        let _guard = super::super::guarded_fs::forbid_io();
        for _ in 0..2 {
            let text = render_to_text(&mut app, 180, 34);
            assert!(text.contains("~$0.64"), "{text}");
            assert!(text.contains("~$0.40"), "{text}");
            assert!(text.contains("~<$0.01"), "{text}");
        }
    }
    let frame = render_first_step_folder(&mut app, metadata.id);
    assert!(frame.contains("Attempt cost: ~$0.08"), "{frame}");
}

#[test]
fn opencode_expanded_catalog_and_free_models_render_cold_and_warm_without_io() {
    let (_temp, root) = temp_root();
    let request = |turn: &str, model: &str, input| crate::artifacts::RequestUsageRecord {
        provider: Some("opencode".into()),
        thread_id: Some("thread".into()),
        turn_id: Some(turn.into()),
        model_id: Some(model.into()),
        input_tokens: input,
        cache_write_input_tokens: Some(0),
        ..Default::default()
    };
    let requests = vec![
        request("catalog", "opencode/gemini-3.8-flash", 1_000_000),
        request("free", "opencode-go/beam-contributor", 1_000_000),
        request("unknown", "opencode/unlisted", 100_000),
    ];
    let mut usage = StepUsageMetrics::default();
    for record in &requests {
        usage.saturating_add_assign(record.usage());
    }
    let mut metadata = dashboard_recent_task(&root, "cost", TaskStatus::Completed).metadata;
    metadata.acp_backed = true;
    let mut step = dashboard_priced_step(
        "plan",
        Some(HarnessKind::OpenCode),
        "opencode/gemini-3.8-flash",
        usage,
    );
    step.request_usage = requests;
    let latest = step.latest_harness_invocation.as_mut().unwrap();
    latest.actual_provider = Some("opencode".into());
    latest.usage = step.request_usage[0].usage();
    latest.request_usage = vec![step.request_usage[0].clone()];
    metadata.steps = vec![step];
    record_test_step_executions(&mut metadata);
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    store.write_prompt("plan", "saved prompt").unwrap();
    let mut app = test_app(root);
    app.refresh_tasks();
    app.open_core_tab(MainView::Dashboard);
    {
        let _guard = super::super::guarded_fs::forbid_io();
        for _ in 0..2 {
            let text = render_to_text(&mut app, 180, 34);
            assert!(text.contains("~$0.75+"), "{text}");
            assert!(!text.contains("$--"), "{text}");
        }
    }
    metadata.updated_at -= time::Duration::days(2);
    app.recent_tasks[0].metadata.updated_at = metadata.updated_at;
    app.open_core_tab(MainView::ArchivedTasks);
    {
        let _guard = super::super::guarded_fs::forbid_io();
        for _ in 0..2 {
            let text = render_to_text(&mut app, 180, 34);
            assert!(text.contains("~$0.75+"), "{text}");
            assert!(!text.contains("$--"), "{text}");
        }
    }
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
    app.set_side_panel_visible(false);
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
    let cost = text_position_in_row(&buffer, "~$1.75", label.1 + 2).unwrap();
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
    let mut tests =
        dashboard_priced_step("tests", None, "gpt-5.3-codex", StepUsageMetrics::default());
    tests.started_at = Some(started_at + time::Duration::seconds(50));
    tests.completed_at = Some(started_at + time::Duration::seconds(74));
    metadata.steps = vec![plan, tests];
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

    assert!(text.contains(&format!("{}  1m04s  ~$1.75", short_task_id(task_id))));
    assert!(!text.contains(&datetime));
    assert!(!text.contains("ctx "));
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

    assert!(text.contains(&format!("{}  1m04s  ~$1.75+", short_task_id(partial_id))));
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
    let mut explanation = super::super::explain::sample_usage(1, started_at);
    explanation.usage.context_window_compactions = 50;
    explanation.publish(&mut step.explanation_usage);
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
        metadata: store.read_metadata().unwrap(),
        task_dir: store.root().to_path_buf(),
    }];

    let text = render_to_text(&mut app, 150, 28);

    assert!(
        text.contains(&format!("{}  1m04s  ~$2.75  Cmp 2", short_task_id(task_id))),
        "{text}"
    );
    assert!(!text.contains("Cmp 99"));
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
fn dashboard_task_delivery_card_updates_after_lightweight_queue_reload() {
    let (_temp, root) = temp_git_root();
    let mut app = test_app(root.clone());
    app.icon_mode = IconMode::Ascii;
    app.set_side_panel_visible(false);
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
fn dashboard_done_heading_is_shown_for_done_only_cards_and_omitted_without_done_cards() {
    let (_temp, root) = temp_root();
    let mut done_only = test_app(root.clone());
    done_only.set_side_panel_visible(false);
    done_only.recent_tasks = vec![
        dashboard_recent_task(&root, "alpha applied", TaskStatus::Completed),
        dashboard_recent_task(&root, "beta applied", TaskStatus::Completed),
        dashboard_recent_task(&root, "gamma finished", TaskStatus::Completed),
    ];

    let first_done_selection = done_only.dashboard_cards()[0].selection;
    let done_only_buffer = render_to_buffer(&mut done_only, 180, 28);
    let done_heading = text_position(&done_only_buffer, "Done").expect("done heading");
    let first_done_card = main_hit_with_scope(&done_only, TaskDetailHitScope::Dashboard, |kind| {
        matches!(
            kind,
            MainContentHitKind::DashboardCard(selection)
                if *selection == first_done_selection
        )
    });
    assert!(done_heading.1 < first_done_card.area.y);

    let mut unfinished_only = test_app(root.clone());
    unfinished_only.set_side_panel_visible(false);
    let apply_ready_completed =
        dashboard_recent_task(&root, "gamma finished", TaskStatus::Completed);
    write_dashboard_final_patch(&apply_ready_completed);
    unfinished_only.recent_tasks = vec![
        dashboard_recent_task(&root, "alpha running", TaskStatus::Running),
        dashboard_recent_task(&root, "beta failed", TaskStatus::Failed),
        apply_ready_completed,
    ];
    project_fixture_tasks(&mut unfinished_only);

    let unfinished_only_text = render_to_text(&mut unfinished_only, 180, 28);
    assert!(!unfinished_only_text.contains("Done"));
}

#[test]
fn dashboard_done_heading_is_shown_for_completed_interactive_session() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    app.set_side_panel_visible(false);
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
    let (_temp, root) = temp_root();
    let (mut app, app_tx, _) = test_app_with_channels(root.clone());
    app.set_side_panel_visible(false);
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
    set_dashboard_card_completion_time(&mut completed, now - time::Duration::minutes(2));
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
    set_dashboard_card_completion_time(&mut patchless_completed, now - time::Duration::minutes(3));
    let patchless_completed_id = patchless_completed.metadata.id;
    let mut applied = dashboard_recent_task(&root, "delta applied", TaskStatus::Completed);
    set_dashboard_card_sort_times(
        &mut applied,
        Some(now - time::Duration::minutes(4)),
        created_at,
        now,
    );
    set_dashboard_card_completion_time(&mut applied, now - time::Duration::minutes(4));
    let applied_id = applied.metadata.id;
    app.recent_tasks = vec![running, failed, completed, patchless_completed, applied];
    project_fixture_tasks(&mut app);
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
    set_dashboard_card_completion_time(&mut completed, old + time::Duration::minutes(1));
    let completed_id = completed.metadata.id;
    let mut committed = dashboard_recent_task(&root, "archive committed", TaskStatus::Completed);
    set_dashboard_card_sort_times(
        &mut committed,
        Some(old + time::Duration::minutes(1)),
        old,
        old + time::Duration::minutes(2),
    );
    set_dashboard_card_completion_time(&mut committed, old + time::Duration::minutes(2));
    write_dashboard_final_patch(&committed);
    mark_recent_task_committed(&mut committed);
    committed.metadata.updated_at = old + time::Duration::minutes(2);
    let committed_id = committed.metadata.id;
    let mut app = test_app(root);
    app.set_side_panel_visible(false);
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
fn dashboard_cards_render_compact_columns_and_hitboxes() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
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
        request_usage: Vec::new(),
        eta_threshold_reached: false,
        explanation_usage: Vec::new(),
        retry_state: Default::default(),
        error: None,
        accumulated_elapsed_ms: 0,
        started_at: None,
        completed_at: None,
    }];
    metadata.set_test_graph(task_title_test_graph(&root));
    record_test_step_executions(&mut metadata);
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    let subject =
        "Implement dashboard card title rendering across the available width without shrinking "
            .repeat(3);
    store
        .write_artifact(
            "git",
            &serde_json::json!({
                "subject": subject,
                "body": null
            }),
            &serde_json::json!({"type": "object"}),
        )
        .unwrap();
    let metadata = store.read_metadata().unwrap();
    let mut app = test_app(root);
    app.recent_tasks = vec![RecentTask {
        metadata,
        task_dir: store.root().to_path_buf(),
    }];
    project_fixture_tasks(&mut app);

    let _guard = super::super::guarded_fs::forbid_io();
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
fn dashboard_up_down_navigation_uses_nearest_card_center_in_visual_row() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, _) = test_app_with_channels(root.clone());
    app.set_side_panel_visible(false);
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
            let at = now - time::Duration::minutes(index as i64);
            set_dashboard_card_sort_times(&mut run, Some(at), now - time::Duration::hours(1), now);
            set_dashboard_card_completion_time(&mut run, at);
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
fn dashboard_card_actions_right_align_rendering_and_hitboxes() {
    let (_temp, root) = temp_root();
    let mut run = dashboard_recent_task(&root, "right-aligned-actions", TaskStatus::Completed);
    run.metadata.labels = vec!["review".to_owned()];
    let task_id = run.metadata.id;
    write_dashboard_final_patch(&run);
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
                action,
            } if id == task_id && !matches!(action, DashboardCardAction::Favorite(_)) => Some(
                buffer_row_text(&buffer, hit.area.y, hit.area.x, hit.area.width),
            ),
            _ => None,
        })
        .collect::<Vec<_>>();

    assert!(text.contains("#review"));
    assert!(!row.contains(" l label "));
    assert!(!row.contains("fav"));
    assert!(!action_hit_texts.is_empty());
    assert!(
        action_hit_texts
            .iter()
            .all(|hit_text| !hit_text.contains("label"))
    );
    assert!(apply_x < cleanup_x);
    assert_eq!(cleanup_x.saturating_sub(apply_x + " p apply ".len()), 2);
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
    let task_key = insert_scheduler_task(
        &mut app,
        &run,
        super::super::scheduler::ActiveTaskPhase::Running,
    );
    app.selected_task_card = Some(TaskCardSelection::Active(task_key));
    app.open_core_tab(MainView::Dashboard);

    let text = render_to_text(&mut app, 130, 24);

    assert!(text.contains("resume"));
    assert!(text.contains("clean"));
    assert!(dashboard_action_hit_exists(
        &app,
        TaskCardSelection::Active(task_key),
        DashboardCardAction::Favorite(false)
    ));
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
        Some(DashboardCardAction::Favorite(false))
    );
}

#[test]
fn dashboard_active_generic_blocked_task_card_shows_clean_only() {
    let (_temp, root) = temp_root();
    let run = dashboard_recent_task(&root, "generic active blocked", TaskStatus::Blocked);
    let mut app = test_app(root);
    app.icon_mode = IconMode::Ascii;
    app.recent_tasks = vec![run.clone()];
    let task_key = insert_scheduler_task(
        &mut app,
        &run,
        super::super::scheduler::ActiveTaskPhase::Running,
    );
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
fn waiting_user_question_anchors_to_dashboard_card_and_preserves_card_colors() {
    let (_temp, root) = temp_root();
    let run = waiting_question_task_with_id(
        &root,
        None,
        "anchored question",
        "confirm",
        "Approve near the card?",
        UserQuestionPresentation::Question,
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    let mut app = test_app(root);
    app.icon_mode = IconMode::Ascii;
    app.recent_tasks = vec![run.clone()];
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));

    let buffer = render_to_buffer(&mut app, 220, 60);
    let card = main_hit(
        &app,
        |kind| matches!(kind, MainContentHitKind::DashboardCard(TaskCardSelection::Recent(id)) if *id == run.metadata.id),
    );
    let option = app.layout.user_question_option_hits[0].area;

    assert!(option.y > card.area.y.saturating_add(card.area.height));
    assert_eq!(buffer[(card.area.x, card.area.y)].fg, app.palette.accent);
    assert!(
        !buffer[(card.area.x, card.area.y)]
            .modifier
            .contains(Modifier::DIM)
    );
    let tasks_heading = text_position(&buffer, "Tasks").unwrap();
    assert_eq!(buffer[tasks_heading].fg, app.palette.muted);
    assert!(buffer[tasks_heading].modifier.contains(Modifier::DIM));
    assert_dashboard_connector_below(&buffer, card.area, "^|");
}

#[test]
fn waiting_user_question_near_first_row_right_dashboard_card_chooses_below() {
    let (_temp, root) = temp_root();
    let filler = (0..5)
        .map(|index| {
            dashboard_recent_task(&root, &format!("filler {index}"), TaskStatus::Completed)
        })
        .collect::<Vec<_>>();
    let run = waiting_question_task_with_id(
        &root,
        None,
        "right side question",
        "confirm",
        "Approve near the card?",
        UserQuestionPresentation::Question,
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    let mut app = test_app(root);
    app.recent_tasks = filler;
    app.recent_tasks.push(run.clone());
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));

    let buffer = render_to_buffer(&mut app, 520, 40);
    let card = main_hit(
        &app,
        |kind| matches!(kind, MainContentHitKind::DashboardCard(TaskCardSelection::Recent(id)) if *id == run.metadata.id),
    );
    let option = app.layout.user_question_option_hits[0].area;

    assert!(option.y > card.area.y.saturating_add(card.area.height));
    assert_dashboard_connector_below(&buffer, card.area, "↑│");
}

#[test]
fn run_confirmations_anchor_to_their_dashboard_cards() {
    let (_temp, root) = temp_root();
    let first = dashboard_recent_task(&root, "first run", TaskStatus::Completed);
    let apply = dashboard_recent_task(&root, "apply owner", TaskStatus::Completed);
    let cleanup = dashboard_recent_task(&root, "cleanup owner", TaskStatus::Failed);
    let mut app = test_app(root);
    app.recent_tasks = vec![first, apply.clone(), cleanup.clone()];
    app.selected_task_card = Some(TaskCardSelection::Recent(apply.metadata.id));
    app.confirmation = Some((
        "Queue final patch application?".to_owned(),
        ConfirmAction::ApplyFinal {
            task_id: apply.metadata.id,
        },
    ));

    let buffer = render_to_buffer(&mut app, 260, 28);
    let apply_card = main_hit(
        &app,
        |kind| matches!(kind, MainContentHitKind::DashboardCard(TaskCardSelection::Recent(id)) if *id == apply.metadata.id),
    );
    assert!(
        !buffer[(apply_card.area.x, apply_card.area.y)]
            .modifier
            .contains(Modifier::DIM)
    );
    assert_eq!(
        app.selected_task_card,
        Some(TaskCardSelection::Recent(apply.metadata.id))
    );

    app.confirmation = Some((
        "Confirm cleanup?".to_owned(),
        ConfirmAction::CleanupSelected {
            task_id: cleanup.metadata.id,
        },
    ));
    let buffer = render_to_buffer(&mut app, 260, 28);
    assert_eq!(
        app.selected_task_card,
        Some(TaskCardSelection::Recent(cleanup.metadata.id))
    );
    let cleanup_card = main_hit(
        &app,
        |kind| matches!(kind, MainContentHitKind::DashboardCard(TaskCardSelection::Recent(id)) if *id == cleanup.metadata.id),
    );
    assert!(
        !buffer[(cleanup_card.area.x, cleanup_card.area.y)]
            .modifier
            .contains(Modifier::DIM)
    );

    let (task_key, _) = seed_active_task_tab(&mut app, "abort owner");
    app.confirmation = Some((
        "Abort this active task?".to_owned(),
        ConfirmAction::AbortTask {
            task_key,
            suppress_step_failure_dialog_on_finish: false,
        },
    ));
    let _ = render_to_buffer(&mut app, 260, 28);
    assert_eq!(
        app.selected_task_card,
        Some(TaskCardSelection::Active(task_key))
    );
}

#[test]
fn interactive_session_cleanup_confirmation_points_to_dashboard_card() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let mut record = InteractiveSessionRecord::new(
        InteractiveHarness::Codex,
        "Completed chat".to_owned(),
        root,
        None,
        Vec::new(),
        Vec::new(),
        0,
    );
    record.mark_terminal(InteractiveSessionStatus::Completed);
    let owner = TaskCardSelection::Session(record.id);
    app.interactive_sessions = vec![record];
    app.selected_task_card = Some(owner);
    app.confirm_cleanup_selected_run();

    let buffer = render_to_buffer(&mut app, 220, 40);
    let card = main_hit(
        &app,
        |kind| matches!(kind, MainContentHitKind::DashboardCard(selection) if *selection == owner),
    );
    assert_dashboard_connector_below(&buffer, card.area, "↑│");
}

#[test]
fn task_dialog_selects_owner_and_scrolls_dashboard_card_into_view() {
    let (_temp, root) = temp_root();
    let mut tasks = (0..12)
        .map(|index| {
            dashboard_recent_task(&root, &format!("ordinary {index}"), TaskStatus::Completed)
        })
        .collect::<Vec<_>>();
    let owner = waiting_question_task_with_id(
        &root,
        None,
        "scrolled owner",
        "confirm",
        "Approve from far down?",
        UserQuestionPresentation::Question,
        OffsetDateTime::UNIX_EPOCH,
    );
    tasks.push(owner.clone());
    let mut app = test_app(root);
    app.recent_tasks = tasks;
    app.selected_task_card = app
        .recent_tasks
        .first()
        .map(|run| TaskCardSelection::Recent(run.metadata.id));

    let _ = render_to_buffer(&mut app, 86, 20);

    assert_eq!(
        app.selected_task_card,
        Some(TaskCardSelection::Recent(owner.metadata.id))
    );
    main_hit(
        &app,
        |kind| matches!(kind, MainContentHitKind::DashboardCard(TaskCardSelection::Recent(id)) if *id == owner.metadata.id),
    );
}

fn plan_review_card(root: &Utf8Path) -> RecentTask {
    let workflow = crate::workflows::PLAN_IMPLEMENT_REVIEW_WORKFLOW_ID;
    let mut metadata = TaskMetadata::new(workflow, root.to_owned(), None, TaskKind::Workflow, 1);
    let graph = crate::workflows::built_in_registry()
        .unwrap()
        .require(workflow)
        .unwrap()
        .graph(&WorkflowInput {
            user_prompt: "plan".to_owned(),
            target: root.to_owned(),
            input: None,
            image_attachments: Vec::new(),
        })
        .unwrap();
    metadata.steps = ["plan", "implement", "tests", "review", "git"]
        .into_iter()
        .map(|id| StepTaskMetadata::pending(graph.step(id).unwrap()))
        .collect();
    metadata.set_test_graph(graph);
    metadata.status = TaskStatus::Completed;
    RecentTask {
        task_dir: task_root(root, metadata.id),
        metadata,
    }
}

fn rendered_step_hit(
    app: &mut TuiApp,
    scope: TaskDetailHitScope,
    selection: TaskCardSelection,
    label: &str,
) -> MainContentHit {
    app.open_core_tab(match scope {
        TaskDetailHitScope::ArchivedTasks => MainView::ArchivedTasks,
        TaskDetailHitScope::Dashboard => MainView::Dashboard,
        TaskDetailHitScope::Tab => unreachable!(),
    });
    let buffer = render_to_buffer(app, 160, 40);
    app.layout.main_content_hits.iter().find(|hit| {
        hit.scope == scope
            && matches!(hit.kind, MainContentHitKind::DashboardStepOutput { selection: hit_selection, .. }
                if hit_selection == selection)
            && buffer_area_text(&buffer, hit.area).split_whitespace().last() == Some(label)
    }).cloned().unwrap_or_else(|| panic!("missing {label} hit in {}", buffer_to_text(&buffer)))
}

fn click_card_step(app: &mut TuiApp, hit: &MainContentHit) {
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        hit.area.x,
        hit.area.y,
    ));
}

#[test]
fn folded_card_hides_disabled_review_for_the_displayed_child() {
    let (_temp, root) = temp_root();
    let (parent, first, second) = dashboard_subtask_group_tasks(
        &root,
        TaskStatus::Running,
        TaskStatus::Completed,
        TaskStatus::Running,
    );
    let mut child = plan_review_card(&root);
    child.metadata.status = TaskStatus::Running;
    child.metadata.id = second.metadata.id;
    child.metadata.parent_subtask = second.metadata.parent_subtask;
    child.task_dir = second.task_dir;
    child
        .metadata
        .runtime_options
        .as_mut()
        .unwrap()
        .review_minimum = ReviewMinimum::Disabled;
    let mut app = test_app(root);
    app.recent_tasks = vec![parent, first, child];
    app.open_core_tab(MainView::Dashboard);
    let _guard = crate::tui::guarded_fs::forbid_io();
    for (mode, tail) in [
        (IconMode::Ascii, "tests -> . git"),
        (IconMode::Unicode, "tests → ○ git"),
    ] {
        app.icon_mode = mode;
        for _ in 0..2 {
            let text = render_to_text(&mut app, 160, 40);
            assert!(text.contains(tail), "{text}");
            assert!(!text.contains(" review"), "{text}");
        }
    }
}

#[test]
fn dashboard_and_archived_cards_follow_saved_review_and_open_visible_previews() {
    let (_temp, root) = temp_root();
    for view in [MainView::Dashboard, MainView::ArchivedTasks] {
        for disabled in [true, false] {
            let mut run = plan_review_card(&root);
            if disabled {
                run.metadata
                    .runtime_options
                    .as_mut()
                    .unwrap()
                    .review_minimum = ReviewMinimum::Disabled;
            }
            for step in &mut run.metadata.steps {
                step.status = if disabled && step.id == "review" {
                    StepStatus::Skipped
                } else {
                    StepStatus::Completed
                };
            }
            if view == MainView::ArchivedTasks {
                run.metadata.updated_at = OffsetDateTime::now_utc() - time::Duration::hours(24);
            }
            let mut app = test_app(root.clone());
            app.recent_tasks = vec![run];
            app.dashboard_max_age_hours = 1;
            app.dashboard_max_age_hours_config = Some(1);
            app.open_core_tab(view);
            let expected = if disabled { "git" } else { "review" };
            let mut preview = None;
            {
                let _guard = crate::tui::guarded_fs::forbid_io();
                for mode in [IconMode::Unicode, IconMode::Ascii] {
                    app.icon_mode = mode;
                    for _ in 0..2 {
                        let buffer = render_to_buffer(&mut app, 160, 40);
                        let hits = app
                            .layout
                            .main_content_hits
                            .iter()
                            .filter(|hit| {
                                matches!(hit.kind, MainContentHitKind::DashboardStepOutput { .. })
                            })
                            .collect::<Vec<_>>();
                        assert_eq!(hits.len(), if disabled { 4 } else { 5 });
                        let text = buffer_area_text(&buffer, hits[3].area);
                        assert_eq!(text.split_whitespace().last(), Some(expected));
                        assert_eq!(buffer_to_text(&buffer).contains(" review"), !disabled);
                        preview = Some(hits[3].clone());
                    }
                }
            }
            click_card_step(&mut app, &preview.unwrap());
            assert_eq!(
                app.pending_completion_result_dialog().unwrap().step_id,
                expected
            );
        }
    }
}

#[test]
fn dashboard_historical_replan_hit_opens_latest_artifact_and_reuses_transcript_tab() {
    let (_temp, root) = temp_root();
    let mut run = plan_review_card(&root);
    let now = OffsetDateTime::UNIX_EPOCH;
    let id = run.metadata.id;
    let selection = TaskCardSelection::Recent(id);
    for attempt in 1..=2 {
        let sequence = run
            .metadata
            .record_step_execution_start("replan", attempt, now);
        run.metadata
            .complete_step_execution(sequence, now + time::Duration::seconds(5));
    }
    run.metadata.step_mut("implement").unwrap().status = StepStatus::Completed;
    let store = ArtifactStore::create(&root, &run.metadata).unwrap();
    for sequence in 1..=2 {
        let dir = store.execution(sequence).unwrap().root();
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("transcript.md"),
            encoded_transcript(&TranscriptEvent::agent("Revision")),
        )
        .unwrap();
    }
    fs::write(
        store.execution(1).unwrap().root().join("replan.md"),
        "Older revision",
    )
    .unwrap();
    let mut app = test_app(root);
    app.dashboard_max_age_hours = 1;
    app.dashboard_max_age_hours_config = Some(1);
    app.refresh_tasks();
    let mut browser = None;
    for (scope, expected) in [
        (TaskDetailHitScope::Dashboard, "02-replan/transcript.md"),
        (TaskDetailHitScope::Dashboard, "02-replan/replan.md"),
        (TaskDetailHitScope::ArchivedTasks, "02-replan/replan.md"),
    ] {
        if scope == TaskDetailHitScope::ArchivedTasks {
            app.recent_tasks[0].metadata.updated_at =
                OffsetDateTime::now_utc() - time::Duration::hours(24);
        }
        let hit = rendered_step_hit(&mut app, scope, selection, "replan");
        click_card_step(&mut app, &hit);
        let tab = app.active_tab_id().unwrap();
        assert_eq!(*browser.get_or_insert(tab), tab);
        let state = app.task_output_state_for_tab(tab).unwrap();
        assert!(
            matches!(&state.entries[state.selected_output], TaskOutputEntry::File { step_id, path, .. }
            if step_id == "replan" && path == expected),
            "{:?}",
            state.entries
        );
        fs::write(
            store.execution(2).unwrap().root().join("replan.md"),
            "New revision",
        )
        .unwrap();
    }
    let hit = rendered_step_hit(
        &mut app,
        TaskDetailHitScope::ArchivedTasks,
        selection,
        "implement",
    );
    click_card_step(&mut app, &hit);
    assert_eq!(
        app.pending_completion_result_dialog().unwrap().step_id,
        "implement"
    );
}

#[test]
fn dashboard_optional_step_hit_rejects_shifted_step_and_replaced_child() {
    let (_temp, root) = temp_root();
    let (parent, mut first, mut second) = dashboard_subtask_group_tasks(
        &root,
        TaskStatus::Running,
        TaskStatus::Running,
        TaskStatus::Running,
    );
    let selection = TaskCardSelection::Recent(parent.metadata.id);
    for child in [&mut first, &mut second] {
        let mut run = plan_review_card(&root);
        run.metadata.id = child.metadata.id;
        run.metadata.parent_subtask = child.metadata.parent_subtask.take();
        run.metadata.status = TaskStatus::Running;
        run.metadata.step_mut("implement").unwrap().status = StepStatus::Completed;
        child.metadata = run.metadata;
    }
    let mut app = test_app(root);
    app.recent_tasks = vec![parent, first, second];
    let hit = rendered_step_hit(
        &mut app,
        TaskDetailHitScope::Dashboard,
        selection,
        "implement",
    );
    let tab = app.active_tab_id();
    app.recent_tasks[1].metadata.record_step_execution_start(
        "replan",
        1,
        OffsetDateTime::UNIX_EPOCH,
    );
    click_card_step(&mut app, &hit);
    assert_eq!(app.active_tab_id(), tab);
    assert!(app.pending_completion_result_dialog().is_none());
    app.recent_tasks[2].metadata.record_step_execution_start(
        "replan",
        1,
        OffsetDateTime::UNIX_EPOCH,
    );
    let hit = rendered_step_hit(&mut app, TaskDetailHitScope::Dashboard, selection, "replan");
    app.recent_tasks[1].metadata.status = TaskStatus::Completed;
    click_card_step(&mut app, &hit);
    assert_eq!(app.active_tab_id(), tab);
    let hit = rendered_step_hit(&mut app, TaskDetailHitScope::Dashboard, selection, "replan");
    click_card_step(&mut app, &hit);
    assert!(
        matches!(active_tab_kind(&app), Some(MainTabKind::Task(tab)) if tab.task_id == app.recent_tasks[2].metadata.id)
    );
}

#[test]
fn dashboard_replan_projection_retains_history_and_recovers_without_repaint_io() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    app.set_side_panel_visible(false);
    app.icon_mode = IconMode::Ascii;
    app.open_core_tab(MainView::Dashboard);
    let mut run = plan_review_card(&root);
    run.metadata.favorite = true;
    let epoch = OffsetDateTime::UNIX_EPOCH;
    let id = run.metadata.id;
    let first = run.metadata.record_step_execution_start("replan", 1, epoch);
    run.metadata
        .complete_step_execution(first, epoch + time::Duration::seconds(5));
    let second = run.metadata.record_step_execution_start("replan", 2, epoch);
    run.metadata
        .complete_step_execution(second, epoch - time::Duration::seconds(1));
    let store = ArtifactStore::create(&root, &run.metadata).unwrap();
    let audit_path = |sequence| {
        let dir = store
            .root()
            .join(&run.metadata.execution(sequence).unwrap().execution_dir);
        fs::create_dir_all(&dir).unwrap();
        dir.join("harness-invocations.json")
    };
    let write_audit = |sequence, tokens_read| {
        let mut audit = dashboard_harness_invocation_audit(
            "replan",
            1,
            HarnessInvocationStatus::Completed,
            "gpt-5.3-codex",
            StepUsageMetrics {
                tokens_read,
                ..Default::default()
            },
        );
        audit.attempt = sequence;
        audit.completed_at = Some(epoch + time::Duration::seconds(7));
        write_json(audit_path(sequence), &[audit]).unwrap();
    };
    let snapshot = |app: &TuiApp| {
        load_task_dashboard_snapshot(
            &root,
            app.recent_task_cache.clone(),
            app.dashboard_audit_cache.clone(),
            Vec::new(),
            crate::tui::task_cost::PricingPeriod::current(),
        )
        .unwrap()
    };
    let publish = |app: &mut TuiApp, result, stale| {
        let generation = app.task_dashboard_projection.begin_refresh().unwrap();
        if stale {
            app.task_dashboard_projection.invalidate();
        }
        app.handle_projection_message(
            TuiProjectionMessage::TaskDashboard { generation, result },
            None,
        );
    };
    let check = |app: &mut TuiApp, timer: &str, cost: &str| {
        reset_projection_load_counts();
        let _guard = crate::tui::guarded_fs::forbid_io();
        for width in [160, 160, 85, 160] {
            let text = render_to_text(app, width, 40);
            assert!(text.contains("H replan") && text.contains(timer), "{text}");
            assert_eq!(text.matches(cost).count(), 2, "{text}");
        }
        assert_eq!(projection_load_count(), 0);
        assert_eq!(dashboard_audit_load_count(), 0);
    };
    let missing = snapshot(&app);
    assert_eq!(missing.tasks.len(), 1);
    publish(&mut app, Ok(Box::new(missing)), false);
    check(&mut app, "5s+", "$--");
    // Cold admission validates all retained records. Exercise an audit that
    // becomes unreadable after the metadata has been accepted and cached.
    fs::write(audit_path(second), "broken").unwrap();
    write_audit(first, 1_000_000);
    let partial = snapshot(&app);
    publish(&mut app, Ok(Box::new(partial)), false);
    check(&mut app, "5s+", "$1.75+");
    write_audit(second, 2_000_000);
    let ready = snapshot(&app);
    publish(&mut app, Ok(Box::new(ready.clone())), true);
    check(&mut app, "5s+", "$1.75+");
    publish(&mut app, Err("projection failure".into()), false);
    assert!(app.task_dashboard_projection.warning().is_some());
    check(&mut app, "5s+", "$1.75+");
    publish(&mut app, Ok(Box::new(ready)), false);
    assert!(app.task_dashboard_projection.warning().is_none());
    check(&mut app, "12s", "$5.25");
    let projection = &app.dashboard_task_projections[&id];
    assert_eq!(projection.cost.known_usd, 5.25);
    assert_eq!(projection.steps["replan"].cost.known_usd, 5.25);
}

#[test]
fn dashboard_replan_live_and_recorded_costs_count_once_in_folded_card() {
    use crate::acp::live_usage::{InvocationKey, LiveSegment};
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let (parent, mut first, second) = dashboard_subtask_group_tasks(
        &root,
        TaskStatus::Running,
        TaskStatus::Completed,
        TaskStatus::Running,
    );
    first.metadata.steps = vec![dashboard_priced_step(
        "done",
        Some(HarnessKind::FakeCodex),
        "gpt-5.3-codex",
        StepUsageMetrics {
            tokens_read: 1_000_000,
            ..Default::default()
        },
    )];
    let mut run = plan_review_card(&root);
    let id = second.metadata.id;
    run.metadata.id = id;
    run.metadata.parent_subtask = second.metadata.parent_subtask;
    run.task_dir = second.task_dir;
    run.metadata.status = TaskStatus::Running;
    let epoch = OffsetDateTime::UNIX_EPOCH;
    let write_audit = |dir: &Utf8Path, attempt, tokens_read| {
        let mut audit = dashboard_harness_invocation_audit(
            "replan",
            1,
            HarnessInvocationStatus::Completed,
            "Gemini Neon",
            StepUsageMetrics {
                tokens_read,
                ..Default::default()
            },
        );
        audit.attempt = attempt;
        audit.harness = HarnessKind::Antigravity;
        audit.actual = None;
        fs::create_dir_all(dir).unwrap();
        write_json(dir.join("harness-invocations.json"), &[audit]).unwrap();
    };
    for (attempt, seconds) in [(1, 5), (2, 7)] {
        let sequence = run
            .metadata
            .record_step_execution_start("replan", attempt, epoch);
        run.metadata
            .complete_step_execution(sequence, epoch + time::Duration::seconds(seconds));
        let dir = run
            .task_dir
            .join(&run.metadata.execution(sequence).unwrap().execution_dir);
        write_audit(&dir, attempt, 40_000 * u64::from(attempt));
    }
    app.recent_tasks = vec![parent, first, run];
    app.set_side_panel_visible(false);
    app.open_core_tab(MainView::Dashboard);
    let check = |app: &mut TuiApp, step: &str, group: &str| {
        project_fixture_tasks(app);
        let text = render_to_text(app, 160, 40);
        assert!(text.contains(step) && text.contains(group), "{text}");
    };
    // The sibling costs $1.75. Historical Replan costs $0.12 + $0.24.
    check(&mut app, "$0.36", "$2.11");
    let run = &mut app.recent_tasks[2];
    let boundary = run.metadata.record_step_execution_start("plan", 2, epoch);
    let mut replan =
        StepTaskMetadata::pending(run.metadata.graph.as_ref().unwrap().step("replan").unwrap());
    replan.attempts = 3;
    replan.status = StepStatus::Running;
    replan.retry_state.original_plan = Some(boundary);
    run.metadata.steps.insert(1, replan);
    let execution = run.metadata.record_step_execution_start("replan", 3, epoch);
    let dir = run
        .task_dir
        .join(&run.metadata.execution(execution).unwrap().execution_dir);
    let entry = app.live_acp_usage.register(
        InvocationKey {
            task: id,
            step: "replan".into(),
            execution,
            invocation: 1,
        },
        None,
    );
    entry.handle.lock().prompts.insert(
        1,
        vec![LiveSegment {
            model: Some("Gemini Neon".into()),
            input_chars: 160_000,
            ..Default::default()
        }],
    );
    check(&mut app, "≈$0.48", "≈$2.23");
    write_audit(&dir, 3, 80_000);
    check(&mut app, "$0.60", "$2.35");
    assert!(!app.live_step_costs.contains_key(&id));
}

#[test]
fn dashboard_optional_schedule_changes_invalidate_warm_frames_without_io() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let run = plan_review_card(&root);
    let graph = run.metadata.graph.as_ref().unwrap();
    let mut replan = StepTaskMetadata::pending(graph.step("replan").unwrap());
    let refactor = StepTaskMetadata::pending(graph.step("refactor").unwrap());
    let invocation = dashboard_priced_step(
        "refactor",
        Some(HarnessKind::FakeCodex),
        "gpt-5.3-codex",
        Default::default(),
    )
    .latest_harness_invocation;
    app.recent_tasks = vec![run];
    app.icon_mode = IconMode::Ascii;
    app.open_core_tab(MainView::Dashboard);
    reset_projection_load_counts();
    let _guard = crate::tui::guarded_fs::forbid_io();
    let check = |app: &mut TuiApp, symbol: Option<&str>, refactor: bool| {
        for width in [160, 160, 100, 160] {
            let text = render_to_text(app, width, 40);
            assert_eq!(
                text.matches(" replan").count(),
                usize::from(symbol.is_some()),
                "{text}"
            );
            if let Some(symbol) = symbol {
                assert!(text.contains(&format!("{symbol} replan")), "{text}");
            }
            assert_eq!(text.contains(" refactor"), refactor, "{text}");
        }
    };
    check(&mut app, None, false);
    app.recent_tasks[0].metadata.steps.insert(1, replan.clone());
    check(&mut app, Some("."), false);
    app.recent_tasks[0].metadata.steps.insert(3, refactor);
    check(&mut app, Some("."), true);
    app.recent_tasks[0].metadata.steps[3].status = StepStatus::Skipped;
    check(&mut app, Some("."), false);
    app.recent_tasks[0].metadata.steps[3].latest_harness_invocation = invocation;
    check(&mut app, Some("."), true);
    let metadata = &mut app.recent_tasks[0].metadata;
    metadata.steps.remove(3);
    metadata.steps.remove(1);
    metadata.record_step_execution_start("replan", 1, OffsetDateTime::UNIX_EPOCH);
    check(&mut app, Some("H"), false);
    let metadata = &mut app.recent_tasks[0].metadata;
    replan.retry_state.original_plan =
        Some(metadata.record_step_execution_start("plan", 2, OffsetDateTime::UNIX_EPOCH));
    replan.attempts = 1;
    metadata.steps.insert(1, replan);
    check(&mut app, Some("R"), false);
    assert_eq!(projection_load_count(), 0);
    assert_eq!(dashboard_audit_load_count(), 0);
}

#[test]
fn dashboard_card_abort_suppresses_step_failure_dialog_for_stopped_finish() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    let (task_id, task_dir) = write_step_error_task(
        &root,
        "stopped after abort",
        TaskStatus::Stopped,
        &[("implement", Some("aborted step error"))],
    );
    let task_key = seed_active_task_for_finished_task(&mut app, task_id, task_dir.clone());
    confirm_dashboard_abort_for_task(&mut app, task_key, &app_tx, &log_tx);

    finish_task_ok(&mut app, task_key, task_id, task_dir, TaskStatus::Stopped);
    show_dashboard_for_modal(&mut app);
    let text = render_to_text(&mut app, 120, 32);

    assert!(app.pending_step_failure_dialog().is_none());
    assert!(!text.contains("Step failed"), "{text}");
    let expected_status = format!("task {task_id} Stopped");
    assert_eq!(
        app.status_message.as_deref(),
        Some(expected_status.as_str())
    );
}

#[test]
fn dashboard_card_abort_suppresses_step_failure_dialog_for_aborted_error_finish() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    let (task_id, task_dir) = write_step_error_task(
        &root,
        "error after abort",
        TaskStatus::Failed,
        &[("implement", Some("aborted step error"))],
    );
    let task_key = seed_active_task_for_finished_task(&mut app, task_id, task_dir);
    confirm_dashboard_abort_for_task(&mut app, task_key, &app_tx, &log_tx);

    app.handle_tui_message(TuiMessage::Task(TuiTaskMessage::Finished {
        task_key,
        result: Err("aborted by user".to_owned()),
    }));
    show_dashboard_for_modal(&mut app);
    let text = render_to_text(&mut app, 120, 32);

    assert!(app.pending_step_failure_dialog().is_none());
    assert!(!text.contains("Step failed"), "{text}");
    assert_eq!(app.error_message.as_deref(), Some("aborted by user"));
    assert_eq!(
        app.run_action_errors.get(&task_id).map(String::as_str),
        Some("aborted by user")
    );
}

#[test]
fn dashboard_active_cards_hide_terminal_action_and_t_shortcut_opens_live_output() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, _) = test_app_with_channels(root);
    let (task_key, _) = seed_active_task_tab(&mut app, "active dashboard run");
    app.open_core_tab(MainView::Dashboard);

    let text = render_to_text(&mut app, 140, 28);

    assert!(!text.contains(" term "));
    assert!(!text.contains("[open]"));
    assert!(!text.contains("[log]"));
    assert!(app.layout.main_content_hits.iter().any(|hit| {
        matches!(hit.kind, MainContentHitKind::DashboardAction {
            selection: TaskCardSelection::Active(key),
            action: DashboardCardAction::Abort,
        } if key == task_key)
    }));
    assert!(app.layout.main_content_hits.iter().all(|hit| {
        !matches!(hit.kind, MainContentHitKind::DashboardAction {
            selection: TaskCardSelection::Active(key),
            action,
        } if key == task_key && action != DashboardCardAction::Abort)
    }));

    app.selected_task_card = Some(TaskCardSelection::Active(task_key));
    drive_core_tab_key(
        &mut app,
        MainView::Dashboard,
        KeyEvent::new(KeyCode::Char('l'), KeyModifiers::NONE),
        &app_tx,
    );

    assert!(app.error_message.is_none());
    assert!(app.task_label_editor.is_none());
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Core(MainView::Dashboard))
    ));

    app.selected_task_card = Some(TaskCardSelection::Active(task_key));
    drive_core_tab_key(
        &mut app,
        MainView::Dashboard,
        KeyEvent::new(KeyCode::Char('t'), KeyModifiers::NONE),
        &app_tx,
    );

    assert!(app.error_message.is_none());
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::ActiveTask(tab)) if tab.task_key == Some(task_key)
    ));
}

#[test]
fn mouse_click_selects_dashboard_card_and_active_abort_action() {
    let (_temp, root) = temp_root();
    let task_id = uuid::Uuid::new_v4();
    write_task_with_id(&root, task_id, "mouse-run", TaskStatus::Completed);
    let mut app = test_app(root);
    let (task_key, _) = seed_active_task_tab(&mut app, "active mouse run");
    app.open_core_tab(MainView::Dashboard);
    render_to_text(&mut app, 140, 36);

    let card = main_hit(
        &app,
        |kind| matches!(kind, MainContentHitKind::DashboardCard(TaskCardSelection::Recent(id)) if *id == task_id),
    );
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        card.area.x,
        card.area.y,
    ));
    app.handle_mouse_event(mouse(
        MouseEventKind::Up(MouseButton::Left),
        card.area.x,
        card.area.y,
    ));

    assert_eq!(
        app.selected_task_card,
        Some(TaskCardSelection::Recent(task_id))
    );
    assert_eq!(app.dashboard_focus, DashboardFocus::Timeline);

    render_to_text(&mut app, 140, 36);
    let abort = main_hit(&app, |kind| {
        matches!(
            kind,
            MainContentHitKind::DashboardAction {
                selection: TaskCardSelection::Active(key),
                action: DashboardCardAction::Abort,
            } if *key == task_key
        )
    });
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        abort.area.x,
        abort.area.y,
    ));

    assert_eq!(
        app.selected_task_card,
        Some(TaskCardSelection::Active(task_key))
    );
    assert!(matches!(
        app.confirmation.as_ref().map(|(_, action)| action),
        Some(ConfirmAction::AbortTask { task_key: key, .. }) if *key == task_key
    ));
}

#[test]
fn mouse_double_click_activates_dashboard_task_cards() {
    let (_temp, root) = temp_root();
    let task_id = uuid::Uuid::new_v4();
    write_task_with_id(&root, task_id, "mouse-run", TaskStatus::Completed);
    let mut app = test_app(root);
    app.open_core_tab(MainView::Dashboard);
    render_to_text(&mut app, 120, 24);
    let run = main_hit_with_scope(
        &app,
        TaskDetailHitScope::Dashboard,
        |kind| matches!(kind, MainContentHitKind::DashboardCard(TaskCardSelection::Recent(id)) if *id == task_id),
    );
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        run.area.x,
        run.area.y,
    ));
    app.handle_mouse_event(mouse(
        MouseEventKind::Up(MouseButton::Left),
        run.area.x,
        run.area.y,
    ));
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        run.area.x,
        run.area.y,
    ));
    app.handle_mouse_event(mouse(
        MouseEventKind::Up(MouseButton::Left),
        run.area.x,
        run.area.y,
    ));

    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Task(tab)) if tab.task_id == task_id
    ));
}

#[test]
fn dashboard_card_drag_after_click_does_not_double_click_open() {
    let (_temp, root) = temp_root();
    let run = dashboard_recent_task(&root, "drag should not open", TaskStatus::Completed);
    let task_id = run.metadata.id;
    let mut app = test_app(root);
    app.recent_tasks = vec![run];
    app.open_core_tab(MainView::Dashboard);

    render_to_text(&mut app, 140, 30);
    let card = main_hit_with_scope(
        &app,
        TaskDetailHitScope::Dashboard,
        |kind| matches!(kind, MainContentHitKind::DashboardCard(TaskCardSelection::Recent(id)) if *id == task_id),
    );
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        card.area.x,
        card.area.y,
    ));
    app.handle_mouse_event(mouse(
        MouseEventKind::Up(MouseButton::Left),
        card.area.x,
        card.area.y,
    ));

    let title_y = card.area.y.saturating_add(1);
    let start_x = card.area.x.saturating_add(3);
    let end_x = start_x.saturating_add(10);
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        start_x,
        title_y,
    ));
    app.handle_mouse_event(mouse(
        MouseEventKind::Drag(MouseButton::Left),
        end_x,
        title_y,
    ));
    app.handle_mouse_event(mouse(MouseEventKind::Up(MouseButton::Left), end_x, title_y));

    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Core(MainView::Dashboard))
    ));
    assert_eq!(
        app.selected_task_card,
        Some(TaskCardSelection::Recent(task_id))
    );
}

#[test]
fn dashboard_card_drag_selection_copies_visible_text() {
    let (_temp, root) = temp_root();
    let run = dashboard_recent_task(&root, "selectable dashboard card", TaskStatus::Completed);
    let task_id = run.metadata.id;
    let mut app = test_app(root);
    let (app_tx, _) = mpsc::unbounded_channel();
    app.recent_tasks = vec![run];
    app.open_core_tab(MainView::Dashboard);
    take_test_clipboard_text();

    render_to_text(&mut app, 140, 30);
    let card = main_hit_with_scope(
        &app,
        TaskDetailHitScope::Dashboard,
        |kind| matches!(kind, MainContentHitKind::DashboardCard(TaskCardSelection::Recent(id)) if *id == task_id),
    );
    let title_y = card.area.y.saturating_add(1);
    let start_x = card.area.x.saturating_add(3);
    let end_x = start_x.saturating_add(9);
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        start_x,
        title_y,
    ));
    app.handle_mouse_event(mouse(
        MouseEventKind::Drag(MouseButton::Left),
        end_x,
        title_y,
    ));
    app.handle_mouse_event(mouse(MouseEventKind::Up(MouseButton::Left), end_x, title_y));

    drive_core_tab_key(&mut app, MainView::Dashboard, ctrl_key('c'), &app_tx);

    assert_eq!(take_test_clipboard_text().as_deref(), Some("Selectable"));
    assert_eq!(app.status_message.as_deref(), Some("copied card text"));
}

#[test]
fn dashboard_card_drag_selection_in_inactive_pane_focuses_card_tab_for_copy() {
    let (_temp, root) = temp_root();
    let run = dashboard_recent_task(&root, "selectable inactive pane", TaskStatus::Completed);
    let task_id = run.metadata.id;
    let store = QueueStore::new(root.clone());
    let queue_item = test_queue_item("copy-guard");
    let queue_item_id = queue_item.id;
    store.write_item(&queue_item).unwrap();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    app.recent_tasks = vec![run];
    app.open_core_tab(MainView::Dashboard);
    let dashboard_tab_id = app.active_pane_tab_id().unwrap();
    app.open_core_tab(MainView::Queue);
    let queue_tab_id = app.active_pane_tab_id().unwrap();
    render_to_text(&mut app, 140, 30);
    app.split_active_pane_right();
    take_test_clipboard_text();

    render_to_text(&mut app, 140, 30);
    assert_eq!(app.active_pane_tab_id(), Some(queue_tab_id));
    let card = main_hit_with_scope(
        &app,
        TaskDetailHitScope::Dashboard,
        |kind| matches!(kind, MainContentHitKind::DashboardCard(TaskCardSelection::Recent(id)) if *id == task_id),
    );
    assert_eq!(card.tab_id, dashboard_tab_id);
    assert_ne!(card.pane_id, app.active_pane_id);
    let title_y = card.area.y.saturating_add(1);
    let start_x = card.area.x.saturating_add(3);
    let end_x = start_x.saturating_add(9);
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        start_x,
        title_y,
    ));
    app.handle_mouse_event(mouse(
        MouseEventKind::Drag(MouseButton::Left),
        end_x,
        title_y,
    ));
    app.handle_mouse_event(mouse(MouseEventKind::Up(MouseButton::Left), end_x, title_y));

    assert_eq!(app.active_pane_id, card.pane_id);
    assert_eq!(app.active_pane_tab_id(), Some(dashboard_tab_id));
    app.handle_key(ctrl_key('c'), &app_tx, &log_tx).unwrap();

    assert_eq!(take_test_clipboard_text().as_deref(), Some("Selectable"));
    assert_eq!(app.status_message.as_deref(), Some("copied card text"));
    assert_eq!(
        store.read_item(queue_item_id).unwrap().status,
        QueueItemStatus::Pending
    );
}

#[test]
fn dashboard_keyboard_copy_uses_retained_card_selection_after_arrow_moves_selection() {
    let (_temp, root) = temp_root();
    let now = OffsetDateTime::now_utc();
    let mut first =
        dashboard_recent_task(&root, "selectable dashboard card", TaskStatus::Completed);
    first.metadata.updated_at = now;
    set_dashboard_card_completion_time(&mut first, now - time::Duration::minutes(2));
    let first_id = first.metadata.id;
    let mut second = dashboard_recent_task(&root, "other dashboard card", TaskStatus::Completed);
    second.metadata.updated_at = now - time::Duration::minutes(1);
    set_dashboard_card_completion_time(&mut second, now - time::Duration::minutes(1));
    let second_id = second.metadata.id;
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.set_side_panel_visible(false);
    app.recent_tasks = vec![first, second];
    app.open_core_tab(MainView::Dashboard);
    app.selected_task_card = Some(TaskCardSelection::Recent(first_id));
    render_to_text(&mut app, 180, 32);
    let card = main_hit_with_scope(
        &app,
        TaskDetailHitScope::Dashboard,
        |kind| matches!(kind, MainContentHitKind::DashboardCard(TaskCardSelection::Recent(id)) if *id == first_id),
    );
    let title_y = card.area.y.saturating_add(1);
    let start_x = card.area.x.saturating_add(3);
    let end_x = start_x.saturating_add(9);
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        start_x,
        title_y,
    ));
    app.handle_mouse_event(mouse(
        MouseEventKind::Drag(MouseButton::Left),
        end_x,
        title_y,
    ));
    app.handle_mouse_event(mouse(MouseEventKind::Up(MouseButton::Left), end_x, title_y));
    let selection_before = app.dashboard_card_text_selection.clone();
    assert!(
        selection_before
            .as_ref()
            .is_some_and(|selection| selection.has_selection())
    );
    assert_eq!(
        selection_before
            .as_ref()
            .map(|selection| selection.target.selection),
        Some(TaskCardSelection::Recent(first_id))
    );

    drive_core_tab_key(
        &mut app,
        MainView::Dashboard,
        KeyEvent::new(KeyCode::Left, KeyModifiers::NONE),
        &app_tx,
    );
    assert_eq!(
        app.selected_task_card,
        Some(TaskCardSelection::Recent(second_id))
    );
    render_to_text(&mut app, 180, 32);
    assert_eq!(app.dashboard_card_text_selection, selection_before);
    take_test_clipboard_text();
    app.handle_key(ctrl_key('c'), &app_tx, &log_tx).unwrap();
    assert_eq!(take_test_clipboard_text().as_deref(), Some("Selectable"));
    assert_eq!(app.status_message.as_deref(), Some("copied card text"));
    assert_eq!(app.dashboard_card_text_selection, selection_before);
}

#[test]
fn dashboard_and_archived_card_right_click_copies_retained_selection_without_focus_change() {
    let (_temp, root) = temp_root();
    let recent = dashboard_recent_task(&root, "selectable dashboard card", TaskStatus::Completed);
    let recent_id = recent.metadata.id;
    let mut archived =
        dashboard_recent_task(&root, "selectable archived card", TaskStatus::Completed);
    archived.metadata.updated_at = OffsetDateTime::now_utc() - time::Duration::hours(24);
    let archived_id = archived.metadata.id;
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.set_side_panel_visible(false);
    app.recent_tasks = vec![recent, archived];
    app.open_core_tab(MainView::Dashboard);
    let dashboard_tab_id = app.active_pane_tab_id().unwrap();
    app.open_core_tab(MainView::ArchivedTasks);
    render_to_text(&mut app, 200, 36);
    app.split_active_pane_right();
    render_to_text(&mut app, 200, 36);
    let archived_pane = app.active_pane_id;
    let archived_tab_id = app.active_pane_tab_id().unwrap();
    assert_ne!(dashboard_tab_id, archived_tab_id);
    let dashboard_pane = app.pane_tree.pane_for_tab(dashboard_tab_id).unwrap();
    assert_ne!(dashboard_pane, archived_pane);

    let dashboard_card = main_hit_with_scope(
        &app,
        TaskDetailHitScope::Dashboard,
        |kind| matches!(kind, MainContentHitKind::DashboardCard(TaskCardSelection::Recent(id)) if *id == recent_id),
    );
    assert_eq!(dashboard_card.pane_id, dashboard_pane);
    app.status_message = None;
    app.error_message = None;
    take_test_clipboard_text();
    let no_selection_point = (
        dashboard_card.area.x.saturating_add(3),
        dashboard_card.area.y.saturating_add(1),
    );
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Right),
        no_selection_point.0,
        no_selection_point.1,
    ));
    assert!(take_test_clipboard_text().is_none());
    assert_eq!(app.status_message, None);
    assert_eq!(app.error_message, None);
    assert_eq!(app.active_pane_id, archived_pane);
    assert_eq!(app.active_pane_tab_id(), Some(archived_tab_id));

    app.focus_pane(dashboard_pane);
    render_to_text(&mut app, 200, 36);
    let dashboard_card = main_hit_with_scope(
        &app,
        TaskDetailHitScope::Dashboard,
        |kind| matches!(kind, MainContentHitKind::DashboardCard(TaskCardSelection::Recent(id)) if *id == recent_id),
    );
    let title_y = dashboard_card.area.y.saturating_add(1);
    let start_x = dashboard_card.area.x.saturating_add(3);
    let end_x = start_x.saturating_add(9);
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        start_x,
        title_y,
    ));
    app.handle_mouse_event(mouse(
        MouseEventKind::Drag(MouseButton::Left),
        end_x,
        title_y,
    ));
    app.handle_mouse_event(mouse(MouseEventKind::Up(MouseButton::Left), end_x, title_y));
    let dashboard_target = app.dashboard_card_text_selection.as_ref().unwrap().target;
    assert_eq!(
        dashboard_target.selection,
        TaskCardSelection::Recent(recent_id)
    );
    assert_eq!(dashboard_target.scope, TaskDetailHitScope::Dashboard);
    assert_eq!(dashboard_target.pane_id, dashboard_pane);

    app.focus_pane(archived_pane);
    render_to_buffer(&mut app, 200, 36);
    assert_eq!(app.active_pane_id, archived_pane);
    assert_eq!(app.active_pane_tab_id(), Some(archived_tab_id));
    let dashboard_body = app
        .layout
        .dashboard_card_text_body_hits
        .iter()
        .find(|hit| hit.target == dashboard_target)
        .copied()
        .expect("visible unfocused dashboard card body");
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Right),
        dashboard_body.area.right().saturating_sub(1),
        dashboard_body.area.bottom().saturating_sub(1),
    ));
    assert_eq!(take_test_clipboard_text().as_deref(), Some("Selectable"));
    assert_eq!(app.status_message.as_deref(), Some("copied card text"));
    assert_eq!(app.error_message, None);
    assert_eq!(app.active_pane_id, archived_pane);
    assert_eq!(app.active_pane_tab_id(), Some(archived_tab_id));
    assert_eq!(app.focus_pane, FocusPane::Main);
    assert_eq!(
        app.dashboard_card_text_selection.as_ref().map(|s| s.target),
        Some(dashboard_target)
    );
    assert!(
        app.dashboard_card_text_selection
            .as_ref()
            .unwrap()
            .has_selection()
    );

    app.status_message = None;
    app.error_message = None;
    let archived_card = main_hit_with_scope(
        &app,
        TaskDetailHitScope::ArchivedTasks,
        |kind| matches!(kind, MainContentHitKind::DashboardCard(TaskCardSelection::Recent(id)) if *id == archived_id),
    );
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Right),
        archived_card.area.x.saturating_add(3),
        archived_card.area.y.saturating_add(1),
    ));
    assert!(take_test_clipboard_text().is_none());
    assert_eq!(app.status_message, None);
    assert_eq!(app.error_message, None);
    assert_eq!(app.active_pane_id, archived_pane);
    assert_eq!(app.active_pane_tab_id(), Some(archived_tab_id));

    app.error_message = None;
    let dashboard_control = app
        .layout
        .main_content_hits
        .iter()
        .find(|hit| {
            hit.pane_id == dashboard_pane
                && matches!(
                    hit.kind,
                    MainContentHitKind::DashboardAction { selection, .. }
                        if selection == dashboard_target.selection
                )
        })
        .cloned()
        .expect("dashboard card control");
    app.status_message = None;
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Right),
        dashboard_control.area.x,
        dashboard_control.area.y,
    ));
    assert!(take_test_clipboard_text().is_none());
    assert_eq!(app.status_message, None);
    assert_eq!(app.error_message, None);
    assert_eq!(
        app.dashboard_card_text_selection.as_ref().map(|s| s.target),
        Some(dashboard_target)
    );

    let archived_card = main_hit_with_scope(
        &app,
        TaskDetailHitScope::ArchivedTasks,
        |kind| matches!(kind, MainContentHitKind::DashboardCard(TaskCardSelection::Recent(id)) if *id == archived_id),
    );
    let title_y = archived_card.area.y.saturating_add(1);
    let start_x = archived_card.area.x.saturating_add(3);
    let end_x = start_x.saturating_add(9);
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        start_x,
        title_y,
    ));
    app.handle_mouse_event(mouse(
        MouseEventKind::Drag(MouseButton::Left),
        end_x,
        title_y,
    ));
    app.handle_mouse_event(mouse(MouseEventKind::Up(MouseButton::Left), end_x, title_y));
    let archived_target = app.dashboard_card_text_selection.as_ref().unwrap().target;
    assert_eq!(archived_target.scope, TaskDetailHitScope::ArchivedTasks);
    assert_eq!(archived_target.pane_id, archived_pane);
    assert_eq!(
        archived_target.selection,
        TaskCardSelection::Recent(archived_id)
    );
    let archived_body = app
        .layout
        .dashboard_card_text_body_hits
        .iter()
        .find(|hit| hit.target == archived_target)
        .copied()
        .expect("focused archived card body");
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Right),
        archived_body.area.right().saturating_sub(1),
        archived_body.area.bottom().saturating_sub(1),
    ));
    assert_eq!(take_test_clipboard_text().as_deref(), Some("Selectable"));
    assert_eq!(app.status_message.as_deref(), Some("copied card text"));
    assert_eq!(app.active_pane_id, archived_pane);
    assert_eq!(app.active_pane_tab_id(), Some(archived_tab_id));
    assert_eq!(app.focus_pane, FocusPane::Main);
    assert_eq!(
        app.dashboard_card_text_selection.as_ref().map(|s| s.target),
        Some(archived_target)
    );
    let _ = (app_tx, log_tx);
}

#[test]
fn dashboard_card_ctrl_a_copies_focused_card_visible_text() {
    let (_temp, root) = temp_root();
    let mut run = dashboard_recent_task(&root, "ctrl select all card", TaskStatus::Completed);
    run.metadata.favorite = true;
    let task_id = run.metadata.id;
    let mut app = test_app(root);
    let (app_tx, _) = mpsc::unbounded_channel();
    app.recent_tasks = vec![run];
    app.selected_task_card = Some(TaskCardSelection::Recent(task_id));
    app.open_core_tab(MainView::Dashboard);
    take_test_clipboard_text();

    render_to_text(&mut app, 140, 30);
    drive_core_tab_key(&mut app, MainView::Dashboard, ctrl_key('a'), &app_tx);
    drive_core_tab_key(&mut app, MainView::Dashboard, ctrl_key('c'), &app_tx);

    let copied = take_test_clipboard_text().expect("copied card text");
    assert!(copied.contains("Ctrl select all card"), "{copied}");
    assert!(copied.contains("COMPLETED"), "{copied}");
    assert!(!copied.contains("★"), "{copied}");
    assert!(!copied.contains("☆"), "{copied}");
    assert!(!copied.contains("fav"), "{copied}");
}

#[test]
fn dashboard_card_ctrl_c_without_selection_does_not_cleanup() {
    let (_temp, root) = temp_root();
    let run = dashboard_recent_task(&root, "cleanup must not run", TaskStatus::Completed);
    let task_id = run.metadata.id;
    let mut app = test_app(root);
    let (app_tx, _) = mpsc::unbounded_channel();
    app.recent_tasks = vec![run];
    app.selected_task_card = Some(TaskCardSelection::Recent(task_id));
    app.open_core_tab(MainView::Dashboard);
    take_test_clipboard_text();

    render_to_text(&mut app, 140, 30);
    drive_core_tab_key(&mut app, MainView::Dashboard, ctrl_key('c'), &app_tx);

    assert_eq!(
        app.status_message.as_deref(),
        Some("select card text first")
    );
    assert!(app.confirmation.is_none());
    assert!(take_test_clipboard_text().is_none());
}
