use super::*;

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
    let buffer = render_to_buffer(&mut app, 260, height);
    let card = main_hit(
        &app,
        |kind| matches!(kind, MainContentHitKind::DashboardCard(TaskCardSelection::Recent(id)) if *id == run.metadata.id),
    );
    let body = app.layout.approval_body_hit.as_ref().unwrap();

    assert_eq!(body.dialog_area.y, card.area.bottom() + 2);
    assert_dashboard_connector_below(&buffer, card.area, "↑│");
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
fn plan_approval_dialog_renders_markdown_and_can_be_hidden_and_reopened() {
    let (_temp, root) = temp_root();
    let mut metadata = TaskMetadata::new("checkpoint", root.clone(), None, TaskKind::Workflow, 1);
    metadata.set_test_graph(plan_approval_test_graph());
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
        request_usage: Vec::new(),
        eta_threshold_reached: false,
        explanation_usage: Vec::new(),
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
    fs::write(step_artifact_path(&run, "plan"), numbered_plan_lines(80)).unwrap();

    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
    let text = render_to_text(&mut app, 100, 30);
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
    let text = render_to_text(&mut app, 100, 30);
    assert!(approval_body_scroll(&app) >= viewport_height);
    assert!(text.contains(&format!("plan body line {:03}", viewport_height + 1)));
    assert!(!text.contains("plan body line 001"));
    let saved = approval_body_scroll(&app);
    render_to_buffer(&mut app, 200, 130);
    assert_eq!(approval_body_scroll(&app), 0);
    render_to_buffer(&mut app, 100, 30);
    assert_eq!(approval_body_scroll(&app), saved);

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
    fs::write(step_artifact_path(&run, "plan"), numbered_plan_lines(80)).unwrap();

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
    fs::write(step_artifact_path(&run, "plan"), numbered_plan_lines(180)).unwrap();

    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
    for _ in 0..2 {
        let _guard = super::super::guarded_fs::forbid_io();
        render_to_text(&mut app, 160, 100);
        let hit = app.layout.approval_body_hit.as_ref().unwrap();
        assert_eq!(hit.dialog_area.width, 144);
        assert!(hit.viewport_height >= 5);
    }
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
    let _guard = super::super::guarded_fs::forbid_io();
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
    let scroll = approval_body_scroll(&app);
    assert!(render_to_text(&mut app, 160, 100).contains("> needs changes"));
    assert_eq!(approval_body_scroll(&app), scroll);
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
    fs::write(step_artifact_path(&run, "plan"), plan).unwrap();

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
    fs::write(step_artifact_path(&run, "plan"), plan).unwrap();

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
fn plan_approval_dialog_right_click_copies_body_and_ignores_buttons_and_background() {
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
    let plan =
        "# Click Plan\n\n| Step | Owner |\n| --- | --- |\n| build | team |\n\n- final bullet";
    fs::write(step_artifact_path(&run, "plan"), plan).unwrap();

    take_test_clipboard_text();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.recent_tasks = vec![run.clone()];
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
    app.composer.set_prompt("background prompt".to_owned());
    app.composer.selection = Some(ComposerTextSelection {
        anchor: 0,
        focus: 10,
        dragging: false,
    });
    app.composer.cursor = 5;
    app.modal_dialog_reveal_override = true;
    render_to_buffer(&mut app, 110, 30);
    let body = app
        .layout
        .approval_body_hit
        .as_ref()
        .expect("approval body")
        .text_area;
    app.select_all_dashboard_card_text_for_scope(TaskDetailHitScope::Dashboard);
    let card_selection_before = app.dashboard_card_text_selection.clone();
    assert!(card_selection_before.is_some());
    render_to_buffer(&mut app, 110, 30);
    let prompt_selection_before = app.composer.selection;
    let card_selection_before = app.dashboard_card_text_selection.clone();
    let active_pane = app.active_pane_id;
    let active_tab = app.active_pane_tab_id();
    let focus = app.focus_pane;

    app.status_message = None;
    app.error_message = None;
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Right),
        body.x,
        body.y,
    ));
    assert!(app.dialog_body_selection.is_none());
    assert!(take_test_clipboard_text().is_none());
    assert_eq!(app.status_message, None);
    assert_eq!(app.error_message, None);

    app.handle_key(ctrl_key('a'), &app_tx, &log_tx).unwrap();
    app.handle_key(ctrl_key('c'), &app_tx, &log_tx).unwrap();
    let expected = take_test_clipboard_text().expect("keyboard plan copy");
    assert!(expected.contains("# Click Plan"), "{expected}");
    assert!(expected.contains("| build | team |"), "{expected}");
    let selection_before = app.dialog_body_selection.clone();
    assert!(selection_before.as_ref().is_some_and(|s| s.has_selection()));
    app.status_message = None;
    app.error_message = None;
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Right),
        body.right().saturating_sub(1),
        body.bottom().saturating_sub(1),
    ));
    assert_eq!(
        take_test_clipboard_text().as_deref(),
        Some(expected.as_str())
    );
    assert_eq!(app.status_message.as_deref(), Some("copied dialog text"));
    assert_eq!(app.error_message, None);
    assert_eq!(app.dialog_body_selection, selection_before);
    assert_eq!(app.composer.selection, prompt_selection_before);
    assert_eq!(app.dashboard_card_text_selection, card_selection_before);
    assert_eq!(app.active_pane_id, active_pane);
    assert_eq!(app.active_pane_tab_id(), active_tab);
    assert_eq!(app.focus_pane, focus);
    assert_eq!(
        app.composer.selection,
        Some(ComposerTextSelection {
            anchor: 0,
            focus: 10,
            dragging: false,
        })
    );

    let button = approval_button_hit(&app, ApprovalButton::Continue).area;
    app.status_message = None;
    app.error_message = None;
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Right),
        button.x,
        button.y,
    ));
    assert!(take_test_clipboard_text().is_none());
    assert_eq!(app.status_message, None);
    assert_eq!(app.error_message, None);
    assert_eq!(app.dialog_body_selection, selection_before);
    assert_eq!(app.composer.selection, prompt_selection_before);
    assert_eq!(app.dashboard_card_text_selection, card_selection_before);
    assert!(app.pending_user_question_dialog().is_some());
}

