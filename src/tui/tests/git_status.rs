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
fn git_panel_mixed_kinds_counts_themes_widths_and_disk_free_repaint() {
    let (_temp, root) = temp_git_root();
    let mut app = test_app(root);
    app.reveal_side_panel(SidePanel::Git);
    app.publish_git_status(parse_git_status_porcelain_z("## main\0RM a/src/panel.rs\0old.rs\0 D b/src/panel.rs\0A  added\0C  copy\0original\0 T 类型.txt\0UU conflict\0?? new\0".as_bytes()));
    assert_eq!(
        app.footer_field(FooterField::GitStatus).unwrap().0,
        "7 changes"
    );
    assert_eq!(
        app.git_rows()[app.git_selected_line].status(),
        Some(GitFileStatus::Conflict)
    );
    let _guard = crate::tui::guarded_fs::forbid_io();
    for theme in THEME_INFOS {
        app.palette = (theme.palette)();
        for mode in [IconMode::Ascii, IconMode::Unicode, IconMode::Nerd] {
            app.icon_mode = mode;
            for width in [20, 32, 56] {
                let text = panel(&mut app, width, 48);
                assert_eq!(text, panel(&mut app, width, 48));
                for label in [
                    if width == 20 { "7 Commit" } else { "7 paths" },
                    "Commit",
                    "Conflicts (1)",
                    "Staged (3)",
                    "Unstaged (3)",
                    "Untracked (1)",
                    "!  conflict",
                    "R* panel.rs",
                    "M* panel.rs",
                    "A  added",
                    "D  panel.rs",
                    "T  类",
                    "C  copy",
                    "?  new",
                ] {
                    assert!(text.contains(label), "{label} missing at {width}: {text}");
                }
                for dir in if width == 20 {
                    ["a/s…", "b/s…"]
                } else {
                    ["a/src", "b/src"]
                } {
                    assert!(text.contains(dir), "{text}");
                }
                assert!(text.contains(if mode == IconMode::Ascii {
                    "v Staged"
                } else {
                    "▾ Staged"
                }));
                for height in [3, 4] {
                    let short = panel(&mut app, width, height);
                    assert!(
                        short.contains("conflict") && !short.contains("Commit"),
                        "{short}"
                    );
                    assert_eq!(short.contains("More"), height == 4);
                }
            }
        }
    }
    press(&mut app, KeyCode::Char('.'));
    let text = render_to_text(&mut app, 100, 26);
    assert!(
        text.contains("both modified") && !text.contains("Queue whole-file commit"),
        "{text}"
    );
    press(&mut app, KeyCode::Esc);
    press(&mut app, KeyCode::Down);
    press(&mut app, KeyCode::Down);
    press(&mut app, KeyCode::Char('.'));
    let text = render_to_text(&mut app, 100, 26);
    for label in [
        "Original path: old.rs",
        "Partially staged",
        "includes unstaged edits",
        "Queue whole-file commit",
        "Unstage",
    ] {
        assert!(text.contains(label), "{label}: {text}");
    }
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
fn git_panel_folding_selection_scroll_mouse_and_history_isolation() {
    let (_temp, root) = temp_git_root();
    let mut app = test_app(root);
    app.reveal_side_panel(SidePanel::Git);
    app.publish_git_status(parse_git_status_porcelain_z(
        b"## main\0M  a\0 M b\0 M c\0 M d\0 M e\0 M f\0 M g\0?? z\0",
    ));
    let _guard = crate::tui::guarded_fs::forbid_io();
    panel(&mut app, 32, 16);
    let arrow = app
        .layout
        .git_action_hits
        .iter()
        .find(|h| h.action == GitPanelAction::Fold && h.row_index == 0)
        .unwrap();
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        arrow.x_start,
        arrow.y,
    ));
    assert_eq!(app.git_rows().len(), 10);
    assert_eq!(app.git_selected_line, 0);
    press(&mut app, KeyCode::End);
    let text = panel(&mut app, 32, 16);
    let hit = app.layout.git_row_hits.first().unwrap();
    assert!(hit.index > 0);
    let index = hit.index;
    assert!(text.contains("Untracked"));
    app.handle_mouse_event(mouse(MouseEventKind::Down(MouseButton::Left), 5, hit.y));
    assert_eq!(app.git_selected_line, index);
    press(&mut app, KeyCode::Tab);
    assert_eq!(app.git_panel_focus, GitPanelFocus::History);
    for key in ['s', 'c', 'x', 'd', 'z', 'a', '-', '.'] {
        press(&mut app, KeyCode::Char(key));
    }
    assert!(
        app.git_view.menu.is_none() && app.confirmation.is_none() && app.error_message.is_none()
    );
    press(&mut app, KeyCode::Tab);
    press(&mut app, KeyCode::Home);
    assert!(panel(&mut app, 32, 30).contains("▸ Staged"));
    press(&mut app, KeyCode::Enter);
    assert_eq!(app.git_rows().len(), 11);
    app.git_selected_line = 4;
    app.publish_git_status(parse_git_status_porcelain_z(b"## main\0 M b\0 M c\0"));
    assert_eq!(app.git_selected_line, 2);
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

