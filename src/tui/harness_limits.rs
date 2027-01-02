use super::*;
mod antigravity;
mod claude;
pub(super) use claude::ClaudeLimits;
mod opencode;
mod relevance;
use crate::codex_app_server::{CodexAppServerMethodRejected, CodexAppServerMethodTimeout};
use crate::codex_process_pool::CodexProcessPool;
use crate::muse::usage::{Allowance, RefreshOutcome, UsageOutcome, Window};
use crate::rate_limits::{
    CODEX_FIVE_HOUR_WINDOW_MINS, CODEX_LIMITS_TIMEOUT, CODEX_WEEKLY_WINDOW_MINS, CodexResetCredits,
    CreditExpiry, ProviderRateLimitDetails, SelectedResetCredit, parse_codex_rate_limit_payload,
};
pub(super) use antigravity::AntigravityLimits;
pub(super) use opencode::OpenCodeLimits;
pub(super) use relevance::{LimitRelevance, QuotaModel, StepQuota};

pub(super) const HARNESS_LIMITS_REFRESH_INTERVAL: Duration = Duration::from_secs(300);
pub(super) const MUSE_LIMITS_REFRESH_INTERVAL: Duration = Duration::from_secs(120);
pub(super) const OWNER_LIMITS_UNAVAILABLE: &str =
    "Limits unavailable. Quota reads run in the TUI that owns this workspace.";
#[derive(Default)]
pub(super) struct CopilotLimits {
    generation: u64,
    due: bool,
    pending: bool,
    stale: bool,
    sample: Option<(Instant, String)>,
}
impl CopilotLimits {
    pub(super) fn open(&mut self) {
        if !self.pending {
            self.due = true;
        }
    }
    pub(super) fn service(
        &mut self,
        tx: &mpsc::UnboundedSender<TuiMessage>,
        shutdown: &tokio_util::sync::CancellationToken,
        temp_context: crate::repo_temp::ProbeTempContext,
    ) {
        if !std::mem::take(&mut self.due) {
            return;
        }
        self.generation += 1;
        self.pending = true;
        let generation = self.generation;
        let tx = tx.clone();
        let shutdown = shutdown.clone();
        tokio::spawn(async move {
            let result = tokio::select! {_=shutdown.cancelled()=>return, result=crate::acp::copilot::limits(&temp_context)=>result};
            let _ = tx.send(TuiMessage::Refresh(TuiRefreshMessage::CopilotLimits(
                generation, result,
            )));
        });
    }
    pub(super) fn finish(&mut self, generation: u64, result: Option<String>) -> bool {
        if self.pending && generation == self.generation {
            self.pending = false;
            self.stale = result.is_none();
            if let Some(value) = result {
                self.sample = Some((Instant::now(), value));
            }
            return true;
        }
        false
    }

    pub(super) fn footer_spans(&self, palette: ThemePalette) -> Vec<Span<'static>> {
        let mut spans = vec![Span::styled(
            "Copilot ".to_owned(),
            palette.footer_style(FooterTone::Muted),
        )];
        spans.extend(self.detail_row().into_line(palette, Style::default()).spans);
        spans
    }

    pub(super) fn detail_row(&self) -> HarnessLimitsDetailRow {
        let refresh = self.pending || self.due;
        match &self.sample {
            Some((at, text)) => {
                let base = format!("{text} · {}", relative_elapsed_text(at.elapsed()));
                if refresh {
                    HarnessLimitsDetailRow::Styled(vec![(
                        format!("{base} · refreshing"),
                        DetailTextStyle::Heading,
                    )])
                } else if self.stale {
                    HarnessLimitsDetailRow::Styled(vec![
                        (format!("{base} · "), DetailTextStyle::Heading),
                        ("stale".to_owned(), DetailTextStyle::Error),
                    ])
                } else {
                    HarnessLimitsDetailRow::Styled(vec![(base, DetailTextStyle::Heading)])
                }
            }
            None if refresh => HarnessLimitsDetailRow::Styled(vec![(
                "Refreshing account limits".to_owned(),
                DetailTextStyle::Heading,
            )]),
            None => HarnessLimitsDetailRow::Styled(vec![(
                "Account limits unavailable".to_owned(),
                DetailTextStyle::Error,
            )]),
        }
    }
}

#[cfg(test)]
impl CopilotLimits {
    pub(in crate::tui) fn set_state_for_test(
        &mut self,
        sample: Option<String>,
        pending: bool,
        due: bool,
        stale: bool,
    ) {
        self.sample = sample.map(|text| (Instant::now(), text));
        self.pending = pending;
        self.due = due;
        self.stale = stale;
    }
}
impl TuiApp {
    // Copilot follows the same live-demand rule as every other provider:
    // it is relevant only when the composer, an executing task, or an
    // active chat uses it (see `LimitRelevance::providers`).
    pub(super) fn copilot_overlay_direct(&self) -> bool {
        self.harness_limits_overlay.as_ref().is_some_and(|overlay| {
            matches!(overlay.view, LimitsView::Copilot | LimitsView::Overview)
        })
    }

    pub(super) fn claude_overlay_direct(&self) -> bool {
        self.harness_limits_overlay.as_ref().is_some_and(|overlay| {
            matches!(overlay.view, LimitsView::Claude | LimitsView::Overview)
        })
    }

    pub(super) fn muse_overlay_direct(&self) -> bool {
        self.harness_limits_overlay
            .as_ref()
            .is_some_and(|overlay| matches!(overlay.view, LimitsView::Muse | LimitsView::Overview))
    }
}
const LIMIT_STATIC_WARNING_PERCENT: f64 = 70.0;
const LIMIT_STATIC_ERROR_PERCENT: f64 = 90.0;
const LIMIT_PACE_WARNING_FLOOR_PERCENT: f64 = 10.0;
const LIMIT_PACE_ERROR_FLOOR_PERCENT: f64 = 20.0;
const LIMIT_PACE_WARNING_RATIO: f64 = 1.25;
const LIMIT_PACE_ERROR_RATIO: f64 = 1.5;
const SECONDS_PER_MINUTE: i128 = 60;
pub(super) const CODEX_ERROR_LINE_MAX_WIDTH: usize = 60;
const RESET_CREDIT_EXPIRY_DATE_FORMAT: &[time::format_description::FormatItem<'static>] =
    time::macros::format_description!("[month repr:short] [day padding:none], [year]");

#[derive(Debug, Clone, PartialEq)]
pub(super) struct HarnessLimitEntry {
    pub(super) harness: HarnessKind,
    pub(super) status: HarnessLimitStatus,
}

#[derive(Debug, Clone, PartialEq)]
pub(super) enum HarnessLimitStatus {
    CodexUsage(ProviderRateLimitDetails, i64),
    Stale(ProviderRateLimitDetails, i64, String),
    Error { message: String },
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct HarnessLimitsRefresh {
    pub(super) entries: Option<Vec<HarnessLimitEntry>>,
    pub(super) warning: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct CodexUsageWindow {
    detail_label: &'static str,
    footer_label: &'static str,
    duration_mins: u64,
    used_percent: f64,
    resets_at_epoch_secs: Option<i64>,
}

struct WindowValue {
    text: String,
    tone: FooterTone,
    expired: bool,
}

fn percent_style(tone: FooterTone) -> DetailTextStyle {
    match tone {
        FooterTone::Error => DetailTextStyle::Error,
        FooterTone::Warning => DetailTextStyle::Warning,
        _ => DetailTextStyle::Muted,
    }
}

impl WindowValue {
    fn new(used: f64, minutes: u64, reset: Option<i64>, limited: bool, at: i64, now: i64) -> Self {
        if reset.is_some_and(|end| end <= now) {
            return Self::expired();
        }
        let remaining = if limited { 0.0 } else { 100.0 - used };
        Self::active(remaining, used, minutes, reset, at)
    }

    fn expired() -> Self {
        Self {
            text: "reset".into(),
            tone: FooterTone::Muted,
            expired: true,
        }
    }

    fn active(remaining: f64, used: f64, minutes: u64, reset: Option<i64>, at: i64) -> Self {
        let text = match rounded_percent(remaining) {
            0 if remaining > 0.0 => "<1%".into(),
            n => format!("{n}%"),
        };
        let tone = limit_percent_tone(used, minutes, reset, remaining <= 0.0, at);
        Self {
            text,
            tone,
            expired: false,
        }
    }

    fn row(&self, prefix: String, width: usize, suffix: String) -> HarnessLimitsDetailRow {
        let padding = " ".repeat(width.saturating_sub(self.text.len()));
        HarnessLimitsDetailRow::Styled(vec![
            (prefix + &padding, DetailTextStyle::Normal),
            (self.text.clone(), percent_style(self.tone)),
            (suffix, DetailTextStyle::Normal),
        ])
    }
}

impl CodexUsageWindow {
    fn value(&self, limits: &ProviderRateLimitDetails, at: i64, now: i64) -> WindowValue {
        WindowValue::new(
            self.used_percent,
            self.duration_mins,
            self.resets_at_epoch_secs,
            limits.explicit_reached,
            at,
            now,
        )
    }
}

struct MuseUsageWindow<'a> {
    detail_label: String,
    footer_label: String,
    duration_mins: u64,
    window: &'a Window,
}

fn muse_duration_label(duration_mins: u64) -> String {
    if duration_mins == CODEX_FIVE_HOUR_WINDOW_MINS {
        "5h".to_owned()
    } else if duration_mins.is_multiple_of(60) {
        format!("{}h", duration_mins / 60)
    } else {
        format!("{duration_mins}m")
    }
}

fn muse_usage_windows(allowance: &Allowance) -> impl Iterator<Item = MuseUsageWindow<'_>> {
    [(allowance.five_hour(), true), (allowance.weekly(), false)]
        .into_iter()
        .filter_map(|(window, five_hour)| {
            let window = window?;
            let (detail_label, footer_label, duration_mins) = if five_hour {
                let duration_mins = window
                    .duration_mins()
                    .unwrap_or(CODEX_FIVE_HOUR_WINDOW_MINS);
                let label = muse_duration_label(duration_mins);
                (label.clone(), label, duration_mins)
            } else {
                let duration_mins = window.duration_mins().unwrap_or(CODEX_WEEKLY_WINDOW_MINS);
                ("weekly".to_owned(), "wk".to_owned(), duration_mins)
            };
            Some(MuseUsageWindow {
                detail_label,
                footer_label,
                duration_mins,
                window,
            })
        })
}

impl MuseUsageWindow<'_> {
    // Round the interval once, keeping positive fractions of a second active.
    fn seconds_left(&self, reference_ms: i64) -> i64 {
        let ms = self.window.resets_at_ms().saturating_sub(reference_ms);
        if ms <= 0 { 0 } else { 1 + (ms - 1) / 1000 }
    }

    fn active_at(&self, sample_ms: i64, now_ms: i64) -> bool {
        self.window.resets_at_ms() > now_ms.max(sample_ms)
    }

    fn value(&self, sample_ms: i64, now_ms: i64) -> WindowValue {
        if !self.active_at(sample_ms, now_ms) {
            return WindowValue::expired();
        }
        let used = self.window.used_percent();
        let remaining = (100.0 - used).max(0.0);
        WindowValue::active(
            remaining,
            used,
            self.duration_mins,
            Some(self.seconds_left(sample_ms)),
            0,
        )
    }
}

fn window_detail_row(
    detail_label: &str,
    value: &WindowValue,
    reset_epoch_secs: Option<i64>,
    now_epoch_secs: i64,
) -> HarnessLimitsDetailRow {
    let suffix = if value.expired {
        String::new()
    } else {
        format!(
            " left  {}",
            reset_detail_text(reset_epoch_secs, now_epoch_secs)
        )
    };
    value.row(format!("  {detail_label:<6} "), 4, suffix)
}

fn codex_usage_windows(limits: &ProviderRateLimitDetails) -> Vec<CodexUsageWindow> {
    [
        (
            limits.codex_five_hour_window(),
            "5h",
            "5h",
            CODEX_FIVE_HOUR_WINDOW_MINS,
        ),
        (
            limits.codex_weekly_window(),
            "weekly",
            "wk",
            CODEX_WEEKLY_WINDOW_MINS,
        ),
    ]
    .into_iter()
    .filter_map(|(window, detail_label, footer_label, duration_mins)| {
        let window = window?;
        Some(CodexUsageWindow {
            detail_label,
            footer_label,
            duration_mins,
            used_percent: window.used_percent,
            resets_at_epoch_secs: window.resets_at_epoch_secs,
        })
    })
    .collect()
}

pub(super) async fn refresh_harness_limits(
    base: Utf8PathBuf,
    include_codex: bool,
) -> HarnessLimitsRefresh {
    refresh_harness_limits_with_snapshot(base, None, include_codex).await
}

async fn refresh_harness_limits_with_snapshot(
    base: Utf8PathBuf,
    mut snapshot: Option<HarnessLimitStatus>,
    include_codex: bool,
) -> HarnessLimitsRefresh {
    let (mut harnesses, warning) = configured_role_harnesses(&base);
    if include_codex && warning.is_none() && !harnesses.contains(&HarnessKind::Codex) {
        harnesses.push(HarnessKind::Codex);
    }
    let mut entries = Vec::new();
    for harness in harnesses {
        let status = match harness.real_kind() {
            HarnessKind::Codex => match snapshot.take() {
                Some(status) => status,
                None => read_codex_limit_status(|| collect_codex_limits(&base)).await,
            },
            HarnessKind::Antigravity
            | HarnessKind::Copilot
            | HarnessKind::OpenCode
            | HarnessKind::Muse
            | HarnessKind::Claude => continue,
            HarnessKind::FakeCodex
            | HarnessKind::FakeAntigravity
            | HarnessKind::FakeOpenCode
            | HarnessKind::FakeCopilot
            | HarnessKind::FakeMuse => {
                unreachable!("real_kind normalizes fake harness variants")
            }
        };
        entries.push(HarnessLimitEntry { harness, status });
    }
    HarnessLimitsRefresh {
        entries: Some(entries),
        warning,
    }
}

async fn read_codex_limit_status<Read, ReadFuture>(read: Read) -> HarnessLimitStatus
where
    Read: FnOnce() -> ReadFuture,
    ReadFuture: std::future::Future<Output = Result<ProviderRateLimitDetails>>,
{
    match read().await {
        Ok(limits) => HarnessLimitStatus::CodexUsage(limits, current_epoch_secs()),
        Err(error) => HarnessLimitStatus::Error {
            message: format!("{error:#}"),
        },
    }
}

pub(super) fn configured_role_harnesses(base: &Utf8Path) -> (Vec<HarnessKind>, Option<String>) {
    if let Err(error) = crate::runtime_config::check_launch_harness_settings(base) {
        return (Vec::new(), Some(error.to_string()));
    }
    let (config, warning) = load_forgra_config(base);
    let mut seen = BTreeSet::new();
    let mut harnesses = Vec::new();
    for info in HARNESS_ROLE_INFOS {
        let harness = profile_for_role_or_default(&config, info.role)
            .harness
            .real_kind();
        if seen.insert(harness) {
            harnesses.push(harness);
        }
    }
    (harnesses, warning)
}

pub(super) fn harness_limits_footer(
    entries: &[HarnessLimitEntry],
    pending: bool,
) -> Option<(String, FooterTone)> {
    harness_limits_footer_at(entries, pending, current_epoch_secs())
}

pub(super) fn harness_limits_footer_spans(
    entries: &[HarnessLimitEntry],
    pending: bool,
    palette: ThemePalette,
) -> Option<Vec<Span<'static>>> {
    harness_limits_footer_spans_at(entries, pending, palette, current_epoch_secs())
}

