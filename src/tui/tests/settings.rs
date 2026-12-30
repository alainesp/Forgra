use super::*;

#[test]
fn form_and_settings_focus_cycle_in_declared_order() {
    assert_eq!(SettingsColumn::Harness.next(), SettingsColumn::Model);
    assert_eq!(SettingsColumn::Model.next(), SettingsColumn::Effort);
    assert_eq!(SettingsColumn::Effort.next(), SettingsColumn::Speed);
    assert_eq!(SettingsColumn::Speed.next(), SettingsColumn::Approval);
    assert_eq!(SettingsColumn::Approval.next(), SettingsColumn::Harness);
    assert_eq!(SettingsColumn::Harness.previous(), SettingsColumn::Approval);
}

#[test]
fn settings_mouse_opens_github_text_rows() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.open_core_tab(MainView::Settings);
    app.handle_settings_key(KeyEvent::new(KeyCode::Char('h'), KeyModifiers::NONE));
    render_to_text(&mut app, 180, 36);
    let remote_hit = main_hit(&app, |kind| {
        matches!(
            kind,
            MainContentHitKind::SettingsAction(SettingsAction::GitRemotePushAfterTaskDelivery)
        )
    });
    let hit = main_hit(&app, |kind| {
        matches!(
            kind,
            MainContentHitKind::SettingsAction(SettingsAction::GitHubRepo)
        )
    });
    assert_eq!(hit.area.x, remote_hit.area.x);
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        hit.area.x - 3,
        hit.area.y,
    ));
    assert_eq!(app.settings.github_index, 3);
    assert!(app.settings.popover.is_none());
    assert!(hit.area.y > remote_hit.area.y);

    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        hit.area.x,
        hit.area.y,
    ));

    assert_eq!(app.settings.github_index, 3);
    assert!(matches!(
        app.settings.popover,
        Some(SettingsPopover::GitHubText {
            field: GitHubSettingsField::Repo,
            ..
        })
    ));
}

#[test]
fn settings_default_mode_approval_picker_persists_choice() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    app.open_core_tab(MainView::Settings);
    let text = render_to_text(&mut app, 180, 36);
    assert!(text.contains("Chats"), "{text}");
    assert!(text.contains("Default mode approval"), "{text}");
    assert!(text.contains("Full Access"), "{text}");

    app.settings.selection = SettingsSelection::Action(SettingsAction::DefaultModeApproval);
    app.handle_settings_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert!(
        matches!(
            app.settings.popover,
            Some(SettingsPopover::ChatDefaultApproval { selected: 1 })
        ),
        "{:?}",
        app.settings.popover
    );
    app.handle_settings_key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE));
    app.handle_settings_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert_eq!(app.chat_default_mode_approval, ApprovalPolicy::Auto);
    assert!(app.settings.popover.is_none());
    let saved: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(tui_config_path(&root)).unwrap()).unwrap();
    assert_eq!(saved["chats"]["default_mode_approval"], "auto");

    // Esc cancels without writing.
    app.settings.selection = SettingsSelection::Action(SettingsAction::DefaultModeApproval);
    app.handle_settings_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    app.handle_settings_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
    app.handle_settings_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
    assert_eq!(app.chat_default_mode_approval, ApprovalPolicy::Auto);
    assert!(app.settings.popover.is_none());
    let saved: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(tui_config_path(&root)).unwrap()).unwrap();
    assert_eq!(saved["chats"]["default_mode_approval"], "auto");

    // Reopening highlights the saved value and Enter saves the new choice.
    app.settings.selection = SettingsSelection::Action(SettingsAction::DefaultModeApproval);
    app.handle_settings_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert!(matches!(
        app.settings.popover,
        Some(SettingsPopover::ChatDefaultApproval { selected: 0 })
    ));
    app.handle_settings_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
    app.handle_settings_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert_eq!(app.chat_default_mode_approval, ApprovalPolicy::FullAccess);
    let saved: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(tui_config_path(&root)).unwrap()).unwrap();
    assert_eq!(saved["chats"]["default_mode_approval"], "full_access");
}

#[test]
fn settings_default_mode_approval_mouse_hint_and_owner_gating() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    app.open_core_tab(MainView::Settings);
    let text = render_to_text(&mut app, 180, 40);
    assert!(text.contains("[Full Access"), "{text}");
    let hit = main_hit(&app, |kind| {
        matches!(
            kind,
            MainContentHitKind::SettingsAction(SettingsAction::DefaultModeApproval)
        )
    });
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        hit.area.x,
        hit.area.y,
    ));
    assert!(matches!(
        app.settings.popover,
        Some(SettingsPopover::ChatDefaultApproval { selected: 1 })
    ));
    let text = render_to_text(&mut app, 180, 40);
    assert!(text.contains("Default mode approval"), "{text}");
    assert!(!text.contains("chat grants/trust"), "{text}");
    let option = popover_hit(&app, |kind| {
        matches!(kind, PopoverHitKind::ChatDefaultApprovalOption(0))
    });
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        option.area.x,
        option.area.y,
    ));
    assert_eq!(app.chat_default_mode_approval, ApprovalPolicy::Auto);
    assert!(app.settings.popover.is_none());
    let saved: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(tui_config_path(&root)).unwrap()).unwrap();
    assert_eq!(saved["chats"]["default_mode_approval"], "auto");

    app.workspace_owner = None;
    app.settings.selection = SettingsSelection::Action(SettingsAction::DefaultModeApproval);
    app.handle_settings_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert!(app.settings.popover.is_none());
    assert!(
        app.error_message
            .as_deref()
            .is_some_and(|message| message.contains("Passive TUI cannot update TUI settings"))
    );
    assert_eq!(app.chat_default_mode_approval, ApprovalPolicy::Auto);
    let saved: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(tui_config_path(&root)).unwrap()).unwrap();
    assert_eq!(saved["chats"]["default_mode_approval"], "auto");
}

