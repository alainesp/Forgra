use std::collections::BTreeMap;

use anyhow::{Context, Result, anyhow, bail};
use time::format_description::well_known::Rfc3339;
use time::{Duration, OffsetDateTime, Time, Weekday};

use super::candidate::AutomationCandidate;
use super::types::{
    AutomationRuleConfig, AutomationState, AutomationTriggerConfig, WeeklyAtConfig,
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
) {
    let schedule_state = (source.trigger_kind == AutomationTriggerKind::Schedule)
        .then(|| recovered_schedule_state(rule_map, &source.rule_id, &source.fire_key, now));
    let rule_state = state.rule_mut(&source.rule_id);
    rule_state.fired_keys.insert(source.fire_key.clone());
    rule_state.last_fire_key = Some(source.fire_key.clone());
    rule_state.last_fired_at = Some(source.fired_at);
    if let Some(schedule_state) = schedule_state {
        if let Some(next_due) = schedule_state.next_due {
            rule_state.next_due = Some(next_due);
        }
        rule_state.last_error = schedule_state.last_error;
    } else {
        rule_state.last_error = None;
    }
}

fn recovered_schedule_state(
    rule_map: &BTreeMap<String, &AutomationRuleConfig>,
    rule_id: &str,
    fire_key: &str,
    now: OffsetDateTime,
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

    let due_at = match parse_recovered_schedule_due(rule_id, fire_key) {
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
    match first_future_schedule_due(rule, now) {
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

fn first_future_schedule_due(
    rule: &AutomationRuleConfig,
    now: OffsetDateTime,
) -> Result<OffsetDateTime> {
    let due_at = initial_schedule_due(rule, now)?;
    if due_at > now {
        Ok(due_at)
    } else {
        next_schedule_due_after(rule, due_at, now)
    }
}

pub(super) fn schedule_candidate(
    rule: &AutomationRuleConfig,
    state: &mut AutomationState,
    now: OffsetDateTime,
) -> Result<Option<AutomationCandidate>> {
    let Some(candidate) = peek_schedule_candidate(rule, state, now)? else {
        return Ok(None);
    };
    if state
        .rule_mut(&rule.id)
        .fired_keys
        .contains(&candidate.fire_key(rule))
    {
        return Ok(None);
    }
    Ok(Some(candidate))
}

pub(super) fn peek_schedule_candidate(
    rule: &AutomationRuleConfig,
    state: &mut AutomationState,
    now: OffsetDateTime,
) -> Result<Option<AutomationCandidate>> {
    let due_at = {
        let rule_state = state.rule_mut(&rule.id);
        match rule_state.next_due {
            Some(next_due) => next_due,
            None => initial_schedule_due(rule, now)?,
        }
    };
    state.rule_mut(&rule.id).next_due = Some(due_at);
    if due_at > now {
        return Ok(None);
    }
    Ok(Some(AutomationCandidate::Schedule { due_at }))
}

fn initial_schedule_due(
    rule: &AutomationRuleConfig,
    now: OffsetDateTime,
) -> Result<OffsetDateTime> {
    match &rule.trigger {
        AutomationTriggerConfig::Schedule { every: Some(_), .. } => Ok(now),
        AutomationTriggerConfig::Schedule {
            daily_at: Some(time),
            ..
        } => {
            let clock = parse_clock_time(time)?;
            let today = datetime_on_date(now.date(), clock);
            if today <= now {
                Ok(today + Duration::days(1))
            } else {
                Ok(today)
            }
        }
        AutomationTriggerConfig::Schedule {
            weekly_at: Some(weekly),
            ..
        } => {
            let (weekday, time) = parse_weekly_at(weekly)?;
            Ok(datetime_for_weekday_on_or_after(now, weekday, time))
        }
        _ => bail!("rule '{}' is not a schedule rule", rule.id),
    }
}

pub(super) fn next_schedule_due_after(
    rule: &AutomationRuleConfig,
    due_at: OffsetDateTime,
    now: OffsetDateTime,
) -> Result<OffsetDateTime> {
    match &rule.trigger {
        AutomationTriggerConfig::Schedule {
            every: Some(every), ..
        } => {
            let every = every.seconds.max(1);
            let delta = (now - due_at).whole_seconds().max(0) as u64;
            let periods = delta / every + 1;
            Ok(due_at
                + Duration::seconds((periods.saturating_mul(every)).min(i64::MAX as u64) as i64))
        }
        AutomationTriggerConfig::Schedule {
            daily_at: Some(time),
            ..
        } => {
            let time = parse_clock_time(time)?;
            let mut next = datetime_on_date(due_at.date(), time) + Duration::days(1);
            if next <= now {
                let days = ((now - next).whole_days() + 1).max(1);
                next += Duration::days(days);
            }
            Ok(next)
        }
        AutomationTriggerConfig::Schedule {
            weekly_at: Some(weekly),
            ..
        } => {
            let (_, time) = parse_weekly_at(weekly)?;
            let mut next = datetime_on_date(due_at.date(), time) + Duration::weeks(1);
            while next <= now {
                next += Duration::weeks(1);
            }
            Ok(next)
        }
        _ => bail!("rule '{}' is not a schedule rule", rule.id),
    }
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
    Ok(value.saturating_mul(multiplier))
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

fn datetime_on_date(date: time::Date, time: Time) -> OffsetDateTime {
    date.with_time(time).assume_utc()
}

fn datetime_for_weekday_on_or_after(
    now: OffsetDateTime,
    weekday: Weekday,
    time: Time,
) -> OffsetDateTime {
    let current = weekday_index(now.weekday());
    let target = weekday_index(weekday);
    let days_until = (target - current).rem_euclid(7);
    let candidate = datetime_on_date(now.date() + Duration::days(days_until), time);
    if candidate <= now {
        candidate + Duration::weeks(1)
    } else {
        candidate
    }
}

fn weekday_index(weekday: Weekday) -> i64 {
    match weekday {
        Weekday::Monday => 0,
        Weekday::Tuesday => 1,
        Weekday::Wednesday => 2,
        Weekday::Thursday => 3,
        Weekday::Friday => 4,
        Weekday::Saturday => 5,
        Weekday::Sunday => 6,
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

        let recovered = recovered_schedule_state(&rules_by_id, "nightly", &fire_key, now);

        assert_eq!(recovered.next_due, Some(due_at + Duration::minutes(6)));
        assert_eq!(recovered.last_error, None);
    }

    #[test]
    fn recovered_schedule_parse_failure_recomputes_with_exact_error() {
        let now = OffsetDateTime::from_unix_timestamp(1_700_000_000).unwrap();
        let fire_key = "timer:nightly:2023-11-14T22:13:20Z";
        let rules = vec![every_minute_rule()];
        let rules_by_id = rule_map(&rules);

        let recovered = recovered_schedule_state(&rules_by_id, "nightly", fire_key, now);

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

        let recovered = recovered_schedule_state(&rules_by_id, "nightly", &fire_key, now);

        assert_eq!(recovered.next_due, None);
        assert_eq!(
            recovered.last_error,
            Some(format!(
                "failed to advance recovered schedule fire key '{fire_key}': time must use HH:MM; failed to recompute next_due: time must use HH:MM"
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