#[test]
fn git_panel_stage_selection_next_previous_then_moved_and_collapsed_all() {
    let (_temp, root) = temp_git_root();
    for path in ["a", "b", "c"] {
        fs::write(root.join(path), "new").unwrap();
    }
    let mut app = test_app(root);
    app.git_selected_line = 2;
    for expected in ["c", "a", "a"] {
        press(&mut app, KeyCode::Char('s'));
        assert_eq!(
            app.git_rows()[app.git_selected_line].entry().unwrap().path,
            expected
        );
    }
    assert_eq!(
        app.git_rows()[app.git_selected_line].status(),
        Some(GitFileStatus::Staged)
    );
    press(&mut app, KeyCode::Home);
    press(&mut app, KeyCode::Enter);
    assert_eq!(app.git_rows().len(), 1);
    press(&mut app, KeyCode::Char('.'));
    let text = render_to_text(&mut app, 100, 24);
    assert!(text.contains("Unstage all (3)"), "{text}");
    press(&mut app, KeyCode::Down);
    press(&mut app, KeyCode::Enter);
    assert_eq!(app.git_status.groups.untracked.len(), 3);
}

#[test]
fn git_panel_saved_selection_survives_fold_and_missing_path_falls_back_to_conflict() {
    let (_temp, root) = temp_git_root();
    let mut app = test_app(root);
    let status = parse_git_status_porcelain_z(b"## main\0UU conflict\0M  staged\0 M edit\0");
    app.git_view = GitStatusView::new(Some(5));
    app.publish_git_status(status.clone());
    assert_eq!(app.git_selected_line, 5);
    press(&mut app, KeyCode::Home);
    press(&mut app, KeyCode::Enter);
    press(&mut app, KeyCode::End);
    assert_eq!(app.git_selected_line, 4);
    assert_eq!(app.saved_git_line(), Some(5));
    app.git_view = GitStatusView::new(Some(21));
    app.publish_git_status(status);
    assert_eq!(app.git_selected_line, 1);
}

#[test]
fn git_panel_partially_staged_rename_stages_worktree_edit() {
    let (_temp, root) = temp_git_root();
    crate::git::run_git_status_at(&root, ["mv", "rename_old.txt", "rename_new.txt"]).unwrap();
    fs::write(root.join("rename_new.txt"), "rename\nedit\n").unwrap();
    let mut app = test_app(root);
    press(&mut app, KeyCode::End);
    assert_eq!(
        app.git_rows()[app.git_selected_line].status(),
        Some(GitFileStatus::Unstaged)
    );
    press(&mut app, KeyCode::Char('s'));
    assert!(
        app.git_status.groups.unstaged.is_empty(),
        "{:?}",
        app.error_message
    );
    assert_eq!(
        app.git_rows()[app.git_selected_line].status(),
        Some(GitFileStatus::Staged)
    );
}

