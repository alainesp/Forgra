use std::collections::{BTreeMap, BTreeSet};
#[cfg(not(test))]
use std::fs;
use std::sync::Arc;
use std::time::SystemTime;

use camino::{Utf8Path, Utf8PathBuf};
use time::OffsetDateTime;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::acp::live_usage::{LiveUsage, LiveUsageStore};
use crate::artifacts::{StepUsageMetrics, TaskMetadata, TaskStatus, read_json, task_metadata_path};
#[cfg(test)]
use crate::tui::guarded_fs as fs;
use crate::tui::interactive_sessions::{InteractiveSessionRecord, interactive_turn_live_key};
use crate::tui::model_labels::model_labels;
use crate::tui::state::RecentTask;
use crate::tui::task_cost::{
    CopilotCharges, PricingPeriod, estimate_background_usage_turns,
    estimate_interactive_turn_cost_with_live, estimate_live_acp_tokens, format_cost,
    format_usd_estimate, turn_tokens,
};
use crate::workflows::types::{HarnessRole, ImplementationResult};

mod aggregation;
mod calendar;
mod interaction;
mod model;
mod presentation;
#[cfg(test)]
mod tests;

pub(super) use aggregation::step_elapsed_ms;
#[allow(unused_imports)] // Preserved facade re-export for crate::tui callers.
pub(super) use aggregation::task_status_id;
use aggregation::{aggregate_charts, chart_filter_options, usage_contribution};
use calendar::{Calendar, Period};
#[allow(unused_imports)] // Exposed for Wave 2 frontends and tests.
pub(super) use model::{
    ChartPickerAction, ChartView, ChartsActiveFilterChip, ChartsBreakdownModel, ChartsCodeModel,
    ChartsCodexAllowances, ChartsCommandOutcome, ChartsEmptyKind, ChartsEmptyState,
    ChartsErrorBanner, ChartsFilterCommand, ChartsFilterKind, ChartsFilterState,
    ChartsHistogramBarRow, ChartsHistogramModel, ChartsKpiCard, ChartsMetricRow,
    ChartsMetricSection, ChartsNavDirection, ChartsPageBody, ChartsPageModel, ChartsPickerEntryRow,
    ChartsPickerGroupTab, ChartsPickerModel, ChartsPickerState, ChartsPresentationInput,
    ChartsSetFilterKind, ChartsStepTableRow, ChartsTaskTableRow, ChartsTasksModel,
    ChartsTimeFilter, ChartsTimeSeriesPoint, ChartsTokenMix, ChartsTrendsModel, ChartsViewTab,
    Navigation, build_charts_page_model, build_charts_picker_model, charts_footer_hint,
    task_status_semantic_tone,
};
const UNKNOWN_HARNESS: &str = "unknown";
const UNKNOWN_MODEL: &str = "unknown";
const SOURCE_LOC_EXCLUDED_PREFIXES: &[&str] = &[
    ".forgra/",
    ".git/",
    "target/",
    "node_modules/",
    "build/",
    "dist/",
    "coverage/",
];
const SOURCE_LOC_LOCKFILES: &[&str] = &[
    "Cargo.lock",
    "package-lock.json",
    "pnpm-lock.yaml",
    "yarn.lock",
    "bun.lock",
];
const SOURCE_LOC_EXTENSIONS: &[&str] = &[
    "rs",
    "toml",
    "c",
    "h",
    "cc",
    "hh",
    "cpp",
    "hpp",
    "cxx",
    "hxx",
    "m",
    "mm",
    "cs",
    "fs",
    "fsx",
    "vb",
    "go",
    "java",
    "kt",
    "kts",
    "scala",
    "swift",
    "py",
    "pyi",
    "rb",
    "php",
    "js",
    "jsx",
    "ts",
    "tsx",
    "mjs",
    "cjs",
    "vue",
    "svelte",
    "astro",
    "html",
    "htm",
    "css",
    "scss",
    "sass",
    "less",
    "sh",
    "bash",
    "zsh",
    "fish",
    "ps1",
    "bat",
    "cmd",
    "lua",
    "pl",
    "pm",
    "r",
    "jl",
    "sql",
    "tf",
    "tfvars",
    "yaml",
    "yml",
    "json",
    "jsonc",
    "xml",
    "ini",
    "cfg",
    "conf",
    "properties",
    "gradle",
    "cmake",
    "dockerfile",
    "graphql",
    "gql",
    "proto",
];
const SOURCE_LOC_FILENAMES: &[&str] = &[
    "Dockerfile",
    "Containerfile",
    "Makefile",
    "CMakeLists.txt",
    "Justfile",
    "justfile",
    "Rakefile",
    "Gemfile",
    "Podfile",
    "build.gradle",
    "settings.gradle",
    "build.gradle.kts",
    "settings.gradle.kts",
];
const RUN_COST_HISTOGRAM_BUCKETS: usize = 6;

