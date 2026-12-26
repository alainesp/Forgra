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

#[test]
fn automatic_tests_rework_limit_notice_survives_reopen_and_renders_without_io() {
    let (_temp, root) = temp_root();
    let run = waiting_tests_checkpoint_task(&root, "tests");
    let store = ArtifactStore::find_from(&root, run.metadata.id).unwrap();
    let notice = crate::task_tests::AUTOMATIC_TEST_REWORK_PAUSED_NOTICE;
    let question_path = store.question_path("tests");
    let mut question: serde_json::Value = read_json(&question_path).unwrap();
    let base = question["question"].as_str().unwrap().to_owned();
    question["question"] = json!(format!(
        "{base}\n\n{notice}\n\nDelivery will rerun `cargo test`."
    ));
    write_json(&question_path, &question).unwrap();

    let mut dimensions = None;
    for _ in 0..2 {
        let (mut app, _tx, _logs) = test_app_with_channels(root.clone());
        app.max_active_tasks = 0;
        app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
        let _guard = crate::tui::guarded_fs::forbid_io();
        for _ in 0..2 {
            let text = render_to_text(&mut app, 120, 34);
            assert_structured_tests_checkpoint(&text, "Tests");
            assert!(text.contains(notice), "{text}");
            let popup = app.layout.approval_body_hit.as_ref().unwrap().dialog_area;
            assert!(popup.width > 39, "{popup:?}");
            assert!(popup.height > 10, "{popup:?}");
            match dimensions {
                Some(expected) => assert_eq!((popup.width, popup.height), expected),
                None => dimensions = Some((popup.width, popup.height)),
            }
            for button in [
                ApprovalButton::Continue,
                ApprovalButton::Retry,
                ApprovalButton::Block,
            ] {
                let area = approval_button_hit(&app, button).area;
                assert!(area.width > 0);
                assert_eq!(area.intersection(popup), area);
            }
        }
    }

    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.max_active_tasks = 0;
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
    let text = render_to_text(&mut app, 120, 34);
    assert!(text.contains(notice), "{text}");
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
    let metadata = store.read_metadata().unwrap();
    assert_eq!(metadata.status, TaskStatus::Queued);
    assert!(!store.question_path("tests").exists());
}

#[test]
fn restored_blocked_tests_checkpoint_without_question_payload_matches_waiting_dialog() {
    let (_temp, root) = temp_root();
    let run = reworkable_tests_blocked_task(&root);
    write_json(step_artifact_path(&run, "tests"), &failed_tests_result()).unwrap();
    let store = ArtifactStore::find_from(&root, run.metadata.id).unwrap();
    store.remove_question("tests").unwrap();
    let run = RecentTask {
        task_dir: store.root().to_path_buf(),
        metadata: store.read_metadata().unwrap(),
    };
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.recent_tasks = vec![run.clone()];
    let selection = TaskCardSelection::Recent(run.metadata.id);
    app.selected_task_card = Some(selection);
    click_dashboard_resume(&mut app, selection, &app_tx, &log_tx);
    assert_structured_tests_checkpoint(&render_to_text(&mut app, 120, 34), "Tests");
    let popup = app.layout.approval_body_hit.as_ref().unwrap().dialog_area;
    assert_eq!(popup.width, 39);
    app.handle_key(
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.pending_user_question_dialog().is_none());
    click_dashboard_resume(&mut app, selection, &app_tx, &log_tx);
    assert_structured_tests_checkpoint(&render_to_text(&mut app, 120, 34), "Tests");
}

#[test]
fn unavailable_tests_checkpoint_shows_result_unavailable_instead_of_raw_json() {
    for (name, content) in [("invalid", Some("{ malformed")), ("missing", None)] {
        let (_temp, root) = temp_root();
        let run = waiting_tests_checkpoint_task(&root, "tests");
        let (mut app, _, _) = test_app_with_channels(root.clone());
        app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
        let path = step_artifact_path(&run, "tests");
        if let Some(content) = content {
            fs::write(&path, content).unwrap();
        } else {
            fs::remove_file(&path).unwrap();
        }
        project_fixture_tasks(&mut app);
        let text = render_to_text(&mut app, 120, 34);
        assert!(text.contains("Tests"), "{name}: {text}");
        assert!(text.contains("Result unavailable."), "{name}: {text}");
        assert!(!text.contains("Workflow Checkpoint"), "{name}: {text}");
        assert!(!text.contains("\"passed\""), "{name}: {text}");
        assert!(text.contains("[ Continue ]"), "{name}: {text}");
        assert!(text.contains("[ Retry ]"), "{name}: {text}");
        assert!(text.contains("[ Stop ]"), "{name}: {text}");
        drop(app);

        let preview = CompletionResultDialog::for_step(
            &run,
            "tests",
            run.metadata.latest_step_execution("tests"),
            None,
        );
        let (mut preview_app, _, _) = test_app_with_channels(root);
        preview_app.show_step_preview(preview);
        let preview_text = render_to_text(&mut preview_app, 120, 34);
        assert!(
            preview_text.contains("Result unavailable."),
            "{name}: {preview_text}"
        );
        assert!(
            !preview_text.contains("\"passed\""),
            "{name}: {preview_text}"
        );
    }
}

#[test]
fn structured_tests_checkpoint_continue_retry_and_stop_keep_action_paths() {
    let (_continue_temp, continue_root) = temp_root();
    let (continue_run, continue_store) = waiting_reworkable_tests_checkpoint(&continue_root);
    let (mut app, app_tx, log_tx) = test_app_with_channels(continue_root);
    app.max_active_tasks = 0;
    app.selected_task_card = Some(TaskCardSelection::Recent(continue_run.metadata.id));
    let initial = render_to_text(&mut app, 120, 34);
    assert!(initial.contains("Tests"), "{initial}");
    assert!(!initial.contains("Workflow Checkpoint"), "{initial}");
    assert!(initial.contains("Failed (exit 1)"), "{initial}");
    assert!(initial.contains("cargo fmt --check"), "{initial}");
    assert!(!initial.contains("fmt stdout"), "{initial}");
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
    assert!(!continue_store.question_path("tests").exists());

    let (_retry_temp, retry_root) = temp_root();
    let (retry_run, retry_store) = waiting_reworkable_tests_checkpoint(&retry_root);
    let (mut app, app_tx, log_tx) = test_app_with_channels(retry_root);
    app.max_active_tasks = 0;
    app.selected_task_card = Some(TaskCardSelection::Recent(retry_run.metadata.id));
    render_to_buffer(&mut app, 120, 34);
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
    for ch in "fix tests".chars() {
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
    let reworks = retry_store.test_reworks_for_step("tests").unwrap();
    assert_eq!(reworks.len(), 1);
    assert!(!reworks[0].automatic);
    assert_eq!(reworks[0].feedback, "fix tests");
    assert!(!retry_store.question_path("tests").exists());

    let (_stop_temp, stop_root) = temp_root();
    let (stop_run, stop_store) = waiting_reworkable_tests_checkpoint(&stop_root);
    let (mut app, app_tx, log_tx) = test_app_with_channels(stop_root);
    app.selected_task_card = Some(TaskCardSelection::Recent(stop_run.metadata.id));
    render_to_buffer(&mut app, 120, 34);
    let stop = approval_button_hit(&app, ApprovalButton::Block);
    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            stop.area.x,
            stop.area.y,
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let metadata = stop_store.read_metadata().unwrap();
    assert_eq!(metadata.status, TaskStatus::Blocked);
    assert_eq!(metadata.step("tests").unwrap().status, StepStatus::Blocked);
    assert!(!stop_store.question_path("tests").exists());
}
