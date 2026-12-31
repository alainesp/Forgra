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
fn settings_model_questions_picker_persists_choice() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    app.open_core_tab(MainView::Settings);
    let text = render_to_text(&mut app, 180, 40);
    assert!(text.contains("Questions"), "{text}");
    assert!(text.contains("Model questions"), "{text}");
    assert!(text.contains("Wait for user"), "{text}");

    app.settings.selection = SettingsSelection::Action(SettingsAction::ModelQuestions);
    app.handle_settings_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert!(
        matches!(
            app.settings.popover,
            Some(SettingsPopover::ModelQuestions { selected: 0 })
        ),
        "{:?}",
        app.settings.popover
    );
    app.handle_settings_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
    app.handle_settings_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert_eq!(
        app.forgra_config.questions.auto_answer,
        crate::harness_config::ModelQuestionMode::Recommended
    );
    assert_eq!(
        app.status_message.as_deref(),
        Some("model questions set to Use recommended")
    );
    assert!(app.settings.popover.is_none());
    let saved: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(crate::harness_config::config_path(&root)).unwrap(),
    )
    .unwrap();
    assert_eq!(saved["questions"]["auto_answer"], "recommended");

    // Mouse click selects the other option.
    let hit = main_hit(&app, |kind| {
        matches!(
            kind,
            MainContentHitKind::SettingsAction(SettingsAction::ModelQuestions)
        )
    });
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        hit.area.x,
        hit.area.y,
    ));
    assert!(matches!(
        app.settings.popover,
        Some(SettingsPopover::ModelQuestions { selected: 1 })
    ));
    render_to_text(&mut app, 180, 40);
    let option = popover_hit(&app, |kind| {
        matches!(kind, PopoverHitKind::ModelQuestionsOption(0))
    });
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        option.area.x,
        option.area.y,
    ));
    assert_eq!(
        app.forgra_config.questions.auto_answer,
        crate::harness_config::ModelQuestionMode::WaitForUser
    );
    assert_eq!(
        app.status_message.as_deref(),
        Some("model questions set to Wait for user")
    );
}

