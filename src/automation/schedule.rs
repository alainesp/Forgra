use std::collections::BTreeMap;

use anyhow::{Context, Result, anyhow, bail};
use time::format_description::well_known::Rfc3339;
use time::{Duration, OffsetDateTime, Time, Weekday};

use super::candidate::AutomationCandidate;
use super::types::{
    AutomationRuleConfig, AutomationRunReport, AutomationState, AutomationTriggerConfig,
    FireOrigin, WeeklyAtConfig,
};
use crate::artifacts::{AutomationTaskSource, AutomationTriggerKind};

struct RecoveredScheduleState {
    next_due: Option<OffsetDateTime>,
    last_error: Option<String>,
}

pub(super) fn consume_recovered_fire_key(
    rule_map: &BTreeMap<String, &AutomationRuleConfig>,
    state: &mut AutomationState,
    source: &AutomationTaskSource,
    now: OffsetDateTime,
    report: &mut AutomationRunReport,
) {
    let rule_state = state.rule_mut(&source.rule_id);
    rule_state.record_fire(&source.fire_key, source.fired_at, FireOrigin::Recovered);
    if source.trigger_kind != AutomationTriggerKind::Schedule {
        return;
    }
    let recovered = recovered_schedule_state(
        rule_map,
        &source.rule_id,
        &source.fire_key,
        now,
        rule_state.next_due,
    );
    if let Some(next_due) = recovered.next_due {
        rule_state.next_due = Some(next_due);
    }
    if let Some(error) = recovered.last_error {
        report.record_error(state, &source.rule_id, error, Some(source.fire_key.clone()));
    }
}

fn recovered_schedule_state(
    rule_map: &BTreeMap<String, &AutomationRuleConfig>,
    rule_id: &str,
    fire_key: &str,
    now: OffsetDateTime,
    pending: Option<OffsetDateTime>,
) -> RecoveredScheduleState {
    let Some(rule) = rule_map.get(rule_id) else {
        return RecoveredScheduleState {
            next_due: None,
            last_error: Some(format!(
                "recovered schedule fire key '{fire_key}' but rule '{rule_id}' is not configured"
            )),
        };
    };
    if !matches!(rule.trigger, AutomationTriggerConfig::Schedule { .. }) {
        return RecoveredScheduleState {
            next_due: None,
            last_error: Some(format!(
                "recovered schedule fire key '{fire_key}' but rule '{rule_id}' is not a schedule rule"
            )),
        };
    }

    let parsed = parse_recovered_schedule_due(rule_id, fire_key);
    // A different occurrence can be overdue even while recovering this one.
    if let Some(due) = pending
        && parsed.as_ref().ok() != Some(&due)
        && Schedule::from_rule(rule).is_ok_and(|schedule| schedule.matches(due))
    {
        return RecoveredScheduleState {
            next_due: Some(due),
            last_error: parsed.err().map(|error| {
                format!("failed to parse recovered schedule fire key '{fire_key}': {error:#}")
            }),
        };
    }
    let due_at = match parsed {
        Ok(due_at) => due_at,
        Err(parse_error) => {
            return recovered_schedule_fallback(rule, fire_key, now, "parse", &parse_error);
        }
    };
    match next_schedule_due_after(rule, due_at, now) {
        Ok(next_due) => RecoveredScheduleState {
            next_due: Some(next_due),
            last_error: None,
        },
        Err(advance_error) => {
            recovered_schedule_fallback(rule, fire_key, now, "advance", &advance_error)
        }
    }
}

fn recovered_schedule_fallback(
    rule: &AutomationRuleConfig,
    fire_key: &str,
    now: OffsetDateTime,
    stage: &str,
    error: &anyhow::Error,
) -> RecoveredScheduleState {
    match next_schedule_due_after(rule, now, now) {
        Ok(next_due) => RecoveredScheduleState {
            next_due: Some(next_due),
            last_error: Some(format!(
                "failed to {stage} recovered schedule fire key '{fire_key}': {error:#}; recomputed next_due from configuration"
            )),
        },
        Err(recompute_error) => RecoveredScheduleState {
            next_due: None,
            last_error: Some(format!(
                "failed to {stage} recovered schedule fire key '{fire_key}': {error:#}; failed to recompute next_due: {recompute_error:#}"
            )),
        },
    }
}

