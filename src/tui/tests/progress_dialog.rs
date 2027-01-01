use super::*;

fn left_click(
    app: &mut TuiApp,
    tx: &mpsc::UnboundedSender<TuiMessage>,
    logs: &mpsc::UnboundedSender<crate::task_runner::TaskEvent>,
    x: u16,
    y: u16,
) {
    app.handle_mouse_event_with_channels(
        mouse(MouseEventKind::Down(MouseButton::Left), x, y),
        tx,
        logs,
    )
    .unwrap();
}

fn app_with_progress(
    entry_count: usize,
    task: &str,
) -> (
    TestTempDir,
    TuiApp,
    mpsc::UnboundedSender<TuiMessage>,
    mpsc::UnboundedSender<crate::task_runner::TaskEvent>,
    u64,
) {
    use crate::agent_progress::{Entry, Status};

    let (temp, root) = temp_root();
    let (mut app, tx, logs) = test_app_with_channels(root);
    let (task_key, tab_id) = seed_active_task_tab(&mut app, "workflow");
    let active = app.active_tasks.get_mut(&task_key).expect("active task");
    active.progress.entries = (0..entry_count)
        .map(|index| Entry {
            text: format!("Item {index:02}"),
            status: Status::Pending,
        })
        .collect();
    let tool = json!({
        "title": "launch_subagent",
        "rawInput": {"name": "Alpha", "role": "explore", "prompt": task, "model": "model-x"},
    });
    active
        .progress
        .apply(crate::agent_progress::acp_tool("call", &tool, false).unwrap());
    (temp, app, tx, logs, tab_id)
}

fn open_centered_dialog(
    app: &mut TuiApp,
    tx: &mpsc::UnboundedSender<TuiMessage>,
    logs: &mpsc::UnboundedSender<crate::task_runner::TaskEvent>,
    tab_id: u64,
    width: u16,
    height: u16,
) {
    let _ = render_to_buffer(app, width, height);
    let hit = app
        .layout
        .progress_hits
        .iter()
        .find(|(_, id)| *id == tab_id)
        .map(|(area, _)| *area)
        .expect("progress summary hit");
    left_click(app, tx, logs, hit.x, hit.y);
    assert!(
        app.progress_dialog
            .as_ref()
            .is_some_and(|(id, _)| *id == tab_id),
        "summary click opens the centered dialog"
    );
}

fn dialog_view(app: &TuiApp) -> ProgressViewState {
    app.progress_dialog
        .as_ref()
        .expect("centered dialog open")
        .1
        .clone()
}

fn dialog_text(app: &mut TuiApp, width: u16, height: u16) -> String {
    buffer_to_text(&render_to_buffer(app, width, height))
}

fn assert_centered_dialog_title(app: &TuiApp, buffer: &ratatui::buffer::Buffer, expected: &str) {
    let rendered = dialog_view(app).rendered.expect("rendered dialog");
    let row: Vec<String> = (rendered.x..rendered.x.saturating_add(rendered.width))
        .map(|x| buffer[(x, rendered.y)].symbol().to_owned())
        .collect();
    assert_eq!(row[0], "┌", "title row {row:?}");
    assert_eq!(row[row.len() - 1], "┐", "title row {row:?}");
    let title_width = expected.chars().count();
    assert_eq!(
        row[1..1 + title_width].concat(),
        expected,
        "title row {row:?}"
    );
    for offset in 1..1 + title_width {
        let x = rendered.x.saturating_add(offset as u16);
        let cell = &buffer[(x, rendered.y)];
        assert_eq!(cell.fg, app.palette.text, "title {x} {expected:?}");
        assert!(
            !cell.modifier.contains(ratatui::style::Modifier::BOLD),
            "title bold {x} {expected:?}"
        );
    }
    for offset in 1 + title_width..row.len() - 1 {
        let x = rendered.x.saturating_add(offset as u16);
        let cell = &buffer[(x, rendered.y)];
        assert_eq!(cell.symbol(), "─", "border dash {x} {expected:?}");
        assert_eq!(cell.fg, app.palette.border, "border dash {x} {expected:?}");
    }
}

