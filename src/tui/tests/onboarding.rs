use super::*;

#[test]
fn disabled_review_onboarding_gray_effort_and_help_without_io() {
    let (_temp, root) = temp_root();
    write_forgra_config(
        &root,
        r#"{"review":{"minimum_impact":"disabled","rework_effort":"always_higher"}}"#,
    );
    let mut app = TuiApp::new(root).unwrap();
    let (tx, _rx) = mpsc::unbounded_channel();
    app.onboarding.as_mut().unwrap().step = OnboardingStep::Tasks;
    app.onboarding.as_mut().unwrap().setup_focus = OnboardingSetupFocus::Review;
    {
        let _guard = super::super::guarded_fs::forbid_io();
        for mode in [IconMode::Ascii, IconMode::Unicode] {
            app.icon_mode = mode;
            let buffer = render_to_buffer(&mut app, 80, 24);
            let text = buffer_to_text(&buffer);
            assert!(text.contains("Disabled"), "{text}");
            assert!(text.contains("Tests proceed directly to Git."), "{text}");
            assert!(text.contains("Always higher"), "{text}");
            let (name_x, name_y) = text_position(&buffer, "Review rework effort").unwrap();
            assert!(buffer[(name_x, name_y)].modifier.contains(Modifier::BOLD));
            assert_eq!(buffer[(name_x, name_y)].fg, app.palette.muted);
            let (value_x, value_y) = text_position(&buffer, "Always higher").unwrap();
            assert_eq!(value_y, name_y + 1);
            assert_eq!(buffer[(value_x, value_y)].fg, app.palette.muted);
            assert_eq!(buffer[(name_x, value_y)].fg, app.palette.muted);
            assert!(
                !app.layout
                    .onboarding_actions
                    .iter()
                    .any(|(_, action)| matches!(
                        action,
                        OnboardingAction::Setting(OnboardingSetupFocus::Effort, _)
                    ))
            );
        }
    }
    app.handle_onboarding_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE), &tx)
        .unwrap();
    assert_eq!(
        app.onboarding.as_ref().unwrap().setup_focus,
        OnboardingSetupFocus::Subtasks
    );
    app.onboarding.as_mut().unwrap().setup_focus = OnboardingSetupFocus::Review;
    app.handle_onboarding_key(KeyEvent::new(KeyCode::BackTab, KeyModifiers::NONE), &tx)
        .unwrap();
    assert_eq!(
        app.onboarding.as_ref().unwrap().setup_focus,
        OnboardingSetupFocus::MaxActive
    );
    let wizard = app.onboarding.as_mut().unwrap();
    wizard.setup_focus = OnboardingSetupFocus::Effort;
    wizard.effort = crate::harness_config::ReviewReworkEffort::AlwaysHigher;
    wizard.minimum = ReviewMinimum::Disabled;
    app.handle_onboarding_key(KeyEvent::new(KeyCode::Left, KeyModifiers::NONE), &tx)
        .unwrap();
    app.handle_onboarding_key(KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE), &tx)
        .unwrap();
    assert_eq!(
        app.onboarding.as_ref().unwrap().effort,
        crate::harness_config::ReviewReworkEffort::AlwaysHigher
    );
    assert_eq!(
        app.forgra_config.review.rework_effort,
        Some(crate::harness_config::ReviewReworkEffort::AlwaysHigher)
    );
}

#[test]
fn onboarding_subtasks_threshold_inherits_cycles_resets_and_focuses() {
    use crate::harness_config::RefactorMinimum;

    // Inherited project value (as seeded from global defaults) initializes
    // the wizard on first launch, with Review disabled.
    let (_temp, root) = temp_root();
    write_forgra_config(
        &root,
        r#"{"subtasks":{"minimum_difficulty":"xhigh"},"replan":{"minimum_difficulty":"low"},"review":{"minimum_impact":"disabled"}}"#,
    );
    let mut app = TuiApp::new(root.clone()).unwrap();
    let (tx, _rx) = mpsc::unbounded_channel();
    {
        let wizard = app.onboarding.as_mut().unwrap();
        assert_eq!(wizard.subtasks, RefactorMinimum::XHigh);
        assert_eq!(
            app.forgra_config.replan.minimum_difficulty,
            RefactorMinimum::Low
        );
        wizard.set_step(OnboardingStep::Tasks);
    }
    {
        let _guard = super::super::guarded_fs::forbid_io();
        for _ in 0..2 {
            let text = render_to_text(&mut app, 120, 40);
            assert!(!text.contains("Minimum replan difficulty"), "{text}");
            assert!(text.contains("Minimum auto-subtask difficulty"), "{text}");
            assert!(text.contains("9+"), "{text}");
            assert!(text.contains("Split scored Auto Plans rated 9+."), "{text}");
            assert!(!text.contains("Classification"), "{text}");
            assert!(
                app.layout
                    .onboarding_actions
                    .iter()
                    .any(|(_, action)| matches!(
                        action,
                        OnboardingAction::Setting(OnboardingSetupFocus::Subtasks, _)
                    )),
                "subtasks mouse controls must stay available with Review disabled"
            );
        }
    }
    // Review-disabled focus sequence: Review -> Subtasks -> Refactor.
    app.onboarding.as_mut().unwrap().setup_focus = OnboardingSetupFocus::Review;
    for expected in [
        OnboardingSetupFocus::Subtasks,
        OnboardingSetupFocus::Refactor,
        OnboardingSetupFocus::MaxActive,
    ] {
        app.handle_onboarding_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE), &tx)
            .unwrap();
        assert_eq!(app.onboarding.as_ref().unwrap().setup_focus, expected);
    }
    app.handle_onboarding_key(KeyEvent::new(KeyCode::BackTab, KeyModifiers::NONE), &tx)
        .unwrap();
    assert_eq!(
        app.onboarding.as_ref().unwrap().setup_focus,
        OnboardingSetupFocus::Refactor
    );
    app.handle_onboarding_key(KeyEvent::new(KeyCode::BackTab, KeyModifiers::NONE), &tx)
        .unwrap();
    assert_eq!(
        app.onboarding.as_ref().unwrap().setup_focus,
        OnboardingSetupFocus::Subtasks
    );

    // Cycling wraps through all five thresholds; Up/Down mirror Left/Right.
    let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
    for (press, expected) in [
        (KeyCode::Right, RefactorMinimum::Disabled),
        (KeyCode::Down, RefactorMinimum::Low),
        (KeyCode::Left, RefactorMinimum::Disabled),
        (KeyCode::Up, RefactorMinimum::XHigh),
    ] {
        app.handle_onboarding_key(key(press), &tx).unwrap();
        assert_eq!(app.onboarding.as_ref().unwrap().subtasks, expected);
    }
    // Mouse cycling selects the Subtasks focus and advances it.
    onboarding_click(
        &mut app,
        OnboardingAction::Setting(OnboardingSetupFocus::Subtasks, KeyCode::Right),
    );
    assert_eq!(
        app.onboarding.as_ref().unwrap().setup_focus,
        OnboardingSetupFocus::Subtasks
    );
    assert_eq!(
        app.onboarding.as_ref().unwrap().subtasks,
        RefactorMinimum::Disabled
    );
    // Reset restores the Disabled default in the wizard only.
    app.handle_onboarding_key(key(KeyCode::Char(' ')), &tx)
        .unwrap();
    assert_eq!(
        app.onboarding.as_ref().unwrap().subtasks,
        RefactorMinimum::Disabled
    );

    // With Review enabled, Subtasks sits after Effort and before Refactor
    // in the full sequence.
    {
        let wizard = app.onboarding.as_mut().unwrap();
        wizard.minimum = ReviewMinimum::Medium;
        wizard.setup_focus = OnboardingSetupFocus::Review;
    }
    for expected in [
        OnboardingSetupFocus::Effort,
        OnboardingSetupFocus::Subtasks,
        OnboardingSetupFocus::Refactor,
    ] {
        app.handle_onboarding_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE), &tx)
            .unwrap();
        assert_eq!(app.onboarding.as_ref().unwrap().setup_focus, expected);
    }

    // Narrow layout uses the compact Subtasks label and keeps the value.
    app.onboarding.as_mut().unwrap().subtasks = RefactorMinimum::Medium;
    {
        let _guard = super::super::guarded_fs::forbid_io();
        for _ in 0..2 {
            let text = render_to_text(&mut app, 52, 40);
            assert!(
                text.contains("Subtasks  Split scored Auto Plans rated 4+."),
                "{text}"
            );
        }
    }
}

#[test]
fn onboarding_fresh_wizard_starts_with_disabled_subtasks() {
    use crate::harness_config::RefactorMinimum;

    // No saved project threshold: the fresh wizard starts at Disabled and
    // renders the automatic-execution hint without writing configuration.
    let (_temp, root) = temp_root();
    let mut app = TuiApp::new(root.clone()).unwrap();
    assert_eq!(
        app.onboarding.as_ref().unwrap().subtasks,
        RefactorMinimum::Disabled
    );
    app.onboarding
        .as_mut()
        .unwrap()
        .set_step(OnboardingStep::Tasks);
    app.onboarding.as_mut().unwrap().setup_focus = OnboardingSetupFocus::Subtasks;
    {
        let _guard = super::super::guarded_fs::forbid_io();
        let text = render_to_text(&mut app, 120, 40);
        assert!(text.contains("Minimum auto-subtask difficulty"), "{text}");
        assert!(text.contains("Disabled"), "{text}");
        assert!(text.contains("Skip automatic subtasks."), "{text}");
    }
    assert!(!forgra_config_path(&root).exists());
}

#[test]
fn onboarding_marker_config_parses_and_saves_current_keys() {
    let config = parse_tui_config(
        r#"{
            "icons": "ascii",
            "onboarding": {
                "completed_version": 1,
                "completed_at": "2026-06-30T00:00:00Z",
                "skipped": true
            }
        }"#,
    )
    .unwrap();

    assert!(config.onboarding.completed_v1());
    assert_eq!(
        config.onboarding.completed_at.as_deref(),
        Some("2026-06-30T00:00:00Z")
    );
    assert!(config.onboarding.skipped);

    let (_temp, root) = temp_root();
    write_tui_config(&root, r#"{"icons":"nerd","onboarding":{"skipped":false}}"#);
    save_tui_onboarding_marker_config(&root, true, "2026-06-30T00:00:00Z").unwrap();
    let value: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(tui_config_path(&root)).unwrap()).unwrap();

    assert_eq!(value["icons"], "nerd");
    assert_eq!(value["onboarding"]["completed_version"], 1);
    assert_eq!(value["onboarding"]["skipped"], true);
}

#[test]
fn first_launch_onboarding_skip_writes_marker() {
    let (_temp, root) = temp_root();
    let mut app = TuiApp::new(root.clone()).unwrap();

    // Full Access stays preselected.
    assert_eq!(
        app.onboarding.as_ref().unwrap().automation,
        OnboardingAutomationChoice::FullAccess
    );

    app.skip_onboarding();

    assert!(app.onboarding.is_none());
    let value: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(tui_config_path(&root)).unwrap()).unwrap();
    assert_eq!(value["onboarding"]["completed_version"], 1);
    assert_eq!(value["onboarding"]["skipped"], true);
}

async fn apply_onboarding_with_test_command(app: &mut TuiApp, root: &Utf8Path, name: &str) {
    app.onboarding.as_mut().unwrap().test_commands =
        vec![passing_onboarding_test_command(root, name)];
    let (tx, mut rx) = mpsc::unbounded_channel();
    app.apply_onboarding_with_adapters(&tx, HarnessAdapterMap::new());
    receive_and_handle_onboarding_test_run_finished(app, &mut rx).await;
}

#[tokio::test]
async fn onboarding_apply_writes_and_rerun_overwrites_chat_default_mode_approval() {
    let (_tmp, root) = temp_git_root();
    write_tui_config(&root, r#"{"chats":{"default_mode_approval":"auto"}}"#);
    let mut app = TuiApp::new(root.clone()).unwrap();
    assert_eq!(app.chat_default_mode_approval, ApprovalPolicy::Auto);
    app.handle_tui_message(TuiMessage::DoctorFinished(onboarding_doctor_report(
        HarnessKind::Codex,
        true,
    )));
    let wizard = app.onboarding.as_mut().unwrap();
    assert_eq!(wizard.automation, OnboardingAutomationChoice::FullAccess);
    wizard.automation = OnboardingAutomationChoice::Auto;
    apply_onboarding_with_test_command(&mut app, &root, "onboarding-chat-default-auto").await;
    assert!(app.onboarding.is_none(), "{:?}", app.error_message);
    assert_eq!(app.error_message, None);
    assert_eq!(app.chat_default_mode_approval, ApprovalPolicy::Auto);
    let saved: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(tui_config_path(&root)).unwrap()).unwrap();
    assert_eq!(saved["chats"]["default_mode_approval"], "auto");

    app.start_onboarding_from_settings();
    assert_eq!(
        app.onboarding.as_ref().unwrap().automation,
        OnboardingAutomationChoice::FullAccess
    );
    apply_onboarding_with_test_command(&mut app, &root, "onboarding-chat-default-full").await;
    assert!(app.onboarding.is_none(), "{:?}", app.error_message);
    assert_eq!(app.error_message, None);
    assert_eq!(app.chat_default_mode_approval, ApprovalPolicy::FullAccess);
    let saved: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(tui_config_path(&root)).unwrap()).unwrap();
    assert_eq!(saved["chats"]["default_mode_approval"], "full_access");
}

#[test]
fn onboarding_skip_leaves_chat_default_mode_approval_untouched() {
    let (_tmp, root) = temp_git_root();
    write_tui_config(&root, r#"{"chats":{"default_mode_approval":"auto"}}"#);
    let mut app = TuiApp::new(root.clone()).unwrap();
    app.skip_onboarding();
    assert!(app.onboarding.is_none());
    assert_eq!(app.chat_default_mode_approval, ApprovalPolicy::Auto);
    let saved: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(tui_config_path(&root)).unwrap()).unwrap();
    assert_eq!(saved["chats"]["default_mode_approval"], "auto");
}

#[tokio::test]
async fn onboarding_apply_tui_failure_rolls_back_config_and_setting() {
    let (_tmp, root) = temp_git_root();
    let previous_config = r#"{"queue":{"tests":[["old"]]}}"#;
    write_forgra_config(&root, previous_config);
    let mut app = TuiApp::new(root.clone()).unwrap();
    assert_eq!(app.chat_default_mode_approval, ApprovalPolicy::FullAccess);
    app.handle_tui_message(TuiMessage::DoctorFinished(onboarding_doctor_report(
        HarnessKind::Codex,
        true,
    )));
    app.onboarding.as_mut().unwrap().automation = OnboardingAutomationChoice::Auto;
    let tui_path = tui_config_path(&root);
    let fault_path = tui_path.clone();
    let _fault = set_before_persist_fault_hook(move |persist_path| {
        if persist_path == fault_path.as_std_path() {
            anyhow::bail!("injected onboarding TUI failure");
        }
        Ok(())
    });
    apply_onboarding_with_test_command(&mut app, &root, "onboarding-chat-default-failure").await;
    assert!(app.onboarding.is_some());
    assert!(
        app.error_message
            .as_deref()
            .is_some_and(|message| message.contains("injected onboarding TUI failure")),
        "{:?}",
        app.error_message
    );
    assert_eq!(app.chat_default_mode_approval, ApprovalPolicy::FullAccess);
    assert_eq!(
        fs::read_to_string(forgra_config_path(&root)).unwrap(),
        previous_config
    );
    assert!(!tui_path.exists());
}

#[test]
fn onboarding_s_key_does_not_skip_and_esc_persists_skip_marker() {
    let (_temp, root) = temp_root();
    let mut app = TuiApp::new(root.clone()).unwrap();
    let (app_tx, _) = mpsc::unbounded_channel();

    app.handle_onboarding_key(
        KeyEvent::new(KeyCode::Char('S'), KeyModifiers::NONE),
        &app_tx,
    )
    .unwrap();

    assert!(app.onboarding.is_some());
    assert!(fs::read_to_string(tui_config_path(&root)).is_err());

    app.handle_onboarding_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), &app_tx)
        .unwrap();

    assert!(app.onboarding.is_none());
    let value: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(tui_config_path(&root)).unwrap()).unwrap();
    assert_eq!(value["onboarding"]["completed_version"], 1);
    assert_eq!(value["onboarding"]["skipped"], true);
}

#[test]
fn onboarding_warning_tracks_primary_without_io() {
    let (_temp, root) = temp_root();
    let mut app = TuiApp::new(root).unwrap();
    app.handle_tui_message(TuiMessage::DoctorFinished(onboarding_harness_report(
        true, true,
    )));
    app.onboarding
        .as_mut()
        .unwrap()
        .set_step(OnboardingStep::Models);
    let _guard = super::super::guarded_fs::forbid_io();
    for primary in [
        HarnessKind::Antigravity,
        HarnessKind::Codex,
        HarnessKind::OpenCode,
    ] {
        app.onboarding.as_mut().unwrap().primary_harness = Some(primary);
        for _ in 0..2 {
            let text = render_to_text(&mut app, 52, 60);
            assert!(text.contains("Applying onboarding"), "{text}");
            assert!(text.contains("18 roles."), "{text}");
            assert!(
                !text.contains("Customized Explain settings stay unchanged"),
                "{text}"
            );
            assert!(
                !text
                    .lines()
                    .any(|line| line.contains("Applying onboarding") && line.contains("18 roles."))
            );
        }
    }
}

#[test]
fn onboarding_harness_table_shows_opencode_ready_after_acp_confirmation() {
    let (_temp, root) = temp_root();
    let mut app = TuiApp::new(root).unwrap();
    let mut report = onboarding_doctor_report(HarnessKind::OpenCode, true);
    report.harnesses[0].auth = "ACP v1 confirmed".to_owned();
    app.handle_tui_message(TuiMessage::DoctorFinished(report));
    let _guard = super::super::guarded_fs::forbid_io();
    let text = render_to_text(&mut app, 120, 30);
    let row = text
        .lines()
        .find(|line| line.contains("OpenCode") && line.contains("[x]"))
        .expect("OpenCode harness row");
    assert!(row.contains("Ready"), "{row}\n{text}");
}

#[test]
fn onboarding_setup_descriptions_follow_keys_without_io() {
    use KeyCode::{Char, Left, Right, Tab};
    let (_temp, root) = temp_root();
    let mut app = TuiApp::new(root).unwrap();
    app.handle_tui_message(TuiMessage::DoctorFinished(onboarding_harness_report(
        true, false,
    )));
    let (tx, _rx) = mpsc::unbounded_channel();
    let count = crate::runtime_config::default_for_cpus(crate::runtime_config::available_cpus());
    let noun = if count == 1 { "task" } else { "tasks" };
    let automatic = "Use half the CPUs, rounded down (min 1).";
    let fixed = format!("Fixed limit of {count} active {noun}.");
    let _guard = super::super::guarded_fs::forbid_io();
    let mut check = |keys: &[KeyCode], expected: &str| {
        for &key in keys {
            app.handle_onboarding_key(KeyEvent::new(key, KeyModifiers::NONE), &tx)
                .unwrap();
        }
        let text = render_to_text(&mut app, 80, 24);
        assert!(text.contains(expected), "{text}");
    };
    check(&[Char('4')], automatic);
    check(&[], &format!("{count} (auto)"));
    check(&[Left], "Fixed limit");
    if count > 1 {
        check(&[Right], &fixed);
    } else {
        check(&[], &fixed);
    }
    check(&[Char(' ')], automatic);
    check(&[Tab, Left], "Block on any finding.");
    check(&[Right, Right], "Block on High findings only.");
    check(&[Right], "Tests proceed directly to Git.");
    check(&[Char(' ')], "Block on Medium or High findings.");
    check(&[Tab, Left], "Reuse the original Implement effort.");
    check(&[Right, Right], "Raise effort one level per repair.");
    check(&[Char(' ')], "Raise effort as findings warrant.");
    check(&[Tab, Right], "Split all scored Auto Plans.");
    for threshold in ["4+", "7+", "9+"] {
        check(
            &[Right],
            &format!("Split scored Auto Plans rated {threshold}."),
        );
    }
    check(&[Right], "Skip automatic subtasks.");
    check(&[Tab, Right], "Run Refactor on plans rated 9+.");
    check(&[Right], "Skip Refactor.");
    check(&[Right], "Run Refactor on all plans.");
    check(&[Right], "Run Refactor on plans rated 4+.");
    check(&[Char(' ')], "Run Refactor on plans rated 7+.");
}

#[test]
fn onboarding_controls_scroll_reset_and_navigate_without_io() {
    use crate::workflows::types::ReviewMinimum;
    let (_temp, root) = temp_root();
    let mut app = TuiApp::new(root).unwrap();
    app.icon_mode = IconMode::Ascii;
    app.handle_tui_message(TuiMessage::DoctorFinished(onboarding_harness_report(
        true, false,
    )));
    app.onboarding.as_mut().unwrap().detection_started = true;
    let (tx, _rx) = mpsc::unbounded_channel();
    let _guard = super::super::guarded_fs::forbid_io();
    for _ in 0..2 {
        render_to_text(&mut app, 72, 15);
        for key in [KeyCode::Char('1'), KeyCode::Char('4'), KeyCode::Right] {
            app.handle_onboarding_key(KeyEvent::new(key, KeyModifiers::NONE), &tx)
                .unwrap();
        }
        assert!(app.onboarding.as_ref().unwrap().max_active.is_some());
        assert!(render_to_text(&mut app, 72, 15).contains("> [-]"));
        for key in [
            KeyCode::Char(' '),
            KeyCode::Tab,
            KeyCode::Left,
            KeyCode::Enter,
            KeyCode::Backspace,
            KeyCode::Tab,
        ] {
            app.handle_onboarding_key(KeyEvent::new(key, KeyModifiers::NONE), &tx)
                .unwrap();
        }
        assert!(render_to_text(&mut app, 72, 15).contains("> [<]  Low"));
        let wizard = app.onboarding.as_ref().unwrap();
        assert_eq!(wizard.max_active, None);
        assert_eq!(wizard.minimum, ReviewMinimum::Low);
        for key in [
            KeyCode::Char(' '),
            KeyCode::BackTab,
            KeyCode::Tab,
            KeyCode::Tab,
            KeyCode::Tab,
            KeyCode::Tab,
            KeyCode::Tab,
        ] {
            app.handle_onboarding_key(KeyEvent::new(key, KeyModifiers::NONE), &tx)
                .unwrap();
        }
        let wizard = app.onboarding.as_ref().unwrap();
        assert_eq!(wizard.setup_focus, OnboardingSetupFocus::MaxActive);
        assert_eq!(wizard.minimum, ReviewMinimum::Medium);
    }
}

#[tokio::test]
async fn onboarding_git_checks_ignore_stale_results_and_preserve_edits() {
    let (_temp, root) = temp_root();
    let mut app = TuiApp::new(root.clone()).unwrap();
    let (tx, _rx) = mpsc::unbounded_channel();
    app.start_onboarding_git_check(&tx);
    let stale = app.onboarding_request_id;
    app.start_onboarding_from_settings();
    app.start_onboarding_git_check(&tx);
    app.finish_onboarding_git_check(stale, OnboardingGit::Ready);
    assert!(app.onboarding.as_ref().unwrap().test_commands.is_empty());
    app.finish_onboarding_git_check(app.onboarding_request_id, OnboardingGit::NoRepository);
    assert!(render_to_text(&mut app, 120, 36).contains("No usable Git repository detected"));
    {
        let _guard = super::super::guarded_fs::forbid_io();
        app.onboarding
            .as_mut()
            .unwrap()
            .set_step(OnboardingStep::Tasks);
        for _ in 0..2 {
            app.handle_onboarding_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE), &tx)
                .unwrap();
        }
        app.handle_onboarding_key(KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE), &tx)
            .unwrap();
        let text = render_to_text(&mut app, 56, 18);
        assert!(
            text.contains("Effort  Raise effort as findings warrant."),
            "{text}"
        );
    }
    let mut result = detect_project_locally(&root);
    result.source = "harness".into();
    app.handle_onboarding_detection_finished(0, result.clone());
    assert!(app.onboarding.as_ref().unwrap().test_commands.is_empty());
    result.commands.push(vec!["test".into()]);
    app.handle_onboarding_detection_finished(0, result);
    assert_eq!(app.onboarding.as_ref().unwrap().test_commands.len(), 2);
    app.start_onboarding_from_settings();
    app.start_onboarding_git_check(&tx);
    app.finish_onboarding_git_check(app.onboarding_request_id, OnboardingGit::Ready);
    assert_eq!(
        app.onboarding.as_ref().unwrap().test_commands,
        detect_project_locally(&root).commands
    );
    app.start_onboarding_from_settings();
    app.start_onboarding_git_check(&tx);
    app.finish_onboarding_git_check(app.onboarding_request_id, OnboardingGit::Unavailable);
    app.workspace_owner = None;
    {
        let _guard = super::super::guarded_fs::forbid_io();
        use OnboardingStep::*;
        for step in [Harnesses, Automation, Models, Tasks, GitHub, Tests] {
            app.onboarding.as_mut().unwrap().set_step(step);
            let buffer = render_to_buffer(&mut app, 80, 24);
            let hit = onboarding_body_hit(&app);
            let body = buffer_area_text(&buffer, hit.body_area);
            assert!(body.contains("Git is unavailable"), "{step:?}\n{body}");
            assert!(body.contains("workspace ownership"), "{step:?}\n{body}");
            if step == Tasks {
                assert_eq!(hit.max_scroll, 0, "{body}");
                assert_eq!(body.matches("[Reset]").count(), 5, "{body}");
            }
        }
    }
    app.onboarding.as_mut().unwrap().editing_command = Some("draft".into());
    let text = render_to_text(&mut app, 120, 36);
    assert!(
        text.contains("Git is unavailable")
            && text.contains("workspace ownership")
            && text.contains("draft"),
        "{text}"
    );
    let esc = KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE);
    app.handle_onboarding_key(esc, &tx).unwrap();
    assert!(app.onboarding.is_some());
    app.handle_onboarding_key(esc, &tx).unwrap();
    assert!(app.onboarding.is_none());
    assert!(!tui_config_path(&root).exists());
    assert!(!crate::harness_config::config_path(&root).exists());
}

