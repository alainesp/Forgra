use super::*;

pub(super) fn onboarding_setup_body_lines(
    app: &mut TuiApp,
    width: u16,
    height: u16,
) -> Vec<String> {
    app.onboarding
        .as_mut()
        .unwrap()
        .set_step(OnboardingStep::Models);
    let buffer = render_to_buffer(app, width, height);
    let body = onboarding_body_hit(app).body_area;
    buffer_area_text(&buffer, body)
        .lines()
        .map(|line| line.trim_end().to_owned())
        .collect()
}

pub(super) fn onboarding_role_profiles_lines(lines: &[String]) -> Vec<String> {
    let heading = lines
        .iter()
        .position(|line| line.trim() == "Role profiles")
        .unwrap_or_else(|| panic!("{lines:#?}"));
    let end = lines[heading + 1..]
        .iter()
        .position(|line| line.trim() == "Plan difficulty profiles")
        .map(|offset| heading + 1 + offset)
        .unwrap_or(lines.len());
    let mut table = lines[heading + 1..end].to_vec();
    while table.last().is_some_and(|line| line.trim().is_empty()) {
        table.pop();
    }
    table
}

pub(super) fn opencode_go_test_catalog_entry() -> HarnessCatalogEntry {
    let mut claude = HarnessModel::plain("opencode-go/claude-haiku-5-5");
    claude.efforts = vec!["high".to_owned()];
    HarnessCatalogEntry {
        models: vec![
            HarnessModel::plain("opencode-go/gpt-6-luna"),
            claude,
            HarnessModel::plain("opencode-go/glm-5.4"),
            HarnessModel::plain("opencode/big-pickle"),
            HarnessModel::plain("acme/other-model"),
        ],
        ..Default::default()
    }
}

pub(super) fn onboarding_setup_test_catalog(primary_harness: HarnessKind) -> HarnessCatalog {
    let mut catalog = HarnessCatalog::with_static_fallbacks();
    match primary_harness {
        HarnessKind::Codex => {
            catalog.harnesses.insert(
                HarnessKind::Codex,
                HarnessCatalogEntry {
                    models: vec![
                        HarnessModel {
                            value: "gpt-6.3-astra".to_owned(),
                            display: None,
                            is_default: true,
                            context_window_tokens: None,
                            input_modalities: None,
                            efforts: ["low", "medium", "high", "xhigh"]
                                .into_iter()
                                .map(str::to_owned)
                                .collect(),
                            default_effort: Some("medium".to_owned()),
                            codex_fast: CodexFastCapability::Unknown,
                            codex_ultrafast: CodexFastCapability::Unknown,
                        },
                        HarnessModel::plain("gpt-6.2-sol"),
                    ],
                    fallback_efforts: ["low", "medium", "high", "xhigh"]
                        .into_iter()
                        .map(str::to_owned)
                        .collect(),
                    ..Default::default()
                },
            );
        }
        HarnessKind::Antigravity => {
            catalog.harnesses.insert(
                HarnessKind::Antigravity,
                HarnessCatalogEntry {
                    models: vec![HarnessModel {
                        value: "Gemini 4 Neon".to_owned(),
                        display: None,
                        is_default: true,
                        context_window_tokens: None,
                        input_modalities: None,
                        efforts: ["Low", "Medium", "High"]
                            .into_iter()
                            .map(str::to_owned)
                            .collect(),
                        default_effort: Some("High".to_owned()),
                        codex_fast: CodexFastCapability::Unknown,
                        codex_ultrafast: CodexFastCapability::Unknown,
                    }],
                    ..Default::default()
                },
            );
        }
        HarnessKind::OpenCode => {
            catalog.harnesses.insert(
                HarnessKind::OpenCode,
                HarnessCatalogEntry {
                    models: vec![HarnessModel::plain("opencode-go/other-model")],
                    ..Default::default()
                },
            );
        }
        _ => {}
    }
    catalog
}

