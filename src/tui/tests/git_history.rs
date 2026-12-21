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

fn assert_panel_left_border(buffer: &Buffer, area: Rect, color: Color) {
    for y in area.y + 1..area.bottom().saturating_sub(1) {
        let cell = &buffer[(area.x, y)];
        assert_eq!(cell.symbol(), "│", "left border glyph at row {y}");
        assert_eq!(cell.fg, color, "left border color at row {y}");
    }
}

#[test]
fn git_history_inactive_left_border_continuous_selection_memory_and_wrapped_items() {
    let (_temp, root) = temp_root();
    let mut app = fixture(root);
    let _guard = crate::tui::guarded_fs::forbid_io();
    let height = 41;
    for theme in THEME_INFOS {
        let palette = (theme.palette)();
        app.palette = palette;
        for mode in [IconMode::Ascii, IconMode::Unicode, IconMode::Nerd] {
            app.icon_mode = mode;
            for width in [20, 32, 56] {
                app.focus_pane = FocusPane::Main;
                app.git_panel_focus = GitPanelFocus::History;
                app.git_selected_line = 0;
                app.git_history_expanded_commit = None;
                app.select_history(0);
                app.mouse.last_click = None;

                panel(&mut app, width, height);
                let status_index = app
                    .git_rows()
                    .iter()
                    .position(|row| row.entry().is_some())
                    .unwrap();
                let status_y = app
                    .layout
                    .git_row_hits
                    .iter()
                    .find(|hit| hit.index == status_index)
                    .unwrap()
                    .y;
                app.handle_mouse_event(mouse(MouseEventKind::Down(MouseButton::Left), 5, status_y));
                if app.focus_pane == FocusPane::Main {
                    key(&mut app, KeyCode::F(6));
                }
                assert_eq!(app.focus_pane, FocusPane::Side);
                assert_eq!(app.git_panel_focus, GitPanelFocus::Status);
                assert_eq!(app.git_selected_line, status_index);

                let focused = panel(&mut app, width, height);
                let area = app.layout.side_panel.unwrap();
                let (status_area, _, history_area) =
                    git_panel_split_areas(area, app.git_history_height_percent);
                assert_panel_left_border(&focused, status_area, palette.accent);
                assert_eq!(focused[(1, status_y)].bg, palette.selection_bg);

                key(&mut app, KeyCode::Esc);
                assert_eq!(app.focus_pane, FocusPane::Main);
                assert_eq!(app.git_selected_line, status_index);
                let inactive = panel(&mut app, width, height);
                assert_panel_left_border(&inactive, status_area, palette.border);
                assert_ne!(inactive[(1, status_y)].bg, palette.selection_bg);

                key(&mut app, KeyCode::F(6));
                assert_eq!(app.focus_pane, FocusPane::Side);
                assert_eq!(app.git_panel_focus, GitPanelFocus::Status);
                assert_eq!(app.git_selected_line, status_index);
                let restored = panel(&mut app, width, height);
                assert_panel_left_border(&restored, status_area, palette.accent);
                assert_eq!(restored[(1, status_y)].bg, palette.selection_bg);

                key(&mut app, KeyCode::Tab);
                assert_eq!(app.git_panel_focus, GitPanelFocus::History);
                let tabbed = panel(&mut app, width, height);
                assert_panel_left_border(&tabbed, status_area, palette.border);
                assert_panel_left_border(&tabbed, history_area, palette.accent);
                assert_ne!(tabbed[(1, status_y)].bg, palette.selection_bg);

                key(&mut app, KeyCode::BackTab);
                assert_eq!(app.git_panel_focus, GitPanelFocus::Status);
                let untabbed = panel(&mut app, width, height);
                assert_panel_left_border(&untabbed, status_area, palette.accent);
                assert_panel_left_border(&untabbed, history_area, palette.border);
                assert_eq!(untabbed[(1, status_y)].bg, palette.selection_bg);

                key(&mut app, KeyCode::Tab);
                assert_eq!(app.git_panel_focus, GitPanelFocus::History);
                app.git_history_expanded_commit = None;
                app.select_history(0);
                app.mouse.last_click = None;
                let first_history = app.layout.git_history_splitter_y.unwrap() + 1;
                app.handle_mouse_event(mouse(
                    MouseEventKind::Down(MouseButton::Left),
                    5,
                    first_history,
                ));
                assert_eq!(app.git_panel_focus, GitPanelFocus::History);
                assert!(app.git_history_expanded_commit.is_some());
                assert_eq!(app.git_history_selected_line, 0);
                key(&mut app, KeyCode::Right);
                assert_eq!(app.git_history_selected_line, 1);

                let focused_history = panel(&mut app, width, height);
                let area = app.layout.side_panel.unwrap();
                let (_, _, history_area) =
                    git_panel_split_areas(area, app.git_history_height_percent);
                assert_panel_left_border(&focused_history, history_area, palette.accent);
                let selected_rows = (history_area.y + 1..history_area.bottom().saturating_sub(1))
                    .filter(|&y| focused_history[(1, y)].bg == palette.selection_bg)
                    .count();
                assert!(selected_rows >= 1);
                if width == 20 {
                    assert!(
                        selected_rows > 1,
                        "wrapped history selection is not highlighted"
                    );
                }

                key(&mut app, KeyCode::Esc);
                assert_eq!(app.focus_pane, FocusPane::Main);
                assert_eq!(app.git_history_selected_line, 1);
                let inactive_history = panel(&mut app, width, height);
                let area = app.layout.side_panel.unwrap();
                let (status_area, _, history_area) =
                    git_panel_split_areas(area, app.git_history_height_percent);
                assert_panel_left_border(&inactive_history, status_area, palette.border);
                assert_panel_left_border(&inactive_history, history_area, palette.border);
                for y in history_area.y + 1..history_area.bottom().saturating_sub(1) {
                    for x in 1..history_area.right().saturating_sub(1) {
                        assert_ne!(inactive_history[(x, y)].bg, palette.selection_bg);
                    }
                }

                key(&mut app, KeyCode::F(6));
                assert_eq!(app.focus_pane, FocusPane::Side);
                assert_eq!(app.git_panel_focus, GitPanelFocus::History);
                assert_eq!(app.git_history_selected_line, 1);
                let restored_history = panel(&mut app, width, height);
                let area = app.layout.side_panel.unwrap();
                let (_, _, history_area) =
                    git_panel_split_areas(area, app.git_history_height_percent);
                assert_panel_left_border(&restored_history, history_area, palette.accent);
                let remembered_rows = (history_area.y + 1..history_area.bottom().saturating_sub(1))
                    .filter(|&y| restored_history[(1, y)].bg == palette.selection_bg)
                    .count();
                assert_eq!(remembered_rows, selected_rows);
            }
        }
    }
}

