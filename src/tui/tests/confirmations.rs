use super::*;

#[test]
fn confirmation_dialog_renders_clickable_buttons() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.confirmation = Some((
        "Apply final patch?".to_owned(),
        ConfirmAction::QuitAfterAbortAllTasks,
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
fn confirmation_focus_movement_and_cancel_are_immediate() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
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
fn stopping_live_worker_waiting_on_harness_question_cancels_worker_and_quit_waits() {
    let (_temp, root) = temp_git_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    let mut metadata = TaskMetadata::new(
        "plan_implement_review",
        root.clone(),
        None,
        TaskKind::Workflow,
        1,
    );
    metadata.status = TaskStatus::WaitingForUser;
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    let task_id = metadata.id;
    let task_dir = store.root().to_path_buf();

    let (task_key, _tab_id) = seed_active_task_tab(&mut app, "live question task");
    let (live_tx, _live_rx) = mpsc::unbounded_channel();
    {
        let active = app.active_tasks.get_mut(&task_key).unwrap();
        active.task_id = Some(task_id);
        active.task_dir = Some(task_dir.clone());
        active.phase = crate::tui::ActiveTaskPhase::Running;
        active.worker_exited = false;
        active.live_answer_sender = Some(live_tx);
    }

    // Live worker waiting on a harness question must NOT be mutated behind its back.
    assert!(!app.stop_waiting_active_task(task_key).unwrap());
    assert_eq!(
        store.read_metadata().unwrap().status,
        TaskStatus::WaitingForUser
    );

    // AbortTask cancels the live worker and keeps active_tasks entry until worker exits.
    app.execute_confirmed(
        ConfirmAction::AbortTask {
            task_key,
            suppress_step_failure_dialog_on_finish: false,
        },
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let active = app
        .active_tasks
        .get(&task_key)
        .expect("live worker retained until exit");
    assert!(active.cancellation_token.is_cancelled());
    assert_eq!(
        store.read_metadata().unwrap().status,
        TaskStatus::WaitingForUser
    );

    // QuitAfterAbortAllTasks also keeps waiting while the live worker has not exited.
    let (task_key2, _) = seed_active_task_tab(&mut app, "quit live question task");
    let (live_tx2, _live_rx2) = mpsc::unbounded_channel();
    {
        let active = app.active_tasks.get_mut(&task_key2).unwrap();
        active.task_id = Some(task_id);
        active.task_dir = Some(task_dir.clone());
        active.phase = crate::tui::ActiveTaskPhase::Running;
        active.worker_exited = false;
        active.live_answer_sender = Some(live_tx2);
    }
    app.execute_confirmed(ConfirmAction::QuitAfterAbortAllTasks, &app_tx, &log_tx)
        .unwrap();
    assert!(app.active_tasks.contains_key(&task_key2));
    assert!(
        app.active_tasks
            .get(&task_key2)
            .unwrap()
            .cancellation_token
            .is_cancelled()
    );

    // Once the worker has actually exited (detached WaitingForUser), stop_waiting_active_task succeeds.
    app.active_tasks.get_mut(&task_key).unwrap().worker_exited = true;
    app.active_tasks
        .get_mut(&task_key)
        .unwrap()
        .live_answer_sender = None;
    assert!(app.stop_waiting_active_task(task_key).unwrap());
    assert_eq!(store.read_metadata().unwrap().status, TaskStatus::Stopped);
}
