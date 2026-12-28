use super::*;

fn panel(app: &mut TuiApp, width: u16, height: u16) -> String {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    let area = Rect::new(0, 0, width, height);
    app.layout.side_panel = Some(area);
    terminal
        .draw(|frame| app.render_git_panel(frame, area))
        .unwrap();
    buffer_to_text(terminal.backend().buffer())
}

fn press(app: &mut TuiApp, code: KeyCode) {
    let (tx, _) = mpsc::unbounded_channel();
    app.handle_git_panel_key(KeyEvent::new(code, KeyModifiers::NONE), &tx);
}

#[test]
fn git_panel_loading_unavailable_stale_and_recovery() {
    let (_temp, root) = temp_git_root();
    let mut app = test_app(root);
    app.git_view = GitStatusView::new(None);
    app.git_status = GitStatusSnapshot::default();
    assert!(panel(&mut app, 32, 24).contains("Loading Git status"));
    app.fail_git_status("first failure".into());
    let text = panel(&mut app, 32, 24);
    assert!(text.contains("unavailable") && text.contains("Retry"));
    let good = parse_git_status_porcelain_z(b"## main\0MM tracked.txt\0");
    app.publish_git_status(good.clone());
    assert_eq!(
        app.footer_field(FooterField::GitStatus).unwrap().0,
        "1 change"
    );
    app.fail_git_status("offline".into());
    let text = panel(&mut app, 32, 24);
    assert!(
        text.contains("Refresh failed") && text.contains("Retry") && text.contains("tracked.txt")
    );
    assert!(
        !app.layout
            .git_action_hits
            .iter()
            .any(|h| h.action == GitPanelAction::StageToggle)
    );
    for ch in ['s', 'e', 'c', 'm', 'x'] {
        press(&mut app, KeyCode::Char(ch));
        assert!(app.error_message.as_ref().unwrap().contains("Refresh Git"));
    }
    app.publish_git_status(good);
    assert!(panel(&mut app, 32, 24).contains("s Unstage"));
    let mut clean = parse_git_status_porcelain_z(b"## main\0");
    clean.stashes = parse_git_stash_list("abc\x1fstash@{0}\x1fsaved\n");
    app.publish_git_status(clean);
    let text = panel(&mut app, 32, 24);
    assert!(
        text.contains("Working tree clean")
            && text.contains("Stashes (1)")
            && text.contains("main")
    );
    assert_eq!(app.footer_field(FooterField::GitStatus).unwrap().0, "clean");
}

#[test]
fn git_panel_more_escape_outside_and_changed_snapshot_dismissal() {
    let (_temp, root) = temp_git_root();
    let mut app = test_app(root);
    app.reveal_side_panel(SidePanel::Git);
    app.publish_git_status(parse_git_status_porcelain_z(
        b"## main\0?? tab\tname\nfile\0",
    ));
    let _guard = crate::tui::guarded_fs::forbid_io();
    render_to_text(&mut app, 100, 24);
    let hit = app
        .layout
        .git_action_hits
        .iter()
        .find(|h| h.action == GitPanelAction::More)
        .unwrap();
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        hit.x_start,
        hit.y,
    ));
    let text = render_to_text(&mut app, 100, 24);
    assert!(text.contains("tab\\tname\\nfile") && text.contains("Delete untracked"));
    app.handle_mouse_event(mouse(MouseEventKind::Down(MouseButton::Left), 0, 0));
    assert!(app.git_view.menu.is_none());
    press(&mut app, KeyCode::Char('.'));
    press(&mut app, KeyCode::Esc);
    assert!(app.git_view.menu.is_none());
    press(&mut app, KeyCode::Char('.'));
    app.publish_git_status(parse_git_status_porcelain_z(b"## main\0?? different\0"));
    assert!(app.git_view.menu.is_none());
}
