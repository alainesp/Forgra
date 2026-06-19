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
fn git_file_status_diff_labels_are_status_metadata() {
    let palette = ThemePalette::default();
    for (status, group_title, label, color, bold) in [
        (
            GitFileStatus::Staged,
            "Staged",
            "staged",
            palette.success,
            false,
        ),
        (
            GitFileStatus::Unstaged,
            "Unstaged",
            "unstaged",
            palette.warning,
            false,
        ),
        (
            GitFileStatus::Untracked,
            "Untracked",
            "untracked",
            palette.accent,
            false,
        ),
        (
            GitFileStatus::Renamed,
            "Renamed",
            "renamed",
            palette.renamed,
            false,
        ),
        (
            GitFileStatus::Deleted,
            "Deleted",
            "deleted",
            palette.error,
            false,
        ),
        (
            GitFileStatus::Conflict,
            "Conflicts",
            "conflict",
            palette.error,
            true,
        ),
    ] {
        let style = git_status_style(Some(status), palette);
        assert_eq!(status.group_title(), group_title);
        assert_eq!(status.diff_label(), label);
        assert_eq!(style.fg, Some(color));
        assert_eq!(style.add_modifier.contains(Modifier::BOLD), bold);
    }
}

#[test]
fn git_porcelain_is_grouped_for_display() {
    let status = parse_git_status_porcelain_z(
        b"## main...origin/main\0M  staged.rs\0 M unstaged.rs\0?? new.rs\0R  new.rs\0old.rs\0 D deleted.rs\0UU conflict.rs\0",
    );

    assert_eq!(status.branch.as_deref(), Some("main"));
    assert_eq!(
        status.groups.staged,
        [
            GitChangeEntry::new(GitFileStatus::Staged, "staged.rs"),
            GitChangeEntry::renamed(GitFileStatus::Staged, "new.rs", "old.rs"),
        ]
    );
    assert_eq!(
        status.groups.unstaged,
        [
            GitChangeEntry::new(GitFileStatus::Unstaged, "unstaged.rs"),
            GitChangeEntry::new(GitFileStatus::Unstaged, "deleted.rs"),
        ]
    );
    assert_eq!(
        status.groups.untracked,
        [GitChangeEntry::new(GitFileStatus::Untracked, "new.rs")]
    );
    assert_eq!(
        status.groups.renamed,
        [GitChangeEntry::renamed(
            GitFileStatus::Renamed,
            "new.rs",
            "old.rs"
        )]
    );
    assert_eq!(
        status.groups.deleted,
        [GitChangeEntry::new(GitFileStatus::Deleted, "deleted.rs")]
    );
    assert_eq!(
        status.groups.conflicts,
        [GitChangeEntry::new(GitFileStatus::Conflict, "conflict.rs")]
    );

    let lines = git_panel_lines(&status).join("\n");
    assert!(lines.contains("Staged"));
    assert!(lines.contains("Unstaged"));
    assert!(lines.contains("Untracked"));
    assert!(lines.contains("Renamed"));
    assert!(lines.contains("Deleted"));
    assert!(lines.contains("Conflicts"));
}

#[test]
fn git_porcelain_z_preserves_special_paths_and_escapes_labels_only() {
    let status = parse_git_status_porcelain_z(
        b"## feature/special\0 M file with space.txt\0R  new name with space.txt\0old name with space.txt\0?? literal -> marker.txt\0 M tab\tpath.txt\0 M line\npath.txt\0 M unit\x1fseparator.txt\0",
    );

    assert_eq!(status.branch.as_deref(), Some("feature/special"));
    assert!(
        status
            .groups
            .unstaged
            .iter()
            .any(|entry| { entry.path == "file with space.txt" && entry.old_path.is_none() })
    );
    assert!(
        status
            .groups
            .untracked
            .iter()
            .any(|entry| { entry.path == "literal -> marker.txt" && entry.old_path.is_none() })
    );
    assert!(status.groups.renamed.iter().any(|entry| {
        entry.path == "new name with space.txt"
            && entry.old_path.as_deref() == Some("old name with space.txt")
    }));

    let lines = git_panel_lines(&status).join("\n");
    assert!(lines.contains("file with space.txt"));
    assert!(lines.contains("old name with space.txt -> new name with space.txt"));
    assert!(lines.contains("literal -> marker.txt"));
    assert!(lines.contains("tab\\tpath.txt"));
    assert!(lines.contains("line\\npath.txt"));
    assert!(lines.contains("unit\\x1fseparator.txt"));
}

#[test]
fn git_panel_rows_include_change_metadata_for_opening() {
    let status = parse_git_status_porcelain_z(
        b"## main\0M  staged.rs\0 M unstaged.rs\0?? new.rs\0R  new.rs\0old.rs\0 D deleted.rs\0UU conflict.rs\0",
    );

    let entries = git_panel_rows(&status)
        .into_iter()
        .filter_map(|row| row.entry().cloned())
        .collect::<Vec<_>>();

    assert!(entries.contains(&GitChangeEntry {
        path: "staged.rs".to_owned(),
        old_path: None,
        status: GitFileStatus::Staged,
    }));
    assert!(entries.contains(&GitChangeEntry {
        path: "unstaged.rs".to_owned(),
        old_path: None,
        status: GitFileStatus::Unstaged,
    }));
    assert!(entries.contains(&GitChangeEntry {
        path: "new.rs".to_owned(),
        old_path: None,
        status: GitFileStatus::Untracked,
    }));
    assert!(entries.contains(&GitChangeEntry {
        path: "new.rs".to_owned(),
        old_path: Some("old.rs".to_owned()),
        status: GitFileStatus::Renamed,
    }));
    assert!(entries.contains(&GitChangeEntry {
        path: "deleted.rs".to_owned(),
        old_path: None,
        status: GitFileStatus::Deleted,
    }));
    assert!(entries.contains(&GitChangeEntry {
        path: "conflict.rs".to_owned(),
        old_path: None,
        status: GitFileStatus::Conflict,
    }));
}

#[test]
fn git_panel_rows_expose_actions_and_stashes() {
    let mut status = parse_git_status_porcelain_z(
        b"## main\0M  staged.rs\0 M unstaged.rs\0?? new.rs\0UU conflict.rs\0",
    );
    status.stashes = parse_git_stash_list("stash@{0}\x1fWIP on main: subject\n");

    let rows = git_panel_rows(&status);
    assert!(
        rows.iter()
            .any(|row| row.is_branch_toolbar()
                && row.actions() == [GitPanelAction::GenerateCommit, GitPanelAction::AmendNoEdit,])
    );
    assert!(rows.iter().any(|row| row
        .is_changed_group_header(GitFileStatus::Unstaged)
        && row.actions()
            == [
                GitPanelAction::StageToggle,
                GitPanelAction::Revert,
                GitPanelAction::Stash,
            ]));
    assert!(rows.iter().any(|row| {
        matches!(&row.kind, GitPanelRowKind::ChangedFile(entry)
            if entry.path == "unstaged.rs"
                && row.actions() == [GitPanelAction::StageToggle, GitPanelAction::Revert])
    }));
    assert!(rows.iter().any(|row| row
        .is_changed_group_header(GitFileStatus::Untracked)
        && row.actions()
            == [
                GitPanelAction::StageToggle,
                GitPanelAction::DeleteUntracked,
                GitPanelAction::Stash,
            ]));
    assert!(rows.iter().any(|row| {
        matches!(&row.kind, GitPanelRowKind::ChangedFile(entry)
            if entry.path == "new.rs"
                && row.actions() == [GitPanelAction::StageToggle, GitPanelAction::DeleteUntracked])
    }));
    assert!(
        rows.iter()
            .any(|row| row.status() == Some(GitFileStatus::Conflict) && row.actions().is_empty())
    );
    assert!(
        rows.iter()
            .any(|row| row.kind == GitPanelRowKind::StashesHeader && row.actions().is_empty())
    );
    assert!(rows.iter().any(|row| {
        matches!(&row.kind, GitPanelRowKind::Stash(stash) if stash.reference == "stash@{0}")
            && row.actions() == [GitPanelAction::ApplyStash, GitPanelAction::DropStash]
    }));
    assert_eq!(
        git_panel_action_icon(GitPanelAction::StageToggle, IconMode::Ascii),
        "s"
    );
    assert_eq!(
        git_panel_action_icon(GitPanelAction::Revert, IconMode::Ascii),
        "x"
    );
    assert_eq!(
        git_panel_action_icon(GitPanelAction::DeleteUntracked, IconMode::Ascii),
        "d"
    );
    assert_eq!(
        git_panel_action_icon(GitPanelAction::DeleteUntracked, IconMode::Unicode),
        "⌫"
    );
    assert_eq!(
        git_panel_action_icon(GitPanelAction::DeleteUntracked, IconMode::Nerd),
        ""
    );
    assert_eq!(
        git_panel_action_icon(GitPanelAction::Stash, IconMode::Ascii),
        "z"
    );
    assert_eq!(
        git_panel_action_icon(GitPanelAction::ApplyStash, IconMode::Ascii),
        "a"
    );
    assert_eq!(
        git_panel_action_icon(GitPanelAction::DropStash, IconMode::Ascii),
        "-"
    );
    assert_eq!(
        git_panel_action_icon(GitPanelAction::GenerateCommit, IconMode::Ascii),
        "m"
    );
    assert_eq!(
        git_panel_action_icon(GitPanelAction::AmendNoEdit, IconMode::Ascii),
        "e"
    );
    assert_eq!(
        git_panel_action_icon(GitPanelAction::AmendNoEdit, IconMode::Unicode),
        "✓"
    );
    assert_eq!(
        git_panel_action_icon(GitPanelAction::AmendNoEdit, IconMode::Nerd),
        "✓"
    );
}

#[test]
fn git_panel_action_rows_reserve_right_gutter_outside_hits() {
    let mut status = parse_git_status_porcelain_z(b"## main\0M  staged.rs\0 M unstaged.rs\0");
    status.stashes = parse_git_stash_list("stash@{0}\x1fWIP on main: subject\n");

    for row in git_panel_rows(&status)
        .into_iter()
        .filter(|row| !row.actions().is_empty())
    {
        let rendered = git_panel_row_render(&row, IconMode::Ascii, 24);

        assert!(
            rendered.display.ends_with(' '),
            "expected action gutter in {:?}: {:?}",
            row.kind,
            rendered.display
        );
        assert!(
            rendered.action_hits.iter().all(|hit| hit.x_end < 23),
            "expected right gutter outside hits in {:?}: {:?}",
            row.kind,
            rendered.action_hits
        );
    }
}

#[test]
fn git_panel_staged_rows_render_stage_toggle_as_unstage() {
    let status = parse_git_status_porcelain_z(b"## main\0M  staged.rs\0");
    let rows = git_panel_rows(&status);
    let staged_header = rows
        .iter()
        .find(|row| row.is_changed_group_header(GitFileStatus::Staged))
        .unwrap();
    let staged_file = rows
        .iter()
        .find(|row| {
            row.entry()
                .is_some_and(|entry| entry.path == "staged.rs")
        })
        .unwrap();

    for (mode, unstage_icon) in [
        (IconMode::Ascii, "u"),
        (IconMode::Unicode, "-"),
        (IconMode::Nerd, ""),
    ] {
        let header_suffix = format!(
            "{} {} {} ",
            unstage_icon,
            git_panel_action_icon(GitPanelAction::Revert, mode),
            git_panel_action_icon(GitPanelAction::Stash, mode)
        );
        let file_suffix = format!(
            "{} {} ",
            unstage_icon,
            git_panel_action_icon(GitPanelAction::Revert, mode)
        );
        let header = git_panel_row_display(staged_header, mode, 30);
        let file = git_panel_row_display(staged_file, mode, 30);

        assert!(
            header.ends_with(&header_suffix),
            "expected {header_suffix:?} suffix in {header:?}"
        );
        assert!(
            file.ends_with(&file_suffix),
            "expected {file_suffix:?} suffix in {file:?}"
        );
    }
}

#[test]
fn git_panel_branch_amend_action_requires_staged_changes() {
    let unstaged = parse_git_status_porcelain_z(b"## main\0 M unstaged.rs\0");
    let rows = git_panel_rows(&unstaged);
    assert!(
        rows.iter()
            .any(|row| row.is_branch_toolbar()
                && row.actions() == [GitPanelAction::GenerateCommit])
    );

    let staged = parse_git_status_porcelain_z(b"## main\0M  staged.rs\0");
    let rows = git_panel_rows(&staged);
    assert!(
        rows.iter()
            .any(|row| row.is_branch_toolbar()
                && row.actions() == [GitPanelAction::GenerateCommit, GitPanelAction::AmendNoEdit,])
    );
}

#[test]
fn git_stash_list_parses_refs_and_subjects() {
    let stashes = parse_git_stash_list(concat!(
        "stash@{0}\x1fWIP on main: first\n",
        "stash@{12}\x1fon feature: second\n",
        "not-a-stash\x1fignored\n",
    ));

    assert_eq!(
        stashes,
        vec![
            GitStashEntry {
                reference: "stash@{0}".to_owned(),
                index: 0,
                subject: "WIP on main: first".to_owned(),
            },
            GitStashEntry {
                reference: "stash@{12}".to_owned(),
                index: 12,
                subject: "on feature: second".to_owned(),
            },
        ]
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
        DiffRowKind::Modified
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
fn git_diff_hunks_use_contiguous_changed_rows() {
    let document = synthetic_diff_document(
        &["same-0", "old-1", "same-1", "old-2", "same-2"],
        &["same-0", "new-1", "same-1", "new-2", "same-2"],
    );

    assert_eq!(
        diff_hunks(&document.rows),
        vec![DiffHunk { start: 1, end: 2 }, DiffHunk { start: 3, end: 4 }]
    );
    assert_eq!(current_hunk_index(&document, 0, 2), Some(0));
    assert_eq!(current_hunk_index(&document, 2, 1), Some(1));
    assert_eq!(current_hunk_index(&document, 4, 2), Some(1));
}

#[test]
fn git_diff_no_hunk_starts_at_top_and_reports_no_current_hunk() {
    let document = synthetic_diff_document(&["same"], &["same"]);
    let content = GitDiffContent::Diff(document.clone());

    assert!(diff_hunks(&document.rows).is_empty());
    assert_eq!(initial_git_diff_scroll(&content), 0);
    assert_eq!(current_hunk_index(&document, 0, 10), None);
}

#[test]
fn git_diff_initial_scroll_opens_with_context_before_first_hunk() {
    let document = synthetic_diff_document(
        &["same-0", "same-1", "same-2", "old", "same-3"],
        &["same-0", "same-1", "same-2", "new", "same-3"],
    );

    assert_eq!(initial_git_diff_scroll(&GitDiffContent::Diff(document)), 1);
}

#[test]
fn git_diff_hunk_navigation_clamps_to_edges() {
    let document = synthetic_diff_document(
        &["same-0", "old-1", "same-1", "old-2", "same-2"],
        &["same-0", "new-1", "same-1", "new-2", "same-2"],
    );
    let mut tab = synthetic_diff_tab(document);

    navigate_git_diff_hunk(&mut tab, -1, 1);
    assert_eq!(tab.scroll, 0);
    assert_eq!(tab.hunk_index, Some(0));
    navigate_git_diff_hunk(&mut tab, 1, 1);
    assert_eq!(tab.scroll, 1);
    assert_eq!(tab.hunk_index, Some(1));
    navigate_git_diff_hunk(&mut tab, 1, 1);
    assert_eq!(tab.scroll, 1);
    assert_eq!(tab.hunk_index, Some(1));
    navigate_git_diff_hunk(&mut tab, -1, 1);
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
        left_title: "left.rs".to_owned(),
        right_title: "right.rs".to_owned(),
        left_path: Some(Utf8PathBuf::from("left.rs")),
        right_path: Some(Utf8PathBuf::from("right.rs")),
        rows,
    };
    let mut tab = synthetic_diff_tab(document);

    for expected in 1..hunk_count {
        navigate_git_diff_hunk(&mut tab, 1, 1);
        assert_eq!(tab.hunk_index, Some(expected));
    }
    assert_eq!(tab.scroll, (hunk_count - 1) * 2 - 2);
    navigate_git_diff_hunk(&mut tab, 1, 1);
    assert_eq!(tab.hunk_index, Some(hunk_count - 1));
    assert_eq!(tab.scroll, (hunk_count - 1) * 2 - 2);
}

#[test]
fn git_diff_changed_background_fills_affected_pane_width() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    app.push_tab(MainTabKind::GitDiff(synthetic_diff_tab(
        synthetic_diff_document(&["let flag = true;"], &["let flag = false;"]),
    )));

    let buffer = render_to_buffer(&mut app, 120, 24);
    let (left_inner, right_inner, _) = diff_content_areas(&app);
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
        row_background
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
            cell.symbol() == "t" && cell.fg != Color::Reset && cell.bg == app.palette.diff_modify_bg
        });
    assert!(has_styled_syntax_on_inline_background);
}

#[test]
fn git_diff_header_controls_and_rail_render_hunk_state() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    app.push_tab(MainTabKind::GitDiff(synthetic_diff_tab(
        synthetic_diff_document(
            &["same-0", "old-1", "same-1", "old-2", "same-2"],
            &["same-0", "new-1", "same-1", "new-2", "same-2"],
        ),
    )));

    let buffer = render_to_buffer(&mut app, 120, 24);
    let (_, right_inner, _) = diff_content_areas(&app);
    let right_header = buffer_row_text(
        &buffer,
        right_inner.y.saturating_sub(1),
        right_inner.x.saturating_sub(1),
        right_inner.width.saturating_add(2),
    );
    assert!(right_header.contains("1/2"));
    assert_eq!(app.layout.git_diff_control_hits.len(), 2);
    assert!(
        app.layout
            .git_diff_control_hits
            .iter()
            .all(|hit| hit.y == right_inner.y.saturating_sub(1))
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
    assert_eq!(app.layout.git_diff_rail_hits.len(), 1);
    assert_eq!(app.layout.git_diff_rail_marker_hits.len(), 2);
    let rail = app.layout.git_diff_rail_hits[0].area;
    assert!(
        (rail.y..rail.y + rail.height)
            .any(|y| buffer[(rail.x + 1, y)].bg == app.palette.selection_bg)
    );
}

#[test]
fn git_diff_rail_splits_mixed_hunk_marker_colors() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    let document = GitDiffDocument {
        left_title: "left.rs".to_owned(),
        right_title: "right.rs".to_owned(),
        left_path: Some(Utf8PathBuf::from("left.rs")),
        right_path: Some(Utf8PathBuf::from("right.rs")),
        rows: vec![
            DiffRow {
                left: Some(diff_line_for_test(1, "delete")),
                right: None,
                kind: DiffRowKind::Deleted,
            },
            DiffRow {
                left: None,
                right: Some(diff_line_for_test(1, "add")),
                kind: DiffRowKind::Added,
            },
            DiffRow {
                left: Some(diff_line_for_test(2, "old")),
                right: Some(diff_line_for_test(2, "new")),
                kind: DiffRowKind::Modified,
            },
        ],
    };
    app.push_tab(MainTabKind::GitDiff(synthetic_diff_tab(document)));

    let buffer = render_to_buffer(&mut app, 120, 24);
    let rail = app.layout.git_diff_rail_hits[0].area;
    let marker_colors = (rail.y..rail.y + rail.height)
        .map(|y| buffer[(rail.x, y)].bg)
        .collect::<Vec<_>>();

    assert!(marker_colors.contains(&app.palette.diff_delete_bg));
    assert!(marker_colors.contains(&app.palette.diff_add_bg));
    assert!(marker_colors.contains(&app.palette.diff_modify_bg));
}

#[test]
fn git_diff_no_hunk_header_controls_disable_arrows() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    app.push_tab(MainTabKind::GitDiff(synthetic_diff_tab(
        synthetic_diff_document(&["same"], &["same"]),
    )));

    let text = render_to_text(&mut app, 100, 20);
    assert!(text.contains("0/0"));
    assert!(app.layout.git_diff_rail_marker_hits.is_empty());
    assert!(
        app.layout
            .git_diff_control_hits
            .iter()
            .all(|hit| !hit.enabled)
    );
}

#[test]
fn git_diff_bracket_keys_navigate_hunks() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    app.push_tab(MainTabKind::GitDiff(synthetic_diff_tab(
        synthetic_diff_document(
            &["same-0", "old-1", "same-1", "old-2", "same-2"],
            &["same-0", "new-1", "same-1", "new-2", "same-2"],
        ),
    )));

    app.handle_git_diff_tab_key(KeyEvent::new(KeyCode::Char(']'), KeyModifiers::NONE));
    assert_eq!(active_git_diff_scroll(&app), Some(1));
    app.handle_git_diff_tab_key(KeyEvent::new(KeyCode::Char('['), KeyModifiers::NONE));
    assert_eq!(active_git_diff_scroll(&app), Some(0));
}

#[test]
fn git_diff_header_control_mouse_click_navigates_hunks() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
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

    assert_eq!(active_git_diff_scroll(&app), Some(1));
}

#[test]
fn git_diff_rail_marker_click_jumps_to_hunk_with_context() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    app.push_tab(MainTabKind::GitDiff(synthetic_diff_tab(
        synthetic_diff_document(
            &[
                "same-0", "old-1", "same-1", "same-2", "same-3", "old-2", "same-4",
            ],
            &[
                "same-0", "new-1", "same-1", "same-2", "same-3", "new-2", "same-4",
            ],
        ),
    )));
    render_to_buffer(&mut app, 120, 24);
    let second = app
        .layout
        .git_diff_rail_marker_hits
        .iter()
        .find(|hit| hit.hunk_index == 1)
        .cloned()
        .unwrap();

    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        second.x,
        second.y_start,
    ));

    assert_eq!(active_git_diff_scroll(&app), Some(3));
}

#[test]
fn git_diff_empty_rail_click_scrolls_proportionally() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    app.push_tab(MainTabKind::GitDiff(synthetic_diff_tab(
        synthetic_diff_document(
            &["same-0", "same-1", "same-2", "same-3", "same-4", "old"],
            &["same-0", "same-1", "same-2", "same-3", "same-4", "new"],
        ),
    )));
    render_to_buffer(&mut app, 120, 24);
    let rail = app.layout.git_diff_rail_hits[0].area;

    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        rail.x + 1,
        rail.y + rail.height - 1,
    ));

    assert_eq!(active_git_diff_scroll(&app), Some(5));
}

