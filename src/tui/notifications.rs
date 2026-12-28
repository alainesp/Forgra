use super::*;

pub(super) const HOUR: Duration = Duration::from_secs(3600);
const DISPLAY: Duration = Duration::from_secs(30);
type Models = BTreeSet<String>;

pub(super) fn path(base: &Utf8Path) -> Utf8PathBuf {
    forgra_root(base).join("dashboard-notifications.json")
}

#[derive(Clone, Serialize, Deserialize)]
struct Reading {
    at: i64,
    remaining: f64,
    reset: Option<i64>,
}

impl Reading {
    fn valid(&self) -> bool {
        (0.0..=100.0).contains(&self.remaining) && self.reset.is_none_or(|reset| reset > self.at)
    }
}
#[derive(Clone, Serialize, Deserialize)]
struct Refill {
    window: String,
    before: f64,
    after: f64,
    expected: i64,
    reset: Option<i64>,
}
#[derive(Clone, Serialize, Deserialize)]
enum Change {
    Models { added: Models, removed: Models },
    Quota(Vec<Refill>),
}
#[derive(Clone, Serialize, Deserialize)]
struct Notice {
    provider: HarnessKind,
    at: i64,
    change: Change,
}
#[derive(Clone, Default, Serialize, Deserialize)]
pub(super) struct State {
    version: u32,
    #[serde(default)]
    codex_auth: Option<String>,
    #[serde(default)]
    opencode_workspace: Option<[u8; 32]>,
    models: BTreeMap<HarnessKind, Models>,
    limits: BTreeMap<HarnessKind, BTreeMap<String, Reading>>,
    pending: Vec<Notice>,
}

#[derive(Clone)]
pub(super) struct AvailabilityNotice {
    pub(super) key: ProviderCheckKey,
    pub(super) event: AvailabilityEvent,
}

#[derive(Default)]
pub(super) struct Notifications {
    state: State,
    persistence_blocked: bool,
    deferred_codex: Vec<Reading>,
    pub(super) warning: Option<String>,
    pub(super) accepted: BTreeSet<HarnessKind>,
    current: Option<Notice>,
    remaining: Duration,
    since: Option<Instant>,
    details: Option<usize>,
    hits: Option<(Rect, Rect)>,
    details_back: Option<Rect>,
    availability_pending: Vec<AvailabilityNotice>,
    availability_current: Option<AvailabilityNotice>,
    availability_showing: bool,
}

fn identities(catalog: &HarnessCatalog, kind: HarnessKind) -> Models {
    let Some(entry) = catalog.harnesses.get(&kind) else {
        return Models::new();
    };
    // Older OpenCode caches have no way to distinguish session-only choices.
    if kind == HarnessKind::OpenCode {
        return entry.opencode_listed_models.clone();
    }
    entry
        .models
        .iter()
        .filter_map(|m| {
            let id = m.value.trim();
            if id.is_empty() {
                return None;
            }
            Some(
                match kind {
                    HarnessKind::Antigravity => {
                        crate::harness_catalog::antigravity::model_family(id)
                            .map_or(id, |f| f.canonical_name)
                    }
                    _ => id,
                }
                .to_owned(),
            )
        })
        .collect()
}

impl State {
    fn models(&mut self, provider: HarnessKind, next: Models, at: i64) {
        if next.is_empty() || self.models.get(&provider) == Some(&next) {
            return;
        }
        let Some(mut before) = self.models.insert(provider, next.clone()) else {
            return;
        };
        let index = self
            .pending
            .iter()
            .position(|n| n.provider == provider && matches!(n.change, Change::Models { .. }))
            .unwrap_or(self.pending.len());
        if index < self.pending.len()
            && let Change::Models { added, removed } = self.pending.remove(index).change
        {
            before.retain(|id| !added.contains(id));
            before.extend(removed);
        }
        if before != next {
            self.pending.insert(
                index,
                Notice {
                    provider,
                    at,
                    change: Change::Models {
                        added: next.difference(&before).cloned().collect(),
                        removed: before.difference(&next).cloned().collect(),
                    },
                },
            );
        }
    }