#[derive(Debug, Clone)]
pub(super) struct ChartsState {
    cancel: CancellationToken,
    pub(super) filters: ChartsFilterState,
    pub(super) nav: Navigation,
    calendar: Calendar,
    error: Option<String>,
    pub(super) picker: Option<ChartsPickerState>,
    source_loc: Option<SourceLocStatus>,
    task_loc_cache: BTreeMap<Uuid, ChartTaskLocCacheEntry>,
    filter_options: ChartFilterOptions,
    model_summary: String,
    ask_replies: BTreeMap<Uuid, Vec<AskContribution>>,
    running_ask_second: Option<i64>,
    task_signature: Vec<ChartTaskRevisionKey>,
    task_revision: u64,
    aggregate_cache: Option<Arc<ChartsAggregateCache>>,
}

impl ChartsState {
    pub(super) fn from_filters(filters: ChartsFilterState) -> Self {
        Self {
            filters,
            nav: Navigation::default(),
            calendar: Calendar::default(),
            error: None,
            picker: None,
            source_loc: None,
            cancel: CancellationToken::new(),
            task_loc_cache: BTreeMap::new(),
            filter_options: ChartFilterOptions::default(),
            model_summary: String::new(),
            ask_replies: BTreeMap::new(),
            running_ask_second: None,
            task_signature: Vec::new(),
            task_revision: 0,
            aggregate_cache: None,
        }
    }

    pub(super) fn refresh_task_data(&mut self, chart_tasks: &[RecentTask], now: OffsetDateTime) {
        let task_signature = self.refresh_loc_cache(chart_tasks);
        if self.cancel.is_cancelled() {
            return;
        }
        self.calendar = Calendar::load(now, chart_tasks, &self.ask_replies);
        if self.task_signature != task_signature {
            self.task_revision = self.task_revision.saturating_add(1);
            self.task_signature = task_signature;
        }
        self.filter_options = chart_filter_options(chart_tasks, &self.ask_replies);
        self.refresh_filters(chart_tasks, now);
    }

    pub(super) fn refresh_filters(&mut self, chart_tasks: &[RecentTask], now: OffsetDateTime) {
        // A saved filter can outlive its last task. Include it in collision detection
        // without adding rows to the picker or changing which IDs match.
        let options = &self.filter_options.models;
        let selected = &self.filters.models;
        let labels = model_labels(options.iter().chain(selected).map(String::as_str));
        self.model_summary = match &labels[options.len()..] {
            [label] => label.clone(),
            _ => selection_summary(selected),
        };
        if !self.calendar.days.is_empty() {
            self.refresh_aggregation(chart_tasks, now);
        }
    }

    pub(super) fn cached_aggregation(&self) -> Option<&ChartsAggregation> {
        self.aggregate_cache.as_ref().map(|cache| &cache.aggregate)
    }

    pub(super) fn aggregate_cache_is_current(&self) -> bool {
        self.aggregate_cache.as_ref().is_some_and(|cache| {
            cache.filters == self.filters && cache.task_revision == self.task_revision
        })
    }

    fn clock_due(&self, now: OffsetDateTime) -> bool {
        self.aggregate_cache.as_ref().is_none_or(|c| c.stale(now))
            || self.calendar.minute != now.unix_timestamp().div_euclid(60)
    }

    pub(super) fn warm_source_loc(&mut self, base_dir: &Utf8Path) {
        let _ = self.cached_source_loc(base_dir);
    }

    fn source_loc_status(&self) -> SourceLocStatus {
        self.source_loc.unwrap_or(SourceLocStatus::Unavailable)
    }

    fn cached_source_loc(&mut self, base_dir: &Utf8Path) -> SourceLocStatus {
        *self
            .source_loc
            .get_or_insert_with(|| match count_source_loc(base_dir, &self.cancel) {
                Some(loc) => SourceLocStatus::Available(loc),
                None => SourceLocStatus::Unavailable,
            })
    }