#[test]
fn settings_dashboard_tasks_picker_cycles_persists_and_renders() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    app.set_side_panel_visible(false);
    app.open_core_tab(MainView::Settings);
    let text = render_to_text(&mut app, 180, 40);
    assert!(text.contains("Tasks"), "{text}");
    assert!(text.contains("Dashboard tasks"), "{text}");
    assert!(text.contains("[Compact"), "{text}");
    assert!(text.contains("Open Agent Progress on click."), "{text}");

    app.settings.selection = SettingsSelection::Action(SettingsAction::DashboardTasks);
    app.handle_settings_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert!(matches!(
        app.settings.popover,
        Some(SettingsPopover::DashboardTasks { selected: 0 })
    ));
    app.handle_settings_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
    assert!(matches!(
        app.settings.popover,
        Some(SettingsPopover::DashboardTasks { selected: 1 })
    ));
    app.handle_settings_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
    assert!(app.settings.popover.is_none());
    assert_eq!(app.dashboard_tasks_mode, DashboardTasksMode::Compact);
    assert!(!tui_config_path(&root).exists());

    // Up/Tab/BackTab wrap in the picker and Enter saves immediately.
    app.handle_settings_key(KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE));
    assert!(matches!(
        app.settings.popover,
        Some(SettingsPopover::DashboardTasks { selected: 0 })
    ));
    app.handle_settings_key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE));
    assert!(matches!(
        app.settings.popover,
        Some(SettingsPopover::DashboardTasks { selected: 1 })
    ));
    app.handle_settings_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
    assert!(matches!(
        app.settings.popover,
        Some(SettingsPopover::DashboardTasks { selected: 0 })
    ));
    app.handle_settings_key(KeyEvent::new(KeyCode::BackTab, KeyModifiers::NONE));
    app.handle_settings_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert!(app.settings.popover.is_none());
    assert_eq!(
        app.dashboard_tasks_mode,
        DashboardTasksMode::ExpandedProgress
    );
    assert_eq!(
        app.status_message.as_deref(),
        Some("dashboard tasks set to Expanded progress")
    );
    let saved: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(tui_config_path(&root)).unwrap()).unwrap();
    assert_eq!(saved["tasks"]["dashboard_tasks"], "expanded_progress");
    let text = render_to_text(&mut app, 180, 40);
    assert!(text.contains("Expanded progress"), "{text}");
    assert!(
        text.contains("Show checklist and subagents inline."),
        "{text}"
    );

    // Left/Right cycle without opening the picker.
    app.settings.selection = SettingsSelection::Action(SettingsAction::DashboardTasks);
    app.handle_settings_key(KeyEvent::new(KeyCode::Left, KeyModifiers::NONE));
    assert_eq!(app.dashboard_tasks_mode, DashboardTasksMode::Compact);
    let saved: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(tui_config_path(&root)).unwrap()).unwrap();
    assert_eq!(saved["tasks"]["dashboard_tasks"], "compact");
    app.handle_settings_key(KeyEvent::new(KeyCode::Right, KeyModifiers::NONE));
    assert_eq!(
        app.dashboard_tasks_mode,
        DashboardTasksMode::ExpandedProgress
    );
    app.handle_settings_key(KeyEvent::new(KeyCode::Char('-'), KeyModifiers::NONE));
    assert_eq!(app.dashboard_tasks_mode, DashboardTasksMode::Compact);
    app.handle_settings_key(KeyEvent::new(KeyCode::Char('+'), KeyModifiers::NONE));
    assert_eq!(
        app.dashboard_tasks_mode,
        DashboardTasksMode::ExpandedProgress
    );

    // Mouse click on the row opens the picker and clicking an option saves.
    let hit = main_hit(&app, |kind| {
        matches!(
            kind,
            MainContentHitKind::SettingsAction(SettingsAction::DashboardTasks)
        )
    });
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        hit.area.x,
        hit.area.y,
    ));
    assert!(matches!(
        app.settings.popover,
        Some(SettingsPopover::DashboardTasks { selected: 1 })
    ));
    let text = render_to_text(&mut app, 180, 40);
    assert!(text.contains("Dashboard tasks"), "{text}");
    assert!(text.contains("Expanded progress"), "{text}");
    assert!(text.contains("Compact"), "{text}");
    let option = popover_hit(&app, |kind| {
        matches!(kind, PopoverHitKind::DashboardTasksOption(0))
    });
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        option.area.x,
        option.area.y,
    ));
    assert_eq!(app.dashboard_tasks_mode, DashboardTasksMode::Compact);
    assert!(app.settings.popover.is_none());
    let saved: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(tui_config_path(&root)).unwrap()).unwrap();
    assert_eq!(saved["tasks"]["dashboard_tasks"], "compact");
}

