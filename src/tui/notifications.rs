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

    #[cfg(all(test, feature = "tui-harness-tests"))]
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

#[cfg(all(test, feature = "tui-harness-tests"))]
mod dashboard_notifications {
    use super::*;
    use crate::tui::tests::{
        clear_startup_tab, codex_available_limit_entry, onboarding_doctor_report, render_to_text,
        temp_git_root, test_app,
    };
    use HarnessKind::{Antigravity, Codex, OpenCode};
    use ratatui::backend::TestBackend;
    use ratatui::buffer::Buffer;
    fn ids(values: &[&str]) -> Models {
        values.iter().map(|s| s.to_string()).collect()
    }

    const SAMPLE_AT: i64 = 1_797_931_800;

    fn notification_app(
        provider: HarnessKind,
        change: Change,
        at: i64,
    ) -> (tempfile::TempDir, TuiApp) {
        let (temp, root) = temp_git_root();
        let mut app = test_app(root);
        clear_startup_tab(&mut app);
        app.side_panel_visible = false;
        app.open_core_tab(MainView::Dashboard);
        app.focus_pane = FocusPane::Main;
        app.notifications.state.pending.push(Notice {
            provider,
            at,
            change,
        });
        (temp, app)
    }

    fn details_app(provider: HarnessKind, change: Change, at: i64) -> (tempfile::TempDir, TuiApp) {
        let (temp, mut app) = notification_app(provider, change, at);
        let notice = app.notifications.state.pending.remove(0);
        app.notifications.current = Some(notice);
        app.notifications.details = Some(0);
        (temp, app)
    }

    fn render_full_buffer(app: &mut TuiApp, width: u16, height: u16) -> Buffer {
        let backend = TestBackend::new(width, height);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        terminal.draw(|frame| app.render(frame)).unwrap();
        terminal.backend().buffer().clone()
    }

