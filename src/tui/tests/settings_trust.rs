use super::*;
use crate::harness_config::{load_forgra_config, profile_for_role_or_default};

const ROLE: HarnessRole = HarnessRole::WorkflowPlan;

fn settings(root: &Utf8Path) -> TuiApp {
    let mut app = test_app(root.to_owned());
    app.open_core_tab(MainView::Settings);
    app.settings.selection = SettingsSelection::Role(
        settings_roles()
            .iter()
            .position(|r| r.role == ROLE)
            .unwrap(),
    );
    app.settings.selected_column = SettingsColumn::Harness;
    app
}

fn select(app: &mut TuiApp, target: HarnessKind, click: bool) {
    let profile = app.effective_role_profile(ROLE);
    let selected = app
        .harness_picker_entries(profile.harness)
        .iter()
        .position(|h| *h == target)
        .unwrap();
    app.settings.popover = Some(SettingsPopover::Harness { selected });
    {
        let _guard = super::super::guarded_fs::forbid_io();
        for _ in 0..2 {
            let text = render_to_text(app, 140, 44);
            let full = profile.approval_policy == Some(ApprovalPolicy::FullAccess);
            for label in [
                "OpenCode · Trust Full Access",
                "Codex · Trust Full Access",
                "repository config and plugins",
            ] {
                assert_eq!(text.contains(label), full, "{text}");
            }
        }
    }
    if click {
        let hit = popover_hit(
            app,
            |kind| matches!(kind, PopoverHitKind::SettingsHarnessEntry(i) if *i == selected),
        );
        app.handle_mouse_event(mouse(
            MouseEventKind::Down(MouseButton::Left),
            hit.area.x,
            hit.area.y,
        ));
    } else {
        app.handle_settings_popover_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    }
}

fn gated(root: &Utf8Path) -> HarnessProfile {
    let (config, warning) = load_forgra_config(root);
    assert_eq!(warning, None);
    let (config, _) = crate::codex_trust::gate_repo_codex_config(root, config).unwrap();
    let (config, _) = crate::opencode_trust::gate_repo_opencode_config(root, config).unwrap();
    profile_for_role_or_default(&config, ROLE)
}

fn setup(root: &Utf8Path) {
    write_forgra_config(
        root,
        r#"{"harness_profiles":{"work":{"harness":"codex","approval_policy":"full_access"}},"roles":{"plan":"work"}}"#,
    );
}

#[test]
fn provider_requires_visible_consent_and_an_open_picker() {
    for (width, target, cancel) in [
        (24, HarnessKind::Codex, false),
        (44, HarnessKind::OpenCode, false),
        (140, HarnessKind::OpenCode, true),
    ] {
        for click in [false, true] {
            let (_temp, root) = temp_git_root();
            setup(&root);
            let mut app = settings(&root);
            let selected = app
                .harness_picker_entries(HarnessKind::Codex)
                .iter()
                .position(|h| *h == target)
                .unwrap();
            app.settings.popover = Some(SettingsPopover::Harness { selected });
            let text = render_to_text(&mut app, width, 44);
            assert_eq!(text.contains("repository config and plugins"), cancel);
            if cancel {
                app.handle_settings_popover_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
            }
            if click {
                let hit = popover_hit(
                    &app,
                    |kind| matches!(kind, PopoverHitKind::SettingsHarnessEntry(i) if *i == selected),
                );
                app.handle_mouse_event(mouse(
                    MouseEventKind::Down(MouseButton::Left),
                    hit.area.x,
                    hit.area.y,
                ));
            } else {
                app.handle_settings_popover_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
            }
            assert!(!crate::opencode_trust::repo_is_trusted(&root));
            assert_ne!(
                gated(&root).approval_policy,
                Some(ApprovalPolicy::FullAccess)
            );
            select(&mut app, target, click);
            assert_eq!(
                gated(&root).approval_policy,
                Some(ApprovalPolicy::FullAccess)
            );
        }
    }
}

