use super::*;

#[test]
fn task_label_spans_use_configured_colors_and_muted_unknowns() {
    let definitions = vec![
        crate::labels::ConfiguredLabel::new("review", Color::Yellow),
        crate::labels::ConfiguredLabel::new("plain", Color::Reset),
    ];
    let labels = vec![
        "Review".to_owned(),
        "unknown".to_owned(),
        "#Review".to_owned(),
    ];

    for palette in [
        ThemePalette::default(),
        ThemePalette::dark(),
        ThemePalette::light(),
        ThemePalette::high_contrast(),
    ] {
        let spans = task_label_spans(&labels, &definitions, &Default::default(), palette);

        assert_eq!(spans[0].content.as_ref(), " Review ");
        assert_eq!(spans[0].style.fg, Some(palette.text));
        assert_eq!(spans[0].style.bg, Some(Color::Yellow));
        assert!(spans[0].style.add_modifier.contains(Modifier::BOLD));
        assert_eq!(spans[1].content.as_ref(), " ");
        assert_eq!(spans[1].style.bg, None);
        assert_eq!(spans[2].content.as_ref(), "unknown");
        assert_eq!(spans[2].style.fg, Some(palette.muted));
        assert_eq!(spans[2].style.bg, None);
        assert!(!spans[2].style.add_modifier.contains(Modifier::BOLD));
        assert_eq!(spans[3].content.as_ref(), " ");
        assert_eq!(spans[3].style.bg, None);
        assert_eq!(spans[4].content.as_ref(), " Review ");
        assert_eq!(spans[4].style.fg, Some(palette.text));
        assert_eq!(spans[4].style.bg, Some(Color::Yellow));
        assert!(spans[4].style.add_modifier.contains(Modifier::BOLD));
    }

    let palette = ThemePalette::default();
    let reset_spans = task_label_spans(
        &["plain".to_owned()],
        &definitions,
        &Default::default(),
        palette,
    );
    assert_eq!(reset_spans[0].content.as_ref(), "plain");
    assert_eq!(reset_spans[0].style.fg, Some(palette.text));
    assert_eq!(reset_spans[0].style.bg, None);
    assert!(reset_spans[0].style.add_modifier.contains(Modifier::BOLD));
}

