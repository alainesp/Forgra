use super::*;

#[test]
fn passive_onboarding_skip_apply_and_trust_persistence_are_blocked() {
    let (_temp, root) = temp_git_root();
    let owner = test_app(root.clone());
    assert!(owner.owns_workspace());
    let mut passive = test_app(root.clone());
    assert!(!passive.owns_workspace());
    let (app_tx, _) = test_channels();
    passive.start_onboarding_from_settings();
    {
        let onboarding = passive.onboarding.as_mut().unwrap();
        assert_eq!(onboarding.automation, OnboardingAutomationChoice::Auto);
        onboarding.test_commands = vec![vec!["echo".to_owned(), "ok".to_owned()]];
    }

    passive.skip_onboarding();
    assert!(passive.onboarding.is_some());
    assert_passive_error(&passive);
    assert!(!tui_config_path(&root).exists());

    passive.error_message = None;
    passive.apply_onboarding_with_adapters(&app_tx, HarnessAdapterMap::new());
    assert!(!passive.onboarding.as_ref().unwrap().test_run_pending);
    assert_passive_error(&passive);
    assert!(!crate::harness_config::config_path(&root).exists());
    assert!(
        !crate::codex_trust::trust_path_for_repo(&root)
            .unwrap()
            .exists()
    );

    passive.error_message = None;
    {
        let onboarding = passive.onboarding.as_mut().unwrap();
        onboarding.test_run_pending = true;
        onboarding.test_run_request_id = 9;
        onboarding.test_run_phase = Some(OnboardingTestRunPhase::InitialTests);
    }
    passive.handle_onboarding_test_run_finished(
        9,
        OnboardingTestRunOutcome {
            phase: OnboardingTestRunPhase::InitialTests,
            commands: vec![vec!["echo".to_owned(), "ok".to_owned()]],
            result: Some(RunTestsResult {
                passed: true,
                summary: "passed".to_owned(),
                commands: Vec::new(),
            }),
            initial_result: None,
            error: None,
        },
    );

    assert!(passive.onboarding.is_some());
    assert!(!crate::harness_config::config_path(&root).exists());
    assert!(!tui_config_path(&root).exists());
    assert!(
        !crate::codex_trust::trust_path_for_repo(&root)
            .unwrap()
            .exists()
    );
    assert_passive_error(&passive);
}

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
    // Reset restores the xHigh default in the wizard only.
    app.handle_onboarding_key(key(KeyCode::Char(' ')), &tx)
        .unwrap();
    assert_eq!(
        app.onboarding.as_ref().unwrap().subtasks,
        RefactorMinimum::XHigh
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
fn onboarding_subtasks_threshold_defaults_rerun_and_cancellation() {
    use crate::harness_config::RefactorMinimum;

    // No saved configuration: the wizard draft starts at the xHigh default.
    let (_temp, root) = temp_root();
    let app = TuiApp::new(root.clone()).unwrap();
    assert_eq!(
        app.onboarding.as_ref().unwrap().subtasks,
        RefactorMinimum::XHigh
    );

    // Rerunning from Settings initializes from the loaded configuration.
    let (_temp2, root2) = temp_root();
    write_forgra_config(&root2, r#"{"subtasks":{"minimum_difficulty":"disabled"}}"#);
    let mut settings_app = test_app(root2.clone());
    settings_app.start_onboarding_from_settings();
    assert_eq!(
        settings_app.onboarding.as_ref().unwrap().subtasks,
        RefactorMinimum::Disabled
    );

    // Cancelling (Esc skip) discards wizard edits and leaves the saved
    // subtasks threshold untouched.
    let config_path = crate::harness_config::config_path(&root2);
    let before = fs::read(&config_path).unwrap();
    let (tx, _rx) = mpsc::unbounded_channel();
    settings_app.onboarding.as_mut().unwrap().subtasks = RefactorMinimum::Low;
    settings_app
        .handle_onboarding_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), &tx)
        .unwrap();
    assert!(settings_app.onboarding.is_none());
    assert_eq!(fs::read(&config_path).unwrap(), before);
    assert_eq!(
        crate::harness_config::load_validated_forgra_config(&root2)
            .unwrap()
            .subtasks
            .minimum_difficulty,
        RefactorMinimum::Disabled
    );
}

#[tokio::test]
async fn onboarding_subtasks_threshold_persistence_rolls_back_and_retries() {
    use crate::harness_config::RefactorMinimum;

    let (_temp, root) = temp_root();
    write_forgra_config(
        &root,
        r#"{"subtasks":{"minimum_difficulty":"medium"},"replan":{"minimum_difficulty":"low"}}"#,
    );
    let mut app = TuiApp::new(root.clone()).unwrap();
    let (app_tx, mut app_rx) = mpsc::unbounded_channel();
    app.handle_tui_message(TuiMessage::DoctorFinished(onboarding_doctor_report(
        HarnessKind::Antigravity,
        true,
    )));
    app.model_catalog = onboarding_setup_test_catalog(HarnessKind::Antigravity);
    {
        let wizard = app.onboarding.as_mut().unwrap();
        assert_eq!(wizard.subtasks, RefactorMinimum::Medium);
        wizard.subtasks = RefactorMinimum::Disabled;
        // The test script passes, but on its first run it corrupts the TUI
        // config. That deterministically fails persistence after the Forgra
        // config write, exercising transaction rollback; the marker file
        // leaves the retry's run untouched.
        wizard.test_commands = vec![write_onboarding_test_script(
            &root,
            "onboarding-subtasks-rollback",
            "@echo off\nif exist \".forgra\\subtasks-corrupt-done\" exit /b 0\necho done > \".forgra\\subtasks-corrupt-done\"\necho { > \".forgra\\tui.json\"\nexit /b 0\n",
            "if [ -f .forgra/subtasks-corrupt-done ]; then exit 0; fi\necho done > .forgra/subtasks-corrupt-done\nprintf '{' > .forgra/tui.json\nexit 0\n",
        )];
    }
    let config_path = crate::harness_config::config_path(&root);
    let before = fs::read(&config_path).unwrap();

    // The corrupted TUI config fails the transaction after the Forgra config
    // write; rollback restores the previous subtasks value and keeps the
    // wizard open without publishing the new cached value.
    app.apply_onboarding_with_adapters(&app_tx, HarnessAdapterMap::new());
    receive_and_handle_onboarding_test_run_finished(&mut app, &mut app_rx).await;
    assert!(app.onboarding.is_some(), "{:?}", app.error_message);
    assert!(app.error_message.is_some());
    assert_eq!(fs::read(&config_path).unwrap(), before);
    assert_eq!(
        app.forgra_config.subtasks.minimum_difficulty,
        RefactorMinimum::Medium
    );

    // Fixing the TUI config and retrying persists only the new threshold.
    write_tui_config(&root, "{}");
    app.error_message = None;
    app.apply_onboarding_with_adapters(&app_tx, HarnessAdapterMap::new());
    receive_and_handle_onboarding_test_run_finished(&mut app, &mut app_rx).await;
    assert!(app.onboarding.is_none(), "{:?}", app.error_message);
    let saved = crate::harness_config::load_validated_forgra_config(&root).unwrap();
    assert_eq!(saved.subtasks.minimum_difficulty, RefactorMinimum::Disabled);
    assert_eq!(saved.replan.minimum_difficulty, RefactorMinimum::Low);
    assert_eq!(saved.refactor.minimum_difficulty, RefactorMinimum::High);
    assert_eq!(
        app.forgra_config.subtasks.minimum_difficulty,
        RefactorMinimum::Disabled
    );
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

    assert_eq!(
        app.onboarding.as_ref().unwrap().automation,
        OnboardingAutomationChoice::Auto
    );

    app.skip_onboarding();

    assert!(app.onboarding.is_none());
    let value: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(tui_config_path(&root)).unwrap()).unwrap();
    assert_eq!(value["onboarding"]["completed_version"], 1);
    assert_eq!(value["onboarding"]["skipped"], true);
}

#[test]
fn onboarding_full_access_is_only_a_draft_on_open_and_skip() {
    let (_temp, root) = temp_git_root();
    let workflow = crate::workflows::PLAN_IMPLEMENT_REVIEW_WORKFLOW_ID;
    write_tui_config(
        &root,
        &json!({
            "git": {"remote_push_after_task_delivery": false},
            "workflow_overrides": {workflow: {"plan": {"automation": "manual"}}}
        })
        .to_string(),
    );
    let mut app = TuiApp::new(root.clone()).unwrap();
    let mut report = onboarding_doctor_report(HarnessKind::Codex, true);
    for harness in [HarnessKind::OpenCode, HarnessKind::Muse] {
        report
            .harnesses
            .extend(onboarding_doctor_report(harness, true).harnesses);
    }
    app.handle_tui_message(TuiMessage::DoctorFinished(report));
    let trust = [HarnessKind::Codex, HarnessKind::OpenCode, HarnessKind::Muse]
        .map(|harness| crate::trust_store::trust_path(&root, harness).unwrap());
    let unchanged = |app: &TuiApp| {
        let (config, warning) = load_tui_config(&root);
        assert_eq!(warning, None);
        assert_eq!(
            config.workflow_overrides[workflow]["plan"].automation,
            Some(StepAutomationMode::Manual)
        );
        assert_eq!(
            app.live_automation.borrow()[workflow]["plan"],
            StepAutomationMode::Manual
        );
        assert!(!config.git.remote_push_after_task_delivery);
        assert!(!app.remote_push_after_task_delivery);
        assert!(!crate::harness_config::config_path(&root).exists());
        assert!(trust.iter().all(|path| !path.exists()));
    };
    for rerun in [false, true] {
        if rerun {
            app.start_onboarding_from_settings();
        }
        assert_eq!(
            app.onboarding.as_ref().unwrap().automation,
            OnboardingAutomationChoice::Auto
        );
        unchanged(&app);
        app.skip_onboarding();
        assert!(app.onboarding.is_none());
        unchanged(&app);
    }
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
            assert!(text.contains("16 roles."), "{text}");
            assert!(
                !text.contains("Customized Explain settings stay unchanged"),
                "{text}"
            );
            assert!(
                !text
                    .lines()
                    .any(|line| line.contains("Applying onboarding") && line.contains("16 roles."))
            );
        }
    }
}

#[tokio::test]
async fn onboarding_antigravity_apply_saves_exact_roles_with_incomplete_catalog() {
    let (_temp, root) = temp_root();
    let mut app = TuiApp::new(root.clone()).unwrap();
    let (app_tx, mut app_rx) = mpsc::unbounded_channel();
    app.handle_tui_message(TuiMessage::DoctorFinished(onboarding_doctor_report(
        HarnessKind::Antigravity,
        true,
    )));
    app.model_catalog = onboarding_setup_test_catalog(HarnessKind::Antigravity);
    app.onboarding.as_mut().unwrap().test_commands = vec![passing_onboarding_test_command(
        &root,
        "onboarding-antigravity",
    )];
    app.apply_onboarding_with_adapters(&app_tx, HarnessAdapterMap::new());
    receive_and_handle_onboarding_test_run_finished(&mut app, &mut app_rx).await;
    assert!(app.onboarding.is_none());
    let config = crate::harness_config::load_validated_forgra_config(&root).unwrap();
    for (role, model, effort) in [
        (HarnessRole::Git, "Gemini Helium", "Medium"),
        (HarnessRole::ConflictResolution, "Gemini Neon", "XHigh"),
        (HarnessRole::WorkflowAsk, "Gemini Helium", "High"),
        (HarnessRole::Explain, "Gemini Helium", "High"),
        (HarnessRole::WorkflowPlan, "Gemini Neon", "XHigh"),
        (HarnessRole::Classification, "Gemini Neon", "XHigh"),
        (HarnessRole::Replan, "Gemini Neon", "XHigh"),
        (HarnessRole::Refactor, "Gemini Neon", "XHigh"),
        (HarnessRole::ImplementXHigh, "Gemini Neon", "XHigh"),
        (HarnessRole::ImplementHigh, "Gemini Hydrogen", "High"),
        (HarnessRole::ImplementMedium, "Gemini Helium", "High"),
        (HarnessRole::ImplementLow, "Gemini Helium", "Medium"),
        (HarnessRole::ReviewXHigh, "Gemini Neon", "XHigh"),
        (HarnessRole::ReviewHigh, "Gemini Hydrogen", "High"),
        (HarnessRole::ReviewMedium, "Gemini Helium", "High"),
        (HarnessRole::ReviewLow, "Gemini Helium", "Medium"),
    ] {
        let profile = crate::harness_config::profile_for_role(&config, role).unwrap();
        assert_eq!(profile.harness, HarnessKind::Antigravity);
        assert_eq!(profile.model.as_deref(), Some(model));
        assert_eq!(profile.effort.as_deref(), Some(effort));
    }
    let explain = crate::harness_config::profile_for_role(&config, HarnessRole::Explain).unwrap();
    assert!(explain.approval_policy.is_none());
    assert!(explain.opencode_agent.is_none());
    assert!(explain.codex_service_tier.is_none());
    assert!(explain.codex_sandbox.is_none());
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

#[tokio::test]
async fn onboarding_rerun_resets_harness_choices_and_skip_preserves_saved_config() {
    let (_temp, root) = temp_root();
    let mut app = TuiApp::new(root.clone()).unwrap();
    let (app_tx, mut app_rx) = mpsc::unbounded_channel();
    app.handle_tui_message(TuiMessage::DoctorFinished(onboarding_harness_report(
        true, true,
    )));
    app.onboarding.as_mut().unwrap().setup_focus = OnboardingSetupFocus::Harnesses;
    app.handle_onboarding_key(
        KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE),
        &app_tx,
    )
    .unwrap();
    let wizard = app.onboarding.as_mut().unwrap();
    assert_eq!(wizard.primary_harness, Some(HarnessKind::Antigravity));
    assert_eq!(wizard.automation, OnboardingAutomationChoice::Auto);
    wizard.test_commands.clear();
    app.apply_onboarding_with_adapters(&app_tx, HarnessAdapterMap::new());
    receive_and_handle_onboarding_test_run_finished(&mut app, &mut app_rx).await;
    assert!(app.onboarding.is_none());
    let path = crate::harness_config::config_path(&root);
    let saved = fs::read(&path).unwrap();
    let config: serde_json::Value = serde_json::from_slice(&saved).unwrap();
    assert_eq!(config["harnesses"]["enabled"], json!(["antigravity"]));

    app.start_onboarding_from_settings();
    let wizard = app.onboarding.as_ref().unwrap();
    assert_eq!(wizard.automation, OnboardingAutomationChoice::Auto);
    assert_eq!(wizard.primary_harness, Some(HarnessKind::Codex));
    assert!(wizard.harnesses.iter().all(|choice| {
        choice.enabled
            || (matches!(
                choice.harness,
                HarnessKind::OpenCode
                    | HarnessKind::Muse
                    | HarnessKind::Claude
                    | HarnessKind::Copilot
            ) && !choice.available)
    }));
    app.onboarding.as_mut().unwrap().primary_harness = Some(HarnessKind::Antigravity);
    app.onboarding.as_mut().unwrap().automation = OnboardingAutomationChoice::Manual;
    app.skip_onboarding();
    assert!(app.onboarding.is_none());
    assert_eq!(fs::read(path).unwrap(), saved);
    let config = load_tui_config(&root).0;
    for step in ["plan", "replan"] {
        assert_eq!(
            config.workflow_overrides["plan_implement_review"][step].automation,
            Some(StepAutomationMode::Automatic)
        );
        assert_eq!(
            app.live_automation.borrow()["plan_implement_review"][step],
            StepAutomationMode::Automatic
        );
    }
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
    check(&[Tab, Right], "Skip automatic subtasks.");
    check(&[Right], "Split all scored Auto Plans.");
    for threshold in ["4+", "7+", "9+"] {
        check(
            &[Right],
            &format!("Split scored Auto Plans rated {threshold}."),
        );
    }
    check(&[Tab, Right], "Run Refactor on plans rated 9+.");
    check(&[Right], "Skip Refactor.");
    check(&[Right], "Run Refactor on all plans.");
    check(&[Right], "Run Refactor on plans rated 4+.");
    check(&[Char(' ')], "Run Refactor on plans rated 7+.");
}

