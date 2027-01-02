use super::*;

const DEFAULT_MODE_APPROVAL_AUTO_HINT: &str = "Uses provider or local checks; asks when undecided.";
const DEFAULT_MODE_APPROVAL_FULL_ACCESS_HINT: &str =
    "Approves tool and command requests automatically.";
const MODEL_QUESTIONS_WAIT_HINT: &str = "Asks you to answer every model question.";
const MODEL_QUESTIONS_RECOMMENDED_HINT: &str =
    "Auto-answers explicit recommendations; other prompts wait.";

fn preference_row(buffer: &Buffer, label: &str, content: &str) -> String {
    (0..buffer.area.height)
        .map(|y| buffer_row_text(buffer, y, 0, buffer.area.width))
        .find(|row| row.contains(label) && row.contains(content))
        .unwrap_or_else(|| panic!("preference row for {label:?} containing {content:?} not found"))
}

fn assert_preference_hint(app: &TuiApp, buffer: &Buffer, label: &str, hint: &str) {
    let row = preference_row(buffer, label, hint);
    let (fg, modifier) = buffer_fragment_style(buffer, &row, hint);
    assert_eq!(fg, app.palette.muted, "hint {hint:?} color on {row:?}");
    assert_eq!(
        modifier,
        Modifier::empty(),
        "hint {hint:?} modifier on {row:?}"
    );
}

fn assert_preference_hint_hidden(buffer: &Buffer, label: &str, value: &str, hint: &str) {
    let token = format!("[{value} ▾]");
    let row = preference_row(buffer, label, &token);
    assert!(!row.contains(hint), "hint {hint:?} shown in row {row:?}");
    let after = row.split_once(&token).expect("value token").1;
    assert!(
        after.chars().all(|ch| ch == ' ' || ch == '│'),
        "unexpected text after {token:?} in row {row:?}"
    );
}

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
    assert_eq!(app.settings.github_index, 4);
    assert!(app.settings.popover.is_none());
    assert!(hit.area.y > remote_hit.area.y);

    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        hit.area.x,
        hit.area.y,
    ));

    assert_eq!(app.settings.github_index, 4);
    assert!(matches!(
        app.settings.popover,
        Some(SettingsPopover::GitHubText {
            field: GitHubSettingsField::Repo,
            ..
        })
    ));
}

#[test]
fn settings_pr_ui_preview_toggle_persists_without_clobbering_remote_push() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    assert!(app.pr_ui_preview, "PR UI preview defaults On");
    open_github_settings_page(&mut app);
    app.select_github_index(3);
    let buffer = render_to_buffer(&mut app, 180, 40);
    let text = buffer_to_text(&buffer);
    assert!(text.contains("PR UI preview"), "{text}");
    assert!(text.contains("[On]"), "{text}");

    app.handle_settings_key(KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE));
    assert!(!app.pr_ui_preview);
    let remote_before = app.remote_push_after_task_delivery;
    let doc = crate::runtime_config::tui_document::read_strict(&root)
        .unwrap()
        .unwrap();
    assert!(!doc.git.pr_ui_preview);
    assert_eq!(
        doc.git.remote_push_after_task_delivery, remote_before,
        "toggling PR UI preview must preserve remote push"
    );

    // Toggle back on; remote push still preserved.
    app.handle_settings_key(KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE));
    assert!(app.pr_ui_preview);
    let doc = crate::runtime_config::tui_document::read_strict(&root)
        .unwrap()
        .unwrap();
    assert!(doc.git.pr_ui_preview);
    assert_eq!(doc.git.remote_push_after_task_delivery, remote_before);

    // Repainting Settings -> Git & GitHub with PR UI preview selected must stay
    // strictly disk-free (cold and warm).
    {
        let _guard = super::super::guarded_fs::forbid_io();
        for _ in 0..2 {
            let text = render_to_text(&mut app, 180, 40);
            assert!(text.contains("PR UI preview"), "{text}");
            assert!(text.contains("[On]"), "{text}");
        }
    }

    // Passive (non-owning) TUI must refuse toggling PR UI preview and leave config intact.
    let _saved_owner = app.workspace_owner.take();
    app.handle_settings_key(KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE));
    assert!(app.pr_ui_preview, "passive TUI must not flip pr_ui_preview");
    let doc = crate::runtime_config::tui_document::read_strict(&root)
        .unwrap()
        .unwrap();
    assert!(doc.git.pr_ui_preview);
}

#[test]
fn settings_model_questions_picker_persists_choice() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    app.open_core_tab(MainView::Settings);
    let buffer = render_to_buffer(&mut app, 180, 40);
    let text = buffer_to_text(&buffer);
    assert!(text.contains("Questions"), "{text}");
    assert!(text.contains("Model questions"), "{text}");
    assert!(text.contains("Wait for user"), "{text}");
    assert!(text.contains(MODEL_QUESTIONS_WAIT_HINT), "{text}");
    assert_preference_hint(&app, &buffer, "Model questions", MODEL_QUESTIONS_WAIT_HINT);

    // Browsing keeps the saved value and hint until a choice is committed.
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
    assert!(matches!(
        app.settings.popover,
        Some(SettingsPopover::ModelQuestions { selected: 1 })
    ));
    let buffer = render_to_buffer(&mut app, 180, 40);
    let row = preference_row(&buffer, "Model questions", MODEL_QUESTIONS_WAIT_HINT);
    assert!(row.contains("[Wait for user ▾]"), "{row}");
    assert_preference_hint(&app, &buffer, "Model questions", MODEL_QUESTIONS_WAIT_HINT);
    app.handle_settings_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
    assert!(app.settings.popover.is_none());
    assert_eq!(
        app.forgra_config.questions.auto_answer,
        crate::harness_config::ModelQuestionMode::WaitForUser
    );
    let buffer = render_to_buffer(&mut app, 180, 40);
    assert_preference_hint(&app, &buffer, "Model questions", MODEL_QUESTIONS_WAIT_HINT);

    // Committing Use recommended updates the row and its hint.
    app.settings.selection = SettingsSelection::Action(SettingsAction::ModelQuestions);
    app.handle_settings_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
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
    let buffer = render_to_buffer(&mut app, 180, 40);
    assert_preference_hint(
        &app,
        &buffer,
        "Model questions",
        MODEL_QUESTIONS_RECOMMENDED_HINT,
    );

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
    let buffer = render_to_buffer(&mut app, 180, 40);
    assert_preference_hint(&app, &buffer, "Model questions", MODEL_QUESTIONS_WAIT_HINT);

    // Left/Right cycles the value and updates the hint immediately.
    app.settings.selection = SettingsSelection::Action(SettingsAction::ModelQuestions);
    app.handle_settings_key(KeyEvent::new(KeyCode::Right, KeyModifiers::NONE));
    assert_eq!(
        app.forgra_config.questions.auto_answer,
        crate::harness_config::ModelQuestionMode::Recommended
    );
    let buffer = render_to_buffer(&mut app, 180, 40);
    assert_preference_hint(
        &app,
        &buffer,
        "Model questions",
        MODEL_QUESTIONS_RECOMMENDED_HINT,
    );
    app.handle_settings_key(KeyEvent::new(KeyCode::Left, KeyModifiers::NONE));
    assert_eq!(
        app.forgra_config.questions.auto_answer,
        crate::harness_config::ModelQuestionMode::WaitForUser
    );
    let buffer = render_to_buffer(&mut app, 180, 40);
    assert_preference_hint(&app, &buffer, "Model questions", MODEL_QUESTIONS_WAIT_HINT);
}

#[test]
fn settings_dashboard_tasks_picker_cycles_persists_and_renders() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    app.set_side_panel_visible(false);
    app.open_core_tab(MainView::Settings);
    let text = render_to_text(&mut app, 180, 44);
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
    let buffer = render_to_buffer(&mut app, 180, 36);
    let text = buffer_to_text(&buffer);
    assert!(text.contains("Chats"), "{text}");
    assert!(text.contains("Default mode approval"), "{text}");
    assert!(text.contains("Full Access"), "{text}");
    assert!(
        text.contains(DEFAULT_MODE_APPROVAL_FULL_ACCESS_HINT),
        "{text}"
    );
    assert_preference_hint(
        &app,
        &buffer,
        "Default mode approval",
        DEFAULT_MODE_APPROVAL_FULL_ACCESS_HINT,
    );

    // Browsing Auto keeps the saved Full Access value and hint until committed.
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
    assert!(matches!(
        app.settings.popover,
        Some(SettingsPopover::ChatDefaultApproval { selected: 0 })
    ));
    let buffer = render_to_buffer(&mut app, 180, 36);
    let row = preference_row(
        &buffer,
        "Default mode approval",
        DEFAULT_MODE_APPROVAL_FULL_ACCESS_HINT,
    );
    assert!(row.contains("[Full Access ▾]"), "{row}");
    assert_preference_hint(
        &app,
        &buffer,
        "Default mode approval",
        DEFAULT_MODE_APPROVAL_FULL_ACCESS_HINT,
    );
    app.handle_settings_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
    assert!(app.settings.popover.is_none());
    assert_eq!(app.chat_default_mode_approval, ApprovalPolicy::FullAccess);
    let buffer = render_to_buffer(&mut app, 180, 36);
    assert_preference_hint(
        &app,
        &buffer,
        "Default mode approval",
        DEFAULT_MODE_APPROVAL_FULL_ACCESS_HINT,
    );

    // Committing Auto updates the row and its hint.
    app.settings.selection = SettingsSelection::Action(SettingsAction::DefaultModeApproval);
    app.handle_settings_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    app.handle_settings_key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE));
    app.handle_settings_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert_eq!(app.chat_default_mode_approval, ApprovalPolicy::Auto);
    assert!(app.settings.popover.is_none());
    let saved: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(tui_config_path(&root)).unwrap()).unwrap();
    assert_eq!(saved["chats"]["default_mode_approval"], "auto");
    let buffer = render_to_buffer(&mut app, 180, 36);
    let text = buffer_to_text(&buffer);
    assert!(text.contains(DEFAULT_MODE_APPROVAL_AUTO_HINT), "{text}");
    assert_preference_hint(
        &app,
        &buffer,
        "Default mode approval",
        DEFAULT_MODE_APPROVAL_AUTO_HINT,
    );

    // Esc cancels without writing.
    app.settings.selection = SettingsSelection::Action(SettingsAction::DefaultModeApproval);
    app.handle_settings_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    app.handle_settings_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
    let buffer = render_to_buffer(&mut app, 180, 36);
    let row = preference_row(
        &buffer,
        "Default mode approval",
        DEFAULT_MODE_APPROVAL_AUTO_HINT,
    );
    assert!(row.contains("[Auto ▾]"), "{row}");
    app.handle_settings_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
    assert_eq!(app.chat_default_mode_approval, ApprovalPolicy::Auto);
    assert!(app.settings.popover.is_none());
    let saved: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(tui_config_path(&root)).unwrap()).unwrap();
    assert_eq!(saved["chats"]["default_mode_approval"], "auto");
    let buffer = render_to_buffer(&mut app, 180, 36);
    assert_preference_hint(
        &app,
        &buffer,
        "Default mode approval",
        DEFAULT_MODE_APPROVAL_AUTO_HINT,
    );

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
    let buffer = render_to_buffer(&mut app, 180, 36);
    assert_preference_hint(
        &app,
        &buffer,
        "Default mode approval",
        DEFAULT_MODE_APPROVAL_FULL_ACCESS_HINT,
    );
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
fn settings_chat_and_question_hints_hide_when_row_is_narrow() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.set_side_panel_visible(false);
    app.open_core_tab(MainView::Settings);

    let approval_cases = [
        (
            ApprovalPolicy::Auto,
            "Auto",
            DEFAULT_MODE_APPROVAL_AUTO_HINT,
            102u16,
        ),
        (
            ApprovalPolicy::FullAccess,
            "Full Access",
            DEFAULT_MODE_APPROVAL_FULL_ACCESS_HINT,
            107,
        ),
    ];
    for (policy, value, hint, threshold) in approval_cases {
        app.chat_default_mode_approval = policy;
        app.settings.selection = SettingsSelection::Action(SettingsAction::DefaultModeApproval);
        for width in [64, threshold - 1] {
            let buffer = render_to_buffer(&mut app, width, 44);
            assert_preference_hint_hidden(&buffer, "Default mode approval", value, hint);
        }
        let buffer = render_to_buffer(&mut app, threshold, 44);
        let row = preference_row(&buffer, "Default mode approval", hint);
        assert!(row.contains(&format!("[{value} ▾]")), "{row}");
        assert_preference_hint(&app, &buffer, "Default mode approval", hint);
        let buffer = render_to_buffer(&mut app, threshold + 1, 44);
        assert_preference_hint(&app, &buffer, "Default mode approval", hint);
    }

    let question_cases = [
        (
            crate::harness_config::ModelQuestionMode::WaitForUser,
            "Wait for user",
            MODEL_QUESTIONS_WAIT_HINT,
            100u16,
        ),
        (
            crate::harness_config::ModelQuestionMode::Recommended,
            "Use recommended",
            MODEL_QUESTIONS_RECOMMENDED_HINT,
            120,
        ),
    ];
    for (mode, value, hint, threshold) in question_cases {
        app.forgra_config.questions.auto_answer = mode;
        app.settings.selection = SettingsSelection::Action(SettingsAction::ModelQuestions);
        for width in [64, threshold - 1] {
            let buffer = render_to_buffer(&mut app, width, 44);
            assert_preference_hint_hidden(&buffer, "Model questions", value, hint);
        }
        let buffer = render_to_buffer(&mut app, threshold, 44);
        let row = preference_row(&buffer, "Model questions", hint);
        assert!(row.contains(&format!("[{value} ▾]")), "{row}");
        assert_preference_hint(&app, &buffer, "Model questions", hint);
        let buffer = render_to_buffer(&mut app, threshold + 1, 44);
        assert_preference_hint(&app, &buffer, "Model questions", hint);
    }
}

