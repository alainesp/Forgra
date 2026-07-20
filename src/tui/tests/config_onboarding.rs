use super::*;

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
fn tui_config_paths_share_forgra_layout() {
    let base = Utf8PathBuf::from("repo");

    assert_eq!(tui_config_path(&base), forgra_root(&base).join("tui.json"));
    assert_eq!(
        tui_state_path(&base),
        forgra_root(&base).join("tui-state.json")
    );
}

#[test]
fn form_and_settings_focus_cycle_in_declared_order() {
    assert_eq!(SettingsColumn::Harness.next(), SettingsColumn::Model);
    assert_eq!(SettingsColumn::Model.next(), SettingsColumn::Effort);
    assert_eq!(SettingsColumn::Effort.next(), SettingsColumn::Approval);
    assert_eq!(SettingsColumn::Approval.next(), SettingsColumn::Harness);
    assert_eq!(SettingsColumn::Harness.previous(), SettingsColumn::Approval);
}

#[test]
fn warning_appears_outside_git() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();

    let text = render_to_text(&mut app, 90, 20);
    assert!(text.contains("Not inside a git repository"));
}

#[test]
fn footer_is_one_unlabeled_status_line() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();

    let text = render_to_text(&mut app, 90, 12);
    let footer = text.lines().nth(11).unwrap();

    assert_eq!(FOOTER_HEIGHT, 1);
    assert!(footer.contains(&workspace_name(&app.base_dir)));
    assert!(footer.contains("worktrees 0/0"));
    assert!(!footer.contains("doctor running"));
    assert!(!footer.contains("Welcome"));
    assert!(!footer.contains("plan_implement_review"));
    assert!(!footer.contains("Ctrl"));
    assert!(!footer.contains("Enter"));
    for label in [
        "workspace:",
        "branch:",
        "git:",
        "doctor:",
        "worktrees:",
        "view:",
        "workflow:",
        "run:",
        "harness:",
        "model:",
        "msg:",
    ] {
        assert!(!footer.contains(label));
    }
}

#[test]
fn footer_omits_missing_values() {
    let (_temp, root) = temp_root();
    write_tui_config(
        &root,
        r#"{"footer":{"fields":["model","harness","run_status"]}}"#,
    );
    let mut app = test_app(root);

    let text = render_to_text(&mut app, 80, 10);
    let footer = text.lines().nth(9).unwrap();

    assert_eq!(footer.trim(), "");
}

#[test]
fn footer_message_uses_priority_order() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();

    app.git_warning = Some("git warning".to_owned());
    assert_eq!(
        app.footer_message().unwrap(),
        ("git warning".to_owned(), FooterTone::Warning)
    );

    app.model_catalog_warning = Some("model warning".to_owned());
    assert_eq!(
        app.footer_message().unwrap(),
        ("model warning".to_owned(), FooterTone::Warning)
    );

    app.config_warning = Some("config warning".to_owned());
    assert_eq!(
        app.footer_message().unwrap(),
        ("config warning".to_owned(), FooterTone::Warning)
    );

    app.status_message = Some("status message".to_owned());
    assert_eq!(
        app.footer_message().unwrap(),
        ("status message".to_owned(), FooterTone::Success)
    );

    app.error_message = Some("error message".to_owned());
    assert_eq!(
        app.footer_message().unwrap(),
        ("error message".to_owned(), FooterTone::Error)
    );
}

#[test]
fn footer_workspace_path_is_configurable() {
    let (_temp, root) = temp_root();
    write_tui_config(
        &root,
        r#"{"footer":{"fields":["workspace","workspace_path"]}}"#,
    );
    let mut app = test_app(root.clone());

    let text = render_to_text(&mut app, 120, 10);
    let footer = text.lines().nth(9).unwrap();

    assert!(footer.contains(&workspace_name(&root)));
    assert!(footer.contains(root.as_str()));
}

#[test]
fn custom_footer_fields_do_not_append_worktrees() {
    let (_temp, root) = temp_root();
    write_tui_config(&root, r#"{"footer":{"fields":["workspace"]}}"#);
    let mut app = test_app(root);

    let text = render_to_text(&mut app, 80, 10);
    let footer = text.lines().nth(9).unwrap();

    assert!(footer.contains(&workspace_name(&app.base_dir)));
    assert!(!footer.contains("worktrees"));
    assert_eq!(app.footer_config.fields, [FooterField::Workspace]);
    assert!(app.footer_config.right_fields.is_empty());
}

#[test]
fn default_footer_renders_limits_flush_right() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    app.harness_limits_pending = true;

    let text = render_to_text(&mut app, 80, 10);
    let footer = text.lines().nth(9).unwrap();

    assert!(footer.ends_with("loading"));
    assert_eq!(footer.matches("worktrees").count(), 1);
    assert!(footer.find("worktrees 0/0").unwrap() < footer.find("loading").unwrap());
}

#[test]
fn default_footer_omits_harness_when_active_task_has_executor() {
    let AppFixture { workspace, mut app } = AppFixture::new();
    let root = workspace.root.clone();
    let (task_key, _) = seed_active_task_tab(&mut app, "test");
    let task_id = uuid::Uuid::new_v4();
    write_running_step_task(&root, task_id, "test");
    let task_dir = task_root(&root, task_id);
    let metadata_path = task_metadata_path(&task_dir);
    let mut metadata: TaskMetadata = read_json(&metadata_path).unwrap();
    metadata.steps[0].harness = Some(HarnessKind::Codex);
    write_json(&metadata_path, &metadata).unwrap();
    send_step_started(&mut app, task_key, task_id);

    assert_eq!(
        app.footer_field(FooterField::Harness).unwrap(),
        ("Codex".to_owned(), FooterTone::Muted)
    );

    let text = render_to_text(&mut app, 90, 10);
    let footer = text.lines().nth(9).unwrap();

    assert!(footer.contains("running 1"));
    assert!(!footer.contains("Codex"));
}

#[test]
fn footer_left_fields_truncate_before_right_fields() {
    let (_temp, root) = temp_root();
    write_tui_config(
        &root,
        r#"{"footer":{"fields":["workspace_path"],"right_fields":["harness_limits"]}}"#,
    );
    let mut app = test_app(root.clone());
    app.harness_limits = vec![HarnessLimitEntry {
        harness: HarnessKind::Codex,
        status: HarnessLimitStatus::Error {
            message: "boom".to_owned(),
        },
    }];

    let text = render_to_text(&mut app, 24, 10);
    let footer = text.lines().nth(9).unwrap();

    assert!(footer.ends_with("Codex error"));
    assert!(!footer.contains(root.as_str()));
}

#[test]
fn footer_duplicate_left_and_right_fields_render_in_both_zones() {
    let (_temp, root) = temp_root();
    write_tui_config(
        &root,
        r#"{"footer":{"fields":["workspace"],"right_fields":["workspace"]}}"#,
    );
    let mut app = test_app(root.clone());
    let workspace = workspace_name(&root);

    let text = render_to_text(&mut app, 80, 10);
    let footer = text.lines().nth(9).unwrap();

    assert_eq!(footer.matches(&workspace).count(), 2);
    assert!(footer.ends_with(&workspace));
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
    assert!(!config.tasks.auto_triage);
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
fn explicit_empty_label_definitions_clear_defaults() {
    let config = parse_tui_config(r#"{"labels":[]}"#).unwrap();

    assert!(config.labels.is_empty());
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
    write_tui_config(
        &root,
        r#"{"icons":"ascii","tasks":{"auto_open_output":false}}"#,
    );
    save_tui_label_definitions_config(&root, &config.labels).unwrap();
    let value: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(tui_config_path(&root)).unwrap()).unwrap();

    assert_eq!(value["icons"], "ascii");
    assert_eq!(value["tasks"]["auto_open_output"], false);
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

fn codex_usage_status(
    five_hour_used_percent: f64,
    weekly_used_percent: f64,
    five_hour_resets_at_epoch_secs: Option<i64>,
    weekly_resets_at_epoch_secs: Option<i64>,
    rate_limit_reached: bool,
) -> HarnessLimitStatus {
    HarnessLimitStatus::CodexUsage(crate::rate_limits::CodexLimitPercentages {
        five_hour_used_percent,
        weekly_used_percent,
        five_hour_resets_at_epoch_secs,
        weekly_resets_at_epoch_secs,
        rate_limit_reached,
    })
}

#[test]
fn harness_limits_footer_covers_loading_available_unavailable_and_error() {
    assert_eq!(
        harness_limits_footer(&[], true).unwrap(),
        ("loading".to_owned(), FooterTone::Warning)
    );
    assert_eq!(harness_limits_footer(&[], false), None);

    let entries = vec![
        HarnessLimitEntry {
            harness: HarnessKind::Codex,
            status: codex_usage_status(4.4, 35.6, None, None, false),
        },
        HarnessLimitEntry {
            harness: HarnessKind::Claude,
            status: HarnessLimitStatus::Unavailable {
                reason: "no API".to_owned(),
            },
        },
        HarnessLimitEntry {
            harness: HarnessKind::Antigravity,
            status: HarnessLimitStatus::Unavailable {
                reason: "no rolling percentage API".to_owned(),
            },
        },
        HarnessLimitEntry {
            harness: HarnessKind::OpenCode,
            status: HarnessLimitStatus::Unavailable {
                reason: "no API".to_owned(),
            },
        },
    ];
    assert_eq!(
        harness_limits_footer(&entries, false).unwrap(),
        (
            "Codex 5h 4% wk 36%; Claude n/a; Antigravity n/a; opencode n/a".to_owned(),
            FooterTone::Muted
        )
    );

    let warning = vec![HarnessLimitEntry {
        harness: HarnessKind::Codex,
        status: codex_usage_status(70.0, 10.0, None, None, false),
    }];
    assert_eq!(
        harness_limits_footer(&warning, false).unwrap().1,
        FooterTone::Warning
    );

    let error = vec![HarnessLimitEntry {
        harness: HarnessKind::Codex,
        status: HarnessLimitStatus::Error {
            message: "boom".to_owned(),
        },
    }];
    assert_eq!(
        harness_limits_footer(&error, false).unwrap(),
        ("Codex error".to_owned(), FooterTone::Error)
    );
}

#[test]
fn codex_limit_percent_tone_uses_elapsed_window_pace() {
    let now = 1_700_000_000;

    assert_eq!(
        codex_limit_percent_tone(40, 100, Some(now + 50 * 60), false, now),
        FooterTone::Muted
    );
    assert_eq!(
        codex_limit_percent_tone(26, 100, Some(now + 80 * 60), false, now),
        FooterTone::Warning
    );
    assert_eq!(
        codex_limit_percent_tone(31, 100, Some(now + 80 * 60), false, now),
        FooterTone::Error
    );
    assert_eq!(
        codex_limit_percent_tone(9, 100, Some(now + 95 * 60), false, now),
        FooterTone::Muted
    );
}

#[test]
fn codex_limit_percent_tone_uses_static_fallback_without_resets_at() {
    let now = 1_700_000_000;

    assert_eq!(
        codex_limit_percent_tone(69, 300, None, false, now),
        FooterTone::Muted
    );
    assert_eq!(
        codex_limit_percent_tone(70, 300, None, false, now),
        FooterTone::Warning
    );
    assert_eq!(
        codex_limit_percent_tone(89, 300, None, false, now),
        FooterTone::Warning
    );
    assert_eq!(
        codex_limit_percent_tone(90, 300, None, false, now),
        FooterTone::Error
    );
}

#[test]
fn codex_limit_percent_tone_forces_red_when_rate_limit_reached() {
    let now = 1_700_000_000;

    assert_eq!(
        codex_limit_percent_tone(0, 300, Some(now + 300 * 60), true, now),
        FooterTone::Error
    );
}

#[test]
fn footer_harness_limits_styles_percent_values_only() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    let now = OffsetDateTime::now_utc().unix_timestamp();
    app.harness_limits = vec![HarnessLimitEntry {
        harness: HarnessKind::Codex,
        status: codex_usage_status(
            26.0,
            31.0,
            Some(now + (300 - 60) * 60),
            Some(now + (10_080 - 1_440) * 60),
            false,
        ),
    }];
    app.harness_limits_pending = false;

    let spans = app.footer_spans_for_fields(&[FooterField::HarnessLimits]);
    let text = spans
        .iter()
        .map(|span| span.content.as_ref())
        .collect::<Vec<_>>();

    assert_eq!(text, ["Codex 5h ", "26%", " wk ", "31%"]);
    assert_eq!(spans[0].style.fg, Some(app.palette.muted));
    assert_eq!(spans[1].style.fg, Some(app.palette.warning));
    assert_eq!(spans[2].style.fg, Some(app.palette.muted));
    assert_eq!(spans[3].style.fg, Some(app.palette.error));
    for span in spans {
        assert_eq!(span.style.bg, Some(app.palette.footer_bg));
    }
}

#[test]
fn harness_limits_detail_lines_cover_statuses_and_relative_times() {
    let now = 1_700_000_000;
    let loading =
        harness_limits_detail_lines_at(&[], true, None, Some("provider read delayed"), now);
    assert!(loading.iter().any(|line| line == "refreshing"));
    assert!(loading.iter().any(|line| line == "loading harness limits"));
    assert!(
        loading
            .iter()
            .any(|line| line == "warning: provider read delayed")
    );

    let available_without_rate_limit = vec![HarnessLimitEntry {
        harness: HarnessKind::Codex,
        status: codex_usage_status(12.0, 34.0, None, None, false),
    }];
    let available_text =
        harness_limits_detail_lines_at(&available_without_rate_limit, false, None, None, now)
            .join("\n");
    assert!(!available_text.contains("Rate Limit Reached"));
    assert!(!available_text.contains("rate limit reached: yes"));
    assert!(!available_text.contains("rate limit reached: no"));

    let entries = vec![
        HarnessLimitEntry {
            harness: HarnessKind::Codex,
            status: codex_usage_status(42.0, 73.0, Some(now + 95 * 60), None, true),
        },
        HarnessLimitEntry {
            harness: HarnessKind::Claude,
            status: HarnessLimitStatus::Unavailable {
                reason: "no rolling percentage API for this harness".to_owned(),
            },
        },
        HarnessLimitEntry {
            harness: HarnessKind::Antigravity,
            status: HarnessLimitStatus::Unavailable {
                reason: "no rolling percentage API".to_owned(),
            },
        },
        HarnessLimitEntry {
            harness: HarnessKind::OpenCode,
            status: HarnessLimitStatus::Error {
                message: "credential lookup failed with full diagnostic".to_owned(),
            },
        },
    ];
    let text =
        harness_limits_detail_lines_at(&entries, false, Some(Duration::from_secs(125)), None, now)
            .join("\n");

    assert!(text.contains("Refreshed: 2m ago"));
    assert!(text.contains("Codex Usage\n  5h      42%  resets in 1h 35m"));
    assert!(text.contains("  weekly  73%  reset unavailable"));
    assert!(text.contains("  Rate Limit Reached"));
    assert!(!text.contains("rate limit reached: yes"));
    assert!(!text.contains("rate limit reached: no"));
    assert!(text.contains("Claude\n  unavailable: no rolling percentage API for this harness"));
    assert!(text.contains("Antigravity\n  unavailable: no rolling percentage API"));
    assert!(text.contains("opencode\n  error: credential lookup failed with full diagnostic"));
}

#[test]
fn harness_limits_overlay_renders_above_footer_and_clamps_horizontally() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    app.footer_config.fields.clear();
    app.footer_config.right_fields = vec![FooterField::HarnessLimits];
    app.harness_limits = vec![HarnessLimitEntry {
        harness: HarnessKind::Codex,
        status: HarnessLimitStatus::Error {
            message:
                "very long error message that should force the overlay to use terminal clamping"
                    .to_owned(),
        },
    }];

    render_to_text(&mut app, 44, 16);
    let hit = app
        .layout
        .footer_field_hits
        .iter()
        .find(|hit| hit.field == FooterField::HarnessLimits)
        .copied()
        .expect("harness limits footer hit");
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        hit.area.x.saturating_add(hit.area.width.saturating_sub(1)),
        hit.area.y,
    ));
    let buffer = render_to_buffer(&mut app, 44, 16);
    let overlay = app
        .harness_limits_overlay
        .expect("harness limits overlay")
        .area
        .expect("overlay area");

    assert!(overlay.y.saturating_add(overlay.height) <= hit.area.y);
    assert!(overlay.x.saturating_add(overlay.width) <= 44);
    assert!(overlay.width <= 44);
    assert!(buffer_to_text(&buffer).contains("Harness Limits"));
    assert!(buffer_to_text(&buffer).contains("Codex"));
}

#[test]
fn harness_limits_overlay_styles_rate_limit_reached_as_error() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    app.footer_config.fields.clear();
    app.footer_config.right_fields = vec![FooterField::HarnessLimits];
    app.harness_limits = vec![HarnessLimitEntry {
        harness: HarnessKind::Codex,
        status: codex_usage_status(12.0, 34.0, None, None, true),
    }];

    render_to_text(&mut app, 80, 16);
    let hit = app
        .layout
        .footer_field_hits
        .iter()
        .find(|hit| hit.field == FooterField::HarnessLimits)
        .copied()
        .expect("harness limits footer hit");
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        hit.area.x.saturating_add(hit.area.width.saturating_sub(1)),
        hit.area.y,
    ));

    let buffer = render_to_buffer(&mut app, 80, 16);
    let alert = text_position(&buffer, "Rate Limit Reached").expect("rate limit alert");

    assert_eq!(buffer[alert].fg, app.palette.error);
    assert!(!buffer_to_text(&buffer).contains("rate limit reached: yes"));
    assert!(!buffer_to_text(&buffer).contains("rate limit reached: no"));
}

#[test]
fn harness_limits_footer_click_opens_overlay_from_whole_field() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    app.harness_limits = vec![HarnessLimitEntry {
        harness: HarnessKind::Codex,
        status: codex_usage_status(12.0, 34.0, None, None, false),
    }];
    render_to_text(&mut app, 120, 12);
    let hit = app
        .layout
        .footer_field_hits
        .iter()
        .find(|hit| hit.field == FooterField::HarnessLimits)
        .copied()
        .expect("harness limits footer hit");

    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        hit.area.x.saturating_add(hit.area.width.saturating_sub(1)),
        hit.area.y,
    ));

    assert_eq!(
        app.harness_limits_overlay.map(|overlay| overlay.anchor),
        Some(hit.area)
    );
}

#[test]
fn harness_limits_overlay_dismisses_on_outside_click_and_esc() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    app.harness_limits_pending = true;
    render_to_text(&mut app, 120, 28);
    let hit = app
        .layout
        .footer_field_hits
        .iter()
        .find(|hit| hit.field == FooterField::HarnessLimits)
        .copied()
        .expect("harness limits footer hit");
    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            hit.area.x,
            hit.area.y,
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    render_to_text(&mut app, 120, 28);
    let overlay_area = app
        .harness_limits_overlay
        .expect("harness limits overlay")
        .area
        .expect("overlay area");
    assert!(!point_in_rect(0, 0, overlay_area));

    app.handle_mouse_event_with_channels(
        mouse(MouseEventKind::Down(MouseButton::Left), 0, 0),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.harness_limits_overlay.is_none());

    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            hit.area.x,
            hit.area.y,
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.harness_limits_overlay.is_some());
    app.handle_key(
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.harness_limits_overlay.is_none());
}

#[test]
fn non_harness_footer_click_does_not_open_limits_overlay() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    app.footer_config.fields = vec![FooterField::Workspace, FooterField::HarnessLimits];
    app.footer_config.right_fields.clear();
    app.harness_limits_pending = true;
    render_to_text(&mut app, 120, 12);
    let footer_y = 11;

    app.handle_mouse_event(mouse(MouseEventKind::Down(MouseButton::Left), 0, footer_y));

    assert!(app.harness_limits_overlay.is_none());
}

#[test]
fn codex_pending_request_suppresses_harness_limits_overlay() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    clear_startup_tab(&mut app);
    app.footer_config.fields.clear();
    app.footer_config.right_fields = vec![FooterField::HarnessLimits];
    app.harness_limits_pending = true;
    let tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(codex_session_stub(
        "Codex session",
    ))));
    let (answer_sender, mut answer_receiver) = mpsc::unbounded_channel();
    app.handle_codex_session_event(
        tab_id,
        CodexSessionEvent::UserQuestion {
            question: "Approve command?".to_owned(),
            options: vec![
                UserQuestionOption {
                    label: "Approve".to_owned(),
                    description: "allow it".to_owned(),
                    recommended: true,
                },
                UserQuestionOption {
                    label: "Deny".to_owned(),
                    description: "reject it".to_owned(),
                    recommended: false,
                },
            ],
            kind: HarnessQuestionKind::CodexAppServerApproval,
            answer_sender,
        },
    );
    let text = render_to_text(&mut app, 120, 28);
    assert!(text.contains("Approve command?"));
    let hit = app
        .layout
        .footer_field_hits
        .iter()
        .find(|hit| hit.field == FooterField::HarnessLimits)
        .copied()
        .expect("harness limits footer hit");

    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            hit.area.x,
            hit.area.y,
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.harness_limits_overlay.is_none());

    app.harness_limits_overlay = Some(HarnessLimitsOverlay {
        anchor: hit.area,
        area: Some(Rect::new(40, 18, 32, 8)),
    });
    render_to_text(&mut app, 120, 28);
    assert!(app.harness_limits_overlay.is_none());

    app.harness_limits_overlay = Some(HarnessLimitsOverlay {
        anchor: hit.area,
        area: Some(Rect::new(40, 18, 32, 8)),
    });
    app.handle_key(
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert!(app.harness_limits_overlay.is_none());
    assert!(answer_receiver.try_recv().is_err());
    assert!(
        matches!(active_tab_kind(&app), Some(MainTabKind::CodexSession(tab)) if tab.pending_question.is_some())
    );
}

