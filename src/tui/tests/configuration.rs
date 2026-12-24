use super::*;

#[test]
fn task_label_spans_use_configured_colors_and_muted_unknowns() {
    let palette = ThemePalette::default();
    let definitions = vec![crate::labels::ConfiguredLabel {
        name: "review".to_owned(),
        color: Color::Yellow,
    }];
    let labels = vec!["Review".to_owned(), "unknown".to_owned()];

    let spans = task_label_spans(&labels, &definitions, palette);

    assert_eq!(spans[0].content.as_ref(), "#Review");
    assert_eq!(spans[0].style.fg, Some(Color::Yellow));
    assert!(spans[0].style.add_modifier.contains(Modifier::BOLD));
    assert_eq!(spans[2].content.as_ref(), "#unknown");
    assert_eq!(spans[2].style.fg, Some(palette.muted));
}

#[test]
fn config_token_ids_round_trip() {
    let default_icon_modes = ICON_MODE_INFOS
        .iter()
        .filter(|info| info.default)
        .collect::<Vec<_>>();
    assert_eq!(default_icon_modes.len(), 1);
    assert_eq!(IconMode::default(), default_icon_modes[0].mode);
    for info in ICON_MODE_INFOS {
        assert_eq!(IconMode::from_id(info.id), Some(info.mode));
        assert_eq!(info.mode.id(), info.id);
    }
    for info in THEME_INFOS {
        assert_eq!(ThemePalette::from_id(info.id), Some((info.palette)()));
    }
    for info in FOOTER_FIELD_INFOS {
        assert_eq!(FooterField::from_id(info.id), Some(info.field));
        assert_eq!(info.field.id(), info.id);
    }
}

#[test]
fn passive_settings_actions_do_not_mutate_config_or_local_state() {
    let (_temp, root) = temp_root();
    let owner = test_app(root.clone());
    assert!(owner.owns_workspace());
    let (app_tx, _) = test_channels();
    let mut passive = test_app(root.clone());
    assert!(!passive.owns_workspace());
    passive.open_core_tab(MainView::Settings);

    let initial = (
        passive.remote_push_after_task_delivery,
        passive.github_settings.clone(),
    );
    for action in [
        SettingsAction::GitRemotePushAfterTaskDelivery,
        SettingsAction::GitHubEnabled,
        SettingsAction::GitHubPrMode,
        SettingsAction::GitHubSyncNow,
    ] {
        passive.error_message = None;
        passive.settings.selection = SettingsSelection::Action(action);
        passive.handle_settings_key_with_tx(
            KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
            &app_tx,
        );
        assert_eq!(
            (
                passive.remote_push_after_task_delivery,
                passive.github_settings.clone(),
            ),
            initial,
            "{action:?}"
        );
        assert!(!passive.github_sync_pending, "{action:?}");
        assert_passive_error(&passive);
    }

    passive.max_active_tasks = MIN_MAX_ACTIVE_TASKS;
    passive.max_active_tasks_config = Some(MIN_MAX_ACTIVE_TASKS);
    passive.dashboard_max_age_hours = 7;
    passive.dashboard_max_age_hours_config = Some(7);
    let numeric_initial = (
        passive.max_active_tasks,
        passive.max_active_tasks_config,
        passive.dashboard_max_age_hours,
        passive.dashboard_max_age_hours_config,
    );
    for (action, key) in [
        (SettingsAction::MaxActiveTasks, KeyCode::Right),
        (SettingsAction::MaxActiveTasks, KeyCode::Enter),
        (SettingsAction::DashboardTaskAge, KeyCode::Right),
        (SettingsAction::DashboardTaskAge, KeyCode::Enter),
    ] {
        passive.error_message = None;
        passive.settings.selection = SettingsSelection::Action(action);
        passive.handle_settings_key_with_tx(KeyEvent::new(key, KeyModifiers::NONE), &app_tx);
        assert_eq!(
            (
                passive.max_active_tasks,
                passive.max_active_tasks_config,
                passive.dashboard_max_age_hours,
                passive.dashboard_max_age_hours_config,
            ),
            numeric_initial,
            "{action:?} {key:?}"
        );
        assert_passive_error(&passive);
    }

    assert!(
        !tui_config_path(&root).exists(),
        "passive settings actions must not create tui config"
    );
    assert!(
        !crate::harness_config::config_path(&root).exists(),
        "passive settings actions must not create Forgra config"
    );
}

#[test]
fn missing_footer_config_uses_defaults() {
    let (_temp, root) = temp_root();

    let (config, warning) = load_tui_config(&root);

    assert!(warning.is_none());
    assert_eq!(config.footer.fields, default_footer_fields());
    assert_eq!(
        config.footer.right_fields,
        [FooterField::Worktrees, FooterField::HarnessLimits]
    );
    assert_eq!(
        &config.footer.fields[..3],
        [
            FooterField::Workspace,
            FooterField::GitBranch,
            FooterField::GitStatus
        ]
    );
    assert!(!config.footer.fields.contains(&FooterField::DoctorStatus));
    assert!(!config.footer.fields.contains(&FooterField::Worktrees));
    assert!(!config.footer.fields.contains(&FooterField::HarnessLimits));
    assert!(!config.footer.fields.contains(&FooterField::Harness));
    assert_eq!(config.footer.model_label, None);
    assert_eq!(config.composer.mode, ComposerMode::Workflow);
    assert_eq!(config.composer.workflow_id, "plan_implement_review");
    assert_eq!(
        config.composer.interactive_harness,
        InteractiveHarness::Codex
    );
    assert_eq!(
        config.composer.interactive_preset,
        InteractivePreset::Default
    );
    assert_eq!(config.panes.max_auto_open, DEFAULT_MAX_AUTO_OPEN_PANES);
    assert_eq!(config.tasks.max_active, None);
    assert_eq!(config.tasks.dashboard_max_age_hours, None);
    assert_eq!(
        effective_max_active_tasks(config.tasks.max_active),
        default_max_active_tasks()
    );
    assert_eq!(
        effective_dashboard_max_age_hours(config.tasks.dashboard_max_age_hours),
        DEFAULT_DASHBOARD_MAX_AGE_HOURS
    );
    assert_eq!(config.labels, default_label_definitions());
}