    fn quota(
        &mut self,
        provider: HarnessKind,
        at: i64,
        values: impl IntoIterator<Item = (String, f64, Option<i64>)>,
    ) {
        let limits = self.limits.entry(provider).or_default();
        let mut changes = Vec::new();
        for (window, remaining, reset) in values {
            let reading = Reading {
                at,
                remaining,
                reset,
            };
            if !reading.valid() || limits.get(&window).is_some_and(|r| r.at > at) {
                continue;
            }
            if let Some(old) = limits.insert(window.clone(), reading) && let Some(expected) = old.reset
                && expected > at.saturating_add(300)
                && remaining >= 95.0
                // Fraction-to-percent conversion can lose a unit in the last place.
                && remaining - old.remaining >= 10.0 - 100.0 * f64::EPSILON
            {
                changes.push(Refill {
                    window,
                    before: old.remaining,
                    after: remaining,
                    expected,
                    reset,
                });
            }
        }
        if !changes.is_empty() {
            self.pending.push(Notice {
                provider,
                at,
                change: Change::Quota(changes),
            });
        }
    }

    pub(super) fn saved_usage_providers(&self) -> BTreeSet<HarnessKind> {
        self.limits
            .iter()
            .filter(|(_, windows)| windows.values().any(Reading::valid))
            .map(|(&provider, _)| provider.real_kind())
            .collect()
    }
}