#[test]
fn configured_role_harnesses_deduplicates_current_profiles() {
    let (_temp, root) = temp_root();
    write_forgra_config(
        &root,
        r#"{
            "harness_profiles": {
                "codex": { "harness": "codex" },
                "claude": { "harness": "claude" },
                "opencode": { "harness": "opencode" }
            },
            "roles": {
                "git": "claude",
                "triage": "claude",
                "plan": "codex",
                "implement": "opencode"
            }
        }"#,
    );

    let (harnesses, warning) = configured_role_harnesses(&root);

    assert!(warning.is_none());
    assert_eq!(
        harnesses,
        [
            HarnessKind::Claude,
            HarnessKind::Codex,
            HarnessKind::OpenCode
        ]
    );
}

#[test]
fn codex_rate_limit_parser_prefers_aggregate_codex_bucket() {
    let payload = serde_json::json!({
        "result": {
            "rateLimitsByLimitId": {
                "codex": [
                    { "windowDurationMins": 300, "usedPercent": 4, "resetsAt": 1_700_001_800_i64 },
                    { "windowDurationMins": 10080, "usedPercent": 35, "resetsAt": 1_700_604_800_i64 }
                ]
            },
            "rateLimits": [
                { "windowDurationMins": 300, "usedPercent": 99, "resetsAt": 2_700_001_800_i64 },
                { "windowDurationMins": 10080, "usedPercent": 99, "resetsAt": 2_700_604_800_i64 }
            ]
        }
    });

    let limits = parse_codex_rate_limit_payload(&payload).unwrap();

    assert_eq!(limits.five_hour_used_percent, 4.0);
    assert_eq!(limits.weekly_used_percent, 35.0);
    assert_eq!(limits.five_hour_resets_at_epoch_secs, Some(1_700_001_800));
    assert_eq!(limits.weekly_resets_at_epoch_secs, Some(1_700_604_800));
}

#[test]
fn codex_rate_limit_parser_falls_back_when_aggregate_bucket_missing() {
    let payload = serde_json::json!({
        "result": {
            "rateLimitsByLimitId": {},
            "rateLimits": [
                { "windowDurationMins": 10080, "usedPercent": 35 },
                { "windowDurationMins": 300, "usedPercent": 4 }
            ]
        }
    });

    let limits = parse_codex_rate_limit_payload(&payload).unwrap();

    assert_eq!(limits.five_hour_used_percent, 4.0);
    assert_eq!(limits.weekly_used_percent, 35.0);
}

#[test]
fn codex_rate_limit_parser_selects_five_hour_and_weekly_windows() {
    let payload = serde_json::json!({
        "result": {
            "rateLimits": [
                { "windowDurationMins": 60, "usedPercent": 90 },
                { "windowDurationMins": 300, "usedPercent": 12 },
                { "windowDurationMins": 1440, "usedPercent": 80 },
                { "windowDurationMins": 10080, "usedPercent": 44 }
            ],
            "rate_limit_reached": true
        }
    });

    let limits = parse_codex_rate_limit_payload(&payload).unwrap();

    assert_eq!(limits.five_hour_used_percent, 12.0);
    assert_eq!(limits.weekly_used_percent, 44.0);
    assert!(limits.rate_limit_reached);
}

#[test]
fn codex_rate_limit_parser_detects_underscore_rate_limit_reached_type() {
    let payload = serde_json::json!({
        "result": {
            "rateLimits": [
                { "windowDurationMins": 300, "usedPercent": 10 },
                { "windowDurationMins": 10080, "usedPercent": 20 }
            ],
            "response": {
                "type": "rate_limit_reached"
            }
        }
    });

    let limits = parse_codex_rate_limit_payload(&payload).unwrap();

    assert!(limits.rate_limit_reached);
}

#[test]
fn legacy_auto_open_output_config_values_are_ignored() {
    for config in [
        r#"{"tasks":{"auto_open_output":true}}"#,
        r#"{"tasks":{"auto_open_output":false}}"#,
        r#"{"tasks":{"auto_open_output":"no"}}"#,
        r#"{"tasks":{"auto_open_output":{"enabled":true}}}"#,
    ] {
        let parsed = parse_tui_config(config).unwrap();
        assert!(!parsed.tasks.auto_triage);
    }
}

#[test]
fn retired_auto_dependency_checks_config_values_are_ignored() {
    for config in [
        r#"{"tasks":{"auto_dependency_checks":true}}"#,
        r#"{"tasks":{"auto_dependency_checks":false}}"#,
        r#"{"tasks":{"auto_dependency_checks":"legacy"}}"#,
        r#"{"tasks":{"auto_dependency_checks":{"enabled":true}}}"#,
    ] {
        assert_eq!(parse_tui_config(config).unwrap(), TuiConfig::default());
    }
}

#[test]
fn auto_triage_config_defaults_and_honors_new_key_precedence() {
    let default_config = parse_tui_config("{}").unwrap();
    let enabled = parse_tui_config(r#"{"tasks":{"auto_triage":true}}"#).unwrap();
    let disabled = parse_tui_config(r#"{"tasks":{"auto_triage":false}}"#).unwrap();
    let legacy = parse_tui_config(r#"{"tasks":{"backlog_auto_triage":true}}"#).unwrap();
    let canonical_wins =
        parse_tui_config(r#"{"tasks":{"auto_triage":false,"backlog_auto_triage":true}}"#).unwrap();

    assert!(!default_config.tasks.auto_triage);
    assert!(enabled.tasks.auto_triage);
    assert!(!disabled.tasks.auto_triage);
    assert!(legacy.tasks.auto_triage);
    assert!(!canonical_wins.tasks.auto_triage);
}

#[test]
fn run_max_active_config_defaults_parses_and_validates() {
    let cpu_default = default_max_active_tasks();
    let valid = parse_tui_config(r#"{"tasks":{"max_active":1}}"#).unwrap();

    assert_eq!(parse_tui_config("{}").unwrap().tasks.max_active, None);
    assert_eq!(valid.tasks.max_active, Some(1));
    assert!(parse_tui_config(r#"{"tasks":{"max_active":0}}"#).is_err());
    assert!(
        parse_tui_config(&format!(
            r#"{{"tasks":{{"max_active":{}}}}}"#,
            cpu_default + 1
        ))
        .is_err()
    );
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
fn footer_worktree_status_counts_retained_leased_and_idle_slots() {
    let (_temp, root) = temp_root();
    assert_eq!(forgra_worktree_counts(&root), WorktreeCounts::default());

    let running_run = uuid::Uuid::new_v4();
    let completed_run = uuid::Uuid::new_v4();
    let stale_run = uuid::Uuid::new_v4();
    write_task_with_id(&root, running_run, "running", TaskStatus::Running);
    write_task_with_id(&root, completed_run, "completed", TaskStatus::Completed);
    let worktrees_root = forgra_root(&root).join("worktrees");
    fs::create_dir_all(
        worktrees_root
            .join(running_run.to_string())
            .join("implement"),
    )
    .unwrap();
    fs::create_dir_all(
        worktrees_root
            .join(completed_run.to_string())
            .join("review"),
    )
    .unwrap();
    fs::create_dir_all(worktrees_root.join("not-a-run").join("ignored")).unwrap();
    write_pool_slot(&root, "leased-by-metadata", Some(running_run), None);
    write_pool_slot(&root, "leased-by-file", None, Some(running_run));
    write_pool_slot(&root, "stale-owner", Some(stale_run), None);
    write_pool_slot(&root, "idle-slot", None, None);
    fs::write(
        worktree_pool_root(&root).join("orphan-metadata.json"),
        serde_json::json!({
            "id": "orphan-metadata",
            "owner": {
                "task_id": stale_run,
                "step_id": "implement"
            },
        })
        .to_string(),
    )
    .unwrap();
    fs::write(
        worktree_pool_root(&root).join("orphan-lease.lease"),
        serde_json::json!({
            "task_id": stale_run,
            "step_id": "implement"
        })
        .to_string(),
    )
    .unwrap();

    let counts = forgra_worktree_counts(&root);
    assert_eq!(
        counts,
        WorktreeCounts {
            active: 3,
            idle: 1,
            retained: 2
        }
    );

    let app = test_app(root);
    let footer = app.footer_field(FooterField::Worktrees).unwrap();
    assert_eq!(footer, ("worktrees 5/6".to_owned(), FooterTone::Warning));
}

#[test]
fn footer_worktree_status_displays_stale_retained_worktree() {
    let (_temp, root) = temp_root();
    let stale_run = uuid::Uuid::new_v4();
    fs::create_dir_all(
        forgra_root(&root)
            .join("worktrees")
            .join(stale_run.to_string())
            .join("implement"),
    )
    .unwrap();

    assert_eq!(
        forgra_worktree_counts(&root),
        WorktreeCounts {
            active: 0,
            idle: 0,
            retained: 1
        }
    );
    let app = test_app(root);
    assert_eq!(
        app.footer_field(FooterField::Worktrees).unwrap(),
        ("worktrees 1/1".to_owned(), FooterTone::Warning)
    );
}

#[test]
fn footer_worktree_status_ignores_readonly_active_tasks_without_worktrees() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();

    seed_active_task_tab(&mut app, "readonly");

    assert_eq!(
        forgra_worktree_counts(&app.base_dir),
        WorktreeCounts::default()
    );
    assert_eq!(
        app.footer_field(FooterField::Worktrees).unwrap(),
        ("worktrees 0/0".to_owned(), FooterTone::Muted)
    );
}

#[test]
fn footer_worktree_status_suppresses_small_cached_idle_reclaimable_size() {
    let (_temp, root) = temp_root();
    write_pool_slot(&root, "idle-slot", None, None);
    let cache_file = worktree_pool_root(&root)
        .join("idle-slot")
        .join("target")
        .join("cache.bin");
    fs::create_dir_all(cache_file.parent().unwrap()).unwrap();
    fs::write(&cache_file, vec![1_u8; 2048]).unwrap();
    let mut app = test_app(root);
    app.refresh_project_state();

    assert_eq!(
        app.footer_field(FooterField::Worktrees).unwrap(),
        ("worktrees 0/1".to_owned(), FooterTone::Muted)
    );

    fs::write(&cache_file, vec![1_u8; 4096]).unwrap();
    assert_eq!(
        app.footer_field(FooterField::Worktrees).unwrap(),
        ("worktrees 0/1".to_owned(), FooterTone::Muted)
    );

    app.refresh_project_state();
    assert_eq!(
        app.footer_field(FooterField::Worktrees).unwrap(),
        ("worktrees 0/1".to_owned(), FooterTone::Muted)
    );
}

#[test]
fn footer_worktree_status_only_shows_idle_size_above_threshold() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    let threshold = 50_u64 * 1024 * 1024 * 1024;

    app.worktree_snapshot = WorktreeSnapshot {
        counts: WorktreeCounts {
            idle: 1,
            ..Default::default()
        },
        idle_reclaimable_bytes: Some(threshold),
    };
    assert_eq!(
        app.footer_field(FooterField::Worktrees).unwrap(),
        ("worktrees 0/1".to_owned(), FooterTone::Muted)
    );

    app.worktree_snapshot.idle_reclaimable_bytes = Some(threshold + 1);
    assert_eq!(
        app.footer_field(FooterField::Worktrees).unwrap(),
        ("worktrees 0/1 idle 50.0 GB".to_owned(), FooterTone::Muted)
    );
}

#[test]
fn worktree_footer_click_anchors_prune_confirmation_near_footer() {
    let (_temp, root) = temp_root();
    write_pool_slot(&root, "idle-slot", None, None);
    let mut app = test_app(root);
    app.refresh_project_state();
    render_to_buffer(&mut app, 100, 24);
    let footer_hit = app
        .layout
        .footer_field_hits
        .iter()
        .find(|hit| hit.field == FooterField::Worktrees)
        .copied()
        .expect("worktree footer hit");

    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        footer_hit.area.x,
        footer_hit.area.y,
    ));

    assert!(app.confirmation.is_some());
    assert_eq!(
        app.worktree_prune_confirmation_anchor,
        Some(footer_hit.area)
    );
    let buffer = render_to_buffer(&mut app, 100, 24);
    let footer_y = buffer.area.height.saturating_sub(1);
    let confirm = confirmation_button_hit(&app, ConfirmationButton::Confirm);
    let cancel = confirmation_button_hit(&app, ConfirmationButton::Cancel);
    assert!(confirm.area.y < footer_y);
    assert!(cancel.area.y < footer_y);

    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        cancel.area.x,
        cancel.area.y,
    ));

    assert!(app.confirmation.is_none());
    assert!(app.worktree_prune_confirmation_anchor.is_none());
}

#[tokio::test]
async fn worktree_footer_confirm_action_prunes_idle_pooled_slots() {
    let (_temp, root) = temp_git_root();
    let repo = crate::git::GitRepo::require(&root).unwrap();
    let task_id = uuid::Uuid::new_v4();
    let worktree = repo.acquire_pooled_worktree(task_id, "implement").unwrap();
    fs::create_dir_all(worktree.join("target")).unwrap();
    fs::write(worktree.join("target").join("cache.bin"), vec![1_u8; 1024]).unwrap();
    repo.release_pooled_worktree(&worktree, task_id, "implement")
        .unwrap();
    let mut app = test_app(root);
    app.refresh_project_state();

    app.confirm_prune_idle_worktrees();
    let (message, action) = app.confirmation.take().unwrap();
    assert!(message.contains("Prune 1 idle pooled worktree slot(s)"));
    assert!(message.contains("Active, waiting, retained, and per-task worktrees"));
    assert!(matches!(action, ConfirmAction::PruneIdleWorktrees));

    let (app_tx, mut app_rx) = mpsc::unbounded_channel();
    let (log_tx, _) = mpsc::unbounded_channel();
    app.execute_confirmed(action, &app_tx, &log_tx).unwrap();

    assert!(app.worktree_prune_pending);
    assert_eq!(
        app.status_message.as_deref(),
        Some("pruning idle worktrees...")
    );
    let message = tokio::time::timeout(Duration::from_secs(5), app_rx.recv())
        .await
        .expect("prune worker finished")
        .expect("prune worker message");
    if let TuiMessage::WorktreePruneFinished { result: Ok(report) } = &message {
        assert_eq!(report.slot_count, 1);
        assert_eq!(report.failed_count, 0);
        assert!(report.reclaimed_bytes >= 1024);
    } else {
        panic!("expected successful worktree prune message");
    }
    app.handle_tui_message(message);

    assert!(!worktree.exists());
    assert!(!app.worktree_prune_pending);
    assert_eq!(app.worktree_snapshot.counts.idle, 0);
    assert!(
        app.status_message
            .as_deref()
            .is_some_and(|message| message.contains("pruned 1 idle pooled worktree slot"))
    );
}

#[test]
fn worktree_prune_finished_reports_blocked_slots() {
    let (_temp, root) = temp_root();
    let blocked_path = root.join(".forgra/worktrees/pool/blocked-slot");
    let mut app = test_app(root);
    app.worktree_prune_pending = true;
    app.handle_tui_message(TuiMessage::WorktreePruneFinished {
        result: Ok(WorktreePruneReport {
            dry_run: false,
            slots: Vec::new(),
            slot_count: 0,
            reclaimed_bytes: 0,
            failures: vec![crate::git::WorktreePruneFailure {
                slot_id: "blocked-slot".to_owned(),
                path: blocked_path,
                error: "access denied".to_owned(),
            }],
            failed_count: 1,
        }),
    });

    assert!(!app.worktree_prune_pending);
    assert!(
        app.status_message
            .as_deref()
            .is_some_and(|message| message.contains("1 blocked"))
    );
    assert!(app.worktree_warning.as_deref().is_some_and(
        |message| message.contains("blocked-slot") && message.contains("access denied")
    ));
}

#[test]
fn footer_background_uses_footer_bg_across_full_row() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    app.palette.footer_bg = Color::Rgb(9, 10, 11);

    let buffer = render_to_buffer(&mut app, 90, 12);
    let y = buffer.area.height.saturating_sub(1);

    for x in 0..buffer.area.width {
        assert_eq!(buffer[(x, y)].bg, app.palette.footer_bg);
    }
}

#[test]
fn doctor_status_footer_text_covers_pending_ok_missing_and_not_run() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();

    assert_eq!(
        app.footer_field(FooterField::DoctorStatus).unwrap(),
        ("doctor running".to_owned(), FooterTone::Warning)
    );

    app.doctor_pending = false;
    app.doctor_report = Some(doctor_report(true, true));
    assert_eq!(
        app.footer_field(FooterField::DoctorStatus).unwrap(),
        ("doctor ok".to_owned(), FooterTone::Success)
    );

    app.doctor_report = Some(doctor_report(false, false));
    assert_eq!(
        app.footer_field(FooterField::DoctorStatus).unwrap(),
        (
            "doctor missing 1 tools, 1 harnesses".to_owned(),
            FooterTone::Error
        )
    );

    let mut trust_report = doctor_report(true, true);
    trust_report
        .config_trust_warnings
        .push("untrusted Codex config".to_owned());
    app.doctor_report = Some(trust_report);
    assert_eq!(
        app.footer_field(FooterField::DoctorStatus).unwrap(),
        (
            "doctor warning 1 config trust".to_owned(),
            FooterTone::Warning
        )
    );

    app.doctor_report = None;
    assert_eq!(
        app.footer_field(FooterField::DoctorStatus).unwrap(),
        ("doctor not run".to_owned(), FooterTone::Muted)
    );
}

#[test]
fn doctor_pane_renders_config_trust_warnings() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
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
fn doctor_pane_renders_recent_crash_summaries() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    app.doctor_pending = false;
    app.doctor_report = Some(DoctorReport {
        tools: Vec::new(),
        harnesses: Vec::new(),
        config_trust_warnings: Vec::new(),
        recent_crashes: vec![CrashSummary {
            path: ".forgra/crashes/1-2.md".to_owned(),
            timestamp_utc: "1970-01-01T00:00:00Z".to_owned(),
            unix_ms: 1,
            pid: 2,
            kind: "panic".to_owned(),
            summary: "boom".to_owned(),
        }],
    });
    app.open_core_tab(MainView::Doctor);

    let text = render_to_text(&mut app, 100, 24);

    assert!(text.contains("Recent Crashes"), "{text}");
    assert!(text.contains("panic pid=2 boom"), "{text}");
    assert!(text.contains(".forgra/crashes/1-2.md"), "{text}");
}

#[test]
fn doctor_pane_renders_delete_button_per_recent_crash() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    app.doctor_pending = false;
    app.doctor_report = Some(DoctorReport {
        tools: Vec::new(),
        harnesses: Vec::new(),
        config_trust_warnings: Vec::new(),
        recent_crashes: vec![
            CrashSummary {
                path: ".forgra/crashes/1-2.md".to_owned(),
                timestamp_utc: "1970-01-01T00:00:00Z".to_owned(),
                unix_ms: 1,
                pid: 2,
                kind: "panic".to_owned(),
                summary: "first".to_owned(),
            },
            CrashSummary {
                path: ".forgra/crashes/3-4.md".to_owned(),
                timestamp_utc: "1970-01-01T00:00:03Z".to_owned(),
                unix_ms: 3,
                pid: 4,
                kind: "tui_error".to_owned(),
                summary: "second".to_owned(),
            },
        ],
    });
    app.open_core_tab(MainView::Doctor);

    let text = render_to_text(&mut app, 100, 40);

    assert_eq!(text.matches("[ Delete ]").count(), 2, "{text}");
    let delete_indices = app
        .layout
        .main_content_hits
        .iter()
        .filter_map(|hit| match hit.kind {
            MainContentHitKind::DoctorCrashDelete(index) => Some(index),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(delete_indices, vec![0, 1]);
}

#[test]
fn doctor_pane_delete_hits_stay_on_button_after_long_crash_rows() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    app.doctor_pending = false;
    app.doctor_report = Some(DoctorReport {
        tools: Vec::new(),
        harnesses: Vec::new(),
        config_trust_warnings: Vec::new(),
        recent_crashes: vec![
            CrashSummary {
                path: format!(".forgra/crashes/{}.md", "a".repeat(220)),
                timestamp_utc: "1970-01-01T00:00:00Z".to_owned(),
                unix_ms: 1,
                pid: 2,
                kind: "panic".to_owned(),
                summary: "first".to_owned(),
            },
            CrashSummary {
                path: ".forgra/crashes/3-4.md".to_owned(),
                timestamp_utc: "1970-01-01T00:00:03Z".to_owned(),
                unix_ms: 3,
                pid: 4,
                kind: "tui_error".to_owned(),
                summary: "second".to_owned(),
            },
        ],
    });
    app.open_core_tab(MainView::Doctor);

    let buffer = render_to_buffer(&mut app, 100, 40);
    let delete_hits = app
        .layout
        .main_content_hits
        .iter()
        .filter_map(|hit| match hit.kind {
            MainContentHitKind::DoctorCrashDelete(index) => Some((index, hit.clone())),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(delete_hits.len(), 2);
    let second_hit = &delete_hits[1].1;

    let second_row = buffer_row_text(&buffer, second_hit.area.y, 0, buffer.area.width);
    assert!(
        second_row.contains("[ Delete ]") && second_row.contains("second"),
        "{second_row}\n{}",
        buffer_to_text(&buffer)
    );
}

#[test]
fn doctor_crash_delete_click_removes_file_row_and_warning_without_confirmation() {
    let (_temp, root) = temp_root();
    let crashes = forgra_root(&root).join("crashes");
    fs::create_dir_all(&crashes).unwrap();
    let now_ms = OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000;
    let crash_path = crashes.join(format!("{now_ms}-44.md"));
    fs::write(
        &crash_path,
        format!(
            "# Forgra Crash Report\n\n| Field | Value |\n| --- | --- |\n| Kind | panic |\n| Timestamp UTC | now |\n| Unix Millis | {now_ms} |\n| PID | 44 |\n| Summary | boom |\n",
        ),
    )
    .unwrap();
    let mut app = test_app(root.clone());
    assert!(app.crash_warning.is_some());
    app.doctor_pending = false;
    app.doctor_report = Some(DoctorReport {
        tools: Vec::new(),
        harnesses: Vec::new(),
        config_trust_warnings: Vec::new(),
        recent_crashes: vec![CrashSummary {
            path: crash_path.to_string(),
            timestamp_utc: "now".to_owned(),
            unix_ms: now_ms,
            pid: 44,
            kind: "panic".to_owned(),
            summary: "boom".to_owned(),
        }],
    });
    app.open_core_tab(MainView::Doctor);
    render_to_text(&mut app, 100, 24);
    let hit = main_hit(&app, |kind| {
        matches!(kind, MainContentHitKind::DoctorCrashDelete(0))
    });

    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        hit.area.x,
        hit.area.y,
    ));

    assert!(!crash_path.exists());
    assert!(
        app.doctor_report
            .as_ref()
            .unwrap()
            .recent_crashes
            .is_empty()
    );
    assert!(app.crash_warning.is_none());
    assert!(app.confirmation.is_none());
    assert_eq!(app.status_message.as_deref(), Some("crash report deleted"));
    let text = render_to_text(&mut app, 100, 24);
    assert!(text.contains("none"), "{text}");
    assert!(!text.contains("boom"), "{text}");
}

