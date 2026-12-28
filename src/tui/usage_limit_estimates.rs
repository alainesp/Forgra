use super::*;

const USAGE_LIMIT_ESTIMATE_CACHE_FILE: &str = "usage-limit-estimates.json";
const USAGE_LIMIT_ESTIMATE_CACHE_VERSION: u32 = 5;
const MIN_USAGE_POINTS: f64 = 2.0;
// Tolerate roundoff in persisted percentages and sums of independently priced calls.
const PERCENT_EPSILON: f64 = 1e-12;
const SPEND_EPSILON_USD: f64 = 1e-9;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct UsageLimitEstimateSnapshot {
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

pub(super) struct PendingLimitObservation {
    pub(super) reading: LimitWindowObservation,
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

    pub(super) fn has_valid_saved_reading(&self) -> bool {
        self.windows.iter().any(|window| window.valid())
    }

    pub(super) fn has_valid_window(&self, now: OffsetDateTime) -> bool {
        self.windows.iter().any(|window| {
            window
                .price(now)
                .and_then(|price| price.full_limit_usd)
                .is_some()
        })
    }

    pub(super) fn valid_estimates(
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

pub(super) fn usage_limit_estimates_path(state_dir: &Utf8Path) -> Utf8PathBuf {
    forgra_root(state_dir).join(USAGE_LIMIT_ESTIMATE_CACHE_FILE)
}

pub(super) fn load_usage_limit_estimate_snapshot(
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

pub(super) fn save_usage_limit_estimate_snapshot(
    state_dir: &Utf8Path,
    snapshot: &UsageLimitEstimateSnapshot,
) -> Result<()> {
    crate::tui::projections::record_projection_load();
    write_json(usage_limit_estimates_path(state_dir), snapshot)
}

impl TuiApp {
    pub(super) fn reset_codex_estimates(&mut self) {
        self.pending_limit_observations.clear();
        self.fresh_limit_windows.clear();
        self.store_limit_snapshot(UsageLimitEstimateSnapshot::empty());
    }

    pub(super) fn observe_usage_limits(&mut self, now: OffsetDateTime) {
        self.fresh_limit_windows.clear();
        let readings = readings(&self.harness_limits, now);
        if readings.is_empty() {
            return;
        }
        let running = Arc::new(RunningLimitSteps::capture(&self.recent_tasks, now));
        for reading in readings {
            self.fresh_limit_windows.insert(reading.kind);
            let prices = self
                .usage_limit_estimate_snapshot
                .as_ref()
                .and_then(|s| s.windows.iter().find(|w| w.latest.kind == reading.kind))
                .map(|window| window.prices.clone())
                .unwrap_or_default();
            self.pending_limit_observations.insert(
                reading.kind,
                PendingLimitObservation {
                    reading,
                    running: Arc::clone(&running),
                    prices,
                },
            );
        }
        // A finished task leaves active_tasks before its dashboard is published.
        let refresh = self.runtime_tx.is_some() && !self.active_tasks.is_empty();
        if refresh
            || !self.pending_finishes.is_empty()
            || !self.task_dashboard_projection.is_loaded()
        {
            // Invalidate a reset immediately, even if history hasn't loaded yet.
            if let Some(mut cached) = self.usage_limit_estimate_snapshot.clone() {
                cached.windows.retain(|window| {
                    self.pending_limit_observations
                        .get(&window.latest.kind)
                        .is_none_or(|pending| window.continues(pending.reading))
                });
                if self.usage_limit_estimate_snapshot.as_ref() != Some(&cached) {
                    self.store_limit_snapshot(cached);
                }
            }
            if refresh {
                self.request_workflow_refresh(false);
            }
            return;
        }
        self.apply_pending_limit_observation();
    }

    pub(super) fn apply_pending_limit_observation(&mut self) {
        if self.pending_limit_observations.is_empty() {
            return;
        }
        let pending = std::mem::take(&mut self.pending_limit_observations);
        let mut snapshot = self
            .usage_limit_estimate_snapshot
            .clone()
            .unwrap_or_else(UsageLimitEstimateSnapshot::empty);
        let mut tasks = self.limit_tasks([]);
        for observation in pending.values() {
            observation.running.attach(&mut tasks);
            snapshot.observe(
                observation.reading,
                &tasks,
                &self.interactive_sessions,
                &observation.prices,
            );
        }
        self.store_limit_snapshot(snapshot);
    }

    pub(super) fn chart_limit_allowances(&self, now: OffsetDateTime) -> Option<[Option<f64>; 2]> {
        let snapshot = self.usage_limit_estimate_snapshot.as_ref();
        if snapshot.is_none() && self.pending_limit_observations.is_empty() {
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

    #[cfg(all(test, feature = "tui-harness-tests"))]
    pub(super) fn current_limit_estimates<'a>(
        &mut self,
        updates: impl IntoIterator<Item = LimitTask<'a>>,
        now: OffsetDateTime,
    ) -> Vec<LimitDollarEstimate> {
        self.with_limit_estimates(updates, now, |_, estimates| estimates)
    }

    pub(super) fn with_limit_estimates<'a, T>(
        &mut self,
        updates: impl IntoIterator<Item = LimitTask<'a>>,
        now: OffsetDateTime,
        assess: impl FnOnce(&[LimitTask<'_>], Vec<LimitDollarEstimate>) -> T,
    ) -> T {
        let updates: Vec<_> = updates.into_iter().collect();
        let tasks = self.limit_tasks(updates);
        let Some(mut snapshot) = self.usage_limit_estimate_snapshot.clone() else {
            return assess(&tasks, Vec::new());
        };
        let mut estimates = snapshot.valid_estimates(&tasks, &self.interactive_sessions, now);
        for estimate in &mut estimates {
            for window in &mut estimate.windows {
                if !self.pending_limit_observations.contains_key(&window.kind)
                    && self.fresh_limit_windows.contains(&window.kind)
                {
                    window.cached_estimated_at = None;
                }
            }
        }
        let result = assess(&tasks, estimates);
        if self.usage_limit_estimate_snapshot.as_ref() != Some(&snapshot) {
            self.store_limit_snapshot(snapshot);
        }
        result
    }
}

// Provider accounting fixtures start with zero spend and zero account usage.
#[cfg(test)]
pub(super) fn measured_limits(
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

#[cfg(test)]
mod tests {
    use super::*;

    const START: OffsetDateTime = time::macros::datetime!(2026-12-15 12:00 UTC);

    fn weekly(percent: f64, minute: i64) -> LimitWindowObservation {
        LimitWindowObservation {
            kind: LimitWindowKind::Weekly,
            used_percent: percent,
            resets_at_epoch_secs: None,
            observed_at: START + time::Duration::minutes(minute),
        }
    }

    #[test]
    fn usage_limit_estimate_cache_tracks_pending_spend_across_restarts() {
        let temp = tempfile::tempdir().unwrap();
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
        let temp = tempfile::tempdir().unwrap();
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
}
