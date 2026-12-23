use super::*;

#[test]
fn composer_mode_metadata_round_trips_in_popover_order() {
    let modes = ComposerMode::all().collect::<Vec<_>>();
    assert_eq!(
        modes,
        vec![ComposerMode::Workflow, ComposerMode::Interactive]
    );
    for (mode, id, label) in [
        (ComposerMode::Workflow, "workflow", "Workflow"),
        (ComposerMode::Interactive, "interactive", "Interactive"),
    ] {
        assert_eq!(ComposerMode::from_id(id), Some(mode));
        assert_eq!(mode.id(), id);
        assert_eq!(mode.label(), label);
    }
    assert_eq!(ComposerMode::from_id("missing"), None);
}

#[test]
fn composer_focus_cycles_by_mode_order() {
    assert_eq!(
        next_composer_focus_for_mode(ComposerFocus::Target, ComposerMode::Interactive),
        ComposerFocus::Model
    );
    assert_eq!(
        previous_composer_focus_for_mode(ComposerFocus::Prompt, ComposerMode::Interactive),
        ComposerFocus::Speed
    );
    let order = [
        ComposerFocus::Prompt,
        ComposerFocus::Mode,
        ComposerFocus::Target,
        ComposerFocus::ReplanDifficulty,
        ComposerFocus::Implement,
        ComposerFocus::RefactorDifficulty,
        ComposerFocus::Review,
        ComposerFocus::Prompt,
    ];
    for pair in order.windows(2) {
        assert_eq!(
            next_composer_focus_for_mode(pair[0], ComposerMode::Workflow),
            pair[1]
        );
        assert_eq!(
            previous_composer_focus_for_mode(pair[1], ComposerMode::Workflow),
            pair[0]
        );
    }
    assert_eq!(
        next_composer_focus_for_mode(ComposerFocus::Model, ComposerMode::Workflow),
        ComposerFocus::Prompt
    );
    assert_eq!(
        previous_composer_focus_for_mode(ComposerFocus::Effort, ComposerMode::Workflow),
        ComposerFocus::Review
    );
}

#[test]
fn disabled_review_composer_node_is_gray_disabled_and_inactive_without_io() {
    use crate::task_options::RoleSelection;
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    let workflow = app.composer.workflow_id.clone();
    assert_eq!(workflow, "plan_implement_review");
    let graph = app.workflow_graph_for_id(&workflow).unwrap();
    app.update_workflow_node_override(&workflow, "review", |node| {
        node.role_selection = Some(RoleSelection::Manual);
        node.harness = Some(HarnessKind::Codex);
        node.model = Some("gpt-5.4".to_owned());
    });
    app.forgra_config.review.minimum_impact = ReviewMinimum::Disabled;
    {
        let _guard = super::super::guarded_fs::forbid_io();
        for _ in 0..2 {
            let buffer = render_to_buffer(&mut app, 260, 30);
            let text = buffer_to_text(&buffer);
            let layout = app.composer_workflow_graph_layout(&workflow, &graph);
            let review = layout
                .nodes
                .iter()
                .find(|node| node.step_id == "review")
                .unwrap();
            assert!(review.disabled);
            assert_eq!(review.detail, "Disabled");
            assert!(review.detail_segments.is_empty());
            let preview = composer_workflow_preview_strip_text(&app, &text);
            assert!(preview.contains("REVIEW"), "{preview}");
            assert!(preview.contains("Disabled"), "{preview}");
            assert!(!preview.contains("gpt-5.4"), "{preview}");
            assert!(
                app.layout
                    .composer_workflow_field_hits
                    .iter()
                    .all(|hit| hit.step_id != "review")
            );
            assert!(
                app.layout
                    .composer_workflow_title_hits
                    .iter()
                    .all(|hit| hit.step_id != "review")
            );
        }
        let buffer = render_to_buffer(&mut app, 260, 30);
        let (x, y) = text_position(&buffer, "REVIEW").unwrap();
        app.handle_mouse_event(mouse(MouseEventKind::Down(MouseButton::Left), x + 1, y));
        assert!(app.composer.popover.is_none());
        let (x, y) = text_position(&buffer, "Disabled").unwrap();
        app.handle_mouse_event(mouse(MouseEventKind::Down(MouseButton::Left), x, y));
        assert!(app.composer.popover.is_none());
    }
    assert_eq!(
        app.workflow_node_override(&workflow, "review")
            .unwrap()
            .model
            .as_deref(),
        Some("gpt-5.4")
    );
    app.forgra_config.review.minimum_impact = ReviewMinimum::Medium;
    let layout = app.composer_workflow_graph_layout(&workflow, &graph);
    let review = layout
        .nodes
        .iter()
        .find(|node| node.step_id == "review")
        .unwrap();
    assert!(!review.disabled);
    assert_ne!(review.detail, "Disabled");
    assert!(!review.detail_segments.is_empty());
}

#[test]
fn pending_user_question_with_composer_draft_shows_notice_and_keeps_input_in_composer() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);

    app.handle_key(
        KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.composer.prompt, "a");

    let (task_key, _) = seed_active_task_tab(&mut app, "test");
    let task_id = uuid::Uuid::new_v4();
    let (answer_tx, answer_rx) = mpsc::unbounded_channel();
    seed_live_user_question(
        &mut app,
        task_key,
        task_id,
        answer_tx,
        "Choose.",
        vec![UserQuestionOption {
            label: "Proceed".to_owned(),
            description: String::new(),
            recommended: true,
        }],
    );
    app.focus_pane = FocusPane::Composer;

    app.handle_key(
        KeyEvent::new(KeyCode::Char('b'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.composer.prompt, "ab");
    assert!(answer_rx.is_empty());
    let text = render_to_text(&mut app, 100, 30);
    assert!(text.contains("Question waiting"), "{text}");
    assert!(app.layout.composer_dialog_notice_hit.is_some());
    assert!(app.layout.approval_button_hits.is_empty());
    assert!(app.layout.user_question_option_hits.is_empty());

    app.handle_key(
        KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.composer.prompt, "ab");
    assert!(app.modal_dialog_reveal_override);
    let text = render_to_text(&mut app, 100, 30);
    assert!(text.contains("Choose."), "{text}");
    assert!(!text.contains("[!] Question waiting"), "{text}");
    assert!(!app.layout.user_question_option_hits.is_empty());
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Core(MainView::Dashboard))
    ));
}

#[test]
fn modal_notice_click_activates_dashboard_preserves_composer_and_reveals_confirmation() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.open_core_tab(MainView::Settings);
    app.composer.prompt = "keep this draft".to_owned();
    app.composer.cursor = app.composer.prompt.len();
    app.composer.caret_epoch = Instant::now() + Duration::from_secs(60);
    app.confirmation = Some((
        "Apply this?".to_owned(),
        ConfirmAction::QuitAfterAbortAllTasks,
    ));

    let text = render_to_text(&mut app, 90, 24);
    assert!(text.contains("Confirmation waiting"), "{text}");
    assert!(!text.contains("[ Confirm ]"), "{text}");
    assert!(app.layout.confirmation_button_hits.is_empty());
    let hit = app
        .layout
        .composer_dialog_notice_hit
        .expect("composer dialog notice hit");

    app.handle_mouse_event(mouse(MouseEventKind::Down(MouseButton::Left), hit.x, hit.y));

    assert_eq!(app.composer.prompt, "keep this draft");
    assert!(app.modal_dialog_reveal_override);
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Core(MainView::Dashboard))
    ));
    let text = render_to_text(&mut app, 90, 24);
    assert!(text.contains("[ Confirm ]"), "{text}");
    assert!(!text.contains("[!] Confirmation waiting"), "{text}");
    assert!(!app.layout.confirmation_button_hits.is_empty());
}

#[test]
fn dashboard_hidden_empty_composer_defers_workflow_question_to_notice() {
    let (_temp, root) = temp_root();
    let (mut app, _app_tx, _log_tx) = test_app_with_channels(root);
    let (task_key, _) = seed_active_task_tab(&mut app, "question");
    let task_id = uuid::Uuid::new_v4();
    seed_live_user_question(
        &mut app,
        task_key,
        task_id,
        mpsc::unbounded_channel().0,
        "Choose.",
        vec![UserQuestionOption {
            label: "Proceed".to_owned(),
            description: String::new(),
            recommended: true,
        }],
    );
    app.open_core_tab(MainView::Settings);
    app.composer.set_prompt(String::new());

    let text = render_to_text(&mut app, 100, 30);

    assert!(!app.dashboard_visible_in_any_pane());
    assert!(text.contains("Question waiting"), "{text}");
    assert!(!text.contains("Choose."), "{text}");
    assert!(app.layout.user_question_option_hits.is_empty());
}

#[test]
fn dashboard_hidden_empty_composer_defers_confirmation_to_notice() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.open_core_tab(MainView::Settings);
    app.confirmation = Some((
        "Apply this?".to_owned(),
        ConfirmAction::QuitAfterAbortAllTasks,
    ));

    let text = render_to_text(&mut app, 90, 24);

    assert!(!app.dashboard_visible_in_any_pane());
    assert!(text.contains("Confirmation waiting"), "{text}");
    assert!(!text.contains("[ Confirm ]"), "{text}");
    assert!(app.layout.confirmation_button_hits.is_empty());
}

#[test]
fn modal_dismissal_waits_for_backlog_to_empty_before_refocusing_composer() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    app.confirmation = Some((
        "Confirm first?".to_owned(),
        ConfirmAction::QuitAfterAbortAllTasks,
    ));
    let (task_id, _) = write_step_error_task(
        &root,
        "queued failure",
        TaskStatus::Failed,
        &[("implement", Some("queued failure"))],
    );
    app.refresh_tasks();
    app.enqueue_step_failure_dialog_for_task(task_id);
    app.reveal_pending_modal_dialogs();
    let stale_caret = seed_modal_dismissal_composer_draft(&mut app, "keep going");

    render_to_text(&mut app, 120, 30);
    app.handle_key(
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert!(app.confirmation.is_none());
    assert!(app.pending_step_failure_dialog().is_some());
    assert_composer_focus_unchanged_after_modal_action(&app, "keep going", stale_caret);

    app.handle_key(
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert!(app.pending_step_failure_dialog().is_none());
    assert_composer_focus_restored_after_modal_dismissal(&app, "keep going", stale_caret);
}

#[test]
fn modal_action_paths_do_not_force_composer_focus_with_draft() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());

    let confirm_task_id = uuid::Uuid::new_v4();
    app.confirmation = Some((
        "Confirm action?".to_owned(),
        ConfirmAction::ApplyFinal {
            task_id: confirm_task_id,
        },
    ));
    app.reveal_pending_modal_dialogs();
    let stale_caret = seed_modal_dismissal_composer_draft(&mut app, "confirm draft");
    render_to_text(&mut app, 100, 24);
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert!(app.confirmation.is_none());
    assert_composer_focus_unchanged_after_modal_action(&app, "confirm draft", stale_caret);

    let (task_id, _) = write_completed_ask_task(&root, "ask", "Open result", "# Answer");
    app.refresh_tasks();
    app.enqueue_completion_result_dialog_for_task(task_id);
    app.reveal_pending_modal_dialogs();
    let stale_caret = seed_modal_dismissal_composer_draft(&mut app, "open run draft");
    render_to_text(&mut app, 100, 24);
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert!(app.pending_completion_result_dialog().is_none());
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Task(tab)) if tab.task_id == task_id
    ));
    assert_composer_focus_unchanged_after_modal_action(&app, "open run draft", stale_caret);
}