#[test]
fn git_diff_tab_labels_add_parent_components_to_disambiguate_basenames() {
    let AppFixture { workspace, mut app } = AppFixture::new();
    let root = workspace.root.clone();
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
fn clean_git_panel_has_empty_body() {
    let status = parse_git_status_porcelain_z(b"## main...origin/main\0");

    assert!(git_panel_rows(&status).is_empty());
    assert!(git_panel_lines(&status).is_empty());
}

#[test]
fn dirty_git_panel_still_shows_state_and_files() {
    let status = parse_git_status_porcelain_z(b"## main\0 M src/main.rs\0");
    let lines = git_panel_lines(&status).join("\n");

    assert!(lines.contains("branch: main"));
    assert!(!lines.contains("state: dirty"));
    assert!(lines.contains("src/main.rs"));
}

#[test]
fn unavailable_git_panel_still_shows_error() {
    let status = GitStatusSnapshot::unavailable("git failed".to_owned());
    let lines = git_panel_lines(&status).join("\n");

    assert!(lines.contains("state: unavailable"));
    assert!(lines.contains("git failed"));
}

#[test]
fn branch_picker_candidates_parse_local_and_remote_refs() {
    let candidates = parse_branch_candidate_refs(
        concat!(
            "refs/heads/main\tmain\n",
            "refs/heads/feature\tfeature\n",
            "refs/remotes/origin/HEAD\torigin/HEAD\n",
            "refs/remotes/origin/main\torigin/main\n",
            "refs/remotes/origin/feature\torigin/feature\n",
            "refs/remotes/origin/remote-only\torigin/remote-only\n",
            "refs/remotes/upstream/deep/topic\tupstream/deep/topic\n",
            "malformed\n",
        ),
        Some("main"),
    );

    assert_eq!(
        candidates
            .iter()
            .map(|candidate| candidate.label.as_str())
            .collect::<Vec<_>>(),
        vec!["feature", "origin/remote-only", "upstream/deep/topic"]
    );
}

#[test]
fn branch_picker_keyboard_switches_local_branch_and_refreshes_state() {
    let (_temp, root) = temp_root();
    init_git_repo(&root);
    fs::write(root.join("README.md"), "base\n").unwrap();
    commit_all(&root, "initial");
    let base_branch = current_git_branch(&root);
    crate::git::run_git_status_at(&root, ["switch", "-c", "feature"]).unwrap();
    fs::write(root.join("README.md"), "feature\n").unwrap();
    commit_all(&root, "feature");
    crate::git::run_git_status_at(&root, ["switch", base_branch.as_str()]).unwrap();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    app.open_file_tab(root.join("README.md"));

    app.open_branch_picker(branch_picker_test_anchor());
    for ch in "feature".chars() {
        app.handle_key(
            KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
    }
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(current_git_branch(&root), "feature");
    assert_eq!(app.git_status.branch.as_deref(), Some("feature"));
    assert_eq!(app.status_message.as_deref(), Some("switched to feature"));
    assert!(app.branch_picker.is_none());
    assert_open_file_lines(&app, "README.md", &["feature"]);
}

#[test]
fn branch_picker_mouse_click_switches_local_branch() {
    let (_temp, root) = temp_root();
    init_git_repo(&root);
    fs::write(root.join("README.md"), "base\n").unwrap();
    commit_all(&root, "initial");
    crate::git::run_git_status_at(&root, ["branch", "feature"]).unwrap();
    let mut app = test_app(root.clone());

    app.open_branch_picker(branch_picker_test_anchor());
    render_to_buffer(&mut app, 80, 14);
    let hit = app
        .layout
        .branch_picker_row_hits
        .first()
        .copied()
        .expect("branch picker row hit");
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        hit.area.x,
        hit.area.y,
    ));

    assert_eq!(current_git_branch(&root), "feature");
    assert!(app.branch_picker.is_none());
    assert_eq!(app.status_message.as_deref(), Some("switched to feature"));
}

#[test]
fn branch_picker_switches_remote_tracking_branch() {
    let (_temp, root) = temp_root();
    init_git_repo(&root);
    fs::write(root.join("README.md"), "base\n").unwrap();
    commit_all(&root, "initial");
    let remote = root.parent().unwrap().join("origin.git");
    crate::git::run_git_status_at(&root, ["init", "--bare", remote.as_str()]).unwrap();
    crate::git::run_git_status_at(&root, ["remote", "add", "origin", remote.as_str()]).unwrap();
    crate::git::run_git_status_at(
        &root,
        ["update-ref", "refs/remotes/origin/remote-only", "HEAD"],
    )
    .unwrap();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());

    app.open_branch_picker(branch_picker_test_anchor());
    for ch in "remote-only".chars() {
        app.handle_key(
            KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
    }
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(current_git_branch(&root), "remote-only");
    assert_eq!(
        crate::git::run_git_at(&root, ["rev-parse", "--abbrev-ref", "@{upstream}"])
            .unwrap()
            .trim(),
        "origin/remote-only"
    );
}

#[test]
fn branch_picker_dirty_tree_disables_rows_and_does_not_switch() {
    let (_temp, root) = temp_root();
    init_git_repo(&root);
    fs::write(root.join("README.md"), "base\n").unwrap();
    commit_all(&root, "initial");
    let base_branch = current_git_branch(&root);
    crate::git::run_git_status_at(&root, ["branch", "feature"]).unwrap();
    fs::write(root.join("dirty.txt"), "dirty\n").unwrap();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());

    app.open_branch_picker(branch_picker_test_anchor());
    let buffer = render_to_buffer(&mut app, 80, 14);
    let hit = app
        .layout
        .branch_picker_row_hits
        .first()
        .copied()
        .expect("branch picker row hit");
    assert_eq!(buffer[(hit.area.x, hit.area.y)].fg, app.palette.muted);
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(current_git_branch(&root), base_branch);
    assert!(app.branch_picker.is_some());
    assert!(
        app.error_message
            .as_deref()
            .is_some_and(|message| message.contains("uncommitted changes"))
    );
}

#[test]
fn branch_picker_active_task_disables_rows_and_does_not_switch() {
    let (_temp, root) = temp_root();
    init_git_repo(&root);
    fs::write(root.join("README.md"), "base\n").unwrap();
    commit_all(&root, "initial");
    let base_branch = current_git_branch(&root);
    crate::git::run_git_status_at(&root, ["branch", "feature"]).unwrap();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    seed_active_task_tab(&mut app, "active");

    app.open_branch_picker(branch_picker_test_anchor());
    let buffer = render_to_buffer(&mut app, 80, 14);
    let hit = app
        .layout
        .branch_picker_row_hits
        .first()
        .copied()
        .expect("branch picker row hit");
    assert_eq!(buffer[(hit.area.x, hit.area.y)].fg, app.palette.muted);
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(current_git_branch(&root), base_branch);
    assert!(app.branch_picker.is_some());
    assert!(
        app.error_message
            .as_deref()
            .is_some_and(|message| message.contains("workflow task is active"))
    );
}

#[test]
fn branch_picker_no_candidates_shows_status_without_panic() {
    let (_temp, root) = temp_root();
    init_git_repo(&root);
    fs::write(root.join("README.md"), "base\n").unwrap();
    commit_all(&root, "initial");
    let mut app = test_app(root);

    app.open_branch_picker(branch_picker_test_anchor());
    let text = render_to_text(&mut app, 80, 14);

    assert!(app.branch_picker.as_ref().unwrap().candidates.is_empty());
    assert!(
        app.status_message
            .as_deref()
            .is_some_and(|message| message.contains("no other local"))
    );
    assert!(text.contains("No branches found"));
}

#[test]
fn branch_picker_no_git_shows_error_without_panic() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();

    app.open_branch_picker(branch_picker_test_anchor());
    let text = render_to_text(&mut app, 80, 14);

    assert!(
        app.error_message
            .as_deref()
            .is_some_and(|message| message.contains("branch list unavailable"))
    );
    assert!(
        app.branch_picker
            .as_ref()
            .and_then(|picker| picker.discovery_error.as_deref())
            .is_some_and(|message| message.contains("branch list unavailable"))
    );
    assert!(text.contains("branch list unavailable"));
}

#[test]
fn git_history_parses_refs_and_graph_lanes() {
    let refs = parse_git_history_refs(concat!(
        "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\x1f\x1frefs/heads/main\x1fmain\n",
        "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb\x1f\x1frefs/remotes/origin/main\x1forigin/main\n",
        "cccccccccccccccccccccccccccccccccccccccc\x1faaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\x1frefs/tags/v1\x1fv1\n",
        "dddddddddddddddddddddddddddddddddddddddd\x1f\x1frefs/remotes/origin/HEAD\x1forigin/HEAD\n",
        "malformed\n",
    ));
    let commits = parse_git_history_log(
        concat!(
            "* \x1faaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\x1faaaaaaa\x1fmain subject\n",
            "| * \x1fbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb\x1fbbbbbbb\x1fremote subject\n",
            "not a commit line\n",
        ),
        &refs,
    );

    assert_eq!(commits.len(), 2);
    assert_eq!(commits[0].lane, 0);
    assert_eq!(
        commits[0]
            .refs
            .iter()
            .map(|reference| (&reference.name, reference.kind))
            .collect::<Vec<_>>(),
        vec![
            (&"main".to_owned(), GitHistoryRefKind::Local),
            (&"v1".to_owned(), GitHistoryRefKind::Tag),
        ]
    );
    assert_eq!(commits[1].lane, 1);
    assert!(
        commits[1]
            .refs
            .iter()
            .any(|reference| reference.kind == GitHistoryRefKind::Remote)
    );
    assert!(commits[1].shared_with_remote);
    assert!(parse_git_history_refs("").is_empty());
}

#[test]
fn git_history_commit_rows_use_tree_expansion_markers() {
    let commit = GitHistoryCommit {
        sha: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_owned(),
        short_sha: "aaaaaaa".to_owned(),
        subject: "main subject".to_owned(),
        refs: Vec::new(),
        shared_with_remote: false,
        lane: 0,
    };
    let snapshot = GitHistorySnapshot {
        commits: vec![commit.clone()],
        error: None,
    };
    let file_cache = BTreeMap::new();

    for mode in [IconMode::Unicode, IconMode::Nerd, IconMode::Ascii] {
        let collapsed_rows = git_history_rows(&snapshot, None, &file_cache, mode);
        let collapsed_marker = tree_expansion_marker(true, false, mode);
        assert!(
            collapsed_rows[0].text.starts_with(collapsed_marker),
            "{mode:?}: {:?}",
            collapsed_rows[0].text
        );
        assert!(!collapsed_rows[0].text.starts_with("> "));
        assert!(!collapsed_rows[0].text.starts_with("v "));

        let expanded_rows =
            git_history_rows(&snapshot, Some(commit.sha.as_str()), &file_cache, mode);
        let expanded_marker = tree_expansion_marker(true, true, mode);
        assert!(
            expanded_rows[0].text.starts_with(expanded_marker),
            "{mode:?}: {:?}",
            expanded_rows[0].text
        );
        assert!(!expanded_rows[0].text.starts_with("> "));
        assert!(!expanded_rows[0].text.starts_with("v "));
    }
}

#[test]
fn git_history_rows_render_subject_refs_and_paths_without_columns() {
    let commit = GitHistoryCommit {
        sha: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_owned(),
        short_sha: "aaaaaaa".to_owned(),
        subject: "main subject".to_owned(),
        refs: vec![
            GitHistoryRef {
                name: "main".to_owned(),
                kind: GitHistoryRefKind::Local,
            },
            GitHistoryRef {
                name: "origin/main".to_owned(),
                kind: GitHistoryRefKind::Remote,
            },
            GitHistoryRef {
                name: "v1".to_owned(),
                kind: GitHistoryRefKind::Tag,
            },
        ],
        shared_with_remote: true,
        lane: 0,
    };
    let snapshot = GitHistorySnapshot {
        commits: vec![commit.clone()],
        error: None,
    };
    let mut file_cache = BTreeMap::new();
    file_cache.insert(
        commit.sha.clone(),
        vec![
            git_history_test_file(GitCommitFileStatus::Modified, "src/lib.rs", None),
            git_history_test_file(GitCommitFileStatus::Added, "src/new.rs", None),
            git_history_test_file(GitCommitFileStatus::Deleted, "src/old.rs", None),
            git_history_test_file(
                GitCommitFileStatus::Renamed,
                "src/new_name.rs",
                Some("src/old_name.rs"),
            ),
        ],
    );

    let rows = git_history_rows(
        &snapshot,
        Some(commit.sha.as_str()),
        &file_cache,
        IconMode::Ascii,
    );
    let texts = rows.iter().map(|row| row.text.as_str()).collect::<Vec<_>>();

    assert_eq!(
        texts,
        vec![
            "- main subject main, remote:origin/main, tag:v1",
            "  src/lib.rs",
            "  src/new.rs",
            "  src/old.rs",
            "  src/old_name.rs -> src/new_name.rs",
        ]
    );
    assert!(!rows[0].text.contains("aaaaaaa"));
    assert!(!rows[0].text.starts_with("- r "));
    for row in rows.iter().skip(1) {
        assert!(!row.text.starts_with("  M "));
        assert!(!row.text.starts_with("  A "));
        assert!(!row.text.starts_with("  D "));
        assert!(!row.text.starts_with("  R "));
    }
}

#[test]
fn git_history_rows_style_remote_local_and_file_statuses() {
    let palette = ThemePalette::light();
    let shared_commit = GitHistoryCommit {
        sha: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_owned(),
        short_sha: "aaaaaaa".to_owned(),
        subject: "shared subject".to_owned(),
        refs: Vec::new(),
        shared_with_remote: true,
        lane: 3,
    };
    let local_commit = GitHistoryCommit {
        sha: "cccccccccccccccccccccccccccccccccccccccc".to_owned(),
        short_sha: "ccccccc".to_owned(),
        subject: "local subject".to_owned(),
        refs: Vec::new(),
        shared_with_remote: false,
        lane: 1,
    };
    let snapshot = GitHistorySnapshot {
        commits: vec![shared_commit.clone(), local_commit.clone()],
        error: None,
    };
    let mut file_cache = BTreeMap::new();
    file_cache.insert(
        shared_commit.sha.clone(),
        vec![
            git_history_test_file(GitCommitFileStatus::Modified, "modified.rs", None),
            git_history_test_file(GitCommitFileStatus::Added, "added.rs", None),
            git_history_test_file(GitCommitFileStatus::Deleted, "deleted.rs", None),
            git_history_test_file(GitCommitFileStatus::Renamed, "new.rs", Some("old.rs")),
        ],
    );

    let rows = git_history_rows(
        &snapshot,
        Some(shared_commit.sha.as_str()),
        &file_cache,
        IconMode::Ascii,
    );
    let shared_style = git_history_style(&rows[0], palette);
    assert_eq!(shared_style.fg, Some(palette.text));
    assert!(!shared_style.add_modifier.contains(Modifier::BOLD));

    let local_row = rows
        .iter()
        .find(|row| matches!(&row.kind, GitHistoryRowKind::Commit(commit) if commit.sha == local_commit.sha))
        .unwrap();
    let local_style = git_history_style(local_row, palette);
    assert_eq!(local_style.fg, Some(palette.warning));
    assert!(!local_style.add_modifier.contains(Modifier::BOLD));

    for (status, path, color) in [
        (
            GitCommitFileStatus::Modified,
            "modified.rs",
            palette.warning,
        ),
        (GitCommitFileStatus::Added, "added.rs", palette.success),
        (GitCommitFileStatus::Deleted, "deleted.rs", palette.error),
        (GitCommitFileStatus::Renamed, "new.rs", palette.renamed),
    ] {
        let row = rows
            .iter()
            .find(|row| {
                matches!(&row.kind, GitHistoryRowKind::File(file) if file.status == status && file.path == path)
            })
            .unwrap();
        assert_eq!(git_history_style(row, palette).fg, Some(color));
    }
}

#[test]
fn git_commit_file_status_z_preserves_paths_and_rename_order() {
    let files = parse_git_commit_file_status_z(
        b"M\0file with space.txt\0R100\0old name with space.txt\0new name with space.txt\0A\0literal -> marker.txt\0D\0tab\tgone.txt\0",
        "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        "aaaaaaa",
        Some("bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"),
        Some("bbbbbbb"),
    );

    assert_eq!(
        files
            .iter()
            .map(|file| (file.status, file.old_path.as_deref(), file.path.as_str()))
            .collect::<Vec<_>>(),
        vec![
            (GitCommitFileStatus::Modified, None, "file with space.txt"),
            (
                GitCommitFileStatus::Renamed,
                Some("old name with space.txt"),
                "new name with space.txt",
            ),
            (GitCommitFileStatus::Added, None, "literal -> marker.txt"),
            (GitCommitFileStatus::Deleted, None, "tab\tgone.txt"),
        ]
    );
    assert_eq!(
        files[1].display_path(),
        "old name with space.txt -> new name with space.txt"
    );
    assert_eq!(files[3].display_path(), "tab\\tgone.txt");
}

#[test]
fn git_history_splitter_defaults_and_persists_drag_changes() {
    let area = Rect {
        x: 0,
        y: 0,
        width: 40,
        height: 21,
    };
    let (status, splitter, history) = git_panel_split_areas(area, 50);
    assert_eq!(status.height, 10);
    assert_eq!(splitter.y, 10);
    assert_eq!(splitter.height, 0);
    assert_eq!(history.y, status.y.saturating_add(status.height));
    assert_eq!(history.y, splitter.y);
    assert_eq!(history.height, 11);

    let AppFixture { workspace, mut app } = AppFixture::new();
    let root = workspace.root.clone();
    app.active_side_panel = SidePanel::Git;
    let buffer = render_to_buffer(&mut app, 100, 24);
    let panel = app.layout.side_panel.unwrap();
    let x = panel.x + 2;
    let splitter_y = app.layout.git_history_splitter_y.unwrap();
    let history_border_text = buffer_row_text(&buffer, splitter_y, panel.x, panel.width);

    assert!(history_border_text.contains("History"));
    assert!(!history_border_text.chars().all(|ch| ch == ' '));

    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        x,
        splitter_y,
    ));
    app.handle_mouse_event(mouse(
        MouseEventKind::Drag(MouseButton::Left),
        x,
        splitter_y.saturating_add(3),
    ));
    app.handle_mouse_event(mouse(
        MouseEventKind::Up(MouseButton::Left),
        x,
        splitter_y.saturating_add(3),
    ));
    let (state, warning) = load_tui_state(&root);

    assert!(warning.is_none());
    assert_eq!(
        state.git_history_height_percent,
        Some(app.git_history_height_percent)
    );
}

#[test]
fn git_history_excludes_unrelated_backup_branch_commits() {
    let (_temp, root) = temp_git_root();
    let branch = crate::git::run_git_at(&root, ["branch", "--show-current"])
        .unwrap()
        .trim()
        .to_owned();
    let remote_ref = format!("refs/remotes/origin/{branch}");
    let branch_remote_key = format!("branch.{branch}.remote");
    let branch_merge_key = format!("branch.{branch}.merge");
    let branch_merge_ref = format!("refs/heads/{branch}");
    crate::git::run_git_status_at(&root, ["update-ref", remote_ref.as_str(), "HEAD"]).unwrap();
    crate::git::run_git_status_at(&root, ["config", branch_remote_key.as_str(), "origin"]).unwrap();
    crate::git::run_git_status_at(
        &root,
        [
            "config",
            branch_merge_key.as_str(),
            branch_merge_ref.as_str(),
        ],
    )
    .unwrap();
    crate::git::run_git_status_at(&root, ["checkout", "-b", "backup/rewrite"]).unwrap();
    fs::write(root.join("backup.txt"), "backup\n").unwrap();
    commit_all(&root, "backup only");
    crate::git::run_git_status_at(&root, ["checkout", branch.as_str()]).unwrap();

    let history = load_git_history(&root);
    let subjects = history
        .commits
        .iter()
        .map(|commit| commit.subject.as_str())
        .collect::<Vec<_>>();

    assert!(
        history.error.is_none(),
        "history error: {:?}",
        history.error
    );
    assert!(subjects.contains(&"initial"));
    assert!(!subjects.contains(&"backup only"));
}

#[test]
fn git_history_uses_head_when_upstream_is_missing() {
    let (_temp, root) = temp_git_root();

    let history = load_git_history(&root);
    let subjects = history
        .commits
        .iter()
        .map(|commit| commit.subject.as_str())
        .collect::<Vec<_>>();

    assert!(
        history.error.is_none(),
        "history error: {:?}",
        history.error
    );
    assert_eq!(subjects, vec!["initial"]);
}

#[test]
fn git_history_empty_repo_without_head_returns_empty_history() {
    let (_temp, root) = temp_root();
    init_git_repo(&root);

    let history = try_load_git_history(&root).unwrap();

    assert!(history.error.is_none());
    assert!(history.commits.is_empty());
}

#[test]
fn git_history_upstream_ancestor_commits_use_normal_text_color() {
    let (_temp, root) = temp_git_root();
    fs::write(root.join("tracked.txt"), "shared tip\n").unwrap();
    commit_all(&root, "shared upstream tip");
    let branch = update_origin_tracking_ref_to_head(&root);
    configure_origin_upstream(&root, &branch);
    fs::write(root.join("tracked.txt"), "local only\n").unwrap();
    commit_all(&root, "local only");

    let history = load_git_history(&root);

    assert!(
        history.error.is_none(),
        "history error: {:?}",
        history.error
    );
    let ancestor = history
        .commits
        .iter()
        .find(|commit| commit.subject == "initial")
        .unwrap();
    assert!(!ancestor.has_remote_ref());
    assert!(ancestor.shared_with_remote);
    let local = history
        .commits
        .iter()
        .find(|commit| commit.subject == "local only")
        .unwrap();
    assert!(!local.shared_with_remote);

    let palette = ThemePalette::light();
    let file_cache = BTreeMap::new();
    let rows = git_history_rows(&history, None, &file_cache, IconMode::Ascii);
    let ancestor_row = git_history_commit_row(&rows, "initial");
    let local_row = git_history_commit_row(&rows, "local only");
    assert_eq!(
        git_history_style(ancestor_row, palette).fg,
        Some(palette.text)
    );
    assert_eq!(
        git_history_style(local_row, palette).fg,
        Some(palette.success)
    );
}

#[test]
fn git_history_without_upstream_shares_exact_remote_ref_commits_only() {
    let (_temp, root) = temp_git_root();
    fs::write(root.join("tracked.txt"), "remote label tip\n").unwrap();
    commit_all(&root, "remote label tip");
    update_origin_tracking_ref_to_head(&root);
    fs::write(root.join("tracked.txt"), "local only\n").unwrap();
    commit_all(&root, "local only");

    let history = load_git_history(&root);

    assert!(
        history.error.is_none(),
        "history error: {:?}",
        history.error
    );
    let remote_tip = history
        .commits
        .iter()
        .find(|commit| commit.subject == "remote label tip")
        .unwrap();
    assert!(remote_tip.has_remote_ref());
    assert!(remote_tip.shared_with_remote);
    let ancestor = history
        .commits
        .iter()
        .find(|commit| commit.subject == "initial")
        .unwrap();
    assert!(!ancestor.has_remote_ref());
    assert!(!ancestor.shared_with_remote);
    let local = history
        .commits
        .iter()
        .find(|commit| commit.subject == "local only")
        .unwrap();
    assert!(!local.shared_with_remote);

    let palette = ThemePalette::light();
    let file_cache = BTreeMap::new();
    let rows = git_history_rows(&history, None, &file_cache, IconMode::Ascii);
    let remote_tip_row = git_history_commit_row(&rows, "remote label tip");
    let ancestor_row = git_history_commit_row(&rows, "initial");
    let local_row = git_history_commit_row(&rows, "local only");
    assert_eq!(
        git_history_style(remote_tip_row, palette).fg,
        Some(palette.text)
    );
    assert_eq!(
        git_history_style(ancestor_row, palette).fg,
        Some(palette.success)
    );
    assert_eq!(
        git_history_style(local_row, palette).fg,
        Some(palette.success)
    );
}

#[test]
fn git_history_caps_visible_commits_at_50() {
    let (_temp, root) = temp_git_root();
    for index in 0..60 {
        let message = format!("commit {index:02}");
        crate::git::run_git_status_at(&root, ["commit", "--allow-empty", "-m", message.as_str()])
            .unwrap();
    }

    let history = load_git_history(&root);

    assert!(
        history.error.is_none(),
        "history error: {:?}",
        history.error
    );
    assert_eq!(history.commits.len(), 50);
    assert!(
        history
            .commits
            .iter()
            .any(|commit| commit.subject == "commit 59")
    );
    assert!(
        !history
            .commits
            .iter()
            .any(|commit| commit.subject == "initial")
    );
}