impl Notifications {
    pub(super) fn load(base: &Utf8Path, catalog: &HarnessCatalog, owner: bool) -> Self {
        if !owner {
            return Self::default();
        }
        let mut this = Self::default();
        match fs::read_to_string(path(base)) {
            Ok(json) => match serde_json::from_str::<State>(&json) {
                Ok(state) if state.version == 1 => this.state = state,
                _ => {
                    this.warning = Some(
                        "Dashboard notification state ignored (invalid or unsupported version)"
                            .into(),
                    )
                }
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => this.warning = Some(format!("Dashboard notification load failed: {e}")),
        }
        this.persistence_blocked = this.warning.is_some();
        this.state.version = 1;
        for (&kind, entry) in &catalog.harnesses {
            if entry.generation.is_some() && !this.state.models.contains_key(&kind) {
                this.state.models(kind, identities(catalog, kind), 0)
            }
        }
        this
    }

    pub(super) fn saved_usage_providers(&self) -> BTreeSet<HarnessKind> {
        self.state.saved_usage_providers()
    }

    pub(super) fn opencode_ids(&self) -> Option<Models> {
        self.state.models.get(&HarnessKind::OpenCode).cloned()
    }

    pub(super) fn deadline(&self) -> Option<Instant> {
        self.since.map(|start| start + self.remaining)
    }

    pub(super) fn pause(&mut self, now: Instant) {
        self.hits = None;
        self.details_back = None;
        if let Some(start) = self.since.take() {
            self.remaining = self
                .remaining
                .saturating_sub(now.saturating_duration_since(start));
            if self.remaining.is_zero() {
                self.current = None;
                self.availability_current = None;
                self.availability_showing = false;
            }
        }
    }

    pub(super) fn enqueue_availability(&mut self, key: ProviderCheckKey, event: AvailabilityEvent) {
        if let Some(current) = &mut self.availability_current
            && self.availability_showing
            && current.key == key
        {
            current.event = event;
            return;
        }
        if let Some(pending) = self
            .availability_pending
            .iter_mut()
            .find(|notice| notice.key == key)
        {
            pending.event = event;
            return;
        }
        self.availability_pending
            .push(AvailabilityNotice { key, event });
    }

    pub(super) fn withdraw_availability(&mut self, key: ProviderCheckKey) {
        self.availability_pending.retain(|notice| notice.key != key);
        if self
            .availability_current
            .as_ref()
            .is_some_and(|notice| notice.key == key)
        {
            self.availability_current = None;
            if self.availability_showing {
                self.availability_showing = false;
                self.since = None;
                self.hits = None;
                self.remaining = Duration::ZERO;
            }
        }
    }

    #[cfg(test)]
    pub(super) fn has_availability_notice(&self, key: ProviderCheckKey) -> bool {
        self.availability_pending.iter().any(|n| n.key == key)
            || self
                .availability_current
                .as_ref()
                .is_some_and(|n| n.key == key)
    }

    fn present(&mut self, now: Instant) -> bool {
        self.since = Some(now);
        if self.current.is_some() {
            return false;
        }
        let index = self
            .state
            .pending
            .iter()
            .position(|n| matches!(n.change, Change::Quota(_)))
            .unwrap_or(0);
        self.current = Some(self.state.pending.remove(index));
        self.remaining = DISPLAY;
        true
    }

    fn present_availability(&mut self, now: Instant) -> bool {
        self.since = Some(now);
        if self.availability_current.is_some() {
            self.availability_showing = true;
            return false;
        }
        let Some(notice) = self.availability_pending.first().cloned() else {
            return false;
        };
        self.availability_pending.remove(0);
        self.availability_current = Some(notice);
        self.availability_showing = true;
        self.remaining = DISPLAY;
        true
    }

    pub(super) fn action(&mut self, code: KeyCode) -> bool {
        if self.hits.is_none() {
            return false;
        }
        if self.availability_showing {
            return match code {
                KeyCode::Char('x') => {
                    self.availability_current = None;
                    self.availability_showing = false;
                    self.hits = None;
                    self.details_back = None;
                    self.since = None;
                    true
                }
                _ => false,
            };
        }
        match code {
            KeyCode::Char('n') => {
                self.details = Some(0);
                self.hits = None;
                self.details_back = None;
            }
            KeyCode::Char('x') => {
                self.current = None;
                self.hits = None;
                self.details_back = None;
                self.since = None;
            }
            _ => return false,
        }
        true
    }

    pub(super) fn details_open(&self) -> bool {
        self.details.is_some()
    }

    pub(super) fn dialog_key(&mut self, code: KeyCode) -> bool {
        let Some(scroll) = &mut self.details else {
            return false;
        };
        match code {
            KeyCode::Esc => {
                self.details = None;
                self.hits = None;
                self.details_back = None;
            }
            KeyCode::Down => *scroll = scroll.saturating_add(1),
            KeyCode::Up => *scroll = scroll.saturating_sub(1),
            KeyCode::PageDown => *scroll = scroll.saturating_add(8),
            KeyCode::PageUp => *scroll = scroll.saturating_sub(8),
            KeyCode::Home => *scroll = 0,
            KeyCode::End => *scroll = usize::MAX,
            _ => {}
        }
        true
    }

    pub(super) fn mouse(&mut self, event: MouseEvent) -> bool {
        if self.details.is_some() {
            if event.kind == MouseEventKind::Down(MouseButton::Left)
                && self
                    .details_back
                    .is_some_and(|back| point_in_rect(event.column, event.row, back))
            {
                self.dialog_key(KeyCode::Esc);
            } else {
                match event.kind {
                    MouseEventKind::ScrollUp => {
                        self.dialog_key(KeyCode::Up);
                    }
                    MouseEventKind::ScrollDown => {
                        self.dialog_key(KeyCode::Down);
                    }
                    _ => {}
                }
            }
            true
        } else if let Some((details, close)) = self.hits
            && event.kind == MouseEventKind::Down(MouseButton::Left)
        {
            if point_in_rect(event.column, event.row, details) {
                self.action(KeyCode::Char('n'))
            } else if point_in_rect(event.column, event.row, close) {
                self.action(KeyCode::Char('x'))
            } else {
                false
            }
        } else {
            false
        }
    }
}

impl TuiApp {
    pub(super) fn observe_codex_weekly(&mut self, at: i64, remaining: f64, reset: Option<i64>) {
        if !self.owns_workspace() {
            return;
        }
        if self.doctor_pending {
            self.notifications.deferred_codex.push(Reading {
                at,
                remaining,
                reset,
            });
        } else {
            self.observe_quota(
                HarnessKind::Codex,
                at,
                [("Weekly".into(), remaining, reset)],
            );
        }
    }

    pub(super) fn finish_codex_auth(&mut self, report: &DoctorReport) {
        if let Some(h) = report.harnesses.iter().find(|h| h.name == "codex") {
            self.observe_codex_auth(&h.auth);
        }
        for reading in std::mem::take(&mut self.notifications.deferred_codex) {
            self.observe_codex_weekly(reading.at, reading.remaining, reading.reset);
        }
    }