#[test]
fn settings_chat_and_question_hints_render_without_io() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.set_side_panel_visible(false);
    app.open_core_tab(MainView::Settings);
    {
        let _guard = super::super::guarded_fs::forbid_io();
        for (approval_index, policy) in ApprovalPolicy::ALL.into_iter().enumerate() {
            for (question_index, mode) in crate::harness_config::ModelQuestionMode::ALL
                .into_iter()
                .enumerate()
            {
                app.chat_default_mode_approval = policy;
                app.forgra_config.questions.auto_answer = mode;
                for width in [64u16, 180] {
                    let _cold = render_to_buffer(&mut app, width, 44);
                    let _warm = render_to_buffer(&mut app, width, 44);
                }
                app.settings.selection =
                    SettingsSelection::Action(SettingsAction::DefaultModeApproval);
                app.settings.popover = Some(SettingsPopover::ChatDefaultApproval {
                    selected: approval_index,
                });
                let _wide = render_to_buffer(&mut app, 180, 44);
                let _narrow = render_to_buffer(&mut app, 64, 44);
                app.settings.selection = SettingsSelection::Action(SettingsAction::ModelQuestions);
                app.settings.popover = Some(SettingsPopover::ModelQuestions {
                    selected: question_index,
                });
                let _wide = render_to_buffer(&mut app, 180, 44);
                let _narrow = render_to_buffer(&mut app, 64, 44);
                app.settings.popover = None;
            }
        }
    }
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

    let buffer = render_to_buffer(&mut app, 180, 50);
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
fn settings_task_labeling_defaults_enabled_toggles_and_stays_editable_when_classification_disabled()
{
    let (_temp, root) = temp_root();
    write_forgra_config(&root, r#"{"classification":{"enabled":false}}"#);
    let mut app = test_app(root.clone());
    app.open_core_tab(MainView::Settings);
    assert!(app.forgra_config.labeling.enabled);
    assert!(app.settings_labeling_enabled());
    assert!(
        !app.settings_action_disabled(SettingsAction::TaskLabeling),
        "task labeling stays editable while classification is disabled"
    );
    let text = render_to_text(&mut app, 180, 50);
    assert!(text.contains("Task labeling"), "{text}");
    assert!(text.contains("labeling"), "{text}");
    assert!(!text.contains("(Follow"), "{text}");
    assert!(
        text.contains("Selects labels from Label definitions for local tasks after Plan."),
        "{text}"
    );

    app.settings.selection = SettingsSelection::Action(SettingsAction::TaskLabeling);
    app.handle_settings_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert!(matches!(
        app.settings.popover,
        Some(SettingsPopover::TaskLabeling { selected: 0 })
    ));
    app.handle_settings_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
    app.handle_settings_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert!(app.settings.popover.is_none());
    assert!(!app.forgra_config.labeling.enabled);
    let saved: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(forgra_config_path(&root)).unwrap()).unwrap();
    assert_eq!(saved["labeling"]["enabled"], false);
    assert_eq!(
        app.status_message.as_deref(),
        Some("Task labeling disabled")
    );

    // Mouse click opens the popover and re-enables Task labeling.
    let disabled_text = render_to_text(&mut app, 180, 50);
    assert!(
        disabled_text.contains("Skips automatic task labeling after Plan."),
        "{disabled_text}"
    );
    let action_hit = main_hit(&app, |kind| {
        matches!(
            kind,
            MainContentHitKind::SettingsAction(SettingsAction::TaskLabeling)
        )
    });
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        action_hit.area.x,
        action_hit.area.y,
    ));
    assert!(matches!(
        app.settings.popover,
        Some(SettingsPopover::TaskLabeling { selected: 1 })
    ));
    let _ = render_to_text(&mut app, 180, 50);
    let enable_hit = popover_hit(&app, |kind| {
        matches!(kind, PopoverHitKind::TaskLabelingOption(0))
    });
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        enable_hit.area.x,
        enable_hit.area.y,
    ));
    assert!(app.forgra_config.labeling.enabled);
    assert_eq!(app.status_message.as_deref(), Some("Task labeling enabled"));

    // Editing the labeling role persists it independently without mutating
    // classification, and Settings never renders a `(Follow ...)` suffix.
    let class_before = app.effective_role_profile(HarnessRole::Classification);
    let mut profile = app.effective_role_profile(HarnessRole::Labeling);
    profile.model = Some("gpt-5.3-luna".to_owned());
    app.save_role_profile(HarnessRole::Labeling, profile);
    assert!(app.forgra_config.roles.contains_key(&HarnessRole::Labeling));
    assert_eq!(
        app.effective_role_profile(HarnessRole::Classification),
        class_before
    );
    let text = render_to_text(&mut app, 180, 50);
    assert!(!text.contains("(Follow"), "{text}");

    // Non-owner cannot toggle Task labeling.
    app.workspace_owner = None;
    app.settings.selection = SettingsSelection::Action(SettingsAction::TaskLabeling);
    app.handle_settings_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert!(app.settings.popover.is_none());
    assert!(app.forgra_config.labeling.enabled);
}

#[test]
fn settings_general_never_renders_follow_and_explain_harness_picker_is_disk_free() {
    let explain_index = settings_roles()
        .iter()
        .position(|info| info.role == HarnessRole::Explain)
        .expect("explain role index");
    for legacy in [false, true] {
        let (_temp, root) = temp_root();
        if legacy {
            write_forgra_config(
                &root,
                r#"{"roles":{"ask":"a","plan":"p"},"harness_profiles":{"a":{"harness":"agy","model":"ask-model"},"p":{"harness":"codex","model":"plan-model"}}}"#,
            );
        }
        let mut app = test_app(root.clone());
        app.open_core_tab(MainView::Settings);
        // Guard both cold and warm Settings renders (wide and narrow) as well
        // as opening and rendering Explain's Harness popover.
        let _guard = super::super::guarded_fs::forbid_io();
        for pass in 0..2 {
            for (width, height) in [(180, 50), (80, 24)] {
                let text = render_to_text(&mut app, width, height);
                if width >= 180 {
                    for role in ["explain", "ui_preview", "classification", "labeling"] {
                        assert!(
                            text.contains(role),
                            "{role} missing on pass {pass} at {width}x{height}: {text}"
                        );
                    }
                }
                assert!(
                    !text.contains("(Follow"),
                    "pass {pass} at {width}x{height}: {text}"
                );
            }
        }
        // Explain's Harness picker omits Follow Ask and preselects Explain's
        // effective provider (including a non-default provider copied from Ask).
        app.settings.selection = SettingsSelection::Role(explain_index);
        app.settings.selected_column = SettingsColumn::Harness;
        app.open_settings_popover_for_column();
        let expected = if legacy {
            HarnessKind::Antigravity
        } else {
            HarnessKind::Codex
        };
        let actual = app.effective_role_profile(HarnessRole::Explain).harness;
        assert_eq!(actual, expected);
        let entries = app.settings_harness_choices(HarnessRole::Explain);
        let selected = match &app.settings.popover {
            Some(SettingsPopover::Harness { selected }) => *selected,
            other => panic!("expected Harness popover, got {other:?}"),
        };
        assert_eq!(
            entries.get(selected).copied(),
            Some(HarnessChoice::Provider(expected))
        );
        let text = render_to_text(&mut app, 180, 50);
        assert!(!text.contains("Follow Ask"), "{text}");
        assert!(!text.contains("(Follow"), "{text}");
    }
}

#[test]
fn settings_effort_edit_on_copied_role_preserves_unset_model() {
    let role_index = |target| {
        settings_roles()
            .iter()
            .position(|info| info.role == target)
            .expect("settings role index")
    };
    let (_temp, root) = temp_root();
    // Ask and Implement (Medium) have no explicit model/effort, so copied
    // Explain and UI Preview start with model: None. Editing only effort must
    // preserve model: None instead of pinning preset models (and keep writable
    // permissions on UI Preview without mutating Implement Medium).
    write_forgra_config(
        &root,
        r#"{"roles":{"ask":"a","implement_medium":"m"},"harness_profiles":{"a":{"harness":"codex"},"m":{"harness":"codex","approval_policy":"full_access"}}}"#,
    );
    let mut app = test_app(root.clone());
    app.open_core_tab(MainView::Settings);
    for (role, effort) in [
        (HarnessRole::Explain, "high"),
        (HarnessRole::UiPreview, "medium"),
    ] {
        let raw_before =
            crate::harness_config::profile_for_role_or_default(&app.forgra_config, role);
        assert_eq!(raw_before.model, None, "{role:?}");
        app.settings.selection = SettingsSelection::Role(role_index(role));
        app.settings.selected_column = SettingsColumn::Effort;
        app.settings.popover = Some(SettingsPopover::Effort {
            value: effort.to_owned(),
            selected_entry: None,
        });
        app.handle_settings_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        let (config, _) = crate::harness_config::load_forgra_config(&root);
        let raw_after = crate::harness_config::profile_for_role_or_default(&config, role);
        assert_eq!(raw_after.model, None, "{role:?}");
        assert_eq!(raw_after.effort.as_deref(), Some(effort), "{role:?}");
    }
    let (config, _) = crate::harness_config::load_forgra_config(&root);
    assert_eq!(
        crate::harness_config::profile_for_role_or_default(&config, HarnessRole::UiPreview)
            .approval_policy,
        Some(ApprovalPolicy::FullAccess)
    );
    assert_eq!(
        crate::harness_config::profile_for_role_or_default(&config, HarnessRole::ImplementMedium)
            .effort,
        None
    );
}

#[test]
fn settings_explain_exposes_approval_picker_and_opencode_agent_while_classification_and_labeling_stay_read_only()
 {
    let role_index = |target| {
        settings_roles()
            .iter()
            .position(|info| info.role == target)
            .expect("settings role index")
    };
    let (_temp, root) = temp_root();
    write_forgra_config(
        &root,
        r#"{"roles":{"ask":"a"},"harness_profiles":{"a":{"harness":"opencode","model":"opencode-go/deepseek-v4.1-flash","opencode_agent":"analyst","approval_policy":"auto"}}}"#,
    );
    let mut app = test_app(root.clone());
    app.open_core_tab(MainView::Settings);

    // Explain opens the Approval popover and persists Full Access independently.
    app.settings.selection = SettingsSelection::Role(role_index(HarnessRole::Explain));
    app.settings.selected_column = SettingsColumn::Approval;
    app.open_settings_popover_for_column();
    assert!(matches!(
        app.settings.popover,
        Some(SettingsPopover::Approval { .. })
    ));
    let full_index = settings_approval_entries()
        .iter()
        .position(|policy| *policy == ApprovalPolicy::FullAccess)
        .unwrap();
    app.settings.popover = Some(SettingsPopover::Approval {
        selected: full_index,
    });
    app.handle_settings_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    let (config, _) = crate::harness_config::load_forgra_config(&root);
    let explain = crate::harness_config::profile_for_role_or_default(&config, HarnessRole::Explain);
    assert_eq!(explain.approval_policy, Some(ApprovalPolicy::FullAccess));
    assert_eq!(explain.opencode_agent.as_deref(), Some("analyst"));
    let text = render_to_text(&mut app, 180, 50);
    assert!(text.contains("analyst"), "{text}");

    // Classification and Labeling stay read-only and refuse Approval popovers.
    for ro_role in [HarnessRole::Classification, HarnessRole::Labeling] {
        app.settings.selection = SettingsSelection::Role(role_index(ro_role));
        app.settings.selected_column = SettingsColumn::Approval;
        app.open_settings_popover_for_column();
        assert!(app.settings.popover.is_none(), "{ro_role:?}");
    }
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

    let buffer = render_to_buffer(&mut app, 180, 50);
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
    let _ = render_to_buffer(&mut app, 180, 60);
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
                assert_eq!(
                    app.settings.selection,
                    SettingsSelection::Action(SettingsAction::TaskLabeling)
                );
                app.handle_settings_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
                assert_eq!(
                    app.settings.selection,
                    SettingsSelection::Action(SettingsAction::LabelDefinitions)
                );
                app.handle_settings_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
                assert_eq!(
                    app.settings.selection,
                    SettingsSelection::Action(SettingsAction::MinimumReplanDifficulty)
                );
                app.handle_settings_key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE));
                assert_eq!(
                    app.settings.selection,
                    SettingsSelection::Action(SettingsAction::LabelDefinitions)
                );
                app.handle_settings_key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE));
                assert_eq!(
                    app.settings.selection,
                    SettingsSelection::Action(SettingsAction::TaskLabeling)
                );
                app.handle_settings_key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE));
                assert_eq!(
                    app.settings.selection,
                    SettingsSelection::Action(SettingsAction::PlanClassification)
                );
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
    let text = render_to_text(&mut app, 180, 50);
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
    let text = render_to_text(&mut app, 180, 50);
    assert!(
        text.contains("Automatically runs subtasks only on 9+ Auto Plans."),
        "{text}"
    );
}