#[test]
fn git_history_expand_caches_files_and_opens_committed_diff() {
    let (_temp, root) = temp_git_root();
    fs::write(root.join("tracked.txt"), "changed\n").unwrap();
    fs::write(root.join("new.txt"), "new\n").unwrap();
    fs::remove_file(root.join("delete_me.txt")).unwrap();
    crate::git::run_git_status_at(&root, ["mv", "rename_old.txt", "rename_new.txt"]).unwrap();
    commit_all(&root, "mixed changes");
    crate::git::run_git_status_at(&root, ["update-ref", "refs/remotes/origin/main", "HEAD"])
        .unwrap();
    let mut app = test_app(root);
    app.active_side_panel = SidePanel::Git;
    app.focus_pane = FocusPane::Side;
    app.git_panel_focus = GitPanelFocus::History;

    app.git_history_selected_line = app
        .git_history
        .commits
        .iter()
        .position(|commit| commit.subject == "mixed changes")
        .unwrap();
    app.activate_selected_git_history_row(false);
    let expanded = app.git_history_expanded_commit.clone().unwrap();
    let files = app.git_history_file_cache.get(&expanded).unwrap();
    assert!(
        files
            .iter()
            .any(|file| file.status == GitCommitFileStatus::Modified && file.path == "tracked.txt")
    );
    assert!(
        files
            .iter()
            .any(|file| file.status == GitCommitFileStatus::Added && file.path == "new.txt")
    );
    assert!(files.iter().any(|file| file.status == GitCommitFileStatus::Deleted && file.path == "delete_me.txt"));
    assert!(files.iter().any(|file| {
        file.status == GitCommitFileStatus::Renamed
            && file.old_path.as_deref() == Some("rename_old.txt")
            && file.path == "rename_new.txt"
    }));
    assert!(
        app.git_history
            .commits
            .iter()
            .find(|commit| commit.sha == expanded)
            .is_some_and(GitHistoryCommit::has_remote_ref)
    );

    let rows = git_history_rows(
        &app.git_history,
        app.git_history_expanded_commit.as_deref(),
        &app.git_history_file_cache,
        app.icon_mode,
    );
    app.git_history_selected_line = rows
        .iter()
        .position(
            |row| matches!(&row.kind, GitHistoryRowKind::File(file) if file.path == "tracked.txt"),
        )
        .unwrap();
    app.activate_selected_git_history_row(true);

    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::GitDiff(diff))
            if matches!(&diff.target, GitDiffTarget::CommitFile(file) if file.path == "tracked.txt")
    ));
    let text = render_to_text(&mut app, 120, 24);
    assert!(text.contains("tracked.txt"));
    assert!(text.contains("base"));
    assert!(text.contains("changed"));
}

#[test]
fn git_history_committed_diff_opens_decoded_spaced_rename_path() {
    let (_temp, root) = temp_git_root();
    let old_path = "history old name.txt";
    let new_path = "history new name.txt";
    fs::write(root.join(old_path), "history rename\n").unwrap();
    crate::git::run_git_status_at(&root, ["add", old_path]).unwrap();
    commit_all(&root, "add history spaced source");
    crate::git::run_git_status_at(&root, ["mv", old_path, new_path]).unwrap();
    commit_all(&root, "rename spaced history file");
    let mut app = test_app(root);
    app.active_side_panel = SidePanel::Git;
    app.focus_pane = FocusPane::Side;
    app.git_panel_focus = GitPanelFocus::History;

    app.git_history_selected_line = app
        .git_history
        .commits
        .iter()
        .position(|commit| commit.subject == "rename spaced history file")
        .unwrap();
    app.activate_selected_git_history_row(false);
    let expanded = app.git_history_expanded_commit.clone().unwrap();
    let files = app.git_history_file_cache.get(&expanded).unwrap();
    assert!(files.iter().any(|file| {
        file.status == GitCommitFileStatus::Renamed
            && file.old_path.as_deref() == Some(old_path)
            && file.path == new_path
    }));

    let rows = git_history_rows(
        &app.git_history,
        app.git_history_expanded_commit.as_deref(),
        &app.git_history_file_cache,
        app.icon_mode,
    );
    app.git_history_selected_line = rows
        .iter()
        .position(|row| {
            matches!(
                &row.kind,
                GitHistoryRowKind::File(file)
                    if file.path == new_path && file.old_path.as_deref() == Some(old_path)
            )
        })
        .unwrap();
    app.activate_selected_git_history_row(true);

    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::GitDiff(diff))
            if matches!(
                &diff.target,
                GitDiffTarget::CommitFile(file)
                    if file.path == new_path && file.old_path.as_deref() == Some(old_path)
            )
    ));
    let text = render_to_text(&mut app, 120, 24);
    assert!(text.contains(old_path), "{text}");
    assert!(text.contains(new_path), "{text}");
    assert!(text.contains("history rename"), "{text}");
}

#[test]
fn git_history_refresh_preserves_expanded_file_rows() {
    let (_temp, root) = temp_git_root();
    fs::write(root.join("tracked.txt"), "changed\n").unwrap();
    commit_all(&root, "keep expanded files");
    let mut app = test_app(root);
    app.git_panel_focus = GitPanelFocus::History;
    app.git_history_selected_line = app
        .git_history
        .commits
        .iter()
        .position(|commit| commit.subject == "keep expanded files")
        .unwrap();

    app.activate_selected_git_history_row(false);
    let expanded = app.git_history_expanded_commit.clone().unwrap();
    assert!(app.git_history_file_cache.contains_key(&expanded));

    app.refresh_project_state();
    let rows = git_history_rows(
        &app.git_history,
        app.git_history_expanded_commit.as_deref(),
        &app.git_history_file_cache,
        app.icon_mode,
    );

    assert_eq!(
        app.git_history_expanded_commit.as_deref(),
        Some(expanded.as_str())
    );
    assert!(app.git_history_file_cache.contains_key(&expanded));
    assert!(rows.iter().any(
        |row| matches!(&row.kind, GitHistoryRowKind::File(file) if file.path == "tracked.txt")
    ));
    assert!(!rows.iter().any(|row| row.text.contains("loading files...")));
}

#[test]
fn git_history_refresh_collapses_expanded_commit_that_disappears() {
    let (_temp, root) = temp_git_root();
    fs::write(root.join("tracked.txt"), "changed\n").unwrap();
    commit_all(&root, "drop expanded commit");
    let mut app = test_app(root.clone());
    app.git_panel_focus = GitPanelFocus::History;
    app.git_history_selected_line = app
        .git_history
        .commits
        .iter()
        .position(|commit| commit.subject == "drop expanded commit")
        .unwrap();

    app.activate_selected_git_history_row(false);
    let expanded = app.git_history_expanded_commit.clone().unwrap();
    assert!(app.git_history_file_cache.contains_key(&expanded));

    crate::git::run_git_status_at(&root, ["reset", "--hard", "HEAD~1"]).unwrap();
    app.refresh_project_state();

    assert_eq!(app.git_history_expanded_commit, None);
    assert!(!app.git_history_file_cache.contains_key(&expanded));
    assert!(
        app.git_history
            .commits
            .iter()
            .all(|commit| commit.sha != expanded)
    );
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
        load_git_diff_target_content(&root, &GitDiffTarget::CommitFile(tracked.clone()));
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
fn activity_rail_renders_without_old_side_tab_row() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();

    let text = render_to_text(&mut app, 110, 24);

    assert!(text.contains("Explorer"));
    assert!(text.contains("Dashboard"));
    assert!(app.layout.activity_rail.is_some());
    assert!(
        app.layout
            .activity_rail_hits
            .iter()
            .any(|hit| hit.item == ActivityRailItem::Settings)
    );
    assert!(!text.contains(" Explorer  Git "));
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Core(MainView::Dashboard))
    ));
}

#[test]
fn explorer_and_git_side_panels_render() {
    let (_temp, root) = temp_root();
    fs::write(root.join("README.md"), "hello\n").unwrap();
    let mut app = test_app(root);
    app.icon_mode = IconMode::Ascii;
    app.explorer.selected = app
        .explorer
        .rows
        .iter()
        .position(|row| row.name == "README.md")
        .unwrap();

    let explorer = render_to_text(&mut app, 100, 20);
    assert!(explorer.contains("Explorer"));
    assert!(explorer.contains("README.md"));
    let explorer_lines = explorer.lines().collect::<Vec<_>>();
    let explorer_selected = explorer_lines[app
        .layout
        .explorer_row_hits
        .iter()
        .find(|hit| hit.index == app.explorer.selected)
        .unwrap()
        .y as usize];
    assert!(explorer_selected.contains("[F] README.md"));
    assert!(!explorer_selected.contains("> [F] README.md"));

    app.active_side_panel = SidePanel::Git;
    let git = render_to_text(&mut app, 100, 20);
    assert!(git.contains("Git"));
    assert!(git.contains("state: unavailable"));
    let git_lines = git.lines().collect::<Vec<_>>();
    let git_selected = git_lines[app.layout.side_panel.unwrap().y.saturating_add(1) as usize];
    assert!(git_selected.contains("branch:"));
    assert!(!git_selected.contains("> branch:"));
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
fn charts_tab_renders_filters_kpis_charts_and_task_table() {
    let (_temp, root) = temp_root();
    init_git_repo(&root);
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(
        root.join("src/lib.rs"),
        "fn source() {}\nfn source_two() {}\n",
    )
    .unwrap();
    commit_all(&root, "source");
    let mut app = test_app(root.clone());
    let mut run = dashboard_recent_task(&root, "chart-workflow", TaskStatus::Completed);
    run.metadata.labels = vec!["bug".to_owned()];
    run.metadata.steps = vec![dashboard_priced_step(
        "implement",
        Some(HarnessKind::Codex),
        "gpt-5.3-codex",
        StepUsageMetrics {
            tokens_read: 1_000_000,
            tokens_written: 250_000,
            tokens_cached: 500_000,
            ..StepUsageMetrics::default()
        },
    )];
    write_dashboard_final_patch_text(&run, &large_added_lines_patch(1_200));
    app.recent_tasks = vec![run];
    app.refresh_chart_cache();
    app.open_core_tab(MainView::Charts);

    let text = render_to_text(&mut app, 130, 56);

    assert!(text.contains("Charts"), "{text}");
    assert!(text.contains("KPI Totals"), "{text}");
    assert!(text.contains("Complexity & Quality Metrics"), "{text}");
    assert!(
        text.contains("Defect Density: 500.00 / 1K LOC  defects 1"),
        "{text}"
    );
    assert!(text.contains("Code Churn Rate: 60000.00%"), "{text}");
    assert!(text.contains("Task Cost Histogram"), "{text}");
    assert!(text.contains("No known cost: 0"), "{text}");
    assert!(text.contains("$4.00-$5.00"), "{text}");
    assert!(text.contains("1 tasks"), "{text}");
    assert!(text.contains("total    $4.46"), "{text}");
    assert!(text.contains("Step Cost / Time"), "{text}");
    assert!(text.contains("Token Mix By Step"), "{text}");
    assert!(text.contains("Tasks"), "{text}");
    assert!(text.contains("chart-work"), "{text}");
    assert!(text.contains("Source LOC: 2"), "{text}");
    assert!(text.contains("Cost / 1K LOC"), "{text}");
    assert!(text.contains("Uncached Read"), "{text}");
    assert!(!text.contains("Total LOC"), "{text}");
    assert!(text.contains("1.2K"), "{text}");
    let cached_index = text.find("Cached").unwrap();
    let uncached_index = text.find("Uncached Read").unwrap();
    let written_index = text.find("Written").unwrap();
    assert!(cached_index < uncached_index, "{text}");
    assert!(uncached_index < written_index, "{text}");
}

#[test]
fn charts_render_uses_warmed_loc_cache_without_rereading_patch() {
    let AppFixture { workspace, mut app } = AppFixture::new();
    let root = workspace.root.clone();
    let run = dashboard_recent_task(&root, "chart-workflow", TaskStatus::Completed);
    write_dashboard_final_patch_text(&run, &large_added_lines_patch(42));
    app.recent_tasks = vec![run];

    reset_chart_loc_load_count();
    app.refresh_chart_cache();
    assert_eq!(chart_loc_load_count(), 1);

    app.open_core_tab(MainView::Charts);
    render_to_text(&mut app, 130, 56);
    render_to_text(&mut app, 130, 56);

    assert_eq!(chart_loc_load_count(), 1);
}

#[test]
fn charts_quality_metrics_render_na_rates_when_source_loc_unavailable() {
    let AppFixture { workspace, mut app } = AppFixture::new();
    let root = workspace.root.clone();
    let mut run = dashboard_recent_task(&root, "chart-workflow", TaskStatus::Completed);
    run.metadata.labels = vec!["defect".to_owned()];
    app.recent_tasks = vec![run];
    app.refresh_chart_cache();
    app.open_core_tab(MainView::Charts);

    let text = render_to_text(&mut app, 130, 56);

    assert!(text.contains("Complexity & Quality Metrics"), "{text}");
    assert!(text.contains("Defect Density: n/a  defects 1"), "{text}");
    assert!(text.contains("Code Churn Rate: n/a"), "{text}");
}

#[test]
fn charts_skip_subtask_group_parent_metrics_but_keep_child_tasks() {
    let (_temp, root) = temp_root();
    let (mut parent, _first, mut second) = dashboard_subtask_group_tasks(
        &root,
        TaskStatus::Completed,
        TaskStatus::Completed,
        TaskStatus::Completed,
    );
    parent.metadata.steps = vec![dashboard_priced_step(
        "parent",
        Some(HarnessKind::Codex),
        "gpt-5",
        StepUsageMetrics {
            tokens_read: 9_000,
            ..StepUsageMetrics::default()
        },
    )];
    second.metadata.steps = vec![dashboard_priced_step(
        "child",
        Some(HarnessKind::Codex),
        "gpt-5",
        StepUsageMetrics {
            tokens_read: 300,
            tokens_written: 20,
            ..StepUsageMetrics::default()
        },
    )];

    let aggregate = aggregate_charts_for_test(
        &[parent, second.clone()],
        &ChartsFilterState {
            time: ChartsTimeFilter::All,
            ..ChartsFilterState::default()
        },
        OffsetDateTime::now_utc(),
    );

    assert_eq!(aggregate.tasks.len(), 1);
    assert_eq!(aggregate.tasks[0].task_id, second.metadata.id);
    assert_eq!(aggregate.totals.usage.tokens_read, 300);
    assert_eq!(aggregate.totals.usage.tokens_written, 20);
}

#[test]
fn charts_limit_estimates_are_global_dollar_only_kpis() {
    let AppFixture { workspace, mut app } = AppFixture::new();
    let root = workspace.root.clone();
    let now = OffsetDateTime::now_utc();
    let mut run = completed_priced_limit_history_task(
        &root,
        "chart-limit-workflow",
        now - time::Duration::minutes(15),
        1,
    );
    run.metadata.steps[0].id = "implement".to_owned();
    app.recent_tasks = vec![run];
    app.harness_limits = vec![codex_available_limit_entry(
        50.0,
        25.0,
        Some((now + time::Duration::hours(1)).unix_timestamp()),
        Some((now + time::Duration::days(2)).unix_timestamp()),
    )];
    app.charts
        .filters
        .workflows
        .insert("filtered-out".to_owned());
    app.refresh_chart_cache();
    app.open_core_tab(MainView::Charts);

    let buffer = render_to_buffer(&mut app, 150, 56);
    let row = row_containing(&buffer, "Limits  Codex").expect("limits KPI row");
    let row_text = buffer_row_text(&buffer, row, 0, 150);

    assert!(row_text.contains("Limits  Codex 5h ~$3.50 wk ~$7.00"));
    assert!(!row_text.contains('%'), "{row_text}");
}

#[test]
fn charts_filters_support_keyboard_mouse_and_persisted_state() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    let root = workspace.root.clone();
    app.recent_tasks = vec![dashboard_recent_task(&root, "wf-a", TaskStatus::Completed)];
    app.refresh_chart_cache();
    app.open_core_tab(MainView::Charts);

    app.handle_key(
        KeyEvent::new(KeyCode::Right, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.charts.filters.time, ChartsTimeFilter::Last30d);

    app.handle_key(
        KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(matches!(
        app.charts.picker,
        Some(ChartsPickerState {
            filter: ChartsSetFilterKind::Workflow,
            ..
        })
    ));

    app.handle_key(
        KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.charts.filters.workflows.contains("wf-a"));

    app.charts.picker = None;
    render_to_text(&mut app, 130, 50);
    let status_hit = app
        .layout
        .main_content_hits
        .iter()
        .find(|hit| {
            matches!(
                hit.kind,
                MainContentHitKind::ChartsFilter(ChartsFilterKind::Status)
            )
        })
        .unwrap()
        .clone();
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        status_hit.area.x,
        status_hit.area.y,
    ));
    assert!(matches!(
        app.charts.picker,
        Some(ChartsPickerState {
            filter: ChartsSetFilterKind::Status,
            ..
        })
    ));

    render_to_text(&mut app, 130, 50);
    let row_hit = app
        .layout
        .popover_hits
        .iter()
        .find(|hit| matches!(hit.kind, PopoverHitKind::ChartsPickerEntry(0)))
        .unwrap()
        .clone();
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        row_hit.area.x,
        row_hit.area.y,
    ));
    assert!(app.charts.filters.statuses.contains("completed"));

    let (state, warning) = load_tui_state(&root);
    assert!(warning.is_none());
    assert_eq!(state.charts.time, ChartsTimeFilter::Last30d);
    assert!(state.charts.workflows.contains("wf-a"));
    assert!(state.charts.statuses.contains("completed"));

    let restored = test_app(root);
    assert_eq!(restored.charts.filters.time, ChartsTimeFilter::Last30d);
    assert!(restored.charts.filters.workflows.contains("wf-a"));
    assert!(restored.charts.filters.statuses.contains("completed"));

    app.charts.picker = None;
    app.charts.focus = ChartsFocusRegion::Model;
    app.handle_key(
        KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.charts.focus, ChartsFocusRegion::CostHistogram);
    app.handle_key(
        KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.charts.focus, ChartsFocusRegion::StepBars);
}

#[test]
fn backlog_slash_bare_opens_panel_from_any_mode() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    app.composer.mode = ComposerMode::Interactive;
    app.composer.prompt = "/backlog".to_owned();

    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert!(app.side_panel_visible);
    assert_eq!(app.active_side_panel, SidePanel::Backlog);
    assert_eq!(app.focus_pane, FocusPane::Side);
    assert_eq!(app.composer.prompt, "");
    assert!(app.backlog_items.is_empty());
}

#[test]
fn backlog_slash_adds_task_with_literal_add_and_dependencies() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    let root = workspace.root.clone();
    app.composer.workflow_id = "ask".to_owned();
    let dependency = uuid::Uuid::new_v4();
    app.composer.prompt = format!("/backlog --depends-on {dependency} add this task");

    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(app.composer.prompt, "");
    assert!(app.composer.image_attachments.is_empty());
    assert_eq!(app.active_side_panel, SidePanel::Backlog);
    assert_eq!(app.backlog_items.len(), 1);
    let item = &app.backlog_items[0];
    assert_eq!(item.title, "add this task");
    assert_eq!(item.prompt, "add this task");
    assert_eq!(item.workflow_id, "ask");
    assert_eq!(item.depends_on, [dependency]);
    assert_eq!(load_backlog_items(&root).unwrap(), app.backlog_items);
}

#[test]
fn backlog_slash_rejects_add_from_interactive_mode() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    app.composer.mode = ComposerMode::Interactive;
    app.composer.prompt = "/backlog add later".to_owned();

    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(
        app.error_message.as_deref(),
        Some("/backlog add is only available in workflow mode")
    );
    assert!(app.backlog_items.is_empty());
    assert_eq!(app.composer.prompt, "/backlog add later");
}

#[test]
fn backlog_slash_image_only_add_persists_image_and_reveals_panel() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    app.composer.workflow_id = "ask".to_owned();
    app.add_composer_png_attachment(composer_png_attachment("image.png", 2, 1, 8))
        .unwrap();
    app.composer.prompt = "/backlog".to_owned();

    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(app.active_side_panel, SidePanel::Backlog);
    assert!(app.composer.image_attachments.is_empty());
    assert_eq!(app.backlog_items.len(), 1);
    let item = &app.backlog_items[0];
    assert_eq!(item.prompt, "Inspect the attached image(s).");
    assert_eq!(item.image_attachments.len(), 1);
    assert!(item.image_attachments[0].path.is_file());
    let attachment_path = item.image_attachments[0].path.as_str().replace('\\', "/");
    assert!(attachment_path.contains(".forgra/backlog/attachments"));
}

#[test]
fn backlog_panel_renders_rows_and_action_hits() {
    let (_temp, root) = temp_root();
    add_backlog_item(
        &root,
        "Render backlog row".to_owned(),
        "ask".to_owned(),
        Vec::new(),
        &[],
    )
    .unwrap();
    let mut app = test_app(root);
    app.side_panel_width = 80;
    app.icon_mode = IconMode::Unicode;
    app.backlog_items[0].github = Some(GitHubBacklogSource {
        repo: GitHubRepo::parse("owner/repo").unwrap(),
        issue_id: 123,
        issue_number: 45,
        issue_url: "https://github.com/owner/repo/issues/45".to_owned(),
        original_labels: vec!["forgra".to_owned()],
        synced_at: OffsetDateTime::now_utc(),
    });
    app.backlog_items[0].labels = vec!["ui".to_owned(), "needs-review".to_owned()];
    app.backlog_items[0].image_attachments = vec![
        HarnessImageAttachment {
            name: "one.png".to_owned(),
            path: Utf8PathBuf::from("attachments/one.png"),
            mime_type: "image/png".to_owned(),
            width: 2,
            height: 1,
            size_bytes: 8,
        },
        HarnessImageAttachment {
            name: "two.png".to_owned(),
            path: Utf8PathBuf::from("attachments/two.png"),
            mime_type: "image/png".to_owned(),
            width: 2,
            height: 1,
            size_bytes: 8,
        },
    ];
    app.reveal_side_panel(SidePanel::Backlog);

    let buffer = render_to_buffer(&mut app, 140, 20);
    let text = buffer_to_text(&buffer);

    assert!(text.contains("Backlog"));
    assert!(text.contains("Render backlog row"));
    assert!(text.contains("▶ Run"));
    assert!(text.contains("ask"));
    assert!(text.contains("gh#45"));
    assert!(text.contains("#ui"));
    assert!(text.contains("#needs-review"));
    assert!(text.contains("img:2"));
    assert!(text.contains("triage: pending"));
    assert_eq!(app.layout.backlog_row_hits.len(), 3);
    assert_eq!(app.layout.backlog_action_hits.len(), 1);
    let mut row_hits = app.layout.backlog_row_hits.clone();
    row_hits.sort_by_key(|hit| hit.y);
    assert_eq!(row_hits[0].index, 0);
    assert_eq!(row_hits[1].index, 0);
    assert_eq!(row_hits[2].index, 0);
    assert_eq!(row_hits[1].y, row_hits[0].y + 1);
    assert_eq!(row_hits[2].y, row_hits[1].y + 1);
    let action_hit = app.layout.backlog_action_hits[0];
    assert_eq!(action_hit.index, 0);
    assert_eq!(action_hit.y, row_hits[1].y);
    assert_eq!(
        action_hit.x_end - action_hit.x_start + 1,
        UnicodeWidthStr::width("▶ Run") as u16
    );
    let panel = app.layout.side_panel.unwrap();
    let title_row = buffer_row_text(
        &buffer,
        row_hits[0].y,
        panel.x.saturating_add(1),
        panel.width.saturating_sub(2),
    );
    assert!(title_row.contains("Render backlog row"));
    assert!(!title_row.contains("▶ Run"));
}