#[test]
fn split_cannot_reuse_a_deleted_profiles_grant() {
    for harness in [HarnessKind::Codex, HarnessKind::OpenCode] {
        let (_temp, root) = temp_git_root();
        let shared = r#"{"harness_profiles":{"work":{"harness":"codex","approval_policy":"full_access"}},"roles":{"plan":"work","git":"work"}}"#
            .replace("codex", &harness.display_name().to_lowercase());
        write_forgra_config(&root, &shared);
        {
            let mut app = settings(&root);
            select(&mut app, harness, false);
            assert_eq!(
                gated(&root).approval_policy,
                Some(ApprovalPolicy::FullAccess)
            );
        }
        write_forgra_config(&root, &shared);
        let mut app = settings(&root);
        let mut profile = app.effective_role_profile(ROLE);
        profile.effort = Some("high".into());
        app.save_role_profile(ROLE, profile, TrustIntent::Preserve);
        assert_eq!(app.error_message, None);
        assert_eq!(gated(&root).effort.as_deref(), Some("high"));
        assert_ne!(
            gated(&root).approval_policy,
            Some(ApprovalPolicy::FullAccess)
        );
    }
}

#[test]
fn unlabeled_provider_cannot_authorize_after_refresh() {
    for click in [false, true] {
        let (_temp, root) = temp_git_root();
        setup(&root);
        let mut app = settings(&root);
        let full = app.forgra_config.clone();
        app.forgra_config
            .harness_profiles
            .get_mut("work")
            .unwrap()
            .approval_policy = Some(ApprovalPolicy::AskUser);
        let selected = app
            .harness_picker_entries(HarnessKind::Codex)
            .iter()
            .position(|h| *h == HarnessKind::OpenCode)
            .unwrap();
        app.settings.popover = Some(SettingsPopover::Harness { selected });
        assert!(!render_to_text(&mut app, 140, 44).contains("Trust Full Access"));
        app.forgra_config = full;
        if click {
            let hit = popover_hit(
                &app,
                |kind| matches!(kind, PopoverHitKind::SettingsHarnessEntry(i) if *i == selected),
            );
            app.handle_mouse_event(mouse(
                MouseEventKind::Down(MouseButton::Left),
                hit.area.x,
                hit.area.y,
            ));
        } else {
            app.handle_settings_popover_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        }
        assert_eq!(gated(&root).harness, HarnessKind::Codex);
        assert!(!crate::opencode_trust::repo_is_trusted(&root));
    }
}

fn agent_dialog(app: &mut TuiApp) {
    app.opencode_view = Some(crate::tui::opencode::View::AgentApproval {
        role: ROLE,
        agent: Some("missing-ID".into()),
        unverified: true,
        selected: 2,
        rows: Rect::default(),
    });
    render_to_text(app, 120, 40);
}

#[test]
fn ask_revokes_original_grant_even_when_codex_cleanup_fails() {
    for shared in [false, true] {
        let (_temp, root) = temp_git_root();
        let original = if shared {
            r#"{"harness_profiles":{"work":{"harness":"opencode","approval_policy":"full_access"}},"roles":{"plan":"work","git":"work"}}"#
        } else {
            r#"{"harness_profiles":{"work":{"harness":"opencode","approval_policy":"full_access"}},"roles":{"plan":"work"}}"#
        };
        write_forgra_config(&root, original);
        let mut app = settings(&root);
        crate::opencode_trust::trust_opencode_full_access(&root, &app.forgra_config, "work")
            .unwrap();
        assert_eq!(
            gated(&root).approval_policy,
            Some(ApprovalPolicy::FullAccess)
        );
        let path = crate::codex_trust::trust_path_for_repo(&root).unwrap();
        if !shared {
            fs::create_dir_all(&path).unwrap();
        }
        agent_dialog(&mut app);
        app.handle_mouse_event(mouse(MouseEventKind::Down(MouseButton::Left), 15, 7));
        assert_eq!(app.error_message.is_some(), !shared);
        if !shared {
            fs::remove_dir(path).unwrap();
        }
        assert_eq!(gated(&root).approval_policy, Some(ApprovalPolicy::AskUser));
        write_forgra_config(&root, original);
        assert_ne!(
            gated(&root).approval_policy,
            Some(ApprovalPolicy::FullAccess)
        );
    }
}

