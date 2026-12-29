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
fn git_status_v2_parses_like_v1() {
    let v1 = b"## main...origin/main [ahead 1]\0MM tracked.txt\0R  new name.txt\0old name.txt\0UU conflict.txt\0?? untracked.txt\0";
    let v2 = b"# branch.oid abc\0# branch.head main\0# branch.upstream origin/main\0# branch.ab +1 -0\0# stash 2\0\
1 MM N... 100644 100644 100644 aaaa bbbb tracked.txt\0\
2 R. N... 100644 100644 100644 aaaa bbbb R100 new name.txt\0old name.txt\0\
u UU N... 100644 100644 100644 100644 aaaa bbbb cccc conflict.txt\0\
? untracked.txt\0";
    let expected = parse_git_status_porcelain_z(v1);
    let actual = parse_git_status_porcelain_v2(v2);
    assert_eq!(actual.groups, expected.groups);
    assert_eq!(actual.branch.as_deref(), Some("main"));
    assert_eq!(actual.upstream.as_deref(), Some("origin/main"));
    assert_eq!((actual.ahead, actual.behind), (1, 0));
    assert_eq!(actual.stash_count, Some(2));
    // Detached head and spaced paths.
    let detached = parse_git_status_porcelain_v2(
        b"# branch.oid abc\0# branch.head (detached)\0? with space.txt\0",
    );
    assert_eq!(detached.branch.as_deref(), Some("HEAD (no branch)"));
    assert_eq!(detached.groups.untracked.len(), 1);
    let v1_detached = parse_git_status_porcelain_z(b"## HEAD (no branch)\0?? with space.txt\0");
    assert_eq!(detached.groups, v1_detached.groups);
    assert_eq!(detached.branch, v1_detached.branch);
    // Leading whitespace in a literal pathname is preserved.
    let leading = parse_git_status_porcelain_v2(b"# branch.head main\0?  leading.txt\0");
    assert_eq!(
        leading.groups.untracked[0].path, " leading.txt",
        "{:?}",
        leading.groups.untracked
    );
}

#[test]
fn idle_needs_spawn_no_git_work_and_status_loads_once() {
    let (_temp, root) = temp_git_root();
    let mut app = test_app(root.clone());
    let now = Instant::now();
    app.git_status_checked_at = Some(now);
    app.git_history_checked_at = Some(now);
    app.config_checked_at = Some(now);
    app.skills_checked_at = Some(now);
    app.worktree_sizes_checked_at = Some(now);
    app.git_status_dirty = false;
    app.git_history_dirty = false;
    app.git_panel_focus = GitPanelFocus::Status;
    app.history_loaded = true;
    app.side_panel_visible = false;
    let needs = app.project_refresh_needs(now, false);
    assert!(
        !needs.status && !needs.history && !needs.config && !needs.skills,
        "status={} history={} config={} skills={} focused={}",
        needs.status,
        needs.history,
        needs.config,
        needs.skills,
        app.terminal_focused
    );
    // History is due only while visible and dirty/loaded-stale.
    app.side_panel_visible = true;
    app.active_side_panel = SidePanel::Git;
    app.git_panel_focus = GitPanelFocus::History;
    assert!(!app.project_refresh_needs(now, false).history);
    app.git_history_dirty = true;
    assert!(app.project_refresh_needs(now, false).history);
    // One status command total when there are no stashes, with the stash
    // count reported by that same command.
    let _observer = crate::git::SpawnObserverGuard::start();
    let snapshot = try_load_git_status(&root).unwrap();
    assert_eq!(crate::git::SpawnObserverGuard::count(), 1);
    assert_eq!(
        crate::git::SpawnObserverGuard::count_matching("git status"),
        1
    );
    assert_eq!(snapshot.stash_count, Some(0));
    assert!(snapshot.stashes.is_empty());
    eprintln!(
        "spawn-count idle-status={} history-hidden-needs=none",
        crate::git::SpawnObserverGuard::count()
    );
}