#[test]
fn backlog_panel_renders_separator_between_items_without_hit_target() {
    let (_temp, root) = temp_root();
    add_backlog_item(
        &root,
        "First backlog item".to_owned(),
        "ask".to_owned(),
        Vec::new(),
        &[],
    )
    .unwrap();
    add_backlog_item(
        &root,
        "Second backlog item".to_owned(),
        "ask".to_owned(),
        Vec::new(),
        &[],
    )
    .unwrap();
    let mut app = test_app(root);
    app.side_panel_width = 60;
    app.reveal_side_panel(SidePanel::Backlog);

    let buffer = render_to_buffer(&mut app, 120, 20);
    let panel = app.layout.side_panel.unwrap();
    let inner_x = panel.x.saturating_add(1);
    let inner_width = panel.width.saturating_sub(2);
    let mut first_hits = app
        .layout
        .backlog_row_hits
        .iter()
        .filter(|hit| hit.index == 0)
        .cloned()
        .collect::<Vec<_>>();
    let mut second_hits = app
        .layout
        .backlog_row_hits
        .iter()
        .filter(|hit| hit.index == 1)
        .cloned()
        .collect::<Vec<_>>();
    first_hits.sort_by_key(|hit| hit.y);
    second_hits.sort_by_key(|hit| hit.y);

    assert_eq!(first_hits.len(), 3);
    assert_eq!(second_hits.len(), 2);
    assert_eq!(first_hits[1].y, first_hits[0].y + 1);
    assert_eq!(first_hits[2].y, first_hits[1].y + 1);
    let separator_y = first_hits[2].y + 1;
    assert_eq!(second_hits[0].y, separator_y + 1);
    assert!(
        !app.layout
            .backlog_row_hits
            .iter()
            .any(|hit| hit.y == separator_y)
    );
    assert!(
        buffer_row_text(&buffer, separator_y, inner_x, inner_width)
            .trim()
            .is_empty()
    );
    assert_eq!(app.layout.backlog_action_hits.len(), 2);
}

#[test]
fn backlog_panel_mouse_clicks_open_details_and_queue_only_run_action() {
    let (_temp, root) = temp_git_root();
    add_backlog_item(
        &root,
        "First selectable item".to_owned(),
        "ask".to_owned(),
        Vec::new(),
        &[],
    )
    .unwrap();
    add_backlog_item(
        &root,
        "Second selectable item".to_owned(),
        "ask".to_owned(),
        Vec::new(),
        &[],
    )
    .unwrap();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.side_panel_width = 70;
    app.max_active_tasks = 0;
    app.reveal_side_panel(SidePanel::Backlog);
    render_to_buffer(&mut app, 130, 20);
    let newest_id = app.backlog_items[0].id;
    let older_id = app.backlog_items[1].id;

    let panel = app.layout.side_panel.unwrap();
    let content_x = panel.x.saturating_add(1);
    let mut older_hits = app
        .layout
        .backlog_row_hits
        .iter()
        .filter(|hit| hit.index == 1)
        .cloned()
        .collect::<Vec<_>>();
    older_hits.sort_by_key(|hit| hit.y);
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        content_x,
        older_hits[0].y,
    ));
    assert_eq!(app.backlog_selected_line, 1);
    assert!(app.active_tasks.is_empty());
    assert_eq!(app.active_side_panel, SidePanel::Backlog);
    assert!(app.side_panel_visible);
    assert_eq!(app.focus_pane, FocusPane::Main);
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::BacklogDetail(tab)) if tab.item_id == older_id
    ));

    let mut newest_hits = app
        .layout
        .backlog_row_hits
        .iter()
        .filter(|hit| hit.index == 0)
        .cloned()
        .collect::<Vec<_>>();
    newest_hits.sort_by_key(|hit| hit.y);
    let newest_action = app
        .layout
        .backlog_action_hits
        .iter()
        .find(|hit| hit.index == 0)
        .copied()
        .unwrap();
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        newest_action.x_end + 3,
        newest_hits[1].y,
    ));
    assert_eq!(app.backlog_selected_line, 0);
    assert!(app.active_tasks.is_empty());
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::BacklogDetail(tab)) if tab.item_id == newest_id
    ));

    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            newest_action.x_start,
            newest_action.y,
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.error_message.is_none());
    assert!(matches!(
        app.confirmation,
        Some((_, ConfirmAction::QueueBacklogItem { .. }))
    ));
    app.execute_confirmed(
        ConfirmAction::QueueBacklogItem {
            item_id: app.backlog_items[0].id,
        },
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.active_tasks.len(), 1);
    assert_eq!(app.backlog_items.len(), 1);
}

#[test]
fn backlog_panel_clicking_same_item_reuses_detail_tab() {
    let (_temp, root) = temp_root();
    add_backlog_item(
        &root,
        "Reusable detail item".to_owned(),
        "ask".to_owned(),
        Vec::new(),
        &[],
    )
    .unwrap();
    let mut app = test_app(root);
    app.side_panel_width = 70;
    app.reveal_side_panel(SidePanel::Backlog);
    render_to_buffer(&mut app, 130, 20);
    let item_id = app.backlog_items[0].id;
    let row = app
        .layout
        .backlog_row_hits
        .iter()
        .find(|hit| hit.index == 0)
        .cloned()
        .unwrap();
    let panel = app.layout.side_panel.unwrap();
    let content_x = panel.x.saturating_add(1);

    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        content_x,
        row.y,
    ));
    let first_tab_id = app.tabs[app.active_tab].id;
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        content_x,
        row.y,
    ));

    assert_eq!(app.tabs[app.active_tab].id, first_tab_id);
    assert_eq!(
        app.tabs
            .iter()
            .filter(|tab| matches!(&tab.kind, MainTabKind::BacklogDetail(detail) if detail.item_id == item_id))
            .count(),
        1
    );
}

#[test]
fn backlog_keyboard_o_opens_details_and_enter_still_queues() {
    let (_temp, root) = temp_git_root();
    add_backlog_item(
        &root,
        "Keyboard backlog item".to_owned(),
        "ask".to_owned(),
        Vec::new(),
        &[],
    )
    .unwrap();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.max_active_tasks = 0;
    app.reveal_side_panel(SidePanel::Backlog);
    render_to_buffer(&mut app, 120, 18);
    let item_id = app.backlog_items[0].id;

    app.handle_key(
        KeyEvent::new(KeyCode::Char('o'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(app.active_side_panel, SidePanel::Backlog);
    assert!(app.side_panel_visible);
    assert_eq!(app.focus_pane, FocusPane::Main);
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::BacklogDetail(tab)) if tab.item_id == item_id
    ));
    assert!(app.confirmation.is_none());

    app.focus_pane = FocusPane::Side;
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert!(matches!(
        app.confirmation,
        Some((_, ConfirmAction::QueueBacklogItem { item_id: queued })) if queued == item_id
    ));
}

#[test]
fn backlog_detail_tab_renders_readable_fields_and_raw_json() {
    let (_temp, root) = temp_root();
    let item = add_backlog_item(
        &root,
        "Detailed backlog task\n\nDetailed prompt body".to_owned(),
        "plan_implement_review".to_owned(),
        Vec::new(),
        &[],
    )
    .unwrap();
    let dependency = uuid::Uuid::new_v4();
    let duplicate_run = uuid::Uuid::new_v4();
    let duplicate_target = BacklogDuplicateTarget {
        kind: BacklogDuplicateTargetKind::Task,
        id: duplicate_run,
    };
    let mut app = test_app(root);
    let detail_item = &mut app.backlog_items[0];
    detail_item.id = item.id;
    detail_item.created_at = OffsetDateTime::UNIX_EPOCH;
    detail_item.depends_on = vec![dependency];
    detail_item.labels = vec!["ui".to_owned(), "needs-review".to_owned()];
    detail_item.priority = BacklogPriority::P0;
    detail_item.duplicate_of = Some(duplicate_target);
    detail_item.source = Some(TrackerItemSource {
        connector_id: Some("linear-main".to_owned()),
        provider: TrackerProvider::Linear,
        remote_id: "remote-7".to_owned(),
        remote_key: "ENG-7".to_owned(),
        url: "https://linear.example/ENG-7".to_owned(),
        original_labels: vec!["Team UI".to_owned()],
        labels: vec!["team-ui".to_owned()],
    });
    detail_item.github = Some(GitHubBacklogSource {
        repo: GitHubRepo::parse("owner/repo").unwrap(),
        issue_id: 123,
        issue_number: 45,
        issue_url: "https://github.com/owner/repo/issues/45".to_owned(),
        original_labels: vec!["forgra".to_owned()],
        synced_at: OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(3),
    });
    detail_item.image_attachments = vec![HarnessImageAttachment {
        name: "shot.png".to_owned(),
        path: Utf8PathBuf::from("backlog/attachments/shot.png"),
        mime_type: "image/png".to_owned(),
        width: 640,
        height: 480,
        size_bytes: 12_345,
    }];
    detail_item.triage = Some(BacklogTriageState {
        status: BacklogTriageStatus::Succeeded,
        summary: Some("Ready to run".to_owned()),
        reasons: BacklogTriageReasons {
            priority: "Blocks polish".to_owned(),
            labels: "UI work".to_owned(),
            workflow: "Needs implementation".to_owned(),
            dependencies: "Depends on prior run".to_owned(),
            duplicates: "Similar issue exists".to_owned(),
        },
        applied_labels: vec!["triaged".to_owned()],
        workflow_proposal: Some(BacklogWorkflowProposal {
            workflow_id: "ask".to_owned(),
            reason: "Question first".to_owned(),
        }),
        dependency_proposals: vec![BacklogDependencyProposal {
            task_id: dependency,
            reason: "Use prior context".to_owned(),
        }],
        duplicate_proposals: vec![BacklogDuplicateProposal {
            target: duplicate_target,
            title: "Duplicate title".to_owned(),
            reason: "Same behavior".to_owned(),
        }],
        failure: None,
        requested_at: OffsetDateTime::UNIX_EPOCH,
        completed_at: Some(OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(1)),
        failed_at: None,
        review_decisions: vec![BacklogTriageReviewDecision {
            kind: BacklogTriageReviewKind::Workflow,
            target: "ask".to_owned(),
            decision: BacklogTriageDecision::Accepted,
            decided_at: OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(2),
        }],
    });

    app.open_selected_backlog_detail();
    let buffer = render_to_buffer(&mut app, 180, 120);
    let text = buffer_to_text(&buffer);

    assert!(text.contains("Detailed backlog task"));
    assert!(text.contains(&item.id.to_string()));
    assert!(text.contains("created: 1970-01-01T00:00:00"));
    assert!(text.contains("workflow: plan_implement_review"));
    assert!(text.contains(&dependency.to_string()));
    assert!(text.contains("#ui"));
    assert!(text.contains("#needs-review"));
    assert!(text.contains("priority: p0"));
    assert!(text.contains("duplicate: task"));
    assert!(text.contains("Detailed prompt body"));
    assert!(text.contains("tracker: lin ENG-7"));
    assert!(text.contains("github repo: owner/repo"));
    assert!(text.contains("shot.png"));
    assert!(text.contains("status: succeeded"));
    assert!(text.contains("Ready to run"));
    assert!(text.contains("Blocks polish"));
    assert!(text.contains("Question first"));
    assert!(text.contains("Duplicate title"));
    assert!(text.contains("accepted"));
    assert!(text.contains("Raw JSON"));
    assert!(text.contains("\"title\": \"Detailed backlog task\""));
    assert!(text.contains("\"workflow_id\": \"plan_implement_review\""));
}

#[test]
fn backlog_detail_tab_title_truncates_only_visible_label_title() {
    let (_temp, root) = temp_root();
    let hidden_tail = "hidden backlog label tail";
    let long_title = format!(
        "Backlog detail title with wide chars 漢字 and enough text to exceed sixty columns {hidden_tail}"
    );
    let item =
        add_backlog_item(&root, long_title.clone(), "ask".to_owned(), Vec::new(), &[]).unwrap();
    let mut app = test_app(root);

    app.open_selected_backlog_detail();
    let title = app.tab_title(&app.tabs[app.active_tab]);
    assert!(title.starts_with("Backlog: "));
    let title_portion = title.strip_prefix("Backlog: ").unwrap();
    assert_eq!(UnicodeWidthStr::width(title_portion), 60);
    assert!(title_portion.contains('…'));
    assert!(!title.contains(hidden_tail));

    let detail_text = render_to_text(&mut app, 220, 120);
    assert!(detail_text.contains("Backlog detail title with wide chars"));
    assert!(detail_text.contains(hidden_tail));
    assert!(detail_text.contains("\"title\":"));
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::BacklogDetail(tab))
            if tab.item_id == item.id && tab.title == long_title
    ));

    app.backlog_items.clear();
    let fallback_title = app.tab_title(&app.tabs[app.active_tab]);
    assert_eq!(fallback_title, title);
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::BacklogDetail(tab)) if tab.title == long_title
    ));
}

#[test]
fn backlog_panel_narrow_width_truncates_without_wrapping() {
    let (_temp, root) = temp_root();
    add_backlog_item(
        &root,
        "Extremely long backlog title that must stay on the title row only".to_owned(),
        "very_long_workflow_identifier".to_owned(),
        Vec::new(),
        &[],
    )
    .unwrap();
    let mut app = test_app(root);
    app.side_panel_width = 18;
    app.reveal_side_panel(SidePanel::Backlog);

    let buffer = render_to_buffer(&mut app, 60, 12);
    let text = buffer_to_text(&buffer);
    let panel = app.layout.side_panel.unwrap();
    let inner_x = panel.x.saturating_add(1);
    let inner_width = panel.width.saturating_sub(2);
    let mut row_hits = app.layout.backlog_row_hits.clone();
    row_hits.sort_by_key(|hit| hit.y);

    assert_eq!(row_hits.len(), 3);
    let title_row = buffer_row_text(&buffer, row_hits[0].y, inner_x, inner_width);
    let metadata_row = buffer_row_text(&buffer, row_hits[1].y, inner_x, inner_width);
    assert_eq!(
        UnicodeWidthStr::width(title_row.as_str()),
        inner_width as usize
    );
    assert_eq!(
        UnicodeWidthStr::width(metadata_row.as_str()),
        inner_width as usize
    );
    assert!(title_row.contains('…'));
    assert!(metadata_row.contains("Run"));
    assert!(!text.contains("title row only"));
}

#[test]
fn backlog_enter_queues_with_current_target_options_and_removes_item() {
    let (_temp, root) = temp_git_root();
    let (dependency, _) = write_completed_ask_task(&root, "ask", "Dependency", "# Answer");
    let item = add_backlog_item(
        &root,
        "Queued backlog task".to_owned(),
        "ask".to_owned(),
        vec![dependency],
        &[composer_png_attachment("image.png", 2, 1, 8)],
    )
    .unwrap();
    let backlog_attachment_path = item.image_attachments[0].path.clone();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    app.max_active_tasks = 0;
    app.reveal_side_panel(SidePanel::Backlog);
    render_to_text(&mut app, 120, 24);

    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(matches!(
        app.confirmation,
        Some((_, ConfirmAction::QueueBacklogItem { .. }))
    ));
    app.execute_confirmed(
        ConfirmAction::QueueBacklogItem { item_id: item.id },
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert!(app.error_message.is_none());
    assert!(app.backlog_items.is_empty());
    assert!(!backlog_attachment_path.exists());
    assert!(load_backlog_items(&root).unwrap().is_empty());
    assert_eq!(app.active_tasks.len(), 1);
    let active = app.active_tasks.values().next().unwrap();
    assert!(active.tab_id.is_none());
    assert!(active.detached);
    let metadata = read_active_task_metadata(active);
    assert_eq!(metadata.workflow_id, "ask");
    assert_eq!(metadata.depends_on, [dependency]);
    let input = metadata.input.as_ref().unwrap();
    assert_eq!(input.user_prompt, "Queued backlog task");
    assert_same_path(&input.target, &root);
    assert_eq!(input.image_attachments.len(), 1);
    assert_eq!(
        input.image_attachments[0].path.as_str(),
        "attachments/image-01.png"
    );
    assert!(
        active
            .task_dir
            .as_ref()
            .unwrap()
            .join(input.image_attachments[0].path.as_str())
            .is_file()
    );
}

#[test]
fn backlog_launch_reloads_persisted_item_before_confirmation_and_queueing() {
    let (_temp, root) = temp_git_root();
    let (dependency, _) = write_completed_ask_task(&root, "ask", "Dependency", "# Answer");
    let duplicate = BacklogDuplicateTarget {
        kind: BacklogDuplicateTargetKind::Task,
        id: uuid::Uuid::new_v4(),
    };
    let image = composer_png_attachment("persisted.png", 2, 1, 4);
    let item = add_backlog_item(
        &root,
        "Stale in-memory prompt".to_owned(),
        "missing_workflow".to_owned(),
        Vec::new(),
        &[image],
    )
    .unwrap();
    let (mut app, app_tx, _log_tx) = test_app_with_channels(root.clone());
    app.max_active_tasks = 0;
    app.reveal_side_panel(SidePanel::Backlog);
    assert_eq!(app.backlog_items[0].workflow_id, "missing_workflow");
    assert_eq!(
        app.backlog_items[0].triage.as_ref().unwrap().status,
        BacklogTriageStatus::Pending
    );

    let persisted_triage = BacklogTriageState {
        status: BacklogTriageStatus::Succeeded,
        summary: Some("Ready to launch.".to_owned()),
        reasons: BacklogTriageReasons::default(),
        applied_labels: vec!["persisted-label".to_owned()],
        workflow_proposal: None,
        dependency_proposals: Vec::new(),
        duplicate_proposals: Vec::new(),
        failure: None,
        requested_at: OffsetDateTime::now_utc(),
        completed_at: Some(OffsetDateTime::now_utc()),
        failed_at: None,
        review_decisions: Vec::new(),
    };
    let store = ArtifactStore::find_from(&root, item.id).unwrap();
    let mut metadata = store.read_metadata().unwrap();
    metadata.title = "Persisted title".to_owned();
    metadata.prompt = "Persisted prompt".to_owned();
    metadata.workflow_id = "ask".to_owned();
    metadata.input.as_mut().unwrap().user_prompt = "Persisted prompt".to_owned();
    metadata.depends_on = vec![dependency];
    metadata.labels = vec!["persisted-label".to_owned()];
    metadata.priority = Some("p0".to_owned());
    metadata.triage = Some(serde_json::to_value(&persisted_triage).unwrap());
    metadata.duplicate_of = Some(serde_json::to_value(duplicate).unwrap());
    store.replace_metadata(&metadata).unwrap();

    app.queue_selected_backlog_item(&app_tx);

    assert!(app.confirmation.is_none());
    assert!(app.error_message.is_none());
    assert!(app.backlog_items.is_empty());
    let active = app.active_tasks.values().next().unwrap();
    let queued_metadata = read_active_task_metadata(active);
    assert_eq!(queued_metadata.workflow_id, "ask");
    assert_eq!(queued_metadata.prompt, "Persisted prompt");
    assert_eq!(queued_metadata.depends_on, [dependency]);
    assert_eq!(queued_metadata.labels, ["persisted-label"]);
    assert_eq!(queued_metadata.priority.as_deref(), Some("p0"));
    assert!(queued_metadata.graph.is_some());
    assert!(!queued_metadata.steps.is_empty());
    assert!(
        queued_metadata
            .steps
            .iter()
            .all(|step| step.status == StepStatus::Pending)
    );
    let runtime_options = queued_metadata.runtime_options.as_ref().unwrap();
    assert_eq!(runtime_options.depends_on(), &[dependency]);
    assert_eq!(runtime_options.labels(), &["persisted-label".to_owned()]);
    assert_eq!(
        queued_metadata
            .triage
            .as_ref()
            .and_then(|value| value.get("status"))
            .and_then(serde_json::Value::as_str),
        Some("succeeded")
    );
    assert_eq!(
        queued_metadata
            .duplicate_of
            .clone()
            .map(serde_json::from_value::<BacklogDuplicateTarget>)
            .transpose()
            .unwrap(),
        Some(duplicate)
    );
    let input = queued_metadata.input.as_ref().unwrap();
    assert_eq!(input.user_prompt, "Persisted prompt");
    assert_eq!(input.image_attachments.len(), 1);
    assert_eq!(
        input.image_attachments[0].path,
        Utf8PathBuf::from("attachments/image-01.png")
    );
    let copied_image = active
        .task_dir
        .as_ref()
        .unwrap()
        .join(input.image_attachments[0].path.as_str());
    assert_eq!(fs::read(copied_image).unwrap(), [137, 80, 78, 71]);

    let manifest_value: serde_json::Value = read_json(super::scheduler::tui_launch_manifest_path(
        active.task_dir.as_ref().unwrap(),
    ))
    .unwrap();
    assert_eq!(manifest_value["operation"], "start");
    assert_eq!(manifest_value["workflow_id"], "ask");
    assert_eq!(
        manifest_value["input"]["image_attachments"][0]["path"],
        "attachments/image-01.png"
    );
    assert_eq!(
        manifest_value["options"]["labels"],
        json!(["persisted-label"])
    );
    assert_eq!(
        manifest_value["options"]["depends_on"],
        json!([dependency])
    );
}

#[test]
fn backlog_run_recovers_stopped_graphless_workflow_record() {
    let (_temp, root) = temp_git_root();
    let item = add_backlog_item(
        &root,
        "Recover stranded backlog task".to_owned(),
        "ask".to_owned(),
        Vec::new(),
        &[],
    )
    .unwrap();
    let store = ArtifactStore::find_from(&root, item.id).unwrap();
    let mut metadata = store.read_metadata().unwrap();
    metadata.status = TaskStatus::Stopped;
    metadata.triage = None;
    metadata.graph = None;
    metadata.steps.clear();
    metadata.step_executions.clear();
    store.replace_metadata(&metadata).unwrap();

    let (mut app, app_tx, _log_tx) = test_app_with_channels(root.clone());
    app.max_active_tasks = 0;
    app.reveal_side_panel(SidePanel::Backlog);

    assert_eq!(app.backlog_items.iter().map(|item| item.id).collect::<Vec<_>>(), [item.id]);

    app.queue_selected_backlog_item(&app_tx);

    assert!(app.error_message.is_none());
    assert!(app.backlog_items.is_empty());
    let active = app.active_tasks.values().next().unwrap();
    let queued_metadata = read_active_task_metadata(active);
    assert_eq!(queued_metadata.id, item.id);
    assert_eq!(queued_metadata.status, TaskStatus::Queued);
    assert!(queued_metadata.graph.is_some());
    assert!(!queued_metadata.steps.is_empty());
    assert!(
        queued_metadata
            .steps
            .iter()
            .all(|step| step.status == StepStatus::Pending)
    );

    let manifest_value: serde_json::Value = read_json(super::scheduler::tui_launch_manifest_path(
        active.task_dir.as_ref().unwrap(),
    ))
    .unwrap();
    assert_eq!(manifest_value["operation"], "start");
    assert_eq!(manifest_value["workflow_id"], "ask");
}

#[test]
fn backlog_run_attachment_failure_preserves_stopped_graphless_record() {
    let (_temp, root) = temp_git_root();
    let image = composer_png_attachment("missing.png", 2, 1, 4);
    let item = add_backlog_item(
        &root,
        "Recover with missing image".to_owned(),
        "ask".to_owned(),
        Vec::new(),
        &[image],
    )
    .unwrap();
    fs::remove_file(&item.image_attachments[0].path).unwrap();
    let store = ArtifactStore::find_from(&root, item.id).unwrap();
    let mut metadata = store.read_metadata().unwrap();
    metadata.status = TaskStatus::Stopped;
    metadata.triage = None;
    metadata.graph = None;
    metadata.steps.clear();
    metadata.step_executions.clear();
    store.replace_metadata(&metadata).unwrap();

    let (mut app, app_tx, _log_tx) = test_app_with_channels(root.clone());
    app.max_active_tasks = 0;
    app.reveal_side_panel(SidePanel::Backlog);

    assert_eq!(
        app.backlog_items
            .iter()
            .map(|item| item.id)
            .collect::<Vec<_>>(),
        [item.id]
    );

    app.queue_selected_backlog_item(&app_tx);

    assert!(app.error_message.is_some());
    assert!(app.active_tasks.is_empty());
    assert_eq!(
        app.backlog_items
            .iter()
            .map(|item| item.id)
            .collect::<Vec<_>>(),
        [item.id]
    );
    let preserved = store.read_metadata().unwrap();
    assert_eq!(preserved.status, TaskStatus::Stopped);
    assert!(preserved.graph.is_none());
    assert!(preserved.steps.is_empty());
    assert!(preserved.step_executions.is_empty());
    assert!(!super::scheduler::tui_launch_manifest_path(store.root()).exists());
}

#[tokio::test(flavor = "current_thread")]
async fn backlog_queue_failure_keeps_item() {
    let (_temp, root) = temp_git_root();
    add_backlog_item(
        &root,
        "Missing workflow task".to_owned(),
        "missing_workflow".to_owned(),
        Vec::new(),
        &[],
    )
    .unwrap();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());

    app.queue_selected_backlog_item(&app_tx);
    assert!(matches!(
        app.confirmation,
        Some((_, ConfirmAction::QueueBacklogItem { .. }))
    ));
    app.execute_confirmed(
        ConfirmAction::QueueBacklogItem {
            item_id: app.backlog_items[0].id,
        },
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert!(
        app.error_message
            .as_deref()
            .is_some_and(|message| message.contains("missing_workflow"))
    );
    assert_eq!(app.backlog_items.len(), 1);
    assert_eq!(load_backlog_items(&root).unwrap().len(), 1);
    assert!(app.active_tasks.is_empty());
}

#[test]
fn backlog_launch_review_modal_lists_and_applies_triage_proposals() {
    let (_temp, root) = temp_git_root();
    let dependency = uuid::Uuid::new_v4();
    let duplicate = BacklogDuplicateTarget {
        kind: BacklogDuplicateTargetKind::Task,
        id: uuid::Uuid::new_v4(),
    };
    let mut item = add_backlog_item(
        &root,
        "Launch reviewed backlog item".to_owned(),
        "ask".to_owned(),
        Vec::new(),
        &[],
    )
    .unwrap();
    item.priority = BacklogPriority::P1;
    item.triage = Some(BacklogTriageState {
        status: BacklogTriageStatus::Succeeded,
        summary: Some("Needs review before launch.".to_owned()),
        reasons: BacklogTriageReasons::default(),
        applied_labels: Vec::new(),
        workflow_proposal: Some(BacklogWorkflowProposal {
            workflow_id: "plan_implement_review".to_owned(),
            reason: "Needs implementation and review.".to_owned(),
        }),
        dependency_proposals: vec![BacklogDependencyProposal {
            task_id: dependency,
            reason: "Depends on existing work.".to_owned(),
        }],
        duplicate_proposals: vec![BacklogDuplicateProposal {
            target: duplicate,
            title: "Similar task".to_owned(),
            reason: "Same requested behavior.".to_owned(),
        }],
        failure: None,
        requested_at: OffsetDateTime::now_utc(),
        completed_at: Some(OffsetDateTime::now_utc()),
        failed_at: None,
        review_decisions: Vec::new(),
    });
    let store = ArtifactStore::find_from(&root, item.id).unwrap();
    let mut metadata = store.read_metadata().unwrap();
    metadata.priority = Some("p1".to_owned());
    metadata.triage = item
        .triage
        .as_ref()
        .map(serde_json::to_value)
        .transpose()
        .unwrap();
    write_json(store.metadata_path(), &metadata).unwrap();
    let loaded_items = load_backlog_items(&root).unwrap();
    assert_eq!(
        loaded_items[0].triage.as_ref().unwrap().status,
        BacklogTriageStatus::Succeeded
    );
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    app.reveal_side_panel(SidePanel::Backlog);

    app.queue_selected_backlog_item(&app_tx);

    let message = app.confirmation.as_ref().unwrap().0.clone();
    assert!(
        message.contains("Review triage proposals before running."),
        "{message}"
    );
    assert!(message.contains("Workflow [new]: plan_implement_review"));
    assert!(message.contains("Dependency [new]:"));
    assert!(message.contains("Duplicate [new]:"));
    assert!(message.contains("a accept next proposal"));

    app.handle_key(
        KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let items = load_backlog_items(&root).unwrap();
    assert_eq!(items[0].workflow_id, "plan_implement_review");
    assert!(
        app.confirmation
            .as_ref()
            .unwrap()
            .0
            .contains("Workflow [accepted]: plan_implement_review")
    );

    app.handle_key(
        KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let items = load_backlog_items(&root).unwrap();
    assert_eq!(items[0].depends_on, [dependency]);
    assert!(
        app.confirmation
            .as_ref()
            .unwrap()
            .0
            .contains("Dependency [accepted]:")
    );

    app.handle_key(
        KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let items = load_backlog_items(&root).unwrap();
    assert_eq!(items[0].duplicate_of, Some(duplicate));
    assert_eq!(
        app.confirmation.as_ref().unwrap().0,
        "All triage proposals have been reviewed. Run this backlog item now?"
    );
}

#[test]
fn feature_suggestions_modal_adds_multiple_backlog_items_without_closing() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    let root = workspace.root.clone();
    app.composer.workflow_id = "ask".to_owned();
    app.feature_suggestions_dialogs
        .push_back(FeatureSuggestionsDialog {
            task_id: uuid::Uuid::new_v4(),
            features: vec![
                feature_suggestion_item(
                    "Improve diff review",
                    "Makes review handoff faster.",
                    90,
                    "Common in Git clients.",
                ),
                feature_suggestion_item(
                    "Backlog templates",
                    "Reduces repeated task entry.",
                    60,
                    "Common in backlog tools.",
                ),
            ],
            selected: 0,
            scroll: 0,
        });
    show_dashboard_for_modal(&mut app);

    let text = render_to_text(&mut app, 120, 24);
    assert!(text.contains("Feature Suggestions"));
    assert!(text.contains("[090] Improve diff review"));
    assert!(text.contains("Makes review handoff faster."));
    assert!(text.contains("[ Add ]"));
    assert_eq!(app.layout.feature_suggestion_add_hits.len(), 2);

    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.backlog_items.len(), 1);
    assert!(app.feature_suggestions_dialogs.front().unwrap().features[0].added);
    assert!(app.pending_feature_suggestions_dialog().is_some());
    assert_eq!(app.backlog_items[0].workflow_id, "ask");
    assert_eq!(
        app.backlog_items[0].prompt,
        "Improve diff review\n\nMakes review handoff faster."
    );

    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.backlog_items.len(), 1, "added rows are disabled");

    let text = render_to_text(&mut app, 120, 24);
    assert!(text.contains("[ Added ]"));
    let second_add = feature_suggestion_add_hit(&app, 1);
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        second_add.area.x,
        second_add.area.y,
    ));

    assert_eq!(app.backlog_items.len(), 2);
    assert!(app.feature_suggestions_dialogs.front().unwrap().features[1].added);
    assert!(app.pending_feature_suggestions_dialog().is_some());
    assert_eq!(
        load_backlog_items(&root)
            .unwrap()
            .into_iter()
            .map(|item| item.prompt)
            .collect::<BTreeSet<_>>(),
        BTreeSet::from([
            "Improve diff review\n\nMakes review handoff faster.".to_owned(),
            "Backlog templates\n\nReduces repeated task entry.".to_owned(),
        ])
    );
}

