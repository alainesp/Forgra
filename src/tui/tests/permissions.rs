use super::*;
use ApprovalPolicy::{Auto, FullAccess};
use CodexSandboxMode::ReadOnly;
use InteractiveHarness::{Antigravity, Codex, OpenCode};
use InteractivePreset::{Default, Review};

fn profile(provider: InteractiveHarness, policy: Option<ApprovalPolicy>) -> String {
    let mut settings = json!({"harness": provider.harness_kind()});
    if let Some(policy) = policy {
        settings["approval_policy"] = json!(policy);
    }
    json!({
        "roles": {"implement_medium": "work", "plan": "work", "review_high": "work"},
        "harness_profiles": {"work": settings}
    })
    .to_string()
}

#[test]
fn interactive_permissions_outside_review_retains_both_restrictions() -> anyhow::Result<()> {
    let (_temp, root) = temp_root();
    let app = test_app(root.clone());
    write_forgra_config(&root, &profile(Antigravity, Some(Auto)));
    for provider in [Codex, OpenCode] {
        let mut options = codex_launch_options("inspect");
        options.preset = Review;
        options.capture_permissions(&root, provider, &app.composer)?;
        let (approval, read_only) = options.turn_approval(false);
        assert!(read_only);
        assert_eq!(approval.requested, Auto);
        assert_eq!(
            approval.effective,
            crate::harness_adapters::EffectiveApproval::LocalAuto
        );
        assert_eq!(approval.sandbox, ReadOnly);
        let reason = approval.reason.unwrap();
        assert!(reason.contains("local Auto") && reason.contains("Outside Git"));
    }
    Ok(())
}

#[test]
fn untrusted_dangerous_codex_auto_resolves_to_local_auto() -> anyhow::Result<()> {
    let (_temp, root) = temp_root();
    let app = test_app(root.clone());
    write_forgra_config(
        &root,
        r#"{
            "roles": {"implement_medium": "work"},
            "harness_profiles": {
                "work": {
                    "harness": "codex",
                    "approval_policy": "auto",
                    "codex_sandbox": "danger_full_access"
                }
            }
        }"#,
    );
    // Default approval comes from the Chats setting now, so select Auto
    // there while the profile still contributes its danger sandbox.
    write_tui_config(&root, r#"{"chats":{"default_mode_approval":"auto"}}"#);
    let mut options = codex_launch_options("inspect");
    options.capture_permissions(&root, Codex, &app.composer)?;
    let (approval, read_only) = options.turn_approval(false);
    assert!(!read_only);
    assert_eq!(approval.requested, Auto);
    assert_eq!(
        approval.effective,
        crate::harness_adapters::EffectiveApproval::LocalAuto
    );
    assert_eq!(approval.sandbox, CodexSandboxMode::WorkspaceWrite);
    assert!(approval.reason.unwrap().contains("danger_full_access"));
    Ok(())
}

fn enter() -> KeyEvent {
    KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)
}

fn requested_approval(
    root: &Utf8Path,
    preset: InteractivePreset,
    provider: InteractiveHarness,
    app: &TuiApp,
) -> anyhow::Result<ApprovalPolicy> {
    let mut options = codex_launch_options("inspect");
    options.preset = preset;
    options.capture_permissions(root, provider, &app.composer)?;
    Ok(options.turn_approval(false).0.requested)
}