#[test]
fn agent_confirmation_requires_visible_details_and_handles_stale_clicks() {
    let (_temp, root) = temp_git_root();
    setup(&root);
    let mut app = settings(&root);
    select(&mut app, HarnessKind::OpenCode, false);
    let before = gated(&root);
    let (tx, log) = test_channels();
    for (width, height) in [(24, 40), (120, 8)] {
        agent_dialog(&mut app);
        let _guard = super::super::guarded_fs::forbid_io();
        for _ in 0..2 {
            assert!(render_to_text(&mut app, width, height).contains("Resize"));
        }
        app.handle_mouse_event(mouse(
            MouseEventKind::Down(MouseButton::Left),
            width / 10 + 1,
            height / 8 + 1,
        ));
        for code in [KeyCode::Down, KeyCode::Enter] {
            app.handle_key(KeyEvent::new(code, KeyModifiers::NONE), &tx, &log)
                .unwrap();
        }
        assert!(app.opencode_view.is_some());
    }
    for row in [6, 7] {
        agent_dialog(&mut app);
        app.forgra_config
            .harness_profiles
            .get_mut("work")
            .unwrap()
            .approval_policy = Some(ApprovalPolicy::AskUser);
        assert!(
            !app.handle_mouse_event_with_channels(
                mouse(MouseEventKind::Down(MouseButton::Left), 15, row),
                &tx,
                &log,
            )
            .unwrap()
        );
        assert!(
            app.error_message
                .as_deref()
                .unwrap()
                .contains("Role changed")
        );
        app.forgra_config = load_forgra_config(&root).0;
    }
    assert_eq!(before, gated(&root));
}

#[test]
fn provider_round_trip() {
    use HarnessKind::{Antigravity, Codex, OpenCode};
    let (_temp, root) = temp_git_root();
    setup(&root);
    for (index, target) in [
        Codex,
        OpenCode,
        Antigravity,
        Codex,
        Antigravity,
        OpenCode,
        Codex,
    ]
    .into_iter()
    .enumerate()
    {
        let mut app = settings(&root);
        select(&mut app, target, index % 2 == 1);
        assert_eq!(app.error_message, None);
        drop(app);
        let mut reopened = settings(&root);
        let text = render_to_text(&mut reopened, 140, 44);
        assert!(
            text.contains("Full Access") && !text.contains("(ignored)"),
            "{text}"
        );
        let p = gated(&root);
        assert_eq!(p.harness, target);
        assert_eq!(p.approval_policy, Some(ApprovalPolicy::FullAccess));
        if target == OpenCode {
            assert!(crate::opencode_trust::repo_is_trusted(&root));
        }
    }
}

#[test]
fn failed_trust_can_be_repaired() {
    let (_temp, root) = temp_git_root();
    setup(&root);
    let mut app = settings(&root);
    let path = crate::opencode_trust::trust_path_for_repo(&root).unwrap();
    fs::create_dir_all(&path).unwrap();
    select(&mut app, HarnessKind::OpenCode, false);
    assert_eq!(
        app.effective_role_profile(ROLE).harness,
        HarnessKind::OpenCode
    );
    assert!(
        app.error_message
            .as_deref()
            .unwrap()
            .contains("trust update failed")
    );
    assert!(render_to_text(&mut app, 140, 44).contains("Full Access (ignored)"));
    fs::remove_dir(path).unwrap();
    select(&mut app, HarnessKind::OpenCode, true);
    assert_eq!(app.error_message, None);
    assert_eq!(
        gated(&root).approval_policy,
        Some(ApprovalPolicy::FullAccess)
    );
}

