use std::cmp::Ordering;

use super::*;
use crate::opencode_limits::{Budget, BudgetCoverage, GoLimits, GoMeter, LimitsOutcome, Snapshot};

pub(super) const OPENCODE_LIMITS_DIALOG_MAX_AGE_SECS: i64 = 60;
const OPENCODE_ACTIVITY_REFRESH_INTERVAL: Duration = Duration::from_secs(60);
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui) struct OpenCodeLimitsContext {
    base_dir: Utf8PathBuf,
    state_dir: Utf8PathBuf,
    interactive_harness: InteractiveHarness,
    workflow_harness_overrides: Vec<(String, String, HarnessKind)>,
    config: crate::harness_config::ForgraConfig,
    trust_path: Option<Utf8PathBuf>,
    repository_trusted: bool,
    untrusted_full_access_profiles: BTreeSet<String>,
    affected_roles: BTreeSet<HarnessRole>,
}

impl OpenCodeLimitsContext {
    pub(in crate::tui) fn from_app(app: &TuiApp) -> Self {
        let trust = app.opencode_trust_evaluation.as_ref();
        let workflow_harness_overrides = app
            .workflow_overrides
            .iter()
            .flat_map(|(workflow, steps)| {
                steps.iter().filter_map(move |(step, override_config)| {
                    override_config
                        .harness
                        .map(|harness| (workflow.clone(), step.clone(), harness.real_kind()))
                })
            })
            .collect();
        Self {
            base_dir: app.base_dir.clone(),
            state_dir: app.state_dir.clone(),
            interactive_harness: app.composer.interactive_harness,
            workflow_harness_overrides,
            config: app.forgra_config.clone(),
            trust_path: trust.map(|evaluation| evaluation.trust_path.clone()),
            repository_trusted: trust.is_some_and(|evaluation| evaluation.repository_trusted),
            untrusted_full_access_profiles: trust
                .map(|evaluation| evaluation.untrusted_full_access_profiles.clone())
                .unwrap_or_default(),
            affected_roles: trust
                .map(|evaluation| evaluation.affected_roles.clone())
                .unwrap_or_default(),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum OpenCodeCapability {
    #[default]
    Unknown,
    Supported,
    Unsupported,
}

#[derive(Debug, Clone, PartialEq)]
struct SampledSnapshot {
    snapshot: Snapshot,
    sampled_at: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RefreshKind {
    Activity,
    Scheduled,
}

#[derive(Default)]
pub(in crate::tui) struct OpenCodeLimits {
    snapshot: Option<SampledSnapshot>,
    pending: bool,
    in_flight_generation: Option<u64>,
    generation: u64,
    error: Option<String>,
    last_success_at: Option<i64>,
    capability: OpenCodeCapability,
    next_refresh: Option<Instant>,
    refresh_requested: bool,
    activity_refresh_pending: bool,
    last_activity_refresh: Option<Instant>,
    context: Option<OpenCodeLimitsContext>,
}

#[derive(Debug, Clone)]
struct FooterItem {
    kind: FooterItemKind,
    value: String,
    tone: FooterTone,
    urgency: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FooterItemKind {
    Go(&'static str),
    Budget,
}

impl FooterItem {
    fn label(&self) -> &'static str {
        match self.kind {
            FooterItemKind::Go(label) => label,
            FooterItemKind::Budget => "budget",
        }
    }

    fn standalone_spans(&self, palette: ThemePalette) -> Vec<Span<'static>> {
        let muted = palette.footer_style(FooterTone::Muted);
        let value = palette.footer_style(self.tone);
        let mut spans = Vec::new();
        if let FooterItemKind::Go(label) = self.kind {
            spans.push(Span::styled(format!("Go {label} "), muted));
        } else {
            spans.push(Span::styled("budget ", muted));
        }
        spans.push(Span::styled(self.value.clone(), value));
        spans
    }
}

fn spans_width(spans: &[Span<'_>]) -> usize {
    spans.iter().map(Span::width).sum()
}

fn merge_instant(next: &mut Option<Instant>, candidate: Instant) {
    if next.is_none_or(|current| candidate < current) {
        *next = Some(candidate);
    }
}

fn format_usd_cents(cents: i64) -> String {
    let cents = cents.max(0);
    format!("${}.{:02}", cents / 100, cents % 100)
}

fn monthly_minutes(reset: i64) -> Option<u64> {
    let end = OffsetDateTime::from_unix_timestamp(reset).ok()?;
    let month = end.month().previous();
    let year = end.year() - i32::from(end.month() == time::Month::January);
    let day = end.day().min(month.length(year));
    let start = end.replace_date(time::Date::from_calendar_date(year, month, day).ok()?);
    (end - start).whole_minutes().try_into().ok()
}

fn go_value(window: &str, meter: &GoMeter, at: i64, now: i64) -> WindowValue {
    let reset = meter.resets_at_epoch_secs;
    let minutes = match window {
        "5h" => CODEX_FIVE_HOUR_WINDOW_MINS,
        "weekly" => CODEX_WEEKLY_WINDOW_MINS,
        _ => reset.and_then(monthly_minutes).unwrap_or_default(),
    };
    WindowValue::new(meter.used_percent, minutes, reset, meter.limited, at, now)
}

fn budget_tone(budget: &Budget) -> FooterTone {
    if budget.reached() {
        FooterTone::Error
    } else {
        static_limit_percent_tone(budget.consumed_percent())
    }
}

fn coverage_label(coverage: &BudgetCoverage) -> String {
    match coverage {
        BudgetCoverage::AllSpend => "All spend".to_owned(),
        BudgetCoverage::Models { models, vendors } => {
            let mut parts = models.clone();
            parts.extend(vendors.iter().cloned());
            if parts.is_empty() {
                "Models".to_owned()
            } else {
                parts.join(", ")
            }
        }
    }
}

fn ratio_compare(left: &Budget, right: &Budget) -> Ordering {
    match (left.limit_cents == 0, right.limit_cents == 0) {
        (true, true) => Ordering::Equal,
        (true, false) => Ordering::Greater,
        (false, true) => Ordering::Less,
        (false, false) => {
            let left_scaled = i128::from(left.spent_cents) * i128::from(right.limit_cents);
            let right_scaled = i128::from(right.spent_cents) * i128::from(left.limit_cents);
            left_scaled.cmp(&right_scaled)
        }
    }
}

/// Orders the tighter budget first: highest spent-to-limit ratio, then broader
/// coverage, earliest reset and finally the opaque stable identifier.
fn tightest_budget_order(left: &Budget, right: &Budget) -> Ordering {
    ratio_compare(left, right)
        .reverse()
        .then_with(|| right.coverage.breadth().cmp(&left.coverage.breadth()))
        .then_with(|| {
            left.resets_at_epoch_secs
                .unwrap_or(i64::MAX)
                .cmp(&right.resets_at_epoch_secs.unwrap_or(i64::MAX))
        })
        .then_with(|| left.id.cmp(&right.id))
}

fn tightest_eligible_budget<'a>(
    snapshot: &'a Snapshot,
    active_models: &[String],
) -> Option<&'a Budget> {
    snapshot
        .budgets
        .iter()
        .filter(|budget| budget.coverage.matches_models(active_models))
        .min_by(|left, right| tightest_budget_order(left, right))
}

impl OpenCodeLimits {
    pub(in crate::tui) fn observe_context(&mut self, context: OpenCodeLimitsContext) {
        match &self.context {
            Some(current) if *current == context => {}
            Some(_) => {
                self.context = Some(context);
                self.invalidate();
            }
            None => self.context = Some(context),
        }
    }

    pub(in crate::tui) fn invalidate(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.snapshot = None;
        self.error = None;
        self.last_success_at = None;
        self.capability = OpenCodeCapability::Unknown;
        self.next_refresh = None;
        self.refresh_requested = true;
        self.activity_refresh_pending = false;
        self.last_activity_refresh = None;
    }

    pub(in crate::tui) fn on_became_relevant(&mut self) {
        self.refresh_requested = true;
        self.next_refresh = None;
    }

    pub(in crate::tui) fn on_open(&mut self, now_epoch_secs: i64) {
        if self.capability == OpenCodeCapability::Unsupported {
            return;
        }
        let needs_refresh = self.error.is_some()
            || self.last_success_at.is_none_or(|last| {
                now_epoch_secs.saturating_sub(last) >= OPENCODE_LIMITS_DIALOG_MAX_AGE_SECS
            });
        if needs_refresh {
            self.refresh_requested = true;
            self.next_refresh = None;
        }
    }

    pub(in crate::tui) fn note_activity(&mut self) {
        if self.capability != OpenCodeCapability::Unsupported {
            self.activity_refresh_pending = true;
        }
    }

    fn activity_throttle_allows(&self, now: Instant) -> bool {
        self.last_activity_refresh.is_none_or(|last| {
            now.checked_duration_since(last)
                .is_none_or(|elapsed| elapsed >= OPENCODE_ACTIVITY_REFRESH_INTERVAL)
        })
    }

    fn due_kind(&self, now: Instant, relevant: bool, direct: bool) -> Option<RefreshKind> {
        if self.pending || self.capability == OpenCodeCapability::Unsupported {
            return None;
        }
        // A completed OpenCode turn or task step requests one coalesced
        // background read even if the selection changed while it ran.
        if self.activity_refresh_pending && self.activity_throttle_allows(now) {
            return Some(RefreshKind::Activity);
        }
        if !(relevant || direct) {
            return None;
        }
        if self.refresh_requested || self.next_refresh.is_none_or(|at| now >= at) {
            return Some(RefreshKind::Scheduled);
        }
        None
    }

    pub(in crate::tui) fn begin_refresh(&mut self, now: Instant) -> u64 {
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        self.pending = true;
        self.in_flight_generation = Some(generation);
        self.refresh_requested = false;
        self.next_refresh = None;
        if self.activity_refresh_pending {
            self.activity_refresh_pending = false;
            self.last_activity_refresh = Some(now);
        }
        generation
    }

    pub(in crate::tui) fn accepts_notice(&self, generation: u64) -> bool {
        self.generation == generation && self.in_flight_generation == Some(generation)
    }
    pub(in crate::tui) fn finish(
        &mut self,
        generation: u64,
        result: Result<LimitsOutcome, String>,
        now: Instant,
        now_epoch_secs: i64,
    ) -> bool {
        match self.in_flight_generation {
            Some(in_flight) if in_flight != generation => return false,
            Some(_) => {}
            None if generation != self.generation => return false,
            None => {}
        }
        self.pending = false;
        self.in_flight_generation = None;
        if generation != self.generation {
            if self.capability != OpenCodeCapability::Unsupported {
                self.refresh_requested = true;
            }
            return true;
        }
        self.refresh_requested = false;
        match result {
            Ok(LimitsOutcome::Limits(snapshot)) if !snapshot.is_empty() => {
                self.snapshot = Some(SampledSnapshot {
                    snapshot,
                    sampled_at: now_epoch_secs,
                });
                self.error = None;
                self.last_success_at = Some(now_epoch_secs);
                self.capability = OpenCodeCapability::Supported;
                self.next_refresh = Some(now + HARNESS_LIMITS_REFRESH_INTERVAL);
            }
            Ok(LimitsOutcome::Limits(_) | LimitsOutcome::NoLimits) => {
                self.snapshot = None;
                self.error = None;
                self.last_success_at = Some(now_epoch_secs);
                self.capability = OpenCodeCapability::Supported;
                self.next_refresh = Some(now + HARNESS_LIMITS_REFRESH_INTERVAL);
            }
            Ok(LimitsOutcome::Unsupported) => {
                self.snapshot = None;
                self.error = None;
                self.last_success_at = None;
                self.capability = OpenCodeCapability::Unsupported;
                self.next_refresh = None;
                self.activity_refresh_pending = false;
            }
            Err(error) => {
                self.error = Some(error);
                self.next_refresh = Some(now + HARNESS_LIMITS_REFRESH_INTERVAL);
            }
        }
        true
    }

    pub(in crate::tui) fn next_deadline(
        &self,
        now: Instant,
        relevant: bool,
        direct: bool,
    ) -> Option<Instant> {
        if self.pending || self.capability == OpenCodeCapability::Unsupported {
            return None;
        }
        let mut next = None;
        if self.activity_refresh_pending {
            match self.last_activity_refresh {
                Some(last) => {
                    let deadline = last + OPENCODE_ACTIVITY_REFRESH_INTERVAL;
                    if deadline <= now {
                        return Some(now);
                    }
                    merge_instant(&mut next, deadline);
                }
                None => return Some(now),
            }
        }
        if !(relevant || direct) {
            return next;
        }
        if self.refresh_requested || self.next_refresh.is_none() {
            return Some(now);
        }
        if let Some(at) = self.next_refresh {
            merge_instant(&mut next, at);
        }
        next
    }

    pub(in crate::tui) fn shows_in(&self, view: LimitsView) -> bool {
        matches!(view, LimitsView::Overview | LimitsView::OpenCode)
    }

    #[cfg(test)]
    pub(in crate::tui) fn pending(&self) -> bool {
        self.pending
    }

    #[cfg(test)]
    pub(in crate::tui) fn has_snapshot(&self) -> bool {
        self.snapshot.is_some()
    }

    pub(in crate::tui) fn is_stale(&self) -> bool {
        self.snapshot.is_some() && self.error.is_some()
    }

    #[cfg(test)]
    pub(in crate::tui) fn is_unsupported(&self) -> bool {
        self.capability == OpenCodeCapability::Unsupported
    }

    pub(super) fn resets(&self) -> impl Iterator<Item = i64> + '_ {
        self.snapshot.iter().flat_map(|sample| {
            let go = &sample.snapshot.go;
            [&go.rolling, &go.weekly, &go.monthly]
                .into_iter()
                .flatten()
                .filter_map(|meter| meter.resets_at_epoch_secs)
        })
    }

    fn footer_items(&self, active_models: &[String], now_epoch_secs: i64) -> Vec<FooterItem> {
        let Some(sampled) = &self.snapshot else {
            return Vec::new();
        };
        let mut items = Vec::new();
        for (window, footer_label, meter) in [
            ("5h", "5h", sampled.snapshot.go.rolling.as_ref()),
            ("weekly", "wk", sampled.snapshot.go.weekly.as_ref()),
            ("monthly", "mo", sampled.snapshot.go.monthly.as_ref()),
        ] {
            let Some(meter) = meter else {
                continue;
            };
            let value = go_value(window, meter, sampled.sampled_at, now_epoch_secs);
            let urgency = if value.expired {
                -1.0
            } else if meter.limited {
                100.0
            } else {
                meter.used_percent
            };
            items.push(FooterItem {
                kind: FooterItemKind::Go(footer_label),
                value: value.text,
                tone: value.tone,
                urgency,
            });
        }
        if let Some(budget) = tightest_eligible_budget(&sampled.snapshot, active_models) {
            items.push(FooterItem {
                kind: FooterItemKind::Budget,
                value: format!("{} left", format_usd_cents(budget.remaining_cents())),
                tone: budget_tone(budget),
                urgency: budget.consumed_percent(),
            });
        }
        items
    }

    pub(in crate::tui) fn minimum_footer_width(&self, active_models: &[String]) -> u16 {
        let items = self.footer_items(active_models, 0);
        if items.is_empty() {
            return 0;
        }
        let stale = if self.is_stale() { " stale" } else { "" };
        format!("OpenCode +{}{stale}", items.len()).len() as u16
    }

    pub(in crate::tui) fn footer_line(
        &self,
        active_models: &[String],
        now_epoch_secs: i64,
        palette: ThemePalette,
        max_width: usize,
    ) -> Option<Vec<Span<'static>>> {
        self.snapshot.as_ref()?;
        let items = self.footer_items(active_models, now_epoch_secs);
        if items.is_empty() {
            return None;
        }
        let stale = self.is_stale();
        let muted = palette.footer_style(FooterTone::Muted);
        let mut full = vec![Span::styled("OpenCode", muted)];
        let go_items: Vec<&FooterItem> = items
            .iter()
            .filter(|item| matches!(item.kind, FooterItemKind::Go(_)))
            .collect();
        if !go_items.is_empty() {
            full.push(Span::styled(" Go ", muted));
            for (index, item) in go_items.iter().enumerate() {
                let label = item.label();
                let label = if index == 0 {
                    format!("{label} ")
                } else {
                    format!(" {label} ")
                };
                full.push(Span::styled(label, muted));
                full.push(Span::styled(
                    item.value.clone(),
                    palette.footer_style(item.tone),
                ));
            }
        }
        if let Some(item) = items
            .iter()
            .find(|item| item.kind == FooterItemKind::Budget)
        {
            if go_items.is_empty() {
                full.push(Span::styled(" ", muted));
            } else {
                full.push(Span::styled(" · ", muted));
            }
            full.push(Span::styled("budget ", muted));
            full.push(Span::styled(
                item.value.clone(),
                palette.footer_style(item.tone),
            ));
        }
        if stale {
            full.push(Span::styled(" stale", muted));
        }
        if spans_width(&full) <= max_width {
            return Some(full);
        }

        let urgent_index = items
            .iter()
            .enumerate()
            .max_by(|(left_index, left), (right_index, right)| {
                footer_tone_severity(left.tone)
                    .cmp(&footer_tone_severity(right.tone))
                    .then_with(|| left.urgency.total_cmp(&right.urgency))
                    .then_with(|| right_index.cmp(left_index))
            })
            .map(|(index, _)| index)
            .unwrap_or(0);
        let urgent = &items[urgent_index];
        let hidden = items.len().saturating_sub(1);
        let mut collapsed = vec![Span::styled("OpenCode ", muted)];
        collapsed.extend(urgent.standalone_spans(palette));
        if hidden > 0 {
            collapsed.push(Span::styled(format!(" +{hidden}"), muted));
        }
        if stale {
            collapsed.push(Span::styled(" stale", muted));
        }
        if spans_width(&collapsed) <= max_width {
            return Some(collapsed);
        }
        let mut fallback = vec![Span::styled(format!("OpenCode +{}", items.len()), muted)];
        if stale {
            fallback.push(Span::styled(" stale", muted));
        }
        (spans_width(&fallback) <= max_width).then_some(fallback)
    }

    pub(in crate::tui) fn detail_rows(
        &self,
        active_models: &[String],
        now_epoch_secs: i64,
    ) -> Vec<HarnessLimitsDetailRow> {
        use DetailTextStyle::Warning;
        use HarnessLimitsDetailRow::{Styled, Text};

        let mut rows = Vec::new();
        if let Some(sampled) = &self.snapshot {
            let age = relative_epoch_text(sampled.sampled_at, now_epoch_secs);
            rows.push(Text(format!("Refreshed: {age}")));
            if let Some(error) = &self.error {
                rows.push(Text(format!("warning: {error}")));
                rows.push(Styled(vec![(
                    "Stale limits: showing stale data".to_owned(),
                    Warning,
                )]));
            }
            if self.pending {
                rows.push(Text("refreshing".to_owned()));
            }
            rows.extend(self.snapshot_rows(&sampled.snapshot, active_models, now_epoch_secs));
            return rows;
        }
        if let Some(error) = &self.error {
            rows.push(Text("limits unavailable".to_owned()));
            rows.push(Text(format!("error: {error}")));
            return rows;
        }
        if self.capability == OpenCodeCapability::Unsupported {
            rows.push(Text("limits unavailable".to_owned()));
            return rows;
        }
        if self.last_success_at.is_some() && !self.pending {
            let last = self.last_success_at.unwrap_or(now_epoch_secs);
            rows.push(Text(format!(
                "Refreshed: {}",
                relative_epoch_text(last, now_epoch_secs)
            )));
            rows.push(Text("no limits reported".to_owned()));
            return rows;
        }
        if self.pending {
            rows.push(Text("refreshing".to_owned()));
        }
        rows.push(Text("loading OpenCode limits".to_owned()));
        rows
    }

    fn snapshot_rows(
        &self,
        snapshot: &Snapshot,
        _active_models: &[String],
        now_epoch_secs: i64,
    ) -> Vec<HarnessLimitsDetailRow> {
        use DetailTextStyle::{Heading, Muted, Normal};
        use HarnessLimitsDetailRow::Styled;

        let mut rows = Vec::new();
        let sampled_at = self
            .snapshot
            .as_ref()
            .map(|sampled| sampled.sampled_at)
            .unwrap_or(now_epoch_secs);
        rows.push(Styled(vec![("Go".to_owned(), Heading)]));
        let meters = go_meter_rows(&snapshot.go);
        if meters.is_empty() {
            rows.push(Styled(vec![("  not reported".to_owned(), Muted)]));
        } else {
            let go_rows: Vec<GoTableRow> = meters
                .into_iter()
                .map(|(window, detail_label, meter)| {
                    let value = go_value(window, meter, sampled_at, now_epoch_secs);
                    GoTableRow {
                        label: detail_label.to_owned(),
                        limited: meter.limited && !value.expired,
                        value,
                        reset: reset_detail_text(meter.resets_at_epoch_secs, now_epoch_secs),
                    }
                })
                .collect();
            let label_width = go_rows
                .iter()
                .map(|row| display_width(&row.label))
                .max()
                .unwrap_or(0);
            let remaining_width = go_rows
                .iter()
                .map(|row| display_width(&row.value.text))
                .max()
                .unwrap_or(0);
            let reset_width = go_rows
                .iter()
                .map(|row| display_width(&row.reset))
                .max()
                .unwrap_or(0);
            for row in go_rows {
                let mut segments = vec![
                    ("  ".to_owned(), Normal),
                    (pad_display_width(&row.label, label_width), Normal),
                    ("  ".to_owned(), Normal),
                ];
                let leading = remaining_width.saturating_sub(display_width(&row.value.text));
                if leading > 0 {
                    segments.push((" ".repeat(leading), Normal));
                }
                segments.push((row.value.text, percent_style(row.value.tone)));
                if row.value.expired {
                    rows.push(Styled(segments));
                    continue;
                }
                segments.push((" left".into(), Normal));
                segments.push(("  ".to_owned(), Normal));
                segments.push((row.reset.clone(), Normal));
                if row.limited {
                    let trailing = reset_width.saturating_sub(display_width(&row.reset));
                    if trailing > 0 {
                        segments.push((" ".repeat(trailing), Normal));
                    }
                    segments.push(("  ".to_owned(), Normal));
                    segments.push(("limited".to_owned(), DetailTextStyle::Error));
                }
                rows.push(Styled(segments));
            }
        }
        rows.push(Styled(vec![("Console budgets".to_owned(), Heading)]));
        if snapshot.budgets.is_empty() {
            rows.push(Styled(vec![("  none reported".to_owned(), Muted)]));
        } else {
            let budget_rows: Vec<BudgetTableRow> = snapshot
                .budgets
                .iter()
                .map(|budget| {
                    let remaining = format_usd_cents(budget.remaining_cents());
                    let limit = format_usd_cents(budget.limit_cents);
                    BudgetTableRow {
                        phrase: format!("{remaining} left of {limit}"),
                        tone: budget_tone(budget),
                        coverage: coverage_label(&budget.coverage),
                        reset: reset_detail_text(budget.resets_at_epoch_secs, now_epoch_secs),
                        reached: budget.reached(),
                    }
                })
                .collect();
            let phrase_width = budget_rows
                .iter()
                .map(|row| display_width(&row.phrase))
                .max()
                .unwrap_or(0);
            let coverage_width = budget_rows
                .iter()
                .map(|row| display_width(&row.coverage))
                .max()
                .unwrap_or(0);
            let reset_width = budget_rows
                .iter()
                .map(|row| display_width(&row.reset))
                .max()
                .unwrap_or(0);
            for row in budget_rows {
                let mut segments = vec![
                    ("  ".to_owned(), Normal),
                    (row.phrase.clone(), FooterToneStyle::tone(row.tone)),
                ];
                let phrase_trailing = phrase_width.saturating_sub(display_width(&row.phrase));
                if phrase_trailing > 0 {
                    segments.push((" ".repeat(phrase_trailing), Normal));
                }
                segments.push(("  ".to_owned(), Normal));
                segments.push((row.coverage.clone(), Normal));
                let coverage_trailing = coverage_width.saturating_sub(display_width(&row.coverage));
                if coverage_trailing > 0 {
                    segments.push((" ".repeat(coverage_trailing), Normal));
                }
                segments.push(("  ".to_owned(), Normal));
                segments.push((row.reset.clone(), Normal));
                if row.reached {
                    let reset_trailing = reset_width.saturating_sub(display_width(&row.reset));
                    if reset_trailing > 0 {
                        segments.push((" ".repeat(reset_trailing), Normal));
                    }
                    segments.push(("  ".to_owned(), Normal));
                    segments.push(("reached".to_owned(), DetailTextStyle::Error));
                }
                rows.push(Styled(segments));
            }
        }
        rows
    }
}

struct GoTableRow {
    label: String,
    value: WindowValue,
    reset: String,
    limited: bool,
}

struct BudgetTableRow {
    phrase: String,
    tone: FooterTone,
    coverage: String,
    reset: String,
    reached: bool,
}

struct FooterToneStyle;

impl FooterToneStyle {
    fn tone(tone: FooterTone) -> DetailTextStyle {
        match tone {
            FooterTone::Error => DetailTextStyle::Error,
            FooterTone::Warning => DetailTextStyle::Warning,
            FooterTone::Muted | FooterTone::Success | FooterTone::Accent => DetailTextStyle::Normal,
        }
    }
}

fn go_meter_rows(go: &GoLimits) -> Vec<(&'static str, &'static str, &GoMeter)> {
    let mut meters = Vec::new();
    if let Some(meter) = &go.rolling {
        meters.push(("5h", "5h", meter));
    }
    if let Some(meter) = &go.weekly {
        meters.push(("weekly", "weekly", meter));
    }
    if let Some(meter) = &go.monthly {
        meters.push(("monthly", "monthly", meter));
    }
    meters
}

impl TuiApp {
    pub(in crate::tui) fn sync_opencode_limits_context(&mut self) {
        let context = OpenCodeLimitsContext::from_app(self);
        if self
            .opencode_limits
            .context
            .as_ref()
            .is_some_and(|old| *old != context)
        {
            self.forget_quota(HarnessKind::OpenCode);
        }
        self.opencode_limits.observe_context(context);
    }