#[test]
fn onboarding_setup_page_renders_versions_and_states() {
    let (_temp, root) = temp_root();
    let mut app = TuiApp::new(root).unwrap();
    app.onboarding.as_mut().unwrap().step = OnboardingStep::Harnesses;

    let pending_text = render_to_text(&mut app, 120, 30);

    assert!(pending_text.contains("1 Harnesses"), "{pending_text}");
    assert!(pending_text.contains("Enable the tools"), "{pending_text}");
    assert!(pending_text.contains("Automation"), "{pending_text}");
    assert!(pending_text.contains("Harnesses"), "{pending_text}");
    assert!(pending_text.contains("Harness"), "{pending_text}");
    assert!(pending_text.contains("Primary"), "{pending_text}");
    assert!(pending_text.contains("Version"), "{pending_text}");
    assert!(pending_text.contains("Detecting"), "{pending_text}");

    app.handle_tui_message(TuiMessage::DoctorFinished(DoctorReport {
        tools: Vec::new(),
        harnesses: vec![
            HarnessCapability {
                name: "codex".to_owned(),
                path: Some("codex-path".to_owned()),
                available: true,
                version: Some("codex 1.2.3".to_owned()),
                auth: "ok".to_owned(),
                adapter: "test".to_owned(),
            },
            HarnessCapability {
                name: "antigravity".to_owned(),
                path: None,
                available: false,
                version: None,
                auth: "missing".to_owned(),
                adapter: "test".to_owned(),
            },
        ],
        recent_crashes: Vec::new(),
    }));
    {
        let onboarding = app.onboarding.as_mut().unwrap();
        onboarding.step = OnboardingStep::Harnesses;
        onboarding.setup_focus = OnboardingSetupFocus::Harnesses;
    }

    let buffer = render_to_buffer(&mut app, 120, 40);
    let text = buffer_to_text(&buffer);
    let codex_row = row_containing(&buffer, "Codex")
        .map(|row| buffer_row_text(&buffer, row, 0, buffer.area.width))
        .expect("Codex row");
    let last = row_containing(&buffer, "Missing").expect("Antigravity row");
    let opencode_row = buffer_row_text(&buffer, last + 1, 0, buffer.area.width);
    let body = onboarding_body_hit(&app).body_area;
    let antigravity_row = buffer_row_text(&buffer, last, body.x, body.width);
    assert!(opencode_row.contains("OpenCode"), "{opencode_row}");
    assert!(opencode_row.contains("Missing"), "{opencode_row}");
    assert!(buffer_row_text(&buffer, last + 3, body.x, body.width).contains("Claude Code"));
    assert!(buffer_row_text(&buffer, last + 4, body.x, body.width).contains("Copilot"));
    assert!(
        buffer_row_text(&buffer, last + 5, body.x, body.width)
            .trim()
            .is_empty()
    );
    assert!(text.contains("Version"), "{text}");
    assert!(codex_row.contains("[x]"), "{codex_row}");
    assert!(codex_row.contains("codex 1.2.3"), "{codex_row}");
    assert!(antigravity_row.contains("Missing"), "{antigravity_row}");
    assert!(antigravity_row.contains("-"), "{antigravity_row}");
    assert!(!codex_row.contains("available"), "{codex_row}");
    assert!(!antigravity_row.contains("available"), "{antigravity_row}");
}

#[test]
fn onboarding_plan_difficulty_profiles_render_aligned_read_only_table_without_io() {
    let (_temp, root) = temp_root();
    let mut app = TuiApp::new(root).unwrap();
    app.handle_tui_message(TuiMessage::DoctorFinished(onboarding_doctor_report(
        HarnessKind::Antigravity,
        true,
    )));
    assert_eq!(
        app.onboarding.as_ref().unwrap().primary_harness,
        Some(HarnessKind::Antigravity)
    );
    let _guard = super::super::guarded_fs::forbid_io();
    for _ in 0..2 {
        let lines = onboarding_setup_body_lines(&mut app, 120, 90);
        let heading = lines
            .iter()
            .position(|line| line.trim() == "Plan difficulty profiles")
            .unwrap_or_else(|| panic!("{lines:#?}"));
        let expected = [
            "  Difficulty  Implement          Review",
            "  9–10        Neon     / XHigh   Neon     / XHigh",
            "  7–8         Hydrogen / High    Hydrogen / High",
            "  4–6         Helium   / High    Helium   / High",
            "  1–3         Helium   / Medium  Helium   / Medium",
        ];
        assert_eq!(&lines[heading + 1..heading + 6], expected, "{lines:#?}");
        assert!(
            !lines
                .iter()
                .any(|line| line.contains("implement_xhigh") || line.contains("review_xhigh")),
            "{lines:#?}"
        );
        let body = onboarding_body_hit(&app).body_area;
        let table_top = body.y + heading as u16 + 1;
        let table_bottom = table_top + expected.len() as u16;
        assert!(
            !app.layout
                .onboarding_actions
                .iter()
                .any(|(rect, _)| { rect.y >= table_top && rect.y < table_bottom })
        );
    }
}

#[test]
fn onboarding_plan_difficulty_profiles_align_ranges_across_inline_wrapped_and_stacked_layouts_without_io()
 {
    let (_temp, root) = temp_root();
    let mut app = TuiApp::new(root).unwrap();
    app.handle_tui_message(TuiMessage::DoctorFinished(onboarding_doctor_report(
        HarnessKind::Antigravity,
        true,
    )));
    let _guard = super::super::guarded_fs::forbid_io();
    let ranges = ["9–10", "7–8", "4–6", "1–3"];
    for width in [120, 40, 24] {
        let lines = onboarding_setup_body_lines(&mut app, width, 200);
        let heading = lines
            .iter()
            .position(|line| line.contains("Plan difficulty"))
            .unwrap_or_else(|| panic!("{lines:#?}"));
        for range in ranges {
            let line = lines[heading..]
                .iter()
                .find(|line| line.trim_start().starts_with(range))
                .unwrap_or_else(|| panic!("missing {range} at width {width}\n{lines:#?}"));
            assert_eq!(line.find(range), Some(2), "width {width}: {line:?}");
        }
    }

    let stacked = onboarding_setup_body_lines(&mut app, 16, 200);
    let heading = stacked
        .iter()
        .position(|line| line.contains("Plan difficult"))
        .unwrap_or_else(|| panic!("{stacked:#?}"));
    for range in ranges {
        let range_line = stacked[heading..]
            .iter()
            .find(|line| line.trim_start().starts_with(range))
            .unwrap_or_else(|| panic!("missing stacked {range}\n{stacked:#?}"));
        assert_eq!(range_line.find(range), Some(2), "{stacked:#?}");
    }
}

#[test]
fn onboarding_plan_difficulty_profiles_keep_ranges_on_single_lines_without_io() {
    let (_temp, root) = temp_root();
    let mut app = TuiApp::new(root).unwrap();
    app.handle_tui_message(TuiMessage::DoctorFinished(onboarding_doctor_report(
        HarnessKind::Antigravity,
        true,
    )));
    let _guard = super::super::guarded_fs::forbid_io();
    let ranges = ["9–10", "7–8", "4–6", "1–3"];
    for width in [35, 36] {
        let lines = onboarding_setup_body_lines(&mut app, width, 200);
        let heading = lines
            .iter()
            .position(|line| line.trim() == "Plan difficulty profiles")
            .unwrap_or_else(|| panic!("{lines:#?}"));
        let table = &lines[heading + 1..];
        for range in ranges {
            let line = table
                .iter()
                .find(|line| line.trim_start().starts_with(range))
                .unwrap_or_else(|| panic!("missing {range} at width {width}\n{lines:#?}"));
            assert_eq!(line.find(range), Some(2), "width {width}: {line:?}");
        }
    }
}

#[test]
fn onboarding_plan_difficulty_profiles_follow_primary_and_hide_without_primary_without_io() {
    let (_temp, root) = temp_root();
    let mut app = TuiApp::new(root).unwrap();
    app.model_catalog = onboarding_setup_test_catalog(HarnessKind::Codex);
    app.handle_tui_message(TuiMessage::DoctorFinished(onboarding_doctor_report(
        HarnessKind::Codex,
        true,
    )));
    let _guard = super::super::guarded_fs::forbid_io();
    let mut table_text = |primary: Option<HarnessKind>| {
        app.onboarding.as_mut().unwrap().primary_harness = primary;
        onboarding_setup_body_lines(&mut app, 120, 90).join("\n")
    };

    let codex = table_text(Some(HarnessKind::Codex));
    assert!(codex.contains("Plan difficulty profiles"), "{codex}");
    assert!(codex.contains("Astra 6.3"), "{codex}");
    assert!(codex.contains("Astra 6.3 / high"), "{codex}");
    assert!(codex.contains("Astra 6.3 / medium"), "{codex}");

    let antigravity = table_text(Some(HarnessKind::Antigravity));
    assert!(
        antigravity.contains("Plan difficulty profiles"),
        "{antigravity}"
    );
    assert!(antigravity.contains("Helium   / Medium"), "{antigravity}");
    assert!(!antigravity.contains("Astra 6.3"), "{antigravity}");

    let opencode = table_text(Some(HarnessKind::OpenCode));
    assert!(opencode.contains("Plan difficulty profiles"), "{opencode}");
    assert!(opencode.contains("deepseek-v4.1-flash"), "{opencode}");
    assert!(opencode.contains("deepseek-v4.1-flash / max"), "{opencode}");
    assert!(
        opencode.contains("deepseek-v4.1-flash / high"),
        "{opencode}"
    );

    let missing = table_text(None);
    assert!(!missing.contains("Plan difficulty profiles"), "{missing}");
    assert!(
        !missing
            .lines()
            .any(|line| line.trim_start().starts_with("9–10")),
        "{missing}"
    );

    let restored = table_text(Some(HarnessKind::Antigravity));
    assert!(restored.contains("Plan difficulty profiles"), "{restored}");
}

#[test]
fn onboarding_plan_difficulty_profiles_wrap_long_models_within_columns_without_io() {
    let (_temp, root) = temp_root();
    write_forgra_config(
        &root,
        &json!({
            "harnesses": { "enabled": ["codex"] },
            "harness_profiles": {
                "long_impl": {
                    "harness": "codex",
                    "model": "Alpha Beta Gamma Delta Epsilon Zeta",
                    "effort": "high"
                },
                "long_review": {
                    "harness": "codex",
                    "model": "Theta Iota Kappa Lambda Mu Nu",
                    "effort": "xhigh"
                }
            },
            "roles": {
                "implement_xhigh": "long_impl",
                "review_xhigh": "long_review"
            }
        })
        .to_string(),
    );
    let mut app = TuiApp::new(root).unwrap();
    app.model_catalog = onboarding_setup_test_catalog(HarnessKind::Codex);
    app.handle_tui_message(TuiMessage::DoctorFinished(onboarding_doctor_report(
        HarnessKind::Codex,
        true,
    )));
    let _guard = super::super::guarded_fs::forbid_io();
    for width in [40, 120] {
        let lines = onboarding_setup_body_lines(&mut app, width, 160);
        let header = lines
            .iter()
            .find(|line| {
                line.contains("Difficulty") && line.contains("Implement") && line.contains("Review")
            })
            .unwrap_or_else(|| panic!("{lines:#?}"));
        let implement_col = header.find("Implement").unwrap();
        let review_col = header.find("Review").unwrap();
        let start = lines
            .iter()
            .position(|line| line.trim_start().starts_with("9–10"))
            .unwrap();
        let end = lines[start + 1..]
            .iter()
            .position(|line| line.trim_start().starts_with("7–8"))
            .map(|offset| start + 1 + offset)
            .unwrap_or_else(|| panic!("{lines:#?}"));
        let block = &lines[start..end];
        if width == 120 {
            assert_eq!(block[0].matches("Astra 6.3 / high").count(), 2);
            continue;
        }
        assert!(block.len() > 1, "{block:#?}");
        assert!(block.iter().all(|line| !line.contains(" / ")), "{block:#?}");
        let normalize = |text: String| text.split_whitespace().collect::<Vec<_>>().join(" ");
        let implement = normalize(
            block
                .iter()
                .map(|line| {
                    line.get(implement_col..review_col)
                        .unwrap_or_else(|| panic!("{line:?}\n{lines:#?}"))
                })
                .collect::<Vec<_>>()
                .join(" "),
        );
        let review = normalize(
            block
                .iter()
                .map(|line| {
                    line.get(review_col..)
                        .unwrap_or_else(|| panic!("{line:?}\n{lines:#?}"))
                })
                .collect::<Vec<_>>()
                .join(" "),
        );
        assert_eq!(implement, "Astra 6.3 high", "{block:#?}");
        assert_eq!(review, "Astra 6.3 high", "{block:#?}");
    }
}

#[test]
fn onboarding_plan_difficulty_profiles_adapt_resize_wrap_and_scroll_without_io() {
    let (_temp, root) = temp_root();
    let mut app = TuiApp::new(root).unwrap();
    app.handle_tui_message(TuiMessage::DoctorFinished(onboarding_doctor_report(
        HarnessKind::Antigravity,
        true,
    )));
    let (tx, _rx) = mpsc::unbounded_channel();
    let _guard = super::super::guarded_fs::forbid_io();

    let wide = onboarding_setup_body_lines(&mut app, 120, 90).join("\n");
    assert!(
        wide.lines().any(|line| line.contains("Difficulty")
            && line.contains("Implement")
            && line.contains("Review")),
        "{wide}"
    );
    assert!(wide.contains("Hydrogen / High"), "{wide}");

    let narrow = onboarding_setup_body_lines(&mut app, 40, 140).join("\n");
    let narrow_header = narrow
        .lines()
        .find(|line| {
            line.contains("Difficulty") && line.contains("Implement") && line.contains("Review")
        })
        .unwrap_or_else(|| panic!("{narrow}"));
    assert!(narrow_header.find("Implement").unwrap() < narrow_header.find("Review").unwrap());
    assert!(narrow.contains("  9–10"), "{narrow}");
    assert!(
        !narrow
            .split_once("Plan difficulty profiles")
            .unwrap()
            .1
            .contains(" / "),
        "{narrow}"
    );
    let narrow_lines = narrow.lines().collect::<Vec<_>>();
    let narrow_xhigh = narrow_lines
        .iter()
        .position(|line| line.trim_start().starts_with("9–10"))
        .unwrap();
    let narrow_block = &narrow_lines[narrow_xhigh..narrow_xhigh + 2];
    assert!(
        narrow_block.iter().any(|line| line.contains("Neon"))
            && narrow_block.iter().any(|line| line.contains("High")),
        "{narrow_block:#?}\n{narrow}"
    );

    let small = onboarding_setup_body_lines(&mut app, 24, 32);
    let hit = onboarding_body_hit(&app);
    assert!(hit.max_scroll > 0);
    let small_lines = small.join("\n");
    if small_lines.contains("Plan difficulty profiles") {
        assert!(!small_lines.lines().any(|line| {
            line.contains("Difficulty") && line.contains("Implement") && line.contains("Review")
        }));
    }
    app.handle_onboarding_key(KeyEvent::new(KeyCode::End, KeyModifiers::NONE), &tx)
        .unwrap();
    assert_eq!(onboarding_body_scroll(&app), hit.max_scroll);
    let scrolled = onboarding_setup_body_lines(&mut app, 24, 32).join("\n");
    assert!(
        scrolled.contains("1–3") && scrolled.contains("Implement") && scrolled.contains("Review"),
        "{scrolled}"
    );
    assert!(onboarding_body_scroll(&app) > 0);

    let resized = onboarding_setup_body_lines(&mut app, 120, 90).join("\n");
    assert!(resized.contains("Plan difficulty profiles"), "{resized}");
    assert!(resized.contains("Hydrogen / High"), "{resized}");
}

#[test]
fn onboarding_role_profiles_render_aligned_read_only_table_without_io() {
    use crate::harness_config::ModelPreset::{Balance, Cheap, Quality};
    let (_temp, root) = temp_root();
    let mut app = TuiApp::new(root).unwrap();
    app.handle_tui_message(TuiMessage::DoctorFinished(onboarding_doctor_report(
        HarnessKind::Codex,
        true,
    )));
    let _guard = super::super::guarded_fs::forbid_io();
    let rule = |width: usize| format!("  {}", "─".repeat(width));
    let cases = [
        (
            HarnessKind::Codex,
            Quality,
            vec![
                "  Role                 Model / Effort".to_owned(),
                "  Plan                 Astra 6.3 / high".to_owned(),
                "  Classification       Astra 6.3 / high".to_owned(),
                "  Labeling             Astra 6.3 / medium".to_owned(),
                "  Replan               Astra 6.3 / high".to_owned(),
                "  Refactor             Astra 6.3 / high".to_owned(),
                rule(39),
                "  Ask                  Astra 6.3 / medium".to_owned(),
                "  Explain              Astra 6.3 / medium".to_owned(),
                "  UI Preview           Astra 6.3 / medium".to_owned(),
                rule(39),
                "  Git                  Astra 6.3 / medium".to_owned(),
                "  Conflict resolution  Astra 6.3 / high".to_owned(),
            ],
        ),
        (
            HarnessKind::Codex,
            Balance,
            vec![
                "  Role                 Model / Effort".to_owned(),
                "  Plan                 Astra 6.3 / high".to_owned(),
                "  Classification       Astra 6.3 / high".to_owned(),
                "  Labeling             Astra 6.3 / low".to_owned(),
                "  Replan               Astra 6.3 / high".to_owned(),
                "  Refactor             Astra 6.3 / high".to_owned(),
                rule(37),
                "  Ask                  Astra 6.3 / low".to_owned(),
                "  Explain              Astra 6.3 / low".to_owned(),
                "  UI Preview           Astra 6.3 / low".to_owned(),
                rule(37),
                "  Git                  Astra 6.3 / low".to_owned(),
                "  Conflict resolution  Astra 6.3 / high".to_owned(),
            ],
        ),
        (
            HarnessKind::Codex,
            Cheap,
            vec![
                "  Role                 Model / Effort".to_owned(),
                "  Plan                 Astra 6.3 / low".to_owned(),
                "  Classification       Astra 6.3 / low".to_owned(),
                "  Labeling             Luna 6    / high".to_owned(),
                "  Replan               Astra 6.3 / low".to_owned(),
                "  Refactor             Astra 6.3 / low".to_owned(),
                rule(37),
                "  Ask                  Luna 6    / high".to_owned(),
                "  Explain              Luna 6    / high".to_owned(),
                "  UI Preview           Luna 6    / high".to_owned(),
                rule(37),
                "  Git                  Luna 6    / high".to_owned(),
                "  Conflict resolution  Astra 6.3 / low".to_owned(),
            ],
        ),
        (
            HarnessKind::Antigravity,
            Quality,
            vec![
                "  Role                 Model / Effort".to_owned(),
                "  Plan                 Neon     / XHigh".to_owned(),
                "  Classification       Neon     / XHigh".to_owned(),
                "  Labeling             Helium   / High".to_owned(),
                "  Replan               Neon     / XHigh".to_owned(),
                "  Refactor             Neon     / XHigh".to_owned(),
                rule(37),
                "  Ask                  Hydrogen / High".to_owned(),
                "  Explain              Hydrogen / High".to_owned(),
                "  UI Preview           Hydrogen / High".to_owned(),
                rule(37),
                "  Git                  Helium   / High".to_owned(),
                "  Conflict resolution  Neon     / XHigh".to_owned(),
            ],
        ),
        (
            HarnessKind::Antigravity,
            Balance,
            vec![
                "  Role                 Model / Effort".to_owned(),
                "  Plan                 Neon   / XHigh".to_owned(),
                "  Classification       Neon   / XHigh".to_owned(),
                "  Labeling             Helium / Medium".to_owned(),
                "  Replan               Neon   / XHigh".to_owned(),
                "  Refactor             Neon   / XHigh".to_owned(),
                rule(36),
                "  Ask                  Helium / High".to_owned(),
                "  Explain              Helium / High".to_owned(),
                "  UI Preview           Helium / High".to_owned(),
                rule(36),
                "  Git                  Helium / Medium".to_owned(),
                "  Conflict resolution  Neon   / XHigh".to_owned(),
            ],
        ),
        (
            HarnessKind::Antigravity,
            Cheap,
            vec![
                "  Role                 Model / Effort".to_owned(),
                "  Plan                 Hydrogen / High".to_owned(),
                "  Classification       Hydrogen / High".to_owned(),
                "  Labeling             Helium   / Low".to_owned(),
                "  Replan               Hydrogen / High".to_owned(),
                "  Refactor             Hydrogen / High".to_owned(),
                rule(38),
                "  Ask                  Helium   / Medium".to_owned(),
                "  Explain              Helium   / Medium".to_owned(),
                "  UI Preview           Helium   / Medium".to_owned(),
                rule(38),
                "  Git                  Helium   / Low".to_owned(),
                "  Conflict resolution  Hydrogen / High".to_owned(),
            ],
        ),
        (
            HarnessKind::OpenCode,
            Quality,
            vec![
                "  Role                 Model / Effort".to_owned(),
                "  Plan                 deepseek-v4.1-flash / max".to_owned(),
                "  Classification       deepseek-v4.1-flash / max".to_owned(),
                "  Labeling             deepseek-v4.1-flash / max".to_owned(),
                "  Replan               deepseek-v4.1-flash / max".to_owned(),
                "  Refactor             deepseek-v4.1-flash / max".to_owned(),
                rule(46),
                "  Ask                  deepseek-v4.1-flash / max".to_owned(),
                "  Explain              deepseek-v4.1-flash / max".to_owned(),
                "  UI Preview           deepseek-v4.1-flash / max".to_owned(),
                rule(46),
                "  Git                  deepseek-v4.1-flash / max".to_owned(),
                "  Conflict resolution  deepseek-v4.1-flash / max".to_owned(),
            ],
        ),
        (
            HarnessKind::OpenCode,
            Balance,
            vec![
                "  Role                 Model / Effort".to_owned(),
                "  Plan                 deepseek-v4.1-flash / max".to_owned(),
                "  Classification       deepseek-v4.1-flash / max".to_owned(),
                "  Labeling             deepseek-v4.1-flash / high".to_owned(),
                "  Replan               deepseek-v4.1-flash / max".to_owned(),
                "  Refactor             deepseek-v4.1-flash / max".to_owned(),
                rule(47),
                "  Ask                  deepseek-v4.1-flash / high".to_owned(),
                "  Explain              deepseek-v4.1-flash / high".to_owned(),
                "  UI Preview           deepseek-v4.1-flash / high".to_owned(),
                rule(47),
                "  Git                  deepseek-v4.1-flash / high".to_owned(),
                "  Conflict resolution  deepseek-v4.1-flash / max".to_owned(),
            ],
        ),
        (
            HarnessKind::OpenCode,
            Cheap,
            vec![
                "  Role                 Model / Effort".to_owned(),
                "  Plan                 deepseek-v4.1-flash / high".to_owned(),
                "  Classification       deepseek-v4.1-flash / high".to_owned(),
                "  Labeling             deepseek-v4.1-flash / low".to_owned(),
                "  Replan               deepseek-v4.1-flash / high".to_owned(),
                "  Refactor             deepseek-v4.1-flash / high".to_owned(),
                rule(47),
                "  Ask                  deepseek-v4.1-flash / low".to_owned(),
                "  Explain              deepseek-v4.1-flash / low".to_owned(),
                "  UI Preview           deepseek-v4.1-flash / low".to_owned(),
                rule(47),
                "  Git                  deepseek-v4.1-flash / low".to_owned(),
                "  Conflict resolution  deepseek-v4.1-flash / high".to_owned(),
            ],
        ),
    ];
    for (primary, preset, expected) in cases {
        {
            let wizard = app.onboarding.as_mut().unwrap();
            wizard.primary_harness = Some(primary);
            wizard.model_preset = preset;
            wizard.set_step(OnboardingStep::Models);
        }
        let buffer = render_to_buffer(&mut app, 140, 160);
        let body = onboarding_body_hit(&app).body_area;
        let lines: Vec<String> = buffer_area_text(&buffer, body)
            .lines()
            .map(|line| line.trim_end().to_owned())
            .collect();
        let heading = lines
            .iter()
            .position(|line| line.trim() == "Role profiles")
            .unwrap_or_else(|| panic!("{lines:#?}"));
        assert_eq!(
            onboarding_role_profiles_lines(&lines),
            expected,
            "{lines:#?}"
        );
        assert_eq!(onboarding_popup_width(&app), 100, "{primary:?} {preset:?}");
        let table_top = body.y + heading as u16 + 1;
        let table_bottom = table_top + expected.len() as u16;
        for divider_offset in [6u16, 10u16] {
            let y = table_top + divider_offset;
            assert_eq!(buffer[(body.x + 2, y)].symbol(), "─");
            assert_eq!(buffer[(body.x + 2, y)].fg, app.palette.muted);
        }
        assert!(
            !app.layout
                .onboarding_actions
                .iter()
                .any(|(rect, _)| { rect.y >= table_top && rect.y < table_bottom }),
            "role table must stay read-only"
        );
    }
}