#[test]
fn centered_progress_dialog_toggle_clicks_keyboard_and_reopen() {
    let long_task = "word ".repeat(30).trim().to_owned() + " hidden-tail-marker";
    let (_temp, mut app, tx, logs, tab_id) = app_with_progress(2, &long_task);
    open_centered_dialog(&mut app, &tx, &logs, tab_id, 80, 24);

    let text = dialog_text(&mut app, 80, 24);
    assert!(text.contains("[ Show more ]"), "{text}");
    assert!(text.contains('…'), "{text}");
    assert!(!text.contains("hidden-tail-marker"), "{text}");
    let view = dialog_view(&app);
    assert_eq!(view.toggles.len(), 1, "{text}");
    assert_eq!(view.toggles[0].0, "call/0");
    let toggle = view.toggles[0].1;
    let rendered = view.rendered.expect("rendered dialog");

    // Exact button toggles; dialog stays open.
    left_click(&mut app, &tx, &logs, toggle.x, toggle.y);
    assert!(app.progress_dialog.is_some());
    assert!(dialog_view(&app).expanded.contains("call/0"));
    let text = dialog_text(&mut app, 80, 24);
    assert!(text.contains("hidden-tail-marker"), "{text}");
    assert!(text.contains("[ Show less ]"), "{text}");
    let view = dialog_view(&app);
    let toggle = view.toggles[0].1;

    // Header text, task text, and outside clicks do nothing.
    // With no Batch row, Task sits directly beneath the header.
    left_click(&mut app, &tx, &logs, rendered.x + 3, toggle.y);
    left_click(&mut app, &tx, &logs, rendered.x + 6, toggle.y + 1);
    left_click(&mut app, &tx, &logs, 0, 0);
    assert!(
        app.progress_dialog.is_some(),
        "outside click is a no-op here"
    );
    assert!(
        dialog_view(&app).expanded.contains("call/0"),
        "non-button clicks must not toggle"
    );

    // No keyboard toggle is introduced; other keys keep their roles.
    app.handle_key(
        KeyEvent::new(KeyCode::Char('m'), KeyModifiers::NONE),
        &tx,
        &logs,
    )
    .unwrap();
    assert!(dialog_view(&app).expanded.contains("call/0"));
    assert_eq!(dialog_view(&app).offset, 0);

    // Button again collapses back to the preview.
    let view = dialog_view(&app);
    let toggle = view.toggles[0].1;
    left_click(&mut app, &tx, &logs, toggle.x, toggle.y);
    assert!(dialog_view(&app).expanded.is_empty());
    let text = dialog_text(&mut app, 80, 24);
    assert!(text.contains("[ Show more ]"), "{text}");
    assert!(!text.contains("hidden-tail-marker"), "{text}");

    // Escape closes and discards choices; reopening via the summary hit
    // and via the palette entry both start collapsed.
    app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), &tx, &logs)
        .unwrap();
    assert!(app.progress_dialog.is_none());
    open_centered_dialog(&mut app, &tx, &logs, tab_id, 80, 24);
    assert!(dialog_view(&app).expanded.is_empty());
    let _ = dialog_text(&mut app, 80, 24);
    let view = dialog_view(&app);
    left_click(
        &mut app,
        &tx,
        &logs,
        view.toggles[0].1.x,
        view.toggles[0].1.y,
    );
    assert!(dialog_view(&app).expanded.contains("call/0"));
    app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), &tx, &logs)
        .unwrap();
    assert!(app.progress_dialog.is_none());
    app.execute_palette_entry(
        PaletteEntry::new("Agent Progress", PaletteEntryKind::AgentProgress),
        &tx,
    );
    assert!(app.progress_dialog.is_some(), "palette opens the dialog");
    assert!(
        dialog_view(&app).expanded.is_empty(),
        "palette reopen starts collapsed"
    );
    let text = dialog_text(&mut app, 80, 24);
    assert!(text.contains("[ Show more ]"), "{text}");
    assert!(!text.contains("hidden-tail-marker"), "{text}");
}