    pub(in crate::tui) fn invalidate_opencode_limits(&mut self) {
        self.opencode_limits.invalidate();
    }

    pub(in crate::tui) fn note_opencode_activity(&mut self) {
        self.opencode_limits.note_activity();
    }

    pub(in crate::tui) fn opencode_overlay_direct(&self) -> bool {
        self.harness_limits_overlay
            .as_ref()
            .is_some_and(|overlay| self.opencode_limits.shows_in(overlay.view))
    }

    pub(in crate::tui) fn next_opencode_limits_deadline(&self, now: Instant) -> Option<Instant> {
        let direct = self.opencode_overlay_direct();
        self.opencode_limits
            .next_deadline(now, self.limit_relevance.opencode, direct)
    }

    pub(in crate::tui) fn service_opencode_limits(
        &mut self,
        tx: &mpsc::UnboundedSender<TuiMessage>,
        now: Instant,
        shutdown: &CancellationToken,
    ) -> bool {
        let direct = self.opencode_overlay_direct();
        let relevant = self.limit_relevance.opencode || direct;
        let Some(_kind) = self.opencode_limits.due_kind(now, relevant, direct) else {
            return false;
        };
        if tokio::runtime::Handle::try_current().is_err() {
            return false;
        }
        let generation = self.opencode_limits.begin_refresh(now);
        let base = self.base_dir.clone();
        let tx = tx.clone();
        let shutdown = shutdown.clone();
        tokio::spawn(async move {
            let result = crate::opencode_limits::collect(&base, &shutdown)
                .await
                .map_err(|error| error.to_string());
            let _ = tx.send(TuiMessage::Refresh(TuiRefreshMessage::OpenCodeLimits(
                generation, result,
            )));
        });
        true
    }
}

#[cfg(test)]
impl OpenCodeLimits {
    pub(in crate::tui) fn footer_entries(&self, active_models: &[String], now: i64) -> Vec<String> {
        let palette = default_theme_palette();
        self.footer_line(active_models, now, palette, usize::MAX)
            .map(|spans| {
                vec![
                    spans
                        .iter()
                        .map(|span| span.content.as_ref())
                        .collect::<String>(),
                ]
            })
            .unwrap_or_default()
    }

