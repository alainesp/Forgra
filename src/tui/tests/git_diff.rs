use super::*;

#[test]
fn git_diff_fallback_messages_stay_explicit() {
    assert_eq!(
        git_diff_fallback_message(&GitDiffContent::Unsupported("conflict".to_owned())),
        "conflict"
    );
    assert_eq!(
        git_diff_fallback_message(&GitDiffContent::Binary),
        "Binary file. Diff preview is unavailable."
    );
    assert_eq!(
        git_diff_fallback_message(&GitDiffContent::TooLarge(42)),
        format!("File is too large to preview (42 bytes, limit {FILE_SIZE_LIMIT} bytes).")
    );
    assert_eq!(
        git_diff_fallback_message(&GitDiffContent::Unreadable("denied".to_owned())),
        "Could not read git change: denied"
    );
}

#[test]
fn dashboard_g_no_longer_opens_git_diff() {
    let (_temp, root) = temp_git_root();
    fs::write(root.join("tracked.txt"), "changed\n").unwrap();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.focus_pane = FocusPane::Main;

    app.handle_key(
        KeyEvent::new(KeyCode::Char('g'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert!(
        app.tabs
            .iter()
            .all(|tab| !matches!(tab.kind, MainTabKind::GitDiff(_)))
    );
}

#[test]
fn diff_alignment_classifies_rows() {
    assert_eq!(
        align_diff_lines(&["same".to_owned()], &["same".to_owned()])[0].kind,
        DiffRowKind::Unchanged
    );
    assert_eq!(
        align_diff_lines(&[], &["added".to_owned()])[0].kind,
        DiffRowKind::Added
    );
    assert_eq!(
        align_diff_lines(&["deleted".to_owned()], &[])[0].kind,
        DiffRowKind::Deleted
    );
    assert_eq!(
        align_diff_lines(&["old".to_owned()], &["new".to_owned()])[0].kind,
        DiffRowKind::Deleted
    );
}

#[test]
fn diff_intraline_emphasis_expands_replacements_to_snake_subwords() {
    let row = DiffRow {
        left: Some(diff_line_for_test(1, "let cwd = current_utf8_dir()?;")),
        right: Some(diff_line_for_test(1, "let base = current_state_base()?;")),
        kind: DiffRowKind::Modified,
    };

    assert_eq!(
        diff_emphasis_ranges(&row, DiffSide::Left),
        vec![4..7, 18..26]
    );
    assert_eq!(
        diff_emphasis_ranges(&row, DiffSide::Right),
        vec![4..8, 19..29]
    );
}

#[test]
fn diff_intraline_emphasis_expands_replacements_to_camel_subwords() {
    let row = DiffRow {
        left: Some(diff_line_for_test(1, "let value = currentUtf8Dir();")),
        right: Some(diff_line_for_test(1, "let value = currentStateBase();")),
        kind: DiffRowKind::Modified,
    };

    assert_eq!(diff_emphasis_ranges(&row, DiffSide::Left), vec![19..26]);
    assert_eq!(diff_emphasis_ranges(&row, DiffSide::Right), vec![19..28]);
}

#[test]
fn diff_intraline_emphasis_keeps_acronym_digits_with_subword() {
    let row = DiffRow {
        left: Some(diff_line_for_test(1, "let value = HTTPServer2();")),
        right: Some(diff_line_for_test(1, "let value = HTTPClient2();")),
        kind: DiffRowKind::Modified,
    };

    assert_eq!(diff_emphasis_ranges(&row, DiffSide::Left), vec![16..23]);
    assert_eq!(diff_emphasis_ranges(&row, DiffSide::Right), vec![16..23]);
}

#[test]
fn diff_intraline_emphasis_keeps_pure_insertions_and_deletions_character_level() {
    let inserted = DiffRow {
        left: Some(diff_line_for_test(1, "word")),
        right: Some(diff_line_for_test(1, "woXrd")),
        kind: DiffRowKind::Modified,
    };
    let deleted = DiffRow {
        left: Some(diff_line_for_test(1, "woXrd")),
        right: Some(diff_line_for_test(1, "word")),
        kind: DiffRowKind::Modified,
    };

    assert!(diff_emphasis_ranges(&inserted, DiffSide::Left).is_empty());
    assert_eq!(diff_emphasis_ranges(&inserted, DiffSide::Right), vec![2..3]);
    assert_eq!(diff_emphasis_ranges(&deleted, DiffSide::Left), vec![2..3]);
    assert!(diff_emphasis_ranges(&deleted, DiffSide::Right).is_empty());
}

#[test]
fn diff_intraline_emphasis_marks_added_and_deleted_whole_lines() {
    let added = DiffRow {
        left: None,
        right: Some(diff_line_for_test(1, "added")),
        kind: DiffRowKind::Added,
    };
    let deleted = DiffRow {
        left: Some(diff_line_for_test(1, "deleted")),
        right: None,
        kind: DiffRowKind::Deleted,
    };

    assert_eq!(diff_emphasis_ranges(&added, DiffSide::Right), vec![0..5]);
    assert!(diff_emphasis_ranges(&added, DiffSide::Left).is_empty());
    assert_eq!(diff_emphasis_ranges(&deleted, DiffSide::Left), vec![0..7]);
    assert!(diff_emphasis_ranges(&deleted, DiffSide::Right).is_empty());
}

#[test]
fn diff_intraline_emphasis_ignores_unchanged_rows() {
    let row = DiffRow {
        left: Some(diff_line_for_test(1, "same")),
        right: Some(diff_line_for_test(1, "same")),
        kind: DiffRowKind::Unchanged,
    };

    assert!(diff_emphasis_ranges(&row, DiffSide::Left).is_empty());
    assert!(diff_emphasis_ranges(&row, DiffSide::Right).is_empty());
}

#[test]
fn diff_intraline_emphasis_long_line_fallback_uses_common_edges() {
    let prefix = "a".repeat(DIFF_INTRALINE_DIFF_BYTE_LIMIT + 8);
    let suffix = "z".repeat(8);
    let left = format!("{prefix}old{suffix}");
    let right = format!("{prefix}new{suffix}");
    let row = DiffRow {
        left: Some(diff_line_for_test(1, &left)),
        right: Some(diff_line_for_test(1, &right)),
        kind: DiffRowKind::Modified,
    };
    let start = prefix.chars().count();

    assert_eq!(
        diff_emphasis_ranges(&row, DiffSide::Left),
        vec![start..start + 3]
    );
    assert_eq!(
        diff_emphasis_ranges(&row, DiffSide::Right),
        vec![start..start + 3]
    );
}

#[test]
fn git_diff_content_uses_context_aware_sources() {
    let (_temp, root) = temp_git_root();
    fs::write(root.join("tracked.txt"), "staged\n").unwrap();
    crate::git::run_git_status_at(&root, ["add", "tracked.txt"]).unwrap();
    fs::write(root.join("tracked.txt"), "worktree\n").unwrap();
    fs::write(root.join("empty_index.txt"), "").unwrap();
    crate::git::run_git_status_at(&root, ["add", "empty_index.txt"]).unwrap();
    fs::write(root.join("empty_index.txt"), "worktree empty\n").unwrap();
    fs::write(root.join("untracked.txt"), "new\n").unwrap();
    fs::remove_file(root.join("delete_me.txt")).unwrap();
    crate::git::run_git_status_at(&root, ["mv", "rename_old.txt", "rename_new.txt"]).unwrap();

    let staged = diff_document(&root, GitFileStatus::Staged, "tracked.txt", None);
    assert_side_text(&staged, DiffSideForTest::Left, &["base"]);
    assert_side_text(&staged, DiffSideForTest::Right, &["staged"]);

    let unstaged = diff_document(&root, GitFileStatus::Unstaged, "tracked.txt", None);
    assert_side_text(&unstaged, DiffSideForTest::Left, &["staged"]);
    assert_side_text(&unstaged, DiffSideForTest::Right, &["worktree"]);

    let empty_index = diff_document(&root, GitFileStatus::Unstaged, "empty_index.txt", None);
    assert_side_text(&empty_index, DiffSideForTest::Left, &[]);
    assert_side_text(&empty_index, DiffSideForTest::Right, &["worktree empty"]);

    let untracked = diff_document(&root, GitFileStatus::Untracked, "untracked.txt", None);
    assert_side_text(&untracked, DiffSideForTest::Left, &[]);
    assert_side_text(&untracked, DiffSideForTest::Right, &["new"]);

    let deleted = diff_document(&root, GitFileStatus::Deleted, "delete_me.txt", None);
    assert_side_text(&deleted, DiffSideForTest::Left, &["delete"]);
    assert_side_text(&deleted, DiffSideForTest::Right, &[]);

    let renamed = diff_document(
        &root,
        GitFileStatus::Renamed,
        "rename_new.txt",
        Some("rename_old.txt"),
    );
    assert_side_text(&renamed, DiffSideForTest::Left, &["rename"]);
    assert_side_text(&renamed, DiffSideForTest::Right, &["rename"]);
}

#[test]
fn git_diff_content_rejects_unsafe_paths_before_loading() {
    let (_temp, root) = temp_git_root();
    let absolute_tracked = root.join("tracked.txt").to_string();

    assert_unreadable_git_diff_content(
        load_git_diff_content(
            &root,
            &GitChangeEntry {
                path: "../secret.txt".to_owned(),
                old_path: None,
                status: GitFileStatus::Untracked,
            },
        ),
        "parent path components are not allowed",
    );
    assert_unreadable_git_diff_content(
        load_git_diff_content(
            &root,
            &GitChangeEntry {
                path: absolute_tracked,
                old_path: None,
                status: GitFileStatus::Untracked,
            },
        ),
        "absolute paths are not allowed",
    );
    assert_unreadable_git_diff_content(
        load_git_diff_content(
            &root,
            &GitChangeEntry {
                path: "tracked.txt".to_owned(),
                old_path: Some("../secret.txt".to_owned()),
                status: GitFileStatus::Staged,
            },
        ),
        "invalid git object path",
    );

    let (_outside_temp, outside) = temp_root();
    fs::write(outside.join("secret.txt"), "secret\n").unwrap();
    if create_dir_symlink_if_supported(&outside, &root.join("linked")) {
        assert_unreadable_git_diff_content(
            load_git_diff_content(
                &root,
                &GitChangeEntry {
                    path: "linked/secret.txt".to_owned(),
                    old_path: None,
                    status: GitFileStatus::Untracked,
                },
            ),
            "escapes allowed root",
        );
    }
}

#[test]
fn git_diff_hunks_use_contiguous_changed_rows() {
    let document = synthetic_diff_document(
        &["same-0", "value-old-1", "same-1", "value-old-2", "same-2"],
        &["same-0", "value-new-1", "same-1", "value-new-2", "same-2"],
    );

    assert!(diff_hunk_starts(&document.rows).eq([1, 3]));
}

#[test]
fn git_diff_no_hunk_starts_at_top_and_reports_no_current_hunk() {
    let document = synthetic_diff_document(&["same"], &["same"]);
    assert!(diff_hunk_starts(&document.rows).next().is_none());
    let mut tab = synthetic_diff_tab(document);
    navigate_git_diff_hunk(&mut tab, 1, 120);
    assert_eq!((tab.cursor, tab.scroll, tab.hunk_index), (0, 0, None));
    assert_eq!(tab.cursor_anchor, tab.viewport_anchor);
    assert_eq!(tab.cursor_anchor.unwrap().old_line, Some(1));
}

#[test]
fn git_diff_initial_scroll_opens_with_context_before_first_hunk() {
    let document = synthetic_diff_document(
        &["same-0", "same-1", "same-2", "same-3", "old"],
        &["same-0", "same-1", "same-2", "same-3", "new"],
    );
    let tab = synthetic_diff_tab(document);

    assert_eq!((tab.cursor, tab.scroll, tab.hunk_index), (4, 1, Some(0)));
    assert_eq!(tab.cursor_anchor.unwrap().old_line, Some(5));
    assert_eq!(tab.viewport_anchor.unwrap().old_line, Some(2));
}

#[test]
fn git_diff_hunk_navigation_clamps_to_edges() {
    let document = synthetic_diff_document(
        &["same-0", "value-old-1", "same-1", "value-old-2", "same-2"],
        &["same-0", "value-new-1", "same-1", "value-new-2", "same-2"],
    );
    let mut tab = synthetic_diff_tab(document);

    navigate_git_diff_hunk(&mut tab, -1, 120);
    assert_eq!(tab.scroll, 0);
    assert_eq!(tab.hunk_index, Some(0));
    navigate_git_diff_hunk(&mut tab, 1, 120);
    assert_eq!(tab.cursor, 3);
    assert_eq!(tab.hunk_index, Some(1));
    navigate_git_diff_hunk(&mut tab, 1, 120);
    assert_eq!(tab.cursor, 3);
    assert_eq!(tab.hunk_index, Some(1));
    navigate_git_diff_hunk(&mut tab, -1, 120);
    assert_eq!(tab.scroll, 0);
    assert_eq!(tab.hunk_index, Some(0));
}

#[test]
fn git_diff_hunk_navigation_advances_through_context_overlap() {
    let hunk_count = 27;
    let rows = (0..hunk_count)
        .flat_map(|index| {
            [
                DiffRow {
                    left: Some(diff_line_for_test(index * 2 + 1, "old")),
                    right: Some(diff_line_for_test(index * 2 + 1, "new")),
                    kind: DiffRowKind::Modified,
                },
                DiffRow {
                    left: Some(diff_line_for_test(index * 2 + 2, "same")),
                    right: Some(diff_line_for_test(index * 2 + 2, "same")),
                    kind: DiffRowKind::Unchanged,
                },
            ]
        })
        .collect::<Vec<_>>();
    let document = GitDiffDocument {
        large: false,
        clean: false,
        newline_note: String::new(),
        left_title: "left.rs".to_owned(),
        right_title: "right.rs".to_owned(),
        left_path: Some(Utf8PathBuf::from("left.rs")),
        right_path: Some(Utf8PathBuf::from("right.rs")),
        rows,
    };
    let mut tab = synthetic_diff_tab(document);

    for expected in 1..hunk_count {
        navigate_git_diff_hunk(&mut tab, 1, 120);
        assert_eq!(tab.hunk_index, Some(expected));
    }
    assert_eq!(tab.cursor, (hunk_count - 1) * 2);
    navigate_git_diff_hunk(&mut tab, 1, 120);
    assert_eq!(tab.hunk_index, Some(hunk_count - 1));
    assert_eq!(tab.cursor, (hunk_count - 1) * 2);
}

#[test]
fn git_diff_wrapped_tints_switch_themes_without_repaint_io() {
    let (_temp, root) = temp_root();
    let long = "added ".repeat(16);
    for layout in [GitDiffLayoutMode::Split, GitDiffLayoutMode::Unified] {
        let mut app = test_app(root.clone());
        let mut tab = synthetic_diff_tab(synthetic_diff_document(&[], &["first", &long]));
        tab.layout_mode = layout;
        app.push_tab(MainTabKind::GitDiff(tab));
        let _guard = super::super::guarded_fs::forbid_io();
        for palette in [
            ThemePalette::default_theme(),
            ThemePalette::dark(),
            ThemePalette::high_contrast(),
            ThemePalette::light(),
            parse_tui_config(
                r##"{"colors":{"diff_add_bg":"#005000","diff_delete_bg":"#500000"}}"##,
            )
            .unwrap()
            .theme,
        ] {
            app.palette = palette;
            app.service_diffs();
            finish_diff_loads(&mut app);
            let tint = diff_row_background(DiffRowKind::Added, DiffSide::Right, palette).unwrap();
            for _ in 0..2 {
                let buffer = render_to_buffer(&mut app, 76, 36);
                let (left, right) = diff_content_areas(&app);
                let start = if layout == GitDiffLayoutMode::Split {
                    right.x
                } else {
                    left.x
                };
                let y = find_buffer_row_containing(&buffer, right, "added").unwrap();
                for line in [y, y + 1] {
                    assert_eq!(buffer[(start, line)].bg, tint);
                    assert!((start..right.right()).any(|x| {
                        let cell = &buffer[(x, line)];
                        cell.symbol() == "a" && cell.bg == tint
                    }));
                }
                assert_eq!(buffer[(right.right() - 1, y + 1)].bg, tint);
            }
        }
    }
}

#[test]
fn git_diff_changed_background_fills_affected_pane_width() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.push_tab(MainTabKind::GitDiff(synthetic_diff_tab(
        synthetic_diff_document(&["let flag = true;"], &["let flag = false;"]),
    )));

    let buffer = render_to_buffer(&mut app, 180, 24);
    let (left_inner, right_inner) = diff_content_areas(&app);
    let y = left_inner.y;
    let row_background =
        diff_row_background(DiffRowKind::Modified, DiffSide::Left, app.palette).unwrap();
    assert_ne!(row_background, app.palette.diff_modify_bg);
    assert_eq!(
        buffer[(left_inner.x + left_inner.width - 1, y)].bg,
        row_background
    );
    assert_eq!(
        buffer[(right_inner.x + right_inner.width - 1, y)].bg,
        diff_row_background(DiffRowKind::Modified, DiffSide::Right, app.palette).unwrap()
    );
    let has_styled_syntax_on_row_background =
        (left_inner.x..left_inner.x + left_inner.width).any(|x| {
            let cell = &buffer[(x, y)];
            cell.symbol() == "l" && cell.fg != Color::Reset && cell.bg == row_background
        });
    assert!(has_styled_syntax_on_row_background);
    let has_styled_syntax_on_inline_background = (left_inner.x..left_inner.x + left_inner.width)
        .any(|x| {
            let cell = &buffer[(x, y)];
            cell.symbol() == "t" && cell.fg != Color::Reset && cell.bg == Color::Rgb(110, 58, 54)
        });
    assert!(has_styled_syntax_on_inline_background);
}

#[test]
fn git_diff_wrapped_changed_word_tints_preserve_line_backgrounds_without_io() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    let prefix = "unchanged ".repeat(10);
    let document = synthetic_diff_document(&[&format!("{prefix}old")], &[&format!("{prefix}new")]);
    let mut tab = synthetic_diff_tab(document);
    tab.layout_mode = GitDiffLayoutMode::Split;
    app.push_tab(MainTabKind::GitDiff(tab));
    let _guard = super::super::guarded_fs::forbid_io();
    for (palette, deleted_line, added_line, deleted_word, added_word) in diff_word_tint_cases() {
        app.palette = palette;
        app.service_diffs();
        finish_diff_loads(&mut app);
        for _ in 0..2 {
            let buffer = render_to_buffer(&mut app, 76, 36);
            let (left_inner, right_inner) = diff_content_areas(&app);
            let left_first_y = find_buffer_row_containing(&buffer, left_inner, "unchanged")
                .unwrap_or_else(|| {
                    panic!(
                        "first deleted row missing:\n{}",
                        buffer_area_text(&buffer, left_inner)
                    )
                });
            let right_first_y = find_buffer_row_containing(&buffer, right_inner, "unchanged")
                .unwrap_or_else(|| {
                    panic!(
                        "first added row missing:\n{}",
                        buffer_area_text(&buffer, right_inner)
                    )
                });
            let left_y =
                find_buffer_row_containing(&buffer, left_inner, "old").unwrap_or_else(|| {
                    panic!(
                        "wrapped deleted word missing:\n{}",
                        buffer_area_text(&buffer, left_inner)
                    )
                });
            let right_y =
                find_buffer_row_containing(&buffer, right_inner, "new").unwrap_or_else(|| {
                    panic!(
                        "wrapped added word missing:\n{}",
                        buffer_area_text(&buffer, right_inner)
                    )
                });
            assert!(left_y > left_first_y, "deleted word did not wrap");
            assert!(right_y > right_first_y, "added word did not wrap");
            let row_symbols = |area: Rect, y: u16, background: Color| {
                (area.x..area.x + area.width)
                    .filter_map(|x| {
                        let cell = &buffer[(x, y)];
                        (cell.bg == background).then(|| cell.symbol().to_owned())
                    })
                    .collect::<String>()
            };
            assert!(
                row_symbols(left_inner, left_y, deleted_word).contains("old"),
                "wrapped deleted word background changed for {palette:?}"
            );
            assert!(
                row_symbols(right_inner, right_y, added_word).contains("new"),
                "wrapped added word background changed for {palette:?}"
            );
            assert!(
                !row_symbols(left_inner, left_y, deleted_line).is_empty(),
                "wrapped deleted line background changed for {palette:?}"
            );
            assert!(
                !row_symbols(right_inner, right_y, added_line).is_empty(),
                "wrapped added line background changed for {palette:?}"
            );
            assert_eq!(
                buffer[(left_inner.x + left_inner.width - 1, left_first_y)].bg,
                deleted_line,
                "left first row background changed for {palette:?}"
            );
            assert_eq!(
                buffer[(right_inner.x + right_inner.width - 1, right_first_y)].bg,
                added_line,
                "right first row background changed for {palette:?}"
            );
        }
    }
}

#[test]
fn git_diff_wraps_changed_rows_and_preserves_backgrounds() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    let document = GitDiffDocument {
        large: false,
        clean: false,
        newline_note: String::new(),
        left_title: "left.rs".to_owned(),
        right_title: "right.rs".to_owned(),
        left_path: Some(Utf8PathBuf::from("left.rs")),
        right_path: Some(Utf8PathBuf::from("right.rs")),
        rows: vec![
            DiffRow {
                left: Some(diff_line_for_test(
                    1,
                    "deleted deleted deleted deleted deleted deleted deleted",
                )),
                right: None,
                kind: DiffRowKind::Deleted,
            },
            DiffRow {
                left: None,
                right: Some(diff_line_for_test(
                    1,
                    "added added added added added added added added",
                )),
                kind: DiffRowKind::Added,
            },
            DiffRow {
                left: Some(diff_line_for_test(2, "old value")),
                right: Some(diff_line_for_test(
                    2,
                    "new replacement replacement replacement replacement",
                )),
                kind: DiffRowKind::Modified,
            },
        ],
    };
    let mut tab = synthetic_diff_tab(document);
    tab.layout_mode = GitDiffLayoutMode::Split;
    app.push_tab(MainTabKind::GitDiff(tab));

    let buffer = render_to_buffer(&mut app, 76, 36);
    let (left_inner, right_inner) = diff_content_areas(&app);
    let delete_y =
        find_buffer_row_containing(&buffer, left_inner, "deleted").unwrap_or_else(|| {
            panic!(
                "deleted row missing:\n{}",
                buffer_area_text(&buffer, left_inner)
            )
        });
    let add_y = find_buffer_row_containing(&buffer, right_inner, "added").unwrap_or_else(|| {
        panic!(
            "added row missing:\n{}",
            buffer_area_text(&buffer, right_inner)
        )
    });
    let modify_y =
        find_buffer_row_containing(&buffer, right_inner, "replacement").unwrap_or_else(|| {
            panic!(
                "modified row missing:\n{}",
                buffer_area_text(&buffer, right_inner)
            )
        });
    let delete_bg = diff_row_background(DiffRowKind::Deleted, DiffSide::Left, app.palette).unwrap();
    let add_bg = diff_row_background(DiffRowKind::Added, DiffSide::Right, app.palette).unwrap();
    let modify_bg =
        diff_row_background(DiffRowKind::Modified, DiffSide::Right, app.palette).unwrap();

    assert!(
        add_y > delete_y,
        "added row should render after deleted visual rows"
    );
    assert!(
        modify_y > add_y,
        "modified row should render after added visual rows"
    );
    assert_eq!(
        buffer[(left_inner.x + left_inner.width - 1, delete_y + 1)].bg,
        delete_bg
    );
    assert_eq!(
        buffer[(right_inner.x + right_inner.width - 1, add_y + 1)].bg,
        add_bg
    );
    assert_eq!(
        buffer[(right_inner.x + right_inner.width - 1, modify_y + 1)].bg,
        modify_bg
    );
}