#[test]
fn label_definitions_config_parses_and_saves() {
    let config = parse_tui_config(
        r##"{
            "labels": [
                {"name": " review ", "color": "yellow"},
                {"name": "blocked", "color": "#ff5555"},
                {"name": "REVIEW", "color": "blue"}
            ]
        }"##,
    )
    .unwrap();

    assert_eq!(config.labels.len(), 2);
    assert_eq!(config.labels[0].name, "review");
    assert_eq!(config.labels[0].color, Color::Yellow);
    assert_eq!(config.labels[1].name, "blocked");
    assert_eq!(config.labels[1].color, Color::Rgb(255, 85, 85));

    let (_temp, root) = temp_root();
    write_tui_config(&root, r#"{"icons":"ascii","tasks":{"max_active":1}}"#);
    save_tui_label_definitions_config(&root, &config.labels).unwrap();
    let value: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(tui_config_path(&root)).unwrap()).unwrap();

    assert_eq!(value["icons"], "ascii");
    assert_eq!(value["tasks"]["max_active"], 1);
    assert_eq!(value["labels"][0]["name"], "review");
    assert_eq!(value["labels"][0]["color"], "yellow");
    assert_eq!(value["labels"][1]["name"], "blocked");
    assert_eq!(value["labels"][1]["color"], "#ff5555");

    save_tui_label_definitions_config(&root, &[]).unwrap();
    let value: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(tui_config_path(&root)).unwrap()).unwrap();
    assert_eq!(value["labels"], json!([]));
}