#[test]
fn git_history_widths_styles_and_hints_without_io() {
    let (_temp, root) = temp_root();
    let mut app = fixture(root);
    let _guard = crate::tui::guarded_fs::forbid_io();
    for theme in THEME_INFOS {
        let palette = (theme.palette)();
        app.palette = palette;
        for mode in [IconMode::Ascii, IconMode::Nerd, IconMode::Unicode] {
            app.icon_mode = mode;
            let ascii = mode == IconMode::Ascii;
            for width in [20, 32, 56] {
                let buffer = panel(&mut app, width, 49);
                let text = buffer_to_text(&buffer);
                let first = app.layout.git_history_splitter_y.unwrap() + 1;
                let subject = buffer_row_text(&buffer, first, 1, width - 2);
                assert!(
                    subject.starts_with(if ascii {
                        "+ ^ Improve"
                    } else {
                        "▸ ↑ Improve"
                    }),
                    "{subject}"
                );
                assert!(subject.contains(if ascii { "..." } else { "…" }));
                assert!(text.contains("Enter expand"));
                assert_eq!(text.contains("Tab Status"), width > 20);
                assert!(!text.contains("Tab History"));
                assert!(text.contains(if ascii {
                    "Other | main"
                } else {
                    "Other · main"
                }));
                assert_eq!(buffer[(3, first + 1)].fg, palette.text);
                assert_eq!(buffer[(1, first)].bg, palette.selection_bg);
                let status_y = row_containing(&buffer, "tracked.txt").unwrap();
                assert_ne!(buffer[(1, status_y)].bg, palette.selection_bg);
                assert_eq!(buffer[(0, status_y)].symbol(), "│");
                assert_eq!(buffer[(0, status_y)].fg, palette.border);
                assert_eq!(
                    (buffer[(0, status_y)].symbol(), buffer[(0, status_y)].fg),
                    (
                        buffer[(0, status_y - 1)].symbol(),
                        buffer[(0, status_y - 1)].fg
                    )
                );
                key(&mut app, KeyCode::Right);
                let buffer = panel(&mut app, width, 49);
                let text = buffer_to_text(&buffer);
                for label in [
                    "日",
                    "main",
                    "origin/main",
                    "tag:v2",
                    "aaaaaaa",
                    "4 files",
                    "render.rs",
                    "new.rs",
                    "legacy.rs",
                    "Enter collapse",
                ] {
                    assert!(text.contains(label), "{label} {text}");
                }
                let lines = text.lines().collect::<Vec<_>>();
                for (letter, color) in [
                    ("M", palette.warning),
                    ("A", palette.success),
                    ("D", palette.error),
                    ("R", palette.renamed),
                ] {
                    let y = lines
                        .iter()
                        .enumerate()
                        .skip(first as usize)
                        .find(|(_, line)| line.starts_with(&format!("│  {letter} ")))
                        .unwrap()
                        .0 as u16;
                    assert_eq!(buffer[(3, y)].fg, color);
                    assert_eq!(buffer[(5, y)].fg, palette.text);
                }
                key(&mut app, KeyCode::BackTab);
                let inactive = panel(&mut app, width, 49);
                assert_eq!(inactive[(1, status_y)].bg, palette.selection_bg);
                assert_ne!(inactive[(1, first)].bg, palette.selection_bg);
                assert!(buffer_to_text(&inactive).contains("Tab History"));
                key(&mut app, KeyCode::Tab);
                key(&mut app, KeyCode::Right);
                for _ in 0..3 {
                    key(&mut app, KeyCode::Down);
                }
                let selected = buffer_to_text(&panel(&mut app, width, 49));
                assert!(selected.contains("Enter diff"));
                assert!(
                    selected.contains("directory/") && selected.contains("new.rs"),
                    "{selected}"
                );
                assert!(selected.contains(if ascii { "->" } else { "→" }));
                key(&mut app, KeyCode::Left);
                key(&mut app, KeyCode::Left);
                assert!(app.git_history_expanded_commit.is_none());
            }
        }
    }
}

