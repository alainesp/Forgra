use super::*;

#[test]
fn form_and_settings_focus_cycle_in_declared_order() {
    assert_eq!(SettingsColumn::Harness.next(), SettingsColumn::Model);
    assert_eq!(SettingsColumn::Model.next(), SettingsColumn::Effort);
    assert_eq!(SettingsColumn::Effort.next(), SettingsColumn::Speed);
    assert_eq!(SettingsColumn::Speed.next(), SettingsColumn::Approval);
    assert_eq!(SettingsColumn::Approval.next(), SettingsColumn::Harness);
    assert_eq!(SettingsColumn::Harness.previous(), SettingsColumn::Approval);
}

#[test]
fn explain_settings_model_edits_persist_speed_downgrade() {
    use crate::harness_adapters::CodexServiceTier;
    use crate::harness_config::{load_validated_forgra_config, profile_for_role};

    let (_temp, root) = temp_root();
    write_forgra_config(
        &root,
        r#"{
            "roles":{"ask":"ask"},
            "harness_profiles":{"ask":{"harness":"codex","model":"full","codex_service_tier":"ultrafast"}}
        }"#,
    );
    let mut app = test_app(root.clone());
    app.model_catalog = serde_json::from_value(json!({"harnesses":{"codex":{"models":[
        {"value":"full","efforts":[],"codex_fast":"supported","codex_ultrafast":"supported"},
        {"value":"limited","efforts":[],"codex_fast":"supported","codex_ultrafast":"unsupported"}
    ]}}}))
    .unwrap();
    app.open_core_tab(MainView::Settings);
    app.settings.selection = SettingsSelection::Role(3);
    for model in ["limited", "full"] {
        app.settings.popover = Some(SettingsPopover::Model {
            value: model.into(),
            selected_entry: None,
        });
        app.handle_settings_popover_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        let saved = load_validated_forgra_config(&root).unwrap();
        let explain = profile_for_role(&saved, HarnessRole::Explain).unwrap();
        assert_eq!(explain.model.as_deref(), Some(model));
        assert_eq!(explain.codex_service_tier, Some(CodexServiceTier::Fast));
        let ask = profile_for_role(&saved, HarnessRole::WorkflowAsk).unwrap();
        assert_eq!(ask.codex_service_tier, Some(CodexServiceTier::UltraFast));
    }
}

#[test]
fn settings_speed_picker_gates_fast_persists_standard_and_clears_for_non_codex() {
    let (_temp, root) = temp_root();
    write_forgra_config(
        &root,
        r#"{
            "harness_profiles": {
                "git": { "harness": "codex", "model": "standard-only" }
            },
            "roles": { "git": "git" }
        }"#,
    );
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    app.open_core_tab(MainView::Settings);
    app.settings.selection = SettingsSelection::Role(0);
    app.settings.selected_column = SettingsColumn::Speed;
    app.model_catalog = HarnessCatalog {
        harnesses: BTreeMap::from([(
            HarnessKind::Codex,
            HarnessCatalogEntry {
                models: vec![HarnessModel {
                    value: "standard-only".to_owned(),
                    display: None,
                    is_default: true,
                    context_window_tokens: None,
                    input_modalities: None,
                    efforts: Vec::new(),
                    default_effort: None,
                    codex_fast: CodexFastCapability::Unsupported,
                    codex_ultrafast: CodexFastCapability::Unsupported,
                }],
                fallback_efforts: Vec::new(),
                ..Default::default()
            },
        )]),
    };

    assert_eq!(
        app.settings_speed_entries(HarnessRole::Git),
        vec![
            (
                "Standard".to_owned(),
                Some(crate::harness_adapters::CodexServiceTier::Standard),
                true,
            ),
            (
                "Fast (unsupported by model)".to_owned(),
                Some(crate::harness_adapters::CodexServiceTier::Fast),
                false,
            ),
            (
                "UltraFast (unsupported by model)".to_owned(),
                Some(crate::harness_adapters::CodexServiceTier::UltraFast),
                false,
            ),
        ]
    );
    let text = render_to_text(&mut app, 120, 24);
    assert!(text.contains("Speed"), "{text}");

    app.settings.popover = Some(SettingsPopover::Speed { selected: 2 });
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(matches!(
        app.settings.popover,
        Some(SettingsPopover::Speed { selected: 2 })
    ));

    app.settings.popover = Some(SettingsPopover::Speed { selected: 0 });
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let value: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(forgra_config_path(&root)).unwrap()).unwrap();
    assert_eq!(
        value["harness_profiles"]["git"]["codex_service_tier"],
        "standard"
    );

    let selected = app
        .harness_picker_entries(HarnessKind::Codex)
        .iter()
        .position(|harness| *harness == HarnessKind::Antigravity)
        .unwrap();
    app.settings.popover = Some(SettingsPopover::Harness { selected });
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let value: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(forgra_config_path(&root)).unwrap()).unwrap();
    assert_eq!(value["harness_profiles"]["git"]["harness"], "antigravity");
    assert!(
        value["harness_profiles"]["git"]
            .get("codex_service_tier")
            .is_none()
    );
}

#[test]
fn settings_action_order_matches_keyboard_navigation_contract() {
    let expected = vec![
        SettingsAction::MaxActiveTasks,
        SettingsAction::DashboardTaskAge,
        SettingsAction::MinimumReplanDifficulty,
        SettingsAction::MinimumAutoSubtaskDifficulty,
        SettingsAction::MinimumRefactorDifficulty,
        SettingsAction::MinimumReviewImpact,
        SettingsAction::ReviewEffort,
        SettingsAction::AutoReviewReworks,
        SettingsAction::ModelImages,
        SettingsAction::SaveGlobalDefaults,
        SettingsAction::RerunOnboarding,
        SettingsAction::LabelDefinitions,
    ];
    assert_eq!(preference_actions().collect::<Vec<_>>(), expected);

    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.open_core_tab(MainView::Settings);
    app.settings.selection = SettingsSelection::Role(settings_roles().len() - 1);

    for action in &expected {
        app.handle_settings_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        assert_eq!(app.settings.selection, SettingsSelection::Action(*action));
    }
    app.handle_settings_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
    assert_eq!(
        app.settings.selection,
        SettingsSelection::Action(SettingsAction::LabelDefinitions)
    );

    app.settings.selection = SettingsSelection::Action(SettingsAction::MaxActiveTasks);
    app.handle_settings_key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE));
    assert_eq!(
        app.settings.selection,
        SettingsSelection::Role(settings_roles().len() - 1)
    );
}

#[test]
fn passive_settings_popover_submits_preserve_values_and_block_trust_changes() {
    let (_temp, root) = temp_git_root();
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
                "ask": "danger"
            }
        }"#,
    );
    let config_before = fs::read_to_string(crate::harness_config::config_path(&root)).unwrap();
    let owner = test_app(root.clone());
    assert!(owner.owns_workspace());
    let mut passive = test_app(root.clone());
    assert!(!passive.owns_workspace());
    passive.open_core_tab(MainView::Settings);
    let plan_index = settings_roles()
        .iter()
        .position(|info| info.role == HarnessRole::WorkflowPlan)
        .unwrap();
    passive.settings.selection = SettingsSelection::Role(plan_index);

    passive.settings.popover = Some(SettingsPopover::Harness { selected: 1 });
    passive.handle_settings_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert!(matches!(
        passive.settings.popover,
        Some(SettingsPopover::Harness { selected: 1 })
    ));
    assert_passive_error(&passive);

    passive.error_message = None;
    passive.settings.popover = Some(SettingsPopover::Model {
        value: "codex-passive-model".to_owned(),
        selected_entry: None,
    });
    passive.handle_settings_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert!(matches!(
        &passive.settings.popover,
        Some(SettingsPopover::Model { value, selected_entry: None })
            if value == "codex-passive-model"
    ));
    assert_passive_error(&passive);

    passive.error_message = None;
    passive.settings.popover = Some(SettingsPopover::Effort {
        value: "high".to_owned(),
        selected_entry: None,
    });
    passive.handle_settings_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert!(matches!(
        &passive.settings.popover,
        Some(SettingsPopover::Effort { value, selected_entry: None }) if value == "high"
    ));
    assert_passive_error(&passive);

    passive.error_message = None;
    passive.settings.popover = Some(SettingsPopover::Approval {
        selected: settings_approval_entries()
            .iter()
            .position(|policy| *policy == ApprovalPolicy::FullAccess)
            .unwrap(),
    });
    passive.handle_settings_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert!(matches!(
        passive.settings.popover,
        Some(SettingsPopover::Approval { .. })
    ));
    assert_passive_error(&passive);
    assert!(
        !crate::codex_trust::trust_path_for_repo(&root)
            .unwrap()
            .exists()
    );

    let (config, warning) = crate::harness_config::load_forgra_config(&root);
    assert_eq!(warning, None);
    crate::codex_trust::trust_codex_profile(&root, &config, "danger").unwrap();
    let trust_path = crate::codex_trust::trust_path_for_repo(&root).unwrap();
    let trust_before = fs::read_to_string(&trust_path).unwrap();
    passive.error_message = None;
    passive.settings.popover = Some(SettingsPopover::Approval { selected: 0 });
    passive.handle_settings_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert_eq!(
        fs::read_to_string(crate::harness_config::config_path(&root)).unwrap(),
        config_before
    );
    assert_eq!(fs::read_to_string(&trust_path).unwrap(), trust_before);
    assert_passive_error(&passive);

    passive.error_message = None;
    passive.open_label_definitions_popover();
    if let Some(SettingsPopover::LabelDefinitions { edit }) = passive.settings.popover.as_mut() {
        edit.text = "blocked=red".to_owned();
        edit.cursor = edit.text.len();
    }
    passive.handle_settings_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert!(matches!(
        &passive.settings.popover,
        Some(SettingsPopover::LabelDefinitions { edit }) if edit.text == "blocked=red"
    ));
    assert!(
        passive
            .label_definitions
            .iter()
            .all(|label| label.name != "blocked")
    );
    assert_passive_error(&passive);

    passive.error_message = None;
    let github_before = passive.github_settings.clone();
    passive.open_github_settings_popover(GitHubSettingsField::Repo);
    if let Some(SettingsPopover::GitHubText { edit, .. }) = passive.settings.popover.as_mut() {
        edit.text = "owner/repo".to_owned();
        edit.cursor = edit.text.len();
    }
    passive.handle_settings_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert_eq!(passive.github_settings, github_before);
    assert!(matches!(
        &passive.settings.popover,
        Some(SettingsPopover::GitHubText { field: GitHubSettingsField::Repo, edit })
            if edit.text == "owner/repo"
    ));
    assert_passive_error(&passive);
    assert!(
        !tui_config_path(&root).exists(),
        "passive settings popover submits must not create tui config"
    );
}

#[test]
fn settings_review_impact_tracks_split_pane_and_resize() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    render_to_text(&mut app, 200, 80);
    app.split_active_pane_right();
    app.open_core_tab(MainView::Settings);
    app.settings.selection = SettingsSelection::Action(SettingsAction::MinimumReviewImpact);
    app.handle_settings_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    let _guard = super::super::guarded_fs::forbid_io();
    for (width, height, below) in [(200, 80, true), (160, 32, false)] {
        for _ in 0..2 {
            let screen = render_to_text(&mut app, width, height);
            let row = main_hit(&app, |kind| {
                matches!(
                    kind,
                    MainContentHitKind::SettingsAction(SettingsAction::MinimumReviewImpact)
                )
            });
            assert_eq!(row.pane_id, app.active_pane_id);
            assert!(row.area.x >= width / 2);
            let line = screen.lines().nth(row.area.y as usize).unwrap();
            let column = line.chars().position(|c| c == '[').unwrap() as u16;
            assert!(line.contains("[Medium ▾]"));
            let low = popover_hit(&app, |kind| {
                matches!(kind, PopoverHitKind::ReviewImpactOption(0))
            });
            // The popup anchors at the bracket but clamps to the terminal
            // edge when the wider preference column would overflow it.
            assert_eq!(
                low.area.x,
                (column + 1).min(width.saturating_sub(low.area.width + 1))
            );
            assert_eq!(
                low.area.y,
                if below {
                    row.area.y + 2
                } else {
                    row.area.y - 5
                }
            );
        }
    }

    let area = Rect::new(0, 0, 160, 51);
    let mut row = main_hit(&app, |kind| {
        matches!(
            kind,
            MainContentHitKind::SettingsAction(SettingsAction::MinimumReviewImpact)
        )
    });
    row.area = Rect::new(10, 25, 23, 1);
    app.layout.main_content_hits = vec![row.clone()];
    let popup = |app: &TuiApp| app.settings_popover_rect(24, 5, area);
    assert!(popup(&app).x > 10);
    app.layout.main_content_hits[0].area.x = 136;
    assert_eq!(popup(&app), Rect::new(136, 26, 24, 5));
    app.layout.main_content_hits[0].pane_id += 1;
    row.tab_id += 1;
    app.layout.main_content_hits.push(row);
    assert_eq!(popup(&app), centered_rect(24, 5, area));
}

#[test]
fn review_minimum_settings_picker_persists_keyboard_and_mouse() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    app.project_refresh_pending = Some(ProjectRefreshPending {
        request_id: 1,
        started_at: Instant::now(),
        warned_stale: false,
        invalidated: false,
    });
    app.open_core_tab(MainView::Settings);
    app.settings.selection = SettingsSelection::Action(SettingsAction::ReviewEffort);
    for code in [KeyCode::Enter, KeyCode::Down, KeyCode::Enter] {
        app.handle_settings_key(KeyEvent::new(code, KeyModifiers::NONE));
    }
    app.settings.selection = SettingsSelection::Action(SettingsAction::MinimumReviewImpact);
    for code in [KeyCode::Enter, KeyCode::Down, KeyCode::Enter] {
        app.handle_settings_key(KeyEvent::new(code, KeyModifiers::NONE));
    }
    assert!(app.project_refresh_pending.as_ref().unwrap().invalidated);
    assert_eq!(
        crate::harness_config::load_validated_forgra_config(&root)
            .unwrap()
            .review
            .minimum_impact,
        crate::workflows::types::ReviewMinimum::High
    );
    render_to_text(&mut app, 140, 42);
    let row = main_hit(&app, |kind| {
        matches!(
            kind,
            MainContentHitKind::SettingsAction(SettingsAction::MinimumReviewImpact)
        )
    });
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        row.area.x,
        row.area.y,
    ));
    {
        let _guard = super::super::guarded_fs::forbid_io();
        for _ in 0..2 {
            assert!(render_to_text(&mut app, 140, 42).contains("Minimum review impact"));
        }
    }
    let hit = popover_hit(&app, |kind| {
        matches!(kind, PopoverHitKind::ReviewImpactOption(0))
    });
    let buffer = render_to_buffer(&mut app, 140, 42);
    let (x, y) = text_position(&buffer, "[High ▾]").unwrap();
    assert_eq!(y, row.area.y);
    assert_eq!(hit.area.x, x + 1);
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        hit.area.x,
        hit.area.y,
    ));
    assert_eq!(
        test_app(root.clone()).forgra_config.review.rework_effort,
        Some(crate::harness_config::ReviewReworkEffort::Adaptive)
    );
    assert_eq!(
        test_app(root).forgra_config.review.minimum_impact,
        crate::workflows::types::ReviewMinimum::Low
    );
}

#[test]
fn auto_review_reworks_settings_picker_and_rollback() {
    use crate::harness_config::*;
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    app.open_core_tab(MainView::Settings);
    app.settings.selection = SettingsSelection::Action(SettingsAction::AutoReviewReworks);
    let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
    for code in [KeyCode::Enter, KeyCode::Down, KeyCode::Esc] {
        app.handle_settings_key(key(code));
    }
    assert_eq!(app.forgra_config.review.max_auto_reworks.count(), 1);
    for code in [KeyCode::Enter, KeyCode::Down, KeyCode::Enter] {
        app.handle_settings_key(key(code));
    }
    assert_eq!(
        load_validated_forgra_config(&root)
            .unwrap()
            .review
            .max_auto_reworks
            .count(),
        2
    );
    app.handle_settings_key(key(KeyCode::Enter));
    {
        let _guard = super::super::guarded_fs::forbid_io();
        for _ in 0..2 {
            let text = render_to_text(&mut app, 140, 42);
            assert!(text.contains("Ask immediately"), "{text}");
        }
    }
    let hit = popover_hit(&app, |kind| {
        matches!(kind, PopoverHitKind::AutoReviewReworksOption(0))
    });
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        hit.area.x,
        hit.area.y,
    ));
    assert_eq!(
        load_validated_forgra_config(&root)
            .unwrap()
            .review
            .max_auto_reworks
            .count(),
        0
    );
    update_review_minimum(&root, ReviewMinimum::High).unwrap();
    update_review_effort(&root, ReviewReworkEffort::Adaptive).unwrap();
    restore_onboarding_review(
        &root,
        (ReviewMinimum::High, ReviewReworkEffort::Adaptive),
        Some(serde_json::json!({"max_auto_reworks":2})),
    )
    .unwrap();
    assert_eq!(
        load_validated_forgra_config(&root)
            .unwrap()
            .review
            .max_auto_reworks
            .count(),
        0
    );
    write_forgra_config(&root, "{");
    for code in [KeyCode::Enter, KeyCode::Down, KeyCode::Enter] {
        app.handle_settings_key(key(code));
    }
    assert!(app.error_message.is_some());
    assert_eq!(app.forgra_config.review.max_auto_reworks.count(), 0);
}

#[test]
fn workflow_difficulty_settings_hints_values_widths_and_review_independence() {
    use crate::harness_config::RefactorMinimum;

    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.open_core_tab(MainView::Settings);
    let cases = [
        (RefactorMinimum::Low, "1+", "Runs {step} on all plans."),
        (RefactorMinimum::Medium, "4+", "Runs {step} on 4+ plans."),
        (RefactorMinimum::High, "7+", "Runs {step} on 7+ plans."),
        (
            RefactorMinimum::XHigh,
            "9+",
            "Runs {step} only on 9+ plans.",
        ),
        (RefactorMinimum::Disabled, "Disabled", "Skips {step}."),
    ];
    let subtask_cases = [
        (
            RefactorMinimum::Low,
            "1+",
            "Automatically runs subtasks on all scored Auto Plans.",
        ),
        (
            RefactorMinimum::Medium,
            "4+",
            "Automatically runs subtasks on 4+ Auto Plans.",
        ),
        (
            RefactorMinimum::High,
            "7+",
            "Automatically runs subtasks on 7+ Auto Plans.",
        ),
        (
            RefactorMinimum::XHigh,
            "9+",
            "Automatically runs subtasks only on 9+ Auto Plans.",
        ),
        (
            RefactorMinimum::Disabled,
            "Disabled",
            "Disables automatic subtask execution.",
        ),
    ];
    let _guard = super::super::guarded_fs::forbid_io();
    let mut bracket_column = None;
    for (action, step) in [
        (SettingsAction::MinimumReplanDifficulty, "Replan"),
        (SettingsAction::MinimumRefactorDifficulty, "Refactor"),
    ] {
        assert_eq!(difficulty_minimum_step(action), Some(step));
        for (minimum, label, template) in cases {
            match action {
                SettingsAction::MinimumReplanDifficulty => {
                    app.forgra_config.replan.minimum_difficulty = minimum;
                }
                SettingsAction::MinimumRefactorDifficulty => {
                    app.forgra_config.refactor.minimum_difficulty = minimum;
                }
                _ => unreachable!(),
            }
            let hint = template.replace("{step}", step);
            assert_eq!(difficulty_minimum_hint(step, minimum), hint);
            let expected = format!("[{label} ▾]  {hint}");
            for _ in 0..2 {
                let buffer = render_to_buffer(&mut app, 180, 52);
                let row = main_hit(&app, |kind| {
                    matches!(
                        kind,
                        MainContentHitKind::SettingsAction(a) if *a == action
                    )
                });
                let line = buffer_row_text(&buffer, row.area.y, row.area.x, row.area.width);
                assert!(line.contains(&expected), "{action:?} {minimum:?}: {line}");
                let (hint_x, hint_y) = text_position_in_row(&buffer, &hint, row.area.y).unwrap();
                assert_eq!(buffer[(hint_x, hint_y)].fg, app.palette.muted);
                let bracket = line.find('[').unwrap();
                assert_eq!(*bracket_column.get_or_insert(bracket), bracket);
            }
        }
    }

    let subtask_action = SettingsAction::MinimumAutoSubtaskDifficulty;
    assert_eq!(difficulty_minimum_step(subtask_action), Some("Subtasks"));
    for (minimum, label, hint) in subtask_cases {
        app.forgra_config.subtasks.minimum_difficulty = minimum;
        assert_eq!(subtasks_minimum_hint(minimum), hint);
        assert_eq!(difficulty_minimum_hint("Subtasks", minimum), hint);
        let expected = format!("[{label} ▾]  {hint}");
        for _ in 0..2 {
            let buffer = render_to_buffer(&mut app, 180, 52);
            let row = main_hit(&app, |kind| {
                matches!(
                    kind,
                    MainContentHitKind::SettingsAction(a) if *a == subtask_action
                )
            });
            let line = buffer_row_text(&buffer, row.area.y, row.area.x, row.area.width);
            assert!(
                line.contains(&expected),
                "{subtask_action:?} {minimum:?}: {line}"
            );
            assert!(line.contains("Minimum auto-subtask difficulty"), "{line}");
            let (hint_x, hint_y) = text_position_in_row(&buffer, hint, row.area.y).unwrap();
            assert_eq!(buffer[(hint_x, hint_y)].fg, app.palette.muted);
            let bracket = line.find('[').unwrap();
            assert_eq!(*bracket_column.get_or_insert(bracket), bracket);
        }
    }

    app.forgra_config.replan.minimum_difficulty = RefactorMinimum::High;
    app.forgra_config.subtasks.minimum_difficulty = RefactorMinimum::High;
    app.forgra_config.refactor.minimum_difficulty = RefactorMinimum::High;
    app.forgra_config.review.minimum_impact = crate::workflows::types::ReviewMinimum::Disabled;
    let mut narrow_hidden = false;
    for width in [80u16, 72, 64, 56, 48] {
        let buffer = render_to_buffer(&mut app, width, 44);
        let mut all_hidden = true;
        let mut all_values_visible = true;
        for action in [
            SettingsAction::MinimumReplanDifficulty,
            SettingsAction::MinimumAutoSubtaskDifficulty,
            SettingsAction::MinimumRefactorDifficulty,
        ] {
            let Some(row) = app.layout.main_content_hits.iter().find(|hit| {
                matches!(
                    hit.kind,
                    MainContentHitKind::SettingsAction(a) if a == action
                )
            }) else {
                all_hidden = false;
                all_values_visible = false;
                continue;
            };
            let line = buffer_row_text(&buffer, row.area.y, row.area.x, row.area.width);
            if line.contains("Runs")
                || line.contains("plans.")
                || line.contains("Automatically runs subtasks")
                || line.contains("Auto Plans")
            {
                all_hidden = false;
            }
            if !line.contains("[7+ ▾]") {
                all_values_visible = false;
            }
            assert!(
                app.layout.main_content_hits.iter().any(|hit| {
                    matches!(
                        hit.kind,
                        MainContentHitKind::SettingsAction(a) if a == action
                    )
                }),
                "workflow difficulty row must stay interactive with Review disabled"
            );
        }
        if all_hidden && all_values_visible {
            narrow_hidden = true;
            break;
        }
    }
    assert!(narrow_hidden, "narrow Preferences must hide workflow hints");
}

#[test]
fn settings_replan_toggle_restores_expanded_diagram_and_repairs_focus() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    let workflow = app.composer.workflow_id.clone();
    let graph = app.workflow_graph_for_id(&workflow).unwrap();
    app.open_core_tab(MainView::Settings);
    render_to_text(&mut app, 140, 46);
    let replan = main_hit(&app, |kind| {
        matches!(
            kind,
            MainContentHitKind::SettingsAction(SettingsAction::MinimumReplanDifficulty)
        )
    });
    let change = |app: &mut TuiApp, direction| {
        app.handle_mouse_event(mouse(
            MouseEventKind::Down(MouseButton::Left),
            replan.area.x,
            replan.area.y,
        ));
        app.handle_settings_key(KeyEvent::new(direction, KeyModifiers::NONE));
        app.handle_settings_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    };
    change(&mut app, KeyCode::Down);
    assert!(app.set_workflow_step_expanded(&workflow, "replan", true));
    let enabled = app.composer_workflow_graph_layout(&workflow, &graph);
    app.composer.focus = ComposerFocus::ReplanDifficulty;
    change(&mut app, KeyCode::Up);
    assert_eq!(app.composer.focus, ComposerFocus::Implement);
    let disabled = app.composer_workflow_graph_layout(&workflow, &graph);
    assert_eq!(disabled.layout.nodes.len() + 1, enabled.layout.nodes.len());
    change(&mut app, KeyCode::Down);
    assert_eq!(
        app.composer_workflow_graph_layout(&workflow, &graph),
        enabled
    );
}