fn parse_recovered_schedule_due(rule_id: &str, fire_key: &str) -> Result<OffsetDateTime> {
    let prefix = format!("schedule:{rule_id}:");
    let due_at = fire_key
        .strip_prefix(&prefix)
        .ok_or_else(|| anyhow!("expected fire key prefix '{prefix}'"))?;
    OffsetDateTime::parse(due_at, &Rfc3339)
        .with_context(|| format!("parsing schedule due timestamp '{due_at}'"))
}

#[derive(Clone, Copy)]
pub(super) enum Schedule {
    Interval(i64),
    Calendar {
        weekday: Option<Weekday>,
        clock: Time,
    },
}

impl Schedule {
    pub(super) fn from_rule(rule: &AutomationRuleConfig) -> Result<Self> {
        let AutomationTriggerConfig::Schedule {
            every,
            daily_at,
            weekly_at,
        } = &rule.trigger
        else {
            bail!("rule '{}' is not a schedule rule", rule.id);
        };
        match (every, daily_at, weekly_at) {
            (Some(every), None, None) => {
                if every.seconds == 0 {
                    bail!("schedule every for rule '{}' must be positive", rule.id);
                }
                let span = time::PrimitiveDateTime::MAX - time::PrimitiveDateTime::MIN;
                if every.seconds > span.whole_seconds() as u64 {
                    bail!(
                        "schedule every for rule '{}' exceeds the supported date range",
                        rule.id
                    );
                }
                Ok(Self::Interval(every.seconds as i64))
            }
            (None, Some(time), None) => Ok(Self::Calendar {
                weekday: None,
                clock: parse_clock_time(time)
                    .with_context(|| format!("invalid daily_at for rule '{}'", rule.id))?,
            }),
            (None, None, Some(weekly)) => {
                let (weekday, clock) = parse_weekly_at(weekly)
                    .with_context(|| format!("invalid weekly_at for rule '{}'", rule.id))?;
                Ok(Self::Calendar {
                    weekday: Some(weekday),
                    clock,
                })
            }
            _ => bail!(
                "schedule trigger for rule '{}' must set exactly one of every, daily_at, or weekly_at",
                rule.id
            ),
        }
    }

    fn matches(self, due: OffsetDateTime) -> bool {
        match self {
            Self::Interval(_) => true,
            Self::Calendar { weekday, clock } => due
                .checked_to_offset(time::UtcOffset::UTC)
                .is_some_and(|due| {
                    due.time() == clock && weekday.is_none_or(|day| day == due.weekday())
                }),
        }
    }

    fn next_after(self, due: OffsetDateTime, now: OffsetDateTime) -> Result<OffsetDateTime> {
        let next = match self {
            Self::Interval(seconds) => {
                let elapsed = (now - due).whole_seconds().max(0);
                let periods = elapsed / seconds + 1;
                let advance = seconds
                    .checked_mul(periods)
                    .context("schedule interval overflow")?;
                due.checked_add(Duration::seconds(advance))
            }
            Self::Calendar { weekday, clock } => {
                let after = now
                    .max(due)
                    .checked_to_offset(time::UtcOffset::UTC)
                    .context("schedule date overflow")?;
                let days = match weekday {
                    Some(day) => (i64::from(day.number_days_from_monday())
                        - i64::from(after.weekday().number_days_from_monday()))
                    .rem_euclid(7),
                    None => 0,
                };
                let days = if days == 0 && clock <= after.time() {
                    if weekday.is_some() { 7 } else { 1 }
                } else {
                    days
                };
                after
                    .date()
                    .with_time(clock)
                    .assume_utc()
                    .checked_add(Duration::days(days))
            }
        };
        next.context("schedule date overflow")
    }
}