    fn refresh_loc_cache(&mut self, chart_tasks: &[RecentTask]) -> Vec<ChartTaskRevisionKey> {
        let mut revisions = Vec::with_capacity(chart_tasks.len());
        let mut active_task_ids = BTreeSet::new();
        for chart_task in chart_tasks {
            let task_id = chart_task.metadata.id;
            active_task_ids.insert(task_id);
            if self.cancel.is_cancelled() {
                break;
            }
            let key = chart_task_loc_cache_key(chart_task, &self.cancel);
            revisions.push(chart_task_revision_key(chart_task, key.clone()));
            let should_reload = self
                .task_loc_cache
                .get(&task_id)
                .is_none_or(|entry| entry.key != key);
            if should_reload {
                let stats = load_task_loc_stats(chart_task, &self.cancel);
                self.task_loc_cache
                    .insert(task_id, ChartTaskLocCacheEntry { key, stats });
            }
        }
        self.task_loc_cache
            .retain(|task_id, _| active_task_ids.contains(task_id));
        revisions
    }

    fn refresh_aggregation(&mut self, chart_tasks: &[RecentTask], now: OffsetDateTime) {
        let pricing_period = PricingPeriod::at(now);
        if self.aggregate_cache_is_current()
            && self
                .aggregate_cache
                .as_ref()
                .is_some_and(|cache| !cache.stale(now))
        {
            return;
        }
        let loc_stats = self.cached_task_loc_stats();
        let aggregate = aggregate_charts(
            chart_tasks,
            &self.filters,
            &loc_stats,
            now,
            &self.ask_replies,
            &self.calendar,
        );
        self.aggregate_cache = Some(Arc::new(ChartsAggregateCache {
            sampled: now,
            pricing_period,
            filters: self.filters.clone(),
            task_revision: self.task_revision,
            aggregate,
        }));
    }

    fn cached_task_loc_stats(&self) -> BTreeMap<Uuid, Option<ChartLocStats>> {
        self.task_loc_cache
            .iter()
            .map(|(task_id, entry)| (*task_id, entry.stats))
            .collect()
    }

    pub(super) fn sync_ask_contributions(
        &mut self,
        sessions: &[InteractiveSessionRecord],
        live_acp_usage: &LiveUsageStore,
        now: OffsetDateTime,
    ) -> bool {
        let mut replies = BTreeMap::<Uuid, Vec<AskContribution>>::new();
        self.running_ask_second = None;
        for record in sessions {
            let Some(ask) = &record.ask else { continue };
            if record.status.is_running() {
                self.running_ask_second = Some(now.unix_timestamp());
            }
            let turns = replies.entry(ask.key.task).or_default();
            for turn in record.turns.iter().filter(|t| !t.status.is_pending()) {
                let model = turn
                    .request_usage
                    .iter()
                    .rev()
                    .find_map(|r| r.model.clone())
                    .or_else(|| turn.requested_model.clone())
                    .unwrap_or_else(|| UNKNOWN_MODEL.into());
                let live_key = interactive_turn_live_key(record.id, turn.index);
                let live = turn
                    .status
                    .is_running()
                    .then(|| live_acp_usage.snapshot(&live_key))
                    .flatten();
                let result = estimate_interactive_turn_cost_with_live(
                    record,
                    turn,
                    live.as_ref(),
                    PricingPeriod::at(now),
                );
                let usage = match (&live, turn.status.is_running()) {
                    (Some(snapshot), true) => live_chart_usage(snapshot),
                    _ => turn_tokens(turn, record.harness),
                };
                turns.push(AskContribution {
                    model,
                    harness: record.harness.id().into(),
                    at: turn
                        .completed_at
                        .or(turn.started_at)
                        .unwrap_or(record.updated_at),
                    contribution: usage_contribution(usage, result, turn.elapsed_ms(now)),
                });
            }
            for turn in
                estimate_background_usage_turns(&record.background_usage, PricingPeriod::at(now))
            {
                turns.push(AskContribution {
                    model: turn.model.unwrap_or_else(|| UNKNOWN_MODEL.into()),
                    harness: record.harness.id().into(),
                    at: record.updated_at,
                    contribution: usage_contribution(turn.usage, Some(turn.cost), 0),
                });
            }
        }
        if replies != self.ask_replies {
            self.ask_replies = replies;
            self.task_revision += 1;
            return true;
        }
        false
    }

    pub(super) fn running_ask_due(&self, now: OffsetDateTime) -> bool {
        self.running_ask_second
            .is_some_and(|second| second != now.unix_timestamp())
    }

    pub(super) fn begin_background_refresh(&mut self) -> CancellationToken {
        let token = CancellationToken::new();
        self.cancel = token.clone();
        token
    }

    pub(super) fn cancel_background_refresh(&self) {
        self.cancel.cancel();
    }