#[test]
fn workflow_difficulty_settings_picker_keyboard_mouse_cancel_and_persistence() {
    use crate::harness_config::{RefactorMinimum, load_validated_forgra_config};

    let (_temp, root) = temp_root();
    write_forgra_config(&root, r#"{"review":{"minimum_impact":"disabled"}}"#);
    let mut app = test_app(root.clone());
    app.project_refresh_pending = Some(ProjectRefreshPending {
        request_id: 1,
        started_at: Instant::now(),
        warned_stale: false,
        invalidated: false,
    });
    app.open_core_tab(MainView::Settings);
    let path = forgra_config_path(&root);
    let initial = fs::read_to_string(&path).unwrap();
    let key = |code| KeyEvent::new(code, KeyModifiers::NONE);

    render_to_text(&mut app, 140, 46);
    let replan = main_hit(&app, |kind| {
        matches!(
            kind,
            MainContentHitKind::SettingsAction(SettingsAction::MinimumReplanDifficulty)
        )
    });
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        replan.area.x,
        replan.area.y,
    ));
    assert!(matches!(
        app.settings.popover,
        Some(SettingsPopover::MinimumDifficulty {
            action: SettingsAction::MinimumReplanDifficulty,
            selected: 4
        })
    ));

    app.handle_settings_key(key(KeyCode::Down));
    assert!(matches!(
        app.settings.popover,
        Some(SettingsPopover::MinimumDifficulty {
            action: SettingsAction::MinimumReplanDifficulty,
            selected: 0
        })
    ));
    {
        let _guard = super::super::guarded_fs::forbid_io();
        for _ in 0..2 {
            let buffer = render_to_buffer(&mut app, 140, 46);
            let row = main_hit(&app, |kind| {
                matches!(
                    kind,
                    MainContentHitKind::SettingsAction(SettingsAction::MinimumReplanDifficulty)
                )
            });
            let line = buffer_row_text(&buffer, row.area.y, row.area.x, row.area.width);
            assert!(line.contains("[Disabled ▾]  Skips Replan."), "{line}");
            assert!(buffer_to_text(&buffer).contains("Minimum replan difficulty"));
        }
    }
    app.handle_settings_key(key(KeyCode::Esc));
    assert!(app.settings.popover.is_none());
    assert_eq!(fs::read_to_string(&path).unwrap(), initial);
    assert_eq!(
        app.forgra_config.replan.minimum_difficulty,
        RefactorMinimum::Disabled
    );

    app.handle_settings_key(key(KeyCode::Char(' ')));
    render_to_text(&mut app, 140, 46);
    assert!(app.settings.popover.is_some());
    let panel = app.layout.preference_panels[0];
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        panel.x + 1,
        panel.y + panel.height + 1,
    ));
    assert!(app.settings.popover.is_none());
    assert_eq!(fs::read_to_string(&path).unwrap(), initial);
    assert_eq!(
        app.forgra_config.replan.minimum_difficulty,
        RefactorMinimum::Disabled
    );

    app.handle_settings_key(key(KeyCode::Enter));
    app.handle_settings_key(key(KeyCode::Up));
    assert!(matches!(
        app.settings.popover,
        Some(SettingsPopover::MinimumDifficulty { selected: 3, .. })
    ));
    app.handle_settings_key(key(KeyCode::Down));
    assert!(matches!(
        app.settings.popover,
        Some(SettingsPopover::MinimumDifficulty { selected: 4, .. })
    ));
    app.handle_settings_key(key(KeyCode::Down));
    assert!(matches!(
        app.settings.popover,
        Some(SettingsPopover::MinimumDifficulty { selected: 0, .. })
    ));
    app.handle_settings_key(key(KeyCode::Tab));
    assert!(matches!(
        app.settings.popover,
        Some(SettingsPopover::MinimumDifficulty { selected: 1, .. })
    ));
    app.handle_settings_key(key(KeyCode::BackTab));
    assert!(matches!(
        app.settings.popover,
        Some(SettingsPopover::MinimumDifficulty { selected: 0, .. })
    ));
    app.handle_settings_key(key(KeyCode::Enter));
    assert!(app.settings.popover.is_none());
    assert_eq!(
        app.forgra_config.replan.minimum_difficulty,
        RefactorMinimum::Low
    );
    assert_eq!(
        load_validated_forgra_config(&root)
            .unwrap()
            .replan
            .minimum_difficulty,
        RefactorMinimum::Low
    );
    assert_eq!(
        load_validated_forgra_config(&root)
            .unwrap()
            .refactor
            .minimum_difficulty,
        RefactorMinimum::High
    );
    assert!(app.project_refresh_pending.as_ref().unwrap().invalidated);
    assert_eq!(
        test_app(root.clone())
            .forgra_config
            .replan
            .minimum_difficulty,
        RefactorMinimum::Low
    );

    render_to_text(&mut app, 140, 46);
    let refactor = main_hit(&app, |kind| {
        matches!(
            kind,
            MainContentHitKind::SettingsAction(SettingsAction::MinimumRefactorDifficulty)
        )
    });
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        refactor.area.x,
        refactor.area.y,
    ));
    assert!(matches!(
        app.settings.popover,
        Some(SettingsPopover::MinimumDifficulty {
            action: SettingsAction::MinimumRefactorDifficulty,
            selected: 2
        })
    ));
    render_to_text(&mut app, 140, 46);
    let medium = popover_hit(&app, |kind| {
        matches!(kind, PopoverHitKind::MinimumDifficultyOption(1))
    });
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        medium.area.x,
        medium.area.y,
    ));
    assert!(app.settings.popover.is_none());
    assert_eq!(
        load_validated_forgra_config(&root)
            .unwrap()
            .refactor
            .minimum_difficulty,
        RefactorMinimum::Medium
    );
    assert_eq!(
        app.forgra_config.refactor.minimum_difficulty,
        RefactorMinimum::Medium
    );
    assert_eq!(
        app.forgra_config.replan.minimum_difficulty,
        RefactorMinimum::Low
    );

    // Auto-subtask picker: mouse open, browsing keeps the saved value, Esc
    // and an outside click cancel without writing, keyboard wraps, mouse
    // selection persists only the subtasks threshold.
    let before_subtasks = fs::read_to_string(&path).unwrap();
    render_to_text(&mut app, 140, 46);
    let subtasks = main_hit(&app, |kind| {
        matches!(
            kind,
            MainContentHitKind::SettingsAction(SettingsAction::MinimumAutoSubtaskDifficulty)
        )
    });
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        subtasks.area.x,
        subtasks.area.y,
    ));
    assert!(matches!(
        app.settings.popover,
        Some(SettingsPopover::MinimumDifficulty {
            action: SettingsAction::MinimumAutoSubtaskDifficulty,
            selected: 3
        })
    ));
    app.handle_settings_key(key(KeyCode::Down));
    assert!(matches!(
        app.settings.popover,
        Some(SettingsPopover::MinimumDifficulty {
            action: SettingsAction::MinimumAutoSubtaskDifficulty,
            selected: 4
        })
    ));
    {
        let _guard = super::super::guarded_fs::forbid_io();
        for _ in 0..2 {
            let buffer = render_to_buffer(&mut app, 200, 46);
            let row = main_hit(&app, |kind| {
                matches!(
                    kind,
                    MainContentHitKind::SettingsAction(
                        SettingsAction::MinimumAutoSubtaskDifficulty
                    )
                )
            });
            let line = buffer_row_text(&buffer, row.area.y, row.area.x, row.area.width);
            assert!(
                line.contains("[9+ ▾]  Automatically runs subtasks only on 9+ Auto Plans."),
                "{line}"
            );
            assert!(buffer_to_text(&buffer).contains("Minimum auto-subtask difficulty"));
        }
    }
    assert_eq!(
        app.forgra_config.subtasks.minimum_difficulty,
        RefactorMinimum::XHigh
    );
    app.handle_settings_key(key(KeyCode::Esc));
    assert!(app.settings.popover.is_none());
    assert_eq!(fs::read_to_string(&path).unwrap(), before_subtasks);
    assert_eq!(
        app.forgra_config.subtasks.minimum_difficulty,
        RefactorMinimum::XHigh
    );

    app.handle_settings_key(key(KeyCode::Char(' ')));
    render_to_text(&mut app, 140, 46);
    assert!(app.settings.popover.is_some());
    let panel = app.layout.preference_panels[0];
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        panel.x + 1,
        panel.y + panel.height + 1,
    ));
    assert!(app.settings.popover.is_none());
    assert_eq!(fs::read_to_string(&path).unwrap(), before_subtasks);

    app.handle_settings_key(key(KeyCode::Enter));
    for _ in 0..4 {
        app.handle_settings_key(key(KeyCode::Up));
    }
    assert!(matches!(
        app.settings.popover,
        Some(SettingsPopover::MinimumDifficulty { selected: 4, .. })
    ));
    app.handle_settings_key(key(KeyCode::Down));
    assert!(matches!(
        app.settings.popover,
        Some(SettingsPopover::MinimumDifficulty { selected: 0, .. })
    ));
    app.handle_settings_key(key(KeyCode::Tab));
    assert!(matches!(
        app.settings.popover,
        Some(SettingsPopover::MinimumDifficulty { selected: 1, .. })
    ));
    app.handle_settings_key(key(KeyCode::BackTab));
    assert!(matches!(
        app.settings.popover,
        Some(SettingsPopover::MinimumDifficulty { selected: 0, .. })
    ));
    app.project_refresh_pending.as_mut().unwrap().invalidated = false;
    app.handle_settings_key(key(KeyCode::Enter));
    assert!(app.settings.popover.is_none());
    assert_eq!(
        app.forgra_config.subtasks.minimum_difficulty,
        RefactorMinimum::Low
    );
    assert_eq!(
        load_validated_forgra_config(&root)
            .unwrap()
            .subtasks
            .minimum_difficulty,
        RefactorMinimum::Low
    );
    assert_eq!(
        load_validated_forgra_config(&root)
            .unwrap()
            .replan
            .minimum_difficulty,
        RefactorMinimum::Low
    );
    assert_eq!(
        load_validated_forgra_config(&root)
            .unwrap()
            .refactor
            .minimum_difficulty,
        RefactorMinimum::Medium
    );
    assert!(app.project_refresh_pending.as_ref().unwrap().invalidated);

    render_to_text(&mut app, 140, 46);
    let subtasks = main_hit(&app, |kind| {
        matches!(
            kind,
            MainContentHitKind::SettingsAction(SettingsAction::MinimumAutoSubtaskDifficulty)
        )
    });
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        subtasks.area.x,
        subtasks.area.y,
    ));
    assert!(matches!(
        app.settings.popover,
        Some(SettingsPopover::MinimumDifficulty {
            action: SettingsAction::MinimumAutoSubtaskDifficulty,
            selected: 0
        })
    ));
    render_to_text(&mut app, 140, 46);
    let xhigh = popover_hit(&app, |kind| {
        matches!(kind, PopoverHitKind::MinimumDifficultyOption(3))
    });
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        xhigh.area.x,
        xhigh.area.y,
    ));
    assert!(app.settings.popover.is_none());
    assert_eq!(
        load_validated_forgra_config(&root)
            .unwrap()
            .subtasks
            .minimum_difficulty,
        RefactorMinimum::XHigh
    );
    assert_eq!(
        app.forgra_config.subtasks.minimum_difficulty,
        RefactorMinimum::XHigh
    );
    assert_eq!(
        test_app(root).forgra_config.subtasks.minimum_difficulty,
        RefactorMinimum::XHigh
    );
}

/// Drive the workflow-difficulty pickers the way
/// `workflow_difficulty_settings_picker_keyboard_mouse_cancel_and_persistence`
/// does, as a reusable fixture for end-to-end scenarios: start from the
/// default minimums (Disabled for Replan, xHigh for automatic subtasks),
/// confirm Low for Replan and for automatic subtasks, and prove the saved
/// `.forgra/config.json` plus a freshly opened owning TUI both carry Low
/// while the Refactor minimum stays High and Review stays enabled.
pub(crate) fn save_low_automatic_split_thresholds(root: &Utf8Path) {
    use crate::harness_config::{RefactorMinimum, load_validated_forgra_config};

    let mut app = test_app(root.to_owned());
    assert!(app.owns_workspace());
    assert_eq!(
        app.forgra_config.subtasks.minimum_difficulty,
        RefactorMinimum::XHigh
    );
    assert_eq!(
        app.forgra_config.replan.minimum_difficulty,
        RefactorMinimum::Disabled
    );
    assert_eq!(
        app.forgra_config.refactor.minimum_difficulty,
        RefactorMinimum::High
    );
    app.open_core_tab(MainView::Settings);
    let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
    let confirm_low = |app: &mut TuiApp, action: SettingsAction, expected_selected: usize| {
        render_to_text(app, 140, 46);
        let row = main_hit(
            app,
            |kind| matches!(kind, MainContentHitKind::SettingsAction(a) if *a == action),
        );
        app.handle_mouse_event(mouse(
            MouseEventKind::Down(MouseButton::Left),
            row.area.x,
            row.area.y,
        ));
        assert!(
            matches!(
                app.settings.popover,
                Some(SettingsPopover::MinimumDifficulty { action: a, selected }) if a == action && selected == expected_selected
            ),
            "expected the {action:?} picker at its default"
        );
        // Up wraps to Disabled (index 4), then Down reaches Low (index 0).
        for _ in 0..expected_selected + 1 {
            app.handle_settings_key(key(KeyCode::Up));
        }
        app.handle_settings_key(key(KeyCode::Down));
        app.handle_settings_key(key(KeyCode::Tab));
        app.handle_settings_key(key(KeyCode::BackTab));
        app.handle_settings_key(key(KeyCode::Enter));
        assert!(app.settings.popover.is_none());
    };
    confirm_low(&mut app, SettingsAction::MinimumReplanDifficulty, 4);
    confirm_low(&mut app, SettingsAction::MinimumAutoSubtaskDifficulty, 3);
    drop(app);

    let saved = load_validated_forgra_config(root).unwrap();
    assert_eq!(saved.replan.minimum_difficulty, RefactorMinimum::Low);
    assert_eq!(saved.subtasks.minimum_difficulty, RefactorMinimum::Low);
    assert_eq!(saved.refactor.minimum_difficulty, RefactorMinimum::High);
    assert_ne!(
        saved.review.minimum_impact,
        crate::workflows::types::ReviewMinimum::Disabled
    );
    let fresh = test_app(root.to_owned());
    assert!(fresh.owns_workspace());
    assert_eq!(
        fresh.forgra_config.replan.minimum_difficulty,
        RefactorMinimum::Low
    );
    assert_eq!(
        fresh.forgra_config.subtasks.minimum_difficulty,
        RefactorMinimum::Low
    );
    assert_eq!(
        fresh.forgra_config.refactor.minimum_difficulty,
        RefactorMinimum::High
    );
}

#[test]
fn difficulty_settings_low_automatic_split_thresholds_persist_for_fresh_tui() {
    let (_temp, root) = temp_root();
    save_low_automatic_split_thresholds(&root);
}

#[test]
fn workflow_difficulty_settings_save_failure_and_passive_writes_preserve_values() {
    use crate::harness_config::RefactorMinimum;

    let (_temp, root) = temp_root();
    write_forgra_config(
        &root,
        r#"{"replan":{"minimum_difficulty":"low"},"subtasks":{"minimum_difficulty":"medium"},"refactor":{"minimum_difficulty":"xhigh"}}"#,
    );
    let owner = test_app(root.clone());
    assert!(owner.owns_workspace());
    let mut passive = test_app(root.clone());
    assert!(!passive.owns_workspace());
    passive.open_core_tab(MainView::Settings);
    let path = forgra_config_path(&root);
    let before = fs::read_to_string(&path).unwrap();
    passive.error_message = None;
    passive.settings.popover = Some(SettingsPopover::MinimumDifficulty {
        action: SettingsAction::MinimumReplanDifficulty,
        selected: 4,
    });
    passive.handle_settings_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert_passive_error(&passive);
    assert_eq!(
        passive.forgra_config.replan.minimum_difficulty,
        RefactorMinimum::Low
    );
    assert_eq!(fs::read_to_string(&path).unwrap(), before);
    passive.error_message = None;
    passive.settings.popover = Some(SettingsPopover::MinimumDifficulty {
        action: SettingsAction::MinimumAutoSubtaskDifficulty,
        selected: 4,
    });
    passive.handle_settings_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert_passive_error(&passive);
    assert_eq!(
        passive.forgra_config.subtasks.minimum_difficulty,
        RefactorMinimum::Medium
    );
    assert_eq!(fs::read_to_string(&path).unwrap(), before);
    drop(passive);
    drop(owner);

    let mut app = test_app(root.clone());
    app.open_core_tab(MainView::Settings);
    write_forgra_config(&root, "{");
    let malformed = fs::read_to_string(&path).unwrap();
    for (action, expected, message) in [
        (
            SettingsAction::MinimumReplanDifficulty,
            RefactorMinimum::Low,
            "Saving replan difficulty failed",
        ),
        (
            SettingsAction::MinimumAutoSubtaskDifficulty,
            RefactorMinimum::Medium,
            "Saving subtasks difficulty failed",
        ),
        (
            SettingsAction::MinimumRefactorDifficulty,
            RefactorMinimum::XHigh,
            "Saving refactor difficulty failed",
        ),
    ] {
        app.error_message = None;
        app.settings.selection = SettingsSelection::Action(action);
        app.handle_settings_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(matches!(
            app.settings.popover,
            Some(SettingsPopover::MinimumDifficulty { .. })
        ));
        app.handle_settings_key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE));
        app.handle_settings_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(app.settings.popover.is_none());
        let error = app.error_message.as_deref().unwrap_or_default();
        assert!(error.contains(message), "{error}");
        match action {
            SettingsAction::MinimumReplanDifficulty => {
                assert_eq!(app.forgra_config.replan.minimum_difficulty, expected)
            }
            SettingsAction::MinimumAutoSubtaskDifficulty => {
                assert_eq!(app.forgra_config.subtasks.minimum_difficulty, expected)
            }
            SettingsAction::MinimumRefactorDifficulty => {
                assert_eq!(app.forgra_config.refactor.minimum_difficulty, expected)
            }
            _ => unreachable!(),
        }
        assert_eq!(fs::read_to_string(&path).unwrap(), malformed);
    }
}

#[test]
fn workflow_difficulty_picker_anchor_tracks_scrolling_resize_and_split_panes() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    render_to_text(&mut app, 200, 80);
    app.split_active_pane_right();
    app.open_core_tab(MainView::Settings);
    for action in [
        SettingsAction::MinimumReplanDifficulty,
        SettingsAction::MinimumAutoSubtaskDifficulty,
        SettingsAction::MinimumRefactorDifficulty,
    ] {
        app.settings.selection = SettingsSelection::Action(action);
        app.handle_settings_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        {
            let _guard = super::super::guarded_fs::forbid_io();
            for (width, height) in [(200, 80), (160, 32), (200, 20), (200, 80)] {
                for _ in 0..2 {
                    let buffer = render_to_buffer(&mut app, width, height);
                    let row = main_hit(&app, |kind| {
                        matches!(
                            kind,
                            MainContentHitKind::SettingsAction(a) if *a == action
                        )
                    });
                    assert_eq!(row.pane_id, app.active_pane_id);
                    assert!(row.area.x >= width / 2);
                    let line = buffer_row_text(&buffer, row.area.y, row.area.x, row.area.width);
                    let column = line.chars().position(|c| c == '[').unwrap() as u16;
                    let low = popover_hit(&app, |kind| {
                        matches!(kind, PopoverHitKind::MinimumDifficultyOption(0))
                    });
                    let popup_width = low.area.width.saturating_add(2);
                    let anchor_x = row.area.x + column;
                    let expected_x = anchor_x.min(width.saturating_sub(popup_width));
                    assert_eq!(low.area.x, expected_x + 1);
                    assert!(
                        low.area.y == row.area.y + 2 || low.area.y + 6 == row.area.y,
                        "unexpected popover row {} for anchor {}",
                        low.area.y,
                        row.area.y
                    );
                }
            }
        }
        app.handle_settings_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(app.settings.popover.is_none());
    }
}

#[test]
fn disabled_review_settings_gray_effort_preserves_choice_and_skips_navigation() {
    let (_temp, root) = temp_root();
    write_forgra_config(
        &root,
        r#"{"review":{"rework_effort":"always_higher","max_auto_reworks":3}}"#,
    );
    let mut app = test_app(root.clone());
    app.open_core_tab(MainView::Settings);
    app.settings.selection = SettingsSelection::Action(SettingsAction::MinimumReviewImpact);
    for code in [KeyCode::Enter, KeyCode::Down, KeyCode::Down, KeyCode::Enter] {
        app.handle_settings_key(KeyEvent::new(code, KeyModifiers::NONE));
    }
    let config = crate::harness_config::load_validated_forgra_config(&root).unwrap();
    assert_eq!(config.review.max_auto_reworks.count(), 3);
    assert_eq!(config.review.minimum_impact, ReviewMinimum::Disabled);
    assert_eq!(
        config.review.rework_effort,
        Some(crate::harness_config::ReviewReworkEffort::AlwaysHigher)
    );
    assert_eq!(
        app.forgra_config.review.minimum_impact,
        ReviewMinimum::Disabled
    );
    assert_eq!(
        app.forgra_config.review.rework_effort,
        Some(crate::harness_config::ReviewReworkEffort::AlwaysHigher)
    );
    {
        let _guard = super::super::guarded_fs::forbid_io();
        for _ in 0..2 {
            let buffer = render_to_buffer(&mut app, 140, 42);
            let text = buffer_to_text(&buffer);
            assert!(text.contains("Disabled"), "{text}");
            assert!(text.contains("Tests proceed directly to Git."), "{text}");
            assert!(text.contains("Always higher"), "{text}");
            assert!(!app.layout.main_content_hits.iter().any(|hit| matches!(
                hit.kind,
                MainContentHitKind::SettingsAction(
                    SettingsAction::ReviewEffort | SettingsAction::AutoReviewReworks
                )
            )));
            let (value_x, value_y) = text_position(&buffer, "Always higher").unwrap();
            assert_eq!(buffer[(value_x, value_y)].fg, app.palette.muted);
        }
    }
    app.handle_settings_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
    assert_eq!(
        app.settings.selection,
        SettingsSelection::Action(SettingsAction::ModelImages)
    );
    app.handle_settings_key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE));
    assert_eq!(
        app.settings.selection,
        SettingsSelection::Action(SettingsAction::MinimumReviewImpact)
    );
    let row = row_containing(&render_to_buffer(&mut app, 140, 42), "Review rework effort").unwrap();
    let panel = app.layout.preference_panels[0];
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        panel.x + 4,
        row,
    ));
    assert!(app.settings.popover.is_none());
    app.settings.selection = SettingsSelection::Action(SettingsAction::ReviewEffort);
    app.handle_settings_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert!(app.settings.popover.is_none());
}

#[test]
fn settings_opencode_full_access_requires_trust_and_reselecting_grants_it() {
    let (_temp, root) = temp_root();
    init_git_repo(&root);
    write_forgra_config(
        &root,
        r#"{
            "harness_profiles": {
                "danger": {
                    "harness": "opencode",
                    "model": "opencode/deepseek-v4.1-flash-free",
                    "approval_policy": "full_access"
                }
            },
            "roles": { "plan": "danger" }
        }"#,
    );
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    app.open_core_tab(MainView::Settings);

    let text = render_to_text(&mut app, 120, 44);
    assert!(text.contains("OpenCode"), "{text}");
    assert!(text.contains("Full Access (ignored)"), "{text}");

    app.settings.selection = SettingsSelection::Role(
        settings_roles()
            .iter()
            .position(|info| info.role == HarnessRole::WorkflowPlan)
            .unwrap(),
    );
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
    let evaluation = crate::opencode_trust::evaluate_opencode_trust(&root, &config).unwrap();
    assert!(evaluation.repository_trusted);
    assert!(!evaluation.has_untrusted_full_access());
    let trust_path = crate::opencode_trust::trust_path_for_repo(&root).unwrap();
    let trust: serde_json::Value = serde_json::from_slice(&fs::read(&trust_path).unwrap()).unwrap();
    assert_eq!(trust["full_access"], true);
    assert!(trust["full_access_profiles"]["danger"].is_string());
}

#[test]
fn opencode_go_settings_picker_and_table_shorten_labels_and_preserve_full_ids() {
    let (_temp, root) = temp_root();
    write_forgra_config(
        &root,
        r#"{
            "harness_profiles": {
                "luna": { "harness": "opencode", "model": "opencode-go/gpt-6-luna" },
                "glm": { "harness": "opencode", "model": "opencode-go/glm-5.4" }
            },
            "roles": { "git": "luna", "ask": "glm" }
        }"#,
    );
    let mut app = test_app(root.clone());
    app.model_catalog
        .harnesses
        .insert(HarnessKind::OpenCode, opencode_go_test_catalog_entry());
    app.open_core_tab(MainView::Settings);
    {
        let _guard = super::super::guarded_fs::forbid_io();
        for _ in 0..2 {
            let text = render_to_text(&mut app, 220, 44);
            assert!(text.contains("gpt-6-luna"), "{text}");
            assert!(text.contains("glm-5.4"), "{text}");
            assert!(!text.contains("opencode-go/"), "{text}");
        }
    }
    let role = settings_roles()
        .iter()
        .position(|info| info.role == HarnessRole::Git)
        .unwrap();
    app.settings.selection = SettingsSelection::Role(role);
    app.settings.selected_column = SettingsColumn::Model;
    app.open_settings_popover_for_column();
    {
        let _guard = super::super::guarded_fs::forbid_io();
        let picker = render_to_text(&mut app, 220, 44);
        assert!(picker.contains("gpt-6-luna"), "{picker}");
        assert!(picker.contains("claude-haiku-5-5"), "{picker}");
        assert!(!picker.contains("opencode-go/"), "{picker}");
    }
    let full_search = app.settings_model_entries_for_query(HarnessRole::Git, "opencode-go/claude");
    assert_eq!(
        full_search
            .iter()
            .map(|entry| entry.value.as_str())
            .collect::<Vec<_>>(),
        ["opencode-go/claude-haiku-5-5"]
    );
    let short_search = app.settings_model_entries_for_query(HarnessRole::Git, "haiku-5-5");
    assert_eq!(
        short_search
            .iter()
            .map(|entry| entry.value.as_str())
            .collect::<Vec<_>>(),
        ["opencode-go/claude-haiku-5-5"]
    );
    app.settings.popover = Some(SettingsPopover::Model {
        value: "haiku".to_owned(),
        selected_entry: None,
    });
    {
        let _guard = super::super::guarded_fs::forbid_io();
        for ch in "-5-5".chars() {
            app.handle_settings_popover_key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE));
        }
        let picker = render_to_text(&mut app, 220, 44);
        assert!(picker.contains("claude-haiku-5-5"), "{picker}");
    }
    app.handle_settings_popover_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
    app.handle_settings_popover_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    let saved: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(forgra_config_path(&root)).unwrap()).unwrap();
    assert_eq!(
        saved["harness_profiles"]["luna"]["model"],
        "opencode-go/claude-haiku-5-5"
    );
    let text = render_to_text(&mut app, 220, 44);
    assert!(text.contains("claude-haiku-5-5"), "{text}");
    assert!(!text.contains("opencode-go/"), "{text}");
}

#[test]
fn opencode_go_settings_table_disambiguates_colliding_model_ids() {
    let (_temp, root) = temp_root();
    write_forgra_config(
        &root,
        r#"{
            "harness_profiles": {
                "luna": { "harness": "opencode", "model": "opencode-go/glm-5.4" },
                "plain": { "harness": "opencode", "model": "glm-5.4" }
            },
            "roles": { "git": "luna", "ask": "plain" }
        }"#,
    );
    let mut app = test_app(root);
    app.model_catalog
        .harnesses
        .insert(HarnessKind::OpenCode, opencode_go_test_catalog_entry());
    app.open_core_tab(MainView::Settings);
    let _guard = super::super::guarded_fs::forbid_io();
    for _ in 0..2 {
        let text = render_to_text(&mut app, 220, 44);
        assert!(
            text.lines()
                .any(|line| line.contains("git") && line.contains("opencode-go/glm-5.4")),
            "{text}"
        );
        assert!(
            text.lines().any(|line| line.contains("ask")
                && line.contains("glm-5.4")
                && !line.contains("opencode-go/")),
            "{text}"
        );
    }
}

#[test]
fn opencode_settings_remember_roles_and_reset_shared_blank_profile() {
    use crate::harness_config::DEFAULT_OPENCODE_MODEL;
    let (_temp, root) = temp_root();
    write_forgra_config(
        &root,
        r#"{
        "harness_profiles":{"shared":{"harness":"opencode","effort":"high"}},
        "roles":{"git":"shared","plan":"shared"}
    }"#,
    );
    let select = |app: &mut TuiApp, harness| {
        app.settings.selection = SettingsSelection::Role(
            settings_roles()
                .iter()
                .position(|i| i.role == HarnessRole::Git)
                .unwrap(),
        );
        let selected = app
            .harness_picker_entries(app.effective_role_profile(HarnessRole::Git).harness)
            .iter()
            .position(|h| *h == harness)
            .unwrap();
        app.settings.popover = Some(SettingsPopover::Harness { selected });
        app.handle_settings_popover_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    };
    let model = |app: &mut TuiApp, value: &str| {
        app.settings.popover = Some(SettingsPopover::Model {
            value: value.into(),
            selected_entry: None,
        });
        app.handle_settings_popover_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    };
    let mut app = test_app(root.clone());
    select(&mut app, HarnessKind::OpenCode);
    let git = app.effective_role_profile(HarnessRole::Git);
    assert_eq!(git.model.as_deref(), Some(DEFAULT_OPENCODE_MODEL));
    assert_eq!(git.effort.as_deref(), Some("high"));
    assert_eq!(
        app.effective_role_profile(HarnessRole::WorkflowPlan)
            .model
            .as_deref(),
        Some(DEFAULT_OPENCODE_MODEL)
    );
    model(&mut app, "custom/model");
    select(&mut app, HarnessKind::Codex);
    drop(app);
    let mut app = test_app(root);
    select(&mut app, HarnessKind::OpenCode);
    let git = app.effective_role_profile(HarnessRole::Git);
    assert_eq!(git.model.as_deref(), Some("custom/model"));
    assert_eq!(git.effort, None);
    model(&mut app, DEFAULT_OPENCODE_MODEL);
    assert_eq!(app.effective_role_profile(HarnessRole::Git).effort, None);
    model(&mut app, "");
    assert_eq!(
        app.effective_role_profile(HarnessRole::Git)
            .effort
            .as_deref(),
        Some("high")
    );
}

#[test]
fn settings_label_definition_editor_validates_and_persists() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    app.open_core_tab(MainView::Settings);
    app.settings.selection = SettingsSelection::Action(SettingsAction::LabelDefinitions);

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

    let buffer = render_to_buffer(&mut app, 180, 54);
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
    assert_eq!(
        app.settings.selection,
        SettingsSelection::Action(SettingsAction::LabelDefinitions)
    );
}