#[test]
fn settings_dashboard_tasks_failure_and_passive_guard_preserve_value() {
    let (_temp, root) = temp_root();
    write_tui_config(&root, r#"{"tasks":{"dashboard_tasks":"compact"}}"#);
    let mut app = test_app(root.clone());
    assert_eq!(app.dashboard_tasks_mode, DashboardTasksMode::Compact);
    let path = tui_config_path(&root);
    let original = fs::read(&path).unwrap();
    let fault_path = path.clone();
    {
        let _fault = set_before_persist_fault_hook(move |persist_path| {
            if persist_path == fault_path.as_std_path() {
                anyhow::bail!("injected TUI config failure");
            }
            Ok(())
        });
        app.settings.selection = SettingsSelection::Action(SettingsAction::DashboardTasks);
        app.handle_settings_key(KeyEvent::new(KeyCode::Right, KeyModifiers::NONE));
    }
    assert_eq!(app.dashboard_tasks_mode, DashboardTasksMode::Compact);
    assert_eq!(
        app.dashboard_tasks_mode_config,
        Some(DashboardTasksMode::Compact)
    );
    assert!(
        app.error_message
            .as_deref()
            .is_some_and(|message| message.contains("injected TUI config failure"))
    );
    assert_eq!(fs::read(&path).unwrap(), original);

    // Passive windows cannot open the picker or cycle the value.
    app.error_message = None;
    app.workspace_owner = None;
    app.settings.popover = None;
    app.handle_settings_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert!(app.settings.popover.is_none());
    assert!(
        app.error_message
            .as_deref()
            .is_some_and(|message| { message.contains("Passive TUI cannot update TUI settings") })
    );
    app.error_message = None;
    app.handle_settings_key(KeyEvent::new(KeyCode::Right, KeyModifiers::NONE));
    assert_eq!(app.dashboard_tasks_mode, DashboardTasksMode::Compact);
    assert!(
        app.error_message
            .as_deref()
            .is_some_and(|message| { message.contains("Passive TUI cannot update TUI settings") })
    );
    assert_eq!(fs::read(&path).unwrap(), original);
}

#[test]
fn settings_dashboard_tasks_narrow_layout_keeps_picker_brackets_and_arrow() {
    let (_temp, root) = temp_root();
    write_tui_config(
        &root,
        r#"{"tasks":{"dashboard_tasks":"expanded_progress"}}"#,
    );
    let mut app = test_app(root);
    app.set_side_panel_visible(false);
    app.open_core_tab(MainView::Settings);
    app.settings.selection = SettingsSelection::Action(SettingsAction::DashboardTasks);
    for width in [64u16, 72, 90, 140] {
        let text = render_to_text(&mut app, width, 40);
        assert!(text.contains("Dashboard tasks"), "width {width}: {text}");
        assert!(
            text.contains("[Expanded progress ▾]"),
            "width {width}: {text}"
        );
    }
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
fn settings_plan_classification_defaults_enabled_and_toggles_with_persistence() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    app.open_core_tab(MainView::Settings);

    let buffer = render_to_buffer(&mut app, 180, 44);
    let text = buffer_to_text(&buffer);
    assert!(text.contains("Plan classification"), "{text}");
    assert!(
        text.contains("Rates plan difficulty for models, Replan, Refactor, and auto-subtasks."),
        "{text}"
    );
    let (_, classification_y) = text_position(&buffer, "Plan classification").unwrap();
    let (_, replan_y) = text_position(&buffer, "Minimum replan difficulty").unwrap();
    let (_, subtasks_y) = text_position(&buffer, "Minimum auto-subtask difficulty").unwrap();
    assert!(classification_y < replan_y);
    assert!(classification_y < subtasks_y);
    assert!(app.layout.main_content_hits.iter().any(|hit| matches!(
        hit.kind,
        MainContentHitKind::SettingsAction(SettingsAction::PlanClassification)
    )));
    assert!(app.layout.main_content_hits.iter().any(|hit| matches!(
        hit.kind,
        MainContentHitKind::SettingsAction(SettingsAction::MinimumAutoSubtaskDifficulty)
    )));

    app.settings.selection = SettingsSelection::Action(SettingsAction::PlanClassification);
    app.handle_settings_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert!(matches!(
        app.settings.popover,
        Some(SettingsPopover::PlanClassification { selected: 0 })
    ));
    app.handle_settings_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
    app.handle_settings_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
    assert!(app.settings.popover.is_none());
    assert!(app.forgra_config.classification.enabled);
    assert!(
        !forgra_config_path(&root).exists(),
        "cancelled picker must not write configuration"
    );

    app.settings.selection = SettingsSelection::Action(SettingsAction::PlanClassification);
    app.handle_settings_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    app.handle_settings_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
    app.handle_settings_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert!(app.settings.popover.is_none());
    assert!(!app.forgra_config.classification.enabled);
    let saved: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(forgra_config_path(&root)).unwrap()).unwrap();
    assert_eq!(saved["classification"]["enabled"], false);
    assert_eq!(
        app.status_message.as_deref(),
        Some("Plan classification disabled")
    );

    let text = render_to_text(&mut app, 180, 44);
    assert!(text.contains("Disabled"), "{text}");
    assert!(
        text.contains("Skips rating; uses 9–10 fallback and skips auto-subtasks."),
        "{text}"
    );

    app.settings.selection = SettingsSelection::Action(SettingsAction::PlanClassification);
    app.handle_settings_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert!(matches!(
        app.settings.popover,
        Some(SettingsPopover::PlanClassification { selected: 1 })
    ));
    app.handle_settings_key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE));
    app.handle_settings_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert!(app.forgra_config.classification.enabled);
    assert_eq!(
        app.status_message.as_deref(),
        Some("Plan classification enabled")
    );
    let saved: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(forgra_config_path(&root)).unwrap()).unwrap();
    assert_eq!(saved["classification"]["enabled"], true);
}