    pub(super) fn is_cancelled(&self) -> bool {
        self.cancel.is_cancelled()
    }

    pub(super) fn run_background_refresh(
        &mut self,
        scan: bool,
        base_dir: &Utf8Path,
        tasks: &[RecentTask],
        now: OffsetDateTime,
    ) {
        if scan {
            self.warm_source_loc(base_dir);
            self.refresh_task_data(tasks, now);
        } else {
            self.calendar = Calendar::load(now, tasks, &self.ask_replies);
            self.aggregate_cache = None;
            self.refresh_filters(tasks, now);
        }
    }

    pub(super) fn merge_loaded_state(&mut self, loaded: ChartsState) {
        // Filters and interactive replies may change independently of the task generation.
        if self.filters == loaded.filters && self.ask_replies == loaded.ask_replies {
            self.aggregate_cache = loaded.aggregate_cache;
            self.task_revision = loaded.task_revision;
        } else {
            self.aggregate_cache = None;
        }
        self.error = None;
        self.calendar = loaded.calendar;
        self.source_loc = loaded.source_loc;
        self.task_loc_cache = loaded.task_loc_cache;
        self.task_signature = loaded.task_signature;
    }

    pub(super) fn set_error(&mut self, error: Option<String>) {
        self.error = error;
    }

    pub(super) fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub(super) fn has_error(&self) -> bool {
        self.error.is_some()
    }

    pub(super) fn set_filter_options(&mut self, options: ChartFilterOptions) {
        self.filter_options = options;
    }

    pub(super) fn model_summary(&self) -> &str {
        &self.model_summary
    }

    pub(super) fn filter_options(&self) -> &ChartFilterOptions {
        &self.filter_options
    }

    fn ask_replies(&self) -> &BTreeMap<Uuid, Vec<AskContribution>> {
        &self.ask_replies
    }
}

impl ChartsAggregateCache {
    fn stale(&self, now: OffsetDateTime) -> bool {
        now < self.sampled
            || self.pricing_period != PricingPeriod::at(now)
            || self.sampled.unix_timestamp().div_euclid(60) != now.unix_timestamp().div_euclid(60)
            || self.aggregate.expires.is_some_and(|at| now > at)
    }
}