#[test]
fn doctor_crash_delete_click_removes_missing_stale_row() {
    let (_temp, root) = temp_root();
    let missing_path = forgra_root(&root).join("crashes").join("missing.md");
    let mut app = test_app(root);
    app.doctor_pending = false;
    app.doctor_report = Some(DoctorReport {
        tools: Vec::new(),
        harnesses: Vec::new(),
        config_trust_warnings: Vec::new(),
        recent_crashes: vec![CrashSummary {
            path: missing_path.to_string(),
            timestamp_utc: "now".to_owned(),
            unix_ms: 1,
            pid: 44,
            kind: "panic".to_owned(),
            summary: "stale".to_owned(),
        }],
    });
    app.crash_warning = Some("Recent Forgra crash reports".to_owned());
    app.open_core_tab(MainView::Doctor);
    render_to_text(&mut app, 100, 24);
    let hit = main_hit(&app, |kind| {
        matches!(kind, MainContentHitKind::DoctorCrashDelete(0))
    });

    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        hit.area.x,
        hit.area.y,
    ));

    assert!(
        app.doctor_report
            .as_ref()
            .unwrap()
            .recent_crashes
            .is_empty()
    );
    assert!(app.crash_warning.is_none());
    assert!(app.confirmation.is_none());
    assert_eq!(
        app.status_message.as_deref(),
        Some("crash report already removed")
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
                "interactive_harness": "claude",
                "interactive_preset": "plan",
                "targets": {
                    "codex": {
                        "model": "gpt-5",
                        "effort": "high",
                        "model_presets": ["gpt-5", "gpt-5-codex"]
                    },
                    "claude": {
                        "model": "claude-opus",
                        "effort": "max"
                    }
                }
            }
        }"#,
    )
    .unwrap();

    assert_eq!(config.composer.mode, ComposerMode::Interactive);
    assert_eq!(
        config.composer.interactive_harness,
        InteractiveHarness::Claude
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
fn stale_composer_aliases_are_ignored() {
    let aliases_only = parse_tui_config(
        r#"{
            "composer": {
                "selected_workflow": "ask",
                "selected_interactive_harness": "opencode"
            }
        }"#,
    )
    .unwrap();

    assert_eq!(aliases_only.composer.workflow_id, "plan_implement_review");
    assert_eq!(
        aliases_only.composer.interactive_harness,
        InteractiveHarness::Codex
    );

    let canonical = parse_tui_config(
        r#"{
            "composer": {
                "workflow": "ask",
                "selected_workflow": "plan_implement_review",
                "interactive_harness": "opencode",
                "selected_interactive_harness": "claude"
            }
        }"#,
    )
    .unwrap();

    assert_eq!(canonical.composer.workflow_id, "ask");
    assert_eq!(
        canonical.composer.interactive_harness,
        InteractiveHarness::OpenCode
    );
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

    assert!(
        error
            .to_string()
            .contains("removed TUI config key 'github'")
    );
}

#[test]
fn removed_tui_composer_config_keys_are_rejected() {
    let interactive_agent = parse_tui_config(
        r#"{
            "unknown": true,
            "composer": {
                "interactive_agent": "claude",
                "unknown": "ignored"
            }
        }"#,
    )
    .unwrap_err();
    assert!(
        interactive_agent
            .to_string()
            .contains("composer.interactive_agent")
    );

    let role_overrides = parse_tui_config(
        r#"{
            "composer": {
                "role_overrides": {
                    "review": { "harness": "opencode" }
                }
            }
        }"#,
    )
    .unwrap_err();
    assert!(
        role_overrides
            .to_string()
            .contains("composer.role_overrides")
    );
}

#[test]
fn composer_config_accepts_custom_target_specific_effort() {
    let config = parse_tui_config(
        r#"{
            "composer": {
                "targets": {
                    "opencode": { "effort": "xhigh" }
                }
            }
        }"#,
    )
    .unwrap();

    assert_eq!(
        config
            .composer
            .targets
            .get(&InteractiveHarness::OpenCode)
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
                        "harness": "claude",
                        "model": "sonnet",
                        "effort": "high",
                        "skill": "grill-me",
                        "automation": "auto",
                        "bypass": true
                    },
                    "review": {
                        "skill": null
                    },
                    "run_checks": {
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
    assert_eq!(plan.harness, Some(HarnessKind::Claude));
    assert_eq!(plan.model.as_deref(), Some("sonnet"));
    assert_eq!(plan.effort.as_deref(), Some("high"));
    assert_eq!(
        plan.skill,
        Some(StepSkillOverride::Skill("grill-me".to_owned()))
    );
    assert_eq!(plan.automation, Some(StepAutomationMode::Automatic));
    assert!(plan.bypass);
    let review = config
        .workflow_overrides
        .get("plan_implement_review")
        .unwrap()
        .get("review")
        .unwrap();
    assert_eq!(review.skill, Some(StepSkillOverride::None));
    let run_checks = config
        .workflow_overrides
        .get("plan_implement_review")
        .unwrap()
        .get("run_checks")
        .unwrap();
    assert_eq!(
        run_checks.commands.as_ref().unwrap(),
        &vec![
            vec!["cargo".to_owned(), "test".to_owned()],
            vec!["cargo".to_owned(), "fmt".to_owned(), "--check".to_owned()],
        ]
    );

    let (_temp, root) = temp_root();
    write_tui_config(&root, r#"{"icons":"ascii"}"#);
    save_tui_workflow_overrides_config(&root, &config.workflow_overrides).unwrap();
    let value: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(tui_config_path(&root)).unwrap()).unwrap();

    assert_eq!(value["icons"], "ascii");
    assert_eq!(
        value["workflow_overrides"]["plan_implement_review"]["plan"]["harness"],
        "claude"
    );
    assert_eq!(
        value["workflow_overrides"]["plan_implement_review"]["plan"]["automation"],
        "auto"
    );
    assert_eq!(
        value["workflow_overrides"]["plan_implement_review"]["plan"]["bypass"],
        true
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
        value["workflow_overrides"]["plan_implement_review"]["run_checks"]["commands"][0][1],
        "test"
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
fn onboarding_marker_config_parses_and_saves_preserving_keys() {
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
    write_tui_config(
        &root,
        r#"{"icons":"nerd","unknown":17,"onboarding":{"other":7}}"#,
    );
    save_tui_onboarding_marker_config(&root, true, "2026-06-30T00:00:00Z").unwrap();
    let value: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(tui_config_path(&root)).unwrap()).unwrap();

    assert_eq!(value["icons"], "nerd");
    assert_eq!(value["unknown"], 17);
    assert_eq!(value["onboarding"]["other"], 7);
    assert_eq!(value["onboarding"]["completed_version"], 1);
    assert_eq!(value["onboarding"]["skipped"], true);
}

#[test]
fn first_launch_onboarding_skip_writes_marker() {
    let (_temp, root) = temp_root();
    let mut app = TuiApp::new(root.clone()).unwrap();

    assert!(app.onboarding.is_some());

    app.skip_onboarding();

    assert!(app.onboarding.is_none());
    let value: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(tui_config_path(&root)).unwrap()).unwrap();
    assert_eq!(value["onboarding"]["completed_version"], 1);
    assert_eq!(value["onboarding"]["skipped"], true);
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
fn first_launch_onboarding_renders_modal() {
    let (_temp, root) = temp_root();
    let mut app = TuiApp::new(root).unwrap();

    let buffer = render_to_buffer(&mut app, 100, 30);
    let text = buffer_to_text(&buffer);
    let hit = onboarding_body_hit(&app);
    let popup_width = onboarding_popup_width(&app);
    let popup_height = onboarding_popup_height(&app);
    let popup_x = buffer.area.width.saturating_sub(popup_width) / 2;
    let popup_y = buffer.area.height.saturating_sub(popup_height) / 2;
    let header_row = row_containing(&buffer, "Step 1 of 2").expect("onboarding header");

    assert!(text.contains("Onboarding"), "{text}");
    assert!(!text.contains("First-Run Onboarding"), "{text}");
    assert!(text.contains("Step 1 of 2"), "{text}");
    assert!(text.contains("Setup"), "{text}");
    assert!(text.contains("Automation"), "{text}");
    assert!(!text.contains("Harnesses"), "{text}");
    assert!(text.contains("Harness"), "{text}");
    assert!(text.contains("State"), "{text}");
    assert!(text.contains("Version"), "{text}");
    assert!(text.contains("Manual"), "{text}");
    assert!(text.contains("Semi-auto"), "{text}");
    assert!(text.contains("Auto"), "{text}");
    assert!(
        text.contains("Best for first tasks or sensitive repos; review every step."),
        "{text}"
    );
    assert!(
        text.contains("Best for most projects; keep key checkpoints, automate routine approvals."),
        "{text}"
    );
    assert!(
        text.contains("Best for trusted tasks in disposable branches; let agents proceed."),
        "{text}"
    );
    assert!(text.contains("[Tab Focus]"), "{text}");
    assert!(text.contains("[Enter/N Next]"), "{text}");
    assert!(!text.contains("[Esc Dismiss]"), "{text}");
    assert!(!text.contains("[S Skip]"), "{text}");
    assert_eq!(hit.body_area.x, popup_x.saturating_add(3));
    assert_eq!(header_row, popup_y.saturating_add(2));
    assert!(!text.contains("Step 2 of 2  Harnesses"), "{text}");
    assert!(!text.contains("Choose Automation"), "{text}");
    assert!(!text.contains("[Enter Select]"), "{text}");
    assert!(!text.contains("Manual  manual"), "{text}");
    assert!(!text.contains("Semi-auto  semi-auto"), "{text}");
    assert!(!text.contains("Auto  auto"), "{text}");
}

#[test]
fn onboarding_setup_page_renders_versions_and_states() {
    let (_temp, root) = temp_root();
    let mut app = TuiApp::new(root).unwrap();
    app.onboarding.as_mut().unwrap().step = OnboardingStep::Setup;

    let pending_text = render_to_text(&mut app, 120, 30);

    assert!(pending_text.contains("Step 1 of 2"), "{pending_text}");
    assert!(pending_text.contains("Setup"), "{pending_text}");
    assert!(pending_text.contains("Automation"), "{pending_text}");
    assert!(!pending_text.contains("Harnesses"), "{pending_text}");
    assert!(pending_text.contains("Harness"), "{pending_text}");
    assert!(pending_text.contains("State"), "{pending_text}");
    assert!(pending_text.contains("Version"), "{pending_text}");
    assert!(pending_text.contains("detecting"), "{pending_text}");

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
                name: "claude".to_owned(),
                path: Some("claude-path".to_owned()),
                available: true,
                version: None,
                auth: "ok".to_owned(),
                adapter: "test".to_owned(),
            },
            HarnessCapability {
                name: "opencode".to_owned(),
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
        onboarding.step = OnboardingStep::Setup;
        onboarding.setup_focus = OnboardingSetupFocus::Harnesses;
    }

    let buffer = render_to_buffer(&mut app, 120, 30);
    let text = buffer_to_text(&buffer);
    let codex_row = row_containing(&buffer, "Codex")
        .map(|row| buffer_row_text(&buffer, row, 0, buffer.area.width))
        .expect("Codex row");
    let claude_row = row_containing(&buffer, "Claude")
        .map(|row| buffer_row_text(&buffer, row, 0, buffer.area.width))
        .expect("Claude row");
    let opencode_row = row_containing(&buffer, "OpenCode")
        .map(|row| buffer_row_text(&buffer, row, 0, buffer.area.width))
        .expect("OpenCode row");

    assert!(text.contains("Version"), "{text}");
    assert!(codex_row.contains("primary"), "{codex_row}");
    assert!(codex_row.contains("codex 1.2.3"), "{codex_row}");
    assert!(claude_row.contains("disabled"), "{claude_row}");
    assert!(claude_row.contains("-"), "{claude_row}");
    assert!(opencode_row.contains("missing"), "{opencode_row}");
    assert!(opencode_row.contains("-"), "{opencode_row}");
    assert!(!codex_row.contains("available"), "{codex_row}");
    assert!(!claude_row.contains("available"), "{claude_row}");
    assert!(!opencode_row.contains("available"), "{opencode_row}");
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
        onboarding.step = OnboardingStep::Setup;
        onboarding.detection_started = true;
        onboarding.selected_harness = onboarding
            .harnesses
            .iter()
            .position(|choice| choice.harness == HarnessKind::Codex)
            .unwrap();
    }

    app.handle_onboarding_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE), &app_tx)
        .unwrap();
    {
        let onboarding = app.onboarding.as_ref().unwrap();
        assert_eq!(onboarding.setup_focus, OnboardingSetupFocus::Automation);
        assert_eq!(onboarding.automation, OnboardingAutomationChoice::Auto);
        assert_eq!(
            onboarding.harnesses[onboarding.selected_harness].harness,
            HarnessKind::Codex
        );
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
    assert_eq!(app.onboarding.as_ref().unwrap().step, OnboardingStep::Setup);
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
    app.onboarding.as_mut().unwrap().detection_started = true;
    app.handle_onboarding_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), &app_tx)
        .unwrap();

    assert_eq!(
        app.onboarding.as_ref().unwrap().step,
        OnboardingStep::Checks
    );
}

#[test]
fn onboarding_project_checks_render_explicit_harness_status() {
    let (_temp, root) = temp_root();
    let mut app = TuiApp::new(root).unwrap();
    {
        let onboarding = app.onboarding.as_mut().unwrap();
        onboarding.step = OnboardingStep::Checks;
        onboarding.primary_harness = Some(HarnessKind::Codex);
        onboarding.detection_pending = true;
        onboarding.detection_result = ProjectDetectionResult {
            project_type_label: "Rust".to_owned(),
            commands: vec![vec!["cargo".to_owned(), "test".to_owned()]],
            source: "local Cargo.toml heuristic".to_owned(),
            rationale: "Cargo manifest detected.".to_owned(),
            environment_setup: None,
        };
        onboarding.check_commands = onboarding.detection_result.commands.clone();
    }

    let pending_buffer = render_to_buffer(&mut app, 120, 30);
    let pending_text = buffer_to_text(&pending_buffer);
    let defaults_row = row_containing(&pending_buffer, "asking Codex for better check commands...")
        .map(|row| buffer_row_text(&pending_buffer, row, 0, pending_buffer.area.width))
        .expect("pending defaults row");
    assert!(defaults_row.contains("Defaults"), "{defaults_row}");
    assert!(
        defaults_row.contains("asking Codex for better check commands..."),
        "{defaults_row}"
    );
    assert!(
        row_contains_running_status_icon(&defaults_row, app.icon_mode),
        "{pending_text}"
    );
    assert!(pending_text.contains("Source"), "{pending_text}");
    assert!(
        pending_text.contains("local Cargo.toml heuristic"),
        "{pending_text}"
    );
    assert!(
        pending_text.contains("Cargo manifest detected."),
        "{pending_text}"
    );
    assert!(pending_text.contains("Check Commands"), "{pending_text}");
    assert!(pending_text.contains("cargo test"), "{pending_text}");
    assert!(pending_text.contains("[Apply disabled]"), "{pending_text}");

    app.onboarding.as_mut().unwrap().detection_pending = false;

    let ready_text = render_to_text(&mut app, 120, 30);
    assert!(ready_text.contains("Defaults  ready"), "{ready_text}");
    assert!(
        ready_text.contains("local Cargo.toml heuristic"),
        "{ready_text}"
    );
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
        onboarding.step = OnboardingStep::Checks;
        onboarding.primary_harness = Some(HarnessKind::Codex);
        onboarding.detection_pending = true;
        onboarding.detection_started = true;
        onboarding.detection_request_id = 3;
        onboarding.check_commands = vec![vec!["git".to_owned(), "status".to_owned()]];
    }

    let pending_text = render_to_text(&mut app, 120, 30);
    assert!(pending_text.contains("git status"), "{pending_text}");
    assert!(pending_text.contains("[Apply disabled]"), "{pending_text}");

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
        assert_eq!(onboarding.step, OnboardingStep::Checks);
        assert!(onboarding.editing_command.is_none());
        assert_eq!(
            onboarding.check_commands,
            vec![vec!["git".to_owned(), "status".to_owned()]]
        );
    }
    assert!(app.error_message.is_none());

    app.handle_tui_message(TuiMessage::Onboarding(TuiOnboardingMessage::DetectionFinished {
        request_id: 3,
        result: ProjectDetectionResult {
            project_type_label: "Rust".to_owned(),
            commands: vec![vec!["cargo".to_owned(), "test".to_owned()]],
            source: "harness".to_owned(),
            rationale: "Cargo manifest detected.".to_owned(),
            environment_setup: None,
        },
    }));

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
    fs::write(root.join("Cargo.toml"), "[package]\nname='demo'\n").unwrap();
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
    app.onboarding.as_mut().unwrap().step = OnboardingStep::Checks;

    app.start_onboarding_detection_if_needed_with_adapters(&app_tx, adapters);

    let local_commands = detect_project_locally(&root).commands;
    let pending_text = render_to_text(&mut app, 120, 30);
    assert!(pending_text.contains("[S Stop]"), "{pending_text}");
    assert!(pending_text.contains("[Detecting]"), "{pending_text}");
    wait_for_fake_calls(&fake, 1).await;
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
        assert_eq!(onboarding.check_commands, local_commands);
        assert_eq!(
            onboarding.detection_warning.as_deref(),
            Some("Defaults detection stopped; using local commands.")
        );
    }

    let late_message = receive_tui_message(&mut app_rx).await;
    app.handle_tui_message(late_message);

    let onboarding = app.onboarding.as_ref().unwrap();
    assert_eq!(onboarding.check_commands, local_commands);
    assert_eq!(
        onboarding.detection_warning.as_deref(),
        Some("Defaults detection stopped; using local commands.")
    );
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
    app.onboarding.as_mut().unwrap().step = OnboardingStep::Checks;

    app.start_onboarding_detection_if_needed_with_adapters(&app_tx, old_adapters);
    wait_for_fake_calls(&old_fake, 1).await;
    let old_request_id = app.onboarding.as_ref().unwrap().detection_request_id;

    app.handle_onboarding_key(
        KeyEvent::new(KeyCode::Char('S'), KeyModifiers::NONE),
        &app_tx,
    )
    .unwrap();
    app.skip_onboarding();
    app.start_onboarding_from_settings();
    app.onboarding.as_mut().unwrap().step = OnboardingStep::Checks;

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
    let new_late_message = receive_tui_message(&mut app_rx).await;
    app.handle_tui_message(new_late_message);
    assert!(!app.onboarding.as_ref().unwrap().detection_pending);
}