#[test]
fn git_diff_wrap_keeps_side_by_side_rows_aligned() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    let mut tab = synthetic_diff_tab(synthetic_diff_document(
        &["short old", "second old"],
        &[
            "long new text that wraps wraps wraps wraps wraps wraps",
            "second new",
        ],
    ));
    tab.layout_mode = GitDiffLayoutMode::Split;
    app.push_tab(MainTabKind::GitDiff(tab));

    let buffer = render_to_buffer(&mut app, 76, 36);
    let (left_inner, right_inner) = diff_content_areas(&app);
    let first_y =
        find_buffer_row_containing(&buffer, right_inner, "long·new").unwrap_or_else(|| {
            panic!(
                "first row missing:\n{}",
                buffer_area_text(&buffer, right_inner)
            )
        });
    let left_second_y = find_buffer_row_containing(&buffer, left_inner, "second old")
        .unwrap_or_else(|| {
            panic!(
                "left second row missing:\n{}",
                buffer_area_text(&buffer, left_inner)
            )
        });
    let right_second_y = find_buffer_row_containing(&buffer, right_inner, "second new")
        .unwrap_or_else(|| {
            panic!(
                "right second row missing:\n{}",
                buffer_area_text(&buffer, right_inner)
            )
        });
    let row_background =
        diff_row_background(DiffRowKind::Added, DiffSide::Left, app.palette).unwrap();

    assert!(right_second_y > first_y + 1);
    assert_eq!(left_second_y, right_second_y);
    assert_eq!(
        buffer[(left_inner.x + left_inner.width - 1, first_y + 1)].bg,
        row_background
    );
}