#[test]
fn settings_disabled_plan_classification_gates_subtasks_and_keeps_other_controls_editable() {
    let (_temp, root) = temp_root();
    write_forgra_config(
        &root,
        r#"{"classification":{"enabled":false},
            "replan":{"minimum_difficulty":"high"},
            "refactor":{"minimum_difficulty":"xhigh"},
            "subtasks":{"minimum_difficulty":"medium"}}"#,
    );
    let mut app = test_app(root.clone());
    app.open_core_tab(MainView::Settings);

    assert!(!app.settings_classification_enabled());
    assert!(app.settings_action_disabled(SettingsAction::MinimumAutoSubtaskDifficulty));
    assert!(!app.settings_action_disabled(SettingsAction::MinimumReplanDifficulty));
    assert!(!app.settings_action_disabled(SettingsAction::MinimumRefactorDifficulty));
    assert_eq!(
        app.forgra_config.subtasks.minimum_difficulty,
        crate::harness_config::RefactorMinimum::Medium
    );

    let buffer = render_to_buffer(&mut app, 180, 44);
    let text = buffer_to_text(&buffer);
    assert!(text.contains("Requires Plan classification."), "{text}");
    assert!(
        text.contains("Runs Replan on all plans (9–10 fallback while classification is disabled)."),
        "{text}"
    );
    assert!(
        text.contains(
            "Runs Refactor on all plans (9–10 fallback while classification is disabled)."
        ),
        "{text}"
    );
    let (subtasks_x, subtasks_y) =
        text_position(&buffer, "Minimum auto-subtask difficulty").unwrap();
    assert_eq!(buffer[(subtasks_x, subtasks_y)].fg, app.palette.muted);
    assert!(!buffer_to_text(&buffer).contains("[4+ ▾]"));
    assert!(
        !app.layout.main_content_hits.iter().any(|hit| matches!(
            hit.kind,
            MainContentHitKind::SettingsAction(SettingsAction::MinimumAutoSubtaskDifficulty)
        )),
        "disabled subtasks row must not register a click target"
    );
    assert!(app.layout.main_content_hits.iter().any(|hit| matches!(
        hit.kind,
        MainContentHitKind::SettingsAction(SettingsAction::MinimumReplanDifficulty)
    )));
    assert!(app.layout.main_content_hits.iter().any(|hit| matches!(
        hit.kind,
        MainContentHitKind::SettingsAction(SettingsAction::MinimumRefactorDifficulty)
    )));

    // Keyboard navigation skips the grayed-out subtasks row.
    app.settings.selection = SettingsSelection::Action(SettingsAction::MinimumReplanDifficulty);
    app.handle_settings_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
    assert_eq!(
        app.settings.selection,
        SettingsSelection::Action(SettingsAction::MinimumRefactorDifficulty)
    );
    app.handle_settings_key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE));
    assert_eq!(
        app.settings.selection,
        SettingsSelection::Action(SettingsAction::MinimumReplanDifficulty)
    );

    // Mouse wheel navigation skips it as well.
    let preference = app.layout.preference_panels[0];
    app.handle_mouse_event(mouse(
        MouseEventKind::ScrollDown,
        preference.x + 1,
        preference.y + 1,
    ));
    assert_eq!(
        app.settings.selection,
        SettingsSelection::Action(SettingsAction::MinimumRefactorDifficulty)
    );

    // Dispatching the disabled row does nothing; replan/refactor remain editable.
    app.settings.selection =
        SettingsSelection::Action(SettingsAction::MinimumAutoSubtaskDifficulty);
    app.handle_settings_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert!(app.settings.popover.is_none());
    app.settings.selection = SettingsSelection::Action(SettingsAction::MinimumReplanDifficulty);
    app.handle_settings_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert!(matches!(
        app.settings.popover,
        Some(SettingsPopover::MinimumDifficulty {
            action: SettingsAction::MinimumReplanDifficulty,
            selected: 2
        })
    ));
    app.handle_settings_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
    app.settings.selection = SettingsSelection::Action(SettingsAction::MinimumRefactorDifficulty);
    app.handle_settings_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert!(matches!(
        app.settings.popover,
        Some(SettingsPopover::MinimumDifficulty {
            action: SettingsAction::MinimumRefactorDifficulty,
            selected: 3
        })
    ));
    app.handle_settings_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));

    // A stale subtasks popover closes instead of rendering or accepting input.
    app.settings.popover = Some(SettingsPopover::MinimumDifficulty {
        action: SettingsAction::MinimumAutoSubtaskDifficulty,
        selected: 1,
    });
    let _ = render_to_buffer(&mut app, 180, 48);
    assert!(app.settings.popover.is_none());
    app.settings.popover = Some(SettingsPopover::MinimumDifficulty {
        action: SettingsAction::MinimumAutoSubtaskDifficulty,
        selected: 1,
    });
    app.handle_settings_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert!(app.settings.popover.is_none());
    assert_eq!(
        app.forgra_config.subtasks.minimum_difficulty,
        crate::harness_config::RefactorMinimum::Medium
    );
    let saved: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(forgra_config_path(&root)).unwrap()).unwrap();
    assert_eq!(saved["subtasks"]["minimum_difficulty"], "medium");

    // The classification role row and Plan Difficulty panel stay available.
    assert!(
        app.layout.main_content_hits.iter().any(|hit| matches!(
            hit.kind,
            MainContentHitKind::SettingsCell {
                role_index,
                ..
            } if settings_roles()[role_index].role == HarnessRole::Classification
        )),
        "classification role row must remain editable"
    );
    render_to_text(&mut app, 180, 44);
    assert!(buffer_to_text(&render_to_buffer(&mut app, 180, 44)).contains("Plan Difficulty"));
}