#[test]
fn onboarding_explain_preview_matches_ask_without_duplicate_warnings_without_io() {
    let (_temp, root) = temp_root();
    let mut app = TuiApp::new(root).unwrap();
    app.model_catalog = onboarding_setup_test_catalog(HarnessKind::OpenCode);
    app.handle_tui_message(TuiMessage::DoctorFinished(onboarding_doctor_report(
        HarnessKind::OpenCode,
        true,
    )));
    let _guard = super::super::guarded_fs::forbid_io();
    let lines = onboarding_setup_body_lines(&mut app, 140, 160);
    let cell = |label: &str| {
        lines
            .iter()
            .find_map(|line| line.trim_start().strip_prefix(label))
            .map(|rest| rest.trim().to_owned())
            .unwrap_or_else(|| panic!("missing {label} in {lines:#?}"))
    };
    assert_eq!(cell("Explain"), cell("Ask"));
    let text = lines.join(" ");
    let collapsed = text.split_whitespace().collect::<Vec<_>>().join(" ");
    assert_eq!(collapsed.matches("is not advertised").count(), 1, "{text}");
}

#[test]
fn onboarding_role_profiles_adapt_responsive_layouts_in_order_without_io() {
    let (_temp, root) = temp_root();
    let mut app = TuiApp::new(root).unwrap();
    app.handle_tui_message(TuiMessage::DoctorFinished(onboarding_doctor_report(
        HarnessKind::OpenCode,
        true,
    )));
    let _guard = super::super::guarded_fs::forbid_io();
    let rule = |width: usize| format!("  {}", "─".repeat(width));
    let assert_dividers_muted_and_read_only =
        |app: &mut TuiApp, width: u16, height: u16, expected_rule: &str| {
            app.onboarding
                .as_mut()
                .unwrap()
                .set_step(OnboardingStep::Models);
            let buffer = render_to_buffer(app, width, height);
            let body = onboarding_body_hit(app).body_area;
            let lines: Vec<String> = buffer_area_text(&buffer, body)
                .lines()
                .map(|line| line.trim_end().to_owned())
                .collect();
            let heading = lines
                .iter()
                .position(|line| line.trim() == "Role profiles")
                .unwrap_or_else(|| panic!("{lines:#?}"));
            let table = onboarding_role_profiles_lines(&lines);
            let table_top = body.y + heading as u16 + 1;
            let table_bottom = table_top + table.len() as u16;
            assert!(
                !app.layout
                    .onboarding_actions
                    .iter()
                    .any(|(rect, _)| rect.y >= table_top && rect.y < table_bottom),
                "width {width}: role table must stay read-only"
            );
            let divider_indices: Vec<usize> = table
                .iter()
                .enumerate()
                .filter_map(|(idx, line)| (line == expected_rule).then_some(idx))
                .collect();
            assert_eq!(divider_indices.len(), 2, "width {width}: {table:#?}");
            let rule_chars = expected_rule.trim_start().chars().count();
            for idx in divider_indices {
                let y = table_top + idx as u16;
                for offset in 0..rule_chars {
                    let cell = &buffer[(body.x + 2 + offset as u16, y)];
                    assert_eq!(cell.symbol(), "─", "width {width}");
                    assert_eq!(cell.fg, app.palette.muted, "width {width}");
                }
            }
            table
        };

    // Rule 1: the usual 100-column dialog still fits the role table.
    let wide_rule = rule(47);
    let wide_table = assert_dividers_muted_and_read_only(&mut app, 140, 160, &wide_rule);
    assert_eq!(onboarding_popup_width(&app), 100);
    assert_eq!(
        wide_table,
        vec![
            "  Role                 Model / Effort".to_owned(),
            "  Plan                 deepseek-v4.1-flash / max".to_owned(),
            "  Classification       deepseek-v4.1-flash / max".to_owned(),
            "  Labeling             deepseek-v4.1-flash / high".to_owned(),
            "  Replan               deepseek-v4.1-flash / max".to_owned(),
            "  Refactor             deepseek-v4.1-flash / max".to_owned(),
            wide_rule.clone(),
            "  Ask                  deepseek-v4.1-flash / high".to_owned(),
            "  Explain              deepseek-v4.1-flash / high".to_owned(),
            "  UI Preview           deepseek-v4.1-flash / high".to_owned(),
            wide_rule.clone(),
            "  Git                  deepseek-v4.1-flash / high".to_owned(),
            "  Conflict resolution  deepseek-v4.1-flash / max".to_owned(),
        ]
    );

    // Rule 2: effort moves below the model, keeping the full role column.
    let effort_below_rule = rule(40);
    let table = assert_dividers_muted_and_read_only(&mut app, 44, 160, &effort_below_rule);
    assert_eq!(onboarding_body_hit(&app).body_area.width, 42);
    assert_eq!(
        table,
        vec![
            "  Role                 Model / Effort".to_owned(),
            "  Plan                 deepseek-v4.1-flash".to_owned(),
            "                       max".to_owned(),
            "  Classification       deepseek-v4.1-flash".to_owned(),
            "                       max".to_owned(),
            "  Labeling             deepseek-v4.1-flash".to_owned(),
            "                       high".to_owned(),
            "  Replan               deepseek-v4.1-flash".to_owned(),
            "                       max".to_owned(),
            "  Refactor             deepseek-v4.1-flash".to_owned(),
            "                       max".to_owned(),
            effort_below_rule.clone(),
            "  Ask                  deepseek-v4.1-flash".to_owned(),
            "                       high".to_owned(),
            "  Explain              deepseek-v4.1-flash".to_owned(),
            "                       high".to_owned(),
            "  UI Preview           deepseek-v4.1-flash".to_owned(),
            "                       high".to_owned(),
            effort_below_rule,
            "  Git                  deepseek-v4.1-flash".to_owned(),
            "                       high".to_owned(),
            "  Conflict resolution  deepseek-v4.1-flash".to_owned(),
            "                       max".to_owned(),
        ]
    );
    assert!(!table[1..].iter().any(|line| line.contains(" / ")));

    // A one-cell wider body keeps the inline slash alignment.
    let inline_table = assert_dividers_muted_and_read_only(&mut app, 52, 160, &wide_rule);
    assert_eq!(onboarding_body_hit(&app).body_area.width, 50);
    assert_eq!(inline_table, wide_table);

    // Rule 3: at 40 columns, Conflict resolution wraps at its space so every
    // model name remains complete.
    let forty_rule = rule(35);
    let table = assert_dividers_muted_and_read_only(&mut app, 40, 160, &forty_rule);
    assert_eq!(onboarding_body_hit(&app).body_area.width, 38);
    assert_eq!(
        table,
        vec![
            "  Role            Model / Effort".to_owned(),
            "  Plan            deepseek-v4.1-flash".to_owned(),
            "                  max".to_owned(),
            "  Classification  deepseek-v4.1-flash".to_owned(),
            "                  max".to_owned(),
            "  Labeling        deepseek-v4.1-flash".to_owned(),
            "                  high".to_owned(),
            "  Replan          deepseek-v4.1-flash".to_owned(),
            "                  max".to_owned(),
            "  Refactor        deepseek-v4.1-flash".to_owned(),
            "                  max".to_owned(),
            forty_rule.clone(),
            "  Ask             deepseek-v4.1-flash".to_owned(),
            "                  high".to_owned(),
            "  Explain         deepseek-v4.1-flash".to_owned(),
            "                  high".to_owned(),
            "  UI Preview      deepseek-v4.1-flash".to_owned(),
            "                  high".to_owned(),
            forty_rule,
            "  Git             deepseek-v4.1-flash".to_owned(),
            "                  high".to_owned(),
            "  Conflict        deepseek-v4.1-flash".to_owned(),
            "  resolution      max".to_owned(),
        ]
    );
    assert!(table.iter().any(|line| line.starts_with("  Conflict    ")));
    assert!(table.iter().any(|line| line.starts_with("  resolution  ")));
    assert!(
        !table
            .iter()
            .any(|line| line.contains("Conflict resolution"))
    );
    assert!(!table[1..].iter().any(|line| line.contains(" / ")));

    // Rule 4: narrower two-column space wraps model names inside their column.
    let wrapped_rule = rule(30);
    let table = assert_dividers_muted_and_read_only(&mut app, 34, 160, &wrapped_rule);
    assert_eq!(onboarding_body_hit(&app).body_area.width, 32);
    assert_eq!(
        table,
        vec![
            "  Role            Model / Effort".to_owned(),
            "  Plan            deepseek-v4.1-".to_owned(),
            "                  flash".to_owned(),
            "                  max".to_owned(),
            "  Classification  deepseek-v4.1-".to_owned(),
            "                  flash".to_owned(),
            "                  max".to_owned(),
            "  Labeling        deepseek-v4.1-".to_owned(),
            "                  flash".to_owned(),
            "                  high".to_owned(),
            "  Replan          deepseek-v4.1-".to_owned(),
            "                  flash".to_owned(),
            "                  max".to_owned(),
            "  Refactor        deepseek-v4.1-".to_owned(),
            "                  flash".to_owned(),
            "                  max".to_owned(),
            wrapped_rule.clone(),
            "  Ask             deepseek-v4.1-".to_owned(),
            "                  flash".to_owned(),
            "                  high".to_owned(),
            "  Explain         deepseek-v4.1-".to_owned(),
            "                  flash".to_owned(),
            "                  high".to_owned(),
            "  UI Preview      deepseek-v4.1-".to_owned(),
            "                  flash".to_owned(),
            "                  high".to_owned(),
            wrapped_rule,
            "  Git             deepseek-v4.1-".to_owned(),
            "                  flash".to_owned(),
            "                  high".to_owned(),
            "  Conflict        deepseek-v4.1-".to_owned(),
            "  resolution      flash".to_owned(),
            "                  max".to_owned(),
        ]
    );
    assert!(table.iter().any(|line| line.contains("deepseek-v4.1-")));
    assert!(table.iter().any(|line| line.trim() == "flash"));
    assert!(
        !table
            .iter()
            .any(|line| line.contains("deepseek-v4.1-flash"))
    );
    assert!(!table[1..].iter().any(|line| line.contains(" / ")));

    // Rule 5: once the longest role word and both headers no longer fit,
    // each role stacks above its model and effort with full indented-width dividers.
    let stacked_rule = rule(25);
    let table = assert_dividers_muted_and_read_only(&mut app, 29, 160, &stacked_rule);
    assert_eq!(onboarding_body_hit(&app).body_area.width, 27);
    assert_eq!(
        table,
        vec![
            "  Plan".to_owned(),
            "    deepseek-v4.1-flash".to_owned(),
            "    max".to_owned(),
            "  Classification".to_owned(),
            "    deepseek-v4.1-flash".to_owned(),
            "    max".to_owned(),
            "  Labeling".to_owned(),
            "    deepseek-v4.1-flash".to_owned(),
            "    high".to_owned(),
            "  Replan".to_owned(),
            "    deepseek-v4.1-flash".to_owned(),
            "    max".to_owned(),
            "  Refactor".to_owned(),
            "    deepseek-v4.1-flash".to_owned(),
            "    max".to_owned(),
            stacked_rule.clone(),
            "  Ask".to_owned(),
            "    deepseek-v4.1-flash".to_owned(),
            "    high".to_owned(),
            "  Explain".to_owned(),
            "    deepseek-v4.1-flash".to_owned(),
            "    high".to_owned(),
            "  UI Preview".to_owned(),
            "    deepseek-v4.1-flash".to_owned(),
            "    high".to_owned(),
            stacked_rule,
            "  Git".to_owned(),
            "    deepseek-v4.1-flash".to_owned(),
            "    high".to_owned(),
            "  Conflict resolution".to_owned(),
            "    deepseek-v4.1-flash".to_owned(),
            "    max".to_owned(),
        ]
    );
}

#[test]
fn onboarding_role_profiles_ascii_dividers_render_without_io() {
    let (_temp, root) = temp_root();
    let mut app = TuiApp::new(root).unwrap();
    app.icon_mode = IconMode::Ascii;
    app.handle_tui_message(TuiMessage::DoctorFinished(onboarding_doctor_report(
        HarnessKind::OpenCode,
        true,
    )));
    app.onboarding
        .as_mut()
        .unwrap()
        .set_step(OnboardingStep::Models);

    let _guard = super::super::guarded_fs::forbid_io();
    for (width, expected_rule_len) in [(140u16, 47usize), (44, 40), (34, 30), (29, 25)] {
        let expected_rule = format!("  {}", "-".repeat(expected_rule_len));
        for _pass in 0..2 {
            let buffer = render_to_buffer(&mut app, width, 160);
            let body = onboarding_body_hit(&app).body_area;
            let lines: Vec<String> = buffer_area_text(&buffer, body)
                .lines()
                .map(|line| line.trim_end().to_owned())
                .collect();
            let heading = lines
                .iter()
                .position(|line| line.trim() == "Role profiles")
                .unwrap_or_else(|| panic!("{lines:#?}"));
            let table = onboarding_role_profiles_lines(&lines);
            let table_top = body.y + heading as u16 + 1;
            let divider_indices: Vec<usize> = table
                .iter()
                .enumerate()
                .filter_map(|(idx, line)| (line == &expected_rule).then_some(idx))
                .collect();
            assert_eq!(divider_indices.len(), 2, "width {width}: {table:#?}");
            assert!(
                !table.iter().any(|line| line.contains('─')),
                "ASCII mode must not emit Unicode dividers at width {width}: {table:#?}"
            );
            for idx in divider_indices {
                let y = table_top + idx as u16;
                for offset in 0..expected_rule_len {
                    let cell = &buffer[(body.x + 2 + offset as u16, y)];
                    assert_eq!(cell.symbol(), "-", "width {width}");
                    assert_eq!(cell.fg, app.palette.muted, "width {width}");
                }
            }
        }
    }
}

#[test]
fn onboarding_role_profiles_resize_scroll_follow_and_hide_without_io() {
    use crate::harness_config::ModelPreset::Balance;
    let (_temp, root) = temp_root();
    let mut app = TuiApp::new(root).unwrap();
    app.handle_tui_message(TuiMessage::DoctorFinished(onboarding_doctor_report(
        HarnessKind::OpenCode,
        true,
    )));
    let (tx, _rx) = mpsc::unbounded_channel();
    let _guard = super::super::guarded_fs::forbid_io();

    let wide = onboarding_setup_body_lines(&mut app, 140, 160).join("\n");
    assert!(
        wide.contains("  Role                 Model / Effort"),
        "{wide}"
    );
    assert!(
        wide.contains("  Plan                 deepseek-v4.1-flash / max"),
        "{wide}"
    );
    assert_eq!(onboarding_popup_width(&app), 100);

    app.onboarding.as_mut().unwrap().model_preset = Balance;
    let changed = onboarding_setup_body_lines(&mut app, 140, 160).join("\n");
    assert!(
        changed.contains("  Conflict resolution  deepseek-v4.1-flash / max"),
        "{changed}"
    );
    assert!(
        changed.contains("  Ask                  deepseek-v4.1-flash / high"),
        "{changed}"
    );
    assert!(
        changed.contains("  Explain              deepseek-v4.1-flash / high"),
        "{changed}"
    );

    {
        let wizard = app.onboarding.as_mut().unwrap();
        wizard.primary_harness = Some(HarnessKind::Antigravity);
        wizard.model_preset = crate::harness_config::ModelPreset::Quality;
    }
    let antigravity = onboarding_setup_body_lines(&mut app, 140, 160).join("\n");
    assert!(
        antigravity.contains("  Conflict resolution  Neon     / XHigh"),
        "{antigravity}"
    );
    assert!(
        antigravity.contains("  Ask                  Hydrogen / High"),
        "{antigravity}"
    );
    assert!(
        antigravity.contains("  Explain              Hydrogen / High"),
        "{antigravity}"
    );

    let narrow = onboarding_setup_body_lines(&mut app, 34, 160).join("\n");
    assert!(
        narrow.contains("  Role            Model / Effort"),
        "{narrow}"
    );
    assert!(narrow.contains("  Conflict        Neon"), "{narrow}");
    assert!(narrow.contains("  resolution      XHigh"), "{narrow}");

    let small = onboarding_setup_body_lines(&mut app, 24, 32);
    let hit = onboarding_body_hit(&app);
    assert!(hit.max_scroll > 0);
    assert!(!small.join("\n").trim().is_empty());
    app.handle_onboarding_key(KeyEvent::new(KeyCode::End, KeyModifiers::NONE), &tx)
        .unwrap();
    assert_eq!(onboarding_body_scroll(&app), hit.max_scroll);
    let scrolled = onboarding_setup_body_lines(&mut app, 24, 32).join("\n");
    assert!(!scrolled.trim().is_empty());
    app.handle_onboarding_key(KeyEvent::new(KeyCode::Home, KeyModifiers::NONE), &tx)
        .unwrap();
    assert_eq!(onboarding_body_scroll(&app), 0);

    let restored = onboarding_setup_body_lines(&mut app, 140, 160).join("\n");
    assert!(
        restored.contains("  Role                 Model / Effort"),
        "{restored}"
    );
    assert!(
        restored.contains("  Plan                 Neon     / XHigh"),
        "{restored}"
    );

    app.onboarding.as_mut().unwrap().primary_harness = None;
    let hidden = onboarding_setup_body_lines(&mut app, 140, 160).join("\n");
    assert!(!hidden.contains("Role profiles"), "{hidden}");
    assert!(!hidden.contains("Model / Effort"), "{hidden}");
    assert!(!hidden.contains("Plan difficulty profiles"), "{hidden}");

    app.onboarding.as_mut().unwrap().primary_harness = Some(HarnessKind::Codex);
    let shown = onboarding_setup_body_lines(&mut app, 140, 160).join("\n");
    assert!(shown.contains("Role profiles"), "{shown}");
    assert!(
        shown.contains("  Role                 Model / Effort"),
        "{shown}"
    );
}

#[test]
fn onboarding_setup_keys_focus_harnesses_disable_primary_and_advance() {
    let (_temp, root) = temp_root();
    let mut app = TuiApp::new(root).unwrap();
    let (app_tx, _) = mpsc::unbounded_channel();
    app.handle_tui_message(TuiMessage::DoctorFinished(onboarding_doctor_report(
        HarnessKind::Codex,
        true,
    )));
    {
        let onboarding = app.onboarding.as_mut().unwrap();
        onboarding.step = OnboardingStep::Harnesses;
        onboarding.detection_started = true;
        onboarding.selected_harness = onboarding
            .harnesses
            .iter()
            .position(|choice| choice.harness == HarnessKind::Codex)
            .unwrap();
    }

    app.handle_onboarding_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE), &app_tx)
        .unwrap();
    {
        let onboarding = app.onboarding.as_ref().unwrap();
        assert_eq!(onboarding.setup_focus, OnboardingSetupFocus::Harnesses);
    }

    app.handle_onboarding_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE), &app_tx)
        .unwrap();
    app.handle_onboarding_key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE), &app_tx)
        .unwrap();

    app.handle_onboarding_key(
        KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE),
        &app_tx,
    )
    .unwrap();

    {
        let onboarding = app.onboarding.as_ref().unwrap();
        let codex = onboarding
            .harnesses
            .iter()
            .find(|choice| choice.harness == HarnessKind::Codex)
            .unwrap();
        assert!(!codex.enabled);
        assert_eq!(onboarding.primary_harness, None);
    }

    app.handle_onboarding_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), &app_tx)
        .unwrap();
    assert_eq!(
        app.onboarding.as_ref().unwrap().step,
        OnboardingStep::Harnesses
    );
    assert!(
        app.error_message
            .as_deref()
            .is_some_and(|message| message.contains("primary harness"))
    );

    app.handle_onboarding_key(
        KeyEvent::new(KeyCode::Char('P'), KeyModifiers::NONE),
        &app_tx,
    )
    .unwrap();
    assert_eq!(
        app.onboarding.as_ref().unwrap().primary_harness,
        Some(HarnessKind::Codex)
    );
    app.onboarding.as_mut().unwrap().detection_started = true;
    app.handle_onboarding_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), &app_tx)
        .unwrap();

    for step in [
        OnboardingStep::Automation,
        OnboardingStep::Models,
        OnboardingStep::Tasks,
        OnboardingStep::GitHub,
    ] {
        assert_eq!(app.onboarding.as_ref().unwrap().step, step);
        app.handle_onboarding_key(
            KeyEvent::new(KeyCode::Char('N'), KeyModifiers::NONE),
            &app_tx,
        )
        .unwrap();
    }
    assert_eq!(app.onboarding.as_ref().unwrap().step, OnboardingStep::Tests);
}

#[test]
fn onboarding_harness_refresh_preserves_edited_tests() {
    let (_temp, root) = temp_root();
    let mut app = TuiApp::new(root).unwrap();
    let mut report = onboarding_harness_report(true, true);
    app.handle_tui_message(TuiMessage::DoctorFinished(report.clone()));
    let wizard = app.onboarding.as_mut().unwrap();
    wizard.step = OnboardingStep::Tests;
    wizard.test_commands = vec![vec!["custom".into()]];
    report.harnesses[1].auth = "signed in".into();
    app.handle_tui_message(TuiMessage::DoctorFinished(report));
    let wizard = app.onboarding.unwrap();
    assert_eq!(wizard.primary_harness, Some(HarnessKind::Codex));
    assert_eq!(wizard.test_commands, vec![vec!["custom"]]);
}

#[test]
fn onboarding_pending_detection_keeps_fallback_commands_read_only() {
    let (_temp, root) = temp_root();
    let mut app = TuiApp::new(root).unwrap();
    let (app_tx, _) = mpsc::unbounded_channel();
    app.handle_tui_message(TuiMessage::DoctorFinished(onboarding_doctor_report(
        HarnessKind::Codex,
        true,
    )));
    {
        let onboarding = app.onboarding.as_mut().unwrap();
        onboarding.step = OnboardingStep::Tests;
        onboarding.primary_harness = Some(HarnessKind::Codex);
        onboarding.detection_pending = true;
        onboarding.detection_started = true;
        onboarding.detection_request_id = 3;
        onboarding.test_commands = vec![vec!["git".to_owned(), "status".to_owned()]];
    }

    let pending_text = render_to_text(&mut app, 120, 30);
    assert!(pending_text.contains("git status"), "{pending_text}");
    assert!(pending_text.contains("[S Stop]"), "{pending_text}");
    assert!(
        !app.layout
            .onboarding_actions
            .iter()
            .any(|(_, action)| matches!(
                action,
                OnboardingAction::Key(KeyCode::Enter) | OnboardingAction::Command(_)
            )),
        "{pending_text}"
    );

    for key in [
        KeyCode::Enter,
        KeyCode::Char('e'),
        KeyCode::Char('a'),
        KeyCode::Char('d'),
        KeyCode::Delete,
        KeyCode::Char('p'),
        KeyCode::Char('n'),
    ] {
        app.handle_onboarding_key(KeyEvent::new(key, KeyModifiers::NONE), &app_tx)
            .unwrap();
    }

    {
        let onboarding = app.onboarding.as_ref().unwrap();
        assert_eq!(onboarding.step, OnboardingStep::Tests);
        assert!(onboarding.editing_command.is_none());
        assert!(!onboarding.test_run_pending);
        assert_eq!(
            onboarding.test_commands,
            vec![vec!["git".to_owned(), "status".to_owned()]]
        );
    }
    assert!(app.error_message.is_none());

    app.handle_tui_message(TuiMessage::Onboarding(
        TuiOnboardingMessage::DetectionFinished {
            request_id: 3,
            result: ProjectDetectionResult {
                project_type_label: "Rust".to_owned(),
                commands: vec![vec!["cargo".to_owned(), "test".to_owned()]],
                source: "harness".to_owned(),
                rationale: "Cargo manifest detected.".to_owned(),
                environment_setup: None,
            },
        },
    ));

    app.handle_onboarding_key(
        KeyEvent::new(KeyCode::Char('e'), KeyModifiers::NONE),
        &app_tx,
    )
    .unwrap();
    let onboarding = app.onboarding.as_ref().unwrap();
    assert_eq!(onboarding.editing_command.as_deref(), Some("cargo test"));
}

