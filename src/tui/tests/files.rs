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

fn render_file_tab_with_palette(
    file: &mut FileTab,
    palette: ThemePalette,
    width: u16,
    height: u16,
) -> ratatui::buffer::Buffer {
    let backend = TestBackend::new(width, height);
    let mut terminal = Terminal::new(backend).unwrap();
    let area = Rect {
        x: 0,
        y: 0,
        width,
        height,
    };
    let options = TuiApp::markdown_preview_options_for_area(area, IconMode::Unicode);
    terminal
        .draw(|frame| {
            TuiApp::render_file_tab(frame, area, file, true, palette, options);
        })
        .unwrap();
    terminal.backend().buffer().clone()
}

fn buffer_foregrounds(buffer: &ratatui::buffer::Buffer, area: Rect) -> Vec<Color> {
    let mut colors = Vec::new();
    for y in area.y..area.y.saturating_add(area.height) {
        for x in area.x..area.x.saturating_add(area.width) {
            let fg = buffer[(x, y)].fg;
            if fg != Color::Reset && !colors.contains(&fg) {
                colors.push(fg);
            }
        }
    }
    colors
}

#[test]
fn file_tab_cpp_source_highlights_in_dark_and_light_themes() {
    let (_temp, root) = temp_root();
    let path = root.join("widget.cpp");
    fs::write(
        &path,
        "#include <iostream>\n// comment\nnamespace demo {\nclass Widget {\npublic:\n    int value = 42;\n    std::string name = \"widget\";\n};\n}\n",
    )
    .unwrap();
    let mut file_tab = read_only_file_tab(&root, path, 0, 0);

    let dark = render_file_tab_with_palette(&mut file_tab, ThemePalette::dark(), 80, 16);
    let light = render_file_tab_with_palette(&mut file_tab, ThemePalette::light(), 80, 16);

    assert!(
        buffer_row_text(&dark, 0, 0, 80).contains("read-only"),
        "dark title: {:?}",
        buffer_row_text(&dark, 0, 0, 80)
    );
    assert!(
        buffer_row_text(&light, 0, 0, 80).contains("read-only"),
        "light title: {:?}",
        buffer_row_text(&light, 0, 0, 80)
    );
    let inner = Rect {
        x: 1,
        y: 1,
        width: 78,
        height: 14,
    };
    let dark_colors = buffer_foregrounds(&dark, inner);
    let light_colors = buffer_foregrounds(&light, inner);
    assert!(
        dark_colors.len() >= 3,
        "dark theme should show multiple syntax colors: {dark_colors:?}"
    );
    assert!(
        light_colors.len() >= 3,
        "light theme should show multiple syntax colors: {light_colors:?}"
    );
    assert_ne!(
        dark_colors, light_colors,
        "dark and light themes should use distinct syntax palettes"
    );
}

