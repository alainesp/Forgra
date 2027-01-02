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
    assert!(
        first.starts_with("1     界"),
        "first row should expand the leading tab to four visible spaces: {first:?}"
    );
    assert!(first.contains("界"), "first row: {first:?}");
    assert!(
        continuation.starts_with("      界"),
        "continuation should keep a blank gutter plus four-space hanging tab indent: {continuation:?}"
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
            .is_some_and(|line| line.starts_with("      界")),
        "styled wrap should materialize tab indentation as spaces: {semantic:?}"
    );
    assert!(
        !semantic.contains('\t'),
        "styled wrap must not emit raw tabs: {semantic:?}"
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

fn cpp_tab_fixture() -> (Vec<String>, Vec<String>) {
    let mut lines = vec!["int filler = 0;".to_owned(); 20];
    lines[0] = "\tint one = 1;".to_owned();
    lines[1] = "\t\tint two = 2;".to_owned();
    lines[2] = "\t\t\t\tint four = 4;".to_owned();
    lines[3] = "\t  u += a[j];".to_owned();
    lines[4] = "  \tx;".to_owned();
    lines[5] = "#define DCC_MAX_KEY_LENGHT\t27".to_owned();
    lines[6] = "#define BINARY_SIZE\t\t\t16".to_owned();
    lines[7] = "#define SALT_SIZE\t\t\t(11*4)".to_owned();

    let define_line = |line_number: usize, name: &str, value: &str| {
        let directive = format!("#define {name}");
        let padding = 28_usize.saturating_sub(directive.len());
        format!("{line_number:>2} {directive}{}{value}", " ".repeat(padding))
    };
    let expected = vec![
        format!("{:>2} {}{}", 1, "    ", "int one = 1;"),
        format!("{:>2} {}{}", 2, "        ", "int two = 2;"),
        format!("{:>2} {}{}", 3, "                ", "int four = 4;"),
        format!("{:>2} {}{}", 4, "      ", "u += a[j];"),
        format!("{:>2} {}{}", 5, "    ", "x;"),
        define_line(6, "DCC_MAX_KEY_LENGHT", "27"),
        define_line(7, "BINARY_SIZE", "16"),
        define_line(8, "SALT_SIZE", "(11*4)"),
    ];
    (lines, expected)
}

fn render_text_to_buffer(
    text: ratatui::text::Text<'static>,
    width: u16,
    height: u16,
) -> ratatui::buffer::Buffer {
    let backend = TestBackend::new(width, height);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal
        .draw(|frame| {
            frame.render_widget(
                ratatui::widgets::Paragraph::new(text),
                Rect {
                    x: 0,
                    y: 0,
                    width,
                    height,
                },
            );
        })
        .unwrap();
    terminal.backend().buffer().clone()
}

#[test]
fn file_tab_cpp_tabs_expand_to_visible_spaces_on_inline_and_large_paths() {
    let (_temp, root) = temp_root();
    let path = root.join("account_page.cpp");
    let (lines, expected) = cpp_tab_fixture();
    fs::write(&path, format!("{}\n", lines.join("\n"))).unwrap();
    let mut tab = read_only_file_tab(&root, path.clone(), 0, 0);
    assert!(
        matches!(tab.content, FileContent::Text(_)),
        "small fixture should load inline"
    );
    let mut large_tab = read_only_file_tab(&root, path, 0, 0);
    large_tab.replace_content(FileContent::Large(Arc::new(lines)));
    let palette = ThemePalette::dark();
    let _guard = crate::tui::guarded_fs::forbid_io();

    let cold = render_file_tab_with_palette(&mut tab, palette, 100, 12);
    let wrapped_ptr = {
        let cache = tab.layout.inline_source.as_ref().expect("inline cache");
        let (width, wrapped) = cache.wrapped.as_ref().expect("wrapped cache");
        assert_eq!(*width, 98);
        Arc::as_ptr(wrapped)
    };
    let warm = render_file_tab_with_palette(&mut tab, palette, 100, 12);
    assert_eq!(
        Arc::as_ptr(
            &tab.layout
                .inline_source
                .as_ref()
                .unwrap()
                .wrapped
                .as_ref()
                .unwrap()
                .1
        ),
        wrapped_ptr,
        "warm render should reuse wrapped inline cache"
    );

    for (index, expected_row) in expected.iter().enumerate() {
        let y = 1 + u16::try_from(index).unwrap();
        let cold_row = buffer_row_text(&cold, y, 1, 98);
        let warm_row = buffer_row_text(&warm, y, 1, 98);
        assert_eq!(cold_row, warm_row, "row {index} cold/warm mismatch");
        assert!(
            cold_row.starts_with(expected_row.as_str()),
            "row {index}: {cold_row:?} should start with {expected_row:?}"
        );
        assert!(
            !cold_row.contains('\t'),
            "row {index} must render spaces, not tabs: {cold_row:?}"
        );
    }
    let cold_row0 = buffer_row_text(&cold, 1, 1, 98);
    let token_column = cold_row0.find("int one").expect("line 1 token");
    assert_ne!(
        cold[(1 + u16::try_from(token_column).unwrap(), 1)].fg,
        Color::Reset,
        "tab-indented token should keep syntax foreground"
    );
    assert!(
        buffer_foregrounds(
            &cold,
            Rect {
                x: 1,
                y: 1,
                width: 98,
                height: 10,
            }
        )
        .len()
            >= 2,
        "syntax colors should remain present"
    );

    let options = TuiApp::markdown_preview_options_for_area(
        Rect {
            x: 0,
            y: 0,
            width: 100,
            height: 12,
        },
        IconMode::Unicode,
    );
    let render = file_tab_render_text(&mut large_tab, palette, options);
    let wrapped = wrap_file_tab_text(&render, 98);
    let semantic = semantic_text(&wrapped);
    assert!(
        !semantic.contains('\t'),
        "large wrapped text must not contain raw tabs: {semantic:?}"
    );
    for (index, expected_row) in expected.iter().enumerate() {
        assert!(
            semantic
                .lines()
                .nth(index)
                .is_some_and(|line| line.starts_with(expected_row.as_str())),
            "large row {index} mismatch: {semantic:?}"
        );
    }
    let large_buffer = render_text_to_buffer(wrapped, 98, 8);
    for (index, expected_row) in expected.iter().enumerate() {
        let y = u16::try_from(index).unwrap();
        let row = buffer_row_text(&large_buffer, y, 0, 98);
        assert!(
            row.starts_with(expected_row.as_str()),
            "large buffer row {index}: {row:?} should start with {expected_row:?}"
        );
        assert!(!row.contains('\t'), "large row {index} leaked a tab");
    }
    drop(_guard);
}

#[test]
fn file_tab_cpp_tab_stop_columns_ignore_line_number_digit_count() {
    let (_temp, root) = temp_root();
    let path = root.join("attack.h");
    let mut lines = vec!["int filler = 0;".to_owned(); 120];
    lines[0] = "#define DCC_MAX_KEY_LENGHT\t27".to_owned();
    lines[9] = "#define BINARY_SIZE\t\t\t16".to_owned();
    lines[99] = "#define SALT_SIZE\t\t\t(11*4)".to_owned();
    fs::write(&path, format!("{}\n", lines.join("\n"))).unwrap();
    let mut tab = read_only_file_tab(&root, path, 0, 0);
    let palette = ThemePalette::dark();

    let options = TuiApp::markdown_preview_options_for_area(
        Rect {
            x: 0,
            y: 0,
            width: 80,
            height: 10,
        },
        IconMode::Unicode,
    );
    let render = file_tab_render_text(&mut tab, palette, options);
    let wrapped = wrap_file_tab_text(&render, 78);
    let semantic = semantic_text(&wrapped);
    assert!(
        !semantic.contains('\t'),
        "wrapped semantic text must not contain raw tabs"
    );
    let semantic_lines = semantic.lines().collect::<Vec<_>>();
    assert_eq!(semantic_lines.len(), lines.len());
    for (index, value) in [(0, "27"), (9, "16"), (99, "(11*4)")] {
        let line = semantic_lines[index];
        let column = unicode_width::UnicodeWidthStr::width(&line[..line.find(value).unwrap()]);
        assert_eq!(
            column,
            32,
            "line {} value {value:?} column in {line:?}",
            index + 1
        );
    }

    let _guard = crate::tui::guarded_fs::forbid_io();
    for (scroll, value) in [(0, "27"), (9, "16"), (99, "(11*4)")] {
        tab.scroll = scroll;
        let buffer = render_file_tab_with_palette(&mut tab, palette, 80, 6);
        let row = buffer_row_text(&buffer, 1, 1, 78);
        let column = row.find(value).unwrap();
        assert_eq!(
            column,
            32,
            "rendered line {} value {value:?} in {row:?}",
            scroll + 1
        );
        assert!(!row.contains('\t'), "rendered row leaked tab: {row:?}");
    }
    let warm = render_file_tab_with_palette(&mut tab, palette, 80, 6);
    assert!(
        token_row_has_foreground(&warm),
        "warm render should retain syntax colors"
    );
    drop(_guard);
}

fn token_row_has_foreground(buffer: &ratatui::buffer::Buffer) -> bool {
    buffer_foregrounds(
        buffer,
        Rect {
            x: 1,
            y: 1,
            width: 78,
            height: 4,
        },
    )
    .len()
        >= 2
}

#[test]
fn file_tab_oversized_tab_indented_line_uses_plain_fallback_and_visible_spaces() {
    let (_temp, root) = temp_root();
    let path = root.join("huge_line.cpp");
    let long_line = format!("\t{}", "x".repeat(SYNTAX_HIGHLIGHT_LINE_BYTE_LIMIT + 100));
    fs::write(&path, format!("{long_line}\n}}\n")).unwrap();
    let mut tab = read_only_file_tab(&root, path, 0, 0);
    assert!(
        matches!(tab.content, FileContent::Text(_)),
        "oversized-line fixture should stay inline"
    );
    let _guard = crate::tui::guarded_fs::forbid_io();

    let buffer = render_file_tab_with_palette(&mut tab, ThemePalette::dark(), 60, 6);
    let row = buffer_row_text(&buffer, 1, 1, 58);
    assert!(
        row.starts_with("1     xxxx"),
        "oversized plain fallback should expand its leading tab: {row:?}"
    );
    assert!(!row.contains('\t'), "row leaked tab: {row:?}");
    let all_rows = (0..6)
        .map(|y| buffer_row_text(&buffer, y, 0, 60))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        !all_rows.contains('\t'),
        "buffer cells must not contain raw tabs: {all_rows:?}"
    );
    drop(_guard);
}

