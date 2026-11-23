use super::*;

const USAGE_LIMIT_ESTIMATE_CACHE_FILE: &str = "usage-limit-estimates.json";
const USAGE_LIMIT_ESTIMATE_CACHE_VERSION: u32 = 4;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct UsageLimitEstimateSnapshot {
    version: u32,
    updated_at: OffsetDateTime,
    #[serde(default)]
    entries: Vec<UsageLimitEstimateHarnessSnapshot>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct UsageLimitEstimateHarnessSnapshot {
    harness: HarnessKind,
    #[serde(default)]
    windows: Vec<UsageLimitEstimateWindowSnapshot>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
struct UsageLimitEstimateWindowSnapshot {
    window: LimitWindowKind,
    full_limit_usd: f64,
    remaining_usd: f64,
    used_percent: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    resets_at_epoch_secs: Option<i64>,
    estimated_at: OffsetDateTime,
}

impl UsageLimitEstimateSnapshot {
    pub(super) fn from_estimates(
        updated_at: OffsetDateTime,
        estimates: &[LimitDollarEstimate],
    ) -> Self {
        let entries = estimates
            .iter()
            .map(|estimate| UsageLimitEstimateHarnessSnapshot {
                harness: estimate.harness.real_kind(),
                windows: estimate
                    .windows
                    .iter()
                    .map(|window| UsageLimitEstimateWindowSnapshot {
                        window: window.kind,
                        full_limit_usd: window.full_limit_usd,
                        remaining_usd: window.remaining_usd,
                        used_percent: window.used_percent,
                        resets_at_epoch_secs: window.resets_at_epoch_secs,
                        estimated_at: window.estimated_at,
                    })
                    .collect(),
            })
            .collect();
        Self {
            version: USAGE_LIMIT_ESTIMATE_CACHE_VERSION,
            updated_at,
            entries,
        }
    }

    pub(super) fn valid_estimates(
        &self,
        tasks: &[RecentTask],
        interactive_sessions: &[InteractiveSessionRecord],
        now: OffsetDateTime,
    ) -> Vec<LimitDollarEstimate> {
        if !(1..=USAGE_LIMIT_ESTIMATE_CACHE_VERSION).contains(&self.version) {
            return Vec::new();
        }
        let period = PricingPeriod::at(now);
        self.entries
            .iter()
            .filter_map(|entry| {
                let harness = entry.harness.real_kind();
                let windows = entry
                    .windows
                    .iter()
                    .copied()
                    .filter(|window| window.is_valid_at(now))
                    .filter_map(|window| {
                        let reprice = self.version < USAGE_LIMIT_ESTIMATE_CACHE_VERSION
                            || PricingPeriod::at(window.estimated_at) != period;
                        let (full_limit_usd, remaining_usd) = if reprice {
                            let estimate = limit_window_dollar_estimate(
                                tasks,
                                interactive_sessions,
                                harness,
                                LimitWindowObservation {
                                    kind: window.window,
                                    used_percent: window.used_percent,
                                    resets_at_epoch_secs: window.resets_at_epoch_secs,
                                    observed_at: window.estimated_at,
                                },
                                period,
                            )?;
                            (estimate.full_limit_usd, estimate.remaining_usd)
                        } else {
                            (window.full_limit_usd, window.remaining_usd)
                        };
                        Some(LimitWindowDollarEstimate {
                            kind: window.window,
                            full_limit_usd,
                            remaining_usd,
                            used_percent: window.used_percent,
                            resets_at_epoch_secs: window.resets_at_epoch_secs,
                            estimated_at: window.estimated_at,
                            cached_estimated_at: Some(window.estimated_at),
                        })
                    })
                    .collect::<Vec<_>>();
                (!windows.is_empty()).then_some(LimitDollarEstimate { harness, windows })
            })
            .collect()
    }
}

impl UsageLimitEstimateWindowSnapshot {
    fn is_valid_at(self, now: OffsetDateTime) -> bool {
        self.full_limit_usd.is_finite()
            && self.full_limit_usd > 0.0
            && self.remaining_usd.is_finite()
            && self.remaining_usd >= 0.0
            && self.used_percent.is_finite()
            && self.used_percent > 0.0
            && self.expiry() > now
    }

    fn expiry(self) -> OffsetDateTime {
        self.resets_at_epoch_secs
            .and_then(|secs| OffsetDateTime::from_unix_timestamp(secs).ok())
            .unwrap_or_else(|| self.estimated_at + self.window.duration())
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
    match read_json::<UsageLimitEstimateSnapshot>(&path) {
        Ok(snapshot) if (1..=USAGE_LIMIT_ESTIMATE_CACHE_VERSION).contains(&snapshot.version) => {
            (Some(snapshot), None)
        }
        Ok(snapshot) => (
            None,
            Some(format!(
                "Usage-limit estimate cache ignored: unsupported version {}",
                snapshot.version
            )),
        ),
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
    write_json(usage_limit_estimates_path(state_dir), snapshot)
}

pub(super) fn persist_fresh_usage_limit_estimates(
    state_dir: &Utf8Path,
    recent_tasks: &[RecentTask],
    interactive_sessions: &[InteractiveSessionRecord],
    limits: &[HarnessLimitEntry],
    now: OffsetDateTime,
) -> Result<Option<UsageLimitEstimateSnapshot>> {
    if !limits
        .iter()
        .any(|entry| matches!(entry.status, HarnessLimitStatus::CodexUsage(_)))
    {
        return Ok(None);
    }
    let estimates = estimate_limit_dollars(recent_tasks, interactive_sessions, limits, now);
    let snapshot = UsageLimitEstimateSnapshot::from_estimates(now, &estimates);
    save_usage_limit_estimate_snapshot(state_dir, &snapshot)?;
    Ok(Some(snapshot))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_root() -> (tempfile::TempDir, Utf8PathBuf) {
        let temp = tempfile::tempdir().unwrap();
        let root = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
        (temp, root)
    }

    fn snapshot_window(
        window: LimitWindowKind,
        estimated_at: OffsetDateTime,
        resets_at_epoch_secs: Option<i64>,
    ) -> UsageLimitEstimateWindowSnapshot {
        UsageLimitEstimateWindowSnapshot {
            window,
            full_limit_usd: 100.0,
            remaining_usd: 10.0,
            used_percent: 90.0,
            resets_at_epoch_secs,
            estimated_at,
        }
    }

    fn snapshot_with_windows(
        updated_at: OffsetDateTime,
        windows: Vec<UsageLimitEstimateWindowSnapshot>,
    ) -> UsageLimitEstimateSnapshot {
        UsageLimitEstimateSnapshot {
            version: USAGE_LIMIT_ESTIMATE_CACHE_VERSION,
            updated_at,
            entries: vec![UsageLimitEstimateHarnessSnapshot {
                harness: HarnessKind::Codex,
                windows,
            }],
        }
    }

    #[test]
    fn usage_limit_estimate_cache_round_trips_valid_snapshot() {
        let (_temp, root) = temp_root();
        let now = OffsetDateTime::UNIX_EPOCH + time::Duration::hours(1);
        let snapshot = snapshot_with_windows(
            now,
            vec![snapshot_window(
                LimitWindowKind::FiveHour,
                now,
                Some((now + time::Duration::hours(1)).unix_timestamp()),
            )],
        );

        save_usage_limit_estimate_snapshot(&root, &snapshot).unwrap();
        let (loaded, warning) = load_usage_limit_estimate_snapshot(&root);

        assert_eq!(warning, None);
        assert_eq!(loaded, Some(snapshot));
    }

    #[test]
    fn cached_codex_dollars_expire_when_the_price_changes() {
        let boundary = time::macros::datetime!(2027-03-01 08:00 UTC);
        let before = boundary - time::Duration::SECOND;
        let snapshot = snapshot_with_windows(
            before,
            vec![snapshot_window(LimitWindowKind::Weekly, before, None)],
        );
        assert_eq!(snapshot.valid_estimates(&[], &[], before).len(), 1);
        assert!(snapshot.valid_estimates(&[], &[], boundary).is_empty());
        let legacy = UsageLimitEstimateSnapshot {
            version: 3,
            ..snapshot
        };
        assert!(legacy.valid_estimates(&[], &[], before).is_empty());
    }

    #[test]
    fn usage_limit_estimate_cache_filters_expired_reset_windows() {
        let now = OffsetDateTime::UNIX_EPOCH + time::Duration::hours(10);
        let snapshot = snapshot_with_windows(
            now - time::Duration::minutes(10),
            vec![
                snapshot_window(
                    LimitWindowKind::FiveHour,
                    now - time::Duration::minutes(10),
                    Some((now - time::Duration::seconds(1)).unix_timestamp()),
                ),
                snapshot_window(
                    LimitWindowKind::Weekly,
                    now - time::Duration::minutes(10),
                    Some((now + time::Duration::hours(1)).unix_timestamp()),
                ),
            ],
        );

        let estimates = snapshot.valid_estimates(&[], &[], now);

        assert_eq!(estimates.len(), 1);
        assert_eq!(estimates[0].windows.len(), 1);
        assert_eq!(estimates[0].windows[0].kind, LimitWindowKind::Weekly);
    }

    #[test]
    fn usage_limit_estimate_cache_expires_missing_reset_by_window_duration() {
        let now = OffsetDateTime::UNIX_EPOCH + time::Duration::days(10);
        let snapshot = snapshot_with_windows(
            now,
            vec![
                snapshot_window(
                    LimitWindowKind::FiveHour,
                    now - LimitWindowKind::FiveHour.duration() - time::Duration::seconds(1),
                    None,
                ),
                snapshot_window(
                    LimitWindowKind::Weekly,
                    now - LimitWindowKind::Weekly.duration() + time::Duration::seconds(1),
                    None,
                ),
            ],
        );

        let estimates = snapshot.valid_estimates(&[], &[], now);

        assert_eq!(estimates.len(), 1);
        assert_eq!(estimates[0].windows.len(), 1);
        assert_eq!(estimates[0].windows[0].kind, LimitWindowKind::Weekly);
    }

    #[test]
    fn usage_limit_estimate_cache_ignores_corrupt_file_with_warning() {
        let (_temp, root) = temp_root();
        let path = usage_limit_estimates_path(&root);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "{not valid json").unwrap();

        let (loaded, warning) = load_usage_limit_estimate_snapshot(&root);

        assert_eq!(loaded, None);
        assert!(
            warning
                .as_deref()
                .is_some_and(|warning| warning.contains("Usage-limit estimate cache ignored"))
        );
    }
}
