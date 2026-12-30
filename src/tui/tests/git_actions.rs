use super::*;
use crate::test_support::init_git_repo;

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
        status.groups.conflicts,
        [GitChangeEntry::new(GitFileStatus::Conflict, "conflict.rs")]
    );

    let lines = git_panel_rows(&status)
        .iter()
        .map(GitPanelRow::text)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(lines.contains("Staged"));
    assert!(lines.contains("Unstaged"));
    assert!(lines.contains("Untracked"));
    assert!(!lines.contains("Renamed"));
    assert!(!lines.contains("Deleted"));
    assert_eq!(status.groups.changed_count(), 5);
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
    assert!(status.groups.staged.iter().any(|entry| {
        entry.path == "new name with space.txt"
            && entry.old_path.as_deref() == Some("old name with space.txt")
    }));

    let lines = git_panel_rows(&status)
        .iter()
        .map(GitPanelRow::text)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(lines.contains("file with space.txt"));
    assert!(lines.contains("old name with space.txt -> new name with space.txt"));
    assert!(lines.contains("literal -> marker.txt"));
    assert!(lines.contains("tab\\tpath.txt"));
    assert!(lines.contains("line\\npath.txt"));
    assert!(lines.contains("unit\\x1fseparator.txt"));
}

#[test]
fn git_stash_list_parses_refs_and_subjects() {
    let stashes = parse_git_stash_list(concat!(
        "abc\x1fstash@{0}\x1fWIP on main: first\n",
        "def\x1fstash@{12}\x1fon feature: second\n",
        "abc\x1fnot-a-stash\x1fignored\n",
    ));

    assert_eq!(
        stashes,
        vec![
            GitStashEntry {
                oid: "abc".to_owned(),
                reference: "stash@{0}".to_owned(),
                index: 0,
                subject: "WIP on main: first".to_owned(),
            },
            GitStashEntry {
                oid: "def".to_owned(),
                reference: "stash@{12}".to_owned(),
                index: 12,
                subject: "on feature: second".to_owned(),
            },
        ]
    );
}

#[test]
fn git_history_parses_refs_and_graph_prefixes() {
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
        &BTreeMap::from([
            ("a".repeat(40), GitHistoryCommitStatus::LocalOnly),
            ("b".repeat(40), GitHistoryCommitStatus::UpstreamOnly),
        ]),
    );

    assert_eq!(commits.len(), 2);
    assert_eq!(commits[0].status, GitHistoryCommitStatus::LocalOnly);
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
    assert!(
        commits[1]
            .refs
            .iter()
            .any(|reference| reference.kind == GitHistoryRefKind::Remote)
    );
    assert_eq!(commits[1].status, GitHistoryCommitStatus::UpstreamOnly);
    assert!(parse_git_history_refs("").is_empty());
    // Decorated-log lines carry refs in-band without a refs map.
    let decorated = parse_git_history_log(
        "* \x1faaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\x1faaaaaaa\x1fHEAD -> refs/heads/main, refs/remotes/origin/main, tag: refs/tags/v1\x1fmain subject\n",
        &BTreeMap::new(),
        &BTreeMap::new(),
    );
    assert_eq!(
        decorated[0]
            .refs
            .iter()
            .map(|reference| (&reference.name, reference.kind))
            .collect::<Vec<_>>(),
        vec![
            (&"main".to_owned(), GitHistoryRefKind::Local),
            (&"origin/main".to_owned(), GitHistoryRefKind::Remote),
            (&"v1".to_owned(), GitHistoryRefKind::Tag),
        ]
    );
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

    let history = try_load_git_history_with_upstream(&root, None, None).unwrap();

    assert!(history.error.is_none());
    assert!(history.commits.is_empty());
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
