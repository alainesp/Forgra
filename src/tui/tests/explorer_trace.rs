use super::*;
use crate::harness_adapters::HarnessStreamEvent;
use crate::tui::explorer::{
    ExplorerPanelGeometry, ExplorerPositionChange, ExplorerRowPosition, ExplorerTrace,
    explorer_trace_enabled_for_value, explorer_trace_path,
};
use crate::tui::shared::{override_tui_running_status_frame, tui_running_status_icon};
use crate::tui::terminal::draw_console_frame;
use ratatui::backend::{Backend, ClearType, CrosstermBackend, WindowSize};
use ratatui::buffer::{Buffer, Cell};
use ratatui::layout::{Position, Rect, Size};
use ratatui::{Terminal, TerminalOptions, Viewport};
use unicode_segmentation::UnicodeSegmentation;

const FIXTURE_FILES: &[&str] = &[
    "README.md",
    "alpha.rs",
    "beta.png",
    "src/main.rs",
    "src/nested/deep.rs",
];

fn explorer_fixture() -> (TempDir, Utf8PathBuf, TuiApp, TaskKey) {
    let (temp, root) = temp_root();
    fs::create_dir_all(root.join("src/nested")).unwrap();
    for name in FIXTURE_FILES {
        fs::write(root.join(name), "fixture\n").unwrap();
    }
    let mut app = test_app(root.clone());
    app.icon_mode = IconMode::Unicode;
    app.git_status = parse_git_status_porcelain_z(b"## main\0 M src/main.rs\0");
    app.explorer.expanded.insert(root.clone());
    app.explorer.expanded.insert(root.join("src"));
    app.explorer.expanded.insert(root.join("src/nested"));
    app.explorer.refresh().unwrap();
    app.explorer.selected = app
        .explorer
        .rows
        .iter()
        .position(|row| row.name == "deep.rs")
        .unwrap();
    app.set_side_panel_visible(true);
    app.active_side_panel = SidePanel::Explorer;
    app.focus_pane = FocusPane::Side;
    let (task_key, _) = seed_active_task_tab(&mut app, "test");
    app.handle_task_event(
        task_key,
        TaskEvent::Harness(HarnessStreamEvent::SemanticTranscript {
            step_id: "implement".to_owned(),
            event: TranscriptEvent::tool_output(
                Some("item/commandExecution/outputDelta".to_owned()),
                Some("command".to_owned()),
                "first\nsecond",
            )
            .with_item_id(Some("cmd-running".to_owned()))
            .with_command(Some("cargo test".to_owned())),
        }),
    );
    (temp, root, app, task_key)
}

fn command_completed_event() -> TaskEvent {
    TaskEvent::Harness(HarnessStreamEvent::SemanticTranscript {
        step_id: "implement".to_owned(),
        event: TranscriptEvent::tool_output(
            Some("item/completed".to_owned()),
            Some("command".to_owned()),
            "",
        )
        .with_item_id(Some("cmd-running".to_owned()))
        .with_command(Some("cargo test".to_owned()))
        .with_status(Some("exit 0".to_owned())),
    })
}

fn icon_span_width(mode: IconMode) -> u16 {
    match mode {
        IconMode::Ascii => 4,
        IconMode::Unicode => 3,
        IconMode::Nerd => 2,
    }
}

#[derive(Default, Clone)]
struct SharedBytes {
    bytes: Arc<Mutex<Vec<u8>>>,
}

impl SharedBytes {
    fn take(&self) -> Vec<u8> {
        std::mem::take(&mut *self.bytes.lock().unwrap())
    }
}

struct SharedBytesWriter {
    bytes: SharedBytes,
}

impl Write for SharedBytesWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.bytes.bytes.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

struct WideScreenBackend {
    screen: TestBackend,
    writer: CrosstermBackend<SharedBytesWriter>,
    bytes: SharedBytes,
}

impl WideScreenBackend {
    fn new(width: u16, height: u16) -> Self {
        let bytes = SharedBytes::default();
        Self {
            screen: TestBackend::new(width, height),
            writer: CrosstermBackend::new(SharedBytesWriter {
                bytes: bytes.clone(),
            }),
            bytes,
        }
    }

    fn take_bytes(&self) -> Vec<u8> {
        self.bytes.take()
    }
}

impl Backend for WideScreenBackend {
    type Error = io::Error;