#[tokio::test]
async fn onboarding_stop_during_detection_cancels_harness_and_keeps_local_commands() {
    let (_temp, root) = temp_root();
    fs::write(root.join("demo.vcxproj"), "").unwrap();
    let mut app = TuiApp::new(root.clone()).unwrap();
    app.icon_mode = IconMode::Ascii;
    let (app_tx, mut app_rx) = mpsc::unbounded_channel();
    app.handle_tui_message(TuiMessage::DoctorFinished(onboarding_doctor_report(
        HarnessKind::Codex,
        true,
    )));
    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "onboarding_project_detection".to_owned(),
        vec![FakeAction::wait_until_cancelled()],
    )]));
    let mut adapters = HarnessAdapterMap::new();
    adapters.insert(HarnessKind::Codex, fake.clone());
    app.onboarding.as_mut().unwrap().step = OnboardingStep::Tests;

    let config_path = crate::harness_config::config_path(&root);
    let stale = r#"{"harness_profiles":{"plan":{"harness":"fake_claude"}}}"#;
    fs::write(&config_path, stale).unwrap();
    app.start_onboarding_detection_if_needed_with_adapters(&app_tx, adapters.clone());
    while app.onboarding.as_ref().unwrap().detection_pending {
        app.handle_tui_message(receive_tui_message(&mut app_rx).await);
    }
    assert!(
        app.error_message
            .take()
            .unwrap()
            .contains("harness_profiles.plan.harness")
    );
    assert!(!app.onboarding.as_ref().unwrap().detection_started);
    assert!(fake.requests().is_empty());
    assert_eq!(fs::read_to_string(&config_path).unwrap(), stale);
    fs::write(config_path, "{}").unwrap();
    let local_commands = detect_project_locally(&root).commands;
    let wizard = app.onboarding.as_ref().unwrap();
    assert_eq!(wizard.test_commands, local_commands);
    assert!(wizard.detection_result.environment_setup.is_some());
    app.start_onboarding_detection_if_needed_with_adapters(&app_tx, adapters);

    let pending_text = render_to_text(&mut app, 120, 30);
    assert!(pending_text.contains("[S Stop]"), "{pending_text}");
    assert!(pending_text.contains("[Detecting]"), "{pending_text}");
    wait_for_fake_calls(&fake, 1).await;
    app.handle_tui_message(receive_tui_message(&mut app_rx).await);
    let original_request_id = app.onboarding.as_ref().unwrap().detection_request_id;

    app.handle_onboarding_key(
        KeyEvent::new(KeyCode::Char('S'), KeyModifiers::NONE),
        &app_tx,
    )
    .unwrap();

    {
        let onboarding = app.onboarding.as_ref().unwrap();
        assert!(!onboarding.detection_pending);
        assert!(onboarding.detection_cancellation_token.is_none());
        assert_ne!(onboarding.detection_request_id, original_request_id);
        assert_eq!(onboarding.test_commands, local_commands);
        assert_eq!(
            onboarding.detection_warning.as_deref(),
            Some("Defaults detection stopped; using local commands.")
        );
    }

    let late_message = receive_tui_message(&mut app_rx).await;
    app.handle_tui_message(late_message);

    let onboarding = app.onboarding.as_ref().unwrap();
    assert_eq!(onboarding.test_commands, local_commands);
    assert_eq!(
        onboarding.detection_warning.as_deref(),
        Some("Defaults detection stopped; using local commands.")
    );
}

#[tokio::test]
async fn onboarding_stop_before_local_detection_preserves_fallback_and_setup_scroll() {
    let (_temp, root) = temp_root();
    fs::write(root.join("Cargo.toml"), "[package]").unwrap();
    let mut app = TuiApp::new(root.clone()).unwrap();
    let (tx, mut rx) = mpsc::unbounded_channel();
    app.handle_tui_message(TuiMessage::DoctorFinished(onboarding_harness_report(
        true, false,
    )));
    let w = app.onboarding.as_mut().unwrap();
    assert!(w.test_commands.is_empty());
    w.set_step(OnboardingStep::Tests);
    app.start_onboarding_detection_if_needed_with_adapters(&tx, HarnessAdapterMap::new());
    for key in [KeyCode::Char('3'), KeyCode::Char('s')] {
        app.handle_onboarding_key(KeyEvent::new(key, KeyModifiers::NONE), &tx)
            .unwrap();
    }
    render_to_buffer(&mut app, 72, 15);
    app.handle_onboarding_key(KeyEvent::new(KeyCode::End, KeyModifiers::NONE), &tx)
        .unwrap();
    let scroll = onboarding_body_scroll(&app);
    assert!(scroll > 0);
    app.handle_tui_message(receive_tui_message(&mut rx).await);
    let w = app.onboarding.as_ref().unwrap();
    assert_eq!(w.step, OnboardingStep::Models);
    assert_eq!(w.body_scroll, scroll);
    assert!(!w.detection_pending);
    assert_eq!(w.test_commands, detect_project_locally(&root).commands);
}

#[tokio::test]
async fn onboarding_stop_during_test_run_cancels_test_and_keeps_dialog_open() {
    let (_temp, root) = temp_root();
    let mut app = TuiApp::new(root.clone()).unwrap();
    app.icon_mode = IconMode::Ascii;
    let (app_tx, mut app_rx) = mpsc::unbounded_channel();
    let check = long_running_onboarding_test_command(&root, "onboarding-long-check");
    app.handle_tui_message(TuiMessage::DoctorFinished(onboarding_doctor_report(
        HarnessKind::Codex,
        true,
    )));
    app.onboarding.as_mut().unwrap().test_commands = vec![check.clone()];

    app.apply_onboarding_with_adapters(&app_tx, HarnessAdapterMap::new());
    let progress = receive_tui_message(&mut app_rx).await;
    app.handle_tui_message(progress);
    let original_request_id = app.onboarding.as_ref().unwrap().test_run_request_id;

    app.handle_onboarding_key(
        KeyEvent::new(KeyCode::Char('S'), KeyModifiers::NONE),
        &app_tx,
    )
    .unwrap();

    {
        let onboarding = app.onboarding.as_ref().unwrap();
        assert_eq!(onboarding.step, OnboardingStep::Tests);
        assert!(!onboarding.test_run_pending);
        assert!(onboarding.test_run_cancellation_token.is_none());
        assert_ne!(onboarding.test_run_request_id, original_request_id);
        assert_eq!(
            onboarding.test_run_error.as_deref(),
            Some("test run stopped")
        );
        assert!(onboarding.test_run_command_statuses.is_empty());
        assert_eq!(onboarding.test_commands, vec![check.clone()]);
    }

    let buffer = render_to_buffer(&mut app, 140, 30);
    let text = buffer_to_text(&buffer);
    assert!(text.contains("test run stopped"), "{text}");
    let command_row = row_containing(&buffer, "onboarding-long-check")
        .map(|row| buffer_row_text(&buffer, row, 0, buffer.area.width))
        .expect("long test command row");
    assert!(!command_row.contains("! "), "{command_row}");
    assert!(fs::read_to_string(crate::harness_config::config_path(&root)).is_err());
    assert!(fs::read_to_string(tui_config_path(&root)).is_err());

    receive_and_handle_onboarding_test_run_finished(&mut app, &mut app_rx).await;

    let onboarding = app.onboarding.as_ref().unwrap();
    assert!(!onboarding.test_run_pending);
    assert_eq!(
        onboarding.test_run_error.as_deref(),
        Some("test run stopped")
    );
    assert!(onboarding.test_run_command_statuses.is_empty());
    assert_eq!(onboarding.test_commands, vec![check]);
    assert!(fs::read_to_string(crate::harness_config::config_path(&root)).is_err());
    assert!(fs::read_to_string(tui_config_path(&root)).is_err());
}

#[test]
fn onboarding_tests_render_pending_test_run_state() {
    let (_temp, root) = temp_root();
    let mut app = TuiApp::new(root).unwrap();
    app.icon_mode = IconMode::Ascii;
    let (app_tx, _) = mpsc::unbounded_channel();
    {
        let onboarding = app.onboarding.as_mut().unwrap();
        onboarding.step = OnboardingStep::Tests;
        onboarding.primary_harness = Some(HarnessKind::Codex);
        onboarding.test_run_pending = true;
        onboarding.test_run_request_id = 9;
        onboarding.test_run_phase = Some(OnboardingTestRunPhase::InitialTests);
        onboarding.selected_command = 1;
        onboarding.test_commands = vec![
            vec!["cargo".to_owned(), "fmt".to_owned(), "--check".to_owned()],
            vec!["cargo".to_owned(), "test".to_owned()],
        ];
    }
    app.handle_tui_message(TuiMessage::Onboarding(
        TuiOnboardingMessage::TestRunProgress {
            request_id: 9,
            progress: OnboardingTestRunProgress::CommandStarted {
                phase: OnboardingTestRunPhase::InitialTests,
                index: 0,
                command: vec!["cargo".to_owned(), "fmt".to_owned(), "--check".to_owned()],
            },
        },
    ));

    let buffer = render_to_buffer(&mut app, 120, 30);
    let text = buffer_to_text(&buffer);
    let fmt_row_index = row_containing(&buffer, "cargo fmt --check").expect("fmt command row");
    let command_row = buffer_row_text(&buffer, fmt_row_index, 0, buffer.area.width);
    let test_row_index = row_containing(&buffer, "cargo test").expect("test command row");
    let test_row = buffer_row_text(&buffer, test_row_index, 0, buffer.area.width);
    assert!(!text.contains("[Verifying tests]"), "{text}");
    assert!(!text.contains("Verify"), "{text}");
    assert!(!text.contains("[Esc Dismiss]"), "{text}");
    assert!(!text.contains("[S Skip]"), "{text}");
    assert!(!command_row.contains(">"), "{command_row}");
    assert!(!test_row.contains(">"), "{test_row}");
    assert!(
        (0..buffer.area.width).all(|x| buffer[(x, fmt_row_index)].bg != app.palette.selection_bg),
        "{command_row}"
    );
    assert!(
        (0..buffer.area.width).all(|x| buffer[(x, test_row_index)].bg != app.palette.selection_bg),
        "{test_row}"
    );
    assert!(
        row_contains_running_status_icon(&command_row, app.icon_mode),
        "{command_row}"
    );
    assert!(
        !row_contains_running_status_icon(&test_row, app.icon_mode),
        "{test_row}"
    );
    assert!(
        text.contains("running test commands before saving onboarding"),
        "{text}"
    );
    assert!(text.contains("[S Stop]"), "{text}");
    assert!(
        !app.layout
            .onboarding_actions
            .iter()
            .any(|(_, action)| matches!(action, OnboardingAction::Key(KeyCode::Enter))),
        "{text}"
    );

    app.handle_onboarding_key(
        KeyEvent::new(KeyCode::Char('e'), KeyModifiers::NONE),
        &app_tx,
    )
    .unwrap();
    app.handle_onboarding_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), &app_tx)
        .unwrap();
    let onboarding = app.onboarding.as_ref().unwrap();
    assert!(onboarding.test_run_pending);
    assert!(onboarding.editing_command.is_none());
    assert!(app.error_message.is_none());
}

#[test]
fn onboarding_tests_render_live_command_progress() {
    let (_temp, root) = temp_root();
    let mut app = TuiApp::new(root).unwrap();
    app.icon_mode = IconMode::Ascii;
    let request_id = 17;
    let fmt = vec!["cargo".to_owned(), "fmt".to_owned()];
    let test = vec!["cargo".to_owned(), "test".to_owned()];
    {
        let onboarding = app.onboarding.as_mut().unwrap();
        onboarding.step = OnboardingStep::Tests;
        onboarding.test_run_pending = true;
        onboarding.test_run_request_id = request_id;
        onboarding.test_run_phase = Some(OnboardingTestRunPhase::InitialTests);
        onboarding.test_commands = vec![fmt.clone(), test.clone()];
    }

    let initial = render_to_buffer(&mut app, 120, 30);
    let initial_fmt = row_containing(&initial, "cargo fmt")
        .map(|row| buffer_row_text(&initial, row, 0, initial.area.width))
        .expect("fmt command row");
    let initial_test = row_containing(&initial, "cargo test")
        .map(|row| buffer_row_text(&initial, row, 0, initial.area.width))
        .expect("test command row");
    let fmt_column = initial_fmt.find("cargo fmt").unwrap();
    let test_column = initial_test.find("cargo test").unwrap();
    assert!(!row_contains_running_status_icon(
        &initial_fmt,
        app.icon_mode
    ));
    assert!(!row_contains_running_status_icon(
        &initial_test,
        app.icon_mode
    ));

    app.handle_tui_message(TuiMessage::Onboarding(
        TuiOnboardingMessage::TestRunProgress {
            request_id,
            progress: OnboardingTestRunProgress::CommandStarted {
                phase: OnboardingTestRunPhase::InitialTests,
                index: 0,
                command: fmt.clone(),
            },
        },
    ));
    let running_first = render_to_buffer(&mut app, 120, 30);
    let running_fmt = row_containing(&running_first, "cargo fmt")
        .map(|row| buffer_row_text(&running_first, row, 0, running_first.area.width))
        .expect("fmt command row");
    let running_test = row_containing(&running_first, "cargo test")
        .map(|row| buffer_row_text(&running_first, row, 0, running_first.area.width))
        .expect("test command row");
    assert_eq!(running_fmt.find("cargo fmt").unwrap(), fmt_column);
    assert_eq!(running_test.find("cargo test").unwrap(), test_column);
    assert!(row_contains_running_status_icon(
        &running_fmt,
        app.icon_mode
    ));
    assert!(!row_contains_running_status_icon(
        &running_test,
        app.icon_mode
    ));

    app.handle_tui_message(TuiMessage::Onboarding(
        TuiOnboardingMessage::TestRunProgress {
            request_id,
            progress: OnboardingTestRunProgress::CommandFinished {
                phase: OnboardingTestRunPhase::InitialTests,
                index: 0,
                result: test_command_progress_result(fmt.clone(), true),
            },
        },
    ));
    app.handle_tui_message(TuiMessage::Onboarding(
        TuiOnboardingMessage::TestRunProgress {
            request_id,
            progress: OnboardingTestRunProgress::CommandStarted {
                phase: OnboardingTestRunPhase::InitialTests,
                index: 1,
                command: test.clone(),
            },
        },
    ));
    let running_second = render_to_buffer(&mut app, 120, 30);
    let finished_fmt = row_containing(&running_second, "cargo fmt")
        .map(|row| buffer_row_text(&running_second, row, 0, running_second.area.width))
        .expect("fmt command row");
    let running_test = row_containing(&running_second, "cargo test")
        .map(|row| buffer_row_text(&running_second, row, 0, running_second.area.width))
        .expect("test command row");
    assert!(finished_fmt.contains("+ cargo fmt"), "{finished_fmt}");
    assert!(!row_contains_running_status_icon(
        &finished_fmt,
        app.icon_mode
    ));
    assert!(row_contains_running_status_icon(
        &running_test,
        app.icon_mode
    ));

    app.handle_tui_message(TuiMessage::Onboarding(
        TuiOnboardingMessage::TestRunProgress {
            request_id,
            progress: OnboardingTestRunProgress::CommandFinished {
                phase: OnboardingTestRunPhase::InitialTests,
                index: 1,
                result: test_command_progress_result(test, false),
            },
        },
    ));
    let failed = render_to_buffer(&mut app, 120, 30);
    let failed_test = row_containing(&failed, "cargo test")
        .map(|row| buffer_row_text(&failed, row, 0, failed.area.width))
        .expect("test command row");
    assert!(failed_test.contains("! cargo test"), "{failed_test}");
}

#[test]
fn onboarding_tests_repair_keeps_original_results_until_revised_rerun() {
    let (_temp, root) = temp_root();
    let mut app = TuiApp::new(root).unwrap();
    app.icon_mode = IconMode::Ascii;
    let request_id = 19;
    let fmt = vec!["cargo".to_owned(), "fmt".to_owned(), "--check".to_owned()];
    let test = vec!["cargo".to_owned(), "test".to_owned()];
    let revised = vec![
        "cargo".to_owned(),
        "test".to_owned(),
        "--no-default-features".to_owned(),
    ];
    {
        let onboarding = app.onboarding.as_mut().unwrap();
        onboarding.step = OnboardingStep::Tests;
        onboarding.primary_harness = Some(HarnessKind::Codex);
        onboarding.test_run_pending = true;
        onboarding.test_run_request_id = request_id;
        onboarding.test_run_phase = Some(OnboardingTestRunPhase::InitialTests);
        onboarding.test_commands = vec![fmt.clone(), test.clone()];
    }
    app.handle_tui_message(TuiMessage::Onboarding(
        TuiOnboardingMessage::TestRunProgress {
            request_id,
            progress: OnboardingTestRunProgress::RepairStarted {
                result: Some(RunTestsResult {
                    passed: false,
                    summary: "1 test command failed".to_owned(),
                    commands: vec![
                        test_command_progress_result(fmt.clone(), true),
                        test_command_progress_result(test.clone(), false),
                    ],
                }),
                error: None,
            },
        },
    ));

    let repairing = render_to_buffer(&mut app, 140, 30);
    let repairing_text = buffer_to_text(&repairing);
    let fmt_row = row_containing(&repairing, "cargo fmt --check")
        .map(|row| buffer_row_text(&repairing, row, 0, repairing.area.width))
        .expect("fmt command row");
    let test_row = row_containing(&repairing, "cargo test")
        .map(|row| buffer_row_text(&repairing, row, 0, repairing.area.width))
        .expect("test command row");
    assert!(fmt_row.contains("+ cargo fmt --check"), "{fmt_row}");
    assert!(test_row.contains("! cargo test"), "{test_row}");
    assert!(
        !repairing_text.contains("[Repairing tests]"),
        "{repairing_text}"
    );
    assert!(!repairing_text.contains("Verify"), "{repairing_text}");
    assert!(
        repairing_text.contains("asking Codex to revise tests and retrying once"),
        "{repairing_text}"
    );

    app.handle_tui_message(TuiMessage::Onboarding(
        TuiOnboardingMessage::TestRunProgress {
            request_id,
            progress: OnboardingTestRunProgress::RevisedCommandsReady {
                phase: OnboardingTestRunPhase::HarnessRepair,
                commands: vec![revised.clone()],
            },
        },
    ));

    let revised_buffer = render_to_buffer(&mut app, 140, 30);
    let revised_text = buffer_to_text(&revised_buffer);
    let revised_row = row_containing(&revised_buffer, "cargo test --no-default-features")
        .map(|row| buffer_row_text(&revised_buffer, row, 0, revised_buffer.area.width))
        .expect("revised command row");
    assert!(
        !revised_text.contains("cargo fmt --check"),
        "{revised_text}"
    );
    assert!(!revised_row.contains("+"), "{revised_row}");
    assert!(!revised_row.contains("!"), "{revised_row}");

    app.handle_tui_message(TuiMessage::Onboarding(
        TuiOnboardingMessage::TestRunProgress {
            request_id,
            progress: OnboardingTestRunProgress::CommandStarted {
                phase: OnboardingTestRunPhase::HarnessRepair,
                index: 0,
                command: revised,
            },
        },
    ));
    let rerunning = render_to_buffer(&mut app, 140, 30);
    let rerun_row = row_containing(&rerunning, "cargo test --no-default-features")
        .map(|row| buffer_row_text(&rerunning, row, 0, rerunning.area.width))
        .expect("revised command row");
    assert!(row_contains_running_status_icon(&rerun_row, app.icon_mode));
}

#[test]
fn onboarding_tests_render_failed_command_status_icons() {
    let (_temp, root) = temp_root();
    let mut app = TuiApp::new(root).unwrap();
    app.icon_mode = IconMode::Ascii;
    {
        let onboarding = app.onboarding.as_mut().unwrap();
        onboarding.step = OnboardingStep::Tests;
        onboarding.test_commands = vec![
            vec!["cargo".to_owned(), "fmt".to_owned(), "--check".to_owned()],
            vec!["cargo".to_owned(), "test".to_owned()],
        ];
        onboarding.last_test_result = Some(RunTestsResult {
            passed: false,
            summary: "1 test command failed".to_owned(),
            commands: vec![
                TestCommandResult {
                    command: onboarding.test_commands[0].clone(),
                    status_code: Some(0),
                    success: true,
                    stdout: String::new(),
                    stderr: String::new(),
                },
                TestCommandResult {
                    command: onboarding.test_commands[1].clone(),
                    status_code: Some(1),
                    success: false,
                    stdout: String::new(),
                    stderr: "test failed".to_owned(),
                },
            ],
        });
        onboarding.test_run_error = Some("Revised tests still failed".to_owned());
    }

    let buffer = render_to_buffer(&mut app, 120, 30);
    let text = buffer_to_text(&buffer);
    let fmt_row = row_containing(&buffer, "cargo fmt --check")
        .map(|row| buffer_row_text(&buffer, row, 0, buffer.area.width))
        .expect("fmt command row");
    let test_row = row_containing(&buffer, "cargo test")
        .map(|row| buffer_row_text(&buffer, row, 0, buffer.area.width))
        .expect("test command row");

    assert!(fmt_row.contains("+ cargo fmt --check"), "{fmt_row}");
    assert!(test_row.contains("! cargo test"), "{test_row}");
    assert!(text.contains("Revised tests still failed"), "{text}");
}

#[test]
fn onboarding_tests_render_error_icons_without_command_results() {
    let (_temp, root) = temp_root();
    let mut app = TuiApp::new(root).unwrap();
    app.icon_mode = IconMode::Ascii;
    {
        let onboarding = app.onboarding.as_mut().unwrap();
        onboarding.step = OnboardingStep::Tests;
        onboarding.test_commands = vec![vec!["cargo".to_owned(), "test".to_owned()]];
        onboarding.test_run_error = Some("runner unavailable".to_owned());
    }

    let buffer = render_to_buffer(&mut app, 120, 30);
    let text = buffer_to_text(&buffer);
    let command_row = row_containing(&buffer, "cargo test")
        .map(|row| buffer_row_text(&buffer, row, 0, buffer.area.width))
        .expect("test command row");

    assert!(command_row.contains("! cargo test"), "{command_row}");
    assert!(text.contains("runner unavailable"), "{text}");
}