#[test]
fn settings_theme_renders_and_live_previews_without_disk_writes() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    app.set_side_panel_visible(false);
    app.open_core_tab(MainView::Settings);
    app.settings.selection = SettingsSelection::Action(SettingsAction::Theme);
    let text = render_to_text(&mut app, 180, 44);
    assert!(text.contains("Workspace"), "{text}");
    assert!(text.contains("Theme"), "{text}");
    assert!(text.contains("[Default ▾]"), "{text}");
    assert!(text.contains("Follows terminal background."), "{text}");

    app.handle_settings_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert!(matches!(
        app.settings.popover,
        Some(SettingsPopover::Theme { selected: 0 })
    ));
    assert!(app.theme_preview_active);
    assert!(!tui_config_path(&root).exists());

    app.handle_settings_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
    assert!(matches!(
        app.settings.popover,
        Some(SettingsPopover::Theme { selected: 1 })
    ));
    assert_eq!(app.theme_id, "dark");
    assert_eq!(app.committed_theme_id, ThemeId::Default);
    assert_eq!(app.palette, ThemePalette::dark());
    assert_eq!(app.active_theme_id(), ThemeId::Dark);
    assert!(!tui_config_path(&root).exists());

    let buffer = render_to_buffer(&mut app, 180, 44);
    let option = popover_hit(&app, |kind| matches!(kind, PopoverHitKind::ThemeOption(0)));
    assert_eq!(
        buffer[(option.area.x, option.area.y)].bg,
        app.palette.background
    );
    let tab_position = text_position(&buffer, "Theme").expect("theme row");
    let main = app.layout.main_content.expect("main content");
    assert_eq!(buffer[(main.x + 1, main.y + 1)].bg, app.palette.background);
    assert_eq!(
        buffer[(buffer.area.width - 1, main.y)].bg,
        app.palette.background
    );
    assert!(tab_position.0 < buffer.area.width);

    // Tab/BackTab navigation wraps and previews.
    app.handle_settings_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
    assert_eq!(app.active_theme_id(), ThemeId::Light);
    assert_eq!(app.theme_id, "light");
    assert_eq!(app.palette.background, Color::Rgb(248, 248, 248));
    app.handle_settings_key(KeyEvent::new(KeyCode::BackTab, KeyModifiers::NONE));
    assert_eq!(app.active_theme_id(), ThemeId::Dark);
    app.handle_settings_key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE));
    assert_eq!(app.active_theme_id(), ThemeId::Default);
    assert_eq!(app.palette.background, Color::Reset);

    app.handle_settings_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
    assert!(app.settings.popover.is_none());
    assert!(!app.theme_preview_active);
    assert_eq!(app.theme_id, "default");
    assert_eq!(app.palette, ThemePalette::default_theme());
    assert!(!tui_config_path(&root).exists());
}

#[test]
fn settings_theme_preview_reverts_on_outside_click_and_transient_overlays() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    app.set_side_panel_visible(false);
    app.open_core_tab(MainView::Settings);
    app.settings.selection = SettingsSelection::Action(SettingsAction::Theme);

    app.handle_settings_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    app.handle_settings_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
    assert_eq!(app.theme_id, "dark");
    let _ = render_to_buffer(&mut app, 180, 44);
    let popover = popover_hit(&app, |kind| matches!(kind, PopoverHitKind::ThemeOption(0)));
    assert!(popover.area.width > 0);
    // Click outside the popover to dismiss it and restore the committed theme.
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        app.layout.main_content.expect("main content").x + 1,
        app.layout.main_content.expect("main content").y + 1,
    ));
    assert!(app.settings.popover.is_none());
    assert!(!app.theme_preview_active);
    assert_eq!(app.theme_id, "default");
    assert_eq!(app.palette, ThemePalette::default_theme());
    assert!(!tui_config_path(&root).exists());

    // Modal/transient overlay clearing reverts a live preview.
    app.handle_settings_key(KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE));
    app.handle_settings_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
    app.handle_settings_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
    assert_eq!(app.theme_id, "light");
    app.clear_transient_overlays();
    assert!(app.settings.popover.is_none());
    assert!(!app.theme_preview_active);
    assert_eq!(app.theme_id, "default");
    assert_eq!(app.palette, ThemePalette::default_theme());
    assert!(!tui_config_path(&root).exists());
}

#[test]
fn settings_theme_click_and_inline_cycling_persist_and_preserve_colors() {
    let (_temp, root) = temp_root();
    write_tui_config(
        &root,
        r##"{"colors":{"accent":"cyan","background":"#010203"}}"##,
    );
    let mut app = test_app(root.clone());
    app.set_side_panel_visible(false);
    assert_eq!(app.committed_theme_id, ThemeId::Default);
    assert_eq!(app.palette.accent, Color::Cyan);
    assert_eq!(app.palette.background, Color::Rgb(1, 2, 3));
    app.open_core_tab(MainView::Settings);
    app.settings.selection = SettingsSelection::Action(SettingsAction::Theme);
    let text = render_to_text(&mut app, 180, 44);
    assert!(text.contains("[Default ▾]"), "{text}");
    assert!(
        text.contains("Follows terminal background. Custom colors active."),
        "{text}"
    );

    app.handle_settings_key(KeyEvent::new(KeyCode::Right, KeyModifiers::NONE));
    assert_eq!(app.committed_theme_id, ThemeId::Dark);
    assert_eq!(app.theme_id, "dark");
    assert_eq!(app.status_message.as_deref(), Some("theme set to Dark"));
    assert_eq!(app.palette.background, Color::Rgb(1, 2, 3));
    assert_eq!(app.palette.accent, Color::Cyan);
    let saved: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(tui_config_path(&root)).unwrap()).unwrap();
    assert_eq!(saved["theme"], "dark");
    assert_eq!(saved["colors"]["accent"], "cyan");
    assert_eq!(saved["colors"]["background"], "#010203");

    for (key, expected) in [
        (KeyCode::Left, ThemeId::Default),
        (KeyCode::Char('-'), ThemeId::HighContrast),
        (KeyCode::Char('+'), ThemeId::Default),
        (KeyCode::Char('='), ThemeId::Dark),
    ] {
        app.handle_settings_key(KeyEvent::new(key, KeyModifiers::NONE));
        assert_eq!(app.committed_theme_id, expected, "{key:?}");
        assert_eq!(app.palette.background, Color::Rgb(1, 2, 3), "{key:?}");
        let saved: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(tui_config_path(&root)).unwrap()).unwrap();
        assert_eq!(saved["theme"], expected.id(), "{key:?}");
        assert_eq!(saved["colors"]["background"], "#010203", "{key:?}");
    }

    // Picker Enter commits and applies overrides on top of the new theme.
    app.handle_settings_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    app.handle_settings_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
    assert_eq!(app.active_theme_id(), ThemeId::Light);
    assert_eq!(app.palette.background, Color::Rgb(1, 2, 3));
    app.handle_settings_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert!(app.settings.popover.is_none());
    assert!(!app.theme_preview_active);
    assert_eq!(app.committed_theme_id, ThemeId::Light);
    assert_eq!(app.theme_id, "light");
    assert_eq!(app.status_message.as_deref(), Some("theme set to Light"));
    assert_eq!(app.palette.background, Color::Rgb(1, 2, 3));
    assert_eq!(app.palette.accent, Color::Cyan);
    let saved: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(tui_config_path(&root)).unwrap()).unwrap();
    assert_eq!(saved["theme"], "light");
    assert_eq!(saved["colors"]["accent"], "cyan");
    assert_eq!(saved["colors"]["background"], "#010203");

    // Clicking the row opens the picker; clicking an option commits it.
    let hit = main_hit(&app, |kind| {
        matches!(
            kind,
            MainContentHitKind::SettingsAction(SettingsAction::Theme)
        )
    });
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        hit.area.x,
        hit.area.y,
    ));
    assert!(matches!(
        app.settings.popover,
        Some(SettingsPopover::Theme { selected: 2 })
    ));
    let _ = render_to_buffer(&mut app, 180, 44);
    let option = popover_hit(&app, |kind| matches!(kind, PopoverHitKind::ThemeOption(3)));
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        option.area.x,
        option.area.y,
    ));
    assert_eq!(app.committed_theme_id, ThemeId::HighContrast);
    assert_eq!(app.theme_id, "high-contrast");
    assert_eq!(app.palette.background, Color::Rgb(1, 2, 3));
    let saved: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(tui_config_path(&root)).unwrap()).unwrap();
    assert_eq!(saved["theme"], "high-contrast");
    assert_eq!(saved["colors"]["background"], "#010203");
}

#[test]
fn settings_theme_failure_and_passive_guard_preserve_committed_theme() {
    let (_temp, root) = temp_root();
    write_tui_config(&root, r#"{"theme":"light"}"#);
    let mut app = test_app(root.clone());
    app.set_side_panel_visible(false);
    app.open_core_tab(MainView::Settings);
    assert_eq!(app.committed_theme_id, ThemeId::Light);
    assert_eq!(app.theme_id, "light");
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
        app.settings.selection = SettingsSelection::Action(SettingsAction::Theme);
        app.handle_settings_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        app.handle_settings_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        assert_eq!(app.active_theme_id(), ThemeId::HighContrast);
        assert_eq!(app.palette, ThemePalette::high_contrast());
        app.handle_settings_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(app.settings.popover.is_none());
        assert!(!app.theme_preview_active);
        assert_eq!(app.committed_theme_id, ThemeId::Light);
        assert_eq!(app.theme_id, "light");
        assert_eq!(app.palette, ThemePalette::light());
        assert!(
            app.error_message
                .as_deref()
                .is_some_and(|message| message.contains("injected TUI config failure")),
            "{:?}",
            app.error_message
        );
        assert_eq!(fs::read(&path).unwrap(), original);

        // Inline cycling failure keeps the committed theme too.
        app.error_message = None;
        app.handle_settings_key(KeyEvent::new(KeyCode::Right, KeyModifiers::NONE));
        assert_eq!(app.committed_theme_id, ThemeId::Light);
        assert_eq!(app.theme_id, "light");
        assert_eq!(app.palette, ThemePalette::light());
        assert!(
            app.error_message
                .as_deref()
                .is_some_and(|message| message.contains("injected TUI config failure"))
        );
        assert_eq!(fs::read(&path).unwrap(), original);
    }

    // Passive windows cannot open the picker, cycle, or change the file.
    app.error_message = None;
    app.workspace_owner = None;
    app.settings.popover = None;
    app.handle_settings_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert!(app.settings.popover.is_none());
    assert!(!app.theme_preview_active);
    assert!(
        app.error_message
            .as_deref()
            .is_some_and(|message| message.contains("Passive TUI cannot update TUI settings"))
    );
    app.error_message = None;
    app.handle_settings_key(KeyEvent::new(KeyCode::Right, KeyModifiers::NONE));
    assert_eq!(app.committed_theme_id, ThemeId::Light);
    assert_eq!(app.palette, ThemePalette::light());
    assert!(
        app.error_message
            .as_deref()
            .is_some_and(|message| message.contains("Passive TUI cannot update TUI settings"))
    );
    assert_eq!(fs::read(&path).unwrap(), original);
}

