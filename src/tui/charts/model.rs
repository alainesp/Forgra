use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::artifacts::TaskStatus;
use crate::tui::model_labels::model_labels;
use crate::tui::step_display_name;
use crate::tui::task_cost::{format_tokens, format_usd_estimate};
use crate::ui_model::SemanticTone;

use super::aggregation::task_status_id;
use super::calendar::Period;
use super::{
    ChartFilterOptions, ChartLocStats, ChartsAggregation, ChartsState, ChartsTaskRow, ChartsTotals,
    SourceLocStatus, display_token_total, format_chart_cost_flags, format_code_churn_rate,
    format_cost_bucket_range, format_date, format_defect_density, format_duration_ms,
    format_loc_stats, format_source_loc, format_tilde_usd, selection_summary, short_task_id,
    uncached_read_tokens,
};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(in crate::tui) enum ChartsTimeFilter {
    Last24h,
    #[default]
    Last7d,
    Last30d,
    Last90d,
    All,
}

impl ChartsTimeFilter {
    pub(super) const ALL: [Self; 5] = [
        Self::Last24h,
        Self::Last7d,
        Self::Last30d,
        Self::Last90d,
        Self::All,
    ];

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Last24h => "24h",
            Self::Last7d => "7d",
            Self::Last30d => "30d",
            Self::Last90d => "90d",
            Self::All => "All time",
        }
    }

    pub(super) fn picker_label(self) -> &'static str {
        match self {
            Self::Last24h => "24h   Hourly",
            Self::Last7d => "7d    Daily",
            Self::Last30d => "30d   Daily",
            Self::Last90d => "90d   Weekly",
            Self::All => "All time   Monthly",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::tui) struct ChartsFilterState {
    #[serde(default)]
    pub(in crate::tui) time: ChartsTimeFilter,
    #[serde(default)]
    pub(in crate::tui) workflows: BTreeSet<String>,
    #[serde(default)]
    pub(in crate::tui) statuses: BTreeSet<String>,
    #[serde(default)]
    pub(in crate::tui) harnesses: BTreeSet<String>,
    #[serde(default)]
    pub(in crate::tui) models: BTreeSet<String>,
}

impl Default for ChartsFilterState {
    fn default() -> Self {
        Self {
            time: ChartsTimeFilter::Last7d,
            workflows: BTreeSet::new(),
            statuses: BTreeSet::new(),
            harnesses: BTreeSet::new(),
            models: BTreeSet::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) enum ChartsFilterKind {
    Time,
    Workflow,
    Status,
    Harness,
    Model,
}

impl ChartsFilterKind {
    pub(super) fn as_set_filter(self) -> Option<ChartsSetFilterKind> {
        ChartsSetFilterKind::ALL
            .into_iter()
            .find(|filter| filter.filter_kind() == self)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) enum ChartsSetFilterKind {
    Workflow,
    Status,
    Harness,
    Model,
}

impl ChartsSetFilterKind {
    pub(super) const ALL: [Self; 4] = [Self::Workflow, Self::Status, Self::Harness, Self::Model];

    pub(super) fn filter_kind(self) -> ChartsFilterKind {
        match self {
            Self::Workflow => ChartsFilterKind::Workflow,
            Self::Status => ChartsFilterKind::Status,
            Self::Harness => ChartsFilterKind::Harness,
            Self::Model => ChartsFilterKind::Model,
        }
    }

    pub(super) fn title(self) -> &'static str {
        match self {
            Self::Workflow => "Workflow",
            Self::Status => "Status",
            Self::Harness => "Harness",
            Self::Model => "Model",
        }
    }

    pub(super) fn options(self, options: &ChartFilterOptions) -> &[String] {
        match self {
            Self::Workflow => &options.workflows,
            Self::Status => &options.statuses,
            Self::Harness => &options.harnesses,
            Self::Model => &options.models,
        }
    }

    pub(super) fn selection(self, filters: &ChartsFilterState) -> &BTreeSet<String> {
        match self {
            Self::Workflow => &filters.workflows,
            Self::Status => &filters.statuses,
            Self::Harness => &filters.harnesses,
            Self::Model => &filters.models,
        }
    }

    pub(super) fn selection_mut(self, filters: &mut ChartsFilterState) -> &mut BTreeSet<String> {
        match self {
            Self::Workflow => &mut filters.workflows,
            Self::Status => &mut filters.statuses,
            Self::Harness => &mut filters.harnesses,
            Self::Model => &mut filters.models,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(in crate::tui) enum ChartView {
    #[default]
    Trends,
    Breakdown,
    Tasks,
    Code,
}

impl ChartView {
    pub(super) const ALL: [Self; 4] = [Self::Trends, Self::Breakdown, Self::Tasks, Self::Code];

    pub(super) fn full_label(self) -> &'static str {
        match self {
            Self::Trends => "Trends",
            Self::Breakdown => "Breakdown",
            Self::Tasks => "Tasks",
            Self::Code => "Code",
        }
    }

    pub(super) fn medium_label(self) -> &'static str {
        match self {
            Self::Trends => "Trend",
            Self::Breakdown => "Mix",
            Self::Tasks => "List",
            Self::Code => "LOC",
        }
    }

    pub(super) fn short_label(self) -> &'static str {
        match self {
            Self::Trends => "Tr",
            Self::Breakdown => "Br",
            Self::Tasks => "Ta",
            Self::Code => "Co",
        }
    }
}

#[derive(Debug, Clone, Default)]
pub(in crate::tui) struct Navigation {
    pub(in crate::tui) view: ChartView,
    pub(super) period: Option<OffsetDateTime>,
    pub(super) drilled: bool,
    pub(super) row: usize,
    pub(super) page: usize,
    pub(super) rows: usize,
    pub(super) detail: usize,
    pub(super) max_detail: usize,
    pub(super) task: Option<Uuid>,
    pub(super) step: Option<String>,
}

impl Navigation {
    pub(super) fn period_index(&self, data: &ChartsAggregation) -> usize {
        self.period
            .map_or(data.periods.len().saturating_sub(1), |start| {
                data.periods
                    .partition_point(|period| period.start <= start)
                    .saturating_sub(1)
            })
    }

    pub(super) fn tasks<'a>(&self, data: &'a ChartsAggregation) -> &'a [ChartsTaskRow] {
        if self.drilled
            && let Some(period) = data.periods.get(self.period_index(data))
        {
            &period.tasks
        } else {
            &data.tasks
        }
    }

