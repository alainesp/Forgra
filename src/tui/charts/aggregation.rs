use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};

use time::{Duration, OffsetDateTime};
use uuid::Uuid;

use crate::artifacts::{StepTaskMetadata, StepUsageMetrics, TaskKind, TaskMetadata, TaskStatus};
use crate::tui::state::RecentTask;
use crate::tui::task_cost::{
    PricingPeriod, UsageCostResult, estimate_step_cost_result_at, step_token_usage,
};

use super::calendar::Calendar;
use super::model::{ChartsFilterState, ChartsTimeFilter};
use super::{
    AskContribution, ChartFilterOptions, ChartLocStats, ChartsAggregation, ChartsCostBucket,
    ChartsCostHistogram, ChartsStepCostTime, ChartsTaskRow, ChartsTotals,
    RUN_COST_HISTOGRAM_BUCKETS, StepContribution, UNKNOWN_HARNESS, UNKNOWN_MODEL,
};

pub(super) fn build_task_cost_histogram(tasks: &[ChartsTaskRow]) -> ChartsCostHistogram {
    let mut known_costs = Vec::new();
    let mut no_known_cost_count = 0;
    for row in tasks {
        let task = &row.metrics;
        if task.known_cost_usd.is_finite() && task.priced {
            known_costs.push((
                task.known_cost_usd,
                task.cost_incomplete,
                task.text_estimated,
                task.cost_partial,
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
        .map(|(cost, _, _, _)| *cost)
        .fold(0.0, f64::max);
    let bucket_width = nice_cost_bucket_width(max_cost.max(0.01), RUN_COST_HISTOGRAM_BUCKETS);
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

    for (cost, incomplete, text_estimated, partial) in known_costs {
        let index = ((cost / bucket_width).floor() as usize).min(RUN_COST_HISTOGRAM_BUCKETS - 1);
        let bucket = &mut buckets[index];
        bucket.count += 1;
        bucket.total_cost_usd += cost;
        bucket.cost_incomplete |= incomplete;
        bucket.partial |= partial;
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

pub(super) fn chart_filter_options(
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
    step: &StepTaskMetadata,
    filters: &ChartsFilterState,
) -> bool {
    set_matches(&filters.harnesses, &step_harness_filter_value(step))
        && set_matches(&filters.models, &step_model_filter_value(step))
}

fn step_contribution(step: &StepTaskMetadata, now: OffsetDateTime) -> StepContribution {
    let usage = step_token_usage(step);
    let elapsed_ms = step_elapsed_ms(step, now);
    // Local tools such as Tests contribute time without a missing harness charge.
    if step.harness.is_none() && step.latest_harness_invocation.is_none() && usage.is_none() {
        return StepContribution {
            elapsed_ms,
            ..Default::default()
        };
    }
    let result = estimate_step_cost_result_at(step, PricingPeriod::at(now));
    usage_contribution(usage.unwrap_or_default(), result, elapsed_ms)
}

pub(super) fn usage_contribution(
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
        copilot: result.as_ref().map(|r| r.copilot).unwrap_or_default(),
        known_cost_usd,
        cost_incomplete: result
            .as_ref()
            .is_some_and(|result| result.is_incomplete() || result.catalog_estimated),
        text_estimated: result.as_ref().is_some_and(|result| result.text_estimated),
        cost_partial: known_cost_usd.is_none()
            || result.as_ref().is_some_and(UsageCostResult::is_partial),
        unknown_price_usage,
        usage,
        elapsed_ms,
    }
}

pub(in crate::tui) fn step_elapsed_ms(step: &StepTaskMetadata, now: OffsetDateTime) -> u64 {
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

fn compare_step_cost_time_rows(left: &ChartsStepCostTime, right: &ChartsStepCostTime) -> Ordering {
    right
        .metrics
        .known_cost_usd
        .total_cmp(&left.metrics.known_cost_usd)
        .then_with(|| right.metrics.elapsed_ms.cmp(&left.metrics.elapsed_ms))
        .then_with(|| left.step_id.cmp(&right.step_id))
}

fn step_harness_filter_value(step: &StepTaskMetadata) -> String {
    step.latest_harness_invocation
        .as_ref()
        .map(|invocation| invocation.harness)
        .or(step.harness)
        .map(|harness| harness.real_kind().harness_id().to_owned())
        .unwrap_or_else(|| UNKNOWN_HARNESS.to_owned())
}

pub(super) fn step_model_filter_value(step: &StepTaskMetadata) -> String {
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

pub(in crate::tui) fn task_status_id(status: TaskStatus) -> &'static str {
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

pub(super) fn step_time(step: &StepTaskMetadata, task: &TaskMetadata) -> OffsetDateTime {
    step.completed_at
        .or(step.started_at)
        .unwrap_or(task.created_at)
}

impl ChartsTotals {
    pub(super) fn add(&mut self, c: StepContribution) {
        self.copilot.add(c.copilot);
        self.known_cost_usd += c.known_cost_usd.unwrap_or_default();
        self.priced |= c.known_cost_usd.is_some();
        self.cost_partial |= c.cost_partial;
        self.cost_incomplete |= c.cost_incomplete;
        self.text_estimated |= c.text_estimated;
        self.elapsed_ms = self.elapsed_ms.saturating_add(c.elapsed_ms);
        self.usage.saturating_add_assign(c.usage);
        self.unknown_price_usage
            .saturating_add_assign(c.unknown_price_usage);
    }
}

fn rank_tasks(rows: &mut [ChartsTaskRow]) {
    rows.sort_by(|a, b| {
        b.metrics
            .known_cost_usd
            .total_cmp(&a.metrics.known_cost_usd)
            .then_with(|| b.metrics.priced.cmp(&a.metrics.priced))
            .then_with(|| b.created_at.cmp(&a.created_at))
            .then_with(|| a.task_id.cmp(&b.task_id))
    });
}

pub(super) fn aggregate_charts(
    chart_tasks: &[RecentTask],
    filters: &ChartsFilterState,
    loc_stats: &BTreeMap<Uuid, Option<ChartLocStats>>,
    now: OffsetDateTime,
    replies: &BTreeMap<Uuid, Vec<AskContribution>>,
    calendar: &Calendar,
) -> ChartsAggregation {
    let mut result = ChartsAggregation {
        periods: calendar.periods(filters.time, now),
        ..Default::default()
    };
    let mut steps = BTreeMap::<String, ChartsTotals>::new();
    for run in chart_tasks {
        let task = &run.metadata;
        if !matches!(task.kind, TaskKind::Workflow) {
            continue;
        }
        result.history = true;
        if !set_matches(&filters.workflows, &task.workflow_id)
            || !set_matches(&filters.statuses, task_status_id(task.status))
        {
            continue;
        }
        let original = task
            .steps
            .iter()
            .filter(|s| step_matches_harness_model_filters(s, filters))
            .filter(|s| {
                s.attempts > 0
                    || s.started_at.is_some()
                    || s.completed_at.is_some()
                    || s.latest_harness_invocation.is_some()
                    || !s.usage.is_empty()
                    || !s.request_usage.is_empty()
                    || !s.explanation_usage.is_empty()
                    || s.accumulated_elapsed_ms > 0
            })
            .map(|s| {
                (
                    if s.retry_state.rework.is_some() {
                        "rework"
                    } else {
                        s.id.as_str()
                    },
                    step_time(s, task),
                    step_contribution(s, now),
                )
            });
        let followups = replies
            .get(&task.id)
            .into_iter()
            .flatten()
            .filter(|t| {
                set_matches(&filters.harnesses, &t.harness)
                    && set_matches(&filters.models, &t.model)
            })
            .map(|t| ("ask", t.at, t.contribution));
        let loc = loc_stats.get(&task.id).copied().flatten();
        let row = |metrics| ChartsTaskRow {
            task_id: task.id,
            workflow_id: task.workflow_id.clone(),
            status: task.status,
            created_at: task.created_at,
            metrics,
            loc,
        };
        let mut by_period = BTreeMap::<usize, ChartsTotals>::new();
        let mut metrics = ChartsTotals::default();
        for (id, at, c) in original.chain(followups) {
            if at > now || (filters.time == ChartsTimeFilter::Last24h && at < now - Duration::DAY) {
                continue;
            }
            let Some(i) = result
                .periods
                .partition_point(|p| p.start <= at)
                .checked_sub(1)
            else {
                continue;
            };
            if filters.time == ChartsTimeFilter::Last24h {
                let expires = at + Duration::DAY;
                result.expires = Some(result.expires.map_or(expires, |prev| prev.min(expires)));
            }
            by_period.entry(i).or_default().add(c);
            result.periods[i].metrics.add(c);
            steps.entry(id.to_owned()).or_default().add(c);
            metrics.add(c);
            result.totals.add(c);
            if loc.is_some_and(|l| !l.is_empty()) {
                result.attributed.add(c)
            } else {
                result.unattributed.add(c)
            }
        }
        if by_period.is_empty() {
            continue;
        }
        for (i, part) in by_period {
            result.periods[i].tasks.push(row(part));
        }
        result.tasks.push(row(metrics));
        if task_has_defect_label(task) {
            result.defect_count += 1
        }
        if let Some(loc) = loc {
            result.totals.loc.saturating_add_assign(loc)
        }
    }
    result.totals.unattributed_cost_usd = result.unattributed.known_cost_usd;
    if result.totals.loc.total() > 0 {
        result.totals.cost_per_1k_loc_usd =
            result.attributed.known_cost_usd * 1000.0 / result.totals.loc.total() as f64;
    }
    result.step_cost_time = steps
        .into_iter()
        .map(|(step_id, metrics)| ChartsStepCostTime { step_id, metrics })
        .collect();
    result.step_cost_time.sort_by(compare_step_cost_time_rows);
    rank_tasks(&mut result.tasks);
    for period in &mut result.periods {
        rank_tasks(&mut period.tasks)
    }
    result.cost_histogram = build_task_cost_histogram(&result.tasks);
    result
}