    // Doctor can distinguish authentication modes even when it omits identity.
    fn observe_codex_auth(&mut self, auth: &str) {
        if !self.owns_workspace() {
            return;
        }
        if auth.contains("codex login") {
            self.forget_quota(HarnessKind::Codex);
            return;
        }
        let Some(mode) = ["ChatGPT", "API key", "GCP", "Bedrock"]
            .into_iter()
            .find(|label| auth.contains(label))
        else {
            return;
        };
        let state = &mut self.notifications.state;
        if state.codex_auth.as_deref() == Some(mode) {
            return;
        }
        if state.codex_auth.replace(mode.to_owned()).is_some() {
            state.limits.remove(&HarnessKind::Codex);
        }
        self.save_notices();
    }

    pub(super) fn save_notices(&self) {
        if self.owns_workspace()
            && !self.notifications.persistence_blocked
            && let Some(writer) = &self.writer
        {
            writer.notifications(self.notifications.state.clone());
        }
    }
    pub(super) fn forget_quota(&mut self, kind: HarnessKind) {
        if kind == HarnessKind::Codex {
            self.notifications.deferred_codex.clear();
        }
        if self.owns_workspace() && self.notifications.state.limits.remove(&kind).is_some() {
            self.save_notices()
        }
    }
    pub(super) fn observe_workspace(&mut self, digest: Option<[u8; 32]>) {
        if self.owns_workspace()
            && let Some(id) = digest
            && self
                .notifications
                .state
                .opencode_workspace
                .replace(id)
                .is_some_and(|old| old != id)
        {
            self.forget_quota(HarnessKind::OpenCode);
        }
    }
    pub(super) fn observe_catalog(&mut self, catalog: &HarnessCatalog, fresh: &[HarnessKind]) {
        if !self.owns_workspace() || !self.model_catalog_pending {
            return;
        }
        for &kind in fresh {
            // The report accumulates successful providers across effort updates.
            if self.notifications.accepted.contains(&kind) {
                continue;
            }
            let ids = identities(catalog, kind);
            if !ids.is_empty() {
                self.notifications.accepted.insert(kind);
                self.notifications.state.models(
                    kind,
                    ids,
                    OffsetDateTime::now_utc().unix_timestamp(),
                );
                self.save_notices();
            }
        }
    }
    pub(super) fn observe_quota(
        &mut self,
        kind: HarnessKind,
        at: i64,
        values: impl IntoIterator<Item = (String, f64, Option<i64>)>,
    ) {
        if self.owns_workspace() {
            self.notifications.state.quota(kind, at, values);
            self.save_notices();
        }
    }
}

fn timestamp(epoch: i64) -> String {
    OffsetDateTime::from_unix_timestamp(epoch).map_or_else(
        |_| epoch.to_string(),
        |t| {
            format!(
                "{} {:02}:{:02}:{:02} UTC",
                t.date(),
                t.hour(),
                t.minute(),
                t.second()
            )
        },
    )
}
impl Notice {
    fn title(&self) -> String {
        let name = match self.change {
            Change::Models { .. } => "Model catalog",
            Change::Quota(_) => "Unexpected quota reset",
        };
        format!("{name} - {}", self.provider.display_name())
    }
    fn lines(&self, palette: ThemePalette, preview: Option<usize>) -> Vec<Line<'static>> {
        let details = preview.is_none();
        let mut lines = vec![];
        let observed = format!("Observed {}", timestamp(self.at));
        if details {
            lines.push(Line::from(observed.clone()));
        }
        match &self.change {
            Change::Models { added, removed } => {
                for (label, ids, color) in [
                    ("Added", added, palette.success),
                    ("Removed", removed, palette.error),
                ] {
                    if ids.is_empty() {
                        continue;
                    }
                    let style = Style::default().fg(color);
                    if details {
                        lines.extend(
                            ids.iter()
                                .map(|id| Line::styled(format!("{label}  {id}"), style)),
                        );
                    } else {
                        lines.push(Line::styled(
                            truncate_display_width_ascii(
                                &format!(
                                    "{label}  {}",
                                    ids.iter()
                                        .take(1 + preview.unwrap_or_default() / 3)
                                        .cloned()
                                        .collect::<Vec<_>>()
                                        .join(", ")
                                ),
                                preview.unwrap_or_default(),
                            ),
                            style,
                        ));
                    }
                }
            }
            Change::Quota(changes) => {
                for change in changes {
                    lines.push(Line::styled(
                        if preview.is_some_and(|width| width < change.window.len() + 40) {
                            format!(
                                "{} {:.1}% -> {:.1}%",
                                change.window, change.before, change.after
                            )
                        } else {
                            format!(
                                "{} allowance increased from {:.2}% to {:.2}%",
                                change.window, change.before, change.after
                            )
                        },
                        Style::default().fg(palette.success),
                    ));
                    if details {
                        lines.push(Line::from(format!(
                            "Expected reset {} / New reset {}",
                            timestamp(change.expected),
                            change.reset.map_or_else(|| "unknown".into(), timestamp)
                        )));
                    } else {
                        let seconds = change.expected.saturating_sub(self.at);
                        let observed = OffsetDateTime::from_unix_timestamp(self.at)
                            .map_or(observed.clone(), |t| {
                                format!("Observed {:02}:{:02} UTC", t.hour(), t.minute())
                            });
                        lines.push(Line::from(format!(
                            "{observed} - Expected reset in {}d {}h {}m",
                            seconds / 86400,
                            seconds / 3600 % 24,
                            seconds / 60 % 60
                        )));
                        break;
                    }
                }
            }
        }
        lines
    }
}