pub(super) fn harness_limits_footer_spans_at(
    entries: &[HarnessLimitEntry],
    pending: bool,
    palette: ThemePalette,
    now_epoch_secs: i64,
) -> Option<Vec<Span<'static>>> {
    harness_limits_footer_segments(entries, pending, now_epoch_secs).map(|segments| {
        segments
            .into_iter()
            .map(|segment| Span::styled(segment.text, palette.footer_style(segment.tone)))
            .collect()
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DetailTextStyle {
    Normal,
    Muted,
    Heading,
    Warning,
    Error,
}

pub(super) enum HarnessLimitsDetailRow {
    Text(String),
    Styled(Vec<(String, DetailTextStyle)>),
    ResetCredits { known_empty: bool },
}

impl HarnessLimitsDetailRow {
    pub(super) fn into_line(self, palette: ThemePalette, button_style: Style) -> Line<'static> {
        let heading = Style::default()
            .fg(palette.accent)
            .add_modifier(Modifier::BOLD);
        match self {
            Self::ResetCredits { known_empty: true } => {
                Line::from(Span::styled("No Reset Credits", heading))
            }
            Self::ResetCredits { known_empty: false } => Line::from(vec![
                Span::styled("Reset Credits", heading),
                Span::raw("  "),
                Span::styled(BANKED_RESET_BUTTON, button_style),
            ]),
            Self::Styled(segments) => Line::from(
                segments
                    .into_iter()
                    .map(|(text, style)| {
                        let style = match style {
                            DetailTextStyle::Normal => palette.text_style(),
                            DetailTextStyle::Muted => palette.footer_style(FooterTone::Muted),
                            DetailTextStyle::Heading => heading,
                            DetailTextStyle::Warning => palette.footer_style(FooterTone::Warning),
                            DetailTextStyle::Error => palette.footer_style(FooterTone::Error),
                        };
                        Span::styled(text, style)
                    })
                    .collect::<Vec<_>>(),
            ),
            Self::Text(text) => {
                let style = if text.is_empty() {
                    Style::default()
                } else if text == "refreshing" || text.starts_with("warning:") {
                    palette.footer_style(FooterTone::Warning)
                } else if text.trim_start().starts_with("error:")
                    || text.trim_start() == "Rate Limit Reached"
                {
                    palette.footer_style(FooterTone::Error)
                } else if !text.starts_with(' ') && !text.contains(':') {
                    heading
                } else {
                    palette.text_style()
                };
                Line::from(Span::styled(text, style))
            }
        }
    }
}

pub(super) fn harness_limits_detail_rows(
    entries: &[HarnessLimitEntry],
    pending: bool,
    last_refresh_elapsed: Option<Duration>,
    warning: Option<&str>,
) -> Vec<HarnessLimitsDetailRow> {
    harness_limits_detail_rows_at(
        entries,
        pending,
        last_refresh_elapsed,
        warning,
        current_epoch_secs(),
    )
}

fn harness_limits_detail_rows_at(
    entries: &[HarnessLimitEntry],
    pending: bool,
    last_refresh_elapsed: Option<Duration>,
    warning: Option<&str>,
    now_epoch_secs: i64,
) -> Vec<HarnessLimitsDetailRow> {
    use HarnessLimitsDetailRow::Text;

    let mut lines = Vec::new();
    if pending {
        lines.push(Text("refreshing".to_owned()));
    } else if entries.is_empty() {
        lines.push(Text("not refreshed".to_owned()));
    }
    if let Some(elapsed) = last_refresh_elapsed
        && !entries
            .iter()
            .any(|e| matches!(e.status, HarnessLimitStatus::Stale(..)))
    {
        lines.push(Text(format!(
            "Refreshed: {}",
            relative_elapsed_text(elapsed)
        )));
    }
    if let Some(warning) = warning.filter(|warning| !warning.trim().is_empty()) {
        lines.push(Text(format!("warning: {warning}")));
    }
    if entries.is_empty() && pending {
        lines.push(Text("loading harness limits".to_owned()));
    }
    if !lines.is_empty() {
        lines.push(Text(String::new()));
    }
    for (index, entry) in entries.iter().enumerate() {
        if index > 0 {
            lines.push(Text(String::new()));
        }
        lines.push(Text(harness_limit_detail_header(entry.harness).to_owned()));
        lines.extend(harness_limit_detail_rows_for_entry(entry, now_epoch_secs));
    }
    lines
}

fn codex_error_rows(message: &str) -> Vec<HarnessLimitsDetailRow> {
    let logical_lines: Vec<&str> = if message.is_empty() {
        vec![""]
    } else {
        message.lines().collect()
    };
    logical_lines
        .into_iter()
        .enumerate()
        .flat_map(|(index, logical)| {
            let text = if index == 0 {
                format!("  error: {logical}")
            } else {
                format!("  {logical}")
            };
            soft_wrap_line(&Line::from(text), CODEX_ERROR_LINE_MAX_WIDTH as u16)
                .into_iter()
                .map(|wrapped| {
                    let content: String = wrapped
                        .spans
                        .iter()
                        .map(|span| span.content.as_ref())
                        .collect();
                    HarnessLimitsDetailRow::Styled(vec![(content, DetailTextStyle::Error)])
                })
        })
        .collect()
}

fn harness_limit_detail_rows_for_entry(
    entry: &HarnessLimitEntry,
    now_epoch_secs: i64,
) -> Vec<HarnessLimitsDetailRow> {
    use HarnessLimitsDetailRow::{ResetCredits, Text};

    let mut lines = Vec::new();
    let is_codex = entry.harness.real_kind() == HarnessKind::Codex;
    let shows_error = matches!(
        entry.status,
        HarnessLimitStatus::Error { .. } | HarnessLimitStatus::Stale(..)
    );
    let reset_credits = match &entry.status {
        HarnessLimitStatus::CodexUsage(limits, at) | HarnessLimitStatus::Stale(limits, at, _) => {
            if let HarnessLimitStatus::Stale(_, _, message) = &entry.status {
                lines.push(Text(format!(
                    "  stale: sampled {}",
                    relative_epoch_text(*at, now_epoch_secs)
                )));
                if is_codex {
                    lines.extend(codex_error_rows(message));
                } else {
                    lines.push(Text(format!("  error: {message}")));
                }
            }
            let windows = codex_usage_windows(limits);
            let mut reached = windows.is_empty() && limits.explicit_reached;
            for window in windows {
                let value = window.value(limits, *at, now_epoch_secs);
                reached |=
                    !value.expired && (limits.explicit_reached || window.used_percent >= 100.0);
                lines.push(window_detail_row(
                    window.detail_label,
                    &value,
                    window.resets_at_epoch_secs,
                    now_epoch_secs,
                ));
            }
            if reached {
                lines.push(Text("  Rate Limit Reached".to_owned()));
            }
            Some(&limits.reset_credits)
        }
        HarnessLimitStatus::Error { message } => {
            if is_codex {
                lines.extend(codex_error_rows(message));
            } else {
                lines.push(Text(format!("  error: {message}")));
            }
            None
        }
    };
    if is_codex && !shows_error {
        let known_empty = reset_credits.is_some_and(CodexResetCredits::is_known_empty);
        lines.push(ResetCredits { known_empty });
        if let Some(credits) = reset_credits
            && !known_empty
        {
            for expiry in credits.expiries_at_epoch_secs() {
                lines.push(Text(format!(
                    "  expires {} ({})",
                    reset_credit_expiry_date_text(expiry),
                    relative_epoch_text(expiry, now_epoch_secs)
                )));
            }
        }
    }
    lines
}

pub(super) const BANKED_RESET_BUTTON: &str = "[ Use banked reset ]";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct BankedResetConfirmation {
    pub(super) credit: SelectedResetCredit,
    pub(super) message: String,
    pub(super) focus: ConfirmationButton,
    pub(super) message_scroll: usize,
    pub(super) hits: Vec<ConfirmationButtonHit>,
}

impl TuiApp {
    pub(super) fn retain_failed_codex_sample(&self, entries: &mut [HarnessLimitEntry]) {
        for entry in entries {
            if let HarnessLimitStatus::Error { message } = &entry.status
                && let Some(previous) = self
                    .harness_limits
                    .iter()
                    .find(|old| old.harness == entry.harness)
                && let HarnessLimitStatus::CodexUsage(details, at)
                | HarnessLimitStatus::Stale(details, at, _) = &previous.status
            {
                entry.status = HarnessLimitStatus::Stale(details.clone(), *at, message.clone());
            }
        }
    }

    pub(super) fn next_limit_reset(&self, now: Instant) -> Option<Instant> {
        let codex = self
            .harness_limits
            .iter()
            .filter_map(|entry| match &entry.status {
                HarnessLimitStatus::CodexUsage(details, _)
                | HarnessLimitStatus::Stale(details, ..) => Some(details),
                _ => None,
            })
            .flat_map(|details| {
                [
                    details.codex_five_hour_window(),
                    details.codex_weekly_window(),
                ]
            })
            .flatten()
            .filter_map(|w| w.resets_at_epoch_secs);
        let wall = OffsetDateTime::now_utc();
        let muse = self.muse_limits.resets_at_ms().filter_map(|ms| {
            OffsetDateTime::from_unix_timestamp_nanos(i128::from(ms) * 1_000_000).ok()
        });
        codex
            .chain(self.opencode_limits.resets())
            .chain(self.agy_limits.resets())
            .chain(self.claude_limits.resets())
            .filter_map(|secs| OffsetDateTime::from_unix_timestamp(secs).ok())
            .chain(muse)
            .filter(|reset| *reset > wall)
            .filter_map(|reset| now.checked_add((reset - wall).try_into().ok()?))
            .min()
    }

    fn has_current_codex_windows(&self) -> bool {
        let now = current_epoch_secs();
        self.harness_limits.iter().any(|entry| {
            let HarnessLimitStatus::CodexUsage(limits, _) = &entry.status else {
                return false;
            };
            let windows = codex_usage_windows(limits);
            (limits.is_reached() || !windows.is_empty())
                && windows
                    .iter()
                    .all(|window| window.resets_at_epoch_secs.is_none_or(|reset| reset > now))
        })
    }

    pub(super) fn codex_limits_need_refresh(&self) -> bool {
        self.harness_limits_last_refresh
            .is_none_or(|last| last.elapsed() >= HARNESS_LIMITS_REFRESH_INTERVAL)
            || !self.has_current_codex_windows()
    }

    pub(super) fn muse_limits_detail_rows(&self, now_ms: i64) -> Vec<HarnessLimitsDetailRow> {
        use HarnessLimitsDetailRow::Text;

        if !self.owns_workspace() {
            return vec![Text(OWNER_LIMITS_UNAVAILABLE.into())];
        }
        if !self.limit_relevance.muse && !self.muse_overlay_direct() {
            return vec![Text("Muse unavailable".into())];
        }
        self.muse_limits.detail_rows_at(now_ms)
    }

    pub(super) fn codex_overview_rows(
        &self,
        read_due: bool,
        now: i64,
    ) -> Vec<HarnessLimitsDetailRow> {
        use HarnessLimitsDetailRow::{ResetCredits, Text};

        let mut rows = vec![Text("Codex Usage".into())];
        let entry = self
            .harness_limits
            .iter()
            .find(|entry| entry.harness.real_kind() == HarnessKind::Codex);
        if !self.owns_workspace() {
            rows.push(Text(OWNER_LIMITS_UNAVAILABLE.into()));
        } else if self.harness_limits_pending || read_due {
            rows.push(Text("refreshing".into()));
        } else if entry.is_none() {
            rows.push(Text("limits unavailable".into()));
        }
        if let Some(warning) = self
            .harness_limits_warning
            .as_deref()
            .filter(|warning| !warning.trim().is_empty())
        {
            rows.push(Text(format!("warning: {warning}")));
        }
        if let Some(entry) = entry {
            if let Some(last) = self.harness_limits_last_refresh
                && !matches!(entry.status, HarnessLimitStatus::Stale(..))
            {
                rows.push(Text(format!(
                    "Refreshed: {}",
                    relative_elapsed_text(last.elapsed())
                )));
            }
            rows.extend(harness_limit_detail_rows_for_entry(entry, now));
        } else {
            rows.push(ResetCredits { known_empty: false });
        }
        rows
    }

    pub(super) fn has_current_weekly_sample(&self) -> bool {
        let now = current_epoch_secs();
        self.harness_limits.iter().any(|entry| {
            let HarnessLimitStatus::CodexUsage(details, _) = &entry.status else {
                return false;
            };
            details
                .codex_weekly_window()
                .is_some_and(|weekly| weekly.resets_at_epoch_secs.is_none_or(|reset| reset > now))
        })
    }

    pub(super) fn banked_reset_choice(&self) -> Result<(f64, SelectedResetCredit), &'static str> {
        if self.harness_limits_pending {
            return Err("Refreshing limits…");
        }
        if !self.owns_workspace() {
            return Err("Another TUI owns this workspace.");
        }
        self.harness_limits
            .iter()
            .find_map(|entry| match &entry.status {
                HarnessLimitStatus::CodexUsage(limits, _) => Some(limits),
                _ => None,
            })
            .ok_or("Weekly allowance is unknown.")?
            .banked_reset(OffsetDateTime::now_utc())
    }

    pub(super) fn confirm_banked_reset(&mut self) {
        let Ok((remaining, credit)) = self.banked_reset_choice() else {
            return;
        };
        let Some(overlay) = &mut self.harness_limits_overlay else {
            return;
        };
        if !matches!(overlay.view, LimitsView::Codex | LimitsView::Overview) {
            return;
        }
        let expiry = match credit.expiry {
            CreditExpiry::At(at) => format!(
                "Expires {}",
                at.format(&time::format_description::well_known::Rfc3339)
                    .unwrap_or_else(|_| at.to_string())
            ),
            CreditExpiry::Never => "Credit does not expire".to_owned(),
        };
        overlay.confirmation = Some(BankedResetConfirmation {
            credit,
            message: format!("Use one banked reset?\nWeekly remaining: {remaining:.2}%\n{expiry}"),
            focus: ConfirmationButton::Cancel,
            message_scroll: 0,
            hits: Vec::new(),
        });
    }

    pub(super) fn confirming_banked_reset(&self) -> bool {
        self.harness_limits_overlay
            .as_ref()
            .is_some_and(|overlay| overlay.confirmation.is_some())
    }

    pub(super) fn finish_banked_reset_confirmation(
        &mut self,
        button: ConfirmationButton,
        tx: &mpsc::UnboundedSender<TuiMessage>,
    ) {
        let Some(confirmation) = self
            .harness_limits_overlay
            .as_mut()
            .and_then(|overlay| overlay.confirmation.take())
        else {
            return;
        };
        if button == ConfirmationButton::Cancel
            || !self.ensure_workspace_owner("use a banked reset")
            || !self.has_current_weekly_sample()
        {
            return;
        }
        let generation = self.begin_harness_limits_refresh();
        self.banked_reset_message = Some("Checking the selected reset credit…".to_owned());
        let base = self.state_dir.clone();
        let tx = tx.clone();
        tokio::spawn(async move {
            let (message, snapshot, applied) = match recheck_and_consume(
                &base,
                &confirmation.credit,
                CODEX_LIMITS_TIMEOUT,
            )
            .await
            {
                Ok((message, snapshot, applied)) => (
                    message,
                    snapshot
                        .map(|limits| HarnessLimitStatus::CodexUsage(limits, current_epoch_secs())),
                    applied,
                ),
                Err(error) => (
                    format!("Could not verify the reset credit: {error:#}"),
                    error
                        .is::<tokio::time::error::Elapsed>()
                        .then(|| HarnessLimitStatus::Error {
                            message: format!("{error:#}"),
                        }),
                    false,
                ),
            };
            let _ = tx.send(TuiMessage::Refresh(TuiRefreshMessage::BankedResetOutcome {
                message,
                applied,
            }));
            let refresh = refresh_harness_limits_with_snapshot(base, snapshot, true).await;
            let _ = tx.send(TuiMessage::Refresh(TuiRefreshMessage::HarnessLimits(
                generation, refresh,
            )));
        });
    }
}