#[test]
fn settings_selected_label_definitions_keep_swatch_colors_and_selection_background() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.open_core_tab(MainView::Settings);
    app.settings.selection = SettingsSelection::Action(SettingsAction::LabelDefinitions);
    app.label_definitions = vec![
        crate::labels::ConfiguredLabel {
            name: "bug".to_owned(),
            color: Color::Red,
        },
        crate::labels::ConfiguredLabel {
            name: "feature".to_owned(),
            color: Color::Rgb(12, 34, 56),
        },
    ];

    let (buffer, area, row) = settings_label_definitions_row(&mut app, 140, 40);
    assert_eq!(settings_preference_bracket_value(&row), "■ bug  ■ feature");
    let open_x = (area.x..area.right())
        .find(|&x| buffer[(x, area.y)].symbol() == "[")
        .expect("opening bracket");
    let close_x = (area.x..area.right())
        .find(|&x| buffer[(x, area.y)].symbol() == "]")
        .expect("closing bracket");
    let mut square_colors = Vec::new();
    for x in open_x..=close_x {
        let cell = &buffer[(x, area.y)];
        assert_eq!(
            cell.bg,
            app.palette.selection_bg,
            "x={x} symbol={:?}",
            cell.symbol()
        );
        if cell.symbol() == "■" {
            square_colors.push(cell.fg);
        } else {
            assert_eq!(
                cell.fg,
                app.palette.selection_fg,
                "x={x} symbol={:?}",
                cell.symbol()
            );
        }
    }
    assert_eq!(square_colors, vec![Color::Red, Color::Rgb(12, 34, 56)]);
}

#[test]
fn settings_label_definitions_empty_summary_renders_none() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.label_definitions.clear();
    app.open_core_tab(MainView::Settings);

    let (_buffer, _area, row) = settings_label_definitions_row(&mut app, 140, 54);

    assert_eq!(settings_preference_bracket_value(&row), "none");
    assert!(!row.contains('■'), "{row}");
}

#[test]
fn settings_label_definitions_overflow_keeps_complete_entries_and_ellipsis() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.open_core_tab(MainView::Settings);
    app.settings.selection = SettingsSelection::Action(SettingsAction::LabelDefinitions);
    app.label_definitions = [
        ("alpha", Color::Red),
        ("beta", Color::Green),
        ("gamma", Color::Blue),
        ("delta", Color::Yellow),
        ("epsilon", Color::Magenta),
    ]
    .into_iter()
    .map(|(name, color)| crate::labels::ConfiguredLabel {
        name: name.to_owned(),
        color,
    })
    .collect();

    for width in [60, 44, 40, 34] {
        let (_buffer, _area, row) = settings_label_definitions_row(&mut app, width, 40);
        let value = settings_preference_bracket_value(&row);
        assert!(value.ends_with('…'), "width={width}: {value:?}");
        let complete = value.strip_suffix('…').unwrap();
        let entries = complete.split("  ").collect::<Vec<_>>();
        assert!(!entries.is_empty(), "width={width}: {value:?}");
        assert!(
            entries.len() < app.label_definitions.len(),
            "width={width}: {value:?}"
        );
        for (entry, definition) in entries.iter().zip(&app.label_definitions) {
            assert_eq!(*entry, format!("■ {}", definition.name));
        }
        assert_eq!(
            value.matches('■').count(),
            entries.len(),
            "width={width}: {value:?}"
        );
        assert!(!value.contains('='), "width={width}: {value:?}");
    }
}

#[test]
fn settings_label_definitions_extremely_narrow_keeps_square_and_truncates_first_name() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.open_core_tab(MainView::Settings);
    app.settings.selection = SettingsSelection::Action(SettingsAction::LabelDefinitions);
    app.label_definitions = vec![
        crate::labels::ConfiguredLabel {
            name: "界面界面界面".to_owned(),
            color: Color::Red,
        },
        crate::labels::ConfiguredLabel {
            name: "next".to_owned(),
            color: Color::Blue,
        },
    ];

    let (_buffer, _area, row) = settings_label_definitions_row(&mut app, 24, 40);
    let value = settings_preference_bracket_value(&row);

    assert!(value.starts_with("■ "), "{value:?}");
    assert!(value.ends_with('…'), "{value:?}");
    assert!(value.contains('界'), "{value:?}");
    assert!(!value.contains("界面界面界面"), "{value:?}");
    assert_eq!(value.matches('■').count(), 1, "{value:?}");
    assert!(!value.contains("next"), "{value:?}");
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

    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    app.open_core_tab(MainView::Settings);

    app.handle_settings_key(KeyEvent::new(KeyCode::Char('h'), KeyModifiers::NONE));
    app.settings.github_index = 3;
    app.handle_settings_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert!(matches!(
        app.settings.popover,
        Some(SettingsPopover::GitHubText {
            field: GitHubSettingsField::Repo,
            ..
        })
    ));
    let (app_tx, _app_rx) = mpsc::unbounded_channel();
    let (log_tx, _log_rx) = mpsc::unbounded_channel();
    for code in "owner/repoq"
        .chars()
        .map(KeyCode::Char)
        .chain([KeyCode::Backspace, KeyCode::Enter])
    {
        let key = KeyEvent::new(code, KeyModifiers::NONE);
        assert!(!app.handle_key(key, &app_tx, &log_tx).unwrap());
        assert!(app.pending_quit.is_none());
    }

    app.settings.github_index = 6;
    app.handle_settings_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    set_github_edit(&mut app, "ready to start");
    app.handle_settings_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));

    app.settings.github_index = 7;
    app.handle_settings_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    app.handle_settings_key(KeyEvent::new(KeyCode::Home, KeyModifiers::NONE));
    for _ in 0..app.workflows.iter().position(|w| w.id == "ask").unwrap() {
        app.handle_settings_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
    }
    app.handle_settings_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));

    app.settings.github_index = 8;
    app.handle_settings_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    set_github_edit(&mut app, "triage, help wanted, triage");
    app.handle_settings_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));

    app.settings.github_index = 2;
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
fn settings_github_navigation_and_picker_persistence() {
    let (_temp, root) = temp_root();
    write_tui_config(
        &root,
        r#"{"connectors":{"trackers":{"github":{"enabled":false,"provider":"github","default_workflow_id":"private_id"}}}}"#,
    );
    let mut app = test_app(root.clone());
    app.open_core_tab(MainView::Settings);
    let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
    app.handle_settings_key(key(KeyCode::Down));
    let general = app.settings.selection;
    let override_delivery = app.effective_workflow_git_delivery("ask");
    assert!(app.update_workflow_git_delivery("ask", |_| {}));
    render_to_text(&mut app, 160, 42);
    let tab = app
        .layout
        .prompt_hits
        .iter()
        .find(|hit| hit.kind == PromptHitKind::Page(SettingsPage::GitHub))
        .unwrap()
        .area;
    app.handle_mouse_event(mouse(MouseEventKind::Down(MouseButton::Left), tab.x, tab.y));
    let text = render_to_text(&mut app, 160, 42);
    let mut rest = text.as_str();
    for label in [
        "Delivery defaults",
        "Destination",
        "Push current branch",
        "PR base branch",
        "GitHub issues",
        "Repository",
        "GitHub integration",
        "Sync all trackers now",
        "Issue automation",
        "Auto-start label",
        "Default workflow",
        "Labels for new issues",
    ] {
        rest = rest
            .split_once(label)
            .unwrap_or_else(|| panic!("{label} missing in {text}"))
            .1;
    }
    assert!(text.contains("[private_id ▾]"));
    app.handle_settings_key(key(KeyCode::Enter));
    assert!(matches!(
        app.settings.popover,
        Some(SettingsPopover::GitHubPicker { selected: 0, .. })
    ));
    app.handle_settings_key(key(KeyCode::Down));
    app.handle_settings_key(key(KeyCode::Esc));
    assert_eq!(app.github_settings.pr_mode, GitHubPrMode::DirectApply);
    app.handle_settings_key(key(KeyCode::Char(' ')));
    render_to_text(&mut app, 160, 42);
    let hit = popover_hit(&app, |kind| matches!(kind, PopoverHitKind::GitHubOption(1)));
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        hit.area.x,
        hit.area.y,
    ));
    assert_eq!(app.github_settings.pr_mode, GitHubPrMode::PullRequest);
    app.handle_settings_key(key(KeyCode::End));
    app.handle_settings_key(key(KeyCode::Up));
    app.handle_settings_key(key(KeyCode::Enter));
    app.handle_settings_key(key(KeyCode::Char('g')));
    app.handle_settings_key(key(KeyCode::Esc));
    assert_eq!(app.settings.page, SettingsPage::GitHub);
    app.handle_settings_key(key(KeyCode::Char('g')));
    assert_eq!(app.settings.selection, general);
    app.handle_settings_key(key(KeyCode::Char('h')));
    assert_eq!(app.settings.github_index, 7);
    drop(app);
    let restarted = test_app(root);
    assert_eq!(
        restarted.effective_workflow_git_delivery("ask"),
        override_delivery
    );
    assert_eq!(restarted.github_settings.default_workflow_id, "private_id");
    assert_eq!(restarted.github_settings.pr_mode, GitHubPrMode::PullRequest);
    let mut app = restarted;
    app.open_core_tab(MainView::Settings);
    app.handle_settings_key(key(KeyCode::Char('h')));
    app.handle_settings_key(key(KeyCode::Enter));
    assert!(matches!(
        app.settings.popover,
        Some(SettingsPopover::GitHubPicker { selected: 1, .. })
    ));
    app.handle_settings_key(key(KeyCode::Esc));
    app.handle_settings_key(key(KeyCode::End));
    app.handle_settings_key(key(KeyCode::Up));
    app.handle_settings_key(key(KeyCode::Enter));
    let text = render_to_text(&mut app, 160, 42);
    assert!(text.contains("Plan, Implement, Review"));
    let ask = app
        .workflows
        .iter()
        .position(|workflow| workflow.id == "ask")
        .unwrap();
    assert!(text.contains(&app.workflows[ask].description));
    let hit = popover_hit(
        &app,
        |kind| matches!(kind,PopoverHitKind::GitHubOption(index) if *index==ask),
    );
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        hit.area.x,
        hit.area.y,
    ));
    assert_eq!(app.github_settings.default_workflow_id, "ask");
}

#[test]
fn settings_github_short_help_wraps_and_scrolls() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.settings.page = SettingsPage::GitHub;
    app.settings.github_index = 2;
    app.github_settings.pr_base_branch = Some(format!("{}-release", "??".repeat(10)));
    let mut terminal = Terminal::new(TestBackend::new(32, 11)).unwrap();
    let mut render = |app: &mut TuiApp| {
        app.layout = UiLayout::default();
        terminal
            .draw(|frame| {
                app.render_settings(frame, frame.area(), 1, 1, true);
            })
            .unwrap();
        buffer_to_text(terminal.backend().buffer())
    };
    let guard = super::super::guarded_fs::forbid_io();
    let text = render(&mut app);
    assert!(
        text.contains("-release") && text.contains("repository default."),
        "{text}"
    );
    app.github_settings.pr_base_branch = Some("branch".repeat(80));
    assert!(render(&mut app).contains("PgUp/PgDn"));
    for _ in 0..20 {
        app.handle_settings_key(KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE));
    }
    let text = render(&mut app);
    assert!(text.contains("repository default."), "{text}");
    assert_eq!(app.settings.github_index, 2);
    app.handle_settings_key(KeyEvent::new(KeyCode::PageUp, KeyModifiers::NONE));
    assert!(!render(&mut app).contains("repository default."));
    app.handle_settings_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
    assert_eq!(app.settings.github_help_scroll, 0);
    drop(guard);
}

#[test]
fn settings_github_split_scroll_and_editor() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    app.open_core_tab(MainView::Settings);
    render_to_text(&mut app, 160, 42);
    app.split_active_pane_right();
    assert_eq!(app.pane_tree.leaf_count(), 2);
    let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
    let guard = super::super::guarded_fs::forbid_io();
    app.handle_settings_key(key(KeyCode::Char('h')));
    app.handle_settings_key(key(KeyCode::End));
    render_to_text(&mut app, 124, 24);
    assert!(app.settings.github_scroll > 0);
    let hit = main_hit(&app, |k| matches!(k, MainContentHitKind::GitHubLabel(8)));
    app.handle_mouse_event(mouse(MouseEventKind::ScrollUp, hit.area.x, hit.area.y));
    assert_eq!(app.settings.github_index, 7);
    app.handle_settings_key(key(KeyCode::Home));
    app.handle_settings_key(key(KeyCode::Down));
    app.handle_settings_key(key(KeyCode::Down));
    app.handle_settings_key(key(KeyCode::Enter));
    for c in "ghp".chars() {
        app.handle_settings_key(key(KeyCode::Char(c)));
    }
    app.handle_settings_paste("開発開発開発開発開発開発開発");
    render_to_text(&mut app, 124, 24);
    drop(guard);
    app.handle_settings_key(key(KeyCode::Enter));
    let text = render_to_text(&mut app, 124, 42);
    assert!(
        text.contains("…]")
            && text
                .replace(' ', "")
                .contains("ghp開発開発開発開発開発開発開発"),
        "{text}"
    );
    write_tui_config(&root, "{");
    let before = app.github_settings.clone();
    app.settings.github_index = 4;
    app.handle_settings_key(key(KeyCode::Enter));
    assert!(app.error_message.is_some());
    assert_eq!(app.github_settings, before);
    assert_eq!(fs::read_to_string(tui_config_path(&root)).unwrap(), "{");
}

#[test]
fn settings_mouse_opens_github_text_rows() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.open_core_tab(MainView::Settings);
    app.handle_settings_key(KeyEvent::new(KeyCode::Char('h'), KeyModifiers::NONE));
    render_to_text(&mut app, 180, 36);
    let remote_hit = main_hit(&app, |kind| {
        matches!(
            kind,
            MainContentHitKind::SettingsAction(SettingsAction::GitRemotePushAfterTaskDelivery)
        )
    });
    let hit = main_hit(&app, |kind| {
        matches!(
            kind,
            MainContentHitKind::SettingsAction(SettingsAction::GitHubRepo)
        )
    });
    assert_eq!(hit.area.x, remote_hit.area.x);
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        hit.area.x - 3,
        hit.area.y,
    ));
    assert_eq!(app.settings.github_index, 3);
    assert!(app.settings.popover.is_none());
    assert!(hit.area.y > remote_hit.area.y);

    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        hit.area.x,
        hit.area.y,
    ));

    assert_eq!(app.settings.github_index, 3);
    assert!(matches!(
        app.settings.popover,
        Some(SettingsPopover::GitHubText {
            field: GitHubSettingsField::Repo,
            ..
        })
    ));
}

#[tokio::test(flavor = "current_thread")]
async fn settings_keyboard_github_sync_uses_async_dispatch() {
    let (_temp, root) = temp_root();
    write_tui_config(
        &root,
        r#"{
            "connectors": {
                "trackers": {
                    "github": {
                        "enabled": true,
                        "provider": "github",
                        "repo": { "owner": "owner", "name": "repo" }
                    }
                }
            }
        }"#,
    );
    let (mut app, app_tx, _log_tx) = test_app_with_channels(root);
    let (sync_tx, mut sync_rx) = mpsc::unbounded_channel();
    app.open_core_tab(MainView::Settings);
    app.handle_settings_key(KeyEvent::new(KeyCode::Char('h'), KeyModifiers::NONE));
    app.settings.github_index = 5;

    app.handle_settings_key_with_tx(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), &sync_tx);

    assert!(app.github_sync_pending);
    assert!(render_to_text(&mut app, 160, 40).contains("Syncing…"));
    assert!(!app.start_github_sync(&sync_tx));
    assert_eq!(app.settings.github_index, 5);
    let message = receive_tui_message(&mut sync_rx).await;
    assert!(matches!(
        message,
        TuiMessage::Backlog(TuiBacklogMessage::GitHubSync { .. })
    ));
    app.handle_tui_message(message);

    assert!(!app.github_sync_pending);
    assert!(
        app.status_message
            .as_deref()
            .is_some_and(|message| message.contains("tracker sync:"))
    );
    drop(app_tx);
}

#[tokio::test(flavor = "current_thread")]
async fn settings_sync_tracks_enabled_connectors_and_failure() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    app.open_core_tab(MainView::Settings);
    app.handle_settings_key(KeyEvent::new(KeyCode::Char('h'), KeyModifiers::NONE));
    let (tx, mut rx) = mpsc::unbounded_channel();
    assert!(render_to_text(&mut app, 160, 40).contains("No trackers enabled"));
    assert!(!app.start_github_sync(&tx));
    app.settings.github_index = 4;
    app.handle_settings_key(KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE));
    assert!(render_to_text(&mut app, 160, 40).contains("[Sync now]"));
    app.handle_settings_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert!(!app.has_enabled_trackers());
    drop(app);
    let tracker =
        json!({"enabled":true,"provider":"github","repo":{"owner":"owner","name":"repo"}});
    write_tui_config(
        &root,
        &json!({"connectors":{"trackers":{"first":tracker,"second":tracker}}}).to_string(),
    );
    let mut app = test_app(root.clone());
    assert!(app.start_github_sync(&tx));
    let message = receive_tui_message(&mut rx).await;
    let TuiMessage::Backlog(TuiBacklogMessage::GitHubSync { result: Ok(report) }) = &message else {
        panic!("expected sync report")
    };
    assert_eq!(report.reports.len(), 2);
    assert_eq!(report.totals().failed, 0);
    app.handle_tui_message(message);
    write_tui_config(&root, "{");
    assert!(app.start_github_sync(&tx));
    app.handle_tui_message(receive_tui_message(&mut rx).await);
    assert!(!app.github_sync_pending);
    assert!(app.github_sync_warning.is_some());
    assert!(
        app.error_message
            .as_deref()
            .unwrap()
            .contains("tracker sync failed")
    );
}

#[test]
fn settings_render_has_no_task_output_auto_open_hit_target() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.open_core_tab(MainView::Settings);
    render_to_text(&mut app, 140, 54);
    let actions = app
        .layout
        .main_content_hits
        .iter()
        .filter_map(|hit| match hit.kind {
            MainContentHitKind::SettingsAction(action) => Some(action),
            _ => None,
        })
        .collect::<Vec<_>>();

    assert_eq!(actions.first(), Some(&SettingsAction::MaxActiveTasks));
    assert_eq!(actions, preference_actions().collect::<Vec<_>>());
}

#[test]
fn malformed_git_settings_keep_remote_push_off() {
    let (_temp, root) = temp_root();
    let invalid = r#"{"git":{"remote_push_after_task_delivery":"yes"}}"#;
    write_tui_config(&root, invalid);
    let mut app = test_app(root.clone());
    assert!(!app.remote_push_after_task_delivery);
    app.toggle_remote_push_after_task_delivery();
    assert!(app.error_message.is_some());
    assert!(!app.remote_push_after_task_delivery);
    assert_eq!(fs::read_to_string(tui_config_path(&root)).unwrap(), invalid);
}

#[test]
fn settings_keyboard_toggles_remote_push_after_task_delivery() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    app.open_core_tab(MainView::Settings);
    app.handle_settings_key(KeyEvent::new(KeyCode::Char('h'), KeyModifiers::NONE));

    app.handle_settings_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
    assert_eq!(app.settings.github_index, 1);

    app.handle_settings_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    let text = render_to_text(&mut app, 140, 36);
    let value: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(tui_config_path(&root)).unwrap()).unwrap();

    assert!(!app.remote_push_after_task_delivery);
    assert_eq!(value["git"]["remote_push_after_task_delivery"], false);
    assert!(text.contains("Git"));
    assert!(text.contains("Push current branch") && text.contains("[Off]"));

    app.handle_settings_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
    assert_eq!(app.settings.github_index, 2);
}

#[test]
fn settings_mouse_toggles_remote_push_after_task_delivery() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    app.open_core_tab(MainView::Settings);
    app.handle_settings_key(KeyEvent::new(KeyCode::Char('h'), KeyModifiers::NONE));
    render_to_text(&mut app, 140, 36);
    let hit = main_hit(&app, |kind| {
        matches!(
            kind,
            MainContentHitKind::SettingsAction(SettingsAction::GitRemotePushAfterTaskDelivery)
        )
    });

    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        hit.area.x,
        hit.area.y,
    ));
    let value: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(tui_config_path(&root)).unwrap()).unwrap();

    assert_eq!(app.settings.github_index, 1);
    assert!(!app.remote_push_after_task_delivery);
    assert_eq!(value["git"]["remote_push_after_task_delivery"], false);
}

#[test]
fn settings_keyboard_adjusts_dashboard_task_age() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    app.open_core_tab(MainView::Settings);
    app.settings.selection = SettingsSelection::Action(SettingsAction::DashboardTaskAge);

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
fn settings_preferences_layout_and_scroll_without_io() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.open_core_tab(MainView::Settings);
    app.label_definitions = vec![crate::labels::ConfiguredLabel {
        name: "界面".repeat(100),
        color: Color::Red,
    }];
    let _guard = super::super::guarded_fs::forbid_io();
    for _ in 0..2 {
        let buffer = render_to_buffer(&mut app, 180, 52);
        let panel = app.layout.preference_panels[0];
        assert_eq!(panel.height, 18);
        let x = panel.x + 1;
        for (offset, title) in [
            (1, "Tasks"),
            (4, "Workflow"),
            (8, "Review"),
            (12, "Workspace"),
        ] {
            let y = panel.y + offset;
            assert!(buffer_row_text(&buffer, y, x, 20).starts_with(title));
            assert_eq!(buffer[(x, y)].fg, app.palette.accent);
            assert!(buffer[(x, y)].modifier.contains(Modifier::BOLD));
            assert!(
                !app.layout
                    .main_content_hits
                    .iter()
                    .any(|hit| hit.area.y == y
                        && matches!(hit.kind, MainContentHitKind::SettingsAction(_)))
            );
        }
        for (offset, action) in [2, 3, 5, 6, 7, 9, 10, 11, 13, 14, 15, 16]
            .into_iter()
            .zip(preference_actions())
        {
            let hit = main_hit(
                &app,
                |k| matches!(k, MainContentHitKind::SettingsAction(a) if *a == action),
            );
            let row = Rect::new(x, panel.y + offset, panel.width - 2, 1);
            let line = buffer_row_text(&buffer, row.y, x, row.width);
            assert!(line.starts_with("  ") && !line.starts_with("   "));
            if action == SettingsAction::SaveGlobalDefaults {
                let button = "[Save as global defaults]";
                assert_eq!(line.trim(), button);
                assert_eq!(hit.area, Rect::new(x + 2, row.y, button.len() as u16, 1));
                continue;
            }
            assert_eq!(hit.area, row);
            assert_eq!(line.chars().nth(34), Some('['));
            assert_eq!(line.contains(" ▾]"), matches!(offset, 5..=7 | 9..=11));
            if offset == 5 {
                assert!(line.contains("[Disabled ▾]  Skips Replan."), "{line}");
            }
            if offset == 6 {
                assert!(
                    line.contains("[9+ ▾]  Automatically runs subtasks only on 9+ Auto Plans."),
                    "{line}"
                );
            }
            if offset == 7 {
                assert!(
                    line.contains("[7+ ▾]  Runs Refactor on 7+ plans."),
                    "{line}"
                );
            }
            if offset == 9 {
                assert!(line.contains("[Medium ▾]  Findings below the minimum are optional."));
            }
        }
        app.settings.selection = SettingsSelection::Action(SettingsAction::LabelDefinitions);
        let buffer = render_to_buffer(&mut app, 40, 21);
        let panel = app.layout.preference_panels[0];
        assert!(panel.height < 11);
        let hit = main_hit(&app, |k| {
            matches!(
                k,
                MainContentHitKind::SettingsAction(SettingsAction::LabelDefinitions)
            )
        });
        let line = buffer_row_text(&buffer, hit.area.y, hit.area.x, hit.area.width);
        assert!(line.contains("…]"), "{line}");
        assert!(line.find('[').unwrap() < 25);
        assert_eq!(hit.area.y, panel.bottom() - 2);
        assert!(!app.layout.main_content_hits.iter().any(|hit| matches!(
            hit.kind,
            MainContentHitKind::SettingsAction(SettingsAction::MaxActiveTasks)
        )));
    }
}

#[test]
fn settings_preference_effort_anchor_follows_scrolled_row() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.open_core_tab(MainView::Settings);
    app.settings.selection = SettingsSelection::Action(SettingsAction::ReviewEffort);
    app.handle_settings_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    let _guard = super::super::guarded_fs::forbid_io();
    for (width, height) in [(160, 50), (120, 25), (160, 50)] {
        let buffer = render_to_buffer(&mut app, width, height);
        let row = main_hit(&app, |k| {
            matches!(
                k,
                MainContentHitKind::SettingsAction(SettingsAction::ReviewEffort)
            )
        });
        let x = (row.area.x..row.area.right())
            .find(|&x| buffer[(x, row.area.y)].symbol() == "[")
            .unwrap();
        let entry = popover_hit(&app, |k| matches!(k, PopoverHitKind::ReviewEffortOption(0)));
        assert_eq!(entry.area.x, x + 1);
        assert!(buffer_row_text(&buffer, row.area.y - 2, row.area.x, 10).starts_with("Review"));
    }
}

#[test]
fn settings_preferences_wheel_and_row_clicks() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.open_core_tab(MainView::Settings);
    app.max_active_tasks_config = Some(7);
    render_to_text(&mut app, 160, 50);
    let panel = app.layout.preference_panels[0];
    let pane = app.active_pane_id;
    let x = panel.right() - 2;
    let y = panel.y + 1;
    let click = MouseEventKind::Down(MouseButton::Left);
    app.handle_mouse_event(mouse(click, x, y));
    app.handle_mouse_event(mouse(MouseEventKind::ScrollDown, x, panel.bottom()));
    assert!(app.settings.selection.is_role());
    for action in preference_actions().chain([SettingsAction::LabelDefinitions]) {
        app.handle_mouse_event(mouse(MouseEventKind::ScrollDown, x, y));
        assert_eq!(app.settings.selection, SettingsSelection::Action(action));
    }
    for _ in preference_actions().skip(1) {
        app.handle_mouse_event(mouse(MouseEventKind::ScrollUp, x, y));
    }
    assert_eq!(
        app.settings.selection,
        SettingsSelection::Action(SettingsAction::MaxActiveTasks)
    );
    app.handle_mouse_event(mouse(click, x, y + 1));
    assert_eq!(app.max_active_tasks_config, Some(7));
    app.handle_mouse_event(mouse(click, x, y + 9));
    assert!(matches!(
        app.settings.popover,
        Some(SettingsPopover::ReviewEffort { .. })
    ));
    app.handle_mouse_event(mouse(MouseEventKind::ScrollDown, x, y));
    assert_eq!(
        app.settings.selection,
        SettingsSelection::Action(SettingsAction::ReviewEffort)
    );
    assert_eq!(app.active_pane_id, pane);
}

#[test]
fn settings_mouse_selects_dashboard_task_age_preference() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.open_core_tab(MainView::Settings);
    render_to_text(&mut app, 140, 54);
    let hit = main_hit(&app, |kind| {
        matches!(
            kind,
            MainContentHitKind::SettingsAction(SettingsAction::DashboardTaskAge)
        )
    });

    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        hit.area.x,
        hit.area.y,
    ));

    assert_eq!(
        app.settings.selection,
        SettingsSelection::Action(SettingsAction::DashboardTaskAge)
    );
}