impl Default for ChartsState {
    fn default() -> Self {
        Self::from_filters(ChartsFilterState::default())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ChartTaskLocCacheEntry {
    key: ChartTaskLocCacheKey,
    stats: Option<ChartLocStats>,
}

#[derive(Debug, Clone)]
struct ChartsAggregateCache {
    sampled: OffsetDateTime,
    pricing_period: PricingPeriod,
    filters: ChartsFilterState,
    task_revision: u64,
    aggregate: ChartsAggregation,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ChartTaskRevisionKey {
    task_id: Uuid,
    task_dir: Utf8PathBuf,
    metadata_signature: Option<ChartFileSignature>,
    metadata_fingerprint: Option<u64>,
    patch_signature: Option<ChartFileSignature>,
    artifact_signatures: Vec<ChartArtifactSignature>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ChartTaskLocCacheKey {
    task_id: Uuid,
    task_dir: Utf8PathBuf,
    metadata_signature: Option<ChartFileSignature>,
    patch_signature: Option<ChartFileSignature>,
    artifact_signatures: Vec<ChartArtifactSignature>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ChartArtifactSignature {
    path: String,
    signature: Option<ChartFileSignature>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ChartFileSignature {
    len: u64,
    modified: Option<SystemTime>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct ChartLocStats {
    pub(super) added: u64,
    pub(super) modified: u64,
    pub(super) deleted: u64,
}

impl ChartLocStats {
    pub(super) fn total(self) -> u64 {
        self.added
            .saturating_add(self.modified)
            .saturating_add(self.deleted)
    }

    fn is_empty(self) -> bool {
        self.total() == 0
    }

    fn saturating_add_assign(&mut self, other: Self) {
        self.added = self.added.saturating_add(other.added);
        self.modified = self.modified.saturating_add(other.modified);
        self.deleted = self.deleted.saturating_add(other.deleted);
    }
}

#[derive(Debug, Clone, Default)]
pub(super) struct ChartsTotals {
    copilot: CopilotCharges,
    priced: bool,
    pub(super) known_cost_usd: f64,
    pub(super) cost_incomplete: bool,
    text_estimated: bool,
    cost_partial: bool,
    pub(super) unknown_price_usage: StepUsageMetrics,
    pub(super) elapsed_ms: u64,
    pub(super) usage: StepUsageMetrics,
    pub(super) loc: ChartLocStats,
    pub(super) cost_per_1k_loc_usd: f64,
    pub(super) unattributed_cost_usd: f64,
}

impl ChartsTotals {
    pub(super) fn unknown_cost(&self) -> bool {
        !self.priced && self.cost_partial
    }

    pub(super) fn cost(&self, ascii: bool) -> String {
        if self.unknown_cost() {
            return "?".into();
        }
        let cost = format_chart_cost_flags(
            self.known_cost_usd,
            self.text_estimated,
            self.cost_incomplete,
            self.cost_partial,
        );
        if ascii {
            cost.replace('≈', "~")
        } else {
            cost
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SourceLocStatus {
    Available(u64),
    Unavailable,
}

#[derive(Debug, Clone, Default)]
pub(super) struct ChartsStepCostTime {
    pub(super) step_id: String,
    metrics: ChartsTotals,
}
#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct ChartsCostHistogram {
    pub(super) buckets: Vec<ChartsCostBucket>,
    pub(super) no_known_cost_count: usize,
    pub(super) max_count: usize,
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(super) struct ChartsCostBucket {
    pub(super) lower_usd: f64,
    pub(super) upper_usd: f64,
    pub(super) count: usize,
    pub(super) total_cost_usd: f64,
    pub(super) cost_incomplete: bool,
    text_estimated: bool,
    partial: bool,
}
#[derive(Debug, Clone)]
pub(super) struct ChartsTaskRow {
    pub(super) task_id: Uuid,
    pub(super) workflow_id: String,
    pub(super) status: TaskStatus,
    pub(super) created_at: OffsetDateTime,
    metrics: ChartsTotals,
    pub(super) loc: Option<ChartLocStats>,
}

#[derive(Debug, Clone, Default)]
pub(super) struct ChartFilterOptions {
    pub(super) workflows: Vec<String>,
    pub(super) statuses: Vec<String>,
    pub(super) harnesses: Vec<String>,
    pub(super) models: Vec<String>,
}

#[derive(Debug, Clone, Default)]
pub(super) struct ChartsAggregation {
    pub(super) totals: ChartsTotals,
    pub(super) defect_count: usize,
    pub(super) cost_histogram: ChartsCostHistogram,
    pub(super) step_cost_time: Vec<ChartsStepCostTime>,
    periods: Vec<Period>,
    history: bool,
    expires: Option<OffsetDateTime>,
    attributed: ChartsTotals,
    unattributed: ChartsTotals,
    pub(super) tasks: Vec<ChartsTaskRow>,
}

#[derive(Debug, Clone, PartialEq)]
struct AskContribution {
    harness: String,
    model: String,
    at: OffsetDateTime,
    contribution: StepContribution,
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct StepContribution {
    copilot: CopilotCharges,
    known_cost_usd: Option<f64>,
    cost_incomplete: bool,
    text_estimated: bool,
    cost_partial: bool,
    unknown_price_usage: StepUsageMetrics,
    usage: StepUsageMetrics,
    elapsed_ms: u64,
}

fn chart_task_revision_key(
    run: &RecentTask,
    loc_key: ChartTaskLocCacheKey,
) -> ChartTaskRevisionKey {
    ChartTaskRevisionKey {
        task_id: loc_key.task_id,
        task_dir: loc_key.task_dir,
        metadata_signature: loc_key.metadata_signature,
        metadata_fingerprint: task_metadata_fingerprint(&run.metadata),
        patch_signature: loc_key.patch_signature,
        artifact_signatures: loc_key.artifact_signatures,
    }
}

fn chart_task_loc_cache_key(run: &RecentTask, cancel: &CancellationToken) -> ChartTaskLocCacheKey {
    ChartTaskLocCacheKey {
        task_id: run.metadata.id,
        task_dir: run.task_dir.clone(),
        metadata_signature: chart_file_signature(cancel, &task_metadata_path(&run.task_dir)),
        patch_signature: chart_file_signature(cancel, &run.task_dir.join("final.patch")),
        artifact_signatures: chart_artifact_signatures(run, cancel),
    }
}

fn chart_artifact_signatures(
    run: &RecentTask,
    cancel: &CancellationToken,
) -> Vec<ChartArtifactSignature> {
    run.metadata
        .steps
        .iter()
        .filter_map(|step| {
            let artifact = step.artifact.as_ref()?;
            Some(ChartArtifactSignature {
                path: artifact.clone(),
                signature: chart_file_signature(cancel, &run.task_dir.join(artifact)),
            })
        })
        .collect()
}

fn chart_file_signature(cancel: &CancellationToken, path: &Utf8Path) -> Option<ChartFileSignature> {
    if cancel.is_cancelled() {
        return None;
    }
    crate::tui::projections::record_projection_load();
    let metadata = fs::metadata(path).ok()?;
    Some(ChartFileSignature {
        len: metadata.len(),
        modified: metadata.modified().ok(),
    })
}

fn task_metadata_fingerprint(metadata: &TaskMetadata) -> Option<u64> {
    use std::hash::{Hash, Hasher};

    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    metadata.id.hash(&mut hasher);
    metadata.updated_at.unix_timestamp_nanos().hash(&mut hasher);
    metadata.status.hash(&mut hasher);
    metadata.workflow_id.hash(&mut hasher);
    metadata.title.hash(&mut hasher);
    metadata.prompt.hash(&mut hasher);
    metadata.steps.len().hash(&mut hasher);
    for step in &metadata.steps {
        step.id.hash(&mut hasher);
        step.status.hash(&mut hasher);
        step.attempts.hash(&mut hasher);
        step.artifact.hash(&mut hasher);
        step.patch.hash(&mut hasher);
        step.started_at
            .map(|time| time.unix_timestamp_nanos())
            .hash(&mut hasher);
        step.completed_at
            .map(|time| time.unix_timestamp_nanos())
            .hash(&mut hasher);
    }
    metadata.step_executions.len().hash(&mut hasher);
    for execution in &metadata.step_executions {
        execution.sequence.hash(&mut hasher);
        execution.step_id.hash(&mut hasher);
        execution.attempt.hash(&mut hasher);
        execution.execution_dir.hash(&mut hasher);
        execution.transcripts.len().hash(&mut hasher);
        for transcript in &execution.transcripts {
            transcript.request.filename().hash(&mut hasher);
            transcript.status.hash(&mut hasher);
        }
    }
    Some(hasher.finish())
}

pub(super) fn task_loc_stats(
    run: &RecentTask,
    cancel: &CancellationToken,
) -> Option<ChartLocStats> {
    let patch_path = run.task_dir.join("final.patch");
    if !cancel.is_cancelled()
        && let Ok(patch) = fs::read(&patch_path)
        && let Some(stats) = parse_unified_diff_loc(&patch)
    {
        return Some(stats);
    }
    fallback_implementation_loc_stats(run, cancel)
}

fn load_task_loc_stats(run: &RecentTask, cancel: &CancellationToken) -> Option<ChartLocStats> {
    #[cfg(test)]
    CHART_LOC_LOAD_COUNT.with(|count| count.set(count.get().saturating_add(1)));
    task_loc_stats(run, cancel)
}

#[cfg(test)]
thread_local! {
    static CHART_LOC_LOAD_COUNT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
pub(super) fn reset_chart_loc_load_count() {
    CHART_LOC_LOAD_COUNT.with(|count| count.set(0));
}

#[cfg(test)]
pub(super) fn chart_loc_load_count() -> usize {
    CHART_LOC_LOAD_COUNT.with(|count| count.get())
}

#[cfg(test)]
pub(super) fn aggregate_charts_for_test(
    chart_tasks: &[RecentTask],
    filters: &ChartsFilterState,
    now: OffsetDateTime,
) -> ChartsAggregation {
    let mut charts = ChartsState::from_filters(filters.clone());
    charts.refresh_task_data(chart_tasks, now);
    charts.cached_aggregation().cloned().unwrap_or_default()
}

pub(super) fn parse_unified_diff_loc(patch: &[u8]) -> Option<ChartLocStats> {
    let mut total = ChartLocStats::default();
    let mut in_hunk = false;
    let mut pending_added = 0u64;
    let mut pending_deleted = 0u64;

    for raw_line in patch.split(|&b| b == b'\n') {
        let line = raw_line.strip_suffix(b"\r").unwrap_or(raw_line);
        if line.starts_with(b"diff --git ") {
            flush_change_group(&mut total, &mut pending_added, &mut pending_deleted);
            in_hunk = false;
            continue;
        }
        if line.starts_with(b"@@") {
            flush_change_group(&mut total, &mut pending_added, &mut pending_deleted);
            in_hunk = true;
            continue;
        }
        if !in_hunk {
            continue;
        }
        if line.starts_with(b"\\ No newline at end of file") {
            continue;
        }
        if line.starts_with(b"+") && !line.starts_with(b"+++") {
            pending_added = pending_added.saturating_add(1);
        } else if line.starts_with(b"-") && !line.starts_with(b"---") {
            pending_deleted = pending_deleted.saturating_add(1);
        } else {
            flush_change_group(&mut total, &mut pending_added, &mut pending_deleted);
        }
    }
    flush_change_group(&mut total, &mut pending_added, &mut pending_deleted);
    (!total.is_empty()).then_some(total)
}

fn flush_change_group(total: &mut ChartLocStats, added: &mut u64, deleted: &mut u64) {
    let modified = (*added).min(*deleted);
    total.modified = total.modified.saturating_add(modified);
    total.added = total
        .added
        .saturating_add((*added).saturating_sub(modified));
    total.deleted = total
        .deleted
        .saturating_add((*deleted).saturating_sub(modified));
    *added = 0;
    *deleted = 0;
}

fn fallback_implementation_loc_stats(
    run: &RecentTask,
    cancel: &CancellationToken,
) -> Option<ChartLocStats> {
    let mut stats = ChartLocStats::default();
    let mut found = false;
    let active = run.metadata.active_implementation();
    for step in &run.metadata.steps {
        let refactor_step = step.id == "refactor"
            || run
                .metadata
                .graph
                .as_ref()
                .and_then(|graph| graph.step(crate::artifacts::configuration_id(&step.id)))
                .is_some_and(|step| step.harness_role == Some(HarnessRole::Refactor));
        if refactor_step {
            continue;
        }
        if active != "implement"
            && step.id != active
            && (step.id == "implement" || step.retry_state.rework.is_some())
        {
            continue;
        }
        let Some(artifact) = &step.artifact else {
            continue;
        };
        if cancel.is_cancelled() {
            return None;
        }
        let Ok(result) = read_json::<ImplementationResult>(run.task_dir.join(artifact)) else {
            continue;
        };
        let Some(line_stats) = result.file_line_stats else {
            continue;
        };
        for file in line_stats {
            stats.added = stats.added.saturating_add(u64::from(file.added));
            stats.modified = stats.modified.saturating_add(u64::from(file.modified));
            stats.deleted = stats.deleted.saturating_add(u64::from(file.deleted));
            found = true;
        }
    }
    found.then_some(stats)
}

fn count_source_loc(base_dir: &Utf8Path, cancel: &CancellationToken) -> Option<u64> {
    if cancel.is_cancelled() {
        return None;
    }
    let mut command = crate::git::git_command(base_dir);
    command.args([
        "ls-files",
        "--cached",
        "--others",
        "--exclude-standard",
        "-z",
    ]);
    crate::git::note_git_spawn_args(&[std::ffi::OsString::from("ls-files")]);
    let output = command.output().ok()?;
    if !output.status.success() {
        return None;
    }

    let mut total = 0u64;
    for raw_path in output.stdout.split(|byte| *byte == 0) {
        if cancel.is_cancelled() {
            return None;
        }
        if raw_path.is_empty() {
            continue;
        }
        let Ok(relative_path) = std::str::from_utf8(raw_path) else {
            continue;
        };
        if !is_source_loc_candidate(relative_path) {
            continue;
        }
        let path = base_dir.join(relative_path);
        if let Some(lines) = count_source_file_loc(&path) {
            total = total.saturating_add(lines);
        }
    }
    Some(total)
}

fn is_source_loc_candidate(relative_path: &str) -> bool {
    let normalized = relative_path.replace('\\', "/");
    if normalized.starts_with('/')
        || normalized.contains("../")
        || normalized.starts_with("../")
        || normalized.contains(':')
    {
        return false;
    }
    let lower = normalized.to_ascii_lowercase();
    if SOURCE_LOC_EXCLUDED_PREFIXES
        .iter()
        .any(|prefix| lower.starts_with(prefix))
    {
        return false;
    }

    let path = Utf8Path::new(&normalized);
    let Some(file_name) = path.file_name() else {
        return false;
    };
    if SOURCE_LOC_LOCKFILES
        .iter()
        .any(|lockfile| file_name.eq_ignore_ascii_case(lockfile))
    {
        return false;
    }
    if SOURCE_LOC_FILENAMES
        .iter()
        .any(|candidate| file_name.eq_ignore_ascii_case(candidate))
    {
        return true;
    }
    path.extension()
        .map(|extension| {
            let extension = extension.to_ascii_lowercase();
            SOURCE_LOC_EXTENSIONS.contains(&extension.as_str())
        })
        .unwrap_or(false)
}

fn count_source_file_loc(path: &Utf8Path) -> Option<u64> {
    let bytes = fs::read(path).ok()?;
    if bytes.contains(&0) {
        return None;
    }
    let text = std::str::from_utf8(&bytes).ok()?;
    Some(text.lines().count() as u64)
}

fn selection_summary(selection: &BTreeSet<String>) -> String {
    match selection.len() {
        0 => "All".to_owned(),
        1 => selection
            .iter()
            .next()
            .cloned()
            .unwrap_or_else(|| "All".to_owned()),
        len => format!("{len} selected"),
    }
}

fn format_tilde_usd(usd: f64) -> String {
    format!("~{}", format_usd_estimate(usd))
}

fn live_chart_usage(snapshot: &LiveUsage) -> StepUsageMetrics {
    let tokens = estimate_live_acp_tokens(snapshot);
    let tokens_cached = tokens.cached.value.unwrap_or_default();
    let tokens_cache_written = snapshot
        .prompts
        .values()
        .flat_map(|segments| segments.iter())
        .filter_map(|segment| segment.cache_write_input_tokens)
        .fold(0u64, u64::saturating_add);
    let tokens_read = tokens.input.value.unwrap_or_default();
    StepUsageMetrics {
        tokens_read,
        tokens_written: tokens.output.value.unwrap_or_default(),
        tokens_cached,
        tokens_cache_written,
        ..Default::default()
    }
}

#[cfg(test)]
fn format_chart_cost(usd: f64, incomplete: bool, partial: bool) -> String {
    format_chart_cost_flags(usd, false, incomplete, partial)
}

fn format_chart_cost_flags(
    usd: f64,
    text_estimated: bool,
    incomplete: bool,
    partial: bool,
) -> String {
    format_cost(usd, text_estimated, incomplete, partial)
}

fn uncached_read_tokens(usage: StepUsageMetrics) -> u64 {
    usage
        .tokens_read
        .saturating_sub(usage.tokens_cached)
        .saturating_sub(usage.tokens_cache_written)
}

fn display_token_total(usage: StepUsageMetrics) -> u64 {
    usage.tokens_read.saturating_add(usage.tokens_written)
}

fn format_duration_ms(ms: u64) -> String {
    let seconds = ms / 1_000;
    if seconds < 60 {
        return format!("{seconds}s");
    }
    let minutes = seconds / 60;
    if minutes < 60 {
        return format!("{}m{:02}s", minutes, seconds % 60);
    }
    format!("{}h{:02}m", minutes / 60, minutes % 60)
}

fn format_source_loc(status: SourceLocStatus) -> String {
    match status {
        SourceLocStatus::Available(loc) => format_loc_count(loc),
        SourceLocStatus::Unavailable => "n/a".to_owned(),
    }
}

fn format_defect_density(defect_count: usize, source_loc: SourceLocStatus) -> String {
    match source_loc {
        SourceLocStatus::Available(loc) if loc > 0 => {
            let density = defect_count as f64 * 1_000.0 / loc as f64;
            format!("{density:.2} / 1K LOC  defects {defect_count}")
        }
        SourceLocStatus::Available(_) | SourceLocStatus::Unavailable => {
            format!("n/a  defects {defect_count}")
        }
    }
}

fn format_code_churn_rate(churn: ChartLocStats, source_loc: SourceLocStatus) -> String {
    let SourceLocStatus::Available(source_loc) = source_loc else {
        return "n/a".to_owned();
    };
    if source_loc == 0 {
        return "n/a".to_owned();
    }
    let rate = churn.total() as f64 * 100.0 / source_loc as f64;
    format!("{rate:.2}%")
}

fn format_loc_count(loc: u64) -> String {
    if loc >= 1_000 {
        format!("{:.1}K", loc as f64 / 1_000.0)
    } else {
        loc.to_string()
    }
}

fn format_loc_stats(loc: ChartLocStats) -> String {
    format!(
        "{} total (+{} ~{} -{})",
        format_loc_count(loc.total()),
        format_loc_count(loc.added),
        format_loc_count(loc.modified),
        format_loc_count(loc.deleted)
    )
}

fn format_date(dt: OffsetDateTime) -> String {
    format!(
        "{:04}-{:02}-{:02}",
        dt.year(),
        u8::from(dt.month()),
        dt.day()
    )
}

fn short_task_id(id: Uuid) -> String {
    id.to_string().chars().take(8).collect()
}

fn format_cost_bucket_range(bucket: &ChartsCostBucket) -> String {
    format!(
        "{}-{}",
        format_usd_estimate(bucket.lower_usd),
        format_usd_estimate(bucket.upper_usd)
    )
}