#[test]
fn task_label_spans_use_captured_github_colors_with_contrasting_foregrounds() {
    let definitions = vec![
        crate::labels::ConfiguredLabel::new("bug", Color::Yellow),
        crate::labels::ConfiguredLabel::new("plain", Color::Reset),
    ];
    let colors = std::collections::BTreeMap::from([
        ("bug".to_owned(), "#ededed".to_owned()),
        ("plain".to_owned(), "#0075ca".to_owned()),
        ("crimson".to_owned(), "#d73a4a".to_owned()),
        ("Dark".to_owned(), "#0075ca".to_owned()),
        ("black".to_owned(), "#000000".to_owned()),
        ("pale".to_owned(), "#a2eeef".to_owned()),
        ("white".to_owned(), "#ffffff".to_owned()),
        ("broken".to_owned(), "not-a-color".to_owned()),
    ]);
    let labels = vec![
        "bug".to_owned(),
        "plain".to_owned(),
        "crimson".to_owned(),
        "dark".to_owned(),
        "BLACK".to_owned(),
        "pale".to_owned(),
        "white".to_owned(),
        "unknown".to_owned(),
    ];
    for palette in [
        ThemePalette::default(),
        ThemePalette::dark(),
        ThemePalette::light(),
        ThemePalette::high_contrast(),
    ] {
        let spans = task_label_spans(&labels, &definitions, &colors, palette);
        // bug, sp, plain, sp, crimson, sp, dark, sp, BLACK, sp, pale, sp, white, sp, unknown
        assert_eq!(spans.len(), 15);
        // Configured label_definitions take precedence over captured tracker colors.
        assert_eq!(spans[0].content.as_ref(), " bug ");
        assert_eq!(spans[0].style.bg, Some(Color::Yellow));
        assert_eq!(spans[0].style.fg, Some(palette.text));
        assert!(spans[0].style.add_modifier.contains(Modifier::BOLD));
        // Explicit Color::Reset also wins over captured tracker colors.
        assert_eq!(spans[2].content.as_ref(), "plain");
        assert_eq!(spans[2].style.bg, None);
        assert_eq!(spans[2].style.fg, Some(palette.text));
        assert!(spans[2].style.add_modifier.contains(Modifier::BOLD));
        // Unconfigured labels fall back to captured GitHub RGB colors.
        assert_eq!(spans[4].content.as_ref(), " crimson ");
        assert_eq!(spans[4].style.bg, Some(Color::Rgb(215, 58, 74)));
        // #d73a4a luminance ≈0.17968 sits just above the 0.17912878 crossover.
        assert_eq!(
            spans[4].style.fg,
            Some(contrasting_rgb_foreground(215, 58, 74))
        );
        assert_eq!(spans[4].style.fg, Some(Color::Rgb(0, 0, 0)));
        assert!(spans[4].style.add_modifier.contains(Modifier::BOLD));
        assert_eq!(spans[6].content.as_ref(), " dark ");
        assert_eq!(spans[6].style.bg, Some(Color::Rgb(0, 117, 202)));
        assert_eq!(
            spans[6].style.fg,
            Some(contrasting_rgb_foreground(0, 117, 202))
        );
        assert_eq!(spans[6].style.fg, Some(Color::Rgb(255, 255, 255)));
        assert!(spans[6].style.add_modifier.contains(Modifier::BOLD));
        assert_eq!(spans[8].content.as_ref(), " BLACK ");
        assert_eq!(spans[8].style.bg, Some(Color::Rgb(0, 0, 0)));
        assert_eq!(spans[8].style.fg, Some(contrasting_rgb_foreground(0, 0, 0)));
        assert_eq!(spans[8].style.fg, Some(Color::Rgb(255, 255, 255)));
        assert!(spans[8].style.add_modifier.contains(Modifier::BOLD));
        assert_eq!(spans[10].content.as_ref(), " pale ");
        assert_eq!(spans[10].style.bg, Some(Color::Rgb(162, 238, 239)));
        assert_eq!(
            spans[10].style.fg,
            Some(contrasting_rgb_foreground(162, 238, 239))
        );
        assert_eq!(spans[10].style.fg, Some(Color::Rgb(0, 0, 0)));
        assert!(spans[10].style.add_modifier.contains(Modifier::BOLD));
        assert_eq!(spans[12].content.as_ref(), " white ");
        assert_eq!(spans[12].style.bg, Some(Color::Rgb(255, 255, 255)));
        assert_eq!(
            spans[12].style.fg,
            Some(contrasting_rgb_foreground(255, 255, 255))
        );
        assert_eq!(spans[12].style.fg, Some(Color::Rgb(0, 0, 0)));
        assert!(spans[12].style.add_modifier.contains(Modifier::BOLD));
        assert_eq!(spans[14].content.as_ref(), "unknown");
        assert_eq!(spans[14].style.fg, Some(palette.muted));
        assert_eq!(spans[14].style.bg, None);
        assert!(!spans[14].style.add_modifier.contains(Modifier::BOLD));
        for separator in [
            &spans[1], &spans[3], &spans[5], &spans[7], &spans[9], &spans[11], &spans[13],
        ] {
            assert_eq!(separator.content.as_ref(), " ");
            assert_eq!(separator.style.bg, None);
        }
    }

    // Configured definitions also win over non-default captured colors (e.g. #d73a4a).
    let override_spans = task_label_spans(
        &["bug".to_owned()],
        &definitions,
        &std::collections::BTreeMap::from([("bug".to_owned(), "#d73a4a".to_owned())]),
        ThemePalette::default(),
    );
    assert_eq!(override_spans[0].content.as_ref(), " bug ");
    assert_eq!(override_spans[0].style.bg, Some(Color::Yellow));
    assert_eq!(
        override_spans[0].style.fg,
        Some(ThemePalette::default().text)
    );
    assert!(
        override_spans[0]
            .style
            .add_modifier
            .contains(Modifier::BOLD)
    );

    // Malformed captured colors for unconfigured labels fall back to muted,
    // while configured definitions continue using their configured colors.
    let broken_labels = vec!["broken".to_owned(), "bug".to_owned()];
    let broken_colors = std::collections::BTreeMap::from([
        ("broken".to_owned(), "#fff".to_owned()),
        ("bug".to_owned(), "zzzzzz".to_owned()),
    ]);
    let spans = task_label_spans(
        &broken_labels,
        &definitions,
        &broken_colors,
        ThemePalette::default(),
    );
    assert_eq!(spans[0].content.as_ref(), "broken");
    assert_eq!(spans[0].style.bg, None);
    assert_eq!(spans[0].style.fg, Some(ThemePalette::default().muted));
    assert_eq!(spans[2].content.as_ref(), " bug ");
    assert_eq!(spans[2].style.bg, Some(Color::Yellow));
    assert_eq!(spans[2].style.fg, Some(ThemePalette::default().text));
    assert!(spans[2].style.add_modifier.contains(Modifier::BOLD));
}

#[test]
fn contrasting_foreground_matches_wcag_threshold_edges() {
    assert_eq!(
        contrasting_rgb_foreground(255, 255, 255),
        Color::Rgb(0, 0, 0)
    );
    assert_eq!(
        contrasting_rgb_foreground(0, 0, 0),
        Color::Rgb(255, 255, 255)
    );
}