#[test]
fn stale_composer_aliases_are_rejected() {
    assert!(
        parse_tui_config(
            r#"{
            "composer": {
                "selected_workflow": "ask",
                "selected_interactive_harness": "antigravity"
            }
        }"#,
        )
        .is_err()
    );

    assert!(
        parse_tui_config(
            r#"{
            "composer": {
                "workflow": "ask",
                "selected_workflow": "plan_implement_review",
                "interactive_harness": "antigravity",
                "selected_interactive_harness": "antigravity"
            }
        }"#,
        )
        .is_err()
    );
}

#[test]
fn opencode_composer_picker_keeps_provider_qualified_ids_and_clears_effort() {
    let (_temp, root) = temp_root();
    let (mut app, _app_tx, _log_tx) = test_app_with_channels(root);
    app.model_catalog.harnesses.insert(
        HarnessKind::OpenCode,
        HarnessCatalogEntry {
            models: vec![
                HarnessModel::plain("opencode/deepseek-v4.1-flash-free"),
                HarnessModel::plain("acme/other-model"),
            ],
            ..Default::default()
        },
    );
    app.composer.mode = ComposerMode::Interactive;
    app.composer.interactive_harness = InteractiveHarness::OpenCode;
    app.composer.targets.insert(
        InteractiveHarness::OpenCode,
        ComposerTargetConfig {
            agent_selection: Default::default(),
            model: Some("opencode/deepseek-v4.1-flash-free".into()),
            effort: Some("high".into()),
            codex_service_tier: None,
            model_presets: Vec::new(),
        },
    );
    let entries = app.composer_model_entries();
    assert!(entries.iter().any(|entry| {
        entry.value == "opencode/deepseek-v4.1-flash-free"
            && entry.label.ends_with("opencode/deepseek-v4.1-flash-free")
    }));
    assert!(
        filter_picker_entries_for_query(app.composer_model_entries(), "acme")
            .iter()
            .all(|entry| entry.value == "acme/other-model")
    );

    app.composer.popover = Some(ComposerPopover::Model {
        open_effort_after_selection: false,
        value: String::new(),
        selected_preset: None,
    });
    {
        let _guard = super::super::guarded_fs::forbid_io();
        let cold = render_to_text(&mut app, 120, 30);
        assert!(cold.contains("acme/other-model"), "{cold}");
        for ch in "acme/other-model".chars() {
            app.handle_composer_popover_key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE));
        }
        let text = render_to_text(&mut app, 120, 30);
        assert!(text.contains("acme/other-model"), "{text}");
    }
    app.handle_composer_popover_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert!(app.composer.popover.is_none());
    let target = app
        .composer
        .targets
        .get(&InteractiveHarness::OpenCode)
        .unwrap();
    assert_eq!(target.model.as_deref(), Some("acme/other-model"));
    assert_eq!(target.effort, None);
    let options =
        app.interactive_harness_options(InteractiveHarness::OpenCode, InteractivePreset::Default);
    assert_eq!(options.model.as_deref(), Some("acme/other-model"));
    assert_eq!(options.codex_service_tier, None);
    assert_eq!(options.codex_sandbox, None);
}

#[test]
fn opencode_go_composer_picker_shortens_labels_searches_and_keeps_full_ids() {
    let (_temp, root) = temp_root();
    let (mut app, _app_tx, _log_tx) = test_app_with_channels(root.clone());
    app.model_catalog
        .harnesses
        .insert(HarnessKind::OpenCode, opencode_go_test_catalog_entry());
    app.composer.mode = ComposerMode::Interactive;
    app.composer.interactive_harness = InteractiveHarness::OpenCode;
    app.composer.targets.insert(
        InteractiveHarness::OpenCode,
        ComposerTargetConfig {
            agent_selection: Default::default(),
            model: Some("opencode-go/gpt-6-luna".into()),
            effort: Some("high".into()),
            codex_service_tier: None,
            model_presets: Vec::new(),
        },
    );
    {
        let _guard = super::super::guarded_fs::forbid_io();
        for _ in 0..2 {
            let text = render_to_text(&mut app, 120, 30);
            assert!(text.contains("gpt-6-luna"), "{text}");
            assert!(!text.contains("opencode-go/"), "{text}");
        }
    }
    let entries = app.composer_model_entries();
    for (full, shortened) in [
        ("opencode-go/gpt-6-luna", "gpt-6-luna"),
        ("opencode-go/claude-haiku-5-5", "claude-haiku-5-5"),
        ("opencode-go/glm-5.4", "glm-5.4"),
        ("opencode/big-pickle", "opencode/big-pickle"),
        ("acme/other-model", "acme/other-model"),
    ] {
        let entry = entries
            .iter()
            .find(|entry| entry.value == full)
            .unwrap_or_else(|| panic!("missing entry {full}"));
        assert!(entry.label.ends_with(shortened), "{entry:?}");
        assert!(!entry.label.contains("opencode-go/"), "{entry:?}");
    }
    let full_search = filter_picker_entries_for_query(entries.clone(), "opencode-go/claude");
    assert_eq!(
        full_search
            .iter()
            .map(|entry| entry.value.as_str())
            .collect::<Vec<_>>(),
        ["opencode-go/claude-haiku-5-5"]
    );
    let short_search = filter_picker_entries_for_query(entries.clone(), "haiku-5-5");
    assert_eq!(
        short_search
            .iter()
            .map(|entry| entry.value.as_str())
            .collect::<Vec<_>>(),
        ["opencode-go/claude-haiku-5-5"]
    );

    app.composer.popover = Some(ComposerPopover::Model {
        value: String::new(),
        selected_preset: None,
        open_effort_after_selection: false,
    });
    for ch in "gpt-6-luna".chars() {
        app.handle_composer_popover_key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE));
    }
    let literal_view = render_to_text(&mut app, 120, 30);
    assert!(literal_view.contains("gpt-6-luna"), "{literal_view}");
    app.handle_composer_popover_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert_eq!(
        app.composer
            .targets
            .get(&InteractiveHarness::OpenCode)
            .and_then(|target| target.model.as_deref()),
        Some("gpt-6-luna")
    );
    assert_eq!(
        app.composer
            .targets
            .get(&InteractiveHarness::OpenCode)
            .and_then(|target| target.effort.as_deref()),
        None
    );

    app.composer.popover = Some(ComposerPopover::Model {
        value: String::new(),
        selected_preset: None,
        open_effort_after_selection: true,
    });
    {
        let _guard = super::super::guarded_fs::forbid_io();
        let cold = render_to_text(&mut app, 120, 30);
        assert!(cold.contains("claude-haiku-5-5"), "{cold}");
        assert!(!cold.contains("opencode-go/claude-haiku-5-5"), "{cold}");
        for ch in "haiku".chars() {
            app.handle_composer_popover_key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE));
        }
        let typed = render_to_text(&mut app, 120, 30);
        assert!(typed.contains("claude-haiku-5-5"), "{typed}");
        app.handle_composer_popover_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        let selected = render_to_text(&mut app, 120, 30);
        assert!(selected.contains("claude-haiku-5-5"), "{selected}");
    }
    app.handle_composer_popover_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    let target = app
        .composer
        .targets
        .get(&InteractiveHarness::OpenCode)
        .unwrap();
    assert_eq!(
        target.model.as_deref(),
        Some("opencode-go/claude-haiku-5-5")
    );
    assert_eq!(target.effort, None);
    assert!(matches!(
        app.composer.popover,
        Some(ComposerPopover::Effort { .. })
    ));
    {
        let _guard = super::super::guarded_fs::forbid_io();
        let effort_view = render_to_text(&mut app, 120, 30);
        assert!(effort_view.contains("Default"), "{effort_view}");
        app.handle_composer_popover_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        let selected_effort = render_to_text(&mut app, 120, 30);
        assert!(selected_effort.contains("high"), "{selected_effort}");
    }
    app.handle_composer_popover_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    let target = app
        .composer
        .targets
        .get(&InteractiveHarness::OpenCode)
        .unwrap();
    assert_eq!(
        target.model.as_deref(),
        Some("opencode-go/claude-haiku-5-5")
    );
    assert_eq!(target.effort.as_deref(), Some("high"));
    let tui: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(tui_config_path(&root)).unwrap()).unwrap();
    assert_eq!(
        tui["composer"]["targets"]["opencode"]["model"],
        "opencode-go/claude-haiku-5-5"
    );
    assert_eq!(tui["composer"]["targets"]["opencode"]["effort"], "high");
    {
        let _guard = super::super::guarded_fs::forbid_io();
        let text = render_to_text(&mut app, 120, 30);
        assert!(text.contains("claude-haiku-5-5"), "{text}");
        assert!(!text.contains("opencode-go/claude-haiku-5-5"), "{text}");
    }
}

#[test]
fn composer_clipboard_errors_surface_in_error_message_without_exiting() {
    struct ResetClipboardError;
    impl Drop for ResetClipboardError {
        fn drop(&mut self) {
            set_test_clipboard_error(None);
        }
    }
    let _reset = ResetClipboardError;
    set_test_clipboard_error(Some("display clipboard unavailable".to_owned()));

    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.composer.set_prompt("draft".to_owned());
    assert!(!app.handle_key(ctrl_key('a'), &app_tx, &log_tx).unwrap());

    assert!(!app.handle_key(ctrl_key('c'), &app_tx, &log_tx).unwrap());
    assert!(
        app.error_message
            .as_deref()
            .is_some_and(|message| message.contains("copy failed")
                && message.contains("display clipboard unavailable")),
        "unexpected copy error message: {:?}",
        app.error_message
    );

    assert!(!app.handle_key(ctrl_key('v'), &app_tx, &log_tx).unwrap());
    assert!(
        app.error_message
            .as_deref()
            .is_some_and(|message| message.contains("paste failed")
                && message.contains("display clipboard unavailable")),
        "unexpected paste error message: {:?}",
        app.error_message
    );
}

