use super::*;

#[test]
fn confirmation_dialog_renders_clickable_buttons() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    app.confirmation = Some((
        "Apply final patch?".to_owned(),
        ConfirmAction::AbortAllTasks,
    ));

    let text = render_to_text(&mut app, 90, 20);
    let popup = confirmation_popup_rect(Rect::new(0, 0, 90, 20), "Apply final patch?");
    let long_popup = confirmation_popup_rect(
        Rect::new(0, 0, 90, 20),
        "Queue final patch application from run 12345678-1234-1234-1234-123456789abc?",
    );

    assert!(popup.width < 72);
    assert!(popup.height < 9);
    assert!(long_popup.width <= 72);
    assert!(long_popup.height > popup.height);
    assert!(text.contains("Confirm"));
    assert!(text.contains("Cancel"));
    assert!(!text.contains("Enter"));
    assert!(!text.contains("Esc"));
    assert!(
        app.layout
            .confirmation_button_hits
            .iter()
            .any(|hit| { hit.button == ConfirmationButton::Confirm && hit.area.width > 0 })
    );
    assert!(
        app.layout
            .confirmation_button_hits
            .iter()
            .any(|hit| { hit.button == ConfirmationButton::Cancel && hit.area.width > 0 })
    );
    for hit in &app.layout.confirmation_button_hits {
        assert!(point_in_rect(hit.area.x, hit.area.y, popup));
    }
}

#[test]
fn confirmation_dialog_wraps_message_at_word_boundaries() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    app.confirmation = Some((
        "Confirm alpha beta gamma UnbrokenWord tail?".to_owned(),
        ConfirmAction::AbortAllTasks,
    ));

    let buffer = render_to_buffer(&mut app, 38, 18);
    let word = text_position(&buffer, "UnbrokenWord").expect("wrapped word");
    let first_row = row_containing(&buffer, "Confirm alpha beta gamma").expect("first row");

    assert!(word.1 > first_row);
    assert!(row_containing(&buffer, "UnbrokenWord tail?").is_some());
    assert!(
        app.layout
            .confirmation_button_hits
            .iter()
            .all(|hit| hit.area.width > 0)
    );
}

#[test]
fn waiting_user_question_renders_dialog() {
    let (_temp, root) = temp_root();
    let mut metadata = TaskMetadata::new("ask", root.clone(), None, TaskKind::Workflow, 1);
    metadata.status = TaskStatus::WaitingForUser;
    metadata.steps = vec![StepTaskMetadata {
        id: "confirm".to_owned(),
        harness: Some(HarnessKind::FakeCodex),
        mode: StepMode::ReadOnly,
        status: StepStatus::WaitingForUser,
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
    }];
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    store
        .write_question(
            "confirm",
            &serde_json::json!({
                "task_id": metadata.id,
                "step_id": "confirm",
                "question": "Approve the generated plan?",
                "options": [
                    {"label": "Proceed", "description": "Continue the workflow."}
                ],
                "output_schema": {"type": "object"}
            }),
        )
        .unwrap();

    let mut app = test_app(root);
    app.selected_task_card = Some(TaskCardSelection::Recent(metadata.id));
    let buffer = render_to_buffer(&mut app, 100, 30);
    let text = buffer_to_text(&buffer);

    assert!(text.contains("Question"));
    assert!(text.contains("Approve the generated plan?"));
    assert!(text.contains("> 1. Proceed: Continue the workflow."));
    assert!(!text.contains("①"));
    assert!(!text.contains("(1)"));
    assert!(text.contains("Proceed"));
    assert!(text.contains("Continue the workflow."));
    assert!(!text.contains("1-9 answer"));
    assert!(!text.contains("Enter"));
    assert!(!text.contains("Esc"));
    let tasks_heading = text_position(&buffer, "Tasks").unwrap();
    assert_eq!(buffer[tasks_heading].fg, app.palette.muted);
    assert!(buffer[tasks_heading].modifier.contains(Modifier::DIM));
    let title = text_position(&buffer, "Question").unwrap();
    assert_eq!(buffer[title].fg, app.palette.accent);
    assert!(buffer[title].modifier.contains(Modifier::BOLD));
    let question = text_position(&buffer, "Approve the generated plan?").unwrap();
    assert_eq!(buffer[question].fg, app.palette.accent);
    assert_ne!(buffer[question].bg, app.palette.composer_bg);
    assert!(buffer[question].modifier.contains(Modifier::BOLD));
    let marker = text_position(&buffer, "> 1.").unwrap();
    assert_eq!(buffer[marker].fg, app.palette.selection_bg);
    assert!(buffer[marker].modifier.contains(Modifier::BOLD));
    let number = text_position(&buffer, "1.").unwrap();
    assert_eq!(buffer[number].fg, app.palette.selection_bg);
    assert!(buffer[number].modifier.contains(Modifier::BOLD));
    let proceed = text_position(&buffer, "Proceed").unwrap();
    assert_eq!(buffer[proceed].fg, app.palette.selection_bg);
    assert_ne!(buffer[proceed].bg, app.palette.selection_bg);
    assert!(buffer[proceed].modifier.contains(Modifier::BOLD));
    let description = text_position(&buffer, "Continue the workflow.").unwrap();
    assert_eq!(buffer[description].fg, app.palette.selection_bg);
    assert!(buffer[description].modifier.contains(Modifier::BOLD));
    assert_eq!(app.layout.user_question_option_hits.len(), 1);
}

#[test]
fn persisted_codex_user_question_uses_first_line_as_title() {
    let (_temp, root) = temp_root();
    let mut run = waiting_question_task_with_id(
        &root,
        None,
        "codex question",
        "plan",
        "Question 1/1\nFor staged rows, choose how to proceed.",
        UserQuestionPresentation::Question,
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    let store = ArtifactStore::create(&root, &run.metadata).unwrap();
    store
        .write_question(
            "plan",
            &serde_json::json!({
                "task_id": run.metadata.id,
                "step_id": "plan",
                "question": "Question 1/1\nFor staged rows, choose how to proceed.",
                "presentation": UserQuestionPresentation::Question,
                "question_kind": "codex_app_server_user_input",
                "options": [
                    {"label": "Proceed", "description": "Continue.", "recommended": true}
                ],
                "output_schema": {"type": "object"}
            }),
        )
        .unwrap();
    run.task_dir = store.root().to_path_buf();
    let mut app = test_app(root);
    app.recent_tasks = vec![run.clone()];
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));

    let text = render_to_text(&mut app, 100, 30);

    assert!(text.contains("Question 1/1"), "{text}");
    assert!(
        text.contains("For staged rows, choose how to proceed."),
        "{text}"
    );
    assert_eq!(text.matches("Question 1/1").count(), 1, "{text}");
}

#[test]
fn live_codex_user_question_uses_first_line_as_title() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx: _app_tx,
        log_tx: _log_tx,
    } = ChannelAppFixture::new();
    let (task_key, _) = seed_active_task_tab(&mut app, "codex question");
    let task_id = uuid::Uuid::new_v4();
    let (answer_tx, _answer_rx) = mpsc::unbounded_channel();
    let active = app.active_tasks.get_mut(&task_key).unwrap();
    active.task_id = Some(task_id);
    active.live_answer_sender = Some(answer_tx);
    app.handle_tui_message(TuiMessage::Task(TuiTaskMessage::Event {
        task_key,
        event: crate::task_runner::TaskEvent::Harness(
            crate::harness_adapters::HarnessStreamEvent::UserQuestion {
                step_id: "plan".to_owned(),
                user_question: HarnessUserQuestion {
                    question: "Question 1/1\nFor staged rows, choose how to proceed.".to_owned(),
                    options: vec![UserQuestionOption {
                    label: "Proceed".to_owned(),
                    description: "Continue.".to_owned(),
                    recommended: true,
                }],
                    kind: HarnessQuestionKind::CodexAppServerUserInput,
                },
            },
        ),
    }));
    show_dashboard_for_modal(&mut app);

    let text = render_to_text(&mut app, 100, 30);

    assert!(text.contains("Question 1/1"), "{text}");
    assert!(
        text.contains("For staged rows, choose how to proceed."),
        "{text}"
    );
    assert_eq!(text.matches("Question 1/1").count(), 1, "{text}");
}

#[test]
fn live_codex_approval_uses_first_line_as_title() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx: _app_tx,
        log_tx: _log_tx,
    } = ChannelAppFixture::new();
    let (task_key, _) = seed_active_task_tab(&mut app, "codex approval");
    let task_id = uuid::Uuid::new_v4();
    let (answer_tx, _answer_rx) = mpsc::unbounded_channel();
    let active = app.active_tasks.get_mut(&task_key).unwrap();
    active.task_id = Some(task_id);
    active.live_answer_sender = Some(answer_tx);
    app.handle_tui_message(TuiMessage::Task(TuiTaskMessage::Event {
        task_key,
        event: crate::task_runner::TaskEvent::Harness(
            crate::harness_adapters::HarnessStreamEvent::UserQuestion {
                step_id: "plan".to_owned(),
                user_question: HarnessUserQuestion {
                    question: "Approve Codex command execution?\nNeed network".to_owned(),
                    options: vec![UserQuestionOption {
                    label: "Approve".to_owned(),
                    description: "Allow the command.".to_owned(),
                    recommended: true,
                }],
                    kind: HarnessQuestionKind::CodexAppServerApproval,
                },
            },
        ),
    }));
    show_dashboard_for_modal(&mut app);

    let text = render_to_text(&mut app, 100, 30);

    assert!(text.contains("Approve Codex command execution?"), "{text}");
    assert!(text.contains("Need network"), "{text}");
    assert_eq!(
        text.matches("Approve Codex command execution?").count(),
        1,
        "{text}"
    );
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
    let connector_x = card.area.x.saturating_add(card.area.width / 2);
    let connector_start = card.area.y.saturating_add(card.area.height);
    assert!(
        (connector_start..option.y).any(|y| buffer[(connector_x, y)].symbol() == "|"),
        "{}",
        buffer_column_text(
            &buffer,
            connector_start,
            connector_x,
            option.y.saturating_sub(connector_start)
        )
    );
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
    let connector_x = card.area.x.saturating_add(card.area.width / 2);
    let connector_start = card.area.y.saturating_add(card.area.height);

    assert!(option.y > card.area.y.saturating_add(card.area.height));
    assert!(
        (connector_start..option.y).any(|y| buffer[(connector_x, y)].symbol() == "│"),
        "{}",
        buffer_column_text(
            &buffer,
            connector_start,
            connector_x,
            option.y.saturating_sub(connector_start)
        )
    );
}

#[test]
fn anchored_user_question_connector_uses_unicode_lines() {
    let (_temp, root) = temp_root();
    let run = waiting_question_task_with_id(
        &root,
        None,
        "unicode connector",
        "confirm",
        "Approve near the card?",
        UserQuestionPresentation::Question,
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    let mut app = test_app(root);
    app.icon_mode = IconMode::Unicode;
    app.recent_tasks = vec![run.clone()];
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));

    let buffer = render_to_buffer(&mut app, 220, 40);
    let card = main_hit(
        &app,
        |kind| matches!(kind, MainContentHitKind::DashboardCard(TaskCardSelection::Recent(id)) if *id == run.metadata.id),
    );
    let option = app.layout.user_question_option_hits[0].area;
    let connector_x = card.area.x.saturating_add(card.area.width / 2);
    let connector_start = card.area.y.saturating_add(card.area.height);

    assert!(
        (connector_start..option.y).any(|y| buffer[(connector_x, y)].symbol() == "│"),
        "{}",
        buffer_column_text(
            &buffer,
            connector_start,
            connector_x,
            option.y.saturating_sub(connector_start)
        )
    );
}

#[test]
fn plan_approval_dialog_anchors_and_keeps_controls_visible() {
    let (_temp, root) = temp_root();
    let run = waiting_question_task_with_id(
        &root,
        None,
        "anchored plan",
        "plan",
        "Continue?",
        UserQuestionPresentation::PlanApproval {
            plan_step: "plan".to_owned(),
        },
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    let mut app = test_app(root);
    app.recent_tasks = vec![run.clone()];
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));

    let height = 32;
    let _buffer = render_to_buffer(&mut app, 260, height);
    let card = main_hit(
        &app,
        |kind| matches!(kind, MainContentHitKind::DashboardCard(TaskCardSelection::Recent(id)) if *id == run.metadata.id),
    );
    let body = app.layout.approval_body_hit.as_ref().unwrap();

    assert!(body.dialog_area.y > card.area.y.saturating_add(card.area.height));
    assert!(body.dialog_area.x.saturating_add(body.dialog_area.width) <= 260);
    assert!(body.dialog_area.y.saturating_add(body.dialog_area.height) <= height);
    for button in &app.layout.approval_button_hits {
        assert!(point_in_rect(
            button.area.x,
            button.area.y,
            body.dialog_area
        ));
    }
}

#[test]
fn plan_approval_near_first_row_right_dashboard_card_chooses_below() {
    let (_temp, root) = temp_root();
    let filler = (0..5)
        .map(|index| {
            dashboard_recent_task(&root, &format!("filler {index}"), TaskStatus::Completed)
        })
        .collect::<Vec<_>>();
    let run = waiting_question_task_with_id(
        &root,
        None,
        "right side plan",
        "plan",
        "Continue?",
        UserQuestionPresentation::PlanApproval {
            plan_step: "plan".to_owned(),
        },
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    let mut app = test_app(root);
    app.recent_tasks = filler;
    app.recent_tasks.push(run.clone());
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));

    let _ = render_to_buffer(&mut app, 520, 32);
    let card = main_hit(
        &app,
        |kind| matches!(kind, MainContentHitKind::DashboardCard(TaskCardSelection::Recent(id)) if *id == run.metadata.id),
    );
    let body = app.layout.approval_body_hit.as_ref().unwrap();

    assert!(body.dialog_area.y > card.area.y.saturating_add(card.area.height));
    for button in &app.layout.approval_button_hits {
        assert!(point_in_rect(
            button.area.x,
            button.area.y,
            body.dialog_area
        ));
    }
}

