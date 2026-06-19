use super::*;
use crate::project_environment::ProjectCommandEnvironment;
use crate::rate_limits::{
    CODEX_FIVE_HOUR_WINDOW_MINS, CODEX_WEEKLY_WINDOW_MINS, ProviderRateLimitDetails,
    parse_codex_rate_limit_payload, read_codex_rate_limits,
};

pub(super) const HARNESS_LIMITS_REFRESH_INTERVAL: Duration = Duration::from_secs(300);
const CODEX_STATIC_WARNING_PERCENT: u32 = 70;
const CODEX_STATIC_ERROR_PERCENT: u32 = 90;
const CODEX_PACE_WARNING_FLOOR_PERCENT: u32 = 10;
const CODEX_PACE_ERROR_FLOOR_PERCENT: u32 = 20;
const CODEX_PACE_WARNING_RATIO: f64 = 1.25;
const CODEX_PACE_ERROR_RATIO: f64 = 1.5;
const SECONDS_PER_MINUTE: i128 = 60;
const RESET_CREDIT_EXPIRY_DATE_FORMAT: &[time::format_description::FormatItem<'static>] =
    time::macros::format_description!("[month repr:short] [day padding:none], [year]");

#[derive(Debug, Clone, PartialEq)]
pub(super) struct HarnessLimitEntry {
    pub(super) harness: HarnessKind,
    pub(super) status: HarnessLimitStatus,
}

#[derive(Debug, Clone, PartialEq)]
pub(super) enum HarnessLimitStatus {
    CodexUsage(ProviderRateLimitDetails),
    Unavailable { reason: String },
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

pub(super) async fn refresh_harness_limits(base: Utf8PathBuf) -> HarnessLimitsRefresh {
    let (harnesses, mut warning) = configured_role_harnesses(&base);
    let mut entries = Vec::new();
    for harness in harnesses {
        let status = match harness.real_kind() {
            HarnessKind::Codex => read_codex_limit_status(|| collect_codex_limits(&base)).await,
            HarnessKind::Claude | HarnessKind::Antigravity | HarnessKind::OpenCode => {
                HarnessLimitStatus::Unavailable {
                    reason: "no rolling percentage API".to_owned(),
                }
            }
            HarnessKind::FakeCodex
            | HarnessKind::FakeClaude
            | HarnessKind::FakeAntigravity
            | HarnessKind::FakeOpenCode => HarnessLimitStatus::Unavailable {
                reason: "fake harness".to_owned(),
            },
        };
        entries.push(HarnessLimitEntry { harness, status });
    }
    if let Some(error_summary) = harness_limit_error_summary(&entries) {
        warning = Some(match warning {
            Some(warning) => format!("{warning}; {error_summary}"),
            None => error_summary,
        });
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
        Ok(limits) => HarnessLimitStatus::CodexUsage(limits),
        Err(error) => HarnessLimitStatus::Error {
            message: format!("{error:#}"),
        },
    }
}

pub(super) fn configured_role_harnesses(base: &Utf8Path) -> (Vec<HarnessKind>, Option<String>) {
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

pub(super) fn harness_limits_detail_lines(
    entries: &[HarnessLimitEntry],
    pending: bool,
    last_refresh_elapsed: Option<Duration>,
    warning: Option<&str>,
) -> Vec<String> {
    harness_limits_detail_lines_at(
        entries,
        pending,
        last_refresh_elapsed,
        warning,
        current_epoch_secs(),
    )
}

pub(super) fn harness_limits_detail_lines_at(
    entries: &[HarnessLimitEntry],
    pending: bool,
    last_refresh_elapsed: Option<Duration>,
    warning: Option<&str>,
    now_epoch_secs: i64,
) -> Vec<String> {
    let mut lines = Vec::new();
    if pending {
        lines.push("refreshing".to_owned());
    } else if entries.is_empty() {
        lines.push("not refreshed".to_owned());
    }
    if let Some(elapsed) = last_refresh_elapsed {
        lines.push(format!("Refreshed: {}", relative_elapsed_text(elapsed)));
    }
    if let Some(warning) = warning.filter(|warning| !warning.trim().is_empty()) {
        lines.push(format!("warning: {warning}"));
    }
    if entries.is_empty() {
        if pending {
            lines.push("loading harness limits".to_owned());
        }
        return lines;
    }
    if !lines.is_empty() {
        lines.push(String::new());
    }
    for (index, entry) in entries.iter().enumerate() {
        if index > 0 {
            lines.push(String::new());
        }
        lines.extend(harness_limit_detail_lines_for_entry(entry, now_epoch_secs));
    }
    lines
}

fn harness_limit_detail_lines_for_entry(
    entry: &HarnessLimitEntry,
    now_epoch_secs: i64,
) -> Vec<String> {
    let mut lines = vec![harness_limit_detail_header(entry.harness).to_owned()];
    match &entry.status {
        HarnessLimitStatus::CodexUsage(limits) => {
            for window in codex_usage_windows(limits) {
                lines.push(format!(
                    "  {:<6} {:>3}% left  {}",
                    window.detail_label,
                    remaining_percent(window.used_percent),
                    reset_detail_text(window.resets_at_epoch_secs, now_epoch_secs)
                ));
            }
            if limits.is_reached() {
                lines.push("  Rate Limit Reached".to_owned());
            }
            if let Some(reset_credits_available) = limits.reset_credits_available {
                lines.extend(reset_credit_detail_lines(
                    reset_credits_available,
                    &limits.reset_credit_expiries_at_epoch_secs,
                    now_epoch_secs,
                ));
            }
        }
        HarnessLimitStatus::Unavailable { reason } => {
            lines.push(format!("  unavailable: {reason}"));
        }
        HarnessLimitStatus::Error { message } => {
            lines.push(format!("  error: {message}"));
        }
    }
    lines
}

fn push_codex_footer_segments(
    segments: &mut Vec<HarnessLimitFooterSegment>,
    entry: &HarnessLimitEntry,
    limits: &ProviderRateLimitDetails,
    now_epoch_secs: i64,
) {
    let windows = codex_usage_windows(limits);
    if windows.is_empty() {
        if limits.is_reached() {
            segments.push(HarnessLimitFooterSegment {
                text: format!("{} Rate Limit Reached", harness_limit_label(entry.harness)),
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
        segments.push(HarnessLimitFooterSegment {
            text: format!("{}%", remaining_percent(window.used_percent)),
            tone: codex_limit_percent_tone(
                rounded_percent(window.used_percent),
                window.duration_mins,
                window.resets_at_epoch_secs,
                limits.is_reached(),
                now_epoch_secs,
            ),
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

fn reset_credit_detail_lines(
    reset_credits_available: u64,
    expiries_at_epoch_secs: &[i64],
    now_epoch_secs: i64,
) -> Vec<String> {
    let mut lines = vec![
        "Reset Credits".to_owned(),
        format!("  {reset_credits_available} available"),
    ];
    lines.extend(expiries_at_epoch_secs.iter().map(|&expires_at_epoch_secs| {
        format!(
            "  expires {} ({})",
            reset_credit_expiry_date_text(expires_at_epoch_secs),
            relative_epoch_text(expires_at_epoch_secs, now_epoch_secs)
        )
    }));
    lines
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
                text: "loading".to_owned(),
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
            HarnessLimitStatus::CodexUsage(limits) => {
                push_codex_footer_segments(&mut segments, entry, limits, now_epoch_secs);
            }
            HarnessLimitStatus::Unavailable { .. } => {
                segments.push(HarnessLimitFooterSegment {
                    text: format!("{} n/a", harness_limit_label(entry.harness)),
                    tone: FooterTone::Muted,
                });
            }
            HarnessLimitStatus::Error { .. } => {
                segments.push(HarnessLimitFooterSegment {
                    text: format!("{} error", harness_limit_label(entry.harness)),
                    tone: FooterTone::Error,
                });
            }
        }
    }
    Some(segments)
}

pub(super) fn harness_limit_error_summary(entries: &[HarnessLimitEntry]) -> Option<String> {
    let errors = entries
        .iter()
        .filter_map(|entry| match &entry.status {
            HarnessLimitStatus::Error { message } => {
                Some(format!("{} {message}", harness_limit_label(entry.harness)))
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    (!errors.is_empty()).then(|| format!("harness limits unavailable: {}", errors.join("; ")))
}

pub(super) fn codex_limit_percent_tone(
    used_percent: u32,
    window_duration_mins: u64,
    resets_at_epoch_secs: Option<i64>,
    rate_limit_reached: bool,
    now_epoch_secs: i64,
) -> FooterTone {
    if rate_limit_reached {
        return FooterTone::Error;
    }
    let Some(resets_at_epoch_secs) = resets_at_epoch_secs else {
        return codex_static_limit_percent_tone(used_percent);
    };
    codex_pace_aware_limit_percent_tone(
        used_percent,
        window_duration_mins,
        resets_at_epoch_secs,
        now_epoch_secs,
    )
}

fn codex_static_limit_percent_tone(used_percent: u32) -> FooterTone {
    if used_percent >= CODEX_STATIC_ERROR_PERCENT {
        FooterTone::Error
    } else if used_percent >= CODEX_STATIC_WARNING_PERCENT {
        FooterTone::Warning
    } else {
        FooterTone::Muted
    }
}

fn codex_pace_aware_limit_percent_tone(
    used_percent: u32,
    window_duration_mins: u64,
    resets_at_epoch_secs: i64,
    now_epoch_secs: i64,
) -> FooterTone {
    let duration_secs = i128::from(window_duration_mins).saturating_mul(SECONDS_PER_MINUTE);
    if duration_secs == 0 {
        return codex_static_limit_percent_tone(used_percent);
    }
    let remaining_secs = i128::from(resets_at_epoch_secs) - i128::from(now_epoch_secs);
    let elapsed_secs = (duration_secs - remaining_secs).clamp(0, duration_secs);
    let pace_ratio = if elapsed_secs == 0 {
        f64::INFINITY
    } else {
        let expected_percent = (elapsed_secs as f64 / duration_secs as f64) * 100.0;
        used_percent as f64 / expected_percent
    };
    if used_percent >= CODEX_PACE_ERROR_FLOOR_PERCENT && pace_ratio >= CODEX_PACE_ERROR_RATIO {
        FooterTone::Error
    } else if used_percent >= CODEX_PACE_WARNING_FLOOR_PERCENT
        && pace_ratio >= CODEX_PACE_WARNING_RATIO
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

async fn collect_codex_limits(base: &Utf8Path) -> Result<ProviderRateLimitDetails> {
    let value = read_codex_rate_limits(
        base.to_path_buf(),
        None,
        ProjectCommandEnvironment::default(),
    )
    .await?;
    parse_codex_rate_limit_payload(&value)
}

fn rounded_percent(value: f64) -> u32 {
    value.round().clamp(0.0, 100.0) as u32
}

fn remaining_percent(used_percent: f64) -> u32 {
    rounded_percent(100.0 - used_percent)
}

fn current_epoch_secs() -> i64 {
    OffsetDateTime::now_utc().unix_timestamp()
}

fn harness_limit_label(harness: HarnessKind) -> &'static str {
    match harness.real_kind() {
        HarnessKind::Codex => "Codex",
        HarnessKind::Claude => "Claude",
        HarnessKind::Antigravity => "Antigravity",
        HarnessKind::OpenCode => "opencode",
        HarnessKind::FakeCodex
        | HarnessKind::FakeClaude
        | HarnessKind::FakeAntigravity
        | HarnessKind::FakeOpenCode => harness.display_name(),
    }
}

#[cfg(test)]
mod refresh_tests {
    use std::cell::Cell;

    use crate::rate_limits::ProviderRateLimitWindow;

    use super::*;

    fn sample_limits() -> ProviderRateLimitDetails {
        ProviderRateLimitDetails {
            provider: HarnessKind::Codex,
            explicit_reached: false,
            reset_credits_available: None,
            reset_credit_expiries_at_epoch_secs: Vec::new(),
            windows: vec![ProviderRateLimitWindow {
                duration_mins: CODEX_FIVE_HOUR_WINDOW_MINS,
                used_percent: 6.0,
                resets_at_epoch_secs: Some(2_000),
            }],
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

        assert_eq!(status, HarnessLimitStatus::CodexUsage(expected));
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
        assert_eq!(remaining_percent(0.0), 100);
        assert_eq!(remaining_percent(100.0), 0);
        assert_eq!(remaining_percent(6.0), 94);
        assert_eq!(remaining_percent(1.0), 99);
        assert_eq!(remaining_percent(6.4), 94);
        assert_eq!(remaining_percent(6.5), 94);
        assert_eq!(remaining_percent(6.6), 93);
    }

    #[test]
    fn codex_usage_renders_remaining_percentages() {
        let entries = [HarnessLimitEntry {
            harness: HarnessKind::Codex,
            status: HarnessLimitStatus::CodexUsage(ProviderRateLimitDetails {
                provider: HarnessKind::Codex,
                explicit_reached: false,
                reset_credits_available: None,
                reset_credit_expiries_at_epoch_secs: Vec::new(),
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
            }),
        }];

        assert_eq!(
            harness_limits_footer_at(&entries, false, 0).unwrap().0,
            "Codex 5h 94% wk 99%"
        );
        let detail = harness_limits_detail_lines_at(&entries, false, None, None, 0).join("\n");
        assert!(detail.contains("  5h      94% left"));
        assert!(detail.contains("  weekly  99% left"));
    }
}