#[test]
fn audit_findings_modal_creates_backlog_fix_and_disables_duplicate_clicks() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    let root = workspace.root.clone();
    let summary_task_id = uuid::Uuid::new_v4();
    app.audit_findings_dialogs.push_back(AuditFindingsDialog {
        summary_task_id,
        target: root.clone(),
        workflow_id: "ask".to_owned(),
        options: TaskOptions::with_step_harness_overrides([(
            "ask".to_owned(),
            StepHarnessOverride {
                model: Some("gpt-fix".to_owned()),
                ..StepHarnessOverride::default()
            },
        )]),
        summary: "Audit found queue risk.".to_owned(),
        empty_message: None,
        min_severity: None,
        findings: vec![audit_finding_item(
            "Fix queue apply race",
            "high",
            "Queue",
            "Fix the queue apply race and run cargo test.",
        )],
        selected: 0,
        selected_action: AuditFindingAction::Backlog,
        scroll: 0,
    });
    show_dashboard_for_modal(&mut app);

    let text = render_to_text(&mut app, 130, 28);
    assert!(text.contains("Audit Findings: 1 finding"), "{text}");
    assert!(text.contains("[high] Fix queue apply race"), "{text}");
    assert!(text.contains("Summary: Audit found queue risk."), "{text}");
    assert!(text.contains("[ Backlog ]"), "{text}");
    assert!(text.contains("[ Enqueue ]"), "{text}");
    assert!(!text.contains("[ Fix ]"), "{text}");
    assert!(!text.contains("Audit Finding Fix"), "{text}");
    let backlog_hit = audit_finding_action_hit(&app, 0, AuditFindingAction::Backlog);
    let enqueue_hit = audit_finding_action_hit(&app, 0, AuditFindingAction::Enqueue);
    assert!(backlog_hit.enabled);
    assert!(enqueue_hit.enabled);

    app.handle_key(
        KeyEvent::new(KeyCode::Right, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(
        app.audit_findings_dialogs[0].selected_action,
        AuditFindingAction::Enqueue
    );
    app.handle_key(
        KeyEvent::new(KeyCode::Left, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(
        app.audit_findings_dialogs[0].selected_action,
        AuditFindingAction::Backlog
    );

    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        backlog_hit.area.x,
        backlog_hit.area.y,
    ));

    assert_eq!(app.backlog_items.len(), 1);
    assert_eq!(app.backlog_items[0].workflow_id, "ask");
    assert_eq!(app.backlog_items[0].depends_on, vec![summary_task_id]);
    assert_eq!(
        app.backlog_items[0].prompt,
        "Fix the queue apply race and run cargo test."
    );
    assert!(matches!(
        app.audit_findings_dialogs[0].findings[0].created,
        Some(AuditFindingCreatedTask::Backlog(id)) if id == app.backlog_items[0].id
    ));
    let loaded_items = load_backlog_items(&root).unwrap();
    assert_eq!(loaded_items, app.backlog_items);
    let restarted = test_app(root.clone());
    assert_eq!(restarted.backlog_items, loaded_items);
    let after = render_to_text(&mut app, 130, 28);
    assert!(after.contains("[ Backlog ]"), "{after}");
    assert!(!after.contains("[ Enqueue ]"), "{after}");
    let disabled_hit = audit_finding_action_hit(&app, 0, AuditFindingAction::Backlog);
    assert!(!disabled_hit.enabled);

    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        disabled_hit.area.x,
        disabled_hit.area.y,
    ));
    assert_eq!(app.backlog_items.len(), 1);
    assert!(app.pending_audit_findings_dialog().is_some());
}

#[test]
fn audit_findings_queue_now_uses_captured_workflow_options_and_summary_dependency() {
    let (_temp, root) = temp_git_root();
    let (dependency, _) = write_completed_ask_task(&root, "ask", "Dependency", "# Done");
    let (summary_task_id, _) = write_completed_audit_codebase_summary_task(
        &root,
        json!({
            "summary": "Ready.",
            "findings": []
        }),
    );
    let (mut app, _app_tx, _log_tx) = test_app_with_channels(root.clone());
    app.max_active_tasks = 0;
    app.audit_findings_dialogs.push_back(AuditFindingsDialog {
        summary_task_id,
        target: root.clone(),
        workflow_id: "ask".to_owned(),
        options: TaskOptions::with_step_harness_overrides([(
            "ask".to_owned(),
            StepHarnessOverride {
                model: Some("gpt-captured-fix".to_owned()),
                ..StepHarnessOverride::default()
            },
        )])
        .with_depends_on([dependency]),
        summary: "Audit found test gap.".to_owned(),
        empty_message: None,
        min_severity: None,
        findings: vec![audit_finding_item(
            "Add queue retry coverage",
            "medium",
            "Queue",
            "Add queue retry coverage and run cargo test.",
        )],
        selected: 0,
        selected_action: AuditFindingAction::Backlog,
        scroll: 0,
    });
    show_dashboard_for_modal(&mut app);
    let text = render_to_text(&mut app, 130, 28);
    assert!(text.contains("[ Backlog ]"), "{text}");
    assert!(text.contains("[ Enqueue ]"), "{text}");
    assert!(!text.contains("Audit Finding Fix"), "{text}");
    let enqueue_hit = audit_finding_action_hit(&app, 0, AuditFindingAction::Enqueue);
    assert!(enqueue_hit.enabled);

    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        enqueue_hit.area.x,
        enqueue_hit.area.y,
    ));

    assert_eq!(app.active_tasks.len(), 1, "error: {:?}", app.error_message);
    let active = app.active_tasks.values().next().unwrap();
    let metadata = read_active_task_metadata(active);
    assert_eq!(metadata.workflow_id, "ask");
    assert_eq!(
        metadata.input.as_ref().unwrap().user_prompt,
        "Add queue retry coverage and run cargo test."
    );
    assert_eq!(
        metadata.depends_on.iter().copied().collect::<BTreeSet<_>>(),
        BTreeSet::from([dependency, summary_task_id])
    );
    let ask_step = metadata.graph.as_ref().unwrap().step("ask").unwrap();
    assert_eq!(ask_step.harness_role, None);
    assert_eq!(
        ask_step.harness_profile_role,
        Some(HarnessRole::WorkflowPlan)
    );
    let manifest =
        super::scheduler::read_tui_launch_manifest(active.task_dir.as_ref().unwrap()).unwrap();
    assert_eq!(
        manifest
            .workflow_options()
            .unwrap()
            .harness_override_for_step("ask")
            .and_then(|override_config| override_config.model.as_deref()),
        Some("gpt-captured-fix")
    );
    assert!(matches!(
        app.audit_findings_dialogs[0].findings[0].created,
        Some(AuditFindingCreatedTask::Queued(id)) if id == metadata.id
    ));

    let after = render_to_text(&mut app, 130, 28);
    assert!(after.contains("[ Queued ]"), "{after}");
    assert!(!after.contains("[ Enqueue ]"), "{after}");
    let disabled_hit = audit_finding_action_hit(&app, 0, AuditFindingAction::Enqueue);
    assert!(!disabled_hit.enabled);
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        disabled_hit.area.x,
        disabled_hit.area.y,
    ));
    assert_eq!(app.active_tasks.len(), 1);
}

#[test]
fn audit_codebase_summary_backlog_action_creates_all_findings_and_keeps_dialog_visible() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx,
        log_tx: _log_tx,
    } = ChannelAppFixture::new();
    let root = workspace.root.clone();
    let (summary_task_id, summary_dir) = write_completed_audit_codebase_summary_task_with_action(
        &root,
        json!({
            "summary": "Two actionable issues.",
            "findings": [
                audit_finding_json("Fix queue apply race", "high", "Queue", "Fix the queue apply race."),
                audit_finding_json("Improve retry status", "medium", "TUI", "Improve retry status handling.")
            ]
        }),
        AuditFindingsAction::Backlog,
    );
    let task_key =
        seed_active_task_for_finished_task(&mut app, summary_task_id, summary_dir.clone());

    app.handle_tui_message_with_sender(
        TuiMessage::Task(TuiTaskMessage::Finished {
            task_key,
            result: Ok(crate::task_runner::TaskOutcome {
                task_id: summary_task_id,
                status: TaskStatus::Completed,
                task_dir: summary_dir,
            }),
        }),
        &app_tx,
    );

    assert!(app.completion_result_dialogs.is_empty());
    assert_eq!(app.audit_findings_dialogs.len(), 1);
    assert_eq!(app.backlog_items.len(), 2);
    assert_eq!(
        app.backlog_items
            .iter()
            .map(|item| item.prompt.clone())
            .collect::<BTreeSet<_>>(),
        BTreeSet::from([
            "Fix the queue apply race.".to_owned(),
            "Improve retry status handling.".to_owned()
        ])
    );
    assert!(
        app.backlog_items
            .iter()
            .all(|item| item.workflow_id == "plan_implement_review"
                && item.depends_on == vec![summary_task_id])
    );
    assert!(
        app.audit_findings_dialogs[0]
            .findings
            .iter()
            .all(|finding| matches!(finding.created, Some(AuditFindingCreatedTask::Backlog(_))))
    );
    assert!(app.pending_audit_findings_dialog().is_some());
    assert_eq!(
        app.status_message.as_deref(),
        Some("audit findings ready; created 2 backlog items")
    );
    let loaded_items = load_backlog_items(&root).unwrap();
    assert_eq!(loaded_items, app.backlog_items);

    let expected_items = app.backlog_items.clone();
    drop(app);

    let restarted = test_app(root.clone());
    assert_eq!(restarted.backlog_items, expected_items);
}

#[test]
fn audit_codebase_summary_backlog_action_skips_invalid_legacy_findings() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx,
        log_tx: _log_tx,
    } = ChannelAppFixture::new();
    let root = workspace.root.clone();
    let mut missing_fix_prompt =
        audit_finding_json("Missing prompt", "medium", "TUI", "Fill this in.");
    missing_fix_prompt
        .as_object_mut()
        .unwrap()
        .remove("fix_prompt");
    let mut blank_title = audit_finding_json("Blank title", "low", "TUI", "Do not run.");
    blank_title["title"] = json!("   ");
    let (summary_task_id, summary_dir) = write_completed_audit_codebase_summary_task_with_action(
        &root,
        json!({
            "summary": "Two valid issues and two invalid legacy rows.",
            "findings": [
                audit_finding_json("Fix queue apply race", "high", "Queue", "Fix the queue apply race."),
                missing_fix_prompt,
                blank_title,
                audit_finding_json("Improve retry status", "medium", "TUI", "Improve retry status handling.")
            ]
        }),
        AuditFindingsAction::Backlog,
    );
    let task_key =
        seed_active_task_for_finished_task(&mut app, summary_task_id, summary_dir.clone());

    app.handle_tui_message_with_sender(
        TuiMessage::Task(TuiTaskMessage::Finished {
            task_key,
            result: Ok(crate::task_runner::TaskOutcome {
                task_id: summary_task_id,
                status: TaskStatus::Completed,
                task_dir: summary_dir,
            }),
        }),
        &app_tx,
    );

    assert_eq!(app.audit_findings_dialogs.len(), 1);
    assert_eq!(app.audit_findings_dialogs[0].findings.len(), 2);
    assert_eq!(app.backlog_items.len(), 2);
    assert_eq!(
        app.backlog_items
            .iter()
            .map(|item| item.prompt.clone())
            .collect::<BTreeSet<_>>(),
        BTreeSet::from([
            "Fix the queue apply race.".to_owned(),
            "Improve retry status handling.".to_owned()
        ])
    );
    assert!(
        app.audit_findings_dialogs[0]
            .findings
            .iter()
            .all(|finding| matches!(finding.created, Some(AuditFindingCreatedTask::Backlog(_))))
    );
    assert_eq!(
        app.status_message.as_deref(),
        Some("audit findings ready; created 2 backlog items")
    );
}

#[test]
fn audit_codebase_summary_queue_now_action_creates_detached_fix_tasks() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx,
        log_tx: _log_tx,
    } = ChannelAppFixture::git();
    let root = workspace.root.clone();
    app.max_active_tasks = 0;
    let (summary_task_id, summary_dir) = write_completed_audit_codebase_summary_task_with_action(
        &root,
        json!({
            "summary": "Two actionable issues.",
            "findings": [
                audit_finding_json("Fix queue apply race", "high", "Queue", "Fix the queue apply race."),
                audit_finding_json("Improve retry status", "medium", "TUI", "Improve retry status handling.")
            ]
        }),
        AuditFindingsAction::QueueNow,
    );
    let task_key =
        seed_active_task_for_finished_task(&mut app, summary_task_id, summary_dir.clone());

    app.handle_tui_message_with_sender(
        TuiMessage::Task(TuiTaskMessage::Finished {
            task_key,
            result: Ok(crate::task_runner::TaskOutcome {
                task_id: summary_task_id,
                status: TaskStatus::Completed,
                task_dir: summary_dir,
            }),
        }),
        &app_tx,
    );

    assert_eq!(app.active_tasks.len(), 2, "error: {:?}", app.error_message);
    assert!(
        app.active_tasks
            .values()
            .all(|active| active.tab_id.is_none())
    );
    assert!(app.active_tasks.values().all(|active| active.detached));
    let persisted_tasks = app
        .active_tasks
        .values()
        .map(|active| {
            let task_dir = active.task_dir.as_ref().expect("queued task dir").clone();
            assert!(task_metadata_path(&task_dir).exists());
            let metadata = read_active_task_metadata(active);
            assert_eq!(metadata.workflow_id, "plan_implement_review");
            assert_eq!(metadata.depends_on, vec![summary_task_id]);
            assert!(matches!(
                metadata.status,
                TaskStatus::Queued | TaskStatus::WaitingForDependencies
            ));
            let input = metadata.input.as_ref().unwrap();
            let fix_metadata = &input.input.as_ref().unwrap()["audit_codebase_fix"];
            assert_eq!(
                fix_metadata["summary_task_id"],
                json!(summary_task_id.to_string())
            );
            assert_eq!(fix_metadata["automatic_queue_now"], json!(true));
            let manifest = super::scheduler::read_tui_launch_manifest(&task_dir).unwrap();
            assert_eq!(
                manifest.workflow_options().unwrap().depends_on(),
                &[summary_task_id]
            );
            match &manifest.operation {
                crate::launch_manifest::TuiLaunchOperation::Start {
                    workflow_id,
                    input: manifest_input,
                    jobs,
                    options,
                } => {
                    assert_eq!(workflow_id, "plan_implement_review");
                    assert_eq!(*jobs, 1);
                    assert_eq!(manifest_input.user_prompt, input.user_prompt);
                    assert_eq!(options.depends_on(), &[summary_task_id]);
                    assert_eq!(
                        manifest_input.input.as_ref().unwrap()["audit_codebase_fix"]
                            ["automatic_queue_now"],
                        json!(true)
                    );
                }
                other => panic!("expected start workflow manifest, got {other:?}"),
            }
            (metadata.id, input.user_prompt.clone(), task_dir)
        })
        .collect::<Vec<_>>();
    let prompts = persisted_tasks
        .iter()
        .map(|(_, prompt, _)| prompt.clone())
        .collect::<BTreeSet<_>>();
    assert_eq!(
        prompts,
        BTreeSet::from([
            "Fix the queue apply race.".to_owned(),
            "Improve retry status handling.".to_owned()
        ])
    );
    assert!(
        app.audit_findings_dialogs[0]
            .findings
            .iter()
            .all(|finding| matches!(finding.created, Some(AuditFindingCreatedTask::Queued(_))))
    );
    assert!(app.pending_audit_findings_dialog().is_some());
    assert_eq!(
        app.status_message.as_deref(),
        Some("audit findings ready; queued 2 fix tasks")
    );

    let expected_tasks = persisted_tasks
        .iter()
        .map(|(task_id, prompt, _)| (*task_id, prompt.clone()))
        .collect::<BTreeMap<_, _>>();
    drop(app);

    let (mut restarted, restarted_tx, _) = test_app_with_channels(root.clone());
    restarted.max_active_tasks = 0;
    restarted.restore_queued_tasks(&restarted_tx);

    let restored_task_ids = restarted
        .active_tasks
        .values()
        .map(|active| active.task_id.expect("restored task id"))
        .collect::<BTreeSet<_>>();
    assert_eq!(
        restored_task_ids,
        expected_tasks.keys().copied().collect::<BTreeSet<_>>()
    );
    for active in restarted.active_tasks.values() {
        assert!(active.tab_id.is_none());
        assert!(active.detached);
        assert_eq!(active.workflow_id, "plan_implement_review");
        let task_id = active.task_id.expect("restored task id");
        let expected_prompt = expected_tasks.get(&task_id).unwrap();
        assert_eq!(active.prompt.as_deref(), Some(expected_prompt.as_str()));
        let metadata = read_active_task_metadata(active);
        assert_eq!(metadata.workflow_id, "plan_implement_review");
        assert_eq!(metadata.depends_on, vec![summary_task_id]);
        let input = metadata.input.as_ref().unwrap();
        assert_eq!(input.user_prompt, *expected_prompt);
        let fix_metadata = &input.input.as_ref().unwrap()["audit_codebase_fix"];
        assert_eq!(fix_metadata["automatic_queue_now"], json!(true));
        assert_eq!(
            fix_metadata["summary_task_id"],
            json!(summary_task_id.to_string())
        );
    }
}