#[test]
fn composer_right_click_in_embedded_chats_skips_stop_and_collapses_multiline_text() {
    set_clipboard_text("first\r\nsecond\r\nthird").unwrap();
    for harness in [InteractiveHarness::Codex, InteractiveHarness::Antigravity] {
        let (_temp, root) = temp_root();
        let mut app = test_app(root);
        clear_startup_tab(&mut app);
        let mut tab = codex_session_stub("Chat");
        tab.harness = harness;
        app.push_tab(MainTabKind::CodexSession(Box::new(tab)));
        app.focus_pane = FocusPane::Main;
        render_to_buffer(&mut app, 100, 24);
        let stop = app.layout.codex_composer_control_hits[0].area;
        let prompt = rendered_composer_prompt_area(&app);
        let press = MouseEventKind::Down(MouseButton::Right);
        app.handle_mouse_event(mouse(press, stop.x, stop.y + 1));
        assert_eq!(app.focus_pane, FocusPane::Main);
        assert!(app.composer.prompt.is_empty());
        assert!(app.confirmation.is_none());

        app.handle_mouse_event(mouse(press, prompt.x, prompt.y));
        assert_eq!(app.focus_pane, FocusPane::Composer);
        assert_eq!(app.composer.prompt, "first\nsecond\nthird");
        assert!(app.composer.prompt_history.is_empty());
        assert!(render_to_text(&mut app, 100, 24).contains("[3 lines pasted]"));
    }
    take_test_clipboard_text();
}

#[test]
fn composer_right_click_ignores_visible_dialog_picker_overlay_and_suggestions() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    set_clipboard_text("ignored").unwrap();
    let check_ignored = |app: &mut TuiApp| {
        render_to_buffer(app, 120, 28);
        let prompt = rendered_composer_prompt_area(app);
        let draft = app.composer.prompt.clone();
        let focus = app.focus_pane;
        app.handle_mouse_event(mouse(
            MouseEventKind::Down(MouseButton::Right),
            prompt.x,
            prompt.y,
        ));
        assert_eq!(app.composer.prompt, draft);
        assert_eq!(app.focus_pane, focus);
    };
    app.confirmation = Some((
        "Abort all?".to_owned(),
        ConfirmAction::QuitAfterAbortAllTasks,
    ));
    assert!(app.modal_dialogs_visible());
    check_ignored(&mut app);
    app.confirmation = None;
    app.composer.popover = Some(ComposerPopover::Mode { selected: 0 });
    check_ignored(&mut app);
    assert!(app.composer.popover.is_some());
    app.composer.popover = None;
    app.harness_limits_overlay = Some(HarnessLimitsOverlay {
        positions: ReadingRows::default(),
        anchor: Rect::new(10, 10, 12, 1),
        ..Default::default()
    });
    check_ignored(&mut app);
    assert!(app.harness_limits_overlay.is_some());
    app.harness_limits_overlay = None;
    app.composer.set_prompt("/pla".to_owned());
    app.refresh_slash_completion(false);
    check_ignored(&mut app);
    assert!(app.composer.slash_completion.is_some());
    app.composer.slash_completion = None;
    seed_file_mention_candidates(&mut app, &["src/main.rs"]);
    app.composer.set_prompt("@src".to_owned());
    app.refresh_file_completion(false);
    check_ignored(&mut app);
    assert!(app.composer.file_completion.is_some());
    take_test_clipboard_text();
}

#[test]
fn composer_right_click_selected_text_is_blocked_by_modal_pickers_overlays_and_suggestions() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.composer.set_prompt("copy me".to_owned());
    app.composer.selection = Some(ComposerTextSelection {
        anchor: 0,
        focus: 4,
        dragging: false,
    });
    app.focus_pane = FocusPane::Main;
    app.composer.focus = ComposerFocus::Mode;
    set_clipboard_text("outside").unwrap();
    set_test_clipboard_image(None);
    let check_blocked = |app: &mut TuiApp| {
        render_to_buffer(app, 120, 28);
        let prompt = rendered_composer_prompt_area(app);
        let selection = app.composer.selection;
        let prompt_text = app.composer.prompt.clone();
        app.status_message = None;
        app.error_message = None;
        app.handle_mouse_event(mouse(
            MouseEventKind::Down(MouseButton::Right),
            prompt.x,
            prompt.y,
        ));
        assert_eq!(app.composer.selection, selection);
        assert_eq!(app.composer.prompt, prompt_text);
        assert_eq!(take_test_clipboard_text().as_deref(), Some("outside"));
        assert_eq!(app.status_message, None);
        assert_eq!(app.error_message, None);
        set_clipboard_text("outside").unwrap();
    };
    app.composer.popover = Some(ComposerPopover::Mode { selected: 0 });
    check_blocked(&mut app);
    app.composer.popover = None;
    app.harness_limits_overlay = Some(HarnessLimitsOverlay {
        positions: ReadingRows::default(),
        anchor: Rect::new(10, 10, 12, 1),
        ..Default::default()
    });
    check_blocked(&mut app);
    app.harness_limits_overlay = None;
    app.confirmation = Some((
        "Abort all?".to_owned(),
        ConfirmAction::QuitAfterAbortAllTasks,
    ));
    app.modal_dialog_reveal_override = true;
    check_blocked(&mut app);
    app.modal_dialog_reveal_override = false;
    app.confirmation = None;
    open_slash_completion_for_test(&mut app, "/pla", 0);
    app.composer.selection = Some(ComposerTextSelection {
        anchor: 0,
        focus: 2,
        dragging: false,
    });
    check_blocked(&mut app);
    app.composer.slash_completion = None;
    app.composer.set_prompt("@src".to_owned());
    seed_file_mention_candidates(&mut app, &["src/main.rs"]);
    app.refresh_file_completion(false);
    app.composer.selection = Some(ComposerTextSelection {
        anchor: 0,
        focus: 2,
        dragging: false,
    });
    check_blocked(&mut app);
    app.composer.file_completion = None;
    take_test_clipboard_text();
}

#[test]
fn composer_workflow_image_submit_blocks_saved_bypass_override() {
    let (_temp, root) = temp_git_root();
    write_tui_config(
        &root,
        r#"{"workflow_overrides":{"ask":{"removed_step":{"bypass":true}}}}"#,
    );
    let original = fs::read(tui_config_path(&root)).unwrap();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    app.max_active_tasks = 0;
    app.composer.workflow_id = "ask".to_owned();
    app.composer
        .set_prompt("Inspect this screenshot".to_owned());
    set_test_clipboard_image(Some(tiny_clipboard_image()));
    app.handle_key(ctrl_key('v'), &app_tx, &log_tx).unwrap();
    set_test_clipboard_image(None);

    let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
    assert!(!app.handle_key(enter, &app_tx, &log_tx).unwrap());
    assert!(app.error_message.is_some());
    assert!(app.active_tasks.is_empty());
    assert_eq!(task_metadata_count(&root), 0);
    assert_eq!(fs::read(tui_config_path(&root)).unwrap(), original);
}

#[test]
fn composer_workflow_image_submit_checks_nested_target_default_before_queueing() {
    let (_temp, root) = temp_git_root();
    let repo = root.join("nested");
    let target = repo.join("src");
    fs::create_dir_all(&target).unwrap();
    init_git_repo(&repo);
    fs::write(target.join("tracked.txt"), "nested").unwrap();
    commit_all(&repo, "initial");
    write_forgra_config(
        &repo,
        r#"{"harness_profiles":{"plan":{"harness":"antigravity"},"implement":{"harness":"antigravity"},"review":{"harness":"codex"}},"roles":{"plan":"plan","implement":"implement","review":"review"}}"#,
    );
    let models = crate::harness_catalog::parse_codex_debug_models(
        r#"{"id":"gpt-6.3-astra","capabilities":{"input":{"text":true,"image":false}}}
           {"id":"provider/vision","capabilities":{"input":{"text":true,"image":true}}}"#,
    )
    .unwrap();
    let catalog = HarnessCatalog {
        harnesses: BTreeMap::from([(HarnessKind::Codex, models)]),
    };
    crate::harness_catalog::save_tui_model_catalog(&repo, &catalog).unwrap();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    app.max_active_tasks = 0;
    app.target_input = target.to_string();
    app.composer.workflow_id = "plan_implement_review".to_owned();
    app.composer.set_prompt("Inspect this".to_owned());
    app.add_composer_png_attachment(composer_png_attachment("image.png", 2, 1, 8))
        .unwrap();

    let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
    assert!(!app.handle_key(enter, &app_tx, &log_tx).unwrap());
    let message = app.error_message.as_deref().unwrap();
    for role in ["review_xhigh", "review_high", "review_medium", "review_low"] {
        assert!(
            message.contains(&format!(
                "{role}: Codex model 'gpt-6.3-astra' is advertised as text-only"
            )),
            "{message}"
        );
    }
    assert_eq!(app.composer.prompt, "Inspect this");
    assert_eq!(app.composer.image_attachments.len(), 1);
    assert!(app.active_tasks.is_empty());
    assert_eq!(task_metadata_count(&root), 0);
    assert!(!forgra_root(&root).join("tmp/composer-attachments").exists());

    app.update_workflow_node_override("plan_implement_review", "review", |node| {
        node.model = Some("provider/vision".to_owned());
    });
    assert!(!app.handle_key(enter, &app_tx, &log_tx).unwrap());
    let metadata = read_active_task_metadata(app.active_tasks.values().next().unwrap());
    let input = metadata.input.unwrap();
    assert_same_path(&input.target, &target);
    assert_eq!(input.user_prompt, "Inspect this");
    assert_eq!(input.image_attachments.len(), 1);
    assert!(app.composer.prompt.is_empty() && app.composer.image_attachments.is_empty());
}

#[test]
fn composer_workflow_image_submit_blocks_known_text_only_antigravity_model_before_persist() {
    let (_temp, root) = temp_git_root();
    write_forgra_config(
        &root,
        r#"{
            "harness_profiles": {
                "review": { "harness": "antigravity", "model": "text-only" }
            },
            "roles": { "review": "review" }
        }"#,
    );
    let catalog = HarnessCatalog {
        harnesses: BTreeMap::from([(
            HarnessKind::Antigravity,
            HarnessCatalogEntry {
                models: vec![HarnessModel {
                    value: "text-only".to_owned(),
                    display: None,
                    is_default: false,
                    context_window_tokens: None,
                    input_modalities: Some(vec!["text".to_owned()]),
                    efforts: Vec::new(),
                    default_effort: None,
                    codex_fast: CodexFastCapability::Unknown,
                    codex_ultrafast: CodexFastCapability::Unknown,
                }],
                fallback_efforts: Vec::new(),
                ..Default::default()
            },
        )]),
    };
    crate::harness_catalog::save_tui_model_catalog(&root, &catalog).unwrap();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    app.composer.workflow_id = "plan_implement_review".to_owned();
    app.max_active_tasks = 0;
    app.add_composer_png_attachment(composer_png_attachment("image.png", 2, 1, 8))
        .unwrap();

    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    let message = app.error_message.as_deref().unwrap();
    for role in ["review_xhigh", "review_high", "review_medium", "review_low"] {
        assert!(
            message.contains(&format!("{role}: Antigravity model 'text-only'")),
            "{message}"
        );
    }
    let graph = app.workflow_graph_for_id("plan_implement_review").unwrap();
    let options = TaskOptions::with_step_harness_overrides([(
        "review".into(),
        StepHarnessOverride {
            harness: Some(HarnessKind::Codex),
            ..Default::default()
        },
    )]);
    crate::task_runner::validate_workflow_image_input(&root, &graph, &options).unwrap();
    assert_eq!(app.composer.image_attachments.len(), 1);
    assert!(app.active_tasks.is_empty());
    assert_eq!(task_metadata_count(&root), 0);
    assert!(!forgra_root(&root).join("tmp/composer-attachments").exists());
}