fn status_fixture(root: Utf8PathBuf) -> TuiApp {
    let mut app = fixture(root);
    let mut upstream = app.git_history.commits[1].clone();
    upstream.status = GitHistoryCommitStatus::UpstreamOnly;
    upstream.subject = "Upstream only".into();
    let mut shared = upstream.clone();
    shared.sha = "c".repeat(40);
    shared.short_sha = "ccccccc".into();
    shared.subject = "Shared".into();
    shared.refs.clear();
    shared.status = GitHistoryCommitStatus::Unmarked;
    let local = app.git_history.commits[0].clone();
    app.apply_git_history_refresh(GitHistorySnapshot {
        commits: vec![local, upstream, shared],
        error: None,
    });
    app
}

#[test]
fn git_history_renders_up_and_down_arrows_across_themes_modes_and_widths() {
    let (_temp, root) = temp_root();
    let mut app = status_fixture(root);
    let _guard = crate::tui::guarded_fs::forbid_io();
    for theme in THEME_INFOS {
        let palette = (theme.palette)();
        app.palette = palette;
        for mode in [IconMode::Ascii, IconMode::Unicode, IconMode::Nerd] {
            app.icon_mode = mode;
            let ascii = mode == IconMode::Ascii;
            let local_arrow = if ascii { "^" } else { "↑" };
            let upstream_arrow = if ascii { "v" } else { "↓" };
            let local_prefix = if ascii {
                "+ ^ Improve"
            } else {
                "▸ ↑ Improve"
            };
            let upstream_prefix = if ascii {
                "+ v Upstream"
            } else {
                "▸ ↓ Upstream"
            };
            let shared_prefix = if ascii { "+ Shared" } else { "▸ Shared" };
            let expanded_local_prefix = if ascii {
                "- ^ Improve"
            } else {
                "▾ ↑ Improve"
            };
            let expanded_upstream_prefix = if ascii {
                "- v Upstream"
            } else {
                "▾ ↓ Upstream"
            };
            for width in [20, 32, 56] {
                app.focus_pane = FocusPane::Side;
                app.git_panel_focus = GitPanelFocus::History;
                app.git_history_expanded_commit = None;
                app.git_history_selected_line = 2;
                let buffer = panel(&mut app, width, 49);
                let first = app.layout.git_history_splitter_y.unwrap() + 1;
                let local_row = buffer_row_text(&buffer, first, 1, width - 2);
                let upstream_row = buffer_row_text(&buffer, first + 1, 1, width - 2);
                let shared_row = buffer_row_text(&buffer, first + 2, 1, width - 2);
                assert!(local_row.starts_with(local_prefix), "{local_row}");
                assert!(upstream_row.starts_with(upstream_prefix), "{upstream_row}");
                assert!(shared_row.starts_with(shared_prefix), "{shared_row}");
                assert_eq!(buffer[(3, first)].symbol(), local_arrow);
                assert_eq!(buffer[(3, first)].fg, palette.success);
                assert_eq!(buffer[(3, first + 1)].symbol(), upstream_arrow);
                assert_eq!(buffer[(3, first + 1)].fg, palette.accent);
                assert_eq!(buffer[(1, first + 2)].bg, palette.selection_bg);
                assert_ne!(buffer[(1, first)].bg, palette.selection_bg);
                assert_ne!(buffer[(1, first + 1)].bg, palette.selection_bg);

                for (selected, y, arrow) in
                    [(0, first, local_arrow), (1, first + 1, upstream_arrow)]
                {
                    app.git_history_selected_line = selected;
                    let buffer = panel(&mut app, width, 49);
                    assert_eq!(buffer[(1, y)].bg, palette.selection_bg);
                    assert_eq!(buffer[(3, y)].symbol(), arrow);
                    if selected == 0 {
                        assert_eq!(buffer[(3, first + 2)].fg, palette.text);
                    }
                }

                for (index, prefix, arrow, color) in [
                    (0, expanded_local_prefix, local_arrow, palette.success),
                    (1, expanded_upstream_prefix, upstream_arrow, palette.accent),
                ] {
                    let sha = app.git_history.commits[index].sha.clone();
                    app.git_history_expanded_commit = Some(sha);
                    app.git_history_selected_line = if index == 0 { 1 } else { 0 };
                    let buffer = panel(&mut app, width, 49);
                    let y = first + index as u16;
                    let header = buffer_row_text(&buffer, y, 1, width - 2);
                    assert!(header.starts_with(prefix), "{header}");
                    assert_eq!(buffer[(3, y)].symbol(), arrow);
                    assert_eq!(buffer[(3, y)].fg, color);

                    app.git_history_selected_line = index;
                    let buffer = panel(&mut app, width, 49);
                    assert_eq!(buffer[(1, y)].bg, palette.selection_bg);
                    assert_eq!(buffer[(3, y)].symbol(), arrow);
                    assert!(buffer_row_text(&buffer, y, 1, width - 2).starts_with(prefix));
                }
            }
        }
    }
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
fn git_history_keyboard_diff_and_mutation_guard_cold_and_warm() {
    let (_temp, root) = temp_git_root();
    fs::write(root.join("tracked.txt"), "head").unwrap();
    commit_all(&root, "head");
    fs::write(root.join("tracked.txt"), "dirty").unwrap();
    let (mut app, tx, log) = test_app_with_channels(root);
    app.git_selected_line = app.git_rows().len() - 1;
    let status = app.git_selected_line;
    {
        let _guard = crate::tui::guarded_fs::forbid_io();
        app.handle_key(
            KeyEvent::new(KeyCode::Char('g'), KeyModifiers::CONTROL),
            &tx,
            &log,
        )
        .unwrap();
        render_to_buffer(&mut app, 120, 32);
        key(&mut app, KeyCode::Tab);
        assert_eq!(app.git_panel_focus, GitPanelFocus::History);
        for ch in "csxdza-".chars() {
            key(&mut app, KeyCode::Char(ch));
            assert!(app.error_message.is_none());
            assert_eq!(app.focus_pane, FocusPane::Side);
        }
        key(&mut app, KeyCode::Right);
        assert!(buffer_to_text(&render_to_buffer(&mut app, 120, 32)).contains("Loading files"));
    }
    finish_diff_loads(&mut app);
    {
        let _guard = crate::tui::guarded_fs::forbid_io();
        key(&mut app, KeyCode::Right);
        key(&mut app, KeyCode::BackTab);
        assert_eq!(app.git_selected_line, status);
        key(&mut app, KeyCode::Tab);
        render_to_buffer(&mut app, 120, 32);
        key(&mut app, KeyCode::Enter);
        assert!(
            matches!(active_tab_kind(&app),Some(MainTabKind::GitDiff(d)) if matches!(&d.target,GitDiffTarget::CommitFile(f) if f.path=="tracked.txt"))
        );
        app.handle_key(
            KeyEvent::new(KeyCode::Char('g'), KeyModifiers::CONTROL),
            &tx,
            &log,
        )
        .unwrap();
        assert_eq!(app.git_history_selected_line, 1);
        let diff = app.active_tab_id();
        app.handle_key(
            KeyEvent::new(KeyCode::Tab, KeyModifiers::CONTROL),
            &tx,
            &log,
        )
        .unwrap();
        assert_ne!(app.active_tab_id(), diff);
        assert_eq!(app.git_panel_focus, GitPanelFocus::History);
        app.handle_key(
            KeyEvent::new(KeyCode::BackTab, KeyModifiers::CONTROL),
            &tx,
            &log,
        )
        .unwrap();
        assert_eq!(app.active_tab_id(), diff);
        app.reveal_side_panel(SidePanel::Git);
        key(&mut app, KeyCode::Esc);
        assert_eq!(app.focus_pane, FocusPane::Main);
    }
    finish_diff_loads(&mut app);
    assert!(render_to_text(&mut app, 120, 32).contains("head"));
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

#[test]
fn preview_tab_replaces_file_and_pending_status_diff_with_history() {
    let (_temp, root) = temp_root();
    let path = root.join("tracked.txt");
    fs::write(&path, "text").unwrap();
    let mut app = fixture(root);
    key(&mut app, KeyCode::Right);
    app.open_file_with_mode(path, TabOpenMode::Preview);
    let file_id = app.active_tab_id().unwrap();
    panel(&mut app, 56, 41);
    let y = app
        .layout
        .git_row_hits
        .iter()
        .find(|hit| app.git_rows()[hit.index].entry().is_some())
        .unwrap()
        .y;
    let click = |app: &mut TuiApp, y| {
        app.handle_mouse_event(mouse(MouseEventKind::Down(MouseButton::Left), 5, y))
    };
    click(&mut app, y);
    let status = app.active_tab_id().unwrap();
    assert!(app.tab_by_id(file_id).is_none());
    assert!(app.tab_by_id(status).unwrap().preview);
    app.service_diffs();
    assert!(app.loading_diffs());
    let y = app
        .layout
        .git_history_row_hits
        .iter()
        .find(|(_, key)| matches!(key, HistorySelection::Item { path: Some(_), .. }))
        .unwrap()
        .0;
    click(&mut app, y);
    let history = app.active_tab_id().unwrap();
    assert!(app.tab_by_id(status).is_none());
    assert!(app.tab_by_id(history).unwrap().preview);
    app.service_diffs();
    let diff = app.git_diff_tab_mut(history).unwrap();
    diff.layout_mode = GitDiffLayoutMode::Unified;
    diff.cursor = 3;
    diff.scroll = 2;
    let GitDiffTarget::CommitFile(file) = diff.target.clone() else {
        panic!()
    };
    app.open_git_commit_diff_tab(*file);
    assert_eq!(app.active_tab_id(), Some(history));
    assert!(!app.tab_by_id(history).unwrap().preview);
    let diff = app.git_diff_tab_mut(history).unwrap();
    assert_eq!(diff.layout_mode, GitDiffLayoutMode::Unified);
    assert_eq!((diff.cursor, diff.scroll), (3, 2));
}

#[test]
fn git_history_double_click_across_refresh_matches_commit_file() {
    for reorder in [false, true] {
        let (_temp, root) = temp_root();
        let mut app = fixture(root);
        key(&mut app, KeyCode::Right);
        let text = buffer_to_text(&panel(&mut app, 56, 41));
        let row = text.lines().position(|l| l.contains("render.rs")).unwrap() as u16;
        let click = mouse(MouseEventKind::Down(MouseButton::Left), 5, row);
        app.handle_mouse_event(click);
        let tab = app.active_tab_id().unwrap();
        assert!(app.tab_by_id(tab).unwrap().preview);

        let mut history = app.git_history.clone();
        if reorder {
            history.commits.swap(0, 1);
        }
        app.apply_git_history_refresh(history);
        panel(&mut app, 56, 41);
        app.handle_mouse_event(click);
        assert_eq!(app.tab_by_id(tab).unwrap().preview, reorder);
    }
}

#[test]
fn git_history_wheel_breaks_double_click_on_reused_row() {
    let (_temp, root) = temp_root();
    let mut app = fixture(root);
    key(&mut app, KeyCode::Right);
    key(&mut app, KeyCode::Right);
    let first = panel(&mut app, 56, 7);
    let row = app.layout.git_history_row_hits.last().unwrap().0;
    assert!(buffer_row_text(&first, row, 1, 54).contains("render.rs"));
    let click = mouse(MouseEventKind::Down(MouseButton::Left), 5, row);
    app.handle_mouse_event(click);
    let tab = app.active_tab_id().unwrap();
    assert!(app.tab_by_id(tab).unwrap().preview);
    app.handle_mouse_event(mouse(MouseEventKind::ScrollDown, 5, row));
    let second = panel(&mut app, 56, 7);
    assert!(buffer_row_text(&second, row, 1, 54).contains("src/new.rs"));
    app.handle_mouse_event(click);
    let next = app.active_tab_id().unwrap();
    assert_ne!(next, tab);
    assert!(app.tab_by_id(next).unwrap().preview);
    assert_eq!(app.git_history_selected_line, 2);
    app.handle_mouse_event(click);
    assert!(!app.tab_by_id(next).unwrap().preview);
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::GitDiff(diff))
            if matches!(&diff.target, GitDiffTarget::CommitFile(file) if file.path == "src/new.rs")
    ));
}