#[test]
fn git_diff_header_controls_render_hunk_state() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.push_tab(MainTabKind::GitDiff(synthetic_diff_tab(
        synthetic_diff_document(
            &["same-0", "old-1", "same-1", "old-2", "same-2"],
            &["same-0", "new-1", "same-1", "new-2", "same-2"],
        ),
    )));

    let buffer = render_to_buffer(&mut app, 120, 24);
    let (_, right_inner) = diff_content_areas(&app);
    let toolbar = buffer_row_text(&buffer, right_inner.y.saturating_sub(2), 0, 120);
    assert!(toolbar.contains("1/2"));
    assert!(
        app.layout.git_diff_control_hits.len() >= 6,
        "hits: {:?}",
        app.layout.git_diff_control_hits
    );
    assert!(
        app.layout
            .git_diff_control_hits
            .iter()
            .all(|hit| hit.y == right_inner.y.saturating_sub(2))
    );
    assert!(
        app.layout
            .git_diff_control_hits
            .iter()
            .any(|hit| hit.action == GitDiffControlAction::PreviousHunk && !hit.enabled)
    );
    assert!(
        app.layout
            .git_diff_control_hits
            .iter()
            .any(|hit| hit.action == GitDiffControlAction::NextHunk && hit.enabled)
    );
}