#[test]
fn footer_config_parses_harness_limits_field() {
    let config = parse_tui_config(r#"{"footer":{"fields":["harness_limits"]}}"#).unwrap();

    assert_eq!(config.footer.fields, [FooterField::HarnessLimits]);
    assert!(config.footer.right_fields.is_empty());
}

#[test]
fn footer_config_parses_right_fields() {
    let ids = FOOTER_FIELD_INFOS
        .iter()
        .map(|info| format!(r#""{}""#, info.id))
        .collect::<Vec<_>>()
        .join(",");
    let config = parse_tui_config(&format!(r#"{{"footer":{{"right_fields":[{ids}]}}}}"#)).unwrap();

    let expected = FOOTER_FIELD_INFOS
        .iter()
        .map(|info| info.field)
        .collect::<Vec<_>>();
    assert_eq!(config.footer.right_fields, expected);
    assert_eq!(config.footer.fields, default_footer_fields());
}

#[test]
fn retired_task_config_keys_are_rejected() {
    for config in [
        r#"{"tasks":{"auto_open_output":true}}"#,
        r#"{"tasks":{"auto_dependency_checks":false}}"#,
        r#"{"tasks":{"auto_triage":false}}"#,
        r#"{"tasks":{"backlog_auto_triage":true}}"#,
    ] {
        assert!(parse_tui_config(config).is_err(), "{config}");
    }
}

#[test]
fn run_max_active_config_defaults_parses_and_validates() {
    let limit = crate::runtime_config::available_cpus();
    assert_eq!(
        parse_tui_config(&json!({"tasks":{"max_active":limit}}).to_string())
            .unwrap()
            .tasks
            .max_active,
        Some(limit)
    );
    let valid = parse_tui_config(r#"{"tasks":{"max_active":1}}"#).unwrap();

    assert_eq!(parse_tui_config("{}").unwrap().tasks.max_active, None);
    assert_eq!(valid.tasks.max_active, Some(1));
    assert!(parse_tui_config(r#"{"tasks":{"max_active":0}}"#).is_err());
    assert!(parse_tui_config(&format!(r#"{{"tasks":{{"max_active":{}}}}}"#, limit + 1)).is_err());
}

#[test]
fn run_dashboard_max_age_config_defaults_parses_and_validates() {
    assert_eq!(
        effective_dashboard_max_age_hours(
            parse_tui_config("{}")
                .unwrap()
                .tasks
                .dashboard_max_age_hours
        ),
        DEFAULT_DASHBOARD_MAX_AGE_HOURS
    );
    for value in [0, 12, 168] {
        let config = parse_tui_config(&format!(
            r#"{{"tasks":{{"dashboard_max_age_hours":{value}}}}}"#
        ))
        .unwrap();
        assert_eq!(config.tasks.dashboard_max_age_hours, Some(value));
        assert_eq!(
            effective_dashboard_max_age_hours(config.tasks.dashboard_max_age_hours),
            value
        );
    }
    assert!(parse_tui_config(r#"{"tasks":{"dashboard_max_age_hours":169}}"#).is_err());
}

#[test]
fn removed_auto_open_output_config_loads_with_warning_and_defaults() {
    let (_temp, root) = temp_root();
    write_tui_config(&root, r#"{"tasks":{"auto_open_output":"no"}}"#);

    let (config, warning) = load_tui_config(&root);

    assert_eq!(config, TuiConfig::invalid_config_fallback());
    assert!(warning.is_some());
}

#[test]
fn footer_config_preserves_field_order_and_model_label() {
    let config = parse_tui_config(
        r#"{
            "footer": {
                "fields": ["message", "workspace_path", "workspace", "view", "workflow", "doctor_status", "model"],
                "model_label": "gpt-test"
            }
        }"#,
    )
    .unwrap();

    assert_eq!(
        config.footer.fields,
        [
            FooterField::Message,
            FooterField::WorkspacePath,
            FooterField::Workspace,
            FooterField::View,
            FooterField::Workflow,
            FooterField::DoctorStatus,
            FooterField::Model
        ]
    );
    assert!(!config.footer.fields.contains(&FooterField::Worktrees));
    assert_eq!(config.footer.model_label.as_deref(), Some("gpt-test"));
}

#[test]
fn doctor_pane_renders_config_trust_warnings() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.doctor_pending = false;
    app.doctor_report = Some(DoctorReport {
        tools: Vec::new(),
        harnesses: Vec::new(),
        config_trust_warnings: vec!["untrusted repo Codex dangerous config ignored".to_owned()],
        recent_crashes: Vec::new(),
    });
    app.open_core_tab(MainView::Doctor);

    let text = render_to_text(&mut app, 100, 24);

    assert!(text.contains("Config Trust"), "{text}");
    assert!(
        text.contains("untrusted repo Codex dangerous config ignored"),
        "{text}"
    );
}

#[test]
fn footer_view_and_workflow_remain_configurable() {
    let (_temp, root) = temp_root();
    write_tui_config(&root, r#"{"footer":{"fields":["view","workflow"]}}"#);
    let mut app = test_app(root);

    let text = render_to_text(&mut app, 90, 12);
    let footer = text.lines().nth(11).unwrap();

    assert!(footer.contains("Dashboard"));
    assert!(footer.contains("plan_implement_review"));
}

#[test]
fn composer_config_parses_targets_presets_and_effort() {
    let config = parse_tui_config(
        r#"{
            "composer": {
                "mode": "interactive",
                "workflow": "plan_implement_review",
                "interactive_harness": "antigravity",
                "interactive_preset": "plan",
                "targets": {
                    "codex": {
                        "model": "gpt-5",
                        "effort": "high",
                        "model_presets": ["gpt-5", "gpt-5-codex"]
                    },
                    "antigravity": {
                        "model": "Gemini 4 Neon",
                        "effort": "High"
                    }
                }
            }
        }"#,
    )
    .unwrap();

    assert_eq!(config.composer.mode, ComposerMode::Interactive);
    assert_eq!(
        config.composer.interactive_harness,
        InteractiveHarness::Antigravity
    );
    assert_eq!(config.composer.interactive_preset, InteractivePreset::Plan);
    let codex = config
        .composer
        .targets
        .get(&InteractiveHarness::Codex)
        .unwrap();
    assert_eq!(codex.model.as_deref(), Some("gpt-5"));
    assert_eq!(codex.effort.as_deref(), Some("high"));
    assert_eq!(codex.model_presets, ["gpt-5", "gpt-5-codex"]);
    assert!(config.composer.role_overrides.is_empty());
}

#[test]
fn tui_config_projects_github_settings_from_connectors() {
    let config = parse_tui_config(
        r#"{
            "connectors": {
                "default_tracker": "github-work",
                "default_code_host": "github-prs",
                "trackers": {
                    "github-work": {
                        "enabled": true,
                        "provider": "github",
                        "repo": "owner/issues",
                        "sync_interval_minutes": 45,
                        "auto_start_label": "forgra",
                        "default_workflow_id": "ask",
                        "default_issue_create_labels": ["triage"]
                    }
                },
                "code_hosts": {
                    "github-prs": {
                        "enabled": true,
                        "provider": "github",
                        "repo": "owner/code",
                        "pr_mode": "direct_apply",
                        "base_branch": "release"
                    }
                }
            }
        }"#,
    )
    .unwrap();

    assert!(config.github.enabled);
    assert_eq!(
        config.github.repo.as_ref().map(GitHubRepo::slug).as_deref(),
        Some("owner/issues")
    );
    assert_eq!(config.github.sync_interval_minutes, 45);
    assert_eq!(config.github.auto_start_label.as_deref(), Some("forgra"));
    assert_eq!(config.github.default_workflow_id, "ask");
    assert_eq!(
        config.github.default_issue_create_labels,
        vec!["triage".to_owned()]
    );
    assert_eq!(config.github.pr_mode, GitHubPrMode::DirectApply);
    assert_eq!(config.github.pr_base_branch.as_deref(), Some("release"));
}

#[test]
fn tui_config_projects_github_pr_settings_without_github_tracker() {
    let config = parse_tui_config(
        r#"{
            "connectors": {
                "default_tracker": "linear-main",
                "default_code_host": "github-prs",
                "trackers": {
                    "linear-main": {
                        "enabled": true,
                        "provider": "linear",
                        "team": "ENG"
                    }
                },
                "code_hosts": {
                    "github-prs": {
                        "enabled": true,
                        "provider": "github",
                        "repo": "owner/code",
                        "pr_mode": "direct_apply",
                        "base_branch": "release"
                    }
                }
            }
        }"#,
    )
    .unwrap();

    assert!(!config.github.enabled);
    assert_eq!(
        config.github.repo.as_ref().map(GitHubRepo::slug).as_deref(),
        Some("owner/code")
    );
    assert_eq!(config.github.pr_mode, GitHubPrMode::DirectApply);
    assert_eq!(config.github.pr_base_branch.as_deref(), Some("release"));
}

#[test]
fn tui_config_rejects_removed_github_root() {
    let error = parse_tui_config(r#"{"github":{"repo":"owner/repo"}}"#).unwrap_err();

    assert!(error.to_string().contains("unknown field `github`"));
}

#[test]
fn removed_tui_composer_config_keys_are_rejected() {
    let interactive_agent = parse_tui_config(
        r#"{
            "unknown": true,
            "composer": {
                "interactive_agent": "antigravity",
                "unknown": "ignored"
            }
        }"#,
    )
    .unwrap_err();
    assert!(interactive_agent.to_string().contains("unknown field"));

    let role_overrides = parse_tui_config(
        r#"{
            "composer": {
                "role_overrides": {
                    "review": { "harness": "antigravity" }
                }
            }
        }"#,
    )
    .unwrap_err();
    assert!(
        role_overrides
            .to_string()
            .contains("unknown field `role_overrides`")
    );
}

#[test]
fn composer_config_accepts_custom_target_specific_effort() {
    let config = parse_tui_config(
        r#"{
            "composer": {
                "targets": {
                    "antigravity": { "effort": "xhigh" }
                }
            }
        }"#,
    )
    .unwrap();

    assert_eq!(
        config
            .composer
            .targets
            .get(&InteractiveHarness::Antigravity)
            .and_then(|target| target.effort.as_deref()),
        Some("xhigh")
    );
}

#[test]
fn panes_config_accepts_valid_max_auto_open() {
    let config = parse_tui_config(r#"{"panes":{"max_auto_open":12}}"#).unwrap();

    assert_eq!(config.panes.max_auto_open, 12);
}

#[test]
fn workflow_overrides_config_parses_and_saves() {
    let config = parse_tui_config(
        r#"{
            "workflow_overrides": {
                "plan_implement_review": {
                    "plan": {
                        "harness": "antigravity",
                        "model": "Gemini 4 Neon",
                        "effort": "high",
                        "approval_policy": "ask_user",
                        "skill": "grill-me",
                        "automation": "auto"
                    },
                    "review": {
                        "approval_policy": "auto",
                        "skill": null
                    },
                    "run_tests": {
                        "approval_policy": "full_access",
                        "commands": [["cargo", "test"], ["cargo", "fmt", "--check"]]
                    }
                }
            }
        }"#,
    )
    .unwrap();

    let plan = config
        .workflow_overrides
        .get("plan_implement_review")
        .unwrap()
        .get("plan")
        .unwrap();
    assert_eq!(plan.harness, Some(HarnessKind::Antigravity));
    assert_eq!(plan.model.as_deref(), Some("Gemini 4 Neon"));
    assert_eq!(plan.effort.as_deref(), Some("high"));
    assert_eq!(plan.approval_policy, Some(ApprovalPolicy::AskUser));
    assert_eq!(
        plan.skill,
        Some(StepSkillOverride::Skill("grill-me".to_owned()))
    );
    assert_eq!(plan.automation, Some(StepAutomationMode::Automatic));
    let review = config
        .workflow_overrides
        .get("plan_implement_review")
        .unwrap()
        .get("review")
        .unwrap();
    assert_eq!(review.skill, Some(StepSkillOverride::None));
    assert_eq!(review.approval_policy, Some(ApprovalPolicy::Auto));
    let run_tests = config
        .workflow_overrides
        .get("plan_implement_review")
        .unwrap()
        .get("run_tests")
        .unwrap();
    assert_eq!(
        run_tests.commands.as_ref().unwrap(),
        &vec![
            vec!["cargo".to_owned(), "test".to_owned()],
            vec!["cargo".to_owned(), "fmt".to_owned(), "--check".to_owned()],
        ]
    );
    assert_eq!(run_tests.approval_policy, Some(ApprovalPolicy::FullAccess));

    let (_temp, root) = temp_root();
    write_tui_config(&root, r#"{"icons":"ascii"}"#);
    save_tui_workflow_overrides_config(&root, &config.workflow_overrides).unwrap();
    let value: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(tui_config_path(&root)).unwrap()).unwrap();

    assert_eq!(value["icons"], "ascii");
    assert_eq!(
        value["workflow_overrides"]["plan_implement_review"]["plan"]["harness"],
        "antigravity"
    );
    assert_eq!(
        value["workflow_overrides"]["plan_implement_review"]["plan"]["automation"],
        "auto"
    );
    assert_eq!(
        value["workflow_overrides"]["plan_implement_review"]["plan"]["approval_policy"],
        "ask_user"
    );
    assert_eq!(
        value["workflow_overrides"]["plan_implement_review"]["review"]["approval_policy"],
        "auto"
    );
    assert_eq!(
        value["workflow_overrides"]["plan_implement_review"]["run_tests"]["approval_policy"],
        "full_access"
    );
    assert!(
        value["workflow_overrides"]["plan_implement_review"]["plan"]
            .get("bypass")
            .is_none()
    );
    assert_eq!(
        value["workflow_overrides"]["plan_implement_review"]["plan"]["skill"],
        "grill-me"
    );
    assert_eq!(
        value["workflow_overrides"]["plan_implement_review"]["review"]["skill"],
        serde_json::Value::Null
    );
    assert_eq!(
        value["workflow_overrides"]["plan_implement_review"]["run_tests"]["commands"][0][1],
        "test"
    );
}

#[test]
fn workflow_overrides_config_rejects_invalid_approval_policy() {
    assert!(
        parse_tui_config(
            r#"{"workflow_overrides":{"ask":{"ask":{"approval_policy":"sometimes"}}}}"#,
        )
        .is_err()
    );
}

#[test]
fn workflow_overrides_config_replan_automation_round_trips_independently() {
    let config = parse_tui_config(
        r#"{
            "workflow_overrides": {
                "plan_implement_review": {
                    "plan": { "automation": "auto" },
                    "replan": { "automation": "manual" }
                }
            }
        }"#,
    )
    .unwrap();
    let steps = config
        .workflow_overrides
        .get("plan_implement_review")
        .unwrap();
    assert_eq!(
        steps.get("plan").unwrap().automation,
        Some(StepAutomationMode::Automatic)
    );
    assert_eq!(
        steps.get("replan").unwrap().automation,
        Some(StepAutomationMode::Manual)
    );

    let (_temp, root) = temp_root();
    write_tui_config(&root, "{}");
    save_tui_workflow_overrides_config(&root, &config.workflow_overrides).unwrap();
    let value: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(tui_config_path(&root)).unwrap()).unwrap();
    assert_eq!(
        value["workflow_overrides"]["plan_implement_review"]["plan"]["automation"],
        "auto"
    );
    assert_eq!(
        value["workflow_overrides"]["plan_implement_review"]["replan"]["automation"],
        "manual"
    );

    assert!(
        parse_tui_config(
            r#"{"workflow_overrides":{"plan_implement_review":{"replan":{"automation":"sometimes"}}}}"#,
        )
        .is_err()
    );
    assert!(
        parse_tui_config(
            r#"{"workflow_overrides":{"plan_implement_review":{"replan":{"automation":"automatic"}}}}"#,
        )
        .is_err()
    );
}

#[test]
fn workflow_git_delivery_config_parses_normalizes_and_saves() {
    let config = parse_tui_config(
        r#"{
            "workflow_git_delivery": {
                "plan_implement_review": {
                    "branch_mode": "current_branch",
                    "push": false,
                    "pull_request": true
                },
                "ask": {
                    "branch_mode": "task_branch",
                    "push": false,
                    "pull_request": false
                }
            }
        }"#,
    )
    .unwrap();

    assert_eq!(
        config.workflow_git_delivery["plan_implement_review"],
        TaskDeliveryOptions::pull_request()
    );
    assert_eq!(
        config.workflow_git_delivery["ask"],
        TaskDeliveryOptions::task_branch(false)
    );

    let (_temp, root) = temp_root();
    write_tui_config(&root, r#"{"icons":"ascii"}"#);
    save_tui_workflow_git_delivery_config(&root, &config.workflow_git_delivery).unwrap();
    let value: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(tui_config_path(&root)).unwrap()).unwrap();

    assert_eq!(value["icons"], "ascii");
    assert_eq!(
        value["workflow_git_delivery"]["plan_implement_review"]["branch_mode"],
        "task_branch"
    );
    assert_eq!(
        value["workflow_git_delivery"]["plan_implement_review"]["push"],
        true
    );
    assert_eq!(
        value["workflow_git_delivery"]["plan_implement_review"]["pull_request"],
        true
    );
    assert_eq!(
        value["workflow_git_delivery"]["ask"]["branch_mode"],
        "task_branch"
    );
    assert_eq!(value["workflow_git_delivery"]["ask"]["push"], false);
}

#[test]
fn workflow_overrides_config_accepts_blank_commands_and_rejects_empty_arguments() {
    let config = parse_tui_config(
        r#"{
            "workflow_overrides": {
                "plan_implement_review": {
                    "run_tests": {
                        "commands": [[]]
                    }
                }
            }
        }"#,
    )
    .unwrap();

    let commands = config
        .workflow_overrides
        .get("plan_implement_review")
        .unwrap()
        .get("run_tests")
        .unwrap()
        .commands
        .as_ref()
        .unwrap();
    assert_eq!(commands, &vec![Vec::<String>::new()]);

    let error = parse_tui_config(
        r#"{
            "workflow_overrides": {
                "plan_implement_review": {
                    "run_tests": {
                        "commands": [["cargo", ""]]
                    }
                }
            }
        }"#,
    )
    .unwrap_err();
    assert!(
        format!("{error:#}").contains("command arguments cannot be empty"),
        "{error:#}"
    );
}

#[test]
fn removed_input_guard_config_values_are_rejected() {
    for value in [
        json!(5001),
        json!("legacy"),
        json!(true),
        serde_json::Value::Null,
        json!([500]),
        json!({"milliseconds": 500}),
    ] {
        let raw = json!({"input_guards": {"dialog_accept_ms": value}}).to_string();
        assert!(parse_tui_config(&raw).is_err());
    }

    let removed = parse_tui_config(
        r#"{"input_guards":{"composer_idle_ms":1200,"dialog_accept_ms":"legacy"}}"#,
    )
    .unwrap_err();
    assert!(removed.to_string().contains("unknown field `input_guards`"));
}

#[test]
fn saving_composer_config_preserves_existing_fields() {
    let (_temp, root) = temp_root();
    write_tui_config(
        &root,
        r#"{"icons":"ascii","footer":{"fields":["workspace"]}}"#,
    );
    let mut composer = ComposerConfig {
        mode: ComposerMode::Interactive,
        workflow_id: "plan_implement_review".to_owned(),
        interactive_harness: InteractiveHarness::Antigravity,
        interactive_preset: InteractivePreset::Review,
        targets: BTreeMap::new(),
        role_overrides: BTreeMap::new(),
    };
    composer.targets.insert(
        InteractiveHarness::Antigravity,
        ComposerTargetConfig {
            agent_selection: Default::default(),
            model: Some("Gemini 4 Neon".to_owned()),
            effort: Some("high".to_owned()),
            codex_service_tier: None,
            model_presets: vec!["Gemini 4 Neon".to_owned()],
        },
    );
    composer.role_overrides.insert(
        HarnessRole::WorkflowReview,
        HarnessProfile {
            opencode_agent: None,
            harness: HarnessKind::Antigravity,
            model: Some("Gemini 4 Neon".to_owned()),
            effort: Some("none".to_owned()),
            codex_service_tier: None,
            codex_sandbox: None,
            approval_policy: None,
        },
    );
    composer.role_overrides.insert(
        HarnessRole::Git,
        HarnessProfile {
            opencode_agent: None,
            harness: HarnessKind::Codex,
            model: None,
            effort: None,
            codex_service_tier: None,
            codex_sandbox: None,
            approval_policy: Some(ApprovalPolicy::FullAccess),
        },
    );

    save_tui_composer_config(&root, &composer).unwrap();
    let text = fs::read_to_string(tui_config_path(&root)).unwrap();
    let value: serde_json::Value = serde_json::from_str(&text).unwrap();

    assert_eq!(value["icons"], "ascii");
    assert_eq!(value["footer"]["fields"][0], "workspace");
    assert_eq!(value["composer"]["mode"], "interactive");
    assert_eq!(value["composer"]["interactive_harness"], "antigravity");
    assert_eq!(value["composer"]["interactive_preset"], "default");
    assert_eq!(
        value["composer"]["targets"]["antigravity"]["effort"],
        "high"
    );
    assert!(value["composer"].get("role_overrides").is_none());
}

#[test]
fn saving_run_config_preserves_existing_current_fields() {
    let (_temp, root) = temp_root();
    write_tui_config(
        &root,
        r#"{"icons":"ascii","footer":{"fields":["workspace"]},"tasks":{"dashboard_max_age_hours":2}}"#,
    );

    save_tui_task_config(
        &root,
        TaskConfig {
            max_active: Some(1),
            dashboard_max_age_hours: Some(0),
        },
    )
    .unwrap();
    let value: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(tui_config_path(&root)).unwrap()).unwrap();

    assert_eq!(value["icons"], "ascii");
    assert_eq!(value["footer"]["fields"][0], "workspace");
    assert_eq!(value["tasks"]["max_active"], 1);
    assert_eq!(value["tasks"]["dashboard_max_age_hours"], 0);

    save_tui_task_config(
        &root,
        TaskConfig {
            max_active: None,
            dashboard_max_age_hours: None,
        },
    )
    .unwrap();
    let value: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(tui_config_path(&root)).unwrap()).unwrap();
    assert!(value["tasks"].get("max_active").is_none());
    assert!(value["tasks"].get("dashboard_max_age_hours").is_none());
}

#[test]
fn git_config_defaults_enabled_parses_disabled_and_saves() {
    let default_config = parse_tui_config("{}").unwrap();
    assert!(default_config.git.remote_push_after_task_delivery);

    let explicit =
        parse_tui_config(r#"{"git":{"remote_push_after_task_delivery":false}}"#).unwrap();
    assert!(!explicit.git.remote_push_after_task_delivery);

    let (_temp, root) = temp_root();
    write_tui_config(
        &root,
        r#"{"icons":"ascii","git":{"remote_push_after_task_delivery":false}}"#,
    );
    save_tui_git_config(
        &root,
        GitConfig {
            remote_push_after_task_delivery: true,
        },
    )
    .unwrap();
    let value: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(tui_config_path(&root)).unwrap()).unwrap();

    assert_eq!(value["icons"], "ascii");
    assert_eq!(value["git"]["remote_push_after_task_delivery"], true);
}

#[test]
fn tui_config_fault_before_persist_preserves_existing_file() {
    let (_temp, root) = temp_root();
    let old_bytes = br#"{"icons":"ascii","git":{"remote_push_after_task_delivery":false}}"#;
    let path = tui_config_path(&root);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, old_bytes).unwrap();

    let _fault = set_before_persist_fault_hook({
        let path = path.clone();
        move |persist_path| {
            if persist_path == path.as_std_path() {
                anyhow::bail!("injected TUI config persist failure");
            }
            Ok(())
        }
    });

    let error = save_tui_git_config(
        &root,
        GitConfig {
            remote_push_after_task_delivery: true,
        },
    )
    .unwrap_err();
    let error = format!("{error:#}");

    assert!(
        error.contains("injected TUI config persist failure"),
        "{error}"
    );
    assert_eq!(fs::read(path).unwrap(), old_bytes.to_vec());
}