#[test]
fn settings_plan_classification_mouse_toggle() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    app.open_core_tab(MainView::Settings);
    render_to_text(&mut app, 180, 44);
    let hit = main_hit(&app, |kind| {
        matches!(
            kind,
            MainContentHitKind::SettingsAction(SettingsAction::PlanClassification)
        )
    });
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        hit.area.x,
        hit.area.y,
    ));
    assert!(matches!(
        app.settings.popover,
        Some(SettingsPopover::PlanClassification { selected: 0 })
    ));
    let _ = render_to_buffer(&mut app, 180, 44);
    let option = popover_hit(&app, |kind| {
        matches!(kind, PopoverHitKind::PlanClassificationOption(1))
    });
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        option.area.x,
        option.area.y,
    ));
    assert!(app.settings.popover.is_none());
    assert!(!app.forgra_config.classification.enabled);
    let saved: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(forgra_config_path(&root)).unwrap()).unwrap();
    assert_eq!(saved["classification"]["enabled"], false);
}

#[test]
fn settings_plan_classification_owner_gating_and_failure() {
    let (_passive_temp, passive_root) = temp_root();
    let mut app = test_app(passive_root.clone());
    app.open_core_tab(MainView::Settings);
    app.workspace_owner = None;
    app.settings.selection = SettingsSelection::Action(SettingsAction::PlanClassification);
    app.handle_settings_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert!(app.settings.popover.is_none());
    assert!(
        app.error_message
            .as_deref()
            .is_some_and(|message| message.contains("Passive TUI cannot update TUI settings"))
    );
    assert!(app.forgra_config.classification.enabled);

    let (_temp, root) = temp_root();
    write_forgra_config(&root, r#"{"classification":{"enabled":true}}"#);
    let mut app = test_app(root.clone());
    app.open_core_tab(MainView::Settings);
    let path = forgra_config_path(&root);
    let original = fs::read(&path).unwrap();
    let fault_path = path.clone();
    let _fault = set_before_persist_fault_hook(move |persist_path| {
        if persist_path == fault_path.as_std_path() {
            anyhow::bail!("injected classification failure");
        }
        Ok(())
    });
    app.settings.selection = SettingsSelection::Action(SettingsAction::PlanClassification);
    app.handle_settings_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    app.handle_settings_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
    app.handle_settings_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert!(app.settings.popover.is_none());
    assert!(app.forgra_config.classification.enabled);
    assert!(
        app.error_message
            .as_deref()
            .is_some_and(|message| message.contains("injected classification failure")),
        "{:?}",
        app.error_message
    );
    assert_eq!(fs::read(&path).unwrap(), original);
}

#[test]
fn settings_plan_classification_render_and_navigation_are_disk_free() {
    for enabled in [true, false] {
        let (_temp, root) = temp_root();
        write_forgra_config(
            &root,
            &serde_json::json!({
                "classification": {"enabled": enabled},
                "replan": {"minimum_difficulty": "high"},
                "refactor": {"minimum_difficulty": "high"},
                "subtasks": {"minimum_difficulty": "low"},
            })
            .to_string(),
        );
        let mut app = test_app(root);
        app.open_core_tab(MainView::Settings);
        app.settings.selection = SettingsSelection::Action(SettingsAction::PlanClassification);
        {
            let _guard = super::super::guarded_fs::forbid_io();
            for _ in 0..2 {
                let _buffer = render_to_buffer(&mut app, 180, 44);
                app.handle_settings_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
                app.handle_settings_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
                app.handle_settings_key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE));
                app.handle_settings_key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE));
            }
        }
    }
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