#[test]
fn onboarding_tasks_layout_and_mouse_targets_without_io() {
    use OnboardingSetupFocus::*;

    let options = [
        (
            MaxActive,
            "Max active tasks",
            "Use half the CPUs, rounded down (min 1).",
        ),
        (
            Review,
            "Minimum review impact",
            "Block on Medium or High findings.",
        ),
        (
            Effort,
            "Review rework effort",
            "Raise effort as findings warrant.",
        ),
        (
            Subtasks,
            "Minimum auto-subtask difficulty",
            "Split scored Auto Plans rated 9+.",
        ),
        (
            Refactor,
            "Minimum refactor difficulty",
            "Run Refactor on plans rated 7+.",
        ),
    ];
    for (mode, pointer, minus, left, right) in [
        (IconMode::Ascii, ">", "[-]", "[<]", "[>]"),
        (IconMode::Unicode, "›", "[−]", "[‹]", "[›]"),
    ] {
        let (_temp, root) = temp_root();
        let mut app = TuiApp::new(root).unwrap();
        app.icon_mode = mode;
        app.handle_tui_message(TuiMessage::DoctorFinished(onboarding_harness_report(
            true, false,
        )));
        app.onboarding
            .as_mut()
            .unwrap()
            .set_step(OnboardingStep::Tasks);
        let _guard = super::super::guarded_fs::forbid_io();
        let check_targets = |app: &TuiApp, buffer: &Buffer| {
            let body = onboarding_body_hit(app).body_area;
            for (i, (focus, ..)) in options.into_iter().enumerate() {
                let (prev, next) = if focus == MaxActive {
                    (minus, "[+]")
                } else {
                    (left, right)
                };
                for (key, label) in [
                    (KeyCode::Left, prev),
                    (KeyCode::Right, next),
                    (KeyCode::Char(' '), "[Reset]"),
                ] {
                    let action = OnboardingAction::Setting(focus, key);
                    let (rect, _) = app
                        .layout
                        .onboarding_actions
                        .iter()
                        .find(|(_, a)| *a == action)
                        .unwrap_or_else(|| panic!("missing {action:?} in {body:?}"));
                    assert_eq!(rect.y, body.y + 3 * i as u16 + 1);
                    assert_eq!(buffer_area_text(buffer, *rect), label);
                }
            }
        };
        for _ in 0..2 {
            let buffer = render_to_buffer(&mut app, 80, 24);
            check_targets(&app, &buffer);
            let hit = onboarding_body_hit(&app);
            assert_eq!(hit.max_scroll, 0);
            let body = hit.body_area;
            let row = |y| buffer_row_text(&buffer, y, body.x, body.width);
            assert!(body.height >= 14);
            for (i, (focus, name, description)) in options.into_iter().enumerate() {
                let y = body.y + 3 * i as u16;
                assert_eq!(row(y).trim_end(), format!("  {name:<33}{description}"));
                let label = &buffer[(body.x + 2, y)];
                assert!(label.modifier.contains(Modifier::BOLD));
                assert_eq!(label.fg, app.palette.text);
                assert_ne!(label.bg, app.palette.selection_bg);
                let hint = &buffer[(body.x + 35, y)];
                assert_eq!(hint.fg, app.palette.muted);
                assert!(!hint.modifier.contains(Modifier::BOLD));
                let selected = focus == MaxActive;
                assert_eq!(row(y + 1).starts_with(pointer), selected);
                assert_eq!(
                    buffer[(body.right() - 1, y + 1)].bg == app.palette.selection_bg,
                    selected
                );
                if i > 0 {
                    assert!(row(y - 1).trim().is_empty());
                }
            }
            assert!((body.y + 14..body.bottom()).all(|y| row(y).trim().is_empty()));
        }

        // Even the longest effort label must leave room for all three buttons.
        app.onboarding.as_mut().unwrap().effort =
            crate::harness_config::ReviewReworkEffort::AlwaysHigher;
        for (width, first, impact, subtasks) in [
            (
                72,
                "Max active tasks  Use half the CPUs, rounded down (min 1).",
                "Minimum review impact  Block on Medium or High findings.",
                "Minimum auto-subtask difficulty  Split scored Auto Plans rated 9+.",
            ),
            (
                52,
                "Tasks  Use half the CPUs, rounded down (min 1).",
                "Impact  Block on Medium or High findings.",
                "Subtasks  Split scored Auto Plans rated 9+.",
            ),
            (
                46,
                "Tasks",
                "Impact  Block on Medium or High findings.",
                "Subtasks",
            ),
            (35, "Tasks", "Impact", "Subtasks"),
            (34, "Tasks", "Impact", "Subtasks"),
            (33, "Tasks", "Impact", "Subtasks"),
            (32, "Tasks", "Impact", "Subtasks"),
            (30, "Tasks", "Impact", "Subtasks"),
        ] {
            let buffer = render_to_buffer(&mut app, width, 24);
            let body = onboarding_body_hit(&app).body_area;
            for (offset, expected) in [(0, first), (3, impact), (9, subtasks)] {
                let row = buffer_row_text(&buffer, body.y + offset, body.x, body.width);
                assert_eq!(row.trim(), expected, "width {width}");
            }
            let text = buffer_area_text(&buffer, body);
            assert!(text.contains("Always higher"), "{text}");
            assert_eq!(text.matches("[Reset]").count(), 5, "{text}");
            check_targets(&app, &buffer);
        }

        // Below the minimum width, never show a fragment of an inactive button.
        for (width, suffix) in [(29, right), (22, "Always higher")] {
            let buffer = render_to_buffer(&mut app, width, 24);
            let body = onboarding_body_hit(&app).body_area;
            let row = buffer_row_text(&buffer, body.y + 7, body.x, body.width);
            assert!(row.trim_end().ends_with(suffix), "{row}");
        }
    }
}

#[test]
fn onboarding_tasks_scroll_whole_option_or_prioritize_controls_without_io() {
    for mode in [IconMode::Ascii, IconMode::Unicode] {
        let (_temp, root) = temp_root();
        let mut app = TuiApp::new(root).unwrap();
        app.icon_mode = mode;
        app.handle_tui_message(TuiMessage::DoctorFinished(onboarding_harness_report(
            true, false,
        )));
        app.onboarding
            .as_mut()
            .unwrap()
            .set_step(OnboardingStep::Tasks);
        let (tx, _rx) = mpsc::unbounded_channel();
        let _guard = super::super::guarded_fs::forbid_io();
        for (key, name, value) in [
            (KeyCode::BackTab, "Minimum refactor difficulty", "7+"),
            (KeyCode::BackTab, "Minimum auto-subtask difficulty", "9+"),
            (KeyCode::Tab, "Minimum refactor difficulty", "7+"),
            (KeyCode::Tab, "Max active tasks", "(auto)"),
        ] {
            app.handle_onboarding_key(KeyEvent::new(key, KeyModifiers::NONE), &tx)
                .unwrap();
            for height in [6, 5, 5, 6] {
                let buffer = render_to_buffer(&mut app, 80, height);
                let body = onboarding_body_hit(&app).body_area;
                assert_eq!(body.height, height - 4);
                let text = buffer_area_text(&buffer, body);
                assert_eq!(text.contains(name), body.height == 2, "{text}");
                let controls = text.lines().last().unwrap();
                assert!(
                    controls.contains(value) && controls.contains("[Reset]"),
                    "{text}"
                );
                assert_eq!(
                    buffer[(body.x, body.bottom() - 1)].bg,
                    app.palette.selection_bg
                );
            }
        }
    }
}