#[test]
fn unrelated_config_saves_reject_arbitrary_legacy_dialog_accept_values() {
    let (_temp, root) = temp_root();
    for legacy in [
        json!(500),
        json!("legacy"),
        json!(false),
        serde_json::Value::Null,
        json!([1, 2]),
        json!({"old": true}),
    ] {
        let original = json!({
            "icons": "ascii",
            "input_guards": {"other": 7, "dialog_accept_ms": legacy},
        });
        write_tui_config(&root, &original.to_string());

        let before = fs::read_to_string(tui_config_path(&root)).unwrap();
        assert!(
            save_tui_git_config(
                &root,
                GitConfig {
                    remote_push_after_task_delivery: true,
                },
            )
            .is_err()
        );
        assert_eq!(fs::read_to_string(tui_config_path(&root)).unwrap(), before);
    }
}

#[test]
fn unrelated_config_saves_reject_removed_input_guard_keys() {
    let (_temp, root) = temp_root();
    write_tui_config(
        &root,
        r#"{"icons":"ascii","input_guards":{"other":7,"composer_idle_ms":900}}"#,
    );

    let error = save_tui_git_config(
        &root,
        GitConfig {
            remote_push_after_task_delivery: true,
        },
    )
    .unwrap_err();

    assert!(error.to_string().contains("unknown field `input_guards`"));
}

