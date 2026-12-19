use super::*;

fn cell_width(text: &str) -> usize {
    UnicodeWidthStr::width(text)
}

fn cell_width_u16(text: &str) -> u16 {
    cell_width(text) as u16
}

fn hit_width(x_start: u16, x_end: u16) -> u16 {
    x_end.saturating_sub(x_start).saturating_add(1)
}

fn span_text(spans: &[ratatui::text::Span<'_>]) -> String {
    spans
        .iter()
        .map(|span| span.content.as_ref())
        .collect::<String>()
}

#[test]
fn text_truncation_respects_terminal_display_width() {
    let spans = truncate_spans_to_width(
        vec![
            ratatui::text::Span::raw("ab界cd"),
            ratatui::text::Span::raw("tail"),
        ],
        4,
    );
    let text = span_text(&spans);

    assert_eq!(text, "ab界");
    assert_eq!(cell_width(text.as_str()), 4);

    let compact = compact_name_part("界界界", 5);

    assert_eq!(compact, "界界…");
    assert_eq!(cell_width(compact.as_str()), 5);

    let title = truncate_title(&"界".repeat(30), 10);

    assert!(title.ends_with("..."));
    assert!(cell_width(title.as_str()) <= 10);
}

#[test]
fn rendered_hitboxes_use_terminal_display_width() {
    let (_temp, root) = temp_root();
    let file = root.join("界界界.txt");
    fs::write(&file, "hello\n").unwrap();
    let mut app = test_app(root);
    app.open_file_tab(file);
    let tab_id = app.active_tab_id().unwrap();

    render_to_text(&mut app, 140, 24);

    let hit = app
        .layout
        .tab_hits
        .iter()
        .find(|hit| hit.id == tab_id)
        .expect("file tab hit");
    let label = " 界界界.txt x ";
    let expected_width = cell_width_u16(label);
    assert_eq!(hit_width(hit.x_start, hit.x_end), expected_width);
    assert_eq!(
        hit.close_x,
        hit.x_start.saturating_add(expected_width).saturating_sub(2)
    );

    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.composer.mode = ComposerMode::Interactive;
    app.composer.targets.insert(
        InteractiveHarness::Codex,
        ComposerTargetConfig {
            agent_selection: Default::default(),
            model: Some("界界".to_owned()),
            effort: None,
            codex_service_tier: None,
            model_presets: Vec::new(),
        },
    );

    render_to_text(&mut app, 140, 24);

    let hit = composer_control_hit(&app, ComposerChip::Model);
    let expected_width = cell_width_u16("界界");
    assert_eq!(hit_width(hit.x_start, hit.x_end), expected_width);
}