#[test]
fn settings_default_mode_approval_failure_preserves_value_and_disk() {
    let (_temp, root) = temp_root();
    write_tui_config(&root, r#"{"chats":{"default_mode_approval":"auto"}}"#);
    let mut app = test_app(root.clone());
    assert_eq!(app.chat_default_mode_approval, ApprovalPolicy::Auto);
    let path = tui_config_path(&root);
    let original = fs::read(&path).unwrap();
    let fault_path = path.clone();
    let _fault = set_before_persist_fault_hook(move |persist_path| {
        if persist_path == fault_path.as_std_path() {
            anyhow::bail!("injected TUI config failure");
        }
        Ok(())
    });
    app.settings.selection = SettingsSelection::Action(SettingsAction::DefaultModeApproval);
    app.handle_settings_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    app.handle_settings_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
    app.handle_settings_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert!(app.settings.popover.is_none());
    assert_eq!(app.chat_default_mode_approval, ApprovalPolicy::Auto);
    assert!(
        app.error_message
            .as_deref()
            .is_some_and(|message| message.contains("injected TUI config failure"))
    );
    assert_eq!(fs::read(&path).unwrap(), original);
}

#[test]
fn settings_default_mode_approval_change_clears_preview_cache_and_displayed_snapshot() {
    let (_tmp, root) = temp_git_root();
    write_tui_config(&root, r#"{"chats":{"default_mode_approval":"auto"}}"#);
    let (mut app, _app_tx, _log_tx) = test_app_with_channels(root);
    app.open_chat_draft(InteractiveHarness::Codex, InteractivePreset::Default, 0);
    app.seed_permission_preview(InteractiveHarness::Codex, InteractivePreset::Default);
    let preview = app.permission_preview(InteractiveHarness::Codex, InteractivePreset::Default);
    app.composer.displayed_permissions = preview.displayed;
    assert!(app.composer.displayed_permissions.is_some());

    app.settings.selection = SettingsSelection::Action(SettingsAction::DefaultModeApproval);
    app.handle_settings_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert!(matches!(
        app.settings.popover,
        Some(SettingsPopover::ChatDefaultApproval { selected: 0 })
    ));
    app.handle_settings_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
    app.handle_settings_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert_eq!(app.chat_default_mode_approval, ApprovalPolicy::FullAccess);
    assert!(app.composer.displayed_permissions.is_none());

    app.seed_permission_preview(InteractiveHarness::Codex, InteractivePreset::Default);
    let preview = app.permission_preview(InteractiveHarness::Codex, InteractivePreset::Default);
    assert_eq!(preview.label, "Full Access");
    assert_eq!(preview.detail, None);
}

#[test]
fn settings_subtasks_without_saved_threshold_displays_disabled_and_saves_choice() {
    use crate::harness_config::RefactorMinimum;

    // No .forgra/config.json exists: the missing subtasks threshold resolves
    // to Disabled in Settings instead of the former 9+ default.
    let (_temp, root) = temp_root();
    assert!(!forgra_config_path(&root).exists());
    let mut app = test_app(root.clone());
    assert_eq!(
        app.forgra_config.subtasks.minimum_difficulty,
        RefactorMinimum::Disabled
    );
    app.open_core_tab(MainView::Settings);
    let text = render_to_text(&mut app, 180, 44);
    assert!(text.contains("Minimum auto-subtask difficulty"), "{text}");
    assert!(
        text.contains("Disables automatic subtask execution."),
        "{text}"
    );

    // Explicitly choosing 9+ in the picker saves and displays that choice.
    app.settings.selection =
        SettingsSelection::Action(SettingsAction::MinimumAutoSubtaskDifficulty);
    app.handle_settings_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert!(
        matches!(
            app.settings.popover,
            Some(SettingsPopover::MinimumDifficulty { selected: 4, .. })
        ),
        "{:?}",
        app.settings.popover
    );
    app.handle_settings_key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE));
    app.handle_settings_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert_eq!(
        app.forgra_config.subtasks.minimum_difficulty,
        RefactorMinimum::XHigh
    );
    let saved: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(forgra_config_path(&root)).unwrap()).unwrap();
    assert_eq!(saved["subtasks"]["minimum_difficulty"], "xhigh");
    let text = render_to_text(&mut app, 180, 44);
    assert!(
        text.contains("Automatically runs subtasks only on 9+ Auto Plans."),
        "{text}"
    );
}

#[tokio::test]
async fn removed_settings_shortcuts_do_not_trigger_actions() {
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
    let mut app = test_app(root.clone());
    app.open_core_tab(MainView::Settings);
    let text = render_to_text(&mut app, 180, 44);
    assert!(!text.contains("Trust [t]"), "{text}");
    assert!(!text.contains("Full Access (ignored)"), "{text}");
    let (tx, _) = test_channels();
    app.status_message = Some("unchanged".into());
    for code in [
        KeyCode::Char('a'),
        KeyCode::Char('t'),
        KeyCode::F(6),
        KeyCode::F(7),
    ] {
        app.handle_settings_key_with_tx(KeyEvent::new(code, KeyModifiers::NONE), &tx);
        assert!(app.opencode_view.is_none(), "{code:?}");
        assert!(app.settings.popover.is_none(), "{code:?}");
        assert!(!app.model_catalog_pending, "{code:?}");
        assert_eq!(app.status_message.as_deref(), Some("unchanged"), "{code:?}");
        assert_eq!(app.error_message, None, "{code:?}");
    }
}
