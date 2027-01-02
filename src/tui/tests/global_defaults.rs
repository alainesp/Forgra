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

#[test]
fn global_defaults_dashboard_tasks_mode_loads_in_fresh_project_and_local_overrides() {
    let (_home, home) = temp_root();
    let (_src, src) = temp_git_root();
    let (_dst, dst) = temp_git_root();
    write_forgra_config(&src, "{}");
    write_tui_config(&src, r#"{"tasks":{"dashboard_tasks":"expanded_progress"}}"#);
    let defaults_path = home.join(".forgra/defaults.json").into_std_path_buf();
    assert!(crate::runtime_config::defaults::save(&src, &defaults_path, true).unwrap());
    let app = TuiApp::new_with_defaults(dst.clone(), Some(defaults_path.clone())).unwrap();
    assert_eq!(
        app.dashboard_tasks_mode,
        DashboardTasksMode::ExpandedProgress
    );
    assert_eq!(
        app.dashboard_tasks_mode_config,
        Some(DashboardTasksMode::ExpandedProgress)
    );
    assert_eq!(app.config_warning, None);

    write_tui_config(&dst, r#"{"tasks":{"dashboard_tasks":"compact"}}"#);
    let app = TuiApp::new_with_defaults(dst, Some(defaults_path)).unwrap();
    assert_eq!(app.dashboard_tasks_mode, DashboardTasksMode::Compact);
    assert_eq!(
        app.dashboard_tasks_mode_config,
        Some(DashboardTasksMode::Compact)
    );
}

#[test]
fn global_defaults_preserve_full_access_and_danger_sandbox() {
    let (_home, home) = temp_root();
    let (_src, src) = temp_git_root();
    let (_dst, dst) = temp_git_root();
    write_forgra_config(
        &src,
        &json!({
            "harness_profiles": {
                "work": {
                    "harness": "codex",
                    "model": "gpt-5.4",
                    "approval_policy": "full_access",
                    "codex_sandbox": "danger_full_access"
                }
            },
            "roles": { "implement_medium": "work" }
        })
        .to_string(),
    );
    write_tui_config(&src, r#"{"chats":{"default_mode_approval":"full_access"}}"#);
    let defaults_path = home.join(".forgra/defaults.json").into_std_path_buf();
    assert!(
        crate::runtime_config::defaults::save(&src, &defaults_path, true).unwrap(),
        "expected defaults save"
    );
    let app = TuiApp::new_with_defaults(dst.clone(), Some(defaults_path)).unwrap();
    let profile = app.effective_role_profile(HarnessRole::ImplementMedium);
    assert_eq!(profile.approval_policy, Some(ApprovalPolicy::FullAccess));
    assert_eq!(
        profile.codex_sandbox,
        Some(CodexSandboxMode::DangerFullAccess)
    );
    assert_eq!(app.chat_default_mode_approval, ApprovalPolicy::FullAccess);
}

#[test]
fn global_defaults_round_trip_ui_preview_role_and_inherit_implement_medium() {
    let (_home, home) = temp_root();
    let (_src, src) = temp_git_root();
    let (_dst, dst) = temp_git_root();
    write_forgra_config(
        &src,
        &json!({
            "harness_profiles": {
                "preview-profile": {"harness": "codex", "model": "gpt-preview", "effort": "high"}
            },
            "roles": {"ui_preview": "preview-profile"}
        })
        .to_string(),
    );
    let defaults_path = home.join(".forgra/defaults.json").into_std_path_buf();
    assert!(crate::runtime_config::defaults::save(&src, &defaults_path, true).unwrap());
    let text = fs::read_to_string(&defaults_path).unwrap();
    assert!(text.contains("\"ui_preview\""), "{text}");

    let app = TuiApp::new_with_defaults(dst.clone(), Some(defaults_path)).unwrap();
    let profile = app.effective_role_profile(HarnessRole::UiPreview);
    assert_eq!(profile.model.as_deref(), Some("gpt-preview"));
    assert_eq!(profile.effort.as_deref(), Some("high"));

    // Without persisted defaults, UI Preview copies Implement (Medium) once
    // on load, renders without any `(Follow ...)` suffix, and does not change
    // when Implement (Medium) is subsequently edited.
    let (_home2, home2) = temp_root();
    let (_dst2, dst2) = temp_git_root();
    write_forgra_config(
        &dst2,
        &json!({
            "harness_profiles": {
                "impl-profile": {"harness": "codex", "model": "gpt-impl", "effort": "medium"}
            },
            "roles": {"implement_medium": "impl-profile"}
        })
        .to_string(),
    );
    let mut app = TuiApp::new_with_defaults(
        dst2,
        Some(home2.join(".forgra/defaults.json").into_std_path_buf()),
    )
    .unwrap();
    app.onboarding = None;
    let inherited = app.effective_role_profile(HarnessRole::UiPreview);
    assert_eq!(inherited.model.as_deref(), Some("gpt-impl"));
    app.open_core_tab(MainView::Settings);
    let text = render_to_text(&mut app, 180, 50);
    assert!(text.contains("ui_preview"), "{text}");
    assert!(!text.contains("(Follow"), "{text}");
    let mut impl_profile = app.effective_role_profile(HarnessRole::ImplementMedium);
    impl_profile.model = Some("gpt-changed".to_owned());
    app.save_role_profile(HarnessRole::ImplementMedium, impl_profile);
    let after = app.effective_role_profile(HarnessRole::UiPreview);
    assert_eq!(after.model.as_deref(), Some("gpt-impl"));
    let text = render_to_text(&mut app, 180, 50);
    assert!(!text.contains("(Follow"), "{text}");
}