#[test]
fn onboarding_setup_reveals_focus_on_short_terminals_without_io() {
    for height in [15, 11] {
        let (_temp, root) = temp_root();
        let mut app = TuiApp::new(root).unwrap();
        app.icon_mode = IconMode::Ascii;
        app.handle_tui_message(TuiMessage::DoctorFinished(onboarding_harness_report(
            true, true,
        )));
        let (tx, _rx) = mpsc::unbounded_channel();
        let _guard = super::super::guarded_fs::forbid_io();
        for (key, expected) in [
            (KeyCode::Tab, "Codex"),
            (KeyCode::Down, "Antigravity"),
            (KeyCode::Char('3'), "Balance"),
            (KeyCode::Char('4'), "Max active tasks"),
            (KeyCode::Tab, "Minimum review impact"),
            (KeyCode::Tab, "Review rework effort"),
            (KeyCode::BackTab, "Minimum review impact"),
            (KeyCode::BackTab, "Max active tasks"),
            (KeyCode::Char('3'), "Balance"),
            (KeyCode::Char('1'), "Antigravity"),
            (KeyCode::Up, "Codex"),
        ] {
            app.handle_onboarding_key(KeyEvent::new(key, KeyModifiers::NONE), &tx)
                .unwrap();
            for _ in 0..2 {
                let buffer = render_to_buffer(&mut app, 72, height);
                let body = onboarding_body_hit(&app).body_area;
                if height == 11 {
                    assert!(body.height >= 1);
                }
                assert!(
                    (body.y..body.bottom()).any(|y| {
                        buffer_row_text(&buffer, y, body.x, body.width).contains(expected)
                    }),
                    "expected {expected} after {key:?}\n{}",
                    buffer_to_text(&buffer)
                );
            }
        }
    }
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
        for step in [Harnesses, Automation, Models, Tasks, Tests] {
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
        config_trust_warnings: Vec::new(),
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
fn onboarding_plan_difficulty_profiles_cold_and_warm_render_without_io() {
    for mode in [IconMode::Ascii, IconMode::Unicode] {
        let (_temp, root) = temp_root();
        let mut app = TuiApp::new(root).unwrap();
        app.icon_mode = mode;
        app.handle_tui_message(TuiMessage::DoctorFinished(onboarding_doctor_report(
            HarnessKind::Antigravity,
            true,
        )));
        let _guard = super::super::guarded_fs::forbid_io();
        for _ in 0..2 {
            let wide = onboarding_setup_body_lines(&mut app, 120, 90).join("\n");
            assert!(wide.contains("Plan difficulty profiles"), "{wide}");
            assert!(
                wide.contains("Difficulty  Implement          Review"),
                "{wide}"
            );
            assert!(wide.contains("Helium   / Medium"), "{wide}");
            let narrow = onboarding_setup_body_lines(&mut app, 40, 140).join("\n");
            assert!(narrow.contains("Plan difficulty profiles"), "{narrow}");
            assert!(
                narrow.contains("Difficulty") && narrow.contains("Review"),
                "{narrow}"
            );
            let small = onboarding_setup_body_lines(&mut app, 24, 32).join("\n");
            assert!(!small.trim().is_empty(), "{small}");
        }
    }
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
    let cases = [
        (
            HarnessKind::Codex,
            Quality,
            [
                "  Role                 Model / Effort",
                "  Git                  Astra 6.3 / medium",
                "  Conflict resolution  Astra 6.3 / high",
                "  Ask                  Astra 6.3 / medium",
                "  Explain              Astra 6.3 / medium",
                "  Plan                 Astra 6.3 / high",
            ],
        ),
        (
            HarnessKind::Codex,
            Balance,
            [
                "  Role                 Model / Effort",
                "  Git                  Astra 6.3 / low",
                "  Conflict resolution  Astra 6.3 / high",
                "  Ask                  Astra 6.3 / low",
                "  Explain              Astra 6.3 / low",
                "  Plan                 Astra 6.3 / high",
            ],
        ),
        (
            HarnessKind::Codex,
            Cheap,
            [
                "  Role                 Model / Effort",
                "  Git                  Luna 6    / high",
                "  Conflict resolution  Astra 6.3 / low",
                "  Ask                  Luna 6    / high",
                "  Explain              Luna 6    / high",
                "  Plan                 Astra 6.3 / low",
            ],
        ),
        (
            HarnessKind::Antigravity,
            Quality,
            [
                "  Role                 Model / Effort",
                "  Git                  Helium   / High",
                "  Conflict resolution  Neon     / XHigh",
                "  Ask                  Hydrogen / High",
                "  Explain              Hydrogen / High",
                "  Plan                 Neon     / XHigh",
            ],
        ),
        (
            HarnessKind::Antigravity,
            Balance,
            [
                "  Role                 Model / Effort",
                "  Git                  Helium / Medium",
                "  Conflict resolution  Neon   / XHigh",
                "  Ask                  Helium / High",
                "  Explain              Helium / High",
                "  Plan                 Neon   / XHigh",
            ],
        ),
        (
            HarnessKind::Antigravity,
            Cheap,
            [
                "  Role                 Model / Effort",
                "  Git                  Helium   / Low",
                "  Conflict resolution  Hydrogen / High",
                "  Ask                  Helium   / Medium",
                "  Explain              Helium   / Medium",
                "  Plan                 Hydrogen / High",
            ],
        ),
        (
            HarnessKind::OpenCode,
            Quality,
            [
                "  Role                 Model / Effort",
                "  Git                  deepseek-v4.1-flash / max",
                "  Conflict resolution  deepseek-v4.1-flash / max",
                "  Ask                  deepseek-v4.1-flash / max",
                "  Explain              deepseek-v4.1-flash / max",
                "  Plan                 deepseek-v4.1-flash / max",
            ],
        ),
        (
            HarnessKind::OpenCode,
            Balance,
            [
                "  Role                 Model / Effort",
                "  Git                  deepseek-v4.1-flash / high",
                "  Conflict resolution  deepseek-v4.1-flash / max",
                "  Ask                  deepseek-v4.1-flash / high",
                "  Explain              deepseek-v4.1-flash / high",
                "  Plan                 deepseek-v4.1-flash / max",
            ],
        ),
        (
            HarnessKind::OpenCode,
            Cheap,
            [
                "  Role                 Model / Effort",
                "  Git                  deepseek-v4.1-flash / low",
                "  Conflict resolution  deepseek-v4.1-flash / high",
                "  Ask                  deepseek-v4.1-flash / low",
                "  Explain              deepseek-v4.1-flash / low",
                "  Plan                 deepseek-v4.1-flash / high",
            ],
        ),
    ];
    for (primary, preset, expected) in cases {
        {
            let wizard = app.onboarding.as_mut().unwrap();
            wizard.primary_harness = Some(primary);
            wizard.model_preset = preset;
        }
        let lines = onboarding_setup_body_lines(&mut app, 140, 160);
        let heading = lines
            .iter()
            .position(|line| line.trim() == "Role profiles")
            .unwrap_or_else(|| panic!("{lines:#?}"));
        assert_eq!(&lines[heading + 1..heading + 7], &expected, "{lines:#?}");
        assert_eq!(onboarding_popup_width(&app), 100, "{primary:?} {preset:?}");
        let body = onboarding_body_hit(&app).body_area;
        let table_top = body.y + heading as u16 + 1;
        let table_bottom = table_top + expected.len() as u16;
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

    // Rule 1: the usual 100-column dialog still fits the role table.
    let wide = onboarding_setup_body_lines(&mut app, 140, 160);
    assert_eq!(onboarding_popup_width(&app), 100);
    assert_eq!(
        onboarding_role_profiles_lines(&wide),
        [
            "  Role                 Model / Effort",
            "  Git                  deepseek-v4.1-flash / high",
            "  Conflict resolution  deepseek-v4.1-flash / max",
            "  Ask                  deepseek-v4.1-flash / high",
            "  Explain              deepseek-v4.1-flash / high",
            "  Plan                 deepseek-v4.1-flash / max",
            "  Classification       deepseek-v4.1-flash / max",
            "  Replan               deepseek-v4.1-flash / max",
            "  Refactor             deepseek-v4.1-flash / max",
        ]
    );

    // Rule 2: effort moves below the model, keeping the full role column.
    let effort_below = onboarding_setup_body_lines(&mut app, 44, 160);
    assert_eq!(onboarding_body_hit(&app).body_area.width, 42);
    let table = onboarding_role_profiles_lines(&effort_below);
    assert_eq!(
        table,
        [
            "  Role                 Model / Effort",
            "  Git                  deepseek-v4.1-flash",
            "                       high",
            "  Conflict resolution  deepseek-v4.1-flash",
            "                       max",
            "  Ask                  deepseek-v4.1-flash",
            "                       high",
            "  Explain              deepseek-v4.1-flash",
            "                       high",
            "  Plan                 deepseek-v4.1-flash",
            "                       max",
            "  Classification       deepseek-v4.1-flash",
            "                       max",
            "  Replan               deepseek-v4.1-flash",
            "                       max",
            "  Refactor             deepseek-v4.1-flash",
            "                       max",
        ]
    );
    assert!(!table[1..].iter().any(|line| line.contains(" / ")));

    // A one-cell wider body keeps the inline slash alignment.
    let inline = onboarding_setup_body_lines(&mut app, 52, 160);
    assert_eq!(onboarding_body_hit(&app).body_area.width, 50);
    assert_eq!(
        onboarding_role_profiles_lines(&inline),
        [
            "  Role                 Model / Effort",
            "  Git                  deepseek-v4.1-flash / high",
            "  Conflict resolution  deepseek-v4.1-flash / max",
            "  Ask                  deepseek-v4.1-flash / high",
            "  Explain              deepseek-v4.1-flash / high",
            "  Plan                 deepseek-v4.1-flash / max",
            "  Classification       deepseek-v4.1-flash / max",
            "  Replan               deepseek-v4.1-flash / max",
            "  Refactor             deepseek-v4.1-flash / max",
        ]
    );

    // Rule 3: at 40 columns, Conflict resolution wraps at its space so every
    // model name remains complete.
    let forty = onboarding_setup_body_lines(&mut app, 40, 160);
    assert_eq!(onboarding_body_hit(&app).body_area.width, 38);
    let table = onboarding_role_profiles_lines(&forty);
    assert_eq!(
        table,
        [
            "  Role            Model / Effort",
            "  Git             deepseek-v4.1-flash",
            "                  high",
            "  Conflict        deepseek-v4.1-flash",
            "  resolution      max",
            "  Ask             deepseek-v4.1-flash",
            "                  high",
            "  Explain         deepseek-v4.1-flash",
            "                  high",
            "  Plan            deepseek-v4.1-flash",
            "                  max",
            "  Classification  deepseek-v4.1-flash",
            "                  max",
            "  Replan          deepseek-v4.1-flash",
            "                  max",
            "  Refactor        deepseek-v4.1-flash",
            "                  max",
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
    let wrapped = onboarding_setup_body_lines(&mut app, 34, 160);
    assert_eq!(onboarding_body_hit(&app).body_area.width, 32);
    let table = onboarding_role_profiles_lines(&wrapped);
    assert_eq!(
        table,
        [
            "  Role            Model / Effort",
            "  Git             deepseek-v4.1-",
            "                  flash",
            "                  high",
            "  Conflict        deepseek-v4.1-",
            "  resolution      flash",
            "                  max",
            "  Ask             deepseek-v4.1-",
            "                  flash",
            "                  high",
            "  Explain         deepseek-v4.1-",
            "                  flash",
            "                  high",
            "  Plan            deepseek-v4.1-",
            "                  flash",
            "                  max",
            "  Classification  deepseek-v4.1-",
            "                  flash",
            "                  max",
            "  Replan          deepseek-v4.1-",
            "                  flash",
            "                  max",
            "  Refactor        deepseek-v4.1-",
            "                  flash",
            "                  max",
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
    // each role stacks above its model and effort.
    let stacked = onboarding_setup_body_lines(&mut app, 29, 160);
    assert_eq!(onboarding_body_hit(&app).body_area.width, 27);
    assert_eq!(
        onboarding_role_profiles_lines(&stacked),
        [
            "  Git",
            "    deepseek-v4.1-flash",
            "    high",
            "  Conflict resolution",
            "    deepseek-v4.1-flash",
            "    max",
            "  Ask",
            "    deepseek-v4.1-flash",
            "    high",
            "  Explain",
            "    deepseek-v4.1-flash",
            "    high",
            "  Plan",
            "    deepseek-v4.1-flash",
            "    max",
            "  Classification",
            "    deepseek-v4.1-flash",
            "    max",
            "  Replan",
            "    deepseek-v4.1-flash",
            "    max",
            "  Refactor",
            "    deepseek-v4.1-flash",
            "    max",
        ]
    );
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
fn onboarding_role_profiles_cold_and_warm_render_without_io() {
    for mode in [IconMode::Ascii, IconMode::Unicode] {
        let (_temp, root) = temp_root();
        let mut app = TuiApp::new(root).unwrap();
        app.icon_mode = mode;
        app.handle_tui_message(TuiMessage::DoctorFinished(onboarding_doctor_report(
            HarnessKind::OpenCode,
            true,
        )));
        let _guard = super::super::guarded_fs::forbid_io();
        for _ in 0..2 {
            let wide = onboarding_setup_body_lines(&mut app, 140, 160).join("\n");
            assert!(
                wide.contains("  Role                 Model / Effort"),
                "{wide}"
            );
            assert!(
                wide.contains("  Conflict resolution  deepseek-v4.1-flash / max"),
                "{wide}"
            );
            let forty = onboarding_setup_body_lines(&mut app, 40, 160).join("\n");
            assert!(
                forty.contains("  Role            Model / Effort"),
                "{forty}"
            );
            assert!(
                forty.contains("  Git             deepseek-v4.1-flash"),
                "{forty}"
            );
            assert!(
                forty.contains("  Conflict        deepseek-v4.1-flash"),
                "{forty}"
            );
            assert!(forty.contains("  resolution      max"), "{forty}");
            let small = onboarding_setup_body_lines(&mut app, 24, 32).join("\n");
            assert!(!small.trim().is_empty(), "{small}");
        }
    }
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
async fn onboarding_reopen_ignores_late_cancelled_detection_result() {
    let (_temp, root) = temp_root();
    fs::write(root.join("Cargo.toml"), "[package]\nname='demo'\n").unwrap();
    let mut app = TuiApp::new(root.clone()).unwrap();
    let (app_tx, mut app_rx) = mpsc::unbounded_channel();
    app.handle_tui_message(TuiMessage::DoctorFinished(onboarding_doctor_report(
        HarnessKind::Codex,
        true,
    )));
    let old_fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "onboarding_project_detection".to_owned(),
        vec![FakeAction::wait_until_cancelled()],
    )]));
    let mut old_adapters = HarnessAdapterMap::new();
    old_adapters.insert(HarnessKind::Codex, old_fake.clone());
    app.onboarding.as_mut().unwrap().step = OnboardingStep::Tests;

    app.start_onboarding_detection_if_needed_with_adapters(&app_tx, old_adapters);
    wait_for_fake_calls(&old_fake, 1).await;
    app.handle_tui_message(receive_tui_message(&mut app_rx).await);
    let old_request_id = app.onboarding.as_ref().unwrap().detection_request_id;

    app.handle_onboarding_key(
        KeyEvent::new(KeyCode::Char('S'), KeyModifiers::NONE),
        &app_tx,
    )
    .unwrap();
    app.skip_onboarding();
    app.start_onboarding_from_settings();
    app.onboarding.as_mut().unwrap().step = OnboardingStep::Tests;

    let new_fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "onboarding_project_detection".to_owned(),
        vec![FakeAction::wait_until_cancelled()],
    )]));
    let mut new_adapters = HarnessAdapterMap::new();
    new_adapters.insert(HarnessKind::Codex, new_fake.clone());
    app.start_onboarding_detection_if_needed_with_adapters(&app_tx, new_adapters);
    wait_for_fake_calls(&new_fake, 1).await;
    let new_request_id = app.onboarding.as_ref().unwrap().detection_request_id;

    assert_ne!(new_request_id, old_request_id);

    let old_late_message = receive_tui_message(&mut app_rx).await;
    app.handle_tui_message(old_late_message);

    {
        let onboarding = app.onboarding.as_ref().unwrap();
        assert_eq!(onboarding.detection_request_id, new_request_id);
        assert!(onboarding.detection_pending);
        assert!(onboarding.detection_warning.is_none());
    }

    app.handle_onboarding_key(
        KeyEvent::new(KeyCode::Char('S'), KeyModifiers::NONE),
        &app_tx,
    )
    .unwrap();
    app.handle_tui_message(receive_tui_message(&mut app_rx).await);
    let new_late_message = receive_tui_message(&mut app_rx).await;
    app.handle_tui_message(new_late_message);
    assert!(!app.onboarding.as_ref().unwrap().detection_pending);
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
        config_trust_warnings: Vec::new(),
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
async fn onboarding_apply_writes_roles_harnesses_tests_and_overrides_after_test_run() {
    let (_temp, root) = temp_root();
    let mut app = TuiApp::new(root.clone()).unwrap();
    let (app_tx, mut app_rx) = mpsc::unbounded_channel();
    let check = passing_onboarding_test_command(&root, "onboarding-pass");
    app.handle_tui_message(TuiMessage::DoctorFinished(onboarding_harness_report(
        true, true,
    )));
    {
        let onboarding = app.onboarding.as_mut().unwrap();
        onboarding.automation = OnboardingAutomationChoice::Manual;
        onboarding.test_commands = vec![check.clone()];
    }

    app.onboarding.as_mut().unwrap().step = OnboardingStep::Tests;
    assert!(render_to_text(&mut app, 80, 24).contains("[Enter Run tests & save]"));
    let save = app
        .layout
        .onboarding_actions
        .iter()
        .find(|(_, a)| *a == OnboardingAction::Key(KeyCode::Enter))
        .unwrap()
        .0;
    app.click_onboarding(save.x, save.y, &app_tx).unwrap();
    assert!(app.onboarding.as_ref().unwrap().test_run_pending);
    receive_and_handle_onboarding_test_run_finished(&mut app, &mut app_rx).await;

    assert!(app.onboarding.is_none());
    let forgra_config: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(crate::harness_config::config_path(&root)).unwrap(),
    )
    .unwrap();
    assert_eq!(
        forgra_config["harnesses"]["enabled"],
        json!(["codex", "antigravity"])
    );
    assert_eq!(forgra_config["roles"]["git"], "git");
    assert_eq!(
        forgra_config["roles"]["git_conflict_resolution"],
        "git_conflict_resolution"
    );
    assert!(forgra_config["roles"].get("triage").is_none());
    assert_eq!(forgra_config["roles"]["ask"], "ask");
    assert_eq!(forgra_config["roles"]["plan"], "plan");
    for info in crate::harness_config::onboarding_roles() {
        let profile_name = info.id;
        assert_eq!(forgra_config["roles"][profile_name], profile_name);
        assert_eq!(
            forgra_config["harness_profiles"][profile_name]["harness"],
            "codex"
        );
        assert_eq!(
            forgra_config["harness_profiles"][profile_name]["approval_policy"],
            if info.role.read_only_role() {
                json!(null)
            } else {
                json!("ask_user")
            }
        );
    }
    assert_eq!(forgra_config["queue"]["tests"], json!([check]));

    let tui_config: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(tui_config_path(&root)).unwrap()).unwrap();
    assert_eq!(tui_config["onboarding"]["skipped"], false);
    assert_eq!(tui_config["git"]["remote_push_after_task_delivery"], false);
    assert_eq!(
        tui_config["workflow_overrides"]["ask"]["ask"]["automation"],
        "manual"
    );
    assert_eq!(
        tui_config["workflow_overrides"]["plan_implement_review"]["plan"]["automation"],
        "manual"
    );
    assert_eq!(
        tui_config["workflow_overrides"]["plan_implement_review"]["replan"]["automation"],
        "manual"
    );
    assert_eq!(
        tui_config["workflow_overrides"]["plan_implement_review"]["tests"]["commands"],
        forgra_config["queue"]["tests"]
    );
    assert!(
        tui_config["workflow_overrides"]["plan_implement_review"]["plan"]
            .get("skill")
            .is_none()
    );
}