    fn render_details_buffer(app: &mut TuiApp, width: u16, height: u16) -> Buffer {
        let backend = TestBackend::new(width, height);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| {
                app.render_notice_details(frame);
            })
            .unwrap();
        terminal.backend().buffer().clone()
    }

    fn render_banner_buffer(app: &mut TuiApp, width: u16, height: u16) -> Buffer {
        let backend = TestBackend::new(width, height);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| {
                let area = frame.area();
                app.render_notice(frame, area);
            })
            .unwrap();
        terminal.backend().buffer().clone()
    }

    fn buffer_rows(buffer: &Buffer) -> Vec<String> {
        (0..buffer.area.height)
            .map(|y| {
                (0..buffer.area.width)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect::<String>()
            })
            .collect()
    }

    fn dialog_rect(buffer: &Buffer) -> Rect {
        let mut left = None;
        let mut right = None;
        let mut top = None;
        let mut bottom = None;
        for y in 0..buffer.area.height {
            for x in 0..buffer.area.width {
                match buffer[(x, y)].symbol() {
                    "┌" => {
                        left = Some(x);
                        top = Some(y);
                    }
                    "┐" => right = Some(x),
                    "└" => bottom = Some(y),
                    _ => {}
                }
            }
        }
        Rect::new(
            left.expect("dialog left border"),
            top.expect("dialog top border"),
            right.expect("dialog right border") - left.unwrap() + 1,
            bottom.expect("dialog bottom border") - top.unwrap() + 1,
        )
    }

    fn dialog_rows(buffer: &Buffer, rect: Rect) -> Vec<String> {
        (rect.y..rect.bottom())
            .map(|y| {
                (rect.x..rect.right())
                    .map(|x| buffer[(x, y)].symbol())
                    .collect::<String>()
            })
            .collect()
    }

    fn mouse(kind: MouseEventKind, column: u16, row: u16) -> MouseEvent {
        MouseEvent {
            kind,
            column,
            row,
            modifiers: KeyModifiers::NONE,
        }
    }

    #[test]
    fn catalog_banner_notice_titles_styles_and_fallbacks() {
        for (added, removed) in [
            (ids(&["added-model"]), Models::new()),
            (Models::new(), ids(&["removed-model"])),
            (ids(&["added-model"]), ids(&["removed-model"])),
        ] {
            let (_temp, mut app) =
                notification_app(Codex, Change::Models { added, removed }, SAMPLE_AT);
            let text = render_to_text(&mut app, 80, 24);
            assert!(text.contains("Notice - Model catalog - Codex"), "{text}");
        }

        let (_temp, mut app) = notification_app(
            Codex,
            Change::Models {
                added: ids(&["new-model"]),
                removed: ids(&["old-model"]),
            },
            SAMPLE_AT,
        );
        let buffer = render_full_buffer(&mut app, 80, 24);
        let rows = buffer_rows(&buffer);
        let title_row = rows
            .iter()
            .find(|row| row.contains("Notice - Model catalog - Codex"))
            .expect("catalog banner title");
        let added_row = rows
            .iter()
            .position(|row| row.contains("Added  new-model"))
            .expect("added model line");
        let removed_row = rows
            .iter()
            .position(|row| row.contains("Removed  old-model"))
            .expect("removed model line");
        let added_x = rows[added_row].find("Added").unwrap() as u16;
        let removed_x = rows[removed_row].find("Removed").unwrap() as u16;
        assert_eq!(buffer[(added_x, added_row as u16)].fg, app.palette.success);
        assert_eq!(
            buffer[(removed_x, removed_row as u16)].fg,
            app.palette.error
        );
        let title_x = title_row.find("Notice").unwrap() as u16;
        let title_fg = buffer[(
            title_x,
            rows.iter().position(|row| row == title_row).unwrap() as u16,
        )]
            .fg;
        assert_eq!(
            buffer[(
                title_x + 1,
                rows.iter().position(|row| row == title_row).unwrap() as u16
            )]
                .fg,
            title_fg
        );

        for (width, expected) in [
            (32, "Notice - Model catalog - Codex"),
            (31, "Notice - Codex models"),
            (22, "Notice - Codex"),
            (15, "Notice"),
            (10, "Notice"),
        ] {
            let (_temp, mut app) = notification_app(
                Codex,
                Change::Models {
                    added: ids(&["new-model"]),
                    removed: Models::new(),
                },
                SAMPLE_AT,
            );
            let buffer = render_banner_buffer(&mut app, width, 10);
            let text = buffer_rows(&buffer).join("\n");
            assert!(
                text.contains(&format!("┌{expected}")),
                "width {width} expected {expected:?}:\n{text}"
            );
            if width >= 32 {
                assert!(text.contains("Notice - Model catalog - Codex"));
            } else if width >= 23 {
                assert!(!text.contains("Model catalog"));
            }
        }

        let (_temp, mut app) = notification_app(
            Codex,
            Change::Models {
                added: ids(&["new-model"]),
                removed: Models::new(),
            },
            SAMPLE_AT,
        );
        app.notifications.state.pending.push(Notice {
            provider: Codex,
            at: SAMPLE_AT,
            change: Change::Models {
                added: ids(&["second-model"]),
                removed: Models::new(),
            },
        });
        let wide = buffer_rows(&render_banner_buffer(&mut app, 50, 10)).join("\n");
        assert!(
            wide.contains("Notice - Model catalog - Codex - 1 waiting"),
            "{wide}"
        );
        let narrow = buffer_rows(&render_banner_buffer(&mut app, 43, 10)).join("\n");
        assert!(
            narrow.contains("┌Notice - Model catalog - Codex──"),
            "{narrow}"
        );
        assert!(!narrow.contains("waiting"), "{narrow}");
        let short = buffer_rows(&render_banner_buffer(&mut app, 22, 10)).join("\n");
        assert!(short.contains("┌Notice - Codex─"), "{short}");
        assert!(!short.contains("waiting"), "{short}");
    }

    #[test]
    fn quota_banners_keep_their_existing_titles() {
        let change = Change::Quota(vec![Refill {
            window: "Weekly".into(),
            before: 85.,
            after: 95.,
            expected: SAMPLE_AT + 3600,
            reset: Some(SAMPLE_AT + 4000),
        }]);
        let (_temp, mut app) = notification_app(Codex, change, SAMPLE_AT);
        let wide = render_to_text(&mut app, 80, 24);
        assert!(wide.contains("Unexpected quota reset - Codex"), "{wide}");
        assert!(!wide.contains("Notice -"), "{wide}");

        let (_temp, mut app) = notification_app(
            Codex,
            Change::Quota(vec![Refill {
                window: "Weekly".into(),
                before: 85.,
                after: 95.,
                expected: SAMPLE_AT + 3600,
                reset: Some(SAMPLE_AT + 4000),
            }]),
            SAMPLE_AT,
        );
        let narrow = render_to_text(&mut app, 20, 24);
        assert!(narrow.contains("┌Codex refill"), "{narrow}");
        assert!(!narrow.contains("Notice -"), "{narrow}");
    }

    #[test]
    fn details_dialog_is_content_sized_centered_and_accented() {
        let (_temp, mut app) = details_app(
            Codex,
            Change::Models {
                added: ids(&["example-model"]),
                removed: Models::new(),
            },
            SAMPLE_AT,
        );
        let buffer = render_details_buffer(&mut app, 80, 24);
        let rect = dialog_rect(&buffer);
        assert_eq!(rect, Rect::new(22, 10, 36, 4));
        let rows = dialog_rows(&buffer, rect);
        assert_eq!(
            rows,
            vec![
                "┌Model catalog - Codex───[Esc Back]┐".to_owned(),
                "│ Observed 2026-12-22 09:30:00 UTC │".to_owned(),
                format!("│ {:<32} │", "Added  example-model"),
                format!("└{}┘", "─".repeat(34)),
            ]
        );
        let back = Rect::new(rect.right() - 1 - 10, rect.y, 10, 1);
        assert_eq!(app.notifications.details_back, Some(back));
        for x in back.x..back.right() {
            assert_eq!(buffer[(x, back.y)].fg, app.palette.accent, "x={x}");
        }
        let title_x = rect.x + 1;
        assert_eq!(
            buffer[(title_x, rect.y)].fg,
            buffer[(title_x + 1, rect.y)].fg
        );
        assert_ne!(buffer[(title_x, rect.y)].fg, app.palette.accent);

        let (_temp, mut app) = details_app(
            Codex,
            Change::Quota(vec![Refill {
                window: "Weekly".into(),
                before: 85.,
                after: 95.,
                expected: SAMPLE_AT + 3600,
                reset: Some(SAMPLE_AT + 4000),
            }]),
            SAMPLE_AT,
        );
        let buffer = render_details_buffer(&mut app, 100, 24);
        let rect = dialog_rect(&buffer);
        let rows = dialog_rows(&buffer, rect);
        assert!(rows[0].starts_with("┌Unexpected quota reset - Codex"));
        assert!(rows[0].ends_with("[Esc Back]┐"));
        assert_eq!(
            rows.last().unwrap(),
            &format!("└{}┘", "─".repeat(usize::from(rect.width - 2)))
        );
        assert_eq!(
            app.notifications.details_back.map(|hit| hit.right()),
            Some(rect.right() - 1)
        );
        assert!(
            rows.iter()
                .any(|row| row.contains("Weekly allowance increased"))
        );
        assert!(rows.iter().any(|row| row.contains("Expected reset")));
    }

    #[test]
    fn details_header_shortens_back_then_hides_before_title_truncation() {
        let (_temp, mut app) = details_app(
            Codex,
            Change::Models {
                added: ids(&["example-model"]),
                removed: Models::new(),
            },
            SAMPLE_AT,
        );
        for (width, back, title) in [
            (40, Some("[Esc Back]"), "Model catalog - Codex"),
            (34, Some("[Esc Back]"), "Model catalog - Codex"),
            (33, Some("[Esc]"), "Model catalog - Codex"),
            (29, Some("[Esc]"), "Model catalog - Codex"),
            (28, None, "Model catalog - Codex"),
            (23, None, "Model catalog - Codex"),
            (22, None, "Model catalog - Cod…"),
        ] {
            let buffer = render_details_buffer(&mut app, width, 24);
            let rect = dialog_rect(&buffer);
            assert_eq!(rect.width, width.min(36), "width {width}");
            assert_eq!(rect.x, (width - rect.width) / 2, "width {width}");
            let rows = dialog_rows(&buffer, rect);
            let top = &rows[0];
            assert!(
                top.starts_with(&format!("┌{title}")),
                "width {width}: {top}"
            );
            match back {
                Some(label) => {
                    assert!(top.ends_with(&format!("{label}┐")), "width {width}: {top}");
                    let back_width = display_width(label) as u16;
                    let hit = Rect::new(rect.right() - 1 - back_width, rect.y, back_width, 1);
                    assert_eq!(app.notifications.details_back, Some(hit), "width {width}");
                    let columns: Vec<_> = (hit.x..hit.right()).collect();
                    assert!(columns.contains(&(hit.x + 1)));
                    for x in hit.x..hit.right() {
                        assert_eq!(buffer[(x, hit.y)].fg, app.palette.accent);
                    }
                    let control_text: String = (hit.x..hit.right())
                        .map(|x| buffer[(x, hit.y)].symbol())
                        .collect();
                    assert_eq!(control_text, label);
                }
                None => {
                    assert!(!top.contains("[Esc"), "width {width}: {top}");
                    assert_eq!(app.notifications.details_back, None, "width {width}");
                }
            }
        }
    }

    #[test]
    fn details_width_measures_display_width_clamps_padding_and_resizes() {
        let (_temp, mut app) = details_app(
            Codex,
            Change::Models {
                added: ids(&["模".repeat(20).as_str()]),
                removed: Models::new(),
            },
            SAMPLE_AT,
        );
        let buffer = render_details_buffer(&mut app, 80, 24);
        let rect = dialog_rect(&buffer);
        assert_eq!(rect, Rect::new(14, 10, 51, 4));
        let rows = dialog_rows(&buffer, rect);
        assert_eq!(rows[2].chars().filter(|c| *c == '模').count(), 20);

        let short_id = "a".repeat(30);
        let (_temp, mut app) = details_app(
            Codex,
            Change::Models {
                added: ids(&[short_id.as_str()]),
                removed: Models::new(),
            },
            SAMPLE_AT,
        );
        let padded = render_details_buffer(&mut app, 120, 20);
        let padded_rect = dialog_rect(&padded);
        assert_eq!(padded_rect, Rect::new(39, 8, 41, 4));
        let rows = dialog_rows(&padded, padded_rect);
        assert_eq!(rows[2], format!("│ {:<37} │", format!("Added  {short_id}")));

        let reclaimed = render_details_buffer(&mut app, 39, 12);
        let reclaimed_rect = dialog_rect(&reclaimed);
        assert_eq!(reclaimed_rect, Rect::new(0, 4, 39, 4));
        assert_eq!(
            dialog_rows(&reclaimed, reclaimed_rect)[2],
            format!("│Added  {short_id}│")
        );

        let long_id = "a".repeat(60);
        let (_temp, mut app) = details_app(
            Codex,
            Change::Models {
                added: ids(&[long_id.as_str()]),
                removed: Models::new(),
            },
            SAMPLE_AT,
        );
        let wide = render_details_buffer(&mut app, 120, 20);
        let wide_rect = dialog_rect(&wide);
        assert_eq!(wide_rect, Rect::new(24, 8, 71, 4));
        let rows = dialog_rows(&wide, wide_rect);
        assert_eq!(
            rows[1],
            format!("│ {:<67} │", "Observed 2026-12-22 09:30:00 UTC")
        );
        assert_eq!(rows[2], format!("│ {:<67} │", format!("Added  {long_id}")));

        let resized = render_details_buffer(&mut app, 60, 12);
        let resized_rect = dialog_rect(&resized);
        assert_eq!(resized_rect.x, 0);
        assert_eq!(resized_rect.width, 60);
        let expected_resized_rows: usize = app
            .notifications
            .current
            .as_ref()
            .unwrap()
            .lines(app.palette, None)
            .iter()
            .map(|line| soft_wrap_line(line, 58).len())
            .sum();
        assert_eq!(resized_rect.height, expected_resized_rows as u16 + 2);
        assert!(resized_rect.height > 4, "long line wraps in narrow dialog");
        assert_eq!(app.notifications.details_back.map(|hit| hit.x), Some(49));

        let wrapped = render_details_buffer(&mut app, 30, 20);
        let wrapped_rect = dialog_rect(&wrapped);
        let body = app
            .notifications
            .current
            .as_ref()
            .unwrap()
            .lines(app.palette, None);
        let expected_rows: usize = body
            .iter()
            .map(|line| soft_wrap_line(line, wrapped_rect.width - 2).len())
            .sum();
        assert_eq!(wrapped_rect.width, 30);
        assert_eq!(wrapped_rect.height, expected_rows as u16 + 2);

        let tall = render_details_buffer(&mut app, 120, 40);
        assert_eq!(dialog_rect(&tall), Rect::new(24, 18, 71, 4));
        assert_eq!(tall.area.height, 40);
    }

    #[test]
    fn details_scroll_uses_adaptive_height_without_blank_rows() {
        let added: Models = (0..30).map(|index| format!("model-{index:02}")).collect();
        let (_temp, mut app) = details_app(
            Codex,
            Change::Models {
                added,
                removed: Models::new(),
            },
            SAMPLE_AT,
        );
        let buffer = render_details_buffer(&mut app, 80, 10);
        let rect = dialog_rect(&buffer);
        assert_eq!(rect, Rect::new(22, 0, 36, 10));
        let rows = dialog_rows(&buffer, rect);
        assert!(rows[1].contains("Observed"));
        assert!(rows[8].contains("Added  model-06"));
        assert!(rows[9].starts_with('└'));

        assert!(app.notifications.dialog_key(KeyCode::PageDown));
        let buffer = render_details_buffer(&mut app, 80, 10);
        let rows = dialog_rows(&buffer, rect);
        assert!(rows[1].contains("Added  model-07"));
        assert!(rows[8].contains("Added  model-14"));

        assert!(app.notifications.dialog_key(KeyCode::End));
        let buffer = render_details_buffer(&mut app, 80, 10);
        let rows = dialog_rows(&buffer, rect);
        assert!(rows[1].contains("Added  model-22"));
        assert!(rows[8].contains("Added  model-29"));
        assert!(rows[9].starts_with('└'));
        assert_eq!(app.notifications.details, Some(23));

        assert!(app.notifications.dialog_key(KeyCode::Home));
        let buffer = render_details_buffer(&mut app, 80, 10);
        let rows = dialog_rows(&buffer, rect);
        assert!(rows[1].contains("Observed"));
        assert_eq!(app.notifications.details, Some(0));

        assert!(
            app.notifications
                .mouse(mouse(MouseEventKind::ScrollDown, 0, 0))
        );
        assert_eq!(app.notifications.details, Some(1));
    }

    #[test]
    fn mouse_details_back_control_click_and_resize() {
        let (_temp, mut app) = notification_app(
            Codex,
            Change::Models {
                added: ids(&["example-model"]),
                removed: Models::new(),
            },
            SAMPLE_AT,
        );
        let _ = render_full_buffer(&mut app, 80, 24);
        assert!(app.notifications.deadline().is_some());
        let (details_hit, _) = app.notifications.hits.expect("banner hits");
        app.handle_mouse_event(mouse(
            MouseEventKind::Down(MouseButton::Left),
            details_hit.x + 1,
            details_hit.y,
        ));
        assert!(app.notifications.details_open());
        let _ = render_full_buffer(&mut app, 80, 24);
        assert_eq!(app.notifications.deadline(), None);
        let _ = render_full_buffer(&mut app, 80, 24);
        assert_eq!(app.notifications.deadline(), None);

        let back = app
            .notifications
            .details_back
            .expect("visible back control");
        assert_eq!(back, Rect::new(47, 10, 10, 1));
        app.handle_mouse_event(mouse(
            MouseEventKind::Down(MouseButton::Left),
            back.x + 2,
            back.y,
        ));
        assert!(!app.notifications.details_open());
        assert!(app.notifications.current.is_some());
        let buffer = render_full_buffer(&mut app, 80, 24);
        let text = buffer_rows(&buffer).join("\n");
        assert!(text.contains("Notice - Model catalog - Codex"), "{text}");
        assert!(app.notifications.deadline().is_some());

        // Reopen with the keyboard and resize through compact and hidden controls.
        let (tx, _rx) = mpsc::unbounded_channel();
        let (log_tx, _log_rx) = mpsc::unbounded_channel();
        app.handle_key(
            KeyEvent::new(KeyCode::Char('n'), KeyModifiers::NONE),
            &tx,
            &log_tx,
        )
        .unwrap();
        assert!(app.notifications.details_open());
        let _ = render_details_buffer(&mut app, 80, 24);
        let compact_buffer = render_details_buffer(&mut app, 33, 24);
        let compact_rect = dialog_rect(&compact_buffer);
        assert_eq!(
            app.notifications.details_back,
            Some(Rect::new(27, compact_rect.y, 5, 1))
        );
        assert!(dialog_rows(&compact_buffer, compact_rect)[0].ends_with("[Esc]┐"));

        let hidden_buffer = render_details_buffer(&mut app, 28, 24);
        let hidden_rect = dialog_rect(&hidden_buffer);
        assert_eq!(app.notifications.details_back, None);
        assert!(!dialog_rows(&hidden_buffer, hidden_rect)[0].contains("[Esc"));
        app.handle_mouse_event(mouse(
            MouseEventKind::Down(MouseButton::Left),
            27,
            compact_rect.y,
        ));
        assert!(
            app.notifications.details_open(),
            "stale compact hit must clear"
        );
        app.handle_mouse_event(mouse(MouseEventKind::Down(MouseButton::Left), 1, 1));
        assert!(
            app.notifications.details_open(),
            "click outside control must not close"
        );

        let _ = render_details_buffer(&mut app, 60, 24);
        let resized_back = app
            .notifications
            .details_back
            .expect("full back after resize");
        assert_eq!(resized_back.width, 10);
        app.handle_mouse_event(mouse(
            MouseEventKind::Down(MouseButton::Left),
            back.x + 1,
            resized_back.y,
        ));
        assert!(
            app.notifications.details_open(),
            "old click region must clear"
        );
        app.handle_mouse_event(mouse(
            MouseEventKind::Down(MouseButton::Left),
            resized_back.x + 1,
            resized_back.y,
        ));
        assert!(!app.notifications.details_open());
        let _ = render_full_buffer(&mut app, 60, 24);
        app.handle_key(
            KeyEvent::new(KeyCode::Char('n'), KeyModifiers::NONE),
            &tx,
            &log_tx,
        )
        .unwrap();
        let _ = render_full_buffer(&mut app, 60, 24);
        app.handle_key(
            KeyEvent::new(KeyCode::Char('n'), KeyModifiers::NONE),
            &tx,
            &log_tx,
        )
        .unwrap();
        app.handle_key(
            KeyEvent::new(KeyCode::End, KeyModifiers::NONE),
            &tx,
            &log_tx,
        )
        .unwrap();
        let _ = render_full_buffer(&mut app, 60, 24);
        app.handle_key(
            KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
            &tx,
            &log_tx,
        )
        .unwrap();
        assert!(!app.notifications.details_open());
    }

    #[test]
    fn details_cold_and_warm_rendering_stays_in_memory() {
        let (_temp, mut app) = notification_app(
            Codex,
            Change::Models {
                added: ids(&["example-model"]),
                removed: Models::new(),
            },
            SAMPLE_AT,
        );
        let _guard = crate::tui::guarded_fs::forbid_io();
        let cold_banner = render_to_text(&mut app, 80, 24);
        assert!(cold_banner.contains("Notice - Model catalog - Codex"));
        let warm_banner = render_to_text(&mut app, 80, 24);
        assert_eq!(cold_banner, warm_banner);
        app.notifications.action(KeyCode::Char('n'));
        let cold = render_to_text(&mut app, 80, 24);
        let warm = render_to_text(&mut app, 80, 24);
        assert_eq!(cold, warm);
        assert!(cold.contains("[Esc Back]"));
        let resized = render_to_text(&mut app, 40, 14);
        assert!(resized.contains("[Esc Back]"));
        let scrolled = render_to_text(&mut app, 40, 14);
        assert_eq!(resized, scrolled);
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
    fn saved_catalog_aliases_and_progressive_publications() {
        let (_temp, root) = temp_git_root();
        let mut app = test_app(root.clone());
        let mut catalog = HarnessCatalog::with_static_fallbacks();
        assert!(
            Notifications::load(&root, &catalog, true)
                .state
                .models
                .is_empty()
        );
        let entry = catalog.harnesses.get_mut(&Antigravity).unwrap();
        entry.models.truncate(1);
        entry.models[0].value = "Gemini 4 Neon".into();
        entry.generation = Some(1);
        app.notifications = Notifications::load(&root, &catalog, true);
        assert_eq!(
            app.notifications.state.models[&Antigravity],
            ids(&["Gemini Neon"])
        );
        app.model_catalog_pending = true;
        let m = &mut catalog.harnesses.get_mut(&Antigravity).unwrap().models[0];
        m.value = "Gemini Neon".into();
        m.display = Some("alias".into());
        m.efforts.clear();
        app.observe_catalog(&catalog, &[Antigravity]);
        catalog.harnesses.get_mut(&Antigravity).unwrap().models[0].value = "new".into();
        app.observe_catalog(&catalog, &[Antigravity]);
        assert!(app.notifications.state.pending.is_empty());
        app.notifications.accepted.clear();
        app.observe_catalog(&catalog, &[]);
        assert!(app.notifications.state.pending.is_empty());
        app.observe_catalog(&catalog, &[Antigravity]);
        assert_eq!(app.notifications.state.pending.len(), 1);
    }

    #[test]
    fn opencode_saved_listing_excludes_session_models() {
        use crate::harness_catalog::{parse_opencode_models, save_tui_model_catalog};

        let (_temp, root) = temp_git_root();
        let mut catalog = HarnessCatalog::with_static_fallbacks();
        let mut entry = parse_opencode_models("p/kept\np/removed").unwrap();
        entry.generation = Some(1);
        catalog.harnesses.insert(OpenCode, entry);
        let session = serde_json::from_value(serde_json::json!({
            "provider": OpenCode, "session_id": "s", "cwd": root,
            "config": [{"id":"model","currentValue":"p/session","options":[{"value":"p/session"}]}]
        }))
        .unwrap();
        assert!(catalog.learn_acp_session(&session));
        save_tui_model_catalog(&root, &catalog).unwrap();
        let (mut catalog, warning) = load_tui_model_catalog(&root);
        assert!(warning.is_none());
        assert_eq!(catalog.harnesses[&OpenCode].models.len(), 3);
        let mut app = test_app(root.clone());
        assert_eq!(
            app.notifications.opencode_ids(),
            Some(ids(&["p/kept", "p/removed"]))
        );
        catalog
            .harnesses
            .get_mut(&OpenCode)
            .unwrap()
            .opencode_listed_models
            .clear();
        assert_eq!(
            Notifications::load(&root, &catalog, true).opencode_ids(),
            None
        );

        let mut next = parse_opencode_models("p/kept\np/added").unwrap();
        next.generation = Some(2);
        catalog.harnesses.insert(OpenCode, next);
        app.model_catalog_pending = true;
        app.observe_catalog(&catalog, &[OpenCode]);
        let Change::Models { added, removed } = &app.notifications.state.pending[0].change else {
            panic!()
        };
        assert_eq!(added, &ids(&["p/added"]));
        assert_eq!(removed, &ids(&["p/removed"]));
    }

    #[test]
    fn provider_windows_exclude_stale_disabled_and_changed_workspaces() {
        let (_temp, root) = temp_git_root();
        let mut app = test_app(root);
        let agy = |r: f64| {
            TuiMessage::Refresh(TuiRefreshMessage::AntigravityLimits(Ok(
                serde_json::from_value(serde_json::json!({"quota":{
                "alpha-weekly":{"remaining_fraction":r,"reset_in_seconds":900},
                "beta-monthly":{"remaining_fraction":r,"reset_in_seconds":900},
                "beta-weekly":{"remaining_fraction":r,"disabled":true,"reset_in_seconds":900},
                "alpha-5h":{"remaining_fraction":r,"reset_in_seconds":900}
                }}))
                .unwrap(),
            )))
        };
        app.handle_tui_message(agy(0.3));
        app.handle_tui_message(TuiMessage::Refresh(TuiRefreshMessage::AntigravityLimits(
            Err("offline".into()),
        )));
        app.handle_tui_message(agy(1.0));
        assert!(
            matches!(&app.notifications.state.pending[0].change,Change::Quota(v) if v.len()==2)
        );
        let go = |app: &mut TuiApp, workspace: Option<&str>, percent: i32, stale: bool| {
            let generation = app.opencode_limits.begin_refresh(Instant::now());
            let meter =
                serde_json::json!({"percent":percent,"limited":false,"resetsAt":4102444800000_i64});
            let data = serde_json::json!({"location":{},"data":{"workspace":{"id":workspace},"go":{"rolling":meter,"weekly":meter,"monthly":meter}}});
            let outcome = crate::opencode_limits::parse_usage(&serde_json::to_vec(&data).unwrap());
            if stale {
                app.invalidate_opencode_limits();
            }
            app.handle_tui_message(TuiMessage::Refresh(TuiRefreshMessage::OpenCodeLimits(
                generation,
                Ok(outcome),
            )));
        };
        go(&mut app, Some("first"), 80, false);
        go(&mut app, Some("second"), 0, false);
        go(&mut app, Some("second"), 50, false);
        go(&mut app, Some("second"), 0, true);
        assert_eq!(app.notifications.state.pending.len(), 1);
        // A manual check refreshes the display and Doctor in the same workspace.
        app.invalidate_opencode_limits();
        app.handle_tui_message(TuiMessage::DoctorFinished(onboarding_doctor_report(
            OpenCode, true,
        )));
        go(&mut app, Some("second"), 0, false);
        assert!(
            matches!(&app.notifications.state.pending[1].change,Change::Quota(v) if v.len()==2)
        );
        for (error, stale, refill) in [
            ("offline", false, true),
            (crate::opencode_limits::AUTH_FAILURE, true, true),
            (crate::opencode_limits::AUTH_FAILURE, false, false),
        ] {
            let before = app.notifications.state.pending.len();
            go(&mut app, Some("second"), 50, false);
            let generation = app.opencode_limits.begin_refresh(Instant::now());
            if stale {
                app.invalidate_opencode_limits();
            }
            app.handle_tui_message(TuiMessage::Refresh(TuiRefreshMessage::OpenCodeLimits(
                generation,
                Err(error.into()),
            )));
            go(&mut app, None, 0, false);
            assert_eq!(
                app.notifications.state.pending.len(),
                before + usize::from(refill)
            );
        }
    }

    #[test]
    fn codex_startup_refill_waits_for_auth_in_either_order() {
        let (_temp, root) = temp_git_root();
        for limits_first in [true, false] {
            for (mode, expected) in [("ChatGPT", 1), ("API key", 0)] {
                let mut app = test_app(root.clone());
                app.observe_codex_auth("ChatGPT");
                let reset = Some(1_700_604_800);
                app.observe_quota(Codex, 1_699_999_999, [("Weekly".into(), 20., reset)]);
                let mut report = onboarding_doctor_report(Codex, true);
                report.harnesses[0].auth = format!("signed in ({mode})");
                let limits = TuiMessage::Refresh(TuiRefreshMessage::HarnessLimits(
                    app.harness_limits_generation,
                    HarnessLimitsRefresh {
                        entries: Some(vec![codex_available_limit_entry(0., 0., None, reset)]),
                        warning: None,
                    },
                ));
                let doctor = TuiMessage::DoctorFinished(report);
                let (first, second) = if limits_first {
                    (limits, doctor)
                } else {
                    (doctor, limits)
                };
                app.handle_tui_message(first);
                assert!(app.notifications.state.pending.is_empty());
                app.handle_tui_message(second);
                assert_eq!(app.notifications.state.pending.len(), expected);
                assert_eq!(
                    app.notifications.state.limits[&Codex]["Weekly"].remaining,
                    100.
                );
            }
        }
    }

    #[test]
    fn unreadable_notification_state_is_preserved_after_observations_and_drain() {
        let (_temp, root) = temp_git_root();
        fs::create_dir_all(forgra_root(&root)).unwrap();
        for original in [
            "{invalid",
            r#"{"version":2,"models":{},"limits":{},"pending":[],"future":true}"#,
        ] {
            fs::write(path(&root), original).unwrap();
            let mut app = test_app(root.clone());
            assert!(app.notifications.warning.is_some());
            app.writer = Some(WorkspaceWriter::start(root.clone()));
            app.observe_quota(Codex, 1, [("Weekly".into(), 20., Some(1000))]);
            app.model_catalog_pending = true;
            app.observe_catalog(&HarnessCatalog::with_static_fallbacks(), &[Codex]);
            app.flush_workspace_writer().unwrap();
            assert_eq!(fs::read_to_string(path(&root)).unwrap(), original);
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

    #[test]
    fn writer_restart_banked_reset_and_failure() {
        let (_temp, root) = temp_git_root();
        let read = |app: &mut TuiApp, at, r| {
            app.observe_quota(Codex, at, [("Weekly".into(), r, Some(1000))])
        };
        let mut app = test_app(root.clone());
        app.writer = Some(WorkspaceWriter::start(root.clone()));
        read(&mut app, 1, 15.);
        read(&mut app, 2, 20.);
        app.flush_workspace_writer().unwrap();
        drop(app);
        let mut app = test_app(root.clone());
        app.writer = Some(WorkspaceWriter::start(root.clone()));
        read(&mut app, 3, 100.);
        assert_eq!(app.notifications.state.pending.len(), 1);
        read(&mut app, 4, 20.);
        app.handle_tui_message(TuiMessage::Refresh(TuiRefreshMessage::BankedResetOutcome {
            message: String::new(),
            applied: true,
        }));
        read(&mut app, 5, 100.);
        app.flush_workspace_writer().unwrap();
        let loaded = Notifications::load(&root, &app.model_catalog, true);
        assert_eq!(loaded.state.pending.len(), 1);
        assert_eq!(loaded.state.pending[0].at, 3);
        let invalid = root.join("invalid");
        fs::write(&invalid, "file").unwrap();
        app.writer = Some(WorkspaceWriter::start(invalid));
        app.save_notices();
        assert!(app.flush_workspace_writer().is_err());
    }

    #[test]
    fn hidden_dashboard_details_dismiss_and_typing_without_io() {
        let (_temp, root) = temp_git_root();
        let mut app = test_app(root.clone());
        app.writer = Some(WorkspaceWriter::start(root.clone()));
        clear_startup_tab(&mut app);
        app.side_panel_visible = false;
        app.open_core_tab(MainView::Doctor);
        app.notifications.state.models(Codex, ids(&["old"]), 1);
        app.notifications
            .state
            .models(Codex, (0..100).map(|i| format!("model-{i}")).collect(), 2);
        let (tx, _) = mpsc::unbounded_channel();
        let (logs, _) = mpsc::unbounded_channel();
        let key = |app: &mut TuiApp, code| {
            app.handle_key(KeyEvent::new(code, KeyModifiers::NONE), &tx, &logs)
                .unwrap();
        };
        render_to_text(&mut app, 100, 30);
        assert_eq!(app.notifications.deadline(), None);
        app.open_core_tab(MainView::Dashboard);
        app.focus_pane = FocusPane::Main;
        {
            let _guard = crate::tui::guarded_fs::forbid_io();
            for _ in 0..2 {
                assert!(render_to_text(&mut app, 100, 30).contains("[n Details]"));
            }
            key(&mut app, KeyCode::Char('n'));
            assert!(render_to_text(&mut app, 55, 24).contains("Esc Back"));
            assert_eq!(app.notifications.deadline(), None);
            key(&mut app, KeyCode::End);
            assert!(render_to_text(&mut app, 55, 24).contains("Removed"));
            key(&mut app, KeyCode::Esc);
            assert!(render_to_text(&mut app, 42, 24).contains("Close"));
            app.focus_pane = FocusPane::Composer;
            for c in ['n', 'x'] {
                key(&mut app, KeyCode::Char(c));
            }
            assert!(app.notifications.current.is_some());
            app.focus_pane = FocusPane::Main;
            key(&mut app, KeyCode::Char('x'));
            assert!(app.notifications.current.is_none());
        }
        app.flush_workspace_writer().unwrap();
        assert!(
            Notifications::load(&root, &app.model_catalog, true)
                .state
                .pending
                .is_empty()
        );
    }
}