pub(super) fn schedule_candidate(
    rule: &AutomationRuleConfig,
    state: &mut AutomationState,
    now: OffsetDateTime,
) -> Result<Option<(AutomationCandidate, String)>> {
    let schedule = Schedule::from_rule(rule)?;
    let state = state.rule_mut(&rule.id);
    let due_at = match state.next_due.filter(|due| schedule.matches(*due)) {
        Some(due) => due,
        None if matches!(schedule, Schedule::Interval(_)) => now,
        None => schedule.next_after(now, now)?,
    };
    state.next_due = Some(due_at);
    if due_at > now {
        return Ok(None);
    }
    let candidate = AutomationCandidate::Schedule { due_at };
    let key = candidate.fire_key(rule);
    if state.fired_keys.contains(&key) {
        state.next_due = Some(schedule.next_after(due_at, now)?);
        return Ok(None);
    }
    Ok(Some((candidate, key)))
}

pub(super) fn next_schedule_due_after(
    rule: &AutomationRuleConfig,
    due_at: OffsetDateTime,
    now: OffsetDateTime,
) -> Result<OffsetDateTime> {
    Schedule::from_rule(rule)?.next_after(due_at, now)
}

pub(super) fn parse_duration_seconds(text: &str) -> Result<u64> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        bail!("duration cannot be empty");
    }
    let (number, multiplier) = match trimmed.chars().last() {
        Some('s') => (&trimmed[..trimmed.len() - 1], 1),
        Some('m') => (&trimmed[..trimmed.len() - 1], 60),
        Some('h') => (&trimmed[..trimmed.len() - 1], 60 * 60),
        Some('d') => (&trimmed[..trimmed.len() - 1], 24 * 60 * 60),
        Some(ch) if ch.is_ascii_digit() => (trimmed, 1),
        _ => bail!("duration must end in s, m, h, or d"),
    };
    let value: u64 = number
        .parse()
        .with_context(|| format!("invalid duration '{text}'"))?;
    if value == 0 {
        bail!("duration must be positive");
    }
    value.checked_mul(multiplier).context("duration overflow")
}

pub(super) fn parse_clock_time(text: &str) -> Result<Time> {
    let trimmed = text.trim();
    let parts = trimmed.split(':').collect::<Vec<_>>();
    if parts.len() != 2 {
        bail!("time must use HH:MM");
    }
    let hour: u8 = parts[0]
        .parse()
        .with_context(|| format!("invalid hour in '{text}'"))?;
    let minute: u8 = parts[1]
        .parse()
        .with_context(|| format!("invalid minute in '{text}'"))?;
    Time::from_hms(hour, minute, 0).map_err(|_| anyhow!("time must be between 00:00 and 23:59"))
}

pub(super) fn parse_weekly_at(config: &WeeklyAtConfig) -> Result<(Weekday, Time)> {
    match config {
        WeeklyAtConfig::Text(text) => {
            let parts = text.split_whitespace().collect::<Vec<_>>();
            if parts.len() != 2 {
                bail!("weekly_at must use '<weekday> HH:MM'");
            }
            Ok((parse_weekday(parts[0])?, parse_clock_time(parts[1])?))
        }
        WeeklyAtConfig::Parts { weekday, time } => {
            Ok((parse_weekday(weekday)?, parse_clock_time(time)?))
        }
    }
}

fn parse_weekday(text: &str) -> Result<Weekday> {
    match text.trim().to_ascii_lowercase().as_str() {
        "mon" | "monday" => Ok(Weekday::Monday),
        "tue" | "tuesday" => Ok(Weekday::Tuesday),
        "wed" | "wednesday" => Ok(Weekday::Wednesday),
        "thu" | "thursday" => Ok(Weekday::Thursday),
        "fri" | "friday" => Ok(Weekday::Friday),
        "sat" | "saturday" => Ok(Weekday::Saturday),
        "sun" | "sunday" => Ok(Weekday::Sunday),
        _ => bail!("unknown weekday '{text}'"),
    }
}

