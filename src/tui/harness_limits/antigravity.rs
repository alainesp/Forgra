use super::*;
use crate::antigravity_limits::{Bucket, Model, Snapshot};

#[derive(Default)]
pub(in crate::tui) struct AntigravityLimits {
    pub(super) models: Vec<Option<String>>,
    sample: Option<QuotaSample>,
    pending: bool,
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
    Numeric(String),
    Status(&'static str),
}

impl QuotaBalance {
    fn text(&self) -> &str {
        match self {
            Self::Numeric(value) => value,
            Self::Status(status) => status,
        }
    }

    fn padded(&self, width: usize) -> String {
        match self {
            Self::Numeric(value) => format!("{value:>width$}"),
            Self::Status(status) => pad_display_width(status, width),
        }
    }
}

impl QuotaWindow {
    fn new(bucket: Bucket, sampled_at: i64) -> Self {
        let remaining = if bucket.disabled {
            QuotaBalance::Status("disabled")
        } else if let Some(fraction) = bucket.remaining_fraction {
            let percent = (fraction * 100.0).clamp(0.0, 100.0).round_ties_even() as u8;
            QuotaBalance::Numeric(if percent == 0 && fraction > 0.0 {
                "<1%".into()
            } else {
                format!("{percent}%")
            })
        } else if let Some(amount) = bucket.remaining_amount {
            QuotaBalance::Numeric(amount.to_string())
        } else {
            QuotaBalance::Status("unavailable")
        };
        Self {
            remaining,
            resets_at: bucket.resets_at(sampled_at),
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
            groups
                .entry(group.to_owned())
                .or_default()
                .insert(window.to_owned(), QuotaWindow::new(value, sampled_at));
        }
        Self {
            groups,
            model: snapshot.model,
            sampled_at,
        }
    }

