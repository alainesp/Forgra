use super::syntax::highlighted_file_text_without_line_numbers;

use super::task_labels::active_task_display_name;
use super::*;
#[cfg(test)]
use std::cell::RefCell;
use std::hash::Hash;
#[cfg(not(any(test, target_os = "macos")))]
use std::process::Command;

use crate::task_delivery::{
    DeliveryChannel, TaskDeliveryState, classify_task_delivery_for_parts,
    delivery_queue_item_matches, delivery_queue_status_is_outstanding, task_delivery_status_ready,
};

const TASK_OUTPUT_LIST_MIN_WIDTH: u16 = 24;
const TASK_OUTPUT_LIST_MAX_WIDTH: u16 = 34;
const TASK_OUTPUT_CONTENT_MIN_WIDTH: u16 = 44;
const TASK_OUTPUT_HEADER_ACTION_RIGHT_GUTTER: u16 = 1;
const TASK_OUTPUT_CONTENT_COPY_ACTION_RIGHT_GUTTER: u16 = 2;
const TASK_OUTPUT_MODEL_HEADER_BORDER_OVERHEAD: usize = 4;
const TASK_OUTPUT_MODEL_HEADER_MIN_TRUNCATED_WIDTH: usize = 6;
const TASK_ARTIFACT_PREVIEW_OVERSCAN_ROWS: usize = 2;
pub(super) const SAVED_TASK_REPLAY_HEADER_PROBE_LIMIT: u64 = 4 * 1024;
pub(super) const SAVED_TASK_REPLAY_SIZE_LIMIT: u64 = FILE_SIZE_LIMIT;
const STARTUP_INTERRUPTED_TASK_ERROR: &str = "Task interrupted before startup recovery.";
const TASK_EVENT_BATCH_WINDOW: Duration = Duration::from_millis(50);
const TASK_EVENT_BATCH_EVENT_CAP: usize = 64;
const TASK_EVENT_BATCH_BYTE_CAP: usize = 16 * 1024;
pub(super) const ACTIVE_TASK_STARTING_PLACEHOLDER: &str =
    "Task is starting, waiting for terminal output...";

#[cfg(test)]
thread_local! {
    static TEST_OPENED_ARTIFACTS_FOLDER: RefCell<Option<Utf8PathBuf>> = const { RefCell::new(None) };
}

mod output_actions;
mod output_entries;
mod output_preview;
mod recent;
mod status;
mod transcript_reader;
mod transcript_replay;

pub(super) use output_actions::*;
pub(super) use output_entries::*;
pub(super) use output_preview::*;
pub(super) use recent::*;
pub(super) use status::*;
pub(super) use transcript_reader::*;
pub(super) use transcript_replay::*;

#[derive(Debug, Clone)]
pub(super) struct TaskOutputTabState {
    pub(in crate::tui) task_id: Option<Uuid>,
    /// Active task whose in-memory transcript renders live transcript rows.
    /// Only ActiveTask tabs set it; Task tabs keep previewing `transcript.md`.
    pub(in crate::tui) active_task_key: Option<TaskKey>,
    /// Active task that accepts steering for the selected live transcript.
    /// Task tabs resolve it by task id so they can steer without switching
    /// to the ActiveTask tab's live scroll and history state.
    pub(in crate::tui) steering_task_key: Option<TaskKey>,
    pub(in crate::tui) entries: Vec<TaskOutputEntry>,
    pub(in crate::tui) selected_output: usize,
    pub(in crate::tui) expanded_steps: BTreeSet<String>,
}

#[derive(Debug, Clone)]
enum TaskOutputTabSnapshot {
    Task {
        task_id: Uuid,
        expanded_steps: BTreeSet<String>,
        selected_output: usize,
        selected_output_key: Option<TaskOutputSelectionKey>,
    },
    Active {
        task_key: Option<TaskKey>,
        task_id: Option<Uuid>,
        selected_output: usize,
        selected_output_key: Option<TaskOutputSelectionKey>,
        expanded_steps: BTreeSet<String>,
        output_selection_locked: bool,
    },
}

#[derive(Debug, Clone, Copy)]
struct TaskOutputHeaderActionRender {
    action: TaskOutputAction,
    icon: &'static str,
    right_gutter: u16,
    enabled: bool,
}

struct ActiveSemanticTranscriptViewport {
    new_output: bool,
    text: Text<'static>,
    scroll: usize,
    header_lines: Vec<(usize, FoldId)>,
}

fn folder_preview(
    app: &TuiApp,
    run: Option<&RecentTask>,
    key: &str,
    label: &str,
    width: u16,
) -> Text<'static> {
    let mut blocks = Vec::new();
    if let Some(run) = run
        && let Some(sequence) = key.strip_prefix("exec:").and_then(|s| s.parse().ok())
        && let Some(execution) = run.metadata.execution(sequence)
    {
        blocks.extend(review_effort_details(execution));
        blocks.extend(execution_cost_details(app, run, execution));
        let details = model_execution::selection_details(&run.metadata, execution);
        if !details.is_empty() {
            blocks.push(details);
        }
    }
    blocks.push(format!(
        "Select a file under {}.",
        sanitize_plain_text(label)
    ));
    let text = model_execution::ascii(&blocks.join("\n\n"), app.icon_mode);
    super::shared::soft_wrap_text(&Text::from(text), width.max(1))
}

pub(super) fn review_effort_details(
    execution: &crate::artifacts::StepExecutionRecord,
) -> Option<String> {
    let decision = execution.review_effort.as_ref()?;
    let audit = execution.invocation.as_deref();
    let requested = audit
        .and_then(|a| a.requested_effort.as_deref())
        .or(decision.requested.as_deref())
        .map_or("Provider", review_effort_label);
    let confirmed = audit.and_then(|a| a.actual_effort.as_deref()).map_or_else(
        || "Unconfirmed".into(),
        |level| format!("Confirmed {}", review_effort_label(level)),
    );
    Some(format!(
        "{} · {} · Requested {requested} · {confirmed}",
        decision.mode.label(),
        decision.reason
    ))
}

pub(super) fn execution_for_relative_path<'a>(
    meta: &'a TaskMetadata,
    relative: &str,
) -> Option<&'a crate::artifacts::StepExecutionRecord> {
    let (dir, _) = relative.split_once('/')?;
    meta.step_executions.iter().find(|e| e.execution_dir == dir)
}

pub(super) fn transcript_header_execution<'a>(
    run: &'a RecentTask,
    entry: &TaskOutputEntry,
) -> Option<&'a crate::artifacts::StepExecutionRecord> {
    match entry {
        TaskOutputEntry::LiveTranscript { step_id, path } => match path.as_deref() {
            Some(path) => execution_for_relative_path(&run.metadata, path),
            None => run.metadata.latest_step_execution(step_id),
        },
        TaskOutputEntry::File { label, path, .. } if label == "transcript.md" => {
            execution_for_relative_path(&run.metadata, path)
        }
        _ => None,
    }
}

pub(super) fn select_task_output_header_usage_and_model(
    area_width: u16,
    title_width: usize,
    can_continue: bool,
    usage: Option<&TranscriptUsage>,
    candidates: &[String],
) -> (Option<String>, Option<String>) {
    let gutter = TASK_OUTPUT_CONTENT_COPY_ACTION_RIGHT_GUTTER + 4;
    let reserved = title_width + 4 + if can_continue { 10 } else { 0 };
    let usage_available = usize::from(area_width.saturating_sub(gutter)).saturating_sub(reserved);
    let Some(usage) = usage else {
        return (None, None);
    };
    let Some(fallback_usage) = transcript_usage_text(usage.tokens, &usage.cost, usage_available)
    else {
        return (None, None);
    };
    if candidates.is_empty() {
        return (Some(fallback_usage), None);
    }
    let left_cols = 1 + title_width;
    let base_right = usize::from(gutter) + if can_continue { 10 } else { 0 };
    for candidate in candidates {
        let needed = display_width(candidate) + TASK_OUTPUT_MODEL_HEADER_BORDER_OVERHEAD;
        let budget = usize::from(area_width)
            .saturating_sub(left_cols + base_right + needed)
            .min(usage_available);
        if let Some(usage_text) = transcript_usage_text(usage.tokens, &usage.cost, budget) {
            return (Some(usage_text), Some(candidate.clone()));
        }
    }
    (Some(fallback_usage), None)
}

pub(super) fn fit_centered_model_header(
    candidates: &[String],
    max_text_width: usize,
    icon_mode: IconMode,
) -> Option<String> {
    if let Some(candidate) = candidates
        .iter()
        .find(|candidate| display_width(candidate) <= max_text_width)
    {
        return Some(candidate.clone());
    }
    if max_text_width < TASK_OUTPUT_MODEL_HEADER_MIN_TRUNCATED_WIDTH {
        return None;
    }
    let shortest = candidates.last()?;
    Some(if icon_mode == IconMode::Ascii {
        truncate_display_width_ascii(shortest, max_text_width)
    } else {
        truncate_display_width(shortest, max_text_width)
    })
}

struct HistoryAttempt {
    sequence: u32,
    rows: std::ops::Range<usize>,
    settings: Vec<usize>,
}
struct HistoryDocument {
    header: Line<'static>,
    lines: Vec<Line<'static>>,
    attempts: Vec<HistoryAttempt>,
}

struct HistoryLayout {
    fragments: Option<Vec<super::selectable_text::TableFragment>>,
    setting: usize,
    width: u16,
    columns: Vec<model_execution::HistoryColumn>,
    widths: Vec<usize>,
    gap: usize,
}

const HISTORY_DISPLACEMENT_STAGES: [&[model_execution::HistoryColumn]; 6] = [
    &[model_execution::HistoryColumn::Notes],
    &[model_execution::HistoryColumn::Confirmed],
    &[
        model_execution::HistoryColumn::Provider,
        model_execution::HistoryColumn::Model,
        model_execution::HistoryColumn::Effort,
    ],
    &[
        model_execution::HistoryColumn::In,
        model_execution::HistoryColumn::Out,
        model_execution::HistoryColumn::Cached,
    ],
    &[model_execution::HistoryColumn::Cost],
    &[model_execution::HistoryColumn::Status],
];

impl HistoryLayout {
    fn total(widths: &[usize], gap: usize) -> usize {
        let visible = widths.iter().filter(|&&width| width > 0).count();
        widths
            .iter()
            .copied()
            .filter(|&width| width > 0)
            .sum::<usize>()
            + gap * visible.saturating_sub(1)
    }

    fn natural_widths(
        rows: &[model_execution::HistoryRow],
        columns: &[model_execution::HistoryColumn],
    ) -> Vec<usize> {
        use unicode_width::UnicodeWidthStr;
        let mut widths = columns
            .iter()
            .map(|column| UnicodeWidthStr::width(column.header()))
            .collect::<Vec<_>>();
        for row in rows {
            for setting in 0..row.settings.len() {
                for (index, column) in columns.iter().enumerate() {
                    widths[index] = widths[index].max(row.value(setting, *column).width());
                }
            }
        }
        widths
    }

    fn capped_widths(columns: &[model_execution::HistoryColumn], widths: &[usize]) -> Vec<usize> {
        use model_execution::HistoryColumn;
        widths
            .iter()
            .zip(columns)
            .map(|(width, column)| {
                let cap = match column {
                    HistoryColumn::Step => 14,
                    HistoryColumn::Status => 14,
                    HistoryColumn::Provider => 8,
                    HistoryColumn::Model => 16,
                    HistoryColumn::Effort => 12,
                    HistoryColumn::Confirmed => 10,
                    HistoryColumn::Notes => 12,
                    HistoryColumn::Cost
                    | HistoryColumn::In
                    | HistoryColumn::Out
                    | HistoryColumn::Cached => return *width,
                };
                (*width).min(cap)
            })
            .collect()
    }

    fn stage_for(
        columns: &[model_execution::HistoryColumn],
        widths: &[usize],
        available: usize,
        gap: usize,
    ) -> usize {
        let mut current = widths.to_vec();
        for (stage, fields) in HISTORY_DISPLACEMENT_STAGES.iter().enumerate() {
            if Self::total(&current, gap) <= available {
                return stage;
            }
            for (index, column) in columns.iter().enumerate() {
                if fields.contains(column) {
                    current[index] = 0;
                }
            }
        }
        HISTORY_DISPLACEMENT_STAGES.len()
    }

    fn fit_widths(
        columns: &[model_execution::HistoryColumn],
        natural: &[usize],
        available: usize,
    ) -> (Vec<usize>, usize) {
        let mut widths = if Self::total(natural, 2) > available {
            Self::capped_widths(columns, natural)
        } else {
            natural.to_vec()
        };
        let normal_stage = Self::stage_for(columns, &widths, available, 2);
        let compact_stage = Self::stage_for(columns, &widths, available, 1);
        let (stage, gap) = if compact_stage < normal_stage {
            (compact_stage, 1)
        } else {
            (normal_stage, 2)
        };
        for fields in &HISTORY_DISPLACEMENT_STAGES[..stage] {
            for (index, column) in columns.iter().enumerate() {
                if fields.contains(column) {
                    widths[index] = 0;
                }
            }
        }
        if Self::total(&widths, gap) > available
            && let Some(index) = columns
                .iter()
                .position(|column| *column == model_execution::HistoryColumn::Step)
        {
            widths[index] = available.max(1);
        }
        if let Some(last) = (0..widths.len()).rev().find(|&index| widths[index] > 0) {
            let extra = available.saturating_sub(Self::total(&widths, gap));
            widths[last] += extra;
        }
        (widths, gap)
    }

    fn new(rows: &[model_execution::HistoryRow], width: u16) -> Self {
        let columns = model_execution::history_columns(rows);
        let natural = Self::natural_widths(rows, &columns);
        let (widths, gap) = Self::fit_widths(&columns, &natural, usize::from(width));
        Self {
            width,
            columns,
            widths,
            gap,
            fragments: None,
            setting: 0,
        }
    }

    #[cfg(test)]
    fn inline_count(rows: &[model_execution::HistoryRow], width: u16) -> usize {
        let columns = model_execution::history_columns(rows);
        let natural = Self::natural_widths(rows, &columns);
        let (widths, _) = Self::fit_widths(&columns, &natural, usize::from(width));
        widths.iter().filter(|&&width| width > 0).count()
    }

    fn display_rows(rows: &mut [model_execution::HistoryRow], icons: IconMode) {
        let display = |value: &str| {
            let mut text = model_execution::ascii(&sanitize_plain_text(value), icons)
                .replace(['\n', '\r', '\t'], " ");
            if icons == IconMode::Ascii {
                text = text.replace('→', "->").replace('—', "-");
            }
            text
        };
        for row in rows.iter_mut() {
            row.status = display(&row.status);
            for cells in &mut row.settings {
                for value in cells.values_mut() {
                    *value = display(value);
                }
            }
        }
    }

    fn record(
        &mut self,
        field: model_execution::HistoryColumn,
        row: usize,
        column: usize,
        start: isize,
    ) {
        if let Some(fragments) = &mut self.fragments {
            fragments.push(super::selectable_text::TableFragment {
                cell: (self.setting, field as usize),
                row,
                column,
                start,
            });
        }
    }

    fn grid(&mut self, values: &[String], start: usize) -> Vec<Line<'static>> {
        let mut lines = vec![Line::default()];
        let mut column: usize = 0;
        let widths = self.widths.clone();
        let gap = self.gap;
        for (index, (width, value)) in widths.into_iter().zip(values.iter()).enumerate() {
            if width == 0 {
                continue;
            }
            let field = self.columns[index];
            let right = field.right_aligned();
            let mut offsets = Vec::new();
            let wrapped = super::shared::soft_wrap_with_offsets(
                &Line::from(value.clone()),
                width as u16,
                |offset| offsets.push(offset),
            );
            lines.resize_with(lines.len().max(wrapped.len()), Line::default);
            let mut offsets = offsets.into_iter();
            for (row_index, part) in wrapped.into_iter().enumerate() {
                let line = &mut lines[row_index];
                line.push_span(" ".repeat(column.saturating_sub(line.width())));
                let padding = if right && part.width() > 0 {
                    width.saturating_sub(part.width())
                } else {
                    0
                };
                if padding > 0 {
                    line.push_span(" ".repeat(padding));
                }
                if let Some(offset) = offsets.next() {
                    self.record(field, start + row_index, column + padding, offset as isize);
                }
                line.spans.extend(part.spans);
            }
            column += width + gap;
        }
        lines
    }

    fn append_labeled(
        &mut self,
        field: model_execution::HistoryColumn,
        value: &str,
        lines: &mut Vec<Line<'static>>,
    ) {
        let label = field.header();
        let text = format!("{label}: {value}");
        let label_width = label.chars().count() + 2;
        let mut first_row = lines.len();
        let wrapped =
            super::shared::soft_wrap_with_offsets(&Line::from(text), self.width, |offset| {
                self.record(field, first_row, 0, offset as isize - label_width as isize);
                first_row += 1;
            });
        lines.extend(wrapped);
    }

    fn append(
        &mut self,
        row: &model_execution::HistoryRow,
        setting: usize,
        lines: &mut Vec<Line<'static>>,
    ) {
        let values = self
            .columns
            .iter()
            .map(|&column| row.value(setting, column).to_owned())
            .collect::<Vec<_>>();
        if self
            .widths
            .iter()
            .zip(&values)
            .any(|(width, value)| *width > 0 && !value.is_empty())
        {
            lines.extend(self.grid(&values, lines.len()));
        }
        let columns = self.columns.clone();
        for (index, column) in columns.into_iter().enumerate() {
            if self.widths[index] == 0 && !values[index].is_empty() {
                self.append_labeled(column, &values[index], lines);
            }
        }
        self.setting += 1;
    }
}

#[test]
fn history_attempt_layout_wraps_without_clipping() {
    let mut row = model_execution::HistoryRow {
        sequence: 1,
        status: "Failed".into(),
        settings: vec![model_execution::HistoryCells {
            step: "Plan #1".into(),
            cost: "~$0.12".into(),
            tokens_in: "1.2k".into(),
            tokens_out: "300".into(),
            cached: "100".into(),
            provider: "Codex".into(),
            model: "Astra 6.3".into(),
            effort: "High".into(),
            confirmed: "Yes".into(),
            notes: "1 classification".into(),
        }],
    };
    let mut layout = HistoryLayout::new(std::slice::from_ref(&row), 220);
    let mut lines = Vec::new();
    layout.append(&row, 0, &mut lines);
    assert_eq!(lines.len(), 1);
    let header = layout.header().to_string();
    let columns = model_execution::history_columns(std::slice::from_ref(&row));
    for column in &columns {
        assert!(header.contains(column.header()));
    }
    assert!(!header.contains("Tokens in/out/cached") && !header.contains("Provider/Model/Effort"));
    for value in [
        "Plan #1",
        "Failed",
        "~$0.12",
        "1.2k",
        "300",
        "100",
        "Codex",
        "Astra 6.3",
        "High",
        "Yes",
        "1 classification",
    ] {
        assert!(lines[0].to_string().contains(value));
    }
    row.settings[0].model = "long-identifier-".repeat(6);
    row.settings[0].notes = "wrapped notes ".repeat(10);
    for width in 12..=120 {
        let mut layout = HistoryLayout::new(std::slice::from_ref(&row), width);
        lines.clear();
        layout.append(&row, 0, &mut lines);
        assert!(lines.iter().all(|line| line.width() <= usize::from(width)));
        let text = lines.iter().map(Line::to_string).collect::<String>();
        assert_eq!(text.matches("wrapped").count(), 10);
        if width == 40 {
            assert!(!text.contains("Provider/Model/Effort:"));
            assert!(!text.contains("Profile:"));
            assert!(text.contains("Failed"));
        }
    }
}

#[test]
fn history_layout_keeps_columns_whole_aligns_numerics_and_maps_selection_fragments() {
    use model_execution::HistoryColumn;
    let row = model_execution::HistoryRow {
        sequence: 1,
        status: "Failed".into(),
        settings: vec![
            model_execution::HistoryCells {
                step: "Plan #1".into(),
                cost: "~$0.12".into(),
                tokens_in: "1.2M".into(),
                tokens_out: "25.1k".into(),
                cached: "60".into(),
                provider: "Codex".into(),
                model: "Astra 6.3".into(),
                effort: "High".into(),
                confirmed: "Yes".into(),
                notes: "first note".into(),
            },
            model_execution::HistoryCells {
                provider: "Codex".into(),
                model: "Astra 6.3".into(),
                effort: "Low".into(),
                confirmed: "No".into(),
                notes: "second note".into(),
                ..Default::default()
            },
        ],
    };
    assert_eq!(
        model_execution::history_columns(std::slice::from_ref(&row)),
        vec![
            HistoryColumn::Step,
            HistoryColumn::Status,
            HistoryColumn::Cost,
            HistoryColumn::In,
            HistoryColumn::Out,
            HistoryColumn::Cached,
            HistoryColumn::Provider,
            HistoryColumn::Model,
            HistoryColumn::Effort,
            HistoryColumn::Confirmed,
            HistoryColumn::Notes,
        ]
    );
    for width in 1..=200 {
        let mut layout = HistoryLayout::new(std::slice::from_ref(&row), width);
        layout.fragments = Some(Vec::new());
        let mut lines = Vec::new();
        layout.append(&row, 0, &mut lines);
        layout.append(&row, 1, &mut lines);
        assert!(
            lines.iter().all(|line| line.width() <= usize::from(width)),
            "width {width}: {lines:?}"
        );
        let text = lines
            .iter()
            .map(Line::to_string)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(!text.contains("Tokens:"), "width {width}: {text}");
        assert!(
            !text.contains("Provider/Model/Effort:"),
            "width {width}: {text}"
        );
        assert!(!text.contains("Profile:"), "width {width}: {text}");
        let fragments = layout.fragments.unwrap();
        let has_cell = |setting: usize, field: HistoryColumn| {
            fragments
                .iter()
                .any(|fragment| fragment.cell == (setting, field as usize))
        };
        assert!(has_cell(0, HistoryColumn::In), "width {width}");
        assert!(has_cell(0, HistoryColumn::Out), "width {width}");
        assert!(has_cell(0, HistoryColumn::Cached), "width {width}");
        assert!(!has_cell(1, HistoryColumn::In), "width {width}");
        assert!(!has_cell(1, HistoryColumn::Out), "width {width}");
        assert!(!has_cell(1, HistoryColumn::Cached), "width {width}");
        assert!(has_cell(0, HistoryColumn::Provider), "width {width}");
        assert!(has_cell(0, HistoryColumn::Model), "width {width}");
        assert!(has_cell(0, HistoryColumn::Effort), "width {width}");
        assert!(has_cell(1, HistoryColumn::Provider), "width {width}");
        assert!(has_cell(1, HistoryColumn::Model), "width {width}");
        assert!(has_cell(1, HistoryColumn::Effort), "width {width}");
    }
    let wide = {
        let mut layout = HistoryLayout::new(std::slice::from_ref(&row), 220);
        layout.fragments = Some(Vec::new());
        let mut lines = Vec::new();
        layout.append(&row, 0, &mut lines);
        layout.append(&row, 1, &mut lines);
        let header = layout.header().to_string();
        let fragments = layout.fragments.unwrap();
        (lines, header, fragments)
    };
    assert_eq!(wide.0.len(), 2);
    let first = wide.0[0].to_string();
    let second = wide.0[1].to_string();
    assert!(first.contains("1.2M"), "{first}");
    assert!(first.contains("25.1k"), "{first}");
    assert!(first.contains("Codex"), "{first}");
    assert!(first.contains("Astra 6.3"), "{first}");
    assert!(first.contains("High"), "{first}");
    assert!(
        !second.contains("1.2M") && !second.contains("~$0.12"),
        "{second}"
    );
    assert!(second.contains("Codex"), "{second}");
    assert!(second.contains("Astra 6.3"), "{second}");
    assert!(second.contains("Low"), "{second}");
    // Cached is right-aligned in its six-character column, so "60" starts four columns in.
    let cached = wide
        .2
        .iter()
        .find(|fragment| fragment.cell.0 == 0 && fragment.cell.1 == HistoryColumn::Cached as usize)
        .unwrap();
    let header_cached = wide.1.find("Cached").unwrap();
    let header_cost = wide.1.find("Cost").unwrap();
    assert_eq!(header_cached + 4, cached.column);
    assert_eq!(&wide.1[header_cost - 2..header_cost], "  ");
    let header_in = wide.1.find("In").unwrap();
    assert_eq!(&wide.1[header_in - 2..header_in], "  ");
    let narrow = {
        let mut layout = HistoryLayout::new(std::slice::from_ref(&row), 40);
        let mut lines = Vec::new();
        layout.append(&row, 0, &mut lines);
        layout.append(&row, 1, &mut lines);
        lines
            .iter()
            .map(Line::to_string)
            .collect::<Vec<_>>()
            .join("\n")
    };
    assert_eq!(narrow.matches("Provider:").count(), 2, "{narrow}");
    assert_eq!(narrow.matches("Model:").count(), 2, "{narrow}");
    assert_eq!(narrow.matches("Effort:").count(), 2, "{narrow}");
    assert_eq!(narrow.matches("Confirmed:").count(), 2, "{narrow}");
    assert_eq!(narrow.matches("Notes:").count(), 2, "{narrow}");
    assert_eq!(narrow.matches("In:").count(), 0, "{narrow}");
    assert_eq!(narrow.matches("Out:").count(), 0, "{narrow}");
    assert_eq!(narrow.matches("Cached:").count(), 0, "{narrow}");
    let labels = ["Provider:", "Model:", "Effort:", "Confirmed:", "Notes:"];
    let positions: Vec<_> = labels
        .iter()
        .map(|label| narrow.find(label).unwrap())
        .collect();
    assert!(
        positions.windows(2).all(|pair| pair[0] < pair[1]),
        "{narrow}"
    );
    let narrow_numeric = {
        let mut layout = HistoryLayout::new(std::slice::from_ref(&row), 30);
        let mut lines = Vec::new();
        layout.append(&row, 0, &mut lines);
        lines
            .iter()
            .map(Line::to_string)
            .collect::<Vec<_>>()
            .join("\n")
    };
    for label in [
        "In:",
        "Out:",
        "Cached:",
        "Provider:",
        "Model:",
        "Effort:",
        "Confirmed:",
        "Notes:",
    ] {
        assert!(
            narrow_numeric.contains(label),
            "missing {label}: {narrow_numeric}"
        );
    }
    let order = [
        "In:",
        "Out:",
        "Cached:",
        "Provider:",
        "Model:",
        "Effort:",
        "Confirmed:",
        "Notes:",
    ];
    let positions: Vec<_> = order
        .iter()
        .map(|label| narrow_numeric.find(label).unwrap())
        .collect();
    assert!(
        positions.windows(2).all(|pair| pair[0] < pair[1]),
        "{narrow_numeric}"
    );
    assert!(narrow_numeric.contains("Plan #1"), "{narrow_numeric}");
    assert!(narrow_numeric.contains("Failed"), "{narrow_numeric}");
    // Displacing the numeric trio still keeps compact values whole on their labeled lines.
    assert!(narrow_numeric.contains("In: 1.2M"), "{narrow_numeric}");
    assert!(narrow_numeric.contains("Out: 25.1k"), "{narrow_numeric}");
    assert!(narrow_numeric.contains("Cached: 60"), "{narrow_numeric}");
}

