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

#[test]
fn interactive_permissions_dashboard_rechecks_reused_draft_override() -> anyhow::Result<()> {
    let (_tmp, root) = temp_git_root();
    let (mut app, tx, logs) = test_app_with_channels(root);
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