#[test]
fn git_history_mouse_wrapped_hits_and_double_clicks() {
    let (_temp, root) = temp_root();
    let mut app = fixture(root);
    let click = |app: &mut TuiApp, y| {
        app.handle_mouse_event(mouse(MouseEventKind::Down(MouseButton::Left), 5, y))
    };
    panel(&mut app, 32, 41);
    let first = app.layout.git_history_splitter_y.unwrap() + 1;
    click(&mut app, first);
    panel(&mut app, 32, 41);
    click(&mut app, first);
    assert!(app.git_history_expanded_commit.is_some());
    assert_eq!(
        app.layout.git_history_row_hits[1].1,
        app.layout.git_history_row_hits[0].1
    );
    click(&mut app, first + 1);
    assert!(app.git_history_expanded_commit.is_none());
    app.mouse.last_click = None;
    panel(&mut app, 32, 41);
    click(&mut app, first);
    let text = buffer_to_text(&panel(&mut app, 32, 41));
    let y = text.lines().position(|l| l.contains("render.rs")).unwrap() as u16;
    click(&mut app, y - 1);
    assert_eq!(app.git_history_selected_line, 0);
    click(&mut app, y);
    assert_eq!(app.git_history_selected_line, 1);
    panel(&mut app, 32, 41);
    click(&mut app, y + 1);
    assert!(
        matches!(active_tab_kind(&app),Some(MainTabKind::GitDiff(d)) if matches!(&d.target,GitDiffTarget::CommitFile(f) if f.path.ends_with("render.rs")))
    );
    app.handle_mouse_event(mouse(MouseEventKind::ScrollDown, 5, 39));
    assert_eq!(app.git_history_selected_line, 2);
}