#[test]
fn history_layout_selection_tracks_split_cells_and_numeric_alignment_padding() {
    use super::selectable_text::{SelectableTextBody, SelectableTextPosition};
    use model_execution::HistoryColumn;
    use unicode_width::UnicodeWidthStr;
    let row = model_execution::HistoryRow {
        sequence: 1,
        status: "Failed".into(),
        settings: vec![model_execution::HistoryCells {
            step: "Plan #1".into(),
            cost: "~$0.12".into(),
            tokens_in: "1.2M".into(),
            tokens_out: "25.1k".into(),
            cached: "60".into(),
            provider: "Codex".into(),
            model: "Astra 6.3".into(),
            effort: "High".into(),
            confirmed: "Yes".into(),
            notes: "first note".into(),
        }],
    };
    let history = model_execution::StepHistory {
        rows: vec![row.clone()],
        markdown: "| Step |".into(),
    };
    let build = |width: u16| {
        let mut body =
            SelectableTextBody::from_exact_text(Text::from("Result"), usize::from(width));
        prepend_history(&mut body, &history, IconMode::Unicode, width);
        body
    };
    let wide = build(220);
    let narrow = build(30);
    let mut rows = vec![row];
    let mut layout = HistoryLayout::for_display(&mut rows, IconMode::Unicode, 220);
    let mut lines = vec![layout.header()];
    layout.fragments = Some(Vec::new());
    for row in &rows {
        for setting in 0..row.settings.len() {
            layout.append(row, setting, &mut lines);
        }
    }
    let fragments = layout.fragments.unwrap();
    for (column, value) in [(HistoryColumn::Out, "25.1k"), (HistoryColumn::Cached, "60")] {
        let fragment = fragments
            .iter()
            .find(|fragment| fragment.cell == (0, column as usize))
            .unwrap();
        let position = SelectableTextPosition {
            row: fragment.row,
            column: fragment.column + UnicodeWidthStr::width(value),
        };
        let mapped = narrow
            .remap_position(&wide, position)
            .expect("mapped selection");
        let mapped_row = &narrow.rows[mapped.row];
        let expected = format!("{}: {value}", column.header());
        assert!(
            mapped_row.text.starts_with(&expected),
            "mapped {} to {:?}",
            column.header(),
            mapped_row.text
        );
        assert_eq!(mapped.column, UnicodeWidthStr::width(expected.as_str()));
    }
}

#[test]
fn history_dialog_width_picks_smallest_width_that_keeps_more_columns_inline() {
    let row = model_execution::HistoryRow {
        sequence: 1,
        status: "WaitingForUser".into(),
        settings: vec![model_execution::HistoryCells {
            step: "Implement #12".into(),
            cost: "≈$0.12+".into(),
            tokens_in: "≈500.0k+".into(),
            tokens_out: "≈500.0k+".into(),
            cached: "≈500.0k+".into(),
            provider: "OpenCode".into(),
            model: "long-model-identifier-".repeat(2),
            effort: "long-effort-setting".into(),
            confirmed: "Pending".into(),
            notes: "wrapped notes ".repeat(8),
        }],
    };
    let history = model_execution::StepHistory {
        rows: vec![row],
        markdown: String::new().into(),
    };
    let body_width = |dialog_width: u16| dialog_width.saturating_sub(6).max(1);
    let base = 116;
    let max = 180;
    let mut rows = history.rows.clone();
    HistoryLayout::display_rows(&mut rows, IconMode::Unicode);
    let count = |dialog_width: u16| HistoryLayout::inline_count(&rows, body_width(dialog_width));
    let width = history_dialog_width(&history, IconMode::Unicode, base, max, body_width);
    assert!(count(max) > count(base));
    assert_eq!(width, 131);
    assert!(width < max);
    assert_eq!(count(width), count(max));
    assert!(count(width - 1) < count(max));
}

pub(super) fn prepend_history(
    body: &mut super::selectable_text::SelectableTextBody,
    history: &model_execution::StepHistory,
    icons: IconMode,
    width: u16,
) {
    let mut rows = history.rows.clone();
    let mut layout = HistoryLayout::for_display(&mut rows, icons, width);
    let mut lines = vec![layout.header()];
    layout.fragments = Some(Vec::new());
    for row in &rows {
        for setting in 0..row.settings.len() {
            layout.append(row, setting, &mut lines);
        }
    }
    body.prepend_table(
        Text::from(lines),
        width.into(),
        history.markdown.clone(),
        layout.fragments.unwrap_or_default(),
    );
}

pub(super) fn history_dialog_width(
    history: &model_execution::StepHistory,
    icons: IconMode,
    base_width: u16,
    max_width: u16,
    body_width: impl Fn(u16) -> u16,
) -> u16 {
    if history.rows.is_empty() || max_width <= base_width {
        return base_width;
    }
    let mut rows = history.rows.clone();
    HistoryLayout::display_rows(&mut rows, icons);
    let columns = model_execution::history_columns(&rows);
    let natural = HistoryLayout::natural_widths(&rows, &columns);
    let inline_at = |dialog_width: u16| {
        let (widths, _) =
            HistoryLayout::fit_widths(&columns, &natural, usize::from(body_width(dialog_width)));
        widths.iter().filter(|&&width| width > 0).count()
    };
    let base_count = inline_at(base_width);
    let max_count = inline_at(max_width);
    if max_count <= base_count {
        return base_width;
    }
    let (mut low, mut high) = (base_width, max_width);
    while low < high {
        let middle = low + (high - low) / 2;
        if inline_at(middle) >= max_count {
            high = middle;
        } else {
            low = middle + 1;
        }
    }
    low
}

impl HistoryLayout {
    fn for_display(rows: &mut [model_execution::HistoryRow], icons: IconMode, width: u16) -> Self {
        Self::display_rows(rows, icons);
        Self::new(rows, width)
    }

    fn header(&mut self) -> Line<'static> {
        let values = self
            .columns
            .iter()
            .map(|column| column.header().to_owned())
            .collect::<Vec<_>>();
        let mut header = self.grid(&values, 0).remove(0);
        for span in &mut header.spans {
            span.style = span.style.add_modifier(Modifier::BOLD);
        }
        header
    }
}

impl HistoryDocument {
    fn new(
        run: &RecentTask,
        icons: IconMode,
        width: u16,
        usage: &BTreeMap<u32, task_cost::AttemptUsage>,
    ) -> Self {
        let mut rows = model_execution::history_with_usage(&run.metadata, false, usage);
        let mut layout = HistoryLayout::for_display(&mut rows, icons, width);
        let header = layout.header();
        let mut lines = vec![];
        let attempts = rows
            .iter()
            .map(|row| {
                let start = lines.len();
                let settings = (0..row.settings.len())
                    .map(|setting| {
                        let offset = lines.len();
                        layout.append(row, setting, &mut lines);
                        offset
                    })
                    .collect();
                HistoryAttempt {
                    sequence: row.sequence,
                    rows: start..lines.len(),
                    settings,
                }
            })
            .collect();
        Self {
            header,
            lines,
            attempts,
        }
    }

    fn restore(&self, pos: HistoryPosition) -> Option<(usize, usize)> {
        let index = self
            .attempts
            .iter()
            .position(|a| a.sequence == pos.selected)?;
        let top = self.attempts.iter().find(|a| a.sequence == pos.top)?;
        let setting = pos.line.min(top.settings.len() - 1);
        let end = top
            .settings
            .get(setting + 1)
            .copied()
            .unwrap_or(top.rows.end);
        Some((
            index,
            top.settings[setting]
                .saturating_add(pos.column)
                .min(end - 1),
        ))
    }

    fn position(&self, index: usize, scroll: usize, height: usize) -> HistoryPosition {
        let top = &self.attempts[self.attempts.partition_point(|a| a.rows.end <= scroll)];
        let line = top.settings.partition_point(|&start| start <= scroll) - 1;
        let selected = &self.attempts[index];
        let visible = selected.rows.end > scroll && selected.rows.start < scroll + height;
        HistoryPosition {
            selected: if visible {
                selected.sequence
            } else {
                top.sequence
            },
            top: top.sequence,
            line,
            column: scroll - top.settings[line],
        }
    }
}

impl TuiApp {
    fn output_view_mut(&mut self, tab_id: u64) -> Option<&mut TaskOutputViewState> {
        match &mut self.tab_mut_by_id(tab_id)?.kind {
            MainTabKind::Task(run) => Some(&mut run.output),
            MainTabKind::ActiveTask(run) => Some(&mut run.output),
            _ => None,
        }
    }

    pub(super) fn select_history_heading(&mut self, tab_id: u64, sequence: u32) {
        self.pin_active_task_output_selection(tab_id);
        self.set_task_output_focus(tab_id, TaskOutputFocus::Content);
        if let Some(pos) = self
            .output_view_mut(tab_id)
            .and_then(|view| view.history.as_mut())
        {
            pos.selected = sequence;
        }
    }

    fn move_history(&mut self, tab_id: u64, jump: isize, scroll: Option<usize>) -> bool {
        if !matches!(
            self.selected_task_output_entry(tab_id),
            Some(TaskOutputEntry::History)
        ) {
            return false;
        }
        if let Some(area) = self.task_output_content_area_for_tab(tab_id)
            && let Some(task_id) = self.task_id_for_detail_tab(tab_id)
            && let Some(run) = self.recent_task(task_id)
        {
            let usage = self.execution_usage_map(task_id);
            let doc = HistoryDocument::new(run, self.icon_mode, area.width, &usage);
            if let Some(view) = self.output_view_mut(tab_id) {
                let (current, _) = view
                    .history
                    .and_then(|pos| doc.restore(pos))
                    .unwrap_or_default();
                let index = match scroll {
                    Some(0) => Some(0),
                    Some(usize::MAX) => doc.attempts.len().checked_sub(1),
                    _ => current.checked_add_signed(jump),
                };
                let Some(index) = index else {
                    return true;
                };
                // End must select the final attempt even when several fit in the last viewport.
                let index = if scroll == Some(usize::MAX) {
                    doc.attempts.len().saturating_sub(1)
                } else {
                    index
                };
                let Some(next) = doc.attempts.get(index) else {
                    return true;
                };
                let height = usize::from(area.height.saturating_sub(1).max(1));
                let start = scroll
                    .unwrap_or(next.rows.start)
                    .min(doc.lines.len().saturating_sub(height));
                view.content_scroll = start;
                view.history = Some(doc.position(index, start, height));
            }
        }
        true
    }

    pub(super) fn render_task_tab(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        pane_id: u64,
        tab_id: u64,
        tab: &TaskTab,
        pane_focused: bool,
    ) {
        self.render_task_output_tab(frame, area, pane_id, tab_id, tab, pane_focused);
    }

    pub(super) fn render_active_task_tab(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        pane_id: u64,
        tab_id: u64,
        tab: &ActiveTaskTab,
        pane_focused: bool,
    ) {
        self.render_active_task_output_browser(frame, area, pane_id, tab_id, tab, pane_focused);
    }

    fn render_task_output_tab(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        pane_id: u64,
        tab_id: u64,
        tab: &TaskTab,
        pane_focused: bool,
    ) {
        let state = self
            .task_output_state_for_tab(tab_id)
            .unwrap_or_else(|| TaskOutputTabState {
                task_id: Some(tab.task_id),
                active_task_key: None,
                steering_task_key: None,
                entries: Vec::new(),
                selected_output: tab.output.selected,
                expanded_steps: tab.output.expanded_folders.clone(),
            });
        let run = state
            .task_id
            .and_then(|task_id| self.recent_task(task_id).cloned());
        self.render_task_output_browser(
            frame,
            area,
            pane_id,
            tab_id,
            run.as_ref(),
            state.active_task_key,
            state.steering_task_key,
            &state.entries,
            state.selected_output,
            tab.output.focus,
            tab.output.transcript_scroll,
            tab.output.content_scroll,
            false,
            pane_focused,
        );
    }

    fn render_active_task_output_browser(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        pane_id: u64,
        tab_id: u64,
        tab: &ActiveTaskTab,
        pane_focused: bool,
    ) {
        let output_state =
            self.task_output_state_for_tab(tab_id)
                .unwrap_or_else(|| TaskOutputTabState {
                    task_id: tab.task_id,
                    active_task_key: tab.task_key,
                    steering_task_key: tab.task_key,
                    entries: live_task_output_entries(),
                    selected_output: tab.output.selected,
                    expanded_steps: tab.output.expanded_folders.clone(),
                });
        let run = output_state
            .task_id
            .and_then(|task_id| self.recent_task(task_id).cloned());
        self.render_task_output_browser(
            frame,
            area,
            pane_id,
            tab_id,
            run.as_ref(),
            output_state.active_task_key,
            output_state.steering_task_key,
            &output_state.entries,
            output_state.selected_output,
            tab.output.focus,
            tab.output.transcript_scroll,
            tab.output.content_scroll,
            tab.follow_tail,
            pane_focused,
        );
    }

    pub(in crate::tui) fn task_output_state_for_tab(
        &mut self,
        tab_id: u64,
    ) -> Option<TaskOutputTabState> {
        let snapshot = self.tab_by_id(tab_id).and_then(|tab| match &tab.kind {
            MainTabKind::Task(run) => Some(TaskOutputTabSnapshot::Task {
                task_id: run.task_id,
                expanded_steps: run.output.expanded_folders.clone(),
                selected_output: run.output.selected,
                selected_output_key: run.output.selected_key.clone(),
            }),
            MainTabKind::ActiveTask(run) => Some(TaskOutputTabSnapshot::Active {
                task_key: run.task_key,
                task_id: run.task_id,
                selected_output: run.output.selected,
                selected_output_key: run.output.selected_key.clone(),
                expanded_steps: run.output.expanded_folders.clone(),
                output_selection_locked: run.output_selection_locked,
            }),
            _ => None,
        })?;

        match snapshot {
            TaskOutputTabSnapshot::Task {
                task_id,
                expanded_steps,
                selected_output,
                selected_output_key,
            } => {
                let steering_task_key = self.active_task_key_for_task_id(task_id);
                let entries = self
                    .recent_task(task_id)
                    .cloned()
                    .map(|run| self.cached_task_output_entries(tab_id, &run, &expanded_steps))
                    .unwrap_or_default();
                let selected_output = selected_output_key
                    .as_ref()
                    .filter(|key| {
                        self.runtime_tx.is_some()
                            || matches!(key, TaskOutputSelectionKey::Folder { key } if key == "history")
                    })
                    .and_then(|key| selected_output_for_key(&entries, key))
                    .unwrap_or(selected_output);
                Some(TaskOutputTabState {
                    task_id: Some(task_id),
                    active_task_key: None,
                    steering_task_key,
                    entries,
                    selected_output,
                    expanded_steps,
                })
            }
            TaskOutputTabSnapshot::Active {
                task_key,
                task_id,
                selected_output,
                selected_output_key,
                expanded_steps,
                output_selection_locked,
            } => {
                let recent = task_id.and_then(|task_id| self.recent_task(task_id).cloned());
                let expanded_steps = if !output_selection_locked && expanded_steps.is_empty() {
                    recent
                        .as_ref()
                        .and_then(|run| {
                            if self.runtime_tx.is_some() {
                                run.metadata
                                    .step_executions
                                    .last()
                                    .map(|execution| execution_folder_key(execution.sequence))
                            } else {
                                default_active_task_output_step_id(run)
                            }
                        })
                        .map(|step_id| BTreeSet::from([step_id]))
                        .unwrap_or_default()
                } else {
                    expanded_steps
                };
                let task_entries = recent
                    .as_ref()
                    .map(|run| self.cached_task_output_entries(tab_id, run, &expanded_steps));
                let uses_task_entries = task_entries
                    .as_ref()
                    .is_some_and(|entries| task_output_entries_have_selectable_file(entries));
                let entries = if uses_task_entries {
                    task_entries.unwrap_or_default()
                } else {
                    let mut live = live_task_output_entries();
                    if matches!(
                        task_entries.as_deref(),
                        Some([TaskOutputEntry::History, ..])
                    ) {
                        live.insert(0, TaskOutputEntry::History);
                    }
                    live
                };
                let selected_output = if !output_selection_locked {
                    if uses_task_entries {
                        recent
                            .as_ref()
                            .map(|run| default_task_output_selection_from_entries(run, &entries))
                            .unwrap_or(selected_output)
                    } else {
                        entries.len() - 1
                    }
                } else if let Some(key) = selected_output_key.as_ref() {
                    // A key chosen from task entries can miss the transient
                    // live-only list; its index belongs to the other list.
                    selected_output_for_key(&entries, key).unwrap_or(if uses_task_entries {
                        selected_output
                    } else {
                        entries.len() - 1
                    })
                } else {
                    selected_output
                };
                let selected_output = selected_output.min(entries.len().saturating_sub(1));
                let active_task_key = task_key.filter(|key| self.active_tasks.contains_key(key));
                Some(TaskOutputTabState {
                    task_id,
                    active_task_key,
                    steering_task_key: active_task_key,
                    entries,
                    selected_output,
                    expanded_steps,
                })
            }
        }
    }

    pub(super) fn publish_entries(&mut self, tab_id: u64, cache: TaskOutputEntriesCache) {
        if let Some(current) = self.task_output_entries_cache.get_mut(&tab_id)
            && current.key == cache.key
        {
            *current = cache;
        }
    }

    fn cached_task_output_entries(
        &mut self,
        tab_id: u64,
        run: &RecentTask,
        expanded_steps: &BTreeSet<String>,
    ) -> Vec<TaskOutputEntry> {
        if let Some(tx) = self.runtime_tx.clone() {
            let key = TaskOutputEntriesCacheKey::projected(
                run,
                expanded_steps,
                self.task_dashboard_projection.published_generation(),
            );
            let previous = self.task_output_entries_cache.get(&tab_id);
            if let Some(cache) = previous
                && cache.key == key
            {
                return cache.entries.clone();
            }
            let entries = previous
                .filter(|cache| cache.key.same_task(&key))
                .map(|cache| cache.entries.clone())
                .unwrap_or_default();
            self.task_output_entries_cache.insert(
                tab_id,
                TaskOutputEntriesCache {
                    key: key.clone(),
                    entries: entries.clone(),
                },
            );
            let run = run.clone();
            let expanded = expanded_steps.clone();
            preview_layout::spawn_blocking(move || {
                let entries = task_output_entries(&run, &expanded);
                let _ = tx.send(TuiMessage::ArtifactEntries(
                    tab_id,
                    Box::new(TaskOutputEntriesCache { key, entries }),
                ));
            });
            return entries;
        }
        let key = task_output_entries_cache_key(run, expanded_steps);
        if let Some(cache) = self.task_output_entries_cache.get(&tab_id)
            && cache.key == key
        {
            return cache.entries.clone();
        }
        let entries = task_output_entries(run, expanded_steps);
        self.task_output_entries_cache.insert(
            tab_id,
            TaskOutputEntriesCache {
                key,
                entries: entries.clone(),
            },
        );
        entries
    }

    pub(super) fn publish_transcript(
        &mut self,
        request: Uuid,
        tab: u64,
        path: Utf8PathBuf,
        result: Result<ArtifactPreviewSource, String>,
    ) {
        let Some(view) = self
            .task_artifact_views
            .get_mut(&tab)
            .and_then(|views| views.get_mut(&path))
        else {
            return;
        };
        if view.request != Some(request) {
            return;
        }
        view.request = None;
        if view.requested.map(|(_, folds)| folds) != Some(view.folds.signature()) {
            return;
        }
        match result {
            Ok(mut source) => {
                if let Some(mut translated) = source.translated.take() {
                    translated.movement = std::mem::take(&mut view.folds.movement);
                    view.folds = *translated;
                    view.live_suffix = None;
                    view.requested = view
                        .requested
                        .map(|(generation, _)| (generation, view.folds.signature()));
                }
                let initial = !view.loaded;
                if !initial
                    && view
                        .source
                        .as_ref()
                        .is_some_and(|old| old.same_preview(&source))
                {
                    return;
                }
                self.task_transcript_replay_cache.remove(&tab);
                view.loaded = true;
                view.revision += 1;
                if !initial && !view.indexed_workflow() {
                    view.navigation = Default::default();
                }
                let large = source.needs_layout_worker();
                view.source = Some(source.into());
                if view.folds.workflow && !view.indexed_workflow() && view.folds.movement.pending()
                {
                    // Home or End can arrive before the initial read identifies
                    // a non-indexed artifact. Keep subsequent relative inputs.
                    view.folds.movement.delta = view
                        .folds
                        .movement
                        .delta
                        .saturating_add(view.navigation.delta);
                    view.navigation = std::mem::take(&mut view.folds.movement);
                }
                if !large {
                    self.task_artifact_preview_cache.remove(&tab);
                }
                let following = view.folds.section.is_none();
                if initial
                    && let Some(MainTabKind::File(file)) =
                        self.tab_mut_by_id(tab).map(|t| &mut t.kind)
                    && file.path == path
                    && file.scroll == 0
                    && following
                {
                    file.scroll = usize::MAX;
                }
            }
            Err(error) => {
                view.requested = None;
                view.retry_after =
                    Some(std::time::Instant::now() + std::time::Duration::from_secs(1));
                let message = format!("{error} (retrying...)");
                if let Some(ArtifactPreviewSource {
                    content: TranscriptAwareContent::Semantic(source),
                    ..
                }) = view.source.as_mut().and_then(std::sync::Arc::get_mut)
                {
                    source.warning = Some(message);
                } else if !view.loaded {
                    view.source = Some(ArtifactPreviewSource::notice(message).into());
                }
                if !view.loaded
                    || view
                        .source
                        .as_ref()
                        .is_some_and(|s| !s.needs_layout_worker())
                {
                    self.task_artifact_preview_cache.remove(&tab);
                }
                self.error_message = Some(error);
            }
        }
    }

    pub(in crate::tui) fn task_artifact_preview(
        &mut self,
        tab_id: u64,
        path: &Utf8Path,
        area: Rect,
    ) -> &TaskArtifactPreviewCache {
        let markdown_options = TuiApp::markdown_preview_options_for_area(area, self.icon_mode);
        let workflow_fix_report = self
            .fix_report_origin(path)
            .is_some_and(|o| o.item.is_none());
        let mut default_folds = TranscriptFoldState::default();
        let file_tab = self.tabs.iter().any(|tab|tab.id==tab_id && matches!(&tab.kind,MainTabKind::File(file) if file.transcript_max_scroll.is_some()));
        let workflow = artifact_name_is_transcript(path.as_str())
            && self.tabs.iter().any(|t| {
                t.id == tab_id
                    && matches!(t.kind, MainTabKind::Task(_) | MainTabKind::ActiveTask(_))
            });
        let background = self.runtime_tx.is_some();
        let generation = self.task_dashboard_projection.published_generation();
        let mut revision = 0;
        let mut snapshot = None;
        let fold_state = if background {
            let view = self
                .task_artifact_views
                .entry(tab_id)
                .or_default()
                .entry(path.to_owned())
                .or_default();
            view.folds.workflow = workflow;
            let key = (generation, view.folds.signature());
            if view.request.is_none()
                && view
                    .retry_after
                    .is_none_or(|deadline| std::time::Instant::now() >= deadline)
                && view.requested != Some(key)
                && let Some(tx) = self.runtime_tx.clone()
            {
                let request = Uuid::new_v4();
                view.request = Some(request);
                view.retry_after = None;
                view.requested = Some(key);
                let path = path.to_owned();
                let folds = view.folds.clone();
                let suffix = view.live_suffix.clone();
                let record = self
                    .interactive_sessions
                    .iter()
                    .find(|r| file_tab && r.transcript_path.as_ref() == Some(&path))
                    .cloned();
                preview_layout::spawn_blocking(move || {
                    let result = ArtifactPreviewSource::load(&path, &folds, record.as_ref())
                        .and_then(|mut source| {
                            if let Some((start, live)) = suffix
                                && let TranscriptAwareContent::Semantic(saved) = &source.content
                            {
                                let (events, offsets) = saved.saved_records();
                                let translated = folds.into_saved(&live, start, events, offsets);
                                source = ArtifactPreviewSource::load(&path, &translated, None)?;
                                source.translated = Some(Box::new(translated));
                            }
                            if let Some(record) = record {
                                source.project_session(&record);
                            }
                            Ok(source)
                        });
                    let _ = tx.send(TuiMessage::TranscriptLoaded(
                        request,
                        tab_id,
                        path,
                        Box::new(result),
                    ));
                });
            }
            revision = view.revision;
            snapshot = Some(
                view.source
                    .get_or_insert_with(|| {
                        ArtifactPreviewSource::notice("Loading transcript...".into()).into()
                    })
                    .clone(),
            );
            &mut view.folds
        } else {
            self.task_artifact_views
                .get_mut(&tab_id)
                .and_then(|views| views.get_mut(path))
                .map_or(&mut default_folds, |view| &mut view.folds)
        };
        let animation_frame = tui_running_status_frame();
        let cached_has_running_commands = self
            .task_artifact_preview_cache
            .get(&tab_id)
            .is_some_and(|cache| cache.has_running_commands);
        let session = self
            .tabs
            .iter()
            .find(|tab| tab.id == tab_id)
            .and_then(|tab| match &tab.kind {
                MainTabKind::File(file) if file.path == path => file.session_preview.as_deref(),
                _ => None,
            });
        let session = snapshot.as_deref().or(session);
        use image_history::display::Scope;
        let scope = if file_tab {
            self.interactive_sessions
                .iter()
                .find(|r| r.transcript_path.as_deref() == Some(path))
                .map(|r| Scope::Session(r.id, r.ask.as_ref().map(|a| a.key)))
        } else if path.starts_with(tasks_root(&self.state_dir)) {
            Some(Scope::Artifact(path.to_owned()))
        } else {
            None
        };
        let file = if session.is_some() {
            FileSignature::Session(if background { revision } else { generation })
        } else if background {
            FileSignature::Metadata {
                len: snapshot.as_ref().map_or(0, |source| source.total_size),
                modified: None,
            }
        } else {
            file_signature(path)
        };
        let key = TaskArtifactPreviewCacheKey {
            workflow_fix_report,
            workflow_output: matches!(scope, Some(Scope::Artifact(_))),
            direct_offsets: scope
                .as_ref()
                .map(|s| self.images.direct_offsets(s))
                .unwrap_or_default(),
            path: path.to_path_buf(),
            file,
            palette: self.palette,
            icon_mode: self.icon_mode,
            markdown_options,
            transcript_fold_signature: fold_state.signature(),
            preview_width: area.width,
            terminal_size: snapshot
                .as_ref()
                .filter(|source| source.replay.is_some())
                .map(|_| task_terminal_size_for_content_area(area)),
            animation_frame: cached_has_running_commands.then_some(animation_frame),
        };
        if let Some(cache) = self.task_artifact_preview_cache.get_mut(&tab_id)
            && cache.has_running_commands
            && cache.key.animation_frame != Some(animation_frame)
            && cache.key.icon_mode == self.icon_mode
        {
            animate_headers(
                &mut cache.text,
                &cache.semantic_header_lines,
                self.icon_mode,
                animation_frame,
            );
            cache.key.animation_frame = Some(animation_frame);
        }
        let cache_valid = self
            .task_artifact_preview_cache
            .get(&tab_id)
            .is_some_and(|cache| cache.key == key);
        let large = snapshot.as_ref().is_some_and(|s| s.needs_layout_worker());
        if !large && let Some(job) = self.artifact_jobs.get_mut(&tab_id) {
            job.use_cached();
            if !job.busy() {
                self.artifact_jobs.remove(&tab_id);
            }
        }
        if !cache_valid {
            let previous = self
                .task_artifact_preview_cache
                .get(&tab_id)
                .filter(|cache| cache.key.path == path)
                .map_or(&[][..], |cache| cache.semantic_header_lines.as_slice());
            if large {
                let mut folds = fold_state.clone();
                let previous = previous.to_vec();
                let work_key = key.clone();
                let job = self.artifact_jobs.entry(tab_id).or_default();
                let request_key = TaskArtifactPreviewCacheKey {
                    animation_frame: None,
                    ..key.clone()
                };
                if let Some((cache, folds)) = job.request(request_key, move || {
                    let cache = prepare_artifact(
                        work_key,
                        snapshot.as_deref(),
                        &mut folds,
                        animation_frame,
                        &previous,
                    );
                    (cache, folds)
                }) {
                    *fold_state = folds;
                    self.task_artifact_preview_cache.insert(tab_id, cache);
                } else {
                    if job.failed {
                        self.error_message = Some("Preview layout failed".into());
                    }
                    if self
                        .task_artifact_preview_cache
                        .get(&tab_id)
                        .is_none_or(|cache| {
                            cache.key.path != path
                                || matches!(cache.key.file, FileSignature::Session(0))
                        })
                    {
                        let notice = ArtifactPreviewSource::notice(
                            if job.failed {
                                "Preview layout failed"
                            } else {
                                "Loading preview..."
                            }
                            .into(),
                        );
                        let key = TaskArtifactPreviewCacheKey {
                            file: FileSignature::Session(0),
                            ..key
                        };
                        self.task_artifact_preview_cache.insert(
                            tab_id,
                            prepare_artifact(key, Some(&notice), fold_state, animation_frame, &[]),
                        );
                    }
                }
            } else {
                let cache = prepare_artifact(key, session, fold_state, animation_frame, previous);
                self.task_artifact_preview_cache.insert(tab_id, cache);
            }
        } else if large
            && let Some(job) = self.artifact_jobs.get_mut(&tab_id)
            && (job.loading || job.failed)
        {
            job.use_cached();
        }
        let cache = self
            .task_artifact_preview_cache
            .get_mut(&tab_id)
            .expect("artifact preview cache was populated");
        if !cache.positions.images.empty()
            && (cache.images.fresh() || !cache.images.current(&self.images, area))
            && let Some(scope) = scope
        {
            cache.positions.images.revision = revision;
            let next = self.images.project(
                &cache.positions.images,
                scope,
                area,
                cache.images.unmap(cache.line_count),
            );
            cache.images.replace(
                next,
                &mut cache.text,
                &mut cache.positions,
                &mut cache.semantic_header_lines,
                &mut cache.call_rows,
                &mut cache.links,
            );
            cache.line_count = cache.text.lines.len();
            if artifact_name_is_transcript(path.as_str()) {
                cache.suffix_signatures = transcript_suffix_signatures(&cache.text);
            }
        }
        cache
    }

