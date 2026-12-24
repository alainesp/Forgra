use super::*;

fn snapshot(home: &Utf8Path) -> std::path::PathBuf {
    let path = home.join(".forgra/defaults.json");
    crate::artifacts::write_atomic_text(&path,&json!({
        "version":1,
        "config":{"harness_profiles":{"helper":{"harness":"codex","model":"gpt-5.4","approval_policy":"auto","codex_sandbox":"workspace_write"}},"roles":{"ask":"helper","git_conflict_resolution":"helper"}},
        "tui":{"onboarding":{"model_preset":"cheap"},"icons":"ascii","git":{"remote_push_after_task_delivery":false},"labels":[]}
    }).to_string()).unwrap();
    path.into_std_path_buf()
}

#[test]
fn owner_initializes_only_git_projects_and_uses_managed_owner() {
    let (_home, home) = temp_root();
    let path = snapshot(&home);
    let (_temp, root) = temp_root();
    let original = fs::read(&path).unwrap();
    let open = |dir| TuiApp::new_with_defaults(dir, Some(path.clone())).unwrap();
    drop(open(root.clone()));
    assert!(!tui_config_path(&root).exists());
    let (_repo, root) = temp_git_root();
    let owner = TuiApp::new(root.clone()).unwrap();
    let mut passive = open(root.clone());
    assert!(!passive.owns_workspace());
    passive.save_global_defaults(true);
    assert_passive_error(&passive);
    assert!(!tui_config_path(&root).exists());
    drop((owner, passive));
    let worktree = GitRepo::require(&root)
        .unwrap()
        .acquire_pooled_worktree(uuid::Uuid::new_v4(), "implement")
        .unwrap();
    let app = open(worktree.clone());
    assert_same_path(&app.state_dir, &root);
    assert!(tui_config_path(&root).exists());
    assert!(!tui_config_path(&worktree).exists());
    assert_eq!(fs::read(&path).unwrap(), original);
    let project: serde_json::Value =
        serde_json::from_slice(&fs::read(tui_config_path(&root)).unwrap()).unwrap();
    assert_eq!(
        project["workflow_overrides"],
        json!({"plan_implement_review":{"replan":{"automation":"manual"}}})
    );
    assert_eq!(app.icon_mode, IconMode::Ascii);
    assert_eq!(
        app.forgra_config.model_preset,
        crate::harness_config::ModelPreset::Cheap
    );
    assert!(app.onboarding.unwrap().tests_only);
}

#[test]
fn existing_tui_retains_full_wizard_and_invalid_snapshot_warns() {
    let (_home, home) = temp_root();
    let path = snapshot(&home);
    let (_temp, root) = temp_git_root();
    write_tui_config(&root, "{}");
    let app = TuiApp::new_with_defaults(root.clone(), Some(path.clone())).unwrap();
    assert!(!app.onboarding.as_ref().unwrap().tests_only);
    let migrated: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(tui_config_path(&root)).unwrap()).unwrap();
    assert_eq!(
        migrated,
        json!({"workflow_overrides":{"plan_implement_review":{"replan":{"automation":"manual"}}}})
    );
    assert!(crate::harness_config::config_path(&root).exists());
    drop(app);
    fs::write(&path, "{").unwrap();
    let app = TuiApp::new_with_defaults(root.clone(), Some(path.clone())).unwrap();
    assert!(app.config_warning.is_none());
    let (_other, other) = temp_git_root();
    let app = TuiApp::new_with_defaults(other.clone(), Some(path)).unwrap();
    assert!(app.config_warning.unwrap().contains("global defaults"));
    assert!(!tui_config_path(&other).exists());
}