#[test]
fn file_tab_source_cache_reuses_highlighting_without_ui_thread_io() {
    let (_temp, root) = temp_root();
    let cases = [
        (
            "main.cpp",
            "#include <iostream>\n// comment\nnamespace demo {\nclass Widget { public: int value = 42; };\n}\n",
        ),
        (
            "main.ts",
            "interface User { name: string; }\nfunction greet(u: User): string { return \"hi \" + u.name; }\n",
        ),
        (
            "Cargo.toml",
            "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
        ),
    ];
    for (name, content) in cases {
        let path = root.join(name);
        let mut source = content.to_owned();
        for index in 0..40 {
            source.push_str(&format!("// filler line {index}\n"));
        }
        fs::write(&path, source).unwrap();
        let mut tab = read_only_file_tab(&root, path, 0, 0);
        let dark = ThemePalette::dark();
        let light = ThemePalette::light();
        let options = TuiApp::markdown_preview_options_for_area(
            Rect {
                x: 0,
                y: 0,
                width: 80,
                height: 20,
            },
            IconMode::Unicode,
        );

        let _guard = crate::tui::guarded_fs::forbid_io();
        let dark_buffer = render_file_tab_with_palette(&mut tab, dark, 80, 20);
        let cache = tab
            .layout
            .inline_source
            .as_ref()
            .expect("cold render populates inline source cache");
        assert_eq!(cache.palette, dark);
        let highlighted_ptr = Arc::as_ptr(&cache.highlighted);
        let (wrapped_width, wrapped) = cache.wrapped.as_ref().expect("wrapped cache");
        assert_eq!(*wrapped_width, 78);
        let wrapped_ptr = Arc::as_ptr(wrapped);
        assert!(
            buffer_foregrounds(
                &dark_buffer,
                Rect {
                    x: 1,
                    y: 1,
                    width: 78,
                    height: 18,
                }
            )
            .len()
                >= 3
        );

        let _ = render_file_tab_with_palette(&mut tab, dark, 80, 20);
        let cache = tab.layout.inline_source.as_ref().unwrap();
        assert_eq!(Arc::as_ptr(&cache.highlighted), highlighted_ptr);
        assert_eq!(Arc::as_ptr(&cache.wrapped.as_ref().unwrap().1), wrapped_ptr);

        scroll_file_tab(&mut tab, 1, 1, dark, options, 78);
        scroll_file_tab(&mut tab, 1, 10, dark, options, 78);
        assert!(tab.scroll > 0, "{name}: expected scrolling to move");
        let cache = tab.layout.inline_source.as_ref().unwrap();
        assert_eq!(Arc::as_ptr(&cache.highlighted), highlighted_ptr);
        assert_eq!(Arc::as_ptr(&cache.wrapped.as_ref().unwrap().1), wrapped_ptr);
        let _ = render_file_tab_with_palette(&mut tab, dark, 80, 20);
        let cache = tab.layout.inline_source.as_ref().unwrap();
        assert_eq!(Arc::as_ptr(&cache.highlighted), highlighted_ptr);
        assert_eq!(Arc::as_ptr(&cache.wrapped.as_ref().unwrap().1), wrapped_ptr);
        tab.scroll = 0;

        let resized = render_file_tab_with_palette(&mut tab, dark, 100, 20);
        assert!(
            buffer_foregrounds(
                &resized,
                Rect {
                    x: 1,
                    y: 1,
                    width: 98,
                    height: 18,
                }
            )
            .len()
                >= 3
        );
        let cache = tab.layout.inline_source.as_ref().unwrap();
        assert_eq!(Arc::as_ptr(&cache.highlighted), highlighted_ptr);
        let (resized_width, resized_wrapped) = cache.wrapped.as_ref().unwrap();
        assert_eq!(*resized_width, 98);
        let resized_wrapped_ptr = Arc::as_ptr(resized_wrapped);
        assert_ne!(resized_wrapped_ptr, wrapped_ptr);
        let highlighted_before_theme = cache.highlighted.clone();
        let wrapped_before_theme = resized_wrapped.clone();

        let light_buffer = render_file_tab_with_palette(&mut tab, light, 100, 20);
        let cache = tab.layout.inline_source.as_ref().unwrap();
        assert_eq!(cache.palette, light);
        assert_ne!(
            Arc::as_ptr(&cache.highlighted),
            Arc::as_ptr(&highlighted_before_theme)
        );
        assert_ne!(
            Arc::as_ptr(&cache.wrapped.as_ref().unwrap().1),
            Arc::as_ptr(&wrapped_before_theme)
        );
        assert_ne!(
            buffer_foregrounds(
                &dark_buffer,
                Rect {
                    x: 1,
                    y: 1,
                    width: 78,
                    height: 18,
                }
            ),
            buffer_foregrounds(
                &light_buffer,
                Rect {
                    x: 1,
                    y: 1,
                    width: 98,
                    height: 18,
                }
            )
        );

        tab.replace_content(FileContent::Text(vec!["int replaced = 7;".to_owned()]));
        assert!(tab.layout.inline_source.is_none());
        let replaced = render_file_tab_with_palette(&mut tab, light, 100, 20);
        let replaced_text = (0..20)
            .map(|row| buffer_row_text(&replaced, row, 0, 100))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            replaced_text.contains("int replaced = 7;"),
            "{name}: {replaced_text}"
        );
        assert!(
            !replaced_text.contains("filler line"),
            "{name}: {replaced_text}"
        );
        assert!(tab.layout.inline_source.is_some());
        drop(_guard);
    }
}
