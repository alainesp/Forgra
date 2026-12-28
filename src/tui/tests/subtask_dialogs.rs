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

fn plan_group_card(app: &TuiApp, parent_id: uuid::Uuid) -> MainContentHit {
    main_hit_with_scope(app, TaskDetailHitScope::Dashboard, |kind| {
        matches!(
            kind,
            MainContentHitKind::DashboardCard(TaskCardSelection::Recent(id)) if *id == parent_id
        )
    })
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