#[test]
fn onboarding_primary_change_resets_detection_and_ignores_stale_result() {
    let (_temp, root) = temp_root();
    let mut app = TuiApp::new(root).unwrap();
    let (app_tx, _) = mpsc::unbounded_channel();
    app.handle_tui_message(TuiMessage::DoctorFinished(DoctorReport {
        tools: Vec::new(),
        harnesses: vec![
            HarnessCapability {
                name: "codex".to_owned(),
                path: Some("codex-path".to_owned()),
                available: true,
                version: Some("codex-cli 0.142.4".to_owned()),
                auth: "ok".to_owned(),
                adapter: "test".to_owned(),
            },
            HarnessCapability {
                name: "antigravity".to_owned(),
                path: Some("agy-path".to_owned()),
                available: true,
                version: Some("agy 1.0".to_owned()),
                auth: "ok".to_owned(),
                adapter: "test".to_owned(),
            },
        ],
        recent_crashes: Vec::new(),
    }));
    {
        let onboarding = app.onboarding.as_mut().unwrap();
        onboarding.step = OnboardingStep::Harnesses;
        onboarding.setup_focus = OnboardingSetupFocus::Harnesses;
        onboarding.selected_harness = onboarding
            .harnesses
            .iter()
            .position(|choice| choice.harness == HarnessKind::Antigravity)
            .unwrap();
        onboarding.detection_pending = true;
        onboarding.detection_started = true;
        onboarding.detection_request_id = 10;
        onboarding.detection_result = ProjectDetectionResult {
            project_type_label: "Old".to_owned(),
            commands: vec![vec!["old".to_owned()]],
            source: "old source".to_owned(),
            rationale: String::new(),
            environment_setup: None,
        };
        onboarding.test_commands = onboarding.detection_result.commands.clone();
    }

    app.handle_onboarding_key(
        KeyEvent::new(KeyCode::Char('P'), KeyModifiers::NONE),
        &app_tx,
    )
    .unwrap();

    let current_request_id = {
        let onboarding = app.onboarding.as_ref().unwrap();
        assert_eq!(onboarding.primary_harness, Some(HarnessKind::Antigravity));
        assert!(!onboarding.detection_pending);
        assert!(!onboarding.detection_started);
        assert_ne!(onboarding.detection_request_id, 10);
        assert_ne!(onboarding.detection_result.project_type_label, "Old");
        onboarding.detection_request_id
    };

    app.handle_tui_message(TuiMessage::Onboarding(
        TuiOnboardingMessage::DetectionFinished {
            request_id: 10,
            result: ProjectDetectionResult {
                project_type_label: "Stale".to_owned(),
                commands: vec![vec!["stale".to_owned()]],
                source: "stale source".to_owned(),
                rationale: String::new(),
                environment_setup: None,
            },
        },
    ));

    assert_ne!(
        app.onboarding
            .as_ref()
            .unwrap()
            .detection_result
            .project_type_label,
        "Stale"
    );

    app.handle_tui_message(TuiMessage::Onboarding(
        TuiOnboardingMessage::DetectionFinished {
            request_id: current_request_id,
            result: ProjectDetectionResult {
                project_type_label: "Fresh".to_owned(),
                commands: vec![vec!["fresh".to_owned()]],
                source: "fresh source".to_owned(),
                rationale: String::new(),
                environment_setup: None,
            },
        },
    ));

    assert_eq!(
        app.onboarding
            .as_ref()
            .unwrap()
            .detection_result
            .project_type_label,
        "Fresh"
    );
}

#[tokio::test]
async fn onboarding_harness_repair_failure_keeps_dialog_open() {
    let (_temp, root) = temp_root();
    let mut app = TuiApp::new(root.clone()).unwrap();
    let (app_tx, mut app_rx) = mpsc::unbounded_channel();
    let initial = failing_onboarding_test_command(&root, "onboarding-initial-fail");
    app.handle_tui_message(TuiMessage::DoctorFinished(onboarding_doctor_report(
        HarnessKind::Codex,
        true,
    )));
    app.onboarding.as_mut().unwrap().test_commands = vec![initial.clone()];

    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "onboarding_test_command_repair".to_owned(),
        vec![FakeAction::fail("repair unavailable".to_owned())],
    )]));
    let mut adapters = HarnessAdapterMap::new();
    adapters.insert(HarnessKind::Codex, fake);

    app.apply_onboarding_with_adapters(&app_tx, adapters);
    receive_and_handle_onboarding_test_run_finished(&mut app, &mut app_rx).await;

    let onboarding = app.onboarding.as_ref().unwrap();
    assert_eq!(onboarding.step, OnboardingStep::Tests);
    assert_eq!(onboarding.test_commands, vec![initial]);
    assert!(
        onboarding
            .test_run_error
            .as_deref()
            .is_some_and(|message| message.contains("Test command repair failed"))
    );
    assert!(fs::read_to_string(crate::harness_config::config_path(&root)).is_err());
    assert!(fs::read_to_string(tui_config_path(&root)).is_err());
}

#[tokio::test]
async fn onboarding_stop_during_failed_test_repair_ignores_late_completion() {
    let (_temp, root) = temp_root();
    let mut app = TuiApp::new(root.clone()).unwrap();
    let (app_tx, mut app_rx) = mpsc::unbounded_channel();
    let initial = failing_onboarding_test_command(&root, "onboarding-initial-stop-repair");
    app.handle_tui_message(TuiMessage::DoctorFinished(onboarding_doctor_report(
        HarnessKind::Codex,
        true,
    )));
    app.onboarding.as_mut().unwrap().test_commands = vec![initial.clone()];

    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "onboarding_test_command_repair".to_owned(),
        vec![FakeAction::wait_until_cancelled()],
    )]));
    let mut adapters = HarnessAdapterMap::new();
    adapters.insert(HarnessKind::Codex, fake.clone());

    app.apply_onboarding_with_adapters(&app_tx, adapters);
    wait_for_fake_calls(&fake, 1).await;
    app.handle_tui_message(receive_tui_message(&mut app_rx).await);
    let original_request_id = app.onboarding.as_ref().unwrap().test_run_request_id;

    app.handle_onboarding_key(
        KeyEvent::new(KeyCode::Char('S'), KeyModifiers::NONE),
        &app_tx,
    )
    .unwrap();

    {
        let onboarding = app.onboarding.as_ref().unwrap();
        assert!(!onboarding.test_run_pending);
        assert!(onboarding.test_run_cancellation_token.is_none());
        assert_ne!(onboarding.test_run_request_id, original_request_id);
        assert_eq!(
            onboarding.test_run_error.as_deref(),
            Some("test run stopped")
        );
        assert!(onboarding.test_run_command_statuses.is_empty());
        assert_eq!(onboarding.test_commands, vec![initial.clone()]);
    }

    receive_and_handle_onboarding_test_run_finished(&mut app, &mut app_rx).await;

    let onboarding = app.onboarding.as_ref().unwrap();
    assert!(!onboarding.test_run_pending);
    assert_eq!(
        onboarding.test_run_error.as_deref(),
        Some("test run stopped")
    );
    assert!(onboarding.test_run_command_statuses.is_empty());
    assert_eq!(onboarding.test_commands, vec![initial]);
    assert_eq!(fake.calls(), ["onboarding_test_command_repair"]);
    assert!(fs::read_to_string(crate::harness_config::config_path(&root)).is_err());
    assert!(fs::read_to_string(tui_config_path(&root)).is_err());
}

#[test]
fn onboarding_stale_test_run_messages_are_ignored() {
    let (_temp, root) = temp_root();
    let mut app = TuiApp::new(root.clone()).unwrap();
    app.handle_tui_message(TuiMessage::DoctorFinished(onboarding_doctor_report(
        HarnessKind::Codex,
        true,
    )));
    {
        let onboarding = app.onboarding.as_mut().unwrap();
        onboarding.test_run_pending = true;
        onboarding.test_run_request_id = 7;
        onboarding.test_run_phase = Some(OnboardingTestRunPhase::InitialTests);
        onboarding.test_commands = vec![vec!["old".to_owned()]];
    }

    app.handle_tui_message(TuiMessage::Onboarding(
        TuiOnboardingMessage::TestRunFinished {
            request_id: 6,
            outcome: OnboardingTestRunOutcome {
                phase: OnboardingTestRunPhase::InitialTests,
                commands: vec![vec!["new".to_owned()]],
                result: Some(RunTestsResult {
                    passed: true,
                    summary: "passed".to_owned(),
                    commands: Vec::new(),
                }),
                initial_result: None,
                error: None,
            },
        },
    ));

    let onboarding = app.onboarding.as_ref().unwrap();
    assert!(onboarding.test_run_pending);
    assert_eq!(onboarding.test_commands, vec![vec!["old".to_owned()]]);
    assert!(fs::read_to_string(crate::harness_config::config_path(&root)).is_err());
}

#[test]
fn onboarding_apply_requires_enabled_available_harness() {
    let (_temp, root) = temp_root();
    let mut app = TuiApp::new(root).unwrap();
    let (app_tx, _) = mpsc::unbounded_channel();

    app.apply_onboarding(&app_tx);

    assert!(app.onboarding.is_some());
    assert!(
        app.error_message
            .as_deref()
            .is_some_and(|message| message.contains("enable at least one"))
    );
}

#[test]
fn onboarding_test_command_editing_updates_command_list() {
    let (_temp, root) = temp_root();
    let mut app = TuiApp::new(root).unwrap();
    let (app_tx, _) = mpsc::unbounded_channel();
    {
        let onboarding = app.onboarding.as_mut().unwrap();
        onboarding.step = OnboardingStep::Tests;
        onboarding.test_commands = vec![vec!["git".to_owned(), "status".to_owned()]];
    }
    let text = render_to_text(&mut app, 120, 30);
    assert!(!text.contains("[Esc Dismiss]"), "{text}");

    app.handle_onboarding_key(
        KeyEvent::new(KeyCode::Char('e'), KeyModifiers::NONE),
        &app_tx,
    )
    .unwrap();
    for _ in 0.."git status".len() {
        app.handle_onboarding_key(
            KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE),
            &app_tx,
        )
        .unwrap();
    }
    for ch in "cargo test".chars() {
        app.handle_onboarding_key(
            KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
            &app_tx,
        )
        .unwrap();
    }
    app.handle_onboarding_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), &app_tx)
        .unwrap();

    assert_eq!(
        app.onboarding.as_ref().unwrap().test_commands,
        vec![vec!["cargo".to_owned(), "test".to_owned()]]
    );
}

#[tokio::test]
async fn onboarding_tests_only_shows_enter_footer_and_applies() {
    let (_temp, root) = temp_root();
    let mut app = TuiApp::new(root.clone()).unwrap();
    let (app_tx, mut app_rx) = mpsc::unbounded_channel();
    let check = passing_onboarding_test_command(&root, "onboarding-enter-tests-only");
    app.handle_tui_message(TuiMessage::DoctorFinished(onboarding_doctor_report(
        HarnessKind::Codex,
        true,
    )));
    {
        let onboarding = app.onboarding.as_mut().unwrap();
        onboarding.project_setup_only = true;
        onboarding.step = OnboardingStep::Tests;
        onboarding.detection_started = true;
        onboarding.test_commands = vec![check.clone()];
    }

    let text = render_to_text(&mut app, 100, 30);
    assert!(text.contains("1 Git & GitHub"), "{text}");
    assert!(text.contains("2 Project Tests"), "{text}");
    assert!(!text.contains("1 Harnesses"), "{text}");
    assert!(
        !text.contains("Primary Codex") && !text.contains("17 roles"),
        "{text}"
    );
    assert!(text.contains("[Backspace Back]"), "{text}");
    assert!(text.contains("[Enter Run tests & save]"), "{text}");

    let compact = render_to_text(&mut app, 40, 30);
    assert!(compact.contains("[Save]"), "{compact}");
    assert!(!compact.contains("[Enter Run tests & save]"), "{compact}");
    let save = app
        .layout
        .onboarding_actions
        .iter()
        .find(|(_, action)| *action == OnboardingAction::Key(KeyCode::Enter))
        .expect("compact save action")
        .0;
    app.click_onboarding(save.x, save.y, &app_tx).unwrap();
    assert!(app.onboarding.as_ref().unwrap().test_run_pending);
    receive_and_handle_onboarding_test_run_finished(&mut app, &mut app_rx).await;
    assert!(app.onboarding.is_none(), "{:?}", app.error_message);
    let config = crate::harness_config::load_validated_forgra_config(&root).unwrap();
    assert_eq!(config.queue.tests, vec![check]);
}

#[test]
fn onboarding_edit_mode_esc_cancels_without_dismissing() {
    let (_temp, root) = temp_root();
    let mut app = TuiApp::new(root.clone()).unwrap();
    let (app_tx, _) = mpsc::unbounded_channel();
    {
        let onboarding = app.onboarding.as_mut().unwrap();
        onboarding.step = OnboardingStep::Tests;
        onboarding.test_commands = vec![vec!["git".to_owned(), "status".to_owned()]];
    }

    app.handle_onboarding_key(
        KeyEvent::new(KeyCode::Char('e'), KeyModifiers::NONE),
        &app_tx,
    )
    .unwrap();
    app.handle_onboarding_key(
        KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE),
        &app_tx,
    )
    .unwrap();
    app.handle_onboarding_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), &app_tx)
        .unwrap();

    let onboarding = app.onboarding.as_ref().unwrap();
    assert_eq!(onboarding.step, OnboardingStep::Tests);
    assert!(onboarding.editing_command.is_none());
    assert_eq!(
        onboarding.test_commands,
        vec![vec!["git".to_owned(), "status".to_owned()]]
    );
    assert!(fs::read_to_string(tui_config_path(&root)).is_err());
}

#[test]
fn onboarding_long_content_expands_to_terminal_margin_without_old_cap() {
    let (_temp, root) = temp_root();
    let mut app = TuiApp::new(root).unwrap();
    {
        let onboarding = app.onboarding.as_mut().unwrap();
        onboarding.step = OnboardingStep::Tests;
        onboarding.test_commands =
            vec![vec!["cargo".to_owned(), "test".to_owned(), "x".repeat(180)]];
    }

    render_to_buffer(&mut app, 140, 30);

    let popup_width = onboarding_popup_width(&app);
    assert_eq!(popup_width, 136);
    assert!(popup_width > 96);
}

#[test]
fn onboarding_long_rationale_wraps_reason_value_without_capping_commands() {
    let (_temp, root) = temp_root();
    let mut app = TuiApp::new(root).unwrap();
    {
        let onboarding = app.onboarding.as_mut().unwrap();
        onboarding.step = OnboardingStep::Tests;
        onboarding.detection_result = ProjectDetectionResult {
            project_type_label: "Rust".to_owned(),
            commands: Vec::new(),
            source: "harness".to_owned(),
            rationale: "r".repeat(180),
            environment_setup: None,
        };
        onboarding.test_commands = vec![vec!["cargo".to_owned(), "test".to_owned()]];
    }

    let buffer = render_to_buffer(&mut app, 200, 30);
    let hit = onboarding_body_hit(&app);
    let prefix = "Reason    ";
    let indent = " ".repeat(prefix.width());
    let reason_row = row_containing(&buffer, "Reason").expect("reason row");
    let first = buffer_row_text(&buffer, reason_row, hit.body_area.x, hit.body_area.width)
        .trim_end()
        .to_owned();
    let continuation = buffer_row_text(
        &buffer,
        reason_row.saturating_add(1),
        hit.body_area.x,
        hit.body_area.width,
    )
    .trim_end()
    .to_owned();

    assert_eq!(onboarding_popup_width(&app), 100);
    assert!(first.starts_with(prefix), "{first}");
    assert_eq!(first[prefix.len()..].width(), 84);
    assert!(continuation.starts_with(&indent), "{continuation}");
    assert!(!continuation.contains("Reason"), "{continuation}");
    assert_eq!(continuation[indent.len()..].width(), 84);
    assert!(buffer_to_text(&buffer).contains("cargo test"));
}

#[test]
fn onboarding_overflowing_tests_show_range_and_keep_chrome_visible() {
    let (_temp, root) = temp_root();
    let mut app = TuiApp::new(root).unwrap();
    {
        let onboarding = app.onboarding.as_mut().unwrap();
        onboarding.step = OnboardingStep::Tests;
        onboarding.test_commands = numbered_test_commands(14);
    }

    let buffer = render_to_buffer(&mut app, 100, 16);
    let text = buffer_to_text(&buffer);
    let hit = onboarding_body_hit(&app);

    assert!(hit.max_scroll > 0);
    assert!(text.contains("6 Project Tests"), "{text}");
    assert!(
        text.contains(&format!(
            "1-{}/{}",
            hit.viewport_height,
            hit.max_scroll + usize::from(hit.viewport_height)
        )),
        "{text}"
    );
    assert_eq!(
        row_containing(&buffer, "Project   Unknown"),
        Some(hit.body_area.y)
    );
    assert!(row_containing(&buffer, "[Backspace Back]").unwrap() >= hit.body_area.bottom());
    assert!(row_containing(&buffer, "6 Project Tests").unwrap() < hit.body_area.y);
}

#[test]
fn onboarding_tiny_height_preserves_body_row_before_separator_rows() {
    let (_temp, root) = temp_root();
    let mut app = TuiApp::new(root).unwrap();
    render_to_buffer(&mut app, 40, 5);
    assert_eq!(onboarding_body_hit(&app).body_area.height, 1);
}

#[test]
fn onboarding_page_home_end_keys_update_body_scroll() {
    let (_temp, root) = temp_root();
    let mut app = TuiApp::new(root).unwrap();
    let (app_tx, _) = mpsc::unbounded_channel();
    {
        let onboarding = app.onboarding.as_mut().unwrap();
        onboarding.step = OnboardingStep::Tests;
        onboarding.test_commands = numbered_test_commands(20);
    }
    render_to_buffer(&mut app, 80, 12);
    let hit = onboarding_body_hit(&app);

    app.handle_onboarding_key(
        KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE),
        &app_tx,
    )
    .unwrap();
    assert_eq!(
        onboarding_body_scroll(&app),
        usize::from(hit.viewport_height)
    );
    render_to_buffer(&mut app, 80, 12);
    assert_eq!(
        onboarding_body_scroll(&app),
        usize::from(hit.viewport_height)
    );

    app.handle_onboarding_key(KeyEvent::new(KeyCode::PageUp, KeyModifiers::NONE), &app_tx)
        .unwrap();
    assert_eq!(onboarding_body_scroll(&app), 0);

    app.handle_onboarding_key(KeyEvent::new(KeyCode::End, KeyModifiers::NONE), &app_tx)
        .unwrap();
    assert_eq!(onboarding_body_scroll(&app), hit.max_scroll);

    app.handle_onboarding_key(KeyEvent::new(KeyCode::Home, KeyModifiers::NONE), &app_tx)
        .unwrap();
    assert_eq!(onboarding_body_scroll(&app), 0);
}

#[test]
fn onboarding_summary_and_tab_locks_without_io() {
    let (_temp, root) = temp_root();
    let mut app = TuiApp::new(root).unwrap();
    let (tx, _rx) = mpsc::unbounded_channel();
    let mut report = onboarding_harness_report(true, false);
    report
        .harnesses
        .extend(onboarding_doctor_report(HarnessKind::OpenCode, true).harnesses);
    app.handle_tui_message(TuiMessage::DoctorFinished(report));
    let w = app.onboarding.as_mut().unwrap();
    w.primary_harness = Some(HarnessKind::Codex);
    w.model_preset = crate::harness_config::ModelPreset::Balance;
    w.detection_started = true;
    let _guard = super::super::guarded_fs::forbid_io();
    let key = |app: &mut TuiApp, code| {
        app.handle_onboarding_key(KeyEvent::new(code, KeyModifiers::NONE), &tx)
            .unwrap()
    };
    key(&mut app, KeyCode::Char('6'));
    let text = render_to_text(&mut app, 100, 30);
    assert!(
        text.contains("Primary Codex  |  Full Access  |  Balance"),
        "{text}"
    );
    for label in ["17 roles", "OpenCode repository trust", "without approval"] {
        assert!(!text.contains(label), "{text}");
    }
    key(&mut app, KeyCode::Char('a'));
    for c in '1'..='5' {
        key(&mut app, KeyCode::Char(c));
    }
    assert_eq!(
        app.onboarding.as_ref().unwrap().editing_command.as_deref(),
        Some("12345")
    );
    for editing in [true, false] {
        if !editing {
            key(&mut app, KeyCode::Esc);
            app.onboarding.as_mut().unwrap().test_run_pending = true;
            key(&mut app, KeyCode::Char('1'));
        }
        render_to_buffer(&mut app, 100, 30);
        assert_eq!(app.onboarding.as_ref().unwrap().step, OnboardingStep::Tests);
        assert!(
            !app.layout
                .onboarding_actions
                .iter()
                .any(|(_, a)| matches!(a, OnboardingAction::SelectTab(_)))
        );
    }
}

#[test]
fn onboarding_wrapped_click_draft_and_error_without_io() {
    use KeyCode::*;
    use OnboardingAction::*;
    let (_temp, root) = temp_root();
    let mut app = TuiApp::new(root).unwrap();
    app.icon_mode = IconMode::Ascii;
    let w = app.onboarding.as_mut().unwrap();
    w.step = OnboardingStep::Tests;
    w.detection_started = true;
    w.test_commands = vec![vec!["first".into()], vec!["second".into(), "a".repeat(250)]];
    let _guard = super::super::guarded_fs::forbid_io();
    render_to_buffer(&mut app, 80, 24);
    let rows = app
        .layout
        .onboarding_actions
        .iter()
        .filter(|(_, a)| *a == Command(1))
        .map(|(r, _)| *r)
        .collect::<Vec<_>>();
    assert!(rows.len() > 2);
    assert_eq!(rows[0].x, rows[1].x);
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        rows[1].x - 1,
        rows[1].y,
    ));
    assert_eq!(app.onboarding.as_ref().unwrap().selected_command, 0);
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        rows[1].x,
        rows[1].y,
    ));
    assert_eq!(app.onboarding.as_ref().unwrap().selected_command, 1);
    onboarding_click(&mut app, Key(Char('e')));
    app.handle_onboarding_paste(" 'bad");
    onboarding_click(&mut app, Key(Enter));
    let text = render_to_text(&mut app, 72, 15);
    assert!(
        text.contains("invalid command syntax") && text.contains("bad|"),
        "{text}"
    );
    assert_eq!(text.matches("second").count(), 1);
    onboarding_click(&mut app, Key(Esc));
    onboarding_click(&mut app, Key(Delete));
    onboarding_click(&mut app, Key(Char('a')));
    app.handle_onboarding_paste("cargo test");
    onboarding_click(&mut app, Key(Enter));
    assert_eq!(
        app.onboarding.as_ref().unwrap().test_commands[1],
        ["cargo", "test"]
    );
}

#[test]
fn onboarding_mouse_wheel_scrolls_body_only() {
    let (_temp, root) = temp_root();
    let mut app = TuiApp::new(root).unwrap();
    {
        let onboarding = app.onboarding.as_mut().unwrap();
        onboarding.step = OnboardingStep::Tests;
        onboarding.test_commands = numbered_test_commands(20);
    }
    render_to_buffer(&mut app, 80, 12);
    let body = onboarding_body_hit(&app).body_area;

    app.handle_mouse_event(mouse(MouseEventKind::ScrollDown, body.x, body.y));
    let scrolled = onboarding_body_scroll(&app);
    assert!(scrolled > 0);
    render_to_buffer(&mut app, 80, 12);
    assert_eq!(onboarding_body_scroll(&app), scrolled);

    app.handle_mouse_event(mouse(MouseEventKind::ScrollDown, 0, 0));
    assert_eq!(onboarding_body_scroll(&app), scrolled);

    app.handle_mouse_event(mouse(
        MouseEventKind::ScrollDown,
        body.x,
        body.y.saturating_sub(1),
    ));
    assert_eq!(onboarding_body_scroll(&app), scrolled);

    app.handle_mouse_event(mouse(
        MouseEventKind::ScrollDown,
        body.x,
        body.y.saturating_add(body.height),
    ));
    assert_eq!(onboarding_body_scroll(&app), scrolled);

    app.handle_mouse_event(mouse(MouseEventKind::ScrollUp, body.x, body.y));
    assert!(onboarding_body_scroll(&app) < scrolled);
}

#[test]
fn onboarding_tests_arrows_preserve_selection_and_auto_scroll() {
    let (_temp, root) = temp_root();
    let mut app = TuiApp::new(root).unwrap();
    let (app_tx, _) = mpsc::unbounded_channel();
    {
        let onboarding = app.onboarding.as_mut().unwrap();
        onboarding.step = OnboardingStep::Tests;
        onboarding.detection_started = true;
        onboarding.detection_result = ProjectDetectionResult {
            project_type_label: "Unknown".to_owned(),
            commands: Vec::new(),
            source: "local".to_owned(),
            rationale: String::new(),
            environment_setup: None,
        };
        onboarding.test_commands = numbered_test_commands(12);
    }
    render_to_buffer(&mut app, 80, 12);

    for _ in 0..6 {
        app.handle_onboarding_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE), &app_tx)
            .unwrap();
    }
    {
        let onboarding = app.onboarding.as_ref().unwrap();
        assert_eq!(onboarding.selected_command, 6);

        let expected = format!("check {:02}", onboarding.selected_command + 1);
        assert!(render_to_text(&mut app, 80, 12).contains(&expected));
    }

    for _ in 0..5 {
        app.handle_onboarding_key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE), &app_tx)
            .unwrap();
    }
    {
        let onboarding = app.onboarding.as_ref().unwrap();
        assert_eq!(onboarding.selected_command, 1);
        let expected = format!("check {:02}", onboarding.selected_command + 1);
        assert!(render_to_text(&mut app, 80, 12).contains(&expected));
    }
}

