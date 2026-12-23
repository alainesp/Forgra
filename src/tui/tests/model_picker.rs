use super::*;
use ratatui::layout::Alignment;
use ratatui::style::Style;
use ratatui::text::Line;

fn hint_text(line: &Line<'_>) -> String {
    line.spans
        .iter()
        .map(|span| span.content.as_ref())
        .collect()
}

fn hint(
    query: &str,
    state: ModelPickerQueryState,
    editable: bool,
    typing: bool,
    above: bool,
    below: bool,
    ascii: bool,
) -> ModelPickerHint<'_> {
    ModelPickerHint {
        query,
        state,
        editable,
        typing,
        above,
        below,
        ascii,
    }
}

#[test]
fn model_picker_border_hints_follow_states_theme_ascii_and_narrow_fallbacks() {
    let palette = ThemePalette::default();
    let browse = |above, below| {
        hint(
            "",
            ModelPickerQueryState::Browse,
            true,
            false,
            above,
            below,
            false,
        )
    };
    let cases = [
        (browse(false, false), "Type to filter"),
        (browse(false, true), "↓ Scroll · Type to filter"),
        (browse(true, true), "↑↓ Scroll · Type to filter"),
        (browse(true, false), "↑ Scroll · Type to filter"),
        (
            hint(
                "astra",
                ModelPickerQueryState::Filtered,
                true,
                true,
                false,
                false,
                false,
            ),
            "↓ Pick · Enter uses text",
        ),
        (
            hint(
                "missing",
                ModelPickerQueryState::NoMatch,
                true,
                true,
                false,
                false,
                false,
            ),
            "No match · Enter uses text",
        ),
        (
            hint(
                "astra",
                ModelPickerQueryState::Filtered,
                true,
                false,
                false,
                true,
                false,
            ),
            "↓ Scroll · Filter: astra",
        ),
        (
            hint(
                "astra",
                ModelPickerQueryState::Filtered,
                false,
                false,
                true,
                true,
                false,
            ),
            "↑↓ Scroll · Filter: astra",
        ),
        (
            hint(
                "missing",
                ModelPickerQueryState::NoMatch,
                false,
                false,
                false,
                false,
                false,
            ),
            "No match",
        ),
    ];
    for (input, expected) in cases {
        let line = model_picker_bottom_title(input, palette, 80).expect("hint");
        assert_eq!(hint_text(&line), expected);
    }

    let ascii_input = hint(
        "",
        ModelPickerQueryState::Browse,
        true,
        false,
        true,
        true,
        true,
    );
    let ascii = model_picker_bottom_title(ascii_input, palette, 80)
        .map(|line| hint_text(&line))
        .unwrap();
    assert_eq!(ascii, "^v Scroll | Type to filter");

    let narrow = model_picker_bottom_title(browse(false, true), palette, 10).unwrap();
    assert_eq!(hint_text(&narrow), "↓ Filter");
    let arrows = model_picker_bottom_title(browse(false, true), palette, 4).unwrap();
    assert_eq!(hint_text(&arrows), "↓");
    let none = model_picker_bottom_title(browse(false, true), palette, 1);
    assert!(none.is_none());

    let pick = hint(
        "astra",
        ModelPickerQueryState::Filtered,
        true,
        true,
        false,
        false,
        false,
    );
    let shortened = model_picker_bottom_title(pick, palette, 18).unwrap();
    assert_eq!(hint_text(&shortened), "↓ Pick · Enter");
    let keys_only = model_picker_bottom_title(pick, palette, 12).unwrap();
    assert_eq!(hint_text(&keys_only), "↓");

    let long_query_text = "界".repeat(20);
    let long_query = hint(
        &long_query_text,
        ModelPickerQueryState::Filtered,
        false,
        false,
        false,
        true,
        false,
    );
    let truncated = model_picker_bottom_title(long_query, palette, 20).unwrap();
    let text = hint_text(&truncated);
    assert!(text.starts_with("↓ Filter: "), "{text}");
    assert!(text.ends_with('…'), "{text}");
    assert!(crate::tui::display_width(&text) <= 18, "{text}");

    let line = model_picker_bottom_title(pick, palette, 80).unwrap();
    assert_eq!(line.alignment, Some(Alignment::Center));
    let arrow = line.spans.iter().find(|span| span.content == "↓").unwrap();
    assert_eq!(arrow.style, Style::default().fg(palette.accent));
    let key = line
        .spans
        .iter()
        .find(|span| span.content == "Enter")
        .unwrap();
    assert_eq!(key.style, Style::default().fg(palette.accent));
    let instruction = line
        .spans
        .iter()
        .find(|span| span.content == "Pick")
        .unwrap();
    assert_eq!(instruction.style, palette.text_style());
}

fn codex_catalog(count: usize) -> HarnessCatalog {
    let models = (0..count)
        .map(|index| json!({"value": format!("model-{index:02}")}))
        .collect::<Vec<_>>();
    serde_json::from_value(json!({"harnesses": {"codex": {"models": models}}})).unwrap()
}