impl TuiApp {
    pub(super) fn render_notice(&mut self, frame: &mut Frame<'_>, area: Rect) -> Rect {
        if area.width < 10
            || area.height < 6
            || self.notice_obstructed()
            || self.notifications.details.is_some()
            || !self.owns_workspace()
        {
            return area;
        }
        if self.notifications.current.is_none()
            && self.notifications.state.pending.is_empty()
            && self.notifications.availability_current.is_none()
            && self.notifications.availability_pending.is_empty()
        {
            return area;
        }
        if self.notifications.availability_showing
            && self.notifications.availability_current.is_some()
        {
            self.notifications.present_availability(Instant::now());
        } else if self.notifications.current.is_some()
            || !self.notifications.state.pending.is_empty()
        {
            self.notifications.availability_showing = false;
            if self.notifications.present(Instant::now()) {
                self.save_notices();
            }
        } else if self.notifications.availability_current.is_some()
            || !self.notifications.availability_pending.is_empty()
        {
            self.notifications.present_availability(Instant::now());
        }
        if self.notifications.availability_showing {
            return self.render_availability_notice(frame, area);
        }
        let n = &mut self.notifications;
        let notice = n.current.as_ref().unwrap();
        let width = usize::from(area.width);
        let mut title = match notice.change {
            Change::Models { .. } => [
                format!("Notice - {}", notice.title()),
                format!("Notice - {} models", notice.provider.display_name()),
                format!("Notice - {}", notice.provider.display_name()),
                "Notice".to_owned(),
            ]
            .into_iter()
            .find(|title| display_width(title) + 2 <= width)
            .unwrap_or_else(|| "Notice".to_owned()),
            Change::Quota(_) => {
                let mut title = notice.title();
                if display_width(&title) + 2 > width {
                    title = format!("{} refill", notice.provider.display_name());
                }
                title
            }
        };
        if !n.state.pending.is_empty() {
            let waiting = format!(" - {} waiting", n.state.pending.len());
            if display_width(&title) + display_width(&waiting) + 2 <= width {
                title.push_str(&waiting);
            }
        }
        let lines = notice.lines(self.palette, Some(usize::from(area.width - 2)));
        let height = 2 + lines.len() as u16;
        let banner = Rect { height, ..area };
        frame.render_widget(
            Paragraph::new(lines).block(panel_block(title, self.palette)),
            banner,
        );
        let (left, right) = if area.width >= 24 {
            ("[n Details]", "[x Close]")
        } else {
            ("[n]", "[x]")
        };
        let close = Rect::new(
            area.right() - 1 - right.len() as u16,
            banner.bottom() - 1,
            right.len() as u16,
            1,
        );
        let details = Rect::new(
            close.x - 1 - left.len() as u16,
            close.y,
            left.len() as u16,
            1,
        );
        frame.render_widget(Paragraph::new(left), details);
        frame.render_widget(Paragraph::new(right), close);
        n.hits = Some((details, close));
        Rect {
            y: area.y + height,
            height: area.height - height,
            ..area
        }
    }