#[test]
fn plan_approval_feedback_mode_keeps_body_copy_and_typing() {
    let (_temp, root) = temp_root();
    let mut run = waiting_question_task_with_id(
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
    fs::write(step_artifact_path(&run, "plan"), plan).unwrap();

    run.metadata.step_executions[0].difficulty =
        Some(super::step_preview::subtasks_classification());
    ArtifactStore::find_from(&root, run.metadata.id)
        .unwrap()
        .replace_metadata(&run.metadata)
        .unwrap();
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
    let _guard = super::super::guarded_fs::forbid_io();
    render_to_text(&mut app, 90, 20);
    for ch in "test T changes".chars() {
        app.handle_key(
            KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
    }

    app.handle_key(
        KeyEvent::new(KeyCode::Char('t'), KeyModifiers::ALT),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(render_to_text(&mut app, 90, 20).contains("Subtasks"));
    assert!(app.subtasks.is_some());
    app.handle_paste("ignored").unwrap();
    for code in [KeyCode::Enter, KeyCode::Char('s'), KeyCode::Esc] {
        app.handle_key(KeyEvent::new(code, KeyModifiers::NONE), &app_tx, &log_tx)
            .unwrap();
    }
    render_to_text(&mut app, 90, 20);
    app.handle_key(ctrl_key('a'), &app_tx, &log_tx).unwrap();
    render_to_text(&mut app, 180, 48);
    render_to_text(&mut app, 180, 48);
    app.handle_key(ctrl_key('c'), &app_tx, &log_tx).unwrap();
    assert_eq!(take_test_clipboard_text().as_deref(), Some(plan));
    assert_eq!(
        app.plan_approval_feedback
            .as_ref()
            .map(|feedback| feedback.edit.text.as_str()),
        Some("test T changes")
    );
}

#[test]
fn interactive_proposal_split_pane_respects_pause_and_stale_hits() {
    let (_tmp, root) = temp_git_root();
    let (mut app, tx, logs) = test_app_with_channels(root);
    app.open_chat_draft(InteractiveHarness::Codex, InteractivePreset::Plan, 0);
    let id = app.active_pane_tab_id().unwrap();
    app.codex_session_tab_mut_by_id(id).unwrap().is_draft = false;
    let plan = numbered_plan_lines(100);
    super::super::codex_session::append_codex_session_semantic_event(
        app.codex_session_tab_mut_by_id(id).unwrap(),
        TranscriptEvent::agent(plan.clone()),
    );
    render_to_text(&mut app, 160, 34);
    app.split_active_pane_right();
    assert_eq!(app.pane_tree.leaf_count(), 2);
    render_to_text(&mut app, 160, 34);
    let tab = app.codex_session_tab_mut_by_id(id).unwrap();
    tab.turn_generation = 1;
    tab.active_turn_generation = None;
    tab.follow_tail = false;
    tab.scroll = 5;
    tab.proposal = Some(super::super::shell::PlanProposal::new(1, plan.clone()));
    let _guard = super::super::guarded_fs::forbid_io();
    let text = render_to_text(&mut app, 160, 34);
    assert!(!text.contains("Implement this plan?"));
    assert_eq!(app.focused_chat().unwrap().scroll, 5);
    let (_, _, hit) = app.layout.plan_ready_hit.unwrap();
    let tab = app.codex_session_tab_mut_by_id(id).unwrap();
    tab.turn_generation = 2;
    tab.proposal = Some(super::super::shell::PlanProposal::new(2, plan));
    let click = |app: &mut TuiApp, area: Rect| {
        app.handle_mouse_event_with_channels(
            mouse(MouseEventKind::Down(MouseButton::Left), area.x, area.y),
            &tx,
            &logs,
        )
        .unwrap();
    };
    click(&mut app, hit);
    assert!(!app.plan_visible());
    render_to_text(&mut app, 140, 32);
    let (_, _, new_hit) = app.layout.plan_ready_hit.unwrap();
    assert_ne!(new_hit.x, hit.x);
    click(&mut app, new_hit);
    let text = render_to_text(&mut app, 140, 32);
    assert!(
        text.contains("Implement this plan?") && text.contains("plan body line 100"),
        "{text}"
    );
    assert!(app.layout.plan_ready_hit.is_none());
    app.focus_pane = FocusPane::Side;
    assert!(!app.plan_visible());
    assert!(!render_to_text(&mut app, 140, 32).contains("Implement this plan?"));
    app.focus_pane = FocusPane::Main;
    assert!(app.plan_visible());
}

#[test]
fn interactive_proposal_context_defaults_and_resize() {
    use crate::agent_progress::Context;

    for harness in InteractiveHarness::all() {
        let (_tmp, root) = writable_chat_root(harness);
        let (mut app, tx, logs) = test_app_with_channels(root);
        app.open_chat_draft(harness, InteractivePreset::Plan, 0);
        app.seed_permission_preview(harness, InteractivePreset::Default);
        let id = app.active_pane_tab_id().unwrap();
        let tab = app.codex_session_tab_mut_by_id(id).unwrap();
        tab.is_draft = false;
        tab.proposal = Some(super::super::shell::PlanProposal::new(
            tab.turn_generation,
            "Plan".into(),
        ));
        let key = |app: &mut TuiApp, code| {
            app.handle_key(KeyEvent::new(code, KeyModifiers::NONE), &tx, &logs)
                .unwrap();
        };
        let reopen = |app: &mut TuiApp| {
            let entry = app.palette_entries("Review Proposed Plan").remove(0);
            app.execute_palette_entry(entry, &tx);
        };
        let _guard = super::super::guarded_fs::forbid_io();
        for (used, capacity, suffix, clear) in [
            (0, Some(100), " (Ctx 0%)", false),
            (39, Some(100), " (Ctx 39%)", false),
            (40, Some(100), " (Ctx 40%)", true),
            (41, Some(100), " (Ctx 41%)", true),
            (80, Some(100), " (Ctx 80%)", true),
            (100, Some(100), " (Ctx 100%)", true),
            (42_000, None, " (Ctx 42k)", false),
            (0, None, "", false),
        ] {
            app.icon_mode = IconMode::Unicode;
            app.codex_session_tab_mut_by_id(id)
                .unwrap()
                .progress
                .context = (!suffix.is_empty()).then_some(Context { used, capacity });
            reopen(&mut app);
            let marker = if clear { "❯ 2." } else { "❯ 1." };
            for _ in 0..2 {
                let buffer = render_to_buffer(&mut app, 110, 32);
                let text = buffer_to_text(&buffer);
                assert!(text.contains(marker), "{text}");
                let first = text
                    .lines()
                    .find(|line| line.contains("1. Implement"))
                    .unwrap();
                assert!(
                    first.contains(&format!("Implement plan{suffix} · Ask the User")),
                    "{text}"
                );
                assert_eq!(first.contains("(Ctx"), !suffix.is_empty());
                assert!(text.contains("2. Implement in a clear session · Ask the User"));
                assert_no_interactive_difficulty_labels(&text);
                if matches!(used, 80 | 100) {
                    let pos = text_position(&buffer, suffix.trim()).unwrap();
                    let expected = if used == 80 {
                        app.palette.warning
                    } else {
                        app.palette.error
                    };
                    assert_eq!(buffer[pos].fg, expected);
                }
            }
            key(&mut app, if clear { KeyCode::Up } else { KeyCode::Down });
            app.icon_mode = IconMode::Ascii;
            // The sidebar and borders take five columns outside the dialog.
            for width in [37, 110] {
                let text = render_to_text(&mut app, width, 32);
                assert!(text.contains(if clear { "> 1." } else { "> 2." }), "{text}");
                if width == 37 {
                    assert!(text.contains(&format!("1. This session{suffix}")), "{text}");
                    assert!(text.contains("2. Clear session"));
                }
            }
            key(&mut app, KeyCode::Esc);
            reopen(&mut app);
            let text = render_to_text(&mut app, 110, 32);
            assert!(text.contains(if clear { "> 2." } else { "> 1." }));
            key(&mut app, KeyCode::Esc);
        }
    }
}

#[test]
fn interactive_proposal_dialog_and_dispatch() {
    for harness in InteractiveHarness::all() {
        for (clear, failure) in [
            (true, None),
            (false, None),
            (true, Some(false)),
            (false, Some(false)),
            (false, Some(true)),
        ] {
            let (_tmp, root) = writable_chat_root(harness);
            let (mut app, tx, logs) = test_app_with_channels(root);
            app.captured_chat_launches = Some(vec![]);
            app.open_chat_draft(harness, InteractivePreset::Plan, 0);
            let explicit = (harness == InteractiveHarness::Codex && failure.is_some())
                .then(|| "high".to_owned());
            app.composer.active_target_config_mut().effort = explicit.clone();
            let id = app.active_pane_tab_id().unwrap();
            let key = |a: &mut TuiApp, k| {
                a.handle_key(KeyEvent::new(k, KeyModifiers::NONE), &tx, &logs)
                    .unwrap()
            };
            app.composer.set_prompt("original".into());
            key(&mut app, KeyCode::Enter);
            if harness == InteractiveHarness::Codex {
                app.handle_codex_session_event(
                    id,
                    CodexSessionEvent::Started {
                        owner: None,
                        persisted: tokio::sync::oneshot::channel().0,
                        thread_id: "plan-thread".into(),
                        requested_service_tier: "standard".into(),
                        effective_service_tier: None,
                    },
                );
            } else {
                app.handle_codex_session_event(
                    id,
                    CodexSessionEvent::AcpLaunchStarted(tokio::sync::oneshot::channel().0),
                );
            }
            app.handle_codex_session_event(id, CodexSessionEvent::PromptSent);
            let session = app.focused_chat().unwrap().session_id;
            let plan = format!(
                "{}\n\n```\n{} wrapped-tail\n```",
                numbered_plan_lines(100),
                "wide ".repeat(65)
            );
            app.codex_session_tab_mut_by_id(id)
                .unwrap()
                .semantic_transcript
                .push(crate::artifacts::TranscriptEvent::agent(plan.clone()));
            let index = app.focused_chat().unwrap().active_turn_index.unwrap();
            let displayed = app.effective_composer_target_config(harness, InteractivePreset::Plan);
            let defaults = app.interactive_harness_options(harness, InteractivePreset::Default);
            let preferences = app.chat_composer.as_ref().unwrap().1.config();
            let cwd = app.focused_chat().unwrap().cwd.clone();
            if clear {
                app.open_core_tab(MainView::Dashboard);
            }
            app.handle_codex_session_event(
                id,
                CodexSessionEvent::Finished {
                    proposal: Some(plan.clone()),
                    terminal: Box::new(InteractiveSessionTerminalResult::successful(
                        codex_session_tab_ref(&app, id).session_id,
                        index,
                        codex_session_tab_ref(&app, id).turn_generation,
                        None,
                        OffsetDateTime::now_utc(),
                        StepUsageMetrics::default(),
                        vec![],
                    )),
                },
            );
            if clear {
                assert!(!render_to_text(&mut app, 110, 32).contains("Implement this plan?"));
                app.activate_tab_by_id(id);
            }
            let reopen = |a: &mut TuiApp| {
                let entry = a.palette_entries("Review Proposed Plan").remove(0);
                a.execute_palette_entry(entry, &tx);
            };
            {
                let _guard = super::super::guarded_fs::forbid_io();
                for _ in 0..2 {
                    let text = render_to_text(&mut app, 110, 32);
                    assert!(text.contains("Implement this plan?"), "{text}");
                }
                let top = render_to_text(&mut app, 110, 32);
                let rows = top.lines().collect::<Vec<_>>();
                let header = rows
                    .iter()
                    .position(|s| s.contains("Implement this plan?"))
                    .unwrap();
                assert!(rows[header + 3].contains("Add additional details"));
                assert!(rows[header + 4].contains("Copy plan"));
                assert!(rows[header + 5].contains("Send to plan_implement_review"));
                app.handle_key(ctrl_key('c'), &tx, &logs).unwrap();
                let copied = take_test_clipboard_text().unwrap();
                assert!(
                    copied.contains("plan body line 100")
                        && !copied.contains("Implement this plan?")
                );
                set_test_clipboard_error(Some("offline".into()));
                app.handle_key(ctrl_key('c'), &tx, &logs).unwrap();
                set_test_clipboard_error(None);
                assert!(app.error_message.take().unwrap().contains("offline"));
                assert!(app.plan_visible());
                key(&mut app, KeyCode::Up);
                key(&mut app, KeyCode::Up);
                key(&mut app, KeyCode::Up);
                let row = rows
                    .iter()
                    .position(|s| s.contains("plan body line 100"))
                    .unwrap();
                let col = super::super::display_width(
                    rows[row].split_once("plan body line 100").unwrap().0,
                );
                for (kind, x) in [
                    (MouseEventKind::Down(MouseButton::Left), col),
                    (MouseEventKind::Drag(MouseButton::Left), col + 8),
                    (MouseEventKind::Up(MouseButton::Left), col + 8),
                ] {
                    app.handle_mouse_event_with_channels(
                        mouse(kind, x as u16, row as u16),
                        &tx,
                        &logs,
                    )
                    .unwrap();
                }
                app.handle_key(ctrl_key('c'), &tx, &logs).unwrap();
                assert!(take_test_clipboard_text().unwrap().contains("plan"));
                app.handle_mouse_event_with_channels(
                    mouse(MouseEventKind::ScrollUp, 30, 10),
                    &tx,
                    &logs,
                )
                .unwrap();
                assert_ne!(render_to_text(&mut app, 110, 32), top);
                key(&mut app, KeyCode::PageDown);
                key(&mut app, KeyCode::Home);
                key(&mut app, KeyCode::End);
                let end = render_to_text(&mut app, 110, 32);
                assert!(end.contains("plan body line 100") && end.contains("wrapped-tail"));
                let text = render_to_text(&mut app, 70, 16);
                assert!(
                    text.contains("Implement in a clear session")
                        && text.contains("Add additional details"),
                    "{text}"
                );
                key(&mut app, KeyCode::Enter);
                assert_eq!(app.composer.interactive_preset, InteractivePreset::Plan);
                app.composer.set_prompt("/pl".into());
                app.refresh_slash_completion(false);
                assert!(app.composer.slash_completion.is_some());
                reopen(&mut app);
                assert!(render_to_text(&mut app, 110, 32).contains("Implement this plan?"));
                key(&mut app, KeyCode::Esc);
                app.composer.set_prompt("keep".into());
                for _ in 0..2 {
                    assert!(render_to_text(&mut app, 110, 32).contains("Plan ready"));
                }
                let (_, _, hit) = app.layout.plan_ready_hit.unwrap();
                assert_eq!(hit.width, 10);
                app.scroll_codex_session_by_id(id, -10);
                app.handle_mouse_event_with_channels(
                    mouse(
                        MouseEventKind::Down(MouseButton::Left),
                        hit.right() - 1,
                        hit.y,
                    ),
                    &tx,
                    &logs,
                )
                .unwrap();
                assert!(app.plan_visible() && app.focused_chat().unwrap().follow_tail);
                key(&mut app, KeyCode::Up);
                key(&mut app, KeyCode::Enter);
                assert_eq!(app.composer.prompt, "keep");
                app.composer.clear_prompt();
                app.composer
                    .image_attachments
                    .push(composer_png_attachment("keep.png", 1, 1, 4));
                reopen(&mut app);
                key(&mut app, KeyCode::Down);
                key(&mut app, KeyCode::Enter);
                assert_eq!(app.composer.image_attachments.len(), 1);
                assert!(app.plan_visible());
                assert_eq!(take_test_clipboard_text().as_deref(), Some(plan.as_str()));
                key(&mut app, KeyCode::Esc);
                app.composer.image_attachments.clear();
                app.handle_paste("a\nb\nc").unwrap();
                assert!(!app.composer.collapsed_pastes.is_empty());
                let pastes = app.composer.collapsed_pastes.clone();
                reopen(&mut app);
                key(&mut app, KeyCode::Esc);
                assert_eq!(app.composer.collapsed_pastes, pastes);
                app.composer.clear_prompt();
                assert!(!render_to_text(&mut app, 110, 32).contains("Implement this plan?"));
                if clear && failure.is_none() {
                    app.codex_session_tab_mut_by_id(id)
                        .unwrap()
                        .progress
                        .context = Some(crate::agent_progress::Context {
                        used: 40,
                        capacity: Some(100),
                    });
                }
                reopen(&mut app);
            }
            if clear && failure.is_some() {
                let text = render_to_text(&mut app, 110, 32);
                let row = text
                    .lines()
                    .position(|line| line.contains("Implement in a clear session"))
                    .unwrap();
                app.handle_mouse_event_with_channels(
                    MouseEvent {
                        column: 30,
                        row: row as u16,
                        kind: MouseEventKind::Down(MouseButton::Left),
                        modifiers: KeyModifiers::NONE,
                    },
                    &tx,
                    &logs,
                )
                .unwrap();
            } else {
                key(&mut app, KeyCode::Enter);
            }
            let clear = clear || harness == InteractiveHarness::Muse;
            let prompt = if clear || harness == InteractiveHarness::Copilot {
                format!("Implement the following plan\n\n{plan}")
            } else {
                "Implement the plan you just proposed.".to_owned()
            };
            assert_eq!(app.focused_chat().unwrap().session_id != session, clear);
            let launch = &app.captured_chat_launches.as_ref().unwrap()[1];
            assert_eq!(launch.prompt, prompt);
            let implementation_session = app.focused_chat().unwrap().session_id;
            let implementation_record = app
                .interactive_sessions
                .iter()
                .find(|record| record.id == implementation_session)
                .unwrap();
            let implementation_turn = implementation_record.turns.last().unwrap();
            assert_eq!(implementation_turn.implement_from_plan, !clear);
            assert_eq!(app.focused_chat().unwrap().cwd, cwd);
            assert_eq!(app.focused_chat().unwrap().harness, harness);
            assert_eq!(launch.harness_options.model, displayed.model);
            if harness == InteractiveHarness::Codex {
                assert_eq!(app.composer.active_target_config().effort, explicit);
                assert_eq!(
                    launch.harness_options.effort.as_deref(),
                    Some(explicit.as_deref().unwrap_or("low"))
                );
            } else {
                assert_eq!(launch.harness_options.effort, displayed.effort);
            }
            assert_eq!(launch.harness_options.codex_sandbox, defaults.codex_sandbox);
            assert_eq!(
                launch.harness_options.approval_policy,
                defaults.approval_policy
            );
            assert_eq!(
                app.chat_composer
                    .as_ref()
                    .unwrap()
                    .1
                    .config()
                    .interactive_preset,
                preferences.interactive_preset
            );
            assert!(app.interactive_sessions.iter().any(|r| r.id == session));
            assert_eq!(launch.preset, InteractivePreset::Default);
            assert!(launch.image_attachments.is_empty());
            assert!(!app.composer.prompt_history.contains(&prompt));
            key(&mut app, KeyCode::Enter);
            assert_eq!(app.captured_chat_launches.as_ref().unwrap().len(), 2);
            if let Some(uncertain) = failure {
                let tab = app.focused_chat().unwrap();
                tab.pending_first_send
                    .as_ref()
                    .unwrap()
                    .dispatch_claimed
                    .store(uncertain, std::sync::atomic::Ordering::Release);
                if clear && !uncertain {
                    app.composer.set_prompt("new draft".into());
                }
                app.handle_codex_session_event(
                    app.active_pane_tab_id().unwrap(),
                    CodexSessionEvent::Failed {
                        error: "startup".into(),
                    },
                );
                assert_eq!(app.composer.interactive_preset, InteractivePreset::Default);
                assert!(!app.plan_ready());
                assert!(!app.composer.prompt_history.contains(&prompt));
                if uncertain {
                    assert!(app.composer.prompt.is_empty());
                    assert!(app.composer.failed_inputs.is_empty());
                } else {
                    if clear {
                        assert_eq!(app.composer.prompt, "new draft");
                        app.composer.clear_prompt();
                        app.handle_key(ctrl_key('r'), &tx, &logs).unwrap();
                        key(&mut app, KeyCode::Enter);
                    }
                    assert_eq!(app.composer.prompt, prompt);
                }
                continue;
            }
            app.handle_codex_session_event(
                app.active_pane_tab_id().unwrap(),
                CodexSessionEvent::PromptSent,
            );
            assert_eq!(app.composer.prompt_history.last(), Some(&prompt));
        }
    }
}

#[test]
fn interactive_proposal_acp_interview_keeps_questions_and_masks_only_sensitive_answers() {
    use HarnessQuestionKind::{AcpFormQuestion, AcpOpenCodeQuestion, AcpQuestion};

    for harness in [
        InteractiveHarness::Antigravity,
        InteractiveHarness::OpenCode,
    ] {
        let (_tmp, root) = temp_root();
        let mut app = test_app(root.clone());
        let paths = codex_session_log_paths(&root).unwrap();
        let mut launch = codex_launch_options("Plan");
        launch.preset = InteractivePreset::Plan;
        let record = completed_plan_record(&root, &paths.markdown, harness, &launch);
        let marker = encode_transcript_event(&launch_prompt_marker(1, &launch).unwrap()).unwrap();
        fs::write(&paths.markdown, &marker).unwrap();
        let mut tab = codex_session_stub("Plan");
        tab.harness = harness;
        tab.markdown_log_path = paths.markdown.clone();
        tab.jsonl_log_path = paths.jsonl;
        tab.active_options = Some(launch);
        let id = app.push_tab(MainTabKind::CodexSession(Box::new(tab)));
        let options = ["apple", "orange", "plum", "Other"].map(|label| UserQuestionOption {
            label: label.into(),
            ..Default::default()
        });
        let other_index = Some(3);
        let form = |multi| AcpFormQuestion { other_index, multi };
        let (choice, multi) = if harness == InteractiveHarness::Antigravity {
            let choice = AcpQuestion {
                other_index,
                multi: false,
            };
            (choice, form(true))
        } else {
            let question = |multi| AcpOpenCodeQuestion { other_index, multi };
            (question(false), question(true))
        };
        for (kind, prompt, notes, secret) in [
            (
                choice,
                "Enter value\nForm validation failed: orchid",
                Some("orchid"),
                true,
            ),
            (form(false), "Enter password", Some("marigold"), true),
            (
                HarnessQuestionKind::AcpPermission,
                "Allow read?",
                None,
                false,
            ),
            (choice, "Which color?", Some("blue"), false),
            (multi, "Private choices?", Some("lilac"), true),
            (multi, "Which fruits?", None, false),
            (multi, "Any others?", Some("pear"), false),
        ] {
            let (answer_sender, mut replies) = mpsc::unbounded_channel();
            let mut question = prompt.to_owned();
            let token = crate::acp::tag_question_request(&mut question);
            app.handle_codex_session_event(
                id,
                CodexSessionEvent::UserQuestion {
                    explain: (!secret).then(|| crate::user_questions::ExplainIdentity::new(true)),
                    question,
                    kind,
                    options: options.to_vec(),
                    restored_indices: Vec::new(),
                    answer_sender,
                },
            );
            let answer = HarnessLiveAnswer {
                selected_index: if notes.is_some() { 3 } else { 0 },
                selected_indices: if kind.is_multi_select() {
                    vec![0, 2]
                } else {
                    vec![]
                },
                answer: json!({"acpRequest":token}),
                notes: notes.map(str::to_owned),
            };
            let text = super::super::codex_live_answer_text(&answer, &options);
            app.answer_codex_session_user_question(id, 1, answer.clone(), &text)
                .unwrap();
            assert_eq!(replies.try_recv().unwrap(), answer);
            assert!(
                !fs::read_to_string(&paths.markdown)
                    .unwrap()
                    .contains(&token)
            );
        }
        let log = fs::read_to_string(&paths.markdown).unwrap();
        let chat = app.codex_session_tab_mut_by_id(id).unwrap();
        for secret in ["orchid", "marigold", "lilac"] {
            assert!(!log.contains(secret));
            assert!(
                chat.semantic_transcript
                    .iter()
                    .all(|e| !e.body().contains(secret))
            );
        }
        let reply = encode_transcript_event(&TranscriptEvent::agent(
            "<proposed_plan>Ship it</proposed_plan>",
        ))
        .unwrap();
        fs::write(&paths.markdown, log + &reply).unwrap();
        let (_, import) = record.capture_plan(&root, 1, "Ship it").unwrap();
        let events = crate::artifacts::decode_transcript_events(&import.transcript)
            .unwrap()
            .unwrap();
        let pairs = events
            .iter()
            .filter_map(|event| match event {
                TranscriptEvent::ToolCall { method, params, .. }
                    if method == crate::user_questions::EXCHANGE =>
                {
                    Some((params["question"].as_str()?, params["answer"].as_str()?))
                }
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(
            pairs,
            [
                ("Enter value", "[REDACTED]"),
                ("Enter password", "[REDACTED]"),
                ("Which color?", "blue"),
                ("Private choices?", "[REDACTED]"),
                ("Which fruits?", "apple, plum"),
                ("Any others?", "apple, plum\npear"),
            ]
        );
        assert_eq!(events.first().unwrap().body().trim(), "Plan");
        assert_eq!(events.last().unwrap().body().trim(), "Ship it");
        let orphan = codex_session_answer_marker_event(1, "orchid").unwrap();
        fs::write(
            &paths.markdown,
            marker + &encode_transcript_event(&orphan).unwrap() + &reply,
        )
        .unwrap();
        assert!(record.capture_plan(&root, 1, "Ship it").is_err());
    }
}

#[test]
fn interactive_proposal_attachment_only_requests_and_redirected_roots() {
    let (_tmp, root) = temp_root();
    let log = codex_session_log_paths(&root).unwrap().markdown;
    let mut launch = codex_launch_options(crate::prompt_catalog::IMAGE_ONLY_FALLBACK);
    launch.display_prompt = Some(String::new());
    launch.preset = InteractivePreset::Plan;
    let images = interactive_transcript_dir(&root).join("attachments");
    let image = images.join("example.png");
    fs::create_dir_all(&images).unwrap();
    fs::write(&image, b"test").unwrap();
    launch.image_attachments.push(HarnessImageAttachment {
        name: "example.png".into(),
        path: image,
        width: 1,
        height: 1,
        size_bytes: 4,
        mime_type: "image/png".into(),
    });
    let save = |launch: &InteractiveLaunchOptions| {
        let prompt = launch_prompt_marker(1, launch).unwrap();
        let reply = TranscriptEvent::agent("Intro <proposed_plan>Ship it</proposed_plan>");
        fs::write(
            &log,
            encode_transcript_event(&prompt).unwrap() + &encode_transcript_event(&reply).unwrap(),
        )
        .unwrap();
        completed_plan_record(&root, &log, InteractiveHarness::OpenCode, launch)
    };
    let record = save(&launch);
    let (input, import) = record.capture_plan(&root, 1, "Ship it").unwrap();
    assert_eq!(
        input.user_prompt,
        crate::prompt_catalog::IMAGE_ONLY_FALLBACK
    );
    assert!(import.transcript.contains("[1 image(s)]"));
    assert!(record.capture_plan(&root, 1, "Different plan").is_err());

    for dir in [log.parent().unwrap(), images.as_path()] {
        let (_outside, outside) = temp_root();
        let redirected = outside.join(dir.strip_prefix(&root).unwrap());
        fs::create_dir_all(redirected.parent().unwrap()).unwrap();
        #[cfg(unix)]
        create_dir_symlink(dir, &redirected).unwrap();
        // Junctions work without Windows' symbolic link privilege.
        #[cfg(windows)]
        {
            let result = std::process::Command::new("powershell.exe")
                .args(["-NoProfile", "-NonInteractive", "-Command",
                    "New-Item -ItemType Junction -Path $env:LINK_PATH -Target $env:LINK_TARGET -ErrorAction Stop"])
                .env("LINK_PATH", &redirected)
                .env("LINK_TARGET", dir)
                .output()
                .unwrap();
            assert!(result.status.success(), "{result:?}");
        }
        let mut redirected_record = record.clone();
        if dir == images {
            let local = codex_session_log_paths(&outside).unwrap().markdown;
            fs::copy(&log, &local).unwrap();
            redirected_record.transcript_path = Some(local);
        }
        let error = redirected_record
            .capture_plan(&outside, 1, "Ship it")
            .err()
            .unwrap();
        assert!(
            error.to_string().contains("escapes allowed root"),
            "{error:#}"
        );
    }
    launch.image_attachments.clear();
    launch.prompt.clear();
    let file: super::super::opencode::Snapshot = serde_json::from_value(json!({
        "path":"notes.txt","range":null,"bytes":4,
        "digest":crate::trust_store::sha256_hex(b"test"),"id":uuid::Uuid::new_v4()
    }))
    .unwrap();
    crate::artifacts::write_atomic_text(file.location(&root, None), "test").unwrap();
    launch.text_files.push(file);
    let record = save(&launch);
    let (input, import) = record.capture_plan(&root, 1, "Ship it").unwrap();
    assert!(input.user_prompt.contains("notes.txt"));
    assert!(import.transcript.contains("notes.txt"));
    assert_eq!(import.attachments[0].1, b"test");
}

#[tokio::test]
async fn interactive_proposal_send_preserves_history_at_capacity() {
    // The app-server shim cannot host the embedded Claude worker. See tests/support/claude.rs.
    for harness in InteractiveHarness::all().filter(|h| *h != InteractiveHarness::Claude) {
        let _open = (harness == InteractiveHarness::OpenCode)
            .then(crate::harness_adapters::opencode_acp_shim);
        let _shim = (harness != InteractiveHarness::OpenCode)
            .then(|| crate::codex_process_pool::CodexAppServerShim::new_with_mode("ask-chat"));
        let (_tmp, root) = temp_git_root();
        fs::write(root.join("proposal-test"), "").unwrap();
        if harness == InteractiveHarness::OpenCode {
            crate::opencode_trust::trust_opencode_repository_only(&root).unwrap();
        }
        if harness == InteractiveHarness::Copilot {
            crate::copilot_trust::update(&root, false, false, false).unwrap();
        }
        let mut app = test_app(root.clone());
        app.max_active_tasks = 0;
        let (tx, mut rx) = mpsc::unbounded_channel();
        let (logs, _) = mpsc::unbounded_channel();
        app.open_chat_draft(harness, InteractivePreset::Plan, 0);
        if harness == InteractiveHarness::Copilot {
            app.composer.active_target_config_mut().model = Some("fixture".to_owned());
        }
        let prompts = if harness == InteractiveHarness::OpenCode {
            vec!["propose a plan"]
        } else {
            vec!["probe-plan-question", "probe-plan"]
        };
        for prompt in &prompts {
            app.composer.set_prompt((*prompt).into());
            app.handle_key(
                KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
                &tx,
                &logs,
            )
            .unwrap();
            while app.focused_chat().unwrap().status.is_running() {
                app.handle_tui_message_with_sender(receive_tui_message(&mut rx).await, &tx);
            }
        }
        let chat = app.active_pane_tab_id().unwrap();
        let text = render_to_text(&mut app, 110, 32);
        assert!(text.contains("Send to plan_implement_review"), "{text}");
        let session = app.focused_chat().unwrap().session_id;
        let log = app.focused_chat().unwrap().markdown_log_path.clone();
        let path = interactive_transcript_dir(&root)
            .join("attachments")
            .join("example.png");
        let launch = app
            .interactive_sessions
            .iter_mut()
            .find(|r| r.id == session)
            .unwrap()
            .turns[0]
            .acp_launch
            .as_mut()
            .unwrap();
        if harness == InteractiveHarness::OpenCode {
            let text = "snapshot content\napi_key=supersecret";
            let file: super::super::opencode::Snapshot = serde_json::from_value(serde_json::json!({
                "path":"notes.txt","range":null,"bytes":text.len(),
                "digest":crate::trust_store::sha256_hex(text.as_bytes()),"id":uuid::Uuid::new_v4()
            }))
            .unwrap();
            crate::artifacts::write_atomic_text(file.location(&root, None), text).unwrap();
            launch.text_files.push(file);
        }
        launch.image_attachments.push(HarnessImageAttachment {
            name: "example.png".into(),
            path: path.clone(),
            width: 1,
            height: 1,
            size_bytes: 4,
            mime_type: "image/png".into(),
        });
        let send = |app: &mut TuiApp| {
            let buffer = render_to_buffer(app, 110, 32);
            let pos = text_position(&buffer, "5. ").unwrap();
            app.handle_mouse_event_with_channels(
                mouse(MouseEventKind::Down(MouseButton::Left), pos.0, pos.1),
                &tx,
                &logs,
            )
            .unwrap();
        };
        send(&mut app);
        assert!(app.plan_visible() && app.error_message.take().is_some());
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, b"test").unwrap();
        let original = fs::read_to_string(&log).unwrap();
        fs::write(&log, original.repeat(2)).unwrap();
        send(&mut app);
        assert!(app.error_message.take().unwrap().contains("Ambiguous"));
        let mut events = crate::artifacts::decode_transcript_events(&original)
            .unwrap()
            .unwrap();
        let at = events
            .iter()
            .rposition(|e| native_prompt_text(e).is_some())
            .unwrap()
            + 1;
        let final_reply = events.split_off(at);
        let command = "fetch --token private-command";
        events.push(
            TranscriptEvent::tool_output(Some("command".into()), Some(command.into()), "done")
                .with_command(Some(command.into()))
                .with_item_id(Some("api_key=private-id".into()))
                .with_status(Some("password=private-status".into())),
        );
        let save = |events: &[TranscriptEvent]| {
            let text: String = events
                .iter()
                .map(|e| encode_transcript_event(e).unwrap())
                .collect();
            fs::write(&log, text).unwrap();
        };
        if prompts.len() > 1 {
            let mut missing = vec![events[0].clone(), events[at - 1].clone()];
            missing.extend_from_slice(&final_reply);
            save(&missing);
            send(&mut app);
            assert!(app.error_message.take().unwrap().contains("Incomplete"));
            assert!(app.plan_visible() && app.active_tasks.is_empty());
        }
        for preliminary in [None, Some(TranscriptEvent::agent("Still planning..."))] {
            events.extend(preliminary);
            save(&events);
            send(&mut app);
            assert!(app.error_message.take().unwrap().contains("Incomplete"));
            assert!(app.plan_visible());
        }
        events.extend(final_reply);
        save(&events);
        send(&mut app);
        assert!(
            app.error_message.is_none(),
            "{harness:?} {:?}",
            app.error_message
        );
        assert_ne!(app.active_pane_tab_id(), Some(chat));
        let id = match app.selected_task_card.unwrap() {
            TaskCardSelection::Active(key) => app.active_tasks[&key].task_id.unwrap(),
            TaskCardSelection::Recent(id) => id,
            other => panic!("{other:?}"),
        };
        let store = ArtifactStore::open(&root, id).unwrap();
        fs::remove_file(&path).unwrap();
        fs::remove_file(&log).unwrap();
        app.activate_tab_by_id(chat);
        assert!(render_to_text(&mut app, 110, 32).contains("Open task"));
        send(&mut app);
        assert_ne!(app.active_pane_tab_id(), Some(chat));
        assert_eq!(app.active_tasks.len(), 1);
        let execution = store.execution(1).unwrap();
        if harness == InteractiveHarness::OpenCode {
            let snapshot = fs::read_to_string(execution.root().join("attachment-2.txt")).unwrap();
            assert!(snapshot.contains("snapshot content") && !snapshot.contains("supersecret"));
        }
        assert_eq!(
            fs::read(execution.root().join("attachment-1.png")).unwrap(),
            b"test"
        );
        assert_eq!(
            fs::read_to_string(execution.prompt_path()).unwrap(),
            prompts[0]
        );
        let transcript = fs::read_to_string(execution.transcript_path()).unwrap();
        assert!(transcript.contains("fetch") && !transcript.contains("private-"));
        for prompt in prompts {
            assert!(transcript.contains(prompt));
        }
        assert!(
            store.read_metadata().unwrap().step_executions[0]
                .requests
                .is_empty()
        );
        assert!(
            app.codex_session_tab_mut_by_id(chat)
                .unwrap()
                .proposal
                .is_some()
        );
    }
}

#[tokio::test]
async fn interactive_proposal_provider_round_trip() {
    let _shim = crate::codex_process_pool::CodexAppServerShim::new_with_mode("ask-chat");
    for harness in InteractiveHarness::all().filter(|harness| {
        !matches!(
            harness,
            InteractiveHarness::OpenCode | InteractiveHarness::Claude
        )
    }) {
        for clear in [false, true] {
            let (_tmp, root) = temp_git_root();
            fs::write(root.join("proposal-test"), "").unwrap();
            if harness == InteractiveHarness::Copilot {
                crate::copilot_trust::update(&root, false, false, false).unwrap();
            }
            let mut app = test_app(root.clone());
            let (tx, mut rx) = mpsc::unbounded_channel();
            let (logs, _) = mpsc::unbounded_channel();
            app.open_chat_draft(harness, InteractivePreset::Plan, 0);
            if harness == InteractiveHarness::Copilot {
                app.composer.active_target_config_mut().model = Some("fixture".to_owned());
            }
            let key = |app: &mut TuiApp, code| {
                app.handle_key(KeyEvent::new(code, KeyModifiers::NONE), &tx, &logs)
                    .unwrap()
            };
            let prefs = app.chat_composer.as_ref().unwrap().1.config().targets;
            for input in ["probe-plan-question", "probe-plan", ""] {
                if input.is_empty() {
                    let text = render_to_text(&mut app, 110, 32);
                    assert!(text.contains("Implement this plan?"));
                    assert_eq!(text.matches("Ship it").count(), 1, "{text}");
                    assert!(!text.contains("proposed_plan"));
                    app.handle_key(ctrl_key('a'), &tx, &logs).unwrap();
                    app.handle_key(ctrl_key('c'), &tx, &logs).unwrap();
                    let copied = take_test_clipboard_text().unwrap();
                    assert_eq!(copied.matches("Ship it").count(), 1);
                    assert!(
                        !copied.contains("proposed_plan")
                            && !copied.contains("Implement this plan?")
                    );
                    if clear {
                        key(&mut app, KeyCode::Down);
                    }
                } else {
                    assert!(!app.plan_ready());
                    app.composer.set_prompt(input.into());
                }
                key(&mut app, KeyCode::Enter);
                if harness == InteractiveHarness::Muse && input.is_empty() {
                    assert!(app.plan_ready());
                    assert!(!app.focused_chat().unwrap().status.is_running());
                    assert!(render_to_text(&mut app, 120, 35).contains("Grant permission"));
                    key(&mut app, KeyCode::Char('1'));
                }
                while app.focused_chat().unwrap().status.is_running() {
                    app.handle_tui_message_with_sender(receive_tui_message(&mut rx).await, &tx);
                    assert!(app.pending_user_question_dialog().is_none());
                }
                assert!(
                    app.error_message.is_none(),
                    "{harness:?} {input} {:?}",
                    app.error_message
                );
                assert_eq!(app.plan_ready(), input == "probe-plan");
                if !input.is_empty() {
                    while app.current_reply().is_none() {
                        app.handle_tui_message_with_sender(receive_tui_message(&mut rx).await, &tx);
                    }
                    let (_, reply) = app.current_reply().unwrap();
                    assert_eq!(reply.proposal, input == "probe-plan");
                    let expected = if reply.proposal {
                        "Ship it"
                    } else if harness == InteractiveHarness::Muse {
                        "Ordinary reply"
                    } else {
                        "Which option?"
                    };
                    assert_eq!(&*reply.text, expected);
                }
            }
            let requests = fs::read_to_string(root.join("requests.jsonl")).unwrap();
            let turns: Vec<serde_json::Value> = requests
                .lines()
                .filter(|l| l.contains("turn/start") || l.contains("session/prompt"))
                .map(|l| serde_json::from_str(l).unwrap())
                .collect();
            assert_eq!(turns.len(), 3);
            let clear = clear || harness == InteractiveHarness::Muse;
            let start = if harness == InteractiveHarness::Muse {
                "session/start"
            } else if harness == InteractiveHarness::Codex {
                "thread/start"
            } else {
                "session/new"
            };
            assert_eq!(
                requests.matches(start).count(),
                if clear || harness == InteractiveHarness::Copilot {
                    2
                } else {
                    1
                }
            );
            let implementation = &turns[2]["params"];
            let expected = if clear || harness == InteractiveHarness::Copilot {
                "Implement the following plan\n\nShip it"
            } else {
                "Implement the plan you just proposed."
            };
            if harness == InteractiveHarness::Codex {
                assert_eq!(implementation["input"][0]["text"], expected);
                assert_eq!(implementation["sandboxPolicy"]["type"], "workspaceWrite");
                assert_eq!(implementation["collaborationMode"]["mode"], "default");
                assert_eq!(turns[1]["params"]["effort"], "high");
                assert_eq!(implementation["effort"], "low");
                assert_eq!(
                    implementation["collaborationMode"]["settings"]["reasoning_effort"],
                    "low"
                );
                for field in ["model", "serviceTier"] {
                    assert_eq!(implementation[field], turns[1]["params"][field]);
                }
            } else if harness == InteractiveHarness::Muse {
                assert!(
                    implementation["input"][0]["text"]
                        .as_str()
                        .unwrap()
                        .contains(expected)
                );
            } else if harness == InteractiveHarness::Copilot {
                let prompt = implementation["prompt"][0]["text"].as_str().unwrap();
                assert!(
                    prompt.contains("Ship it") && prompt.contains(expected),
                    "{prompt}"
                );
                assert!(requests.contains("session/load"));
            } else {
                assert!(
                    requests
                        .lines()
                        .any(|line| line.contains("session/set_mode") && line.contains("default"))
                );
                assert_eq!(implementation["prompt"][0]["text"], expected);
            }
            assert_eq!(app.composer.prompt_history.last().unwrap(), expected);
            app.composer.set_prompt("/plan".into());
            key(&mut app, KeyCode::Enter);
            assert_eq!(
                app.chat_composer.as_ref().unwrap().1.config().targets,
                prefs
            );
        }
    }
}

#[test]
fn plan_number_keys_preview_and_background_copy_preserve_other_view() {
    let (_tmp, root) = temp_git_root();
    let (mut app, tx, _logs, _origin) = open_test_standalone_plan(root);
    plan_number_key(&mut app, &tx, '4');
    let pending = app.pending_plan_choice.clone().unwrap();
    let deadline = pending.deadline;
    assert!(render_to_text(&mut app, 110, 32).contains("❯ 4."));
    assert!(
        !app.service_pending_plan_choice(deadline - Duration::from_millis(1), &tx)
            .unwrap()
    );
    assert!(app.pending_plan_choice.is_some());
    assert_eq!(app.captured_chat_launches.as_ref().unwrap().len(), 0);
    app.open_core_tab(MainView::Dashboard);
    app.command_palette = Some(CommandPalette {
        query: String::new(),
        selected: 0,
    });
    let active = app.active_pane_tab_id();
    let focus = app.focus_pane;
    assert!(app.service_pending_plan_choice(deadline, &tx).unwrap());
    assert!(app.pending_plan_choice.is_none());
    assert_eq!(app.active_pane_tab_id(), active);
    assert_eq!(app.focus_pane, focus);
    assert!(app.command_palette.is_some());
    assert_eq!(app.status_message.as_deref(), Some("Copied plan"));
    assert_eq!(take_test_clipboard_text().as_deref(), Some("Plan body"));
}

#[test]
fn plan_number_keys_selected_row_is_immediate_and_other_row_retargets() {
    let (_tmp, root) = temp_git_root();
    let (mut app, tx, _logs, _origin) = open_test_standalone_plan(root);
    // Select ImplementClear without activating it, then arm ImplementCurrent and replace
    // the pending choice with Copy before expiry.
    app.handle_key(
        KeyEvent::new(KeyCode::Down, KeyModifiers::NONE),
        &tx,
        &mpsc::unbounded_channel().0,
    )
    .unwrap();
    plan_number_key(&mut app, &tx, '1');
    assert_eq!(
        app.pending_plan_choice.as_ref().unwrap().choice,
        PlanChoice::ImplementCurrent
    );
    let first_deadline = app.pending_plan_choice.as_ref().unwrap().deadline;
    plan_number_key(&mut app, &tx, '4');
    let pending = app.pending_plan_choice.as_ref().unwrap();
    assert_eq!(pending.choice, PlanChoice::Copy);
    assert!(pending.deadline >= first_deadline);
    let deadline = pending.deadline;
    app.service_pending_plan_choice(deadline, &tx).unwrap();
    assert_eq!(app.status_message.as_deref(), Some("Copied plan"));
    assert_eq!(take_test_clipboard_text().as_deref(), Some("Plan body"));
    // Pressing the highlighted row's number now activates it immediately.
    plan_number_key(&mut app, &tx, '4');
    assert!(app.pending_plan_choice.is_none());
    assert_eq!(app.status_message.as_deref(), Some("Copied plan"));
    assert_eq!(take_test_clipboard_text().as_deref(), Some("Plan body"));
    let _ = _logs;
}

#[test]
fn plan_implementation_markers_persist_for_foreground_and_background_and_restart() {
    for harness in InteractiveHarness::all() {
        for background in [false, true] {
            for plan_turns in [1, 2] {
                let (_tmp, root) = writable_chat_root(harness);
                write_forgra_config(
                    &root,
                    r#"{
                    "roles":{"implement_medium":"work","plan":"planning"},
                    "harness_profiles":{
                        "work":{"harness":"antigravity","approval_policy":"auto"},
                        "planning":{"harness":"codex","approval_policy":"ask_user"}
                    }}"#,
                );
                let (mut app, tx, logs, _origin, session_id) =
                    open_test_seeded_plan(root.clone(), harness, plan_turns);
                if background {
                    app.handle_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE), &tx, &logs)
                        .unwrap();
                    plan_number_key(&mut app, &tx, '1');
                    let pending = app.pending_plan_choice.clone().unwrap();
                    assert_eq!(pending.choice, PlanChoice::ImplementCurrent);
                    app.open_core_tab(MainView::Dashboard);
                    app.service_pending_plan_choice(pending.deadline, &tx)
                        .unwrap();
                } else {
                    app.handle_key(
                        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
                        &tx,
                        &logs,
                    )
                    .unwrap();
                }
                assert!(
                    app.error_message.is_none(),
                    "{harness:?} background={background} plan_turns={plan_turns}: {:?}",
                    app.error_message
                );
                let launches = app.captured_chat_launches.as_ref().unwrap();
                assert_eq!(launches.len(), 1);
                assert_eq!(launches[0].preset, InteractivePreset::Default);
                assert_eq!(
                    launches[0].harness_options.approval_policy,
                    Some(ApprovalPolicy::Auto)
                );
                if harness == InteractiveHarness::Muse {
                    // MSP crosses from read-only Plan into a fresh writable chat.
                    assert_eq!(
                        launches[0].prompt,
                        "Implement the following plan\n\nPlan body"
                    );
                    let loaded = load_interactive_sessions(&root).unwrap();
                    let original = loaded.iter().find(|r| r.id == session_id).unwrap();
                    assert_eq!(original.turns.len(), plan_turns as usize);
                    let fresh = loaded.iter().find(|r| r.id != session_id).unwrap();
                    assert_eq!(fresh.turns.len(), 1);
                    let launch = fresh.turns[0].acp_launch.as_ref().unwrap();
                    assert_eq!(launch.preset, InteractivePreset::Default);
                    assert_eq!(
                        launch.harness_options.approval_policy,
                        Some(ApprovalPolicy::Auto)
                    );
                    continue;
                }
                let expected = if harness == InteractiveHarness::Copilot {
                    "Implement the following plan\n\nPlan body"
                } else {
                    "Implement the plan you just proposed."
                };
                assert_eq!(launches[0].prompt, expected);
                let record = app
                    .interactive_sessions
                    .iter()
                    .find(|record| record.id == session_id)
                    .unwrap();
                assert_eq!(record.turns.len(), plan_turns as usize + 1);
                assert!(
                    record.turns[..plan_turns as usize]
                        .iter()
                        .all(|turn| !turn.implement_from_plan)
                );
                let implemented = record.turns.last().unwrap();
                assert!(implemented.implement_from_plan);
                assert_eq!(
                    implemented.acp_launch.as_ref().unwrap().preset,
                    InteractivePreset::Default
                );
                let loaded = load_interactive_sessions(&root).unwrap();
                let restored = loaded
                    .iter()
                    .find(|record| record.id == session_id)
                    .unwrap();
                assert!(restored.turns.last().unwrap().implement_from_plan);
                app.interactive_sessions = loaded;
                app.open_core_tab(MainView::Dashboard);
                let text = render_to_text(&mut app, 180, 32);
                let steps = text
                    .lines()
                    .find(|line| line.contains("plan →"))
                    .expect("step summary line");
                assert_eq!(
                    steps.matches('→').count(),
                    plan_turns as usize,
                    "{harness:?} background={background}\n{text}"
                );
                assert!(steps.contains("implement"), "{harness:?}\n{text}");
            }
        }
    }
}

#[test]
fn plan_number_background_implementation_preserves_view_and_starts_origin() {
    let (_tmp, root) = temp_git_root();
    let (mut app, tx, _logs, origin) = open_test_standalone_plan(root);
    // Move highlight away from ImplementCurrent, then select it with its number.
    app.handle_key(
        KeyEvent::new(KeyCode::Down, KeyModifiers::NONE),
        &tx,
        &mpsc::unbounded_channel().0,
    )
    .unwrap();
    plan_number_key(&mut app, &tx, '1');
    let pending = app.pending_plan_choice.clone().unwrap();
    assert_eq!(pending.choice, PlanChoice::ImplementCurrent);
    app.open_core_tab(MainView::Dashboard);
    let active = app.active_pane_tab_id();
    let focus = app.focus_pane;
    assert_ne!(Some(origin), active);
    app.service_pending_plan_choice(pending.deadline, &tx)
        .unwrap();
    assert!(app.pending_plan_choice.is_none());
    assert_eq!(app.active_pane_tab_id(), active);
    assert_eq!(app.focus_pane, focus);
    let launches = app.captured_chat_launches.as_ref().unwrap();
    assert_eq!(launches.len(), 1);
    assert_eq!(launches[0].prompt, "Implement the plan you just proposed.");
    let session = app.codex_session_tab_ref_by_id(origin).unwrap().session_id;
    assert_eq!(
        app.chat_input(session).unwrap().interactive_preset,
        InteractivePreset::Default
    );
    assert!(
        app.codex_session_tab_ref_by_id(origin)
            .unwrap()
            .status
            .is_running()
    );
    assert!(
        app.codex_session_tab_ref_by_id(origin)
            .unwrap()
            .proposal
            .is_none()
    );
}

#[test]
fn plan_number_blocked_warning_narrow_and_scrolled_layouts_map_displayed_rows() {
    let (_tmp, root) = temp_git_root();
    let (mut app, tx, _logs, _origin) = open_test_standalone_plan(root);
    // Blocked layout keeps five displayed numbers but ignores unavailable choices.
    app.composer.set_prompt("draft".into());
    let text = render_to_text(&mut app, 110, 32);
    assert!(text.contains("❯ 3. Add additional details"), "{text}");
    plan_number_key(&mut app, &tx, '1');
    assert!(app.pending_plan_choice.is_none());
    plan_number_key(&mut app, &tx, '4');
    assert_eq!(
        app.pending_plan_choice.as_ref().unwrap().choice,
        PlanChoice::Copy
    );
    assert!(render_to_text(&mut app, 110, 32).contains("❯ 4. Copy plan"));
    // A narrow layout keeps displayed numbers while shortening the final label.
    let (_tmp, root) = temp_git_root();
    let (mut app, tx, _logs, _origin) = open_test_standalone_plan(root);
    app.icon_mode = IconMode::Ascii;
    let text = render_to_text(&mut app, 37, 32);
    assert!(text.contains("5. Send to workflow"), "{text}");
    plan_number_key(&mut app, &tx, '5');
    assert_eq!(
        app.pending_plan_choice.as_ref().unwrap().choice,
        PlanChoice::Destination
    );
    assert!(render_to_text(&mut app, 37, 32).contains("> 5. Send to workflow"));
    // Warning layout only exposes Continue and Cancel as displayed numbers 1 and 2.
    let (_tmp, root) = temp_git_root();
    let (mut app, tx, _logs, _origin) = open_test_standalone_plan(root);
    app.codex_session_tab_mut_by_id(app.active_pane_tab_id().unwrap())
        .unwrap()
        .proposal
        .as_mut()
        .unwrap()
        .missing = 1;
    let text = render_to_text(&mut app, 110, 32);
    assert!(
        text.contains("1. Continue without affected attachments") && text.contains("❯ 2. Cancel"),
        "{text}"
    );
    plan_number_key(&mut app, &tx, '1');
    assert_eq!(
        app.pending_plan_choice.as_ref().unwrap().choice,
        PlanChoice::ContinueWithoutAttachments
    );
    plan_number_key(&mut app, &tx, '9');
    assert_eq!(
        app.pending_plan_choice.as_ref().unwrap().choice,
        PlanChoice::ContinueWithoutAttachments
    );
    plan_number_key(&mut app, &tx, '2');
    let deadline = app.pending_plan_choice.as_ref().unwrap().deadline;
    app.service_pending_plan_choice(deadline, &tx).unwrap();
    assert!(app.pending_plan_choice.is_none());
    // A short viewport scrolls the row list; number keys still select semantic rows.
    let (_tmp, root) = temp_git_root();
    let (mut app, tx, _logs, _origin) = open_test_standalone_plan(root);
    let render_short_plan = |app: &mut TuiApp| {
        let backend = TestBackend::new(80, 3);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| app.render_plan(frame, Rect::new(0, 0, 80, 3)))
            .unwrap();
        buffer_to_text(terminal.backend().buffer())
    };
    let text = render_short_plan(&mut app);
    assert!(text.contains("1. Implement"), "{text}");
    assert!(!text.contains("5. Send"), "{text}");
    plan_number_key(&mut app, &tx, '5');
    assert_eq!(
        app.pending_plan_choice.as_ref().unwrap().choice,
        PlanChoice::Destination
    );
    let scrolled = render_short_plan(&mut app);
    assert!(scrolled.contains("5. Send"), "{scrolled}");
    assert!(!scrolled.contains("1. Implement"), "{scrolled}");
}