async fn recheck_and_consume(
    base: &Utf8Path,
    confirmed: &SelectedResetCredit,
    timeout: Duration,
) -> Result<(String, Option<ProviderRateLimitDetails>, bool)> {
    crate::runtime_config::check_launch_harness_settings(base)?;
    let mut client = limits_worker(base).await?;
    client.initialize().await?;
    let snapshot = parse_codex_rate_limit_payload(&client.read_rate_limits(timeout).await?)?;
    if !snapshot
        .banked_reset(OffsetDateTime::now_utc())
        .is_ok_and(|(_, credit)| credit == *confirmed)
    {
        return Ok((
            "Limits or credit selection changed. Review the updated balance.".to_owned(),
            Some(snapshot),
            false,
        ));
    }
    let response = client
        .consume_reset_credit(confirmed.id.clone(), Uuid::new_v4(), timeout)
        .await;
    let message = match response {
        Ok(value) => match value.get("outcome").and_then(serde_json::Value::as_str) {
            Some("reset") => return Ok(("Reset applied.".to_owned(), None, true)),
            Some("nothingToReset") => "No rate-limit window was eligible for a reset.".to_owned(),
            Some("noCredit") => "The provider reported no available reset credit.".to_owned(),
            Some("alreadyRedeemed") => "This reset was already redeemed.".to_owned(),
            Some(other) => format!("Provider returned an unknown reset outcome: {other}"),
            None => "Reset outcome unknown: the provider response omitted the outcome.".to_owned(),
        },
        Err(error) if error.is::<CodexAppServerMethodTimeout>() => {
            "Reset request timed out. The outcome is unknown.".to_owned()
        }
        Err(error) if error.is::<CodexAppServerMethodRejected>() => {
            format!("Reset request rejected: {error:#}")
        }
        Err(error) => format!("Reset outcome is unknown: {error:#}"),
    };
    Ok((message, None, false))
}

fn push_codex_footer_segments(
    segments: &mut Vec<HarnessLimitFooterSegment>,
    entry: &HarnessLimitEntry,
    limits: &ProviderRateLimitDetails,
    at: i64,
    now_epoch_secs: i64,
) {
    let windows = codex_usage_windows(limits);
    if windows.is_empty() {
        if limits.is_reached() {
            segments.push(HarnessLimitFooterSegment {
                text: format!("{} Rate Limit Reached", harness_limit_label(entry.harness)),
                tone: FooterTone::Error,
            });
        } else {
            segments.push(HarnessLimitFooterSegment {
                text: format!("{} unavailable", harness_limit_label(entry.harness)),
                tone: FooterTone::Error,
            });
        }
        return;
    }

    for (index, window) in windows.into_iter().enumerate() {
        let label = if index == 0 {
            format!(
                "{} {} ",
                harness_limit_label(entry.harness),
                window.footer_label
            )
        } else {
            format!(" {} ", window.footer_label)
        };
        segments.push(HarnessLimitFooterSegment {
            text: label,
            tone: FooterTone::Muted,
        });
        let value = window.value(limits, at, now_epoch_secs);
        segments.push(HarnessLimitFooterSegment {
            text: value.text,
            tone: value.tone,
        });
    }
}

fn harness_limit_detail_header(harness: HarnessKind) -> &'static str {
    if harness.real_kind() == HarnessKind::Codex {
        "Codex Usage"
    } else {
        harness_limit_label(harness)
    }
}

fn reset_detail_text(resets_at_epoch_secs: Option<i64>, now_epoch_secs: i64) -> String {
    resets_at_epoch_secs.map_or_else(
        || "reset unavailable".to_owned(),
        |resets_at| format!("resets {}", relative_epoch_text(resets_at, now_epoch_secs)),
    )
}

fn reset_credit_expiry_date_text(expires_at_epoch_secs: i64) -> String {
    let Ok(utc_time) = OffsetDateTime::from_unix_timestamp(expires_at_epoch_secs) else {
        return format!("epoch {expires_at_epoch_secs}");
    };
    let display_time = time::UtcOffset::current_local_offset()
        .map(|offset| utc_time.to_offset(offset))
        .unwrap_or(utc_time);
    display_time
        .format(RESET_CREDIT_EXPIRY_DATE_FORMAT)
        .unwrap_or_else(|_| utc_time.date().to_string())
}

fn relative_epoch_text(target_epoch_secs: i64, now_epoch_secs: i64) -> String {
    let delta = target_epoch_secs.saturating_sub(now_epoch_secs);
    if delta == 0 {
        return "now".to_owned();
    }
    let duration = compact_relative_duration(delta.unsigned_abs());
    if delta > 0 {
        format!("in {duration}")
    } else {
        format!("{duration} ago")
    }
}

fn relative_elapsed_text(elapsed: Duration) -> String {
    let seconds = elapsed.as_secs();
    if seconds < 60 {
        "just now".to_owned()
    } else {
        format!("{} ago", compact_relative_duration(seconds))
    }
}

fn compact_relative_duration(seconds: u64) -> String {
    let minutes = seconds / 60;
    if minutes == 0 {
        return "<1m".to_owned();
    }
    if minutes < 60 {
        return format!("{minutes}m");
    }
    let hours = minutes / 60;
    let remaining_minutes = minutes % 60;
    if hours < 24 {
        if remaining_minutes == 0 {
            format!("{hours}h")
        } else {
            format!("{hours}h {remaining_minutes}m")
        }
    } else {
        let days = hours / 24;
        let remaining_hours = hours % 24;
        if remaining_hours == 0 {
            format!("{days}d")
        } else {
            format!("{days}d {remaining_hours}h")
        }
    }
}

fn harness_limits_footer_at(
    entries: &[HarnessLimitEntry],
    pending: bool,
    now_epoch_secs: i64,
) -> Option<(String, FooterTone)> {
    let segments = harness_limits_footer_segments(entries, pending, now_epoch_secs)?;
    let text = segments
        .iter()
        .map(|segment| segment.text.as_str())
        .collect::<String>();
    let initial_tone = if pending {
        FooterTone::Warning
    } else {
        FooterTone::Muted
    };
    let tone = segments.iter().fold(initial_tone, |tone, segment| {
        most_severe_footer_tone(tone, segment.tone)
    });
    Some((text, tone))
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct HarnessLimitFooterSegment {
    text: String,
    tone: FooterTone,
}

fn harness_limits_footer_segments(
    entries: &[HarnessLimitEntry],
    pending: bool,
    now_epoch_secs: i64,
) -> Option<Vec<HarnessLimitFooterSegment>> {
    if entries.is_empty() {
        return pending.then(|| {
            vec![HarnessLimitFooterSegment {
                text: "Codex loading".to_owned(),
                tone: FooterTone::Warning,
            }]
        });
    }
    let mut segments = Vec::new();
    for (index, entry) in entries.iter().enumerate() {
        if index > 0 {
            segments.push(HarnessLimitFooterSegment {
                text: "; ".to_owned(),
                tone: FooterTone::Muted,
            });
        }
        match &entry.status {
            HarnessLimitStatus::CodexUsage(limits, at)
            | HarnessLimitStatus::Stale(limits, at, _) => {
                push_codex_footer_segments(&mut segments, entry, limits, *at, now_epoch_secs);
                if matches!(entry.status, HarnessLimitStatus::Stale(..)) {
                    segments.push(HarnessLimitFooterSegment {
                        text: " stale".into(),
                        tone: FooterTone::Muted,
                    });
                }
            }
            HarnessLimitStatus::Error { .. } => {
                segments.push(HarnessLimitFooterSegment {
                    text: format!("{} unavailable", harness_limit_label(entry.harness)),
                    tone: FooterTone::Error,
                });
            }
        }
    }
    Some(segments)
}

pub(super) fn limit_percent_tone(
    used_percent: f64,
    window_duration_mins: u64,
    resets_at_epoch_secs: Option<i64>,
    rate_limit_reached: bool,
    now_epoch_secs: i64,
) -> FooterTone {
    if rate_limit_reached {
        return FooterTone::Error;
    }
    let Some(resets_at_epoch_secs) = resets_at_epoch_secs else {
        return static_limit_percent_tone(used_percent);
    };
    pace_aware_limit_percent_tone(
        used_percent,
        window_duration_mins,
        resets_at_epoch_secs,
        now_epoch_secs,
    )
}

fn static_limit_percent_tone(used_percent: f64) -> FooterTone {
    if used_percent >= LIMIT_STATIC_ERROR_PERCENT {
        FooterTone::Error
    } else if used_percent >= LIMIT_STATIC_WARNING_PERCENT {
        FooterTone::Warning
    } else {
        FooterTone::Muted
    }
}

fn pace_aware_limit_percent_tone(
    used_percent: f64,
    window_duration_mins: u64,
    resets_at_epoch_secs: i64,
    now_epoch_secs: i64,
) -> FooterTone {
    let duration_secs = i128::from(window_duration_mins).saturating_mul(SECONDS_PER_MINUTE);
    if duration_secs == 0 {
        return static_limit_percent_tone(used_percent);
    }
    let remaining_secs = i128::from(resets_at_epoch_secs) - i128::from(now_epoch_secs);
    if remaining_secs <= 0 || remaining_secs > duration_secs {
        return static_limit_percent_tone(used_percent);
    }
    let elapsed = (duration_secs - remaining_secs) as f64;
    let consumed = used_percent * duration_secs as f64;
    if used_percent >= LIMIT_PACE_ERROR_FLOOR_PERCENT
        && consumed >= elapsed * 100.0 * LIMIT_PACE_ERROR_RATIO
    {
        FooterTone::Error
    } else if used_percent >= LIMIT_PACE_WARNING_FLOOR_PERCENT
        && consumed >= elapsed * 100.0 * LIMIT_PACE_WARNING_RATIO
    {
        FooterTone::Warning
    } else {
        FooterTone::Muted
    }
}

fn most_severe_footer_tone(current: FooterTone, candidate: FooterTone) -> FooterTone {
    if footer_tone_severity(candidate) > footer_tone_severity(current) {
        candidate
    } else {
        current
    }
}

fn footer_tone_severity(tone: FooterTone) -> u8 {
    match tone {
        FooterTone::Error => 3,
        FooterTone::Warning => 2,
        FooterTone::Success | FooterTone::Accent => 1,
        FooterTone::Muted => 0,
    }
}

async fn limits_worker(base: &Utf8Path) -> Result<crate::codex_process_pool::CodexPooledClient> {
    tokio::time::timeout(
        CODEX_LIMITS_TIMEOUT,
        CodexProcessPool::global().borrow(base),
    )
    .await
    .context("Timed out waiting for the Codex limits worker")?
}

async fn collect_codex_limits(base: &Utf8Path) -> Result<ProviderRateLimitDetails> {
    let mut client = limits_worker(base).await?;
    client.initialize().await?;
    let value = client.read_rate_limits(CODEX_LIMITS_TIMEOUT).await?;
    parse_codex_rate_limit_payload(&value)
}

fn rounded_percent(value: f64) -> u32 {
    value.round().clamp(0.0, 100.0) as u32
}

fn current_epoch_secs() -> i64 {
    OffsetDateTime::now_utc().unix_timestamp()
}

fn harness_limit_label(harness: HarnessKind) -> &'static str {
    harness.real_kind().display_name()
}

const MUSE_NO_USAGE_EXPLANATION: &str =
    "Muse hasn’t reported usage. This can happen before first use in a new window.";
const MUSE_NO_USAGE_FOOTER: &str = "Muse · no usage reported";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum MuseLimitsOutcome {
    #[default]
    Unavailable,
    Reading,
    NoUsage,
}

