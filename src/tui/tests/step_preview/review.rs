use super::*;

#[test]
fn dashboard_preview_keeps_earlier_ask_execution_and_pending_confirmation() {
    let (_temp, root) = temp_root();
    let (id, dir) = write_completed_ask_task(&root, "ask", "Question", "# Original");
    let (mut app, tx, logs) = test_app_with_channels(root);
    app.open_core_tab(MainView::Dashboard);
    app.enqueue_completion_result_dialog_for_task(id);
    let run = &mut app.recent_tasks[0];
    let now = OffsetDateTime::now_utc();
    let sequence = run.metadata.record_step_execution_start("ask", 2, now);
    run.metadata.complete_step_execution(sequence, now);
    fs::create_dir_all(dir.join("02-ask")).unwrap();
    fs::write(dir.join("02-ask/output.md"), "# Revised").unwrap();
    app.enqueue_completion_result_dialog_for_task(id);
    app.confirmation = Some((
        "Leave this queued?".into(),
        ConfirmAction::QuitAfterAbortAllTasks,
    ));
    app.composer.prompt = "unfinished".into();
    click_step(
        &mut app,
        TaskDetailHitScope::Dashboard,
        TaskCardSelection::Recent(id),
    );
    assert!(render_to_text(&mut app, 120, 30).contains("Revised"));
    assert_eq!(app.completion_result_dialogs.len(), 2);
    app.handle_key(
        KeyEvent::new(KeyCode::Right, KeyModifiers::NONE),
        &tx,
        &logs,
    )
    .unwrap();
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &tx,
        &logs,
    )
    .unwrap();
    assert!(app.confirmation.is_some());
    assert!(!app.modal_dialogs_visible());
    assert_eq!(app.completion_result_dialogs.len(), 1);
    assert_eq!(
        app.pending_completion_result_dialog().unwrap().execution,
        Some(1)
    );
    assert_eq!(app.composer.prompt, "unfinished");
}

#[test]
fn review_request_evidence() {
    let mut request = recorded_request();
    let label = |r: &crate::artifacts::ModelRequest| {
        model_execution::request_label(r, None, IconMode::Ascii)
    };
    assert!(label(&request).ends_with(" / Medium !"));
    let evidence = request.evidence.as_mut().unwrap();
    evidence.model = None;
    evidence.effort = None;
    assert!(label(&request).ends_with(" / High"));
    assert!(!label(&request).contains("Unconfirmed"));
    request.evidence.as_mut().unwrap().managed = true;
    assert!(label(&request).ends_with(" / Provider managed"));
    request.evidence = None;
    assert!(label(&request).ends_with(" / High"));
}