#[test]
fn plan_number_clear_and_ask_implementations_run_in_background_preserving_view() {
    // Standalone clear implementation replaces the origin tab in the background.
    let (_tmp, root) = temp_git_root();
    let (mut app, tx, _logs, origin) = open_test_standalone_plan(root);
    plan_number_key(&mut app, &tx, '2');
    let pending = app.pending_plan_choice.clone().unwrap();
    assert_eq!(pending.choice, PlanChoice::ImplementClear);
    app.open_core_tab(MainView::Dashboard);
    let active = app.active_pane_tab_id();
    let focus = app.focus_pane;
    app.service_pending_plan_choice(pending.deadline, &tx)
        .unwrap();
    assert_eq!(app.active_pane_tab_id(), active);
    assert_eq!(app.focus_pane, focus);
    let launches = app.captured_chat_launches.as_ref().unwrap();
    assert_eq!(launches.len(), 1);
    assert_eq!(
        launches[0].prompt,
        "Implement the following plan\n\nPlan body"
    );
    assert!(
        app.codex_session_tab_ref_by_id(origin)
            .unwrap()
            .detached_by_clear
    );

    // Ask implementation creates the destination chat without stealing focus.
    let (_tmp, root) = temp_git_root();
    let (mut app, tx, _logs, origin) = open_test_standalone_plan(root);
    let tab = app.codex_session_tab_mut_by_id(origin).unwrap();
    tab.ask = Some(super::super::AskKey {
        task: uuid::Uuid::new_v4(),
        sequence: 0,
    });
    let text = render_to_text(&mut app, 110, 32);
    assert!(text.contains("1. Implement with Ask context"), "{text}");
    app.handle_key(
        KeyEvent::new(KeyCode::Up, KeyModifiers::NONE),
        &tx,
        &mpsc::unbounded_channel().0,
    )
    .unwrap();
    plan_number_key(&mut app, &tx, '2');
    let pending = app.pending_plan_choice.clone().unwrap();
    assert_eq!(pending.choice, PlanChoice::ImplementClear);
    app.open_core_tab(MainView::Dashboard);
    let active = app.active_pane_tab_id();
    let focus = app.focus_pane;
    app.service_pending_plan_choice(pending.deadline, &tx)
        .unwrap();
    assert_eq!(app.active_pane_tab_id(), active);
    assert_eq!(app.focus_pane, focus);
    let launches = app.captured_chat_launches.as_ref().unwrap();
    assert_eq!(launches.len(), 1);
    assert_eq!(launches[0].preset, InteractivePreset::Default);
    assert_eq!(
        launches[0].prompt,
        "Implement the following plan\n\nPlan body"
    );
    let destination = app
        .codex_session_tab_ref_by_id(origin)
        .unwrap()
        .proposal
        .as_ref()
        .unwrap()
        .chat
        .expect("destination chat");
    let dest_tab = app
        .tab_by_id(destination.0)
        .expect("destination tab exists in background");
    assert!(matches!(
        &dest_tab.kind,
        MainTabKind::CodexSession(chat) if chat.session_id == destination.1 && chat.status.is_running()
    ));
}

