use super::*;

pub(super) fn codex_usage_status(
    five_hour_used_percent: f64,
    weekly_used_percent: f64,
    five_hour_resets_at_epoch_secs: Option<i64>,
    weekly_resets_at_epoch_secs: Option<i64>,
    rate_limit_reached: bool,
) -> HarnessLimitStatus {
    codex_usage_status_with_reset_credits(
        five_hour_used_percent,
        weekly_used_percent,
        five_hour_resets_at_epoch_secs,
        weekly_resets_at_epoch_secs,
        rate_limit_reached,
        None,
    )
}

pub(super) fn codex_usage_status_with_reset_credits(
    five_hour_used_percent: f64,
    weekly_used_percent: f64,
    five_hour_resets_at_epoch_secs: Option<i64>,
    weekly_resets_at_epoch_secs: Option<i64>,
    rate_limit_reached: bool,
    reset_credits_available: Option<u64>,
) -> HarnessLimitStatus {
    codex_usage_status_with_windows_and_reset_credits(
        vec![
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
        rate_limit_reached,
        reset_credits_available,
    )
}

pub(super) fn codex_usage_status_with_reset_credit_expiry(
    five_hour_used_percent: f64,
    weekly_used_percent: f64,
    five_hour_resets_at_epoch_secs: Option<i64>,
    weekly_resets_at_epoch_secs: Option<i64>,
    rate_limit_reached: bool,
    reset_credits_available: Option<u64>,
    reset_credit_expiries_at_epoch_secs: Vec<i64>,
) -> HarnessLimitStatus {
    codex_usage_status_with_windows_reset_credits_and_expiry(
        vec![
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
        rate_limit_reached,
        reset_credits_available,
        reset_credit_expiries_at_epoch_secs,
    )
}

pub(super) fn codex_usage_status_with_windows(
    windows: Vec<ProviderRateLimitWindow>,
    rate_limit_reached: bool,
) -> HarnessLimitStatus {
    codex_usage_status_with_windows_and_reset_credits(windows, rate_limit_reached, None)
}

pub(super) fn codex_usage_status_with_windows_and_reset_credits(
    windows: Vec<ProviderRateLimitWindow>,
    rate_limit_reached: bool,
    reset_credits_available: Option<u64>,
) -> HarnessLimitStatus {
    codex_usage_status_with_windows_reset_credits_and_expiry(
        windows,
        rate_limit_reached,
        reset_credits_available,
        Vec::new(),
    )
}

pub(super) fn codex_usage_status_with_windows_reset_credits_and_expiry(
    windows: Vec<ProviderRateLimitWindow>,
    rate_limit_reached: bool,
    reset_credits_available: Option<u64>,
    reset_credit_expiries_at_epoch_secs: Vec<i64>,
) -> HarnessLimitStatus {
    HarnessLimitStatus::CodexUsage(
        ProviderRateLimitDetails {
            provider: HarnessKind::Codex,
            explicit_reached: rate_limit_reached,
            reset_credits: crate::rate_limits::CodexResetCredits::from_payload(&json!({
                "availableCount": reset_credits_available,
                "credits": (!reset_credit_expiries_at_epoch_secs.is_empty()).then(|| reset_credit_expiries_at_epoch_secs.iter().map(|at| json!({"expiresAt": at})).collect::<Vec<_>>())
            })),
            windows,
            detail: None,
        },
        1_700_000_000,
    )
}

pub(super) fn expected_reset_credit_expiry_date_text(expires_at_epoch_secs: i64) -> String {
    let utc_time = OffsetDateTime::from_unix_timestamp(expires_at_epoch_secs).unwrap();
    let display_time = time::UtcOffset::current_local_offset()
        .map(|offset| utc_time.to_offset(offset))
        .unwrap_or(utc_time);
    format!(
        "{} {}, {}",
        short_month_name(display_time.month()),
        display_time.day(),
        display_time.year()
    )
}

pub(super) fn short_month_name(month: time::Month) -> &'static str {
    match month {
        time::Month::January => "Jan",
        time::Month::February => "Feb",
        time::Month::March => "Mar",
        time::Month::April => "Apr",
        time::Month::May => "May",
        time::Month::June => "Jun",
        time::Month::July => "Jul",
        time::Month::August => "Aug",
        time::Month::September => "Sep",
        time::Month::October => "Oct",
        time::Month::November => "Nov",
        time::Month::December => "Dec",
    }
}