#[test]
fn task_label_spans_apply_wcag_contrasting_foreground_to_rgb_label_definitions() {
    let definitions = vec![
        crate::labels::ConfiguredLabel::new("dark-blue", Color::Rgb(0, 117, 202)),
        crate::labels::ConfiguredLabel::new("pale-cyan", Color::Rgb(162, 238, 239)),
    ];
    let labels = vec!["dark-blue".to_owned(), "pale-cyan".to_owned()];
    for palette in [
        ThemePalette::default(),
        ThemePalette::dark(),
        ThemePalette::light(),
        ThemePalette::high_contrast(),
    ] {
        let spans = task_label_spans(&labels, &definitions, &Default::default(), palette);
        assert_eq!(spans[0].content.as_ref(), " dark-blue ");
        assert_eq!(spans[0].style.bg, Some(Color::Rgb(0, 117, 202)));
        assert_eq!(spans[0].style.fg, Some(Color::Rgb(255, 255, 255)));
        assert!(spans[0].style.add_modifier.contains(Modifier::BOLD));

        assert_eq!(spans[2].content.as_ref(), " pale-cyan ");
        assert_eq!(spans[2].style.bg, Some(Color::Rgb(162, 238, 239)));
        assert_eq!(spans[2].style.fg, Some(Color::Rgb(0, 0, 0)));
        assert!(spans[2].style.add_modifier.contains(Modifier::BOLD));
    }
}

#[test]
fn label_definitions_config_round_trips_remote_name_and_description() {
    let config = parse_tui_config(
        r##"{
            "labels": [
                {
                    "name": "good-first-issue",
                    "color": "#7057ff",
                    "remote_name": "good first issue",
                    "description": "Good for newcomers"
                },
                {
                    "name": "bug",
                    "color": "#d73a4a"
                }
            ]
        }"##,
    )
    .unwrap();
    assert_eq!(
        config.labels[0].remote_name.as_deref(),
        Some("good first issue")
    );
    assert_eq!(
        config.labels[0].description.as_deref(),
        Some("Good for newcomers")
    );
    assert_eq!(config.labels[1].remote_name, None);
    assert_eq!(config.labels[1].description, None);

    let (_temp, root) = temp_root();
    save_tui_label_definitions_config(&root, &config.labels).unwrap();
    let value: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(tui_config_path(&root)).unwrap()).unwrap();
    assert_eq!(value["labels"][0]["remote_name"], "good first issue");
    assert_eq!(value["labels"][0]["description"], "Good for newcomers");
    assert!(value["labels"][1].get("remote_name").is_none());
    assert!(value["labels"][1].get("description").is_none());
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
    assert_eq!(
        config.chat_default_mode_approval,
        ApprovalPolicy::FullAccess
    );
}