#[test]
fn plan_number_invalidated_or_retargeted_actions_do_not_force_work() {
    // Blocking draft prevents a pending implementation.
    let (_tmp, root) = temp_git_root();
    let (mut app, tx, _logs, _origin) = open_test_standalone_plan(root);
    plan_number_key(&mut app, &tx, '2');
    let pending = app.pending_plan_choice.clone().unwrap();
    assert_eq!(pending.choice, PlanChoice::ImplementClear);
    app.composer.set_prompt("blocking draft".into());
    app.service_pending_plan_choice(pending.deadline, &tx)
        .unwrap();
    assert!(app.pending_plan_choice.is_none());
    assert_eq!(app.captured_chat_launches.as_ref().unwrap().len(), 0);
    assert_eq!(app.composer.prompt, "blocking draft");

    // A warning introduced before expiry prevents the old action and never renumbers.
    let (_tmp, root) = temp_git_root();
    let (mut app, tx, _logs, _origin) = open_test_standalone_plan(root);
    plan_number_key(&mut app, &tx, '5');
    let pending = app.pending_plan_choice.clone().unwrap();
    assert_eq!(pending.choice, PlanChoice::Destination);
    let proposal = app
        .codex_session_tab_mut_by_id(app.active_pane_tab_id().unwrap())
        .unwrap()
        .proposal
        .as_mut()
        .unwrap();
    proposal.missing = 1;
    app.service_pending_plan_choice(pending.deadline, &tx)
        .unwrap();
    assert!(app.pending_plan_choice.is_none());
    assert!(app.active_tasks.is_empty());
    assert_eq!(
        app.codex_session_tab_ref_by_id(app.active_pane_tab_id().unwrap())
            .unwrap()
            .proposal
            .as_ref()
            .unwrap()
            .missing,
        1,
        "warning remains without importing"
    );

    // Closing the origin tab consumes the pending shortcut without panic.
    let (_tmp, root) = temp_git_root();
    let (mut app, tx, _logs, origin) = open_test_standalone_plan(root);
    plan_number_key(&mut app, &tx, '4');
    let pending = app.pending_plan_choice.clone().unwrap();
    app.close_tab_by_id(origin);
    app.service_pending_plan_choice(pending.deadline, &tx)
        .unwrap();
    assert!(app.pending_plan_choice.is_none());
    assert!(app.error_message.is_none());
}