#[test]
fn composer_model_hint_wheel_and_border_click_keep_selection_uncommitted() {
    let (_temp, root) = temp_root();
    let (mut app, tx, logs) = test_app_with_channels(root);
    app.model_catalog = codex_catalog(15);
    app.composer.mode = ComposerMode::Interactive;
    app.composer
        .targets
        .entry(InteractiveHarness::Codex)
        .or_default()
        .model = Some("model-00".to_owned());
    app.composer.popover = Some(ComposerPopover::Model {
        value: "model-00".to_owned(),
        selected_preset: Some(0),
        open_effort_after_selection: false,
    });
    let buffer = render_to_buffer(&mut app, 120, 30);
    let picker = app
        .layout
        .model_picker
        .expect("composer model picker bounds");
    assert_eq!(picker.kind, ModelPickerKind::ComposerModel);
    let hint = buffer_row_text(
        &buffer,
        picker.area.y + picker.area.height - 1,
        picker.area.x + 1,
        picker.area.width - 2,
    );
    assert!(hint.contains("↓ Scroll · Type to filter"), "{hint}");
    let click = mouse(
        MouseEventKind::Down(MouseButton::Left),
        picker.area.x + picker.area.width / 2,
        picker.area.y + picker.area.height - 1,
    );
    app.handle_mouse_event_with_channels(click, &tx, &logs)
        .unwrap();
    assert!(matches!(
        app.composer.popover,
        Some(ComposerPopover::Model {
            selected_preset: Some(0),
            ..
        })
    ));

    let border = mouse(
        MouseEventKind::ScrollDown,
        picker.area.x + 1,
        picker.area.y + picker.area.height - 1,
    );
    app.handle_mouse_event_with_channels(border, &tx, &logs)
        .unwrap();
    assert!(matches!(
        app.composer.popover,
        Some(ComposerPopover::Model {
            selected_preset: Some(1),
            ..
        })
    ));
    assert_eq!(
        app.composer.active_target_config().model.as_deref(),
        Some("model-00")
    );

    app.composer.popover = Some(ComposerPopover::Model {
        value: "model-00".to_owned(),
        selected_preset: Some(14),
        open_effort_after_selection: false,
    });
    render_to_buffer(&mut app, 120, 30);
    app.handle_mouse_event(mouse(
        MouseEventKind::ScrollDown,
        picker.area.x + 1,
        picker.area.y + picker.area.height - 1,
    ));
    assert!(matches!(
        app.composer.popover,
        Some(ComposerPopover::Model {
            selected_preset: Some(14),
            ..
        })
    ));
    app.handle_mouse_event(mouse(
        MouseEventKind::ScrollUp,
        picker.area.x + 1,
        picker.area.y + picker.area.height - 1,
    ));
    assert!(matches!(
        app.composer.popover,
        Some(ComposerPopover::Model {
            selected_preset: Some(13),
            ..
        })
    ));

    app.handle_mouse_event(mouse(MouseEventKind::ScrollUp, 0, 0));
    assert!(matches!(
        app.composer.popover,
        Some(ComposerPopover::Model {
            selected_preset: Some(13),
            ..
        })
    ));
}

#[test]
fn model_picker_wheel_from_no_selection_starts_at_endpoints() {
    let (_temp, root) = temp_root();
    let (mut app, _tx, _logs) = test_app_with_channels(root);
    app.model_catalog = codex_catalog(15);
    app.composer.mode = ComposerMode::Interactive;
    app.composer
        .targets
        .entry(InteractiveHarness::Codex)
        .or_default()
        .model = None;
    app.composer.popover = Some(ComposerPopover::Model {
        value: String::new(),
        selected_preset: None,
        open_effort_after_selection: false,
    });
    render_to_buffer(&mut app, 120, 30);
    let picker = app
        .layout
        .model_picker
        .expect("composer model picker bounds");
    let border = |kind| {
        mouse(
            kind,
            picker.area.x + 1,
            picker.area.y + picker.area.height - 1,
        )
    };

    app.handle_mouse_event(border(MouseEventKind::ScrollDown));
    assert!(matches!(
        app.composer.popover,
        Some(ComposerPopover::Model {
            selected_preset: Some(0),
            ..
        })
    ));

    app.composer.popover = Some(ComposerPopover::Model {
        value: String::new(),
        selected_preset: None,
        open_effort_after_selection: false,
    });
    app.handle_mouse_event(border(MouseEventKind::ScrollUp));
    assert!(matches!(
        app.composer.popover,
        Some(ComposerPopover::Model {
            selected_preset: Some(15),
            ..
        })
    ));
    assert_eq!(app.composer.active_target_config().model, None);
}

#[test]
fn workflow_model_filtering_matches_chat_and_settings_behavior() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.model_catalog = serde_json::from_value(json!({"harnesses":{"codex":{"models":[
        {"value":"gpt-6.3-astra"},
        {"value":"gpt-6.2-sol"},
        {"value":"saved-custom"}
    ]}}}))
    .unwrap();
    app.forgra_config.harness_profiles.insert(
        "model-filter".to_owned(),
        HarnessProfile {
            opencode_agent: None,
            harness: HarnessKind::Codex,
            model: Some("gpt-6.3-astra".to_owned()),
            effort: None,
            codex_service_tier: None,
            codex_sandbox: None,
            approval_policy: None,
        },
    );
    for info in crate::harness_config::HARNESS_ROLE_INFOS {
        app.forgra_config
            .roles
            .insert(info.role, "model-filter".to_owned());
    }
    let workflow_id = app.composer.workflow_id.clone();
    let graph = app.workflow_graph_for_id(&workflow_id).unwrap();
    let step = graph.step("plan").unwrap();
    let values = |query: &str| {
        app.workflow_model_entries_for_query(&workflow_id, step, query)
            .into_iter()
            .map(|entry| entry.value)
            .collect::<Vec<_>>()
    };
    assert_eq!(values(""), ["gpt-6.3-astra", "gpt-6.2-sol", "saved-custom"]);
    assert_eq!(values("astra"), ["gpt-6.3-astra"]);
    assert_eq!(values("GPT-6.2"), ["gpt-6.2-sol"]);
    assert_eq!(values("astra 6.3"), ["gpt-6.3-astra"]);
    assert_eq!(
        values("gpt-6.3-astra"),
        ["gpt-6.3-astra", "gpt-6.2-sol", "saved-custom"]
    );
    assert_eq!(
        values("missing"),
        ["gpt-6.3-astra", "gpt-6.2-sol", "saved-custom"]
    );
}

