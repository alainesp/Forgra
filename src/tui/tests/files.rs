use super::*;

#[test]
fn stale_tui_owner_file_writes_synthetic_crash_report_on_acquire() {
    let (_temp, root) = temp_root();
    let owner_path = forgra_root(&root).join("tui-owner.json");
    fs::create_dir_all(owner_path.parent().unwrap()).unwrap();
    write_json(
        &owner_path,
        &TuiOwnerInfo {
            pid: 4242,
            executable: Some("old-forgra.exe".to_owned()),
            cwd: "old-cwd".to_owned(),
            started_at: OffsetDateTime::UNIX_EPOCH,
        },
    )
    .unwrap();

    let mut attempt = TuiOwnerLock::acquire(&root, &root);
    assert!(attempt.warning.is_none());
    let owner = attempt.owner.take().expect("workspace owner");
    let crashes = fs::read_dir(forgra_root(&root).join("crashes"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect::<Vec<_>>();

    assert_eq!(crashes.len(), 1);
    let report = fs::read_to_string(&crashes[0]).unwrap();
    assert!(report.contains("| Kind | tui_owner_lost |"), "{report}");
    assert!(report.contains("previous_pid=4242"), "{report}");
    assert!(
        report.contains("previous_executable=old-forgra.exe"),
        "{report}"
    );
    assert!(report.contains("previous_cwd=old-cwd"), "{report}");
    drop(owner);
}

#[test]
fn malformed_stale_tui_owner_file_writes_unknown_synthetic_crash_report_on_acquire() {
    let (_temp, root) = temp_root();
    let owner_path = forgra_root(&root).join("tui-owner.json");
    fs::create_dir_all(owner_path.parent().unwrap()).unwrap();
    fs::write(&owner_path, "{not json").unwrap();

    let mut attempt = TuiOwnerLock::acquire(&root, &root);
    assert!(attempt.warning.is_none());
    let owner = attempt.owner.take().expect("workspace owner");
    let crashes = fs::read_dir(forgra_root(&root).join("crashes"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect::<Vec<_>>();

    assert_eq!(crashes.len(), 1);
    let report = fs::read_to_string(&crashes[0]).unwrap();
    assert!(report.contains("| Kind | tui_owner_lost |"), "{report}");
    assert!(report.contains("previous_pid=unknown"), "{report}");
    assert!(report.contains("previous_executable=unknown"), "{report}");
    assert!(report.contains("previous_cwd=unknown"), "{report}");
    assert!(report.contains("previous_started_at=unknown"), "{report}");
    drop(owner);
}

#[test]
fn committed_file_diff_supports_root_and_merge_first_parent() {
    let (_temp, root) = temp_git_root();
    let root_commit = crate::git::run_git_at(&root, ["rev-list", "--max-parents=0", "HEAD"])
        .unwrap()
        .trim()
        .to_owned();
    let root_files =
        load_git_commit_files(&root, &root_commit, &short_git_sha(&root_commit)).unwrap();
    let tracked = root_files
        .iter()
        .find(|file| file.path == "tracked.txt")
        .unwrap();
    assert_eq!(tracked.parent, None);
    let root_content =
        load_git_diff_target_content(&root, &GitDiffTarget::CommitFile(Box::new(tracked.clone())));
    let GitDiffContent::Diff(root_document) = root_content else {
        panic!("expected root diff");
    };
    assert_eq!(root_document.left_title, "empty");
    assert!(root_document.right_title.contains("tracked.txt"));

    let base_branch = crate::git::run_git_at(&root, ["branch", "--show-current"])
        .unwrap()
        .trim()
        .to_owned();
    crate::git::run_git_status_at(&root, ["checkout", "-b", "feature"]).unwrap();
    fs::write(root.join("feature.txt"), "feature\n").unwrap();
    commit_all(&root, "feature file");
    crate::git::run_git_status_at(&root, ["checkout", base_branch.as_str()]).unwrap();
    fs::write(root.join("main.txt"), "main\n").unwrap();
    commit_all(&root, "main file");
    let first_parent = crate::git::run_git_at(&root, ["rev-parse", "HEAD"])
        .unwrap()
        .trim()
        .to_owned();
    crate::git::run_git_status_at(
        &root,
        ["merge", "--no-ff", "feature", "-m", "merge feature"],
    )
    .unwrap();
    let merge_commit = crate::git::run_git_at(&root, ["rev-parse", "HEAD"])
        .unwrap()
        .trim()
        .to_owned();
    let merge_files =
        load_git_commit_files(&root, &merge_commit, &short_git_sha(&merge_commit)).unwrap();

    assert!(
        merge_files
            .iter()
            .any(|file| file.parent.as_deref() == Some(first_parent.as_str())
                && file.path == "feature.txt")
    );
}

#[test]
fn explorer_filters_hidden_runtime_dirs_and_sorts_directories_first() {
    let (_temp, root) = temp_root();
    for dir in [
        ".config",
        "b-dir",
        "a-dir",
        ".git",
        ".forgra",
        "target",
        "node_modules",
    ] {
        fs::create_dir_all(root.join(dir)).unwrap();
    }
    fs::write(root.join(".env"), "x").unwrap();
    fs::write(root.join("z.txt"), "x").unwrap();
    let mut expanded = std::collections::BTreeSet::new();
    expanded.insert(root.clone());

    let rows = build_explorer_rows(&root, &expanded).unwrap();
    let names = rows
        .iter()
        .filter(|row| row.depth == 0)
        .map(|row| row.name.as_str())
        .collect::<Vec<_>>();

    assert_eq!(names, [".config", "a-dir", "b-dir", ".env", "z.txt"]);
    assert!(!names.contains(&".git"));
    assert!(!names.contains(&".forgra"));
    assert!(!names.contains(&"target"));
    assert!(!names.contains(&"node_modules"));
}

#[test]
fn explorer_expand_collapse_preserves_state() {
    let (_temp, root) = temp_root();
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(root.join("src").join("main.rs"), "fn main() {}\n").unwrap();
    let mut app = test_app(root);
    app.explorer.selected = app
        .explorer
        .rows
        .iter()
        .position(|row| row.name == "src")
        .unwrap();

    app.explorer.toggle_selected_dir().unwrap();
    assert!(app.explorer.rows.iter().any(|row| row.name == "main.rs"));

    app.explorer.selected = app
        .explorer
        .rows
        .iter()
        .position(|row| row.name == "src")
        .unwrap();
    app.explorer.toggle_selected_dir().unwrap();
    assert!(!app.explorer.rows.iter().any(|row| row.name == "main.rs"));
}

#[test]
fn explorer_t_sets_run_target_to_selected_directory() {
    let (_temp, root) = temp_root();
    let target = root.join("workspace");
    fs::create_dir_all(&target).unwrap();
    let mut app = test_app(root);
    app.explorer.selected = app
        .explorer
        .rows
        .iter()
        .position(|row| row.path == target)
        .unwrap();

    app.handle_explorer_key(KeyEvent::new(KeyCode::Char('t'), KeyModifiers::NONE));

    assert_eq!(app.target_input, target.to_string());
}

#[test]
fn stale_file_mention_candidate_refresh_is_ignored() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.composer.set_prompt("@src".to_owned());
    app.file_mention_candidate_refresh_pending = Some(2);

    app.handle_file_mention_candidates_loaded(
        1,
        vec![FileMentionCandidate {
            path: "src/main.rs".to_owned(),
            changed: false,
        }],
    );

    assert!(app.file_mention_candidates.is_empty());
    assert_eq!(app.file_mention_candidate_refresh_pending, Some(2));
    assert!(app.composer.file_completion.is_none());
}

#[test]
fn explorer_rejects_symlink_to_outside_file() {
    let (_temp, root) = temp_git_root();
    let (_outside_temp, outside) = temp_root();
    let outside_file = outside.join("secret.rs");
    fs::write(&outside_file, "fn secret() {}\n").unwrap();
    let link = root.join("secret-link.rs");
    if !create_file_symlink_if_supported(&outside_file, &link) {
        return;
    }

    let mut app = test_app(root);
    app.explorer.selected = app
        .explorer
        .rows
        .iter()
        .position(|row| row.path == link)
        .unwrap();
    let file_tabs_before = app
        .tabs
        .iter()
        .filter(|tab| matches!(&tab.kind, MainTabKind::File(_)))
        .count();

    app.handle_explorer_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));

    let file_tabs_after = app
        .tabs
        .iter()
        .filter(|tab| matches!(&tab.kind, MainTabKind::File(_)))
        .count();
    assert_eq!(file_tabs_after, file_tabs_before);
    assert!(
        app.error_message
            .as_deref()
            .is_some_and(|message| message.contains("file open blocked")),
        "{:?}",
        app.error_message
    );
}

#[test]
fn file_tabs_choose_initial_view_mode_from_extension() {
    let (_temp, root) = temp_root();
    let markdown = root.join("notes.markdown");
    let source = root.join("notes.txt");
    fs::write(&markdown, "# Notes\n").unwrap();
    fs::write(&source, "alpha\n").unwrap();
    let mut app = test_app(root);

    app.open_file_tab(markdown.clone());
    app.open_file_tab(source.clone());

    assert_eq!(
        file_tab_view_mode(&app, &markdown),
        Some(FileViewMode::Preview)
    );
    assert_eq!(
        file_tab_view_mode(&app, &source),
        Some(FileViewMode::Source)
    );
    let text = render_to_text(&mut app, 100, 20);
    assert!(text.contains("1 alpha"));
}

#[test]
fn markdown_mermaid_source_view_stays_literal_after_v() {
    let (_temp, root) = temp_root();
    let file = root.join("diagram.md");
    fs::write(
        &file,
        "# Diagram\n\n```mermaid\ngraph LR\n  A[Build] --> B[Test]\n```\n",
    )
    .unwrap();
    let mut app = test_app(root);

    app.open_file_tab(file.clone());
    app.handle_file_tab_key(KeyEvent::new(KeyCode::Char('v'), KeyModifiers::NONE));

    assert_eq!(file_tab_view_mode(&app, &file), Some(FileViewMode::Source));
    let text = render_to_text(&mut app, 100, 20);
    assert!(text.contains("3 ```mermaid"));
    assert!(text.contains("4 graph LR"));
    assert!(text.contains("5   A[Build] --> B[Test]"));
}

#[test]
fn file_tab_wraps_wide_source_lines_without_horizontal_scroll() {
    let (_temp, root) = temp_root();
    let file = root.join("wide.txt");
    fs::write(
        &file,
        "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789\n",
    )
    .unwrap();
    let mut file_tab = read_only_file_tab(&root, file.clone(), 0, 99);

    let buffer = render_file_tab_to_buffer(&mut file_tab, 34, 8);
    let inner = Rect {
        x: 1,
        y: 1,
        width: 32,
        height: 6,
    };
    let first = buffer_row_text(&buffer, inner.y, inner.x, inner.width);
    let continuation = buffer_row_text(&buffer, inner.y.saturating_add(1), inner.x, inner.width);

    assert_eq!(file_tab.horizontal_scroll, 0);
    assert!(first.starts_with("1 abcdefgh"), "first row: {first:?}");
    assert!(continuation.starts_with("  "));
    assert!(
        !continuation.starts_with("1 "),
        "continuation row should use a blank line-number gutter: {continuation:?}"
    );
    assert!(!continuation.trim().is_empty());
}

#[test]
fn file_tab_wrapping_preserves_unicode_width_and_tab_indent() {
    let (_temp, root) = temp_root();
    let file = root.join("wide-unicode.txt");
    fs::write(&file, format!("\t{} tail\n", "界".repeat(18))).unwrap();
    let mut file_tab = read_only_file_tab(&root, file.clone(), 0, 42);

    let buffer = render_file_tab_to_buffer(&mut file_tab, 24, 8);
    let inner = Rect {
        x: 1,
        y: 1,
        width: 22,
        height: 6,
    };
    let first = buffer_row_text(&buffer, inner.y, inner.x, inner.width);
    let continuation = buffer_row_text(&buffer, inner.y.saturating_add(1), inner.x, inner.width);

    assert_eq!(file_tab.horizontal_scroll, 0);
    assert!(first.starts_with("1 "), "first row: {first:?}");
    assert!(first.contains("界"), "first row: {first:?}");
    assert!(
        continuation.starts_with("  "),
        "continuation should keep a blank gutter: {continuation:?}"
    );
    assert!(!continuation.starts_with("1 "));

    let highlighted = highlighted_file_text(
        &file,
        &[format!("\t{} tail", "界".repeat(18))],
        ThemePalette::default(),
    );
    let wrapped = soft_wrap_text_with_gutter(&highlighted, 22, 2);
    let semantic = semantic_text(&wrapped);
    assert!(
        semantic
            .lines()
            .nth(1)
            .is_some_and(|line| line.starts_with("  \t")),
        "styled wrap should preserve tab indentation: {semantic:?}"
    );
}

#[test]
fn file_tab_v_does_not_toggle_non_markdown_files() {
    let (_temp, root) = temp_root();
    let file = root.join("notes.txt");
    fs::write(&file, "alpha\n").unwrap();
    let mut app = test_app(root);

    app.open_file_tab(file.clone());
    app.handle_file_tab_key(KeyEvent::new(KeyCode::Char('v'), KeyModifiers::NONE));

    assert_eq!(file_tab_view_mode(&app, &file), Some(FileViewMode::Source));
    let text = render_to_text(&mut app, 100, 20);
    assert!(text.contains("1 alpha"));
}

#[test]
fn file_tab_renders_syntax_styled_spans() {
    let (_temp, root) = temp_root();
    let file = root.join("main.rs");
    fs::write(&file, "fn main() {}\n").unwrap();
    let mut app = test_app(root);

    app.open_file_tab(file);

    let buffer = render_to_buffer(&mut app, 100, 20);
    let content = app
        .layout
        .pane_hits
        .iter()
        .find(|pane| pane.id == app.active_pane_id)
        .unwrap()
        .content;
    let has_styled_fn = (content.y.saturating_add(1)..content.y.saturating_add(content.height))
        .flat_map(|y| {
            (content.x.saturating_add(1)..content.x.saturating_add(content.width))
                .map(move |x| (x, y))
        })
        .any(|(x, y)| {
            let cell = &buffer[(x, y)];
            cell.symbol() == "f" && cell.fg != Color::Reset
        });

    assert!(has_styled_fn);
}

#[test]
fn file_tab_panel_title_is_read_only_without_path() {
    let (_temp, root) = temp_root();
    let file = root.join("README.md");
    fs::write(&file, "alpha\n").unwrap();
    let mut app = test_app(root);

    app.open_file_tab(file);

    let buffer = render_to_buffer(&mut app, 100, 20);
    let content = app
        .layout
        .pane_hits
        .iter()
        .find(|pane| pane.id == app.active_pane_id)
        .unwrap()
        .content;
    let panel_title_line = (content.x..content.x.saturating_add(content.width))
        .map(|x| buffer[(x, content.y)].symbol())
        .collect::<String>();

    assert!(panel_title_line.contains("read-only"));
    assert!(!panel_title_line.contains("README.md"));
}

#[test]
fn file_tab_reports_binary_files() {
    let (_temp, root) = temp_root();
    let file = root.join("image.png");
    fs::write(&file, [0, 1, 2, 3]).unwrap();
    let mut app = test_app(root);

    app.open_file_tab(file);

    let text = render_to_text(&mut app, 100, 20);
    assert!(text.contains("Binary file"));
}

#[test]
fn mouse_click_on_inactive_file_tab_updates_pane_selection() {
    let (_temp, root) = temp_root();
    let first = root.join("first.txt");
    let second = root.join("second.txt");
    fs::write(&first, "first\n").unwrap();
    fs::write(&second, "second\n").unwrap();
    let mut app = test_app(root);
    app.open_file_tab(first.clone());
    let first_id = app.active_tab_id().unwrap();
    app.open_file_tab(second);
    render_to_text(&mut app, 120, 24);
    let first_hit = app
        .layout
        .tab_hits
        .iter()
        .find(|hit| hit.id == first_id)
        .cloned()
        .unwrap();

    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        first_hit.x_start,
        pane_tab_strip(&app, first_hit.pane_id).y,
    ));

    assert_eq!(app.active_pane_tab_id(), Some(first_id));
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::File(tab)) if tab.path == first
    ));
}