#[test]
fn git_diff_no_hunk_header_controls_disable_arrows() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.push_tab(MainTabKind::GitDiff(synthetic_diff_tab(
        synthetic_diff_document(&["same"], &["same"]),
    )));

    let text = render_to_text(&mut app, 100, 20);
    assert!(text.contains("0/0"));
    assert!(
        app.layout
            .git_diff_control_hits
            .iter()
            .filter(|hit| matches!(
                hit.action,
                GitDiffControlAction::PreviousHunk | GitDiffControlAction::NextHunk
            ))
            .all(|hit| !hit.enabled)
    );
}

#[test]
fn git_diff_f7_keys_exclusively_navigate_hunks() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.push_tab(MainTabKind::GitDiff(synthetic_diff_tab(
        synthetic_diff_document(
            &["same-0", "old-1", "same-1", "old-2", "same-2"],
            &["same-0", "new-1", "same-1", "new-2", "same-2"],
        ),
    )));

    app.handle_git_diff_tab_key(KeyEvent::new(KeyCode::Char(']'), KeyModifiers::NONE));
    assert_eq!(active_git_diff_hunk_index(&app), Some(0));
    app.handle_git_diff_tab_key(KeyEvent::new(KeyCode::F(7), KeyModifiers::NONE));
    assert_eq!(active_git_diff_hunk_index(&app), Some(1));
    app.handle_git_diff_tab_key(KeyEvent::new(KeyCode::F(7), KeyModifiers::SHIFT));
    assert_eq!(active_git_diff_hunk_index(&app), Some(0));
}

#[test]
fn git_diff_auto_uses_unified_at_narrow_width_with_semantic_markers() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.push_tab(MainTabKind::GitDiff(synthetic_diff_tab(
        synthetic_diff_document(&["old"], &["new"]),
    )));

    let text = render_to_text(&mut app, 76, 20);
    assert!(text.contains("left.rs → right.rs"));
    assert!(text.contains("- 1"));
    assert!(text.contains("+   1") || text.contains("+  1"));
    assert!(
        app.layout
            .git_diff_control_hits
            .iter()
            .any(|hit| hit.action == GitDiffControlAction::LayoutAuto)
    );
}

#[test]
fn git_diff_compact_toolbar_and_row_selection_have_exact_hits() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.push_tab(MainTabKind::GitDiff(synthetic_diff_tab(
        synthetic_diff_document(&["old-1", "old-2"], &["new-1", "new-2"]),
    )));
    let text = render_to_text(&mut app, 76, 20);
    assert!(text.contains("A S U"));
    let row = app
        .layout
        .git_diff_row_hits
        .iter()
        .find(|hit| hit.display_index == 1)
        .copied()
        .unwrap();
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        row.area.x,
        row.area.y,
    ));
    assert_eq!(active_git_diff_cursor(&app), Some(1));
    app.handle_mouse_event(mouse(MouseEventKind::ScrollDown, row.area.x, row.area.y));
    assert_eq!(
        active_git_diff_cursor(&app),
        Some(1),
        "wheel scrolling must not move selection"
    );
}

#[test]
fn git_diff_wheel_uses_the_rendered_width_at_the_auto_threshold() {
    for (width, last_row) in [(91, 3), (92, 1)] {
        let (_temp, root) = temp_root();
        let mut app = test_app(root);
        app.set_side_panel_visible(false);
        app.push_tab(MainTabKind::GitDiff(synthetic_diff_tab(
            synthetic_diff_document(
                &["value-old-1", "value-old-2"],
                &["value-new-1", "value-new-2"],
            ),
        )));
        render_to_buffer(&mut app, 120, 20);
        let frame_width = 120 - app.layout.pane_hits[0].content.width;
        render_to_buffer(&mut app, width + frame_width, 20);
        assert_eq!(app.layout.pane_hits[0].content.width, width);
        assert_eq!(app.layout.git_diff_row_hits.len(), last_row + 1);
        let row = app.layout.git_diff_row_hits[0].area;
        app.handle_mouse_event(mouse(MouseEventKind::ScrollDown, row.right() - 1, row.y));
        assert_eq!(active_git_diff_scroll(&app), Some(0));
        assert_eq!(active_git_diff_cursor(&app), Some(0));
    }
}

