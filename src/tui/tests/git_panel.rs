use super::*;

#[test]
fn dashboard_git_section_excludes_workflow_steps_unqueued_patches_git_commands_and_pushes() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    app.set_side_panel_visible(false);
    let mut git_step = dashboard_recent_task(&root, "workflow step", TaskStatus::Running);
    git_step.metadata.steps[0].id = "git".to_owned();
    git_step.metadata.steps[0].status = StepStatus::Running;
    let git_step = persist_dashboard_recent_task(&root, git_step);
    let mut unqueued = dashboard_recent_task(&root, "ready patch", TaskStatus::Completed);
    write_dashboard_final_patch(&unqueued);
    let unqueued_id = unqueued.metadata.id;
    unqueued = persist_dashboard_recent_task(&root, unqueued);
    let plain = dashboard_recent_task(&root, "plain finished", TaskStatus::Completed);
    let plain = persist_dashboard_recent_task(&root, plain);
    let mut committed = dashboard_recent_task(&root, "committed push", TaskStatus::Completed);
    write_dashboard_final_patch(&committed);
    mark_recent_task_committed(&mut committed);
    let committed_id = committed.metadata.id;
    let git_step_id = git_step.metadata.id;
    let plain_id = plain.metadata.id;

    let mut git_command = test_queue_item("status");
    git_command.status = QueueItemStatus::Pending;
    let mut push = test_queue_item("push");
    push.kind = QueueItemKind::RemotePush {
        task_id: committed_id,
        apply_item_id: uuid::Uuid::new_v4(),
        target: serde_json::from_value(json!({
            "commit": "0000000000000000000000000000000000000000",
            "source_ref": "refs/heads/main"
        }))
        .unwrap(),
    };
    push.status = QueueItemStatus::Pending;
    app.recent_tasks = vec![git_step, unqueued, plain, committed];
    app.queue_items = vec![git_command, push];
    project_fixture_tasks(&mut app);

    let buffer = render_to_buffer(&mut app, 45, 80);
    let text = buffer_to_text(&buffer);
    assert!(!text.contains("Git"), "{text}");
    let active_heading = text_position(&buffer, "Active").expect("active heading");
    let done_heading = text_position(&buffer, "Done").expect("done heading");
    for id in [git_step_id, unqueued_id, plain_id, committed_id] {
        let card = main_hit_with_scope(
            &app,
            TaskDetailHitScope::Dashboard,
            |kind| matches!(kind, MainContentHitKind::DashboardCard(TaskCardSelection::Recent(card_id)) if *card_id == id),
        );
        assert!(card.area.width > 0);
    }
    let unqueued_card = main_hit_with_scope(
        &app,
        TaskDetailHitScope::Dashboard,
        |kind| matches!(kind, MainContentHitKind::DashboardCard(TaskCardSelection::Recent(id)) if *id == unqueued_id),
    );
    let committed_card = main_hit_with_scope(
        &app,
        TaskDetailHitScope::Dashboard,
        |kind| matches!(kind, MainContentHitKind::DashboardCard(TaskCardSelection::Recent(id)) if *id == committed_id),
    );
    assert!(active_heading.1 < unqueued_card.area.y, "{text}");
    assert!(done_heading.1 < committed_card.area.y, "{text}");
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
        status: GitFileStatus::Staged,
    }));
    assert!(entries.contains(&GitChangeEntry {
        path: "deleted.rs".to_owned(),
        old_path: None,
        status: GitFileStatus::Unstaged,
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
    status.stashes = parse_git_stash_list("abc\x1fstash@{0}\x1fWIP on main: subject\n");

    let rows = git_panel_rows(&status);

    assert!(
        rows.iter()
            .any(|row| row.is_changed_group_header(GitFileStatus::Unstaged)
                && row.actions()
                    == [
                        GitPanelAction::StageToggle,
                        GitPanelAction::Revert,
                        GitPanelAction::Stash,
                    ])
    );
    assert!(rows.iter().any(|row| {
        matches!(&row.kind, GitPanelRowKind::ChangedFile(entry)
            if entry.path == "unstaged.rs"
                && row.actions() == [GitPanelAction::StageToggle, GitPanelAction::Revert])
    }));
    assert!(
        rows.iter()
            .any(|row| row.is_changed_group_header(GitFileStatus::Untracked)
                && row.actions()
                    == [
                        GitPanelAction::StageToggle,
                        GitPanelAction::DeleteUntracked,
                        GitPanelAction::Stash,
                    ])
    );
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
}

#[test]
fn git_panel_clean_has_explicit_message() {
    let status = parse_git_status_porcelain_z(b"## main...origin/main\0");
    assert_eq!(git_panel_rows(&status)[0].text(), "Working tree clean");
}

#[test]
fn dirty_git_panel_still_shows_state_and_files() {
    let status = parse_git_status_porcelain_z(b"## main\0 M src/main.rs\0");
    let lines = git_panel_rows(&status)
        .iter()
        .map(GitPanelRow::text)
        .collect::<Vec<_>>()
        .join("\n");

    assert_eq!(status.branch.as_deref(), Some("main"));
    assert!(!lines.contains("state: dirty"));
    assert!(lines.contains("src/main.rs"));
}

#[test]
fn unavailable_git_panel_still_shows_error() {
    let status = GitStatusSnapshot::unavailable("git failed".to_owned());
    let lines = git_panel_rows(&status)
        .iter()
        .map(GitPanelRow::text)
        .collect::<Vec<_>>()
        .join("\n");

    assert!(lines.contains("Git unavailable"));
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
fn footer_branch_click_opens_branch_picker() {
    let (_temp, root) = temp_root();
    init_git_repo(&root);
    fs::write(root.join("README.md"), "base\n").unwrap();
    commit_all(&root, "initial");
    crate::git::run_git_status_at(&root, ["branch", "feature"]).unwrap();
    let mut app = test_app(root);
    app.footer_config.fields.clear();
    app.footer_config.right_fields = vec![FooterField::GitBranch];

    let terminal_width = 80;
    render_to_buffer(&mut app, terminal_width, 12);
    let hit = app
        .layout
        .footer_field_hits
        .iter()
        .find(|hit| hit.field == FooterField::GitBranch)
        .copied()
        .expect("branch footer hit");
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        hit.area.x,
        hit.area.y,
    ));

    let picker = app.branch_picker.as_ref().expect("branch picker");
    assert_eq!(picker.anchor, hit.area);
    assert!(
        picker
            .candidates
            .iter()
            .any(|candidate| candidate.label == "feature")
    );

    render_to_buffer(&mut app, terminal_width, 12);
    let picker_area = app.layout.branch_picker_area.expect("branch picker area");
    assert!(picker_area.y.saturating_add(picker_area.height) <= hit.area.y);
    assert!(picker_area.x <= hit.area.x);
    assert!(hit.area.x < picker_area.x.saturating_add(picker_area.width));
    assert_eq!(
        picker_area.x.saturating_add(picker_area.width),
        terminal_width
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
    app.open_git_diff_tab(GitChangeEntry::new(GitFileStatus::Unstaged, "README.md"));
    app.service_diffs();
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
    finish_diff_loads(&mut app);
    let GitDiffContent::Diff(doc) = &git_diff_tabs(&app)[0].content else {
        panic!()
    };
    assert_side_text(doc, DiffSideForTest::Left, &["feature"]);
    assert_side_text(doc, DiffSideForTest::Right, &["feature"]);
    assert_open_file_lines(&app, "README.md", &["feature"]);
}

#[test]
fn branch_picker_mouse_click_switches_filtered_non_first_branch() {
    let (_temp, root) = temp_root();
    init_git_repo(&root);
    fs::write(root.join("README.md"), "base\n").unwrap();
    commit_all(&root, "initial");
    crate::git::run_git_status_at(&root, ["branch", "alpha"]).unwrap();
    crate::git::run_git_status_at(&root, ["branch", "feature"]).unwrap();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());

    app.open_branch_picker(branch_picker_test_anchor());
    for ch in "feature".chars() {
        app.handle_key(
            KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
    }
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
    let (_temp, root) = temp_root();
    let mut app = test_app(root);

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
fn git_panel_enter_opens_diff_tab_with_titles_and_line_numbers() {
    let (_temp, root) = temp_git_root();
    fs::write(root.join("tracked.txt"), "changed\n").unwrap();
    let mut app = test_app(root);
    app.active_side_panel = SidePanel::Git;
    app.git_selected_line = git_panel_rows(&app.git_status)
        .iter()
        .position(|row| row.entry().is_some_and(|entry| entry.path == "tracked.txt"))
        .unwrap();

    let (app_tx, _rx) = mpsc::unbounded_channel();
    app.handle_git_panel_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), &app_tx);

    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::GitDiff(diff))
            if matches!(&diff.target, GitDiffTarget::Worktree(entry) if entry.path == "tracked.txt")
    ));
    finish_diff_loads(&mut app);
    let text = render_to_text(&mut app, 120, 24);
    assert!(text.contains("index:tracked.txt"));
    assert!(text.contains("worktree:tracked.txt"));
    assert!(text.contains("- 1   base"), "{text}");
    assert!(text.contains("+   1 changed"), "{text}");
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
    assert_eq!(
        fs::read_to_string(root.join("tracked.txt")).unwrap(),
        "base\n"
    );
}

