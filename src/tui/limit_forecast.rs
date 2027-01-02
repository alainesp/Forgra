use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};

use camino::Utf8Path;
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::artifacts::{
    ArtifactStore, HarnessInvocationAudit, HarnessInvocationStatus, StepStatus, StepTaskMetadata,
    TaskKind, TaskMetadata, TaskStatus, read_json,
};
use crate::harness_adapters::{
    PLAN_DIFFICULTY_INVOCATION as CLASSIFIER, PLAN_LABELING_INVOCATION as LABELER,
};
use crate::harness_catalog::HarnessCatalog;
use crate::harness_config::ForgraConfig;
use crate::rate_limits::{
    CODEX_FIVE_HOUR_WINDOW_MINS, CODEX_WEEKLY_WINDOW_MINS, ProviderRateLimitDetails,
    ProviderRateLimitWindow,
};
use crate::task_options::{builtin_review_step_disabled, disabled_builtin_review};
use crate::task_runner::TaskOptions;
use crate::tui::interactive_sessions::{InteractiveSessionRecord, InteractiveSessionTurnRecord};
use crate::tui::state::RecentTask;
use crate::tui::task_cost::{
    PricingPeriod, estimate_harness_invocations_cost_result, estimate_latest_invocation_cost_usd,
    explanation_cost, format_usd_estimate, main_step_cost, main_turn_cost,
};
use crate::tui::tasks::short_task_id;
use crate::workflows::types::{HarnessKind, HarnessRole, StepKind, ToolSpec};

const LIMIT_HISTORY_SAMPLE_THRESHOLD: usize = 5;
const LIMIT_HISTORY_RECENT_DAYS: i64 = 90;

#[derive(Debug, Clone)]
pub(in crate::tui) struct TaskCostForecastInput {
    pub(in crate::tui) metadata: TaskMetadata,
    pub(in crate::tui) run_options: TaskOptions,
    pub(in crate::tui) harness_config: ForgraConfig,
    pub(in crate::tui) model_catalog: HarnessCatalog,
    pub(in crate::tui) label_definitions_configured: bool,
    prior_calls: ForecastCalls,
}

impl TaskCostForecastInput {
    pub(in crate::tui) fn new(
        metadata: TaskMetadata,
        run_options: TaskOptions,
        harness_config: ForgraConfig,
        model_catalog: HarnessCatalog,
    ) -> Self {
        Self {
            metadata,
            run_options,
            harness_config,
            model_catalog,
            label_definitions_configured: true,
            prior_calls: ForecastCalls::default(),
        }
    }

    pub(in crate::tui) fn with_label_definitions_configured(mut self, configured: bool) -> Self {
        self.label_definitions_configured = configured;
        self
    }

    pub(in crate::tui) fn load_prior_calls(&mut self, store: &ArtifactStore) {
        self.prior_calls = ForecastCalls::load(&self.metadata, store.root());
    }