#[tokio::test]
async fn onboarding_stop_during_verification_cancels_check_and_keeps_dialog_open() {
    let (_temp, root) = temp_root();
    let mut app = TuiApp::new(root.clone()).unwrap();
    app.icon_mode = IconMode::Ascii;
    let (app_tx, mut app_rx) = mpsc::unbounded_channel();
    let check = long_running_onboarding_check_command(&root, "onboarding-long-check");
    app.handle_tui_message(TuiMessage::DoctorFinished(onboarding_doctor_report(
        HarnessKind::Codex,
        true,
    )));
    app.onboarding.as_mut().unwrap().check_commands = vec![check.clone()];

    app.apply_onboarding_with_adapters(&app_tx, HarnessAdapterMap::new());
    let progress = receive_tui_message(&mut app_rx).await;
    app.handle_tui_message(progress);
    let original_request_id = app.onboarding.as_ref().unwrap().verification_request_id;

    app.handle_onboarding_key(
        KeyEvent::new(KeyCode::Char('S'), KeyModifiers::NONE),
        &app_tx,
    )
    .unwrap();

    {
        let onboarding = app.onboarding.as_ref().unwrap();
        assert_eq!(onboarding.step, OnboardingStep::Checks);
        assert!(!onboarding.verification_pending);
        assert!(onboarding.verification_cancellation_token.is_none());
        assert_ne!(onboarding.verification_request_id, original_request_id);
        assert_eq!(
            onboarding.verification_error.as_deref(),
            Some("verification stopped")
        );
        assert!(onboarding.verification_command_statuses.is_empty());
        assert_eq!(onboarding.check_commands, vec![check.clone()]);
    }

    let buffer = render_to_buffer(&mut app, 140, 30);
    let text = buffer_to_text(&buffer);
    assert!(text.contains("verification stopped"), "{text}");
    let command_row = row_containing(&buffer, "onboarding-long-check")
        .map(|row| buffer_row_text(&buffer, row, 0, buffer.area.width))
        .expect("long check command row");
    assert!(!command_row.contains("! "), "{command_row}");
    assert!(fs::read_to_string(crate::harness_config::config_path(&root)).is_err());
    assert!(fs::read_to_string(tui_config_path(&root)).is_err());

    receive_and_handle_onboarding_verification_finished(&mut app, &mut app_rx).await;

    let onboarding = app.onboarding.as_ref().unwrap();
    assert!(!onboarding.verification_pending);
    assert_eq!(
        onboarding.verification_error.as_deref(),
        Some("verification stopped")
    );
    assert!(onboarding.verification_command_statuses.is_empty());
    assert_eq!(onboarding.check_commands, vec![check]);
    assert!(fs::read_to_string(crate::harness_config::config_path(&root)).is_err());
    assert!(fs::read_to_string(tui_config_path(&root)).is_err());
}

#[test]
fn onboarding_checks_render_pending_verification_state() {
    let (_temp, root) = temp_root();
    let mut app = TuiApp::new(root).unwrap();
    app.icon_mode = IconMode::Ascii;
    let (app_tx, _) = mpsc::unbounded_channel();
    {
        let onboarding = app.onboarding.as_mut().unwrap();
        onboarding.step = OnboardingStep::Checks;
        onboarding.primary_harness = Some(HarnessKind::Codex);
        onboarding.verification_pending = true;
        onboarding.verification_request_id = 9;
        onboarding.verification_phase = Some(OnboardingVerificationPhase::InitialChecks);
        onboarding.selected_command = 1;
        onboarding.check_commands = vec![
            vec!["cargo".to_owned(), "fmt".to_owned(), "--check".to_owned()],
            vec!["cargo".to_owned(), "test".to_owned()],
        ];
    }
    app.handle_tui_message(TuiMessage::Onboarding(TuiOnboardingMessage::VerificationProgress {
        request_id: 9,
        progress: OnboardingVerificationProgress::CommandStarted {
            phase: OnboardingVerificationPhase::InitialChecks,
            index: 0,
            command: vec!["cargo".to_owned(), "fmt".to_owned(), "--check".to_owned()],
        },
    }));

    let buffer = render_to_buffer(&mut app, 120, 30);
    let text = buffer_to_text(&buffer);
    let fmt_row_index = row_containing(&buffer, "cargo fmt --check").expect("fmt command row");
    let command_row = buffer_row_text(&buffer, fmt_row_index, 0, buffer.area.width);
    let test_row_index = row_containing(&buffer, "cargo test").expect("test command row");
    let test_row = buffer_row_text(&buffer, test_row_index, 0, buffer.area.width);
    assert!(!text.contains("[Verifying checks]"), "{text}");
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
        text.contains("running check commands before saving onboarding"),
        "{text}"
    );

    app.handle_onboarding_key(
        KeyEvent::new(KeyCode::Char('e'), KeyModifiers::NONE),
        &app_tx,
    )
    .unwrap();
    assert!(app.onboarding.as_ref().unwrap().editing_command.is_none());
}

#[test]
fn onboarding_checks_render_live_command_progress() {
    let (_temp, root) = temp_root();
    let mut app = TuiApp::new(root).unwrap();
    app.icon_mode = IconMode::Ascii;
    let request_id = 17;
    let fmt = vec!["cargo".to_owned(), "fmt".to_owned()];
    let test = vec!["cargo".to_owned(), "test".to_owned()];
    {
        let onboarding = app.onboarding.as_mut().unwrap();
        onboarding.step = OnboardingStep::Checks;
        onboarding.verification_pending = true;
        onboarding.verification_request_id = request_id;
        onboarding.verification_phase = Some(OnboardingVerificationPhase::InitialChecks);
        onboarding.check_commands = vec![fmt.clone(), test.clone()];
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

    app.handle_tui_message(TuiMessage::Onboarding(TuiOnboardingMessage::VerificationProgress {
        request_id,
        progress: OnboardingVerificationProgress::CommandStarted {
            phase: OnboardingVerificationPhase::InitialChecks,
            index: 0,
            command: fmt.clone(),
        },
    }));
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

    app.handle_tui_message(TuiMessage::Onboarding(TuiOnboardingMessage::VerificationProgress {
        request_id,
        progress: OnboardingVerificationProgress::CommandFinished {
            phase: OnboardingVerificationPhase::InitialChecks,
            index: 0,
            result: check_command_progress_result(fmt.clone(), true),
        },
    }));
    app.handle_tui_message(TuiMessage::Onboarding(TuiOnboardingMessage::VerificationProgress {
        request_id,
        progress: OnboardingVerificationProgress::CommandStarted {
            phase: OnboardingVerificationPhase::InitialChecks,
            index: 1,
            command: test.clone(),
        },
    }));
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

    app.handle_tui_message(TuiMessage::Onboarding(TuiOnboardingMessage::VerificationProgress {
        request_id,
        progress: OnboardingVerificationProgress::CommandFinished {
            phase: OnboardingVerificationPhase::InitialChecks,
            index: 1,
            result: check_command_progress_result(test, false),
        },
    }));
    let failed = render_to_buffer(&mut app, 120, 30);
    let failed_test = row_containing(&failed, "cargo test")
        .map(|row| buffer_row_text(&failed, row, 0, failed.area.width))
        .expect("test command row");
    assert!(failed_test.contains("! cargo test"), "{failed_test}");
}

#[test]
fn onboarding_checks_repair_keeps_original_results_until_revised_rerun() {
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
        onboarding.step = OnboardingStep::Checks;
        onboarding.primary_harness = Some(HarnessKind::Codex);
        onboarding.verification_pending = true;
        onboarding.verification_request_id = request_id;
        onboarding.verification_phase = Some(OnboardingVerificationPhase::InitialChecks);
        onboarding.check_commands = vec![fmt.clone(), test.clone()];
    }
    app.handle_tui_message(TuiMessage::Onboarding(TuiOnboardingMessage::VerificationProgress {
        request_id,
        progress: OnboardingVerificationProgress::RepairStarted {
            result: Some(RunChecksResult {
                passed: false,
                summary: "1 check failed".to_owned(),
                commands: vec![
                    check_command_progress_result(fmt.clone(), true),
                    check_command_progress_result(test.clone(), false),
                ],
            }),
            error: None,
        },
    }));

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
        !repairing_text.contains("[Repairing checks]"),
        "{repairing_text}"
    );
    assert!(!repairing_text.contains("Verify"), "{repairing_text}");
    assert!(
        repairing_text.contains("asking Codex to revise checks and retrying once"),
        "{repairing_text}"
    );

    app.handle_tui_message(TuiMessage::Onboarding(TuiOnboardingMessage::VerificationProgress {
        request_id,
        progress: OnboardingVerificationProgress::RevisedCommandsReady {
            commands: vec![revised.clone()],
        },
    }));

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

    app.handle_tui_message(TuiMessage::Onboarding(TuiOnboardingMessage::VerificationProgress {
        request_id,
        progress: OnboardingVerificationProgress::CommandStarted {
            phase: OnboardingVerificationPhase::HarnessRepair,
            index: 0,
            command: revised,
        },
    }));
    let rerunning = render_to_buffer(&mut app, 140, 30);
    let rerun_row = row_containing(&rerunning, "cargo test --no-default-features")
        .map(|row| buffer_row_text(&rerunning, row, 0, rerunning.area.width))
        .expect("revised command row");
    assert!(row_contains_running_status_icon(&rerun_row, app.icon_mode));
}

#[test]
fn onboarding_checks_render_failed_command_status_icons() {
    let (_temp, root) = temp_root();
    let mut app = TuiApp::new(root).unwrap();
    app.icon_mode = IconMode::Ascii;
    {
        let onboarding = app.onboarding.as_mut().unwrap();
        onboarding.step = OnboardingStep::Checks;
        onboarding.check_commands = vec![
            vec!["cargo".to_owned(), "fmt".to_owned(), "--check".to_owned()],
            vec!["cargo".to_owned(), "test".to_owned()],
        ];
        onboarding.last_check_result = Some(RunChecksResult {
            passed: false,
            summary: "1 check failed".to_owned(),
            commands: vec![
                CheckCommandResult {
                    command: onboarding.check_commands[0].clone(),
                    status_code: Some(0),
                    success: true,
                    stdout: String::new(),
                    stderr: String::new(),
                },
                CheckCommandResult {
                    command: onboarding.check_commands[1].clone(),
                    status_code: Some(1),
                    success: false,
                    stdout: String::new(),
                    stderr: "test failed".to_owned(),
                },
            ],
        });
        onboarding.verification_error = Some("Revised checks still failed".to_owned());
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
    assert!(text.contains("Revised checks still failed"), "{text}");
}

#[test]
fn onboarding_checks_render_error_icons_without_command_results() {
    let (_temp, root) = temp_root();
    let mut app = TuiApp::new(root).unwrap();
    app.icon_mode = IconMode::Ascii;
    {
        let onboarding = app.onboarding.as_mut().unwrap();
        onboarding.step = OnboardingStep::Checks;
        onboarding.check_commands = vec![vec!["cargo".to_owned(), "test".to_owned()]];
        onboarding.verification_error = Some("runner unavailable".to_owned());
    }

    let buffer = render_to_buffer(&mut app, 120, 30);
    let text = buffer_to_text(&buffer);
    let command_row = row_containing(&buffer, "cargo test")
        .map(|row| buffer_row_text(&buffer, row, 0, buffer.area.width))
        .expect("check command row");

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
                name: "claude".to_owned(),
                path: Some("claude-path".to_owned()),
                available: true,
                version: Some("claude-code 1.0".to_owned()),
                auth: "ok".to_owned(),
                adapter: "test".to_owned(),
            },
            HarnessCapability {
                name: "opencode".to_owned(),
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
        onboarding.step = OnboardingStep::Setup;
        onboarding.setup_focus = OnboardingSetupFocus::Harnesses;
        onboarding.selected_harness = onboarding
            .harnesses
            .iter()
            .position(|choice| choice.harness == HarnessKind::Claude)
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
        onboarding.check_commands = onboarding.detection_result.commands.clone();
    }

    app.handle_onboarding_key(
        KeyEvent::new(KeyCode::Char('P'), KeyModifiers::NONE),
        &app_tx,
    )
    .unwrap();

    let current_request_id = {
        let onboarding = app.onboarding.as_ref().unwrap();
        assert_eq!(onboarding.primary_harness, Some(HarnessKind::Claude));
        assert!(!onboarding.detection_pending);
        assert!(!onboarding.detection_started);
        assert_ne!(onboarding.detection_request_id, 10);
        assert_ne!(onboarding.detection_result.project_type_label, "Old");
        onboarding.detection_request_id
    };

    app.handle_tui_message(TuiMessage::Onboarding(TuiOnboardingMessage::DetectionFinished {
        request_id: 10,
        result: ProjectDetectionResult {
            project_type_label: "Stale".to_owned(),
            commands: vec![vec!["stale".to_owned()]],
            source: "stale source".to_owned(),
            rationale: String::new(),
            environment_setup: None,
        },
    }));

    assert_ne!(
        app.onboarding
            .as_ref()
            .unwrap()
            .detection_result
            .project_type_label,
        "Stale"
    );

    app.handle_tui_message(TuiMessage::Onboarding(TuiOnboardingMessage::DetectionFinished {
        request_id: current_request_id,
        result: ProjectDetectionResult {
            project_type_label: "Fresh".to_owned(),
            commands: vec![vec!["fresh".to_owned()]],
            source: "fresh source".to_owned(),
            rationale: String::new(),
            environment_setup: None,
        },
    }));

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
async fn onboarding_apply_writes_roles_harnesses_checks_and_overrides_after_verification() {
    let (_temp, root) = temp_root();
    let mut app = TuiApp::new(root.clone()).unwrap();
    set_onboarding_skill_registry_for_project(&mut app, &root);
    let (app_tx, mut app_rx) = mpsc::unbounded_channel();
    let check = passing_onboarding_check_command(&root, "onboarding-pass");
    app.handle_tui_message(TuiMessage::DoctorFinished(onboarding_doctor_report(
        HarnessKind::Codex,
        true,
    )));
    {
        let onboarding = app.onboarding.as_mut().unwrap();
        onboarding.automation = OnboardingAutomationChoice::Manual;
        onboarding.check_commands = vec![check.clone()];
    }

    app.apply_onboarding_with_adapters(&app_tx, HarnessAdapterMap::new());
    assert!(app.onboarding.as_ref().unwrap().verification_pending);
    receive_and_handle_onboarding_verification_finished(&mut app, &mut app_rx).await;

    assert!(app.onboarding.is_none());
    let forgra_config: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(crate::harness_config::config_path(&root)).unwrap(),
    )
    .unwrap();
    assert_eq!(forgra_config["harnesses"]["enabled"][0], "codex");
    assert_eq!(forgra_config["roles"]["git"], "git");
    assert_eq!(
        forgra_config["roles"]["git_conflict_resolution"],
        "git_conflict_resolution"
    );
    assert_eq!(forgra_config["roles"]["triage"], "triage");
    assert_eq!(forgra_config["roles"]["plan"], "plan");
    assert_eq!(forgra_config["roles"]["implement"], "implement");
    assert_eq!(forgra_config["roles"]["review"], "review");
    assert_eq!(
        forgra_config["harness_profiles"]["review"]["harness"],
        "codex"
    );
    for profile_name in [
        "git",
        "git_conflict_resolution",
        "triage",
        "plan",
        "implement",
        "review",
    ] {
        assert_eq!(
            forgra_config["harness_profiles"][profile_name]["approval_policy"],
            "ask_user"
        );
    }
    assert_eq!(forgra_config["queue"]["checks"], json!([check]));

    let tui_config: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(tui_config_path(&root)).unwrap()).unwrap();
    assert_eq!(tui_config["onboarding"]["skipped"], false);
    assert_eq!(tui_config["git"]["remote_push_after_task_delivery"], false);
    assert_eq!(
        tui_config["workflow_overrides"]["ask"]["ask"]["automation"],
        "manual"
    );
    assert_eq!(
        tui_config["workflow_overrides"]["plan_implement_review"]["checks"]["commands"],
        forgra_config["queue"]["checks"]
    );
    assert_eq!(
        tui_config["workflow_overrides"]["plan_implement_review"]["plan"]["skill"],
        json!(null)
    );
}

#[tokio::test]
async fn onboarding_apply_persists_grill_me_plan_skill_when_discovered() {
    let (_temp, root) = temp_root();
    write_test_skill(&root, "grill-me");
    let mut app = TuiApp::new(root.clone()).unwrap();
    set_onboarding_skill_registry_for_project(&mut app, &root);
    let (app_tx, mut app_rx) = mpsc::unbounded_channel();
    let check = passing_onboarding_check_command(&root, "onboarding-grill-me-skill");
    app.handle_tui_message(TuiMessage::DoctorFinished(onboarding_doctor_report(
        HarnessKind::Codex,
        true,
    )));
    app.onboarding.as_mut().unwrap().check_commands = vec![check];

    app.apply_onboarding_with_adapters(&app_tx, HarnessAdapterMap::new());
    receive_and_handle_onboarding_verification_finished(&mut app, &mut app_rx).await;

    assert!(app.onboarding.is_none());
    let tui_config: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(tui_config_path(&root)).unwrap()).unwrap();
    assert_eq!(
        tui_config["workflow_overrides"]["plan_implement_review"]["plan"]["skill"],
        "grill-me"
    );
}

#[tokio::test]
async fn onboarding_auto_codex_apply_creates_trust_for_written_profiles() {
    let (_temp, root) = temp_root();
    init_git_repo(&root);
    let mut app = TuiApp::new(root.clone()).unwrap();
    let (app_tx, mut app_rx) = mpsc::unbounded_channel();
    let check = passing_onboarding_check_command(&root, "onboarding-auto-codex-trust");
    app.handle_tui_message(TuiMessage::DoctorFinished(onboarding_doctor_report(
        HarnessKind::Codex,
        true,
    )));
    {
        let onboarding = app.onboarding.as_mut().unwrap();
        onboarding.automation = OnboardingAutomationChoice::Auto;
        onboarding.check_commands = vec![check];
    }

    app.apply_onboarding_with_adapters(&app_tx, HarnessAdapterMap::new());
    receive_and_handle_onboarding_verification_finished(&mut app, &mut app_rx).await;

    assert!(app.onboarding.is_none());
    let (config, warning) = crate::harness_config::load_forgra_config(&root);
    assert_eq!(warning, None);
    let evaluation = crate::codex_trust::evaluate_codex_trust(&root, &config).unwrap();
    assert!(!evaluation.has_untrusted_dangerous_config());
    let trust_path = crate::codex_trust::trust_path_for_repo(&root).unwrap();
    let trust: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(trust_path).unwrap()).unwrap();
    for profile_name in [
        "git",
        "git_conflict_resolution",
        "triage",
        "plan",
        "implement",
        "review",
    ] {
        assert!(
            trust["profiles"][profile_name].is_string(),
            "missing profile trust for {profile_name}: {trust}"
        );
    }
}

#[tokio::test]
async fn onboarding_non_auto_or_non_codex_apply_does_not_create_codex_trust() {
    for (harness, automation) in [
        (HarnessKind::Codex, OnboardingAutomationChoice::Manual),
        (HarnessKind::Codex, OnboardingAutomationChoice::SemiAuto),
        (HarnessKind::Claude, OnboardingAutomationChoice::Auto),
    ] {
        let (_temp, root) = temp_root();
        init_git_repo(&root);
        let mut app = TuiApp::new(root.clone()).unwrap();
        let (app_tx, mut app_rx) = mpsc::unbounded_channel();
        let check = passing_onboarding_check_command(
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
            onboarding.check_commands = vec![check];
        }

        app.apply_onboarding_with_adapters(&app_tx, HarnessAdapterMap::new());
        receive_and_handle_onboarding_verification_finished(&mut app, &mut app_rx).await;

        assert!(app.onboarding.is_none(), "{harness:?} {automation:?}");
        let trust_path = crate::codex_trust::trust_path_for_repo(&root).unwrap();
        assert!(
            !trust_path.exists(),
            "{harness:?} {automation:?} unexpectedly wrote {trust_path}"
        );
    }
}

#[tokio::test]
async fn onboarding_apply_persists_explicit_empty_checks() {
    let (_temp, root) = temp_root();
    let mut app = TuiApp::new(root.clone()).unwrap();
    let (app_tx, mut app_rx) = mpsc::unbounded_channel();
    app.handle_tui_message(TuiMessage::DoctorFinished(onboarding_doctor_report(
        HarnessKind::Codex,
        true,
    )));
    {
        let onboarding = app.onboarding.as_mut().unwrap();
        onboarding.check_commands = Vec::new();
    }

    app.apply_onboarding_with_adapters(&app_tx, HarnessAdapterMap::new());
    assert!(app.onboarding.as_ref().unwrap().verification_pending);
    receive_and_handle_onboarding_verification_finished(&mut app, &mut app_rx).await;

    assert!(app.onboarding.is_none());
    let forgra_config: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(crate::harness_config::config_path(&root)).unwrap(),
    )
    .unwrap();
    assert_eq!(forgra_config["queue"]["checks"], json!([]));

    let tui_config: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(tui_config_path(&root)).unwrap()).unwrap();
    assert_eq!(
        tui_config["workflow_overrides"]["plan_implement_review"]["checks"]["commands"],
        json!([])
    );
}

#[tokio::test]
async fn onboarding_from_git_subdirectory_uses_launch_dir_for_detection_and_verification() {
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
    assert_eq!(
        app.onboarding
            .as_ref()
            .unwrap()
            .detection_result
            .project_type_label,
        "Rust"
    );

    let (app_tx, mut app_rx) = mpsc::unbounded_channel();
    let check = relative_onboarding_check_command(&launch_dir, "launch-cwd-pass", true);
    app.handle_tui_message(TuiMessage::DoctorFinished(onboarding_doctor_report(
        HarnessKind::Codex,
        true,
    )));
    app.onboarding.as_mut().unwrap().check_commands = vec![check.clone()];

    app.apply_onboarding_with_adapters(&app_tx, HarnessAdapterMap::new());
    receive_and_handle_onboarding_verification_finished(&mut app, &mut app_rx).await;

    assert!(app.onboarding.is_none());
    assert!(fs::read_to_string(crate::harness_config::config_path(&root)).is_ok());
    assert!(fs::read_to_string(tui_config_path(&root)).is_ok());
    assert!(fs::read_to_string(crate::harness_config::config_path(&launch_dir)).is_err());
    assert!(fs::read_to_string(tui_config_path(&launch_dir)).is_err());
    let forgra_config: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(crate::harness_config::config_path(&root)).unwrap(),
    )
    .unwrap();
    assert_eq!(forgra_config["queue"]["checks"], json!([check]));
}

