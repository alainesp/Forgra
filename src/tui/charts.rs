use std::hash::Hasher;

use super::*;
use crate::acp::live_usage::LiveUsage;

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

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum ChartsTimeFilter {
    Last24h,
    #[default]
    Last7d,
    Last30d,
    Last90d,
    All,
}

impl ChartsTimeFilter {
    const ALL: [Self; 5] = [
        Self::Last24h,
        Self::Last7d,
        Self::Last30d,
        Self::Last90d,
        Self::All,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::Last24h => "24h",
            Self::Last7d => "7d",
            Self::Last30d => "30d",
            Self::Last90d => "90d",
            Self::All => "All time",
        }
    }

    fn cutoff(self, now: OffsetDateTime) -> Option<OffsetDateTime> {
        match self {
            Self::Last24h => Some(now - time::Duration::days(1)),
            Self::Last7d => Some(now - time::Duration::days(7)),
            Self::Last30d => Some(now - time::Duration::days(30)),
            Self::Last90d => Some(now - time::Duration::days(90)),
            Self::All => None,
        }
    }

    fn cycle(self, delta: isize) -> Self {
        let index = Self::ALL
            .iter()
            .position(|value| *value == self)
            .unwrap_or(1);
        if delta >= 0 {
            Self::ALL[(index + 1) % Self::ALL.len()]
        } else {
            Self::ALL[(index + Self::ALL.len() - 1) % Self::ALL.len()]
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ChartsFilterState {
    #[serde(default)]
    pub(super) time: ChartsTimeFilter,
    #[serde(default)]
    pub(super) workflows: BTreeSet<String>,
    #[serde(default)]
    pub(super) statuses: BTreeSet<String>,
    #[serde(default)]
    pub(super) harnesses: BTreeSet<String>,
    #[serde(default)]
    pub(super) models: BTreeSet<String>,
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
pub(super) enum ChartsFilterKind {
    Time,
    Workflow,
    Status,
    Harness,
    Model,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ChartsSetFilterKind {
    Workflow,
    Status,
    Harness,
    Model,
}

#[derive(Debug, Clone, Copy)]
struct ChartFilterMeta {
    kind: ChartsFilterKind,
    set_filter: Option<ChartsSetFilterKind>,
    title: &'static str,
}

const CHART_FILTER_ROW_1: [ChartFilterMeta; 3] = [
    ChartFilterMeta {
        kind: ChartsFilterKind::Time,
        set_filter: None,
        title: "Time",
    },
    ChartFilterMeta {
        kind: ChartsFilterKind::Workflow,
        set_filter: Some(ChartsSetFilterKind::Workflow),
        title: "Workflow",
    },
    ChartFilterMeta {
        kind: ChartsFilterKind::Status,
        set_filter: Some(ChartsSetFilterKind::Status),
        title: "Status",
    },
];
const CHART_FILTER_ROW_2: [ChartFilterMeta; 2] = [
    ChartFilterMeta {
        kind: ChartsFilterKind::Harness,
        set_filter: Some(ChartsSetFilterKind::Harness),
        title: "Harness",
    },
    ChartFilterMeta {
        kind: ChartsFilterKind::Model,
        set_filter: Some(ChartsSetFilterKind::Model),
        title: "Model",
    },
];
const CHART_FILTER_ROWS: [&[ChartFilterMeta]; 2] = [&CHART_FILTER_ROW_1, &CHART_FILTER_ROW_2];

impl ChartsFilterKind {
    fn as_set_filter(self) -> Option<ChartsSetFilterKind> {
        chart_filter_meta(self).set_filter
    }

    fn focus_region(self) -> ChartsFocusRegion {
        match self {
            Self::Time => ChartsFocusRegion::Time,
            Self::Workflow => ChartsFocusRegion::Workflow,
            Self::Status => ChartsFocusRegion::Status,
            Self::Harness => ChartsFocusRegion::Harness,
            Self::Model => ChartsFocusRegion::Model,
        }
    }

    fn title(self) -> &'static str {
        chart_filter_meta(self).title
    }
}

impl ChartsSetFilterKind {
    fn filter_kind(self) -> ChartsFilterKind {
        match self {
            Self::Workflow => ChartsFilterKind::Workflow,
            Self::Status => ChartsFilterKind::Status,
            Self::Harness => ChartsFilterKind::Harness,
            Self::Model => ChartsFilterKind::Model,
        }
    }

    fn title(self) -> &'static str {
        self.filter_kind().title()
    }

    fn options(self, options: &ChartFilterOptions) -> &[String] {
        match self {
            Self::Workflow => &options.workflows,
            Self::Status => &options.statuses,
            Self::Harness => &options.harnesses,
            Self::Model => &options.models,
        }
    }

    fn selection(self, filters: &ChartsFilterState) -> &BTreeSet<String> {
        match self {
            Self::Workflow => &filters.workflows,
            Self::Status => &filters.statuses,
            Self::Harness => &filters.harnesses,
            Self::Model => &filters.models,
        }
    }

    fn selection_mut(self, filters: &mut ChartsFilterState) -> &mut BTreeSet<String> {
        match self {
            Self::Workflow => &mut filters.workflows,
            Self::Status => &mut filters.statuses,
            Self::Harness => &mut filters.harnesses,
            Self::Model => &mut filters.models,
        }
    }
}

fn chart_filter_meta(kind: ChartsFilterKind) -> &'static ChartFilterMeta {
    CHART_FILTER_ROWS
        .iter()
        .flat_map(|row| row.iter())
        .find(|meta| meta.kind == kind)
        .expect("charts filter metadata covers all filter kinds")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ChartsFocusRegion {
    Time,
    Workflow,
    Status,
    Harness,
    Model,
    CostHistogram,
    StepBars,
    TokenMix,
    TaskTable,
}

impl ChartsFocusRegion {
    const ORDER: [Self; 9] = [
        Self::Time,
        Self::Workflow,
        Self::Status,
        Self::Harness,
        Self::Model,
        Self::CostHistogram,
        Self::StepBars,
        Self::TokenMix,
        Self::TaskTable,
    ];

    fn next(self) -> Self {
        cycle_chart_focus(self, 1)
    }

    fn previous(self) -> Self {
        cycle_chart_focus(self, -1)
    }

    fn filter_kind(self) -> Option<ChartsFilterKind> {
        match self {
            Self::Time => Some(ChartsFilterKind::Time),
            Self::Workflow => Some(ChartsFilterKind::Workflow),
            Self::Status => Some(ChartsFilterKind::Status),
            Self::Harness => Some(ChartsFilterKind::Harness),
            Self::Model => Some(ChartsFilterKind::Model),
            Self::CostHistogram | Self::StepBars | Self::TokenMix | Self::TaskTable => None,
        }
    }
}

fn cycle_chart_focus(current: ChartsFocusRegion, delta: isize) -> ChartsFocusRegion {
    let index = ChartsFocusRegion::ORDER
        .iter()
        .position(|value| *value == current)
        .unwrap_or(0);
    if delta >= 0 {
        ChartsFocusRegion::ORDER[(index + 1) % ChartsFocusRegion::ORDER.len()]
    } else {
        ChartsFocusRegion::ORDER
            [(index + ChartsFocusRegion::ORDER.len() - 1) % ChartsFocusRegion::ORDER.len()]
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ChartsPickerState {
    pub(super) filter: ChartsSetFilterKind,
    pub(super) selected: usize,
}

#[derive(Debug, Clone)]
pub(super) struct ChartsState {
    cancel: CancellationToken,
    pub(super) filters: ChartsFilterState,
    pub(super) focus: ChartsFocusRegion,
    pub(super) picker: Option<ChartsPickerState>,
    pub(super) task_scroll: usize,
    source_loc: Option<SourceLocStatus>,
    task_loc_cache: BTreeMap<Uuid, ChartTaskLocCacheEntry>,
    filter_options: ChartFilterOptions,
    model_labels: Vec<String>,
    model_summary: String,
    ask_replies: BTreeMap<Uuid, Vec<AskContribution>>,
    running_ask_second: Option<i64>,
    task_signature: Vec<ChartTaskRevisionKey>,
    task_revision: u64,
    aggregate_cache: Option<ChartsAggregateCache>,
}

impl ChartsState {
    pub(super) fn from_filters(filters: ChartsFilterState) -> Self {
        Self {
            filters,
            focus: ChartsFocusRegion::Time,
            picker: None,
            task_scroll: 0,
            cancel: CancellationToken::new(),
            source_loc: None,
            task_loc_cache: BTreeMap::new(),
            filter_options: ChartFilterOptions::default(),
            model_labels: Vec::new(),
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
        let mut labels = model_labels(options.iter().chain(selected).map(String::as_str));
        self.model_summary = match &labels[options.len()..] {
            [label] => label.clone(),
            _ => selection_summary(selected),
        };
        labels.truncate(options.len());
        self.model_labels = labels;
        self.refresh_aggregation(chart_tasks, now);
    }

    pub(super) fn cached_aggregation(&self) -> Option<&ChartsAggregation> {
        self.aggregate_cache.as_ref().map(|cache| &cache.aggregate)
    }

    pub(super) fn aggregate_cache_is_current(&self) -> bool {
        self.aggregate_cache.as_ref().is_some_and(|cache| {
            cache.filters == self.filters && cache.task_revision == self.task_revision
        })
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
                .is_some_and(|cache| cache.pricing_period == pricing_period)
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
        );
        self.aggregate_cache = Some(ChartsAggregateCache {
            pricing_period,
            filters: self.filters.clone(),
            task_revision: self.task_revision,
            aggregate,
        });
    }

    fn cached_task_loc_stats(&self) -> BTreeMap<Uuid, Option<ChartLocStats>> {
        self.task_loc_cache
            .iter()
            .map(|(task_id, entry)| (*task_id, entry.stats))
            .collect()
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SourceLocStatus {
    Available(u64),
    Unavailable,
}

#[derive(Debug, Clone, Default)]
pub(super) struct ChartsStepCostTime {
    pub(super) step_id: String,
    pub(super) known_cost_usd: f64,
    pub(super) elapsed_ms: u64,
    pub(super) cost_incomplete: bool,
    text_estimated: bool,
}

#[derive(Debug, Clone, Default)]
pub(super) struct ChartsStepTokens {
    pub(super) step_id: String,
    pub(super) usage: StepUsageMetrics,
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
}

#[derive(Debug, Clone)]
pub(super) struct ChartsTaskRow {
    pub(super) task_id: Uuid,
    pub(super) workflow_id: String,
    pub(super) status: TaskStatus,
    pub(super) created_at: OffsetDateTime,
    pub(super) known_cost_usd: f64,
    pub(super) cost_incomplete: bool,
    text_estimated: bool,
    cost_partial: bool,
    pub(super) unknown_price_usage: StepUsageMetrics,
    pub(super) elapsed_ms: u64,
    pub(super) usage: StepUsageMetrics,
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
    pub(super) step_tokens: Vec<ChartsStepTokens>,
    pub(super) tasks: Vec<ChartsTaskRow>,
}

#[derive(Debug, Clone, PartialEq)]
struct AskContribution {
    harness: String,
    model: String,
    at: OffsetDateTime,
    contribution: StepContribution,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct StepContribution {
    known_cost_usd: Option<f64>,
    cost_incomplete: bool,
    text_estimated: bool,
    cost_partial: bool,
    unknown_price_usage: StepUsageMetrics,
    usage: StepUsageMetrics,
    elapsed_ms: u64,
}

impl StepContribution {
    fn is_empty(&self) -> bool {
        self.known_cost_usd.is_none()
            && self.unknown_price_usage.is_empty()
            && self.usage.is_empty()
            && self.elapsed_ms == 0
    }
}

fn aggregate_charts(
    chart_tasks: &[RecentTask],
    filters: &ChartsFilterState,
    loc_stats: &BTreeMap<Uuid, Option<ChartLocStats>>,
    now: OffsetDateTime,
    replies: &BTreeMap<Uuid, Vec<AskContribution>>,
) -> ChartsAggregation {
    let cutoff = filters.time.cutoff(now);
    let mut totals = ChartsTotals::default();
    let mut defect_count = 0;
    let mut step_cost_time = BTreeMap::<String, ChartsStepCostTime>::new();
    let mut step_tokens = BTreeMap::<String, ChartsStepTokens>::new();
    let mut tasks = Vec::new();
    let mut attributed_cost_usd = 0.0;

    for chart_task in chart_tasks {
        if !matches!(chart_task.metadata.kind, TaskKind::Workflow) {
            continue;
        }
        let chat = replies.get(&chart_task.metadata.id);
        let original_in_range = cutoff.is_none_or(|date| chart_task.metadata.created_at >= date);
        if !original_in_range
            && !chat
                .is_some_and(|turns| turns.iter().any(|t| cutoff.is_none_or(|date| t.at >= date)))
        {
            continue;
        }
        if !set_matches(&filters.workflows, &chart_task.metadata.workflow_id) {
            continue;
        }
        let status = task_status_id(chart_task.metadata.status);
        if !set_matches(&filters.statuses, status) {
            continue;
        }
        if task_has_defect_label(&chart_task.metadata) {
            defect_count += 1;
        }

        let loc = loc_stats.get(&chart_task.metadata.id).copied().flatten();
        let mut task_known_cost = 0.0;
        let mut task_cost_incomplete = false;
        let mut task_text_estimated = false;
        let mut task_cost_partial = false;
        let mut task_unknown_usage = StepUsageMetrics::default();
        let mut task_usage = StepUsageMetrics::default();
        let mut task_elapsed_ms = 0u64;

        let original = chart_task
            .metadata
            .steps
            .iter()
            .filter(|step| original_in_range && step_matches_harness_model_filters(step, filters))
            .map(|step| (step.id.as_str(), step_contribution(step, now)));
        let followups = chat
            .into_iter()
            .flatten()
            .filter(|t| {
                cutoff.is_none_or(|date| t.at >= date)
                    && set_matches(&filters.harnesses, &t.harness)
                    && set_matches(&filters.models, &t.model)
            })
            .map(|t| ("ask", t.contribution));
        for (step_id, contribution) in original.chain(followups) {
            if contribution.is_empty() {
                continue;
            }

            task_known_cost += contribution.known_cost_usd.unwrap_or(0.0);
            task_cost_incomplete |= contribution.cost_incomplete;
            task_text_estimated |= contribution.text_estimated;
            task_cost_partial |= contribution.cost_partial;
            task_unknown_usage.saturating_add_assign(contribution.unknown_price_usage);
            task_usage.saturating_add_assign(contribution.usage);
            task_elapsed_ms = task_elapsed_ms.saturating_add(contribution.elapsed_ms);

            let cost_time =
                step_cost_time
                    .entry(step_id.to_owned())
                    .or_insert_with(|| ChartsStepCostTime {
                        step_id: step_id.to_owned(),
                        ..ChartsStepCostTime::default()
                    });
            cost_time.known_cost_usd += contribution.known_cost_usd.unwrap_or(0.0);
            cost_time.elapsed_ms = cost_time.elapsed_ms.saturating_add(contribution.elapsed_ms);
            cost_time.cost_incomplete |= contribution.cost_incomplete;
            cost_time.text_estimated |= contribution.text_estimated;

            let tokens =
                step_tokens
                    .entry(step_id.to_owned())
                    .or_insert_with(|| ChartsStepTokens {
                        step_id: step_id.to_owned(),
                        ..ChartsStepTokens::default()
                    });
            tokens.usage.saturating_add_assign(contribution.usage);
        }

        totals.known_cost_usd += task_known_cost;
        totals.cost_incomplete |= task_cost_incomplete;
        totals.text_estimated |= task_text_estimated;
        totals.cost_partial |= task_cost_partial;
        totals
            .unknown_price_usage
            .saturating_add_assign(task_unknown_usage);
        totals.usage.saturating_add_assign(task_usage);
        totals.elapsed_ms = totals.elapsed_ms.saturating_add(task_elapsed_ms);
        if let Some(loc) = loc {
            totals.loc.saturating_add_assign(loc);
            if loc.is_empty() {
                totals.unattributed_cost_usd += task_known_cost;
            } else {
                attributed_cost_usd += task_known_cost;
            }
        } else {
            totals.unattributed_cost_usd += task_known_cost;
        }

        tasks.push(ChartsTaskRow {
            task_id: chart_task.metadata.id,
            workflow_id: chart_task.metadata.workflow_id.clone(),
            status: chart_task.metadata.status,
            created_at: chart_task.metadata.created_at,
            known_cost_usd: task_known_cost,
            cost_incomplete: task_cost_incomplete,
            text_estimated: task_text_estimated,
            cost_partial: task_cost_partial,
            unknown_price_usage: task_unknown_usage,
            elapsed_ms: task_elapsed_ms,
            usage: task_usage,
            loc,
        });
    }

    totals.cost_per_1k_loc_usd = if totals.loc.total() == 0 {
        0.0
    } else {
        (attributed_cost_usd / totals.loc.total() as f64) * 1_000.0
    };

    let mut step_cost_time = step_cost_time
        .into_values()
        .filter(|step| step.known_cost_usd > 0.0 || step.elapsed_ms > 0)
        .collect::<Vec<_>>();
    step_cost_time.sort_by(compare_step_cost_time_rows);
    let step_tokens = step_tokens
        .into_values()
        .filter(|step| !step.usage.is_empty())
        .collect();
    tasks.sort_by_key(|task| std::cmp::Reverse(task.created_at));
    let cost_histogram = build_task_cost_histogram(&tasks);

    ChartsAggregation {
        totals,
        defect_count,
        cost_histogram,
        step_cost_time,
        step_tokens,
        tasks,
    }
}

fn build_task_cost_histogram(tasks: &[ChartsTaskRow]) -> ChartsCostHistogram {
    let mut known_costs = Vec::new();
    let mut no_known_cost_count = 0;
    for task in tasks {
        if task.known_cost_usd.is_finite() && task.known_cost_usd > 0.0 {
            known_costs.push((
                task.known_cost_usd,
                task.cost_incomplete,
                task.text_estimated,
            ));
        } else {
            no_known_cost_count += 1;
        }
    }
    if known_costs.is_empty() {
        return ChartsCostHistogram {
            no_known_cost_count,
            ..ChartsCostHistogram::default()
        };
    }

    let max_cost = known_costs
        .iter()
        .map(|(cost, _, _)| *cost)
        .fold(0.0, f64::max);
    let bucket_width = nice_cost_bucket_width(max_cost, RUN_COST_HISTOGRAM_BUCKETS);
    if bucket_width <= 0.0 || !bucket_width.is_finite() {
        return ChartsCostHistogram {
            no_known_cost_count,
            ..ChartsCostHistogram::default()
        };
    }

    let mut buckets = (0..RUN_COST_HISTOGRAM_BUCKETS)
        .map(|index| ChartsCostBucket {
            lower_usd: bucket_width * index as f64,
            upper_usd: bucket_width * (index + 1) as f64,
            ..ChartsCostBucket::default()
        })
        .collect::<Vec<_>>();

    for (cost, incomplete, text_estimated) in known_costs {
        let index = ((cost / bucket_width).floor() as usize).min(RUN_COST_HISTOGRAM_BUCKETS - 1);
        let bucket = &mut buckets[index];
        bucket.count += 1;
        bucket.total_cost_usd += cost;
        bucket.cost_incomplete |= incomplete;
        bucket.text_estimated |= text_estimated;
    }

    let max_count = buckets.iter().map(|bucket| bucket.count).max().unwrap_or(0);
    ChartsCostHistogram {
        buckets,
        no_known_cost_count,
        max_count,
    }
}

fn nice_cost_bucket_width(max_cost: f64, bucket_count: usize) -> f64 {
    if max_cost <= 0.0 || !max_cost.is_finite() || bucket_count == 0 {
        return 0.0;
    }
    let raw_width = max_cost / bucket_count as f64;
    let magnitude = 10_f64.powf(raw_width.log10().floor());
    let scaled = raw_width / magnitude;
    let nice_scaled = if scaled <= 1.0 {
        1.0
    } else if scaled <= 2.0 {
        2.0
    } else if scaled <= 2.5 {
        2.5
    } else if scaled <= 5.0 {
        5.0
    } else {
        10.0
    };
    nice_scaled * magnitude
}

fn chart_filter_options(
    chart_tasks: &[RecentTask],
    replies: &BTreeMap<Uuid, Vec<AskContribution>>,
) -> ChartFilterOptions {
    let mut workflows = BTreeSet::new();
    let mut statuses = BTreeSet::new();
    let mut harnesses = BTreeSet::new();
    let mut models = BTreeSet::new();
    for chart_task in chart_tasks {
        if !matches!(chart_task.metadata.kind, TaskKind::Workflow) {
            continue;
        }
        for reply in replies.get(&chart_task.metadata.id).into_iter().flatten() {
            models.insert(reply.model.clone());
            harnesses.insert(reply.harness.clone());
        }
        workflows.insert(chart_task.metadata.workflow_id.clone());
        statuses.insert(task_status_id(chart_task.metadata.status).to_owned());
        for step in &chart_task.metadata.steps {
            harnesses.insert(step_harness_filter_value(step));
            models.insert(step_model_filter_value(step));
        }
    }
    ChartFilterOptions {
        workflows: workflows.into_iter().collect(),
        statuses: statuses.into_iter().collect(),
        harnesses: harnesses.into_iter().collect(),
        models: models.into_iter().collect(),
    }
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
    let bytes = serde_json::to_vec(metadata).ok()?;
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    hasher.write(&bytes);
    Some(hasher.finish())
}

fn set_matches(selected: &BTreeSet<String>, value: &str) -> bool {
    selected.is_empty() || selected.contains(value)
}

fn task_has_defect_label(metadata: &TaskMetadata) -> bool {
    label_set_has_defect(&metadata.labels)
        || metadata.tracker_source().is_some_and(|source| {
            label_set_has_defect(&source.labels) || label_set_has_defect(&source.original_labels)
        })
        || metadata.github_source.as_ref().is_some_and(|source| {
            label_set_has_defect(&source.labels) || label_set_has_defect(&source.original_labels)
        })
}

fn label_set_has_defect(labels: &[String]) -> bool {
    labels.iter().any(|label| is_defect_label(label))
}

fn is_defect_label(label: &str) -> bool {
    label.eq_ignore_ascii_case("bug") || label.eq_ignore_ascii_case("defect")
}

fn step_matches_harness_model_filters(
    step: &crate::artifacts::StepTaskMetadata,
    filters: &ChartsFilterState,
) -> bool {
    set_matches(&filters.harnesses, &step_harness_filter_value(step))
        && set_matches(&filters.models, &step_model_filter_value(step))
}

fn step_contribution(
    step: &crate::artifacts::StepTaskMetadata,
    now: OffsetDateTime,
) -> StepContribution {
    let usage = step_token_usage(step).unwrap_or_default();
    let result = estimate_step_cost_result_at(step, PricingPeriod::at(now));
    usage_contribution(usage, result, step_elapsed_ms(step, now))
}

fn usage_contribution(
    usage: StepUsageMetrics,
    result: Option<UsageCostResult>,
    elapsed_ms: u64,
) -> StepContribution {
    let known_cost_usd = result.as_ref().and_then(UsageCostResult::amount);
    let unknown_price_usage = result
        .as_ref()
        .map(|result| result.unpriced_usage)
        .unwrap_or_else(|| {
            if !usage.is_empty() {
                usage
            } else {
                StepUsageMetrics::default()
            }
        });
    StepContribution {
        known_cost_usd,
        cost_incomplete: result
            .as_ref()
            .is_some_and(|result| result.is_incomplete() || result.catalog_estimated),
        text_estimated: result.as_ref().is_some_and(|result| result.text_estimated),
        cost_partial: result.as_ref().is_some_and(UsageCostResult::is_partial)
            || !unknown_price_usage.is_empty(),
        unknown_price_usage,
        usage,
        elapsed_ms,
    }
}

pub(super) fn step_elapsed_ms(
    step: &crate::artifacts::StepTaskMetadata,
    now: OffsetDateTime,
) -> u64 {
    let elapsed_ms = step.total_elapsed_ms(now);
    if elapsed_ms > 0 {
        return elapsed_ms;
    }
    let Some(invocation) = &step.latest_harness_invocation else {
        return 0;
    };
    let completed_at = invocation.completed_at.unwrap_or(now);
    if completed_at < invocation.started_at {
        return 0;
    }
    u64::try_from((completed_at - invocation.started_at).whole_milliseconds()).unwrap_or(u64::MAX)
}

fn compare_step_cost_time_rows(
    left: &ChartsStepCostTime,
    right: &ChartsStepCostTime,
) -> std::cmp::Ordering {
    right
        .known_cost_usd
        .total_cmp(&left.known_cost_usd)
        .then_with(|| right.elapsed_ms.cmp(&left.elapsed_ms))
        .then_with(|| left.step_id.cmp(&right.step_id))
}

fn step_harness_filter_value(step: &crate::artifacts::StepTaskMetadata) -> String {
    step.latest_harness_invocation
        .as_ref()
        .map(|invocation| invocation.harness)
        .or(step.harness)
        .map(|harness| harness.real_kind().harness_id().to_owned())
        .unwrap_or_else(|| UNKNOWN_HARNESS.to_owned())
}

fn step_model_filter_value(step: &crate::artifacts::StepTaskMetadata) -> String {
    step.latest_harness_invocation
        .as_ref()
        .and_then(|invocation| invocation.actual_model.as_deref())
        .or_else(|| {
            step.latest_harness_invocation
                .as_ref()
                .and_then(|invocation| invocation.requested_model.as_deref())
        })
        .map(str::trim)
        .filter(|model| !model.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| UNKNOWN_MODEL.to_owned())
}

pub(super) fn task_status_id(status: TaskStatus) -> &'static str {
    match status {
        TaskStatus::Backlog => "backlog",
        TaskStatus::Queued => "queued",
        TaskStatus::Running => "running",
        TaskStatus::WaitingForDependencies => "waiting_for_dependencies",
        TaskStatus::WaitingForUser => "waiting_for_user",
        TaskStatus::Blocked => "blocked",
        TaskStatus::Stopped => "stopped",
        TaskStatus::Failed => "failed",
        TaskStatus::CompletedPendingDelivery => "completed_pending_delivery",
        TaskStatus::Completed => "completed",
    }
}

pub(super) fn task_loc_stats(
    run: &RecentTask,
    cancel: &CancellationToken,
) -> Option<ChartLocStats> {
    let patch_path = run.task_dir.join("final.patch");
    if !cancel.is_cancelled()
        && let Ok(patch) = fs::read_to_string(&patch_path)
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

pub(super) fn parse_unified_diff_loc(patch: &str) -> Option<ChartLocStats> {
    let mut total = ChartLocStats::default();
    let mut in_hunk = false;
    let mut pending_added = 0u64;
    let mut pending_deleted = 0u64;

    for line in patch.lines() {
        if line.starts_with("diff --git ") {
            flush_change_group(&mut total, &mut pending_added, &mut pending_deleted);
            in_hunk = false;
            continue;
        }
        if line.starts_with("@@") {
            flush_change_group(&mut total, &mut pending_added, &mut pending_deleted);
            in_hunk = true;
            continue;
        }
        if !in_hunk {
            continue;
        }
        if line.starts_with("\\ No newline at end of file") {
            continue;
        }
        if line.starts_with('+') && !line.starts_with("+++") {
            pending_added = pending_added.saturating_add(1);
        } else if line.starts_with('-') && !line.starts_with("---") {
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
    for step in &run.metadata.steps {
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
    let output = crate::git::git_command(base_dir)
        .args([
            "ls-files",
            "--cached",
            "--others",
            "--exclude-standard",
            "-z",
        ])
        .output()
        .ok()?;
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

impl TuiApp {
    pub(in crate::tui) fn render_charts(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        pane_id: u64,
        tab_id: u64,
        pane_focused: bool,
    ) {
        let now = OffsetDateTime::now_utc();
        // A reply can spend a long time waiting for the next usage notification.
        if self
            .charts
            .running_ask_second
            .is_some_and(|second| second != now.unix_timestamp())
        {
            self.refresh_ask_chart_cache();
        }
        if self.charts.cached_aggregation().is_none() {
            frame.render_widget(Paragraph::new("Loading charts?"), area);
            return;
        }
        let aggregation = self
            .charts
            .cached_aggregation()
            .cloned()
            .unwrap_or_default();
        let limit_estimates = self.chart_limit_allowances(now);
        let source_loc = self.charts.source_loc_status();

        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(4),
                Constraint::Length(7),
                Constraint::Length(4),
                Constraint::Length(8),
                Constraint::Length(6),
                Constraint::Length(6),
                Constraint::Min(3),
            ])
            .split(area);
        let table_visible_rows = visible_chart_rows(chunks[6], 3).max(1);
        self.charts.task_scroll = self
            .charts
            .task_scroll
            .min(aggregation.tasks.len().saturating_sub(table_visible_rows));

        self.render_charts_filters(
            frame,
            chunks[0],
            pane_id,
            tab_id,
            pane_focused,
            &aggregation,
        );
        self.render_charts_kpis(frame, chunks[1], &aggregation, source_loc, limit_estimates);
        self.render_charts_quality_metrics(frame, chunks[2], &aggregation, source_loc);
        self.render_charts_cost_histogram(frame, chunks[3], &aggregation);
        self.render_charts_step_cost_time(frame, chunks[4], &aggregation);
        self.render_charts_token_mix(frame, chunks[5], &aggregation);
        self.render_charts_task_table(frame, chunks[6], &aggregation);
    }

    fn render_charts_filters(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        pane_id: u64,
        tab_id: u64,
        pane_focused: bool,
        aggregation: &ChartsAggregation,
    ) {
        let block = focused_panel_block("Charts", pane_focused, self.palette);
        let inner = inner_panel_rect(area);
        let rows = CHART_FILTER_ROWS
            .iter()
            .enumerate()
            .map(|(row_index, row)| {
                let mut spans = Vec::new();
                let mut x = inner.x;
                let y = inner.y.saturating_add(row_index as u16);
                for meta in *row {
                    let segment = self.filter_segment(meta);
                    let width = spans_width(&segment).min(inner.right().saturating_sub(x));
                    if width > 0 && y < inner.bottom() {
                        self.layout.main_content_hits.push(MainContentHit {
                            pane_id,
                            tab_id,
                            scope: TaskDetailHitScope::Dashboard,
                            area: Rect::new(x, y, width, 1),
                            kind: MainContentHitKind::ChartsFilter(meta.kind),
                        });
                    }
                    x += width;
                    spans.extend(segment);
                }
                if row_index == 1 {
                    spans.push(Span::styled(
                        format!("{} tasks", aggregation.tasks.len()),
                        self.palette.muted_style(),
                    ));
                }
                Line::from(spans)
            })
            .collect::<Vec<_>>();
        frame.render_widget(Paragraph::new(rows).block(block), area);
    }

    fn filter_segment(&self, meta: &ChartFilterMeta) -> Vec<Span<'static>> {
        let focused = self
            .charts
            .focus
            .filter_kind()
            .is_some_and(|focus| focus == meta.kind);
        let value_style = if focused {
            self.palette.selection_style()
        } else {
            Style::default().fg(self.palette.accent)
        };
        vec![
            Span::styled(format!("{} ", meta.title), self.palette.muted_style()),
            Span::styled(self.chart_filter_value(meta.kind), value_style),
            Span::raw("  "),
        ]
    }

    fn chart_filter_value(&self, kind: ChartsFilterKind) -> String {
        match kind.as_set_filter() {
            Some(ChartsSetFilterKind::Model) => self.charts.model_summary.clone(),
            Some(set_filter) => selection_summary(set_filter.selection(&self.charts.filters)),
            None => self.charts.filters.time.label().to_owned(),
        }
    }

    fn render_charts_kpis(
        &self,
        frame: &mut Frame<'_>,
        area: Rect,
        aggregation: &ChartsAggregation,
        source_loc: SourceLocStatus,
        limit_estimates: Option<[Option<f64>; 2]>,
    ) {
        let totals = &aggregation.totals;
        let mut lines = vec![
            kpi_row(
                [
                    (
                        "Known cost",
                        format_chart_cost_flags(
                            totals.known_cost_usd,
                            totals.text_estimated,
                            totals.cost_incomplete,
                            totals.cost_partial,
                        ),
                    ),
                    (
                        "Unknown price tokens",
                        format_tokens(display_token_total(totals.unknown_price_usage)),
                    ),
                    ("Elapsed", format_duration_ms(totals.elapsed_ms)),
                ],
                self.palette,
            ),
            kpi_row(
                [
                    ("Cached", format_tokens(totals.usage.tokens_cached)),
                    (
                        "Cache writes",
                        format_tokens(totals.usage.tokens_cache_written),
                    ),
                    (
                        "Uncached Read",
                        format_tokens(uncached_read_tokens(totals.usage)),
                    ),
                    ("Written", format_tokens(totals.usage.tokens_written)),
                ],
                self.palette,
            ),
            kpi_row(
                [
                    ("Added LOC", format_loc_count(totals.loc.added)),
                    ("Modified LOC", format_loc_count(totals.loc.modified)),
                    ("Deleted LOC", format_loc_count(totals.loc.deleted)),
                ],
                self.palette,
            ),
            kpi_row(
                [
                    (
                        "Cost / 1K LOC",
                        format_cost_per_loc(
                            totals.cost_per_1k_loc_usd,
                            totals.text_estimated,
                            totals.cost_incomplete,
                        ),
                    ),
                    ("Source LOC", format_source_loc(source_loc)),
                    (
                        "Unattributed cost",
                        format_chart_cost_flags(
                            totals.unattributed_cost_usd,
                            totals.text_estimated,
                            totals.cost_incomplete,
                            false,
                        ),
                    ),
                ],
                self.palette,
            ),
        ];
        if let Some(line) = limit_estimates_kpi_line(limit_estimates, self.palette) {
            lines.push(line);
        }
        frame.render_widget(
            Paragraph::new(lines).block(panel_block("KPI Totals", self.palette)),
            area,
        );
    }

    fn render_charts_quality_metrics(
        &self,
        frame: &mut Frame<'_>,
        area: Rect,
        aggregation: &ChartsAggregation,
        source_loc: SourceLocStatus,
    ) {
        let lines = vec![
            Line::from(Span::styled(
                format!(
                    "Defect Density: {}",
                    format_defect_density(aggregation.defect_count, source_loc)
                ),
                Style::default().fg(self.palette.accent),
            )),
            Line::from(Span::styled(
                format!(
                    "Code Churn Rate: {}",
                    format_code_churn_rate(aggregation.totals.loc, source_loc)
                ),
                Style::default().fg(self.palette.accent),
            )),
        ];
        frame.render_widget(
            Paragraph::new(lines).block(panel_block("Complexity & Quality Metrics", self.palette)),
            area,
        );
    }

    fn render_charts_cost_histogram(
        &self,
        frame: &mut Frame<'_>,
        area: Rect,
        aggregation: &ChartsAggregation,
    ) {
        let histogram = &aggregation.cost_histogram;
        let title = format!(
            "Task Cost Histogram | No known cost: {}",
            histogram.no_known_cost_count
        );
        let bar_width = usize::from(area.width.saturating_sub(48).max(4));
        let lines = if histogram.buckets.is_empty() {
            muted_chart_lines("No priced task costs in the current filters.", self.palette)
        } else {
            histogram
                .buckets
                .iter()
                .take(visible_chart_rows(area, 2))
                .map(|bucket| {
                    Line::from(format!(
                        "{:<19} {} {:>3} tasks total {:>8}",
                        format_cost_bucket_range(bucket),
                        ascii_bar_usize(bucket.count, histogram.max_count, bar_width),
                        bucket.count,
                        format_chart_cost_flags(
                            bucket.total_cost_usd,
                            bucket.text_estimated,
                            bucket.cost_incomplete,
                            false
                        )
                    ))
                })
                .collect()
        };
        frame.render_widget(
            Paragraph::new(lines).block(focused_panel_block(
                title,
                self.charts.focus == ChartsFocusRegion::CostHistogram,
                self.palette,
            )),
            area,
        );
    }

    fn render_charts_step_cost_time(
        &self,
        frame: &mut Frame<'_>,
        area: Rect,
        aggregation: &ChartsAggregation,
    ) {
        let max_cost = aggregation
            .step_cost_time
            .iter()
            .map(|step| step.known_cost_usd)
            .fold(0.0, f64::max);
        let max_time = aggregation
            .step_cost_time
            .iter()
            .map(|step| step.elapsed_ms)
            .max()
            .unwrap_or(0);
        let bar_width = usize::from(area.width.saturating_sub(42).max(4) / 2);
        let lines = if aggregation.step_cost_time.is_empty() {
            muted_chart_lines(
                "No cost or elapsed-time data in the current filters.",
                self.palette,
            )
        } else {
            aggregation
                .step_cost_time
                .iter()
                .take(visible_chart_rows(area, 2))
                .map(|step| {
                    Line::from(format!(
                        "{:<16} cost {} {:>8}  time {} {:>8}",
                        compact_name_part(step_display_name(&step.step_id), 16),
                        ascii_bar_f64(step.known_cost_usd, max_cost, bar_width),
                        format_chart_cost_flags(
                            step.known_cost_usd,
                            step.text_estimated,
                            step.cost_incomplete,
                            false
                        ),
                        ascii_bar_u64(step.elapsed_ms, max_time, bar_width),
                        format_duration_ms(step.elapsed_ms)
                    ))
                })
                .collect()
        };
        frame.render_widget(
            Paragraph::new(lines).block(focused_panel_block(
                "Step Cost / Time",
                self.charts.focus == ChartsFocusRegion::StepBars,
                self.palette,
            )),
            area,
        );
    }

    fn render_charts_token_mix(
        &self,
        frame: &mut Frame<'_>,
        area: Rect,
        aggregation: &ChartsAggregation,
    ) {
        let max_tokens = aggregation
            .step_tokens
            .iter()
            .map(|step| {
                let (uncached_read, written, cached) = token_mix_values(step.usage);
                uncached_read.max(written).max(cached)
            })
            .max()
            .unwrap_or(0);
        let bar_width = usize::from(area.width.saturating_sub(48).max(3) / 3);
        let lines = if aggregation.step_tokens.is_empty() {
            muted_chart_lines("No token usage in the current filters.", self.palette)
        } else {
            aggregation
                .step_tokens
                .iter()
                .take(visible_chart_rows(area, 2))
                .map(|step| {
                    let (uncached_read, written, cached) = token_mix_values(step.usage);
                    Line::from(format!(
                        "{:<16} U {} {:>7} W {} {:>7} C {} {:>7}",
                        compact_name_part(step_display_name(&step.step_id), 16),
                        ascii_bar_u64(uncached_read, max_tokens, bar_width),
                        format_tokens(uncached_read),
                        ascii_bar_u64(written, max_tokens, bar_width),
                        format_tokens(written),
                        ascii_bar_u64(cached, max_tokens, bar_width),
                        format_tokens(cached),
                    ))
                })
                .collect()
        };
        frame.render_widget(
            Paragraph::new(lines).block(focused_panel_block(
                "Token Mix By Step",
                self.charts.focus == ChartsFocusRegion::TokenMix,
                self.palette,
            )),
            area,
        );
    }

    fn render_charts_task_table(
        &self,
        frame: &mut Frame<'_>,
        area: Rect,
        aggregation: &ChartsAggregation,
    ) {
        let rows = aggregation
            .tasks
            .iter()
            .skip(self.charts.task_scroll)
            .take(visible_chart_rows(area, 3))
            .map(|task| {
                Row::new(vec![
                    Cell::from(format_date(task.created_at)),
                    Cell::from(task.workflow_id.clone()),
                    Cell::from(task_status_id(task.status)),
                    Cell::from(format_chart_cost_flags(
                        task.known_cost_usd,
                        task.text_estimated,
                        task.cost_incomplete,
                        task.cost_partial,
                    )),
                    Cell::from(format_duration_ms(task.elapsed_ms)),
                    Cell::from(format_tokens(display_token_total(task.usage))),
                    Cell::from(format_tokens(display_token_total(task.unknown_price_usage))),
                    Cell::from(
                        task.loc
                            .map(format_loc_stats)
                            .unwrap_or_else(|| "no LOC".to_owned()),
                    ),
                    Cell::from(short_task_id(task.task_id)),
                ])
            })
            .collect::<Vec<_>>();
        let title = format!(
            "Tasks ({}/{})",
            aggregation
                .tasks
                .len()
                .min(self.charts.task_scroll.saturating_add(rows.len())),
            aggregation.tasks.len()
        );
        let table = Table::new(
            rows,
            [
                Constraint::Length(10),
                Constraint::Length(18),
                Constraint::Length(10),
                Constraint::Length(8),
                Constraint::Length(8),
                Constraint::Length(8),
                Constraint::Length(8),
                Constraint::Length(12),
                Constraint::Length(8),
            ],
        )
        .header(Row::new([
            "Created", "Workflow", "Status", "Cost", "Elapsed", "Tokens", "Unknown", "LOC", "Task",
        ]))
        .block(focused_panel_block(
            title,
            self.charts.focus == ChartsFocusRegion::TaskTable,
            self.palette,
        ));
        frame.render_widget(table, area);
    }

    pub(in crate::tui) fn render_charts_picker(&mut self, frame: &mut Frame<'_>, area: Rect) {
        let Some(picker) = self.charts.picker.clone() else {
            return;
        };
        let options = picker.filter.options(&self.charts.filter_options);
        let labels = if picker.filter == ChartsSetFilterKind::Model {
            &self.charts.model_labels
        } else {
            options
        };
        let title = picker.filter.title();
        let height = (options.len() as u16).saturating_add(2).clamp(4, 18);
        let width = labels
            .iter()
            .map(|value| display_width(value))
            .max()
            .unwrap_or(12)
            .saturating_add(8)
            .clamp(28, 72) as u16;
        let popup = centered_rect(width.min(area.width), height.min(area.height), area);
        frame.render_widget(Clear, popup);
        let selected_set = picker.filter.selection(&self.charts.filters);
        let mut state = ListState::default();
        if !options.is_empty() {
            state.select(Some(picker.selected.min(options.len() - 1)));
        }
        let items = if options.is_empty() {
            vec![ListItem::new(Line::from(Span::styled(
                "No values",
                self.palette.muted_style(),
            )))]
        } else {
            options
                .iter()
                .zip(labels)
                .map(|(value, label)| {
                    let marker = if selected_set.is_empty() || selected_set.contains(value) {
                        "[x]"
                    } else {
                        "[ ]"
                    };
                    ListItem::new(format!("{marker} {label}"))
                })
                .collect::<Vec<_>>()
        };
        frame.render_stateful_widget(
            List::new(items)
                .block(panel_block(title, self.palette))
                .highlight_style(self.palette.selection_style())
                .highlight_symbol("> "),
            popup,
            &mut state,
        );
        self.push_popover_row_hits_from(
            popup,
            state.offset()..options.len(),
            0,
            PopoverHitKind::ChartsPickerEntry,
        );
    }

    pub(in crate::tui) fn handle_charts_key(&mut self, key: KeyEvent) {
        if self.charts.picker.is_some() {
            self.handle_charts_picker_key(key);
            return;
        }
        match key.code {
            KeyCode::Tab => self.charts.focus = self.charts.focus.next(),
            KeyCode::BackTab => self.charts.focus = self.charts.focus.previous(),
            KeyCode::Left => {
                self.charts.filters.time = self.charts.filters.time.cycle(-1);
                self.charts.task_scroll = 0;
                self.refresh_chart_filter_cache();
                self.persist_tui_state();
            }
            KeyCode::Right => {
                self.charts.filters.time = self.charts.filters.time.cycle(1);
                self.charts.task_scroll = 0;
                self.refresh_chart_filter_cache();
                self.persist_tui_state();
            }
            KeyCode::Enter => {
                if let Some(kind) = self.charts.focus.filter_kind() {
                    self.activate_charts_filter(kind);
                }
            }
            KeyCode::Down if self.charts.focus == ChartsFocusRegion::TaskTable => {
                self.charts.task_scroll = self.charts.task_scroll.saturating_add(1);
            }
            KeyCode::Up if self.charts.focus == ChartsFocusRegion::TaskTable => {
                self.charts.task_scroll = self.charts.task_scroll.saturating_sub(1);
            }
            _ => {}
        }
    }

    fn handle_charts_picker_key(&mut self, key: KeyEvent) {
        let Some(mut picker) = self.charts.picker.clone() else {
            return;
        };
        let options = self.chart_picker_options(picker.filter);
        match key.code {
            KeyCode::Esc => {
                self.charts.picker = None;
            }
            KeyCode::Down => {
                picker.selected = next_index(picker.selected, options.len());
                self.charts.picker = Some(picker);
            }
            KeyCode::Up => {
                picker.selected = previous_index(picker.selected, options.len());
                self.charts.picker = Some(picker);
            }
            KeyCode::Char(' ') => {
                if let Some(value) = options.get(picker.selected) {
                    self.toggle_chart_filter_value(picker.filter, value);
                    self.persist_tui_state();
                }
                self.charts.picker = Some(picker);
            }
            KeyCode::Char('a' | 'A') => {
                self.toggle_all_chart_filter_values(picker.filter, &options);
                self.persist_tui_state();
                picker.selected = picker.selected.min(options.len().saturating_sub(1));
                self.charts.picker = Some(picker);
            }
            KeyCode::Enter => {
                self.charts.picker = None;
            }
            _ => {
                self.charts.picker = Some(picker);
            }
        }
    }

    pub(in crate::tui) fn activate_charts_filter(&mut self, kind: ChartsFilterKind) {
        self.charts.focus = kind.focus_region();
        let Some(set_filter) = kind.as_set_filter() else {
            self.charts.filters.time = self.charts.filters.time.cycle(1);
            self.charts.task_scroll = 0;
            self.refresh_chart_filter_cache();
            self.persist_tui_state();
            return;
        };

        let options = self.chart_picker_options(set_filter);
        let selected = set_filter
            .selection(&self.charts.filters)
            .iter()
            .next()
            .and_then(|value| options.iter().position(|option| option == value))
            .unwrap_or(0);
        self.charts.picker = Some(ChartsPickerState {
            filter: set_filter,
            selected,
        });
    }

    pub(in crate::tui) fn toggle_chart_picker_row(&mut self, index: usize) {
        let Some(mut picker) = self.charts.picker.clone() else {
            return;
        };
        let options = self.chart_picker_options(picker.filter);
        picker.selected = index.min(options.len().saturating_sub(1));
        if let Some(value) = options.get(picker.selected) {
            self.toggle_chart_filter_value(picker.filter, value);
            self.persist_tui_state();
        }
        self.charts.picker = Some(picker);
    }

    fn chart_picker_options(&self, kind: ChartsSetFilterKind) -> Vec<String> {
        kind.options(&self.charts.filter_options).to_vec()
    }

    fn toggle_chart_filter_value(&mut self, kind: ChartsSetFilterKind, value: &str) {
        let selection = kind.selection_mut(&mut self.charts.filters);
        if !selection.remove(value) {
            selection.insert(value.to_owned());
        }
        self.charts.task_scroll = 0;
        self.refresh_chart_filter_cache();
    }

    fn toggle_all_chart_filter_values(&mut self, kind: ChartsSetFilterKind, options: &[String]) {
        let selection = kind.selection_mut(&mut self.charts.filters);
        if selection.len() == options.len() {
            selection.clear();
        } else {
            *selection = options.iter().cloned().collect();
        }
        self.charts.task_scroll = 0;
        self.refresh_chart_filter_cache();
    }

    fn update_ask_contributions(&mut self, now: OffsetDateTime) -> bool {
        let mut replies = BTreeMap::<Uuid, Vec<AskContribution>>::new();
        self.charts.running_ask_second = None;
        for record in &self.interactive_sessions {
            let Some(ask) = &record.ask else { continue };
            if record.status.is_running() {
                self.charts.running_ask_second = Some(now.unix_timestamp());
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
                    .then(|| self.live_acp_usage.snapshot(&live_key))
                    .flatten();
                let result = estimate_interactive_turn_cost_with_live(
                    record,
                    turn,
                    live.as_ref(),
                    PricingPeriod::at(now),
                );
                let usage = match (&live, turn.status.is_running()) {
                    (Some(snapshot), true) => live_chart_usage(snapshot),
                    _ => turn_tokens(turn),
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
        }
        if replies != self.charts.ask_replies {
            self.charts.ask_replies = replies;
            self.charts.task_revision += 1;
            return true;
        }
        false
    }

    pub(super) fn refresh_ask_chart_cache(&mut self) {
        let now = OffsetDateTime::now_utc();
        if self.update_ask_contributions(now) {
            self.charts.filter_options =
                chart_filter_options(&self.recent_tasks, &self.charts.ask_replies);
            self.charts.refresh_filters(&self.recent_tasks, now);
        }
    }

    pub(super) fn service_charts(&mut self, tx: &mpsc::UnboundedSender<TuiMessage>) {
        if !self.core_view_visible_in_any_pane(MainView::Charts) {
            if self.chart_loading {
                self.charts.cancel.cancel();
            }
            self.chart_generation = None;
            return;
        }
        let generation = self.task_dashboard_projection.published_generation();
        if self.chart_loading || self.chart_generation == Some(generation) {
            return;
        }
        self.chart_loading = true;
        self.charts.cancel = CancellationToken::new();
        self.update_ask_contributions(OffsetDateTime::now_utc());
        let mut charts = self.charts.clone();
        let snapshot = self.task_dashboard_projection.snapshot();
        let base = self.base_dir.clone();
        let tx = tx.clone();
        tokio::spawn(async move {
            let result = tokio::task::spawn_blocking(move || {
                charts.warm_source_loc(&base);
                charts.refresh_task_data(&snapshot.tasks, OffsetDateTime::now_utc());
                Box::new(charts)
            })
            .await
            .map_err(|error| error.to_string());
            let _ = tx.send(TuiMessage::Projection(TuiProjectionMessage::Charts {
                generation,
                result,
            }));
        });
    }

    pub(super) fn publish_charts(
        &mut self,
        generation: u64,
        result: Result<Box<ChartsState>, String>,
    ) {
        self.chart_loading = false;
        if self.charts.cancel.is_cancelled()
            || !self.core_view_visible_in_any_pane(MainView::Charts)
        {
            return;
        }
        // Only one worker runs at a time. Publish its cache even if a newer
        // dashboard is ready, then catch up incrementally on the next pass.
        self.chart_generation = Some(generation);
        let loaded = match result {
            Ok(charts) => charts,
            Err(error) => {
                self.error_message = Some(format!("Charts refresh failed: {error}"));
                return;
            }
        };
        // Filters and interactive replies may change independently of the task generation.
        if self.charts.filters == loaded.filters && self.charts.ask_replies == loaded.ask_replies {
            self.charts.aggregate_cache = loaded.aggregate_cache;
            self.charts.task_revision = loaded.task_revision;
        } else {
            self.charts.aggregate_cache = None;
        }
        self.charts.source_loc = loaded.source_loc;
        self.charts.task_loc_cache = loaded.task_loc_cache;
        self.charts.task_signature = loaded.task_signature;
        let now = OffsetDateTime::now_utc();
        self.update_ask_contributions(now);
        self.charts.filter_options =
            chart_filter_options(&self.recent_tasks, &self.charts.ask_replies);
        self.charts.refresh_filters(&self.recent_tasks, now);
    }

    #[cfg(all(test, feature = "tui-harness-tests"))]
    pub(super) fn refresh_chart_cache(&mut self) {
        let now = OffsetDateTime::now_utc();
        self.update_ask_contributions(now);
        self.charts.warm_source_loc(&self.base_dir);
        self.charts.refresh_task_data(&self.recent_tasks, now);
    }

    pub(super) fn refresh_chart_filter_cache(&mut self) {
        let now = OffsetDateTime::now_utc();
        self.charts.refresh_filters(&self.recent_tasks, now);
    }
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

fn kpi_span(label: &'static str, value: String, palette: ThemePalette) -> Span<'static> {
    Span::styled(
        format!("{label}: {value}"),
        Style::default().fg(palette.accent),
    )
}

fn kpi_row<const N: usize>(
    items: [(&'static str, String); N],
    palette: ThemePalette,
) -> Line<'static> {
    let mut spans = Vec::new();
    for (index, (label, value)) in items.into_iter().enumerate() {
        if index > 0 {
            spans.push(kpi_gap());
        }
        spans.push(kpi_span(label, value, palette));
    }
    Line::from(spans)
}

fn kpi_gap() -> Span<'static> {
    Span::raw("   ")
}

fn muted_chart_lines(message: &'static str, palette: ThemePalette) -> Vec<Line<'static>> {
    vec![Line::from(Span::styled(message, palette.muted_style()))]
}

fn visible_chart_rows(area: Rect, chrome_rows: u16) -> usize {
    usize::from(area.height.saturating_sub(chrome_rows))
}

fn limit_estimates_kpi_line(
    estimates: Option<[Option<f64>; 2]>,
    palette: ThemePalette,
) -> Option<Line<'static>> {
    let [five_hour, weekly] = estimates?.map(|amount| {
        amount
            .map(format_tilde_usd)
            .unwrap_or_else(|| "collecting data".to_owned())
    });
    Some(Line::from(Span::styled(
        format!("Limits  Codex 5h {five_hour} wk {weekly}"),
        Style::default().fg(palette.accent),
    )))
}

fn format_tilde_usd(usd: f64) -> String {
    format!("~{}", format_usd_estimate(usd))
}

fn live_chart_usage(snapshot: &LiveUsage) -> StepUsageMetrics {
    let tokens = estimate_live_acp_tokens(snapshot);
    StepUsageMetrics {
        tokens_read: tokens.input.value.unwrap_or_default(),
        tokens_written: tokens.output.value.unwrap_or_default(),
        tokens_cached: tokens.cached.value.unwrap_or_default(),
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
    super::task_cost::format_cost(usd, text_estimated, incomplete, partial)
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

fn token_mix_values(usage: StepUsageMetrics) -> (u64, u64, u64) {
    (
        uncached_read_tokens(usage),
        usage.tokens_written,
        usage.tokens_cached,
    )
}

pub(super) use super::task_cost::format_tokens;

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

fn format_cost_per_loc(cost: f64, text_estimated: bool, incomplete: bool) -> String {
    format_chart_cost_flags(cost, text_estimated, incomplete, false)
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

fn ascii_bar_usize(value: usize, max: usize, width: usize) -> String {
    ascii_bar_u64(value as u64, max as u64, width)
}

fn ascii_bar_u64(value: u64, max: u64, width: usize) -> String {
    let ratio = if value == 0 || max == 0 {
        0.0
    } else {
        value as f64 / max as f64
    };
    ascii_bar_fill(ratio, width)
}

fn ascii_bar_f64(value: f64, max: f64, width: usize) -> String {
    let ratio = if value <= 0.0 || max <= 0.0 || !value.is_finite() || !max.is_finite() {
        0.0
    } else {
        value / max
    };
    ascii_bar_fill(ratio, width)
}

fn ascii_bar_fill(ratio: f64, width: usize) -> String {
    if width == 0 {
        return String::new();
    }
    if ratio <= 0.0 || !ratio.is_finite() {
        return ".".repeat(width);
    }
    let filled = (ratio * width as f64).ceil() as usize;
    format!(
        "{}{}",
        "#".repeat(filled.min(width)),
        ".".repeat(width.saturating_sub(filled))
    )
}

fn compact_name_part(value: &str, max_len: usize) -> String {
    if value.len() <= max_len {
        return value.to_owned();
    }
    let keep = max_len.saturating_sub(3);
    format!("{}...", value.chars().take(keep).collect::<String>())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::artifacts::{HarnessInvocationStatus, StepHarnessInvocationSummary, StepStatus};
    use crate::github::{GitHubRepo, GitHubTaskSource};
    use crate::test_support::{commit_all, init_git_repo};
    use crate::workflows::types::{HarnessRole, StepMode};

    fn recent_task(
        root: &Utf8Path,
        workflow_id: &str,
        status: TaskStatus,
        created_at: OffsetDateTime,
        steps: Vec<crate::artifacts::StepTaskMetadata>,
    ) -> RecentTask {
        let mut metadata =
            TaskMetadata::new(workflow_id, root.to_path_buf(), None, TaskKind::Workflow, 1);
        metadata.status = status;
        metadata.created_at = created_at;
        metadata.updated_at = created_at;
        metadata.steps = steps;
        let task_dir = task_root(root, metadata.id);
        fs::create_dir_all(&task_dir).unwrap();
        RecentTask { metadata, task_dir }
    }

    fn step(
        id: &str,
        harness: HarnessKind,
        model: &str,
        usage: StepUsageMetrics,
        elapsed_ms: u64,
    ) -> crate::artifacts::StepTaskMetadata {
        step_with_role(
            id,
            harness,
            model,
            usage,
            elapsed_ms,
            Some(HarnessRole::WorkflowImplement),
        )
    }

    fn step_with_role(
        id: &str,
        harness: HarnessKind,
        model: &str,
        usage: StepUsageMetrics,
        elapsed_ms: u64,
        role: Option<HarnessRole>,
    ) -> crate::artifacts::StepTaskMetadata {
        crate::artifacts::StepTaskMetadata {
            id: id.to_owned(),
            harness: Some(harness),
            mode: StepMode::ReadOnly,
            status: StepStatus::Completed,
            attempts: 1,
            worktree: None,
            artifact: None,
            patch: None,
            pending_question: None,
            auxiliary_artifacts: Vec::new(),
            warnings: Vec::new(),
            latest_harness_invocation: Some(StepHarnessInvocationSummary {
                step_id: id.to_owned(),
                invocation_index: 1,
                attempt: 1,
                harness,
                role,
                mode: StepMode::ReadOnly,
                status: HarnessInvocationStatus::Completed,
                requested_model: Some(model.to_owned()),
                requested_effort: None,
                requested_service_tier: None,
                actual_model: Some(model.to_owned()),
                actual_effort: None,
                actual_service_tier: None,
                actual_provider: None,
                actual_thread_id: None,
                actual_turn_id: None,
                actual_codex_process_key: None,
                actual_codex_process_cwd: None,
                actual_codex_process_pid: None,
                actual_codex_pool_instance_id: None,
                started_at: OffsetDateTime::UNIX_EPOCH,
                completed_at: Some(OffsetDateTime::UNIX_EPOCH),
                usage,
                request_usage: Vec::new(),
            }),
            usage,
            request_usage: Vec::new(),
            eta_threshold_reached: false,
            explanation_usage: Vec::new(),
            retry_state: Default::default(),
            error: None,
            accumulated_elapsed_ms: elapsed_ms,
            started_at: None,
            completed_at: None,
        }
    }

    fn github_source(labels: &[&str], original_labels: &[&str]) -> GitHubTaskSource {
        GitHubTaskSource {
            repo: GitHubRepo {
                owner: "owner".to_owned(),
                name: "repo".to_owned(),
            },
            issue_id: 1,
            issue_number: 1,
            issue_url: "https://github.com/owner/repo/issues/1".to_owned(),
            labels: labels.iter().map(|label| (*label).to_owned()).collect(),
            original_labels: original_labels
                .iter()
                .map(|label| (*label).to_owned())
                .collect(),
        }
    }

    #[test]
    fn displayed_token_total_does_not_double_count_cached_input() {
        let usage = StepUsageMetrics {
            tokens_read: 1_000,
            tokens_written: 250,
            tokens_cached: 400,
            ..StepUsageMetrics::default()
        };

        assert_eq!(uncached_read_tokens(usage), 600);
        assert_eq!(display_token_total(usage), 1_250);
    }

    #[test]
    fn token_mix_values_use_uncached_read_written_and_cached() {
        let usage = StepUsageMetrics {
            tokens_read: 1_000,
            tokens_written: 250,
            tokens_cached: 400,
            ..StepUsageMetrics::default()
        };

        assert_eq!(token_mix_values(usage), (600, 250, 400));
    }

    #[test]
    fn quality_rate_formatters_show_na_without_source_loc() {
        assert_eq!(
            format_defect_density(2, SourceLocStatus::Unavailable),
            "n/a  defects 2"
        );
        assert_eq!(
            format_defect_density(2, SourceLocStatus::Available(0)),
            "n/a  defects 2"
        );
        assert_eq!(
            format_code_churn_rate(
                ChartLocStats {
                    added: 1,
                    modified: 1,
                    deleted: 1,
                },
                SourceLocStatus::Unavailable,
            ),
            "n/a"
        );
        assert_eq!(
            format_code_churn_rate(ChartLocStats::default(), SourceLocStatus::Available(0)),
            "n/a"
        );
    }

    #[test]
    fn quality_rate_formatters_compute_density_and_churn_rate() {
        assert_eq!(
            format_defect_density(3, SourceLocStatus::Available(1_500)),
            "2.00 / 1K LOC  defects 3"
        );
        assert_eq!(
            format_code_churn_rate(
                ChartLocStats {
                    added: 10,
                    modified: 5,
                    deleted: 1,
                },
                SourceLocStatus::Available(200),
            ),
            "8.00%"
        );
        assert_eq!(
            format_code_churn_rate(ChartLocStats::default(), SourceLocStatus::Available(200)),
            "0.00%"
        );
    }

    #[test]
    fn cost_histogram_uses_nice_linear_buckets_and_sums_totals() {
        let histogram = build_task_cost_histogram(&[
            task_row_with_cost(0.25),
            task_row_with_cost(2.50),
            task_row_with_cost(2.75),
            task_row_with_cost(15.00),
        ]);

        assert_eq!(histogram.no_known_cost_count, 0);
        assert_eq!(histogram.max_count, 2);
        assert_eq!(histogram.buckets.len(), RUN_COST_HISTOGRAM_BUCKETS);
        assert_bucket_bounds(&histogram.buckets[0], 0.0, 2.5);
        assert_bucket_bounds(&histogram.buckets[5], 12.5, 15.0);
        assert_eq!(bucket_counts(&histogram), [1, 2, 0, 0, 0, 1]);
        assert_cost_close(histogram.buckets[1].total_cost_usd, 5.25);
        assert_cost_close(histogram.buckets[5].total_cost_usd, 15.00);
    }

    #[test]
    fn cost_histogram_counts_zero_and_unknown_cost_tasks_separately() {
        let temp = tempfile::tempdir().unwrap();
        let root = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
        let known = recent_task(
            &root,
            "known",
            TaskStatus::Completed,
            OffsetDateTime::UNIX_EPOCH,
            vec![step(
                "known",
                HarnessKind::Codex,
                "gpt-5.5",
                StepUsageMetrics {
                    tokens_read: 100_000,
                    ..StepUsageMetrics::default()
                },
                0,
            )],
        );
        let known_high = recent_task(
            &root,
            "known-high",
            TaskStatus::Completed,
            OffsetDateTime::UNIX_EPOCH,
            vec![step(
                "known-high",
                HarnessKind::Codex,
                "gpt-5.5",
                StepUsageMetrics {
                    tokens_read: 1_000_000,
                    ..StepUsageMetrics::default()
                },
                0,
            )],
        );
        let zero = recent_task(
            &root,
            "zero",
            TaskStatus::Completed,
            OffsetDateTime::UNIX_EPOCH,
            vec![step(
                "zero",
                HarnessKind::Codex,
                "gpt-5.5",
                StepUsageMetrics::default(),
                0,
            )],
        );
        let unknown = recent_task(
            &root,
            "unknown",
            TaskStatus::Completed,
            OffsetDateTime::UNIX_EPOCH,
            vec![step(
                "unknown",
                HarnessKind::Codex,
                "future-model",
                StepUsageMetrics {
                    tokens_read: 2_000,
                    ..StepUsageMetrics::default()
                },
                0,
            )],
        );
        let aggregate = aggregate_charts_for_test(
            &[known, known_high, zero, unknown],
            &ChartsFilterState {
                time: ChartsTimeFilter::All,
                ..ChartsFilterState::default()
            },
            OffsetDateTime::UNIX_EPOCH,
        );

        assert_eq!(aggregate.tasks.len(), 4);
        assert_eq!(aggregate.cost_histogram.no_known_cost_count, 2);
        assert_eq!(
            aggregate
                .cost_histogram
                .buckets
                .iter()
                .map(|bucket| bucket.count)
                .sum::<usize>(),
            2
        );
        assert_eq!(aggregate.cost_histogram.buckets[0].count, 1);
    }

    #[test]
    fn source_loc_counts_tracked_and_git_visible_untracked_source() {
        let temp = tempfile::tempdir().unwrap();
        let root = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
        init_git_repo(&root);
        write_test_file(
            &root,
            "src/lib.rs",
            "fn tracked() {}\nfn tracked_two() {}\n",
        );
        commit_all(&root, "tracked source");
        write_test_file(
            &root,
            "examples/demo.ts",
            "export const a = 1;\nexport const b = 2;\nexport const c = 3;\n",
        );

        assert_eq!(count_source_loc(&root, &CancellationToken::new()), Some(5));
    }

    #[test]
    fn source_loc_excludes_ignored_runtime_build_lock_and_non_source_files() {
        let temp = tempfile::tempdir().unwrap();
        let root = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
        init_git_repo(&root);
        write_test_file(&root, "src/lib.rs", "fn included() {}\n");
        write_test_file(&root, ".gitignore", "ignored.rs\n");
        commit_all(&root, "tracked source");
        write_test_file(&root, "ignored.rs", "fn ignored() {}\n");
        write_test_file(&root, ".forgra/runtime.rs", "fn runtime() {}\n");
        write_test_file(&root, "target/generated.rs", "fn target() {}\n");
        write_test_file(&root, "node_modules/pkg/index.js", "console.log('skip');\n");
        write_test_file(&root, "build/output.rs", "fn build_output() {}\n");
        write_test_file(&root, "Cargo.lock", "[[package]]\nname = \"skip\"\n");
        write_test_file(&root, "package-lock.json", "{}\n");
        write_test_file(&root, "pnpm-lock.yaml", "lockfileVersion: 9\n");
        write_test_file(&root, "yarn.lock", "# yarn lockfile\n");
        write_test_file(&root, "bun.lock", "skip\n");
        write_test_file(&root, "notes.txt", "plain text should not count\n");

        assert_eq!(count_source_loc(&root, &CancellationToken::new()), Some(1));
    }

    #[test]
    fn source_loc_skips_nul_containing_candidate_files() {
        let temp = tempfile::tempdir().unwrap();
        let root = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
        init_git_repo(&root);
        write_test_file(&root, "src/lib.rs", "fn included() {}\n");
        commit_all(&root, "tracked source");
        write_test_file(&root, "src/generated.rs", b"fn skipped() {}\0\n");

        assert_eq!(count_source_loc(&root, &CancellationToken::new()), Some(1));
    }

    #[test]
    fn source_loc_is_unavailable_when_git_listing_fails() {
        let temp = tempfile::tempdir().unwrap();
        let root = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();

        assert_eq!(count_source_loc(&root, &CancellationToken::new()), None);
    }

    #[test]
    fn charts_state_caches_source_loc_for_session() {
        let temp = tempfile::tempdir().unwrap();
        let root = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
        init_git_repo(&root);
        write_test_file(&root, "src/lib.rs", "fn included() {}\n");
        commit_all(&root, "tracked source");
        let mut state = ChartsState::default();

        assert_eq!(
            state.cached_source_loc(&root),
            SourceLocStatus::Available(1)
        );
        state.filters.time = ChartsTimeFilter::All;
        write_test_file(&root, "src/other.rs", "fn later() {}\nfn later_two() {}\n");

        assert_eq!(
            state.cached_source_loc(&root),
            SourceLocStatus::Available(1)
        );
    }

    #[test]
    fn unchanged_task_is_repriced_at_the_ultrafast_boundary() {
        let temp = tempfile::tempdir().unwrap();
        let root = Utf8PathBuf::from_path_buf(temp.path().to_owned()).unwrap();
        let boundary = time::macros::datetime!(2027-03-01 08:00 UTC);
        let usage = StepUsageMetrics {
            tokens_read: 100_000,
            ..Default::default()
        };
        let mut step = step("plan", HarnessKind::Codex, "gpt-6.2-sol", usage, 0);
        step.latest_harness_invocation
            .as_mut()
            .unwrap()
            .actual_service_tier = Some("ultrafast".to_owned());
        let tasks = [recent_task(
            &root,
            "wf",
            TaskStatus::Completed,
            boundary - time::Duration::DAY,
            vec![step],
        )];
        write_json(task_metadata_path(&tasks[0].task_dir), &tasks[0].metadata).unwrap();
        let mut snapshot = TaskDashboardSnapshot::default();
        let mut charts = ChartsState::default();
        for (time, expected) in [(boundary - time::Duration::SECOND, 0.6), (boundary, 1.2)] {
            snapshot = load_task_dashboard_snapshot(
                &root,
                snapshot.recent_cache,
                snapshot.audit_cache,
                vec![],
                PricingPeriod::at(time),
            )
            .unwrap();
            assert_eq!(
                snapshot.dashboard[&tasks[0].metadata.id].cost.known_usd,
                expected
            );
            charts.refresh_task_data(&snapshot.tasks, time);
            assert_eq!(
                charts.cached_aggregation().unwrap().totals.known_cost_usd,
                expected
            );
        }
    }

    #[test]
    fn chart_loc_cache_invalidates_on_patch_signature_change() {
        let temp = tempfile::tempdir().unwrap();
        let root = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
        let run = recent_task(
            &root,
            "wf",
            TaskStatus::Completed,
            OffsetDateTime::UNIX_EPOCH,
            vec![step(
                "implement",
                HarnessKind::Codex,
                "gpt-5.5",
                StepUsageMetrics::default(),
                0,
            )],
        );
        let mut charts = ChartsState::from_filters(ChartsFilterState {
            time: ChartsTimeFilter::All,
            ..ChartsFilterState::default()
        });

        write_chart_patch(&run, &added_lines_patch(3));
        reset_chart_loc_load_count();
        charts.refresh_task_data(std::slice::from_ref(&run), OffsetDateTime::UNIX_EPOCH);
        assert_eq!(chart_loc_load_count(), 1);
        assert_eq!(
            charts.cached_aggregation().unwrap().totals.loc,
            ChartLocStats {
                added: 3,
                modified: 0,
                deleted: 0,
            }
        );

        charts.refresh_task_data(std::slice::from_ref(&run), OffsetDateTime::UNIX_EPOCH);
        assert_eq!(chart_loc_load_count(), 1);

        write_chart_patch(&run, &added_lines_patch(8));
        charts.refresh_task_data(std::slice::from_ref(&run), OffsetDateTime::UNIX_EPOCH);
        assert_eq!(chart_loc_load_count(), 2);
        assert_eq!(charts.cached_aggregation().unwrap().totals.loc.total(), 8);
    }

    #[test]
    fn chart_loc_cache_invalidates_on_artifact_fallback_signature_change() {
        let temp = tempfile::tempdir().unwrap();
        let root = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
        let mut run = recent_task(
            &root,
            "wf",
            TaskStatus::Completed,
            OffsetDateTime::UNIX_EPOCH,
            vec![step(
                "implement",
                HarnessKind::Codex,
                "gpt-5.5",
                StepUsageMetrics::default(),
                0,
            )],
        );
        run.metadata.steps[0].artifact = Some("artifacts/implement.json".to_owned());
        let mut charts = ChartsState::from_filters(ChartsFilterState {
            time: ChartsTimeFilter::All,
            ..ChartsFilterState::default()
        });

        write_implementation_artifact(&run, 2, 0, 0);
        reset_chart_loc_load_count();
        charts.refresh_task_data(std::slice::from_ref(&run), OffsetDateTime::UNIX_EPOCH);
        assert_eq!(chart_loc_load_count(), 1);
        assert_eq!(charts.cached_aggregation().unwrap().totals.loc.total(), 2);

        write_implementation_artifact(&run, 123, 0, 0);
        charts.refresh_task_data(std::slice::from_ref(&run), OffsetDateTime::UNIX_EPOCH);
        assert_eq!(chart_loc_load_count(), 2);
        assert_eq!(charts.cached_aggregation().unwrap().totals.loc.total(), 123);
    }

    #[test]
    fn chart_filter_changes_recompute_aggregate_without_reloading_loc() {
        let temp = tempfile::tempdir().unwrap();
        let root = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
        let run = recent_task(
            &root,
            "wf-a",
            TaskStatus::Completed,
            OffsetDateTime::UNIX_EPOCH,
            vec![step(
                "implement",
                HarnessKind::Codex,
                "gpt-5.5",
                StepUsageMetrics::default(),
                0,
            )],
        );
        write_chart_patch(&run, &added_lines_patch(5));
        let mut charts = ChartsState::from_filters(ChartsFilterState {
            time: ChartsTimeFilter::All,
            ..ChartsFilterState::default()
        });

        reset_chart_loc_load_count();
        charts.refresh_task_data(std::slice::from_ref(&run), OffsetDateTime::UNIX_EPOCH);
        assert_eq!(chart_loc_load_count(), 1);
        assert_eq!(charts.cached_aggregation().unwrap().tasks.len(), 1);

        charts.filters.workflows.insert("wf-b".to_owned());
        charts.refresh_filters(std::slice::from_ref(&run), OffsetDateTime::UNIX_EPOCH);
        assert_eq!(chart_loc_load_count(), 1);
        assert!(charts.cached_aggregation().unwrap().tasks.is_empty());

        charts.filters.workflows.clear();
        charts.refresh_filters(std::slice::from_ref(&run), OffsetDateTime::UNIX_EPOCH);
        assert_eq!(chart_loc_load_count(), 1);
        assert_eq!(charts.cached_aggregation().unwrap().totals.loc.total(), 5);
    }

    #[test]
    fn step_cost_time_sort_orders_by_cost_time_then_step_id() {
        let temp = tempfile::tempdir().unwrap();
        let root = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
        let priced_usage = |tokens_read| StepUsageMetrics {
            tokens_read,
            ..StepUsageMetrics::default()
        };
        let run = recent_task(
            &root,
            "wf",
            TaskStatus::Completed,
            OffsetDateTime::UNIX_EPOCH,
            vec![
                step_with_role(
                    "omega",
                    HarnessKind::Codex,
                    "gpt-5.5",
                    priced_usage(4_000_000),
                    100_000,
                    None,
                ),
                step_with_role(
                    "review",
                    HarnessKind::Codex,
                    "gpt-5.5",
                    priced_usage(1_000),
                    1_000,
                    None,
                ),
                step_with_role(
                    "alpha",
                    HarnessKind::Codex,
                    "gpt-5.5",
                    priced_usage(5_000_000),
                    1_000,
                    None,
                ),
                step_with_role(
                    "implement",
                    HarnessKind::Codex,
                    "gpt-5.5",
                    priced_usage(1_000),
                    1_000,
                    Some(HarnessRole::WorkflowImplement),
                ),
                step_with_role(
                    "plan",
                    HarnessKind::Codex,
                    "gpt-5.5",
                    priced_usage(1_000),
                    1_000,
                    None,
                ),
            ],
        );

        let aggregate = aggregate_charts_for_test(
            &[run],
            &ChartsFilterState {
                time: ChartsTimeFilter::All,
                ..ChartsFilterState::default()
            },
            OffsetDateTime::UNIX_EPOCH,
        );
        let visible_ids = aggregate
            .step_cost_time
            .iter()
            .map(|step| step.step_id.as_str())
            .collect::<Vec<_>>();

        assert_eq!(
            visible_ids,
            ["alpha", "omega", "implement", "plan", "review"]
        );
    }

    #[test]
    fn step_cost_time_elapsed_uses_completed_step_timestamps() {
        let temp = tempfile::tempdir().unwrap();
        let root = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
        let mut plan = step_with_role(
            "plan",
            HarnessKind::Codex,
            "gpt-5.5",
            StepUsageMetrics::default(),
            0,
            Some(HarnessRole::WorkflowPlan),
        );
        plan.started_at = Some(OffsetDateTime::UNIX_EPOCH);
        plan.completed_at = Some(OffsetDateTime::UNIX_EPOCH + time::Duration::milliseconds(1_500));
        let mut review = step_with_role(
            "review",
            HarnessKind::Codex,
            "gpt-5.5",
            StepUsageMetrics::default(),
            0,
            Some(HarnessRole::WorkflowReview),
        );
        review.started_at = Some(OffsetDateTime::UNIX_EPOCH);
        review.completed_at =
            Some(OffsetDateTime::UNIX_EPOCH + time::Duration::milliseconds(2_500));
        let run = recent_task(
            &root,
            "wf",
            TaskStatus::Completed,
            OffsetDateTime::UNIX_EPOCH,
            vec![plan, review],
        );

        let aggregate = aggregate_charts_for_test(
            &[run],
            &ChartsFilterState {
                time: ChartsTimeFilter::All,
                ..ChartsFilterState::default()
            },
            OffsetDateTime::UNIX_EPOCH,
        );

        assert_eq!(aggregate.totals.elapsed_ms, 4_000);
        assert_eq!(aggregate.step_cost_time[0].step_id, "review");
        assert_eq!(aggregate.step_cost_time[0].elapsed_ms, 2_500);
        assert_eq!(aggregate.step_cost_time[1].step_id, "plan");
        assert_eq!(aggregate.step_cost_time[1].elapsed_ms, 1_500);
    }

    #[test]
    fn unified_diff_loc_pairs_added_and_deleted_lines_as_modified() {
        let patch = "\
diff --git a/a.txt b/a.txt
@@ -1,4 +1,5 @@
 context
-old one
-old two
+new one
+new two
+new three
 context
@@ -9,2 +10,1 @@
-removed
 context
";
        let stats = parse_unified_diff_loc(patch).unwrap();

        assert_eq!(
            stats,
            ChartLocStats {
                added: 1,
                modified: 2,
                deleted: 1,
            }
        );
    }

    #[test]
    fn binary_or_unavailable_patch_has_no_loc_stats() {
        assert_eq!(
            parse_unified_diff_loc("diff --git a/a.bin b/a.bin\nBinary files differ\n"),
            None
        );
    }

    #[test]
    fn implementation_artifact_stats_are_fallback_loc_source() {
        let temp = tempfile::tempdir().unwrap();
        let root = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
        let mut run = recent_task(
            &root,
            "wf",
            TaskStatus::Completed,
            OffsetDateTime::UNIX_EPOCH,
            vec![step(
                "implement",
                HarnessKind::Codex,
                "gpt-5.5",
                StepUsageMetrics::default(),
                0,
            )],
        );
        run.metadata.steps[0].artifact = Some("artifacts/implement.json".to_owned());
        fs::create_dir_all(run.task_dir.join("artifacts")).unwrap();
        write_json(
            run.task_dir.join("artifacts/implement.json"),
            &ImplementationResult {
                summary: "implemented change".to_owned(),
                validation_summary: "not run".to_owned(),
                changed_files: vec!["src/lib.rs".to_owned()],
                file_line_stats: Some(vec![crate::workflows::types::ImplementationFileLineStats {
                    path: "src/lib.rs".to_owned(),
                    deleted: 2,
                    added: 5,
                    modified: 3,
                }]),
                patch_artifact: None,
            },
        )
        .unwrap();

        assert_eq!(
            task_loc_stats(&run, &CancellationToken::new()),
            Some(ChartLocStats {
                added: 5,
                modified: 3,
                deleted: 2,
            })
        );
    }

    #[test]
    fn aggregation_reports_cost_per_1k_changed_loc() {
        let temp = tempfile::tempdir().unwrap();
        let root = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
        let run = recent_task(
            &root,
            "wf",
            TaskStatus::Completed,
            OffsetDateTime::UNIX_EPOCH,
            vec![step(
                "implement",
                HarnessKind::Codex,
                "gpt-5.5",
                StepUsageMetrics {
                    tokens_read: 1_000_000,
                    ..StepUsageMetrics::default()
                },
                0,
            )],
        );
        write_chart_patch(&run, &added_lines_patch(500));
        let filters = ChartsFilterState {
            time: ChartsTimeFilter::All,
            ..ChartsFilterState::default()
        };

        let aggregate = aggregate_charts_for_test(&[run], &filters, OffsetDateTime::UNIX_EPOCH);

        assert!(aggregate.totals.known_cost_usd > 0.0);
        assert_eq!(aggregate.totals.loc.total(), 500);
        assert!(
            (aggregate.totals.cost_per_1k_loc_usd - (aggregate.totals.known_cost_usd * 2.0)).abs()
                < 0.000_000_1
        );
    }

    #[test]
    fn aggregation_respects_rolling_window_and_run_filters() {
        let temp = tempfile::tempdir().unwrap();
        let root = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
        let now = OffsetDateTime::UNIX_EPOCH + time::Duration::days(100);
        let recent = recent_task(
            &root,
            "wf-a",
            TaskStatus::Completed,
            now - time::Duration::days(2),
            vec![step(
                "plan",
                HarnessKind::Codex,
                "gpt-5.5",
                StepUsageMetrics {
                    tokens_read: 1_000_000,
                    ..StepUsageMetrics::default()
                },
                1_000,
            )],
        );
        let old = recent_task(
            &root,
            "wf-b",
            TaskStatus::Failed,
            now - time::Duration::days(10),
            vec![step(
                "plan",
                HarnessKind::Codex,
                "gpt-5.5",
                StepUsageMetrics {
                    tokens_read: 1_000_000,
                    ..StepUsageMetrics::default()
                },
                1_000,
            )],
        );

        let aggregate =
            aggregate_charts_for_test(&[recent, old], &ChartsFilterState::default(), now);

        assert_eq!(aggregate.tasks.len(), 1);
        assert_eq!(aggregate.tasks[0].workflow_id, "wf-a");
        assert_eq!(aggregate.totals.usage.tokens_read, 1_000_000);
    }

    #[test]
    fn defect_labels_match_exact_case_insensitive_across_run_and_github_sources() {
        let temp = tempfile::tempdir().unwrap();
        let root = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
        let mut task_labels = recent_task(
            &root,
            "wf",
            TaskStatus::Completed,
            OffsetDateTime::UNIX_EPOCH,
            Vec::new(),
        );
        task_labels.metadata.labels = vec!["Bug".to_owned(), "defect".to_owned()];
        let mut github_labels = recent_task(
            &root,
            "wf",
            TaskStatus::Completed,
            OffsetDateTime::UNIX_EPOCH,
            Vec::new(),
        );
        github_labels.metadata.github_source = Some(github_source(&["DEFECT"], &[]));
        let mut github_original_labels = recent_task(
            &root,
            "wf",
            TaskStatus::Completed,
            OffsetDateTime::UNIX_EPOCH,
            Vec::new(),
        );
        github_original_labels.metadata.github_source = Some(github_source(&[], &["bug"]));
        let mut non_exact = recent_task(
            &root,
            "wf",
            TaskStatus::Completed,
            OffsetDateTime::UNIX_EPOCH,
            Vec::new(),
        );
        non_exact.metadata.labels =
            vec!["bugfix".to_owned(), "defects".to_owned(), "#bug".to_owned()];
        let mut non_workflow = recent_task(
            &root,
            "wf",
            TaskStatus::Completed,
            OffsetDateTime::UNIX_EPOCH,
            Vec::new(),
        );
        non_workflow.metadata.kind = TaskKind::SubtaskGroup {
            title: "group".to_owned(),
        };
        non_workflow.metadata.labels = vec!["bug".to_owned()];

        let aggregate = aggregate_charts_for_test(
            &[
                task_labels,
                github_labels,
                github_original_labels,
                non_exact,
                non_workflow,
            ],
            &ChartsFilterState {
                time: ChartsTimeFilter::All,
                ..ChartsFilterState::default()
            },
            OffsetDateTime::UNIX_EPOCH,
        );

        assert_eq!(aggregate.defect_count, 3);
        assert_eq!(aggregate.tasks.len(), 4);
    }

    #[test]
    fn defect_count_respects_run_filters_and_ignores_harness_model_filters() {
        let temp = tempfile::tempdir().unwrap();
        let root = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
        let now = OffsetDateTime::UNIX_EPOCH + time::Duration::days(100);
        let mut matching = recent_task(
            &root,
            "wf-a",
            TaskStatus::Completed,
            now - time::Duration::days(2),
            vec![step(
                "implement",
                HarnessKind::Antigravity,
                "claude-sonnet-5-5",
                StepUsageMetrics {
                    tokens_read: 1_000,
                    ..StepUsageMetrics::default()
                },
                1_000,
            )],
        );
        matching.metadata.labels = vec!["bug".to_owned()];
        let mut old = recent_task(
            &root,
            "wf-a",
            TaskStatus::Completed,
            now - time::Duration::days(10),
            Vec::new(),
        );
        old.metadata.labels = vec!["bug".to_owned()];
        let mut other_workflow = recent_task(
            &root,
            "wf-b",
            TaskStatus::Completed,
            now - time::Duration::days(2),
            Vec::new(),
        );
        other_workflow.metadata.labels = vec!["bug".to_owned()];
        let mut other_status = recent_task(
            &root,
            "wf-a",
            TaskStatus::Failed,
            now - time::Duration::days(2),
            Vec::new(),
        );
        other_status.metadata.labels = vec!["bug".to_owned()];
        let mut filters = ChartsFilterState::default();
        filters.workflows.insert("wf-a".to_owned());
        filters.statuses.insert("completed".to_owned());
        filters.harnesses.insert("codex".to_owned());
        filters.models.insert("gpt-5.5".to_owned());

        let aggregate = aggregate_charts_for_test(
            &[matching, old, other_workflow, other_status],
            &filters,
            now,
        );

        assert_eq!(aggregate.defect_count, 1);
        assert_eq!(aggregate.tasks.len(), 1);
        assert!(aggregate.step_cost_time.is_empty());
        assert_eq!(aggregate.totals.elapsed_ms, 0);
    }

    #[test]
    fn harness_and_model_filters_apply_to_step_contributions_not_tasks() {
        let temp = tempfile::tempdir().unwrap();
        let root = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
        let run = recent_task(
            &root,
            "wf",
            TaskStatus::Completed,
            OffsetDateTime::UNIX_EPOCH,
            vec![
                step(
                    "plan",
                    HarnessKind::Codex,
                    "gpt-5.5",
                    StepUsageMetrics {
                        tokens_read: 1_000_000,
                        ..StepUsageMetrics::default()
                    },
                    1_000,
                ),
                step(
                    "review",
                    HarnessKind::Antigravity,
                    "claude-sonnet-5-5",
                    StepUsageMetrics {
                        tokens_read: 1_000_000,
                        ..StepUsageMetrics::default()
                    },
                    2_000,
                ),
            ],
        );
        let mut filters = ChartsFilterState {
            time: ChartsTimeFilter::All,
            ..ChartsFilterState::default()
        };
        filters.harnesses.insert("antigravity".to_owned());
        filters.models.insert("claude-sonnet-5-5".to_owned());

        let aggregate = aggregate_charts_for_test(&[run], &filters, OffsetDateTime::UNIX_EPOCH);

        assert_eq!(aggregate.tasks.len(), 1);
        assert_eq!(aggregate.step_cost_time.len(), 1);
        assert_eq!(aggregate.step_cost_time[0].step_id, "review");
        assert_eq!(aggregate.totals.elapsed_ms, 2_000);
        assert_eq!(aggregate.cost_histogram.no_known_cost_count, 0);
        assert_cost_close(aggregate.cost_histogram.buckets[4].total_cost_usd, 2.0);
    }

    #[test]
    fn time_filter_is_not_a_picker_set_filter() {
        assert_eq!(ChartsFilterKind::Time.as_set_filter(), None);
        assert_eq!(
            ChartsFilterKind::Workflow.as_set_filter(),
            Some(ChartsSetFilterKind::Workflow)
        );
        assert_eq!(
            ChartsFilterKind::Status.as_set_filter(),
            Some(ChartsSetFilterKind::Status)
        );
        assert_eq!(
            ChartsFilterKind::Harness.as_set_filter(),
            Some(ChartsSetFilterKind::Harness)
        );
        assert_eq!(
            ChartsFilterKind::Model.as_set_filter(),
            Some(ChartsSetFilterKind::Model)
        );
    }

    #[test]
    fn charts_focus_reaches_cost_histogram_before_step_bars() {
        assert_eq!(
            ChartsFocusRegion::Model.next(),
            ChartsFocusRegion::CostHistogram
        );
        assert_eq!(
            ChartsFocusRegion::CostHistogram.next(),
            ChartsFocusRegion::StepBars
        );
        assert_eq!(
            ChartsFocusRegion::StepBars.previous(),
            ChartsFocusRegion::CostHistogram
        );
    }

    #[test]
    fn explain_charts_keep_parent_model_and_add_independent_cost() {
        let (_work, root) = crate::test_support::temp_utf8_dir();
        let now = time::macros::datetime!(2026-12-15 12:00 UTC);
        let mut plan = step(
            "plan",
            HarnessKind::Codex,
            "gpt-5.3-codex",
            StepUsageMetrics {
                tokens_written: 1000,
                ..Default::default()
            },
            100,
        );
        let base = estimate_step_cost_result_at(&plan, PricingPeriod::at(now))
            .unwrap()
            .amount()
            .unwrap();
        let model = step_model_filter_value(&plan);
        let record = crate::tui::explain::sample_usage(1, now);
        record.publish(&mut plan.explanation_usage);
        record.publish(&mut plan.explanation_usage);
        let task = recent_task(&root, "plan", TaskStatus::Completed, now, vec![plan]);
        let filters = ChartsFilterState {
            time: ChartsTimeFilter::All,
            models: [model].into(),
            ..Default::default()
        };
        let totals = aggregate_charts_for_test(&[task], &filters, now).totals;
        assert_cost_close(totals.known_cost_usd, base + 1.0);
        assert_eq!(totals.usage.tokens_written, 26_000);
    }

    #[test]
    fn opencode_catalog_estimates_mark_chart_costs_and_mixed_totals() {
        let (_work, root) = crate::test_support::temp_utf8_dir();
        let now = time::macros::datetime!(2026-12-15 12:00 UTC);
        let mut opencode = step(
            "implement",
            HarnessKind::OpenCode,
            "opencode-go/gpt-6-luna",
            StepUsageMetrics {
                tokens_read: 1_000_000,
                ..Default::default()
            },
            1_000,
        );
        opencode.request_usage = vec![RequestUsageRecord {
            provider: Some("opencode".into()),
            reported_turn_usd: Some(0.into()),
            thread_id: Some("thread".into()),
            turn_id: Some("turn".into()),
            model: Some("GPT-6 Luna".into()),
            model_id: Some("opencode-go/gpt-6-luna".into()),
            input_tokens: 1_000_000,
            output_tokens: 0,
            cache_write_input_tokens: Some(0),
            ..Default::default()
        }];
        let mut exact = step(
            "review",
            HarnessKind::Codex,
            "gpt-5.5",
            StepUsageMetrics {
                tokens_read: 100_000,
                ..Default::default()
            },
            2_000,
        );
        exact.request_usage = vec![RequestUsageRecord {
            provider: Some("openai".into()),
            thread_id: Some("thread".into()),
            turn_id: Some("turn".into()),
            model: Some("gpt-5.5".into()),
            service_tier: Some("standard".into()),
            input_tokens: 100_000,
            output_tokens: 0,
            cache_write_input_tokens: Some(0),
            ..Default::default()
        }];
        let task = recent_task(
            &root,
            "wf",
            TaskStatus::Completed,
            now,
            vec![opencode, exact],
        );
        let filters = ChartsFilterState {
            time: ChartsTimeFilter::All,
            ..Default::default()
        };
        let aggregate = aggregate_charts_for_test(&[task], &filters, now);

        assert!(aggregate.totals.cost_incomplete);
        assert_eq!(
            format_chart_cost(
                aggregate.totals.known_cost_usd,
                aggregate.totals.cost_incomplete,
                aggregate.totals.cost_partial,
            ),
            "~$0.70"
        );
        assert_eq!(
            format_cost_per_loc(
                aggregate.totals.cost_per_1k_loc_usd,
                aggregate.totals.text_estimated,
                aggregate.totals.cost_incomplete,
            ),
            "~$0.00"
        );
        assert_eq!(
            format_chart_cost(
                aggregate.totals.unattributed_cost_usd,
                aggregate.totals.cost_incomplete,
                false,
            ),
            "~$0.70"
        );
        let opencode_row = aggregate
            .step_cost_time
            .iter()
            .find(|row| row.step_id == "implement")
            .unwrap();
        assert!(opencode_row.cost_incomplete);
        assert_eq!(
            format_chart_cost(
                opencode_row.known_cost_usd,
                opencode_row.cost_incomplete,
                false
            ),
            "~$0.20"
        );
        let exact_row = aggregate
            .step_cost_time
            .iter()
            .find(|row| row.step_id == "review")
            .unwrap();
        assert!(!exact_row.cost_incomplete);
        assert_eq!(
            format_chart_cost(exact_row.known_cost_usd, exact_row.cost_incomplete, false),
            "$0.50"
        );
        let bucket = aggregate
            .cost_histogram
            .buckets
            .iter()
            .find(|bucket| bucket.total_cost_usd > 0.0)
            .unwrap();
        assert!(bucket.cost_incomplete);
        assert_eq!(
            format_chart_cost(bucket.total_cost_usd, bucket.cost_incomplete, false),
            "~$0.70"
        );
    }

    #[test]
    fn live_text_chart_contributions_keep_the_approximate_marker() {
        use crate::acp::live_usage::LiveSegment;
        use crate::acp::provider::Provider as AcpProvider;
        let snapshot = LiveUsage {
            provider: AcpProvider::OpenCode,
            prompts: [(
                1,
                vec![LiveSegment {
                    model_id: Some("opencode-go/gpt-6-luna".into()),
                    input_chars: 4_000_000,
                    ..Default::default()
                }],
            )]
            .into(),
            ..Default::default()
        };
        let result = estimate_live_acp_cost(&snapshot, PricingPeriod::Verified);
        let contribution = usage_contribution(live_chart_usage(&snapshot), Some(result), 1_000);
        assert!(contribution.text_estimated);
        assert!(contribution.cost_incomplete);
        assert_eq!(
            format_chart_cost_flags(
                contribution.known_cost_usd.unwrap(),
                contribution.text_estimated,
                contribution.cost_incomplete,
                contribution.cost_partial,
            ),
            "≈$0.10"
        );
    }

    #[test]
    fn acp_charts_preserve_partial_and_reported_turn_costs() {
        let (_work, root) = crate::test_support::temp_utf8_dir();
        let mut step = step(
            "ask",
            HarnessKind::Antigravity,
            "Gemini 4 Neon",
            Default::default(),
            100,
        );
        step.request_usage.push(RequestUsageRecord {
            input_tokens: 40_000,
            incomplete_reasons: vec![
                "output_tokens_missing".into(),
                "request_boundaries_unknown".into(),
            ],
            ..Default::default()
        });
        let now = OffsetDateTime::UNIX_EPOCH;
        let mut task = recent_task(&root, "ask", TaskStatus::Completed, now, vec![step]);
        let filters = ChartsFilterState {
            time: ChartsTimeFilter::All,
            ..Default::default()
        };
        for (reported, expected) in [
            (None, "~$0.12+"),
            (serde_json::Number::from_f64(0.2), "$0.20"),
        ] {
            task.metadata.steps[0].request_usage[0].reported_turn_usd = reported;
            let chart = aggregate_charts_for_test(std::slice::from_ref(&task), &filters, now);
            let totals = chart.totals;
            assert_eq!(
                format_chart_cost(
                    totals.known_cost_usd,
                    totals.cost_incomplete,
                    totals.cost_partial
                ),
                expected
            );
        }
    }

    #[test]
    fn unknown_price_usage_is_separated_and_no_loc_cost_is_unattributed() {
        let temp = tempfile::tempdir().unwrap();
        let root = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
        let run = recent_task(
            &root,
            "wf",
            TaskStatus::Completed,
            OffsetDateTime::UNIX_EPOCH,
            vec![
                step(
                    "known",
                    HarnessKind::Codex,
                    "gpt-5.5",
                    StepUsageMetrics {
                        tokens_read: 1_000_000,
                        tokens_written: 1_000,
                        tokens_cached: 100_000,
                        ..StepUsageMetrics::default()
                    },
                    0,
                ),
                step(
                    "unknown",
                    HarnessKind::Codex,
                    "future-model",
                    StepUsageMetrics {
                        tokens_read: 2_000,
                        ..StepUsageMetrics::default()
                    },
                    0,
                ),
            ],
        );
        let filters = ChartsFilterState {
            time: ChartsTimeFilter::All,
            ..ChartsFilterState::default()
        };

        let aggregate = aggregate_charts_for_test(&[run], &filters, OffsetDateTime::UNIX_EPOCH);

        assert!(aggregate.totals.known_cost_usd > 0.0);
        assert_eq!(aggregate.totals.unknown_price_usage.tokens_read, 2_000);
        assert_eq!(
            aggregate.totals.unattributed_cost_usd,
            aggregate.totals.known_cost_usd
        );
        assert_eq!(aggregate.totals.cost_per_1k_loc_usd, 0.0);
    }

    fn write_test_file(root: &Utf8Path, relative_path: &str, contents: impl AsRef<[u8]>) {
        let path = root.join(relative_path);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, contents).unwrap();
    }

    fn write_chart_patch(run: &RecentTask, patch: &str) {
        fs::create_dir_all(&run.task_dir).unwrap();
        fs::write(run.task_dir.join("final.patch"), patch).unwrap();
    }

    fn write_implementation_artifact(run: &RecentTask, added: u32, modified: u32, deleted: u32) {
        let artifact = run.metadata.steps[0].artifact.as_deref().unwrap();
        let artifact_path = run.task_dir.join(artifact);
        fs::create_dir_all(artifact_path.parent().unwrap()).unwrap();
        write_json(
            artifact_path,
            &ImplementationResult {
                summary: "implemented change".to_owned(),
                validation_summary: "not run".to_owned(),
                changed_files: vec!["src/lib.rs".to_owned()],
                file_line_stats: Some(vec![crate::workflows::types::ImplementationFileLineStats {
                    path: "src/lib.rs".to_owned(),
                    deleted,
                    added,
                    modified,
                }]),
                patch_artifact: None,
            },
        )
        .unwrap();
    }

    fn added_lines_patch(lines: usize) -> String {
        let mut patch = format!(
            "diff --git a/src/lib.rs b/src/lib.rs\n--- a/src/lib.rs\n+++ b/src/lib.rs\n@@ -0,0 +1,{lines} @@\n"
        );
        for line in 0..lines {
            patch.push_str(&format!("+line {line}\n"));
        }
        patch
    }

    fn task_row_with_cost(known_cost_usd: f64) -> ChartsTaskRow {
        ChartsTaskRow {
            task_id: Uuid::nil(),
            workflow_id: "wf".to_owned(),
            status: TaskStatus::Completed,
            created_at: OffsetDateTime::UNIX_EPOCH,
            known_cost_usd,
            cost_incomplete: false,
            text_estimated: false,
            cost_partial: false,
            unknown_price_usage: StepUsageMetrics::default(),
            elapsed_ms: 0,
            usage: StepUsageMetrics::default(),
            loc: None,
        }
    }

    fn bucket_counts(histogram: &ChartsCostHistogram) -> [usize; RUN_COST_HISTOGRAM_BUCKETS] {
        let mut counts = [0; RUN_COST_HISTOGRAM_BUCKETS];
        for (index, bucket) in histogram.buckets.iter().enumerate() {
            counts[index] = bucket.count;
        }
        counts
    }

    fn assert_bucket_bounds(bucket: &ChartsCostBucket, lower: f64, upper: f64) {
        assert_cost_close(bucket.lower_usd, lower);
        assert_cost_close(bucket.upper_usd, upper);
    }

    fn assert_cost_close(actual: f64, expected: f64) {
        assert!(
            (actual - expected).abs() < 0.000_000_1,
            "expected {expected}, got {actual}"
        );
    }
}