#[tokio::test]
async fn onboarding_apply_follow_ask_in_settings_removes_explain_and_restores_ask_inheritance() {
    let (_temp, root) = temp_root();
    init_git_repo(&root);
    let mut app = TuiApp::new(root.clone()).unwrap();
    let (app_tx, mut app_rx) = mpsc::unbounded_channel();
    let check = passing_onboarding_test_command(&root, "onboarding-follow-ask");
    app.handle_tui_message(TuiMessage::DoctorFinished(onboarding_doctor_report(
        HarnessKind::Codex,
        true,
    )));
    app.onboarding.as_mut().unwrap().test_commands = vec![check];
    app.apply_onboarding_with_adapters(&app_tx, HarnessAdapterMap::new());
    receive_and_handle_onboarding_test_run_finished(&mut app, &mut app_rx).await;
    assert!(app.onboarding.is_none(), "{:?}", app.error_message);
    let applied = crate::harness_config::load_validated_forgra_config(&root).unwrap();
    assert!(applied.roles.contains_key(&HarnessRole::Explain));
    assert_ne!(
        applied.roles[&HarnessRole::WorkflowAsk],
        applied.roles[&HarnessRole::Explain]
    );

    app.open_core_tab(MainView::Settings);
    let explain_row = settings_roles()
        .iter()
        .position(|info| info.role == HarnessRole::Explain)
        .unwrap();
    app.settings.selection = SettingsSelection::Role(explain_row);
    app.settings.selected_column = SettingsColumn::Harness;
    let selected = app
        .settings_harness_choices(HarnessRole::Explain)
        .iter()
        .position(|choice| *choice == HarnessChoice::FollowAsk)
        .unwrap();
    app.settings.popover = Some(SettingsPopover::Harness { selected });
    app.handle_settings_popover_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert_eq!(app.error_message, None);
    let saved = crate::harness_config::load_validated_forgra_config(&root).unwrap();
    assert!(!saved.roles.contains_key(&HarnessRole::Explain));
    let ask = app.effective_role_profile(HarnessRole::WorkflowAsk);
    let explain = app.effective_role_profile(HarnessRole::Explain);
    assert_eq!(explain.harness, ask.harness);
    assert_eq!(explain.model, ask.model);
    assert_eq!(explain.effort, ask.effort);
    assert!(explain.approval_policy.is_none());
}

#[tokio::test]
async fn onboarding_apply_leaves_installed_grill_me_unselected() {
    let (_temp, root) = temp_git_root();
    write_test_skill(&root, "grill-me");
    let mut app = TuiApp::new(root.clone()).unwrap();
    let (app_tx, mut app_rx) = mpsc::unbounded_channel();
    let check = passing_onboarding_test_command(&root, "onboarding-grill-me-skill");
    app.handle_tui_message(TuiMessage::DoctorFinished(onboarding_doctor_report(
        HarnessKind::Codex,
        true,
    )));
    app.onboarding.as_mut().unwrap().test_commands = vec![check];

    app.apply_onboarding_with_adapters(&app_tx, HarnessAdapterMap::new());
    receive_and_handle_onboarding_test_run_finished(&mut app, &mut app_rx).await;

    assert!(app.onboarding.is_none());
    let tui_config: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(tui_config_path(&root)).unwrap()).unwrap();
    assert!(
        tui_config["workflow_overrides"]["plan_implement_review"]["plan"]
            .get("skill")
            .is_none()
    );
}

#[tokio::test]
async fn onboarding_opencode_defaults_model_efforts_and_records_trust_and_composer_target() {
    let (_temp, root) = temp_root();
    init_git_repo(&root);
    write_forgra_config(
        &root,
        r#"{
            "harness_profiles": {
                "custom": { "harness": "opencode", "model": "acme/old-model", "effort": "low" }
            },
            "roles": { "plan": "custom" }
        }"#,
    );
    let mut app = TuiApp::new(root.clone()).unwrap();
    let (app_tx, mut app_rx) = mpsc::unbounded_channel();
    let check = passing_onboarding_test_command(&root, "onboarding-opencode-trust");
    app.handle_tui_message(TuiMessage::DoctorFinished(onboarding_doctor_report(
        HarnessKind::OpenCode,
        true,
    )));
    {
        let onboarding = app.onboarding.as_mut().unwrap();
        assert_eq!(onboarding.primary_harness, Some(HarnessKind::OpenCode));
        assert!(
            onboarding
                .harnesses
                .iter()
                .any(|choice| choice.harness == HarnessKind::OpenCode && choice.enabled)
        );
        assert_eq!(onboarding.automation, OnboardingAutomationChoice::Auto);
        onboarding.test_commands = vec![check];
    }
    {
        let _guard = super::super::guarded_fs::forbid_io();
        let text = render_to_text(&mut app, 120, 40);
        assert!(!text.contains("OpenCode model"), "{text}");
    }

    app.apply_onboarding_with_adapters(&app_tx, HarnessAdapterMap::new());
    receive_and_handle_onboarding_test_run_finished(&mut app, &mut app_rx).await;
    assert!(app.onboarding.is_none(), "{:?}", app.error_message);
    let (config, warning) = crate::harness_config::load_forgra_config(&root);
    assert_eq!(warning, None);
    for info in crate::harness_config::onboarding_roles() {
        let profile = crate::harness_config::profile_for_role(&config, info.role).unwrap();
        assert_eq!(profile.harness, HarnessKind::OpenCode);
        let (model, effort) = crate::harness_config::onboarding_selection(
            HarnessKind::OpenCode,
            crate::harness_config::ModelPreset::default(),
            info.role,
        )
        .unwrap();
        assert_eq!(profile.model.as_deref(), Some(model));
        assert_eq!(profile.effort.as_deref(), Some(effort));
        assert_eq!(
            profile.approval_policy,
            (!info.role.read_only_role()).then_some(ApprovalPolicy::FullAccess)
        );
    }
    let trust_path = crate::opencode_trust::trust_path_for_repo(&root).unwrap();
    let trust: serde_json::Value = serde_json::from_slice(&fs::read(&trust_path).unwrap()).unwrap();
    assert_eq!(trust["version"], 1);
    assert_eq!(trust["full_access"], true);
    let plan_profile =
        crate::harness_config::profile_name_for_role_or_default(&config, HarnessRole::WorkflowPlan);
    assert!(
        trust["full_access_profiles"][plan_profile].is_string(),
        "{trust}"
    );
    let explain_profile = crate::harness_config::profile_for_role(&config, HarnessRole::Explain)
        .unwrap()
        .clone();
    assert!(explain_profile.opencode_agent.is_none());
    assert!(explain_profile.approval_policy.is_none());
    assert!(explain_profile.codex_service_tier.is_none());
    let explain_name =
        crate::harness_config::profile_name_for_role_or_default(&config, HarnessRole::Explain);
    assert!(
        trust["full_access_profiles"]
            .get(&explain_name)
            .is_none_or(|value| value.is_null()),
        "{trust}"
    );
    assert_eq!(
        app.composer
            .targets
            .get(&InteractiveHarness::OpenCode)
            .and_then(|target| target.model.as_deref()),
        None
    );
    let tui: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(tui_config_path(&root)).unwrap()).unwrap();
    assert!(tui.pointer("/composer/targets/opencode/model").is_none());
    assert_eq!(
        tui["workflow_overrides"]["plan_implement_review"]["plan"]["automation"],
        "auto"
    );
    assert_eq!(
        tui["workflow_overrides"]["plan_implement_review"]["replan"]["automation"],
        "auto"
    );

    app.open_core_tab(MainView::Settings);
    let text = render_to_text(&mut app, 120, 44);
    assert!(text.contains("OpenCode"), "{text}");
    assert!(text.contains("Full Access"), "{text}");
    assert!(!text.contains("Full Access (ignored)"), "{text}");

    for primary in [HarnessKind::OpenCode, HarnessKind::Codex] {
        let target = app
            .composer
            .targets
            .entry(InteractiveHarness::OpenCode)
            .or_default();
        target.select_model_and_reset_effort(Some("acme/custom".into()));
        target.effort = Some("deep".into());
        app.start_onboarding_from_settings();
        let wizard = app.onboarding.as_mut().unwrap();
        wizard.primary_harness = Some(primary);
        for choice in &mut wizard.harnesses {
            choice.enabled = matches!(choice.harness, HarnessKind::OpenCode | HarnessKind::Codex);
            choice.available = choice.enabled;
        }
        wizard.test_commands = vec![passing_onboarding_test_command(&root, "onboarding-repeat")];
        app.apply_onboarding_with_adapters(&app_tx, HarnessAdapterMap::new());
        assert!(
            app.onboarding.as_ref().unwrap().test_run_pending,
            "{:?}",
            app.error_message
        );
        receive_and_handle_onboarding_test_run_finished(&mut app, &mut app_rx).await;
        assert!(app.onboarding.is_none(), "{:?}", app.error_message);
        let saved = &app.composer.targets[&InteractiveHarness::OpenCode];
        assert_eq!(saved.model.as_deref(), Some("acme/custom"));
        assert_eq!(saved.effort.as_deref(), Some("deep"));
    }
}