#[test]
fn classification_is_read_only_between_plan_and_replan() {
    let (_temp, root) = temp_git_root();
    let (mut app, tx, logs) = test_app_with_channels(root);
    app.open_core_tab(MainView::Settings);
    let index = settings_role_index_for(HarnessRole::Classification);
    assert_eq!(
        index,
        settings_role_index_for(HarnessRole::WorkflowPlan) + 1
    );
    assert_eq!(index + 1, settings_role_index_for(HarnessRole::Replan));
    app.settings.selection = SettingsSelection::Role(index);
    app.settings.selected_column = SettingsColumn::Approval;
    let _guard = super::super::guarded_fs::forbid_io();
    for _ in 0..2 {
        let text = render_to_text(&mut app, 180, 50);
        let row = text
            .lines()
            .find(|line| line.contains("classification"))
            .unwrap();
        assert!(
            row.contains("Read-only") && !row.contains("Follow"),
            "{row}"
        );
        app.open_settings_popover_for_column();
        assert!(app.settings.popover.is_none());
        app.handle_key(
            KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE),
            &tx,
            &logs,
        )
        .unwrap();
        assert!(app.opencode_view.is_none());
    }
    app.settings.selected_column = SettingsColumn::Harness;
    app.open_settings_popover_for_column();
    let text = render_to_text(&mut app, 180, 50);
    assert_eq!(text.matches("Follow Ask").count(), 1, "{text}");
}

#[test]
fn explain_settings_edit_reset_and_repaint_without_io() {
    let (_temp, root) = temp_git_root();
    write_forgra_config(
        &root,
        r#"{"roles":{"ask":"shared"},"harness_profiles":{"shared":{"harness":"codex","model":"gpt-6.3-astra","effort":"low","approval_policy":"full_access"}}}"#,
    );
    let (mut app, tx, logs) = test_app_with_channels(root.clone());
    app.open_core_tab(MainView::Settings);
    app.settings.selection = SettingsSelection::Role(3);
    assert_eq!(app.selected_settings_role(), HarnessRole::Explain);
    {
        let _guard = super::super::guarded_fs::forbid_io();
        for _ in 0..2 {
            let text = render_to_text(&mut app, 180, 50);
            let row = text
                .lines()
                .find(|line| line.contains("Follow Ask"))
                .unwrap();
            for label in ["explain", "Codex", "low", "Read-only"] {
                assert!(row.contains(label), "{row}");
            }
            app.settings.selected_column = SettingsColumn::Approval;
            app.open_settings_popover_for_column();
            assert!(app.settings.popover.is_none());
            app.handle_key(
                KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE),
                &tx,
                &logs,
            )
            .unwrap();
            assert!(app.opencode_view.is_none());
        }
    }
    app.settings.selected_column = SettingsColumn::Harness;
    app.open_settings_popover_for_column();
    assert!(render_to_text(&mut app, 180, 50).contains("Follow Ask"));
    let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
    for _ in app.harness_picker_entries(HarnessKind::Codex) {
        app.handle_key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE), &tx, &logs)
            .unwrap();
    }
    app.handle_key(enter, &tx, &logs).unwrap();
    let saved = crate::harness_config::load_validated_forgra_config(&root).unwrap();
    let profile = crate::harness_config::profile_for_role(&saved, HarnessRole::Explain).unwrap();
    assert_eq!(profile.model.as_deref(), Some("gpt-6.3-astra"));
    assert_eq!(profile.effort.as_deref(), Some("low"));
    assert_eq!(profile.approval_policy, None);
    app.open_settings_popover_for_column();
    for _ in app.harness_picker_entries(HarnessKind::Codex) {
        app.handle_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE), &tx, &logs)
            .unwrap();
    }
    app.handle_key(enter, &tx, &logs).unwrap();
    let saved = crate::harness_config::load_validated_forgra_config(&root).unwrap();
    assert!(!saved.roles.contains_key(&HarnessRole::Explain));
    assert_eq!(
        saved.harness_profiles["shared"].approval_policy,
        Some(ApprovalPolicy::FullAccess)
    );
}

#[test]
fn settings_table_renders_roles_and_edits_durable_role_profile() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    app.open_core_tab(MainView::Settings);

    let text = render_to_text(&mut app, 120, 24);
    assert_eq!(settings_roles().len(), 16);
    assert_eq!(settings_roles()[0].role, HarnessRole::Git);
    assert_eq!(settings_roles()[0].id, "git");
    let rendered_role_rows = text
        .lines()
        .filter(|line| line.contains("Codex") && line.contains("Ask the User"))
        .collect::<Vec<_>>();
    assert!(!rendered_role_rows.is_empty(), "{text}");
    assert!(!text.contains("triage"));
    assert!(text.contains("git"));
    assert!(text.contains("git_conflict_resolution"), "{text}");
    assert!(text.contains("ask"), "{text}");
    assert!(!text.contains("implement_high"), "{text}");
    app.settings.selection = SettingsSelection::Role(8);
    let scrolled = render_to_text(&mut app, 120, 24);
    assert!(scrolled.contains("9–10"), "{scrolled}");
    app.settings.selection = SettingsSelection::Role(0);
    assert!(text.contains("Harness"));
    assert!(text.contains("Model"));
    assert!(text.contains("Effort"));
    assert!(text.contains("Approval"));
    assert!(text.contains("Ask the User"));
    assert_eq!(settings_harness_entries()[1].display_name(), "Antigravity");
    assert_eq!(settings_harness_entries()[1].harness_id(), "antigravity");
    assert_eq!(settings_harness_entries()[1].command_name(), "agy");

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
    assert_eq!(value["roles"]["git"], "git");
    assert_eq!(value["harness_profiles"]["git"]["harness"], "antigravity");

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
    for ch in "gemini-custom".chars() {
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
    assert_eq!(value["harness_profiles"]["git"]["model"], "gemini-custom");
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
                }
            },
            "roles": {
                "git": "write",
                "plan": "plan"
            }
        }"#,
    );
    let mut app = test_app(root);
    app.open_core_tab(MainView::Settings);

    let text = render_to_text(&mut app, 120, 44);

    assert!(text.contains("Auto"));
    assert!(text.contains("Full Access"));
    assert!(text.contains("Ask the User"));
}

#[test]
fn settings_table_marks_untrusted_codex_full_access_as_ignored() {
    let (_temp, root) = temp_root();
    init_git_repo(&root);
    let mut app = test_app(root.clone());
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
    app.refresh_project_state();
    app.open_core_tab(MainView::Settings);

    let text = render_to_text(&mut app, 220, 44);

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
                "ask": "danger"
            }
        }"#,
    );
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    app.open_core_tab(MainView::Settings);

    let text = render_to_text(&mut app, 120, 44);
    assert!(text.contains("Full Access (ignored)"), "{text}");

    app.settings.selection = SettingsSelection::Role(
        settings_roles()
            .iter()
            .position(|info| info.role == HarnessRole::WorkflowAsk)
            .unwrap(),
    );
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
    assert_eq!(config.roles[&HarnessRole::WorkflowAsk], "danger");
    assert!(
        !crate::codex_trust::evaluate_codex_trust(&root, &config)
            .unwrap()
            .has_untrusted_dangerous_config()
    );
}

#[test]
fn settings_creates_and_trusts_dedicated_ask_profile() {
    let (_temp, root) = temp_root();
    init_git_repo(&root);
    let mut app = test_app(root.clone());

    app.set_role_profile(
        HarnessRole::WorkflowAsk,
        HarnessProfile {
            opencode_agent: None,
            harness: HarnessKind::Codex,
            model: Some("ask-model".to_owned()),
            effort: Some("xhigh".to_owned()),
            codex_service_tier: None,
            codex_sandbox: Some(CodexSandboxMode::DangerFullAccess),
            approval_policy: Some(ApprovalPolicy::FullAccess),
        },
    );

    let (config, warning) = crate::harness_config::load_forgra_config(&root);
    assert_eq!(warning, None);
    assert_eq!(config.roles[&HarnessRole::WorkflowAsk], "ask");
    let profile = config.harness_profiles.get("ask").unwrap();
    assert_eq!(profile.model.as_deref(), Some("ask-model"));
    assert_eq!(profile.effort.as_deref(), Some("xhigh"));
    assert_eq!(profile.approval_policy, Some(ApprovalPolicy::FullAccess));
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
    let step = Step::tool::<RunTestsResult>(
        "tests",
        ToolSpec::RunTests { commands: vec![] },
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
    app.settings.selection = SettingsSelection::Role(
        settings_roles()
            .iter()
            .position(|info| info.role == HarnessRole::WorkflowPlan)
            .unwrap(),
    );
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
fn settings_full_access_requires_renewed_trust_for_expanded_roles() {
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

    let index = settings_roles()
        .iter()
        .position(|info| info.role == HarnessRole::ReviewLow)
        .unwrap();
    app.settings.selection = SettingsSelection::Role(index);
    app.settings.selected_column = SettingsColumn::Effort;
    app.open_settings_popover_for_column();
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(
        app.codex_trust_evaluation
            .as_ref()
            .unwrap()
            .affects_role(HarnessRole::ReviewLow)
    );

    app.settings.selection = SettingsSelection::Role(
        settings_roles()
            .iter()
            .position(|info| info.role == HarnessRole::WorkflowPlan)
            .unwrap(),
    );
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

    let text = render_to_text(&mut app, 220, 44);
    assert!(text.contains("Full Access (ignored)"), "{text}");
    let (config, warning) = crate::harness_config::load_forgra_config(&root);
    assert_eq!(warning, None);
    let evaluation = crate::codex_trust::evaluate_codex_trust(&root, &config).unwrap();
    assert!(evaluation.has_untrusted_dangerous_config());
    assert!(!evaluation.affects_role(HarnessRole::WorkflowPlan));
    assert!(evaluation.affects_role(HarnessRole::ReviewHigh));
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
    app.settings.selection = SettingsSelection::Role(
        settings_roles()
            .iter()
            .position(|info| info.role == HarnessRole::WorkflowPlan)
            .unwrap(),
    );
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
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    app.open_core_tab(MainView::Settings);
    app.settings.selection = SettingsSelection::Role(0);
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
            value["harness_profiles"]["git"]["approval_policy"],
            policy.config_value()
        );
        assert!(
            value["harness_profiles"]["git"]
                .get("codex_sandbox")
                .is_none()
        );
    }
}

#[test]
fn settings_harness_change_clears_codex_sandbox_and_keeps_approval_policy() {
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
            "roles": { "git": "commit" }
        }"#,
    );
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    app.open_core_tab(MainView::Settings);
    app.settings.selection = SettingsSelection::Role(0);
    app.settings.selected_column = SettingsColumn::Harness;
    app.settings.popover = Some(SettingsPopover::Harness { selected: 1 });
    assert!(render_to_text(&mut app, 140, 44).contains("Codex · Trust Full Access"));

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
    app.settings.popover = Some(SettingsPopover::Harness { selected: 0 });
    assert!(render_to_text(&mut app, 140, 44).contains("Codex · Trust Full Access"));
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let value: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(forgra_config_path(&root)).unwrap()).unwrap();
    assert_eq!(value["harness_profiles"]["commit"]["harness"], "codex");
    assert_eq!(
        value["harness_profiles"]["commit"]["approval_policy"],
        "full_access"
    );
    assert!(
        value["harness_profiles"]["commit"]
            .get("codex_sandbox")
            .is_none()
    );
}

#[test]
fn settings_antigravity_switch_previews_neon_high_and_leaves_overrides_unset() {
    let (_temp, root) = temp_root();
    write_forgra_config(
        &root,
        r#"{
            "harness_profiles": {
                "git": { "harness": "codex", "model": "gpt-6.2-sol", "effort": "high" }
            },
            "roles": { "git": "git" }
        }"#,
    );
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    app.open_core_tab(MainView::Settings);
    app.settings.selection = SettingsSelection::Role(0);

    app.settings.selected_column = SettingsColumn::Harness;
    app.settings.popover = Some(SettingsPopover::Harness { selected: 1 });
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let text = render_to_text(&mut app, 160, 32);
    let row = text
        .lines()
        .find(|line| line.contains("Antigravity") && line.contains("Helium"))
        .unwrap();
    assert!(row.contains("Medium"), "{row}");
    assert_eq!(
        app.settings_model_entries(HarnessRole::Git)
            .iter()
            .map(|entry| entry.value.as_str())
            .collect::<Vec<_>>(),
        [
            "",
            "Gemini Neon",
            "Gemini Carbon",
            "Gemini Helium",
            "Gemini Hydrogen",
            "Gemini Argon",
            "Orchestrator (Neon)",
            "Orchestrator (Carbon)",
            "Claude Opus 5.5",
            "Claude Sonnet 5.5",
        ]
    );
    assert!(
        app.settings_effort_entries(HarnessRole::Git)
            .iter()
            .any(|entry| entry.value == "High")
    );

    let value: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(forgra_config_path(&root)).unwrap()).unwrap();
    assert_eq!(value["harness_profiles"]["git"]["harness"], "antigravity");
    assert!(value["harness_profiles"]["git"]["model"].is_null());
    assert!(value["harness_profiles"]["git"]["effort"].is_null());
}

#[test]
fn settings_popover_opens_on_single_click_and_anchors_to_cell() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.open_core_tab(MainView::Settings);
    app.set_side_panel_visible(false);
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
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.open_core_tab(MainView::Settings);
    app.set_side_panel_visible(false);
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
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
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
        Some(SettingsPopover::Model {
            ref value,
            selected_entry: Some(1),
        }) if value == "gpt-6.3-astra"
    ));
    assert_eq!(
        app.settings_model_entries(HarnessRole::Git)
            .iter()
            .map(|entry| entry.value.as_str())
            .collect::<Vec<_>>(),
        ["gpt-6.2-sol", "gpt-6.3-astra", "gpt-6-luna"]
    );
    let popup = render_to_text(&mut app, 160, 32);
    assert!(popup.contains("Astra 6.3"));
    assert!(!popup.contains("gpt-6.3-astra"));
    let astra = popover_hit(&app, |kind| {
        matches!(kind, PopoverHitKind::SettingsModelEntry(1))
    });
    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            astra.area.x,
            astra.area.y,
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let saved: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(forgra_config_path(&app.state_dir)).unwrap())
            .unwrap();
    assert_eq!(saved["harness_profiles"]["git"]["model"], "gpt-6.3-astra");
}

#[test]
fn settings_git_model_and_effort_edits_preserve_the_other_default() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.open_core_tab(MainView::Settings);
    app.settings.selection = SettingsSelection::Role(0);
    app.model_catalog = serde_json::from_value(json!({"harnesses": {"codex": {"models": [
        {"value": "limited", "efforts": ["low", "medium"], "default_effort": "low"},
        {"value": "gpt-6.2-sol", "efforts": ["high", "medium"]}
    ]}}}))
    .unwrap();
    let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
    for popover in [
        SettingsPopover::Speed { selected: 1 },
        SettingsPopover::Approval { selected: 1 },
        SettingsPopover::Harness { selected: 0 },
    ] {
        app.settings.popover = Some(popover);
        app.handle_settings_popover_key(enter);
        let saved = &app.forgra_config.harness_profiles["git"];
        assert_eq!((&saved.model, &saved.effort), (&None, &None));
    }
    app.settings.popover = Some(SettingsPopover::Model {
        value: "limited".to_owned(),
        selected_entry: Some(0),
    });
    app.handle_settings_popover_key(enter);
    let profile = app.effective_role_profile(HarnessRole::Git);
    assert_eq!(profile.model.as_deref(), Some("limited"));
    assert_eq!(profile.effort.as_deref(), Some("low"));

    app.settings.popover = Some(SettingsPopover::Model {
        value: String::new(),
        selected_entry: None,
    });
    app.handle_settings_popover_key(enter);
    app.settings.popover = Some(SettingsPopover::Effort {
        value: "medium".to_owned(),
        selected_entry: None,
    });
    app.handle_settings_popover_key(enter);
    let saved = &app.forgra_config.harness_profiles["git"];
    assert!(saved.model.is_none());
    assert_eq!(saved.effort.as_deref(), Some("medium"));
    let profile = app.effective_role_profile(HarnessRole::Git);
    assert_eq!(profile.model.as_deref(), Some("gpt-6.3-astra"));
    assert_eq!(profile.effort.as_deref(), Some("medium"));
}

#[test]
fn settings_editor_popover_width_uses_terminal_display_width() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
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
                    model_picker: Some(ModelPickerKind::SettingsModel),
                    hint: None,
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
fn mouse_single_click_commits_composer_and_settings_popovers() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());

    app.focus_pane = FocusPane::Composer;
    app.composer.focus = ComposerFocus::Mode;
    app.composer.popover = Some(ComposerPopover::Mode { selected: 0 });
    render_to_text(&mut app, 120, 28);
    let mode = popover_hit(&app, |kind| {
        matches!(kind, PopoverHitKind::ComposerModeEntry(1))
    });
    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            mode.area.x,
            mode.area.y,
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.composer.mode, ComposerMode::Interactive);
    assert!(app.composer.popover.is_none());

    assert!(app.focused_chat().unwrap().is_draft);
    assert_eq!(app.focus_pane, FocusPane::Composer);
    assert_eq!(app.composer.focus, ComposerFocus::Prompt);
    app.close_active_tab();
    assert_eq!(app.composer.mode, ComposerMode::Workflow);
    app.focus_pane = FocusPane::Composer;
    app.composer.prompt = "/ter".to_owned();
    app.composer.slash_completion = Some(SlashCommandCompletion { selected: 0 });
    render_to_text(&mut app, 120, 28);
    let slash = popover_hit(&app, |kind| {
        matches!(kind, PopoverHitKind::ComposerSlashCommand(0))
    });
    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            slash.area.x,
            slash.area.y,
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.composer.prompt, "/terminal ");
    assert!(app.composer.slash_completion.is_none());

    app.composer.prompt = "/agy-p".to_owned();
    app.composer.slash_completion = Some(SlashCommandCompletion { selected: 0 });
    render_to_text(&mut app, 120, 28);
    let slash = popover_hit(&app, |kind| {
        matches!(kind, PopoverHitKind::ComposerSlashCommand(0))
    });
    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            slash.area.x,
            slash.area.y,
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.composer.prompt_history.last().unwrap(), "/agy-plan");
    assert_eq!(app.composer.mode, ComposerMode::Interactive);
    assert_eq!(
        app.composer.interactive_harness,
        InteractiveHarness::Antigravity
    );
    assert_eq!(app.composer.interactive_preset, InteractivePreset::Plan);
    assert_eq!(app.composer.prompt, "");
    assert!(app.composer.slash_completion.is_none());

    app.open_core_tab(MainView::Settings);
    app.settings.selection = SettingsSelection::Role(0);
    app.settings.selected_column = SettingsColumn::Harness;
    app.settings.popover = Some(SettingsPopover::Harness { selected: 0 });
    render_to_text(&mut app, 120, 28);
    let harness = popover_hit(&app, |kind| {
        matches!(kind, PopoverHitKind::SettingsHarnessEntry(1))
    });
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

    let value: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(forgra_config_path(&root)).unwrap()).unwrap();
    assert_eq!(value["harness_profiles"]["git"]["harness"], "antigravity");
    assert!(app.settings.popover.is_none());
}

