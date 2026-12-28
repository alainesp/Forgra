use super::*;

fn panel(app: &mut TuiApp, width: u16, height: u16) -> Buffer {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    let area = Rect::new(0, 0, width, height);
    app.layout.side_panel = Some(area);
    terminal
        .draw(|frame| app.render_git_panel(frame, area))
        .unwrap();
    terminal.backend().buffer().clone()
}

fn key(app: &mut TuiApp, code: KeyCode) {
    let (tx, log) = test_channels();
    app.handle_key(KeyEvent::new(code, KeyModifiers::NONE), &tx, &log)
        .unwrap();
}

fn fixture(root: Utf8PathBuf) -> TuiApp {
    let mut app = test_app(root);
    app.reveal_side_panel(SidePanel::Git);
    app.git_panel_focus = GitPanelFocus::History;
    app.publish_git_status(parse_git_status_porcelain_z(b"## main\0 M tracked.txt\0"));
    let commit = GitHistoryCommit {
        sha: "a".repeat(40),
        short_sha: "aaaaaaa".into(),
        subject: "Improve Git History panel navigation and readability for 日本語 users".into(),
        refs: vec![
            GitHistoryRef {
                name: "main".into(),
                kind: GitHistoryRefKind::Local,
            },
            GitHistoryRef {
                name: "origin/main".into(),
                kind: GitHistoryRefKind::Remote,
            },
            GitHistoryRef {
                name: "v2".into(),
                kind: GitHistoryRefKind::Tag,
            },
        ],
        status: GitHistoryCommitStatus::LocalOnly,
    };
    let mut second = commit.clone();
    second.sha = "b".repeat(40);
    second.short_sha = "bbbbbbb".into();
    second.subject = "Other".into();
    second.status = GitHistoryCommitStatus::Unmarked;
    app.git_history_file_cache.insert(
        commit.sha.clone(),
        vec![
            git_history_test_file(
                GitCommitFileStatus::Modified,
                "src/some/very/deep/folder/git_panel/render.rs",
                None,
            ),
            git_history_test_file(GitCommitFileStatus::Added, "src/new.rs", None),
            git_history_test_file(GitCommitFileStatus::Deleted, "legacy.rs", None),
            git_history_test_file(
                GitCommitFileStatus::Renamed,
                "long/destination/path/new.rs",
                Some("old/directory/source.rs"),
            ),
        ],
    );
    app.apply_git_history_refresh(GitHistorySnapshot {
        commits: vec![commit, second],
        error: None,
    });
    app.select_history(0);
    app
}

#[test]
fn git_history_short_view_scrolls_wrapped_items_and_skips_hidden_section() {
    let (_temp, root) = temp_root();
    let mut app = fixture(root);
    app.icon_mode = IconMode::Unicode;
    panel(&mut app, 20, 7);
    key(&mut app, KeyCode::Right);
    let mut seen = String::new();
    for _ in 0..30 {
        seen.push_str(&buffer_to_text(&panel(&mut app, 20, 7)));
        key(&mut app, KeyCode::Down);
        if app.git_history_selected_line == 2 {
            break;
        }
    }
    for part in [
        "Improve",
        "tag:v2",
        "4 files",
        "src/some",
        "render.rs",
        "History · aaaaaaa",
    ] {
        assert!(seen.contains(part), "{part} {seen}");
    }
    key(&mut app, KeyCode::Up);
    let text = buffer_to_text(&panel(&mut app, 32, 7));
    assert!(text.contains("History · aaaaaaa · 1/4"), "{text}");
    assert!(text.contains("Enter diff · ← commit"));
    key(&mut app, KeyCode::Left);
    assert_eq!(app.git_history_selected_line, 0);
    let text = buffer_to_text(&panel(&mut app, 56, 6));
    assert!(!text.contains("History"));
    key(&mut app, KeyCode::Tab);
    assert_eq!(app.git_panel_focus, GitPanelFocus::Status);
}

#[test]
fn git_history_escape_returns_focus_to_running_terminal() {
    let (_temp, root) = temp_root();
    let (mut app, tx, log) = test_app_with_channels(root.clone());
    let written = Arc::new(Mutex::new(Vec::new()));
    let mut tab = process_stub(&root, "terminal");
    tab.writer = Some(recording_writer(written.clone()));
    app.push_tab(MainTabKind::Process(Box::new(tab)));

    app.handle_key(ctrl_key('g'), &tx, &log).unwrap();
    key(&mut app, KeyCode::Tab);
    assert_eq!(app.git_panel_focus, GitPanelFocus::History);
    assert_eq!(app.focus_pane, FocusPane::Side);
    key(&mut app, KeyCode::Esc);
    assert_eq!(app.focus_pane, FocusPane::Main);
    assert!(written.lock().unwrap().is_empty());
    key(&mut app, KeyCode::Esc);
    assert_eq!(&*written.lock().unwrap(), b"\x1b");
}