#[tokio::test(flavor = "current_thread")]
async fn composer_shift_enter_inserts_newline_and_plain_enter_submits() {
    let (_temp, root) = temp_git_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);

    for key in [
        KeyEvent::new(KeyCode::Char('f'), KeyModifiers::NONE),
        KeyEvent::new(KeyCode::Enter, KeyModifiers::SHIFT),
        KeyEvent::new(KeyCode::Char('i'), KeyModifiers::NONE),
    ] {
        app.handle_key(key, &app_tx, &log_tx).unwrap();
    }

    assert_eq!(app.composer.prompt, "f\ni");
    assert!(app.confirmation.is_none());

    let text = render_to_text(&mut app, 100, 20);
    let prompt_area = rendered_composer_prompt_area(&app);
    let lines = text.lines().collect::<Vec<_>>();
    assert!(lines[prompt_area.y as usize].contains("> f"));
    assert!(lines[prompt_area.y.saturating_add(1) as usize].contains("  i"));

    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert!(app.confirmation.is_none());
    assert_eq!(app.active_tasks.len(), 1);
    app.active_tasks
        .values()
        .next()
        .unwrap()
        .cancellation_token
        .cancel();
    assert_eq!(app.composer.prompt, "");
}

#[test]
fn composer_alt_enter_inserts_newline_without_submitting() {
    let (_temp, root) = temp_git_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);

    for key in [
        KeyEvent::new(KeyCode::Char('f'), KeyModifiers::NONE),
        KeyEvent::new(KeyCode::Enter, KeyModifiers::ALT),
        KeyEvent::new(KeyCode::Char('i'), KeyModifiers::NONE),
    ] {
        app.handle_key(key, &app_tx, &log_tx).unwrap();
    }

    assert_eq!(app.composer.prompt, "f\ni");
    assert!(app.confirmation.is_none());
    assert!(app.active_tasks.is_empty());
}

#[test]
fn composer_double_click_ignores_whitespace_and_punctuation_boundaries() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.composer
        .set_prompt("alpha-beta, /path @file.txt".to_owned());

    let buffer = render_to_buffer(&mut app, 100, 20);
    let word = text_position(&buffer, "alpha-beta").expect("hyphenated word");
    let click_word = mouse(
        MouseEventKind::Down(MouseButton::Left),
        word.0.saturating_add(5),
        word.1,
    );
    app.handle_mouse_event_with_channels(click_word, &app_tx, &log_tx)
        .unwrap();
    app.handle_mouse_event_with_channels(click_word, &app_tx, &log_tx)
        .unwrap();
    assert_eq!(
        &app.composer.prompt[composer_selection_bounds(&app).unwrap().0
            ..composer_selection_bounds(&app).unwrap().1],
        "alpha-beta"
    );

    let comma = text_position(&buffer, ",").expect("comma");
    let click_comma = mouse(MouseEventKind::Down(MouseButton::Left), comma.0, comma.1);
    app.handle_mouse_event_with_channels(click_comma, &app_tx, &log_tx)
        .unwrap();
    app.handle_mouse_event_with_channels(click_comma, &app_tx, &log_tx)
        .unwrap();
    assert_eq!(composer_selection_bounds(&app), None);

    let slash = text_position(&buffer, "/").expect("slash");
    let click_slash = mouse(MouseEventKind::Down(MouseButton::Left), slash.0, slash.1);
    app.handle_mouse_event_with_channels(click_slash, &app_tx, &log_tx)
        .unwrap();
    app.handle_mouse_event_with_channels(click_slash, &app_tx, &log_tx)
        .unwrap();
    assert_eq!(composer_selection_bounds(&app), None);

    app.composer.set_prompt("punct @ . \\ /".to_owned());
    let buffer = render_to_buffer(&mut app, 100, 20);
    let at = text_position(&buffer, "@").expect("at sign");
    let click_at = mouse(MouseEventKind::Down(MouseButton::Left), at.0, at.1);
    app.handle_mouse_event_with_channels(click_at, &app_tx, &log_tx)
        .unwrap();
    app.handle_mouse_event_with_channels(click_at, &app_tx, &log_tx)
        .unwrap();
    assert_eq!(composer_selection_bounds(&app), None);

    let dot = text_position(&buffer, ".").expect("dot");
    let click_dot = mouse(MouseEventKind::Down(MouseButton::Left), dot.0, dot.1);
    app.handle_mouse_event_with_channels(click_dot, &app_tx, &log_tx)
        .unwrap();
    app.handle_mouse_event_with_channels(click_dot, &app_tx, &log_tx)
        .unwrap();
    assert_eq!(composer_selection_bounds(&app), None);

    let backslash = text_position(&buffer, "\\").expect("backslash");
    let click_backslash = mouse(
        MouseEventKind::Down(MouseButton::Left),
        backslash.0,
        backslash.1,
    );
    app.handle_mouse_event_with_channels(click_backslash, &app_tx, &log_tx)
        .unwrap();
    app.handle_mouse_event_with_channels(click_backslash, &app_tx, &log_tx)
        .unwrap();
    assert_eq!(composer_selection_bounds(&app), None);
}

#[test]
fn composer_keyboard_modal_popover_and_global_shortcuts_keep_precedence() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    let send = |app: &mut TuiApp, key: KeyEvent| {
        app.handle_key(key, &app_tx, &log_tx).unwrap();
    };
    app.composer.set_prompt("abcdef".to_owned());
    app.composer.cursor = 3;
    app.composer.popover = Some(ComposerPopover::Mode { selected: 0 });
    send(&mut app, shift_key(KeyCode::Right));
    assert_eq!(composer_selection_bounds(&app), None);
    assert_eq!(app.composer.cursor, 3);
    assert!(app.composer.popover.is_some());
    app.composer.popover = None;

    app.focus_pane = FocusPane::Composer;
    app.composer.focus = ComposerFocus::Prompt;
    app.composer.set_prompt("   ".to_owned());
    app.composer.cursor = 1;
    app.confirmation = Some(("Confirm?".to_owned(), ConfirmAction::QuitAfterAbortAllTasks));
    send(&mut app, shift_key(KeyCode::Right));
    assert_eq!(composer_selection_bounds(&app), None);
    assert_eq!(app.composer.cursor, 1);
    assert_eq!(app.composer.prompt, "   ");
    app.confirmation = None;

    app.composer.set_prompt("abcdef".to_owned());
    app.composer.cursor = 6;
    send(&mut app, ctrl_key('a'));
    assert_eq!(composer_selection_bounds(&app), Some((0, 6)));
    let _ = take_test_clipboard_text();
    send(&mut app, ctrl_key('c'));
    assert_eq!(take_test_clipboard_text().as_deref(), Some("abcdef"));
    send(&mut app, KeyEvent::new(KeyCode::Enter, KeyModifiers::SHIFT));
    assert_eq!(app.composer.prompt, "\n");
    assert_eq!(composer_selection_bounds(&app), None);
    app.composer.set_prompt("abc".to_owned());
    send(&mut app, ctrl_key('p'));
    assert!(app.command_palette.is_some());
}

#[test]
fn composer_mouse_drag_continues_with_keyboard_and_copies_same_text() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    let send = |app: &mut TuiApp, key: KeyEvent| {
        app.handle_key(key, &app_tx, &log_tx).unwrap();
    };
    app.composer
        .set_prompt("alpha beta\ngamma delta".to_owned());
    render_to_text(&mut app, 100, 24);
    let buffer = render_to_buffer(&mut app, 100, 24);
    let (beta_x, beta_y) = composer_prompt_text_position(&buffer, &app, "beta");
    let (gamma_x, gamma_y) = composer_prompt_text_position(&buffer, &app, "gamma");
    app.handle_mouse_event_with_channels(
        mouse(MouseEventKind::Down(MouseButton::Left), beta_x, beta_y),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Drag(MouseButton::Left),
            gamma_x.saturating_add(5),
            gamma_y,
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Up(MouseButton::Left),
            gamma_x.saturating_add(5),
            gamma_y,
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let dragged = app.composer.selection.expect("dragged selection");
    assert_eq!(dragged.anchor, 6);
    assert_eq!(dragged.focus, 16);
    assert!(!dragged.dragging);

    send(&mut app, shift_key(KeyCode::Right));
    let adjusted = app.composer.selection.unwrap();
    assert_eq!(adjusted.anchor, 6);
    assert_eq!(adjusted.focus, 17);
    send(&mut app, shift_key(KeyCode::Left));
    send(&mut app, shift_key(KeyCode::Left));
    let adjusted = app.composer.selection.unwrap();
    assert_eq!(adjusted.anchor, 6);
    assert_eq!(adjusted.focus, 15);
    assert_eq!(composer_selection_bounds(&app), Some((6, 15)));
    let expected = app.composer.prompt[6..15].to_owned();
    let _ = take_test_clipboard_text();
    send(&mut app, ctrl_key('c'));
    assert_eq!(
        take_test_clipboard_text().as_deref(),
        Some(expected.as_str())
    );

    let (alpha_x, alpha_y) = composer_prompt_text_position(&buffer, &app, "alpha");
    app.handle_mouse_event_with_channels(
        mouse(MouseEventKind::Down(MouseButton::Left), alpha_x, alpha_y),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    app.handle_mouse_event_with_channels(
        mouse(MouseEventKind::Up(MouseButton::Left), alpha_x, alpha_y),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.composer.cursor, 0);
    assert!(composer_selection_bounds(&app).is_none());
    send(&mut app, shift_key(KeyCode::Right));
    assert_eq!(composer_selection_bounds(&app), Some((0, 1)));
}

#[test]
fn composer_mouse_drag_autoscroll_continues_with_shift_and_copies_raw_text() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    let send = |app: &mut TuiApp, key: KeyEvent| {
        app.handle_key(key, &app_tx, &log_tx).unwrap();
    };
    let prompt = "aaa bbb ccc ddd eee fff ggg hhh iii jjj kkk lll mmm nnn ooo ppp".to_owned();
    app.composer.set_prompt(prompt.clone());
    app.composer.cursor = 0;
    let buffer = render_to_buffer(&mut app, 26, 20);
    let prompt_area = rendered_composer_prompt_area(&app);
    let start = composer_prompt_text_position(&buffer, &app, "aaa");
    app.handle_mouse_event_with_channels(
        mouse(MouseEventKind::Down(MouseButton::Left), start.0, start.1),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    for _ in 0..2 {
        app.handle_mouse_event_with_channels(
            mouse(
                MouseEventKind::Drag(MouseButton::Left),
                start.0,
                prompt_area.y.saturating_add(prompt_area.height),
            ),
            &app_tx,
            &log_tx,
        )
        .unwrap();
    }
    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Up(MouseButton::Left),
            start.0,
            prompt_area.y.saturating_add(prompt_area.height),
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let dragged = app.composer.selection.expect("dragged selection");
    assert!(dragged.focus > 0);
    assert_eq!(dragged.anchor, 0);
    let focus = dragged.focus;
    send(&mut app, shift_key(KeyCode::Left));
    let adjusted = app.composer.selection.expect("adjusted selection");
    assert_eq!(adjusted.anchor, 0);
    assert!(adjusted.focus < focus);
    assert_eq!(adjusted.focus, {
        let mut cursor = focus;
        cursor -= prompt[..cursor].chars().next_back().unwrap().len_utf8();
        cursor
    });
    let (start, end) = composer_selection_bounds(&app).unwrap();
    let expected = app.composer.prompt[start..end].to_owned();
    let _ = take_test_clipboard_text();
    send(&mut app, ctrl_key('c'));
    assert_eq!(
        take_test_clipboard_text().as_deref(),
        Some(expected.as_str())
    );
}

#[test]
fn composer_ignores_sgr_passive_mouse_motion_report() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.composer.set_prompt("keep prompt".to_owned());

    let mut converter = WindowsVtInputConverter::new();
    let mut events = Vec::new();
    for unit in "\x1b[<35;10;5M".encode_utf16() {
        events.extend(converter.parse_utf16_unit(unit, KeyModifiers::NONE, true));
    }
    events.extend(converter.flush());

    assert_eq!(
        events,
        vec![Event::Mouse(mouse(MouseEventKind::Moved, 9, 4))]
    );

    handle_terminal_event_batch_direct(&mut app, &app_tx, &log_tx, events, Instant::now()).unwrap();

    assert_eq!(app.composer.prompt, "keep prompt");
}

