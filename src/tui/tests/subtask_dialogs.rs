use super::*;

fn plan_group_fixture(
    root: &Utf8Path,
    phase: crate::artifacts::GroupPhase,
    pause: Option<&str>,
    target_status: TaskStatus,
) -> (Vec<RecentTask>, uuid::Uuid, Vec<uuid::Uuid>) {
    let created = OffsetDateTime::UNIX_EPOCH + time::Duration::days(2);
    let mut parent = dashboard_recent_task(root, "plan group parent", TaskStatus::Running);
    let parent_id = parent.metadata.id;
    parent.metadata.kind = TaskKind::Workflow;
    parent.metadata.workflow_id = crate::workflows::PLAN_IMPLEMENT_REVIEW_WORKFLOW_ID.to_owned();
    let mut runs = Vec::with_capacity(6);
    let mut children = Vec::with_capacity(5);
    let mut child_ids = Vec::with_capacity(5);
    for index in 0..5 {
        let mut child = if index == 0 {
            waiting_question_task_with_id(
                root,
                None,
                crate::workflows::PLAN_IMPLEMENT_REVIEW_WORKFLOW_ID,
                "plan",
                "Approve subtask 1?",
                UserQuestionPresentation::Question,
                created + time::Duration::minutes(1),
            )
        } else {
            let mut run = dashboard_recent_task(
                root,
                &format!("plan subtask {}", index + 1),
                if index == 1 {
                    TaskStatus::Running
                } else {
                    TaskStatus::Completed
                },
            );
            run.metadata.workflow_id =
                crate::workflows::PLAN_IMPLEMENT_REVIEW_WORKFLOW_ID.to_owned();
            run
        };
        child.metadata.status = if index == 0 {
            target_status
        } else if index == 1 {
            TaskStatus::Running
        } else {
            TaskStatus::Completed
        };
        child.metadata.parent_subtask = Some(TaskParentSubtask {
            workflow: Some(crate::artifacts::PlanMember {
                completion: None,
                retry_input: None,
                superseded_through: 0,
                inherited_digest: None,
                refreshed_digest: None,
                review_override: None,
                outcome: String::new(),
                generation: 1,
            }),
            parent_task_id: parent_id,
            index: index + 1,
            total: 5,
            title: format!("Subtask {}", index + 1),
            previous_sibling_id: child_ids.last().copied(),
        });
        let child_id = child.metadata.id;
        child_ids.push(child_id);
        children.push(TaskSubtaskRef {
            task_id: child_id,
            index: index + 1,
            title: format!("Subtask {}", index + 1),
        });
        runs.push(persist_dashboard_recent_task(root, child));
    }
    parent.metadata.subtasks = Some(TaskSubtasks {
        workflow: Some(crate::artifacts::PlanGroup {
            sequence: 1,
            attempt: 1,
            question: Some("Split the plan".to_owned()),
            markdown_digest: "digest".to_owned(),
            review_override: None,
            assessment_digest: "assessment".to_owned(),
            outcomes: Vec::new(),
            generation: 1,
            prepared: 5,
            phase,
            pause: pause.map(str::to_owned),
            answer_order: None,
            serial_predecessors: Vec::new(),
            results: Vec::new(),
            superseded: Vec::new(),
            retry_input: None,
            integration: None,
            instructions: String::new(),
        }),
        parallel: false,
        children,
    });
    runs.push(persist_dashboard_recent_task(root, parent));
    (runs, parent_id, child_ids)
}

fn set_plan_phase(
    app: &mut TuiApp,
    parent_id: uuid::Uuid,
    phase: crate::artifacts::GroupPhase,
    pause: Option<&str>,
) {
    let parent = app
        .recent_tasks
        .iter_mut()
        .find(|run| run.metadata.id == parent_id)
        .unwrap();
    let group = parent
        .metadata
        .subtasks
        .as_mut()
        .unwrap()
        .workflow
        .as_mut()
        .unwrap();
    group.phase = phase;
    group.pause = pause.map(str::to_owned);
    parent.metadata.updated_at = OffsetDateTime::now_utc();
}