#[test]
fn audit_codebase_summary_queue_now_action_skips_invalid_legacy_findings() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx,
        log_tx: _log_tx,
    } = ChannelAppFixture::git();
    let root = workspace.root.clone();
    app.max_active_tasks = 0;
    let mut blank_fix_prompt =
        audit_finding_json("Missing fix prompt", "medium", "TUI", "Will be blank.");
    blank_fix_prompt["fix_prompt"] = json!("   ");
    let (summary_task_id, summary_dir) = write_completed_audit_codebase_summary_task_with_action(
        &root,
        json!({
            "summary": "One valid issue and one invalid legacy row.",
            "findings": [
                blank_fix_prompt,
                audit_finding_json("Fix queue apply race", "high", "Queue", "Fix the queue apply race.")
            ]
        }),
        AuditFindingsAction::QueueNow,
    );
    let task_key =
        seed_active_task_for_finished_task(&mut app, summary_task_id, summary_dir.clone());

    app.handle_tui_message_with_sender(
        TuiMessage::Task(TuiTaskMessage::Finished {
            task_key,
            result: Ok(crate::task_runner::TaskOutcome {
                task_id: summary_task_id,
                status: TaskStatus::Completed,
                task_dir: summary_dir,
            }),
        }),
        &app_tx,
    );

    assert_eq!(app.audit_findings_dialogs.len(), 1);
    assert_eq!(app.audit_findings_dialogs[0].findings.len(), 1);
    assert_eq!(app.active_tasks.len(), 1, "error: {:?}", app.error_message);
    let prompts = app
        .active_tasks
        .values()
        .map(|active| active.prompt.clone().unwrap())
        .collect::<BTreeSet<_>>();
    assert_eq!(
        prompts,
        BTreeSet::from(["Fix the queue apply race.".to_owned()])
    );
    assert!(matches!(
        app.audit_findings_dialogs[0].findings[0].created,
        Some(AuditFindingCreatedTask::Queued(_))
    ));
    assert_eq!(
        app.status_message.as_deref(),
        Some("audit findings ready; queued 1 fix task")
    );
}

#[test]
fn audit_codebase_summary_empty_findings_automatic_action_creates_no_work() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx,
        log_tx: _log_tx,
    } = ChannelAppFixture::git();
    let root = workspace.root.clone();
    app.max_active_tasks = 0;
    let (summary_task_id, summary_dir) = write_completed_audit_codebase_summary_task_with_action(
        &root,
        json!({
            "summary": "No actionable issues.",
            "findings": []
        }),
        AuditFindingsAction::QueueNow,
    );
    let task_key =
        seed_active_task_for_finished_task(&mut app, summary_task_id, summary_dir.clone());

    app.handle_tui_message_with_sender(
        TuiMessage::Task(TuiTaskMessage::Finished {
            task_key,
            result: Ok(crate::task_runner::TaskOutcome {
                task_id: summary_task_id,
                status: TaskStatus::Completed,
                task_dir: summary_dir,
            }),
        }),
        &app_tx,
    );

    assert_eq!(app.audit_findings_dialogs.len(), 1);
    assert!(app.audit_findings_dialogs[0].findings.is_empty());
    assert!(app.active_tasks.is_empty());
    assert!(app.backlog_items.is_empty());
    assert_eq!(
        app.status_message.as_deref(),
        Some("audit findings ready; queued 0 fix tasks")
    );
}

#[test]
fn audit_codebase_summary_action_best_effort_reports_failures() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx,
        log_tx: _log_tx,
    } = ChannelAppFixture::git();
    let root = workspace.root.clone();
    let (summary_task_id, summary_dir) = write_completed_audit_codebase_summary_task_with_action(
        &root,
        json!({
            "summary": "Two actionable issues.",
            "findings": [
                audit_finding_json("Fix queue apply race", "high", "Queue", "Fix the queue apply race."),
                audit_finding_json("Improve retry status", "medium", "TUI", "Improve retry status handling.")
            ]
        }),
        AuditFindingsAction::QueueNow,
    );
    let metadata_path = task_metadata_path(&summary_dir);
    let mut metadata: TaskMetadata = read_json(&metadata_path).unwrap();
    metadata.input.as_mut().unwrap().input.as_mut().unwrap()["audit_codebase"]["selected_workflow_id"] =
        json!("missing_workflow");
    write_json(&metadata_path, &metadata).unwrap();
    let task_key =
        seed_active_task_for_finished_task(&mut app, summary_task_id, summary_dir.clone());

    app.handle_tui_message_with_sender(
        TuiMessage::Task(TuiTaskMessage::Finished {
            task_key,
            result: Ok(crate::task_runner::TaskOutcome {
                task_id: summary_task_id,
                status: TaskStatus::Completed,
                task_dir: summary_dir,
            }),
        }),
        &app_tx,
    );

    assert!(app.active_tasks.is_empty());
    assert_eq!(app.audit_findings_dialogs.len(), 1);
    assert!(
        app.audit_findings_dialogs[0]
            .findings
            .iter()
            .all(|finding| finding.created.is_none())
    );
    assert_eq!(
        app.status_message.as_deref(),
        Some("audit findings ready; queued 0 fix tasks, 2 failed")
    );
    assert!(
        app.error_message
            .as_deref()
            .is_some_and(|message| message.contains("unknown workflow 'missing_workflow'"))
    );
}

#[test]
fn feature_suggestions_modal_renders_score_colored_wrapped_blocks_and_hits() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    let mut added = feature_suggestion_item(
        "Saved filters",
        "Keeps repeated review filters ready.",
        40,
        "Common in Git clients.",
    );
    added.added = true;
    app.feature_suggestions_dialogs
        .push_back(FeatureSuggestionsDialog {
            task_id: uuid::Uuid::new_v4(),
            features: vec![
                feature_suggestion_item(
                    "Priority review sync",
                    "Reason wraps across multiple visual rows so reviewers can scan context without losing the add target during busy planning sessions.",
                    90,
                    "Common in AI coding tools.",
                ),
                feature_suggestion_item(
                    "Backlog triage",
                    "Makes repeated queue grooming easier.",
                    60,
                    "Common in backlog tools.",
                ),
                added,
            ],
            selected: 0,
            scroll: 0,
        });
    show_dashboard_for_modal(&mut app);

    let buffer = render_to_buffer(&mut app, 82, 24);
    let text = buffer_to_text(&buffer);
    assert!(text.contains("[090] Priority review sync"));
    assert!(text.contains("[060] Backlog triage"));
    assert!(text.contains("[040] Saved filters"));
    assert!(text.contains("[ Added ]"));
    assert!(!text.contains("web research succeeded"));

    let high = text_position(&buffer, "[090] Priority review sync").unwrap();
    assert_eq!(buffer[high].fg, app.palette.selection_fg);
    assert_eq!(buffer[high].bg, app.palette.selection_bg);
    let selected_add = feature_suggestion_add_hit(&app, 0);
    let selected_add_cell = &buffer[(selected_add.area.x, selected_add.area.y)];
    assert_eq!(selected_add_cell.fg, app.palette.selection_fg);
    assert_eq!(selected_add_cell.bg, app.palette.selection_bg);
    assert!(selected_add_cell.modifier.contains(Modifier::BOLD));
    let reason = text_position(&buffer, "Reason wraps across multiple visual rows").unwrap();
    assert_eq!(reason.0, high.0 + UnicodeWidthStr::width("[090] ") as u16);
    assert_eq!(buffer[reason].fg, app.palette.selection_fg);
    assert_eq!(buffer[reason].bg, app.palette.selection_bg);
    let wrapped_reason = text_position(&buffer, "without losing the add target").unwrap();
    assert_ne!(buffer[(reason.0, wrapped_reason.1)].symbol(), " ");
    assert_eq!(
        buffer[(reason.0, wrapped_reason.1)].fg,
        app.palette.selection_fg
    );
    assert_eq!(
        buffer[(reason.0, wrapped_reason.1)].bg,
        app.palette.selection_bg
    );

    let middle = text_position(&buffer, "[060] Backlog triage").unwrap();
    assert_eq!(buffer[middle].fg, app.palette.accent);
    assert_ne!(buffer[middle].bg, app.palette.selection_bg);
    let middle_add = feature_suggestion_add_hit(&app, 1);
    let middle_add_cell = &buffer[(middle_add.area.x, middle_add.area.y)];
    assert_eq!(middle_add_cell.fg, app.palette.success);
    assert_ne!(middle_add_cell.fg, app.palette.accent);
    assert_ne!(middle_add_cell.bg, app.palette.selection_bg);
    assert!(middle_add_cell.modifier.contains(Modifier::BOLD));
    let low = text_position(&buffer, "[040] Saved filters").unwrap();
    assert_eq!(buffer[low].fg, app.palette.warning);

    let first_hit = app
        .layout
        .feature_suggestion_row_hits
        .iter()
        .find(|hit| hit.index == 0)
        .copied()
        .expect("first feature hit");
    assert!(first_hit.area.height >= 3);
    let added_hit = feature_suggestion_add_hit(&app, 2);
    assert_eq!(added_hit.area.width, "[ Added ]".len() as u16);
    assert_eq!(added_hit.area.y, low.1);
    let added_cell = &buffer[(added_hit.area.x, added_hit.area.y)];
    assert_eq!(added_cell.fg, app.palette.muted);
    assert_ne!(added_cell.bg, app.palette.selection_bg);

    app.feature_suggestions_dialogs.front_mut().unwrap().scroll = 1;
    let _ = render_to_buffer(&mut app, 82, 14);
    assert_eq!(
        app.layout
            .feature_suggestions_body_hit
            .as_ref()
            .unwrap()
            .scroll,
        1
    );

    let middle_hit = app
        .layout
        .feature_suggestion_row_hits
        .iter()
        .find(|hit| hit.index == 1)
        .copied()
        .expect("middle feature hit");
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        middle_hit.area.x.saturating_add(6),
        middle_hit.area.y.saturating_add(1),
    ));
    assert_eq!(app.feature_suggestions_dialogs.front().unwrap().selected, 1);
}

#[test]
fn feature_suggestions_modal_uses_tall_viewport_before_scrolling() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    let features = (0..10)
        .map(|index| {
            feature_suggestion_item(
                &format!("Viewport suggestion {}", index + 1),
                "This reason is deliberately long enough to wrap onto another rendered row while still fitting comfortably inside a tall feature suggestion dialog viewport.",
                55,
                "Common in planning tools.",
            )
        })
        .collect();
    app.feature_suggestions_dialogs
        .push_back(FeatureSuggestionsDialog {
            task_id: uuid::Uuid::new_v4(),
            features,
            selected: 0,
            scroll: 0,
        });
    show_dashboard_for_modal(&mut app);

    let _buffer = render_to_buffer(&mut app, 120, 60);
    let body = app
        .layout
        .feature_suggestions_body_hit
        .as_ref()
        .expect("feature suggestions body hit");
    assert!(body.row_count > 20);
    assert_eq!(body.max_scroll, 0);
    assert_eq!(body.scroll, 0);
    assert!(usize::from(body.viewport_height) >= body.row_count);
    assert_eq!(app.layout.feature_suggestion_row_hits.len(), 10);
    let body_bottom = body
        .content_area
        .y
        .saturating_add(body.content_area.height);
    assert!(
        app.layout
            .feature_suggestion_row_hits
            .iter()
            .all(|hit| { hit.area.y.saturating_add(hit.area.height) <= body_bottom })
    );
}

#[test]
fn git_slash_args_parse_shell_words_and_default_to_status() {
    assert_eq!(parse_git_args("").unwrap(), vec!["status"]);
    assert_eq!(
        parse_git_args(r#"commit -m "hello world""#).unwrap(),
        vec!["commit", "-m", "hello world"]
    );
    assert!(parse_git_args(r#""unterminated"#).is_err());

    let parsed = crate::queue::parse_git_queue_command(
        parse_git_args(r#"--queue-commit add "space name.txt""#).unwrap(),
    );
    assert!(parsed.queue_commit);
    assert!(!parsed.stage_all);
    assert_eq!(parsed.args, vec!["add", "space name.txt"]);
}

#[test]
fn dashboard_queue_warning_renders_open_queue_button() {
    let (_temp, root) = temp_root();
    write_blocked_queue_item(&root);
    let mut app = test_app(root);

    let text = render_to_text(&mut app, 140, 34);

    assert!(text.contains("⚠ Queue blocked"));
    assert!(text.contains("[ Open Queue ]"));
    main_hit(&app, |kind| {
        matches!(kind, MainContentHitKind::WarningOpenQueue)
    });
}

#[test]
fn queue_tab_supports_selection_and_refresh() {
    let (_temp, root) = temp_root();
    let first = write_blocked_queue_item(&root);
    let store = QueueStore::new(root.clone());
    let mut second = test_queue_item("status");
    second.status = QueueItemStatus::Pending;
    let second_id = second.id;
    store.write_item(&second).unwrap();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.open_core_tab(MainView::Queue);
    let text = render_to_text(&mut app, 140, 24);

    assert!(text.contains("Queue"));
    assert!(text.contains(&first.id.to_string()[..8]));
    assert!(text.contains(&second_id.to_string()[..8]));

    app.handle_key(
        KeyEvent::new(KeyCode::Down, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.selected_queue_item, 1);

    store.cancel_item(second_id).unwrap();
    app.handle_key(
        KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.status_message.as_deref(), Some("queue refreshed"));
    assert_eq!(
        app.queue_items
            .iter()
            .find(|item| item.id == second_id)
            .map(|item| item.status),
        Some(QueueItemStatus::Cancelled)
    );
}

#[test]
fn queue_tab_marks_conflict_rows_with_conflict_icon() {
    let (_temp, root) = temp_root();
    let conflict = write_blocked_queue_item(&root);
    let mut app = test_app(root);
    app.icon_mode = IconMode::Unicode;
    app.open_core_tab(MainView::Queue);

    let text = render_to_text(&mut app, 140, 24);

    assert!(text.contains("⚠ conflict"));
    assert!(text.contains(&conflict.id.to_string()[..8]));
    assert_eq!(
        crate::tui::queue_status::queue_conflict_icon(
            QueueItemStatus::Running,
            QueuePhase::ResolvingConflicts,
            IconMode::Unicode,
        ),
        Some("⚠")
    );
}

#[test]
fn queue_tab_renders_action_buttons_and_clicks_confirm() {
    let (_temp, root) = temp_root();
    let store = QueueStore::new(root.clone());
    let mut item = test_queue_item("reset");
    item.status = QueueItemStatus::ConfirmationRequired;
    if let QueueItemKind::GitCommand { args, .. } = &mut item.kind {
        *args = vec!["reset".to_owned(), "--hard".to_owned()];
    }
    let item_id = item.id;
    store.write_item(&item).unwrap();
    let mut app = test_app(root);
    app.open_core_tab(MainView::Queue);

    let text = render_to_text(&mut app, 140, 24);
    assert!(text.contains("[ Retry ]"));
    assert!(text.contains("[ Confirm ]"));
    assert!(text.contains("[ Cancel ]"));
    assert!(text.contains("[ Refresh ]"));

    let confirm = main_hit(&app, |kind| {
        matches!(kind, MainContentHitKind::QueueAction(QueueAction::Confirm))
    });
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        confirm.area.x,
        confirm.area.y,
    ));

    let confirmed = store.read_item(item_id).unwrap();
    assert_eq!(confirmed.status, QueueItemStatus::Pending);
    assert!(confirmed.confirmed);
}

#[test]
fn queue_tab_row_click_selects_queue_item() {
    let (_temp, root) = temp_root();
    let store = QueueStore::new(root.clone());
    let first = test_queue_item("first");
    let second = test_queue_item("second");
    store.write_item(&first).unwrap();
    store.write_item(&second).unwrap();
    let mut app = test_app(root);
    app.open_core_tab(MainView::Queue);
    render_to_text(&mut app, 140, 24);

    let row = main_hit(&app, |kind| {
        matches!(kind, MainContentHitKind::QueueItem(1))
    });
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        row.area.x,
        row.area.y,
    ));

    assert_eq!(app.selected_queue_item, 1);
}

#[test]
fn dashboard_queue_actions_report_missing_selection() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx: _,
    } = ChannelAppFixture::new();

    app.retry_selected_queue_item(&app_tx);
    assert_eq!(
        app.error_message.as_deref(),
        Some("select a queue item to retry")
    );

    app.error_message = None;
    app.cancel_selected_queue_item();
    assert_eq!(
        app.error_message.as_deref(),
        Some("select a queue item to cancel")
    );

    app.error_message = None;
    app.confirm_selected_queue_item();
    assert_eq!(app.error_message.as_deref(), Some("select a queue item"));
}

#[test]
fn dashboard_queue_actions_mutate_selected_item() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx,
        log_tx: _,
    } = ChannelAppFixture::new();
    let root = workspace.root.clone();
    let store = QueueStore::new(root.clone());
    let git_id = enqueue_git_command(&root, vec!["status".to_owned()], false).unwrap();

    app.refresh_queue();
    app.selected_queue_item = 0;
    app.cancel_selected_queue_item();

    let expected = format!("cancelled queue item {git_id}");
    assert_eq!(app.status_message.as_deref(), Some(expected.as_str()));
    assert_eq!(
        store.read_item(git_id).unwrap().status,
        QueueItemStatus::Cancelled
    );

    app.retry_selected_queue_item(&app_tx);
    let expected = format!("retry queued for {git_id}");
    assert_eq!(app.status_message.as_deref(), Some(expected.as_str()));
    assert_eq!(
        store.read_item(git_id).unwrap().status,
        QueueItemStatus::Pending
    );

    let mut item = test_queue_item("reset");
    item.status = QueueItemStatus::ConfirmationRequired;
    if let QueueItemKind::GitCommand { args, .. } = &mut item.kind {
        *args = vec!["reset".to_owned(), "--hard".to_owned()];
    }
    let confirm_id = item.id;
    store.write_item(&item).unwrap();
    app.refresh_queue();
    app.selected_queue_item = app
        .queue_items
        .iter()
        .position(|item| item.id == confirm_id)
        .unwrap();
    app.confirm_selected_queue_item();

    let expected = format!("confirmed queue item {confirm_id}");
    assert_eq!(app.status_message.as_deref(), Some(expected.as_str()));
    let confirmed = store.read_item(confirm_id).unwrap();
    assert_eq!(confirmed.status, QueueItemStatus::Pending);
    assert!(confirmed.confirmed);
}

#[test]
fn explorer_enter_opens_markdown_file_tab_in_preview_mode() {
    let (_temp, root) = temp_root();
    let file = root.join("README.md");
    fs::write(&file, "# Alpha\n\nBeta\n").unwrap();
    let mut app = test_app(root);
    app.explorer.selected = app
        .explorer
        .rows
        .iter()
        .position(|row| row.path == file)
        .unwrap();

    app.handle_explorer_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));

    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::File(tab)) if tab.path == file && tab.view_mode == FileViewMode::Preview
    ));
    let text = render_to_text(&mut app, 100, 20);
    assert!(text.contains("# Alpha"));
    assert!(text.contains("Beta"));
    assert!(!text.contains("1 # Alpha"));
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
fn explorer_allows_symlink_to_file_inside_git_root_and_stores_canonical_target() {
    let (_temp, root) = temp_git_root();
    let nested = root.join("nested");
    fs::create_dir_all(&nested).unwrap();
    let target = root.join("shared.rs");
    fs::write(&target, "fn shared() {}\n").unwrap();
    let link = nested.join("shared-link.rs");
    if !create_file_symlink_if_supported(&target, &link) {
        return;
    }

    let mut app = test_app(nested.clone());
    app.explorer.selected = app
        .explorer
        .rows
        .iter()
        .position(|row| row.path == link)
        .unwrap();

    app.handle_explorer_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));

    let opened = app
        .tabs
        .iter()
        .find_map(|tab| match &tab.kind {
            MainTabKind::File(file) => Some(file),
            _ => None,
        })
        .expect("file tab opened");
    assert_same_path(&opened.path, &target);
    assert_ne!(&opened.path, &link);
    assert!(app.error_message.is_none());
}

#[test]
fn transcript_markdown_file_tab_opens_top_aligned() {
    let (_temp, root) = temp_root();
    let file = root.join("transcript.md");
    let lines = (0..40)
        .map(|index| format!("static transcript line {index}"))
        .collect::<Vec<_>>()
        .join("\n");
    fs::write(&file, lines).unwrap();
    let mut app = test_app(root);

    app.open_file_tab(file.clone());
    let text = render_to_text(&mut app, 100, 20);

    assert_eq!(file_tab_scroll(&app, &file), Some(0));
    assert!(text.contains("static transcript line 0"), "{text}");
    assert!(!text.contains("static transcript line 39"), "{text}");
}

#[test]
fn file_tab_v_toggles_markdown_preview_per_tab_without_persisting_state() {
    let (_temp, root) = temp_root();
    let first = root.join("first.md");
    let second = root.join("second.md");
    fs::write(&first, "# First\n\nbody\n").unwrap();
    fs::write(&second, "# Second\n\nbody\n").unwrap();
    let mut app = test_app(root.clone());

    app.open_file_tab(first.clone());
    app.open_file_tab(second.clone());
    app.handle_file_tab_key(KeyEvent::new(KeyCode::Char('v'), KeyModifiers::NONE));

    assert_eq!(
        file_tab_view_mode(&app, &first),
        Some(FileViewMode::Preview)
    );
    assert_eq!(
        file_tab_view_mode(&app, &second),
        Some(FileViewMode::Source)
    );
    let text = render_to_text(&mut app, 100, 20);
    assert!(text.contains("1 # Second"));

    app.handle_file_tab_key(KeyEvent::new(KeyCode::Char('v'), KeyModifiers::NONE));

    assert_eq!(
        file_tab_view_mode(&app, &second),
        Some(FileViewMode::Preview)
    );
    let text = render_to_text(&mut app, 100, 20);
    assert!(text.contains("# Second"));
    assert!(!text.contains("1 # Second"));
    assert!(!tui_state_path(&root).exists());
}