#[test]
fn saved_tests_including_empty_take_precedence_and_skip_preserves_config() {
    let (_home, home) = temp_root();
    for tests in [vec![], vec![vec!["cargo".to_owned(), "test".to_owned()]]] {
        let (_temp, root) = temp_git_root();
        let local = json!({"queue":{"tests":tests}}).to_string();
        write_forgra_config(&root, &local);
        let mut app = TuiApp::new_with_defaults(root.clone(), Some(snapshot(&home))).unwrap();
        let wizard = app.onboarding.as_ref().unwrap();
        assert!(wizard.tests_only && wizard.detection_started);
        assert_eq!(wizard.test_commands, tests);
        let buffer = render_to_buffer(&mut app, 160, 50);
        assert!(text_position(&buffer, "Auto (Native)").is_none());
        app.skip_onboarding();
        assert!(app.onboarding.is_none());
        assert_eq!(
            fs::read_to_string(crate::harness_config::config_path(&root)).unwrap(),
            local
        );
        let config = load_tui_config(&root).0;
        assert!(config.onboarding.completed_v1() && !config.project_tests_pending);
        app.start_onboarding_from_settings();
        assert_eq!(
            app.onboarding.as_ref().unwrap().step,
            OnboardingStep::Harnesses
        );
    }
}

#[tokio::test]
async fn failed_project_tests_completion_restores_config_before_skip() {
    let (_home, home) = temp_root();
    let (_temp, root) = temp_git_root();
    let setup =
        crate::harness_config::ProjectEnvironmentSetup::visual_studio_dev_shell_latest_x64();
    let local = json!({"queue":{"tests":[["cargo","test"]]},"project_environment":{"setup":setup}});
    write_forgra_config(&root, &local.to_string());
    let mut app = TuiApp::new_with_defaults(root.clone(), Some(snapshot(&home))).unwrap();
    let wizard = app.onboarding.as_mut().unwrap();
    wizard.test_commands.clear();
    wizard.detection_result.environment_setup = None;
    let (tx, mut rx) = mpsc::unbounded_channel();
    {
        let _fault = crate::artifacts::set_before_persist_fault_hook(|path| {
            if path.ends_with("tui.json") {
                anyhow::bail!("injected completion failure");
            }
            Ok(())
        });
        app.apply_onboarding_with_adapters(&tx, HarnessAdapterMap::new());
        receive_and_handle_onboarding_test_run_finished(&mut app, &mut rx).await;
    }
    assert!(
        app.error_message
            .as_deref()
            .unwrap_or_default()
            .contains("injected completion failure"),
        "{:?}",
        app.error_message
    );
    assert!(load_tui_config(&root).0.project_tests_pending);
    assert_eq!(app.forgra_config.queue.tests, vec![vec!["cargo", "test"]]);
    app.skip_onboarding();
    assert!(app.onboarding.is_none());
    let text = fs::read_to_string(crate::harness_config::config_path(&root)).unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&text).unwrap(),
        local
    );
}