#[tokio::test]
async fn plan_number_background_destination_imports_and_opens_without_stealing_view() {
    let (_tmp, root) = temp_git_root();
    fs::write(root.join("proposal-test"), "").unwrap();
    let (mut app, tx, _logs) = test_app_with_channels(root.clone());
    app.captured_chat_launches = Some(Vec::new());
    app.open_chat_draft(InteractiveHarness::Codex, InteractivePreset::Plan, 0);
    let origin = app.active_pane_tab_id().unwrap();
    let session_id = app.codex_session_tab_ref_by_id(origin).unwrap().session_id;
    let paths = codex_session_log_paths(&root).unwrap();
    let mut launch = codex_launch_options("Plan this");
    launch.preset = InteractivePreset::Plan;
    let marker = encode_transcript_event(&launch_prompt_marker(1, &launch).unwrap()).unwrap();
    let reply = encode_transcript_event(
        &TranscriptEvent::tool_output(Some(PLAN_STREAM.into()), None, "Plan body")
            .with_item_id(Some("plan-revision-1".into())),
    )
    .unwrap();
    fs::write(&paths.markdown, marker + &reply).unwrap();
    let mut record =
        completed_plan_record(&root, &paths.markdown, InteractiveHarness::Codex, &launch);
    record.id = session_id;
    app.interactive_sessions.push(record);
    let tab = app.codex_session_tab_mut_by_id(origin).unwrap();
    tab.is_draft = false;
    tab.turn_generation = 1;
    tab.proposal = Some(super::super::shell::PlanProposal::new(
        1,
        "Plan body".into(),
    ));
    let (switch_tx, mut rx) = mpsc::unbounded_channel();
    app.open_tree(&switch_tx);
    app.handle_tui_message(receive_tui_message(&mut rx).await);
    app.tree_key(KeyCode::Enter);
    app.tree_key(KeyCode::Enter);
    app.handle_tui_message(receive_tui_message(&mut rx).await);
    assert_ne!(app.focused_chat().unwrap().cwd, app.state_dir);
    let entry = app.palette_entries("Review Proposed Plan").remove(0);
    app.execute_palette_entry(entry, &tx);
    let _ = render_to_text(&mut app, 110, 32);
    plan_number_key(&mut app, &tx, '5');
    let pending = app.pending_plan_choice.clone().unwrap();
    assert_eq!(pending.choice, PlanChoice::Destination);
    app.open_core_tab(MainView::Dashboard);
    app.selected_task_card = Some(TaskCardSelection::Session(session_id));
    app.command_palette = Some(CommandPalette {
        query: String::new(),
        selected: 0,
    });
    let active = app.active_pane_tab_id();
    let focus = app.focus_pane;
    let selection = app.selected_task_card;
    app.service_pending_plan_choice(pending.deadline, &tx)
        .unwrap();
    assert!(app.pending_plan_choice.is_none());
    assert_eq!(app.active_pane_tab_id(), active);
    assert_eq!(app.focus_pane, focus);
    assert_eq!(app.selected_task_card, selection);
    assert!(app.command_palette.is_some());
    assert!(app.error_message.is_none(), "{:?}", app.error_message);
    let task_id = app
        .codex_session_tab_ref_by_id(origin)
        .unwrap()
        .proposal
        .as_ref()
        .unwrap()
        .task
        .expect("plan prepared task destination in background");
    assert!(
        app.recent_tasks
            .iter()
            .any(|run| run.metadata.id == task_id)
    );

    assert_eq!(
        ArtifactStore::open(&root, task_id)
            .unwrap()
            .read_metadata()
            .unwrap()
            .target,
        root
    );

    // A later background destination opening preserves the current dashboard selection.
    let _ = render_to_text(&mut app, 110, 32);
    app.open_core_tab(MainView::Dashboard);
}

#[test]
fn plan_number_warning_and_linked_rows_use_displayed_numbers() {
    let (_tmp, root) = temp_git_root();
    let (mut app, tx, _logs, origin) = open_test_standalone_plan(root);
    let tab = app.codex_session_tab_mut_by_id(origin).unwrap();
    tab.ask = Some(super::super::AskKey {
        task: uuid::Uuid::new_v4(),
        sequence: 0,
    });
    tab.proposal.as_mut().unwrap().task = Some(uuid::Uuid::new_v4());
    let text = render_to_text(&mut app, 110, 32);
    assert!(text.contains("1. Add additional details"), "{text}");
    assert!(text.contains("2. Copy plan"), "{text}");
    assert!(text.contains("3. Open task"), "{text}");
    plan_number_key(&mut app, &tx, '2');
    assert_eq!(
        app.pending_plan_choice.as_ref().unwrap().choice,
        PlanChoice::Copy
    );
    let deadline = app.pending_plan_choice.as_ref().unwrap().deadline;
    app.service_pending_plan_choice(deadline, &tx).unwrap();
    assert_eq!(app.status_message.as_deref(), Some("Copied plan"));
    assert_eq!(take_test_clipboard_text().as_deref(), Some("Plan body"));
}

#[test]
fn plan_number_background_action_treats_opencode_view_as_covering_shell() {
    let (_tmp, root) = temp_git_root();
    let (mut app, tx, _logs, origin) = open_test_standalone_plan(root);
    plan_number_key(&mut app, &tx, '3');
    let pending = app.pending_plan_choice.clone().unwrap();
    assert_eq!(pending.choice, PlanChoice::AddDetails);
    app.focus_pane = FocusPane::Main;
    app.opencode_view = Some(crate::tui::opencode::View::Loading(uuid::Uuid::new_v4()));
    assert!(!app.plan_visible());
    app.service_pending_plan_choice(pending.deadline, &tx)
        .unwrap();
    assert!(app.pending_plan_choice.is_none());
    assert!(app.opencode_view.is_some());
    assert_eq!(app.focus_pane, FocusPane::Main);
    assert!(
        app.codex_session_tab_ref_by_id(origin)
            .unwrap()
            .proposal
            .as_ref()
            .unwrap()
            .dialog
            .is_none()
    );
}

#[test]
fn plan_number_ask_background_failures_keep_plan_retryable() {
    // Option validation failure leaves the plan unlinked and both choices available.
    let (_tmp, root) = temp_git_root();
    let (mut app, tx, _logs, origin) = open_test_ask_plan_for_background_clear(root.clone());
    plan_number_key(&mut app, &tx, '2');
    let pending = app.pending_plan_choice.clone().unwrap();
    assert_eq!(pending.choice, PlanChoice::ImplementClear);
    app.open_core_tab(MainView::Dashboard);
    let active = app.active_pane_tab_id();
    let tabs_before = app.tabs.len();
    let next_tab_id = app.next_tab_id;
    let tui_path = tui_config_path(&root);
    fs::create_dir_all(tui_path.parent().unwrap()).unwrap();
    fs::write(&tui_path, "{").unwrap();
    app.service_pending_plan_choice(pending.deadline, &tx)
        .unwrap();
    fs::remove_file(&tui_path).unwrap();
    assert!(app.pending_plan_choice.is_none());
    assert_eq!(app.active_pane_tab_id(), active);
    assert_eq!(app.tabs.len(), tabs_before);
    assert_eq!(app.next_tab_id, next_tab_id);
    assert!(app.error_message.is_some());
    let plan = app
        .codex_session_tab_ref_by_id(origin)
        .unwrap()
        .proposal
        .as_ref()
        .unwrap();
    assert!(plan.chat.is_none());
    assert_eq!(
        plan.dialog.as_ref().unwrap().selected,
        PlanChoice::ImplementClear
    );
    assert!(app.captured_chat_launches.as_ref().unwrap().is_empty());

    // Launch failure after the destination draft was created discards that draft.
    let (_tmp, root) = temp_git_root();
    let (mut app, tx, _logs, origin) = open_test_ask_plan_for_background_clear(root.clone());
    plan_number_key(&mut app, &tx, '2');
    let pending = app.pending_plan_choice.clone().unwrap();
    app.open_core_tab(MainView::Dashboard);
    let active = app.active_pane_tab_id();
    let tabs_before = app.tabs.len();
    let log_dir = forgra_root(&root).join(CODEX_SESSION_LOG_DIR);
    if log_dir.exists() {
        fs::remove_dir_all(&log_dir).unwrap();
    }
    fs::create_dir_all(log_dir.parent().unwrap()).unwrap();
    fs::write(&log_dir, b"blocked").unwrap();
    app.service_pending_plan_choice(pending.deadline, &tx)
        .unwrap();
    assert!(app.pending_plan_choice.is_none());
    assert_eq!(app.active_pane_tab_id(), active);
    assert_eq!(app.tabs.len(), tabs_before);
    assert!(app.error_message.is_some());
    let plan = app
        .codex_session_tab_ref_by_id(origin)
        .unwrap()
        .proposal
        .as_ref()
        .unwrap();
    assert!(plan.chat.is_none());
    assert_eq!(
        plan.dialog.as_ref().unwrap().selected,
        PlanChoice::ImplementClear
    );
    assert!(app.captured_chat_launches.as_ref().unwrap().is_empty());
}

#[tokio::test]
async fn plan_number_background_destination_import_preserves_selection_and_dialog() {
    let (_tmp, root) = temp_git_root();
    fs::write(root.join("proposal-test"), "").unwrap();
    let (mut app, tx, _logs) = test_app_with_channels(root.clone());
    app.captured_chat_launches = Some(Vec::new());
    app.open_chat_draft(InteractiveHarness::Codex, InteractivePreset::Plan, 0);
    let origin = app.active_pane_tab_id().unwrap();
    let session_id = app.codex_session_tab_ref_by_id(origin).unwrap().session_id;
    let paths = codex_session_log_paths(&root).unwrap();
    let mut launch = codex_launch_options("Plan this");
    launch.preset = InteractivePreset::Plan;
    let marker = encode_transcript_event(&launch_prompt_marker(1, &launch).unwrap()).unwrap();
    let reply = encode_transcript_event(
        &TranscriptEvent::tool_output(Some(PLAN_STREAM.into()), None, "Plan body")
            .with_item_id(Some("plan-revision-1".into())),
    )
    .unwrap();
    fs::write(&paths.markdown, marker + &reply).unwrap();
    let mut record =
        completed_plan_record(&root, &paths.markdown, InteractiveHarness::Codex, &launch);
    record.id = session_id;
    app.interactive_sessions.push(record);
    let tab = app.codex_session_tab_mut_by_id(origin).unwrap();
    tab.is_draft = false;
    tab.turn_generation = 1;
    tab.proposal = Some(super::super::shell::PlanProposal::new(
        1,
        "Plan body".into(),
    ));
    let entry = app.palette_entries("Review Proposed Plan").remove(0);
    app.execute_palette_entry(entry, &tx);
    let _ = render_to_text(&mut app, 110, 32);
    plan_number_key(&mut app, &tx, '5');
    let pending = app.pending_plan_choice.clone().unwrap();
    assert_eq!(pending.choice, PlanChoice::Destination);

    let mut blocked = queued_recent_task(&root, "blocked-quick", OffsetDateTime::UNIX_EPOCH);
    let blocked_id = blocked.metadata.id;
    let blocked_store = ArtifactStore::open(&root, blocked_id).unwrap();
    blocked_store
        .set_task_status(&mut blocked.metadata, TaskStatus::Blocked)
        .unwrap();
    let blocked_key = insert_scheduler_task(
        &mut app,
        &blocked,
        super::super::scheduler::ActiveTaskPhase::Queued,
    );
    let risk = queued_recent_task(
        &root,
        "limit-quick",
        OffsetDateTime::UNIX_EPOCH - time::Duration::seconds(1),
    );
    let risk_key = insert_scheduler_task(
        &mut app,
        &risk,
        super::super::scheduler::ActiveTaskPhase::Queued,
    );
    app.active_tasks
        .get_mut(&risk_key)
        .unwrap()
        .pending_limit_risk_confirmation = Some("risk".into());

    app.open_core_tab(MainView::Dashboard);
    app.selected_task_card = Some(TaskCardSelection::Active(blocked_key));
    app.command_palette = Some(CommandPalette {
        query: String::new(),
        selected: 0,
    });
    let active = app.active_pane_tab_id();
    let focus = app.focus_pane;
    app.service_pending_plan_choice(pending.deadline, &tx)
        .unwrap();
    assert!(app.pending_plan_choice.is_none());
    assert_eq!(app.active_pane_tab_id(), active);
    assert_eq!(app.focus_pane, focus);
    assert_eq!(
        app.selected_task_card,
        Some(TaskCardSelection::Active(blocked_key))
    );
    assert!(app.confirmation.is_none());
    assert!(app.command_palette.is_some());
    assert!(app.active_task_key_for_task_id(blocked_id).is_none());
    assert!(app.error_message.is_none(), "{:?}", app.error_message);
    let task_id = app
        .codex_session_tab_ref_by_id(origin)
        .unwrap()
        .proposal
        .as_ref()
        .unwrap()
        .task
        .expect("plan prepared task destination in background");
    assert!(
        app.recent_tasks
            .iter()
            .any(|run| run.metadata.id == task_id)
    );
}

#[test]
fn difficulty_profile_header_controls_center_and_shorten_without_io() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.composer.prompt = "keep this draft".to_owned();
    app.composer.cursor = app.composer.prompt.len();
    {
        let _guard = super::super::guarded_fs::forbid_io();
        for _ in 0..2 {
            let header = composer_header_line_text(&mut app, 260, 32);
            assert!(
                header.contains("Workflow: plan_implement_review"),
                "{header}"
            );
            assert_eq!(header.matches("[4 profiles]").count(), 2, "{header}");
            let implement_hit = profile_header_hit(
                &app,
                "implement",
                ComposerWorkflowProfileAction::OpenProfiles,
            );
            let review_hit =
                profile_header_hit(&app, "review", ComposerWorkflowProfileAction::OpenProfiles);
            assert_eq!(implement_hit.area.height, 1);
            assert_eq!(review_hit.area.height, 1);
            let implement_title = composer_workflow_title_hit(&app, "implement");
            let review_title = composer_workflow_title_hit(&app, "review");
            let implement_center = implement_hit.area.x + implement_hit.area.width / 2;
            let title_center = implement_title.area.x + implement_title.area.width / 2;
            assert!(implement_center.abs_diff(title_center) <= 1);
            let review_center = review_hit.area.x + review_hit.area.width / 2;
            let review_title_center = review_title.area.x + review_title.area.width / 2;
            assert!(review_center.abs_diff(review_title_center) <= 1);
            let target = composer_control_hit(&app, ComposerChip::Target);
            assert!(target.x_end < implement_hit.area.x);
            assert!(
                implement_hit
                    .area
                    .x
                    .saturating_add(implement_hit.area.width)
                    <= review_hit.area.x
            );
        }
    }
    {
        let _guard = super::super::guarded_fs::forbid_io();
        // Scroll Implement toward the workflow selector to exercise name truncation.
        app.composer.workflow_preview_scroll_x = 36;
        let header = composer_header_line_text(&mut app, 116, 24);
        assert!(header.contains('…'), "{header}");
        assert!(!header.contains("plan_implement_review"), "{header}");
        let target = composer_control_hit(&app, ComposerChip::Target);
        assert!(target.x_start <= target.x_end);
        app.handle_mouse_event(mouse(
            MouseEventKind::Down(MouseButton::Left),
            target.x_start,
            target.y,
        ));
        assert!(matches!(
            app.composer.popover,
            Some(ComposerPopover::Target { .. })
        ));
        app.handle_composer_popover_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
    }
    assert_eq!(app.composer.prompt, "keep this draft");
}

#[test]
fn difficulty_profile_header_falls_back_to_manual_label_and_keeps_title_menu() {
    use crate::task_options::RoleSelection;

    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.forgra_config.replan.minimum_difficulty = crate::harness_config::RefactorMinimum::High;
    let workflow = app.composer.workflow_id.clone();
    app.update_workflow_node_override(&workflow, "implement", |node| {
        node.role_selection = Some(RoleSelection::Manual);
        node.effort = Some("low".to_owned());
    });
    let mut fallback_width = None;
    for width in (16..=140).rev() {
        app.composer.workflow_preview_scroll_x = 45;
        render_to_text(&mut app, width, 24);
        let header = composer_header_line_text(&mut app, width, 24);
        if header.contains("Manual") && !header.contains("[Use profiles]") {
            fallback_width = Some(width);
            assert!(!header.contains("[Use profiles]"), "{width}: {header}");
            assert!(
                app.layout
                    .composer_workflow_profile_hits
                    .iter()
                    .all(|hit| hit.action != ComposerWorkflowProfileAction::RestoreProfiles),
                "{header}"
            );
            break;
        }
    }
    assert!(fallback_width.is_some(), "expected Manual-only fallback");
    let entries = format!(
        "{:?}",
        app.composer_workflow_title_menu_entries_for_step_id("implement")
    );
    assert!(entries.contains("Use profiles"), "{entries}");
    title_menu_action(&mut app, "implement", "Use profiles");
    assert_eq!(
        app.workflow_node_override(&workflow, "implement")
            .unwrap()
            .role_selection,
        Some(RoleSelection::ByDifficulty)
    );
}