#[test]
fn git_history_diverged_upstream_only_and_detached() {
    let (_temp, root) = temp_git_root();
    fs::write(root.join("remote"), "remote").unwrap();
    commit_all(&root, "upstream only");
    let branch = update_origin_tracking_ref_to_head(&root);
    configure_origin_upstream(&root, &branch);
    crate::git::run_git_status_at(&root, ["reset", "--hard", "HEAD~"]).unwrap();
    let behind = try_load_git_history(&root).unwrap();
    assert_eq!(behind.commits.len(), 2);
    for c in &behind.commits {
        let expected = if c.subject == "upstream only" {
            GitHistoryCommitStatus::UpstreamOnly
        } else {
            GitHistoryCommitStatus::Unmarked
        };
        assert_eq!(c.status, expected, "{}", c.subject);
    }
    fs::write(root.join("local"), "local").unwrap();
    commit_all(&root, "local only");
    let diverged = try_load_git_history(&root).unwrap();
    assert_eq!(diverged.commits.len(), 3);
    for c in diverged.commits {
        let expected = match c.subject.as_str() {
            "local only" => GitHistoryCommitStatus::LocalOnly,
            "upstream only" => GitHistoryCommitStatus::UpstreamOnly,
            _ => GitHistoryCommitStatus::Unmarked,
        };
        assert_eq!(c.status, expected, "{}", c.subject);
    }
    crate::git::run_git_status_at(&root, ["checkout", "--detach"]).unwrap();
    let detached = try_load_git_history(&root).unwrap();
    assert_eq!(detached.commits.len(), 2);
    assert!(
        detached
            .commits
            .iter()
            .all(|c| c.status == GitHistoryCommitStatus::Unmarked)
    );
}