#[test]
fn empty_composer_hint_does_not_increase_dynamic_height() {
    let (_temp, root) = temp_root();
    let app = test_app(root);

    let height = dynamic_composer_height_for_area(
        &app.composer,
        ComposerMode::Interactive,
        (COMPOSER_PROMPT_PREFIX_WIDTH + 4) as u16,
        20,
        COMPOSER_CONTEXT_RESERVE_ROWS,
        1,
    );

    assert_eq!(height, COMPOSER_HEIGHT);
}

#[test]
fn collapsed_paste_marker_keeps_composer_height_compact() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.composer.mode = ComposerMode::Interactive;
    app.handle_composer_paste_text("one\ntwo\nthree\nfour\nfive\nsix");

    let text = render_to_text(&mut app, 100, 20);

    assert_eq!(app.layout.composer.unwrap().height, COMPOSER_HEIGHT);
    assert!(text.contains("[6 lines pasted]"), "{text}");
}

#[test]
fn global_composer_growth_preserves_five_context_rows_when_possible() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.composer.mode = ComposerMode::Interactive;
    app.composer.prompt = (1..=20)
        .map(|index| format!("line {index}"))
        .collect::<Vec<_>>()
        .join("\n");

    render_to_text(&mut app, 100, 16);
    let main_content = app.layout.main_content.expect("main content");
    let composer = app.layout.composer.expect("composer");

    assert_eq!(main_content.height, COMPOSER_CONTEXT_RESERVE_ROWS);
    assert_eq!(
        main_content.y.saturating_add(main_content.height),
        composer.y
    );
    assert!(composer.height > COMPOSER_HEIGHT);
}

#[test]
fn composer_caret_blink_is_deterministic() {
    let epoch = Instant::now();

    assert!(composer_caret_visible(epoch, epoch));
    assert!(composer_caret_visible(
        epoch,
        epoch + Duration::from_millis(499)
    ));
    assert!(!composer_caret_visible(
        epoch,
        epoch + Duration::from_millis(500)
    ));
    assert!(!composer_caret_visible(
        epoch,
        epoch + Duration::from_millis(999)
    ));
    assert!(composer_caret_visible(
        epoch,
        epoch + Duration::from_millis(1000)
    ));
}

#[test]
fn empty_composer_keeps_hint_column_when_caret_blinks_or_focus_changes() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    let epoch = Instant::now();
    app.composer.caret_epoch = epoch;

    let (buffer, visible_cursor, visible_cursor_position) =
        render_to_backend_state(&mut app, 100, 20);
    let text = buffer_to_text(&buffer);
    let composer = app.layout.composer.unwrap();
    let prompt_area = rendered_composer_prompt_area(&app);
    let lines = text.lines().collect::<Vec<_>>();
    let visible_line = lines[prompt_area.y.saturating_add(1) as usize];

    app.composer.caret_epoch = epoch - Duration::from_millis(500);
    let (buffer, blink_hidden_cursor, _) = render_to_backend_state(&mut app, 100, 20);
    let text = buffer_to_text(&buffer);
    let lines = text.lines().collect::<Vec<_>>();
    let blink_hidden_line = lines[prompt_area.y.saturating_add(1) as usize];

    app.terminal_focused = false;
    let (buffer, unfocused_cursor, _) = render_to_backend_state(&mut app, 100, 20);
    let text = buffer_to_text(&buffer);
    let lines = text.lines().collect::<Vec<_>>();
    let unfocused_line = lines[prompt_area.y.saturating_add(1) as usize];

    let visible_hint_column = visible_line.find("Ask Forgra").unwrap();
    assert_eq!(
        blink_hidden_line.find("Ask Forgra"),
        Some(visible_hint_column)
    );
    assert_eq!(unfocused_line.find("Ask Forgra"), Some(visible_hint_column));

    assert!(visible_line.contains(">  Ask Forgra to work on this repository"));
    assert!(blink_hidden_line.contains(">  Ask Forgra to work on this repository"));
    assert!(unfocused_line.contains(">  Ask Forgra to work on this repository"));
    assert!(!visible_line.contains('|'));
    assert!(!visible_line.contains("Ask Forgra to work on this repository|"));
    assert!(visible_cursor);
    assert_eq!(
        visible_cursor_position,
        (
            composer
                .x
                .saturating_add(COMPOSER_PROMPT_PREFIX_WIDTH as u16),
            prompt_area.y.saturating_add(1)
        )
    );
    assert!(!blink_hidden_cursor);
    assert!(!unfocused_cursor);
}

#[test]
fn difficulty_composer_summarizes_approval_and_codex_speed_independently_without_io() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.forgra_config = crate::harness_config::parse_forgra_config(
        r#"{
            "roles":{"implement_xhigh":"custom","review_xhigh":"other","review":"fast"},
            "harness_profiles":{
                "custom":{"harness":"codex","approval_policy":"full_access","codex_service_tier":"fast"},
                "other":{"harness":"antigravity","approval_policy":"auto"},
                "fast":{"harness":"codex","codex_service_tier":"fast"}
            }
        }"#,
    )
    .unwrap();
    let _guard = super::super::guarded_fs::forbid_io();
    for (step, speed) in [("implement", "Multiple"), ("review", "Fast")] {
        app.composer.popover = Some(ComposerPopover::WorkflowTitleMenu {
            step_id: step.into(),
            selected: 0,
        });
        for _ in 0..2 {
            let text = render_to_text(&mut app, 240, 35);
            assert!(text.contains("Approval: Multiple"), "{text}");
            assert!(text.contains(&format!("Speed: {speed}")), "{text}");
        }
    }
}

#[test]
fn difficulty_composer_pickers_follow_displayed_policy_and_preserve_inheritance() {
    use crate::harness_adapters::CodexServiceTier;
    use crate::task_options::RoleSelection;

    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    let workflow = app.composer.workflow_id.clone();
    let graph = app.workflow_graph_for_id(&workflow).unwrap();
    let step = graph.step("implement").unwrap();
    let mut medium = crate::harness_config::default_profile_for_role(HarnessRole::ImplementMedium);
    medium.approval_policy = Some(ApprovalPolicy::FullAccess);
    medium.codex_service_tier = Some(CodexServiceTier::Fast);
    medium.effort = Some("medium".into());
    app.forgra_config
        .roles
        .insert(HarnessRole::ImplementMedium, "medium".into());
    app.forgra_config
        .harness_profiles
        .insert("medium".into(), medium);
    app.model_catalog = serde_json::from_value(json!({"harnesses":{"codex":{"models":[
        {"value":"quick","codex_fast":"supported","efforts":["medium","high"]},
        {"value":"limited","codex_fast":"unsupported","efforts":["low"],"default_effort":"low"}
    ]}}}))
    .unwrap();
    let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
    let open = |app: &mut TuiApp, label: &str| {
        let entries = app.composer_workflow_title_menu_entries_for_step_id("implement");
        let selected = entries
            .iter()
            .position(|entry| format!("{entry:?}").contains(label))
            .unwrap();
        app.composer.popover = Some(ComposerPopover::WorkflowTitleMenu {
            step_id: "implement".into(),
            selected,
        });
        app.handle_composer_popover_key(enter);
    };
    open(&mut app, "Approval: Multiple");
    assert!(matches!(
        app.composer.popover,
        Some(ComposerPopover::WorkflowApproval { selected: 0, .. })
    ));
    open(&mut app, "Speed: Multiple");
    assert!(matches!(
        app.composer.popover,
        Some(ComposerPopover::WorkflowSpeed { selected: 0, .. })
    ));
    app.composer.popover = Some(ComposerPopover::WorkflowModel {
        step_id: "implement".into(),
        value: "limited".into(),
        selected_entry: None,
    });
    app.handle_composer_popover_key(enter);
    let node = app.workflow_node_override(&workflow, "implement").unwrap();
    assert_eq!(node.role_selection, Some(RoleSelection::Manual));
    assert_eq!(node.effort, None);
    assert_eq!(
        app.effective_workflow_step_profile(&workflow, step)
            .effort
            .as_deref(),
        Some("low")
    );
    open(&mut app, "Use profiles");
    open(&mut app, "Speed: Standard");
    app.handle_composer_popover_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
    app.handle_composer_popover_key(enter);
    let node = app.workflow_node_override(&workflow, "implement").unwrap();
    assert_eq!(node.role_selection, Some(RoleSelection::ByDifficulty));
    assert_eq!(node.codex_service_tier, Some(CodexServiceTier::Fast));
    open(&mut app, "Use manual settings");
    let profile = app.effective_workflow_step_profile(&workflow, step);
    assert_eq!(profile.model.as_deref(), Some("limited"));
    assert_eq!(profile.codex_service_tier, Some(CodexServiceTier::Standard));
}

