use super::*;
use std::collections::VecDeque;
use std::time::Instant;

pub(in crate::tui) const EXPLORER_TRACE_ENV: &str = "FORGRA_TRACE_EXPLORER";
const EXPLORER_TRACE_FILE: &str = "explorer-trace.json";
const MAX_RETAINED_FRAMES: usize = 256;
const MAX_RETAINED_POSITION_CHANGES: usize = 128;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub(in crate::tui) struct ExplorerPanelGeometry {
    pub(in crate::tui) x: u16,
    pub(in crate::tui) y: u16,
    pub(in crate::tui) width: u16,
    pub(in crate::tui) height: u16,
    pub(in crate::tui) inner_x: u16,
    pub(in crate::tui) inner_y: u16,
    pub(in crate::tui) inner_width: u16,
    pub(in crate::tui) inner_height: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub(in crate::tui) struct ExplorerRowPosition {
    pub(in crate::tui) row: usize,
    pub(in crate::tui) y: u16,
    pub(in crate::tui) depth: usize,
    pub(in crate::tui) selected: bool,
    pub(in crate::tui) marker_column: u16,
    pub(in crate::tui) icon_column: u16,
    pub(in crate::tui) filename_column: u16,
}

#[derive(Debug, Clone, Serialize)]
pub(in crate::tui) struct ExplorerTraceFrame {
    pub(in crate::tui) redraw: u64,
    pub(in crate::tui) relative_timestamp_ms: u64,
    pub(in crate::tui) animation_frame: usize,
    pub(in crate::tui) panel_geometry: Option<ExplorerPanelGeometry>,
    pub(in crate::tui) rows: Vec<ExplorerRowPosition>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub(in crate::tui) struct ExplorerPositionChange {
    pub(in crate::tui) redraw: u64,
    pub(in crate::tui) relative_timestamp_ms: u64,
    pub(in crate::tui) target: &'static str,
    pub(in crate::tui) row: Option<usize>,
    pub(in crate::tui) field: &'static str,
    pub(in crate::tui) from: u16,
    pub(in crate::tui) to: u16,
}

#[derive(Debug, Clone, Serialize)]
pub(in crate::tui) struct ExplorerTraceLimits {
    pub(in crate::tui) frames: usize,
    pub(in crate::tui) position_changes: usize,
}

#[derive(Debug, Clone, Serialize)]
pub(in crate::tui) struct ExplorerTraceReport {
    pub(in crate::tui) version: u32,
    pub(in crate::tui) redraw_count: u64,
    pub(in crate::tui) position_change_count: u64,
    pub(in crate::tui) retained_frame_count: usize,
    pub(in crate::tui) retained_position_change_count: usize,
    pub(in crate::tui) limits: ExplorerTraceLimits,
    pub(in crate::tui) frames: Vec<ExplorerTraceFrame>,
    pub(in crate::tui) position_changes: Vec<ExplorerPositionChange>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ObservedExplorerPositions {
    panel_geometry: Option<ExplorerPanelGeometry>,
    rows: Vec<ExplorerRowPosition>,
}

#[derive(Debug)]
pub(in crate::tui) struct ExplorerTrace {
    started: Instant,
    redraw_count: u64,
    position_change_count: u64,
    frames: VecDeque<ExplorerTraceFrame>,
    position_changes: VecDeque<ExplorerPositionChange>,
    previous: Option<ObservedExplorerPositions>,
}

impl ExplorerTrace {
    pub(in crate::tui) fn new() -> Self {
        Self {
            started: Instant::now(),
            redraw_count: 0,
            position_change_count: 0,
            frames: VecDeque::with_capacity(MAX_RETAINED_FRAMES),
            position_changes: VecDeque::with_capacity(MAX_RETAINED_POSITION_CHANGES),
            previous: None,
        }
    }

    fn relative_timestamp_ms(&self) -> u64 {
        self.started
            .elapsed()
            .as_millis()
            .try_into()
            .unwrap_or(u64::MAX)
    }

    pub(in crate::tui) fn record_frame(
        &mut self,
        animation_frame: usize,
        panel_geometry: Option<ExplorerPanelGeometry>,
        rows: Vec<ExplorerRowPosition>,
    ) {
        self.redraw_count = self.redraw_count.saturating_add(1);
        let redraw = self.redraw_count;
        let relative_timestamp_ms = self.relative_timestamp_ms();
        let current = ObservedExplorerPositions {
            panel_geometry,
            rows,
        };
        let mut changes = Vec::new();

        if let Some(previous) = self.previous.as_ref()
            && let (Some(previous_panel), Some(current_panel)) =
                (previous.panel_geometry, current.panel_geometry)
        {
            for (field, from, to) in [
                ("x", previous_panel.x, current_panel.x),
                ("y", previous_panel.y, current_panel.y),
                ("width", previous_panel.width, current_panel.width),
                ("height", previous_panel.height, current_panel.height),
                ("inner_x", previous_panel.inner_x, current_panel.inner_x),
                ("inner_y", previous_panel.inner_y, current_panel.inner_y),
                (
                    "inner_width",
                    previous_panel.inner_width,
                    current_panel.inner_width,
                ),
                (
                    "inner_height",
                    previous_panel.inner_height,
                    current_panel.inner_height,
                ),
            ] {
                if from != to {
                    changes.push(ExplorerPositionChange {
                        redraw,
                        relative_timestamp_ms,
                        target: "panel",
                        row: None,
                        field,
                        from,
                        to,
                    });
                }
            }
            for current_row in &current.rows {
                let Some(previous_row) = previous
                    .rows
                    .iter()
                    .find(|previous_row| previous_row.row == current_row.row)
                else {
                    continue;
                };
                for (field, from, to) in [
                    ("y", previous_row.y, current_row.y),
                    (
                        "marker_column",
                        previous_row.marker_column,
                        current_row.marker_column,
                    ),
                    (
                        "icon_column",
                        previous_row.icon_column,
                        current_row.icon_column,
                    ),
                    (
                        "filename_column",
                        previous_row.filename_column,
                        current_row.filename_column,
                    ),
                ] {
                    if from != to {
                        changes.push(ExplorerPositionChange {
                            redraw,
                            relative_timestamp_ms,
                            target: "row",
                            row: Some(current_row.row),
                            field,
                            from,
                            to,
                        });
                    }
                }
            }
        }

        for change in changes {
            self.push_position_change(change);
        }
        self.previous = current.panel_geometry.map(|_| current.clone());
        let frame = ExplorerTraceFrame {
            redraw,
            relative_timestamp_ms,
            animation_frame,
            panel_geometry: current.panel_geometry,
            rows: current.rows,
        };
        if self.frames.len() == MAX_RETAINED_FRAMES {
            self.frames.pop_front();
        }
        self.frames.push_back(frame);
    }

    fn push_position_change(&mut self, change: ExplorerPositionChange) {
        self.position_change_count = self.position_change_count.saturating_add(1);
        if self.position_changes.len() == MAX_RETAINED_POSITION_CHANGES {
            self.position_changes.pop_front();
        }
        self.position_changes.push_back(change);
    }

    pub(in crate::tui) fn report(&self) -> ExplorerTraceReport {
        ExplorerTraceReport {
            version: 1,
            redraw_count: self.redraw_count,
            position_change_count: self.position_change_count,
            retained_frame_count: self.frames.len(),
            retained_position_change_count: self.position_changes.len(),
            limits: ExplorerTraceLimits {
                frames: MAX_RETAINED_FRAMES,
                position_changes: MAX_RETAINED_POSITION_CHANGES,
            },
            frames: self.frames.iter().cloned().collect(),
            position_changes: self.position_changes.iter().cloned().collect(),
        }
    }

    pub(in crate::tui) fn save(&self, state_dir: &Utf8Path) -> Result<()> {
        let path = explorer_trace_path(state_dir);
        crate::artifacts::write_json(&path, &self.report())
            .with_context(|| format!("writing Explorer trace {}", path))
    }
}

pub(in crate::tui) fn explorer_trace_enabled_for_value(value: Option<&str>) -> bool {
    value.is_some_and(|value| value.trim() == "1")
}

pub(in crate::tui) fn explorer_trace_enabled_from_env() -> bool {
    explorer_trace_enabled_for_value(std::env::var(EXPLORER_TRACE_ENV).ok().as_deref())
}

pub(in crate::tui) fn explorer_trace_path(state_dir: &Utf8Path) -> Utf8PathBuf {
    forgra_root(state_dir).join(EXPLORER_TRACE_FILE)
}

impl TuiApp {
    #[cfg(all(test, feature = "tui-harness-tests"))]
    pub(in crate::tui) fn enable_explorer_trace(&mut self) {
        if self.explorer_trace.is_none() {
            self.explorer_trace = Some(ExplorerTrace::new());
        }
    }

    pub(in crate::tui) fn explorer_trace_active(&self) -> bool {
        self.explorer_trace.is_some()
    }

    pub(in crate::tui) fn record_explorer_trace_frame(&mut self, frame: &mut Frame<'_>) {
        if !self.explorer_trace_active() {
            return;
        }
        let animation_frame = tui_running_status_frame();
        let (panel_geometry, rows) = self.observed_explorer_positions(frame);
        if let Some(trace) = self.explorer_trace.as_mut() {
            trace.record_frame(animation_frame, panel_geometry, rows);
        }
    }

    fn observed_explorer_positions(
        &self,
        frame: &mut Frame<'_>,
    ) -> (Option<ExplorerPanelGeometry>, Vec<ExplorerRowPosition>) {
        if self.active_side_panel != SidePanel::Explorer || !self.side_panel_visible {
            return (None, Vec::new());
        }
        let Some(area) = self.layout.side_panel else {
            return (None, Vec::new());
        };
        let inner = inner_panel_rect(area);
        let panel_geometry = ExplorerPanelGeometry {
            x: area.x,
            y: area.y,
            width: area.width,
            height: area.height,
            inner_x: inner.x,
            inner_y: inner.y,
            inner_width: inner.width,
            inner_height: inner.height,
        };
        let buffer = frame.buffer_mut();
        let visible_rows = usize::from(inner.height);
        let total_rows = self.explorer.rows.len();
        if visible_rows == 0 || total_rows == 0 {
            return (Some(panel_geometry), Vec::new());
        }
        let selected = self.explorer.selected.min(total_rows - 1);
        let first_visible = selected.saturating_add(1).saturating_sub(visible_rows);
        let last_visible = total_rows.min(first_visible.saturating_add(visible_rows));
        let mut rows = Vec::with_capacity(last_visible.saturating_sub(first_visible));
        let icon_span_width = match self.icon_mode {
            IconMode::Ascii => 4u16,
            IconMode::Unicode => 3u16,
            IconMode::Nerd => 2u16,
        };
        for (line, index) in (first_visible..last_visible).enumerate() {
            let row = &self.explorer.rows[index];
            let y = inner
                .y
                .saturating_add(line.min(usize::from(u16::MAX)) as u16);
            let indent = row.depth.saturating_mul(2).min(usize::from(u16::MAX)) as u16;
            let expected_marker_column = inner.x.saturating_add(indent);
            let expected_icon_column = expected_marker_column.saturating_add(2);
            let first_nonspace = (inner.x..area.right().saturating_sub(1))
                .find(|&x| buffer.cell((x, y)).is_some_and(|cell| cell.symbol() != " "));
            let (marker_column, icon_column) = match (first_nonspace, row.is_dir) {
                (Some(first), true) => (first, first.saturating_add(2)),
                (Some(first), false) => (first.saturating_sub(2).max(inner.x), first),
                (None, _) => (expected_marker_column, expected_icon_column),
            };
            let filename_column = icon_column.saturating_add(icon_span_width);
            rows.push(ExplorerRowPosition {
                row: index,
                y,
                depth: row.depth,
                selected: index == selected,
                marker_column,
                icon_column,
                filename_column,
            });
        }
        (Some(panel_geometry), rows)
    }

    pub(in crate::tui) fn save_explorer_trace(&self) -> Result<()> {
        let Some(trace) = self.explorer_trace.as_ref() else {
            return Ok(());
        };
        if !self.owns_workspace() {
            return Ok(());
        }
        trace.save(&self.state_dir)
    }

    #[cfg(all(test, feature = "tui-harness-tests"))]
    pub(in crate::tui) fn explorer_trace_report(&self) -> Option<ExplorerTraceReport> {
        self.explorer_trace.as_ref().map(ExplorerTrace::report)
    }
}