#[test]
fn rework_model_hint_filtering_wheel_and_hint_click_stay_uncommitted() {
    let (_temp, root) = temp_root();
    let run =
        seed_review_approval_run(&root, json!({"blockers":[{"impact":"high","issue":"one"}]}));
    let (mut app, tx, logs) = test_app_with_channels(root);
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
    let press = |app: &mut TuiApp, code| {
        app.handle_key(KeyEvent::new(code, KeyModifiers::NONE), &tx, &logs)
            .unwrap();
    };
    render_to_text(&mut app, 110, 34);
    press(&mut app, KeyCode::Char('P'));
    press(&mut app, KeyCode::Down);
    press(&mut app, KeyCode::Enter);
    assert!(render_to_text(&mut app, 110, 34).contains("Neon"));
    press(&mut app, KeyCode::Char('M'));
    render_to_text(&mut app, 110, 34);
    let hit = app.layout.model_picker.expect("rework model picker bounds");
    assert_eq!(hit.kind, ModelPickerKind::ReworkModel);
    let count = app
        .user_question_state
        .as_mut()
        .unwrap()
        .review
        .as_mut()
        .unwrap()
        .labels(ReviewControl::Model)
        .len();
    assert!(count > 1, "fixture needs multiple models");
    app.user_question_state
        .as_mut()
        .unwrap()
        .review
        .as_mut()
        .unwrap()
        .picker
        .as_mut()
        .unwrap()
        .index = Some(0);
    render_to_text(&mut app, 110, 34);
    app.handle_mouse_event(mouse(
        MouseEventKind::ScrollDown,
        hit.area.x + 1,
        hit.area.y + hit.area.height - 1,
    ));
    let index = |app: &TuiApp| {
        app.user_question_state
            .as_ref()
            .unwrap()
            .review
            .as_ref()
            .unwrap()
            .picker
            .as_ref()
            .unwrap()
            .index
    };
    assert_eq!(index(&app), Some(1));
    app.handle_mouse_event(mouse(
        MouseEventKind::ScrollUp,
        hit.area.x + 1,
        hit.area.y + hit.area.height - 1,
    ));
    assert_eq!(index(&app), Some(0));
    app.handle_mouse_event(mouse(
        MouseEventKind::ScrollUp,
        hit.area.x + 1,
        hit.area.y + hit.area.height - 1,
    ));
    assert_eq!(index(&app), Some(0));
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        hit.area.x + hit.area.width / 2,
        hit.area.y + hit.area.height - 1,
    ));
    assert_eq!(index(&app), Some(0));
    assert!(
        app.user_question_state
            .as_ref()
            .unwrap()
            .review
            .as_ref()
            .unwrap()
            .picker
            .is_some()
    );
    for ch in "argon!".chars() {
        press(&mut app, KeyCode::Char(ch));
    }
    let screen = render_to_text(&mut app, 110, 34);
    assert!(screen.contains("Rework model / argon!"), "{screen}");
    assert!(screen.contains("No matching models"), "{screen}");
    press(&mut app, KeyCode::Backspace);
    let screen = render_to_text(&mut app, 110, 34);
    assert!(screen.contains("Rework model / argon"), "{screen}");
    assert!(screen.contains("Filter: argon"), "{screen}");
}

#[test]
fn model_picker_filtering_wheel_and_repaint_are_disk_free() {
    let (_temp, root) = temp_root();
    let (mut app, tx, logs) = test_app_with_channels(root);
    app.model_catalog = codex_catalog(15);
    app.composer.mode = ComposerMode::Interactive;
    app.composer.popover = Some(ComposerPopover::Model {
        value: String::new(),
        selected_preset: None,
        open_effort_after_selection: false,
    });
    let _guard = crate::tui::guarded_fs::forbid_io();
    for warm in [false, true] {
        if warm {
            render_to_text(&mut app, 120, 30);
        }
        render_to_text(&mut app, 120, 30);
        for ch in "model-1".chars() {
            app.handle_key(
                KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
                &tx,
                &logs,
            )
            .unwrap();
            let _ = render_to_text(&mut app, 120, 30);
        }
        app.handle_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE), &tx, &logs)
            .unwrap();
        let picker = app.layout.model_picker.expect("composer model bounds");
        app.handle_mouse_event(mouse(
            MouseEventKind::ScrollDown,
            picker.area.x + 1,
            picker.area.y + picker.area.height - 1,
        ));
        let _ = render_to_text(&mut app, 120, 30);
        app.handle_key(
            KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE),
            &tx,
            &logs,
        )
        .unwrap();
        let _ = render_to_text(&mut app, 120, 30);
        app.composer.popover = Some(ComposerPopover::Model {
            value: String::new(),
            selected_preset: None,
            open_effort_after_selection: false,
        });
    }
}

