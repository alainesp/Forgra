use super::*;

#[test]
fn waiting_failed_tests_checkpoint_renders_structured_tests_dialog() {
    let (_temp, root) = temp_root();
    let run = waiting_tests_checkpoint_task(&root, "tests");
    let (mut app, _tx, _logs) = test_app_with_channels(root);
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
    let _guard = crate::tui::guarded_fs::forbid_io();
    for (height, expected) in [(80, 108), (80, 108), (34, 39), (80, 108)] {
        let text = render_to_text(&mut app, 120, height);
        assert_structured_tests_checkpoint(&text, "Tests");
        let popup = app.layout.approval_body_hit.as_ref().unwrap().dialog_area;
        assert_eq!((popup.width, popup.height), (expected, 10));
    }
    for button in [
        ApprovalButton::Continue,
        ApprovalButton::Retry,
        ApprovalButton::Block,
    ] {
        let area = approval_button_hit(&app, button).area;
        let popup = app.layout.approval_body_hit.as_ref().unwrap().dialog_area;
        assert!(area.width > 0);
        assert_eq!(area.intersection(popup), area);
    }
}

#[test]
fn plan_subtasks_failed_tests_offer_retry_and_stop_without_io() {
    let (_temp, root) = temp_root();
    let mut run = waiting_tests_checkpoint_task(&root, "tests");
    run.metadata.parent_subtask = Some(TaskParentSubtask {
        parent_task_id: uuid::Uuid::new_v4(),
        index: 1,
        total: 2,
        title: "First".into(),
        previous_sibling_id: None,
        workflow: Some(crate::artifacts::PlanMember {
            outcome: "1".into(),
            generation: 1,
            completion: None,
            retry_input: None,
            superseded_through: 0,
            inherited_digest: None,
            refreshed_digest: None,
            review_override: None,
        }),
    });
    let (mut app, tx, logs) = test_app_with_channels(root);
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
    app.recent_tasks = vec![run];
    project_fixture_tasks(&mut app);
    let _guard = crate::tui::guarded_fs::forbid_io();
    for width in [120, 100] {
        let text = render_to_text(&mut app, width, 34);
        assert!(!text.contains("[ Continue ]"), "{text}");
        approval_button_hit(&app, ApprovalButton::Retry);
        approval_button_hit(&app, ApprovalButton::Block);
        app.handle_key(
            KeyEvent::new(KeyCode::Char('c'), KeyModifiers::NONE),
            &tx,
            &logs,
        )
        .unwrap();
        assert!(app.pending_user_question_dialog().is_some());
    }
}