#[test]
fn file_tab_and_transcript_file_tab_preserve_scroll_across_temporary_size_changes() {
    let (_temp, root) = temp_root();
    let palette = ThemePalette::dark();

    // 1. Regular FileTab: narrow width produces more wrapped lines than wide width.
    // Scrolling near the bottom while narrow, rendering wider, and returning narrow restores scroll.
    let path = root.join("wrapped.txt");
    let content = (1..=30)
        .map(|i| format!("line {i:02} {}", "abcdefghij".repeat(6)))
        .collect::<Vec<_>>()
        .join("\n");
    fs::write(&path, &content).unwrap();
    let mut tab = read_only_file_tab(&root, path, 0, 0);
    let _ = render_file_tab_with_palette(&mut tab, palette, 30, 10);
    tab.scroll = 55;
    let narrow_before = render_file_tab_with_palette(&mut tab, palette, 30, 10);
    assert_eq!(tab.scroll, 55);

    // Wide render clamps display to fewer wrapped rows without mutating stored tab.scroll.
    let _ = render_file_tab_with_palette(&mut tab, palette, 120, 10);
    assert_eq!(
        tab.scroll, 55,
        "temporary wider viewport must not destructively clamp FileTab.scroll"
    );
    let narrow_after = render_file_tab_with_palette(&mut tab, palette, 30, 10);
    assert_eq!(
        buffer_row_text(&narrow_after, 1, 1, 28),
        buffer_row_text(&narrow_before, 1, 1, 28)
    );

    // While clamped at wide width, the first scroll-up tick moves immediately from clamped top.
    let wide_options =
        TuiApp::markdown_preview_options_for_area(Rect::new(0, 0, 120, 10), IconMode::Unicode);
    let wide_max = file_tab_max_scroll(&mut tab, palette, wide_options, 118);
    assert!(tab.scroll > wide_max);
    scroll_file_tab(&mut tab, -1, 1, palette, wide_options, 118);
    assert_eq!(tab.scroll, wide_max.saturating_sub(1));

    // 2. Transcript FileTab: non-destructive clamping across taller viewport restores scroll.
    let transcript_path = forgra_root(&root).join("codex-sessions").join("t.md");
    fs::create_dir_all(transcript_path.parent().unwrap()).unwrap();
    let transcript_body = (1..=60)
        .map(|i| format!("transcript row {i:02}"))
        .collect::<Vec<_>>()
        .join("\n");
    fs::write(
        &transcript_path,
        encoded_transcript(&TranscriptEvent::agent(transcript_body)),
    )
    .unwrap();
    let mut app = test_app(root.clone());
    let mut file_tab = read_only_file_tab(&root, transcript_path, 35, 0);
    file_tab.transcript_max_scroll = Some(0);
    let tab_id = app.push_tab(MainTabKind::File(file_tab));

    // Render at shorter height (20), then taller height (45 where max_scroll < 35), then back to 20.
    let short_before = render_to_buffer(&mut app, 100, 20);
    assert_eq!(
        match &app.tab_by_id(tab_id).unwrap().kind {
            MainTabKind::File(f) => f.scroll,
            _ => unreachable!(),
        },
        35
    );
    let _ = render_to_buffer(&mut app, 100, 45);
    assert_eq!(
        match &app.tab_by_id(tab_id).unwrap().kind {
            MainTabKind::File(f) => f.scroll,
            _ => unreachable!(),
        },
        35,
        "taller viewport must not destructively clamp transcript FileTab.scroll"
    );
    let short_after = render_to_buffer(&mut app, 100, 20);
    assert_eq!(
        buffer_to_text(&short_after),
        buffer_to_text(&short_before),
        "returning to previous height restores exact transcript FileTab lines"
    );
}