#[test]
fn centered_progress_dialog_scroll_preserved_clamped_and_resize_keeps_expansion() {
    let long_task = "word ".repeat(32).trim().to_owned() + " hidden-tail-marker";
    let (_temp, mut app, tx, logs, tab_id) = app_with_progress(30, &long_task);
    open_centered_dialog(&mut app, &tx, &logs, tab_id, 80, 24);

    // Scroll so the agent header sits in the visible viewport while the
    // checklist passage at the top stays put across the toggle.
    if let Some((_, view)) = app.progress_dialog.as_mut() {
        view.offset = 14;
    }
    let buffer = render_to_buffer(&mut app, 80, 24);
    let text = buffer_to_text(&buffer);
    assert!(text.contains("Item 14"), "{text}");
    assert!(!text.contains("Item 00"), "{text}");
    let header_row = (0..buffer.area.height)
        .map(|y| buffer_row_text(&buffer, y, 0, buffer.area.width))
        .find(|row| row.contains("#1 Alpha"))
        .expect("agent header row");
    assert!(header_row.contains("Model: model-x"), "{header_row}");
    assert!(!text.contains("    Model: model-x"), "{text}");
    let view = dialog_view(&app);
    assert_eq!(view.offset, 14, "{text}");
    assert_eq!(view.toggles.len(), 1, "{text}");
    let toggle = view.toggles[0].1;
    let rendered = view.rendered.expect("rendered dialog");
    assert!(
        buffer_row_text(&buffer, rendered.y, rendered.x, rendered.width).contains("Checklist 0/30"),
        "{text}"
    );

    left_click(&mut app, &tx, &logs, toggle.x, toggle.y);
    assert!(dialog_view(&app).expanded.contains("call/0"));
    assert_eq!(
        dialog_view(&app).offset,
        14,
        "toggling preserves scroll position"
    );
    let text = dialog_text(&mut app, 80, 24);
    assert_eq!(dialog_view(&app).offset, 14, "{text}");
    assert!(text.contains("Checklist 0/30"), "{text}");
    assert!(text.contains("Item 14"), "{text}");
    assert!(text.contains("[ Show less ]"), "{text}");

    // Resizing recomputes rows and rectangles but keeps the expansion.
    let text = dialog_text(&mut app, 100, 30);
    assert!(dialog_view(&app).expanded.contains("call/0"), "{text}");
    assert!(text.contains("[ Show less ]"), "{text}");
    let view = dialog_view(&app);
    assert_eq!(view.toggles.len(), 1, "{text}");
    let toggle = view.toggles[0].1;
    let rendered = view.rendered.expect("rendered dialog resized");
    assert_eq!(
        toggle.x + toggle.width,
        rendered.x + rendered.width - 2,
        "button stays at the right edge after resize: {text}"
    );

    // Collapsing at the scrolled end clamps the offset to the new maximum
    // instead of jumping to the top.
    if let Some((_, view)) = app.progress_dialog.as_mut() {
        view.offset = usize::MAX;
    }
    let _ = dialog_text(&mut app, 80, 24);
    let scrolled_offset = dialog_view(&app).offset;
    assert!(
        scrolled_offset > 15,
        "end scroll reached: {scrolled_offset}"
    );
    let view = dialog_view(&app);
    assert_eq!(view.toggles.len(), 1, "header visible at the end");
    let toggle = view.toggles[0].1;
    left_click(&mut app, &tx, &logs, toggle.x, toggle.y);
    assert!(dialog_view(&app).expanded.is_empty());
    let text = dialog_text(&mut app, 80, 24);
    let clamped = dialog_view(&app).offset;
    assert!(clamped > 0, "collapse clamps instead of resetting: {text}");
    assert!(
        clamped < scrolled_offset,
        "offset clamped to new maximum: {text}"
    );

    // Off-screen controls have no stale clickable rectangle: scrolling
    // back to the top and clicking the old button spot does nothing.
    let stale = toggle;
    if let Some((_, view)) = app.progress_dialog.as_mut() {
        view.offset = 0;
    }
    let _ = dialog_text(&mut app, 80, 24);
    assert!(
        dialog_view(&app).toggles.is_empty(),
        "off-screen toggle dropped"
    );
    left_click(&mut app, &tx, &logs, stale.x, stale.y);
    assert!(app.progress_dialog.is_some());
    assert!(
        dialog_view(&app).expanded.is_empty(),
        "stale spot must not toggle"
    );

    // Wheel scrolling still works on the centered dialog.
    app.handle_mouse_event_with_channels(mouse(MouseEventKind::ScrollDown, 0, 0), &tx, &logs)
        .unwrap();
    assert_eq!(dialog_view(&app).offset, 1);
}