fn set_task_status(app: &mut TuiApp, task_id: uuid::Uuid, status: TaskStatus) {
    let run = app
        .recent_tasks
        .iter_mut()
        .find(|run| run.metadata.id == task_id)
        .unwrap();
    run.metadata.status = status;
    run.metadata.updated_at = OffsetDateTime::now_utc();
}

fn plan_group_card(app: &TuiApp, parent_id: uuid::Uuid) -> MainContentHit {
    main_hit_with_scope(app, TaskDetailHitScope::Dashboard, |kind| {
        matches!(
            kind,
            MainContentHitKind::DashboardCard(TaskCardSelection::Recent(id)) if *id == parent_id
        )
    })
}

#[test]
fn five_child_plan_question_anchors_to_group_card() {
    let (_temp, root) = temp_root();
    let (runs, parent_id, child_ids) = plan_group_fixture(
        &root,
        crate::artifacts::GroupPhase::Executing,
        None,
        TaskStatus::WaitingForUser,
    );
    let mut app = test_app(root);
    app.icon_mode = IconMode::Unicode;
    app.recent_tasks = runs;
    app.selected_task_card = Some(TaskCardSelection::Recent(child_ids[0]));
    app.open_core_tab(MainView::Dashboard);
    let guard = super::super::guarded_fs::forbid_io();
    let buffer = render_to_buffer(&mut app, 180, 48);
    let _ = render_to_buffer(&mut app, 180, 48);
    drop(guard);

    assert_eq!(
        app.visible_task_card_dialog_owner(),
        Some(TaskCardDialogOwner {
            scope: TaskDetailHitScope::Dashboard,
            selection: TaskCardSelection::Recent(parent_id),
        })
    );
    assert_eq!(
        app.selected_task_card,
        Some(TaskCardSelection::Recent(parent_id))
    );
    let card = plan_group_card(&app, parent_id);
    assert_dashboard_connector_below(&buffer, card.area, "↑│");
    assert!(buffer_to_text(&buffer).contains("Approve subtask 1?"));
    assert!(!buffer_to_text(&buffer).contains("Subtask 1/5"));
    assert_eq!(
        app.pending_user_question_dialog()
            .map(|question| question.task_id),
        Some(child_ids[0])
    );
    assert_eq!(
        app.layout.user_question_option_hits[0].task_id,
        child_ids[0]
    );
    assert!(
        app.layout
            .main_content_hits
            .iter()
            .all(|hit| !matches!(hit.kind, MainContentHitKind::DashboardCard(TaskCardSelection::Recent(id)) if id == child_ids[0]))
    );
}

#[test]
fn grouped_question_shows_indicator_when_parent_card_displays_itself() {
    let (_temp, root) = temp_root();
    let (runs, parent_id, child_ids) = plan_group_fixture(
        &root,
        crate::artifacts::GroupPhase::Preparing,
        None,
        TaskStatus::WaitingForUser,
    );
    let mut app = test_app(root);
    app.icon_mode = IconMode::Ascii;
    app.recent_tasks = runs;
    app.selected_task_card = None;
    app.open_core_tab(MainView::Dashboard);
    let buffer = render_to_buffer(&mut app, 180, 48);
    let text = buffer_to_text(&buffer);

    assert_eq!(
        app.selected_task_card,
        Some(TaskCardSelection::Recent(parent_id))
    );
    let card = plan_group_card(&app, parent_id);
    assert_dashboard_connector_below(&buffer, card.area, "^|");
    assert!(text.contains("Approve subtask 1?"), "{text}");
    assert!(text.contains("Subtask 1/5"), "{text}");
    assert_eq!(
        app.pending_user_question_dialog()
            .map(|question| question.task_id),
        Some(child_ids[0])
    );
    assert_eq!(
        app.layout.user_question_option_hits[0].task_id,
        child_ids[0]
    );
}

