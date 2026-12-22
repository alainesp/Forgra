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
            selected_preset: Some(14),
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