#[test]
fn git_panel_more_scroll_affected_paths_and_return_to_commands() {
    let (_temp, root) = temp_git_root();
    let mut app = test_app(root);
    app.reveal_side_panel(SidePanel::Git);
    let mut status = "## main\0".to_string();
    for index in 0..50 {
        status.push_str(&format!("?? file{index}.rs\0"));
    }
    app.publish_git_status(parse_git_status_porcelain_z(status.as_bytes()));
    let _guard = crate::tui::guarded_fs::forbid_io();
    press(&mut app, KeyCode::Home);
    press(&mut app, KeyCode::Enter);
    press(&mut app, KeyCode::Char('.'));
    let text = render_to_text(&mut app, 100, 24);
    assert!(text.contains("Stage all (50)") && !text.contains("file49.rs"));
    press(&mut app, KeyCode::End);
    assert!(render_to_text(&mut app, 100, 24).contains("file49.rs"));
    press(&mut app, KeyCode::Home);
    assert!(render_to_text(&mut app, 100, 24).contains("Stage all (50)"));
    app.fail_git_status("offline".into());
    assert!(app.git_view.menu.is_none());
    press(&mut app, KeyCode::Char('.'));
    let text = render_to_text(&mut app, 100, 24);
    assert!(text.contains("Retry refresh") && !text.contains("Stage all"));
    press(&mut app, KeyCode::End);
    app.fail_git_status("still offline".into());
    assert!(render_to_text(&mut app, 100, 24).contains("file49.rs"));
    app.publish_git_status(parse_git_status_porcelain_z(status.as_bytes()));
    assert!(app.git_view.menu.is_none());
}

#[test]
fn git_panel_menu_modified_keys_preserve_edits_and_shell_shortcuts() {
    let (_temp, root) = temp_git_root();
    fs::write(root.join("tracked.txt"), "index\n").unwrap();
    crate::git::run_git_status_at(&root, ["add", "tracked.txt"]).unwrap();
    fs::write(root.join("tracked.txt"), "worktree\n").unwrap();
    let (mut app, tx, log) = test_app_with_channels(root.clone());
    app.reveal_side_panel(SidePanel::Git);
    press(&mut app, KeyCode::End);
    press(&mut app, KeyCode::Char('.'));
    for modifiers in [
        KeyModifiers::CONTROL,
        KeyModifiers::ALT,
        KeyModifiers::SHIFT,
    ] {
        app.handle_key(KeyEvent::new(KeyCode::Char('x'), modifiers), &tx, &log)
            .unwrap();
        assert!(app.git_view.menu.is_some());
    }
    let contents = || fs::read_to_string(root.join("tracked.txt")).unwrap();
    assert_eq!(contents(), "worktree\n");
    press(&mut app, KeyCode::Char('x'));
    assert_eq!(contents(), "index\n");
    git_branch_action_hit(&mut app, GitPanelAction::AmendNoEdit);
    app.handle_key(ctrl_key('e'), &tx, &log).unwrap();
    assert!(app.git_view.menu.is_none() && app.queue_items.is_empty());
    assert_eq!(app.active_side_panel, SidePanel::Explorer);
}

#[test]
fn git_panel_copy_commit_selects_only_destination_on_both_sides() {
    let (_temp, root) = temp_git_root();
    crate::git::run_git_status_at(&root, ["config", "status.renames", "copies"]).unwrap();
    fs::copy(root.join("tracked.txt"), root.join("copy.txt")).unwrap();
    fs::write(root.join("tracked.txt"), "different\n").unwrap();
    crate::git::run_git_status_at(&root, ["add", "tracked.txt", "copy.txt"]).unwrap();
    fs::write(root.join("tracked.txt"), "separate edit\n").unwrap();
    fs::write(root.join("copy.txt"), "destination edit\n").unwrap();
    let mut app = test_app(root);
    for status in [GitFileStatus::Staged, GitFileStatus::Unstaged] {
        app.git_selected_line = git_row_index(&app, |row| {
            row.entry().is_some_and(|entry| {
                entry.status == status
                    && entry.path == "copy.txt"
                    && entry.old_path.as_deref() == Some("tracked.txt")
            })
        });
        press(&mut app, KeyCode::Char('.'));
        press(&mut app, KeyCode::Char('c'));
    }
    let commits: Vec<_> = app
        .queue_items
        .iter()
        .filter_map(|item| match &item.kind {
            QueueItemKind::SelectedPathsCommit { paths } => Some(paths.as_slice()),
            _ => None,
        })
        .collect();
    assert_eq!(commits, [["copy.txt"], ["copy.txt"]]);
}