#[test]
fn git_history_ahead_only_synchronized_and_multiple_upstream_only() {
    let (_temp, root) = temp_git_root();
    let branch = update_origin_tracking_ref_to_head(&root);
    configure_origin_upstream(&root, &branch);
    let synchronized = try_load_git_history(&root).unwrap();
    assert!(
        synchronized
            .commits
            .iter()
            .all(|c| c.status == GitHistoryCommitStatus::Unmarked)
    );

    fs::write(root.join("local"), "one").unwrap();
    commit_all(&root, "local one");
    fs::write(root.join("local"), "two").unwrap();
    commit_all(&root, "local two");
    let ahead = try_load_git_history(&root).unwrap();
    assert_eq!(ahead.commits.len(), 3);
    for c in &ahead.commits {
        let expected = if c.subject == "initial" {
            GitHistoryCommitStatus::Unmarked
        } else {
            GitHistoryCommitStatus::LocalOnly
        };
        assert_eq!(c.status, expected, "{}", c.subject);
    }

    let (_temp, root) = temp_git_root();
    fs::write(root.join("remote"), "one").unwrap();
    commit_all(&root, "upstream one");
    fs::write(root.join("remote"), "two").unwrap();
    commit_all(&root, "upstream two");
    let branch = update_origin_tracking_ref_to_head(&root);
    configure_origin_upstream(&root, &branch);
    crate::git::run_git_status_at(&root, ["reset", "--hard", "HEAD~2"]).unwrap();
    let behind = try_load_git_history(&root).unwrap();
    assert_eq!(behind.commits.len(), 3);
    let upstream_only = behind
        .commits
        .iter()
        .filter(|c| c.status == GitHistoryCommitStatus::UpstreamOnly)
        .map(|c| c.subject.as_str())
        .collect::<Vec<_>>();
    assert_eq!(upstream_only, vec!["upstream two", "upstream one"]);
    assert!(
        behind
            .commits
            .iter()
            .all(|c| c.status != GitHistoryCommitStatus::LocalOnly)
    );
}