#[test]
fn centered_progress_dialog_reset_invalidates_stale_geometry_until_redraw() {
    use crate::agent_progress::Update;

    let long_task = "word ".repeat(30).trim().to_owned() + " hidden-tail-marker";
    let (_temp, mut app, tx, logs, tab_id) = app_with_progress(2, &long_task);
    open_centered_dialog(&mut app, &tx, &logs, tab_id, 80, 24);
    let text = dialog_text(&mut app, 80, 24);
    assert!(text.contains("[ Show more ]"), "{text}");
    let view = dialog_view(&app);
    let toggle = view.toggles[0].1;
    left_click(&mut app, &tx, &logs, toggle.x, toggle.y);
    assert!(dialog_view(&app).expanded.contains("call/0"));

    let task_key = *app.active_tasks.keys().next().expect("active task");
    {
        let active = app.active_tasks.get_mut(&task_key).expect("active task");
        active.progress.apply(Update::Reset);
        let tool = json!({
            "title": "launch_subagent",
            "rawInput": {
                "name": "Alpha",
                "role": "explore",
                "prompt": long_task,
                "model": "model-x"
            },
        });
        active
            .progress
            .apply(crate::agent_progress::acp_tool("call", &tool, false).unwrap());
    }

    // Reset plus the same agent ID is a new lifecycle. Two clicks on the
    // stale rectangle before a redraw must both be ignored.
    left_click(&mut app, &tx, &logs, toggle.x, toggle.y);
    assert!(app.progress_dialog.is_some());
    assert!(dialog_view(&app).expanded.is_empty());
    assert!(dialog_view(&app).toggles.is_empty());
    left_click(&mut app, &tx, &logs, toggle.x, toggle.y);
    assert!(app.progress_dialog.is_some());
    assert!(dialog_view(&app).expanded.is_empty());

    let text = dialog_text(&mut app, 80, 24);
    assert!(text.contains("[ Show more ]"), "{text}");
    assert!(!text.contains("hidden-tail-marker"), "{text}");
}

#[test]
fn centered_progress_resize_recalculates_preview_and_keeps_expansion() {
    let long_task = "word ".repeat(18).trim().to_owned() + " hidden-tail";
    let (_temp, mut app, tx, logs, tab_id) = app_with_progress(2, &long_task);
    open_centered_dialog(&mut app, &tx, &logs, tab_id, 80, 24);

    let text = dialog_text(&mut app, 80, 24);
    assert!(text.contains("[ Show more ]"), "{text}");
    assert!(text.contains('…'), "{text}");
    assert!(!text.contains("hidden-tail"), "{text}");
    let view = dialog_view(&app);
    let toggle = view.toggles[0].1;
    left_click(&mut app, &tx, &logs, toggle.x, toggle.y);
    assert!(dialog_view(&app).expanded.contains("call/0"));

    // The expanded task now fits on one line, but remains expanded with
    // Show less until the user explicitly collapses it.
    let text = dialog_text(&mut app, 220, 30);
    assert!(text.contains("[ Show less ]"), "{text}");
    assert!(text.contains("hidden-tail"), "{text}");
    let view = dialog_view(&app);
    assert_eq!(view.toggles.len(), 1, "{text}");
    let toggle = view.toggles[0].1;
    left_click(&mut app, &tx, &logs, toggle.x, toggle.y);
    assert!(dialog_view(&app).expanded.is_empty());
    let text = dialog_text(&mut app, 220, 30);
    assert!(text.contains("hidden-tail"), "{text}");
    assert!(!text.contains("[ Show more ]"), "{text}");
    assert!(dialog_view(&app).toggles.is_empty());

    // Narrowing again recomputes the collapsed preview and button.
    let text = dialog_text(&mut app, 80, 24);
    assert!(text.contains("[ Show more ]"), "{text}");
    assert!(text.contains('…'), "{text}");
    assert!(!text.contains("hidden-tail"), "{text}");
    assert_eq!(dialog_view(&app).toggles.len(), 1);
}