#[test]
fn interactive_composer_model_chip_uses_preset_default_without_args() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.composer.mode = ComposerMode::Interactive;
    app.model_catalog = HarnessCatalog {
        harnesses: BTreeMap::from([(
            HarnessKind::Codex,
            HarnessCatalogEntry {
                models: vec![
                    HarnessModel {
                        value: "gpt-6.2-astra".to_owned(),
                        display: None,
                        is_default: false,
                        context_window_tokens: None,
                        input_modalities: None,
                        efforts: vec![],
                        default_effort: None,
                        codex_fast: CodexFastCapability::Unknown,
                        codex_ultrafast: CodexFastCapability::Unknown,
                    },
                    HarnessModel {
                        value: "gpt-default".to_owned(),
                        display: Some("Default model".to_owned()),
                        is_default: true,
                        context_window_tokens: None,
                        input_modalities: None,
                        efforts: vec![],
                        default_effort: None,
                        codex_fast: CodexFastCapability::Unknown,
                        codex_ultrafast: CodexFastCapability::Unknown,
                    },
                ],
                fallback_efforts: vec![],
                ..Default::default()
            },
        )]),
    };

    let text = render_to_text(&mut app, 120, 20);
    let composer = app.layout.composer.unwrap();
    let lines = text.lines().collect::<Vec<_>>();
    let header_line = lines[composer.y as usize];

    assert!(header_line.contains("Astra 6.3"), "{header_line}");
    assert!(!header_line.contains("gpt-default"), "{header_line}");
    assert!(header_line.contains("low"), "{header_line}");
    assert_eq!(
        app.composer.active_target_config().harness_options(),
        HarnessOptions::default()
    );
    let options =
        app.interactive_harness_options(InteractiveHarness::Codex, InteractivePreset::Default);
    assert_eq!(options.model.as_deref(), Some("gpt-6.3-astra"));
    assert_eq!(options.effort.as_deref(), Some("low"));
}

#[test]
fn interactive_composer_codex_presets_use_role_default_efforts() {
    let (_temp, root) = temp_root();
    write_forgra_config(
        &root,
        r#"{"roles":{"plan":"custom","review":"custom"},"harness_profiles":{"custom":{"harness":"codex","effort":"medium"}}}"#,
    );
    let mut app = test_app(root);
    app.composer.mode = ComposerMode::Interactive;

    app.composer.interactive_preset = InteractivePreset::Plan;
    let plan_text = render_to_text(&mut app, 120, 20);
    let composer = app.layout.composer.unwrap();
    let plan_header = plan_text.lines().nth(composer.y as usize).unwrap();
    assert!(plan_header.contains("Interactive: Codex / Astra 6.3 / high"));
    let plan_options =
        app.interactive_harness_options(InteractiveHarness::Codex, InteractivePreset::Plan);
    assert_eq!(plan_options.effort.as_deref(), Some("high"));

    app.composer.interactive_preset = InteractivePreset::Review;
    let review_text = render_to_text(&mut app, 120, 20);
    let composer = app.layout.composer.unwrap();
    let review_header = review_text.lines().nth(composer.y as usize).unwrap();
    assert!(review_header.contains("Interactive: Codex / Astra 6.3 / medium"));
    let review_options =
        app.interactive_harness_options(InteractiveHarness::Codex, InteractivePreset::Review);
    assert_eq!(review_options.effort.as_deref(), Some("medium"));
}

#[test]
fn interactive_composer_switch_to_antigravity_previews_helium_high_without_pinning() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.composer.mode = ComposerMode::Interactive;
    app.composer
        .targets
        .entry(InteractiveHarness::Codex)
        .or_default()
        .model = Some("custom-codex".into());
    app.composer.popover = Some(ComposerPopover::Target { selected: 1 });
    app.handle_composer_popover_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));

    let text = render_to_text(&mut app, 140, 20);
    let composer = app.layout.composer.unwrap();
    let lines = text.lines().collect::<Vec<_>>();
    let header_line = lines[composer.y as usize];

    assert!(
        header_line.contains("Interactive: Antigravity / Helium / High"),
        "{header_line}"
    );
    app.composer.interactive_harness = InteractiveHarness::Antigravity;
    let options = app
        .interactive_harness_options(InteractiveHarness::Antigravity, InteractivePreset::Default);
    assert_eq!(options.model.as_deref(), Some("Gemini Helium"));
    assert_eq!(options.effort.as_deref(), Some("High"));
    assert_eq!(
        crate::acp::command_args(InteractivePreset::Default.read_only_intent(), &options),
        ["acp"]
    );
}

#[tokio::test(flavor = "current_thread")]
async fn confirmed_composer_workflow_start_runs_detached_in_background() {
    let (_temp, root) = temp_git_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.open_core_tab(MainView::Settings);
    render_to_text(&mut app, 140, 30);
    let pane_id = app.active_pane_id;
    app.handle_key(ctrl_key('i'), &app_tx, &log_tx).unwrap();
    app.composer.prompt = "implement this".to_owned();

    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    let task_key = *app.active_tasks.keys().next().unwrap();
    let active = app.active_tasks.get(&task_key).unwrap();
    let token = active.cancellation_token.clone();
    assert_eq!(app.active_pane_id, pane_id);
    assert_eq!(app.pane_tree.leaf_count(), 1);
    assert_eq!(active.tab_id, None);
    assert!(active.detached);
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Core(MainView::Dashboard))
    ));
    assert_eq!(app.composer.prompt, "");
    assert_eq!(app.focus_pane, FocusPane::Composer);
    assert_eq!(app.composer.focus, ComposerFocus::Prompt);
    assert!(app.side_panel_visible);
    assert!(app.composer_visible());
    token.cancel();
    let text = render_to_text(&mut app, 100, 24);
    assert!(text.contains("Ask Forgra to work on this repository"));
    assert!(app.layout.side_panel.is_none());
    assert!(app.layout.composer.is_some());
}

#[tokio::test(flavor = "current_thread")]
async fn composer_workflow_start_runs_detached_in_background() {
    let (_temp, root) = temp_git_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    let dashboard_id = app.active_tab_id().unwrap();
    app.open_core_tab(MainView::Settings);
    render_to_text(&mut app, 140, 30);
    app.split_active_pane_right();
    render_to_text(&mut app, 140, 30);
    let pane_count = app.pane_tree.leaf_count();
    assert_eq!(dashboard_tab_count(&app), 1);
    assert_ne!(app.active_pane_tab_id(), Some(dashboard_id));
    app.handle_key(ctrl_key('i'), &app_tx, &log_tx).unwrap();
    app.composer.prompt = "implement this".to_owned();

    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    let (task_key, active) = app.active_tasks.iter().next().unwrap();
    let task_key = *task_key;
    let token = active.cancellation_token.clone();
    assert_eq!(app.pane_tree.leaf_count(), pane_count);
    assert_eq!(dashboard_tab_count(&app), 1);
    assert_eq!(app.active_pane_tab_id(), Some(dashboard_id));
    assert_eq!(active.tab_id, None);
    assert!(active.detached);
    assert_eq!(
        app.selected_task_card,
        Some(TaskCardSelection::Active(task_key))
    );
    assert_eq!(app.main_view, MainView::Dashboard);
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Core(MainView::Dashboard))
    ));
    assert_eq!(app.composer.prompt, "");
    assert_eq!(app.focus_pane, FocusPane::Composer);
    assert_eq!(app.composer.focus, ComposerFocus::Prompt);
    assert!(
        !app.tabs
            .iter()
            .any(|tab| matches!(tab.kind, MainTabKind::ActiveTask(_)))
    );

    app.open_active_task_tab();

    let active = app.active_tasks.get(&task_key).unwrap();
    assert!(active.tab_id.is_some());
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::ActiveTask(_))
    ));
    token.cancel();
}

#[test]
fn composer_mouse_click_focuses_chip_and_opens_popover() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.composer.mode = ComposerMode::Interactive;
    render_to_text(&mut app, 100, 20);
    let hit = app
        .layout
        .composer_control_hits
        .iter()
        .find(|hit| hit.control == ComposerChip::Model)
        .cloned()
        .unwrap();

    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        hit.x_start,
        hit.y,
    ));

    assert_eq!(app.focus_pane, FocusPane::Composer);
    assert_eq!(app.composer.focus, ComposerFocus::Model);
    assert!(matches!(
        app.composer.popover,
        Some(ComposerPopover::Model { .. })
    ));
}

#[test]
fn composer_dropdowns_open_upward_from_active_chip() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.composer.mode = ComposerMode::Interactive;
    let root_area = Rect {
        x: 0,
        y: 0,
        width: 100,
        height: 20,
    };
    render_to_text(&mut app, root_area.width, root_area.height);

    for (focus, chip) in [
        (ComposerFocus::Mode, ComposerChip::Mode),
        (ComposerFocus::Target, ComposerChip::Target),
        (ComposerFocus::Effort, ComposerChip::Effort),
    ] {
        app.composer.focus = focus;
        app.composer.popover = None;
        app.handle_key(
            KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
        let hit = app
            .layout
            .composer_control_hits
            .iter()
            .find(|hit| hit.control == chip)
            .unwrap();
        let rect = app.composer_dropdown_rect(chip, 24, 4, root_area);
        let expected_x = hit.x_start.min(
            root_area
                .x
                .saturating_add(root_area.width.saturating_sub(rect.width)),
        );

        assert_eq!(rect.x, expected_x);
        assert_eq!(rect.y.saturating_add(rect.height), hit.y);
    }
}