    pub(in crate::tui) fn limit_task(&self) -> LimitTask<'_> {
        LimitTask::new(&self.metadata, Some(&self.prior_calls))
    }

    #[cfg(test)]
    fn with_defaults(metadata: TaskMetadata) -> Self {
        let options = metadata.runtime_options.clone().unwrap_or_default();
        Self::new(
            metadata,
            options,
            ForgraConfig::default(),
            HarnessCatalog::with_static_fallbacks(),
        )
    }

    fn step_harness_kinds(&self, step: &StepTaskMetadata) -> BTreeSet<HarnessKind> {
        if builtin_review_step_disabled(
            &self.metadata.workflow_id,
            &step.id,
            self.run_options.review_minimum,
        ) || disabled_builtin_review(&self.metadata, &step.id)
        {
            return BTreeSet::new();
        }
        let Some(graph_step) = self
            .metadata
            .graph
            .as_ref()
            .and_then(|graph| graph.step(crate::artifacts::configuration_id(&step.id)))
            .filter(|step| {
                matches!(
                    step.kind,
                    StepKind::Harness
                        | StepKind::Tool {
                            tool: ToolSpec::Git { .. }
                        }
                )
            })
        else {
            return step_harness_kind(step).into_iter().collect();
        };
        if self.metadata.workflow_id == crate::workflows::PLAN_IMPLEMENT_REVIEW_WORKFLOW_ID
            && self.metadata.step("plan").is_some_and(|plan| {
                !matches!(plan.status, StepStatus::Completed | StepStatus::Skipped)
            })
        {
            return crate::task_runner::possible_step_profiles(
                Some(&self.metadata),
                graph_step,
                &self.run_options,
                &self.harness_config,
                &self.model_catalog,
            )
            .into_iter()
            .map(|(_, profile)| profile.harness.real_kind())
            .collect();
        }
        let role = crate::task_runner::selected_role(graph_step, &self.run_options, &self.metadata);
        let (harness, _) = crate::task_runner::resolved_step_harness_options(
            graph_step,
            role,
            &self.run_options,
            &self.harness_config,
            &self.model_catalog,
        );
        BTreeSet::from([harness.real_kind()])
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(in crate::tui) struct CostBand {
    pub(in crate::tui) lower_usd: f64,
    pub(in crate::tui) mean_usd: f64,
    pub(in crate::tui) upper_usd: f64,
    pub(in crate::tui) samples: usize,
}

impl CostBand {
    fn from_samples(samples: &[f64]) -> Option<Self> {
        if samples.len() < LIMIT_HISTORY_SAMPLE_THRESHOLD {
            return None;
        }
        let mean_usd = samples.iter().sum::<f64>() / samples.len() as f64;
        let variance = samples
            .iter()
            .map(|sample| {
                let delta = sample - mean_usd;
                delta * delta
            })
            .sum::<f64>()
            / (samples.len() - 1) as f64;
        let stddev = variance.sqrt();
        Some(Self {
            lower_usd: (mean_usd - stddev).max(0.0),
            mean_usd,
            upper_usd: mean_usd + stddev,
            samples: samples.len(),
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(in crate::tui) struct HarnessCostBand {
    pub(in crate::tui) harness: HarnessKind,
    pub(in crate::tui) band: CostBand,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(in crate::tui) enum LimitWindowKind {
    FiveHour,
    Weekly,
}

impl LimitWindowKind {
    pub(in crate::tui) fn label(self) -> &'static str {
        match self {
            Self::FiveHour => "5h",
            Self::Weekly => "weekly",
        }
    }

    pub(in crate::tui) fn reading(
        self,
        details: &ProviderRateLimitDetails,
    ) -> Option<&ProviderRateLimitWindow> {
        match self {
            Self::FiveHour => details.codex_five_hour_window(),
            Self::Weekly => details.codex_weekly_window(),
        }
    }

    pub(in crate::tui) fn duration(self) -> time::Duration {
        match self {
            Self::FiveHour => time::Duration::minutes(CODEX_FIVE_HOUR_WINDOW_MINS as i64),
            Self::Weekly => time::Duration::minutes(CODEX_WEEKLY_WINDOW_MINS as i64),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::tui) struct LimitWindowObservation {
    pub(in crate::tui) kind: LimitWindowKind,
    pub(in crate::tui) used_percent: f64,
    pub(in crate::tui) resets_at_epoch_secs: Option<i64>,
    pub(in crate::tui) observed_at: OffsetDateTime,
}

#[derive(Debug, Clone, PartialEq)]
pub(in crate::tui) struct LimitWindowDollarEstimate {
    pub(in crate::tui) kind: LimitWindowKind,
    pub(in crate::tui) full_limit_usd: f64,
    pub(in crate::tui) remaining_usd: f64,
    pub(in crate::tui) used_percent: f64,
    pub(in crate::tui) cached_estimated_at: Option<OffsetDateTime>,
}

#[derive(Debug, Clone, PartialEq)]
pub(in crate::tui) struct LimitDollarEstimate {
    pub(in crate::tui) harness: HarnessKind,
    pub(in crate::tui) windows: Vec<LimitWindowDollarEstimate>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(in crate::tui) struct LimitRiskAssessment {
    pub(in crate::tui) harness: HarnessKind,
    pub(in crate::tui) window: LimitWindowKind,
    pub(in crate::tui) remaining_usd: f64,
    pub(in crate::tui) active_reserved_upper_usd: f64,
    pub(in crate::tui) candidate_upper_usd: f64,
    pub(in crate::tui) full_limit_usd: f64,
    pub(in crate::tui) used_percent: f64,
    pub(in crate::tui) cached_estimated_at: Option<OffsetDateTime>,
}

impl LimitRiskAssessment {
    pub(in crate::tui) fn confirmation_message(self, task_id: Uuid, workflow_id: &str) -> String {
        format!(
            "Task {} ({}) may exhaust the {} {} limit: adjusted remaining {}, active reserved {}, this task up to {} (inferred full {}, last reported usage {:.1}%{}). Continue?",
            short_task_id(task_id),
            workflow_id,
            harness_limit_display_name(self.harness),
            self.window.label(),
            format_usd_estimate(self.remaining_usd),
            format_usd_estimate(self.active_reserved_upper_usd),
            format_usd_estimate(self.candidate_upper_usd),
            format_usd_estimate(self.full_limit_usd),
            self.used_percent,
            self.cached_estimated_at
                .map(cached_usage_snapshot_provenance)
                .unwrap_or_default(),
        )
    }
}

// The latest invocation lives in metadata. Earlier ones are retained by the
// dashboard worker so that rendering Charts never has to read audit files.
#[derive(Debug, Default, Clone)]
pub(in crate::tui) struct ForecastCalls(BTreeMap<String, Vec<HarnessInvocationAudit>>);

impl ForecastCalls {
    pub(in crate::tui) fn load(metadata: &TaskMetadata, task_dir: &Utf8Path) -> Self {
        let mut calls = Self::default();
        for execution in &metadata.step_executions {
            let Some(step) = metadata.step(&execution.step_id) else {
                continue;
            };
            if step.id != "plan"
                && step.latest_harness_invocation.as_ref().is_none_or(|call| {
                    call.invocation_index <= 1
                        && step.usage == call.usage
                        && step.request_usage == call.request_usage
                })
            {
                continue;
            }
            let path = crate::artifacts::task_execution_file_path(
                task_dir,
                &execution.execution_dir,
                "harness-invocations.json",
            );
            if let Ok(audits) = read_json(&path) {
                calls.record(step, audits);
            }
        }
        calls
    }

    pub(in crate::tui) fn record(
        &mut self,
        step: &StepTaskMetadata,
        mut audits: Vec<HarnessInvocationAudit>,
    ) {
        let latest = step.latest_harness_invocation.as_ref();
        // Auxiliary calls can finish after the main invocation without replacing its summary.
        audits.retain(|call| {
            latest.is_some_and(|last| call.invocation_index < last.invocation_index)
                || call.role == Some(HarnessRole::Fast)
                || call.step_id == CLASSIFIER
                || call.step_id == LABELER
        });
        if !audits.is_empty() {
            self.0.entry(step.id.clone()).or_default().extend(audits);
        }
    }
}

#[derive(Clone, Copy)]
pub(in crate::tui) struct LimitTask<'a> {
    metadata: &'a TaskMetadata,
    prior_calls: Option<&'a ForecastCalls>,
    running_at_reading: &'a [StepTaskMetadata],
}

pub(in crate::tui) struct RunningLimitSteps(BTreeMap<Uuid, Vec<StepTaskMetadata>>);

impl RunningLimitSteps {
    pub(in crate::tui) fn capture(tasks: &[RecentTask], now: OffsetDateTime) -> Self {
        // Usage is cumulative and has no per-request timestamps. Keep only
        // in-flight steps so a later dashboard cannot rewrite this sample.
        let mut running = BTreeMap::<_, Vec<_>>::new();
        for task in tasks {
            for step in &task.metadata.steps {
                if step.status == StepStatus::Running
                    && step_harness_kind(step) == Some(HarnessKind::Codex)
                    && step
                        .latest_harness_invocation
                        .as_ref()
                        .map(|call| call.started_at)
                        .or(step.started_at)
                        .is_none_or(|start| start <= now)
                {
                    running
                        .entry(task.metadata.id)
                        .or_default()
                        .push(step.clone());
                }
            }
        }
        Self(running)
    }

    pub(in crate::tui) fn attach<'a>(&'a self, tasks: &mut [LimitTask<'a>]) {
        for task in tasks {
            task.running_at_reading = self.0.get(&task.metadata.id).map_or(&[], Vec::as_slice);
        }
    }
}

impl<'a> LimitTask<'a> {
    pub(in crate::tui) fn new(
        metadata: &'a TaskMetadata,
        prior_calls: Option<&'a ForecastCalls>,
    ) -> Self {
        Self {
            metadata,
            prior_calls,
            running_at_reading: &[],
        }
    }

    fn step_cost(
        self,
        step: &StepTaskMetadata,
        harness: HarnessKind,
        period: PricingPeriod,
        scope: CostScope,
    ) -> Option<f64> {
        self.request_cost(step, harness, period, scope, None)
    }

    fn request_cost(
        self,
        step: &StepTaskMetadata,
        harness: HarnessKind,
        period: PricingPeriod,
        scope: CostScope,
        purpose: Option<&str>,
    ) -> Option<f64> {
        let prior = self.prior_calls.and_then(|calls| calls.0.get(&step.id));
        let mut total = None;
        for record in &step.explanation_usage {
            if purpose.is_none()
                && record.harness.real_kind() == harness
                && scope.includes(
                    record.updated_at,
                    record.origin_index,
                    HarnessInvocationStatus::Completed,
                )
                && let Some(cost) =
                    explanation_cost(record, period).and_then(|cost| cost.spend_amount())
            {
                *total.get_or_insert(0.0) += cost;
            }
        }
        if let Some(calls) = prior {
            for call in calls {
                if purpose.is_none_or(|id| id == call.step_id)
                    && call.harness.real_kind() == harness
                    && scope.includes(
                        call.completed_at.unwrap_or(call.started_at),
                        call.attempt,
                        call.status,
                    )
                    && let Some(cost) =
                        estimate_harness_invocations_cost_result(std::slice::from_ref(call), period)
                            .and_then(|cost| cost.spend_amount())
                {
                    *total.get_or_insert(0.0) += cost;
                }
            }
        }
        let latest = step.latest_harness_invocation.as_ref();
        if purpose == Some(CLASSIFIER)
            || purpose == Some(LABELER)
            || (step.id == "plan"
                && latest.is_none()
                && (prior.is_some()
                    || self
                        .metadata
                        .latest_step_execution("plan")
                        .is_some_and(|e| {
                            e.interactive_import || e.difficulty.is_some() || e.labeling.is_some()
                        })))
        {
            return total;
        }
        let completed = latest
            .and_then(|call| call.completed_at)
            .or(step.completed_at);
        let mut timestamp = completed.unwrap_or(self.metadata.updated_at);
        let mut step = step;
        if let CostScope::Window(start, end) = scope {
            if timestamp > end {
                // Completion and running updates can both arrive after the
                // reading. Use the saved usage only for the same invocation.
                let invocation = |step: &StepTaskMetadata| {
                    step.latest_harness_invocation
                        .as_ref()
                        .map(|call| (call.attempt, call.invocation_index))
                };
                let Some(saved) = self
                    .running_at_reading
                    .iter()
                    .find(|saved| saved.id == step.id && invocation(saved) == invocation(step))
                else {
                    return total;
                };
                step = saved;
                timestamp = end;
            } else if completed.is_none() && step.status == StepStatus::Running {
                // A call spanning a reset carries its cumulative usage into
                // the new baseline, even before its first post-reset update.
                timestamp = timestamp.max(start);
            }
        }
        if step_harness_kind(step) != Some(harness) {
            return total;
        }
        let included = match latest {
            Some(call) => scope.includes(timestamp, call.attempt, call.status),
            None => scope.includes(timestamp, 1, HarnessInvocationStatus::Completed),
        };
        if included {
            let cost = if prior.is_some()
                || (step.id == "plan"
                    && latest.is_some()
                    && self
                        .metadata
                        .latest_step_execution("plan")
                        .is_some_and(|e| e.difficulty.is_some() || e.labeling.is_some()))
                || matches!(scope, CostScope::Continuing(_))
            {
                estimate_latest_invocation_cost_usd(step, period)
            } else {
                main_step_cost(step, period).and_then(|cost| cost.spend_amount())
            };
            if let Some(cost) = cost {
                *total.get_or_insert(0.0) += cost;
            }
        }
        total
    }
}

#[derive(Clone, Copy)]
enum CostScope {
    All,
    Window(OffsetDateTime, OffsetDateTime),
    Continuing(u32),
}

impl CostScope {
    fn includes(self, at: OffsetDateTime, attempt: u32, status: HarnessInvocationStatus) -> bool {
        match self {
            Self::All => true,
            Self::Window(start, end) => (start..=end).contains(&at),
            Self::Continuing(current) => {
                attempt == current && status != HarnessInvocationStatus::Failed
            }
        }
    }
}

// Overlay durable launch and active metadata by task ID so a task never
// contributes both versions of its usage.
fn latest_tasks<'a>(tasks: impl Iterator<Item = LimitTask<'a>>) -> Vec<LimitTask<'a>> {
    let mut latest = BTreeMap::<Uuid, LimitTask<'a>>::new();
    for task in tasks {
        if latest
            .get(&task.metadata.id)
            .is_none_or(|old| old.metadata.updated_at <= task.metadata.updated_at)
        {
            latest.insert(task.metadata.id, task);
        }
    }
    latest.into_values().collect()
}

#[derive(Clone, Default)]
pub(in crate::tui) struct LimitForecastContext<'a> {
    tasks: Cow<'a, [LimitTask<'a>]>,
    active_tasks: &'a [TaskCostForecastInput],
    sessions: &'a [InteractiveSessionRecord],
    limit_estimates: &'a [LimitDollarEstimate],
}

impl<'a> LimitForecastContext<'a> {
    pub(in crate::tui) fn from_slice(tasks: &'a [LimitTask<'a>]) -> Self {
        Self {
            tasks: Cow::Borrowed(tasks),
            ..Self::default()
        }
    }

    #[allow(dead_code)] // Consumed by Wave 2 data producers and pure tests.
    pub(in crate::tui) fn new(tasks: impl IntoIterator<Item = LimitTask<'a>>) -> Self {
        Self {
            tasks: Cow::Owned(latest_tasks(tasks.into_iter())),
            ..Self::default()
        }
    }

    pub(in crate::tui) fn from_recent_tasks(
        recent_tasks: &'a [RecentTask],
        forecast_calls: impl Fn(Uuid) -> Option<&'a ForecastCalls>,
    ) -> Self {
        let tasks = latest_tasks(
            recent_tasks
                .iter()
                .map(|run| LimitTask::new(&run.metadata, forecast_calls(run.metadata.id))),
        );
        Self {
            tasks: Cow::Owned(tasks),
            ..Self::default()
        }
    }

    pub(in crate::tui) fn with_updates(
        mut self,
        updates: impl IntoIterator<Item = LimitTask<'a>>,
    ) -> Self {
        self.tasks = Cow::Owned(latest_tasks(self.tasks.iter().copied().chain(updates)));
        self
    }

    pub(in crate::tui) fn with_active_tasks(
        mut self,
        active_tasks: &'a [TaskCostForecastInput],
    ) -> Self {
        self.active_tasks = active_tasks;
        self
    }

    pub(in crate::tui) fn with_sessions(
        mut self,
        sessions: &'a [InteractiveSessionRecord],
    ) -> Self {
        self.sessions = sessions;
        self
    }

    pub(in crate::tui) fn with_limit_estimates(
        mut self,
        limit_estimates: &'a [LimitDollarEstimate],
    ) -> Self {
        self.limit_estimates = limit_estimates;
        self
    }

    pub(in crate::tui) fn limit_tasks(&self) -> &[LimitTask<'a>] {
        self.tasks.as_ref()
    }

    pub(in crate::tui) fn into_limit_tasks(self) -> Vec<LimitTask<'a>> {
        self.tasks.into_owned()
    }

    pub(in crate::tui) fn sessions(&self) -> &'a [InteractiveSessionRecord] {
        self.sessions
    }

    pub(in crate::tui) fn estimate_remaining_cost_bands(
        &self,
        candidate: &TaskCostForecastInput,
        now: OffsetDateTime,
    ) -> Vec<HarnessCostBand> {
        estimate_remaining_task_cost_bands(self.limit_tasks(), candidate, now)
    }

    pub(in crate::tui) fn active_reservations(
        &self,
        candidate_id: Uuid,
        now: OffsetDateTime,
    ) -> BTreeMap<HarnessKind, f64> {
        active_limit_reservations(self.limit_tasks(), self.active_tasks, candidate_id, now)
    }

    pub(in crate::tui) fn assess_limit_risk(
        &self,
        candidate: &TaskCostForecastInput,
        now: OffsetDateTime,
    ) -> Option<LimitRiskAssessment> {
        if self.limit_estimates.is_empty() {
            return None;
        }
        let active_reservations = self.active_reservations(candidate.metadata.id, now);
        let candidate_bands = self.estimate_remaining_cost_bands(candidate, now);
        let mut warnings = Vec::new();
        for candidate in candidate_bands {
            let Some(limit) = self
                .limit_estimates
                .iter()
                .find(|limit| limit.harness == candidate.harness.real_kind())
            else {
                continue;
            };
            let active_reserved_upper_usd = active_reservations
                .get(&candidate.harness.real_kind())
                .copied()
                .unwrap_or(0.0);
            for estimate in &limit.windows {
                let projected_upper = active_reserved_upper_usd + candidate.band.upper_usd;
                if projected_upper >= estimate.remaining_usd {
                    warnings.push(LimitRiskAssessment {
                        harness: candidate.harness.real_kind(),
                        window: estimate.kind,
                        remaining_usd: estimate.remaining_usd,
                        active_reserved_upper_usd,
                        candidate_upper_usd: candidate.band.upper_usd,
                        full_limit_usd: estimate.full_limit_usd,
                        used_percent: estimate.used_percent,
                        cached_estimated_at: estimate.cached_estimated_at,
                    });
                }
            }
        }
        warnings.into_iter().min_by(|left, right| {
            risk_margin(left)
                .total_cmp(&risk_margin(right))
                .then_with(|| left.window.label().cmp(right.window.label()))
                .then_with(|| left.harness.cmp(&right.harness))
        })
    }

    #[allow(dead_code)] // Consumed by Wave 2 data producers and pure tests.
    pub(in crate::tui) fn window_spend(
        &self,
        observation: LimitWindowObservation,
        harness: HarnessKind,
        through: OffsetDateTime,
        period: PricingPeriod,
    ) -> f64 {
        observation.spend(self.limit_tasks(), self.sessions, harness, through, period)
    }
}

#[cfg(test)]
pub(in crate::tui) fn limit_task_metadata<'a>(
    recent: &'a [RecentTask],
    updates: impl IntoIterator<Item = &'a TaskMetadata>,
) -> Vec<LimitTask<'a>> {
    latest_tasks(
        recent
            .iter()
            .map(|run| &run.metadata)
            .chain(updates)
            .map(|task| LimitTask::new(task, None)),
    )
}