#[test]
fn settings_theme_render_preview_and_cancel_are_disk_free() {
    let (_temp, root) = temp_root();
    write_tui_config(&root, r##"{"colors":{"background":"#010203"}}"##);
    let mut app = test_app(root.clone());
    app.set_side_panel_visible(false);
    app.open_core_tab(MainView::Settings);
    app.settings.selection = SettingsSelection::Action(SettingsAction::Theme);

    {
        let _guard = super::super::guarded_fs::forbid_io();
        for _ in 0..2 {
            let _cold = render_to_buffer(&mut app, 180, 44);
            let _warm = render_to_buffer(&mut app, 180, 44);
            app.handle_settings_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
            for key in [
                KeyCode::Down,
                KeyCode::Down,
                KeyCode::Down,
                KeyCode::Down,
                KeyCode::Up,
                KeyCode::Tab,
                KeyCode::BackTab,
            ] {
                app.handle_settings_key(KeyEvent::new(key, KeyModifiers::NONE));
                let _buffer = render_to_buffer(&mut app, 180, 44);
            }
            app.handle_settings_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
            let _buffer = render_to_buffer(&mut app, 180, 44);
        }
    }
    assert!(app.settings.popover.is_none());
    assert_eq!(app.committed_theme_id, ThemeId::Default);
    assert_eq!(app.theme_id, "default");
    assert_eq!(app.palette.background, Color::Rgb(1, 2, 3));
}

#[test]
fn command_palette_lists_themes_scrolls_without_previewing_and_applies() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let (tx, _log_tx) = test_channels();
    let entries = app.palette_entries("");
    for (theme, label) in [
        (ThemeId::Default, "Theme: Default (active)"),
        (ThemeId::Dark, "Theme: Dark"),
        (ThemeId::Light, "Theme: Light"),
        (ThemeId::HighContrast, "Theme: High Contrast"),
    ] {
        assert!(
            entries.iter().any(|entry| {
                entry.label == label
                    && matches!(entry.kind, PaletteEntryKind::Theme(selected) if selected == theme)
            }),
            "missing {label}: {entries:?}"
        );
    }
    for query in [
        "theme",
        "light",
        "dark",
        "high-contrast",
        "contrast",
        "color",
    ] {
        let matches = app.palette_entries(query);
        assert!(
            matches
                .iter()
                .any(|entry| matches!(entry.kind, PaletteEntryKind::Theme(_))),
            "query {query:?}: {matches:?}"
        );
    }
    assert!(matches!(
        app.palette_entries("high-contrast")
            .iter()
            .find(|entry| matches!(entry.kind, PaletteEntryKind::Theme(_)))
            .map(|entry| &entry.kind),
        Some(PaletteEntryKind::Theme(ThemeId::HighContrast))
    ));

    // Scrolling general commands neither previews nor writes the config.
    app.command_palette = Some(CommandPalette {
        query: String::new(),
        selected: 0,
    });
    app.open_core_tab(MainView::Dashboard);
    app.command_palette = Some(CommandPalette {
        query: "theme".to_owned(),
        selected: 0,
    });
    {
        let _guard = super::super::guarded_fs::forbid_io();
        let _ = render_to_buffer(&mut app, 140, 36);
        for _ in 0..6 {
            app.handle_command_palette_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE), &tx);
            assert_eq!(app.theme_id, "default");
            assert_eq!(app.palette, ThemePalette::default_theme());
            assert!(!app.theme_preview_active);
            let _ = render_to_buffer(&mut app, 140, 36);
        }
    }
    assert!(!tui_config_path(&root).exists());

    // Enter applies and persists the highlighted theme.
    let light_index = app
        .palette_entries("light")
        .iter()
        .position(|entry| matches!(entry.kind, PaletteEntryKind::Theme(ThemeId::Light)))
        .expect("theme light entry");
    app.command_palette = Some(CommandPalette {
        query: "light".to_owned(),
        selected: light_index,
    });
    app.handle_command_palette_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), &tx);
    assert!(app.command_palette.is_none());
    assert_eq!(app.committed_theme_id, ThemeId::Light);
    assert_eq!(app.theme_id, "light");
    assert_eq!(app.palette, ThemePalette::light());
    assert!(!app.theme_preview_active);
    assert_eq!(app.status_message.as_deref(), Some("theme set to Light"));
    let saved: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(tui_config_path(&root)).unwrap()).unwrap();
    assert_eq!(saved["theme"], "light");

    // Clicking a palette theme entry applies and persists it.
    let dark_index = app
        .palette_entries("dark")
        .iter()
        .position(|entry| matches!(entry.kind, PaletteEntryKind::Theme(ThemeId::Dark)))
        .expect("theme dark entry");
    app.command_palette = Some(CommandPalette {
        query: "dark".to_owned(),
        selected: dark_index,
    });
    let _ = render_to_buffer(&mut app, 140, 36);
    let hit = popover_hit(
        &app,
        |kind| matches!(kind, PopoverHitKind::CommandPaletteEntry(index) if *index == dark_index),
    );
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        hit.area.x,
        hit.area.y,
    ));
    assert!(app.command_palette.is_none());
    assert_eq!(app.committed_theme_id, ThemeId::Dark);
    assert_eq!(app.theme_id, "dark");
    assert_eq!(app.palette, ThemePalette::dark());
    let saved: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(tui_config_path(&root)).unwrap()).unwrap();
    assert_eq!(saved["theme"], "dark");

    // Passive windows cannot apply a palette theme.
    let path = tui_config_path(&root);
    let original = fs::read(&path).unwrap();
    app.workspace_owner = None;
    app.error_message = None;
    let entry = app
        .palette_entries("light")
        .into_iter()
        .find(|entry| matches!(entry.kind, PaletteEntryKind::Theme(ThemeId::Light)))
        .expect("theme light entry");
    app.execute_palette_entry(entry, &tx);
    assert_eq!(app.committed_theme_id, ThemeId::Dark);
    assert_eq!(app.theme_id, "dark");
    assert_eq!(app.palette, ThemePalette::dark());
    assert!(!app.theme_preview_active);
    assert!(
        app.error_message
            .as_deref()
            .is_some_and(|message| message.contains("Passive TUI cannot update TUI settings"))
    );
    assert_eq!(fs::read(&path).unwrap(), original);
}

#[test]
fn settings_theme_preview_updates_explorer_icon_colors() {
    let (_temp, root) = temp_root();
    fs::write(root.join("aaa.txt"), "fixture\n").unwrap();
    fs::write(root.join("probe.unknownext"), "fixture\n").unwrap();
    let mut app = test_app(root.clone());
    app.icon_mode = IconMode::Unicode;
    app.explorer.expanded.insert(root.clone());
    app.explorer.refresh().unwrap();
    let probe_index = app
        .explorer
        .rows
        .iter()
        .position(|row| row.name == "probe.unknownext")
        .expect("probe explorer row");
    app.explorer.selected = if probe_index == 0 { 1 } else { 0 };
    app.set_side_panel_visible(true);
    app.active_side_panel = SidePanel::Explorer;
    app.open_core_tab(MainView::Settings);
    app.settings.selection = SettingsSelection::Action(SettingsAction::Theme);

    app.handle_settings_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    app.handle_settings_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
    app.handle_settings_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
    assert_eq!(app.active_theme_id(), ThemeId::Light);
    let buffer = render_to_buffer(&mut app, 180, 44);
    let row = row_containing(&buffer, "probe.unknownext").expect("explorer row");
    let icon_x = (0..buffer.area.width)
        .find(|&column| {
            let symbol = buffer[(column, row)].symbol();
            symbol == "□" || symbol == ""
        })
        .expect("unknown file icon");
    assert_eq!(
        buffer[(icon_x, row)].fg,
        Color::Rgb(0x56, 0x5E, 0x69),
        "light Explorer icon color"
    );

    app.handle_settings_key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE));
    assert_eq!(app.active_theme_id(), ThemeId::Dark);
    let buffer = render_to_buffer(&mut app, 180, 44);
    let row = row_containing(&buffer, "probe.unknownext").expect("explorer row");
    let icon_x = (0..buffer.area.width)
        .find(|&column| {
            let symbol = buffer[(column, row)].symbol();
            symbol == "□" || symbol == ""
        })
        .expect("unknown file icon");
    assert_eq!(
        buffer[(icon_x, row)].fg,
        Color::Rgb(0xA0, 0xA7, 0xB4),
        "dark Explorer icon color"
    );
    app.handle_settings_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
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

const GITHUB_SYNC_ROW: usize = 6;

fn open_github_settings_page(app: &mut TuiApp) {
    app.open_core_tab(MainView::Settings);
    app.handle_settings_key(KeyEvent::new(KeyCode::Char('h'), KeyModifiers::NONE));
}

fn failed_tracker_sync_report() -> crate::connectors::ConnectorsSyncReport {
    crate::connectors::ConnectorsSyncReport::from_reports(vec![connector_sync_entry(
        "github",
        crate::connectors::TrackerProvider::GitHub,
        "failed",
        Some("gh-unavailable"),
        &[],
        0,
        0,
    )])
}

fn warning_tracker_sync_report() -> crate::connectors::ConnectorsSyncReport {
    crate::connectors::ConnectorsSyncReport::from_reports(vec![connector_sync_entry(
        "github",
        crate::connectors::TrackerProvider::GitHub,
        "ok",
        None,
        &["deferred-backlog-import"],
        2,
        0,
    )])
}

fn clean_tracker_sync_report() -> crate::connectors::ConnectorsSyncReport {
    crate::connectors::ConnectorsSyncReport::from_reports(vec![connector_sync_entry(
        "github",
        crate::connectors::TrackerProvider::GitHub,
        "ok",
        None,
        &[],
        3,
        1,
    )])
}

#[test]
fn tracker_sync_total_failure_surfaces_in_footer_banner_and_github_page() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    clear_panel_warnings(&mut app);
    let stale_status = "tracker sync: 9 imported, 0 updated, 0 auto-started".to_owned();
    app.status_message = Some(stale_status.clone());
    app.last_tracker_sync_status = Some(stale_status);
    send_tracker_sync(&mut app, true, Ok(failed_tracker_sync_report()));

    assert!(!app.github_sync_pending);
    let error = app.error_message.clone().expect("failure error");
    assert!(error.contains("tracker sync failed"), "{error}");
    assert!(error.contains("gh-unavailable"), "{error}");
    assert!(
        app.status_message.is_none(),
        "green status must not shadow failure"
    );
    assert_eq!(app.github_sync_warning.as_deref(), Some(error.as_str()));
    assert!(matches!(
        &app.github_sync_feedback,
        Some(crate::tui::app::TrackerSyncFeedback::Failed(text)) if text == &error
    ));
    assert_eq!(
        app.footer_message(),
        Some((error.clone(), FooterTone::Error))
    );

    app.error_message = None;
    assert_eq!(
        app.footer_message(),
        Some((error.clone(), FooterTone::Warning))
    );

    open_github_settings_page(&mut app);
    app.select_github_index(GITHUB_SYNC_ROW);
    for width in [180_u16, 64] {
        let buffer = render_to_buffer(&mut app, width, 44);
        let text = buffer_to_text(&buffer);
        assert!(text.contains("Sync error:"), "width {width}: {text}");
        assert!(text.contains("gh-unavailable"), "width {width}: {text}");
    }
    let buffer = render_to_buffer(&mut app, 180, 44);
    let text = buffer_to_text(&buffer);
    let row = text
        .lines()
        .find(|line| line.contains("Sync error:"))
        .expect("sync error row")
        .to_owned();
    assert_eq!(
        buffer_fragment_style(&buffer, &row, "Sync error:").0,
        app.palette.error
    );

    app.select_github_index(0);
    let text = render_to_text(&mut app, 180, 44);
    assert!(text.contains("Sync error:"), "{text}");
    assert!(text.contains("gh-unavailable"), "{text}");

    app.open_core_tab(MainView::Dashboard);
    let text = render_to_text(&mut app, 180, 30);
    assert!(text.contains("gh-unavailable"), "{text}");
}

#[test]
fn tracker_sync_error_result_normalizes_message_and_suppresses_status() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    clear_panel_warnings(&mut app);
    let stale_status = "tracker sync: 1 imported, 0 updated, 0 auto-started".to_owned();
    app.status_message = Some(stale_status.clone());
    app.last_tracker_sync_status = Some(stale_status);
    send_tracker_sync(&mut app, false, Err("gh auth\nlogin required".to_owned()));

    assert_eq!(
        app.error_message.as_deref(),
        Some("tracker sync failed: gh auth login required")
    );
    assert!(app.status_message.is_none());
    assert_eq!(
        app.footer_message(),
        Some((
            "tracker sync failed: gh auth login required".to_owned(),
            FooterTone::Error
        ))
    );
    app.error_message = None;
    assert_eq!(
        app.footer_message(),
        Some((
            "tracker sync failed: gh auth login required".to_owned(),
            FooterTone::Warning
        ))
    );
}

#[test]
fn tracker_sync_clean_sync_clears_stale_failure_and_shows_last_sync_summary() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    clear_panel_warnings(&mut app);
    send_tracker_sync(&mut app, true, Err("gh-unavailable".to_owned()));
    assert!(app.error_message.is_some());

    send_tracker_sync(&mut app, false, Ok(clean_tracker_sync_report()));

    assert!(app.github_sync_warning.is_none());
    assert!(app.error_message.is_none(), "stale sync error must clear");
    assert_eq!(
        app.status_message.as_deref(),
        Some("tracker sync: 3 imported, 1 updated, 0 auto-started")
    );
    assert_eq!(
        app.footer_message(),
        Some((
            "tracker sync: 3 imported, 1 updated, 0 auto-started".to_owned(),
            FooterTone::Success
        ))
    );
    assert!(matches!(
        &app.github_sync_feedback,
        Some(crate::tui::app::TrackerSyncFeedback::Success(text))
            if text == "3 imported, 1 updated, 0 auto-started"
    ));

    open_github_settings_page(&mut app);
    app.select_github_index(GITHUB_SYNC_ROW);
    let buffer = render_to_buffer(&mut app, 180, 44);
    let text = buffer_to_text(&buffer);
    assert!(
        text.contains("Last sync: 3 imported, 1 updated, 0 auto-started"),
        "{text}"
    );
    let row = text
        .lines()
        .find(|line| line.contains("Last sync:"))
        .expect("last sync row")
        .to_owned();
    assert_eq!(
        buffer_fragment_style(&buffer, &row, "Last sync:").0,
        app.palette.success
    );

    app.select_github_index(0);
    let text = render_to_text(&mut app, 180, 44);
    assert!(!text.contains("Last sync:"), "{text}");

    // A clean sync must preserve an unrelated error message.
    app.error_message = Some("unrelated git error".to_owned());
    send_tracker_sync(&mut app, false, Ok(clean_tracker_sync_report()));
    assert_eq!(app.error_message.as_deref(), Some("unrelated git error"));
}