    pub(super) fn selected(&self, data: &ChartsAggregation) -> usize {
        match self.view {
            ChartView::Trends => self.period_index(data),
            ChartView::Tasks => self
                .task
                .and_then(|id| self.tasks(data).iter().position(|task| task.task_id == id))
                .unwrap_or(self.row)
                .min(self.tasks(data).len().saturating_sub(1)),
            ChartView::Breakdown => self
                .step
                .as_ref()
                .and_then(|id| {
                    data.step_cost_time
                        .iter()
                        .position(|step| &step.step_id == id)
                })
                .unwrap_or(self.row),
            ChartView::Code => self.row,
        }
    }
}

#[derive(Debug, Clone)]
pub(in crate::tui) struct ChartsPickerState {
    pub(in crate::tui) filter: ChartsSetFilterKind,
    pub(super) range: bool,
    pub(super) selected: usize,
    pub(super) draft: ChartsFilterState,
    pub(super) page: usize,
    // Keep click targets stable if a scan finishes during editing.
    pub(super) options: ChartFilterOptions,
}

impl ChartsPickerState {
    pub(super) fn change_group(&mut self, filter: ChartsSetFilterKind) {
        self.filter = filter;
        self.selected = filter
            .options(&self.options)
            .iter()
            .position(|value| filter.selection(&self.draft).contains(value))
            .unwrap_or(0);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) enum ChartPickerAction {
    Group(ChartsSetFilterKind),
    All,
    Reset,
    Apply,
    Cancel,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) enum ChartsNavDirection {
    Home,
    End,
    PageUp,
    PageDown,
    Up,
    Down,
    Left,
    Right,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(dead_code)] // Direct filter mutations are consumed by Wave 2 frontends and command tests.
pub(in crate::tui) enum ChartsFilterCommand {
    SetTimeRange(ChartsTimeFilter),
    ToggleWorkflow(String),
    ToggleStatus(String),
    ToggleHarness(String),
    ToggleModel(String),
    ClearFilterGroup(ChartsSetFilterKind),
    ClearFilters,
    SwitchView(ChartView),
    CycleView { forward: bool },
    SelectRow(usize),
    Navigate(ChartsNavDirection),
    Scroll(isize),
    ActivateSelected,
    ExitDrill,
    RequestRefresh,
    OpenPicker(ChartsFilterKind),
    PickerAction(ChartPickerAction),
    TogglePickerRow(usize),
    PickerNavigate(ChartsNavDirection),
    PickerCycleGroup { forward: bool },
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(in crate::tui) struct ChartsCommandOutcome {
    pub(in crate::tui) filters_changed: bool,
    pub(in crate::tui) request_refresh: bool,
    pub(in crate::tui) open_task: Option<Uuid>,
}

pub(in crate::tui) struct ChartsPresentationInput<'a> {
    pub(in crate::tui) ascii: bool,
    pub(in crate::tui) task_title: &'a dyn Fn(Uuid) -> Option<String>,
    pub(in crate::tui) codex_allowances: Option<[Option<f64>; 2]>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui) struct ChartsViewTab {
    pub(in crate::tui) view: ChartView,
    pub(in crate::tui) index: usize,
    pub(in crate::tui) full_label: &'static str,
    pub(in crate::tui) medium_label: &'static str,
    pub(in crate::tui) short_label: &'static str,
    pub(in crate::tui) selected: bool,
    pub(in crate::tui) tone: SemanticTone,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(dead_code)] // Structured chip fields are exposed for Wave 2 GUI frontends.
pub(in crate::tui) struct ChartsActiveFilterChip {
    pub(in crate::tui) kind: ChartsSetFilterKind,
    pub(in crate::tui) filter_kind: ChartsFilterKind,
    pub(in crate::tui) title: &'static str,
    pub(in crate::tui) summary: String,
    pub(in crate::tui) label: String,
    pub(in crate::tui) tone: SemanticTone,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(dead_code)] // Raw error string is exposed for Wave 2 GUI frontends.
pub(in crate::tui) struct ChartsErrorBanner {
    pub(in crate::tui) raw_error: String,
    pub(in crate::tui) display_text: String,
    pub(in crate::tui) tone: SemanticTone,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) enum ChartsEmptyKind {
    NoMatchingActivity,
    NoWorkflowHistory,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(dead_code)] // Empty kind is exposed for Wave 2 GUI frontends.
pub(in crate::tui) struct ChartsEmptyState {
    pub(in crate::tui) kind: ChartsEmptyKind,
    pub(in crate::tui) message: &'static str,
    pub(in crate::tui) tone: SemanticTone,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui) struct ChartsKpiCard {
    pub(in crate::tui) label: &'static str,
    pub(in crate::tui) value: String,
    pub(in crate::tui) label_tone: SemanticTone,
    pub(in crate::tui) value_tone: SemanticTone,
    pub(in crate::tui) emphasized: bool,
}

#[derive(Debug, Clone, PartialEq)]
#[allow(dead_code)] // Structured time-series fields are exposed for Wave 2 GUI chart widgets.
pub(in crate::tui) struct ChartsTimeSeriesPoint {
    pub(in crate::tui) index: usize,
    pub(in crate::tui) start: OffsetDateTime,
    pub(in crate::tui) tick_number: u8,
    pub(in crate::tui) label: String,
    pub(in crate::tui) partial: bool,
    pub(in crate::tui) newest: bool,
    pub(in crate::tui) selected: bool,
    pub(in crate::tui) cost_usd: f64,
    pub(in crate::tui) cost_text: String,
    pub(in crate::tui) cost_unknown: bool,
    pub(in crate::tui) cost_ratio: f64,
    pub(in crate::tui) tokens: u64,
    pub(in crate::tui) token_ratio: f64,
    pub(in crate::tui) unpriced_tokens: u64,
    pub(in crate::tui) task_count: usize,
    pub(in crate::tui) elapsed_ms: u64,
    pub(in crate::tui) exact_duration: String,
    pub(in crate::tui) cost_tone: SemanticTone,
    pub(in crate::tui) token_tone: SemanticTone,
}

#[derive(Debug, Clone, PartialEq)]
pub(in crate::tui) struct ChartsTrendsModel {
    pub(in crate::tui) selected_index: usize,
    pub(in crate::tui) cost_max_usd: f64,
    pub(in crate::tui) cost_scale_label: String,
    pub(in crate::tui) token_max: u64,
    pub(in crate::tui) token_scale_label: String,
    pub(in crate::tui) points: Vec<ChartsTimeSeriesPoint>,
    pub(in crate::tui) selected_readout: String,
    pub(in crate::tui) selected_readout_tone: SemanticTone,
}

#[derive(Debug, Clone, PartialEq)]
#[allow(dead_code)] // Structured step metrics are exposed for Wave 2 GUI breakdown tables.
pub(in crate::tui) struct ChartsStepTableRow {
    pub(in crate::tui) index: usize,
    pub(in crate::tui) step_id: String,
    pub(in crate::tui) display_name: String,
    pub(in crate::tui) cost_text: String,
    pub(in crate::tui) tokens_text: String,
    pub(in crate::tui) elapsed_text: String,
    pub(in crate::tui) known_cost_usd: f64,
    pub(in crate::tui) tokens: u64,
    pub(in crate::tui) unpriced_tokens: u64,
    pub(in crate::tui) elapsed_ms: u64,
    pub(in crate::tui) selected: bool,
    pub(in crate::tui) detail_text: String,
    pub(in crate::tui) tone: SemanticTone,
}

#[derive(Debug, Clone, PartialEq)]
#[allow(dead_code)] // Structured histogram fields are exposed for Wave 2 GUI chart widgets.
pub(in crate::tui) struct ChartsHistogramBarRow {
    pub(in crate::tui) range_label: String,
    pub(in crate::tui) lower_usd: f64,
    pub(in crate::tui) upper_usd: f64,
    pub(in crate::tui) count: usize,
    pub(in crate::tui) ratio: f64,
    pub(in crate::tui) total_cost_usd: f64,
    pub(in crate::tui) cost_text: String,
    pub(in crate::tui) tone: SemanticTone,
}

#[derive(Debug, Clone, PartialEq)]
#[allow(dead_code)] // Structured counts are exposed for Wave 2 GUI histogram views.
pub(in crate::tui) struct ChartsHistogramModel {
    pub(in crate::tui) title: String,
    pub(in crate::tui) title_tone: SemanticTone,
    pub(in crate::tui) no_known_cost_count: usize,
    pub(in crate::tui) max_count: usize,
    pub(in crate::tui) buckets: Vec<ChartsHistogramBarRow>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(dead_code)] // Structured token counters are exposed for Wave 2 GUI breakdown cards.
pub(in crate::tui) struct ChartsTokenMix {
    pub(in crate::tui) uncached_input: u64,
    pub(in crate::tui) cached_input: u64,
    pub(in crate::tui) cache_writes: u64,
    pub(in crate::tui) output: u64,
    pub(in crate::tui) unpriced_tokens: u64,
    pub(in crate::tui) summary: String,
    pub(in crate::tui) unpriced_label: String,
    pub(in crate::tui) unpriced_tone: SemanticTone,
}

#[derive(Debug, Clone, PartialEq)]
#[allow(dead_code)] // Structured allowance values are exposed for Wave 2 GUI cards.
pub(in crate::tui) struct ChartsCodexAllowances {
    pub(in crate::tui) heading: &'static str,
    pub(in crate::tui) five_hour_usd: Option<f64>,
    pub(in crate::tui) weekly_usd: Option<f64>,
    pub(in crate::tui) five_hour_text: String,
    pub(in crate::tui) weekly_text: String,
    pub(in crate::tui) summary_line: String,
    pub(in crate::tui) tone: SemanticTone,
}

#[derive(Debug, Clone, PartialEq)]
pub(in crate::tui) struct ChartsBreakdownModel {
    pub(in crate::tui) selected_row: usize,
    pub(in crate::tui) step_rows: Vec<ChartsStepTableRow>,
    pub(in crate::tui) histogram: ChartsHistogramModel,
    pub(in crate::tui) token_mix_heading: &'static str,
    pub(in crate::tui) token_mix: ChartsTokenMix,
    pub(in crate::tui) copilot_charges: Option<String>,
    pub(in crate::tui) codex_allowances: Option<ChartsCodexAllowances>,
}

#[derive(Debug, Clone, PartialEq)]
#[allow(dead_code)] // Structured task fields are exposed for Wave 2 GUI tables.
pub(in crate::tui) struct ChartsTaskTableRow {
    pub(in crate::tui) index: usize,
    pub(in crate::tui) task_id: Uuid,
    pub(in crate::tui) short_id: String,
    pub(in crate::tui) title: String,
    pub(in crate::tui) workflow_id: String,
    pub(in crate::tui) status: TaskStatus,
    pub(in crate::tui) status_id: &'static str,
    pub(in crate::tui) status_tone: SemanticTone,
    pub(in crate::tui) created_at: OffsetDateTime,
    pub(in crate::tui) created_date: String,
    pub(in crate::tui) cost_text: String,
    pub(in crate::tui) tokens_text: String,
    pub(in crate::tui) elapsed_text: String,
    pub(in crate::tui) known_cost_usd: f64,
    pub(in crate::tui) tokens: u64,
    pub(in crate::tui) unpriced_tokens: u64,
    pub(in crate::tui) elapsed_ms: u64,
    pub(in crate::tui) loc: Option<ChartLocStats>,
    pub(in crate::tui) loc_text: String,
    pub(in crate::tui) selected: bool,
    pub(in crate::tui) detail_text: String,
    pub(in crate::tui) row_tone: SemanticTone,
}

#[derive(Debug, Clone, PartialEq)]
#[allow(dead_code)] // Drilled state is exposed for Wave 2 GUI tables.
pub(in crate::tui) struct ChartsTasksModel {
    pub(in crate::tui) drilled: bool,
    pub(in crate::tui) selected_index: usize,
    pub(in crate::tui) empty_period_message: Option<&'static str>,
    pub(in crate::tui) rows: Vec<ChartsTaskTableRow>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(dead_code)] // Structured label/value pairs are exposed for Wave 2 GUI metric cards.
pub(in crate::tui) struct ChartsMetricRow {
    pub(in crate::tui) label: &'static str,
    pub(in crate::tui) value: String,
    pub(in crate::tui) display_line: String,
    pub(in crate::tui) tone: SemanticTone,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui) struct ChartsMetricSection {
    pub(in crate::tui) title: &'static str,
    pub(in crate::tui) title_tone: SemanticTone,
    pub(in crate::tui) rows: Vec<ChartsMetricRow>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(dead_code)] // Structured LOC/defect counters are exposed for Wave 2 GUI code views.
pub(in crate::tui) struct ChartsCodeModel {
    pub(in crate::tui) selected_row: usize,
    pub(in crate::tui) loc: ChartLocStats,
    pub(in crate::tui) missing_loc_tasks: usize,
    pub(in crate::tui) loc_unavailable: bool,
    pub(in crate::tui) source_loc: Option<u64>,
    pub(in crate::tui) defect_count: usize,
    pub(in crate::tui) sections: Vec<ChartsMetricSection>,
}

#[derive(Debug, Clone, PartialEq)]
pub(in crate::tui) enum ChartsPageBody {
    Loading,
    Empty,
    Trends(ChartsTrendsModel),
    Breakdown(Box<ChartsBreakdownModel>),
    Tasks(ChartsTasksModel),
    Code(ChartsCodeModel),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui) struct ChartsPickerGroupTab {
    pub(in crate::tui) kind: ChartsSetFilterKind,
    pub(in crate::tui) title: &'static str,
    pub(in crate::tui) selected: bool,
    pub(in crate::tui) tone: SemanticTone,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(dead_code)] // Structured entry fields are exposed for Wave 2 GUI filter pickers.
pub(in crate::tui) struct ChartsPickerEntryRow {
    pub(in crate::tui) index: usize,
    pub(in crate::tui) value: String,
    pub(in crate::tui) label: String,
    pub(in crate::tui) checked: bool,
    pub(in crate::tui) selected: bool,
    pub(in crate::tui) tone: SemanticTone,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(dead_code)] // Active group metadata is exposed for Wave 2 GUI filter pickers.
pub(in crate::tui) struct ChartsPickerModel {
    pub(in crate::tui) range: bool,
    pub(in crate::tui) active_group: ChartsSetFilterKind,
    pub(in crate::tui) selected: usize,
    pub(in crate::tui) all_selected: bool,
    pub(in crate::tui) groups: Vec<ChartsPickerGroupTab>,
    pub(in crate::tui) entries: Vec<ChartsPickerEntryRow>,
}

#[derive(Debug, Clone, PartialEq)]
#[allow(dead_code)] // Top-level metadata and picker snapshot are exposed for Wave 2 frontends.
pub(in crate::tui) struct ChartsPageModel {
    pub(in crate::tui) active_view: ChartView,
    pub(in crate::tui) views: [ChartsViewTab; 4],
    pub(in crate::tui) time_filter: ChartsTimeFilter,
    pub(in crate::tui) time_label: &'static str,
    pub(in crate::tui) active_filters: Vec<ChartsActiveFilterChip>,
    pub(in crate::tui) drilled: bool,
    pub(in crate::tui) drilled_period_label: Option<String>,
    pub(in crate::tui) has_tasks: bool,
    pub(in crate::tui) error: Option<ChartsErrorBanner>,
    pub(in crate::tui) loading: bool,
    pub(in crate::tui) empty_state: Option<ChartsEmptyState>,
    pub(in crate::tui) kpi_cards: Vec<ChartsKpiCard>,
    pub(in crate::tui) body: ChartsPageBody,
    pub(in crate::tui) picker: Option<ChartsPickerModel>,
}

pub(in crate::tui) fn build_charts_page_model(
    state: &ChartsState,
    input: &ChartsPresentationInput<'_>,
) -> ChartsPageModel {
    let active_view = state.nav.view;
    let views = ChartView::ALL.map(|view| {
        let index = view as usize + 1;
        ChartsViewTab {
            view,
            index,
            full_label: view.full_label(),
            medium_label: view.medium_label(),
            short_label: view.short_label(),
            selected: view == active_view,
            tone: SemanticTone::Accent,
        }
    });
    let active_filters = ChartsSetFilterKind::ALL
        .into_iter()
        .filter_map(|group| {
            let set = group.selection(&state.filters);
            if set.is_empty() {
                return None;
            }
            let summary = if group == ChartsSetFilterKind::Model {
                state.model_summary().to_owned()
            } else {
                selection_summary(set)
            };
            let title = group.title();
            Some(ChartsActiveFilterChip {
                kind: group,
                filter_kind: group.filter_kind(),
                title,
                label: format!("{title} {summary}"),
                summary,
                tone: SemanticTone::Accent,
            })
        })
        .collect();
    let error = state.error().map(|raw_error| ChartsErrorBanner {
        raw_error: raw_error.to_owned(),
        display_text: format!("Refresh failed. R retry   {raw_error}"),
        tone: SemanticTone::Error,
    });
    let picker = state.picker.as_ref().map(build_charts_picker_model);
    let Some(data) = state.cached_aggregation() else {
        let loading = error.is_none();
        return ChartsPageModel {
            active_view,
            views,
            time_filter: state.filters.time,
            time_label: state.filters.time.label(),
            active_filters,
            drilled: state.nav.drilled,
            drilled_period_label: None,
            has_tasks: false,
            error,
            loading,
            empty_state: None,
            kpi_cards: Vec::new(),
            body: if loading {
                ChartsPageBody::Loading
            } else {
                ChartsPageBody::Empty
            },
            picker,
        };
    };

    let has_tasks = !data.tasks.is_empty();
    let mut drilled_period_label = None;
    let kpi_cards = if state.nav.drilled
        && let Some(period) = data.periods.get(state.nav.period_index(data))
    {
        let period_index = state.nav.period_index(data);
        drilled_period_label = Some(period_label(
            period,
            state.filters.time,
            period_index + 1 == data.periods.len(),
        ));
        build_kpi_cards(&period.metrics, period.tasks.len(), input.ascii)
    } else if has_tasks {
        build_kpi_cards(&data.totals, data.tasks.len(), input.ascii)
    } else {
        Vec::new()
    };

    let empty_state = (!has_tasks).then_some(if data.history {
        ChartsEmptyState {
            kind: ChartsEmptyKind::NoMatchingActivity,
            message: "No matching activity. T change range or F reset filters.",
            tone: SemanticTone::Muted,
        }
    } else {
        ChartsEmptyState {
            kind: ChartsEmptyKind::NoWorkflowHistory,
            message: "No workflow history. Run a workflow to see usage.",
            tone: SemanticTone::Muted,
        }
    });

    let body = match active_view {
        ChartView::Trends if has_tasks => ChartsPageBody::Trends(build_trends_model(
            data,
            &state.nav,
            state.filters.time,
            input.ascii,
        )),
        ChartView::Breakdown => {
            ChartsPageBody::Breakdown(Box::new(build_breakdown_model(data, &state.nav, input)))
        }
        ChartView::Tasks if has_tasks => {
            ChartsPageBody::Tasks(build_tasks_model(data, &state.nav, input))
        }
        ChartView::Code => ChartsPageBody::Code(build_code_model(
            data,
            state.source_loc_status(),
            &state.nav,
            input.ascii,
        )),
        ChartView::Trends | ChartView::Tasks => ChartsPageBody::Empty,
    };

    ChartsPageModel {
        active_view,
        views,
        time_filter: state.filters.time,
        time_label: state.filters.time.label(),
        active_filters,
        drilled: state.nav.drilled,
        drilled_period_label,
        has_tasks,
        error,
        loading: false,
        empty_state,
        kpi_cards,
        body,
        picker,
    }
}

pub(in crate::tui) fn build_charts_picker_model(picker: &ChartsPickerState) -> ChartsPickerModel {
    let options = picker.filter.options(&picker.options);
    let set = picker.filter.selection(&picker.draft);
    let groups = if picker.range {
        Vec::new()
    } else {
        ChartsSetFilterKind::ALL
            .into_iter()
            .map(|kind| ChartsPickerGroupTab {
                kind,
                title: kind.title(),
                selected: kind == picker.filter,
                tone: SemanticTone::Accent,
            })
            .collect()
    };
    let entries = if picker.range {
        ChartsTimeFilter::ALL
            .into_iter()
            .enumerate()
            .map(|(index, time)| ChartsPickerEntryRow {
                index,
                value: time.label().to_owned(),
                label: time.picker_label().to_owned(),
                checked: picker.selected == index,
                selected: picker.selected == index,
                tone: SemanticTone::Default,
            })
            .collect()
    } else {
        let labels: Vec<String> = if picker.filter == ChartsSetFilterKind::Model {
            model_labels(options.iter().chain(set).map(String::as_str))
                .into_iter()
                .take(options.len())
                .collect()
        } else {
            options.to_vec()
        };
        options
            .iter()
            .zip(labels)
            .enumerate()
            .map(|(index, (value, label))| ChartsPickerEntryRow {
                index,
                value: value.clone(),
                label,
                checked: set.contains(value),
                selected: picker.selected == index,
                tone: SemanticTone::Default,
            })
            .collect()
    };
    ChartsPickerModel {
        range: picker.range,
        active_group: picker.filter,
        selected: picker.selected,
        all_selected: !picker.range && set.is_empty(),
        groups,
        entries,
    }
}

pub(in crate::tui) fn charts_footer_hint(
    view: ChartView,
    drilled: bool,
    has_detail_overflow: bool,
) -> String {
    let hint = match view {
        ChartView::Trends if has_detail_overflow => "L/R inspect  Up/Down scroll  Enter tasks",
        ChartView::Trends => "Left/Right inspect   Enter view tasks   Home/End   * partial",
        ChartView::Tasks if drilled => "Enter output   Esc trends   Up/Down select",
        ChartView::Tasks => "Enter output   Up/Down select   PgUp/PgDn",
        ChartView::Breakdown => "Up/Down inspect   End allowances   Home steps",
        ChartView::Code => "Up/Down scroll   Home/End",
    };
    if has_detail_overflow && view != ChartView::Trends {
        format!("L/R details   {hint}")
    } else {
        hint.to_owned()
    }
}

pub(in crate::tui) fn task_status_semantic_tone(status: TaskStatus) -> SemanticTone {
    match status {
        TaskStatus::Backlog
        | TaskStatus::WaitingForUser
        | TaskStatus::WaitingForDependencies
        | TaskStatus::CompletedPendingDelivery => SemanticTone::Warning,
        TaskStatus::Queued | TaskStatus::Completed => SemanticTone::Success,
        TaskStatus::Running => SemanticTone::Accent,
        TaskStatus::Blocked | TaskStatus::Stopped | TaskStatus::Failed => SemanticTone::Error,
    }
}

pub(super) fn token_mix(metrics: &ChartsTotals) -> String {
    let usage = metrics.usage;
    format!(
        "Uncached input {}   Cached input {}   Cache writes {}   Output {}",
        uncached_read_tokens(usage),
        usage.tokens_cached,
        usage.tokens_cache_written,
        usage.tokens_written
    )
}

pub(super) fn exact_duration(ms: u64) -> String {
    let mut text = format_duration_ms(ms);
    if ms >= 3_600_000 {
        text.push_str(&format!("{:02}s", ms / 1000 % 60));
    }
    if !ms.is_multiple_of(1000) {
        text.pop();
        text.push_str(&format!(".{:03}s", ms % 1000));
    }
    text
}

pub(super) fn period_label(period: &Period, range: ChartsTimeFilter, newest: bool) -> String {
    let at = period.start;
    let label = match range {
        ChartsTimeFilter::Last24h => format!(
            "{} {:02}:00 {:+03}:{:02}",
            at.date(),
            at.hour(),
            at.offset().whole_hours(),
            at.offset().minutes_past_hour().abs()
        ),
        ChartsTimeFilter::Last90d => format!("Week from {}", at.date()),
        ChartsTimeFilter::All => format!("{} {}", at.month(), at.year()),
        ChartsTimeFilter::Last7d | ChartsTimeFilter::Last30d => at.date().to_string(),
    };
    format!(
        "{label}{}",
        if newest {
            " so far"
        } else if period.partial {
            " (partial)"
        } else {
            ""
        }
    )
}

pub(super) fn window_start(selected: usize, page: usize, len: usize) -> usize {
    selected
        .saturating_sub(page / 2)
        .min(len.saturating_sub(page))
}

fn build_kpi_cards(metrics: &ChartsTotals, count: usize, ascii: bool) -> Vec<ChartsKpiCard> {
    [
        ("Cost", metrics.cost(ascii)),
        ("Tokens", format_tokens(display_token_total(metrics.usage))),
        ("Tasks", count.to_string()),
        ("Step time", format_duration_ms(metrics.elapsed_ms)),
    ]
    .into_iter()
    .map(|(label, value)| ChartsKpiCard {
        label,
        value,
        label_tone: SemanticTone::Muted,
        value_tone: SemanticTone::Accent,
        emphasized: true,
    })
    .collect()
}

fn build_trends_model(
    data: &ChartsAggregation,
    nav: &Navigation,
    range: ChartsTimeFilter,
    ascii: bool,
) -> ChartsTrendsModel {
    let selected_index = nav.period_index(data);
    let cost_max_usd = data
        .periods
        .iter()
        .map(|period| period.metrics.known_cost_usd)
        .fold(0.0, f64::max);
    let token_max = data
        .periods
        .iter()
        .map(|period| display_token_total(period.metrics.usage))
        .max()
        .unwrap_or_default();
    let period_count = data.periods.len();
    let points: Vec<ChartsTimeSeriesPoint> = data
        .periods
        .iter()
        .enumerate()
        .map(|(index, period)| {
            let newest = index + 1 == period_count;
            let metrics = &period.metrics;
            let cost_usd = metrics.known_cost_usd;
            let tokens = display_token_total(metrics.usage);
            let tick_number = match range {
                ChartsTimeFilter::Last24h => period.start.hour(),
                ChartsTimeFilter::All => u8::from(period.start.month()),
                ChartsTimeFilter::Last7d
                | ChartsTimeFilter::Last30d
                | ChartsTimeFilter::Last90d => period.start.day(),
            };
            let cost_ratio = if cost_max_usd > 0.0 {
                (cost_usd / cost_max_usd).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let token_ratio = if token_max > 0 {
                (tokens as f64 / token_max as f64).clamp(0.0, 1.0)
            } else {
                0.0
            };
            ChartsTimeSeriesPoint {
                index,
                start: period.start,
                tick_number,
                label: period_label(period, range, newest),
                partial: period.partial,
                newest,
                selected: index == selected_index,
                cost_usd,
                cost_text: metrics.cost(ascii),
                cost_unknown: metrics.unknown_cost(),
                cost_ratio,
                tokens,
                token_ratio,
                unpriced_tokens: display_token_total(metrics.unknown_price_usage),
                task_count: period.tasks.len(),
                elapsed_ms: metrics.elapsed_ms,
                exact_duration: exact_duration(metrics.elapsed_ms),
                cost_tone: if cost_usd > 0.0 {
                    SemanticTone::Accent
                } else {
                    SemanticTone::Muted
                },
                token_tone: if tokens > 0 {
                    SemanticTone::Accent
                } else {
                    SemanticTone::Muted
                },
            }
        })
        .collect();
    let selected_readout = points
        .get(selected_index)
        .map(|point| {
            let mut readout = format!(
                "{}   {}   {} tokens   {} {}   {}",
                point.label,
                point.cost_text,
                point.tokens,
                point.task_count,
                if point.task_count == 1 {
                    "task"
                } else {
                    "tasks"
                },
                point.exact_duration,
            );
            if point.unpriced_tokens > 0 {
                readout.push_str(&format!("   {} unpriced tokens", point.unpriced_tokens));
            }
            readout
        })
        .unwrap_or_default();

    ChartsTrendsModel {
        selected_index,
        cost_max_usd,
        cost_scale_label: format_usd_estimate(cost_max_usd),
        token_max,
        token_scale_label: format_tokens(token_max),
        points,
        selected_readout,
        selected_readout_tone: SemanticTone::Accent,
    }
}

fn build_breakdown_model(
    data: &ChartsAggregation,
    nav: &Navigation,
    input: &ChartsPresentationInput<'_>,
) -> ChartsBreakdownModel {
    let selected_row = nav.selected(data);
    let step_rows = data
        .step_cost_time
        .iter()
        .enumerate()
        .map(|(index, step)| {
            let metrics = &step.metrics;
            let display_name = step_display_name(&step.step_id).to_owned();
            let cost_text = metrics.cost(input.ascii);
            let tokens = display_token_total(metrics.usage);
            let unpriced_tokens = display_token_total(metrics.unknown_price_usage);
            let detail_text = format!(
                "{display_name}   {}   {cost_text}   {tokens} tokens   {unpriced_tokens} unpriced   {}",
                token_mix(metrics),
                exact_duration(metrics.elapsed_ms),
            );
            ChartsStepTableRow {
                index,
                step_id: step.step_id.clone(),
                display_name,
                cost_text,
                tokens_text: format_tokens(tokens),
                elapsed_text: format_duration_ms(metrics.elapsed_ms),
                known_cost_usd: metrics.known_cost_usd,
                tokens,
                unpriced_tokens,
                elapsed_ms: metrics.elapsed_ms,
                selected: index == selected_row,
                detail_text,
                tone: SemanticTone::Default,
            }
        })
        .collect();

    let histogram_data = &data.cost_histogram;
    let max_count = histogram_data.max_count;
    let buckets = histogram_data
        .buckets
        .iter()
        .map(|bucket| {
            let price = format_chart_cost_flags(
                bucket.total_cost_usd,
                bucket.text_estimated,
                bucket.cost_incomplete,
                bucket.partial,
            );
            let cost_text = if input.ascii {
                price.replace('≈', "~")
            } else {
                price
            };
            ChartsHistogramBarRow {
                range_label: format_cost_bucket_range(bucket),
                lower_usd: bucket.lower_usd,
                upper_usd: bucket.upper_usd,
                count: bucket.count,
                ratio: if max_count > 0 {
                    bucket.count as f64 / max_count as f64
                } else {
                    0.0
                },
                total_cost_usd: bucket.total_cost_usd,
                cost_text,
                tone: SemanticTone::Default,
            }
        })
        .collect();
    let histogram = ChartsHistogramModel {
        title: format!(
            "Task Cost Histogram   No known cost: {}",
            histogram_data.no_known_cost_count
        ),
        title_tone: SemanticTone::Accent,
        no_known_cost_count: histogram_data.no_known_cost_count,
        max_count,
        buckets,
    };

    let unpriced_tokens = display_token_total(data.totals.unknown_price_usage);
    let token_mix = ChartsTokenMix {
        uncached_input: uncached_read_tokens(data.totals.usage),
        cached_input: data.totals.usage.tokens_cached,
        cache_writes: data.totals.usage.tokens_cache_written,
        output: data.totals.usage.tokens_written,
        unpriced_tokens,
        summary: token_mix(&data.totals),
        unpriced_label: format!("Unpriced tokens {unpriced_tokens}"),
        unpriced_tone: SemanticTone::Muted,
    };

    let copilot_charges = data
        .totals
        .copilot
        .text()
        .map(|charges| format!("Copilot · {charges}"));
    let codex_allowances = input.codex_allowances.map(|[five_hour_usd, weekly_usd]| {
        let five_hour_text = five_hour_usd
            .map(format_tilde_usd)
            .unwrap_or_else(|| "collecting data".into());
        let weekly_text = weekly_usd
            .map(format_tilde_usd)
            .unwrap_or_else(|| "collecting data".into());
        ChartsCodexAllowances {
            heading: "Account-wide allowance estimates (unfiltered)",
            five_hour_usd,
            weekly_usd,
            summary_line: format!("Limits  Codex 5h {five_hour_text} wk {weekly_text}"),
            five_hour_text,
            weekly_text,
            tone: SemanticTone::Default,
        }
    });

    ChartsBreakdownModel {
        selected_row,
        step_rows,
        histogram,
        token_mix_heading: "All matching steps",
        token_mix,
        copilot_charges,
        codex_allowances,
    }
}

fn build_tasks_model(
    data: &ChartsAggregation,
    nav: &Navigation,
    input: &ChartsPresentationInput<'_>,
) -> ChartsTasksModel {
    let tasks = nav.tasks(data);
    let selected_index = nav.selected(data);
    let rows = tasks
        .iter()
        .enumerate()
        .map(|(index, row)| {
            let short_id = short_task_id(row.task_id);
            let title = (input.task_title)(row.task_id).unwrap_or_else(|| short_id.clone());
            let status_id = task_status_id(row.status);
            let created_date = format_date(row.created_at);
            let cost_text = row.metrics.cost(input.ascii);
            let tokens = display_token_total(row.metrics.usage);
            let unpriced_tokens = display_token_total(row.metrics.unknown_price_usage);
            let loc_text = row.loc.map(format_loc_stats).unwrap_or_else(|| "n/a".into());
            let detail_text = format!(
                "{title}   {}   {status_id}   {short_id}   {created_date}   Whole-task LOC {loc_text}   {cost_text}   {tokens} tokens   {unpriced_tokens} unpriced   {}",
                row.workflow_id,
                exact_duration(row.metrics.elapsed_ms),
            );
            ChartsTaskTableRow {
                index,
                task_id: row.task_id,
                short_id,
                title,
                workflow_id: row.workflow_id.clone(),
                status: row.status,
                status_id,
                status_tone: task_status_semantic_tone(row.status),
                created_at: row.created_at,
                created_date,
                cost_text,
                tokens_text: format_tokens(tokens),
                elapsed_text: format_duration_ms(row.metrics.elapsed_ms),
                known_cost_usd: row.metrics.known_cost_usd,
                tokens,
                unpriced_tokens,
                elapsed_ms: row.metrics.elapsed_ms,
                loc: row.loc,
                loc_text,
                selected: index == selected_index,
                detail_text,
                row_tone: SemanticTone::Default,
            }
        })
        .collect::<Vec<_>>();
    ChartsTasksModel {
        drilled: nav.drilled,
        selected_index,
        empty_period_message: rows
            .is_empty()
            .then_some("No tasks in this period. Esc returns to Trends."),
        rows,
    }
}

fn build_code_model(
    data: &ChartsAggregation,
    source: SourceLocStatus,
    nav: &Navigation,
    ascii: bool,
) -> ChartsCodeModel {
    let loc = data.totals.loc;
    let missing_loc_tasks = data.tasks.iter().filter(|task| task.loc.is_none()).count();
    let loc_unavailable = missing_loc_tasks == data.tasks.len();
    let source_loc = match source {
        SourceLocStatus::Available(lines) => Some(lines),
        SourceLocStatus::Unavailable => None,
    };

    let mut whole_task_rows = Vec::with_capacity(5);
    for (name, value) in [
        ("Added", loc.added),
        ("Modified", loc.modified),
        ("Deleted", loc.deleted),
        ("Changed", loc.total()),
    ] {
        let count = if loc_unavailable {
            "n/a".into()
        } else {
            format!("{value}{}", if missing_loc_tasks > 0 { "+" } else { "" })
        };
        whole_task_rows.push(ChartsMetricRow {
            label: name,
            display_line: format!("{name:<12} {count:>10}"),
            value: count,
            tone: SemanticTone::Default,
        });
    }
    let missing_value = format!("{missing_loc_tasks} tasks");
    whole_task_rows.push(ChartsMetricRow {
        label: "Missing line counts",
        display_line: format!("Missing line counts   {missing_value}"),
        value: missing_value,
        tone: SemanticTone::Muted,
    });

    let mut rate = data.attributed.clone();
    rate.known_cost_usd = data.totals.cost_per_1k_loc_usd;
    let per_1k_value = if loc.total() > 0 {
        rate.cost(ascii)
    } else {
        "n/a".into()
    };
    let unattributed_value = data.unattributed.cost(ascii);
    let filtered_cost_rows = vec![
        ChartsMetricRow {
            label: "Per 1K changed lines",
            display_line: format!("Per 1K changed lines   {per_1k_value}"),
            value: per_1k_value,
            tone: SemanticTone::Default,
        },
        ChartsMetricRow {
            label: "Unattributed cost",
            display_line: format!("Unattributed cost      {unattributed_value}"),
            value: unattributed_value,
            tone: SemanticTone::Default,
        },
    ];

    let source_loc_text = format_source_loc(source);
    let defect_density_text = format_defect_density(data.defect_count, source);
    let code_churn_text = if loc_unavailable {
        "n/a".into()
    } else {
        format_code_churn_rate(loc, source)
    };
    let denominator_rows = vec![
        ChartsMetricRow {
            label: "Project source lines",
            display_line: format!("Project source lines   {source_loc_text}"),
            value: source_loc_text,
            tone: SemanticTone::Default,
        },
        ChartsMetricRow {
            label: "Defect density",
            display_line: format!("Defect density   {defect_density_text}"),
            value: defect_density_text,
            tone: SemanticTone::Default,
        },
        ChartsMetricRow {
            label: "Code churn",
            display_line: format!("Code churn       {code_churn_text}"),
            value: code_churn_text,
            tone: SemanticTone::Default,
        },
    ];

    ChartsCodeModel {
        selected_row: nav.row,
        loc,
        missing_loc_tasks,
        loc_unavailable,
        source_loc,
        defect_count: data.defect_count,
        sections: vec![
            ChartsMetricSection {
                title: "Whole-task changes",
                title_tone: SemanticTone::Accent,
                rows: whole_task_rows,
            },
            ChartsMetricSection {
                title: "Filtered costs",
                title_tone: SemanticTone::Accent,
                rows: filtered_cost_rows,
            },
            ChartsMetricSection {
                title: "Project-wide denominator",
                title_tone: SemanticTone::Accent,
                rows: denominator_rows,
            },
        ],
    }
}