#[test]
fn grouped_question_indicator_recalculates_across_child_transitions() {
    let (_temp, root) = temp_root();
    let (runs, parent_id, child_ids) = plan_group_fixture(
        &root,
        crate::artifacts::GroupPhase::Preparing,
        None,
        TaskStatus::WaitingForUser,
    );
    let mut app = test_app(root);
    app.recent_tasks = runs;
    app.open_core_tab(MainView::Dashboard);
    let first = buffer_to_text(&render_to_buffer(&mut app, 180, 48));
    assert!(first.contains("Subtask 1/5"), "{first}");
    assert_eq!(
        app.selected_task_card,
        Some(TaskCardSelection::Recent(parent_id))
    );

    set_task_status(&mut app, child_ids[0], TaskStatus::Completed);
    set_plan_phase(
        &mut app,
        parent_id,
        crate::artifacts::GroupPhase::Executing,
        None,
    );
    let second = buffer_to_text(&render_to_buffer(&mut app, 180, 48));
    assert!(second.contains("Subtask 1/5"), "{second}");
    assert_eq!(
        app.pending_user_question_dialog()
            .map(|question| question.task_id),
        Some(child_ids[0])
    );

    set_task_status(&mut app, child_ids[0], TaskStatus::WaitingForUser);
    set_task_status(&mut app, child_ids[1], TaskStatus::Completed);
    let third = buffer_to_text(&render_to_buffer(&mut app, 180, 48));
    assert!(!third.contains("Subtask 1/5"), "{third}");
    assert_eq!(
        app.pending_user_question_dialog()
            .map(|question| question.task_id),
        Some(child_ids[0])
    );
    assert_eq!(
        app.layout.user_question_option_hits[0].task_id,
        child_ids[0]
    );
}

#[test]
fn grouped_additional_confirmations_anchor_and_preserve_standalone_centering() {
    let (_temp, root) = temp_root();
    let (runs, parent_id, child_ids) = plan_group_fixture(
        &root,
        crate::artifacts::GroupPhase::Preparing,
        None,
        TaskStatus::Completed,
    );
    let mut app = test_app(root.clone());
    app.recent_tasks = runs;
    let message = "Add all 2 visible, unadded feature suggestion(s) to Backlog?".to_owned();
    app.confirmation = Some((
        message.clone(),
        ConfirmAction::AddVisibleFeatureSuggestions {
            task_id: child_ids[0],
        },
    ));
    app.open_core_tab(MainView::Dashboard);
    let buffer = render_to_buffer(&mut app, 180, 48);
    let text = buffer_to_text(&buffer);
    assert_eq!(
        app.visible_task_card_dialog_owner(),
        Some(TaskCardDialogOwner {
            scope: TaskDetailHitScope::Dashboard,
            selection: TaskCardSelection::Recent(parent_id),
        })
    );
    assert_eq!(
        app.selected_task_card,
        Some(TaskCardSelection::Recent(parent_id))
    );
    let card = plan_group_card(&app, parent_id);
    assert_dashboard_connector_below(&buffer, card.area, "↑│");
    assert!(text.contains("Subtask 1/5"), "{text}");

    let standalone = dashboard_recent_task(&root, "standalone", TaskStatus::Completed);
    let standalone_id = standalone.metadata.id;
    let mut app = test_app(root);
    app.recent_tasks = vec![standalone];
    app.confirmation = Some((
        message,
        ConfirmAction::AddVisibleFeatureSuggestions {
            task_id: standalone_id,
        },
    ));
    app.open_core_tab(MainView::Dashboard);
    let buffer = render_to_buffer(&mut app, 180, 48);
    assert_eq!(app.visible_task_card_dialog_owner(), None);
    assert_eq!(
        app.selected_task_card,
        Some(TaskCardSelection::Recent(standalone_id))
    );
    assert!(!buffer_to_text(&buffer).contains("Subtask"));
    let card = main_hit_with_scope(&app, TaskDetailHitScope::Dashboard, |kind| {
        matches!(
            kind,
            MainContentHitKind::DashboardCard(TaskCardSelection::Recent(id)) if *id == standalone_id
        )
    });
    let below = buffer_column_text(
        &buffer,
        card.area.bottom(),
        card.area.x + card.area.width / 2,
        2,
    );
    assert_ne!(below, "↑│", "standalone confirmation should stay centered");
}

