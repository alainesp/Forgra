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