#[test]
fn chat_default_mode_approval_config_defaults_and_falls_back() {
    assert_eq!(
        parse_tui_config("{}").unwrap().chat_default_mode_approval,
        ApprovalPolicy::FullAccess
    );
    assert_eq!(
        parse_tui_config(r#"{"chats":{"default_mode_approval":"auto"}}"#)
            .unwrap()
            .chat_default_mode_approval,
        ApprovalPolicy::Auto
    );
    assert_eq!(
        TuiConfig::invalid_config_fallback().chat_default_mode_approval,
        ApprovalPolicy::FullAccess
    );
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
    // Legacy `ask_user` reads as Auto through the shared boundary.
    assert_eq!(plan.approval_policy, Some(ApprovalPolicy::Auto));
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
    // Saving writes the canonical `auto` value.
    assert_eq!(
        value["workflow_overrides"]["plan_implement_review"]["plan"]["approval_policy"],
        "auto"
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
            dashboard_tasks: None,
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
            dashboard_tasks: None,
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
    assert!(default_config.git.pr_ui_preview);

    let explicit =
        parse_tui_config(r#"{"git":{"remote_push_after_task_delivery":false}}"#).unwrap();
    assert!(!explicit.git.remote_push_after_task_delivery);
    assert!(explicit.git.pr_ui_preview);

    let legacy_null = parse_tui_config(r#"{"git":null}"#).unwrap();
    assert!(legacy_null.git.pr_ui_preview);
    assert!(!legacy_null.git.remote_push_after_task_delivery);

    let pr_disabled = parse_tui_config(r#"{"git":{"pr_ui_preview":false}}"#).unwrap();
    assert!(!pr_disabled.git.pr_ui_preview);
    assert!(pr_disabled.git.remote_push_after_task_delivery);

    for invalid in [
        r#"{"git":{"pr_ui_preview":null}}"#,
        r#"{"git":{"pr_ui_preview":"yes"}}"#,
        r#"{"git":{"pr_ui_preview":1}}"#,
    ] {
        assert!(parse_tui_config(invalid).is_err(), "{invalid}");
    }

    let (_temp, root) = temp_root();
    write_tui_config(
        &root,
        r#"{"icons":"ascii","git":{"remote_push_after_task_delivery":false}}"#,
    );
    save_tui_git_config(
        &root,
        GitConfig {
            remote_push_after_task_delivery: true,
            pr_ui_preview: true,
        },
    )
    .unwrap();
    let value: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(tui_config_path(&root)).unwrap()).unwrap();

    assert_eq!(value["icons"], "ascii");
    assert_eq!(value["git"]["remote_push_after_task_delivery"], true);
    assert_eq!(value["git"]["pr_ui_preview"], true);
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
            pr_ui_preview: true,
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
                    pr_ui_preview: true,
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
            pr_ui_preview: true,
        },
    )
    .unwrap_err();

    assert!(error.to_string().contains("unknown field `input_guards`"));
}

#[test]
fn theme_config_accepts_built_in_themes() {
    let default_config = parse_tui_config("{}").unwrap();
    assert_eq!(default_config.theme_id, default_theme_id());
    assert_eq!(default_config.theme_id_enum, ThemeId::Default);
    assert!(default_config.color_overrides.is_empty());
    assert_eq!(default_config.theme, default_theme_palette());

    for info in THEME_INFOS {
        let config = parse_tui_config(&format!(r#"{{"theme":"{}"}}"#, info.id)).unwrap();
        assert_eq!(config.theme_id, info.id);
        assert_eq!(
            config.theme_id_enum,
            ThemeId::from_id(info.id).expect("theme id")
        );
        assert_eq!(config.theme, (info.palette)());
    }
}

#[test]
fn built_in_theme_palettes_paint_expected_backgrounds_and_reset_overrides() {
    assert_eq!(
        ThemePalette::from_theme_id(ThemeId::Default).background,
        Color::Reset
    );
    assert_eq!(
        ThemePalette::from_theme_id(ThemeId::Dark).background,
        Color::Rgb(14, 14, 14)
    );
    assert_eq!(
        ThemePalette::from_theme_id(ThemeId::Light).background,
        Color::Rgb(248, 248, 248)
    );
    assert_eq!(
        ThemePalette::from_theme_id(ThemeId::HighContrast).background,
        Color::Black
    );
    for (id, expected) in [
        ("default", Color::Reset),
        ("dark", Color::Rgb(14, 14, 14)),
        ("light", Color::Rgb(248, 248, 248)),
        ("high-contrast", Color::Black),
    ] {
        let config = parse_tui_config(&format!(r#"{{"theme":"{id}"}}"#)).unwrap();
        assert_eq!(config.theme.background, expected, "{id}");
    }

    let reset = parse_tui_config(r#"{"theme":"light","colors":{"background":"reset"}}"#).unwrap();
    assert_eq!(reset.theme.background, Color::Reset);
    assert_eq!(
        reset.color_overrides.get(&ColorToken::Background),
        Some(&ColorValue::Reset)
    );
    let custom =
        parse_tui_config(r##"{"theme":"dark","colors":{"background":"#010203"}}"##).unwrap();
    assert_eq!(custom.theme.background, Color::Rgb(1, 2, 3));
}

#[test]
fn resolve_theme_palette_reapplies_color_overrides_after_theme_switch() {
    let overrides = BTreeMap::from([
        (ColorToken::Background, ColorValue::Rgb(1, 2, 3)),
        (ColorToken::Accent, ColorValue::Red),
    ]);
    for theme in ThemeId::ALL {
        let palette = resolve_theme_palette(theme, &overrides);
        assert_eq!(palette.background, Color::Rgb(1, 2, 3), "{theme:?}");
        assert_eq!(palette.accent, Color::Red, "{theme:?}");
        assert_eq!(palette.markdown_accent, Color::Red, "{theme:?}");
    }
    let without_overrides = BTreeMap::new();
    assert_eq!(
        resolve_theme_palette(ThemeId::Light, &without_overrides).background,
        Color::Rgb(248, 248, 248)
    );
    assert_eq!(
        resolve_theme_palette(ThemeId::Dark, &without_overrides).accent,
        Color::LightCyan
    );
    assert_eq!(
        resolve_theme_palette(ThemeId::HighContrast, &without_overrides).background,
        Color::Black
    );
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
fn nerd_icon_mode_remains_configurable() {
    let config = parse_tui_config(r#"{"icons":"nerd"}"#).unwrap();

    assert_eq!(config.icon_mode, IconMode::Nerd);
}
