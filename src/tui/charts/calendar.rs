use std::collections::BTreeMap;

use time::{Date, Duration, OffsetDateTime, UtcOffset, Weekday};
use uuid::Uuid;

use crate::artifacts::TaskKind;
use crate::tui::state::RecentTask;

use super::aggregation::step_time;
use super::model::ChartsTimeFilter;
use super::{AskContribution, ChartsTaskRow, ChartsTotals};

// All system timezone lookups happen on the Charts worker. The UI can switch
// ranges or incorporate new replies using only these cached boundaries.
#[derive(Debug, Clone, Default)]
pub(super) struct Calendar {
    pub minute: i64,
    hours: Vec<OffsetDateTime>,
    pub days: Vec<OffsetDateTime>,
    months: Vec<OffsetDateTime>,
}

#[derive(Debug, Clone)]
pub(super) struct Period {
    pub start: OffsetDateTime,
    pub partial: bool,
    pub metrics: ChartsTotals,
    pub tasks: Vec<ChartsTaskRow>,
}

impl Calendar {
    pub fn load(
        now: OffsetDateTime,
        tasks: &[RecentTask],
        replies: &BTreeMap<Uuid, Vec<AskContribution>>,
    ) -> Self {
        let first = tasks
            .iter()
            .filter(|t| matches!(t.metadata.kind, TaskKind::Workflow))
            .flat_map(|t| {
                t.metadata
                    .steps
                    .iter()
                    .map(|s| step_time(s, &t.metadata))
                    .chain(
                        replies
                            .get(&t.metadata.id)
                            .into_iter()
                            .flatten()
                            .map(|r| r.at),
                    )
            })
            .min()
            .unwrap_or(now)
            .min(now);
        Self::resolve(now, first, |at| {
            UtcOffset::local_offset_at(at).unwrap_or(UtcOffset::UTC)
        })
    }

    pub fn resolve(
        now: OffsetDateTime,
        first: OffsetDateTime,
        offset: impl Fn(OffsetDateTime) -> UtcOffset,
    ) -> Self {
        let local = |at: OffsetDateTime| at.to_offset(offset(at));
        let now = local(now);
        let hour = now
            .date()
            .with_hms(now.hour(), 0, 0)
            .unwrap()
            .assume_offset(now.offset());
        let hours = (0..=24)
            .rev()
            .map(|i| local(hour - Duration::hours(i)))
            .collect();
        let days = (0..90)
            .rev()
            .map(|i| day_start(now.date() - Duration::days(i), &local))
            .collect();
        let mut month = local(first).date().replace_day(1).unwrap();
        let mut months = Vec::new();
        while month <= now.date() {
            months.push(day_start(month, &local));
            let Some(next) = month.checked_add(Duration::days(32)) else {
                break;
            };
            month = next.replace_day(1).unwrap();
        }
        Self {
            minute: now.unix_timestamp().div_euclid(60),
            hours,
            days,
            months,
        }
    }

    pub fn periods(&self, range: ChartsTimeFilter, now: OffsetDateTime) -> Vec<Period> {
        let starts = match range {
            ChartsTimeFilter::Last24h => self.hours.clone(),
            ChartsTimeFilter::Last7d | ChartsTimeFilter::Last30d => {
                let n = if range == ChartsTimeFilter::Last7d {
                    7
                } else {
                    30
                };
                self.days[self.days.len().saturating_sub(n)..].to_vec()
            }
            ChartsTimeFilter::Last90d => self
                .days
                .iter()
                .enumerate()
                .filter(|(i, d)| *i == 0 || d.weekday() == Weekday::Monday)
                .map(|(_, d)| *d)
                .collect(),
            ChartsTimeFilter::All => self.months.clone(),
        };
        let last = starts.last().copied();
        starts
            .into_iter()
            .map(|start| {
                let partial = Some(start) == last
                    || match range {
                        ChartsTimeFilter::Last24h => start < now - Duration::DAY,
                        ChartsTimeFilter::Last90d => start.weekday() != Weekday::Monday,
                        _ => false,
                    };
                Period {
                    start,
                    partial,
                    metrics: Default::default(),
                    tasks: Vec::new(),
                }
            })
            .collect()
    }
}

// An offset change at midnight can skip or repeat midnight itself.
// Find the first instant with this local date in that case.
fn day_start(date: Date, local: &impl Fn(OffsetDateTime) -> OffsetDateTime) -> OffsetDateTime {
    let midnight = date.midnight();
    let guess = midnight.assume_offset(local(midnight.assume_utc()).offset());
    if local(guess).date() == date && local(guess - Duration::SECOND).date() < date {
        return local(guess);
    }
    let mut lo = guess - Duration::DAY;
    let mut hi = guess + Duration::DAY;
    while hi - lo > Duration::SECOND {
        let mid = lo + Duration::seconds((hi - lo).whole_seconds() / 2);
        if local(mid).date() < date {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    local(hi)
}
