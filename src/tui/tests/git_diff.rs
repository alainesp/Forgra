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
fn git_diff_tab_non_destructive_clamping_preserves_scroll_anchor_and_responsive_scroll() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    let left_lines: Vec<String> = (1..=60).map(|i| format!("old line {i:02}")).collect();
    let right_lines: Vec<String> = (1..=60).map(|i| format!("new line {i:02}")).collect();
    let left_refs: Vec<&str> = left_lines.iter().map(String::as_str).collect();
    let right_refs: Vec<&str> = right_lines.iter().map(String::as_str).collect();
    let doc = synthetic_diff_document(&left_refs, &right_refs);
    let mut diff = synthetic_diff_tab(doc);
    diff.layout_mode = GitDiffLayoutMode::Unified;
    diff.collapse_unchanged = false;
    let tab_id = app.push_tab(MainTabKind::GitDiff(diff));

    // Render at shorter height (20) and scroll near the bottom.
    let _ = render_to_buffer(&mut app, 100, 20);
    if let Some(diff) = app.git_diff_tab_mut(tab_id) {
        scroll_git_diff_tab(diff, 1, 35, 100);
    }
    let short_before = render_to_buffer(&mut app, 100, 20);
    let (saved_scroll, saved_anchor) = match &app.tab_by_id(tab_id).unwrap().kind {
        MainTabKind::GitDiff(d) => (d.scroll, d.viewport_anchor.clone()),
        _ => unreachable!(),
    };
    assert!(saved_scroll >= 30);

    // Temporarily render taller (height 45) where visible top is clamped below saved_scroll.
    let tall_before = render_to_buffer(&mut app, 100, 45);
    let (after_tall_scroll, after_tall_anchor) = match &app.tab_by_id(tab_id).unwrap().kind {
        MainTabKind::GitDiff(d) => (d.scroll, d.viewport_anchor.clone()),
        _ => unreachable!(),
    };
    assert_eq!(after_tall_scroll, saved_scroll);
    assert_eq!(after_tall_anchor, saved_anchor);

    // Returning to height 20 restores exact visual rows.
    let short_after = render_to_buffer(&mut app, 100, 20);
    assert_eq!(buffer_to_text(&short_after), buffer_to_text(&short_before));

    // While clamped at height 45, the first scroll-up tick moves visible content immediately.
    let _ = render_to_buffer(&mut app, 100, 45);
    if let Some(diff) = app.git_diff_tab_mut(tab_id) {
        scroll_git_diff_tab(diff, -1, 1, 100);
    }
    let tall_after_up = render_to_buffer(&mut app, 100, 45);
    let after_scroll_up = match &app.tab_by_id(tab_id).unwrap().kind {
        MainTabKind::GitDiff(d) => d.scroll,
        _ => unreachable!(),
    };
    assert!(
        after_scroll_up < saved_scroll,
        "first scroll-up tick on clamped GitDiffTab must move immediately (was {saved_scroll}, now {after_scroll_up})"
    );
    assert_ne!(
        buffer_to_text(&tall_after_up),
        buffer_to_text(&tall_before),
        "first scroll-up tick must visibly shift the clamped GitDiff viewport"
    );
}