    pub(super) fn request_step_history(&mut self, task_key: TaskKey, folds: TranscriptFoldState) {
        let Some(tx) = self.runtime_tx.clone() else {
            return;
        };
        let Some(active) = self.active_tasks.get_mut(&task_key) else {
            return;
        };
        if active.detached {
            return;
        }
        let live = &mut active.semantic_transcript;
        if live.request.is_some() {
            live.queued_history = Some(folds);
            return;
        }
        let boundary = live.boundary;
        if boundary == 0 {
            return;
        }
        let Some(path) = live.transcript_path().map(Utf8Path::to_owned) else {
            return;
        };
        let request = Uuid::new_v4();
        live.retry_history = None;
        live.request = Some(request);
        std::thread::spawn(move || {
            let result = read_step_history(&path, boundary, &folds);
            let _ = tx.send(TuiMessage::StepHistory(
                boundary,
                request,
                task_key,
                Box::new(result),
            ));
        });
    }

    fn active_semantic_transcript_cache(
        &mut self,
        task_key: TaskKey,
        tab_id: u64,
        viewport_width: u16,
    ) -> Option<&LiveSemanticTranscriptRenderCache> {
        let markdown_options = TuiApp::markdown_preview_options_for_area(
            Rect::new(0, 0, viewport_width, 0),
            self.icon_mode,
        );
        let live = &self.active_tasks.get(&task_key)?.semantic_transcript;
        let overflow = live.overflow();
        let start = live.live_event_start();
        let marker = usize::from(overflow.dropped_bytes > 0 || overflow.dropped_events > 0);
        if let Some(state) = self.transcript_fold_states.get_mut(&tab_id)
            && live.history.is_none()
        {
            let previous = live
                .render_cache()
                .map_or(&[][..], |cache| cache.header_lines.as_slice());
            state.retain_from(start, previous);
        }
        let mut fold_state = self
            .transcript_fold_states
            .get(&tab_id)
            .cloned()
            .unwrap_or_default();
        let active = self.active_tasks.get_mut(&task_key)?;
        if active.semantic_transcript.is_empty() {
            return None;
        }
        let animation_frame = tui_running_status_frame();
        let cached_has_running_commands = active
            .semantic_transcript
            .render_cache()
            .is_some_and(|cache| cache.has_running_commands);
        let key = LiveSemanticTranscriptRenderCacheKey {
            direct_offsets: active
                .task_id
                .zip(active.semantic_transcript.step_id.clone())
                .map(|(task, step)| {
                    self.images
                        .direct_offsets(&image_history::display::Scope::Step(task, step, None))
                })
                .unwrap_or_default(),
            version: active.semantic_transcript.version(),
            fold_signature: fold_state.signature(),
            palette: self.palette,
            viewport_width,
            icon_mode: self.icon_mode,
            animation_frame: cached_has_running_commands.then_some(animation_frame),
        };
        if let Some(cache) = active.semantic_transcript.render_cache.as_mut()
            && cache.has_running_commands
            && cache.key.animation_frame != Some(animation_frame)
            && cache.key.icon_mode == self.icon_mode
        {
            crate::tui::transcript::animate_headers(
                &mut cache.text,
                &cache.header_lines,
                self.icon_mode,
                animation_frame,
            );
            cache.key.animation_frame = Some(animation_frame);
        }
        if !active.semantic_transcript.render_cache_matches(&key) {
            let live = &active.semantic_transcript;
            if let Some(window) = live.history.as_ref().and_then(|h| h.window.as_ref()) {
                fold_state.workflow = true;
                fold_state.groups.clone_from(&window.groups);
            }
            let joined;
            let events = if let Some(history) = &live.history
                && history.window.as_ref().is_some_and(|w| w.next.is_some())
            {
                &history.events[..]
            } else if let Some(history) = &live.history {
                joined = [history.events.as_slice(), live.events()].concat();
                &joined[..]
            } else {
                live.events()
            };
            let mut rendered = render_semantic_at(
                events,
                &fold_state,
                self.palette,
                SemanticTranscriptRenderOptions {
                    preceding_prompt: None,
                    direct_offsets: Some(&key.direct_offsets),
                    harness: None,
                    viewport_width: Some(usize::from(viewport_width)),
                    copy_markdown: false,
                    agent_markdown: Some(markdown_options),
                    icon_mode: self.icon_mode,
                    animation_frame,
                },
                |i| {
                    if let Some(history) = &live.history {
                        if let Some(offset) = history.event_offsets.get(i) {
                            return *offset;
                        }
                        start + (i - history.events.len()).saturating_sub(marker)
                    } else {
                        start + i.saturating_sub(marker)
                    }
                },
            );
            let key = LiveSemanticTranscriptRenderCacheKey {
                animation_frame: rendered.has_running_commands.then_some(animation_frame),
                ..key
            };
            let mut links = document_links(&rendered.documents);
            let (text, header_lines) = wrap_calls(
                &rendered.text,
                &rendered.header_lines,
                &rendered.messages,
                viewport_width,
                &mut rendered.call_lines,
                &mut links,
                &mut rendered.positions,
            );
            let rebuild_count = active.semantic_transcript.next_render_cache_rebuild_count();
            active
                .semantic_transcript
                .update_render_cache(LiveSemanticTranscriptRenderCache {
                    images: Default::default(),
                    links,
                    positions: rendered.positions,
                    call_rows: rendered.call_lines,
                    key,
                    line_count: text.lines.len().max(1),
                    text,
                    header_lines,
                    rebuild_count,
                    has_running_commands: rendered.has_running_commands,
                });
        }
        active.semantic_transcript.render_cache()
    }

    fn active_semantic_transcript_context_for_tab(
        &self,
        tab_id: u64,
    ) -> Option<(TaskKey, usize, bool)> {
        let tab = self.tab_by_id(tab_id)?;
        let (task_key, scroll, follow_tail) = match &tab.kind {
            MainTabKind::ActiveTask(run) => {
                (run.task_key?, run.output.transcript_scroll, run.follow_tail)
            }
            _ => return None,
        };
        self.active_tasks
            .get(&task_key)
            .is_some_and(|active| {
                !active.semantic_transcript.is_empty()
                    || active.semantic_transcript.request.is_some()
            })
            .then_some((task_key, scroll, follow_tail))
    }

    fn active_semantic_transcript_viewport(
        &mut self,
        task_key: TaskKey,
        tab_id: u64,
        transcript_scroll: usize,
        follow_tail: bool,
        viewport_height: u16,
        viewport_width: u16,
    ) -> Option<ActiveSemanticTranscriptViewport> {
        self.active_semantic_transcript_cache(task_key, tab_id, viewport_width)?;
        let active = self.active_tasks.get_mut(&task_key)?;
        let live = &mut active.semantic_transcript;
        let scope = active
            .task_id
            .zip(live.step_id.clone())
            .map(|(task, step)| image_history::display::Scope::Step(task, step, None));
        let cache = live.render_cache.as_mut()?;
        let area = Rect::new(0, 0, viewport_width, viewport_height);
        if !cache.positions.images.empty()
            && (cache.images.fresh() || !cache.images.current(&self.images, area))
            && let Some(scope) = scope
        {
            cache.positions.images.live = true;
            let next = self.images.project(
                &cache.positions.images,
                scope,
                area,
                cache.images.unmap(cache.line_count),
            );
            cache.images.replace(
                next,
                &mut cache.text,
                &mut cache.positions,
                &mut cache.header_lines,
                &mut cache.call_rows,
                &mut cache.links,
            );
            cache.line_count = cache.text.lines.len();
        }
        let max_scroll = cache
            .line_count
            .saturating_sub(usize::from(viewport_height).max(1));
        let version = cache.key.version;
        let live = &self.active_tasks.get(&task_key)?.semantic_transcript;
        if live.request.is_none()
            && live.retry_history.is_none()
            && let Some(cache) = live.render_cache()
            && let Some(state) = self.transcript_fold_states.get_mut(&tab_id)
            && let Some(top) = state.page_top(
                &cache.header_lines,
                &cache.call_rows,
                viewport_height.into(),
            )
        {
            state.anchor = None;
            state.paused_top = Some(top);
        }
        let mut follow_tail = follow_tail;
        if let Some(history) = &live.history
            && let Some(window) = &history.window
            && let Some(cache) = live.render_cache()
        {
            let state = self.transcript_fold_states.entry(tab_id).or_default();
            let old = (state.section, state.overlap);
            let current = (!follow_tail).then(|| {
                state
                    .paused_top
                    .unwrap_or_else(|| max_scroll.saturating_sub(transcript_scroll))
            });
            let loading = live.request.is_some() || live.retry_history.is_some();
            state.paused_top = state.position_workflow(
                window,
                &cache.positions,
                DetailPages {
                    headers: &cache.header_lines,
                    calls: &cache.call_rows,
                    counts: &history.page_counts,
                    height: usize::from(viewport_height).max(1),
                },
                current,
                max_scroll,
                loading,
            );
            follow_tail = state.paused_top.is_none();
            if (state.section, state.overlap) != old || (!loading && state.page_jump.is_some()) {
                let folds = state.clone();
                self.request_step_history(task_key, folds);
            }
        } else if live.request.is_none()
            && let Some(state) = self.transcript_fold_states.get_mut(&tab_id)
            && state.movement.pending()
        {
            // A read requested before we knew the format can recover a
            // non-indexed history. Its resident rows are the whole document.
            let start = if follow_tail {
                usize::MAX
            } else {
                state
                    .paused_top
                    .unwrap_or_else(|| max_scroll.saturating_sub(transcript_scroll))
            };
            let top = state.movement.apply_transcript(start, max_scroll);
            follow_tail = top >= max_scroll;
            state.paused_top = (!follow_tail).then_some(top);
        }
        let top = self
            .transcript_fold_states
            .get(&tab_id)
            .and_then(|s| s.paused_top);
        let desired_top = if follow_tail {
            max_scroll
        } else {
            top.unwrap_or_else(|| max_scroll.saturating_sub(transcript_scroll))
        };
        let scroll = desired_top.min(max_scroll);
        let state = self.transcript_fold_states.entry(tab_id).or_default();
        state.paused_top = (!follow_tail).then_some(desired_top);
        let cache = self
            .active_tasks
            .get(&task_key)?
            .semantic_transcript
            .render_cache()?;
        let new_output = state.new_output(
            version,
            !follow_tail,
            cache
                .text
                .lines
                .iter()
                .skip(scroll + usize::from(viewport_height))
                .map(|line| line.spans.as_slice()),
        );
        if let Some(MainTabKind::ActiveTask(run)) = self.tab_mut_by_id(tab_id).map(|t| &mut t.kind)
        {
            run.follow_tail = follow_tail;
            run.output.transcript_scroll = max_scroll.saturating_sub(scroll);
        }
        let cache = self
            .active_tasks
            .get(&task_key)?
            .semantic_transcript
            .render_cache()?;
        let mut text = artifact_preview_viewport_text(&cache.text, scroll, viewport_height);
        let mut header_lines = cache.header_lines.clone();
        pin_call_header(
            &mut text,
            &mut header_lines,
            &cache.text,
            &cache.header_lines,
            &cache.call_rows,
            scroll,
        );
        Some(ActiveSemanticTranscriptViewport {
            new_output,
            text,
            scroll,
            header_lines,
        })
    }

    fn active_semantic_transcript_scroll_for_tab(
        &mut self,
        tab_id: u64,
        viewport_width: u16,
    ) -> Option<usize> {
        let (task_key, scroll, follow_tail) =
            self.active_semantic_transcript_context_for_tab(tab_id)?;
        let viewport_height = self.task_transcript_viewport_height(tab_id).max(1);
        let cache = self.active_semantic_transcript_cache(task_key, tab_id, viewport_width)?;
        let max_scroll = cache.line_count.saturating_sub(viewport_height);
        if !follow_tail
            && let Some(paused_top) = self
                .transcript_fold_states
                .get(&tab_id)
                .and_then(|state| state.paused_top)
        {
            return Some(paused_top.min(max_scroll));
        }
        Some(live_tail_relative_scroll_to_top(
            scroll,
            follow_tail,
            max_scroll,
        ))
    }

    pub(super) fn save_live_transcript_view(&mut self, task_key: TaskKey) {
        let Some(active) = self.active_tasks.get(&task_key) else {
            return;
        };
        let live = &active.semantic_transcript;
        let Some(tab_id) = active.tab_id else { return };
        let Some(state) = self.transcript_fold_states.remove(&tab_id) else {
            return;
        };
        let Some(path) = live.transcript_path() else {
            return;
        };
        if state.selected.is_none() && state.paused_top.is_none() {
            return;
        }
        let start = live.live_event_start();
        if self.runtime_tx.is_some() || (live.history.is_some() && live.events().is_empty()) {
            self.task_artifact_views.entry(tab_id).or_default().insert(
                path.to_owned(),
                TaskArtifactView {
                    live_suffix: (!live.events().is_empty()).then(|| (start, live.events().into())),
                    scroll: state.paused_top,
                    folds: state,
                    ..Default::default()
                },
            );
            return;
        }
        let Ok(ArtifactPreviewSource {
            content: TranscriptAwareContent::Semantic(saved),
            ..
        }) = read_artifact_preview_source(path, FILE_SIZE_LIMIT)
        else {
            return;
        };
        let scroll = state.paused_top;
        let folds = state.into_saved(live.events(), start, &saved.events, &saved.event_offsets);
        self.task_artifact_views.entry(tab_id).or_default().insert(
            path.to_owned(),
            TaskArtifactView {
                scroll,
                folds,
                ..Default::default()
            },
        );
    }

    pub(in crate::tui) fn clear_task_output_caches_for_tab(&mut self, tab_id: u64) {
        self.task_output_entries_cache.remove(&tab_id);
        self.task_artifact_preview_cache.remove(&tab_id);
        self.artifact_jobs.remove(&tab_id);
        self.task_artifact_views.remove(&tab_id);
    }