#[tokio::test]
async fn detection_fallback_interruption_and_single_repair_preserve_import() {
    let (_home, home) = temp_root();
    let (_temp, root) = temp_git_root();
    let open = || TuiApp::new_with_defaults(root.clone(), Some(snapshot(&home))).unwrap();
    let mut app = open();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let repaired = passing_onboarding_test_command(&root, "defaults-pass");
    let fake = Arc::new(FakeHarnessAdapter::with_actions([
        (
            "onboarding_project_detection".into(),
            vec![FakeAction::fail("offline".into())],
        ),
        (
            "onboarding_test_command_repair".into(),
            vec![FakeAction::json(
                json!({"commands":[repaired],"rationale":"available smoke check"}),
            )],
        ),
    ]));
    let mut adapters = HarnessAdapterMap::new();
    adapters.insert(HarnessKind::Codex, fake.clone());
    let before = app.onboarding.as_ref().unwrap().test_commands.clone();
    app.start_onboarding_detection_if_needed_with_adapters(&tx, adapters.clone());
    app.handle_tui_message(receive_tui_message(&mut rx).await);
    assert_eq!(app.onboarding.as_ref().unwrap().test_commands, before);
    assert_eq!(
        fake.requests()[0].harness_role,
        Some(HarnessRole::WorkflowAsk)
    );
    drop(app);
    let mut project: serde_json::Value =
        serde_json::from_slice(&fs::read(tui_config_path(&root)).unwrap()).unwrap();
    project["workflow_overrides"]["plan_implement_review"]["replan"]["automation"] = json!("auto");
    write_tui_config(&root, &project.to_string());
    let mut app = open();
    app.start_onboarding_detection_if_needed_with_adapters(&tx, adapters.clone());
    assert!(!app.onboarding.as_ref().unwrap().detection_pending);
    let profile = app
        .forgra_config
        .harness_profiles
        .get_mut("helper")
        .unwrap();
    profile.approval_policy = Some(ApprovalPolicy::FullAccess);
    profile.codex_sandbox = Some(CodexSandboxMode::DangerFullAccess);
    app.onboarding.as_mut().unwrap().test_commands =
        vec![failing_onboarding_test_command(&root, "defaults-fail")];
    app.apply_onboarding_with_adapters(&tx, adapters);
    receive_and_handle_onboarding_test_run_finished(&mut app, &mut rx).await;
    assert!(app.onboarding.is_none(), "{:?}", app.error_message);
    assert_eq!(fake.requests().len(), 2);
    for request in fake.requests() {
        assert_eq!(
            request.options.codex_sandbox,
            Some(CodexSandboxMode::ReadOnly)
        );
        assert_eq!(
            request.options.approval_policy,
            Some(ApprovalPolicy::AskUser)
        );
    }
    assert_eq!(
        fake.requests()[1].harness_role,
        Some(HarnessRole::ConflictResolution)
    );
    let config = crate::harness_config::load_validated_forgra_config(&root).unwrap();
    assert_eq!(config.queue.tests, vec![repaired]);
    assert_eq!(
        config.harness_profiles["helper"].approval_policy,
        Some(ApprovalPolicy::Auto)
    );
    let tui = load_tui_config(&root).0;
    assert!(!tui.git.remote_push_after_task_delivery);
    for overrides in [&tui.workflow_overrides, &app.workflow_overrides] {
        assert_eq!(
            overrides["plan_implement_review"]["replan"].automation,
            Some(StepAutomationMode::Automatic)
        );
        assert_eq!(
            overrides["plan_implement_review"]["tests"]
                .commands
                .as_ref(),
            Some(&config.queue.tests)
        );
    }
    assert!(tui.onboarding.completed_v1() && !tui.project_tests_pending);
}

#[test]
fn keyboard_mouse_confirmation_cancel_and_narrow_render() {
    let (_home, home) = temp_root();
    let path = home.join(".forgra/defaults.json");
    let (_temp, root) = temp_git_root();
    let (mut app, tx, logs) = test_app_with_channels(root.clone());
    app.defaults_path = Some(path.clone().into_std_path_buf());
    app.open_core_tab(MainView::Settings);
    app.settings.selection = SettingsSelection::Action(SettingsAction::SaveGlobalDefaults);
    {
        let _guard = super::super::guarded_fs::forbid_io();
        for _ in 0..2 {
            render_to_buffer(&mut app, 40, 21);
            main_hit(&app, |k| {
                matches!(
                    k,
                    MainContentHitKind::SettingsAction(SettingsAction::SaveGlobalDefaults)
                )
            });
        }
    }
    let buffer = render_to_buffer(&mut app, 180, 50);
    let (x, y) = text_position(&buffer, "Save as global defaults").unwrap();
    app.handle_mouse_event(mouse(MouseEventKind::Down(MouseButton::Left), x + 24, y));
    assert!(!path.exists());
    let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
    app.handle_settings_key(enter);
    let first = fs::read_to_string(&path).unwrap();
    write_tui_config(&root, r#"{"icons":"ascii"}"#);
    let buffer = render_to_buffer(&mut app, 180, 50);
    let (x, y) = text_position(&buffer, "Save as global defaults").unwrap();
    app.handle_mouse_event(mouse(MouseEventKind::Down(MouseButton::Left), x, y));
    assert!(matches!(
        app.confirmation,
        Some((_, ConfirmAction::ReplaceGlobalDefaults))
    ));
    app.handle_confirmation_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), &tx, &logs)
        .unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), first);
    app.handle_settings_key(enter);
    let (x, y) = {
        let _guard = super::super::guarded_fs::forbid_io();
        let buffer = render_to_buffer(&mut app, 60, 24);
        text_position(&buffer, "[ Replace ]").unwrap()
    };
    app.handle_confirmation_mouse_down(x, y, &tx, &logs)
        .unwrap();
    assert!(fs::read_to_string(path).unwrap().contains("ascii"));
}
