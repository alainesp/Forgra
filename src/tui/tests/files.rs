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
