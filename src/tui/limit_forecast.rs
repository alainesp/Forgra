use super::*;

const LIMIT_HISTORY_SAMPLE_THRESHOLD: usize = 5;
const LIMIT_HISTORY_RECENT_DAYS: i64 = 90;

#[derive(Debug, Clone)]
pub(super) struct TaskCostForecastInput {
    pub(super) metadata: TaskMetadata,
    pub(super) run_options: TaskOptions,
    pub(super) harness_config: crate::harness_config::ForgraConfig,
    pub(super) model_catalog: HarnessCatalog,
}

impl TaskCostForecastInput {
    pub(super) fn new(
        metadata: TaskMetadata,
        run_options: TaskOptions,
        harness_config: crate::harness_config::ForgraConfig,
        model_catalog: HarnessCatalog,
    ) -> Self {
        Self {
            metadata,
            run_options,
            harness_config,
            model_catalog,
        }
    }

    #[cfg(test)]
    fn legacy(metadata: TaskMetadata) -> Self {
        Self::new(
            metadata,
            TaskOptions::default(),
            crate::harness_config::ForgraConfig::default(),
            HarnessCatalog::with_static_fallbacks(),
        )
    }

    fn step_harness_kind(&self, step: &crate::artifacts::StepTaskMetadata) -> Option<HarnessKind> {
        self.metadata
            .graph
            .as_ref()
            .and_then(|graph| graph.step(&step.id))
            .and_then(|graph_step| {
                resolved_graph_step_harness_kind(
                    graph_step,
                    &self.run_options,
                    &self.harness_config,
                    &self.model_catalog,
                )
            })
            .or_else(|| step_harness_kind(step))
            .map(HarnessKind::real_kind)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct CostBand {
    pub(super) lower_usd: f64,
    pub(super) mean_usd: f64,
    pub(super) upper_usd: f64,
    pub(super) samples: usize,
}

impl CostBand {
    fn zero() -> Self {
        Self {
            lower_usd: 0.0,
            mean_usd: 0.0,
            upper_usd: 0.0,
            samples: 0,
        }
    }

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

    fn add_assign(&mut self, other: Self) {
        self.lower_usd += other.lower_usd;
        self.mean_usd += other.mean_usd;
        self.upper_usd += other.upper_usd;
        self.samples = if self.samples == 0 {
            other.samples
        } else {
            self.samples.min(other.samples)
        };
    }

    fn minus_known_spend(self, known_spend_usd: f64) -> Self {
        Self {
            lower_usd: (self.lower_usd - known_spend_usd).max(0.0),
            mean_usd: (self.mean_usd - known_spend_usd).max(0.0),
            upper_usd: (self.upper_usd - known_spend_usd).max(0.0),
            samples: self.samples,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct HarnessCostBand {
    pub(super) harness: HarnessKind,
    pub(super) band: CostBand,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CandidateRunCostMode {
    FullRun,
    Remaining,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum LimitWindowKind {
    FiveHour,
    Weekly,
}

impl LimitWindowKind {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::FiveHour => "5h",
            Self::Weekly => "weekly",
        }
    }

    pub(super) fn duration(self) -> time::Duration {
        match self {
            Self::FiveHour => {
                time::Duration::minutes(crate::rate_limits::CODEX_FIVE_HOUR_WINDOW_MINS as i64)
            }
            Self::Weekly => {
                time::Duration::minutes(crate::rate_limits::CODEX_WEEKLY_WINDOW_MINS as i64)
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct LimitWindowObservation {
    pub(super) kind: LimitWindowKind,
    pub(super) used_percent: f64,
    pub(super) resets_at_epoch_secs: Option<i64>,
    pub(super) observed_at: OffsetDateTime,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct LimitWindowDollarEstimate {
    pub(super) kind: LimitWindowKind,
    pub(super) full_limit_usd: f64,
    pub(super) remaining_usd: f64,
    pub(super) used_percent: f64,
    pub(super) resets_at_epoch_secs: Option<i64>,
    pub(super) estimated_at: OffsetDateTime,
    pub(super) cached_estimated_at: Option<OffsetDateTime>,
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct LimitDollarEstimate {
    pub(super) harness: HarnessKind,
    pub(super) windows: Vec<LimitWindowDollarEstimate>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct LimitRiskAssessment {
    pub(super) harness: HarnessKind,
    pub(super) window: LimitWindowKind,
    pub(super) remaining_usd: f64,
    pub(super) active_reserved_upper_usd: f64,
    pub(super) candidate_upper_usd: f64,
    pub(super) full_limit_usd: f64,
    pub(super) used_percent: f64,
    pub(super) cached_estimated_at: Option<OffsetDateTime>,
}

impl LimitRiskAssessment {
    pub(super) fn confirmation_message(self, task_id: Uuid, workflow_id: &str) -> String {
        format!(
            "Task {} ({}) may exhaust the {} {} limit: remaining {}, active reserved {}, this task up to {} (inferred full {}, used {:.1}%{}). Continue?",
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

pub(super) fn estimate_limit_dollars(
    tasks: &[RecentTask],
    interactive_sessions: &[InteractiveSessionRecord],
    limits: &[HarnessLimitEntry],
    now: OffsetDateTime,
) -> Vec<LimitDollarEstimate> {
    limits
        .iter()
        .filter_map(|entry| {
            let HarnessLimitStatus::CodexUsage(limits) = &entry.status else {
                return None;
            };
            let harness = entry.harness.real_kind();
            let windows = [LimitWindowKind::FiveHour, LimitWindowKind::Weekly]
                .into_iter()
                .filter_map(|kind| {
                    let window = match kind {
                        LimitWindowKind::FiveHour => limits.codex_five_hour_window(),
                        LimitWindowKind::Weekly => limits.codex_weekly_window(),
                    }?;
                    limit_window_dollar_estimate(
                        tasks,
                        interactive_sessions,
                        harness,
                        LimitWindowObservation {
                            kind,
                            used_percent: window.used_percent,
                            resets_at_epoch_secs: window.resets_at_epoch_secs,
                            observed_at: now,
                        },
                        PricingPeriod::at(now),
                    )
                })
                .collect::<Vec<_>>();
            (!windows.is_empty()).then_some(LimitDollarEstimate { harness, windows })
        })
        .collect()
}

pub(super) fn merged_limit_dollar_estimates(
    tasks: &[RecentTask],
    interactive_sessions: &[InteractiveSessionRecord],
    limits: &[HarnessLimitEntry],
    cached_estimates: &[LimitDollarEstimate],
    now: OffsetDateTime,
) -> Vec<LimitDollarEstimate> {
    let live_estimates = estimate_limit_dollars(tasks, interactive_sessions, limits, now);
    merge_limit_dollar_estimates(live_estimates, cached_estimates)
}

pub(super) fn assess_limit_risk(
    tasks: &[RecentTask],
    limit_estimates: &[LimitDollarEstimate],
    active_tasks: &[TaskCostForecastInput],
    candidate: &TaskCostForecastInput,
    candidate_mode: CandidateRunCostMode,
    now: OffsetDateTime,
) -> Option<LimitRiskAssessment> {
    if limit_estimates.is_empty() {
        return None;
    }
    let active_reservations = active_limit_reservations(tasks, active_tasks, now);
    let candidate_bands =
        estimate_candidate_task_cost_bands_for_input(tasks, candidate, candidate_mode, now);
    let mut warnings = Vec::new();
    for candidate in candidate_bands {
        if candidate.band.upper_usd <= 0.0 {
            continue;
        }
        let Some(limit) = limit_estimates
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

#[cfg(test)]
pub(super) fn estimate_candidate_task_cost_bands(
    tasks: &[RecentTask],
    metadata: &TaskMetadata,
    mode: CandidateRunCostMode,
    now: OffsetDateTime,
) -> Vec<HarnessCostBand> {
    estimate_candidate_task_cost_bands_for_input(
        tasks,
        &TaskCostForecastInput::legacy(metadata.clone()),
        mode,
        now,
    )
}

pub(super) fn estimate_candidate_task_cost_bands_for_input(
    tasks: &[RecentTask],
    input: &TaskCostForecastInput,
    mode: CandidateRunCostMode,
    now: OffsetDateTime,
) -> Vec<HarnessCostBand> {
    match mode {
        CandidateRunCostMode::FullRun => estimate_full_task_cost_bands(tasks, input, now),
        CandidateRunCostMode::Remaining => estimate_remaining_task_cost_bands(tasks, input, now),
    }
}

fn risk_margin(assessment: &LimitRiskAssessment) -> f64 {
    assessment.remaining_usd - assessment.active_reserved_upper_usd - assessment.candidate_upper_usd
}

fn merge_limit_dollar_estimates(
    live_estimates: Vec<LimitDollarEstimate>,
    cached_estimates: &[LimitDollarEstimate],
) -> Vec<LimitDollarEstimate> {
    let mut merged = live_estimates;
    let mut live_windows = BTreeSet::new();
    for estimate in &merged {
        for window in &estimate.windows {
            live_windows.insert((estimate.harness.real_kind(), window.kind));
        }
    }
    for cached in cached_estimates {
        let missing_windows = cached
            .windows
            .iter()
            .copied()
            .filter(|window| !live_windows.contains(&(cached.harness.real_kind(), window.kind)))
            .collect::<Vec<_>>();
        if missing_windows.is_empty() {
            continue;
        }
        if let Some(existing) = merged
            .iter_mut()
            .find(|estimate| estimate.harness == cached.harness.real_kind())
        {
            existing.windows.extend(missing_windows);
        } else {
            merged.push(LimitDollarEstimate {
                harness: cached.harness.real_kind(),
                windows: missing_windows,
            });
        }
    }
    merged
}

fn cached_usage_snapshot_provenance(estimated_at: OffsetDateTime) -> String {
    format!(
        ", based on cached usage snapshot from {:02}:{:02} UTC",
        estimated_at.hour(),
        estimated_at.minute()
    )
}

pub(super) fn limit_window_dollar_estimate(
    tasks: &[RecentTask],
    interactive_sessions: &[InteractiveSessionRecord],
    harness: HarnessKind,
    observation: LimitWindowObservation,
    period: PricingPeriod,
) -> Option<LimitWindowDollarEstimate> {
    let LimitWindowObservation {
        kind,
        used_percent,
        resets_at_epoch_secs,
        observed_at,
    } = observation;
    if !used_percent.is_finite() || used_percent <= 0.0 {
        return None;
    }
    let used_fraction = used_percent / 100.0;
    let (window_start, window_end) =
        limit_window_bounds(observed_at, resets_at_epoch_secs, kind.duration());
    let known_cost_usd = known_cost_in_limit_window(
        tasks,
        interactive_sessions,
        harness,
        window_start,
        window_end,
        period,
    );
    if !known_cost_usd.is_finite() || known_cost_usd <= 0.0 {
        return None;
    }
    let full_limit_usd = known_cost_usd / used_fraction;
    if !full_limit_usd.is_finite() || full_limit_usd <= 0.0 {
        return None;
    }
    let remaining_usd = (full_limit_usd * (1.0 - used_fraction)).max(0.0);
    Some(LimitWindowDollarEstimate {
        kind,
        full_limit_usd,
        remaining_usd,
        used_percent,
        resets_at_epoch_secs,
        estimated_at: observed_at,
        cached_estimated_at: None,
    })
}

fn limit_window_bounds(
    now: OffsetDateTime,
    resets_at_epoch_secs: Option<i64>,
    window_duration: time::Duration,
) -> (OffsetDateTime, OffsetDateTime) {
    let reset_at = resets_at_epoch_secs
        .and_then(|secs| OffsetDateTime::from_unix_timestamp(secs).ok())
        .unwrap_or(now);
    let mut window_start = reset_at - window_duration;
    if window_start > now {
        window_start = now - window_duration;
    }
    let window_end = reset_at.min(now);
    (window_start, window_end)
}

fn known_cost_in_limit_window(
    tasks: &[RecentTask],
    interactive_sessions: &[InteractiveSessionRecord],
    harness: HarnessKind,
    window_start: OffsetDateTime,
    window_end: OffsetDateTime,
    period: PricingPeriod,
) -> f64 {
    let workflow_cost = tasks
        .iter()
        .flat_map(|run| {
            run.metadata.steps.iter().filter_map(move |step| {
                let timestamp = step_cost_timestamp(&run.metadata, step);
                (timestamp >= window_start && timestamp <= window_end)
                    .then(|| estimate_step_cost_usd_for_harness(step, harness, period))
                    .flatten()
            })
        })
        .sum::<f64>();
    workflow_cost
        + known_interactive_cost_in_limit_window(
            interactive_sessions,
            harness,
            window_start,
            window_end,
            period,
        )
}

fn known_interactive_cost_in_limit_window(
    sessions: &[InteractiveSessionRecord],
    harness: HarnessKind,
    window_start: OffsetDateTime,
    window_end: OffsetDateTime,
    period: PricingPeriod,
) -> f64 {
    if harness.real_kind() != HarnessKind::Codex {
        return 0.0;
    }
    sessions
        .iter()
        .filter(|session| session.harness == InteractiveHarness::Codex)
        .flat_map(|session| {
            session.turns.iter().filter_map(move |turn| {
                if turn.status.is_pending() {
                    return None;
                }
                let timestamp = interactive_turn_cost_timestamp(session, turn);
                if timestamp < window_start || timestamp > window_end {
                    return None;
                }
                estimate_codex_interactive_cost_at(
                    turn.requested_model.as_deref(),
                    turn.requested_service_tier.as_deref(),
                    turn.effective_service_tier.as_deref(),
                    turn.usage,
                    &turn.request_usage,
                    period,
                )
                .and_then(|result| result.amount())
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
    tasks: &[RecentTask],
    active_tasks: &[TaskCostForecastInput],
    now: OffsetDateTime,
) -> BTreeMap<HarnessKind, f64> {
    let mut reservations = BTreeMap::new();
    for active in active_tasks {
        if !matches!(active.metadata.kind, TaskKind::Workflow) {
            continue;
        }
        for reservation in estimate_remaining_task_cost_bands(tasks, active, now) {
            *reservations.entry(reservation.harness).or_insert(0.0) += reservation.band.upper_usd;
        }
    }
    reservations
}

fn estimate_full_task_cost_bands(
    tasks: &[RecentTask],
    input: &TaskCostForecastInput,
    now: OffsetDateTime,
) -> Vec<HarnessCostBand> {
    let metadata = &input.metadata;
    if !matches!(metadata.kind, TaskKind::Workflow) {
        return Vec::new();
    }
    run_harnesses(input, RunHarnessScope::AllSteps)
        .into_iter()
        .filter_map(|harness| {
            full_run_history_band_for_candidate(tasks, &metadata.workflow_id, harness, now)
                .map(|band| HarnessCostBand { harness, band })
        })
        .collect()
}

fn estimate_remaining_task_cost_bands(
    tasks: &[RecentTask],
    input: &TaskCostForecastInput,
    now: OffsetDateTime,
) -> Vec<HarnessCostBand> {
    let metadata = &input.metadata;
    if !matches!(metadata.kind, TaskKind::Workflow) {
        return Vec::new();
    }
    let unfinished = metadata
        .steps
        .iter()
        .filter(|step| step_is_unfinished(step))
        .collect::<Vec<_>>();
    if unfinished.is_empty() {
        return Vec::new();
    }
    let current_spend = known_run_spend_by_harness(metadata, PricingPeriod::at(now));
    run_harnesses(input, RunHarnessScope::UnfinishedSteps)
        .into_iter()
        .filter_map(|harness| {
            let band = remaining_harness_cost_band(
                tasks,
                input,
                harness,
                &unfinished,
                &current_spend,
                now,
            )?;
            (band.upper_usd > 0.0).then_some(HarnessCostBand { harness, band })
        })
        .collect()
}

fn remaining_harness_cost_band(
    tasks: &[RecentTask],
    input: &TaskCostForecastInput,
    harness: HarnessKind,
    unfinished: &[&crate::artifacts::StepTaskMetadata],
    current_spend: &BTreeMap<HarnessKind, f64>,
    now: OffsetDateTime,
) -> Option<CostBand> {
    let metadata = &input.metadata;
    let mut sparse_step_data = false;
    let mut remaining = CostBand::zero();
    for step in unfinished
        .iter()
        .copied()
        .filter(|step| input.step_harness_kind(step) == Some(harness))
    {
        let Some(step_band) =
            step_history_band(tasks, &metadata.workflow_id, &step.id, harness, now)
        else {
            sparse_step_data = true;
            break;
        };
        remaining.add_assign(step_band);
    }
    if !sparse_step_data && remaining.samples > 0 {
        return Some(remaining);
    }
    let full_run = same_workflow_full_run_history_band(tasks, &metadata.workflow_id, harness, now)
        .or_else(|| harness_full_run_history_band(tasks, harness, now))?;
    let known_spend = current_spend.get(&harness).copied().unwrap_or(0.0);
    Some(full_run.minus_known_spend(known_spend))
}

fn full_run_history_band_for_candidate(
    tasks: &[RecentTask],
    workflow_id: &str,
    harness: HarnessKind,
    now: OffsetDateTime,
) -> Option<CostBand> {
    same_workflow_full_run_history_band(tasks, workflow_id, harness, now)
        .or_else(|| harness_full_run_history_band(tasks, harness, now))
}

fn same_workflow_full_run_history_band(
    tasks: &[RecentTask],
    workflow_id: &str,
    harness: HarnessKind,
    now: OffsetDateTime,
) -> Option<CostBand> {
    history_band(
        tasks,
        harness,
        now,
        CostSampleScope::FullRun {
            workflow_id: Some(workflow_id),
        },
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CostSampleScope<'a> {
    FullRun {
        workflow_id: Option<&'a str>,
    },
    Step {
        workflow_id: &'a str,
        step_id: &'a str,
    },
}

fn history_band(
    tasks: &[RecentTask],
    harness: HarnessKind,
    now: OffsetDateTime,
    scope: CostSampleScope<'_>,
) -> Option<CostBand> {
    CostBand::from_samples(&history_samples(
        tasks,
        harness,
        now,
        scope,
        HistoryWindow::Recent90Days,
    ))
    .or_else(|| {
        CostBand::from_samples(&history_samples(
            tasks,
            harness,
            now,
            scope,
            HistoryWindow::AllTime,
        ))
    })
}

fn harness_full_run_history_band(
    tasks: &[RecentTask],
    harness: HarnessKind,
    now: OffsetDateTime,
) -> Option<CostBand> {
    history_band(
        tasks,
        harness,
        now,
        CostSampleScope::FullRun { workflow_id: None },
    )
}

fn step_history_band(
    tasks: &[RecentTask],
    workflow_id: &str,
    step_id: &str,
    harness: HarnessKind,
    now: OffsetDateTime,
) -> Option<CostBand> {
    history_band(
        tasks,
        harness,
        now,
        CostSampleScope::Step {
            workflow_id,
            step_id,
        },
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HistoryWindow {
    Recent90Days,
    AllTime,
}

fn history_samples(
    tasks: &[RecentTask],
    harness: HarnessKind,
    now: OffsetDateTime,
    scope: CostSampleScope<'_>,
    history_window: HistoryWindow,
) -> Vec<f64> {
    tasks
        .iter()
        .filter(|run| run_is_successful_workflow_history(&run.metadata))
        .filter(|run| run_matches_history_window(&run.metadata, now, history_window))
        .filter_map(|run| history_sample_from_run(run, harness, scope, PricingPeriod::at(now)))
        .filter(|cost| *cost > 0.0)
        .collect()
}

fn history_sample_from_run(
    run: &RecentTask,
    harness: HarnessKind,
    scope: CostSampleScope<'_>,
    period: PricingPeriod,
) -> Option<f64> {
    match scope {
        CostSampleScope::FullRun { workflow_id } => workflow_id
            .is_none_or(|id| run.metadata.workflow_id == id)
            .then(|| {
                known_run_spend_by_harness(&run.metadata, period)
                    .get(&harness)
                    .copied()
            })
            .flatten(),
        CostSampleScope::Step {
            workflow_id,
            step_id,
        } => (run.metadata.workflow_id == workflow_id)
            .then(|| {
                run.metadata
                    .steps
                    .iter()
                    .find(|step| step.id == step_id)
                    .and_then(|step| estimate_step_cost_usd_for_harness(step, harness, period))
            })
            .flatten(),
    }
}

fn run_matches_history_window(
    metadata: &TaskMetadata,
    now: OffsetDateTime,
    history_window: HistoryWindow,
) -> bool {
    match history_window {
        HistoryWindow::AllTime => true,
        HistoryWindow::Recent90Days => {
            metadata.updated_at >= now - time::Duration::days(LIMIT_HISTORY_RECENT_DAYS)
        }
    }
}

fn known_run_spend_by_harness(
    metadata: &TaskMetadata,
    period: PricingPeriod,
) -> BTreeMap<HarnessKind, f64> {
    let mut spend = BTreeMap::new();
    for step in &metadata.steps {
        let Some(harness) = step_harness_kind(step) else {
            continue;
        };
        let Some(cost) = estimate_step_cost_usd_for_harness(step, harness, period) else {
            continue;
        };
        *spend.entry(harness).or_insert(0.0) += cost;
    }
    spend
}

fn estimate_step_cost_usd_for_harness(
    step: &crate::artifacts::StepTaskMetadata,
    harness: HarnessKind,
    period: PricingPeriod,
) -> Option<f64> {
    (step_harness_kind(step)? == harness.real_kind())
        .then(|| estimate_step_cost_result_at(step, period)?.amount())
        .flatten()
}

fn step_harness_kind(step: &crate::artifacts::StepTaskMetadata) -> Option<HarnessKind> {
    step.latest_harness_invocation
        .as_ref()
        .map(|invocation| invocation.harness)
        .or(step.harness)
        .map(HarnessKind::real_kind)
}

fn resolved_graph_step_harness_kind(
    step: &Step,
    run_options: &TaskOptions,
    harness_config: &crate::harness_config::ForgraConfig,
    model_catalog: &HarnessCatalog,
) -> Option<HarnessKind> {
    matches!(&step.kind, StepKind::Harness).then(|| {
        crate::task_runner::resolved_step_harness_options(
            step,
            run_options,
            harness_config,
            model_catalog,
        )
        .0
        .real_kind()
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RunHarnessScope {
    AllSteps,
    UnfinishedSteps,
}

fn run_harnesses(input: &TaskCostForecastInput, scope: RunHarnessScope) -> BTreeSet<HarnessKind> {
    input
        .metadata
        .steps
        .iter()
        .filter(|step| match scope {
            RunHarnessScope::AllSteps => true,
            RunHarnessScope::UnfinishedSteps => step_is_unfinished(step),
        })
        .filter_map(|step| input.step_harness_kind(step))
        .collect()
}

fn step_is_unfinished(step: &crate::artifacts::StepTaskMetadata) -> bool {
    !matches!(
        step.status,
        crate::artifacts::StepStatus::Completed | crate::artifacts::StepStatus::Skipped
    )
}

fn step_cost_timestamp(
    metadata: &TaskMetadata,
    step: &crate::artifacts::StepTaskMetadata,
) -> OffsetDateTime {
    step.completed_at
        .or_else(|| {
            step.latest_harness_invocation
                .as_ref()
                .and_then(|invocation| invocation.completed_at)
        })
        .unwrap_or(metadata.updated_at)
}

fn run_is_successful_workflow_history(metadata: &TaskMetadata) -> bool {
    matches!(metadata.kind, TaskKind::Workflow) && matches!(metadata.status, TaskStatus::Completed)
}

pub(super) fn harness_limit_display_name(harness: HarnessKind) -> &'static str {
    match harness.real_kind() {
        HarnessKind::OpenCode => "opencode",
        _ => harness.real_kind().display_name(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::artifacts::{
        HarnessInvocationStatus, StepHarnessInvocationSummary, StepStatus, StepTaskMetadata,
        StepUsageMetrics,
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
                completed_at: Some(OffsetDateTime::UNIX_EPOCH),
                usage,
                request_usage: Vec::new(),
            }),
            usage,
            request_usage: Vec::new(),
            retry_state: Default::default(),
            error: None,
            accumulated_elapsed_ms: 0,
            started_at: None,
            completed_at: None,
        }
    }

    fn codex_limit(
        five_hour_used_percent: f64,
        weekly_used_percent: f64,
        five_hour_resets_at_epoch_secs: Option<i64>,
        weekly_resets_at_epoch_secs: Option<i64>,
    ) -> HarnessLimitEntry {
        HarnessLimitEntry {
            harness: HarnessKind::Codex,
            status: HarnessLimitStatus::CodexUsage(crate::rate_limits::ProviderRateLimitDetails {
                provider: HarnessKind::Codex,
                explicit_reached: false,
                reset_credits_available: None,
                reset_credit_expiries_at_epoch_secs: Vec::new(),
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
            }),
        }
    }

    fn interactive_session(
        harness: InteractiveHarness,
        updated_at: OffsetDateTime,
        turns: Vec<InteractiveSessionTurnRecord>,
    ) -> InteractiveSessionRecord {
        InteractiveSessionRecord {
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
            prompt_snapshot: None,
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
        let fresh = estimate_limit_dollars(
            &[],
            &sessions,
            &[codex_limit(50.0, 0.0, None, None)],
            observed_at,
        );
        let snapshot = UsageLimitEstimateSnapshot::from_estimates(observed_at, &fresh);
        assert_close(fresh[0].windows[0].full_limit_usd, 12.0);

        let repriced = snapshot.valid_estimates(&[], &sessions, boundary);
        let window = repriced[0].windows[0];
        assert_close(window.full_limit_usd, 24.0);
        assert_close(window.remaining_usd, 12.0);
        assert_eq!(window.cached_estimated_at, Some(observed_at));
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

        let estimates = estimate_limit_dollars(
            &tasks,
            &[],
            &[codex_limit(12.5, 25.0, Some(reset), None)],
            now,
        );

        assert_eq!(estimates.len(), 1);
        let windows = &estimates[0].windows;
        assert_eq!(windows.len(), 2);
        assert_eq!(windows[0].kind, LimitWindowKind::FiveHour);
        assert_eq!(windows[1].kind, LimitWindowKind::Weekly);
        let five_hour = windows[0];
        assert_close(five_hour.full_limit_usd, 168.0);
        assert_close(five_hour.remaining_usd, 147.0);
        assert_close(five_hour.used_percent, 12.5);
        let weekly = windows[1];
        assert_close(weekly.full_limit_usd, 294.0);
        assert_close(weekly.remaining_usd, 220.5);
        assert_close(weekly.used_percent, 25.0);
    }

    #[test]
    fn limit_dollar_estimate_includes_workflow_and_interactive_codex_costs() {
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
        let sessions = vec![interactive_session(
            InteractiveHarness::Codex,
            now,
            vec![interactive_turn(
                0,
                InteractiveSessionTurnStatus::Completed,
                Some("gpt-5.3-codex"),
                2,
                now - time::Duration::minutes(30),
            )],
        )];

        let estimates = estimate_limit_dollars(
            &tasks,
            &sessions,
            &[codex_limit(50.0, 0.0, Some(reset), None)],
            now,
        );

        assert_eq!(estimates.len(), 1);
        assert_eq!(estimates[0].windows.len(), 1);
        let five_hour = estimates[0].windows[0];
        assert_close(five_hour.full_limit_usd, 42.0);
        assert_close(five_hour.remaining_usd, 21.0);
    }

    #[test]
    fn limit_dollar_estimate_excludes_pending_interactive_turns() {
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
        let sessions = vec![interactive_session(
            InteractiveHarness::Codex,
            now,
            vec![interactive_turn(
                0,
                InteractiveSessionTurnStatus::Pending,
                Some("gpt-5.3-codex"),
                10,
                now - time::Duration::minutes(30),
            )],
        )];

        let estimates = estimate_limit_dollars(
            &tasks,
            &sessions,
            &[codex_limit(50.0, 0.0, Some(reset), None)],
            now,
        );

        let five_hour = estimates[0].windows[0];
        assert_close(five_hour.full_limit_usd, 35.0);
        assert_close(five_hour.remaining_usd, 17.5);
    }

    #[test]
    fn limit_dollar_estimate_excludes_non_codex_interactive_turns() {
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
        let sessions = vec![interactive_session(
            InteractiveHarness::Claude,
            now,
            vec![interactive_turn(
                0,
                InteractiveSessionTurnStatus::Completed,
                Some("gpt-5.3-codex"),
                10,
                now - time::Duration::minutes(30),
            )],
        )];

        let estimates = estimate_limit_dollars(
            &tasks,
            &sessions,
            &[codex_limit(50.0, 0.0, Some(reset), None)],
            now,
        );

        let five_hour = estimates[0].windows[0];
        assert_close(five_hour.full_limit_usd, 35.0);
        assert_close(five_hour.remaining_usd, 17.5);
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

        let estimates = estimate_limit_dollars(
            &[],
            &sessions,
            &[codex_limit(50.0, 0.0, Some(reset), None)],
            now,
        );

        assert_eq!(estimates.len(), 1);
        let five_hour = estimates[0].windows[0];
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

        let bands = estimate_candidate_task_cost_bands(
            &tasks,
            &candidate,
            CandidateRunCostMode::FullRun,
            now,
        );

        assert_eq!(bands.len(), 1);
        assert_close(bands[0].band.mean_usd, 5.25);

        let candidate = metadata(
            "new-workflow",
            TaskStatus::Queued,
            now,
            vec![priced_step("plan", 0, StepStatus::Pending)],
        );
        let bands = estimate_candidate_task_cost_bands(
            &tasks,
            &candidate,
            CandidateRunCostMode::FullRun,
            now,
        );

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

        let bands = estimate_candidate_task_cost_bands(
            &tasks,
            &candidate,
            CandidateRunCostMode::FullRun,
            now,
        );

        assert_eq!(bands.len(), 1);
        assert_close(bands[0].band.mean_usd, 9.333_333_333_333_334);
    }

    #[test]
    fn remaining_run_sums_step_bands_or_subtracts_known_spend_from_full_run() {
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

        let bands = estimate_candidate_task_cost_bands(
            &tasks,
            &candidate,
            CandidateRunCostMode::Remaining,
            now,
        );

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
        let bands = estimate_candidate_task_cost_bands(
            &tasks,
            &sparse_candidate,
            CandidateRunCostMode::Remaining,
            now,
        );

        assert_eq!(bands.len(), 1);
        assert_close(bands[0].band.mean_usd, 5.25);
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
        let limit_estimates = merged_limit_dollar_estimates(&tasks, &[], &limits, &[], now);

        let risk = assess_limit_risk(
            &tasks,
            &limit_estimates,
            &[active_input],
            &candidate_input,
            CandidateRunCostMode::FullRun,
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
        let limit_estimates = merged_limit_dollar_estimates(&tasks, &[], &limits, &[], now);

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
                harness: Some(HarnessKind::Claude),
                ..StepHarnessOverride::default()
            },
        )]);
        let away_input = forecast_input(overridden_away, away_options);

        assert!(
            assess_limit_risk(
                &tasks,
                &limit_estimates,
                &[],
                &away_input,
                CandidateRunCostMode::FullRun,
                now,
            )
            .is_none()
        );

        let claude_graph_step = Step::harness::<crate::workflows::types::GateResult>(
            "plan",
            HarnessKind::Claude,
            "plan",
            Vec::new(),
            StepMode::ReadOnly,
            Duration::from_secs(1),
            PermissionPosture::ReadOnly,
        )
        .unwrap();
        let claude_graph = WorkflowGraph::new(vec![claude_graph_step]).unwrap();
        let mut overridden_to_codex = metadata(
            "target",
            TaskStatus::Queued,
            now,
            claude_graph
                .steps()
                .iter()
                .map(StepTaskMetadata::pending)
                .collect(),
        );
        overridden_to_codex.graph = Some(claude_graph);
        let to_codex_options = TaskOptions::with_step_harness_overrides([(
            "plan".to_owned(),
            StepHarnessOverride {
                harness: Some(HarnessKind::Codex),
                ..StepHarnessOverride::default()
            },
        )]);
        let to_codex_input = forecast_input(overridden_to_codex, to_codex_options);

        let risk = assess_limit_risk(
            &tasks,
            &limit_estimates,
            &[],
            &to_codex_input,
            CandidateRunCostMode::FullRun,
            now,
        )
        .expect("Codex override should warn");

        assert_eq!(risk.harness, HarnessKind::Codex);
    }
}
