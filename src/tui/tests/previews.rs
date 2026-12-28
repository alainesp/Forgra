use super::*;

#[test]
fn artifact_preview_window_limits_large_multiline_rendering_to_visible_rows() {
    let text = ratatui::text::Text::from(
        (0..200)
            .map(|index| ratatui::text::Line::from(format!("artifact line {index:03}")))
            .collect::<Vec<_>>(),
    );

    let (wrapped, _) = wrap_artifact_preview(&text, &[], &[], 80);
    let window = artifact_preview_viewport_text(&wrapped, 50, 5);
    let lines = text_line_strings(&window);

    assert_eq!(lines.len(), 7);
    assert_eq!(lines.first().map(String::as_str), Some("artifact line 050"));
    assert_eq!(lines.last().map(String::as_str), Some("artifact line 056"));
    assert!(!lines.iter().any(|line| line == "artifact line 049"));
    assert!(!lines.iter().any(|line| line == "artifact line 057"));
}

#[test]
fn artifact_preview_window_wraps_long_single_lines() {
    let long_line = format!("{}TAIL", "x".repeat(100));
    let text = ratatui::text::Text::from(long_line);

    let (wrapped, _) = wrap_artifact_preview(&text, &[], &[], 20);
    let window = artifact_preview_viewport_text(&wrapped, 0, 4);
    let lines = text_line_strings(&window);

    assert_eq!(lines.len(), 6);
    assert!(
        lines
            .iter()
            .all(|line| UnicodeWidthStr::width(line.as_str()) <= 20)
    );
    assert_eq!(lines[0], "x".repeat(20));
    assert_eq!(lines[5], "TAIL");
}

#[test]
fn artifact_preview_window_scrolls_by_wrapped_visual_rows() {
    let text = ratatui::text::Text::from(vec![
        ratatui::text::Line::from("alpha beta gamma delta"),
        ratatui::text::Line::from("second line"),
    ]);

    let (wrapped, _) = wrap_artifact_preview(&text, &[], &[], 12);
    let window = artifact_preview_viewport_text(&wrapped, 1, 2);
    let lines = text_line_strings(&window);

    assert_eq!(lines.first().map(String::as_str), Some("gamma delta"));
    assert_eq!(lines.get(1).map(String::as_str), Some("second line"));
}
