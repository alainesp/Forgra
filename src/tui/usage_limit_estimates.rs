use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use anyhow::{Context, Result};
use camino::{Utf8Path, Utf8PathBuf};
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;

#[cfg(test)]
use crate::tui::guarded_fs as fs;

use crate::artifacts::{forgra_root, read_json, write_json};
use crate::tui::harness_limits::{HarnessLimitEntry, HarnessLimitStatus};
use crate::tui::interactive_sessions::InteractiveSessionRecord;
use crate::tui::limit_forecast::{
    LimitDollarEstimate, LimitForecastContext, LimitTask, LimitWindowDollarEstimate,
    LimitWindowKind, LimitWindowObservation, RunningLimitSteps,
};
use crate::tui::projections::record_projection_load;
use crate::tui::state::RecentTask;
use crate::tui::task_cost::PricingPeriod;
use crate::workflows::types::HarnessKind;

const USAGE_LIMIT_ESTIMATE_CACHE_FILE: &str = "usage-limit-estimates.json";
const USAGE_LIMIT_ESTIMATE_CACHE_VERSION: u32 = 5;
const MIN_USAGE_POINTS: f64 = 2.0;
// Tolerate roundoff in persisted percentages and sums of independently priced calls.
const PERCENT_EPSILON: f64 = 1e-12;
const SPEND_EPSILON_USD: f64 = 1e-9;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::tui) struct UsageLimitEstimateSnapshot {
    version: u32,
    windows: Vec<CodexWindow>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CodexWindow {
    first_observed_at: OffsetDateTime,
    latest: LimitWindowObservation,
    // Freeze each sample at every scheduled rate applicable before expiry.
    // Running steps and turns can change before a new rate takes effect.
    prices: Vec<Measurement>,
}

pub(in crate::tui) struct PendingLimitObservation {
    pub(in crate::tui) reading: LimitWindowObservation,
    running: Arc<RunningLimitSteps>,
    prices: Vec<Measurement>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Measurement {
    priced_at: OffsetDateTime,
    baseline_at: OffsetDateTime,
    baseline_percent: f64,
    baseline_spend_usd: f64,
    change_spend_usd: f64,
    last_spend_usd: f64,
    pending_usd: f64,
    full_limit_usd: Option<f64>,
}

impl Measurement {
    fn new(priced_at: OffsetDateTime, reading: LimitWindowObservation, spend: f64) -> Self {
        Self {
            priced_at,
            baseline_at: reading.observed_at,
            baseline_percent: reading.used_percent,
            baseline_spend_usd: spend,
            change_spend_usd: spend,
            last_spend_usd: spend,
            pending_usd: 0.0,
            full_limit_usd: None,
        }
    }

    fn record(&mut self, previous_percent: f64, reading: LimitWindowObservation, spend: f64) {
        let advanced = reading.used_percent > previous_percent + PERCENT_EPSILON;
        let lost_history = spend + SPEND_EPSILON_USD < self.last_spend_usd;
        if lost_history || (advanced && spend <= self.change_spend_usd + SPEND_EPSILON_USD) {
            // Never infer a cheaper allowance from missing history or outside usage.
            // A shrinking history must not refund dollars already deducted.
            self.baseline_at = reading.observed_at;
            self.baseline_percent = reading.used_percent;
            self.baseline_spend_usd = spend;
            self.change_spend_usd = spend;
            if let Some(full) = self.full_limit_usd {
                let consumed = full * (reading.used_percent - previous_percent).max(0.0) / 100.0;
                self.pending_usd = (self.pending_usd - consumed).max(0.0);
            } else {
                self.pending_usd = 0.0;
            }
        } else if advanced {
            let points = reading.used_percent - self.baseline_percent;
            if points + PERCENT_EPSILON >= MIN_USAGE_POINTS {
                let full = (spend - self.baseline_spend_usd) * 100.0 / points;
                if full.is_finite() && full > 0.0 {
                    self.full_limit_usd = Some(full);
                }
            }
            self.change_spend_usd = spend;
            self.pending_usd = 0.0;
        } else {
            self.deduct_spending(spend);
            return;
        }
        self.last_spend_usd = spend;
    }

    fn deduct_spending(&mut self, spend: f64) {
        // A launch check can see more usage than the last quota sample.
        // Retain that deduction until the next reading reconciles the history.
        if spend > self.last_spend_usd {
            self.pending_usd += spend - self.last_spend_usd;
            self.last_spend_usd = spend;
        }
    }

    fn remaining(&self, full: f64, percent: f64) -> f64 {
        (full * (100.0 - percent) / 100.0 - self.pending_usd).max(0.0)
    }
}

fn readings(limits: &[HarnessLimitEntry], now: OffsetDateTime) -> Vec<LimitWindowObservation> {
    let mut readings = Vec::new();
    for entry in limits {
        let HarnessLimitStatus::CodexUsage(details, _) = &entry.status else {
            continue;
        };
        for kind in [LimitWindowKind::FiveHour, LimitWindowKind::Weekly] {
            if let Some(window) = kind.reading(details) {
                let reading = LimitWindowObservation {
                    kind,
                    used_percent: window.used_percent,
                    resets_at_epoch_secs: window.resets_at_epoch_secs,
                    observed_at: now,
                };
                if valid_reading(reading) {
                    readings.push(reading);
                }
            }
        }
    }
    readings
}

fn valid_reading(reading: LimitWindowObservation) -> bool {
    (0.0..=100.0).contains(&reading.used_percent)
        && reading.resets_at_epoch_secs.is_none_or(|_| {
            reading
                .reset_at()
                .is_some_and(|reset| reset > reading.observed_at)
        })
}

impl CodexWindow {
    fn anchor(&self) -> LimitWindowObservation {
        LimitWindowObservation {
            observed_at: self.first_observed_at,
            ..self.latest
        }
    }

    fn continues(&self, reading: LimitWindowObservation) -> bool {
        self.anchor().expiry() > reading.observed_at
            && self.latest.resets_at_epoch_secs == reading.resets_at_epoch_secs
            && self.latest.used_percent <= reading.used_percent + PERCENT_EPSILON
    }

    fn price(&self, now: OffsetDateTime) -> Option<&Measurement> {
        if self.anchor().expiry() <= now {
            return None;
        }
        self.prices
            .iter()
            .find(|price| PricingPeriod::at(price.priced_at) == PricingPeriod::at(now))
    }

    fn valid(&self) -> bool {
        valid_reading(self.latest)
            && self.first_observed_at <= self.latest.observed_at
            && self.latest.observed_at < self.anchor().expiry()
            && !self.prices.is_empty()
            && self.prices.iter().all(|price| {
                (self.first_observed_at..self.anchor().expiry()).contains(&price.priced_at)
                    && (self.first_observed_at..=self.latest.observed_at)
                        .contains(&price.baseline_at)
                    && (0.0..=self.latest.used_percent + PERCENT_EPSILON)
                        .contains(&price.baseline_percent)
                    && price.baseline_spend_usd >= 0.0
                    && price.change_spend_usd >= price.baseline_spend_usd
                    && price.last_spend_usd + SPEND_EPSILON_USD >= price.change_spend_usd
                    && price.pending_usd >= 0.0
                    && price.full_limit_usd.is_none_or(|full| full > 0.0)
            })
    }

    fn update(
        &mut self,
        reading: LimitWindowObservation,
        tasks: &[LimitTask<'_>],
        sessions: &[InteractiveSessionRecord],
        at_reading: &[Measurement],
    ) {
        let anchor = self.anchor();
        let now = reading.observed_at;
        let period = PricingPeriod::at(now);
        self.prices
            .retain(|price| PricingPeriod::at(price.priced_at) >= period);
        for priced_at in std::iter::once(now).chain(
            PricingPeriod::CHANGES
                .iter()
                .map(|&(start, _)| start)
                .filter(|&start| now < start && start < anchor.expiry()),
        ) {
            let rates = PricingPeriod::at(priced_at);
            let spend = anchor.spend(tasks, sessions, HarnessKind::Codex, now, rates);
            if let Some(price) = self
                .prices
                .iter_mut()
                .find(|p| PricingPeriod::at(p.priced_at) == rates)
            {
                // A launch check during the wait may already have deducted
                // later spend. Reconcile the reading first, then that excess.
                let later = price.last_spend_usd;
                if let Some(saved) = at_reading
                    .iter()
                    .find(|p| PricingPeriod::at(p.priced_at) == rates && p.last_spend_usd < later)
                {
                    *price = saved.clone();
                    price.record(self.latest.used_percent, reading, spend);
                    price.deduct_spending(later);
                } else {
                    price.record(self.latest.used_percent, reading, spend);
                }
            } else {
                self.prices
                    .push(Measurement::new(priced_at, reading, spend));
            }
        }
        self.latest = reading;
    }
}

impl UsageLimitEstimateSnapshot {
    fn empty() -> Self {
        Self {
            version: USAGE_LIMIT_ESTIMATE_CACHE_VERSION,
            windows: Vec::new(),
        }
    }

    fn observe(
        &mut self,
        reading: LimitWindowObservation,
        tasks: &[LimitTask<'_>],
        sessions: &[InteractiveSessionRecord],
        at_reading: &[Measurement],
    ) {
        self.windows
            .retain(|window| window.latest.kind != reading.kind || window.continues(reading));
        if let Some(window) = self
            .windows
            .iter_mut()
            .find(|w| w.latest.kind == reading.kind)
        {
            window.update(reading, tasks, sessions, at_reading);
        } else {
            let mut window = CodexWindow {
                first_observed_at: reading.observed_at,
                latest: reading,
                prices: Vec::new(),
            };
            window.update(reading, tasks, sessions, &[]);
            self.windows.push(window);
            self.windows.sort_by_key(|w| w.latest.kind);
        }
    }

    pub(in crate::tui) fn has_valid_window(&self, now: OffsetDateTime) -> bool {
        self.windows.iter().any(|window| {
            window
                .price(now)
                .and_then(|price| price.full_limit_usd)
                .is_some()
        })
    }

    pub(in crate::tui) fn valid_estimates(
        &mut self,
        tasks: &[LimitTask<'_>],
        sessions: &[InteractiveSessionRecord],
        now: OffsetDateTime,
    ) -> Vec<LimitDollarEstimate> {
        let harness = HarnessKind::Codex;
        let windows: Vec<_> = self
            .windows
            .iter_mut()
            .filter_map(|window| {
                let anchor = window.anchor();
                if anchor.expiry() <= now {
                    return None;
                }
                for price in &mut window.prices {
                    let rates = PricingPeriod::at(price.priced_at);
                    if price.full_limit_usd.is_some() && rates >= PricingPeriod::at(now) {
                        price.deduct_spending(anchor.spend(tasks, sessions, harness, now, rates));
                    }
                }
                let price = window.price(now)?;
                let full_limit_usd = price.full_limit_usd?;
                let latest = window.latest;
                Some(LimitWindowDollarEstimate {
                    kind: latest.kind,
                    full_limit_usd,
                    remaining_usd: price.remaining(full_limit_usd, latest.used_percent),
                    used_percent: latest.used_percent,
                    cached_estimated_at: Some(latest.observed_at),
                })
            })
            .collect();
        if windows.is_empty() {
            Vec::new()
        } else {
            vec![LimitDollarEstimate { harness, windows }]
        }
    }
}

pub(in crate::tui) fn usage_limit_estimates_path(state_dir: &Utf8Path) -> Utf8PathBuf {
    forgra_root(state_dir).join(USAGE_LIMIT_ESTIMATE_CACHE_FILE)
}

pub(in crate::tui) fn load_usage_limit_estimate_snapshot(
    state_dir: &Utf8Path,
) -> (Option<UsageLimitEstimateSnapshot>, Option<String>) {
    let path = usage_limit_estimates_path(state_dir);
    if !path.exists() {
        return (None, None);
    }
    let load = || -> Result<UsageLimitEstimateSnapshot> {
        let value: serde_json::Value = read_json(&path)?;
        let version = value["version"].as_u64().context("missing cache version")?;
        if version != u64::from(USAGE_LIMIT_ESTIMATE_CACHE_VERSION) {
            anyhow::bail!("unsupported version {version}");
        }
        let snapshot: UsageLimitEstimateSnapshot = serde_json::from_value(value)?;
        let mut kinds = BTreeSet::new();
        for window in &snapshot.windows {
            if !window.valid() || !kinds.insert(window.latest.kind) {
                anyhow::bail!("invalid Codex window measurement");
            }
        }
        Ok(snapshot)
    };
    match load() {
        Ok(snapshot) => (Some(snapshot), None),
        Err(error) => (
            None,
            Some(format!("Usage-limit estimate cache ignored: {error:#}")),
        ),
    }
}

pub(in crate::tui) fn save_usage_limit_estimate_snapshot(
    state_dir: &Utf8Path,
    snapshot: &UsageLimitEstimateSnapshot,
) -> Result<()> {
    record_projection_load();
    write_json(usage_limit_estimates_path(state_dir), snapshot)
}

pub(in crate::tui) struct UsageLimitObservationInput<'a> {
    pub(in crate::tui) harness_limits: &'a [HarnessLimitEntry],
    pub(in crate::tui) recent_tasks: &'a [RecentTask],
    pub(in crate::tui) forecast: &'a LimitForecastContext<'a>,
    pub(in crate::tui) has_active_tasks: bool,
    pub(in crate::tui) has_runtime: bool,
    pub(in crate::tui) has_pending_finishes: bool,
    pub(in crate::tui) dashboard_loaded: bool,
}

#[derive(Debug, Default, Clone, PartialEq)]
pub(in crate::tui) struct UsageLimitObservationOutcome {
    pub(in crate::tui) snapshot_to_persist: Option<UsageLimitEstimateSnapshot>,
    pub(in crate::tui) request_workflow_refresh: bool,
}

#[derive(Default)]
pub(in crate::tui) struct UsageLimitEstimator {
    snapshot: Option<UsageLimitEstimateSnapshot>,
    pending_observations: BTreeMap<LimitWindowKind, PendingLimitObservation>,
    fresh_windows: BTreeSet<LimitWindowKind>,
}

type UsageLimitEstimatorParts = (
    Option<UsageLimitEstimateSnapshot>,
    BTreeMap<LimitWindowKind, PendingLimitObservation>,
    BTreeSet<LimitWindowKind>,
);

impl UsageLimitEstimator {
    #[allow(dead_code)] // Consumed by Wave 2 workspace core and pure tests.
    pub(in crate::tui) fn new(snapshot: Option<UsageLimitEstimateSnapshot>) -> Self {
        Self {
            snapshot,
            pending_observations: BTreeMap::new(),
            fresh_windows: BTreeSet::new(),
        }
    }

    pub(in crate::tui) fn from_parts(
        snapshot: Option<UsageLimitEstimateSnapshot>,
        pending_observations: BTreeMap<LimitWindowKind, PendingLimitObservation>,
        fresh_windows: BTreeSet<LimitWindowKind>,
    ) -> Self {
        Self {
            snapshot,
            pending_observations,
            fresh_windows,
        }
    }

    pub(in crate::tui) fn into_parts(self) -> UsageLimitEstimatorParts {
        (self.snapshot, self.pending_observations, self.fresh_windows)
    }

    #[allow(dead_code)] // Consumed by Wave 2 workspace core and pure tests.
    pub(in crate::tui) fn snapshot(&self) -> Option<&UsageLimitEstimateSnapshot> {
        self.snapshot.as_ref()
    }

    #[allow(dead_code)] // Consumed by Wave 2 workspace core and pure tests.
    pub(in crate::tui) fn pending_observations(
        &self,
    ) -> &BTreeMap<LimitWindowKind, PendingLimitObservation> {
        &self.pending_observations
    }

    #[allow(dead_code)] // Consumed by Wave 2 workspace core and pure tests.
    pub(in crate::tui) fn fresh_windows(&self) -> &BTreeSet<LimitWindowKind> {
        &self.fresh_windows
    }

    #[allow(dead_code)] // Consumed by Wave 2 workspace core and pure tests.
    pub(in crate::tui) fn has_valid_window(&self, now: OffsetDateTime) -> bool {
        self.snapshot
            .as_ref()
            .is_some_and(|snapshot| snapshot.has_valid_window(now))
    }

    #[allow(dead_code)] // Consumed by Wave 2 workspace core and pure tests.
    pub(in crate::tui) fn clear_fresh_windows(&mut self) {
        self.fresh_windows.clear();
    }

    pub(in crate::tui) fn reset_codex_estimates(&mut self) -> UsageLimitEstimateSnapshot {
        self.pending_observations.clear();
        self.fresh_windows.clear();
        let empty = UsageLimitEstimateSnapshot::empty();
        self.snapshot = Some(empty.clone());
        empty
    }

    pub(in crate::tui) fn observe_usage_limits(
        &mut self,
        input: &UsageLimitObservationInput<'_>,
        now: OffsetDateTime,
    ) -> UsageLimitObservationOutcome {
        self.fresh_windows.clear();
        let readings = readings(input.harness_limits, now);
        if readings.is_empty() {
            return UsageLimitObservationOutcome::default();
        }
        let running = Arc::new(RunningLimitSteps::capture(input.recent_tasks, now));
        for reading in readings {
            self.fresh_windows.insert(reading.kind);
            let prices = self
                .snapshot
                .as_ref()
                .and_then(|s| s.windows.iter().find(|w| w.latest.kind == reading.kind))
                .map(|window| window.prices.clone())
                .unwrap_or_default();
            self.pending_observations.insert(
                reading.kind,
                PendingLimitObservation {
                    reading,
                    running: Arc::clone(&running),
                    prices,
                },
            );
        }
        // A finished task leaves active_tasks before its dashboard is published.
        let refresh = input.has_runtime && input.has_active_tasks;
        if refresh || input.has_pending_finishes || !input.dashboard_loaded {
            // Invalidate a reset immediately, even if history hasn't loaded yet.
            let mut snapshot_to_persist = None;
            if let Some(mut cached) = self.snapshot.clone() {
                cached.windows.retain(|window| {
                    self.pending_observations
                        .get(&window.latest.kind)
                        .is_none_or(|pending| window.continues(pending.reading))
                });
                if self.snapshot.as_ref() != Some(&cached) {
                    self.snapshot = Some(cached.clone());
                    snapshot_to_persist = Some(cached);
                }
            }
            return UsageLimitObservationOutcome {
                snapshot_to_persist,
                request_workflow_refresh: refresh,
            };
        }
        let snapshot_to_persist = self.apply_pending_observations(input.forecast);
        UsageLimitObservationOutcome {
            snapshot_to_persist,
            request_workflow_refresh: false,
        }
    }

    pub(in crate::tui) fn apply_pending_observations(
        &mut self,
        forecast: &LimitForecastContext<'_>,
    ) -> Option<UsageLimitEstimateSnapshot> {
        if self.pending_observations.is_empty() {
            return None;
        }
        let pending = std::mem::take(&mut self.pending_observations);
        let mut snapshot = self
            .snapshot
            .clone()
            .unwrap_or_else(UsageLimitEstimateSnapshot::empty);
        let mut tasks = forecast.limit_tasks().to_vec();
        for observation in pending.values() {
            observation.running.attach(&mut tasks);
            snapshot.observe(
                observation.reading,
                &tasks,
                forecast.sessions(),
                &observation.prices,
            );
        }
        self.snapshot = Some(snapshot.clone());
        Some(snapshot)
    }

    pub(in crate::tui) fn chart_limit_allowances_for(
        snapshot: Option<&UsageLimitEstimateSnapshot>,
        has_pending_observations: bool,
        now: OffsetDateTime,
    ) -> Option<[Option<f64>; 2]> {
        if snapshot.is_none() && !has_pending_observations {
            return None;
        }
        Some(
            [LimitWindowKind::FiveHour, LimitWindowKind::Weekly].map(|kind| {
                snapshot?
                    .windows
                    .iter()
                    .find(|window| window.latest.kind == kind)?
                    .price(now)?
                    .full_limit_usd
            }),
        )
    }

    #[allow(dead_code)] // Consumed by Wave 2 workspace core and pure tests.
    pub(in crate::tui) fn chart_limit_allowances(
        &self,
        now: OffsetDateTime,
    ) -> Option<[Option<f64>; 2]> {
        Self::chart_limit_allowances_for(
            self.snapshot.as_ref(),
            !self.pending_observations.is_empty(),
            now,
        )
    }

    pub(in crate::tui) fn current_estimates(
        &mut self,
        forecast: &LimitForecastContext<'_>,
        now: OffsetDateTime,
    ) -> (Vec<LimitDollarEstimate>, Option<UsageLimitEstimateSnapshot>) {
        let Some(mut snapshot) = self.snapshot.clone() else {
            return (Vec::new(), None);
        };
        let mut estimates =
            snapshot.valid_estimates(forecast.limit_tasks(), forecast.sessions(), now);
        for estimate in &mut estimates {
            for window in &mut estimate.windows {
                if !self.pending_observations.contains_key(&window.kind)
                    && self.fresh_windows.contains(&window.kind)
                {
                    window.cached_estimated_at = None;
                }
            }
        }
        let updated = if self.snapshot.as_ref() != Some(&snapshot) {
            self.snapshot = Some(snapshot.clone());
            Some(snapshot)
        } else {
            None
        };
        (estimates, updated)
    }
}

// Provider accounting fixtures start with zero spend and zero account usage.
#[cfg(test)]
pub(in crate::tui) fn measured_limits(
    tasks: &[LimitTask<'_>],
    sessions: &[InteractiveSessionRecord],
    limits: &[HarnessLimitEntry],
    now: OffsetDateTime,
) -> (UsageLimitEstimateSnapshot, Vec<LimitDollarEstimate>) {
    let mut snapshot = UsageLimitEstimateSnapshot::empty();
    for reading in readings(limits, now) {
        snapshot.observe(
            LimitWindowObservation {
                used_percent: 0.0,
                observed_at: now - time::Duration::SECOND,
                ..reading
            },
            &[],
            &[],
            &[],
        );
        snapshot.observe(reading, tasks, sessions, &[]);
    }
    let estimates = snapshot.valid_estimates(tasks, sessions, now);
    (snapshot, estimates)
}

mod tui_adapter {
    use time::OffsetDateTime;

    use super::{
        UsageLimitEstimateSnapshot, UsageLimitEstimator, UsageLimitObservationInput,
        save_usage_limit_estimate_snapshot,
    };
    use crate::tui::app::TuiApp;
    use crate::tui::limit_forecast::{LimitDollarEstimate, LimitForecastContext, LimitTask};

    impl TuiApp {
        pub(in crate::tui) fn reset_codex_estimates(&mut self) {
            let mut estimator = UsageLimitEstimator::from_parts(
                self.usage_limit_estimate_snapshot.take(),
                std::mem::take(&mut self.pending_limit_observations),
                std::mem::take(&mut self.fresh_limit_windows),
            );
            let empty = estimator.reset_codex_estimates();
            let (snapshot, pending, fresh) = estimator.into_parts();
            self.usage_limit_estimate_snapshot = snapshot;
            self.pending_limit_observations = pending;
            self.fresh_limit_windows = fresh;
            self.store_limit_snapshot(empty);
        }

        pub(in crate::tui) fn observe_usage_limits(&mut self, now: OffsetDateTime) {
            let mut estimator = UsageLimitEstimator::from_parts(
                self.usage_limit_estimate_snapshot.take(),
                std::mem::take(&mut self.pending_limit_observations),
                std::mem::take(&mut self.fresh_limit_windows),
            );
            let outcome = {
                let tasks = self.limit_tasks([]);
                let forecast = LimitForecastContext::from_slice(&tasks)
                    .with_sessions(&self.interactive_sessions);
                let input = UsageLimitObservationInput {
                    harness_limits: &self.harness_limits,
                    recent_tasks: &self.recent_tasks,
                    forecast: &forecast,
                    has_active_tasks: !self.active_tasks.is_empty(),
                    has_runtime: self.runtime_tx.is_some(),
                    has_pending_finishes: !self.pending_finishes.is_empty(),
                    dashboard_loaded: self.task_dashboard_projection.is_loaded(),
                };
                estimator.observe_usage_limits(&input, now)
            };
            let (snapshot, pending, fresh) = estimator.into_parts();
            self.usage_limit_estimate_snapshot = snapshot;
            self.pending_limit_observations = pending;
            self.fresh_limit_windows = fresh;
            if let Some(snapshot) = outcome.snapshot_to_persist {
                self.store_limit_snapshot(snapshot);
            }
            if outcome.request_workflow_refresh {
                self.request_workflow_refresh(false);
            }
        }

        pub(in crate::tui) fn apply_pending_limit_observation(&mut self) {
            if self.pending_limit_observations.is_empty() {
                return;
            }
            let mut estimator = UsageLimitEstimator::from_parts(
                self.usage_limit_estimate_snapshot.take(),
                std::mem::take(&mut self.pending_limit_observations),
                std::mem::take(&mut self.fresh_limit_windows),
            );
            let updated = {
                let tasks = self.limit_tasks([]);
                let forecast = LimitForecastContext::from_slice(&tasks)
                    .with_sessions(&self.interactive_sessions);
                estimator.apply_pending_observations(&forecast)
            };
            let (snapshot, pending, fresh) = estimator.into_parts();
            self.usage_limit_estimate_snapshot = snapshot;
            self.pending_limit_observations = pending;
            self.fresh_limit_windows = fresh;
            if let Some(updated) = updated {
                self.store_limit_snapshot(updated);
            }
        }

        pub(in crate::tui) fn chart_limit_allowances(
            &self,
            now: OffsetDateTime,
        ) -> Option<[Option<f64>; 2]> {
            UsageLimitEstimator::chart_limit_allowances_for(
                self.usage_limit_estimate_snapshot.as_ref(),
                !self.pending_limit_observations.is_empty(),
                now,
            )
        }

        fn store_limit_snapshot(&mut self, snapshot: UsageLimitEstimateSnapshot) {
            if let Some(writer) = &self.writer {
                writer.limits(snapshot.clone());
                self.usage_limit_estimate_snapshot = Some(snapshot);
                return;
            }
            if self.runtime_tx.is_some() {
                self.usage_limit_estimate_snapshot = Some(snapshot);
                return;
            }
            let result = save_usage_limit_estimate_snapshot(&self.state_dir, &snapshot);
            self.usage_limit_estimate_snapshot = Some(snapshot);
            if let Err(error) = result {
                let message = format!("Usage-limit estimate cache save failed: {error:#}");
                if let Some(warning) = &mut self.harness_limits_warning {
                    warning.push_str(&format!("; {message}"));
                } else {
                    self.harness_limits_warning = Some(message);
                }
            }
        }

        #[cfg(test)]
        pub(in crate::tui) fn current_limit_estimates<'a>(
            &mut self,
            updates: impl IntoIterator<Item = LimitTask<'a>>,
            now: OffsetDateTime,
        ) -> Vec<LimitDollarEstimate> {
            self.with_limit_estimates(updates, now, |_, estimates| estimates)
        }

        pub(in crate::tui) fn with_limit_estimates<'a, T>(
            &mut self,
            updates: impl IntoIterator<Item = LimitTask<'a>>,
            now: OffsetDateTime,
            assess: impl FnOnce(&[LimitTask<'_>], Vec<LimitDollarEstimate>) -> T,
        ) -> T {
            let updates: Vec<_> = updates.into_iter().collect();
            let (result, updated_snapshot) = {
                let forecast =
                    LimitForecastContext::from_recent_tasks(&self.recent_tasks, |task_id| {
                        self.dashboard_task_projections
                            .get(&task_id)
                            .map(|projection| projection.forecast_calls.as_ref())
                    })
                    .with_sessions(&self.interactive_sessions)
                    .with_updates(updates);
                let mut estimator = UsageLimitEstimator::from_parts(
                    self.usage_limit_estimate_snapshot.take(),
                    std::mem::take(&mut self.pending_limit_observations),
                    std::mem::take(&mut self.fresh_limit_windows),
                );
                let (estimates, updated_snapshot) = estimator.current_estimates(&forecast, now);
                let (snapshot, pending, fresh) = estimator.into_parts();
                self.usage_limit_estimate_snapshot = snapshot;
                self.pending_limit_observations = pending;
                self.fresh_limit_windows = fresh;
                let result = assess(forecast.limit_tasks(), estimates);
                (result, updated_snapshot)
            };
            if let Some(updated) = updated_snapshot {
                self.store_limit_snapshot(updated);
            }
            result
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::artifacts::{
        HarnessInvocationStatus, StepHarnessInvocationSummary, StepStatus, StepTaskMetadata,
        StepUsageMetrics, TaskKind, TaskMetadata, TaskStatus,
    };
    use crate::rate_limits::{
        CODEX_FIVE_HOUR_WINDOW_MINS, CODEX_WEEKLY_WINDOW_MINS, ProviderRateLimitDetails,
        ProviderRateLimitWindow,
    };
    use crate::tui::guarded_fs;
    use crate::workflows::types::{HarnessRole, StepMode};

    const START: OffsetDateTime = time::macros::datetime!(2026-12-15 12:00 UTC);

    fn weekly(percent: f64, minute: i64) -> LimitWindowObservation {
        LimitWindowObservation {
            kind: LimitWindowKind::Weekly,
            used_percent: percent,
            resets_at_epoch_secs: None,
            observed_at: START + time::Duration::minutes(minute),
        }
    }

    fn codex_entry(
        five_hour_used_percent: f64,
        weekly_used_percent: f64,
        five_hour_resets_at_epoch_secs: Option<i64>,
        weekly_resets_at_epoch_secs: Option<i64>,
    ) -> HarnessLimitEntry {
        HarnessLimitEntry {
            harness: HarnessKind::Codex,
            status: HarnessLimitStatus::CodexUsage(
                ProviderRateLimitDetails {
                    provider: HarnessKind::Codex,
                    explicit_reached: false,
                    reset_credits: Default::default(),
                    windows: vec![
                        ProviderRateLimitWindow {
                            duration_mins: CODEX_FIVE_HOUR_WINDOW_MINS,
                            used_percent: five_hour_used_percent,
                            resets_at_epoch_secs: five_hour_resets_at_epoch_secs,
                        },
                        ProviderRateLimitWindow {
                            duration_mins: CODEX_WEEKLY_WINDOW_MINS,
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

    fn spend_task(dollars: u64, at: OffsetDateTime) -> RecentTask {
        let usage = StepUsageMetrics {
            // Standard Astra output costs $40 per million tokens.
            tokens_written: dollars * 25_000,
            ..StepUsageMetrics::default()
        };
        let step = StepTaskMetadata {
            id: "plan".to_owned(),
            harness: Some(HarnessKind::Codex),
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
                step_id: "plan".to_owned(),
                invocation_index: 1,
                attempt: 1,
                harness: HarnessKind::Codex,
                role: Some(HarnessRole::WorkflowPlan),
                mode: StepMode::ReadOnly,
                status: HarnessInvocationStatus::Completed,
                requested_model: Some("gpt-6.3-astra".to_owned()),
                requested_effort: None,
                requested_service_tier: None,
                actual_model: Some("gpt-6.3-astra".to_owned()),
                actual_effort: None,
                actual_service_tier: None,
                actual_provider: Some("openai".to_owned()),
                actual_thread_id: None,
                actual_turn_id: None,
                actual_codex_process_key: None,
                actual_codex_process_cwd: None,
                actual_codex_process_pid: None,
                actual_codex_pool_instance_id: None,
                started_at: at,
                completed_at: Some(at),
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
            started_at: Some(at),
            completed_at: Some(at),
        };
        let mut metadata =
            TaskMetadata::new("wf", Utf8PathBuf::from("."), None, TaskKind::Workflow, 1);
        metadata.status = TaskStatus::Completed;
        metadata.created_at = at;
        metadata.updated_at = at;
        metadata.steps = vec![step];
        RecentTask {
            task_dir: Utf8PathBuf::from("."),
            metadata,
        }
    }

    fn assert_close(actual: f64, expected: f64) {
        assert!(
            (actual - expected).abs() < 0.000_001,
            "expected {expected}, got {actual}"
        );
    }

    #[test]
    fn usage_limit_estimate_cache_tracks_pending_spend_across_restarts() {
        let temp = crate::test_support::TestTempDir::new().unwrap();
        let root = Utf8Path::from_path(temp.path()).unwrap();
        let mut snapshot = UsageLimitEstimateSnapshot::empty();
        snapshot.observe(weekly(80.0, 0), &[], &[], &[]);
        let window = &mut snapshot.windows[0];
        let price = &mut window.prices[0];
        *price = Measurement::new(START, window.latest, 41.13);
        assert_eq!(price.full_limit_usd, None);
        price.record(80.0, weekly(80.0, 1), 51.13);
        window.latest = weekly(80.0, 1);
        assert_eq!(price.full_limit_usd, None);
        assert_eq!(price.pending_usd, 10.0);
        save_usage_limit_estimate_snapshot(root, &snapshot).unwrap();
        let (loaded, warning) = load_usage_limit_estimate_snapshot(root);
        assert_eq!(warning, None);
        assert_eq!(loaded.as_ref(), Some(&snapshot));
        let mut restored = loaded.unwrap();
        let price = &mut restored.windows[0].prices[0];
        price.record(80.0, weekly(82.0, 2), 51.13);
        assert_eq!(price.full_limit_usd, Some(500.0));
        assert_eq!(price.remaining(500.0, 82.0), 90.0);
        price.deduct_spending(55.13);
        assert_eq!(price.remaining(500.0, 82.0), 86.0);
        price.record(82.0, weekly(82.0, 3), 55.13);
        assert_eq!(price.full_limit_usd, Some(500.0));
        assert_eq!(price.remaining(500.0, 82.0), 86.0);
        assert_eq!(price.remaining(500.0, 99.5), 0.0);
        price.record(82.0, weekly(84.0, 4), 55.13);
        assert_eq!(price.full_limit_usd, Some(350.0));
        price.record(84.0, weekly(85.0, 5), 55.13);
        assert_eq!(price.baseline_at, weekly(85.0, 5).observed_at);
        assert_eq!(price.baseline_spend_usd, 55.13);
        assert_eq!(price.full_limit_usd, Some(350.0));
        price.record(85.0, weekly(86.5, 6), 56.13);
        assert_eq!(price.full_limit_usd, Some(350.0));
        price.record(86.5, weekly(87.0, 7), 57.13);
        assert_eq!(price.full_limit_usd, Some(100.0));
    }

    #[test]
    fn lost_history_restarts_without_refunding_spending() {
        let mut price = Measurement::new(START, weekly(10.0, 0), 30.0);
        price.record(10.0, weekly(12.0, 1), 32.0);
        price.record(12.0, weekly(12.0, 2), 40.0);
        price.record(12.0, weekly(12.0, 3), 15.0);
        assert_eq!(price.full_limit_usd, Some(100.0));
        assert_eq!(price.remaining(100.0, 12.0), 80.0);
        assert_eq!(price.baseline_spend_usd, 15.0);
        price.record(12.0, weekly(12.0, 4), 16.0);
        assert_eq!(price.remaining(100.0, 12.0), 79.0);
        price.record(12.0, weekly(14.0, 5), 19.0);
        assert_eq!(price.full_limit_usd, Some(200.0));
    }

    #[test]
    fn usage_limit_estimate_cache_expires_from_first_sample_even_after_restarts() {
        let mut snapshot = UsageLimitEstimateSnapshot::empty();
        for kind in [LimitWindowKind::FiveHour, LimitWindowKind::Weekly] {
            for reading in [weekly(0.0, 0), weekly(5.0, 10), weekly(5.0, 20)] {
                snapshot.observe(LimitWindowObservation { kind, ..reading }, &[], &[], &[]);
            }
        }
        for window in &snapshot.windows {
            let expiry = START + window.latest.kind.duration();
            assert!(window.price(expiry - time::Duration::SECOND).is_some());
            assert!(window.price(expiry).is_none());
        }
        let reset = LimitWindowObservation {
            kind: LimitWindowKind::FiveHour,
            ..weekly(10.0, 300)
        };
        snapshot.observe(reset, &[], &[], &[]);
        assert_eq!(snapshot.windows[0].first_observed_at, reset.observed_at);
        assert_eq!(snapshot.windows[1].first_observed_at, START);
    }

    #[test]
    fn usage_limit_estimate_cache_rejects_corrupt_and_legacy_records() {
        let temp = crate::test_support::TestTempDir::new().unwrap();
        let root = Utf8Path::from_path(temp.path()).unwrap();
        let path = usage_limit_estimates_path(root);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut invalid = UsageLimitEstimateSnapshot::empty();
        invalid.observe(weekly(5.0, 0), &[], &[], &[]);
        invalid.windows[0].prices[0].pending_usd = -1.0;
        for (json, message) in [
            ("{bad".to_owned(), "cache ignored"),
            (
                r#"{"version":4,"entries":[]}"#.to_owned(),
                "unsupported version 4",
            ),
            (
                serde_json::to_string(&invalid).unwrap(),
                "invalid Codex window",
            ),
        ] {
            fs::write(&path, json).unwrap();
            let (loaded, warning) = load_usage_limit_estimate_snapshot(root);
            assert_eq!(loaded, None);
            assert!(warning.unwrap().contains(message));
        }
    }

    #[test]
    fn usage_limit_estimator_immediate_observation_infers_allowance_and_clears_cached_timestamp() {
        let mut estimator = UsageLimitEstimator::new(None);
        let t0 = START;
        let t1 = START + time::Duration::minutes(5);
        let empty_forecast = LimitForecastContext::default();
        let initial_limits = [codex_entry(10.0, 0.0, None, None)];
        let outcome = estimator.observe_usage_limits(
            &UsageLimitObservationInput {
                harness_limits: &initial_limits,
                recent_tasks: &[],
                forecast: &empty_forecast,
                has_active_tasks: false,
                has_runtime: true,
                has_pending_finishes: false,
                dashboard_loaded: true,
            },
            t0,
        );
        assert!(outcome.snapshot_to_persist.is_some());
        assert!(!outcome.request_workflow_refresh);
        assert!(estimator.pending_observations().is_empty());
        assert!(
            estimator
                .fresh_windows()
                .contains(&LimitWindowKind::FiveHour)
        );
        assert!(!estimator.has_valid_window(t0));

        let recent = [spend_task(10, t1)];
        let forecast = LimitForecastContext::from_recent_tasks(&recent, |_| None);
        let second_limits = [codex_entry(20.0, 2.0, None, None)];
        let outcome = estimator.observe_usage_limits(
            &UsageLimitObservationInput {
                harness_limits: &second_limits,
                recent_tasks: &recent,
                forecast: &forecast,
                has_active_tasks: false,
                has_runtime: true,
                has_pending_finishes: false,
                dashboard_loaded: true,
            },
            t1,
        );
        assert!(outcome.snapshot_to_persist.is_some());
        assert!(!outcome.request_workflow_refresh);
        assert!(estimator.has_valid_window(t1));

        let (estimates, updated) = estimator.current_estimates(&forecast, t1);
        assert_eq!(updated, None);
        assert_eq!(estimates.len(), 1);
        assert_eq!(estimates[0].windows.len(), 2);
        let five_hour = &estimates[0].windows[0];
        assert_eq!(five_hour.kind, LimitWindowKind::FiveHour);
        assert_close(five_hour.full_limit_usd, 100.0);
        assert_close(five_hour.remaining_usd, 80.0);
        assert_eq!(five_hour.cached_estimated_at, None);
    }

    #[test]
    fn usage_limit_estimator_defers_for_active_runtime_pending_finishes_and_unloaded_dashboard() {
        let t0 = START;
        let t1 = START + time::Duration::minutes(5);
        let t2 = START + time::Duration::minutes(10);
        let recent_base = [spend_task(20, t0)];
        let base_tasks = [LimitTask::new(&recent_base[0].metadata, None)];
        let (cached, _) =
            measured_limits(&base_tasks, &[], &[codex_entry(20.0, 4.0, None, None)], t0);

        // Case A: active task with runtime requests refresh and immediately invalidates reset window.
        let mut active_estimator = UsageLimitEstimator::new(Some(cached.clone()));
        let reset_limits = [codex_entry(0.0, 4.0, None, None)];
        let empty_forecast = LimitForecastContext::default();
        let outcome = active_estimator.observe_usage_limits(
            &UsageLimitObservationInput {
                harness_limits: &reset_limits,
                recent_tasks: &recent_base,
                forecast: &empty_forecast,
                has_active_tasks: true,
                has_runtime: true,
                has_pending_finishes: false,
                dashboard_loaded: true,
            },
            t1,
        );
        assert!(outcome.request_workflow_refresh);
        assert!(outcome.snapshot_to_persist.is_some());
        assert_eq!(active_estimator.pending_observations().len(), 2);
        // FiveHour was invalidated immediately while Weekly continued.
        assert_eq!(
            active_estimator.chart_limit_allowances(t1),
            Some([None, Some(500.0)])
        );

        // Case B: pending finishes defer without requesting workflow refresh, then apply cleanly.
        let mut finishing_estimator = UsageLimitEstimator::new(Some(cached.clone()));
        let next_limits = [codex_entry(30.0, 6.0, None, None)];
        let outcome = finishing_estimator.observe_usage_limits(
            &UsageLimitObservationInput {
                harness_limits: &next_limits,
                recent_tasks: &recent_base,
                forecast: &empty_forecast,
                has_active_tasks: false,
                has_runtime: false,
                has_pending_finishes: true,
                dashboard_loaded: true,
            },
            t1,
        );
        assert!(!outcome.request_workflow_refresh);
        assert_eq!(outcome.snapshot_to_persist, None);
        assert_eq!(finishing_estimator.pending_observations().len(), 2);

        let updated_recent = [spend_task(20, t0), spend_task(10, t1)];
        let updated_forecast = LimitForecastContext::from_recent_tasks(&updated_recent, |_| None);
        let applied = finishing_estimator.apply_pending_observations(&updated_forecast);
        assert!(applied.is_some());
        assert!(finishing_estimator.pending_observations().is_empty());
        assert!(
            finishing_estimator
                .apply_pending_observations(&updated_forecast)
                .is_none()
        );

        // Case C: unloaded dashboard defers; cached timestamp stays populated until applied.
        let mut unloaded_estimator = UsageLimitEstimator::new(Some(cached));
        let outcome = unloaded_estimator.observe_usage_limits(
            &UsageLimitObservationInput {
                harness_limits: &next_limits,
                recent_tasks: &recent_base,
                forecast: &empty_forecast,
                has_active_tasks: false,
                has_runtime: true,
                has_pending_finishes: false,
                dashboard_loaded: false,
            },
            t2,
        );
        assert!(!outcome.request_workflow_refresh);
        assert_eq!(outcome.snapshot_to_persist, None);
        let (pending_estimates, _) = unloaded_estimator.current_estimates(&updated_forecast, t2);
        assert_eq!(
            pending_estimates[0].windows[0].cached_estimated_at,
            Some(t0)
        );

        assert!(
            unloaded_estimator
                .apply_pending_observations(&updated_forecast)
                .is_some()
        );
        let (fresh_estimates, _) = unloaded_estimator.current_estimates(&updated_forecast, t2);
        assert_eq!(fresh_estimates[0].windows[0].cached_estimated_at, None);
    }

    #[test]
    fn usage_limit_estimator_empty_or_invalid_readings_clear_fresh_windows_without_persisting() {
        let t0 = START;
        let t1 = START + time::Duration::minutes(1);
        let t2 = START + time::Duration::minutes(2);
        let mut estimator = UsageLimitEstimator::new(None);
        let forecast = LimitForecastContext::default();
        let valid_limits = [codex_entry(15.0, 5.0, None, None)];
        let outcome = estimator.observe_usage_limits(
            &UsageLimitObservationInput {
                harness_limits: &valid_limits,
                recent_tasks: &[],
                forecast: &forecast,
                has_active_tasks: false,
                has_runtime: false,
                has_pending_finishes: false,
                dashboard_loaded: true,
            },
            t0,
        );
        let saved = outcome.snapshot_to_persist.expect("initial snapshot");
        assert!(!estimator.fresh_windows().is_empty());

        let empty_outcome = estimator.observe_usage_limits(
            &UsageLimitObservationInput {
                harness_limits: &[],
                recent_tasks: &[],
                forecast: &forecast,
                has_active_tasks: true,
                has_runtime: true,
                has_pending_finishes: false,
                dashboard_loaded: true,
            },
            t1,
        );
        assert_eq!(empty_outcome, UsageLimitObservationOutcome::default());
        assert!(estimator.fresh_windows().is_empty());
        assert_eq!(estimator.snapshot(), Some(&saved));

        let invalid_limits = [codex_entry(
            120.0,
            10.0,
            None,
            Some((t2 - time::Duration::minutes(1)).unix_timestamp()),
        )];
        let invalid_outcome = estimator.observe_usage_limits(
            &UsageLimitObservationInput {
                harness_limits: &invalid_limits,
                recent_tasks: &[],
                forecast: &forecast,
                has_active_tasks: true,
                has_runtime: true,
                has_pending_finishes: false,
                dashboard_loaded: true,
            },
            t2,
        );
        assert_eq!(invalid_outcome, UsageLimitObservationOutcome::default());
        assert!(estimator.fresh_windows().is_empty());
        assert_eq!(estimator.snapshot(), Some(&saved));
    }

    #[test]
    fn usage_limit_estimator_reset_codex_estimates_clears_state_and_returns_empty_snapshot() {
        let t0 = START;
        let t1 = START + time::Duration::minutes(5);
        let recent = [spend_task(20, t0)];
        let (cached, _) = measured_limits(
            &[LimitTask::new(&recent[0].metadata, None)],
            &[],
            &[codex_entry(20.0, 4.0, None, None)],
            t0,
        );
        let mut estimator = UsageLimitEstimator::new(Some(cached));
        let forecast = LimitForecastContext::default();
        let limits = [codex_entry(25.0, 5.0, None, None)];
        estimator.observe_usage_limits(
            &UsageLimitObservationInput {
                harness_limits: &limits,
                recent_tasks: &recent,
                forecast: &forecast,
                has_active_tasks: true,
                has_runtime: true,
                has_pending_finishes: false,
                dashboard_loaded: true,
            },
            t1,
        );
        assert!(!estimator.pending_observations().is_empty());
        assert!(!estimator.fresh_windows().is_empty());

        let reset = estimator.reset_codex_estimates();
        assert_eq!(reset, UsageLimitEstimateSnapshot::empty());
        assert_eq!(
            estimator.snapshot(),
            Some(&UsageLimitEstimateSnapshot::empty())
        );
        assert!(estimator.pending_observations().is_empty());
        assert!(estimator.fresh_windows().is_empty());
        assert!(!estimator.has_valid_window(t1));
    }

    #[test]
    fn usage_limit_estimator_current_estimates_persists_only_when_snapshot_changes() {
        let t0 = START;
        let t1 = START + time::Duration::minutes(10);
        let base_task = spend_task(20, t0);
        let (cached, _) = measured_limits(
            &[LimitTask::new(&base_task.metadata, None)],
            &[],
            &[codex_entry(20.0, 0.0, None, None)],
            t0,
        );
        let mut estimator = UsageLimitEstimator::new(Some(cached));
        let base_recent = [base_task.clone()];
        let base_forecast = LimitForecastContext::from_recent_tasks(&base_recent, |_| None);

        let (estimates, updated) = estimator.current_estimates(&base_forecast, t0);
        assert_eq!(updated, None);
        assert_close(estimates[0].windows[0].remaining_usd, 80.0);
        assert_eq!(estimates[0].windows[0].cached_estimated_at, Some(t0));

        let extra_recent = [base_task, spend_task(5, t1)];
        let extra_forecast = LimitForecastContext::from_recent_tasks(&extra_recent, |_| None);
        let (estimates, updated) = estimator.current_estimates(&extra_forecast, t1);
        assert!(updated.is_some());
        assert_close(estimates[0].windows[0].remaining_usd, 75.0);

        let (estimates_again, updated_again) = estimator.current_estimates(&extra_forecast, t1);
        assert_eq!(updated_again, None);
        assert_eq!(estimates_again, estimates);
    }

    #[test]
    fn usage_limit_estimator_chart_limit_allowances_covers_empty_pending_populated_and_expired() {
        let t0 = START;
        let empty = UsageLimitEstimator::new(None);
        assert_eq!(empty.chart_limit_allowances(t0), None);
        assert_eq!(
            UsageLimitEstimator::chart_limit_allowances_for(None, false, t0),
            None
        );

        let mut pending_only = UsageLimitEstimator::new(None);
        let forecast = LimitForecastContext::default();
        let limits = [codex_entry(10.0, 2.0, None, None)];
        pending_only.observe_usage_limits(
            &UsageLimitObservationInput {
                harness_limits: &limits,
                recent_tasks: &[],
                forecast: &forecast,
                has_active_tasks: false,
                has_runtime: false,
                has_pending_finishes: false,
                dashboard_loaded: false,
            },
            t0,
        );
        assert_eq!(pending_only.chart_limit_allowances(t0), Some([None, None]));

        let recent = [spend_task(20, t0)];
        let (cached, _) = measured_limits(
            &[LimitTask::new(&recent[0].metadata, None)],
            &[],
            &[codex_entry(20.0, 4.0, None, None)],
            t0,
        );
        let populated = UsageLimitEstimator::new(Some(cached));
        assert_eq!(
            populated.chart_limit_allowances(t0),
            Some([Some(100.0), Some(500.0)])
        );
        assert_eq!(
            populated.chart_limit_allowances(t0 + time::Duration::hours(5)),
            Some([None, Some(500.0)])
        );
        assert_eq!(
            populated.chart_limit_allowances(t0 + time::Duration::days(7)),
            Some([None, None])
        );
    }

    #[test]
    fn usage_limit_estimator_core_methods_perform_zero_synchronous_io() {
        let t0 = START;
        let t1 = START + time::Duration::minutes(5);
        let recent = [spend_task(20, t0)];
        let (cached, _) = measured_limits(
            &[LimitTask::new(&recent[0].metadata, None)],
            &[],
            &[codex_entry(20.0, 4.0, None, None)],
            t0,
        );
        let limits = [codex_entry(30.0, 6.0, None, None)];
        let extra = [recent[0].clone(), spend_task(10, t1)];

        let _guard = guarded_fs::forbid_io();
        let mut estimator = UsageLimitEstimator::new(Some(cached));
        let forecast = LimitForecastContext::from_recent_tasks(&extra, |_| None);
        let deferred = estimator.observe_usage_limits(
            &UsageLimitObservationInput {
                harness_limits: &limits,
                recent_tasks: &recent,
                forecast: &forecast,
                has_active_tasks: true,
                has_runtime: true,
                has_pending_finishes: false,
                dashboard_loaded: true,
            },
            t1,
        );
        assert!(deferred.request_workflow_refresh);
        assert!(estimator.apply_pending_observations(&forecast).is_some());
        assert!(estimator.has_valid_window(t1));
        assert!(estimator.chart_limit_allowances(t1).is_some());
        let (estimates, _) = estimator.current_estimates(&forecast, t1);
        assert_eq!(estimates.len(), 1);
        estimator.clear_fresh_windows();
        assert!(estimator.fresh_windows().is_empty());
        let _ = estimator.reset_codex_estimates();
    }
}