pub(super) fn format_datetime(value: OffsetDateTime) -> String {
    value.format(&Rfc3339).unwrap_or_else(|_| value.to_string())
}

#[cfg(test)]
mod tests {
    use super::super::types::EverySchedule;
    use super::*;
    use crate::automation::test_support::{rule_map, schedule_rule};

    fn every_minute_rule() -> AutomationRuleConfig {
        schedule_rule(
            AutomationTriggerConfig::Schedule {
                every: Some(EverySchedule { seconds: 60 }),
                daily_at: None,
                weekly_at: None,
            },
            "{{schedule.due_at}}",
        )
    }

    #[test]
    fn calendar_boundaries_edits_and_long_gaps_use_the_configured_weekday() {
        let now = time::macros::datetime!(2026-01-05 12:00 UTC);
        for (daily_at, weekly_at, days) in [
            (Some("12:00".to_owned()), None, 1),
            (None, Some(WeeklyAtConfig::Text("Mon 12:00".to_owned())), 7),
        ] {
            let rule = schedule_rule(
                AutomationTriggerConfig::Schedule {
                    every: None,
                    daily_at,
                    weekly_at,
                },
                "prompt",
            );
            let mut state = AutomationState::default();
            assert!(
                schedule_candidate(&rule, &mut state, now)
                    .unwrap()
                    .is_none()
            );
            assert_eq!(
                state.rules["nightly"].next_due,
                Some(now + Duration::days(days))
            );
            let old = now - Duration::weeks(3000) - Duration::hours(1);
            state.rule_mut("nightly").next_due = Some(old);
            assert!(
                schedule_candidate(&rule, &mut state, now)
                    .unwrap()
                    .is_none()
            );
            assert_eq!(
                state.rules["nightly"].next_due,
                Some(now + Duration::days(days))
            );
            assert!(
                next_schedule_due_after(&rule, now, time::PrimitiveDateTime::MAX.assume_utc())
                    .is_err()
            );
        }
        let rule = schedule_rule(
            AutomationTriggerConfig::Schedule {
                every: None,
                daily_at: None,
                weekly_at: Some(WeeklyAtConfig::Text("Wed 12:00".to_owned())),
            },
            "prompt",
        );
        let due = now - Duration::weeks(4000);
        let mut state = AutomationState::default();
        state.rule_mut("nightly").next_due = Some(due);
        assert!(
            schedule_candidate(&rule, &mut state, now)
                .unwrap()
                .is_none()
        );
        assert_eq!(
            state.rules["nightly"].next_due,
            Some(now + Duration::days(2))
        );
        assert_eq!(
            next_schedule_due_after(&rule, due, now).unwrap(),
            now + Duration::days(2)
        );
    }

    #[test]
    fn interval_keeps_pending_time_once_and_skips_consumed_occurrences() {
        let now = time::macros::datetime!(2026-01-05 12:00 UTC);
        let due = now - Duration::seconds(93);
        let rule = every_minute_rule();
        let mut state = AutomationState::default();
        state.rule_mut("nightly").next_due = Some(due);
        let (_, key) = schedule_candidate(&rule, &mut state, now).unwrap().unwrap();
        assert_eq!(key, format!("schedule:nightly:{}", format_datetime(due)));
        state
            .rule_mut("nightly")
            .record_fire(&key, now, FireOrigin::Prepared);
        assert!(
            schedule_candidate(&rule, &mut state, now)
                .unwrap()
                .is_none()
        );
        assert_eq!(
            state.rules["nightly"].next_due,
            Some(due + Duration::minutes(2))
        );
        let max = time::PrimitiveDateTime::MAX.assume_utc();
        assert!(next_schedule_due_after(&rule, max, max).is_err());
    }