pub(super) async fn assert_onboarding_ai_requests(
    primary_harness: HarnessKind,
    preset: crate::harness_config::ModelPreset,
    expected_ask_model: &str,
    expected_ask_effort: &str,
    expected_conflict_model: &str,
    expected_conflict_effort: &str,
) {
    let (_temp, root) = temp_root();
    init_git_repo(&root);
    let launch_dir = root.join("nested");
    fs::create_dir_all(&launch_dir).unwrap();
    fs::write(root.join("README.md"), "root\n").unwrap();
    commit_all(&root, "initial");
    let saved_profile = |model: &str| HarnessProfile {
        opencode_agent: None,
        harness: HarnessKind::Codex,
        model: Some(model.to_owned()),
        effort: Some("low".to_owned()),
        codex_service_tier: Some(crate::harness_adapters::CodexServiceTier::Fast),
        codex_sandbox: Some(CodexSandboxMode::WorkspaceWrite),
        approval_policy: Some(ApprovalPolicy::Auto),
    };
    write_forgra_config(
        &root,
        &serde_json::to_string_pretty(&json!({
            "harness_profiles": {
                "configured_plan": saved_profile("saved-plan-model"),
                "configured_ask": saved_profile("saved-ask-model"),
                "configured_conflict": saved_profile("saved-conflict-model")
            },
            "roles": {
                "plan": "configured_plan",
                "ask": "configured_ask",
                "git_conflict_resolution": "configured_conflict"
            }
        }))
        .unwrap(),
    );
    let failing = relative_onboarding_test_command(&launch_dir, "launch-cwd-fail", false);
    let repaired = relative_onboarding_test_command(&launch_dir, "launch-cwd-repaired", true);
    let fake = Arc::new(FakeHarnessAdapter::with_actions([
        (
            "onboarding_project_detection".to_owned(),
            vec![FakeAction::json(json!({
                "project_type_label": "Shell",
                "commands": [failing.clone()],
                "source": "fake harness",
                "rationale": "exercise launch cwd"
            }))],
        ),
        (
            "onboarding_test_command_repair".to_owned(),
            vec![FakeAction::json(json!({
                "commands": [repaired.clone()],
                "rationale": "use the command available from the launch directory"
            }))],
        ),
    ]));
    let mut adapters = HarnessAdapterMap::new();
    adapters.insert(primary_harness, fake.clone());

    let mut app = TuiApp::new(launch_dir.clone()).unwrap();
    app.model_catalog = onboarding_setup_test_catalog(primary_harness);
    let (app_tx, mut app_rx) = mpsc::unbounded_channel();
    app.handle_tui_message(TuiMessage::DoctorFinished(onboarding_doctor_report(
        primary_harness,
        true,
    )));
    assert_eq!(
        app.onboarding.as_ref().unwrap().primary_harness,
        Some(primary_harness)
    );
    app.onboarding.as_mut().unwrap().model_preset = preset;
    let preview = {
        let _guard = super::super::guarded_fs::forbid_io();
        onboarding_setup_body_lines(&mut app, 140, 90)
            .into_iter()
            .map(|line| line.split_whitespace().collect::<Vec<_>>().join(" "))
            .collect::<Vec<_>>()
    };
    app.onboarding.as_mut().unwrap().step = OnboardingStep::Tests;

    app.start_onboarding_detection_if_needed_with_adapters(&app_tx, adapters.clone());
    app.handle_tui_message(receive_tui_message(&mut app_rx).await);
    let message = receive_tui_message(&mut app_rx).await;
    app.handle_tui_message(message);
    assert_eq!(
        app.onboarding.as_ref().unwrap().test_commands,
        vec![failing.clone()]
    );

    app.apply_onboarding_with_adapters(&app_tx, adapters);
    receive_and_handle_onboarding_test_run_finished(&mut app, &mut app_rx).await;

    assert!(app.onboarding.is_none(), "{:?}", app.error_message);
    let saved_cell = |role| {
        let profile = crate::harness_config::profile_for_role(&app.forgra_config, role).unwrap();
        let model = profile.model.as_deref().unwrap();
        let label = super::super::model_label(model.strip_prefix("opencode-go/").unwrap_or(model));
        format!("{label} / {}", profile.effort.as_deref().unwrap())
    };
    use HarnessRole::*;
    for (label, role) in [
        ("Git", Git),
        ("Conflict resolution", ConflictResolution),
        ("Ask", WorkflowAsk),
        ("Plan", WorkflowPlan),
        ("Classification", Classification),
        ("Replan", Replan),
        ("Refactor", Refactor),
    ] {
        assert!(
            preview.contains(&format!("{label} {}", saved_cell(role))),
            "{preview:?}"
        );
    }
    for (tier, implement, review) in [
        ("xHigh (9-10)", ImplementXHigh, ReviewXHigh),
        ("High (7-8)", ImplementHigh, ReviewHigh),
        ("Medium (4-6)", ImplementMedium, ReviewMedium),
        ("Low (1-3)", ImplementLow, ReviewLow),
    ] {
        let row = format!("{tier} {} {}", saved_cell(implement), saved_cell(review));
        assert!(preview.contains(&row), "{row} missing from {preview:?}");
    }
    let requests = fake.requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0].step_id, "onboarding_project_detection");
    assert_eq!(requests[1].step_id, "onboarding_test_command_repair");
    assert_eq!(requests[0].harness_role, Some(HarnessRole::WorkflowAsk));
    assert_eq!(
        requests[1].harness_role,
        Some(HarnessRole::ConflictResolution)
    );
    for (request, expected_model, expected_effort) in [
        (&requests[0], expected_ask_model, expected_ask_effort),
        (
            &requests[1],
            expected_conflict_model,
            expected_conflict_effort,
        ),
    ] {
        assert_eq!(request.harness, primary_harness);
        assert_eq!(
            request.options,
            HarnessOptions {
                model: Some(expected_model.to_owned()),
                effort: Some(expected_effort.to_owned()),
                ..HarnessOptions::default()
            }
        );
        assert_eq!(request.permission, PermissionPosture::ReadOnly);
        assert_same_path(&request.cwd, &launch_dir);
    }
    assert!(
        requests[1]
            .prompt
            .contains(failing.last().expect("failing command program"))
    );
    let forgra_config: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(crate::harness_config::config_path(&root)).unwrap(),
    )
    .unwrap();
    assert_eq!(forgra_config["queue"]["tests"], json!([repaired]));
    let tui_config: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(tui_config_path(&root)).unwrap()).unwrap();
    assert_eq!(tui_config["onboarding"]["model_preset"], json!(preset));
    app.start_onboarding_from_settings();
    assert_eq!(app.onboarding.as_ref().unwrap().model_preset, preset);
    app.onboarding.as_mut().unwrap().model_preset = Default::default();
    app.skip_onboarding();
    drop(app);
    let mut restarted = TuiApp::new(root.clone()).unwrap();
    assert!(restarted.onboarding.is_none());
    restarted.start_onboarding_from_settings();
    assert_eq!(restarted.onboarding.as_ref().unwrap().model_preset, preset);
    assert_eq!(
        tui_config["workflow_overrides"]["plan_implement_review"]["tests"]["commands"],
        json!([repaired])
    );
}