#[tokio::test]
async fn onboarding_ai_detection_and_repair_requests_use_launch_directory() {
    let (_temp, root) = temp_root();
    init_git_repo(&root);
    let launch_dir = root.join("nested");
    fs::create_dir_all(&launch_dir).unwrap();
    fs::write(root.join("README.md"), "root\n").unwrap();
    commit_all(&root, "initial");
    let failing = relative_onboarding_check_command(&launch_dir, "launch-cwd-fail", false);
    let repaired = relative_onboarding_check_command(&launch_dir, "launch-cwd-repaired", true);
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
            "onboarding_check_command_repair".to_owned(),
            vec![FakeAction::json(json!({
                "commands": [repaired.clone()],
                "rationale": "use the command available from the launch directory"
            }))],
        ),
    ]));
    let mut detection_adapters = HarnessAdapterMap::new();
    detection_adapters.insert(HarnessKind::Codex, fake.clone());
    let mut repair_adapters = HarnessAdapterMap::new();
    repair_adapters.insert(HarnessKind::Codex, fake.clone());

    let mut app = TuiApp::new(launch_dir.clone()).unwrap();
    let (app_tx, mut app_rx) = mpsc::unbounded_channel();
    app.handle_tui_message(TuiMessage::DoctorFinished(onboarding_doctor_report(
        HarnessKind::Codex,
        true,
    )));
    app.onboarding.as_mut().unwrap().step = OnboardingStep::Checks;

    app.start_onboarding_detection_if_needed_with_adapters(&app_tx, detection_adapters);
    let message = receive_tui_message(&mut app_rx).await;
    app.handle_tui_message(message);

    let requests = fake.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].step_id, "onboarding_project_detection");
    assert_same_path(&requests[0].cwd, &launch_dir);
    assert_eq!(
        app.onboarding.as_ref().unwrap().check_commands,
        vec![failing.clone()]
    );

    app.apply_onboarding_with_adapters(&app_tx, repair_adapters);
    receive_and_handle_onboarding_verification_finished(&mut app, &mut app_rx).await;

    assert!(app.onboarding.is_none());
    let requests = fake.requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[1].step_id, "onboarding_check_command_repair");
    assert_same_path(&requests[1].cwd, &launch_dir);
    let forgra_config: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(crate::harness_config::config_path(&root)).unwrap(),
    )
    .unwrap();
    assert_eq!(forgra_config["queue"]["checks"], json!([repaired]));
}

#[tokio::test]
async fn onboarding_derives_remote_push_but_keeps_auto_triage_disabled() {
    for (automation, expected) in [
        (OnboardingAutomationChoice::Manual, false),
        (OnboardingAutomationChoice::SemiAuto, false),
        (OnboardingAutomationChoice::Auto, true),
    ] {
        let (_temp, root) = temp_root();
        init_git_repo(&root);
        write_tui_config(&root, r#"{"tasks":{"auto_open_output":false,"other":7}}"#);
        let mut app = TuiApp::new(root.clone()).unwrap();
        let (app_tx, mut app_rx) = mpsc::unbounded_channel();
        let check = passing_onboarding_check_command(&root, automation.id());
        app.handle_tui_message(TuiMessage::DoctorFinished(onboarding_doctor_report(
            HarnessKind::Codex,
            true,
        )));
        {
            let onboarding = app.onboarding.as_mut().unwrap();
            onboarding.automation = automation;
            onboarding.check_commands = vec![check];
        }

        app.apply_onboarding_with_adapters(&app_tx, HarnessAdapterMap::new());
        receive_and_handle_onboarding_verification_finished(&mut app, &mut app_rx).await;

        let tui_config: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(tui_config_path(&root)).unwrap()).unwrap();
        assert_eq!(
            tui_config["git"]["remote_push_after_task_delivery"],
            expected,
            "automation mode {}",
            automation.id()
        );
        assert_eq!(
            tui_config["tasks"]["auto_triage"],
            false,
            "automation mode {}",
            automation.id()
        );
        assert_eq!(tui_config["tasks"]["auto_open_output"], false);
        assert_eq!(tui_config["tasks"]["other"], 7);
        assert_eq!(app.remote_push_after_task_delivery, expected);
        assert!(!app.auto_triage);
    }
}

#[tokio::test]
async fn onboarding_failed_initial_checks_can_persist_harness_repaired_commands() {
    let (_temp, root) = temp_root();
    let mut app = TuiApp::new(root.clone()).unwrap();
    let (app_tx, mut app_rx) = mpsc::unbounded_channel();
    let initial = failing_onboarding_check_command(&root, "onboarding-initial-fail");
    let repaired = passing_onboarding_check_command(&root, "onboarding-repaired-pass");
    app.handle_tui_message(TuiMessage::DoctorFinished(onboarding_doctor_report(
        HarnessKind::Codex,
        true,
    )));
    app.onboarding.as_mut().unwrap().check_commands = vec![initial];

    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "onboarding_check_command_repair".to_owned(),
        vec![FakeAction::json(json!({
            "commands": [repaired.clone()],
            "rationale": "use the available local smoke check"
        }))],
    )]));
    let mut adapters = HarnessAdapterMap::new();
    adapters.insert(HarnessKind::Codex, fake.clone());

    app.apply_onboarding_with_adapters(&app_tx, adapters);
    receive_and_handle_onboarding_verification_finished(&mut app, &mut app_rx).await;

    assert!(app.onboarding.is_none());
    let forgra_config: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(crate::harness_config::config_path(&root)).unwrap(),
    )
    .unwrap();
    assert_eq!(forgra_config["queue"]["checks"], json!([repaired]));
    let requests = fake.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].harness_role, Some(HarnessRole::Triage));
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
    let initial = failing_onboarding_check_command(&root, "onboarding-initial-fail");
    let repaired = failing_onboarding_check_command(&root, "onboarding-repaired-fail");
    app.handle_tui_message(TuiMessage::DoctorFinished(onboarding_doctor_report(
        HarnessKind::Codex,
        true,
    )));
    app.onboarding.as_mut().unwrap().check_commands = vec![initial];

    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "onboarding_check_command_repair".to_owned(),
        vec![FakeAction::json(
            json!({ "commands": [repaired.clone()] }),
        )],
    )]));
    let mut adapters = HarnessAdapterMap::new();
    adapters.insert(HarnessKind::Codex, fake);

    app.apply_onboarding_with_adapters(&app_tx, adapters);
    receive_and_handle_onboarding_verification_finished(&mut app, &mut app_rx).await;

    let onboarding = app.onboarding.as_ref().unwrap();
    assert_eq!(onboarding.step, OnboardingStep::Checks);
    assert!(!onboarding.verification_pending);
    assert_eq!(onboarding.check_commands, vec![repaired]);
    assert!(
        onboarding
            .verification_error
            .as_deref()
            .is_some_and(|message| message.contains("Revised checks still failed"))
    );

    app.icon_mode = IconMode::Ascii;
    let buffer = render_to_buffer(&mut app, 140, 30);
    let text = buffer_to_text(&buffer);
    let repaired_row = row_containing(&buffer, "onboarding-repaired-fail")
        .map(|row| buffer_row_text(&buffer, row, 0, buffer.area.width))
        .expect("repaired command row");
    assert!(text.contains("Step 2 of 2"), "{text}");
    assert!(text.contains("Project Checks"), "{text}");
    assert!(repaired_row.contains("!"), "{repaired_row}");
    assert!(text.contains("Revised checks still failed"), "{text}");

    assert!(fs::read_to_string(crate::harness_config::config_path(&root)).is_err());
    assert!(fs::read_to_string(tui_config_path(&root)).is_err());
}

#[tokio::test]
async fn onboarding_invalid_harness_repair_output_keeps_dialog_open() {
    let (_temp, root) = temp_root();
    let mut app = TuiApp::new(root.clone()).unwrap();
    let (app_tx, mut app_rx) = mpsc::unbounded_channel();
    let initial = failing_onboarding_check_command(&root, "onboarding-initial-fail");
    app.handle_tui_message(TuiMessage::DoctorFinished(onboarding_doctor_report(
        HarnessKind::Codex,
        true,
    )));
    app.onboarding.as_mut().unwrap().check_commands = vec![initial.clone()];

    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "onboarding_check_command_repair".to_owned(),
        vec![FakeAction::json(json!({ "commands": [[]] }))],
    )]));
    let mut adapters = HarnessAdapterMap::new();
    adapters.insert(HarnessKind::Codex, fake);

    app.apply_onboarding_with_adapters(&app_tx, adapters);
    receive_and_handle_onboarding_verification_finished(&mut app, &mut app_rx).await;

    let onboarding = app.onboarding.as_ref().unwrap();
    assert_eq!(onboarding.check_commands, vec![initial]);
    assert!(
        onboarding
            .verification_error
            .as_deref()
            .is_some_and(|message| message.contains("Check command repair failed"))
    );
    assert!(fs::read_to_string(crate::harness_config::config_path(&root)).is_err());
}

#[tokio::test]
async fn onboarding_harness_repair_failure_keeps_dialog_open() {
    let (_temp, root) = temp_root();
    let mut app = TuiApp::new(root.clone()).unwrap();
    let (app_tx, mut app_rx) = mpsc::unbounded_channel();
    let initial = failing_onboarding_check_command(&root, "onboarding-initial-fail");
    app.handle_tui_message(TuiMessage::DoctorFinished(onboarding_doctor_report(
        HarnessKind::Codex,
        true,
    )));
    app.onboarding.as_mut().unwrap().check_commands = vec![initial.clone()];

    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "onboarding_check_command_repair".to_owned(),
        vec![FakeAction::fail("repair unavailable".to_owned())],
    )]));
    let mut adapters = HarnessAdapterMap::new();
    adapters.insert(HarnessKind::Codex, fake);

    app.apply_onboarding_with_adapters(&app_tx, adapters);
    receive_and_handle_onboarding_verification_finished(&mut app, &mut app_rx).await;

    let onboarding = app.onboarding.as_ref().unwrap();
    assert_eq!(onboarding.step, OnboardingStep::Checks);
    assert_eq!(onboarding.check_commands, vec![initial]);
    assert!(
        onboarding
            .verification_error
            .as_deref()
            .is_some_and(|message| message.contains("Check command repair failed"))
    );
    assert!(fs::read_to_string(crate::harness_config::config_path(&root)).is_err());
    assert!(fs::read_to_string(tui_config_path(&root)).is_err());
}

#[tokio::test]
async fn onboarding_stop_during_failed_check_repair_ignores_late_completion() {
    let (_temp, root) = temp_root();
    let mut app = TuiApp::new(root.clone()).unwrap();
    let (app_tx, mut app_rx) = mpsc::unbounded_channel();
    let initial = failing_onboarding_check_command(&root, "onboarding-initial-stop-repair");
    app.handle_tui_message(TuiMessage::DoctorFinished(onboarding_doctor_report(
        HarnessKind::Codex,
        true,
    )));
    app.onboarding.as_mut().unwrap().check_commands = vec![initial.clone()];

    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "onboarding_check_command_repair".to_owned(),
        vec![FakeAction::wait_until_cancelled()],
    )]));
    let mut adapters = HarnessAdapterMap::new();
    adapters.insert(HarnessKind::Codex, fake.clone());

    app.apply_onboarding_with_adapters(&app_tx, adapters);
    wait_for_fake_calls(&fake, 1).await;
    let original_request_id = app.onboarding.as_ref().unwrap().verification_request_id;

    app.handle_onboarding_key(
        KeyEvent::new(KeyCode::Char('S'), KeyModifiers::NONE),
        &app_tx,
    )
    .unwrap();

    {
        let onboarding = app.onboarding.as_ref().unwrap();
        assert!(!onboarding.verification_pending);
        assert!(onboarding.verification_cancellation_token.is_none());
        assert_ne!(onboarding.verification_request_id, original_request_id);
        assert_eq!(
            onboarding.verification_error.as_deref(),
            Some("verification stopped")
        );
        assert!(onboarding.verification_command_statuses.is_empty());
        assert_eq!(onboarding.check_commands, vec![initial.clone()]);
    }

    receive_and_handle_onboarding_verification_finished(&mut app, &mut app_rx).await;

    let onboarding = app.onboarding.as_ref().unwrap();
    assert!(!onboarding.verification_pending);
    assert_eq!(
        onboarding.verification_error.as_deref(),
        Some("verification stopped")
    );
    assert!(onboarding.verification_command_statuses.is_empty());
    assert_eq!(onboarding.check_commands, vec![initial]);
    assert_eq!(fake.calls(), ["onboarding_check_command_repair"]);
    assert!(fs::read_to_string(crate::harness_config::config_path(&root)).is_err());
    assert!(fs::read_to_string(tui_config_path(&root)).is_err());
}

#[test]
fn onboarding_stale_verification_messages_are_ignored() {
    let (_temp, root) = temp_root();
    let mut app = TuiApp::new(root.clone()).unwrap();
    app.handle_tui_message(TuiMessage::DoctorFinished(onboarding_doctor_report(
        HarnessKind::Codex,
        true,
    )));
    {
        let onboarding = app.onboarding.as_mut().unwrap();
        onboarding.verification_pending = true;
        onboarding.verification_request_id = 7;
        onboarding.verification_phase = Some(OnboardingVerificationPhase::InitialChecks);
        onboarding.check_commands = vec![vec!["old".to_owned()]];
    }

    app.handle_tui_message(TuiMessage::Onboarding(TuiOnboardingMessage::VerificationFinished {
        request_id: 6,
        outcome: OnboardingVerificationOutcome {
            phase: OnboardingVerificationPhase::InitialChecks,
            commands: vec![vec!["new".to_owned()]],
            result: Some(RunChecksResult {
                passed: true,
                summary: "passed".to_owned(),
                commands: Vec::new(),
            }),
            initial_result: None,
            error: None,
        },
    }));

    let onboarding = app.onboarding.as_ref().unwrap();
    assert!(onboarding.verification_pending);
    assert_eq!(onboarding.check_commands, vec![vec!["old".to_owned()]]);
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
fn onboarding_check_command_editing_updates_command_list() {
    let (_temp, root) = temp_root();
    let mut app = TuiApp::new(root).unwrap();
    let (app_tx, _) = mpsc::unbounded_channel();
    {
        let onboarding = app.onboarding.as_mut().unwrap();
        onboarding.step = OnboardingStep::Checks;
        onboarding.check_commands = vec![vec!["git".to_owned(), "status".to_owned()]];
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
        app.onboarding.as_ref().unwrap().check_commands,
        vec![vec!["cargo".to_owned(), "test".to_owned()]]
    );
}

#[test]
fn onboarding_edit_mode_esc_cancels_without_dismissing() {
    let (_temp, root) = temp_root();
    let mut app = TuiApp::new(root.clone()).unwrap();
    let (app_tx, _) = mpsc::unbounded_channel();
    {
        let onboarding = app.onboarding.as_mut().unwrap();
        onboarding.step = OnboardingStep::Checks;
        onboarding.check_commands = vec![vec!["git".to_owned(), "status".to_owned()]];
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
    assert_eq!(onboarding.step, OnboardingStep::Checks);
    assert!(onboarding.editing_command.is_none());
    assert_eq!(
        onboarding.check_commands,
        vec![vec!["git".to_owned(), "status".to_owned()]]
    );
    assert!(fs::read_to_string(tui_config_path(&root)).is_err());
}

#[test]
fn onboarding_short_detection_and_checks_content_uses_shorter_popup() {
    let (_temp, root) = temp_root();
    let mut app = TuiApp::new(root).unwrap();
    {
        let onboarding = app.onboarding.as_mut().unwrap();
        onboarding.step = OnboardingStep::Checks;
        onboarding.detection_pending = false;
        onboarding.detection_result = ProjectDetectionResult {
            project_type_label: "Rust".to_owned(),
            commands: vec![vec!["cargo".to_owned(), "test".to_owned()]],
            source: "local".to_owned(),
            rationale: String::new(),
            environment_setup: None,
        };
        onboarding.check_commands = onboarding.detection_result.commands.clone();
    }

    render_to_buffer(&mut app, 100, 30);
    assert!(onboarding_popup_height(&app) < 18);
}

#[test]
fn onboarding_long_content_expands_to_terminal_margin_without_old_cap() {
    let (_temp, root) = temp_root();
    let mut app = TuiApp::new(root).unwrap();
    {
        let onboarding = app.onboarding.as_mut().unwrap();
        onboarding.step = OnboardingStep::Checks;
        onboarding.check_commands =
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
        onboarding.step = OnboardingStep::Checks;
        onboarding.detection_result = ProjectDetectionResult {
            project_type_label: "Rust".to_owned(),
            commands: Vec::new(),
            source: "harness".to_owned(),
            rationale: "r".repeat(180),
            environment_setup: None,
        };
        onboarding.check_commands = vec![vec!["cargo".to_owned(), "test".to_owned()]];
    }

    let buffer = render_to_buffer(&mut app, 200, 30);
    let hit = onboarding_body_hit(&app);
    let prefix = "Reason   ";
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

    assert_eq!(onboarding_popup_width(&app), 103);
    assert!(first.starts_with(prefix), "{first}");
    assert_eq!(first[prefix.len()..].width(), 88);
    assert!(continuation.starts_with(&indent), "{continuation}");
    assert!(!continuation.contains("Reason"), "{continuation}");
    assert_eq!(continuation[indent.len()..].width(), 88);
    assert!(buffer_to_text(&buffer).contains("cargo test"));
}

#[test]
fn onboarding_overflowing_checks_show_range_and_keep_chrome_visible() {
    let (_temp, root) = temp_root();
    let mut app = TuiApp::new(root).unwrap();
    {
        let onboarding = app.onboarding.as_mut().unwrap();
        onboarding.step = OnboardingStep::Checks;
        onboarding.check_commands = numbered_check_commands(14);
    }

    let buffer = render_to_buffer(&mut app, 100, 16);
    let text = buffer_to_text(&buffer);
    let hit = onboarding_body_hit(&app);

    assert_eq!(hit.viewport_height, 4);
    assert_eq!(hit.max_scroll, 16);
    assert!(text.contains("Step 2 of 2"), "{text}");
    assert!(text.contains("Project Checks"), "{text}");
    assert!(text.contains("Project  Unknown"), "{text}");
    assert!(text.contains("[Backspace Back]"), "{text}");
    assert!(!text.contains("[Esc Dismiss]"), "{text}");
    assert!(!text.contains("[S Skip]"), "{text}");
    assert!(text.contains("1-4/20"), "{text}");

    let header_row = row_containing(&buffer, "Step 2 of 2").expect("header row");
    let first_body_row = row_containing(&buffer, "Project  Unknown").expect("first body row");
    let footer_row = row_containing(&buffer, "[Backspace Back]").expect("footer row");
    assert_eq!(first_body_row, header_row.saturating_add(2));
    assert_eq!(first_body_row, hit.body_area.y);
    assert_eq!(
        footer_row,
        hit.body_area
            .y
            .saturating_add(hit.body_area.height)
            .saturating_add(1)
    );
    assert!(
        buffer_row_text(
            &buffer,
            header_row.saturating_add(1),
            hit.body_area.x,
            hit.body_area.width
        )
        .trim()
        .is_empty()
    );
    assert!(
        buffer_row_text(
            &buffer,
            hit.body_area.y.saturating_add(hit.body_area.height),
            hit.body_area.x,
            hit.body_area.width
        )
        .trim()
        .is_empty()
    );
}

#[test]
fn onboarding_tiny_height_preserves_body_row_before_separator_rows() {
    let header = ratatui::text::Line::from("Header");
    let body = [
        ratatui::text::Line::from("Body 1"),
        ratatui::text::Line::from("Body 2"),
    ];
    let footer = ratatui::text::Line::from("Footer");

    let layout = onboarding_dialog_layout(
        Rect {
            x: 0,
            y: 0,
            width: 40,
            height: 11,
        },
        &header,
        &body,
        &footer,
    );

    assert_eq!(layout.header_area.height, 1);
    assert_eq!(layout.footer_area.height, 1);
    assert_eq!(layout.body_viewport_height, 1);
    assert_eq!(layout.max_scroll, 1);
    assert_eq!(
        layout.body_area.y,
        layout
            .header_area
            .y
            .saturating_add(layout.header_area.height)
    );
    assert_eq!(
        layout.footer_area.y,
        layout.body_area.y.saturating_add(layout.body_area.height)
    );
}

#[test]
fn onboarding_page_home_end_keys_update_body_scroll() {
    let (_temp, root) = temp_root();
    let mut app = TuiApp::new(root).unwrap();
    let (app_tx, _) = mpsc::unbounded_channel();
    {
        let onboarding = app.onboarding.as_mut().unwrap();
        onboarding.step = OnboardingStep::Checks;
        onboarding.check_commands = numbered_check_commands(20);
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
fn onboarding_mouse_wheel_scrolls_body_only() {
    let (_temp, root) = temp_root();
    let mut app = TuiApp::new(root).unwrap();
    {
        let onboarding = app.onboarding.as_mut().unwrap();
        onboarding.step = OnboardingStep::Checks;
        onboarding.check_commands = numbered_check_commands(20);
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
fn onboarding_checks_arrows_preserve_selection_and_auto_scroll() {
    let (_temp, root) = temp_root();
    let mut app = TuiApp::new(root).unwrap();
    let (app_tx, _) = mpsc::unbounded_channel();
    {
        let onboarding = app.onboarding.as_mut().unwrap();
        onboarding.step = OnboardingStep::Checks;
        onboarding.detection_started = true;
        onboarding.detection_result = ProjectDetectionResult {
            project_type_label: "Unknown".to_owned(),
            commands: Vec::new(),
            source: "local".to_owned(),
            rationale: String::new(),
            environment_setup: None,
        };
        onboarding.check_commands = numbered_check_commands(12);
    }
    render_to_buffer(&mut app, 80, 12);
    let viewport_height = usize::from(onboarding_body_hit(&app).viewport_height);
    let command_row_offset = 5usize;

    for _ in 0..6 {
        app.handle_onboarding_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE), &app_tx)
            .unwrap();
    }
    {
        let onboarding = app.onboarding.as_ref().unwrap();
        assert_eq!(onboarding.selected_command, 6);
        assert!(onboarding.body_scroll > 0);
        let selected_body_row = command_row_offset + onboarding.selected_command;
        assert!(selected_body_row >= onboarding.body_scroll);
        assert!(selected_body_row < onboarding.body_scroll + viewport_height);
    }

    for _ in 0..5 {
        app.handle_onboarding_key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE), &app_tx)
            .unwrap();
    }
    {
        let onboarding = app.onboarding.as_ref().unwrap();
        assert_eq!(onboarding.selected_command, 1);
        let selected_body_row = command_row_offset + onboarding.selected_command;
        assert!(selected_body_row >= onboarding.body_scroll);
        assert!(selected_body_row < onboarding.body_scroll + viewport_height);
    }
}

#[test]
fn onboarding_verification_progress_auto_scrolls_to_running_command() {
    let (_temp, root) = temp_root();
    let mut app = TuiApp::new(root).unwrap();
    let request_id = 23;
    {
        let onboarding = app.onboarding.as_mut().unwrap();
        onboarding.step = OnboardingStep::Checks;
        onboarding.detection_started = true;
        onboarding.detection_result = ProjectDetectionResult {
            project_type_label: "Unknown".to_owned(),
            commands: Vec::new(),
            source: "local".to_owned(),
            rationale: String::new(),
            environment_setup: None,
        };
        onboarding.verification_pending = true;
        onboarding.verification_request_id = request_id;
        onboarding.verification_phase = Some(OnboardingVerificationPhase::InitialChecks);
        onboarding.check_commands = numbered_check_commands(18);
    }
    render_to_buffer(&mut app, 80, 12);
    let viewport_height = usize::from(onboarding_body_hit(&app).viewport_height);

    app.handle_tui_message(TuiMessage::Onboarding(TuiOnboardingMessage::VerificationProgress {
        request_id,
        progress: OnboardingVerificationProgress::CommandStarted {
            phase: OnboardingVerificationPhase::InitialChecks,
            index: 14,
            command: vec!["check".to_owned(), "15".to_owned()],
        },
    }));

    let onboarding = app.onboarding.as_ref().unwrap();
    let running_body_row = 5usize + 14;
    assert!(onboarding.body_scroll > 0);
    assert!(running_body_row >= onboarding.body_scroll);
    assert!(running_body_row < onboarding.body_scroll + viewport_height);
}

#[test]
fn onboarding_verification_failure_selects_and_reveals_first_failed_command() {
    let (_temp, root) = temp_root();
    let mut app = TuiApp::new(root).unwrap();
    let request_id = 29;
    let commands = numbered_check_commands(14);
    {
        let onboarding = app.onboarding.as_mut().unwrap();
        onboarding.step = OnboardingStep::Checks;
        onboarding.detection_started = true;
        onboarding.detection_result = ProjectDetectionResult {
            project_type_label: "Unknown".to_owned(),
            commands: Vec::new(),
            source: "local".to_owned(),
            rationale: String::new(),
            environment_setup: None,
        };
        onboarding.verification_pending = true;
        onboarding.verification_request_id = request_id;
        onboarding.verification_phase = Some(OnboardingVerificationPhase::InitialChecks);
        onboarding.check_commands = commands.clone();
    }
    render_to_buffer(&mut app, 80, 12);
    let viewport_height = usize::from(onboarding_body_hit(&app).viewport_height);
    let result_commands = commands
        .iter()
        .enumerate()
        .map(|(index, command)| check_command_progress_result(command.clone(), index != 11))
        .collect::<Vec<_>>();

    app.handle_tui_message(TuiMessage::Onboarding(TuiOnboardingMessage::VerificationFinished {
        request_id,
        outcome: OnboardingVerificationOutcome {
            phase: OnboardingVerificationPhase::InitialChecks,
            commands,
            result: Some(RunChecksResult {
                passed: false,
                summary: "1 check failed".to_owned(),
                commands: result_commands,
            }),
            initial_result: None,
            error: Some("check 12 failed".to_owned()),
        },
    }));

    let onboarding = app.onboarding.as_ref().unwrap();
    let selected_body_row = 5usize + 11;
    assert!(!onboarding.verification_pending);
    assert_eq!(onboarding.selected_command, 11);
    assert!(selected_body_row >= onboarding.body_scroll);
    assert!(selected_body_row < onboarding.body_scroll + viewport_height);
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
        onboarding.step = OnboardingStep::Checks;
        onboarding.verification_pending = true;
        onboarding.verification_request_id = request_id;
        onboarding.verification_phase = Some(OnboardingVerificationPhase::HarnessRepair);
        onboarding.check_commands = vec![initial.clone()];
    }

    app.handle_tui_message(TuiMessage::Onboarding(TuiOnboardingMessage::VerificationProgress {
        request_id,
        progress: OnboardingVerificationProgress::RepairStarted {
            result: Some(RunChecksResult {
                passed: false,
                summary: "1 check failed".to_owned(),
                commands: vec![check_command_progress_result(initial.clone(), false)],
            }),
            error: None,
        },
    }));
    app.handle_tui_message(TuiMessage::Onboarding(TuiOnboardingMessage::VerificationProgress {
        request_id,
        progress: OnboardingVerificationProgress::RevisedCommandsReady {
            commands: revised.clone(),
        },
    }));
    app.handle_tui_message(TuiMessage::Onboarding(TuiOnboardingMessage::VerificationProgress {
        request_id,
        progress: OnboardingVerificationProgress::CommandStarted {
            phase: OnboardingVerificationPhase::HarnessRepair,
            index: 1,
            command: revised_test.clone(),
        },
    }));
    app.handle_tui_message(TuiMessage::Onboarding(TuiOnboardingMessage::VerificationProgress {
        request_id,
        progress: OnboardingVerificationProgress::CommandErrored {
            phase: OnboardingVerificationPhase::HarnessRepair,
            index: 1,
            command: revised_test.clone(),
            error: "runner unavailable".to_owned(),
        },
    }));

    app.handle_tui_message(TuiMessage::Onboarding(TuiOnboardingMessage::VerificationFinished {
        request_id,
        outcome: OnboardingVerificationOutcome {
            phase: OnboardingVerificationPhase::HarnessRepair,
            commands: revised.clone(),
            result: None,
            initial_result: Some(RunChecksResult {
                passed: false,
                summary: "1 check failed".to_owned(),
                commands: vec![check_command_progress_result(initial, false)],
            }),
            error: Some("Revised check verification failed: runner unavailable".to_owned()),
        },
    }));

    let onboarding = app.onboarding.as_ref().unwrap();
    assert!(!onboarding.verification_pending);
    assert_eq!(onboarding.check_commands, revised);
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
        text.contains("Revised check verification failed: runner unavailable"),
        "{text}"
    );
}