#[test]
fn onboarding_test_run_progress_auto_scrolls_to_running_command() {
    let (_temp, root) = temp_root();
    let mut app = TuiApp::new(root).unwrap();
    let request_id = 23;
    {
        let onboarding = app.onboarding.as_mut().unwrap();
        onboarding.step = OnboardingStep::Tests;
        onboarding.detection_started = true;
        onboarding.detection_result = ProjectDetectionResult {
            project_type_label: "Unknown".to_owned(),
            commands: Vec::new(),
            source: "local".to_owned(),
            rationale: String::new(),
            environment_setup: None,
        };
        onboarding.test_run_pending = true;
        onboarding.test_run_request_id = request_id;
        onboarding.test_run_phase = Some(OnboardingTestRunPhase::InitialTests);
        onboarding.test_commands = numbered_test_commands(18);
    }
    render_to_buffer(&mut app, 80, 12);

    app.handle_tui_message(TuiMessage::Onboarding(
        TuiOnboardingMessage::TestRunProgress {
            request_id,
            progress: OnboardingTestRunProgress::CommandStarted {
                phase: OnboardingTestRunPhase::InitialTests,
                index: 14,
                command: vec!["check".to_owned(), "15".to_owned()],
            },
        },
    ));

    render_to_buffer(&mut app, 80, 12);
    assert!(onboarding_body_scroll(&app) > 0);
    assert!(render_to_text(&mut app, 80, 12).contains("check 15"));
}

#[test]
fn onboarding_test_run_failure_selects_and_reveals_first_failed_command() {
    let (_temp, root) = temp_root();
    let mut app = TuiApp::new(root).unwrap();
    let request_id = 29;
    let commands = numbered_test_commands(14);
    {
        let onboarding = app.onboarding.as_mut().unwrap();
        onboarding.step = OnboardingStep::Tests;
        onboarding.detection_started = true;
        onboarding.detection_result = ProjectDetectionResult {
            project_type_label: "Unknown".to_owned(),
            commands: Vec::new(),
            source: "local".to_owned(),
            rationale: String::new(),
            environment_setup: None,
        };
        onboarding.test_run_pending = true;
        onboarding.test_run_request_id = request_id;
        onboarding.test_run_phase = Some(OnboardingTestRunPhase::InitialTests);
        onboarding.test_commands = commands.clone();
    }
    render_to_buffer(&mut app, 80, 12);
    let result_commands = commands
        .iter()
        .enumerate()
        .map(|(index, command)| test_command_progress_result(command.clone(), index != 11))
        .collect::<Vec<_>>();

    app.handle_tui_message(TuiMessage::Onboarding(
        TuiOnboardingMessage::TestRunFinished {
            request_id,
            outcome: OnboardingTestRunOutcome {
                phase: OnboardingTestRunPhase::InitialTests,
                commands,
                result: Some(RunTestsResult {
                    passed: false,
                    summary: "1 test command failed".to_owned(),
                    commands: result_commands,
                }),
                initial_result: None,
                error: Some("check 12 failed".to_owned()),
            },
        },
    ));

    let onboarding = app.onboarding.as_ref().unwrap();

    assert!(!onboarding.test_run_pending);
    assert_eq!(onboarding.selected_command, 11);
    assert!(render_to_text(&mut app, 80, 12).contains("check 12"));
}

#[test]
fn onboarding_revised_runner_error_preserves_progress_statuses_after_failure() {
    let (_temp, root) = temp_root();
    let mut app = TuiApp::new(root).unwrap();
    app.icon_mode = IconMode::Ascii;
    let request_id = 31;
    let initial = vec!["cargo".to_owned(), "test".to_owned()];
    let revised_fmt = vec!["cargo".to_owned(), "fmt".to_owned(), "--check".to_owned()];
    let revised_test = vec!["cargo".to_owned(), "test".to_owned(), "--locked".to_owned()];
    let revised = vec![revised_fmt.clone(), revised_test.clone()];
    {
        let onboarding = app.onboarding.as_mut().unwrap();
        onboarding.step = OnboardingStep::Tests;
        onboarding.test_run_pending = true;
        onboarding.test_run_request_id = request_id;
        onboarding.test_run_phase = Some(OnboardingTestRunPhase::HarnessRepair);
        onboarding.test_commands = vec![initial.clone()];
    }

    app.handle_tui_message(TuiMessage::Onboarding(
        TuiOnboardingMessage::TestRunProgress {
            request_id,
            progress: OnboardingTestRunProgress::RepairStarted {
                result: Some(RunTestsResult {
                    passed: false,
                    summary: "1 test command failed".to_owned(),
                    commands: vec![test_command_progress_result(initial.clone(), false)],
                }),
                error: None,
            },
        },
    ));
    app.handle_tui_message(TuiMessage::Onboarding(
        TuiOnboardingMessage::TestRunProgress {
            request_id,
            progress: OnboardingTestRunProgress::RevisedCommandsReady {
                phase: OnboardingTestRunPhase::HarnessRepair,
                commands: revised.clone(),
            },
        },
    ));
    app.handle_tui_message(TuiMessage::Onboarding(
        TuiOnboardingMessage::TestRunProgress {
            request_id,
            progress: OnboardingTestRunProgress::CommandStarted {
                phase: OnboardingTestRunPhase::HarnessRepair,
                index: 1,
                command: revised_test.clone(),
            },
        },
    ));
    app.handle_tui_message(TuiMessage::Onboarding(
        TuiOnboardingMessage::TestRunProgress {
            request_id,
            progress: OnboardingTestRunProgress::CommandErrored {
                phase: OnboardingTestRunPhase::HarnessRepair,
                index: 1,
                command: revised_test.clone(),
                error: "runner unavailable".to_owned(),
            },
        },
    ));

    app.handle_tui_message(TuiMessage::Onboarding(
        TuiOnboardingMessage::TestRunFinished {
            request_id,
            outcome: OnboardingTestRunOutcome {
                phase: OnboardingTestRunPhase::HarnessRepair,
                commands: revised.clone(),
                result: None,
                initial_result: Some(RunTestsResult {
                    passed: false,
                    summary: "1 test command failed".to_owned(),
                    commands: vec![test_command_progress_result(initial, false)],
                }),
                error: Some("Revised test run failed: runner unavailable".to_owned()),
            },
        },
    ));

    let onboarding = app.onboarding.as_ref().unwrap();
    assert!(!onboarding.test_run_pending);
    assert_eq!(onboarding.test_commands, revised);
    assert_eq!(onboarding.selected_command, 1);

    let buffer = render_to_buffer(&mut app, 140, 30);
    let text = buffer_to_text(&buffer);
    let fmt_row = row_containing(&buffer, "cargo fmt --check")
        .map(|row| buffer_row_text(&buffer, row, 0, buffer.area.width))
        .expect("fmt command row");
    let test_row = row_containing(&buffer, "cargo test --locked")
        .map(|row| buffer_row_text(&buffer, row, 0, buffer.area.width))
        .expect("test command row");

    assert!(!fmt_row.contains("! cargo fmt --check"), "{fmt_row}");
    assert!(!fmt_row.contains("+ cargo fmt --check"), "{fmt_row}");
    assert!(test_row.contains("! cargo test --locked"), "{test_row}");
    assert!(
        text.contains("Revised test run failed: runner unavailable"),
        "{text}"
    );
}

#[test]
fn muse_onboarding_prefers_ready_and_preserves_manual_primary_without_io() {
    let (_temp, root) = temp_root();
    let mut app = TuiApp::new(root).unwrap();
    let muse = HarnessKind::Muse;
    let mut report = onboarding_doctor_report(muse, false);
    let render = |app: &mut TuiApp, width| {
        let _guard = super::super::guarded_fs::forbid_io();
        render_to_text(app, width, 35)
    };
    render(&mut app, 120);
    app.handle_tui_message(TuiMessage::DoctorFinished(report.clone()));
    assert_eq!(app.onboarding.as_ref().unwrap().primary_harness, None);
    report.harnesses[0].path = Some("fake-muse".into());
    app.handle_tui_message(TuiMessage::DoctorFinished(report.clone()));
    assert_eq!(app.onboarding.as_ref().unwrap().primary_harness, Some(muse));
    let text = render(&mut app, 130);
    assert!(
        text.lines()
            .any(|line| line.contains("Muse") && line.contains("Check Doctor")),
        "{text}"
    );
    let mut ready = onboarding_doctor_report(HarnessKind::Codex, true);
    ready.harnesses[0].auth = "signed in".into();
    report.harnesses.extend(ready.harnesses);
    app.handle_tui_message(TuiMessage::DoctorFinished(report.clone()));
    let wizard = app.onboarding.as_mut().unwrap();
    assert_eq!(wizard.primary_harness, Some(HarnessKind::Codex));
    wizard.setup_focus = OnboardingSetupFocus::Harnesses;
    wizard.selected_harness = wizard
        .harnesses
        .iter()
        .position(|h| h.harness == muse)
        .unwrap();
    let (tx, _rx) = mpsc::unbounded_channel();
    app.handle_onboarding_key(KeyEvent::new(KeyCode::Char('p'), KeyModifiers::NONE), &tx)
        .unwrap();
    app.handle_tui_message(TuiMessage::DoctorFinished(report));
    assert_eq!(app.onboarding.as_ref().unwrap().primary_harness, Some(muse));
    render(&mut app, 120);
}

#[test]
fn muse_ready_primary_selection_wins_unknown_loses_tie_and_keeps_manual() {
    let (_temp, root) = temp_root();
    let mut app = TuiApp::new(root).unwrap();
    let muse = HarnessKind::Muse;
    let antigravity = HarnessKind::Antigravity;
    let codex_kind = HarnessKind::Codex;

    // An installed Antigravity with Unknown readiness: executable present
    // but not confirmed available.
    let unknown_antigravity = HarnessCapability {
        name: "antigravity".to_owned(),
        path: Some("agy-path".to_owned()),
        available: false,
        version: Some("agy 1.0".to_owned()),
        auth: "managed by the harness CLI; Forgra only checks command availability".to_owned(),
        adapter: "test adapter".to_owned(),
    };
    assert_eq!(
        unknown_antigravity.readiness(),
        crate::doctor::Readiness::Unknown
    );

    let mut report = muse_detection_report(muse_detection_capability(
        Some("fake-muse"),
        Some("Muse Code 9.9.9-test"),
    ));
    report.harnesses.push(unknown_antigravity.clone());
    app.handle_tui_message(TuiMessage::DoctorFinished(report.clone()));
    // Ready Muse wins automatic primary selection over installed Unknown.
    assert_eq!(app.onboarding.as_ref().unwrap().primary_harness, Some(muse));

    // A Ready Codex earlier in the provider order wins the tie.
    let mut ready_codex = onboarding_doctor_report(codex_kind, true).harnesses;
    ready_codex[0].auth = "signed in".to_owned();
    assert_eq!(ready_codex[0].readiness(), crate::doctor::Readiness::Ready);
    report.harnesses.extend(ready_codex);
    app.handle_tui_message(TuiMessage::DoctorFinished(report.clone()));
    assert_eq!(
        app.onboarding.as_ref().unwrap().primary_harness,
        Some(codex_kind)
    );

    // An explicit manual primary choice is preserved across rechecks, even
    // when Muse is Ready.
    let antigravity_index = app
        .onboarding
        .as_ref()
        .unwrap()
        .harnesses
        .iter()
        .position(|choice| choice.harness == antigravity)
        .unwrap();
    let (tx, _rx) = mpsc::unbounded_channel();
    {
        let _guard = super::super::guarded_fs::forbid_io();
        let wizard = app.onboarding.as_mut().unwrap();
        wizard.setup_focus = OnboardingSetupFocus::Harnesses;
        wizard.selected_harness = antigravity_index;
        app.handle_onboarding_key(KeyEvent::new(KeyCode::Char('p'), KeyModifiers::NONE), &tx)
            .unwrap();
    }
    assert_eq!(
        app.onboarding.as_ref().unwrap().primary_harness,
        Some(antigravity)
    );
    app.handle_tui_message(TuiMessage::DoctorFinished(report));
    assert_eq!(
        app.onboarding.as_ref().unwrap().primary_harness,
        Some(antigravity)
    );
}

fn muse_detection_capability(path: Option<&str>, version: Option<&str>) -> HarnessCapability {
    let available = path.is_some() && version.is_some_and(|version| !version.trim().is_empty());
    HarnessCapability {
        name: "muse".to_owned(),
        path: path.map(ToOwned::to_owned),
        available,
        version: version.map(ToOwned::to_owned),
        auth: "unknown".to_owned(),
        adapter: "test adapter".to_owned(),
    }
}

fn muse_detection_report(capability: HarnessCapability) -> DoctorReport {
    DoctorReport {
        tools: Vec::new(),
        harnesses: vec![capability],
        recent_crashes: Vec::new(),
    }
}

fn muse_choice(app: &TuiApp) -> &OnboardingHarnessChoice {
    app.onboarding
        .as_ref()
        .unwrap()
        .harnesses
        .iter()
        .find(|choice| choice.harness == HarnessKind::Muse)
        .unwrap()
}

fn reenter_onboarding_harnesses_tab(app: &mut TuiApp, tx: &mpsc::UnboundedSender<TuiMessage>) {
    app.onboarding
        .as_mut()
        .unwrap()
        .set_step(OnboardingStep::Automation);
    app.handle_onboarding_key(KeyEvent::new(KeyCode::Char('1'), KeyModifiers::NONE), tx)
        .unwrap();
    assert_eq!(
        app.onboarding.as_ref().unwrap().step,
        OnboardingStep::Harnesses
    );
}

#[test]
fn muse_recheck_updates_label_and_version_without_clearing_manual_primary() {
    let muse = HarnessKind::Muse;
    let (_temp, root) = temp_root();
    let mut app = TuiApp::new(root).unwrap();
    let (tx, _rx) = mpsc::unbounded_channel();
    let mut codex = onboarding_doctor_report(HarnessKind::Codex, true).harnesses;
    codex[0].auth = "signed in".to_owned();
    let mut report = muse_detection_report(muse_detection_capability(Some("fake-muse"), None));
    report.harnesses.extend(codex);
    app.handle_tui_message(TuiMessage::DoctorFinished(report));
    assert_eq!(
        muse_choice(&app).muse_detection,
        Some(OnboardingMuseDetection::CheckDoctor)
    );

    let muse_index = app
        .onboarding
        .as_ref()
        .unwrap()
        .harnesses
        .iter()
        .position(|choice| choice.harness == muse)
        .unwrap();
    {
        let _guard = super::super::guarded_fs::forbid_io();
        let wizard = app.onboarding.as_mut().unwrap();
        wizard.setup_focus = OnboardingSetupFocus::Harnesses;
        wizard.selected_harness = muse_index;
        app.handle_onboarding_key(KeyEvent::new(KeyCode::Char('p'), KeyModifiers::NONE), &tx)
            .unwrap();
    }
    assert_eq!(app.onboarding.as_ref().unwrap().primary_harness, Some(muse));

    // Re-entering the tab starts the recheck without touching selection.
    // Typing and repainting while it runs must stay entirely in memory.
    {
        let _guard = super::super::guarded_fs::forbid_io();
        reenter_onboarding_harnesses_tab(&mut app, &tx);
        assert!(app.muse_recheck_pending);
        assert_eq!(app.onboarding.as_ref().unwrap().primary_harness, Some(muse));
        assert!(muse_choice(&app).enabled);
        let text = render_to_text(&mut app, 130, 35);
        assert!(
            text.lines()
                .any(|line| line.contains("Muse") && line.contains("Detecting")),
            "{text}"
        );
        app.handle_onboarding_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE), &tx)
            .unwrap();
        app.handle_onboarding_key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE), &tx)
            .unwrap();
        assert_eq!(
            app.onboarding.as_ref().unwrap().selected_harness,
            muse_index
        );
        let text = render_to_text(&mut app, 130, 35);
        assert!(
            text.lines()
                .any(|line| line.contains("Muse") && line.contains("Detecting")),
            "{text}"
        );
    }

    // An unrelated in-flight Antigravity quota refresh must not suppress it.
    app.agy_limits.pending = true;
    let id = app.muse_recheck_id;
    app.handle_tui_message(TuiMessage::MuseRecheckFinished {
        id,
        capability: muse_detection_capability(Some("fake-muse"), Some("Muse Code 9.9.9-test")),
    });
    app.agy_limits.pending = false;
    assert!(!app.muse_recheck_pending);
    assert_eq!(
        muse_choice(&app).muse_detection,
        Some(OnboardingMuseDetection::Detected)
    );
    assert_eq!(app.onboarding.as_ref().unwrap().primary_harness, Some(muse));
    assert!(muse_choice(&app).enabled);
    let text = {
        let _guard = super::super::guarded_fs::forbid_io();
        render_to_text(&mut app, 130, 35)
    };
    assert!(
        text.lines()
            .any(|line| line.contains("Muse") && line.contains("Ready") && line.contains("9.9.9")),
        "{text}"
    );
    assert!(
        !text
            .lines()
            .any(|line| line.contains("Muse") && line.contains("Detected")),
        "{text}"
    );
    // The background recheck preserved the current selection.
    assert_eq!(
        app.onboarding.as_ref().unwrap().selected_harness,
        muse_index
    );
    assert!(
        text.lines()
            .any(|line| line.contains("Codex") && line.contains("Ready")),
        "{text}"
    );
    let report = app.doctor_report.as_ref().unwrap();
    let codex = report.harnesses.iter().find(|h| h.name == "codex").unwrap();
    assert_eq!(codex.auth, "signed in");
    assert_eq!(codex.version.as_deref(), Some("codex 1.0"));
}

#[test]
fn muse_recheck_triggers_only_for_missing_or_check_doctor_without_duplicates() {
    let (_temp, root) = temp_root();
    let mut app = TuiApp::new(root).unwrap();
    let (tx, _rx) = mpsc::unbounded_channel();

    // No Doctor report yet: still detecting, so no recheck starts.
    reenter_onboarding_harnesses_tab(&mut app, &tx);
    assert!(!app.muse_recheck_pending);
    assert!(!app.muse_recheck_queued);

    app.handle_tui_message(TuiMessage::DoctorFinished(muse_detection_report(
        muse_detection_capability(None, None),
    )));
    assert_eq!(
        muse_choice(&app).muse_detection,
        Some(OnboardingMuseDetection::Missing)
    );
    reenter_onboarding_harnesses_tab(&mut app, &tx);
    assert!(app.muse_recheck_pending);
    let first_id = app.muse_recheck_id;
    assert!(first_id > 0);

    // Re-entry while in flight reuses the same check.
    reenter_onboarding_harnesses_tab(&mut app, &tx);
    assert!(app.muse_recheck_pending);
    assert_eq!(app.muse_recheck_id, first_id);

    // A failed recheck does not retry on its own...
    app.handle_tui_message(TuiMessage::MuseRecheckFinished {
        id: first_id,
        capability: muse_detection_capability(None, None),
    });
    assert!(!app.muse_recheck_pending);
    assert!(!app.muse_recheck_queued);
    assert_eq!(
        muse_choice(&app).muse_detection,
        Some(OnboardingMuseDetection::Missing)
    );

    // ...but another explicit entry into the tab does.
    reenter_onboarding_harnesses_tab(&mut app, &tx);
    assert!(app.muse_recheck_pending);
    assert!(app.muse_recheck_id > first_id);
}

#[test]
fn muse_recheck_never_starts_when_detected() {
    let (_temp, root) = temp_root();
    let mut app = TuiApp::new(root).unwrap();
    let (tx, _rx) = mpsc::unbounded_channel();
    app.handle_tui_message(TuiMessage::DoctorFinished(muse_detection_report(
        muse_detection_capability(Some("fake-muse"), Some("Muse Code 9.9.9-test")),
    )));
    reenter_onboarding_harnesses_tab(&mut app, &tx);
    assert!(!app.muse_recheck_pending);
    assert!(!app.muse_recheck_queued);
    assert_eq!(app.muse_recheck_id, 0);
}

#[test]
fn muse_recheck_waits_for_doctor_and_stale_result_cannot_overwrite_success() {
    let (_temp, root) = temp_root();
    let mut app = TuiApp::new(root).unwrap();
    let (tx, _rx) = mpsc::unbounded_channel();
    app.handle_tui_message(TuiMessage::DoctorFinished(muse_detection_report(
        muse_detection_capability(Some("fake-muse"), None),
    )));

    app.start_full_doctor(&tx);
    assert!(app.doctor_pending);
    reenter_onboarding_harnesses_tab(&mut app, &tx);
    assert!(!app.muse_recheck_pending);
    assert!(app.muse_recheck_queued);

    // The full Doctor finishing starts the queued recheck.
    app.handle_tui_message_with_sender(
        TuiMessage::DoctorFinished(muse_detection_report(muse_detection_capability(
            Some("fake-muse"),
            None,
        ))),
        &tx,
    );
    assert!(!app.doctor_pending);
    assert!(!app.muse_recheck_queued);
    assert!(app.muse_recheck_pending);
    let id = app.muse_recheck_id;

    // A newer full Doctor result lands first...
    app.handle_tui_message(TuiMessage::DoctorFinished(muse_detection_report(
        muse_detection_capability(Some("fake-muse"), Some("Muse Code 9.9.9-test")),
    )));
    assert_eq!(
        muse_choice(&app).muse_detection,
        Some(OnboardingMuseDetection::Detected)
    );

    // ...so the older recheck failure cannot overwrite it.
    app.handle_tui_message(TuiMessage::MuseRecheckFinished {
        id,
        capability: muse_detection_capability(Some("fake-muse"), None),
    });
    assert!(!app.muse_recheck_pending);
    assert_eq!(
        muse_choice(&app).muse_detection,
        Some(OnboardingMuseDetection::Detected)
    );
    assert_eq!(muse_choice(&app).version, "Muse Code 9.9.9-test");
}

#[test]
fn muse_recheck_blocks_full_doctor_until_it_finishes() {
    let (_temp, root) = temp_root();
    let mut app = TuiApp::new(root).unwrap();
    let (tx, _rx) = mpsc::unbounded_channel();
    app.handle_tui_message(TuiMessage::DoctorFinished(muse_detection_report(
        muse_detection_capability(None, None),
    )));
    reenter_onboarding_harnesses_tab(&mut app, &tx);
    assert!(app.muse_recheck_pending);
    let id = app.muse_recheck_id;

    app.start_full_doctor(&tx);
    assert!(app.doctor_queued);
    assert!(!app.doctor_pending);

    app.handle_tui_message_with_sender(
        TuiMessage::MuseRecheckFinished {
            id,
            capability: muse_detection_capability(Some("fake-muse"), Some("Muse Code 9.9.9-test")),
        },
        &tx,
    );
    assert!(!app.muse_recheck_pending);
    assert!(!app.doctor_queued);
    assert!(app.doctor_pending);
    assert_eq!(
        muse_choice(&app).muse_detection,
        Some(OnboardingMuseDetection::Detected)
    );

    app.handle_tui_message(TuiMessage::DoctorFinished(muse_detection_report(
        muse_detection_capability(Some("fake-muse"), None),
    )));
    assert!(!app.doctor_pending);
    assert_eq!(
        muse_choice(&app).muse_detection,
        Some(OnboardingMuseDetection::CheckDoctor)
    );
}

#[test]
fn muse_recheck_updates_shared_report_after_onboarding_closes_and_reopen_reuses_it() {
    let (_temp, root) = temp_root();
    let mut app = TuiApp::new(root).unwrap();
    let (tx, _rx) = mpsc::unbounded_channel();
    app.handle_tui_message(TuiMessage::DoctorFinished(muse_detection_report(
        muse_detection_capability(None, None),
    )));
    reenter_onboarding_harnesses_tab(&mut app, &tx);
    assert!(app.muse_recheck_pending);
    let id = app.muse_recheck_id;

    // Closing onboarding drops the instance but not the in-flight check;
    // reopening reuses it instead of starting another.
    app.onboarding = None;
    app.start_onboarding_from_settings();
    assert!(app.onboarding.is_some());
    app.request_muse_recheck(&tx);
    assert!(app.muse_recheck_pending);
    assert_eq!(app.muse_recheck_id, id);

    app.onboarding = None;
    app.handle_tui_message(TuiMessage::MuseRecheckFinished {
        id,
        capability: muse_detection_capability(Some("fake-muse"), Some("Muse Code 9.9.9-test")),
    });
    let report = app.doctor_report.as_ref().unwrap();
    let capability = report.harnesses.iter().find(|h| h.name == "muse").unwrap();
    assert_eq!(capability.version.as_deref(), Some("Muse Code 9.9.9-test"));
    assert_eq!(capability.path.as_deref(), Some("fake-muse"));
    assert!(app.onboarding.is_none());
}

#[test]
fn muse_recheck_does_not_publish_partial_report_without_shared_doctor() {
    let (_temp, root) = temp_root();
    let mut app = TuiApp::new(root).unwrap();
    app.handle_tui_message(TuiMessage::MuseRecheckFinished {
        id: 1,
        capability: muse_detection_capability(Some("fake-muse"), Some("Muse Code 9.9.9-test")),
    });
    assert!(app.doctor_report.is_none());
}