#[test]
fn git_panel_delete_untracked_cancel_preserves_selected_file() {
    let (_temp, root) = temp_git_root();
    fs::write(root.join("remove_me.txt"), "temporary\n").unwrap();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    app.reveal_side_panel(SidePanel::Git);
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
    app.handle_key(
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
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
    app.reveal_side_panel(SidePanel::Git);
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
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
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
    assert_eq!(
        app.error_message.as_deref(),
        Some("use d to delete untracked paths")
    );
    assert!(root.join("remove_me.txt").exists());

    app.error_message = None;
    app.git_selected_line = git_row_index(&app, |row| {
        row.is_changed_group_header(GitFileStatus::Untracked)
    });
    app.handle_git_panel_key(
        KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE),
        &app_tx,
    );
    assert_eq!(
        app.error_message.as_deref(),
        Some("use d to delete untracked paths")
    );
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
        row.entry().is_some_and(|entry| entry.path == tab_path)
    });
    app.handle_git_panel_key(
        KeyEvent::new(KeyCode::Char('s'), KeyModifiers::NONE),
        &app_tx,
    );
    assert!(cached_git_paths(&root).contains(&tab_path.to_owned()));

    app.git_selected_line = git_row_index(&app, |row| {
        row.entry().is_some_and(|entry| entry.path == newline_path)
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
            entry.status == GitFileStatus::Staged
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
    app.reveal_side_panel(SidePanel::Git);
    app.icon_mode = IconMode::Ascii;
    render_to_text(&mut app, 100, 20);
    let row_index = git_row_index(&app, |row| {
        row.entry().is_some_and(|entry| entry.path == "tracked.txt")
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
    app.reveal_side_panel(SidePanel::Git);
    app.icon_mode = IconMode::Unicode;
    app.add_composer_png_attachment(composer_png_attachment("old.png", 2, 1, 8))
        .unwrap();
    app.error_message = Some("stale failure".to_owned());
    let (app_tx, mut app_rx) = mpsc::unbounded_channel();
    let (log_tx, _) = mpsc::unbounded_channel();
    render_to_text(&mut app, 100, 20);
    let hit = git_branch_action_hit(&mut app, GitPanelAction::GenerateCommit);

    app.handle_mouse_event_with_channels(
        mouse(MouseEventKind::Down(MouseButton::Left), hit.x_start, hit.y),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(app.focus_pane, FocusPane::Composer);
    assert!(app.error_message.is_none());
    assert_eq!(
        app.status_message.as_deref(),
        Some("generating commit message")
    );
    assert!(app.commit_generation.is_some());

    render_to_text(&mut app, 100, 20);
    let message = tokio::time::timeout(Duration::from_secs(2), app_rx.recv())
        .await
        .unwrap()
        .unwrap();
    app.handle_tui_message(message);

    {
        let _io = super::super::guarded_fs::forbid_io();
        let mut guard = ComposerPlainEnterPasteGuard::default();
        handle_guarded_terminal_events_at(
            &mut app,
            &app_tx,
            &log_tx,
            vec![
                Event::Paste("discard".into()),
                Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
            ],
            &mut guard,
            Instant::now(),
        );
        assert!(guard.pending_deadline().is_none());
        assert!(app.active_tasks.is_empty());
        assert!(app.composer.prompt.is_empty());
        let mut partial = Vec::new();
        for report in [
            "\x1b[13u",
            "\x1b[57414;129u",
            "\x1b[200~before\r\n\x1b[13uafter\x1b[201~",
            #[cfg(windows)]
            "\x1b[13;28;13;1;0;1_",
            #[cfg(windows)]
            "\x1b[13;28;13;0;0;1_",
        ] {
            for split in 1..report.len() {
                let mut converter = WindowsVtInputConverter::new();
                let (prefix, suffix) = report.split_at(split);
                assert!(converter.parse_bytes(prefix.as_bytes(), true).is_empty());
                super::super::runtime::prepare_commit_completion(&app, &mut converter);
                partial.push((converter, suffix));
            }
        }
        render_to_text(&mut app, 100, 20);
        for (mut converter, suffix) in partial {
            let events = converter.parse_bytes(format!("{suffix}x").as_bytes(), false);
            assert_eq!(
                events,
                [Event::Key(KeyEvent::new(
                    KeyCode::Char('x'),
                    KeyModifiers::NONE
                ))],
                "{suffix:?}"
            );
        }
    }
    assert!(app.commit_generation.is_none());
    assert_eq!(
        app.status_message.as_deref(),
        Some("generated commit message for staged changes")
    );
    assert_eq!(app.focus_pane, FocusPane::Composer);
    assert_eq!(app.composer.focus, ComposerFocus::Prompt);
    assert_eq!(app.composer.prompt, "/git commit -m 'Summarize staged'");
    assert!(app.composer.image_attachments.is_empty());
    assert_eq!(app.composer.cursor, app.composer.prompt.len());
    app.handle_paste("!").unwrap();
    assert!(app.composer.prompt.ends_with('!'));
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
    app.reveal_side_panel(SidePanel::Git);
    app.icon_mode = IconMode::Unicode;
    let (app_tx, mut app_rx) = mpsc::unbounded_channel();
    let (log_tx, _) = mpsc::unbounded_channel();
    render_to_text(&mut app, 100, 20);
    app.set_shared_composer_expanded(false);
    for _ in 0..2 {
        let hit = git_branch_action_hit(&mut app, GitPanelAction::GenerateCommit);
        app.handle_mouse_event_with_channels(
            mouse(MouseEventKind::Down(MouseButton::Left), hit.x_start, hit.y),
            &app_tx,
            &log_tx,
        )
        .unwrap();
    }

    assert!(app.commit_generation.is_some());
    assert_eq!(
        app.status_message.as_deref(),
        Some("commit message generation already in progress")
    );
    assert!(app.shared_composer_expanded);
    render_to_text(&mut app, 100, 20);
    let button = app.layout.composer_toggle.unwrap();
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        button.x,
        button.y,
    ));
    let bar = render_to_text(&mut app, 100, 20);
    assert!(bar.contains("Generating"));
    assert!(bar.contains("[Cancel]"));
    assert_eq!(app.layout.composer.unwrap().height, 1);
    assert!(app.layout.commit_cancel.is_some());

    let message = tokio::time::timeout(Duration::from_secs(2), app_rx.recv())
        .await
        .unwrap()
        .unwrap();
    app.handle_tui_message(message);

    render_to_text(&mut app, 100, 20);
    assert!(app.commit_generation.is_none());
    assert!(!app.shared_composer_expanded);
    assert_eq!(app.focus_pane, FocusPane::Main);
    assert_eq!(app.composer.prompt, "/git commit -m 'Summarize once'");
    assert_eq!(fake.requests().len(), 1);
    assert!(
        tokio::time::timeout(Duration::from_millis(100), app_rx.recv())
            .await
            .is_err()
    );
}

#[tokio::test]
async fn git_panel_generate_commit_cancel_before_dispatch_skips_provider() {
    let (_temp, root) = temp_git_root();
    fs::write(root.join("tracked.txt"), "change").unwrap();
    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "tui_commit_message".into(),
        vec![FakeAction::fail("unexpected dispatch".into())],
    )]));
    let mut adapters = HarnessAdapterMap::new();
    adapters.insert(HarnessKind::Codex, fake.clone());
    let mut app = test_app(root);
    app.generated_commit_message_adapters = Some(adapters);
    let (tx, mut rx) = mpsc::unbounded_channel();
    app.start_generated_commit_message(&tx);
    app.cancel_commit_generation();
    let message = rx.recv().await.unwrap();
    assert!(
        matches!(message, TuiMessage::GeneratedCommitMessage { result: Err(ref error), .. }
        if error.contains("cancelled"))
    );
    assert!(fake.requests().is_empty());
}