#[test]
fn harness_picker_filters_enabled_harnesses_but_keeps_current() {
    let (_temp, root) = temp_root();
    fs::create_dir_all(forgra_root(&root)).unwrap();
    fs::write(
        crate::harness_config::config_path(&root),
        serde_json::to_string_pretty(&json!({
            "harnesses": { "enabled": ["claude"] },
            "harness_profiles": {
                "plan": { "harness": "codex" }
            },
            "roles": {
                "plan": "plan"
            }
        }))
        .unwrap(),
    )
    .unwrap();
    let app = test_app(root);

    assert_eq!(
        app.harness_picker_entries(HarnessKind::Codex),
        vec![HarnessKind::Claude, HarnessKind::Codex]
    );
}

#[test]
fn workflow_overrides_config_accepts_blank_commands_and_rejects_empty_arguments() {
    let config = parse_tui_config(
        r#"{
            "workflow_overrides": {
                "plan_implement_review": {
                    "run_checks": {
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
        .get("run_checks")
        .unwrap()
        .commands
        .as_ref()
        .unwrap();
    assert_eq!(commands, &vec![Vec::<String>::new()]);

    let error = parse_tui_config(
        r#"{
            "workflow_overrides": {
                "plan_implement_review": {
                    "run_checks": {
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
fn invalid_panes_config_falls_back_with_warning() {
    let (_temp, root) = temp_root();
    write_tui_config(&root, r#"{"panes":{"max_auto_open":13}}"#);

    let (config, warning) = load_tui_config(&root);

    assert_eq!(config, TuiConfig::default());
    assert!(
        warning
            .unwrap()
            .contains("panes.max_auto_open must be between 1 and 12")
    );
}

#[test]
fn legacy_dialog_accept_config_values_are_ignored_and_removed_key_is_rejected() {
    for value in [
        json!(5001),
        json!("legacy"),
        json!(true),
        serde_json::Value::Null,
        json!([500]),
        json!({"milliseconds": 500}),
    ] {
        let raw = json!({"input_guards": {"dialog_accept_ms": value}}).to_string();
        assert_eq!(parse_tui_config(&raw).unwrap(), TuiConfig::default());
    }

    let removed = parse_tui_config(
        r#"{"input_guards":{"composer_idle_ms":1200,"dialog_accept_ms":"legacy"}}"#,
    )
    .unwrap_err();
    assert!(
        removed
            .to_string()
            .contains("input_guards.composer_idle_ms")
    );
}

#[test]
fn settings_displays_effective_max_auto_open() {
    let (_temp, root) = temp_root();
    write_tui_config(&root, r#"{"panes":{"max_auto_open":4}}"#);
    let mut app = test_app(root);
    app.open_core_tab(MainView::Settings);

    let buffer = render_to_buffer(&mut app, 220, 60);
    let text = buffer_to_text(&buffer);

    assert!(text.contains("Files & Status"));
    assert!(text.contains("Config files"));
    assert!(text.contains(".forgra/tui.json"));
    assert!(text.contains(".forgra/tui-state.json"));
    assert!(text.contains(".forgra/automation/state.json"));
    assert!(text.contains("Runtime files"));
    assert!(text.contains("Preferences"));
    assert!(text.contains("Git"));
    assert!(text.contains("panes 4"));
    assert!(text.contains("active tasks"));
    assert!(text.contains("dashboard age 1h"));
    assert!(!text.contains("Auto-open task output"));
    assert!(!text.contains("Auto dependency checks"));
    assert!(text.contains("Auto-Triage"));
    assert!(!text.contains("Auto-learn"));
    assert!(text.contains("Dashboard task age"));
    assert!(!text.contains("Dialog input delay"));
    assert!(text.contains("1h  default"));
    assert!(!text.contains("task output enabled"));
    assert!(!text.contains("task output disabled"));
    assert!(text.contains("auto-triage disabled"));
    assert!(!text.contains("auto-learn"));
    assert!(text.contains("Remote Push  disabled"));
    assert!(text.contains("Sync  disabled   Manual  sync now"));
    assert!(text.contains("Repo  origin"));
    assert!(text.contains("Auto-start  off"));
    assert!(text.contains("Wf plan_implement_review  Labels none"));
    assert!(text.contains("PR  PR branch  Base  repo default"));
    assert!(!text.contains("GitHub repo"));
    assert!(!text.contains("GitHub default workflow"));
    assert!(text.contains("footer left: workspace, git_branch"));
    assert!(text.contains("right: worktrees, harness_limits"));
    assert_eq!(
        buffer[text_position(&buffer, "loaded").unwrap()].fg,
        app.palette.success
    );
    assert_eq!(
        buffer[text_position(&buffer, "fallback").unwrap()].fg,
        app.palette.muted
    );
    assert_eq!(
        buffer[text_position(&buffer, "runtime").unwrap()].fg,
        app.palette.accent
    );
}

#[test]
fn settings_label_definition_editor_validates_and_persists() {
    let AppFixture { workspace, mut app } = AppFixture::new();
    let root = workspace.root.clone();
    app.open_core_tab(MainView::Settings);
    app.settings.selected_row = settings_roles().len() + SETTINGS_PREFERENCE_ROWS - 1;

    app.handle_settings_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert!(matches!(
        app.settings.popover,
        Some(SettingsPopover::LabelDefinitions { .. })
    ));
    if let Some(SettingsPopover::LabelDefinitions { edit }) = app.settings.popover.as_mut() {
        assert!(edit.text.contains("bug=red"));
        assert!(edit.text.contains("review=light_yellow"));
        edit.text = "review=yellow blocked=#ff5555".to_owned();
        edit.cursor = edit.text.len();
    }
    app.handle_settings_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));

    assert!(app.settings.popover.is_none());
    assert_eq!(app.label_definitions.len(), 2);
    assert_eq!(app.label_definitions[0].name, "review");
    assert_eq!(app.label_definitions[0].color, Color::Yellow);
    assert_eq!(app.label_definitions[1].name, "blocked");
    assert_eq!(app.label_definitions[1].color, Color::Rgb(255, 85, 85));
    let value: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(tui_config_path(&root)).unwrap()).unwrap();
    assert_eq!(value["labels"][0]["name"], "review");
    assert_eq!(value["labels"][0]["color"], "yellow");
    assert_eq!(value["labels"][1]["name"], "blocked");
    assert_eq!(value["labels"][1]["color"], "#ff5555");

    app.open_label_definitions_popover();
    if let Some(SettingsPopover::LabelDefinitions { edit }) = app.settings.popover.as_mut() {
        edit.text = "bad-token".to_owned();
        edit.cursor = edit.text.len();
    }
    app.handle_settings_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert!(matches!(
        app.settings.popover,
        Some(SettingsPopover::LabelDefinitions { .. })
    ));
    assert!(
        app.error_message
            .as_deref()
            .unwrap()
            .contains("label=color")
    );

    app.handle_settings_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
    assert!(app.settings.popover.is_none());
    assert_eq!(app.label_definitions.len(), 2);

    app.open_label_definitions_popover();
    if let Some(SettingsPopover::LabelDefinitions { edit }) = app.settings.popover.as_mut() {
        edit.text.clear();
        edit.cursor = 0;
    }
    app.handle_settings_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert!(app.label_definitions.is_empty());
    let value: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(tui_config_path(&root)).unwrap()).unwrap();
    assert_eq!(value["labels"], json!([]));
}

#[test]
fn settings_mouse_clicks_visible_label_definitions_text() {
    let (_temp, root) = temp_root();
    init_git_repo(&root);
    let mut app = test_app(root);
    app.open_core_tab(MainView::Settings);

    let buffer = render_to_buffer(&mut app, 180, 38);
    let label =
        text_position(&buffer, "Label definitions").expect("rendered label definitions text");

    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        label.0,
        label.1,
    ));

    assert!(matches!(
        app.settings.popover,
        Some(SettingsPopover::LabelDefinitions { .. })
    ));
    assert!(app.onboarding.is_none());
    assert_eq!(app.settings.selected_row, settings_roles().len() + 8);
}

#[test]
fn settings_github_text_rows_edit_and_persist() {
    fn set_github_edit(app: &mut TuiApp, text: &str) {
        let Some(SettingsPopover::GitHubText { edit, .. }) = app.settings.popover.as_mut() else {
            panic!("expected GitHub text popover");
        };
        edit.text = text.to_owned();
        edit.cursor = edit.text.len();
    }

    let AppFixture { workspace, mut app } = AppFixture::new();
    let root = workspace.root.clone();
    app.open_core_tab(MainView::Settings);

    app.settings.selected_row = settings_roles().len() + SETTINGS_GITHUB_REPO_ROW;
    app.handle_settings_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert!(matches!(
        app.settings.popover,
        Some(SettingsPopover::GitHubText {
            field: GitHubSettingsField::Repo,
            ..
        })
    ));
    set_github_edit(&mut app, "owner/repo");
    app.handle_settings_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));

    app.settings.selected_row = settings_roles().len() + SETTINGS_GITHUB_AUTO_START_LABEL_ROW;
    app.handle_settings_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    set_github_edit(&mut app, "ready to start");
    app.handle_settings_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));

    app.settings.selected_row = settings_roles().len() + SETTINGS_GITHUB_DEFAULT_WORKFLOW_ROW;
    app.handle_settings_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    set_github_edit(&mut app, "ask");
    app.handle_settings_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));

    app.settings.selected_row = settings_roles().len() + SETTINGS_GITHUB_CREATE_LABELS_ROW;
    app.handle_settings_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    set_github_edit(&mut app, "triage, help wanted, triage");
    app.handle_settings_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));

    app.settings.selected_row = settings_roles().len() + SETTINGS_GITHUB_PR_BASE_ROW;
    app.handle_settings_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    set_github_edit(&mut app, "release");
    app.handle_settings_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));

    assert!(app.settings.popover.is_none());
    assert_eq!(
        app.github_settings
            .repo
            .as_ref()
            .map(GitHubRepo::slug)
            .as_deref(),
        Some("owner/repo")
    );
    assert_eq!(
        app.github_settings.auto_start_label.as_deref(),
        Some("ready to start")
    );
    assert_eq!(app.github_settings.default_workflow_id, "ask");
    assert_eq!(
        app.github_settings.default_issue_create_labels,
        vec!["triage".to_owned(), "help wanted".to_owned()]
    );
    assert_eq!(
        app.github_settings.pr_base_branch.as_deref(),
        Some("release")
    );

    let value: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(tui_config_path(&root)).unwrap()).unwrap();
    assert!(value.get("github").is_none());
    assert_eq!(
        value["connectors"]["trackers"]["github"]["repo"]["owner"],
        "owner"
    );
    assert_eq!(
        value["connectors"]["trackers"]["github"]["repo"]["name"],
        "repo"
    );
    assert_eq!(
        value["connectors"]["trackers"]["github"]["auto_start_label"],
        "ready to start"
    );
    assert_eq!(
        value["connectors"]["trackers"]["github"]["default_workflow_id"],
        "ask"
    );
    assert_eq!(
        value["connectors"]["trackers"]["github"]["default_issue_create_labels"],
        json!(["triage", "help wanted"])
    );
    assert_eq!(
        value["connectors"]["code_hosts"]["github"]["base_branch"],
        "release"
    );
}

#[test]
fn settings_mouse_opens_github_text_rows() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    app.open_core_tab(MainView::Settings);
    render_to_text(&mut app, 180, 36);
    let remote_hit = main_hit(&app, |kind| {
        matches!(
            kind,
            MainContentHitKind::SettingsGitRemotePushAfterTaskDelivery
        )
    });
    let hit = main_hit(&app, |kind| {
        matches!(kind, MainContentHitKind::SettingsGithubRepo)
    });
    assert_eq!(hit.area.x, remote_hit.area.x);
    assert_eq!(hit.area.width, remote_hit.area.width);
    assert!(hit.area.y > remote_hit.area.y);

    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        hit.area.x,
        hit.area.y,
    ));

    assert_eq!(
        app.settings.selected_row,
        settings_roles().len() + SETTINGS_GITHUB_REPO_ROW
    );
    assert!(matches!(
        app.settings.popover,
        Some(SettingsPopover::GitHubText {
            field: GitHubSettingsField::Repo,
            ..
        })
    ));
}

#[test]
fn github_sync_report_enqueues_auto_started_tasks_for_scheduler() {
    let (_temp, root) = temp_root();
    init_git_repo(&root);
    fs::write(root.join("README.md"), "initial\n").unwrap();
    commit_all(&root, "initial");
    let source = GitHubTaskSource {
        repo: GitHubRepo::parse("owner/repo").unwrap(),
        issue_id: 123,
        issue_number: 45,
        issue_url: "https://github.com/owner/repo/issues/45".to_owned(),
        original_labels: vec!["forgra".to_owned()],
        labels: vec!["forgra".to_owned()],
    };
    let input = WorkflowInput {
        user_prompt: "Fix issue".to_owned(),
        target: root.clone(),
        input: None,
        image_attachments: Vec::new(),
    };
    let outcome = TaskRunner::new(
        crate::workflows::built_in_registry().unwrap(),
        HarnessAdapterMap::new(),
    )
    .prepare_start_with_storage_base(
        "ask",
        input,
        1,
        TaskOptions::default()
            .with_labels(vec!["forgra".to_owned()])
            .with_github_source(source),
        Some(&root),
    )
    .unwrap();
    let mut app = test_app(root);

    let queued = app.enqueue_connector_auto_started_tasks(&[crate::connectors::ConnectorAutoStartedTask {
        task_id: outcome.task_id,
        task_dir: outcome.task_dir.clone(),
        workflow_id: "ask".to_owned(),
        prompt: "Fix issue".to_owned(),
        connector_id: "github".to_owned(),
    }]);

    assert_eq!(queued, 1);
    let active = app.active_tasks.values().next().unwrap();
    assert_eq!(active.task_id, Some(outcome.task_id));
    assert_eq!(active.phase, super::scheduler::ActiveTaskPhase::Queued);
    let manifest: serde_json::Value = read_json(super::scheduler::tui_launch_manifest_path(
        &outcome.task_dir,
    ))
    .unwrap();
    assert_eq!(manifest["operation"], "start");
    assert_eq!(manifest["workflow_id"], "ask");
    assert_eq!(manifest["options"]["labels"], json!(["forgra"]));
    assert_eq!(
        manifest["options"]["github_source"]["issue_number"],
        json!(45)
    );
}

#[test]
fn settings_render_has_no_task_output_auto_open_hit_target() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.open_core_tab(MainView::Settings);
    render_to_text(&mut app, 140, 36);
    let actions = app
        .layout
        .main_content_hits
        .iter()
        .filter_map(|hit| match hit.kind {
            MainContentHitKind::SettingsAction(action) => Some(action),
            _ => None,
        })
        .collect::<Vec<_>>();

    assert_eq!(actions.first(), Some(&SettingsAction::AutoTriage));
    assert_eq!(
        settings_action_descriptors()[0].slot,
        SettingsActionSlot::Full
    );
    assert!(
        actions
            .iter()
            .all(|action| settings_action_index(*action).is_some())
    );
}