#[test]
fn difficulty_profile_header_keeps_automatic_control_when_manual_uses_label_fallback() {
    use crate::task_options::RoleSelection;

    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    let workflow = app.composer.workflow_id.clone();
    app.update_workflow_node_override(&workflow, "implement", |node| {
        node.role_selection = Some(RoleSelection::Manual);
        node.effort = Some("low".to_owned());
    });
    // Exercise the narrow header independently of the expanded workflow diagram.
    use crate::tui::composer::{ComposerWorkflowHeaderGeometry, ComposerWorkflowHeaderNode};
    let composer = Rect::new(0, 0, 40, 1);
    let node = |x| {
        Some(ComposerWorkflowHeaderNode {
            content_start: x,
            content_center: x + 5,
            content_end: x + 10,
        })
    };
    let geometry = ComposerWorkflowHeaderGeometry {
        scroll_x: 0,
        preview_width: 40,
        implement: node(12),
        review: node(28),
    };
    let header = app
        .composer_workflow_header_line(composer, 0, &geometry)
        .to_string();
    assert!(header.contains("Manual"), "{header}");
    assert!(!header.contains("[Use profiles]"), "{header}");
    assert_eq!(
        header.matches("[4 profiles]").count(),
        1,
        "expected manual fallback to keep automatic profile control: {header}"
    );
    assert!(
        !app.layout
            .composer_workflow_profile_hits
            .iter()
            .any(|hit| hit.action == ComposerWorkflowProfileAction::RestoreProfiles),
        "{header}"
    );
    let review = profile_header_hit(&app, "review", ComposerWorkflowProfileAction::OpenProfiles);
    assert_eq!(
        review.area.width,
        UnicodeWidthStr::width("[4 profiles]") as u16
    );
    assert!(review.area.x >= composer.x, "{header}");
    assert!(
        review.area.x.saturating_add(review.area.width) <= composer.right(),
        "{header}"
    );
}

#[test]
fn difficulty_profile_dialog_auto_and_manual_states_close_without_changes() {
    use crate::task_options::RoleSelection;

    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    let workflow = app.composer.workflow_id.clone();
    app.composer.prompt = "dialog draft".to_owned();
    app.composer.cursor = app.composer.prompt.len();
    app.focus_pane = FocusPane::Composer;
    app.composer.focus = ComposerFocus::Implement;
    open_dialog_from_header(&mut app, "implement");
    {
        let _guard = super::super::guarded_fs::forbid_io();
        for _ in 0..2 {
            let text = render_to_text(&mut app, 120, 30);
            assert!(text.contains("Implement profiles"), "{text}");
            assert!(
                !text.contains("Plan difficulty selects one profile."),
                "{text}"
            );
            assert!(!text.contains("Missing score uses xHigh."), "{text}");
            assert!(text.contains("9–10"), "{text}");
            assert!(text.contains("7–8"), "{text}");
            assert!(text.contains("4–6"), "{text}");
            assert!(text.contains("1–3"), "{text}");
            assert!(!text.contains("Current manual:"), "{text}");
            assert!(
                !text.contains("Difficulty profiles are inactive."),
                "{text}"
            );
            assert!(!text.contains("[Close]"), "{text}");
            let dialog = app.layout.composer_workflow_profiles_dialog.unwrap();
            assert_eq!(dialog.height, 7, "{text}");
            let title = composer_workflow_title_hit(&app, "implement");
            assert!(dialog.y.saturating_add(dialog.height) <= title.area.y);
            let dialog_center = dialog.x.saturating_add(dialog.width / 2);
            let title_center = title.area.x.saturating_add(title.area.width / 2);
            assert!(dialog_center.abs_diff(title_center) <= 1);
        }
    }
    app.handle_key(
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.composer.popover.is_none());
    assert_eq!(app.composer.focus, ComposerFocus::Implement);
    assert_eq!(app.composer.prompt, "dialog draft");
    assert_eq!(app.composer.cursor, "dialog draft".len());

    app.composer.focus = ComposerFocus::Prompt;
    open_dialog_from_header(&mut app, "review");
    let text = render_to_text(&mut app, 120, 30);
    assert!(text.contains("Review profiles"), "{text}");
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.composer.popover.is_none());
    assert_eq!(app.composer.focus, ComposerFocus::Prompt);
    assert_eq!(app.composer.prompt, "dialog draft");

    app.update_workflow_node_override(&workflow, "implement", |node| {
        node.role_selection = Some(RoleSelection::Manual);
        node.effort = Some("low".to_owned());
    });
    app.composer.focus = ComposerFocus::Implement;
    open_dialog_from_header(&mut app, "implement");
    {
        let _guard = super::super::guarded_fs::forbid_io();
        let text = render_to_text(&mut app, 120, 30);
        assert!(!text.contains("Current manual:"), "{text}");
        assert!(
            !text
                .contains("Difficulty profiles are inactive. Choose Use profiles to restore them."),
            "{text}"
        );
        assert!(!text.contains("[Close]"), "{text}");
        assert!(text.contains("9–10"), "{text}");
        assert!(text.contains("1–3"), "{text}");
        assert_eq!(
            app.layout.composer_workflow_profiles_dialog.unwrap().height,
            7
        );
    }
    app.handle_key(
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.composer.popover.is_none());
    app.composer.focus = ComposerFocus::Implement;
    open_dialog_from_header(&mut app, "implement");
    let text = render_to_text(&mut app, 120, 30);
    assert!(text.contains("Implement profiles"), "{text}");
    let dialog = app.layout.composer_workflow_profiles_dialog.unwrap();
    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            dialog.x.saturating_add(1),
            dialog.y.saturating_add(1),
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(matches!(
        app.composer.popover,
        Some(ComposerPopover::WorkflowProfiles { .. })
    ));
    assert_eq!(app.composer.focus, ComposerFocus::Implement);
    assert_eq!(app.composer.prompt, "dialog draft");
    app.handle_composer_popover_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
    assert!(app.composer.popover.is_none());
    assert_eq!(app.composer.focus, ComposerFocus::Implement);

    open_dialog_from_header(&mut app, "implement");
    let main_content = app.layout.main_content.unwrap();
    let outside_x = main_content.x;
    let outside_y = main_content.y;
    let title_before = composer_workflow_title_hit(&app, "implement");
    let _ = title_before;
    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            outside_x,
            outside_y,
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.composer.popover.is_none());
    assert_eq!(app.composer.focus, ComposerFocus::Implement);
    assert_eq!(app.composer.prompt, "dialog draft");
}

#[test]
fn difficulty_profile_dialog_anchors_above_button_when_review_disabled() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.forgra_config.review.minimum_impact = ReviewMinimum::Disabled;

    render_to_text(&mut app, 260, 32);
    assert!(
        app.layout
            .composer_workflow_title_hits
            .iter()
            .all(|hit| hit.step_id != "review"),
        "disabled Review title must stay non-interactive"
    );
    let button = profile_header_hit(&app, "review", ComposerWorkflowProfileAction::OpenProfiles);
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        button.area.x,
        button.area.y,
    ));
    assert!(matches!(
        app.composer.popover,
        Some(ComposerPopover::WorkflowProfiles { ref step_id, .. }) if step_id == "review"
    ));

    {
        let _guard = super::super::guarded_fs::forbid_io();
        let mut previous_dialog = None;
        for _ in 0..2 {
            let text = render_to_text(&mut app, 260, 32);
            assert!(text.contains("Review profiles"), "{text}");
            let button =
                profile_header_hit(&app, "review", ComposerWorkflowProfileAction::OpenProfiles);
            let dialog = app.layout.composer_workflow_profiles_dialog.unwrap();
            assert_eq!(
                dialog.y.saturating_add(dialog.height),
                button.area.y,
                "dialog must sit immediately above its button: {dialog:?} vs {button:?}"
            );
            let button_center = button.area.x.saturating_add(button.area.width / 2);
            let expected_x = button_center
                .saturating_sub(dialog.width / 2)
                .clamp(0, 260u16.saturating_sub(dialog.width));
            assert_eq!(
                dialog.x, expected_x,
                "dialog must align horizontally with its button: {dialog:?} vs {button:?}"
            );
            assert!(dialog.x.saturating_add(dialog.width) <= 260);
            assert!(dialog.y.saturating_add(dialog.height) <= 32);
            if let Some(previous) = previous_dialog {
                assert_eq!(dialog, previous, "warm repaint must keep the dialog rect");
            }
            previous_dialog = Some(dialog);
        }
        let _ = render_to_text(&mut app, 50, 12);
        let dialog = app.layout.composer_workflow_profiles_dialog.unwrap();
        assert_eq!(
            dialog,
            centered_rect(dialog.width, dialog.height, Rect::new(0, 0, 50, 12)),
            "small terminal must retain the centered fallback"
        );
    }
    app.handle_composer_popover_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
    assert!(app.composer.popover.is_none());

    app.forgra_config.review.minimum_impact = ReviewMinimum::Medium;
    open_dialog_from_header(&mut app, "review");
    {
        let _guard = super::super::guarded_fs::forbid_io();
        for _ in 0..2 {
            let text = render_to_text(&mut app, 260, 32);
            assert!(text.contains("Review profiles"), "{text}");
            let dialog = app.layout.composer_workflow_profiles_dialog.unwrap();
            let title = composer_workflow_title_hit(&app, "review");
            assert!(
                dialog.y.saturating_add(dialog.height) <= title.area.y,
                "enabled dialog must stay above its title: {dialog:?} vs {title:?}"
            );
            let dialog_center = dialog.x.saturating_add(dialog.width / 2);
            let title_center = title.area.x.saturating_add(title.area.width / 2);
            assert!(dialog_center.abs_diff(title_center) <= 1);
        }
    }
    app.handle_composer_popover_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
    assert!(app.composer.popover.is_none());
}

#[test]
fn difficulty_profile_picker_hints_follow_automatic_mode_and_cancel_cleanly() {
    use crate::task_options::RoleSelection;

    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    let workflow = app.composer.workflow_id.clone();
    for (field, hint) in [
        (
            ComposerWorkflowField::Harness,
            "Choosing a provider switches Review to Manual.",
        ),
        (
            ComposerWorkflowField::Model,
            "Choosing a model switches Review to Manual.",
        ),
        (
            ComposerWorkflowField::Effort,
            "Choosing an effort switches Review to Manual.",
        ),
    ] {
        render_to_text(&mut app, 260, 32);
        let hit = composer_workflow_field_hit(&app, "review", field);
        app.handle_mouse_event(mouse(
            MouseEventKind::Down(MouseButton::Left),
            hit.area.x,
            hit.area.y,
        ));
        let text = render_to_text(&mut app, 260, 32);
        assert!(text.contains(hint), "{field:?}: {text}");
        app.handle_composer_popover_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(app.workflow_node_override(&workflow, "review").is_none());
        assert!(app.composer.popover.is_none());
    }
    render_to_text(&mut app, 260, 32);
    let hit = composer_workflow_field_hit(&app, "review", ComposerWorkflowField::Effort);
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        hit.area.x,
        hit.area.y,
    ));
    app.handle_composer_popover_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert_eq!(
        app.workflow_node_override(&workflow, "review")
            .unwrap()
            .role_selection,
        Some(RoleSelection::Manual)
    );
    render_to_text(&mut app, 260, 32);
    let hit = composer_workflow_field_hit(&app, "review", ComposerWorkflowField::Model);
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        hit.area.x,
        hit.area.y,
    ));
    let text = render_to_text(&mut app, 260, 32);
    assert!(
        !text.contains("Choosing a model switches Review to Manual."),
        "{text}"
    );
    app.handle_composer_popover_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
}

#[test]
fn difficulty_profile_tab_navigation_focuses_reveals_and_opens_titles() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.forgra_config.replan.minimum_difficulty = crate::harness_config::RefactorMinimum::High;
    app.composer.prompt = "navigate".to_owned();
    app.focus_pane = FocusPane::Composer;
    app.composer.focus = ComposerFocus::Prompt;
    let tab = KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE);
    let backtab = KeyEvent::new(KeyCode::BackTab, KeyModifiers::SHIFT);
    let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
    render_to_text(&mut app, 260, 32);
    app.handle_key(tab, &app_tx, &log_tx).unwrap();
    assert_eq!(app.composer.focus, ComposerFocus::Mode);
    app.handle_key(tab, &app_tx, &log_tx).unwrap();
    assert_eq!(app.composer.focus, ComposerFocus::Target);
    app.handle_key(tab, &app_tx, &log_tx).unwrap();
    assert_eq!(app.composer.focus, ComposerFocus::ReplanDifficulty);
    app.handle_key(tab, &app_tx, &log_tx).unwrap();
    assert_eq!(app.composer.focus, ComposerFocus::Implement);
    let buffer = render_to_buffer(&mut app, 260, 32);
    let title = composer_workflow_title_hit(&app, "implement");
    let title_cell = &buffer[(title.area.x, title.area.y)];
    assert_eq!(title_cell.fg, app.palette.accent);
    assert!(
        title_cell
            .modifier
            .contains(Modifier::BOLD | Modifier::UNDERLINED)
    );
    let control = profile_header_hit(
        &app,
        "implement",
        ComposerWorkflowProfileAction::OpenProfiles,
    );
    assert!(
        buffer[(control.area.x, control.area.y)]
            .modifier
            .contains(Modifier::UNDERLINED)
    );
    app.handle_key(enter, &app_tx, &log_tx).unwrap();
    assert!(matches!(
        app.composer.popover,
        Some(ComposerPopover::WorkflowTitleMenu { ref step_id, selected: 0 })
            if step_id == "implement"
    ));
    let text = render_to_text(&mut app, 260, 32);
    assert!(text.contains("View profiles"), "{text}");
    assert!(text.contains("Use manual settings"), "{text}");
    app.handle_key(enter, &app_tx, &log_tx).unwrap();
    assert!(matches!(
        app.composer.popover,
        Some(ComposerPopover::WorkflowProfiles { ref step_id, .. }) if step_id == "implement"
    ));
    app.handle_key(
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.composer.focus, ComposerFocus::Implement);
    assert_eq!(app.composer.prompt, "navigate");

    app.composer.focus = ComposerFocus::Prompt;
    let narrow = 64u16;
    render_to_text(&mut app, narrow, 26);
    let initially_visible = app
        .layout
        .composer_workflow_title_hits
        .iter()
        .any(|hit| hit.step_id == "review");
    assert!(!initially_visible, "review title should start offscreen");
    app.handle_key(backtab, &app_tx, &log_tx).unwrap();
    assert_eq!(app.composer.focus, ComposerFocus::Review);
    render_to_text(&mut app, narrow, 26);
    assert!(app.composer.workflow_preview_scroll_x > 0);
    let review_title = composer_workflow_title_hit(&app, "review");
    let review_buffer = render_to_buffer(&mut app, narrow, 26);
    assert!(
        review_buffer[(review_title.area.x, review_title.area.y)]
            .modifier
            .contains(Modifier::UNDERLINED)
    );
    app.handle_key(enter, &app_tx, &log_tx).unwrap();
    assert!(matches!(
        app.composer.popover,
        Some(ComposerPopover::WorkflowTitleMenu { ref step_id, .. }) if step_id == "review"
    ));
    app.handle_composer_popover_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
    let _guard = super::super::guarded_fs::forbid_io();
    for (step, focus) in [
        ("refactor", ComposerFocus::RefactorDifficulty),
        ("replan", ComposerFocus::ReplanDifficulty),
    ] {
        app.handle_key(backtab, &app_tx, &log_tx).unwrap();
        assert_eq!(app.composer.focus, focus);
        let buffer = render_to_buffer(&mut app, narrow, 26);
        let hit = composer_workflow_field_hit(&app, step, ComposerWorkflowField::Difficulty).area;
        assert_eq!(hit.width, 4);
        for x in hit.x..hit.right() {
            assert!(buffer[(x, hit.y)].modifier.contains(Modifier::UNDERLINED));
        }
        app.handle_key(enter, &app_tx, &log_tx).unwrap();
        assert!(matches!(
            app.composer.popover,
            Some(ComposerPopover::Difficulty(_))
        ));
        app.handle_composer_popover_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert_eq!(app.composer.focus, focus);
        if step == "refactor" {
            app.handle_key(backtab, &app_tx, &log_tx).unwrap();
        }
    }
    drop(_guard);

    app.composer.workflow_id = "ask".to_owned();
    app.composer.focus = ComposerFocus::Target;
    render_to_text(&mut app, 160, 28);
    assert!(
        composer_header_line_text(&mut app, 160, 28)
            .find("[4 profiles]")
            .is_none()
    );
    app.handle_key(tab, &app_tx, &log_tx).unwrap();
    assert_eq!(app.composer.focus, ComposerFocus::Prompt);
    app.handle_key(backtab, &app_tx, &log_tx).unwrap();
    assert_eq!(app.composer.focus, ComposerFocus::Target);

    app.composer.mode = ComposerMode::Interactive;
    app.composer.focus = ComposerFocus::Prompt;
    app.handle_key(tab, &app_tx, &log_tx).unwrap();
    assert_eq!(app.composer.focus, ComposerFocus::Mode);
    app.handle_key(tab, &app_tx, &log_tx).unwrap();
    assert_eq!(app.composer.focus, ComposerFocus::Target);
    app.handle_key(tab, &app_tx, &log_tx).unwrap();
    assert_eq!(app.composer.focus, ComposerFocus::Model);
}