#[test]
fn project_refresh_spawn_budget_by_domain() {
    let (_temp, root) = temp_git_root();
    let app = test_app(root.clone());
    let legacy = ProjectRefreshNeeds {
        status: false,
        stashes: false,
        history: false,
        config: false,
        skills: false,
        worktree_sizes: false,
    };
    let _observer = crate::git::SpawnObserverGuard::start();
    let no_fingerprints = ProjectRefreshFingerprints::default();
    let _snapshot = crate::git::with_git_intent_sync(
        crate::git::GitInvocationIntent::BackgroundInspection,
        || {
            crate::tui::shell::load_project_refresh_snapshot(
                &app.base_dir,
                &app.state_dir,
                app.git_base_dir(),
                &app.explorer.root,
                &app.explorer.expanded,
                app.workflow_target_git_root.as_deref(),
                legacy,
                &no_fingerprints,
            )
        },
    );
    let legacy_labels = crate::git::SpawnObserverGuard::recorded();
    assert!(legacy_labels.is_empty(), "{legacy_labels:?}");
    // The 5-second legacy tick between 30s fallbacks spawns no Git work.
    assert_eq!(
        crate::git::SpawnObserverGuard::count_matching("git status"),
        0,
        "{legacy_labels:?}"
    );
    assert_eq!(
        crate::git::SpawnObserverGuard::count_matching("for-each-ref"),
        0
    );
    assert_eq!(crate::git::SpawnObserverGuard::count_matching("git log"), 0);
    let full = ProjectRefreshNeeds {
        status: true,
        stashes: false,
        history: true,
        config: true,
        skills: true,
        worktree_sizes: false,
    };
    let load_full = |fingerprints: &ProjectRefreshFingerprints| {
        crate::git::with_git_intent_sync(
            crate::git::GitInvocationIntent::BackgroundInspection,
            || {
                crate::tui::shell::load_project_refresh_snapshot(
                    &app.base_dir,
                    &app.state_dir,
                    app.git_base_dir(),
                    &app.explorer.root,
                    &app.explorer.expanded,
                    app.workflow_target_git_root.as_deref(),
                    full,
                    fingerprints,
                )
            },
        )
    };
    let first = load_full(&no_fingerprints);
    assert!(first.forgra_config.is_some());
    assert!(first.skill_names.is_some());
    let full_labels = crate::git::SpawnObserverGuard::recorded();
    eprintln!(
        "spawn-budget legacy-only={} full={full_labels:?}",
        legacy_labels.len()
    );
    // One context resolve, one status (which also reports the zero stash
    // count) and one decorated log for visible history. Status supplies the
    // HEAD oid and upstream so history needs no rev-parse burst.
    assert_eq!(
        crate::git::SpawnObserverGuard::count_matching("git status"),
        1
    );
    assert_eq!(crate::git::SpawnObserverGuard::count_matching("stash"), 0);
    assert_eq!(
        crate::git::SpawnObserverGuard::count_matching("for-each-ref"),
        0
    );
    assert_eq!(crate::git::SpawnObserverGuard::count_matching("git log"), 1);
    assert_eq!(
        crate::git::SpawnObserverGuard::count_matching("rev-parse"),
        1
    );
    assert_eq!(full_labels, ["git rev-parse", "git status", "git log"]);
    // A second probe with unchanged inputs skips config evaluation and
    // skill parsing entirely: no config payload, no skill payloads.
    let fingerprints = ProjectRefreshFingerprints {
        config: first.config_fingerprint.clone(),
        skills: first.skills_fingerprint.clone(),
    };
    assert!(fingerprints.config.is_some() && fingerprints.skills.is_some());
    let second = load_full(&fingerprints);
    assert!(second.forgra_config.is_none());
    assert!(second.skill_names.is_none());
    assert!(second.claude_skills.is_none());
    assert_eq!(second.config_fingerprint, fingerprints.config);
}

#[test]
fn unchanged_config_and_skills_probes_spawn_no_git_with_cached_context() {
    let (_temp, root) = temp_git_root();
    let app = test_app(root);
    let needs = ProjectRefreshNeeds {
        status: false,
        stashes: false,
        history: false,
        config: true,
        skills: true,
        worktree_sizes: false,
    };
    let fingerprints = ProjectRefreshFingerprints {
        config: app.config_fingerprint.clone(),
        skills: app.skills_fingerprint.clone(),
    };
    assert!(fingerprints.config.is_some() && fingerprints.skills.is_some());
    let _observer = crate::git::SpawnObserverGuard::start();
    let snapshot = crate::tui::shell::load_project_refresh_snapshot_with_context(
        &app.base_dir,
        &app.state_dir,
        app.git_base_dir(),
        &app.explorer.root,
        &app.explorer.expanded,
        app.workflow_target_git_root.as_deref(),
        needs,
        &fingerprints,
        app.repo_context.clone(),
        None,
        false,
    );
    assert!(snapshot.forgra_config.is_none());
    assert!(snapshot.skill_names.is_none());
    assert!(snapshot.skills_fingerprint.is_none());
    assert!(snapshot.skills_checked);
    assert_eq!(
        crate::git::SpawnObserverGuard::count(),
        0,
        "{:?}",
        crate::git::SpawnObserverGuard::recorded()
    );
}

#[test]
fn stash_listing_is_separate_from_status_and_skips_zero_count() {
    let (_temp, root) = temp_git_root();
    fs::write(root.join("tracked.txt"), "changed\n").unwrap();
    crate::git::run_git_at(&root, ["stash", "push", "-m", "probe"]).unwrap();
    let _observer = crate::git::SpawnObserverGuard::start();
    let status = try_load_git_status(&root).unwrap();
    assert_eq!(status.stash_count, Some(1));
    assert!(status.stashes.is_empty());
    assert_eq!(
        crate::git::SpawnObserverGuard::count_matching("git status"),
        1
    );
    assert_eq!(crate::git::SpawnObserverGuard::count_matching("stash"), 0);

    let _second = crate::git::SpawnObserverGuard::start();
    let stashes = try_load_git_stashes(&root).unwrap();
    assert_eq!(stashes.len(), 1);
    assert_eq!(crate::git::SpawnObserverGuard::count_matching("stash"), 1);

    crate::git::run_git_at(&root, ["stash", "clear"]).unwrap();
    let _third = crate::git::SpawnObserverGuard::start();
    let clean = try_load_git_status(&root).unwrap();
    assert_eq!(clean.stash_count, Some(0));
    let needs = app_stash_needs_for_visible_panel(&root, &clean);
    assert!(!needs.stashes);
}

fn app_stash_needs_for_visible_panel(
    root: &Utf8Path,
    status: &GitStatusSnapshot,
) -> ProjectRefreshNeeds {
    let mut app = test_app(root.to_owned());
    app.publish_git_status(status.clone());
    app.git_stashes_loaded = true;
    app.git_stashes_dirty = false;
    app.side_panel_visible = true;
    app.active_side_panel = SidePanel::Git;
    app.project_refresh_needs(Instant::now(), false)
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
