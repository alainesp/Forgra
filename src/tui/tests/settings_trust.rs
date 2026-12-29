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

#[tokio::test]
async fn removed_settings_opencode_shortcuts_do_not_trigger_actions() {
    let (_temp, root) = temp_git_root();
    write_forgra_config(
        &root,
        r#"{
            "harness_profiles": {
                "work": {
                    "harness": "opencode",
                    "model": "opencode/deepseek-v4.1-flash-free",
                    "effort": "max",
                    "approval_policy": "full_access",
                    "opencode_agent": "builder"
                }
            },
            "roles": { "plan": "work" }
        }"#,
    );
    let mut app = settings(&root);
    crate::opencode_trust::trust_opencode_full_access(&root, &app.forgra_config, "work").unwrap();
    let before = gated(&root);
    let (tx, _) = test_channels();
    app.status_message = Some("unchanged".into());
    for code in [KeyCode::Char('a'), KeyCode::F(6), KeyCode::F(7)] {
        app.handle_settings_key_with_tx(KeyEvent::new(code, KeyModifiers::NONE), &tx);
        assert!(app.opencode_view.is_none(), "{code:?}");
        assert!(!app.model_catalog_pending, "{code:?}");
        assert_eq!(app.status_message.as_deref(), Some("unchanged"), "{code:?}");
        assert_eq!(app.error_message, None, "{code:?}");
        assert_eq!(gated(&root), before, "{code:?}");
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
fn unified_trust_overlay_navigates_providers_and_confirms_dangerous_grants() {
    let (_temp, root) = temp_git_root();
    setup(&root);
    let mut app = settings(&root);
    let tx = mpsc::unbounded_channel().0;
    app.handle_settings_key_with_tx(KeyEvent::new(KeyCode::Char('t'), KeyModifiers::NONE), &tx);
    let Some(SettingsPopover::Trust {
        providers,
        provider_index,
        ..
    }) = &app.settings.popover
    else {
        panic!("expected unified Trust overlay");
    };
    assert_eq!(*provider_index, 0);
    assert_eq!(
        providers
            .iter()
            .map(|provider| provider.harness)
            .collect::<Vec<_>>(),
        crate::workflows::types::HarnessKind::REAL_HARNESSES
    );
    // Codex repository scope (index 0) grants immediately.
    app.handle_settings_key_with_tx(KeyEvent::new(KeyCode::Char('+'), KeyModifiers::NONE), &tx);
    assert!(app.error_message.is_none(), "{:?}", app.error_message);
    let granted = crate::cli::trust_overlay_report(
        HarnessKind::Codex,
        &root,
        crate::cli::TrustActionKind::Inspect,
        None,
    )
    .unwrap();
    assert!(
        granted
            .scopes
            .iter()
            .any(|scope| scope.scope == "repository" && scope.granted)
    );
    // Switch to Muse (canonical index 3) and select unsandboxed-shell.
    for _ in 0..3 {
        app.handle_settings_key_with_tx(KeyEvent::new(KeyCode::Right, KeyModifiers::NONE), &tx);
    }
    for _ in 0..4 {
        app.handle_settings_key_with_tx(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE), &tx);
    }
    app.handle_settings_key_with_tx(KeyEvent::new(KeyCode::Char('+'), KeyModifiers::NONE), &tx);
    // Dangerous grant waits for confirmation; Esc cancels without writing.
    let Some(SettingsPopover::Trust { pending_scope, .. }) = &app.settings.popover else {
        panic!("overlay closed");
    };
    assert_eq!(pending_scope.as_deref(), Some("unsandboxed-shell"));
    let before = crate::muse_trust::Grants::for_verified_root(&root).unwrap();
    assert!(!before.enabled(crate::muse_trust::Scope::UnsandboxedShell));
    app.handle_settings_key_with_tx(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), &tx);
    app.handle_settings_key_with_tx(KeyEvent::new(KeyCode::Char('+'), KeyModifiers::NONE), &tx);
    app.handle_settings_key_with_tx(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), &tx);
    assert!(app.error_message.is_none(), "{:?}", app.error_message);
    let after = crate::muse_trust::Grants::for_verified_root(&root).unwrap();
    assert!(after.enabled(crate::muse_trust::Scope::UnsandboxedShell));
}