#[tokio::test]
async fn onboarding_opencode_skips_model_selection_and_uses_default_for_detection() {
    let (_temp, root) = temp_root();
    init_git_repo(&root);
    let mut app = TuiApp::new(root.clone()).unwrap();
    app.icon_mode = IconMode::Ascii;
    let (app_tx, mut app_rx) = mpsc::unbounded_channel();
    app.handle_tui_message(TuiMessage::DoctorFinished(onboarding_doctor_report(
        HarnessKind::OpenCode,
        true,
    )));
    {
        let onboarding = app.onboarding.as_mut().unwrap();
        assert_eq!(onboarding.primary_harness, Some(HarnessKind::OpenCode));
        onboarding.set_step(OnboardingStep::Harnesses);
    }
    {
        let _guard = super::super::guarded_fs::forbid_io();
        let text = render_to_text(&mut app, 120, 40);
        assert!(!text.contains("OpenCode model"), "{text}");
        app.handle_onboarding_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), &app_tx)
            .unwrap();
        app.handle_onboarding_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), &app_tx)
            .unwrap();
        assert_eq!(
            app.onboarding.as_ref().unwrap().setup_focus,
            OnboardingSetupFocus::Preset
        );
        app.handle_onboarding_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), &app_tx)
            .unwrap();
        assert_eq!(
            app.onboarding.as_ref().unwrap().setup_focus,
            OnboardingSetupFocus::MaxActive
        );
        let text = render_to_text(&mut app, 120, 40);
        assert!(text.contains("> [-]"), "{text}");
    }

    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "onboarding_project_detection".to_owned(),
        vec![FakeAction::json(json!({
            "project_type_label": "Rust",
            "commands": [["cargo", "test"]],
            "source": "fake harness",
            "rationale": "detect the default OpenCode onboarding model"
        }))],
    )]));
    let mut adapters = HarnessAdapterMap::new();
    adapters.insert(HarnessKind::OpenCode, fake.clone());
    app.onboarding.as_mut().unwrap().step = OnboardingStep::Tests;
    app.start_onboarding_detection_if_needed_with_adapters(&app_tx, adapters);
    app.handle_tui_message(receive_tui_message(&mut app_rx).await);
    let message = receive_tui_message(&mut app_rx).await;
    app.handle_tui_message(message);

    let requests = fake.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].step_id, "onboarding_project_detection");
    assert_eq!(requests[0].harness, HarnessKind::OpenCode);
    assert_eq!(requests[0].harness_role, Some(HarnessRole::WorkflowAsk));
    assert_eq!(
        requests[0].options.model.as_deref(),
        Some(crate::harness_config::DEFAULT_OPENCODE_MODEL)
    );
    assert_eq!(requests[0].options.effort.as_deref(), Some("high"));
}

#[tokio::test]
async fn onboarding_auto_codex_apply_trusts_profiles_and_refreshes_settings_approval() {
    let (_temp, root) = temp_root();
    init_git_repo(&root);
    let mut app = TuiApp::new(root.clone()).unwrap();
    let (app_tx, mut app_rx) = mpsc::unbounded_channel();
    let check = passing_onboarding_test_command(&root, "onboarding-auto-codex-trust");
    app.handle_tui_message(TuiMessage::DoctorFinished(onboarding_doctor_report(
        HarnessKind::Codex,
        true,
    )));
    {
        let onboarding = app.onboarding.as_mut().unwrap();
        assert_eq!(onboarding.automation, OnboardingAutomationChoice::Auto);
        onboarding.test_commands = vec![check];
    }

    app.apply_onboarding_with_adapters(&app_tx, HarnessAdapterMap::new());
    receive_and_handle_onboarding_test_run_finished(&mut app, &mut app_rx).await;

    assert!(app.onboarding.is_none());
    let (config, warning) = crate::harness_config::load_forgra_config(&root);
    assert_eq!(warning, None);
    let evaluation = crate::codex_trust::evaluate_codex_trust(&root, &config).unwrap();
    assert!(!evaluation.has_untrusted_dangerous_config());
    let trust_path = crate::codex_trust::trust_path_for_repo(&root).unwrap();
    let trust: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(trust_path).unwrap()).unwrap();

    app.open_core_tab(MainView::Settings);
    let text = render_to_text(&mut app, 220, 44);
    let full_access_count = text.matches("Full Access").count();
    assert_eq!(full_access_count, settings_roles().len() - 2, "{text}");
    assert!(!text.contains("(ignored)"), "{text}");

    app.settings.selected_column = SettingsColumn::Approval;
    for (row, info) in settings_roles().iter().enumerate() {
        if info.role.read_only_role() {
            assert!(trust["profiles"][info.id].is_null());
            continue;
        }
        assert!(
            trust["profiles"][info.id].is_string(),
            "missing profile trust for {}: {trust}",
            info.id
        );
        app.settings.selection = SettingsSelection::Role(row);
        app.open_settings_popover_for_column();
        let Some(SettingsPopover::Approval { selected }) = app.settings.popover else {
            panic!("missing Approval picker for {}", info.id);
        };
        assert_eq!(
            settings_approval_entries()[selected],
            ApprovalPolicy::FullAccess,
            "{}",
            info.id
        );
    }
    let explain = crate::harness_config::profile_for_role(&config, HarnessRole::Explain).unwrap();
    assert!(explain.approval_policy.is_none());
    assert!(explain.opencode_agent.is_none());
    assert!(explain.codex_service_tier.is_none());
    assert!(explain.codex_sandbox.is_none());
    assert!(config.roles.contains_key(&HarnessRole::Explain), "{trust}");
    assert!(
        trust["profiles"]
            .get("explain")
            .is_none_or(|value| value.is_null()),
        "{trust}"
    );
}

#[tokio::test]
async fn onboarding_auto_codex_rerun_clears_ignored_approval_in_settings() {
    let (_temp, root) = temp_root();
    init_git_repo(&root);
    write_forgra_config(
        &root,
        r#"{
            "harness_profiles": { "custom": { "harness": "codex", "approval_policy": "full_access" } },
            "roles": { "ask": "custom" }
        }"#,
    );
    let mut app = test_app(root);
    let (app_tx, mut app_rx) = mpsc::unbounded_channel();
    app.handle_tui_message(TuiMessage::DoctorFinished(onboarding_doctor_report(
        HarnessKind::Codex,
        true,
    )));
    app.open_core_tab(MainView::Settings);
    let text = render_to_text(&mut app, 120, 44);
    assert!(text.contains("Full Access (ignored)"), "{text}");

    app.start_onboarding_from_settings();
    let onboarding = app.onboarding.as_mut().unwrap();
    assert_eq!(onboarding.automation, OnboardingAutomationChoice::Auto);
    onboarding.test_commands.clear();
    app.apply_onboarding_with_adapters(&app_tx, HarnessAdapterMap::new());
    receive_and_handle_onboarding_test_run_finished(&mut app, &mut app_rx).await;

    assert!(app.onboarding.is_none());
    let text = render_to_text(&mut app, 120, 44);
    assert!(!text.contains("(ignored)"), "{text}");
    assert!(text.contains("Full Access"), "{text}");
}

#[tokio::test]
async fn onboarding_codex_without_git_rolls_back_full_access_and_allows_manual_retry() {
    let (_temp, root) = temp_root();
    let mut app = run_onboarding_tests_without_harness(&root, vec![]).await;
    let wizard = app.onboarding.as_mut().unwrap();
    assert_eq!(wizard.automation, OnboardingAutomationChoice::Auto);
    let error = wizard.test_run_error.as_deref().unwrap();
    assert!(error.contains("Codex trust update failed"), "{error}");
    assert!(!crate::harness_config::config_path(&root).exists());
    assert!(!tui_config_path(&root).exists());

    let (tx, mut rx) = mpsc::unbounded_channel();
    wizard.detection_started = true;
    for key in [KeyCode::Char('2'), KeyCode::Right, KeyCode::Char('5')] {
        app.handle_onboarding_key(KeyEvent::new(key, KeyModifiers::NONE), &tx)
            .unwrap();
    }
    app.apply_onboarding_with_adapters(&tx, HarnessAdapterMap::new());
    receive_and_handle_onboarding_test_run_finished(&mut app, &mut rx).await;
    assert!(app.onboarding.is_none(), "{:?}", app.error_message);
    assert!(!app.remote_push_after_task_delivery);
    assert!(load_tui_config(&root).0.onboarding.completed_v1());
}

#[tokio::test]
async fn onboarding_non_auto_or_non_codex_apply_does_not_create_codex_trust() {
    for (harness, automation) in [
        (HarnessKind::Codex, OnboardingAutomationChoice::Manual),
        (HarnessKind::Codex, OnboardingAutomationChoice::SemiAuto),
        (HarnessKind::Antigravity, OnboardingAutomationChoice::Auto),
    ] {
        let (_temp, root) = temp_root();
        init_git_repo(&root);
        let mut app = TuiApp::new(root.clone()).unwrap();
        let (app_tx, mut app_rx) = mpsc::unbounded_channel();
        let check = passing_onboarding_test_command(
            &root,
            &format!(
                "onboarding-no-codex-trust-{}-{}",
                harness.harness_id(),
                automation.id()
            ),
        );
        app.handle_tui_message(TuiMessage::DoctorFinished(onboarding_doctor_report(
            harness, true,
        )));
        {
            let onboarding = app.onboarding.as_mut().unwrap();
            onboarding.automation = automation;
            onboarding.test_commands = vec![check];
        }

        app.apply_onboarding_with_adapters(&app_tx, HarnessAdapterMap::new());
        receive_and_handle_onboarding_test_run_finished(&mut app, &mut app_rx).await;

        assert!(app.onboarding.is_none(), "{harness:?} {automation:?}");
        let trust_path = crate::codex_trust::trust_path_for_repo(&root).unwrap();
        assert!(
            !trust_path.exists(),
            "{harness:?} {automation:?} unexpectedly wrote {trust_path}"
        );
    }
}

#[tokio::test]
async fn onboarding_apply_persists_explicit_empty_tests() {
    let (_temp, root) = temp_git_root();
    let mut app = TuiApp::new(root.clone()).unwrap();
    let (app_tx, mut app_rx) = mpsc::unbounded_channel();
    app.handle_tui_message(TuiMessage::DoctorFinished(onboarding_doctor_report(
        HarnessKind::Codex,
        true,
    )));
    {
        let onboarding = app.onboarding.as_mut().unwrap();
        onboarding.step = OnboardingStep::Tests;
        onboarding.detection_started = true;
        onboarding.test_commands = vec![vec!["test".into()]];
        onboarding.max_active = Some(1);
    }
    app.handle_onboarding_key(KeyEvent::new(KeyCode::Delete, KeyModifiers::NONE), &app_tx)
        .unwrap();

    app.onboarding.as_mut().unwrap().step = OnboardingStep::Tests;
    assert!(render_to_text(&mut app, 80, 24).contains("[Enter Save setup]"));
    let save = app
        .layout
        .onboarding_actions
        .iter()
        .find(|(_, a)| *a == OnboardingAction::Key(KeyCode::Enter))
        .unwrap()
        .0;
    app.click_onboarding(save.x, save.y, &app_tx).unwrap();
    assert!(app.onboarding.as_ref().unwrap().test_run_pending);
    receive_and_handle_onboarding_test_run_finished(&mut app, &mut app_rx).await;

    assert!(app.onboarding.is_none());
    let forgra_config: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(crate::harness_config::config_path(&root)).unwrap(),
    )
    .unwrap();
    assert_eq!(forgra_config["queue"]["tests"], json!([]));
    assert_eq!(app.max_active_tasks_config, Some(1));
    assert_eq!(
        crate::github::read_tui_max_active_tasks(&root).unwrap(),
        Some(1)
    );

    let tui_config: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(tui_config_path(&root)).unwrap()).unwrap();
    assert_eq!(
        tui_config["workflow_overrides"]["plan_implement_review"]["tests"]["commands"],
        json!([])
    );
}

#[tokio::test]
async fn onboarding_from_git_subdirectory_uses_launch_dir_for_detection_and_test_run() {
    let (_temp, root) = temp_root();
    init_git_repo(&root);
    fs::write(root.join("README.md"), "root\n").unwrap();
    let launch_dir = root.join("crate");
    fs::create_dir_all(&launch_dir).unwrap();
    fs::write(
        launch_dir.join("Cargo.toml"),
        "[package]\nname='launch-crate'\nversion='0.1.0'\nedition='2021'\n",
    )
    .unwrap();
    commit_all(&root, "initial");

    let mut app = TuiApp::new(launch_dir.clone()).unwrap();
    assert_same_path(&app.state_dir, &root);
    assert_same_path(&app.base_dir, &launch_dir);
    assert!(!app.onboarding.as_ref().unwrap().detection_started);
    let (app_tx, mut app_rx) = mpsc::unbounded_channel();
    app.handle_tui_message(TuiMessage::DoctorFinished(onboarding_doctor_report(
        HarnessKind::Codex,
        true,
    )));
    app.onboarding
        .as_mut()
        .unwrap()
        .set_step(OnboardingStep::Tests);
    app.start_onboarding_detection_if_needed_with_adapters(&app_tx, HarnessAdapterMap::new());
    app.handle_tui_message(receive_tui_message(&mut app_rx).await);
    assert_eq!(
        app.onboarding
            .as_ref()
            .unwrap()
            .detection_result
            .project_type_label,
        "Rust"
    );
    app.handle_tui_message(receive_tui_message(&mut app_rx).await);
    let check = relative_onboarding_test_command(&launch_dir, "launch-cwd-pass", true);
    app.onboarding.as_mut().unwrap().test_commands = vec![check.clone()];

    app.apply_onboarding_with_adapters(&app_tx, HarnessAdapterMap::new());
    receive_and_handle_onboarding_test_run_finished(&mut app, &mut app_rx).await;

    assert!(app.onboarding.is_none());
    assert!(fs::read_to_string(crate::harness_config::config_path(&root)).is_ok());
    assert!(fs::read_to_string(tui_config_path(&root)).is_ok());
    assert!(fs::read_to_string(crate::harness_config::config_path(&launch_dir)).is_err());
    assert!(fs::read_to_string(tui_config_path(&launch_dir)).is_err());
    let forgra_config: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(crate::harness_config::config_path(&root)).unwrap(),
    )
    .unwrap();
    assert_eq!(forgra_config["queue"]["tests"], json!([check]));
}