#[test]
fn centered_progress_dialog_title_name_highlight_and_no_launch_rows() {
    let (_temp, mut app, tx, logs, tab_id) = app_with_progress(1, "inspect it");
    open_centered_dialog(&mut app, &tx, &logs, tab_id, 80, 24);
    let buffer = render_to_buffer(&mut app, 80, 24);
    let text = buffer_to_text(&buffer);
    assert!(
        !text.contains("launching") && !text.contains("launched") && !text.contains("Launch:"),
        "{text}"
    );
    assert!(text.contains("Alpha"), "{text}");
    assert_centered_dialog_title(&app, &buffer, "Checklist 0/1 · Subagents 1");
    let header_row = text
        .lines()
        .find(|line| line.contains("  #1 Alpha"))
        .expect("indented subagent header row");
    assert!(header_row.contains("Model: model-x"), "{header_row}");
    assert!(!text.contains("    Model: model-x"), "{text}");
    let task_row = text
        .lines()
        .find(|line| line.contains("Task:"))
        .expect("task row");
    assert!(task_row.contains("    Task:"), "{task_row}");
    let rendered = dialog_view(&app).rendered.expect("rendered dialog");
    let body_rows: Vec<String> = (rendered.y + 1..rendered.bottom() - 1)
        .map(|y| buffer_row_text(&buffer, y, rendered.x, rendered.width))
        .collect();
    assert!(
        body_rows.iter().any(|row| row.starts_with("│ Subagents")),
        "{text}"
    );
    assert!(
        body_rows.iter().any(|row| row.starts_with("│   #1 Alpha")),
        "{text}"
    );
    assert!(
        body_rows.iter().any(|row| row.starts_with("│     Task:")),
        "{text}"
    );
    // No body row carries the old in-body Checklist heading, and the body
    // keeps one blank padding column inside each side border.
    for y in rendered.y + 1..rendered.bottom() - 1 {
        let row = buffer_row_text(&buffer, y, rendered.x, rendered.width);
        assert!(!row.contains("Checklist"), "body row {y}: {row}");
        assert_eq!(
            buffer[(rendered.x + 1, y)].symbol(),
            " ",
            "left padding row {y}"
        );
        assert_eq!(
            buffer[(rendered.x + rendered.width - 2, y)].symbol(),
            " ",
            "right padding row {y}"
        );
    }
    // Subagent name cells are bold warning color.
    let mut found_name = None;
    for y in rendered.y..rendered.y.saturating_add(rendered.height) {
        let row: Vec<String> = (rendered.x..rendered.x.saturating_add(rendered.width))
            .map(|x| buffer[(x, y)].symbol().to_owned())
            .collect();
        if let Some(start) = row.windows(5).position(|window| window.join("") == "Alpha") {
            found_name = Some((rendered.x.saturating_add(start as u16), y));
            break;
        }
    }
    let (name_x, name_y) = found_name.expect("subagent name in dialog");
    for offset in 0..5u16 {
        let cell = &buffer[(name_x + offset, name_y)];
        assert_eq!(cell.fg, app.palette.markdown_warning, "name cell");
        assert!(
            cell.modifier.contains(ratatui::style::Modifier::BOLD),
            "name cell bold"
        );
    }
}