    fn draw<'a, I>(&mut self, content: I) -> io::Result<()>
    where
        I: Iterator<Item = (u16, u16, &'a Cell)>,
    {
        let cells = content.collect::<Vec<_>>();
        self.screen
            .draw(cells.iter().copied())
            .map_err(io::Error::other)?;
        self.writer.draw(cells.into_iter())
    }

    fn hide_cursor(&mut self) -> io::Result<()> {
        self.screen.hide_cursor().map_err(io::Error::other)?;
        self.writer.hide_cursor()
    }

    fn show_cursor(&mut self) -> io::Result<()> {
        self.screen.show_cursor().map_err(io::Error::other)?;
        self.writer.show_cursor()
    }

    fn get_cursor_position(&mut self) -> io::Result<Position> {
        self.writer.get_cursor_position()
    }

    fn set_cursor_position<P: Into<Position>>(&mut self, position: P) -> io::Result<()> {
        let position = position.into();
        self.screen
            .set_cursor_position(position)
            .map_err(io::Error::other)?;
        self.writer.set_cursor_position(position)
    }

    fn clear(&mut self) -> io::Result<()> {
        self.screen.clear().map_err(io::Error::other)?;
        self.writer.clear()
    }

    fn clear_region(&mut self, clear_type: ClearType) -> io::Result<()> {
        self.screen
            .clear_region(clear_type)
            .map_err(io::Error::other)?;
        self.writer.clear_region(clear_type)
    }

    fn size(&self) -> io::Result<Size> {
        self.screen.size().map_err(io::Error::other)
    }

    fn window_size(&mut self) -> io::Result<WindowSize> {
        self.screen.window_size().map_err(io::Error::other)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.screen.flush().map_err(io::Error::other)?;
        Backend::flush(&mut self.writer)
    }
}

fn push_command_output(app: &mut TuiApp, task_key: TaskKey, text: &str) {
    app.handle_task_event(
        task_key,
        TaskEvent::Harness(HarnessStreamEvent::SemanticTranscript {
            step_id: "implement".to_owned(),
            event: TranscriptEvent::tool_output(
                Some("item/commandExecution/outputDelta".to_owned()),
                Some("command".to_owned()),
                text,
            )
            .with_item_id(Some("cmd-running".to_owned()))
            .with_command(Some("cargo test".to_owned())),
        }),
    );
}

fn expected_row_columns(app: &TuiApp, row: &ExplorerRow) -> (u16, u16, u16) {
    let area = app.layout.side_panel.expect("Explorer panel layout");
    let inner = inner_panel_rect(area);
    let marker = inner.x + row.depth as u16 * 2;
    let icon = marker + 2;
    let filename = icon + icon_span_width(app.icon_mode);
    (marker, icon, filename)
}

fn assert_explorer_columns_stable(
    app: &TuiApp,
    buffer: &Buffer,
    screen: Option<&vt100::Screen>,
    expected: &mut Option<Vec<(usize, u16, u16, u16)>>,
    frame_label: &str,
) {
    let area = app.layout.side_panel.expect("Explorer panel layout");
    let inner = inner_panel_rect(area);
    let visible_rows = usize::from(inner.height).min(app.explorer.rows.len());
    assert!(visible_rows >= 4, "{frame_label}: visible rows");
    let mut positions = Vec::with_capacity(visible_rows);
    for (index, row) in app.explorer.rows.iter().take(visible_rows).enumerate() {
        let y = inner.y.saturating_add(index as u16);
        let (marker, icon, filename) = expected_row_columns(app, row);
        let marker_text = explorer_marker(row, app.icon_mode);
        let marker_symbol = marker_text.graphemes(true).next().expect("marker grapheme");
        assert_eq!(
            buffer[(marker, y)].symbol(),
            marker_symbol,
            "{frame_label}: row {index} marker at x={marker}"
        );
        let icon_symbol = buffer[(icon, y)].symbol();
        assert!(
            !icon_symbol.trim().is_empty(),
            "{frame_label}: row {index} icon"
        );
        let filename_symbol = buffer[(filename, y)].symbol();
        assert!(
            !filename_symbol.trim().is_empty() && row.name.starts_with(filename_symbol),
            "{frame_label}: row {index} filename at x={filename}: {filename_symbol:?}"
        );
        if let Some(screen) = screen {
            let screen_marker = screen
                .cell(y, marker)
                .unwrap_or_else(|| panic!("{frame_label}: screen marker cell"))
                .contents();
            if row.is_dir {
                assert_eq!(
                    screen_marker, marker_symbol,
                    "{frame_label}: screen marker row {index}"
                );
            }
            assert_eq!(
                screen
                    .cell(y, icon)
                    .unwrap_or_else(|| panic!("{frame_label}: screen icon cell"))
                    .contents(),
                icon_symbol,
                "{frame_label}: screen icon row {index} at x={icon}"
            );
            assert_eq!(
                screen
                    .cell(y, filename)
                    .unwrap_or_else(|| panic!("{frame_label}: screen filename cell"))
                    .contents(),
                filename_symbol,
                "{frame_label}: screen filename row {index} at x={filename}"
            );
        }
        let selected = index == app.explorer.selected;
        assert_eq!(row.name == "deep.rs", selected, "{frame_label}: selection");
        if selected {
            for x in [marker, icon, filename] {
                assert_eq!(
                    buffer[(x, y)].bg,
                    app.palette.selection_bg,
                    "{frame_label}: selected row background at x={x}"
                );
            }
        }
        positions.push((index, marker, icon, filename));
    }
    if let Some(previous) = expected {
        for position in &positions {
            if let Some(old) = previous.iter().find(|old| old.0 == position.0) {
                assert_eq!(
                    old, position,
                    "{frame_label}: row columns moved for row {}",
                    position.0
                );
            }
        }
    }
    *expected = Some(positions);
    assert_eq!(
        app.layout.side_panel,
        Some(area),
        "{frame_label}: panel geometry"
    );
}

#[test]
fn explorer_columns_and_incremental_terminal_updates_stay_stable_across_animation_frames() {
    let (_temp, _root, mut app, task_key) = explorer_fixture();
    let area = Rect::new(0, 0, 140, 32);
    let mut terminal = Terminal::with_options(
        WideScreenBackend::new(area.width, area.height),
        TerminalOptions {
            viewport: Viewport::Fixed(area),
        },
    )
    .unwrap();
    let mut parser = vt100::Parser::new(area.height, area.width, 0);
    let mut expected_columns = None;
    let mut expected_panel = None;

    let render_frame = |app: &mut TuiApp,
                        terminal: &mut Terminal<WideScreenBackend>,
                        parser: &mut vt100::Parser,
                        expected_columns: &mut Option<Vec<(usize, u16, u16, u16)>>,
                        expected_panel: &mut Option<Option<Rect>>,
                        frame: usize,
                        expect_running: bool,
                        label: &str| {
        let _frame = override_tui_running_status_frame(frame);
        let guard = crate::tui::guarded_fs::forbid_io();
        draw_console_frame(terminal, app, false, || Ok(area)).unwrap();
        drop(guard);
        let bytes = terminal.backend().take_bytes();
        parser.process(&bytes);
        let screen = parser.screen();
        let buffer = terminal.backend().screen.buffer().clone();
        if let Some(previous) = expected_panel {
            assert_eq!(
                previous, &app.layout.side_panel,
                "{label}: panel geometry moved"
            );
        } else {
            *expected_panel = Some(app.layout.side_panel);
        }
        assert_explorer_columns_stable(app, &buffer, Some(screen), expected_columns, label);
        let text = buffer_to_text(&buffer);
        if expect_running {
            assert!(
                text.contains(tui_running_status_icon(app.icon_mode, frame)),
                "{label}: animation frame {frame} missing from {text:?}"
            );
        }
    };

    for cycle in 0..2 {
        for frame in 0..4 {
            if cycle == 1 && frame == 1 {
                push_command_output(&mut app, task_key, "streamed\noutput\n");
            }
            if cycle == 1 && frame == 2 {
                app.explorer
                    .replace_repository_index(app.explorer.repository_index.clone());
            }
            render_frame(
                &mut app,
                &mut terminal,
                &mut parser,
                &mut expected_columns,
                &mut expected_panel,
                frame,
                true,
                &format!("running cycle {cycle} frame {frame}"),
            );
        }
    }

    app.handle_task_event(task_key, command_completed_event());
    render_frame(
        &mut app,
        &mut terminal,
        &mut parser,
        &mut expected_columns,
        &mut expected_panel,
        0,
        false,
        "completed",
    );
    assert!(buffer_to_text(terminal.backend().screen.buffer()).contains("1 command"));
    assert!(
        active_task_semantic_cache_snapshot(&app, task_key)
            .0
            .animation_frame
            .is_none(),
        "completed command should stop animating"
    );
}

#[test]
fn explorer_columns_stay_stable_in_all_icon_modes_narrow_panels_and_resizes() {
    for mode in [IconMode::Unicode, IconMode::Nerd, IconMode::Ascii] {
        for (width, panel_width) in [(140, 32), (116, 20)] {
            let (_temp, _root, mut app, _task_key) = explorer_fixture();
            app.icon_mode = mode;
            app.side_panel_width = panel_width;
            let area = Rect::new(0, 0, width, 24);
            let mut terminal = Terminal::with_options(
                WideScreenBackend::new(width, 24),
                TerminalOptions {
                    viewport: Viewport::Fixed(area),
                },
            )
            .unwrap();
            let mut parser = vt100::Parser::new(24, width, 0);
            let mut expected_columns = None;
            let mut expected_panel = None;
            for frame in 0..4 {
                let _override = override_tui_running_status_frame(frame);
                let guard = crate::tui::guarded_fs::forbid_io();
                draw_console_frame(&mut terminal, &mut app, false, || Ok(area)).unwrap();
                drop(guard);
                parser.process(&terminal.backend().take_bytes());
                let buffer = terminal.backend().screen.buffer().clone();
                if let Some(previous) = expected_panel {
                    assert_eq!(
                        previous, app.layout.side_panel,
                        "{mode:?} narrow={width}: panel geometry"
                    );
                } else {
                    expected_panel = Some(app.layout.side_panel);
                }
                assert_explorer_columns_stable(
                    &app,
                    &buffer,
                    Some(parser.screen()),
                    &mut expected_columns,
                    &format!("{mode:?} width {width} frame {frame}"),
                );
            }
        }
    }
}

#[test]
fn explorer_columns_stay_stable_when_terminal_resizes() {
    let (_temp, _root, mut app, _task_key) = explorer_fixture();
    app.enable_explorer_trace();
    let mut area = Rect::new(0, 0, 140, 32);
    let mut terminal = Terminal::with_options(
        WideScreenBackend::new(area.width, area.height),
        TerminalOptions {
            viewport: Viewport::Fixed(area),
        },
    )
    .unwrap();
    let mut parser = vt100::Parser::new(area.height, area.width, 0);
    let mut expected_columns = None;
    for (step, (width, height, frame)) in [
        (140, 32, 0),
        (140, 32, 1),
        (108, 22, 2),
        (108, 22, 3),
        (150, 36, 0),
        (150, 36, 1),
    ]
    .into_iter()
    .enumerate()
    {
        if area.width != width || area.height != height {
            area = Rect::new(0, 0, width, height);
            terminal.backend_mut().screen.resize(width, height);
            parser = vt100::Parser::new(height, width, 0);
        }
        let _override = override_tui_running_status_frame(frame);
        let guard = crate::tui::guarded_fs::forbid_io();
        draw_console_frame(&mut terminal, &mut app, false, || Ok(area)).unwrap();
        drop(guard);
        parser.process(&terminal.backend().take_bytes());
        let buffer = terminal.backend().screen.buffer().clone();
        assert_explorer_columns_stable(
            &app,
            &buffer,
            Some(parser.screen()),
            &mut expected_columns,
            &format!("resize step {step} {width}x{height}"),
        );
    }
    let report = app.explorer_trace_report().expect("trace report");
    assert!(report.position_change_count >= 4);
    assert!(report.position_changes.iter().all(|change| {
        change.target == "panel" && matches!(change.field, "height" | "inner_height")
    }));
}

#[test]
fn explorer_rendering_cold_and_warm_repaints_are_io_free() {
    let (_temp, _root, mut app, _task_key) = explorer_fixture();
    app.enable_explorer_trace();
    let area = Rect::new(0, 0, 128, 28);
    let mut terminal = Terminal::with_options(
        WideScreenBackend::new(area.width, area.height),
        TerminalOptions {
            viewport: Viewport::Fixed(area),
        },
    )
    .unwrap();
    let mut expected = None;
    for frame in 0..4 {
        let _override = override_tui_running_status_frame(frame);
        let guard = crate::tui::guarded_fs::forbid_io();
        draw_console_frame(&mut terminal, &mut app, false, || Ok(area)).unwrap();
        if frame == 2 {
            draw_console_frame(&mut terminal, &mut app, true, || Ok(area)).unwrap();
        }
        let buffer = terminal.backend().screen.buffer().clone();
        drop(guard);
        let _ = terminal.backend().take_bytes();
        let text = buffer_to_text(&buffer);
        assert!(text.contains("deep.rs"), "{text}");
        let mut columns = expected.take();
        assert_explorer_columns_stable(
            &app,
            &buffer,
            None,
            &mut columns,
            &format!("cold/warm frame {frame}"),
        );
        expected = columns;
    }
    let report = app.explorer_trace_report().expect("trace report");
    assert_eq!(report.redraw_count, 5);
    assert_eq!(report.position_change_count, 0);
}

#[test]
fn explorer_trace_reports_scrolled_rows_with_actual_indices_columns_and_selection() {
    let (_temp, _root, mut app, _task_key) = explorer_fixture();
    app.explorer.selected = app.explorer.rows.len() - 1;
    app.enable_explorer_trace();
    let area = Rect::new(0, 0, 120, 9);
    let mut terminal = Terminal::with_options(
        WideScreenBackend::new(area.width, area.height),
        TerminalOptions {
            viewport: Viewport::Fixed(area),
        },
    )
    .unwrap();

    let mut render = |app: &mut TuiApp, frame: usize| {
        let _override = override_tui_running_status_frame(frame);
        let guard = crate::tui::guarded_fs::forbid_io();
        draw_console_frame(&mut terminal, app, false, || Ok(area)).unwrap();
        drop(guard);
        let _ = terminal.backend().take_bytes();
    };

    render(&mut app, 0);
    render(&mut app, 1);
    let inner = inner_panel_rect(app.layout.side_panel.expect("explorer panel"));
    let visible_rows = usize::from(inner.height);
    assert!(app.explorer.rows.len() > visible_rows);
    let selected = app.explorer.rows.len() - 1;
    let first_visible = selected + 1 - visible_rows;
    assert!(first_visible > 0);

    let report = app.explorer_trace_report().expect("trace report");
    assert_eq!(report.frames.len(), 2);
    assert_eq!(
        report.position_change_count, 0,
        "{:?}",
        report.position_changes
    );
    for frame in &report.frames {
        assert_eq!(frame.rows.len(), visible_rows);
        let mut saw_directory = false;
        let mut saw_file = false;
        for (line, observed) in frame.rows.iter().enumerate() {
            let index = first_visible + line;
            let row = &app.explorer.rows[index];
            let (marker, icon, filename) = expected_row_columns(&app, row);
            assert_eq!(observed.row, index, "line {line} row index");
            assert_eq!(observed.y, inner.y + line as u16, "line {line} screen row");
            assert_eq!(observed.depth, row.depth, "row {index} depth");
            assert_eq!(
                observed.selected,
                index == selected,
                "row {index} selection"
            );
            assert_eq!(observed.marker_column, marker, "row {index} marker column");
            assert_eq!(observed.icon_column, icon, "row {index} icon column");
            assert_eq!(
                observed.filename_column, filename,
                "row {index} filename column"
            );
            saw_directory |= row.is_dir;
            saw_file |= !row.is_dir;
        }
        assert!(saw_directory && saw_file, "scrolled rows cover both kinds");
    }

    app.explorer.selected = 0;
    render(&mut app, 2);
    let report = app.explorer_trace_report().expect("trace report");
    let first_frame_rows = &report.frames[0].rows;
    let last_frame_rows = &report.frames[2].rows;
    assert!(last_frame_rows.iter().all(|row| row.row < visible_rows));
    assert!(
        last_frame_rows
            .iter()
            .any(|row| row.selected && row.row == 0)
    );
    assert!(report.position_changes.iter().all(|change| {
        change.target == "row"
            && change.field == "y"
            && change.row.is_some_and(|row| (1..6).contains(&row))
    }));
    let changed_rows = report
        .position_changes
        .iter()
        .filter_map(|change| change.row)
        .collect::<Vec<_>>();
    assert_eq!(changed_rows, [1, 2, 3, 4, 5]);
    assert_eq!(
        first_frame_rows
            .iter()
            .map(|row| row.row)
            .collect::<Vec<_>>(),
        (first_visible..app.explorer.rows.len()).collect::<Vec<_>>()
    );
}

#[test]
fn explorer_trace_records_explorer_cells_before_overlays() {
    let (_temp, _root, mut app, _task_key) = explorer_fixture();
    app.enable_explorer_trace();
    let area = Rect::new(0, 0, 100, 24);
    let mut terminal = Terminal::with_options(
        WideScreenBackend::new(area.width, area.height),
        TerminalOptions {
            viewport: Viewport::Fixed(area),
        },
    )
    .unwrap();
    let mut render = |app: &mut TuiApp, frame: usize| {
        let _override = override_tui_running_status_frame(frame);
        let guard = crate::tui::guarded_fs::forbid_io();
        draw_console_frame(&mut terminal, app, false, || Ok(area)).unwrap();
        drop(guard);
        let _ = terminal.backend().take_bytes();
    };

    render(&mut app, 0);
    let side_panel = app.layout.side_panel.expect("explorer panel");
    let message = "Apply final patch? This dialog covers the Explorer panel while it is open.";
    let popup = confirmation_popup_rect(area, message);
    assert!(popup.x < side_panel.right() && popup.right() > side_panel.x);
    assert!(popup.y < side_panel.bottom() && popup.bottom() > side_panel.y);
    app.confirmation = Some((message.to_owned(), ConfirmAction::QuitAfterAbortAllTasks));
    render(&mut app, 1);
    app.confirmation = None;
    render(&mut app, 2);

    let report = app.explorer_trace_report().expect("trace report");
    assert_eq!(report.redraw_count, 3);
    assert_eq!(
        report.position_change_count, 0,
        "{:?}",
        report.position_changes
    );
    let baseline = &report.frames[0];
    assert!(!baseline.rows.is_empty());
    for frame in &report.frames {
        assert_eq!(frame.panel_geometry, baseline.panel_geometry);
        assert_eq!(&frame.rows, &baseline.rows);
    }
    for observed in &baseline.rows {
        let row = &app.explorer.rows[observed.row];
        let (marker, icon, filename) = expected_row_columns(&app, row);
        assert_eq!(observed.marker_column, marker);
        assert_eq!(observed.icon_column, icon);
        assert_eq!(observed.filename_column, filename);
    }
}

impl ExplorerTrace {
    fn record_synthetic_frame(&mut self, frame: usize, x: u16, icon_column: u16) {
        self.record_frame(
            frame % 4,
            Some(ExplorerPanelGeometry {
                x,
                y: 0,
                width: 32,
                height: 24,
                inner_x: x + 1,
                inner_y: 1,
                inner_width: 30,
                inner_height: 22,
            }),
            vec![ExplorerRowPosition {
                row: 0,
                y: 1,
                depth: 0,
                selected: false,
                marker_column: x + 1,
                icon_column,
                filename_column: icon_column + 3,
            }],
        );
    }
}

#[test]
fn explorer_trace_ring_buffers_and_change_counts_are_bounded() {
    let mut trace = ExplorerTrace::new();
    for index in 0..300u16 {
        trace.record_synthetic_frame(index as usize, 3, 6 + (index % 2));
    }
    let report = trace.report();
    assert_eq!(report.redraw_count, 300);
    assert_eq!(report.retained_frame_count, 256);
    assert_eq!(report.frames.len(), 256);
    assert_eq!(report.frames.first().unwrap().redraw, 45);
    assert_eq!(report.frames.last().unwrap().redraw, 300);
    assert_eq!(report.limits.frames, 256);
    assert_eq!(report.limits.position_changes, 128);
    assert!(report.position_change_count > 128);
    assert_eq!(report.retained_position_change_count, 128);
    assert_eq!(report.position_changes.len(), 128);
    assert_eq!(report.position_changes.first().unwrap().redraw, 237);
    assert_eq!(report.position_changes.last().unwrap().redraw, 300);
    assert!(
        report
            .position_changes
            .iter()
            .all(|change: &ExplorerPositionChange| matches!(
                change.field,
                "icon_column" | "filename_column"
            ))
    );
}

#[test]
fn explorer_trace_default_is_inactive_and_report_is_content_free() {
    let (temp, root, mut app, task_key) = explorer_fixture();
    assert!(!app.explorer_trace_active());
    assert!(app.explorer_trace_report().is_none());
    app.save_explorer_trace().unwrap();
    assert!(!explorer_trace_path(&root).exists());

    let secret_file = "SECRET_FILE_NAME_123.rs";
    fs::write(root.join(secret_file), "fixture\n").unwrap();
    let secret_prompt = "SECRET_PROMPT_XYZ";
    let secret_transcript = "SECRET_TRANSCRIPT_QRS";
    app.composer.prompt = secret_prompt.to_owned();
    app.active_tasks.get_mut(&task_key).unwrap().prompt = Some(secret_prompt.to_owned());
    push_command_output(&mut app, task_key, secret_transcript);
    let repository =
        load_repository_index_projection(&app.base_dir, app.git_base_dir(), &app.git_status);
    app.explorer
        .replace_repository_index(repository.files.clone());
    assert!(app.explorer.rows.iter().any(|row| row.name == secret_file));
    app.enable_explorer_trace();
    assert!(app.explorer_trace_active());

    let area = Rect::new(0, 0, 140, 30);
    let mut terminal = Terminal::with_options(
        WideScreenBackend::new(area.width, area.height),
        TerminalOptions {
            viewport: Viewport::Fixed(area),
        },
    )
    .unwrap();
    for frame in 0..4 {
        let _override = override_tui_running_status_frame(frame);
        let _guard = crate::tui::guarded_fs::forbid_io();
        draw_console_frame(&mut terminal, &mut app, false, || Ok(area)).unwrap();
        let _ = terminal.backend().take_bytes();
    }
    app.save_explorer_trace().unwrap();
    let path = forgra_root(&root).join("explorer-trace.json");
    assert_eq!(path, explorer_trace_path(&root));
    assert!(path.exists());
    let report_text = fs::read_to_string(&path).unwrap();
    assert!(report_text.contains("\"redraw_count\": 4"), "{report_text}");
    assert!(report_text.contains("\"animation_frame\": 3"));
    assert!(!report_text.contains(secret_file));
    assert!(!report_text.contains(secret_prompt));
    assert!(!report_text.contains(secret_transcript));
    assert!(!report_text.contains(root.as_str()));
    assert!(!report_text.contains("README"));
    assert!(!report_text.contains("src/nested"));
    assert!(!report_text.contains('\u{1b}'));
    let parsed: serde_json::Value = serde_json::from_str(&report_text).unwrap();
    let frames = parsed["frames"].as_array().unwrap();
    assert!(!frames.is_empty());
    let animation_frames = frames
        .iter()
        .map(|frame| frame["animation_frame"].as_u64().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(animation_frames, [0, 1, 2, 3]);
    assert_eq!(parsed["position_change_count"], 0);
    assert_eq!(parsed["position_changes"].as_array().unwrap().len(), 0);
    let rows = frames[0]["rows"].as_array().unwrap();
    assert!(rows.iter().any(|row| row["selected"] == true));
    assert!(rows.iter().any(|row| row["depth"] == 2));
    assert!(rows.iter().all(|row| row.get("name").is_none()));
    drop(temp);
}

#[test]
fn explorer_trace_reports_write_failures_and_requires_explicit_activation() {
    assert!(!explorer_trace_enabled_for_value(None));
    assert!(!explorer_trace_enabled_for_value(Some("")));
    assert!(!explorer_trace_enabled_for_value(Some("0")));
    assert!(!explorer_trace_enabled_for_value(Some("true")));
    assert!(explorer_trace_enabled_for_value(Some("1")));
    assert!(explorer_trace_enabled_for_value(Some(" 1 ")));
    assert_eq!(
        crate::tui::explorer::EXPLORER_TRACE_ENV,
        "FORGRA_TRACE_EXPLORER"
    );

    let (_temp, root, mut app, _task_key) = explorer_fixture();
    app.enable_explorer_trace();
    let path = explorer_trace_path(&root);
    fs::create_dir_all(&path).unwrap();
    let error = app.save_explorer_trace().unwrap_err();
    let message = format!("{error:#}");
    assert!(message.contains("Explorer trace"), "{message}");
    assert!(message.contains("explorer-trace.json"), "{message}");
}
