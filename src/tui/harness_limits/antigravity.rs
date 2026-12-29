use super::*;
use crate::antigravity_limits::{Bucket, Model, Snapshot};

#[derive(Default)]
pub(in crate::tui) struct AntigravityLimits {
    pub(super) models: Vec<Option<String>>,
    sample: Option<QuotaSample>,
    pub(in crate::tui) pending: bool,
    next_refresh: Option<Instant>,
    error: Option<String>,
}

struct QuotaSample {
    model: Option<Model>,
    groups: BTreeMap<String, BTreeMap<String, QuotaWindow>>,
    sampled_at: i64,
}

struct QuotaWindow {
    remaining: QuotaBalance,
    resets_at: Option<i64>,
}

enum QuotaBalance {
    Percent(WindowValue),
    Amount(String),
    Status(&'static str),
}

impl QuotaBalance {
    fn text(&self) -> &str {
        match self {
            Self::Percent(value) => &value.text,
            Self::Amount(value) => value,
            Self::Status(status) => status,
        }
    }
}

impl QuotaWindow {
    fn new(window: &str, bucket: Bucket, sampled_at: i64) -> Self {
        let resets_at = bucket.resets_at(sampled_at);
        let remaining = if bucket.disabled {
            QuotaBalance::Status("disabled")
        } else if let Some(fraction) = bucket.remaining_fraction {
            let duration_mins = match window {
                "5h" => CODEX_FIVE_HOUR_WINDOW_MINS,
                "weekly" => CODEX_WEEKLY_WINDOW_MINS,
                _ => 0,
            };
            // Allow for floating-point roundoff at inclusive thresholds. For example,
            // 55% remaining can otherwise yield just under 45% used.
            let remaining = fraction.clamp(0.0, 1.0) * 100.0;
            let used = 100.0 - remaining + 100.0 * f64::EPSILON;
            let value = WindowValue::active(remaining, used, duration_mins, resets_at, sampled_at);
            QuotaBalance::Percent(value)
        } else if let Some(amount) = bucket.remaining_amount {
            QuotaBalance::Amount(amount.to_string())
        } else {
            QuotaBalance::Status("unavailable")
        };
        Self {
            remaining,
            resets_at,
        }
    }

    fn balance(&self, now: i64) -> &QuotaBalance {
        if self.resets_at.is_some_and(|at| at <= now) {
            &QuotaBalance::Status("reset")
        } else {
            &self.remaining
        }
    }
}

impl QuotaSample {
    fn new(snapshot: Snapshot, sampled_at: i64) -> Self {
        let mut groups = BTreeMap::<_, BTreeMap<_, _>>::new();
        for (bucket, value) in snapshot.quota {
            let (group, window) = bucket.rsplit_once('-').unwrap_or((&bucket, "allowance"));
            groups.entry(group.to_owned()).or_default().insert(
                window.to_owned(),
                QuotaWindow::new(window, value, sampled_at),
            );
        }
        Self {
            groups,
            model: snapshot.model,
            sampled_at,
        }
    }

    fn selected_groups<'a>(
        provider: Option<&'a Model>,
        models: &'a [Option<String>],
    ) -> (Vec<&'a str>, Vec<Option<&'a str>>) {
        let mut groups = Vec::new();
        let mut unknown = Vec::new();
        for model in models {
            let model = model.as_deref().filter(|m| !m.eq_ignore_ascii_case("auto"));
            let id = model
                .or_else(|| provider?.id.as_deref())
                .filter(|s| !s.trim().is_empty());
            let display = model
                .or_else(|| provider?.display_name.as_deref())
                .filter(|s| !s.trim().is_empty());
            if let Some(group) = display
                .and_then(crate::antigravity_limits::quota_group_for_model)
                .or_else(|| id.and_then(crate::antigravity_limits::quota_group_for_model))
            {
                if !groups.contains(&group) {
                    groups.push(group);
                }
            } else {
                let name = id.or(display);
                if !unknown.contains(&name) {
                    unknown.push(name);
                }
            }
        }
        (groups, unknown)
    }

    fn resets(&self) -> impl Iterator<Item = i64> {
        self.groups
            .values()
            .flat_map(|windows| windows.values())
            .filter_map(|window| window.resets_at)
    }