#[tokio::test]
async fn git_panel_generate_commit_freezes_only_dashboard_input() {
    let (_temp, root) = temp_git_root();
    fs::write(root.join("tracked.txt"), "change").unwrap();
    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "tui_commit_message".into(),
        vec![FakeAction::wait_until_cancelled()],
    )]));
    let mut adapters = HarnessAdapterMap::new();
    adapters.insert(HarnessKind::Codex, fake.clone());
    let mut app = test_app(root);
    app.generated_commit_message_adapters = Some(adapters);
    let (tx, mut rx) = mpsc::unbounded_channel();
    let (logs, _) = mpsc::unbounded_channel();
    app.add_composer_png_attachment(composer_png_attachment("old.png", 2, 1, 8))
        .unwrap();
    app.composer.set_prompt("/git status".into());
    app.composer.prompt_history.push("history".into());
    app.reveal_side_panel(SidePanel::Git);
    let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
    app.handle_key(key(KeyCode::Char('m')), &tx, &logs).unwrap();
    assert_eq!(app.focus_pane, FocusPane::Composer);
    let token = app.commit_generation.as_ref().unwrap().token.clone();
    let mut guard = ComposerPlainEnterPasteGuard::default();
    {
        let _io = super::super::guarded_fs::forbid_io();
        for kind in [
            PopoverHitKind::ComposerSlashCommand(0),
            PopoverHitKind::ComposerModeEntry(0),
            PopoverHitKind::ComposerSpeedEntry(0),
        ] {
            app.layout.popover_hits = vec![PopoverHit {
                area: Rect::new(5, 5, 10, 1),
                kind,
            }];
            app.handle_mouse_event_with_channels(
                mouse(MouseEventKind::Down(MouseButton::Left), 5, 5),
                &tx,
                &logs,
            )
            .unwrap();
            assert_eq!(app.composer.prompt, "/git status");
            assert!(app.composer.popover.is_none());
        }
        let now = Instant::now();
        assert_eq!(
            app.next_animation_redraw_at(now),
            Some(now + Duration::from_millis(250))
        );
        for mode in [IconMode::Unicode, IconMode::Ascii] {
            app.icon_mode = mode;
            for width in [120, 120, 20] {
                let text = render_to_text(&mut app, width, 25);
                let line = text.lines().find(|l| l.contains("[Cancel]")).unwrap();
                assert!(
                    (0..4).any(|i| line.contains(super::super::tui_running_status_icon(mode, i)))
                );
                assert!(!text.contains("/git status"));
                if width == 120 {
                    assert!(line.contains("Generating commit message"));
                }
                assert!(app.cursor_target().is_none());
                assert!(app.layout.composer_prompt.is_none());
                assert!(app.layout.composer_control_hits.is_empty());
                let area = app.layout.composer.unwrap();
                for kind in [
                    MouseEventKind::Down(MouseButton::Left),
                    MouseEventKind::Drag(MouseButton::Left),
                    MouseEventKind::Down(MouseButton::Right),
                ] {
                    app.handle_mouse_event_with_channels(mouse(kind, area.x, area.y), &tx, &logs)
                        .unwrap();
                }
                handle_guarded_terminal_events_at(
                    &mut app,
                    &tx,
                    &logs,
                    vec![
                        Event::Key(ctrl_key('a')),
                        Event::Key(ctrl_key('v')),
                        Event::Key(key(KeyCode::Up)),
                        Event::Key(key(KeyCode::Tab)),
                        Event::Key(key(KeyCode::Backspace)),
                        Event::Paste("paste".into()),
                        Event::Key(key(KeyCode::Char('x'))),
                        Event::Key(key(KeyCode::Enter)),
                    ],
                    &mut guard,
                    now,
                );
                assert!(guard.pending_deadline().is_none());
                assert_eq!(app.composer.focus, ComposerFocus::Prompt);
                assert_eq!(app.composer.prompt, "/git status");
                assert_eq!(app.composer.image_attachments.len(), 1);
                assert!(app.composer.popover.is_none());
                assert!(app.composer.selection.is_none());
                assert!(app.active_tasks.is_empty());
            }
        }
    }
    tokio::time::timeout(Duration::from_secs(5), async {
        while fake.requests().is_empty() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    app.handle_key(ctrl_key('i'), &tx, &logs).unwrap();
    assert!(!app.shared_composer_expanded);
    render_to_text(&mut app, 100, 20);
    app.focus_pane = FocusPane::Side;
    app.handle_key(key(KeyCode::Esc), &tx, &logs).unwrap();
    assert!(!token.is_cancelled());
    let (task, _) = seed_active_task_tab(&mut app, "test");
    let (answer_tx, _answers) = mpsc::unbounded_channel();
    seed_live_user_question(
        &mut app,
        task,
        uuid::Uuid::new_v4(),
        answer_tx,
        "Choose.",
        vec![],
    );
    app.set_shared_composer_expanded(false);
    let narrow = render_to_text(&mut app, 22, 20);
    assert!(narrow.contains("[Cancel]"), "{narrow}");
    let cancel = app.layout.commit_cancel.unwrap();
    let notice = app.layout.composer_dialog_notice_hit.unwrap();
    assert!(cancel.x > app.layout.composer.unwrap().x);
    assert!(cancel.right() < notice.x);
    assert_eq!(notice.right(), app.layout.composer_toggle.unwrap().x);
    app.handle_mouse_event_with_channels(
        mouse(MouseEventKind::Down(MouseButton::Left), cancel.x, cancel.y),
        &tx,
        &logs,
    )
    .unwrap();
    assert!(token.is_cancelled());
    assert!(app.commit_generation.is_none());
    let late = tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .unwrap()
        .unwrap();
    app.handle_tui_message(late);
    assert!(app.error_message.is_none());
    assert_eq!(app.composer.prompt, "/git status");
    assert_eq!(app.composer.image_attachments.len(), 1);
}

#[tokio::test]
async fn git_panel_generate_commit_retry_ignores_late_success_and_keeps_chat_focus() {
    let (_temp, root) = temp_git_root();
    fs::write(root.join("tracked.txt"), "change").unwrap();
    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "tui_commit_message".into(),
        vec![
            FakeAction::json(serde_json::json!({"subject":"late","body":null})),
            FakeAction::fail("provider failed".into()),
            FakeAction::json(serde_json::json!({"subject":"current","body":null})),
        ],
    )]));
    let mut adapters = HarnessAdapterMap::new();
    adapters.insert(HarnessKind::Codex, fake);
    let mut app = test_app(root.clone());
    app.generated_commit_message_adapters = Some(adapters);
    let (tx, mut rx) = mpsc::unbounded_channel();
    let (logs, _) = mpsc::unbounded_channel();
    let dashboard = app.active_pane_tab_id().unwrap();
    app.open_chat_draft(InteractiveHarness::Codex, InteractivePreset::Plan, 0);
    let chat = app.active_pane_tab_id().unwrap();
    app.composer.set_prompt("chat".into());
    app.activate_tab_by_id(dashboard);
    app.composer.set_prompt("original".into());
    app.add_composer_png_attachment(composer_png_attachment("old.png", 2, 1, 8))
        .unwrap();
    app.activate_tab_by_id(chat);
    app.start_generated_commit_message(&tx);
    assert_eq!(app.active_pane_tab_id(), Some(dashboard));
    let late = rx.recv().await.unwrap();
    app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), &tx, &logs)
        .unwrap();
    assert!(!app.dashboard_composer_busy());
    app.start_generated_commit_message(&tx);
    app.handle_tui_message(late);
    render_to_text(&mut app, 120, 25);
    assert!(app.dashboard_composer_busy());
    app.focus_pane = FocusPane::Main;
    app.handle_tui_message(rx.recv().await.unwrap());
    render_to_text(&mut app, 120, 25);
    assert!(
        app.error_message
            .as_deref()
            .unwrap()
            .contains("provider failed")
    );
    assert_eq!(app.focus_pane, FocusPane::Main);
    assert_eq!(app.composer.prompt, "original");
    assert_eq!(app.composer.image_attachments.len(), 1);
    app.start_generated_commit_message(&tx);
    let written = Arc::new(Mutex::new(Vec::new()));
    let mut terminal = process_stub(&root, "terminal");
    terminal.writer = Some(recording_writer(written.clone()));
    app.push_tab(MainTabKind::Process(Box::new(terminal)));
    app.focus_pane = FocusPane::Main;
    app.handle_key(
        KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE),
        &tx,
        &logs,
    )
    .unwrap();
    assert_eq!(&*written.lock().unwrap(), b"x");
    app.activate_tab_by_id(chat);
    app.focus_pane = FocusPane::Composer;
    app.handle_paste(" edit").unwrap();
    app.focus_pane = FocusPane::Main;
    app.handle_tui_message(rx.recv().await.unwrap());
    render_to_text(&mut app, 120, 25);
    assert_eq!(app.focus_pane, FocusPane::Main);
    assert_eq!(app.composer.prompt, "chat edit");
    app.activate_tab_by_id(dashboard);
    assert!(app.composer.prompt.contains("current"));
    assert!(app.composer.image_attachments.is_empty());
}