#[test]
fn markdown_mermaid_preview_renders_diagram_on_open() {
    let (_temp, root) = temp_root();
    let file = root.join("diagram.md");
    fs::write(
        &file,
        "# Diagram\n\n```mermaid\ngraph LR\n  A[Build] --> B[Test]\n```\n",
    )
    .unwrap();
    let mut app = test_app(root);

    app.open_file_tab(file.clone());

    assert_eq!(file_tab_view_mode(&app, &file), Some(FileViewMode::Preview));
    let text = render_to_text(&mut app, 100, 20);
    assert!(text.contains("Build"));
    assert!(text.contains("Test"));
    assert!(text.contains("┌"));
    assert!(text.contains("▸"));
    assert!(!text.contains("graph LR"));
    assert!(!text.contains("A[Build] --> B[Test]"));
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
fn markdown_preview_cache_rebuilds_for_pane_width_and_clamps_scroll() {
    let (_temp, root) = temp_root();
    let file = root.join("wide.md");
    fs::write(
        &file,
        concat!(
            "# Diagram\n\n",
            "```mermaid\n",
            "graph LR\n",
            "A[A very long source label that should wrap under a small pane] --> ",
            "B[Another very long target label for wrapping]\n",
            "```\n",
        ),
    )
    .unwrap();
    let mut app = test_app(root);

    app.open_file_tab(file.clone());
    render_to_text(&mut app, 60, 20);
    let (narrow_width, narrow_lines) = file_tab_markdown_cache_info(&app, &file).unwrap();
    set_file_tab_scroll(&mut app, &file, narrow_lines.saturating_sub(1));

    render_to_text(&mut app, 140, 20);
    let (wide_width, wide_lines) = file_tab_markdown_cache_info(&app, &file).unwrap();

    assert!(wide_width > narrow_width);
    assert!(
        wide_lines < narrow_lines,
        "expected wider Mermaid render to use fewer lines: narrow={narrow_lines}, wide={wide_lines}"
    );
    assert_eq!(
        file_tab_scroll(&app, &file),
        Some(wide_lines.saturating_sub(1))
    );
}

#[test]
fn file_tab_left_right_pan_wide_content() {
    let (_temp, root) = temp_root();
    let file = root.join("wide.txt");
    fs::write(
        &file,
        "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789\n",
    )
    .unwrap();
    let mut app = test_app(root);

    app.open_file_tab(file.clone());
    render_to_text(&mut app, 40, 12);

    assert_eq!(file_tab_horizontal_scroll(&app, &file), Some(0));
    app.handle_file_tab_key(KeyEvent::new(KeyCode::Right, KeyModifiers::NONE));
    assert_eq!(file_tab_horizontal_scroll(&app, &file), Some(8));
    app.handle_file_tab_key(KeyEvent::new(KeyCode::Left, KeyModifiers::NONE));
    assert_eq!(file_tab_horizontal_scroll(&app, &file), Some(0));
}

#[test]
fn file_tab_horizontal_scroll_uses_terminal_display_width() {
    let (_temp, root) = temp_root();
    let file = root.join("wide-unicode.txt");
    fs::write(&file, format!("{}\n", "界".repeat(30))).unwrap();
    let mut app = test_app(root);

    app.open_file_tab(file.clone());
    render_to_text(&mut app, 40, 12);
    for _ in 0..10 {
        app.handle_file_tab_key(KeyEvent::new(KeyCode::Right, KeyModifiers::NONE));
    }

    assert!(
        file_tab_horizontal_scroll(&app, &file).is_some_and(|scroll| scroll > 8),
        "wide Unicode lines should scroll by terminal cell width"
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
fn git_panel_enter_opens_diff_tab_with_titles_and_line_numbers() {
    let (_temp, root) = temp_git_root();
    fs::write(root.join("tracked.txt"), "changed\n").unwrap();
    let mut app = test_app(root);
    app.active_side_panel = SidePanel::Git;
    app.git_selected_line = git_panel_rows(&app.git_status)
        .iter()
        .position(|row| {
            row.entry()
                .is_some_and(|entry| entry.path == "tracked.txt")
        })
        .unwrap();

    let (app_tx, _rx) = mpsc::unbounded_channel();
    app.handle_git_panel_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), &app_tx);

    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::GitDiff(diff))
            if matches!(&diff.target, GitDiffTarget::Worktree(entry) if entry.path == "tracked.txt")
    ));
    let text = render_to_text(&mut app, 120, 24);
    assert!(text.contains("index/HEAD:tracked.txt"));
    assert!(text.contains("worktree:tracked.txt"));
    assert!(text.contains("1 base"));
    assert!(text.contains("1 changed"));
}

#[test]
fn mouse_double_click_on_git_file_opens_diff_tab() {
    let (_temp, root) = temp_git_root();
    fs::write(root.join("tracked.txt"), "changed\n").unwrap();
    let mut app = test_app(root);
    app.active_side_panel = SidePanel::Git;
    render_to_text(&mut app, 100, 20);
    let row = app
        .layout
        .git_row_hits
        .iter()
        .find(|hit| {
            git_panel_rows(&app.git_status)
                .get(hit.index)
                .and_then(|row| row.entry())
                .is_some_and(|entry| entry.path == "tracked.txt")
        })
        .cloned()
        .unwrap();
    let x = app.layout.side_panel.unwrap().x + 2;

    app.handle_mouse_event(mouse(MouseEventKind::Down(MouseButton::Left), x, row.y));
    app.handle_mouse_event(mouse(MouseEventKind::Down(MouseButton::Left), x, row.y));

    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::GitDiff(diff))
            if matches!(&diff.target, GitDiffTarget::Worktree(entry) if entry.path == "tracked.txt")
    ));
}

#[test]
fn git_panel_keyboard_stage_unstage_and_revert_actions() {
    let (_temp, root) = temp_git_root();
    fs::write(root.join("tracked.txt"), "changed\n").unwrap();
    let (mut app, app_tx, _log_tx) = test_app_with_channels(root.clone());
    app.active_side_panel = SidePanel::Git;
    app.focus_pane = FocusPane::Side;

    app.git_selected_line = git_row_index(&app, |row| {
        row.entry().is_some_and(|entry| {
            entry.path == "tracked.txt" && entry.status == GitFileStatus::Unstaged
        })
    });
    app.handle_git_panel_key(
        KeyEvent::new(KeyCode::Char('s'), KeyModifiers::NONE),
        &app_tx,
    );
    assert_eq!(
        crate::git::run_git_at(&root, ["diff", "--cached", "--name-only"])
            .unwrap()
            .trim(),
        "tracked.txt"
    );

    app.git_selected_line = git_row_index(&app, |row| {
        row.entry().is_some_and(|entry| {
            entry.path == "tracked.txt" && entry.status == GitFileStatus::Staged
        })
    });
    app.handle_git_panel_key(
        KeyEvent::new(KeyCode::Char('s'), KeyModifiers::NONE),
        &app_tx,
    );
    assert!(
        crate::git::run_git_at(&root, ["diff", "--cached", "--name-only"])
            .unwrap()
            .trim()
            .is_empty()
    );

    app.git_selected_line = git_row_index(&app, |row| {
        row.entry().is_some_and(|entry| {
            entry.path == "tracked.txt" && entry.status == GitFileStatus::Unstaged
        })
    });
    app.handle_git_panel_key(
        KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE),
        &app_tx,
    );
    assert_eq!(fs::read_to_string(root.join("tracked.txt")).unwrap(), "base\n");
}

#[test]
fn git_panel_delete_untracked_cancel_preserves_selected_file() {
    let (_temp, root) = temp_git_root();
    fs::write(root.join("remove_me.txt"), "temporary\n").unwrap();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    app.active_side_panel = SidePanel::Git;
    app.focus_pane = FocusPane::Side;

    app.git_selected_line = git_row_index(&app, |row| {
        row.entry()
            .is_some_and(|entry| entry.path == "remove_me.txt")
    });
    app.handle_git_panel_key(
        KeyEvent::new(KeyCode::Char('d'), KeyModifiers::NONE),
        &app_tx,
    );
    let (message, action) = app.confirmation.as_ref().expect("confirmation");
    assert!(message.contains("Delete 1 untracked path(s)"));
    assert!(message.contains("- remove_me.txt"));
    assert!(matches!(
        action,
        ConfirmAction::DeleteUntrackedPaths { paths } if paths == &["remove_me.txt".to_owned()]
    ));

    render_to_text(&mut app, 100, 20);
    app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), &app_tx, &log_tx)
        .unwrap();

    assert!(app.confirmation.is_none());
    assert!(root.join("remove_me.txt").exists());
}

#[test]
fn git_panel_delete_untracked_group_confirms_and_removes_all_paths() {
    let (_temp, root) = temp_git_root();
    fs::write(root.join("one.tmp"), "one\n").unwrap();
    fs::create_dir_all(root.join("scratch")).unwrap();
    fs::write(root.join("scratch").join("inside.txt"), "inside\n").unwrap();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    app.active_side_panel = SidePanel::Git;
    app.focus_pane = FocusPane::Side;

    app.git_selected_line = git_row_index(&app, |row| {
        row.is_changed_group_header(GitFileStatus::Untracked)
    });
    app.handle_git_panel_key(
        KeyEvent::new(KeyCode::Char('d'), KeyModifiers::NONE),
        &app_tx,
    );
    let (message, action) = app.confirmation.as_ref().expect("confirmation");
    assert!(message.contains("Delete 2 untracked path(s)"));
    assert!(message.contains("- one.tmp"));
    assert!(message.contains("- scratch/"));
    assert!(matches!(
        action,
        ConfirmAction::DeleteUntrackedPaths { paths }
            if paths.len() == 2
                && paths.contains(&"one.tmp".to_owned())
                && paths.contains(&"scratch/".to_owned())
    ));

    render_to_text(&mut app, 100, 20);
    app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), &app_tx, &log_tx)
        .unwrap();

    assert!(app.confirmation.is_none());
    assert!(!root.join("one.tmp").exists());
    assert!(!root.join("scratch").exists());
    assert_eq!(
        app.status_message.as_deref(),
        Some("deleted 2 untracked path(s)")
    );
}

#[test]
fn git_panel_x_on_untracked_rows_reports_delete_shortcut_without_removing() {
    let (_temp, root) = temp_git_root();
    fs::write(root.join("remove_me.txt"), "temporary\n").unwrap();
    fs::write(root.join("keep_me.txt"), "temporary\n").unwrap();
    let (mut app, app_tx, _log_tx) = test_app_with_channels(root.clone());
    app.active_side_panel = SidePanel::Git;
    app.focus_pane = FocusPane::Side;

    app.git_selected_line = git_row_index(&app, |row| {
        row.entry()
            .is_some_and(|entry| entry.path == "remove_me.txt")
    });
    app.handle_git_panel_key(
        KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE),
        &app_tx,
    );
    assert_eq!(app.error_message.as_deref(), Some("use d to delete untracked paths"));
    assert!(root.join("remove_me.txt").exists());

    app.error_message = None;
    app.git_selected_line = git_row_index(&app, |row| {
        row.is_changed_group_header(GitFileStatus::Untracked)
    });
    app.handle_git_panel_key(
        KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE),
        &app_tx,
    );
    assert_eq!(app.error_message.as_deref(), Some("use d to delete untracked paths"));
    assert!(root.join("remove_me.txt").exists());
    assert!(root.join("keep_me.txt").exists());
}

#[test]
fn git_panel_x_on_staged_file_unstages_without_touching_worktree_file() {
    let (_temp, root) = temp_git_root();
    fs::write(root.join("tracked.txt"), "staged change\n").unwrap();
    crate::git::run_git_status_at(&root, ["add", "tracked.txt"]).unwrap();
    let (mut app, app_tx, _log_tx) = test_app_with_channels(root.clone());
    app.active_side_panel = SidePanel::Git;
    app.focus_pane = FocusPane::Side;

    app.git_selected_line = git_row_index(&app, |row| {
        row.entry().is_some_and(|entry| {
            entry.path == "tracked.txt" && entry.status == GitFileStatus::Staged
        })
    });
    app.handle_git_panel_key(
        KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE),
        &app_tx,
    );

    assert!(cached_git_paths(&root).is_empty());
    assert_eq!(
        fs::read_to_string(root.join("tracked.txt")).unwrap(),
        "staged change\n"
    );
}

#[test]
fn git_panel_actions_use_decoded_spaced_paths() {
    let (_temp, root) = temp_git_root();
    let spaced_path = "file with space.txt";
    fs::write(root.join(spaced_path), "base space\n").unwrap();
    crate::git::run_git_status_at(&root, ["add", spaced_path]).unwrap();
    commit_all(&root, "add spaced path");
    fs::write(root.join(spaced_path), "changed space\n").unwrap();
    let (mut app, app_tx, _log_tx) = test_app_with_channels(root.clone());
    app.active_side_panel = SidePanel::Git;
    app.focus_pane = FocusPane::Side;

    app.git_selected_line = git_row_index(&app, |row| {
        row.entry()
            .is_some_and(|entry| entry.path == spaced_path && entry.old_path.is_none())
    });
    app.handle_git_panel_key(
        KeyEvent::new(KeyCode::Char('s'), KeyModifiers::NONE),
        &app_tx,
    );
    assert_eq!(cached_git_paths(&root), [spaced_path.to_owned()]);

    app.git_selected_line = git_row_index(&app, |row| {
        row.entry()
            .is_some_and(|entry| entry.path == spaced_path && entry.status == GitFileStatus::Staged)
    });
    app.handle_git_panel_key(
        KeyEvent::new(KeyCode::Char('s'), KeyModifiers::NONE),
        &app_tx,
    );
    assert!(cached_git_paths(&root).is_empty());

    app.git_selected_line = git_row_index(&app, |row| {
        row.entry().is_some_and(|entry| {
            entry.path == spaced_path && entry.status == GitFileStatus::Unstaged
        })
    });
    app.handle_git_panel_key(
        KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE),
        &app_tx,
    );
    assert_eq!(
        fs::read_to_string(root.join(spaced_path)).unwrap(),
        "base space\n"
    );
}

#[cfg(unix)]
#[test]
fn git_panel_actions_use_decoded_control_character_paths_on_unix() {
    let (_temp, root) = temp_git_root();
    let tab_path = "tab\tpath.txt";
    let newline_path = "line\npath.txt";
    fs::write(root.join(tab_path), "base tab\n").unwrap();
    fs::write(root.join(newline_path), "base newline\n").unwrap();
    crate::git::run_git_status_at(&root, ["add", tab_path, newline_path]).unwrap();
    commit_all(&root, "add control character paths");
    fs::write(root.join(tab_path), "changed tab\n").unwrap();
    fs::write(root.join(newline_path), "changed newline\n").unwrap();
    let (mut app, app_tx, _log_tx) = test_app_with_channels(root.clone());
    app.active_side_panel = SidePanel::Git;
    app.focus_pane = FocusPane::Side;

    app.git_selected_line = git_row_index(&app, |row| {
        row.entry()
            .is_some_and(|entry| entry.path == tab_path)
    });
    app.handle_git_panel_key(
        KeyEvent::new(KeyCode::Char('s'), KeyModifiers::NONE),
        &app_tx,
    );
    assert!(cached_git_paths(&root).contains(&tab_path.to_owned()));

    app.git_selected_line = git_row_index(&app, |row| {
        row.entry()
            .is_some_and(|entry| entry.path == newline_path)
    });
    app.activate_selected_git_row();
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::GitDiff(diff))
            if matches!(
                &diff.target,
                GitDiffTarget::Worktree(entry) if entry.path == newline_path
            )
    ));
    let text = render_to_text(&mut app, 120, 24);
    assert!(text.contains("line\\npath.txt"), "{text}");
}

#[test]
fn git_panel_renamed_paths_keep_old_and_new_pathspecs_for_actions_and_queue() {
    let (_temp, root) = temp_git_root();
    let old_path = "old name with space.txt";
    let new_path = "new name with space.txt";
    fs::write(root.join(old_path), "rename space\n").unwrap();
    crate::git::run_git_status_at(&root, ["add", old_path]).unwrap();
    commit_all(&root, "add spaced rename source");
    crate::git::run_git_status_at(&root, ["mv", old_path, new_path]).unwrap();
    let (mut app, app_tx, _log_tx) = test_app_with_channels(root.clone());
    app.active_side_panel = SidePanel::Git;
    app.focus_pane = FocusPane::Side;

    app.git_selected_line = git_row_index(&app, |row| {
        row.entry().is_some_and(|entry| {
            entry.status == GitFileStatus::Renamed
                && entry.path == new_path
                && entry.old_path.as_deref() == Some(old_path)
        })
    });
    app.activate_selected_git_row();
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::GitDiff(diff))
            if matches!(
                &diff.target,
                GitDiffTarget::Worktree(entry)
                    if entry.path == new_path && entry.old_path.as_deref() == Some(old_path)
            )
    ));

    app.focus_pane = FocusPane::Side;
    app.enqueue_selected_git_row_commit(&app_tx);
    assert!(app.queue_items.iter().any(|item| {
        matches!(
            &item.kind,
            QueueItemKind::SelectedPathsCommit { paths }
                if paths == &vec![new_path.to_owned(), old_path.to_owned()]
                    || paths == &vec![old_path.to_owned(), new_path.to_owned()]
        )
    }));

    app.git_selected_line = git_row_index(&app, |row| {
        row.is_changed_group_header(GitFileStatus::Staged)
    });
    app.handle_git_panel_key(
        KeyEvent::new(KeyCode::Char('s'), KeyModifiers::NONE),
        &app_tx,
    );
    assert!(cached_git_paths(&root).is_empty());
}

#[test]
fn git_panel_group_stage_action_stages_every_path_in_group() {
    let (_temp, root) = temp_git_root();
    fs::write(root.join("tracked.txt"), "changed\n").unwrap();
    fs::write(root.join("empty_index.txt"), "changed too\n").unwrap();
    let (mut app, app_tx, _log_tx) = test_app_with_channels(root.clone());
    app.active_side_panel = SidePanel::Git;
    app.focus_pane = FocusPane::Side;
    app.git_selected_line = git_row_index(&app, |row| {
        row.is_changed_group_header(GitFileStatus::Unstaged)
    });

    app.handle_git_panel_key(
        KeyEvent::new(KeyCode::Char('s'), KeyModifiers::NONE),
        &app_tx,
    );

    let staged = crate::git::run_git_at(&root, ["diff", "--cached", "--name-only"]).unwrap();
    assert!(staged.lines().any(|line| line == "tracked.txt"));
    assert!(staged.lines().any(|line| line == "empty_index.txt"));
}

#[test]
fn git_panel_mouse_action_hit_stages_file_without_opening_diff() {
    let (_temp, root) = temp_git_root();
    fs::write(root.join("tracked.txt"), "changed\n").unwrap();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    app.active_side_panel = SidePanel::Git;
    app.icon_mode = IconMode::Ascii;
    render_to_text(&mut app, 100, 20);
    let row_index = git_row_index(&app, |row| {
        row.entry()
            .is_some_and(|entry| entry.path == "tracked.txt")
    });
    let hit = app
        .layout
        .git_action_hits
        .iter()
        .find(|hit| hit.row_index == row_index && hit.action == GitPanelAction::StageToggle)
        .copied()
        .unwrap();

    app.handle_mouse_event_with_channels(
        mouse(MouseEventKind::Down(MouseButton::Left), hit.x_start, hit.y),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(
        crate::git::run_git_at(&root, ["diff", "--cached", "--name-only"])
            .unwrap()
            .trim(),
        "tracked.txt"
    );
    assert!(
        app.tabs
            .iter()
            .all(|tab| !matches!(tab.kind, MainTabKind::GitDiff(_)))
    );
}

#[tokio::test]
async fn git_panel_mouse_generate_commit_clears_stale_error_and_applies_prefill() {
    let (_temp, root) = temp_git_root();
    fs::write(root.join("tracked.txt"), "staged message\n").unwrap();
    crate::git::run_git_status_at(&root, ["add", "tracked.txt"]).unwrap();
    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "tui_commit_message".to_owned(),
        vec![FakeAction::json(serde_json::json!({
            "subject": "Summarize staged",
            "body": null
        }))],
    )]));
    let mut adapters = HarnessAdapterMap::new();
    adapters.insert(HarnessKind::Codex, fake.clone());
    let mut app = test_app(root);
    app.generated_commit_message_adapters = Some(adapters);
    app.active_side_panel = SidePanel::Git;
    app.icon_mode = IconMode::Unicode;
    app.error_message = Some("stale failure".to_owned());
    let (app_tx, mut app_rx) = mpsc::unbounded_channel();
    let (log_tx, _) = mpsc::unbounded_channel();
    render_to_text(&mut app, 100, 20);
    let hit = git_branch_action_hit(&app, GitPanelAction::GenerateCommit);

    app.handle_mouse_event_with_channels(
        mouse(MouseEventKind::Down(MouseButton::Left), hit.x_start, hit.y),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert!(app.error_message.is_none());
    assert_eq!(
        app.status_message.as_deref(),
        Some("generating commit message")
    );
    assert!(app.generated_commit_message_pending);

    let message = tokio::time::timeout(Duration::from_secs(2), app_rx.recv())
        .await
        .unwrap()
        .unwrap();
    app.handle_tui_message(message);

    assert!(!app.generated_commit_message_pending);
    assert_eq!(
        app.status_message.as_deref(),
        Some("generated commit message for staged changes")
    );
    assert_eq!(app.focus_pane, FocusPane::Composer);
    assert_eq!(app.composer.focus, ComposerFocus::Prompt);
    assert_eq!(app.composer.prompt, "/git commit -m 'Summarize staged'");
    let requests = fake.requests();
    assert_eq!(requests.len(), 1);
    assert!(requests[0].timeout.is_zero());
}

#[tokio::test]
async fn git_panel_mouse_generate_commit_ignores_duplicate_click_while_pending() {
    let (_temp, root) = temp_git_root();
    fs::write(root.join("tracked.txt"), "staged message\n").unwrap();
    crate::git::run_git_status_at(&root, ["add", "tracked.txt"]).unwrap();
    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "tui_commit_message".to_owned(),
        vec![FakeAction::json(serde_json::json!({
            "subject": "Summarize once",
            "body": null
        }))],
    )]));
    let mut adapters = HarnessAdapterMap::new();
    adapters.insert(HarnessKind::Codex, fake.clone());
    let mut app = test_app(root);
    app.generated_commit_message_adapters = Some(adapters);
    app.active_side_panel = SidePanel::Git;
    app.icon_mode = IconMode::Unicode;
    let (app_tx, mut app_rx) = mpsc::unbounded_channel();
    let (log_tx, _) = mpsc::unbounded_channel();
    render_to_text(&mut app, 100, 20);
    let hit = git_branch_action_hit(&app, GitPanelAction::GenerateCommit);

    for _ in 0..2 {
        app.handle_mouse_event_with_channels(
            mouse(MouseEventKind::Down(MouseButton::Left), hit.x_start, hit.y),
            &app_tx,
            &log_tx,
        )
        .unwrap();
    }

    assert!(app.generated_commit_message_pending);
    assert_eq!(
        app.status_message.as_deref(),
        Some("commit message generation already in progress")
    );

    let message = tokio::time::timeout(Duration::from_secs(2), app_rx.recv())
        .await
        .unwrap()
        .unwrap();
    app.handle_tui_message(message);

    assert!(!app.generated_commit_message_pending);
    assert_eq!(app.composer.prompt, "/git commit -m 'Summarize once'");
    assert_eq!(fake.requests().len(), 1);
    assert!(
        tokio::time::timeout(Duration::from_millis(100), app_rx.recv())
            .await
            .is_err()
    );
}