#[test]
fn git_panel_stash_staged_removals_round_trip_with_index() {
    for mixed in [false, true] {
        let (_temp, root) = temp_git_root();
        crate::git::run_git_status_at(&root, ["rm", "delete_me.txt"]).unwrap();
        if mixed {
            crate::git::run_git_status_at(&root, ["mv", "rename_old.txt", "new.txt"]).unwrap();
            fs::write(root.join("new.txt"), "rename\nextra\n").unwrap();
            fs::write(root.join("tracked.txt"), "staged\n").unwrap();
            crate::git::run_git_status_at(&root, ["add", "tracked.txt"]).unwrap();
            fs::write(root.join("empty_index.txt"), "unrelated\n").unwrap();
            fs::write(root.join("other"), "untracked\n").unwrap();
        }
        let mut app = test_app(root.clone());
        let before = app.git_status.groups.clone();
        press(&mut app, KeyCode::Home);
        press(&mut app, KeyCode::Char('z'));
        assert!(app.error_message.is_none(), "{:?}", app.error_message);
        assert!(app.git_status.groups.staged.is_empty());
        assert!(root.join("delete_me.txt").exists());
        if mixed {
            assert!(root.join("rename_old.txt").exists() && !root.join("new.txt").exists());
            assert_eq!(app.git_status.groups.unstaged.len(), 1);
            assert_eq!(app.git_status.groups.unstaged[0].path, "empty_index.txt");
            assert_eq!(app.git_status.groups.untracked, before.untracked);
        }
        press(&mut app, KeyCode::End);
        press(&mut app, KeyCode::Char('a'));
        assert_eq!(app.git_status.groups, before, "{:?}", app.error_message);
    }
}

#[test]
fn git_panel_stash_selection_tracks_object_and_rechecks_drop() {
    let (_temp, root) = temp_git_root();
    let push = |contents| {
        fs::write(root.join("tracked.txt"), contents).unwrap();
        crate::git::run_git_status_at(&root, ["stash", "push", "-m", "Forgra stash"]).unwrap();
    };
    push("first\n");
    let mut app = test_app(root.clone());
    press(&mut app, KeyCode::End);
    let first = app.git_status.stashes[0].oid.clone();
    push("second\n");
    app.refresh_project_state();
    let rows = app.git_rows();
    let selected = rows[app.git_selected_line].stash_entry().unwrap();
    assert_eq!(selected.reference, "stash@{1}");
    assert_eq!(selected.oid, first);
    press(&mut app, KeyCode::Char('.'));
    push("third\n");
    press(&mut app, KeyCode::Char('-'));
    assert_eq!(app.git_status.stashes.len(), 3);
    assert!(
        app.error_message
            .as_deref()
            .unwrap()
            .contains("Stash list changed")
    );
    press(&mut app, KeyCode::Char('-'));
    assert_eq!(app.git_status.stashes.len(), 2);
    assert!(
        app.git_status
            .stashes
            .iter()
            .all(|stash| stash.oid != first)
    );
}

#[test]
fn git_panel_commit_menu_describes_unmerged_index_scope() {
    let (_temp, root) = temp_git_root();
    let mut app = test_app(root);
    app.reveal_side_panel(SidePanel::Git);
    let _guard = crate::tui::guarded_fs::forbid_io();
    app.publish_git_status(parse_git_status_porcelain_z(
        b"## main\0UU conflict\0 M edited\0?? other\0",
    ));
    git_branch_action_hit(&mut app, GitPanelAction::GenerateCommit);
    let text = render_to_text(&mut app, 100, 24);
    assert!(text.contains("including unmerged paths"), "{text}");
    assert!(!text.contains("all changes") && !text.contains("Amend"));
    app.publish_git_status(parse_git_status_porcelain_z(
        b"## main\0 M edited\0?? other\0",
    ));
    git_branch_action_hit(&mut app, GitPanelAction::GenerateCommit);
    assert!(render_to_text(&mut app, 100, 24).contains("all changes"));
}