#[derive(Default)]
pub(super) struct MuseLimits {
    generation: u64,
    pending: bool,
    outcome: MuseLimitsOutcome,
    snapshot: Option<crate::muse::usage::Allowance>,
    pub(super) next: Option<Instant>,
    last_live_observed: Option<Instant>,
    explicit_refresh_requested: bool,
}
impl MuseLimits {
    pub(super) fn from_cached(snapshot: Option<Allowance>) -> Self {
        match snapshot {
            Some(snapshot) => Self {
                snapshot: Some(snapshot),
                outcome: MuseLimitsOutcome::Reading,
                ..Default::default()
            },
            None => Self::default(),
        }
    }
    pub(super) fn invalidate(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.pending = false;
        self.next = None;
    }
    pub(super) fn shows_in(&self, view: LimitsView) -> bool {
        matches!(view, LimitsView::Overview | LimitsView::Muse)
    }
    fn has_fresh_live_reading(&self, now: Instant, now_ms: i64) -> bool {
        self.outcome == MuseLimitsOutcome::Reading
            && self
                .last_live_observed
                .is_some_and(|at| now.saturating_duration_since(at) < MUSE_LIMITS_REFRESH_INTERVAL)
            && self.snapshot.as_ref().is_some_and(|snapshot| {
                snapshot.tier().is_some()
                    && !snapshot.stale(now_ms)
                    && snapshot.has_active_window(now_ms)
                    && muse_usage_windows(snapshot)
                        .all(|window| window.active_at(snapshot.as_of_ms(), now_ms))
            })
    }
    pub(super) fn on_open(&mut self, now_ms: i64) {
        if self.pending {
            return;
        }
        let needs_refresh = self.is_stale(now_ms)
            || self.outcome != MuseLimitsOutcome::Reading
            || self.snapshot.as_ref().is_none_or(|snapshot| {
                (self.last_live_observed.is_some() && snapshot.tier().is_none())
                    || !snapshot.has_active_window(now_ms)
                    || muse_usage_windows(snapshot)
                        .any(|window| !window.active_at(snapshot.as_of_ms(), now_ms))
            });
        if needs_refresh {
            self.explicit_refresh_requested = true;
            self.next = None;
        }
    }
    #[cfg(test)]
    pub(super) fn service(
        &mut self,
        tx: &mpsc::UnboundedSender<TuiMessage>,
        now: Instant,
        shutdown: &tokio_util::sync::CancellationToken,
    ) -> bool {
        self.service_with_temp_context(
            tx,
            now,
            shutdown,
            crate::repo_temp::ProbeTempContext::none(),
        )
    }
    pub(super) fn service_with_temp_context(
        &mut self,
        tx: &mpsc::UnboundedSender<TuiMessage>,
        now: Instant,
        shutdown: &tokio_util::sync::CancellationToken,
        temp_context: crate::repo_temp::ProbeTempContext,
    ) -> bool {
        self.service_at(tx, now, crate::muse::usage::now(), shutdown, temp_context)
    }
    fn service_at(
        &mut self,
        tx: &mpsc::UnboundedSender<TuiMessage>,
        now: Instant,
        now_ms: i64,
        shutdown: &tokio_util::sync::CancellationToken,
        temp_context: crate::repo_temp::ProbeTempContext,
    ) -> bool {
        if self.pending || self.next.is_some_and(|t| now < t) {
            return false;
        }
        if !self.explicit_refresh_requested && self.has_fresh_live_reading(now, now_ms) {
            if let Some(last_live_at) = self.last_live_observed {
                self.next = Some(last_live_at + MUSE_LIMITS_REFRESH_INTERVAL);
            }
            return false;
        }
        self.explicit_refresh_requested = false;
        self.pending = true;
        self.next = None;
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        let tx = tx.clone();
        let shutdown = shutdown.clone();
        tokio::spawn(async move {
            let result = tokio::select! {
                _ = shutdown.cancelled() => return,
                result = crate::muse::usage::refresh(&temp_context) => result,
            };
            let _ = tx.send(TuiMessage::Refresh(TuiRefreshMessage::MuseLimits(
                generation, result,
            )));
        });
        true
    }
    pub(super) fn observe(&mut self, allowance: Allowance, live_msp: bool) -> bool {
        self.observe_at(allowance, live_msp, Instant::now())
    }
    fn observe_at(&mut self, allowance: Allowance, live_msp: bool, now: Instant) -> bool {
        if self
            .snapshot
            .as_ref()
            .is_some_and(|current| allowance.as_of_ms() < current.as_of_ms())
        {
            return false;
        }
        if live_msp {
            self.last_live_observed = Some(now);
        }
        let unchanged = self.outcome == MuseLimitsOutcome::Reading
            && self.snapshot.as_ref() == Some(&allowance);
        // An identical echo of an accepted reading (for example the live
        // broadcast of this poll's own result) must not cancel a newer poll.
        if unchanged {
            return false;
        }
        let has_tier = allowance.tier().is_some();
        self.snapshot = Some(allowance);
        self.outcome = MuseLimitsOutcome::Reading;
        if !live_msp || has_tier {
            self.generation = self.generation.wrapping_add(1);
            self.pending = false;
            self.explicit_refresh_requested = false;
            self.next = Some(now + MUSE_LIMITS_REFRESH_INTERVAL);
        }
        true
    }
    pub(super) fn finish(&mut self, generation: u64, refresh: RefreshOutcome) -> bool {
        if self.generation != generation || !self.pending {
            return false;
        }
        self.pending = false;
        self.next = Some(Instant::now() + MUSE_LIMITS_REFRESH_INTERVAL);
        match refresh.outcome {
            UsageOutcome::Reading(allowance) => {
                if self
                    .snapshot
                    .as_ref()
                    .is_none_or(|current| allowance.as_of_ms() >= current.as_of_ms())
                {
                    self.snapshot = Some(allowance);
                }
                self.outcome = MuseLimitsOutcome::Reading;
            }
            UsageOutcome::NoUsage => {
                if let Some(cached) = refresh.cached
                    && self
                        .snapshot
                        .as_ref()
                        .is_none_or(|current| cached.as_of_ms() > current.as_of_ms())
                {
                    self.snapshot = Some(cached);
                }
                self.outcome = MuseLimitsOutcome::NoUsage;
            }
            UsageOutcome::Unavailable => {
                self.outcome = MuseLimitsOutcome::Unavailable;
            }
        }
        true
    }
    fn is_stale(&self, now_ms: i64) -> bool {
        match self.outcome {
            MuseLimitsOutcome::Unavailable => true,
            MuseLimitsOutcome::Reading | MuseLimitsOutcome::NoUsage => self
                .snapshot
                .as_ref()
                .is_some_and(|snapshot| snapshot.stale(now_ms)),
        }
    }
    fn shows_no_usage_notice(&self, now_ms: i64) -> bool {
        self.outcome == MuseLimitsOutcome::NoUsage
            && self
                .visible_snapshot_at(now_ms)
                .is_none_or(|snapshot| snapshot.stale(now_ms))
    }
    fn visible_snapshot_at(&self, now_ms: i64) -> Option<&Allowance> {
        let snapshot = self.snapshot.as_ref()?;
        if self.outcome == MuseLimitsOutcome::NoUsage {
            let sample_ms = snapshot.as_of_ms();
            muse_usage_windows(snapshot)
                .any(|window| window.active_at(sample_ms, now_ms))
                .then_some(snapshot)
        } else {
            Some(snapshot)
        }
    }
    fn state_label(&self) -> &'static str {
        if self.pending {
            "Muse loading"
        } else {
            "Muse unavailable"
        }
    }
    pub(super) fn footer_spans_at(&self, now_ms: i64, palette: ThemePalette) -> Vec<Span<'static>> {
        let muted = palette.footer_style(FooterTone::Muted);
        let Some(snapshot) = self.visible_snapshot_at(now_ms) else {
            let label = if self.outcome == MuseLimitsOutcome::NoUsage {
                MUSE_NO_USAGE_FOOTER
            } else {
                self.state_label()
            };
            return vec![Span::styled(label, muted)];
        };
        let mut spans = Vec::new();
        for (index, window) in muse_usage_windows(snapshot).enumerate() {
            let prefix = if index == 0 { "Muse" } else { "" };
            spans.push(Span::styled(
                format!("{prefix} {} ", window.footer_label),
                muted,
            ));
            let value = window.value(snapshot.as_of_ms(), now_ms);
            spans.push(Span::styled(value.text, palette.footer_style(value.tone)));
        }
        if self.is_stale(now_ms) {
            spans.push(Span::styled(" (stale)", muted));
        }
        spans
    }
    pub(super) fn detail_rows_at(&self, now_ms: i64) -> Vec<HarnessLimitsDetailRow> {
        use DetailTextStyle::{Heading, Muted, Normal, Warning};
        use HarnessLimitsDetailRow::Styled;

        let mut rows = Vec::new();
        if self.shows_no_usage_notice(now_ms) {
            rows.push(Styled(vec![(MUSE_NO_USAGE_EXPLANATION.to_owned(), Muted)]));
        }
        let Some(snapshot) = self.visible_snapshot_at(now_ms) else {
            if self.outcome == MuseLimitsOutcome::NoUsage {
                return rows;
            }
            return vec![Styled(vec![(self.state_label().to_owned(), Muted)])];
        };
        let age_ms =
            u64::try_from(now_ms.saturating_sub(snapshot.as_of_ms()).max(0)).unwrap_or(u64::MAX);
        rows.push(Styled(vec![(
            format!(
                "Refreshed: {}",
                relative_elapsed_text(Duration::from_millis(age_ms))
            ),
            Normal,
        )]));
        if self.is_stale(now_ms) {
            rows.push(Styled(vec![("Stale limits".to_owned(), Warning)]));
        }
        rows.push(Styled(Vec::new()));
        if let Some(tier) = snapshot.tier().filter(|tier| !tier.trim().is_empty()) {
            rows.push(Styled(vec![(tier.to_owned(), Heading)]));
        }
        for window in muse_usage_windows(snapshot) {
            let value = window.value(snapshot.as_of_ms(), now_ms);
            rows.push(window_detail_row(
                &window.detail_label,
                &value,
                Some(window.seconds_left(now_ms.max(snapshot.as_of_ms()))),
                0,
            ));
        }
        rows
    }
    fn resets_at_ms(&self) -> impl Iterator<Item = i64> + '_ {
        self.snapshot.iter().flat_map(|snapshot| {
            muse_usage_windows(snapshot)
                .map(|window| window.window.resets_at_ms())
                .filter(|&reset| reset > snapshot.as_of_ms())
        })
    }
}

#[cfg(test)]
impl MuseLimits {
    pub(in crate::tui) fn set_state_for_test(
        &mut self,
        snapshot: Option<Allowance>,
        pending: bool,
        outcome: MuseLimitsOutcome,
    ) {
        self.snapshot = snapshot;
        self.pending = pending;
        self.outcome = outcome;
    }

    pub(in crate::tui) fn snapshot_for_test(&self) -> Option<&Allowance> {
        self.snapshot.as_ref()
    }

    pub(in crate::tui) fn pending_for_test(&self) -> bool {
        self.pending
    }
}

#[cfg(test)]
pub(super) fn harness_limits_detail_lines_at(
    entries: &[HarnessLimitEntry],
    pending: bool,
    last_refresh_elapsed: Option<Duration>,
    warning: Option<&str>,
    now_epoch_secs: i64,
) -> Vec<String> {
    let palette = default_theme_palette();
    harness_limits_detail_rows_at(
        entries,
        pending,
        last_refresh_elapsed,
        warning,
        now_epoch_secs,
    )
    .into_iter()
    .map(|line| line.into_line(palette, palette.muted_style()).to_string())
    .collect()
}

#[cfg(test)]
mod refresh_tests {
    use std::cell::Cell;

    use crate::rate_limits::ProviderRateLimitWindow;

    use super::*;

    fn muse_limits_with(reading: Allowance) -> MuseLimits {
        MuseLimits {
            snapshot: Some(reading),
            outcome: MuseLimitsOutcome::Reading,
            ..Default::default()
        }
    }

    fn muse_refresh(outcome: UsageOutcome) -> RefreshOutcome {
        RefreshOutcome {
            outcome,
            cached: None,
        }
    }

    fn accept_muse_refresh(limits: &mut MuseLimits, refresh: RefreshOutcome) {
        limits.pending = true;
        limits.next = None;
        limits.generation = limits.generation.wrapping_add(1);
        let generation = limits.generation;
        limits.finish(generation, refresh);
    }

    fn accept_muse_result(limits: &mut MuseLimits, result: UsageOutcome) {
        accept_muse_refresh(limits, muse_refresh(result));
    }