    #[test]
    fn schedule_next_fire_coalesces_missed_every_windows() {
        let rule = every_minute_rule();
        let due = OffsetDateTime::from_unix_timestamp(1_700_000_000).unwrap();
        let now = due + Duration::minutes(5) + Duration::seconds(5);

        let next = next_schedule_due_after(&rule, due, now).unwrap();

        assert!(next > now);
        assert_eq!(next, due + Duration::minutes(6));
    }

    #[test]
    fn recovered_schedule_advances_valid_fire_key_without_error() {
        let due_at = OffsetDateTime::from_unix_timestamp(1_700_000_000).unwrap();
        let now = due_at + Duration::minutes(5) + Duration::seconds(5);
        let fire_key = format!("schedule:nightly:{}", format_datetime(due_at));
        let rules = vec![every_minute_rule()];
        let rules_by_id = rule_map(&rules);

        let recovered = recovered_schedule_state(&rules_by_id, "nightly", &fire_key, now, None);

        assert_eq!(recovered.next_due, Some(due_at + Duration::minutes(6)));
        assert_eq!(recovered.last_error, None);
    }

    #[test]
    fn recovered_schedule_parse_failure_recomputes_with_exact_error() {
        let now = OffsetDateTime::from_unix_timestamp(1_700_000_000).unwrap();
        let fire_key = "timer:nightly:2023-11-14T22:13:20Z";
        let rules = vec![every_minute_rule()];
        let rules_by_id = rule_map(&rules);

        let recovered = recovered_schedule_state(&rules_by_id, "nightly", fire_key, now, None);

        assert_eq!(recovered.next_due, Some(now + Duration::minutes(1)));
        assert_eq!(
            recovered.last_error.as_deref(),
            Some(
                "failed to parse recovered schedule fire key 'timer:nightly:2023-11-14T22:13:20Z': expected fire key prefix 'schedule:nightly:'; recomputed next_due from configuration"
            )
        );
    }

    #[test]
    fn recovered_schedule_advance_and_recompute_fail_with_exact_error() {
        let due_at = OffsetDateTime::from_unix_timestamp(1_700_000_000).unwrap();
        let now = due_at + Duration::seconds(1);
        let fire_key = format!("schedule:nightly:{}", format_datetime(due_at));
        let rules = vec![schedule_rule(
            AutomationTriggerConfig::Schedule {
                every: None,
                daily_at: Some("malformed".to_owned()),
                weekly_at: None,
            },
            "{{schedule.due_at}}",
        )];
        let rules_by_id = rule_map(&rules);

        let recovered = recovered_schedule_state(&rules_by_id, "nightly", &fire_key, now, None);

        assert_eq!(recovered.next_due, None);
        assert_eq!(
            recovered.last_error,
            Some(format!(
                "failed to advance recovered schedule fire key '{fire_key}': invalid daily_at for rule 'nightly': time must use HH:MM; failed to recompute next_due: invalid daily_at for rule 'nightly': time must use HH:MM"
            ))
        );
    }

    #[test]
    fn clock_time_parser_preserves_accepted_inputs_and_diagnostics() {
        for (text, hour, minute) in [(" 7:5 ", 7, 5), ("00:00", 0, 0), ("23:59", 23, 59)] {
            assert_eq!(
                parse_clock_time(text).unwrap(),
                Time::from_hms(hour, minute, 0).unwrap(),
                "accepted input {text:?}"
            );
        }

        for (text, expected) in [
            ("12", "time must use HH:MM"),
            ("12:30:40", "time must use HH:MM"),
            ("hour:30", "invalid hour in 'hour:30'"),
            ("12:minute", "invalid minute in '12:minute'"),
            ("24:00", "time must be between 00:00 and 23:59"),
            ("23:60", "time must be between 00:00 and 23:59"),
        ] {
            assert_eq!(
                parse_clock_time(text).unwrap_err().to_string(),
                expected,
                "rejected input {text:?}"
            );
        }
    }
}
