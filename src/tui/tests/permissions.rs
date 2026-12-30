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
fn interactive_permissions_outside_review_honors_configured_policy() -> anyhow::Result<()> {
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
        assert_eq!(approval.sandbox, ReadOnly);
    }
    Ok(())
}

#[test]
fn dangerous_codex_sandbox_is_ignored_for_auto_and_honored_for_full_access() -> anyhow::Result<()> {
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
    write_tui_config(&root, r#"{"chats":{"default_mode_approval":"auto"}}"#);
    let mut options = codex_launch_options("inspect");
    options.capture_permissions(&root, Codex, &app.composer)?;
    let (approval, read_only) = options.turn_approval(false);
    assert!(!read_only);
    assert_eq!(approval.requested, Auto);
    assert_eq!(
        approval.effective,
        crate::harness_adapters::EffectiveApproval::ProviderAuto
    );
    assert_eq!(approval.sandbox, CodexSandboxMode::WorkspaceWrite);
    assert!(approval.reason.unwrap().contains("danger_full_access"));

    write_tui_config(
        &root,
        r#"{"chats":{"default_mode_approval":"full_access"}}"#,
    );
    let mut options = codex_launch_options("inspect");
    options.capture_permissions(&root, Codex, &app.composer)?;
    let (approval, read_only) = options.turn_approval(false);
    assert!(!read_only);
    assert_eq!(approval.requested, FullAccess);
    assert_eq!(
        approval.effective,
        crate::harness_adapters::EffectiveApproval::FullAccess
    );
    assert_eq!(approval.sandbox, CodexSandboxMode::DangerFullAccess);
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
    let labels: Vec<&str> = app
        .chat_approval_entries()
        .iter()
        .map(|(label, _)| *label)
        .collect();
    assert_eq!(labels, ["Use chat default", "Auto", "Full Access"]);
    app.choose_chat_approval(0);
    assert_eq!(app.composer.chat_approval, None);
}

#[test]
fn codex_default_full_access_setting_applies_without_trust_grants() -> anyhow::Result<()> {
    let (_tmp, root) = temp_git_root();
    let app = test_app(root.clone());
    write_forgra_config(&root, &profile(Codex, Some(FullAccess)));
    write_tui_config(
        &root,
        r#"{"chats":{"default_mode_approval":"full_access"}}"#,
    );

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

    pinned.chat_approval = None;
    let mut options = codex_launch_options("inspect");
    options.capture_permissions(&root, OpenCode, &pinned)?;
    assert_eq!(options.turn_approval(false).0.requested, FullAccess);
    Ok(())
}

#[test]
fn interactive_permissions_dashboard_rechecks_reused_draft_override() -> anyhow::Result<()> {
    let (_tmp, root) = temp_git_root();
    let (mut app, tx, logs) = test_app_with_channels(root.clone());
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
    // First submission in the reused draft pauses once because the displayed
    // preview changed from Auto to Full Access.
    assert!(app.captured_chat_launches.as_ref().unwrap().is_empty());
    assert_eq!(app.composer.prompt, "inspect");
    assert!(
        app.error_message
            .as_deref()
            .unwrap()
            .contains("Full Access")
    );
    // Confirming again submits directly with Full Access and no trust modal.
    app.handle_key(enter(), &tx, &logs)?;
    let launches = app.captured_chat_launches.as_ref().unwrap();
    assert_eq!(launches.len(), 1);
    assert_eq!(launches[0].turn_approval(false).0.requested, FullAccess);
    Ok(())
}
