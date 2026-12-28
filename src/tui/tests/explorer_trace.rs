use super::*;
use crate::harness_adapters::HarnessStreamEvent;
use crate::tui::explorer::{
    ExplorerPanelGeometry, ExplorerPositionChange, ExplorerRowPosition, ExplorerTrace,
};
use crate::tui::shared::override_tui_running_status_frame;
use crate::tui::terminal::draw_console_frame;
use ratatui::backend::{Backend, ClearType, CrosstermBackend, WindowSize};
use ratatui::buffer::Cell;
use ratatui::layout::{Position, Rect, Size};
use ratatui::{Terminal, TerminalOptions, Viewport};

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

fn expected_row_columns(app: &TuiApp, row: &ExplorerRow) -> (u16, u16, u16) {
    let area = app.layout.side_panel.expect("Explorer panel layout");
    let inner = inner_panel_rect(area);
    let marker = inner.x + row.depth as u16 * 2;
    let icon = marker + 2;
    let filename = icon + icon_span_width(app.icon_mode);
    (marker, icon, filename)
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