    fn render_availability_notice(&mut self, frame: &mut Frame<'_>, area: Rect) -> Rect {
        let n = &mut self.notifications;
        let Some(notice) = n.availability_current.clone() else {
            return area;
        };
        let width = usize::from(area.width);
        let mut title = notice.key.notice_title(notice.event);
        for shortened in [
            format!(
                "Notice - {} {}",
                notice.key.provider.display_name(),
                match notice.key.kind {
                    ProviderCheckKind::ModelDiscovery => "models",
                    ProviderCheckKind::Usage => "usage",
                }
            ),
            "Notice".to_owned(),
        ] {
            if display_width(&title) + 2 > width {
                title = shortened;
            } else {
                break;
            }
        }
        if display_width(&title) + 2 > width {
            title = truncate_display_width(&title, width.saturating_sub(2));
        }
        let waiting = n.availability_pending.len() + n.state.pending.len();
        if waiting > 0 {
            let suffix = format!(" - {waiting} waiting");
            if display_width(&title) + display_width(&suffix) + 2 <= width {
                title.push_str(&suffix);
            }
        }
        let lines = vec![Line::styled(
            notice.key.notice_line(notice.event),
            Style::default().fg(self.palette.success),
        )];
        let height = 2 + lines.len() as u16;
        let banner = Rect { height, ..area };
        frame.render_widget(
            Paragraph::new(lines).block(panel_block(title, self.palette)),
            banner,
        );
        let right = if area.width >= 24 { "[x Close]" } else { "[x]" };
        let close = Rect::new(
            area.right() - 1 - right.len() as u16,
            banner.bottom() - 1,
            right.len() as u16,
            1,
        );
        frame.render_widget(Paragraph::new(right), close);
        n.hits = Some((Rect::new(0, 0, 0, 0), close));
        Rect {
            y: area.y + height,
            height: area.height - height,
            ..area
        }
    }

    pub(super) fn render_notice_details(&mut self, frame: &mut Frame<'_>) -> bool {
        self.notifications.details_back = None;
        let n = &mut self.notifications;
        let (Some(scroll), Some(notice)) = (&mut n.details, &n.current) else {
            return false;
        };
        const PADDING: u16 = 1;
        const BACK_FULL: &str = "[Esc Back]";
        const BACK_COMPACT: &str = "[Esc]";
        let root = frame.area();
        let title = notice.title();
        let body_lines = notice.lines(self.palette, None);
        let body_width = body_lines
            .iter()
            .map(|line| {
                line.spans
                    .iter()
                    .map(|span| display_width(span.content.as_ref()))
                    .sum::<usize>()
            })
            .max()
            .unwrap_or(0);
        let title_width = display_width(&title);
        let body_outer_width = body_width
            .saturating_add(usize::from(PADDING) * 2)
            .saturating_add(2);
        let header_width = title_width
            .saturating_add(1)
            .saturating_add(display_width(BACK_FULL))
            .saturating_add(2);
        let width = body_outer_width
            .max(header_width)
            .min(usize::from(root.width))
            .min(usize::from(u16::MAX)) as u16;
        let padding = if usize::from(width) >= body_outer_width {
            PADDING
        } else {
            0
        };
        let inner_width = width.saturating_sub(2);
        let content_width = inner_width.saturating_sub(padding.saturating_mul(2));
        let rows: Vec<_> = body_lines
            .iter()
            .flat_map(|line| soft_wrap_line(line, content_width))
            .collect();
        let height = u16::try_from(rows.len().saturating_add(2))
            .unwrap_or(u16::MAX)
            .min(root.height);
        let rect = Rect::new(
            root.x + (root.width - width) / 2,
            root.y + (root.height - height) / 2,
            width,
            height,
        );
        let body_height = height.saturating_sub(2);
        *scroll = (*scroll).min(rows.len().saturating_sub(usize::from(body_height)));
        let inner = usize::from(inner_width);
        let back = if title_width + 1 + display_width(BACK_FULL) <= inner {
            Some(BACK_FULL)
        } else if title_width + 1 + display_width(BACK_COMPACT) <= inner {
            Some(BACK_COMPACT)
        } else {
            None
        };
        let visible_title = if back.is_some() {
            title
        } else {
            truncate_display_width(&title, inner)
        };
        let mut block = panel_block(visible_title, self.palette);
        let mut back_hit = None;
        if let Some(label) = back {
            let label_width = display_width(label) as u16;
            back_hit = Some(Rect::new(
                rect.x + rect.width - 1 - label_width,
                rect.y,
                label_width,
                1,
            ));
            block = block.title_top(
                Line::from(Span::styled(
                    label,
                    Style::default().fg(self.palette.accent),
                ))
                .right_aligned(),
            );
        }
        frame.render_widget(Clear, rect);
        frame.render_widget(block, rect);
        let body_area = Rect::new(rect.x + 1 + padding, rect.y + 1, content_width, body_height);
        if !body_area.is_empty() {
            let visible_rows = rows
                .into_iter()
                .skip(*scroll)
                .take(usize::from(body_area.height))
                .collect::<Vec<_>>();
            frame.render_widget(Paragraph::new(visible_rows), body_area);
        }
        if rect.height > 0 {
            n.details_back = back_hit;
        }
        true
    }
}