#[test]
fn settings_keyboard_toggles_auto_triage() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    app.open_core_tab(MainView::Settings);
    app.settings.selection = SettingsSelection::Action(SettingsAction::AutoTriage);

    app.handle_settings_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    let value: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(tui_config_path(&root)).unwrap()).unwrap();

    assert!(app.auto_triage);
    assert_eq!(value["tasks"]["auto_triage"], true);
    assert!(value["tasks"].get("backlog_auto_triage").is_none());
}

#[test]
fn settings_mouse_toggles_auto_triage() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    app.open_core_tab(MainView::Settings);
    render_to_text(&mut app, 150, 38);
    let hit = main_hit(&app, |kind| {
        matches!(
            kind,
            MainContentHitKind::SettingsAction(SettingsAction::AutoTriage)
        )
    });
    let full_width_hit = main_hit(&app, |kind| {
        matches!(
            kind,
            MainContentHitKind::SettingsAction(SettingsAction::MaxActiveTasks)
        )
    });
    assert_eq!(hit.area.x, full_width_hit.area.x);
    assert_eq!(hit.area.width, full_width_hit.area.width);

    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        hit.area.x,
        hit.area.y,
    ));
    let value: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(tui_config_path(&root)).unwrap()).unwrap();

    assert_eq!(
        app.settings.selection,
        SettingsSelection::Action(SettingsAction::AutoTriage)
    );
    assert!(app.auto_triage);
    assert_eq!(value["tasks"]["auto_triage"], true);
}

#[test]
fn settings_enabling_auto_triage_does_not_start_a_backlog_worker() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());

    app.toggle_auto_triage();

    assert!(app.auto_triage);
    assert!(!app.backlog_triage_worker_active);
    let value: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(tui_config_path(&root)).unwrap()).unwrap();
    assert_eq!(value["tasks"]["auto_triage"], true);
}

#[tokio::test(flavor = "current_thread")]
async fn manual_backlog_triage_retry_starts_while_auto_triage_disabled() {
    let (_temp, root) = temp_root();
    let item = add_backlog_item(
        &root,
        "Retry explicitly".to_owned(),
        "ask".to_owned(),
        Vec::new(),
        &[],
    )
    .unwrap();
    let failed_triage = BacklogTriageState {
        status: BacklogTriageStatus::Failed,
        summary: None,
        reasons: BacklogTriageReasons::default(),
        applied_labels: Vec::new(),
        workflow_proposal: None,
        dependency_proposals: Vec::new(),
        duplicate_proposals: Vec::new(),
        failure: Some("previous failure".to_owned()),
        requested_at: OffsetDateTime::now_utc(),
        completed_at: None,
        failed_at: Some(OffsetDateTime::now_utc()),
        review_decisions: Vec::new(),
    };
    let store = ArtifactStore::find_from(&root, item.id).unwrap();
    let mut metadata = store.read_metadata().unwrap();
    metadata.triage = Some(serde_json::to_value(&failed_triage).unwrap());
    store.replace_metadata(&metadata).unwrap();
    let mut app = test_app(root.clone());
    let (app_tx, mut app_rx) = mpsc::unbounded_channel();
    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "backlog_triage".to_owned(),
        vec![FakeAction::json(json!({
            "items": [{
                "backlog_id": item.id,
                "priority": "p2",
                "summary": "Manual retry succeeded.",
                "reasons": {
                    "priority": "Default priority is enough.",
                    "labels": "No configured label applies.",
                    "workflow": "Current workflow is acceptable.",
                    "dependencies": "No dependencies found.",
                    "duplicates": "No duplicates found."
                },
                "labels": []
            }]
        }))],
    )]));
    let mut adapters = HarnessAdapterMap::new();
    adapters.insert(HarnessKind::Codex, fake.clone());

    app.retry_backlog_triage_by_id_with_adapters(item.id, &app_tx, adapters);

    assert!(!app.auto_triage);
    assert!(app.backlog_triage_worker_active);
    let message = receive_tui_message(&mut app_rx).await;
    app.handle_tui_message(message);

    assert_eq!(fake.calls(), ["backlog_triage"]);
    assert_eq!(
        load_backlog_items(&root).unwrap()[0]
            .triage
            .as_ref()
            .unwrap()
            .status,
        BacklogTriageStatus::Succeeded
    );
}

#[test]
fn settings_keyboard_toggles_remote_push_after_task_delivery() {
    let AppFixture { workspace, mut app } = AppFixture::new();
    let root = workspace.root.clone();
    app.open_core_tab(MainView::Settings);
    app.settings.selected_row = settings_roles().len() + SETTINGS_PREFERENCE_ROWS - 1;

    app.handle_settings_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
    assert_eq!(
        app.settings.selected_row,
        settings_roles().len() + SETTINGS_GIT_REMOTE_PUSH_ROW
    );

    app.handle_settings_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    let text = render_to_text(&mut app, 140, 36);
    let value: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(tui_config_path(&root)).unwrap()).unwrap();

    assert!(app.remote_push_after_task_delivery);
    assert_eq!(value["git"]["remote_push_after_task_delivery"], true);
    assert!(text.contains("Git"));
    assert!(text.contains("Remote Push  enabled"));

    app.handle_settings_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
    assert_eq!(
        app.settings.selected_row,
        settings_roles().len() + SETTINGS_GITHUB_ENABLED_ROW
    );
}

#[test]
fn settings_mouse_toggles_remote_push_after_task_delivery() {
    let AppFixture { workspace, mut app } = AppFixture::new();
    let root = workspace.root.clone();
    app.open_core_tab(MainView::Settings);
    render_to_text(&mut app, 140, 36);
    let hit = main_hit(&app, |kind| {
        matches!(
            kind,
            MainContentHitKind::SettingsGitRemotePushAfterTaskDelivery
        )
    });

    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        hit.area.x,
        hit.area.y,
    ));
    let value: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(tui_config_path(&root)).unwrap()).unwrap();

    assert_eq!(
        app.settings.selected_row,
        settings_roles().len() + SETTINGS_GIT_REMOTE_PUSH_ROW
    );
    assert!(app.remote_push_after_task_delivery);
    assert_eq!(value["git"]["remote_push_after_task_delivery"], true);
}

#[test]
fn settings_keyboard_adjusts_dashboard_task_age() {
    let AppFixture { workspace, mut app } = AppFixture::new();
    let root = workspace.root.clone();
    app.open_core_tab(MainView::Settings);
    app.settings.selected_row = settings_roles().len() + 4;

    app.handle_settings_key(KeyEvent::new(KeyCode::Left, KeyModifiers::NONE));
    assert_eq!(app.dashboard_max_age_hours, 0);
    assert_eq!(app.dashboard_max_age_hours_config, Some(0));

    app.dashboard_max_age_hours = 0;
    app.dashboard_max_age_hours_config = Some(0);
    app.handle_settings_key(KeyEvent::new(KeyCode::Left, KeyModifiers::NONE));
    assert_eq!(app.dashboard_max_age_hours, 0);

    app.dashboard_max_age_hours = MAX_DASHBOARD_MAX_AGE_HOURS;
    app.dashboard_max_age_hours_config = Some(MAX_DASHBOARD_MAX_AGE_HOURS);
    app.handle_settings_key(KeyEvent::new(KeyCode::Right, KeyModifiers::NONE));
    assert_eq!(app.dashboard_max_age_hours, MAX_DASHBOARD_MAX_AGE_HOURS);

    app.handle_settings_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    let value: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(tui_config_path(&root)).unwrap()).unwrap();

    assert_eq!(app.dashboard_max_age_hours, DEFAULT_DASHBOARD_MAX_AGE_HOURS);
    assert_eq!(app.dashboard_max_age_hours_config, None);
    assert!(value["tasks"].get("dashboard_max_age_hours").is_none());
}

#[test]
fn settings_mouse_selects_dashboard_task_age_preference() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    app.open_core_tab(MainView::Settings);
    render_to_text(&mut app, 140, 34);
    let hit = main_hit(&app, |kind| {
        matches!(kind, MainContentHitKind::SettingsPreferenceDashboardTaskAge)
    });

    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        hit.area.x,
        hit.area.y,
    ));

    assert_eq!(app.settings.selected_row, settings_roles().len() + 4);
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
        interactive_harness: InteractiveHarness::OpenCode,
        interactive_preset: InteractivePreset::Review,
        targets: BTreeMap::new(),
        role_overrides: BTreeMap::new(),
    };
    composer.targets.insert(
        InteractiveHarness::OpenCode,
        ComposerTargetConfig {
            model: Some("anthropic/claude-sonnet".to_owned()),
            effort: Some("high".to_owned()),
            model_presets: vec!["anthropic/claude-sonnet".to_owned()],
        },
    );
    composer.role_overrides.insert(
        HarnessRole::WorkflowReview,
        HarnessProfile {
            harness: HarnessKind::OpenCode,
            model: Some("opencode/gpt-5.5".to_owned()),
            effort: Some("none".to_owned()),
            codex_sandbox: None,
            approval_policy: None,
        },
    );
    composer.role_overrides.insert(
        HarnessRole::Git,
        HarnessProfile {
            harness: HarnessKind::Codex,
            model: None,
            effort: None,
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
    assert_eq!(value["composer"]["interactive_harness"], "opencode");
    assert_eq!(value["composer"]["interactive_preset"], "review");
    assert_eq!(value["composer"]["targets"]["opencode"]["effort"], "high");
    assert!(value["composer"].get("role_overrides").is_none());
}

#[test]
fn saving_run_config_preserves_existing_fields() {
    let (_temp, root) = temp_root();
    write_tui_config(
        &root,
        r#"{"icons":"ascii","footer":{"fields":["workspace"]},"tasks":{"other":7,"auto_dependency_checks":false}}"#,
    );

    save_tui_task_config(
        &root,
        TaskConfig {
            auto_triage: true,
            max_active: Some(1),
            dashboard_max_age_hours: Some(0),
        },
    )
    .unwrap();
    let value: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(tui_config_path(&root)).unwrap()).unwrap();

    assert_eq!(value["icons"], "ascii");
    assert_eq!(value["footer"]["fields"][0], "workspace");
    assert_eq!(value["tasks"]["other"], 7);
    assert_eq!(value["tasks"]["auto_open_output"], false);
    assert!(value["tasks"].get("auto_dependency_checks").is_none());
    assert_eq!(value["tasks"]["auto_triage"], true);
    assert!(value["tasks"].get("backlog_auto_triage").is_none());
    assert_eq!(value["tasks"]["max_active"], 1);
    assert_eq!(value["tasks"]["dashboard_max_age_hours"], 0);

    save_tui_task_config(
        &root,
        TaskConfig {
            auto_triage: false,
            max_active: None,
            dashboard_max_age_hours: None,
        },
    )
    .unwrap();
    let value: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(tui_config_path(&root)).unwrap()).unwrap();
    assert!(value["tasks"].get("max_active").is_none());
    assert!(value["tasks"].get("dashboard_max_age_hours").is_none());
    assert!(value["tasks"].get("auto_dependency_checks").is_none());
    assert_eq!(value["tasks"]["auto_triage"], false);
}

#[test]
fn git_config_defaults_disabled_parses_enabled_and_saves() {
    let default_config = parse_tui_config("{}").unwrap();
    assert!(!default_config.git.remote_push_after_task_delivery);

    let explicit = parse_tui_config(r#"{"git":{"remote_push_after_task_delivery":true}}"#).unwrap();
    assert!(explicit.git.remote_push_after_task_delivery);

    let (_temp, root) = temp_root();
    write_tui_config(&root, r#"{"icons":"ascii","git":{"other":7}}"#);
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
    assert_eq!(value["git"]["other"], 7);
    assert_eq!(value["git"]["remote_push_after_task_delivery"], true);
}

#[test]
fn tui_config_fault_before_persist_preserves_existing_file() {
    let (_temp, root) = temp_root();
    let old_bytes = br#"{"icons":"ascii","git":{"other":7}}"#;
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
fn unrelated_config_saves_preserve_arbitrary_legacy_dialog_accept_values() {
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
        assert_eq!(value["input_guards"], original["input_guards"]);
        assert_eq!(value["git"]["remote_push_after_task_delivery"], true);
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

    assert!(error.to_string().contains("input_guards.composer_idle_ms"));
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
    assert_eq!(config.theme.error, Color::Rgb(255, 85, 85));
    assert_eq!(config.theme.composer_bg, Color::Rgb(16, 17, 18));
    assert_eq!(config.theme.composer_hint, Color::DarkGray);
    assert_eq!(config.theme.footer_bg, Color::Rgb(18, 19, 20));
    assert_eq!(config.theme.diff_add_bg, Color::Rgb(0, 34, 0));
    assert_eq!(config.theme.diff_modify_bg, Color::Rgb(34, 34, 0));
    assert_eq!(config.theme.diff_delete_bg, Color::Rgb(34, 0, 0));
}

#[test]
fn invalid_footer_config_falls_back_with_warning() {
    let (_temp, root) = temp_root();
    write_tui_config(&root, "{not json");

    let (config, warning) = load_tui_config(&root);

    assert_eq!(config, TuiConfig::default());
    assert!(warning.unwrap().contains("TUI config ignored"));
}

#[test]
fn unknown_footer_fields_fall_back_with_warning() {
    let (_temp, root) = temp_root();
    write_tui_config(&root, r#"{"footer":{"fields":["workspace","unknown"]}}"#);

    let (config, warning) = load_tui_config(&root);

    assert_eq!(config, TuiConfig::default());
    assert!(warning.unwrap().contains("unknown footer field"));
}

#[test]
fn invalid_theme_falls_back_with_warning() {
    let (_temp, root) = temp_root();
    write_tui_config(&root, r#"{"theme":"solarized"}"#);

    let (config, warning) = load_tui_config(&root);

    assert_eq!(config, TuiConfig::default());
    assert!(warning.unwrap().contains("unknown theme"));
}

#[test]
fn invalid_color_token_falls_back_with_warning() {
    let (_temp, root) = temp_root();
    write_tui_config(&root, r#"{"colors":{"unknown":"red"}}"#);

    let (config, warning) = load_tui_config(&root);

    assert_eq!(config, TuiConfig::default());
    assert!(warning.unwrap().contains("unknown color token"));
}

#[test]
fn invalid_color_value_falls_back_with_warning() {
    let (_temp, root) = temp_root();
    write_tui_config(&root, r##"{"colors":{"accent":"#zzzzzz"}}"##);

    let (config, warning) = load_tui_config(&root);

    assert_eq!(config, TuiConfig::default());
    assert!(warning.unwrap().contains("invalid color value"));
}

#[test]
fn multibyte_hex_color_value_is_rejected_without_panicking() {
    // A six-byte but non-ASCII hex body (e.g. "€€") passes a naive byte-length
    // check yet cannot be sliced on `&hex[0..2]` without splitting a char
    // boundary. Guard against the regression by asserting a clean error here.
    let error = parse_config_color("#\u{20ac}\u{20ac}")
        .unwrap_err()
        .to_string();
    assert!(error.contains("RRGGBB"), "unexpected error: {error}");

    let (_temp, root) = temp_root();
    write_tui_config(&root, "{\"colors\":{\"accent\":\"#\u{20ac}\u{20ac}\"}}");
    let (config, warning) = load_tui_config(&root);
    assert_eq!(config, TuiConfig::default());
    assert!(warning.unwrap().contains("invalid color value"));
}

#[test]
fn footer_branch_click_opens_branch_picker() {
    let (_temp, root) = temp_root();
    init_git_repo(&root);
    fs::write(root.join("README.md"), "base\n").unwrap();
    commit_all(&root, "initial");
    crate::git::run_git_status_at(&root, ["branch", "feature"]).unwrap();
    let mut app = test_app(root);
    app.footer_config.fields.clear();
    app.footer_config.right_fields = vec![FooterField::GitBranch];

    let terminal_width = 80;
    render_to_buffer(&mut app, terminal_width, 12);
    let hit = app
        .layout
        .footer_field_hits
        .iter()
        .find(|hit| hit.field == FooterField::GitBranch)
        .copied()
        .expect("branch footer hit");
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        hit.area.x,
        hit.area.y,
    ));

    let picker = app.branch_picker.as_ref().expect("branch picker");
    assert_eq!(picker.anchor, hit.area);
    assert!(
        picker
            .candidates
            .iter()
            .any(|candidate| candidate.label == "feature")
    );

    render_to_buffer(&mut app, terminal_width, 12);
    let picker_area = app.layout.branch_picker_area.expect("branch picker area");
    assert!(picker_area.y.saturating_add(picker_area.height) <= hit.area.y);
    assert!(picker_area.x <= hit.area.x);
    assert!(hit.area.x < picker_area.x.saturating_add(picker_area.width));
    assert_eq!(
        picker_area.x.saturating_add(picker_area.width),
        terminal_width
    );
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
fn recent_crash_warning_is_rendered_non_blocking() {
    let (_temp, root) = temp_root();
    let crashes = forgra_root(&root).join("crashes");
    fs::create_dir_all(&crashes).unwrap();
    let unix_ms = OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000;
    fs::write(
        crashes.join(format!("{unix_ms}-44.md")),
        format!(
            "# Forgra Crash Report\n\n| Field | Value |\n| --- | --- |\n| Kind | panic |\n| Timestamp UTC | now |\n| Unix Millis | {unix_ms} |\n| PID | 44 |\n| Summary | startup boom |\n"
        ),
    )
    .unwrap();

    let mut app = test_app(root);
    let text = render_to_text(&mut app, 150, 20);

    assert!(text.contains("Recent Forgra crash reports"), "{text}");
    assert!(text.contains("last 7 days"), "{text}");
    assert!(!text.contains("Open Doctor for details."), "{text}");
    assert!(text.contains("[ Open Doctor ]"), "{text}");
    app.open_core_tab(MainView::Settings);
    let text = render_to_text(&mut app, 150, 20);
    assert!(text.contains("Settings"), "{text}");
    assert!(text.contains("Recent Forgra crash reports"), "{text}");
    assert!(text.contains("[ Open Doctor ]"), "{text}");
    main_hit(&app, |kind| {
        matches!(kind, MainContentHitKind::WarningOpenDoctor)
    });
}

#[test]
fn recent_crash_warning_hides_open_doctor_button_inside_doctor() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    app.crash_warning =
        Some("Recent Forgra crash reports: 1 in the last 7 days; newest now.".to_owned());
    app.open_core_tab(MainView::Doctor);

    let text = render_to_text(&mut app, 110, 20);

    assert!(text.contains("Recent Forgra crash reports"), "{text}");
    assert!(!text.contains("[ Open Doctor ]"), "{text}");
    assert!(
        !app.layout
            .main_content_hits
            .iter()
            .any(|hit| matches!(hit.kind, MainContentHitKind::WarningOpenDoctor))
    );
}

#[test]
fn recent_crash_warning_open_doctor_button_uses_current_pane() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    app.crash_warning =
        Some("Recent Forgra crash reports: 1 in the last 7 days; newest now.".to_owned());
    app.open_core_tab(MainView::Settings);
    render_to_text(&mut app, 130, 24);
    let hit = main_hit(&app, |kind| {
        matches!(kind, MainContentHitKind::WarningOpenDoctor)
    });
    let pane_count = app.pane_tree.leaf_count();

    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        hit.area.x,
        hit.area.y,
    ));

    assert_eq!(app.pane_tree.leaf_count(), pane_count);
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Core(MainView::Doctor))
    ));
}

#[test]
fn refresh_key_reloads_tui_config() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    let root = workspace.root.clone();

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
fn settings_table_renders_roles_and_edits_durable_role_profile() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    let root = workspace.root.clone();
    app.open_core_tab(MainView::Settings);

    let text = render_to_text(&mut app, 120, 24);
    assert_eq!(settings_roles()[0].role, HarnessRole::Triage);
    assert_eq!(settings_roles()[0].id, "triage");
    let rendered_role_rows = text
        .lines()
        .filter(|line| line.contains("Codex") && line.contains("Ask the User"))
        .collect::<Vec<_>>();
    assert!(
        rendered_role_rows
            .first()
            .is_some_and(|line| line.contains("triage")),
        "{text}"
    );
    assert!(text.contains("triage"));
    assert!(text.contains("git"));
    assert!(text.contains("git_conflict_resolution"), "{text}");
    assert!(text.contains("implement"));
    assert!(text.contains("Harness"));
    assert!(text.contains("Model"));
    assert!(text.contains("Effort"));
    assert!(text.contains("Approval"));
    assert!(text.contains("Ask the User"));
    assert_eq!(settings_harness_entries()[2].display_name(), "Antigravity");
    assert_eq!(settings_harness_entries()[2].harness_id(), "antigravity");
    assert_eq!(settings_harness_entries()[2].command_name(), "agy");
    assert_eq!(settings_harness_entries()[3].display_name(), "OpenCode");
    assert_eq!(settings_harness_entries()[3].harness_id(), "opencode");

    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(matches!(
        app.settings.popover,
        Some(SettingsPopover::Harness { .. })
    ));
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

    let value: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(forgra_config_path(&root)).unwrap()).unwrap();
    assert_eq!(value["roles"]["triage"], "triage");
    assert_eq!(value["harness_profiles"]["triage"]["harness"], "claude");

    app.handle_key(
        KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE),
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
    for ch in "sonnet".chars() {
        app.handle_key(
            KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
    }
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    let value: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(forgra_config_path(&root)).unwrap()).unwrap();
    assert_eq!(value["harness_profiles"]["triage"]["model"], "sonnet");
    assert!(fs::read_to_string(tui_config_path(&root)).is_err());
}