#[tokio::test]
async fn onboarding_ai_requests_follow_all_presets_over_saved_role_profiles() {
    use crate::harness_config::ModelPreset::{Balance, Cheap, Quality};
    use HarnessKind::*;
    let flash = "opencode-go/deepseek-v4.1-flash";
    for (primary, preset, ask, effort, repair, repair_effort) in [
        (
            Codex,
            Quality,
            "gpt-6.3-astra",
            "medium",
            "gpt-6.3-astra",
            "high",
        ),
        (
            Codex,
            Balance,
            "gpt-6.3-astra",
            "low",
            "gpt-6.3-astra",
            "high",
        ),
        (Codex, Cheap, "gpt-6-luna", "high", "gpt-6.3-astra", "low"),
        (
            Antigravity,
            Quality,
            "Gemini Hydrogen",
            "High",
            "Gemini Neon",
            "XHigh",
        ),
        (
            Antigravity,
            Balance,
            "Gemini Helium",
            "High",
            "Gemini Neon",
            "XHigh",
        ),
        (
            Antigravity,
            Cheap,
            "Gemini Helium",
            "Medium",
            "Gemini Hydrogen",
            "High",
        ),
        (OpenCode, Quality, flash, "max", flash, "max"),
        (OpenCode, Balance, flash, "high", flash, "max"),
        (OpenCode, Cheap, flash, "low", flash, "high"),
    ] {
        assert_onboarding_ai_requests(primary, preset, ask, effort, repair, repair_effort).await;
    }
}

#[tokio::test]
async fn onboarding_derives_remote_push_without_triage_settings() {
    for (automation, expected) in [
        (OnboardingAutomationChoice::Manual, false),
        (OnboardingAutomationChoice::SemiAuto, true),
        (OnboardingAutomationChoice::Auto, true),
    ] {
        let (_temp, root) = temp_root();
        init_git_repo(&root);
        let workflow = crate::workflows::PLAN_IMPLEMENT_REVIEW_WORKFLOW_ID;
        let previous = if automation == OnboardingAutomationChoice::Auto {
            "manual"
        } else {
            "auto"
        };
        write_tui_config(
            &root,
            &json!({
                "tasks": {"max_active": 1},
                "workflow_overrides": {workflow: {
                    "plan": {"automation": previous},
                    "replan": {"automation": previous}
                }}
            })
            .to_string(),
        );
        let mut app = TuiApp::new(root.clone()).unwrap();
        let (app_tx, mut app_rx) = mpsc::unbounded_channel();
        let check = passing_onboarding_test_command(&root, automation.id());
        app.handle_tui_message(TuiMessage::DoctorFinished(onboarding_doctor_report(
            HarnessKind::Codex,
            true,
        )));
        let press = |app: &mut TuiApp, code| {
            app.handle_onboarding_key(KeyEvent::new(code, KeyModifiers::NONE), &app_tx)
                .unwrap();
        };
        press(&mut app, KeyCode::Char('2'));
        assert_eq!(
            app.onboarding.as_ref().unwrap().automation,
            OnboardingAutomationChoice::Auto
        );
        match automation {
            OnboardingAutomationChoice::Manual => press(&mut app, KeyCode::Right),
            OnboardingAutomationChoice::SemiAuto => press(&mut app, KeyCode::Left),
            OnboardingAutomationChoice::Auto => {}
        }
        app.onboarding.as_mut().unwrap().detection_started = true;
        for tab in ['3', '4', '5', '1', '2', '5'] {
            press(&mut app, KeyCode::Char(tab));
            assert_eq!(app.onboarding.as_ref().unwrap().automation, automation);
        }
        app.onboarding.as_mut().unwrap().test_commands = vec![check];

        app.apply_onboarding_with_adapters(&app_tx, HarnessAdapterMap::new());
        receive_and_handle_onboarding_test_run_finished(&mut app, &mut app_rx).await;

        let tui_config: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(tui_config_path(&root)).unwrap()).unwrap();
        assert_eq!(
            tui_config["git"]["remote_push_after_task_delivery"],
            expected,
            "automation mode {}",
            automation.id()
        );
        let mode = if automation == OnboardingAutomationChoice::Auto {
            StepAutomationMode::Automatic
        } else {
            StepAutomationMode::Manual
        };
        for step in ["plan", "replan"] {
            let saved = (step == "replan" || automation != OnboardingAutomationChoice::SemiAuto)
                .then_some(mode);
            assert_eq!(
                tui_config["workflow_overrides"][workflow][step]["automation"],
                json!(saved)
            );
            assert_eq!(
                app.workflow_node_override(workflow, step)
                    .and_then(|node| node.automation),
                saved
            );
            assert_eq!(app.live_automation.borrow()[workflow][step], mode);
        }
        assert_eq!(tui_config["tasks"]["max_active"], 1);
        assert_eq!(app.remote_push_after_task_delivery, expected);
    }
}

#[tokio::test]
async fn onboarding_missing_nextest_runs_and_saves_cargo_test_for_workflow_and_queue() {
    let (_temp, root) = temp_git_root();
    let cargo = onboarding_cargo_without_nextest(&root);
    let commands = vec![
        vec![cargo.clone(), "fmt".into(), "--check".into()],
        vec![cargo.clone(), "nextest".into(), "run".into()],
        vec![cargo.clone(), "clippy".into()],
    ];
    let app = run_onboarding_tests_without_harness(&root, commands).await;

    assert!(app.onboarding.is_none(), "{:?}", app.error_message);
    let calls = fs::read_to_string(root.join("calls.txt")).unwrap();
    assert_eq!(
        calls.lines().collect::<Vec<_>>(),
        [
            "fmt --check",
            "nextest run",
            "clippy",
            "fmt --check",
            "test",
            "clippy"
        ]
    );
    let expected = json!([
        [cargo, "fmt", "--check"],
        [cargo, "test"],
        [cargo, "clippy"]
    ]);
    let config: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(crate::harness_config::config_path(&root)).unwrap(),
    )
    .unwrap();
    let tui: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(tui_config_path(&root)).unwrap()).unwrap();
    assert_eq!(config["queue"]["tests"], expected);
    assert_eq!(
        tui["workflow_overrides"]["plan_implement_review"]["tests"]["commands"],
        expected
    );
}

#[tokio::test]
async fn onboarding_missing_nextest_keeps_failed_fallback_and_custom_tests_editable() {
    for custom in [false, true] {
        let (_temp, root) = temp_root();
        let cargo = onboarding_cargo_without_nextest(&root);
        fs::write(root.join("fail-tests"), "").unwrap();
        let mut check = vec![cargo.clone(), "nextest".into(), "run".into()];
        if custom {
            check.extend(["--profile".into(), "ci".into()]);
        }
        let app = run_onboarding_tests_without_harness(&root, vec![check.clone()]).await;

        let wizard = app.onboarding.as_ref().unwrap();
        let error = wizard.test_run_error.as_deref().unwrap();
        if custom {
            assert_eq!(wizard.test_commands, vec![check]);
            assert!(error.contains("Install cargo-nextest"), "{error}");
        } else {
            assert_eq!(wizard.test_commands, vec![vec![cargo, "test".to_owned()]]);
            assert!(error.contains("Revised tests still failed"), "{error}");
        }
        assert!(!crate::harness_config::config_path(&root).exists());
        assert!(!tui_config_path(&root).exists());
    }
}

#[tokio::test]
async fn onboarding_missing_nextest_survives_a_later_check_launch_error() {
    for custom in [false, true] {
        let (_temp, root) = temp_root();
        let cargo = onboarding_cargo_without_nextest(&root);
        let mut nextest = vec![cargo.clone(), "nextest".into(), "run".into()];
        if custom {
            nextest.push("--locked".into());
        }
        let missing = vec![root.join("missing-check.exe").to_string()];
        let commands = vec![nextest, missing.clone()];
        let app = run_onboarding_tests_without_harness(&root, commands.clone()).await;

        let wizard = app.onboarding.as_ref().unwrap();
        let error = wizard.test_run_error.as_deref().unwrap();
        let calls = fs::read_to_string(root.join("calls.txt")).unwrap();
        if custom {
            assert_eq!(wizard.test_commands, commands);
            assert!(error.contains("Install cargo-nextest"), "{error}");
            assert_eq!(calls.trim(), "nextest run --locked");
        } else {
            assert_eq!(wizard.test_commands, [vec![cargo, "test".into()], missing]);
            assert!(error.contains("missing-check.exe"), "{error}");
            assert_eq!(wizard.selected_command, 1);
            assert_eq!(calls.lines().collect::<Vec<_>>(), ["nextest run", "test"]);
        }
        assert!(!crate::harness_config::config_path(&root).exists());
        assert!(!tui_config_path(&root).exists());
    }
}

#[tokio::test]
async fn onboarding_failed_initial_tests_can_persist_harness_repaired_commands() {
    let (_temp, root) = temp_git_root();
    let mut app = TuiApp::new(root.clone()).unwrap();
    let (app_tx, mut app_rx) = mpsc::unbounded_channel();
    let initial = failing_onboarding_test_command(&root, "onboarding-initial-fail");
    let repaired = passing_onboarding_test_command(&root, "onboarding-repaired-pass");
    app.handle_tui_message(TuiMessage::DoctorFinished(onboarding_doctor_report(
        HarnessKind::Codex,
        true,
    )));
    app.onboarding.as_mut().unwrap().test_commands = vec![initial];

    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "onboarding_test_command_repair".to_owned(),
        vec![FakeAction::json(json!({
            "commands": [repaired.clone()],
            "rationale": "use the available local smoke check"
        }))],
    )]));
    let mut adapters = HarnessAdapterMap::new();
    adapters.insert(HarnessKind::Codex, fake.clone());

    app.apply_onboarding_with_adapters(&app_tx, adapters);
    receive_and_handle_onboarding_test_run_finished(&mut app, &mut app_rx).await;

    assert!(app.onboarding.is_none());
    let forgra_config: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(crate::harness_config::config_path(&root)).unwrap(),
    )
    .unwrap();
    assert_eq!(forgra_config["queue"]["tests"], json!([repaired]));
    let requests = fake.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(
        requests[0].harness_role,
        Some(HarnessRole::ConflictResolution)
    );
    assert_eq!(requests[0].cwd, root);
    assert!(requests[0].prompt.contains("Do not edit files"));
    assert!(
        requests[0]
            .prompt
            .contains("`commands` is a non-empty replacement array")
    );
}

#[tokio::test]
async fn onboarding_failed_retry_keeps_dialog_open_without_completed_config() {
    let (_temp, root) = temp_root();
    let mut app = TuiApp::new(root.clone()).unwrap();
    let (app_tx, mut app_rx) = mpsc::unbounded_channel();
    let initial = failing_onboarding_test_command(&root, "onboarding-initial-fail");
    let repaired = failing_onboarding_test_command(&root, "onboarding-repaired-fail");
    app.onboarding.as_mut().unwrap().max_active = Some(1);
    app.handle_tui_message(TuiMessage::DoctorFinished(onboarding_doctor_report(
        HarnessKind::Codex,
        true,
    )));
    app.onboarding.as_mut().unwrap().test_commands = vec![initial];

    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "onboarding_test_command_repair".to_owned(),
        vec![FakeAction::json(json!({
            "commands": [repaired.clone()],
            "rationale": "retry the revised local smoke check"
        }))],
    )]));
    let mut adapters = HarnessAdapterMap::new();
    adapters.insert(HarnessKind::Codex, fake);

    app.apply_onboarding_with_adapters(&app_tx, adapters);
    receive_and_handle_onboarding_test_run_finished(&mut app, &mut app_rx).await;

    let onboarding = app.onboarding.as_ref().unwrap();
    assert_eq!(onboarding.step, OnboardingStep::Tests);
    assert!(!onboarding.test_run_pending);
    assert_eq!(onboarding.test_commands, vec![repaired]);
    assert_eq!(onboarding.max_active, Some(1));
    assert_eq!(app.max_active_tasks_config, None);
    assert!(
        onboarding
            .test_run_error
            .as_deref()
            .is_some_and(|message| message.contains("Revised tests still failed"))
    );

    app.icon_mode = IconMode::Ascii;
    let buffer = render_to_buffer(&mut app, 140, 30);
    let text = buffer_to_text(&buffer);
    let repaired_row = row_containing(&buffer, "onboarding-repaired-fail")
        .map(|row| buffer_row_text(&buffer, row, 0, buffer.area.width))
        .expect("repaired command row");
    assert!(text.contains("5 Project Tests"), "{text}");
    assert!(text.contains("Project Tests"), "{text}");
    assert!(repaired_row.contains("!"), "{repaired_row}");
    assert!(text.contains("Revised tests still failed"), "{text}");

    assert!(fs::read_to_string(crate::harness_config::config_path(&root)).is_err());
    assert!(fs::read_to_string(tui_config_path(&root)).is_err());
}