#[test]
fn composer_model_combo_accepts_custom_text_and_presets() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.composer.mode = ComposerMode::Interactive;
    app.composer.targets.insert(
        InteractiveHarness::Codex,
        ComposerTargetConfig {
            agent_selection: Default::default(),
            model: None,
            effort: None,
            codex_service_tier: None,
            model_presets: vec!["gpt-6.2-sol".to_owned(), "preset-b".to_owned()],
        },
    );
    render_to_text(&mut app, 100, 20);
    let hit = app
        .layout
        .composer_control_hits
        .iter()
        .find(|hit| hit.control == ComposerChip::Model)
        .cloned()
        .unwrap();

    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        hit.x_start,
        hit.y,
    ));
    let popup = app.composer_dropdown_rect(
        ComposerChip::Model,
        32,
        5,
        Rect {
            x: 0,
            y: 0,
            width: 100,
            height: 20,
        },
    );
    assert_eq!(
        popup.x,
        hit.x_start.min(100_u16.saturating_sub(popup.width))
    );
    assert_eq!(popup.y.saturating_add(popup.height), hit.y);
    let text = render_to_text(&mut app, 100, 20);
    assert!(text.contains("Sol 6.2"));

    for ch in "gpt-6.2-sol".chars() {
        app.handle_composer_popover_key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE));
    }
    let buffer = render_to_buffer(&mut app, 100, 20);
    let literal = text_position(&buffer, "gpt-6.2-sol").unwrap();
    assert_eq!(buffer[literal].bg, app.palette.selection_bg);
    for _ in "gpt-6.2-sol".chars() {
        app.handle_composer_popover_key(KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE));
    }

    let preset_label = app
        .composer_model_entries()
        .into_iter()
        .find(|entry| entry.value == "gpt-6.2-sol")
        .unwrap()
        .label;
    assert!(preset_label.ends_with("Sol 6.2"));
    for key in preset_label
        .chars()
        .map(|ch| KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE))
    {
        app.handle_key(key, &app_tx, &log_tx).unwrap();
    }
    let typed = render_to_text(&mut app, 100, 20);
    assert!(typed.contains("Sol 6.2"));
    assert!(typed.contains("gpt-6.2-sol"), "{typed}");
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(
        app.composer
            .targets
            .get(&InteractiveHarness::Codex)
            .and_then(|target| target.model.as_deref()),
        Some(preset_label.as_str())
    );

    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    app.handle_key(
        KeyEvent::new(KeyCode::Down, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    app.handle_key(
        KeyEvent::new(KeyCode::Down, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(
        app.composer
            .targets
            .get(&InteractiveHarness::Codex)
            .and_then(|target| target.model.as_deref()),
        Some("gpt-6.2-sol")
    );
}

#[test]
fn composer_effort_combo_accepts_custom_text() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.composer.mode = ComposerMode::Interactive;
    app.composer.focus = ComposerFocus::Effort;

    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    for key in "deep"
        .chars()
        .map(|ch| KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE))
    {
        app.handle_key(key, &app_tx, &log_tx).unwrap();
    }
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(
        app.composer
            .targets
            .get(&InteractiveHarness::Codex)
            .and_then(|target| target.effort.as_deref()),
        Some("deep")
    );
}

#[test]
fn composer_model_popover_accepts_modifier_bearing_printable_chars() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.composer.mode = ComposerMode::Interactive;

    app.composer.focus = ComposerFocus::Model;
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    for key in [
        KeyEvent::new(
            KeyCode::Char('@'),
            KeyModifiers::CONTROL | KeyModifiers::ALT,
        ),
        KeyEvent::new(
            KeyCode::Char('{'),
            KeyModifiers::CONTROL | KeyModifiers::ALT,
        ),
    ] {
        app.handle_key(key, &app_tx, &log_tx).unwrap();
    }

    assert!(matches!(
        &app.composer.popover,
        Some(ComposerPopover::Model { value, .. }) if value == "@{"
    ));

    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(
        app.composer
            .targets
            .get(&InteractiveHarness::Codex)
            .and_then(|target| target.model.as_deref()),
        Some("@{")
    );
}

#[test]
fn interactive_composer_plan_and_review_presets_use_read_only_intent() {
    let (_temp, root) = temp_root();
    let (plan, _) = catalog_interactive_launch_options(
        &root,
        InteractiveLaunchOptions {
            opencode_approval: None,
            opencode_scope: None,
            agent_selection: None,
            provider_command: false,
            text_files: vec![],
            review: None,
            compact: false,
            selections: None,
            native_thread: None,
            display_prompt: None,
            submitted: None,
            prompt: "inspect changes".to_owned(),
            skill: None,
            preset: InteractivePreset::Plan,
            harness_options: HarnessOptions {
                opencode_agent: None,
                model: Some("model-a".to_owned()),
                effort: Some("high".to_owned()),
                codex_service_tier: None,
                codex_sandbox: None,
                approval_policy: None,
            },
            image_attachments: Vec::new(),
        },
    )
    .unwrap();
    let (review, _) = catalog_interactive_launch_options(
        &root,
        InteractiveLaunchOptions {
            opencode_approval: None,
            opencode_scope: None,
            agent_selection: None,
            provider_command: false,
            text_files: vec![],
            review: None,
            compact: false,
            selections: None,
            native_thread: None,
            display_prompt: None,
            submitted: None,
            prompt: String::new(),
            skill: None,
            preset: InteractivePreset::Review,
            harness_options: HarnessOptions::default(),
            image_attachments: Vec::new(),
        },
    )
    .unwrap();

    assert!(plan.preset.read_only_intent());
    assert!(review.preset.read_only_intent());
    assert!(
        review
            .prompt
            .starts_with("## Objective\nReview the requested repository surface")
    );
    assert_eq!(
        crate::acp::command_args(plan.preset.read_only_intent(), &plan.harness_options),
        ["acp", "--sandbox"]
    );
    assert_eq!(
        crate::acp::command_args(review.preset.read_only_intent(), &review.harness_options),
        ["acp", "--sandbox"]
    );

    let mut full = review;
    full.harness_options.approval_policy = Some(ApprovalPolicy::FullAccess);
    let (prepared, _) = catalog_interactive_launch_options(&root, full).unwrap();
    assert_eq!(
        crate::acp::command_args(false, &prepared.harness_options),
        ["acp", "--dangerously-skip-permissions"]
    );
    assert_eq!(
        codex_session_thread_start_params(&root, &prepared)["sandbox"],
        "danger-full-access"
    );
    let turn = codex_session_turn_start_params(&root, &prepared, "thread_fake").unwrap();
    assert_eq!(turn["sandboxPolicy"]["type"], "dangerFullAccess");
}

#[test]
fn focused_codex_session_embeds_composer_inside_pane() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    clear_startup_tab(&mut app);
    let tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(codex_session_stub(
        "Codex session",
    ))));
    app.focus_pane = FocusPane::Composer;

    let text = render_to_text(&mut app, 100, 24);

    assert!(
        text.contains("Ask Forgra to work on this repository"),
        "{text}"
    );
    assert!(app.layout.composer_toggle.is_none());
    let composer = app.layout.composer.expect("embedded composer");
    let pane = app
        .layout
        .pane_hits
        .iter()
        .find(|pane| pane.tab_id == Some(tab_id))
        .expect("Codex pane");
    assert!(point_in_rect(composer.x, composer.y, pane.content));
    assert!(composer.y > pane.content.y);
}

#[test]
fn codex_session_ctrl_a_copy_omits_folded_bodies_and_composer() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    clear_startup_tab(&mut app);
    let mut session = codex_session_stub("Codex session");
    session.semantic_transcript = vec![
        TranscriptEvent::tool_output(
            Some("item/commandExecution/outputDelta".to_owned()),
            Some("cargo test".to_owned()),
            "hidden stdout line\n".to_owned(),
        ),
        TranscriptEvent::agent("visible agent line"),
    ];
    app.focus_pane = FocusPane::Main;
    app.push_tab(MainTabKind::CodexSession(Box::new(session)));
    let text = render_to_text(&mut app, 100, 24);
    assert!(!text.contains("$ cargo test"), "{text}");
    assert!(text.contains("1 command"), "{text}");
    assert!(!text.contains("hidden stdout line"), "{text}");

    app.handle_key(ctrl_key('a'), &app_tx, &log_tx).unwrap();
    app.handle_key(ctrl_key('c'), &app_tx, &log_tx).unwrap();

    let copied = take_test_clipboard_text().expect("copied transcript");
    assert!(!copied.contains("$ cargo test"), "{copied}");
    assert!(copied.contains("1 command"), "{copied}");
    assert!(copied.contains("visible agent line"), "{copied}");
    assert!(!copied.contains("hidden stdout line"), "{copied}");
    assert!(!copied.contains("Ask Forgra"), "{copied}");
}

#[test]
fn codex_session_composer_focused_ctrl_c_keeps_composer_precedence() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    clear_startup_tab(&mut app);
    let mut session = codex_session_stub("Codex session");
    session.transcript = vec!["transcript text".to_owned()];
    app.focus_pane = FocusPane::Main;
    app.push_tab(MainTabKind::CodexSession(Box::new(session)));
    render_to_text(&mut app, 100, 24);
    app.handle_key(ctrl_key('a'), &app_tx, &log_tx).unwrap();

    app.focus_pane = FocusPane::Composer;
    app.composer.set_prompt("composer text".to_owned());
    render_to_text(&mut app, 100, 24);
    app.handle_key(ctrl_key('a'), &app_tx, &log_tx).unwrap();
    app.handle_key(ctrl_key('c'), &app_tx, &log_tx).unwrap();

    assert_eq!(take_test_clipboard_text().as_deref(), Some("composer text"));
}

#[test]
fn shared_composer_focus_dismisses_header_picker_before_typing() {
    let (_temp, root) = temp_root();
    let (mut app, tx, logs) = test_app_with_channels(root);
    let _guard = super::super::guarded_fs::forbid_io();
    app.composer.focus = ComposerFocus::Mode;
    app.composer.popover = Some(ComposerPopover::Mode { selected: 0 });
    render_to_text(&mut app, 110, 32);
    assert!(!app.layout.popover_hits.is_empty());
    app.handle_key(ctrl_key('i'), &tx, &logs).unwrap();
    assert!(app.composer.popover.is_none());
    assert!(app.layout.popover_hits.is_empty());
    let letter = KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE);
    app.handle_key(letter, &tx, &logs).unwrap();
    assert_eq!(app.composer.prompt, "a");
}

#[test]
fn shared_composer_collapse_blocks_index_refresh_and_stale_chat_hits() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.composer.set_prompt("@tracked".into());
    app.refresh_file_completion(true);
    assert!(app.composer.file_completion.is_some());
    app.set_shared_composer_expanded(false);
    app.refresh_file_completion(true);
    assert!(app.composer.file_completion.is_none());
    assert_eq!(app.composer.prompt, "@tracked");
    app.set_shared_composer_expanded(true);
    app.open_chat_draft(InteractiveHarness::Codex, InteractivePreset::Default, 0);
    app.refresh_file_completion(true);
    assert!(app.composer.file_completion.is_some());
    app.composer.file_completion = None;
    app.composer.popover = Some(ComposerPopover::Mode { selected: 0 });
    render_to_text(&mut app, 110, 32);
    assert!(!app.layout.popover_hits.is_empty());
    app.open_core_tab(MainView::Settings);
    assert!(app.layout.popover_hits.is_empty());
    assert!(!app.composer_visible());
}

