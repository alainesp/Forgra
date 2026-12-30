use super::*;
#[cfg(unix)]
use crate::test_support::commit_all;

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

#[cfg(unix)]
fn git_row_index(app: &TuiApp, matches: impl Fn(&GitPanelRow) -> bool) -> usize {
    app.git_rows().iter().position(matches).expect("git row")
}

#[cfg(unix)]
fn cached_git_paths(root: &Utf8Path) -> Vec<String> {
    let bytes =
        crate::git::run_git_bytes_at(root, ["diff", "--cached", "--name-only", "-z"]).unwrap();
    crate::git::parse_nul_terminated_paths(&bytes)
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