#[test]
fn difficulty_profile_dialog_uses_target_catalog_collisions_and_stacked_rows() {
    use crate::task_options::RoleSelection;

    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let workflow = app.composer.workflow_id.clone();
    let config = crate::harness_config::parse_forgra_config(
        r#"{
            "roles": {
                "implement_xhigh": "p1",
                "implement_high": "p2",
                "implement_medium": "p3",
                "implement_low": "p4",
                "review": "p1"
            },
            "harness_profiles": {
                "p1": {"harness": "codex", "model": "gpt-6.2-sol", "effort": "high"},
                "p2": {"harness": "codex", "model": "opencode-go/glm-5.4", "effort": "medium"},
                "p3": {"harness": "codex", "model": "glm-5.4", "effort": "low"},
                "p4": {"harness": "codex", "model": "custom-super-long-model-name-for-wrapping-without-ellipsis", "effort": "xhigh"}
            }
        }"#,
    )
    .unwrap();
    let other = root.join("target-other");
    app.workflow_target_git_root = Some(other.clone());
    app.workflow_target_settings_cache = Some(CachedWorkflowTargetSettings {
        root: other,
        config,
        catalog: Default::default(),
    });
    app.update_workflow_node_override(&workflow, "implement", |node| {
        node.role_selection = Some(RoleSelection::Manual);
        node.effort = Some("low".to_owned());
        node.approval_policy = Some(ApprovalPolicy::Auto);
        node.codex_service_tier = Some(CodexServiceTierOverride::Fast);
        node.skill = Some(StepSkillOverride::Skill("grill-me".to_owned()));
        node.automation = Some(StepAutomationMode::Automatic);
    });
    let step = app
        .workflow_graph_for_id(&workflow)
        .unwrap()
        .step("implement")
        .unwrap()
        .clone();
    let comparison = app
        .workflow_preview_profiles(&workflow)
        .comparison_profiles(&step);
    assert_eq!(comparison.len(), 4);
    assert!(comparison.iter().all(|profile| {
        profile.approval_policy == Some(ApprovalPolicy::Auto)
            && profile.codex_service_tier == Some(CodexServiceTierOverride::Fast)
    }));
    open_dialog_from_header(&mut app, "implement");
    {
        let _guard = super::super::guarded_fs::forbid_io();
        let buffer = render_to_buffer(&mut app, 140, 34);
        let dialog = app.layout.composer_workflow_profiles_dialog.unwrap();
        assert_eq!(dialog.height, 7);
        let text = buffer_area_text(&buffer, dialog);
        assert!(!text.contains("Current manual:"), "{text}");
        assert!(
            !text.contains("Difficulty profiles are inactive."),
            "{text}"
        );
        assert!(!text.contains("[Close]"), "{text}");
        assert!(text.contains("opencode-go/glm-5.4"), "{text}");
        assert!(text.contains("glm-5.4"), "{text}");
        for expected in ["9–10", "7–8", "4–6", "1–3"] {
            assert!(text.contains(expected), "{expected}: {text}");
        }
        assert!(
            text.contains("custom-super-long-model-name-for-wrapping-without-ellipsis"),
            "{text}"
        );
        assert!(!text.contains('…'), "{text}");
    }
    app.handle_composer_popover_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
    let node = app.workflow_node_override(&workflow, "implement").unwrap();
    assert_eq!(node.approval_policy, Some(ApprovalPolicy::Auto));
    assert_eq!(
        node.codex_service_tier,
        Some(CodexServiceTierOverride::Fast)
    );
    assert_eq!(
        node.skill,
        Some(StepSkillOverride::Skill("grill-me".to_owned()))
    );
    assert_eq!(node.automation, Some(StepAutomationMode::Automatic));

    open_dialog_from_header(&mut app, "implement");
    {
        let _guard = super::super::guarded_fs::forbid_io();
        let buffer = render_to_buffer(&mut app, 60, 40);
        let dialog = app.layout.composer_workflow_profiles_dialog.unwrap();
        assert_eq!(dialog.width, 60);
        let text = buffer_area_text(&buffer, dialog);
        assert!(text.contains("Difficulty"), "{text}");
        assert!(text.contains("Provider"), "{text}");
        assert!(text.contains("Model"), "{text}");
        assert!(text.contains("Effort"), "{text}");
        assert!(!text.contains("Provider:"), "{text}");
        assert!(!text.contains('…'), "{text}");
        let model_values = table_column_values(
            &buffer,
            dialog,
            ["Difficulty", "Provider", "Model", "Effort"],
            2,
        );
        assert_eq!(model_values.len(), 4, "{text}");
        assert!(
            model_values
                .iter()
                .any(|value| value == "custom-super-long-model-name-for-wrapping-without-ellipsis"),
            "{model_values:?}: {text}"
        );
        assert!(dialog.height > 7, "{text}");
    }
    app.handle_composer_popover_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));

    open_dialog_from_header(&mut app, "implement");
    {
        let _guard = super::super::guarded_fs::forbid_io();
        let buffer = render_to_buffer(&mut app, 30, 40);
        let dialog = app.layout.composer_workflow_profiles_dialog.unwrap();
        assert_eq!(dialog.width, 30);
        let text = buffer_area_text(&buffer, dialog);
        assert!(text.contains("Provider:"), "{text}");
        assert!(text.contains("Model:"), "{text}");
        assert!(text.contains("Effort:"), "{text}");
        assert!(text.contains("9–10"), "{text}");
        assert!(!text.contains('…'), "{text}");
        let inner_text = buffer_area_text(&buffer, inset_rect(dialog, 1, 1));
        let compact: String = inner_text
            .chars()
            .filter(|ch| !ch.is_whitespace())
            .collect();
        assert!(
            compact.contains("custom-super-long-model-name-for-wrapping-without-ellipsis"),
            "{text}"
        );
    }
    app.handle_composer_popover_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));

    open_dialog_from_header(&mut app, "implement");
    {
        let _guard = super::super::guarded_fs::forbid_io();
        let before = render_to_text(&mut app, 40, 14);
        assert!(!before.contains("[Close]"), "{before}");
        let before_dialog = app.layout.composer_workflow_profiles_dialog.unwrap();
        let before_text = buffer_area_text(&render_to_buffer(&mut app, 40, 14), before_dialog);
        app.handle_composer_popover_key(KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE));
        app.handle_composer_popover_key(KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE));
        let after = render_to_text(&mut app, 40, 14);
        assert!(!after.contains("[Close]"), "{after}");
        let after_dialog = app.layout.composer_workflow_profiles_dialog.unwrap();
        let after_text = buffer_area_text(&render_to_buffer(&mut app, 40, 14), after_dialog);
        assert_ne!(before_text, after_text);
        assert!(matches!(
            app.composer.popover,
            Some(ComposerPopover::WorkflowProfiles { scroll, .. }) if scroll > 0
        ));
        app.handle_composer_popover_key(KeyEvent::new(KeyCode::End, KeyModifiers::NONE));
        let end = render_to_text(&mut app, 40, 14);
        assert!(!end.contains("[Close]"), "{end}");
        assert!(end.contains("Low") || end.contains("Effort"), "{end}");
    }
    app.handle_composer_popover_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
}

#[test]
fn difficulty_profile_dialog_shows_identical_rows_and_centers_on_small_terminal() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    let workflow = app.composer.workflow_id.clone();
    for role in [
        HarnessRole::ImplementXHigh,
        HarnessRole::ImplementHigh,
        HarnessRole::ImplementMedium,
        HarnessRole::ImplementLow,
    ] {
        app.forgra_config.roles.insert(role, "same".to_owned());
    }
    let mut profile = crate::harness_config::default_profile_for_role(HarnessRole::ImplementXHigh);
    profile.harness = HarnessKind::Codex;
    profile.model = Some("gpt-6.2-sol".to_owned());
    profile.effort = Some("high".to_owned());
    app.forgra_config
        .harness_profiles
        .insert("same".to_owned(), profile);
    open_dialog_from_header(&mut app, "implement");
    {
        let _guard = super::super::guarded_fs::forbid_io();
        let buffer = render_to_buffer(&mut app, 120, 30);
        let dialog = app.layout.composer_workflow_profiles_dialog.unwrap();
        assert_eq!(dialog.height, 7);
        let text = buffer_area_text(&buffer, dialog);
        assert!(text.matches("Sol 6.2").count() >= 4, "{text}");
        assert!(text.contains("9–10"), "{text}");
        assert!(text.contains("1–3"), "{text}");
        assert!(!text.contains("[Close]"), "{text}");
    }
    app.handle_composer_popover_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
    open_dialog_from_header(&mut app, "implement");
    {
        let _guard = super::super::guarded_fs::forbid_io();
        let _ = render_to_text(&mut app, 50, 12);
        let dialog = app.layout.composer_workflow_profiles_dialog.unwrap();
        assert_eq!(dialog.height, 7);
        let area = Rect::new(0, 0, 50, 12);
        assert_eq!(dialog, centered_rect(dialog.width, dialog.height, area));
        let text = render_to_text(&mut app, 50, 12);
        assert!(!text.contains("[Close]"), "{text}");
    }
    app.handle_composer_popover_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
    let _ = workflow;
}

#[test]
fn difficulty_profile_dialog_adapts_column_gaps_wraps_stacks_and_resizes() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    for role in [
        HarnessRole::ImplementXHigh,
        HarnessRole::ImplementHigh,
        HarnessRole::ImplementMedium,
        HarnessRole::ImplementLow,
    ] {
        app.forgra_config.roles.insert(role, "compact".to_owned());
    }
    let mut profile = crate::harness_config::default_profile_for_role(HarnessRole::ImplementXHigh);
    profile.harness = HarnessKind::Codex;
    profile.model = Some("custommodel".to_owned());
    profile.effort = Some("low".to_owned());
    app.forgra_config
        .harness_profiles
        .insert("compact".to_owned(), profile);
    app.composer.prompt = "adaptive draft".to_owned();
    app.composer.cursor = app.composer.prompt.len();
    app.focus_pane = FocusPane::Composer;
    app.composer.focus = ComposerFocus::Implement;
    open_dialog_from_header(&mut app, "implement");
    {
        let _guard = super::super::guarded_fs::forbid_io();
        let header_text = |buffer: &Buffer, dialog: Rect| {
            buffer_row_text(
                buffer,
                dialog.y.saturating_add(1),
                dialog.x.saturating_add(2),
                dialog.width.saturating_sub(4),
            )
        };
        for (width, gap) in [(48u16, 3usize), (45, 2), (42, 1)] {
            let buffer = render_to_buffer(&mut app, width, 20);
            let dialog = app.layout.composer_workflow_profiles_dialog.unwrap();
            assert_eq!(dialog.width, width);
            assert_eq!(dialog.height, 7, "{width}");
            let header = header_text(&buffer, dialog);
            assert!(
                header.contains(&format!("Difficulty{}Provider", " ".repeat(gap))),
                "{width}: {header:?}"
            );
            assert!(header.contains("Model"), "{header:?}");
            assert!(header.contains("Effort"), "{header:?}");
            let text = buffer_area_text(&buffer, dialog);
            assert!(text.contains("custommodel"), "{width}: {text}");
            assert!(!text.contains('…'), "{width}: {text}");
        }
        for width in [39u16, 36] {
            let buffer = render_to_buffer(&mut app, width, 24);
            let dialog = app.layout.composer_workflow_profiles_dialog.unwrap();
            assert_eq!(dialog.width, width);
            assert!(dialog.height > 7, "{width}");
            let text = buffer_area_text(&buffer, dialog);
            assert!(!text.contains("Provider:"), "{width}: {text}");
            assert!(!text.contains('…'), "{width}: {text}");
            let model_values = table_column_values(
                &buffer,
                dialog,
                ["Difficulty", "Provider", "Model", "Effort"],
                2,
            );
            assert_eq!(
                model_values,
                vec!["custommodel".to_owned(); 4],
                "{width}: {text}"
            );
            let header = header_text(&buffer, dialog);
            assert!(
                header.contains("Difficulty Provider"),
                "{width}: {header:?}"
            );
        }
        let buffer = render_to_buffer(&mut app, 30, 40);
        let dialog = app.layout.composer_workflow_profiles_dialog.unwrap();
        assert_eq!(dialog.width, 30);
        let text = buffer_area_text(&buffer, dialog);
        assert!(text.contains("Provider:"), "{text}");
        assert!(text.contains("Model:"), "{text}");
        assert!(text.contains("Effort:"), "{text}");
        assert!(text.contains("9–10"), "{text}");
        assert!(!text.contains("[Close]"), "{text}");
        assert_eq!(app.composer.prompt, "adaptive draft");

        let _ = render_to_text(&mut app, 40, 10);
        app.handle_composer_popover_key(KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE));
        let _ = render_to_text(&mut app, 40, 10);
        assert!(matches!(
            app.composer.popover,
            Some(ComposerPopover::WorkflowProfiles { scroll, .. }) if scroll > 0
        ));
        let _ = render_to_text(&mut app, 51, 20);
        assert!(matches!(
            app.composer.popover,
            Some(ComposerPopover::WorkflowProfiles { scroll: 0, .. })
        ));
        assert_eq!(
            app.layout.composer_workflow_profiles_dialog.unwrap().height,
            7
        );
    }
    app.handle_composer_popover_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
    assert!(app.composer.popover.is_none());
    assert_eq!(app.composer.focus, ComposerFocus::Implement);
    assert_eq!(app.composer.prompt, "adaptive draft");
    assert_eq!(app.composer.cursor, "adaptive draft".len());
}