#[test]
fn git_diff_placeholder_exposes_upper_all_and_lower_mouse_targets() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    let mut left = (0..35)
        .map(|index| format!("same-{index}"))
        .collect::<Vec<_>>();
    let mut right = left.clone();
    left.push("old".to_owned());
    right.push("new".to_owned());
    let document = GitDiffDocument {
        large: false,
        clean: false,
        newline_note: String::new(),
        left_title: "left.rs".to_owned(),
        right_title: "right.rs".to_owned(),
        left_path: Some(Utf8PathBuf::from("left.rs")),
        right_path: Some(Utf8PathBuf::from("right.rs")),
        rows: align_diff_lines(&left, &right),
    };
    let mut tab = synthetic_diff_tab(document);
    tab.layout_mode = GitDiffLayoutMode::Split;
    tab.scroll = 0;
    tab.viewport_anchor = Some(GitDiffAnchor {
        old_line: Some(1),
        new_line: Some(1),
        side: GitDiffAnchorSide::Placeholder,
    });
    app.push_tab(MainTabKind::GitDiff(tab));
    render_to_buffer(&mut app, 120, 24);
    let hits = app.layout.git_diff_fold_hits.clone();
    assert_eq!(hits.len(), 6);
    assert_eq!(hits[0].area.width, 3);
    assert_eq!(hits[1].area.x, hits[0].area.x + 4);
    assert_eq!(hits[2].area.x, hits[0].area.x + 8);
    assert!(hits[3].area.x > hits[2].area.x);
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        hits[0].area.x,
        hits[0].area.y,
    ));
    let Some(MainTabKind::GitDiff(diff)) = active_tab_kind(&app) else {
        panic!("expected diff");
    };
    assert_eq!(diff.revealed_ranges, vec![0..20]);
}

#[test]
fn git_diff_header_control_mouse_click_navigates_hunks() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.push_tab(MainTabKind::GitDiff(synthetic_diff_tab(
        synthetic_diff_document(
            &["same-0", "old-1", "same-1", "old-2", "same-2"],
            &["same-0", "new-1", "same-1", "new-2", "same-2"],
        ),
    )));
    render_to_buffer(&mut app, 120, 24);
    let next = app
        .layout
        .git_diff_control_hits
        .iter()
        .find(|hit| hit.action == GitDiffControlAction::NextHunk)
        .cloned()
        .unwrap();

    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        next.x_start,
        next.y,
    ));

    assert_eq!(active_git_diff_hunk_index(&app), Some(1));
}

#[test]
fn git_diff_hunk_navigation_lands_on_wrapped_visual_position() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.push_tab(MainTabKind::GitDiff(synthetic_diff_tab(
        synthetic_diff_document(
            &[
                "same-0",
                "same long context that wraps wraps wraps wraps wraps wraps wraps",
                "same-1",
                "old-1",
                "same-2",
                "same-3",
                "same-4",
                "old-2",
            ],
            &[
                "same-0",
                "same long context that wraps wraps wraps wraps wraps wraps wraps",
                "same-1",
                "new-1",
                "same-2",
                "same-3",
                "same-4",
                "new-2",
            ],
        ),
    )));
    render_to_buffer(&mut app, 76, 18);

    app.handle_git_diff_tab_key(KeyEvent::new(KeyCode::F(7), KeyModifiers::NONE));
    assert_eq!(active_git_diff_hunk_index(&app), Some(1));
}

#[test]
fn git_diff_uses_full_width_and_right_border_only_focuses_the_pane() {
    for mode in [GitDiffLayoutMode::Split, GitDiffLayoutMode::Unified] {
        let (_temp, root) = temp_root();
        let mut app = test_app(root);
        let mut tab = synthetic_diff_tab(synthetic_diff_document(
            &["value-old-1", "a", "b", "c", "d", "value-old-2"],
            &["value-new-1", "a", "b", "c", "d", "value-new-2"],
        ));
        tab.layout_mode = mode;
        app.push_tab(MainTabKind::GitDiff(tab));
        render_to_buffer(&mut app, 120, 24);
        app.handle_git_diff_tab_key(KeyEvent::new(KeyCode::F(7), KeyModifiers::NONE));
        app.focus_pane = FocusPane::Side;
        let buffer = render_to_buffer(&mut app, 120, 24);
        let pane = app
            .layout
            .pane_hits
            .iter()
            .find(|pane| pane.id == app.active_pane_id)
            .unwrap();
        let border = pane.content.right() - 1;
        let row = app.layout.git_diff_row_hits[0];
        assert_eq!(row.area.right(), border);
        assert_eq!(buffer[(border, row.area.y)].symbol(), "│");
        let offset = usize::from(mode == GitDiffLayoutMode::Unified);
        assert_eq!(row.display_index, 0);
        assert_eq!(app.focus_pane, FocusPane::Side);

        app.handle_mouse_event(mouse(
            MouseEventKind::Down(MouseButton::Left),
            border,
            row.area.y,
        ));
        assert_eq!(app.focus_pane, FocusPane::Main);
        assert_eq!(active_git_diff_hunk_index(&app), Some(1));
        assert_eq!(active_git_diff_cursor(&app), Some(5 + offset));
        assert_eq!(active_git_diff_scroll(&app), Some(0));

        app.handle_mouse_event(mouse(
            MouseEventKind::Down(MouseButton::Left),
            border - 1,
            row.area.y,
        ));
        assert_eq!(active_git_diff_cursor(&app), Some(row.display_index));
        assert_eq!(active_git_diff_hunk_index(&app), Some(0));
    }
}

#[test]
fn reopening_existing_git_diff_preserves_scroll() {
    let (_temp, root) = temp_git_root();
    fs::write(root.join("long.txt"), "same-0\nsame-1\nsame-2\nold\n").unwrap();
    commit_all(&root, "add long");
    fs::write(root.join("long.txt"), "same-0\nsame-1\nsame-2\nnew\n").unwrap();
    let mut app = test_app(root);
    let entry = GitChangeEntry {
        path: "long.txt".to_owned(),
        old_path: None,
        status: GitFileStatus::Unstaged,
    };

    app.open_git_diff_tab(entry.clone());
    assert_eq!(active_git_diff_scroll(&app), Some(0));
    set_active_git_diff_scroll(&mut app, 3);
    app.open_git_diff_tab(entry);

    assert_eq!(active_git_diff_scroll(&app), Some(3));
}

#[test]
fn opening_many_git_diff_tabs_keeps_latest_visible_with_compact_labels() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());

    for index in 0..8 {
        let relative = format!("src/long/module_{index}/nested/changed_{index}.rs");
        let path = root.join(&relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, format!("changed {index}\n")).unwrap();
        app.open_git_diff_tab(GitChangeEntry {
            path: relative,
            old_path: None,
            status: GitFileStatus::Untracked,
        });
    }

    let active = app.active_tab_id().unwrap();
    render_to_buffer(&mut app, 64, 20);
    let titles = git_diff_tab_titles(&app);

    assert_eq!(titles.len(), 8);
    assert!(titles.iter().all(|title| !title.starts_with("Diff:")));
    assert!(titles.iter().any(|title| title == "changed_7.rs"));
    assert!(app.layout.tab_hits.iter().any(|hit| hit.id == active));
}

#[test]
fn git_diff_tab_labels_add_parent_components_to_disambiguate_basenames() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    for relative in ["crates/a/src/mod.rs", "crates/b/src/mod.rs"] {
        let path = root.join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "changed\n").unwrap();
        app.open_git_diff_tab(GitChangeEntry {
            path: relative.to_owned(),
            old_path: None,
            status: GitFileStatus::Untracked,
        });
    }

    let titles = git_diff_tab_titles(&app);

    assert!(titles.contains(&"mod.rs (a/src)".to_owned()));
    assert!(titles.contains(&"mod.rs (b/src)".to_owned()));
}