pub(super) fn hourly_due(now: Instant, next: &mut Instant, owner: bool, pending: bool) -> bool {
    if now < *next {
        return false;
    }
    *next = now + HOUR;
    owner && !pending
}

#[cfg(test)]
mod dashboard_notifications {
    use super::*;

    use HarnessKind::{Antigravity, Codex, OpenCode};

    fn ids(values: &[&str]) -> Models {
        values.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn net_changes_priority_and_visible_time() {
        let mut n = Notifications::default();
        n.state.models(Codex, ids(&["one"]), 1);
        n.state.models(Codex, Models::new(), 2);
        assert!(n.state.pending.is_empty());
        n.state.models(Codex, ids(&["two"]), 3);
        n.state.models(Codex, ids(&["one"]), 4);
        assert!(n.state.pending.is_empty());
        n.state.models(Codex, ids(&["two"]), 5);
        n.state.models(Codex, ids(&["three"]), 6);
        n.state.models(Codex, ids(&["three"]), 7);
        let Change::Models { added, removed } = &n.state.pending[0].change else {
            panic!()
        };
        assert_eq!(added, &ids(&["three"]));
        assert_eq!(removed, &ids(&["one"]));
        for (at, r) in [(1, 85.), (2, 95.)] {
            n.state.quota(
                OpenCode,
                at,
                [
                    ("weekly".into(), r, Some(900)),
                    ("monthly".into(), r, Some(800)),
                ],
            );
        }
        let now = Instant::now();
        assert!(n.present(now));
        assert!(matches!(&n.current.as_ref().unwrap().change,Change::Quota(v) if v.len()==2));
        n.pause(now + Duration::from_secs(9));
        assert_eq!(n.deadline(), None);
        assert!(!n.present(now + HOUR));
        assert_eq!(n.deadline(), Some(now + HOUR + Duration::from_secs(21)));
        n.pause(n.deadline().unwrap());
        assert!(n.current.is_none());
        assert!(n.present(now + HOUR + DISPLAY));
        assert_eq!(n.current.unwrap().provider, Codex);
    }

    #[test]
    fn exact_quota_boundaries_and_schedules() {
        for (before, after, reset, expected) in [
            (85., 95., Some(401), 1),
            (0.852 * 100., 0.952 * 100., Some(401), 1),
            (0.852001 * 100., 0.952 * 100., Some(401), 0),
            (85.001, 95., Some(401), 0),
            (20., 94.999, Some(401), 0),
            (20., 100., Some(400), 0),
            (20., 100., Some(99), 0),
            (20., 100., None, 0),
            (99., 99., Some(500), 0),
        ] {
            let mut state = State::default();
            state.quota(Antigravity, 10, [("a-weekly".into(), before, reset)]);
            state.quota(Antigravity, 9, [("a-weekly".into(), 100., Some(500))]);
            state.quota(
                Antigravity,
                100,
                [
                    ("b-weekly".into(), 100., Some(600)),
                    ("a-weekly".into(), after, Some(700)),
                ],
            );
            assert_eq!(state.pending.len(), expected);
        }
    }

    #[test]
    fn hourly_overlap_and_passive() {
        let now = Instant::now();
        let mut next = now + HOUR;
        assert!(!hourly_due(now, &mut next, true, false));
        assert!(hourly_due(now + HOUR, &mut next, true, false));
        assert!(!hourly_due(next, &mut next, true, true));
        assert!(!hourly_due(next, &mut next, false, false));
    }
}