#[test]
fn shared_composer_toggle_preserves_draft_and_reclaims_space_without_io() {
    let (_temp, root) = temp_root();
    let (mut app, tx, logs) = test_app_with_channels(root);
    app.icon_mode = IconMode::Ascii;
    app.add_composer_png_attachment(composer_png_attachment("draft.png", 2, 1, 8))
        .unwrap();
    let _guard = super::super::guarded_fs::forbid_io();
    for mode in [ComposerMode::Workflow, ComposerMode::Interactive] {
        app.composer.mode = mode;
        assert!(render_to_text(&mut app, 110, 32).contains("[v]"));
        let height = app.layout.main_content.unwrap().height;
        let button = app.layout.composer_toggle.unwrap();
        let click = MouseEventKind::Down(MouseButton::Left);
        app.handle_mouse_event(mouse(click, button.x, button.y));
        assert_eq!(app.focus_pane, FocusPane::Main);
        assert!(app.layout.composer_prompt.is_none());
        assert!(app.layout.composer_workflow_preview_area.is_none());
        assert!(app.layout.composer_control_hits.is_empty());
        let text = render_to_text(&mut app, 110, 32);
        assert!(text.contains("Composer · Draft"));
        assert!(app.layout.main_content.unwrap().height > height);
        assert!(render_to_text(&mut app, 18, 14).contains("[^]"));
        let button = app.layout.composer_toggle.unwrap();
        app.handle_mouse_event(mouse(click, button.x, button.y));
        assert_eq!(app.focus_pane, FocusPane::Composer);
        for code in [KeyCode::Char('z'), KeyCode::Left] {
            app.handle_key(KeyEvent::new(code, KeyModifiers::NONE), &tx, &logs)
                .unwrap();
        }
        app.handle_key(ctrl_key('i'), &tx, &logs).unwrap();
        assert!(!app.composer_visible());
        app.handle_key(ctrl_key('i'), &tx, &logs).unwrap();
        assert_eq!(app.composer.cursor, 0);
        assert_eq!(app.composer.image_attachments.len(), 1);
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), &tx, &logs)
            .unwrap();
        assert!(app.shared_composer_expanded);
    }
    assert_eq!(app.composer.prompt, "zz");
    app.set_shared_composer_expanded(true);
    app.handle_composer_paste_text("line\n".repeat(20).as_str());
    let cursor = app.composer.cursor;
    app.composer.popover = Some(ComposerPopover::Mode { selected: 0 });
    app.handle_key(ctrl_key('i'), &tx, &logs).unwrap();
    assert!(app.composer.popover.is_none());
    app.handle_key(ctrl_key('i'), &tx, &logs).unwrap();
    assert_eq!(app.composer.collapsed_pastes.len(), 1);
    assert_eq!(app.composer.cursor, cursor);
}

#[test]
fn shared_composer_defaults_follow_tab_and_pane_identity() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    let dashboard = app.active_tab_id().unwrap();
    let left = app.active_pane_id;
    app.open_core_tab(MainView::Settings);
    assert!(!app.shared_composer_expanded);
    app.set_shared_composer_expanded(true);
    app.activate_tab_by_id(app.active_tab_id().unwrap());
    app.reveal_side_panel(SidePanel::Git);
    render_to_text(&mut app, 140, 32);
    assert!(app.shared_composer_expanded);
    app.open_core_tab(MainView::Charts);
    assert!(!app.shared_composer_expanded);
    app.set_shared_composer_expanded(true);
    app.split_active_pane_right();
    let right = app.active_pane_id;
    assert_ne!(left, right);
    assert!(!app.shared_composer_expanded);
    app.set_shared_composer_expanded(true);
    app.focus_pane(left);
    assert!(!app.shared_composer_expanded);
    app.activate_tab_by_id(dashboard);
    assert!(app.shared_composer_expanded);
    assert_eq!(app.focus_pane, FocusPane::Main);
    app.focus_pane(right);
    app.close_active_tab();
    assert!(app.shared_composer_expanded);
    app.push_tab(MainTabKind::GitDiff(synthetic_diff_tab(
        synthetic_diff_document(&["old"], &["new"]),
    )));
    assert!(!app.shared_composer_expanded);
}

#[test]
fn focused_process_tab_collapses_composer_and_routes_terminal_keys_to_pty() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    let written = Arc::new(Mutex::new(Vec::new()));
    let mut tab = process_stub(&root, "terminal");
    tab.writer = Some(recording_writer(written.clone()));
    app.push_tab(MainTabKind::Process(Box::new(tab)));

    app.set_side_panel_visible(true);
    let text = render_to_text(&mut app, 100, 24);
    assert!(text.contains("Composer"));
    assert!(app.layout.composer_prompt.is_none());
    assert_eq!(app.layout.composer.unwrap().height, 1);
    assert!(app.layout.side_panel.is_some());

    let pane_count = app.pane_tree.leaf_count();
    app.status_message = None;
    for key in [
        KeyEvent::new(KeyCode::Char('h'), KeyModifiers::NONE),
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        KeyEvent::new(KeyCode::Left, KeyModifiers::NONE),
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE),
        ctrl_key('c'),
        ctrl_key('p'),
        KeyEvent::new(KeyCode::Char('x'), KeyModifiers::ALT),
        alt_key(KeyCode::Char('\\')),
        alt_key(KeyCode::Char('-')),
        KeyEvent::new(KeyCode::F(1), KeyModifiers::NONE),
        KeyEvent::new(KeyCode::Up, KeyModifiers::NONE),
        KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE),
    ] {
        app.handle_key(key, &app_tx, &log_tx).unwrap();
    }
    assert_eq!(
        &*written.lock().unwrap(),
        b"h\r\x1b[D\x1b\t\x03\x10\x1bx\x1b\\\x1b-\x1bOP\x1b[Ar"
    );
    assert_eq!(app.pane_tree.leaf_count(), pane_count);
    assert!(app.command_palette.is_none());
    assert_eq!(app.focus_pane, FocusPane::Main);
    assert!(app.status_message.is_none());
    assert!(app.confirmation.is_none());
}

#[test]
fn codex_session_question_with_composer_draft_uses_modal_notice() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    clear_startup_tab(&mut app);
    let tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(codex_session_stub(
        "Codex session",
    ))));

    app.handle_codex_session_event(
        tab_id,
        CodexSessionEvent::UserQuestion {
            restored_indices: vec![],
            explain: None,
            question: "Choose a path.".to_owned(),
            options: vec![UserQuestionOption {
                label: "Continue".to_owned(),
                description: String::new(),
                recommended: true,
            }],
            kind: HarnessQuestionKind::CodexAppServerUserInput,
            answer_sender: mpsc::unbounded_channel().0,
        },
    );
    app.focus_pane = FocusPane::Composer;
    app.composer.set_prompt("draft prompt".to_owned());
    app.icon_mode = IconMode::Ascii;
    app.composer.caret_epoch =
        Instant::now() - COMPOSER_CARET_BLINK_INTERVAL - Duration::from_millis(50);

    let hidden = render_to_buffer(&mut app, 100, 24);
    let hidden_hit = app.layout.composer_dialog_notice_hit.expect("notice hit");
    let hidden_composer = app.layout.composer.expect("embedded composer area");
    assert_eq!(hidden_hit.y, hidden_composer.y);
    assert!(
        buffer_to_text(&hidden).contains("Question waiting"),
        "{}",
        buffer_to_text(&hidden)
    );
    assert_eq!(
        buffer_row_text(&hidden, hidden_hit.y, hidden_hit.x, 3),
        "   "
    );
    for x in hidden_composer.x..hidden_composer.right() {
        assert_eq!(
            hidden[(x, hidden_composer.y)].bg,
            app.palette.composer_bg,
            "hidden embedded header background at x={x}"
        );
    }

    assert!(app.current_visible_modal_dialog().is_none());
    assert!(app.layout.user_question_option_hits.is_empty());
    assert_eq!(
        app.modal_dialog_notice().map(|notice| notice.label()),
        Some("Question waiting".to_owned())
    );

    app.composer.caret_epoch = Instant::now();
    let visible = render_to_buffer(&mut app, 100, 24);
    let visible_hit = app
        .layout
        .composer_dialog_notice_hit
        .expect("notice hit after blink");
    let visible_composer = app
        .layout
        .composer
        .expect("embedded composer area after blink");
    assert_eq!(hidden_hit, visible_hit);
    assert_eq!(
        buffer_row_text(&visible, visible_hit.y, visible_hit.x, 3),
        "[!]"
    );
    for x in visible_composer.x..visible_composer.right() {
        assert_eq!(
            visible[(x, visible_composer.y)].bg,
            app.palette.composer_bg,
            "visible embedded header background at x={x}"
        );
    }

    app.reveal_pending_modal_dialogs();
    render_to_text(&mut app, 100, 24);

    assert!(app.pending_user_question_dialog().is_some());
    assert_eq!(app.layout.user_question_option_hits.len(), 1);
}

#[test]
fn visible_codex_session_request_renders_with_composer_draft() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    clear_startup_tab(&mut app);
    let tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(codex_session_stub(
        "Codex session",
    ))));
    app.composer.prompt = "draft prompt".to_owned();
    app.composer.cursor = app.composer.prompt.len();
    let (answer_sender, _answer_receiver) = mpsc::unbounded_channel();
    app.handle_codex_session_event(
        tab_id,
        CodexSessionEvent::UserQuestion {
            restored_indices: vec![],
            explain: None,
            question: "Visible Codex question with draft?".to_owned(),
            options: vec![UserQuestionOption {
                label: "Answer".to_owned(),
                description: String::new(),
                recommended: true,
            }],
            kind: HarnessQuestionKind::CodexAppServerUserInput,
            answer_sender,
        },
    );

    let text = render_to_text(&mut app, 100, 24);
    assert!(
        !text.contains("Visible Codex question with draft?"),
        "{text}"
    );
    assert_eq!(
        app.modal_dialog_notice().map(|notice| notice.label()),
        Some("Question waiting".to_owned())
    );
}

#[test]
fn plan_number_background_clear_failure_preserves_origin_and_composer() {
    for keep_origin_loaded in [false, true] {
        let (_tmp, root) = temp_git_root();
        let (mut app, tx, _logs, origin) = open_test_standalone_plan(root.clone());
        let session_id = app.codex_session_tab_ref_by_id(origin).unwrap().session_id;
        let tabs_before = app.tabs.len();
        let prompt_before = app.chat_input(session_id).unwrap().prompt.clone();
        let preset_before = app.chat_input(session_id).unwrap().interactive_preset;
        plan_number_key(&mut app, &tx, '2');
        let pending = app.pending_plan_choice.clone().unwrap();
        assert_eq!(pending.choice, PlanChoice::ImplementClear);
        if keep_origin_loaded {
            app.opencode_view = Some(crate::tui::opencode::View::Loading(uuid::Uuid::new_v4()));
        } else {
            app.open_core_tab(MainView::Dashboard);
        }
        let active_before = app.active_pane_tab_id();
        let log_dir = forgra_root(&root).join(CODEX_SESSION_LOG_DIR);
        if log_dir.exists() {
            fs::remove_dir_all(&log_dir).unwrap();
        }
        fs::create_dir_all(log_dir.parent().unwrap()).unwrap();
        fs::write(&log_dir, b"blocked").unwrap();
        app.service_pending_plan_choice(pending.deadline, &tx)
            .unwrap();
        assert!(app.pending_plan_choice.is_none());
        assert_eq!(app.active_pane_tab_id(), active_before);
        assert!(app.pane_tree.pane_for_tab(origin).is_some());
        assert_eq!(app.tabs.len(), tabs_before);
        assert!(app.error_message.is_some());
        let origin_tab = app.codex_session_tab_ref_by_id(origin).unwrap();
        assert_eq!(origin_tab.session_id, session_id);
        assert!(!origin_tab.detached_by_clear);
        assert!(origin_tab.proposal.is_some());
        assert_eq!(app.chat_input(session_id).unwrap().prompt, prompt_before);
        assert_eq!(
            app.chat_input(session_id).unwrap().interactive_preset,
            preset_before
        );
        assert!(app.captured_chat_launches.as_ref().unwrap().is_empty());
        if keep_origin_loaded {
            assert!(app.opencode_view.is_some());
        }
    }
}