#[test]
fn git_diff_newlines_unborn_large_and_failed_reads() {
    let (_temp, root) = temp_root();
    let entry = GitChangeEntry::new(GitFileStatus::Staged, "test.txt");
    assert!(matches!(
        load_git_diff_content(&root, &entry),
        GitDiffContent::Unreadable(_)
    ));
    init_git_repo(&root);
    crate::git::run_git_status_at(&root, ["config", "core.autocrlf", "false"]).unwrap();
    let path = root.join(&entry.path);
    fs::write(&path, "a\nb\n").unwrap();
    crate::git::run_git_status_at(&root, ["add", "test.txt"]).unwrap();
    assert_eq!(
        diff_line_totals(&diff_document(&root, entry.status, &entry.path, None)),
        (2, 0)
    );
    fs::write(&path, "a\r\nb\r\n").unwrap();
    let doc = diff_document(&root, GitFileStatus::Unstaged, &entry.path, None);
    assert_eq!(diff_line_totals(&doc), (0, 0));
    assert!(doc.newline_note.contains("LF → CRLF"));
    fs::write(&path, "a\nb").unwrap();
    let doc = diff_document(&root, GitFileStatus::Unstaged, &entry.path, None);
    assert!(doc.newline_note.contains("no final newline"));
    assert_eq!(diff_line_totals(&doc), (1, 1));
    fs::write(&path, vec![b'x'; FILE_SIZE_LIMIT as usize + 1]).unwrap();
    crate::git::run_git_status_at(&root, ["add", "test.txt"]).unwrap();
    assert!(matches!(
        load_git_diff_content(&root, &entry),
        GitDiffContent::TooLarge(2_097_153)
    ));
}

#[test]
fn git_diff_picker_and_refresh_are_disk_free_on_ui_thread() {
    let (_temp, root) = temp_git_root();
    fs::create_dir(root.join("folder")).unwrap();
    fs::write(root.join(".gitignore"), "*.skip\n").unwrap();
    fs::write(root.join("folder/rust.rs"), "fn main() {}\n").unwrap();
    fs::write(root.join("folder/rust.skip"), "hidden\n").unwrap();
    fs::write(root.join("folder/other"), "other\n").unwrap();
    let (mut app, tx, logs) = test_app_with_channels(root);
    let _guard = super::super::guarded_fs::forbid_io();
    app.open_git_diff_tab(GitChangeEntry::new(GitFileStatus::Untracked, "folder/"));
    app.service_diffs();
    assert!(render_to_text(&mut app, 110, 20).contains("Loading diff"));
    finish_diff_loads(&mut app);
    for c in "rust".chars() {
        app.handle_key(
            KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE),
            &tx,
            &logs,
        )
        .unwrap();
    }
    for _ in 0..2 {
        let text = render_to_text(&mut app, 110, 20);
        assert!(
            text.contains("folder/rust.rs")
                && !text.contains("rust.skip")
                && !text.contains("folder/other"),
            "{text}"
        );
    }
    let row = app.layout.git_diff_row_hits[0].area;
    app.handle_mouse_event(mouse(MouseEventKind::Down(MouseButton::Left), row.x, row.y));
    finish_diff_loads(&mut app);
    for width in [80, 160, 160] {
        let text = render_to_text(&mut app, width, 24);
        assert!(text.contains("fn·main"), "{text}");
    }
    app.handle_key(
        KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE),
        &tx,
        &logs,
    )
    .unwrap();
    assert!(app.loading_diffs());
    app.service_diffs();
    app.close_active_tab();
    assert!(!app.loading_diffs());
}

#[test]
fn git_diff_pages_reach_last_wrapped_continuation_without_moving_selection() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    let line = format!("{}END", "x".repeat(2500));
    app.push_tab(MainTabKind::GitDiff(synthetic_diff_tab(
        synthetic_diff_document(&[], &[&line]),
    )));
    for width in [80, 150] {
        render_to_buffer(&mut app, width, 16);
        for _ in 0..100 {
            app.handle_git_diff_tab_key(KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE));
        }
        let text = render_to_text(&mut app, width, 16);
        assert!(text.contains("END"), "{text}");
        assert_eq!(active_git_diff_cursor(&app), Some(0));
        for _ in 0..100 {
            app.handle_git_diff_tab_key(KeyEvent::new(KeyCode::PageUp, KeyModifiers::NONE));
        }
    }
}

#[test]
fn git_diff_checkpoint_execution_and_reused_pool_are_isolated() {
    let (_temp, root) = temp_git_root();
    let mut run = implementation_checkpoint_task(&root, &["tracked.txt"]);
    let id = run.metadata.id;
    let repo = crate::git::GitRepo::require(&root).unwrap();
    let worktree = repo.acquire_pooled_worktree(id, "run").unwrap();
    let store = ArtifactStore::find_from(&root, id).unwrap();
    run.metadata.step_mut("implement").unwrap().worktree = Some(worktree.clone());
    store.replace_metadata(&run.metadata).unwrap();
    let mut app = test_app(root.clone());
    for value in ["first", "second"] {
        fs::write(worktree.join("tracked.txt"), format!("{value}\n")).unwrap();
        app.refresh_tasks();
        app.open_implementation_checkpoint_diff_tabs(id, "implement")
            .unwrap();
        assert!(!app.active_pane_tab().unwrap().preview);
        finish_diff_loads(&mut app);
        run.metadata.step_mut("implement").unwrap().attempts += 1;
        store.replace_metadata(&run.metadata).unwrap();
    }
    assert!(repo.release_pooled_worktree(&worktree, id, "run").unwrap());
    let reused = repo
        .acquire_pooled_worktree(uuid::Uuid::new_v4(), "run")
        .unwrap();
    assert_eq!(reused, worktree);
    fs::write(reused.join("tracked.txt"), "unrelated\n").unwrap();
    app.handle_git_diff_tab_key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE));
    app.service_diffs();
    assert!(!app.loading_diffs());
    let tabs = git_diff_tabs(&app);
    assert_eq!(tabs.len(), 2);
    for (tab, value) in tabs.iter().zip(["first", "second"]) {
        let GitDiffContent::Diff(doc) = &tab.content else {
            panic!("{:?}", tab.content)
        };
        assert_side_text(doc, DiffSideForTest::Left, &["base"]);
        assert_side_text(doc, DiffSideForTest::Right, &[value]);
        assert!(matches!(
            load_git_diff_target_content(&root, &tab.target),
            GitDiffContent::Unreadable(_)
        ));
    }
}

#[test]
fn git_diff_refresh_discards_stale_result_preserves_last_good_and_scope() {
    let (_temp, root) = temp_git_root();
    let mut app = test_app(root.clone());
    fs::write(root.join("tracked.txt"), "old\n").unwrap();
    app.open_git_diff_tab(GitChangeEntry::new(GitFileStatus::Unstaged, "tracked.txt"));
    app.service_diffs();
    fs::write(root.join("tracked.txt"), "latest\n").unwrap();
    let refresh = KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE);
    app.handle_git_diff_tab_key(refresh);
    finish_diff_loads(&mut app);
    let GitDiffContent::Diff(doc) = &git_diff_tabs(&app)[0].content else {
        panic!()
    };
    assert_side_text(doc, DiffSideForTest::Right, &["latest"]);
    fs::remove_file(root.join("tracked.txt")).unwrap();
    fs::create_dir(root.join("tracked.txt")).unwrap();
    app.handle_git_diff_tab_key(refresh);
    finish_diff_loads(&mut app);
    let text = render_to_text(&mut app, 140, 24);
    assert!(
        text.contains("Refresh failed") && text.contains("latest"),
        "{text}"
    );
    fs::remove_dir(root.join("tracked.txt")).unwrap();
    fs::write(root.join("tracked.txt"), "latest\n").unwrap();
    crate::git::run_git_status_at(&root, ["add", "tracked.txt"]).unwrap();
    app.handle_git_diff_tab_key(refresh);
    finish_diff_loads(&mut app);
    let text = render_to_text(&mut app, 140, 24);
    assert!(text.contains("No unstaged changes"), "{text}");
}