#[test]
fn difficulty_profile_legacy_overrides_are_manual_restorable_and_remembered() {
    use crate::task_options::RoleSelection;

    let (_temp, root) = temp_root();
    write_tui_config(
        &root,
        r#"{
            "workflow_overrides": {
                "plan_implement_review": {
                    "implement": {
                        "harness": "codex",
                        "model": "gpt-6.2-sol",
                        "effort": "low",
                        "approval_policy": "auto",
                        "codex_service_tier": "fast"
                    },
                    "review": {"model": "gpt-6.3-astra"}
                }
            }
        }"#,
    );
    let mut app = test_app(root.clone());
    let workflow = app.composer.workflow_id.clone();
    let options = app.workflow_options(&workflow);
    assert!(
        options
            .harness_override_for_step("implement")
            .unwrap()
            .manual()
    );
    assert!(
        options
            .harness_override_for_step("review")
            .unwrap()
            .manual()
    );
    let header = composer_header_line_text(&mut app, 260, 32);
    assert_eq!(
        header.matches("Manual [Use profiles]").count(),
        2,
        "{header}"
    );
    let entries = format!(
        "{:?}",
        app.composer_workflow_title_menu_entries_for_step_id("implement")
    );
    assert!(entries.contains("View profiles"), "{entries}");
    assert!(entries.contains("Use profiles"), "{entries}");
    assert!(!entries.contains("Use manual settings"), "{entries}");

    app.focus_pane = FocusPane::Composer;
    app.composer.focus = ComposerFocus::Implement;
    title_menu_action(&mut app, "implement", "View profiles");
    assert!(matches!(
        app.composer.popover,
        Some(ComposerPopover::WorkflowProfiles { ref step_id, .. }) if step_id == "implement"
    ));
    {
        let _guard = super::super::guarded_fs::forbid_io();
        let text = render_to_text(&mut app, 120, 30);
        assert!(!text.contains("Current manual:"), "{text}");
        assert!(
            !text
                .contains("Difficulty profiles are inactive. Choose Use profiles to restore them."),
            "{text}"
        );
        assert!(!text.contains("[Close]"), "{text}");
        assert!(text.contains("Implement profiles"), "{text}");
        assert!(text.contains("7–8"), "{text}");
        assert!(text.contains("1–3"), "{text}");
        assert_eq!(
            app.layout.composer_workflow_profiles_dialog.unwrap().height,
            7
        );
    }
    app.handle_composer_popover_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
    assert_eq!(app.composer.focus, ComposerFocus::Implement);

    title_menu_action(&mut app, "implement", "Use profiles");
    assert_eq!(
        app.workflow_node_override(&workflow, "implement")
            .unwrap()
            .role_selection,
        Some(RoleSelection::ByDifficulty)
    );
    let saved: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(tui_config_path(&root)).unwrap()).unwrap();
    assert_eq!(
        saved["workflow_overrides"]["plan_implement_review"]["implement"]["role_selection"],
        json!("by_difficulty")
    );
    assert_eq!(
        saved["workflow_overrides"]["plan_implement_review"]["implement"]["model"],
        json!("gpt-6.2-sol")
    );
    assert_eq!(
        saved["workflow_overrides"]["plan_implement_review"]["implement"]["effort"],
        json!("low")
    );
    assert!(
        saved["workflow_overrides"]["plan_implement_review"]["review"]
            .get("role_selection")
            .is_none()
    );
    assert!(app.workflow_node_override(&workflow, "review").is_some());
    let header = composer_header_line_text(&mut app, 260, 32);
    assert_eq!(header.matches("[4 profiles]").count(), 1, "{header}");
    assert!(header.contains("Manual [Use profiles]"), "{header}");

    let step = app
        .workflow_graph_for_id(&workflow)
        .unwrap()
        .step("implement")
        .unwrap()
        .clone();
    title_menu_action(&mut app, "implement", "Use manual settings");
    let profile = app.effective_workflow_step_profile(&workflow, &step);
    assert_eq!(profile.model.as_deref(), Some("gpt-6.2-sol"));
    assert_eq!(profile.effort.as_deref(), Some("low"));

    render_to_text(&mut app, 260, 32);
    let restore = profile_header_hit(
        &app,
        "review",
        ComposerWorkflowProfileAction::RestoreProfiles,
    );
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        restore.area.x,
        restore.area.y,
    ));
    let review = app.workflow_node_override(&workflow, "review").unwrap();
    assert_eq!(review.role_selection, Some(RoleSelection::ByDifficulty));
    assert_eq!(review.model.as_deref(), Some("gpt-6.3-astra"));
    let review_step = app
        .workflow_graph_for_id(&workflow)
        .unwrap()
        .step("review")
        .unwrap()
        .clone();
    title_menu_action(&mut app, "review", "Use manual settings");
    let review_profile = app.effective_workflow_step_profile(&workflow, &review_step);
    assert_eq!(review_profile.model.as_deref(), Some("gpt-6.3-astra"));
}

#[test]
fn difficulty_profile_typing_dialog_and_navigation_are_cold_warm_disk_free() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.forgra_config.replan.minimum_difficulty = crate::harness_config::RefactorMinimum::High;
    app.focus_pane = FocusPane::Composer;
    app.composer.focus = ComposerFocus::Prompt;
    let _guard = super::super::guarded_fs::forbid_io();
    for _ in 0..2 {
        app.handle_key(
            KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
        for _ in 0..2 {
            let text = render_to_text(&mut app, 120, 30);
            assert!(text.contains("[4 profiles]"), "{text}");
            assert!(text.contains("PLAN"), "{text}");
        }
        let open = profile_header_hit(
            &app,
            "implement",
            ComposerWorkflowProfileAction::OpenProfiles,
        );
        app.handle_mouse_event_with_channels(
            mouse(
                MouseEventKind::Down(MouseButton::Left),
                open.area.x,
                open.area.y,
            ),
            &app_tx,
            &log_tx,
        )
        .unwrap();
        for _ in 0..2 {
            let text = render_to_text(&mut app, 120, 30);
            assert!(text.contains("Implement profiles"), "{text}");
            assert!(
                !text.contains("Plan difficulty selects one profile."),
                "{text}"
            );
            assert!(!text.contains("[Close]"), "{text}");
            assert_eq!(
                app.layout.composer_workflow_profiles_dialog.unwrap().height,
                7
            );
        }
        app.handle_composer_popover_key(KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE));
        let _ = render_to_text(&mut app, 120, 30);
        app.handle_key(
            KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
        assert!(app.composer.popover.is_none());
        for focus in [
            ComposerFocus::Mode,
            ComposerFocus::Target,
            ComposerFocus::ReplanDifficulty,
            ComposerFocus::Implement,
        ] {
            app.handle_key(
                KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE),
                &app_tx,
                &log_tx,
            )
            .unwrap();
            assert_eq!(app.composer.focus, focus);
        }
        for _ in 0..2 {
            let _ = render_to_text(&mut app, 120, 30);
        }
        app.handle_key(
            KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
        assert!(matches!(
            app.composer.popover,
            Some(ComposerPopover::WorkflowTitleMenu { .. })
        ));
        app.handle_composer_popover_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        app.composer.focus = ComposerFocus::Prompt;
    }
    assert_eq!(app.composer.prompt, "aa");
}

#[test]
fn difficulty_profile_header_lays_out_scrolls_resizes_and_icon_modes() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    for mode in [IconMode::Ascii, IconMode::Unicode, IconMode::Nerd] {
        app.icon_mode = mode;
        for width in [260u16, 160, 116, 90, 70, 50, 40, 30] {
            let _ = render_to_text(&mut app, width, 28);
            let composer = app.layout.composer.unwrap();
            assert_eq!(composer.height, COMPOSER_WORKFLOW_HEIGHT);
            let toggle = app.layout.composer_toggle.unwrap();
            let header = Rect::new(
                composer.x,
                composer.y,
                composer.width.saturating_sub(toggle.width),
                1,
            );
            let target = composer_control_hit(&app, ComposerChip::Target);
            assert!(target.x_start >= header.x);
            assert!(target.x_end < header.right());
            let buffer = render_to_buffer(&mut app, width, 28);
            let hits = app.layout.composer_workflow_profile_hits.clone();
            let mut previous_end = None;
            for hit in &hits {
                assert_eq!(hit.area.y, composer.y);
                assert!(hit.area.x >= header.x);
                assert!(
                    hit.area.x.saturating_add(hit.area.width) <= header.right(),
                    "{mode:?} {width}: {hit:?} {header:?}"
                );
                assert!(hit.area.x > target.x_end);
                if let Some(previous_end) = previous_end {
                    assert!(hit.area.x > previous_end);
                }
                previous_end = Some(hit.area.x.saturating_add(hit.area.width).saturating_sub(1));
                let label = match hit.action {
                    ComposerWorkflowProfileAction::OpenProfiles => "[4 profiles]",
                    ComposerWorkflowProfileAction::RestoreProfiles => "[Use profiles]",
                };
                assert_eq!(
                    buffer_row_text(&buffer, hit.area.y, hit.area.x, hit.area.width),
                    label
                );
            }
            let header_text = buffer_row_text(&buffer, composer.y, composer.x, composer.width);
            assert_eq!(
                header_text.matches("[4 profiles]").count(),
                hits.iter()
                    .filter(|hit| hit.action == ComposerWorkflowProfileAction::OpenProfiles)
                    .count(),
                "{mode:?} {width}: {header_text}"
            );
        }
    }
    app.icon_mode = IconMode::Unicode;
    let width = 70u16;
    let _ = render_to_text(&mut app, width, 28);
    assert!(
        !app.layout
            .composer_workflow_profile_hits
            .iter()
            .any(|hit| hit.step_id == "review")
    );
    let preview = app.layout.composer_workflow_preview_area.unwrap();
    for _ in 0..30 {
        app.handle_mouse_event(mouse(MouseEventKind::ScrollDown, preview.x, preview.y));
    }
    let _ = render_to_text(&mut app, width, 28);
    assert!(app.composer.workflow_preview_scroll_x > 0);
    let review = profile_header_hit(&app, "review", ComposerWorkflowProfileAction::OpenProfiles);
    let composer = app.layout.composer.unwrap();
    let toggle = app.layout.composer_toggle.unwrap();
    let header = Rect::new(
        composer.x,
        composer.y,
        composer.width.saturating_sub(toggle.width),
        1,
    );
    assert!(review.area.x >= header.x);
    assert!(review.area.x.saturating_add(review.area.width) <= header.right());
    let _ = render_to_text(&mut app, 260, 32);
    assert_eq!(app.composer.workflow_preview_scroll_x, 0);
    let implement = profile_header_hit(
        &app,
        "implement",
        ComposerWorkflowProfileAction::OpenProfiles,
    );
    let review = profile_header_hit(&app, "review", ComposerWorkflowProfileAction::OpenProfiles);
    assert!(implement.area.x.saturating_add(implement.area.width) <= review.area.x);
}

fn difficulty_profile_test_profile(
    harness: HarnessKind,
    model: Option<&str>,
    effort: Option<&str>,
) -> HarnessProfile {
    HarnessProfile {
        opencode_agent: None,
        harness,
        model: model.map(str::to_owned),
        effort: effort.map(str::to_owned),
        codex_service_tier: None,
        codex_sandbox: None,
        approval_policy: None,
    }
}

fn difficulty_profile_roles(step_id: &str) -> [HarnessRole; 4] {
    match step_id {
        "implement" => [
            HarnessRole::ImplementXHigh,
            HarnessRole::ImplementHigh,
            HarnessRole::ImplementMedium,
            HarnessRole::ImplementLow,
        ],
        "review" => [
            HarnessRole::ReviewXHigh,
            HarnessRole::ReviewHigh,
            HarnessRole::ReviewMedium,
            HarnessRole::ReviewLow,
        ],
        _ => panic!("not a difficulty step: {step_id}"),
    }
}

fn set_difficulty_profile_fixture(app: &mut TuiApp, step_id: &str, profiles: [HarnessProfile; 4]) {
    for (index, (role, profile)) in difficulty_profile_roles(step_id)
        .into_iter()
        .zip(profiles)
        .enumerate()
    {
        let name = format!("difficulty-fixture-{step_id}-{index}");
        app.forgra_config
            .harness_profiles
            .insert(name.clone(), profile);
        app.forgra_config.roles.insert(role, name);
    }
}

fn assert_difficulty_profile_dialog_labels(
    app: &mut TuiApp,
    step_id: &str,
    providers: [&str; 4],
    models: [&str; 4],
    efforts: [&str; 4],
) {
    open_dialog_from_header(app, step_id);
    {
        let _guard = super::super::guarded_fs::forbid_io();
        for width in [140u16, 28] {
            for _ in 0..2 {
                let buffer = render_to_buffer(app, width, 40);
                let dialog = app
                    .layout
                    .composer_workflow_profiles_dialog
                    .expect("profiles dialog");
                let text = buffer_area_text(&buffer, dialog);
                assert!(!text.contains("[Close]"), "{step_id} {width}: {text}");
                assert!(
                    !text.contains("Current manual:"),
                    "{step_id} {width}: {text}"
                );
                if width == 140 {
                    assert_eq!(dialog.height, 7, "{step_id}: {text}");
                    assert_eq!(
                        table_column_values(
                            &buffer,
                            dialog,
                            ["Difficulty", "Provider", "Model", "Effort"],
                            1
                        ),
                        providers.map(str::to_owned).to_vec(),
                        "{step_id}: {text}"
                    );
                    assert_eq!(
                        table_column_values(
                            &buffer,
                            dialog,
                            ["Difficulty", "Provider", "Model", "Effort"],
                            2
                        ),
                        models.map(str::to_owned).to_vec(),
                        "{step_id}: {text}"
                    );
                    assert_eq!(
                        table_column_values(
                            &buffer,
                            dialog,
                            ["Difficulty", "Provider", "Model", "Effort"],
                            3
                        ),
                        efforts.map(str::to_owned).to_vec(),
                        "{step_id}: {text}"
                    );
                } else {
                    assert!(dialog.height > 7, "{step_id}: {text}");
                    for ((provider, model), effort) in
                        providers.into_iter().zip(models).zip(efforts)
                    {
                        assert!(
                            text.contains(&format!("Provider: {provider}")),
                            "{step_id}: {text}"
                        );
                        assert!(
                            text.contains(&format!("Model: {model}")),
                            "{step_id}: {text}"
                        );
                        assert!(
                            text.contains(&format!("Effort: {effort}")),
                            "{step_id}: {text}"
                        );
                    }
                }
            }
        }
    }
    app.handle_composer_popover_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
    assert!(app.composer.popover.is_none());
}

#[test]
fn difficulty_profile_muse_preset_labels_cover_combinations_modes_and_layouts() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    let workflow = app.composer.workflow_id.clone();
    let combinations = [
        (None, None, "muse-ember-1.1", "Max"),
        (Some("muse-ember-1.1"), None, "muse-ember-1.1", "Auto"),
        (None, Some("high"), "muse-ember-1.1", "High"),
        (
            Some("muse-ember-1.1"),
            Some("high"),
            "muse-ember-1.1",
            "High",
        ),
        (Some("   "), Some("\t "), "Auto", "Auto"),
    ];

    for manual in [false, true] {
        if manual {
            for step_id in ["implement", "review"] {
                app.update_workflow_node_override(&workflow, step_id, |node| {
                    node.role_selection = Some(crate::task_options::RoleSelection::Manual);
                });
            }
        }
        for (configured_model, configured_effort, expected_model, expected_effort) in combinations {
            let profile = difficulty_profile_test_profile(
                HarnessKind::Muse,
                configured_model,
                configured_effort,
            );
            for step_id in ["implement", "review"] {
                set_difficulty_profile_fixture(
                    &mut app,
                    step_id,
                    std::array::from_fn(|_| profile.clone()),
                );
            }
            for step_id in ["implement", "review"] {
                assert_difficulty_profile_dialog_labels(
                    &mut app,
                    step_id,
                    ["Muse"; 4],
                    [expected_model; 4],
                    [expected_effort; 4],
                );
            }
        }
    }
}

#[test]
fn difficulty_profile_mixed_providers_preserve_default_and_explicit_labels() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    let workflow = app.composer.workflow_id.clone();
    let mixed = [
        difficulty_profile_test_profile(HarnessKind::Muse, None, None),
        difficulty_profile_test_profile(HarnessKind::Antigravity, Some("Gemini Carbon"), None),
        difficulty_profile_test_profile(
            HarnessKind::OpenCode,
            Some("opencode-go/gpt-6.2-sol"),
            None,
        ),
        difficulty_profile_test_profile(HarnessKind::Codex, Some("gpt-6.2-sol"), Some("high")),
    ];
    for step_id in ["implement", "review"] {
        set_difficulty_profile_fixture(&mut app, step_id, mixed.clone());
    }
    for manual in [false, true] {
        if manual {
            for step_id in ["implement", "review"] {
                app.update_workflow_node_override(&workflow, step_id, |node| {
                    node.role_selection = Some(crate::task_options::RoleSelection::Manual);
                });
            }
        }
        for step_id in ["implement", "review"] {
            assert_difficulty_profile_dialog_labels(
                &mut app,
                step_id,
                ["Muse", "Antigravity", "OpenCode", "Codex"],
                ["muse-ember-1.1", "Carbon", "gpt-6.2-sol", "Sol 6.2"],
                ["Max", "Auto", "Default", "High"],
            );
        }
    }
}

#[test]
fn opencode_chat_foreground_plan_waits_for_consent() -> anyhow::Result<()> {
    for choice in ['1', '2'] {
        let (_temp, root) = temp_git_root();
        let (mut app, tx, logs, id) =
            open_test_plan_for(root.clone(), InteractiveHarness::OpenCode);
        let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
        plan_number_key(&mut app, &tx, choice);
        if let Some(pending) = app.pending_plan_choice.clone() {
            app.service_pending_plan_choice(pending.deadline, &tx)?;
        }
        assert!(render_to_text(&mut app, 150, 40).contains("OpenCode Repository Trust"));
        assert!(
            app.codex_session_tab_ref_by_id(id)
                .unwrap()
                .proposal
                .is_some()
        );
        assert!(app.captured_chat_launches.as_ref().unwrap().is_empty());
        app.handle_key(key(KeyCode::Down), &tx, &logs)?;
        app.handle_key(key(KeyCode::Enter), &tx, &logs)?;
        let launches = app.captured_chat_launches.unwrap();
        assert_eq!(launches.len(), 1, "{:?}", app.error_message);
        assert_eq!(launches[0].prompt.contains("Plan body"), choice == '2');
        assert!(crate::opencode_trust::repo_is_trusted(&root));
    }
    Ok(())
}