#[test]
fn settings_model_hint_and_outside_wheel_do_not_scroll_background() {
    let (_temp, root) = temp_root();
    let (mut app, _tx, _logs) = test_app_with_channels(root);
    app.model_catalog = codex_catalog(3);
    app.open_core_tab(MainView::Settings);
    app.settings.selection = SettingsSelection::Role(0);
    app.settings.selected_column = SettingsColumn::Model;
    app.settings.popover = Some(SettingsPopover::Model {
        value: "model-00".to_owned(),
        selected_entry: Some(0),
    });
    let buffer = render_to_buffer(&mut app, 140, 40);
    let picker = app
        .layout
        .model_picker
        .expect("settings model picker bounds");
    assert_eq!(picker.kind, ModelPickerKind::SettingsModel);
    let hint = buffer_row_text(
        &buffer,
        picker.area.y + picker.area.height - 1,
        picker.area.x + 1,
        picker.area.width - 2,
    );
    assert!(hint.contains("Type to filter"), "{hint}");
    assert!(!hint.contains("Scroll"), "{hint}");
    let before = app.settings.selection;
    app.handle_mouse_event(mouse(MouseEventKind::ScrollDown, 0, 0));
    assert_eq!(app.settings.selection, before);
    assert!(matches!(
        app.settings.popover,
        Some(SettingsPopover::Model {
            selected_entry: Some(0),
            ..
        })
    ));
}

#[test]
fn rework_pickers_anchor_to_buttons_and_highlight_active_control() {
    let (_temp, root) = temp_root();
    let run =
        seed_review_approval_run(&root, json!({"blockers":[{"impact":"high","issue":"one"}]}));
    let (mut app, tx, logs) = test_app_with_channels(root);
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
    let press = |app: &mut TuiApp, code| {
        app.handle_key(KeyEvent::new(code, KeyModifiers::NONE), &tx, &logs)
            .unwrap();
    };
    let _guard = crate::tui::guarded_fs::forbid_io();
    render_to_text(&mut app, 110, 34);
    let hit = app.layout.approval_body_hit.clone().expect("approval body");
    let model_button = hit.model_button.expect("model button");
    let provider_button = hit.provider_button.expect("provider button");
    let effort_button = hit.effort_button.expect("effort button");

    press(&mut app, KeyCode::Char('m'));
    let buffer = render_to_buffer(&mut app, 110, 34);
    let picker_hit = app.layout.model_picker.expect("rework model picker bounds");
    assert_eq!(picker_hit.kind, ModelPickerKind::ReworkModel);
    let picker = picker_hit.area;
    assert_eq!(
        picker.x,
        model_button.x.min(110u16.saturating_sub(picker.width)),
        "picker aligns to the model button, clamped to the terminal"
    );
    assert!(
        picker.y == model_button.bottom() || picker.bottom() == model_button.y,
        "picker sits beside the model button: {picker:?} vs {model_button:?}"
    );
    assert!(
        buffer[(model_button.x, model_button.y)]
            .modifier
            .contains(Modifier::REVERSED),
        "active model button is highlighted"
    );
    assert!(
        !buffer[(provider_button.x, provider_button.y)]
            .modifier
            .contains(Modifier::REVERSED),
        "inactive provider button is not highlighted"
    );
    let row = app.layout.approval_body_hit.as_ref().unwrap().effort_rows[0].0;
    assert_eq!((row.x - 1, row.y - 1), (picker.x, picker.y));

    let width = picker.width;
    assert!(width <= 56);
    for ch in "argon".chars() {
        press(&mut app, KeyCode::Char(ch));
        render_to_text(&mut app, 110, 34);
    }
    let filtered = app
        .layout
        .model_picker
        .expect("filtered picker bounds")
        .area;
    assert_eq!(filtered.width, width, "width stays stable while filtering");
    // Clicking another control dismisses this picker without opening another.
    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            provider_button.x,
            provider_button.y,
        ),
        &tx,
        &logs,
    )
    .unwrap();
    assert!(
        app.user_question_state
            .as_ref()
            .unwrap()
            .review
            .as_ref()
            .unwrap()
            .picker
            .is_none(),
        "clicking the provider button only dismisses the model picker"
    );

    // Mouse activation anchors the effort picker to its button too.
    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            effort_button.x,
            effort_button.y,
        ),
        &tx,
        &logs,
    )
    .unwrap();
    let buffer = render_to_buffer(&mut app, 110, 34);
    let text = buffer_to_text(&buffer);
    assert!(text.contains("Rework effort"), "{text}");
    assert!(text.contains("This repair only"), "{text}");
    let hit = app.layout.approval_body_hit.as_ref().unwrap();
    let row = hit.effort_rows[0].0;
    let effort_button = hit.effort_button.unwrap();
    let (_, scope_y) = text_position(&buffer, "This repair only").unwrap();
    assert!(
        row.y - 1 == effort_button.bottom() || scope_y + 2 == effort_button.y,
        "effort picker sits beside its button: row {row:?} vs {effort_button:?}"
    );
    assert!(
        buffer[(effort_button.x, effort_button.y)]
            .modifier
            .contains(Modifier::REVERSED),
        "active effort button is highlighted"
    );
    press(&mut app, KeyCode::Esc);
    assert!(
        app.user_question_state
            .as_ref()
            .unwrap()
            .review
            .as_ref()
            .unwrap()
            .picker
            .is_none()
    );

    // Keyboard shortcuts are unavailable while editing feedback, but the
    // buttons still anchor their pickers there. Opening the editor is an
    // explicit action that checks the saved question on disk.
    drop(_guard);
    press(&mut app, KeyCode::Enter);
    let _guard = crate::tui::guarded_fs::forbid_io();
    assert!(app.plan_approval_feedback.is_some());
    render_to_text(&mut app, 110, 34);
    let model_button = app
        .layout
        .approval_body_hit
        .as_ref()
        .unwrap()
        .model_button
        .expect("model button while editing feedback");
    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            model_button.x,
            model_button.y,
        ),
        &tx,
        &logs,
    )
    .unwrap();
    let buffer = render_to_buffer(&mut app, 110, 34);
    let picker = app
        .layout
        .model_picker
        .expect("feedback model picker bounds")
        .area;
    assert!(
        picker.y == model_button.bottom() || picker.bottom() == model_button.y,
        "feedback picker sits beside the model button: {picker:?} vs {model_button:?}"
    );
    assert!(
        buffer[(model_button.x, model_button.y)]
            .modifier
            .contains(Modifier::REVERSED),
        "active model button is highlighted while editing feedback"
    );
    press(&mut app, KeyCode::Esc);
    assert!(
        app.user_question_state
            .as_ref()
            .unwrap()
            .review
            .as_ref()
            .unwrap()
            .picker
            .is_none()
    );
    assert!(app.plan_approval_feedback.is_some());
}