pub(in crate::tui) fn assess_limit_risk(
    tasks: &[LimitTask<'_>],
    limit_estimates: &[LimitDollarEstimate],
    active_tasks: &[TaskCostForecastInput],
    candidate: &TaskCostForecastInput,
    now: OffsetDateTime,
) -> Option<LimitRiskAssessment> {
    LimitForecastContext::from_slice(tasks)
        .with_limit_estimates(limit_estimates)
        .with_active_tasks(active_tasks)
        .assess_limit_risk(candidate, now)
}

#[cfg(test)]
pub(in crate::tui) fn estimate_candidate_task_cost_bands(
    tasks: &[RecentTask],
    metadata: &TaskMetadata,
    now: OffsetDateTime,
) -> Vec<HarnessCostBand> {
    let input = TaskCostForecastInput::with_defaults(metadata.clone());
    estimate_remaining_task_cost_bands(&limit_task_metadata(tasks, []), &input, now)
}

fn risk_margin(assessment: &LimitRiskAssessment) -> f64 {
    assessment.remaining_usd
        - (assessment.active_reserved_upper_usd + assessment.candidate_upper_usd)
}

fn cached_usage_snapshot_provenance(estimated_at: OffsetDateTime) -> String {
    format!(
        ", based on cached usage snapshot from {:02}:{:02} UTC",
        estimated_at.hour(),
        estimated_at.minute()
    )
}

impl LimitWindowObservation {
    pub(in crate::tui) fn reset_at(self) -> Option<OffsetDateTime> {
        self.resets_at_epoch_secs
            .and_then(|secs| OffsetDateTime::from_unix_timestamp(secs).ok())
    }

    pub(in crate::tui) fn expiry(self) -> OffsetDateTime {
        self.reset_at()
            .unwrap_or_else(|| self.observed_at.saturating_add(self.kind.duration()))
    }

    pub(in crate::tui) fn spend(
        self,
        tasks: &[LimitTask<'_>],
        sessions: &[InteractiveSessionRecord],
        harness: HarnessKind,
        through: OffsetDateTime,
        period: PricingPeriod,
    ) -> f64 {
        // Without a reset the start stays anchored to the observation, even
        // as the end advances to include subsequently recorded usage.
        let duration = self.kind.duration();
        let start = self
            .reset_at()
            .map(|reset| reset.saturating_sub(duration))
            .filter(|start| *start <= self.observed_at)
            .unwrap_or_else(|| self.observed_at.saturating_sub(duration));
        let workflow_cost = tasks
            .iter()
            .flat_map(|task| {
                task.metadata.steps.iter().filter_map(move |step| {
                    task.step_cost(step, harness, period, CostScope::Window(start, through))
                })
            })
            .sum::<f64>();
        workflow_cost
            + known_interactive_cost_in_limit_window(sessions, harness, start, through, period)
    }
}

fn known_interactive_cost_in_limit_window(
    sessions: &[InteractiveSessionRecord],
    harness: HarnessKind,
    window_start: OffsetDateTime,
    window_end: OffsetDateTime,
    period: PricingPeriod,
) -> f64 {
    sessions
        .iter()
        .flat_map(|session| {
            session.turns.iter().map(move |turn| {
                let window = window_start..=window_end;
                let mut cost = 0.0;
                if session.harness.harness_kind() == harness.real_kind()
                    && !turn.status.is_pending()
                    && window.contains(&interactive_turn_cost_timestamp(session, turn))
                {
                    cost = main_turn_cost(session, turn, period)
                        .and_then(|result| result.spend_amount())
                        .unwrap_or_default();
                }
                for record in &turn.explanation_usage {
                    if record.harness.real_kind() == harness.real_kind()
                        && window.contains(&record.updated_at)
                    {
                        cost += explanation_cost(record, period)
                            .and_then(|result| result.spend_amount())
                            .unwrap_or_default();
                    }
                }
                cost
            })
        })
        .sum()
}

fn interactive_turn_cost_timestamp(
    session: &InteractiveSessionRecord,
    turn: &InteractiveSessionTurnRecord,
) -> OffsetDateTime {
    turn.completed_at
        .or(turn.started_at)
        .unwrap_or(session.updated_at)
}

fn active_limit_reservations(
    tasks: &[LimitTask<'_>],
    active_tasks: &[TaskCostForecastInput],
    candidate_id: Uuid,
    now: OffsetDateTime,
) -> BTreeMap<HarnessKind, f64> {
    let mut reservations = BTreeMap::new();
    for active in active_tasks {
        if active.metadata.id == candidate_id {
            continue;
        }
        for reservation in estimate_remaining_task_cost_bands(tasks, active, now) {
            *reservations.entry(reservation.harness).or_insert(0.0) += reservation.band.upper_usd;
        }
    }
    reservations
}

fn estimate_remaining_task_cost_bands(
    tasks: &[LimitTask<'_>],
    input: &TaskCostForecastInput,
    now: OffsetDateTime,
) -> Vec<HarnessCostBand> {
    if !matches!(input.metadata.kind, TaskKind::Workflow) {
        return Vec::new();
    }
    let period = PricingPeriod::at(now);
    let mut unfinished = BTreeMap::<HarnessKind, Vec<(&str, f64)>>::new();
    for step in &input.metadata.steps {
        if matches!(step.status, StepStatus::Completed | StepStatus::Skipped)
            || builtin_review_step_disabled(
                &input.metadata.workflow_id,
                &step.id,
                input.run_options.review_minimum,
            )
            || disabled_builtin_review(&input.metadata, &step.id)
        {
            continue;
        }
        if step.id == "plan"
            && let Some(graph) = input.metadata.graph.as_ref()
        {
            let work = crate::task_runner::expected_plan_work(
                &input.metadata,
                graph,
                &input.run_options,
                input.label_definitions_configured,
            );
            if work.labeling {
                let profile = crate::harness_config::effective_profile_for_role(
                    &input.harness_config,
                    &input.model_catalog,
                    HarnessRole::Labeling,
                );
                unfinished
                    .entry(profile.harness.real_kind())
                    .or_default()
                    .push((LABELER, 0.0));
            }
            if work.classification {
                let profile = crate::harness_config::effective_profile_for_role(
                    &input.harness_config,
                    &input.model_catalog,
                    HarnessRole::Classification,
                );
                unfinished
                    .entry(profile.harness.real_kind())
                    .or_default()
                    .push((CLASSIFIER, 0.0));
            }
            if !work.planning {
                continue;
            }
        }
        for harness in input.step_harness_kinds(step) {
            let progress = if matches!(
                step.status,
                StepStatus::Running | StepStatus::WaitingForUser
            ) {
                input
                    .limit_task()
                    .request_cost(
                        step,
                        harness,
                        period,
                        CostScope::Continuing(step.attempts),
                        (step.id == "plan").then_some("plan"),
                    )
                    .unwrap_or_default()
            } else {
                0.0
            };
            unfinished
                .entry(harness)
                .or_default()
                .push((&step.id, progress));
        }
    }
    unfinished
        .into_iter()
        .filter_map(|(harness, steps)| {
            let band =
                remaining_harness_cost_band(tasks, input.limit_task(), harness, &steps, now)?;
            Some(HarnessCostBand { harness, band })
        })
        .collect()
}

fn remaining_harness_cost_band(
    tasks: &[LimitTask<'_>],
    candidate: LimitTask<'_>,
    harness: HarnessKind,
    unfinished: &[(&str, f64)],
    now: OffsetDateTime,
) -> Option<CostBand> {
    let period = PricingPeriod::at(now);
    let same_workflow =
        |run: LimitTask<'_>| run.metadata.workflow_id == candidate.metadata.workflow_id;

    // Keep correlated steps together. A comparable run must cover every requested
    // step, including those whose recorded progress leaves a zero residual.
    let comparable = history_band(tasks, now, |run| {
        if !same_workflow(run) {
            return None;
        }
        unfinished.iter().try_fold(0.0, |total, &(id, progress)| {
            let step = run.metadata.step(if id == CLASSIFIER || id == LABELER {
                "plan"
            } else {
                id
            })?;
            let cost = run.request_cost(
                step,
                harness,
                period,
                CostScope::All,
                (step.id == "plan").then_some(id),
            )?;
            (step.status == StepStatus::Completed && cost > 0.0)
                .then_some(total + (cost - progress).max(0.0))
        })
    });
    if let Some(band) = comparable {
        return Some(band);
    }

    // Whole-run samples must not substitute planning spend for missing classifier evidence.
    if unfinished
        .iter()
        .all(|(id, _)| *id == CLASSIFIER || *id == LABELER)
    {
        return None;
    }
    let completed = candidate
        .metadata
        .steps
        .iter()
        .filter(|step| step.status == StepStatus::Completed)
        .filter_map(|step| candidate.step_cost(step, harness, period, CostScope::All))
        .sum::<f64>();
    let spent = completed + unfinished.iter().map(|(_, progress)| progress).sum::<f64>();
    let planning = unfinished.iter().any(|(id, _)| *id == "plan");
    let classification = unfinished.iter().any(|(id, _)| *id == CLASSIFIER);
    let labeling = unfinished.iter().any(|(id, _)| *id == LABELER);
    let saved_plan = crate::task_runner::saved_plan(candidate.metadata).is_some();
    let whole_run = |run: LimitTask<'_>| {
        let total = run
            .metadata
            .steps
            .iter()
            .filter_map(|step| {
                if step.id == "plan" {
                    return match (planning, classification, labeling) {
                        // A saved Plan needs no planning reservation, even when
                        // its auxiliary requests belong to another provider.
                        (false, false, false) if saved_plan => None,
                        (false, false, false) | (true, true, true) => {
                            run.request_cost(step, harness, period, CostScope::All, None)
                        }
                        _ => {
                            let mut sum = None;
                            for (needed, part) in [
                                (planning, "plan"),
                                (classification, CLASSIFIER),
                                (labeling, LABELER),
                            ] {
                                if needed
                                    && let Some(cost) = run.request_cost(
                                        step,
                                        harness,
                                        period,
                                        CostScope::All,
                                        Some(part),
                                    )
                                {
                                    *sum.get_or_insert(0.0) += cost;
                                }
                            }
                            sum
                        }
                    };
                }
                run.request_cost(step, harness, period, CostScope::All, None)
            })
            .sum::<f64>();
        (total > 0.0).then_some((total - spent).max(0.0))
    };
    history_band(tasks, now, |run| {
        same_workflow(run).then(|| whole_run(run)).flatten()
    })
    .or_else(|| history_band(tasks, now, whole_run))
}

fn history_band(
    tasks: &[LimitTask<'_>],
    now: OffsetDateTime,
    sample: impl Fn(LimitTask<'_>) -> Option<f64>,
) -> Option<CostBand> {
    let cutoff = now - time::Duration::days(LIMIT_HISTORY_RECENT_DAYS);
    let mut samples = Vec::new();
    for recent in [true, false] {
        for &run in tasks {
            if (run.metadata.updated_at >= cutoff) == recent
                && matches!(run.metadata.kind, TaskKind::Workflow)
                && run.metadata.status == TaskStatus::Completed
                && let Some(cost) = sample(run)
            {
                samples.push(cost);
            }
        }
        if let Some(band) = CostBand::from_samples(&samples) {
            return Some(band);
        }
    }
    None
}

fn step_harness_kind(step: &StepTaskMetadata) -> Option<HarnessKind> {
    step.latest_harness_invocation
        .as_ref()
        .map(|invocation| invocation.harness)
        .or(step.harness)
        .map(HarnessKind::real_kind)
}

pub(in crate::tui) fn harness_limit_display_name(harness: HarnessKind) -> &'static str {
    harness.real_kind().display_name()
}

mod tui_adapter {
    use super::{LimitForecastContext, LimitTask};
    use crate::tui::app::TuiApp;

    impl TuiApp {
        pub(in crate::tui) fn limit_tasks<'a>(
            &'a self,
            updates: impl IntoIterator<Item = LimitTask<'a>>,
        ) -> Vec<LimitTask<'a>> {
            LimitForecastContext::from_recent_tasks(&self.recent_tasks, |task_id| {
                self.dashboard_task_projections
                    .get(&task_id)
                    .map(|projection| projection.forecast_calls.as_ref())
            })
            .with_updates(updates)
            .into_limit_tasks()
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use camino::Utf8PathBuf;

    use super::*;
    use crate::artifacts::{StepHarnessInvocationSummary, StepUsageMetrics};
    use crate::task_runner::StepHarnessOverride;
    use crate::tui::guarded_fs;
    use crate::tui::harness_limits::{HarnessLimitEntry, HarnessLimitStatus};
    use crate::tui::interactive::InteractiveHarness;
    use crate::tui::interactive_sessions::{
        InteractiveSessionStatus, InteractiveSessionTurnStatus,
    };
    use crate::tui::usage_limit_estimates::{UsageLimitEstimateSnapshot, measured_limits};
    use crate::workflows::types::{
        PermissionPosture, ReviewMinimum, Step, StepMode, WorkflowGraph,
    };

    fn metadata(
        workflow_id: &str,
        status: TaskStatus,
        updated_at: OffsetDateTime,
        steps: Vec<StepTaskMetadata>,
    ) -> TaskMetadata {
        let mut metadata = TaskMetadata::new(
            workflow_id,
            Utf8PathBuf::from("."),
            None,
            TaskKind::Workflow,
            1,
        );
        metadata.status = status;
        metadata.created_at = updated_at;
        metadata.updated_at = updated_at;
        metadata.steps = steps;
        metadata
    }

    fn recent(metadata: TaskMetadata) -> RecentTask {
        RecentTask {
            task_dir: Utf8PathBuf::from("."),
            metadata,
        }
    }

    fn forecast_input(metadata: TaskMetadata, run_options: TaskOptions) -> TaskCostForecastInput {
        TaskCostForecastInput::new(
            metadata,
            run_options,
            crate::harness_config::ForgraConfig::default(),
            HarnessCatalog::with_static_fallbacks(),
        )
    }

    fn priced_step(id: &str, cost_units: u64, status: StepStatus) -> StepTaskMetadata {
        let usage = StepUsageMetrics {
            tokens_read: cost_units * 1_000_000,
            ..StepUsageMetrics::default()
        };
        StepTaskMetadata {
            id: id.to_owned(),
            harness: Some(HarnessKind::Codex),
            mode: StepMode::ReadOnly,
            status,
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
                harness: HarnessKind::Codex,
                role: Some(HarnessRole::WorkflowPlan),
                mode: StepMode::ReadOnly,
                status: HarnessInvocationStatus::Completed,
                requested_model: Some("gpt-5.3-codex".to_owned()),
                requested_effort: None,
                requested_service_tier: None,
                actual_model: Some("gpt-5.3-codex".to_owned()),
                actual_effort: None,
                actual_service_tier: None,
                actual_provider: Some("openai".to_owned()),
                actual_thread_id: None,
                actual_turn_id: None,
                actual_codex_process_key: None,
                actual_codex_process_cwd: None,
                actual_codex_process_pid: None,
                actual_codex_pool_instance_id: None,
                started_at: OffsetDateTime::UNIX_EPOCH,
                completed_at: None,
                usage,
                request_usage: Vec::new(),
            }),
            usage,
            request_usage: Vec::new(),
            eta_threshold_reached: false,
            explanation_usage: Vec::new(),
            retry_state: Default::default(),
            error: None,
            accumulated_elapsed_ms: 0,
            started_at: None,
            completed_at: None,
        }
    }

    fn dollar_step(id: &str, dollars: u64, status: StepStatus) -> StepTaskMetadata {
        let mut step = priced_step(id, 0, status);
        // Standard Astra output costs $40 per million tokens.
        step.usage.tokens_written = dollars * 25_000;
        let latest = step.latest_harness_invocation.as_mut().unwrap();
        latest.actual_model = Some("gpt-6.3-astra".into());
        latest.usage = step.usage;
        latest.completed_at = None;
        latest.status = match status {
            StepStatus::Running => HarnessInvocationStatus::Running,
            StepStatus::WaitingForUser => HarnessInvocationStatus::WaitingForUser,
            StepStatus::Failed => HarnessInvocationStatus::Failed,
            _ => HarnessInvocationStatus::Completed,
        };
        step
    }

    fn history(now: OffsetDateTime, costs: [u64; 5]) -> Vec<RecentTask> {
        costs
            .into_iter()
            .map(|cost| {
                recent(metadata(
                    "wf",
                    TaskStatus::Completed,
                    now - time::Duration::days(1),
                    vec![dollar_step("plan", cost, StepStatus::Completed)],
                ))
            })
            .collect()
    }

    fn codex_limit(
        five_hour_used_percent: f64,
        weekly_used_percent: f64,
        five_hour_resets_at_epoch_secs: Option<i64>,
        weekly_resets_at_epoch_secs: Option<i64>,
    ) -> HarnessLimitEntry {
        HarnessLimitEntry {
            harness: HarnessKind::Codex,
            status: HarnessLimitStatus::CodexUsage(
                crate::rate_limits::ProviderRateLimitDetails {
                    provider: HarnessKind::Codex,
                    explicit_reached: false,
                    reset_credits: Default::default(),
                    windows: vec![
                        crate::rate_limits::ProviderRateLimitWindow {
                            duration_mins: crate::rate_limits::CODEX_FIVE_HOUR_WINDOW_MINS,
                            used_percent: five_hour_used_percent,
                            resets_at_epoch_secs: five_hour_resets_at_epoch_secs,
                        },
                        crate::rate_limits::ProviderRateLimitWindow {
                            duration_mins: crate::rate_limits::CODEX_WEEKLY_WINDOW_MINS,
                            used_percent: weekly_used_percent,
                            resets_at_epoch_secs: weekly_resets_at_epoch_secs,
                        },
                    ],
                    detail: None,
                },
                0,
            ),
        }
    }

    fn interactive_session(
        harness: InteractiveHarness,
        updated_at: OffsetDateTime,
        turns: Vec<InteractiveSessionTurnRecord>,
    ) -> InteractiveSessionRecord {
        InteractiveSessionRecord {
            agent_selection: None,
            ask: None,
            acp: None,
            claude_explanations: false,
            empty_review: false,
            suppress_reply: false,
            _legacy_opencode_approval: None,
            composer_settings: None,
            linked_session: None,
            pending_handoff: None,
            favorite: false,
            id: Uuid::new_v4(),
            harness,
            title: "interactive".to_owned(),
            cwd: Utf8PathBuf::from("."),
            status: InteractiveSessionStatus::Completed,
            created_at: updated_at,
            updated_at,
            started_at: updated_at,
            completed_at: Some(updated_at),
            transcript_path: None,
            log_paths: Vec::new(),
            attachments: Vec::new(),
            live_tab_id: None,
            turns,
            background_usage: Vec::new(),
            prompt_snapshot: Box::new(
                crate::prompt_catalog::PromptCatalog::load_from_owner(camino::Utf8Path::new("."))
                    .unwrap()
                    .snapshot_for_interactive(),
            ),
        }
    }

    fn interactive_turn(
        index: u32,
        status: InteractiveSessionTurnStatus,
        requested_model: Option<&str>,
        cost_units: u64,
        timestamp: OffsetDateTime,
    ) -> InteractiveSessionTurnRecord {
        InteractiveSessionTurnRecord {
            reply: None,
            approval: None,
            explanation_usage: Vec::new(),
            requested_effort: None,
            effective_effort: None,
            steering: Vec::new(),
            acp_launch: None,
            implement_from_plan: false,
            index,
            status,
            turn_generation: None,
            requested_model: requested_model.map(str::to_owned),
            requested_service_tier: None,
            effective_service_tier: None,
            started_at: Some(timestamp),
            completed_at: matches!(
                status,
                InteractiveSessionTurnStatus::Completed
                    | InteractiveSessionTurnStatus::Failed
                    | InteractiveSessionTurnStatus::Killed
            )
            .then_some(timestamp),
            usage: StepUsageMetrics {
                tokens_read: cost_units * 1_000_000,
                ..StepUsageMetrics::default()
            },
            request_usage: Vec::new(),
        }
    }

    fn assert_close(actual: f64, expected: f64) {
        assert!(
            (actual - expected).abs() < 0.000_001,
            "expected {expected}, got {actual}"
        );
    }

    #[test]
    fn explain_forecast_counts_retries_once_in_their_window() {
        let at = time::macros::datetime!(2026-12-15 12:00 UTC);
        let mut step = dollar_step("plan", 3, StepStatus::Completed);
        let first = crate::tui::explain::sample_usage(1, at);
        first.publish(&mut step.explanation_usage);
        first.publish(&mut step.explanation_usage);
        crate::tui::explain::sample_usage(1, at).publish(&mut step.explanation_usage);
        let task = metadata("wf", TaskStatus::Completed, at, vec![step]);
        let cost = LimitTask::new(&task, None).step_cost(
            &task.steps[0],
            HarnessKind::Codex,
            PricingPeriod::Verified,
            CostScope::All,
        );
        assert_close(cost.unwrap(), 5.0);
        let mut turn = interactive_turn(
            0,
            InteractiveSessionTurnStatus::Completed,
            Some("different-model"),
            0,
            at - time::Duration::hours(2),
        );
        first.publish(&mut turn.explanation_usage);
        let session = interactive_session(InteractiveHarness::Antigravity, at, vec![turn]);
        assert_close(
            known_interactive_cost_in_limit_window(
                std::slice::from_ref(&session),
                HarnessKind::Antigravity,
                at,
                at,
                PricingPeriod::Verified,
            ),
            0.0,
        );
        assert_close(
            known_interactive_cost_in_limit_window(
                &[session],
                HarnessKind::Codex,
                at,
                at,
                PricingPeriod::Verified,
            ),
            1.0,
        );
    }

    #[test]
    fn restored_allowance_counts_fresh_task_and_interactive_spend_once() {
        let at = time::macros::datetime!(2026-12-15 12:00 UTC);
        let later = at + time::Duration::hours(1);
        let mut active = metadata(
            "wf",
            TaskStatus::Running,
            at,
            vec![
                dollar_step("plan", 78, StepStatus::Completed),
                dollar_step("implement", 2, StepStatus::Running),
            ],
        );
        active.steps[0].completed_at = Some(at - time::Duration::minutes(290));
        let recent = [recent(active.clone())];
        let (mut snapshot, estimates) = measured_limits(
            &limit_task_metadata(&recent, []),
            &[],
            &[codex_limit(80.0, 0.0, None, None)],
            at,
        );
        let mut restored: UsageLimitEstimateSnapshot =
            serde_json::from_slice(&serde_json::to_vec(&snapshot).unwrap()).unwrap();
        assert_close(estimates[0].windows[0].remaining_usd, 20.0);

        active.updated_at = later;
        active.steps[1] = dollar_step("implement", 4, StepStatus::Running);
        let mut turn = interactive_turn(
            0,
            InteractiveSessionTurnStatus::Completed,
            Some("gpt-6.3-astra"),
            0,
            later,
        );
        turn.usage.tokens_written = 50_000;
        let sessions = [interactive_session(
            InteractiveHarness::Codex,
            later,
            vec![turn],
        )];
        let tasks = limit_task_metadata(&recent, [&active, &recent[0].metadata]);
        for source in [&mut snapshot, &mut restored] {
            let window = &source.valid_estimates(&tasks, &sessions, later)[0].windows[0];
            assert_close(window.full_limit_usd, 100.0);
            assert_close(window.remaining_usd, 16.0);
            assert_close(window.used_percent, 80.0);
        }
        let missing = restored.valid_estimates(&[], &sessions, later);
        assert_close(missing[0].windows[0].remaining_usd, 16.0);
        let expiry = at + time::Duration::hours(5);
        assert!(
            restored
                .valid_estimates(&tasks, &sessions, expiry)
                .is_empty()
        );
    }

    #[test]
    fn only_unexpired_windows_compete_and_comparison_is_unrounded() {
        let at = time::macros::datetime!(2026-12-15 12:00 UTC);
        let reset = at + time::Duration::HOUR;
        let spend = metadata(
            "wf",
            TaskStatus::Failed,
            at,
            vec![dollar_step("plan", 90, StepStatus::Failed)],
        );
        let (mut snapshot, estimates) = measured_limits(
            &[LimitTask::new(&spend, None)],
            &[],
            &[codex_limit(95.0, 90.0, Some(reset.unix_timestamp()), None)],
            at,
        );
        let runs = history(at, [10; 5]);
        let candidate = TaskCostForecastInput::with_defaults(metadata(
            "wf",
            TaskStatus::Queued,
            at,
            vec![dollar_step("plan", 0, StepStatus::Pending)],
        ));
        let tasks = limit_task_metadata(&runs, []);
        let risk = |limits: &[LimitDollarEstimate], now| {
            assess_limit_risk(&tasks, limits, &[], &candidate, now)
        };
        assert_eq!(
            risk(&estimates, at).unwrap().window,
            LimitWindowKind::FiveHour
        );
        let mut limits = snapshot.valid_estimates(&[LimitTask::new(&spend, None)], &[], reset);
        let warning = risk(&limits, reset).unwrap();
        assert_eq!(warning.window, LimitWindowKind::Weekly);
        assert_close(warning.remaining_usd, 10.0);
        assert_close(warning.candidate_upper_usd, 10.0);
        limits[0].windows[0].remaining_usd += 0.001;
        assert!(risk(&limits, reset).is_none());
        let (_, already_reset) = measured_limits(
            &[LimitTask::new(&spend, None)],
            &[],
            &[codex_limit(95.0, 90.0, Some(reset.unix_timestamp()), None)],
            reset,
        );
        assert_eq!(already_reset[0].windows.len(), 1);
        assert_eq!(already_reset[0].windows[0].kind, LimitWindowKind::Weekly);
    }

    #[test]
    fn disabled_review_excludes_forecast_and_active_usage_reservations() {
        let now = OffsetDateTime::UNIX_EPOCH;
        let runs = [1, 3, 5, 7, 9]
            .into_iter()
            .map(|cost| {
                recent(metadata(
                    crate::workflows::PLAN_IMPLEMENT_REVIEW_WORKFLOW_ID,
                    TaskStatus::Completed,
                    now - time::Duration::days(1),
                    vec![dollar_step("review", cost, StepStatus::Completed)],
                ))
            })
            .collect::<Vec<_>>();
        let tasks = limit_task_metadata(&runs, []);
        let task = metadata(
            crate::workflows::PLAN_IMPLEMENT_REVIEW_WORKFLOW_ID,
            TaskStatus::Running,
            now,
            vec![
                dollar_step("implement", 4, StepStatus::Completed),
                dollar_step("review", 0, StepStatus::Running),
            ],
        );
        let mut options = TaskOptions::default();
        options.review_minimum = ReviewMinimum::Disabled;
        let candidate = forecast_input(task.clone(), options);
        assert!(
            estimate_remaining_task_cost_bands(&tasks, &candidate, now).is_empty(),
            "disabled Review must not reserve reviewer usage"
        );
        let reserved = active_limit_reservations(&tasks, &[candidate], Uuid::new_v4(), now);
        assert!(reserved.is_empty());

        let enabled = forecast_input(task, TaskOptions::default());
        assert!(
            !estimate_remaining_task_cost_bands(&tasks, &enabled, now).is_empty(),
            "enabled Review keeps its reviewer reservation"
        );
    }

    #[test]
    fn correlated_steps_reserve_the_same_total_on_activation() {
        let now = OffsetDateTime::UNIX_EPOCH;
        let mut runs = history(now, [1, 3, 5, 7, 9]);
        for (run, cost) in runs.iter_mut().zip([9, 7, 5, 3, 1]) {
            run.metadata
                .steps
                .push(dollar_step("implement", cost, StepStatus::Completed));
        }
        let mut task = metadata(
            "wf",
            TaskStatus::Queued,
            now,
            vec![
                dollar_step("plan", 0, StepStatus::Pending),
                dollar_step("implement", 0, StepStatus::Pending),
            ],
        );
        let before = estimate_candidate_task_cost_bands(&runs, &task, now)[0].band;
        assert_close(before.upper_usd, 10.0);
        task.status = TaskStatus::Running;
        task.steps[0].status = StepStatus::Running;
        let active = TaskCostForecastInput::with_defaults(task);
        let tasks = limit_task_metadata(&runs, []);
        let reserved = active_limit_reservations(&tasks, &[active], Uuid::new_v4(), now);
        assert_close(reserved[&HarnessKind::Codex], 10.0);
    }

    #[test]
    fn fast_usage_is_charged_once_to_its_own_provider_after_the_main_invocation() {
        let now = OffsetDateTime::UNIX_EPOCH;
        let mut step = dollar_step("implement", 2, StepStatus::Completed);
        let usage = StepUsageMetrics {
            tokens_read: 40_000,
            ..Default::default()
        };
        step.usage.saturating_add_assign(usage);
        let mut calls = ForecastCalls::default();
        calls.record(
            &step,
            vec![HarnessInvocationAudit {
                selection: None,
                step_id: "fast".into(),
                invocation_index: 2,
                attempt: 1,
                harness: HarnessKind::Antigravity,
                role: Some(HarnessRole::Fast),
                mode: StepMode::ReadOnly,
                cwd: ".".into(),
                requested_model: Some("Gemini 4 Neon".into()),
                requested_effort: None,
                requested_service_tier: None,
                requested_sandbox: None,
                requested_approval: None,
                image_attachments: vec![],
                started_at: now,
                completed_at: Some(now),
                status: HarnessInvocationStatus::Completed,
                error: None,
                actual: None,
                usage,
                request_usage: vec![],
                idle_recoveries: 0,
                idle_recovery_notes: vec![],
            }],
        );
        let task = metadata("wf", TaskStatus::Completed, now, vec![step]);
        let run = LimitTask::new(&task, Some(&calls));
        for (harness, expected) in [(HarnessKind::Codex, 2.0), (HarnessKind::Antigravity, 0.12)] {
            assert_close(
                run.step_cost(
                    &task.steps[0],
                    harness,
                    PricingPeriod::Verified,
                    CostScope::All,
                )
                .unwrap(),
                expected,
            );
        }
    }

    #[test]
    fn difficulty_forecast_counts_both_revisions_and_each_classifier_once() {
        let now = OffsetDateTime::UNIX_EPOCH;
        let mut step = dollar_step("plan", 2, StepStatus::Completed);
        step.latest_harness_invocation
            .as_mut()
            .unwrap()
            .invocation_index = 3;
        let mut calls = ForecastCalls::default();
        let audits = (1..=4)
            .map(|index| {
                let classifier = index % 2 == 0;
                HarnessInvocationAudit {
                    selection: None,
                    step_id: if classifier {
                        "plan_difficulty"
                    } else {
                        "plan"
                    }
                    .into(),
                    invocation_index: index,
                    attempt: index.div_ceil(2),
                    harness: HarnessKind::Codex,
                    role: None,
                    mode: StepMode::ReadOnly,
                    cwd: ".".into(),
                    requested_model: Some("gpt-6.3-astra".into()),
                    requested_effort: None,
                    requested_service_tier: None,
                    requested_sandbox: None,
                    requested_approval: None,
                    image_attachments: vec![],
                    started_at: now,
                    completed_at: Some(now),
                    status: HarnessInvocationStatus::Completed,
                    error: None,
                    actual: None,
                    usage: step.usage,
                    request_usage: vec![],
                    idle_recoveries: 0,
                    idle_recovery_notes: vec![],
                }
            })
            .collect();
        calls.record(&step, audits);
        let task = metadata("wf", TaskStatus::Completed, now, vec![step]);
        let run = LimitTask::new(&task, Some(&calls));
        assert_close(
            run.step_cost(
                &task.steps[0],
                HarnessKind::Codex,
                PricingPeriod::Verified,
                CostScope::All,
            )
            .unwrap(),
            8.0,
        );

        let history = vec![run; 5];
        for (work, expected) in [
            (vec![("plan", 0.0)], 4.0),
            (vec![(CLASSIFIER, 0.0)], 4.0),
            (vec![("plan", 1.0), (CLASSIFIER, 0.0)], 7.0),
        ] {
            let band =
                remaining_harness_cost_band(&history, run, HarnessKind::Codex, &work, now).unwrap();
            assert_close(band.mean_usd, expected);
        }
        let mut imported = task.steps[0].clone();
        imported.latest_harness_invocation = None;
        let mut only = ForecastCalls::default();
        only.record(&imported, calls.0["plan"].clone());
        let imported_task = metadata("wf", TaskStatus::Completed, now, vec![imported]);
        let run = LimitTask::new(&imported_task, Some(&only));
        assert_close(
            run.step_cost(
                &imported_task.steps[0],
                HarnessKind::Codex,
                PricingPeriod::Verified,
                CostScope::All,
            )
            .unwrap(),
            4.0,
        );
        assert_close(
            remaining_harness_cost_band(
                &[run; 5],
                run,
                HarnessKind::Codex,
                &[(CLASSIFIER, 0.0)],
                now,
            )
            .unwrap()
            .mean_usd,
            4.0,
        );
        assert!(
            remaining_harness_cost_band(
                &history[..4],
                run,
                HarnessKind::Codex,
                &[(CLASSIFIER, 0.0)],
                now
            )
            .is_none()
        );
    }

    #[test]
    fn sparse_forecast_excludes_imported_planning_cost() {
        let now = OffsetDateTime::UNIX_EPOCH;
        let past = metadata(
            "wf",
            TaskStatus::Completed,
            now,
            vec![
                dollar_step("plan", 10, StepStatus::Completed),
                dollar_step("implement", 3, StepStatus::Completed),
            ],
        );
        let mut pending = metadata(
            "wf",
            TaskStatus::Queued,
            now,
            vec![dollar_step("plan", 0, StepStatus::Pending)],
        );
        pending.record_step_execution_start("plan", pending.steps[0].attempts, now);
        pending.step_executions[0].interactive_import = true;
        let history = [LimitTask::new(&past, None); 5];
        let forecast = |work: &[(&str, f64)]| {
            remaining_harness_cost_band(
                &history,
                LimitTask::new(&pending, None),
                HarnessKind::Codex,
                work,
                now,
            )
        };
        assert_close(forecast(&[("review", 0.0)]).unwrap().mean_usd, 3.0);
        assert!(forecast(&[(CLASSIFIER, 0.0)]).is_none());
        assert!(forecast(&[(LABELER, 0.0)]).is_none());
        assert!(forecast(&[(CLASSIFIER, 0.0), (LABELER, 0.0)]).is_none());
    }

    #[test]
    fn whole_run_forecast_combines_plan_classification_and_labeling_without_dropping_auxiliary() {
        let now = OffsetDateTime::UNIX_EPOCH;
        let mut plan = dollar_step("plan", 10, StepStatus::Completed);
        plan.latest_harness_invocation
            .as_mut()
            .unwrap()
            .invocation_index = 1;
        let mut calls = ForecastCalls::default();
        let make_audit = |step_id: &str, index: u32, dollars: u64| HarnessInvocationAudit {
            selection: None,
            step_id: step_id.into(),
            invocation_index: index,
            attempt: 1,
            harness: HarnessKind::Codex,
            role: None,
            mode: StepMode::ReadOnly,
            cwd: ".".into(),
            requested_model: Some("gpt-6.3-astra".into()),
            requested_effort: None,
            requested_service_tier: None,
            requested_sandbox: None,
            requested_approval: None,
            image_attachments: vec![],
            started_at: now,
            completed_at: Some(now),
            status: HarnessInvocationStatus::Completed,
            error: None,
            actual: None,
            usage: dollar_step("plan", dollars, StepStatus::Completed).usage,
            request_usage: vec![],
            idle_recoveries: 0,
            idle_recovery_notes: vec![],
        };
        calls.record(
            &plan,
            vec![
                make_audit("plan", 1, 10),
                make_audit(CLASSIFIER, 2, 4),
                make_audit(LABELER, 3, 2),
            ],
        );
        let past = metadata(
            "wf",
            TaskStatus::Completed,
            now,
            vec![plan, dollar_step("implement", 5, StepStatus::Completed)],
        );
        let history = [LimitTask::new(&past, Some(&calls)); 5];
        // Candidate includes a step absent from history ("review") to exercise
        // the whole_run fallback branch with combined plan work items.
        let mut candidate = metadata(
            "wf",
            TaskStatus::Queued,
            now,
            vec![dollar_step("plan", 0, StepStatus::Pending)],
        );
        let band = remaining_harness_cost_band(
            &history,
            LimitTask::new(&candidate, None),
            HarnessKind::Codex,
            &[
                ("plan", 0.0),
                (CLASSIFIER, 0.0),
                (LABELER, 0.0),
                ("review", 0.0),
            ],
            now,
        )
        .unwrap();
        // 10 (plan) + 4 (classifier) + 2 (labeler) + 5 (implement) = 21
        assert_close(band.mean_usd, 21.0);
        // Saved plan with classifier + labeler + review excludes planning ($10).
        candidate.record_step_execution_start("plan", 1, now);
        candidate.step_executions[0].interactive_import = true;
        let band = remaining_harness_cost_band(
            &history,
            LimitTask::new(&candidate, None),
            HarnessKind::Codex,
            &[(CLASSIFIER, 0.0), (LABELER, 0.0), ("review", 0.0)],
            now,
        )
        .unwrap();
        // 4 (classifier) + 2 (labeler) + 5 (implement) = 11
        assert_close(band.mean_usd, 11.0);
    }

    #[test]
    fn progress_is_limited_to_the_continuing_attempt_and_matching_step() {
        let now = OffsetDateTime::UNIX_EPOCH;
        let runs = history(now, [10; 5]);
        let reserve = |step| {
            let task = metadata("wf", TaskStatus::Running, now, vec![step]);
            estimate_candidate_task_cost_bands(&runs, &task, now)[0]
                .band
                .upper_usd
        };
        for status in [StepStatus::Running, StepStatus::WaitingForUser] {
            assert_close(reserve(dollar_step("plan", 8, status)), 2.0);
        }
        let mut retry = dollar_step("plan", 8, StepStatus::Failed);
        assert_close(reserve(retry.clone()), 10.0);
        retry.reset_for_retry();
        assert_close(reserve(retry.clone()), 10.0);
        retry.status = StepStatus::Running;
        retry.attempts = 2;
        assert_close(reserve(retry.clone()), 10.0);
        let mut current = dollar_step("plan", 2, StepStatus::Running);
        let latest = current.latest_harness_invocation.as_mut().unwrap();
        latest.attempt = 2;
        latest.invocation_index = 2;
        retry.usage.saturating_add_assign(current.usage);
        retry.latest_harness_invocation = current.latest_harness_invocation;
        assert_close(reserve(retry), 8.0);
        let mut rework = dollar_step("plan", 8, StepStatus::Completed);
        rework.reset_for_retry();
        assert_close(reserve(rework), 10.0);
    }

    #[test]
    fn zero_residuals_stay_in_the_distribution_and_do_not_offset_other_steps() {
        let now = OffsetDateTime::UNIX_EPOCH;
        let mut runs = history(now, [4, 6, 8, 10, 12]);
        let mut task = metadata(
            "wf",
            TaskStatus::Running,
            now,
            vec![dollar_step("plan", 8, StepStatus::Running)],
        );
        let band = estimate_candidate_task_cost_bands(&runs, &task, now)[0].band;
        assert_eq!(
            band,
            CostBand::from_samples(&[0.0, 0.0, 0.0, 2.0, 4.0]).unwrap()
        );
        for run in &mut runs {
            run.metadata
                .steps
                .push(dollar_step("implement", 5, StepStatus::Completed));
        }
        task.steps
            .push(dollar_step("implement", 0, StepStatus::Pending));
        let band = estimate_candidate_task_cost_bands(&runs, &task, now)[0].band;
        assert_close(band.mean_usd, 6.2);
    }

    #[test]
    fn fully_covered_candidate_still_warns_when_active_work_exhausts_the_window() {
        let now = OffsetDateTime::UNIX_EPOCH;
        let history = history(now, [10; 5]);
        let runs = limit_task_metadata(&history, []);
        let active = TaskCostForecastInput::with_defaults(metadata(
            "wf",
            TaskStatus::Running,
            now,
            vec![dollar_step("plan", 0, StepStatus::Running)],
        ));
        let mut candidate = TaskCostForecastInput::with_defaults(metadata(
            "wf",
            TaskStatus::WaitingForUser,
            now,
            vec![dollar_step("plan", 10, StepStatus::WaitingForUser)],
        ));
        let (_, limits) = measured_limits(
            &[candidate.limit_task()],
            &[],
            &[codex_limit(50.0, 0.0, None, None)],
            now,
        );
        let active = [active];
        let warning = assess_limit_risk(&runs, &limits, &active, &candidate, now).unwrap();
        assert_close(warning.candidate_upper_usd, 0.0);
        assert_close(warning.active_reserved_upper_usd, warning.remaining_usd);
        candidate.metadata.steps[0].status = StepStatus::Completed;
        assert!(assess_limit_risk(&runs, &limits, &active, &candidate, now).is_none());
    }

    #[test]
    fn sparse_history_fallback_credits_completed_and_continuing_work_only_once() {
        let now = OffsetDateTime::UNIX_EPOCH;
        let runs = history(now, [10; 5]);
        for workflow in ["wf", "other"] {
            let task = metadata(
                workflow,
                TaskStatus::Running,
                now,
                vec![
                    dollar_step("plan", 2, StepStatus::Completed),
                    dollar_step("implement", 3, StepStatus::Running),
                    dollar_step("review", 8, StepStatus::Failed),
                    dollar_step("publish", 0, StepStatus::Skipped),
                ],
            );
            let band = estimate_candidate_task_cost_bands(&runs, &task, now)[0].band;
            assert_close(band.upper_usd, 5.0);
            assert!(estimate_candidate_task_cost_bands(&runs[..4], &task, now).is_empty());
        }
    }

    #[test]
    fn cost_band_uses_sample_standard_deviation_and_threshold() {
        assert_eq!(CostBand::from_samples(&[1.0, 2.0, 3.0, 4.0]), None);
        let band = CostBand::from_samples(&[1.0, 2.0, 3.0, 4.0, 5.0]).unwrap();

        assert_close(band.mean_usd, 3.0);
        assert_close(band.lower_usd, 1.418_861_169_915_810_2);
        assert_close(band.upper_usd, 4.581_138_830_084_19);
        assert_eq!(band.samples, 5);
    }

    #[test]
    fn cached_limit_reprices_the_original_usage_window_after_the_ultrafast_promotion() {
        let boundary = time::macros::datetime!(2027-03-01 08:00 UTC);
        let observed_at = boundary - time::Duration::SECOND;
        let mut turn = interactive_turn(
            0,
            InteractiveSessionTurnStatus::Completed,
            Some("gpt-6.2-sol"),
            1,
            observed_at,
        );
        turn.effective_service_tier = Some("ultrafast".into());
        let mut later_turn = turn.clone();
        later_turn.index = 1;
        later_turn.completed_at = Some(boundary);
        let sessions = [interactive_session(
            InteractiveHarness::Codex,
            boundary,
            vec![turn, later_turn],
        )];
        let (mut snapshot, fresh) = measured_limits(
            &[],
            &sessions,
            &[codex_limit(50.0, 0.0, None, None)],
            observed_at,
        );
        assert_close(fresh[0].windows[0].full_limit_usd, 12.0);

        let repriced = snapshot.valid_estimates(&[], &sessions, boundary);
        let window = &repriced[0].windows[0];
        assert_close(window.full_limit_usd, 24.0);
        assert_close(window.remaining_usd, 0.0);
        assert_eq!(window.cached_estimated_at, Some(observed_at));
    }

    #[test]
    fn repricing_freezes_in_flight_step_and_chat_usage_across_cache_restoration() {
        let boundary = time::macros::datetime!(2027-03-01 08:00 UTC);
        let at = boundary - time::Duration::SECOND;
        let mut step = priced_step("plan", 1, StepStatus::Running);
        let latest = step.latest_harness_invocation.as_mut().unwrap();
        latest.actual_model = Some("gpt-6.2-sol".into());
        latest.actual_service_tier = Some("ultrafast".into());
        latest.status = HarnessInvocationStatus::Running;
        let mut task = metadata("wf", TaskStatus::Running, at, vec![step]);
        let mut turn = interactive_turn(
            0,
            InteractiveSessionTurnStatus::Running,
            Some("gpt-6.2-sol"),
            1,
            at,
        );
        turn.effective_service_tier = Some("ultrafast".into());
        let mut sessions = [interactive_session(
            InteractiveHarness::Codex,
            at,
            vec![turn],
        )];
        let (mut snapshot, fresh) = measured_limits(
            &[LimitTask::new(&task, None)],
            &sessions,
            &[codex_limit(25.0, 0.0, None, None)],
            at,
        );
        assert_close(fresh[0].windows[0].full_limit_usd, 48.0);
        let mut restored: UsageLimitEstimateSnapshot =
            serde_json::from_slice(&serde_json::to_vec(&snapshot).unwrap()).unwrap();
        task.updated_at = boundary;
        task.steps[0].usage.tokens_read = 2_000_000;
        sessions[0].turns[0].usage.tokens_read = 3_000_000;
        for source in [&mut snapshot, &mut restored] {
            let estimates =
                source.valid_estimates(&[LimitTask::new(&task, None)], &sessions, boundary);
            let window = &estimates[0].windows[0];
            assert_close(window.full_limit_usd, 96.0);
            assert_close(window.remaining_usd, 36.0);
        }
    }

    #[test]
    fn limit_dollar_estimate_uses_raw_percent_window_bounds_and_unfiltered_spend() {
        let now = OffsetDateTime::UNIX_EPOCH + time::Duration::hours(10);
        let reset = (now + time::Duration::hours(1)).unix_timestamp();
        let mut inside = priced_step("plan", 10, StepStatus::Completed);
        inside.completed_at = Some(now - time::Duration::hours(1));
        let mut failed_inside = priced_step("implement", 2, StepStatus::Failed);
        failed_inside.completed_at = Some(now - time::Duration::hours(2));
        let mut outside = priced_step("plan", 30, StepStatus::Completed);
        outside.completed_at = Some(now - time::Duration::hours(8));
        let tasks = vec![recent(metadata(
            "wf",
            TaskStatus::Failed,
            now,
            vec![inside, failed_inside, outside],
        ))];

        let (_, estimates) = measured_limits(
            &limit_task_metadata(&tasks, []),
            &[],
            &[codex_limit(12.5, 25.0, Some(reset), None)],
            now,
        );

        assert_eq!(estimates.len(), 1);
        let windows = &estimates[0].windows;
        assert_eq!(windows.len(), 2);
        assert_eq!(windows[0].kind, LimitWindowKind::FiveHour);
        assert_eq!(windows[1].kind, LimitWindowKind::Weekly);
        let five_hour = &windows[0];
        assert_close(five_hour.full_limit_usd, 168.0);
        assert_close(five_hour.remaining_usd, 147.0);
        assert_close(five_hour.used_percent, 12.5);
        let weekly = &windows[1];
        assert_close(weekly.full_limit_usd, 294.0);
        assert_close(weekly.remaining_usd, 220.5);
        assert_close(weekly.used_percent, 25.0);
    }

    #[test]
    fn limit_dollar_estimate_adds_only_completed_codex_turns() {
        let now = OffsetDateTime::UNIX_EPOCH + time::Duration::hours(10);
        let reset = (now + time::Duration::hours(1)).unix_timestamp();
        let mut workflow_step = priced_step("plan", 10, StepStatus::Completed);
        workflow_step.completed_at = Some(now - time::Duration::hours(1));
        let tasks = vec![recent(metadata(
            "wf",
            TaskStatus::Completed,
            now,
            vec![workflow_step],
        ))];
        for (harness, status, expected) in [
            (
                InteractiveHarness::Codex,
                InteractiveSessionTurnStatus::Completed,
                42.0,
            ),
            (
                InteractiveHarness::Codex,
                InteractiveSessionTurnStatus::Pending,
                35.0,
            ),
            (
                InteractiveHarness::Antigravity,
                InteractiveSessionTurnStatus::Completed,
                35.0,
            ),
        ] {
            let sessions = vec![interactive_session(
                harness,
                now,
                vec![interactive_turn(
                    0,
                    status,
                    Some("gpt-5.3-codex"),
                    2,
                    now - time::Duration::minutes(30),
                )],
            )];

            let (_, estimates) = measured_limits(
                &limit_task_metadata(&tasks, []),
                &sessions,
                &[codex_limit(50.0, 0.0, Some(reset), None)],
                now,
            );

            assert_eq!(estimates.len(), 1, "{harness:?} {status:?}");
            assert_eq!(estimates[0].windows.len(), 1, "{harness:?} {status:?}");
            let five_hour = &estimates[0].windows[0];
            for (field, actual, amount) in [
                ("full", five_hour.full_limit_usd, expected),
                ("remaining", five_hour.remaining_usd, expected / 2.0),
            ] {
                assert!(
                    (actual - amount).abs() < 0.000_001,
                    "{harness:?} {status:?} {field}: expected {amount}, got {actual}"
                );
            }
        }
    }

    #[test]
    fn limit_dollar_estimate_filters_interactive_turns_by_window_timestamp() {
        let now = OffsetDateTime::UNIX_EPOCH + time::Duration::hours(10);
        let reset = (now + time::Duration::hours(1)).unix_timestamp();
        let sessions = vec![interactive_session(
            InteractiveHarness::Codex,
            now,
            vec![
                interactive_turn(
                    0,
                    InteractiveSessionTurnStatus::Completed,
                    Some("gpt-5.3-codex"),
                    2,
                    now - time::Duration::minutes(30),
                ),
                interactive_turn(
                    1,
                    InteractiveSessionTurnStatus::Completed,
                    Some("gpt-5.3-codex"),
                    20,
                    now - time::Duration::hours(6),
                ),
            ],
        )];

        let (_, estimates) = measured_limits(
            &[],
            &sessions,
            &[codex_limit(50.0, 0.0, Some(reset), None)],
            now,
        );

        assert_eq!(estimates.len(), 1);
        let five_hour = &estimates[0].windows[0];
        assert_close(five_hour.full_limit_usd, 7.0);
        assert_close(five_hour.remaining_usd, 3.5);
    }

    #[test]
    fn full_run_band_prefers_recent_same_workflow_then_harness_fallback() {
        let now = OffsetDateTime::UNIX_EPOCH + time::Duration::days(120);
        let mut tasks = Vec::new();
        for cost in [1, 2, 3, 4, 5] {
            tasks.push(recent(metadata(
                "target",
                TaskStatus::Completed,
                now - time::Duration::days(2),
                vec![priced_step("plan", cost, StepStatus::Completed)],
            )));
        }
        for cost in [20, 20, 20, 20, 20] {
            tasks.push(recent(metadata(
                "other",
                TaskStatus::Completed,
                now - time::Duration::days(2),
                vec![priced_step("plan", cost, StepStatus::Completed)],
            )));
        }
        let candidate = metadata(
            "target",
            TaskStatus::Queued,
            now,
            vec![priced_step("plan", 0, StepStatus::Pending)],
        );

        let bands = estimate_candidate_task_cost_bands(&tasks, &candidate, now);

        assert_eq!(bands.len(), 1);
        assert_close(bands[0].band.mean_usd, 5.25);

        let candidate = metadata(
            "new-workflow",
            TaskStatus::Queued,
            now,
            vec![priced_step("plan", 0, StepStatus::Pending)],
        );
        let bands = estimate_candidate_task_cost_bands(&tasks, &candidate, now);

        assert_eq!(bands.len(), 1);
        assert!(bands[0].band.mean_usd > 10.0);
    }

    #[test]
    fn full_run_band_falls_back_from_sparse_recent_to_all_time() {
        let now = OffsetDateTime::UNIX_EPOCH + time::Duration::days(120);
        let mut tasks = Vec::new();
        for cost in [2, 2, 2, 2] {
            tasks.push(recent(metadata(
                "target",
                TaskStatus::Completed,
                now - time::Duration::days(1),
                vec![priced_step("plan", cost, StepStatus::Completed)],
            )));
        }
        for cost in [8, 8, 8, 8, 8] {
            tasks.push(recent(metadata(
                "target",
                TaskStatus::Completed,
                now - time::Duration::days(100),
                vec![priced_step("plan", cost, StepStatus::Completed)],
            )));
        }
        let candidate = metadata(
            "target",
            TaskStatus::Queued,
            now,
            vec![priced_step("plan", 0, StepStatus::Pending)],
        );

        let bands = estimate_candidate_task_cost_bands(&tasks, &candidate, now);

        assert_eq!(bands.len(), 1);
        assert_close(bands[0].band.mean_usd, 9.333_333_333_333_334);
    }

    #[test]
    fn remaining_run_uses_comparable_steps_or_subtracts_progress_from_whole_runs() {
        let now = OffsetDateTime::UNIX_EPOCH + time::Duration::days(30);
        let mut tasks = Vec::new();
        for _ in 0..5 {
            tasks.push(recent(metadata(
                "target",
                TaskStatus::Completed,
                now - time::Duration::days(1),
                vec![
                    priced_step("plan", 1, StepStatus::Completed),
                    priced_step("implement", 3, StepStatus::Completed),
                ],
            )));
        }
        let candidate = metadata(
            "target",
            TaskStatus::Queued,
            now,
            vec![
                priced_step("plan", 1, StepStatus::Completed),
                priced_step("implement", 0, StepStatus::Pending),
            ],
        );

        let bands = estimate_candidate_task_cost_bands(&tasks, &candidate, now);

        assert_eq!(bands.len(), 1);
        assert_close(bands[0].band.mean_usd, 5.25);

        let sparse_candidate = metadata(
            "target",
            TaskStatus::Queued,
            now,
            vec![
                priced_step("plan", 1, StepStatus::Completed),
                priced_step("review", 0, StepStatus::Pending),
            ],
        );
        let bands = estimate_candidate_task_cost_bands(&tasks, &sparse_candidate, now);

        assert_eq!(bands.len(), 1);
        assert_close(bands[0].band.mean_usd, 5.25);
    }

    #[test]
    fn concurrent_reservations_are_provider_specific_and_exclude_the_candidate() {
        let now = OffsetDateTime::UNIX_EPOCH;
        let antigravity = |status| {
            let mut step = priced_step("review", 1, status);
            step.harness = Some(HarnessKind::Antigravity);
            let latest = step.latest_harness_invocation.as_mut().unwrap();
            latest.harness = HarnessKind::Antigravity;
            latest.actual_provider = None;
            latest.actual_model = Some("Gemini 4 Neon (High)".into());
            step
        };
        let mut runs = history(now, [10; 5]);
        for run in &mut runs {
            run.metadata.steps.push(antigravity(StepStatus::Completed));
        }
        let task = |progress, status| {
            TaskCostForecastInput::with_defaults(metadata(
                "wf",
                TaskStatus::Running,
                now,
                vec![
                    dollar_step("plan", progress, StepStatus::Running),
                    antigravity(status),
                ],
            ))
        };
        let candidate = task(0, StepStatus::Pending);
        let active = [
            task(8, StepStatus::Pending),
            task(4, StepStatus::Skipped),
            candidate.clone(),
        ];
        let tasks = limit_task_metadata(&runs, []);
        let reserved = active_limit_reservations(&tasks, &active, candidate.metadata.id, now);
        assert_close(reserved[&HarnessKind::Codex], 8.0);
        assert_close(reserved[&HarnessKind::Antigravity], 3.0);
    }

    #[test]
    fn active_reservations_contribute_to_limit_risk() {
        let now = OffsetDateTime::UNIX_EPOCH + time::Duration::days(10);
        let mut tasks = Vec::new();
        for _ in 0..5 {
            let mut step = priced_step("plan", 1, StepStatus::Completed);
            step.completed_at = Some(now - time::Duration::hours(1));
            tasks.push(recent(metadata(
                "target",
                TaskStatus::Completed,
                now - time::Duration::days(1),
                vec![step],
            )));
        }
        let active = metadata(
            "target",
            TaskStatus::Running,
            now,
            vec![priced_step("plan", 0, StepStatus::Pending)],
        );
        let active_input = forecast_input(active.clone(), TaskOptions::default());
        tasks.push(recent(active));
        let candidate = metadata(
            "target",
            TaskStatus::Queued,
            now,
            vec![priced_step("plan", 0, StepStatus::Pending)],
        );
        let candidate_input = forecast_input(candidate, TaskOptions::default());
        let limits = [codex_limit(
            90.0,
            0.0,
            Some((now + time::Duration::hours(1)).unix_timestamp()),
            None,
        )];
        let tasks = limit_task_metadata(&tasks, []);
        let (_, limit_estimates) = measured_limits(&tasks, &[], &limits, now);

        let risk = assess_limit_risk(
            &tasks,
            &limit_estimates,
            &[active_input],
            &candidate_input,
            now,
        )
        .expect("risk");

        assert_eq!(risk.window, LimitWindowKind::FiveHour);
        assert!(risk.active_reserved_upper_usd > 0.0);
        assert!(risk.candidate_upper_usd > 0.0);
    }

    #[test]
    fn candidate_harness_resolution_applies_step_overrides_before_warning() {
        let now = OffsetDateTime::UNIX_EPOCH + time::Duration::days(10);
        let mut tasks = Vec::new();
        for _ in 0..5 {
            let mut step = priced_step("plan", 1, StepStatus::Completed);
            step.completed_at = Some(now - time::Duration::hours(1));
            tasks.push(recent(metadata(
                "target",
                TaskStatus::Completed,
                now - time::Duration::days(1),
                vec![step],
            )));
        }
        let limits = [codex_limit(
            90.0,
            0.0,
            Some((now + time::Duration::hours(1)).unix_timestamp()),
            None,
        )];
        let tasks = limit_task_metadata(&tasks, []);
        let (_, limit_estimates) = measured_limits(&tasks, &[], &limits, now);

        let codex_graph_step = Step::harness::<crate::workflows::types::GateResult>(
            "plan",
            HarnessKind::Codex,
            "plan",
            Vec::new(),
            StepMode::ReadOnly,
            Duration::from_secs(1),
            PermissionPosture::ReadOnly,
        )
        .unwrap();
        let codex_graph = WorkflowGraph::new(vec![codex_graph_step]).unwrap();
        let mut overridden_away = metadata(
            "target",
            TaskStatus::Queued,
            now,
            codex_graph
                .steps()
                .iter()
                .map(StepTaskMetadata::pending)
                .collect(),
        );
        overridden_away.graph = Some(codex_graph);
        let away_options = TaskOptions::with_step_harness_overrides([(
            "plan".to_owned(),
            StepHarnessOverride {
                harness: Some(HarnessKind::Antigravity),
                ..StepHarnessOverride::default()
            },
        )]);
        let away_input = forecast_input(overridden_away, away_options);

        assert!(assess_limit_risk(&tasks, &limit_estimates, &[], &away_input, now).is_none());

        let antigravity_graph_step = Step::harness::<crate::workflows::types::GateResult>(
            "plan",
            HarnessKind::Antigravity,
            "plan",
            Vec::new(),
            StepMode::ReadOnly,
            Duration::from_secs(1),
            PermissionPosture::ReadOnly,
        )
        .unwrap();
        let antigravity_graph = WorkflowGraph::new(vec![antigravity_graph_step]).unwrap();
        let mut overridden_to_codex = metadata(
            "target",
            TaskStatus::Queued,
            now,
            antigravity_graph
                .steps()
                .iter()
                .map(StepTaskMetadata::pending)
                .collect(),
        );
        overridden_to_codex.graph = Some(antigravity_graph);
        let to_codex_options = TaskOptions::with_step_harness_overrides([(
            "plan".to_owned(),
            StepHarnessOverride {
                harness: Some(HarnessKind::Codex),
                ..StepHarnessOverride::default()
            },
        )]);
        let to_codex_input = forecast_input(overridden_to_codex, to_codex_options);

        let risk = assess_limit_risk(&tasks, &limit_estimates, &[], &to_codex_input, now)
            .expect("Codex override should warn");

        assert_eq!(risk.harness, HarnessKind::Codex);

        // Keep classification off Codex to isolate automatic Implement routing.
        let mut candidate = away_input;
        candidate.harness_config = crate::harness_config::parse_forgra_config(
            r#"{"roles":{"classification":"rating"},"harness_profiles":{"rating":{"harness":"agy"}}}"#,
        ).unwrap();
        candidate.metadata.workflow_id = crate::workflows::PLAN_IMPLEMENT_REVIEW_WORKFLOW_ID.into();
        let plan = candidate.metadata.graph.as_ref().unwrap().steps()[0]
            .clone()
            .with_harness_role(HarnessRole::WorkflowPlan);
        let mut implement = plan
            .clone()
            .with_harness_role(HarnessRole::WorkflowImplement);
        implement.id = "implement".into();
        candidate
            .metadata
            .steps
            .push(StepTaskMetadata::pending(&implement));
        candidate.metadata.graph = Some(WorkflowGraph::new(vec![plan, implement]).unwrap());
        let mut agy = crate::harness_config::default_profile_for_role(HarnessRole::ImplementHigh);
        agy.harness = HarnessKind::Antigravity;
        candidate.run_options = TaskOptions::with_role_overrides([
            (HarnessRole::WorkflowPlan, agy.clone()),
            (HarnessRole::ImplementHigh, agy.clone()),
            (HarnessRole::ImplementMedium, agy),
        ]);
        let risk = assess_limit_risk(&tasks, &limit_estimates, &[], &candidate, now)
            .expect("Low implementation may use Codex");
        assert_eq!(risk.harness, HarnessKind::Codex);
        // With only XHigh on Codex, a historical snapshot must never count it.
        let agy = candidate
            .run_options
            .role_override(HarnessRole::WorkflowPlan)
            .unwrap()
            .clone();
        candidate.run_options = TaskOptions::with_role_overrides([
            (HarnessRole::WorkflowPlan, agy.clone()),
            (HarnessRole::ImplementLow, agy.clone()),
            (HarnessRole::ImplementMedium, agy.clone()),
            (HarnessRole::ImplementHigh, agy),
        ]);
        assert!(assess_limit_risk(&tasks, &limit_estimates, &[], &candidate, now).is_none());
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        candidate.metadata.prompt_snapshot = Some(Box::new(
            crate::prompt_catalog::PromptCatalog::load_from_owner(&root)
                .unwrap()
                .snapshot_for_workflow(&candidate.metadata.workflow_id),
        ));
        assert!(assess_limit_risk(&tasks, &limit_estimates, &[], &candidate, now).is_some());
        candidate.metadata.prompt_snapshot = None;
        candidate.metadata.steps[0].status = StepStatus::Completed;
        assert!(assess_limit_risk(&tasks, &limit_estimates, &[], &candidate, now).is_none());

        let mut repair = candidate.metadata.steps[1].clone();
        repair.id = "rework-1".into();
        assert_eq!(repair.harness, Some(HarnessKind::Codex));
        for provider in [HarnessKind::Antigravity, HarnessKind::OpenCode] {
            candidate.run_options = TaskOptions::with_step_harness_overrides([(
                "implement".into(),
                StepHarnessOverride {
                    harness: Some(provider),
                    ..Default::default()
                },
            )]);
            assert_eq!(
                candidate.step_harness_kinds(&repair),
                BTreeSet::from([provider])
            );
        }
    }

    #[test]
    fn limit_forecast_context_from_recent_tasks_and_with_updates_overlay() {
        let now = time::macros::datetime!(2026-12-15 12:00 UTC);
        let mut plan_with_aux = dollar_step("plan", 4, StepStatus::Completed);
        plan_with_aux.completed_at = Some(now - time::Duration::minutes(30));
        let mut calls = ForecastCalls::default();
        calls.record(
            &plan_with_aux,
            vec![HarnessInvocationAudit {
                selection: None,
                step_id: CLASSIFIER.into(),
                invocation_index: 2,
                attempt: 1,
                harness: HarnessKind::Codex,
                role: None,
                mode: StepMode::ReadOnly,
                cwd: ".".into(),
                requested_model: Some("gpt-6.3-astra".into()),
                requested_effort: None,
                requested_service_tier: None,
                requested_sandbox: None,
                requested_approval: None,
                image_attachments: vec![],
                started_at: now - time::Duration::minutes(25),
                completed_at: Some(now - time::Duration::minutes(25)),
                status: HarnessInvocationStatus::Completed,
                error: None,
                actual: None,
                usage: dollar_step("plan", 2, StepStatus::Completed).usage,
                request_usage: vec![],
                idle_recoveries: 0,
                idle_recovery_notes: vec![],
            }],
        );
        let first = metadata("wf", TaskStatus::Completed, now, vec![plan_with_aux]);
        let first_id = first.id;

        let mut second_older = metadata(
            "wf",
            TaskStatus::Running,
            now - time::Duration::minutes(10),
            vec![dollar_step("plan", 1, StepStatus::Running)],
        );
        let second_id = second_older.id;
        let mut second_newer = second_older.clone();
        second_newer.updated_at = now;
        second_newer.steps[0] = dollar_step("plan", 5, StepStatus::Completed);

        let third = metadata(
            "wf",
            TaskStatus::Completed,
            now,
            vec![dollar_step("plan", 3, StepStatus::Completed)],
        );
        let third_id = third.id;

        let recent_tasks = vec![recent(first.clone()), recent(second_older.clone())];
        let calls_by_task = BTreeMap::from([(first_id, calls)]);

        // Older update for `first` must not overwrite newer recent task; newer
        // update for `second` must win; new `third` task is added.
        let mut stale_first = first.clone();
        stale_first.updated_at = now - time::Duration::minutes(5);
        stale_first.steps[0] = dollar_step("plan", 99, StepStatus::Completed);
        second_older.steps[0] = dollar_step("plan", 1, StepStatus::Running);

        let context = LimitForecastContext::from_recent_tasks(&recent_tasks, |task_id| {
            calls_by_task.get(&task_id)
        })
        .with_updates([
            LimitTask::new(&stale_first, None),
            LimitTask::new(&second_newer, None),
            LimitTask::new(&third, None),
        ]);

        let tasks = context.limit_tasks();
        assert_eq!(tasks.len(), 3);
        let first_task = tasks
            .iter()
            .copied()
            .find(|task| task.metadata.id == first_id)
            .expect("first task");
        // Retains the recent metadata ($4) plus attached ForecastCalls ($2 classifier).
        assert_close(
            first_task
                .step_cost(
                    &first_task.metadata.steps[0],
                    HarnessKind::Codex,
                    PricingPeriod::Verified,
                    CostScope::All,
                )
                .unwrap(),
            6.0,
        );
        let second_task = tasks
            .iter()
            .copied()
            .find(|task| task.metadata.id == second_id)
            .expect("second task");
        assert_close(
            second_task
                .step_cost(
                    &second_task.metadata.steps[0],
                    HarnessKind::Codex,
                    PricingPeriod::Verified,
                    CostScope::All,
                )
                .unwrap(),
            5.0,
        );
        assert!(tasks.iter().any(|task| task.metadata.id == third_id));

        // LimitForecastContext::new deduplicates the same way.
        let from_new = LimitForecastContext::new([
            LimitTask::new(&second_older, None),
            LimitTask::new(&second_newer, None),
        ]);
        assert_eq!(from_new.into_limit_tasks().len(), 1);
    }

    #[test]
    fn limit_forecast_context_assess_limit_risk_matches_free_function() {
        let now = OffsetDateTime::UNIX_EPOCH + time::Duration::days(10);
        let runs = history(now, [10; 5]);
        let active = TaskCostForecastInput::with_defaults(metadata(
            "wf",
            TaskStatus::Running,
            now,
            vec![dollar_step("plan", 4, StepStatus::Running)],
        ));
        let candidate = TaskCostForecastInput::with_defaults(metadata(
            "wf",
            TaskStatus::Queued,
            now,
            vec![dollar_step("plan", 0, StepStatus::Pending)],
        ));
        let spend = metadata(
            "wf",
            TaskStatus::Completed,
            now,
            vec![dollar_step("plan", 85, StepStatus::Completed)],
        );
        let (_, limits) = measured_limits(
            &[LimitTask::new(&spend, None)],
            &[],
            &[codex_limit(
                85.0,
                0.0,
                Some((now + time::Duration::hours(1)).unix_timestamp()),
                None,
            )],
            now,
        );
        let tasks = limit_task_metadata(&runs, []);
        let active_slice = [active];

        let context = LimitForecastContext::from_slice(&tasks)
            .with_active_tasks(&active_slice)
            .with_limit_estimates(&limits);
        assert_close(
            context.active_reservations(candidate.metadata.id, now)[&HarnessKind::Codex],
            6.0,
        );
        assert_close(
            context.estimate_remaining_cost_bands(&candidate, now)[0]
                .band
                .upper_usd,
            10.0,
        );
        let expected = assess_limit_risk(&tasks, &limits, &active_slice, &candidate, now);
        let actual = context.assess_limit_risk(&candidate, now);
        assert_eq!(actual, expected);
        assert!(actual.is_some());

        // Without active reservations, $10 candidate fits inside $15 remaining.
        let without_active = LimitForecastContext::from_slice(&tasks).with_limit_estimates(&limits);
        assert_eq!(
            without_active.assess_limit_risk(&candidate, now),
            assess_limit_risk(&tasks, &limits, &[], &candidate, now)
        );
        assert!(without_active.assess_limit_risk(&candidate, now).is_none());
    }

    #[test]
    fn limit_forecast_context_window_spend_matches_observation_spend() {
        let now = time::macros::datetime!(2026-12-15 12:00 UTC);
        let reset = (now + time::Duration::hours(1)).unix_timestamp();
        let mut step = dollar_step("plan", 12, StepStatus::Completed);
        step.completed_at = Some(now - time::Duration::minutes(30));
        let task = metadata("wf", TaskStatus::Completed, now, vec![step]);
        let tasks = [LimitTask::new(&task, None)];

        let mut turn = interactive_turn(
            0,
            InteractiveSessionTurnStatus::Completed,
            Some("gpt-6.3-astra"),
            0,
            now - time::Duration::minutes(15),
        );
        turn.usage.tokens_written = 75_000; // $3
        let sessions = [interactive_session(
            InteractiveHarness::Codex,
            now,
            vec![turn],
        )];
        let observation = LimitWindowObservation {
            kind: LimitWindowKind::FiveHour,
            used_percent: 50.0,
            resets_at_epoch_secs: Some(reset),
            observed_at: now,
        };
        let context = LimitForecastContext::from_slice(&tasks).with_sessions(&sessions);
        let actual = context.window_spend(
            observation,
            HarnessKind::Codex,
            now,
            PricingPeriod::Verified,
        );
        let expected = observation.spend(
            &tasks,
            &sessions,
            HarnessKind::Codex,
            now,
            PricingPeriod::Verified,
        );
        assert_close(actual, 15.0);
        assert_close(actual, expected);
    }

    #[test]
    fn limit_forecast_context_performs_zero_synchronous_io() {
        let now = time::macros::datetime!(2026-12-15 12:00 UTC);
        let runs = history(now, [10; 5]);
        let active = TaskCostForecastInput::with_defaults(metadata(
            "wf",
            TaskStatus::Running,
            now,
            vec![dollar_step("plan", 2, StepStatus::Running)],
        ));
        let candidate = TaskCostForecastInput::with_defaults(metadata(
            "wf",
            TaskStatus::Queued,
            now,
            vec![dollar_step("plan", 0, StepStatus::Pending)],
        ));
        let spend = metadata(
            "wf",
            TaskStatus::Completed,
            now,
            vec![dollar_step("plan", 90, StepStatus::Completed)],
        );
        let (_, limits) = measured_limits(
            &[LimitTask::new(&spend, None)],
            &[],
            &[codex_limit(90.0, 0.0, None, None)],
            now,
        );
        let sessions = [interactive_session(InteractiveHarness::Codex, now, vec![])];
        let observation = LimitWindowObservation {
            kind: LimitWindowKind::FiveHour,
            used_percent: 90.0,
            resets_at_epoch_secs: None,
            observed_at: now,
        };

        let _guard = guarded_fs::forbid_io();
        let active_slice = [active];
        let context = LimitForecastContext::from_recent_tasks(&runs, |_| None)
            .with_updates([candidate.limit_task()])
            .with_active_tasks(&active_slice)
            .with_sessions(&sessions)
            .with_limit_estimates(&limits);
        assert_eq!(context.sessions().len(), 1);
        assert!(
            !context
                .estimate_remaining_cost_bands(&candidate, now)
                .is_empty()
        );
        assert!(
            context
                .active_reservations(candidate.metadata.id, now)
                .contains_key(&HarnessKind::Codex)
        );
        assert!(context.assess_limit_risk(&candidate, now).is_some());
        assert!(
            context.window_spend(
                observation,
                HarnessKind::Codex,
                now,
                PricingPeriod::Verified
            ) >= 0.0
        );
    }
}