#[test]
fn difficulty_settings_groups_and_navigation_without_io() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.open_core_tab(MainView::Settings);
    let _guard = super::super::guarded_fs::forbid_io();
    let buffer = render_to_buffer(&mut app, 180, 50);
    assert_eq!(app.layout.role_panels.len(), 2);
    let general_panel = app.layout.role_panels[0];
    let difficulty_panel = app.layout.role_panels[1];
    assert_eq!(general_panel.height, 11);
    assert_eq!(difficulty_panel.height, 8);
    assert_eq!(difficulty_panel.y, general_panel.y + general_panel.height);
    let general_text =
        |y: u16| buffer_row_text(&buffer, y, general_panel.x + 1, general_panel.width - 2);
    let general_title = general_text(general_panel.y);
    assert!(
        general_title.contains("Settings · General"),
        "{general_title}"
    );
    let inner_y = general_panel.y + 1;
    assert!(general_text(inner_y).starts_with("Role"));
    for (offset, label) in [
        (1, "git"),
        (2, "git_conflict_resolution"),
        (3, "ask"),
        (4, "explain"),
        (5, "plan"),
        (6, "classification"),
        (7, "replan"),
        (8, "refactor"),
    ] {
        assert_eq!(
            general_text(inner_y + offset).split_whitespace().next(),
            Some(label)
        );
        let cell = settings_cell_hit(&app, usize::from(offset) - 1, SettingsColumn::Harness);
        assert_eq!(cell.area.y, inner_y + offset);
    }

    let difficulty_title = buffer_row_text(
        &buffer,
        difficulty_panel.y,
        difficulty_panel.x + 1,
        difficulty_panel.width - 2,
    );
    assert!(
        difficulty_title.contains("Plan Difficulty"),
        "{difficulty_title}"
    );
    let difficulty_inner_y = difficulty_panel.y + 1;
    let difficulty_text = |offset: usize| {
        buffer_row_text(
            &buffer,
            difficulty_inner_y + offset as u16,
            difficulty_panel.x + 1,
            difficulty_panel.width - 2,
        )
    };
    let header_top = difficulty_text(0);
    assert!(!header_top.contains("Plan difficulty"), "{header_top}");
    assert!(header_top.contains("Implement"), "{header_top}");
    assert!(header_top.contains('\u{2502}'), "{header_top}");
    assert!(header_top.contains("Review"), "{header_top}");
    assert!(
        header_top.find("Implement").unwrap() < header_top.find('\u{2502}').unwrap()
            && header_top.find('\u{2502}').unwrap() < header_top.find("Review").unwrap()
    );
    let header_fields = difficulty_text(1);
    assert_eq!(header_fields.matches("Tier").count(), 0, "{header_fields}");
    assert_eq!(header_fields.matches("Score").count(), 1, "{header_fields}");
    for label in ["Harness", "Model", "Effort", "Speed", "Approval"] {
        assert_eq!(
            header_fields.matches(label).count(),
            2,
            "{label}: {header_fields}"
        );
    }
    assert!(header_fields.contains('\u{2502}'), "{header_fields}");
    let score_x = header_fields.find("Score").unwrap();
    for (offset, range) in [(2, "9–10"), (3, "7–8"), (4, "4–6"), (5, "1–3")] {
        let row = difficulty_text(offset);
        assert!(row.starts_with(range), "{row}");
        assert_eq!(
            row.get(score_x..score_x + range.len()),
            Some(range),
            "{row}"
        );
        assert_eq!(row.matches(range).count(), 1, "{row}");
        assert!(app.layout.main_content_hits.iter().any(|hit| {
            hit.area.y == difficulty_inner_y + offset as u16
                && matches!(hit.kind, MainContentHitKind::SettingsCell { .. })
        }));
    }
    assert!(render_to_text(&mut app, 120, 50).contains("Plan Difficulty"));

    app.settings.selection = SettingsSelection::Role(7);
    app.handle_key(
        KeyEvent::new(KeyCode::Down, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.settings.selection, SettingsSelection::Role(8));
    app.handle_key(
        KeyEvent::new(KeyCode::Right, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.settings.selection, SettingsSelection::Role(12));
    app.handle_key(
        KeyEvent::new(KeyCode::Down, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.settings.selection, SettingsSelection::Role(13));
    app.handle_key(
        KeyEvent::new(KeyCode::Left, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.settings.selection, SettingsSelection::Role(9));
    app.handle_key(
        KeyEvent::new(KeyCode::Up, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.settings.selection, SettingsSelection::Role(8));
    render_to_text(&mut app, 180, 50);
    let cell = settings_cell_hit(&app, 8, SettingsColumn::Harness);
    let click = mouse(
        MouseEventKind::Down(MouseButton::Left),
        cell.area.x,
        cell.area.y,
    );
    app.handle_mouse_event_with_channels(click, &app_tx, &log_tx)
        .unwrap();
    assert_eq!(app.settings.selection, SettingsSelection::Role(8));
    assert!(matches!(
        app.settings.popover,
        Some(SettingsPopover::Harness { .. })
    ));
}

#[test]
fn difficulty_settings_scroll_keeps_hits_aligned_without_io() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.open_core_tab(MainView::Settings);
    app.settings.selection = SettingsSelection::Role(15);
    let _guard = super::super::guarded_fs::forbid_io();
    for _ in 0..2 {
        let text = render_to_text(&mut app, 120, 24);
        let hit = main_hit(&app, |kind| {
            matches!(
                kind,
                MainContentHitKind::SettingsCell {
                    role_index: 15,
                    column: SettingsColumn::Harness
                }
            )
        });
        assert!(
            text.lines()
                .nth(hit.area.y as usize)
                .unwrap()
                .contains("1–3"),
            "{text}"
        );
        assert!(text.contains("Plan Difficulty"), "{text}");
        assert!(text.contains("Implement"), "{text}");
        assert!(text.contains("Review"), "{text}");
        assert!(render_to_text(&mut app, 120, 50).contains("Plan Difficulty"));
    }
}

#[test]
fn difficulty_settings_compact_paired_layout_at_default_terminal_width() {
    let (_temp, root) = temp_git_root();
    let mut app = test_app(root);
    app.open_core_tab(MainView::Settings);
    let _guard = super::super::guarded_fs::forbid_io();
    let cold = render_to_buffer(&mut app, 120, 44);
    let warm = render_to_buffer(&mut app, 120, 44);
    assert_eq!(buffer_to_text(&cold), buffer_to_text(&warm));
    assert!(app.layout.side_panel.is_some());
    assert_eq!(app.layout.role_panels.len(), 2);
    assert_eq!(app.settings.layout_mode, SettingsLayoutMode::Paired);
    let general_panel = app.layout.role_panels[0];
    let panel = app.layout.role_panels[1];
    assert_eq!(general_panel.width - 2, 80);
    assert_eq!(panel.width - 2, 80);
    assert_eq!(general_panel.height, 11);
    assert_eq!(panel.height, 8);
    let general_row = |offset: usize| {
        buffer_row_text(
            &cold,
            general_panel.y + 1 + offset as u16,
            general_panel.x + 1,
            general_panel.width - 2,
        )
    };
    assert!(general_row(0).starts_with("Role"));
    let inner_y = panel.y + 1;
    let row = |offset: usize| {
        buffer_row_text(&cold, inner_y + offset as u16, panel.x + 1, panel.width - 2)
    };
    let header_top = row(0);
    assert!(header_top.contains("Implement"), "{header_top}");
    assert!(header_top.contains('\u{2502}'), "{header_top}");
    assert!(header_top.contains("Review"), "{header_top}");
    assert!(
        header_top.find("Implement").unwrap() < header_top.find('\u{2502}').unwrap()
            && header_top.find('\u{2502}').unwrap() < header_top.find("Review").unwrap()
    );
    let header_fields = row(1);
    assert_eq!(header_fields.matches("Tier").count(), 0, "{header_fields}");
    assert_eq!(header_fields.matches("Score").count(), 1, "{header_fields}");
    assert_eq!(
        header_fields.matches("Harness").count(),
        2,
        "{header_fields}"
    );
    assert_eq!(header_fields.matches("Model").count(), 2, "{header_fields}");
    assert_eq!(
        header_fields.matches("Effort").count(),
        2,
        "{header_fields}"
    );
    assert_eq!(header_fields.matches("Speed").count(), 2, "{header_fields}");
    assert_eq!(header_fields.matches("Appr.").count(), 2, "{header_fields}");
    assert!(header_fields.contains('\u{2502}'), "{header_fields}");
    let score_x = header_fields.find("Score").unwrap();
    for (offset, range) in [(2, "9–10"), (3, "7–8"), (4, "4–6"), (5, "1–3")] {
        let line = row(offset);
        assert!(line.starts_with(range), "{line}");
        assert_eq!(
            line.get(score_x..score_x + range.len()),
            Some(range),
            "{line}"
        );
        assert_eq!(line.matches(range).count(), 1, "{line}");
        assert_eq!(line.matches("Codex").count(), 2, "{line}");
        assert_eq!(line.matches("Ask").count(), 2, "{line}");
        assert!(line.contains('\u{2502}'), "{line}");
        assert!(
            !line.contains('('),
            "score ranges must not use parentheses: {line}"
        );
    }
    assert!(!row(2).contains("Standard"));
}

#[test]
fn difficulty_settings_stacks_below_eighty_usable_columns() {
    let (_temp, root) = temp_git_root();
    let mut app = test_app(root);
    app.open_core_tab(MainView::Settings);
    let _guard = super::super::guarded_fs::forbid_io();
    for _ in 0..2 {
        let buffer = render_to_buffer(&mut app, 119, 44);
        assert!(app.layout.side_panel.is_some());
        assert_eq!(app.layout.role_panels.len(), 2);
        assert_eq!(app.settings.layout_mode, SettingsLayoutMode::Stacked);
        let general_panel = app.layout.role_panels[0];
        let panel = app.layout.role_panels[1];
        assert_eq!(general_panel.width - 2, 79);
        assert_eq!(panel.width - 2, 79);
        assert_eq!(panel.height, 11);
        let inner_y = panel.y + 1;
        let row = |offset: usize| {
            buffer_row_text(
                &buffer,
                inner_y + offset as u16,
                panel.x + 1,
                panel.width - 2,
            )
        };
        let fields = row(0);
        assert!(!fields.contains("Tier"), "{fields}");
        assert!(fields.trim_start().starts_with("Score"), "{fields}");
        for label in [
            "Score", "Role", "Harness", "Model", "Effort", "Speed", "Approval",
        ] {
            assert!(fields.contains(label), "{label}: {fields}");
        }
        let score_x = fields.find("Score").unwrap();
        for (offset, range) in [(1, "9–10"), (3, "7–8"), (5, "4–6"), (7, "1–3")] {
            let implement = row(offset);
            let review = row(offset + 1);
            assert!(implement.starts_with(range), "{implement}");
            assert_eq!(
                implement.get(score_x..score_x + range.len()),
                Some(range),
                "{implement}"
            );
            assert!(implement.contains("Implement"), "{implement}");
            assert!(implement.contains("Codex"), "{implement}");
            assert!(implement.contains("Ask the User"), "{implement}");
            assert!(implement.contains("Standard"), "{implement}");
            assert!(!review.trim_start().starts_with(range), "{review}");
            assert!(!review.contains(range), "{review}");
            assert!(review.contains("Review"), "{review}");
            assert!(review.contains("Codex"), "{review}");
            assert!(review.contains("Ask the User"), "{review}");
            assert!(review.contains("Standard"), "{review}");
        }
    }
    render_to_text(&mut app, 120, 44);
    assert_eq!(app.settings.layout_mode, SettingsLayoutMode::Paired);
    assert_eq!(app.layout.role_panels[0].width - 2, 80);
    assert_eq!(app.layout.role_panels[1].width - 2, 80);
}

#[test]
fn difficulty_settings_short_pane_keeps_headers_and_selected_row_visible() {
    let (_temp, root) = temp_git_root();
    let mut app = test_app(root);
    app.open_core_tab(MainView::Settings);
    app.settings.selection = SettingsSelection::Role(15);
    let _guard = super::super::guarded_fs::forbid_io();
    let mut chosen = None;
    for height in 14..=32 {
        let buffer = render_to_buffer(&mut app, 120, height);
        let panel = app.layout.role_panels[1];
        let has_selected = app.layout.main_content_hits.iter().any(|hit| {
            matches!(
                hit.kind,
                MainContentHitKind::SettingsCell {
                    role_index: 15,
                    column: SettingsColumn::Harness
                }
            )
        });
        if panel.height <= 8 && has_selected {
            chosen = Some((buffer, panel));
            break;
        }
    }
    let (buffer, panel) = chosen.expect("short pane with selected row");
    let title = buffer_row_text(&buffer, panel.y, panel.x + 1, panel.width - 2);
    assert!(title.contains("Plan Difficulty"), "{title}");
    let inner_y = panel.y + 1;
    let panel_text = (inner_y..panel.y + panel.height - 1)
        .map(|y| buffer_row_text(&buffer, y, panel.x + 1, panel.width - 2))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(panel_text.contains("Implement"), "{panel_text}");
    assert!(panel_text.contains("Review"), "{panel_text}");
    assert!(!panel_text.contains("Tier"), "{panel_text}");
    assert!(panel_text.contains("Score"), "{panel_text}");
    assert!(!panel_text.contains("Plan difficulty"), "{panel_text}");
    let hit = main_hit(&app, |kind| {
        matches!(
            kind,
            MainContentHitKind::SettingsCell {
                role_index: 15,
                column: SettingsColumn::Harness
            }
        )
    });
    let line = buffer_row_text(&buffer, hit.area.y, panel.x + 1, panel.width - 2);
    assert!(line.contains("1–3"), "{line}");
    assert!(line.contains("Codex"), "{line}");
}

#[test]
fn difficulty_settings_keyboard_wheel_and_tab_navigation_without_io() {
    let (_temp, root) = temp_git_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.open_core_tab(MainView::Settings);
    let press = |app: &mut TuiApp, code: KeyCode| {
        app.handle_key(KeyEvent::new(code, KeyModifiers::NONE), &app_tx, &log_tx)
            .unwrap();
    };
    render_to_text(&mut app, 120, 44);
    app.settings.selection = SettingsSelection::Role(7);
    app.settings.selected_column = SettingsColumn::Model;
    press(&mut app, KeyCode::Down);
    assert_eq!(app.settings.selection, SettingsSelection::Role(8));
    assert_eq!(app.settings.selected_side, PlanDifficultySide::Implement);
    assert_eq!(app.settings.selected_column, SettingsColumn::Model);
    press(&mut app, KeyCode::Down);
    assert_eq!(app.settings.selection, SettingsSelection::Role(9));
    press(&mut app, KeyCode::Right);
    assert_eq!(app.settings.selection, SettingsSelection::Role(13));
    assert_eq!(app.settings.selected_side, PlanDifficultySide::Review);
    assert_eq!(app.settings.selected_column, SettingsColumn::Model);
    press(&mut app, KeyCode::Down);
    assert_eq!(app.settings.selection, SettingsSelection::Role(14));
    press(&mut app, KeyCode::Left);
    assert_eq!(app.settings.selection, SettingsSelection::Role(10));
    press(&mut app, KeyCode::Up);
    assert_eq!(app.settings.selection, SettingsSelection::Role(9));
    press(&mut app, KeyCode::Up);
    assert_eq!(app.settings.selection, SettingsSelection::Role(8));
    press(&mut app, KeyCode::Up);
    assert_eq!(app.settings.selection, SettingsSelection::Role(7));
    press(&mut app, KeyCode::Down);
    assert_eq!(app.settings.selection, SettingsSelection::Role(8));
    assert_eq!(app.settings.selected_side, PlanDifficultySide::Implement);

    render_to_text(&mut app, 120, 44);
    app.settings.selection = SettingsSelection::Role(15);
    app.settings.selected_column = SettingsColumn::Speed;
    press(&mut app, KeyCode::Down);
    assert_eq!(
        app.settings.selection,
        SettingsSelection::Action(SettingsAction::MaxActiveTasks)
    );
    press(&mut app, KeyCode::Up);
    assert_eq!(app.settings.selection, SettingsSelection::Role(15));
    assert_eq!(app.settings.selected_side, PlanDifficultySide::Review);
    assert_eq!(app.settings.selected_column, SettingsColumn::Speed);
    app.settings.selection = SettingsSelection::Role(11);
    render_to_text(&mut app, 120, 44);
    press(&mut app, KeyCode::Down);
    assert_eq!(
        app.settings.selection,
        SettingsSelection::Action(SettingsAction::MaxActiveTasks)
    );
    press(&mut app, KeyCode::Up);
    assert_eq!(app.settings.selection, SettingsSelection::Role(11));
    assert_eq!(app.settings.selected_side, PlanDifficultySide::Implement);

    app.settings.selection = SettingsSelection::Role(8);
    app.settings.selected_column = SettingsColumn::Harness;
    let expected = [
        (8, SettingsColumn::Harness),
        (8, SettingsColumn::Model),
        (8, SettingsColumn::Effort),
        (8, SettingsColumn::Speed),
        (8, SettingsColumn::Approval),
        (12, SettingsColumn::Harness),
        (12, SettingsColumn::Model),
        (12, SettingsColumn::Effort),
        (12, SettingsColumn::Speed),
        (12, SettingsColumn::Approval),
        (8, SettingsColumn::Harness),
    ];
    for (index, (role, column)) in expected.iter().copied().enumerate() {
        if index > 0 {
            press(&mut app, KeyCode::Tab);
        }
        assert_eq!(app.settings.selection, SettingsSelection::Role(role));
        assert_eq!(app.settings.selected_column, column);
    }
    press(&mut app, KeyCode::BackTab);
    assert_eq!(app.settings.selection, SettingsSelection::Role(12));
    assert_eq!(app.settings.selected_column, SettingsColumn::Approval);
    press(&mut app, KeyCode::BackTab);
    assert_eq!(app.settings.selection, SettingsSelection::Role(12));
    assert_eq!(app.settings.selected_column, SettingsColumn::Speed);
    app.settings.selection = SettingsSelection::Role(7);
    app.settings.selected_column = SettingsColumn::Effort;
    press(&mut app, KeyCode::Tab);
    assert_eq!(app.settings.selection, SettingsSelection::Role(7));
    assert_eq!(app.settings.selected_column, SettingsColumn::Speed);

    render_to_text(&mut app, 120, 44);
    let panel = app.layout.role_panels[0];
    let wheel = |app: &mut TuiApp, kind| {
        app.handle_mouse_event_with_channels(
            mouse(kind, panel.x + 4, panel.y + 2),
            &app_tx,
            &log_tx,
        )
        .unwrap();
    };
    app.settings.selection = SettingsSelection::Role(9);
    app.settings.selected_column = SettingsColumn::Effort;
    wheel(&mut app, MouseEventKind::ScrollDown);
    assert_eq!(app.settings.selection, SettingsSelection::Role(10));
    assert_eq!(app.settings.selected_column, SettingsColumn::Effort);
    wheel(&mut app, MouseEventKind::ScrollDown);
    assert_eq!(app.settings.selection, SettingsSelection::Role(11));
    wheel(&mut app, MouseEventKind::ScrollDown);
    assert_eq!(app.settings.selection, SettingsSelection::Role(11));
    wheel(&mut app, MouseEventKind::ScrollUp);
    assert_eq!(app.settings.selection, SettingsSelection::Role(10));
    app.settings.selection = SettingsSelection::Role(13);
    wheel(&mut app, MouseEventKind::ScrollDown);
    assert_eq!(app.settings.selection, SettingsSelection::Role(14));
    wheel(&mut app, MouseEventKind::ScrollUp);
    assert_eq!(app.settings.selection, SettingsSelection::Role(13));

    render_to_text(&mut app, 119, 44);
    assert_eq!(app.settings.layout_mode, SettingsLayoutMode::Stacked);
    app.settings.selection = SettingsSelection::Role(8);
    app.settings.selected_column = SettingsColumn::Speed;
    render_to_text(&mut app, 119, 44);
    let stacked_panel = app.layout.role_panels[0];
    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::ScrollDown,
            stacked_panel.x + 4,
            stacked_panel.y + 2,
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.settings.selection, SettingsSelection::Role(12));
    assert_eq!(app.settings.selected_column, SettingsColumn::Speed);
    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::ScrollDown,
            stacked_panel.x + 4,
            stacked_panel.y + 2,
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.settings.selection, SettingsSelection::Role(9));
    press(&mut app, KeyCode::Right);
    assert_eq!(app.settings.selection, SettingsSelection::Role(9));
    press(&mut app, KeyCode::Left);
    assert_eq!(app.settings.selection, SettingsSelection::Role(9));
    for column in [
        SettingsColumn::Approval,
        SettingsColumn::Harness,
        SettingsColumn::Model,
        SettingsColumn::Effort,
        SettingsColumn::Speed,
        SettingsColumn::Approval,
    ] {
        press(&mut app, KeyCode::Tab);
        assert_eq!(app.settings.selection, SettingsSelection::Role(9));
        assert_eq!(app.settings.selected_column, column);
    }
}

#[test]
fn difficulty_settings_mouse_targets_picker_anchor_and_title_expansion() {
    let (_temp, root) = temp_git_root();
    write_forgra_config(
        &root,
        r#"{
            "harness_profiles": {
                "implement_high": {
                    "harness": "codex",
                    "model": "implement-long-model-value",
                    "effort": "high"
                },
                "review_high": {
                    "harness": "codex",
                    "model": "review-long-model-value",
                    "effort": "high"
                }
            },
            "roles": {
                "implement_high": "implement_high",
                "review_high": "review_high"
            }
        }"#,
    );
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.open_core_tab(MainView::Settings);
    let role_index = |role: HarnessRole| {
        settings_roles()
            .iter()
            .position(|info| info.role == role)
            .unwrap()
    };
    let implement_high = role_index(HarnessRole::ImplementHigh);
    let review_high = role_index(HarnessRole::ReviewHigh);
    render_to_text(&mut app, 120, 44);
    let implement_model = settings_cell_hit(&app, implement_high, SettingsColumn::Model);
    let review_model = settings_cell_hit(&app, review_high, SettingsColumn::Model);
    assert_eq!(implement_model.area.y, review_model.area.y);
    assert!(review_model.area.x > implement_model.area.x);
    let _ = render_to_text(&mut app, 120, 44);
    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            review_model.area.x,
            review_model.area.y,
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.settings.selection, SettingsSelection::Role(review_high));
    assert_eq!(app.settings.selected_column, SettingsColumn::Model);
    assert!(matches!(
        &app.settings.popover,
        Some(SettingsPopover::Model { value, .. })
            if value == "review-long-model-value"
    ));
    let root_area = Rect {
        x: 0,
        y: 0,
        width: 120,
        height: 44,
    };
    let popup = app.settings_popover_rect(40, 6, root_area);
    assert_eq!(popup.x, review_model.area.x.min(root_area.width - 40));
    assert_eq!(popup.y, review_model.area.y.saturating_add(1));
    app.handle_key(
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    app.settings.selection = SettingsSelection::Role(implement_high);
    app.settings.selected_column = SettingsColumn::Model;
    let text = render_to_text(&mut app, 120, 44);
    let panel = app.layout.role_panels[1];
    let title_line = text.lines().nth(panel.y as usize).unwrap();
    assert!(title_line.contains("Plan Difficulty"), "{title_line}");
    assert!(title_line.contains("Implement"), "{title_line}");
    assert!(title_line.contains("7–8"), "{title_line}");
    assert!(title_line.contains("Model"), "{title_line}");
    assert!(
        title_line.contains("implement-long-model-value"),
        "{title_line}"
    );
    assert!(text.contains('\u{2026}'), "{text}");
}

#[test]
fn difficulty_settings_resize_preserves_selection_and_profiles_stay_independent() {
    let (_temp, root) = temp_git_root();
    let (mut app, _app_tx, _log_tx) = test_app_with_channels(root.clone());
    app.open_core_tab(MainView::Settings);
    let role_index = |role: HarnessRole| {
        settings_roles()
            .iter()
            .position(|info| info.role == role)
            .unwrap()
    };
    let implement_high = role_index(HarnessRole::ImplementHigh);
    let review_high = role_index(HarnessRole::ReviewHigh);
    app.settings.selection = SettingsSelection::Role(review_high);
    app.settings.selected_column = SettingsColumn::Speed;
    render_to_text(&mut app, 120, 44);
    assert_eq!(app.settings.layout_mode, SettingsLayoutMode::Paired);
    render_to_text(&mut app, 119, 44);
    assert_eq!(app.settings.layout_mode, SettingsLayoutMode::Stacked);
    assert_eq!(app.settings.selection, SettingsSelection::Role(review_high));
    assert_eq!(app.settings.selected_column, SettingsColumn::Speed);
    let stacked_review = settings_cell_hit(&app, review_high, SettingsColumn::Speed);
    let stacked_implement = settings_cell_hit(&app, implement_high, SettingsColumn::Speed);
    assert!(stacked_review.area.y > stacked_implement.area.y);
    render_to_text(&mut app, 120, 44);
    assert_eq!(app.settings.layout_mode, SettingsLayoutMode::Paired);
    assert_eq!(app.settings.selection, SettingsSelection::Role(review_high));
    let paired_review = settings_cell_hit(&app, review_high, SettingsColumn::Speed);
    let paired_implement = settings_cell_hit(&app, implement_high, SettingsColumn::Speed);
    assert_eq!(paired_review.area.y, paired_implement.area.y);
    assert!(paired_review.area.x > paired_implement.area.x);

    let before_review = app.effective_role_profile(HarnessRole::ReviewHigh);
    let before_raw_review = crate::harness_config::profile_for_role_or_default(
        &app.forgra_config,
        HarnessRole::ReviewHigh,
    );
    app.settings.selection = SettingsSelection::Role(implement_high);
    app.settings.selected_column = SettingsColumn::Model;
    app.settings.popover = Some(SettingsPopover::Model {
        value: "implement-custom".to_owned(),
        selected_entry: None,
    });
    app.handle_settings_popover_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    let implement = app.effective_role_profile(HarnessRole::ImplementHigh);
    let review = app.effective_role_profile(HarnessRole::ReviewHigh);
    assert_eq!(implement.model.as_deref(), Some("implement-custom"));
    assert_eq!(review, before_review);
    let saved = crate::harness_config::load_validated_forgra_config(&root).unwrap();
    let saved_review =
        crate::harness_config::profile_for_role_or_default(&saved, HarnessRole::ReviewHigh);
    assert_eq!(saved_review, before_raw_review);

    app.settings.selection = SettingsSelection::Role(review_high);
    app.settings.selected_column = SettingsColumn::Model;
    app.settings.popover = Some(SettingsPopover::Model {
        value: "review-custom".to_owned(),
        selected_entry: None,
    });
    app.handle_settings_popover_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    let implement = app.effective_role_profile(HarnessRole::ImplementHigh);
    let review = app.effective_role_profile(HarnessRole::ReviewHigh);
    assert_eq!(implement.model.as_deref(), Some("implement-custom"));
    assert_eq!(review.model.as_deref(), Some("review-custom"));
    let saved = crate::harness_config::load_validated_forgra_config(&root).unwrap();
    let saved_implement =
        crate::harness_config::profile_for_role_or_default(&saved, HarnessRole::ImplementHigh);
    assert_eq!(saved_implement.model.as_deref(), Some("implement-custom"));
    let saved_review =
        crate::harness_config::profile_for_role_or_default(&saved, HarnessRole::ReviewHigh);
    assert_eq!(saved_review.model.as_deref(), Some("review-custom"));
}

#[test]
fn difficulty_settings_width_boundaries_align_scores() {
    let (_temp, root) = temp_git_root();
    let mut app = test_app(root);
    app.open_core_tab(MainView::Settings);
    let implement_high = settings_roles()
        .iter()
        .position(|info| info.role == HarnessRole::ImplementHigh)
        .unwrap();
    let review_high = settings_roles()
        .iter()
        .position(|info| info.role == HarnessRole::ReviewHigh)
        .unwrap();
    let _guard = super::super::guarded_fs::forbid_io();
    for target in [54u16, 55, 79, 80, 81, 120] {
        let mut rendered = None;
        let mut seen = Vec::new();
        for terminal_width in 40..=200 {
            let buffer = render_to_buffer(&mut app, terminal_width, 44);
            let difficulty_panel = app.layout.role_panels[1];
            let usable = difficulty_panel.width.saturating_sub(2);
            if !seen.contains(&usable) {
                seen.push(usable);
            }
            if usable == target {
                rendered = Some((buffer, difficulty_panel));
                break;
            }
        }
        let (buffer, panel) =
            rendered.unwrap_or_else(|| panic!("usable width {target}; seen {seen:?}"));
        let general_panel = app.layout.role_panels[0];
        assert!(general_panel.y < panel.y);
        assert_eq!(general_panel.y + general_panel.height, panel.y);
        assert_eq!(general_panel.width.saturating_sub(2), target);
        assert_eq!(panel.width.saturating_sub(2), target);
        let title = buffer_row_text(&buffer, panel.y, panel.x + 1, panel.width - 2);
        assert!(title.contains("Plan Difficulty"), "{title}");
        let inner_y = panel.y + 1;
        let row = |offset: usize| {
            buffer_row_text(
                &buffer,
                inner_y + offset as u16,
                panel.x + 1,
                panel.width - 2,
            )
        };
        if target >= 80 {
            assert_eq!(app.settings.layout_mode, SettingsLayoutMode::Paired);
            assert_eq!(panel.height, 8);
            let header_top = row(0);
            assert!(header_top.contains("Implement"), "{header_top}");
            assert!(header_top.contains('\u{2502}'), "{header_top}");
            assert!(header_top.contains("Review"), "{header_top}");
            let header_fields = row(1);
            assert_eq!(header_fields.matches("Tier").count(), 0, "{header_fields}");
            assert_eq!(header_fields.matches("Score").count(), 1, "{header_fields}");
            let score_x = header_fields.find("Score").unwrap();
            if target == 80 {
                assert_eq!(score_x, 0, "{header_fields}");
                assert!(header_fields.starts_with("Score "), "{header_fields}");
                for (role_index, expected_widths) in [
                    (implement_high, [7u16, 8, 6, 5, 5]),
                    (review_high, [7u16, 8, 6, 5, 5]),
                ] {
                    for (column, expected_width) in [
                        SettingsColumn::Harness,
                        SettingsColumn::Model,
                        SettingsColumn::Effort,
                        SettingsColumn::Speed,
                        SettingsColumn::Approval,
                    ]
                    .into_iter()
                    .zip(expected_widths)
                    {
                        let hit = settings_cell_hit(&app, role_index, column);
                        assert_eq!(hit.area.width, expected_width, "{column:?} at {target}");
                    }
                }
            }
            for (rank, range) in ["9–10", "7–8", "4–6", "1–3"].into_iter().enumerate() {
                let line = row(2 + rank);
                assert!(line.starts_with(range), "{line}");
                assert_eq!(
                    line.get(score_x..score_x + range.len()),
                    Some(range),
                    "width {target}: {line}"
                );
                assert!(!line.contains(&format!("({range})")), "{line}");
            }
        } else {
            assert_eq!(app.settings.layout_mode, SettingsLayoutMode::Stacked);
            assert_eq!(panel.height, 11);
            let header_fields = row(0);
            assert!(!header_fields.contains("Tier"), "{header_fields}");
            assert!(header_fields.contains("Role"), "{header_fields}");
            let score_x = header_fields.find("Score").expect("Score header");
            assert_eq!(header_fields.matches("Score").count(), 1, "{header_fields}");
            for (rank, range) in ["9–10", "7–8", "4–6", "1–3"].into_iter().enumerate() {
                let implement = row(1 + rank * 2);
                let review = row(2 + rank * 2);
                assert!(implement.starts_with(range), "{implement}");
                assert_eq!(
                    implement.get(score_x..score_x + range.len()),
                    Some(range),
                    "width {target}: {implement}"
                );
                assert!(implement.contains("Implement"), "{implement}");
                assert!(!review.contains(range), "{review}");
                assert!(review.contains("Review"), "{review}");
            }
        }
    }
    render_to_text(&mut app, 120, 44);
    let general_panel = app.layout.role_panels[0];
    app.settings.selection = SettingsSelection::Role(0);
    app.settings.selected_column = SettingsColumn::Model;
    let text = render_to_text(&mut app, 120, 44);
    let title_line = text.lines().nth(general_panel.y as usize).unwrap();
    assert!(
        title_line.contains("Settings · General · git · Model:"),
        "{title_line}"
    );
    assert!(title_line.contains("Astra 6.3"), "{title_line}");
}

#[test]
fn difficulty_settings_short_terminal_prioritizes_selected_and_keeps_neighbors() {
    let (_temp, root) = temp_git_root();
    let mut app = test_app(root);
    app.open_core_tab(MainView::Settings);
    let _guard = super::super::guarded_fs::forbid_io();
    for (selection, selected_role) in [
        (SettingsSelection::Role(0), Some(0usize)),
        (SettingsSelection::Role(15), Some(15usize)),
        (
            SettingsSelection::Action(SettingsAction::ReviewEffort),
            None,
        ),
    ] {
        app.settings.selection = selection;
        for terminal_height in [20u16, 24, 28, 29] {
            let buffer = render_to_buffer(&mut app, 120, terminal_height);
            let general_panel = app.layout.role_panels[0];
            let difficulty_panel = app.layout.role_panels[1];
            let preference_panel = app.layout.preference_panels[0];
            assert!(general_panel.height > 0, "{terminal_height}");
            assert!(difficulty_panel.height > 0, "{terminal_height}");
            assert!(preference_panel.height > 0, "{terminal_height}");
            assert_eq!(general_panel.y + general_panel.height, difficulty_panel.y);
            assert_eq!(
                difficulty_panel.y + difficulty_panel.height,
                preference_panel.y
            );
            let selected_height =
                if selected_role.is_some_and(|role| settings_general_role_index(role).is_some()) {
                    general_panel.height
                } else if selected_role.is_some() {
                    difficulty_panel.height
                } else {
                    preference_panel.height
                };
            // The selected panel grows toward its natural content height
            // first. At this width the minimum heights are 4, 5 and 4 for
            // General, Difficulty and Preferences, their natural heights
            // are 11, 8 and 16, and the settings content area is six rows
            // shorter than the terminal.
            let content_height = terminal_height - 6;
            let remaining_after_mins = content_height.saturating_sub(13);
            let (min_height, max_growth) =
                if selected_role.is_some_and(|role| settings_general_role_index(role).is_some()) {
                    (4, 7)
                } else if selected_role.is_some() {
                    (5, 3)
                } else {
                    (4, 12)
                };
            let expected_selected = min_height + max_growth.min(remaining_after_mins);
            assert_eq!(
                selected_height, expected_selected,
                "selected panel not prioritized at {terminal_height}"
            );
            // Available height is redistributed among the three panels
            // instead of a fourth panel.
            assert_eq!(
                general_panel.height + difficulty_panel.height + preference_panel.height,
                content_height,
                "panel heights at {terminal_height}"
            );
            for (panel, role_indices) in [
                (&general_panel, settings_general_role_indices()),
                (
                    &difficulty_panel,
                    settings_roles()
                        .iter()
                        .enumerate()
                        .filter_map(|(index, _)| settings_role_position(index).map(|_| index))
                        .collect::<Vec<_>>(),
                ),
            ] {
                let has_data = app.layout.main_content_hits.iter().any(|hit| {
                    hit.area.y > panel.y
                        && hit.area.y < panel.y + panel.height - 1
                        && matches!(
                            hit.kind,
                            MainContentHitKind::SettingsCell { role_index, .. }
                                if role_indices.contains(&role_index)
                        )
                });
                assert!(has_data, "neighbor panel missing data at {terminal_height}");
            }
            let has_preference = app.layout.main_content_hits.iter().any(|hit| {
                hit.area.y > preference_panel.y
                    && hit.area.y < preference_panel.y + preference_panel.height - 1
                    && matches!(hit.kind, MainContentHitKind::SettingsAction(_))
            });
            assert!(
                has_preference,
                "preferences missing control at {terminal_height}"
            );
            if let Some(role) = selected_role {
                assert!(app.layout.main_content_hits.iter().any(|hit| {
                    matches!(
                        hit.kind,
                        MainContentHitKind::SettingsCell { role_index, .. } if role_index == role
                    )
                }));
            }
            let text = buffer_to_text(&buffer);
            assert!(
                !text.contains("Files & Status"),
                "{terminal_height}: {text}"
            );
            assert!(!text.contains("Config files"), "{terminal_height}: {text}");
        }
    }
}

