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

    if body.dialog_area.y == card.area.bottom() + 2 {
        assert_dashboard_connector_below(&buffer, card.area, "↑│");
    } else {
        // The anchored placement may sit beside the card when that keeps
        // the dialog closer to the terminal center; it must still butt
        // against the card with the two-cell connector gap.
        assert_eq!(body.dialog_area.x, card.area.right() + 2);
        assert!(body.dialog_area.y <= card.area.bottom());
        assert!(card.area.y <= body.dialog_area.bottom());
        let mid_y = card.area.y + card.area.height / 2;
        let connector_y = mid_y.clamp(body.dialog_area.y, body.dialog_area.bottom() - 1);
        assert_eq!(buffer[(card.area.right(), connector_y)].symbol(), "←");
    }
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
fn plan_approval_shows_classification_disabled_with_fallback_forecast() {
    use crate::artifacts::{ModelSelection, SelectionOrigin};
    use crate::workflows::types::HarnessRole;

    let (_temp, root) = temp_root();
    let mut run = waiting_question_task_with_id(
        &root,
        None,
        "plan_implement_review",
        "approval",
        "Continue?",
        UserQuestionPresentation::PlanApproval {
            plan_step: "plan".to_owned(),
        },
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    let selection = |step: &str, role: HarnessRole| ModelSelection {
        step: step.to_owned(),
        role: Some(role),
        plan: Some(1),
        difficulty: None,
        manual: false,
        harness: HarnessKind::Codex,
        model: Some("gpt-6.3-astra".to_owned()),
        effort: Some("high".to_owned()),
        provider_origin: SelectionOrigin::Profile,
        model_origin: SelectionOrigin::Profile,
        effort_origin: SelectionOrigin::Profile,
        fallback: None,
        rework: None,
        disabled: false,
    };
    let store = ArtifactStore::open(&root, run.metadata.id).unwrap();
    let mut metadata = store.read_metadata().unwrap();
    let mut options = crate::task_options::TaskOptions::default();
    options.plan_classification_enabled = false;
    metadata.runtime_options = Some(options);
    let execution = metadata
        .step_executions
        .iter_mut()
        .find(|execution| execution.step_id == "plan")
        .expect("plan execution");
    execution.difficulty = None;
    execution.forecast = vec![
        selection("implement", HarnessRole::ImplementXHigh),
        selection("review", HarnessRole::ReviewXHigh),
    ];
    store.replace_metadata(&metadata).unwrap();
    run.metadata = metadata;

    let mut app = test_app(root);
    app.recent_tasks = vec![run.clone()];
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
    let buffer = render_to_buffer(&mut app, 200, 48);
    assert!(app.pending_user_question_dialog().is_some());
    assert!(
        app.user_question_state
            .as_ref()
            .expect("question state")
            .plan_reading
            .expanded
    );
    let text = buffer_to_text(&buffer);
    assert!(text.contains("Plan classification disabled."), "{text}");
    assert!(text.contains("9–10 fallback"), "{text}");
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