    fn group_for(model: &str) -> Option<&'static str> {
        let name = model.to_ascii_lowercase();
        let words: Vec<_> = name.split(|c: char| !c.is_ascii_alphanumeric()).collect();
        if words.contains(&"argon") || name == "gemini-pro-orchestrator-g1-pro" {
            Some("gemini-argon-wtu")
        } else if words.contains(&"gemini") || words.contains(&"neon") {
            Some("gemini")
        } else if words.contains(&"claude") || words.contains(&"gpt") {
            Some("3p")
        } else {
            None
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
                .and_then(Self::group_for)
                .or_else(|| id.and_then(Self::group_for))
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
    pub(in crate::tui) fn minimum_footer_width(&self, entries: &[String]) -> u16 {
        match entries.first() {
            None => 0,
            Some(_) => format!("Agy +{}", entries.len()).len() as u16,
        }
    }

    pub(in crate::tui) fn is_relevant(&self) -> bool {
        !self.models.is_empty()
    }

    pub(in crate::tui) fn shows_in(&self, view: LimitsView) -> bool {
        match view {
            LimitsView::Overview => {
                self.is_relevant() || self.pending || self.sample.is_some() || self.error.is_some()
            }
            LimitsView::Antigravity => true,
            LimitsView::Codex => false,
        }
    }

    pub(in crate::tui) fn next_reset_redraw(&self, now: Instant) -> Option<Instant> {
        let sample = self.sample.as_ref()?;
        let wall = OffsetDateTime::now_utc();
        let reset = sample
            .resets()
            .filter(|at| *at > wall.unix_timestamp())
            .min()?;
        let delay = OffsetDateTime::from_unix_timestamp(reset).ok()? - wall;
        now.checked_add(delay.try_into().ok()?)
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

    pub(in crate::tui) fn footer_entries(&self, now: i64) -> Vec<String> {
        let provider = self.sample.as_ref().and_then(|s| s.model.as_ref());
        let (groups, _) = QuotaSample::selected_groups(provider, &self.models);
        groups
            .into_iter()
            .map(|group| {
                let mut text = match group {
                    "gemini" => "Agy".to_owned(),
                    "3p" => "Agy 3P".to_owned(),
                    _ => format!("Agy {}", group_heading(group)),
                };
                let Some(sample) = &self.sample else {
                    return if self.error.is_some() {
                        format!("{text} unavailable")
                    } else {
                        format!("{text} loading")
                    };
                };
                let Some(windows) = sample.groups.get(group) else {
                    return format!("{text} unavailable");
                };
                for (window, bucket) in windows {
                    let label = if window == "weekly" { "wk" } else { window };
                    text.push_str(&format!(" {label} {}", bucket.balance(now).text()));
                }
                if self.error.is_some() {
                    text.push_str(" stale");
                }
                text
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
            let (window_width, balance_width) = sample.column_widths(now);
            for (group, windows) in &sample.groups {
                lines.push(group_heading(group).to_owned());
                for (window, bucket) in windows {
                    let window = pad_display_width(window, window_width);
                    let balance = bucket.balance(now).padded(balance_width);
                    let when = bucket
                        .resets_at
                        .map(|at| format!("({})", reset_detail_text(Some(at), now)))
                        .unwrap_or_else(|| "reset unavailable".into());
                    lines.push(format!("  {window}  {balance}  {when}"));
                }
            }
        }
        lines
            .into_iter()
            .map(HarnessLimitsDetailRow::Text)
            .collect()
    }
}

impl TuiApp {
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
                self.agy_limits.error =
                    Some("Quota reads run in the TUI that owns this workspace.".into());
                return true;
            }
            return false;
        }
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
            let window = QuotaWindow::new(serde_json::from_value(fields).unwrap(), 100);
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
            let window = QuotaWindow::new(bucket, 100);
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
                .filter_map(|row| match row {
                    HarnessLimitsDetailRow::Text(line) => Some(line),
                    _ => None,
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
        assert!(limits.footer_entries(100).is_empty());
        assert!(details(&limits).contains("did not report the default model"));
        set_models(
            &mut limits,
            &["Orchestrator (Argon)", "GPT", "Claude", "Gemini", "Argon"],
        );
        assert_eq!(
            limits.footer_entries(100),
            ["Agy Argon unavailable", "Agy 3P wk 12", "Agy 5h <1%"]
        );
        set_models(&mut limits, &["Argon"]);
        assert_eq!(limits.footer_entries(100), ["Agy Argon unavailable"]);
        let text = details(&limits);
        assert!(text.contains("did not report the Argon quota group"));
        assert!(text.contains("\nGemini\n") && text.contains("\n3rdParty\n"));
        assert!(!text.contains("Unmatched"));
        set_models(&mut limits, &["Gemini", "future", "Argon", "future"]);
        assert_eq!(
            limits.footer_entries(100),
            ["Agy 5h <1%", "Agy Argon unavailable"]
        );
        assert_eq!(
            details(&limits).matches("Unmatched model: future").count(),
            1
        );
        limits.finish(Err("Invalid agy usage response.".into()), 150);
        assert_eq!(
            limits.footer_entries(200),
            ["Agy 5h <1% stale", "Agy Argon unavailable"]
        );
        assert!(details(&limits).contains("Stale balances"));
        let fewer = serde_json::from_value(json!({"quota": {
            "gemini-argon-wtu-weekly": {"disabled": true}
        }}))
        .unwrap();
        limits.finish(Ok(fewer), 200);
        set_models(&mut limits, &["Gemini", "Claude", "GPT", "Argon"]);
        assert_eq!(
            limits.footer_entries(200),
            [
                "Agy unavailable",
                "Agy 3P unavailable",
                "Agy Argon wk disabled"
            ]
        );
        let text = details(&limits);
        assert!(text.contains("did not report the Gemini quota group"));
        assert!(text.contains("did not report the 3rdParty quota group"));
        assert!(!text.contains("Stale") && !text.contains("warning"));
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