#[test]
fn git_history_follows_locally_tracked_upstream() {
    let (_temp, root) = temp_git_root();
    let branch = current_git_branch(&root);
    crate::git::run_git_status_at(&root, ["branch", "local-upstream"]).unwrap();
    crate::git::run_git_status_at(&root, ["checkout", "local-upstream"]).unwrap();
    fs::write(root.join("tracked.txt"), "upstream local tip\n").unwrap();
    commit_all(&root, "local upstream only");
    crate::git::run_git_status_at(&root, ["checkout", branch.as_str()]).unwrap();
    crate::git::run_git_status_at(
        &root,
        [
            "branch",
            "--set-upstream-to=local-upstream",
            branch.as_str(),
        ],
    )
    .unwrap();

    let behind = try_load_git_history(&root).unwrap();
    assert_eq!(behind.commits.len(), 2);
    for c in &behind.commits {
        let expected = if c.subject == "local upstream only" {
            GitHistoryCommitStatus::UpstreamOnly
        } else {
            GitHistoryCommitStatus::Unmarked
        };
        assert_eq!(c.status, expected, "{}", c.subject);
    }

    fs::write(root.join("tracked.txt"), "local tip\n").unwrap();
    commit_all(&root, "local only");
    let diverged = try_load_git_history(&root).unwrap();
    for c in &diverged.commits {
        let expected = match c.subject.as_str() {
            "local upstream only" => GitHistoryCommitStatus::UpstreamOnly,
            "local only" => GitHistoryCommitStatus::LocalOnly,
            _ => GitHistoryCommitStatus::Unmarked,
        };
        assert_eq!(c.status, expected, "{}", c.subject);
    }
}