    fn column_widths(&self, now: i64) -> (usize, usize) {
        let mut window_width = 0;
        let mut balance_width = 0;
        for (window, bucket) in self.groups.values().flatten() {
            window_width = window_width.max(display_width(window));
            balance_width = balance_width.max(display_width(bucket.balance(now).text()));
        }
        (window_width, balance_width)
    }
}

fn group_heading(group: &str) -> &str {
    match group {
        "gemini" => "Gemini",
        "gemini-argon-wtu" => "Argon",
        "3p" => "3rdParty",
        other => other,
    }
}

impl AntigravityLimits {
    pub(in crate::tui) fn minimum_footer_width(&self, entries: &[Line<'_>]) -> u16 {
        match entries.first() {
            None => 0,
            Some(_) => format!("Agy +{}", entries.len()).len() as u16,
        }
    }

    pub(in crate::tui) fn is_relevant(&self) -> bool {
        !self.models.is_empty()
    }

    pub(in crate::tui) fn shows_in(&self, view: LimitsView) -> bool {
        matches!(view, LimitsView::Overview | LimitsView::Antigravity)
    }

    pub(super) fn resets(&self) -> impl Iterator<Item = i64> + '_ {
        self.sample.iter().flat_map(QuotaSample::resets)
    }

    pub(in crate::tui) fn next_refresh_at(&self) -> Option<Instant> {
        self.next_refresh
    }

    fn begin_refresh(&mut self, direct: bool, now: Instant) -> bool {
        if !(self.is_relevant() || direct)
            || self.pending
            || self.next_refresh.is_some_and(|at| now < at)
        {
            return false;
        }
        self.pending = true;
        true
    }

    pub(in crate::tui) fn on_open(&mut self) {
        let now = current_epoch_secs();
        if self.error.is_some()
            || self.sample.as_ref().is_none_or(|s| {
                now.saturating_sub(s.sampled_at) >= HARNESS_LIMITS_REFRESH_INTERVAL.as_secs() as i64
                    || s.resets().any(|reset| reset <= now)
            })
        {
            self.next_refresh = None;
        }
    }

    pub(in crate::tui) fn finish(&mut self, result: Result<Snapshot, String>, now: i64) {
        self.pending = false;
        self.next_refresh = Some(Instant::now() + HARNESS_LIMITS_REFRESH_INTERVAL);
        match result {
            Ok(snapshot) => {
                self.sample = Some(QuotaSample::new(snapshot, now));
                self.error = None;
            }
            Err(error) => self.error = Some(error),
        }
    }

    #[cfg(test)]
    pub(in crate::tui) fn footer_entries(&self, now: i64) -> Vec<String> {
        self.footer_lines(now, ThemePalette::default())
            .iter()
            .map(ToString::to_string)
            .collect()
    }