#[test]
fn git_diff_large_binary_and_pipe_output() {
    let (_temp, root) = temp_git_root();
    let large = "x".repeat(200_000);
    fs::write(root.join("tracked.txt"), &large).unwrap();
    crate::git::run_git_status_at(&root, ["add", "tracked.txt"]).unwrap();
    let doc = diff_document(&root, GitFileStatus::Staged, "tracked.txt", None);
    assert_side_text(&doc, DiffSideForTest::Right, &[&large]);
    fs::write(root.join("tracked.txt"), b"a\0b").unwrap();
    assert!(matches!(
        load_git_diff_content(
            &root,
            &GitChangeEntry::new(GitFileStatus::Unstaged, "tracked.txt")
        ),
        GitDiffContent::Binary
    ));
}

#[test]
fn git_diff_hunk_keys_from_context_in_split_pane() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.push_tab(MainTabKind::GitDiff(synthetic_diff_tab(
        synthetic_diff_document(&["a", "old", "z"], &["a", "new", "z"]),
    )));
    render_to_buffer(&mut app, 180, 26);
    app.split_active_pane_right();
    let _guard = super::super::guarded_fs::forbid_io();
    for width in [180, 120, 240] {
        render_to_buffer(&mut app, width, 26);
        assert_eq!(app.pane_tree.leaf_count(), 2);
        for (edge, modifier) in [
            (KeyCode::Home, KeyModifiers::NONE),
            (KeyCode::End, KeyModifiers::SHIFT),
        ] {
            app.handle_git_diff_tab_key(KeyEvent::new(edge, KeyModifiers::NONE));
            app.handle_git_diff_tab_key(KeyEvent::new(KeyCode::F(7), modifier));
            render_to_buffer(&mut app, width, 26);
            assert_eq!(active_git_diff_cursor(&app), Some(1));
            let hit = app
                .layout
                .git_diff_row_hits
                .iter()
                .find(|row| row.display_index == 1)
                .unwrap();
            let pane = app
                .layout
                .pane_hits
                .iter()
                .find(|p| p.id == app.active_pane_id)
                .unwrap();
            assert!(hit.area.x >= pane.content.x && hit.area.right() <= pane.content.right());
        }
    }
}

#[test]
fn git_diff_rename_scope_and_duplicate_status_records() {
    let (_temp, root) = temp_git_root();
    let old = "tracked.txt";
    let new = "new name.txt";
    fs::rename(root.join(old), root.join(new)).unwrap();
    crate::git::run_git_status_at(&root, ["add", "-N", "--", new]).unwrap();
    for status in [GitFileStatus::Renamed, GitFileStatus::Unstaged] {
        let doc = diff_document(&root, status, new, Some(old));
        assert_side_text(&doc, DiffSideForTest::Left, &["base"]);
        assert_side_text(&doc, DiffSideForTest::Right, &["base"]);
    }
    commit_all(&root, "rename");
    for status in [GitFileStatus::Renamed, GitFileStatus::Staged] {
        let entry = GitChangeEntry::renamed(status, new, old);
        match load_git_diff_content(&root, &entry) {
            GitDiffContent::Diff(doc) => {
                assert!(doc.clean);
                assert_side_text(&doc, DiffSideForTest::Left, &["base"]);
                assert_side_text(&doc, DiffSideForTest::Right, &["base"]);
            }
            GitDiffContent::Unsupported(msg) if status == GitFileStatus::Renamed => {
                assert!(msg.starts_with("No "))
            }
            other => panic!("{other:?}"),
        }
    }
    crate::git::run_git_status_at(&root, ["update-index", "--chmod=+x", new]).unwrap();
    let doc = diff_document(&root, GitFileStatus::Staged, new, None);
    assert!(!doc.clean);
    assert_eq!(diff_line_totals(&doc), (0, 0));
    crate::git::run_git_status_at(&root, ["rm", "--cached", "-f", new]).unwrap();
    let doc = diff_document(&root, GitFileStatus::Untracked, new, None);
    assert_side_text(&doc, DiffSideForTest::Right, &["base"]);
}

#[test]
fn git_diff_mixed_endings_and_revisit_during_loading() {
    let (_temp, root) = temp_git_root();
    crate::git::run_git_status_at(&root, ["config", "core.autocrlf", "false"]).unwrap();
    let path = root.join("tracked.txt");
    fs::write(&path, "a\r\nb\nc\n").unwrap();
    commit_all(&root, "mixed");
    let mut app = test_app(root.clone());
    let entry = GitChangeEntry::new(GitFileStatus::Unstaged, "tracked.txt");
    app.open_git_diff_tab(entry.clone());
    app.service_diffs();
    fs::write(&path, "a\nb\r\nc\n").unwrap();
    app.open_git_diff_tab(entry);
    finish_diff_loads(&mut app);
    let GitDiffContent::Diff(doc) = &git_diff_tabs(&app)[0].content else {
        panic!()
    };
    assert!(doc.newline_note.contains("mixed"));
    assert_eq!(diff_line_totals(doc), (0, 0));
    app.palette = ThemePalette::high_contrast();
    {
        let _guard = super::super::guarded_fs::forbid_io();
        app.service_diffs();
        assert!(app.loading_diffs());
        render_to_buffer(&mut app, 120, 24);
        finish_diff_loads(&mut app);
        render_to_buffer(&mut app, 160, 24);
    }
    app.focus_pane = FocusPane::Side;
    app.service_diffs();
    crate::git::run_git_status_at(&root, ["add", "tracked.txt"]).unwrap();
    app.focus_pane = FocusPane::Main;
    app.service_diffs();
    finish_diff_loads(&mut app);
    assert!(render_to_text(&mut app, 120, 24).contains("No unstaged changes"));
}

#[test]
fn git_diff_checkpoint_rename_and_expired_question() {
    let (_temp, root) = temp_git_root();
    let mut run = implementation_checkpoint_task(&root, &["tracked.txt", "renamed.txt"]);
    let id = run.metadata.id;
    let step = format!("run-{}", uuid::Uuid::new_v4());
    let worktree = crate::git::GitRepo::require(&root)
        .unwrap()
        .create_worktree(id, &step)
        .unwrap();
    let store = ArtifactStore::find_from(&root, id).unwrap();
    run.metadata.step_mut("implement").unwrap().worktree = Some(worktree.clone());
    store.replace_metadata(&run.metadata).unwrap();
    crate::git::run_git_status_at(&worktree, ["mv", "tracked.txt", "renamed.txt"]).unwrap();
    let mut app = test_app(root);
    app.git_dir = Some(worktree);
    app.open_implementation_checkpoint_diff_tabs(id, "implement")
        .unwrap();
    finish_diff_loads(&mut app);
    let tabs = git_diff_tabs(&app);
    assert_eq!(tabs.len(), 1);
    let GitDiffContent::Diff(doc) = &tabs[0].content else {
        panic!("{:?}", tabs[0].content)
    };
    assert_side_text(doc, DiffSideForTest::Left, &["base"]);
    assert_side_text(doc, DiffSideForTest::Right, &["base"]);
    run.metadata.step_mut("implement").unwrap().pending_question = None;
    store.replace_metadata(&run.metadata).unwrap();
    assert!(matches!(
        load_git_diff_target_content(&app.state_dir, &tabs[0].target),
        GitDiffContent::Unreadable(_)
    ));
}