    fn muse_footer_spans(limits: &MuseLimits, now_ms: i64) -> Vec<Span<'static>> {
        limits.footer_spans_at(now_ms, ThemePalette::default())
    }

    fn muse_footer_text(limits: &MuseLimits, now_ms: i64) -> String {
        muse_footer_spans(limits, now_ms)
            .into_iter()
            .map(|span| span.content.into_owned())
            .collect()
    }

    fn muse_detail_lines(limits: &MuseLimits, now_ms: i64) -> Vec<String> {
        let palette = ThemePalette::default();
        limits
            .detail_rows_at(now_ms)
            .into_iter()
            .map(|row| row.into_line(palette, palette.muted_style()).to_string())
            .collect()
    }

    #[test]
    fn muse_limits_ignore_late_results_and_keep_failed_refresh_stale() {
        let sample_now = 1_700_000_000_000;
        let reading = || {
            Allowance::fixture(
                Some("Pro"),
                sample_now,
                Some((25.0, sample_now + 3_600_000)),
                None,
            )
        };
        let mut limits = MuseLimits {
            pending: true,
            ..Default::default()
        };
        limits.finish(0, muse_refresh(UsageOutcome::Reading(reading())));
        assert_eq!(muse_footer_text(&limits, sample_now), "Muse 5h 75%");
        let rows = muse_detail_lines(&limits, sample_now + 120_000);
        assert_eq!(
            rows,
            [
                "Refreshed: 2m ago",
                "",
                "Pro",
                "  5h      75% left  resets in 58m",
            ],
            "{rows:?}"
        );
        assert!(
            rows.iter().any(|row| row.contains("75% left  resets in")),
            "{rows:?}"
        );
        limits.pending = true;
        limits.generation = 1;
        limits.finish(1, muse_refresh(UsageOutcome::Unavailable));
        assert_eq!(
            muse_footer_text(&limits, sample_now + 120_000),
            "Muse 5h 75% (stale)"
        );
        let rows = muse_detail_lines(&limits, sample_now + 120_000);
        assert_eq!(
            rows,
            [
                "Refreshed: 2m ago",
                "Stale limits",
                "",
                "Pro",
                "  5h      75% left  resets in 58m",
            ],
            "{rows:?}"
        );
        let deadline = limits.next.unwrap();
        limits.finish(1, muse_refresh(UsageOutcome::Reading(reading())));
        assert_eq!(limits.next, Some(deadline));
        limits.invalidate();
        assert!(limits.next.is_none());
        assert_eq!(limits.snapshot, Some(reading()));
        assert_eq!(limits.outcome, MuseLimitsOutcome::Unavailable);
        limits.pending = true;
        limits.finish(1, muse_refresh(UsageOutcome::Reading(reading())));
        assert_eq!(muse_footer_text(&limits, sample_now), "Muse 5h 75% (stale)");
        assert_eq!(
            muse_detail_lines(&limits, sample_now),
            [
                "Refreshed: just now",
                "Stale limits",
                "",
                "Pro",
                "  5h      75% left  resets in 1h",
            ]
        );
    }

    #[test]
    fn muse_limits_presentation_matches_codex_percentages_and_columns() {
        let as_of_ms = 1_700_000_000_000;
        let now_ms = as_of_ms + 120_000;
        let reading = Allowance::fixture(
            Some("Pro"),
            as_of_ms,
            Some((25.0, now_ms + 5_700_000)),
            Some((42.0, now_ms + 273_600_000)),
        );
        assert_eq!(reading.label(now_ms), "5h 25% used, weekly 42% used");
        let limits = muse_limits_with(reading);
        assert_eq!(muse_footer_text(&limits, now_ms), "Muse 5h 75% wk 58%");
        let rows = muse_detail_lines(&limits, now_ms);
        assert_eq!(
            rows,
            [
                "Refreshed: 2m ago",
                "",
                "Pro",
                "  5h      75% left  resets in 1h 35m",
                "  weekly  58% left  resets in 3d 4h",
            ]
        );
        let palette = ThemePalette::default();
        let detail = limits.detail_rows_at(now_ms);
        let tier_segments = detail.iter().find_map(|row| match row {
            HarnessLimitsDetailRow::Styled(segments)
                if segments.iter().any(|(text, _)| text == "Pro") =>
            {
                Some(segments.clone())
            }
            _ => None,
        });
        assert_eq!(
            tier_segments,
            Some(vec![("Pro".to_owned(), DetailTextStyle::Heading)])
        );
        let tier_line = HarnessLimitsDetailRow::Styled(tier_segments.unwrap())
            .into_line(palette, palette.muted_style());
        assert_eq!(tier_line.spans[0].content, "Pro");
        assert_eq!(tier_line.spans[0].style.fg, Some(palette.accent));
        assert!(
            tier_line.spans[0]
                .style
                .add_modifier
                .contains(ratatui::style::Modifier::BOLD)
        );
    }

    #[test]
    fn muse_limits_presentation_omits_absent_windows() {
        let as_of_ms = 1_700_000_000_000;
        let reset = as_of_ms + 3_600_000;
        let five_hour = muse_limits_with(Allowance::fixture(
            None,
            as_of_ms,
            Some((25.0, reset)),
            None,
        ));
        assert_eq!(muse_footer_text(&five_hour, as_of_ms), "Muse 5h 75%");
        let rows = muse_detail_lines(&five_hour, as_of_ms);
        assert_eq!(
            rows,
            [
                "Refreshed: just now",
                "",
                "  5h      75% left  resets in 1h"
            ],
            "{rows:?}"
        );
        assert!(
            rows.iter()
                .all(|row| !row.contains("weekly") && !row.contains("wk"))
        );

        let weekly = muse_limits_with(Allowance::fixture(
            None,
            as_of_ms,
            None,
            Some((42.0, reset)),
        ));
        assert_eq!(muse_footer_text(&weekly, as_of_ms), "Muse wk 58%");
        let rows = muse_detail_lines(&weekly, as_of_ms);
        assert_eq!(
            rows,
            [
                "Refreshed: just now",
                "",
                "  weekly  58% left  resets in 1h"
            ],
            "{rows:?}"
        );
        assert!(
            rows.iter()
                .all(|row| !row.contains("5h") && !row.contains(" wk"))
        );

        // A single present window keeps the heading directly above it.
        let single = muse_limits_with(Allowance::fixture(
            Some("Pro"),
            as_of_ms,
            Some((25.0, reset)),
            None,
        ));
        assert_eq!(
            muse_detail_lines(&single, as_of_ms),
            [
                "Refreshed: just now",
                "",
                "Pro",
                "  5h      75% left  resets in 1h",
            ]
        );
    }

    #[test]
    fn muse_limits_remaining_percentages_match_codex_rounding_and_exhaustion() {
        let palette = ThemePalette::default();
        let as_of_ms = 1_700_000_000_000;
        for (used, expected) in [
            (0.0, "100%"),
            (6.5, "94%"),
            (6.6, "93%"),
            (99.9, "<1%"),
            (100.0, "0%"),
        ] {
            let limits = muse_limits_with(Allowance::fixture(
                None,
                as_of_ms,
                Some((used, as_of_ms + 3_600_000)),
                None,
            ));
            let spans = muse_footer_spans(&limits, as_of_ms);
            assert_eq!(spans[1].content, expected, "{used}");
            if used == 100.0 {
                assert_eq!(
                    spans[1].style,
                    palette.footer_style(FooterTone::Error),
                    "{used}"
                );
            }
            let rows = muse_detail_lines(&limits, as_of_ms);
            assert!(
                rows.iter()
                    .any(|row| row.contains(&format!("{expected} left  resets in"))),
                "{used}: {rows:?}"
            );
            assert!(
                rows.iter().all(|row| !row.contains("Rate Limit Reached")),
                "{used}: {rows:?}"
            );
        }
    }

    #[test]
    fn muse_limits_grades_pace_at_sample_time_and_keeps_it_until_reset() {
        let palette = ThemePalette::default();
        let as_of_ms = 1_700_000_000_000;
        let duration_ms = CODEX_FIVE_HOUR_WINDOW_MINS as i64 * 60_000;
        let remaining_ms = duration_ms * 80 / 100;
        let reset_ms = as_of_ms + remaining_ms;
        for (used, tone) in [(25.0, FooterTone::Warning), (30.0, FooterTone::Error)] {
            let limits = muse_limits_with(Allowance::fixture(
                None,
                as_of_ms,
                Some((used, reset_ms)),
                None,
            ));
            for now_ms in [as_of_ms, reset_ms - 1] {
                let spans = muse_footer_spans(&limits, now_ms);
                assert_eq!(spans[1].content, format!("{}%", 100 - used as u32));
                assert_eq!(
                    spans[1].style,
                    palette.footer_style(tone),
                    "{used} at {now_ms}"
                );
                let rows = limits.detail_rows_at(now_ms);
                let row = rows
                    .into_iter()
                    .find_map(|row| match row {
                        HarnessLimitsDetailRow::Styled(mut segments)
                            if segments
                                .iter()
                                .any(|(text, _)| *text == "75%" || *text == "70%") =>
                        {
                            Some(std::mem::take(&mut segments))
                        }
                        _ => None,
                    })
                    .unwrap();
                assert_eq!(row[1].1, percent_style(tone), "{used} at {now_ms}");
            }
            let rows = muse_detail_lines(&limits, reset_ms);
            assert!(rows.iter().any(|row| row.contains("reset")));
        }
    }

    #[test]
    fn muse_limits_resets_each_window_exactly_at_its_millisecond_boundary() {
        let palette = ThemePalette::default();
        let as_of_ms = 1_700_000_000_000;
        let five_hour_reset = as_of_ms + 5_000;
        let weekly_reset = as_of_ms + 600_000;
        let limits = muse_limits_with(Allowance::fixture(
            None,
            as_of_ms,
            Some((25.0, five_hour_reset)),
            Some((42.0, weekly_reset)),
        ));
        let before = muse_footer_spans(&limits, five_hour_reset - 1);
        assert_eq!(before[1].content, "75%");
        assert_eq!(before[3].content, "58%");
        let weekly_style = before[3].style;
        let at = muse_footer_spans(&limits, five_hour_reset);
        assert_eq!(at[1].content, "reset");
        assert_eq!(at[1].style, palette.footer_style(FooterTone::Muted));
        assert_eq!(at[3].content, "58%");
        assert_eq!(at[3].style, weekly_style);
        let text = muse_footer_spans(&limits, five_hour_reset)
            .into_iter()
            .map(|span| span.content.into_owned())
            .collect::<String>();
        assert_eq!(text, "Muse 5h reset wk 58%");
        let rows = muse_detail_lines(&limits, five_hour_reset);
        assert!(
            rows.iter()
                .any(|row| row.contains("reset") && !row.contains("left")),
            "{rows:?}"
        );
        assert!(
            rows.iter()
                .any(|row| row.starts_with("  weekly") && row.contains("58% left  resets in")),
            "{rows:?}"
        );

        let subsecond = muse_limits_with(Allowance::fixture(
            None,
            as_of_ms,
            Some((25.0, as_of_ms + 1)),
            None,
        ));
        assert_eq!(muse_footer_text(&subsecond, as_of_ms), "Muse 5h 75%");
        let rows = muse_detail_lines(&subsecond, as_of_ms);
        assert!(
            rows.iter()
                .any(|row| row.contains("75% left  resets in <1m")),
            "{rows:?}"
        );
        assert_eq!(muse_footer_text(&subsecond, as_of_ms + 1), "Muse 5h reset");
    }

    #[test]
    fn muse_limits_all_expired_windows_keep_reset_markers_without_warnings() {
        let as_of_ms = 1_700_000_000_000;
        let now_ms = as_of_ms + 2_000;
        let limits = muse_limits_with(Allowance::fixture(
            None,
            as_of_ms,
            Some((100.0, as_of_ms + 1_000)),
            Some((98.0, as_of_ms + 2_000)),
        ));
        assert_eq!(muse_footer_text(&limits, now_ms), "Muse 5h reset wk reset");
        let rows = muse_detail_lines(&limits, now_ms);
        assert!(rows.iter().any(|row| row == "  5h     reset"), "{rows:?}");
        assert!(rows.iter().any(|row| row == "  weekly reset"), "{rows:?}");
        for row in &rows {
            assert!(!row.contains("left"), "{row}");
            assert!(!row.contains("resets in"), "{row}");
            assert!(!row.contains("0%"), "{row}");
            assert!(!row.to_ascii_lowercase().contains("stale"), "{row}");
            assert!(!row.contains("Rate Limit Reached"), "{row}");
        }
    }

    #[test]
    fn muse_limits_future_sample_bounds_countdowns_and_redraws() {
        let now = 1_700_000_000_750;
        let sample = now + 10_000;
        let reset = sample + 59_000;
        let limits = muse_limits_with(Allowance::fixture(
            None,
            sample,
            Some((25.0, sample)),
            Some((42.0, reset)),
        ));
        assert_eq!(muse_footer_text(&limits, now), "Muse 5h reset wk 58%");
        assert_eq!(limits.resets_at_ms().collect::<Vec<_>>(), [reset]);
        for time in [now, sample] {
            assert!(
                muse_detail_lines(&limits, time)
                    .iter()
                    .any(|row| row.ends_with("58% left  resets in <1m"))
            );
        }
    }

    #[test]
    fn muse_limits_tier_and_future_sample_age_are_safe() {
        let now_ms = 1_700_000_000_000;
        let reset = now_ms + 3_600_000;
        for tier in [None, Some(""), Some("   ")] {
            let limits =
                muse_limits_with(Allowance::fixture(tier, now_ms, Some((25.0, reset)), None));
            let rows = muse_detail_lines(&limits, now_ms);
            assert_eq!(
                rows,
                [
                    "Refreshed: just now",
                    "",
                    "  5h      75% left  resets in 1h"
                ],
                "{rows:?}"
            );
            assert!(rows.iter().all(|row| !row.contains("Tier:")), "{rows:?}");
            assert!(
                limits.detail_rows_at(now_ms).iter().all(|row| !matches!(
                    row,
                    HarnessLimitsDetailRow::Styled(segments)
                        if segments.iter().any(|(_, style)| *style == DetailTextStyle::Heading)
                )),
                "{tier:?}"
            );
        }
        let valid = muse_limits_with(Allowance::fixture(
            Some("Team"),
            now_ms,
            Some((25.0, reset)),
            None,
        ));
        assert_eq!(
            muse_detail_lines(&valid, now_ms),
            [
                "Refreshed: just now",
                "",
                "Team",
                "  5h      75% left  resets in 1h",
            ]
        );
        let long_tier = "Enterprise Team with a deliberately long tier name for wrapping";
        let long = muse_limits_with(Allowance::fixture(
            Some(long_tier),
            now_ms,
            Some((25.0, reset)),
            None,
        ));
        assert_eq!(
            muse_detail_lines(&long, now_ms),
            [
                "Refreshed: just now",
                "",
                long_tier,
                "  5h      75% left  resets in 1h",
            ]
        );
        assert!(long.detail_rows_at(now_ms).iter().any(|row| matches!(
            row,
            HarnessLimitsDetailRow::Styled(segments)
                if segments == &vec![(long_tier.to_owned(), DetailTextStyle::Heading)]
        )));
        let future = muse_limits_with(Allowance::fixture(
            Some("Team"),
            now_ms + 10_000,
            Some((25.0, reset)),
            None,
        ));
        let rows = muse_detail_lines(&future, now_ms);
        assert!(
            rows.iter().any(|row| row == "Refreshed: just now"),
            "{rows:?}"
        );
        assert!(rows.iter().all(|row| !row.contains('-')), "{rows:?}");
    }

    #[test]
    fn muse_limits_on_open_only_marks_eligible_reads_due() {
        let now_ms = 1_700_000_000_000;
        let future = Instant::now() + Duration::from_secs(600);
        let reset = now_ms + 3_600_000;

        let mut missing = MuseLimits {
            next: Some(future),
            ..Default::default()
        };
        missing.on_open(now_ms);
        assert!(missing.next.is_none());

        let fresh = Allowance::fixture(None, now_ms, Some((25.0, reset)), None);
        let mut fresh_limits = MuseLimits {
            snapshot: Some(fresh.clone()),
            outcome: MuseLimitsOutcome::Reading,
            next: Some(future),
            ..Default::default()
        };
        fresh_limits.on_open(now_ms);
        assert_eq!(fresh_limits.next, Some(future));

        let mut failed = MuseLimits {
            snapshot: Some(fresh.clone()),
            outcome: MuseLimitsOutcome::Unavailable,
            next: Some(future),
            ..Default::default()
        };
        failed.on_open(now_ms);
        assert!(failed.next.is_none());

        let stale = Allowance::fixture(None, now_ms - 300_001, Some((25.0, reset)), None);
        let mut stale_limits = MuseLimits {
            snapshot: Some(stale),
            outcome: MuseLimitsOutcome::Reading,
            next: Some(future),
            ..Default::default()
        };
        stale_limits.on_open(now_ms);
        assert!(stale_limits.next.is_none());

        let partially_expired =
            Allowance::fixture(None, now_ms, Some((25.0, now_ms)), Some((42.0, reset)));
        let mut expired_limits = MuseLimits {
            snapshot: Some(partially_expired),
            outcome: MuseLimitsOutcome::Reading,
            next: Some(future),
            ..Default::default()
        };
        expired_limits.on_open(now_ms);
        assert!(expired_limits.next.is_none());

        let mut no_usage = MuseLimits {
            snapshot: Some(fresh.clone()),
            outcome: MuseLimitsOutcome::NoUsage,
            next: Some(future),
            ..Default::default()
        };
        no_usage.on_open(now_ms);
        assert!(no_usage.next.is_none());

        let mut pending = MuseLimits {
            pending: true,
            snapshot: Some(Allowance::fixture(None, now_ms, Some((25.0, now_ms)), None)),
            outcome: MuseLimitsOutcome::Reading,
            next: Some(future),
            ..Default::default()
        };
        pending.on_open(now_ms);
        assert!(pending.pending);
        assert_eq!(pending.next, Some(future));
    }

    #[tokio::test]
    async fn muse_limits_service_launches_once_and_schedules_after_completion() {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let shutdown = tokio_util::sync::CancellationToken::new();
        let now = Instant::now();
        let mut limits = MuseLimits {
            next: Some(now + Duration::from_secs(600)),
            ..Default::default()
        };
        limits.on_open(1_700_000_000_000);
        assert!(limits.next.is_none());
        assert!(limits.service(&tx, now, &shutdown));
        assert!(limits.pending);
        assert!(!limits.service(&tx, now, &shutdown));
        limits.on_open(1_700_000_000_000);
        assert!(limits.pending && limits.next.is_none());
        let TuiMessage::Refresh(TuiRefreshMessage::MuseLimits(generation, _)) =
            rx.recv().await.unwrap()
        else {
            panic!("expected Muse limits refresh");
        };
        limits.finish(
            generation,
            muse_refresh(UsageOutcome::Reading(Allowance::fixture(
                None,
                1_700_000_000_000,
                Some((25.0, 1_700_003_600_000)),
                None,
            ))),
        );
        assert!(!limits.pending);
        let deadline = limits.next.unwrap();
        let remaining = deadline.duration_since(Instant::now());
        assert!(
            remaining > Duration::from_secs(119) && remaining <= Duration::from_secs(120),
            "{remaining:?}"
        );
        limits.finish(generation, muse_refresh(UsageOutcome::Unavailable));
        assert_eq!(limits.next, Some(deadline));
        assert!(!limits.service(&tx, deadline - Duration::from_millis(1), &shutdown));
        assert!(limits.service(&tx, deadline, &shutdown));
        let TuiMessage::Refresh(TuiRefreshMessage::MuseLimits(next_generation, _)) =
            rx.recv().await.unwrap()
        else {
            panic!("expected scheduled Muse limits refresh");
        };
        assert_ne!(next_generation, generation);
        limits.finish(next_generation, muse_refresh(UsageOutcome::Unavailable));
        let next_deadline = limits.next.unwrap();
        let remaining = next_deadline.duration_since(Instant::now());
        assert!(
            remaining > Duration::from_secs(119) && remaining <= Duration::from_secs(120),
            "{remaining:?}"
        );
    }

    #[test]
    fn muse_limits_failures_retain_last_snapshot_and_success_replaces_it() {
        let as_of_ms = 1_700_000_000_000;
        let now_ms = as_of_ms + 120_000;
        let mut limits = MuseLimits {
            pending: true,
            ..Default::default()
        };
        limits.finish(0, muse_refresh(UsageOutcome::Unavailable));
        assert_eq!(muse_footer_text(&limits, now_ms), "Muse unavailable");
        assert_eq!(muse_detail_lines(&limits, now_ms), ["Muse unavailable"]);

        let first = Allowance::fixture(
            Some("Pro"),
            as_of_ms,
            Some((25.0, now_ms + 3_600_000)),
            None,
        );
        limits.pending = true;
        limits.generation = 1;
        limits.finish(1, muse_refresh(UsageOutcome::Reading(first)));
        assert_eq!(muse_footer_text(&limits, now_ms), "Muse 5h 75%");

        limits.pending = true;
        limits.generation = 2;
        limits.finish(2, muse_refresh(UsageOutcome::Unavailable));
        assert_eq!(muse_footer_text(&limits, now_ms), "Muse 5h 75% (stale)");
        let rows = muse_detail_lines(&limits, now_ms);
        assert_eq!(
            rows,
            [
                "Refreshed: 2m ago",
                "Stale limits",
                "",
                "Pro",
                "  5h      75% left  resets in 1h",
            ],
            "{rows:?}"
        );

        let second = Allowance::fixture(
            Some("Team"),
            now_ms,
            Some((50.0, now_ms + 3_600_000)),
            Some((10.0, now_ms + 604_800_000)),
        );
        limits.pending = true;
        limits.generation = 3;
        limits.finish(3, muse_refresh(UsageOutcome::Reading(second)));
        assert_eq!(muse_footer_text(&limits, now_ms), "Muse 5h 50% wk 90%");
        let rows = muse_detail_lines(&limits, now_ms);
        assert_eq!(
            rows,
            [
                "Refreshed: just now",
                "",
                "Team",
                "  5h      50% left  resets in 1h",
                "  weekly  90% left  resets in 7d",
            ],
            "{rows:?}"
        );
    }

    #[tokio::test]
    async fn muse_limits_invalidation_rejects_pending_and_old_results() {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let shutdown = tokio_util::sync::CancellationToken::new();
        let now = Instant::now();
        let as_of_ms = 1_700_000_000_000;
        let mut limits = MuseLimits::default();
        limits.on_open(as_of_ms);
        assert!(limits.service(&tx, now, &shutdown));
        let TuiMessage::Refresh(TuiRefreshMessage::MuseLimits(old_generation, _)) =
            rx.recv().await.unwrap()
        else {
            panic!("expected initial Muse refresh");
        };
        limits.invalidate();
        assert!(!limits.pending);
        assert!(limits.next.is_none());
        assert!(limits.snapshot.is_none());
        limits.on_open(as_of_ms);
        assert!(limits.service(&tx, now, &shutdown));
        let TuiMessage::Refresh(TuiRefreshMessage::MuseLimits(new_generation, _)) =
            rx.recv().await.unwrap()
        else {
            panic!("expected replacement Muse refresh");
        };
        assert_ne!(new_generation, old_generation);
        let old = Allowance::fixture(None, as_of_ms, Some((25.0, as_of_ms + 3_600_000)), None);
        limits.finish(old_generation, muse_refresh(UsageOutcome::Reading(old)));
        assert!(limits.snapshot.is_none());
        assert!(limits.pending);
        let replacement =
            Allowance::fixture(None, as_of_ms, Some((50.0, as_of_ms + 3_600_000)), None);
        limits.finish(
            new_generation,
            muse_refresh(UsageOutcome::Reading(replacement)),
        );
        assert!(!limits.pending);
        assert_eq!(muse_footer_text(&limits, as_of_ms), "Muse 5h 50%");
    }

    #[test]
    fn muse_limits_missing_usage_shows_placeholder_explanation_and_keeps_it_pending() {
        let now_ms = 1_700_000_000_000;
        let palette = ThemePalette::default();
        let mut limits = MuseLimits {
            pending: true,
            ..Default::default()
        };
        assert_eq!(muse_footer_text(&limits, now_ms), "Muse loading");
        assert_eq!(muse_detail_lines(&limits, now_ms), ["Muse loading"]);

        limits.finish(0, muse_refresh(UsageOutcome::NoUsage));
        let spans = muse_footer_spans(&limits, now_ms);
        assert_eq!(spans.len(), 1);
        assert_eq!(spans[0].content, "Muse · no usage reported");
        assert_eq!(spans[0].style, palette.footer_style(FooterTone::Muted));
        assert_eq!(
            muse_detail_lines(&limits, now_ms),
            [MUSE_NO_USAGE_EXPLANATION]
        );
        let detail = limits.detail_rows_at(now_ms);
        assert_eq!(detail.len(), 1);
        let HarnessLimitsDetailRow::Styled(segments) = &detail[0] else {
            panic!("expected a styled explanation row");
        };
        assert_eq!(
            segments,
            &vec![(MUSE_NO_USAGE_EXPLANATION.to_owned(), DetailTextStyle::Muted)]
        );

        limits.pending = true;
        limits.next = None;
        limits.generation = 1;
        assert_eq!(
            muse_footer_text(&limits, now_ms),
            "Muse · no usage reported"
        );
        assert_eq!(
            muse_detail_lines(&limits, now_ms),
            [MUSE_NO_USAGE_EXPLANATION]
        );
    }

    #[test]
    fn muse_limits_missing_usage_retains_stale_reading_with_original_age_and_tier() {
        let as_of_ms = 1_700_000_000_000;
        let fresh_now_ms = as_of_ms + 120_000;
        let stale_now_ms = as_of_ms + 300_001;
        let reading = Allowance::fixture(
            Some("Pro"),
            as_of_ms,
            Some((25.0, fresh_now_ms + 5_700_000)),
            Some((42.0, fresh_now_ms + 273_600_000)),
        );
        let mut limits = MuseLimits {
            pending: true,
            ..Default::default()
        };
        limits.finish(0, muse_refresh(UsageOutcome::Reading(reading)));
        limits.pending = true;
        limits.generation = 1;
        limits.finish(1, muse_refresh(UsageOutcome::NoUsage));

        assert_eq!(
            muse_footer_text(&limits, fresh_now_ms),
            "Muse 5h 75% wk 58%"
        );
        assert_eq!(
            muse_detail_lines(&limits, fresh_now_ms),
            [
                "Refreshed: 2m ago",
                "",
                "Pro",
                "  5h      75% left  resets in 1h 35m",
                "  weekly  58% left  resets in 3d 4h",
            ]
        );
        let fresh_detail = limits.detail_rows_at(fresh_now_ms);
        assert!(fresh_detail.iter().all(|row| !matches!(
            row,
            HarnessLimitsDetailRow::Styled(segments)
                if segments.iter().any(|(text, _)| text == MUSE_NO_USAGE_EXPLANATION)
        )));
        assert!(!fresh_detail.iter().any(|row| matches!(
            row,
            HarnessLimitsDetailRow::Styled(segments)
                if segments.iter().any(|(text, _)| text == "Stale limits")
        )));

        assert_eq!(
            muse_footer_text(&limits, stale_now_ms),
            "Muse 5h 75% wk 58% (stale)"
        );
        assert_eq!(
            muse_detail_lines(&limits, stale_now_ms),
            [
                MUSE_NO_USAGE_EXPLANATION,
                "Refreshed: 5m ago",
                "Stale limits",
                "",
                "Pro",
                "  5h      75% left  resets in 1h 32m",
                "  weekly  58% left  resets in 3d 3h",
            ]
        );
        let detail = limits.detail_rows_at(stale_now_ms);
        let HarnessLimitsDetailRow::Styled(segments) = &detail[0] else {
            panic!("expected a styled explanation row");
        };
        assert_eq!(
            segments,
            &vec![(MUSE_NO_USAGE_EXPLANATION.to_owned(), DetailTextStyle::Muted)]
        );
    }

    #[test]
    fn muse_limits_missing_usage_expires_cached_windows_independently() {
        let palette = ThemePalette::default();
        let as_of_ms = 1_700_000_000_000;
        let five_hour_reset = as_of_ms + 5_000;
        let weekly_reset = as_of_ms + 600_000;
        let mut limits = MuseLimits {
            pending: true,
            ..Default::default()
        };
        limits.finish(
            0,
            muse_refresh(UsageOutcome::Reading(Allowance::fixture(
                Some("Pro"),
                as_of_ms,
                Some((25.0, five_hour_reset)),
                Some((42.0, weekly_reset)),
            ))),
        );
        limits.pending = true;
        limits.generation = 1;
        limits.finish(1, muse_refresh(UsageOutcome::NoUsage));

        assert_eq!(
            muse_footer_text(&limits, five_hour_reset - 1),
            "Muse 5h 75% wk 58%"
        );
        let at_five_hour = muse_footer_spans(&limits, five_hour_reset);
        assert_eq!(
            at_five_hour
                .iter()
                .map(|span| span.content.as_ref())
                .collect::<String>(),
            "Muse 5h reset wk 58%"
        );
        assert_eq!(at_five_hour[1].content, "reset");
        assert_eq!(
            at_five_hour[1].style,
            palette.footer_style(FooterTone::Muted)
        );
        let rows = muse_detail_lines(&limits, five_hour_reset);
        assert!(
            rows.iter().all(|row| row != MUSE_NO_USAGE_EXPLANATION),
            "{rows:?}"
        );
        assert!(rows.iter().any(|row| row == "  5h     reset"), "{rows:?}");
        assert!(
            rows.iter().any(|row| row.starts_with("  weekly")
                && row.contains("58% left")
                && row.contains("resets in")),
            "{rows:?}"
        );

        assert_eq!(
            muse_footer_text(&limits, weekly_reset - 1),
            "Muse 5h reset wk 58% (stale)"
        );
        let stale_rows = muse_detail_lines(&limits, weekly_reset - 1);
        assert_eq!(stale_rows[0], MUSE_NO_USAGE_EXPLANATION);
        let at_final = muse_footer_spans(&limits, weekly_reset);
        assert_eq!(at_final.len(), 1, "{at_final:?}");
        assert_eq!(at_final[0].content, "Muse · no usage reported");
        assert_eq!(at_final[0].style, palette.footer_style(FooterTone::Muted));
        let rows = muse_detail_lines(&limits, weekly_reset);
        assert_eq!(rows, [MUSE_NO_USAGE_EXPLANATION]);
        assert!(limits.snapshot.is_some());
        assert_eq!(
            limits.resets_at_ms().collect::<Vec<_>>(),
            [five_hour_reset, weekly_reset]
        );
    }

    #[test]
    fn muse_limits_missing_usage_uses_future_sample_clock_for_single_window() {
        let palette = ThemePalette::default();
        let now_ms = 1_700_000_000_750;
        let sample_ms = now_ms + 10_000;
        let reset_ms = sample_ms + 59_000;
        for five_hour in [true, false] {
            let reading = if five_hour {
                Allowance::fixture(None, sample_ms, Some((25.0, reset_ms)), None)
            } else {
                Allowance::fixture(None, sample_ms, None, Some((42.0, reset_ms)))
            };
            let mut limits = MuseLimits {
                pending: true,
                ..Default::default()
            };
            limits.finish(0, muse_refresh(UsageOutcome::Reading(reading)));
            limits.pending = true;
            limits.generation = 1;
            limits.finish(1, muse_refresh(UsageOutcome::NoUsage));
            let expected = if five_hour {
                "Muse 5h 75%"
            } else {
                "Muse wk 58%"
            };
            assert_eq!(muse_footer_text(&limits, now_ms), expected);
            assert_eq!(muse_footer_text(&limits, reset_ms - 1), expected);
            for time in [now_ms, sample_ms, reset_ms - 1] {
                let rows = muse_detail_lines(&limits, time);
                assert!(
                    rows.iter()
                        .all(|row| row != MUSE_NO_USAGE_EXPLANATION && row != "Stale limits"),
                    "{five_hour} at {time}: {rows:?}"
                );
                let row = rows.iter().find(|row| row.contains("left")).unwrap();
                assert!(
                    row.contains("resets in <1m"),
                    "{five_hour} at {time}: {row:?}"
                );
            }
            let at_reset = muse_footer_spans(&limits, reset_ms);
            assert_eq!(at_reset.len(), 1, "{five_hour}");
            assert_eq!(at_reset[0].content, "Muse · no usage reported");
            assert_eq!(at_reset[0].style, palette.footer_style(FooterTone::Muted));
            assert_eq!(
                muse_detail_lines(&limits, reset_ms),
                [MUSE_NO_USAGE_EXPLANATION]
            );
        }
    }

    #[test]
    fn muse_limits_fully_expired_failed_reading_keeps_reset_markers_and_stale() {
        let as_of_ms = 1_700_000_000_000;
        let now_ms = as_of_ms + 2_000;
        let mut limits = muse_limits_with(Allowance::fixture(
            None,
            as_of_ms,
            Some((100.0, as_of_ms + 1_000)),
            Some((98.0, as_of_ms + 2_000)),
        ));
        limits.pending = true;
        limits.generation = 1;
        limits.finish(1, muse_refresh(UsageOutcome::Unavailable));
        assert_eq!(
            muse_footer_text(&limits, now_ms),
            "Muse 5h reset wk reset (stale)"
        );
        let rows = muse_detail_lines(&limits, now_ms);
        assert!(rows.iter().any(|row| row == "  5h     reset"), "{rows:?}");
        assert!(rows.iter().any(|row| row == "  weekly reset"), "{rows:?}");
        assert!(rows.iter().any(|row| row == "Stale limits"), "{rows:?}");
        assert!(rows.iter().all(|row| !row.contains("0%")), "{rows:?}");
    }

    #[test]
    fn muse_limits_missing_usage_failures_and_readings_replace_presentation() {
        let as_of_ms = 1_700_000_000_000;
        let now_ms = as_of_ms + 120_000;
        let complete = Allowance::fixture(
            Some("Pro"),
            as_of_ms,
            Some((25.0, now_ms + 5_700_000)),
            Some((42.0, now_ms + 273_600_000)),
        );
        let partial = Allowance::fixture(
            Some("Team"),
            as_of_ms,
            None,
            Some((10.0, now_ms + 604_800_000)),
        );

        let mut limits = MuseLimits::default();
        accept_muse_result(&mut limits, UsageOutcome::Reading(complete.clone()));
        assert_eq!(muse_footer_text(&limits, now_ms), "Muse 5h 75% wk 58%");
        accept_muse_result(&mut limits, UsageOutcome::NoUsage);
        assert_eq!(muse_footer_text(&limits, now_ms), "Muse 5h 75% wk 58%");
        assert_eq!(
            muse_detail_lines(&limits, now_ms),
            [
                "Refreshed: 2m ago",
                "",
                "Pro",
                "  5h      75% left  resets in 1h 35m",
                "  weekly  58% left  resets in 3d 4h",
            ]
        );

        accept_muse_result(&mut limits, UsageOutcome::Unavailable);
        assert_eq!(
            muse_footer_text(&limits, now_ms),
            "Muse 5h 75% wk 58% (stale)"
        );
        let rows = muse_detail_lines(&limits, now_ms);
        assert!(
            rows.iter().all(|row| row != MUSE_NO_USAGE_EXPLANATION),
            "{rows:?}"
        );
        assert_eq!(
            rows,
            [
                "Refreshed: 2m ago",
                "Stale limits",
                "",
                "Pro",
                "  5h      75% left  resets in 1h 35m",
                "  weekly  58% left  resets in 3d 4h",
            ],
            "{rows:?}"
        );

        accept_muse_result(&mut limits, UsageOutcome::NoUsage);
        assert_eq!(muse_footer_text(&limits, now_ms), "Muse 5h 75% wk 58%");
        let rows = muse_detail_lines(&limits, now_ms);
        assert_eq!(
            rows,
            [
                "Refreshed: 2m ago",
                "",
                "Pro",
                "  5h      75% left  resets in 1h 35m",
                "  weekly  58% left  resets in 3d 4h",
            ],
            "{rows:?}"
        );

        let mut missing = MuseLimits::default();
        accept_muse_result(&mut missing, UsageOutcome::Unavailable);
        assert_eq!(muse_footer_text(&missing, now_ms), "Muse unavailable");
        assert_eq!(muse_detail_lines(&missing, now_ms), ["Muse unavailable"]);
        accept_muse_result(&mut missing, UsageOutcome::NoUsage);
        assert_eq!(
            muse_footer_text(&missing, now_ms),
            "Muse · no usage reported"
        );
        assert_eq!(
            muse_detail_lines(&missing, now_ms),
            [MUSE_NO_USAGE_EXPLANATION]
        );

        accept_muse_result(&mut missing, UsageOutcome::Reading(complete));
        assert_eq!(muse_footer_text(&missing, now_ms), "Muse 5h 75% wk 58%");
        let rows = muse_detail_lines(&missing, now_ms);
        assert!(
            rows.iter().all(|row| row != MUSE_NO_USAGE_EXPLANATION),
            "{rows:?}"
        );
        assert!(rows.iter().any(|row| row == "Pro"), "{rows:?}");
        assert!(rows.iter().all(|row| !row.contains("Tier:")), "{rows:?}");
        assert!(
            rows.iter()
                .any(|row| row.contains("5h") && row.contains("75% left")),
            "{rows:?}"
        );
        assert!(
            rows.iter()
                .any(|row| row.contains("weekly") && row.contains("58% left")),
            "{rows:?}"
        );

        accept_muse_result(&mut missing, UsageOutcome::Reading(partial));
        assert_eq!(muse_footer_text(&missing, now_ms), "Muse wk 90%");
        let rows = muse_detail_lines(&missing, now_ms);
        assert!(
            rows.iter().all(|row| row != MUSE_NO_USAGE_EXPLANATION),
            "{rows:?}"
        );
        assert_eq!(
            rows,
            [
                "Refreshed: 2m ago",
                "",
                "Team",
                "  weekly  90% left  resets in 7d",
            ],
            "{rows:?}"
        );
        assert!(
            rows.iter().all(|row| !row.contains("5h") && row != "Pro"),
            "{rows:?}"
        );
    }

    #[tokio::test]
    async fn muse_limits_outcomes_share_deadlines_and_ignore_duplicates_and_stale_results() {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let shutdown = tokio_util::sync::CancellationToken::new();
        let as_of_ms = 1_700_000_000_000;
        for outcome in [
            UsageOutcome::Reading(Allowance::fixture(
                None,
                as_of_ms,
                Some((25.0, as_of_ms + 3_600_000)),
                None,
            )),
            UsageOutcome::NoUsage,
            UsageOutcome::Unavailable,
        ] {
            let mut limits = MuseLimits::default();
            limits.on_open(as_of_ms);
            let now = Instant::now();
            assert!(limits.service(&tx, now, &shutdown));
            let TuiMessage::Refresh(TuiRefreshMessage::MuseLimits(generation, _)) =
                rx.recv().await.unwrap()
            else {
                panic!("expected Muse limits refresh");
            };
            assert!(!limits.service(&tx, now, &shutdown));
            limits.on_open(as_of_ms);
            assert!(limits.pending);
            assert!(limits.next.is_none());
            limits.finish(generation, muse_refresh(outcome.clone()));
            assert!(!limits.pending);
            let deadline = limits.next.unwrap();
            let remaining = deadline.duration_since(Instant::now());
            assert!(
                remaining > Duration::from_secs(119) && remaining <= Duration::from_secs(120),
                "{outcome:?}: {remaining:?}"
            );
            let footer = muse_footer_text(&limits, as_of_ms);
            let detail = muse_detail_lines(&limits, as_of_ms);
            let snapshot = limits.snapshot.clone();

            limits.finish(generation, muse_refresh(UsageOutcome::NoUsage));
            assert_eq!(limits.next, Some(deadline));
            assert_eq!(muse_footer_text(&limits, as_of_ms), footer);
            assert_eq!(muse_detail_lines(&limits, as_of_ms), detail);
            assert_eq!(limits.snapshot, snapshot);

            assert!(limits.service(&tx, deadline, &shutdown));
            let TuiMessage::Refresh(TuiRefreshMessage::MuseLimits(next_generation, result)) =
                rx.recv().await.unwrap()
            else {
                panic!("expected replacement Muse limits refresh");
            };
            assert_ne!(next_generation, generation);
            let pending_footer = muse_footer_text(&limits, as_of_ms);
            let pending_detail = muse_detail_lines(&limits, as_of_ms);
            limits.finish(generation, muse_refresh(UsageOutcome::NoUsage));
            assert!(limits.pending);
            assert!(limits.next.is_none());
            assert_eq!(muse_footer_text(&limits, as_of_ms), pending_footer);
            assert_eq!(muse_detail_lines(&limits, as_of_ms), pending_detail);

            limits.finish(next_generation, result);
            assert!(!limits.pending);
            assert!(limits.next.is_some());
            let footer = muse_footer_text(&limits, as_of_ms);
            let detail = muse_detail_lines(&limits, as_of_ms);
            limits.finish(generation, muse_refresh(UsageOutcome::NoUsage));
            assert_eq!(muse_footer_text(&limits, as_of_ms), footer);
            assert_eq!(muse_detail_lines(&limits, as_of_ms), detail);
        }
    }

    #[tokio::test]
    async fn muse_limits_invalidation_rejects_old_placeholders_and_readings_after_replacement() {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let shutdown = tokio_util::sync::CancellationToken::new();
        let as_of_ms = 1_700_000_000_000;
        let now = Instant::now();
        let old_reading =
            Allowance::fixture(None, as_of_ms, Some((25.0, as_of_ms + 3_600_000)), None);
        let replacement =
            Allowance::fixture(None, as_of_ms, Some((50.0, as_of_ms + 3_600_000)), None);

        let mut limits = MuseLimits::default();
        limits.on_open(as_of_ms);
        assert!(limits.service(&tx, now, &shutdown));
        let TuiMessage::Refresh(TuiRefreshMessage::MuseLimits(old_generation, _)) =
            rx.recv().await.unwrap()
        else {
            panic!("expected initial Muse refresh");
        };
        limits.invalidate();
        limits.on_open(as_of_ms);
        assert!(limits.service(&tx, now, &shutdown));
        let TuiMessage::Refresh(TuiRefreshMessage::MuseLimits(new_generation, _)) =
            rx.recv().await.unwrap()
        else {
            panic!("expected replacement Muse refresh");
        };
        assert_ne!(new_generation, old_generation);
        limits.finish(old_generation, muse_refresh(UsageOutcome::NoUsage));
        assert!(limits.pending);
        assert!(limits.snapshot.is_none());
        assert_eq!(muse_footer_text(&limits, as_of_ms), "Muse loading");
        assert_eq!(muse_detail_lines(&limits, as_of_ms), ["Muse loading"]);
        limits.finish(
            new_generation,
            muse_refresh(UsageOutcome::Reading(replacement.clone())),
        );
        assert_eq!(muse_footer_text(&limits, as_of_ms), "Muse 5h 50%");
        limits.finish(old_generation, muse_refresh(UsageOutcome::NoUsage));
        assert_eq!(muse_footer_text(&limits, as_of_ms), "Muse 5h 50%");

        let mut limits = MuseLimits::default();
        limits.on_open(as_of_ms);
        assert!(limits.service(&tx, now, &shutdown));
        let TuiMessage::Refresh(TuiRefreshMessage::MuseLimits(old_generation, _)) =
            rx.recv().await.unwrap()
        else {
            panic!("expected initial Muse refresh");
        };
        limits.invalidate();
        limits.on_open(as_of_ms);
        assert!(limits.service(&tx, now, &shutdown));
        let TuiMessage::Refresh(TuiRefreshMessage::MuseLimits(new_generation, _)) =
            rx.recv().await.unwrap()
        else {
            panic!("expected replacement Muse refresh");
        };
        assert_ne!(new_generation, old_generation);
        limits.finish(
            old_generation,
            muse_refresh(UsageOutcome::Reading(old_reading.clone())),
        );
        assert!(limits.pending);
        assert!(limits.snapshot.is_none());
        assert_eq!(muse_footer_text(&limits, as_of_ms), "Muse loading");
        limits.finish(new_generation, muse_refresh(UsageOutcome::NoUsage));
        assert_eq!(
            muse_footer_text(&limits, as_of_ms),
            "Muse · no usage reported"
        );
        assert_eq!(
            muse_detail_lines(&limits, as_of_ms),
            [MUSE_NO_USAGE_EXPLANATION]
        );
        limits.finish(
            old_generation,
            muse_refresh(UsageOutcome::Reading(old_reading)),
        );
        assert_eq!(
            muse_footer_text(&limits, as_of_ms),
            "Muse · no usage reported"
        );
        assert_eq!(
            muse_detail_lines(&limits, as_of_ms),
            [MUSE_NO_USAGE_EXPLANATION]
        );
    }

    #[test]
    fn muse_limits_from_cached_hydrates_unexpired_readings() {
        let now_ms = 1_700_000_000_000;
        let reset = now_ms + 3_600_000;
        let fresh = Allowance::fixture(
            Some("Pro"),
            now_ms,
            Some((25.0, reset)),
            Some((42.0, now_ms + 604_800_000)),
        );
        let limits = MuseLimits::from_cached(Some(fresh.clone()));
        assert_eq!(limits.snapshot, Some(fresh));
        assert_eq!(limits.outcome, MuseLimitsOutcome::Reading);
        assert!(!limits.pending);
        assert!(limits.next.is_none());
        assert_eq!(muse_footer_text(&limits, now_ms), "Muse 5h 75% wk 58%");
        assert_eq!(
            muse_detail_lines(&limits, now_ms),
            [
                "Refreshed: just now",
                "",
                "Pro",
                "  5h      75% left  resets in 1h",
                "  weekly  58% left  resets in 7d",
            ]
        );

        let stale_as_of = now_ms - 300_001;
        let stale = Allowance::fixture(
            Some("Pro"),
            stale_as_of,
            Some((25.0, reset)),
            Some((42.0, now_ms + 604_800_000)),
        );
        let limits = MuseLimits::from_cached(Some(stale));
        assert_eq!(limits.outcome, MuseLimitsOutcome::Reading);
        assert_eq!(
            muse_footer_text(&limits, now_ms),
            "Muse 5h 75% wk 58% (stale)"
        );
        assert!(
            muse_detail_lines(&limits, now_ms)
                .iter()
                .any(|row| row == "Stale limits")
        );

        let partially_expired = Allowance::fixture(
            None,
            now_ms,
            Some((25.0, now_ms - 1)),
            Some((42.0, now_ms + 600_000)),
        );
        let limits = MuseLimits::from_cached(Some(partially_expired));
        assert_eq!(muse_footer_text(&limits, now_ms), "Muse 5h reset wk 58%");

        let stale_partial = Allowance::fixture(
            None,
            stale_as_of,
            Some((25.0, now_ms - 1)),
            Some((42.0, now_ms + 600_000)),
        );
        let limits = MuseLimits::from_cached(Some(stale_partial));
        assert_eq!(
            muse_footer_text(&limits, now_ms),
            "Muse 5h reset wk 58% (stale)"
        );

        let empty = MuseLimits::from_cached(None);
        assert!(empty.snapshot.is_none());
        assert_eq!(empty.outcome, MuseLimitsOutcome::Unavailable);
        assert!(!empty.pending);
        assert!(empty.next.is_none());
    }

    #[tokio::test]
    async fn muse_limits_observe_updates_and_cancels_superseded_polls() {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let shutdown = tokio_util::sync::CancellationToken::new();
        let now_ms = 1_700_000_000_000;
        let mut limits = MuseLimits::default();
        assert!(limits.service(&tx, Instant::now(), &shutdown));
        let TuiMessage::Refresh(TuiRefreshMessage::MuseLimits(old_generation, _)) =
            rx.recv().await.unwrap()
        else {
            panic!("expected initial Muse refresh");
        };

        let live = Allowance::fixture(
            Some("Pro"),
            now_ms,
            Some((30.0, now_ms + 3_600_000)),
            Some((42.0, now_ms + 604_800_000)),
        );
        assert!(limits.observe(live.clone(), true));
        assert!(!limits.pending);
        assert!(limits.next.is_some());
        assert_eq!(limits.snapshot, Some(live.clone()));
        assert_eq!(limits.outcome, MuseLimitsOutcome::Reading);
        assert_eq!(muse_footer_text(&limits, now_ms), "Muse 5h 70% wk 58%");
        assert_eq!(
            muse_detail_lines(&limits, now_ms),
            [
                "Refreshed: just now",
                "",
                "Pro",
                "  5h      70% left  resets in 1h",
                "  weekly  58% left  resets in 7d",
            ]
        );

        let older = Allowance::fixture(
            Some("Old"),
            now_ms - 1,
            Some((90.0, now_ms + 3_600_000)),
            None,
        );
        assert!(!limits.observe(older, true));
        assert_eq!(limits.snapshot, Some(live.clone()));

        let superseded =
            Allowance::fixture(None, now_ms + 1, Some((50.0, now_ms + 3_600_000)), None);
        assert!(!limits.finish(
            old_generation,
            muse_refresh(UsageOutcome::Reading(superseded))
        ));
        assert_eq!(limits.snapshot, Some(live));
        assert_eq!(muse_footer_text(&limits, now_ms), "Muse 5h 70% wk 58%");

        let newer = Allowance::fixture(
            Some("Team"),
            now_ms + 1,
            Some((50.0, now_ms + 3_600_000)),
            None,
        );
        assert!(limits.observe(newer, true));
        assert_eq!(muse_footer_text(&limits, now_ms + 1), "Muse 5h 50%");
        assert!(
            muse_detail_lines(&limits, now_ms + 1)
                .iter()
                .any(|row| row == "Team")
        );
    }

    #[test]
    fn muse_limits_observe_ignores_echo_of_accepted_reading() {
        let as_of_ms = 1_700_000_000_000;
        let reading = Allowance::fixture(None, as_of_ms, Some((25.0, as_of_ms + 3_600_000)), None);
        let mut limits = MuseLimits::from_cached(Some(reading.clone()));
        limits.pending = true;
        limits.generation = 7;
        assert!(!limits.observe(reading.clone(), false));
        assert!(limits.pending);
        assert!(limits.finish(7, muse_refresh(UsageOutcome::NoUsage)));

        // After a missing-usage poll the same reading is accepted again so the
        // outcome returns to a clean live reading.
        assert!(limits.observe(reading.clone(), false));
        assert_eq!(limits.outcome, MuseLimitsOutcome::Reading);
        assert_eq!(limits.snapshot, Some(reading));
    }

    #[test]
    fn muse_limits_no_usage_adopts_newer_cross_process_cache() {
        let as_of_ms = 1_700_000_000_000;
        let now_ms = as_of_ms + 1;
        let old = Allowance::fixture(
            Some("Pro"),
            as_of_ms,
            Some((25.0, as_of_ms + 3_600_000)),
            None,
        );
        let newer =
            Allowance::fixture(Some("Team"), now_ms, Some((50.0, now_ms + 3_600_000)), None);
        let mut limits = MuseLimits::from_cached(Some(old.clone()));
        accept_muse_refresh(
            &mut limits,
            RefreshOutcome {
                outcome: UsageOutcome::NoUsage,
                cached: Some(newer.clone()),
            },
        );
        assert_eq!(limits.snapshot, Some(newer.clone()));
        assert_eq!(limits.outcome, MuseLimitsOutcome::NoUsage);
        assert_eq!(muse_footer_text(&limits, now_ms), "Muse 5h 50%");
        let rows = muse_detail_lines(&limits, now_ms);
        assert!(
            rows.iter().all(|row| row != MUSE_NO_USAGE_EXPLANATION),
            "{rows:?}"
        );
        assert!(rows.iter().any(|row| row == "Team"), "{rows:?}");

        accept_muse_refresh(
            &mut limits,
            RefreshOutcome {
                outcome: UsageOutcome::NoUsage,
                cached: Some(old),
            },
        );
        assert_eq!(limits.snapshot, Some(newer));
        assert_eq!(muse_footer_text(&limits, now_ms), "Muse 5h 50%");
    }

    #[test]
    fn muse_limits_uses_reported_window_duration_labels() {
        let as_of_ms = 1_700_000_000_000;
        for (duration_mins, footer_label, detail_label) in
            [(300, "5h", "5h"), (120, "2h", "2h"), (90, "90m", "90m")]
        {
            let limits = muse_limits_with(Allowance::fixture_with_duration(
                None,
                as_of_ms,
                Some((25.0, as_of_ms + 3_600_000, duration_mins)),
                None,
            ));
            assert_eq!(
                muse_footer_text(&limits, as_of_ms),
                format!("Muse {footer_label} 75%")
            );
            assert!(
                muse_detail_lines(&limits, as_of_ms)
                    .iter()
                    .any(|row| row.contains(&format!("  {detail_label}"))),
                "{duration_mins}"
            );
        }
    }

    #[test]
    fn muse_limits_over_quota_renders_zero_percent_error() {
        let palette = ThemePalette::default();
        let as_of_ms = 1_700_000_000_000;
        for used in [100.0, 105.0, 120.0, 150.0] {
            let limits = muse_limits_with(Allowance::fixture(
                None,
                as_of_ms,
                Some((used, as_of_ms + 3_600_000)),
                None,
            ));
            let spans = muse_footer_spans(&limits, as_of_ms);
            assert_eq!(spans[1].content, "0%", "{used}");
            assert_eq!(
                spans[1].style,
                palette.footer_style(FooterTone::Error),
                "{used}"
            );
            let rows = limits.detail_rows_at(as_of_ms);
            let value = rows
                .iter()
                .find_map(|row| match row {
                    HarnessLimitsDetailRow::Styled(segments)
                        if segments.iter().any(|(text, _)| text == "0%") =>
                    {
                        Some(segments.clone())
                    }
                    _ => None,
                })
                .unwrap_or_else(|| panic!("missing 0% detail row for {used}"));
            assert_eq!(
                value
                    .iter()
                    .find(|(text, _)| text == "0%")
                    .map(|(_, style)| *style),
                Some(DetailTextStyle::Error),
                "{used}"
            );
            let lines = muse_detail_lines(&limits, as_of_ms);
            assert!(
                lines.iter().any(|row| row.contains("0% left  resets in")),
                "{used}: {lines:?}"
            );
        }
    }

    fn sample_limits() -> ProviderRateLimitDetails {
        ProviderRateLimitDetails {
            provider: HarnessKind::Codex,
            explicit_reached: false,
            reset_credits: Default::default(),
            windows: vec![ProviderRateLimitWindow {
                duration_mins: CODEX_FIVE_HOUR_WINDOW_MINS,
                used_percent: 6.0,
                resets_at_epoch_secs: Some(2_000),
            }],
            detail: None,
        }
    }

    #[tokio::test]
    async fn limits_refresh_skips_removed_harness_after_settings_change() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let path = crate::harness_config::config_path(&root);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let stale = r#"{"harness_profiles":{"git":{"harness":"fake_claude"}}}"#;
        std::fs::write(&path, stale).unwrap();
        let refresh = refresh_harness_limits(root.clone(), true).await;
        assert!(refresh.entries.unwrap().is_empty());
        assert!(
            refresh
                .warning
                .unwrap()
                .contains("harness_profiles.git.harness")
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), stale);
        std::fs::write(path, "{}").unwrap();
        assert!(
            configured_role_harnesses(&root)
                .0
                .contains(&HarnessKind::Codex)
        );
    }

    #[tokio::test]
    async fn harness_limits_read_codex_for_charts_or_on_demand_once() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        for configured in [true, false] {
            if !configured {
                for info in HARNESS_ROLE_INFOS {
                    crate::harness_config::update_role_profile(&root, info.role, |profile| {
                        profile.harness = HarnessKind::Antigravity;
                        profile.model = Some("Gemini".into());
                    })
                    .unwrap();
                }
            }
            for relevant in [false, true] {
                let refresh = refresh_harness_limits_with_snapshot(
                    root.clone(),
                    Some(HarnessLimitStatus::CodexUsage(sample_limits(), 0)),
                    relevant,
                )
                .await;
                assert_eq!(refresh.warning, None);
                assert_eq!(
                    refresh.entries.unwrap().len(),
                    usize::from(configured || relevant)
                );
            }
        }
    }

    #[tokio::test]
    async fn codex_refresh_uses_one_successful_read() {
        let calls = Cell::new(0);
        let expected = sample_limits();

        let status = read_codex_limit_status(|| {
            calls.set(calls.get() + 1);
            std::future::ready(Ok(expected.clone()))
        })
        .await;

        assert!(
            matches!(status, HarnessLimitStatus::CodexUsage(details, _) if details == expected)
        );
        assert_eq!(calls.get(), 1);
    }

    #[tokio::test]
    async fn codex_refresh_uses_one_failed_read() {
        let calls = Cell::new(0);

        let status = read_codex_limit_status(|| {
            calls.set(calls.get() + 1);
            std::future::ready(Err(anyhow::anyhow!("read failed")))
        })
        .await;

        assert_eq!(
            status,
            HarnessLimitStatus::Error {
                message: "read failed".to_owned()
            }
        );
        assert_eq!(calls.get(), 1);
    }

    #[test]
    fn remaining_percentage_matches_codex_rounding() {
        for (used, expected) in [
            (0.0, "100%"),
            (100.0, "0%"),
            (6.4, "94%"),
            (6.5, "94%"),
            (6.6, "93%"),
        ] {
            assert_eq!(
                WindowValue::new(used, 300, None, false, 0, 0).text,
                expected
            );
        }
    }

    #[test]
    fn providers_grade_the_same_sample_and_keep_it_until_reset() {
        use crate::opencode_limits::{GoLimits, GoMeter, Snapshot};
        use FooterTone::{Error, Muted, Warning};
        let at = 100;
        let palette = ThemePalette::default();
        for (used, elapsed, expected, tone) in [
            (9.99, Some(1), "90%", Muted),
            (10.0, Some(8), "90%", Warning),
            (19.99, Some(1), "80%", Warning),
            (20.0, Some(1), "80%", Error),
            (24.999, Some(20), "75%", Muted),
            (25.0, Some(20), "75%", Warning),
            (29.999, Some(20), "70%", Warning),
            (30.0, Some(20), "70%", Error),
            (69.99, None, "30%", Muted),
            (70.0, None, "30%", Warning),
            (90.0, None, "10%", Error),
            (99.9, Some(99), "<1%", Muted),
            (100.0, Some(99), "0%", Error),
        ] {
            let seconds = elapsed.map(|pct| (100 - pct) * 180_i64);
            let reset = seconds.map(|secs| at + secs);
            let mut details = sample_limits();
            details.windows[0].used_percent = used;
            details.windows[0].resets_at_epoch_secs = reset;
            let entries = [HarnessLimitEntry {
                harness: HarnessKind::Codex,
                status: HarnessLimitStatus::CodexUsage(details, at),
            }];
            let mut agy = AntigravityLimits::default();
            agy.models.push(Some("Gemini".into()));
            agy.finish(
                Ok(
                    serde_json::from_value(serde_json::json!({"quota":{"gemini-5h":{
                        "remaining_fraction": (100.0 - used) / 100.0, "reset_in_seconds": seconds
                    }}}))
                    .unwrap(),
                ),
                at,
            );
            let mut go = OpenCodeLimits::default();
            let now = Instant::now();
            let generation = go.begin_refresh(now);
            let snapshot = Snapshot {
                workspace_digest: None,
                go: GoLimits {
                    rolling: Some(GoMeter {
                        used_percent: used,
                        limited: false,
                        resets_at_epoch_secs: reset,
                    }),
                    ..Default::default()
                },
                budgets: vec![],
            };
            go.finish(generation, Ok(snapshot.into()), now, at);
            let muse = MuseLimits {
                snapshot: Some(Allowance::fixture(
                    None,
                    at * 1000,
                    Some((used, reset.unwrap_or(at + 18_000 + 1) * 1000)),
                    None,
                )),
                outcome: MuseLimitsOutcome::Reading,
                ..Default::default()
            };
            for time in [at, reset.unwrap_or(500) - 1, reset.unwrap_or(500)] {
                let (text, grade) = if Some(time) == reset {
                    ("reset", Muted)
                } else {
                    (expected, tone)
                };
                for spans in [
                    harness_limits_footer_spans_at(&entries, false, palette, time).unwrap(),
                    agy.footer_lines(time, palette).remove(0).spans,
                    go.footer_line(&[], time, palette, 100).unwrap(),
                ] {
                    let value = spans.last().unwrap();
                    assert_eq!(value.content, text, "{used} at {time}");
                    assert_eq!(value.style, palette.footer_style(grade), "{used} at {time}");
                }
                let muse_spans = muse.footer_spans_at(time * 1000, palette);
                assert_eq!(muse_spans[1].content, text, "{used} at {time}");
                assert_eq!(
                    muse_spans[1].style,
                    palette.footer_style(grade),
                    "{used} at {time}"
                );
                assert!(
                    muse_spans.len() == 2 || muse_spans.len() == 3,
                    "{muse_spans:?}"
                );
            }
            if elapsed.is_none() {
                let muse_spans = muse.footer_spans_at(at * 1000, palette);
                assert_eq!(muse_spans[1].content, expected);
                assert_eq!(muse_spans[1].style, palette.footer_style(tone));
            }
        }
    }

    #[test]
    fn codex_usage_renders_remaining_percentages() {
        let entries = [HarnessLimitEntry {
            harness: HarnessKind::Codex,
            status: HarnessLimitStatus::CodexUsage(
                ProviderRateLimitDetails {
                    provider: HarnessKind::Codex,
                    explicit_reached: false,
                    reset_credits: Default::default(),
                    windows: vec![
                        ProviderRateLimitWindow {
                            duration_mins: CODEX_FIVE_HOUR_WINDOW_MINS,
                            used_percent: 6.0,
                            resets_at_epoch_secs: None,
                        },
                        ProviderRateLimitWindow {
                            duration_mins: CODEX_WEEKLY_WINDOW_MINS,
                            used_percent: 1.0,
                            resets_at_epoch_secs: None,
                        },
                    ],
                    detail: None,
                },
                0,
            ),
        }];

        assert_eq!(
            harness_limits_footer_at(&entries, false, 0).unwrap().0,
            "Codex 5h 94% wk 99%"
        );
        let detail = harness_limits_detail_lines_at(&entries, false, None, None, 0).join("\n");
        assert!(detail.contains("  5h      94% left"));
        assert!(detail.contains("  weekly  99% left"));
    }

    fn copilot_segments(limits: &CopilotLimits) -> Vec<(String, DetailTextStyle)> {
        match limits.detail_row() {
            HarnessLimitsDetailRow::Styled(segments) => segments,
            _ => panic!("expected a styled Copilot row"),
        }
    }

    fn copilot_row_text(limits: &CopilotLimits) -> String {
        copilot_segments(limits)
            .iter()
            .map(|(text, _)| text.as_str())
            .collect()
    }

    fn copilot_with_sample() -> CopilotLimits {
        CopilotLimits {
            sample: Some((
                Instant::now(),
                "Premium requests remaining 3 / 10".to_owned(),
            )),
            ..Default::default()
        }
    }

    #[test]
    fn copilot_limits_unavailable_row_is_a_single_error_span() {
        let palette = ThemePalette::default();
        let limits = CopilotLimits::default();
        assert_eq!(
            copilot_segments(&limits),
            vec![(
                "Account limits unavailable".to_owned(),
                DetailTextStyle::Error
            )]
        );
        let line = limits
            .detail_row()
            .into_line(palette, palette.muted_style());
        assert_eq!(line.spans.len(), 1);
        assert_eq!(line.spans[0].content, "Account limits unavailable");
        assert_eq!(line.spans[0].style.fg, Some(palette.error));
        assert_eq!(line.to_string(), "Account limits unavailable");
    }

    #[test]
    fn copilot_limits_stale_row_marks_only_the_stale_token_as_error() {
        let palette = ThemePalette::default();
        let mut limits = copilot_with_sample();
        limits.stale = true;
        assert_eq!(
            copilot_row_text(&limits),
            "Premium requests remaining 3 / 10 · just now · stale"
        );
        assert_eq!(
            copilot_segments(&limits),
            vec![
                (
                    "Premium requests remaining 3 / 10 · just now · ".to_owned(),
                    DetailTextStyle::Heading
                ),
                ("stale".to_owned(), DetailTextStyle::Error),
            ]
        );
        let line = limits
            .detail_row()
            .into_line(palette, palette.muted_style());
        assert_eq!(line.spans.len(), 2);
        assert_eq!(line.spans[0].style.fg, Some(palette.accent));
        assert_eq!(line.spans[1].content, "stale");
        assert_eq!(line.spans[1].style.fg, Some(palette.error));
    }

    #[test]
    fn copilot_limits_loading_and_success_rows_have_no_error_span() {
        let palette = ThemePalette::default();
        for pending in [true, false] {
            let limits = CopilotLimits {
                pending,
                due: !pending,
                ..Default::default()
            };
            assert_eq!(
                copilot_segments(&limits),
                vec![(
                    "Refreshing account limits".to_owned(),
                    DetailTextStyle::Heading
                )],
                "pending={pending}"
            );
            let line = limits
                .detail_row()
                .into_line(palette, palette.muted_style());
            assert!(
                line.spans
                    .iter()
                    .all(|span| span.style.fg == Some(palette.accent)),
                "pending={pending}: {:?}",
                line.spans
            );
        }

        for pending in [true, false] {
            let mut limits = copilot_with_sample();
            limits.pending = pending;
            limits.due = !pending;
            limits.stale = true;
            assert_eq!(
                copilot_row_text(&limits),
                "Premium requests remaining 3 / 10 · just now · refreshing",
                "pending={pending}"
            );
            assert!(
                copilot_segments(&limits)
                    .iter()
                    .all(|(_, style)| *style == DetailTextStyle::Heading),
                "pending={pending}"
            );
        }

        let limits = copilot_with_sample();
        assert_eq!(
            copilot_segments(&limits),
            vec![(
                "Premium requests remaining 3 / 10 · just now".to_owned(),
                DetailTextStyle::Heading
            )]
        );
        assert_eq!(
            copilot_row_text(&limits),
            "Premium requests remaining 3 / 10 · just now"
        );
        let line = limits
            .detail_row()
            .into_line(palette, palette.muted_style());
        assert!(
            line.spans
                .iter()
                .all(|span| span.style.fg == Some(palette.accent)),
            "{:?}",
            line.spans
        );
    }

    #[tokio::test]
    async fn muse_limits_skips_cli_poll_for_fresh_live_msp_reading_and_polls_when_needed() {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let shutdown = tokio_util::sync::CancellationToken::new();
        let t0 = Instant::now();
        let now_ms = 1_700_000_000_000;
        let known_tier = Allowance::fixture(
            Some("Pro"),
            now_ms,
            Some((25.0, now_ms + 3_600_000)),
            Some((40.0, now_ms + 604_800_000)),
        );

        let mut limits = MuseLimits::default();
        assert!(limits.observe_at(known_tier.clone(), true, t0));

        // Relevance switch clears `next`, yet fresh live MSP reading with known
        // tier and active windows skips spawning `muse usage --json`.
        limits.invalidate();
        assert!(limits.next.is_none());
        let t1 = t0 + Duration::from_secs(30);
        assert!(!limits.service_at(
            &tx,
            t1,
            now_ms + 30_000,
            &shutdown,
            crate::repo_temp::ProbeTempContext::none(),
        ));
        assert!(rx.try_recv().is_err());
        assert_eq!(limits.next, Some(t0 + MUSE_LIMITS_REFRESH_INTERVAL));

        // Opening the limits overlay while still fresh also skips forcing a poll.
        limits.on_open(now_ms + 30_000);
        assert!(!limits.service_at(
            &tx,
            t1,
            now_ms + 30_000,
            &shutdown,
            crate::repo_temp::ProbeTempContext::none(),
        ));
        assert!(rx.try_recv().is_err());

        // Once the live reading ages past MUSE_LIMITS_REFRESH_INTERVAL, CLI poll runs.
        let t_expired = t0 + MUSE_LIMITS_REFRESH_INTERVAL;
        assert!(limits.service_at(
            &tx,
            t_expired,
            now_ms + MUSE_LIMITS_REFRESH_INTERVAL.as_millis() as i64,
            &shutdown,
            crate::repo_temp::ProbeTempContext::none(),
        ));
        let TuiMessage::Refresh(TuiRefreshMessage::MuseLimits(gen_id, _)) =
            rx.recv().await.unwrap()
        else {
            panic!("expected Muse CLI poll after live interval elapsed");
        };
        assert!(limits.finish(gen_id, muse_refresh(UsageOutcome::Reading(known_tier))));

        // A tierless live MSP notification leaves `next` eligible so one CLI poll
        // can resolve the friendly display tier, and a second tierless live
        // notification arriving mid-poll does not cancel or duplicate that poll.
        let mut tierless = MuseLimits::default();
        let no_tier = Allowance::fixture(
            None,
            now_ms,
            Some((20.0, now_ms + 3_600_000)),
            Some((35.0, now_ms + 604_800_000)),
        );
        assert!(tierless.observe_at(no_tier, true, t0));
        assert!(tierless.next.is_none());
        assert!(tierless.service_at(
            &tx,
            t0,
            now_ms,
            &shutdown,
            crate::repo_temp::ProbeTempContext::none(),
        ));
        let TuiMessage::Refresh(TuiRefreshMessage::MuseLimits(tier_poll_gen, _)) =
            rx.recv().await.unwrap()
        else {
            panic!("expected tier-resolution Muse CLI poll");
        };
        let no_tier_newer = Allowance::fixture(
            None,
            now_ms + 5_000,
            Some((24.0, now_ms + 3_600_000)),
            Some((35.0, now_ms + 604_800_000)),
        );
        assert!(tierless.observe_at(no_tier_newer.clone(), true, t0 + Duration::from_secs(5)));
        assert_eq!(tierless.snapshot, Some(no_tier_newer));
        assert!(tierless.pending);
        assert!(!tierless.service_at(
            &tx,
            t0 + Duration::from_secs(5),
            now_ms + 5_000,
            &shutdown,
            crate::repo_temp::ProbeTempContext::none(),
        ));
        assert!(rx.try_recv().is_err());
        let resolved_tier = Allowance::fixture(
            Some("Pro"),
            now_ms + 5_000,
            Some((24.0, now_ms + 3_600_000)),
            Some((35.0, now_ms + 604_800_000)),
        );
        assert!(tierless.finish(
            tier_poll_gen,
            muse_refresh(UsageOutcome::Reading(resolved_tier.clone()))
        ));
        assert_eq!(tierless.snapshot, Some(resolved_tier));

        // A disk-cached reading (not observed via live MSP) still polls after
        // relevance invalidation.
        let cached =
            Allowance::fixture(Some("Pro"), now_ms, Some((25.0, now_ms + 3_600_000)), None);
        let mut from_disk = MuseLimits::from_cached(Some(cached));
        from_disk.invalidate();
        assert!(from_disk.service_at(
            &tx,
            t0,
            now_ms,
            &shutdown,
            crate::repo_temp::ProbeTempContext::none(),
        ));
        let _ = rx.recv().await.unwrap();
    }
}