    pub(in crate::tui) fn footer_lines(
        &self,
        now: i64,
        palette: ThemePalette,
    ) -> Vec<Line<'static>> {
        let muted = palette.footer_style(FooterTone::Muted);
        let provider = self.sample.as_ref().and_then(|s| s.model.as_ref());
        let (groups, _) = QuotaSample::selected_groups(provider, &self.models);
        if groups.is_empty() && self.is_relevant() {
            // The provider is in live demand but no relevant model resolves
            // to a known group yet: show one provider-level state instead of
            // disappearing.
            let status = if self.sample.is_none() && self.error.is_none() {
                "loading"
            } else {
                "unavailable"
            };
            return vec![Line::from(Span::styled(format!("Agy {status}"), muted))];
        }
        groups
            .into_iter()
            .map(|group| {
                let text = match group {
                    "gemini" => "Agy".to_owned(),
                    "3p" => "Agy 3P".to_owned(),
                    _ => format!("Agy {}", group_heading(group)),
                };
                let Some(windows) = self.sample.as_ref().and_then(|s| s.groups.get(group)) else {
                    let status = if self.sample.is_none() && self.error.is_none() {
                        "loading"
                    } else {
                        "unavailable"
                    };
                    return Line::from(Span::styled(format!("{text} {status}"), muted));
                };
                let mut spans = vec![Span::styled(text, muted)];
                for (window, bucket) in windows {
                    let label = if window == "weekly" { "wk" } else { window };
                    spans.push(Span::styled(format!(" {label} "), muted));
                    let balance = bucket.balance(now);
                    let style = match balance {
                        QuotaBalance::Percent(value) => palette.footer_style(value.tone),
                        QuotaBalance::Amount(_) | QuotaBalance::Status(_) => muted,
                    };
                    spans.push(Span::styled(balance.text().to_owned(), style));
                }
                if self.error.is_some() {
                    spans.push(Span::styled(" stale", muted));
                }
                Line::from(spans)
            })
            .collect()
    }

    pub(in crate::tui) fn detail_rows(&self, now: i64) -> Vec<HarnessLimitsDetailRow> {
        let mut lines = Vec::new();
        if self.pending || (self.sample.is_none() && self.error.is_none()) {
            lines.push("refreshing".into());
        }
        if let Some(error) = &self.error {
            lines.push(format!("warning: {error}"));
        }
        if let Some(sample) = &self.sample {
            let age = relative_epoch_text(sample.sampled_at, now);
            let label = if self.error.is_some() {
                "Stale balances"
            } else {
                "Refreshed"
            };
            lines.push(format!("{label}: {age}"));
            let (groups, unknown) =
                QuotaSample::selected_groups(sample.model.as_ref(), &self.models);
            for group in groups {
                if !sample.groups.contains_key(group) {
                    lines.push(format!(
                        "agy did not report the {} quota group.",
                        group_heading(group)
                    ));
                }
            }
            for model in unknown {
                lines.push(match model {
                    Some(name) => format!("Unmatched model: {name}. Showing all reported groups."),
                    None => "agy did not report the default model. Showing all groups.".into(),
                });
            }
            let mut lines: Vec<_> = lines
                .into_iter()
                .map(HarnessLimitsDetailRow::Text)
                .collect();
            let (window_width, balance_width) = sample.column_widths(now);
            for (group, windows) in &sample.groups {
                lines.push(HarnessLimitsDetailRow::Text(
                    group_heading(group).to_owned(),
                ));
                for (window, bucket) in windows {
                    let window = pad_display_width(window, window_width);
                    let when = bucket
                        .resets_at
                        .map(|at| format!("({})", reset_detail_text(Some(at), now)))
                        .unwrap_or_else(|| "reset unavailable".into());
                    let prefix = format!("  {window}  ");
                    lines.push(match bucket.balance(now) {
                        QuotaBalance::Percent(value) => {
                            value.row(prefix, balance_width, format!("  {when}"))
                        }
                        QuotaBalance::Amount(amount) => HarnessLimitsDetailRow::Text(format!(
                            "{prefix}{amount:>balance_width$}  {when}"
                        )),
                        QuotaBalance::Status(status) => HarnessLimitsDetailRow::Styled(vec![
                            (prefix, DetailTextStyle::Normal),
                            (
                                pad_display_width(status, balance_width),
                                if *status == "reset" {
                                    DetailTextStyle::Muted
                                } else {
                                    DetailTextStyle::Normal
                                },
                            ),
                            (format!("  {when}"), DetailTextStyle::Normal),
                        ]),
                    });
                }
            }
            return lines;
        }
        lines
            .into_iter()
            .map(HarnessLimitsDetailRow::Text)
            .collect()
    }
}

impl TuiApp {
    pub(in crate::tui) fn sync_provider_readiness(&mut self) {
        if let Some(h) = self
            .doctor_report
            .as_mut()
            .and_then(|r| r.harnesses.iter_mut().find(|h| h.name == "antigravity"))
        {
            h.auth = match self.agy_limits.error.as_deref() {
                Some(e) if e.contains("sign-in") || e.contains("trust") => e.to_owned(),
                None if self.agy_limits.sample.is_some() => "signed in (agy usage)".into(),
                _ => "account unknown".into(),
            };
        }
        if !self.agy_limits.pending {
            self.sync_onboarding_harnesses_from_doctor();
        }
    }

    pub(in crate::tui) fn refresh_provider_account(
        &mut self,
        tx: &mpsc::UnboundedSender<TuiMessage>,
        shutdown: &CancellationToken,
    ) {
        self.invalidate_opencode_limits();
        if self.owns_workspace() && !self.agy_limits.pending {
            self.agy_limits.next_refresh = None;
            self.request_agy_limits(tx, Instant::now(), shutdown, true);
        }
    }