#[test]
fn git_diff_refresh_discovers_new_rename_and_clean_untracked_scope() {
    let (_temp, root) = temp_git_root();
    let path = "nested/new name.txt";
    fs::create_dir(root.join("nested")).unwrap();
    fs::copy(root.join("tracked.txt"), root.join(path)).unwrap();
    crate::git::run_git_status_at(&root, ["add", path]).unwrap();
    let staged = GitFileStatus::Staged;
    assert_eq!(
        diff_line_totals(&diff_document(&root, staged, path, None)),
        (1, 0)
    );
    crate::git::run_git_status_at(&root, ["rm", "tracked.txt"]).unwrap();
    let doc = diff_document(&root, staged, path, None);
    assert_side_text(&doc, DiffSideForTest::Left, &["base"]);
    assert_side_text(&doc, DiffSideForTest::Right, &["base"]);
    assert_eq!(diff_line_totals(&doc), (0, 0));
    fs::write(root.join(path), "later\n").unwrap();
    crate::git::run_git_status_at(&root, ["restore", "--staged", path]).unwrap();
    assert!(
        matches!(load_git_diff_content(&root,&GitChangeEntry::new(GitFileStatus::Unstaged,path)),GitDiffContent::Unsupported(msg) if msg=="No unstaged changes")
    );
}

#[test]
fn git_diff_clean_autocrlf_and_visible_newline_notice() {
    let (_temp, root) = temp_git_root();
    let path = "long nested folder name/a very long file name.txt";
    fs::create_dir(root.join("long nested folder name")).unwrap();
    crate::git::run_git_status_at(&root, ["config", "core.autocrlf", "true"]).unwrap();
    fs::write(root.join(path), "edited\r\n").unwrap();
    crate::git::run_git_status_at(&root, ["add", path]).unwrap();
    let doc = diff_document(&root, GitFileStatus::Unstaged, path, None);
    assert!(doc.clean && doc.newline_note.is_empty());
    fs::write(root.join(path), "edited\r\nmore").unwrap();
    let mut app = test_app(root);
    app.open_git_diff_tab(GitChangeEntry::new(GitFileStatus::Unstaged, path));
    finish_diff_loads(&mut app);
    let text = render_to_text(&mut app, 88, 22);
    assert!(
        text.contains("Result · no final newline") && text.contains("LF → CRLF"),
        "{text}"
    );
}

#[test]
fn git_diff_history_publication_keeps_selected_commit() {
    let (_temp, root) = temp_git_root();
    for name in ["one", "two", "three"] {
        fs::write(root.join(name), "content").unwrap();
    }
    commit_all(&root, "multiple files");
    let mut app = test_app(root);
    app.git_history_selected_line = 0;
    app.activate_selected_git_history_row(false);
    app.move_git_history_selection(1);
    finish_diff_loads(&mut app);
    assert_eq!(app.git_history_selected_line, 4);
}

#[test]
fn git_diff_unified_recolor_and_resize_keep_source_visible() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    let line = (0..900).map(|n| format!("t{n:03} ")).collect::<String>();
    let mut tab = synthetic_diff_tab(synthetic_diff_document(&[], &[&line]));
    tab.layout_mode = GitDiffLayoutMode::Unified;
    app.push_tab(MainTabKind::GitDiff(tab));
    app.palette = ThemePalette::high_contrast();
    assert!(render_to_text(&mut app, 90, 18).contains("t000"));
    for _ in 0..3 {
        app.handle_git_diff_tab_key(KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE));
    }
    let before = render_to_text(&mut app, 90, 18);
    let marker = before
        .split_whitespace()
        .find(|s| s.len() == 4 && s.starts_with('t') && s[1..].parse::<usize>().is_ok())
        .unwrap();
    assert_ne!(marker, "t000");
    let after = render_to_text(&mut app, 156, 18);
    assert!(after.contains(marker), "{marker} {after}");
}

#[test]
fn git_diff_delayed_syntax_keeps_navigation_and_rejects_stale_theme() {
    for large in [false, true] {
        let (_temp, root) = temp_root();
        let mut app = test_app(root);
        let mut doc = synthetic_diff_document(&["old"], &["new", "endmarker"]);
        doc.large = large;
        let mut tab = synthetic_diff_tab(doc);
        let stale = tab.delay_syntax(app.palette);
        let id = app.push_tab(MainTabKind::GitDiff(tab));
        let _guard = super::super::guarded_fs::forbid_io();
        assert!(finish_large_preview(&mut app, 130).contains("endmarker"));
        app.toggle_git_diff_tab_collapse(id);
        app.handle_git_diff_tab_key(KeyEvent::new(KeyCode::End, KeyModifiers::NONE));
        app.palette = ThemePalette::high_contrast();
        assert!(finish_large_preview(&mut app, 95).contains("endmarker"));
        stale();
        app.service_diffs();
        assert!(app.loading_diffs());
        let palette = app.palette;
        let tab = app.git_diff_tab_mut(id).unwrap();
        let cursor = tab.cursor;
        let complete = tab.delay_syntax(palette);
        complete();
        app.service_diffs();
        assert!(finish_large_preview(&mut app, 95).contains("endmarker"));
        let tab = app.git_diff_tab_mut(id).unwrap();
        assert_eq!(tab.cursor, cursor);

        let late = tab.delay_syntax(palette);
        let mut replacement = synthetic_diff_document(&["old"], &["refreshed"]);
        replacement.large = large;
        let fresh = GitDiffTab::new(tab.target.clone(), GitDiffContent::Diff(replacement.into()));
        apply_reloaded_git_diff_tab(tab, fresh);
        late();
        app.service_diffs();
        assert!(finish_large_preview(&mut app, 95).contains("refreshed"));
        finish_diff_loads(&mut app);
        assert!(finish_large_preview(&mut app, 95).contains("refreshed"));
    }
}

#[test]
#[ignore = "manual release timing"]
fn git_diff_release_timings() {
    for size in [4, 128, 512, 1024] {
        if std::env::var("FORGRA_BENCH_KIB").is_ok_and(|value| value != size.to_string()) {
            continue;
        }
        let (_temp, root) = temp_git_root();
        let path = root.join("bench.rs");
        let fixture = |step: usize| {
            (0..size * 1024 / 51)
                .map(|i| {
                    format!(
                        "pub const VALUE_{i:06}: usize = {i:06} + {}; // value\n",
                        usize::from(i % step == 0)
                    )
                })
                .collect::<String>()
        };
        fs::write(&path, fixture(usize::MAX)).unwrap();
        commit_all(&root, "base");
        for step in [if size == 4 { 53 } else { 113 }, 2] {
            for status in [GitFileStatus::Unstaged, GitFileStatus::Staged] {
                crate::git::run_git_status_at(&root, ["reset", "HEAD", "--", "bench.rs"]).unwrap();
                fs::write(&path, fixture(step)).unwrap();
                if status == GitFileStatus::Staged {
                    crate::git::run_git_status_at(&root, ["add", "bench.rs"]).unwrap();
                }
                for rep in 0..=10 {
                    let mut app = test_app(root.clone());
                    let start = Instant::now();
                    app.open_git_diff_tab(GitChangeEntry::new(status, "bench.rs"));
                    let mut first = None;
                    loop {
                        let changed = app.service_diffs();
                        if changed || app.layouts_loading() || !app.loading_diffs() {
                            render_to_buffer(&mut app, 140, 40);
                            if git_diff_tabs(&app)[0].timing_ready() {
                                first.get_or_insert(start.elapsed());
                                if !app.loading_diffs() && !app.layouts_loading() {
                                    break;
                                }
                            }
                        }
                        assert!(start.elapsed() < Duration::from_secs(60));
                        std::thread::sleep(Duration::from_millis(1));
                    }
                    eprintln!(
                        "BENCH {size} {step} {status:?} {rep} {} {}",
                        first.unwrap().as_millis(),
                        start.elapsed().as_millis()
                    );
                }
            }
        }
    }
}