#[test]
fn onboarding_running_test_phases_render_inline_stop() {
    let (_temp, root) = temp_root();
    let mut app = TuiApp::new(root).unwrap();
    app.icon_mode = IconMode::Ascii;
    let set_pending =
        |app: &mut TuiApp, phase: Option<OnboardingTestRunPhase>, project_setup_only: bool| {
            let onboarding = app.onboarding.as_mut().unwrap();
            onboarding.step = OnboardingStep::Tests;
            onboarding.project_setup_only = project_setup_only;
            onboarding.primary_harness = Some(HarnessKind::Codex);
            onboarding.detection_pending = false;
            onboarding.test_run_pending = true;
            onboarding.test_run_request_id = 9;
            onboarding.test_run_phase = phase;
            onboarding.test_run_error = None;
            onboarding.last_test_result = None;
            onboarding.editing_command = None;
            onboarding.test_commands = vec![
                vec!["cargo".to_owned(), "fmt".to_owned(), "--check".to_owned()],
                vec!["cargo".to_owned(), "test".to_owned()],
            ];
        };
    for (phase, message, project_setup_only) in [
        (
            None,
            "running test commands before saving onboarding...",
            false,
        ),
        (
            Some(OnboardingTestRunPhase::InitialTests),
            "running test commands before saving onboarding...",
            false,
        ),
        (
            Some(OnboardingTestRunPhase::CargoTestFallback),
            "nextest unavailable, retrying tests with cargo test...",
            false,
        ),
        (
            Some(OnboardingTestRunPhase::HarnessRepair),
            "asking Codex to revise tests and retrying once...",
            false,
        ),
        (
            Some(OnboardingTestRunPhase::InitialTests),
            "running test commands before saving onboarding...",
            true,
        ),
    ] {
        set_pending(&mut app, phase, project_setup_only);
        let buffer = render_to_buffer(&mut app, 120, 30);
        let text = buffer_to_text(&buffer);
        let body = onboarding_body_hit(&app).body_area;
        let message_row =
            row_containing(&buffer, message).unwrap_or_else(|| panic!("{message} missing: {text}"));
        let stop_row = row_containing(&buffer, "[S Stop]")
            .unwrap_or_else(|| panic!("[S Stop] missing: {text}"));
        assert_eq!(message_row, stop_row, "{text}");
        assert_eq!(text.matches("[S Stop]").count(), 1, "{text}");
        let (message_x, _) = text_position(&buffer, message).unwrap();
        let (stop_x, _) = text_position(&buffer, "[S Stop]").unwrap();
        assert_eq!(message_x, body.x, "{text}");
        assert_eq!(stop_x + 8, body.x + body.width, "{text}");
        assert!(stop_x > message_x + message.len() as u16 - 1, "{text}");
        let stop_actions: Vec<Rect> = app
            .layout
            .onboarding_actions
            .iter()
            .filter(|(_, action)| *action == OnboardingAction::Key(KeyCode::Char('s')))
            .map(|(rect, _)| *rect)
            .collect();
        assert_eq!(
            stop_actions,
            vec![Rect::new(stop_x, stop_row, 8, 1)],
            "{text}"
        );
        assert!(
            !app.layout
                .onboarding_actions
                .iter()
                .any(|(_, action)| { matches!(action, OnboardingAction::Key(KeyCode::Enter)) }),
            "save must stay unavailable while checking: {text}"
        );
        if project_setup_only {
            assert!(text.contains("Project Tests"), "{text}");
            assert!(
                row_containing(&buffer, "Project Tests").unwrap() < stop_row,
                "{text}"
            );
        }
    }
}

#[test]
fn onboarding_inline_stop_truncates_message_in_narrow_dialog() {
    let (_temp, root) = temp_root();
    let mut app = TuiApp::new(root).unwrap();
    app.icon_mode = IconMode::Ascii;
    let (app_tx, _) = mpsc::unbounded_channel();
    {
        let onboarding = app.onboarding.as_mut().unwrap();
        onboarding.step = OnboardingStep::Tests;
        onboarding.primary_harness = Some(HarnessKind::Codex);
        onboarding.test_run_pending = true;
        onboarding.test_run_request_id = 9;
        onboarding.test_run_phase = Some(OnboardingTestRunPhase::InitialTests);
        onboarding.test_commands = vec![vec!["cargo".to_owned(), "test".to_owned()]];
    }
    let buffer = render_to_buffer(&mut app, 40, 30);
    let text = buffer_to_text(&buffer);
    let body = onboarding_body_hit(&app).body_area;
    let stop_row = row_containing(&buffer, "[S Stop]").expect("inline stop row");
    let row = buffer_row_text(&buffer, stop_row, 0, buffer.area.width);
    assert!(row.contains("running test commands before…"), "{row}");
    assert!(row.contains("… [S Stop]"), "{row}");
    assert!(!text.contains("before saving onboarding"), "{text}");
    let (stop_x, _) = text_position(&buffer, "[S Stop]").unwrap();
    assert_eq!(stop_x + 8, body.x + body.width, "{text}");
    let stop_actions: Vec<Rect> = app
        .layout
        .onboarding_actions
        .iter()
        .filter(|(_, action)| *action == OnboardingAction::Key(KeyCode::Char('s')))
        .map(|(rect, _)| *rect)
        .collect();
    assert_eq!(stop_actions, vec![Rect::new(stop_x, stop_row, 8, 1)]);

    // Message and gap cells are not click targets.
    app.click_onboarding(body.x + 1, stop_row, &app_tx).unwrap();
    assert!(app.onboarding.as_ref().unwrap().test_run_pending);
    app.click_onboarding(stop_x - 1, stop_row, &app_tx).unwrap();
    assert!(app.onboarding.as_ref().unwrap().test_run_pending);

    app.click_onboarding(stop_x, stop_row, &app_tx).unwrap();
    let onboarding = app.onboarding.as_ref().unwrap();
    assert!(!onboarding.test_run_pending);
    assert_eq!(
        onboarding.test_run_error.as_deref(),
        Some("test run stopped")
    );

    let buffer = render_to_buffer(&mut app, 40, 30);
    let text = buffer_to_text(&buffer);
    assert!(!text.contains("[S Stop]"), "{text}");
    let stopped_row = row_containing(&buffer, "test run stopped").expect("stopped row");
    let edit_row = row_containing(&buffer, "[Edit]").expect("edit footer row");
    assert_ne!(stopped_row, edit_row, "{text}");
}

#[test]
fn onboarding_inline_stop_alone_when_only_button_fits() {
    let (_temp, root) = temp_root();
    let mut app = TuiApp::new(root).unwrap();
    app.icon_mode = IconMode::Ascii;
    {
        let onboarding = app.onboarding.as_mut().unwrap();
        onboarding.step = OnboardingStep::Tests;
        onboarding.primary_harness = Some(HarnessKind::Codex);
        onboarding.test_run_pending = true;
        onboarding.test_run_request_id = 9;
        onboarding.test_run_phase = Some(OnboardingTestRunPhase::InitialTests);
        onboarding.test_commands = vec![vec!["cargo".to_owned(), "test".to_owned()]];
    }
    let buffer = render_to_buffer(&mut app, 14, 30);
    let text = buffer_to_text(&buffer);
    let body = onboarding_body_hit(&app).body_area;
    let stop_row = row_containing(&buffer, "[S Stop]").expect("stop-only row");
    let row = buffer_row_text(&buffer, stop_row, 0, buffer.area.width);
    assert!(!row.contains("running"), "{row}");
    assert!(!row.contains('…'), "{row}");
    let (stop_x, _) = text_position(&buffer, "[S Stop]").unwrap();
    assert_eq!(stop_x + 8, body.x + body.width, "{text}");
    assert_eq!(text.matches("[S Stop]").count(), 1, "{text}");
    let stop_actions: Vec<Rect> = app
        .layout
        .onboarding_actions
        .iter()
        .filter(|(_, action)| *action == OnboardingAction::Key(KeyCode::Char('s')))
        .map(|(rect, _)| *rect)
        .collect();
    assert_eq!(stop_actions, vec![Rect::new(stop_x, stop_row, 8, 1)]);
}

#[test]
fn onboarding_inline_stop_reclaims_footer_row_at_short_height() {
    let (_temp, root) = temp_root();
    let mut app = TuiApp::new(root).unwrap();
    app.icon_mode = IconMode::Ascii;
    {
        let onboarding = app.onboarding.as_mut().unwrap();
        onboarding.step = OnboardingStep::Tests;
        onboarding.primary_harness = Some(HarnessKind::Codex);
        onboarding.test_commands = numbered_test_commands(14);
    }

    // Detection keeps its separate status and footer Stop rows.
    app.onboarding.as_mut().unwrap().detection_pending = true;
    let detection = render_to_buffer(&mut app, 100, 16);
    let detection_text = buffer_to_text(&detection);
    let detection_viewport = onboarding_body_hit(&app).viewport_height;
    let detecting_row = row_containing(&detection, "[Detecting]").expect("detecting row");
    let detection_stop_row = row_containing(&detection, "[S Stop]").expect("detection stop row");
    assert!(detecting_row < detection_stop_row, "{detection_text}");

    // A running test check composes message and Stop into one row, so the
    // reclaimed footer row becomes one more visible body row.
    {
        let onboarding = app.onboarding.as_mut().unwrap();
        onboarding.detection_pending = false;
        onboarding.test_run_pending = true;
        onboarding.test_run_request_id = 9;
        onboarding.test_run_phase = Some(OnboardingTestRunPhase::InitialTests);
    }
    let buffer = render_to_buffer(&mut app, 100, 16);
    let text = buffer_to_text(&buffer);
    let hit = onboarding_body_hit(&app);
    assert_eq!(hit.viewport_height, detection_viewport + 1, "{text}");
    assert_eq!(text.matches("[S Stop]").count(), 1, "{text}");
    let stop_row = row_containing(&buffer, "running test commands before saving onboarding")
        .expect("inline status row");
    assert!(
        buffer_row_text(&buffer, stop_row, 0, buffer.area.width).contains("[S Stop]"),
        "{text}"
    );
    assert!(stop_row >= hit.body_area.bottom(), "{text}");
    // The composed row is the dialog's last content row: the bottom border
    // follows immediately, inside the 16-row terminal (no clipping).
    let border_row = buffer_row_text(&buffer, stop_row + 1, 0, buffer.area.width);
    assert!(border_row.contains('└'), "{border_row}");
    assert!(stop_row + 1 < buffer.area.height, "{text}");
}

#[test]
fn onboarding_non_running_test_states_keep_separate_footer_layout() {
    let (_temp, root) = temp_root();
    let mut app = TuiApp::new(root).unwrap();
    app.icon_mode = IconMode::Ascii;
    let reset = |app: &mut TuiApp| {
        let onboarding = app.onboarding.as_mut().unwrap();
        onboarding.step = OnboardingStep::Tests;
        onboarding.project_setup_only = false;
        onboarding.primary_harness = Some(HarnessKind::Codex);
        onboarding.detection_pending = false;
        onboarding.detection_started = true;
        onboarding.test_run_pending = false;
        onboarding.test_run_phase = None;
        onboarding.test_run_error = None;
        onboarding.last_test_result = None;
        onboarding.editing_command = None;
        onboarding.test_commands = vec![vec!["cargo".to_owned(), "test".to_owned()]];
    };
    let (app_tx, _) = mpsc::unbounded_channel();

    // Detection: [Detecting] status row, then the footer Stop row.
    reset(&mut app);
    app.onboarding.as_mut().unwrap().detection_pending = true;
    let buffer = render_to_buffer(&mut app, 120, 30);
    let text = buffer_to_text(&buffer);
    let detecting_row = row_containing(&buffer, "[Detecting]").expect("detecting row");
    let stop_row = row_containing(&buffer, "[S Stop]").expect("detection stop row");
    assert!(detecting_row < stop_row, "{text}");
    assert!(
        !buffer_row_text(&buffer, stop_row, 0, buffer.area.width).contains("[Detecting]"),
        "{text}"
    );

    // Successful result: summary status row above the edit footer.
    reset(&mut app);
    app.onboarding.as_mut().unwrap().last_test_result = Some(RunTestsResult {
        passed: true,
        summary: "all test commands passed".to_owned(),
        commands: Vec::new(),
    });
    let buffer = render_to_buffer(&mut app, 120, 30);
    let text = buffer_to_text(&buffer);
    assert!(!text.contains("[S Stop]"), "{text}");
    let summary_row = row_containing(&buffer, "all test commands passed").expect("summary row");
    let edit_row = row_containing(&buffer, "[E Edit]").expect("edit footer row");
    assert!(summary_row < edit_row, "{text}");

    // Failure: error status row above the edit footer.
    reset(&mut app);
    app.onboarding.as_mut().unwrap().test_run_error = Some("test run failed".to_owned());
    let buffer = render_to_buffer(&mut app, 120, 30);
    let text = buffer_to_text(&buffer);
    assert!(!text.contains("[S Stop]"), "{text}");
    let failed_row = row_containing(&buffer, "test run failed").expect("failed row");
    let edit_row = row_containing(&buffer, "[E Edit]").expect("edit footer row");
    assert!(failed_row < edit_row, "{text}");

    // Edit error: error status row above the editing footer.
    reset(&mut app);
    app.onboarding.as_mut().unwrap().editing_command = Some("cargo test 'bad".to_owned());
    app.handle_onboarding_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), &app_tx)
        .unwrap();
    let buffer = render_to_buffer(&mut app, 120, 30);
    let text = buffer_to_text(&buffer);
    assert!(!text.contains("[S Stop]"), "{text}");
    let error_row = row_containing(&buffer, "invalid command syntax").expect("edit error row");
    let accept_row = row_containing(&buffer, "[Enter Accept]").expect("accept footer row");
    assert!(error_row < accept_row, "{text}");

    // Stopped: stopped status row above the edit footer, no Stop control.
    reset(&mut app);
    app.onboarding.as_mut().unwrap().test_run_error = Some("test run stopped".to_owned());
    let buffer = render_to_buffer(&mut app, 120, 30);
    let text = buffer_to_text(&buffer);
    assert!(!text.contains("[S Stop]"), "{text}");
    let stopped_row = row_containing(&buffer, "test run stopped").expect("stopped row");
    let edit_row = row_containing(&buffer, "[E Edit]").expect("edit footer row");
    assert!(stopped_row < edit_row, "{text}");
}

#[test]
fn onboarding_inline_stop_click_and_s_key_both_cancel() {
    let (_temp, root) = temp_root();
    let mut app = TuiApp::new(root).unwrap();
    app.icon_mode = IconMode::Ascii;
    let (app_tx, _) = mpsc::unbounded_channel();
    let set_pending = |app: &mut TuiApp| {
        let onboarding = app.onboarding.as_mut().unwrap();
        onboarding.step = OnboardingStep::Tests;
        onboarding.project_setup_only = false;
        onboarding.primary_harness = Some(HarnessKind::Codex);
        onboarding.detection_pending = false;
        onboarding.test_run_pending = true;
        onboarding.test_run_request_id = 9;
        onboarding.test_run_phase = Some(OnboardingTestRunPhase::InitialTests);
        onboarding.test_run_error = None;
        onboarding.last_test_result = None;
        onboarding.editing_command = None;
        onboarding.test_commands = vec![vec!["cargo".to_owned(), "test".to_owned()]];
    };

    set_pending(&mut app);
    render_to_buffer(&mut app, 120, 30);
    let stop_rect = app
        .layout
        .onboarding_actions
        .iter()
        .find(|(_, action)| *action == OnboardingAction::Key(KeyCode::Char('s')))
        .map(|(rect, _)| *rect)
        .expect("inline stop hitbox");
    app.click_onboarding(stop_rect.x + 2, stop_rect.y, &app_tx)
        .unwrap();
    {
        let onboarding = app.onboarding.as_ref().unwrap();
        assert!(!onboarding.test_run_pending);
        assert_eq!(
            onboarding.test_run_error.as_deref(),
            Some("test run stopped")
        );
    }
    let text = render_to_text(&mut app, 120, 30);
    assert!(!text.contains("[S Stop]"), "{text}");
    assert!(text.contains("test run stopped"), "{text}");

    set_pending(&mut app);
    let text = render_to_text(&mut app, 120, 30);
    assert!(text.contains("[S Stop]"), "{text}");
    app.handle_onboarding_key(
        KeyEvent::new(KeyCode::Char('s'), KeyModifiers::NONE),
        &app_tx,
    )
    .unwrap();
    {
        let onboarding = app.onboarding.as_ref().unwrap();
        assert!(!onboarding.test_run_pending);
        assert_eq!(
            onboarding.test_run_error.as_deref(),
            Some("test run stopped")
        );
    }
    let buffer = render_to_buffer(&mut app, 120, 30);
    let text = buffer_to_text(&buffer);
    assert!(!text.contains("[S Stop]"), "{text}");
    let stopped_row = row_containing(&buffer, "test run stopped").expect("stopped row");
    let edit_row = row_containing(&buffer, "[E Edit]").expect("edit footer row");
    assert_ne!(stopped_row, edit_row, "{text}");
}

fn ready_github_probe_report(
    gh_version: &str,
    supports_pr_attach: bool,
) -> crate::github::GitHubReadinessReport {
    crate::github::GitHubReadinessReport {
        status: crate::github::GitHubReadinessStatus::Ready,
        gh_version: Some(gh_version.to_owned()),
        supports_pr_attach: Some(supports_pr_attach),
        authenticated_user: Some("octocat".to_owned()),
        repo: Some(crate::github::GitHubRepo::parse("acme/forgra").unwrap()),
        repo_source: crate::github::GitHubRepoSource::Origin,
        default_branch: Some("main".to_owned()),
    }
}

#[test]
fn onboarding_git_github_renders_focuses_toggles_and_clicks_without_io() {
    let (_temp, root) = temp_root();
    let mut app = TuiApp::new(root).unwrap();
    let (tx, _rx) = mpsc::unbounded_channel();
    app.handle_tui_message(TuiMessage::DoctorFinished(onboarding_doctor_report(
        HarnessKind::Codex,
        true,
    )));
    app.start_onboarding_github_check(&tx);
    let request_id = app
        .onboarding
        .as_ref()
        .unwrap()
        .github_probe_request_id
        .unwrap();
    app.handle_tui_message(TuiMessage::Onboarding(
        TuiOnboardingMessage::GitHubChecked {
            request_id,
            report: ready_github_probe_report("2.99.0", true),
        },
    ));
    app.onboarding
        .as_mut()
        .unwrap()
        .set_step(OnboardingStep::GitHub);

    let _guard = super::super::guarded_fs::forbid_io();
    // Cold and warm renders at 80x24, 120x40, and 40x24 in both Unicode and ASCII modes.
    for mode in [IconMode::Unicode, IconMode::Ascii] {
        app.icon_mode = mode;
        for (width, height) in [(80, 24), (120, 40), (40, 24)] {
            for _pass in 0..2 {
                let buffer = render_to_buffer(&mut app, width, height);
                let text = buffer_to_text(&buffer);
                assert!(
                    text.contains("[R Recheck]"),
                    "{mode:?} {width}x{height}\n{text}"
                );
                assert!(
                    text.contains("Delivery"),
                    "{mode:?} {width}x{height}\n{text}"
                );
                assert!(text.contains("GitHub"), "{mode:?} {width}x{height}\n{text}");
                assert!(text.contains("Ready"), "{mode:?} {width}x{height}\n{text}");
                if width >= 80 {
                    let hit = onboarding_body_hit(&app);
                    assert_eq!(hit.max_scroll, 0, "{mode:?} {width}x{height}\n{text}");
                    for label in [
                        "Destination",
                        "Push current branch",
                        "PR UI preview",
                        "GitHub integration",
                        "Create issues for local tasks",
                        "Claim issues on start",
                    ] {
                        assert!(text.contains(label), "{mode:?} {width}x{height}\n{text}");
                    }
                }
                if mode == IconMode::Ascii {
                    assert!(
                        !text.contains('‹')
                            && !text.contains('›')
                            && !text.contains('·')
                            && !text.contains('→'),
                        "ASCII mode emitted Unicode glyphs at {width}x{height}:\n{text}"
                    );
                }
            }
        }
    }

    // Keyboard navigation and toggling without I/O.
    app.icon_mode = IconMode::Unicode;
    render_to_buffer(&mut app, 80, 24);
    assert_eq!(
        app.onboarding.as_ref().unwrap().setup_focus,
        OnboardingSetupFocus::DeliveryDestination
    );
    app.handle_onboarding_key(KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE), &tx)
        .unwrap();
    assert_eq!(
        app.onboarding.as_ref().unwrap().pr_mode,
        GitHubPrMode::PullRequest
    );
    app.handle_onboarding_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE), &tx)
        .unwrap();
    assert_eq!(
        app.onboarding.as_ref().unwrap().setup_focus,
        OnboardingSetupFocus::PushCurrentBranch
    );
    // Contextual help for Push current branch when Destination is Pull request.
    let body_text = |app: &mut TuiApp| {
        let buffer = render_to_buffer(app, 80, 24);
        let body = buffer_area_text(&buffer, onboarding_body_hit(app).body_area);
        body.split_whitespace().collect::<Vec<_>>().join(" ")
    };
    let push_pr_text = body_text(&mut app);
    assert!(
        push_pr_text.contains("Pull requests always push their own branch."),
        "{push_pr_text}"
    );
    app.handle_onboarding_key(KeyEvent::new(KeyCode::Left, KeyModifiers::NONE), &tx)
        .unwrap();
    assert!(
        !app.onboarding
            .as_ref()
            .unwrap()
            .remote_push_after_task_delivery
    );

    // Move to PR UI preview and toggle, then check contextual help when Destination returns to Current branch.
    app.handle_onboarding_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE), &tx)
        .unwrap();
    assert_eq!(
        app.onboarding.as_ref().unwrap().setup_focus,
        OnboardingSetupFocus::PrUiPreview
    );
    let preview_pr_text = body_text(&mut app);
    assert!(
        preview_pr_text.contains("attach them to GitHub pull requests"),
        "{preview_pr_text}"
    );
    app.handle_onboarding_key(KeyEvent::new(KeyCode::Right, KeyModifiers::NONE), &tx)
        .unwrap();
    assert!(!app.onboarding.as_ref().unwrap().pr_ui_preview);
    app.onboarding.as_mut().unwrap().pr_mode = GitHubPrMode::DirectApply;
    let preview_direct_text = body_text(&mut app);
    assert!(
        preview_direct_text.contains("whenever a task delivers via pull request"),
        "{preview_direct_text}"
    );

    // Label click focuses without toggling; value click focuses and toggles.
    render_to_buffer(&mut app, 80, 24);
    let claim_before = app.onboarding.as_ref().unwrap().github_claim_on_start;
    onboarding_click(
        &mut app,
        OnboardingAction::FocusSetting(OnboardingSetupFocus::GitHubClaimOnStart),
    );
    assert_eq!(
        app.onboarding.as_ref().unwrap().setup_focus,
        OnboardingSetupFocus::GitHubClaimOnStart
    );
    assert_eq!(
        app.onboarding.as_ref().unwrap().github_claim_on_start,
        claim_before
    );
    onboarding_click(
        &mut app,
        OnboardingAction::Setting(OnboardingSetupFocus::GitHubClaimOnStart, KeyCode::Char(' ')),
    );
    assert_eq!(
        app.onboarding.as_ref().unwrap().github_claim_on_start,
        !claim_before
    );
}