#[test]
fn checkpoint_approval_near_first_row_right_dashboard_card_chooses_below() {
    let (_temp, root) = temp_root();
    let filler = (0..5)
        .map(|index| {
            dashboard_recent_task(&root, &format!("filler {index}"), TaskStatus::Completed)
        })
        .collect::<Vec<_>>();
    let run = waiting_question_task_with_id(
        &root,
        None,
        "right side checkpoint",
        "checkpoint",
        "Continue?",
        UserQuestionPresentation::Checkpoint {
            step: "checkpoint".to_owned(),
        },
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    let mut app = test_app(root);
    app.recent_tasks = filler;
    app.recent_tasks.push(run.clone());
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));

    let _ = render_to_buffer(&mut app, 520, 32);
    let card = main_hit(
        &app,
        |kind| matches!(kind, MainContentHitKind::DashboardCard(TaskCardSelection::Recent(id)) if *id == run.metadata.id),
    );
    let body = app.layout.approval_body_hit.as_ref().unwrap();

    assert!(body.dialog_area.y > card.area.y.saturating_add(card.area.height));
    for button in &app.layout.approval_button_hits {
        assert!(point_in_rect(
            button.area.x,
            button.area.y,
            body.dialog_area
        ));
    }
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
fn dashboard_confirmation_precedes_pending_unprotected_question_owner() {
    let (_temp, root) = temp_root();
    let apply = dashboard_recent_task(&root, "apply owner", TaskStatus::Completed);
    let apply_id = apply.metadata.id;
    let waiting = waiting_question_task_with_id(
        &root,
        None,
        "waiting behind confirm",
        "ask",
        "Question blocked behind confirmation.",
        UserQuestionPresentation::Question,
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    let waiting_id = waiting.metadata.id;
    let mut app = test_app(root);
    app.recent_tasks = vec![apply, waiting];
    app.selected_task_card = Some(TaskCardSelection::Recent(waiting_id));
    app.confirmation = Some((
        "Queue final patch application?".to_owned(),
        ConfirmAction::ApplyFinal { task_id: apply_id },
    ));

    let text = render_to_text(&mut app, 180, 44);

    assert_eq!(app.visible_dashboard_user_question_dialog_owner(), None);
    assert_eq!(
        app.selected_task_card,
        Some(TaskCardSelection::Recent(apply_id))
    );
    assert!(text.contains("Queue final patch application?"));
    assert!(!text.contains("Question blocked behind confirmation."));
    assert!(dashboard_action_hit_exists(
        &app,
        TaskCardSelection::Recent(waiting_id),
        DashboardCardAction::Resume
    ));
}

#[test]
fn run_confirmation_near_first_row_left_dashboard_card_chooses_below() {
    let (_temp, root) = temp_root();
    let run = dashboard_recent_task(&root, "apply owner", TaskStatus::Completed);
    let mut app = test_app(root);
    app.recent_tasks = vec![run.clone()];
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
    app.confirmation = Some((
        "Queue final patch application?".to_owned(),
        ConfirmAction::ApplyFinal {
            task_id: run.metadata.id,
        },
    ));

    let _ = render_to_buffer(&mut app, 220, 40);
    let card = main_hit(
        &app,
        |kind| matches!(kind, MainContentHitKind::DashboardCard(TaskCardSelection::Recent(id)) if *id == run.metadata.id),
    );
    let confirm = confirmation_button_hit(&app, ConfirmationButton::Confirm);

    assert!(confirm.area.y > card.area.y.saturating_add(card.area.height));
}

#[test]
fn run_confirmation_near_first_row_right_dashboard_card_chooses_below() {
    let (_temp, root) = temp_root();
    let filler = (0..4)
        .map(|index| {
            dashboard_recent_task(&root, &format!("filler {index}"), TaskStatus::Completed)
        })
        .collect::<Vec<_>>();
    let run = dashboard_recent_task(&root, "apply owner", TaskStatus::Completed);
    let mut app = test_app(root);
    app.recent_tasks = filler;
    app.recent_tasks.push(run.clone());
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
    app.confirmation = Some((
        "Queue final patch application?".to_owned(),
        ConfirmAction::ApplyFinal {
            task_id: run.metadata.id,
        },
    ));

    let _ = render_to_buffer(&mut app, 420, 28);
    let card = main_hit(
        &app,
        |kind| matches!(kind, MainContentHitKind::DashboardCard(TaskCardSelection::Recent(id)) if *id == run.metadata.id),
    );
    let confirm = confirmation_button_hit(&app, ConfirmationButton::Confirm);

    assert!(confirm.area.y > card.area.y.saturating_add(card.area.height));
}

#[test]
fn non_run_confirmations_stay_centered_over_dashboard() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    app.confirmation = Some(("Cancel all tasks?".to_owned(), ConfirmAction::AbortAllTasks));

    let _ = render_to_buffer(&mut app, 100, 24);
    let popup = confirmation_popup_rect(Rect::new(0, 0, 100, 24), "Cancel all tasks?");
    for hit in &app.layout.confirmation_button_hits {
        assert!(point_in_rect(hit.area.x, hit.area.y, popup));
    }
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

#[test]
fn run_dialog_stays_centered_when_dashboard_is_not_visible() {
    let (_temp, root) = temp_root();
    let run = dashboard_recent_task(&root, "apply owner", TaskStatus::Completed);
    let mut app = test_app(root);
    app.recent_tasks = vec![run.clone()];
    app.open_core_tab(MainView::Settings);
    app.confirmation = Some((
        "Queue final patch application?".to_owned(),
        ConfirmAction::ApplyFinal {
            task_id: run.metadata.id,
        },
    ));

    let _ = render_to_buffer(&mut app, 100, 24);
    let popup = confirmation_popup_rect(Rect::new(0, 0, 100, 24), "Queue final patch application?");
    for hit in &app.layout.confirmation_button_hits {
        assert!(point_in_rect(hit.area.x, hit.area.y, popup));
    }
}

#[test]
fn anchored_run_dialog_prefers_focused_dashboard_pane() {
    let (_temp, root) = temp_root();
    let run = waiting_question_task_with_id(
        &root,
        None,
        "focused dashboard owner",
        "confirm",
        "Approve in the focused pane?",
        UserQuestionPresentation::Question,
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    let mut app = test_app(root);
    app.recent_tasks = vec![run.clone()];
    app.open_core_tab(MainView::Settings);
    let _ = render_to_buffer(&mut app, 220, 30);
    app.split_active_pane_right();
    app.open_core_tab(MainView::Dashboard);
    let _ = render_to_buffer(&mut app, 360, 30);
    let left_dashboard_pane = app
        .layout
        .main_content_hits
        .iter()
        .filter(|hit| {
            matches!(
                hit.kind,
                MainContentHitKind::DashboardCard(TaskCardSelection::Recent(id))
                    if id == run.metadata.id
            )
        })
        .min_by_key(|hit| hit.area.x)
        .map(|hit| hit.pane_id)
        .expect("left dashboard pane");
    app.focus_pane(left_dashboard_pane);

    let buffer = render_to_buffer(&mut app, 360, 30);
    let card_hits = app
        .layout
        .main_content_hits
        .iter()
        .filter(|hit| {
            matches!(
                hit.kind,
                MainContentHitKind::DashboardCard(TaskCardSelection::Recent(id))
                    if id == run.metadata.id
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(card_hits.len(), 2);
    let focused_card = card_hits
        .iter()
        .find(|hit| hit.pane_id == left_dashboard_pane)
        .expect("focused dashboard card");

    assert!(
        !buffer[(focused_card.area.x, focused_card.area.y)]
            .modifier
            .contains(Modifier::DIM)
    );
    let option = app.layout.user_question_option_hits[0].area;
    let connector_x = focused_card
        .area
        .x
        .saturating_add(focused_card.area.width / 2);
    let connector_start = focused_card.area.y.saturating_add(focused_card.area.height);
    assert!(option.y > connector_start);
    assert!(
        (connector_start..option.y).any(|y| buffer[(connector_x, y)].symbol() == "│"),
        "{}",
        buffer_column_text(
            &buffer,
            connector_start,
            connector_x,
            option.y.saturating_sub(connector_start)
        )
    );
}

#[test]
fn live_user_question_title_stays_plain_when_multiple_tasks_active() {
    let (_temp, root) = temp_root();
    let run = dashboard_recent_task(&root, "implement login flow", TaskStatus::Running);
    let mut app = test_app(root);
    app.recent_tasks = vec![run.clone()];
    let (question_task_key, _) = seed_active_task_tab(&mut app, "fallback prompt");
    let (_other_task_key, _) = seed_active_task_tab(&mut app, "background work");
    let (answer_tx, _answer_rx) = mpsc::unbounded_channel();
    seed_live_user_question(
        &mut app,
        question_task_key,
        run.metadata.id,
        answer_tx,
        "Choose the next step.",
        vec![UserQuestionOption {
            label: "Proceed".to_owned(),
            description: "Continue.".to_owned(),
            recommended: true,
        }],
    );
    app.recent_tasks = vec![run.clone()];
    app.selected_task_card = Some(TaskCardSelection::Active(question_task_key));
    assert!(app.pending_user_question_dialog().is_some());

    let text = render_to_text(&mut app, 100, 30);

    assert!(text.contains("Question"), "{text}");
    assert!(!text.contains("Implement login flow - Question"), "{text}");
    assert!(!text.contains("fallback prompt - Question"));
}

#[test]
fn live_user_question_title_stays_plain_with_single_active_task() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    let (task_key, _) = seed_active_task_tab(&mut app, "Solo run");
    let task_id = uuid::Uuid::new_v4();
    let (answer_tx, _answer_rx) = mpsc::unbounded_channel();
    seed_live_user_question(
        &mut app,
        task_key,
        task_id,
        answer_tx,
        "Choose the next step.",
        vec![UserQuestionOption {
            label: "Proceed".to_owned(),
            description: "Continue.".to_owned(),
            recommended: true,
        }],
    );

    let text = render_to_text(&mut app, 100, 30);

    assert!(text.contains("Question"));
    assert!(!text.contains("Solo run - Question"));
    let dialog = app
        .pending_user_question_dialog()
        .expect("live user question dialog");
    assert_eq!(dialog.presentation, UserQuestionPresentation::Question);
}

#[test]
fn waiting_user_question_title_stays_plain_when_multiple_tasks_active() {
    let (_temp, root) = temp_root();
    let run = waiting_question_task_with_id(
        &root,
        None,
        "implement login flow",
        "confirm",
        "Continue?",
        UserQuestionPresentation::Question,
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    let mut app = test_app(root);
    app.recent_tasks = vec![run.clone()];
    let (_first_task_key, _) = seed_active_task_tab(&mut app, "first active task");
    let (_second_task_key, _) = seed_active_task_tab(&mut app, "second active task");
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
    show_dashboard_for_modal(&mut app);
    let dialog = app
        .pending_user_question_dialog()
        .expect("persisted user question dialog");
    assert_eq!(dialog.presentation, UserQuestionPresentation::Question);

    let text = render_to_text(&mut app, 100, 30);

    assert!(text.contains("Question"), "{text}");
    assert!(!text.contains("Implement login flow - Question"), "{text}");
}

#[test]
fn checkpoint_dialog_title_stays_plain_when_multiple_tasks_active() {
    let (_temp, root) = temp_root();
    let run = waiting_question_task_with_id(
        &root,
        None,
        "Review generated patch",
        "approval",
        "Continue?",
        UserQuestionPresentation::Checkpoint {
            step: "approval".to_owned(),
        },
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    let mut app = test_app(root);
    let (_first_task_key, _) = seed_active_task_tab(&mut app, "first active task");
    let (_second_task_key, _) = seed_active_task_tab(&mut app, "second active task");
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
    show_dashboard_for_modal(&mut app);

    let text = render_to_text(&mut app, 100, 30);

    assert!(text.contains("Workflow Checkpoint"));
    assert!(!text.contains("Review generated patch - Workflow Checkpoint"));
}

#[test]
fn plan_checkpoint_dialog_title_stays_checkpoint_when_no_tasks_active() {
    let (_temp, root) = temp_root();
    let run = waiting_question_task_with_id(
        &root,
        None,
        "plan approval",
        "plan",
        "Continue?",
        UserQuestionPresentation::PlanApproval {
            plan_step: "plan".to_owned(),
        },
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    let mut app = test_app(root);
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));

    let text = render_to_text(&mut app, 100, 30);

    assert!(text.contains("Plan Checkpoint"), "{text}");
}

#[test]
fn plan_checkpoint_dialog_title_is_plan_when_one_run_active() {
    let (_temp, root) = temp_root();
    let run = waiting_question_task_with_id(
        &root,
        None,
        "plan approval",
        "plan",
        "Continue?",
        UserQuestionPresentation::PlanApproval {
            plan_step: "plan".to_owned(),
        },
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    let mut app = test_app(root);
    seed_active_task_tab(&mut app, "active task");
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
    show_dashboard_for_modal(&mut app);

    let text = render_to_text(&mut app, 100, 30);

    assert!(text.contains("Plan"), "{text}");
    assert!(!text.contains("Plan Checkpoint"), "{text}");
}

#[test]
fn plan_checkpoint_dialog_title_is_plan_when_multiple_tasks_active() {
    let (_temp, root) = temp_root();
    let run = waiting_question_task_with_id(
        &root,
        None,
        "waiting plan approval",
        "plan",
        "Continue?",
        UserQuestionPresentation::PlanApproval {
            plan_step: "plan".to_owned(),
        },
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    let mut app = test_app(root);
    seed_active_task_tab(&mut app, "first active task");
    seed_active_task_tab(&mut app, "second active task");
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
    show_dashboard_for_modal(&mut app);

    let text = render_to_text(&mut app, 100, 30);

    assert!(text.contains("Plan"), "{text}");
    assert!(!text.contains("Generated plan - Plan"), "{text}");
    assert!(!text.contains("Plan Checkpoint"), "{text}");
}

#[test]
fn waiting_user_question_styles_unselected_option_parts_and_wrapped_description() {
    let (_temp, root) = temp_root();
    let mut metadata = TaskMetadata::new("ask", root.clone(), None, TaskKind::Workflow, 1);
    metadata.status = TaskStatus::WaitingForUser;
    metadata.steps = vec![StepTaskMetadata {
        id: "confirm".to_owned(),
        harness: Some(HarnessKind::FakeCodex),
        mode: StepMode::ReadOnly,
        status: StepStatus::WaitingForUser,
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
    }];
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    store
        .write_question(
            "confirm",
            &serde_json::json!({
                "task_id": metadata.id,
                "step_id": "confirm",
                "question": "Choose an implementation.",
                "options": [
                    {"label": "Proceed", "description": "Selected description."},
                    {
                        "label": "Alternative",
                        "description": "This description stays normal text color even when it wraps onto a continuation row in the dialog."
                    }
                ],
                "output_schema": {"type": "object"}
            }),
        )
        .unwrap();

    let mut app = test_app(root);
    app.selected_task_card = Some(TaskCardSelection::Recent(metadata.id));
    let buffer = render_to_buffer(&mut app, 80, 30);
    let text = buffer_to_text(&buffer);

    assert!(text.contains("Alternative: This description"));

    let selected_marker = text_position(&buffer, "> 1.").unwrap();
    assert_eq!(buffer[selected_marker].fg, app.palette.selection_bg);
    assert!(buffer[selected_marker].modifier.contains(Modifier::BOLD));
    let selected_label = text_position(&buffer, "Proceed").unwrap();
    assert_eq!(buffer[selected_label].fg, app.palette.selection_bg);
    assert!(buffer[selected_label].modifier.contains(Modifier::BOLD));
    let selected_separator = (selected_label.0 + "Proceed".len() as u16, selected_label.1);
    assert_eq!(buffer[selected_separator].symbol(), ":");
    assert_eq!(buffer[selected_separator].fg, app.palette.selection_bg);
    assert!(buffer[selected_separator].modifier.contains(Modifier::BOLD));
    let selected_description = text_position(&buffer, "Selected description.").unwrap();
    assert_eq!(buffer[selected_description].fg, app.palette.selection_bg);
    assert!(
        buffer[selected_description]
            .modifier
            .contains(Modifier::BOLD)
    );

    let marker = text_position(&buffer, "2. Alternative").unwrap();
    assert_eq!(buffer[marker].fg, app.palette.warning);
    assert!(buffer[marker].modifier.contains(Modifier::BOLD));
    let label = text_position(&buffer, "Alternative").unwrap();
    assert_eq!(buffer[label].fg, app.palette.warning);
    let separator = (label.0 + "Alternative".len() as u16, label.1);
    assert_eq!(buffer[separator].symbol(), ":");
    assert_eq!(buffer[separator].fg, app.palette.warning);
    assert_eq!(
        buffer[(separator.0 + 1, separator.1)].fg,
        app.palette.warning
    );
    let description = text_position(&buffer, "This description stays normal").unwrap();
    assert_eq!(buffer[description].fg, app.palette.text);
    assert!(!buffer[description].modifier.contains(Modifier::BOLD));
    let continuation = text_position(&buffer, "continuation row").unwrap();
    assert_eq!(continuation.1, marker.1 + 1);
    assert_eq!(buffer[continuation].fg, app.palette.text);
    assert!(!buffer[continuation].modifier.contains(Modifier::BOLD));
    assert_eq!(app.layout.user_question_option_hits[1].area.height, 2);
}

#[test]
fn waiting_user_question_option_description_wraps_at_word_boundaries() {
    let (_temp, root) = temp_root();
    let mut metadata = TaskMetadata::new("ask", root.clone(), None, TaskKind::Workflow, 1);
    metadata.status = TaskStatus::WaitingForUser;
    metadata.steps = vec![StepTaskMetadata {
        id: "confirm".to_owned(),
        harness: Some(HarnessKind::FakeCodex),
        mode: StepMode::ReadOnly,
        status: StepStatus::WaitingForUser,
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
    }];
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    store
        .write_question(
            "confirm",
            &serde_json::json!({
                "task_id": metadata.id,
                "step_id": "confirm",
                "question": "Choose an implementation.",
                "options": [
                    {
                        "label": "Proceed",
                        "description": "alpha beta gamma delta epsilon UnbrokenWord tail"
                    }
                ],
                "output_schema": {"type": "object"}
            }),
        )
        .unwrap();

    let mut app = test_app(root);
    app.selected_task_card = Some(TaskCardSelection::Recent(metadata.id));
    let buffer = render_to_buffer(&mut app, 60, 24);
    let marker = text_position(&buffer, "> 1. Proceed:").expect("option marker");
    let word = text_position(&buffer, "UnbrokenWord").expect("wrapped full word");

    assert!(word.1 > marker.1);
    assert!(app.layout.user_question_option_hits[0].area.height > 1);
    assert!(app.layout.user_question_option_hits[0].area.height <= 3);
}

#[test]
fn waiting_user_question_uses_second_line_for_long_descriptions() {
    let (_temp, root) = temp_root();
    let mut metadata = TaskMetadata::new("ask", root.clone(), None, TaskKind::Workflow, 1);
    metadata.status = TaskStatus::WaitingForUser;
    metadata.steps = vec![StepTaskMetadata {
        id: "confirm".to_owned(),
        harness: Some(HarnessKind::FakeCodex),
        mode: StepMode::ReadOnly,
        status: StepStatus::WaitingForUser,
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
    }];
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    store
        .write_question(
            "confirm",
            &serde_json::json!({
                "task_id": metadata.id,
                "step_id": "confirm",
                "question": "Choose an implementation.",
                "options": [
                    {
                        "label": "Proceed",
                        "description": "This description is intentionally long enough that it should move to a second row instead of crowding the option label."
                    }
                ],
                "output_schema": {"type": "object"}
            }),
        )
        .unwrap();

    let mut app = test_app(root);
    app.selected_task_card = Some(TaskCardSelection::Recent(metadata.id));
    let buffer = render_to_buffer(&mut app, 80, 30);

    let marker = text_position(&buffer, "> 1. Proceed:").unwrap();
    let description = text_position(&buffer, "This description is intentionally").unwrap();
    assert_eq!(description.1, marker.1);
    assert!(description.0 > marker.0);
    let continuation = text_position(&buffer, "second row").unwrap();
    assert_eq!(continuation.1, marker.1 + 1);
    assert_eq!(buffer[description].fg, app.palette.selection_bg);
    assert_eq!(buffer[continuation].fg, app.palette.selection_bg);
    assert!(buffer[description].modifier.contains(Modifier::BOLD));
    assert!(buffer[continuation].modifier.contains(Modifier::BOLD));
    assert!(app.layout.user_question_option_hits[0].area.height >= 2);
}

#[test]
fn waiting_user_question_aligns_descriptions_to_shared_column() {
    let (_temp, root) = temp_root();
    let mut metadata = TaskMetadata::new("ask", root.clone(), None, TaskKind::Workflow, 1);
    metadata.status = TaskStatus::WaitingForUser;
    metadata.steps = vec![StepTaskMetadata {
        id: "confirm".to_owned(),
        harness: Some(HarnessKind::FakeCodex),
        mode: StepMode::ReadOnly,
        status: StepStatus::WaitingForUser,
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
    }];
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    store
        .write_question(
            "confirm",
            &serde_json::json!({
                "task_id": metadata.id,
                "step_id": "confirm",
                "question": "Choose an implementation.",
                "options": [
                    {"label": "Short", "description": "Short description."},
                    {"label": "Much longer label", "description": "Long description."}
                ],
                "output_schema": {"type": "object"}
            }),
        )
        .unwrap();

    let mut app = test_app(root);
    app.selected_task_card = Some(TaskCardSelection::Recent(metadata.id));
    let buffer = render_to_buffer(&mut app, 90, 30);

    let short = text_position(&buffer, "Short description.").unwrap();
    let long = text_position(&buffer, "Long description.").unwrap();
    assert_eq!(short.0, long.0);
    assert_ne!(short.1, long.1);
    assert_eq!(app.layout.user_question_option_hits[0].area.height, 1);
    assert_eq!(app.layout.user_question_option_hits[1].area.height, 1);
}

#[test]
fn waiting_user_question_caps_description_rows_at_three() {
    let (_temp, root) = temp_root();
    let mut metadata = TaskMetadata::new("ask", root.clone(), None, TaskKind::Workflow, 1);
    metadata.status = TaskStatus::WaitingForUser;
    metadata.steps = vec![StepTaskMetadata {
        id: "confirm".to_owned(),
        harness: Some(HarnessKind::FakeCodex),
        mode: StepMode::ReadOnly,
        status: StepStatus::WaitingForUser,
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
    }];
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    store
        .write_question(
            "confirm",
            &serde_json::json!({
                "task_id": metadata.id,
                "step_id": "confirm",
                "question": "Choose an implementation.",
                "options": [
                    {
                        "label": "Proceed",
                        "description": "one two three four five six seven eight nine ten eleven twelve thirteen fourteen fifteen sixteen seventeen eighteen nineteen twenty tail sentinel"
                    }
                ],
                "output_schema": {"type": "object"}
            }),
        )
        .unwrap();

    let mut app = test_app(root);
    app.selected_task_card = Some(TaskCardSelection::Recent(metadata.id));
    let text = render_to_text(&mut app, 64, 30);

    assert_eq!(app.layout.user_question_option_hits[0].area.height, 3);
    assert!(!text.contains("tail sentinel"), "{text}");
    assert!(text.contains('…'), "{text}");
}

#[test]
fn waiting_user_question_uses_numbered_option_markers_in_every_icon_mode() {
    let (_temp, root) = temp_root();
    let mut metadata = TaskMetadata::new("ask", root.clone(), None, TaskKind::Workflow, 1);
    metadata.status = TaskStatus::WaitingForUser;
    metadata.steps = vec![StepTaskMetadata {
        id: "confirm".to_owned(),
        harness: Some(HarnessKind::FakeCodex),
        mode: StepMode::ReadOnly,
        status: StepStatus::WaitingForUser,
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
    }];
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    store
        .write_question(
            "confirm",
            &serde_json::json!({
                "task_id": metadata.id,
                "step_id": "confirm",
                "question": "Approve?",
                "options": [
                    {"label": "Approve", "description": "Continue."}
                ],
                "output_schema": {"type": "object"}
            }),
        )
        .unwrap();

    for mode in [IconMode::Ascii, IconMode::Unicode, IconMode::Nerd] {
        let mut app = test_app(root.clone());
        app.icon_mode = mode;
        app.selected_task_card = Some(TaskCardSelection::Recent(metadata.id));
        let text = render_to_text(&mut app, 100, 30);

        assert!(text.contains("1."));
        assert!(!text.contains("(1)"));
        assert!(!text.contains("①"));
    }
}

#[test]
fn waiting_user_question_recommended_markers_follow_icon_mode() {
    let (_temp, root) = temp_root();
    let run = waiting_question_task_with_id(
        &root,
        None,
        "ask",
        "confirm",
        "Approve?",
        UserQuestionPresentation::Question,
        OffsetDateTime::now_utc(),
    );
    write_json(
        run.task_dir.join("questions").join("confirm.json"),
        &serde_json::json!({
            "task_id": run.metadata.id,
            "step_id": "confirm",
            "question": "Approve?",
            "presentation": UserQuestionPresentation::Question,
            "options": [
                {"label": "Approve", "description": "Continue.", "recommended": true},
                {"label": "Retry", "description": "Try again.", "recommended": true},
                {"label": "Skip", "description": "Do not continue.", "recommended": false}
            ],
            "output_schema": {"type": "object"}
        }),
    )
    .unwrap();

    for (mode, expected_marker) in [
        (IconMode::Ascii, "*"),
        (IconMode::Unicode, "★"),
        (IconMode::Nerd, "★"),
    ] {
        let mut app = test_app(root.clone());
        app.icon_mode = mode;
        app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
        let buffer = render_to_buffer(&mut app, 100, 30);
        let text = buffer_to_text(&buffer);

        assert!(
            text.contains(&format!("> 1. {expected_marker} Approve")),
            "{text}"
        );
        assert!(
            text.contains(&format!("2. {expected_marker} Retry")),
            "{text}"
        );
        assert!(text.contains("3.   Skip"), "{text}");

        let selected_marker = text_position(&buffer, &format!("> 1. {expected_marker}")).unwrap();
        let selected_star = (
            selected_marker.0 + UnicodeWidthStr::width("> 1. ") as u16,
            selected_marker.1,
        );
        assert_eq!(buffer[selected_star].fg, app.palette.selection_bg);
        assert!(buffer[selected_star].modifier.contains(Modifier::BOLD));

        let retry_marker = text_position(&buffer, &format!("2. {expected_marker} Retry")).unwrap();
        let retry_star = (
            retry_marker.0 + UnicodeWidthStr::width("2. ") as u16,
            retry_marker.1,
        );
        assert_eq!(buffer[retry_star].fg, app.palette.accent);
    }
}

#[test]
fn waiting_user_question_alignment_reserves_recommended_marker_slot() {
    let (_temp, root) = temp_root();
    let run = waiting_question_task_with_id(
        &root,
        None,
        "ask",
        "confirm",
        "Choose an implementation.",
        UserQuestionPresentation::Question,
        OffsetDateTime::now_utc(),
    );
    write_json(
        run.task_dir.join("questions").join("confirm.json"),
        &serde_json::json!({
            "task_id": run.metadata.id,
            "step_id": "confirm",
            "question": "Choose an implementation.",
            "presentation": UserQuestionPresentation::Question,
            "options": [
                {"label": "Short", "description": "Short description.", "recommended": true},
                {"label": "Much longer label", "description": "Long description.", "recommended": false}
            ],
            "output_schema": {"type": "object"}
        }),
    )
    .unwrap();

    let mut app = test_app(root);
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
    let buffer = render_to_buffer(&mut app, 90, 30);
    let text = buffer_to_text(&buffer);

    assert!(text.contains("2.   Much longer label"), "{text}");
    let short = text_position(&buffer, "Short description.").unwrap();
    let long = text_position(&buffer, "Long description.").unwrap();
    assert_eq!(short.0, long.0);
    assert_ne!(short.1, long.1);
}

#[test]
fn plan_approval_dialog_renders_markdown_and_can_be_hidden_and_reopened() {
    let (_temp, root) = temp_root();
    let mut metadata = TaskMetadata::new("ask", root.clone(), None, TaskKind::Workflow, 1);
    metadata.graph = Some(plan_approval_test_graph());
    metadata.status = TaskStatus::WaitingForUser;
    metadata.steps = vec![StepTaskMetadata {
        id: "plan".to_owned(),
        harness: Some(HarnessKind::FakeCodex),
        mode: StepMode::ReadOnly,
        status: StepStatus::WaitingForUser,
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
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    store
        .write_markdown_artifact("plan", "## Plan\n- render markdown")
        .unwrap();
    store
        .write_question(
            "plan",
            &serde_json::json!({
                "task_id": metadata.id,
                "step_id": "plan",
                "question": "Step completed. Continue, retry, or stop the workflow.",
                "presentation": {"kind": "plan_approval", "plan_step": "plan"},
                "output_schema": {"type": "object"}
            }),
        )
        .unwrap();

    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    app.max_active_tasks = 0;
    app.selected_task_card = Some(TaskCardSelection::Recent(metadata.id));
    let text = render_to_text(&mut app, 100, 30);
    assert!(text.contains("Plan Checkpoint"));
    assert!(text.contains("render markdown"));
    assert!(text.contains("[ Continue ]"));
    assert!(text.contains("[ Retry ]"));
    assert!(text.contains("[ Stop ]"));
    assert!(!text.contains("[ View Diffs ]"));
    assert!(!text.contains("Step completed"));
    assert!(!text.contains("c continue"));
    assert!(!text.contains("r retry"));
    assert!(!text.contains("b block"));
    assert!(!text.contains("Esc hide"));
    assert!(
        app.layout
            .approval_button_hits
            .iter()
            .any(|hit| hit.button == ApprovalButton::Continue && hit.area.width > 0)
    );
    assert!(
        app.layout
            .approval_button_hits
            .iter()
            .any(|hit| hit.button == ApprovalButton::Retry && hit.area.width > 0)
    );
    assert!(
        app.layout
            .approval_button_hits
            .iter()
            .any(|hit| hit.button == ApprovalButton::Block && hit.area.width > 0)
    );

    app.handle_key(
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let text = render_to_text(&mut app, 100, 30);
    assert!(!text.contains("Plan Checkpoint"));

    let entry = app
        .palette_entries("Plan checkpoint")
        .into_iter()
        .find(|entry| matches!(entry.kind, PaletteEntryKind::PlanApproval { .. }))
        .expect("plan checkpoint palette entry");
    app.execute_palette_entry(entry, &app_tx);
    let text = render_to_text(&mut app, 100, 30);
    assert!(text.contains("Plan Checkpoint"));

    let retry = approval_button_hit(&app, ApprovalButton::Retry);
    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            retry.area.x,
            retry.area.y,
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.plan_approval_feedback.is_some());
    let text = render_to_text(&mut app, 100, 30);
    assert!(text.contains("Reject feedback"));
    assert!(text.contains("> "));

    for ch in "fix detail".chars() {
        app.handle_key(
            KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
    }
    assert_eq!(
        app.plan_approval_feedback
            .as_ref()
            .map(|feedback| feedback.edit.text.as_str()),
        Some("fix detail")
    );
    let buffer = render_to_buffer(&mut app, 100, 30);
    let text = buffer_to_text(&buffer);
    assert!(text.contains("> fix detail"));
    let input = text_position(&buffer, "> fix detail").expect("feedback input prefix");
    let input_x = input.0.saturating_sub(1);
    let label = text_position(&buffer, "Reject feedback").expect("feedback label");
    assert_eq!(input.1, label.1.saturating_add(2));
    assert_eq!(buffer[input].bg, app.palette.composer_bg);
    assert_eq!(
        buffer[(input.0.saturating_add(1), input.1)].bg,
        app.palette.composer_bg
    );
    assert_eq!(
        buffer[(
            input.0.saturating_add("> fix detail".len() as u16 + 2),
            input.1
        )]
            .bg,
        app.palette.composer_bg
    );
    let body = app.layout.approval_body_hit.as_ref().unwrap();
    assert_dialog_text_box_bg(
        &buffer,
        input_x,
        input.1.saturating_sub(1),
        body.dialog_area.width.saturating_sub(4),
        app.palette.composer_bg,
    );
    assert_blank_row_above_reject_feedback(&buffer, label, body.dialog_area);

    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let store = ArtifactStore::find_from(&root, metadata.id).unwrap();
    let revision = store.latest_plan_revision("plan").unwrap().unwrap();
    assert_eq!(revision.feedback, "fix detail");
    assert!(!revision.feedback.starts_with('>'));
}

#[test]
fn plan_approval_dialog_body_wraps_words_and_preserves_bullet_indent() {
    let (_temp, root) = temp_root();
    let plan = "- alpha beta gamma delta epsilon zeta eta theta iota kappa UnbrokenWord tail";
    let metadata = seed_plan_approval_run(&root, plan);
    let mut app = test_app(root);
    app.selected_task_card = Some(TaskCardSelection::Recent(metadata.id));

    let buffer = render_to_buffer(&mut app, 70, 24);
    let body = app
        .layout
        .approval_body_hit
        .as_ref()
        .expect("approval body");
    let word = text_position(&buffer, "UnbrokenWord").expect("wrapped full word");

    assert!(word.1 > body.text_area.y);
    assert_eq!(buffer[(body.text_area.x, word.1)].symbol(), " ");
    assert_eq!(
        buffer[(body.text_area.x.saturating_add(1), word.1)].symbol(),
        " "
    );
    assert!(body.wrapped_row_count > 1);
    for button in &app.layout.approval_button_hits {
        assert!(point_in_rect(
            button.area.x,
            button.area.y,
            body.dialog_area
        ));
    }
}

#[test]
fn checkpoint_approval_dialogs_hide_footer_prompts() {
    for (presentation, title, body_text, first_body_text, prompt) in [
        (
            UserQuestionPresentation::Checkpoint {
                step: "gate".to_owned(),
            },
            "Workflow Checkpoint",
            "checkpoint artifact",
            "{",
            "Step completed. Continue, retry, or stop the workflow.",
        ),
        (
            UserQuestionPresentation::PlanApproval {
                plan_step: "plan".to_owned(),
            },
            "Plan Checkpoint",
            "Generated plan",
            "Generated plan",
            "Step completed. Continue, retry, or stop the workflow.",
        ),
        (
            UserQuestionPresentation::ReviewApproval {
                review_step: "review".to_owned(),
            },
            "! Review found blocking issues",
            "checkpoint artifact",
            "Summary: checkpoint artifact",
            "Review blocked the workflow. Continue, retry/rework, or stop the task.",
        ),
        (
            UserQuestionPresentation::Failure {
                step: "approval".to_owned(),
            },
            "Step Failure",
            "checkpoint failure",
            "Step: approval",
            "Step failed. Continue, retry, or stop the workflow.",
        ),
    ] {
        let (_temp, root) = temp_root();
        let run = waiting_question_task_with_id(
            &root,
            None,
            "checkpoint",
            "approval",
            prompt,
            presentation.clone(),
            OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
        );
        let mut app = test_app(root);
        app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));

        let buffer = render_to_buffer(&mut app, 100, 30);
        let text = buffer_to_text(&buffer);

        assert!(text.contains(title));
        assert!(text.contains(body_text));
        assert_approval_body_starts_inside_margin(&buffer, &app);
        assert!(text.contains(first_body_text));
        assert!(text.contains("[ Continue ]"));
        assert!(text.contains("[ Retry ]"));
        assert!(text.contains("[ Stop ]"));
        if matches!(presentation, UserQuestionPresentation::Failure { .. }) {
            assert!(text.contains(prompt));
        } else {
            assert!(!text.contains(prompt));
        }
    }
}

#[test]
fn conflict_resolution_dialog_renders_body_and_only_continue_block_buttons() {
    let (_temp, root) = temp_root();
    let run = waiting_question_task_with_id(
        &root,
        None,
        "checkpoint",
        "git",
        "Conflict resolution completed. Continue or stop the workflow.",
        UserQuestionPresentation::GitConflictResolution {
            step: "git".to_owned(),
        },
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    let mut app = test_app(root);
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));

    let text = render_to_text(&mut app, 100, 30);

    assert!(text.contains("Conflict Resolution"));
    assert!(text.contains("Summary"));
    assert!(text.contains("resolved README"));
    assert!(text.contains("Originally conflicted paths"));
    assert!(text.contains("README.md"));
    assert!(text.contains("Current git status --porcelain=v1"));
    assert!(text.contains("M  README.md"));
    assert!(text.contains("[ Continue ]"));
    assert!(text.contains("[ Stop ]"));
    assert!(!text.contains("[ Retry ]"));
    assert!(
        app.layout
            .approval_button_hits
            .iter()
            .any(|hit| hit.button == ApprovalButton::Continue && hit.area.width > 0)
    );
    assert!(
        app.layout
            .approval_button_hits
            .iter()
            .any(|hit| hit.button == ApprovalButton::Block && hit.area.width > 0)
    );
    assert!(
        !app.layout
            .approval_button_hits
            .iter()
            .any(|hit| hit.button == ApprovalButton::Retry)
    );
}

#[test]
fn conflict_resolution_dialog_continue_resumes_and_block_blocks() {
    let (_accept_temp, accept_root) = temp_root();
    let accept_run = waiting_question_task_with_id(
        &accept_root,
        None,
        "checkpoint",
        "git",
        "Conflict resolution completed. Continue or stop the workflow.",
        UserQuestionPresentation::GitConflictResolution {
            step: "git".to_owned(),
        },
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    let accept_store = ArtifactStore::find_from(&accept_root, accept_run.metadata.id).unwrap();
    let (mut app, app_tx, log_tx) = test_app_with_channels(accept_root.clone());
    app.max_active_tasks = 0;
    app.selected_task_card = Some(TaskCardSelection::Recent(accept_run.metadata.id));

    render_to_buffer(&mut app, 100, 30);
    let continue_hit = approval_button_hit(&app, ApprovalButton::Continue);
    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            continue_hit.area.x,
            continue_hit.area.y,
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    let accepted = accept_store.read_metadata().unwrap();
    assert_eq!(accepted.status, TaskStatus::Queued);
    assert_eq!(accepted.step("git").unwrap().status, StepStatus::Running);
    assert!(!accept_store.question_path("git").exists());
    assert!(
        accept_store
            .root()
            .join("artifacts/git-conflict_resolution_continuation.json")
            .exists()
    );
    assert!(!app.active_tasks.is_empty());

    let (_block_temp, block_root) = temp_root();
    let block_run = waiting_question_task_with_id(
        &block_root,
        None,
        "checkpoint",
        "git",
        "Conflict resolution completed. Continue or stop the workflow.",
        UserQuestionPresentation::GitConflictResolution {
            step: "git".to_owned(),
        },
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    let block_store = ArtifactStore::find_from(&block_root, block_run.metadata.id).unwrap();
    let (mut app, app_tx, log_tx) = test_app_with_channels(block_root.clone());
    app.selected_task_card = Some(TaskCardSelection::Recent(block_run.metadata.id));

    render_to_buffer(&mut app, 100, 30);
    let block_hit = approval_button_hit(&app, ApprovalButton::Block);
    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            block_hit.area.x,
            block_hit.area.y,
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    let blocked = block_store.read_metadata().unwrap();
    assert_eq!(blocked.status, TaskStatus::Blocked);
    assert_eq!(blocked.step("git").unwrap().status, StepStatus::Blocked);
    assert!(!block_store.question_path("git").exists());
    assert_eq!(
        app.status_message.as_deref(),
        Some(format!("task {} stopped", block_run.metadata.id).as_str())
    );
}

#[test]
fn failure_checkpoint_dialog_continue_retry_with_feedback_and_block_dispatch() {
    let (_continue_temp, continue_root) = temp_root();
    let continue_run = waiting_question_task_with_id(
        &continue_root,
        None,
        "checkpoint",
        "approval",
        "Step failed. Continue, retry, or stop the workflow.",
        UserQuestionPresentation::Failure {
            step: "approval".to_owned(),
        },
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    let continue_store =
        ArtifactStore::find_from(&continue_root, continue_run.metadata.id).unwrap();
    let (mut app, app_tx, log_tx) = test_app_with_channels(continue_root);
    app.max_active_tasks = 0;
    app.selected_task_card = Some(TaskCardSelection::Recent(continue_run.metadata.id));
    render_to_buffer(&mut app, 100, 30);
    let continue_hit = approval_button_hit(&app, ApprovalButton::Continue);
    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            continue_hit.area.x,
            continue_hit.area.y,
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let metadata = continue_store.read_metadata().unwrap();
    assert_eq!(metadata.status, TaskStatus::Queued);
    assert_eq!(
        metadata.step("approval").unwrap().status,
        StepStatus::Skipped
    );

    let (_retry_temp, retry_root) = temp_root();
    let retry_run = waiting_question_task_with_id(
        &retry_root,
        None,
        "checkpoint",
        "approval",
        "Step failed. Continue, retry, or stop the workflow.",
        UserQuestionPresentation::Failure {
            step: "approval".to_owned(),
        },
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    let retry_store = ArtifactStore::find_from(&retry_root, retry_run.metadata.id).unwrap();
    let (mut app, app_tx, log_tx) = test_app_with_channels(retry_root);
    app.max_active_tasks = 0;
    app.selected_task_card = Some(TaskCardSelection::Recent(retry_run.metadata.id));
    render_to_buffer(&mut app, 100, 30);
    let retry = approval_button_hit(&app, ApprovalButton::Retry);
    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            retry.area.x,
            retry.area.y,
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    for ch in "try again".chars() {
        app.handle_key(
            KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
    }
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let retries = retry_store.failure_retries_for_step("approval").unwrap();
    assert_eq!(retries.len(), 1);
    assert!(!retries[0].automatic);
    assert_eq!(retries[0].feedback, "try again");
    let metadata = retry_store.read_metadata().unwrap();
    assert_eq!(metadata.status, TaskStatus::Queued);
    assert_eq!(
        metadata.step("approval").unwrap().status,
        StepStatus::Pending
    );

    let (_block_temp, block_root) = temp_root();
    let block_run = waiting_question_task_with_id(
        &block_root,
        None,
        "checkpoint",
        "approval",
        "Step failed. Continue, retry, or stop the workflow.",
        UserQuestionPresentation::Failure {
            step: "approval".to_owned(),
        },
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    let block_store = ArtifactStore::find_from(&block_root, block_run.metadata.id).unwrap();
    let (mut app, app_tx, log_tx) = test_app_with_channels(block_root);
    app.selected_task_card = Some(TaskCardSelection::Recent(block_run.metadata.id));
    render_to_buffer(&mut app, 100, 30);
    let block = approval_button_hit(&app, ApprovalButton::Block);
    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            block.area.x,
            block.area.y,
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let metadata = block_store.read_metadata().unwrap();
    assert_eq!(metadata.status, TaskStatus::Blocked);
    assert_eq!(
        metadata.step("approval").unwrap().status,
        StepStatus::Blocked
    );
    assert_eq!(
        app.status_message.as_deref(),
        Some(format!("task {} stopped", block_run.metadata.id).as_str())
    );
}

#[test]
fn approval_dialog_button_focus_selects_continue_retry_and_stop() {
    let (_continue_temp, continue_root) = temp_root();
    let continue_metadata = seed_plan_approval_run(&continue_root, "## Plan\n- continue");
    let continue_store = ArtifactStore::find_from(&continue_root, continue_metadata.id).unwrap();
    let (mut app, app_tx, log_tx) = test_app_with_channels(continue_root.clone());
    app.max_active_tasks = 0;
    app.selected_task_card = Some(TaskCardSelection::Recent(continue_metadata.id));

    render_to_buffer(&mut app, 100, 30);
    app.handle_key(
        KeyEvent::new(KeyCode::Right, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    app.handle_key(
        KeyEvent::new(KeyCode::Left, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let buffer = render_to_buffer(&mut app, 100, 30);
    assert_button_focused(
        &buffer,
        &app,
        approval_button_hit(&app, ApprovalButton::Continue).area,
    );
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let accepted = continue_store.read_metadata().unwrap();
    assert_eq!(accepted.status, TaskStatus::Queued);
    assert!(!continue_store.question_path("plan").exists());

    let (_retry_temp, retry_root) = temp_root();
    let retry_metadata = seed_plan_approval_run(&retry_root, "## Plan\n- retry");
    let (mut app, app_tx, log_tx) = test_app_with_channels(retry_root);
    app.selected_task_card = Some(TaskCardSelection::Recent(retry_metadata.id));
    render_to_buffer(&mut app, 100, 30);
    app.handle_key(
        KeyEvent::new(KeyCode::Right, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let buffer = render_to_buffer(&mut app, 100, 30);
    assert_button_focused(
        &buffer,
        &app,
        approval_button_hit(&app, ApprovalButton::Retry).area,
    );
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.plan_approval_feedback.is_some());

    let (_block_temp, block_root) = temp_root();
    let block_metadata = seed_plan_approval_run(&block_root, "## Plan\n- block");
    let block_store = ArtifactStore::find_from(&block_root, block_metadata.id).unwrap();
    let (mut app, app_tx, log_tx) = test_app_with_channels(block_root);
    app.selected_task_card = Some(TaskCardSelection::Recent(block_metadata.id));
    render_to_buffer(&mut app, 100, 30);
    app.handle_key(
        KeyEvent::new(KeyCode::Right, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    app.handle_key(
        KeyEvent::new(KeyCode::Right, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let buffer = render_to_buffer(&mut app, 100, 30);
    assert_button_focused(
        &buffer,
        &app,
        approval_button_hit(&app, ApprovalButton::Block).area,
    );
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let blocked = block_store.read_metadata().unwrap();
    assert_eq!(blocked.status, TaskStatus::Blocked);
    assert!(!block_store.question_path("plan").exists());
}

#[test]
fn approval_dialog_stop_shortcut_is_immediate_and_uses_s_only() {
    for key in ['b', 'B', 'd', 'D'] {
        let (_temp, root) = temp_root();
        let metadata = seed_plan_approval_run(&root, "## Plan\n- keep waiting");
        let store = ArtifactStore::find_from(&root, metadata.id).unwrap();
        let (mut app, app_tx, log_tx) = test_app_with_channels(root);
        app.selected_task_card = Some(TaskCardSelection::Recent(metadata.id));

        app.handle_key(
            KeyEvent::new(KeyCode::Char(key), KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();

        let metadata = store.read_metadata().unwrap();
        assert_eq!(metadata.status, TaskStatus::WaitingForUser, "key {key}");
        assert_eq!(
            metadata.step("plan").unwrap().status,
            StepStatus::WaitingForUser,
            "key {key}"
        );
        assert!(store.question_path("plan").exists(), "key {key}");
        assert_ne!(
            app.status_message.as_deref(),
            Some(format!("task {} stopped", metadata.id).as_str()),
            "key {key}"
        );
    }

    for key in ['s', 'S'] {
        let (_temp, root) = temp_root();
        let metadata = seed_plan_approval_run(&root, "## Plan\n- stop waiting");
        let store = ArtifactStore::find_from(&root, metadata.id).unwrap();
        let (mut app, app_tx, log_tx) = test_app_with_channels(root);
        app.selected_task_card = Some(TaskCardSelection::Recent(metadata.id));

        app.handle_key(
            KeyEvent::new(KeyCode::Char(key), KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();

        let metadata = store.read_metadata().unwrap();
        assert_eq!(metadata.status, TaskStatus::Blocked, "key {key}");
        assert_eq!(
            metadata.step("plan").unwrap().status,
            StepStatus::Blocked,
            "key {key}"
        );
        assert!(!store.question_path("plan").exists(), "key {key}");
        assert_eq!(
            app.status_message.as_deref(),
            Some(format!("task {} stopped", metadata.id).as_str()),
            "key {key}"
        );
    }
}

#[test]
fn approval_dialog_normalizes_persisted_block_action_prompt_to_stop() {
    for (legacy_prompt, legacy_action, display_action) in [
        (
            "Step failed. Continue, retry, or block the workflow.",
            "block the workflow.",
            "stop the workflow.",
        ),
        (
            "Workflow checks failed. Continue to accept the failed checks artifact, retry/rework, or block the task.",
            "block the task.",
            "stop the task.",
        ),
    ] {
        let (_temp, root) = temp_root();
        let run = waiting_question_task_with_id(
            &root,
            None,
            "checkpoint",
            "approval",
            legacy_prompt,
            UserQuestionPresentation::Failure {
                step: "approval".to_owned(),
            },
            OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
        );
        let mut app = test_app(root);
        app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));

        let text = render_to_text(&mut app, 100, 30);

        assert!(text.contains(display_action), "{text}");
        assert!(!text.contains(legacy_action), "{text}");
        let question_path = run.task_dir.join("questions").join("approval.json");
        let question: serde_json::Value = read_json(question_path).unwrap();
        assert_eq!(question["question"], legacy_prompt);
    }
}

#[test]
fn ordinary_user_question_preserves_block_action_words() {
    let (_temp, root) = temp_root();
    let run = waiting_question_task_with_id(
        &root,
        None,
        "ordinary question",
        "ask",
        "Should this harness question block the workflow or block the task?",
        UserQuestionPresentation::Question,
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    let mut app = test_app(root);
    app.recent_tasks = vec![run.clone()];
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));

    let text = render_to_text(&mut app, 100, 30);

    assert!(text.contains("block the workflow"), "{text}");
    assert!(text.contains("block the task"), "{text}");
    assert!(!text.contains("stop the workflow"), "{text}");
    assert!(!text.contains("stop the task"), "{text}");
}

#[test]
fn blocking_review_approval_defaults_retry_and_enter_opens_feedback() {
    let (_temp, root) = temp_root();
    let run = seed_review_approval_run(
        &root,
        json!({
            "verdict": "block",
            "summary": "blocked",
            "findings": []
        }),
    );
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));

    let buffer = render_to_buffer(&mut app, 100, 30);
    assert_button_focused(
        &buffer,
        &app,
        approval_button_hit(&app, ApprovalButton::Retry).area,
    );
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.plan_approval_feedback.is_some());

    let (_nav_temp, nav_root) = temp_root();
    let nav_run = seed_review_approval_run(
        &nav_root,
        json!({
            "verdict": "block",
            "summary": "blocked",
            "findings": []
        }),
    );
    let (mut app, app_tx, log_tx) = test_app_with_channels(nav_root);
    app.selected_task_card = Some(TaskCardSelection::Recent(nav_run.metadata.id));
    render_to_buffer(&mut app, 100, 30);
    app.handle_key(
        KeyEvent::new(KeyCode::Right, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let buffer = render_to_buffer(&mut app, 100, 30);
    assert_button_focused(
        &buffer,
        &app,
        approval_button_hit(&app, ApprovalButton::Block).area,
    );

    let key = UserQuestionKey::new(
        nav_run.metadata.id,
        "review",
        &UserQuestionPresentation::ReviewApproval {
            review_step: "review".to_owned(),
        },
    );
    app.dismissed_user_questions.insert(key.clone());
    let entry = app
        .palette_entries("Review checkpoint")
        .into_iter()
        .find(|entry| {
            matches!(&entry.kind, PaletteEntryKind::PlanApproval { key: entry_key } if entry_key == &key)
        })
        .expect("review checkpoint palette entry");
    app.execute_palette_entry(entry, &app_tx);
    let buffer = render_to_buffer(&mut app, 100, 30);
    assert_button_focused(
        &buffer,
        &app,
        approval_button_hit(&app, ApprovalButton::Retry).area,
    );
}

#[test]
fn passing_review_approval_defaults_continue_and_enter_continues() {
    let (_temp, root) = temp_root();
    let run = seed_review_approval_run(
        &root,
        json!({
            "verdict": "pass",
            "summary": "looks good",
            "findings": []
        }),
    );
    let store = ArtifactStore::find_from(&root, run.metadata.id).unwrap();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.max_active_tasks = 0;
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));

    let buffer = render_to_buffer(&mut app, 100, 30);
    assert_button_focused(
        &buffer,
        &app,
        approval_button_hit(&app, ApprovalButton::Continue).area,
    );
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    let metadata = store.read_metadata().unwrap();
    assert_eq!(metadata.status, TaskStatus::Queued);
    assert!(!store.question_path("review").exists());
    assert!(app.plan_approval_feedback.is_none());
}

#[test]
fn malformed_review_approval_defaults_retry_and_enter_opens_feedback() {
    let (_temp, root) = temp_root();
    let run = seed_review_approval_run(
        &root,
        json!({
            "verdict": "block",
            "summary": "blocked",
            "findings": []
        }),
    );
    fs::write(
        run.task_dir.join("artifacts").join("review.json"),
        "{ malformed review",
    )
    .unwrap();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));

    let buffer = render_to_buffer(&mut app, 100, 30);
    let text = buffer_to_text(&buffer);
    assert!(text.contains("Review artifact could not be parsed."));
    assert_button_focused(
        &buffer,
        &app,
        approval_button_hit(&app, ApprovalButton::Retry).area,
    );
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.plan_approval_feedback.is_some());
}

#[test]
fn non_review_approval_dialogs_default_continue() {
    let (_plan_temp, plan_root) = temp_root();
    let plan_metadata = seed_plan_approval_run(&plan_root, "## Plan\n- keep default");
    let mut app = test_app(plan_root);
    app.selected_task_card = Some(TaskCardSelection::Recent(plan_metadata.id));
    let buffer = render_to_buffer(&mut app, 100, 30);
    assert_button_focused(
        &buffer,
        &app,
        approval_button_hit(&app, ApprovalButton::Continue).area,
    );

    let (_checkpoint_temp, checkpoint_root) = temp_root();
    let checkpoint_run = waiting_question_task_with_id(
        &checkpoint_root,
        None,
        "checkpoint",
        "gate",
        "Step completed. Continue, retry, or stop the workflow.",
        UserQuestionPresentation::Checkpoint {
            step: "gate".to_owned(),
        },
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    let mut app = test_app(checkpoint_root);
    app.selected_task_card = Some(TaskCardSelection::Recent(checkpoint_run.metadata.id));
    let buffer = render_to_buffer(&mut app, 100, 30);
    assert_button_focused(
        &buffer,
        &app,
        approval_button_hit(&app, ApprovalButton::Continue).area,
    );
}

#[test]
fn conflict_resolution_button_focus_skips_retry_when_not_visible() {
    let (_block_temp, block_root) = temp_root();
    let block_run = waiting_question_task_with_id(
        &block_root,
        None,
        "checkpoint",
        "git",
        "Conflict resolution completed. Continue or stop the workflow.",
        UserQuestionPresentation::GitConflictResolution {
            step: "git".to_owned(),
        },
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    let block_store = ArtifactStore::find_from(&block_root, block_run.metadata.id).unwrap();
    let (mut app, app_tx, log_tx) = test_app_with_channels(block_root);
    app.selected_task_card = Some(TaskCardSelection::Recent(block_run.metadata.id));

    render_to_buffer(&mut app, 100, 30);
    app.handle_key(
        KeyEvent::new(KeyCode::Right, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let buffer = render_to_buffer(&mut app, 100, 30);
    assert_button_focused(
        &buffer,
        &app,
        approval_button_hit(&app, ApprovalButton::Block).area,
    );
    assert!(
        !app.layout
            .approval_button_hits
            .iter()
            .any(|hit| hit.button == ApprovalButton::Retry)
    );
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let blocked = block_store.read_metadata().unwrap();
    assert_eq!(blocked.status, TaskStatus::Blocked);

    let (_continue_temp, continue_root) = temp_root();
    let continue_run = waiting_question_task_with_id(
        &continue_root,
        None,
        "checkpoint",
        "git",
        "Conflict resolution completed. Continue or stop the workflow.",
        UserQuestionPresentation::GitConflictResolution {
            step: "git".to_owned(),
        },
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    let continue_store =
        ArtifactStore::find_from(&continue_root, continue_run.metadata.id).unwrap();
    let (mut app, app_tx, log_tx) = test_app_with_channels(continue_root);
    app.max_active_tasks = 0;
    app.selected_task_card = Some(TaskCardSelection::Recent(continue_run.metadata.id));

    render_to_buffer(&mut app, 100, 30);
    app.handle_key(
        KeyEvent::new(KeyCode::Right, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    app.handle_key(
        KeyEvent::new(KeyCode::Left, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let buffer = render_to_buffer(&mut app, 100, 30);
    assert_button_focused(
        &buffer,
        &app,
        approval_button_hit(&app, ApprovalButton::Continue).area,
    );
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let accepted = continue_store.read_metadata().unwrap();
    assert_eq!(accepted.status, TaskStatus::Queued);
    assert!(!continue_store.question_path("git").exists());
}

#[test]
fn checkpoint_approval_retry_feedback_renders_input_row_for_all_presentations() {
    for (presentation, title, prompt) in [
        (
            UserQuestionPresentation::Checkpoint {
                step: "gate".to_owned(),
            },
            "Workflow Checkpoint",
            "Step completed. Continue, retry, or stop the workflow.",
        ),
        (
            UserQuestionPresentation::PlanApproval {
                plan_step: "plan".to_owned(),
            },
            "Plan Checkpoint",
            "Step completed. Continue, retry, or stop the workflow.",
        ),
        (
            UserQuestionPresentation::ReviewApproval {
                review_step: "review".to_owned(),
            },
            "! Review found blocking issues",
            "Review blocked the workflow. Continue, retry/rework, or stop the task.",
        ),
        (
            UserQuestionPresentation::Failure {
                step: "approval".to_owned(),
            },
            "Step Failure",
            "Step failed. Continue, retry, or stop the workflow.",
        ),
    ] {
        let (_temp, root) = temp_root();
        let run = waiting_question_task_with_id(
            &root,
            None,
            "checkpoint",
            "approval",
            prompt,
            presentation,
            OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
        );
        let (mut app, app_tx, log_tx) = test_app_with_channels(root);
        app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));

        render_to_buffer(&mut app, 100, 30);
        let retry = approval_button_hit(&app, ApprovalButton::Retry);
        app.handle_mouse_event_with_channels(
            mouse(
                MouseEventKind::Down(MouseButton::Left),
                retry.area.x,
                retry.area.y,
            ),
            &app_tx,
            &log_tx,
        )
        .unwrap();
        let buffer = render_to_buffer(&mut app, 100, 30);
        let text = buffer_to_text(&buffer);

        assert!(text.contains(title));
        assert!(text.contains("Reject feedback"));
        assert!(text.contains("> "));
        let prefix = text_position(&buffer, "> ").expect("feedback input prefix");
        let input_x = prefix.0.saturating_sub(1);
        let label = text_position(&buffer, "Reject feedback").expect("feedback label");
        assert_eq!(prefix.1, label.1.saturating_add(2));
        assert_eq!(buffer[prefix].bg, app.palette.composer_bg);
        assert_eq!(
            buffer[(prefix.0.saturating_add(6), prefix.1)].bg,
            app.palette.composer_bg
        );
        let body = app.layout.approval_body_hit.as_ref().unwrap();
        assert_dialog_text_box_bg(
            &buffer,
            input_x,
            prefix.1.saturating_sub(1),
            body.dialog_area.width.saturating_sub(4),
            app.palette.composer_bg,
        );
        assert_blank_row_above_reject_feedback(&buffer, label, body.dialog_area);
        let title_position = text_position(&buffer, title).expect("approval dialog title");
        assert_approval_dialog_bottom_border_follows_margin(
            &buffer,
            title_position,
            prefix.1.saturating_add(1),
        );
    }
}

#[test]
fn approval_feedback_cursor_inserts_at_moved_position_and_sets_backend_caret() {
    let (_temp, root) = temp_root();
    let metadata = seed_plan_approval_run(&root, "## Plan\n- cursor test");
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.selected_task_card = Some(TaskCardSelection::Recent(metadata.id));

    render_to_buffer(&mut app, 100, 30);
    let retry = approval_button_hit(&app, ApprovalButton::Retry);
    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            retry.area.x,
            retry.area.y,
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    for ch in "abcd".chars() {
        app.handle_key(
            KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
    }
    app.handle_key(
        KeyEvent::new(KeyCode::Left, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    app.handle_key(
        KeyEvent::new(KeyCode::Left, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    app.handle_key(
        KeyEvent::new(KeyCode::Right, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    app.handle_key(
        KeyEvent::new(KeyCode::Char('X'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    let feedback = app.plan_approval_feedback.as_ref().unwrap();
    assert_eq!(feedback.edit.text, "abcXd");
    assert_eq!(feedback.edit.cursor, "abcX".len());
    let (buffer, cursor_visible, cursor_position) = render_to_backend_state(&mut app, 100, 30);
    let input = text_position(&buffer, "> abcXd").expect("feedback input");
    let label = text_position(&buffer, "Reject feedback").expect("feedback label");
    assert_eq!(input.1, label.1.saturating_add(2));
    assert!(cursor_visible);
    assert_eq!(
        cursor_position,
        (
            input
                .0
                .saturating_sub(1)
                .saturating_add(COMPOSER_PROMPT_PREFIX_WIDTH as u16)
                .saturating_add("abcX".len() as u16),
            input.1
        )
    );
}

#[test]
fn approval_feedback_two_rows_use_top_rows_with_aligned_continuation() {
    let (_temp, root) = temp_root();
    let metadata = seed_plan_approval_run(&root, "## Plan\n- multiline layout");
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.selected_task_card = Some(TaskCardSelection::Recent(metadata.id));

    render_to_buffer(&mut app, 100, 30);
    let retry = approval_button_hit(&app, ApprovalButton::Retry);
    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            retry.area.x,
            retry.area.y,
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let feedback = app.plan_approval_feedback.as_mut().unwrap();
    feedback.edit.text = "alpha beta\ngamma delta".to_owned();
    feedback.edit.cursor = feedback.edit.text.len();
    feedback.edit.caret_epoch = Instant::now();

    let buffer = render_to_buffer(&mut app, 100, 30);
    let text = buffer_to_text(&buffer);
    let lines = text.lines().collect::<Vec<_>>();
    let label = text_position(&buffer, "Reject feedback").expect("feedback label");
    let first = text_position(&buffer, "alpha beta").expect("first feedback row");
    let second = text_position(&buffer, "gamma delta").expect("second feedback row");

    assert_eq!(first.1, label.1.saturating_add(1));
    assert_eq!(second.1, label.1.saturating_add(2));
    assert_eq!(first.0, second.0);
    assert!(lines[first.1 as usize].contains("> alpha beta"));
    assert!(!lines[second.1 as usize].contains("> gamma delta"));
}

#[test]
fn approval_feedback_shift_enter_submits_multiline_feedback() {
    let (_temp, root) = temp_root();
    let metadata = seed_plan_approval_run(&root, "## Plan\n- multiline feedback");
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    app.max_active_tasks = 0;
    app.selected_task_card = Some(TaskCardSelection::Recent(metadata.id));

    render_to_buffer(&mut app, 100, 30);
    let retry = approval_button_hit(&app, ApprovalButton::Retry);
    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            retry.area.x,
            retry.area.y,
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    for ch in "first".chars() {
        app.handle_key(
            KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
    }
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::SHIFT),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    for ch in "second".chars() {
        app.handle_key(
            KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
    }
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    let store = ArtifactStore::find_from(&root, metadata.id).unwrap();
    let revision = store.latest_plan_revision("plan").unwrap().unwrap();
    assert_eq!(revision.feedback, "first\nsecond");
}

#[test]
fn approval_feedback_overflow_scrolls_three_row_viewport_with_caret() {
    let (_temp, root) = temp_root();
    let metadata = seed_plan_approval_run(&root, "## Plan\n- overflow feedback");
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.selected_task_card = Some(TaskCardSelection::Recent(metadata.id));

    render_to_buffer(&mut app, 100, 30);
    let retry = approval_button_hit(&app, ApprovalButton::Retry);
    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            retry.area.x,
            retry.area.y,
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let feedback = app.plan_approval_feedback.as_mut().unwrap();
    feedback.edit.text = "line01\nline02\nline03\nline04\nline05".to_owned();
    feedback.edit.cursor = feedback.edit.text.len();
    feedback.edit.caret_epoch = Instant::now();

    let (buffer, cursor_visible, cursor_position) = render_to_backend_state(&mut app, 100, 30);
    let text = buffer_to_text(&buffer);
    assert!(!text.contains("line01"));
    assert!(!text.contains("line02"));
    assert!(text.contains("line03"));
    assert!(text.contains("line04"));
    assert!(text.contains("line05"));
    let line05 = text_position(&buffer, "line05").expect("visible final feedback line");
    assert!(cursor_visible);
    assert_eq!(
        cursor_position,
        (line05.0.saturating_add("line05".len() as u16), line05.1)
    );
}

#[test]
fn approval_dialog_buttons_are_separated_from_body_by_blank_row() {
    let (_temp, root) = temp_root();
    let run = waiting_question_task_with_id(
        &root,
        None,
        "checkpoint",
        "approval",
        "Step completed. Continue, retry, or stop the workflow.",
        UserQuestionPresentation::PlanApproval {
            plan_step: "plan".to_owned(),
        },
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    let long_plan = (1..=20)
        .map(|line| format!("plan body line {line:02}"))
        .collect::<Vec<_>>()
        .join("\n");
    fs::write(run.task_dir.join("artifacts").join("plan.md"), long_plan).unwrap();

    let mut app = test_app(root);
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
    let buffer = render_to_buffer(&mut app, 130, 18);
    let text = buffer_to_text(&buffer);

    assert!(text.contains("Plan Checkpoint"));
    assert!(text.contains("plan body line 01"));
    let continue_hit = approval_button_hit(&app, ApprovalButton::Continue);
    let block_hit = approval_button_hit(&app, ApprovalButton::Block);
    let button_row = buffer_row_text(
        &buffer,
        continue_hit.area.y,
        continue_hit.area.x,
        block_hit
            .area
            .x
            .saturating_add(block_hit.area.width)
            .saturating_sub(continue_hit.area.x),
    );
    assert!(button_row.contains("[ Continue ]"));
    assert!(button_row.contains("[ Retry ]"));
    assert!(button_row.contains("[ Stop ]"));

    let blank_row = buffer_row_text(
        &buffer,
        continue_hit.area.y.saturating_sub(1),
        continue_hit.area.x,
        block_hit
            .area
            .x
            .saturating_add(block_hit.area.width)
            .saturating_sub(continue_hit.area.x),
    );
    assert!(
        blank_row.trim().is_empty(),
        "expected blank row before approval buttons, got {blank_row:?}"
    );
    let body = app.layout.approval_body_hit.as_ref().unwrap();
    let bottom_margin_row = buffer_row_text(
        &buffer,
        continue_hit.area.y.saturating_add(1),
        body.dialog_area.x.saturating_add(1),
        body.dialog_area.width.saturating_sub(2),
    );
    assert!(
        bottom_margin_row.trim().is_empty(),
        "expected approval dialog bottom margin after buttons, got {bottom_margin_row:?}"
    );
}

#[test]
fn short_approval_dialog_height_fits_content() {
    let (_temp, root) = temp_root();
    let run = waiting_question_task_with_id(
        &root,
        None,
        "checkpoint",
        "approval",
        "Step completed. Continue, retry, or stop the workflow.",
        UserQuestionPresentation::PlanApproval {
            plan_step: "plan".to_owned(),
        },
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    fs::write(run.task_dir.join("artifacts").join("plan.md"), "Approve it").unwrap();

    let mut app = test_app(root);
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
    let buffer = render_to_buffer(&mut app, 100, 30);

    let title = text_position(&buffer, "Plan Checkpoint").unwrap();
    let continue_hit = approval_button_hit(&app, ApprovalButton::Continue);
    assert_approval_dialog_bottom_border_follows_margin(&buffer, title, continue_hit.area.y);
}

#[test]
fn long_approval_dialog_height_still_caps_at_34_rows() {
    let (_temp, root) = temp_root();
    let run = waiting_question_task_with_id(
        &root,
        None,
        "checkpoint",
        "approval",
        "Step completed. Continue, retry, or stop the workflow.",
        UserQuestionPresentation::PlanApproval {
            plan_step: "plan".to_owned(),
        },
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    let long_plan = (1..=200)
        .map(|line| format!("- plan body line {line:03}"))
        .collect::<Vec<_>>()
        .join("\n");
    fs::write(run.task_dir.join("artifacts").join("plan.md"), long_plan).unwrap();

    let mut app = test_app(root);
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
    let buffer = render_to_buffer(&mut app, 100, 40);

    let title = text_position(&buffer, "Plan Checkpoint").unwrap();
    let continue_hit = approval_button_hit(&app, ApprovalButton::Continue);
    assert_eq!(
        title.1, 3,
        "34-row capped popup should be vertically centered"
    );
    assert_eq!(
        continue_hit.area.y.saturating_sub(title.1),
        31,
        "button row should leave the bottom margin inside the 34-row capped dialog"
    );
}

#[test]
fn plan_approval_dialog_scrolls_with_keyboard() {
    let (_temp, root) = temp_root();
    let run = waiting_question_task_with_id(
        &root,
        None,
        "checkpoint",
        "approval",
        "Step completed. Continue, retry, or stop the workflow.",
        UserQuestionPresentation::PlanApproval {
            plan_step: "plan".to_owned(),
        },
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    fs::write(
        run.task_dir.join("artifacts").join("plan.md"),
        numbered_plan_lines(80),
    )
    .unwrap();

    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
    let text = render_to_text(&mut app, 100, 18);
    assert!(text.contains("Plan Checkpoint"));
    assert!(text.contains("plan body line 001"));
    assert!(!text.contains("plan body line 080"));
    let wrapped_row_count = app
        .layout
        .approval_body_hit
        .as_ref()
        .expect("approval body hit")
        .wrapped_row_count;
    assert!(text.contains(&format!("/{wrapped_row_count}")));

    let viewport_height = app
        .layout
        .approval_body_hit
        .as_ref()
        .expect("approval body hit")
        .viewport_height as usize;
    app.handle_key(
        KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let text = render_to_text(&mut app, 100, 18);
    assert!(approval_body_scroll(&app) >= viewport_height);
    assert!(text.contains(&format!("plan body line {:03}", viewport_height + 1)));
    assert!(!text.contains("plan body line 001"));

    app.handle_key(
        KeyEvent::new(KeyCode::Home, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let text = render_to_text(&mut app, 100, 18);
    assert_eq!(approval_body_scroll(&app), 0);
    assert!(text.contains("plan body line 001"));

    app.handle_key(
        KeyEvent::new(KeyCode::End, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let text = render_to_text(&mut app, 100, 18);
    let max_scroll = app
        .layout
        .approval_body_hit
        .as_ref()
        .expect("approval body hit")
        .max_scroll;
    assert_eq!(approval_body_scroll(&app), max_scroll);
    assert!(text.contains("plan body line 080"));
}

#[test]
fn plan_approval_dialog_mouse_wheel_scrolls_only_over_body() {
    let (_temp, root) = temp_root();
    let run = waiting_question_task_with_id(
        &root,
        None,
        "checkpoint",
        "approval",
        "Step completed. Continue, retry, or stop the workflow.",
        UserQuestionPresentation::PlanApproval {
            plan_step: "plan".to_owned(),
        },
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    fs::write(
        run.task_dir.join("artifacts").join("plan.md"),
        numbered_plan_lines(80),
    )
    .unwrap();

    let mut app = test_app(root);
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
    render_to_text(&mut app, 100, 18);
    let body = app
        .layout
        .approval_body_hit
        .as_ref()
        .expect("approval body hit")
        .body_area;
    app.handle_mouse_event(mouse(MouseEventKind::ScrollDown, body.x, body.y));
    render_to_text(&mut app, 100, 18);
    let scrolled = approval_body_scroll(&app);
    assert!(scrolled > 0);

    app.handle_mouse_event(mouse(MouseEventKind::ScrollDown, 0, 0));
    render_to_text(&mut app, 100, 18);
    assert_eq!(approval_body_scroll(&app), scrolled);
}

#[test]
fn hidden_plan_approval_dialog_preserves_scroll_when_reopened() {
    let (_temp, root) = temp_root();
    let run = waiting_question_task_with_id(
        &root,
        None,
        "checkpoint",
        "approval",
        "Step completed. Continue, retry, or stop the workflow.",
        UserQuestionPresentation::PlanApproval {
            plan_step: "plan".to_owned(),
        },
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    fs::write(
        run.task_dir.join("artifacts").join("plan.md"),
        numbered_plan_lines(80),
    )
    .unwrap();

    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
    render_to_text(&mut app, 100, 18);
    app.handle_key(
        KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    render_to_text(&mut app, 100, 18);
    let scrolled = approval_body_scroll(&app);
    assert!(scrolled > 0);

    app.handle_key(
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let text = render_to_text(&mut app, 100, 18);
    assert!(!text.contains("Plan Checkpoint"));

    let entry = app
        .palette_entries("Plan checkpoint")
        .into_iter()
        .find(|entry| matches!(entry.kind, PaletteEntryKind::PlanApproval { .. }))
        .expect("plan checkpoint palette entry");
    app.execute_palette_entry(entry, &app_tx);
    render_to_text(&mut app, 100, 18);
    assert_eq!(approval_body_scroll(&app), scrolled);
}

#[test]
fn plan_approval_feedback_mode_keeps_text_while_scrolling_body() {
    let (_temp, root) = temp_root();
    let run = waiting_question_task_with_id(
        &root,
        None,
        "checkpoint",
        "approval",
        "Step completed. Continue, retry, or stop the workflow.",
        UserQuestionPresentation::PlanApproval {
            plan_step: "plan".to_owned(),
        },
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    fs::write(
        run.task_dir.join("artifacts").join("plan.md"),
        numbered_plan_lines(80),
    )
    .unwrap();

    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
    render_to_text(&mut app, 100, 18);
    let retry = approval_button_hit(&app, ApprovalButton::Retry);
    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            retry.area.x,
            retry.area.y,
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    for ch in "needs changes".chars() {
        app.handle_key(
            KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
    }

    render_to_text(&mut app, 100, 18);
    let body = app
        .layout
        .approval_body_hit
        .as_ref()
        .expect("approval body hit")
        .body_area;
    app.handle_mouse_event_with_channels(
        mouse(MouseEventKind::ScrollDown, body.x, body.y),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let after_wheel = approval_body_scroll(&app);
    assert!(after_wheel > 0);
    app.handle_key(
        KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let text = render_to_text(&mut app, 100, 18);
    assert!(approval_body_scroll(&app) > after_wheel);
    assert!(text.contains("> needs changes"));
    assert_eq!(
        app.plan_approval_feedback
            .as_ref()
            .map(|feedback| feedback.edit.text.as_str()),
        Some("needs changes")
    );
}

#[test]
fn plan_approval_dialog_drag_copy_persists_across_scroll_and_clears_after_hide() {
    let (_temp, root) = temp_root();
    let run = waiting_question_task_with_id(
        &root,
        None,
        "checkpoint",
        "approval",
        "Step completed. Continue, retry, or stop the workflow.",
        UserQuestionPresentation::PlanApproval {
            plan_step: "plan".to_owned(),
        },
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    let plan = "# Selection Plan\n\n- first source bullet wraps here\n- second source bullet";
    fs::write(run.task_dir.join("artifacts").join("plan.md"), plan).unwrap();

    take_test_clipboard_text();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
    render_to_text(&mut app, 90, 20);
    let body = app
        .layout
        .approval_body_hit
        .clone()
        .expect("approval body hit");

    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        body.text_area.x,
        body.text_area.y,
    ));
    app.handle_mouse_event(mouse(
        MouseEventKind::Drag(MouseButton::Left),
        body.text_area.x.saturating_add(15),
        body.text_area.y,
    ));
    app.handle_mouse_event(mouse(
        MouseEventKind::Up(MouseButton::Left),
        body.text_area.x.saturating_add(15),
        body.text_area.y,
    ));

    let buffer = render_to_buffer(&mut app, 90, 20);
    assert_eq!(
        buffer[(body.text_area.x, body.text_area.y)].bg,
        app.palette.selection_bg
    );
    app.handle_key(ctrl_key('c'), &app_tx, &log_tx).unwrap();
    assert_eq!(
        take_test_clipboard_text().as_deref(),
        Some("# Selection Plan")
    );

    app.handle_key(
        KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    render_to_text(&mut app, 90, 20);
    app.handle_key(ctrl_key('c'), &app_tx, &log_tx).unwrap();
    assert_eq!(
        take_test_clipboard_text().as_deref(),
        Some("# Selection Plan")
    );

    app.handle_key(
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.dialog_body_selection.is_none());

    let entry = app
        .palette_entries("Plan checkpoint")
        .into_iter()
        .find(|entry| matches!(entry.kind, PaletteEntryKind::PlanApproval { .. }))
        .expect("plan checkpoint palette entry");
    app.execute_palette_entry(entry, &app_tx);
    render_to_text(&mut app, 90, 20);
    assert!(app.dialog_body_selection.is_none());
}

#[test]
fn plan_approval_dialog_ctrl_a_copies_body_and_ctrl_c_without_selection_reports() {
    let (_temp, root) = temp_root();
    let run = waiting_question_task_with_id(
        &root,
        None,
        "checkpoint",
        "approval",
        "Step completed. Continue, retry, or stop the workflow.",
        UserQuestionPresentation::PlanApproval {
            plan_step: "plan".to_owned(),
        },
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    let plan = "# All Plan\n- one\n- two";
    fs::write(run.task_dir.join("artifacts").join("plan.md"), plan).unwrap();

    take_test_clipboard_text();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
    render_to_text(&mut app, 90, 20);

    app.handle_key(ctrl_key('c'), &app_tx, &log_tx).unwrap();
    assert_eq!(
        app.status_message.as_deref(),
        Some("select dialog text first")
    );
    assert!(take_test_clipboard_text().is_none());

    app.handle_key(ctrl_key('a'), &app_tx, &log_tx).unwrap();
    app.handle_key(ctrl_key('c'), &app_tx, &log_tx).unwrap();
    assert_eq!(take_test_clipboard_text().as_deref(), Some(plan));
}

#[test]
fn plan_approval_feedback_mode_keeps_body_copy_and_typing() {
    let (_temp, root) = temp_root();
    let run = waiting_question_task_with_id(
        &root,
        None,
        "checkpoint",
        "approval",
        "Step completed. Continue, retry, or stop the workflow.",
        UserQuestionPresentation::PlanApproval {
            plan_step: "plan".to_owned(),
        },
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    let plan = "# Feedback Plan\n- body";
    fs::write(run.task_dir.join("artifacts").join("plan.md"), plan).unwrap();

    take_test_clipboard_text();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
    render_to_text(&mut app, 90, 20);
    let retry = approval_button_hit(&app, ApprovalButton::Retry);
    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            retry.area.x,
            retry.area.y,
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    for ch in "needs body changes".chars() {
        app.handle_key(
            KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
    }

    app.handle_key(ctrl_key('a'), &app_tx, &log_tx).unwrap();
    app.handle_key(ctrl_key('c'), &app_tx, &log_tx).unwrap();
    assert_eq!(take_test_clipboard_text().as_deref(), Some(plan));
    assert_eq!(
        app.plan_approval_feedback
            .as_ref()
            .map(|feedback| feedback.edit.text.as_str()),
        Some("needs body changes")
    );
}

#[test]
fn step_failure_dialog_drag_copy_uses_exact_text_range() {
    let AppFixture { workspace, mut app } = AppFixture::new();
    let root = workspace.root.clone();
    let (task_id, task_dir) = write_step_error_task(
        &root,
        "failed",
        TaskStatus::Failed,
        &[("build", Some("alpha beta gamma\nsecond line"))],
    );
    let task_key = seed_active_task_for_finished_task(&mut app, task_id, task_dir.clone());
    finish_task_ok(&mut app, task_key, task_id, task_dir, TaskStatus::Failed);
    show_dashboard_for_modal(&mut app);
    render_to_text(&mut app, 100, 20);
    let body = app
        .layout
        .step_failure_body_hit
        .clone()
        .expect("failure body hit");

    take_test_clipboard_text();
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        body.text_area.x.saturating_add(6),
        body.text_area.y,
    ));
    app.handle_mouse_event(mouse(
        MouseEventKind::Drag(MouseButton::Left),
        body.text_area.x.saturating_add(9),
        body.text_area.y,
    ));
    app.handle_mouse_event(mouse(
        MouseEventKind::Up(MouseButton::Left),
        body.text_area.x.saturating_add(9),
        body.text_area.y,
    ));
    let (app_tx, log_tx) = test_channels();
    app.handle_key(ctrl_key('c'), &app_tx, &log_tx).unwrap();
    assert_eq!(take_test_clipboard_text().as_deref(), Some("beta"));
}

#[test]
fn completion_result_dialog_ctrl_a_copies_source_markdown() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    let root = workspace.root.clone();
    let answer = "# Result\n\n- markdown bullet\n- second";
    let (task_id, task_dir) = write_completed_ask_task(&root, "ask", "Question", answer);
    let task_key = seed_active_task_for_finished_task(&mut app, task_id, task_dir.clone());
    finish_task_ok(&mut app, task_key, task_id, task_dir, TaskStatus::Completed);
    show_dashboard_for_modal(&mut app);
    render_to_text(&mut app, 100, 24);

    take_test_clipboard_text();
    app.handle_key(ctrl_key('a'), &app_tx, &log_tx).unwrap();
    app.handle_key(ctrl_key('c'), &app_tx, &log_tx).unwrap();
    assert_eq!(
        take_test_clipboard_text().as_deref(),
        Some("# Result\n- markdown bullet\n- second")
    );
}

#[test]
fn structured_review_dialog_copy_uses_rendered_summary_not_raw_json() {
    let (_temp, root) = temp_root();
    let run = waiting_question_task_with_id(
        &root,
        None,
        "review",
        "approval",
        "Review blocked the workflow. Continue, retry/rework, or stop the task.",
        UserQuestionPresentation::ReviewApproval {
            review_step: "review".to_owned(),
        },
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
    render_to_text(&mut app, 100, 24);

    take_test_clipboard_text();
    app.handle_key(ctrl_key('a'), &app_tx, &log_tx).unwrap();
    app.handle_key(ctrl_key('c'), &app_tx, &log_tx).unwrap();
    let copied = take_test_clipboard_text().expect("copied dialog text");
    assert!(copied.contains("Summary: checkpoint artifact"), "{copied}");
    assert!(!copied.contains("\"summary\""), "{copied}");
    assert!(!copied.contains("\"verdict\""), "{copied}");
}

#[test]
fn generic_checkpoint_approval_uses_scrollable_renderer() {
    let (_temp, root) = temp_root();
    let run = waiting_question_task_with_id(
        &root,
        None,
        "checkpoint",
        "approval",
        "Step completed. Continue, retry, or stop the workflow.",
        UserQuestionPresentation::Checkpoint {
            step: "gate".to_owned(),
        },
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    let values = (1..=80)
        .map(|line| format!("checkpoint body line {line:03}"))
        .collect::<Vec<_>>();
    fs::write(
        run.task_dir.join("artifacts").join("gate.json"),
        serde_json::to_string_pretty(&serde_json::json!({ "lines": values })).unwrap(),
    )
    .unwrap();

    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
    let text = render_to_text(&mut app, 100, 18);
    assert!(text.contains("Workflow Checkpoint"));
    assert!(text.contains("checkpoint body line 001"));

    app.handle_key(
        KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    render_to_text(&mut app, 100, 18);
    assert!(approval_body_scroll(&app) > 0);
}

#[test]
fn generic_checkpoint_approval_loads_markdown_artifact_from_step_metadata() {
    let (_temp, root) = temp_root();
    let mut run = waiting_question_task_with_id(
        &root,
        None,
        "ask",
        "ask",
        "Step completed. Continue, retry, or stop the workflow.",
        UserQuestionPresentation::Checkpoint {
            step: "ask".to_owned(),
        },
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    let store = ArtifactStore::find_from(&root, run.metadata.id).unwrap();
    store
        .write_markdown_artifact("ask", "## Answer\n\nManual ask checkpoint answer.")
        .unwrap();
    run.metadata = store.read_metadata().unwrap();

    let mut app = test_app(root);
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
    let text = render_to_text(&mut app, 100, 24);

    assert!(text.contains("Manual ask checkpoint answer."), "{text}");
    assert!(
        !text.contains("Checkpoint artifact could not be loaded."),
        "{text}"
    );
}

#[test]
fn checkpoint_approval_dialog_body_wraps_at_word_boundaries() {
    let (_temp, root) = temp_root();
    let run = waiting_question_task_with_id(
        &root,
        None,
        "checkpoint",
        "approval",
        "Step completed. Continue, retry, or stop the workflow.",
        UserQuestionPresentation::Checkpoint {
            step: "gate".to_owned(),
        },
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    fs::write(
        run.task_dir.join("artifacts").join("gate.json"),
        serde_json::to_string_pretty(&serde_json::json!({
            "body": "alpha beta gamma delta epsilon zeta eta theta iota kappa UnbrokenWord tail"
        }))
        .unwrap(),
    )
    .unwrap();

    let mut app = test_app(root);
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
    let buffer = render_to_buffer(&mut app, 70, 24);
    let body = app
        .layout
        .approval_body_hit
        .as_ref()
        .expect("approval body");

    assert!(text_position(&buffer, "UnbrokenWord").is_some());
    assert!(body.wrapped_row_count > 1);
}

#[test]
fn implementation_checkpoint_dialog_renders_structured_result() {
    let (_temp, root) = temp_root();
    let prompt = "Step completed. Continue, retry, or stop the workflow.";
    let run = waiting_question_task_with_id(
        &root,
        None,
        "checkpoint",
        "implement",
        prompt,
        UserQuestionPresentation::Checkpoint {
            step: "implement".to_owned(),
        },
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    write_json(
        run.task_dir.join("artifacts").join("implement.json"),
        &json!({
            "changed_files": [
                "src/lib.rs",
                "tests/added_only.rs",
                "docs/modified_only.md",
                "README.md",
                "assets/logo.bin"
            ],
            "file_line_stats": [
                {
                    "path": "src/lib.rs",
                    "deleted": 1,
                    "added": 12,
                    "modified": 3
                },
                {
                    "path": "tests/added_only.rs",
                    "deleted": 0,
                    "added": 2,
                    "modified": 0
                },
                {
                    "path": "docs/modified_only.md",
                    "deleted": 0,
                    "added": 0,
                    "modified": 7
                },
                {
                    "path": "README.md",
                    "deleted": 0,
                    "added": 0,
                    "modified": 0
                }
            ],
            "validation_summary": "cargo fmt --check passed. cargo clippy passed; cargo test passed!",
            "patch_artifact": "patches/implement.patch"
        }),
    )
    .unwrap();
    let question_path = run.task_dir.join("questions").join("implement.json");
    let mut question: serde_json::Value = read_json(&question_path).unwrap();
    question["output_schema"] = json!({
        "title": "ImplementationResult",
        "type": "object"
    });
    write_json(&question_path, &question).unwrap();

    let mut app = test_app(root);
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
    let buffer = render_to_buffer(&mut app, 100, 30);
    let text = buffer_to_text(&buffer);

    assert!(text.contains("Implementation Result"));
    assert!(text.contains("Test summary"));
    let fmt_summary_row =
        row_containing(&buffer, "cargo fmt --check passed.").expect("fmt summary row");
    let clippy_summary_row =
        row_containing(&buffer, "cargo clippy passed;").expect("clippy summary row");
    let validation_summary_row = row_containing(&buffer, "cargo test passed!").expect("test summary row");
    assert_eq!(clippy_summary_row, fmt_summary_row + 1);
    assert_eq!(validation_summary_row, clippy_summary_row + 1);
    assert!(text.contains("Changed files (5)"));
    assert!(text.contains("src/lib.rs"));
    assert!(text.contains("-1  +12  ~3"));
    assert!(text.contains("tests/added_only.rs"));
    assert!(text.contains("docs/modified_only.md"));
    assert!(text.contains("README.md"));
    assert!(!text.contains("-0"));
    assert!(!text.contains("+0"));
    assert!(!text.contains("~0"));
    assert!(text.contains("assets/logo.bin"));
    assert!(text.contains("line stats unavailable"));
    assert!(!text.contains("Patch artifact"));
    assert!(!text.contains("patches/implement.patch"));
    assert!(text.contains("[ Continue ]"));
    assert!(text.contains("[ View Diffs ]"));
    assert!(text.contains("[ Retry ]"));
    assert!(text.contains("[ Stop ]"));
    assert!(
        app.layout
            .approval_button_hits
            .iter()
            .any(|hit| hit.button == ApprovalButton::ViewDiffs && hit.area.width > 0)
    );
    assert!(!text.contains("\"changed_files\""));
    assert!(!text.contains("\"validation_summary\""));
    assert!(!text.contains(prompt));
    let stats_row = row_containing(&buffer, "src/lib.rs").expect("src/lib.rs row");
    let deleted_badge =
        text_position_in_row(&buffer, "-1", stats_row).expect("deleted count badge");
    let added_badge = text_position_in_row(&buffer, "+12", stats_row).expect("added count badge");
    let modified_badge =
        text_position_in_row(&buffer, "~3", stats_row).expect("modified count badge");
    assert_eq!(buffer[deleted_badge].fg, app.palette.error);
    assert_eq!(buffer[added_badge].fg, app.palette.success);
    assert_eq!(buffer[modified_badge].fg, app.palette.warning);
    assert_eq!(buffer[deleted_badge].bg, Color::Reset);
    assert_eq!(buffer[added_badge].bg, Color::Reset);
    assert_eq!(buffer[modified_badge].bg, Color::Reset);
    assert_ne!(buffer[deleted_badge].bg, app.palette.diff_delete_bg);
    assert_ne!(buffer[added_badge].bg, app.palette.diff_add_bg);
    assert_ne!(buffer[modified_badge].bg, app.palette.diff_modify_bg);
    let added_only_row =
        row_containing(&buffer, "tests/added_only.rs").expect("tests/added_only.rs row");
    let added_only_badge =
        text_position_in_row(&buffer, "+2", added_only_row).expect("added-only count badge");
    assert_eq!(added_only_badge.0, added_badge.0);
    assert_eq!(buffer[added_only_badge].fg, app.palette.success);
    assert_eq!(buffer[added_only_badge].bg, Color::Reset);
    assert_ne!(buffer[added_only_badge].bg, app.palette.diff_add_bg);
    let modified_only_row =
        row_containing(&buffer, "docs/modified_only.md").expect("docs/modified_only.md row");
    let modified_only_badge =
        text_position_in_row(&buffer, "~7", modified_only_row).expect("modified-only count badge");
    assert_eq!(modified_only_badge.0, modified_badge.0);
    assert_eq!(buffer[modified_only_badge].fg, app.palette.warning);
    assert_eq!(buffer[modified_only_badge].bg, Color::Reset);
    assert_ne!(buffer[modified_only_badge].bg, app.palette.diff_modify_bg);
    let unavailable_row = row_containing(&buffer, "assets/logo.bin").expect("assets/logo.bin row");
    let unavailable_label =
        text_position_in_row(&buffer, "line stats unavailable", unavailable_row)
            .expect("unavailable line stats label");
    assert_eq!(unavailable_label.0, deleted_badge.0);
    let zero_stats_row = row_containing(&buffer, "README.md").expect("README.md row");
    let zero_stats_text = buffer_row_text(&buffer, zero_stats_row, 0, buffer.area.width);
    assert!(zero_stats_text.contains("README.md"));
    assert!(!zero_stats_text.contains("line stats unavailable"));
    assert_approval_body_starts_inside_margin(&buffer, &app);
}

#[test]
fn implementation_checkpoint_view_diffs_button_requires_changed_files() {
    let (_temp, root) = temp_root();
    let run = implementation_checkpoint_task(&root, &[]);

    let mut app = test_app(root);
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
    let buffer = render_to_buffer(&mut app, 100, 30);
    let text = buffer_to_text(&buffer);

    assert!(!text.contains("[ View Diffs ]"));
    assert!(
        !app.layout
            .approval_button_hits
            .iter()
            .any(|hit| hit.button == ApprovalButton::ViewDiffs)
    );
}

#[test]
fn implementation_checkpoint_view_diffs_shortcut_opens_agent_worktree_tabs() {
    let (_temp, root) = temp_git_root();
    let mut run = implementation_checkpoint_task(&root, &["tracked.txt", "new.txt", "tracked.txt"]);
    let (store, worktree) = attach_implementation_worktree(&root, &mut run);
    fs::write(worktree.join("tracked.txt"), "changed\n").unwrap();
    fs::write(worktree.join("new.txt"), "new\n").unwrap();

    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
    app.handle_key(
        KeyEvent::new(KeyCode::Char('v'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    let diff_tabs = app
        .tabs
        .iter()
        .filter_map(|tab| match &tab.kind {
            MainTabKind::GitDiff(diff) => Some(diff),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(diff_tabs.len(), 2);
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::GitDiff(GitDiffTab {
            target: GitDiffTarget::AgentWorktree(AgentWorktreeDiffTarget { path, .. }),
            ..
        })) if path == "tracked.txt"
    ));
    let document = match active_tab_kind(&app) {
        Some(MainTabKind::GitDiff(GitDiffTab {
            content: GitDiffContent::Diff(document),
            ..
        })) => document,
        other => panic!("expected active agent diff tab, got {other:?}"),
    };
    assert_eq!(document.left_title, "HEAD:tracked.txt");
    assert_eq!(document.right_title, "worktree:tracked.txt");
    assert_side_text(document, DiffSideForTest::Left, &["base"]);
    assert_side_text(document, DiffSideForTest::Right, &["changed"]);

    let metadata = store.read_metadata().unwrap();
    assert_eq!(metadata.status, TaskStatus::WaitingForUser);
    assert_eq!(
        metadata.step("implement").unwrap().status,
        StepStatus::WaitingForUser
    );
    assert!(store.question_path("implement").exists());

    let state = capture_tui_state(&app);
    assert!(
        !state
            .tabs
            .iter()
            .any(|tab| matches!(tab.kind, WorkspaceTabKindState::GitDiff { .. }))
    );
}

#[test]
fn implementation_checkpoint_view_diffs_mouse_activation_opens_tabs() {
    let (_temp, root) = temp_git_root();
    let mut run = implementation_checkpoint_task(&root, &["tracked.txt"]);
    let (_store, worktree) = attach_implementation_worktree(&root, &mut run);
    fs::write(worktree.join("tracked.txt"), "changed by mouse\n").unwrap();

    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
    render_to_buffer(&mut app, 100, 30);
    let hit = approval_button_hit(&app, ApprovalButton::ViewDiffs);
    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            hit.area.x,
            hit.area.y,
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::GitDiff(GitDiffTab {
            target: GitDiffTarget::AgentWorktree(AgentWorktreeDiffTarget { path, .. }),
            ..
        })) if path == "tracked.txt"
    ));
}

#[test]
fn implementation_checkpoint_view_diffs_focus_and_large_confirmation() {
    let (_temp, root) = temp_git_root();
    let changed = [
        "file_1.txt",
        "file_2.txt",
        "file_3.txt",
        "file_4.txt",
        "file_5.txt",
        "file_6.txt",
    ];
    let mut run = implementation_checkpoint_task(&root, &changed);
    let (_store, worktree) = attach_implementation_worktree(&root, &mut run);
    for path in changed {
        fs::write(worktree.join(path), format!("{path}\n")).unwrap();
    }

    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
    render_to_buffer(&mut app, 110, 30);
    app.handle_key(
        KeyEvent::new(KeyCode::Right, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    render_to_buffer(&mut app, 110, 30);
    let buttons = app
        .layout
        .approval_button_hits
        .iter()
        .map(|hit| hit.button)
        .collect::<Vec<_>>();
    assert_eq!(
        buttons,
        vec![
            ApprovalButton::Continue,
            ApprovalButton::ViewDiffs,
            ApprovalButton::Retry,
            ApprovalButton::Block
        ]
    );

    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(matches!(
        app.confirmation.as_ref().map(|(_, action)| action),
        Some(ConfirmAction::ViewImplementationDiffs { task_id, step_id, .. })
            if *task_id == run.metadata.id && step_id == "implement"
    ));
    assert!(
        !app.tabs
            .iter()
            .any(|tab| matches!(tab.kind, MainTabKind::GitDiff(_)))
    );
}

#[test]
fn review_checkpoint_dialog_renders_blocking_review_content() {
    let (_temp, root) = temp_root();
    let run = waiting_question_task_with_id(
        &root,
        None,
        "review",
        "approval",
        "Review blocked the workflow. Continue, retry/rework, or stop the task.",
        UserQuestionPresentation::ReviewApproval {
            review_step: "review".to_owned(),
        },
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    write_review_artifact(
        &run,
        serde_json::json!({
            "verdict": "block",
            "summary": "Two review findings need attention.",
            "findings": [
                {
                    "severity": "blocker",
                    "file": "src/lib.rs",
                    "line": 42,
                    "message": "This can panic on empty input."
                },
                {
                    "severity": "warning",
                    "file": "src/main.rs",
                    "line": 7,
                    "message": "This path is hard to diagnose."
                }
            ]
        }),
    );

    let mut app = test_app(root);
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
    let buffer = render_to_buffer(&mut app, 100, 30);
    let text = buffer_to_text(&buffer);

    assert!(!text.contains("Review Checkpoint"));
    assert!(text.contains("Review found blocking issues"));
    assert_eq!(text.matches("Review found blocking issues").count(), 1);
    assert!(text.contains("Two review findings need attention."));
    assert!(text.contains("BLOCKER"));
    assert!(text.contains("WARNING"));
    assert!(text.contains("src/lib.rs:42"));
    assert!(text.contains("This can panic on empty input."));
    assert!(text.contains("src/main.rs:7"));
    assert!(text.contains("This path is hard to diagnose."));
    assert!(!text.contains("\"verdict\""));
    assert!(!text.contains("\"findings\""));
    assert!(!text.contains("{"));

    let marker = text_position(&buffer, "! Review found blocking issues").unwrap();
    assert_eq!(buffer[marker].fg, app.palette.error);
    let summary = text_position(&buffer, "Summary: Two review findings need attention.").unwrap();
    assert_eq!(
        summary.1,
        marker.1.saturating_add(2),
        "review body should start below the approval dialog margin"
    );
    let findings = text_position(&buffer, "Findings").unwrap();
    assert_eq!(
        findings.1,
        summary.1.saturating_add(2),
        "review body should keep one separator row between summary and findings"
    );
    let status = text_position(&buffer, "Review found blocking issues").unwrap();
    assert_eq!(buffer[status].fg, app.palette.error);
    let blocker_icon = text_position(&buffer, "! BLOCKER").unwrap();
    assert_eq!(buffer[blocker_icon].fg, app.palette.error);
    let blocker_severity = text_position(&buffer, "BLOCKER").unwrap();
    assert_eq!(buffer[blocker_severity].fg, app.palette.error);
    let blocker_location = text_position(&buffer, "src/lib.rs:42").unwrap();
    assert_eq!(buffer[blocker_location].fg, app.palette.muted);
    let blocker_message = text_position(&buffer, "This can panic on empty input.").unwrap();
    assert_eq!(buffer[blocker_message].fg, app.palette.text);
    let warning_icon = text_position(&buffer, "! WARNING").unwrap();
    assert_eq!(buffer[warning_icon].fg, app.palette.warning);
    let warning_severity = text_position(&buffer, "WARNING").unwrap();
    assert_eq!(buffer[warning_severity].fg, app.palette.warning);
    let warning_location = text_position(&buffer, "src/main.rs:7").unwrap();
    assert_eq!(buffer[warning_location].fg, app.palette.muted);
    let warning_message = text_position(&buffer, "This path is hard to diagnose.").unwrap();
    assert_eq!(buffer[warning_message].fg, app.palette.text);
    assert_eq!(
        warning_severity.1,
        blocker_severity.1.saturating_add(2),
        "review findings should render with one blank separator row"
    );
    let body = app.layout.approval_body_hit.as_ref().unwrap();
    let separator_row = buffer_row_text(
        &buffer,
        blocker_severity.1.saturating_add(1),
        body.text_area.x,
        body.text_area.width,
    );
    assert!(
        separator_row.trim().is_empty(),
        "expected blank separator row between findings, got {separator_row:?}"
    );
}

#[test]
fn review_checkpoint_dialog_renders_pass_and_ascii_icons() {
    let (_temp, root) = temp_root();
    let run = waiting_question_task_with_id(
        &root,
        None,
        "review",
        "approval",
        "Review blocked the workflow. Continue, retry/rework, or stop the task.",
        UserQuestionPresentation::ReviewApproval {
            review_step: "review".to_owned(),
        },
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    write_review_artifact(
        &run,
        serde_json::json!({
            "verdict": "pass",
            "summary": "Review found no blocking issues.",
            "findings": []
        }),
    );

    let mut app = test_app(root);
    app.icon_mode = IconMode::Ascii;
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
    let buffer = render_to_buffer(&mut app, 100, 30);
    let text = buffer_to_text(&buffer);

    assert!(text.contains("[pass] Review passed"));
    assert_eq!(text.matches("Review passed").count(), 1);
    assert!(text.contains("Review found no blocking issues."));
    assert!(text.contains("No blocking findings."));
    assert!(!text.contains("✓"));
    assert!(!text.contains("Review Checkpoint"));
    assert!(!text.contains("\"verdict\""));

    let status = text_position(&buffer, "Review passed").unwrap();
    assert_eq!(buffer[status].fg, app.palette.success);
    let marker = text_position(&buffer, "[pass]").unwrap();
    assert_eq!(buffer[marker].fg, app.palette.success);
}

#[test]
fn visible_checkpoint_stays_open_while_live_question_waits_until_dismissed() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    let root = workspace.root.clone();
    let (task_key, _) = seed_active_task_tab(&mut app, "live");
    let task_id = uuid::Uuid::new_v4();
    let (answer_tx, mut answer_rx) = mpsc::unbounded_channel();
    let checkpoint = waiting_question_task_with_id(
        &root,
        None,
        "checkpoint",
        "plan",
        "Approve the generated plan?",
        UserQuestionPresentation::PlanApproval {
            plan_step: "plan".to_owned(),
        },
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    app.refresh_tasks();
    app.selected_task_card = Some(TaskCardSelection::Recent(checkpoint.metadata.id));
    show_dashboard_for_modal(&mut app);

    let text = render_to_text(&mut app, 100, 30);
    assert!(text.contains("Plan"));
    assert!(!text.contains("Plan Checkpoint"));
    assert!(app.protected_user_question_key.is_some());

    seed_live_user_question(
        &mut app,
        task_key,
        task_id,
        answer_tx,
        "Install update?",
        vec![UserQuestionOption {
            label: "Update now".to_owned(),
            description: String::new(),
            recommended: true,
        }],
    );

    let text = render_to_text(&mut app, 100, 30);
    assert!(text.contains("Plan"));
    assert!(!text.contains("Plan Checkpoint"));
    assert!(!text.contains("Install update?"));
    assert!(
        app.active_tasks
            .get(&task_key)
            .unwrap()
            .pending_live_question
            .is_some()
    );

    app.handle_key(
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let text = render_to_text(&mut app, 100, 30);
    assert!(!text.contains("Plan Checkpoint"));
    assert!(text.contains("Install update?"));

    app.handle_key(
        KeyEvent::new(KeyCode::Char('1'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let answer = answer_rx.try_recv().unwrap();
    assert_eq!(answer.selected_index, 0);
    assert_eq!(answer.answer["answer"], "Update now");
}

#[test]
fn visible_ordinary_question_stays_open_while_live_question_waits_until_dismissed() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    let root = workspace.root.clone();
    let (task_key, _) = seed_active_task_tab(&mut app, "live");
    let task_id = uuid::Uuid::new_v4();
    let (answer_tx, mut answer_rx) = mpsc::unbounded_channel();
    let ordinary = waiting_question_task_with_id(
        &root,
        None,
        "ordinary",
        "ask",
        "Choose the implementation path.",
        UserQuestionPresentation::Question,
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    app.refresh_tasks();
    app.selected_task_card = Some(TaskCardSelection::Recent(ordinary.metadata.id));
    show_dashboard_for_modal(&mut app);

    let text = render_to_text(&mut app, 100, 30);
    assert!(text.contains("Choose the implementation path."));
    assert!(app.protected_user_question_key.is_some());

    seed_live_user_question(
        &mut app,
        task_key,
        task_id,
        answer_tx,
        "Install update?",
        vec![UserQuestionOption {
            label: "Update now".to_owned(),
            description: String::new(),
            recommended: true,
        }],
    );

    let text = render_to_text(&mut app, 100, 30);
    assert!(text.contains("Choose the implementation path."));
    assert!(!text.contains("Install update?"));

    app.handle_key(
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let text = render_to_text(&mut app, 100, 30);
    assert!(!text.contains("Choose the implementation path."));
    assert!(text.contains("Install update?"));

    app.handle_key(
        KeyEvent::new(KeyCode::Char('1'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let answer = answer_rx.try_recv().unwrap();
    assert_eq!(answer.selected_index, 0);
}

#[test]
fn protected_ordinary_question_rerender_keeps_selection_visible() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    let root = workspace.root.clone();
    let ordinary = waiting_question_task_with_id(
        &root,
        None,
        "ordinary",
        "ask",
        "Choose the implementation path.",
        UserQuestionPresentation::Question,
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    write_json(
        ordinary.task_dir.join("questions").join("ask.json"),
        &serde_json::json!({
            "task_id": ordinary.metadata.id,
            "step_id": "ask",
            "question": "Choose the implementation path.",
            "presentation": UserQuestionPresentation::Question,
            "options": [
                {"label": "First", "description": "Use the first path.", "recommended": true},
                {"label": "Second", "description": "Use the second path.", "recommended": false}
            ],
            "output_schema": {"type": "object"}
        }),
    )
    .unwrap();
    app.refresh_tasks();
    app.selected_task_card = Some(TaskCardSelection::Recent(ordinary.metadata.id));

    let text = render_to_text(&mut app, 100, 30);
    assert!(text.contains("> 1. ★ First"));
    assert!(app.protected_user_question_key.is_some());

    app.handle_key(
        KeyEvent::new(KeyCode::Down, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let buffer = render_to_buffer(&mut app, 100, 30);
    let text = buffer_to_text(&buffer);

    assert!(text.contains("> 2.   Second"), "{text}");
    let selected_marker = text_position(&buffer, "> 2.").unwrap();
    assert_eq!(buffer[selected_marker].fg, app.palette.selection_bg);
}

#[test]
fn visible_live_question_stays_open_while_persisted_question_waits() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx: _app_tx,
        log_tx: _log_tx,
    } = ChannelAppFixture::new();
    let root = workspace.root.clone();
    let (task_key, _) = seed_active_task_tab(&mut app, "live");
    let task_id = uuid::Uuid::new_v4();
    let (answer_tx, _answer_rx) = mpsc::unbounded_channel();
    seed_live_user_question(
        &mut app,
        task_key,
        task_id,
        answer_tx,
        "Live question?",
        vec![UserQuestionOption {
            label: "Answer live".to_owned(),
            description: String::new(),
            recommended: true,
        }],
    );
    let text = render_to_text(&mut app, 100, 30);
    assert!(text.contains("Live question?"));

    let persisted = waiting_question_task_with_id(
        &root,
        None,
        "persisted",
        "ask",
        "Persisted question?",
        UserQuestionPresentation::Question,
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    app.refresh_tasks();
    app.selected_task_card = Some(TaskCardSelection::Recent(persisted.metadata.id));

    let text = render_to_text(&mut app, 100, 30);
    assert!(text.contains("Live question?"));
    assert!(!text.contains("Persisted question?"));
}

#[test]
fn same_step_live_question_waits_behind_visible_live_question() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    let (task_key, _) = seed_active_task_tab(&mut app, "live");
    let task_id = uuid::Uuid::new_v4();
    let (answer_tx, mut answer_rx) = mpsc::unbounded_channel();
    seed_live_user_question(
        &mut app,
        task_key,
        task_id,
        answer_tx,
        "First question?",
        vec![UserQuestionOption {
            label: "First answer".to_owned(),
            description: String::new(),
            recommended: true,
        }],
    );
    let text = render_to_text(&mut app, 100, 30);
    assert!(text.contains("First question?"));

    app.handle_tui_message(TuiMessage::Task(TuiTaskMessage::Event {
        task_key,
        event: crate::task_runner::TaskEvent::Harness(
            crate::harness_adapters::HarnessStreamEvent::UserQuestion {
                step_id: "plan".to_owned(),
                user_question: HarnessUserQuestion {
                    question: "Second question?".to_owned(),
                    options: vec![UserQuestionOption {
                    label: "Second answer".to_owned(),
                    description: String::new(),
                    recommended: true,
                }],
                    kind: crate::harness_adapters::HarnessQuestionKind::Clarification,
                },
            },
        ),
    }));

    let text = render_to_text(&mut app, 100, 30);
    assert!(text.contains("First question?"));
    assert!(!text.contains("Second question?"));
    assert_eq!(
        app.active_tasks
            .get(&task_key)
            .unwrap()
            .queued_live_questions
            .len(),
        1
    );

    app.handle_key(
        KeyEvent::new(KeyCode::Char('1'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let first_answer = answer_rx.try_recv().unwrap();
    assert_eq!(first_answer.answer["answer"], "First answer");

    let text = render_to_text(&mut app, 100, 30);
    assert!(text.contains("Second question?"));
    assert!(!text.contains("First question?"));
}

#[test]
fn dismissed_live_question_promotes_queued_live_question() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    let (task_key, _) = seed_active_task_tab(&mut app, "live");
    let task_id = uuid::Uuid::new_v4();
    let (answer_tx, mut answer_rx) = mpsc::unbounded_channel();
    seed_live_user_question(
        &mut app,
        task_key,
        task_id,
        answer_tx,
        "First question?",
        vec![UserQuestionOption {
            label: "First answer".to_owned(),
            description: String::new(),
            recommended: true,
        }],
    );
    let text = render_to_text(&mut app, 100, 30);
    assert!(text.contains("First question?"));

    app.handle_tui_message(TuiMessage::Task(TuiTaskMessage::Event {
        task_key,
        event: crate::task_runner::TaskEvent::Harness(
            crate::harness_adapters::HarnessStreamEvent::UserQuestion {
                step_id: "plan".to_owned(),
                user_question: HarnessUserQuestion {
                    question: "Second question?".to_owned(),
                    options: vec![UserQuestionOption {
                    label: "Second answer".to_owned(),
                    description: String::new(),
                    recommended: true,
                }],
                    kind: crate::harness_adapters::HarnessQuestionKind::Clarification,
                },
            },
        ),
    }));
    assert_eq!(
        app.active_tasks
            .get(&task_key)
            .unwrap()
            .queued_live_questions
            .len(),
        1
    );

    app.handle_key(
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    let text = render_to_text(&mut app, 100, 30);
    assert!(!text.contains("First question?"));
    assert!(text.contains("Second question?"));
    assert!(answer_rx.try_recv().is_err());
    assert_eq!(
        app.active_tasks
            .get(&task_key)
            .unwrap()
            .queued_live_questions
            .len(),
        0
    );

    app.handle_key(
        KeyEvent::new(KeyCode::Char('1'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let answer = answer_rx.try_recv().unwrap();
    assert_eq!(answer.answer["answer"], "Second answer");
}

#[test]
fn confirmation_waits_behind_visible_question_until_dismissed() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    let root = workspace.root.clone();
    let ordinary = waiting_question_task_with_id(
        &root,
        None,
        "ordinary",
        "ask",
        "Choose the implementation path.",
        UserQuestionPresentation::Question,
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    app.refresh_tasks();
    app.selected_task_card = Some(TaskCardSelection::Recent(ordinary.metadata.id));
    let text = render_to_text(&mut app, 100, 30);
    assert!(text.contains("Choose the implementation path."));

    app.confirmation = Some((
        "Abort all active workflow tasks?".to_owned(),
        ConfirmAction::AbortAllTasks,
    ));
    let text = render_to_text(&mut app, 100, 30);
    assert!(text.contains("Choose the implementation path."));
    assert!(!text.contains("Abort all active workflow tasks?"));
    assert!(app.confirmation.is_some());

    app.handle_key(
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let text = render_to_text(&mut app, 100, 30);
    assert!(!text.contains("Choose the implementation path."));
    assert!(text.contains("Abort all active workflow tasks?"));
}

#[test]
fn visible_completion_result_waits_before_new_confirmation_and_question() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    let root = workspace.root.clone();
    let answer = "# Latched Ask Result\n\nCompletion body remains visible.";
    let (completion_task_id, completion_task_dir) =
        write_completed_ask_task(&root, "ask", "latched completion", answer);
    let completion_task_key = seed_active_task_for_finished_task(
        &mut app,
        completion_task_id,
        completion_task_dir.clone(),
    );
    finish_task_ok(
        &mut app,
        completion_task_key,
        completion_task_id,
        completion_task_dir,
        TaskStatus::Completed,
    );
    show_dashboard_for_modal(&mut app);

    let text = render_to_text(&mut app, 120, 30);
    assert!(text.contains("Latched Ask Result"), "{text}");

    let (live_task_key, _) = seed_active_task_tab(&mut app, "live question");
    let (answer_tx, _answer_rx) = mpsc::unbounded_channel();
    seed_live_user_question(
        &mut app,
        live_task_key,
        uuid::Uuid::new_v4(),
        answer_tx,
        "Live question should wait?",
        vec![UserQuestionOption {
            label: "Proceed".to_owned(),
            description: String::new(),
            recommended: true,
        }],
    );
    app.confirmation = Some((
        "Confirm should wait behind completion?".to_owned(),
        ConfirmAction::AbortAllTasks,
    ));

    let text = render_to_text(&mut app, 120, 30);
    assert!(text.contains("Latched Ask Result"), "{text}");
    assert!(
        !text.contains("Confirm should wait behind completion?"),
        "{text}"
    );
    assert!(!text.contains("Live question should wait?"), "{text}");

    app.handle_key(
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.pending_completion_result_dialog().is_none());
    let text = render_to_text(&mut app, 120, 30);
    assert!(
        text.contains("Confirm should wait behind completion?"),
        "{text}"
    );
    assert!(!text.contains("Live question should wait?"), "{text}");

    app.handle_key(
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let text = render_to_text(&mut app, 120, 30);
    assert!(text.contains("Live question should wait?"), "{text}");
}

#[test]
fn transient_overlays_are_cleared_and_not_reopened_while_question_is_protected() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    let root = workspace.root.clone();
    let ordinary = waiting_question_task_with_id(
        &root,
        None,
        "ordinary",
        "ask",
        "Choose the implementation path.",
        UserQuestionPresentation::Question,
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    app.refresh_tasks();
    app.selected_task_card = Some(TaskCardSelection::Recent(ordinary.metadata.id));
    let text = render_to_text(&mut app, 100, 30);
    assert!(text.contains("Choose the implementation path."));

    app.command_palette = Some(CommandPalette {
        query: String::new(),
        selected: 0,
    });
    app.interactive_picker = Some(InteractiveHarnessPicker {
        harnesses: Vec::new(),
        selected: 0,
    });
    app.settings.popover = Some(SettingsPopover::Harness { selected: 0 });
    app.composer.popover = Some(ComposerPopover::Mode { selected: 0 });
    app.composer.slash_completion = Some(SlashCommandCompletion { selected: 0 });

    let text = render_to_text(&mut app, 100, 30);
    assert!(text.contains("Choose the implementation path."));
    assert!(app.command_palette.is_none());
    assert!(app.interactive_picker.is_none());
    assert!(app.settings.popover.is_none());
    assert!(app.composer.popover.is_none());
    assert!(app.composer.slash_completion.is_none());

    app.handle_key(
        KeyEvent::new(KeyCode::Char('p'), KeyModifiers::CONTROL),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.command_palette.is_none());
}

#[test]
fn selected_run_changes_do_not_replace_protected_question_dialog() {
    let (_temp, root) = temp_root();
    let first = waiting_question_task_with_id(
        &root,
        None,
        "first",
        "ask",
        "First selected question?",
        UserQuestionPresentation::Question,
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    let second = waiting_question_task_with_id(
        &root,
        None,
        "second",
        "ask",
        "Second selected question?",
        UserQuestionPresentation::Question,
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(2),
    );
    let mut app = test_app(root);
    app.recent_tasks = vec![first.clone(), second.clone()];
    app.selected_task_card = Some(TaskCardSelection::Recent(first.metadata.id));

    let text = render_to_text(&mut app, 100, 30);
    assert!(text.contains("First selected question?"));

    app.selected_task_card = Some(TaskCardSelection::Recent(second.metadata.id));
    let text = render_to_text(&mut app, 100, 30);
    assert!(text.contains("First selected question?"));
    assert!(!text.contains("Second selected question?"));
}

#[test]
fn protected_question_footer_reports_waiting_question_count_when_idle() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx: _app_tx,
        log_tx: _log_tx,
    } = ChannelAppFixture::new();
    let root = workspace.root.clone();
    let (task_key, _) = seed_active_task_tab(&mut app, "live");
    let task_id = uuid::Uuid::new_v4();
    let (answer_tx, _answer_rx) = mpsc::unbounded_channel();
    let ordinary = waiting_question_task_with_id(
        &root,
        None,
        "ordinary",
        "ask",
        "Choose the implementation path.",
        UserQuestionPresentation::Question,
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    app.refresh_tasks();
    app.selected_task_card = Some(TaskCardSelection::Recent(ordinary.metadata.id));
    let _ = render_to_text(&mut app, 100, 30);

    seed_live_user_question(
        &mut app,
        task_key,
        task_id,
        answer_tx,
        "Install update?",
        vec![UserQuestionOption {
            label: "Update now".to_owned(),
            description: String::new(),
            recommended: true,
        }],
    );

    let _ = render_to_text(&mut app, 100, 30);
    assert_eq!(
        app.footer_message(),
        Some(("1 user question waiting".to_owned(), FooterTone::Warning))
    );

    app.status_message = Some("explicit status".to_owned());
    assert_eq!(
        app.footer_message(),
        Some(("explicit status".to_owned(), FooterTone::Success))
    );
}

#[test]
fn protected_live_question_footer_does_not_count_persisted_copy_as_waiter() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx: _app_tx,
        log_tx: _log_tx,
    } = ChannelAppFixture::new();
    let root = workspace.root.clone();
    let (task_key, _) = seed_active_task_tab(&mut app, "live");
    let task_id = uuid::Uuid::new_v4();
    let (answer_tx, _answer_rx) = mpsc::unbounded_channel();
    seed_live_user_question(
        &mut app,
        task_key,
        task_id,
        answer_tx,
        "Live question?",
        vec![UserQuestionOption {
            label: "Answer live".to_owned(),
            description: String::new(),
            recommended: true,
        }],
    );

    let text = render_to_text(&mut app, 100, 30);
    assert!(text.contains("Live question?"));
    assert!(app.protected_user_question_key.is_some());

    let _persisted = waiting_question_task_with_id(
        &root,
        Some(task_id),
        "live",
        "plan",
        "Live question?",
        UserQuestionPresentation::Question,
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    app.refresh_tasks();

    let text = render_to_text(&mut app, 100, 30);
    assert!(text.contains("Live question?"));
    assert_eq!(app.protected_user_question_waiter_count(), 0);
    assert_ne!(
        app.footer_message(),
        Some(("1 user question waiting".to_owned(), FooterTone::Warning))
    );
}

#[test]
fn live_question_priority_is_unchanged_when_no_checkpoint_is_protected() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx: _app_tx,
        log_tx: _log_tx,
    } = ChannelAppFixture::new();
    let root = workspace.root.clone();
    let (task_key, _) = seed_active_task_tab(&mut app, "live");
    let task_id = uuid::Uuid::new_v4();
    let (answer_tx, _answer_rx) = mpsc::unbounded_channel();
    let ordinary = waiting_question_task_with_id(
        &root,
        None,
        "ordinary",
        "ask",
        "Persisted question?",
        UserQuestionPresentation::Question,
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    app.refresh_tasks();
    app.selected_task_card = Some(TaskCardSelection::Recent(ordinary.metadata.id));

    seed_live_user_question(
        &mut app,
        task_key,
        task_id,
        answer_tx,
        "Live question?",
        vec![UserQuestionOption {
            label: "Answer live".to_owned(),
            description: String::new(),
            recommended: true,
        }],
    );

    let text = render_to_text(&mut app, 100, 30);
    assert!(text.contains("Live question?"));
    assert!(!text.contains("Persisted question?"));
}

#[test]
fn answered_live_question_does_not_hide_later_plan_approval_for_same_step() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    let root = workspace.root.clone();
    let (task_key, _) = seed_active_task_tab(&mut app, "test");
    let task_id = uuid::Uuid::new_v4();
    let (answer_tx, mut answer_rx) = mpsc::unbounded_channel();
    seed_live_user_question(
        &mut app,
        task_key,
        task_id,
        answer_tx,
        "Clarify the plan.",
        vec![UserQuestionOption {
            label: "Use current plan".to_owned(),
            description: String::new(),
            recommended: true,
        }],
    );

    show_dashboard_for_modal(&mut app);
    render_to_text(&mut app, 100, 30);
    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Char('1'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let _ = answer_rx.try_recv().unwrap();
    assert!(
        app.dismissed_user_questions
            .contains(&UserQuestionKey::question(task_id, "plan"))
    );

    let _run = waiting_question_task_with_id(
        &root,
        Some(task_id),
        "test",
        "plan",
        "Approve the generated plan?",
        UserQuestionPresentation::PlanApproval {
            plan_step: "plan".to_owned(),
        },
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    app.refresh_tasks();
    app.selected_task_card = Some(TaskCardSelection::Active(task_key));

    let text = render_to_text(&mut app, 100, 30);

    assert!(text.contains("Plan"));
    assert!(!text.contains("Plan Checkpoint"));
    assert!(!text.contains("Approve the generated plan?"));
    assert!(text.contains("Generated plan"));
}

#[test]
fn selected_waiting_run_dialog_is_prioritized_for_recent_and_active_cards() {
    let (_temp, root) = temp_root();
    let older = waiting_question_task_with_id(
        &root,
        None,
        "older",
        "ask",
        "Older waiting question?",
        UserQuestionPresentation::Question,
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    let selected_recent = waiting_question_task_with_id(
        &root,
        None,
        "selected",
        "ask",
        "Selected recent question?",
        UserQuestionPresentation::Question,
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(2),
    );
    let selected_active = waiting_question_task_with_id(
        &root,
        None,
        "active",
        "ask",
        "Selected active question?",
        UserQuestionPresentation::Question,
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(3),
    );
    let mut app = test_app(root);
    app.recent_tasks = vec![
        older.clone(),
        selected_recent.clone(),
        selected_active.clone(),
    ];

    app.selected_task_card = Some(TaskCardSelection::Recent(selected_recent.metadata.id));
    let dialog = app
        .pending_user_question_dialog()
        .expect("selected recent dialog");
    assert_eq!(dialog.task_id, selected_recent.metadata.id);
    assert_eq!(dialog.question, "Selected recent question?");

    let (task_key, _) = seed_active_task_tab(&mut app, "active");
    app.active_tasks.get_mut(&task_key).unwrap().task_id = Some(selected_active.metadata.id);
    app.selected_task_card = Some(TaskCardSelection::Active(task_key));
    let dialog = app
        .pending_user_question_dialog()
        .expect("selected active dialog");
    assert_eq!(dialog.task_id, selected_active.metadata.id);
    assert_eq!(dialog.question, "Selected active question?");
}

#[test]
fn blocked_checkpoint_stop_from_dashboard_keeps_task_blocked() {
    let (_temp, root) = temp_root();
    let run = reworkable_review_blocked_task(&root);
    let before_error = run
        .metadata
        .step("review")
        .unwrap()
        .error
        .clone()
        .expect("blocked reason");
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    app.recent_tasks = vec![run.clone()];
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));

    app.resume_selected_dashboard_task(&app_tx);
    render_to_text(&mut app, 120, 40);
    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Char('s'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    let store = ArtifactStore::open(&root, run.metadata.id).unwrap();
    let metadata = store.read_metadata().unwrap();
    assert_eq!(metadata.status, TaskStatus::Blocked);
    assert_eq!(metadata.step("review").unwrap().status, StepStatus::Blocked);
    assert_eq!(
        metadata.step("review").unwrap().error.as_deref(),
        Some(before_error.as_str())
    );
    assert!(app.pending_user_question_dialog().is_none());
}

#[test]
fn confirmation_buttons_cancel_or_execute_pending_action() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    let root = workspace.root.clone();

    app.confirmation = Some(("Cancel this?".to_owned(), ConfirmAction::AbortAllTasks));
    render_to_text(&mut app, 90, 20);
    let cancel = confirmation_button_hit(&app, ConfirmationButton::Cancel);
    let should_quit = app
        .handle_mouse_event_with_channels(
            mouse(
                MouseEventKind::Down(MouseButton::Left),
                cancel.area.x,
                cancel.area.y,
            ),
            &app_tx,
            &log_tx,
        )
        .unwrap();
    assert!(!should_quit);
    assert!(app.confirmation.is_none());

    let task_id = uuid::Uuid::new_v4();
    write_completed_task_with_final_patch(&root, task_id, "confirm button apply");
    app.confirmation = Some((
        "Apply this?".to_owned(),
        ConfirmAction::ApplyFinal { task_id },
    ));
    render_to_text(&mut app, 90, 20);
    let confirm = confirmation_button_hit(&app, ConfirmationButton::Confirm);
    let should_quit = app
        .handle_mouse_event_with_channels(
            mouse(
                MouseEventKind::Down(MouseButton::Left),
                confirm.area.x,
                confirm.area.y,
            ),
            &app_tx,
            &log_tx,
        )
        .unwrap();

    assert!(!should_quit);
    assert!(app.confirmation.is_none());
    assert!(
        app.queue_items
            .iter()
            .any(|item| matches!(item.kind, crate::queue::QueueItemKind::TaskDelivery { task_id: item_task_id, .. } if item_task_id == task_id))
    );
}

#[test]
fn confirmation_enter_and_escape_behaviors_remain() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    let root = workspace.root.clone();

    app.confirmation = Some(("Cancel this?".to_owned(), ConfirmAction::AbortAllTasks));
    render_to_text(&mut app, 90, 20);
    let should_quit = app
        .handle_key(
            KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
    assert!(!should_quit);
    assert!(app.confirmation.is_none());

    let task_id = uuid::Uuid::new_v4();
    write_completed_task_with_final_patch(&root, task_id, "confirm enter apply");
    app.confirmation = Some((
        "Apply this?".to_owned(),
        ConfirmAction::ApplyFinal { task_id },
    ));
    render_to_text(&mut app, 90, 20);
    let should_quit = app
        .handle_key(
            KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
    assert!(!should_quit);
    assert!(app.confirmation.is_none());
    assert!(
        app.queue_items
            .iter()
            .any(|item| matches!(item.kind, crate::queue::QueueItemKind::TaskDelivery { task_id: item_task_id, .. } if item_task_id == task_id))
    );
}

#[test]
fn confirmation_dialog_button_focus_right_enter_cancels_default_enter_confirms() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    let root = workspace.root.clone();
    let confirm_task_id = uuid::Uuid::new_v4();
    write_completed_task_with_final_patch(&root, confirm_task_id, "confirm focused apply");

    app.confirmation = Some((
        "Apply focused default?".to_owned(),
        ConfirmAction::ApplyFinal {
            task_id: confirm_task_id,
        },
    ));
    let buffer = render_to_buffer(&mut app, 90, 20);
    assert_button_focused(
        &buffer,
        &app,
        confirmation_button_hit(&app, ConfirmationButton::Confirm).area,
    );
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(
        app.queue_items
            .iter()
            .any(|item| matches!(item.kind, QueueItemKind::TaskDelivery { task_id, .. } if task_id == confirm_task_id))
    );

    let cancel_task_id = uuid::Uuid::new_v4();
    app.confirmation = Some((
        "Cancel focused action?".to_owned(),
        ConfirmAction::ApplyFinal {
            task_id: cancel_task_id,
        },
    ));
    render_to_buffer(&mut app, 90, 20);
    app.handle_key(
        KeyEvent::new(KeyCode::Right, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let buffer = render_to_buffer(&mut app, 90, 20);
    assert_button_focused(
        &buffer,
        &app,
        confirmation_button_hit(&app, ConfirmationButton::Cancel).area,
    );

    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert!(app.confirmation.is_none());
    assert!(
        app.queue_items
            .iter()
            .all(|item| !matches!(item.kind, QueueItemKind::TaskDelivery { task_id, .. } if task_id == cancel_task_id))
    );
}

#[test]
fn current_session_step_error_renders_failure_dialog_and_enter_opens_step_output() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    let root = workspace.root.clone();
    let (task_id, task_dir) = write_step_error_task(
        &root,
        "broken workflow",
        TaskStatus::Failed,
        &[
            ("plan", None),
            ("implement", Some("compile failed\nmissing semicolon")),
        ],
    );
    let task_key = seed_active_task_for_finished_task(&mut app, task_id, task_dir.clone());

    finish_task_ok(&mut app, task_key, task_id, task_dir, TaskStatus::Failed);
    show_dashboard_for_modal(&mut app);
    let text = render_to_text(&mut app, 120, 32);

    assert!(text.contains("Step failed"), "{text}");
    assert!(text.contains("Reason"), "{text}");
    assert!(text.contains("compile failed"), "{text}");
    assert!(text.contains("[ Open Task ]"), "{text}");
    assert!(text.contains("[ Dismiss ]"), "{text}");
    assert!(!text.contains("Task:"), "{text}");
    assert!(!text.contains("ID:"), "{text}");
    assert!(!text.contains("Step:"), "{text}");

    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert!(app.pending_step_failure_dialog().is_none());
    let tab_id = app.active_tab_id().expect("active task output tab");
    let state = app
        .task_output_state_for_tab(tab_id)
        .expect("task output state");
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Task(tab)) if tab.task_id == task_id && tab.mode == TaskTabMode::Output
    ));
    assert!(state.expanded_steps.contains("implement"));
    assert!(matches!(
        state.entries.get(state.selected_output),
        Some(TaskOutputEntry::LiveTranscript { step_id }) if step_id == "implement"
    ));
}

#[test]
fn step_failure_dialog_button_focus_right_enter_dismisses_default_enter_opens_output() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    let root = workspace.root.clone();
    let (open_task_id, open_task_dir) = write_step_error_task(
        &root,
        "open failure",
        TaskStatus::Failed,
        &[("implement", Some("open this failure"))],
    );
    let task_key =
        seed_active_task_for_finished_task(&mut app, open_task_id, open_task_dir.clone());
    finish_task_ok(
        &mut app,
        task_key,
        open_task_id,
        open_task_dir,
        TaskStatus::Failed,
    );
    show_dashboard_for_modal(&mut app);

    let buffer = render_to_buffer(&mut app, 100, 24);
    assert_button_focused(
        &buffer,
        &app,
        step_failure_button_hit(&app, StepFailureDialogButton::OpenRun).area,
    );
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Task(tab)) if tab.task_id == open_task_id && tab.mode == TaskTabMode::Output
    ));

    let (dismiss_task_id, _) = write_step_error_task(
        &root,
        "dismiss failure",
        TaskStatus::Failed,
        &[("review", Some("dismiss this failure"))],
    );
    app.refresh_tasks();
    app.enqueue_step_failure_dialog_for_task(dismiss_task_id);
    show_dashboard_for_modal(&mut app);
    render_to_buffer(&mut app, 100, 24);
    app.handle_key(
        KeyEvent::new(KeyCode::Right, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let buffer = render_to_buffer(&mut app, 100, 24);
    assert_button_focused(
        &buffer,
        &app,
        step_failure_button_hit(&app, StepFailureDialogButton::Dismiss).area,
    );
    assert_eq!(
        app.focused_step_failure_dialog_button(),
        StepFailureDialogButton::Dismiss
    );

    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert!(app.pending_step_failure_dialog().is_none());
    assert!(!matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Task(tab)) if tab.task_id == dismiss_task_id
    ));
}

#[test]
fn step_failure_dialog_escape_and_dismiss_click_close_it() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    let root = workspace.root.clone();
    let (task_id, task_dir) = write_step_error_task(
        &root,
        "dismiss failure",
        TaskStatus::Failed,
        &[("implement", Some("first failure"))],
    );
    let task_key = seed_active_task_for_finished_task(&mut app, task_id, task_dir.clone());
    finish_task_ok(&mut app, task_key, task_id, task_dir, TaskStatus::Failed);
    show_dashboard_for_modal(&mut app);

    render_to_text(&mut app, 100, 24);
    app.handle_key(
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.pending_step_failure_dialog().is_none());

    let (task_id, task_dir) = write_step_error_task(
        &root,
        "dismiss click failure",
        TaskStatus::Failed,
        &[("review", Some("second failure"))],
    );
    let task_key = seed_active_task_for_finished_task(&mut app, task_id, task_dir.clone());
    finish_task_ok(&mut app, task_key, task_id, task_dir, TaskStatus::Failed);
    show_dashboard_for_modal(&mut app);
    render_to_text(&mut app, 100, 24);
    let dismiss = step_failure_button_hit(&app, StepFailureDialogButton::Dismiss);

    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        dismiss.area.x,
        dismiss.area.y,
    ));

    assert!(app.pending_step_failure_dialog().is_none());
}

#[test]
fn step_failure_dialog_only_comes_from_current_session_failed_finish() {
    let (_temp, root) = temp_root();
    write_step_error_task(
        &root,
        "historical failure",
        TaskStatus::Failed,
        &[("implement", Some("old failure"))],
    );
    let mut app = test_app(root.clone());

    assert!(app.pending_step_failure_dialog().is_none());
    assert!(!render_to_text(&mut app, 100, 24).contains("Step failed"));

    let (task_id, task_dir) = write_step_error_task(
        &root,
        "clean current finish",
        TaskStatus::Completed,
        &[("implement", None)],
    );
    let task_key = seed_active_task_for_finished_task(&mut app, task_id, task_dir.clone());
    finish_task_ok(&mut app, task_key, task_id, task_dir, TaskStatus::Completed);
    assert!(app.pending_step_failure_dialog().is_none());

    let (task_id, task_dir) = write_step_error_task(
        &root,
        "waiting current finish",
        TaskStatus::WaitingForUser,
        &[("plan", Some("should not notify while waiting"))],
    );
    let task_key = seed_active_task_for_finished_task(&mut app, task_id, task_dir.clone());
    finish_task_ok(
        &mut app,
        task_key,
        task_id,
        task_dir,
        TaskStatus::WaitingForUser,
    );
    assert!(app.pending_step_failure_dialog().is_none());
}

#[test]
fn non_failed_run_finish_with_stale_step_error_does_not_show_step_failure_dialog() {
    let AppFixture { workspace, mut app } = AppFixture::new();
    let root = workspace.root.clone();

    for status in [TaskStatus::Blocked, TaskStatus::Stopped] {
        let (task_id, task_dir) = write_step_error_task(
            &root,
            "stale step error",
            status,
            &[("review", Some("stale review failure"))],
        );
        let task_key = seed_active_task_for_finished_task(&mut app, task_id, task_dir.clone());

        finish_task_ok(&mut app, task_key, task_id, task_dir, status);
        show_dashboard_for_modal(&mut app);
        let text = render_to_text(&mut app, 120, 32);

        assert!(app.pending_step_failure_dialog().is_none());
        assert!(!text.contains("Step failed"), "{text}");
        assert!(!text.contains("stale review failure"), "{text}");
    }
}

#[test]
fn dashboard_card_abort_suppresses_step_failure_dialog_for_stopped_finish() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    let root = workspace.root.clone();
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
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    let root = workspace.root.clone();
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
fn run_finished_error_text_alone_does_not_suppress_step_failure_dialog() {
    let AppFixture { workspace, mut app } = AppFixture::new();
    let root = workspace.root.clone();
    let (task_id, task_dir) = write_step_error_task(
        &root,
        "ordinary abort error",
        TaskStatus::Failed,
        &[("implement", Some("ordinary step error"))],
    );
    let task_key = seed_active_task_for_finished_task(&mut app, task_id, task_dir);

    app.handle_tui_message(TuiMessage::Task(TuiTaskMessage::Finished {
        task_key,
        result: Err("aborted by user".to_owned()),
    }));

    assert!(app.pending_step_failure_dialog().is_some());
}

#[test]
fn confirmation_and_user_question_take_priority_over_step_failure_dialog() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    let root = workspace.root.clone();
    let waiting = waiting_question_task_with_id(
        &root,
        None,
        "waiting question",
        "plan",
        "Answer first?",
        UserQuestionPresentation::Question,
        OffsetDateTime::now_utc() - time::Duration::seconds(10),
    );
    let (task_id, task_dir) = write_step_error_task(
        &root,
        "priority failure",
        TaskStatus::Failed,
        &[("implement", Some("failure waits"))],
    );
    let task_key = seed_active_task_for_finished_task(&mut app, task_id, task_dir.clone());
    finish_task_ok(&mut app, task_key, task_id, task_dir, TaskStatus::Failed);
    app.recent_tasks.push(waiting);
    app.confirmation = Some(("Confirm first?".to_owned(), ConfirmAction::AbortAllTasks));
    show_dashboard_for_modal(&mut app);

    let text = render_to_text(&mut app, 120, 32);
    assert!(text.contains("Confirm first?"), "{text}");
    assert!(!text.contains("Step failed"), "{text}");

    app.handle_key(
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let text = render_to_text(&mut app, 120, 32);
    assert!(text.contains("Answer first?"), "{text}");
    assert!(!text.contains("Step failed"), "{text}");

    app.handle_key(
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let text = render_to_text(&mut app, 120, 32);
    assert!(text.contains("Step failed"), "{text}");
    assert!(text.contains("failure waits"), "{text}");
}

#[test]
fn visible_step_failure_keeps_input_before_new_confirmation_and_question() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    let root = workspace.root.clone();
    let reason = numbered_plan_lines(80).replace("plan body", "latched failure reason");
    let (failure_task_id, failure_task_dir) = write_step_error_task(
        &root,
        "latched failure",
        TaskStatus::Failed,
        &[("implement", Some(&reason))],
    );
    let failure_task_key =
        seed_active_task_for_finished_task(&mut app, failure_task_id, failure_task_dir.clone());
    finish_task_ok(
        &mut app,
        failure_task_key,
        failure_task_id,
        failure_task_dir,
        TaskStatus::Failed,
    );
    show_dashboard_for_modal(&mut app);
    let text = render_to_text(&mut app, 120, 18);
    assert!(text.contains("Step failed"), "{text}");
    assert!(text.contains("latched failure reason line 001"), "{text}");
    let body = app
        .layout
        .step_failure_body_hit
        .clone()
        .expect("failure body hit");
    assert!(body.max_scroll > 0);

    let (live_task_key, _) = seed_active_task_tab(&mut app, "live question");
    let (answer_tx, _answer_rx) = mpsc::unbounded_channel();
    seed_live_user_question(
        &mut app,
        live_task_key,
        uuid::Uuid::new_v4(),
        answer_tx,
        "Step-failure question should wait?",
        vec![UserQuestionOption {
            label: "Proceed".to_owned(),
            description: String::new(),
            recommended: true,
        }],
    );
    app.confirmation = Some((
        "Step-failure confirmation should wait?".to_owned(),
        ConfirmAction::AbortAllTasks,
    ));

    let text = render_to_text(&mut app, 120, 18);
    assert!(text.contains("Step failed"), "{text}");
    assert!(
        !text.contains("Step-failure confirmation should wait?"),
        "{text}"
    );
    assert!(
        !text.contains("Step-failure question should wait?"),
        "{text}"
    );

    app.handle_key(
        KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let scroll_after_key = app
        .pending_step_failure_dialog()
        .map(|dialog| dialog.body_scroll)
        .unwrap_or(0);
    assert!(scroll_after_key > 0);
    assert!(app.confirmation.is_some());

    app.handle_key(
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.pending_step_failure_dialog().is_none());
    let text = render_to_text(&mut app, 120, 18);
    assert!(
        text.contains("Step-failure confirmation should wait?"),
        "{text}"
    );
    assert!(
        !text.contains("Step-failure question should wait?"),
        "{text}"
    );

    app.handle_key(
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let text = render_to_text(&mut app, 120, 18);
    assert!(
        text.contains("Step-failure question should wait?"),
        "{text}"
    );
}

#[test]
fn step_failure_dialogs_queue_in_finish_order_and_allow_repeated_task_ids() {
    let AppFixture { workspace, mut app } = AppFixture::new();
    let root = workspace.root.clone();
    let (run_a, dir_a) = write_step_error_task(
        &root,
        "failure a",
        TaskStatus::Failed,
        &[("implement", Some("first failure"))],
    );
    let (run_b, dir_b) = write_step_error_task(
        &root,
        "failure b",
        TaskStatus::Failed,
        &[("review", Some("second failure"))],
    );

    let key_a = seed_active_task_for_finished_task(&mut app, run_a, dir_a.clone());
    finish_task_ok(&mut app, key_a, run_a, dir_a.clone(), TaskStatus::Failed);
    let key_b = seed_active_task_for_finished_task(&mut app, run_b, dir_b.clone());
    finish_task_ok(&mut app, key_b, run_b, dir_b, TaskStatus::Failed);
    let key_a_retry = seed_active_task_for_finished_task(&mut app, run_a, dir_a.clone());
    finish_task_ok(&mut app, key_a_retry, run_a, dir_a, TaskStatus::Failed);

    let queued = app
        .step_failure_dialogs
        .iter()
        .map(|dialog| (dialog.task_id, dialog.reason.as_str()))
        .collect::<Vec<_>>();
    assert_eq!(
        queued,
        vec![
            (run_a, "first failure"),
            (run_b, "second failure"),
            (run_a, "first failure")
        ]
    );
}

#[test]
fn long_step_failure_reason_scrolls_with_keys_and_mouse_wheel() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    let root = workspace.root.clone();
    let reason = numbered_plan_lines(80).replace("plan body", "failure reason");
    let (task_id, task_dir) = write_step_error_task(
        &root,
        "long failure",
        TaskStatus::Failed,
        &[("implement", Some(&reason))],
    );
    let task_key = seed_active_task_for_finished_task(&mut app, task_id, task_dir.clone());
    finish_task_ok(&mut app, task_key, task_id, task_dir, TaskStatus::Failed);
    show_dashboard_for_modal(&mut app);

    render_to_text(&mut app, 100, 20);
    let body = app
        .layout
        .step_failure_body_hit
        .clone()
        .expect("failure body hit");
    assert!(body.max_scroll > 0);
    assert!(body.row_count > body.viewport_height as usize);

    app.handle_key(
        KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let scroll_after_key = app
        .pending_step_failure_dialog()
        .map(|dialog| dialog.body_scroll)
        .unwrap_or(0);
    assert!(scroll_after_key > 0);

    app.handle_mouse_event(mouse(
        MouseEventKind::ScrollDown,
        body.content_area.x,
        body.content_area.y,
    ));
    let scroll_after_mouse = app
        .pending_step_failure_dialog()
        .map(|dialog| dialog.body_scroll)
        .unwrap_or(0);
    assert!(scroll_after_mouse > scroll_after_key);
}

#[test]
fn step_failure_dialog_reason_wraps_at_word_boundaries() {
    let AppFixture { workspace, mut app } = AppFixture::new();
    let root = workspace.root.clone();
    let reason = "alpha beta gamma delta epsilon zeta eta theta iota kappa UnbrokenWord tail";
    let (task_id, task_dir) = write_step_error_task(
        &root,
        "word failure",
        TaskStatus::Failed,
        &[("implement", Some(reason))],
    );
    let task_key = seed_active_task_for_finished_task(&mut app, task_id, task_dir.clone());
    finish_task_ok(&mut app, task_key, task_id, task_dir, TaskStatus::Failed);
    show_dashboard_for_modal(&mut app);

    let buffer = render_to_buffer(&mut app, 70, 24);
    let body = app
        .layout
        .step_failure_body_hit
        .as_ref()
        .expect("failure body");

    assert!(text_position(&buffer, "UnbrokenWord").is_some());
    assert!(body.row_count > 1);
    for button in &app.layout.step_failure_button_hits {
        assert!(point_in_rect(
            button.area.x,
            button.area.y,
            body.dialog_area
        ));
    }
}

#[test]
fn completed_ask_run_enqueues_and_renders_markdown_result_dialog() {
    let AppFixture { workspace, mut app } = AppFixture::new();
    let root = workspace.root.clone();
    let answer = "# Result Heading\n\n- markdown bullet\n- second point";
    let (task_id, task_dir) = write_completed_ask_task(&root, "ask", "Explain the diff", answer);
    let task_key = seed_active_task_for_finished_task(&mut app, task_id, task_dir.clone());

    finish_task_ok(&mut app, task_key, task_id, task_dir, TaskStatus::Completed);
    show_dashboard_for_modal(&mut app);
    let text = render_to_text(&mut app, 120, 28);

    assert_eq!(app.completion_result_dialogs.len(), 1);
    assert!(text.contains("Ask"), "{text}");
    assert!(!text.contains("Ask result"), "{text}");
    assert!(!text.contains("Explain the diff"), "{text}");
    assert!(text.contains("Result Heading"), "{text}");
    assert!(text.contains("markdown bullet"), "{text}");
    assert!(text.contains("[ Open Task ]"), "{text}");
    assert!(text.contains("[ Close ]"), "{text}");
}

#[test]
fn audit_codebase_children_finish_quietly_but_summary_shows_findings_dialog() {
    let AppFixture { workspace, mut app } = AppFixture::new();
    let root = workspace.root.clone();

    let (inventory_id, inventory_dir) =
        write_completed_ask_task(&root, "ask", "Inventory", "# Inventory");
    mark_audit_codebase_task_metadata(&inventory_dir, None, "inventory");
    let task_key =
        seed_active_task_for_finished_task(&mut app, inventory_id, inventory_dir.clone());

    finish_task_ok(
        &mut app,
        task_key,
        inventory_id,
        inventory_dir,
        TaskStatus::Completed,
    );

    assert!(app.completion_result_dialogs.is_empty());
    assert!(app.pending_completion_result_dialog().is_none());

    let (audit_id, audit_dir) = write_step_error_task(
        &root,
        "ask",
        TaskStatus::Failed,
        &[("ask", Some("audit child failure"))],
    );
    mark_audit_codebase_task_metadata(&audit_dir, None, "audit");
    let task_key = seed_active_task_for_finished_task(&mut app, audit_id, audit_dir.clone());

    finish_task_ok(&mut app, task_key, audit_id, audit_dir, TaskStatus::Failed);

    assert!(app.step_failure_dialogs.is_empty());
    assert!(app.pending_step_failure_dialog().is_none());

    let (refiner_id, refiner_dir) = write_completed_audit_codebase_prompt_task(
        &root,
        json!({
            "improved_prompt": "Search queue apply state transitions.",
            "rationale": "Queue apply code owns the relevant state transitions."
        }),
    );
    let task_key = seed_active_task_for_finished_task(&mut app, refiner_id, refiner_dir.clone());

    finish_task_ok(
        &mut app,
        task_key,
        refiner_id,
        refiner_dir,
        TaskStatus::Completed,
    );

    assert!(app.completion_result_dialogs.is_empty());
    assert!(app.pending_completion_result_dialog().is_none());

    let (summary_id, summary_dir) = write_completed_audit_codebase_summary_task(
        &root,
        json!({
            "summary": "One actionable issue.",
            "findings": [{
                "title": "Fix queue apply race",
                "severity": "high",
                "confidence": "medium",
                "affected_module": "Queue",
                "category": "reliability",
                "evidence": "Audit task reported a race.",
                "location": "src/queue.rs",
                "impact": "Tasks can apply out of order.",
                "recommendation": "Serialize queue apply state updates.",
                "fix_prompt": "Fix the queue apply race and run cargo test."
            }]
        }),
    );
    let task_key = seed_active_task_for_finished_task(&mut app, summary_id, summary_dir.clone());

    finish_task_ok(
        &mut app,
        task_key,
        summary_id,
        summary_dir,
        TaskStatus::Completed,
    );

    assert!(app.completion_result_dialogs.is_empty());
    assert_eq!(app.audit_findings_dialogs.len(), 1);
    assert_eq!(
        app.audit_findings_dialogs[0].findings[0].finding.title,
        "Fix queue apply race"
    );
    assert!(app.step_failure_dialogs.is_empty());
}

#[test]
fn completion_result_dialog_body_wraps_at_word_boundaries() {
    let AppFixture { workspace, mut app } = AppFixture::new();
    let root = workspace.root.clone();
    let answer = "- alpha beta gamma delta epsilon zeta eta theta iota kappa UnbrokenWord tail";
    let (task_id, task_dir) = write_completed_ask_task(&root, "ask", "Explain the diff", answer);
    let task_key = seed_active_task_for_finished_task(&mut app, task_id, task_dir.clone());

    finish_task_ok(&mut app, task_key, task_id, task_dir, TaskStatus::Completed);
    show_dashboard_for_modal(&mut app);
    let buffer = render_to_buffer(&mut app, 72, 24);
    let body = app
        .layout
        .completion_result_body_hit
        .as_ref()
        .expect("completion body");

    assert!(text_position(&buffer, "UnbrokenWord").is_some());
    assert!(body.row_count > 1);
    for button in &app.layout.completion_result_button_hits {
        assert!(point_in_rect(
            button.area.x,
            button.area.y,
            body.dialog_area
        ));
    }
}

#[test]
fn completion_result_dialog_short_markdown_fits_without_scroll() {
    let AppFixture { workspace, mut app } = AppFixture::new();
    let root = workspace.root.clone();
    let answer = "# Short result\n\n- first bullet\n- second bullet";
    let (task_id, task_dir) = write_completed_ask_task(&root, "ask", "Short result", answer);
    let task_key = seed_active_task_for_finished_task(&mut app, task_id, task_dir.clone());

    finish_task_ok(&mut app, task_key, task_id, task_dir, TaskStatus::Completed);
    show_dashboard_for_modal(&mut app);
    render_to_buffer(&mut app, 100, 16);
    let body = app
        .layout
        .completion_result_body_hit
        .as_ref()
        .expect("completion body");

    assert!(
        body.row_count > 2,
        "rendered rows: {}",
        body.row_count
    );
    assert!(
        body.viewport_height as usize >= body.row_count,
        "viewport: {}, rendered rows: {}",
        body.viewport_height,
        body.row_count
    );
    assert_eq!(body.scroll, 0);
    assert_eq!(body.max_scroll, 0);
    assert!(!app.layout.completion_result_button_hits.is_empty());
    let bottom_border_y = body
        .dialog_area
        .y
        .saturating_add(body.dialog_area.height)
        .saturating_sub(1);
    for button in &app.layout.completion_result_button_hits {
        assert!(point_in_rect(
            button.area.x,
            button.area.y,
            body.dialog_area
        ));
        assert_eq!(
            button.area.y,
            body.content_area
                .y
                .saturating_add(body.content_area.height)
                .saturating_add(1)
        );
        assert_eq!(bottom_border_y, button.area.y.saturating_add(2));
    }
}

#[test]
fn completed_stale_research_run_does_not_open_markdown_result_dialog() {
    let AppFixture { workspace, mut app } = AppFixture::new();
    let root = workspace.root.clone();
    let (task_id, task_dir) = write_completed_markdown_result_task(
        &root,
        "research",
        "research",
        "Map the issue",
        "# Research\n\nHistorical result.\n",
    );
    let task_key = seed_active_task_for_finished_task(&mut app, task_id, task_dir.clone());

    finish_task_ok(&mut app, task_key, task_id, task_dir, TaskStatus::Completed);

    assert!(app.completion_result_dialogs.is_empty());
    assert!(app.pending_completion_result_dialog().is_none());
}

#[test]
fn completed_triage_run_renders_classification_dialog_instead_of_raw_json() {
    let AppFixture { workspace, mut app } = AppFixture::new();
    let root = workspace.root.clone();
    let duplicate_id = uuid::Uuid::parse_str("bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb").unwrap();
    let classification = TriageClassificationResult {
        priority: TriagePriority::P1,
        summary: "Queue apply can fail after target drift.".to_owned(),
        reasons: TriageReasons {
            priority: "User-visible workflow failure.".to_owned(),
            labels: "Bug and tests both apply.".to_owned(),
            workflow: "The fix needs implementation and review.".to_owned(),
            dependencies: "No exact dependency candidate was supplied.".to_owned(),
            duplicates: "One exact task candidate was supplied.".to_owned(),
        },
        labels: vec!["bug".to_owned(), "tests".to_owned()],
        workflow_proposal: Some(TriageWorkflowProposal {
            workflow_id: "plan_implement_review".to_owned(),
            reason: "Requires a code change.".to_owned(),
        }),
        dependency_proposals: Vec::<TriageDependencyProposal>::new(),
        duplicate_proposals: vec![TriageDuplicateProposal {
            target: TriageDuplicateTarget {
                kind: TriageDuplicateTargetKind::Task,
                id: duplicate_id,
            },
            title: "Existing queue apply run".to_owned(),
            reason: "Same failure mode.".to_owned(),
        }],
    };
    let (task_id, task_dir) = write_completed_triage_task(&root, classification);
    let task_key = seed_active_task_for_finished_task(&mut app, task_id, task_dir.clone());

    finish_task_ok(&mut app, task_key, task_id, task_dir, TaskStatus::Completed);
    show_dashboard_for_modal(&mut app);
    let text = render_to_text(&mut app, 130, 32);

    assert_eq!(app.completion_result_dialogs.len(), 1);
    assert!(text.contains("Triage"), "{text}");
    assert!(text.contains("Priority:"), "{text}");
    assert!(text.contains("p1"), "{text}");
    assert!(text.contains("Labels:"), "{text}");
    assert!(text.contains("#bug"), "{text}");
    assert!(text.contains("#tests"), "{text}");
    assert!(
        text.contains("Queue apply can fail after target drift."),
        "{text}"
    );
    assert!(text.contains("plan_implement_review"), "{text}");
    assert!(text.contains("Dependencies: none"), "{text}");
    assert!(text.contains("Existing queue apply run"), "{text}");
    assert!(!text.contains(r#""priority""#), "{text}");
    assert!(!text.contains(r#""workflow_proposal""#), "{text}");
}

#[test]
fn completion_result_dialog_escape_and_close_click_dismiss_it() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    let root = workspace.root.clone();
    let (task_id, task_dir) = write_completed_ask_task(&root, "ask", "Esc question", "# Answer");
    let task_key = seed_active_task_for_finished_task(&mut app, task_id, task_dir.clone());
    finish_task_ok(&mut app, task_key, task_id, task_dir, TaskStatus::Completed);
    show_dashboard_for_modal(&mut app);

    render_to_text(&mut app, 100, 24);
    app.handle_key(
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.pending_completion_result_dialog().is_none());

    let (task_id, task_dir) =
        write_completed_ask_task(&root, "ask", "Close click question", "# Answer");
    let task_key = seed_active_task_for_finished_task(&mut app, task_id, task_dir.clone());
    finish_task_ok(&mut app, task_key, task_id, task_dir, TaskStatus::Completed);
    show_dashboard_for_modal(&mut app);
    render_to_text(&mut app, 100, 24);
    let close = completion_result_button_hit(&app, CompletionResultDialogButton::Close);

    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        close.area.x,
        close.area.y,
    ));

    assert!(app.pending_completion_result_dialog().is_none());
}

#[test]
fn completion_result_dialog_enter_opens_ask_output() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    let root = workspace.root.clone();
    let (task_id, task_dir) =
        write_completed_ask_task(&root, "ask", "Open result question", "# Result");
    let task_key = seed_active_task_for_finished_task(&mut app, task_id, task_dir.clone());
    finish_task_ok(&mut app, task_key, task_id, task_dir, TaskStatus::Completed);
    show_dashboard_for_modal(&mut app);

    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert!(app.pending_completion_result_dialog().is_none());
    let tab_id = app.active_tab_id().expect("active task output tab");
    let state = app
        .task_output_state_for_tab(tab_id)
        .expect("task output state");
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Task(tab)) if tab.task_id == task_id && tab.mode == TaskTabMode::Output
    ));
    assert!(state.expanded_steps.contains("ask"));
    assert!(matches!(
        state.entries.get(state.selected_output),
        Some(TaskOutputEntry::File { step_id, path, .. })
            if step_id == "ask" && path.ends_with("ask.md")
    ));
}

#[test]
fn completion_result_dialog_button_focus_right_enter_closes_default_enter_opens_output() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    let root = workspace.root.clone();
    let (open_task_id, open_task_dir) =
        write_completed_ask_task(&root, "ask", "Open focused result", "# Result");
    let task_key =
        seed_active_task_for_finished_task(&mut app, open_task_id, open_task_dir.clone());
    finish_task_ok(
        &mut app,
        task_key,
        open_task_id,
        open_task_dir,
        TaskStatus::Completed,
    );
    show_dashboard_for_modal(&mut app);

    let buffer = render_to_buffer(&mut app, 100, 24);
    assert_button_focused(
        &buffer,
        &app,
        completion_result_button_hit(&app, CompletionResultDialogButton::OpenRun).area,
    );
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Task(tab)) if tab.task_id == open_task_id && tab.mode == TaskTabMode::Output
    ));

    let (close_task_id, _) =
        write_completed_ask_task(&root, "ask", "Close focused result", "# Result");
    app.refresh_tasks();
    app.enqueue_completion_result_dialog_for_task(close_task_id);
    show_dashboard_for_modal(&mut app);
    render_to_buffer(&mut app, 100, 24);
    app.handle_key(
        KeyEvent::new(KeyCode::Right, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let buffer = render_to_buffer(&mut app, 100, 24);
    assert_button_focused(
        &buffer,
        &app,
        completion_result_button_hit(&app, CompletionResultDialogButton::Close).area,
    );
    assert_eq!(
        app.focused_completion_result_dialog_button(),
        CompletionResultDialogButton::Close
    );

    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert!(app.pending_completion_result_dialog().is_none());
    assert!(!matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Task(tab)) if tab.task_id == close_task_id
    ));
}

#[test]
fn completion_result_dialog_scrolls_and_open_task_click_opens_output() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    let root = workspace.root.clone();
    let answer = numbered_plan_lines(80).replace("plan body", "ask answer");
    let (task_id, task_dir) = write_completed_ask_task(&root, "ask", "Long answer", &answer);
    let task_key = seed_active_task_for_finished_task(&mut app, task_id, task_dir.clone());
    finish_task_ok(&mut app, task_key, task_id, task_dir, TaskStatus::Completed);
    show_dashboard_for_modal(&mut app);

    let text = render_to_text(&mut app, 100, 18);
    let body = app
        .layout
        .completion_result_body_hit
        .clone()
        .expect("completion body hit");
    assert!(body.max_scroll > 0);
    assert!(body.row_count > body.viewport_height as usize);
    assert!(
        text.contains(&format!(
            "Ask 1-{}/{}",
            body.viewport_height, body.row_count
        )),
        "{text}"
    );

    app.handle_key(
        KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let scroll_after_key = app
        .pending_completion_result_dialog()
        .map(|dialog| dialog.body_scroll)
        .unwrap_or(0);
    assert!(scroll_after_key > 0);

    app.handle_mouse_event(mouse(
        MouseEventKind::ScrollDown,
        body.content_area.x,
        body.content_area.y,
    ));
    let scroll_after_mouse = app
        .pending_completion_result_dialog()
        .map(|dialog| dialog.body_scroll)
        .unwrap_or(0);
    assert!(scroll_after_mouse > scroll_after_key);

    render_to_text(&mut app, 100, 18);
    let open = completion_result_button_hit(&app, CompletionResultDialogButton::OpenRun);
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        open.area.x,
        open.area.y,
    ));

    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Task(tab)) if tab.task_id == task_id && tab.mode == TaskTabMode::Output
    ));
}

#[test]
fn non_ask_completed_tasks_do_not_show_completion_result_dialog() {
    let AppFixture { workspace, mut app } = AppFixture::new();
    let root = workspace.root.clone();
    let (task_id, task_dir) =
        write_completed_ask_task(&root, "plan_implement_review", "No dialog", "# Answer");
    let task_key = seed_active_task_for_finished_task(&mut app, task_id, task_dir.clone());

    finish_task_ok(&mut app, task_key, task_id, task_dir, TaskStatus::Completed);
    let text = render_to_text(&mut app, 100, 24);

    assert!(app.pending_completion_result_dialog().is_none());
    assert!(!text.contains("Ask result"), "{text}");
}

#[test]
fn dashboard_task_actions_still_prompt_for_cleanup_and_abort() {
    let (_temp, root) = temp_root();
    let mut metadata = TaskMetadata::new("test", root.clone(), None, TaskKind::Workflow, 1);
    metadata.status = TaskStatus::Stopped;
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    let task_id = metadata.id;
    let mut app = test_app(root);
    app.recent_tasks = vec![RecentTask {
        metadata,
        task_dir: store.root().to_path_buf(),
    }];
    app.selected_task_card = Some(TaskCardSelection::Recent(task_id));

    app.confirm_cleanup_selected_run();
    assert!(matches!(
        app.confirmation.as_ref().map(|(_, action)| action),
        Some(ConfirmAction::CleanupSelected { task_id: id }) if *id == task_id
    ));

    app.confirmation = None;
    let (task_key, _) = seed_active_task_tab(&mut app, "test");
    app.active_tasks.get_mut(&task_key).unwrap().task_id = Some(task_id);
    app.selected_task_card = Some(TaskCardSelection::Active(task_key));
    app.confirm_abort_selected_task();
    assert!(matches!(
        app.confirmation.as_ref().map(|(_, action)| action),
        Some(ConfirmAction::AbortTask { task_key: key, .. }) if *key == task_key
    ));
}

#[test]
fn codex_session_uses_semantic_transcript_renderer_and_fold_state() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    let mut tab = codex_session_stub("Codex session");
    tab.semantic_transcript
        .push(codex_session_prompt_marker_event(1, "submitted prompt").unwrap());
    tab.semantic_transcript
        .push(TranscriptEvent::agent("answer"));
    tab.semantic_transcript
        .push(crate::codex_semantic::codex_context_compaction_transcript_event());
    tab.semantic_transcript.push(TranscriptEvent::tool_output(
        Some("process/outputDelta".to_owned()),
        Some("process".to_owned()),
        "process body\n",
    ));
    let tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(tab)));
    app.activate_tab_by_id(tab_id);

    let text = render_to_text(&mut app, 100, 18);
    assert!(text.contains("> submitted prompt"));
    assert!(text.contains("answer"));
    assert!(text.find("> submitted prompt").unwrap() < text.find("answer").unwrap());
    assert!(text.contains("Context compacted"));
    assert!(!text.contains("+ context_compaction output"));
    assert!(text.contains("+ process output"));
    assert!(!text.contains("process body"));

    assert!(app.toggle_first_visible_codex_session_fold(tab_id));
    assert!(
        app.transcript_fold_states
            .get(&tab_id)
            .is_some_and(|state| state.is_expanded(3))
    );
    let text = render_to_text(&mut app, 100, 18);
    assert!(text.contains("- process output"));
}

#[test]
fn codex_session_semantic_transcript_bounds_long_streams_with_marker() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    let tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(codex_session_stub(
        "Codex session",
    ))));

    for index in 0..(SEMANTIC_TRANSCRIPT_EVENT_LIMIT + 5) {
        app.handle_codex_session_event(
            tab_id,
            CodexSessionEvent::SemanticTranscript {
                event: TranscriptEvent::tool_output(
                    Some(format!("codex-method-{index}")),
                    Some(format!("codex-name-{index}")),
                    format!("codex semantic event {index}"),
                ),
            },
        );
    }

    let session = codex_session_tab_ref(&app, tab_id);
    assert!(session.semantic_transcript.len() <= SEMANTIC_TRANSCRIPT_EVENT_LIMIT + 1);
    assert!(semantic_overflow_marker_body(&session.semantic_transcript[0]).is_some());
    assert!(
        session
            .semantic_transcript
            .iter()
            .any(|event| event.body().contains("codex semantic event 10004"))
    );
    assert!(
        !session
            .semantic_transcript
            .iter()
            .any(|event| event.body() == "codex semantic event 0")
    );

    let render = render_semantic_transcript(
        &session.semantic_transcript,
        &TranscriptFoldState::default(),
        app.palette,
    );
    assert!(semantic_text(&render.text).contains("Forgra omitted older live transcript events"));
}

#[test]
fn codex_session_raw_transcript_bounds_long_streams_with_marker() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    let tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(codex_session_stub(
        "Codex session",
    ))));
    let chunk = format!(
        "old codex output\n{}tail codex output\n",
        "x".repeat(VISIBLE_OUTPUT_CAP_BYTES + 4096)
    );

    app.handle_codex_session_event(tab_id, CodexSessionEvent::Output { chunk });

    let session = codex_session_tab_ref(&app, tab_id);
    let transcript = session.transcript.join("\n");
    let transcript_bytes = session
        .transcript
        .iter()
        .map(String::len)
        .sum::<usize>()
        .saturating_add(session.transcript.len().saturating_sub(1));
    assert!(transcript_bytes <= VISIBLE_OUTPUT_CAP_BYTES + 2048);
    assert!(transcript.contains("Forgra omitted older live output"));
    assert!(transcript.contains("tail codex output"));
    assert!(!transcript.contains("old codex output"));
}

#[test]
fn codex_session_running_tab_renders_transcript_tail_by_default() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    clear_startup_tab(&mut app);
    app.side_panel_visible = false;
    let tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(codex_session_stub(
        "Codex session",
    ))));
    append_codex_session_lines(&mut app, tab_id, 1, 36);

    let text = render_to_text(&mut app, 100, 16);

    assert!(text.contains("codex transcript line 36"));
    assert!(!text.contains("codex transcript line 01"));
    assert!(codex_session_tab_ref(&app, tab_id).follow_tail);
}

#[test]
fn codex_session_follow_tail_uses_wrapped_visual_rows() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    clear_startup_tab(&mut app);
    app.side_panel_visible = false;
    let tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(codex_session_stub(
        "Codex session",
    ))));
    let repeated = "wrapped segment ".repeat(30);
    let chunk = (1..=4)
        .map(|line| format!("wrapped line {line:02} {repeated}tail-marker-{line:02}"))
        .collect::<Vec<_>>()
        .join("\n");
    app.handle_codex_session_event(tab_id, CodexSessionEvent::Output { chunk });

    let text = render_to_text(&mut app, 48, 16);

    assert!(codex_session_tab_ref(&app, tab_id).scroll > 0);
    assert!(text.contains("tail-marker-04"), "{text}");
    assert!(!text.contains("wrapped line 01"), "{text}");
    assert!(codex_session_tab_ref(&app, tab_id).follow_tail);
}

#[test]
fn codex_session_follow_tail_keeps_new_output_visible() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    clear_startup_tab(&mut app);
    app.side_panel_visible = false;
    let tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(codex_session_stub(
        "Codex session",
    ))));
    append_codex_session_lines(&mut app, tab_id, 1, 24);
    let text = render_to_text(&mut app, 100, 16);
    assert!(text.contains("codex transcript line 24"));

    append_codex_session_lines(&mut app, tab_id, 25, 32);
    let text = render_to_text(&mut app, 100, 16);

    assert!(text.contains("codex transcript line 32"));
    assert!(!text.contains("codex transcript line 01"));
    assert!(codex_session_tab_ref(&app, tab_id).follow_tail);
}

#[test]
fn codex_session_manual_scroll_pauses_follow_tail_across_output() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    clear_startup_tab(&mut app);
    app.side_panel_visible = false;
    let tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(codex_session_stub(
        "Codex session",
    ))));
    append_codex_session_lines(&mut app, tab_id, 1, 40);
    render_to_text(&mut app, 100, 16);
    let tail_scroll = codex_session_tab_ref(&app, tab_id).scroll;
    assert!(tail_scroll > 0);

    app.scroll_codex_session_by_id(tab_id, -6);
    let paused_scroll = codex_session_tab_ref(&app, tab_id).scroll;
    assert!(paused_scroll < tail_scroll);
    assert!(!codex_session_tab_ref(&app, tab_id).follow_tail);
    append_codex_session_lines(&mut app, tab_id, 41, 48);
    let text = render_to_text(&mut app, 100, 16);

    assert_eq!(codex_session_tab_ref(&app, tab_id).scroll, paused_scroll);
    assert!(!codex_session_tab_ref(&app, tab_id).follow_tail);
    assert!(!text.contains("codex transcript line 48"));
}

#[test]
fn codex_session_scrolling_back_to_end_resumes_follow_tail() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    clear_startup_tab(&mut app);
    app.side_panel_visible = false;
    let tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(codex_session_stub(
        "Codex session",
    ))));
    append_codex_session_lines(&mut app, tab_id, 1, 40);
    render_to_text(&mut app, 100, 16);
    app.scroll_codex_session_by_id(tab_id, -6);
    append_codex_session_lines(&mut app, tab_id, 41, 48);
    render_to_text(&mut app, 100, 16);
    assert!(!codex_session_tab_ref(&app, tab_id).follow_tail);

    app.scroll_codex_session_by_id(tab_id, 1_000);
    let text = render_to_text(&mut app, 100, 16);

    assert!(text.contains("codex transcript line 48"));
    assert!(codex_session_tab_ref(&app, tab_id).follow_tail);
}

#[test]
fn codex_session_pending_question_stays_visible_while_transcript_follows_tail() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    clear_startup_tab(&mut app);
    app.side_panel_visible = false;
    let mut tab = codex_session_stub("Codex session");
    tab.pending_question = Some(codex_session_pending_question_stub());
    let tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(tab)));
    append_codex_session_lines(&mut app, tab_id, 1, 36);

    let text = render_to_text(&mut app, 100, 24);

    assert!(text.contains("Continue?"));
    assert!(app.layout.user_question_option_hits.len() == 1);
    assert!(matches!(
        app.pending_user_question_dialog().map(|dialog| dialog.key),
        Some(key) if key.codex_session_identity() == Some((tab_id, 1))
    ));
    assert!(text.contains("codex transcript line 36"));
    assert!(!text.contains("codex transcript line 01"));
    assert!(!text.contains("answer:"));
    assert!(codex_session_tab_ref(&app, tab_id).follow_tail);
}

#[test]
fn codex_session_pending_question_renders_submitted_prompt_first() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    clear_startup_tab(&mut app);
    app.side_panel_visible = false;
    let mut tab = codex_session_stub("Codex session");
    tab.semantic_transcript
        .push(codex_session_prompt_marker_event(1, "pending prompt").unwrap());
    tab.pending_question = Some(codex_session_pending_question_stub());
    let tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(tab)));

    let text = render_to_text(&mut app, 100, 18);

    assert!(text.contains("> pending prompt"), "{text}");
    assert!(text.contains("Continue?"), "{text}");
    assert!(app.layout.user_question_option_hits.len() == 1);
    assert!(!text.contains("answer:"), "{text}");
    assert!(codex_session_tab_ref(&app, tab_id).follow_tail);
}

#[test]
fn task_detail_shows_latest_harness_invocation_summary_and_audit_artifact() {
    let (_temp, root) = temp_root();
    let now = OffsetDateTime::now_utc();
    let audit = HarnessInvocationAudit {
        step_id: "plan".to_owned(),
        invocation_index: 1,
        attempt: 1,
        harness: HarnessKind::Codex,
        role: Some(HarnessRole::WorkflowPlan),
        mode: StepMode::ReadOnly,
        cwd: root.clone(),
        requested_model: Some("gpt-5.5".to_owned()),
        requested_effort: Some("xhigh".to_owned()),
        requested_sandbox: Some("read-only".to_owned()),
        requested_approval: Some("ask_user".to_owned()),
        image_attachments: Vec::new(),
        started_at: now,
        completed_at: Some(now),
        status: HarnessInvocationStatus::Completed,
        error: None,
        actual: Some(HarnessInvocationActual {
            thread_id: Some("thread-1".to_owned()),
            turn_id: Some("turn-1".to_owned()),
            model: Some("gpt-5.5".to_owned()),
            effort: Some("xhigh".to_owned()),
            provider: Some("openai".to_owned()),
            ..HarnessInvocationActual::default()
        }),
        usage: StepUsageMetrics {
            tool_calls: 3,
            context_window_compactions: 1,
            tokens_read: 100,
            tokens_written: 25,
            tokens_cached: 10,
        },
        idle_recoveries: 0,
        idle_recovery_notes: Vec::new(),
    };
    let mut metadata = TaskMetadata::new("test", root.clone(), None, TaskKind::Workflow, 1);
    mark_legacy_task_metadata(&mut metadata);
    metadata.status = TaskStatus::Completed;
    metadata.steps = vec![StepTaskMetadata {
        id: "plan".to_owned(),
        harness: Some(HarnessKind::Codex),
        mode: StepMode::ReadOnly,
        status: StepStatus::Completed,
        pending_question: None,
        attempts: 1,
        worktree: None,
        artifact: None,
        patch: None,
        auxiliary_artifacts: vec![StepAuxiliaryArtifact {
            label: "harness-invocations.json".to_owned(),
            path: "artifacts/plan-harness-invocations.json".to_owned(),
            kind: StepAuxiliaryArtifactKind::HarnessInvocation,
        }],
        warnings: Vec::new(),
        latest_harness_invocation: Some(StepHarnessInvocationSummary::from(&audit)),
        usage: audit.usage,
        retry_state: Default::default(),
        error: None,
        accumulated_elapsed_ms: 0,
        started_at: Some(now),
        completed_at: Some(now),
    }];
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    store.write_harness_invocations("plan", &[audit]).unwrap();
    let run = RecentTask {
        metadata,
        task_dir: store.root().to_path_buf(),
    };

    let detail = selected_step_artifact_text_for(&run, 0);
    assert!(detail.contains("model gpt-5.5"));
    assert!(detail.contains("effort xhigh"));
    assert!(detail.contains("thread: thread-1"));
    assert!(detail.contains("turn: turn-1"));
    assert!(detail.contains("usage: tools 3, compactions 1, tokens r/w/c 100/25/10"));

    let task_id = run.metadata.id;
    let mut app = test_app(root);
    app.recent_tasks = vec![run];
    app.open_task_tab(task_id);
    let text = render_to_text(&mut app, 120, 18);
    assert!(text.contains("harness-invocations.json"));
}

#[test]
fn live_user_question_answer_sends_to_active_task_channel_without_resume() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    let (task_key, _) = seed_active_task_tab(&mut app, "test");
    let task_id = uuid::Uuid::new_v4();
    let (answer_tx, mut answer_rx) = mpsc::unbounded_channel();
    seed_live_user_question(
        &mut app,
        task_key,
        task_id,
        answer_tx,
        "Install update?",
        vec![
            UserQuestionOption {
                label: "Update now".to_owned(),
                description: String::new(),
                recommended: true,
            },
            UserQuestionOption {
                label: "Skip".to_owned(),
                description: String::new(),
                recommended: false,
            },
        ],
    );

    assert!(app.pending_user_question_dialog().is_some());
    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Char('2'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    let answer = answer_rx.try_recv().unwrap();
    assert_eq!(answer.selected_index, 1);
    assert_eq!(answer.answer["answer"], "Skip");
    assert_eq!(answer.notes, None);
    assert!(app.active_tasks.contains_key(&task_key));
    assert!(
        app.active_tasks
            .get(&task_key)
            .unwrap()
            .pending_live_question
            .is_none()
    );
}

#[test]
fn persisted_user_question_notes_are_saved_and_resume_is_queued_synchronously() {
    let (_temp, root) = temp_root();
    let run = waiting_question_task_with_id(
        &root,
        None,
        "persisted question",
        "ask",
        "Choose an option.",
        UserQuestionPresentation::Question,
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    let store = ArtifactStore::find_from(&root, run.metadata.id).unwrap();
    let step =
        Step::ask_user::<serde_json::Value>("ask", "Choose an option.", Vec::new()).unwrap();
    let graph = WorkflowGraph::builder()
        .steps([step])
        .final_step("ask")
        .build()
        .unwrap();
    let mut metadata = store.read_metadata().unwrap();
    metadata.graph = Some(graph);
    store.replace_metadata(&metadata).unwrap();
    store
        .write_question(
            "ask",
            &json!({
                "task_id": metadata.id,
                "step_id": "ask",
                "question": "Choose an option.",
                "presentation": UserQuestionPresentation::Question,
                "options": [
                    {"label": "Proceed", "description": "", "recommended": true},
                    {"label": "None of the above", "description": "", "recommended": false}
                ],
                "output_schema": {"type": "object"}
            }),
        )
        .unwrap();

    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    app.max_active_tasks = 0;
    app.selected_task_card = Some(TaskCardSelection::Recent(metadata.id));

    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Char('2'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    for ch in "custom guidance".chars() {
        app.handle_user_question_key(
            KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
    }
    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    let metadata = store.read_metadata().unwrap();
    let artifact = metadata
        .step("ask")
        .and_then(|step| step.artifact.as_deref())
        .expect("completed answer artifact");
    let answer: serde_json::Value = read_json(store.root().join(artifact)).unwrap();
    assert_eq!(answer["answer"], "None of the above");
    assert_eq!(answer["notes"], "custom guidance");
    assert!(app.pending_user_question_dialog().is_none());
    assert!(
        app.active_tasks
            .values()
            .any(|active| active.task_id == Some(metadata.id))
    );
}

#[test]
fn pending_user_question_with_composer_draft_shows_notice_and_keeps_input_in_composer() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();

    app.handle_key(
        KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.composer.prompt, "a");

    let (task_key, _) = seed_active_task_tab(&mut app, "test");
    let task_id = uuid::Uuid::new_v4();
    let (answer_tx, answer_rx) = mpsc::unbounded_channel();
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
    app.focus_pane = FocusPane::Composer;

    app.handle_key(
        KeyEvent::new(KeyCode::Char('b'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.composer.prompt, "ab");
    assert!(answer_rx.is_empty());
    let text = render_to_text(&mut app, 100, 30);
    assert!(text.contains("[!] Question waiting"), "{text}");
    assert!(app.layout.composer_dialog_notice_hit.is_some());
    assert!(app.layout.approval_button_hits.is_empty());
    assert!(app.layout.user_question_option_hits.is_empty());

    app.handle_key(
        KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.composer.prompt, "ab");
    assert!(app.modal_dialog_reveal_override);
    let text = render_to_text(&mut app, 100, 30);
    assert!(text.contains("Choose."), "{text}");
    assert!(!text.contains("[!] Question waiting"), "{text}");
    assert!(!app.layout.user_question_option_hits.is_empty());
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Core(MainView::Dashboard))
    ));
}

#[test]
fn modal_notice_click_activates_dashboard_preserves_composer_and_reveals_confirmation() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    app.open_core_tab(MainView::Settings);
    app.composer.prompt = "keep this draft".to_owned();
    app.composer.cursor = app.composer.prompt.len();
    app.composer.caret_epoch = Instant::now() + Duration::from_secs(60);
    app.confirmation = Some(("Apply this?".to_owned(), ConfirmAction::AbortAllTasks));

    let text = render_to_text(&mut app, 90, 24);
    assert!(text.contains("[!] Confirmation waiting"), "{text}");
    assert!(!text.contains("[ Confirm ]"), "{text}");
    assert!(app.layout.confirmation_button_hits.is_empty());
    let hit = app
        .layout
        .composer_dialog_notice_hit
        .expect("composer dialog notice hit");

    app.handle_mouse_event(mouse(MouseEventKind::Down(MouseButton::Left), hit.x, hit.y));

    assert_eq!(app.composer.prompt, "keep this draft");
    assert!(app.modal_dialog_reveal_override);
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Core(MainView::Dashboard))
    ));
    let text = render_to_text(&mut app, 90, 24);
    assert!(text.contains("[ Confirm ]"), "{text}");
    assert!(!text.contains("[!] Confirmation waiting"), "{text}");
    assert!(!app.layout.confirmation_button_hits.is_empty());
}

#[test]
fn gated_modal_keeps_non_modal_overlays_visible() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    app.open_core_tab(MainView::Settings);
    app.composer.prompt = "draft".to_owned();
    app.composer.caret_epoch = Instant::now() + Duration::from_secs(60);
    app.confirmation = Some(("Apply this?".to_owned(), ConfirmAction::AbortAllTasks));
    app.command_palette = Some(CommandPalette {
        query: "settings".to_owned(),
        selected: 0,
    });

    let text = render_to_text(&mut app, 100, 28);

    assert!(text.contains("[!] Confirmation waiting"), "{text}");
    assert!(text.contains("Settings"), "{text}");
    assert!(!text.contains("[ Confirm ]"), "{text}");
    assert!(app.layout.confirmation_button_hits.is_empty());
    assert!(app.layout.composer_dialog_notice_hit.is_some());
    popover_hit(&app, |kind| {
        matches!(kind, PopoverHitKind::CommandPaletteEntry(0))
    });
}

#[test]
fn modal_reveal_override_persists_until_dialog_backlog_is_empty() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    let root = workspace.root.clone();
    app.open_core_tab(MainView::Settings);
    app.composer.prompt = "draft survives".to_owned();
    app.composer.cursor = app.composer.prompt.len();
    app.confirmation = Some(("Apply this?".to_owned(), ConfirmAction::AbortAllTasks));
    let (task_id, _) = write_step_error_task(
        &root,
        "queued failure",
        TaskStatus::Failed,
        &[("implement", Some("queued failure"))],
    );
    app.refresh_tasks();
    app.enqueue_step_failure_dialog_for_task(task_id);

    app.handle_key(
        KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.modal_dialog_reveal_override);
    let text = render_to_text(&mut app, 120, 30);
    assert!(text.contains("Apply this?"), "{text}");

    app.handle_key(
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.confirmation.is_none());
    assert!(app.modal_dialog_reveal_override);
    let text = render_to_text(&mut app, 120, 30);
    assert!(text.contains("Step failed"), "{text}");
    assert!(text.contains("queued failure"), "{text}");
    assert_eq!(app.composer.prompt, "draft survives");

    app.handle_key(
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.pending_step_failure_dialog().is_none());
    assert!(!app.modal_dialog_reveal_override);
}

#[test]
fn user_question_escape_dismissal_restores_composer_focus_with_draft() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    let (task_key, _) = seed_active_task_tab(&mut app, "question");
    let task_id = uuid::Uuid::new_v4();
    let (answer_tx, answer_rx) = mpsc::unbounded_channel();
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
    app.reveal_pending_modal_dialogs();
    let stale_caret = seed_modal_dismissal_composer_draft(&mut app, "resume this draft");

    render_to_text(&mut app, 100, 30);
    app.handle_key(
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert!(answer_rx.is_empty());
    assert!(app.pending_user_question_dialog().is_none());
    assert_composer_focus_restored_after_modal_dismissal(&app, "resume this draft", stale_caret);
}

#[test]
fn modal_dismissal_waits_for_backlog_to_empty_before_refocusing_composer() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    let root = workspace.root.clone();
    app.confirmation = Some(("Confirm first?".to_owned(), ConfirmAction::AbortAllTasks));
    let (task_id, _) = write_step_error_task(
        &root,
        "queued failure",
        TaskStatus::Failed,
        &[("implement", Some("queued failure"))],
    );
    app.refresh_tasks();
    app.enqueue_step_failure_dialog_for_task(task_id);
    app.reveal_pending_modal_dialogs();
    let stale_caret = seed_modal_dismissal_composer_draft(&mut app, "keep going");

    render_to_text(&mut app, 120, 30);
    app.handle_key(
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert!(app.confirmation.is_none());
    assert!(app.pending_step_failure_dialog().is_some());
    assert_composer_focus_unchanged_after_modal_action(&app, "keep going", stale_caret);

    app.handle_key(
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert!(app.pending_step_failure_dialog().is_none());
    assert_composer_focus_restored_after_modal_dismissal(&app, "keep going", stale_caret);
}

#[test]
fn confirmation_cancel_buttons_restore_composer_focus_with_draft() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();

    app.confirmation = Some(("Keyboard cancel?".to_owned(), ConfirmAction::AbortAllTasks));
    app.reveal_pending_modal_dialogs();
    let stale_caret = seed_modal_dismissal_composer_draft(&mut app, "keyboard draft");
    render_to_text(&mut app, 100, 24);
    app.handle_key(
        KeyEvent::new(KeyCode::Right, KeyModifiers::NONE),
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

    assert!(app.confirmation.is_none());
    assert_composer_focus_restored_after_modal_dismissal(&app, "keyboard draft", stale_caret);

    app.confirmation = Some(("Mouse cancel?".to_owned(), ConfirmAction::AbortAllTasks));
    app.reveal_pending_modal_dialogs();
    let stale_caret = seed_modal_dismissal_composer_draft(&mut app, "mouse draft");
    render_to_text(&mut app, 100, 24);
    let cancel = confirmation_button_hit(&app, ConfirmationButton::Cancel);

    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            cancel.area.x,
            cancel.area.y,
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert!(app.confirmation.is_none());
    assert_composer_focus_restored_after_modal_dismissal(&app, "mouse draft", stale_caret);
}

#[test]
fn completion_result_close_click_restores_composer_focus_with_draft() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    let root = workspace.root.clone();
    let (task_id, _) = write_completed_ask_task(&root, "ask", "Close result", "# Answer");
    app.refresh_tasks();
    app.enqueue_completion_result_dialog_for_task(task_id);
    app.reveal_pending_modal_dialogs();
    let stale_caret = seed_modal_dismissal_composer_draft(&mut app, "close result draft");

    render_to_text(&mut app, 100, 24);
    let close = completion_result_button_hit(&app, CompletionResultDialogButton::Close);
    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            close.area.x,
            close.area.y,
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert!(app.pending_completion_result_dialog().is_none());
    assert_composer_focus_restored_after_modal_dismissal(&app, "close result draft", stale_caret);
}

#[test]
fn modal_action_paths_do_not_force_composer_focus_with_draft() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    let root = workspace.root.clone();

    let confirm_task_id = uuid::Uuid::new_v4();
    app.confirmation = Some((
        "Confirm action?".to_owned(),
        ConfirmAction::ApplyFinal {
            task_id: confirm_task_id,
        },
    ));
    app.reveal_pending_modal_dialogs();
    let stale_caret = seed_modal_dismissal_composer_draft(&mut app, "confirm draft");
    render_to_text(&mut app, 100, 24);
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert!(app.confirmation.is_none());
    assert_composer_focus_unchanged_after_modal_action(&app, "confirm draft", stale_caret);

    let (task_id, _) = write_completed_ask_task(&root, "ask", "Open result", "# Answer");
    app.refresh_tasks();
    app.enqueue_completion_result_dialog_for_task(task_id);
    app.reveal_pending_modal_dialogs();
    let stale_caret = seed_modal_dismissal_composer_draft(&mut app, "open run draft");
    render_to_text(&mut app, 100, 24);
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert!(app.pending_completion_result_dialog().is_none());
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Task(tab)) if tab.task_id == task_id && tab.mode == TaskTabMode::Output
    ));
    assert_composer_focus_unchanged_after_modal_action(&app, "open run draft", stale_caret);
}

#[test]
fn modal_notice_labels_cover_representative_modal_types() {
    let AppFixture { workspace, mut app } = AppFixture::new();
    let root = workspace.root.clone();
    app.open_core_tab(MainView::Settings);
    app.composer.prompt = "draft".to_owned();

    app.confirmation = Some(("Confirm?".to_owned(), ConfirmAction::AbortAllTasks));
    assert_eq!(
        app.modal_dialog_notice().map(|notice| notice.label()),
        Some("Confirmation waiting".to_owned())
    );
    app.confirmation = None;

    let (task_key, _) = seed_active_task_tab(&mut app, "question");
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
    assert_eq!(
        app.modal_dialog_notice().map(|notice| notice.label()),
        Some("Question waiting".to_owned())
    );
    app.active_tasks
        .get_mut(&task_key)
        .unwrap()
        .pending_live_question
        .as_mut()
        .unwrap()
        .kind = HarnessQuestionKind::CodexAppServerApproval;
    assert_eq!(
        app.modal_dialog_notice().map(|notice| notice.label()),
        Some("Approval waiting".to_owned())
    );
    app.active_tasks.remove(&task_key);

    let (task_id, _) = write_step_error_task(
        &root,
        "failure",
        TaskStatus::Failed,
        &[("implement", Some("failed"))],
    );
    app.refresh_tasks();
    app.enqueue_step_failure_dialog_for_task(task_id);
    assert_eq!(
        app.modal_dialog_notice().map(|notice| notice.label()),
        Some("Step failure waiting".to_owned())
    );
    app.step_failure_dialogs.clear();

    let (task_id, _) = write_completed_ask_task(&root, "ask", "Question", "# Answer");
    app.refresh_tasks();
    app.enqueue_completion_result_dialog_for_task(task_id);
    assert_eq!(
        app.modal_dialog_notice().map(|notice| notice.label()),
        Some("Completion waiting".to_owned())
    );
}

#[test]
fn modal_notice_is_right_aligned_clickable_and_stable_when_icon_blinks() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    app.icon_mode = IconMode::Ascii;
    app.open_core_tab(MainView::Settings);
    app.composer.prompt = "draft".to_owned();
    app.confirmation = Some(("Confirm?".to_owned(), ConfirmAction::AbortAllTasks));
    app.composer.caret_epoch =
        Instant::now() - COMPOSER_CARET_BLINK_INTERVAL - Duration::from_millis(50);

    let notice_label = "Confirmation waiting";
    let label_offset = "[!] ".width() as u16;

    let first = render_to_buffer(&mut app, 90, 18);
    let first_text = buffer_to_text(&first);
    let first_hit = app.layout.composer_dialog_notice_hit.expect("notice hit");
    let composer = app.layout.composer.expect("composer area");
    let first_label_x = first_hit.x.saturating_add(label_offset);

    assert!(first_text.contains(notice_label), "{first_text}");
    assert!(
        !first_text.contains("[!] Confirmation waiting"),
        "{first_text}"
    );
    assert_eq!(
        first_hit.x.saturating_add(first_hit.width),
        composer.x + composer.width
    );
    assert!(first_hit.width <= composer.width);
    assert!(app.layout.composer_control_hits.iter().all(|hit| {
        hit.x_end < first_hit.x || hit.x_start >= first_hit.x.saturating_add(first_hit.width)
    }));
    assert_eq!(first[(first_label_x, first_hit.y)].symbol(), "C");
    for x in first_label_x..first_label_x.saturating_add(notice_label.width() as u16) {
        assert_eq!(first[(x, first_hit.y)].fg, app.palette.muted);
    }

    app.composer.caret_epoch = Instant::now();
    let second = render_to_buffer(&mut app, 90, 18);
    let second_text = buffer_to_text(&second);
    let second_hit = app
        .layout
        .composer_dialog_notice_hit
        .expect("notice hit after blink");

    assert_eq!(first_hit, second_hit);
    assert!(second_text.contains(notice_label), "{second_text}");
    assert!(
        second_text.contains("[!] Confirmation waiting"),
        "{second_text}"
    );
    assert_eq!(second[(first_label_x, second_hit.y)].symbol(), "C");
    for x in first_label_x..first_label_x.saturating_add(notice_label.width() as u16) {
        assert_eq!(second[(x, second_hit.y)].fg, app.palette.warning);
    }
}

#[test]
fn live_user_question_keyboard_choice_submits_before_first_render() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    let (task_key, _) = seed_active_task_tab(&mut app, "test");
    let task_id = uuid::Uuid::new_v4();
    let (answer_tx, mut answer_rx) = mpsc::unbounded_channel();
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

    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Char('1'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let answer = answer_rx.try_recv().unwrap();
    assert_eq!(answer.selected_index, 0);
    assert_eq!(answer.answer["answer"], "Proceed");
    assert!(app.pending_user_question_dialog().is_none());
}

#[test]
fn live_user_question_mouse_choice_submits_immediately() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    let (task_key, _) = seed_active_task_tab(&mut app, "test");
    let task_id = uuid::Uuid::new_v4();
    let (answer_tx, mut answer_rx) = mpsc::unbounded_channel();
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

    let buffer = render_to_buffer(&mut app, 100, 30);
    assert!(buffer_to_text(&buffer).contains("Choose."));

    let option = app.layout.user_question_option_hits[0].area;
    app.handle_mouse_event_with_channels(
        mouse(MouseEventKind::Down(MouseButton::Left), option.x, option.y),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let answer = answer_rx.try_recv().unwrap();
    assert_eq!(answer.answer["answer"], "Proceed");
    assert!(app.pending_user_question_dialog().is_none());
}

#[test]
fn confirmation_keyboard_accepts_immediately_before_first_render() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    let root = workspace.root.clone();
    let task_id = uuid::Uuid::new_v4();
    write_completed_task_with_final_patch(&root, task_id, "immediate keyboard confirm apply");
    app.confirmation = Some((
        "Apply this?".to_owned(),
        ConfirmAction::ApplyFinal { task_id },
    ));

    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.confirmation.is_none());
    assert!(
        app.queue_items
            .iter()
            .any(|item| matches!(item.kind, QueueItemKind::TaskDelivery { task_id: item_task_id, .. } if item_task_id == task_id))
    );
}

#[test]
fn confirmation_mouse_accepts_immediately_after_render() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    let root = workspace.root.clone();
    let task_id = uuid::Uuid::new_v4();
    write_completed_task_with_final_patch(&root, task_id, "immediate mouse confirm apply");
    app.confirmation = Some((
        "Apply this?".to_owned(),
        ConfirmAction::ApplyFinal { task_id },
    ));

    render_to_buffer(&mut app, 90, 20);
    let confirm = confirmation_button_hit(&app, ConfirmationButton::Confirm);
    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            confirm.area.x,
            confirm.area.y,
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert!(app.confirmation.is_none());
    assert!(
        app.queue_items
            .iter()
            .any(|item| matches!(item.kind, QueueItemKind::TaskDelivery { task_id: item_task_id, .. } if item_task_id == task_id))
    );
}

#[test]
fn confirmation_focus_movement_and_cancel_are_immediate() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    let task_id = uuid::Uuid::new_v4();
    app.confirmation = Some((
        "Apply after focus movement?".to_owned(),
        ConfirmAction::ApplyFinal { task_id },
    ));

    let buffer = render_to_buffer(&mut app, 90, 20);
    assert_button_focused(
        &buffer,
        &app,
        confirmation_button_hit(&app, ConfirmationButton::Confirm).area,
    );

    app.handle_key(
        KeyEvent::new(KeyCode::Right, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let buffer = render_to_buffer(&mut app, 90, 20);
    assert_button_focused(
        &buffer,
        &app,
        confirmation_button_hit(&app, ConfirmationButton::Cancel).area,
    );

    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.confirmation.is_none());
    assert!(
        app.queue_items
            .iter()
            .all(|item| !matches!(item.kind, QueueItemKind::TaskDelivery { task_id: item_task_id, .. } if item_task_id == task_id))
    );
}

#[test]
fn promoted_queued_user_question_accepts_input_immediately() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    let (task_key, _) = seed_active_task_tab(&mut app, "test");
    let task_id = uuid::Uuid::new_v4();
    let (answer_tx, mut answer_rx) = mpsc::unbounded_channel();
    seed_live_user_question(
        &mut app,
        task_key,
        task_id,
        answer_tx,
        "First question?",
        vec![UserQuestionOption {
            label: "First answer".to_owned(),
            description: String::new(),
            recommended: true,
        }],
    );
    app.handle_tui_message(TuiMessage::Task(TuiTaskMessage::Event {
        task_key,
        event: crate::task_runner::TaskEvent::Harness(
            crate::harness_adapters::HarnessStreamEvent::UserQuestion {
                step_id: "review".to_owned(),
                user_question: HarnessUserQuestion {
                    question: "Second question?".to_owned(),
                    options: vec![UserQuestionOption {
                    label: "Second answer".to_owned(),
                    description: String::new(),
                    recommended: true,
                }],
                    kind: crate::harness_adapters::HarnessQuestionKind::Clarification,
                },
            },
        ),
    }));

    render_to_buffer(&mut app, 100, 30);
    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Char('1'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(
        answer_rx.try_recv().unwrap().answer["answer"],
        "First answer"
    );

    let buffer = render_to_buffer(&mut app, 100, 30);
    let text = buffer_to_text(&buffer);
    assert!(text.contains("Second question?"));
    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Char('1'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(
        answer_rx.try_recv().unwrap().answer["answer"],
        "Second answer"
    );
    assert!(app.pending_user_question_dialog().is_none());
}

#[test]
fn live_user_question_repeated_same_step_reopens_dialog() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    let (task_key, _) = seed_active_task_tab(&mut app, "test");
    let task_id = uuid::Uuid::new_v4();
    let (answer_tx, mut answer_rx) = mpsc::unbounded_channel();
    seed_live_user_question(
        &mut app,
        task_key,
        task_id,
        answer_tx,
        "First question?",
        vec![UserQuestionOption {
            label: "First answer".to_owned(),
            description: String::new(),
            recommended: true,
        }],
    );

    show_dashboard_for_modal(&mut app);
    render_to_text(&mut app, 100, 30);
    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Char('1'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let _ = answer_rx.try_recv().unwrap();
    assert!(app.pending_user_question_dialog().is_none());

    app.handle_tui_message(TuiMessage::Task(TuiTaskMessage::Event {
        task_key,
        event: crate::task_runner::TaskEvent::Harness(
            crate::harness_adapters::HarnessStreamEvent::UserQuestion {
                step_id: "plan".to_owned(),
                user_question: HarnessUserQuestion {
                    question: "Second question?".to_owned(),
                    options: vec![UserQuestionOption {
                    label: "Second answer".to_owned(),
                    description: String::new(),
                    recommended: true,
                }],
                    kind: crate::harness_adapters::HarnessQuestionKind::Clarification,
                },
            },
        ),
    }));

    let dialog = app
        .pending_user_question_dialog()
        .expect("second live question dialog");
    assert_eq!(dialog.question, "Second question?");
    assert_eq!(dialog.options[0].label, "Second answer");
    assert!(
        !app.dismissed_user_questions
            .contains(&UserQuestionKey::question(task_id, "plan"))
    );
}

#[test]
fn dismissed_live_question_same_step_is_replaced_by_next_live_question() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    let (task_key, _) = seed_active_task_tab(&mut app, "test");
    let task_id = uuid::Uuid::new_v4();
    let (answer_tx, _answer_rx) = mpsc::unbounded_channel();
    seed_live_user_question(
        &mut app,
        task_key,
        task_id,
        answer_tx,
        "First question?",
        vec![UserQuestionOption {
            label: "First answer".to_owned(),
            description: String::new(),
            recommended: true,
        }],
    );
    let text = render_to_text(&mut app, 100, 30);
    assert!(text.contains("First question?"));

    app.handle_key(
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.pending_user_question_dialog().is_none());

    app.handle_tui_message(TuiMessage::Task(TuiTaskMessage::Event {
        task_key,
        event: crate::task_runner::TaskEvent::Harness(
            crate::harness_adapters::HarnessStreamEvent::UserQuestion {
                step_id: "plan".to_owned(),
                user_question: HarnessUserQuestion {
                    question: "Second question?".to_owned(),
                    options: vec![UserQuestionOption {
                    label: "Second answer".to_owned(),
                    description: String::new(),
                    recommended: true,
                }],
                    kind: crate::harness_adapters::HarnessQuestionKind::Clarification,
                },
            },
        ),
    }));

    let dialog = app
        .pending_user_question_dialog()
        .expect("second live question dialog");
    assert_eq!(dialog.step_id, "plan");
    assert_eq!(dialog.question, "Second question?");
    assert_eq!(dialog.options[0].label, "Second answer");
    assert_eq!(
        app.active_tasks
            .get(&task_key)
            .unwrap()
            .queued_live_questions
            .len(),
        0
    );
}

#[test]
fn dismissed_live_question_different_step_does_not_hide_next_live_question() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    let (task_key, _) = seed_active_task_tab(&mut app, "test");
    let task_id = uuid::Uuid::new_v4();
    let (answer_tx, _answer_rx) = mpsc::unbounded_channel();
    seed_live_user_question(
        &mut app,
        task_key,
        task_id,
        answer_tx,
        "Plan question?",
        vec![UserQuestionOption {
            label: "Plan answer".to_owned(),
            description: String::new(),
            recommended: true,
        }],
    );
    let text = render_to_text(&mut app, 100, 30);
    assert!(text.contains("Plan question?"));

    app.handle_key(
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.pending_user_question_dialog().is_none());

    app.handle_tui_message(TuiMessage::Task(TuiTaskMessage::Event {
        task_key,
        event: crate::task_runner::TaskEvent::Harness(
            crate::harness_adapters::HarnessStreamEvent::UserQuestion {
                step_id: "review".to_owned(),
                user_question: HarnessUserQuestion {
                    question: "Review question?".to_owned(),
                    options: vec![UserQuestionOption {
                    label: "Review answer".to_owned(),
                    description: String::new(),
                    recommended: true,
                }],
                    kind: crate::harness_adapters::HarnessQuestionKind::Clarification,
                },
            },
        ),
    }));

    let dialog = app
        .pending_user_question_dialog()
        .expect("next live question dialog");
    assert_eq!(dialog.step_id, "review");
    assert_eq!(dialog.question, "Review question?");
    assert_eq!(dialog.options[0].label, "Review answer");
    assert_eq!(
        app.active_tasks
            .get(&task_key)
            .unwrap()
            .queued_live_questions
            .len(),
        0
    );
}

#[test]
fn live_user_question_arrow_selection_and_enter_submit_selected_option() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    let (task_key, _) = seed_active_task_tab(&mut app, "test");
    let task_id = uuid::Uuid::new_v4();
    let (answer_tx, mut answer_rx) = mpsc::unbounded_channel();
    seed_live_user_question(
        &mut app,
        task_key,
        task_id,
        answer_tx,
        "Choose a path.",
        vec![
            UserQuestionOption {
                label: "First".to_owned(),
                description: "Use the first path.".to_owned(),
                recommended: true,
            },
            UserQuestionOption {
                label: "Second".to_owned(),
                description: "Use the second path.".to_owned(),
                recommended: false,
            },
        ],
    );

    render_to_text(&mut app, 100, 30);
    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Down, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(
        app.user_question_state
            .as_ref()
            .map(|state| state.selected_option),
        Some(1)
    );
    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Up, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(
        app.user_question_state
            .as_ref()
            .map(|state| state.selected_option),
        Some(0)
    );
    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Down, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    let answer = answer_rx.try_recv().unwrap();
    assert_eq!(answer.selected_index, 1);
    assert_eq!(answer.answer["answer"], "Second");
}

#[test]
fn live_user_question_strips_codex_footer_from_description_display_and_payload() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    let (task_key, _) = seed_active_task_tab(&mut app, "test");
    let task_id = uuid::Uuid::new_v4();
    let (answer_tx, mut answer_rx) = mpsc::unbounded_channel();
    seed_live_user_question(
        &mut app,
        task_key,
        task_id,
        answer_tx,
        "Choose a path.",
        vec![UserQuestionOption {
            label: "Proceed".to_owned(),
            description:
                "Continue the workflow. tab to add notes | enter to submit answer | esc to interrupt"
                    .to_owned(),
            recommended: true,
        }],
    );

    let text = render_to_text(&mut app, 110, 30);
    assert!(text.contains("Proceed: Continue the workflow."));
    assert!(!text.contains("tab to add notes"));
    assert!(!text.contains("enter to submit answer"));

    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let answer = answer_rx.try_recv().unwrap();
    assert_eq!(answer.answer["description"], "Continue the workflow.");
}

#[test]
fn live_user_question_strips_codex_footer_from_label_display_and_payload() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    let (task_key, _) = seed_active_task_tab(&mut app, "test");
    let task_id = uuid::Uuid::new_v4();
    let (answer_tx, mut answer_rx) = mpsc::unbounded_channel();
    seed_live_user_question(
        &mut app,
        task_key,
        task_id,
        answer_tx,
        "Choose a path.",
        vec![UserQuestionOption {
            label: "None of the aboveOptionally, add details in notes (tab).".to_owned(),
            description: String::new(),
            recommended: true,
        }],
    );

    let text = render_to_text(&mut app, 110, 30);
    assert!(text.contains("None of the above"));
    assert!(!text.contains("Optionally"));
    assert!(!text.contains("notes (tab)"));

    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let answer = answer_rx.try_recv().unwrap();
    assert_eq!(answer.answer["answer"], "None of the above");
}

#[test]
fn live_user_question_recommended_suffix_strips_label_and_infers_marker() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    let (task_key, _) = seed_active_task_tab(&mut app, "test");
    let task_id = uuid::Uuid::new_v4();
    let (answer_tx, mut answer_rx) = mpsc::unbounded_channel();
    seed_live_user_question(
        &mut app,
        task_key,
        task_id,
        answer_tx,
        "Choose a path.",
        vec![UserQuestionOption {
            label: "Proceed (rEcOmMeNdEd)".to_owned(),
            description: "Continue the workflow.".to_owned(),
            recommended: false,
        }],
    );

    let text = render_to_text(&mut app, 110, 30);
    assert!(
        text.contains("> 1. ★ Proceed: Continue the workflow."),
        "{text}"
    );
    assert!(!text.contains("(rEcOmMeNdEd)"), "{text}");

    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let answer = answer_rx.try_recv().unwrap();
    assert_eq!(answer.answer["answer"], "Proceed");
}

#[test]
fn live_user_question_empty_notes_placeholder_uses_middle_prefixed_row() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    let (task_key, _) = seed_active_task_tab(&mut app, "test");
    let task_id = uuid::Uuid::new_v4();
    let (answer_tx, _answer_rx) = mpsc::unbounded_channel();
    seed_live_user_question(
        &mut app,
        task_key,
        task_id,
        answer_tx,
        "Pick one.",
        vec![
            UserQuestionOption {
                label: "Use default".to_owned(),
                description: String::new(),
                recommended: true,
            },
            UserQuestionOption {
                label: "None of the above".to_owned(),
                description: "Add your own answer.".to_owned(),
                recommended: false,
            },
        ],
    );

    render_to_text(&mut app, 100, 30);
    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Char('2'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    let buffer = render_to_buffer(&mut app, 100, 30);
    let text = buffer_to_text(&buffer);
    let lines = text.lines().collect::<Vec<_>>();
    let label = text_position(&buffer, "Details (optional)").expect("notes label");
    let placeholder = text_position(&buffer, "> Add details").expect("notes placeholder");

    assert_eq!(placeholder.1, label.1.saturating_add(2));
    assert!(!lines[label.1.saturating_add(1) as usize].contains("Add details"));
    assert!(!lines[label.1.saturating_add(3) as usize].contains("Add details"));
}

#[test]
fn live_user_question_notes_text_uses_composer_prefix_and_wrapped_rows() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    let (task_key, _) = seed_active_task_tab(&mut app, "test");
    let task_id = uuid::Uuid::new_v4();
    let (answer_tx, _answer_rx) = mpsc::unbounded_channel();
    seed_live_user_question(
        &mut app,
        task_key,
        task_id,
        answer_tx,
        "Pick one.",
        vec![
            UserQuestionOption {
                label: "Use default".to_owned(),
                description: String::new(),
                recommended: true,
            },
            UserQuestionOption {
                label: "None of the above".to_owned(),
                description: "Add your own answer.".to_owned(),
                recommended: false,
            },
        ],
    );

    render_to_text(&mut app, 100, 30);
    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Char('2'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    for ch in "custom".chars() {
        app.handle_user_question_key(
            KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
    }

    let buffer = render_to_buffer(&mut app, 100, 30);
    let text = buffer_to_text(&buffer);
    let lines = text.lines().collect::<Vec<_>>();
    let label = text_position(&buffer, "Details (optional)").expect("notes label");
    let single = text_position(&buffer, "> custom").expect("single-line notes");
    assert_eq!(single.1, label.1.saturating_add(2));
    assert!(!lines[label.1.saturating_add(1) as usize].contains("custom"));
    assert!(!lines[label.1.saturating_add(3) as usize].contains("custom"));

    let notes = "alpha beta gamma delta epsilon zeta eta theta iota kappa";
    let state = app.user_question_state.as_mut().unwrap();
    state.notes.text = notes.to_owned();
    state.notes.cursor = notes.len();
    state.notes.caret_epoch = Instant::now();

    let buffer = render_to_buffer(&mut app, 60, 30);
    let text = buffer_to_text(&buffer);
    let lines = text.lines().collect::<Vec<_>>();
    let label = text_position(&buffer, "Details (optional)").expect("notes label");
    let first = text_position(&buffer, "alpha beta").expect("first notes row");
    let second = text_position(&buffer, "iota kappa").expect("second notes row");

    assert_eq!(first.1, label.1.saturating_add(1));
    assert_eq!(second.1, label.1.saturating_add(2));
    assert_eq!(first.0, second.0);
    assert!(lines[first.1 as usize].contains("> alpha beta"));
    assert!(!lines[second.1 as usize].contains("> iota kappa"));
}

#[test]
fn live_user_question_none_of_the_above_collects_optional_notes() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    let (task_key, _) = seed_active_task_tab(&mut app, "test");
    let task_id = uuid::Uuid::new_v4();
    let (answer_tx, mut answer_rx) = mpsc::unbounded_channel();
    seed_live_user_question(
        &mut app,
        task_key,
        task_id,
        answer_tx,
        "Pick one.",
        vec![
            UserQuestionOption {
                label: "Use default".to_owned(),
                description: String::new(),
                recommended: true,
            },
            UserQuestionOption {
                label: "None of the above".to_owned(),
                description: "Add your own answer.".to_owned(),
                recommended: false,
            },
        ],
    );

    render_to_text(&mut app, 100, 30);
    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Char('2'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(answer_rx.try_recv().is_err());
    assert!(
        app.user_question_state
            .as_ref()
            .is_some_and(|state| state.editing_notes)
    );
    let text = render_to_text(&mut app, 100, 30);
    assert!(text.contains("Details (optional)"));
    assert!(text.contains("Add details or press Enter to submit without them."));
    for ch in "custom".chars() {
        app.handle_user_question_key(
            KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
    }
    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Char('m'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    let answer = answer_rx.try_recv().unwrap();
    assert_eq!(answer.selected_index, 1);
    assert_eq!(answer.answer["answer"], "None of the above");
    assert_eq!(answer.answer["notes"], "custom");
    assert_eq!(answer.notes.as_deref(), Some("custom"));
}

#[test]
fn live_user_question_notes_cursor_inserts_at_moved_position_and_sets_backend_caret() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    let (task_key, _) = seed_active_task_tab(&mut app, "test");
    let task_id = uuid::Uuid::new_v4();
    let (answer_tx, mut answer_rx) = mpsc::unbounded_channel();
    seed_live_user_question(
        &mut app,
        task_key,
        task_id,
        answer_tx,
        "Pick one.",
        vec![
            UserQuestionOption {
                label: "Use default".to_owned(),
                description: String::new(),
                recommended: true,
            },
            UserQuestionOption {
                label: "None of the above".to_owned(),
                description: String::new(),
                recommended: false,
            },
        ],
    );

    render_to_text(&mut app, 100, 30);
    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Char('2'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    for ch in "abcd".chars() {
        app.handle_user_question_key(
            KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
    }
    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Left, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Left, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Right, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Char('X'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    let state = app.user_question_state.as_ref().unwrap();
    assert_eq!(state.notes.text, "abcXd");
    assert_eq!(state.notes.cursor, "abcX".len());
    let (buffer, cursor_visible, cursor_position) = render_to_backend_state(&mut app, 100, 30);
    let prefixed_notes = text_position(&buffer, "> abcXd").expect("prefixed notes text");
    let label = text_position(&buffer, "Details (optional)").expect("notes label");
    assert_eq!(prefixed_notes.1, label.1.saturating_add(2));
    let notes = text_position(&buffer, "abcXd").expect("notes text");
    assert!(cursor_visible);
    assert_eq!(
        cursor_position,
        (notes.0.saturating_add("abcX".len() as u16), notes.1)
    );
    assert!(answer_rx.try_recv().is_err());
}

#[test]
fn live_user_question_none_of_the_above_shift_enter_submits_multiline_notes() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    let (task_key, _) = seed_active_task_tab(&mut app, "test");
    let task_id = uuid::Uuid::new_v4();
    let (answer_tx, mut answer_rx) = mpsc::unbounded_channel();
    seed_live_user_question(
        &mut app,
        task_key,
        task_id,
        answer_tx,
        "Pick one.",
        vec![
            UserQuestionOption {
                label: "Use default".to_owned(),
                description: String::new(),
                recommended: true,
            },
            UserQuestionOption {
                label: "None of the above".to_owned(),
                description: String::new(),
                recommended: false,
            },
        ],
    );

    render_to_text(&mut app, 100, 30);
    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Char('2'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    for ch in "first".chars() {
        app.handle_user_question_key(
            KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
    }
    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::SHIFT),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    for ch in "second".chars() {
        app.handle_user_question_key(
            KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
    }
    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    let answer = answer_rx.try_recv().unwrap();
    assert_eq!(answer.selected_index, 1);
    assert_eq!(answer.answer["answer"], "None of the above");
    assert_eq!(answer.answer["notes"], "first\nsecond");
    assert_eq!(answer.notes.as_deref(), Some("first\nsecond"));
}

#[test]
fn live_user_question_notes_paste_preserves_multiline_without_submitting() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    let (task_key, _) = seed_active_task_tab(&mut app, "test");
    let task_id = uuid::Uuid::new_v4();
    let (answer_tx, mut answer_rx) = mpsc::unbounded_channel();
    seed_live_user_question(
        &mut app,
        task_key,
        task_id,
        answer_tx,
        "Pick one.",
        vec![
            UserQuestionOption {
                label: "Use default".to_owned(),
                description: String::new(),
                recommended: true,
            },
            UserQuestionOption {
                label: "None of the above".to_owned(),
                description: String::new(),
                recommended: false,
            },
        ],
    );

    render_to_text(&mut app, 100, 30);
    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Char('2'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    app.handle_paste("first\r\nsecond\té\u{7}").unwrap();

    let state = app.user_question_state.as_ref().unwrap();
    assert!(state.editing_notes);
    assert_eq!(state.notes.text, "first\nsecond\té");
    assert_eq!(state.notes.cursor, "first\nsecond\té".len());
    assert!(answer_rx.try_recv().is_err());
}

#[test]
fn live_user_question_none_of_the_above_submits_without_notes() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    let (task_key, _) = seed_active_task_tab(&mut app, "test");
    let task_id = uuid::Uuid::new_v4();
    let (answer_tx, mut answer_rx) = mpsc::unbounded_channel();
    seed_live_user_question(
        &mut app,
        task_key,
        task_id,
        answer_tx,
        "Pick one.",
        vec![
            UserQuestionOption {
                label: "Use default".to_owned(),
                description: String::new(),
                recommended: true,
            },
            UserQuestionOption {
                label: "None of the above".to_owned(),
                description: "Add your own answer.".to_owned(),
                recommended: false,
            },
        ],
    );

    render_to_text(&mut app, 100, 30);
    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Char('2'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    let answer = answer_rx.try_recv().unwrap();
    assert_eq!(answer.selected_index, 1);
    assert_eq!(answer.answer["answer"], "None of the above");
    assert!(answer.answer.get("notes").is_none());
    assert_eq!(answer.notes, None);
}

#[test]
fn live_user_question_escape_hides_and_resume_restores_draft_details() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    let (task_key, _) = seed_active_task_tab(&mut app, "test");
    let task_id = uuid::Uuid::new_v4();
    let (answer_tx, mut answer_rx) = mpsc::unbounded_channel();
    seed_live_user_question(
        &mut app,
        task_key,
        task_id,
        answer_tx,
        "Pick one.",
        vec![
            UserQuestionOption {
                label: "Use default".to_owned(),
                description: String::new(),
                recommended: true,
            },
            UserQuestionOption {
                label: "None of the above".to_owned(),
                description: String::new(),
                recommended: false,
            },
        ],
    );

    render_to_text(&mut app, 100, 30);
    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Char('2'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    for ch in "draft detail".chars() {
        app.handle_user_question_key(
            KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
    }
    for _ in 0.."detail".len() {
        app.handle_user_question_key(
            KeyEvent::new(KeyCode::Left, KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
    }
    assert!(
        app.user_question_state
            .as_ref()
            .is_some_and(|state| state.notes.cursor == "draft ".len())
    );
    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert!(answer_rx.try_recv().is_err());
    assert!(app.pending_user_question_dialog().is_none());
    assert!(
        app.dismissed_user_questions
            .contains(&UserQuestionKey::question(task_id, "plan"))
    );

    app.selected_task_card = Some(TaskCardSelection::Active(task_key));
    app.resume_selected_dashboard_task(&app_tx);
    let text = render_to_text(&mut app, 100, 30);

    assert!(app.confirmation.is_none());
    assert!(text.contains("Question"));
    assert!(text.contains("Details (optional)"));
    assert!(text.contains("draft detail"));
    assert!(app.user_question_state.as_ref().is_some_and(|state| {
        state.selected_option == 1
            && state.editing_notes
            && state.notes.text == "draft detail"
            && state.notes.cursor == "draft ".len()
    }));
    for ch in "saved ".chars() {
        app.handle_user_question_key(
            KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
    }
    assert!(
        app.user_question_state
            .as_ref()
            .is_some_and(|state| state.notes.text == "draft saved detail")
    );
}

#[test]
fn live_user_question_mouse_clicks_regular_and_none_options() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    let (task_key, _) = seed_active_task_tab(&mut app, "test");
    let task_id = uuid::Uuid::new_v4();
    let (answer_tx, mut answer_rx) = mpsc::unbounded_channel();
    seed_live_user_question(
        &mut app,
        task_key,
        task_id,
        answer_tx,
        "Choose.",
        vec![
            UserQuestionOption {
                label: "Proceed".to_owned(),
                description: String::new(),
                recommended: true,
            },
            UserQuestionOption {
                label: "None of the above".to_owned(),
                description: String::new(),
                recommended: false,
            },
        ],
    );

    render_to_text(&mut app, 100, 30);
    let none_hit = app
        .layout
        .user_question_option_hits
        .iter()
        .find(|hit| hit.option_index == 1)
        .cloned()
        .expect("none option hit");
    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            none_hit.area.x,
            none_hit.area.y,
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(answer_rx.try_recv().is_err());
    assert!(
        app.user_question_state
            .as_ref()
            .is_some_and(|state| state.editing_notes && state.selected_option == 1)
    );

    let (_temp2, root2) = temp_root();
    let (mut app2, app_tx2, log_tx2) = test_app_with_channels(root2);
    let (task_key2, _) = seed_active_task_tab(&mut app2, "test");
    let task_id2 = uuid::Uuid::new_v4();
    let (answer_tx2, mut answer_rx2) = mpsc::unbounded_channel();
    seed_live_user_question(
        &mut app2,
        task_key2,
        task_id2,
        answer_tx2,
        "Choose.",
        vec![
            UserQuestionOption {
                label: "Proceed".to_owned(),
                description: String::new(),
                recommended: true,
            },
            UserQuestionOption {
                label: "None of the above".to_owned(),
                description: String::new(),
                recommended: false,
            },
        ],
    );
    render_to_text(&mut app2, 100, 30);
    let proceed_hit = app2
        .layout
        .user_question_option_hits
        .iter()
        .find(|hit| hit.option_index == 0)
        .cloned()
        .expect("regular option hit");
    app2.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            proceed_hit.area.x,
            proceed_hit.area.y,
        ),
        &app_tx2,
        &log_tx2,
    )
    .unwrap();
    let answer = answer_rx2.try_recv().unwrap();
    assert_eq!(answer.selected_index, 0);
    assert_eq!(answer.answer["answer"], "Proceed");
}

#[test]
fn modal_dialogs_suppress_harness_limits_overlay() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    app.harness_limits_overlay = Some(HarnessLimitsOverlay {
        anchor: Rect::new(10, 10, 12, 1),
        area: Some(Rect::new(10, 4, 32, 8)),
    });
    app.confirmation = Some((
        "Abort all active workflow tasks?".to_owned(),
        ConfirmAction::AbortAllTasks,
    ));

    render_to_text(&mut app, 120, 28);

    assert!(app.harness_limits_overlay.is_none());
}

#[test]
fn visible_codex_session_request_renders_with_composer_draft() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    clear_startup_tab(&mut app);
    let tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(codex_session_stub(
        "Codex session",
    ))));
    app.composer.prompt = "draft prompt".to_owned();
    app.composer.cursor = app.composer.prompt.len();
    let (answer_sender, _answer_receiver) = mpsc::unbounded_channel();
    app.handle_codex_session_event(
        tab_id,
        CodexSessionEvent::UserQuestion {
            question: "Visible Codex question with draft?".to_owned(),
            options: vec![UserQuestionOption {
                label: "Answer".to_owned(),
                description: String::new(),
                recommended: true,
            }],
            kind: HarnessQuestionKind::CodexAppServerUserInput,
            answer_sender,
        },
    );

    let text = render_to_text(&mut app, 100, 24);
    assert!(
        !text.contains("Visible Codex question with draft?"),
        "{text}"
    );
    assert_eq!(
        app.modal_dialog_notice().map(|notice| notice.label()),
        Some("Question waiting".to_owned())
    );
}

#[test]
fn visible_codex_session_request_takes_priority_over_workflow_question() {
    let AppFixture { workspace, mut app } = AppFixture::new();
    let root = workspace.root.clone();
    clear_startup_tab(&mut app);
    let workflow = waiting_question_task_with_id(
        &root,
        None,
        "ask",
        "ask",
        "Workflow question?",
        UserQuestionPresentation::Question,
        OffsetDateTime::UNIX_EPOCH,
    );
    app.recent_tasks.push(workflow);
    let tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(codex_session_stub(
        "Codex session",
    ))));
    let (answer_sender, _answer_receiver) = mpsc::unbounded_channel();
    app.handle_codex_session_event(
        tab_id,
        CodexSessionEvent::UserQuestion {
            question: "Codex question?".to_owned(),
            options: vec![UserQuestionOption {
                label: "Answer".to_owned(),
                description: String::new(),
                recommended: true,
            }],
            kind: HarnessQuestionKind::CodexAppServerUserInput,
            answer_sender,
        },
    );

    let text = render_to_text(&mut app, 100, 24);
    let dialog = app.pending_user_question_dialog().expect("pending dialog");

    assert_eq!(dialog.key.codex_session_identity(), Some((tab_id, 1)));
    assert_eq!(dialog.question, "Codex question?");
    assert!(text.contains("Codex question?"), "{text}");
}