#[test]
fn git_history_refresh_tracks_file_and_parent_across_insertions_and_removals() {
    let (_temp, root) = temp_root();
    let mut app = fixture(root);
    key(&mut app, KeyCode::Right);
    app.select_history(2);
    let original = app.history_selection();
    let mut fresh = app.git_history.clone();
    // The synthetic snapshot is in a non-repository. A failed refresh
    // must leave the selection, expansion and cached files intact.
    app.refresh_project_state();
    assert!(
        app.project_warning
            .as_deref()
            .unwrap()
            .contains("Git history refresh failed")
    );
    assert_eq!(app.git_history, fresh);
    assert_eq!(app.history_selection(), original);
    let mut new = fresh.commits[0].clone();
    new.sha = "c".repeat(40);
    fresh.commits.insert(0, new);
    app.apply_git_history_refresh(fresh.clone());
    assert_eq!(app.history_selection(), original);
    assert_eq!(app.git_history_selected_line, 3);
    let sha = fresh.commits[1].sha.clone();
    let mut files = app.git_history_file_cache[&sha].clone();
    files.reverse();
    app.publish_history_files(sha.clone(), Ok(files.clone()));
    assert_eq!(app.history_selection(), original);
    assert_eq!(app.git_history_selected_line, 4);
    files.remove(2);
    app.publish_history_files(sha.clone(), Ok(files));
    assert_eq!(app.git_history_selected_line, 1);
    app.select_history(3);
    fresh.commits.remove(1);
    app.apply_git_history_refresh(fresh);
    assert!(app.git_history_expanded_commit.is_none());
    assert_eq!(app.git_history_selected_line, 0);
    assert!(!app.git_history_file_cache.contains_key(&sha));
}

#[test]
fn git_history_loading_empty_failure_retry_and_superseded_publication() {
    let (_temp, root) = temp_git_root();
    let mut app = test_app(root.clone());
    app.reveal_side_panel(SidePanel::Git);
    app.git_panel_focus = GitPanelFocus::History;
    app.icon_mode = IconMode::Unicode;
    let sha = app.git_history.commits[0].sha.clone();
    key(&mut app, KeyCode::Enter);
    let stale = app.pending_history.as_ref().unwrap().1.clone();
    key(&mut app, KeyCode::Left);
    assert!(app.pending_history.is_none());
    key(&mut app, KeyCode::Enter);
    assert!(!Arc::ptr_eq(
        &stale,
        &app.pending_history.as_ref().unwrap().1
    ));
    let failure = Arc::new(OnceLock::new());
    app.pending_history = Some((sha.clone(), failure.clone()));
    let loading = buffer_to_text(&panel(&mut app, 56, 31));
    assert!(loading.contains("Loading files"));
    failure.set(Err("diagnostic".into())).unwrap();
    app.service_diffs();
    app.apply_git_history_refresh(app.git_history.clone());
    assert!(app.pending_history.is_none());
    assert_eq!(app.history_file_error.as_deref(), Some("diagnostic"));
    let failed = buffer_to_text(&panel(&mut app, 56, 31));
    assert!(failed.contains("Files unavailable · Enter to retry"));
    assert!(failed.contains("Enter retry"));
    key(&mut app, KeyCode::Enter);
    finish_diff_loads(&mut app);
    assert!(!app.git_history_file_cache[&sha].is_empty());
    assert!(app.history_file_error.is_none());
    app.publish_history_files(sha, Ok(vec![]));
    assert!(buffer_to_text(&panel(&mut app, 32, 31)).contains("No changed files"));
    app.apply_git_history_refresh(GitHistorySnapshot::default());
    assert!(buffer_to_text(&panel(&mut app, 32, 31)).contains("No commits found"));
    let mut cold = TuiApp::new(root).unwrap();
    assert!(buffer_to_text(&panel(&mut cold, 32, 31)).contains("Loading history"));
}

#[test]
fn git_history_restores_legacy_index_and_saved_path_after_delayed_load() {
    let (_temp, root) = temp_git_root();
    let history = try_load_git_history(&root).unwrap();
    save_tui_state(
        &root,
        TuiState {
            git_history_expanded_commit: Some(history.commits[0].sha.clone()),
            git_history_selected_line: Some(2),
            ..Default::default()
        },
    )
    .unwrap();
    let mut app = TuiApp::new(root.clone()).unwrap();
    app.apply_git_history_refresh(history);
    finish_diff_loads(&mut app);
    assert_eq!(app.git_history_selected_line, 2);
    let selected = app.history_selection();
    save_tui_state(&root, capture_tui_state(&app)).unwrap();
    fs::write(root.join("added"), "added").unwrap();
    commit_all(&root, "newer");
    let mut restored = TuiApp::new(root.clone()).unwrap();
    restored.apply_git_history_refresh(try_load_git_history(&root).unwrap());
    finish_diff_loads(&mut restored);
    assert_eq!(restored.git_history_selected_line, 3);
    assert_eq!(restored.history_selection(), selected);
}