    pub(in crate::tui) fn detail_lines(&self, active_models: &[String], now: i64) -> Vec<String> {
        let palette = default_theme_palette();
        self.detail_rows(active_models, now)
            .into_iter()
            .map(|row| row.into_line(palette, palette.muted_style()).to_string())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::opencode_limits::GoMeter;
    use serde_json::json;

    fn accept(limits: &mut OpenCodeLimits, outcome: LimitsOutcome, now: Instant, epoch: i64) {
        let generation = limits.begin_refresh(now);
        assert!(limits.finish(generation, Ok(outcome), now, epoch));
    }

    fn parse(data: serde_json::Value) -> LimitsOutcome {
        crate::opencode_limits::parse_usage(
            &serde_json::to_vec(&json!({"location": {}, "data": data})).unwrap(),
        )
    }

    fn snapshot(data: serde_json::Value) -> Snapshot {
        match parse(data) {
            LimitsOutcome::Limits(snapshot) => snapshot,
            other => panic!("expected limits, got {other:?}"),
        }
    }

    fn combined_snapshot() -> Snapshot {
        snapshot(json!({
            "go": {
                "rolling": {"percent": 15, "limited": false, "resetsAt": 1_792_890_000_000_i64},
                "weekly": {"percent": 30, "limited": false, "resetsAt": 1_793_232_000_000_i64},
                "monthly": {"percent": 40, "limited": false, "resetsAt": 1_793_491_200_000_i64}
            },
            "budgets": [{
                "id": "rule_tight",
                "limit": 20,
                "spent": 7.6,
                "scope": "combined",
                "per": "set",
                "coverage": "all",
                "models": [],
                "vendors": [],
                "picked": false,
                "shared": true,
                "resetsAt": 1_793_491_200_000_i64
            }]
        }))
    }

    #[test]
    fn footer_shows_remaining_percentages_and_tightest_budget() {
        let mut limits = OpenCodeLimits::default();
        accept(
            &mut limits,
            LimitsOutcome::Limits(combined_snapshot()),
            Instant::now(),
            1_792_889_900,
        );
        let entries = limits.footer_entries(&[], 1_792_889_900);
        assert_eq!(
            entries,
            ["OpenCode Go 5h 85% wk 70% mo 60% · budget $12.40 left"]
        );
        let detail = limits.detail_lines(&[], 1_792_889_900).join("\n");
        assert!(detail.contains("  5h       85% left"));
        assert!(detail.contains("$12.40 left of $20.00  All spend"));
    }

    #[test]
    fn footer_budget_only_and_go_only_omit_absent_part() {
        let mut limits = OpenCodeLimits::default();
        accept(
            &mut limits,
            parse(json!({
                "budgets": [{
                    "id": "rule",
                    "limit": 5,
                    "spent": 1.5,
                    "coverage": "all",
                    "resetsAt": 1_793_491_200_000_i64
                }]
            })),
            Instant::now(),
            100,
        );
        assert_eq!(
            limits.footer_entries(&[], 100),
            ["OpenCode budget $3.50 left"]
        );

        let mut limits = OpenCodeLimits::default();
        accept(
            &mut limits,
            parse(json!({
                "go": {"rolling": {"percent": 15, "limited": false, "resetsAt": 1_792_890_000_000_i64}},
                "budgets": []
            })),
            Instant::now(),
            100,
        );
        assert_eq!(limits.footer_entries(&[], 100), ["OpenCode Go 5h 85%"]);
    }

    #[test]
    fn limited_and_zero_limit_meters_are_reached_and_error_scored() {
        let mut limits = OpenCodeLimits::default();
        accept(
            &mut limits,
            parse(json!({
                "go": {
                    "rolling": {"percent": 12, "limited": true, "resetsAt": 1_792_890_000_000_i64},
                    "weekly": {"percent": 100, "limited": true, "resetsAt": 1_793_232_000_000_i64},
                    "monthly": {"percent": 40, "limited": false, "resetsAt": 1_793_491_200_000_i64}
                },
                "budgets": [{
                    "id": "zero",
                    "limit": 0,
                    "spent": 0,
                    "coverage": "all",
                    "resetsAt": 1_793_491_200_000_i64
                }]
            })),
            Instant::now(),
            100,
        );
        let spans = limits
            .footer_line(&[], 100, ThemePalette::default(), usize::MAX)
            .unwrap();
        let text = spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect::<String>();
        assert!(text.contains("5h 0%"));
        assert!(text.contains("wk 0%"));
        assert!(text.contains("$0.00 left"));
        let lines = limits.detail_lines(&[], 100);
        let detail = lines.join("\n");
        assert!(detail.contains("$0.00 left of $0.00"));
        assert!(detail.contains("reached"));
        for label in ["5h", "weekly"] {
            let line = lines
                .iter()
                .find(|line| line.trim_start().starts_with(label))
                .unwrap();
            assert!(line.contains("0% left"), "{line}");
            assert!(line.ends_with("limited"), "{line}");
        }
        let monthly = lines
            .iter()
            .find(|line| line.trim_start().starts_with("monthly"))
            .unwrap();
        assert!(monthly.contains("60% left"), "{monthly}");
        assert!(!monthly.ends_with("limited"), "{monthly}");
        let budget = lines
            .iter()
            .find(|line| line.trim_start().starts_with("$0.00 left"))
            .unwrap();
        assert!(budget.ends_with("reached"), "{budget}");
    }

    #[test]
    fn snapshot_rows_align_go_and_budget_columns_exactly() {
        let now = 1_000_000_000_i64;
        let reset = |seconds: i64| (now + seconds) * 1000;
        let snapshot = snapshot(json!({
            "go": {
                "rolling": {
                    "percent": 95,
                    "limited": false,
                    "resetsAt": reset(4 * 3600)
                },
                "weekly": {
                    "percent": 30,
                    "limited": true,
                    "resetsAt": reset(3 * 86400)
                },
                "monthly": {
                    "percent": 0,
                    "limited": false
                }
            },
            "budgets": [{
                "id": "all",
                "limit": 20,
                "spent": 7.6,
                "coverage": "all",
                "models": [],
                "vendors": []
            }, {
                "id": "models",
                "limit": 5,
                "spent": 1.5,
                "coverage": "models",
                "models": [],
                "vendors": [],
                "resetsAt": reset(20 * 86400)
            }, {
                "id": "zero",
                "limit": 0,
                "spent": 0,
                "coverage": "all",
                "models": [],
                "vendors": [],
                "resetsAt": reset(3 * 86400)
            }]
        }));
        let mut limits = OpenCodeLimits::default();
        accept(
            &mut limits,
            LimitsOutcome::Limits(snapshot),
            Instant::now(),
            now,
        );
        let lines = limits.detail_lines(&[], now);
        assert_eq!(
            lines,
            [
                "Refreshed: now",
                "Go",
                "  5h         5% left  resets in 4h",
                "  weekly     0% left  resets in 3d       limited",
                "  monthly  100% left  reset unavailable",
                "Console budgets",
                "  $12.40 left of $20.00  All spend  reset unavailable",
                "  $3.50 left of $5.00    Models     resets in 20d",
                "  $0.00 left of $0.00    All spend  resets in 3d       reached",
            ]
        );
        assert!(lines.iter().all(|line| !line.ends_with(' ')), "{lines:?}");
        assert!(lines.iter().all(|line| !line.contains('\t')), "{lines:?}");
        let reset_starts: Vec<_> = lines[2..5]
            .iter()
            .map(|line| {
                let offset = line.find("reset").unwrap();
                display_width(&line[..offset])
            })
            .collect();
        assert_eq!(reset_starts, [22, 22, 22]);
        let limited = &lines[3];
        assert_eq!(
            display_width(&limited[..limited.find("limited").unwrap()]),
            41
        );
        let reached = &lines[8];
        assert_eq!(
            display_width(&reached[..reached.find("reached").unwrap()]),
            55
        );
    }

    #[test]
    fn budget_alignment_measures_wide_unicode_coverage_in_display_columns() {
        let now = 1_000_000_000_i64;
        let reset = (now + 3 * 86400) * 1000;
        let snapshot = snapshot(json!({
            "budgets": [{
                "id": "wide",
                "limit": 10,
                "spent": 6,
                "coverage": "models",
                "models": [],
                "vendors": ["モデル"],
                "resetsAt": reset
            }, {
                "id": "ascii",
                "limit": 5,
                "spent": 1,
                "coverage": "models",
                "models": [],
                "vendors": [],
                "resetsAt": reset
            }]
        }));
        let mut limits = OpenCodeLimits::default();
        accept(
            &mut limits,
            LimitsOutcome::Limits(snapshot),
            Instant::now(),
            now,
        );
        let lines = limits.detail_lines(&[], now);
        let budget_lines: Vec<_> = lines
            .iter()
            .filter(|line| line.contains("resets in 3d"))
            .map(String::as_str)
            .collect();
        assert_eq!(budget_lines.len(), 2);
        assert!(budget_lines.contains(&"  $4.00 left of $10.00  モデル  resets in 3d"));
        assert!(budget_lines.contains(&"  $4.00 left of $5.00   Models  resets in 3d"));
        let reset_starts: Vec<_> = budget_lines
            .iter()
            .map(|line| {
                let offset = line.find("resets in 3d").unwrap();
                display_width(&line[..offset])
            })
            .collect();
        assert_eq!(reset_starts, [32, 32]);
    }

    #[test]
    fn footer_collapses_most_urgent_item_with_indicator_and_no_partial_numbers() {
        let mut limits = OpenCodeLimits::default();
        accept(
            &mut limits,
            LimitsOutcome::Limits(combined_snapshot()),
            Instant::now(),
            100,
        );
        let palette = ThemePalette::default();
        let full = limits.footer_line(&[], 100, palette, usize::MAX).unwrap();
        let full_text = full.iter().map(|s| s.content.as_ref()).collect::<String>();
        assert_eq!(
            full_text,
            "OpenCode Go 5h 85% wk 70% mo 60% · budget $12.40 left"
        );

        let collapsed = limits.footer_line(&[], 100, palette, 24).unwrap();
        let text = collapsed
            .iter()
            .map(|s| s.content.as_ref())
            .collect::<String>();
        assert!(text.starts_with("OpenCode "), "{text}");
        assert!(text.contains("+3"), "{text}");
        assert!(!text.contains("· budget"), "{text}");
        assert!(text.len() <= 24, "{text}");
        let minimal = limits
            .footer_line(&[], 100, palette, limits.minimum_footer_width(&[]) as usize)
            .unwrap();
        let minimal_text = minimal
            .iter()
            .map(|s| s.content.as_ref())
            .collect::<String>();
        assert_eq!(minimal_text, "OpenCode +4");
    }

    #[test]
    fn budget_eligibility_and_tightest_selection_follow_active_models() {
        let snapshot = snapshot(json!({
            "budgets": [{
                "id": "model-a",
                "limit": 10,
                "spent": 9,
                "coverage": "models",
                "models": [{"providerID": "acme", "modelID": "a", "name": "A"}],
                "vendors": [],
                "resetsAt": 500_000
            }, {
                "id": "vendor",
                "limit": 100,
                "spent": 80,
                "coverage": "models",
                "models": [],
                "vendors": ["OpenAI"],
                "resetsAt": 700_000
            }, {
                "id": "all",
                "limit": 50,
                "spent": 20,
                "coverage": "all",
                "models": [],
                "vendors": [],
                "resetsAt": 900_000
            }]
        }));
        let mut limits = OpenCodeLimits::default();
        accept(
            &mut limits,
            LimitsOutcome::Limits(snapshot),
            Instant::now(),
            100,
        );
        assert_eq!(
            limits.footer_entries(&[], 100)[0],
            "OpenCode budget $30.00 left"
        );
        assert_eq!(
            limits.footer_entries(&["OpenAI/gpt".into()], 100)[0],
            "OpenCode budget $20.00 left"
        );
        assert_eq!(
            limits.footer_entries(&["acme/a".into()], 100)[0],
            "OpenCode budget $1.00 left"
        );
        // Vendor coverage matches by provider, not by display name.
        assert_eq!(
            limits.footer_entries(&["openai/gpt-6".into()], 100)[0],
            "OpenCode budget $20.00 left"
        );
        let detail = limits.detail_lines(&["acme/a".into()], 100).join("\n");
        assert!(detail.contains("acme/a"));
        assert!(detail.contains("OpenAI"));
        assert!(detail.contains("All spend"));
        assert!(!detail.contains("model-a"));
    }

    #[test]
    fn tightest_budget_breaks_ties_by_coverage_reset_and_stable_id() {
        let snapshot = snapshot(json!({
            "budgets": [{
                "id": "b-model",
                "limit": 10,
                "spent": 5,
                "coverage": "models",
                "models": [{"providerID": "acme", "modelID": "a", "name": "A"}],
                "vendors": [],
                "resetsAt": 500_000
            }, {
                "id": "a-all",
                "limit": 10,
                "spent": 5,
                "coverage": "all",
                "models": [],
                "vendors": [],
                "resetsAt": 800_000
            }, {
                "id": "c-all",
                "limit": 10,
                "spent": 5,
                "coverage": "all",
                "models": [],
                "vendors": [],
                "resetsAt": 800_000
            }, {
                "id": "d-all-early",
                "limit": 10,
                "spent": 5,
                "coverage": "all",
                "models": [],
                "vendors": [],
                "resetsAt": 600_000
            }]
        }));
        let mut limits = OpenCodeLimits::default();
        accept(
            &mut limits,
            LimitsOutcome::Limits(snapshot),
            Instant::now(),
            100,
        );
        assert_eq!(
            limits.footer_entries(&["acme/a".into()], 100)[0],
            "OpenCode budget $5.00 left"
        );
        // The chosen one is not displayed by id; verify ordering through a snapshot with distinct remaining values.
        let snapshot = crate::opencode_limits::Snapshot {
            workspace_digest: None,
            go: Default::default(),
            budgets: vec![
                Budget {
                    id: "b-model".into(),
                    limit_cents: 1000,
                    spent_cents: 500,
                    coverage: BudgetCoverage::Models {
                        models: vec!["acme/a".into()],
                        vendors: vec![],
                    },
                    resets_at_epoch_secs: Some(100),
                },
                Budget {
                    id: "a-all".into(),
                    limit_cents: 1000,
                    spent_cents: 500,
                    coverage: BudgetCoverage::AllSpend,
                    resets_at_epoch_secs: Some(200),
                },
                Budget {
                    id: "d-all-early".into(),
                    limit_cents: 1000,
                    spent_cents: 510,
                    coverage: BudgetCoverage::AllSpend,
                    resets_at_epoch_secs: Some(900),
                },
            ],
        };
        let selected = tightest_eligible_budget(&snapshot, &["acme/a".into()]).unwrap();
        assert_eq!(selected.id, "d-all-early");
        let mut ties = snapshot.clone();
        for budget in &mut ties.budgets {
            budget.spent_cents = 500;
        }
        assert_eq!(
            tightest_eligible_budget(&ties, &["acme/a".into()])
                .unwrap()
                .id,
            "a-all"
        );
        ties.budgets.push(Budget {
            id: "0-all-same-reset".into(),
            limit_cents: 1000,
            spent_cents: 500,
            coverage: BudgetCoverage::AllSpend,
            resets_at_epoch_secs: Some(200),
        });
        assert_eq!(
            tightest_eligible_budget(&ties, &["acme/a".into()])
                .unwrap()
                .id,
            "0-all-same-reset"
        );
    }

    #[test]
    fn monthly_estimate_clamps_in_utc_and_rejects_invalid_timing() {
        use time::macros::datetime;
        for (end, days) in [
            (datetime!(2023-03-31 23:59:45 UTC), 31),
            (datetime!(2024-03-31 23:59:45 UTC), 31),
            (datetime!(2023-03-01 00:01 UTC), 28),
            (datetime!(2024-03-01 00:01 UTC), 29),
            (datetime!(2024-02-29 17:15 UTC), 31),
            (datetime!(2025-01-15 09:30 UTC), 31),
            (datetime!(2025-05-31 14:00 UTC), 31),
        ] {
            let reset = end.unix_timestamp();
            assert_eq!(monthly_minutes(reset), Some(days * 1440));
            let start = reset - days as i64 * 86400;
            let meter = GoMeter {
                used_percent: 30.0,
                limited: false,
                resets_at_epoch_secs: Some(reset),
            };
            assert_eq!(
                go_value("monthly", &meter, start + days as i64 * 17280, reset - 1).tone,
                FooterTone::Error
            );
            assert_eq!(
                go_value("monthly", &meter, start - 1, start).tone,
                FooterTone::Muted
            );
        }
        assert_eq!(monthly_minutes(i64::MAX), None);
        assert_eq!(monthly_minutes(i64::MIN), None);
    }

    #[test]
    fn go_expiration_removes_only_the_expired_limit_and_changes_collapse() {
        let mut limits = OpenCodeLimits::default();
        accept(
            &mut limits,
            parse(json!({"go": {
                "rolling": {"percent": 10, "limited": true, "resetsAt": 101000},
                "weekly": {"percent": 99.9, "limited": false}
            }})),
            Instant::now(),
            100,
        );
        assert_eq!(
            limits.footer_entries(&[], 100),
            ["OpenCode Go 5h 0% wk <1%"]
        );
        assert_eq!(
            limits.footer_entries(&[], 101),
            ["OpenCode Go 5h reset wk <1%"]
        );
        let lines = limits.detail_lines(&[], 101).join("\n");
        assert!(!lines.contains("limited"));
        let palette = ThemePalette::default();
        let collapsed = limits.footer_line(&[], 101, palette, 24).unwrap();
        assert!(
            collapsed
                .iter()
                .any(|s| s.content == "<1%" && s.style == palette.footer_style(FooterTone::Error))
        );
    }

    #[test]
    fn tone_rules_use_pace_for_rolling_weekly_monthly_and_budget_thresholds() {
        let go_tone = |window: &str, meter: &GoMeter, at| go_value(window, meter, at, at).tone;
        let now = 1_700_000_000_i64;
        let rolling_resets = now + 4 * 3600 + 300; // nearly fresh window: expected ~1.7%
        let meter = |percent, limited, reset| GoMeter {
            used_percent: percent,
            limited,
            resets_at_epoch_secs: reset,
        };
        assert_eq!(
            go_tone("5h", &meter(30.0, false, Some(rolling_resets)), now),
            FooterTone::Error
        );
        assert_eq!(
            go_tone("5h", &meter(5.0, false, None), now),
            FooterTone::Muted
        );
        assert_eq!(
            go_tone(
                "weekly",
                &meter(25.0, false, Some(now + 7 * 86400 - 3600)),
                now
            ),
            FooterTone::Error
        );
        assert_eq!(
            go_tone("monthly", &meter(69.0, false, Some(now + 10)), now),
            FooterTone::Muted
        );
        assert_eq!(
            go_tone("monthly", &meter(70.0, false, None), now),
            FooterTone::Warning
        );
        assert_eq!(
            go_tone("monthly", &meter(90.0, false, None), now),
            FooterTone::Error
        );
        assert_eq!(
            go_tone("monthly", &meter(10.0, true, Some(now + 10)), now),
            FooterTone::Error
        );
        let budget = |limit, spent| Budget {
            id: "x".into(),
            limit_cents: limit,
            spent_cents: spent,
            coverage: BudgetCoverage::AllSpend,
            resets_at_epoch_secs: None,
        };
        assert_eq!(budget_tone(&budget(1000, 699)), FooterTone::Muted);
        assert_eq!(budget_tone(&budget(1000, 700)), FooterTone::Warning);
        assert_eq!(budget_tone(&budget(1000, 900)), FooterTone::Error);
        assert_eq!(budget_tone(&budget(1000, 1000)), FooterTone::Error);
        assert_eq!(budget_tone(&budget(0, 0)), FooterTone::Error);
    }

    #[tokio::test]
    async fn scheduling_coalesces_activity_and_refreshes_on_dialog_open() {
        let mut limits = OpenCodeLimits::default();
        let now = Instant::now();
        assert!(limits.due_kind(now, true, false).is_some());
        let generation = limits.begin_refresh(now);
        assert!(limits.pending());
        assert!(limits.due_kind(now, true, false).is_none());
        assert!(limits.finish(
            generation,
            Ok(LimitsOutcome::Limits(combined_snapshot())),
            now,
            100
        ));
        assert!(!limits.pending());
        // Scheduled cadence is five minutes.
        assert!(
            limits
                .due_kind(now + Duration::from_secs(299), true, false)
                .is_none()
        );
        assert!(
            limits
                .due_kind(now + HARNESS_LIMITS_REFRESH_INTERVAL, true, false)
                .is_some()
        );

        // Post-activity refresh starts once, then throttles for one minute and coalesces.
        limits.note_activity();
        limits.note_activity();
        assert!(matches!(
            limits.due_kind(now + Duration::from_secs(1), true, false),
            Some(RefreshKind::Activity)
        ));
        let generation = limits.begin_refresh(now + Duration::from_secs(1));
        assert!(limits.finish(
            generation,
            Ok(LimitsOutcome::NoLimits),
            now + Duration::from_secs(1),
            101
        ));
        limits.note_activity();
        limits.note_activity();
        assert!(
            limits
                .due_kind(now + Duration::from_secs(30), true, false)
                .is_none()
        );
        assert!(matches!(
            limits.due_kind(now + Duration::from_secs(61), true, false),
            Some(RefreshKind::Activity)
        ));

        // Dialog opening refreshes an old snapshot or a failed read.
        limits.note_activity();
        let generation = limits.begin_refresh(now + Duration::from_secs(61));
        assert!(limits.finish(
            generation,
            Ok(LimitsOutcome::Limits(combined_snapshot())),
            now + Duration::from_secs(61),
            1_000
        ));
        limits.next_refresh = Some(now + Duration::from_secs(1000));
        limits.on_open(1_059);
        assert!(
            limits
                .due_kind(now + Duration::from_secs(62), true, false)
                .is_none()
        );
        // At age 60 it becomes due even before the five-minute cadence.
        limits.on_open(1_060);
        assert!(
            limits
                .due_kind(now + Duration::from_secs(62), true, false)
                .is_some()
        );
    }

    #[test]
    fn failures_keep_last_snapshot_stale_and_generations_discard_invalidated_results() {
        let mut limits = OpenCodeLimits::default();
        let now = Instant::now();
        let generation = limits.begin_refresh(now);
        assert!(limits.finish(
            generation,
            Ok(LimitsOutcome::Limits(combined_snapshot())),
            now,
            100
        ));
        let generation = limits.begin_refresh(now + Duration::from_secs(301));
        assert!(limits.finish(
            generation,
            Err("OpenCode usage limits request failed.".into()),
            now + Duration::from_secs(301),
            401
        ));
        assert!(limits.is_stale());
        assert_eq!(
            limits.footer_entries(&[], 401),
            ["OpenCode Go 5h 85% wk 70% mo 60% · budget $12.40 left stale"]
        );
        let detail = limits.detail_lines(&[], 401).join("\n");
        assert!(detail.contains("warning: OpenCode usage limits request failed."));
        assert!(detail.contains("Stale limits"));

        // Invalidation discards the snapshot, and an old in-flight result is ignored.
        let generation = limits.begin_refresh(now + Duration::from_secs(400));
        limits.invalidate();
        assert!(!limits.has_snapshot());
        assert!(
            !limits
                .footer_entries(&[], 500)
                .iter()
                .any(|line| line.contains("OpenCode"))
        );
        assert!(limits.finish(
            generation,
            Ok(LimitsOutcome::Limits(combined_snapshot())),
            now + Duration::from_secs(401),
            501
        ));
        assert!(!limits.has_snapshot());
        assert!(!limits.pending());
        assert!(
            limits
                .due_kind(now + Duration::from_secs(402), true, false)
                .is_some()
        );
        // An unrelated/stale generation message is ignored.
        assert!(!limits.finish(12345, Ok(LimitsOutcome::NoLimits), now, 502));
    }

    #[test]
    fn unsupported_capability_is_cached_until_invalidation() {
        let mut limits = OpenCodeLimits::default();
        let now = Instant::now();
        let generation = limits.begin_refresh(now);
        assert!(limits.finish(generation, Ok(LimitsOutcome::Unsupported), now, 100));
        assert!(limits.is_unsupported());
        assert!(
            limits
                .due_kind(now + Duration::from_secs(301), true, false)
                .is_none()
        );
        limits.on_open(10_000);
        assert!(
            limits
                .due_kind(now + Duration::from_secs(301), true, false)
                .is_none()
        );
        let detail = limits.detail_lines(&[], 10_000).join("\n");
        assert!(detail.contains("limits unavailable"));
        assert!(!detail.contains("error:"));
        limits.invalidate();
        assert!(!limits.is_unsupported());
        assert!(
            limits
                .due_kind(now + Duration::from_secs(301), true, false)
                .is_some()
        );
    }

    #[test]
    fn detail_rows_distinguish_loading_no_limits_unavailable_and_failure() {
        let mut limits = OpenCodeLimits::default();
        let loading = limits.detail_lines(&[], 100).join("\n");
        assert!(loading.contains("loading OpenCode limits"));
        let now = Instant::now();
        let generation = limits.begin_refresh(now);
        assert!(limits.finish(generation, Ok(LimitsOutcome::NoLimits), now, 100));
        let empty = limits.detail_lines(&[], 100).join("\n");
        assert!(empty.contains("no limits reported"));
        assert!(!empty.contains("error:"));
        let generation = limits.begin_refresh(now + HARNESS_LIMITS_REFRESH_INTERVAL);
        assert!(limits.finish(
            generation,
            Err("OpenCode usage limits request failed.".into()),
            now + HARNESS_LIMITS_REFRESH_INTERVAL,
            400
        ));
        let failed = limits.detail_lines(&[], 400).join("\n");
        assert!(failed.contains("limits unavailable"));
        assert!(failed.contains("error: OpenCode usage limits request failed."));
    }

    #[test]
    fn context_change_invalidates_snapshot_and_pending_generation() {
        let mut limits = OpenCodeLimits::default();
        let config = crate::harness_config::ForgraConfig::default();
        let context = OpenCodeLimitsContext {
            base_dir: Utf8PathBuf::from("a"),
            state_dir: Utf8PathBuf::from("a"),
            interactive_harness: InteractiveHarness::OpenCode,
            workflow_harness_overrides: Vec::new(),
            config: config.clone(),
            trust_path: None,
            repository_trusted: false,
            untrusted_full_access_profiles: Default::default(),
            affected_roles: Default::default(),
        };
        limits.observe_context(context.clone());
        let now = Instant::now();
        let generation = limits.begin_refresh(now);
        assert!(limits.finish(
            generation,
            Ok(LimitsOutcome::Limits(combined_snapshot())),
            now,
            100
        ));
        assert!(limits.has_snapshot());
        limits.observe_context(context.clone());
        assert!(limits.has_snapshot());
        let changed = OpenCodeLimitsContext {
            interactive_harness: InteractiveHarness::Codex,
            ..context
        };
        limits.observe_context(changed);
        assert!(!limits.has_snapshot());
        assert!(!limits.is_stale());
    }
}