pub(super) fn onboarding_cargo_without_nextest(root: &Utf8Path) -> String {
    #[cfg(windows)]
    let cargo = {
        let path = root.join("cargo.cmd");
        fs::write(
            &path,
            r#"@echo off
echo %*>>calls.txt
if "%1"=="nextest" (
    echo error: no such command: `nextest` 1>&2
    exit /b 101
)
if "%1"=="test" if exist fail-tests exit /b 1
exit /b 0
"#,
        )
        .unwrap();
        path
    };
    #[cfg(unix)]
    let cargo = {
        use std::os::unix::fs::PermissionsExt;
        let path = root.join("cargo");
        fs::write(
            &path,
            r#"#!/bin/sh
echo "$*" >>calls.txt
if [ "$1" = nextest ]; then
    echo 'error: no such command: `nextest`' >&2
    exit 101
fi
if [ "$1" = test ] && [ -f fail-tests ]; then exit 1; fi
exit 0
"#,
        )
        .unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        path
    };
    cargo.to_string()
}

pub(super) async fn run_onboarding_tests_without_harness(
    root: &Utf8Path,
    commands: Vec<Vec<String>>,
) -> TuiApp {
    let mut app = TuiApp::new(root.to_owned()).unwrap();
    let (app_tx, mut app_rx) = mpsc::unbounded_channel();
    app.handle_tui_message(TuiMessage::DoctorFinished(onboarding_doctor_report(
        HarnessKind::Codex,
        true,
    )));
    app.onboarding.as_mut().unwrap().test_commands = commands;
    app.apply_onboarding_with_adapters(&app_tx, HarnessAdapterMap::new());
    receive_and_handle_onboarding_test_run_finished(&mut app, &mut app_rx).await;
    app
}

pub(super) fn onboarding_click(app: &mut TuiApp, action: OnboardingAction) {
    render_to_buffer(app, 140, 40);
    let rect = app
        .layout
        .onboarding_actions
        .iter()
        .find(|(_, a)| *a == action)
        .unwrap_or_else(|| panic!("{action:?} missing"))
        .0;
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        rect.x,
        rect.y,
    ));
}