struct ReviewPickerFixture {
    _temp: TempDir,
    app: TuiApp,
    tx: mpsc::UnboundedSender<TuiMessage>,
    logs: mpsc::UnboundedSender<crate::task_runner::TaskEvent>,
}

fn review_picker_fixture(long_model: bool) -> ReviewPickerFixture {
    let (temp, root) = temp_git_root();
    let run = seed_review_approval_run(
        &root,
        json!({"blockers":[{"impact":"high","issue":"one"},{"impact":"high","issue":"two"}]}),
    );
    let mut models: Vec<_> = (0..12)
        .map(|index| {
            json!({
                "value": format!("review-model-{index:02}"),
                "efforts": ["low", "medium", "high"]
            })
        })
        .collect();
    if long_model {
        models.push(json!({
            "value": format!("review-long-{}", "x".repeat(80)),
            "efforts": ["low"]
        }));
    }
    let catalog = serde_json::from_value(json!({"harnesses":{"codex":{"models":models}}})).unwrap();
    crate::harness_catalog::save_tui_model_catalog(&root, &catalog).unwrap();
    let (mut app, tx, logs) = test_app_with_channels(root);
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
    app.recent_tasks = vec![run];
    project_fixture_tasks(&mut app);
    ReviewPickerFixture {
        _temp: temp,
        app,
        tx,
        logs,
    }
}

fn rework_picker_reason(app: &TuiApp) -> String {
    let draft = app
        .user_question_state
        .as_ref()
        .unwrap()
        .review
        .as_ref()
        .unwrap();
    let auto = crate::tui::model_execution::repair_preview(draft)
        .map_or_else(|| "Provider".to_owned(), |preview| preview.auto_target);
    if draft.levels().is_empty() {
        "Provider managed or unavailable".into()
    } else if let Some(decision) = draft.recommendation() {
        format!(
            "{} · {} → {auto}",
            decision.reason,
            decision
                .baseline
                .as_deref()
                .map_or("Provider", review_effort_label)
        )
    } else {
        "Unavailable".into()
    }
}