#[test]
fn tracker_sync_warning_renders_inline_on_github_page_for_any_row() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    clear_panel_warnings(&mut app);
    send_tracker_sync(&mut app, true, Ok(warning_tracker_sync_report()));

    open_github_settings_page(&mut app);
    for row_index in [GITHUB_SYNC_ROW, 0] {
        app.select_github_index(row_index);
        let buffer = render_to_buffer(&mut app, 180, 44);
        let text = buffer_to_text(&buffer);
        assert!(text.contains("Sync warning:"), "row {row_index}: {text}");
        assert!(
            text.contains("deferred-backlog-import"),
            "row {row_index}: {text}"
        );
        let line = text
            .lines()
            .find(|line| line.contains("Sync warning:"))
            .expect("sync warning row")
            .to_owned();
        assert_eq!(
            buffer_fragment_style(&buffer, &line, "Sync warning:").0,
            app.palette.warning
        );
    }
}

#[test]
fn tracker_sync_dismissal_is_respected_by_periodic_sync_and_reset_by_manual_sync() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    clear_panel_warnings(&mut app);
    send_tracker_sync(&mut app, false, Err("gh-unavailable".to_owned()));
    let message = app.github_sync_warning.clone().expect("sync warning");
    app.dismiss_warnings(&[WarningIdentity {
        source: WarningSource::TrackerSync,
        message: message.clone(),
        provider_check: None,
    }]);
    assert_eq!(
        app.dismissed_warnings
            .get(&WarningSource::TrackerSync)
            .map(String::as_str),
        Some(message.as_str())
    );

    send_tracker_sync(&mut app, false, Err("gh-unavailable".to_owned()));
    assert_eq!(
        app.dismissed_warnings
            .get(&WarningSource::TrackerSync)
            .map(String::as_str),
        Some(message.as_str()),
        "periodic sync with the same message must stay dismissed"
    );

    send_tracker_sync(&mut app, true, Err("gh-unavailable".to_owned()));
    assert!(
        !app.dismissed_warnings
            .contains_key(&WarningSource::TrackerSync),
        "manual sync must re-surface the warning"
    );
    assert_eq!(app.github_sync_warning.as_deref(), Some(message.as_str()));
}

#[test]
fn tracker_sync_github_settings_render_without_io() {
    for scenario in ["none", "failure", "warning", "clean"] {
        let (_temp, root) = temp_root();
        let mut app = test_app(root);
        clear_panel_warnings(&mut app);
        match scenario {
            "failure" => send_tracker_sync(&mut app, true, Ok(failed_tracker_sync_report())),
            "warning" => send_tracker_sync(&mut app, true, Ok(warning_tracker_sync_report())),
            "clean" => send_tracker_sync(&mut app, false, Ok(clean_tracker_sync_report())),
            _ => {}
        }
        open_github_settings_page(&mut app);
        app.select_github_index(GITHUB_SYNC_ROW);
        {
            let _guard = super::super::guarded_fs::forbid_io();
            for width in [180_u16, 64] {
                let _cold = render_to_buffer(&mut app, width, 44);
                let _warm = render_to_buffer(&mut app, width, 44);
            }
            app.select_github_index(0);
            for width in [180_u16, 64] {
                let _cold = render_to_buffer(&mut app, width, 44);
                let _warm = render_to_buffer(&mut app, width, 44);
            }
        }
    }
}

#[test]
fn settings_github_popovers_anchor_to_value_box_for_mouse_and_keyboard() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.set_side_panel_visible(false);
    open_github_settings_page(&mut app);

    let root_area = Rect::new(0, 0, 180, 44);
    let cases = [
        (0usize, SettingsAction::GitHubPrMode, None),
        (
            2,
            SettingsAction::GitHubPrBase,
            Some(GitHubSettingsField::PrBase),
        ),
        (
            4,
            SettingsAction::GitHubRepo,
            Some(GitHubSettingsField::Repo),
        ),
        (
            7,
            SettingsAction::GitHubAutoStartLabel,
            Some(GitHubSettingsField::AutoStartLabel),
        ),
        (8, SettingsAction::GitHubDefaultWorkflow, None),
        (
            9,
            SettingsAction::GitHubCreateLabels,
            Some(GitHubSettingsField::CreateLabels),
        ),
    ];

    for (row_index, action, text_field) in cases {
        let _ = render_to_buffer(&mut app, root_area.width, root_area.height);
        let value_hit = main_hit(
            &app,
            |kind| matches!(kind, MainContentHitKind::SettingsAction(a) if *a == action),
        );
        let label_hit = main_hit(
            &app,
            |kind| matches!(kind, MainContentHitKind::GitHubLabel(i) if *i == row_index),
        );

        // Clicking the label selects the row for help without opening a popover.
        app.handle_mouse_event(mouse(
            MouseEventKind::Down(MouseButton::Left),
            label_hit.area.x + 1,
            label_hit.area.y,
        ));
        assert_eq!(app.settings.github_index, row_index, "{action:?}");
        assert!(app.settings.popover.is_none(), "{action:?}");

        // Clicking [value] opens the popover anchored directly to the value box.
        app.handle_mouse_event(mouse(
            MouseEventKind::Down(MouseButton::Left),
            value_hit.area.x,
            value_hit.area.y,
        ));
        let _ = render_to_buffer(&mut app, root_area.width, root_area.height);
        match text_field {
            Some(expected_field) => assert!(
                matches!(
                    app.settings.popover,
                    Some(SettingsPopover::GitHubText { field, .. }) if field == expected_field
                ),
                "{action:?}: {:?}",
                app.settings.popover
            ),
            None => assert!(
                matches!(
                    app.settings.popover,
                    Some(SettingsPopover::GitHubPicker { action: a, .. }) if a == action
                ),
                "{action:?}: {:?}",
                app.settings.popover
            ),
        }
        let body = popover_hit(&app, |kind| {
            matches!(kind, PopoverHitKind::SettingsPopoverBody)
        });
        let expected = anchored_rect(value_hit.area, body.area.width, body.area.height, root_area);
        assert_eq!(body.area, expected, "mouse anchor for {action:?}");
        assert_eq!(body.area.x, value_hit.area.x, "{action:?}");
        assert_ne!(
            body.area,
            centered_rect(body.area.width, body.area.height, root_area),
            "{action:?} must be anchored, not centered"
        );
        if text_field.is_some() {
            assert_eq!(body.area.height, DIALOG_TEXT_BOX_ROWS + 2, "{action:?}");
            assert_eq!(body.area.width, 72.min(root_area.width), "{action:?}");
        }
        app.handle_settings_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(app.settings.popover.is_none());

        // Keyboard Enter and Space anchor identically to mouse click.
        for key in [KeyCode::Enter, KeyCode::Char(' ')] {
            app.select_github_index(row_index);
            app.handle_settings_key(KeyEvent::new(key, KeyModifiers::NONE));
            let _ = render_to_buffer(&mut app, root_area.width, root_area.height);
            let kb_body = popover_hit(&app, |kind| {
                matches!(kind, PopoverHitKind::SettingsPopoverBody)
            });
            assert_eq!(
                kb_body.area, body.area,
                "keyboard {key:?} anchor mismatch for {action:?}"
            );
            app.handle_settings_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
            assert!(app.settings.popover.is_none());
        }
    }
}

#[test]
fn settings_label_definitions_popover_anchors_to_value_column_and_flips_above() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.set_side_panel_visible(false);
    app.open_core_tab(MainView::Settings);
    app.settings.selection = SettingsSelection::Action(SettingsAction::LabelDefinitions);

    let root_area = Rect::new(0, 0, 180, 44);
    let buffer = render_to_buffer(&mut app, root_area.width, root_area.height);
    let row_hit = main_hit(&app, |kind| {
        matches!(
            kind,
            MainContentHitKind::SettingsAction(SettingsAction::LabelDefinitions)
        )
    });
    let (bracket_x, _) =
        text_position_in_row(&buffer, "[", row_hit.area.y).expect("Label definitions [value]");
    let expected_anchor = Rect::new(
        bracket_x,
        row_hit.area.y,
        row_hit.area.right().saturating_sub(bracket_x),
        1,
    );
    let expected = anchored_rect(
        expected_anchor,
        72.min(root_area.width),
        (DIALOG_TEXT_BOX_ROWS + 2).min(root_area.height),
        root_area,
    );
    assert_eq!(expected.height, 5);
    assert_eq!(expected.width, 72);
    assert_eq!(
        expected.bottom(),
        row_hit.area.y,
        "Label definitions under Workflow sits in the lower half of the 180x44 viewport and should flip above its row"
    );
    assert_ne!(
        expected,
        centered_rect(expected.width, expected.height, root_area)
    );

    // Mouse click on the row opens anchored to [value].
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        row_hit.area.x + 2,
        row_hit.area.y,
    ));
    assert!(matches!(
        app.settings.popover,
        Some(SettingsPopover::LabelDefinitions { .. })
    ));
    let _ = render_to_buffer(&mut app, root_area.width, root_area.height);
    let mouse_body = popover_hit(&app, |kind| {
        matches!(kind, PopoverHitKind::SettingsPopoverBody)
    });
    assert_eq!(mouse_body.area, expected);
    app.handle_settings_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
    assert!(app.settings.popover.is_none());

    // Keyboard Enter and Space anchor identically.
    for key in [KeyCode::Enter, KeyCode::Char(' ')] {
        app.settings.selection = SettingsSelection::Action(SettingsAction::LabelDefinitions);
        app.handle_settings_key(KeyEvent::new(key, KeyModifiers::NONE));
        assert!(matches!(
            app.settings.popover,
            Some(SettingsPopover::LabelDefinitions { .. })
        ));
        let _ = render_to_buffer(&mut app, root_area.width, root_area.height);
        let kb_body = popover_hit(&app, |kind| {
            matches!(kind, PopoverHitKind::SettingsPopoverBody)
        });
        assert_eq!(kb_body.area, expected, "key {key:?}");
        app.handle_settings_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(app.settings.popover.is_none());
    }
}

#[test]
fn settings_popovers_clamp_flip_above_and_fall_back_to_centered() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.set_side_panel_visible(false);
    open_github_settings_page(&mut app);

    // Narrow terminal clamps wide Default workflow picker and text editor within root bounds.
    let narrow_root = Rect::new(0, 0, 80, 36);
    for (row_index, action) in [
        (8usize, SettingsAction::GitHubDefaultWorkflow),
        (4, SettingsAction::GitHubRepo),
    ] {
        app.select_github_index(row_index);
        let _ = render_to_buffer(&mut app, narrow_root.width, narrow_root.height);
        let value_hit = main_hit(
            &app,
            |kind| matches!(kind, MainContentHitKind::SettingsAction(a) if *a == action),
        );
        app.handle_settings_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        let _ = render_to_buffer(&mut app, narrow_root.width, narrow_root.height);
        let body = popover_hit(&app, |kind| {
            matches!(kind, PopoverHitKind::SettingsPopoverBody)
        });
        assert!(
            value_hit.area.x.saturating_add(body.area.width) > narrow_root.right(),
            "test setup expects clamping for {action:?}"
        );
        assert_eq!(
            body.area,
            anchored_rect(
                value_hit.area,
                body.area.width,
                body.area.height,
                narrow_root
            ),
            "{action:?}"
        );
        assert!(body.area.x >= narrow_root.x && body.area.right() <= narrow_root.right());
        assert!(body.area.y >= narrow_root.y && body.area.bottom() <= narrow_root.bottom());
        assert_eq!(body.area.right(), narrow_root.right(), "{action:?}");
        app.handle_settings_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
    }

    // Short terminal flips lower Git & GitHub rows above their anchor.
    let short_root = Rect::new(0, 0, 120, 18);
    app.select_github_index(9);
    let _ = render_to_buffer(&mut app, short_root.width, short_root.height);
    let value_hit = main_hit(&app, |kind| {
        matches!(
            kind,
            MainContentHitKind::SettingsAction(SettingsAction::GitHubCreateLabels)
        )
    });
    app.handle_settings_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    let _ = render_to_buffer(&mut app, short_root.width, short_root.height);
    let body = popover_hit(&app, |kind| {
        matches!(kind, PopoverHitKind::SettingsPopoverBody)
    });
    assert_eq!(
        body.area.bottom(),
        value_hit.area.y,
        "bottom Git & GitHub row in a short terminal must flip above its anchor"
    );
    assert_eq!(
        body.area,
        anchored_rect(value_hit.area, 72.min(short_root.width), 5, short_root)
    );
    app.handle_settings_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));

    // Missing anchor (Settings is not the active tab) falls back to centered_rect.
    let fallback_root = Rect::new(0, 0, 120, 36);
    app.open_core_tab(MainView::Dashboard);
    assert_eq!(
        app.settings_popover_rect(40, 5, fallback_root),
        centered_rect(40, 5, fallback_root)
    );
    for popover in [
        SettingsPopover::GitHubPicker {
            action: SettingsAction::GitHubPrMode,
            selected: 0,
        },
        SettingsPopover::GitHubText {
            field: GitHubSettingsField::Repo,
            edit: DialogTextEditState::new(),
        },
        SettingsPopover::LabelDefinitions {
            edit: DialogTextEditState::new(),
        },
    ] {
        app.settings.popover = Some(popover);
        let _ = render_to_buffer(&mut app, fallback_root.width, fallback_root.height);
        let body = popover_hit(&app, |kind| {
            matches!(kind, PopoverHitKind::SettingsPopoverBody)
        });
        assert_eq!(
            body.area,
            centered_rect(body.area.width, body.area.height, fallback_root)
        );
    }
    app.settings.popover = None;
}