#[test]
fn settings_general_omits_files_status_and_renders_without_io() {
    let (_temp, root) = temp_git_root();
    let mut app = test_app(root);
    app.open_core_tab(MainView::Settings);
    let removed = [
        "Files & Status",
        "Config files",
        "Runtime files",
        "Preferences panes",
    ];
    let _guard = super::super::guarded_fs::forbid_io();
    for role_index in 0..settings_roles().len() {
        app.settings.selection = SettingsSelection::Role(role_index);
        for (width, height) in [(48, 16), (80, 30), (120, 44), (160, 50)] {
            let cold = buffer_to_text(&render_to_buffer(&mut app, width, height));
            let warm = buffer_to_text(&render_to_buffer(&mut app, width, height));
            assert_eq!(cold, warm, "role {role_index} {width}x{height}");
            for text in [&cold, &warm] {
                let normalized = text.split_whitespace().collect::<Vec<_>>().join(" ");
                for fragment in removed {
                    assert!(
                        !normalized.contains(fragment),
                        "role {role_index} {width}x{height} still contains {fragment:?}: {normalized}"
                    );
                }
            }
        }
    }
    for (width, height) in [(120, 44), (140, 48), (160, 50)] {
        app.settings.selection = SettingsSelection::Role(0);
        let buffer = render_to_buffer(&mut app, width, height);
        let text = buffer_to_text(&buffer);
        assert!(!text.contains("Files & Status"), "{width}x{height}: {text}");
        assert_eq!(app.layout.role_panels[0].height, 11, "{width}x{height}");
        assert_eq!(app.layout.role_panels[1].height, 8, "{width}x{height}");
        let preferences = app.layout.preference_panels[0];
        assert_eq!(preferences.height, 18, "{width}x{height}");
        // Surplus height stays blank below Preferences.
        assert!(
            preferences.y + preferences.height < height,
            "{width}x{height}: {text}"
        );
        let below = buffer_row_text(
            &buffer,
            preferences.y + preferences.height,
            preferences.x,
            preferences.width,
        );
        assert_eq!(below.trim(), "", "{width}x{height}: {below:?}");
    }
}

#[test]
fn difficulty_settings_short_terminal_redistributes_height_and_caps_panels() {
    let (_temp, root) = temp_git_root();
    let mut app = test_app(root);
    app.open_core_tab(MainView::Settings);
    app.settings.selection = SettingsSelection::Role(0);
    let _guard = super::super::guarded_fs::forbid_io();
    let buffer = render_to_buffer(&mut app, 120, 28);
    let general = app.layout.role_panels[0];
    let difficulty = app.layout.role_panels[1];
    let preferences = app.layout.preference_panels[0];
    assert_eq!(general.height, 11);
    assert_eq!(difficulty.height, 7);
    assert_eq!(preferences.height, 4);
    let text = buffer_to_text(&buffer);
    assert!(!text.contains("Files & Status"), "{text}");
    assert!(!text.contains("Config files"), "{text}");

    render_to_buffer(&mut app, 120, 47);
    assert_eq!(app.layout.role_panels[1].height, 8);
    assert_eq!(app.layout.preference_panels[0].height, 18);
    let preferences = app.layout.preference_panels[0];
    assert!(preferences.y + preferences.height < 47);

    render_to_buffer(&mut app, 120, 60);
    assert_eq!(app.layout.role_panels[1].height, 8);
    assert_eq!(app.layout.preference_panels[0].height, 18);
    let preferences = app.layout.preference_panels[0];
    assert!(preferences.y + preferences.height < 60);
}

#[test]
fn difficulty_settings_isolated_stacked_review_row_repeats_score() {
    let (_temp, root) = temp_git_root();
    let mut app = test_app(root);
    app.open_core_tab(MainView::Settings);
    app.settings.selection = SettingsSelection::Role(15);
    app.settings.selected_column = SettingsColumn::Harness;
    let _guard = super::super::guarded_fs::forbid_io();
    let mut found = false;
    for terminal_height in 12..=36 {
        let buffer = render_to_buffer(&mut app, 119, terminal_height);
        assert_eq!(app.settings.layout_mode, SettingsLayoutMode::Stacked);
        let panel = app.layout.role_panels[1];
        let inner_y = panel.y + 1;
        let rows = inner_y..panel.y + panel.height.saturating_sub(1);
        let Some(review_hit) = app.layout.main_content_hits.iter().find(|hit| {
            matches!(
                hit.kind,
                MainContentHitKind::SettingsCell {
                    role_index: 15,
                    column: SettingsColumn::Harness
                }
            ) && rows.contains(&hit.area.y)
        }) else {
            continue;
        };
        let header = buffer_row_text(&buffer, inner_y, panel.x + 1, panel.width - 2);
        let Some(score_x) = header.find("Score") else {
            continue;
        };
        let implement_low_visible = (inner_y + 1..review_hit.area.y).any(|y| {
            let line = buffer_row_text(&buffer, y, panel.x + 1, panel.width - 2);
            line.starts_with("1–3") && line.contains("Implement")
        });
        if implement_low_visible {
            continue;
        }
        found = true;
        let review_line = buffer_row_text(&buffer, review_hit.area.y, panel.x + 1, panel.width - 2);
        assert!(review_line.starts_with("1–3"), "{review_line}");
        assert_eq!(
            review_line.get(score_x..score_x + "1–3".len()),
            Some("1–3"),
            "{review_line}"
        );
        assert!(review_line.contains("Review"), "{review_line}");
        break;
    }
    assert!(
        found,
        "expected an isolated Review row in a short stacked panel"
    );
}

#[test]
fn workflow_composer_codex_switch_keeps_effort_inherited_and_caches_target_settings() {
    let (_temp, root) = temp_git_root();
    let nested = root.join("nested");
    fs::create_dir_all(&nested).unwrap();
    init_git_repo(&nested);
    write_forgra_config(
        &nested,
        r#"{
            "harness_profiles": {"git": {"harness": "antigravity", "model": "Gemini 3.5 Flash", "effort": "Low"}},
            "roles": {"git": "git"}
        }"#,
    );
    let catalog = serde_json::from_value(json!({"harnesses": {"codex": {"models": [
        {"value": "gpt-6.2-sol", "efforts": ["high", "medium"]},
        {"value": "limited", "efforts": ["medium"]}
    ]}}}))
    .unwrap();
    crate::harness_catalog::save_tui_model_catalog(&nested, &catalog).unwrap();

    let mut app = test_app(root);
    app.explorer.replace_rows(vec![ExplorerRow {
        name: "nested".to_owned(),
        path: nested.clone(),
        depth: 0,
        is_dir: true,
        expanded: false,
    }]);
    app.set_target_from_selected_explorer();
    let workflow_id = app.composer.workflow_id.clone();
    let graph = app.workflow_graph_for_id(&workflow_id).unwrap();
    let git_step = graph.step("git").unwrap();

    // Remove .forgra inside the target repo after selection: preview redraws must use
    // the cached target settings without reading disk during rendering.
    fs::remove_dir_all(nested.join(".forgra")).unwrap();
    let before_switch = app.effective_workflow_step_profile(&workflow_id, git_step);
    assert_eq!(before_switch.harness, HarnessKind::Antigravity);
    assert_eq!(before_switch.model.as_deref(), Some("Gemini 3.5 Flash"));

    // Switch workflow Git step from Antigravity to Codex: model and effort stay inherited (None),
    // and Antigravity's model / effort are discarded.
    let codex_idx = settings_harness_entries()
        .iter()
        .position(|h| *h == HarnessKind::Codex)
        .unwrap();
    app.composer.popover = Some(ComposerPopover::WorkflowHarness {
        step_id: "git".to_owned(),
        selected: codex_idx,
    });
    app.handle_composer_popover_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    let saved = app.workflow_node_override(&workflow_id, "git").unwrap();
    assert_eq!(saved.harness, Some(HarnessKind::Codex));
    assert_eq!(saved.model, None);
    assert_eq!(saved.effort, None);
    let switched = app.effective_workflow_step_profile(&workflow_id, git_step);
    assert_eq!(switched.harness, HarnessKind::Codex);
    assert_eq!(switched.model.as_deref(), Some("gpt-6.3-astra"));
    assert_eq!(switched.effort.as_deref(), Some("low"));

    // Now pick a model supporting only "medium": because effort remained inherited, it falls back to "medium".
    app.composer.popover = Some(ComposerPopover::WorkflowModel {
        step_id: "git".to_owned(),
        value: "limited".to_owned(),
        selected_entry: None,
    });
    app.handle_composer_popover_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    let limited = app.effective_workflow_step_profile(&workflow_id, git_step);
    assert_eq!(limited.model.as_deref(), Some("limited"));
    assert_eq!(limited.effort.as_deref(), Some("medium"));
}

#[test]
fn settings_shared_codex_profile_keeps_git_defaults_when_editing_review_approval() {
    let (_temp, root) = temp_root();
    write_forgra_config(
        &root,
        r#"{
            "harness_profiles": {
                "shared": { "harness": "codex" }
            },
            "roles": {
                "git": "shared",
                "review": "shared"
            }
        }"#,
    );
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    app.open_core_tab(MainView::Settings);
    let review_idx = settings_roles()
        .iter()
        .position(|info| info.role == HarnessRole::ReviewHigh)
        .unwrap();
    app.settings.selection = SettingsSelection::Role(review_idx);
    app.settings.selected_column = SettingsColumn::Approval;
    app.settings.popover = Some(SettingsPopover::Approval {
        selected: settings_approval_entries()
            .iter()
            .position(|p| *p == ApprovalPolicy::FullAccess)
            .unwrap(),
    });
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    let saved: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(forgra_config_path(&root)).unwrap()).unwrap();
    assert_eq!(
        saved["harness_profiles"]["review_high"]["approval_policy"],
        "full_access"
    );
    assert!(saved["harness_profiles"]["shared"].get("model").is_none());
    assert!(saved["harness_profiles"]["shared"].get("effort").is_none());

    let git_effective = app.effective_role_profile(HarnessRole::Git);
    assert_eq!(git_effective.model.as_deref(), Some("gpt-6.3-astra"));
    assert_eq!(git_effective.effort.as_deref(), Some("low"));
    let review_effective = app.effective_role_profile(HarnessRole::ReviewHigh);
    assert_eq!(review_effective.model.as_deref(), Some("gpt-6.3-astra"));
    assert_eq!(review_effective.effort.as_deref(), Some("medium"));
}

#[test]
fn removed_harness_settings_block_tui_launch_until_manually_corrected() {
    let (_temp, root) = temp_root();
    let (_target_temp, target) = crate::test_support::temp_git_repo();
    let mut app = test_app(root.clone());
    let (app_tx, _app_rx) = mpsc::unbounded_channel();
    let (log_tx, _log_rx) = mpsc::unbounded_channel();
    clear_startup_tab(&mut app);
    app.command_palette = None;
    for (path, setting, stale) in [
        (
            crate::harness_config::config_path(&root),
            "harness_profiles.plan.harness",
            r#"{"harness_profiles":{"plan":{"harness":"fake_claude"}}}"#,
        ),
        (
            tui_config_path(&root),
            "composer.interactive_harness",
            r#"{"composer":{"interactive_harness":"fake_claude"}}"#,
        ),
        (
            tui_config_path(&root),
            "composer.targets.fake_claude",
            r#"{"composer":{"targets":{"fake_claude":{"model":"sonnet"}}}}"#,
        ),
    ] {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, stale).unwrap();
        let startup = TuiApp::new(root.clone()).unwrap();
        assert!(startup.config_warning.as_deref().unwrap().contains(setting));
        app.launch_start_run(
            "ask".into(),
            WorkflowInput {
                user_prompt: "Describe this repository".into(),
                target: target.clone(),
                input: None,
                image_attachments: vec![],
            },
            None,
            TaskOptions::default(),
            &app_tx,
            &log_tx,
        );
        assert!(app.error_message.take().unwrap().contains(setting));
        assert!(load_recent_tasks(&root).unwrap().is_empty());
        let options = InteractiveLaunchOptions {
            opencode_approval: None,
            permissions: None,
            agent_selection: None,
            provider_command: false,
            text_files: vec![],
            review: None,
            compact: false,
            selections: None,
            native_thread: None,
            display_prompt: None,
            submitted: None,
            preset: InteractivePreset::Default,
            prompt: "hello".to_owned(),
            skill: None,
            harness_options: HarnessOptions::default(),
            image_attachments: vec![],
        };
        app.open_native_chat(InteractiveHarness::Codex, options, &app_tx, None);
        let error = app.error_message.take().expect("blocked native chat");
        assert!(error.contains(path.as_str()), "{error}");
        assert!(error.contains(setting), "{error}");
        assert!(app.tabs.is_empty());
        assert_eq!(fs::read_to_string(&path).unwrap(), stale);
        fs::write(&path, "{}").unwrap();
    }
    let config_path = crate::harness_config::config_path(&root);
    fs::write(&config_path, [0xff]).unwrap();
    assert!(TuiApp::new(root.clone()).is_ok());
    assert_eq!(fs::read(&config_path).unwrap(), [0xff]);
    fs::write(config_path, "{}").unwrap();
    assert!(TuiApp::new(root).is_ok());
}

#[test]
fn settings_opens_from_rail_above_bottom_hit() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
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

#[test]
fn mouse_click_selects_settings_cells_and_run_actions() {
    let (_temp, root) = temp_root();
    let task_id = uuid::Uuid::new_v4();
    write_task_with_id(&root, task_id, "mouse-run", TaskStatus::Completed);
    fs::write(
        task_root(&root, task_id).join("final.patch"),
        "diff --git a/a b/a\n",
    )
    .unwrap();
    write_task_delivery_queue_item(&root, task_id, QueueItemStatus::Cancelled);
    let mut app = test_app(root);

    app.open_core_tab(MainView::Settings);
    render_to_text(&mut app, 140, 28);
    let settings = main_hit(&app, |kind| {
        matches!(
            kind,
            MainContentHitKind::SettingsCell {
                role_index: 1,
                column: SettingsColumn::Model
            }
        )
    });
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        settings.area.x,
        settings.area.y,
    ));
    assert_eq!(app.settings.selection, SettingsSelection::Role(1));
    assert_eq!(app.settings.selected_column, SettingsColumn::Model);
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        settings.area.x,
        settings.area.y,
    ));
    assert!(matches!(
        app.settings.popover,
        Some(SettingsPopover::Model { .. })
    ));

    app.settings.popover = None;
    app.open_core_tab(MainView::Dashboard);
    app.selected_task_card = Some(TaskCardSelection::Recent(task_id));
    render_to_text(&mut app, 140, 28);
    let apply = main_hit(&app, |kind| {
        matches!(
            kind,
            MainContentHitKind::DashboardAction {
                selection: TaskCardSelection::Recent(id),
                action: DashboardCardAction::Apply,
            } if *id == task_id
        )
    });
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        apply.area.x,
        apply.area.y,
    ));
    assert!(matches!(
        app.confirmation.as_ref().map(|(_, action)| action),
        Some(ConfirmAction::ApplyFinal { task_id: id }) if *id == task_id
    ));
}

#[test]
fn activity_rail_settings_click_opens_settings_tab() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.reveal_side_panel(SidePanel::Git);
    render_to_text(&mut app, 100, 20);
    let hit = app
        .layout
        .activity_rail_hits
        .iter()
        .find(|hit| hit.item == ActivityRailItem::Settings)
        .unwrap()
        .clone();

    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        app.layout.activity_rail.unwrap().x,
        hit.y,
    ));

    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Core(MainView::Settings))
    ));
    assert_eq!(app.focus_pane, FocusPane::Main);
    assert!(app.side_panel_visible);
    assert_eq!(app.active_side_panel, SidePanel::Git);

    let buffer = render_to_buffer(&mut app, 100, 20);
    for item in [
        ActivityRailItem::Settings,
        ActivityRailItem::Explorer,
        ActivityRailItem::Git,
    ] {
        assert_eq!(
            activity_rail_item_is_active(&app, &buffer, item),
            item == ActivityRailItem::Settings
        );
    }
}

#[test]
fn activity_rail_side_panel_clicks_from_settings_keep_main_tab() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.open_core_tab(MainView::Settings);

    for (item, panel) in [
        (ActivityRailItem::Explorer, SidePanel::Explorer),
        (ActivityRailItem::Git, SidePanel::Git),
        (ActivityRailItem::Backlog, SidePanel::Backlog),
    ] {
        app.set_side_panel_visible(false);
        app.focus_pane = FocusPane::Main;
        render_to_text(&mut app, 100, 20);
        let hit = app
            .layout
            .activity_rail_hits
            .iter()
            .find(|hit| hit.item == item)
            .unwrap()
            .clone();

        app.handle_mouse_event(mouse(
            MouseEventKind::Down(MouseButton::Left),
            app.layout.activity_rail.unwrap().x,
            hit.y,
        ));

        assert!(app.side_panel_visible);
        assert_eq!(app.active_side_panel, panel);
        assert_eq!(app.focus_pane, FocusPane::Side);
        assert!(matches!(
            active_tab_kind(&app),
            Some(MainTabKind::Core(MainView::Settings))
        ));

        let buffer = render_to_buffer(&mut app, 100, 20);
        assert!(activity_rail_item_is_active(&app, &buffer, item));
        assert!(!activity_rail_item_is_active(
            &app,
            &buffer,
            ActivityRailItem::Settings
        ));
    }
}

#[test]
fn activity_rail_settings_highlight_returns_with_main_focus() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.open_core_tab(MainView::Settings);
    render_to_text(&mut app, 100, 20);
    let git_hit = app
        .layout
        .activity_rail_hits
        .iter()
        .find(|hit| hit.item == ActivityRailItem::Git)
        .unwrap()
        .clone();

    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        app.layout.activity_rail.unwrap().x,
        git_hit.y,
    ));
    assert_eq!(app.focus_pane, FocusPane::Side);
    let buffer = render_to_buffer(&mut app, 100, 20);
    assert!(activity_rail_item_is_active(
        &app,
        &buffer,
        ActivityRailItem::Git
    ));

    app.handle_key(
        KeyEvent::new(KeyCode::F(6), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(app.focus_pane, FocusPane::Main);
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Core(MainView::Settings))
    ));
    let buffer = render_to_buffer(&mut app, 100, 20);
    assert!(activity_rail_item_is_active(
        &app,
        &buffer,
        ActivityRailItem::Settings
    ));
    assert!(!activity_rail_item_is_active(
        &app,
        &buffer,
        ActivityRailItem::Git
    ));
}

#[test]
fn review_inherits_negotiated_antigravity_settings() {
    let (_tmp, root) = temp_root();
    let (mut app, tx, logs) = test_app_with_channels(root.clone());
    app.captured_chat_launches = Some(vec![]);
    app.open_chat_draft(
        InteractiveHarness::Antigravity,
        InteractivePreset::Default,
        0,
    );
    let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
    app.composer.set_prompt("First message".into());
    app.handle_key(enter, &tx, &logs).unwrap();
    let id = app.active_pane_tab_id().unwrap();
    app.handle_codex_session_event(
        id,
        CodexSessionEvent::AcpOpened {
            session: crate::acp::Session {
                provider: Some(HarnessKind::Antigravity),
                session_id: "original".into(),
                cwd: root,
                images: None,
                commands: serde_json::Value::Null,
                copilot: None, writable_agent: None,
                last_session_usd: None, opencode_context: None,
                completed_compaction_ids: Default::default(),
                config: json!([
                    {"id":"model","currentValue":"carbon","options":[{"value":"carbon","name":"Gemini 4 Carbon"}]},
                    {"id":"thought_level","currentValue":"low","options":[{"value":"low","name":"Low"}]}
                ]),
            },
        },
    );
    app.composer.set_prompt("/review inspect changes".into());
    app.handle_key(enter, &tx, &logs).unwrap();
    let options = &app.captured_chat_launches.as_ref().unwrap()[1].harness_options;
    assert_eq!(options.model.as_deref(), Some("Gemini 4 Carbon"));
    assert_eq!(options.effort.as_deref(), Some("Low"));
}

fn settings_role_index_for(role: HarnessRole) -> usize {
    settings_roles()
        .iter()
        .position(|info| info.role == role)
        .expect("settings role")
}

fn render_settings_at_usable_width(app: &mut TuiApp, target: u16, height: u16) -> Buffer {
    let mut tried = Vec::new();
    for terminal_width in [target.saturating_add(40), target.saturating_add(7)] {
        if terminal_width < 20 {
            continue;
        }
        let buffer = render_to_buffer(app, terminal_width, height);
        let usable = app.layout.role_panels[0].width.saturating_sub(2);
        tried.push((terminal_width, usable));
        if usable == target {
            assert_eq!(app.layout.role_panels[1].width.saturating_sub(2), target);
            return buffer;
        }
    }
    for terminal_width in 20..=target.saturating_add(100) {
        if tried.iter().any(|(width, _)| *width == terminal_width) {
            continue;
        }
        let buffer = render_to_buffer(app, terminal_width, height);
        let usable = app.layout.role_panels[0].width.saturating_sub(2);
        if usable == target {
            assert_eq!(app.layout.role_panels[1].width.saturating_sub(2), target);
            return buffer;
        }
    }
    panic!("no settings layout with usable width {target}; tried {tried:?}");
}

fn settings_relative_cell(
    app: &TuiApp,
    panel: Rect,
    role_index: usize,
    column: SettingsColumn,
) -> (u16, u16) {
    let hit = settings_cell_hit(app, role_index, column);
    (hit.area.x.saturating_sub(panel.x + 1), hit.area.width)
}

pub(super) fn settings_role_cell_areas(app: &TuiApp, role_index: usize) -> [Rect; 5] {
    [
        SettingsColumn::Harness,
        SettingsColumn::Model,
        SettingsColumn::Effort,
        SettingsColumn::Speed,
        SettingsColumn::Approval,
    ]
    .map(|column| settings_cell_hit(app, role_index, column).area)
}

fn write_shared_settings_profile(root: &camino::Utf8Path, profile: serde_json::Value) {
    let mut roles = json!({});
    for info in settings_roles() {
        roles[info.id] = json!("shared");
    }
    write_forgra_config(
        root,
        &json!({"harness_profiles": {"shared": profile}, "roles": roles}).to_string(),
    );
}

fn write_wide_group_fixture(root: &camino::Utf8Path) {
    write_forgra_config(
        root,
        r#"{
            "harness_profiles": {
                "general_wide": {
                    "harness": "codex",
                    "model": "general-model-wide",
                    "effort": "xhigh",
                    "codex_service_tier": "ultrafast",
                    "approval_policy": "ask_user"
                },
                "implement_wide": {
                    "harness": "codex",
                    "model": "impl-mode",
                    "effort": "xhigh",
                    "codex_service_tier": "fast",
                    "approval_policy": "ask_user"
                },
                "review_wide": {
                    "harness": "codex",
                    "model": "rev",
                    "effort": "medium",
                    "codex_service_tier": "standard",
                    "approval_policy": "ask_user"
                }
            },
            "roles": {
                "git": "general_wide",
                "git_conflict_resolution": "general_wide",
                "ask": "general_wide",
                "explain": "general_wide",
                "plan": "general_wide",
                "replan": "general_wide",
                "refactor": "general_wide",
                "implement_xhigh": "implement_wide",
                "implement_high": "implement_wide",
                "implement_medium": "implement_wide",
                "implement_low": "implement_wide",
                "review_xhigh": "review_wide",
                "review_high": "review_wide",
                "review_medium": "review_wide",
                "review_low": "review_wide"
            }
        }"#,
    );
}

#[test]
fn settings_layouts_preserve_baseline_below_wide_breakpoint() {
    let (_temp, root) = temp_git_root();
    let mut app = test_app(root);
    app.open_core_tab(MainView::Settings);
    let implement_xhigh = settings_role_index_for(HarnessRole::ImplementXHigh);
    let review_xhigh = settings_role_index_for(HarnessRole::ReviewXHigh);
    let _guard = super::super::guarded_fs::forbid_io();
    struct LayoutCase {
        target: u16,
        mode: SettingsLayoutMode,
        score_visible: bool,
        general: [(u16, u16); 5],
        implement: [(u16, u16); 5],
        review: [(u16, u16); 5],
    }
    let cases = [
        LayoutCase {
            target: 54,
            mode: SettingsLayoutMode::Stacked,
            score_visible: true,
            general: [(1, 8), (10, 5), (16, 6), (23, 9), (33, 21)],
            implement: [(16, 7), (24, 8), (33, 6), (40, 5), (46, 8)],
            review: [(16, 7), (24, 8), (33, 6), (40, 5), (46, 8)],
        },
        LayoutCase {
            target: 55,
            mode: SettingsLayoutMode::Stacked,
            score_visible: true,
            general: [(1, 9), (11, 5), (17, 6), (24, 9), (34, 21)],
            implement: [(16, 8), (25, 8), (34, 6), (41, 5), (47, 8)],
            review: [(16, 8), (25, 8), (34, 6), (41, 5), (47, 8)],
        },
        LayoutCase {
            target: 79,
            mode: SettingsLayoutMode::Stacked,
            score_visible: true,
            general: [(23, 11), (35, 5), (41, 6), (48, 9), (58, 21)],
            implement: [(16, 11), (28, 17), (46, 6), (53, 9), (63, 16)],
            review: [(16, 11), (28, 17), (46, 6), (53, 9), (63, 16)],
        },
        LayoutCase {
            target: 80,
            mode: SettingsLayoutMode::Paired,
            score_visible: true,
            general: [(24, 11), (36, 5), (42, 6), (49, 9), (59, 21)],
            implement: [(6, 7), (14, 8), (23, 6), (30, 5), (36, 5)],
            review: [(44, 7), (52, 8), (61, 6), (68, 5), (74, 5)],
        },
        LayoutCase {
            target: 81,
            mode: SettingsLayoutMode::Paired,
            score_visible: true,
            general: [(25, 11), (37, 5), (43, 6), (50, 9), (60, 21)],
            implement: [(6, 7), (14, 8), (23, 6), (30, 5), (36, 6)],
            review: [(45, 7), (53, 8), (62, 6), (69, 5), (75, 6)],
        },
        LayoutCase {
            target: 109,
            mode: SettingsLayoutMode::Paired,
            score_visible: true,
            general: [(25, 11), (37, 5), (43, 6), (50, 9), (60, 21)],
            implement: [(6, 11), (18, 8), (27, 6), (34, 9), (44, 12)],
            review: [(59, 11), (71, 8), (80, 6), (87, 9), (97, 12)],
        },
    ];
    let columns = [
        SettingsColumn::Harness,
        SettingsColumn::Model,
        SettingsColumn::Effort,
        SettingsColumn::Speed,
        SettingsColumn::Approval,
    ];
    for LayoutCase {
        target,
        mode: expected_mode,
        score_visible,
        general: expected_general,
        implement: expected_implement,
        review: expected_review,
    } in cases
    {
        let buffer = render_settings_at_usable_width(&mut app, target, 44);
        assert_eq!(app.settings.layout_mode, expected_mode, "usable {target}");
        let general_panel = app.layout.role_panels[0];
        let difficulty_panel = app.layout.role_panels[1];
        assert_eq!(general_panel.width - 2, target);
        assert_eq!(difficulty_panel.width - 2, target);
        for (column, expected) in columns.into_iter().zip(expected_general) {
            assert_eq!(
                settings_relative_cell(&app, general_panel, 0, column),
                expected,
                "general {column:?} at usable {target}"
            );
        }
        for (column, expected) in columns.into_iter().zip(expected_implement) {
            assert_eq!(
                settings_relative_cell(&app, difficulty_panel, implement_xhigh, column),
                expected,
                "implement {column:?} at usable {target}"
            );
        }
        for (column, expected) in columns.into_iter().zip(expected_review) {
            assert_eq!(
                settings_relative_cell(&app, difficulty_panel, review_xhigh, column),
                expected,
                "review {column:?} at usable {target}"
            );
        }
        let inner_y = difficulty_panel.y + 1;
        let fields_y = match expected_mode {
            SettingsLayoutMode::Paired => inner_y + 1,
            SettingsLayoutMode::Stacked => inner_y,
        };
        let header_fields = buffer_row_text(
            &buffer,
            fields_y,
            difficulty_panel.x + 1,
            difficulty_panel.width - 2,
        );
        assert_eq!(
            header_fields.contains("Score"),
            score_visible,
            "usable {target}: {header_fields}"
        );
        match expected_mode {
            SettingsLayoutMode::Paired => {
                assert_eq!(header_fields.find("Score"), Some(0), "{header_fields}");
                let divider_x = header_fields
                    .chars()
                    .position(|ch| ch == '│')
                    .expect("paired divider") as u16;
                let expected_divider = 6
                    + expected_implement
                        .iter()
                        .map(|(_, width)| *width)
                        .sum::<u16>()
                    + 5;
                assert_eq!(divider_x, expected_divider, "usable {target}");
                assert_eq!(expected_review[0].0, divider_x + 2);
                let header_top = buffer_row_text(
                    &buffer,
                    inner_y,
                    difficulty_panel.x + 1,
                    difficulty_panel.width - 2,
                );
                assert!(header_top.contains("Implement"), "{header_top}");
                assert!(header_top.contains("Review"), "{header_top}");
                assert!(header_top.contains('│'), "{header_top}");
            }
            SettingsLayoutMode::Stacked => {
                assert!(!header_fields.contains('│'), "{header_fields}");
            }
        }
        match target {
            54 if expected_mode == SettingsLayoutMode::Stacked => {
                assert_eq!(header_fields.matches("Harness").count(), 1);
                assert_eq!(header_fields.matches("Speed").count(), 1);
                assert_eq!(header_fields.matches("Approval").count(), 1);
            }
            55 if expected_mode == SettingsLayoutMode::Stacked => {
                assert_eq!(header_fields.matches("Harness").count(), 1);
                assert_eq!(header_fields.matches("Speed").count(), 1);
                assert_eq!(header_fields.matches("Approval").count(), 1);
            }
            79 | 109 if expected_mode == SettingsLayoutMode::Paired => {
                for label in ["Harness", "Model", "Effort", "Speed", "Approval"] {
                    assert_eq!(
                        header_fields.matches(label).count(),
                        2,
                        "usable {target} {label}: {header_fields}"
                    );
                }
            }
            79 if expected_mode == SettingsLayoutMode::Stacked => {
                for label in ["Harness", "Model", "Effort", "Speed", "Approval"] {
                    assert_eq!(
                        header_fields.matches(label).count(),
                        1,
                        "usable {target} {label}: {header_fields}"
                    );
                }
            }
            80 | 81 => {
                for label in ["Harness", "Speed", "Appr."] {
                    assert_eq!(
                        header_fields.matches(label).count(),
                        2,
                        "usable {target} {label}: {header_fields}"
                    );
                }
            }
            _ => unreachable!(),
        }
    }
}