#[tokio::test]
async fn onboarding_invalid_harness_repair_output_keeps_dialog_open() {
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
        vec![FakeAction::json(json!({ "commands": [[]] }))],
    )]));
    let mut adapters = HarnessAdapterMap::new();
    adapters.insert(HarnessKind::Codex, fake);

    app.apply_onboarding_with_adapters(&app_tx, adapters);
    receive_and_handle_onboarding_test_run_finished(&mut app, &mut app_rx).await;

    let onboarding = app.onboarding.as_ref().unwrap();
    assert_eq!(onboarding.test_commands, vec![initial]);
    assert!(
        onboarding
            .test_run_error
            .as_deref()
            .is_some_and(|message| message.contains("Test command repair failed"))
    );
    assert!(fs::read_to_string(crate::harness_config::config_path(&root)).is_err());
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
        onboarding.tests_only = true;
        onboarding.step = OnboardingStep::Tests;
        onboarding.detection_started = true;
        onboarding.test_commands = vec![check.clone()];
    }

    let text = render_to_text(&mut app, 100, 30);
    assert!(text.contains("Project Tests"), "{text}");
    assert!(!text.contains("1 Harnesses"), "{text}");
    assert!(
        !text.contains("Primary Codex") && !text.contains("16 roles"),
        "{text}"
    );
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
    assert!(text.contains("5 Project Tests"), "{text}");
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
    assert!(row_containing(&buffer, "5 Project Tests").unwrap() < hit.body_area.y);
}

#[test]
fn onboarding_notices_follow_tab_and_enabled_harnesses_without_io() {
    use OnboardingAutomationChoice::{Auto, Manual, SemiAuto};
    use OnboardingStep::*;

    for (primary, opencode, muse) in [
        (HarnessKind::OpenCode, true, false),
        (HarnessKind::Muse, false, true),
        (HarnessKind::Codex, true, true),
        (HarnessKind::Codex, true, false),
        (HarnessKind::Codex, false, true),
        (HarnessKind::Codex, false, false),
    ] {
        let (_temp, root) = temp_root();
        let mut app = TuiApp::new(root).unwrap();
        app.model_catalog = onboarding_setup_test_catalog(HarnessKind::OpenCode);
        let wizard = app.onboarding.as_mut().unwrap();
        wizard.primary_harness = Some(primary);
        wizard.detection_started = true;
        wizard.detection_warning = Some("Local suggestions only.".into());
        for choice in &mut wizard.harnesses {
            choice.available = true;
            choice.enabled = match choice.harness {
                HarnessKind::OpenCode => opencode,
                HarnessKind::Muse => muse,
                _ => true,
            };
        }
        let _guard = super::super::guarded_fs::forbid_io();
        for (step, automation, standalone) in [
            (Harnesses, Auto, false),
            (Automation, Auto, false),
            (Automation, Manual, false),
            (Automation, SemiAuto, false),
            (Models, SemiAuto, false),
            (Tasks, Auto, false),
            (Tests, Auto, false),
            (Tests, SemiAuto, false),
            (Tests, Auto, true),
        ] {
            let wizard = app.onboarding.as_mut().unwrap();
            wizard.set_step(step);
            wizard.automation = automation;
            wizard.tests_only = standalone;
            for _ in 0..2 {
                let buffer = render_to_buffer(&mut app, 120, 90);
                let text = buffer_area_text(&buffer, onboarding_body_hit(&app).body_area);
                let semi = step == Automation && automation == SemiAuto;
                for (notice, expected) in [
                    ("OpenCode repository trust", step == Harnesses && opencode),
                    ("Muse Contributor mode", step == Harnesses && muse),
                    ("Workspace trust activates", step == Harnesses && muse),
                    (
                        "Full Access allows",
                        step == Automation && automation == Auto,
                    ),
                    ("Auto (Native) lets", semi),
                    ("Antigravity may edit", semi),
                    ("OpenCode uses local permissions", semi && opencode),
                    ("16 roles", step == Models),
                    ("DeepSeek Flash requires Global", step == Models && opencode),
                    (
                        "is not advertised",
                        step == Models && primary == HarnessKind::OpenCode,
                    ),
                    ("Local suggestions only.", step == Tests),
                ] {
                    assert_eq!(
                        text.contains(notice),
                        expected,
                        "{notice} on {step:?}\n{text}"
                    );
                }
                if step == Tests {
                    let mut lines = text.lines();
                    if !standalone {
                        assert!(lines.next().unwrap().starts_with("Primary "), "{text}");
                    }
                    assert!(lines.next().unwrap().starts_with("Project   "), "{text}");
                }
            }
        }
    }
}