#[test]
fn theme_config_accepts_built_in_themes() {
    let default_config = parse_tui_config("{}").unwrap();
    assert_eq!(default_config.theme_id, default_theme_id());
    assert_eq!(default_config.theme, default_theme_palette());

    for info in THEME_INFOS {
        let config = parse_tui_config(&format!(r#"{{"theme":"{}"}}"#, info.id)).unwrap();
        assert_eq!(config.theme_id, info.id);
        assert_eq!(config.theme, (info.palette)());
    }
}

#[test]
fn theme_config_accepts_color_overrides_and_hex_colors() {
    let config = parse_tui_config(
        r##"{
            "theme": "light",
            "colors": {
                "accent": "cyan",
                "muted": "#112233",
                "error": "#ff5555",
                "composer_bg": "#101112",
                "composer_hint": "dark gray",
                "footer_bg": "#121314",
                "diff_add_bg": "#002200",
                "diff_modify_bg": "#222200",
                "diff_delete_bg": "#220000"
            }
        }"##,
    )
    .unwrap();

    assert_eq!(config.theme.accent, Color::Cyan);
    assert_eq!(config.theme.activity_summary, Color::Rgb(17, 34, 51));
    assert_eq!(config.theme.error, Color::Rgb(255, 85, 85));
    assert_eq!(config.theme.composer_bg, Color::Rgb(16, 17, 18));
    assert_eq!(config.theme.composer_hint, Color::DarkGray);
    assert_eq!(config.theme.footer_bg, Color::Rgb(18, 19, 20));
    assert_eq!(config.theme.diff_add_bg, Color::Rgb(0, 34, 0));
    assert_eq!(config.theme.diff_modify_bg, Color::Rgb(34, 34, 0));
    assert_eq!(config.theme.diff_delete_bg, Color::Rgb(34, 0, 0));
}

#[test]
fn invalid_tui_config_falls_back_with_specific_warning() {
    let (_temp, root) = temp_root();
    for (input, expected) in [
        ("{not json", "TUI config ignored"),
        (
            r#"{"panes":{"max_auto_open":13}}"#,
            "panes.max_auto_open must be between 1 and 12",
        ),
        (
            r#"{"footer":{"fields":["workspace","unknown"]}}"#,
            "unknown footer field",
        ),
        (r#"{"theme":"solarized"}"#, "unknown theme"),
        (r#"{"colors":{"unknown":"red"}}"#, "unknown color token"),
        (
            r##"{"colors":{"accent":"#zzzzzz"}}"##,
            "invalid color value",
        ),
    ] {
        write_tui_config(&root, input);
        let (config, warning) = load_tui_config(&root);
        assert_eq!(config, TuiConfig::invalid_config_fallback(), "{input}");
        assert!(
            warning.as_deref().is_some_and(|w| w.contains(expected)),
            "{input} {warning:?}"
        );
    }
}

#[test]
fn git_diff_changed_word_tints_follow_theme_layouts_and_overrides_without_io() {
    for layout in [GitDiffLayoutMode::Split, GitDiffLayoutMode::Unified] {
        let (_temp, root) = temp_root();
        let mut app = test_app(root);
        let mut tab = synthetic_diff_tab(synthetic_diff_document(
            &["let flag = true;"],
            &["let flag = false;"],
        ));
        tab.layout_mode = layout;
        app.push_tab(MainTabKind::GitDiff(tab));
        let _guard = super::super::guarded_fs::forbid_io();
        for (palette, deleted_line, added_line, deleted_word, added_word) in diff_word_tint_cases()
        {
            app.palette = palette;
            app.service_diffs();
            finish_diff_loads(&mut app);
            for _ in 0..2 {
                let buffer = render_to_buffer(&mut app, 120, 24);
                let row_areas = app
                    .layout
                    .git_diff_row_hits
                    .iter()
                    .map(|hit| hit.area)
                    .collect::<Vec<_>>();
                assert!(!row_areas.is_empty());
                let symbols_with_bg = |background: Color| {
                    let mut symbols = String::new();
                    for area in &row_areas {
                        for y in area.y..area.y + area.height {
                            for x in area.x..area.x + area.width {
                                let cell = &buffer[(x, y)];
                                if cell.bg == background {
                                    symbols.push_str(cell.symbol());
                                }
                            }
                        }
                    }
                    symbols
                };
                assert!(
                    symbols_with_bg(deleted_line).contains("let flag = "),
                    "deleted line background changed for {layout:?} {palette:?}"
                );
                assert!(
                    symbols_with_bg(added_line).contains("let flag = "),
                    "added line background changed for {layout:?} {palette:?}"
                );
                assert!(
                    symbols_with_bg(deleted_word).contains('t'),
                    "deleted word background changed for {layout:?} {palette:?}"
                );
                assert!(
                    symbols_with_bg(added_word).contains('f'),
                    "added word background changed for {layout:?} {palette:?}"
                );
            }
        }
    }
}

#[test]
fn config_warning_is_rendered_non_blocking() {
    let (_temp, root) = temp_root();
    write_tui_config(&root, "{not json");
    let mut app = test_app(root);

    let text = render_to_text(&mut app, 100, 20);

    assert!(text.contains("TUI config ignored"));
    app.open_core_tab(MainView::Settings);
    let text = render_to_text(&mut app, 100, 20);
    assert!(text.contains("Settings"));
}

#[test]
fn refresh_key_reloads_tui_config() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());

    write_tui_config(
        &root,
        r#"{"icons":"ascii","theme":"light","footer":{"fields":["workspace_path"]}}"#,
    );
    app.open_core_tab(MainView::Settings);
    app.handle_key(
        KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(app.icon_mode, IconMode::Ascii);
    assert_eq!(app.palette, ThemePalette::light());
    assert_eq!(app.footer_config.fields, [FooterField::WorkspacePath]);
}

#[test]
fn settings_invalid_forgra_config_blocks_profile_edit() {
    let (_temp, root) = temp_root();
    write_forgra_config(&root, "{not json");
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    app.open_core_tab(MainView::Settings);
    app.settings.selected_column = SettingsColumn::Model;
    app.settings.popover = Some(SettingsPopover::Model {
        value: "sonnet".to_owned(),
        selected_entry: None,
    });

    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert!(
        app.error_message
            .as_deref()
            .is_some_and(|message| message.contains("Forgra config save failed"))
    );
    assert_eq!(
        fs::read_to_string(forgra_config_path(&root)).unwrap(),
        "{not json"
    );
}

#[test]
fn workflow_composer_progressive_layout_recalculates_on_resize_and_config_without_io() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    let workflow_id = app.composer.workflow_id.clone();
    let graph = app.workflow_graph_for_id(&workflow_id).unwrap();
    let step_index = |step_id: &str| {
        graph
            .steps()
            .iter()
            .position(|step| step.id == step_id)
            .unwrap()
    };
    let resolver = app.composer_workflow_layout_resolver(&workflow_id, &graph);
    let plan_tight = resolver.layout(
        &graph,
        &workflow_composer_density_vector(
            &graph,
            ComposerWorkflowLabelDensity::Minimal,
            &[("plan", ComposerWorkflowLabelDensity::Tight)],
        ),
    );
    let all_tight = resolver.layout(
        &graph,
        &vec![ComposerWorkflowLabelDensity::Tight; graph.steps().len()],
    );
    let all_minimal = resolver.layout(
        &graph,
        &vec![ComposerWorkflowLabelDensity::Minimal; graph.steps().len()],
    );
    let all_full = resolver.layout(
        &graph,
        &vec![ComposerWorkflowLabelDensity::Full; graph.steps().len()],
    );
    let minimal_width = composer_workflow_preview_content_width_for_test(&graph, &all_minimal);
    let plan_tight_width = composer_workflow_preview_content_width_for_test(&graph, &plan_tight);
    let all_tight_width = composer_workflow_preview_content_width_for_test(&graph, &all_tight);
    let full_width = composer_workflow_preview_content_width_for_test(&graph, &all_full);
    let minimal_terminal =
        terminal_width_for_composer_workflow_preview_content(&mut app, minimal_width);
    let plan_tight_terminal =
        terminal_width_for_composer_workflow_preview_content(&mut app, plan_tight_width);
    let all_tight_terminal =
        terminal_width_for_composer_workflow_preview_content(&mut app, all_tight_width);
    let full_terminal = terminal_width_for_composer_workflow_preview_content(&mut app, full_width);

    let _guard = super::super::guarded_fs::forbid_io();
    let cold = render_to_buffer(&mut app, plan_tight_terminal, 30);
    assert_eq!(
        usize::from(app.layout.composer_workflow_preview_area.unwrap().width),
        plan_tight_width
    );
    let cold_text = buffer_to_text(&cold);
    let cold_strip = composer_workflow_preview_strip_text(&app, &cold_text);
    assert!(cold_strip.contains("Codex/Astra 6.3/high"), "{cold_strip}");
    assert!(cold_strip.contains("Astra 6.3/Multiple"), "{cold_strip}");
    assert!(
        !cold_strip.contains("Codex/Astra 6.3/xhigh"),
        "{cold_strip}"
    );
    assert!(
        !cold_strip.contains("Codex / Astra 6.3 / high"),
        "{cold_strip}"
    );
    let warm = render_to_buffer(&mut app, plan_tight_terminal, 30);
    assert_eq!(cold_text, buffer_to_text(&warm));

    let tight_text = render_to_text(&mut app, all_tight_terminal, 30);
    assert_eq!(
        usize::from(app.layout.composer_workflow_preview_area.unwrap().width),
        all_tight_width
    );
    let tight_strip = composer_workflow_preview_strip_text(&app, &tight_text);
    assert!(
        tight_strip.contains("Codex/Astra 6.3/high"),
        "{tight_strip}"
    );
    assert!(
        !tight_strip.contains("Codex / Astra 6.3 / high"),
        "{tight_strip}"
    );

    let full_text = render_to_text(&mut app, full_terminal, 30);
    assert_eq!(
        usize::from(app.layout.composer_workflow_preview_area.unwrap().width),
        full_width
    );
    let full_strip = composer_workflow_preview_strip_text(&app, &full_text);
    assert!(
        full_strip.contains("Codex / Astra 6.3 / high"),
        "{full_strip}"
    );
    assert!(full_strip.contains("Astra 6.3 / Multiple"), "{full_strip}");

    let resized_back = render_to_text(&mut app, plan_tight_terminal, 30);
    let resized_back_strip = composer_workflow_preview_strip_text(&app, &resized_back);
    assert!(
        resized_back_strip.contains("Codex/Astra 6.3/high"),
        "{resized_back_strip}"
    );
    assert!(
        !resized_back_strip.contains("Codex / Astra 6.3 / high"),
        "{resized_back_strip}"
    );

    let minimal_text = render_to_text(&mut app, minimal_terminal, 30);
    assert_eq!(
        usize::from(app.layout.composer_workflow_preview_area.unwrap().width),
        minimal_width
    );
    let minimal_strip = composer_workflow_preview_strip_text(&app, &minimal_text);
    assert!(minimal_strip.contains("Astra 6.3/high"), "{minimal_strip}");
    assert!(
        minimal_strip.contains("Astra 6.3/Multiple"),
        "{minimal_strip}"
    );
    assert!(
        !minimal_strip.contains("Codex/Astra 6.3/high"),
        "{minimal_strip}"
    );
    let full_again = render_to_text(&mut app, full_terminal, 30);
    assert!(
        full_again.contains("Codex / Astra 6.3 / high"),
        "{full_again}"
    );
    assert!(app.composer.workflow_preview_scroll_x == 0);

    let plan = app
        .workflow_overrides
        .entry(workflow_id.clone())
        .or_default()
        .entry("plan".to_owned())
        .or_default();
    plan.role_selection = Some(crate::task_options::RoleSelection::Manual);
    plan.follow_opencode_role = false;
    plan.harness = Some(HarnessKind::Codex);
    plan.model = Some("longmodelname123".to_owned());
    plan.effort = Some("xhigh".to_owned());
    let changed_text = render_to_text(&mut app, full_terminal, 30);
    assert!(changed_text.contains("longmodelname123"), "{changed_text}");
    let preview = app.layout.composer_workflow_preview_area.unwrap();
    let selected =
        app.composer_workflow_graph_layout_for_preview(&workflow_id, &graph, preview.width);
    assert!(
        selected.nodes[step_index("plan")]
            .detail
            .contains("longmodelname123")
    );
    let changed_resolver = app.composer_workflow_layout_resolver(&workflow_id, &graph);
    let changed_full = changed_resolver.layout(
        &graph,
        &vec![ComposerWorkflowLabelDensity::Full; graph.steps().len()],
    );
    assert!(composer_workflow_preview_content_width_for_test(&graph, &changed_full) > full_width);
    assert_ne!(selected, changed_full);
}

#[test]
fn nerd_icon_mode_remains_configurable() {
    let config = parse_tui_config(r#"{"icons":"nerd"}"#).unwrap();

    assert_eq!(config.icon_mode, IconMode::Nerd);
}

#[test]
fn large_preview_markdown_reflow_theme_and_eviction_without_io() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let paths: Vec<_> = (0..4).map(|i| root.join(format!("doc{i}.md"))).collect();
    for path in &paths {
        fs::write(
            path,
            format!(
                "# Heading\n\n{}",
                "markdown paragraph with multiple words.\n\n".repeat(6600)
            ),
        )
        .unwrap();
        app.open_file_tab(path.clone());
        let _guard = super::super::guarded_fs::forbid_io();
        render_to_text(&mut app, 110, 22);
        app.palette = ThemePalette::light();
        assert!(finish_large_preview(&mut app, 135).contains("Heading"));
        assert!(file_tab_markdown_cache_info(&app, path).is_some());
        render_to_text(&mut app, 135, 22);
        assert!(!app.layouts_loading());
    }
    assert!(file_tab_markdown_cache_info(&app, &paths[0]).is_none());
    for path in &paths[1..] {
        assert!(file_tab_markdown_cache_info(&app, path).is_some());
    }
}
