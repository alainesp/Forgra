use super::*;

const COPILOT_SAMPLE: &str = "Premium requests remaining 3 / 10";

fn fragment_colors(buffer: &Buffer, line: &str, fragment: &str) -> Vec<Color> {
    let (x, y) = buffer_fragment_position(buffer, line, fragment);
    (0..fragment.len())
        .map(|offset| buffer[(x + offset as u16, y)].fg)
        .collect()
}

fn row_text_for_line(buffer: &Buffer, line: &str) -> String {
    let (_, y) = buffer_fragment_position(buffer, line, line);
    buffer_row_text(buffer, y, 0, buffer.area.width)
}

fn assert_fragment_color(buffer: &Buffer, line: &str, fragment: &str, expected: Color) {
    let colors = fragment_colors(buffer, line, fragment);
    assert!(
        colors.iter().all(|color| *color == expected),
        "{fragment:?} in {line:?}: {colors:?} != {expected:?}"
    );
}

#[test]
fn copilot_overview_error_states_use_palette_error() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.composer.mode = ComposerMode::Interactive;
    app.composer.interactive_harness = InteractiveHarness::Copilot;
    app.sync_limit_relevance();
    assert!(app.limit_relevance.copilot);
    assert!(app.limit_relevance.provider_relevant(HarnessKind::Copilot));
    app.open_limits_view(Rect::new(2, 14, 18, 1), LimitsView::Overview);
    assert_eq!(
        app.harness_limits_overlay.as_ref().unwrap().view,
        LimitsView::Overview
    );

    // Opening the overview marks a refresh due, so set the exact state to
    // render after opening.
    app.copilot_limits
        .set_state_for_test(None, false, false, false);
    let buffer = render_to_buffer(&mut app, 120, 40);
    let text = buffer_to_text(&buffer);
    assert!(text.contains("Copilot"), "{text}");
    assert_fragment_color(
        &buffer,
        "Account limits unavailable",
        "Account limits unavailable",
        app.palette.error,
    );

    app.copilot_limits
        .set_state_for_test(Some(COPILOT_SAMPLE.into()), false, false, true);
    let buffer = render_to_buffer(&mut app, 120, 40);
    let stale_line = format!("{COPILOT_SAMPLE} · just now · stale");
    assert!(buffer_to_text(&buffer).contains(&stale_line));
    assert_fragment_color(&buffer, &stale_line, COPILOT_SAMPLE, app.palette.accent);
    assert_fragment_color(&buffer, &stale_line, "just now", app.palette.accent);
    assert_fragment_color(&buffer, &stale_line, "stale", app.palette.error);

    app.copilot_limits
        .set_state_for_test(None, true, false, false);
    let buffer = render_to_buffer(&mut app, 120, 40);
    assert!(buffer_to_text(&buffer).contains("Refreshing account limits"));
    assert_fragment_color(
        &buffer,
        "Refreshing account limits",
        "Refreshing account limits",
        app.palette.accent,
    );

    app.copilot_limits
        .set_state_for_test(Some(COPILOT_SAMPLE.into()), true, false, true);
    let buffer = render_to_buffer(&mut app, 120, 40);
    let refreshing_line = format!("{COPILOT_SAMPLE} · just now · refreshing");
    assert!(buffer_to_text(&buffer).contains(&refreshing_line));
    assert!(!row_text_for_line(&buffer, &refreshing_line).contains("stale"));
    assert_fragment_color(
        &buffer,
        &refreshing_line,
        COPILOT_SAMPLE,
        app.palette.accent,
    );
    assert_fragment_color(&buffer, &refreshing_line, "refreshing", app.palette.accent);

    app.copilot_limits
        .set_state_for_test(Some(COPILOT_SAMPLE.into()), false, false, false);
    let buffer = render_to_buffer(&mut app, 120, 40);
    let success_line = format!("{COPILOT_SAMPLE} · just now");
    assert!(buffer_to_text(&buffer).contains(&success_line));
    let row = row_text_for_line(&buffer, &success_line);
    assert!(
        !row.contains("stale") && !row.contains("refreshing"),
        "{row}"
    );
    assert_fragment_color(&buffer, &success_line, COPILOT_SAMPLE, app.palette.accent);
    assert_fragment_color(&buffer, &success_line, "just now", app.palette.accent);
}