#[test]
fn settings_wide_layout_sizes_groups_from_displayed_content() {
    let (_temp, root) = temp_git_root();
    write_wide_group_fixture(&root);
    let mut app = test_app(root);
    app.open_core_tab(MainView::Settings);
    let general_role = settings_role_index_for(HarnessRole::Git);
    let implement_high = settings_role_index_for(HarnessRole::ImplementHigh);
    let review_high = settings_role_index_for(HarnessRole::ReviewHigh);
    let _guard = super::super::guarded_fs::forbid_io();
    for target in [110u16, 111, 150] {
        let buffer = render_settings_at_usable_width(&mut app, target, 44);
        let general_panel = app.layout.role_panels[0];
        let difficulty_panel = app.layout.role_panels[1];
        assert_eq!(app.settings.layout_mode, SettingsLayoutMode::Paired);
        assert_eq!(
            settings_relative_cell(&app, general_panel, general_role, SettingsColumn::Harness),
            (25, 12),
            "wide general Harness stays fixed at usable {target}"
        );
        for (column, expected) in [
            (SettingsColumn::Model, (39, 18)),
            (SettingsColumn::Effort, (59, 6)),
            (SettingsColumn::Speed, (67, 9)),
            (SettingsColumn::Approval, (78, 12)),
        ] {
            assert_eq!(
                settings_relative_cell(&app, general_panel, general_role, column),
                expected,
                "general {column:?} at usable {target}"
            );
        }
        assert_eq!(
            settings_relative_cell(
                &app,
                difficulty_panel,
                implement_high,
                SettingsColumn::Harness
            ),
            (6, 11)
        );
        let implement_expected = if target <= 111 {
            [
                (SettingsColumn::Model, (19, 9)),
                (SettingsColumn::Effort, (30, 6)),
                (SettingsColumn::Speed, (38, 5)),
                (
                    SettingsColumn::Approval,
                    (if target == 111 { 45 } else { 44 }, 12),
                ),
            ]
        } else {
            [
                (SettingsColumn::Model, (19, 9)),
                (SettingsColumn::Effort, (30, 6)),
                (SettingsColumn::Speed, (38, 5)),
                (SettingsColumn::Approval, (45, 12)),
            ]
        };
        for (column, expected) in implement_expected {
            assert_eq!(
                settings_relative_cell(&app, difficulty_panel, implement_high, column),
                expected,
                "implement {column:?} at usable {target}"
            );
        }
        let inner_y = difficulty_panel.y + 1;
        let header_fields = buffer_row_text(
            &buffer,
            inner_y + 1,
            difficulty_panel.x + 1,
            difficulty_panel.width - 2,
        );
        let divider_x = header_fields
            .chars()
            .position(|ch| ch == '│')
            .expect("paired divider") as u16;
        let expected_divider = match target {
            111 => 58,
            _ if target <= 111 => 57,
            _ => 77,
        };
        assert_eq!(
            divider_x, expected_divider,
            "paired divider at usable {target}"
        );
        let review_start = divider_x + 2;
        assert_eq!(
            settings_relative_cell(&app, difficulty_panel, review_high, SettingsColumn::Harness),
            (review_start, 11)
        );
        let review_model_x = review_start + 13;
        let (review_effort_offset, review_speed_offset, review_approval_offset) = (7, 15, 25);
        for (column, expected) in [
            (SettingsColumn::Model, (review_model_x, 5)),
            (
                SettingsColumn::Effort,
                (review_model_x + review_effort_offset, 6),
            ),
            (
                SettingsColumn::Speed,
                (review_model_x + review_speed_offset, 8),
            ),
            (
                SettingsColumn::Approval,
                (review_model_x + review_approval_offset, 12),
            ),
        ] {
            assert_eq!(
                settings_relative_cell(&app, difficulty_panel, review_high, column),
                expected,
                "review {column:?} at usable {target}"
            );
        }
        let general_approval_end = 78 + 12;
        let implement_approval_end = if target == 111 {
            45 + 12
        } else if target <= 111 {
            44 + 12
        } else {
            45 + 12
        };
        let review_approval_end = review_model_x + review_approval_offset + 12;
        assert!(
            general_approval_end < target,
            "general trailing surplus at usable {target}"
        );
        assert!(
            implement_approval_end < divider_x,
            "implement trailing surplus at usable {target}"
        );
        assert!(
            review_approval_end <= target,
            "review Approval stays within usable width {target}"
        );
        for label in ["Harness", "Model", "Effort", "Speed", "Approval"] {
            assert_eq!(
                header_fields.matches(label).count(),
                2,
                "{label} at usable {target}: {header_fields}"
            );
        }
        let gaps = |role_index: usize| {
            let areas = settings_role_cell_areas(&app, role_index);
            [
                areas[1].x - (areas[0].x + areas[0].width),
                areas[2].x - (areas[1].x + areas[1].width),
                areas[3].x - (areas[2].x + areas[2].width),
                areas[4].x - (areas[3].x + areas[3].width),
            ]
        };
        assert_eq!(
            gaps(general_role),
            [2, 2, 2, 2],
            "general gaps at usable {target}"
        );
        assert_eq!(
            gaps(implement_high),
            if target == 110 {
                [2, 2, 2, 1]
            } else {
                [2, 2, 2, 2]
            },
            "implement gaps at usable {target}"
        );
        assert_eq!(
            gaps(review_high),
            [2, 2, 2, 2],
            "review gaps at usable {target}"
        );
        let header_top = buffer_row_text(
            &buffer,
            inner_y,
            difficulty_panel.x + 1,
            difficulty_panel.width - 2,
        );
        let column_of = |text: &str| {
            header_top
                .find(text)
                .map(|index| header_top[..index].chars().count() as u16)
        };
        let implement_width = implement_approval_end - 6;
        let implement_text = crate::tui::display_width("Implement") as u16;
        assert_eq!(
            column_of("Implement"),
            Some(6 + implement_width.saturating_sub(implement_text) / 2),
            "implement heading center at usable {target}: {header_top}"
        );
        let review_width = review_approval_end - review_start;
        let review_text = crate::tui::display_width("Review") as u16;
        assert_eq!(
            column_of("Review"),
            Some(review_start + review_width.saturating_sub(review_text) / 2),
            "review heading center at usable {target}: {header_top}"
        );
    }
}

#[test]
fn settings_wide_layout_sizes_groups_independently() {
    let (_temp, root) = temp_git_root();
    write_wide_group_fixture(&root);
    let mut app = test_app(root);
    app.open_core_tab(MainView::Settings);
    let general_role = settings_role_index_for(HarnessRole::Git);
    let implement_high = settings_role_index_for(HarnessRole::ImplementHigh);
    let review_high = settings_role_index_for(HarnessRole::ReviewHigh);
    let _guard = super::super::guarded_fs::forbid_io();
    render_settings_at_usable_width(&mut app, 150, 44);
    let general_before = settings_role_cell_areas(&app, general_role);
    let implement_before = settings_role_cell_areas(&app, implement_high);
    let review_before = settings_role_cell_areas(&app, review_high);
    assert_eq!(implement_before.map(|area| area.width), [11, 9, 6, 5, 12]);
    assert_ne!(
        general_before.map(|area| area.width),
        review_before.map(|area| area.width)
    );

    for role in [
        HarnessRole::ImplementXHigh,
        HarnessRole::ImplementHigh,
        HarnessRole::ImplementMedium,
        HarnessRole::ImplementLow,
    ] {
        let profile = app
            .forgra_config
            .roles
            .get(&role)
            .expect("implement role profile")
            .clone();
        app.forgra_config
            .harness_profiles
            .get_mut(&profile)
            .unwrap()
            .model = Some("i".to_owned());
    }
    render_settings_at_usable_width(&mut app, 150, 44);
    assert_eq!(settings_role_cell_areas(&app, general_role), general_before);
    assert_eq!(settings_role_cell_areas(&app, review_high), review_before);
    let implement_after = settings_role_cell_areas(&app, implement_high);
    assert_ne!(implement_after, implement_before);
    assert_eq!(implement_after.map(|area| area.width), [11, 5, 6, 5, 12]);

    let copy = app.forgra_config.roles[&HarnessRole::Classification].clone();
    app.forgra_config
        .harness_profiles
        .get_mut(&copy)
        .unwrap()
        .model = Some("g".into());
    app.forgra_config
        .harness_profiles
        .get_mut("general_wide")
        .unwrap()
        .model = Some("g".to_owned());
    render_settings_at_usable_width(&mut app, 150, 44);
    assert_eq!(
        settings_role_cell_areas(&app, implement_high),
        implement_after
    );
    assert_eq!(settings_role_cell_areas(&app, review_high), review_before);
    assert_eq!(
        settings_role_cell_areas(&app, general_role).map(|area| area.width),
        [12, 5, 6, 9, 12]
    );
}

#[test]
fn settings_wide_layout_measures_short_and_empty_values() {
    let (_temp, root) = temp_git_root();
    write_shared_settings_profile(
        &root,
        json!({
            "harness": "antigravity",
            "model": "x",
            "effort": "y",
            "approval_policy": "full_access"
        }),
    );
    let mut app = test_app(root);
    app.open_core_tab(MainView::Settings);
    let implement_high = settings_role_index_for(HarnessRole::ImplementHigh);
    let review_high = settings_role_index_for(HarnessRole::ReviewHigh);
    let _guard = super::super::guarded_fs::forbid_io();
    let buffer = render_settings_at_usable_width(&mut app, 110, 44);
    let general_panel = app.layout.role_panels[0];
    let difficulty_panel = app.layout.role_panels[1];
    for (column, expected) in [
        (SettingsColumn::Harness, (25, 12)),
        (SettingsColumn::Model, (39, 5)),
        (SettingsColumn::Effort, (46, 6)),
        (SettingsColumn::Speed, (54, 5)),
        (SettingsColumn::Approval, (61, 11)),
    ] {
        assert_eq!(
            settings_relative_cell(&app, general_panel, 0, column),
            expected,
            "general {column:?}"
        );
    }
    for (column, expected) in [
        (SettingsColumn::Harness, (6, 11)),
        (SettingsColumn::Model, (19, 5)),
        (SettingsColumn::Effort, (26, 6)),
        (SettingsColumn::Speed, (34, 5)),
        (SettingsColumn::Approval, (41, 11)),
    ] {
        assert_eq!(
            settings_relative_cell(&app, difficulty_panel, implement_high, column),
            expected,
            "implement {column:?}"
        );
    }
    let review_model = settings_cell_hit(&app, review_high, SettingsColumn::Model);
    assert_eq!(review_model.area.width, 5);
    let speed = settings_cell_hit(&app, 0, SettingsColumn::Speed);
    assert!(
        buffer_row_text(&buffer, speed.area.y, speed.area.x, speed.area.width)
            .trim()
            .is_empty(),
        "empty Speed value must stay blank at header width"
    );
    let text = buffer_to_text(&buffer);
    assert!(text.contains("Full Access"), "{text}");
    assert!(text.contains("x"), "{text}");
}

#[test]
fn settings_wide_layout_measures_double_width_values() {
    let (_temp2, unicode_root) = temp_git_root();
    write_shared_settings_profile(
        &unicode_root,
        json!({
            "harness": "antigravity",
            "model": "界面模型",
            "effort": "y",
            "approval_policy": "full_access"
        }),
    );
    let mut unicode_app = test_app(unicode_root);
    unicode_app.open_core_tab(MainView::Settings);
    let implement_high = settings_role_index_for(HarnessRole::ImplementHigh);
    let review_high = settings_role_index_for(HarnessRole::ReviewHigh);
    let _guard = super::super::guarded_fs::forbid_io();
    let unicode_buffer = render_settings_at_usable_width(&mut unicode_app, 110, 44);
    let unicode_general = unicode_app.layout.role_panels[0];
    let unicode_difficulty = unicode_app.layout.role_panels[1];
    assert_eq!(crate::tui::display_width("界面模型"), 8);
    assert_eq!(
        settings_relative_cell(&unicode_app, unicode_general, 0, SettingsColumn::Model),
        (39, 8)
    );
    assert_eq!(
        settings_relative_cell(&unicode_app, unicode_general, 0, SettingsColumn::Effort),
        (49, 6)
    );
    assert_eq!(
        settings_relative_cell(
            &unicode_app,
            unicode_difficulty,
            implement_high,
            SettingsColumn::Model
        ),
        (19, 8)
    );
    assert_eq!(
        settings_relative_cell(
            &unicode_app,
            unicode_difficulty,
            implement_high,
            SettingsColumn::Approval
        ),
        (44, 11)
    );
    assert_eq!(
        settings_relative_cell(
            &unicode_app,
            unicode_difficulty,
            review_high,
            SettingsColumn::Model
        )
        .1,
        8
    );
    let model_hit = settings_cell_hit(&unicode_app, 0, SettingsColumn::Model);
    let rendered: String = (model_hit.area.x
        ..model_hit.area.x.saturating_add(model_hit.area.width))
        .map(|x| unicode_buffer[(x, model_hit.area.y)].symbol())
        .filter(|symbol| !symbol.trim().is_empty())
        .collect();
    assert_eq!(
        rendered, "界面模型",
        "double-width model label should render across its measured cells"
    );
    assert_eq!(UnicodeWidthStr::width(rendered.as_str()), 8);
}

#[test]
fn settings_wide_layout_clamps_oversized_custom_models_without_wrapping() {
    let (_temp, root) = temp_git_root();
    let huge = "m".repeat(65_536);
    write_forgra_config(
        &root,
        &json!({
            "harness_profiles": {
                "base": {"harness": "codex", "model": "base-model", "effort": "high"},
                "huge": {"harness": "codex", "model": huge, "effort": "high"}
            },
            "roles": {
                "git": "base",
                "git_conflict_resolution": "base",
                "ask": "base",
                "explain": "base",
                "plan": "base",
                "replan": "huge",
                "refactor": "base",
                "implement_xhigh": "base",
                "implement_high": "base",
                "implement_medium": "base",
                "implement_low": "base",
                "review_xhigh": "base",
                "review_high": "base",
                "review_medium": "base",
                "review_low": "base"
            }
        })
        .to_string(),
    );
    let mut app = test_app(root);
    app.open_core_tab(MainView::Settings);
    let _guard = super::super::guarded_fs::forbid_io();
    render_settings_at_usable_width(&mut app, 110, 44);
    let general_panel = app.layout.role_panels[0];
    let replan = settings_role_index_for(HarnessRole::Replan);
    assert_eq!(
        settings_relative_cell(&app, general_panel, replan, SettingsColumn::Model),
        (38, 43),
        "oversized requirement clamps into the available group width"
    );
    for (column, expected) in [
        (SettingsColumn::Harness, (25, 12)),
        (SettingsColumn::Effort, (82, 6)),
        (SettingsColumn::Speed, (89, 8)),
        (SettingsColumn::Approval, (98, 12)),
    ] {
        assert_eq!(
            settings_relative_cell(&app, general_panel, replan, column),
            expected,
            "general {column:?}"
        );
    }
    let approval = settings_cell_hit(&app, replan, SettingsColumn::Approval);
    assert!(approval.area.x + approval.area.width <= general_panel.x + 1 + 110);
}

#[test]
fn settings_wide_layout_measures_shortened_and_opencode_values() {
    let (_temp, root) = temp_git_root();
    write_shared_settings_profile(
        &root,
        json!({
            "harness": "opencode",
            "model": "opencode-go/gpt-6-luna",
            "effort": "high",
            "opencode_agent": "agent-builder-name",
            "approval_policy": "ask_user"
        }),
    );
    let mut app = test_app(root);
    app.open_core_tab(MainView::Settings);
    let implement_high = settings_role_index_for(HarnessRole::ImplementHigh);
    let review_high = settings_role_index_for(HarnessRole::ReviewHigh);
    let _guard = super::super::guarded_fs::forbid_io();
    let buffer = render_settings_at_usable_width(&mut app, 150, 44);
    let general_panel = app.layout.role_panels[0];
    let difficulty_panel = app.layout.role_panels[1];
    assert_eq!(
        settings_relative_cell(&app, general_panel, 0, SettingsColumn::Model),
        (39, 10)
    );
    assert_eq!(
        settings_relative_cell(&app, general_panel, 0, SettingsColumn::Speed),
        (59, 18)
    );
    assert_eq!(
        settings_relative_cell(&app, general_panel, 0, SettingsColumn::Approval),
        (79, 12)
    );
    assert_eq!(
        settings_relative_cell(
            &app,
            difficulty_panel,
            implement_high,
            SettingsColumn::Model
        ),
        (19, 10)
    );
    assert_eq!(
        settings_relative_cell(
            &app,
            difficulty_panel,
            implement_high,
            SettingsColumn::Speed
        ),
        (39, 18)
    );
    assert_eq!(
        settings_relative_cell(&app, difficulty_panel, review_high, SettingsColumn::Model).1,
        10
    );
    let text = buffer_to_text(&buffer);
    assert!(text.contains("gpt-6-luna"), "{text}");
    assert!(text.contains("agent-builder-name"), "{text}");
    assert!(!text.contains("opencode-go/"), "{text}");
}

#[test]
fn settings_wide_layout_disambiguates_colliding_model_ids() {
    let (_temp2, collision_root) = temp_git_root();
    write_forgra_config(
        &collision_root,
        r#"{
            "harness_profiles": {
                "go_glm": {
                    "harness": "opencode",
                    "model": "opencode-go/glm-5.4",
                    "effort": "high",
                    "opencode_agent": "x",
                    "approval_policy": "ask_user"
                },
                "plain_glm": {
                    "harness": "opencode",
                    "model": "glm-5.4",
                    "effort": "high",
                    "opencode_agent": "x",
                    "approval_policy": "ask_user"
                }
            },
            "roles": {"git": "go_glm", "ask": "plain_glm"}
        }"#,
    );
    let mut collision_app = test_app(collision_root);
    collision_app.open_core_tab(MainView::Settings);
    let _guard = super::super::guarded_fs::forbid_io();
    let collision_buffer = render_settings_at_usable_width(&mut collision_app, 110, 44);
    let collision_general = collision_app.layout.role_panels[0];
    let git = settings_role_index_for(HarnessRole::Git);
    let ask = settings_role_index_for(HarnessRole::WorkflowAsk);
    assert_eq!(
        settings_relative_cell(
            &collision_app,
            collision_general,
            git,
            SettingsColumn::Model
        ),
        (39, 19)
    );
    assert_eq!(
        settings_relative_cell(
            &collision_app,
            collision_general,
            ask,
            SettingsColumn::Model
        )
        .1,
        19
    );
    let collision_text = buffer_to_text(&collision_buffer);
    assert!(
        collision_text
            .lines()
            .any(|line| { line.contains("git") && line.contains("opencode-go/glm-5.4") }),
        "{collision_text}"
    );
    assert!(
        collision_text
            .lines()
            .any(|line| line.contains("ask") && line.contains("glm-5.4")),
        "{collision_text}"
    );
}

#[test]
fn settings_wide_layout_measures_full_access_warning_and_trusting() {
    let (_temp3, warning_root) = temp_git_root();
    write_forgra_config(
        &warning_root,
        r#"{
            "harness_profiles": {
                "danger": {
                    "harness": "codex",
                    "model": "short-model",
                    "effort": "high",
                    "approval_policy": "full_access"
                }
            },
            "roles": {"plan": "danger"}
        }"#,
    );
    let mut warning_app = test_app(warning_root.clone());
    warning_app.open_core_tab(MainView::Settings);
    let plan = settings_role_index_for(HarnessRole::WorkflowPlan);
    let warning_buffer = {
        let _guard = super::super::guarded_fs::forbid_io();
        render_settings_at_usable_width(&mut warning_app, 110, 44)
    };
    assert_eq!(
        settings_cell_hit(&warning_app, plan, SettingsColumn::Approval)
            .area
            .width,
        21
    );
    let warning_text = buffer_to_text(&warning_buffer);
    assert!(
        warning_text.contains("Full Access (ignored)"),
        "{warning_text}"
    );

    let config = crate::harness_config::load_validated_forgra_config(&warning_root).unwrap();
    crate::codex_trust::trust_codex_profile(&warning_root, &config, "danger").unwrap();
    let mut trusted_app = test_app(warning_root);
    trusted_app.open_core_tab(MainView::Settings);
    let trusted_buffer = {
        let _guard = super::super::guarded_fs::forbid_io();
        render_settings_at_usable_width(&mut trusted_app, 110, 44)
    };
    assert_eq!(
        settings_cell_hit(&trusted_app, plan, SettingsColumn::Approval)
            .area
            .width,
        12
    );
    let trusted_text = buffer_to_text(&trusted_buffer);
    assert!(trusted_text.contains("Full Access"), "{trusted_text}");
    assert!(
        !trusted_text.contains("Full Access (ignored)"),
        "{trusted_text}"
    );
}

#[test]
fn settings_wide_layout_expands_truncated_titles_recovers_and_updates_after_edit() {
    let (_temp, root) = temp_git_root();
    let model = "difficulty-long-model";
    write_forgra_config(
        &root,
        r#"{
            "harness_profiles": {
                "short": {
                    "harness": "antigravity",
                    "model": "x",
                    "effort": "a",
                    "approval_policy": "full_access"
                },
                "long": {
                    "harness": "antigravity",
                    "model": "difficulty-long-model",
                    "effort": "a",
                    "approval_policy": "full_access"
                }
            },
            "roles": {
                "git": "short",
                "git_conflict_resolution": "short",
                "ask": "short",
                "explain": "short",
                "plan": "short",
                "replan": "short",
                "refactor": "short",
                "implement_xhigh": "short",
                "implement_high": "long",
                "implement_medium": "short",
                "implement_low": "short",
                "review_xhigh": "short",
                "review_high": "short",
                "review_medium": "short",
                "review_low": "short"
            }
        }"#,
    );
    let mut app = test_app(root.clone());
    app.open_core_tab(MainView::Settings);
    let implement_high = settings_role_index_for(HarnessRole::ImplementHigh);
    app.settings.selection = SettingsSelection::Role(implement_high);
    app.settings.selected_column = SettingsColumn::Model;
    let buffer = render_settings_at_usable_width(&mut app, 110, 44);
    let difficulty_panel = app.layout.role_panels[1];
    assert_eq!(
        settings_relative_cell(
            &app,
            difficulty_panel,
            implement_high,
            SettingsColumn::Model
        )
        .1,
        13
    );
    assert_eq!(
        settings_relative_cell(
            &app,
            difficulty_panel,
            implement_high,
            SettingsColumn::Approval
        )
        .1,
        11
    );
    let title = buffer_row_text(
        &buffer,
        difficulty_panel.y,
        difficulty_panel.x + 1,
        difficulty_panel.width - 2,
    );
    assert!(title.contains("Plan Difficulty"), "{title}");
    assert!(
        title.contains(&format!("Implement · 7–8 · Model: {model}")),
        "{title}"
    );

    let wide_buffer = render_settings_at_usable_width(&mut app, 140, 44);
    let wide_panel = app.layout.role_panels[1];
    assert_eq!(
        settings_relative_cell(&app, wide_panel, implement_high, SettingsColumn::Model).1,
        crate::tui::display_width(model) as u16
    );
    let wide_title = buffer_row_text(
        &wide_buffer,
        wide_panel.y,
        wide_panel.x + 1,
        wide_panel.width - 2,
    );
    assert!(wide_title.contains("Plan Difficulty"), "{wide_title}");
    assert!(!wide_title.contains("Model:"), "{wide_title}");
    assert!(!wide_title.contains(model), "{wide_title}");
    assert!(buffer_to_text(&wide_buffer).contains(model));

    render_settings_at_usable_width(&mut app, 110, 44);
    app.settings.popover = Some(SettingsPopover::Model {
        value: "xy".to_owned(),
        selected_entry: None,
    });
    app.handle_settings_popover_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert!(app.settings.popover.is_none());
    let edited_buffer = render_settings_at_usable_width(&mut app, 110, 44);
    let edited_panel = app.layout.role_panels[1];
    assert_eq!(
        settings_relative_cell(&app, edited_panel, implement_high, SettingsColumn::Model).1,
        5
    );
    assert_eq!(
        settings_relative_cell(&app, edited_panel, implement_high, SettingsColumn::Approval).1,
        11
    );
    let edited_title = buffer_row_text(
        &edited_buffer,
        edited_panel.y,
        edited_panel.x + 1,
        edited_panel.width - 2,
    );
    assert!(!edited_title.contains("Model:"), "{edited_title}");
    let edited_text = buffer_to_text(&edited_buffer);
    assert!(edited_text.contains("xy"), "{edited_text}");
    let saved = crate::harness_config::load_validated_forgra_config(&root).unwrap();
    let profile =
        crate::harness_config::profile_for_role(&saved, HarnessRole::ImplementHigh).unwrap();
    assert_eq!(profile.model.as_deref(), Some("xy"));
}

fn write_scroll_settings_fixture(root: &camino::Utf8Path) {
    write_forgra_config(
        root,
        r#"{
            "harness_profiles": {
                "short": {
                    "harness": "antigravity",
                    "model": "x",
                    "effort": "a",
                    "approval_policy": "full_access"
                },
                "general_long": {
                    "harness": "antigravity",
                    "model": "general-scroll-model",
                    "effort": "a",
                    "approval_policy": "full_access"
                },
                "impl_long": {
                    "harness": "antigravity",
                    "model": "impl-scroll-model",
                    "effort": "a",
                    "approval_policy": "full_access"
                },
                "review_long": {
                    "harness": "antigravity",
                    "model": "review-scroll-model",
                    "effort": "a",
                    "approval_policy": "full_access"
                }
            },
            "roles": {
                "git": "short",
                "git_conflict_resolution": "short",
                "ask": "short",
                "explain": "short",
                "plan": "short",
                "replan": "short",
                "refactor": "general_long",
                "implement_xhigh": "short",
                "implement_high": "short",
                "implement_medium": "short",
                "implement_low": "impl_long",
                "review_xhigh": "short",
                "review_high": "short",
                "review_medium": "short",
                "review_low": "review_long"
            }
        }"#,
    );
}

