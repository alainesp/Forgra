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