#[test]
fn rework_pickers_anchor_to_all_buttons_clamp_and_keep_width_stable() {
    let ReviewPickerFixture {
        _temp,
        mut app,
        tx,
        logs,
    } = review_picker_fixture(true);
    let press = |app: &mut TuiApp, code| {
        app.handle_key(KeyEvent::new(code, KeyModifiers::NONE), &tx, &logs)
            .unwrap();
    };
    let click = |app: &mut TuiApp, x, y| {
        app.handle_mouse_event_with_channels(
            mouse(MouseEventKind::Down(MouseButton::Left), x, y),
            &tx,
            &logs,
        )
        .unwrap();
    };
    let picker = |app: &TuiApp| {
        app.user_question_state
            .as_ref()
            .unwrap()
            .review
            .as_ref()
            .unwrap()
            .picker
            .clone()
    };
    let active_rect = |hit: &crate::tui::shell::ApprovalBodyHit, kind| match kind {
        ReviewControl::Provider => hit.provider_button,
        ReviewControl::Model => hit.model_button,
        ReviewControl::Effort => hit.effort_button,
    };
    let menu_rect = |app: &TuiApp,
                     hit: &crate::tui::shell::ApprovalBodyHit,
                     kind: ReviewControl,
                     active: Rect| {
        if kind == ReviewControl::Model {
            return app.layout.model_picker.expect("model picker").area;
        }
        let rows = &hit.effort_rows;
        assert!(!rows.is_empty(), "{kind:?} picker rows");
        let width = rows[0].0.width + 2;
        let x = rows[0].0.x - 1;
        let first = rows.iter().map(|(rect, _)| rect.y).min().unwrap();
        let last = rows.iter().map(|(rect, _)| rect.y).max().unwrap();
        let (y, height) = if first.saturating_sub(1) == active.bottom() {
            (active.bottom(), last + 3 - active.bottom())
        } else if last + 3 == active.y {
            (first - 1, active.y.saturating_sub(first - 1))
        } else {
            panic!("picker rows {rows:?} do not start beside {active:?}");
        };
        Rect::new(x, y, width, height)
    };
    let _guard = crate::tui::guarded_fs::forbid_io();
    for _ in 0..2 {
        render_to_text(&mut app, 80, 24);
    }
    let reason = rework_picker_reason(&app);

    for (key, kind) in [
        ('p', ReviewControl::Provider),
        ('m', ReviewControl::Model),
        ('f', ReviewControl::Effort),
    ] {
        press(&mut app, KeyCode::Char(key));
        let buffer = render_to_buffer(&mut app, 80, 24);
        let hit = app.layout.approval_body_hit.clone().expect("review body");
        assert_eq!(picker(&app).expect("open picker").kind, kind);
        let active = active_rect(&hit, kind).expect("active button");
        for (rect, control) in [
            (hit.provider_button, ReviewControl::Provider),
            (hit.model_button, ReviewControl::Model),
            (hit.effort_button, ReviewControl::Effort),
        ] {
            if let Some(rect) = rect {
                assert_eq!(
                    buffer[(rect.x, rect.y)]
                        .modifier
                        .contains(Modifier::REVERSED),
                    control == kind,
                    "{control:?} button highlight while {kind:?} is open"
                );
            }
        }
        let menu = menu_rect(&app, &hit, kind, active);
        assert!(menu.width > 0 && menu.width <= 56, "{kind:?}: {menu:?}");
        assert!(menu.x + menu.width <= 80, "{kind:?}: {menu:?}");
        assert_eq!(
            menu.x,
            active.x.min(80u16.saturating_sub(menu.width)),
            "{kind:?} picker {menu:?} beside {active:?}"
        );
        assert!(
            menu.y == active.bottom() || menu.bottom() == active.y,
            "{kind:?} picker {menu:?} beside {active:?}"
        );
        let text = buffer_to_text(&buffer);
        match kind {
            ReviewControl::Provider => {
                assert_eq!(menu.width, 47);
                assert!(text.contains("Rework provider"), "{text}");
                assert!(
                    text.contains("Applies to future Implement work on this task"),
                    "{text}"
                );
            }
            ReviewControl::Model => {
                assert_eq!(menu.width, 56);
                assert!(text.contains("Rework model /"), "{text}");
                assert!(
                    text.contains("Applies to future Implement work on this task"),
                    "{text}"
                );
            }
            ReviewControl::Effort => {
                assert_eq!(menu.width, text_width_for_effort(&app, &reason));
                assert!(text.contains("Rework effort"), "{text}");
                assert!(text.contains("This repair only"), "{text}");
                assert!(text.contains("Auto · "), "{text}");
                let labels = app
                    .user_question_state
                    .as_ref()
                    .unwrap()
                    .review
                    .as_ref()
                    .unwrap()
                    .labels(ReviewControl::Effort)
                    .len() as u16;
                if menu.height >= labels + 4 {
                    assert!(text.contains(&reason), "{text}");
                }
            }
        }
        press(&mut app, KeyCode::Esc);
        assert!(picker(&app).is_none());
    }

    // Long model lists shorten to the roomier side, scroll the highlighted
    // row into view, and keep the unfiltered width while filtering.
    press(&mut app, KeyCode::Char('m'));
    let buffer = render_to_buffer(&mut app, 80, 14);
    let menu = app.layout.model_picker.expect("model picker").area;
    assert_eq!(menu.width, 56);
    let count = app
        .user_question_state
        .as_ref()
        .unwrap()
        .review
        .as_ref()
        .unwrap()
        .labels(ReviewControl::Model)
        .len();
    assert!(count > 4, "expected a scrolling model list, got {count}");
    assert!(menu.height < count as u16 + 3);
    assert!(buffer_to_text(&buffer).contains("Applies to future Implement work on this task"));
    let hit = app.layout.approval_body_hit.clone().expect("review body");
    let active = hit.model_button.expect("model button");
    assert_eq!(menu.x, active.x.min(80u16.saturating_sub(menu.width)));
    assert!(menu.y == active.bottom() || menu.bottom() == active.y);

    let before = picker(&app).unwrap().index;
    app.handle_mouse_event(mouse(MouseEventKind::ScrollDown, menu.x + 1, menu.y + 1));
    assert_eq!(
        picker(&app).unwrap().index,
        Some((before.unwrap_or(0) + 1) % count),
        "wheel inside final picker bounds scrolls the selection"
    );
    let after_inside = picker(&app).unwrap().index;
    app.handle_mouse_event(mouse(MouseEventKind::ScrollDown, 0, 0));
    assert_eq!(
        picker(&app).unwrap().index,
        after_inside,
        "wheel outside the picker is consumed without scrolling"
    );
    click(&mut app, menu.x + 1, menu.bottom() - 1);
    assert!(
        picker(&app).is_some(),
        "hint border click keeps picker open"
    );

    let current = picker(&app).unwrap().index.unwrap_or(0);
    let steps = (count - 1 + count - current) % count;
    for _ in 0..steps {
        press(&mut app, KeyCode::Down);
    }
    render_to_buffer(&mut app, 80, 14);
    let menu = app.layout.model_picker.expect("model picker").area;
    let hit = app.layout.approval_body_hit.clone().expect("review body");
    assert_eq!(picker(&app).unwrap().index, Some(count - 1));
    assert!(
        hit.effort_rows.iter().any(|(_, index)| *index == count - 1),
        "highlighted last model is visible: {:?}",
        hit.effort_rows
    );
    for (rect, _) in &hit.effort_rows {
        assert_eq!(rect.x, menu.x + 1);
        assert_eq!(rect.width, menu.width - 2);
        assert!(
            rect.y > menu.y && rect.y < menu.bottom() - 2,
            "{rect:?} inside {menu:?}"
        );
    }

    for ch in "review-model-03".chars() {
        press(&mut app, KeyCode::Char(ch));
        render_to_buffer(&mut app, 80, 14);
        assert_eq!(
            app.layout.model_picker.expect("model picker").area.width,
            56,
            "width stays stable while filtering"
        );
    }
    let buffer = render_to_buffer(&mut app, 80, 14);
    let text = buffer_to_text(&buffer);
    assert!(text.contains("review-model-03"), "{text}");
    let hit = app.layout.approval_body_hit.clone().expect("review body");
    assert!(!hit.effort_rows.is_empty());
    let row = hit.effort_rows[0].0;
    click(&mut app, row.x, row.y);
    assert!(picker(&app).is_none());
    let draft = app
        .user_question_state
        .as_ref()
        .unwrap()
        .review
        .as_ref()
        .unwrap();
    assert_eq!(
        draft.pending.as_ref().map(|m| m.model.as_str()),
        Some("review-model-03")
    );

    // Empty results keep the unfiltered width, scope line and dismissal.
    render_to_buffer(&mut app, 80, 24);
    press(&mut app, KeyCode::Char('m'));
    render_to_buffer(&mut app, 80, 24);
    for ch in "zzz".chars() {
        press(&mut app, KeyCode::Char(ch));
    }
    let buffer = render_to_buffer(&mut app, 80, 14);
    let hit = app.layout.approval_body_hit.clone().expect("review body");
    let text = buffer_to_text(&buffer);
    assert_eq!(
        app.layout.model_picker.expect("model picker").area.width,
        56
    );
    assert!(hit.effort_rows.is_empty());
    assert!(text.contains("No matching models"), "{text}");
    assert!(
        text.contains("Applies to future Implement work on this task"),
        "{text}"
    );
    // Clicking another control dismisses this picker without opening another.
    let provider = hit.provider_button.expect("provider button");
    click(&mut app, provider.x, provider.y);
    assert!(picker(&app).is_none());
    render_to_buffer(&mut app, 80, 24);
    assert!(!render_to_text(&mut app, 80, 24).contains("Rework provider"));
    // Mouse activation opens the provider picker beside its button.
    let hit = app.layout.approval_body_hit.clone().expect("review body");
    let provider = hit.provider_button.expect("provider button");
    click(&mut app, provider.x, provider.y);
    assert_eq!(
        picker(&app).expect("provider picker").kind,
        ReviewControl::Provider
    );
    render_to_buffer(&mut app, 80, 24);
    let buffer = render_to_buffer(&mut app, 80, 24);
    assert!(buffer_to_text(&buffer).contains("Rework provider"));
    press(&mut app, KeyCode::Esc);
    assert!(picker(&app).is_none());

    // Compact [P]/[M]/[F] buttons still anchor and highlight their pickers.
    let compact = render_to_text(&mut app, 48, 19);
    assert!(
        compact.contains("[P]") && compact.contains("[M]") && compact.contains("[F]"),
        "{compact}"
    );
    for (key, kind, scope) in [
        (
            'p',
            ReviewControl::Provider,
            "Applies to future Implement work on this task",
        ),
        (
            'm',
            ReviewControl::Model,
            "Applies to future Implement work on this task",
        ),
        ('f', ReviewControl::Effort, "This repair only"),
    ] {
        press(&mut app, KeyCode::Char(key));
        let buffer = render_to_buffer(&mut app, 48, 19);
        let hit = app.layout.approval_body_hit.clone().expect("review body");
        assert_eq!(picker(&app).expect("compact picker").kind, kind);
        let active = active_rect(&hit, kind).expect("compact active button");
        assert_eq!(active.width, 3);
        for (rect, control) in [
            (hit.provider_button, ReviewControl::Provider),
            (hit.model_button, ReviewControl::Model),
            (hit.effort_button, ReviewControl::Effort),
        ] {
            if let Some(rect) = rect {
                assert_eq!(
                    buffer[(rect.x, rect.y)]
                        .modifier
                        .contains(Modifier::REVERSED),
                    control == kind
                );
            }
        }
        let menu = menu_rect(&app, &hit, kind, active);
        assert_eq!(menu.x, active.x.min(48u16.saturating_sub(menu.width)));
        assert!(menu.y == active.bottom() || menu.bottom() == active.y);
        assert!(buffer_to_text(&buffer).contains(scope));
        press(&mut app, KeyCode::Esc);
        assert!(picker(&app).is_none());
    }
}