    #[allow(clippy::too_many_arguments)]
    fn render_task_output_browser(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        pane_id: u64,
        tab_id: u64,
        run: Option<&RecentTask>,
        active_task_key: Option<TaskKey>,
        steering_task_key: Option<TaskKey>,
        entries: &[TaskOutputEntry],
        selected_output: usize,
        output_focus: TaskOutputFocus,
        transcript_scroll: usize,
        content_scroll: usize,
        follow_tail: bool,
        pane_focused: bool,
    ) {
        if area.width == 0 || area.height == 0 {
            return;
        }
        let selected = selected_output.min(entries.len().saturating_sub(1));
        let (area, notice) = self.task_output_notice(area, run, entries.get(selected));
        if let Some((text, notice_area)) = notice {
            frame.render_widget(Paragraph::new(text).wrap(Wrap { trim: false }), notice_area);
        }
        let compact = task_output_split_layout(area).is_none();
        let show_list = !compact || output_focus == TaskOutputFocus::List;
        let (list_area, content_area) =
            if let Some((list, content)) = task_output_split_layout(area) {
                (Some(list), Some(content))
            } else if show_list {
                (Some(area), None)
            } else {
                (None, Some(area))
            };

        if let Some(list_area) = list_area {
            self.render_task_output_list(
                frame,
                list_area,
                pane_id,
                tab_id,
                entries,
                selected,
                pane_focused && output_focus == TaskOutputFocus::List,
            );
        }
        if let Some(content_area) = content_area {
            self.render_task_output_content(
                frame,
                content_area,
                tab_id,
                run,
                active_task_key,
                steering_task_key,
                entries.get(selected),
                transcript_scroll,
                content_scroll,
                follow_tail,
                pane_focused && output_focus == TaskOutputFocus::Content,
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn render_task_output_list(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        pane_id: u64,
        tab_id: u64,
        entries: &[TaskOutputEntry],
        selected: usize,
        focused: bool,
    ) {
        let folder_enabled = self.task_output_folder_target_for_tab(tab_id).is_some();
        let items = entries
            .iter()
            .map(|entry| {
                ListItem::new(Line::from(Span::styled(
                    entry.label(self.icon_mode),
                    self.palette.text_style(),
                )))
            })
            .collect::<Vec<_>>();
        let mut state = ListState::default();
        if !items.is_empty() {
            state.select(Some(selected));
        }
        frame.render_stateful_widget(
            List::new(if items.is_empty() {
                vec![ListItem::new("No artifacts")]
            } else {
                items
            })
            .block(focused_panel_block("Artifacts", focused, self.palette))
            .highlight_style(self.palette.selection_style()),
            area,
            &mut state,
        );
        self.push_task_output_entry_hits(area, pane_id, tab_id, state.offset()..entries.len());
        let _ = self.push_task_output_header_action_hit(
            frame,
            area,
            tab_id,
            TaskOutputHeaderActionRender {
                action: TaskOutputAction::OpenArtifactsFolder,
                icon: artifacts_folder_icon(self.icon_mode),
                right_gutter: TASK_OUTPUT_HEADER_ACTION_RIGHT_GUTTER,
                enabled: folder_enabled,
            },
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn render_task_output_content(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        tab_id: u64,
        run: Option<&RecentTask>,
        active_task_key: Option<TaskKey>,
        steering_task_key: Option<TaskKey>,
        entry: Option<&TaskOutputEntry>,
        transcript_scroll: usize,
        content_scroll: usize,
        follow_tail: bool,
        focused: bool,
    ) {
        let title = entry
            .map(TaskOutputEntry::title)
            .unwrap_or_else(|| "Task content".to_owned());
        let title_width = display_width(&title);
        let block = focused_panel_block(title, focused, self.palette);
        let inner = inner_panel_rect(area);
        frame.render_widget(block, area);
        let copy_enabled = self.task_artifact_file_copy_available(tab_id);
        let copy_hit = self.push_task_output_header_action_hit(
            frame,
            area,
            tab_id,
            TaskOutputHeaderActionRender {
                action: TaskOutputAction::CopySelectedArtifactFile,
                icon: copy_icon(self.icon_mode),
                right_gutter: TASK_OUTPUT_CONTENT_COPY_ACTION_RIGHT_GUTTER,
                enabled: copy_enabled,
            },
        );
        let can_continue = run
            .and_then(|r| {
                Self::output_ask_execution(
                    r,
                    entry,
                    self.runtime_tx.is_some().then(|| {
                        self.task_output_entries_cache
                            .get(&tab_id)
                            .map_or(&[][..], |c| c.entries.as_slice())
                    }),
                )
            })
            .is_some();
        let path = match entry {
            Some(
                TaskOutputEntry::File { path, .. }
                | TaskOutputEntry::LiveTranscript {
                    path: Some(path), ..
                },
            ) => Some(path),
            _ => None,
        };
        let transcript_usage = run.zip(path).and_then(|(run, path)| {
            self.dashboard_task_projections
                .get(&run.metadata.id)
                .and_then(|p| p.transcripts.get(path))
                .cloned()
        });
        let candidates = run
            .zip(entry)
            .and_then(|(run, entry)| {
                let execution = transcript_header_execution(run, entry)?;
                Some(model_execution::transcript_header_candidates(
                    &run.metadata,
                    execution,
                    self.icon_mode,
                ))
            })
            .unwrap_or_default();
        let (usage_text, preselected_model) = select_task_output_header_usage_and_model(
            area.width,
            title_width,
            can_continue,
            transcript_usage.as_ref(),
            &candidates,
        );
        let mut gutter = TASK_OUTPUT_CONTENT_COPY_ACTION_RIGHT_GUTTER + 4;
        let mut right_start = copy_hit.map_or_else(|| area.right().saturating_sub(1), |hit| hit.x);
        if let Some(text) = usage_text {
            let width = display_width(&text) as u16;
            let rect = Rect::new(area.right() - gutter - width, area.y, width, 1);
            frame.render_widget(
                Paragraph::new(Span::styled(text, self.palette.muted_style())),
                rect,
            );
            right_start = right_start.min(rect.x);
            gutter += width + 2;
        }
        if can_continue
            && let Some(hit) = self.push_task_output_header_action_hit(
                frame,
                area,
                tab_id,
                TaskOutputHeaderActionRender {
                    action: TaskOutputAction::Continue,
                    icon: "Continue",
                    right_gutter: gutter,
                    enabled: true,
                },
            )
        {
            right_start = right_start.min(hit.x);
        }
        let left_end = area
            .x
            .saturating_add(1)
            .saturating_add(title_width.min(usize::from(u16::MAX)) as u16)
            .min(area.right().saturating_sub(1));
        let gap = usize::from(right_start.saturating_sub(left_end));
        let max_text_width = gap.saturating_sub(TASK_OUTPUT_MODEL_HEADER_BORDER_OVERHEAD);
        let selected_model = preselected_model
            .filter(|text| display_width(text) <= max_text_width)
            .or_else(|| fit_centered_model_header(&candidates, max_text_width, self.icon_mode));
        if let Some(text) = selected_model {
            let padded = format!(" {text} ");
            let padded_width = display_width(&padded);
            if gap >= padded_width {
                let x = left_end.saturating_add(((gap - padded_width) / 2) as u16);
                frame.render_widget(
                    Paragraph::new(Span::styled(padded, self.palette.muted_style())),
                    Rect::new(x, area.y, padded_width as u16, 1),
                );
            }
        }
        let mut inner = inner;
        self.render_workflow_steering(
            frame,
            tab_id,
            area,
            &mut inner,
            steering_task_key,
            entry,
            run.map(|r| r.metadata.id),
        );
        self.push_task_output_content_hit(inner, tab_id);
        let Some(entry) = entry else {
            if let Some(run) = run
                && let Some(subtasks) = subtask_detail_lines(self, run)
            {
                let mut lines = vec![Line::from("Subtasks")];
                lines.extend(subtasks);
                frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
                return;
            }
            frame.render_widget(Paragraph::new("Task metadata is not available yet."), inner);
            return;
        };
        match (entry, active_task_key) {
            (TaskOutputEntry::History, _) => {
                let Some(run) = run else { return };
                let usage = self.execution_usage_map(run.metadata.id);
                let doc = HistoryDocument::new(run, self.icon_mode, inner.width, &usage);
                if doc.attempts.is_empty() || inner.is_empty() {
                    return;
                }
                let Some(view) = self.output_view_mut(tab_id) else {
                    return;
                };
                // Only manual scrolling changes selection. Keep the source anchor
                // across reflow, even if a larger viewport clamps the visible top.
                let restored = view.history.and_then(|pos| doc.restore(pos));
                let (index, scroll) = restored.unwrap_or_default();
                let mut inner = inner;
                if inner.height > 1 {
                    frame.render_widget(&doc.header, Rect::new(inner.x, inner.y, inner.width, 1));
                    inner.y += 1;
                    inner.height -= 1;
                }
                let height = inner.height as usize;
                let start = scroll.min(doc.lines.len().saturating_sub(height));
                if restored.is_none() {
                    view.history = Some(doc.position(index, start, height));
                }
                let selected = doc.attempts[index].sequence;
                view.content_scroll = start;
                let pane = self.pane_tree.pane_for_tab(tab_id);
                let rows = doc.lines.into_iter().enumerate().skip(start);
                for (y, (i, row)) in (inner.y..inner.bottom()).zip(rows) {
                    let area = Rect::new(inner.x, y, inner.width, 1);
                    let mut line = row;
                    if let Some(attempt) = doc.attempts.iter().find(|a| a.rows.contains(&i)) {
                        if attempt.sequence == selected {
                            line = line.style(self.palette.selection_style());
                        }
                        if let Some(pane_id) = pane {
                            self.layout.main_content_hits.push(MainContentHit {
                                pane_id,
                                tab_id,
                                scope: TaskDetailHitScope::Tab,
                                area,
                                kind: MainContentHitKind::HistoryHeading(attempt.sequence),
                            });
                        }
                    }
                    frame.render_widget(line, area);
                }
            }
            (TaskOutputEntry::Folder { label, key, .. }, _) => {
                let text = folder_preview(self, run, key, label, inner.width);
                let render_scroll =
                    content_scroll.min(text.lines.len().saturating_sub(inner.height as usize));
                frame.render_widget(
                    artifact_preview_viewport_text(&text, render_scroll, inner.height),
                    inner,
                );
            }
            (TaskOutputEntry::LiveTranscript { step_id, .. }, Some(task_key)) => {
                if let Some(part) = self
                    .active_tasks
                    .get(&task_key)
                    .and_then(|active| active.semantic_transcript.history.as_ref())
                    .and_then(|history| history.answer_part)
                {
                    part.render(frame, area, self.palette);
                }
                self.render_active_task_transcript(
                    frame,
                    inner,
                    tab_id,
                    task_key,
                    transcript_scroll,
                    follow_tail,
                    step_id,
                );
            }
            (TaskOutputEntry::File { .. } | TaskOutputEntry::LiveTranscript { .. }, _) => {
                let Some(path) = run.and_then(|run| entry.preview_path(run, active_task_key))
                else {
                    frame.render_widget(
                        Paragraph::new("Task metadata is not available yet."),
                        inner,
                    );
                    return;
                };
                let live = matches!(entry, TaskOutputEntry::LiveTranscript { .. });
                if live && self.runtime_tx.is_none() && !path.is_file() {
                    frame.render_widget(Paragraph::new(ACTIVE_TASK_STARTING_PLACEHOLDER), inner);
                    return;
                }
                if let (
                    Some(run),
                    TaskOutputEntry::File {
                        step_id,
                        path: relative,
                        ..
                    },
                ) = (run, entry)
                    && artifact_name_is_transcript(path.as_str())
                {
                    let auxiliary = relative.split_once('/').and_then(|(directory, name)| {
                        run.metadata
                            .step_executions
                            .iter()
                            .find(|e| e.execution_dir == directory)?
                            .transcripts
                            .iter()
                            .find(|t| t.request.filename() == name)
                    });
                    let interrupted = run.metadata.step(step_id).is_some_and(|step| {
                        matches!(
                            step.status,
                            crate::artifacts::StepStatus::Failed
                                | crate::artifacts::StepStatus::Blocked
                        ) || (step.status == crate::artifacts::StepStatus::Running
                            && matches!(
                                run.metadata.status,
                                TaskStatus::Stopped | TaskStatus::Failed
                            ))
                    });
                    let ended = auxiliary.map_or(interrupted, |t| {
                        t.status != crate::artifacts::TranscriptStatus::Running
                    });
                    self.task_artifact_views
                        .entry(tab_id)
                        .or_default()
                        .entry(path.clone())
                        .or_default()
                        .folds
                        .turn_ended = ended;
                }
                let (terminal_stream, session_zero, preview_line_count) = {
                    let preview = self.task_artifact_preview(tab_id, &path, inner);
                    (
                        preview.terminal_stream,
                        matches!(preview.key.file, FileSignature::Session(0)),
                        preview.line_count,
                    )
                };
                if live && terminal_stream {
                    let scrollback = if follow_tail { 0 } else { transcript_scroll };
                    self.render_task_transcript_replay(frame, inner, tab_id, &path, scrollback);
                    return;
                }
                let layout_pending = self.runtime_tx.is_some()
                    && (self
                        .artifact_jobs
                        .get(&tab_id)
                        .is_some_and(|job| job.loading)
                        || session_zero);
                let max_scroll = preview_line_count.saturating_sub(usize::from(inner.height));
                let mut content_scroll = content_scroll;
                if !layout_pending {
                    if let Some(preview) = self.task_artifact_preview_cache.get(&tab_id)
                        && let Some(view) = self
                            .task_artifact_views
                            .get_mut(&tab_id)
                            .and_then(|v| v.get_mut(&path))
                        && view.request.is_none()
                        && view.retry_after.is_none()
                        && let Some(top) = view.folds.page_top(
                            &preview.semantic_header_lines,
                            &preview.call_rows,
                            inner.height.into(),
                        )
                    {
                        view.folds.anchor = None;
                        if top == 0 || view.scroll.is_some() {
                            view.scroll = Some(top);
                        }
                    }
                    if let Some(preview) = self.task_artifact_preview_cache.get(&tab_id)
                        && let Some(view) = self
                            .task_artifact_views
                            .get_mut(&tab_id)
                            .and_then(|v| v.get_mut(&path))
                        && let Some(ArtifactPreviewSource {
                            content: TranscriptAwareContent::Semantic(source),
                            ..
                        }) = view.source.as_deref()
                        && let Some(window) = &source.window
                    {
                        let old = (view.folds.section, view.folds.overlap);
                        view.folds.movement.delta = view
                            .folds
                            .movement
                            .delta
                            .saturating_add(std::mem::take(&mut view.navigation.delta));
                        let loading = view.request.is_some() || view.retry_after.is_some();
                        view.scroll = view.folds.position_workflow(
                            window,
                            &preview.positions,
                            DetailPages {
                                headers: &preview.semantic_header_lines,
                                calls: &preview.call_rows,
                                counts: &source.page_counts,
                                height: inner.height.into(),
                            },
                            view.scroll,
                            max_scroll,
                            loading,
                        );
                        if (view.folds.section, view.folds.overlap) != old
                            || (!loading && view.folds.page_jump.is_some())
                        {
                            self.task_artifact_preview(tab_id, &path, inner);
                        }
                    }
                    if let Some(view) = self
                        .task_artifact_views
                        .get_mut(&tab_id)
                        .and_then(|v| v.get_mut(&path))
                        && view.loaded
                        && view.navigation.pending()
                    {
                        let start = if artifact_name_is_transcript(path.as_str()) {
                            view.scroll.unwrap_or(max_scroll)
                        } else {
                            content_scroll
                        };
                        content_scroll = view.navigation.apply(start, max_scroll);
                        self.apply_task_output_scroll(
                            tab_id,
                            Some(path.clone()),
                            content_scroll,
                            max_scroll,
                        );
                    }
                }
                let content_scroll = if layout_pending {
                    0
                } else if artifact_name_is_transcript(path.as_str()) {
                    let desired = self
                        .task_artifact_views
                        .get(&tab_id)
                        .and_then(|views| views.get(&path))
                        .and_then(|view| view.scroll);
                    let stored = desired.unwrap_or(max_scroll);
                    if stored != content_scroll {
                        self.set_task_output_content_scroll_for_tab(tab_id, stored);
                    }
                    stored.min(max_scroll)
                } else {
                    content_scroll.min(max_scroll)
                };
                let preview = self.task_artifact_preview_cache.get(&tab_id).unwrap();
                if let Some(part) = preview.answer_part {
                    part.render(frame, area, self.palette);
                }
                let mut text =
                    artifact_preview_viewport_text(&preview.text, content_scroll, inner.height);
                if let Some(run) = run
                    && let TaskOutputEntry::File { step_id, .. }
                    | TaskOutputEntry::LiveTranscript { step_id, .. } = entry
                {
                    let links = &preview.links;
                    let start = links.partition_point(|link| link.row < content_scroll);
                    let end = content_scroll.saturating_add(inner.height.into());
                    self.layout.task_link_hits.extend(
                        links[start..]
                            .iter()
                            .take_while(|link| link.row < end)
                            .filter_map(|link| {
                                link.hit(inner, content_scroll, tab_id, run.metadata.id, step_id)
                            }),
                    );
                }
                let headers = &preview.semantic_header_lines;
                let mut semantic_header_lines =
                    preview.viewport_headers(content_scroll, inner.height);
                pin_call_header(
                    &mut text,
                    &mut semantic_header_lines,
                    &preview.text,
                    headers,
                    &preview.call_rows,
                    content_scroll,
                );
                let version = match preview.key.file {
                    FileSignature::Metadata { len, .. } => len,
                    FileSignature::Session(revision) => revision,
                    _ => 0,
                };
                frame.render_widget(Paragraph::new(text), inner);
                self.images
                    .paint(frame, inner, content_scroll, &preview.images, false);
                if !layout_pending
                    && let Some(view) = self
                        .task_artifact_views
                        .get_mut(&tab_id)
                        .and_then(|v| v.get_mut(&path))
                    && view.folds.cached_new_output(
                        version,
                        view.scroll.is_some(),
                        preview
                            .suffix_signatures
                            .get(content_scroll + usize::from(inner.height)..)
                            .unwrap_or_default(),
                    )
                {
                    self.paint_new_output(
                        frame,
                        inner,
                        tab_id,
                        NewOutputTarget::Artifact(max_scroll),
                    );
                }
                self.push_transcript_fold_hits(
                    inner,
                    tab_id,
                    content_scroll,
                    &semantic_header_lines,
                );
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn render_active_task_transcript(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        tab_id: u64,
        task_key: TaskKey,
        transcript_scroll: usize,
        follow_tail: bool,
        step_id: &str,
    ) {
        let Some(active) = self.active_tasks.get(&task_key) else {
            return;
        };
        if active.phase == ActiveTaskPhase::Queued
            && !self.task_is_starting(active, active.task_id.and_then(|id| self.recent_task(id)))
        {
            let message = if active.pending_limit_risk_confirmation.is_some() {
                "Task is waiting for limit confirmation."
            } else {
                "Task is queued and will start when a slot is available."
            };
            frame.render_widget(Paragraph::new(message).wrap(Wrap { trim: false }), area);
            return;
        }
        if active
            .semantic_transcript
            .retry_history
            .is_some_and(|deadline| std::time::Instant::now() >= deadline)
        {
            let folds = self
                .transcript_fold_states
                .get(&tab_id)
                .cloned()
                .unwrap_or_default();
            self.request_step_history(task_key, folds);
        }
        if let Some(viewport) = self.active_semantic_transcript_viewport(
            task_key,
            tab_id,
            transcript_scroll,
            follow_tail,
            area.height,
            area.width,
        ) {
            if let Some(active) = self.active_tasks.get(&task_key)
                && let Some(id) = active.task_id
                && let Some(cache) = active.semantic_transcript.render_cache()
            {
                self.layout.task_link_hits.extend(
                    cache
                        .links
                        .iter()
                        .filter_map(|link| link.hit(area, viewport.scroll, tab_id, id, step_id)),
                );
            }
            frame.render_widget(Paragraph::new(viewport.text), area);
            if let Some(cache) = self
                .active_tasks
                .get(&task_key)
                .and_then(|a| a.semantic_transcript.render_cache())
            {
                self.images
                    .paint(frame, area, viewport.scroll, &cache.images, false);
            }
            if viewport.new_output {
                self.paint_new_output(frame, area, tab_id, NewOutputTarget::Live);
            }
            self.push_transcript_fold_hits(area, tab_id, viewport.scroll, &viewport.header_lines);
            return;
        }
        if let Some(active) = self.active_tasks.get_mut(&task_key) {
            let terminal_size = task_terminal_size_for_content_area(area);
            active.terminal.resize(terminal_size);
            active.terminal.mark_dirty_if_parser_size_mismatch();
            sync_active_task_terminal_parser(active);
            let scrollback = if follow_tail { 0 } else { transcript_scroll };
            active.terminal.set_scrollback(scrollback);
            if terminal_screen_has_visible_content(active.terminal.screen()) {
                frame.render_widget(PseudoTerminal::new(active.terminal.screen()), area);
            } else {
                frame.render_widget(
                    Paragraph::new(if active.semantic_transcript.request.is_some() {
                        "Loading transcript..."
                    } else if active.semantic_transcript.retry_history.is_some() {
                        "Transcript unavailable (retrying...)"
                    } else {
                        ACTIVE_TASK_STARTING_PLACEHOLDER
                    })
                    .wrap(Wrap { trim: false }),
                    area,
                );
            }
        }
    }

    fn render_task_transcript_replay(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        tab_id: u64,
        path: &Utf8Path,
        scrollback: usize,
    ) {
        if area.width == 0 || area.height == 0 {
            return;
        }
        if self.runtime_tx.is_some() {
            let Some(parser) = self
                .task_artifact_preview_cache
                .get_mut(&tab_id)
                .and_then(|preview| preview.terminal.as_mut())
            else {
                return;
            };
            let screen = parser.screen_mut();
            let mut scrollback = scrollback;
            let mut moved = false;
            if !self
                .artifact_jobs
                .get(&tab_id)
                .is_some_and(|job| job.loading)
                && let Some(view) = self
                    .task_artifact_views
                    .get_mut(&tab_id)
                    .and_then(|v| v.get_mut(path))
                && view.navigation.pending()
            {
                // Navigation counts down from the top, VT100 counts up from the tail.
                screen.set_scrollback(SAVED_TASK_SCROLLBACK_LIMIT);
                let max = screen.scrollback();
                scrollback = max - view.navigation.apply(max.saturating_sub(scrollback), max);
                moved = true;
            }
            screen.set_scrollback(scrollback);
            frame.render_widget(PseudoTerminal::new(screen), area);
            if moved {
                self.set_task_transcript_scroll_by_id(tab_id, scrollback, scrollback == 0);
            }
            return;
        }
        let terminal_size = task_terminal_size_for_content_area(area);
        if let Some(screen) =
            self.task_transcript_replay_screen(tab_id, path, terminal_size, scrollback)
        {
            frame.render_widget(PseudoTerminal::new(screen), area);
        }
    }

    fn task_transcript_replay_screen(
        &mut self,
        tab_id: u64,
        path: &Utf8Path,
        terminal_size: HarnessTerminalSize,
        scrollback: usize,
    ) -> Option<&vt100::Screen> {
        let file_metadata = fs::metadata(path).ok();
        let file_len = file_metadata.as_ref().map_or(0, |metadata| metadata.len());
        let modified = file_metadata
            .as_ref()
            .and_then(|metadata| metadata.modified().ok());
        let animation_frame = tui_running_status_frame();
        let cache_valid = self
            .task_transcript_replay_cache
            .get(&tab_id)
            .is_some_and(|cache| {
                cache.path == path
                    && cache.file_len == file_len
                    && cache.modified == modified
                    && cache.terminal_size == terminal_size
                    && cache.icon_mode == self.icon_mode
                    && (!cache.has_running_commands
                        || cache.animation_frame == Some(animation_frame))
            });
        if !cache_valid {
            let replay = transcript_replay::replay_at_width(
                path,
                self.icon_mode,
                animation_frame,
                usize::from(terminal_size.cols),
            );
            let mut parser = saved_task_parser(terminal_size);
            parser.process(&replay.bytes);
            self.task_transcript_replay_cache.insert(
                tab_id,
                TaskTranscriptReplayCache {
                    path: path.to_owned(),
                    file_len,
                    modified,
                    terminal_size,
                    icon_mode: self.icon_mode,
                    animation_frame: replay.has_running_commands.then_some(animation_frame),
                    has_running_commands: replay.has_running_commands,
                    parser,
                },
            );
        }
        let cache = self.task_transcript_replay_cache.get_mut(&tab_id)?;
        cache
            .parser
            .screen_mut()
            .set_scrollback(scrollback.min(SAVED_TASK_SCROLLBACK_LIMIT));
        Some(cache.parser.screen())
    }

    pub(super) fn active_selected_step(&self) -> usize {
        self.active_detail_state()
            .map_or(0, |(_, selected_step)| selected_step)
    }

    pub(super) fn active_task_terminal_size_for_launch(
        &self,
        tab_id: Option<u64>,
    ) -> HarnessTerminalSize {
        tab_id
            .and_then(|tab_id| {
                self.layout
                    .pane_hits
                    .iter()
                    .find(|hit| hit.tab_id == Some(tab_id))
                    .map(|hit| hit.content)
            })
            .or_else(|| {
                self.layout
                    .pane_hits
                    .iter()
                    .find(|hit| hit.id == self.active_pane_id)
                    .map(|hit| hit.content)
            })
            .or_else(|| {
                self.layout.main_content.and_then(|area| {
                    pane_layouts(&self.pane_tree, area)
                        .into_iter()
                        .find(|layout| layout.id == self.active_pane_id)
                        .map(|layout| layout.content)
                })
            })
            .map(task_output_transcript_content_area)
            .map(task_terminal_size_for_content_area)
            .unwrap_or_default()
    }

    pub(super) fn active_task_metadata(&self) -> Option<&RecentTask> {
        match self.active_detail_state().map(|(task_id, _)| task_id) {
            Some(Some(task_id)) => self.recent_task(task_id),
            Some(None) => None,
            None => self.selected_task_card_metadata(),
        }
    }

    fn selected_task_card_metadata(&self) -> Option<&RecentTask> {
        let selection = match self.active_pane_tab().map(|tab| &tab.kind) {
            Some(MainTabKind::Core(MainView::ArchivedTasks)) => self.archived_task_card,
            _ => self.selected_task_card,
        }?;
        match selection {
            TaskCardSelection::Recent(task_id) => self.recent_task(task_id),
            TaskCardSelection::Active(task_key) => self
                .active_tasks
                .get(&task_key)
                .and_then(|active| active.task_id)
                .and_then(|task_id| self.recent_task(task_id)),
            TaskCardSelection::Session(_) => None,
        }
    }

    fn report_unsupported_task(&mut self, task_id: Uuid) -> bool {
        if self.recent_task(task_id).is_none()
            && let Err(error) = ArtifactStore::open(&self.state_dir, task_id)
            && error.is::<crate::artifacts::UnsupportedRecord>()
        {
            self.error_message = Some(format!("task '{task_id}': {error}"));
            return true;
        }
        false
    }

    pub(super) fn open_task_tab(&mut self, task_id: Uuid) {
        if self.report_unsupported_task(task_id) {
            return;
        }
        if let Some(tab_id) = self.find_tab_in_active_pane(|tab| tab_displays_task(tab, task_id)) {
            self.activate_tab_by_id(tab_id);
            return;
        }
        let tab_id = self.push_tab(MainTabKind::Task(TaskTab::output(task_id)));
        self.select_default_task_output(tab_id);
        self.focus_pane = FocusPane::Main;
    }

    pub(super) fn open_dashboard_task_output_tab(&mut self, task_id: Uuid) -> Option<u64> {
        self.open_dashboard_task_output_tab_inner(task_id)
            .map(|(tab_id, _)| tab_id)
    }

    fn open_dashboard_task_output_tab_inner(&mut self, task_id: Uuid) -> Option<(u64, bool)> {
        if self.report_unsupported_task(task_id) {
            return None;
        }
        if let Some(tab_id) = self
            .tabs
            .iter()
            .find(|tab| tab_displays_task(tab, task_id))
            .map(|tab| tab.id)
        {
            if self.pane_tree.pane_for_tab(tab_id).is_none() {
                self.pane_tree.insert_tab(self.active_pane_id, tab_id, None);
            }
            self.activate_tab_by_id(tab_id);
            return Some((tab_id, true));
        }
        let tab_id = self.push_tab_auto_panel(MainTabKind::Task(TaskTab::output(task_id)));
        self.select_default_task_output(tab_id);
        self.focus_pane = FocusPane::Main;
        Some((tab_id, false))
    }

    pub(super) fn open_dashboard_task_step_output_tab(&mut self, task_id: Uuid, step_id: &str) {
        let sequence = self
            .recent_task(task_id)
            .and_then(|run| run.metadata.latest_step_execution(step_id))
            .map(|execution| execution.sequence);
        self.open_task_execution_output(task_id, sequence);
    }

    pub(super) fn open_task_execution_output(&mut self, task_id: Uuid, sequence: Option<u32>) {
        let Some((tab_id, reused)) = self.open_dashboard_task_output_tab_inner(task_id) else {
            return;
        };
        if let Some(sequence) = sequence {
            // Selection scans the execution directory again. A reused tab may still
            // cache the transcript-only list from before the result was written.
            self.task_output_entries_cache.remove(&tab_id);
            self.expand_execution_and_select_primary_output(tab_id, sequence);
        } else if !reused {
            self.task_output_entries_cache.remove(&tab_id);
            self.select_default_task_output(tab_id);
        }
    }

    pub(super) fn open_active_task_tab(&mut self) {
        let Some(task_key) = self.selected_active_task_key().or_else(|| {
            self.active_tasks
                .iter()
                .next()
                .map(|(task_key, _)| *task_key)
        }) else {
            return;
        };
        let Some(active) = self.active_tasks.get(&task_key) else {
            return;
        };
        if let Some(tab_id) = active.tab_id
            && self.tab_by_id(tab_id).is_some()
        {
            if self.pane_tree.pane_for_tab(tab_id).is_none() {
                self.pane_tree.insert_tab(self.active_pane_id, tab_id, None);
            }
            if let Some(active) = self.active_tasks.get_mut(&task_key) {
                active.detached = false;
            }
            self.activate_tab_by_id(tab_id);
            return;
        }
        let tab_id = self.push_tab(MainTabKind::ActiveTask(active_task_tab(
            Some(task_key),
            active.workflow_id.clone(),
            active.task_id,
        )));
        if let Some(active) = self.active_tasks.get_mut(&task_key) {
            active.tab_id = Some(tab_id);
            active.detached = false;
        }
    }

    pub(super) fn attach_active_task_tab(
        &mut self,
        task_key: TaskKey,
        existing_tab_id: Option<u64>,
        workflow_id: String,
    ) -> u64 {
        if let Some(tab_id) = existing_tab_id
            && let Some(index) = self.tab_index_by_id(tab_id)
        {
            let mut restored = active_task_tab(Some(task_key), workflow_id, None);
            if let MainTabKind::Task(view) = &self.tabs[index].kind {
                restored.output = view.output.clone();
            }
            self.tabs[index].kind = MainTabKind::ActiveTask(restored);
            self.activate_tab_by_index(index);
            return tab_id;
        }
        self.push_tab_auto_panel(MainTabKind::ActiveTask(active_task_tab(
            Some(task_key),
            workflow_id,
            None,
        )))
    }

    pub(super) fn handle_tabbed_task_details_key(
        &mut self,
        key: KeyEvent,
        _app_tx: &mpsc::UnboundedSender<TuiMessage>,
    ) {
        let Some(tab_id) = self.active_pane_tab_id() else {
            return;
        };
        if self.task_tab_is_output(tab_id) || self.active_task_tab_is_output(tab_id) {
            self.handle_task_output_key(tab_id, key);
            return;
        }
        match key.code {
            KeyCode::Char('l') => {
                if let Some(task_id) = self.task_id_for_detail_tab(tab_id) {
                    self.open_task_label_editor(task_id);
                }
            }
            KeyCode::Down => self.move_task_detail_step_for_tab(tab_id, 1),
            KeyCode::Up => self.move_task_detail_step_for_tab(tab_id, -1),
            _ => {}
        }
    }

    fn output_ask_execution(
        run: &RecentTask,
        entry: Option<&TaskOutputEntry>,
        projected: Option<&[TaskOutputEntry]>,
    ) -> Option<AskKey> {
        let latest = ask_execution(&run.metadata)?;
        let execution = match entry {
            Some(TaskOutputEntry::History) => return None,
            Some(TaskOutputEntry::Folder { key, .. }) => run
                .metadata
                .execution(key.strip_prefix("exec:")?.parse().ok()?)?,
            Some(TaskOutputEntry::File { path, .. }) => {
                execution_for_relative_path(&run.metadata, path)?
            }
            _ => return Some(latest),
        };
        let key = ask_executions(&run.metadata).find(|k| k.sequence == execution.sequence)?;
        // Failed attempts can have transcripts without a Markdown result.
        (key == latest
            || projected.map_or_else(
                || {
                    run.task_dir
                        .join(&execution.execution_dir)
                        .join("output.md")
                        .is_file()
                },
                |entries| {
                    let output = format!("{}/output.md", execution.execution_dir);
                    entries.iter().any(
                        |entry| matches!(entry,TaskOutputEntry::File {path,..} if path==&output),
                    )
                },
            ))
        .then_some(key)
    }

    pub(super) fn continue_task_output(&mut self, tab_id: u64) {
        let entry = self.selected_task_output_entry(tab_id);
        if let Some(id) = self
            .task_output_state_for_tab(tab_id)
            .and_then(|s| s.task_id)
            && let Some(run) = self.recent_task(id)
            && let Some(key) = Self::output_ask_execution(run, entry.as_ref(), None)
        {
            self.continue_ask_execution(id, Some(key.sequence));
        }
    }

    fn task_id_for_detail_tab(&self, tab_id: u64) -> Option<Uuid> {
        match &self.tab_by_id(tab_id)?.kind {
            MainTabKind::Task(tab) => Some(tab.task_id),
            MainTabKind::ActiveTask(tab) => tab.task_id,
            _ => None,
        }
    }

    fn move_task_detail_step_for_tab(&mut self, tab_id: u64, delta: isize) {
        let step_count = self
            .tab_by_id(tab_id)
            .and_then(|tab| detail_tab_state(&tab.kind))
            .and_then(|(task_id, _)| task_id)
            .and_then(|task_id| self.recent_task(task_id))
            .map(|run| run.metadata.steps.len())
            .unwrap_or(0);
        if step_count == 0 {
            return;
        }
        if let Some(tab) = self.tab_mut_by_id(tab_id)
            && let MainTabKind::ActiveTask(run) = &mut tab.kind
        {
            run.selected_step = move_index(run.selected_step, step_count, delta);
        }
    }

    pub(super) fn handle_task_output_key(&mut self, tab_id: u64, key: KeyEvent) {
        match key.code {
            KeyCode::Esc => {
                self.set_task_output_focus(tab_id, TaskOutputFocus::List);
            }
            KeyCode::Tab => {
                self.move_task_output_focus(tab_id, 1);
            }
            KeyCode::BackTab => {
                self.move_task_output_focus(tab_id, -1);
            }
            KeyCode::Left | KeyCode::Right
                if self.task_output_focus_for_tab(tab_id) == Some(TaskOutputFocus::Content) =>
            {
                let delta = if key.code == KeyCode::Left { -1 } else { 1 };
                if !self.move_history(tab_id, isize::from(delta), None) {
                    self.navigate_task_fold(tab_id, delta);
                }
            }
            KeyCode::Enter => {
                if self.task_output_focus_for_tab(tab_id) != Some(TaskOutputFocus::Content)
                    || !self.toggle_first_visible_transcript_fold(tab_id)
                {
                    self.activate_task_output_selection(tab_id);
                }
            }
            KeyCode::Char(' ') => {
                if self.task_output_focus_for_tab(tab_id) == Some(TaskOutputFocus::List) {
                    self.toggle_selected_task_output_folder(tab_id);
                } else {
                    self.toggle_first_visible_transcript_fold(tab_id);
                }
            }
            KeyCode::Char('s') => {
                if let Some(id) = self.task_id_for_detail_tab(tab_id)
                    && self.ensure_workspace_owner("stop task")
                {
                    self.confirmation = Some((
                        format!("Stop idle task {id} and release its Git pause?"),
                        ConfirmAction::StopBlocker(id),
                    ));
                }
            }
            KeyCode::Char('C') => self.continue_task_output(tab_id),
            KeyCode::Char('o') => {
                self.open_task_artifacts_folder(tab_id);
            }
            KeyCode::Char('c') => {
                self.copy_selected_artifact_file(tab_id);
            }
            KeyCode::Char('l') => {
                if let Some(task_id) = self.task_id_for_detail_tab(tab_id) {
                    self.open_task_label_editor(task_id);
                }
            }
            KeyCode::Down
            | KeyCode::Up
            | KeyCode::PageDown
            | KeyCode::PageUp
            | KeyCode::Home
            | KeyCode::End => {
                if self.task_output_focus_for_tab(tab_id) == Some(TaskOutputFocus::List) {
                    match key.code {
                        KeyCode::Down => self.move_task_output_selection(tab_id, 1),
                        KeyCode::Up => self.move_task_output_selection(tab_id, -1),
                        KeyCode::Home => self.set_task_output_selection(tab_id, 0),
                        KeyCode::End => {
                            let count = self.task_output_entry_count_for_tab(tab_id);
                            self.set_task_output_selection(tab_id, count.saturating_sub(1));
                        }
                        _ => {}
                    }
                } else if self.task_selected_output_is_transcript(tab_id) {
                    self.handle_task_transcript_key(key);
                } else {
                    match key.code {
                        KeyCode::Down => self.scroll_task_output_content_by_id(tab_id, 1, 1),
                        KeyCode::Up => self.scroll_task_output_content_by_id(tab_id, -1, 1),
                        KeyCode::PageDown => {
                            let amount = self.task_output_content_viewport_height(tab_id).max(1);
                            self.scroll_task_output_content_by_id(tab_id, 1, amount);
                        }
                        KeyCode::PageUp => {
                            let amount = self.task_output_content_viewport_height(tab_id).max(1);
                            self.scroll_task_output_content_by_id(tab_id, -1, amount);
                        }
                        KeyCode::Home | KeyCode::End => {
                            let home = key.code == KeyCode::Home;
                            let scroll = if home { 0 } else { usize::MAX };
                            if self.move_history(tab_id, 0, Some(scroll)) {
                                return;
                            }
                            if let Some(path) = self.selected_artifact_preview_path(tab_id)
                                && let Some(view) = self
                                    .task_artifact_views
                                    .get_mut(&tab_id)
                                    .and_then(|v| v.get_mut(&path))
                                && (view.indexed_workflow()
                                    || (!view.loaded && view.folds.workflow))
                            {
                                view.folds.workflow_edge(!home);
                                // A paused refresh can be centered on an offset even
                                // when the section hint is already None.
                                view.requested = None;
                                view.navigation = Default::default();
                                self.pin_active_task_output_selection(tab_id);
                                return;
                            }
                            self.set_task_output_content_scroll_by_id(tab_id, scroll);
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }

    pub(super) fn handle_task_transcript_key(&mut self, key: KeyEvent) {
        let Some(tab_id) = self.active_pane_tab_id() else {
            return;
        };
        if matches!(key.code, KeyCode::Home | KeyCode::End)
            && let Some((task, _, _)) = self.active_semantic_transcript_context_for_tab(tab_id)
        {
            let state = self.transcript_fold_states.entry(tab_id).or_default();
            let live = &self.active_tasks[&task].semantic_transcript;
            if live.boundary > 0
                && live.history.as_ref().is_none_or(|h| h.window.is_some())
                && self.runtime_tx.is_some()
            {
                state.workflow_edge(key.code == KeyCode::End);
                let folds = state.clone();
                self.pin_active_task_output_selection(tab_id);
                self.request_step_history(task, folds);
                return;
            }
            state.movement = Default::default();
        }
        match key.code {
            KeyCode::Enter | KeyCode::Char(' ') => {
                self.toggle_first_visible_transcript_fold(tab_id);
            }
            KeyCode::Left | KeyCode::Right => {
                self.navigate_task_fold(tab_id, if key.code == KeyCode::Left { -1 } else { 1 });
            }
            KeyCode::Down => self.scroll_task_transcript_by_id(tab_id, 1, 1),
            KeyCode::Up => self.scroll_task_transcript_by_id(tab_id, -1, 1),
            KeyCode::PageDown => {
                let amount = self.task_transcript_viewport_height(tab_id).max(1);
                self.scroll_task_transcript_by_id(tab_id, 1, amount);
            }
            KeyCode::PageUp => {
                let amount = self.task_transcript_viewport_height(tab_id).max(1);
                self.scroll_task_transcript_by_id(tab_id, -1, amount);
            }
            KeyCode::Home => {
                let scroll = if self.task_transcript_scroll_is_tail_relative(tab_id) {
                    self.task_transcript_max_scroll_by_id(tab_id)
                } else {
                    0
                };
                self.set_task_transcript_scroll_by_id(tab_id, scroll, false);
            }
            KeyCode::End if self.active_task_tab_is_live(tab_id) => {
                self.pin_active_task_output_selection(tab_id);
                self.follow_live_tail(tab_id);
            }
            KeyCode::End => {
                let scroll = if self.task_transcript_scroll_is_tail_relative(tab_id) {
                    0
                } else {
                    self.task_transcript_max_scroll_by_id(tab_id)
                };
                self.set_task_transcript_scroll_by_id(tab_id, scroll, true);
            }
            _ => {}
        }
    }

    pub(super) fn follow_live_tail(&mut self, tab_id: u64) {
        let live = self.active_semantic_transcript_context_for_tab(tab_id);
        if let Some(state) = self.transcript_fold_states.get_mut(&tab_id) {
            if state.workflow
                && self.runtime_tx.is_some()
                && let Some((task, _, _)) = live
                && self.active_tasks[&task]
                    .semantic_transcript
                    .history
                    .as_ref()
                    .is_some_and(|h| h.window.is_some())
            {
                state.workflow_edge(true);
                let folds = state.clone();
                self.request_step_history(task, folds);
                return;
            }
            state.paused_top = None;
            state.movement = Default::default();
        }
        if let Some(MainTabKind::ActiveTask(run)) = self.tab_mut_by_id(tab_id).map(|t| &mut t.kind)
        {
            run.output.transcript_scroll = 0;
            run.follow_tail = true;
        }
    }

    pub(super) fn follow_artifact_tail(&mut self, tab_id: u64, max_scroll: usize) {
        // Use the painted preview without rediscovering files on a click.
        if let Some(preview) = self.task_artifact_preview_cache.get(&tab_id) {
            let path = preview.key.path.clone();
            if let Some(view) = self
                .task_artifact_views
                .get_mut(&tab_id)
                .and_then(|v| v.get_mut(&path))
            {
                view.navigation = Default::default();
                if view.indexed_workflow() {
                    view.folds.workflow_edge(true);
                    view.requested = None;
                    return;
                }
            }
            self.apply_task_output_scroll(tab_id, Some(path), max_scroll, max_scroll);
        }
    }

    pub(super) fn scroll_task_transcript_by_id(
        &mut self,
        tab_id: u64,
        delta: isize,
        amount: usize,
    ) {
        self.pin_active_task_output_selection(tab_id);
        let height = self.task_transcript_viewport_height(tab_id).max(1);
        if let Some((key, _, _)) = self.active_semantic_transcript_context_for_tab(tab_id)
            && self
                .active_tasks
                .get(&key)
                .is_some_and(|a| a.semantic_transcript.request.is_some())
        {
            self.transcript_fold_states
                .entry(tab_id)
                .or_default()
                .movement
                .shift(delta, amount);
            return;
        }
        if let Some((key, scroll, _)) = self.active_semantic_transcript_context_for_tab(tab_id)
            && let Some(active) = self.active_tasks.get(&key)
            && let Some(history) = &active.semantic_transcript.history
            && let Some(cache) = active.semantic_transcript.render_cache()
        {
            let state = self.transcript_fold_states.entry(tab_id).or_default();
            let cache_max_scroll = cache.line_count.saturating_sub(height);
            let top = state
                .paused_top
                .unwrap_or_else(|| cache_max_scroll.saturating_sub(scroll))
                .min(cache_max_scroll);
            if state.change_page(
                &cache.header_lines,
                &cache.call_rows,
                &history.page_counts,
                cache.line_count,
                top..top.saturating_add(height),
                delta.signum() * amount as isize,
            ) {
                let folds = state.clone();
                self.set_task_transcript_scroll_by_id(tab_id, scroll, false);
                self.request_step_history(key, folds);
                return;
            }
            if history.window.is_some() {
                state.movement.shift(delta, amount);
                return;
            }
        }
        let is_live_semantic = self
            .active_semantic_transcript_context_for_tab(tab_id)
            .is_some();
        let previous_paused_top = self
            .transcript_fold_states
            .get(&tab_id)
            .and_then(|state| state.paused_top);
        if let Some(state) = self.transcript_fold_states.get_mut(&tab_id) {
            state.anchor = None;
            state.paused_top = None;
        }
        let live_active = self.active_task_tab_is_live(tab_id);
        let max_scroll = self.task_transcript_max_scroll_by_id(tab_id);
        let mut next_semantic_paused_top = None;
        let Some(tab) = self.tab_mut_by_id(tab_id) else {
            return;
        };
        match &mut tab.kind {
            MainTabKind::Task(run) => {
                if delta > 0 {
                    run.output.transcript_scroll =
                        run.output.transcript_scroll.saturating_sub(amount);
                } else {
                    run.output.transcript_scroll = run
                        .output
                        .transcript_scroll
                        .saturating_add(amount)
                        .min(max_scroll);
                }
            }
            MainTabKind::ActiveTask(run) => {
                if is_live_semantic {
                    let current_top = if run.follow_tail {
                        max_scroll
                    } else {
                        previous_paused_top
                            .unwrap_or_else(|| {
                                max_scroll.saturating_sub(run.output.transcript_scroll)
                            })
                            .min(max_scroll)
                    };
                    if delta > 0 {
                        let next_top = current_top.saturating_add(amount).min(max_scroll);
                        run.output.transcript_scroll = max_scroll.saturating_sub(next_top);
                        run.follow_tail = next_top >= max_scroll;
                        if !run.follow_tail {
                            next_semantic_paused_top = Some(next_top);
                        }
                    } else {
                        let next_top = current_top.saturating_sub(amount);
                        run.output.transcript_scroll = max_scroll.saturating_sub(next_top);
                        run.follow_tail = false;
                        next_semantic_paused_top = Some(next_top);
                    }
                } else if live_active {
                    if delta > 0 {
                        run.output.transcript_scroll =
                            run.output.transcript_scroll.saturating_sub(amount);
                        run.follow_tail = run.output.transcript_scroll == 0;
                    } else {
                        let base = if run.follow_tail {
                            0
                        } else {
                            run.output.transcript_scroll
                        };
                        run.output.transcript_scroll = base.saturating_add(amount).min(max_scroll);
                        run.follow_tail = false;
                    }
                } else {
                    let base = if run.follow_tail {
                        max_scroll
                    } else {
                        run.output.transcript_scroll.min(max_scroll)
                    };
                    if delta > 0 {
                        run.output.transcript_scroll = base.saturating_add(amount).min(max_scroll);
                        run.follow_tail = run.output.transcript_scroll >= max_scroll;
                    } else {
                        run.output.transcript_scroll = base.saturating_sub(amount);
                        run.follow_tail = false;
                    }
                }
            }
            _ => {}
        }
        if let Some(paused_top) = next_semantic_paused_top {
            self.transcript_fold_states
                .entry(tab_id)
                .or_default()
                .paused_top = Some(paused_top);
        }
    }

    pub(super) fn scroll_task_output_content_by_id(
        &mut self,
        tab_id: u64,
        delta: isize,
        amount: usize,
    ) {
        self.pin_active_task_output_selection(tab_id);
        if let Some(nav) = self.loading_artifact_navigation(tab_id) {
            nav.shift(delta, amount);
            return;
        }
        let raw_current = self.task_output_content_scroll_for_tab(tab_id);
        if matches!(
            self.selected_task_output_entry(tab_id),
            Some(TaskOutputEntry::History)
        ) {
            let scroll = if delta > 0 {
                raw_current.saturating_add(amount)
            } else {
                raw_current.saturating_sub(amount)
            };
            if self.move_history(tab_id, 0, Some(scroll)) {
                return;
            }
        }
        let max_scroll = self.task_output_content_max_scroll_by_id(tab_id);
        let current = raw_current.min(max_scroll);
        let scroll = if delta > 0 {
            current.saturating_add(amount)
        } else {
            current.saturating_sub(amount)
        };
        let height = self.task_output_content_viewport_height(tab_id);
        if let Some(cache) = self.task_artifact_preview_cache.get(&tab_id)
            && let Some(view) = self
                .task_artifact_views
                .get_mut(&tab_id)
                .and_then(|v| v.get_mut(&cache.key.path))
            && view.change_page(cache, current, height, delta.signum() * amount as isize)
        {
            if !view.folds.movement.pending() && view.folds.page_jump.is_some() {
                view.scroll = Some(current);
            }
            return;
        }
        self.update_task_output_scroll(tab_id, scroll, max_scroll);
    }

    fn loading_artifact_navigation(
        &mut self,
        tab_id: u64,
    ) -> Option<&mut preview_layout::Navigation> {
        let path = self.selected_artifact_preview_path(tab_id)?;
        let view = self.task_artifact_views.get_mut(&tab_id)?.get_mut(&path)?;
        (view.navigation.pending()
            || !view.loaded && view.request.is_some()
            || self.artifact_jobs.get(&tab_id).is_some_and(|j| j.loading))
        .then_some(&mut view.navigation)
    }

    fn set_task_output_content_scroll_by_id(&mut self, tab_id: u64, scroll: usize) {
        if let Some(nav) = self.loading_artifact_navigation(tab_id) {
            nav.go_to(scroll);
            return;
        }
        self.pin_active_task_output_selection(tab_id);
        let max_scroll = self.task_output_content_max_scroll_by_id(tab_id);
        self.update_task_output_scroll(tab_id, scroll, max_scroll);
    }

    fn update_task_output_scroll(&mut self, tab_id: u64, scroll: usize, max_scroll: usize) {
        let path = self.selected_artifact_preview_path(tab_id);
        self.apply_task_output_scroll(tab_id, path, scroll, max_scroll);
    }

    fn apply_task_output_scroll(
        &mut self,
        tab_id: u64,
        path: Option<Utf8PathBuf>,
        scroll: usize,
        max_scroll: usize,
    ) {
        let scroll = scroll.min(max_scroll);
        if let Some(path) = path
            && artifact_name_is_transcript(path.as_str())
        {
            let view = self
                .task_artifact_views
                .entry(tab_id)
                .or_default()
                .entry(path)
                .or_default();
            view.folds.anchor = None;
            view.scroll = (scroll < max_scroll).then_some(scroll);
        }
        self.set_task_output_content_scroll_for_tab(tab_id, scroll);
    }

    fn set_task_output_content_scroll_for_tab(&mut self, tab_id: u64, scroll: usize) {
        let Some(tab) = self.tab_mut_by_id(tab_id) else {
            return;
        };
        set_task_output_content_scroll_for_kind(&mut tab.kind, scroll);
    }

    fn set_task_transcript_scroll_by_id(&mut self, tab_id: u64, scroll: usize, follow_tail: bool) {
        self.pin_active_task_output_selection(tab_id);
        if let Some(state) = self.transcript_fold_states.get_mut(&tab_id) {
            state.anchor = None;
            state.paused_top = None;
        }
        let live_active = self.active_task_tab_is_live(tab_id);
        let max_scroll = self.task_transcript_max_scroll_by_id(tab_id);
        let Some(tab) = self.tab_mut_by_id(tab_id) else {
            return;
        };
        match &mut tab.kind {
            MainTabKind::Task(run) => {
                run.output.transcript_scroll = scroll.min(max_scroll);
            }
            MainTabKind::ActiveTask(run) => {
                run.output.transcript_scroll = scroll.min(max_scroll);
                run.follow_tail = if live_active {
                    follow_tail && run.output.transcript_scroll == 0
                } else {
                    follow_tail && run.output.transcript_scroll >= max_scroll
                };
            }
            _ => {}
        }
    }

    pub(super) fn move_task_output_focus(&mut self, tab_id: u64, delta: isize) {
        let Some(tab) = self.tab_mut_by_id(tab_id) else {
            return;
        };
        let values = &[TaskOutputFocus::List, TaskOutputFocus::Content][..];
        match &mut tab.kind {
            MainTabKind::Task(run) => {
                run.output.focus = cycle_task_output_focus(values, run.output.focus, delta);
            }
            MainTabKind::ActiveTask(run) => {
                run.output.focus = cycle_task_output_focus(values, run.output.focus, delta);
            }
            _ => {}
        }
    }

    pub(in crate::tui) fn set_task_output_focus(&mut self, tab_id: u64, focus: TaskOutputFocus) {
        if let Some(tab) = self.tab_mut_by_id(tab_id) {
            match &mut tab.kind {
                MainTabKind::Task(run) => run.output.focus = focus,
                MainTabKind::ActiveTask(run) => run.output.focus = focus,
                _ => {}
            }
        }
    }

    pub(super) fn move_task_output_selection(&mut self, tab_id: u64, delta: isize) {
        let count = self.task_output_entry_count_for_tab(tab_id);
        if count == 0 {
            return;
        }
        let current = self.task_output_selected_for_tab(tab_id).unwrap_or(0);
        self.set_task_output_selection(tab_id, move_index(current, count, delta));
    }

    pub(super) fn activate_task_output_index(&mut self, tab_id: u64, index: usize) {
        self.set_task_output_selection(tab_id, index);
        self.activate_task_output_selection(tab_id);
    }

    fn activate_task_output_selection(&mut self, tab_id: u64) {
        if self
            .selected_task_output_entry(tab_id)
            .is_some_and(|entry| entry.is_folder())
        {
            self.toggle_selected_task_output_folder(tab_id);
        } else {
            self.set_task_output_focus(tab_id, TaskOutputFocus::Content);
        }
    }

    fn toggle_selected_task_output_folder(&mut self, tab_id: u64) {
        let Some(state) = self.task_output_state_for_tab(tab_id) else {
            return;
        };
        let selected = state
            .selected_output
            .min(state.entries.len().saturating_sub(1));
        let Some(entry) = state.entries.get(selected).cloned() else {
            return;
        };
        let Some(folder_key) = entry.folder_key().map(str::to_owned) else {
            return;
        };
        let selected_key = entry.selection_key();
        if let Some(tab) = self.tab_mut_by_id(tab_id) {
            match &mut tab.kind {
                MainTabKind::Task(run) => {
                    toggle_folder_expansion(
                        &mut run.output.expanded_folders,
                        &folder_key,
                        &mut run.output.selected,
                    );
                    run.output.selected_key = Some(selected_key);
                }
                MainTabKind::ActiveTask(run) => {
                    run.output.expanded_folders = state.expanded_steps;
                    toggle_folder_expansion(
                        &mut run.output.expanded_folders,
                        &folder_key,
                        &mut run.output.selected,
                    );
                    run.output.selected = selected;
                    run.output.selected_key = Some(selected_key);
                    run.output_selection_locked = true;
                }
                _ => {}
            }
        }
    }

    fn set_task_output_selection(&mut self, tab_id: u64, index: usize) {
        let Some(state) = self.task_output_state_for_tab(tab_id) else {
            return;
        };
        let count = state.entries.len();
        if count == 0 {
            return;
        }
        let selected = index.min(count - 1);
        let current = state.selected_output.min(count - 1);
        if current != selected {
            self.workflow_steering.dismiss(tab_id);
            if let Some(views) = self.task_artifact_views.get_mut(&tab_id) {
                for view in views.values_mut() {
                    if view.folds.workflow && view.request.take().is_some() {
                        view.requested = None;
                    }
                    view.navigation = Default::default();
                }
            }
            if let Some(job) = self.artifact_jobs.get_mut(&tab_id) {
                job.use_cached();
                self.task_artifact_preview_cache.remove(&tab_id);
            }
        }
        let selected_key = state
            .entries
            .get(selected)
            .map(TaskOutputEntry::selection_key);
        if let Some(tab) = self.tab_mut_by_id(tab_id) {
            match &mut tab.kind {
                MainTabKind::Task(run) => {
                    if current != selected {
                        run.output.history = None;
                        run.output.content_scroll = 0;
                    }
                    run.output.selected = selected;
                    run.output.selected_key = selected_key;
                    run.output.focus = TaskOutputFocus::List;
                }
                MainTabKind::ActiveTask(run) => {
                    run.output.expanded_folders = state.expanded_steps;
                    if current != selected {
                        run.output.history = None;
                        run.output.content_scroll = 0;
                    }
                    run.output.selected = selected;
                    run.output.selected_key = selected_key;
                    run.output.focus = TaskOutputFocus::List;
                    run.output_selection_locked = true;
                }
                _ => {}
            }
        }
    }

    fn selected_task_output_entry(&mut self, tab_id: u64) -> Option<TaskOutputEntry> {
        let state = self.task_output_state_for_tab(tab_id)?;
        state
            .entries
            .get(
                state
                    .selected_output
                    .min(state.entries.len().saturating_sub(1)),
            )
            .cloned()
    }

    pub(in crate::tui) fn pin_active_task_output_selection(&mut self, tab_id: u64) {
        if !self.active_task_tab_is_output(tab_id) {
            return;
        }
        let Some(state) = self.task_output_state_for_tab(tab_id) else {
            return;
        };
        let selected = state
            .selected_output
            .min(state.entries.len().saturating_sub(1));
        let selected_key = state
            .entries
            .get(selected)
            .map(TaskOutputEntry::selection_key);
        if let Some(tab) = self.tab_mut_by_id(tab_id)
            && let MainTabKind::ActiveTask(run) = &mut tab.kind
        {
            run.output.expanded_folders = state.expanded_steps;
            run.output.selected = selected;
            run.output.selected_key = selected_key;
            run.output_selection_locked = true;
        }
    }

    pub(super) fn open_task_artifacts_folder(&mut self, tab_id: u64) {
        let Some(target) = self.selected_task_output_folder_target(tab_id) else {
            self.error_message = Some("folder unavailable".to_owned());
            return;
        };
        if self.folder_launch_pending {
            return;
        }
        if let Some(tx) = &self.runtime_tx {
            self.folder_launch_pending = true;
            self.status_message = Some("opening artifacts folder".to_owned());
            spawn_project_work(
                tx,
                move || open_path_in_file_manager(&target).map_err(|error| format!("{error:#}")),
                TuiMessage::FolderOpened,
            );
            return;
        }
        // Standalone test apps use a thread-local file manager.
        #[cfg(test)]
        self.finish_folder_launch(
            open_path_in_file_manager(&target).map_err(|error| format!("{error:#}")),
        );
        #[cfg(not(test))]
        self.finish_folder_launch(Err("folder launcher unavailable".to_owned()));
    }

    pub(super) fn finish_folder_launch(&mut self, result: Result<(), String>) {
        self.folder_launch_pending = false;
        match result {
            Ok(()) => {
                self.error_message = None;
                self.status_message = Some("opened artifacts folder".to_owned());
            }
            Err(error) => {
                self.status_message = None;
                self.error_message = Some(error);
            }
        }
    }

    fn selected_history_text(&mut self, tab_id: u64) -> Option<String> {
        let TaskOutputEntry::History = self.selected_task_output_entry(tab_id)? else {
            return None;
        };
        let task_id = self.task_id_for_detail_tab(tab_id)?;
        let run = self.recent_task(task_id)?;
        let usage = self.execution_usage_map(task_id);
        Some(model_execution::history_markdown_with_usage(
            &run.metadata,
            &usage,
        ))
    }

    pub(super) fn copy_selected_artifact_file(&mut self, tab_id: u64) {
        if let Some(text) = self.selected_history_text(tab_id) {
            self.publish_artifact_copy(Ok(text));
            return;
        }
        let Some(path) = self.selected_task_artifact_file_path(tab_id) else {
            self.error_message = Some("no artifact file selected".to_owned());
            return;
        };
        self.pending_transcript_copy = None;
        if artifact_name_is_transcript(path.as_str()) {
            if self.runtime_tx.is_some() && !self.task_artifact_file_copy_available(tab_id) {
                self.error_message = Some("Transcript unavailable for copying".to_owned());
                return;
            }
            let folds = self
                .task_artifact_views
                .get(&tab_id)
                .and_then(|views| views.get(&path))
                .map(|view| view.folds.clone())
                .or_else(|| self.transcript_fold_states.get(&tab_id).cloned())
                .unwrap_or_default();
            let base = self.state_dir.clone();
            let copy = move || {
                indexed_copy(&path, &folds, Some(&base)).map_err(|error| format!("{error:#}"))
            };
            if let Some(tx) = self.runtime_tx.clone() {
                let request = Uuid::new_v4();
                self.pending_transcript_copy = Some(request);
                std::thread::spawn(move || {
                    let result = copy();
                    let _ = tx.send(TuiMessage::TranscriptCopy(request, tab_id, result));
                });
            } else {
                self.publish_artifact_copy(copy());
            }
            return;
        }
        self.publish_artifact_copy(read_copyable_artifact_text(&path));
    }

    pub(super) fn publish_artifact_copy(&mut self, result: Result<String, String>) {
        let text = match result {
            Ok(text) => text,
            Err(error) => {
                self.error_message = Some(error);
                return;
            }
        };
        match set_clipboard_text(&text) {
            Ok(()) => {
                self.error_message = None;
                self.status_message = Some("copied artifact file content".to_owned());
            }
            Err(error) => {
                self.error_message = Some(format!("clipboard unavailable: {error:#}"));
            }
        }
    }

    fn selected_task_output_folder_target(&mut self, tab_id: u64) -> Option<Utf8PathBuf> {
        self.task_output_folder_target_for_tab(tab_id)
    }

    fn task_output_folder_target_for_tab(&mut self, tab_id: u64) -> Option<Utf8PathBuf> {
        let state = self.task_output_state_for_tab(tab_id)?;
        let entry = state
            .entries
            .get(
                state
                    .selected_output
                    .min(state.entries.len().saturating_sub(1)),
            )?
            .clone();
        let task_dir = self.task_output_task_dir_for_tab(tab_id)?;
        let target = match entry {
            TaskOutputEntry::History => return None,
            TaskOutputEntry::File { path, .. } => task_dir.join(path).parent()?.to_path_buf(),
            TaskOutputEntry::Folder { key, .. } => {
                let sequence = key.strip_prefix("exec:")?.parse::<u32>().ok()?;
                let task_id = state.task_id?;
                let execution_dir = self
                    .recent_task(task_id)?
                    .metadata
                    .execution(sequence)?
                    .execution_dir
                    .clone();
                task_dir.join(execution_dir)
            }
            TaskOutputEntry::LiveTranscript { path, .. } => {
                task_dir.join(path?).parent()?.to_owned()
            }
        };
        (self.runtime_tx.is_some() || target.is_dir()).then_some(target)
    }

    fn task_output_task_dir_for_tab(&self, tab_id: u64) -> Option<Utf8PathBuf> {
        let tab = self.tab_by_id(tab_id)?;
        match &tab.kind {
            MainTabKind::Task(run) => self
                .recent_task(run.task_id)
                .map(|run| run.task_dir.clone()),
            MainTabKind::ActiveTask(run) => run
                .task_id
                .and_then(|task_id| self.recent_task(task_id).map(|run| run.task_dir.clone()))
                .or_else(|| {
                    run.task_key
                        .and_then(|key| self.active_tasks.get(&key))
                        .and_then(|active| active.task_dir.clone())
                }),
            _ => None,
        }
    }

    fn selected_task_artifact_file_path(&mut self, tab_id: u64) -> Option<Utf8PathBuf> {
        let state = self.task_output_state_for_tab(tab_id)?;
        let entry = state.entries.get(
            state
                .selected_output
                .min(state.entries.len().saturating_sub(1)),
        )?;
        let path = match entry {
            TaskOutputEntry::File { path, .. }
            | TaskOutputEntry::LiveTranscript {
                path: Some(path), ..
            } => path,
            TaskOutputEntry::LiveTranscript { path: None, .. } => {
                return self
                    .active_tasks
                    .get(&state.active_task_key?)?
                    .semantic_transcript
                    .transcript_path()
                    .map(Utf8Path::to_owned);
            }
            _ => return None,
        };
        Some(self.task_output_task_dir_for_tab(tab_id)?.join(path))
    }

    fn task_artifact_file_copy_available(&mut self, tab_id: u64) -> bool {
        if matches!(
            self.selected_task_output_entry(tab_id),
            Some(TaskOutputEntry::History)
        ) {
            return true;
        }
        if matches!(
            self.selected_task_output_entry(tab_id),
            Some(TaskOutputEntry::LiveTranscript { .. })
        ) && let Some((key, _, _)) = self.active_semantic_transcript_context_for_tab(tab_id)
            && let Some(active) = self.active_tasks.get(&key)
        {
            return active.semantic_transcript.history.is_some()
                && active.semantic_transcript.request.is_none();
        }
        self.selected_task_artifact_file_path(tab_id)
            .as_ref()
            .is_some_and(|path| {
                if self.runtime_tx.is_some() || artifact_name_is_transcript(path.as_str()) {
                    self.runtime_tx.is_none()
                        || self
                            .task_artifact_views
                            .get(&tab_id)
                            .and_then(|v| v.get(path))
                            .is_some_and(|view| {
                                view.request.is_none()
                                    && view.loaded
                                    && (artifact_name_is_transcript(path.as_str())
                                        || view
                                            .source
                                            .as_ref()
                                            .is_some_and(|s| s.total_size <= FILE_SIZE_LIMIT))
                            })
                } else {
                    read_copyable_artifact_text(path).is_ok()
                }
            })
    }

    pub(super) fn task_artifact_preview_area_for_tab(&self, tab_id: u64) -> Option<Rect> {
        self.task_output_content_area_for_tab(tab_id)
    }

    pub(in crate::tui) fn task_output_content_viewport_height(&self, tab_id: u64) -> usize {
        self.task_output_content_area_for_tab(tab_id)
            .map(|area| area.height as usize)
            .unwrap_or(1)
    }

    pub(in crate::tui) fn task_output_content_max_scroll_by_id(&mut self, tab_id: u64) -> usize {
        let line_count = self
            .task_output_content_line_count_for_tab(tab_id)
            .unwrap_or(1);
        line_count.saturating_sub(self.task_output_content_viewport_height(tab_id).max(1))
    }

    fn task_output_content_line_count_for_tab(&mut self, tab_id: u64) -> Option<usize> {
        let state = self.task_output_state_for_tab(tab_id)?;
        let entry = state.entries.get(
            state
                .selected_output
                .min(state.entries.len().saturating_sub(1)),
        )?;
        if let Some(path) = state
            .task_id
            .and_then(|id| self.recent_task(id))
            .and_then(|run| entry.preview_path(run, state.active_task_key))
        {
            let area = self
                .task_output_content_area_for_tab(tab_id)
                .unwrap_or_default();
            return Some(self.task_artifact_preview(tab_id, &path, area).line_count);
        }
        match entry {
            TaskOutputEntry::Folder { key, label, .. } => {
                let area = self.task_output_content_area_for_tab(tab_id)?;
                let run = state.task_id.and_then(|id| self.recent_task(id));
                Some(
                    folder_preview(self, run, key, label, area.width)
                        .lines
                        .len(),
                )
            }
            TaskOutputEntry::History => {
                let area = self.task_output_content_area_for_tab(tab_id)?;
                let task_id = state.task_id?;
                let run = self.recent_task(task_id)?;
                let usage = self.execution_usage_map(task_id);
                Some(
                    HistoryDocument::new(run, self.icon_mode, area.width, &usage)
                        .lines
                        .len()
                        + usize::from(area.height > 1),
                )
            }
            TaskOutputEntry::LiveTranscript { .. } => {
                if let Some((task_key, _, _)) =
                    self.active_semantic_transcript_context_for_tab(tab_id)
                {
                    let width = self
                        .task_output_content_area_for_tab(tab_id)
                        .map(|area| area.width)
                        .unwrap_or(1);
                    return self
                        .active_semantic_transcript_cache(task_key, tab_id, width)
                        .map(|cache| cache.line_count);
                }
                self.task_transcript_text_for_tab_id(tab_id)
                    .map(|text| text.lines().count().max(1))
            }
            TaskOutputEntry::File { .. } => None,
        }
    }

    fn task_transcript_max_scroll_by_id(&mut self, tab_id: u64) -> usize {
        if let Some((task_key, _, _)) = self.active_semantic_transcript_context_for_tab(tab_id) {
            let width = self
                .task_output_content_area_for_tab(tab_id)
                .map(|area| area.width)
                .unwrap_or(1);
            let viewport_height = self.task_transcript_viewport_height(tab_id).max(1);
            if let Some(cache) = self.active_semantic_transcript_cache(task_key, tab_id, width) {
                return cache.line_count.saturating_sub(viewport_height);
            }
        }
        if self.active_task_tab_is_live(tab_id) {
            return ACTIVE_TASK_SCROLLBACK_LIMIT;
        }
        if self.task_tab_uses_terminal_scrollback(tab_id) {
            return SAVED_TASK_SCROLLBACK_LIMIT;
        }
        let text = self
            .task_transcript_text_for_tab_id(tab_id)
            .unwrap_or_default();
        let visible = self.task_transcript_viewport_height(tab_id);
        transcript_max_scroll_for_height(&text, visible)
    }

    fn task_transcript_viewport_height(&self, tab_id: u64) -> usize {
        self.task_output_content_area_for_tab(tab_id)
            .map(|area| area.height as usize)
            .unwrap_or(1)
    }

    fn task_transcript_text_for_tab_id(&self, tab_id: u64) -> Option<String> {
        let tab = self.tab_by_id(tab_id)?;
        match &tab.kind {
            MainTabKind::Task(run) => self.recent_task(run.task_id).map(task_transcript_text_for),
            MainTabKind::ActiveTask(run) => run
                .task_key
                .and_then(|key| {
                    self.active_tasks
                        .get(&key)
                        .map(|active| active.terminal.screen().contents())
                })
                .filter(|text| !text.trim().is_empty())
                .or_else(|| {
                    run.task_id
                        .and_then(|task_id| self.recent_task(task_id))
                        .map(task_transcript_text_for)
                })
                .or_else(|| {
                    run.task_key
                        .and_then(|key| self.active_tasks.get(&key))
                        .and_then(|active| active.task_dir.as_ref())
                        .map(|task_dir| read_or_empty_transcript(task_dir))
                }),
            _ => None,
        }
    }

    fn active_task_tab_is_live(&self, tab_id: u64) -> bool {
        self.tab_by_id(tab_id).is_some_and(|tab| {
            matches!(
                &tab.kind,
                MainTabKind::ActiveTask(run)
                    if run.task_key.is_some_and(|key| self.active_tasks.contains_key(&key))
            )
        })
    }

    fn task_tab_uses_terminal_scrollback(&self, tab_id: u64) -> bool {
        if self
            .active_semantic_transcript_context_for_tab(tab_id)
            .is_some()
        {
            return false;
        }
        self.active_task_tab_is_live(tab_id)
            || self.tab_by_id(tab_id).is_some_and(|tab| {
                matches!(&tab.kind, MainTabKind::Task(_))
                    || matches!(&tab.kind, MainTabKind::ActiveTask(run) if run.task_id.is_some())
            })
    }

    fn task_transcript_scroll_is_tail_relative(&self, tab_id: u64) -> bool {
        self.active_task_tab_is_live(tab_id) || self.task_tab_uses_terminal_scrollback(tab_id)
    }

    fn task_tab_is_output(&self, tab_id: u64) -> bool {
        self.tab_by_id(tab_id)
            .is_some_and(|tab| matches!(&tab.kind, MainTabKind::Task(_)))
    }

    fn active_task_tab_is_output(&self, tab_id: u64) -> bool {
        self.tab_by_id(tab_id)
            .is_some_and(|tab| matches!(&tab.kind, MainTabKind::ActiveTask(_)))
    }

    fn task_output_focus_for_tab(&self, tab_id: u64) -> Option<TaskOutputFocus> {
        self.tab_by_id(tab_id).and_then(|tab| match &tab.kind {
            MainTabKind::Task(run) => Some(run.output.focus),
            MainTabKind::ActiveTask(run) => Some(run.output.focus),
            _ => None,
        })
    }

    fn task_output_selected_for_tab(&mut self, tab_id: u64) -> Option<usize> {
        self.task_output_state_for_tab(tab_id)
            .map(|state| state.selected_output)
    }

    pub(super) fn task_selected_output_is_transcript(&mut self, tab_id: u64) -> bool {
        let Some(state) = self.task_output_state_for_tab(tab_id) else {
            return false;
        };
        let Some(entry @ TaskOutputEntry::LiveTranscript { .. }) =
            state.entries.get(state.selected_output)
        else {
            return false;
        };
        let Some(path) = state
            .task_id
            .and_then(|id| self.recent_task(id))
            .and_then(|run| entry.preview_path(run, state.active_task_key))
        else {
            return true;
        };
        let area = self
            .task_output_content_area_for_tab(tab_id)
            .unwrap_or_default();
        self.task_artifact_preview(tab_id, &path, area)
            .terminal_stream
    }

    fn selected_artifact_preview_path(&mut self, tab_id: u64) -> Option<Utf8PathBuf> {
        let state = self.task_output_state_for_tab(tab_id)?;
        let entry = state.entries.get(state.selected_output)?;
        entry.preview_path(self.recent_task(state.task_id?)?, state.active_task_key)
    }

    pub(in crate::tui) fn toggle_transcript_fold(&mut self, tab_id: u64, event_index: FoldId) {
        if let Some(MainTabKind::File(file)) = self.tab_by_id(tab_id).map(|tab| &tab.kind)
            && file.transcript_max_scroll.is_some()
        {
            let path = file.path.clone();
            if let Some(MainTabKind::File(file)) =
                self.tab_mut_by_id(tab_id).map(|tab| &mut tab.kind)
            {
                file.scroll = file.scroll.min(file.transcript_max_scroll.unwrap_or(0));
            }
            if let Some(MainTabKind::File(file)) = self.tab_by_id(tab_id).map(|tab| &tab.kind)
                && let Some(cache) = self.task_artifact_preview_cache.get(&tab_id)
                && let Some(range) = cache.call_rows.iter().find(|r| r.contains(&file.scroll))
                && cache
                    .semantic_header_lines
                    .contains(&(range.start, event_index))
            {
                let start = range.start;
                if let Some(MainTabKind::File(file)) =
                    self.tab_mut_by_id(tab_id).map(|tab| &mut tab.kind)
                {
                    file.scroll = start;
                }
            }
            self.task_artifact_views
                .entry(tab_id)
                .or_default()
                .entry(path)
                .or_default()
                .toggle(event_index);
            return;
        }
        self.pin_active_task_output_selection(tab_id);
        self.clear_codex_session_transcript_selection_for_tab(tab_id);
        let visible_chat_scroll = self
            .layout
            .codex_session_transcript_body_hits
            .iter()
            .find(|hit| hit.tab_id == tab_id)
            .map(|hit| hit.scroll);
        if let Some(tab) = self.codex_session_tab_mut_by_id(tab_id) {
            tab.follow_tail = false;
            let top = visible_chat_scroll.unwrap_or(tab.scroll);
            if let Some(cache) = &tab.render_cache
                && let Some(row) = cache.body.pinned_call_row(top)
                && cache.header_lines.contains(&(row, event_index))
            {
                tab.scroll = row;
            }
            self.pin_chat_section(tab_id);
            let state = self.transcript_fold_states.entry(tab_id).or_default();
            let opening = !state.is_expanded(event_index);
            state.toggle(event_index);
            if opening {
                self.start_chat_fold_reveal(tab_id, event_index);
            } else {
                self.cancel_chat_fold_reveal(tab_id);
            }
            self.request_chat_history(tab_id, false);
            if opening {
                self.bind_chat_fold_reveal_history_request(tab_id);
            }
        } else if let Some(path) = self.fold_artifact_path(tab_id) {
            let max_scroll = self.task_artifact_preview_cache.get(&tab_id).map(|cache| {
                cache
                    .line_count
                    .saturating_sub(self.task_output_content_viewport_height(tab_id))
            });
            let mut top = self.task_output_content_scroll_for_tab(tab_id);
            if let Some(max_scroll) = max_scroll {
                top = top.min(max_scroll);
            }
            if let Some(cache) = self.task_artifact_preview_cache.get(&tab_id)
                && let Some(range) = cache.call_rows.iter().find(|r| r.contains(&top))
                && cache
                    .semantic_header_lines
                    .contains(&(range.start, event_index))
            {
                top = range.start;
            }
            let view = self
                .task_artifact_views
                .entry(tab_id)
                .or_default()
                .entry(path)
                .or_default();
            view.scroll = Some(top);
            if view.folds.workflow
                && let Some(cache) = self.task_artifact_preview_cache.get(&tab_id)
            {
                view.folds.remember_row(&cache.positions, top);
            }
            view.toggle(event_index);
        } else {
            if let Some((key, _, _)) = self.active_semantic_transcript_context_for_tab(tab_id) {
                let width = self
                    .task_output_content_area_for_tab(tab_id)
                    .unwrap_or_default()
                    .width;
                let mut top = self.active_semantic_transcript_scroll_for_tab(tab_id, width);
                if let Some(cache) = self
                    .active_tasks
                    .get(&key)
                    .and_then(|a| a.semantic_transcript.render_cache())
                    && let Some(range) = cache
                        .call_rows
                        .iter()
                        .find(|r| top.is_some_and(|t| r.contains(&t)))
                    && cache.header_lines.contains(&(range.start, event_index))
                {
                    top = Some(range.start);
                }
                let state = self.transcript_fold_states.entry(tab_id).or_default();
                state.paused_top = top;
                if let Some(history) = self
                    .active_tasks
                    .get(&key)
                    .and_then(|a| a.semantic_transcript.history.as_ref())
                {
                    if history.window.is_some()
                        && let Some(cache) =
                            self.active_tasks[&key].semantic_transcript.render_cache()
                    {
                        state.workflow = true;
                        state.remember_row(&cache.positions, top.unwrap_or_default());
                    }
                    state.pin_section(&history.page_counts);
                }
                if let Some(MainTabKind::ActiveTask(run)) =
                    self.tab_mut_by_id(tab_id).map(|t| &mut t.kind)
                {
                    run.follow_tail = false;
                }
            }
            self.transcript_fold_states
                .entry(tab_id)
                .or_default()
                .toggle(event_index);
            if let Some((key, _, _)) = self.active_semantic_transcript_context_for_tab(tab_id) {
                self.request_step_history(key, self.transcript_fold_states[&tab_id].clone());
            }
        }
    }

    fn fold_artifact_path(&mut self, tab_id: u64) -> Option<Utf8PathBuf> {
        if self
            .active_semantic_transcript_context_for_tab(tab_id)
            .is_some()
            && matches!(
                self.selected_task_output_entry(tab_id),
                Some(TaskOutputEntry::LiveTranscript { .. })
            )
        {
            None
        } else {
            self.selected_artifact_preview_path(tab_id)
        }
    }

    pub(in crate::tui) fn toggle_first_visible_transcript_fold(&mut self, tab_id: u64) -> bool {
        self.navigate_task_fold(tab_id, 0)
    }

    fn navigate_task_fold(&mut self, tab_id: u64, direction: i8) -> bool {
        let Some((scroll, rows)) = self.visible_transcript_header_lines_for_tab(tab_id) else {
            return false;
        };
        let height = self.task_output_content_viewport_height(tab_id);
        let path = self.fold_artifact_path(tab_id);
        let state = if let Some(path) = &path {
            &mut self
                .task_artifact_views
                .entry(tab_id)
                .or_default()
                .entry(path.clone())
                .or_default()
                .folds
        } else {
            self.transcript_fold_states.entry(tab_id).or_default()
        };
        let Some((top, id)) = state.navigate(&rows, scroll, height, direction) else {
            if direction == 0 {
                return false;
            }
            let live = self
                .active_semantic_transcript_context_for_tab(tab_id)
                .map(|t| t.0);
            let (window, state) = if let Some(path) = &path {
                let Some(view) = self
                    .task_artifact_views
                    .get_mut(&tab_id)
                    .and_then(|v| v.get_mut(path))
                else {
                    return false;
                };
                let Some(ArtifactPreviewSource {
                    content: TranscriptAwareContent::Semantic(source),
                    ..
                }) = view.source.as_deref()
                else {
                    return false;
                };
                (source.window.as_ref(), &mut view.folds)
            } else if let Some(key) = live {
                (
                    self.active_tasks[&key]
                        .semantic_transcript
                        .history
                        .as_ref()
                        .and_then(|h| h.window.as_ref()),
                    self.transcript_fold_states.entry(tab_id).or_default(),
                )
            } else {
                return false;
            };
            let Some((section, id)) = window.and_then(|w| {
                if direction < 0 {
                    w.earlier_header
                } else {
                    w.later_header
                }
            }) else {
                return false;
            };
            state.section = Some(section);
            state.overlap = None;
            state.selected = Some(id);
            state.header_jump = Some(id);
            state.movement = Default::default();
            if path.is_none()
                && let Some(key) = live
            {
                let folds = state.clone();
                self.request_step_history(key, folds);
            }
            return true;
        };
        if direction == 0 {
            self.toggle_transcript_fold(tab_id, id);
        } else if top != scroll {
            self.scroll_to_document_row(tab_id, top);
        }
        true
    }

    pub(super) fn scroll_to_document_row(&mut self, tab_id: u64, top: usize) {
        if self.fold_artifact_path(tab_id).is_some() {
            self.set_task_output_content_scroll_by_id(tab_id, top);
        } else {
            let max = self.task_transcript_max_scroll_by_id(tab_id);
            self.set_task_transcript_scroll_by_id(tab_id, max.saturating_sub(top), false);
        }
    }

    fn visible_transcript_header_lines_for_tab(
        &mut self,
        tab_id: u64,
    ) -> Option<(usize, Vec<(usize, FoldId)>)> {
        let state = self.task_output_state_for_tab(tab_id)?;
        let entry = state.entries.get(state.selected_output)?;
        if matches!(entry, TaskOutputEntry::LiveTranscript { .. })
            && let Some((task_key, _, _)) = self.active_semantic_transcript_context_for_tab(tab_id)
        {
            let width = self
                .task_output_content_area_for_tab(tab_id)
                .map(|area| area.width)
                .unwrap_or(1);
            let scroll = self
                .active_semantic_transcript_scroll_for_tab(tab_id, width)
                .unwrap_or(0);
            let cache = self.active_semantic_transcript_cache(task_key, tab_id, width)?;
            let header_lines = visible_call_headers(&cache.header_lines, &cache.call_rows, scroll);
            return Some((scroll, header_lines));
        }
        let path = entry.preview_path(self.recent_task(state.task_id?)?, state.active_task_key)?;
        let area = self
            .task_output_content_area_for_tab(tab_id)
            .unwrap_or_default();
        let scroll = self.task_output_content_scroll_for_tab(tab_id);
        let cache = self.task_artifact_preview(tab_id, &path, area);
        Some((
            scroll,
            visible_call_headers(&cache.semantic_header_lines, &cache.call_rows, scroll),
        ))
    }

    fn task_output_content_scroll_for_tab(&self, tab_id: u64) -> usize {
        self.tab_by_id(tab_id)
            .map(|tab| match &tab.kind {
                MainTabKind::Task(run) => run.output.content_scroll,
                MainTabKind::ActiveTask(run) => run.output.content_scroll,
                _ => 0,
            })
            .unwrap_or(0)
    }

    fn active_detail_tab(&self) -> Option<&MainTab> {
        self.active_pane_tab()
    }

    fn active_detail_state(&self) -> Option<(Option<Uuid>, usize)> {
        self.active_detail_tab()
            .and_then(|tab| detail_tab_state(&tab.kind))
    }

    pub(super) fn launch_resume_task(
        &mut self,
        task_id: Uuid,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
    ) -> Result<()> {
        self.launch_resume_with_reason(task_id, ResumeReason::Recovery, app_tx)
    }

    pub(super) fn launch_resume_with_reason(
        &mut self,
        task_id: Uuid,
        reason: ResumeReason,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
    ) -> Result<()> {
        if !self.ensure_workspace_owner("resume tasks") {
            bail!("passive TUI cannot resume tasks");
        }
        let store = ArtifactStore::find_from(&self.state_dir, task_id)?;
        let lock = store.acquire_execution_lock()?;
        let existing_active = self.active_task_key_for_task_id(task_id);
        let active_context_tab_id = self.active_pane_tab_id().filter(|tab_id| {
            self.tab_by_id(*tab_id)
                .is_some_and(|tab| tab_displays_task(tab, task_id))
        });
        if existing_active.is_some() {
            let can_resume_existing = self
                .recent_task(task_id)
                .is_some_and(|run| self.dashboard_task_card_resume_action_available(run));
            if !can_resume_existing {
                bail!("task {task_id} is already active");
            }
        }
        let recent = self.recent_task(task_id);
        let workflow_id = recent.map_or_else(
            || "resume".to_owned(),
            |run| run.metadata.workflow_id.clone(),
        );
        let prompt = recent.and_then(|run| {
            run.metadata
                .input
                .as_ref()
                .map(|input| input.user_prompt.clone())
        });
        let mut metadata = store.read_metadata()?;
        if matches!(metadata.status, TaskStatus::Queued | TaskStatus::Running) {
            bail!("task {task_id} is already active");
        }
        let interrupted = metadata
            .plan_group()
            .filter(|g| {
                metadata.status == TaskStatus::Stopped
                    && g.phase == crate::artifacts::GroupPhase::Executing
                    && g.pause.is_some()
            })
            .and_then(|g| metadata.subtasks.as_ref()?.children.get(g.results.len()))
            .map(|c| c.task_id);
        if let Some(id) = interrupted
            && self.active_task_key_for_task_id(id).is_some()
        {
            bail!("Wait for the interrupted child to stop");
        }
        if let Some(g) = metadata.subtasks.as_mut().and_then(|s| s.workflow.as_mut())
            && g.awaiting_integration()
        {
            g.pause = None;
            metadata.dependency_blocker = None;
            store.set_task_status(&mut metadata, TaskStatus::WaitingForDependencies)?;
            drop(lock);
            self.refresh_tasks();
            if let Some(id) = interrupted
                && ArtifactStore::open(&self.state_dir, id)?
                    .read_metadata()?
                    .status
                    == TaskStatus::Stopped
            {
                return self.launch_resume_task(id, app_tx);
            }
            self.request_workflow_refresh(false);
            self.status_message = Some(format!("resuming task {task_id}"));
            return Ok(());
        }
        if matches!(metadata.kind, TaskKind::SubtaskGroup { .. }) {
            bail!("resume a stopped aggregate delivery with forgra task resume {task_id}");
        }
        if recoverable_graphless_workflow_task(&metadata) {
            if let Some(key) = existing_active {
                self.active_tasks.remove(&key);
            }
            let workflow_id = metadata.workflow_id.clone();
            let input = metadata
                .input
                .clone()
                .ok_or_else(|| anyhow!("graphless workflow task {task_id} has no input"))?;
            let options = self.workflow_options_for_metadata(&metadata);
            let runner = TaskRunner::new(built_in_registry()?, HarnessAdapterMap::real());
            let outcome = runner.prepare_existing_workflow_task(
                &self.state_dir,
                task_id,
                &workflow_id,
                input,
                metadata.jobs,
                options,
            )?;
            let store = ArtifactStore::find_from(&self.state_dir, task_id)?;
            metadata = store.read_metadata()?;
            if outcome.status == TaskStatus::Blocked {
                self.refresh_tasks();
                self.status_message = Some(format!("task {task_id} blocked"));
                return Ok(());
            }
            let manifest_input = metadata
                .input
                .clone()
                .ok_or_else(|| anyhow!("prepared workflow task {task_id} has no input"))?;
            let manifest = TuiLaunchManifest::start_workflow(
                workflow_id.clone(),
                manifest_input,
                metadata.jobs,
                self.workflow_options_for_metadata(&metadata),
            );
            let source_tab_id = active_context_tab_id;
            let should_open_output = source_tab_id.is_some();
            self.enqueue_prepared_task_pending(
                outcome,
                workflow_id,
                prompt,
                source_tab_id,
                should_open_output,
                !should_open_output,
                &manifest,
            )?;
            drop(lock);
            self.try_start_queued_tasks(app_tx);
            self.set_resume_queued_status_if_not_started(task_id);
            return Ok(());
        }
        let options = self.workflow_options_for_metadata(&metadata);
        let next_status = if metadata.depends_on.is_empty() {
            TaskStatus::Queued
        } else {
            let evaluation = evaluate_task_dependencies(&self.state_dir, &metadata);
            if let Some(problem) = evaluation.problem_message() {
                metadata.dependency_blocker = Some(problem.clone());
                metadata.worktree_recovery_error = None;
                self.block_scheduled_task(&store, &mut metadata)?;
                if let Some(key) = existing_active {
                    self.detach_scheduled_task(key, task_id);
                }
                self.refresh_tasks();
                self.status_message = Some(format!("task {task_id} blocked: {problem}"));
                return Ok(());
            }
            if evaluation.is_satisfied() {
                TaskStatus::Queued
            } else {
                TaskStatus::WaitingForDependencies
            }
        };

        let mut manifest =
            crate::launch_manifest::resume_tui_launch_manifest(store.root(), options)?;
        manifest.answer_order = match reason {
            ResumeReason::Answer { .. } => Some(self.allocate_answer_order()?),
            ResumeReason::Recovery if metadata.status == TaskStatus::WaitingForDependencies => {
                manifest.answer_order
            }
            ResumeReason::Recovery => None,
        };
        // Publish the launch before making it runnable. A failed write leaves
        // the saved answer stopped and recoverable, never queued as ordinary work.
        let manifest = manifest.with_prepared_minimum(&self.state_dir, task_id)?;
        write_tui_launch_manifest(store.root(), &manifest)?;
        store.set_task_status(&mut metadata, next_status)?;
        if let Some(key) = existing_active {
            if matches!(reason, ResumeReason::Answer { reserved: true })
                && next_status == TaskStatus::Queued
            {
                // Keep the slot through a failed refresh and reject snapshots
                // already in flight when the answer was persisted.
                self.task_dashboard_projection.invalidate();
                let generation = self.task_dashboard_projection.published_generation();
                let active = self.active_tasks.get_mut(&key).unwrap();
                active.worker_exited = true;
                active.phase = ActiveTaskPhase::Queued;
                active.reservation = Some(SlotReservation::Handoff(generation));
            } else {
                self.active_tasks.remove(&key);
            }
        }
        let source_tab_id = active_context_tab_id;
        let should_open_output = source_tab_id.is_some();
        self.hydrate_prepared_task(
            task_id,
            workflow_id,
            prompt,
            source_tab_id,
            should_open_output,
            !should_open_output,
        )?;
        drop(lock);
        self.try_start_queued_tasks(app_tx);
        self.set_resume_queued_status_if_not_started(task_id);
        Ok(())
    }

    fn set_resume_queued_status_if_not_started(&mut self, task_id: Uuid) {
        let still_queued = self.recent_task(task_id).is_some_and(|run| {
            matches!(
                run.metadata.status,
                TaskStatus::Queued | TaskStatus::WaitingForDependencies
            )
        });
        if !still_queued {
            return;
        }
        if let Some(key) = self.active_task_key_for_task_id(task_id) {
            let active = &self.active_tasks[&key];
            if active.has_worker() || active.pending_limit_risk_confirmation.is_some() {
                return;
            }
        }
        self.status_message = Some(format!("queued resume {task_id}"));
    }

    pub(super) fn request_workflow_refresh(&mut self, project: bool) {
        if let Some(tx) = self.runtime_tx.clone() {
            self.invalidate_task_dashboard_projection(Some(&tx));
            if project {
                self.request_git_event_refresh(&tx);
            }
        } else {
            self.refresh_tasks();
            if project {
                self.refresh_project_state();
            }
        }
    }

    pub(super) fn handle_task_event(&mut self, task_key: TaskKey, event: TaskEvent) {
        let line = match event {
            TaskEvent::Started { task_id, task_dir } => {
                let tab_id = if let Some(active) = self.active_tasks.get_mut(&task_key) {
                    active.phase = ActiveTaskPhase::Running;
                    active.answer_order = None;
                    active.task_id = Some(task_id);
                    active.task_dir = Some(task_dir);
                    active.progress.reset();
                    active.rate_limit_started_at = None;
                    active.last_activity_at = Some(OffsetDateTime::now_utc());
                    active.tab_id
                } else {
                    None
                };
                if let Some(tab_id) = tab_id
                    && let Some(tab) = self.tab_mut_by_id(tab_id)
                    && let MainTabKind::ActiveTask(tab) = &mut tab.kind
                {
                    tab.task_id = Some(task_id);
                }
                if !self.is_active_diagnostic(task_key) {
                    self.selected_task_card = Some(TaskCardSelection::Active(task_key));
                }
                self.request_workflow_refresh(false);
                return;
            }
            TaskEvent::Running { task_id } => {
                let tab_id = if let Some(active) = self.active_tasks.get_mut(&task_key) {
                    active.phase = ActiveTaskPhase::Running;
                    active.task_id = Some(task_id);
                    active.last_activity_at = Some(OffsetDateTime::now_utc());
                    active.tab_id
                } else {
                    None
                };
                if let Some(tab_id) = tab_id
                    && let Some(tab) = self.tab_mut_by_id(tab_id)
                    && let MainTabKind::ActiveTask(tab) = &mut tab.kind
                {
                    tab.task_id = Some(task_id);
                }
                self.request_workflow_refresh(false);
                return;
            }
            TaskEvent::TranscriptAdvanced { step_id, boundary } => {
                if let Some(active) = self.active_tasks.get_mut(&task_key)
                    && active.semantic_transcript.accepts_step(&step_id)
                    && boundary > active.semantic_transcript.boundary
                {
                    active.last_activity_at = Some(OffsetDateTime::now_utc());
                    active.semantic_transcript.boundary = boundary;
                    if active.semantic_transcript.request.is_none() {
                        let folds = active
                            .tab_id
                            .and_then(|id| self.transcript_fold_states.get(&id))
                            .cloned()
                            .unwrap_or_default();
                        self.request_step_history(task_key, folds);
                    }
                }
                return;
            }
            TaskEvent::StepStarted {
                task_id,
                step_id,
                worktree,
                transcript_path,
                transcript_boundary,
            } => {
                let task_dir = self
                    .active_tasks
                    .get(&task_key)
                    .and_then(|active| active.task_dir.clone())
                    .unwrap_or_else(|| task_root(&self.state_dir, task_id));
                self.save_live_transcript_view(task_key);
                let semantic_source = if self.runtime_tx.is_none() && transcript_boundary != 0 {
                    transcript_path
                        .as_ref()
                        .and_then(|path| recover_step_history(path, transcript_boundary).ok())
                } else {
                    None
                };
                let tab_id = if let Some(active) = self.active_tasks.get_mut(&task_key) {
                    active.task_id = Some(task_id);
                    active.progress.reset();
                    active.rate_limit_started_at = None;
                    active.last_activity_at = Some(OffsetDateTime::now_utc());
                    if active.task_dir.is_none() {
                        active.task_dir = Some(task_dir);
                    }
                    active
                        .semantic_transcript
                        .bind(step_id, transcript_path, semantic_source);
                    active.semantic_transcript.boundary = transcript_boundary;
                    active.tab_id
                } else {
                    None
                };
                self.request_step_history(task_key, TranscriptFoldState::default());
                if let Some(tab_id) = tab_id
                    && let Some(tab) = self.tab_mut_by_id(tab_id)
                    && let MainTabKind::ActiveTask(tab) = &mut tab.kind
                {
                    tab.task_id = Some(task_id);
                }
                self.request_workflow_refresh(worktree.is_some());
                return;
            }
            TaskEvent::StepFinished { harness, .. } => {
                if harness.is_some_and(|harness| harness.real_kind() == HarnessKind::OpenCode) {
                    self.note_opencode_activity();
                }
                return;
            }
            TaskEvent::Harness(crate::harness_adapters::HarnessStreamEvent::Progress {
                step_id,
                update,
            }) => {
                if let Some(active) = self.active_tasks.get_mut(&task_key)
                    && active.phase == ActiveTaskPhase::Running
                    && !active.worker_exited
                    && active.semantic_transcript.accepts_step(&step_id)
                {
                    active.progress.apply(update);
                }
                return;
            }
            TaskEvent::Harness(crate::harness_adapters::HarnessStreamEvent::RateLimit {
                step_id,
                started_at,
            }) => {
                if let Some(active) = self.active_tasks.get_mut(&task_key)
                    && active.phase == ActiveTaskPhase::Running
                    && !active.worker_exited
                    && !active.cancellation_token.is_cancelled()
                    && active.semantic_transcript.accepts_step(&step_id)
                {
                    if let Some(start) = started_at {
                        active.rate_limit_started_at.get_or_insert(start);
                    } else if active.rate_limit_started_at.take().is_some() {
                        active.last_activity_at = Some(OffsetDateTime::now_utc());
                    }
                }
                return;
            }
            TaskEvent::Harness(
                crate::harness_adapters::HarnessStreamEvent::SemanticTranscript {
                    step_id,
                    mut event,
                },
            ) => {
                if let Some(active) = self.active_tasks.get_mut(&task_key) {
                    active.last_activity_at = Some(OffsetDateTime::now_utc());
                    *event.body_mut() = sanitize_plain_text(event.body());
                    active.append_semantic_transcript_event(&step_id, event);
                }
                return;
            }
            TaskEvent::Harness(crate::harness_adapters::HarnessStreamEvent::Stdout {
                chunk,
                ..
            }) => chunk,
            TaskEvent::Harness(crate::harness_adapters::HarnessStreamEvent::Stderr {
                chunk,
                ..
            }) => chunk,
            TaskEvent::Harness(crate::harness_adapters::HarnessStreamEvent::UserQuestion {
                step_id,
                batch,
            }) => {
                let user_question = batch.first;
                if let Some(active) = self.active_tasks.get_mut(&task_key) {
                    active.rate_limit_started_at = None;
                    active.last_activity_at = Some(OffsetDateTime::now_utc());
                    if let Some(task_id) = active.task_id {
                        while active
                            .pending_live_question
                            .as_ref()
                            .is_some_and(|pending| {
                                self.dismissed_user_questions
                                    .contains(&UserQuestionKey::question(
                                        task_id,
                                        pending.step_id.clone(),
                                    ))
                            })
                        {
                            active.pending_live_question = active.queued_live_questions.pop_front();
                        }
                    }
                    let question = LiveUserQuestion {
                        explain: user_question.explain,
                        step_id,
                        question: user_question.question,
                        options: user_question.options,
                        kind: user_question.kind,
                        restored_indices: user_question.restored_indices,
                    };
                    if let Some(task_id) = active.task_id {
                        let key = UserQuestionKey::question(task_id, question.step_id.clone());
                        self.dismissed_user_questions.remove(&key);
                        self.saved_user_question_drafts.remove(&key);
                    }
                    if active.pending_live_question.is_some() {
                        active.queued_live_questions.push_back(question);
                    } else {
                        active.pending_live_question = Some(question);
                    }
                }
                if !self.is_active_diagnostic(task_key) {
                    self.selected_task_card = Some(TaskCardSelection::Active(task_key));
                }
                self.request_workflow_refresh(false);
                return;
            }
            TaskEvent::Harness(
                crate::harness_adapters::HarnessStreamEvent::AutoAnsweredQuestion { .. },
            ) => {
                if let Some(active) = self.active_tasks.get_mut(&task_key) {
                    active.last_activity_at = Some(OffsetDateTime::now_utc());
                }
                self.status_message =
                    Some("Auto-answered question with recommended choice".to_owned());
                return;
            }
            TaskEvent::Harness(crate::harness_adapters::HarnessStreamEvent::Selection {
                ..
            }) => {
                self.request_workflow_refresh(false);
                return;
            }
            TaskEvent::Harness(crate::harness_adapters::HarnessStreamEvent::Usage { .. }) => {
                if let Some(active) = self.active_tasks.get_mut(&task_key) {
                    active.last_activity_at = Some(OffsetDateTime::now_utc());
                }
                return;
            }
        };
        if let Some(active) = self.active_tasks.get_mut(&task_key) {
            active.last_activity_at = Some(OffsetDateTime::now_utc());
            let bytes = line.as_bytes();
            active.terminal.append_output(bytes);
            active.log_tail.push(line);
            if active.log_tail.len() > LOG_TAIL_LIMIT {
                let overflow = active.log_tail.len() - LOG_TAIL_LIMIT;
                active.log_tail.drain(0..overflow);
            }
        }
    }

    pub(super) fn set_recent_tasks(&mut self, tasks: Vec<RecentTask>) {
        self.recent_tasks = tasks;
    }

    pub(super) fn running_chat_count(&self) -> usize {
        let mut owned_live_tabs = BTreeSet::new();
        let mut running_chat_ids = BTreeSet::new();
        if self.owns_workspace() {
            for tab in &self.tabs {
                let MainTabKind::CodexSession(chat) = &tab.kind else {
                    continue;
                };
                if chat.transcript_only {
                    continue;
                }
                owned_live_tabs.insert(chat.session_id);
                if codex_session_counts_as_running(chat) {
                    running_chat_ids.insert(chat.session_id);
                }
            }
        }
        for record in &self.interactive_sessions {
            if !record.empty_review
                && record.status.is_running()
                && !owned_live_tabs.contains(&record.id)
            {
                running_chat_ids.insert(record.id);
            }
        }
        running_chat_ids.len()
    }

    pub(super) fn current_terminal_title_counts(&self) -> TerminalTitleCounts {
        let mut live_running_task_ids = BTreeSet::new();
        let mut unprojected_running = 0_usize;
        for active in self.active_tasks.values() {
            let run = active.task_id.and_then(|task_id| self.recent_task(task_id));
            let live_running = self.task_is_starting(active, run)
                || (active.phase == ActiveTaskPhase::Running
                    && !active.worker_exited
                    && run.is_none_or(|r| r.metadata.status == TaskStatus::Queued));
            if !live_running {
                continue;
            }
            match (active.task_id, run) {
                (Some(task_id), Some(_)) => {
                    live_running_task_ids.insert(task_id);
                }
                _ => unprojected_running += 1,
            }
        }
        terminal_title_counts_with_live(
            &self.recent_tasks,
            &live_running_task_ids,
            unprojected_running,
            self.running_chat_count(),
        )
    }

    pub(super) fn current_running_count(&self) -> usize {
        self.current_terminal_title_counts().running
    }

    pub(super) fn refresh_tasks(&mut self) {
        match load_task_dashboard_snapshot(
            &self.state_dir,
            self.recent_task_cache.clone(),
            self.dashboard_audit_cache.clone(),
            self.task_output_projection_requests(),
            PricingPeriod::current(),
        ) {
            Ok(snapshot) => {
                self.set_recent_tasks(snapshot.tasks.clone());
                self.publish_session_snapshot(snapshot.interactive_sessions.clone());
                self.recent_task_cache = snapshot.recent_cache.clone();
                self.dashboard_audit_cache = snapshot.audit_cache.clone();
                self.publish_dashboard_tasks(&snapshot);
                self.refresh_live_costs();
                self.refresh_step_preview_histories();
                self.task_dashboard_projection.publish_now(snapshot);
                self.apply_pending_limit_observation();
                self.dashboard_frame_cache.clear();
            }
            Err(error) => self.error_message = Some(format!("{error:#}")),
        }
    }

    pub(super) fn recent_task(&self, task_id: Uuid) -> Option<&RecentTask> {
        self.recent_tasks
            .iter()
            .find(|run| run.metadata.id == task_id)
    }

    pub(super) fn open_task_label_editor(&mut self, task_id: Uuid) {
        let Some(labels) = self
            .recent_task(task_id)
            .map(|run| run.metadata.labels.join(" "))
        else {
            self.error_message = Some("task metadata is not available yet".to_owned());
            return;
        };
        let mut edit = DialogTextEditState::new();
        edit.text = labels;
        edit.cursor = edit.text.len();
        self.task_label_editor = Some(TaskLabelEditorState { task_id, edit });
        self.clear_transient_overlays();
    }

    pub(super) fn task_delivery_queue_item(&self, task_id: Uuid) -> Option<&QueueItem> {
        self.queue_items.iter().find(|item| {
            task_delivery_queue_item_matches(item, task_id)
                && !matches!(
                    item.status,
                    QueueItemStatus::Cancelled | QueueItemStatus::Reworked
                )
        })
    }

    pub(super) fn task_delivery_queue_presentation_for_run(
        &self,
        run: &RecentTask,
    ) -> Option<TaskDeliveryQueuePresentation> {
        match self.task_delivery_state_for_run_in_memory(run)? {
            TaskDeliveryState::InFlight { status, .. }
            | TaskDeliveryState::Blocked { status, .. } => {
                TaskDeliveryQueuePresentation::from_status(status)
            }
            TaskDeliveryState::Delivered { .. }
            | TaskDeliveryState::Ready
            | TaskDeliveryState::NotRequired
            | TaskDeliveryState::Problem(_) => None,
        }
    }

    pub(super) fn task_outstanding_delivery_queue_entry(
        &self,
        run: &RecentTask,
    ) -> Option<(TaskDeliveryQueuePresentation, usize)> {
        let (queue_item_id, status) = match self.task_delivery_state_for_run_in_memory(run)? {
            TaskDeliveryState::InFlight {
                queue_item_id,
                status,
            }
            | TaskDeliveryState::Blocked {
                queue_item_id,
                status,
            } => (queue_item_id, status),
            TaskDeliveryState::Delivered { .. }
            | TaskDeliveryState::Ready
            | TaskDeliveryState::NotRequired
            | TaskDeliveryState::Problem(_) => return None,
        };
        let presentation = TaskDeliveryQueuePresentation::from_status(status)?;
        let index = self
            .queue_items
            .iter()
            .position(|item| item.id == queue_item_id)
            .or_else(|| {
                self.queue_items.iter().position(|item| {
                    task_delivery_queue_item_matches(item, run.metadata.id)
                        && task_delivery_queue_status_is_outstanding(item.status)
                })
            })?;
        Some((presentation, index))
    }

    pub(super) fn task_has_outstanding_apply_item(&self, task_id: Uuid) -> bool {
        self.task_delivery_queue_item(task_id).is_some()
    }

    pub(super) fn task_has_visible_apply_queue_action_for_card(&self, run: &RecentTask) -> bool {
        matches!(
            self.task_delivery_state_for_run_in_memory(run),
            Some(TaskDeliveryState::InFlight { .. } | TaskDeliveryState::Blocked { .. })
        )
    }

    pub(super) fn task_delivery_action_available_in_tui(&self, run: &RecentTask) -> bool {
        task_delivery_status_ready(run.metadata.status)
            && run.metadata.parent_subtask.is_none()
            && DeliveryChannel::from_metadata(&run.metadata).is_none()
            && self.task_final_patch_ready(run)
            && !matches!(
                self.task_delivery_state_for_run_in_memory(run),
                Some(TaskDeliveryState::InFlight { .. } | TaskDeliveryState::Blocked { .. })
            )
    }

    pub(super) fn task_status_label_for_task(&self, run: &RecentTask) -> &'static str {
        if run.metadata.status == TaskStatus::Blocked {
            return "blocked";
        }
        if let Some(label) = task_delivery_delivered_status_label(run) {
            return label;
        }
        if let Some(presentation) = self.task_delivery_queue_presentation_for_run(run) {
            return presentation.label();
        }
        if task_delivery_status_ready(run.metadata.status)
            && DeliveryChannel::from_metadata(&run.metadata).is_none()
            && self.task_final_patch_ready(run)
        {
            "commit-ready"
        } else {
            task_status_label(run.metadata.status)
        }
    }

    pub(super) fn task_final_patch_ready(&self, run: &RecentTask) -> bool {
        let projected = self
            .dashboard_task_projections
            .get(&run.metadata.id)
            .map(|projection| projection.final_patch_ready);
        projected.unwrap_or(false)
    }

    fn task_delivery_state_for_run_in_memory(&self, run: &RecentTask) -> Option<TaskDeliveryState> {
        Some(classify_task_delivery_for_parts(
            &run.metadata,
            self.task_final_patch_ready(run),
            &self.queue_items,
        ))
    }

    fn task_output_entry_count_for_tab(&mut self, tab_id: u64) -> usize {
        self.task_output_state_for_tab(tab_id)
            .map(|state| state.entries.len())
            .unwrap_or(0)
    }

    pub(super) fn footer_task_status(&self) -> Option<(String, FooterTone)> {
        let running = self.current_running_count();
        if running > 0 {
            return Some((format!("running {running}"), FooterTone::Accent));
        }
        let run = self.active_task_metadata()?;
        Some((
            self.task_status_label_for_task(run).to_owned(),
            self.task_status_tone_for_task(run),
        ))
    }

    pub(super) fn selected_harness_label(&self) -> Option<String> {
        let selected_step = self.active_selected_step();
        let run = self.active_task_metadata()?;
        let step = run.metadata.steps.get(selected_step)?;
        Some(task_step_executor_label(run, step))
    }

    pub(super) fn allocate_task_key(&mut self) -> TaskKey {
        let task_key = self.next_task_key;
        self.next_task_key = self.next_task_key.saturating_add(1);
        task_key
    }

    pub(super) fn spawn_task_event_forwarder(
        &self,
        task_key: TaskKey,
        event_rx: mpsc::UnboundedReceiver<TaskEvent>,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
    ) -> tokio::task::JoinHandle<()> {
        let tx = app_tx.clone();
        tokio::spawn(async move {
            forward_batched_task_events(task_key, event_rx, tx).await;
        })
    }

    pub(super) fn selected_active_task_key(&self) -> Option<TaskKey> {
        match self.selected_task_card {
            Some(TaskCardSelection::Active(task_key))
                if self.active_tasks.contains_key(&task_key) =>
            {
                Some(task_key)
            }
            _ => None,
        }
    }

    fn push_task_output_entry_hits(
        &mut self,
        area: Rect,
        pane_id: u64,
        tab_id: u64,
        entries: std::ops::Range<usize>,
    ) {
        let inner = inner_panel_rect(area);
        for (y, index) in (inner.y..inner.bottom()).zip(entries) {
            self.layout.main_content_hits.push(MainContentHit {
                pane_id,
                tab_id,
                scope: TaskDetailHitScope::Tab,
                area: Rect {
                    x: inner.x,
                    y,
                    width: inner.width,
                    height: 1,
                },
                kind: MainContentHitKind::TaskOutputArtifact(index),
            });
        }
    }

    fn push_task_output_content_hit(&mut self, area: Rect, tab_id: u64) {
        if area.width == 0 || area.height == 0 {
            return;
        }
        let Some(pane_id) = self.pane_tree.pane_for_tab(tab_id) else {
            return;
        };
        self.layout.main_content_hits.push(MainContentHit {
            pane_id,
            tab_id,
            scope: TaskDetailHitScope::Tab,
            area,
            kind: MainContentHitKind::TaskOutputContent,
        });
    }

    pub(in crate::tui) fn push_transcript_fold_hits(
        &mut self,
        area: Rect,
        tab_id: u64,
        scroll: usize,
        header_lines: &[(usize, FoldId)],
    ) {
        let Some(pane_id) = self.pane_tree.pane_for_tab(tab_id) else {
            return;
        };
        let visible_start = scroll;
        let visible_end = visible_start.saturating_add(area.height as usize);
        for (line_index, event_index) in header_lines {
            if *line_index < visible_start || *line_index >= visible_end {
                continue;
            }
            self.layout.main_content_hits.push(MainContentHit {
                pane_id,
                tab_id,
                scope: TaskDetailHitScope::Tab,
                area: Rect {
                    x: area.x,
                    y: area.y.saturating_add((line_index - visible_start) as u16),
                    width: area.width,
                    height: 1,
                },
                kind: MainContentHitKind::TranscriptFold(*event_index),
            });
        }
    }

    fn push_task_output_header_action_hit(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        tab_id: u64,
        render: TaskOutputHeaderActionRender,
    ) -> Option<Rect> {
        let icon = render.icon;
        let right_gutter = render.right_gutter;
        let icon_width = display_width(icon).min(usize::from(u16::MAX)) as u16;
        if icon_width == 0
            || area.width <= icon_width.saturating_add(right_gutter).saturating_add(1)
        {
            return None;
        }
        let hit_area = Rect {
            x: area
                .x
                .saturating_add(area.width)
                .saturating_sub(icon_width)
                .saturating_sub(right_gutter),
            y: area.y,
            width: icon_width,
            height: 1,
        };
        let style = if render.enabled {
            self.palette.text_style()
        } else {
            self.palette.muted_style()
        };
        frame.render_widget(Paragraph::new(Span::styled(icon, style)), hit_area);
        self.layout
            .task_output_action_hits
            .push(TaskOutputActionHit {
                tab_id,
                action: render.action,
                area: hit_area,
                enabled: render.enabled,
            });
        Some(hit_area)
    }

    fn task_output_content_area_for_tab(&self, tab_id: u64) -> Option<Rect> {
        let tab = self.tab_by_id(tab_id)?;
        if !matches!(&tab.kind, MainTabKind::Task(_))
            && !matches!(&tab.kind, MainTabKind::ActiveTask(_))
        {
            return None;
        }
        let content = self
            .layout
            .pane_hits
            .iter()
            .find(|hit| hit.tab_id == Some(tab_id))
            .map(|hit| hit.content)?;
        let focus = self
            .task_output_focus_for_tab(tab_id)
            .unwrap_or(TaskOutputFocus::Content);
        let id = match &tab.kind {
            MainTabKind::Task(tab) => Some(tab.task_id),
            MainTabKind::ActiveTask(tab) => tab.task_id,
            _ => None,
        };
        let content = self.progress_content_area(content, tab_id);
        let (content, _) =
            self.task_output_notice(content, id.and_then(|id| self.recent_task(id)), None);
        let area = match task_output_split_layout(content) {
            Some((_, content)) => content,
            None if focus == TaskOutputFocus::Content => content,
            None => return None,
        };
        let inner = inner_panel_rect(area);
        Some(
            self.layout
                .main_content_hits
                .iter()
                .find(|hit| {
                    hit.tab_id == tab_id
                        && matches!(hit.kind, MainContentHitKind::TaskOutputContent)
                        && hit.area.width == inner.width
                        && hit.area.bottom() <= inner.bottom()
                })
                .map_or(inner, |hit| hit.area),
        )
    }

    fn select_default_task_output(&mut self, tab_id: u64) {
        let Some((task_id, mut expanded_steps)) =
            self.tab_by_id(tab_id).and_then(|tab| match &tab.kind {
                MainTabKind::Task(run) => Some((run.task_id, run.output.expanded_folders.clone())),
                MainTabKind::ActiveTask(run) => run
                    .task_id
                    .map(|task_id| (task_id, run.output.expanded_folders.clone())),
                _ => None,
            })
        else {
            return;
        };
        // An unlocked ActiveTask tab already derives the default selection on
        // every projection and follows new executions. Return it to that mode
        // instead of freezing today's default.
        if let Some(tab) = self.tab_mut_by_id(tab_id)
            && let MainTabKind::ActiveTask(run) = &mut tab.kind
        {
            run.output.expanded_folders.clear();
            run.output.selected_key = None;
            run.output.focus = TaskOutputFocus::Content;
            run.output_selection_locked = false;
            return;
        }
        let Some(recent) = self.recent_task(task_id) else {
            return;
        };
        if expanded_steps.is_empty()
            && let Some(step_id) = default_task_output_step_id(recent)
        {
            expanded_steps.insert(step_id);
        }
        let entries = task_output_entries(recent, &expanded_steps);
        let index = default_task_output_selection_from_entries(recent, &entries);
        if let Some(tab) = self.tab_mut_by_id(tab_id)
            && let Some((output, _)) = task_output_view_mut(&mut tab.kind)
        {
            output.expanded_folders = expanded_steps;
            output.selected = index;
            output.selected_key = entries.get(index).map(TaskOutputEntry::selection_key);
            output.focus = TaskOutputFocus::Content;
        }
    }

    fn expand_execution_and_select_primary_output(&mut self, tab_id: u64, sequence: u32) {
        let Some(task_id) = self.tab_by_id(tab_id).and_then(|tab| match &tab.kind {
            MainTabKind::Task(run) => Some(run.task_id),
            MainTabKind::ActiveTask(run) => run.task_id,
            _ => None,
        }) else {
            return;
        };
        let Some(recent) = self.recent_task(task_id) else {
            return;
        };
        let expanded = BTreeSet::from([execution_folder_key(sequence)]);
        let entries = task_output_entries(recent, &expanded);
        let index = entries
            .iter()
            .position(|entry| matches!(entry, TaskOutputEntry::LiveTranscript { .. }))
            .or_else(|| {
                entries.iter().position(|entry| {
                    matches!(entry, TaskOutputEntry::File { label, .. } if is_primary_output_label(label))
                })
            })
            .or_else(|| entries.iter().position(|entry| matches!(entry, TaskOutputEntry::File { label, .. } if label == "transcript.md")))
            .or_else(|| {
                entries.iter().position(|entry| matches!(entry, TaskOutputEntry::File { .. }))
            });
        let Some(index) = index else {
            self.select_default_task_output(tab_id);
            return;
        };
        if let Some(tab) = self.tab_mut_by_id(tab_id)
            && let Some((output, locked)) = task_output_view_mut(&mut tab.kind)
        {
            output.expanded_folders = expanded;
            if output.selected != index {
                output.content_scroll = 0;
            }
            output.selected = index;
            output.selected_key = entries.get(index).map(TaskOutputEntry::selection_key);
            output.focus = TaskOutputFocus::Content;
            // Explicit execution targeting pins an ActiveTask tab.
            if let Some(locked) = locked {
                *locked = true;
            }
        }
    }
}

async fn forward_batched_task_events(
    task_key: TaskKey,
    mut event_rx: mpsc::UnboundedReceiver<TaskEvent>,
    tx: mpsc::UnboundedSender<TuiMessage>,
) {
    let mut batcher = TaskEventBatcher::default();
    loop {
        if batcher.has_pending() {
            tokio::select! {
                event = event_rx.recv() => {
                    let Some(event) = event else {
                        send_batched_task_events(&tx, task_key, batcher.flush());
                        return;
                    };
                    forward_task_event_with_batcher(&tx, task_key, &mut batcher, event);
                }
                _ = async {
                    if let Some(deadline) = batcher.flush_deadline() {
                        tokio::time::sleep(deadline.saturating_duration_since(Instant::now())).await;
                    }
                } => {
                    send_batched_task_events(&tx, task_key, batcher.flush());
                }
            }
        } else {
            let Some(event) = event_rx.recv().await else {
                return;
            };
            forward_task_event_with_batcher(&tx, task_key, &mut batcher, event);
        }
    }
}

fn forward_task_event_with_batcher(
    tx: &mpsc::UnboundedSender<TuiMessage>,
    task_key: TaskKey,
    batcher: &mut TaskEventBatcher,
    event: TaskEvent,
) {
    if task_event_is_batchable(&event) {
        if let Some(events) = batcher.push(event) {
            send_batched_task_events(tx, task_key, events);
        }
        return;
    }
    send_batched_task_events(tx, task_key, batcher.flush());
    let _ = tx.send(TuiMessage::Task(TuiTaskMessage::Event { task_key, event }));
}

fn send_batched_task_events(
    tx: &mpsc::UnboundedSender<TuiMessage>,
    task_key: TaskKey,
    events: Vec<TaskEvent>,
) {
    if events.is_empty() {
        return;
    }
    let _ = tx.send(TuiMessage::Task(TuiTaskMessage::Events {
        task_key,
        events,
    }));
}

#[derive(Debug, Default)]
struct TaskEventBatcher {
    events: Vec<TaskEvent>,
    bytes: usize,
    first_buffered_at: Option<Instant>,
}

impl TaskEventBatcher {
    fn has_pending(&self) -> bool {
        !self.events.is_empty()
    }

    fn flush_deadline(&self) -> Option<Instant> {
        self.first_buffered_at
            .map(|at| at + TASK_EVENT_BATCH_WINDOW)
    }

    fn push(&mut self, event: TaskEvent) -> Option<Vec<TaskEvent>> {
        self.push_at(event, Instant::now())
    }

    fn push_at(&mut self, event: TaskEvent, now: Instant) -> Option<Vec<TaskEvent>> {
        if self.events.is_empty() {
            self.first_buffered_at = Some(now);
        }
        self.bytes = self.bytes.saturating_add(task_event_batch_bytes(&event));
        self.events.push(event);
        (self.events.len() >= TASK_EVENT_BATCH_EVENT_CAP || self.bytes >= TASK_EVENT_BATCH_BYTE_CAP)
            .then(|| self.flush())
    }

    fn flush(&mut self) -> Vec<TaskEvent> {
        self.bytes = 0;
        self.first_buffered_at = None;
        std::mem::take(&mut self.events)
    }
}

fn task_event_is_batchable(event: &TaskEvent) -> bool {
    matches!(
        event,
        TaskEvent::TranscriptAdvanced { .. }
            | TaskEvent::Harness(
                crate::harness_adapters::HarnessStreamEvent::Progress { .. }
                    | crate::harness_adapters::HarnessStreamEvent::Stdout { .. }
                    | crate::harness_adapters::HarnessStreamEvent::Stderr { .. }
                    | crate::harness_adapters::HarnessStreamEvent::SemanticTranscript { .. }
                    | crate::harness_adapters::HarnessStreamEvent::Selection { .. }
                    | crate::harness_adapters::HarnessStreamEvent::Usage { .. },
            )
    )
}

fn task_event_batch_bytes(event: &TaskEvent) -> usize {
    match event {
        TaskEvent::Harness(crate::harness_adapters::HarnessStreamEvent::Stdout {
            step_id,
            chunk,
        })
        | TaskEvent::Harness(crate::harness_adapters::HarnessStreamEvent::Stderr {
            step_id,
            chunk,
        }) => step_id.len().saturating_add(chunk.len()),
        TaskEvent::Harness(crate::harness_adapters::HarnessStreamEvent::SemanticTranscript {
            step_id,
            event,
        }) => step_id.len().saturating_add(event.body().len()),
        TaskEvent::Harness(crate::harness_adapters::HarnessStreamEvent::Progress {
            step_id,
            update,
        }) => {
            step_id.len()
                + match update {
                    crate::agent_progress::Update::Checklist(items) => {
                        items.iter().map(|item| item.text.len()).sum()
                    }
                    _ => 0,
                }
        }
        TaskEvent::Harness(crate::harness_adapters::HarnessStreamEvent::Usage {
            step_id, ..
        }) => step_id
            .len()
            .saturating_add(std::mem::size_of::<StepUsageMetrics>()),
        TaskEvent::Harness(
            crate::harness_adapters::HarnessStreamEvent::UserQuestion { .. }
            | crate::harness_adapters::HarnessStreamEvent::AutoAnsweredQuestion { .. }
            | crate::harness_adapters::HarnessStreamEvent::RateLimit { .. },
        )
        | TaskEvent::TranscriptAdvanced { .. }
        | TaskEvent::Started { .. }
        | TaskEvent::Running { .. }
        | TaskEvent::Harness(crate::harness_adapters::HarnessStreamEvent::Selection { .. })
        | TaskEvent::StepStarted { .. }
        | TaskEvent::StepFinished { .. } => 0,
    }
}

fn toggle_folder_expansion(
    expanded_steps: &mut BTreeSet<String>,
    folder_key: &str,
    _selected_output: &mut usize,
) {
    if !expanded_steps.remove(folder_key) {
        expanded_steps.insert(folder_key.to_owned());
    }
}

fn set_task_output_content_scroll_for_kind(kind: &mut MainTabKind, scroll: usize) {
    match kind {
        MainTabKind::Task(run) => run.output.content_scroll = scroll,
        MainTabKind::ActiveTask(run) => run.output.content_scroll = scroll,
        _ => {}
    }
}

pub(super) fn artifact_name_is_transcript(value: &str) -> bool {
    let normalized = value.replace('\\', "/").to_ascii_lowercase();
    let name = normalized.rsplit('/').next().unwrap_or(normalized.as_str());
    name == "transcript.md"
        || name == "classification.md"
        || name == "labeling.md"
        || name.ends_with("-transcript.md")
}

pub(super) fn task_step_executor_label(
    run: &RecentTask,
    step: &crate::artifacts::StepTaskMetadata,
) -> String {
    if let Some(graph_step) = run
        .metadata
        .graph
        .as_ref()
        .and_then(|graph| graph.step(&step.id))
    {
        return match graph_step.kind {
            StepKind::Harness => step
                .harness
                .or(Some(graph_step.harness))
                .map(|harness| harness.display_name().to_owned())
                .unwrap_or_else(|| "Harness".to_owned()),
            StepKind::Tool { .. } => "Tool".to_owned(),
            StepKind::AskUser { .. } => "User input".to_owned(),
        };
    }

    step.harness
        .map(|harness| harness.display_name().to_owned())
        .unwrap_or_else(|| "Tool".to_owned())
}

pub(super) fn active_task_tab(
    task_key: Option<TaskKey>,
    workflow_id: String,
    task_id: Option<Uuid>,
) -> ActiveTaskTab {
    ActiveTaskTab {
        task_key,
        workflow_id,
        task_id,
        selected_step: 0,
        output: TaskOutputViewState::active_default(),
        output_selection_locked: false,
        follow_tail: true,
    }
}

impl TuiApp {
    pub(super) fn tab_title(&self, tab: &MainTab) -> String {
        if tab.preview {
            return format!("~ {}", tab.title());
        }
        match &tab.kind {
            MainTabKind::Task(run) => self
                .recent_task(run.task_id)
                .map(|recent| format!("Artifacts: {}", self.projected_task_display_name(recent)))
                .unwrap_or_else(|| format!("Artifacts: {}", short_task_id(run.task_id))),
            MainTabKind::ActiveTask(run) => run
                .task_id
                .and_then(|task_id| self.recent_task(task_id))
                .map_or_else(
                    || {
                        run.task_key
                            .and_then(|task_key| self.active_tasks.get(&task_key))
                            .map(|active| {
                                format!("Running: {}", active_task_display_name(active, None))
                            })
                            .unwrap_or_else(|| {
                                format!("Running: {}", task_title_display(&run.workflow_id))
                            })
                    },
                    |recent| format!("Task: {}", self.projected_task_display_name(recent)),
                ),
            MainTabKind::CodexSession(tab) => {
                let title = agent_session_tab_title(
                    self.icon_mode,
                    codex_session_agent_state(tab),
                    &tab.title,
                );
                if !tab.opencode_background.dialogs.is_empty() {
                    format!("{title} ?")
                } else if tab.opencode_background.has_active() {
                    format!("{title} ●")
                } else {
                    title
                }
            }
            MainTabKind::BacklogDetail(detail) => self
                .backlog_items
                .iter()
                .find(|item| item.id == detail.item_id)
                .map(|item| backlog_detail_tab_label(&item.title))
                .unwrap_or_else(|| tab.title()),
            MainTabKind::Process(tab) => process_tab_strip_title(self.icon_mode, tab),
            _ => tab.title(),
        }
    }
}

impl TaskTab {
    pub(super) fn output(task_id: Uuid) -> Self {
        Self {
            task_id,
            output: TaskOutputViewState::saved_default(),
        }
    }
}

fn tab_displays_task(tab: &MainTab, task_id: Uuid) -> bool {
    matches!(&tab.kind, MainTabKind::Task(run) if run.task_id == task_id)
        || matches!(&tab.kind, MainTabKind::ActiveTask(run) if run.task_id == Some(task_id))
}

/// Output view state of a Task or ActiveTask tab, plus the ActiveTask
/// selection lock.
fn task_output_view_mut(
    kind: &mut MainTabKind,
) -> Option<(&mut TaskOutputViewState, Option<&mut bool>)> {
    match kind {
        MainTabKind::Task(run) => Some((&mut run.output, None)),
        MainTabKind::ActiveTask(run) => {
            Some((&mut run.output, Some(&mut run.output_selection_locked)))
        }
        _ => None,
    }
}

fn detail_tab_state(kind: &MainTabKind) -> Option<(Option<Uuid>, usize)> {
    match kind {
        MainTabKind::ActiveTask(run) => Some((run.task_id, run.selected_step)),
        _ => None,
    }
}

fn blocked_step_error(metadata: &TaskMetadata) -> Option<&str> {
    let latest_blocked = metadata.steps.iter().rev().find(|step| {
        step.status == crate::artifacts::StepStatus::Blocked
            && step.error.as_deref().is_some_and(|error| !error.is_empty())
    });
    match metadata.status {
        TaskStatus::Blocked => latest_blocked
            .or_else(|| {
                metadata
                    .steps
                    .iter()
                    .rev()
                    .find(|step| step.error.as_deref().is_some_and(|error| !error.is_empty()))
            })
            .and_then(|step| step.error.as_deref()),
        TaskStatus::Stopped => latest_blocked.and_then(|step| step.error.as_deref()),
        _ => None,
    }
}

impl TuiApp {
    fn task_output_notice(
        &self,
        area: Rect,
        task: Option<&RecentTask>,
        selected_entry: Option<&TaskOutputEntry>,
    ) -> (Rect, Option<(String, Rect)>) {
        let Some(task) = task else {
            return (area, None);
        };
        let active = self
            .active_task_key_for_task_id(task.metadata.id)
            .and_then(|key| self.active_tasks.get(&key));
        let is_starting = active.is_some_and(|active| self.task_is_starting(active, Some(task)));
        let restoring_worktree = is_starting && task_is_restoring_worktree(task);
        let pre_step_running = active.is_some_and(|active| active.has_worker())
            && task.metadata.status == TaskStatus::Running
            && !task.metadata.steps.iter().any(|step| {
                matches!(
                    step.status,
                    crate::artifacts::StepStatus::Running
                        | crate::artifacts::StepStatus::WaitingForUser
                )
            });
        let startup = is_starting || pre_step_running;
        let mut lines = Vec::new();
        if startup && !matches!(selected_entry, Some(TaskOutputEntry::LiveTranscript { .. })) {
            lines.push(if restoring_worktree {
                "Restoring saved worktree...".to_owned()
            } else {
                "Starting task...".to_owned()
            });
        }
        if let Some(wait) = self
            .dashboard_task_projections
            .get(&task.metadata.id)
            .and_then(|p| p.git_wait.as_deref())
        {
            lines.push(sanitize_plain_text(wait));
        }
        if !startup {
            if let Some(error) = blocked_step_error(&task.metadata) {
                lines.push(format!("Blocked: {}", sanitize_plain_text(error)));
            }
            if let Some(saved) = &task.metadata.worktree_recovery {
                lines.push(format!("Recovery folder: {}", saved.folder));
            }
            if let Some(error) = &task.metadata.worktree_recovery_error {
                lines.push(format!("Worktree recovery: {}", sanitize_plain_text(error)));
            }
        }
        if lines.is_empty() {
            return (area, None);
        }
        let height = lines
            .iter()
            .map(|line| display_width(line).div_ceil(usize::from(area.width.max(1))) + 1)
            .sum::<usize>();
        let height = height.min(usize::from(area.height.saturating_sub(3))) as u16;
        let [notice, content] =
            Layout::vertical([Constraint::Length(height), Constraint::Min(0)]).areas(area);
        (content, Some((lines.join("\n"), notice)))
    }
}

fn task_output_split_layout(area: Rect) -> Option<(Rect, Rect)> {
    let max_list = area.width.saturating_sub(TASK_OUTPUT_CONTENT_MIN_WIDTH);
    if max_list < TASK_OUTPUT_LIST_MIN_WIDTH {
        return None;
    }
    let desired = area
        .width
        .saturating_mul(24)
        .checked_div(100)
        .unwrap_or(TASK_OUTPUT_LIST_MIN_WIDTH);
    let list_width = desired
        .clamp(TASK_OUTPUT_LIST_MIN_WIDTH, TASK_OUTPUT_LIST_MAX_WIDTH)
        .min(max_list);
    let chunks = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Length(list_width),
            Constraint::Min(TASK_OUTPUT_CONTENT_MIN_WIDTH),
        ])
        .split(area);
    Some((chunks[0], chunks[1]))
}

fn task_output_transcript_content_area(area: Rect) -> Rect {
    task_output_split_layout(area)
        .map(|(_, content)| inner_panel_rect(content))
        .unwrap_or_else(|| inner_panel_rect(area))
}

#[cfg(test)]
mod task_event_batching_tests {
    use super::*;

    fn stdout_event(chunk: impl Into<String>) -> TaskEvent {
        TaskEvent::Harness(crate::harness_adapters::HarnessStreamEvent::Stdout {
            step_id: "plan".to_owned(),
            chunk: chunk.into(),
        })
    }

    fn semantic_event(body: impl Into<String>) -> TaskEvent {
        TaskEvent::Harness(
            crate::harness_adapters::HarnessStreamEvent::SemanticTranscript {
                step_id: "plan".to_owned(),
                event: crate::artifacts::TranscriptEvent::agent(body),
            },
        )
    }

    fn question_event() -> TaskEvent {
        TaskEvent::Harness(crate::harness_adapters::HarnessStreamEvent::UserQuestion {
            step_id: "plan".to_owned(),
            batch: crate::harness_adapters::HarnessUserQuestion {
                explain: None,
                question: "continue?".to_owned(),
                options: Vec::new(),
                kind: HarnessQuestionKind::Clarification,
                restored_indices: Vec::new(),
            }
            .into(),
        })
    }

    fn event_stdout_chunks(events: &[TaskEvent]) -> Vec<String> {
        events
            .iter()
            .filter_map(|event| match event {
                TaskEvent::Harness(crate::harness_adapters::HarnessStreamEvent::Stdout {
                    chunk,
                    ..
                }) => Some(chunk.clone()),
                _ => None,
            })
            .collect()
    }

    async fn next_task_message(rx: &mut mpsc::UnboundedReceiver<TuiMessage>) -> TuiTaskMessage {
        match tokio::time::timeout(Duration::from_secs(1), rx.recv())
            .await
            .expect("message before timeout")
            .expect("message")
        {
            TuiMessage::Task(message) => message,
            _ => panic!("expected task message"),
        }
    }

    #[test]
    fn task_event_batcher_preserves_order_and_deadline() {
        let now = Instant::now();
        let mut batcher = TaskEventBatcher::default();

        assert!(batcher.push_at(stdout_event("first"), now).is_none());
        assert!(
            batcher
                .push_at(semantic_event("second"), now + Duration::from_millis(1))
                .is_none()
        );

        assert_eq!(
            batcher.flush_deadline(),
            Some(now + TASK_EVENT_BATCH_WINDOW)
        );
        let events = batcher.flush();
        assert!(matches!(
            &events[0],
            TaskEvent::Harness(crate::harness_adapters::HarnessStreamEvent::Stdout {
                chunk,
                ..
            }) if chunk == "first"
        ));
        assert!(matches!(
            &events[1],
            TaskEvent::Harness(crate::harness_adapters::HarnessStreamEvent::SemanticTranscript {
                event,
                ..
            }) if event.body() == "second"
        ));
    }

    #[test]
    fn task_event_batcher_flushes_on_event_threshold() {
        let now = Instant::now();
        let mut batcher = TaskEventBatcher::default();
        let mut flushed = None;
        for index in 0..TASK_EVENT_BATCH_EVENT_CAP {
            flushed = batcher.push_at(stdout_event(index.to_string()), now);
        }

        let events = flushed.expect("event cap flushes");
        assert_eq!(events.len(), TASK_EVENT_BATCH_EVENT_CAP);
        assert_eq!(event_stdout_chunks(&events).first().unwrap(), "0");
        assert_eq!(
            event_stdout_chunks(&events).last().unwrap(),
            &(TASK_EVENT_BATCH_EVENT_CAP - 1).to_string()
        );
        assert!(!batcher.has_pending());
    }

    #[test]
    fn task_event_batcher_flushes_on_byte_threshold() {
        let mut batcher = TaskEventBatcher::default();
        let events = batcher
            .push_at(
                stdout_event("x".repeat(TASK_EVENT_BATCH_BYTE_CAP)),
                Instant::now(),
            )
            .expect("byte cap flushes");

        assert_eq!(events.len(), 1);
        assert!(!batcher.has_pending());
    }

    #[tokio::test]
    async fn task_event_forwarder_flushes_before_immediate_events() {
        let (event_tx, event_rx) = mpsc::unbounded_channel();
        let (app_tx, mut app_rx) = mpsc::unbounded_channel();
        let handle = tokio::spawn(forward_batched_task_events(7, event_rx, app_tx));

        event_tx.send(stdout_event("first")).unwrap();
        event_tx.send(semantic_event("second")).unwrap();
        let retry = TaskEvent::Harness(crate::harness_adapters::HarnessStreamEvent::RateLimit {
            step_id: "plan".into(),
            started_at: Some(Instant::now()),
        });
        event_tx.send(retry.clone()).unwrap();
        event_tx.send(question_event()).unwrap();
        drop(event_tx);
        handle.await.unwrap();

        let first = next_task_message(&mut app_rx).await;
        assert!(matches!(
            next_task_message(&mut app_rx).await,
            TuiTaskMessage::Event { task_key: 7, event } if event == retry
        ));
        let second = next_task_message(&mut app_rx).await;
        assert!(matches!(
            first,
            TuiTaskMessage::Events {
                task_key: 7,
                ref events
            } if events.len() == 2
        ));
        assert!(matches!(
            second,
            TuiTaskMessage::Event {
                task_key: 7,
                event: TaskEvent::Harness(
                    crate::harness_adapters::HarnessStreamEvent::UserQuestion { .. }
                )
            }
        ));
        assert!(app_rx.try_recv().is_err());
    }

    #[tokio::test]
    async fn task_event_forwarder_flushes_on_channel_close() {
        let (event_tx, event_rx) = mpsc::unbounded_channel();
        let (app_tx, mut app_rx) = mpsc::unbounded_channel();
        let handle = tokio::spawn(forward_batched_task_events(9, event_rx, app_tx));

        event_tx.send(stdout_event("tail")).unwrap();
        drop(event_tx);
        handle.await.unwrap();

        assert!(matches!(
            next_task_message(&mut app_rx).await,
            TuiTaskMessage::Events {
                task_key: 9,
                ref events
            } if event_stdout_chunks(events) == vec!["tail".to_owned()]
        ));
        assert!(app_rx.try_recv().is_err());
    }

    #[test]
    fn blocked_step_error_selects_latest_blocked_error_in_memory() {
        use crate::artifacts::{StepStatus, StepTaskMetadata};
        use crate::workflows::types::{HarnessKind, PermissionPosture, Step, StepMode};
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let step = Step::harness_markdown(
            "implement",
            HarnessKind::FakeCodex,
            "implement",
            Vec::new(),
            StepMode::Mutating,
            Duration::from_secs(1),
            PermissionPosture::WorkspaceWrite,
        )
        .unwrap();
        let mut metadata =
            TaskMetadata::new("test", root, None, crate::artifacts::TaskKind::Workflow, 1);
        let mut blocked = StepTaskMetadata::pending(&step);
        blocked.status = StepStatus::Blocked;
        blocked.error = Some("patch capture rejected 9000 paths".into());
        metadata.steps.push(blocked);

        metadata.status = TaskStatus::Blocked;
        assert_eq!(
            blocked_step_error(&metadata),
            Some("patch capture rejected 9000 paths")
        );
        metadata.status = TaskStatus::Stopped;
        assert_eq!(
            blocked_step_error(&metadata),
            Some("patch capture rejected 9000 paths")
        );
        metadata.status = TaskStatus::Completed;
        assert_eq!(blocked_step_error(&metadata), None);

        metadata.status = TaskStatus::Blocked;
        metadata.steps[0].status = StepStatus::Failed;
        metadata.steps[0].error = Some("fallback failure".into());
        assert_eq!(blocked_step_error(&metadata), Some("fallback failure"));
        metadata.status = TaskStatus::Stopped;
        assert_eq!(blocked_step_error(&metadata), None);
    }

    #[test]
    fn task_output_notice_shows_blocked_step_error_and_recovery_folder_without_io() {
        use crate::artifacts::{BlockedWorktreeRecovery, StepStatus, StepTaskMetadata};
        use crate::workflows::types::{HarnessKind, PermissionPosture, Step, StepMode};
        let (_temp, root) = crate::test_support::temp_git_repo();
        let app = crate::tui::tests::test_app(root.clone());
        let step = Step::harness_markdown(
            "implement",
            HarnessKind::FakeCodex,
            "implement",
            Vec::new(),
            StepMode::Mutating,
            Duration::from_secs(1),
            PermissionPosture::WorkspaceWrite,
        )
        .unwrap();
        let mut metadata = TaskMetadata::new(
            "test",
            root.clone(),
            None,
            crate::artifacts::TaskKind::Workflow,
            1,
        );
        metadata.status = TaskStatus::Blocked;
        let mut blocked = StepTaskMetadata::pending(&step);
        blocked.status = StepStatus::Blocked;
        blocked.error =
            Some("patch capture rejected 30000 bytes with \u{1b}[31mcontrol\u{1b}[0m".into());
        metadata.steps.push(blocked);
        metadata.worktree_recovery = Some(BlockedWorktreeRecovery {
            folder: root.join(".forgra/tasks/run/files"),
            steps: vec!["implement".into()],
            pending_release: None,
            release_step: None,
            restore_step: None,
            restore_in_progress: false,
        });
        let run = RecentTask {
            metadata,
            task_dir: root.join(".forgra/tasks/run"),
        };
        let area = Rect::new(0, 0, 80, 24);

        let guard = crate::tui::guarded_fs::forbid_io();
        let (_, notice) = app.task_output_notice(area, Some(&run), None);
        drop(guard);
        let (text, _) = notice.expect("blocked notice");
        assert!(
            text.contains("Blocked: patch capture rejected 30000 bytes with control"),
            "{text}"
        );
        assert!(text.contains("Recovery folder:"), "{text}");

        let mut stopped = run.clone();
        stopped.metadata.status = TaskStatus::Stopped;
        let guard = crate::tui::guarded_fs::forbid_io();
        let (_, notice) = app.task_output_notice(area, Some(&stopped), None);
        drop(guard);
        let (text, _) = notice.expect("stopped notice");
        assert!(text.contains("Blocked: patch capture rejected"), "{text}");
        assert!(text.contains("Recovery folder:"), "{text}");
    }

    fn notice_test_run(root: &Utf8Path, restore_in_progress: bool) -> RecentTask {
        use crate::artifacts::{BlockedWorktreeRecovery, StepStatus, StepTaskMetadata};
        use crate::workflows::types::{HarnessKind, PermissionPosture, Step, StepMode};
        let step = Step::harness_markdown(
            "implement",
            HarnessKind::FakeCodex,
            "implement",
            Vec::new(),
            StepMode::Mutating,
            Duration::from_secs(1),
            PermissionPosture::WorkspaceWrite,
        )
        .unwrap();
        let mut metadata = TaskMetadata::new(
            "test",
            root.to_path_buf(),
            None,
            crate::artifacts::TaskKind::Workflow,
            1,
        );
        metadata.status = TaskStatus::Blocked;
        let mut blocked = StepTaskMetadata::pending(&step);
        blocked.status = StepStatus::Blocked;
        blocked.error = Some("patch capture rejected".into());
        metadata.steps.push(blocked);
        metadata.worktree_recovery = Some(BlockedWorktreeRecovery {
            folder: root.join(".forgra/tasks/run/files"),
            steps: vec!["implement".into()],
            pending_release: None,
            release_step: None,
            restore_step: None,
            restore_in_progress,
        });
        RecentTask {
            metadata,
            task_dir: root.join(".forgra/tasks/run"),
        }
    }

    #[test]
    fn task_output_notice_shows_restoring_and_starting_cues_without_io() {
        let (_temp, root) = crate::test_support::temp_git_repo();
        let mut app = crate::tui::tests::test_app(root.clone());
        let run = notice_test_run(&root, true);
        let task_id = run.metadata.id;
        app.recent_tasks = vec![run.clone()];
        let key = app.allocate_task_key();
        let mut active = ActiveTask::queued(
            task_id,
            run.task_dir.clone(),
            "test".into(),
            None,
            None,
            HarnessTerminalSize::default(),
            false,
        );
        active.live_answer_sender = Some(mpsc::unbounded_channel().0);
        app.active_tasks.insert(key, active);
        let area = Rect::new(0, 0, 80, 24);
        let live_entry = TaskOutputEntry::LiveTranscript {
            step_id: "task".into(),
            path: None,
        };

        {
            let _guard = crate::tui::guarded_fs::forbid_io();
            let (_, notice) = app.task_output_notice(area, Some(&run), None);
            let (text, _) = notice.expect("restoring notice");
            assert_eq!(text, "Restoring saved worktree...");
            assert!(!text.contains("Blocked:"), "{text}");
            assert!(!text.contains("Recovery folder:"), "{text}");
            let (_, live_notice) = app.task_output_notice(area, Some(&run), Some(&live_entry));
            assert!(live_notice.is_none(), "live transcript omits banner");
        }

        let mut capturing = run.clone();
        capturing
            .metadata
            .worktree_recovery
            .as_mut()
            .unwrap()
            .restore_in_progress = false;
        {
            let _guard = crate::tui::guarded_fs::forbid_io();
            let (_, notice) = app.task_output_notice(area, Some(&capturing), None);
            let (text, _) = notice.expect("capture notice");
            assert!(text.contains("Blocked: patch capture rejected"), "{text}");
            assert!(text.contains("Recovery folder:"), "{text}");
            assert!(!text.contains("Starting task..."), "{text}");
        }

        let mut queued = run.clone();
        queued.metadata.status = TaskStatus::Queued;
        queued.metadata.worktree_recovery = None;
        {
            let _guard = crate::tui::guarded_fs::forbid_io();
            let (_, notice) = app.task_output_notice(area, Some(&queued), None);
            let (text, _) = notice.expect("queued starting notice");
            assert_eq!(text, "Starting task...");
        }

        let mut running = run.clone();
        running.metadata.status = TaskStatus::Running;
        running.metadata.worktree_recovery = None;
        {
            let _guard = crate::tui::guarded_fs::forbid_io();
            let (_, notice) = app.task_output_notice(area, Some(&running), None);
            let (text, _) = notice.expect("running starting notice");
            assert_eq!(text, "Starting task...");
        }

        let mut step_running = running.clone();
        step_running.metadata.steps[0].status = crate::artifacts::StepStatus::Running;
        step_running.metadata.steps[0].error = None;
        {
            let _guard = crate::tui::guarded_fs::forbid_io();
            let (_, notice) = app.task_output_notice(area, Some(&step_running), None);
            assert!(notice.is_none(), "banner clears once a step runs");
        }

        app.active_tasks.get_mut(&key).unwrap().worker_exited = true;
        {
            let _guard = crate::tui::guarded_fs::forbid_io();
            let (_, notice) = app.task_output_notice(area, Some(&run), None);
            let (text, _) = notice.expect("blocked notice after worker exit");
            assert!(text.contains("Blocked: patch capture rejected"), "{text}");
            assert!(text.contains("Recovery folder:"), "{text}");
            assert!(!text.contains("Restoring saved worktree..."), "{text}");
        }
    }

    #[test]
    fn resume_queued_status_preserves_started_and_limit_confirmation_states() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let mut app = crate::tui::tests::test_app(root.clone());
        let metadata = TaskMetadata::new(
            "queued",
            root.clone(),
            None,
            crate::artifacts::TaskKind::Workflow,
            1,
        );
        let task_id = metadata.id;
        let mut queued = RecentTask {
            metadata,
            task_dir: root.join(".forgra/tasks/queued"),
        };
        queued.metadata.status = TaskStatus::Queued;
        app.recent_tasks = vec![queued.clone()];

        app.status_message = None;
        app.set_resume_queued_status_if_not_started(task_id);
        assert_eq!(app.status_message, Some(format!("queued resume {task_id}")));

        let key = app.allocate_task_key();
        let mut active = ActiveTask::queued(
            task_id,
            queued.task_dir.clone(),
            "test".into(),
            None,
            None,
            HarnessTerminalSize::default(),
            false,
        );
        active.live_answer_sender = Some(mpsc::unbounded_channel().0);
        app.active_tasks.insert(key, active);
        app.status_message = Some(format!("checking task {task_id}"));
        app.set_resume_queued_status_if_not_started(task_id);
        assert_eq!(app.status_message, Some(format!("checking task {task_id}")));

        let active = app.active_tasks.get_mut(&key).unwrap();
        active.live_answer_sender = None;
        active.pending_limit_risk_confirmation = Some("limit risk".into());
        app.status_message = Some(format!("task {task_id} waiting for limit confirmation"));
        app.set_resume_queued_status_if_not_started(task_id);
        assert_eq!(
            app.status_message,
            Some(format!("task {task_id} waiting for limit confirmation"))
        );

        app.recent_tasks[0].metadata.status = TaskStatus::Stopped;
        app.active_tasks.clear();
        app.status_message = Some("task failed to start".into());
        app.set_resume_queued_status_if_not_started(task_id);
        assert_eq!(app.status_message.as_deref(), Some("task failed to start"));
    }

    #[test]
    fn current_terminal_title_counts_includes_starting_and_restoring_tasks() {
        let (_temp, root) = crate::test_support::temp_git_repo();
        let mut app = crate::tui::tests::test_app(root.clone());
        let mut queued_metadata = TaskMetadata::new(
            "queued",
            root.clone(),
            None,
            crate::artifacts::TaskKind::Workflow,
            1,
        );
        queued_metadata.status = TaskStatus::Queued;
        let queued = RecentTask {
            metadata: queued_metadata,
            task_dir: root.join(".forgra/tasks/queued"),
        };
        let restoring = notice_test_run(&root, true);
        app.recent_tasks = vec![queued.clone(), restoring.clone()];

        let key_queued = app.allocate_task_key();
        let mut active_queued = ActiveTask::queued(
            queued.metadata.id,
            queued.task_dir.clone(),
            "test".into(),
            None,
            None,
            HarnessTerminalSize::default(),
            false,
        );
        active_queued.live_answer_sender = Some(mpsc::unbounded_channel().0);
        app.active_tasks.insert(key_queued, active_queued);
        let key_restoring = app.allocate_task_key();
        let mut active_restoring = ActiveTask::queued(
            restoring.metadata.id,
            restoring.task_dir.clone(),
            "test".into(),
            None,
            None,
            HarnessTerminalSize::default(),
            false,
        );
        active_restoring.live_answer_sender = Some(mpsc::unbounded_channel().0);
        app.active_tasks.insert(key_restoring, active_restoring);

        assert_eq!(
            crate::tui::terminal_title::format_terminal_title(app.current_terminal_title_counts()),
            "Forgra \u{2014} 2 running"
        );
        assert_eq!(
            app.footer_task_status(),
            Some(("running 2".to_owned(), FooterTone::Accent))
        );

        app.active_tasks
            .get_mut(&key_queued)
            .unwrap()
            .live_answer_sender = None;
        app.active_tasks
            .get_mut(&key_restoring)
            .unwrap()
            .live_answer_sender = None;
        assert_eq!(
            crate::tui::terminal_title::format_terminal_title(app.current_terminal_title_counts()),
            "Forgra \u{2014} 1 queued"
        );
        assert_eq!(app.footer_task_status(), None);

        let key_unprojected = app.allocate_task_key();
        let mut active_unprojected = ActiveTask::queued(
            Uuid::new_v4(),
            root.join(".forgra/tasks/unprojected"),
            "test".into(),
            None,
            None,
            HarnessTerminalSize::default(),
            false,
        );
        active_unprojected.live_answer_sender = Some(mpsc::unbounded_channel().0);
        app.active_tasks.insert(key_unprojected, active_unprojected);
        assert_eq!(
            crate::tui::terminal_title::format_terminal_title(app.current_terminal_title_counts()),
            "Forgra \u{2014} 1 running, 1 queued"
        );
        assert_eq!(
            app.footer_task_status(),
            Some(("running 1".to_owned(), FooterTone::Accent))
        );
    }
}