#[test]
fn settings_popover_body_consumes_inside_clicks_and_outside_click_dismisses() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.set_side_panel_visible(false);
    open_github_settings_page(&mut app);

    let root_area = Rect::new(0, 0, 180, 44);
    let _ = render_to_buffer(&mut app, root_area.width, root_area.height);

    // 1. Anchored PR base branch text editor overlaps PR UI preview toggle.
    assert!(app.pr_ui_preview);
    let pr_base_hit = main_hit(&app, |kind| {
        matches!(
            kind,
            MainContentHitKind::SettingsAction(SettingsAction::GitHubPrBase)
        )
    });
    let pr_ui_preview_hit = main_hit(&app, |kind| {
        matches!(
            kind,
            MainContentHitKind::SettingsAction(SettingsAction::GitPrUiPreview)
        )
    });
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        pr_base_hit.area.x,
        pr_base_hit.area.y,
    ));
    let _ = render_to_buffer(&mut app, root_area.width, root_area.height);
    let body = popover_hit(&app, |kind| {
        matches!(kind, PopoverHitKind::SettingsPopoverBody)
    });
    assert!(
        point_in_rect(
            pr_ui_preview_hit.area.x,
            pr_ui_preview_hit.area.y,
            body.area
        ),
        "PR base branch popover should overlap PR UI preview"
    );

    // Clicking inside the text box (on the overlapped toggle and on borders) keeps it open
    // without mutating PR UI preview.
    for (x, y) in [
        (pr_ui_preview_hit.area.x, pr_ui_preview_hit.area.y),
        (body.area.x + 2, body.area.y + 2),
        (body.area.x + 1, body.area.y),
        (body.area.x + 1, body.area.bottom() - 1),
    ] {
        app.handle_mouse_event(mouse(MouseEventKind::Down(MouseButton::Left), x, y));
        assert!(
            matches!(
                app.settings.popover,
                Some(SettingsPopover::GitHubText {
                    field: GitHubSettingsField::PrBase,
                    ..
                })
            ),
            "inside click ({x}, {y}) dismissed PR base popover"
        );
        assert!(
            app.pr_ui_preview,
            "inside click ({x}, {y}) toggled PR UI preview"
        );
    }

    // Outside click dismisses the text editor.
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        root_area.right() - 2,
        body.area.y,
    ));
    assert!(app.settings.popover.is_none());
    assert!(app.pr_ui_preview);

    // 2. Anchored Repository text editor overlaps GitHub integration toggle.
    assert!(!app.github_settings.enabled);
    let _ = render_to_buffer(&mut app, root_area.width, root_area.height);
    let repo_hit = main_hit(&app, |kind| {
        matches!(
            kind,
            MainContentHitKind::SettingsAction(SettingsAction::GitHubRepo)
        )
    });
    let enabled_hit = main_hit(&app, |kind| {
        matches!(
            kind,
            MainContentHitKind::SettingsAction(SettingsAction::GitHubEnabled)
        )
    });
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        repo_hit.area.x,
        repo_hit.area.y,
    ));
    let _ = render_to_buffer(&mut app, root_area.width, root_area.height);
    let body = popover_hit(&app, |kind| {
        matches!(kind, PopoverHitKind::SettingsPopoverBody)
    });
    assert!(point_in_rect(
        enabled_hit.area.x,
        enabled_hit.area.y,
        body.area
    ));
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        enabled_hit.area.x,
        enabled_hit.area.y,
    ));
    assert!(matches!(
        app.settings.popover,
        Some(SettingsPopover::GitHubText {
            field: GitHubSettingsField::Repo,
            ..
        })
    ));
    assert!(!app.github_settings.enabled);
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        root_area.right() - 2,
        body.area.y,
    ));
    assert!(app.settings.popover.is_none());

    // 3. Anchored Destination picker: border clicks stay open and protect underlying
    // Push current branch toggle; option click commits; outside click dismisses.
    let remote_before = app.remote_push_after_task_delivery;
    assert_eq!(app.github_settings.pr_mode, GitHubPrMode::DirectApply);
    let _ = render_to_buffer(&mut app, root_area.width, root_area.height);
    let dest_hit = main_hit(&app, |kind| {
        matches!(
            kind,
            MainContentHitKind::SettingsAction(SettingsAction::GitHubPrMode)
        )
    });
    let push_hit = main_hit(&app, |kind| {
        matches!(
            kind,
            MainContentHitKind::SettingsAction(SettingsAction::GitRemotePushAfterTaskDelivery)
        )
    });
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        dest_hit.area.x,
        dest_hit.area.y,
    ));
    let _ = render_to_buffer(&mut app, root_area.width, root_area.height);
    let body = popover_hit(&app, |kind| {
        matches!(kind, PopoverHitKind::SettingsPopoverBody)
    });
    assert!(point_in_rect(push_hit.area.x, push_hit.area.y, body.area));
    for (x, y) in [
        (push_hit.area.x, push_hit.area.y),
        (body.area.x + 1, body.area.y),
        (body.area.x + 1, body.area.bottom() - 1),
    ] {
        app.handle_mouse_event(mouse(MouseEventKind::Down(MouseButton::Left), x, y));
        assert!(
            matches!(
                app.settings.popover,
                Some(SettingsPopover::GitHubPicker {
                    action: SettingsAction::GitHubPrMode,
                    ..
                })
            ),
            "border click ({x}, {y}) dismissed Destination picker"
        );
        assert_eq!(
            app.remote_push_after_task_delivery, remote_before,
            "border click ({x}, {y}) mutated Push current branch"
        );
    }

    // Clicking an option row commits the choice.
    let option = popover_hit(&app, |kind| matches!(kind, PopoverHitKind::GitHubOption(1)));
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        option.area.x,
        option.area.y,
    ));
    assert!(app.settings.popover.is_none());
    assert_eq!(app.github_settings.pr_mode, GitHubPrMode::PullRequest);

    // Reopen and verify outside click dismisses without changing the value.
    let _ = render_to_buffer(&mut app, root_area.width, root_area.height);
    let dest_hit = main_hit(&app, |kind| {
        matches!(
            kind,
            MainContentHitKind::SettingsAction(SettingsAction::GitHubPrMode)
        )
    });
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        dest_hit.area.x,
        dest_hit.area.y,
    ));
    let _ = render_to_buffer(&mut app, root_area.width, root_area.height);
    let body = popover_hit(&app, |kind| {
        matches!(kind, PopoverHitKind::SettingsPopoverBody)
    });
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        root_area.right() - 2,
        body.area.y,
    ));
    assert!(app.settings.popover.is_none());
    assert_eq!(app.github_settings.pr_mode, GitHubPrMode::PullRequest);
}

#[test]
fn settings_anchored_popovers_render_without_io() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.set_side_panel_visible(false);
    open_github_settings_page(&mut app);

    {
        let _guard = super::super::guarded_fs::forbid_io();

        // Anchored GitHubPicker (Destination and Default workflow) and GitHubText (Repository).
        for row_index in [0usize, 8, 4] {
            app.select_github_index(row_index);
            app.handle_settings_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
            for (width, height) in [(180u16, 44u16), (64, 18)] {
                let _cold = render_to_buffer(&mut app, width, height);
                let _warm = render_to_buffer(&mut app, width, height);
            }
            app.handle_settings_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        }

        // Anchored LabelDefinitions on Settings -> General.
        app.handle_settings_key(KeyEvent::new(KeyCode::Char('g'), KeyModifiers::NONE));
        app.settings.selection = SettingsSelection::Action(SettingsAction::LabelDefinitions);
        app.handle_settings_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        for (width, height) in [(180u16, 44u16), (64, 18)] {
            let _cold = render_to_buffer(&mut app, width, height);
            let _warm = render_to_buffer(&mut app, width, height);
        }
        app.handle_settings_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
    }
}

#[test]
fn settings_preferences_places_label_definitions_under_workflow_after_task_labeling() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.set_side_panel_visible(false);
    app.open_core_tab(MainView::Settings);

    let buffer = render_to_buffer(&mut app, 180, 60);
    let preference = app.layout.preference_panels[0];
    let inner_x = preference.x.saturating_add(1);
    let inner_width = preference.width.saturating_sub(2);
    let inner_top = preference.y.saturating_add(1);
    let inner_bottom = preference.bottom().saturating_sub(1);

    let pref_row_y = |predicate: fn(&str) -> bool, label: &str| -> u16 {
        (inner_top..inner_bottom)
            .find(|&y| predicate(&buffer_row_text(&buffer, y, inner_x, inner_width)))
            .unwrap_or_else(|| {
                panic!(
                    "Preferences row {label:?} not found in:\n{}",
                    buffer_to_text(&buffer)
                )
            })
    };

    let workflow_y = pref_row_y(|row| row.trim() == "Workflow", "Workflow");
    let plan_classification_y = pref_row_y(
        |row| row.starts_with("  Plan classification"),
        "Plan classification",
    );
    let task_labeling_y = pref_row_y(|row| row.starts_with("  Task labeling"), "Task labeling");
    let label_defs_y = pref_row_y(
        |row| row.starts_with("  Label definitions"),
        "Label definitions",
    );
    let replan_y = pref_row_y(
        |row| row.starts_with("  Minimum replan difficulty"),
        "Minimum replan difficulty",
    );
    let workspace_y = pref_row_y(|row| row.trim() == "Workspace", "Workspace");
    let theme_y = pref_row_y(|row| row.starts_with("  Theme"), "Theme");
    let model_images_y = pref_row_y(|row| row.starts_with("  Model images"), "Model images");
    let save_defaults_y = pref_row_y(
        |row| row.starts_with("  [Save as global defaults]"),
        "Save as global defaults",
    );
    let onboarding_y = pref_row_y(
        |row| row.starts_with("  First-use onboarding"),
        "First-use onboarding",
    );

    assert!(workflow_y < plan_classification_y);
    assert!(plan_classification_y < task_labeling_y);
    assert_eq!(label_defs_y, task_labeling_y + 1);
    assert_eq!(replan_y, label_defs_y + 1);
    assert!(replan_y < workspace_y);
    assert!(workspace_y < theme_y);
    assert!(theme_y < model_images_y);
    assert!(model_images_y < save_defaults_y);
    assert!(save_defaults_y < onboarding_y);
    assert_eq!(
        onboarding_y + 1,
        inner_bottom,
        "Workspace should end with First-use onboarding"
    );

    // Label definitions keeps standard 2-space indent, colored-square preview, and no trailing hint.
    let label_defs_row = buffer_row_text(&buffer, label_defs_y, inner_x, inner_width);
    assert!(
        label_defs_row.starts_with("  Label definitions"),
        "{label_defs_row:?}"
    );
    assert!(label_defs_row.contains("[■ "), "{label_defs_row:?}");
    let after_bracket = label_defs_row
        .rsplit_once(']')
        .expect("closing bracket on Label definitions row")
        .1;
    assert!(
        after_bracket.trim().is_empty(),
        "Label definitions should not render a trailing muted hint: {label_defs_row:?}"
    );
}

#[test]
fn settings_preferences_navigation_traverses_label_definitions_and_clamps_at_onboarding() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.set_side_panel_visible(false);
    app.open_core_tab(MainView::Settings);

    let _ = render_to_buffer(&mut app, 180, 60);
    let preference = app.layout.preference_panels[0];
    let wheel_x = preference.x + 1;
    let wheel_y = preference.y + 1;

    assert_eq!(
        preference_actions().last(),
        Some(SettingsAction::RerunOnboarding)
    );

    // Keyboard Down/Up traverses PlanClassification <-> TaskLabeling <-> LabelDefinitions <-> MinimumReplanDifficulty.
    app.settings.selection = SettingsSelection::Action(SettingsAction::PlanClassification);
    for expected in [
        SettingsAction::TaskLabeling,
        SettingsAction::LabelDefinitions,
        SettingsAction::MinimumReplanDifficulty,
    ] {
        app.handle_settings_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        assert_eq!(app.settings.selection, SettingsSelection::Action(expected));
    }
    for expected in [
        SettingsAction::LabelDefinitions,
        SettingsAction::TaskLabeling,
        SettingsAction::PlanClassification,
    ] {
        app.handle_settings_key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE));
        assert_eq!(app.settings.selection, SettingsSelection::Action(expected));
    }

    // Mouse wheel over Preferences traverses the same Workflow order.
    for expected in [
        SettingsAction::TaskLabeling,
        SettingsAction::LabelDefinitions,
        SettingsAction::MinimumReplanDifficulty,
    ] {
        app.handle_mouse_event(mouse(MouseEventKind::ScrollDown, wheel_x, wheel_y));
        assert_eq!(app.settings.selection, SettingsSelection::Action(expected));
    }
    for expected in [
        SettingsAction::LabelDefinitions,
        SettingsAction::TaskLabeling,
        SettingsAction::PlanClassification,
    ] {
        app.handle_mouse_event(mouse(MouseEventKind::ScrollUp, wheel_x, wheel_y));
        assert_eq!(app.settings.selection, SettingsSelection::Action(expected));
    }

    // Both keyboard and mouse wheel clamp at First-use onboarding at the bottom of Preferences.
    app.settings.selection = SettingsSelection::Action(SettingsAction::SaveGlobalDefaults);
    app.handle_settings_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
    assert_eq!(
        app.settings.selection,
        SettingsSelection::Action(SettingsAction::RerunOnboarding)
    );
    app.handle_settings_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
    assert_eq!(
        app.settings.selection,
        SettingsSelection::Action(SettingsAction::RerunOnboarding)
    );
    app.handle_mouse_event(mouse(MouseEventKind::ScrollDown, wheel_x, wheel_y));
    assert_eq!(
        app.settings.selection,
        SettingsSelection::Action(SettingsAction::RerunOnboarding)
    );
    app.handle_mouse_event(mouse(MouseEventKind::ScrollUp, wheel_x, wheel_y));
    assert_eq!(
        app.settings.selection,
        SettingsSelection::Action(SettingsAction::SaveGlobalDefaults)
    );
    app.handle_mouse_event(mouse(MouseEventKind::ScrollDown, wheel_x, wheel_y));
    assert_eq!(
        app.settings.selection,
        SettingsSelection::Action(SettingsAction::RerunOnboarding)
    );
}