fn text_width_for_effort(app: &TuiApp, reason: &str) -> u16 {
    let draft = app
        .user_question_state
        .as_ref()
        .unwrap()
        .review
        .as_ref()
        .unwrap();
    let mut labels = draft.unfiltered_labels(ReviewControl::Effort);
    if !labels.is_empty() {
        labels[0] = format!(
            "Auto · {}",
            crate::tui::model_execution::repair_preview(draft)
                .map_or_else(|| "Provider".to_owned(), |preview| preview.auto_target)
        );
    }
    let refs = labels.iter().map(String::as_str).collect::<Vec<_>>();
    picker_width(
        &refs,
        " Rework effort ",
        &["This repair only", reason, "No matching models"],
        2,
    )
}

#[test]
fn rework_effort_picker_hides_reason_on_short_screens_and_recenters() {
    let ReviewPickerFixture {
        _temp,
        mut app,
        tx,
        logs,
    } = review_picker_fixture(true);
    let press = |app: &mut TuiApp, code| {
        app.handle_key(KeyEvent::new(code, KeyModifiers::NONE), &tx, &logs)
            .unwrap();
    };
    let _guard = crate::tui::guarded_fs::forbid_io();
    for _ in 0..2 {
        render_to_text(&mut app, 80, 24);
    }
    let labels = app
        .user_question_state
        .as_ref()
        .unwrap()
        .review
        .as_ref()
        .unwrap()
        .labels(ReviewControl::Effort)
        .len();
    let reason = rework_picker_reason(&app);
    press(&mut app, KeyCode::Char('f'));
    render_to_buffer(&mut app, 80, 24);

    let mut saw_hidden_reason = false;
    let mut saw_missing_button = false;
    for height in 5..=16 {
        let buffer = render_to_buffer(&mut app, 80, height);
        let hit = app.layout.approval_body_hit.clone().expect("review body");
        let text = buffer_to_text(&buffer);
        let (title_x, title_y) = text_position(&buffer, "Rework effort")
            .unwrap_or_else(|| panic!("missing picker title at height {height}: {text}"));
        let menu_x = title_x.saturating_sub(2);
        let (scope_x, scope_y) = text_position(&buffer, "This repair only")
            .unwrap_or_else(|| panic!("missing scope at height {height}: {text}"));
        let menu_bottom = scope_y + 2;
        let menu_height = menu_bottom.saturating_sub(title_y);
        assert_eq!(scope_x, menu_x + 1, "height {height}");
        assert!(menu_height >= 4, "height {height}: {text}");
        assert!(!hit.effort_rows.is_empty(), "height {height}: {text}");
        let menu_width = hit.effort_rows[0].0.width + 2;
        for (rect, _) in &hit.effort_rows {
            assert_eq!(rect.x, menu_x + 1, "height {height}");
            assert_eq!(rect.width, menu_width - 2, "height {height}");
            assert!(
                rect.y > title_y && rect.y < menu_bottom - 2,
                "height {height}"
            );
        }
        let show_reason = text.contains(&reason);
        if show_reason {
            assert!(
                menu_height >= labels as u16 + 4,
                "height {height} shows reason without room for every option: {text}"
            );
        } else {
            saw_hidden_reason = true;
            assert!(
                menu_height <= labels as u16 + 3,
                "height {height} hides reason with room to spare: {text}"
            );
        }
        if let Some(button) = hit.effort_button {
            assert_eq!(
                menu_x,
                button.x.min(80u16.saturating_sub(menu_width)),
                "height {height} anchored picker"
            );
            let adjacent = title_y == button.bottom() || menu_bottom == button.y;
            if !adjacent {
                let above = button.y;
                let below = height.saturating_sub(button.bottom());
                assert!(
                    above < 4 && below < 4,
                    "height {height} overlaps {button:?} beside {menu_x}/{menu_width}"
                );
            }
        } else {
            saw_missing_button = true;
            assert_eq!(
                menu_x,
                (80u16.saturating_sub(menu_width)) / 2,
                "height {height} centered without button"
            );
        }
    }
    assert!(
        saw_hidden_reason,
        "short screens must hide the Auto explanation before scope/options"
    );
    assert!(
        saw_missing_button,
        "short screens exercise unavailable control placement"
    );
    press(&mut app, KeyCode::Esc);

    // Losing the control centers the picker without losing filter state.
    press(&mut app, KeyCode::Char('m'));
    for ch in "model-1".chars() {
        press(&mut app, KeyCode::Char(ch));
    }
    press(&mut app, KeyCode::Down);
    render_to_buffer(&mut app, 80, 24);
    let anchored = app.layout.model_picker.expect("anchored model picker").area;
    let button = app
        .layout
        .approval_body_hit
        .clone()
        .unwrap()
        .model_button
        .expect("model button");
    assert_eq!(
        anchored.x,
        button.x.min(80u16.saturating_sub(anchored.width))
    );
    let context = app
        .user_question_state
        .as_mut()
        .unwrap()
        .review
        .as_mut()
        .unwrap()
        .context
        .take();
    assert!(context.is_some());
    render_to_buffer(&mut app, 80, 24);
    let centered = app.layout.model_picker.expect("centered model picker").area;
    assert_eq!(centered.x, (80u16.saturating_sub(centered.width)) / 2);
    assert_eq!(centered.y, (24u16.saturating_sub(centered.height)) / 2);
    let draft = app
        .user_question_state
        .as_ref()
        .unwrap()
        .review
        .as_ref()
        .unwrap();
    assert_eq!(draft.picker.as_ref().unwrap().query, "model-1");
    assert_eq!(draft.picker.as_ref().unwrap().index, Some(1));
    app.user_question_state
        .as_mut()
        .unwrap()
        .review
        .as_mut()
        .unwrap()
        .context = context;
    render_to_buffer(&mut app, 80, 24);
    let restored = app.layout.model_picker.expect("restored model picker").area;
    let button = app
        .layout
        .approval_body_hit
        .clone()
        .unwrap()
        .model_button
        .expect("restored model button");
    assert_eq!(
        restored.x,
        button.x.min(80u16.saturating_sub(restored.width))
    );
    assert!(restored.y == button.bottom() || restored.bottom() == button.y);
    let draft = app
        .user_question_state
        .as_ref()
        .unwrap()
        .review
        .as_ref()
        .unwrap();
    assert_eq!(draft.picker.as_ref().unwrap().query, "model-1");
    assert_eq!(draft.picker.as_ref().unwrap().index, Some(1));
    press(&mut app, KeyCode::Esc);
}
