use super::*;

#[test]
fn form_and_settings_focus_cycle_in_declared_order() {
    assert_eq!(SettingsColumn::Harness.next(), SettingsColumn::Model);
    assert_eq!(SettingsColumn::Model.next(), SettingsColumn::Effort);
    assert_eq!(SettingsColumn::Effort.next(), SettingsColumn::Speed);
    assert_eq!(SettingsColumn::Speed.next(), SettingsColumn::Approval);
    assert_eq!(SettingsColumn::Approval.next(), SettingsColumn::Harness);
    assert_eq!(SettingsColumn::Harness.previous(), SettingsColumn::Approval);
}

#[test]
fn settings_mouse_opens_github_text_rows() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.open_core_tab(MainView::Settings);
    app.handle_settings_key(KeyEvent::new(KeyCode::Char('h'), KeyModifiers::NONE));
    render_to_text(&mut app, 180, 36);
    let remote_hit = main_hit(&app, |kind| {
        matches!(
            kind,
            MainContentHitKind::SettingsAction(SettingsAction::GitRemotePushAfterTaskDelivery)
        )
    });
    let hit = main_hit(&app, |kind| {
        matches!(
            kind,
            MainContentHitKind::SettingsAction(SettingsAction::GitHubRepo)
        )
    });
    assert_eq!(hit.area.x, remote_hit.area.x);
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        hit.area.x - 3,
        hit.area.y,
    ));
    assert_eq!(app.settings.github_index, 3);
    assert!(app.settings.popover.is_none());
    assert!(hit.area.y > remote_hit.area.y);

    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        hit.area.x,
        hit.area.y,
    ));

    assert_eq!(app.settings.github_index, 3);
    assert!(matches!(
        app.settings.popover,
        Some(SettingsPopover::GitHubText {
            field: GitHubSettingsField::Repo,
            ..
        })
    ));
}