#[test]
fn onboarding_github_off_grays_skips_and_preserves_issue_automation_controls() {
    let (_temp, root) = temp_root();
    let mut app = TuiApp::new(root).unwrap();
    let (tx, _rx) = mpsc::unbounded_channel();
    {
        let wizard = app.onboarding.as_mut().unwrap();
        wizard.step = OnboardingStep::GitHub;
        wizard.setup_focus = OnboardingSetupFocus::GitHubEnabled;
        wizard.github_enabled = true;
        wizard.github_create_for_local_tasks = false;
        wizard.github_claim_on_start = false;
    }

    let _guard = super::super::guarded_fs::forbid_io();
    // Turn GitHub integration Off.
    app.handle_onboarding_key(KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE), &tx)
        .unwrap();
    assert!(!app.onboarding.as_ref().unwrap().github_enabled);
    assert!(
        !app.onboarding
            .as_ref()
            .unwrap()
            .github_create_for_local_tasks
    );
    assert!(!app.onboarding.as_ref().unwrap().github_claim_on_start);

    let buffer = render_to_buffer(&mut app, 80, 24);
    for label in ["Create issues for local tasks", "Claim issues on start"] {
        let (x, y) = text_position(&buffer, label).unwrap();
        assert_eq!(buffer[(x, y)].fg, app.palette.muted, "{label}");
    }
    assert!(
        !app.layout.onboarding_actions.iter().any(|(_, action)| {
            matches!(
                action,
                OnboardingAction::FocusSetting(
                    OnboardingSetupFocus::GitHubCreateForLocalTasks
                        | OnboardingSetupFocus::GitHubClaimOnStart
                ) | OnboardingAction::Setting(
                    OnboardingSetupFocus::GitHubCreateForLocalTasks
                        | OnboardingSetupFocus::GitHubClaimOnStart,
                    _
                )
            )
        }),
        "disabled GitHub issue automation controls must expose no mouse hit targets"
    );

    // Down / Tab from GitHubEnabled wraps straight to DeliveryDestination, skipping disabled controls.
    app.handle_onboarding_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE), &tx)
        .unwrap();
    assert_eq!(
        app.onboarding.as_ref().unwrap().setup_focus,
        OnboardingSetupFocus::DeliveryDestination
    );
    // Up / BackTab from DeliveryDestination wraps straight back to GitHubEnabled.
    app.handle_onboarding_key(KeyEvent::new(KeyCode::BackTab, KeyModifiers::NONE), &tx)
        .unwrap();
    assert_eq!(
        app.onboarding.as_ref().unwrap().setup_focus,
        OnboardingSetupFocus::GitHubEnabled
    );

    // Direct toggle attempts while focused on a disabled control do not mutate values.
    app.onboarding.as_mut().unwrap().setup_focus = OnboardingSetupFocus::GitHubClaimOnStart;
    app.handle_onboarding_key(KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE), &tx)
        .unwrap();
    assert!(!app.onboarding.as_ref().unwrap().github_claim_on_start);
    // Stepping focus snaps out of disabled control cleanly.
    app.handle_onboarding_key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE), &tx)
        .unwrap();
    assert_eq!(
        app.onboarding.as_ref().unwrap().setup_focus,
        OnboardingSetupFocus::PrUiPreview
    );

    // Turning GitHub integration back On preserves saved values (false, false).
    app.onboarding.as_mut().unwrap().setup_focus = OnboardingSetupFocus::GitHubEnabled;
    app.handle_onboarding_key(KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE), &tx)
        .unwrap();
    let wizard = app.onboarding.as_ref().unwrap();
    assert!(wizard.github_enabled);
    assert!(!wizard.github_create_for_local_tasks);
    assert!(!wizard.github_claim_on_start);
}

#[test]
fn onboarding_github_probe_lifecycle_auto_enable_stale_and_recheck() {
    let (_temp, root) = temp_root();
    let mut app = TuiApp::new(root.clone()).unwrap();
    let (tx, _rx) = mpsc::unbounded_channel();
    app.onboarding
        .as_mut()
        .unwrap()
        .set_step(OnboardingStep::GitHub);
    app.onboarding.as_mut().unwrap().detection_started = true;
    app.onboarding.as_mut().unwrap().detection_result.source = "preserved-detection".to_owned();

    // 1. Fresh project: Ready probe auto-enables GitHub integration.
    app.start_onboarding_github_check(&tx);
    let first_id = app
        .onboarding
        .as_ref()
        .unwrap()
        .github_probe_request_id
        .unwrap();
    let first_token = app
        .onboarding
        .as_ref()
        .unwrap()
        .github_probe_cancellation_token
        .clone()
        .unwrap();

    // Pressing R cancels previous token, starts a new request, and does NOT reset Project Tests detection.
    app.handle_onboarding_key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE), &tx)
        .unwrap();
    assert!(first_token.is_cancelled());
    let second_id = app
        .onboarding
        .as_ref()
        .unwrap()
        .github_probe_request_id
        .unwrap();
    assert_ne!(second_id, first_id);
    assert!(app.onboarding.as_ref().unwrap().detection_started);
    assert_eq!(
        app.onboarding.as_ref().unwrap().detection_result.source,
        "preserved-detection"
    );

    // Stale first_id result is ignored.
    app.handle_tui_message(TuiMessage::Onboarding(
        TuiOnboardingMessage::GitHubChecked {
            request_id: first_id,
            report: ready_github_probe_report("2.99.0", true),
        },
    ));
    assert!(!app.onboarding.as_ref().unwrap().github_enabled);
    assert_eq!(
        app.onboarding.as_ref().unwrap().github_probe,
        OnboardingGitHubProbe::Pending
    );

    // Current second_id Ready result auto-enables GitHub integration.
    app.handle_tui_message(TuiMessage::Onboarding(
        TuiOnboardingMessage::GitHubChecked {
            request_id: second_id,
            report: ready_github_probe_report("2.99.0", true),
        },
    ));
    assert!(app.onboarding.as_ref().unwrap().github_enabled);

    // Clicking [R Recheck] starts a new check and cancels any prior token.
    render_to_buffer(&mut app, 80, 24);
    onboarding_click(&mut app, OnboardingAction::RecheckGitHub);
    let third_id = app
        .onboarding
        .as_ref()
        .unwrap()
        .github_probe_request_id
        .unwrap();
    assert_ne!(third_id, second_id);

    // 2. Fresh project where user manually toggled GitHub integration before Ready arrives.
    let (_temp2, root2) = temp_root();
    let mut app2 = TuiApp::new(root2).unwrap();
    app2.onboarding
        .as_mut()
        .unwrap()
        .set_step(OnboardingStep::GitHub);
    app2.onboarding.as_mut().unwrap().setup_focus = OnboardingSetupFocus::GitHubEnabled;
    app2.start_onboarding_github_check(&tx);
    let req_id = app2
        .onboarding
        .as_ref()
        .unwrap()
        .github_probe_request_id
        .unwrap();
    // Toggle On then back Off -> touched is true, value is false.
    app2.handle_onboarding_key(KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE), &tx)
        .unwrap();
    app2.handle_onboarding_key(KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE), &tx)
        .unwrap();
    assert!(!app2.onboarding.as_ref().unwrap().github_enabled);
    assert!(app2.onboarding.as_ref().unwrap().github_enabled_touched);
    app2.handle_tui_message(TuiMessage::Onboarding(
        TuiOnboardingMessage::GitHubChecked {
            request_id: req_id,
            report: ready_github_probe_report("2.99.0", true),
        },
    ));
    assert!(
        !app2.onboarding.as_ref().unwrap().github_enabled,
        "late Ready probe must not override explicit user toggle"
    );

    // 3. Existing project with explicit saved disabled GitHub connector does NOT auto-enable.
    let (_temp3, root3) = temp_root();
    write_tui_config(
        &root3,
        &json!({
            "connectors": {
                "default_tracker": "github",
                "trackers": {
                    "github": { "enabled": false, "provider": "github" }
                }
            }
        })
        .to_string(),
    );
    let mut app3 = TuiApp::new(root3).unwrap();
    assert!(app3.onboarding.as_ref().unwrap().has_saved_github_connector);
    app3.start_onboarding_github_check(&tx);
    let req_id = app3
        .onboarding
        .as_ref()
        .unwrap()
        .github_probe_request_id
        .unwrap();
    app3.handle_tui_message(TuiMessage::Onboarding(
        TuiOnboardingMessage::GitHubChecked {
            request_id: req_id,
            report: ready_github_probe_report("2.99.0", true),
        },
    ));
    assert!(
        !app3.onboarding.as_ref().unwrap().github_enabled,
        "saved disabled GitHub connector must not auto-enable"
    );
}

#[test]
fn onboarding_github_warnings_are_advisory_and_non_blocking() {
    use crate::github::{GitHubReadinessReport, GitHubReadinessStatus, GitHubRepoSource};

    let (_temp, root) = temp_root();
    write_tui_config(
        &root,
        &json!({
            "workflow_git_delivery": {
                "plan_implement_review": {
                    "branch_mode": "current_branch",
                    "push": false,
                    "pull_request": false
                }
            }
        })
        .to_string(),
    );
    let mut app = TuiApp::new(root).unwrap();
    app.handle_tui_message(TuiMessage::DoctorFinished(onboarding_doctor_report(
        HarnessKind::Codex,
        true,
    )));
    {
        let wizard = app.onboarding.as_mut().unwrap();
        wizard.set_step(OnboardingStep::GitHub);
        assert!(wizard.has_workflow_delivery_override);
        wizard.github_enabled = true;
    }

    let cases = [
        (GitHubReadinessStatus::CliMissing, "Install GitHub CLI (gh)"),
        (
            GitHubReadinessStatus::NotAuthenticated {
                detail: "not logged in".to_owned(),
            },
            "gh auth login",
        ),
        (
            GitHubReadinessStatus::NoGitHubRepo,
            "No GitHub origin remote detected",
        ),
        (
            GitHubReadinessStatus::RepoInaccessible {
                detail: "HTTP 404".to_owned(),
            },
            "Cannot access GitHub repository: HTTP 404",
        ),
        (
            GitHubReadinessStatus::Error {
                detail: "timeout".to_owned(),
            },
            "GitHub readiness check failed: timeout",
        ),
    ];
    for (status, expected_warning) in cases {
        app.onboarding.as_mut().unwrap().github_probe =
            OnboardingGitHubProbe::Checked(GitHubReadinessReport {
                status,
                gh_version: Some("2.99.0".to_owned()),
                supports_pr_attach: Some(true),
                authenticated_user: Some("alice".to_owned()),
                repo: None,
                repo_source: GitHubRepoSource::None,
                default_branch: None,
            });
        let text = render_to_text(&mut app, 100, 32);
        assert!(text.contains(expected_warning), "{text}");
        assert!(
            text.contains(
                "Saved workflow delivery settings for plan_implement_review override this default."
            ),
            "{text}"
        );
        // Probe failures never block Apply.
        assert!(app.onboarding.as_ref().unwrap().apply_enabled());
    }

    // gh < 2.99.0 warning renders when PR UI preview is On, and hides when Off.
    {
        let wizard = app.onboarding.as_mut().unwrap();
        wizard.github_probe =
            OnboardingGitHubProbe::Checked(ready_github_probe_report("2.65.0", false));
        wizard.pr_ui_preview = true;
    }
    let warn_text = render_to_text(&mut app, 100, 32);
    assert!(
        warn_text.contains("gh 2.65.0 does not support --attach; upgrade to v2.99.0+"),
        "{warn_text}"
    );
    app.onboarding.as_mut().unwrap().pr_ui_preview = false;
    let hidden_text = render_to_text(&mut app, 100, 32);
    assert!(
        !hidden_text.contains("does not support --attach"),
        "{hidden_text}"
    );
}

#[tokio::test]
async fn onboarding_full_apply_persists_git_github_preserves_siblings_and_rolls_back() {
    // 1. Fresh non-GitHub project with default GitHub settings omits disabled connectors stub.
    let (_tmp_fresh, fresh_root) = temp_git_root();
    let mut fresh_app = TuiApp::new(fresh_root.clone()).unwrap();
    fresh_app.handle_tui_message(TuiMessage::DoctorFinished(onboarding_doctor_report(
        HarnessKind::Codex,
        true,
    )));
    // Automation Full Access no longer overwrites Push current branch = Off.
    fresh_app
        .onboarding
        .as_mut()
        .unwrap()
        .remote_push_after_task_delivery = false;
    fresh_app.onboarding.as_mut().unwrap().pr_ui_preview = false;
    apply_onboarding_with_test_command(&mut fresh_app, &fresh_root, "onboarding-fresh-no-gh").await;
    assert!(
        fresh_app.onboarding.is_none(),
        "{:?}",
        fresh_app.error_message
    );
    assert!(!fresh_app.remote_push_after_task_delivery);
    assert!(!fresh_app.pr_ui_preview);
    let saved_fresh: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(tui_config_path(&fresh_root)).unwrap()).unwrap();
    assert_eq!(saved_fresh["git"]["remote_push_after_task_delivery"], false);
    assert_eq!(saved_fresh["git"]["pr_ui_preview"], false);
    assert!(
        saved_fresh.get("connectors").is_none(),
        "fresh non-GitHub project should not write a disabled connectors stub: {saved_fresh}"
    );

    // 2. Existing Linear/Jira connectors, custom GitHub fields, and workflow_git_delivery survive Apply.
    let (_tmp, root) = temp_git_root();
    write_tui_config(
        &root,
        &json!({
            "workflow_git_delivery": {
                "plan_implement_review": {
                    "branch_mode": "current_branch",
                    "push": false,
                    "pull_request": false
                }
            },
            "connectors": {
                "default_tracker": "linear-work",
                "default_code_host": "github-work",
                "trackers": {
                    "linear-work": {
                        "enabled": true,
                        "provider": "linear",
                        "team": "ENG"
                    },
                    "github-work": {
                        "enabled": false,
                        "provider": "github",
                        "repo": "acme/existing",
                        "auto_start_label": "go",
                        "backlog_label": "todo",
                        "in_progress_label": "wip",
                        "default_issue_create_labels": ["triage"],
                        "default_workflow_id": "ask"
                    }
                },
                "code_hosts": {
                    "github-work": {
                        "enabled": false,
                        "provider": "github",
                        "repo": "acme/existing",
                        "pr_mode": "direct_apply",
                        "base_branch": "develop"
                    }
                }
            }
        })
        .to_string(),
    );
    let mut app = TuiApp::new(root.clone()).unwrap();
    app.handle_tui_message(TuiMessage::DoctorFinished(onboarding_doctor_report(
        HarnessKind::Codex,
        true,
    )));
    let gen_before = app.connector_config_projection.published_generation();
    {
        let wizard = app.onboarding.as_mut().unwrap();
        assert!(wizard.has_workflow_delivery_override);
        wizard.pr_mode = GitHubPrMode::PullRequest;
        wizard.remote_push_after_task_delivery = false;
        wizard.pr_ui_preview = true;
        wizard.github_enabled = true;
        wizard.github_create_for_local_tasks = false;
        wizard.github_claim_on_start = false;
        wizard.step = OnboardingStep::Tests;
    }
    let summary_text = render_to_text(&mut app, 120, 30);
    assert!(
        summary_text.contains("Pull request · PR UI preview · GitHub On"),
        "{summary_text}"
    );

    apply_onboarding_with_test_command(&mut app, &root, "onboarding-preserve-siblings").await;
    assert!(app.onboarding.is_none(), "{:?}", app.error_message);
    assert!(!app.remote_push_after_task_delivery);
    assert!(app.pr_ui_preview);
    assert!(app.github_settings.enabled);
    assert_eq!(app.github_settings.pr_mode, GitHubPrMode::PullRequest);
    assert!(!app.github_settings.create_for_local_tasks);
    assert!(!app.github_settings.claim_on_start);
    assert!(
        app.connector_config_projection.published_generation() > gen_before,
        "connector_config_projection must publish after Apply so sync schedules immediately"
    );

    let connectors = crate::connectors::load_connector_config(&root).unwrap();
    assert_eq!(connectors.default_tracker.as_deref(), Some("linear-work"));
    assert_eq!(connectors.default_code_host.as_deref(), Some("github-work"));
    assert!(connectors.trackers.contains_key("linear-work"));
    let gh = &connectors.trackers["github-work"];
    assert!(gh.enabled);
    assert_eq!(
        gh.repo,
        Some(crate::github::GitHubRepo::parse("acme/existing").unwrap())
    );
    assert_eq!(gh.auto_start_label.as_deref(), Some("go"));
    assert_eq!(gh.backlog_label.as_deref(), Some("todo"));
    assert_eq!(gh.in_progress_label.as_deref(), Some("wip"));
    assert_eq!(gh.default_issue_create_labels, vec!["triage"]);
    assert_eq!(gh.default_workflow_id, "ask");
    assert_eq!(
        connectors.code_hosts["github-work"].base_branch.as_deref(),
        Some("develop")
    );
    let saved_doc = crate::runtime_config::tui_document::read_strict(&root)
        .unwrap()
        .unwrap();
    assert!(
        saved_doc
            .workflow_git_delivery
            .contains_key("plan_implement_review")
    );

    // 3. Injected tui.json write failure rolls back config.json and leaves live Git/GitHub unchanged.
    app.start_onboarding_from_settings();
    let probe_token = app
        .onboarding
        .as_ref()
        .unwrap()
        .github_probe_cancellation_token
        .clone();
    let previous_config = fs::read_to_string(forgra_config_path(&root)).unwrap();
    {
        let wizard = app.onboarding.as_mut().unwrap();
        assert!(wizard.github_enabled);
        assert_eq!(wizard.pr_mode, GitHubPrMode::PullRequest);
        wizard.github_enabled = false;
        wizard.pr_mode = GitHubPrMode::DirectApply;
        wizard.remote_push_after_task_delivery = true;
    }
    let tui_path = tui_config_path(&root);
    let fault_path = tui_path.clone();
    {
        let _fault = set_before_persist_fault_hook(move |persist_path| {
            if persist_path == fault_path.as_std_path() {
                anyhow::bail!("injected git/github apply failure");
            }
            Ok(())
        });
        apply_onboarding_with_test_command(&mut app, &root, "onboarding-gh-rollback").await;
    }
    assert!(app.onboarding.is_some());
    assert!(app.github_settings.enabled);
    assert_eq!(app.github_settings.pr_mode, GitHubPrMode::PullRequest);
    assert!(!app.remote_push_after_task_delivery);
    assert_eq!(
        fs::read_to_string(forgra_config_path(&root)).unwrap(),
        previous_config
    );

    // 4. Esc Skip cancels pending GitHub probe token without hitting real `gh`, suppresses sending
    // GitHubChecked, and leaves git & connectors untouched.
    let (tx, mut rx) = mpsc::unbounded_channel();
    let (gate_tx, gate_rx) = std::sync::mpsc::channel::<()>();
    let (done_tx, done_rx) = tokio::sync::oneshot::channel::<()>();
    app.start_onboarding_github_check_with(&tx, move |_, _, _, _| {
        let _ = gate_rx.recv();
        let _ = done_tx.send(());
        ready_github_probe_report("2.99.0", true)
    });
    let pending_token = app
        .onboarding
        .as_ref()
        .unwrap()
        .github_probe_cancellation_token
        .clone()
        .unwrap();
    app.handle_onboarding_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), &tx)
        .unwrap();
    drop(gate_tx);
    let _ = done_rx.await;
    assert!(app.onboarding.is_none());
    assert!(pending_token.is_cancelled());
    assert!(
        rx.try_recv().is_err(),
        "cancelled GitHub probe must not send GitHubChecked"
    );
    if let Some(tok) = probe_token {
        assert!(tok.is_cancelled());
    }
    assert!(app.github_settings.enabled);
    assert_eq!(app.github_settings.pr_mode, GitHubPrMode::PullRequest);
}

#[tokio::test]
async fn onboarding_rerun_untouched_preserves_code_host_only_github_and_probe_sends_result() {
    let (_tmp, root) = temp_git_root();
    write_tui_config(
        &root,
        &json!({
            "onboarding": {
                "completed_version": 1,
                "completed_at": "2026-06-01T00:00:00Z",
                "skipped": false
            },
            "connectors": {
                "default_tracker": "linear-work",
                "default_code_host": "github",
                "trackers": {
                    "linear-work": {
                        "enabled": true,
                        "provider": "linear",
                        "team": "ENG"
                    }
                },
                "code_hosts": {
                    "github": {
                        "enabled": true,
                        "provider": "github",
                        "repo": "acme/code-only",
                        "pr_mode": "pull_request",
                        "base_branch": "release"
                    }
                }
            }
        })
        .to_string(),
    );
    let mut app = TuiApp::new(root.clone()).unwrap();
    app.handle_tui_message(TuiMessage::DoctorFinished(onboarding_doctor_report(
        HarnessKind::Codex,
        true,
    )));
    app.start_onboarding_from_settings();

    // Deterministic async probe passes configured repo and has_git_repo and delivers GitHubChecked.
    let (tx, mut rx) = mpsc::unbounded_channel();
    app.start_onboarding_github_check_with(&tx, |_, configured_repo, has_git_repo, _| {
        assert_eq!(
            configured_repo,
            Some(crate::github::GitHubRepo::parse("acme/code-only").unwrap())
        );
        assert!(has_git_repo);
        ready_github_probe_report("2.99.0", true)
    });
    let msg = tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .expect("probe should finish promptly")
        .expect("probe should send GitHubChecked");
    app.handle_tui_message(msg);
    assert!(matches!(
        app.onboarding.as_ref().unwrap().github_probe,
        OnboardingGitHubProbe::Checked(_)
    ));
    // Saved code-host-only GitHub connector counts as saved, so Ready probe does not auto-enable.
    assert!(!app.onboarding.as_ref().unwrap().github_enabled);

    // Applying Rerun Onboarding without changing any GitHub setting preserves the code-host-only
    // connector config untouched (keeps code_hosts.github.enabled == true and adds no trackers.github).
    apply_onboarding_with_test_command(&mut app, &root, "onboarding-code-host-only").await;
    assert!(app.onboarding.is_none(), "{:?}", app.error_message);
    let connectors = crate::connectors::load_connector_config(&root).unwrap();
    assert_eq!(connectors.default_tracker.as_deref(), Some("linear-work"));
    assert_eq!(connectors.default_code_host.as_deref(), Some("github"));
    assert!(!connectors.trackers.contains_key("github"));
    assert!(connectors.code_hosts["github"].enabled);
    assert_eq!(
        connectors.code_hosts["github"].pr_mode,
        GitHubPrMode::PullRequest
    );
    assert_eq!(
        connectors.code_hosts["github"].base_branch.as_deref(),
        Some("release")
    );
}

#[test]
fn onboarding_git_github_height_equalization_ascii_truncation_footer_and_animation() {
    let (_temp, root) = temp_root();
    let mut app = TuiApp::new(root).unwrap();
    app.terminal_focused = false;
    app.dashboard_empty_wordmark_animating = false;
    app.handle_tui_message(TuiMessage::DoctorFinished(onboarding_doctor_report(
        HarnessKind::Codex,
        true,
    )));

    // 1. Animation visibility: ticks when github_probe is Pending on GitHub, stops when Checked
    // even if eager detection_pending is true, and ticks on Tests when detection_pending is true.
    let now = Instant::now();
    {
        let wizard = app.onboarding.as_mut().unwrap();
        wizard.project_setup_only = true;
        wizard.set_step(OnboardingStep::GitHub);
        wizard.detection_pending = true;
        wizard.github_probe = OnboardingGitHubProbe::Pending;
    }
    assert!(app.next_animation_redraw_at(now).is_some());
    app.onboarding.as_mut().unwrap().github_probe =
        OnboardingGitHubProbe::Checked(ready_github_probe_report("2.99.0", true));
    assert_eq!(app.next_animation_redraw_at(now), None);
    app.onboarding
        .as_mut()
        .unwrap()
        .set_step(OnboardingStep::Tests);
    assert!(app.next_animation_redraw_at(now).is_some());

    // 2. Full-mode dialog height stays identical between Tasks & Review and Git & GitHub even when
    // Git & GitHub has warnings making it taller than Tasks & Review.
    {
        let wizard = app.onboarding.as_mut().unwrap();
        wizard.project_setup_only = false;
        wizard.detection_pending = false;
        wizard.github_enabled = true;
        wizard.pr_ui_preview = true;
        wizard.has_workflow_delivery_override = true;
        wizard.github_probe =
            OnboardingGitHubProbe::Checked(crate::github::GitHubReadinessReport {
                status: crate::github::GitHubReadinessStatus::RepoInaccessible {
                    detail:
                        "HTTP 404 Not Found on a very long repository path for truncation testing"
                            .to_owned(),
                },
                gh_version: Some("2.65.0".to_owned()),
                supports_pr_attach: Some(false),
                authenticated_user: Some("octocat".to_owned()),
                repo: Some(crate::github::GitHubRepo::parse("acme/forgra").unwrap()),
                repo_source: crate::github::GitHubRepoSource::Origin,
                default_branch: None,
            });
    }
    app.onboarding
        .as_mut()
        .unwrap()
        .set_step(OnboardingStep::Tasks);
    render_to_buffer(&mut app, 80, 32);
    let tasks_body_height = onboarding_body_hit(&app).viewport_height;

    app.onboarding
        .as_mut()
        .unwrap()
        .set_step(OnboardingStep::GitHub);
    render_to_buffer(&mut app, 80, 32);
    let github_body_height = onboarding_body_hit(&app).viewport_height;
    assert_eq!(
        tasks_body_height, github_body_height,
        "switching between Tasks & Review and Git & GitHub should not jump dialog height"
    );

    // 3. ASCII mode truncation emits no Unicode ellipsis, narrow footer does not clip at inner
    // width 44 (terminal width 46), and wrapped focused toggle rows emit only one `> ` pointer.
    app.icon_mode = IconMode::Ascii;
    let buf_46 = render_to_buffer(&mut app, 46, 24);
    let text_46 = buffer_to_text(&buf_46);
    assert!(
        !text_46.contains('…'),
        "ASCII truncation emitted ellipsis:\n{text_46}"
    );
    assert!(
        text_46.contains("Arrows Move/Toggle  R Recheck"),
        "width 46 should use narrow GitHub footer hint without clipping:\n{text_46}"
    );

    let buf_30 = render_to_buffer(&mut app, 30, 24);
    let text_30 = buffer_to_text(&buf_30);
    assert_eq!(
        text_30.matches("> ").count(),
        1,
        "wrapped focused toggle row should emit exactly one focus pointer:\n{text_30}"
    );
}