    pub(in crate::tui) fn service_antigravity_limits(
        &mut self,
        tx: &mpsc::UnboundedSender<TuiMessage>,
        now: Instant,
        shutdown: &CancellationToken,
    ) -> bool {
        let direct = self
            .harness_limits_overlay
            .as_ref()
            .is_some_and(|o| self.agy_limits.shows_in(o.view));
        if !self.owns_workspace() {
            if (direct || self.agy_limits.is_relevant()) && self.agy_limits.error.is_none() {
                self.agy_limits.error = Some(OWNER_LIMITS_UNAVAILABLE.into());
                return true;
            }
            return false;
        }
        self.request_agy_limits(tx, now, shutdown, direct)
    }
    fn request_agy_limits(
        &mut self,
        tx: &mpsc::UnboundedSender<TuiMessage>,
        now: Instant,
        shutdown: &CancellationToken,
        direct: bool,
    ) -> bool {
        if !self.agy_limits.begin_refresh(direct, now) {
            return false;
        }
        let launch_dir = self.base_dir.clone();
        let tx = tx.clone();
        let shutdown = shutdown.clone();
        tokio::spawn(async move {
            let result = crate::antigravity_limits::collect(&launch_dir, &shutdown)
                .await
                .map_err(|error| error.to_string());
            let _ = tx.send(TuiMessage::Refresh(TuiRefreshMessage::AntigravityLimits(
                result,
            )));
        });
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn antigravity_limits_gemini_pace_changes_only_on_success() {
        let mut limits = AntigravityLimits::default();
        limits.models.push(Some("Argon".into()));
        let sample = |remaining| {
            serde_json::from_value(json!({"quota": {
                "gemini-weekly": {
                    "remaining_fraction": 0.70,
                    "reset_in_seconds": remaining
                }
            }}))
            .unwrap()
        };
        let palette = ThemePalette::default();
        let color =
            |limits: &AntigravityLimits| limits.footer_lines(300_000, palette)[0].spans[2].style;
        limits.finish(Ok(sample(500_000)), 0);
        assert_eq!(color(&limits), palette.footer_style(FooterTone::Error));
        limits.finish(Err("offline".into()), 300_000);
        assert_eq!(color(&limits), palette.footer_style(FooterTone::Error));
        limits.finish(Ok(sample(200_000)), 300_000);
        assert_eq!(color(&limits), palette.footer_style(FooterTone::Muted));
    }

    #[test]
    fn antigravity_limits_use_unrounded_consumption_and_each_window_duration() {
        use FooterTone::{Error, Muted, Warning};

        for (window, seconds) in [("5h", 18_000), ("weekly", 604_800)] {
            for (fraction, elapsed, expected) in [
                (0.901, Some(1), Muted),
                (0.90, Some(8), Warning),
                (0.90, Some(9), Muted),
                (0.801, Some(1), Warning),
                (0.80, Some(1), Error),
                (0.70, Some(20), Error),
                (0.70, Some(21), Warning),
                (0.55, Some(30), Error),
                (0.550001, Some(30), Warning),
                (0.55, Some(36), Warning),
                (0.550001, Some(36), Muted),
                (0.301, None, Muted),
                (0.30, None, Warning),
                (0.101, None, Warning),
                (0.10, None, Error),
            ] {
                let bucket = serde_json::from_value(json!({
                    "remaining_fraction": fraction,
                    "reset_in_seconds": elapsed.map(|pct: i64| seconds * (100 - pct) / 100)
                }))
                .unwrap();
                let quota = QuotaWindow::new(window, bucket, 100);
                let QuotaBalance::Percent(value) = quota.remaining else {
                    panic!("expected a percentage");
                };
                assert_eq!(value.tone, expected, "{window} {fraction} {elapsed:?}");
            }
        }
    }

    #[test]
    fn antigravity_limits_keep_sample_colors_until_refresh_or_reset() {
        use FooterTone::{Error, Muted, Warning};

        let mut limits = AntigravityLimits::default();
        limits.models.push(Some("Neon".into()));
        let sample = |fraction| {
            serde_json::from_value(json!({"quota": {
                "gemini-5h": {"remaining_fraction": fraction, "reset_in_seconds": 100},
                "gemini-weekly": {"remaining_fraction": 0.001, "reset_in_seconds": 200},
                "gemini-other": {"remaining_fraction": 0.30, "reset_in_seconds": 10},
                "gemini-raw": {"remaining_amount": 0}
            }}))
            .unwrap()
        };
        let palette = ThemePalette::default();
        let check = |limits: &AntigravityLimits, now, expected: &[(&str, FooterTone)]| {
            let lines = limits.footer_lines(now, palette);
            for &(text, tone) in expected {
                let span = lines[0].spans.iter().find(|s| s.content == text).unwrap();
                assert_eq!(span.style, palette.footer_style(tone), "{text}");
            }
        };
        limits.finish(Ok(sample(0.0)), 100);
        check(
            &limits,
            100,
            &[
                ("0%", Error),
                ("<1%", Muted),
                ("30%", Warning),
                ("0", Muted),
            ],
        );
        limits.finish(Err("offline".into()), 101);
        check(
            &limits,
            110,
            &[("0%", Error), ("reset", Muted), (" stale", Muted)],
        );
        check(&limits, 200, &[("reset", Muted), ("<1%", Muted)]);
        assert_eq!(
            limits.footer_entries(200),
            ["Agy 5h reset other reset raw 0 wk <1% stale"]
        );
        limits.finish(Ok(sample(0.9)), 201);
        check(&limits, 201, &[("90%", Muted)]);
        assert_eq!(
            limits.footer_entries(201),
            ["Agy 5h 90% other 30% raw 0 wk <1%"]
        );
    }

    #[test]
    fn antigravity_limits_distinguish_zero_and_small_balances_and_prefer_fractions() {
        for (fields, expected) in [
            (json!({}), "unavailable"),
            (json!({"remaining_amount": 12.5}), "12.5"),
            (json!({"remaining_amount": 0}), "0"),
            (
                json!({"remaining_fraction": 0, "remaining_amount": 5}),
                "0%",
            ),
            (json!({"remaining_fraction": 0.001}), "<1%"),
            (json!({"remaining_fraction": 0.006}), "1%"),
            (json!({"remaining_fraction": -0.02}), "0%"),
            (json!({"remaining_fraction": 1.12}), "100%"),
            (
                json!({"remaining_fraction": 0.75, "disabled": true}),
                "disabled",
            ),
        ] {
            let window = QuotaWindow::new("5h", serde_json::from_value(fields).unwrap(), 100);
            assert_eq!(window.balance(100).text(), expected);
        }
    }

    #[test]
    fn antigravity_limits_reset_hints_use_absolute_then_valid_relative_seconds() {
        for (timestamp, seconds, expected) in [
            (json!("1970-01-01T00:02:00Z"), json!(60), Some(120)),
            (json!("invalid"), json!(60), Some(160)),
            (json!(123), json!(60), Some(160)),
            (json!(null), json!(0), Some(100)),
            (json!(null), json!(-1), None),
            (json!("invalid"), json!("invalid"), None),
            (json!("invalid"), json!(i64::MAX), None),
        ] {
            let bucket: Bucket = serde_json::from_value(json!({
                "reset_time": timestamp,
                "reset_in_seconds": seconds,
                "remaining_amount": 42
            }))
            .unwrap();
            let window = QuotaWindow::new("5h", bucket, 100);
            assert_eq!(window.resets_at, expected);
            if let Some(reset) = expected {
                assert_eq!(window.balance(reset - 1).text(), "42");
                assert_eq!(window.balance(reset).text(), "reset");
            } else {
                assert_eq!(window.balance(500).text(), "42");
            }
        }
    }

    #[test]
    fn antigravity_limits_missing_groups_stay_in_selection_order_and_failures_keep_the_sample() {
        let mut limits = AntigravityLimits::default();
        let set_models = |limits: &mut AntigravityLimits, models: &[&str]| {
            limits.models = models.iter().map(|s| Some(s.to_string())).collect();
        };
        let details = |limits: &AntigravityLimits| {
            limits
                .detail_rows(200)
                .into_iter()
                .map(|row| {
                    row.into_line(ThemePalette::default(), Style::default())
                        .to_string()
                })
                .collect::<Vec<_>>()
                .join("\n")
        };
        let sample = serde_json::from_value(json!({"quota": {
            "gemini-5h": {"remaining_fraction": 0.001},
            "3p-weekly": {"remaining_amount": 12}
        }}))
        .unwrap();
        limits.finish(Ok(sample), 100);
        limits.models.push(None);
        // Relevant (a model slot is selected) but unresolved: one
        // provider-level unavailable state instead of an empty footer.
        assert_eq!(limits.footer_entries(100), ["Agy unavailable"]);
        assert!(details(&limits).contains("did not report the default model"));
        set_models(
            &mut limits,
            &["Orchestrator (Argon)", "GPT", "Claude", "Gemini", "Argon"],
        );
        assert_eq!(limits.footer_entries(100), ["Agy 5h <1%", "Agy 3P wk 12"]);
        set_models(&mut limits, &["Argon"]);
        assert_eq!(limits.footer_entries(100), ["Agy 5h <1%"]);
        let text = details(&limits);
        assert!(!text.contains("did not report the Argon quota group"));
        assert!(text.contains("\nGemini\n") && text.contains("\n3rdParty\n"));
        assert!(!text.contains("Unmatched"));
        set_models(&mut limits, &["Gemini", "future", "Argon", "future"]);
        assert_eq!(limits.footer_entries(100), ["Agy 5h <1%"]);
        assert_eq!(
            details(&limits).matches("Unmatched model: future").count(),
            1
        );
        limits.finish(Err("Invalid agy usage response.".into()), 150);
        assert_eq!(limits.footer_entries(200), ["Agy 5h <1% stale"]);
        assert!(details(&limits).contains("Stale balances"));
        let fewer = serde_json::from_value(json!({"quota": {
            "gemini-argon-wtu-weekly": {"disabled": true}
        }}))
        .unwrap();
        limits.finish(Ok(fewer), 200);
        set_models(&mut limits, &["Gemini", "Claude", "GPT", "Argon"]);
        assert_eq!(
            limits.footer_entries(200),
            ["Agy unavailable", "Agy 3P unavailable"]
        );
        let text = details(&limits);
        assert!(text.contains("did not report the Gemini quota group"));
        assert!(text.contains("did not report the 3rdParty quota group"));
        assert!(!text.contains("Stale") && !text.contains("warning"));
    }

    #[test]
    fn antigravity_limits_overview_reads_unselected_and_stale_quotas() {
        let mut limits = AntigravityLimits::default();
        let direct = limits.shows_in(LimitsView::Overview);
        let now = Instant::now();
        assert!(limits.begin_refresh(direct, now));
        assert!(!limits.begin_refresh(direct, now));
        for (age, reset, due) in [(0, 600, false), (300, 600, true), (20, 10, true)] {
            let snapshot = serde_json::from_value(json!({"quota": {
                "gemini-weekly": {"remaining_fraction": 0.7, "reset_in_seconds": reset}
            }}))
            .unwrap();
            limits.finish(Ok(snapshot), current_epoch_secs() - age);
            limits.on_open();
            assert!(!limits.begin_refresh(false, now));
            assert_eq!(limits.begin_refresh(direct, now), due);
        }
    }

    #[test]
    fn antigravity_limits_coalesce_dialog_and_cadence_refreshes() {
        let mut limits = AntigravityLimits::default();
        let now = Instant::now();
        assert!(!limits.begin_refresh(false, now));
        assert!(limits.begin_refresh(true, now));
        limits.models.push(None);
        limits.on_open();
        assert!(!limits.begin_refresh(true, now));
        limits.finish(Err("sign-in required".into()), current_epoch_secs());
        assert!(!limits.begin_refresh(false, now));
        limits.on_open();
        assert!(limits.begin_refresh(true, now));
        limits.finish(
            Ok(serde_json::from_value(
                serde_json::json!({"quota":{"gemini-weekly":{"remaining_fraction":0.9}}}),
            )
            .unwrap()),
            current_epoch_secs(),
        );
        limits.on_open();
        assert!(!limits.begin_refresh(true, now));
        assert!(limits.begin_refresh(
            false,
            now + HARNESS_LIMITS_REFRESH_INTERVAL + Duration::from_secs(1)
        ));
    }
}