#[test]
fn settings_table_renders_approval_labels_from_durable_profiles() {
    let (_temp, root) = temp_root();
    write_forgra_config(
        &root,
        r#"{
            "harness_profiles": {
                "write": {
                    "harness": "codex",
                    "approval_policy": "auto"
                },
                "plan": {
                    "harness": "antigravity",
                    "approval_policy": "full_access"
                },
                "review": { "harness": "claude" }
            },
            "roles": {
                "git": "write",
                "plan": "plan",
                "review": "review"
            }
        }"#,
    );
    let mut app = test_app(root);
    app.open_core_tab(MainView::Settings);

    let text = render_to_text(&mut app, 120, 44);

    assert!(text.contains("Auto"));
    assert!(text.contains("Full Access"));
    assert!(text.contains("Ask the User"));
    assert!(text.contains("n/a"), "{text}");
}

#[test]
fn settings_table_marks_untrusted_codex_full_access_as_ignored() {
    let (_temp, root) = temp_root();
    init_git_repo(&root);
    write_forgra_config(
        &root,
        r#"{
            "harness_profiles": {
                "danger": {
                    "harness": "codex",
                    "approval_policy": "full_access"
                },
                "agy": {
                    "harness": "antigravity",
                    "approval_policy": "full_access"
                }
            },
            "roles": {
                "plan": "danger",
                "review": "agy"
            }
        }"#,
    );
    let mut app = test_app(root);
    app.open_core_tab(MainView::Settings);

    let text = render_to_text(&mut app, 120, 44);

    assert!(text.contains("Full Access (ignored)"), "{text}");
    assert!(text.contains("Antigravity"), "{text}");
}

#[test]
fn settings_reselecting_ignored_codex_full_access_trusts_profile() {
    let (_temp, root) = temp_root();
    init_git_repo(&root);
    write_forgra_config(
        &root,
        r#"{
            "harness_profiles": {
                "danger": {
                    "harness": "codex",
                    "approval_policy": "full_access"
                }
            },
            "roles": {
                "plan": "danger"
            }
        }"#,
    );
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    app.open_core_tab(MainView::Settings);

    let text = render_to_text(&mut app, 120, 44);
    assert!(text.contains("Full Access (ignored)"), "{text}");

    app.settings.selected_row = settings_roles()
        .iter()
        .position(|info| info.role == HarnessRole::WorkflowPlan)
        .unwrap();
    app.settings.selected_column = SettingsColumn::Approval;
    app.settings.popover = Some(SettingsPopover::Approval {
        selected: settings_approval_entries()
            .iter()
            .position(|policy| *policy == ApprovalPolicy::FullAccess)
            .unwrap(),
    });
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    let text = render_to_text(&mut app, 120, 44);
    assert!(!text.contains("Full Access (ignored)"), "{text}");
    assert!(text.contains("Full Access"), "{text}");
    let (config, warning) = crate::harness_config::load_forgra_config(&root);
    assert_eq!(warning, None);
    assert!(
        !crate::codex_trust::evaluate_codex_trust(&root, &config)
            .unwrap()
            .has_untrusted_dangerous_config()
    );
}

#[test]
fn settings_reselecting_ignored_codex_full_access_scrubs_queue_warning_not_task_history() {
    let (_temp, root) = temp_root();
    init_git_repo(&root);
    write_forgra_config(
        &root,
        r#"{
            "harness_profiles": {
                "danger": {
                    "harness": "codex",
                    "approval_policy": "full_access"
                }
            },
            "roles": {
                "plan": "danger"
            }
        }"#,
    );
    let config = crate::harness_config::load_validated_forgra_config(&root).unwrap();
    let warning = crate::codex_trust::evaluate_codex_trust(&root, &config)
        .unwrap()
        .role_warning(HarnessRole::WorkflowPlan)
        .unwrap();
    let step = Step::tool::<RunChecksResult>(
        "checks",
        ToolSpec::RunChecks { commands: vec![] },
        Vec::new(),
        StepMode::ReadOnly,
    )
    .unwrap();
    let mut metadata = TaskMetadata::new("workflow", root.clone(), None, TaskKind::Workflow, 1);
    metadata.status = TaskStatus::Completed;
    metadata.steps = vec![StepTaskMetadata::pending(&step)];
    metadata.steps[0].warnings.push(warning.clone());
    let task_id = metadata.id;
    ArtifactStore::create(&root, &metadata).unwrap();
    let queue_store = QueueStore::new(root.clone());
    let mut item = test_queue_item("apply");
    item.kind = QueueItemKind::TaskDelivery {
        task_id,
        step: crate::artifacts::FINAL_PATCH_SELECTOR.to_owned(),
        destination: QueueTaskDeliveryDestination::CurrentBranch { push: None },
    };
    item.source = QueueItemSource::Task { task_id };
    item.status = QueueItemStatus::Succeeded;
    item.phase = QueuePhase::Completed;
    item.warnings = vec![warning.clone(), "unrelated warning".to_owned()];
    let item_id = item.id;
    queue_store.write_item(&item).unwrap();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    app.open_core_tab(MainView::Settings);
    app.settings.selected_row = settings_roles()
        .iter()
        .position(|info| info.role == HarnessRole::WorkflowPlan)
        .unwrap();
    app.settings.selected_column = SettingsColumn::Approval;
    app.settings.popover = Some(SettingsPopover::Approval {
        selected: settings_approval_entries()
            .iter()
            .position(|policy| *policy == ApprovalPolicy::FullAccess)
            .unwrap(),
    });

    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    let stored_item = QueueStore::new(root.clone()).read_item(item_id).unwrap();
    assert_eq!(stored_item.warnings, ["unrelated warning"]);
    let stored_metadata = ArtifactStore::open(&root, task_id)
        .unwrap()
        .read_metadata()
        .unwrap();
    assert_eq!(stored_metadata.steps[0].warnings, [warning]);
}

#[test]
fn settings_full_access_trusts_all_roles_sharing_profile() {
    let (_temp, root) = temp_root();
    init_git_repo(&root);
    write_forgra_config(
        &root,
        r#"{
            "harness_profiles": {
                "shared": {
                    "harness": "codex",
                    "approval_policy": "full_access"
                }
            },
            "roles": {
                "plan": "shared",
                "review": "shared"
            }
        }"#,
    );
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    app.open_core_tab(MainView::Settings);

    let text = render_to_text(&mut app, 120, 44);
    assert!(text.contains("Full Access (ignored)"), "{text}");

    app.settings.selected_row = settings_roles()
        .iter()
        .position(|info| info.role == HarnessRole::WorkflowPlan)
        .unwrap();
    app.settings.selected_column = SettingsColumn::Approval;
    app.settings.popover = Some(SettingsPopover::Approval {
        selected: settings_approval_entries()
            .iter()
            .position(|policy| *policy == ApprovalPolicy::FullAccess)
            .unwrap(),
    });
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    let text = render_to_text(&mut app, 120, 44);
    assert!(!text.contains("Full Access (ignored)"), "{text}");
    let (config, warning) = crate::harness_config::load_forgra_config(&root);
    assert_eq!(warning, None);
    let evaluation = crate::codex_trust::evaluate_codex_trust(&root, &config).unwrap();
    assert!(!evaluation.has_untrusted_dangerous_config());
    assert!(!evaluation.affects_role(HarnessRole::WorkflowPlan));
    assert!(!evaluation.affects_role(HarnessRole::WorkflowReview));
}

#[test]
fn settings_changing_away_from_codex_full_access_revokes_profile_trust() {
    let (_temp, root) = temp_root();
    init_git_repo(&root);
    write_forgra_config(
        &root,
        r#"{
            "harness_profiles": {
                "danger": {
                    "harness": "codex",
                    "approval_policy": "full_access"
                }
            },
            "roles": {
                "plan": "danger"
            }
        }"#,
    );
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    app.open_core_tab(MainView::Settings);
    app.settings.selected_row = settings_roles()
        .iter()
        .position(|info| info.role == HarnessRole::WorkflowPlan)
        .unwrap();
    app.settings.selected_column = SettingsColumn::Approval;

    app.settings.popover = Some(SettingsPopover::Approval {
        selected: settings_approval_entries()
            .iter()
            .position(|policy| *policy == ApprovalPolicy::FullAccess)
            .unwrap(),
    });
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    let trust_path = crate::codex_trust::trust_path_for_repo(&root).unwrap();
    assert!(trust_path.exists());

    app.settings.popover = Some(SettingsPopover::Approval {
        selected: settings_approval_entries()
            .iter()
            .position(|policy| *policy == ApprovalPolicy::Auto)
            .unwrap(),
    });
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert!(!trust_path.exists());
    let mut value: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(forgra_config_path(&root)).unwrap()).unwrap();
    value["harness_profiles"]["danger"]["approval_policy"] = json!("full_access");
    fs::write(
        forgra_config_path(&root),
        serde_json::to_string_pretty(&value).unwrap(),
    )
    .unwrap();
    let (config, warning) = crate::harness_config::load_forgra_config(&root);
    assert_eq!(warning, None);
    let evaluation = crate::codex_trust::evaluate_codex_trust(&root, &config).unwrap();
    assert!(evaluation.has_untrusted_dangerous_config());
    assert!(evaluation.affects_role(HarnessRole::WorkflowPlan));
}

#[test]
fn settings_approval_picker_writes_approval_policy_values() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    let root = workspace.root.clone();
    app.open_core_tab(MainView::Settings);
    app.settings.selected_row = 0;
    app.settings.selected_column = SettingsColumn::Approval;

    for (index, policy) in settings_approval_entries().iter().enumerate() {
        app.settings.popover = Some(SettingsPopover::Approval { selected: index });
        app.handle_key(
            KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
        let value: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(forgra_config_path(&root)).unwrap()).unwrap();
        assert_eq!(
            value["harness_profiles"]["triage"]["approval_policy"],
            policy.config_value()
        );
        assert!(
            value["harness_profiles"]["triage"]
                .get("codex_sandbox")
                .is_none()
        );
    }
}

#[test]
fn settings_approval_is_disabled_for_unsupported_harness_and_harness_change_clears_value() {
    let (_temp, root) = temp_root();
    write_forgra_config(
        &root,
        r#"{
            "harness_profiles": {
                "commit": {
                    "harness": "codex",
                    "approval_policy": "full_access",
                    "codex_sandbox": "danger_full_access"
                }
            },
            "roles": { "triage": "commit" }
        }"#,
    );
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    app.open_core_tab(MainView::Settings);
    app.settings.selected_row = 0;
    app.settings.selected_column = SettingsColumn::Harness;
    app.settings.popover = Some(SettingsPopover::Harness { selected: 2 });

    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    let value: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(forgra_config_path(&root)).unwrap()).unwrap();
    assert_eq!(
        value["harness_profiles"]["commit"]["harness"],
        "antigravity"
    );
    assert!(
        value["harness_profiles"]["commit"]
            .get("codex_sandbox")
            .is_none()
    );
    assert_eq!(
        value["harness_profiles"]["commit"]["approval_policy"],
        "full_access"
    );
    app.settings.selected_column = SettingsColumn::Approval;
    app.open_settings_popover_for_column();
    assert!(matches!(
        app.settings.popover,
        Some(SettingsPopover::Approval { .. })
    ));

    app.settings.selected_column = SettingsColumn::Harness;
    app.settings.popover = Some(SettingsPopover::Harness { selected: 1 });
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    let value: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(forgra_config_path(&root)).unwrap()).unwrap();
    assert_eq!(value["harness_profiles"]["commit"]["harness"], "claude");
    assert!(
        value["harness_profiles"]["commit"]
            .get("approval_policy")
            .is_none()
    );
    assert!(
        value["harness_profiles"]["commit"]
            .get("codex_sandbox")
            .is_none()
    );
    app.settings.selected_column = SettingsColumn::Approval;
    app.open_settings_popover_for_column();
    assert!(app.settings.popover.is_none());

    app.settings.selected_column = SettingsColumn::Harness;
    app.settings.popover = Some(SettingsPopover::Harness { selected: 0 });
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let value: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(forgra_config_path(&root)).unwrap()).unwrap();
    assert_eq!(value["harness_profiles"]["commit"]["harness"], "codex");
    assert!(
        value["harness_profiles"]["commit"]
            .get("codex_sandbox")
            .is_none()
    );
    let text = render_to_text(&mut app, 120, 24);
    assert!(text.contains("Ask the User"));
}

#[test]
fn settings_antigravity_static_fallback_defaults_and_persists_empty_profile() {
    let (_temp, root) = temp_root();
    write_forgra_config(
        &root,
        r#"{
            "harness_profiles": {
                "git": { "harness": "antigravity" }
            },
            "roles": { "git": "git" }
        }"#,
    );
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    app.open_core_tab(MainView::Settings);
    app.settings.selected_row = 1;

    assert_eq!(
        app.settings_model_entries(HarnessRole::Git)
            .iter()
            .map(|entry| entry.value.as_str())
            .collect::<Vec<_>>(),
        [
            "Gemini 3.5 Flash",
            "Gemini 3.1 Pro",
            "Claude Sonnet 4.6",
            "Claude Opus 4.6",
            "GPT-OSS 120B",
        ]
    );
    assert_eq!(
        app.settings_effort_entries(HarnessRole::Git)
            .iter()
            .map(|entry| entry.value.as_str())
            .collect::<Vec<_>>(),
        ["Medium", "High", "Low"]
    );

    app.settings.selected_column = SettingsColumn::Harness;
    app.settings.popover = Some(SettingsPopover::Harness { selected: 2 });
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    let value: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(forgra_config_path(&root)).unwrap()).unwrap();
    assert_eq!(value["harness_profiles"]["git"]["harness"], "antigravity");
    assert_eq!(
        value["harness_profiles"]["git"]["model"],
        "Gemini 3.5 Flash"
    );
    assert_eq!(value["harness_profiles"]["git"]["effort"], "Medium");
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
fn settings_popover_opens_on_single_click_and_anchors_to_cell() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    app.open_core_tab(MainView::Settings);
    app.side_panel_visible = false;
    let root_area = Rect {
        x: 0,
        y: 0,
        width: 120,
        height: 28,
    };
    render_to_text(&mut app, root_area.width, root_area.height);
    let cell = settings_cell_hit(&app, 0, SettingsColumn::Harness);

    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            cell.area.x,
            cell.area.y,
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert!(matches!(
        app.settings.popover,
        Some(SettingsPopover::Harness { .. })
    ));
    render_to_text(&mut app, root_area.width, root_area.height);
    let entry = popover_hit(&app, |kind| {
        matches!(kind, PopoverHitKind::SettingsHarnessEntry(0))
    });
    let centered = centered_rect(24, 5, root_area);
    let popup = app.settings_popover_rect(24, 5, root_area);

    assert_eq!(popup.x, cell.area.x);
    assert_eq!(popup.y, cell.area.y.saturating_add(1));
    assert_eq!(entry.area.x, cell.area.x.saturating_add(1));
    assert_eq!(entry.area.y, cell.area.y.saturating_add(2));
    assert_ne!(popup.x, centered.x);
}

#[test]
fn settings_anchored_popup_clamps_inside_small_terminal_bounds() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    app.open_core_tab(MainView::Settings);
    app.side_panel_visible = false;
    let root_area = Rect {
        x: 0,
        y: 0,
        width: 70,
        height: 20,
    };
    render_to_text(&mut app, root_area.width, root_area.height);
    let cell = settings_cell_hit(&app, 0, SettingsColumn::Effort);

    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            cell.area.x,
            cell.area.y,
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    render_to_text(&mut app, root_area.width, root_area.height);

    let popup = app.settings_popover_rect(76, 30, root_area);
    assert_eq!(popup.width, root_area.width);
    assert_eq!(popup.height, root_area.height);
    assert!(popup.x.saturating_add(popup.width) <= root_area.width);
    assert!(popup.y.saturating_add(popup.height) <= root_area.height);
    assert!(!app.layout.popover_hits.is_empty());
    for hit in &app.layout.popover_hits {
        assert!(hit.area.x.saturating_add(hit.area.width) <= root_area.width);
        assert!(hit.area.y.saturating_add(hit.area.height) <= root_area.height);
    }
}

#[test]
fn settings_clicking_different_cell_switches_open_popover() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    app.open_core_tab(MainView::Settings);
    render_to_text(&mut app, 120, 28);
    let harness = settings_cell_hit(&app, 0, SettingsColumn::Harness);
    let model = settings_cell_hit(&app, 0, SettingsColumn::Model);

    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            harness.area.x,
            harness.area.y,
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(matches!(
        app.settings.popover,
        Some(SettingsPopover::Harness { .. })
    ));

    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            model.area.x,
            model.area.y,
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(app.settings.selected_column, SettingsColumn::Model);
    assert!(matches!(
        app.settings.popover,
        Some(SettingsPopover::Model { .. })
    ));
}

#[test]
fn settings_editor_popovers_are_unlabeled_and_highlight_matching_values() {
    let (_temp, root) = temp_root();
    let first_model = HarnessCatalog::with_static_fallbacks()
        .models_for_harness(HarnessKind::Claude)
        .into_iter()
        .next()
        .unwrap()
        .value;
    write_forgra_config(
        &root,
        &format!(
            r#"{{
                "harness_profiles": {{
                    "commit": {{ "harness": "claude", "model": "{first_model}" }}
                }},
                "roles": {{ "git": "commit" }}
            }}"#
        ),
    );
    let mut app = test_app(root);
    app.open_core_tab(MainView::Settings);
    render_to_text(&mut app, 120, 28);

    app.settings.selected_column = SettingsColumn::Model;
    app.settings.popover = Some(SettingsPopover::Model {
        value: app.effective_role_profile(HarnessRole::Git).model.unwrap(),
        selected_entry: Some(0),
    });
    let buffer = render_to_buffer(&mut app, 120, 28);
    let text = buffer_to_text(&buffer);
    assert!(!text.contains("model:"));
    let model_entry = popover_hit(&app, |kind| {
        matches!(kind, PopoverHitKind::SettingsModelEntry(0))
    });
    assert_eq!(
        buffer[(model_entry.area.x, model_entry.area.y)].bg,
        app.palette.selection_bg
    );

    app.settings.popover = Some(SettingsPopover::Model {
        value: "custom-model-x".to_owned(),
        selected_entry: None,
    });
    let buffer = render_to_buffer(&mut app, 120, 28);
    let text = buffer_to_text(&buffer);
    assert!(text.contains("custom-model-x"));
    assert!(!text.contains("model:"));
    let custom = text_position(&buffer, "custom-model-x").unwrap();
    assert_eq!(buffer[custom].fg, app.palette.muted);
    let model_entry = popover_hit(&app, |kind| {
        matches!(kind, PopoverHitKind::SettingsModelEntry(0))
    });
    assert!(model_entry.area.y > custom.1);

    app.settings.selected_column = SettingsColumn::Effort;
    app.settings.popover = Some(SettingsPopover::Effort {
        value: "default".to_owned(),
        selected_entry: Some(0),
    });
    let buffer = render_to_buffer(&mut app, 120, 28);
    let text = buffer_to_text(&buffer);
    assert!(!text.contains("effort:"));
    let effort_entry = popover_hit(&app, |kind| {
        matches!(kind, PopoverHitKind::SettingsEffortEntry(0))
    });
    assert_eq!(
        buffer[(effort_entry.area.x, effort_entry.area.y)].bg,
        app.palette.selection_bg
    );
}

#[test]
fn model_picker_entry_uses_model_value_as_label() {
    let entry = model_picker_entry(HarnessModel {
        value: "gpt-5.5".to_owned(),
        display: Some("GPT 5.5".to_owned()),
        is_default: false,
        context_window_tokens: None,
        input_modalities: Vec::new(),
        efforts: vec![],
        default_effort: None,
    });

    assert_eq!(
        entry,
        PickerEntry {
            label: "gpt-5.5".to_owned(),
            value: "gpt-5.5".to_owned(),
        }
    );
}

#[test]
fn settings_editor_popover_width_uses_terminal_display_width() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    let value = "界".repeat(20);
    let entries = vec![PickerEntry {
        label: "fallback".to_owned(),
        value: "fallback".to_owned(),
    }];
    let backend = TestBackend::new(140, 28);
    let mut terminal = Terminal::new(backend).unwrap();

    terminal
        .draw(|frame| {
            app.render_settings_editor_popover(
                frame,
                frame.area(),
                EditorPopoverRender {
                    title: "Model",
                    value: &value,
                    selected_entry: None,
                    entries: &entries,
                    hit_kind: PopoverHitKind::SettingsModelEntry,
                },
            );
        })
        .unwrap();

    let model_entry = popover_hit(&app, |kind| {
        matches!(kind, PopoverHitKind::SettingsModelEntry(0))
    });
    assert!(
        model_entry.area.width >= UnicodeWidthStr::width(value.as_str()) as u16,
        "settings model popover was too narrow for the typed value"
    );
}

#[test]
fn settings_opens_from_rail_above_bottom_hit() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    render_to_text(&mut app, 100, 20);
    let rail = app.layout.activity_rail.unwrap();
    let settings_y = app
        .layout
        .activity_rail_hits
        .iter()
        .find(|hit| hit.item == ActivityRailItem::Settings)
        .unwrap()
        .y;

    assert_eq!(
        settings_y,
        rail.y.saturating_add(rail.height.saturating_sub(2))
    );

    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        rail.x,
        settings_y,
    ));

    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Core(MainView::Settings))
    ));
}