#[test]
fn settings_wide_layout_scrolls_and_resizes_with_stable_alignment() {
    let (_temp, root) = temp_git_root();
    write_scroll_settings_fixture(&root);
    let mut app = test_app(root);
    app.open_core_tab(MainView::Settings);
    let refactor = settings_role_index_for(HarnessRole::Refactor);
    let implement_xhigh = settings_role_index_for(HarnessRole::ImplementXHigh);
    let implement_low = settings_role_index_for(HarnessRole::ImplementLow);
    let review_xhigh = settings_role_index_for(HarnessRole::ReviewXHigh);
    let review_high = settings_role_index_for(HarnessRole::ReviewHigh);
    let review_low = settings_role_index_for(HarnessRole::ReviewLow);
    app.settings.selection = SettingsSelection::Role(0);
    app.settings.selected_column = SettingsColumn::Model;
    let _guard = super::super::guarded_fs::forbid_io();
    let buffer = render_settings_at_usable_width(&mut app, 150, 20);
    let general_panel = app.layout.role_panels[0];
    let difficulty_panel = app.layout.role_panels[1];
    assert_eq!(app.settings.layout_mode, SettingsLayoutMode::Paired);
    for hidden in [refactor, implement_low, review_low] {
        assert!(
            !app.layout.main_content_hits.iter().any(|hit| matches!(
                hit.kind,
                MainContentHitKind::SettingsCell { role_index, .. } if role_index == hidden
            )),
            "role {hidden} should start offscreen"
        );
    }
    assert_eq!(
        settings_relative_cell(&app, general_panel, 0, SettingsColumn::Model),
        (39, 20)
    );
    assert_eq!(
        settings_relative_cell(
            &app,
            difficulty_panel,
            implement_xhigh,
            SettingsColumn::Model
        ),
        (19, 17)
    );
    assert_eq!(
        settings_relative_cell(&app, difficulty_panel, review_xhigh, SettingsColumn::Model).1,
        19
    );
    assert!(!buffer_to_text(&buffer).contains("general-scroll-model"));

    for _ in 1..settings_general_role_indices().len() {
        app.handle_settings_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
    }
    let scrolled = render_settings_at_usable_width(&mut app, 150, 20);
    assert_eq!(app.settings.selection, SettingsSelection::Role(refactor));
    assert_eq!(app.settings.selected_column, SettingsColumn::Model);
    let general_panel = app.layout.role_panels[0];
    assert_eq!(
        settings_relative_cell(&app, general_panel, refactor, SettingsColumn::Model),
        (39, 20)
    );
    assert!(
        buffer_to_text(&scrolled).contains("general-scroll-model"),
        "offscreen widest general row should render once scrolled into view"
    );
    for _ in 1..settings_general_role_indices().len() {
        app.handle_settings_key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE));
    }
    render_settings_at_usable_width(&mut app, 150, 20);
    assert_eq!(app.settings.selection, SettingsSelection::Role(0));
    assert_eq!(
        settings_relative_cell(&app, general_panel, 0, SettingsColumn::Model).1,
        20
    );

    app.settings.selection = SettingsSelection::Role(implement_xhigh);
    render_settings_at_usable_width(&mut app, 150, 20);
    let difficulty_panel = app.layout.role_panels[1];
    assert_eq!(
        settings_relative_cell(
            &app,
            difficulty_panel,
            implement_xhigh,
            SettingsColumn::Model
        )
        .1,
        17
    );
    assert_eq!(
        settings_relative_cell(&app, difficulty_panel, review_xhigh, SettingsColumn::Model).1,
        19
    );
    assert!(!app.layout.main_content_hits.iter().any(|hit| matches!(
        hit.kind,
        MainContentHitKind::SettingsCell { role_index, .. }
            if role_index == implement_low || role_index == review_low
    )));
    for _ in 0..3 {
        app.handle_settings_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
    }
    let scrolled = render_settings_at_usable_width(&mut app, 150, 20);
    assert_eq!(
        app.settings.selection,
        SettingsSelection::Role(implement_low)
    );
    let difficulty_panel = app.layout.role_panels[1];
    assert_eq!(
        settings_relative_cell(&app, difficulty_panel, implement_low, SettingsColumn::Model).1,
        17
    );
    assert_eq!(
        settings_relative_cell(&app, difficulty_panel, review_low, SettingsColumn::Model).1,
        19
    );
    let scrolled_text = buffer_to_text(&scrolled);
    assert!(
        scrolled_text.contains("impl-scroll-model"),
        "{scrolled_text}"
    );
    assert!(
        scrolled_text.contains("review-scroll-model"),
        "{scrolled_text}"
    );
    for _ in 0..3 {
        app.handle_settings_key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE));
    }
    render_settings_at_usable_width(&mut app, 150, 20);
    assert_eq!(
        app.settings.selection,
        SettingsSelection::Role(implement_xhigh)
    );
    assert_eq!(
        settings_relative_cell(
            &app,
            difficulty_panel,
            implement_xhigh,
            SettingsColumn::Model
        )
        .1,
        17
    );
    assert_eq!(
        settings_relative_cell(&app, difficulty_panel, review_xhigh, SettingsColumn::Model).1,
        19
    );
    assert!(!app.layout.main_content_hits.iter().any(|hit| matches!(
        hit.kind,
        MainContentHitKind::SettingsCell { role_index, .. }
            if role_index == implement_low || role_index == review_low
    )));

    app.settings.selection = SettingsSelection::Role(review_high);
    app.settings.selected_column = SettingsColumn::Model;
    render_settings_at_usable_width(&mut app, 110, 44);
    assert_eq!(app.settings.selection, SettingsSelection::Role(review_high));
    assert_eq!(app.settings.selected_side, PlanDifficultySide::Review);
    assert_eq!(app.settings.selected_column, SettingsColumn::Model);
    let difficulty_panel = app.layout.role_panels[1];
    assert_eq!(
        settings_relative_cell(&app, difficulty_panel, review_high, SettingsColumn::Model).1,
        13
    );
    render_settings_at_usable_width(&mut app, 109, 44);
    assert_eq!(app.settings.layout_mode, SettingsLayoutMode::Paired);
    assert_eq!(app.settings.selection, SettingsSelection::Role(review_high));
    assert_eq!(app.settings.selected_side, PlanDifficultySide::Review);
    assert_eq!(app.settings.selected_column, SettingsColumn::Model);
    let narrow_panel = app.layout.role_panels[1];
    assert_eq!(
        settings_relative_cell(&app, narrow_panel, review_high, SettingsColumn::Model).1,
        8
    );
    render_settings_at_usable_width(&mut app, 110, 44);
    assert_eq!(app.settings.selection, SettingsSelection::Role(review_high));
    assert_eq!(app.settings.selected_side, PlanDifficultySide::Review);
    assert_eq!(app.settings.selected_column, SettingsColumn::Model);
    let wide_panel = app.layout.role_panels[1];
    assert_eq!(
        settings_relative_cell(&app, wide_panel, review_high, SettingsColumn::Model).1,
        13
    );
}

#[test]
fn settings_wide_layout_clicks_gaps_and_navigation_keep_pickers_aligned() {
    let (_temp, root) = temp_git_root();
    write_wide_group_fixture(&root);
    let mut app = test_app(root);
    app.open_core_tab(MainView::Settings);
    let general_role = settings_role_index_for(HarnessRole::Git);
    let implement_high = settings_role_index_for(HarnessRole::ImplementHigh);
    let review_high = settings_role_index_for(HarnessRole::ReviewHigh);
    let _guard = super::super::guarded_fs::forbid_io();
    let buffer = render_settings_at_usable_width(&mut app, 110, 44);
    let root_area = buffer.area;
    let general_panel = app.layout.role_panels[0];
    let model_hit = settings_cell_hit(&app, general_role, SettingsColumn::Model);
    let model_area = model_hit.area;

    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        model_area.x,
        model_area.y,
    ));
    assert_eq!(
        app.settings.selection,
        SettingsSelection::Role(general_role)
    );
    assert_eq!(app.settings.selected_column, SettingsColumn::Model);
    assert!(matches!(
        &app.settings.popover,
        Some(SettingsPopover::Model { value, .. }) if value == "general-model-wide"
    ));

    let buffer = render_to_buffer(&mut app, root_area.width, root_area.height);
    let model_hit = settings_cell_hit(&app, general_role, SettingsColumn::Model);
    for x in model_hit.area.x..model_hit.area.x.saturating_add(model_hit.area.width) {
        let cell = &buffer[(x, model_hit.area.y)];
        assert_eq!(
            cell.bg, app.palette.selection_bg,
            "selected cell background at x={x}"
        );
        assert_eq!(
            cell.fg, app.palette.selection_fg,
            "selected cell foreground at x={x}"
        );
    }
    let model_entry = popover_hit(&app, |kind| {
        matches!(kind, PopoverHitKind::SettingsModelEntry(_))
    });
    assert!(model_entry.area.x > model_hit.area.x);
    assert!(model_entry.area.y > model_hit.area.y);
    let anchored = app.settings_popover_rect(40, 6, root_area);
    assert_eq!(anchored.x, model_hit.area.x);
    assert_eq!(anchored.y, model_hit.area.y + model_hit.area.height);
    app.handle_settings_popover_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
    assert!(app.settings.popover.is_none());

    app.settings.selection = SettingsSelection::Role(general_role);
    app.settings.selected_column = SettingsColumn::Harness;
    let effort_hit = settings_cell_hit(&app, general_role, SettingsColumn::Effort);
    let gap_x = model_hit.area.x + model_hit.area.width;
    assert_eq!(effort_hit.area.x, gap_x + 2);
    let approval_hit = settings_cell_hit(&app, general_role, SettingsColumn::Approval);
    let trailing_x = approval_hit.area.x + approval_hit.area.width + 2;
    assert!(trailing_x < general_panel.x + general_panel.width - 1);
    for click_x in [gap_x, gap_x + 1, trailing_x] {
        app.handle_mouse_event(mouse(
            MouseEventKind::Down(MouseButton::Left),
            click_x,
            model_hit.area.y,
        ));
        assert_eq!(
            app.settings.selection,
            SettingsSelection::Role(general_role),
            "gap click at {click_x} must not select a cell"
        );
        assert_eq!(
            app.settings.selected_column,
            SettingsColumn::Harness,
            "gap click at {click_x} must not select a field"
        );
        assert!(app.settings.popover.is_none());
    }

    let review_approval = settings_cell_hit(&app, review_high, SettingsColumn::Approval);
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        review_approval.area.x,
        review_approval.area.y,
    ));
    assert_eq!(app.settings.selection, SettingsSelection::Role(review_high));
    assert_eq!(app.settings.selected_column, SettingsColumn::Approval);
    assert!(matches!(
        app.settings.popover,
        Some(SettingsPopover::Approval { .. })
    ));
    render_to_buffer(&mut app, root_area.width, root_area.height);
    let approval_entry = popover_hit(&app, |kind| {
        matches!(kind, PopoverHitKind::SettingsApprovalEntry(0))
    });
    let actual_popup = app.settings_popover_rect(27, 6, root_area);
    assert_eq!(actual_popup.x, root_area.width - 27);
    assert_eq!(actual_popup.x + actual_popup.width, root_area.width);
    assert_eq!(approval_entry.area.x, actual_popup.x + 1);
    for hit in &app.layout.popover_hits {
        assert!(
            hit.area.x.saturating_add(hit.area.width) <= root_area.width,
            "popover hit should stay inside terminal"
        );
    }
    app.handle_settings_popover_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
    assert!(app.settings.popover.is_none());

    app.settings.selection = SettingsSelection::Role(implement_high);
    app.settings.selected_column = SettingsColumn::Harness;
    let press =
        |app: &mut TuiApp, code| app.handle_settings_key(KeyEvent::new(code, KeyModifiers::NONE));
    for column in [
        SettingsColumn::Model,
        SettingsColumn::Effort,
        SettingsColumn::Speed,
        SettingsColumn::Approval,
    ] {
        press(&mut app, KeyCode::Tab);
        assert_eq!(
            app.settings.selection,
            SettingsSelection::Role(implement_high)
        );
        assert_eq!(app.settings.selected_column, column);
        assert_eq!(app.settings.selected_side, PlanDifficultySide::Implement);
    }
    press(&mut app, KeyCode::Tab);
    assert_eq!(app.settings.selection, SettingsSelection::Role(review_high));
    assert_eq!(app.settings.selected_column, SettingsColumn::Harness);
    assert_eq!(app.settings.selected_side, PlanDifficultySide::Review);
    press(&mut app, KeyCode::BackTab);
    assert_eq!(
        app.settings.selection,
        SettingsSelection::Role(implement_high)
    );
    assert_eq!(app.settings.selected_column, SettingsColumn::Approval);
    assert_eq!(app.settings.selected_side, PlanDifficultySide::Implement);

    app.settings.selection = SettingsSelection::Role(implement_high);
    app.settings.selected_column = SettingsColumn::Model;
    app.settings.selected_side = PlanDifficultySide::Implement;
    press(&mut app, KeyCode::Right);
    assert_eq!(app.settings.selection, SettingsSelection::Role(review_high));
    assert_eq!(app.settings.selected_column, SettingsColumn::Model);
    assert_eq!(app.settings.selected_side, PlanDifficultySide::Review);
    press(&mut app, KeyCode::Left);
    assert_eq!(
        app.settings.selection,
        SettingsSelection::Role(implement_high)
    );
    assert_eq!(app.settings.selected_column, SettingsColumn::Model);
    assert_eq!(app.settings.selected_side, PlanDifficultySide::Implement);
}

#[test]
fn settings_wide_layout_repaints_without_io_after_in_memory_changes() {
    let (_temp, root) = temp_git_root();
    write_forgra_config(
        &root,
        r#"{
            "harness_profiles": {
                "base": {
                    "harness": "codex",
                    "model": "base-model",
                    "effort": "high",
                    "approval_policy": "ask_user"
                },
                "danger": {
                    "harness": "codex",
                    "model": "danger-model-longer",
                    "effort": "high",
                    "approval_policy": "full_access"
                }
            },
            "roles": {
                "git": "base",
                "git_conflict_resolution": "base",
                "ask": "base",
                "explain": "base",
                "plan": "danger",
                "replan": "base",
                "refactor": "base",
                "implement_xhigh": "base",
                "implement_high": "base",
                "implement_medium": "base",
                "implement_low": "base",
                "review_xhigh": "base",
                "review_high": "base",
                "review_medium": "base",
                "review_low": "base"
            }
        }"#,
    );
    let mut app = test_app(root.clone());
    app.open_core_tab(MainView::Settings);
    let untrusted_eval = app
        .codex_trust_evaluation
        .clone()
        .expect("untrusted evaluation");
    let config = crate::harness_config::load_validated_forgra_config(&root).unwrap();
    crate::codex_trust::trust_codex_profile(&root, &config, "danger").unwrap();
    let trusted_eval = crate::codex_trust::evaluate_codex_trust(&root, &config).unwrap();
    assert!(!trusted_eval.has_untrusted_dangerous_config());
    app.codex_trust_evaluation = Some(untrusted_eval);
    let plan = settings_role_index_for(HarnessRole::WorkflowPlan);
    let git = settings_role_index_for(HarnessRole::Git);

    let _guard = super::super::guarded_fs::forbid_io();
    let cold = render_to_buffer(&mut app, 150, 44);
    let warm = render_to_buffer(&mut app, 150, 44);
    assert_eq!(buffer_to_text(&cold), buffer_to_text(&warm));
    assert_eq!(app.layout.role_panels[0].width - 2, 110);
    assert_eq!(
        settings_cell_hit(&app, plan, SettingsColumn::Model)
            .area
            .width,
        19
    );
    assert_eq!(
        settings_cell_hit(&app, plan, SettingsColumn::Approval)
            .area
            .width,
        21
    );
    let text = buffer_to_text(&warm);
    assert!(text.contains("Full Access (ignored)"), "{text}");

    app.settings.selection = SettingsSelection::Role(git);
    app.settings.selected_column = SettingsColumn::Model;
    for _ in 1..settings_general_role_indices().len() {
        app.handle_settings_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
    }
    assert_eq!(
        app.settings.selection,
        SettingsSelection::Role(settings_role_index_for(HarnessRole::Refactor))
    );
    render_to_buffer(&mut app, 150, 20);
    for _ in 1..settings_general_role_indices().len() {
        app.handle_settings_key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE));
    }
    assert_eq!(app.settings.selection, SettingsSelection::Role(git));
    assert_eq!(app.settings.selected_column, SettingsColumn::Model);
    render_to_buffer(&mut app, 150, 20);

    render_to_buffer(&mut app, 149, 44);
    assert_eq!(app.layout.role_panels[0].width - 2, 109);
    assert_eq!(
        settings_cell_hit(&app, plan, SettingsColumn::Model)
            .area
            .width,
        5
    );
    render_to_buffer(&mut app, 150, 44);
    assert_eq!(app.layout.role_panels[0].width - 2, 110);
    assert_eq!(
        settings_cell_hit(&app, plan, SettingsColumn::Model)
            .area
            .width,
        19
    );
    assert_eq!(app.settings.selection, SettingsSelection::Role(git));
    assert_eq!(app.settings.selected_column, SettingsColumn::Model);

    app.settings.popover = Some(SettingsPopover::Model {
        value: "t".to_owned(),
        selected_entry: None,
    });
    render_to_buffer(&mut app, 150, 44);
    app.handle_settings_popover_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE));
    let typed = render_to_buffer(&mut app, 150, 44);
    assert!(buffer_to_text(&typed).contains("ty"));
    app.handle_settings_popover_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
    assert!(app.settings.popover.is_none());

    app.codex_trust_evaluation = Some(trusted_eval);
    let trusted = render_to_buffer(&mut app, 150, 44);
    assert_eq!(
        settings_cell_hit(&app, plan, SettingsColumn::Approval)
            .area
            .width,
        12
    );
    let trusted_text = buffer_to_text(&trusted);
    assert!(trusted_text.contains("Full Access"), "{trusted_text}");
    assert!(
        !trusted_text.contains("Full Access (ignored)"),
        "{trusted_text}"
    );

    app.forgra_config
        .harness_profiles
        .get_mut("danger")
        .unwrap()
        .model = Some("d".to_owned());
    // Classification retains the copied model until it too is edited.
    let independent = render_to_text(&mut app, 150, 44);
    assert!(
        independent
            .lines()
            .any(|row| row.contains("classification") && row.contains("danger-model-longer"))
    );
    let name = app.forgra_config.roles[&HarnessRole::Classification].clone();
    app.forgra_config
        .harness_profiles
        .get_mut(&name)
        .unwrap()
        .model = Some("c".into());
    let edited = render_to_buffer(&mut app, 150, 44);
    assert_eq!(
        settings_cell_hit(&app, plan, SettingsColumn::Model)
            .area
            .width,
        10
    );
    assert!(buffer_to_text(&edited).contains("base-model"));
    drop(_guard);

    app.settings.selection = SettingsSelection::Role(git);
    app.settings.selected_column = SettingsColumn::Model;
    app.settings.popover = Some(SettingsPopover::Model {
        value: "saved-after-guard".to_owned(),
        selected_entry: None,
    });
    app.handle_settings_popover_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert!(app.settings.popover.is_none());
    let saved = crate::harness_config::load_validated_forgra_config(&root).unwrap();
    let profile = crate::harness_config::profile_for_role(&saved, HarnessRole::Git).unwrap();
    assert_eq!(profile.model.as_deref(), Some("saved-after-guard"));
}

#[test]
fn muse_settings_grants_and_cached_render_are_independent() {
    use crate::muse_trust::{Action, Scope, update};
    let (_temp, root) = temp_git_root();
    let mut app = test_app(root.clone());
    app.open_core_tab(MainView::Settings);
    app.handle_settings_key(KeyEvent::new(KeyCode::Char('m'), KeyModifiers::NONE));
    assert!(matches!(
        app.settings.popover,
        Some(SettingsPopover::MuseTrust { .. })
    ));
    for _ in 0..2 {
        let _guard = super::super::guarded_fs::forbid_io();
        let text = render_to_text(&mut app, 160, 45);
        assert!(
            text.contains("local user")
                && text.contains("network")
                && text.contains("Unsandboxed shell")
        );
        app.handle_settings_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        let _ = render_to_buffer(&mut app, 110, 30);
    }
    app.handle_settings_key(KeyEvent::new(KeyCode::Char('+'), KeyModifiers::NONE));
    let grants = update(&root, Action::Inspect, None).unwrap();
    assert!(grants.enabled(Scope::Chat));
    assert!(!grants.enabled(Scope::Workspace));
    assert!(!grants.enabled(Scope::ChatFullAccess));
    update(&root, Action::Grant, Some(Scope::ChatFullAccess)).unwrap();
    app.handle_settings_key(KeyEvent::new(KeyCode::Char('-'), KeyModifiers::NONE));
    assert!(
        !update(&root, Action::Inspect, None)
            .unwrap()
            .enabled(Scope::Chat)
    );
    assert!(
        update(&root, Action::Inspect, None)
            .unwrap()
            .enabled(Scope::ChatFullAccess)
    );
    for _ in 0..2 {
        app.handle_settings_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
    }
    for (key, enabled) in [('+', true), ('-', false)] {
        app.handle_settings_key(KeyEvent::new(KeyCode::Char(key), KeyModifiers::NONE));
        let grants = update(&root, Action::Inspect, None).unwrap();
        assert_eq!(grants.enabled(Scope::UnsandboxedShell), enabled);
        assert!(grants.enabled(Scope::ChatFullAccess));
    }
}

#[test]
fn muse_settings_every_role_uses_preset_pair_and_preserves_reselection() {
    let (_temp, root) = temp_git_root();
    let mut app = test_app(root.clone());
    app.open_core_tab(MainView::Settings);
    let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
    assert_eq!(settings_roles().len(), 16);
    for (index, info) in settings_roles().iter().enumerate() {
        app.settings.selection = SettingsSelection::Role(index);
        let role = info.role;
        let choices = app.settings_harness_choices(role);
        assert_eq!(
            choices.contains(&HarnessChoice::FollowAsk),
            role == HarnessRole::Explain
        );
        let selected = choices
            .iter()
            .position(|c| *c == HarnessChoice::Provider(HarnessKind::Muse))
            .unwrap();
        app.settings.popover = Some(SettingsPopover::Harness { selected });
        app.handle_settings_popover_key(enter);
        let profile = app.effective_role_profile(role);
        assert_eq!(
            profile.harness,
            HarnessKind::Muse,
            "{role:?} {:?}",
            app.error_message
        );
        assert_eq!(profile.model.as_deref(), Some("muse-ember-1.1"));
        assert_eq!(profile.effort.as_deref(), Some("max"));
        assert!(
            profile.codex_sandbox.is_none()
                && profile.codex_service_tier.is_none()
                && profile.opencode_agent.is_none()
        );
        if role.read_only_role() {
            assert!(profile.approval_policy.is_none());
        }
    }
    for popover in [
        SettingsPopover::Model {
            value: "ember".into(),
            selected_entry: None,
        },
        SettingsPopover::Effort {
            value: "high".into(),
            selected_entry: None,
        },
        SettingsPopover::Model {
            value: "ember".into(),
            selected_entry: None,
        },
    ] {
        app.settings.popover = Some(popover);
        app.handle_settings_popover_key(enter);
    }
    let role = app.selected_settings_role();
    assert_eq!(
        app.effective_role_profile(role).effort.as_deref(),
        Some("high")
    );
    let values = |app: &TuiApp| {
        app.settings_effort_entries(role)
            .into_iter()
            .map(|entry| entry.value)
            .collect::<Vec<_>>()
    };
    let muse = HarnessKind::Muse;
    let entry = app.model_catalog.harnesses.entry(muse).or_default();
    entry.fallback_efforts = vec!["fallback".into()];
    let mut model = crate::harness_catalog::HarnessModel::plain("ember");
    model.efforts = vec!["max".into(), "low".into()];
    entry.models = vec![model];
    assert_eq!(values(&app), ["", "high"]);
    app.model_catalog
        .harnesses
        .get_mut(&muse)
        .unwrap()
        .discovered_effort_models
        .insert("ember".into());
    assert_eq!(values(&app), ["", "max", "low", "high"]);
    app.model_catalog.harnesses.get_mut(&muse).unwrap().models[0]
        .efforts
        .clear();
    assert_eq!(values(&app), ["", "high"]);
    let path = crate::harness_config::config_path(&root);
    let saved = fs::read(&path).unwrap();
    for popover in [
        SettingsPopover::Model {
            value: " DEFAULT ".into(),
            selected_entry: None,
        },
        SettingsPopover::Effort {
            value: "default".into(),
            selected_entry: None,
        },
    ] {
        app.settings.popover = Some(popover);
        app.handle_settings_popover_key(enter);
        assert_eq!(fs::read(&path).unwrap(), saved);
    }
    app.settings.popover = Some(SettingsPopover::Effort {
        value: String::new(),
        selected_entry: Some(0),
    });
    app.handle_settings_popover_key(enter);
    let profile = app.effective_role_profile(role);
    assert_eq!(profile.model.as_deref(), Some("ember"));
    assert_eq!(profile.effort, None);
    app.settings.popover = Some(SettingsPopover::Model {
        value: String::new(),
        selected_entry: Some(0),
    });
    app.handle_settings_popover_key(enter);
    let profile = app.effective_role_profile(role);
    assert_eq!(profile.model.as_deref(), Some("muse-ember-1.1"));
    assert_eq!(profile.effort.as_deref(), Some("max"));
}

#[test]
fn muse_settings_catalog_reorders_and_removes_choices_without_io() {
    use crate::harness_catalog::{HarnessModel, MuseDiscovery};
    let (_temp, root) = temp_root();
    write_forgra_config(
        &root,
        r#"{"harnesses":{"enabled":["codex"]},"roles":{"git":"git"},"harness_profiles":{"git":{"harness":"muse"}}}"#,
    );
    let mut app = test_app(root.clone());
    app.open_core_tab(MainView::Settings);
    let role = HarnessRole::Git;
    app.settings.selection = SettingsSelection::Role(
        settings_roles()
            .iter()
            .position(|r| r.role == role)
            .unwrap(),
    );
    let muse = HarnessKind::Muse;
    assert_eq!(
        app.settings_harness_choices(role),
        [
            HarnessChoice::Provider(HarnessKind::Codex),
            HarnessChoice::Provider(muse),
            HarnessChoice::EnableMuse
        ]
    );
    app.settings.selected_column = SettingsColumn::Model;
    let publish = |app: &mut TuiApp, stamp, models: &[&str]| {
        let mut catalog = app.model_catalog.clone();
        let entry = catalog.harnesses.entry(muse).or_default();
        entry.generation = Some(stamp);
        entry.models = models.iter().map(|id| HarnessModel::plain(*id)).collect();
        app.handle_tui_message(TuiMessage::CatalogPartial(
            catalog,
            vec![muse],
            Some((stamp, MuseDiscovery::Fresh)),
        ));
    };
    reset_projection_load_counts();
    {
        let _guard = super::super::guarded_fs::forbid_io();
        app.open_settings_popover_for_column();
        app.model_catalog_pending = true;
        assert!(render_to_text(&mut app, 150, 46).contains("Loading Muse"));
        publish(&mut app, 1, &["ember", "energy"]);
        app.muse_discovery = None;
        assert!(render_to_text(&mut app, 150, 46).contains("Refreshing Muse"));
        app.handle_settings_popover_key(KeyEvent::new(KeyCode::Char('e'), KeyModifiers::NONE));
        app.handle_settings_paste("n");
        app.handle_settings_popover_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        let _ = render_to_text(&mut app, 80, 28);
        publish(&mut app, 2, &["enigma", "energy"]);
        publish(&mut app, 1, &["old"]);
        assert!(app.fresh_catalogs.contains(&muse));
        assert!(
            matches!(&app.settings.popover,Some(SettingsPopover::Model{value,selected_entry:Some(1)}) if value=="en"),
            "{:?}",
            app.settings.popover
        );
        assert!(app.layout.popover_hits.is_empty());
        publish(&mut app, 3, &["enigma"]);
        app.handle_settings_popover_key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL));
        app.handle_settings_popover_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(render_to_text(&mut app, 140, 40).contains("Choice removed"));
    }
    assert_eq!(projection_load_count(), 0);
}