#[test]
fn centered_progress_dialog_narrow_title_fallback_and_disk_free_repaint() {
    let (_temp, mut app, tx, logs, tab_id) = app_with_progress(1, "inspect it");
    open_centered_dialog(&mut app, &tx, &logs, tab_id, 80, 24);
    let _guard = crate::tui::guarded_fs::forbid_io();

    for (width, expected) in [
        (27u16, "Checklist 0/1 · Agents 1"),
        (20, "0/1 · Agents 1"),
        (10, "0/1"),
        (4, "0…"),
    ] {
        for pass in 0..2 {
            let buffer = render_to_buffer(&mut app, width, 24);
            let rendered = dialog_view(&app).rendered.expect("rendered dialog");
            let row = buffer_row_text(&buffer, rendered.y, rendered.x, rendered.width);
            assert!(
                row.starts_with(&format!("┌{expected}")),
                "width {width} pass {pass}: {row}"
            );
            assert_centered_dialog_title(&app, &buffer, expected);
        }
    }
}

#[test]
fn centered_progress_dialog_titles_track_content_kind() {
    // Checklist only.
    let (_temp, mut app, tx, logs, tab_id) = app_with_progress(1, "inspect it");
    let task_key = *app.active_tasks.keys().next().expect("active task");
    app.active_tasks
        .get_mut(&task_key)
        .expect("active task")
        .progress
        .agents
        .clear();
    open_centered_dialog(&mut app, &tx, &logs, tab_id, 80, 24);
    let buffer = render_to_buffer(&mut app, 80, 24);
    assert_centered_dialog_title(&app, &buffer, "Checklist 0/1");
    let text = buffer_to_text(&buffer);
    assert!(text.contains("Item 00"), "{text}");
    assert!(!text.contains("Subagents"), "{text}");

    // Subagents only: flush rows, no in-body Subagents heading.
    let (_temp, mut app, tx, logs, tab_id) = app_with_progress(1, "inspect it");
    let task_key = *app.active_tasks.keys().next().expect("active task");
    app.active_tasks
        .get_mut(&task_key)
        .expect("active task")
        .progress
        .entries
        .clear();
    open_centered_dialog(&mut app, &tx, &logs, tab_id, 80, 24);
    let buffer = render_to_buffer(&mut app, 80, 24);
    assert_centered_dialog_title(&app, &buffer, "Subagents 1");
    let text = buffer_to_text(&buffer);
    assert!(!text.contains("Checklist"), "{text}");
    let rendered = dialog_view(&app).rendered.expect("rendered dialog");
    let body_rows: Vec<String> = (rendered.y + 1..rendered.bottom() - 1)
        .map(|y| buffer_row_text(&buffer, y, rendered.x, rendered.width))
        .collect();
    assert!(
        body_rows.iter().all(|row| !row.contains("Subagents")),
        "{text}"
    );
    assert!(
        body_rows.iter().any(|row| row.starts_with("│ #1 Alpha")),
        "{text}"
    );
    assert!(
        body_rows.iter().any(|row| row.starts_with("│   Task:")),
        "{text}"
    );

    // Notice only: falls back to Agent Progress.
    let (_temp, mut app, tx, logs, tab_id) = app_with_progress(1, "inspect it");
    let task_key = *app.active_tasks.keys().next().expect("active task");
    {
        let progress = &mut app
            .active_tasks
            .get_mut(&task_key)
            .expect("active task")
            .progress;
        progress.entries.clear();
        progress.agents.clear();
        progress.notice = Some("Provider notice".to_owned());
    }
    open_centered_dialog(&mut app, &tx, &logs, tab_id, 80, 24);
    let buffer = render_to_buffer(&mut app, 80, 24);
    assert_centered_dialog_title(&app, &buffer, "Agent Progress");
    let text = buffer_to_text(&buffer);
    assert!(text.contains("Provider notice"), "{text}");
    let rendered = dialog_view(&app).rendered.expect("rendered dialog");
    let body_rows: Vec<String> = (rendered.y + 1..rendered.bottom() - 1)
        .map(|y| buffer_row_text(&buffer, y, rendered.x, rendered.width))
        .collect();
    assert!(
        body_rows
            .iter()
            .all(|row| !row.contains("Subagents") && !row.contains("Checklist")),
        "{text}"
    );
}
