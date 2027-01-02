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
        assert!(wizard.project_setup_only && wizard.detection_started);
        assert_eq!(wizard.step, OnboardingStep::GitHub);
        assert!(!wizard.remote_push_after_task_delivery);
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
    wizard.github_enabled = true;
    wizard.pr_mode = GitHubPrMode::PullRequest;
    wizard.remote_push_after_task_delivery = true;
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
    let saved_after_failure = load_tui_config(&root).0;
    assert!(saved_after_failure.project_tests_pending);
    assert!(!saved_after_failure.git.remote_push_after_task_delivery);
    assert!(!saved_after_failure.github.enabled);
    assert!(!app.remote_push_after_task_delivery);
    assert!(!app.github_settings.enabled);
    assert_eq!(app.github_settings.pr_mode, GitHubPrMode::DirectApply);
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

#[tokio::test]
async fn global_defaults_project_setup_opens_two_tabs_runs_eager_detection_and_applies_atomically()
{
    let (_home, home) = temp_root();
    let defaults_path = home.join(".forgra/defaults.json");
    crate::artifacts::write_atomic_text(
        &defaults_path,
        &json!({
            "version": 1,
            "config": {
                "harness_profiles": {
                    "helper": {
                        "harness": "codex",
                        "model": "gpt-5.4",
                        "approval_policy": "auto",
                        "codex_sandbox": "workspace_write"
                    }
                },
                "roles": {
                    "ask": "helper",
                    "git_conflict_resolution": "helper"
                }
            },
            "tui": {
                "onboarding": { "model_preset": "cheap" },
                "icons": "ascii",
                "git": {
                    "remote_push_after_task_delivery": false,
                    "pr_ui_preview": false
                },
                "labels": []
            }
        })
        .to_string(),
    )
    .unwrap();

    // 1. Fresh seeded Git project opens 2-tab project setup on tab 1 Git & GitHub,
    // inheriting git preferences from defaults.json.
    let (_temp, root) = temp_git_root();
    let mut app = TuiApp::new_with_defaults(
        root.clone(),
        Some(defaults_path.clone().into_std_path_buf()),
    )
    .unwrap();
    {
        let wizard = app.onboarding.as_ref().unwrap();
        assert!(wizard.project_setup_only);
        assert_eq!(wizard.step, OnboardingStep::GitHub);
        assert!(!wizard.detection_started);
        assert!(!wizard.remote_push_after_task_delivery);
        assert!(!wizard.pr_ui_preview);
    }

    // Eager background detection starts while still on tab 1 Git & GitHub.
    let (tx, mut rx) = mpsc::unbounded_channel();
    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "onboarding_project_detection".to_owned(),
        vec![FakeAction::wait_until_cancelled()],
    )]));
    let mut adapters = HarnessAdapterMap::new();
    adapters.insert(HarnessKind::Codex, fake.clone());
    app.start_onboarding_detection_if_needed_with_adapters(&tx, adapters);
    assert!(app.onboarding.as_ref().unwrap().detection_pending);
    wait_for_fake_calls(&fake, 1).await;

    // Doctor arriving in 2-tab project-setup mode must NOT cancel eager detection.
    app.handle_tui_message(TuiMessage::DoctorFinished(onboarding_doctor_report(
        HarnessKind::Antigravity,
        true,
    )));
    assert!(app.onboarding.as_ref().unwrap().detection_pending);

    // Tab 1 Git & GitHub renders 2-tab header, omits [Back], shows [S Stop] during detection,
    // and keeps [Enter Next] enabled.
    let tab1_text = render_to_text(&mut app, 80, 24);
    assert!(tab1_text.contains("1 Git & GitHub"), "{tab1_text}");
    assert!(tab1_text.contains("2 Project Tests"), "{tab1_text}");
    assert!(!tab1_text.contains("1 Harnesses"), "{tab1_text}");
    assert!(!tab1_text.contains("[Back]"), "{tab1_text}");
    assert!(tab1_text.contains("[S Stop]"), "{tab1_text}");
    assert!(tab1_text.contains("[Enter Next]"), "{tab1_text}");

    // Stop eager detection cleanly, toggle Git & GitHub choices, and verify 1 <-> 2 navigation.
    app.handle_onboarding_key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::NONE), &tx)
        .unwrap();
    assert!(!app.onboarding.as_ref().unwrap().detection_pending);
    {
        let wizard = app.onboarding.as_mut().unwrap();
        wizard.pr_mode = GitHubPrMode::PullRequest;
        wizard.pr_ui_preview = true;
        wizard.github_enabled = true;
        wizard.github_claim_on_start = false;
    }
    app.handle_onboarding_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), &tx)
        .unwrap();
    assert_eq!(app.onboarding.as_ref().unwrap().step, OnboardingStep::Tests);
    let tab2_text = render_to_text(&mut app, 100, 30);
    assert!(
        tab2_text.contains("Pull request, PR UI preview, GitHub On"),
        "{tab2_text}"
    );
    assert!(!tab2_text.contains("Primary "), "{tab2_text}");
    assert!(tab2_text.contains("[Backspace Back]"), "{tab2_text}");

    // Backspace / 1 returns to Git & GitHub; 2 returns to Project Tests.
    app.handle_onboarding_key(KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE), &tx)
        .unwrap();
    assert_eq!(
        app.onboarding.as_ref().unwrap().step,
        OnboardingStep::GitHub
    );
    app.handle_onboarding_key(KeyEvent::new(KeyCode::Char('2'), KeyModifiers::NONE), &tx)
        .unwrap();
    assert_eq!(app.onboarding.as_ref().unwrap().step, OnboardingStep::Tests);

    // Apply atomically persists queue.tests, git, and connectors, and updates live state.
    let check = passing_onboarding_test_command(&root, "project-setup-atomic");
    app.onboarding.as_mut().unwrap().test_commands = vec![check.clone()];
    let gen_before = app.connector_config_projection.published_generation();
    app.apply_onboarding_with_adapters(&tx, HarnessAdapterMap::new());
    receive_and_handle_onboarding_test_run_finished(&mut app, &mut rx).await;
    assert!(app.onboarding.is_none(), "{:?}", app.error_message);
    assert!(!app.remote_push_after_task_delivery);
    assert!(app.pr_ui_preview);
    assert!(app.github_settings.enabled);
    assert_eq!(app.github_settings.pr_mode, GitHubPrMode::PullRequest);
    assert!(!app.github_settings.claim_on_start);
    assert!(app.connector_config_projection.published_generation() > gen_before);
    let saved_doc = crate::runtime_config::tui_document::read_strict(&root)
        .unwrap()
        .unwrap();
    assert!(!saved_doc.onboarding.project_tests_pending);
    assert_eq!(saved_doc.onboarding.completed_version, Some(1));
    assert!(!saved_doc.git.remote_push_after_task_delivery);
    assert!(saved_doc.git.pr_ui_preview);
    assert!(saved_doc.connectors.trackers["github"].enabled);
    assert!(!saved_doc.connectors.trackers["github"].claim_on_start);
    assert_eq!(app.forgra_config.queue.tests, vec![check]);

    // 2. Interrupted setup resume (project_tests_pending already persisted -> fresh == false)
    // opens on 1 Git & GitHub WITHOUT re-triggering eager detection, and Esc Skip cancels pending probe
    // while preserving seeded files, git, and connectors.
    let (_temp2, root2) = temp_git_root();
    let app_initial = TuiApp::new_with_defaults(
        root2.clone(),
        Some(defaults_path.clone().into_std_path_buf()),
    )
    .unwrap();
    drop(app_initial);
    let config_before = fs::read_to_string(crate::harness_config::config_path(&root2)).unwrap();
    let mut resumed =
        TuiApp::new_with_defaults(root2.clone(), Some(defaults_path.into_std_path_buf())).unwrap();
    {
        let wizard = resumed.onboarding.as_ref().unwrap();
        assert!(wizard.project_setup_only);
        assert_eq!(wizard.step, OnboardingStep::GitHub);
        assert!(
            wizard.detection_started,
            "interrupted resume must not re-submit Ask detection"
        );
    }
    let fake_resume = Arc::new(FakeHarnessAdapter::with_actions([(
        "onboarding_project_detection".to_owned(),
        vec![FakeAction::wait_until_cancelled()],
    )]));
    let mut resume_adapters = HarnessAdapterMap::new();
    resume_adapters.insert(HarnessKind::Codex, fake_resume.clone());
    resumed.start_onboarding_detection_if_needed_with_adapters(&tx, resume_adapters);
    assert!(!resumed.onboarding.as_ref().unwrap().detection_pending);
    assert!(fake_resume.requests().is_empty());

    let (resume_gate_tx, resume_gate_rx) = std::sync::mpsc::channel::<()>();
    resumed.start_onboarding_github_check_with(&tx, move |_, _, _, _| {
        let _ = resume_gate_rx.recv();
        crate::github::GitHubReadinessReport {
            status: crate::github::GitHubReadinessStatus::NoGitHubRepo,
            gh_version: None,
            supports_pr_attach: None,
            authenticated_user: None,
            repo: None,
            repo_source: crate::github::GitHubRepoSource::None,
            default_branch: None,
        }
    });
    let probe_token = resumed
        .onboarding
        .as_ref()
        .unwrap()
        .github_probe_cancellation_token
        .clone()
        .unwrap();
    resumed.onboarding.as_mut().unwrap().github_enabled = true;
    resumed
        .handle_onboarding_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), &tx)
        .unwrap();
    drop(resume_gate_tx);
    assert!(resumed.onboarding.is_none());
    assert!(probe_token.is_cancelled());
    assert_eq!(
        fs::read_to_string(crate::harness_config::config_path(&root2)).unwrap(),
        config_before
    );
    let skipped_doc = crate::runtime_config::tui_document::read_strict(&root2)
        .unwrap()
        .unwrap();
    assert!(!skipped_doc.onboarding.project_tests_pending);
    assert!(skipped_doc.onboarding.skipped);
    assert!(!skipped_doc.git.remote_push_after_task_delivery);
    assert!(!skipped_doc.git.pr_ui_preview);
    assert!(skipped_doc.connectors.trackers.is_empty());

    // 3. Esc Skip while eager detection is in flight cancels both detection and GitHub probe tokens cleanly.
    let (_temp3, root3) = temp_git_root();
    let mut skip_app = TuiApp::new_with_defaults(
        root3.clone(),
        Some(home.join(".forgra/defaults.json").into_std_path_buf()),
    )
    .unwrap();
    let fake_skip = Arc::new(FakeHarnessAdapter::with_actions([(
        "onboarding_project_detection".to_owned(),
        vec![FakeAction::wait_until_cancelled()],
    )]));
    let mut skip_adapters = HarnessAdapterMap::new();
    skip_adapters.insert(HarnessKind::Codex, fake_skip.clone());
    skip_app.start_onboarding_detection_if_needed_with_adapters(&tx, skip_adapters);
    wait_for_fake_calls(&fake_skip, 1).await;
    let (skip_gate_tx, skip_gate_rx) = std::sync::mpsc::channel::<()>();
    skip_app.start_onboarding_github_check_with(&tx, move |_, _, _, _| {
        let _ = skip_gate_rx.recv();
        crate::github::GitHubReadinessReport {
            status: crate::github::GitHubReadinessStatus::NoGitHubRepo,
            gh_version: None,
            supports_pr_attach: None,
            authenticated_user: None,
            repo: None,
            repo_source: crate::github::GitHubRepoSource::None,
            default_branch: None,
        }
    });
    let det_token = skip_app
        .onboarding
        .as_ref()
        .unwrap()
        .detection_cancellation_token
        .clone()
        .unwrap();
    let gh_token = skip_app
        .onboarding
        .as_ref()
        .unwrap()
        .github_probe_cancellation_token
        .clone()
        .unwrap();
    skip_app
        .handle_onboarding_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), &tx)
        .unwrap();
    drop(skip_gate_tx);
    assert!(skip_app.onboarding.is_none());
    assert!(det_token.is_cancelled());
    assert!(gh_token.is_cancelled());
}