#[test]
fn split_and_passive_edits() {
    let (_temp, root) = temp_git_root();
    write_forgra_config(
        &root,
        r#"{"harness_profiles":{"work":{"harness":"opencode","approval_policy":"full_access"}},"roles":{"plan":"work","git":"work"}}"#,
    );
    let mut app = settings(&root);
    crate::opencode_trust::trust_opencode_full_access(&root, &app.forgra_config, "work").unwrap();
    let mut passive = settings(&root);
    select(&mut passive, HarnessKind::Codex, false);
    assert_eq!(gated(&root).harness, HarnessKind::OpenCode);
    select(&mut app, HarnessKind::OpenCode, false);
    let evaluation = app.opencode_trust_evaluation.as_ref().unwrap();
    assert!(evaluation.affects_role(HarnessRole::Git));
    assert!(!evaluation.affects_role(ROLE));
    assert_eq!(
        gated(&root).approval_policy,
        Some(ApprovalPolicy::FullAccess)
    );
}

#[test]
fn unrelated_edits_and_other_policies() {
    let (_temp, root) = temp_git_root();
    setup(&root);
    let mut app = settings(&root);
    let mut p = app.effective_role_profile(ROLE);
    p.effort = Some("high".into());
    app.save_role_profile(ROLE, p, TrustIntent::Preserve);
    assert_ne!(
        gated(&root).approval_policy,
        Some(ApprovalPolicy::FullAccess)
    );
    for policy in [
        ApprovalPolicy::Auto,
        ApprovalPolicy::ProviderAuto,
        ApprovalPolicy::AskUser,
    ] {
        let mut p = app.effective_role_profile(ROLE);
        p.approval_policy = Some(policy);
        app.set_role_profile(ROLE, p);
        select(&mut app, HarnessKind::OpenCode, false);
        assert_eq!(gated(&root).approval_policy, Some(policy));
        assert!(!crate::opencode_trust::repo_is_trusted(&root));
    }
}

#[test]
fn agent_confirmation() {
    let (_temp, root) = temp_git_root();
    setup(&root);
    let mut app = settings(&root);
    select(&mut app, HarnessKind::OpenCode, false);
    let (tx, log) = test_channels();
    let key = |app: &mut TuiApp, code| {
        app.handle_key(KeyEvent::new(code, KeyModifiers::NONE), &tx, &log)
            .unwrap();
    };
    let prompt = |app: &mut TuiApp| {
        let _guard = super::super::guarded_fs::forbid_io();
        app.pick_agent(Some(ROLE));
        for c in "missing-ID".chars() {
            render_to_text(app, 120, 40);
            key(app, KeyCode::Char(c));
        }
        app.handle_key(
            KeyEvent::new(KeyCode::Enter, KeyModifiers::CONTROL),
            &tx,
            &log,
        )
        .unwrap();
        for _ in 0..2 {
            let text = render_to_text(app, 120, 40);
            assert!(
                text.contains("Unverified agent: missing-ID") && text.contains("› Cancel"),
                "{text}"
            );
        }
    };
    let before = gated(&root);
    for cancel in [KeyCode::Enter, KeyCode::Esc] {
        prompt(&mut app);
        key(&mut app, cancel);
        assert_eq!(before, gated(&root));
    }
    prompt(&mut app);
    key(&mut app, KeyCode::Up);
    key(&mut app, KeyCode::Up);
    key(&mut app, KeyCode::Enter);
    let profile = gated(&root);
    assert_eq!(profile.opencode_agent.as_deref(), Some("missing-ID"));
    assert_eq!(profile.approval_policy, Some(ApprovalPolicy::FullAccess));
    app.pick_agent(Some(ROLE));
    key(&mut app, KeyCode::Enter);
    render_to_text(&mut app, 120, 40);
    app.handle_mouse_event(mouse(MouseEventKind::Down(MouseButton::Left), 15, 7));
    let profile = gated(&root);
    assert_eq!(profile.opencode_agent, None);
    assert_eq!(profile.approval_policy, Some(ApprovalPolicy::AskUser));
    assert!(!crate::opencode_trust::revoke_opencode_profile_trust(&root, "work").unwrap());
}