#[test]
fn mouse_double_click_on_explorer_file_opens_file_tab() {
    let (_temp, root) = temp_root();
    let file = root.join("README.md");
    fs::write(&file, "hello\n").unwrap();
    let mut app = test_app(root);
    app.set_side_panel_visible(true);
    render_to_text(&mut app, 100, 20);
    let row = app
        .layout
        .explorer_row_hits
        .iter()
        .find(|hit| app.explorer.rows[hit.index].path == file)
        .cloned()
        .unwrap();
    let x = app.layout.side_panel.unwrap().x + 2;

    app.handle_mouse_event(mouse(MouseEventKind::Down(MouseButton::Left), x, row.y));
    let id = app.active_tab_id().unwrap();
    assert!(app.tab_by_id(id).unwrap().preview);
    assert_eq!(app.focus_pane, FocusPane::Main);
    app.handle_mouse_event(mouse(MouseEventKind::Down(MouseButton::Left), x, row.y));
    assert_eq!(app.active_tab_id(), Some(id));
    assert!(!app.tab_by_id(id).unwrap().preview);

    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::File(tab)) if tab.path == file
    ));
}

#[test]
fn markdown_source_fragments_validate_columns_and_ranges() {
    let (_temp, root) = temp_root();
    let file = root.join("read.md");
    fs::write(root.join("main.rs"), "one\ntwo\nthree").unwrap();
    fs::write(
        &file,
        "[lower](main.rs#l2) [column](main.rs#L2:3) [range](main.rs#L2C1-L3C2)\n\n[broken](main.rs#L2-invalid) [bogus](main.rs#L2Cwrong)",
    )
    .unwrap();
    let mut app = test_app(root);
    app.open_file_tab(file);
    let id = app.active_tab_id();
    for label in ["lower", "column", "range", "broken", "bogus"] {
        let buffer = render_to_buffer(&mut app, 120, 24);
        let (x, y) = text_position(&buffer, label).unwrap();
        assert!(app.activate_document_link(x, y));
        if matches!(label, "broken" | "bogus") {
            assert_eq!(app.active_tab_id(), id);
            assert!(app.error_message.take().is_some());
        } else {
            assert_ne!(app.active_tab_id(), id, "{:?}", app.error_message);
            assert!(matches!(active_tab_kind(&app), Some(MainTabKind::File(f)) if f.scroll == 1));
            app.close_active_tab();
        }
    }
}