#[test]
fn default_unpinned_follows_chats_setting_not_profile() -> anyhow::Result<()> {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    write_forgra_config(&root, &profile(Codex, Some(FullAccess)));
    write_tui_config(&root, r#"{"chats":{"default_mode_approval":"auto"}}"#);
    // The setting wins over the Implement 4-6 profile approval.
    assert_eq!(requested_approval(&root, Default, Codex, &app)?, Auto);

    write_tui_config(
        &root,
        r#"{"chats":{"default_mode_approval":"full_access"}}"#,
    );
    assert_eq!(requested_approval(&root, Default, Codex, &app)?, FullAccess);

    // An absent setting resolves to Full Access even when the profile is Auto.
    write_forgra_config(&root, &profile(Codex, Some(Auto)));
    let _ = fs::remove_file(tui_config_path(&root));
    assert_eq!(requested_approval(&root, Default, Codex, &app)?, FullAccess);

    // An explicit pin overrides the setting.
    app.composer.chat_approval = Some(Auto);
    assert_eq!(requested_approval(&root, Default, Codex, &app)?, Auto);
    Ok(())
}

#[test]
fn plan_and_review_keep_profile_approval() -> anyhow::Result<()> {
    let (_temp, root) = temp_root();
    let app = test_app(root.clone());
    write_forgra_config(&root, &profile(Codex, Some(Auto)));
    write_tui_config(
        &root,
        r#"{"chats":{"default_mode_approval":"full_access"}}"#,
    );
    assert_eq!(
        requested_approval(&root, InteractivePreset::Plan, Codex, &app)?,
        Auto
    );
    assert_eq!(requested_approval(&root, Review, Codex, &app)?, Auto);
    Ok(())
}

#[test]
fn invalid_tui_config_blocks_unpinned_default() {
    let (_temp, root) = temp_root();
    let app = test_app(root.clone());
    write_forgra_config(&root, &profile(Codex, Some(Auto)));
    write_tui_config(&root, r#"{"chats":{"default_mode_approval":"fast"}}"#);
    let mut options = codex_launch_options("inspect");
    let error = options
        .capture_permissions(&root, Codex, &app.composer)
        .unwrap_err();
    assert!(format!("{error:#}").contains("tui.json"), "{error:#}");
}

#[test]
fn chat_approval_picker_offers_use_chat_default_and_clears_pins() {
    let (_tmp, root) = temp_git_root();
    let (mut app, _tx, _logs) = test_app_with_channels(root);
    app.open_chat_draft(Codex, Default, 0);
    let labels: Vec<&str> = app
        .chat_approval_entries()
        .iter()
        .map(|(label, _)| *label)
        .collect();
    assert_eq!(labels, ["Use chat default", "Auto", "Full Access"]);

    app.composer.interactive_harness = OpenCode;
    app.composer.chat_approval = Some(Auto);
    app.composer.opencode_approval = Some(FullAccess);
    let labels: Vec<&str> = app
        .chat_approval_entries()
        .iter()
        .map(|(label, _)| *label)
        .collect();
    assert_eq!(
        labels,
        [
            "Use chat default",
            "Auto",
            "Full Access",
            "Forget Full Access for this agent"
        ]
    );
    app.choose_chat_approval(0);
    assert_eq!(app.composer.chat_approval, None);
    assert_eq!(app.composer.opencode_approval, None);
}

#[test]
fn codex_default_full_access_setting_requires_chat_grant_not_profile_trust() -> anyhow::Result<()> {
    let (_tmp, root) = temp_git_root();
    let app = test_app(root.clone());
    write_forgra_config(&root, &profile(Codex, Some(FullAccess)));
    write_tui_config(
        &root,
        r#"{"chats":{"default_mode_approval":"full_access"}}"#,
    );
    let config = crate::runtime_config::load_validated_forgra_config(&root)?;
    crate::codex_trust::trust_codex_profile(&root, &config, "work")?;

    let mut options = codex_launch_options("inspect");
    options.capture_permissions(&root, Codex, &app.composer)?;
    let (approval, _) = options.turn_approval(false);
    assert_eq!(approval.requested, FullAccess);
    assert_eq!(
        approval.effective,
        crate::harness_adapters::EffectiveApproval::LocalAuto
    );
    assert!(
        approval
            .reason
            .as_deref()
            .is_some_and(|reason| reason.contains("chat-full-access")),
        "{:?}",
        approval.reason
    );

    crate::codex_trust::update_codex_scope(
        &root,
        &config,
        crate::codex_trust::CodexTrustAction::Grant,
        crate::codex_trust::CodexTrustScope::ChatFullAccess,
    )?;
    let mut options = codex_launch_options("inspect");
    options.capture_permissions(&root, Codex, &app.composer)?;
    let (approval, _) = options.turn_approval(false);
    assert_eq!(approval.requested, FullAccess);
    assert_eq!(
        approval.effective,
        crate::harness_adapters::EffectiveApproval::FullAccess
    );
    Ok(())
}

#[test]
fn opencode_chat_override_priority_and_setting_fallback() -> anyhow::Result<()> {
    let (_tmp, root) = temp_git_root();
    let app = test_app(root.clone());
    write_forgra_config(&root, &profile(OpenCode, Some(Auto)));
    write_tui_config(
        &root,
        r#"{"chats":{"default_mode_approval":"full_access"}}"#,
    );

    let mut options = codex_launch_options("inspect");
    options.capture_permissions(&root, OpenCode, &app.composer)?;
    assert_eq!(options.turn_approval(false).0.requested, FullAccess);

    let mut pinned = app.composer.clone();
    pinned.chat_approval = Some(Auto);
    let mut options = codex_launch_options("inspect");
    options.capture_permissions(&root, OpenCode, &pinned)?;
    assert_eq!(options.turn_approval(false).0.requested, Auto);

    pinned.chat_approval = Some(FullAccess);
    pinned.opencode_approval = Some(Auto);
    let mut options = codex_launch_options("inspect");
    options.capture_permissions(&root, OpenCode, &pinned)?;
    assert_eq!(options.turn_approval(false).0.requested, Auto);

    pinned.chat_approval = None;
    pinned.opencode_approval = None;
    let mut options = codex_launch_options("inspect");
    options.capture_permissions(&root, OpenCode, &pinned)?;
    assert_eq!(options.turn_approval(false).0.requested, FullAccess);
    Ok(())
}

#[test]
fn interactive_permissions_dashboard_rechecks_reused_draft_override() -> anyhow::Result<()> {
    let (_tmp, root) = temp_git_root();
    let (mut app, tx, logs) = test_app_with_channels(root.clone());
    // Keep the dashboard preview on Auto from the Chats setting while the
    // reused draft carries the explicit Full Access pin below.
    write_tui_config(&root, r#"{"chats":{"default_mode_approval":"auto"}}"#);
    app.captured_chat_launches = Some(vec![]);
    let dashboard = app.active_pane_tab_id().unwrap();
    app.open_chat_draft(Codex, Default, 0);
    let draft = app.active_pane_tab_id();
    app.composer.chat_approval = Some(FullAccess);
    app.activate_tab_by_id(dashboard);
    app.focus_pane = FocusPane::Composer;
    app.composer.set_prompt("/codex inspect".into());
    app.seed_permission_preview(Codex, Default);
    assert!(composer_header_line_text(&mut app, 220, 35).contains("Auto"));
    app.handle_key(enter(), &tx, &logs)?;
    assert_eq!(app.active_pane_tab_id(), draft);
    app.handle_key(enter(), &tx, &logs)?;
    assert!(app.captured_chat_launches.as_ref().unwrap().is_empty());
    assert_eq!(app.composer.prompt, "inspect");
    assert!(
        app.error_message
            .as_deref()
            .unwrap()
            .contains("Full Access")
    );
    Ok(())
}