#[test]
fn git_panel_long_rows_truncate_before_right_pinned_actions() {
    let (_temp, root) = temp_git_root();
    let long_name = "this-is-a-very-long-path-that-must-truncate-before-actions.txt";
    fs::write(root.join(long_name), "changed\n").unwrap();
    let mut app = test_app(root);
    app.active_side_panel = SidePanel::Git;
    app.icon_mode = IconMode::Ascii;
    app.side_panel_width = 30;

    let buffer = render_to_buffer(&mut app, 80, 20);
    let row_index = git_row_index(&app, |row| {
        row.entry()
            .is_some_and(|entry| entry.path == long_name)
    });
    let row_hit = app
        .layout
        .git_row_hits
        .iter()
        .find(|hit| hit.index == row_index)
        .cloned()
        .unwrap();
    let panel = app.layout.side_panel.unwrap();
    let content_x = panel.x.saturating_add(1);
    let content_width = panel.width.saturating_sub(2);
    let row_text = buffer_row_text(&buffer, row_hit.y, content_x, content_width);
    let stage_hit = app
        .layout
        .git_action_hits
        .iter()
        .find(|hit| hit.row_index == row_index && hit.action == GitPanelAction::StageToggle)
        .copied()
        .unwrap();
    let delete_hit = app
        .layout
        .git_action_hits
        .iter()
        .find(|hit| hit.row_index == row_index && hit.action == GitPanelAction::DeleteUntracked)
        .copied()
        .unwrap();

    assert!(row_text.contains('…'));
    let gutter_x = content_x + content_width - 1;
    assert!(row_text.ends_with("s d "));
    assert_eq!(delete_hit.x_end, gutter_x - 1);
    assert_eq!(buffer[(stage_hit.x_start, stage_hit.y)].symbol(), "s");
    assert_eq!(buffer[(delete_hit.x_start, delete_hit.y)].symbol(), "d");
    assert_eq!(buffer[(gutter_x, row_hit.y)].symbol(), " ");
    assert!(
        app.layout
            .git_action_hits
            .iter()
            .filter(|hit| hit.row_index == row_index)
            .all(|hit| hit.x_end < gutter_x)
    );
    assert!((content_x..stage_hit.x_start).any(|x| buffer[(x, row_hit.y)].symbol() == "…"));
}

#[test]
fn git_panel_keyboard_amend_no_edit_queues_staged_command() {
    let (_temp, root) = temp_git_root();
    fs::write(root.join("tracked.txt"), "staged amend\n").unwrap();
    crate::git::run_git_status_at(&root, ["add", "tracked.txt"]).unwrap();
    let (mut app, app_tx, _log_tx) = test_app_with_channels(root);
    app.active_side_panel = SidePanel::Git;
    app.focus_pane = FocusPane::Side;
    app.git_selected_line = git_row_index(&app, |row| {
        row.entry()
            .is_some_and(|entry| entry.path == "tracked.txt")
    });

    app.handle_git_panel_key(
        KeyEvent::new(KeyCode::Char('e'), KeyModifiers::NONE),
        &app_tx,
    );

    assert!(app.queue_items.iter().any(|item| {
        matches!(
            &item.kind,
            QueueItemKind::GitCommand {
                args,
                queue_commit: false,
                stage_all: false,
            } if args == &["commit", "--amend", "--no-edit"]
        )
    }));
    assert!(app.composer.prompt.is_empty());
}

#[test]
fn git_panel_keyboard_amend_no_edit_requires_staged_changes() {
    let (_temp, root) = temp_git_root();
    fs::write(root.join("tracked.txt"), "unstaged amend\n").unwrap();
    let (mut app, app_tx, _log_tx) = test_app_with_channels(root);
    app.active_side_panel = SidePanel::Git;
    app.focus_pane = FocusPane::Side;

    app.handle_git_panel_key(
        KeyEvent::new(KeyCode::Char('e'), KeyModifiers::NONE),
        &app_tx,
    );

    assert_eq!(
        app.error_message.as_deref(),
        Some("stage changes before amending the previous commit")
    );
    assert!(app.queue_items.iter().all(|item| {
        !matches!(
            &item.kind,
            QueueItemKind::GitCommand { args, .. }
                if args == &["commit", "--amend", "--no-edit"]
        )
    }));
}

#[test]
fn git_panel_mouse_amend_action_queues_staged_command() {
    let (_temp, root) = temp_git_root();
    fs::write(root.join("tracked.txt"), "staged amend\n").unwrap();
    crate::git::run_git_status_at(&root, ["add", "tracked.txt"]).unwrap();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.active_side_panel = SidePanel::Git;
    app.icon_mode = IconMode::Ascii;
    render_to_text(&mut app, 100, 20);
    let branch_index = git_row_index(&app, |row| row.is_branch_toolbar());
    let hit = app
        .layout
        .git_action_hits
        .iter()
        .find(|hit| hit.row_index == branch_index && hit.action == GitPanelAction::AmendNoEdit)
        .copied()
        .unwrap();

    app.handle_mouse_event_with_channels(
        mouse(MouseEventKind::Down(MouseButton::Left), hit.x_start, hit.y),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert!(app.queue_items.iter().any(|item| {
        matches!(
            &item.kind,
            QueueItemKind::GitCommand {
                args,
                queue_commit: false,
                stage_all: false,
            } if args == &["commit", "--amend", "--no-edit"]
        )
    }));
}

#[test]
fn git_panel_stash_apply_with_index_and_drop_actions() {
    let (_temp, root) = temp_git_root();
    fs::write(root.join("tracked.txt"), "staged stash\n").unwrap();
    crate::git::run_git_status_at(&root, ["add", "tracked.txt"]).unwrap();
    let (mut app, app_tx, _log_tx) = test_app_with_channels(root.clone());
    app.active_side_panel = SidePanel::Git;
    app.focus_pane = FocusPane::Side;
    app.git_selected_line = git_row_index(&app, |row| {
        row.entry().is_some_and(|entry| {
            entry.path == "tracked.txt" && entry.status == GitFileStatus::Staged
        })
    });

    app.handle_git_panel_key(
        KeyEvent::new(KeyCode::Char('z'), KeyModifiers::NONE),
        &app_tx,
    );
    assert_eq!(
        app.error_message.as_deref(),
        Some("select a changed group to stash")
    );
    assert!(
        crate::git::run_git_at(&root, ["stash", "list"])
            .unwrap()
            .trim()
            .is_empty()
    );

    app.git_selected_line = git_row_index(&app, |row| {
        row.is_changed_group_header(GitFileStatus::Staged)
    });
    app.handle_git_panel_key(
        KeyEvent::new(KeyCode::Char('z'), KeyModifiers::NONE),
        &app_tx,
    );
    assert!(
        crate::git::run_git_at(&root, ["diff", "--cached", "--name-only"])
            .unwrap()
            .trim()
            .is_empty()
    );
    assert!(git_panel_rows(&app.git_status).iter().any(|row| {
        matches!(&row.kind, GitPanelRowKind::Stash(stash) if stash.reference == "stash@{0}")
    }));

    app.git_selected_line =
        git_row_index(&app, |row| matches!(row.kind, GitPanelRowKind::Stash(_)));
    app.handle_git_panel_key(
        KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE),
        &app_tx,
    );
    assert_eq!(
        crate::git::run_git_at(&root, ["diff", "--cached", "--name-only"])
            .unwrap()
            .trim(),
        "tracked.txt"
    );

    app.git_selected_line =
        git_row_index(&app, |row| matches!(row.kind, GitPanelRowKind::Stash(_)));
    app.handle_git_panel_key(
        KeyEvent::new(KeyCode::Char('-'), KeyModifiers::NONE),
        &app_tx,
    );
    assert!(
        crate::git::run_git_at(&root, ["stash", "list"])
            .unwrap()
            .trim()
            .is_empty()
    );
}

#[test]
fn git_panel_shows_stashes_when_worktree_is_clean() {
    let (_temp, root) = temp_git_root();
    fs::write(root.join("tracked.txt"), "stash only\n").unwrap();
    crate::git::run_git_status_at(&root, ["stash", "push", "-m", "saved", "--", "tracked.txt"])
        .unwrap();
    let mut app = test_app(root);
    app.active_side_panel = SidePanel::Git;

    let text = render_to_text(&mut app, 100, 20);

    assert!(app.git_status.groups.changed_count() == 0);
    assert!(text.contains("Stashes"));
    assert!(text.contains("stash@{0}"));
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
fn unicode_icon_mode_is_default() {
    let config = parse_tui_config("{}").unwrap();

    assert_eq!(default_icon_mode(), IconMode::Unicode);
    assert_eq!(IconMode::default(), default_icon_mode());
    assert_eq!(config.icon_mode, default_icon_mode());
}

#[test]
fn activity_icons_follow_item_metadata() {
    for (item, ascii, unicode, nerd) in [
        (ActivityRailItem::Explorer, "E", "📁", ""),
        (ActivityRailItem::Git, "G", "⌁", ""),
        (ActivityRailItem::Backlog, "B", "▣", ""),
        (ActivityRailItem::ArchivedTasks, "A", "▤", ""),
        (ActivityRailItem::Charts, "C", "▁▃▆", ""),
        (ActivityRailItem::Settings, "S", "⚙︎", ""),
    ] {
        assert_eq!(activity_icon(item, IconMode::Ascii), ascii);
        assert_eq!(activity_icon(item, IconMode::Unicode), unicode);
        assert_eq!(activity_icon(item, IconMode::Nerd), nerd);
    }
}

#[test]
fn activity_items_expose_navigation_targets() {
    assert_eq!(
        ActivityRailItem::Explorer.side_panel(),
        Some(SidePanel::Explorer)
    );
    assert_eq!(ActivityRailItem::Git.side_panel(), Some(SidePanel::Git));
    assert_eq!(
        ActivityRailItem::Backlog.side_panel(),
        Some(SidePanel::Backlog)
    );
    assert_eq!(ActivityRailItem::ArchivedTasks.side_panel(), None);
    assert_eq!(ActivityRailItem::Charts.side_panel(), None);
    assert_eq!(ActivityRailItem::Settings.side_panel(), None);
    assert_eq!(
        ActivityRailItem::ArchivedTasks.main_view(),
        Some(MainView::ArchivedTasks)
    );
    assert_eq!(ActivityRailItem::Charts.main_view(), Some(MainView::Charts));
    assert_eq!(
        ActivityRailItem::Settings.main_view(),
        Some(MainView::Settings)
    );
    assert_eq!(ActivityRailItem::Explorer.main_view(), None);
    assert_eq!(ActivityRailItem::Backlog.main_view(), None);
}

#[test]
fn activity_rail_slots_preserve_compact_placement() {
    assert_eq!(activity_rail_slots(0), []);
    assert_eq!(activity_rail_slots(1), [(0, ActivityRailItem::Explorer)]);
    assert_eq!(
        activity_rail_slots(2),
        [(0, ActivityRailItem::Explorer), (1, ActivityRailItem::Git)]
    );
    assert_eq!(
        activity_rail_slots(3),
        [
            (0, ActivityRailItem::Explorer),
            (1, ActivityRailItem::Git),
            (2, ActivityRailItem::Backlog),
        ]
    );
    assert_eq!(
        activity_rail_slots(4),
        [
            (0, ActivityRailItem::Explorer),
            (1, ActivityRailItem::Git),
            (2, ActivityRailItem::Backlog),
            (3, ActivityRailItem::ArchivedTasks),
        ]
    );
    assert_eq!(
        activity_rail_slots(6),
        [
            (0, ActivityRailItem::Explorer),
            (1, ActivityRailItem::Git),
            (2, ActivityRailItem::Backlog),
            (3, ActivityRailItem::ArchivedTasks),
            (4, ActivityRailItem::Charts),
        ]
    );
    assert_eq!(
        activity_rail_slots(7),
        [
            (0, ActivityRailItem::Explorer),
            (1, ActivityRailItem::Git),
            (2, ActivityRailItem::Backlog),
            (3, ActivityRailItem::ArchivedTasks),
            (4, ActivityRailItem::Charts),
            (5, ActivityRailItem::Settings),
        ]
    );
}

#[test]
fn activity_rail_settings_click_opens_settings_tab() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    app.reveal_side_panel(SidePanel::Git);
    render_to_text(&mut app, 100, 20);
    let hit = app
        .layout
        .activity_rail_hits
        .iter()
        .find(|hit| hit.item == ActivityRailItem::Settings)
        .unwrap()
        .clone();

    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        app.layout.activity_rail.unwrap().x,
        hit.y,
    ));

    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Core(MainView::Settings))
    ));
    assert_eq!(app.focus_pane, FocusPane::Main);
    assert!(app.side_panel_visible);
    assert_eq!(app.active_side_panel, SidePanel::Git);

    let buffer = render_to_buffer(&mut app, 100, 20);
    let rail = app.layout.activity_rail.unwrap();
    let icon_bg = |app: &TuiApp, item| {
        let y = app
            .layout
            .activity_rail_hits
            .iter()
            .find(|hit| hit.item == item)
            .unwrap()
            .y;
        buffer[(rail.x.saturating_add(1), y)].bg
    };
    assert_eq!(
        icon_bg(&app, ActivityRailItem::Settings),
        app.palette.selection_bg
    );
    assert_ne!(
        icon_bg(&app, ActivityRailItem::Explorer),
        app.palette.selection_bg
    );
    assert_ne!(
        icon_bg(&app, ActivityRailItem::Git),
        app.palette.selection_bg
    );
}

#[test]
fn activity_rail_archived_tasks_click_opens_archived_tasks_tab() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    app.reveal_side_panel(SidePanel::Git);
    render_to_text(&mut app, 100, 20);
    let hit = app
        .layout
        .activity_rail_hits
        .iter()
        .find(|hit| hit.item == ActivityRailItem::ArchivedTasks)
        .unwrap()
        .clone();

    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        app.layout.activity_rail.unwrap().x,
        hit.y,
    ));

    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Core(MainView::ArchivedTasks))
    ));
    assert_eq!(app.focus_pane, FocusPane::Main);
    assert!(app.side_panel_visible);
    assert_eq!(app.active_side_panel, SidePanel::Git);

    let buffer = render_to_buffer(&mut app, 100, 20);
    assert!(activity_rail_item_has_selection_bg(
        &app,
        &buffer,
        ActivityRailItem::ArchivedTasks
    ));
    assert!(!activity_rail_item_has_selection_bg(
        &app,
        &buffer,
        ActivityRailItem::Settings
    ));
}

#[test]
fn activity_rail_charts_click_opens_charts_tab() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    app.reveal_side_panel(SidePanel::Git);
    render_to_text(&mut app, 100, 20);
    let hit = app
        .layout
        .activity_rail_hits
        .iter()
        .find(|hit| hit.item == ActivityRailItem::Charts)
        .unwrap()
        .clone();

    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        app.layout.activity_rail.unwrap().x,
        hit.y,
    ));

    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Core(MainView::Charts))
    ));
    assert_eq!(app.focus_pane, FocusPane::Main);
    assert!(app.side_panel_visible);
    assert_eq!(app.active_side_panel, SidePanel::Git);

    let buffer = render_to_buffer(&mut app, 100, 20);
    assert!(activity_rail_item_has_selection_bg(
        &app,
        &buffer,
        ActivityRailItem::Charts
    ));
    assert!(!activity_rail_item_has_selection_bg(
        &app,
        &buffer,
        ActivityRailItem::Settings
    ));
}

#[test]
fn activity_rail_same_visible_side_panel_click_toggles_visibility() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    app.reveal_side_panel(SidePanel::Explorer);
    app.side_panel_auto_hidden = true;

    click_activity_rail_item(&mut app, ActivityRailItem::Explorer);

    assert!(!app.side_panel_visible);
    assert!(!app.side_panel_auto_hidden);
    assert_eq!(app.active_side_panel, SidePanel::Explorer);
    assert_eq!(app.focus_pane, FocusPane::Main);

    click_activity_rail_item(&mut app, ActivityRailItem::Explorer);

    assert!(app.side_panel_visible);
    assert!(!app.side_panel_auto_hidden);
    assert_eq!(app.active_side_panel, SidePanel::Explorer);
    assert_eq!(app.focus_pane, FocusPane::Side);
}

#[test]
fn activity_rail_different_visible_side_panel_click_switches_panels() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    app.reveal_side_panel(SidePanel::Explorer);

    click_activity_rail_item(&mut app, ActivityRailItem::Git);

    assert!(app.side_panel_visible);
    assert!(!app.side_panel_auto_hidden);
    assert_eq!(app.active_side_panel, SidePanel::Git);
    assert_eq!(app.focus_pane, FocusPane::Side);
}

#[test]
fn activity_rail_same_panel_click_hides_with_main_focus_highlight() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    app.open_core_tab(MainView::Settings);
    app.reveal_side_panel(SidePanel::Git);
    app.focus_pane = FocusPane::Main;

    let buffer = render_to_buffer(&mut app, 100, 20);
    assert!(activity_rail_item_has_selection_bg(
        &app,
        &buffer,
        ActivityRailItem::Settings
    ));
    assert!(!activity_rail_item_has_selection_bg(
        &app,
        &buffer,
        ActivityRailItem::Git
    ));

    click_activity_rail_item(&mut app, ActivityRailItem::Git);

    assert!(!app.side_panel_visible);
    assert_eq!(app.active_side_panel, SidePanel::Git);
    assert_eq!(app.focus_pane, FocusPane::Main);
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Core(MainView::Settings))
    ));
}

#[test]
fn activity_rail_side_panel_clicks_from_settings_keep_main_tab() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    app.open_core_tab(MainView::Settings);

    for (item, panel) in [
        (ActivityRailItem::Explorer, SidePanel::Explorer),
        (ActivityRailItem::Git, SidePanel::Git),
        (ActivityRailItem::Backlog, SidePanel::Backlog),
    ] {
        app.side_panel_visible = false;
        app.focus_pane = FocusPane::Main;
        render_to_text(&mut app, 100, 20);
        let hit = app
            .layout
            .activity_rail_hits
            .iter()
            .find(|hit| hit.item == item)
            .unwrap()
            .clone();

        app.handle_mouse_event(mouse(
            MouseEventKind::Down(MouseButton::Left),
            app.layout.activity_rail.unwrap().x,
            hit.y,
        ));

        assert!(app.side_panel_visible);
        assert_eq!(app.active_side_panel, panel);
        assert_eq!(app.focus_pane, FocusPane::Side);
        assert!(matches!(
            active_tab_kind(&app),
            Some(MainTabKind::Core(MainView::Settings))
        ));

        let buffer = render_to_buffer(&mut app, 100, 20);
        assert!(activity_rail_item_has_selection_bg(&app, &buffer, item));
        assert!(!activity_rail_item_has_selection_bg(
            &app,
            &buffer,
            ActivityRailItem::Settings
        ));
    }
}

#[test]
fn activity_rail_settings_highlight_returns_with_main_focus() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    app.open_core_tab(MainView::Settings);
    render_to_text(&mut app, 100, 20);
    let git_hit = app
        .layout
        .activity_rail_hits
        .iter()
        .find(|hit| hit.item == ActivityRailItem::Git)
        .unwrap()
        .clone();

    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        app.layout.activity_rail.unwrap().x,
        git_hit.y,
    ));
    assert_eq!(app.focus_pane, FocusPane::Side);
    let buffer = render_to_buffer(&mut app, 100, 20);
    assert!(activity_rail_item_has_selection_bg(
        &app,
        &buffer,
        ActivityRailItem::Git
    ));

    app.handle_key(
        KeyEvent::new(KeyCode::F(6), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(app.focus_pane, FocusPane::Main);
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Core(MainView::Settings))
    ));
    let buffer = render_to_buffer(&mut app, 100, 20);
    assert!(activity_rail_item_has_selection_bg(
        &app,
        &buffer,
        ActivityRailItem::Settings
    ));
    assert!(!activity_rail_item_has_selection_bg(
        &app,
        &buffer,
        ActivityRailItem::Git
    ));
}

#[test]
fn activity_rail_icons_use_item_specific_alignment() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();

    assert_eq!(
        activity_icon(ActivityRailItem::Settings, IconMode::Unicode),
        "⚙︎"
    );

    for (mode, expected) in [
        (
            IconMode::Ascii,
            [
                (ActivityRailItem::Explorer, "E", 1),
                (ActivityRailItem::Git, "G", 1),
                (ActivityRailItem::Backlog, "B", 1),
                (ActivityRailItem::ArchivedTasks, "A", 1),
                (ActivityRailItem::Charts, "C", 1),
                (ActivityRailItem::Settings, "S", 0),
            ],
        ),
        (
            IconMode::Unicode,
            [
                (ActivityRailItem::Explorer, "📁", 1),
                (ActivityRailItem::Git, "⌁", 1),
                (ActivityRailItem::Backlog, "▣", 1),
                (ActivityRailItem::ArchivedTasks, "▤", 1),
                (ActivityRailItem::Charts, "▁▃▆", 0),
                (ActivityRailItem::Settings, "⚙︎", 0),
            ],
        ),
        (
            IconMode::Nerd,
            [
                (ActivityRailItem::Explorer, "", 1),
                (ActivityRailItem::Git, "", 1),
                (ActivityRailItem::Backlog, "", 1),
                (ActivityRailItem::ArchivedTasks, "", 1),
                (ActivityRailItem::Charts, "", 1),
                (ActivityRailItem::Settings, "", 0),
            ],
        ),
    ] {
        app.icon_mode = mode;
        let buffer = render_to_buffer(&mut app, 100, 20);
        let rail = app.layout.activity_rail.unwrap();
        for (item, icon, column_offset) in expected {
            let column_offset = column_offset as u16;
            let y = app
                .layout
                .activity_rail_hits
                .iter()
                .find(|hit| hit.item == item)
                .unwrap()
                .y;
            let icon_width = UnicodeWidthStr::width(icon) as u16;
            let expected_offset = if item == ActivityRailItem::Explorer && icon_width > 1 {
                column_offset.saturating_sub(icon_width.saturating_sub(1))
            } else {
                column_offset
            };
            let icon_x = rail.x.saturating_add(expected_offset);
            let start_symbol = buffer[(icon_x, y)].symbol();
            if start_symbol == icon {
                continue;
            }
            assert_eq!(buffer_row_text(&buffer, y, icon_x, icon_width), icon);
        }
    }
}

#[test]
fn ascii_icon_mode_uses_ascii_fallbacks() {
    let (_temp, root) = temp_root();
    write_tui_config(&root, r#"{"icons":"ascii"}"#);
    fs::write(root.join("README.md"), "hello\n").unwrap();
    let mut app = test_app(root);

    let text = render_to_text(&mut app, 100, 20);

    assert!(text.contains(" E "));
    assert!(text.contains("[F] README.md"));
}

#[test]
fn nerd_icon_mode_remains_configurable() {
    let config = parse_tui_config(r#"{"icons":"nerd"}"#).unwrap();

    assert_eq!(config.icon_mode, IconMode::Nerd);
}

#[test]
fn explorer_directory_inherits_descendant_git_status() {
    let (_temp, root) = temp_root();
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(root.join("src").join("main.rs"), "fn main() {}\n").unwrap();
    let mut expanded = std::collections::BTreeSet::new();
    expanded.insert(root.clone());
    let rows = build_explorer_rows(&root, &expanded).unwrap();
    let src = rows.iter().find(|row| row.name == "src").unwrap();
    let status = parse_git_status_porcelain_z(b"## main\0 M src/main.rs\0");

    assert_eq!(
        explorer_row_status(&root, src, &status),
        Some(GitFileStatus::Unstaged)
    );
}

#[test]
fn mouse_double_click_on_explorer_file_opens_file_tab() {
    let (_temp, root) = temp_root();
    let file = root.join("README.md");
    fs::write(&file, "hello\n").unwrap();
    let mut app = test_app(root);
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
    app.handle_mouse_event(mouse(MouseEventKind::Down(MouseButton::Left), x, row.y));

    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::File(tab)) if tab.path == file
    ));
}