#[test]
fn live_grouped_question_anchors_to_group_card() {
    let (_temp, root) = temp_root();
    let (runs, parent_id, child_ids) = plan_group_fixture(
        &root,
        crate::artifacts::GroupPhase::Preparing,
        None,
        TaskStatus::Running,
    );
    let child = runs
        .iter()
        .find(|run| run.metadata.id == child_ids[0])
        .unwrap()
        .clone();
    let mut app = test_app(root);
    app.recent_tasks = runs;
    let task_key = insert_scheduler_task(
        &mut app,
        &child,
        super::super::scheduler::ActiveTaskPhase::Running,
    );
    let (answer_tx, _answer_rx) = mpsc::unbounded_channel();
    seed_live_user_question(
        &mut app,
        task_key,
        child_ids[0],
        answer_tx,
        "Approve the live subtask?",
        vec![UserQuestionOption {
            label: "Proceed".to_owned(),
            description: String::new(),
            recommended: true,
        }],
    );
    let guard = super::super::guarded_fs::forbid_io();
    let buffer = render_to_buffer(&mut app, 180, 48);
    drop(guard);
    let text = buffer_to_text(&buffer);
    assert_eq!(
        app.selected_task_card,
        Some(TaskCardSelection::Recent(parent_id))
    );
    let card = plan_group_card(&app, parent_id);
    assert_dashboard_connector_below(&buffer, card.area, "↑│");
    assert!(text.contains("Approve the live subtask?"), "{text}");
    assert!(text.contains("Subtask 1/5"), "{text}");
    assert_eq!(
        app.pending_user_question_dialog()
            .map(|question| question.task_id),
        Some(child_ids[0])
    );
    assert_eq!(
        app.layout.user_question_option_hits[0].task_id,
        child_ids[0]
    );
}

#[test]
fn grouped_confirmation_indicator_shortens_and_omits_on_narrow_dialogs() {
    let (_temp, root) = temp_root();
    let (runs, parent_id, child_ids) = plan_group_fixture(
        &root,
        crate::artifacts::GroupPhase::Preparing,
        None,
        TaskStatus::Completed,
    );
    let message = (0..30)
        .map(|index| format!("line {index}"))
        .collect::<Vec<_>>()
        .join("\n");
    let mut app = test_app(root);
    app.set_side_panel_visible(false);
    app.recent_tasks = runs;
    app.confirmation = Some((
        message.clone(),
        ConfirmAction::AddVisibleFeatureSuggestions {
            task_id: child_ids[0],
        },
    ));
    app.open_core_tab(MainView::Dashboard);

    let compact = buffer_to_text(&render_to_buffer(&mut app, 26, 30));
    assert_eq!(
        app.selected_task_card,
        Some(TaskCardSelection::Recent(parent_id))
    );
    assert!(compact.contains("1/5"), "{compact}");
    assert!(!compact.contains("Subtask 1/5"), "{compact}");

    let omitted = buffer_to_text(&render_to_buffer(&mut app, 18, 30));
    assert!(omitted.contains("Confirm"), "{omitted}");
    assert!(!omitted.contains("Subtask"), "{omitted}");
    assert!(!omitted.contains("1/5"), "{omitted}");
}