#[test]
fn settings_label_definitions_stays_editable_when_task_labeling_and_classification_disabled() {
    for classification_enabled in [true, false] {
        let (_temp, root) = temp_root();
        write_forgra_config(
            &root,
            &serde_json::json!({
                "labeling": {"enabled": false},
                "classification": {"enabled": classification_enabled},
            })
            .to_string(),
        );
        let mut app = test_app(root.clone());
        app.set_side_panel_visible(false);
        app.open_core_tab(MainView::Settings);
        app.settings.selection = SettingsSelection::Action(SettingsAction::TaskLabeling);

        assert!(!app.settings_labeling_enabled());
        assert_eq!(
            app.settings_classification_enabled(),
            classification_enabled
        );
        assert!(
            !app.settings_action_disabled(SettingsAction::LabelDefinitions),
            "Label definitions must remain enabled (classification_enabled={classification_enabled})"
        );

        let buffer = render_to_buffer(&mut app, 180, 60);
        let text = buffer_to_text(&buffer);
        assert!(
            text.contains("Skips automatic task labeling after Plan."),
            "{text}"
        );
        let (label_x, label_y) = text_position(&buffer, "Label definitions").unwrap();
        assert_eq!(
            buffer[(label_x, label_y)].fg,
            app.palette.text,
            "Label definitions should use normal text style, not muted"
        );
        assert_ne!(buffer[(label_x, label_y)].fg, app.palette.muted);

        let label_hit = main_hit(&app, |kind| {
            matches!(
                kind,
                MainContentHitKind::SettingsAction(SettingsAction::LabelDefinitions)
            )
        });
        assert_eq!(label_hit.area.y, label_y);

        // Keyboard and mouse-wheel navigation land on Label definitions instead of skipping it.
        app.handle_settings_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        assert_eq!(
            app.settings.selection,
            SettingsSelection::Action(SettingsAction::LabelDefinitions)
        );
        app.handle_settings_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        assert_eq!(
            app.settings.selection,
            SettingsSelection::Action(SettingsAction::MinimumReplanDifficulty)
        );
        app.handle_settings_key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE));
        assert_eq!(
            app.settings.selection,
            SettingsSelection::Action(SettingsAction::LabelDefinitions)
        );

        let preference = app.layout.preference_panels[0];
        app.settings.selection = SettingsSelection::Action(SettingsAction::TaskLabeling);
        app.handle_mouse_event(mouse(
            MouseEventKind::ScrollDown,
            preference.x + 1,
            preference.y + 1,
        ));
        assert_eq!(
            app.settings.selection,
            SettingsSelection::Action(SettingsAction::LabelDefinitions)
        );
        app.handle_mouse_event(mouse(
            MouseEventKind::ScrollDown,
            preference.x + 1,
            preference.y + 1,
        ));
        assert_eq!(
            app.settings.selection,
            SettingsSelection::Action(SettingsAction::MinimumReplanDifficulty)
        );
        app.handle_mouse_event(mouse(
            MouseEventKind::ScrollUp,
            preference.x + 1,
            preference.y + 1,
        ));
        assert_eq!(
            app.settings.selection,
            SettingsSelection::Action(SettingsAction::LabelDefinitions)
        );

        // Enter opens Label definitions popover.
        app.handle_settings_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(matches!(
            app.settings.popover,
            Some(SettingsPopover::LabelDefinitions { .. })
        ));
        app.handle_settings_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(app.settings.popover.is_none());

        // Mouse click opens Label definitions popover, and submitting updated tokens persists to .forgra/tui.json.
        app.handle_mouse_event(mouse(
            MouseEventKind::Down(MouseButton::Left),
            label_hit.area.x + 2,
            label_hit.area.y,
        ));
        let initial_len = match &app.settings.popover {
            Some(SettingsPopover::LabelDefinitions { edit }) => edit.text.chars().count(),
            other => panic!("expected LabelDefinitions popover, got {other:?}"),
        };
        for _ in 0..initial_len {
            app.handle_settings_key(KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE));
        }
        app.handle_settings_paste("triage=cyan urgent=#ff5555");
        app.handle_settings_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(app.settings.popover.is_none());
        assert!(app.error_message.is_none());
        assert_eq!(app.label_definitions.len(), 2);
        assert_eq!(app.label_definitions[0].name, "triage");
        assert_eq!(app.label_definitions[0].color, Color::Cyan);
        assert_eq!(app.label_definitions[1].name, "urgent");
        assert_eq!(app.label_definitions[1].color, Color::Rgb(255, 85, 85));

        let saved: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(tui_config_path(&root)).unwrap()).unwrap();
        assert_eq!(saved["labels"][0]["name"], "triage");
        assert_eq!(saved["labels"][0]["color"], "cyan");
        assert_eq!(saved["labels"][1]["name"], "urgent");
        assert_eq!(saved["labels"][1]["color"], "#ff5555");
    }
}

#[test]
fn settings_task_labeling_and_label_definitions_render_and_navigate_without_io() {
    for labeling_enabled in [true, false] {
        let (_temp, root) = temp_root();
        write_forgra_config(
            &root,
            &serde_json::json!({"labeling": {"enabled": labeling_enabled}}).to_string(),
        );
        let mut app = test_app(root);
        app.set_side_panel_visible(false);
        app.open_core_tab(MainView::Settings);
        app.settings.selection = SettingsSelection::Action(SettingsAction::TaskLabeling);

        {
            let _guard = super::super::guarded_fs::forbid_io();
            for _pass in 0..2 {
                let _buffer = render_to_buffer(&mut app, 180, 60);
                let preference = app.layout.preference_panels[0];
                app.handle_settings_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
                assert_eq!(
                    app.settings.selection,
                    SettingsSelection::Action(SettingsAction::LabelDefinitions)
                );
                let _buffer = render_to_buffer(&mut app, 180, 60);
                app.handle_settings_key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE));
                assert_eq!(
                    app.settings.selection,
                    SettingsSelection::Action(SettingsAction::TaskLabeling)
                );
                app.handle_mouse_event(mouse(
                    MouseEventKind::ScrollDown,
                    preference.x + 1,
                    preference.y + 1,
                ));
                assert_eq!(
                    app.settings.selection,
                    SettingsSelection::Action(SettingsAction::LabelDefinitions)
                );
                let _buffer = render_to_buffer(&mut app, 180, 60);
                app.handle_mouse_event(mouse(
                    MouseEventKind::ScrollUp,
                    preference.x + 1,
                    preference.y + 1,
                ));
                assert_eq!(
                    app.settings.selection,
                    SettingsSelection::Action(SettingsAction::TaskLabeling)
                );
            }
        }
    }
}

#[test]
fn settings_general_groups_dividers_alignment_and_disk_free_repaints() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.set_side_panel_visible(false);
    app.open_core_tab(MainView::Settings);

    let role_index = |target| {
        settings_roles()
            .iter()
            .position(|info| info.role == target)
            .expect("role index")
    };
    assert_eq!(
        app.settings.selection,
        SettingsSelection::Role(role_index(HarnessRole::WorkflowPlan)),
        "fresh Settings must select plan"
    );

    let expected_ids = [
        "plan",
        "classification",
        "labeling",
        "replan",
        "refactor",
        "ask",
        "explain",
        "ui_preview",
        "git",
        "git_conflict_resolution",
    ];

    let _guard = super::super::guarded_fs::forbid_io();
    for icon_mode in [IconMode::Unicode, IconMode::Nerd, IconMode::Ascii] {
        app.icon_mode = icon_mode;
        let glyph = if icon_mode == IconMode::Ascii {
            "-"
        } else {
            "─"
        };

        // Wide (180x50), medium (90x44), and narrow stacked (70x44) show all 10 roles + 2 dividers.
        for (width, height) in [(180u16, 50u16), (90, 44), (70, 44)] {
            for pass in 0..2 {
                let buffer = render_to_buffer(&mut app, width, height);
                let general_area = app.layout.role_panels[0];
                assert_eq!(
                    general_area.height, 15,
                    "{icon_mode:?} {width}x{height} pass {pass}"
                );
                let inner_x = general_area.x + 1;
                let inner_width = general_area.width.saturating_sub(2);
                let inner_y = general_area.y + 1;

                let row_texts: Vec<String> = (0..13u16)
                    .map(|offset| buffer_row_text(&buffer, inner_y + offset, inner_x, inner_width))
                    .collect();
                assert!(
                    row_texts[0].starts_with("Role"),
                    "{icon_mode:?} {width}x{height}: {row_texts:#?}"
                );
                let expected_rule = glyph.repeat(usize::from(inner_width));
                assert_eq!(
                    row_texts[6], expected_rule,
                    "first divider at {icon_mode:?} {width}x{height}"
                );
                assert_eq!(
                    row_texts[10], expected_rule,
                    "second divider at {icon_mode:?} {width}x{height}"
                );

                // Every cell of both divider rows uses the muted style.
                for divider_offset in [6u16, 10u16] {
                    let y = inner_y + divider_offset;
                    for x in inner_x..inner_x + inner_width {
                        let cell = &buffer[(x, y)];
                        assert_eq!(cell.symbol(), glyph);
                        assert_eq!(cell.fg, app.palette.muted);
                    }
                    assert!(
                        !app.layout
                            .main_content_hits
                            .iter()
                            .any(|hit| hit.area.y == y),
                        "divider row y={y} must have no hit targets"
                    );
                }

                // Exact role order across all three groups (accounting for narrow Role truncation).
                let first_harness_x = app
                    .layout
                    .main_content_hits
                    .iter()
                    .find_map(|hit| match hit.kind {
                        MainContentHitKind::SettingsCell {
                            role_index: idx,
                            column: SettingsColumn::Harness,
                        } if idx == role_index(HarnessRole::WorkflowPlan) => Some(hit.area.x),
                        _ => None,
                    })
                    .expect("plan Harness cell hit");
                let role_col_width =
                    usize::from(first_harness_x.saturating_sub(inner_x).saturating_sub(1));
                let role_offsets = [1usize, 2, 3, 4, 5, 7, 8, 9, 11, 12];
                for (&offset, &expected_id) in role_offsets.iter().zip(&expected_ids) {
                    let expected_cell =
                        crate::tui::truncate_display_width(expected_id, role_col_width);
                    if width >= 90 {
                        assert_eq!(expected_cell, expected_id);
                    }
                    let first_token = row_texts[offset].split_whitespace().next().unwrap_or("");
                    assert_eq!(
                        first_token, expected_cell,
                        "{icon_mode:?} {width}x{height} row {offset}: {:?}",
                        row_texts[offset]
                    );
                    let row_y = inner_y + offset as u16;
                    let expected_role_idx = settings_roles()
                        .iter()
                        .position(|info| info.id == expected_id)
                        .expect("expected role index");
                    assert!(
                        app.layout.main_content_hits.iter().any(|hit| {
                            hit.area.y == row_y
                                && matches!(
                                    hit.kind,
                                    MainContentHitKind::SettingsCell { role_index, .. }
                                        if role_index == expected_role_idx
                                )
                        }),
                        "missing cell hit for {expected_id} on row y={row_y} at {width}x{height}"
                    );
                }

                // Shared column alignment across all three groups under wide compaction.
                if width >= 180 {
                    let column_xs = |target_role: HarnessRole| -> Vec<(SettingsColumn, u16, u16)> {
                        let idx = role_index(target_role);
                        let mut cols: Vec<_> = app
                            .layout
                            .main_content_hits
                            .iter()
                            .filter_map(|hit| match hit.kind {
                                MainContentHitKind::SettingsCell { role_index, column }
                                    if role_index == idx =>
                                {
                                    Some((column, hit.area.x, hit.area.width))
                                }
                                _ => None,
                            })
                            .collect();
                        cols.sort_by_key(|(col, _, _)| col.index());
                        cols
                    };
                    let plan_cols = column_xs(HarnessRole::WorkflowPlan);
                    assert_eq!(plan_cols.len(), 5);
                    for role in [
                        HarnessRole::Refactor,
                        HarnessRole::WorkflowAsk,
                        HarnessRole::UiPreview,
                        HarnessRole::Git,
                        HarnessRole::ConflictResolution,
                    ] {
                        assert_eq!(
                            column_xs(role),
                            plan_cols,
                            "column alignment mismatch for {role:?} at {width}x{height}"
                        );
                    }
                }
            }
        }

        // Short viewport (80x24) renders cleanly (cold and warm) and keeps selected role visible.
        for role in [
            HarnessRole::WorkflowPlan,
            HarnessRole::Refactor,
            HarnessRole::WorkflowAsk,
            HarnessRole::Git,
            HarnessRole::ConflictResolution,
        ] {
            app.settings.selection = SettingsSelection::Role(role_index(role));
            for _ in 0..2 {
                let buffer = render_to_buffer(&mut app, 80, 24);
                let general_area = app.layout.role_panels[0];
                assert!(
                    general_area.height < 15,
                    "80x24 viewport should exercise scrolled General panel, got height {}",
                    general_area.height
                );
                let inner_x = general_area.x + 1;
                let inner_width = general_area.width.saturating_sub(2);
                let inner_y = general_area.y + 1;
                let inner_height = general_area.height.saturating_sub(2);
                let visible: Vec<String> = (0..inner_height)
                    .map(|offset| buffer_row_text(&buffer, inner_y + offset, inner_x, inner_width))
                    .collect();
                let id = crate::harness_config::role_id(role);
                let selected_idx = role_index(role);
                let selected_harness = app
                    .layout
                    .main_content_hits
                    .iter()
                    .find(|hit| {
                        matches!(
                            hit.kind,
                            MainContentHitKind::SettingsCell {
                                role_index,
                                column: SettingsColumn::Harness,
                            } if role_index == selected_idx
                        )
                    })
                    .unwrap_or_else(|| {
                        panic!(
                            "short 80x24 viewport lost cell hit for {id} ({icon_mode:?}): {visible:#?}"
                        )
                    });
                let role_col_width = usize::from(
                    selected_harness
                        .area
                        .x
                        .saturating_sub(inner_x)
                        .saturating_sub(1),
                );
                let expected_cell = crate::tui::truncate_display_width(id, role_col_width);
                assert!(
                    visible
                        .iter()
                        .any(|row| row.split_whitespace().next() == Some(expected_cell.as_str())),
                    "short 80x24 viewport lost selected role {id} ({icon_mode:?}): {visible:#?}"
                );
            }
        }
        app.settings.selection = SettingsSelection::Role(role_index(HarnessRole::WorkflowPlan));
    }
}