#[test]
fn git_panel_long_rows_truncate_before_right_pinned_actions() {
    let (_temp, root) = temp_git_root();
    let long_name = "this-is-a-very-long-path-that-must-truncate-before-actions.txt";
    fs::write(root.join(long_name), "changed\n").unwrap();
    let mut app = test_app(root);
    app.reveal_side_panel(SidePanel::Git);
    app.icon_mode = IconMode::Ascii;
    app.side_panel_width = 30;

    let buffer = render_to_buffer(&mut app, 80, 20);
    let row_index = git_row_index(&app, |row| {
        row.entry().is_some_and(|entry| entry.path == long_name)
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
    assert!(row_text.contains('…'));
    assert!(stage_hit.y > row_hit.y);
    assert_eq!(buffer[(stage_hit.x_start, stage_hit.y)].symbol(), "s");
    assert!(
        app.layout
            .git_action_hits
            .iter()
            .all(|hit| hit.y != row_hit.y)
    );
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
        row.entry().is_some_and(|entry| entry.path == "tracked.txt")
    });

    app.git_panel_focus = GitPanelFocus::History;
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
fn git_panel_amend_uses_ordinary_enqueue_without_priority_group() {
    let (_temp, root) = temp_git_root();
    fs::write(root.join("tracked.txt"), "staged amend\n").unwrap();
    crate::git::run_git_status_at(&root, ["add", "tracked.txt"]).unwrap();
    let (mut app, app_tx, _log_tx) = test_app_with_channels(root.clone());
    app.active_side_panel = SidePanel::Git;
    app.focus_pane = FocusPane::Side;
    app.git_selected_line = git_row_index(&app, |row| {
        row.entry().is_some_and(|entry| entry.path == "tracked.txt")
    });
    app.git_panel_focus = GitPanelFocus::History;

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
    let state = QueueStore::new(root).read_state().unwrap();
    assert!(state.priority_groups.is_empty());
    assert!(state.priority_episode.is_none());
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
    app.reveal_side_panel(SidePanel::Git);
    app.icon_mode = IconMode::Ascii;
    render_to_text(&mut app, 100, 20);
    let hit = git_branch_action_hit(&mut app, GitPanelAction::AmendNoEdit);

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
    app.reveal_side_panel(SidePanel::Git);

    let text = render_to_text(&mut app, 100, 20);

    assert!(app.git_status.groups.changed_count() == 0);
    assert!(text.contains("Stashes"));
    assert!(text.contains("stash@{0}"));
}

#[test]
fn process_git_exit_refreshes_git_status() {
    let (_temp, root) = temp_git_root();
    let mut app = test_app(root.clone());
    assert!(app.git_status.is_clean());
    fs::write(root.join("new.txt"), "new\n").unwrap();
    let tab_id = app.next_tab_id;
    let mut tab = process_stub(&app.base_dir, "git status");
    tab.refresh_git_on_exit = true;
    app.push_tab_with_id(tab_id, MainTabKind::Process(Box::new(tab)));

    app.handle_tui_message(TuiMessage::ProcessExited {
        tab_id,
        result: Ok(PtyExit {
            code: 0,
            signal: None,
            success: true,
        }),
    });

    assert!(
        !app.git_status
            .groups
            .untracked
            .iter()
            .any(|entry| entry.path == "new.txt")
    );
    app.handle_tui_message(TuiMessage::ProcessPtyReaderFinished {
        tab_id,
        result: Ok(()),
    });

    assert!(
        app.git_status
            .groups
            .untracked
            .iter()
            .any(|entry| entry.path == "new.txt")
    );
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
fn large_preview_external_branch_reload_survives_index_refresh() {
    let (_temp, root) = temp_git_root();
    let path = root.join("tracked.txt");
    let mut app = test_app(root.clone());
    fs::write(&path, "old branch\n".repeat(26_000)).unwrap();
    app.open_file_tab(path.clone());
    let tab = app.active_tab_id().unwrap();
    render_to_text(&mut app, 110, 22);
    assert!(app.layouts_loading());
    let (tx, mut rx) = mpsc::unbounded_channel();
    app.runtime_tx = Some(tx);
    crate::git::run_git_status_at(&root, ["switch", "-c", "external"]).unwrap();
    fs::write(&path, "new branch\n").unwrap();
    app.refresh_project_state();
    assert!(!app.layouts_loading());
    app.repository_index_projection.invalidate();
    loop {
        if let TuiMessage::Projection(message @ TuiProjectionMessage::RepositoryTabs { .. }) =
            rx.blocking_recv().unwrap()
        {
            app.handle_projection_message(message, None);
            break;
        }
    }
    app.handle_projection_message(
        TuiProjectionMessage::RepositoryTabs {
            generation: app.branch_reload_generation - 1,
            files: vec![(tab, FileContent::Text(vec!["stale".into()]))],
        },
        None,
    );
    let _guard = super::super::guarded_fs::forbid_io();
    assert!(render_to_text(&mut app, 110, 22).contains("new branch"));
}

#[test]
fn large_preview_branch_read_preserves_position_and_input_until_layout() {
    let (_temp, root) = temp_root();
    let path = root.join("branch.txt");
    fs::write(&path, "branch file\n".repeat(23_000)).unwrap();
    let mut app = test_app(root.clone());
    app.push_tab(MainTabKind::File(read_only_file_tab(
        &root,
        path.clone(),
        42,
        0,
    )));
    let (tx, mut rx) = mpsc::unbounded_channel();
    for (expected, move_to_end) in [(42, false), (22_998, true), (1, true)] {
        if expected == 1 {
            fs::write(&path, "first\nsecond\nthird").unwrap();
        }
        app.reload_branch_tabs(Some(&tx));
        let _guard = super::super::guarded_fs::forbid_io();
        assert!(render_to_text(&mut app, 110, 22).contains("Loading preview"));
        if move_to_end {
            for code in [KeyCode::End, KeyCode::Up] {
                app.handle_file_tab_key(KeyEvent::new(code, KeyModifiers::NONE));
            }
        }
        app.handle_tui_message(rx.blocking_recv().unwrap());
        finish_large_preview(&mut app, 110);
        assert_eq!(file_tab_scroll(&app, &path), Some(expected));
    }
}