#[test]
fn onboarding_project_tests_dialog_gap_follows_warnings_only_without_io() {
    let body_rows = |app: &mut TuiApp, width: u16, height: u16| -> Vec<String> {
        let buffer = render_to_buffer(app, width, height);
        let body = onboarding_body_hit(app).body_area;
        (body.y..body.bottom())
            .map(|y| {
                buffer_row_text(&buffer, y, body.x, body.width)
                    .trim_end()
                    .to_owned()
            })
            .collect()
    };
    for (label, warning, detection_warning, width, warning_rows) in [
        ("standalone without warnings", false, None, 140, 0usize),
        ("standalone with warning", true, None, 140, 1),
        ("standalone with wrapped warning", true, None, 60, 2),
        (
            "standalone detection warning below details",
            false,
            Some("No primary harness selected; using local detection."),
            140,
            0,
        ),
    ] {
        let (_temp, root) = temp_root();
        let mut app = TuiApp::new(root).unwrap();
        app.icon_mode = IconMode::Ascii;
        {
            let onboarding = app.onboarding.as_mut().unwrap();
            onboarding.tests_only = true;
            onboarding.step = OnboardingStep::Tests;
            onboarding.detection_started = true;
            onboarding.detection_warning = detection_warning.map(str::to_owned);
            onboarding.test_commands = vec![vec!["cargo".to_owned(), "test".to_owned()]];
        }
        if warning {
            app.workspace_owner = None;
        }
        let _guard = super::super::guarded_fs::forbid_io();
        for _ in 0..2 {
            let rows = body_rows(&mut app, width, 60);
            let project = rows
                .iter()
                .position(|line| line.trim_start().starts_with("Project"))
                .unwrap_or_else(|| panic!("{label}: missing Project in {rows:#?}"));
            if warning_rows == 0 {
                assert_eq!(project, 0, "{label}: {rows:#?}");
            } else {
                assert_eq!(
                    project - 1,
                    warning_rows,
                    "{label}: expected {warning_rows} warning rows before the gap in {rows:#?}"
                );
                assert_eq!(
                    rows[project - 1].trim(),
                    "",
                    "{label}: expected one blank row before Project in {rows:#?}"
                );
                assert_eq!(
                    rows[..project]
                        .iter()
                        .filter(|line| line.trim().is_empty())
                        .count(),
                    1,
                    "{label}: expected exactly one blank row before Project in {rows:#?}"
                );
                assert!(
                    rows[..warning_rows]
                        .iter()
                        .all(|line| !line.trim().is_empty()),
                    "{label}: warnings must stay together in {rows:#?}"
                );
                let warnings = rows[..warning_rows].join(" ");
                assert!(
                    warnings.contains("workspace ownership"),
                    "{label}: {rows:#?}"
                );
                assert!(
                    warnings.contains("dismisses onboarding for this session."),
                    "{label}: {rows:#?}"
                );
            }
            if let Some(message) = detection_warning {
                let detection = rows
                    .iter()
                    .position(|line| line.contains(message))
                    .unwrap_or_else(|| panic!("{label}: missing detection warning in {rows:#?}"));
                assert!(detection > project, "{label}: {rows:#?}");
                assert!(
                    rows[project..detection]
                        .iter()
                        .all(|line| !line.trim().is_empty()),
                    "{label}: project details must stay together in {rows:#?}"
                );
            }
        }
    }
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
fn onboarding_tabs_revalidate_primary_and_keep_layout_without_io() {
    use OnboardingStep::*;
    for mode in [IconMode::Ascii, IconMode::Unicode] {
        let (_temp, root) = temp_root();
        let mut app = TuiApp::new(root).unwrap();
        app.icon_mode = mode;
        let (tx, _rx) = mpsc::unbounded_channel();
        app.handle_tui_message(TuiMessage::DoctorFinished(onboarding_harness_report(
            true, true,
        )));
        let _guard = super::super::guarded_fs::forbid_io();
        let key = |app: &mut TuiApp, code| {
            app.handle_onboarding_key(KeyEvent::new(code, KeyModifiers::NONE), &tx)
                .unwrap()
        };
        for (width, height) in [(80, 24), (140, 40), (40, 8), (16, 5)] {
            let mut layout = None;
            for (digit, step, count) in [
                ('1', Harnesses, 4),
                ('2', Automation, 3),
                ('3', Models, 3),
                ('4', Tasks, 15),
            ] {
                key(&mut app, KeyCode::Char(digit));
                assert_eq!(app.onboarding.as_ref().unwrap().step, step);
                for _ in 0..2 {
                    let text = render_to_text(&mut app, width, height);
                    let actions = &app.layout.onboarding_actions;
                    let next = actions
                        .iter()
                        .find(|(_, a)| *a == OnboardingAction::Key(KeyCode::Enter))
                        .unwrap()
                        .0;
                    let position = (onboarding_body_hit(&app).body_area, next);
                    assert_eq!(*layout.get_or_insert(position), position);
                    if width == 80 {
                        assert_eq!(onboarding_body_scroll(&app), 0);
                        assert_eq!(
                            actions
                                .iter()
                                .filter(|(_, a)| matches!(
                                    a,
                                    OnboardingAction::Harness(..)
                                        | OnboardingAction::Automation(_)
                                        | OnboardingAction::Preset(_)
                                        | OnboardingAction::Setting(..)
                                ))
                                .count(),
                            count,
                            "{text}"
                        );
                    }
                    if width == 16 {
                        assert!(text.contains("1 2 3 4 5"), "{text}");
                    }
                    if width == 40 && step == Models {
                        assert!(text.contains("1  2  3 Models  4  5"), "{text}");
                    }
                }
            }
        }
        assert!(!app.onboarding.as_ref().unwrap().detection_started);
        app.handle_tui_message(TuiMessage::DoctorFinished(onboarding_harness_report(
            false, true,
        )));
        assert_eq!(
            app.onboarding.as_ref().unwrap().primary_harness,
            Some(HarnessKind::Antigravity)
        );
        app.handle_tui_message(TuiMessage::DoctorFinished(onboarding_harness_report(
            false, false,
        )));
        assert!(render_to_text(&mut app, 80, 24).contains("Back to Harnesses"));
        for digit in ['2', '3', '5'] {
            key(&mut app, KeyCode::Char(digit));
            assert_eq!(app.onboarding.as_ref().unwrap().step, Tasks);
        }
        key(&mut app, KeyCode::Backspace);
        assert_eq!(app.onboarding.as_ref().unwrap().step, Harnesses);
    }
}

#[test]
fn onboarding_return_from_tests_applies_latest_doctor_report() {
    for (key, destination, fallback) in [
        (KeyCode::Backspace, OnboardingStep::Tasks, None),
        (
            KeyCode::Char('3'),
            OnboardingStep::Models,
            Some(HarnessKind::Antigravity),
        ),
    ] {
        let (_temp, root) = temp_root();
        let mut app = TuiApp::new(root).unwrap();
        let (tx, _rx) = mpsc::unbounded_channel();
        let press = |app: &mut TuiApp, code| {
            app.handle_onboarding_key(KeyEvent::new(code, KeyModifiers::NONE), &tx)
                .unwrap()
        };
        app.handle_tui_message(TuiMessage::DoctorFinished(onboarding_harness_report(
            true, false,
        )));
        app.onboarding.as_mut().unwrap().detection_started = true;
        let _guard = super::super::guarded_fs::forbid_io();
        press(&mut app, KeyCode::Char('5'));
        app.handle_tui_message(TuiMessage::DoctorFinished(onboarding_harness_report(
            false,
            fallback.is_some(),
        )));
        let wizard = app.onboarding.as_ref().unwrap();
        assert_eq!(wizard.step, OnboardingStep::Tests);
        assert_eq!(wizard.primary_harness, Some(HarnessKind::Codex));
        press(&mut app, key);
        let wizard = app.onboarding.as_ref().unwrap();
        assert_eq!(wizard.step, destination);
        assert_eq!(wizard.primary_harness, fallback);
        assert!(!wizard.detection_started);
        if fallback.is_none() {
            press(&mut app, KeyCode::Char('5'));
            assert_eq!(app.onboarding.as_ref().unwrap().step, destination);
        }
    }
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
    key(&mut app, KeyCode::Char('5'));
    let text = render_to_text(&mut app, 100, 30);
    assert!(
        text.contains("Primary Codex  |  Full Access  |  Balance"),
        "{text}"
    );
    for label in ["16 roles", "OpenCode repository trust", "without approval"] {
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
fn onboarding_responsive_focus_and_actions_without_io() {
    for (mode, palette, pointer) in [
        (IconMode::Ascii, ThemePalette::light(), "> "),
        (IconMode::Unicode, ThemePalette::high_contrast(), "› "),
    ] {
        let (_temp, root) = temp_root();
        let mut app = TuiApp::new(root).unwrap();
        app.icon_mode = mode;
        app.palette = palette;
        let _guard = super::super::guarded_fs::forbid_io();
        render_to_buffer(&mut app, 40, 8);
        app.handle_tui_message(TuiMessage::DoctorFinished(onboarding_harness_report(
            true, true,
        )));
        for (width, height) in [(40, 8), (16, 5)] {
            render_to_buffer(&mut app, width, height);
            for key in [' ', 'p'] {
                let expected = OnboardingAction::Harness(0, KeyCode::Char(key));
                let actions = &app.layout.onboarding_actions;
                assert!(actions.iter().any(|(_, a)| *a == expected));
            }
        }
        for step in [
            OnboardingStep::Harnesses,
            OnboardingStep::Automation,
            OnboardingStep::Models,
            OnboardingStep::Tasks,
            OnboardingStep::Tests,
        ] {
            let w = app.onboarding.as_mut().unwrap();
            w.set_step(step);
            w.test_commands = numbered_test_commands(3);
            for (width, height) in [(140, 40), (100, 30), (80, 24), (72, 15), (40, 8), (16, 5)] {
                for _ in 0..2 {
                    let buf = render_to_buffer(&mut app, width, height);
                    let body = onboarding_body_hit(&app).body_area;
                    assert!(body.height > 0);
                    if width == 16 && step == OnboardingStep::Tests {
                        for key in [KeyCode::Backspace, KeyCode::Enter] {
                            let actions = &app.layout.onboarding_actions;
                            let expected = OnboardingAction::Key(key);
                            assert!(actions.iter().any(|(_, a)| *a == expected));
                        }
                    }
                    for (rect, _) in &app.layout.onboarding_actions {
                        assert!(rect.right() <= width && rect.bottom() <= height);
                        assert!(
                            !buffer_row_text(&buf, rect.y, rect.x, rect.width)
                                .trim()
                                .is_empty()
                        );
                    }
                    if width >= 72 {
                        let text = buffer_to_text(&buf);
                        assert!(
                            text.contains("1 Harnesses") && text.contains("5 Project Tests"),
                            "{text}"
                        );
                        let y = (body.y..body.bottom())
                            .find(|&y| {
                                buffer_row_text(&buf, y, body.x, body.width).starts_with(pointer)
                            })
                            .unwrap_or_else(|| panic!("{text}"));
                        assert_eq!(buf[(body.right() - 1, y)].bg, palette.selection_bg);
                        if step == OnboardingStep::Tests {
                            assert!(text.contains("Run tests & save"))
                        }
                    }
                }
            }
        }
    }
}

#[tokio::test]
async fn onboarding_setup_click_targets_and_disabled_controls() {
    use KeyCode::*;
    use OnboardingAction::*;
    let (_temp, root) = temp_root();
    let mut app = TuiApp::new(root).unwrap();
    render_to_buffer(&mut app, 140, 40);
    assert!(
        !app.layout
            .onboarding_actions
            .iter()
            .any(|(_, a)| matches!(a, Key(Enter) | Harness(..)))
    );
    app.handle_tui_message(TuiMessage::DoctorFinished(onboarding_harness_report(
        true, true,
    )));
    let _guard = super::super::guarded_fs::forbid_io();
    onboarding_click(&mut app, SelectTab(OnboardingStep::Automation));
    for choice in [
        OnboardingAutomationChoice::Manual,
        OnboardingAutomationChoice::Auto,
        OnboardingAutomationChoice::SemiAuto,
    ] {
        onboarding_click(&mut app, Automation(choice));
        assert_eq!(app.onboarding.as_ref().unwrap().automation, choice);
    }
    use crate::harness_config::ModelPreset::{Balance, Cheap, Quality};
    assert_eq!(app.onboarding.as_ref().unwrap().model_preset, Balance);
    onboarding_click(&mut app, SelectTab(OnboardingStep::Models));
    onboarding_click(&mut app, Preset(Balance));
    let preview = onboarding_setup_body_lines(&mut app, 140, 90).join("\n");
    for row in [
        "  Git                  Astra 6.3 / low",
        "  Conflict resolution  Astra 6.3 / high",
        "  Ask                  Astra 6.3 / low",
        "  Explain              Astra 6.3 / low",
        "  Plan                 Astra 6.3 / high",
    ] {
        assert!(preview.contains(row), "{preview}");
    }
    onboarding_click(&mut app, SelectTab(OnboardingStep::Harnesses));
    onboarding_click(&mut app, Harness(0, Char(' ')));
    assert_eq!(
        app.onboarding.as_ref().unwrap().primary_harness,
        Some(HarnessKind::Antigravity)
    );
    assert_eq!(app.onboarding.as_ref().unwrap().model_preset, Balance);
    onboarding_click(&mut app, SelectTab(OnboardingStep::Models));
    let preview = onboarding_setup_body_lines(&mut app, 140, 90).join("\n");
    assert!(
        preview.contains("  Ask                  Helium / High"),
        "{preview}"
    );
    onboarding_click(&mut app, Preset(Cheap));
    assert_eq!(app.onboarding.as_ref().unwrap().model_preset, Cheap);
    let cheap_preview = onboarding_setup_body_lines(&mut app, 140, 90).join("\n");
    assert!(
        cheap_preview.contains("  Conflict resolution  Hydrogen / High"),
        "{cheap_preview}"
    );
    onboarding_click(&mut app, Preset(Quality));
    assert_eq!(app.onboarding.as_ref().unwrap().model_preset, Quality);
    onboarding_click(&mut app, SelectTab(OnboardingStep::Harnesses));
    onboarding_click(&mut app, Harness(0, Char('p')));
    assert_eq!(
        app.onboarding.as_ref().unwrap().primary_harness,
        Some(HarnessKind::Codex)
    );
    onboarding_click(&mut app, SelectTab(OnboardingStep::Tasks));
    for focus in [
        OnboardingSetupFocus::MaxActive,
        OnboardingSetupFocus::Review,
        OnboardingSetupFocus::Effort,
        OnboardingSetupFocus::Subtasks,
        OnboardingSetupFocus::Refactor,
    ] {
        for key in [Right, Left, Char(' ')] {
            onboarding_click(&mut app, Setting(focus, key));
            assert_eq!(app.onboarding.as_ref().unwrap().setup_focus, focus);
        }
    }
    for action in [Key(Enter), SelectTab(OnboardingStep::Tests)] {
        onboarding_click(&mut app, action);
        assert_eq!(app.onboarding.as_ref().unwrap().step, OnboardingStep::Tests);
        assert!(app.onboarding.as_ref().unwrap().detection_pending);
        onboarding_click(&mut app, Key(Backspace));
        assert_eq!(app.onboarding.as_ref().unwrap().step, OnboardingStep::Tasks);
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
fn onboarding_mouse_stop_skip_and_passive_dismiss() {
    use KeyCode::*;
    use OnboardingAction::*;
    let (_temp, root) = temp_root();
    let mut app = TuiApp::new(root.clone()).unwrap();
    let mut passive = TuiApp::new(root.clone()).unwrap();
    assert!(render_to_text(&mut passive, 100, 30).contains("Esc Dismiss"));
    onboarding_click(&mut passive, Key(Esc));
    assert!(passive.onboarding.is_none());
    assert!(!tui_config_path(&root).exists());
    let w = app.onboarding.as_mut().unwrap();
    w.step = OnboardingStep::Tests;
    w.detection_pending = true;
    render_to_buffer(&mut app, 80, 24);
    assert!(
        !app.layout
            .onboarding_actions
            .iter()
            .any(|(_, a)| matches!(a, Key(Enter) | Key(Char('p')) | Command(_)))
    );
    onboarding_click(&mut app, Key(Char('s')));
    assert!(!app.onboarding.as_ref().unwrap().detection_pending);
    app.onboarding.as_mut().unwrap().test_run_pending = true;
    onboarding_click(&mut app, Key(Esc));
    assert!(app.onboarding.is_none());
    assert!(tui_config_path(&root).exists());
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
fn pending_onboarding_work_schedules_animation_redraws() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    clear_startup_tab(&mut app);
    app.focus_pane = FocusPane::Main;
    app.terminal_focused = false;
    let now = Instant::now();

    assert_eq!(app.next_animation_redraw_at(now), None);

    app.onboarding = Some(OnboardingWizard::new(None));
    app.onboarding.as_mut().unwrap().detection_pending = true;
    assert!(app.next_animation_redraw_at(now).is_some());

    app.onboarding.as_mut().unwrap().detection_pending = false;
    app.onboarding.as_mut().unwrap().test_run_pending = true;
    assert!(app.next_animation_redraw_at(now).is_some());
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

fn muse_detection_capability(path: Option<&str>, version: Option<&str>) -> HarnessCapability {
    HarnessCapability {
        name: "muse".to_owned(),
        path: path.map(ToOwned::to_owned),
        available: false,
        version: version.map(ToOwned::to_owned),
        auth: "unknown".to_owned(),
        adapter: "test adapter".to_owned(),
    }
}

fn muse_detection_report(capability: HarnessCapability) -> DoctorReport {
    DoctorReport {
        tools: Vec::new(),
        harnesses: vec![capability],
        config_trust_warnings: Vec::new(),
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
fn muse_harness_tab_shows_missing_detected_and_check_doctor_states() {
    let muse = HarnessKind::Muse;
    for (path, version, detection, label, selectable) in [
        (
            None,
            None,
            OnboardingMuseDetection::Missing,
            "Missing",
            false,
        ),
        (
            Some("fake-muse"),
            Some("Muse Code 9.9.9-test"),
            OnboardingMuseDetection::Detected,
            "Detected",
            true,
        ),
        (
            Some("fake-muse"),
            None,
            OnboardingMuseDetection::CheckDoctor,
            "Check Doctor",
            true,
        ),
    ] {
        let (_temp, root) = temp_root();
        let mut app = TuiApp::new(root).unwrap();
        let mut codex = onboarding_doctor_report(HarnessKind::Codex, true).harnesses;
        codex[0].auth = "signed in".to_owned();
        let mut report = muse_detection_report(muse_detection_capability(path, version));
        report.harnesses.append(&mut codex);
        app.handle_tui_message(TuiMessage::DoctorFinished(report));

        let choice = muse_choice(&app);
        assert_eq!(choice.muse_detection, Some(detection), "{label}");
        assert_eq!(choice.available, selectable, "{label}");
        assert_eq!(choice.enabled, selectable, "{label}");
        let wizard = app.onboarding.as_ref().unwrap();
        assert_eq!(
            wizard.primary_harness,
            Some(HarnessKind::Codex),
            "ready Codex still wins automatic primary for {label}"
        );

        let text = {
            let _guard = super::super::guarded_fs::forbid_io();
            render_to_text(&mut app, 130, 35)
        };
        let muse_row = text
            .lines()
            .find(|line| line.contains("Muse") && line.contains(label))
            .unwrap_or_else(|| panic!("{label}:\n{text}"));
        if detection == OnboardingMuseDetection::Detected {
            assert!(muse_row.contains("9.9.9"), "{muse_row}");
        } else {
            assert!(muse_row.contains('-'), "{muse_row}");
            assert!(!muse_row.contains("9.9.9"), "{muse_row}");
        }
        assert!(
            text.lines()
                .any(|line| line.contains("Codex") && line.contains("Ready")),
            "{label} Codex row changed:\n{text}"
        );
    }

    // Each state follows the existing automatic primary-selection policy,
    // including the selectable Muse with a failed version check.
    for (path, version, expected_primary) in [
        (None, None, None),
        (Some("fake-muse"), Some("Muse Code 9.9.9-test"), Some(muse)),
        (Some("fake-muse"), None, Some(muse)),
    ] {
        let (_temp, root) = temp_root();
        let mut app = TuiApp::new(root).unwrap();
        app.handle_tui_message(TuiMessage::DoctorFinished(muse_detection_report(
            muse_detection_capability(path, version),
        )));
        assert_eq!(
            app.onboarding.as_ref().unwrap().primary_harness,
            expected_primary
        );
        assert_eq!(muse_choice(&app).enabled, expected_primary.is_some());
    }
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
        text.lines().any(|line| line.contains("Muse")
            && line.contains("Detected")
            && line.contains("9.9.9")),
        "{text}"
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
        |app: &mut TuiApp, phase: Option<OnboardingTestRunPhase>, tests_only: bool| {
            let onboarding = app.onboarding.as_mut().unwrap();
            onboarding.step = OnboardingStep::Tests;
            onboarding.tests_only = tests_only;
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
    for (phase, message, tests_only) in [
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
        set_pending(&mut app, phase, tests_only);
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
        if tests_only {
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
        onboarding.tests_only = false;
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
        onboarding.tests_only = false;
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