#[test]
fn settings_general_navigation_wheel_and_clicks_skip_dividers() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.set_side_panel_visible(false);
    app.open_core_tab(MainView::Settings);

    let role_index = |target| {
        settings_roles()
            .iter()
            .position(|info| info.role == target)
            .expect("role index")
    };

    let _buffer = render_to_buffer(&mut app, 180, 50);
    assert_eq!(app.settings.layout_mode, SettingsLayoutMode::Paired);
    assert_eq!(
        app.settings.selection,
        SettingsSelection::Role(role_index(HarnessRole::WorkflowPlan))
    );

    // Up from `plan` wraps to Plan Difficulty `1–3` (Review by default).
    app.handle_settings_key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE));
    assert_eq!(
        app.settings.selection,
        SettingsSelection::Role(role_index(HarnessRole::ReviewLow))
    );

    // Reset to `plan`, then step Down across every General role (skipping both dividers)
    // and into Plan Difficulty (9–10 Implement) through Preferences.
    app.settings.selection = SettingsSelection::Role(role_index(HarnessRole::WorkflowPlan));
    let expected_forward = [
        HarnessRole::Classification,
        HarnessRole::Labeling,
        HarnessRole::Replan,
        HarnessRole::Refactor,
        HarnessRole::WorkflowAsk,
        HarnessRole::Explain,
        HarnessRole::UiPreview,
        HarnessRole::Git,
        HarnessRole::ConflictResolution,
        HarnessRole::ImplementXHigh,
        HarnessRole::ImplementHigh,
        HarnessRole::ImplementMedium,
        HarnessRole::ImplementLow,
    ];
    for expected in expected_forward {
        app.handle_settings_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        assert_eq!(
            app.settings.selection,
            SettingsSelection::Role(role_index(expected)),
            "Down expected {expected:?}"
        );
    }
    app.handle_settings_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
    assert_eq!(
        app.settings.selection,
        SettingsSelection::Action(settings_first_action())
    );

    // Reverse Up from `ImplementXHigh` back to `plan` skips both dividers cleanly.
    app.settings.selection = SettingsSelection::Role(role_index(HarnessRole::ImplementXHigh));
    let expected_backward = [
        HarnessRole::ConflictResolution,
        HarnessRole::Git,
        HarnessRole::UiPreview,
        HarnessRole::Explain,
        HarnessRole::WorkflowAsk,
        HarnessRole::Refactor,
        HarnessRole::Replan,
        HarnessRole::Labeling,
        HarnessRole::Classification,
        HarnessRole::WorkflowPlan,
    ];
    for expected in expected_backward {
        app.handle_settings_key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE));
        assert_eq!(
            app.settings.selection,
            SettingsSelection::Role(role_index(expected)),
            "Up expected {expected:?}"
        );
    }

    // Mouse wheel over Settings · General skips both dividers, enters Plan Difficulty 9–10 Implement,
    // and wheel-up stops at `plan` without wrapping.
    let general_area = app.layout.role_panels[0];
    let wheel_x = general_area.x + 2;
    let wheel_y = general_area.y + 2;
    app.handle_mouse_event(mouse(MouseEventKind::ScrollUp, wheel_x, wheel_y));
    assert_eq!(
        app.settings.selection,
        SettingsSelection::Role(role_index(HarnessRole::WorkflowPlan)),
        "wheel-up must stop at plan"
    );
    for expected in [
        HarnessRole::Classification,
        HarnessRole::Labeling,
        HarnessRole::Replan,
        HarnessRole::Refactor,
        HarnessRole::WorkflowAsk,
        HarnessRole::Explain,
        HarnessRole::UiPreview,
        HarnessRole::Git,
        HarnessRole::ConflictResolution,
        HarnessRole::ImplementXHigh,
    ] {
        app.handle_mouse_event(mouse(MouseEventKind::ScrollDown, wheel_x, wheel_y));
        assert_eq!(
            app.settings.selection,
            SettingsSelection::Role(role_index(expected)),
            "wheel-down expected {expected:?}"
        );
    }
    for expected in expected_backward {
        app.handle_mouse_event(mouse(MouseEventKind::ScrollUp, wheel_x, wheel_y));
        assert_eq!(
            app.settings.selection,
            SettingsSelection::Role(role_index(expected)),
            "wheel-up expected {expected:?}"
        );
    }

    // Clicking directly on either divider row leaves selection and popover unchanged.
    app.settings.selection = SettingsSelection::Role(role_index(HarnessRole::Refactor));
    app.settings.selected_column = SettingsColumn::Model;
    let _buffer = render_to_buffer(&mut app, 180, 50);
    let general_area = app.layout.role_panels[0];
    let inner_y = general_area.y + 1;
    let first_divider_y = inner_y + 6;
    let second_divider_y = inner_y + 10;
    for divider_y in [first_divider_y, second_divider_y] {
        for click_x in [
            general_area.x + 2,
            general_area.x + 30,
            general_area.right().saturating_sub(3),
        ] {
            app.handle_mouse_event(mouse(
                MouseEventKind::Down(MouseButton::Left),
                click_x,
                divider_y,
            ));
            assert_eq!(
                app.settings.selection,
                SettingsSelection::Role(role_index(HarnessRole::Refactor)),
                "click ({click_x}, {divider_y}) must not change selection"
            );
            assert_eq!(app.settings.selected_column, SettingsColumn::Model);
            assert!(
                app.settings.popover.is_none(),
                "click ({click_x}, {divider_y}) must not open a popover"
            );
        }
    }
}

#[test]
fn settings_github_claim_controls_toggle_edit_persist_and_render_without_io() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    app.set_side_panel_visible(false);
    assert!(app.github_settings.claim_on_start);
    assert_eq!(app.github_settings.backlog_label, None);
    assert_eq!(app.github_settings.in_progress_label, None);

    open_github_settings_page(&mut app);
    let _ = render_to_buffer(&mut app, 180, 44);

    // 1. Toggle Claim issues on start (row 10) Off -> persisted as false, then On -> omitted/true.
    let claim_hit = main_hit(&app, |kind| {
        matches!(
            kind,
            MainContentHitKind::SettingsAction(SettingsAction::GitHubClaimOnStart)
        )
    });
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        claim_hit.area.x,
        claim_hit.area.y,
    ));
    assert!(!app.github_settings.claim_on_start);
    let doc = crate::runtime_config::tui_document::read_strict(&root)
        .unwrap()
        .unwrap();
    assert!(!doc.connectors.trackers["github"].claim_on_start);

    app.handle_settings_key(KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE));
    assert!(app.github_settings.claim_on_start);
    let doc = crate::runtime_config::tui_document::read_strict(&root)
        .unwrap()
        .unwrap();
    assert!(doc.connectors.trackers["github"].claim_on_start);

    // 1b. Toggle Create issues for local tasks (row 11) Off -> persisted as false, then On -> omitted/true.
    let _ = render_to_buffer(&mut app, 180, 44);
    let create_hit = main_hit(&app, |kind| {
        matches!(
            kind,
            MainContentHitKind::SettingsAction(SettingsAction::GitHubCreateForLocalTasks)
        )
    });
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        create_hit.area.x,
        create_hit.area.y,
    ));
    assert!(!app.github_settings.create_for_local_tasks);
    let doc = crate::runtime_config::tui_document::read_strict(&root)
        .unwrap()
        .unwrap();
    assert!(!doc.connectors.trackers["github"].create_for_local_tasks);

    app.handle_settings_key(KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE));
    assert!(app.github_settings.create_for_local_tasks);
    let doc = crate::runtime_config::tui_document::read_strict(&root)
        .unwrap()
        .unwrap();
    assert!(doc.connectors.trackers["github"].create_for_local_tasks);

    // 2. Edit Backlog label and In-progress label via anchored text popovers.
    for (action, expected_field, typed, saved_value) in [
        (
            SettingsAction::GitHubBacklogLabel,
            GitHubSettingsField::BacklogLabel,
            "backlog",
            "backlog",
        ),
        (
            SettingsAction::GitHubInProgressLabel,
            GitHubSettingsField::InProgressLabel,
            "in-progress",
            "in-progress",
        ),
    ] {
        let _ = render_to_buffer(&mut app, 180, 44);
        let value_hit = main_hit(
            &app,
            |kind| matches!(kind, MainContentHitKind::SettingsAction(a) if *a == action),
        );
        app.handle_mouse_event(mouse(
            MouseEventKind::Down(MouseButton::Left),
            value_hit.area.x,
            value_hit.area.y,
        ));
        assert!(matches!(
            app.settings.popover,
            Some(SettingsPopover::GitHubText { field, .. }) if field == expected_field
        ));
        for ch in typed.chars() {
            app.handle_settings_key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE));
        }
        app.handle_settings_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(app.settings.popover.is_none());
        let config = crate::connectors::load_connector_config(&root).unwrap();
        let tracker = &config.trackers["github"];
        match expected_field {
            GitHubSettingsField::BacklogLabel => {
                assert_eq!(tracker.backlog_label.as_deref(), Some(saved_value));
                assert_eq!(
                    app.github_settings.backlog_label.as_deref(),
                    Some(saved_value)
                );
            }
            GitHubSettingsField::InProgressLabel => {
                assert_eq!(tracker.in_progress_label.as_deref(), Some(saved_value));
                assert_eq!(
                    app.github_settings.in_progress_label.as_deref(),
                    Some(saved_value)
                );
            }
            _ => unreachable!(),
        }
    }

    // 3. Repainting and typing inside Backlog label / In-progress label popovers stay disk-free.
    {
        let _guard = super::super::guarded_fs::forbid_io();
        for row_index in [10usize, 11, 12, 13] {
            app.select_github_index(row_index);
            let _cold = render_to_buffer(&mut app, 180, 44);
            let _warm = render_to_buffer(&mut app, 180, 44);
        }
        app.select_github_index(12);
        app.handle_settings_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        app.handle_settings_key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE));
        let _ = render_to_buffer(&mut app, 180, 44);
        app.handle_settings_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
    }

    // 4. Passive TUI refuses toggling Claim issues on start and Create issues for local tasks.
    let _saved_owner = app.workspace_owner.take();
    app.select_github_index(10);
    app.handle_settings_key(KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE));
    assert!(app.github_settings.claim_on_start);
    app.select_github_index(11);
    app.handle_settings_key(KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE));
    assert!(app.github_settings.create_for_local_tasks);
}
