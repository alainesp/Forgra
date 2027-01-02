use super::*;
use crate::acp::live_usage::{InvocationKey, LiveUsage};
use crate::task_delivery::{DeliveryChannel, task_delivery_status_ready};
use crate::tui::queue_status::queue_blocker_warning;

pub(super) mod empty_state;

const DASHBOARD_CARD_BORDER_HEIGHT: u16 = 2;
const DASHBOARD_CARD_STATIC_LINES: usize = 4;
const DASHBOARD_CARD_GAP: u16 = 2;
const DASHBOARD_GRID_HORIZONTAL_INSET: u16 = 1;
const DASHBOARD_CARD_HORIZONTAL_PADDING: u16 = 2;
const DASHBOARD_CARD_MAX_WIDTH: u16 = 120;
const DASHBOARD_CARD_MIN_WIDTH: u16 = 28;
const DASHBOARD_CARD_MAX_STEP_LINES: usize = 6;
const DASHBOARD_SECTION_HEADING_HEIGHT: u16 = 1;
const DASHBOARD_INLINE_PROGRESS_GAP: u16 = 1;
const DASHBOARD_INLINE_PROGRESS_MIN_SIDE_WIDTH: u16 = 32;
const DASHBOARD_INLINE_PROGRESS_MAX_WIDTH: u16 = 80;
const DASHBOARD_INLINE_PROGRESS_HEIGHT_CAP: u16 = 14;
const DASHBOARD_ACTIVE_TASK_IDLE_VISIBLE_AFTER_SECS: u64 = 60;
const DASHBOARD_ACTIVE_TASK_IDLE_WARNING_SECS: u64 = 180;
const DASHBOARD_ACTIVE_TASK_IDLE_ERROR_SECS: u64 = 300;
const STEP_LABEL_CAP: usize = 12;
const DASHBOARD_REWORK_GROUP: usize = usize::MAX - 1;
const DASHBOARD_REWORK_GROUP_RANGE_FLAG: usize = 1usize << (usize::BITS - 1);
const DASHBOARD_REWORK_GROUP_RANGE_BITS: u32 = usize::BITS / 2 - 1;
const DASHBOARD_REWORK_GROUP_RANGE_MASK: usize = (1usize << DASHBOARD_REWORK_GROUP_RANGE_BITS) - 1;

#[derive(Debug, Clone)]
pub(in crate::tui) struct DashboardCard {
    pub(in crate::tui) selection: TaskCardSelection,
    section: DashboardCardSection,
    name: String,
    subtask_badge: Option<String>,
    subtask_badge_task_id: Option<Uuid>,
    pub(in crate::tui) status: String,
    status_color: Option<Color>,
    labels: Vec<String>,
    label_colors: BTreeMap<String, String>,
    queue_presentation: Option<TaskDeliveryQueuePresentation>,
    git_queue_index: Option<usize>,
    task_id: Option<Uuid>,
    action_selection: TaskCardSelection,
    queued_active_fallback: bool,
    aggregate_metadata: DashboardAggregateMetadata,
    starting: bool,
    running: bool,
    waiting_for_user: bool,
    done: bool,
    actions: Vec<DashboardCardAction>,
    steps: Vec<DashboardStepSummary>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum DashboardCardSection {
    Queued,
    Active,
    Git,
    Favorite,
    Done,
}

impl DashboardCardSection {
    fn heading_label(self) -> &'static str {
        match self {
            Self::Queued => "Queued",
            Self::Active => "Active",
            Self::Git => "Git",
            Self::Favorite => "Favorite",
            Self::Done => "Done",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DashboardTaskFeed {
    Dashboard,
    Archived,
}

impl DashboardTaskFeed {
    fn from_scope(scope: TaskDetailHitScope) -> Option<Self> {
        match scope {
            TaskDetailHitScope::Dashboard => Some(Self::Dashboard),
            TaskDetailHitScope::ArchivedTasks => Some(Self::Archived),
            TaskDetailHitScope::Tab => None,
        }
    }

    fn cache(self, cache: &DashboardFrameCache) -> &Option<Arc<[DashboardCard]>> {
        match self {
            Self::Dashboard => &cache.dashboard_cards,
            Self::Archived => &cache.archived_task_cards,
        }
    }

    fn cache_mut(self, cache: &mut DashboardFrameCache) -> &mut Option<Arc<[DashboardCard]>> {
        match self {
            Self::Dashboard => &mut cache.dashboard_cards,
            Self::Archived => &mut cache.archived_task_cards,
        }
    }

    fn visible(self, app: &TuiApp, run: &RecentTask, now: OffsetDateTime) -> bool {
        match self {
            Self::Dashboard => app.dashboard_task_visible(run, now, app.dashboard_max_age_hours),
            Self::Archived => app.dashboard_task_archived(run, now, app.dashboard_max_age_hours),
        }
    }

    fn done(self, app: &TuiApp, snapshot: DashboardRecentCardSnapshot<'_>) -> bool {
        if snapshot.basis.metadata.id != snapshot.parent.metadata.id {
            return false;
        }
        match self {
            Self::Dashboard => app.dashboard_recent_task_done(snapshot.parent),
            Self::Archived => dashboard_task_done(snapshot.parent.metadata.status),
        }
    }

    fn regular_card_cap(self) -> Option<usize> {
        match self {
            Self::Dashboard => Some(24),
            Self::Archived => None,
        }
    }

    fn hides_resume(
        self,
        visible_user_question_owner: Option<TaskCardSelection>,
        selection: TaskCardSelection,
    ) -> bool {
        matches!(self, Self::Dashboard) && visible_user_question_owner == Some(selection)
    }

    fn resume_action_available(self, app: &TuiApp, run: &RecentTask, hide_resume: bool) -> bool {
        match self {
            Self::Dashboard => !hide_resume && app.dashboard_task_card_resume_action_available(run),
            Self::Archived => app.archived_resume_available(run),
        }
    }
}

/// Identifies the in-memory progress behind a card's progress readings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(in crate::tui) enum DashboardProgressSource {
    ActiveTask(TaskKey),
    ChatSession(Uuid),
}

#[derive(Debug, Clone)]
struct DashboardAggregateMetadata {
    context: Option<crate::agent_progress::Context>,
    agents: usize,
    checklist: Option<String>,
    progress_source: Option<DashboardProgressSource>,
    compactions: u64,
    parts: Vec<DashboardAggregateMetadataPart>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct DashboardAggregateMetadataPart {
    text: String,
    tone: DashboardAggregateMetadataTone,
    retry: Option<DashboardRetry>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct DashboardRetry {
    icon: &'static str,
    duration: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DashboardAggregateMetadataTone {
    Muted,
    Warning,
    Error,
}

#[derive(Debug, Clone)]
struct DashboardStyledTextSegment {
    text: String,
    style: Style,
}

#[derive(Debug, Clone, Default)]
pub(in crate::tui) struct DashboardFrameCache {
    key: Option<DashboardFrameCacheKey>,
    dashboard_cards: Option<Arc<[DashboardCard]>>,
    archived_task_cards: Option<Arc<[DashboardCard]>>,
    dashboard_layout: Option<(Rect, Arc<DashboardGridLayout>)>,
    archived_task_layout: Option<(Rect, Arc<DashboardGridLayout>)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct DashboardFrameCacheKey {
    pricing_period: PricingPeriod,
    task_generation: u64,
    queue_generation: u64,
    runtime_signature: u64,
    width: u16,
    icon_mode: IconMode,
    dashboard_tasks_mode: DashboardTasksMode,
    palette: ThemePalette,
}

impl DashboardFrameCache {
    pub(in crate::tui) fn clear(&mut self) {
        self.key = None;
        self.dashboard_cards = None;
        self.archived_task_cards = None;
        self.dashboard_layout = None;
        self.archived_task_layout = None;
    }

    fn prepare(&mut self, key: DashboardFrameCacheKey) {
        if self.key != Some(key) {
            self.clear();
            self.key = Some(key);
        }
    }
}

struct DashboardTaskIndexes<'a> {
    recent_by_id: BTreeMap<Uuid, &'a RecentTask>,
    active_task_ids: BTreeSet<Uuid>,
    active_by_task_id: BTreeMap<Uuid, (TaskKey, &'a ActiveTask)>,
}

impl<'a> DashboardTaskIndexes<'a> {
    fn new(app: &'a TuiApp) -> Self {
        let recent_by_id = app
            .recent_tasks
            .iter()
            .map(|run| (run.metadata.id, run))
            .collect();
        let active_by_task_id = app
            .active_tasks
            .iter()
            .filter_map(|(task_key, active)| {
                active.task_id.map(|task_id| (task_id, (*task_key, active)))
            })
            .collect::<BTreeMap<_, _>>();
        let active_task_ids = active_by_task_id.keys().copied().collect();
        Self {
            recent_by_id,
            active_task_ids,
            active_by_task_id,
        }
    }

    fn recent(&self, task_id: Uuid) -> Option<&'a RecentTask> {
        self.recent_by_id.get(&task_id).copied()
    }

    fn active_for_run(&self, task_id: Uuid) -> Option<(TaskKey, &'a ActiveTask)> {
        self.active_by_task_id.get(&task_id).copied()
    }

    fn active_selection_for_run(&self, task_id: Uuid) -> Option<TaskCardSelection> {
        self.active_for_run(task_id)
            .map(|(task_key, _)| TaskCardSelection::Active(task_key))
    }
}

#[derive(Debug, Clone, Copy)]
struct DashboardRecentCardSnapshot<'a> {
    parent: &'a RecentTask,
    display: &'a RecentTask,
    basis: &'a RecentTask,
    action_selection: TaskCardSelection,
    action_run: &'a RecentTask,
}

impl<'a> DashboardRecentCardSnapshot<'a> {
    fn new(parent: &'a RecentTask, indexes: &DashboardTaskIndexes<'a>) -> Self {
        let mut display = parent;
        if (matches!(parent.metadata.kind, TaskKind::SubtaskGroup { .. })
            || parent.metadata.plan_group().is_some_and(|g| {
                g.phase == crate::artifacts::GroupPhase::Executing && g.pause.is_none()
            }))
            && let Some(subtasks) = parent.metadata.subtasks.as_ref()
        {
            for child in &subtasks.children {
                let Some(child_run) = indexes.recent(child.task_id) else {
                    continue;
                };
                display = child_run;
                if child_run.metadata.status != TaskStatus::Completed
                    || indexes.active_for_run(child_run.metadata.id).is_some()
                {
                    break;
                }
            }
        }

        let basis = if display.metadata.id != parent.metadata.id
            && (display.metadata.status != TaskStatus::Completed
                || indexes.active_for_run(display.metadata.id).is_some())
        {
            display
        } else {
            parent
        };

        let action_selection = if display.metadata.id == parent.metadata.id {
            TaskCardSelection::Recent(parent.metadata.id)
        } else {
            let active_selection = indexes.active_selection_for_run(display.metadata.id);
            if display.metadata.status == TaskStatus::Completed && active_selection.is_none() {
                TaskCardSelection::Recent(parent.metadata.id)
            } else {
                active_selection.unwrap_or(TaskCardSelection::Recent(display.metadata.id))
            }
        };
        let action_run = if action_selection == TaskCardSelection::Recent(parent.metadata.id) {
            parent
        } else {
            display
        };

        Self {
            parent,
            display,
            basis,
            action_selection,
            action_run,
        }
    }

    fn sort_key(self) -> DashboardTaskSortKey {
        dashboard_parent_card_sort_key(self.parent, self.basis)
    }
}

#[derive(Debug, Clone)]
struct DashboardCardEntry {
    sort_key: DashboardTaskSortKey,
    done_sort_key: DashboardDoneSortKey,
    card: DashboardCard,
}

impl DashboardCardEntry {
    fn new(
        sort_key: DashboardTaskSortKey,
        finish_time: OffsetDateTime,
        card: DashboardCard,
    ) -> Self {
        let done_sort_key = DashboardDoneSortKey::new(finish_time, sort_key);
        Self {
            sort_key,
            done_sort_key,
            card,
        }
    }

    fn with_done_tie_key(
        sort_key: DashboardTaskSortKey,
        tie_key: DashboardTaskSortKey,
        finish_time: OffsetDateTime,
        card: DashboardCard,
    ) -> Self {
        let done_sort_key = DashboardDoneSortKey::new(finish_time, tie_key);
        Self {
            sort_key,
            done_sort_key,
            card,
        }
    }
}

impl DashboardAggregateMetadata {
    fn from_parts(parts: Vec<DashboardAggregateMetadataPart>) -> Self {
        Self {
            parts,
            context: None,
            agents: 0,
            checklist: None,
            progress_source: None,
            compactions: 0,
        }
    }

    fn with_progress(
        mut self,
        progress: Option<(DashboardProgressSource, &crate::agent_progress::Progress)>,
    ) -> Self {
        if let Some((source, progress)) = progress {
            self.context = progress.context;
            self.checklist = progress.count_label();
            self.agents = progress.agents.len();
            self.progress_source = Some(source);
        }
        self
    }

    #[cfg(test)]
    fn text(&self) -> String {
        self.parts
            .iter()
            .map(|part| part.text.as_str())
            .collect::<Vec<_>>()
            .join("  ")
    }

    fn display_width(&self) -> usize {
        self.parts
            .iter()
            .map(|part| display_width(&part.text))
            .sum::<usize>()
            .saturating_add(self.parts.len().saturating_sub(1) * 2)
    }

    fn styled_segments(
        &self,
        metadata_style: Style,
        palette: ThemePalette,
    ) -> Vec<DashboardStyledTextSegment> {
        let mut segments = Vec::new();
        for (index, part) in self.parts.iter().enumerate() {
            if index > 0 {
                segments.push(DashboardStyledTextSegment::new("  ", metadata_style));
            }
            segments.push(DashboardStyledTextSegment::new(
                part.text.clone(),
                part.tone.style(metadata_style, palette),
            ));
        }
        segments
    }
}

impl DashboardAggregateMetadataPart {
    fn muted(text: impl Into<String>) -> Self {
        Self::with_tone(text, DashboardAggregateMetadataTone::Muted)
    }

    fn with_tone(text: impl Into<String>, tone: DashboardAggregateMetadataTone) -> Self {
        Self {
            text: sanitize_plain_text(&text.into()),
            tone,
            retry: None,
        }
    }

    fn rate_limit(mode: IconMode, seconds: u64) -> Self {
        let icon = retry_step_icon(mode);
        let duration = compact_duration(seconds);
        Self {
            text: format!("{icon} Rate limited · {duration}"),
            tone: DashboardAggregateMetadataTone::Warning,
            retry: Some(DashboardRetry { icon, duration }),
        }
    }
}

impl DashboardAggregateMetadataTone {
    fn style(self, metadata_style: Style, palette: ThemePalette) -> Style {
        match self {
            Self::Muted => metadata_style,
            Self::Warning => metadata_style.fg(palette.warning),
            Self::Error => metadata_style.fg(palette.error),
        }
    }
}

impl DashboardStyledTextSegment {
    fn new(text: impl Into<String>, style: Style) -> Self {
        Self {
            text: sanitize_plain_text(&text.into()),
            style,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct DashboardStepSelection {
    id: String,
    historical_replan: bool,
}

// All step hits on a card share the displayed task and visible step order.
#[derive(Debug, Clone)]
pub(super) struct DashboardCardStepTargets {
    scope: TaskDetailHitScope,
    selection: TaskCardSelection,
    task_id: Uuid,
    steps: Vec<DashboardStepSelection>,
    rework_groups: Vec<DashboardStepReworkGroup>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct DashboardStepReworkGroup {
    target: usize,
    range: std::ops::Range<usize>,
}

#[derive(Debug, Clone)]
struct DashboardStepSummary {
    // Interactive turns open their session and have no workflow step.
    selection: Option<DashboardStepSelection>,
    state: DashboardStepState,
    label: String,
    timer: Option<String>,
    cost: Option<String>,
    rework: Option<DashboardReworkRound>,
}

#[derive(Debug, Clone, Copy)]
struct DashboardReworkRound {
    elapsed_ms: u64,
    cost: DashboardCostSummary,
    trigger: crate::artifacts::ReworkTrigger,
}

#[derive(Debug, Clone, Copy)]
struct DashboardStepState {
    task_status: TaskStatus,
    step_status: crate::artifacts::StepStatus,
    attempts: u32,
}

#[derive(Debug, Clone)]
struct DashboardStepToken {
    step_index: usize,
    symbol: String,
    label: String,
    timer: Option<String>,
    cost: Option<String>,
    style: Style,
    rework_group: Option<std::ops::Range<usize>>,
}

impl DashboardStepToken {
    fn is_real_step(&self) -> bool {
        self.step_index != usize::MAX && self.label != "..."
    }
}

#[derive(Debug, Clone)]
struct DashboardVisibleCardRenderParts {
    lines: Vec<Line<'static>>,
    title_favorite: Option<DashboardTitleFavoriteRenderPart>,
    subtask_badge: Option<DashboardSubtaskBadgeRenderPart>,
    action_segments: Vec<DashboardActionSegment>,
    step_rows: Option<Vec<Vec<DashboardStepToken>>>,
}

#[derive(Debug, Clone)]
struct DashboardTitleFavoriteRenderPart {
    icon: &'static str,
    style: Style,
    x_offset: usize,
    width: usize,
    action: DashboardCardAction,
}

#[derive(Debug, Clone, Copy)]
struct DashboardSubtaskBadgeRenderPart {
    x_offset: usize,
    width: usize,
}

#[derive(Debug, Clone)]
pub(in crate::tui) struct DashboardSubtaskDetails {
    pub(in crate::tui) completed: usize,
    pub(in crate::tui) total: usize,
    pub(in crate::tui) rows: Vec<DashboardSubtaskDetailRow>,
}

#[derive(Debug, Clone)]
pub(in crate::tui) struct DashboardSubtaskDetailRow {
    pub(in crate::tui) task_id: Uuid,
    pub(in crate::tui) index: usize,
    pub(in crate::tui) title: String,
    pub(in crate::tui) status: String,
    pub(in crate::tui) status_color: Option<Color>,
    pub(in crate::tui) cost: String,
    pub(in crate::tui) elapsed: String,
    pub(in crate::tui) completed: bool,
    pub(in crate::tui) started: bool,
    pub(in crate::tui) available: bool,
}

impl DashboardSubtaskDetails {
    pub(in crate::tui) fn row(&self, task_id: Uuid) -> Option<&DashboardSubtaskDetailRow> {
        self.rows.iter().find(|row| row.task_id == task_id)
    }

    pub(in crate::tui) fn fallback_highlight(&self) -> Option<Uuid> {
        self.rows
            .iter()
            .find(|row| !row.completed)
            .or_else(|| self.rows.last())
            .map(|row| row.task_id)
    }
}

#[derive(Debug, Clone)]
struct DashboardInlineProgressSpec {
    source: DashboardProgressSource,
    preferred_width: u16,
    progress: crate::agent_progress::Progress,
    expanded: BTreeSet<String>,
}

#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DashboardInlineProgressOrientation {
    Right,
    Below,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct DashboardInlineProgressPlacement {
    source: DashboardProgressSource,
    #[cfg(test)]
    orientation: DashboardInlineProgressOrientation,
    x_offset: u16,
    y_offset_in_row: u16,
    width: u16,
    height: u16,
}

fn centered_pair_offset(outer: u16, inner: u16) -> u16 {
    (outer / 2).saturating_sub(inner / 2)
}

#[derive(Debug, Clone)]
struct DashboardGridLayout {
    card_widths: Vec<u16>,
    card_heights: Vec<u16>,
    card_rows: Vec<usize>,
    card_x_offsets: Vec<u16>,
    card_y_offsets: Vec<u16>,
    inline_progress: Vec<Option<DashboardInlineProgressPlacement>>,
    row_heights: Vec<u16>,
    row_y_offsets: Vec<usize>,
    max_columns: usize,
    heading_rows: Vec<DashboardGridHeadingRow>,
}

#[derive(Debug, Clone, Copy)]
struct DashboardGridHeadingRow {
    section: DashboardCardSection,
    row: usize,
}

impl DashboardGridLayout {
    fn new(
        area: Rect,
        cards: &[DashboardCard],
        icon_mode: IconMode,
        palette: ThemePalette,
        group_sections: bool,
        inline_specs: &[Option<DashboardInlineProgressSpec>],
    ) -> Self {
        if area.width == 0 || cards.is_empty() {
            return Self {
                card_widths: vec![0; cards.len()],
                card_heights: vec![0; cards.len()],
                card_rows: vec![0; cards.len()],
                card_x_offsets: vec![0; cards.len()],
                card_y_offsets: vec![0; cards.len()],
                inline_progress: vec![None; cards.len()],
                row_heights: Vec::new(),
                row_y_offsets: vec![0],
                max_columns: 1,
                heading_rows: Vec::new(),
            };
        }
        let headings = dashboard_section_headings_before_cards(cards, group_sections);
        let card_widths = cards
            .iter()
            .map(|card| dashboard_card_outer_width(card, area.width, icon_mode))
            .collect::<Vec<_>>();
        let card_heights = cards
            .iter()
            .zip(card_widths.iter())
            .map(|(card, width)| dashboard_card_outer_height(card, *width, icon_mode))
            .collect::<Vec<_>>();
        let mut card_rows = Vec::with_capacity(cards.len());
        let mut card_x_offsets = Vec::with_capacity(cards.len());
        let mut card_y_offsets = Vec::with_capacity(cards.len());
        let mut inline_progress = vec![None; cards.len()];
        let mut row_heights = Vec::new();
        let mut row = 0_usize;
        let mut row_width = 0_u16;
        let mut row_height = 0_u16;
        let mut row_count = 0_usize;
        let mut max_columns = 1_usize;
        let mut heading_rows = Vec::new();
        for (index, width) in card_widths.iter().enumerate() {
            if let Some(section) = headings[index] {
                if row_count > 0 {
                    max_columns = max_columns.max(row_count);
                    row_heights.push(row_height.max(1));
                    row = row.saturating_add(1);
                    row_width = 0;
                    row_height = 0;
                    row_count = 0;
                }
                heading_rows.push(DashboardGridHeadingRow { section, row });
                row_heights.push(DASHBOARD_SECTION_HEADING_HEIGHT);
                row = row.saturating_add(1);
            }
            let card_height = card_heights[index];
            let mut card_x_in_item = 0_u16;
            let mut card_y_in_row = 0_u16;
            let mut item_width = *width;
            let mut item_height = card_height;
            if let Some(spec) = inline_specs.get(index).and_then(Option::as_ref)
                && *width > 0
            {
                let preferred_width = spec.preferred_width;
                let remaining_side = area
                    .width
                    .saturating_sub(*width)
                    .saturating_sub(DASHBOARD_INLINE_PROGRESS_GAP);
                let min_side =
                    DASHBOARD_INLINE_PROGRESS_MIN_SIDE_WIDTH.min(preferred_width.max(24));
                if remaining_side >= min_side && remaining_side >= 24 {
                    let inline_width = preferred_width
                        .min(DASHBOARD_INLINE_PROGRESS_MAX_WIDTH)
                        .min(remaining_side);
                    let max_viewport_height = area.height.max(3);
                    let max_inline_height = card_height
                        .max(DASHBOARD_INLINE_PROGRESS_HEIGHT_CAP)
                        .min(max_viewport_height);
                    let measured = spec.progress.inline_content_height(
                        inline_width,
                        icon_mode,
                        palette,
                        &spec.expanded,
                    );
                    let inline_height = measured.clamp(3, max_inline_height);
                    let visible_card_height = card_height.min(max_viewport_height);
                    let panel_y_in_row = if inline_height <= visible_card_height {
                        centered_pair_offset(visible_card_height, inline_height)
                    } else {
                        card_y_in_row = centered_pair_offset(inline_height, card_height);
                        0
                    };
                    inline_progress[index] = Some(DashboardInlineProgressPlacement {
                        source: spec.source,
                        #[cfg(test)]
                        orientation: DashboardInlineProgressOrientation::Right,
                        x_offset: width.saturating_add(DASHBOARD_INLINE_PROGRESS_GAP),
                        y_offset_in_row: panel_y_in_row,
                        width: inline_width,
                        height: inline_height,
                    });
                    item_width = width
                        .saturating_add(DASHBOARD_INLINE_PROGRESS_GAP)
                        .saturating_add(inline_width);
                    item_height = card_height.max(inline_height);
                } else {
                    let inline_width = preferred_width
                        .min(DASHBOARD_CARD_MAX_WIDTH)
                        .min(area.width);
                    let available_below = area
                        .height
                        .saturating_sub(card_height)
                        .saturating_sub(DASHBOARD_INLINE_PROGRESS_GAP);
                    if available_below >= 3 {
                        let max_inline_height = card_height
                            .max(DASHBOARD_INLINE_PROGRESS_HEIGHT_CAP)
                            .min(available_below);
                        let measured = spec.progress.inline_content_height(
                            inline_width,
                            icon_mode,
                            palette,
                            &spec.expanded,
                        );
                        let inline_height = measured.clamp(3, max_inline_height);
                        let panel_x_in_item = if inline_width <= *width {
                            centered_pair_offset(*width, inline_width)
                        } else {
                            card_x_in_item = centered_pair_offset(inline_width, *width);
                            0
                        };
                        inline_progress[index] = Some(DashboardInlineProgressPlacement {
                            source: spec.source,
                            #[cfg(test)]
                            orientation: DashboardInlineProgressOrientation::Below,
                            x_offset: panel_x_in_item,
                            y_offset_in_row: card_height
                                .saturating_add(DASHBOARD_INLINE_PROGRESS_GAP),
                            width: inline_width,
                            height: inline_height,
                        });
                        item_width = (*width).max(inline_width);
                        item_height = card_height
                            .saturating_add(DASHBOARD_INLINE_PROGRESS_GAP)
                            .saturating_add(inline_height);
                    }
                }
            }
            let next_width = if row_count == 0 {
                item_width
            } else {
                row_width
                    .saturating_add(DASHBOARD_CARD_GAP)
                    .saturating_add(item_width)
            };
            if row_count > 0 && next_width > area.width {
                max_columns = max_columns.max(row_count);
                row_heights.push(row_height.max(1));
                row = row.saturating_add(1);
                row_width = 0;
                row_height = 0;
                row_count = 0;
            }
            let item_x = if row_count == 0 {
                0
            } else {
                row_width.saturating_add(DASHBOARD_CARD_GAP)
            };
            card_rows.push(row);
            card_x_offsets.push(item_x.saturating_add(card_x_in_item));
            card_y_offsets.push(card_y_in_row);
            if let Some(placement) = inline_progress[index].as_mut() {
                placement.x_offset = item_x.saturating_add(placement.x_offset);
            }
            row_width = item_x.saturating_add(item_width);
            row_height = row_height.max(item_height);
            row_count = row_count.saturating_add(1);
        }
        max_columns = max_columns.max(row_count).max(1);
        if row_count > 0 {
            row_heights.push(row_height.max(1));
        }
        let row_y_offsets = dashboard_row_y_offsets(&row_heights);
        Self {
            card_widths,
            card_heights,
            card_rows,
            card_x_offsets,
            card_y_offsets,
            inline_progress,
            row_heights,
            row_y_offsets,
            max_columns,
            heading_rows,
        }
    }

    fn visible_cards(&self, cards: &[DashboardCard], start_row: usize, area_height: u16) -> usize {
        let visible_rows = self.visible_rows_from_viewport(cards, start_row, area_height);
        self.card_rows
            .iter()
            .filter(|row| **row >= start_row && **row < start_row.saturating_add(visible_rows))
            .count()
            .max(1)
    }

    fn visible_rows_from(&self, start_row: usize, area_height: u16) -> usize {
        visible_dashboard_rows(&self.row_heights, start_row, area_height)
    }

    fn visible_card_indices(&self, start_row: usize, area_height: u16) -> Vec<usize> {
        self.card_rows
            .iter()
            .enumerate()
            .filter_map(|(index, row)| {
                if *row < start_row {
                    return None;
                }
                self.row_y_offset(start_row, *row)
                    .filter(|offset| *offset < area_height)
                    .map(|_| index)
            })
            .collect()
    }

    fn visible_rows_from_viewport(
        &self,
        cards: &[DashboardCard],
        start_row: usize,
        area_height: u16,
    ) -> usize {
        self.visible_rows_from(
            start_row,
            self.viewport_content_height(cards, start_row, area_height),
        )
    }

    fn viewport_content_height(
        &self,
        cards: &[DashboardCard],
        start_row: usize,
        area_height: u16,
    ) -> u16 {
        if self
            .sticky_heading_section(cards, start_row, area_height)
            .is_some()
        {
            area_height.saturating_sub(DASHBOARD_SECTION_HEADING_HEIGHT)
        } else {
            area_height
        }
    }

    fn sticky_heading_section(
        &self,
        cards: &[DashboardCard],
        start_row: usize,
        area_height: u16,
    ) -> Option<DashboardCardSection> {
        if self.heading_rows.is_empty() || area_height <= DASHBOARD_SECTION_HEADING_HEIGHT {
            return None;
        }
        let content_height = area_height.saturating_sub(DASHBOARD_SECTION_HEADING_HEIGHT);
        let visible_rows = self.visible_rows_from(start_row, content_height);
        let end_row = start_row.saturating_add(visible_rows);
        let (card_index, _) = self
            .card_rows
            .iter()
            .enumerate()
            .filter(|(_, row)| **row >= start_row && **row < end_row)
            .min_by_key(|(index, row)| (**row, *index))?;
        let section = cards.get(card_index)?.section;
        let heading_row = self
            .heading_rows
            .iter()
            .find(|heading| heading.section == section)?
            .row;
        (heading_row < start_row).then_some(section)
    }

    fn card_centers(&self) -> Vec<u16> {
        self.card_x_offsets
            .iter()
            .zip(self.card_widths.iter())
            .map(|(x, width)| x.saturating_add(width / 2))
            .collect()
    }

    fn card_area(&self, area: Rect, index: usize, start_row: usize) -> Option<Rect> {
        let width = *self.card_widths.get(index)?;
        if width == 0 {
            return None;
        }
        let row = *self.card_rows.get(index)?;
        if row < start_row {
            return None;
        }
        let x_offset = *self.card_x_offsets.get(index)?;
        if x_offset >= area.width {
            return None;
        }
        let y_offset = self
            .row_y_offset(start_row, row)?
            .saturating_add(*self.card_y_offsets.get(index)?);
        if y_offset >= area.height {
            return None;
        }
        let height = *self.card_heights.get(index)?;
        Some(Rect {
            x: area.x.saturating_add(x_offset),
            y: area.y.saturating_add(y_offset),
            width: width.min(area.width.saturating_sub(x_offset)),
            height: height.min(area.height.saturating_sub(y_offset)),
        })
    }

    fn inline_progress_source(&self, index: usize) -> Option<DashboardProgressSource> {
        self.inline_progress
            .get(index)
            .and_then(|placement| placement.as_ref())
            .map(|placement| placement.source)
    }

    #[cfg(test)]
    fn placement_orientation(&self, index: usize) -> Option<DashboardInlineProgressOrientation> {
        self.inline_progress
            .get(index)
            .and_then(|placement| placement.map(|placement| placement.orientation))
    }

    fn inline_progress_area(&self, area: Rect, index: usize, start_row: usize) -> Option<Rect> {
        let placement = self.inline_progress.get(index).copied().flatten()?;
        let row = *self.card_rows.get(index)?;
        if row < start_row {
            return None;
        }
        let x_offset = placement.x_offset;
        if x_offset >= area.width {
            return None;
        }
        let y_offset = self
            .row_y_offset(start_row, row)?
            .saturating_add(placement.y_offset_in_row);
        if y_offset >= area.height {
            return None;
        }
        let height = placement.height.min(area.height.saturating_sub(y_offset));
        if height < 3 {
            return None;
        }
        let width = placement.width.min(area.width.saturating_sub(x_offset));
        if width == 0 {
            return None;
        }
        Some(Rect {
            x: area.x.saturating_add(x_offset),
            y: area.y.saturating_add(y_offset),
            width,
            height,
        })
    }

    fn heading_areas(&self, area: Rect, start_row: usize) -> Vec<(DashboardCardSection, Rect)> {
        self.heading_rows
            .iter()
            .filter_map(|heading| {
                if heading.row < start_row {
                    return None;
                }
                let y_offset = self.row_y_offset(start_row, heading.row)?;
                if y_offset >= area.height {
                    return None;
                }
                let height = self
                    .row_heights
                    .get(heading.row)
                    .copied()
                    .unwrap_or(DASHBOARD_SECTION_HEADING_HEIGHT)
                    .min(area.height.saturating_sub(y_offset));
                Some((
                    heading.section,
                    Rect {
                        x: area.x,
                        y: area.y.saturating_add(y_offset),
                        width: area.width,
                        height,
                    },
                ))
            })
            .collect()
    }

    fn row_y_offset(&self, start_row: usize, row: usize) -> Option<u16> {
        if row < start_row || row > self.row_heights.len() {
            return None;
        }
        let start = *self.row_y_offsets.get(start_row)?;
        let target = *self.row_y_offsets.get(row)?;
        Some(target.saturating_sub(start).min(usize::from(u16::MAX)) as u16)
    }
}

impl TuiApp {
    pub(super) fn render_dashboard(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        pane_id: u64,
        tab_id: u64,
        pane_focused: bool,
    ) {
        let area = self.render_notice(frame, area);
        self.render_task_card_grid(
            frame,
            area,
            pane_focused,
            ContentHitContext {
                pane_id,
                tab_id,
                scope: TaskDetailHitScope::Dashboard,
            },
            "Tasks",
        );
    }

    pub(super) fn render_archived_tasks(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        pane_id: u64,
        tab_id: u64,
        pane_focused: bool,
    ) {
        self.render_task_card_grid(
            frame,
            area,
            pane_focused,
            ContentHitContext {
                pane_id,
                tab_id,
                scope: TaskDetailHitScope::ArchivedTasks,
            },
            "Archived Tasks",
        );
    }

    fn render_task_card_grid(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        pane_focused: bool,
        hit: ContentHitContext,
        title: &'static str,
    ) {
        let scope = hit.scope;
        if scope == TaskDetailHitScope::Dashboard {
            self.dashboard_empty_wordmark_animating = false;
            self.prune_dashboard_inline_progress_views();
        }
        self.dashboard_frame_cache.prepare(DashboardFrameCacheKey {
            pricing_period: PricingPeriod::current(),
            task_generation: self.task_dashboard_projection.published_generation(),
            queue_generation: self.queue_projection.published_generation(),
            runtime_signature: self.dashboard_runtime_signature(Instant::now()),
            width: area.width,
            icon_mode: self.icon_mode,
            dashboard_tasks_mode: self.dashboard_tasks_mode,
            palette: self.palette,
        });
        let cards = self.task_cards_for_scope_in_frame(scope);
        self.ensure_task_card_selection(scope, &cards);
        if area.height < 5 {
            frame.render_widget(
                Paragraph::new(title).block(focused_panel_block(title, pane_focused, self.palette)),
                area,
            );
            return;
        }

        frame.render_widget(
            focused_panel_block(
                title,
                pane_focused
                    && (scope != TaskDetailHitScope::Dashboard
                        || self.dashboard_focus == DashboardFocus::Timeline),
                self.palette,
            ),
            area,
        );

        let inner = inner_panel_rect(area);
        let grid_area = dashboard_grid_area(inner);
        let group_sections = scope == TaskDetailHitScope::Dashboard;
        let inline_specs = if scope == TaskDetailHitScope::Dashboard
            && self.dashboard_tasks_mode == DashboardTasksMode::ExpandedProgress
        {
            self.dashboard_inline_progress_specs(&cards)
        } else {
            Vec::new()
        };
        let cached_layout = match scope {
            TaskDetailHitScope::Dashboard => &mut self.dashboard_frame_cache.dashboard_layout,
            TaskDetailHitScope::ArchivedTasks => {
                &mut self.dashboard_frame_cache.archived_task_layout
            }
            TaskDetailHitScope::Tab => unreachable!("task card grid is not rendered for tabs"),
        };
        let grid = cached_layout
            .as_ref()
            .filter(|(cached_area, _)| *cached_area == grid_area)
            .map(|(_, layout)| Arc::clone(layout))
            .unwrap_or_else(|| {
                let layout = Arc::new(DashboardGridLayout::new(
                    grid_area,
                    &cards,
                    self.icon_mode,
                    self.palette,
                    group_sections,
                    &inline_specs,
                ));
                *cached_layout = Some((grid_area, Arc::clone(&layout)));
                layout
            });
        let initial_scroll = self
            .task_card_scroll(scope)
            .min(grid.row_heights.len().saturating_sub(1));
        self.set_task_card_grid_metrics(scope, &cards, &grid, grid_area.height, initial_scroll);
        let scroll = self.render_scroll_for_task_card_grid(scope, &cards, &grid, grid_area.height);
        self.set_task_card_grid_metrics(scope, &cards, &grid, grid_area.height, scroll);

        let selected = self.selected_task_card_for_scope(scope);
        if cards.is_empty() {
            self.reset_task_card_grid_state(scope);
            self.clear_dashboard_card_text_selection_for_scope(scope);
            if scope == TaskDetailHitScope::Dashboard {
                let filtered_message = self.dashboard_empty_message();
                self.dashboard_empty_wordmark_animating = empty_state::render_empty_dashboard(
                    frame,
                    grid_area,
                    filtered_message.as_deref(),
                    self.icon_mode,
                    self.palette,
                );
            } else {
                frame.render_widget(
                    Paragraph::new(Line::from(Span::styled(
                        self.task_card_empty_message(scope),
                        self.palette.muted_style(),
                    ))),
                    grid_area,
                );
            }
            return;
        }

        let sticky_heading = grid.sticky_heading_section(&cards, scroll, grid_area.height);
        let content_area = dashboard_grid_content_area(grid_area, sticky_heading.is_some());
        if let Some(section) = sticky_heading {
            frame.render_widget(
                Paragraph::new(Line::from(Span::styled(
                    section.heading_label(),
                    self.palette.muted_style().add_modifier(Modifier::BOLD),
                ))),
                Rect {
                    x: grid_area.x,
                    y: grid_area.y,
                    width: grid_area.width,
                    height: DASHBOARD_SECTION_HEADING_HEIGHT.min(grid_area.height),
                },
            );
        }

        for (section, heading_area) in grid.heading_areas(content_area, scroll) {
            frame.render_widget(
                Paragraph::new(Line::from(Span::styled(
                    section.heading_label(),
                    self.palette.muted_style().add_modifier(Modifier::BOLD),
                ))),
                heading_area,
            );
        }

        let mut rendered_selection_target = false;
        for index in grid.visible_card_indices(scroll, content_area.height) {
            let Some(card) = cards.get(index) else {
                continue;
            };
            let Some(card_area) = grid.card_area(content_area, index, scroll) else {
                continue;
            };
            let is_selected = selected == Some(card.selection);
            let run = self.dashboard_task_for_card(card).cloned();
            let run_ref = run.as_ref();
            let blink_on = running_blink_on();
            let border_style = if matches!(card.selection, TaskCardSelection::Session(_)) {
                dashboard_session_card_border_style(card, is_selected, blink_on, self.palette)
            } else {
                self.dashboard_card_border_style(
                    card.queue_presentation,
                    run_ref,
                    is_selected,
                    card.starting,
                    card.running,
                    blink_on,
                )
            };
            let card_inner = inner_panel_rect(card_area);
            let render_parts =
                self.dashboard_card_render_parts(card, run_ref, card_inner.width, border_style);
            self.push_dashboard_card_hit(card_area, hit, card);
            self.push_dashboard_subtask_badge_hit(
                card_area,
                hit,
                card,
                render_parts.subtask_badge.as_ref(),
                render_parts.title_favorite.as_ref(),
            );
            self.push_dashboard_title_favorite_hit(
                card_area,
                hit,
                card,
                render_parts.title_favorite.as_ref(),
            );
            self.push_dashboard_action_hits(card_area, hit, card, &render_parts.action_segments);
            self.push_dashboard_step_output_hits(
                card_area,
                hit,
                card,
                render_parts.step_rows.as_deref(),
            );
            let mut border = Block::default()
                .borders(Borders::ALL)
                .border_style(border_style);
            let badge = run_ref.and_then(|run| {
                let assessment = current_difficulty(run)?;
                let rating = assessment.tier();
                let (area, label) = if let Some(rating) = rating {
                    difficulty_badge(
                        card_area,
                        rating,
                        assessment.score(),
                        self.icon_mode == IconMode::Ascii,
                        self.palette,
                    )?
                } else {
                    let name = ["Difficulty unavailable", "Unavailable", "?"]
                        .into_iter()
                        .find(|s| s.len() <= usize::from(card_area.width.saturating_sub(2)))?;
                    let width = name.len() as u16;
                    (
                        Rect::new(
                            card_area.x + (card_area.width - width) / 2,
                            card_area.bottom().saturating_sub(1),
                            width,
                            1,
                        ),
                        Line::from(Span::styled(name, self.palette.text_style())),
                    )
                };
                Some((area, label, run.metadata.id))
            });
            let show_progress_counts = !(scope == TaskDetailHitScope::Dashboard
                && grid.inline_progress_source(index).is_some());
            let progress = dashboard_progress_label(
                card,
                card_area,
                badge.as_ref().map(|(area, _, _)| *area),
                self.palette,
                scope == TaskDetailHitScope::Dashboard,
                show_progress_counts,
            );
            if scope == TaskDetailHitScope::Dashboard
                && let Some(source) = card.aggregate_metadata.progress_source
            {
                let badge_area = badge.as_ref().map(|(area, _, _)| *area);
                let checklist_area = progress.left.as_ref().and_then(|left| {
                    progress.checklist_span.and_then(|span| {
                        dashboard_progress_rect(card_area, left.width(), span, false)
                    })
                });
                let right_width = progress.right.as_ref().map_or(0, Line::width);
                let context_area = progress
                    .context_span
                    .and_then(|span| dashboard_progress_rect(card_area, right_width, span, true));
                let agents_area = progress
                    .agents_span
                    .and_then(|span| dashboard_progress_rect(card_area, right_width, span, true));
                let mut candidates = Vec::new();
                if let Some(area) = checklist_area {
                    candidates.push((DashboardProgressReading::Checklist, area));
                }
                if let Some(area) = agents_area {
                    candidates.push((DashboardProgressReading::Agents, area));
                }
                for (reading, area) in candidates {
                    if !dashboard_progress_target_blocked(
                        area,
                        badge_area,
                        context_area,
                        &self.layout.dashboard_progress_hits,
                    ) {
                        self.layout
                            .dashboard_progress_hits
                            .push(DashboardProgressHit {
                                pane_id: hit.pane_id,
                                tab_id: hit.tab_id,
                                selection: card.selection,
                                task_id: card.task_id,
                                source,
                                reading,
                                area,
                                card_area,
                            });
                    }
                }
            }
            if let Some(left) = &progress.left {
                border = border.title_bottom(left.clone());
            }
            if let Some(right) = progress.right {
                border = border.title_bottom(right);
            }
            frame.render_widget(border, card_area);
            if let Some((area, label, id)) = badge {
                frame.render_widget(label, area);
                self.layout.main_content_hits.push(MainContentHit {
                    pane_id: hit.pane_id,
                    tab_id: hit.tab_id,
                    scope,
                    area,
                    kind: MainContentHitKind::Difficulty(card.selection, id),
                });
            }
            let body = SelectableTextBody::from_exact_text(
                Text::from(render_parts.lines.clone()),
                usize::from(card_inner.width),
            );
            let row_count = body.row_count();
            let target = DashboardCardTextSelectionTarget {
                pane_id: hit.pane_id,
                tab_id: hit.tab_id,
                scope,
                selection: card.selection,
            };
            self.push_dashboard_card_text_body_hit(card_inner, hit, target, row_count);
            if self.dashboard_card_text_selection_target() == Some(target) {
                rendered_selection_target = true;
                self.sync_dashboard_card_text_selection_geometry(target, card_inner, 0, row_count);
            }
            render_selectable_text_body(
                frame,
                card_inner,
                &body,
                0,
                self.dashboard_card_text_selection_range_for(target),
                self.palette,
            );
            render_dashboard_title_favorite(
                frame,
                card_inner,
                render_parts.title_favorite.as_ref(),
            );
            if scope == TaskDetailHitScope::Dashboard
                && let Some(source) = grid.inline_progress_source(index)
                && let Some(inline_area) = grid.inline_progress_area(content_area, index, scroll)
            {
                let icon_mode = self.icon_mode;
                let palette = self.palette;
                let connector_style = Style::default()
                    .fg(frame.buffer_mut()[(card_area.x, card_area.y)].fg)
                    .add_modifier(Modifier::BOLD);
                let mut state = self
                    .dashboard_inline_progress_views
                    .remove(&source)
                    .unwrap_or_default();
                let mut rendered = false;
                let mut overflows = false;
                if let Some(progress) = self.dashboard_progress_for_source(source)
                    && progress.has_inline_dashboard_content()
                {
                    let dialog_anchor = DialogAnchor {
                        task_card: true,
                        card_area,
                        connector_style,
                        ownership_arrow: true,
                        subtask_indicator: None,
                    };
                    let rects = dialog_connector_rects(card_area, inline_area);
                    render_dialog_connector(frame.buffer_mut(), &rects, &dialog_anchor, icon_mode);
                    overflows = progress
                        .render_inline_dashboard_panel(
                            frame,
                            inline_area,
                            icon_mode,
                            palette,
                            &mut state,
                        )
                        .overflows;
                    rendered = true;
                }
                if rendered {
                    self.dashboard_inline_progress_views.insert(source, state);
                    self.layout
                        .dashboard_inline_progress_hits
                        .push(DashboardInlineProgressHit {
                            pane_id: hit.pane_id,
                            tab_id: hit.tab_id,
                            selection: card.selection,
                            task_id: card.task_id,
                            source,
                            area: inline_area,
                            overflows,
                        });
                }
            }
        }
        if self
            .dashboard_card_text_selection
            .as_ref()
            .is_some_and(|selection| {
                selection.target.pane_id == hit.pane_id
                    && selection.target.tab_id == hit.tab_id
                    && selection.target.scope == scope
            })
            && !rendered_selection_target
        {
            self.clear_dashboard_card_text_selection_for_scope(scope);
        }
    }

    fn dashboard_runtime_signature(&self, now: Instant) -> u64 {
        use std::hash::{Hash, Hasher};

        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        for run in &self.recent_tasks {
            run.metadata.id.hash(&mut hasher);
            run.metadata
                .updated_at
                .unix_timestamp_nanos()
                .hash(&mut hasher);
            run.metadata
                .created_at
                .unix_timestamp_nanos()
                .hash(&mut hasher);
            run.metadata.status.hash(&mut hasher);
            run.metadata
                .worktree_recovery
                .as_ref()
                .is_some_and(|saved| saved.restore_in_progress)
                .hash(&mut hasher);
            run.metadata.favorite.hash(&mut hasher);
            run.metadata.labels.hash(&mut hasher);
            run.metadata
                .tracker_source
                .as_ref()
                .map(|source| &source.label_colors)
                .hash(&mut hasher);
            run.metadata
                .github_source
                .as_ref()
                .map(|source| &source.label_colors)
                .hash(&mut hasher);
            run.metadata
                .git_commit
                .as_ref()
                .map(|commit| commit.committed_at.unix_timestamp_nanos())
                .hash(&mut hasher);
            run.metadata
                .pull_request
                .as_ref()
                .map(|pull_request| pull_request.created_at.unix_timestamp_nanos())
                .hash(&mut hasher);
            run.metadata
                .github_issue_closure
                .as_ref()
                .map(|closure| {
                    (
                        closure.closed_at.unix_timestamp_nanos(),
                        closure.comment_url.is_some(),
                    )
                })
                .hash(&mut hasher);
            run.metadata.steps.len().hash(&mut hasher);
            for step in &run.metadata.steps {
                step.id.hash(&mut hasher);
                step.status.hash(&mut hasher);
                step.attempts.hash(&mut hasher);
                step.latest_harness_invocation.is_some().hash(&mut hasher);
                step.pending_question.hash(&mut hasher);
                step.accumulated_elapsed_ms.hash(&mut hasher);
                step.retry_state.original_plan.hash(&mut hasher);
                step.retry_state
                    .rework
                    .map(|rework| rework.execution)
                    .hash(&mut hasher);
                step.started_at
                    .map(|started_at| started_at.unix_timestamp_nanos())
                    .hash(&mut hasher);
                step.completed_at
                    .map(|completed_at| completed_at.unix_timestamp_nanos())
                    .hash(&mut hasher);
                step.usage.tokens_read.hash(&mut hasher);
                step.usage.tokens_written.hash(&mut hasher);
                step.usage.context_window_compactions.hash(&mut hasher);
            }
            if run.metadata.workflow_id == crate::workflows::PLAN_IMPLEMENT_REVIEW_WORKFLOW_ID {
                for execution in &run.metadata.step_executions {
                    if is_optional_plan_step(&execution.step_id) {
                        execution.sequence.hash(&mut hasher);
                        execution.step_id.hash(&mut hasher);
                        execution.attempt.hash(&mut hasher);
                        execution.started_at.hash(&mut hasher);
                        execution.completed_at.hash(&mut hasher);
                    }
                }
            }
        }
        for (task_key, active) in &self.active_tasks {
            task_key.hash(&mut hasher);
            active.progress.hash(&mut hasher);
            active.progress.generation.hash(&mut hasher);
            active.task_id.hash(&mut hasher);
            active.phase.hash(&mut hasher);
            active.live_answer_sender.is_some().hash(&mut hasher);
            active.worker_exited.hash(&mut hasher);
            active
                .pending_limit_risk_confirmation
                .is_some()
                .hash(&mut hasher);
            active.pending_live_question.is_some().hash(&mut hasher);
            active.queued_live_questions.len().hash(&mut hasher);
            // Visible dashboard animation ticks reuse the frame within a retry second.
            if let Some(start) = active.rate_limit_started_at {
                now.saturating_duration_since(start)
                    .as_secs()
                    .hash(&mut hasher);
            }
        }
        for item in &self.queue_items {
            item.id.hash(&mut hasher);
            item.status.hash(&mut hasher);
        }
        for session in &self.interactive_sessions {
            session.id.hash(&mut hasher);
            session.status.hash(&mut hasher);
            session.favorite.hash(&mut hasher);
            session
                .ask
                .as_ref()
                .map(|ask| (ask.key.task, ask.key.sequence))
                .hash(&mut hasher);
            session.created_at.unix_timestamp_nanos().hash(&mut hasher);
            session.updated_at.unix_timestamp_nanos().hash(&mut hasher);
            session.started_at.unix_timestamp_nanos().hash(&mut hasher);
            session
                .completed_at
                .map(|completed_at| completed_at.unix_timestamp_nanos())
                .hash(&mut hasher);
            session.turns.len().hash(&mut hasher);
            for turn in &session.turns {
                turn.index.hash(&mut hasher);
                turn.status.hash(&mut hasher);
                turn.started_at
                    .map(|started_at| started_at.unix_timestamp_nanos())
                    .hash(&mut hasher);
                turn.completed_at
                    .map(|completed_at| completed_at.unix_timestamp_nanos())
                    .hash(&mut hasher);
                if turn.status.is_running()
                    && let Some(snapshot) = self
                        .live_acp_usage
                        .snapshot(&interactive_turn_live_key(session.id, turn.index))
                {
                    format!("{snapshot:?}").hash(&mut hasher);
                }
            }
        }
        for tab in &self.tabs {
            if let MainTabKind::CodexSession(chat) = &tab.kind {
                chat.session_id.hash(&mut hasher);
                chat.progress.hash(&mut hasher);
                chat.progress.generation.hash(&mut hasher);
            }
        }
        self.modal_dialog_reveal_override.hash(&mut hasher);
        self.composer.prompt.trim().is_empty().hash(&mut hasher);
        self.dismissed_user_questions.hash(&mut hasher);
        self.restored_blocked_questions.hash(&mut hasher);
        self.protected_user_question_key.hash(&mut hasher);
        if self.dashboard_tasks_mode == DashboardTasksMode::ExpandedProgress {
            for (source, view) in &self.dashboard_inline_progress_views {
                source.hash(&mut hasher);
                view.view.expanded.hash(&mut hasher);
                view.view.generation.hash(&mut hasher);
            }
        }
        hasher.finish()
    }

    fn dashboard_card_render_parts(
        &self,
        card: &DashboardCard,
        run: Option<&RecentTask>,
        width: u16,
        border_style: Style,
    ) -> DashboardVisibleCardRenderParts {
        let content_width = dashboard_card_content_line_width(width);
        let title_style = Style::default()
            .fg(self.palette.accent)
            .add_modifier(Modifier::BOLD);
        let title_favorite = dashboard_title_favorite_render_part(
            &card.actions,
            self.icon_mode,
            content_width,
            self.palette,
        );
        let status_style = card
            .status_color
            .or_else(|| run.map(|run| self.dashboard_status_color_for_task(run)))
            .map(|color| Style::default().fg(color))
            .unwrap_or_else(|| self.palette.footer_style(FooterTone::Warning));
        let (title_line, subtask_badge) = dashboard_title_line(
            &card.name,
            card.subtask_badge.as_deref(),
            content_width,
            title_style,
            self.palette.muted_style().add_modifier(Modifier::BOLD),
            title_favorite.as_ref(),
        );
        let mut lines = vec![
            title_line,
            dashboard_title_separator_line(width, border_style),
            dashboard_status_line(
                card,
                content_width,
                status_style,
                self.palette.muted_style(),
                self.palette,
            ),
        ];
        let action_segments =
            dashboard_action_segments(&card.actions, self.icon_mode, content_width);
        lines.push(self.dashboard_action_line(card, content_width, &action_segments));
        let step_rows = if card.steps.is_empty() {
            let message = if run.is_some() {
                "no steps"
            } else {
                "metadata pending"
            };
            lines.push(Line::from(vec![
                Span::raw(dashboard_card_padding()),
                Span::styled(message, self.palette.muted_style()),
            ]));
            None
        } else {
            let rows =
                dashboard_step_token_rows(&card.steps, content_width, self.icon_mode, self.palette);
            lines.extend(dashboard_step_row_pair_lines(
                &rows,
                dashboard_step_arrow(self.icon_mode),
                self.icon_mode,
                self.palette,
            ));
            Some(rows)
        };
        DashboardVisibleCardRenderParts {
            lines,
            title_favorite,
            subtask_badge,
            action_segments,
            step_rows,
        }
    }

    fn dashboard_card_text_selection_target(&self) -> Option<DashboardCardTextSelectionTarget> {
        self.dashboard_card_text_selection
            .as_ref()
            .map(|selection| selection.target)
    }

    fn dashboard_card_text_selection_range_for(
        &self,
        target: DashboardCardTextSelectionTarget,
    ) -> Option<SelectableTextRange> {
        self.dashboard_card_text_selection
            .as_ref()
            .filter(|selection| selection.target == target && selection.has_selection())
            .map(|selection| selection.range())
    }

    fn clear_dashboard_card_text_selection_for_scope(&mut self, scope: TaskDetailHitScope) {
        if self
            .dashboard_card_text_selection
            .as_ref()
            .is_some_and(|selection| selection.target.scope == scope)
        {
            self.dashboard_card_text_selection = None;
        }
        if self
            .mouse
            .pending_dashboard_card_click
            .is_some_and(|target| target.scope == scope)
        {
            self.mouse.pending_dashboard_card_click = None;
        }
    }

    pub(in crate::tui) fn sync_dashboard_card_text_selection_with_layout(&mut self) {
        let Some(selection) = self.dashboard_card_text_selection.as_ref() else {
            return;
        };
        if !self
            .layout
            .dashboard_card_text_body_hits
            .iter()
            .any(|hit| hit.target == selection.target)
        {
            self.dashboard_card_text_selection = None;
        }
    }

    fn sync_dashboard_card_text_selection_geometry(
        &mut self,
        target: DashboardCardTextSelectionTarget,
        body_area: Rect,
        scroll: usize,
        row_count: usize,
    ) {
        let Some(selection) = self.dashboard_card_text_selection.as_mut() else {
            return;
        };
        if selection.target != target {
            return;
        }
        if row_count == 0 {
            self.dashboard_card_text_selection = None;
            return;
        }
        selection.body_area = body_area;
        selection.scroll = scroll;
        selection.row_count = row_count;
        let last_row = row_count.saturating_sub(1);
        if selection.anchor.row > last_row || selection.focus.row > last_row {
            self.dashboard_card_text_selection = None;
        }
    }

    pub(in crate::tui) fn dashboard_card_text_body_hit_at(
        &self,
        column: u16,
        row: u16,
    ) -> Option<DashboardCardTextBodyHit> {
        self.layout
            .dashboard_card_text_body_hits
            .iter()
            .rev()
            .find(|hit| point_in_rect(column, row, hit.area))
            .copied()
    }

    pub(in crate::tui) fn dashboard_progress_hit_at(
        &self,
        column: u16,
        row: u16,
    ) -> Option<DashboardProgressHit> {
        self.layout
            .dashboard_progress_hits
            .iter()
            .rev()
            .find(|hit| point_in_rect(column, row, hit.area))
            .copied()
    }

    pub(in crate::tui) fn dashboard_inline_progress_hit_at(
        &self,
        column: u16,
        row: u16,
    ) -> Option<DashboardInlineProgressHit> {
        self.layout
            .dashboard_inline_progress_hits
            .iter()
            .rev()
            .find(|hit| point_in_rect(column, row, hit.area))
            .copied()
    }

    pub(in crate::tui) fn dashboard_progress_for_source(
        &self,
        source: DashboardProgressSource,
    ) -> Option<&crate::agent_progress::Progress> {
        match source {
            DashboardProgressSource::ActiveTask(task_key) => {
                Some(&self.active_tasks.get(&task_key)?.progress)
            }
            DashboardProgressSource::ChatSession(session_id) => {
                self.interactive_sessions
                    .iter()
                    .find(|record| record.id == session_id)?;
                self.session_progress(session_id)
            }
        }
    }

    fn dashboard_inline_progress_specs(
        &self,
        cards: &[DashboardCard],
    ) -> Vec<Option<DashboardInlineProgressSpec>> {
        cards
            .iter()
            .map(|card| {
                if !card.running || card.waiting_for_user {
                    return None;
                }
                let source = card.aggregate_metadata.progress_source?;
                let progress = match source {
                    DashboardProgressSource::ActiveTask(task_key) => {
                        let active = self.active_tasks.get(&task_key)?;
                        if card
                            .task_id
                            .is_some_and(|task_id| active.task_id != Some(task_id))
                        {
                            return None;
                        }
                        &active.progress
                    }
                    DashboardProgressSource::ChatSession(session_id) => {
                        let record = self
                            .interactive_sessions
                            .iter()
                            .find(|record| record.id == session_id)?;
                        let task_id = record.ask.as_ref().map_or(session_id, |ask| ask.key.task);
                        if card.task_id != Some(task_id) {
                            return None;
                        }
                        self.session_progress(session_id)?
                    }
                };
                if !progress.has_inline_dashboard_content() {
                    return None;
                }
                let expanded = self
                    .dashboard_inline_progress_views
                    .get(&source)
                    .filter(|state| state.view.generation == progress.generation)
                    .map(|state| state.view.expanded.clone())
                    .unwrap_or_default();
                Some(DashboardInlineProgressSpec {
                    source,
                    preferred_width: progress.inline_preferred_width(self.icon_mode, self.palette),
                    progress: progress.clone(),
                    expanded,
                })
            })
            .collect()
    }

    /// Resolves a progress hit rebuilt on the latest frame back to the
    /// in-memory progress it was captured from. Missing sources, sources whose
    /// displayed task no longer matches, and progress without dialog content
    /// (for example context alone) are rejected.
    pub(in crate::tui) fn dashboard_progress_for_hit(
        &self,
        hit: &DashboardProgressHit,
    ) -> Option<&crate::agent_progress::Progress> {
        let progress = match hit.source {
            DashboardProgressSource::ActiveTask(task_key) => {
                let active = self.active_tasks.get(&task_key)?;
                if hit
                    .task_id
                    .is_some_and(|task_id| active.task_id != Some(task_id))
                {
                    return None;
                }
                &active.progress
            }
            DashboardProgressSource::ChatSession(session_id) => {
                let record = self
                    .interactive_sessions
                    .iter()
                    .find(|record| record.id == session_id)?;
                let task_id = record.ask.as_ref().map_or(session_id, |ask| ask.key.task);
                if hit.task_id != Some(task_id) {
                    return None;
                }
                self.session_progress(session_id)?
            }
        };
        progress.has_dialog_content().then_some(progress)
    }

    pub(in crate::tui) fn handle_dashboard_card_text_mouse_down(
        &mut self,
        hit: &MainContentHit,
        column: u16,
        row: u16,
    ) {
        let MainContentHitKind::DashboardCard(selection) = hit.kind else {
            return;
        };
        let target = DashboardCardTextSelectionTarget {
            pane_id: hit.pane_id,
            tab_id: hit.tab_id,
            scope: hit.scope,
            selection,
        };
        self.mouse.pending_dashboard_card_click = Some(target);
        let Some((body, body_area, scroll, row_count)) =
            self.dashboard_card_text_model_for_target(target)
        else {
            self.dashboard_card_text_selection = None;
            return;
        };
        let Some(position) = body.position_at(body_area, scroll, column, row) else {
            return;
        };
        self.dashboard_card_text_selection = Some(DashboardCardTextSelectionState {
            target,
            anchor: position,
            focus: position,
            dragging: true,
            body_area,
            scroll,
            row_count,
        });
    }

    pub(in crate::tui) fn handle_dashboard_card_text_mouse_drag(
        &mut self,
        column: u16,
        row: u16,
    ) -> bool {
        let Some(selection) = self.dashboard_card_text_selection.as_ref() else {
            return false;
        };
        if !selection.dragging {
            return false;
        }
        let target = selection.target;
        let anchor = selection.anchor;
        let Some((body, body_area, scroll, row_count)) =
            self.dashboard_card_text_model_for_target(target)
        else {
            self.dashboard_card_text_selection = None;
            self.mouse.pending_dashboard_card_click = None;
            return true;
        };
        self.mouse.pending_dashboard_card_click = None;
        self.mouse.last_click = None;
        if let Some(position) = body.position_at(body_area, scroll, column, row) {
            let focus = body.drag_position_from(anchor, position);
            if let Some(selection) = self.dashboard_card_text_selection.as_mut() {
                selection.focus = focus;
                selection.body_area = body_area;
                selection.scroll = scroll;
                selection.row_count = row_count;
            }
        }
        true
    }

    pub(in crate::tui) fn finish_dashboard_card_text_selection_drag(&mut self) {
        self.mouse.pending_dashboard_card_click = None;
        if let Some(selection) = self.dashboard_card_text_selection.as_mut() {
            selection.dragging = false;
        }
        if self
            .dashboard_card_text_selection
            .as_ref()
            .is_some_and(|selection| !selection.has_selection())
        {
            self.dashboard_card_text_selection = None;
        }
    }

    pub(in crate::tui) fn select_all_dashboard_card_text_for_scope(
        &mut self,
        scope: TaskDetailHitScope,
    ) {
        let Some(target) = self.focused_dashboard_card_text_target(scope) else {
            self.status_message = Some("select card text first".to_owned());
            return;
        };
        let Some((body, body_area, scroll, row_count)) =
            self.dashboard_card_text_model_for_target(target)
        else {
            self.status_message = Some("select card text first".to_owned());
            return;
        };
        let Some((anchor, focus)) = body.select_all_positions() else {
            self.status_message = Some("select card text first".to_owned());
            return;
        };
        self.dashboard_card_text_selection = Some(DashboardCardTextSelectionState {
            target,
            anchor,
            focus,
            dragging: false,
            body_area,
            scroll,
            row_count,
        });
    }

    pub(in crate::tui) fn copy_dashboard_card_text_selection_for_target(
        &mut self,
        target: DashboardCardTextSelectionTarget,
    ) {
        let Some(selection) = self
            .dashboard_card_text_selection
            .as_ref()
            .filter(|selection| selection.target == target && selection.has_selection())
            .cloned()
        else {
            self.status_message = Some("select card text first".to_owned());
            return;
        };
        let Some((body, _, _, _)) = self.dashboard_card_text_model_for_target(selection.target)
        else {
            self.dashboard_card_text_selection = None;
            self.status_message = Some("select card text first".to_owned());
            return;
        };
        let Some(text) = body
            .selected_text(selection.range())
            .filter(|text| !text.is_empty())
        else {
            self.status_message = Some("select card text first".to_owned());
            return;
        };
        match set_clipboard_text(&text) {
            Ok(()) => {
                self.error_message = None;
                self.status_message = Some("copied card text".to_owned());
            }
            Err(error) => {
                self.error_message = Some(format!("clipboard unavailable: {error:#}"));
            }
        }
    }

    pub(in crate::tui) fn copy_dashboard_card_text_selection_for_scope(
        &mut self,
        scope: TaskDetailHitScope,
    ) {
        let Some(target) = self
            .dashboard_card_text_selection
            .as_ref()
            .filter(|selection| selection.target.scope == scope && selection.has_selection())
            .map(|selection| selection.target)
        else {
            self.status_message = Some("select card text first".to_owned());
            return;
        };
        self.copy_dashboard_card_text_selection_for_target(target);
    }

    fn focused_dashboard_card_text_target(
        &mut self,
        scope: TaskDetailHitScope,
    ) -> Option<DashboardCardTextSelectionTarget> {
        let cards = self.task_cards_for_scope(scope);
        self.ensure_task_card_selection(scope, &cards);
        let tab_id = self.active_pane_tab_id()?;
        self.selected_task_card_for_scope(scope)
            .map(|selection| DashboardCardTextSelectionTarget {
                pane_id: self.active_pane_id,
                tab_id,
                scope,
                selection,
            })
    }

    fn dashboard_card_text_model_for_target(
        &self,
        target: DashboardCardTextSelectionTarget,
    ) -> Option<(SelectableTextBody, Rect, usize, usize)> {
        let hit = self
            .layout
            .dashboard_card_text_body_hits
            .iter()
            .rev()
            .find(|hit| hit.target == target)
            .copied()?;
        let card = self
            .task_cards_for_scope(target.scope)
            .into_iter()
            .find(|card| card.selection == target.selection)?;
        let run = self.dashboard_task_for_card(&card).cloned();
        let run_ref = run.as_ref();
        let border_style = self.dashboard_card_border_style_for_scope(target.scope, &card, run_ref);
        let render_parts =
            self.dashboard_card_render_parts(&card, run_ref, hit.area.width, border_style);
        let body = SelectableTextBody::from_exact_text(
            Text::from(render_parts.lines),
            hit.area.width as usize,
        );
        let row_count = body.row_count();
        Some((body, hit.area, 0, row_count))
    }

    fn dashboard_card_border_style_for_scope(
        &self,
        scope: TaskDetailHitScope,
        card: &DashboardCard,
        run: Option<&RecentTask>,
    ) -> Style {
        let is_selected = self.selected_task_card_for_scope(scope) == Some(card.selection);
        self.dashboard_card_border_style(
            card.queue_presentation,
            run,
            is_selected,
            card.starting,
            card.running,
            running_blink_on(),
        )
    }

    pub(super) fn dashboard_card_border_style(
        &self,
        queue: Option<TaskDeliveryQueuePresentation>,
        run: Option<&RecentTask>,
        is_selected: bool,
        starting: bool,
        running: bool,
        blink_on: bool,
    ) -> Style {
        let palette = self.palette;
        if starting {
            return if blink_on {
                palette.focus_border_style()
            } else {
                palette.border_style()
            };
        }
        if run.is_some_and(|run| run.metadata.status == TaskStatus::Blocked) {
            return Style::default().fg(palette.error);
        }
        if let Some(queue) = queue
            && queue != TaskDeliveryQueuePresentation::Applying
        {
            return Style::default().fg(palette.tone_color(queue.tone(run)));
        }
        if running || queue == Some(TaskDeliveryQueuePresentation::Applying) {
            return if blink_on {
                palette.focus_border_style()
            } else {
                palette.border_style()
            };
        }
        if let Some(run) = run {
            if self.task_has_completion_status(run) {
                return Style::default().fg(palette.tone_color(completion_tone(Some(run))));
            }
            if task_has_retry_warning(run) {
                return Style::default().fg(palette.warning);
            }
        }
        if is_selected {
            palette.focus_border_style()
        } else {
            palette.border_style()
        }
    }

    fn dashboard_action_line(
        &self,
        card: &DashboardCard,
        width: u16,
        segments: &[DashboardActionSegment],
    ) -> Line<'static> {
        let line_width = usize::from(width);
        if line_width == 0 {
            return Line::from(Vec::<Span<'static>>::new());
        }
        if card.actions.is_empty() {
            let text = format!("{}metadata pending", dashboard_card_padding());
            return Line::from(vec![Span::styled(
                truncate_display_width(&text, line_width),
                self.palette.muted_style(),
            )]);
        }
        let padding = usize::from(DASHBOARD_CARD_HORIZONTAL_PADDING);
        let gap = usize::from(DASHBOARD_CARD_GAP);
        let label_budget = if segments.is_empty() {
            line_width.saturating_sub(padding)
        } else {
            segments[0]
                .x_offset
                .saturating_sub(padding)
                .saturating_sub(gap)
        };
        let label_spans = dashboard_action_row_label_spans(
            &card.labels,
            &self.label_definitions,
            &card.label_colors,
            label_budget,
            self.palette,
        );
        let mut spans = Vec::new();
        let mut cursor = 0_usize;
        if !label_spans.is_empty() {
            let label_width = usize::from(spans_width(&label_spans));
            spans.push(Span::raw(dashboard_card_padding()));
            spans.extend(label_spans);
            cursor = padding + label_width;
        }
        for segment in segments {
            if cursor >= line_width {
                break;
            }
            if segment.x_offset > cursor {
                let spacer_width = segment
                    .x_offset
                    .saturating_sub(cursor)
                    .min(line_width.saturating_sub(cursor));
                let spacer = " ".repeat(spacer_width);
                if cursor == 0 {
                    spans.push(Span::raw(spacer));
                } else {
                    spans.push(Span::styled(spacer, self.palette.muted_style()));
                }
                cursor = cursor.saturating_add(spacer_width);
            }
            if cursor >= line_width {
                break;
            }
            let text = truncate_display_width(&segment.text, line_width.saturating_sub(cursor));
            let width = display_width(&text);
            spans.push(Span::styled(
                text,
                dashboard_action_style(segment.action, self.palette),
            ));
            cursor = cursor.saturating_add(width);
        }
        Line::from(spans)
    }

    fn task_cards_for_scope(&self, scope: TaskDetailHitScope) -> Vec<DashboardCard> {
        DashboardTaskFeed::from_scope(scope)
            .map(|feed| self.task_cards_for_feed(feed))
            .unwrap_or_default()
    }

    fn task_cards_for_scope_in_frame(&mut self, scope: TaskDetailHitScope) -> Arc<[DashboardCard]> {
        let Some(feed) = DashboardTaskFeed::from_scope(scope) else {
            return Arc::from([]);
        };
        self.task_cards_for_feed_in_frame(feed)
    }

    pub(in crate::tui) fn task_card_selection_present_in_frame_scope(
        &mut self,
        scope: TaskDetailHitScope,
        selection: TaskCardSelection,
    ) -> bool {
        let Some(feed) = DashboardTaskFeed::from_scope(scope) else {
            return false;
        };
        self.ensure_task_cards_for_feed_in_frame(feed);
        feed.cache(&self.dashboard_frame_cache)
            .as_ref()
            .is_some_and(|cards| cards.iter().any(|card| card.selection == selection))
    }

    fn task_belongs_to_subtask_group(&self, task_id: Uuid) -> bool {
        let Some(run) = self.recent_task(task_id) else {
            return false;
        };
        run.metadata.parent_subtask.is_some()
            || run.metadata.plan_group().is_some()
            || matches!(run.metadata.kind, TaskKind::SubtaskGroup { .. })
            || run
                .metadata
                .subtasks
                .as_ref()
                .is_some_and(|subtasks| subtasks.workflow.is_some())
    }

    fn card_group_parent_task_id(&self, card: &DashboardCard) -> Option<Uuid> {
        let owner_task_id = match card.selection {
            TaskCardSelection::Recent(task_id) => task_id,
            TaskCardSelection::Active(key) => self.active_tasks.get(&key)?.task_id?,
            TaskCardSelection::Session(_) => return None,
        };
        let run = self.recent_task(owner_task_id)?;
        let is_group = run.metadata.plan_group().is_some()
            || matches!(run.metadata.kind, TaskKind::SubtaskGroup { .. })
            || run
                .metadata
                .subtasks
                .as_ref()
                .is_some_and(|subtasks| subtasks.workflow.is_some());
        let has_children = run
            .metadata
            .subtasks
            .as_ref()
            .is_some_and(|subtasks| !subtasks.children.is_empty());
        (is_group && has_children).then_some(owner_task_id)
    }

    fn dashboard_subtask_indicator(
        &self,
        parent_task_id: Uuid,
        displayed_task_id: Option<Uuid>,
        target_task_id: Option<Uuid>,
    ) -> Option<DialogSubtaskIndicator> {
        let target_task_id = target_task_id?;
        if displayed_task_id == Some(target_task_id) {
            return None;
        }
        let parent = self.recent_task(parent_task_id)?;
        let subtasks = parent.metadata.subtasks.as_ref()?;
        let (index, total) = if let Some(child) = subtasks
            .children
            .iter()
            .find(|child| child.task_id == target_task_id)
        {
            (child.index, subtasks.children.len())
        } else {
            let target = self.recent_task(target_task_id)?;
            let parent_subtask = target.metadata.parent_subtask.as_ref()?;
            if parent_subtask.parent_task_id != parent_task_id {
                return None;
            }
            (parent_subtask.index, parent_subtask.total)
        };
        if total == 0 {
            return None;
        }
        Some(DialogSubtaskIndicator {
            index: index.clamp(1, total),
            total,
        })
    }

    pub(super) fn dashboard_task_card_dialog_resolution(
        &self,
        task_id: Uuid,
        grouped_only: bool,
    ) -> Option<TaskCardSelection> {
        if grouped_only && !self.task_belongs_to_subtask_group(task_id) {
            return None;
        }
        let fresh;
        let cards: &[DashboardCard] =
            match DashboardTaskFeed::Dashboard.cache(&self.dashboard_frame_cache) {
                Some(cards) => cards.as_ref(),
                None => {
                    fresh = self.task_cards_for_feed(DashboardTaskFeed::Dashboard);
                    &fresh
                }
            };
        let active_selection = self
            .active_tasks
            .iter()
            .find(|(_, active)| active.task_id == Some(task_id))
            .map(|(key, _)| TaskCardSelection::Active(*key));
        for selection in active_selection
            .into_iter()
            .chain(std::iter::once(TaskCardSelection::Recent(task_id)))
        {
            if let Some(card) = cards.iter().find(|card| card.selection == selection) {
                return Some(card.selection);
            }
        }
        let run = self.recent_task(task_id)?;
        let parent_id = run.metadata.parent_subtask.as_ref()?.parent_task_id;
        let parent = self.recent_task(parent_id)?;
        let subtasks = parent.metadata.subtasks.as_ref()?;
        if subtasks.children.is_empty() {
            return None;
        }
        let parent_active = self
            .active_tasks
            .iter()
            .find(|(_, active)| active.task_id == Some(parent_id))
            .map(|(key, _)| TaskCardSelection::Active(*key));
        let group_card = cards.iter().find(|card| {
            card.selection == TaskCardSelection::Recent(parent_id)
                || parent_active == Some(card.selection)
        })?;
        Some(group_card.selection)
    }

    pub(super) fn dialog_subtask_indicator_for_selection(
        &self,
        selection: TaskCardSelection,
        target_task_id: Uuid,
    ) -> Option<DialogSubtaskIndicator> {
        let fresh;
        let cards: &[DashboardCard] =
            match DashboardTaskFeed::Dashboard.cache(&self.dashboard_frame_cache) {
                Some(cards) => cards.as_ref(),
                None => {
                    fresh = self.task_cards_for_feed(DashboardTaskFeed::Dashboard);
                    &fresh
                }
            };
        let card = cards.iter().find(|card| card.selection == selection)?;
        let parent_id = self.card_group_parent_task_id(card)?;
        self.dashboard_subtask_indicator(parent_id, card.task_id, Some(target_task_id))
    }

    pub(super) fn task_card_selection_present_in_snapshot(
        &self,
        scope: TaskDetailHitScope,
        selection: TaskCardSelection,
    ) -> bool {
        let Some(feed) = DashboardTaskFeed::from_scope(scope) else {
            return false;
        };
        if let Some(cards) = feed.cache(&self.dashboard_frame_cache) {
            return cards.iter().any(|card| card.selection == selection);
        }
        let cards = self.task_cards_for_feed(feed);
        cards.iter().any(|card| card.selection == selection)
    }

    pub(in crate::tui) fn dashboard_cards(&self) -> Vec<DashboardCard> {
        self.task_cards_for_feed(DashboardTaskFeed::Dashboard)
    }

    pub(in crate::tui) fn archived_task_cards(&self) -> Vec<DashboardCard> {
        self.task_cards_for_feed(DashboardTaskFeed::Archived)
    }

    fn task_cards_for_feed_in_frame(&mut self, feed: DashboardTaskFeed) -> Arc<[DashboardCard]> {
        self.ensure_task_cards_for_feed_in_frame(feed);
        feed.cache(&self.dashboard_frame_cache)
            .as_ref()
            .map(Arc::clone)
            .unwrap_or_else(|| Arc::from([]))
    }

    fn ensure_task_cards_for_feed_in_frame(&mut self, feed: DashboardTaskFeed) {
        if feed.cache(&self.dashboard_frame_cache).is_some() {
            return;
        }
        let cards = Arc::from(self.task_cards_for_feed(feed));
        *feed.cache_mut(&mut self.dashboard_frame_cache) = Some(cards);
    }

    fn task_cards_for_feed(&self, feed: DashboardTaskFeed) -> Vec<DashboardCard> {
        let indexes = DashboardTaskIndexes::new(self);
        let now = OffsetDateTime::now_utc();
        let visible_user_question_owner = match feed {
            DashboardTaskFeed::Dashboard => self.visible_dashboard_user_question_dialog_owner(),
            DashboardTaskFeed::Archived => None,
        };
        let recent_cards =
            self.recent_task_cards_for_feed(feed, &indexes, now, visible_user_question_owner);
        let session_cards = self.interactive_session_cards_for_feed(feed, now);

        match feed {
            DashboardTaskFeed::Dashboard => {
                let mut cards =
                    self.dashboard_active_task_cards(&indexes, now, visible_user_question_owner);
                cards.extend(recent_cards);
                cards.extend(session_cards);
                sort_dashboard_cards(self, &mut cards);
                let mut queued_cards = cards
                    .iter_mut()
                    .filter(|entry| entry.card.section == DashboardCardSection::Queued)
                    .map(|entry| &mut entry.card);
                queued_cards.next();
                for card in queued_cards {
                    if let Some(task) = card.task_id.and_then(|id| indexes.recent(id))
                        && let Some(launch) = self.movable_launch(task)
                    {
                        card.actions
                            .insert(0, DashboardCardAction::MoveToFront(launch));
                    }
                }
                cards.into_iter().map(|entry| entry.card).collect()
            }
            DashboardTaskFeed::Archived => {
                let mut cards = recent_cards;
                cards.extend(session_cards);
                cards.into_iter().map(|entry| entry.card).collect()
            }
        }
    }

    fn interactive_session_cards_for_feed(
        &self,
        feed: DashboardTaskFeed,
        now: OffsetDateTime,
    ) -> Vec<DashboardCardEntry> {
        let live_snapshots = self.live_acp_usage.snapshots();
        self.interactive_sessions
            .iter()
            .filter(|record| record.ask.is_none())
            .filter(|record| match feed {
                DashboardTaskFeed::Dashboard => {
                    !interactive_session_archived(record, now, self.dashboard_max_age_hours)
                }
                DashboardTaskFeed::Archived => {
                    interactive_session_archived(record, now, self.dashboard_max_age_hours)
                }
            })
            .map(|record| {
                let sort_key = dashboard_interactive_session_sort_key(record);
                let finish_time = dashboard_interactive_session_finish_time(record);
                DashboardCardEntry::new(
                    sort_key,
                    finish_time,
                    self.interactive_session_card(record, now, &live_snapshots),
                )
            })
            .collect()
    }

    fn interactive_session_card(
        &self,
        record: &InteractiveSessionRecord,
        now: OffsetDateTime,
        live_snapshots: &BTreeMap<
            crate::acp::live_usage::InvocationKey,
            crate::acp::live_usage::LiveUsage,
        >,
    ) -> DashboardCard {
        let running = record.status.is_running();
        let done = record.status == InteractiveSessionStatus::Completed;
        let progress = self.session_progress(record.id);
        let mut aggregate_metadata = DashboardAggregateMetadata::from_parts(vec![
            DashboardAggregateMetadataPart::muted(interactive_session_elapsed_text(record, now)),
            DashboardAggregateMetadataPart::muted(
                interactive_session_cost_summary_with_live(record, live_snapshots).text(),
            ),
        ])
        .with_progress(progress.map(|p| (DashboardProgressSource::ChatSession(record.id), p)));
        if !running {
            aggregate_metadata.context = None;
        }
        let section = if done {
            if record.favorite {
                DashboardCardSection::Favorite
            } else {
                DashboardCardSection::Done
            }
        } else {
            DashboardCardSection::Active
        };
        let mut actions = vec![DashboardCardAction::Favorite(record.favorite)];
        if running {
            actions.push(DashboardCardAction::Abort);
        } else {
            actions.push(DashboardCardAction::Cleanup);
        }
        DashboardCard {
            selection: TaskCardSelection::Session(record.id),
            section,
            name: record.title.clone(),
            subtask_badge: None,
            subtask_badge_task_id: None,
            status: record.status.label().to_owned(),
            status_color: Some(interactive_session_status_color(
                record.status,
                self.palette,
            )),
            labels: Vec::new(),
            label_colors: BTreeMap::new(),
            queue_presentation: None,
            git_queue_index: None,
            task_id: Some(record.id),
            action_selection: TaskCardSelection::Session(record.id),
            queued_active_fallback: false,
            aggregate_metadata,
            starting: false,
            running,
            waiting_for_user: false,
            done,
            actions,
            steps: interactive_session_step_summaries_with_live(record, now, live_snapshots),
        }
    }

    fn session_progress(&self, id: Uuid) -> Option<&crate::agent_progress::Progress> {
        self.tabs.iter().find_map(|tab| match &tab.kind {
            MainTabKind::CodexSession(chat) if chat.session_id == id => Some(&chat.progress),
            _ => None,
        })
    }

    fn dashboard_active_task_cards(
        &self,
        indexes: &DashboardTaskIndexes<'_>,
        now: OffsetDateTime,
        visible_user_question_owner: Option<TaskCardSelection>,
    ) -> Vec<DashboardCardEntry> {
        self.active_tasks
            .iter()
            .filter_map(|(task_key, active)| {
                let recent = active.task_id.and_then(|task_id| indexes.recent(task_id));
                if recent.is_some_and(|run| {
                    subtask_parent_task(run, indexes).is_some()
                        && !self.separate_blocked_subtask_card(run, indexes)
                }) {
                    return None;
                }
                let starting = self.task_is_starting(active, recent);
                let queued_active_fallback =
                    active.phase == ActiveTaskPhase::Queued && recent.is_none();
                let section = dashboard_active_card_section(active, recent, starting);
                let retry = self.dashboard_rate_limit_metadata(active, recent);
                let sort_key = dashboard_active_task_sort_key(*task_key, recent);
                Some(DashboardCardEntry::new(
                    sort_key,
                    sort_key.updated_at,
                    DashboardCard {
                        selection: TaskCardSelection::Active(*task_key),
                        section,
                        name: recent.map_or_else(
                            || active_task_display_name(active, None),
                            |run| self.projected_task_display_name(run),
                        ),
                        subtask_badge: None,
                        subtask_badge_task_id: None,
                        status: self.dashboard_active_status_text(active, recent, starting),
                        status_color: if starting {
                            Some(self.palette.accent)
                        } else {
                            recent.map(|run| self.dashboard_status_color_for_task(run))
                        },
                        labels: recent
                            .map(|run| run.metadata.labels.clone())
                            .unwrap_or_default(),
                        label_colors: recent
                            .map(|run| {
                                task_label_colors_for_run(run, subtask_parent_task(run, indexes))
                            })
                            .unwrap_or_default(),
                        queue_presentation: recent
                            .and_then(|run| self.task_delivery_queue_presentation_for_run(run)),
                        git_queue_index: None,
                        task_id: active.task_id,
                        action_selection: TaskCardSelection::Active(*task_key),
                        queued_active_fallback,
                        aggregate_metadata: match recent {
                            Some(run) => self.dashboard_task_aggregate_metadata(
                                run,
                                now,
                                retry.or_else(|| {
                                    dashboard_active_task_idle_metadata(active, run, now)
                                }),
                                indexes,
                            ),
                            None => {
                                dashboard_aggregate_metadata("0s".into(), "$--".into(), retry, 0)
                            }
                        }
                        .with_progress(Some((
                            DashboardProgressSource::ActiveTask(*task_key),
                            &active.progress,
                        ))),
                        starting,
                        running: dashboard_active_card_running(recent),
                        waiting_for_user: dashboard_waiting_for_user(active, recent),
                        done: false,
                        actions: self.dashboard_actions_for_active(
                            active,
                            recent,
                            visible_user_question_owner
                                == Some(TaskCardSelection::Active(*task_key)),
                            starting,
                        ),
                        steps: recent
                            .map(|run| self.dashboard_step_summaries_for_task(run))
                            .unwrap_or_default(),
                    },
                ))
            })
            .collect()
    }

    fn recent_task_cards_for_feed(
        &self,
        feed: DashboardTaskFeed,
        indexes: &DashboardTaskIndexes<'_>,
        now: OffsetDateTime,
        visible_user_question_owner: Option<TaskCardSelection>,
    ) -> Vec<DashboardCardEntry> {
        let mut snapshots = self
            .recent_tasks
            .iter()
            .filter(|run| !indexes.active_task_ids.contains(&run.metadata.id))
            .filter(|run| {
                run.metadata.parent_subtask.is_none()
                    || self.separate_blocked_subtask_card(run, indexes)
            })
            .map(|run| DashboardRecentCardSnapshot::new(run, indexes))
            .filter(|snapshot| feed.visible(self, snapshot.basis, now))
            .collect::<Vec<_>>();
        snapshots.sort_by_key(|snapshot| std::cmp::Reverse(self.recent_card_sort_key(*snapshot)));
        let entries = snapshots
            .into_iter()
            .map(|snapshot| {
                self.recent_task_card_for_feed(
                    feed,
                    snapshot,
                    now,
                    indexes,
                    visible_user_question_owner,
                )
            })
            .collect::<Vec<_>>();
        let Some(cap) = feed.regular_card_cap() else {
            return entries;
        };
        let mut selected = Vec::with_capacity(entries.len());
        let mut done = Vec::new();
        let mut active_count = 0_usize;
        for entry in entries {
            match entry.card.section {
                DashboardCardSection::Active => {
                    if active_count < cap {
                        active_count += 1;
                        selected.push(entry);
                    }
                }
                DashboardCardSection::Done => done.push(entry),
                DashboardCardSection::Queued
                | DashboardCardSection::Git
                | DashboardCardSection::Favorite => selected.push(entry),
            }
        }
        done.sort_by_key(|entry| std::cmp::Reverse(entry.done_sort_key));
        let remaining = cap.saturating_sub(active_count);
        selected.extend(done.into_iter().take(remaining));
        selected
    }

    fn recent_card_sort_key(
        &self,
        snapshot: DashboardRecentCardSnapshot<'_>,
    ) -> DashboardTaskSortKey {
        let mut key = snapshot.sort_key();
        if let Some(record) = self.ask_for_task(snapshot.display.metadata.id) {
            key.updated_at = key.updated_at.max(record.updated_at);
            key.first_step_started_at = key.updated_at;
        }
        key
    }

    fn recent_task_card_for_feed(
        &self,
        feed: DashboardTaskFeed,
        snapshot: DashboardRecentCardSnapshot<'_>,
        now: OffsetDateTime,
        indexes: &DashboardTaskIndexes<'_>,
        visible_user_question_owner: Option<TaskCardSelection>,
    ) -> DashboardCardEntry {
        let replying = self
            .ask_for_task(snapshot.display.metadata.id)
            .is_some_and(|r| r.status.is_running());
        let active_entry = indexes.active_for_run(snapshot.display.metadata.id);
        let active = active_entry.map(|(_, active)| active);
        let starting = active.is_some_and(|a| self.task_is_starting(a, Some(snapshot.display)));
        let base_section = if replying {
            DashboardCardSection::Active
        } else {
            dashboard_card_section_for_basis(
                snapshot.basis,
                feed.done(self, snapshot),
                indexes,
                starting,
            )
        };
        let git_queue_index = if !replying
            && snapshot.basis.metadata.id == snapshot.parent.metadata.id
            && indexes.active_for_run(snapshot.basis.metadata.id).is_none()
            && task_delivery_status_ready(snapshot.parent.metadata.status)
        {
            self.task_outstanding_delivery_queue_entry(snapshot.parent)
                .map(|(_, index)| index)
        } else {
            None
        };
        let section = if git_queue_index.is_some() {
            DashboardCardSection::Git
        } else {
            base_section
        };
        let section = match section {
            DashboardCardSection::Done if snapshot.parent.metadata.favorite => {
                DashboardCardSection::Favorite
            }
            other => other,
        };
        let done = matches!(
            section,
            DashboardCardSection::Favorite | DashboardCardSection::Done
        );
        let hide_resume = feed.hides_resume(visible_user_question_owner, snapshot.action_selection);
        let mut actions = self.task_card_actions_for_feed(
            feed,
            snapshot.action_selection,
            snapshot.action_run,
            hide_resume,
        );
        if let Some(action) = actions
            .iter_mut()
            .find(|action| matches!(action, DashboardCardAction::Favorite(_)))
        {
            *action = DashboardCardAction::Favorite(snapshot.parent.metadata.favorite);
        }
        let show_progress = active.is_some()
            || replying
            || matches!(
                snapshot.display.metadata.status,
                TaskStatus::Running | TaskStatus::WaitingForUser
            );
        let progress = match active_entry {
            Some((task_key, active)) => Some((
                DashboardProgressSource::ActiveTask(task_key),
                &active.progress,
            )),
            None => self
                .ask_for_task(snapshot.display.metadata.id)
                .and_then(|chat| {
                    self.session_progress(chat.id)
                        .map(|p| (DashboardProgressSource::ChatSession(chat.id), p))
                }),
        };
        let mut aggregate_metadata = self
            .dashboard_card_aggregate_metadata(
                snapshot.parent,
                snapshot.display,
                now,
                active
                    .filter(|_| feed == DashboardTaskFeed::Dashboard)
                    .and_then(|active| {
                        self.dashboard_rate_limit_metadata(active, Some(snapshot.display))
                    }),
                indexes,
            )
            .with_progress(progress);
        if !show_progress {
            aggregate_metadata.context = None;
        }
        let finish_time = self.recent_card_finish_time(snapshot, indexes);
        let (subtask_badge, subtask_badge_task_id) = dashboard_subtask_badge_and_target(
            snapshot.parent,
            snapshot.display,
            snapshot.basis.metadata.id == snapshot.parent.metadata.id,
        )
        .map(|(badge, task_id)| (Some(badge), Some(task_id)))
        .unwrap_or((None, None));
        let card = DashboardCard {
            selection: TaskCardSelection::Recent(snapshot.parent.metadata.id),
            section,
            name: self.projected_task_display_name(snapshot.parent),
            subtask_badge,
            subtask_badge_task_id,
            status: if replying {
                "RUNNING".into()
            } else if git_queue_index.is_some() {
                self.dashboard_status_text_for_task(snapshot.parent)
            } else if let Some(active) = active {
                self.dashboard_active_status_text(active, Some(snapshot.display), starting)
            } else {
                self.dashboard_status_text_for_task(snapshot.display)
            },
            status_color: Some(if replying || starting {
                self.palette.accent
            } else if git_queue_index.is_some() {
                self.dashboard_status_color_for_task(snapshot.parent)
            } else {
                self.dashboard_status_color_for_task(snapshot.display)
            }),
            labels: snapshot.display.metadata.labels.clone(),
            label_colors: {
                let parent_colors = task_label_colors_for_metadata(&snapshot.parent.metadata)
                    .cloned()
                    .or_else(|| {
                        subtask_parent_task(snapshot.parent, indexes).and_then(|grandparent| {
                            task_label_colors_for_metadata(&grandparent.metadata).cloned()
                        })
                    });
                task_label_colors_for_metadata(&snapshot.display.metadata)
                    .cloned()
                    .or(parent_colors)
                    .unwrap_or_default()
            },
            queue_presentation: self.task_delivery_queue_presentation_for_run(snapshot.parent),
            git_queue_index,
            task_id: Some(snapshot.display.metadata.id),
            action_selection: snapshot.action_selection,
            queued_active_fallback: false,
            aggregate_metadata,
            starting,
            waiting_for_user: active
                .is_some_and(|active| dashboard_waiting_for_user(active, Some(snapshot.display))),
            running: replying || snapshot.display.metadata.status == TaskStatus::Running,
            done,
            actions,
            steps: self.dashboard_step_summaries_for_task(snapshot.display),
        };
        DashboardCardEntry::with_done_tie_key(
            self.recent_card_sort_key(snapshot),
            snapshot.sort_key(),
            finish_time,
            card,
        )
    }

    fn recent_card_finish_time(
        &self,
        snapshot: DashboardRecentCardSnapshot<'_>,
        indexes: &DashboardTaskIndexes<'_>,
    ) -> OffsetDateTime {
        dashboard_recent_card_finish_time(self, snapshot, indexes)
    }

    fn dashboard_task_for_card(&self, card: &DashboardCard) -> Option<&RecentTask> {
        if matches!(card.selection, TaskCardSelection::Session(_)) {
            return None;
        }
        card.task_id
            .and_then(|task_id| self.recent_task(task_id))
            .or_else(|| match card.selection {
                TaskCardSelection::Active(task_key) => self
                    .active_tasks
                    .get(&task_key)
                    .and_then(|active| active.task_id)
                    .and_then(|task_id| self.recent_task(task_id)),
                TaskCardSelection::Recent(task_id) => self.recent_task(task_id),
                TaskCardSelection::Session(_) => None,
            })
    }

    fn dashboard_status_text_for_task(&self, run: &RecentTask) -> String {
        if let Some(status) = self
            .dashboard_task_projection(run)
            .and_then(|p| p.fix_status)
        {
            return status.to_owned();
        }
        if let Some(wait) = self
            .dashboard_task_projection(run)
            .and_then(|p| p.git_wait.as_ref())
        {
            return wait.split(" (").next().unwrap_or(wait).to_owned();
        }
        let status = self.task_status_label_for_task(run).to_uppercase();
        if run.metadata.serial && !matches!(run.metadata.status, TaskStatus::Completed) {
            format!("SERIAL {status}")
        } else {
            status
        }
    }

    pub(super) fn task_is_starting(&self, active: &ActiveTask, run: Option<&RecentTask>) -> bool {
        active.is_starting(run)
            && run
                .and_then(|run| self.dashboard_task_projection(run))
                .is_none_or(|projection| projection.git_wait.is_none())
    }

    fn separate_blocked_subtask_card(
        &self,
        run: &RecentTask,
        indexes: &DashboardTaskIndexes<'_>,
    ) -> bool {
        if run.metadata.status != TaskStatus::Blocked {
            return false;
        }
        if let Some((_, active)) = indexes.active_for_run(run.metadata.id)
            && self.task_is_starting(active, Some(run))
        {
            return false;
        }
        subtask_parent_task(run, indexes).is_none_or(|parent| {
            DashboardRecentCardSnapshot::new(parent, indexes)
                .display
                .metadata
                .id
                != run.metadata.id
        })
    }

    fn dashboard_active_status_text(
        &self,
        active: &ActiveTask,
        run: Option<&RecentTask>,
        starting: bool,
    ) -> String {
        if active.pending_limit_risk_confirmation.is_some() {
            return "WAITING FOR LIMIT CONFIRMATION".to_owned();
        }
        if starting {
            return if run.is_some_and(|run| run.metadata.serial) {
                "SERIAL STARTING"
            } else {
                "STARTING"
            }
            .into();
        }
        run.map_or_else(
            || "QUEUED".into(),
            |run| self.dashboard_status_text_for_task(run),
        )
    }

    fn dashboard_status_color_for_task(&self, run: &RecentTask) -> Color {
        self.palette.tone_color(self.task_status_tone_for_task(run))
    }

    fn dashboard_task_visible(
        &self,
        run: &RecentTask,
        now: OffsetDateTime,
        dashboard_max_age_hours: usize,
    ) -> bool {
        run.metadata.status != TaskStatus::Backlog
            && !self.dashboard_task_archived(run, now, dashboard_max_age_hours)
    }

    fn dashboard_task_archived(
        &self,
        run: &RecentTask,
        now: OffsetDateTime,
        dashboard_max_age_hours: usize,
    ) -> bool {
        if run.metadata.favorite || run.metadata.status != TaskStatus::Completed {
            return false;
        }
        if self.task_outstanding_delivery_queue_entry(run).is_some() {
            return false;
        }
        let archive_eligible = DeliveryChannel::from_metadata(&run.metadata).is_some()
            || !self.task_final_patch_ready(run);
        if !archive_eligible || dashboard_max_age_hours == 0 {
            return false;
        }
        let max_age = time::Duration::hours(dashboard_max_age_hours as i64);
        let mut activity = run.metadata.updated_at;
        if let Some(chat) = self.ask_for_task(run.metadata.id) {
            if chat.status.is_running() {
                return false;
            }
            activity = activity.max(chat.updated_at);
        }
        now > activity && now - activity > max_age
    }

    fn archived_resume_available(&self, run: &RecentTask) -> bool {
        archived_task_card_resume_action_available(run)
            || self.dashboard_task_projection(run).is_some_and(|p| {
                p.fix_status == Some("Ready to resume") && p.blocked_recovery.is_some()
            })
    }

    pub(in crate::tui) fn dashboard_task_card_resume_action_available(
        &self,
        run: &RecentTask,
    ) -> bool {
        if task_non_blocked_resume_action_available(run) {
            return true;
        }
        if let Some(projection) = self.dashboard_task_projection(run) {
            return projection.blocked_recovery.is_some();
        }
        false
    }

    pub(in crate::tui) fn actionable_blocked_task_recovery_in_memory(
        &self,
        run: &RecentTask,
    ) -> Option<ActionableBlockedTaskRecovery> {
        if let Some(projection) = self.dashboard_task_projection(run) {
            return projection.blocked_recovery.clone();
        }
        None
    }

    fn dashboard_recent_task_done(&self, run: &RecentTask) -> bool {
        if run.metadata.status != TaskStatus::Completed {
            return false;
        }
        if self.task_has_visible_apply_queue_action_for_card(run)
            || self.task_delivery_action_available_in_tui(run)
        {
            return false;
        }
        true
    }

    fn dashboard_actions_for_active(
        &self,
        active: &ActiveTask,
        run: Option<&RecentTask>,
        hide_resume: bool,
        starting: bool,
    ) -> Vec<DashboardCardAction> {
        if !starting
            && let Some(run) = run
            && run.metadata.status == TaskStatus::Blocked
        {
            return self.task_card_actions_for_feed(
                DashboardTaskFeed::Dashboard,
                TaskCardSelection::Recent(run.metadata.id),
                run,
                hide_resume,
            );
        }
        let mut actions = Vec::new();
        if let Some(run) = run {
            actions.push(DashboardCardAction::Favorite(run.metadata.favorite));
        }
        if !hide_resume && active.task_id.is_some() && dashboard_waiting_for_user(active, run) {
            actions.push(DashboardCardAction::Resume);
        }
        actions.push(DashboardCardAction::Abort);
        actions
    }

    fn task_card_actions_for_feed(
        &self,
        feed: DashboardTaskFeed,
        selection: TaskCardSelection,
        run: &RecentTask,
        hide_resume: bool,
    ) -> Vec<DashboardCardAction> {
        if let TaskCardSelection::Active(task_key) = selection
            && let Some(active) = self.active_tasks.get(&task_key)
        {
            let starting = self.task_is_starting(active, Some(run));
            return self.dashboard_actions_for_active(active, Some(run), hide_resume, starting);
        }
        let mut actions = vec![DashboardCardAction::Favorite(run.metadata.favorite)];
        if self
            .ask_for_task(run.metadata.id)
            .is_some_and(|r| r.status.is_running())
        {
            if self.owns_workspace() {
                actions.push(DashboardCardAction::Abort);
            }
            return actions;
        }
        if feed.resume_action_available(self, run, hide_resume) {
            actions.push(DashboardCardAction::Resume);
        }
        if self.task_has_visible_apply_queue_action_for_card(run) {
            actions.push(DashboardCardAction::Queue);
        } else if self.task_delivery_action_available_in_tui(run) {
            actions.push(DashboardCardAction::Apply);
        }
        actions.push(DashboardCardAction::Cleanup);
        actions
    }

    fn dashboard_rate_limit_metadata(
        &self,
        active: &ActiveTask,
        run: Option<&RecentTask>,
    ) -> Option<DashboardAggregateMetadataPart> {
        let start = active.rate_limit_started_at?;
        (run.is_none() || dashboard_active_card_running(run)).then(|| {
            DashboardAggregateMetadataPart::rate_limit(self.icon_mode, start.elapsed().as_secs())
        })
    }

    fn dashboard_card_aggregate_metadata(
        &self,
        run: &RecentTask,
        display_run: &RecentTask,
        now: OffsetDateTime,
        idle: Option<DashboardAggregateMetadataPart>,
        indexes: &DashboardTaskIndexes<'_>,
    ) -> DashboardAggregateMetadata {
        if let Some(totals) = self.dashboard_group_totals(run, indexes, now) {
            return dashboard_aggregate_metadata(
                totals.elapsed,
                totals.cost.text(),
                idle,
                self.dashboard_task_context_window_compactions(display_run),
            );
        }
        let cost = self.dashboard_task_cost_summary(display_run).text();
        self.dashboard_task_aggregate_metadata_with_cost(display_run, now, idle, cost)
    }

    fn dashboard_task_projection(&self, run: &RecentTask) -> Option<&DashboardTaskProjection> {
        self.dashboard_task_projections.get(&run.metadata.id)
    }

    fn dashboard_task_cost_summary(&self, run: &RecentTask) -> DashboardCostSummary {
        let live_snapshots = self.live_acp_usage.snapshots();
        let mut summary = match (
            self.dashboard_task_projection(run),
            self.live_step_costs.get(&run.metadata.id),
        ) {
            (Some(projection), Some(live)) => {
                let mut total = DashboardCostSummary::default();
                let mut merge_step = |id: &str| {
                    if let Some(cost) = live.get(id) {
                        total.add_cost_result(cost.clone());
                    } else if let Some(step) = projection.steps.get(id) {
                        total.merge(DashboardCostSummary::from_projection(&step.cost));
                    }
                };
                if run.metadata.workflow_id == crate::workflows::PLAN_IMPLEMENT_REVIEW_WORKFLOW_ID {
                    dashboard_cost_step_ids(&run.metadata).for_each(merge_step);
                } else {
                    for id in projection.steps.keys() {
                        merge_step(id);
                    }
                }
                total
            }
            (Some(projection), None) => DashboardCostSummary::from_projection(&projection.cost),
            (None, _) => dashboard_task_cost_summary(run),
        };
        for chat in self.asks_for_task(run.metadata.id) {
            summary.merge(interactive_session_cost_summary_with_live(
                chat,
                &live_snapshots,
            ));
        }
        summary
    }

    fn dashboard_task_context_window_compactions(&self, run: &RecentTask) -> u64 {
        self.dashboard_task_projection(run).map_or_else(
            || dashboard_task_context_window_compactions(run),
            |projection| projection.context_window_compactions,
        )
    }

    fn dashboard_task_aggregate_metadata(
        &self,
        run: &RecentTask,
        now: OffsetDateTime,
        idle: Option<DashboardAggregateMetadataPart>,
        indexes: &DashboardTaskIndexes<'_>,
    ) -> DashboardAggregateMetadata {
        if let Some(totals) = self.dashboard_group_totals(run, indexes, now) {
            return dashboard_aggregate_metadata(
                totals.elapsed,
                totals.cost.text(),
                idle,
                self.dashboard_task_context_window_compactions(run),
            );
        }
        self.dashboard_task_aggregate_metadata_with_cost(
            run,
            now,
            idle,
            self.dashboard_task_cost_summary(run).text(),
        )
    }

    fn dashboard_elapsed_text(&self, run: &RecentTask, now: OffsetDateTime) -> String {
        if self.ask_for_task(run.metadata.id).is_some() {
            ask_elapsed_text(self, run, now)
        } else {
            dashboard_task_elapsed_text(run, now)
        }
    }

    fn dashboard_task_aggregate_metadata_with_cost(
        &self,
        run: &RecentTask,
        now: OffsetDateTime,
        idle: Option<DashboardAggregateMetadataPart>,
        cost: String,
    ) -> DashboardAggregateMetadata {
        dashboard_aggregate_metadata(
            self.dashboard_elapsed_text(run, now),
            cost,
            idle,
            self.dashboard_task_context_window_compactions(run),
        )
    }

    fn dashboard_step_summaries_for_task(&self, run: &RecentTask) -> Vec<DashboardStepSummary> {
        if let Some(chat) = self.ask_for_task(run.metadata.id) {
            let now = OffsetDateTime::now_utc();
            let mut summary = dashboard_step_summary(
                run,
                DashboardStepSelection {
                    id: "ask".into(),
                    historical_replan: false,
                },
                None,
                None,
                now,
            );
            if chat.status.is_running() {
                summary.state = interactive_session_step_state(chat.status);
            }
            summary.timer = Some(ask_elapsed_text(self, run, now));
            summary.cost = Some(self.dashboard_task_cost_summary(run).text());
            return vec![summary];
        }
        let projection = self.dashboard_task_projection(run);
        dashboard_step_summaries_for_task_with_projection(
            run,
            projection,
            self.live_step_costs.get(&run.metadata.id),
        )
    }

    /// Cumulative elapsed time and cost for a whole subtask group: the
    /// parent's initial planning, every child (including retries and
    /// superseded attempts), and the parent's final integration. The
    /// totals do not depend on which member task the card displays.
    fn dashboard_group_totals(
        &self,
        parent: &RecentTask,
        indexes: &DashboardTaskIndexes<'_>,
        now: OffsetDateTime,
    ) -> Option<DashboardGroupTotals> {
        if parent.metadata.plan_group().is_none()
            && !matches!(parent.metadata.kind, TaskKind::SubtaskGroup { .. })
        {
            return None;
        }
        let subtasks = parent.metadata.subtasks.as_ref()?;
        let mut members: Vec<&RecentTask> = Vec::with_capacity(subtasks.children.len() + 1);
        members.push(parent);
        for child in &subtasks.children {
            if let Some(child_run) = indexes.recent(child.task_id)
                && child_run.metadata.id != parent.metadata.id
            {
                members.push(child_run);
            }
        }
        let mut cost = DashboardCostSummary::default();
        for member in &members {
            cost.merge(self.dashboard_task_cost_summary(member));
        }
        Some(DashboardGroupTotals {
            elapsed: dashboard_group_elapsed_text(&members, indexes, now),
            cost,
        })
    }

    fn dashboard_subtask_detail_parent(&self, selection: TaskCardSelection) -> Option<&RecentTask> {
        let parent = match selection {
            TaskCardSelection::Recent(id) => self.recent_task(id),
            TaskCardSelection::Active(task_key) => self
                .active_tasks
                .get(&task_key)
                .and_then(|active| active.task_id)
                .and_then(|id| self.recent_task(id)),
            TaskCardSelection::Session(_) => None,
        }?;
        if parent.metadata.plan_group().is_none()
            && !matches!(parent.metadata.kind, TaskKind::SubtaskGroup { .. })
        {
            return None;
        }
        let subtasks = parent.metadata.subtasks.as_ref()?;
        (!subtasks.children.is_empty()).then_some(parent)
    }

    pub(in crate::tui) fn dashboard_subtask_parent_task_id(
        &self,
        selection: TaskCardSelection,
    ) -> Option<Uuid> {
        self.dashboard_subtask_detail_parent(selection)
            .map(|parent| parent.metadata.id)
    }

    pub(in crate::tui) fn dashboard_subtask_details(
        &self,
        parent_selection: TaskCardSelection,
        now: OffsetDateTime,
    ) -> Option<DashboardSubtaskDetails> {
        let parent = self.dashboard_subtask_detail_parent(parent_selection)?;
        let subtasks = parent.metadata.subtasks.as_ref()?;
        let indexes = DashboardTaskIndexes::new(self);
        let mut task_id_counts = BTreeMap::<Uuid, usize>::new();
        let mut index_counts = BTreeMap::<usize, usize>::new();
        for child in &subtasks.children {
            *task_id_counts.entry(child.task_id).or_default() += 1;
            *index_counts.entry(child.index).or_default() += 1;
        }
        let mut recent_id_counts = BTreeMap::<Uuid, usize>::new();
        for run in &self.recent_tasks {
            *recent_id_counts.entry(run.metadata.id).or_default() += 1;
        }
        let mut active_id_counts = BTreeMap::<Uuid, usize>::new();
        for active in self.active_tasks.values() {
            if let Some(task_id) = active.task_id {
                *active_id_counts.entry(task_id).or_default() += 1;
            }
        }
        let mut rows = Vec::with_capacity(subtask_group_total(subtasks.children.len()));
        for (position, child) in subtasks.children.iter().enumerate() {
            let title = subtask_detail_title(&child.title);
            let ambiguous = task_id_counts.get(&child.task_id).copied().unwrap_or(0) > 1
                || index_counts.get(&child.index).copied().unwrap_or(0) > 1
                || recent_id_counts.get(&child.task_id).copied().unwrap_or(0) > 1
                || active_id_counts.get(&child.task_id).copied().unwrap_or(0) > 1
                || child.task_id == parent.metadata.id;
            let run = indexes.recent(child.task_id);
            let valid = !ambiguous
                && run.is_some_and(|run| {
                    subtask_detail_parent_link_matches(parent, subtasks, position, child, run)
                        && subtask_detail_plan_member_current(
                            parent, subtasks, position, child, run,
                        )
                });
            let Some(run) = run.filter(|_| valid) else {
                rows.push(DashboardSubtaskDetailRow {
                    task_id: child.task_id,
                    index: child.index,
                    title,
                    status: "Unavailable".to_owned(),
                    status_color: None,
                    cost: "—".to_owned(),
                    elapsed: "—".to_owned(),
                    completed: false,
                    started: false,
                    available: false,
                });
                continue;
            };
            let status = run.metadata.status;
            let starting = indexes
                .active_for_run(child.task_id)
                .is_some_and(|(_, active)| self.task_is_starting(active, Some(run)));
            let (text, status_color) = if starting {
                ("Starting".to_owned(), Some(self.palette.accent))
            } else {
                let base = dashboard_subtask_status_label(status);
                let step = dashboard_subtask_relevant_step(run);
                let text = match step {
                    Some(step) => format!("{base} · {step}"),
                    None => base.to_owned(),
                };
                let status_color =
                    Some(self.palette.tone_color(self.task_status_tone_for_task(run)));
                (text, status_color)
            };
            let started = dashboard_subtask_execution_started(run);
            let (cost, elapsed) = if started {
                let cost = self.dashboard_task_cost_summary(run).text();
                let elapsed = self.dashboard_elapsed_text(run, now);
                (cost, elapsed)
            } else {
                ("—".to_owned(), "—".to_owned())
            };
            rows.push(DashboardSubtaskDetailRow {
                task_id: child.task_id,
                index: child.index,
                title,
                status: text,
                status_color,
                cost,
                elapsed,
                completed: status == TaskStatus::Completed,
                started,
                available: true,
            });
        }
        // The parent is the final task, after every child. It counts as
        // complete only when its own status is Completed, and it stays
        // visible (with `—` metrics) even without execution output.
        let parent_status = parent.metadata.status;
        let parent_starting = indexes
            .active_for_run(parent.metadata.id)
            .is_some_and(|(_, active)| self.task_is_starting(active, Some(parent)));
        let (parent_text, parent_status_color) = if parent_starting {
            ("Starting".to_owned(), Some(self.palette.accent))
        } else {
            let parent_base = dashboard_subtask_status_label(parent_status);
            let parent_text = match dashboard_subtask_relevant_step(parent) {
                Some(step) => format!("{parent_base} · {step}"),
                None => parent_base.to_owned(),
            };
            (
                parent_text,
                Some(
                    self.palette
                        .tone_color(self.task_status_tone_for_task(parent)),
                ),
            )
        };
        let parent_started = dashboard_subtask_execution_started(parent);
        let (parent_cost, parent_elapsed) = if parent_started {
            let cost = self.dashboard_task_cost_summary(parent).text();
            let elapsed = self.dashboard_elapsed_text(parent, now);
            (cost, elapsed)
        } else {
            ("—".to_owned(), "—".to_owned())
        };
        rows.push(DashboardSubtaskDetailRow {
            task_id: parent.metadata.id,
            index: subtask_group_total(subtasks.children.len()),
            title: subtask_detail_title(&format!(
                "Parent · {}",
                self.projected_task_display_name(parent)
            )),
            status: parent_text,
            status_color: parent_status_color,
            cost: parent_cost,
            elapsed: parent_elapsed,
            completed: parent_status == TaskStatus::Completed,
            started: parent_started,
            available: true,
        });
        let completed = rows
            .iter()
            .filter(|row| row.available && row.completed)
            .count();
        let total = rows.len();
        Some(DashboardSubtaskDetails {
            completed,
            total,
            rows,
        })
    }

    pub(in crate::tui) fn dashboard_subtask_activation_allowed(
        &self,
        parent_selection: TaskCardSelection,
        child_id: Uuid,
        now: OffsetDateTime,
    ) -> bool {
        self.dashboard_subtask_details(parent_selection, now)
            .is_some_and(|details| details.row(child_id).is_some_and(|row| row.started))
    }

    pub(super) fn resolved_task_card_selection(&self) -> Option<TaskCardSelection> {
        match self.selected_task_card {
            Some(TaskCardSelection::Active(task_key))
                if self.active_tasks.contains_key(&task_key) =>
            {
                Some(TaskCardSelection::Active(task_key))
            }
            Some(TaskCardSelection::Recent(task_id)) if self.recent_task(task_id).is_some() => {
                Some(TaskCardSelection::Recent(task_id))
            }
            Some(TaskCardSelection::Session(session_id))
                if self
                    .interactive_sessions
                    .iter()
                    .any(|record| record.id == session_id) =>
            {
                Some(TaskCardSelection::Session(session_id))
            }
            _ => None,
        }
    }

    pub(super) fn plan_child_key(&mut self, code: KeyCode) -> bool {
        let id = match self.resolved_task_card_selection() {
            Some(TaskCardSelection::Recent(id)) => id,
            Some(TaskCardSelection::Active(key)) => {
                match self.active_tasks.get(&key).and_then(|a| a.task_id) {
                    Some(id) => id,
                    None => return false,
                }
            }
            _ => return false,
        };
        let Some(run) = self.recent_task(id) else {
            return false;
        };
        let parent = run
            .metadata
            .parent_subtask
            .as_ref()
            .map_or(id, |p| p.parent_task_id);
        let Some(s) = self
            .recent_task(parent)
            .and_then(|r| r.metadata.subtasks.as_ref())
        else {
            return false;
        };
        let Some(g) = s.workflow.as_ref() else {
            return false;
        };
        let n = s.children.len();
        if n == 0 {
            return false;
        }
        let index = self
            .selected_plan_child
            .filter(|(p, _)| *p == parent)
            .map_or(g.results.len(), |(_, i)| i)
            .min(n - 1);
        match code {
            KeyCode::Up | KeyCode::Down => {
                let i = if code == KeyCode::Up {
                    (index + n - 1) % n
                } else {
                    (index + 1) % n
                };
                self.status_message = Some(format!(
                    "Subtask {}/{}  {}  Alt+Enter opens output, Alt+R retries",
                    i + 1,
                    n,
                    s.children[i].title
                ));
                self.selected_plan_child = Some((parent, i));
            }
            KeyCode::Enter => {
                self.open_dashboard_task_output_tab(s.children[index].task_id);
            }
            KeyCode::Char('r' | 'R') => {
                if g.phase == crate::artifacts::GroupPhase::Executing
                    && let Some(result) = g.results.get(index)
                {
                    self.confirmation = Some((
                        format!(
                            "Retry {}? Interrupt and archive subtask {} and all later work through {}.",
                            s.children[index].title,
                            index + 1,
                            n
                        ),
                        ConfirmAction::RetryPlanChild {
                            parent,
                            result: Box::new(result.clone()),
                        },
                    ));
                } else {
                    self.error_message =
                        Some("Subtask retry requires a published result before integration".into())
                }
            }
            _ => return false,
        }
        true
    }

    fn selected_dashboard_action_selection(&self) -> Option<TaskCardSelection> {
        let selection = self.resolved_task_card_selection()?;
        self.dashboard_cards()
            .into_iter()
            .find(|card| card.selection == selection)
            .map(|card| card.action_selection)
            .or(Some(selection))
    }

    fn selected_archived_action_selection(&self) -> Option<TaskCardSelection> {
        let selection = self.resolved_archived_task_card_selection()?;
        self.archived_task_cards()
            .into_iter()
            .find(|card| card.selection == selection)
            .map(|card| card.action_selection)
            .or(Some(selection))
    }

    pub(super) fn move_dashboard_selection(&mut self, delta: isize) {
        self.move_task_card_selection(TaskDetailHitScope::Dashboard, delta);
    }

    pub(super) fn move_dashboard_selection_horizontal(&mut self, delta: isize) {
        self.move_task_card_selection_by(TaskDetailHitScope::Dashboard, delta);
    }

    pub(super) fn move_archived_tasks_selection(&mut self, delta: isize) {
        self.move_task_card_selection(TaskDetailHitScope::ArchivedTasks, delta);
    }

    pub(super) fn move_archived_tasks_selection_horizontal(&mut self, delta: isize) {
        self.move_task_card_selection_by(TaskDetailHitScope::ArchivedTasks, delta);
    }

    fn move_task_card_selection(&mut self, scope: TaskDetailHitScope, delta: isize) {
        let cards = self.task_cards_for_scope(scope);
        if cards.is_empty() {
            self.clear_task_card_selection(scope);
            self.set_task_card_scroll(scope, 0);
            return;
        }
        let current = self
            .selected_task_card_for_scope(scope)
            .and_then(|selection| cards.iter().position(|card| card.selection == selection))
            .unwrap_or(0);
        if let Some(next) = self.task_card_visual_neighbor_index(scope, current, cards.len(), delta)
        {
            self.select_task_card_index(scope, &cards, next);
            return;
        }
        let columns = self.task_card_columns(scope).max(1) as isize;
        let delta = if delta >= 0 { columns } else { -columns };
        self.move_task_card_selection_by(scope, delta);
    }

    fn move_task_card_selection_by(&mut self, scope: TaskDetailHitScope, delta: isize) {
        let cards = self.task_cards_for_scope(scope);
        if cards.is_empty() {
            self.clear_task_card_selection(scope);
            self.set_task_card_scroll(scope, 0);
            return;
        }
        let current = self
            .selected_task_card_for_scope(scope)
            .and_then(|selection| cards.iter().position(|card| card.selection == selection))
            .unwrap_or(0);
        let next = move_dashboard_card_index(current, cards.len(), delta);
        self.select_task_card_index(scope, &cards, next);
    }

    fn select_task_card_index(
        &mut self,
        scope: TaskDetailHitScope,
        cards: &[DashboardCard],
        next: usize,
    ) {
        self.set_selected_task_card_for_scope(scope, Some(cards[next].selection));
        self.ensure_task_card_scroll_for_cards(scope, cards);
    }

    fn task_card_visual_neighbor_index(
        &self,
        scope: TaskDetailHitScope,
        current: usize,
        len: usize,
        delta: isize,
    ) -> Option<usize> {
        let rows = self.task_card_rows(scope);
        let centers = self.task_card_centers(scope);
        if delta == 0 || rows.len() != len || centers.len() != len {
            return None;
        }
        let current_row = *rows.get(current)?;
        let target_row = if delta > 0 {
            rows.iter().copied().filter(|row| *row > current_row).min()
        } else {
            rows.iter().copied().filter(|row| *row < current_row).max()
        };
        let Some(target_row) = target_row else {
            return Some(current);
        };
        let current_center = centers[current];
        let next = self
            .task_card_rows(scope)
            .iter()
            .enumerate()
            .filter(|(_, row)| **row == target_row)
            .min_by_key(|(index, _)| (centers[*index].abs_diff(current_center), *index))
            .map(|(index, _)| index)
            .unwrap_or(current);
        Some(next)
    }

    fn ensure_task_card_selection(&mut self, scope: TaskDetailHitScope, cards: &[DashboardCard]) {
        if self
            .selected_task_card_for_scope(scope)
            .is_some_and(|selection| cards.iter().any(|card| card.selection == selection))
        {
            return;
        }
        let selection = cards.first().map(|card| card.selection);
        self.set_selected_task_card_for_scope(scope, selection);
        if selection.is_none() {
            self.set_task_card_scroll(scope, 0);
        }
    }

    pub(in crate::tui) fn select_task_card_in_scope(
        &mut self,
        scope: TaskDetailHitScope,
        selection: TaskCardSelection,
    ) {
        self.set_selected_task_card_for_scope(scope, Some(selection));
    }

    fn selected_task_card_for_scope(&self, scope: TaskDetailHitScope) -> Option<TaskCardSelection> {
        match scope {
            TaskDetailHitScope::Dashboard => self.selected_task_card,
            TaskDetailHitScope::ArchivedTasks => self.archived_task_card,
            TaskDetailHitScope::Tab => None,
        }
    }

    fn set_selected_task_card_for_scope(
        &mut self,
        scope: TaskDetailHitScope,
        selection: Option<TaskCardSelection>,
    ) {
        match scope {
            TaskDetailHitScope::Dashboard => self.selected_task_card = selection,
            TaskDetailHitScope::ArchivedTasks => self.archived_task_card = selection,
            TaskDetailHitScope::Tab => {}
        }
    }

    fn clear_task_card_selection(&mut self, scope: TaskDetailHitScope) {
        self.set_selected_task_card_for_scope(scope, None);
    }

    fn task_card_scroll(&self, scope: TaskDetailHitScope) -> usize {
        match scope {
            TaskDetailHitScope::Dashboard => self.dashboard_scroll,
            TaskDetailHitScope::ArchivedTasks => self.archived_tasks_scroll,
            TaskDetailHitScope::Tab => 0,
        }
    }

    fn set_task_card_scroll(&mut self, scope: TaskDetailHitScope, scroll: usize) {
        match scope {
            TaskDetailHitScope::Dashboard => self.dashboard_scroll = scroll,
            TaskDetailHitScope::ArchivedTasks => self.archived_tasks_scroll = scroll,
            TaskDetailHitScope::Tab => {}
        }
    }

    fn task_card_columns(&self, scope: TaskDetailHitScope) -> usize {
        match scope {
            TaskDetailHitScope::Dashboard => self.dashboard_columns,
            TaskDetailHitScope::ArchivedTasks => self.archived_tasks_columns,
            TaskDetailHitScope::Tab => 1,
        }
    }

    fn task_card_visible_rows(&self, scope: TaskDetailHitScope) -> usize {
        match scope {
            TaskDetailHitScope::Dashboard => self.dashboard_visible_rows,
            TaskDetailHitScope::ArchivedTasks => self.archived_tasks_visible_rows,
            TaskDetailHitScope::Tab => 1,
        }
    }

    fn task_card_rows(&self, scope: TaskDetailHitScope) -> &[usize] {
        match scope {
            TaskDetailHitScope::Dashboard => &self.dashboard_card_rows,
            TaskDetailHitScope::ArchivedTasks => &self.archived_tasks_card_rows,
            TaskDetailHitScope::Tab => &[],
        }
    }

    fn task_card_centers(&self, scope: TaskDetailHitScope) -> &[u16] {
        match scope {
            TaskDetailHitScope::Dashboard => &self.dashboard_card_centers,
            TaskDetailHitScope::ArchivedTasks => &self.archived_tasks_card_centers,
            TaskDetailHitScope::Tab => &[],
        }
    }

    fn set_task_card_grid_metrics(
        &mut self,
        scope: TaskDetailHitScope,
        cards: &[DashboardCard],
        grid: &DashboardGridLayout,
        area_height: u16,
        scroll: usize,
    ) {
        let visible_rows = grid.visible_rows_from_viewport(cards, scroll, area_height);
        let visible_cards = grid.visible_cards(cards, scroll, area_height);
        match scope {
            TaskDetailHitScope::Dashboard => {
                self.dashboard_columns = grid.max_columns;
                self.dashboard_card_rows = grid.card_rows.clone();
                self.dashboard_card_centers = grid.card_centers();
                self.dashboard_visible_rows = visible_rows;
                self.dashboard_visible_cards = visible_cards;
            }
            TaskDetailHitScope::ArchivedTasks => {
                self.archived_tasks_columns = grid.max_columns;
                self.archived_tasks_card_rows = grid.card_rows.clone();
                self.archived_tasks_card_centers = grid.card_centers();
                self.archived_tasks_visible_rows = visible_rows;
                self.archived_tasks_visible_cards = visible_cards;
            }
            TaskDetailHitScope::Tab => {}
        }
    }

    fn reset_task_card_grid_state(&mut self, scope: TaskDetailHitScope) {
        match scope {
            TaskDetailHitScope::Dashboard => {
                self.dashboard_scroll = 0;
                self.dashboard_columns = 1;
                self.dashboard_visible_cards = 1;
                self.dashboard_visible_rows = 1;
                self.dashboard_card_rows.clear();
                self.dashboard_card_centers.clear();
            }
            TaskDetailHitScope::ArchivedTasks => {
                self.archived_tasks_scroll = 0;
                self.archived_tasks_columns = 1;
                self.archived_tasks_visible_cards = 1;
                self.archived_tasks_visible_rows = 1;
                self.archived_tasks_card_rows.clear();
                self.archived_tasks_card_centers.clear();
            }
            TaskDetailHitScope::Tab => {}
        }
    }

    fn ensure_task_card_scroll_for_cards(
        &mut self,
        scope: TaskDetailHitScope,
        cards: &[DashboardCard],
    ) {
        if cards.is_empty() {
            self.set_task_card_scroll(scope, 0);
            return;
        }
        let selected = self
            .selected_task_card_for_scope(scope)
            .and_then(|selection| cards.iter().position(|card| card.selection == selection))
            .unwrap_or(0);
        let rows = self.task_card_rows(scope).to_vec();
        let scroll = self.task_card_scroll(scope);
        let Some(selected_row) = rows.get(selected).copied() else {
            let columns = self.task_card_columns(scope).max(1);
            let selected_row = selected / columns;
            let visible_rows = self.task_card_visible_rows(scope).max(1);
            let mut next_scroll = scroll;
            if selected_row < next_scroll {
                next_scroll = selected_row;
            } else if selected_row >= next_scroll.saturating_add(visible_rows) {
                next_scroll = selected_row.saturating_add(1).saturating_sub(visible_rows);
            }
            let row_count = cards.len().div_ceil(columns);
            next_scroll = next_scroll.min(row_count.saturating_sub(visible_rows));
            self.set_task_card_scroll(scope, next_scroll);
            return;
        };
        let visible_rows = self.task_card_visible_rows(scope).max(1);
        let mut next_scroll = scroll;
        if selected_row < next_scroll {
            next_scroll = selected_row;
        } else if selected_row >= next_scroll.saturating_add(visible_rows) {
            next_scroll = selected_row.saturating_add(1).saturating_sub(visible_rows);
        }
        let row_count = rows
            .iter()
            .copied()
            .max()
            .map(|row| row.saturating_add(1))
            .unwrap_or(1);
        next_scroll = next_scroll.min(row_count.saturating_sub(visible_rows));
        self.set_task_card_scroll(scope, next_scroll);
    }

    fn render_scroll_for_task_card_grid(
        &mut self,
        scope: TaskDetailHitScope,
        cards: &[DashboardCard],
        grid: &DashboardGridLayout,
        area_height: u16,
    ) -> usize {
        if cards.is_empty() {
            self.set_task_card_scroll(scope, 0);
            return 0;
        }
        let selected = self
            .selected_task_card_for_scope(scope)
            .and_then(|selection| cards.iter().position(|card| card.selection == selection))
            .unwrap_or(0);
        let Some(selected_row) = grid.card_rows.get(selected).copied() else {
            self.ensure_task_card_scroll_for_cards(scope, cards);
            return self.task_card_scroll(scope);
        };
        let row_count = grid.row_heights.len().max(1);
        let stored_scroll = self.task_card_scroll(scope);
        let mut scroll = stored_scroll.min(row_count.saturating_sub(1));
        let mut shifted = false;
        if selected_row < scroll {
            scroll = selected_row;
            shifted = true;
        }
        while selected_row
            >= scroll.saturating_add(grid.visible_rows_from_viewport(cards, scroll, area_height))
            && scroll < selected_row
        {
            scroll = scroll.saturating_add(1);
            shifted = true;
        }
        scroll = scroll.min(row_count.saturating_sub(1));
        if shifted {
            self.set_task_card_scroll(scope, scroll);
        }
        scroll
    }

    pub(super) fn open_selected_dashboard_task(&mut self) {
        if let Some(selection) = self.resolved_task_card_selection() {
            self.open_task_card_selection(selection);
        }
    }

    pub(super) fn open_selected_archived_task(&mut self) {
        if let Some(selection) = self.resolved_archived_task_card_selection() {
            self.open_task_card_selection(selection);
        }
    }

    pub(super) fn open_dashboard_step_output(
        &mut self,
        selection: TaskCardSelection,
        step_index: usize,
    ) {
        self.open_task_card_step_output(TaskDetailHitScope::Dashboard, selection, step_index);
    }

    pub(super) fn open_archived_step_output(
        &mut self,
        selection: TaskCardSelection,
        step_index: usize,
    ) {
        self.open_task_card_step_output(TaskDetailHitScope::ArchivedTasks, selection, step_index);
    }

    fn open_task_card_step_output(
        &mut self,
        scope: TaskDetailHitScope,
        selection: TaskCardSelection,
        step_index: usize,
    ) {
        if let TaskCardSelection::Session(session_id) = selection {
            self.select_task_card_in_scope(scope, selection);
            self.open_interactive_session_card(session_id);
            return;
        }
        let Some(run) = self.task_card_step_output_run(selection) else {
            return;
        };
        let task_id = run.metadata.id;
        let steps = dashboard_step_selection(run);
        let grouped = is_dashboard_rework_group_target(step_index);
        let group_range = grouped
            .then(|| dashboard_rework_group_range(&run.metadata, &steps, step_index))
            .flatten();
        if grouped && group_range.is_none() {
            return;
        }
        if let Some(rendered) = self
            .layout
            .dashboard_step_targets
            .iter()
            .find(|target| target.scope == scope && target.selection == selection)
        {
            let same_step = if grouped {
                rendered.steps == steps
                    && group_range.as_ref().is_some_and(|range| {
                        rendered
                            .rework_groups
                            .iter()
                            .any(|group| group.target == step_index && &group.range == range)
                    })
            } else {
                rendered.steps.get(step_index) == steps.get(step_index)
            };
            if rendered.task_id != task_id || !same_step {
                return;
            }
        }
        let step_id = if grouped {
            "rework"
        } else if let Some(step) = steps.get(step_index) {
            &step.id
        } else {
            return;
        };
        self.select_task_card_in_scope(scope, selection);
        let Some(run) = self.recent_task(task_id) else {
            return;
        };
        if grouped {
            let range = group_range.expect("validated rework group range");
            let mut dialog = CompletionResultDialog::for_step(
                run,
                step_id,
                None,
                Some(TaskCardDialogOwner { scope, selection }),
            );
            let rows = self
                .dashboard_step_summaries_for_task(run)
                .into_iter()
                .skip(range.start)
                .take(range.end.saturating_sub(range.start))
                .filter_map(|summary| {
                    let round = summary.rework?;
                    Some(format!(
                        "{} · {:?} · {:?} · {} · {}",
                        summary.label,
                        round.trigger,
                        summary.state.step_status,
                        summary.timer.unwrap_or_default(),
                        summary.cost.unwrap_or_default()
                    ))
                })
                .collect::<Vec<_>>();
            dialog.result = CompletionResult::Markdown(rows.join("\n\n"));
            self.show_step_preview(dialog);
        } else if let Some(step) = run.metadata.step(step_id)
            && step.status == crate::artifacts::StepStatus::Completed
        {
            let execution = run.metadata.latest_step_execution(step_id);
            let usage = self.execution_usage_map(run.metadata.id);
            let dialog = CompletionResultDialog::for_step_with_usage(
                run,
                step_id,
                execution,
                Some(TaskCardDialogOwner { scope, selection }),
                &usage,
            );
            self.show_step_preview(dialog);
        } else {
            self.open_dashboard_task_step_output_tab(run.metadata.id, step_id);
        }
    }

    pub(super) fn toggle_selected_dashboard_favorite(&mut self) {
        if let Some(selection) = self.resolved_task_card_selection() {
            self.toggle_task_favorite_selection(TaskDetailHitScope::Dashboard, selection);
        } else {
            self.error_message = Some("select a task with loaded metadata".to_owned());
        }
    }

    pub(super) fn toggle_selected_archived_task_favorite(&mut self) {
        if let Some(selection) = self.resolved_archived_task_card_selection() {
            self.toggle_task_favorite_selection(TaskDetailHitScope::ArchivedTasks, selection);
        } else {
            self.error_message = Some("select a task with loaded metadata".to_owned());
        }
    }

    fn toggle_task_favorite_selection(
        &mut self,
        scope: TaskDetailHitScope,
        selection: TaskCardSelection,
    ) {
        if !self.ensure_workspace_owner("toggle favorites") {
            return;
        }
        let Some(feed) = DashboardTaskFeed::from_scope(scope) else {
            return;
        };
        let before = self.task_cards_for_feed(feed);
        if let TaskCardSelection::Session(session_id) = selection {
            match toggle_interactive_session_favorite(&self.state_dir, session_id) {
                Ok(persisted) => {
                    if let Some(record) = self
                        .interactive_sessions
                        .iter_mut()
                        .find(|record| record.id == session_id)
                    {
                        record.favorite = persisted.favorite;
                    }
                    self.dashboard_frame_cache.clear();
                    self.invalidate_task_dashboard_projection(None);
                    self.interactive_session_warning = None;
                    let state = if persisted.favorite {
                        "favorited"
                    } else {
                        "unfavorited"
                    };
                    self.status_message = Some(format!("interactive session {session_id} {state}"));
                    self.restore_selection_after_favorite_toggle(scope, feed, selection, &before);
                }
                Err(error) => {
                    self.error_message = Some(format!("{error:#}"));
                    self.interactive_session_warning =
                        Some(format!("Interactive session save failed: {error:#}"));
                }
            }
            return;
        }
        let Some(task_id) = self.task_id_for_task_card_selection(selection) else {
            self.error_message = Some("task metadata is not available yet".to_owned());
            return;
        };
        match self.toggle_task_favorite(task_id) {
            Ok(metadata) => {
                self.refresh_tasks();
                self.dashboard_frame_cache.clear();
                self.restore_selection_after_favorite_toggle(scope, feed, selection, &before);
                let state = if metadata.favorite {
                    "favorited"
                } else {
                    "unfavorited"
                };
                self.status_message = Some(format!("task {task_id} {state}"));
            }
            Err(error) => self.error_message = Some(format!("{error:#}")),
        }
    }

    fn restore_selection_after_favorite_toggle(
        &mut self,
        scope: TaskDetailHitScope,
        feed: DashboardTaskFeed,
        selection: TaskCardSelection,
        before: &[DashboardCard],
    ) {
        let after = self.task_cards_for_feed(feed);
        let index = before
            .iter()
            .position(|card| card.selection == selection)
            .unwrap_or(0);
        let selected = after
            .iter()
            .find(|card| card.selection == selection)
            .or_else(|| after.get(index))
            .or_else(|| after.last())
            .map(|card| card.selection);
        self.set_selected_task_card_for_scope(scope, selected);
    }

    fn task_id_for_task_card_selection(&self, selection: TaskCardSelection) -> Option<Uuid> {
        match selection {
            TaskCardSelection::Active(task_key) => self
                .active_tasks
                .get(&task_key)
                .and_then(|active| active.task_id),
            TaskCardSelection::Recent(task_id) => Some(task_id),
            TaskCardSelection::Session(_) => None,
        }
    }

    fn toggle_task_favorite(&self, task_id: Uuid) -> Result<TaskMetadata> {
        let store = ArtifactStore::find_from(&self.state_dir, task_id)?;
        store.toggle_favorite()
    }

    fn task_card_step_output_run(&self, selection: TaskCardSelection) -> Option<&RecentTask> {
        match selection {
            TaskCardSelection::Active(task_key) => self
                .active_tasks
                .get(&task_key)
                .and_then(|active| active.task_id)
                .and_then(|task_id| self.recent_task(task_id)),
            TaskCardSelection::Recent(task_id) => {
                let indexes = DashboardTaskIndexes::new(self);
                let parent = self.recent_task(task_id)?;
                Some(DashboardRecentCardSnapshot::new(parent, &indexes).display)
            }
            TaskCardSelection::Session(_) => None,
        }
    }

    pub(super) fn open_selected_dashboard_terminal(&mut self) {
        self.open_selected_dashboard_task();
    }

    pub(super) fn open_selected_archived_terminal(&mut self) {
        self.open_selected_archived_task();
    }

    fn move_card_to_front(
        &mut self,
        selection: TaskCardSelection,
        launch: queue_order::Launch,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
    ) -> Result<()> {
        let cards = self.dashboard_cards();
        let selection_matches_launch = match selection {
            TaskCardSelection::Recent(id) => id == launch.task_id,
            TaskCardSelection::Active(key) => {
                self.active_tasks
                    .get(&key)
                    .and_then(|active| active.task_id)
                    == Some(launch.task_id)
            }
            TaskCardSelection::Session(_) => false,
        };
        let card_index = cards
            .iter()
            .position(|card| card.action_selection == selection)
            .or_else(|| {
                selection_matches_launch.then(|| {
                    cards
                        .iter()
                        .position(|card| card.task_id == Some(launch.task_id))
                })?
            });
        let card_index = card_index.context("this queued launch is no longer available")?;
        let card = &cards[card_index];
        let has_move_action = card
            .actions
            .contains(&DashboardCardAction::MoveToFront(launch));
        if !has_move_action {
            let first_queued = cards
                .iter()
                .position(|card| card.section == DashboardCardSection::Queued);
            if first_queued == Some(card_index) && card.task_id == Some(launch.task_id) {
                let task = card
                    .task_id
                    .and_then(|id| self.recent_task(id))
                    .context("this queued launch is no longer available")?;
                if self.queued_launch(task) == Some(launch)
                    && self.validate_queued_launch(task)? == launch
                {
                    self.status_message = Some(format!("{} is already at the front", card.name));
                    return Ok(());
                }
            }
            bail!("this queued launch is no longer available");
        }
        let displayed: Vec<_> = cards.iter().filter_map(|card| card.task_id).collect();
        let count = self.promote_launch(launch, &displayed)?;
        if count.is_some() {
            self.try_start_queued_tasks(app_tx);
        }
        self.dashboard_frame_cache.clear();
        self.dashboard_scroll = 0;
        self.selected_task_card = self
            .dashboard_cards()
            .iter()
            .find(|card| card.task_id == Some(launch.task_id))
            .map(|card| card.selection);
        let name = &card.name;
        self.status_message = Some(match count {
            None => format!("{name} is already at the front"),
            Some(0) => format!("Moved {name} to the front"),
            Some(1) => format!("Moved {name} and 1 prerequisite to the front"),
            Some(n) => format!("Moved {name} and {n} prerequisites to the front"),
        });
        Ok(())
    }

    pub(super) fn activate_dashboard_card_action(
        &mut self,
        selection: TaskCardSelection,
        action: DashboardCardAction,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
    ) {
        if !matches!(action, DashboardCardAction::MoveToFront(_)) {
            self.selected_task_card = Some(selection);
        }
        match action {
            DashboardCardAction::MoveToFront(launch) => {
                if let Err(error) = self.move_card_to_front(selection, launch, app_tx) {
                    self.error_message = Some(format!("Could not move to front: {error:#}"));
                }
            }
            DashboardCardAction::Favorite(_) => {
                self.toggle_task_favorite_selection(TaskDetailHitScope::Dashboard, selection)
            }
            DashboardCardAction::Abort => match selection {
                TaskCardSelection::Session(session_id) => {
                    self.confirm_abort_interactive_session(session_id)
                }
                _ => self.confirm_abort_run_selection(selection, true),
            },
            DashboardCardAction::Resume => self.resume_selected_dashboard_task(app_tx),
            DashboardCardAction::Apply => {
                self.confirm_apply_selected_run();
                self.start_queue_worker_if_needed(app_tx);
            }
            DashboardCardAction::Queue => self.open_queue_for_task_selection(selection),
            DashboardCardAction::Cleanup => self.confirm_cleanup_selected_run(),
        }
    }

    pub(super) fn activate_archived_task_card_action(
        &mut self,
        selection: TaskCardSelection,
        action: DashboardCardAction,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
    ) {
        self.archived_task_card = Some(selection);
        match action {
            DashboardCardAction::MoveToFront(_) => {}
            DashboardCardAction::Favorite(_) => {
                self.toggle_task_favorite_selection(TaskDetailHitScope::ArchivedTasks, selection)
            }
            DashboardCardAction::Abort => match selection {
                TaskCardSelection::Session(session_id) => {
                    self.confirm_abort_interactive_session(session_id)
                }
                _ => self.confirm_abort_run_selection(selection, false),
            },
            DashboardCardAction::Resume => self.resume_archived_task_selection(selection, app_tx),
            DashboardCardAction::Apply => {
                self.confirm_apply_run_selection(selection);
                self.start_queue_worker_if_needed(app_tx);
            }
            DashboardCardAction::Queue => self.open_queue_for_task_selection(selection),
            DashboardCardAction::Cleanup => self.confirm_cleanup_task_selection(selection),
        }
    }

    pub(super) fn confirm_abort_selected_dashboard_task(&mut self) {
        self.confirm_abort_selected_task_with_suppression(true);
    }

    fn confirm_abort_selected_task_with_suppression(
        &mut self,
        suppress_step_failure_dialog_on_finish: bool,
    ) {
        if let Some(selection) = self.selected_dashboard_action_selection() {
            self.confirm_abort_run_selection(selection, suppress_step_failure_dialog_on_finish);
        } else {
            self.error_message = Some("selected task is not active".to_owned());
        }
    }

    fn confirm_abort_run_selection(
        &mut self,
        selection: TaskCardSelection,
        suppress_step_failure_dialog_on_finish: bool,
    ) {
        if let TaskCardSelection::Active(task_key) = selection {
            if let Some(child) = self.active_tasks.get(&task_key).and_then(|a| a.task_id)
                && let Some(p) = self
                    .recent_task(child)
                    .and_then(|t| t.metadata.parent_subtask.as_ref())
                    .filter(|p| p.workflow.is_some())
            {
                self.confirmation = Some((
                    format!(
                        "Stop the group and interrupt subtask {}/{}? Resume the parent to continue.",
                        p.index, p.total
                    ),
                    ConfirmAction::StopPlanChild {
                        parent: p.parent_task_id,
                        child,
                        task_key,
                    },
                ));
                return;
            }
            self.confirmation = Some((
                "Abort this active task? Metadata, logs, artifacts, patches, and worktrees will remain."
                    .to_owned(),
                ConfirmAction::AbortTask {
                    task_key,
                    suppress_step_failure_dialog_on_finish,
                },
            ));
        } else if let TaskCardSelection::Recent(id) = selection
            && let Some(session) = self.ask_for_task(id)
            && session.status.is_running()
        {
            self.confirm_abort_interactive_session(session.id);
        } else if let TaskCardSelection::Session(session_id) = selection {
            self.confirm_abort_interactive_session(session_id);
        } else {
            self.error_message = Some("selected task is not active".to_owned());
        }
    }

    fn confirm_abort_interactive_session(&mut self, session_id: Uuid) {
        if let Some(id) = self
            .interactive_sessions
            .iter()
            .find(|r| r.id == session_id)
            .and_then(|r| r.live_tab_id)
            && self.confirm_acp_stop(id)
        {
            return;
        }
        self.confirmation = Some((
            "Abort this interactive session?".to_owned(),
            ConfirmAction::AbortInteractiveSession { session_id },
        ));
    }

    pub(super) fn selected_dashboard_task_has_prompt(&self) -> bool {
        self.selected_dashboard_action_selection()
            .and_then(|selection| self.dashboard_resume_task_id_for_selection(selection))
            .and_then(|task_id| self.pending_workflow_prompt(task_id))
            .is_some()
    }

    pub(super) fn resume_selected_dashboard_task(
        &mut self,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
    ) {
        let Some(selection) = self.selected_dashboard_action_selection() else {
            self.error_message =
                Some("select a stopped, failed, waiting, or reworkable blocked task".to_owned());
            return;
        };
        self.resume_dashboard_task_selection(selection, app_tx);
    }

    pub(super) fn resume_selected_archived_task(
        &mut self,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
    ) {
        let Some(selection) = self.selected_archived_action_selection() else {
            self.error_message =
                Some("select a stopped, failed, waiting, or reworkable blocked task".to_owned());
            return;
        };
        self.resume_archived_task_selection(selection, app_tx);
    }

    fn resume_dashboard_task_selection(
        &mut self,
        selection: TaskCardSelection,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
    ) {
        let Some(task_id) = self.dashboard_resume_task_id_for_selection(selection) else {
            self.error_message =
                Some("select a stopped, failed, waiting, or reworkable blocked task".to_owned());
            return;
        };
        if let Err(error) = self.resume_task_or_reopen_user_input(task_id, app_tx) {
            self.error_message = Some(format!("{error:#}"));
        }
    }

    fn resume_archived_task_selection(
        &mut self,
        selection: TaskCardSelection,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
    ) {
        let Some(task_id) = self.archived_resume_task_id_for_selection(selection) else {
            self.error_message = Some("select a stopped, failed, or waiting task".to_owned());
            return;
        };
        if let Err(error) = self.resume_task_or_reopen_user_input(task_id, app_tx) {
            self.error_message = Some(format!("{error:#}"));
        }
    }

    pub(super) fn confirm_apply_selected_run(&mut self) {
        let Some(selection) = self.selected_dashboard_action_selection() else {
            self.error_message = Some("select a completed task to deliver".to_owned());
            return;
        };
        self.confirm_apply_run_selection(selection);
    }

    pub(super) fn confirm_apply_selected_archived_task(&mut self) {
        let Some(selection) = self.selected_archived_action_selection() else {
            self.error_message = Some("select a completed task to deliver".to_owned());
            return;
        };
        self.confirm_apply_run_selection(selection);
    }

    fn confirm_apply_run_selection(&mut self, selection: TaskCardSelection) {
        let Some(task_id) = self.persisted_task_id_for_selection(selection) else {
            self.error_message = Some("select a completed task to deliver".to_owned());
            return;
        };
        let Some(run) = self.recent_task(task_id) else {
            return;
        };
        if self.task_has_outstanding_apply_item(task_id) {
            self.error_message = Some("task is already in the git queue".to_owned());
            return;
        }
        if !self.task_delivery_action_available_in_tui(run) {
            self.error_message = Some("selected task does not have a final patch ready".to_owned());
            return;
        }
        self.confirmation = Some((
            format!("Queue final patch application from task {task_id}?"),
            ConfirmAction::ApplyFinal { task_id },
        ));
    }

    pub(super) fn open_queue_for_selected_dashboard_task(&mut self) {
        let Some(selection) = self.selected_dashboard_action_selection() else {
            self.error_message = Some("select a task in the git queue".to_owned());
            return;
        };
        self.open_queue_for_task_selection(selection);
    }

    pub(super) fn open_queue_for_selected_archived_task(&mut self) {
        let Some(selection) = self.selected_archived_action_selection() else {
            self.error_message = Some("select a task in the git queue".to_owned());
            return;
        };
        self.open_queue_for_task_selection(selection);
    }

    fn open_queue_for_task_selection(&mut self, selection: TaskCardSelection) {
        let Some(task_id) = self.task_id_for_queue_action(selection) else {
            self.error_message = Some("select a task in the git queue".to_owned());
            return;
        };
        if !self.open_queue_tab_for_outstanding_task_delivery(task_id) {
            self.error_message = Some("select a task in the git queue".to_owned());
        }
    }

    pub(super) fn confirm_cleanup_selected_run(&mut self) {
        let Some(selection) = self.selected_dashboard_action_selection() else {
            self.error_message = Some("select a persisted task to clean up".to_owned());
            return;
        };
        self.confirm_cleanup_task_selection(selection);
    }

    pub(super) fn confirm_cleanup_selected_archived_task(&mut self) {
        let Some(selection) = self.selected_archived_action_selection() else {
            self.error_message = Some("select a persisted task to clean up".to_owned());
            return;
        };
        self.confirm_cleanup_task_selection(selection);
    }

    fn confirm_cleanup_task_selection(&mut self, selection: TaskCardSelection) {
        if let TaskCardSelection::Session(session_id) = selection {
            let Some(record) = self
                .interactive_sessions
                .iter()
                .find(|record| record.id == session_id)
            else {
                self.error_message = Some("select a persisted session to clean up".to_owned());
                return;
            };
            if !record.status.is_terminal() {
                self.error_message = Some("abort the running session before cleanup".to_owned());
                return;
            }
            self.confirmation = Some((
                "Confirm cleanup?".to_owned(),
                ConfirmAction::CleanupInteractiveSession { session_id },
            ));
            return;
        }
        let Some(task_id) = self.cleanup_task_id_for_selection(selection) else {
            self.error_message = Some("select a persisted task to clean up".to_owned());
            return;
        };
        self.confirmation = Some((
            "Confirm cleanup?".to_owned(),
            ConfirmAction::CleanupSelected { task_id },
        ));
    }

    fn open_task_card_selection(&mut self, selection: TaskCardSelection) {
        if let Some(task_id) = self.artifacts_task_id_for_selection(selection) {
            if let Some(ask) = self.ask_for_task(task_id).and_then(|r| r.ask.as_ref()) {
                self.continue_ask_execution(task_id, Some(ask.key.sequence));
            } else {
                let _ = self.open_dashboard_task_output_tab(task_id);
            }
            return;
        }
        if let TaskCardSelection::Session(session_id) = selection {
            self.open_interactive_session_card(session_id);
            return;
        }
        if let TaskCardSelection::Active(task_key) = selection {
            self.selected_task_card = Some(TaskCardSelection::Active(task_key));
            self.open_active_task_tab();
        }
    }

    fn resolved_archived_task_card_selection(&self) -> Option<TaskCardSelection> {
        match self.archived_task_card {
            Some(TaskCardSelection::Recent(task_id))
                if self
                    .archived_task_cards()
                    .iter()
                    .any(|card| card.selection == TaskCardSelection::Recent(task_id)) =>
            {
                Some(TaskCardSelection::Recent(task_id))
            }
            Some(TaskCardSelection::Session(session_id))
                if self
                    .archived_task_cards()
                    .iter()
                    .any(|card| card.selection == TaskCardSelection::Session(session_id)) =>
            {
                Some(TaskCardSelection::Session(session_id))
            }
            _ => None,
        }
    }

    fn persisted_task_id_for_selection(&self, selection: TaskCardSelection) -> Option<Uuid> {
        match selection {
            TaskCardSelection::Recent(task_id) => Some(task_id),
            TaskCardSelection::Active(_) => None,
            TaskCardSelection::Session(_) => None,
        }
    }

    fn artifacts_task_id_for_selection(&self, selection: TaskCardSelection) -> Option<Uuid> {
        match selection {
            TaskCardSelection::Recent(task_id) => Some(task_id),
            TaskCardSelection::Active(task_key) => self
                .active_tasks
                .get(&task_key)
                .and_then(|active| active.task_id),
            TaskCardSelection::Session(_) => None,
        }
    }

    fn task_id_for_queue_action(&self, selection: TaskCardSelection) -> Option<Uuid> {
        match selection {
            TaskCardSelection::Recent(task_id) => Some(task_id),
            TaskCardSelection::Active(task_key) => self
                .active_tasks
                .get(&task_key)
                .and_then(|active| active.task_id),
            TaskCardSelection::Session(_) => None,
        }
    }

    fn cleanup_task_id_for_selection(&self, selection: TaskCardSelection) -> Option<Uuid> {
        match selection {
            TaskCardSelection::Recent(task_id) => Some(task_id),
            TaskCardSelection::Active(task_key) => {
                let active = self.active_tasks.get(&task_key)?;
                let task_id = active.task_id?;
                let run = self.recent_task(task_id)?;
                (run.metadata.status == TaskStatus::Blocked
                    && !self.task_is_starting(active, Some(run)))
                .then_some(task_id)
            }
            TaskCardSelection::Session(_) => None,
        }
    }

    fn dashboard_resume_task_id_for_selection(&self, selection: TaskCardSelection) -> Option<Uuid> {
        match selection {
            TaskCardSelection::Recent(task_id) => self
                .recent_task(task_id)
                .filter(|run| self.dashboard_task_card_resume_action_available(run))
                .map(|run| run.metadata.id),
            TaskCardSelection::Active(task_key) => {
                let active = self.active_tasks.get(&task_key)?;
                let task_id = active.task_id?;
                if active.pending_live_question.is_some()
                    || !active.queued_live_questions.is_empty()
                {
                    return Some(task_id);
                }
                let run = self.recent_task(task_id)?;
                if self.task_is_starting(active, Some(run)) {
                    return None;
                }
                self.dashboard_task_card_resume_action_available(run)
                    .then_some(run.metadata.id)
            }
            TaskCardSelection::Session(_) => None,
        }
    }

    fn archived_resume_task_id_for_selection(&self, selection: TaskCardSelection) -> Option<Uuid> {
        match selection {
            TaskCardSelection::Recent(task_id) => self
                .recent_task(task_id)
                .filter(|run| self.archived_resume_available(run))
                .map(|run| run.metadata.id),
            TaskCardSelection::Active(_) => None,
            TaskCardSelection::Session(_) => None,
        }
    }

    fn dashboard_empty_message(&self) -> Option<String> {
        if self.recent_tasks.is_empty()
            && self.active_tasks.is_empty()
            && self.interactive_sessions.is_empty()
        {
            None
        } else if self.dashboard_max_age_hours == 0 {
            Some("No dashboard tasks".to_owned())
        } else {
            Some(format!(
                "No dashboard tasks in the last {}h",
                self.dashboard_max_age_hours
            ))
        }
    }

    fn task_card_empty_message(&self, scope: TaskDetailHitScope) -> String {
        match scope {
            TaskDetailHitScope::Dashboard => self.dashboard_empty_message().unwrap_or_default(),
            TaskDetailHitScope::ArchivedTasks => self.archived_tasks_empty_message(),
            TaskDetailHitScope::Tab => String::new(),
        }
    }

    fn archived_tasks_empty_message(&self) -> String {
        "No archived tasks".to_owned()
    }

    pub(super) fn refresh_queue(&mut self) {
        let store = self.queue_store();
        let owns_workspace = self.owns_workspace();
        let reconciliation_warning = if owns_workspace {
            match reconcile_pending_task_deliveries(&self.state_dir) {
                Ok(report) if !report.errors.is_empty() => Some(format!(
                    "Task delivery reconciliation reported {} error(s)",
                    report.errors.len()
                )),
                Ok(_) => None,
                Err(error) => Some(format!("Task delivery reconciliation failed: {error:#}")),
            }
        } else {
            None
        };
        self.refresh_queue_from_store(&store, reconciliation_warning);
    }

    #[cfg(test)]
    pub(super) fn refresh_queue_lightweight(&mut self) {
        let store = self.queue_store();
        self.refresh_queue_from_store(&store, None);
    }

    fn refresh_queue_from_store(&mut self, store: &QueueStore, leading_warning: Option<String>) {
        match store.list_items() {
            Ok(items) => {
                self.queue_items = items;
                let state = store.read_state().unwrap_or_default();
                self.queue_paused = state.paused;
                let eligible = queue_work_eligible(&self.queue_items, &state);
                self.queue_projection.publish_now(QueueProjectionSnapshot {
                    items: self.queue_items.clone(),
                    paused: self.queue_paused,
                    eligible,
                });
                self.dashboard_frame_cache.clear();
                if self.selected_queue_item >= self.queue_items.len() {
                    self.selected_queue_item = self.queue_items.len().saturating_sub(1);
                }
                self.queue_warning = leading_warning.or_else(|| {
                    first_queue_blocker(&self.queue_items)
                        .map(|blocker| queue_blocker_warning(&blocker, self.icon_mode))
                });
            }
            Err(error) => self.queue_warning = Some(format!("Queue refresh failed: {error:#}")),
        }
    }

    pub(super) fn start_queue_worker_if_needed(
        &mut self,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
    ) {
        if !self.ensure_workspace_owner("run the queue") {
            return;
        }
        if self.queue_worker_active || self.display_unavailable() {
            return;
        }
        let store = self.queue_store();
        let state = store.read_state().unwrap_or_else(|_| QueueState {
            paused: self.queue_paused,
            ..QueueState::default()
        });
        let eligible = store.has_eligible_queue_work()
            || queue_work_eligible(&self.queue_items, &state)
            || (!state.paused && has_runnable_pending_item(&self.queue_items));
        if !eligible {
            return;
        }
        if tokio::runtime::Handle::try_current().is_err() {
            return;
        }
        self.queue_worker_active = true;
        let display_unavailable = self.display_unavailable.clone();
        let base = self.state_dir.clone();
        let options = QueueExecutorOptions {
            remote_push_after_task_delivery: self.remote_push_after_task_delivery,
            stop_after_rework: true,
        };
        let tx = app_tx.clone();
        tokio::spawn(async move {
            let result = QueueExecutor::new(base, HarnessAdapterMap::real())
                .with_options(options)
                .drain_while(|| !display_unavailable.load(std::sync::atomic::Ordering::Acquire))
                .await
                .map_err(|error| format!("{error:#}"));
            let _ = tx.send(TuiMessage::QueueFinished { result });
        });
    }

    pub(super) fn retry_selected_queue_item(&mut self, app_tx: &mpsc::UnboundedSender<TuiMessage>) {
        if self
            .mutate_selected_queue_item(
                "select a queue item to retry",
                |store, item_id| store.retry_item(item_id),
                |item_id| format!("retry queued for {item_id}"),
            )
            .is_some()
        {
            self.start_queue_worker_if_needed(app_tx);
        }
    }

    pub(super) fn cancel_selected_queue_item(&mut self) {
        self.mutate_selected_queue_item(
            "select a queue item to cancel",
            |store, item_id| store.cancel_item(item_id),
            |item_id| format!("cancelled queue item {item_id}"),
        );
    }

    pub(super) fn confirm_selected_queue_item(&mut self) {
        self.mutate_selected_queue_item(
            "select a queue item",
            |store, item_id| store.confirm_item(item_id),
            |item_id| format!("confirmed queue item {item_id}"),
        );
    }

    fn mutate_selected_queue_item<F, M>(
        &mut self,
        missing_message: &str,
        mutate: F,
        success_message: M,
    ) -> Option<Uuid>
    where
        F: FnOnce(&QueueStore, Uuid) -> Result<QueueItem>,
        M: FnOnce(Uuid) -> String,
    {
        if !self.ensure_workspace_owner("mutate queue items") {
            return None;
        }
        let Some(item_id) = self.selected_queue_item_id() else {
            self.error_message = Some(missing_message.to_owned());
            return None;
        };
        match mutate(&self.queue_store(), item_id) {
            Ok(_) => {
                self.status_message = Some(success_message(item_id));
                self.refresh_queue();
                Some(item_id)
            }
            Err(error) => {
                self.error_message = Some(format!("{error:#}"));
                None
            }
        }
    }

    fn selected_queue_item_id(&self) -> Option<Uuid> {
        self.queue_items
            .get(self.selected_queue_item)
            .map(|item| item.id)
    }

    fn queue_store(&self) -> QueueStore {
        QueueStore::new(self.state_dir.clone())
    }

    fn push_dashboard_card_hit(
        &mut self,
        area: Rect,
        hit: ContentHitContext,
        card: &DashboardCard,
    ) {
        if area.width == 0 || area.height == 0 {
            return;
        }
        self.layout.main_content_hits.push(MainContentHit {
            pane_id: hit.pane_id,
            tab_id: hit.tab_id,
            scope: hit.scope,
            area,
            kind: MainContentHitKind::DashboardCard(card.selection),
        });
    }

    fn push_dashboard_subtask_badge_hit(
        &mut self,
        area: Rect,
        hit: ContentHitContext,
        card: &DashboardCard,
        badge: Option<&DashboardSubtaskBadgeRenderPart>,
        favorite: Option<&DashboardTitleFavoriteRenderPart>,
    ) {
        let Some(badge) = badge else {
            return;
        };
        let inner = inner_panel_rect(area);
        if inner.width == 0 || inner.height == 0 || badge.width == 0 {
            return;
        }
        let padding = DASHBOARD_CARD_HORIZONTAL_PADDING;
        let line_width = dashboard_card_content_line_width(inner.width);
        let title_right = inner
            .x
            .saturating_add(line_width)
            .min(inner.x.saturating_add(inner.width));
        let title_left = inner.x.saturating_add(padding);
        let x_offset = badge.x_offset.min(usize::from(u16::MAX)) as u16;
        let width = badge.width.min(usize::from(u16::MAX)) as u16;
        let x_start = inner
            .x
            .saturating_add(x_offset)
            .max(title_left)
            .min(inner.x.saturating_add(inner.width));
        let mut x_end = x_start.saturating_add(width).min(title_right);
        if let Some(favorite) = favorite {
            let favorite_start = inner
                .x
                .saturating_add(favorite.x_offset.min(usize::from(u16::MAX)) as u16);
            x_end = x_end.min(favorite_start);
        }
        let hit_width = x_end.saturating_sub(x_start);
        if hit_width == 0 {
            return;
        }
        // The badge's represented task: a child while it is displayed, or
        // the parent once every child has finished (position final).
        let child_id = card.subtask_badge_task_id;
        self.layout.main_content_hits.push(MainContentHit {
            pane_id: hit.pane_id,
            tab_id: hit.tab_id,
            scope: hit.scope,
            area: Rect {
                x: x_start,
                y: inner.y,
                width: hit_width,
                height: 1,
            },
            kind: MainContentHitKind::DashboardSubtaskBadge {
                selection: card.selection,
                child_id,
            },
        });
    }

    fn push_dashboard_card_text_body_hit(
        &mut self,
        area: Rect,
        hit: ContentHitContext,
        target: DashboardCardTextSelectionTarget,
        row_count: usize,
    ) {
        if area.width == 0 || area.height == 0 || row_count == 0 {
            return;
        }
        self.layout
            .dashboard_card_text_body_hits
            .push(DashboardCardTextBodyHit {
                pane_id: hit.pane_id,
                tab_id: hit.tab_id,
                target,
                area,
                row_count,
            });
    }

    fn push_dashboard_title_favorite_hit(
        &mut self,
        area: Rect,
        hit: ContentHitContext,
        card: &DashboardCard,
        favorite: Option<&DashboardTitleFavoriteRenderPart>,
    ) {
        let Some(favorite) = favorite else {
            return;
        };
        let inner = inner_panel_rect(area);
        if inner.width == 0 || inner.height == 0 {
            return;
        }
        let content_right = dashboard_card_content_right(inner);
        let x_offset = favorite.x_offset.min(usize::from(u16::MAX)) as u16;
        let width = favorite.width.min(usize::from(u16::MAX)) as u16;
        let x_start = inner.x.saturating_add(x_offset);
        if x_start >= content_right {
            return;
        }
        let hit_width = width.min(content_right.saturating_sub(x_start));
        if hit_width == 0 {
            return;
        }
        self.layout.main_content_hits.push(MainContentHit {
            pane_id: hit.pane_id,
            tab_id: hit.tab_id,
            scope: hit.scope,
            area: Rect {
                x: x_start,
                y: inner.y,
                width: hit_width,
                height: 1,
            },
            kind: MainContentHitKind::DashboardAction {
                selection: card.selection,
                action: favorite.action,
            },
        });
    }

    fn push_dashboard_action_hits(
        &mut self,
        area: Rect,
        hit: ContentHitContext,
        card: &DashboardCard,
        segments: &[DashboardActionSegment],
    ) {
        let inner = inner_panel_rect(area);
        let action_y = inner
            .y
            .saturating_add(dashboard_card_action_line_index() as u16);
        if action_y >= inner.y.saturating_add(inner.height) {
            return;
        }
        let content_right = dashboard_card_content_right(inner);
        for segment in segments {
            let x_offset = segment.x_offset.min(usize::from(u16::MAX)) as u16;
            let width = segment.width.min(usize::from(u16::MAX)) as u16;
            let x_start = inner.x.saturating_add(x_offset);
            if x_start >= content_right {
                break;
            }
            let hit_width = width.min(content_right.saturating_sub(x_start));
            if hit_width > 0 {
                let selection = if matches!(segment.action, DashboardCardAction::Favorite(_)) {
                    card.selection
                } else {
                    card.action_selection
                };
                self.layout.main_content_hits.push(MainContentHit {
                    pane_id: hit.pane_id,
                    tab_id: hit.tab_id,
                    scope: hit.scope,
                    area: Rect {
                        x: x_start,
                        y: action_y,
                        width: hit_width,
                        height: 1,
                    },
                    kind: MainContentHitKind::DashboardAction {
                        selection,
                        action: segment.action,
                    },
                });
            }
        }
    }

    fn push_dashboard_step_output_hits(
        &mut self,
        area: Rect,
        hit: ContentHitContext,
        card: &DashboardCard,
        rows: Option<&[Vec<DashboardStepToken>]>,
    ) {
        let Some(rows) = rows else {
            return;
        };
        let inner = inner_panel_rect(area);
        let static_lines = dashboard_card_static_lines();
        if inner.width == 0 || inner.height <= static_lines as u16 {
            return;
        }
        if let Some(task_id) = card.task_id {
            let mut rework_groups = Vec::new();
            for token in rows.iter().flatten() {
                let Some(range) = token.rework_group.clone() else {
                    continue;
                };
                if rework_groups
                    .iter()
                    .any(|group: &DashboardStepReworkGroup| group.target == token.step_index)
                {
                    continue;
                }
                rework_groups.push(DashboardStepReworkGroup {
                    target: token.step_index,
                    range,
                });
            }
            self.layout
                .dashboard_step_targets
                .push(DashboardCardStepTargets {
                    scope: hit.scope,
                    selection: card.selection,
                    task_id,
                    steps: card
                        .steps
                        .iter()
                        .filter_map(|step| step.selection.clone())
                        .collect(),
                    rework_groups,
                });
        }
        let content_right = dashboard_card_content_right(inner);
        let arrow = dashboard_step_arrow(self.icon_mode);
        let mut y = inner.y.saturating_add(static_lines as u16);
        for (row_index, row) in rows.iter().take(2).enumerate() {
            if y >= inner.y.saturating_add(inner.height) {
                break;
            }
            let continuation = row_index > 0;
            let mut x = inner.x.saturating_add(DASHBOARD_CARD_HORIZONTAL_PADDING);
            if continuation {
                x = x.saturating_add(display_width(if self.icon_mode == IconMode::Ascii {
                    "v "
                } else {
                    "↓ "
                }) as u16);
            }
            for (token_index, token) in row.iter().enumerate() {
                if token_index > 0 {
                    x = x.saturating_add(display_width(arrow) as u16);
                }
                let token_width =
                    (display_width(&token.symbol) + 1 + dashboard_step_token_label_width(token))
                        as u16;
                if token.is_real_step() && x < content_right {
                    let width = token_width.min(content_right.saturating_sub(x));
                    if width > 0 {
                        self.layout.main_content_hits.push(MainContentHit {
                            pane_id: hit.pane_id,
                            tab_id: hit.tab_id,
                            scope: hit.scope,
                            area: Rect {
                                x,
                                y,
                                width,
                                height: 1,
                            },
                            kind: MainContentHitKind::DashboardStepOutput {
                                selection: card.selection,
                                step_index: token.step_index,
                            },
                        });
                    }
                }
                x = x.saturating_add(token_width);
            }
            y = y.saturating_add(1);
            if row.iter().any(|token| token.timer.is_some()) {
                y = y.saturating_add(1);
            }
            if row.iter().any(|token| token.cost.is_some()) {
                y = y.saturating_add(1);
            }
        }
    }
}

fn subtask_parent_task<'a>(
    run: &'a RecentTask,
    indexes: &DashboardTaskIndexes<'a>,
) -> Option<&'a RecentTask> {
    let parent = run.metadata.parent_subtask.as_ref()?;
    indexes.recent(parent.parent_task_id)
}

fn task_label_colors_for_metadata(metadata: &TaskMetadata) -> Option<&BTreeMap<String, String>> {
    metadata
        .tracker_source
        .as_ref()
        .map(|source| &source.label_colors)
        .filter(|colors| !colors.is_empty())
        .or_else(|| {
            metadata
                .github_source
                .as_ref()
                .map(|source| &source.label_colors)
                .filter(|colors| !colors.is_empty())
        })
}

fn task_label_colors_for_run(
    display: &RecentTask,
    parent: Option<&RecentTask>,
) -> BTreeMap<String, String> {
    task_label_colors_for_metadata(&display.metadata)
        .cloned()
        .or_else(|| {
            parent.and_then(|parent| task_label_colors_for_metadata(&parent.metadata).cloned())
        })
        .unwrap_or_default()
}

fn dashboard_card_section_for_basis(
    basis_run: &RecentTask,
    done: bool,
    indexes: &DashboardTaskIndexes<'_>,
    starting: bool,
) -> DashboardCardSection {
    if let Some((_, active)) = indexes.active_for_run(basis_run.metadata.id) {
        return dashboard_active_card_section(active, Some(basis_run), starting);
    }
    dashboard_card_section(done, Some(basis_run.metadata.status), false)
}

fn dashboard_grid_area(area: Rect) -> Rect {
    let inset = DASHBOARD_GRID_HORIZONTAL_INSET.min(area.width / 2);
    Rect {
        x: area.x.saturating_add(inset),
        y: area.y,
        width: area.width.saturating_sub(inset.saturating_mul(2)),
        height: area.height,
    }
}

fn dashboard_grid_content_area(area: Rect, sticky_heading: bool) -> Rect {
    if !sticky_heading {
        return area;
    }
    Rect {
        x: area.x,
        y: area.y.saturating_add(DASHBOARD_SECTION_HEADING_HEIGHT),
        width: area.width,
        height: area.height.saturating_sub(DASHBOARD_SECTION_HEADING_HEIGHT),
    }
}

fn dashboard_card_padding() -> String {
    " ".repeat(usize::from(DASHBOARD_CARD_HORIZONTAL_PADDING))
}

fn dashboard_card_content_line_width(inner_width: u16) -> u16 {
    inner_width
        .saturating_sub(DASHBOARD_CARD_HORIZONTAL_PADDING)
        .max(1)
}

fn dashboard_card_content_right(inner: Rect) -> u16 {
    inner.x.saturating_add(
        inner
            .width
            .saturating_sub(DASHBOARD_CARD_HORIZONTAL_PADDING),
    )
}

fn dashboard_card_outer_width(card: &DashboardCard, available_width: u16, mode: IconMode) -> u16 {
    if available_width == 0 {
        return 0;
    }
    let content_width = dashboard_card_content_width(card, mode);
    let content_width = content_width.min(usize::from(u16::MAX));
    let preferred = (content_width as u16)
        .saturating_add(DASHBOARD_CARD_HORIZONTAL_PADDING)
        .saturating_add(2)
        .clamp(DASHBOARD_CARD_MIN_WIDTH, DASHBOARD_CARD_MAX_WIDTH);
    preferred.min(available_width)
}

fn dashboard_card_outer_height(card: &DashboardCard, width: u16, mode: IconMode) -> u16 {
    let content_width = dashboard_card_content_line_width(width.saturating_sub(2));
    let step_lines = dashboard_step_summary_line_count(&card.steps, content_width, mode);
    let content_height = (dashboard_card_static_lines() + step_lines).min(usize::from(
        u16::MAX.saturating_sub(DASHBOARD_CARD_BORDER_HEIGHT),
    )) as u16;
    content_height + DASHBOARD_CARD_BORDER_HEIGHT
}

fn dashboard_card_static_lines() -> usize {
    DASHBOARD_CARD_STATIC_LINES
}

fn dashboard_card_action_line_index() -> usize {
    DASHBOARD_CARD_STATIC_LINES - 1
}

fn dashboard_card_content_width(card: &DashboardCard, mode: IconMode) -> usize {
    let padding = usize::from(DASHBOARD_CARD_HORIZONTAL_PADDING);
    let status_width = padding
        + display_width(
            &card
                .task_id
                .map(short_task_id)
                .unwrap_or_else(|| "--------".to_owned()),
        )
        + 2
        + card.aggregate_metadata.display_width()
        // Keep the original three-letter counter budget for card layout.
        + match card.aggregate_metadata.compactions {
            0 => 0,
            count => display_width(&format!("  Cmp {count}")),
        }
        + 2
        + display_width(&card.status);
    let non_favorite_action_count = card
        .actions
        .iter()
        .filter(|action| !matches!(**action, DashboardCardAction::Favorite(_)))
        .count();
    let action_width = if card.actions.is_empty() {
        padding + display_width("metadata pending")
    } else if non_favorite_action_count == 0 {
        0
    } else {
        padding
            + card
                .actions
                .iter()
                .filter(|action| !matches!(**action, DashboardCardAction::Favorite(_)))
                .map(|action| display_width(&dashboard_action_segment(*action, mode)))
                .sum::<usize>()
            + usize::from(DASHBOARD_CARD_GAP)
                .saturating_mul(non_favorite_action_count.saturating_sub(1))
    };
    let step_width = if card.steps.is_empty() {
        0
    } else {
        dashboard_step_strip_width(&card.steps, mode)
    };
    status_width.max(action_width).max(step_width)
}

#[derive(Debug, Clone)]
struct DashboardActionSegment {
    action: DashboardCardAction,
    text: String,
    width: usize,
    x_offset: usize,
}

fn dashboard_action_segments(
    actions: &[DashboardCardAction],
    mode: IconMode,
    content_width: u16,
) -> Vec<DashboardActionSegment> {
    let mut segments = actions
        .iter()
        .filter(|action| !matches!(**action, DashboardCardAction::Favorite(_)))
        .map(|action| {
            let text = dashboard_action_segment(*action, mode);
            let width = display_width(&text);
            DashboardActionSegment {
                action: *action,
                text,
                width,
                x_offset: 0,
            }
        })
        .collect::<Vec<_>>();
    if segments.is_empty() {
        return segments;
    }
    let inter_segment_gap = usize::from(DASHBOARD_CARD_GAP);
    let mut group_width = segments
        .iter()
        .map(|segment| segment.width)
        .sum::<usize>()
        .saturating_add(inter_segment_gap.saturating_mul(segments.len().saturating_sub(1)));
    if group_width > usize::from(content_width)
        && segments
            .iter()
            .any(|segment| matches!(segment.action, DashboardCardAction::MoveToFront(_)))
    {
        for segment in &mut segments {
            let icon = dashboard_action_icon(segment.action, mode);
            group_width -= segment.width - display_width(icon);
            segment.text = icon.to_owned();
            segment.width = display_width(icon);
            if group_width <= usize::from(content_width) {
                break;
            }
        }
    }
    let mut x_offset = usize::from(content_width).saturating_sub(group_width);
    for segment in &mut segments {
        segment.x_offset = x_offset;
        x_offset = x_offset
            .saturating_add(segment.width)
            .saturating_add(inter_segment_gap);
    }
    segments
}

fn visible_dashboard_rows(row_heights: &[u16], start_row: usize, area_height: u16) -> usize {
    if row_heights.is_empty() {
        return 1;
    }
    let mut visible = 0_usize;
    let mut used = 0_u16;
    for height in row_heights.iter().skip(start_row) {
        let height = (*height).max(1);
        if visible > 0 && used.saturating_add(height) > area_height {
            break;
        }
        visible = visible.saturating_add(1);
        used = used.saturating_add(height);
        if used >= area_height {
            break;
        }
    }
    visible.max(1)
}

fn dashboard_row_y_offsets(row_heights: &[u16]) -> Vec<usize> {
    let mut offsets = Vec::with_capacity(row_heights.len().saturating_add(1));
    offsets.push(0);
    let mut current = 0_usize;
    for height in row_heights {
        current = current.saturating_add(usize::from(*height));
        offsets.push(current);
    }
    offsets
}

fn dashboard_action_segment(action: DashboardCardAction, mode: IconMode) -> String {
    format!(
        " {} {} ",
        dashboard_action_icon(action, mode),
        dashboard_action_label(action)
    )
}

pub(super) fn current_difficulty(
    run: &RecentTask,
) -> Option<&crate::artifacts::PlanClassification> {
    use crate::artifacts::StepStatus;
    let plan = run.metadata.step("plan")?;
    if !matches!(
        plan.status,
        StepStatus::Completed | StepStatus::WaitingForUser
    ) {
        return None;
    }
    let execution = run.metadata.latest_step_execution("plan")?;
    let result = execution.difficulty.as_ref()?;
    (execution.attempt == plan.attempts
        && !matches!(
            result,
            crate::artifacts::PlanClassification::Pending
                | crate::artifacts::PlanClassification::Submitted
        ))
    .then_some(result)
}

pub(super) fn difficulty_style(
    rating: crate::artifacts::Difficulty,
    palette: ThemePalette,
) -> Style {
    use crate::artifacts::Difficulty;
    let color = match rating {
        Difficulty::XHigh => {
            return Style::default()
                .fg(palette.error)
                .add_modifier(Modifier::BOLD | Modifier::UNDERLINED);
        }
        Difficulty::High => palette.error,
        Difficulty::Medium => palette.warning,
        Difficulty::Low => palette.success,
    };
    Style::default().fg(color).add_modifier(Modifier::BOLD)
}

pub(super) fn difficulty_label_spans(
    rating: crate::artifacts::Difficulty,
    label: &str,
    palette: ThemePalette,
) -> Vec<Span<'static>> {
    vec![Span::styled(
        label.to_owned(),
        difficulty_style(rating, palette),
    )]
}

fn difficulty_badge(
    card: Rect,
    rating: crate::artifacts::Difficulty,
    score: Option<u8>,
    ascii: bool,
    palette: ThemePalette,
) -> Option<(Rect, Line<'static>)> {
    let available = card.width.saturating_sub(2) as usize;
    let name = rating.compact(score, available, ascii);
    if card.height < 2 || name.chars().count() > available {
        return None;
    }
    let prefix = Span::styled("Difficulty: ", palette.text_style());
    let value = difficulty_label_spans(rating, &name, palette);
    let value_width = value.iter().map(Span::width).sum::<usize>();
    let label = if prefix.width() + value_width <= available {
        let mut spans = Vec::with_capacity(value.len() + 1);
        spans.push(prefix);
        spans.extend(value);
        Line::from(spans)
    } else {
        Line::from(value)
    };
    let width = label.width() as u16;
    let area = Rect::new(
        card.x + (card.width - width) / 2,
        card.bottom() - 1,
        width,
        1,
    );
    Some((area, label))
}

/// Bottom-border progress readings split around the centered difficulty
/// badge: the checklist count alone sits at the bottom-left, while the
/// agent count and context reading stay right-aligned. Each span is the
/// reading's `(offset, width)` in display cells from the start of its
/// final rendered line (leading padding included). Readings are
/// underlined only when `underline_progress` is set (Dashboard cards,
/// whose labels are clickable); other scopes keep plain muted readings.
/// When `show_progress_counts` is false (a companion inline Agent
/// Progress panel is placed), the checklist and agent counts are omitted
/// and only the context reading remains on the right.
#[derive(Debug, Clone, Default)]
struct DashboardProgressLines {
    left: Option<Line<'static>>,
    right: Option<Line<'static>>,
    checklist_span: Option<(usize, usize)>,
    agents_span: Option<(usize, usize)>,
    context_span: Option<(usize, usize)>,
}

type DashboardProgressSpan = Option<(usize, usize)>;

fn dashboard_progress_right_line(
    agents: Option<Span<'static>>,
    context: Option<Span<'static>>,
    muted: Style,
) -> (
    Option<Line<'static>>,
    DashboardProgressSpan,
    DashboardProgressSpan,
) {
    if agents.is_none() && context.is_none() {
        return (None, None, None);
    }
    let mut spans = vec![Span::styled(" ", muted)];
    let mut offset = 1usize;
    let mut agents_span = None;
    let mut context_span = None;
    if let Some(agents) = agents {
        agents_span = Some((offset, agents.width()));
        offset += agents.width();
        spans.push(agents);
        if context.is_some() {
            spans.push(Span::styled(" · ", muted));
            offset += display_width(" · ");
        }
    }
    if let Some(context) = context {
        context_span = Some((offset, context.width()));
        spans.push(context);
    }
    spans.push(Span::styled(" ", muted));
    (
        Some(Line::from(spans).right_aligned()),
        agents_span,
        context_span,
    )
}

fn dashboard_progress_label(
    card: &DashboardCard,
    card_area: Rect,
    badge_area: Option<Rect>,
    palette: ThemePalette,
    underline_progress: bool,
    show_progress_counts: bool,
) -> DashboardProgressLines {
    let mut lines = DashboardProgressLines::default();
    if !card.running && !card.waiting_for_user {
        return lines;
    }
    let titles_width = usize::from(card_area.width.saturating_sub(2));
    if titles_width == 0 {
        return lines;
    }
    // Each side of the badge gets its own budget, keeping one blank cell
    // between a reading and the badge. Without a badge both sides share
    // the titles area and are trimmed below so they cannot overlap.
    let (left_avail, right_avail, shared) = match badge_area {
        Some(badge) => {
            let left = usize::from(badge.x.saturating_sub(card_area.x.saturating_add(1)))
                .saturating_sub(1);
            let right = usize::from(
                card_area
                    .right()
                    .saturating_sub(1)
                    .saturating_sub(badge.right()),
            )
            .saturating_sub(1);
            (left, right, false)
        }
        None => (titles_width, titles_width, true),
    };

    let muted = palette.muted_style();
    let metadata = &card.aggregate_metadata;
    let show_counts = show_progress_counts && card.running && !card.waiting_for_user;
    let separator_width = display_width(" · ");

    // Left: the checklist count on its own.
    if show_counts
        && let Some(count) = metadata
            .checklist
            .as_ref()
            .filter(|count| !count.is_empty())
    {
        let count_width = display_width(count);
        if count_width < left_avail {
            let style = if underline_progress {
                muted.add_modifier(Modifier::UNDERLINED)
            } else {
                muted
            };
            lines.left = Some(
                Line::from(vec![
                    Span::styled(" ", muted),
                    Span::styled(count.clone(), style),
                ])
                .alignment(Alignment::Left),
            );
            lines.checklist_span = Some((1, count_width));
        }
    }

    // Right: context has priority, then the agent count.
    let context_span = metadata.context.map(|ctx| {
        let mut label = ctx.label();
        label.make_ascii_lowercase();
        Span::styled(label, ctx.style(muted, palette))
    });
    let include_context = context_span
        .as_ref()
        .is_some_and(|span| span.width() + 2 <= right_avail);
    let agents_style = if underline_progress && show_counts {
        muted.add_modifier(Modifier::UNDERLINED)
    } else {
        muted
    };
    let agents_span = (show_counts && metadata.agents > 0)
        .then(|| Span::styled(format!("Agents {}", metadata.agents), agents_style));
    let include_agents = agents_span.as_ref().is_some_and(|span| {
        let width = span.width()
            + 2
            + if include_context {
                separator_width + context_span.as_ref().map_or(0, Span::width)
            } else {
                0
            };
        width <= right_avail
    });
    let (right, agents_line_span, context_line_span) = dashboard_progress_right_line(
        if include_agents {
            agents_span.clone()
        } else {
            None
        },
        if include_context {
            context_span.clone()
        } else {
            None
        },
        muted,
    );
    lines.right = right;
    lines.agents_span = agents_line_span;
    lines.context_span = context_line_span;

    if shared {
        let total = lines.left.as_ref().map_or(0, Line::width)
            + lines.right.as_ref().map_or(0, Line::width);
        if total > titles_width {
            // Drop the agent count first, then the checklist count; the
            // context reading keeps its priority throughout.
            let (right, _, context_line_span) = dashboard_progress_right_line(
                None,
                if include_context { context_span } else { None },
                muted,
            );
            lines.right = right;
            lines.agents_span = None;
            lines.context_span = context_line_span;
            let total = lines.left.as_ref().map_or(0, Line::width)
                + lines.right.as_ref().map_or(0, Line::width);
            if total > titles_width {
                lines.left = None;
                lines.checklist_span = None;
            }
        }
    }
    lines
}

/// Maps a span inside a final bottom-border progress line to screen
/// cells. The line is rendered by `Block` into the titles area between
/// the border cells on the card's bottom row: left-aligned lines start
/// at the titles area's left edge, right-aligned lines end at its right
/// edge. A line wider than the titles area, a zero-width or overflowing
/// span, or a span extending beyond the line cannot be placed exactly
/// and is omitted.
fn dashboard_progress_rect(
    card_area: Rect,
    line_width: usize,
    span: (usize, usize),
    right_aligned: bool,
) -> Option<Rect> {
    if card_area.width < 3 {
        return None;
    }
    let titles_width = usize::from(card_area.width - 2);
    if line_width == 0 || line_width > titles_width {
        return None;
    }
    let (offset, width) = span;
    if width == 0 || offset.checked_add(width)? > line_width {
        return None;
    }
    let titles_x = card_area.x.checked_add(1)?;
    let titles_right = titles_x.checked_add(card_area.width - 2)?;
    let titles_y = card_area.y.checked_add(card_area.height.checked_sub(1)?)?;
    let line_x = if right_aligned {
        titles_right.checked_sub(u16::try_from(line_width).ok()?)?
    } else {
        titles_x
    };
    let x = line_x.checked_add(u16::try_from(offset).ok()?)?;
    let width = u16::try_from(width).ok()?;
    if x < titles_x || x.checked_add(width)? > titles_right {
        return None;
    }
    Some(Rect::new(x, titles_y, width, 1))
}

fn dashboard_progress_rects_intersect(a: Rect, b: Rect) -> bool {
    a.x < b.right() && b.x < a.right() && a.y < b.bottom() && b.y < a.bottom()
}

fn dashboard_progress_target_blocked(
    area: Rect,
    badge_area: Option<Rect>,
    context_area: Option<Rect>,
    registered: &[DashboardProgressHit],
) -> bool {
    badge_area.is_some_and(|badge| dashboard_progress_rects_intersect(area, badge))
        || context_area.is_some_and(|context| dashboard_progress_rects_intersect(area, context))
        || registered
            .iter()
            .any(|registered| dashboard_progress_rects_intersect(area, registered.area))
}

fn dashboard_session_card_border_style(
    card: &DashboardCard,
    is_selected: bool,
    blink_on: bool,
    palette: ThemePalette,
) -> Style {
    if is_selected {
        return palette.focus_border_style();
    }
    if card.running {
        return if blink_on {
            palette.focus_border_style()
        } else {
            palette.border_style()
        };
    }
    if card.done {
        return Style::default().fg(palette.success);
    }
    if matches!(card.selection, TaskCardSelection::Session(_)) {
        return Style::default().fg(palette.error);
    }
    palette.border_style()
}

fn dashboard_task_done(status: TaskStatus) -> bool {
    matches!(status, TaskStatus::Completed)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct DashboardTaskSortKey {
    first_step_started_at: OffsetDateTime,
    updated_at: OffsetDateTime,
    created_at: OffsetDateTime,
    tie_breaker: DashboardTaskSortTieBreaker,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct DashboardDoneSortKey {
    finish_time: OffsetDateTime,
    first_step_started_at: OffsetDateTime,
    created_at: OffsetDateTime,
    tie_breaker: DashboardTaskSortTieBreaker,
}

impl DashboardDoneSortKey {
    fn new(finish_time: OffsetDateTime, tie_key: DashboardTaskSortKey) -> Self {
        Self {
            finish_time,
            first_step_started_at: tie_key.first_step_started_at,
            created_at: tie_key.created_at,
            tie_breaker: tie_key.tie_breaker,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum DashboardTaskSortTieBreaker {
    Active(TaskKey),
    Recent(Uuid),
    Session(Uuid),
}

fn dashboard_first_step_sort_key(metadata: &TaskMetadata) -> OffsetDateTime {
    metadata
        .steps
        .first()
        .and_then(|step| step.started_at)
        .unwrap_or(metadata.created_at)
}

fn dashboard_metadata_sort_key(
    metadata: &TaskMetadata,
    tie_breaker: DashboardTaskSortTieBreaker,
) -> DashboardTaskSortKey {
    DashboardTaskSortKey {
        first_step_started_at: dashboard_first_step_sort_key(metadata),
        updated_at: metadata.updated_at,
        created_at: metadata.created_at,
        tie_breaker,
    }
}

fn dashboard_parent_card_sort_key(
    parent: &RecentTask,
    basis_run: &RecentTask,
) -> DashboardTaskSortKey {
    dashboard_metadata_sort_key(
        &basis_run.metadata,
        DashboardTaskSortTieBreaker::Recent(parent.metadata.id),
    )
}

fn dashboard_active_task_sort_key(
    task_key: TaskKey,
    run: Option<&RecentTask>,
) -> DashboardTaskSortKey {
    run.map_or(
        DashboardTaskSortKey {
            first_step_started_at: OffsetDateTime::UNIX_EPOCH,
            updated_at: OffsetDateTime::UNIX_EPOCH,
            created_at: OffsetDateTime::UNIX_EPOCH,
            tie_breaker: DashboardTaskSortTieBreaker::Active(task_key),
        },
        |run| {
            dashboard_metadata_sort_key(
                &run.metadata,
                DashboardTaskSortTieBreaker::Active(task_key),
            )
        },
    )
}

fn dashboard_interactive_session_sort_key(
    record: &InteractiveSessionRecord,
) -> DashboardTaskSortKey {
    DashboardTaskSortKey {
        first_step_started_at: record.started_at,
        updated_at: record.updated_at,
        created_at: record.created_at,
        tie_breaker: DashboardTaskSortTieBreaker::Session(record.id),
    }
}

fn dashboard_workflow_delivery_finish_time(metadata: &TaskMetadata) -> Option<OffsetDateTime> {
    metadata
        .pull_request
        .as_ref()
        .map(|pull_request| pull_request.created_at)
        .or_else(|| {
            metadata
                .git_commit
                .as_ref()
                .map(|commit| commit.committed_at)
        })
}

fn dashboard_step_completion_time(metadata: &TaskMetadata) -> Option<OffsetDateTime> {
    metadata
        .steps
        .iter()
        .filter_map(|step| step.completed_at)
        .max()
}

fn dashboard_workflow_completion_time(metadata: &TaskMetadata) -> Option<OffsetDateTime> {
    dashboard_workflow_delivery_finish_time(metadata)
        .or_else(|| dashboard_step_completion_time(metadata))
}

fn dashboard_ask_finish_time(
    app: &TuiApp,
    task_id: Uuid,
    workflow_completion: Option<OffsetDateTime>,
) -> Option<OffsetDateTime> {
    let latest_reply = app
        .asks_for_task(task_id)
        .flat_map(|conversation| conversation.turns.iter())
        .filter(|turn| turn.status.is_terminal())
        .filter_map(|turn| turn.completed_at)
        .max();
    match (latest_reply, workflow_completion) {
        (Some(reply), Some(workflow)) => Some(reply.max(workflow)),
        (reply, workflow) => reply.or(workflow),
    }
}

fn dashboard_interactive_session_finish_time(record: &InteractiveSessionRecord) -> OffsetDateTime {
    record.completed_at.unwrap_or(record.updated_at)
}

fn dashboard_recent_card_finish_time(
    app: &TuiApp,
    snapshot: DashboardRecentCardSnapshot<'_>,
    indexes: &DashboardTaskIndexes<'_>,
) -> OffsetDateTime {
    let parent = snapshot.parent;
    if matches!(parent.metadata.kind, TaskKind::SubtaskGroup { .. }) {
        if let Some(delivery) = dashboard_workflow_delivery_finish_time(&parent.metadata) {
            return delivery;
        }
        let latest_child = parent.metadata.subtasks.as_ref().and_then(|subtasks| {
            subtasks
                .children
                .iter()
                .filter_map(|child| indexes.recent(child.task_id))
                .filter_map(|child_run| dashboard_workflow_completion_time(&child_run.metadata))
                .max()
        });
        return latest_child.unwrap_or(parent.metadata.updated_at);
    }
    let workflow_completion = dashboard_workflow_completion_time(&parent.metadata);
    if app.asks_for_task(parent.metadata.id).next().is_some() {
        return dashboard_ask_finish_time(app, parent.metadata.id, workflow_completion)
            .unwrap_or(parent.metadata.updated_at);
    }
    workflow_completion.unwrap_or(parent.metadata.updated_at)
}

fn sort_dashboard_cards(app: &TuiApp, cards: &mut [DashboardCardEntry]) {
    cards.sort_by(|left, right| {
        left.card
            .section
            .cmp(&right.card.section)
            .then_with(|| match left.card.section {
                DashboardCardSection::Queued => {
                    dashboard_queued_sort_key(app, left.sort_key, &left.card)
                        .cmp(&dashboard_queued_sort_key(app, right.sort_key, &right.card))
                }
                DashboardCardSection::Git => left
                    .card
                    .git_queue_index
                    .cmp(&right.card.git_queue_index)
                    .then_with(|| right.sort_key.cmp(&left.sort_key)),
                DashboardCardSection::Active | DashboardCardSection::Favorite => {
                    right.sort_key.cmp(&left.sort_key)
                }
                DashboardCardSection::Done => right.done_sort_key.cmp(&left.done_sort_key),
            })
    });
}

fn dashboard_queued_sort_key(
    app: &TuiApp,
    key: DashboardTaskSortKey,
    card: &DashboardCard,
) -> (usize, bool, OffsetDateTime, DashboardTaskSortTieBreaker) {
    (
        card.task_id.map_or(usize::MAX, |id| app.queue_rank(id)),
        card.queued_active_fallback,
        key.created_at,
        key.tie_breaker,
    )
}

fn dashboard_card_section(
    done: bool,
    status: Option<TaskStatus>,
    queued_active_fallback: bool,
) -> DashboardCardSection {
    if status.is_some_and(dashboard_task_queued) || queued_active_fallback {
        DashboardCardSection::Queued
    } else if done {
        DashboardCardSection::Done
    } else {
        DashboardCardSection::Active
    }
}

fn dashboard_active_card_section(
    active: &ActiveTask,
    run: Option<&RecentTask>,
    starting: bool,
) -> DashboardCardSection {
    if starting {
        return DashboardCardSection::Active;
    }
    if active.pending_limit_risk_confirmation.is_some()
        || run.is_some_and(|r| dashboard_task_queued(r.metadata.status))
    {
        return DashboardCardSection::Queued;
    }
    match active.phase {
        ActiveTaskPhase::Queued => DashboardCardSection::Queued,
        ActiveTaskPhase::Running => DashboardCardSection::Active,
    }
}

fn dashboard_task_queued(status: TaskStatus) -> bool {
    matches!(
        status,
        TaskStatus::Queued | TaskStatus::WaitingForDependencies | TaskStatus::Blocked
    )
}

fn dashboard_section_headings_before_cards(
    cards: &[DashboardCard],
    group_sections: bool,
) -> Vec<Option<DashboardCardSection>> {
    let mut headings = vec![None; cards.len()];
    if !group_sections {
        return headings;
    }
    for (index, card) in cards.iter().enumerate() {
        if index == 0 || cards[index - 1].section != card.section {
            headings[index] = Some(card.section);
        }
    }
    headings
}

#[derive(Debug, Clone)]
struct DashboardGroupTotals {
    elapsed: String,
    cost: DashboardCostSummary,
}

#[derive(Debug, Clone, Copy, Default)]
struct DashboardCostSummary {
    copilot: CopilotCharges,
    total_usd: f64,
    priceable_count: usize,
    has_unpriceable_attempt: bool,
    incomplete: bool,
    text_estimated: bool,
    non_copilot_usd: bool,
}

impl DashboardCostSummary {
    fn from_projection(projection: &DashboardCostProjection) -> Self {
        Self {
            copilot: projection.copilot,
            total_usd: projection.known_usd,
            priceable_count: projection.priceable_attempts,
            has_unpriceable_attempt: projection.unpriceable_attempts > 0,
            incomplete: projection.incomplete,
            text_estimated: false,
            non_copilot_usd: projection.non_copilot_usd,
        }
    }

    fn add_priceable(&mut self, usd: f64) {
        self.total_usd += usd;
        self.priceable_count = self.priceable_count.saturating_add(1);
    }

    fn add_cost_result(&mut self, result: UsageCostResult) {
        self.copilot.add(result.copilot);
        if let Some(usd) = result.amount() {
            self.add_priceable(usd);
            self.non_copilot_usd |= result.non_copilot_usd;
        }
        self.has_unpriceable_attempt |= result.is_partial() || result.amount().is_none();
        self.incomplete |= result.is_incomplete() || result.catalog_estimated;
        self.text_estimated |= result.text_estimated;
    }

    fn add_unpriceable_attempt(&mut self) {
        self.has_unpriceable_attempt = true;
    }

    fn merge(&mut self, other: Self) {
        self.copilot.add(other.copilot);
        self.total_usd += other.total_usd;
        self.priceable_count = self.priceable_count.saturating_add(other.priceable_count);
        self.has_unpriceable_attempt |= other.has_unpriceable_attempt;
        self.incomplete |= other.incomplete;
        self.text_estimated |= other.text_estimated;
        self.non_copilot_usd |= other.non_copilot_usd;
    }

    fn text(self) -> String {
        if self.priceable_count == 0 {
            if let Some(copilot) = self.copilot.text() {
                return copilot;
            }
            return "$--".to_owned();
        }
        crate::tui::task_cost::format_cost_with_copilot(
            self.total_usd,
            self.text_estimated,
            self.incomplete,
            self.has_unpriceable_attempt,
            self.copilot,
            self.non_copilot_usd,
        )
    }
}

fn dashboard_aggregate_metadata(
    elapsed: String,
    cost: String,
    idle: Option<DashboardAggregateMetadataPart>,
    compactions: u64,
) -> DashboardAggregateMetadata {
    let mut parts = vec![
        DashboardAggregateMetadataPart::muted(elapsed),
        DashboardAggregateMetadataPart::muted(cost),
    ];
    if let Some(idle) = idle {
        parts.push(idle);
    }
    let mut metadata = DashboardAggregateMetadata::from_parts(parts);
    metadata.compactions = compactions;
    metadata
}

fn dashboard_active_task_idle_metadata(
    active: &ActiveTask,
    run: &RecentTask,
    now: OffsetDateTime,
) -> Option<DashboardAggregateMetadataPart> {
    if run.metadata.status != TaskStatus::Running
        || dashboard_waiting_for_user(active, Some(run))
        || !dashboard_has_running_step(run)
        || dashboard_running_step_is_run_tests(run)
    {
        return None;
    }
    let last_activity_at = active.last_activity_at?;
    let elapsed = if now <= last_activity_at {
        0
    } else {
        u64::try_from((now - last_activity_at).whole_seconds()).unwrap_or(u64::MAX)
    };
    if elapsed <= DASHBOARD_ACTIVE_TASK_IDLE_VISIBLE_AFTER_SECS {
        return None;
    }
    Some(DashboardAggregateMetadataPart::with_tone(
        format!("idle {}", compact_duration(elapsed)),
        dashboard_idle_metadata_tone(elapsed),
    ))
}

fn dashboard_has_running_step(run: &RecentTask) -> bool {
    run.metadata
        .steps
        .iter()
        .any(|step| step.status == crate::artifacts::StepStatus::Running)
}

fn dashboard_running_step_is_run_tests(run: &RecentTask) -> bool {
    let Some(graph) = &run.metadata.graph else {
        return false;
    };
    run.metadata.steps.iter().any(|step| {
        step.status == crate::artifacts::StepStatus::Running
            && matches!(
                graph.step(&step.id).and_then(Step::tool_spec),
                Some(ToolSpec::RunTests { .. })
            )
    })
}

fn dashboard_idle_metadata_tone(elapsed_secs: u64) -> DashboardAggregateMetadataTone {
    if elapsed_secs >= DASHBOARD_ACTIVE_TASK_IDLE_ERROR_SECS {
        DashboardAggregateMetadataTone::Error
    } else if elapsed_secs >= DASHBOARD_ACTIVE_TASK_IDLE_WARNING_SECS {
        DashboardAggregateMetadataTone::Warning
    } else {
        DashboardAggregateMetadataTone::Muted
    }
}

pub(super) fn ask_elapsed_text(app: &TuiApp, run: &RecentTask, now: OffsetDateTime) -> String {
    let initial = run
        .metadata
        .step("ask")
        .map_or(0, |s| super::charts::step_elapsed_ms(s, now));
    let elapsed = app
        .asks_for_task(run.metadata.id)
        .flat_map(|chat| &chat.turns)
        .fold(initial, |sum, t| sum.saturating_add(t.elapsed_ms(now)));
    compact_duration(elapsed / 1000)
}

/// Wall-clock span from the earliest recorded execution start across the
/// group until now (live groups) or the final recorded execution end
/// (finished groups). Approval waits, dependency waits, and handoffs fall
/// inside the span, and overlapping parallel execution counts once.
fn dashboard_group_elapsed_text(
    members: &[&RecentTask],
    indexes: &DashboardTaskIndexes<'_>,
    now: OffsetDateTime,
) -> String {
    let mut earliest: Option<OffsetDateTime> = None;
    let mut latest_end: Option<OffsetDateTime> = None;
    for member in members {
        for step in &member.metadata.steps {
            if let Some(started_at) = step.started_at {
                earliest = Some(earliest.map_or(started_at, |current| current.min(started_at)));
            }
            if let Some(completed_at) = step.completed_at {
                latest_end =
                    Some(latest_end.map_or(completed_at, |current| current.max(completed_at)));
            }
        }
        for execution in &member.metadata.step_executions {
            earliest = Some(earliest.map_or(execution.started_at, |current| {
                current.min(execution.started_at)
            }));
            if let Some(completed_at) = execution.completed_at {
                latest_end =
                    Some(latest_end.map_or(completed_at, |current| current.max(completed_at)));
            }
        }
    }
    let Some(started_at) = earliest else {
        return compact_duration(0);
    };
    let live = members.iter().any(|member| {
        dashboard_task_uses_live_elapsed(member.metadata.status)
            || indexes.active_for_run(member.metadata.id).is_some()
            || member.metadata.steps.iter().any(|step| {
                step.started_at.is_some()
                    && step.completed_at.is_none()
                    && matches!(
                        step.status,
                        crate::artifacts::StepStatus::Running
                            | crate::artifacts::StepStatus::WaitingForUser
                    )
            })
    });
    let end = if live {
        now
    } else {
        latest_end.unwrap_or_else(|| {
            members
                .iter()
                .map(|member| member.metadata.updated_at)
                .max()
                .unwrap_or(started_at)
        })
    };
    if end <= started_at {
        return compact_duration(0);
    }
    compact_duration(u64::try_from((end - started_at).whole_seconds()).unwrap_or(u64::MAX))
}

fn dashboard_task_elapsed_text(run: &RecentTask, now: OffsetDateTime) -> String {
    let Some(started_at) = run
        .metadata
        .steps
        .iter()
        .filter_map(|step| step.started_at)
        .min()
    else {
        return compact_duration(0);
    };
    let end = if dashboard_task_uses_live_elapsed(run.metadata.status) {
        now
    } else {
        run.metadata
            .steps
            .iter()
            .filter_map(|step| step.completed_at)
            .max()
            .unwrap_or(run.metadata.updated_at)
    };
    if end <= started_at {
        return compact_duration(0);
    }
    compact_duration(u64::try_from((end - started_at).whole_seconds()).unwrap_or(u64::MAX))
}

fn interactive_session_elapsed_text(
    record: &InteractiveSessionRecord,
    now: OffsetDateTime,
) -> String {
    compact_duration(interactive_session_turn_elapsed_seconds(record, now))
}

fn interactive_session_turn_elapsed_seconds(
    record: &InteractiveSessionRecord,
    now: OffsetDateTime,
) -> u64 {
    record.turns.iter().fold(0_u64, |total, turn| {
        total.saturating_add(interactive_session_turn_elapsed_seconds_for(
            record, turn, now,
        ))
    })
}

fn interactive_session_turn_elapsed_seconds_for(
    record: &InteractiveSessionRecord,
    turn: &InteractiveSessionTurnRecord,
    now: OffsetDateTime,
) -> u64 {
    let Some(started_at) = turn.started_at else {
        return 0;
    };
    let end = if turn.status.is_running() {
        now
    } else {
        turn.completed_at
            .or(record.completed_at)
            .unwrap_or(record.updated_at)
    };
    if end <= started_at {
        return 0;
    }
    u64::try_from((end - started_at).whole_seconds()).unwrap_or(u64::MAX)
}

#[cfg(test)]
fn interactive_session_cost_summary(record: &InteractiveSessionRecord) -> DashboardCostSummary {
    interactive_session_cost_summary_with_live(record, &BTreeMap::new())
}

fn interactive_session_cost_summary_with_live(
    record: &InteractiveSessionRecord,
    live_snapshots: &BTreeMap<InvocationKey, LiveUsage>,
) -> DashboardCostSummary {
    let mut summary = DashboardCostSummary::default();
    for turn in &record.turns {
        if turn.status.is_pending() {
            continue;
        }
        let live = live_snapshots.get(&interactive_turn_live_key(record.id, turn.index));
        match estimate_interactive_turn_cost_with_live(record, turn, live, PricingPeriod::current())
        {
            Some(result) => summary.add_cost_result(result),
            None => summary.add_unpriceable_attempt(),
        }
    }
    for turn in crate::tui::task_cost::estimate_background_usage_turns(
        &record.background_usage,
        PricingPeriod::current(),
    ) {
        summary.add_cost_result(turn.cost);
    }
    summary
}

#[cfg(test)]
fn interactive_session_step_summaries(
    record: &InteractiveSessionRecord,
    now: OffsetDateTime,
) -> Vec<DashboardStepSummary> {
    interactive_session_step_summaries_with_live(record, now, &BTreeMap::new())
}

fn interactive_session_step_summaries_with_live(
    record: &InteractiveSessionRecord,
    now: OffsetDateTime,
    live_snapshots: &BTreeMap<InvocationKey, LiveUsage>,
) -> Vec<DashboardStepSummary> {
    if record.turns.is_empty() {
        return vec![DashboardStepSummary {
            selection: None,
            label: record.harness.label().to_owned(),
            timer: None,
            cost: Some("$--".to_owned()),
            rework: None,
            state: interactive_session_step_state(record.status),
        }];
    }
    record
        .turns
        .iter()
        .enumerate()
        .map(|(position, turn)| {
            let started = turn.started_at.is_some();
            let live = live_snapshots.get(&interactive_turn_live_key(record.id, turn.index));
            let cost = estimate_interactive_turn_cost_with_live(
                record,
                turn,
                live,
                PricingPeriod::current(),
            );
            let label = if turn.implement_from_plan {
                "implement".into()
            } else {
                match turn.acp_launch.as_ref().map(|l| l.preset) {
                    Some(InteractivePreset::Plan) => "plan".into(),
                    Some(InteractivePreset::Review) => "review".into(),
                    _ if position == 0 => record.harness.label().to_owned(),
                    _ => format!("turn {}", turn.index),
                }
            };
            DashboardStepSummary {
                selection: None,
                label,
                timer: started.then(|| {
                    compact_duration(interactive_session_turn_elapsed_seconds_for(
                        record, turn, now,
                    ))
                }),
                cost: started.then(|| {
                    cost.and_then(|result| result.text())
                        .unwrap_or_else(|| "$--".into())
                }),
                rework: None,
                state: interactive_session_turn_step_state(turn.status),
            }
        })
        .collect()
}

fn interactive_session_status_color(
    status: InteractiveSessionStatus,
    palette: ThemePalette,
) -> Color {
    match status {
        InteractiveSessionStatus::Running => palette.accent,
        InteractiveSessionStatus::Completed => palette.success,
        InteractiveSessionStatus::Failed | InteractiveSessionStatus::Killed => palette.error,
    }
}

fn interactive_session_step_state(status: InteractiveSessionStatus) -> DashboardStepState {
    match status {
        InteractiveSessionStatus::Running => DashboardStepState {
            task_status: TaskStatus::Running,
            step_status: crate::artifacts::StepStatus::Running,
            attempts: 1,
        },
        InteractiveSessionStatus::Completed => DashboardStepState {
            task_status: TaskStatus::Completed,
            step_status: crate::artifacts::StepStatus::Completed,
            attempts: 1,
        },
        InteractiveSessionStatus::Failed | InteractiveSessionStatus::Killed => DashboardStepState {
            task_status: TaskStatus::Failed,
            step_status: crate::artifacts::StepStatus::Failed,
            attempts: 1,
        },
    }
}

fn interactive_session_turn_step_state(status: InteractiveSessionTurnStatus) -> DashboardStepState {
    match status {
        InteractiveSessionTurnStatus::Pending => DashboardStepState {
            task_status: TaskStatus::Queued,
            step_status: crate::artifacts::StepStatus::Pending,
            attempts: 0,
        },
        InteractiveSessionTurnStatus::Running => DashboardStepState {
            task_status: TaskStatus::Running,
            step_status: crate::artifacts::StepStatus::Running,
            attempts: 1,
        },
        InteractiveSessionTurnStatus::Completed => DashboardStepState {
            task_status: TaskStatus::Completed,
            step_status: crate::artifacts::StepStatus::Completed,
            attempts: 1,
        },
        InteractiveSessionTurnStatus::Failed | InteractiveSessionTurnStatus::Killed => {
            DashboardStepState {
                task_status: TaskStatus::Failed,
                step_status: crate::artifacts::StepStatus::Failed,
                attempts: 1,
            }
        }
    }
}

fn dashboard_task_uses_live_elapsed(status: TaskStatus) -> bool {
    matches!(
        status,
        TaskStatus::Running | TaskStatus::WaitingForDependencies | TaskStatus::WaitingForUser
    )
}

fn dashboard_task_cost_summary(run: &RecentTask) -> DashboardCostSummary {
    let mut summary = DashboardCostSummary::default();
    for step in &run.metadata.steps {
        if dashboard_step_has_attempted_harness(step) {
            match estimate_step_cost_result(step) {
                Some(result) => summary.add_cost_result(result),
                None => summary.add_unpriceable_attempt(),
            }
        }
    }
    summary
}

fn dashboard_step_has_attempted_harness(step: &crate::artifacts::StepTaskMetadata) -> bool {
    (step.attempts > 0 && step.harness.is_some()) || step.latest_harness_invocation.is_some()
}

fn dashboard_task_context_window_compactions(run: &RecentTask) -> u64 {
    run.metadata.steps.iter().fold(0_u64, |total, step| {
        total.saturating_add(step.usage.context_window_compactions)
    })
}

fn move_dashboard_card_index(current: usize, len: usize, delta: isize) -> usize {
    if len == 0 {
        return 0;
    }
    if delta >= 0 {
        current.saturating_add(delta as usize).min(len - 1)
    } else {
        current.saturating_sub(delta.unsigned_abs())
    }
}

pub(super) fn compact_name_part(text: &str, max_chars: usize) -> String {
    let compact = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let compact = if compact.is_empty() {
        "untitled".to_owned()
    } else {
        compact
    };
    if display_width(&compact) <= max_chars {
        return compact;
    }
    truncate_display_width(&compact, max_chars)
}

fn dashboard_step_label(id: &str) -> String {
    if id.strip_prefix("rework-").is_some() {
        return "rework".to_owned();
    }
    let label = match id {
        "tests" => "tests",
        _ => step_display_name(id),
    };
    compact_name_part(label, STEP_LABEL_CAP)
}

fn dashboard_step_end_time(run: &RecentTask) -> OffsetDateTime {
    if run.metadata.status == TaskStatus::Running {
        OffsetDateTime::now_utc()
    } else {
        run.metadata.updated_at
    }
}

fn is_optional_plan_step(id: &str) -> bool {
    matches!(id, "replan" | "refactor")
}

fn dashboard_reorder_rework_around_refactor(
    metadata: &crate::artifacts::TaskMetadata,
    steps: &mut Vec<DashboardStepSelection>,
) {
    if !steps.iter().any(|step| step.id == "refactor") {
        return;
    }
    let Some(refactor_sequence) = metadata
        .latest_step_execution("refactor")
        .map(|execution| execution.sequence)
    else {
        return;
    };
    let mut before = Vec::new();
    let mut after = Vec::new();
    let mut remaining = Vec::with_capacity(steps.len());
    for step in std::mem::take(steps) {
        let origin = if step.id == "refactor" {
            None
        } else {
            metadata
                .step(&step.id)
                .and_then(|metadata_step| metadata_step.retry_state.rework)
        };
        match origin {
            Some(origin) if origin.execution < refactor_sequence => before.push(step),
            Some(_) => after.push(step),
            None => remaining.push(step),
        }
    }
    let Some(position) = remaining.iter().position(|step| step.id == "refactor") else {
        remaining.extend(before);
        remaining.extend(after);
        *steps = remaining;
        return;
    };
    let before_count = before.len();
    remaining.splice(position..position, before);
    let after_position = position.saturating_add(before_count).saturating_add(1);
    remaining.splice(after_position..after_position, after);
    *steps = remaining;
}

fn dashboard_rework_group_target(start: usize, end: usize) -> usize {
    DASHBOARD_REWORK_GROUP_RANGE_FLAG
        | ((start & DASHBOARD_REWORK_GROUP_RANGE_MASK) << DASHBOARD_REWORK_GROUP_RANGE_BITS)
        | (end & DASHBOARD_REWORK_GROUP_RANGE_MASK)
}

fn dashboard_rework_group_range_target(target: usize) -> Option<std::ops::Range<usize>> {
    if target == DASHBOARD_REWORK_GROUP || target & DASHBOARD_REWORK_GROUP_RANGE_FLAG == 0 {
        return None;
    }
    let start = (target >> DASHBOARD_REWORK_GROUP_RANGE_BITS) & DASHBOARD_REWORK_GROUP_RANGE_MASK;
    let end = target & DASHBOARD_REWORK_GROUP_RANGE_MASK;
    (start < end).then_some(start..end)
}

fn is_dashboard_rework_group_target(target: usize) -> bool {
    target == DASHBOARD_REWORK_GROUP || target & DASHBOARD_REWORK_GROUP_RANGE_FLAG != 0
}

fn dashboard_rework_group_range(
    metadata: &crate::artifacts::TaskMetadata,
    steps: &[DashboardStepSelection],
    target: usize,
) -> Option<std::ops::Range<usize>> {
    let is_rework = |index: usize| {
        steps
            .get(index)
            .and_then(|step| metadata.step(&step.id))
            .is_some_and(|step| step.retry_state.rework.is_some())
    };
    let range = if target == DASHBOARD_REWORK_GROUP {
        let mut found = None;
        let mut index = 0;
        while index < steps.len() {
            if is_rework(index) {
                let start = index;
                while index < steps.len() && is_rework(index) {
                    index += 1;
                }
                if index - start >= 2 {
                    if found.is_some() {
                        return None;
                    }
                    found = Some(start..index);
                }
            } else {
                index += 1;
            }
        }
        found?
    } else {
        dashboard_rework_group_range_target(target)?
    };
    if range.len() < 2
        || range.end > steps.len()
        || !(range.start..range.end).all(is_rework)
        || (range.start > 0 && is_rework(range.start - 1))
        || is_rework(range.end)
    {
        return None;
    }
    Some(range)
}

fn dashboard_step_selection(run: &RecentTask) -> Vec<DashboardStepSelection> {
    let metadata = &run.metadata;
    let ids = match &metadata.graph {
        Some(graph) if metadata.active_implementation() == "implement" => graph.topological_order(),
        _ => metadata.steps.iter().map(|step| step.id.clone()).collect(),
    };
    let scoped = metadata.workflow_id == crate::workflows::PLAN_IMPLEMENT_REVIEW_WORKFLOW_ID;
    let mut steps = ids
        .into_iter()
        .filter(|id| !crate::task_options::disabled_builtin_review(metadata, id))
        .filter(|id| {
            if !scoped || !is_optional_plan_step(id) {
                return true;
            }
            metadata.step(id).is_some_and(|step| {
                step.status != crate::artifacts::StepStatus::Skipped
                    || step.attempts > 0
                    || step.latest_harness_invocation.is_some()
                    || metadata.latest_step_execution(id).is_some()
            })
        })
        .map(|id| DashboardStepSelection {
            id,
            historical_replan: false,
        })
        .collect::<Vec<_>>();
    if dashboard_has_historical_replan(metadata) {
        let position = steps
            .iter()
            .position(|step| step.id == "plan")
            .map_or(0, |index| index + 1);
        steps.insert(
            position,
            DashboardStepSelection {
                id: "replan".into(),
                historical_replan: true,
            },
        );
    }
    if scoped {
        dashboard_reorder_rework_around_refactor(metadata, &mut steps);
    }
    steps
}

fn dashboard_replan_timer(
    run: &RecentTask,
    current: Option<&crate::artifacts::StepTaskMetadata>,
    projection: Option<&DashboardTaskProjection>,
    now: OffsetDateTime,
) -> Option<String> {
    // Attempts carry over when Replan is rescheduled. Only the originating Plan
    // separates history from retries already included in total_elapsed_ms.
    let mut elapsed = current.and_then(|step| dashboard_step_elapsed_ms(step, now));
    let boundary = current.and_then(|step| step.retry_state.original_plan);
    if current.is_some() && boundary.is_none() {
        return elapsed.map(|ms| compact_duration(ms / 1_000));
    }
    let mut incomplete = false;
    for execution in &run.metadata.step_executions {
        if execution.step_id != "replan"
            || boundary.is_some_and(|limit| execution.sequence >= limit)
        {
            continue;
        }
        let timing = DashboardExecutionTiming::from_timestamps(execution)
            .or_else(|| {
                projection?
                    .executions
                    .get(&execution.sequence)
                    .map(|e| e.replan_audit_timing)
            })
            .unwrap_or_default();
        if let Some(ms) = timing.elapsed_ms {
            elapsed = Some(elapsed.unwrap_or_default().saturating_add(ms));
        }
        incomplete |= timing.incomplete || timing.elapsed_ms.is_none();
    }
    let mut text = compact_duration(elapsed? / 1_000);
    if incomplete {
        text.push('+');
    }
    Some(text)
}

fn dashboard_step_cost_text(
    step: Option<&crate::artifacts::StepTaskMetadata>,
    saved: Option<&DashboardStepProjection>,
    live: Option<&UsageCostResult>,
    cumulative_replan: bool,
) -> Option<String> {
    if let Some(cost) = live {
        return Some(cost.text().unwrap_or_else(|| "$--".into()));
    }
    if let Some(saved) = saved
        && (saved.cost.priceable_attempts > 0
            || saved.cost.copilot.text().is_some()
            || (cumulative_replan
                && (saved.cost.unpriceable_attempts > 0 || saved.cost.incomplete)))
    {
        return Some(DashboardCostSummary::from_projection(&saved.cost).text());
    }
    let step = step?;
    estimate_step_cost_text(step).or_else(|| {
        let harness = step
            .latest_harness_invocation
            .as_ref()
            .map(|invocation| invocation.harness)
            .or(step.harness);
        (dashboard_step_has_attempted_harness(step) && harness.is_some()).then(|| "$--".to_owned())
    })
}

fn dashboard_step_summaries_for_task_with_projection(
    run: &RecentTask,
    projection: Option<&DashboardTaskProjection>,
    live: Option<&BTreeMap<String, UsageCostResult>>,
) -> Vec<DashboardStepSummary> {
    let now = dashboard_step_end_time(run);
    dashboard_step_selection(run)
        .into_iter()
        .map(|selected| dashboard_step_summary(run, selected, projection, live, now))
        .collect()
}

fn dashboard_step_summary(
    run: &RecentTask,
    selected: DashboardStepSelection,
    projection: Option<&DashboardTaskProjection>,
    live: Option<&BTreeMap<String, UsageCostResult>>,
    now: OffsetDateTime,
) -> DashboardStepSummary {
    let id = &selected.id;
    let replan = id == "replan"
        && run.metadata.workflow_id == crate::workflows::PLAN_IMPLEMENT_REVIEW_WORKFLOW_ID;
    let step = run.metadata.step(id);
    let saved = projection.and_then(|p| p.steps.get(id));
    let live = step.and_then(|_| live?.get(id));
    let timer = if replan {
        dashboard_replan_timer(run, step, projection, now)
    } else {
        step.and_then(|step| dashboard_step_elapsed_ms(step, now))
            .map(|ms| compact_duration(ms / 1_000))
    };
    let cost = if step.is_some() || selected.historical_replan {
        dashboard_step_cost_text(step, saved, live, replan)
    } else {
        None
    };
    let rework = step.and_then(|step| {
        let trigger = step.retry_state.rework?.trigger;
        let mut cost = DashboardCostSummary::default();
        if let Some(live) = live {
            cost.add_cost_result(live.clone());
        } else if let Some(saved) = saved {
            cost = DashboardCostSummary::from_projection(&saved.cost);
        } else if let Some(result) = estimate_step_cost_result(step) {
            cost.add_cost_result(result);
        } else if dashboard_step_has_attempted_harness(step) {
            cost.add_unpriceable_attempt();
        }
        Some(DashboardReworkRound {
            trigger,
            elapsed_ms: step.total_elapsed_ms(now),
            cost,
        })
    });
    DashboardStepSummary {
        label: dashboard_step_label(id),
        state: DashboardStepState {
            task_status: run.metadata.status,
            step_status: step.map_or(crate::artifacts::StepStatus::Pending, |s| s.status),
            attempts: step.map_or(0, |s| s.attempts),
        },
        selection: Some(selected),
        timer,
        cost,
        rework,
    }
}

fn subtask_group_total(child_count: usize) -> usize {
    child_count.saturating_add(1)
}

fn plan_group_label(group: &crate::artifacts::PlanGroup) -> String {
    if group.pause.is_some() {
        "Paused".to_owned()
    } else {
        format!("{:?}", group.phase)
    }
}

fn plan_group_position(group: &crate::artifacts::PlanGroup, child_count: usize) -> usize {
    let total = subtask_group_total(child_count);
    if matches!(
        group.phase,
        crate::artifacts::GroupPhase::IntegrationReady
            | crate::artifacts::GroupPhase::Integrating
            | crate::artifacts::GroupPhase::Verified
    ) {
        total
    } else {
        (group.results.len().saturating_add(1)).min(total)
    }
}

/// Badge text and the task it represents. The parent counts as the final
/// task, so a group with `n` children progresses `1/(n+1)` … `(n+1)/(n+1)`.
/// `parent_is_basis` is true when the card represents the parent itself
/// (all children have finished) rather than a displayed child.
fn dashboard_subtask_badge_and_target(
    parent: &RecentTask,
    display_run: &RecentTask,
    parent_is_basis: bool,
) -> Option<(String, Uuid)> {
    if parent.metadata.plan_group().is_none()
        && !matches!(parent.metadata.kind, TaskKind::SubtaskGroup { .. })
    {
        return None;
    }
    let subtasks = parent.metadata.subtasks.as_ref()?;
    let child_count = subtasks.children.len();
    let total = subtask_group_total(child_count);
    let display_is_parent = parent.metadata.id == display_run.metadata.id;
    if let Some(g) = parent.metadata.plan_group() {
        if child_count == 0 {
            return display_is_parent.then(|| (plan_group_label(g), parent.metadata.id));
        }
        if display_is_parent || parent_is_basis {
            let position = plan_group_position(g, child_count);
            let target = if (1..=child_count).contains(&position) {
                subtasks.children[position - 1].task_id
            } else {
                parent.metadata.id
            };
            // A verified group is complete even while delivery is still
            // pending, so its badge is just the final count. A pause still
            // takes precedence and keeps its label.
            let text = if g.pause.is_none() && g.phase == crate::artifacts::GroupPhase::Verified {
                format!("{position}/{total}")
            } else {
                format!("{position}/{total} · {}", plan_group_label(g))
            };
            return Some((text, target));
        }
    } else if child_count == 0 {
        return None;
    }
    if display_is_parent || parent_is_basis {
        return Some((format!("{total}/{total}"), parent.metadata.id));
    }
    let index = subtasks
        .children
        .iter()
        .find(|child| child.task_id == display_run.metadata.id)
        .map(|child| child.index)
        .unwrap_or(1)
        .clamp(1, child_count.max(1));
    Some((format!("{index}/{total}"), display_run.metadata.id))
}

fn subtask_detail_title(title: &str) -> String {
    sanitize_plain_text(title)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn subtask_detail_parent_link_matches(
    parent: &RecentTask,
    subtasks: &crate::artifacts::TaskSubtasks,
    position: usize,
    child: &crate::artifacts::TaskSubtaskRef,
    run: &RecentTask,
) -> bool {
    let Some(link) = run.metadata.parent_subtask.as_ref() else {
        return false;
    };
    let previous = if subtasks.parallel || position == 0 {
        None
    } else {
        Some(subtasks.children[position - 1].task_id)
    };
    link.parent_task_id == parent.metadata.id
        && child.index == position + 1
        && link.index == child.index
        && link.total == subtasks.children.len()
        && link.title == child.title
        && link.previous_sibling_id == previous
        && link.workflow.is_some() == subtasks.workflow.is_some()
}

fn subtask_detail_plan_member_current(
    parent: &RecentTask,
    subtasks: &crate::artifacts::TaskSubtasks,
    position: usize,
    child: &crate::artifacts::TaskSubtaskRef,
    run: &RecentTask,
) -> bool {
    let Some(group) = parent.metadata.plan_group() else {
        return true;
    };
    if group.results.len() > subtasks.children.len() {
        return false;
    }
    let expected_generation = match group.results.get(position) {
        Some(result) => {
            if result.id != child.task_id || result.generation == 0 {
                return false;
            }
            result.generation
        }
        None => group.generation,
    };
    run.metadata.plan_member().is_some_and(|member| {
        member.generation == expected_generation
            && group.outcomes.get(position) == Some(&member.outcome)
    })
}

fn dashboard_subtask_execution_started(run: &RecentTask) -> bool {
    if run
        .metadata
        .steps
        .iter()
        .any(|step| step.started_at.is_some())
    {
        return true;
    }
    let cutoff = run
        .metadata
        .plan_member()
        .map_or(0, |member| member.superseded_through);
    run.metadata
        .step_executions
        .iter()
        .any(|execution| execution.sequence > cutoff)
}

fn dashboard_subtask_status_label(status: TaskStatus) -> &'static str {
    match status {
        TaskStatus::Backlog => "Backlog",
        TaskStatus::Queued => "Queued",
        TaskStatus::Running => "Running",
        TaskStatus::WaitingForDependencies => "Waiting for dependencies",
        TaskStatus::WaitingForUser => "Waiting for user",
        TaskStatus::Blocked => "Blocked",
        TaskStatus::Stopped => "Stopped",
        TaskStatus::Failed => "Failed",
        TaskStatus::CompletedPendingDelivery => "Pending delivery",
        TaskStatus::Completed => "Completed",
    }
}

fn dashboard_subtask_relevant_step(run: &RecentTask) -> Option<String> {
    use crate::artifacts::StepStatus;
    let pick = |statuses: &[StepStatus]| {
        run.metadata
            .steps
            .iter()
            .filter(|step| statuses.contains(&step.status))
            .max_by_key(|step| {
                run.metadata
                    .latest_step_execution(&step.id)
                    .map_or(0, |execution| execution.sequence)
            })
    };
    let step = match run.metadata.status {
        TaskStatus::Running => {
            pick(&[StepStatus::Running]).or_else(|| pick(&[StepStatus::WaitingForUser]))
        }
        TaskStatus::WaitingForUser => {
            pick(&[StepStatus::WaitingForUser]).or_else(|| pick(&[StepStatus::Running]))
        }
        TaskStatus::WaitingForDependencies => pick(&[StepStatus::WaitingForUser])
            .or_else(|| pick(&[StepStatus::Running]))
            .or_else(|| pick(&[StepStatus::Blocked])),
        TaskStatus::Blocked => pick(&[StepStatus::Blocked]).or_else(|| pick(&[StepStatus::Failed])),
        TaskStatus::Stopped => pick(&[StepStatus::Failed, StepStatus::Blocked])
            .or_else(|| pick(&[StepStatus::Running])),
        TaskStatus::Failed => pick(&[StepStatus::Failed]).or_else(|| pick(&[StepStatus::Blocked])),
        _ => None,
    }?;
    Some(dashboard_subtask_step_label(&step.id))
}

fn dashboard_subtask_step_label(id: &str) -> String {
    if let Some(number) = crate::artifacts::rework_number(id) {
        return format!("Rework #{number}");
    }
    let label = step_display_name(id);
    let mut chars = label.chars();
    match chars.next() {
        Some(first) => format!("{}{}", first.to_ascii_uppercase(), chars.as_str()),
        None => String::new(),
    }
}

fn dashboard_step_elapsed_ms(
    step: &crate::artifacts::StepTaskMetadata,
    now: OffsetDateTime,
) -> Option<u64> {
    (step.started_at.is_some() || step.accumulated_elapsed_ms > 0)
        .then(|| step.total_elapsed_ms(now))
}

pub(super) fn compact_duration(seconds: u64) -> String {
    if seconds < 60 {
        return format!("{seconds}s");
    }
    let minutes = seconds / 60;
    if minutes < 60 {
        return format!("{}m{:02}s", minutes, seconds % 60);
    }
    format!("{}h{:02}m", minutes / 60, minutes % 60)
}

fn dashboard_active_card_running(run: Option<&RecentTask>) -> bool {
    run.is_some_and(|run| run.metadata.status == TaskStatus::Running)
}

fn dashboard_waiting_for_user(active: &ActiveTask, run: Option<&RecentTask>) -> bool {
    active.pending_live_question.is_some()
        || !active.queued_live_questions.is_empty()
        || run.is_some_and(|run| run.metadata.status == TaskStatus::WaitingForUser)
}

pub(in crate::tui) fn task_non_blocked_resume_action_available(run: &RecentTask) -> bool {
    run.metadata.status.is_resumable()
}

pub(in crate::tui) fn archived_task_card_resume_action_available(run: &RecentTask) -> bool {
    task_non_blocked_resume_action_available(run)
}

fn dashboard_action_icon(action: DashboardCardAction, mode: IconMode) -> &'static str {
    match mode {
        IconMode::Ascii => match action {
            DashboardCardAction::Favorite(false) => "f",
            DashboardCardAction::Favorite(true) => "*",
            DashboardCardAction::MoveToFront(_) => "<",
            DashboardCardAction::Abort => "a",
            DashboardCardAction::Resume => "r",
            DashboardCardAction::Apply => "p",
            DashboardCardAction::Queue => "o",
            DashboardCardAction::Cleanup => "c",
        },
        IconMode::Unicode => match action {
            DashboardCardAction::Favorite(false) => "☆",
            DashboardCardAction::Favorite(true) => "★",
            DashboardCardAction::MoveToFront(_) => "←",
            DashboardCardAction::Abort => "✕",
            DashboardCardAction::Resume => "↻",
            DashboardCardAction::Apply => "✓",
            DashboardCardAction::Queue => "▤",
            DashboardCardAction::Cleanup => "🗑︎",
        },
        IconMode::Nerd => match action {
            DashboardCardAction::Favorite(false) => "",
            DashboardCardAction::Favorite(true) => "",
            DashboardCardAction::MoveToFront(_) => "",
            DashboardCardAction::Abort => "󰜺",
            DashboardCardAction::Resume => "",
            DashboardCardAction::Apply => "",
            DashboardCardAction::Queue => "",
            DashboardCardAction::Cleanup => "󰃢",
        },
    }
}

fn dashboard_action_label(action: DashboardCardAction) -> &'static str {
    match action {
        DashboardCardAction::Favorite(_) => "fav",
        DashboardCardAction::MoveToFront(_) => "Move to front",
        DashboardCardAction::Abort => "abort",
        DashboardCardAction::Resume => "resume",
        DashboardCardAction::Apply => "apply",
        DashboardCardAction::Queue => "queue",
        DashboardCardAction::Cleanup => "clean",
    }
}

fn dashboard_action_style(action: DashboardCardAction, palette: ThemePalette) -> Style {
    let bg = match action {
        DashboardCardAction::Abort | DashboardCardAction::Cleanup => palette.error,
        DashboardCardAction::MoveToFront(_)
        | DashboardCardAction::Apply
        | DashboardCardAction::Resume => palette.success,
        DashboardCardAction::Favorite(_) | DashboardCardAction::Queue => palette.warning,
    };
    Style::default()
        .fg(palette.text)
        .bg(bg)
        .add_modifier(Modifier::BOLD)
}

fn historical_replan_icon(icon_mode: IconMode) -> &'static str {
    match icon_mode {
        IconMode::Ascii => "H",
        IconMode::Unicode | IconMode::Nerd => "↶",
    }
}

impl DashboardStepSummary {
    fn historical_replan(&self) -> bool {
        self.selection
            .as_ref()
            .is_some_and(|step| step.historical_replan)
    }

    fn symbol(&self, mode: IconMode) -> &'static str {
        if self.historical_replan() {
            historical_replan_icon(mode)
        } else {
            dashboard_step_icon(
                self.state.task_status,
                self.state.step_status,
                self.state.attempts,
                mode,
            )
        }
    }
}

fn dashboard_step_arrow(mode: IconMode) -> &'static str {
    if mode == IconMode::Ascii {
        " -> "
    } else {
        " → "
    }
}

fn dashboard_step_tokens(
    steps: &[DashboardStepSummary],
    icon_mode: IconMode,
    palette: ThemePalette,
) -> Vec<DashboardStepToken> {
    steps
        .iter()
        .enumerate()
        .map(|(step_index, step)| {
            let state = step.state;
            DashboardStepToken {
                step_index,
                symbol: step.symbol(icon_mode).to_owned(),
                label: step.label.clone(),
                timer: step.timer.clone(),
                cost: step.cost.clone(),
                style: if step.historical_replan() {
                    palette.muted_style()
                } else {
                    dashboard_step_style(
                        state.task_status,
                        state.step_status,
                        state.attempts,
                        palette,
                    )
                },
                rework_group: None,
            }
        })
        .collect()
}

fn dashboard_step_token_rows(
    steps: &[DashboardStepSummary],
    width: u16,
    icon_mode: IconMode,
    palette: ThemePalette,
) -> Vec<Vec<DashboardStepToken>> {
    let tokens = dashboard_step_tokens(steps, icon_mode, palette);
    let arrow = dashboard_step_arrow(icon_mode);
    if dashboard_step_tokens_width(&tokens, arrow, icon_mode, false) <= usize::from(width)
        || tokens.is_empty()
    {
        return vec![tokens];
    }
    if steps[0].selection.is_none() {
        return dashboard_first_plus_latest_step_rows(
            &tokens,
            width,
            icon_mode,
            palette.muted_style(),
        );
    }
    let rows = dashboard_wrapped_step_rows(&tokens, width, icon_mode, palette.muted_style());
    if rows
        .iter()
        .flatten()
        .filter(|token| token.is_real_step())
        .count()
        == steps.len()
    {
        return rows;
    }

    // Use visible summaries, since a hidden step or historical Replan shifts the indices.
    // Repairs on opposite sides of Refactor form separate runs and group independently.
    let mut runs = Vec::new();
    let mut index = 0;
    while index < steps.len() {
        if steps[index].rework.is_some() {
            let start = index;
            while index < steps.len() && steps[index].rework.is_some() {
                index += 1;
            }
            if index - start >= 2 {
                runs.push(start..index);
            }
        } else {
            index += 1;
        }
    }
    if runs.is_empty() {
        return rows;
    }
    let mut grouped = Vec::with_capacity(tokens.len());
    let mut cursor = 0;
    for range in &runs {
        grouped.extend(tokens[cursor..range.start].iter().cloned());
        let mut elapsed = 0_u64;
        let mut cost = DashboardCostSummary::default();
        for step in &steps[range.clone()] {
            let round = step.rework.expect("grouped rework round");
            elapsed = elapsed.saturating_add(round.elapsed_ms);
            cost.merge(round.cost);
        }
        let target = if runs.len() == 1 {
            DASHBOARD_REWORK_GROUP
        } else {
            dashboard_rework_group_target(range.start, range.end)
        };
        let mut group = tokens[range.end - 1].clone();
        group.step_index = target;
        group.label = format!("rework ×{}", range.len());
        group.timer = Some(compact_duration(elapsed / 1_000));
        group.cost = Some(cost.text());
        group.rework_group = Some(range.clone());
        grouped.push(group);
        cursor = range.end;
    }
    grouped.extend(tokens[cursor..].iter().cloned());
    dashboard_wrapped_step_rows(&grouped, width, icon_mode, palette.muted_style())
}

fn dashboard_step_line(
    tokens: &[DashboardStepToken],
    arrow: &str,
    icon_mode: IconMode,
    palette: ThemePalette,
    continuation: bool,
) -> Line<'static> {
    let mut spans = vec![Span::raw(dashboard_card_padding())];
    if continuation {
        spans.push(Span::styled(
            if icon_mode == IconMode::Ascii {
                "v "
            } else {
                "↓ "
            },
            palette.muted_style(),
        ));
    }
    for (index, token) in tokens.iter().enumerate() {
        if index > 0 {
            spans.push(Span::styled(arrow.to_owned(), palette.muted_style()));
        }
        spans.push(Span::styled(token.symbol.clone(), token.style));
        spans.push(Span::raw(" "));
        spans.push(Span::styled(
            pad_display_width(&token.label, dashboard_step_token_label_width(token)),
            token.style,
        ));
    }
    Line::from(spans)
}

fn dashboard_step_timer_line(
    tokens: &[DashboardStepToken],
    arrow: &str,
    icon_mode: IconMode,
    palette: ThemePalette,
    continuation: bool,
) -> Line<'static> {
    dashboard_step_detail_line(tokens, arrow, icon_mode, palette, continuation, |token| {
        token.timer.as_deref()
    })
}

fn dashboard_step_cost_line(
    tokens: &[DashboardStepToken],
    arrow: &str,
    icon_mode: IconMode,
    palette: ThemePalette,
    continuation: bool,
) -> Line<'static> {
    dashboard_step_detail_line(tokens, arrow, icon_mode, palette, continuation, |token| {
        token.cost.as_deref()
    })
}

fn dashboard_step_detail_line(
    tokens: &[DashboardStepToken],
    arrow: &str,
    icon_mode: IconMode,
    palette: ThemePalette,
    continuation: bool,
    detail: fn(&DashboardStepToken) -> Option<&str>,
) -> Line<'static> {
    let mut spans = vec![Span::raw(dashboard_card_padding())];
    if continuation {
        spans.push(Span::raw(" ".repeat(display_width(
            if icon_mode == IconMode::Ascii {
                "v "
            } else {
                "↓ "
            },
        ))));
    }
    for (index, token) in tokens.iter().enumerate() {
        if index > 0 {
            spans.push(Span::raw(" ".repeat(display_width(arrow))));
        }
        spans.push(Span::raw(" ".repeat(display_width(&token.symbol))));
        spans.push(Span::raw(" "));
        let width = dashboard_step_token_label_width(token);
        let text = detail(token).unwrap_or("");
        spans.push(Span::styled(
            pad_display_width(text, width),
            palette.muted_style(),
        ));
    }
    Line::from(spans)
}

fn dashboard_step_row_pair_lines(
    rows: &[Vec<DashboardStepToken>],
    arrow: &str,
    icon_mode: IconMode,
    palette: ThemePalette,
) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    for (index, row) in rows.iter().take(2).enumerate() {
        let continuation = index > 0;
        lines.push(dashboard_step_line(
            row,
            arrow,
            icon_mode,
            palette,
            continuation,
        ));
        if row.iter().any(|token| token.timer.is_some()) {
            lines.push(dashboard_step_timer_line(
                row,
                arrow,
                icon_mode,
                palette,
                continuation,
            ));
        }
        if row.iter().any(|token| token.cost.is_some()) {
            lines.push(dashboard_step_cost_line(
                row,
                arrow,
                icon_mode,
                palette,
                continuation,
            ));
        }
    }
    lines
}

fn dashboard_step_summary_line_count(
    steps: &[DashboardStepSummary],
    width: u16,
    icon_mode: IconMode,
) -> usize {
    dashboard_step_token_rows(
        steps,
        width.max(1),
        icon_mode,
        ThemePalette::default_theme(),
    )
    .iter()
    .map(|row| {
        1 + usize::from(row.iter().any(|token| token.timer.is_some()))
            + usize::from(row.iter().any(|token| token.cost.is_some()))
    })
    .sum::<usize>()
    .clamp(1, DASHBOARD_CARD_MAX_STEP_LINES)
}

fn dashboard_wrapped_step_rows(
    tokens: &[DashboardStepToken],
    width: u16,
    icon_mode: IconMode,
    truncated_style: Style,
) -> Vec<Vec<DashboardStepToken>> {
    let arrow = dashboard_step_arrow(icon_mode);
    let mut first = Vec::new();
    let mut used = usize::from(DASHBOARD_CARD_HORIZONTAL_PADDING);
    for token in tokens {
        let prefix_width = if first.is_empty() {
            0
        } else {
            display_width(arrow)
        };
        let token_width = prefix_width
            + display_width(&token.symbol)
            + 1
            + dashboard_step_token_label_width(token);
        if !first.is_empty() && used.saturating_add(token_width) > usize::from(width) {
            break;
        }
        used = used.saturating_add(token_width);
        first.push(token.clone());
    }
    if first.is_empty() {
        first.push(tokens[0].clone());
    }
    let mut remaining = tokens[first.len()..].to_vec();
    if dashboard_step_tokens_width(&remaining, arrow, icon_mode, true) > usize::from(width) {
        let ellipsis = DashboardStepToken {
            step_index: usize::MAX,
            symbol: pending_step_icon(icon_mode).to_owned(),
            label: "...".to_owned(),
            timer: None,
            cost: None,
            style: truncated_style,
            rework_group: None,
        };
        // Account for the marker when deciding how many real steps fit.
        remaining.push(ellipsis);
        while remaining.len() > 1
            && dashboard_step_tokens_width(&remaining, arrow, icon_mode, true) > usize::from(width)
        {
            remaining.remove(remaining.len() - 2);
        }
    }
    let mut rows = vec![first];
    if !remaining.is_empty() {
        rows.push(remaining);
    }
    rows
}

fn dashboard_first_plus_latest_step_rows(
    tokens: &[DashboardStepToken],
    width: u16,
    icon_mode: IconMode,
    truncated_style: Style,
) -> Vec<Vec<DashboardStepToken>> {
    if tokens.len() <= 1 {
        return vec![tokens.to_vec()];
    }
    let arrow = dashboard_step_arrow(icon_mode);
    let ellipsis = DashboardStepToken {
        step_index: usize::MAX,
        symbol: String::new(),
        label: "...".to_owned(),
        timer: None,
        cost: None,
        style: truncated_style,
        rework_group: None,
    };
    let mut one_row = vec![tokens[0].clone(), ellipsis.clone()];
    for start in 1..tokens.len() {
        let mut candidate = vec![tokens[0].clone(), ellipsis.clone()];
        candidate.extend(tokens[start..].iter().cloned());
        if dashboard_step_tokens_width(&candidate, arrow, icon_mode, false) <= usize::from(width) {
            one_row = candidate;
            break;
        }
    }
    if dashboard_step_tokens_width(&one_row, arrow, icon_mode, false) <= usize::from(width) {
        return vec![one_row];
    }

    let first = vec![tokens[0].clone()];
    let mut second = vec![ellipsis.clone()];
    for start in 1..tokens.len() {
        let mut candidate = vec![ellipsis.clone()];
        candidate.extend(tokens[start..].iter().cloned());
        if dashboard_step_tokens_width(&candidate, arrow, icon_mode, true) <= usize::from(width) {
            second = candidate;
            break;
        }
    }
    vec![first, second]
}

fn dashboard_step_tokens_width(
    tokens: &[DashboardStepToken],
    arrow: &str,
    icon_mode: IconMode,
    continuation: bool,
) -> usize {
    let continuation_width = if continuation {
        display_width(if icon_mode == IconMode::Ascii {
            "v "
        } else {
            "↓ "
        })
    } else {
        0
    };
    usize::from(DASHBOARD_CARD_HORIZONTAL_PADDING)
        + continuation_width
        + tokens
            .iter()
            .enumerate()
            .map(|(index, token)| {
                let prefix = if index == 0 { "" } else { arrow };
                display_width(prefix)
                    + display_width(&token.symbol)
                    + 1
                    + dashboard_step_token_label_width(token)
            })
            .sum::<usize>()
}

fn dashboard_step_token_label_width(token: &DashboardStepToken) -> usize {
    display_width(&token.label)
        .max(
            token
                .timer
                .as_deref()
                .map(display_width)
                .unwrap_or_default(),
        )
        .max(token.cost.as_deref().map(display_width).unwrap_or_default())
}

fn dashboard_step_icon(
    task_status: TaskStatus,
    status: crate::artifacts::StepStatus,
    attempts: u32,
    mode: IconMode,
) -> &'static str {
    dashboard_step_icon_for_frame(
        task_status,
        status,
        attempts,
        mode,
        tui_running_status_frame(),
    )
}

fn dashboard_step_icon_for_frame(
    task_status: TaskStatus,
    status: crate::artifacts::StepStatus,
    attempts: u32,
    mode: IconMode,
    frame: usize,
) -> &'static str {
    match status {
        crate::artifacts::StepStatus::Completed => tui_success_status_icon(mode),
        crate::artifacts::StepStatus::Pending if attempts > 0 => retry_step_icon(mode),
        crate::artifacts::StepStatus::Pending => pending_step_icon(mode),
        crate::artifacts::StepStatus::Running if task_status == TaskStatus::Running => {
            tui_running_status_icon(mode, frame)
        }
        crate::artifacts::StepStatus::Running => tui_running_status_icon(mode, 0),
        crate::artifacts::StepStatus::WaitingForUser => "?",
        crate::artifacts::StepStatus::Failed | crate::artifacts::StepStatus::Blocked => {
            tui_failure_status_icon(mode)
        }
        crate::artifacts::StepStatus::Skipped => "-",
    }
}

fn retry_step_icon(mode: IconMode) -> &'static str {
    match mode {
        IconMode::Ascii => "R",
        IconMode::Unicode => "↻",
        IconMode::Nerd => "",
    }
}

fn pending_step_icon(mode: IconMode) -> &'static str {
    match mode {
        IconMode::Ascii => ".",
        IconMode::Unicode | IconMode::Nerd => "○",
    }
}

fn dashboard_step_style(
    task_status: TaskStatus,
    status: crate::artifacts::StepStatus,
    attempts: u32,
    palette: ThemePalette,
) -> Style {
    match status {
        crate::artifacts::StepStatus::Completed if attempts > 1 => {
            Style::default().fg(palette.warning)
        }
        crate::artifacts::StepStatus::Completed => Style::default().fg(palette.success),
        crate::artifacts::StepStatus::Failed | crate::artifacts::StepStatus::Blocked => {
            Style::default().fg(palette.error)
        }
        crate::artifacts::StepStatus::Pending if attempts > 0 => {
            Style::default().fg(palette.warning)
        }
        crate::artifacts::StepStatus::Pending => tui_unexecuted_step_style(),
        crate::artifacts::StepStatus::WaitingForUser => Style::default()
            .fg(palette.warning)
            .add_modifier(Modifier::BOLD),
        crate::artifacts::StepStatus::Skipped => Style::default().fg(palette.skipped),
        crate::artifacts::StepStatus::Running => {
            if task_status == TaskStatus::Running {
                Style::default()
                    .fg(palette.accent)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(palette.warning)
            }
        }
    }
}

fn running_blink_on() -> bool {
    let nanos = OffsetDateTime::now_utc()
        .unix_timestamp_nanos()
        .unsigned_abs();
    (nanos / 500_000_000).is_multiple_of(2)
}

fn dashboard_title_line(
    title: &str,
    badge: Option<&str>,
    line_width: u16,
    title_style: Style,
    badge_style: Style,
    favorite: Option<&DashboardTitleFavoriteRenderPart>,
) -> (Line<'static>, Option<DashboardSubtaskBadgeRenderPart>) {
    let title = sanitize_plain_text(title);
    let badge = badge.map(sanitize_plain_text);
    let Some(badge) = badge else {
        let title_width = favorite
            .map(|favorite| {
                favorite
                    .x_offset
                    .saturating_sub(1)
                    .saturating_sub(usize::from(DASHBOARD_CARD_HORIZONTAL_PADDING))
            })
            .unwrap_or_else(|| {
                usize::from(line_width.saturating_sub(DASHBOARD_CARD_HORIZONTAL_PADDING))
            });
        let line = Line::from(vec![
            Span::raw(dashboard_card_padding()),
            Span::styled(
                truncate_display_width(&dashboard_card_title_display(&title), title_width),
                title_style,
            ),
        ]);
        return (line, None);
    };
    let line_width = usize::from(line_width);
    let padding = usize::from(DASHBOARD_CARD_HORIZONTAL_PADDING);
    let badge_width = display_width(&badge);
    let badge_end = favorite
        .map(|favorite| favorite.x_offset.saturating_sub(1))
        .unwrap_or(line_width);
    let badge_start = badge_end.saturating_sub(badge_width);
    let title_width = badge_start.saturating_sub(padding).saturating_sub(1);
    let title = truncate_display_width(&dashboard_card_title_display(&title), title_width);
    let title_display_width = display_width(&title);
    let spacer_width = badge_start
        .saturating_sub(padding)
        .saturating_sub(title_display_width)
        .min(
            line_width
                .saturating_sub(padding)
                .saturating_sub(title_display_width),
        );
    let badge_offset = padding
        .saturating_add(title_display_width)
        .saturating_add(spacer_width);
    let line = Line::from(vec![
        Span::raw(dashboard_card_padding()),
        Span::styled(title, title_style),
        Span::raw(" ".repeat(spacer_width)),
        Span::styled(badge, badge_style.add_modifier(Modifier::UNDERLINED)),
    ]);
    (
        line,
        Some(DashboardSubtaskBadgeRenderPart {
            x_offset: badge_offset,
            width: badge_width,
        }),
    )
}

fn dashboard_title_favorite_render_part(
    actions: &[DashboardCardAction],
    mode: IconMode,
    line_width: u16,
    palette: ThemePalette,
) -> Option<DashboardTitleFavoriteRenderPart> {
    let action = actions
        .iter()
        .copied()
        .find(|action| matches!(action, DashboardCardAction::Favorite(_)))?;
    let icon = dashboard_action_icon(action, mode);
    let width = display_width(icon);
    if width == 0 {
        return None;
    }
    Some(DashboardTitleFavoriteRenderPart {
        icon,
        style: dashboard_title_favorite_style(action, palette),
        x_offset: usize::from(line_width).saturating_sub(width),
        width,
        action,
    })
}

fn dashboard_title_favorite_style(action: DashboardCardAction, palette: ThemePalette) -> Style {
    match action {
        DashboardCardAction::Favorite(true) => Style::default()
            .fg(palette.warning)
            .add_modifier(Modifier::BOLD),
        DashboardCardAction::Favorite(false) => Style::default().fg(palette.muted),
        _ => Style::default(),
    }
}

fn render_dashboard_title_favorite(
    frame: &mut Frame<'_>,
    card_inner: Rect,
    favorite: Option<&DashboardTitleFavoriteRenderPart>,
) {
    let Some(favorite) = favorite else {
        return;
    };
    if card_inner.width == 0 || card_inner.height == 0 || favorite.width == 0 {
        return;
    }
    let x_offset = favorite.x_offset.min(usize::from(u16::MAX)) as u16;
    let x = card_inner.x.saturating_add(x_offset);
    let y = card_inner.y;
    let width = favorite.width.min(usize::from(u16::MAX)) as u16;
    if x >= card_inner.x.saturating_add(card_inner.width) || width == 0 {
        return;
    }
    frame.buffer_mut().set_line(
        x,
        y,
        &Line::from(Span::styled(favorite.icon, favorite.style)),
        width,
    );
}

fn dashboard_action_row_label_spans(
    labels: &[String],
    definitions: &[ConfiguredLabel<Color>],
    label_colors: &BTreeMap<String, String>,
    label_budget: usize,
    palette: ThemePalette,
) -> Vec<Span<'static>> {
    let chips = task_label_chips(labels, definitions, label_colors, palette);
    if chips.is_empty() || label_budget == 0 {
        return Vec::new();
    }
    let full_width =
        chips.iter().map(|c| display_width(&c.text)).sum::<usize>() + chips.len().saturating_sub(1);
    if full_width <= label_budget {
        let mut spans = Vec::new();
        for chip in &chips {
            if !spans.is_empty() {
                spans.push(Span::raw(" "));
            }
            spans.push(Span::styled(chip.text.clone(), chip.style));
        }
        return spans;
    }
    if label_budget <= 1 {
        return Vec::new();
    }
    if chips.len() > 1 {
        let mut used = 0usize;
        let mut complete = 0usize;
        for (index, chip) in chips.iter().enumerate() {
            let chip_width = display_width(&chip.text);
            let candidate = if index == 0 {
                chip_width
            } else {
                used + 1 + chip_width
            };
            if candidate < label_budget {
                used = candidate;
                complete = index + 1;
            } else {
                break;
            }
        }
        if complete > 0 {
            let mut spans = Vec::new();
            for chip in &chips[..complete] {
                if !spans.is_empty() {
                    spans.push(Span::raw(" "));
                }
                spans.push(Span::styled(chip.text.clone(), chip.style));
            }
            if used + 2 <= label_budget {
                spans.push(Span::raw(" "));
            }
            spans.push(Span::styled("…".to_owned(), palette.muted_style()));
            return spans;
        }
    }
    let first = &chips[0];
    let target_width = label_budget.saturating_sub(1);
    let content_budget = if first.padded {
        target_width.saturating_sub(1)
    } else {
        target_width
    };
    let mut prefix = String::new();
    let mut used_width = 0usize;
    for ch in first.label.chars() {
        let mut buffer = [0; 4];
        let char_width = display_width(ch.encode_utf8(&mut buffer));
        if used_width.saturating_add(char_width) > content_budget {
            break;
        }
        prefix.push(ch);
        used_width = used_width.saturating_add(char_width);
    }
    if prefix.is_empty() {
        return Vec::new();
    }
    let text = if first.padded {
        format!(" {prefix}")
    } else {
        prefix
    };
    vec![
        Span::styled(text, first.style),
        Span::styled("…".to_owned(), palette.muted_style()),
    ]
}

fn dashboard_status_line(
    card: &DashboardCard,
    width: u16,
    status_style: Style,
    metadata_style: Style,
    palette: ThemePalette,
) -> Line<'static> {
    let line_width = usize::from(width);
    if line_width == 0 {
        return Line::from(Vec::<Span<'static>>::new());
    }

    let status = sanitize_plain_text(&card.status);
    let status_width = display_width(&status);
    if status_width >= line_width {
        return Line::from(Span::styled(
            truncate_display_width(&status, line_width),
            status_style,
        ));
    }

    let gap_width = 2.min(line_width.saturating_sub(status_width));
    let metadata_width = line_width
        .saturating_sub(status_width)
        .saturating_sub(gap_width);
    let metadata_segments =
        dashboard_status_metadata(card, metadata_width, metadata_style, palette);
    let mut metadata_spans = dashboard_truncated_styled_spans(metadata_segments, metadata_width);
    let spacer_width = line_width
        .saturating_sub(usize::from(spans_width(&metadata_spans)))
        .saturating_sub(status_width);

    metadata_spans.push(Span::styled(" ".repeat(spacer_width), metadata_style));
    metadata_spans.push(Span::styled(status, status_style));
    Line::from(metadata_spans)
}

fn dashboard_status_metadata(
    card: &DashboardCard,
    width: usize,
    style: Style,
    palette: ThemePalette,
) -> Vec<DashboardStyledTextSegment> {
    let id = card
        .task_id
        .map(short_task_id)
        .unwrap_or_else(|| "--------".to_owned());
    let metadata = &card.aggregate_metadata;
    if let [elapsed, cost, activity, ..] = metadata.parts.as_slice()
        && let Some(DashboardRetry { icon, duration }) = &activity.retry
        && 4 + display_width(&id) + metadata.display_width() > width
    {
        // Keep the wait intact as optional fields fall away.
        let short = format!("{icon} 429 · {duration}");
        let timer = format!("{icon} {duration}");
        let warning = activity.tone.style(style, palette);
        for (prefix, indicator) in [
            (
                format!("  {id}  {}  {}  ", elapsed.text, cost.text),
                &activity.text,
            ),
            (format!("  {id}  {}  ", elapsed.text), &activity.text),
            (format!("  {id}  "), &activity.text),
            (format!("  {id}  "), &short),
            ("  ".to_owned(), &short),
            (String::new(), &short),
            (String::new(), &timer),
            (String::new(), duration),
        ] {
            if display_width(&prefix) + display_width(indicator) <= width {
                return vec![
                    DashboardStyledTextSegment::new(prefix, style),
                    DashboardStyledTextSegment::new(indicator, warning),
                ];
            }
        }
        return Vec::new();
    }
    let mut segments = vec![
        DashboardStyledTextSegment::new("  ", style),
        DashboardStyledTextSegment::new(id, style),
        DashboardStyledTextSegment::new("  ", style),
    ];
    segments.extend(metadata.styled_segments(style, palette));
    if metadata.compactions > 0 {
        let used = dashboard_styled_segments_display_width(&segments);
        for label in ["Compactions", "Cmp"] {
            let text = format!("{label} {}", metadata.compactions);
            if used + 2 + display_width(&text) <= width {
                segments.push(DashboardStyledTextSegment::new("  ", style));
                segments.push(DashboardStyledTextSegment::new(text, style));
                break;
            }
        }
    }
    segments
}

fn dashboard_truncated_styled_spans(
    segments: Vec<DashboardStyledTextSegment>,
    max_width: usize,
) -> Vec<Span<'static>> {
    if max_width == 0 {
        return Vec::new();
    }
    if dashboard_styled_segments_display_width(&segments) <= max_width {
        return segments
            .into_iter()
            .filter(|segment| !segment.text.is_empty())
            .map(|segment| Span::styled(segment.text, segment.style))
            .collect();
    }

    let ellipsis = "…";
    let ellipsis_width = display_width(ellipsis);
    let default_style = segments
        .first()
        .map(|segment| segment.style)
        .unwrap_or_default();
    if max_width <= ellipsis_width {
        return vec![Span::styled(
            ellipsis.chars().take(max_width).collect::<String>(),
            default_style,
        )];
    }

    let target_width = max_width.saturating_sub(ellipsis_width);
    let mut spans = Vec::new();
    let mut used_width = 0usize;
    let mut ellipsis_style = default_style;
    'segments: for segment in segments {
        let mut text = String::new();
        for ch in segment.text.chars() {
            let mut buffer = [0; 4];
            let char_width = display_width(ch.encode_utf8(&mut buffer));
            if used_width.saturating_add(char_width) > target_width {
                ellipsis_style = segment.style;
                if !text.is_empty() {
                    spans.push(Span::styled(text, segment.style));
                }
                break 'segments;
            }
            text.push(ch);
            used_width = used_width.saturating_add(char_width);
        }
        if !text.is_empty() {
            spans.push(Span::styled(text, segment.style));
        }
        ellipsis_style = segment.style;
    }
    spans.push(Span::styled(ellipsis.to_owned(), ellipsis_style));
    spans
}

fn dashboard_styled_segments_display_width(segments: &[DashboardStyledTextSegment]) -> usize {
    segments
        .iter()
        .map(|segment| display_width(&segment.text))
        .sum()
}

fn dashboard_card_title_display(title: &str) -> String {
    let mut rendered = String::new();
    let mut capitalized = false;
    for ch in title.chars() {
        if !capitalized && ch.is_alphabetic() {
            rendered.extend(ch.to_uppercase());
            capitalized = true;
        } else {
            rendered.push(ch);
        }
    }
    rendered
}

fn dashboard_title_separator_line(width: u16, border_style: Style) -> Line<'static> {
    Line::from(Span::styled("─".repeat(width as usize), border_style))
}

fn dashboard_step_strip_width(steps: &[DashboardStepSummary], icon_mode: IconMode) -> usize {
    let arrow = dashboard_step_arrow(icon_mode);
    usize::from(DASHBOARD_CARD_HORIZONTAL_PADDING)
        + steps
            .iter()
            .enumerate()
            .map(|(index, step)| {
                let prefix = if index == 0 { "" } else { arrow };
                let symbol = step.symbol(icon_mode);
                let label_width = display_width(&step.label)
                    .max(step.timer.as_deref().map(display_width).unwrap_or_default())
                    .max(step.cost.as_deref().map(display_width).unwrap_or_default());
                display_width(prefix) + display_width(symbol) + 1 + label_width
            })
            .sum::<usize>()
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::buffer::Buffer;

    #[test]
    fn difficulty_badge_narrow_and_progress_fit() {
        use crate::artifacts::Difficulty;
        let temp = crate::test_support::TestTempDir::new().unwrap();
        let root = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
        let mut app = TuiApp::new(root.clone()).unwrap();
        app.recent_tasks = vec![dashboard_test_task(&root, "plan", TaskStatus::Running)];
        let mut card = app.dashboard_cards().remove(0);
        card.aggregate_metadata.agents = 5;
        for theme in crate::tui::config::THEME_INFOS {
            let palette = (theme.palette)();
            for (rating, name, color) in [
                (Difficulty::High, "7–8/10", palette.error),
                (Difficulty::Medium, "4–6/10", palette.warning),
                (Difficulty::Low, "1–3/10", palette.success),
            ] {
                let prefix = Span::styled("Difficulty: ", palette.text_style());
                let style = Style::default().fg(color).add_modifier(Modifier::BOLD);
                let value = Span::styled(name, style);
                let full = Line::from(vec![prefix, value.clone()]);
                let compact = Line::from(value);
                let mut saw_progress = false;
                for width in 0..100 {
                    let area = Rect::new(1, 0, width, 10);
                    if usize::from(width) < compact.width() + 2 {
                        assert!(difficulty_badge(area, rating, None, false, palette).is_none());
                        continue;
                    }
                    let (badge, label) =
                        difficulty_badge(area, rating, None, false, palette).unwrap();
                    let expected = if usize::from(width) >= full.width() + 2 {
                        &full
                    } else {
                        &compact
                    };
                    assert_eq!(&label, expected);
                    let w = expected.width() as u16;
                    assert_eq!(badge, Rect::new(area.x + (width - w) / 2, 9, w, 1));
                    let space = area.right() - badge.right();
                    let lines =
                        dashboard_progress_label(&card, area, Some(badge), palette, true, true);
                    if let Some(right) = &lines.right {
                        assert!(right.width() < usize::from(space));
                        saw_progress = true;
                    }
                    if let Some(left) = &lines.left {
                        assert!(left.width() < usize::from(badge.x - area.x));
                        saw_progress = true;
                    }
                }
                assert!(saw_progress);
            }
        }
    }

    #[test]
    fn difficulty_badge_xhigh_preserves_compact_and_score_only_layouts() {
        use crate::artifacts::Difficulty;
        for palette in [
            ThemePalette::default_theme(),
            ThemePalette::dark(),
            ThemePalette::light(),
            ThemePalette::high_contrast(),
        ] {
            let base = Style::default()
                .fg(palette.error)
                .add_modifier(Modifier::BOLD | Modifier::UNDERLINED);
            for (score, ascii) in [(None, false), (Some(9), false), (Some(10), true)] {
                for width in 0..40u16 {
                    let area = Rect::new(1, 0, width, 10);
                    let available = width.saturating_sub(2) as usize;
                    let name = Difficulty::XHigh.compact(score, available, ascii);
                    let Some((badge, label)) =
                        difficulty_badge(area, Difficulty::XHigh, score, ascii, palette)
                    else {
                        assert!(name.chars().count() > available);
                        continue;
                    };
                    assert!(name.chars().count() <= available);
                    let value_spans = difficulty_label_spans(Difficulty::XHigh, &name, palette);
                    let value_width = value_spans.iter().map(Span::width).sum::<usize>();
                    let include_prefix = Span::styled("Difficulty: ", palette.text_style()).width()
                        + value_width
                        <= available;
                    let expected_text = if include_prefix {
                        format!("Difficulty: {name}")
                    } else {
                        name
                    };
                    assert_eq!(label.to_string(), expected_text);
                    let expected_width = expected_text.chars().count() as u16;
                    assert_eq!(
                        badge,
                        Rect::new(
                            area.x + (width - expected_width) / 2,
                            area.bottom() - 1,
                            expected_width,
                            1
                        )
                    );
                    let prefix_width = if include_prefix {
                        "Difficulty: ".len()
                    } else {
                        0
                    };
                    for (index, (_ch, style)) in label
                        .spans
                        .iter()
                        .flat_map(|span| span.content.chars().map(move |ch| (ch, span.style)))
                        .enumerate()
                    {
                        if index < prefix_width {
                            assert_eq!(style, palette.text_style());
                        } else {
                            assert_eq!(style, base);
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn dashboard_pending_step_styles_distinguish_unexecuted_from_retry() {
        for palette in [
            ThemePalette::default_theme(),
            ThemePalette::dark(),
            ThemePalette::light(),
            ThemePalette::high_contrast(),
        ] {
            let unexecuted = dashboard_step_style(
                TaskStatus::Running,
                crate::artifacts::StepStatus::Pending,
                0,
                palette,
            );
            assert_eq!(unexecuted, tui_unexecuted_step_style());
            assert_eq!(unexecuted, Style::default().fg(Color::DarkGray));
            assert_eq!(unexecuted.fg, Some(Color::DarkGray));

            let retry = dashboard_step_style(
                TaskStatus::Running,
                crate::artifacts::StepStatus::Pending,
                1,
                palette,
            );
            assert_eq!(retry.fg, Some(palette.warning));
            assert_eq!(retry, Style::default().fg(palette.warning));
        }
    }

    #[test]
    fn dashboard_progress_prioritizes_complete_readings_and_preserves_colors() {
        use crate::agent_progress::Context;

        let temp = crate::test_support::TestTempDir::new().unwrap();
        let root = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
        let mut app = TuiApp::new(root.clone()).unwrap();
        app.recent_tasks = vec![dashboard_test_task(&root, "plan", TaskStatus::Running)];
        let mut card = app.dashboard_cards().remove(0);
        let palette = app.palette;
        let label = |card: &DashboardCard, w: u16| {
            dashboard_progress_label(card, Rect::new(0, 0, w, 8), None, palette, true, true)
        };
        let both_empty = |lines: &DashboardProgressLines| {
            assert!(
                lines.left.is_none()
                    && lines.right.is_none()
                    && lines.checklist_span.is_none()
                    && lines.agents_span.is_none()
                    && lines.context_span.is_none()
            );
        };
        both_empty(&label(&card, 80));
        card.aggregate_metadata.checklist = Some("2/5".into());
        both_empty(&label(&card, 5));
        let lines = label(&card, 14);
        assert_eq!(lines.left.unwrap().to_string(), " 2/5");
        assert!(lines.right.is_none());
        assert_eq!(lines.checklist_span, Some((1, 3)));
        card.aggregate_metadata.context = Some(Context {
            used: 16,
            capacity: Some(100),
        });
        // Both sides fit together at width 15 (titles 13 = 4 + 9).
        let lines = label(&card, 15);
        assert_eq!(lines.left.unwrap().to_string(), " 2/5");
        let right = lines.right.unwrap();
        assert_eq!(right.to_string(), " ctx 16% ");
        assert_eq!(right.alignment, Some(ratatui::layout::Alignment::Right));
        // One cell narrower drops the count, never the context reading.
        let lines = label(&card, 14);
        assert!(lines.left.is_none() && lines.checklist_span.is_none());
        assert_eq!(lines.right.unwrap().to_string(), " ctx 16% ");
        assert_eq!(label(&card, 11).right.unwrap().to_string(), " ctx 16% ");
        // Too narrow for context: the count alone still fits on the left.
        let lines = label(&card, 10);
        assert_eq!(lines.left.unwrap().to_string(), " 2/5");
        assert!(lines.right.is_none());
        both_empty(&label(&card, 4));

        for (used, color) in [
            (79, palette.muted),
            (80, palette.warning),
            (95, palette.error),
        ] {
            card.aggregate_metadata.context = Some(Context {
                used,
                capacity: Some(100),
            });
            let lines = label(&card, 24);
            assert_eq!(lines.left.unwrap().to_string(), " 2/5");
            let right = lines.right.unwrap();
            assert_eq!(right.to_string(), format!(" ctx {used}% "));
            for span in right.spans {
                let expected = if span.content.starts_with("ctx") {
                    color
                } else {
                    palette.muted
                };
                assert_eq!(span.style.fg, Some(expected));
            }
        }
        card.aggregate_metadata.context = Some(Context {
            used: 500,
            capacity: None,
        });
        let lines = label(&card, 13);
        assert!(lines.left.is_none());
        assert_eq!(lines.right.unwrap().to_string(), " ctx 500 ");
        card.aggregate_metadata.context = Some(Context {
            used: 123_456_000,
            capacity: None,
        });
        let lines = label(&card, 14);
        assert_eq!(lines.left.unwrap().to_string(), " 2/5");
        assert!(lines.right.is_none());
        card.running = false;
        both_empty(&label(&card, 80));
        card.waiting_for_user = true;
        both_empty(&label(&card, 14));
        card.aggregate_metadata.context = None;
        both_empty(&label(&card, 80));
        card.aggregate_metadata.context = Some(Context {
            used: 80,
            capacity: Some(100),
        });
        let lines = label(&card, 80);
        assert!(lines.left.is_none());
        let right = lines.right.unwrap();
        assert_eq!(right.to_string(), " ctx 80% ");
        assert_eq!(right.spans[1].style.fg, Some(palette.warning));
        card.running = true;
        card.waiting_for_user = false;
        card.aggregate_metadata.agents = 2;
        let lines = label(&card, 80);
        assert_eq!(lines.left.unwrap().to_string(), " 2/5");
        assert_eq!(lines.right.unwrap().to_string(), " Agents 2 · ctx 80% ");
    }

    #[test]
    fn dashboard_progress_label_checklist_span_offsets_and_underline() {
        use crate::agent_progress::Context;

        let temp = crate::test_support::TestTempDir::new().unwrap();
        let root = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
        let mut app = TuiApp::new(root.clone()).unwrap();
        app.recent_tasks = vec![dashboard_test_task(&root, "plan", TaskStatus::Running)];
        let mut card = app.dashboard_cards().remove(0);
        let palette = app.palette;
        let area80 = Rect::new(10, 0, 80, 8);
        let empty = |lines: &DashboardProgressLines| {
            lines.left.is_none()
                && lines.right.is_none()
                && lines.checklist_span.is_none()
                && lines.agents_span.is_none()
                && lines.context_span.is_none()
        };
        assert!(empty(&dashboard_progress_label(
            &card, area80, None, palette, true, true
        )));

        // The returned span must name exactly the underlined count cells:
        // underline appears on that span alone, in the muted color, while
        // padding, separators and adjacent readings stay plain.
        let check = |card: &DashboardCard,
                     card_area: Rect,
                     badge_area: Option<Rect>,
                     expected_left: Option<&str>,
                     expected_right: Option<&str>,
                     span: Option<(usize, usize)>| {
            let lines = dashboard_progress_label(card, card_area, badge_area, palette, true, true);
            assert_eq!(
                lines.left.as_ref().map(Line::to_string).as_deref(),
                expected_left,
                "left line"
            );
            assert_eq!(
                lines.right.as_ref().map(Line::to_string).as_deref(),
                expected_right,
                "right line"
            );
            assert_eq!(lines.checklist_span, span, "checklist span");
            if let Some(left) = &lines.left {
                assert_eq!(left.alignment, Some(ratatui::layout::Alignment::Left));
                let mut x = 0usize;
                for text_span in &left.spans {
                    let is_count = text_span.content.contains('/');
                    if is_count {
                        assert!(text_span.style.add_modifier.contains(Modifier::UNDERLINED));
                        assert_eq!(text_span.style.fg, Some(palette.muted));
                        assert_eq!(Some((x, text_span.width())), span);
                    } else {
                        assert!(
                            !text_span.style.add_modifier.contains(Modifier::UNDERLINED),
                            "unexpected underline on {:?}",
                            text_span.content
                        );
                    }
                    x += text_span.width();
                }
                assert_eq!(x, left.width());
            }
            if let Some(right) = &lines.right {
                assert_eq!(right.alignment, Some(ratatui::layout::Alignment::Right));
                // The agents span names exactly the underlined cells on the
                // right; context, separators, and spacing stay plain.
                let expected_span = |needle: &str| -> Option<(usize, usize)> {
                    let text = expected_right?;
                    let start = text.find(needle)?;
                    let rest = &text[start..];
                    let end = rest.find(" · ").unwrap_or(rest.len());
                    let word = rest[..end].trim_end();
                    Some((display_width(&text[..start]), display_width(word)))
                };
                assert_eq!(lines.agents_span, expected_span("Agents"), "agents span");
                assert_eq!(lines.context_span, expected_span("ctx"), "context span");
                let mut x = 0usize;
                let mut underlined = None;
                for text_span in &right.spans {
                    if text_span.style.add_modifier.contains(Modifier::UNDERLINED) {
                        assert_eq!(text_span.style.fg, Some(palette.muted));
                        assert!(
                            text_span.content.starts_with("Agents"),
                            "unexpected underline on {:?}",
                            text_span.content
                        );
                        assert!(underlined.is_none(), "right line underlined twice");
                        underlined = Some((x, text_span.width()));
                    }
                    x += text_span.width();
                }
                assert_eq!(
                    underlined, lines.agents_span,
                    "right underline matches span"
                );
                assert_eq!(x, right.width());
            } else {
                assert_eq!(lines.agents_span, None);
                assert_eq!(lines.context_span, None);
            }
            if let (Some((offset, width)), Some(left)) = (span, &lines.left) {
                let cells: String = left.to_string().chars().skip(offset).take(width).collect();
                let expected_cells: String = expected_left
                    .unwrap()
                    .chars()
                    .skip(offset)
                    .take(width)
                    .collect();
                assert_eq!(cells, expected_cells);
            }
        };

        card.aggregate_metadata.checklist = Some("2/5".into());
        check(&card, area80, None, Some(" 2/5"), None, Some((1, 3)));
        card.aggregate_metadata.agents = 2;
        check(
            &card,
            area80,
            None,
            Some(" 2/5"),
            Some(" Agents 2 "),
            Some((1, 3)),
        );
        card.aggregate_metadata.context = Some(Context {
            used: 16,
            capacity: Some(100),
        });
        check(
            &card,
            area80,
            None,
            Some(" 2/5"),
            Some(" Agents 2 · ctx 16% "),
            Some((1, 3)),
        );
        card.aggregate_metadata.agents = 0;
        check(
            &card,
            area80,
            None,
            Some(" 2/5"),
            Some(" ctx 16% "),
            Some((1, 3)),
        );
        card.aggregate_metadata.checklist = None;
        card.aggregate_metadata.agents = 2;
        check(
            &card,
            area80,
            None,
            None,
            Some(" Agents 2 · ctx 16% "),
            None,
        );
        card.aggregate_metadata.context = None;
        card.aggregate_metadata.agents = 0;
        assert!(empty(&dashboard_progress_label(
            &card, area80, None, palette, true, true
        )));

        card.aggregate_metadata.checklist = Some("12/34".into());
        card.aggregate_metadata.agents = 12;
        card.aggregate_metadata.context = Some(Context {
            used: 9,
            capacity: Some(100),
        });
        check(
            &card,
            area80,
            None,
            Some(" 12/34"),
            Some(" Agents 12 · ctx 9% "),
            Some((1, 5)),
        );

        // Without the Dashboard scope the same lines stay plain: the count
        // is not underlined, so nothing looks clickable.
        let plain = dashboard_progress_label(&card, area80, None, palette, false, true);
        assert_eq!(plain.left.unwrap().to_string(), " 12/34");
        assert_eq!(plain.checklist_span, Some((1, 5)));
        let plain_lines = dashboard_progress_label(&card, area80, None, palette, false, true);
        for line in plain_lines.left.iter().chain(plain_lines.right.iter()) {
            for text_span in &line.spans {
                assert!(
                    !text_span.style.add_modifier.contains(Modifier::UNDERLINED),
                    "unexpected underline on {:?}",
                    text_span.content
                );
                if text_span.content.contains('/') {
                    assert_eq!(text_span.style.fg, Some(palette.muted));
                }
            }
        }

        // Waiting suppresses both counts; only the context reading remains.
        card.running = false;
        card.waiting_for_user = true;
        check(&card, area80, None, None, Some(" ctx 9% "), None);
        card.waiting_for_user = false;
        assert!(empty(&dashboard_progress_label(
            &card, area80, None, palette, true, true
        )));

        // Fitting keeps the context priority: narrowing drops the count
        // together with its span instead of truncating it.
        card.running = true;
        card.aggregate_metadata.checklist = Some("2/5".into());
        card.aggregate_metadata.agents = 0;
        card.aggregate_metadata.context = Some(Context {
            used: 16,
            capacity: Some(100),
        });
        check(
            &card,
            Rect::new(0, 0, 14, 8),
            None,
            None,
            Some(" ctx 16% "),
            None,
        );
        check(
            &card,
            Rect::new(0, 0, 15, 8),
            None,
            Some(" 2/5"),
            Some(" ctx 16% "),
            Some((1, 3)),
        );

        // Each side of a centered badge is budgeted independently.
        check(
            &card,
            area80,
            Some(Rect::new(40, 7, 20, 1)),
            Some(" 2/5"),
            Some(" ctx 16% "),
            Some((1, 3)),
        );
        // A badge crowding the left edge drops only the count.
        check(
            &card,
            area80,
            Some(Rect::new(14, 7, 20, 1)),
            None,
            Some(" ctx 16% "),
            None,
        );
        // A badge crowding the right edge drops only the right readings.
        check(
            &card,
            area80,
            Some(Rect::new(72, 7, 10, 1)),
            Some(" 2/5"),
            None,
            Some((1, 3)),
        );

        card.aggregate_metadata.agents = 2;
        for width in 0..=48u16 {
            let lines = dashboard_progress_label(
                &card,
                Rect::new(0, 0, width, 8),
                None,
                palette,
                true,
                true,
            );
            let titles = usize::from(width.saturating_sub(2));
            let total = lines.left.as_ref().map_or(0, Line::width)
                + lines.right.as_ref().map_or(0, Line::width);
            assert!(total <= titles, "width {width}: sides overlap");
            for (line, is_left) in [(lines.left.as_ref(), true), (lines.right.as_ref(), false)] {
                let Some(line) = line else { continue };
                let text = line.to_string();
                assert!(!text.contains("List "), "width {width}: {text:?}");
                assert!(text.len() <= titles.max(text.len()), "width {width}");
                let mut x = 0usize;
                let mut underlined = None;
                for span_text in &line.spans {
                    if span_text.style.add_modifier.contains(Modifier::UNDERLINED) {
                        assert!(underlined.is_none(), "width {width}: {text:?}");
                        assert_eq!(span_text.style.fg, Some(palette.muted));
                        underlined = Some((x, span_text.width(), span_text.content.to_string()));
                    }
                    x += span_text.width();
                }
                if is_left {
                    match (lines.checklist_span, underlined) {
                        (Some((offset, span_width)), Some((x, underlined_width, text))) => {
                            assert_eq!((offset, span_width), (x, underlined_width));
                            assert_eq!(text, "2/5");
                        }
                        (None, None) => {}
                        pair => panic!("width {width}: mismatched span {pair:?}"),
                    }
                } else {
                    match (lines.agents_span, underlined) {
                        (Some((offset, span_width)), Some((x, underlined_width, text))) => {
                            assert_eq!((offset, span_width), (x, underlined_width));
                            assert_eq!(text, "Agents 2");
                        }
                        (None, None) => {}
                        pair => panic!("width {width}: mismatched agents span {pair:?}"),
                    }
                    if let Some((offset, span_width)) = lines.context_span {
                        let segment: String = text.chars().skip(offset).take(span_width).collect();
                        assert!(segment.starts_with("ctx"), "width {width}: {segment:?}");
                    }
                }
            }
            if lines.left.is_some() {
                assert_eq!(lines.checklist_span, Some((1, 3)), "width {width}");
            }
            if lines.right.is_none() {
                assert_eq!(lines.agents_span, None, "width {width}");
                assert_eq!(lines.context_span, None, "width {width}");
            }
        }
    }

    #[test]
    fn dashboard_progress_label_hides_counts_when_inline_panel_placed() {
        use crate::agent_progress::Context;

        let temp = crate::test_support::TestTempDir::new().unwrap();
        let root = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
        let mut app = TuiApp::new(root.clone()).unwrap();
        app.recent_tasks = vec![dashboard_test_task(&root, "plan", TaskStatus::Running)];
        let mut card = app.dashboard_cards().remove(0);
        let palette = app.palette;
        let area80 = Rect::new(10, 0, 80, 8);
        card.aggregate_metadata.checklist = Some("2/5".into());
        card.aggregate_metadata.agents = 2;
        card.aggregate_metadata.context = Some(Context {
            used: 16,
            capacity: Some(100),
        });
        assert!(card.running && !card.waiting_for_user);

        for underline_progress in [true, false] {
            let lines =
                dashboard_progress_label(&card, area80, None, palette, underline_progress, false);
            assert!(lines.left.is_none());
            assert_eq!(lines.checklist_span, None);
            assert_eq!(lines.agents_span, None);
            let right = lines.right.expect("context reading");
            assert_eq!(right.to_string(), " ctx 16% ");
            assert_eq!(right.alignment, Some(ratatui::layout::Alignment::Right));
            assert_eq!(lines.context_span, Some((1, display_width("ctx 16%"))));
            for span in &right.spans {
                assert!(
                    !span.style.add_modifier.contains(Modifier::UNDERLINED),
                    "unexpected underline on {:?}",
                    span.content
                );
            }
        }

        let empty = |lines: &DashboardProgressLines| {
            lines.left.is_none()
                && lines.right.is_none()
                && lines.checklist_span.is_none()
                && lines.agents_span.is_none()
                && lines.context_span.is_none()
        };

        // Context colors and thresholds are unchanged.
        for (used, color) in [
            (79, palette.muted),
            (80, palette.warning),
            (95, palette.error),
        ] {
            card.aggregate_metadata.context = Some(Context {
                used,
                capacity: Some(100),
            });
            let lines = dashboard_progress_label(&card, area80, None, palette, true, false);
            let right = lines.right.expect("context reading");
            assert_eq!(right.to_string(), format!(" ctx {used}% "));
            for span in right.spans {
                let expected = if span.content.starts_with("ctx") {
                    color
                } else {
                    palette.muted
                };
                assert_eq!(span.style.fg, Some(expected));
            }
        }

        // Without context nothing remains once the counts are hidden.
        card.aggregate_metadata.context = None;
        assert!(empty(&dashboard_progress_label(
            &card, area80, None, palette, true, false
        )));

        card.aggregate_metadata.context = Some(Context {
            used: 16,
            capacity: Some(100),
        });
        // Narrow cards budget only the context reading without competing
        // against hidden counts.
        let lines =
            dashboard_progress_label(&card, Rect::new(0, 0, 14, 8), None, palette, true, false);
        assert!(lines.left.is_none() && lines.checklist_span.is_none());
        assert_eq!(lines.right.unwrap().to_string(), " ctx 16% ");
        let lines =
            dashboard_progress_label(&card, Rect::new(0, 0, 11, 8), None, palette, true, false);
        assert_eq!(lines.right.unwrap().to_string(), " ctx 16% ");
        assert!(empty(&dashboard_progress_label(
            &card,
            Rect::new(0, 0, 10, 8),
            None,
            palette,
            true,
            false
        )));

        // The badge budgets both sides independently; a hidden left count
        // never reserves space or returns when the right side is crowded.
        let lines = dashboard_progress_label(
            &card,
            area80,
            Some(Rect::new(40, 7, 20, 1)),
            palette,
            true,
            false,
        );
        assert!(lines.left.is_none() && lines.checklist_span.is_none());
        assert_eq!(lines.right.unwrap().to_string(), " ctx 16% ");
        let lines = dashboard_progress_label(
            &card,
            area80,
            Some(Rect::new(14, 7, 20, 1)),
            palette,
            true,
            false,
        );
        assert!(lines.left.is_none() && lines.checklist_span.is_none());
        assert_eq!(lines.right.unwrap().to_string(), " ctx 16% ");
        assert!(empty(&dashboard_progress_label(
            &card,
            area80,
            Some(Rect::new(72, 7, 10, 1)),
            palette,
            true,
            false
        )));

        // Waiting-for-user cards still keep their context reading.
        card.running = false;
        card.waiting_for_user = true;
        let lines = dashboard_progress_label(&card, area80, None, palette, true, false);
        assert!(lines.left.is_none() && lines.checklist_span.is_none());
        assert_eq!(lines.right.unwrap().to_string(), " ctx 16% ");
        assert_eq!(lines.agents_span, None);
    }

    #[test]
    fn dashboard_progress_rect_maps_both_alignments() {
        let card = Rect::new(10, 5, 40, 8);
        // Titles area spans x 11..49 on the bottom row (y 12); the
        // left-aligned line starts at x 11 regardless of its width.
        assert_eq!(
            dashboard_progress_rect(card, 4, (1, 3), false),
            Some(Rect::new(12, 12, 3, 1))
        );
        assert_eq!(
            dashboard_progress_rect(card, 10, (1, 8), false),
            Some(Rect::new(12, 12, 8, 1))
        );
        assert_eq!(
            dashboard_progress_rect(card, 10, (2, 8), false),
            Some(Rect::new(13, 12, 8, 1))
        );
        assert_eq!(
            dashboard_progress_rect(card, 38, (30, 8), false),
            Some(Rect::new(41, 12, 8, 1))
        );
        // Right-aligned lines end at the titles area's right edge, so
        // the same span lands further right in a narrower line.
        assert_eq!(
            dashboard_progress_rect(card, 20, (1, 8), true),
            Some(Rect::new(30, 12, 8, 1))
        );
        assert_eq!(
            dashboard_progress_rect(card, 10, (1, 8), true),
            Some(Rect::new(40, 12, 8, 1))
        );
        assert_eq!(
            dashboard_progress_rect(card, 38, (30, 8), true),
            Some(Rect::new(41, 12, 8, 1))
        );
        assert_eq!(
            dashboard_progress_rect(card, 10, (0, 10), true),
            Some(Rect::new(39, 12, 10, 1))
        );
        // Impossible placements omit the target instead of guessing.
        for right_aligned in [false, true] {
            assert_eq!(
                dashboard_progress_rect(card, 39, (1, 8), right_aligned),
                None
            );
            assert_eq!(
                dashboard_progress_rect(card, 10, (3, 8), right_aligned),
                None
            );
            assert_eq!(
                dashboard_progress_rect(card, 10, (1, 0), right_aligned),
                None
            );
            assert_eq!(
                dashboard_progress_rect(card, 0, (0, 1), right_aligned),
                None
            );
            assert_eq!(
                dashboard_progress_rect(card, usize::MAX, (1, 8), right_aligned),
                None
            );
            assert_eq!(
                dashboard_progress_rect(Rect::new(0, 0, 2, 4), 1, (0, 1), right_aligned),
                None
            );
            assert_eq!(
                dashboard_progress_rect(Rect::new(0, 0, 10, 0), 4, (1, 2), right_aligned),
                None
            );
            assert_eq!(
                dashboard_progress_rect(card, 10, (usize::MAX, 1), right_aligned),
                None
            );
            assert_eq!(
                dashboard_progress_rect(card, 10, (10, 1), right_aligned),
                None
            );
            assert_eq!(
                dashboard_progress_rect(Rect::new(u16::MAX, 0, 10, 8), 4, (1, 2), right_aligned),
                None
            );
            assert_eq!(
                dashboard_progress_rect(Rect::new(0, u16::MAX, 10, 2), 4, (1, 2), right_aligned),
                None
            );
        }
        for (line_width, span, right_aligned) in
            [(8, (1, 6), false), (38, (30, 8), true), (4, (1, 2), false)]
        {
            let rect = dashboard_progress_rect(card, line_width, span, right_aligned).unwrap();
            assert!(rect.x > card.x && rect.right() < card.right(), "{rect:?}");
            assert_eq!(rect.y, card.bottom() - 1);
        }
        assert!(dashboard_progress_rects_intersect(
            Rect::new(10, 12, 5, 1),
            Rect::new(14, 12, 5, 1)
        ));
        assert!(!dashboard_progress_rects_intersect(
            Rect::new(10, 12, 5, 1),
            Rect::new(15, 12, 5, 1)
        ));
        assert!(!dashboard_progress_rects_intersect(
            Rect::new(10, 12, 5, 1),
            Rect::new(10, 13, 5, 1)
        ));
    }

    #[test]
    fn dashboard_progress_target_rejects_badge_context_and_registered_overlap() {
        let area = Rect::new(10, 12, 8, 1);
        let registered = DashboardProgressHit {
            pane_id: 1,
            tab_id: 1,
            selection: TaskCardSelection::Session(Uuid::nil()),
            task_id: None,
            source: DashboardProgressSource::ChatSession(Uuid::nil()),
            reading: DashboardProgressReading::Checklist,
            area: Rect::new(16, 12, 8, 1),
            card_area: Rect::new(0, 0, 40, 13),
        };
        assert!(dashboard_progress_target_blocked(
            area,
            None,
            None,
            std::slice::from_ref(&registered)
        ));
        assert!(!dashboard_progress_target_blocked(area, None, None, &[]));
        assert!(!dashboard_progress_target_blocked(
            area,
            None,
            None,
            &[DashboardProgressHit {
                area: Rect::new(18, 12, 4, 1),
                ..registered
            }]
        ));
        assert!(dashboard_progress_target_blocked(
            area,
            Some(Rect::new(12, 12, 4, 1)),
            None,
            &[]
        ));
        assert!(!dashboard_progress_target_blocked(
            area,
            Some(Rect::new(18, 12, 4, 1)),
            None,
            &[]
        ));
        assert!(dashboard_progress_target_blocked(
            area,
            None,
            Some(Rect::new(4, 12, 8, 1)),
            &[]
        ));
        assert!(!dashboard_progress_target_blocked(
            area,
            None,
            Some(Rect::new(18, 12, 8, 1)),
            &[]
        ));
    }

    #[test]
    fn dashboard_progress_hit_avoids_difficulty_badge() {
        use crate::agent_progress::{Context, Entry, Status};
        use crate::artifacts::{Difficulty, PlanClassification, StepStatus};

        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let mut app = TuiApp::new(root.clone()).unwrap();
        app.onboarding = None;
        // Include the optional replan/refactor steps so the card keeps enough
        // spare bottom-border width beside the centered badge for both counts.
        let mut run = plan_review_test_run(
            &root,
            &[
                "plan",
                "replan",
                "implement",
                "refactor",
                "tests",
                "review",
                "git",
            ],
        );
        run.metadata.status = TaskStatus::Running;
        run.metadata
            .record_step_execution_start("plan", 1, OffsetDateTime::UNIX_EPOCH);
        run.metadata.step_executions[0].difficulty = Some(PlanClassification::Classified {
            difficulty: Difficulty::High,
            reason: "Large change".into(),
        });
        let plan = run
            .metadata
            .steps
            .iter_mut()
            .find(|step| step.id == "plan")
            .unwrap();
        plan.status = StepStatus::Completed;
        plan.attempts = 1;
        let run_id = run.metadata.id;
        let task_key = insert_dashboard_test_active(&mut app, &run, ActiveTaskPhase::Running);
        app.recent_tasks = vec![run];
        let active = app.active_tasks.get_mut(&task_key).unwrap();
        active.progress.context = Some(Context {
            used: 16,
            capacity: Some(100),
        });
        active.progress.entries = vec![
            Entry {
                text: "first".into(),
                status: Status::Completed,
            },
            Entry {
                text: "second".into(),
                status: Status::Completed,
            },
            Entry {
                text: "third".into(),
                status: Status::Active,
            },
            Entry {
                text: "fourth".into(),
                status: Status::Pending,
            },
        ];
        active.progress.apply(
            crate::agent_progress::acp_tool(
                "call",
                &serde_json::json!({
                    "title":"Run invoke_subagent",
                    "rawInput":{"Role":"Alpha","TypeName":"explore"}
                }),
                false,
            )
            .unwrap(),
        );
        app.open_core_tab(MainView::Dashboard);
        let muted_fg = app.palette.muted_style().fg;
        let mut widest_hits = Vec::new();
        for width in [44u16, 56, 72, 96, 128] {
            let buffer = render_dashboard_test_buffer(&mut app, width, 40);
            let hits = app.layout.dashboard_progress_hits.clone();
            if width == 128 {
                widest_hits.clone_from(&hits);
            }
            let badge = app
                .layout
                .main_content_hits
                .iter()
                .find(|hit| matches!(hit.kind, MainContentHitKind::Difficulty(_, _)))
                .map(|hit| hit.area);
            for (index, hit) in hits.iter().enumerate() {
                assert_eq!(hit.selection, TaskCardSelection::Active(task_key));
                assert_eq!(hit.source, DashboardProgressSource::ActiveTask(task_key));
                assert_eq!(hit.task_id, Some(run_id));
                assert_eq!(hit.area.y, hit.card_area.bottom() - 1);
                let expected = match hit.reading {
                    DashboardProgressReading::Checklist => "2/4",
                    DashboardProgressReading::Agents => "Agents 1",
                };
                let text: String = (0..hit.area.width)
                    .map(|dx| buffer[(hit.area.x + dx, hit.area.y)].symbol().to_string())
                    .collect();
                assert_eq!(text, expected, "width {width}");
                for dx in 0..hit.area.width {
                    let cell = &buffer[(hit.area.x + dx, hit.area.y)];
                    assert!(
                        cell.modifier.contains(Modifier::UNDERLINED),
                        "width {width}, {text}"
                    );
                    assert_eq!(Some(cell.fg), muted_fg, "width {width}");
                }
                assert!(
                    !buffer[(hit.area.x - 1, hit.area.y)]
                        .modifier
                        .contains(Modifier::UNDERLINED),
                    "width {width}, {text}"
                );
                assert!(
                    !buffer[(hit.area.right(), hit.area.y)]
                        .modifier
                        .contains(Modifier::UNDERLINED),
                    "width {width}, {text}"
                );
                if let Some(badge) = badge {
                    let overlaps = hit.area.x < badge.right()
                        && badge.x < hit.area.right()
                        && hit.area.y == badge.y;
                    assert!(!overlaps, "width {width}: hit {hit:?} over badge {badge:?}");
                }
                for other in hits.iter().skip(index + 1) {
                    assert!(
                        !dashboard_progress_rects_intersect(hit.area, other.area),
                        "width {width}: {hit:?} overlaps {other:?}"
                    );
                }
                let progress = app
                    .dashboard_progress_for_hit(hit)
                    .expect("progress hit resolves");
                assert_eq!(progress.count_label(), Some("2/4".to_owned()));
                assert_eq!(progress.agents.len(), 1);
                assert_eq!(
                    app.dashboard_progress_hit_at(hit.area.x, hit.area.y),
                    Some(*hit)
                );
            }
            if width == 128 {
                assert!(badge.is_some(), "expected a difficulty badge at width 128");
                assert!(
                    hits.iter()
                        .any(|hit| hit.reading == DashboardProgressReading::Checklist)
                );
                assert!(
                    hits.iter()
                        .any(|hit| hit.reading == DashboardProgressReading::Agents)
                );
                // Warm rendering rebuilds the identical content and target. Compare symbols
                // because the running-card border intentionally blinks with wall-clock time.
                let warm = render_dashboard_test_buffer(&mut app, width, 40);
                assert_eq!(dashboard_buffer_text(&warm), dashboard_buffer_text(&buffer));
                assert_eq!(app.layout.dashboard_progress_hits, hits);
            }
        }
        assert_eq!(widest_hits.len(), 2);
    }

    #[test]
    fn dashboard_agents_and_checklist_hits_open_one_dialog() {
        use crate::agent_progress::{Context, Entry, Status};
        use crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};

        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let mut app = TuiApp::new(root.clone()).unwrap();
        app.onboarding = None;
        app.set_side_panel_visible(false);
        let run = dashboard_test_task(&root, "plan", TaskStatus::Running);
        let run_id = run.metadata.id;
        let task_key = insert_dashboard_test_active(&mut app, &run, ActiveTaskPhase::Running);
        app.recent_tasks = vec![run];
        let batch = serde_json::json!({
            "title":"Run invoke_subagent","status":"in_progress",
            "rawInput":{"Subagents":[
                {"Role":"Alpha","TypeName":"explore","Prompt":"inspect parsers","Model":"model-a"},
                {"Role":"Beta","TypeName":"review","Prompt":"check tests"}
            ]}
        });
        {
            let active = app.active_tasks.get_mut(&task_key).unwrap();
            active.progress.entries = vec![
                Entry {
                    text: "first".into(),
                    status: Status::Completed,
                },
                Entry {
                    text: "second".into(),
                    status: Status::Active,
                },
            ];
            active.progress.context = Some(Context {
                used: 16,
                capacity: Some(100),
            });
            active
                .progress
                .apply(crate::agent_progress::acp_tool("call", &batch, false).unwrap());
        }
        app.open_core_tab(MainView::Dashboard);
        let focus_before = app.focus_pane;
        let click = |x: u16, y: u16| MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: x,
            row: y,
            modifiers: KeyModifiers::NONE,
        };
        let hit_text = |buffer: &ratatui::buffer::Buffer, hit: &DashboardProgressHit| -> String {
            (0..hit.area.width)
                .map(|dx| buffer[(hit.area.x + dx, hit.area.y)].symbol().to_string())
                .collect()
        };

        let buffer = render_dashboard_test_buffer(&mut app, 128, 40);
        let hits = app.layout.dashboard_progress_hits.clone();
        assert_eq!(hits.len(), 2, "{hits:?}");
        let checklist_hit = *hits
            .iter()
            .find(|hit| hit.reading == DashboardProgressReading::Checklist)
            .expect("checklist hit");
        let agents_hit = *hits
            .iter()
            .find(|hit| hit.reading == DashboardProgressReading::Agents)
            .expect("agents hit");
        for hit in [&checklist_hit, &agents_hit] {
            assert_eq!(hit.selection, TaskCardSelection::Active(task_key));
            assert_eq!(hit.source, DashboardProgressSource::ActiveTask(task_key));
            assert_eq!(hit.task_id, Some(run_id));
            let progress = app
                .dashboard_progress_for_hit(hit)
                .expect("hit resolves to live progress");
            assert_eq!(progress.count_label().as_deref(), Some("1/2"));
            assert_eq!(progress.agents.len(), 2);
            assert_eq!(
                app.dashboard_progress_hit_at(hit.area.x, hit.area.y),
                Some(*hit)
            );
        }
        assert!(!dashboard_progress_rects_intersect(
            checklist_hit.area,
            agents_hit.area
        ));
        assert_eq!(hit_text(&buffer, &checklist_hit), "1/2");
        assert_eq!(hit_text(&buffer, &agents_hit), "Agents 2");
        let muted_fg = app.palette.muted_style().fg;
        for (x, y) in [
            (checklist_hit.area.x, checklist_hit.area.y),
            (agents_hit.area.x, agents_hit.area.y),
        ] {
            let cell = &buffer[(x, y)];
            assert!(cell.modifier.contains(Modifier::UNDERLINED), "({x},{y})");
            assert_eq!(Some(cell.fg), muted_fg);
        }
        // Nothing else on the bottom row is underlined: separators,
        // spacing, context, and badge text stay plain.
        for x in 0..128u16 {
            let cell = &buffer[(x, agents_hit.area.y)];
            if cell.modifier.contains(Modifier::UNDERLINED) {
                assert!(
                    point_in_rect(x, agents_hit.area.y, checklist_hit.area)
                        || point_in_rect(x, agents_hit.area.y, agents_hit.area),
                    "unexpected underline at x={x}: {:?}",
                    cell.symbol()
                );
            }
        }

        // Opening from the agents reading anchors one dialog on the card
        // without moving focus or selection. The click is consumed before
        // any card action or text selection starts.
        let selection_before = app.selected_task_card;
        app.handle_mouse_event(click(agents_hit.area.x, agents_hit.area.y));
        assert!(app.dashboard_progress_dialog.is_some());
        assert!(app.mouse.pending_dashboard_card_click.is_none());
        assert_eq!(app.selected_task_card, selection_before);
        assert_eq!(app.focus_pane, focus_before);
        let mut release = click(agents_hit.area.x, agents_hit.area.y);
        release.kind = MouseEventKind::Up(MouseButton::Left);
        app.handle_mouse_event(release);
        assert!(app.dashboard_progress_dialog.is_some());
        assert_eq!(app.selected_task_card, selection_before);
        assert_eq!(app.focus_pane, focus_before);
        let dialog = app
            .dashboard_progress_dialog
            .as_ref()
            .expect("dialog opens");
        assert_eq!(dialog.target.reading, DashboardProgressReading::Agents);
        assert_eq!(dialog.target.selection, TaskCardSelection::Active(task_key));
        let buffer = render_dashboard_test_buffer(&mut app, 128, 40);
        let text = dashboard_buffer_text(&buffer);
        assert!(text.contains("Batch: 1/2"), "{text}");
        assert!(text.contains("inspect parsers"), "{text}");
        assert!(text.contains("model-a"), "{text}");
        let dialog = app
            .dashboard_progress_dialog
            .as_ref()
            .expect("dialog stays anchored");
        assert_eq!(dialog.target.reading, DashboardProgressReading::Agents);
        let rendered = dialog.view.rendered.expect("rendered dialog");
        let title = "Checklist 1/2 · Subagents 2";
        let title_width = title.chars().count() as u16;
        let title_row: String = (rendered.x..rendered.x + rendered.width)
            .map(|x| buffer[(x, rendered.y)].symbol())
            .collect();
        assert!(title_row.starts_with(&format!("┌{title}")), "{title_row}");
        assert!(!title_row.contains("Agent Progress"), "{title_row}");
        for offset in 1..1 + title_width {
            let cell = &buffer[(rendered.x + offset, rendered.y)];
            assert_eq!(cell.fg, app.palette.text, "title {offset}");
            assert!(
                !cell.modifier.contains(Modifier::BOLD),
                "title bold {offset}"
            );
        }
        for x in rendered.x + 1 + title_width..rendered.x + rendered.width - 1 {
            let cell = &buffer[(x, rendered.y)];
            assert_eq!(cell.symbol(), "─", "border dash {x}");
            assert_eq!(cell.fg, app.palette.border, "border dash {x}");
        }
        let mut body_text = String::new();
        for y in rendered.y + 1..rendered.bottom() - 1 {
            let row: String = (rendered.x..rendered.x + rendered.width)
                .map(|x| buffer[(x, y)].symbol())
                .collect();
            assert!(!row.contains("Checklist"), "body row {y}: {row}");
            body_text.push_str(&row);
            body_text.push('\n');
        }
        assert!(body_text.contains("Subagents"), "{text}");
        assert!(body_text.contains("│   #1 Alpha"), "{text}");
        app.dashboard_progress_mouse(click(rendered.x, rendered.y));
        assert!(
            app.dashboard_progress_dialog.is_some(),
            "click inside keeps dialog"
        );

        // Clicking the other reading is an outside click: dismiss only.
        app.handle_mouse_event(click(checklist_hit.area.x, checklist_hit.area.y));
        assert!(app.dashboard_progress_dialog.is_none());
        assert_eq!(app.focus_pane, focus_before);
        assert_eq!(app.selected_task_card, selection_before);

        // Repeating the originating reading toggles its dialog closed.
        app.open_dashboard_progress_dialog(checklist_hit);
        let _ = render_dashboard_test_buffer(&mut app, 128, 40);
        assert!(app.dashboard_progress_dialog.is_some());
        app.dashboard_progress_mouse(click(checklist_hit.area.x, checklist_hit.area.y));
        assert!(app.dashboard_progress_dialog.is_none());

        // Escape dismisses too.
        app.open_dashboard_progress_dialog(agents_hit);
        app.dashboard_progress_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(app.dashboard_progress_dialog.is_none());

        // Agents-only progress still registers and opens the dialog.
        app.active_tasks
            .get_mut(&task_key)
            .unwrap()
            .progress
            .entries
            .clear();
        let _ = render_dashboard_test_buffer(&mut app, 128, 40);
        let hits = app.layout.dashboard_progress_hits.clone();
        assert_eq!(hits.len(), 1, "{hits:?}");
        assert_eq!(hits[0].reading, DashboardProgressReading::Agents);
        app.open_dashboard_progress_dialog(hits[0]);
        let buffer = render_dashboard_test_buffer(&mut app, 128, 40);
        assert!(app.dashboard_progress_dialog.is_some());
        let dialog = app
            .dashboard_progress_dialog
            .as_ref()
            .expect("agents-only dialog");
        let rendered = dialog.view.rendered.expect("rendered dialog");
        let title = "Subagents 2";
        let title_width = title.chars().count() as u16;
        let title_row: String = (rendered.x..rendered.x + rendered.width)
            .map(|x| buffer[(x, rendered.y)].symbol())
            .collect();
        assert!(title_row.starts_with("┌Subagents 2"), "{title_row}");
        assert!(!title_row.contains("Agent Progress"), "{title_row}");
        for offset in 1..1 + title_width {
            let cell = &buffer[(rendered.x + offset, rendered.y)];
            assert_eq!(cell.fg, app.palette.text, "title {offset}");
            assert!(
                !cell.modifier.contains(Modifier::BOLD),
                "title bold {offset}"
            );
        }
        let mut body_text = String::new();
        for y in rendered.y + 1..rendered.bottom() - 1 {
            let row: String = (rendered.x..rendered.x + rendered.width)
                .map(|x| buffer[(x, y)].symbol())
                .collect();
            assert!(!row.contains("Subagents"), "body row {y}: {row}");
            body_text.push_str(&row);
            body_text.push('\n');
        }
        assert!(body_text.contains("│ #1 Alpha"), "{body_text}");

        // Context alone registers nothing and cannot open or retain one.
        {
            let active = app.active_tasks.get_mut(&task_key).unwrap();
            active.progress.agents.clear();
        }
        let _ = render_dashboard_test_buffer(&mut app, 128, 40);
        assert!(app.layout.dashboard_progress_hits.is_empty());
        assert!(
            app.dashboard_progress_dialog.is_none(),
            "dialog closes with its reading"
        );
        assert!(app.dashboard_progress_for_hit(&agents_hit).is_none());
        app.open_dashboard_progress_dialog(agents_hit);
        assert!(app.dashboard_progress_dialog.is_none());
        assert_eq!(app.focus_pane, focus_before);
    }

    #[test]
    fn dashboard_grouped_card_agents_hit_uses_displayed_child() {
        use crate::artifacts::StepStatus;

        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let mut app = TuiApp::new(root.clone()).unwrap();
        app.onboarding = None;
        app.set_side_panel_visible(false);
        let (mut parent, mut first, second) =
            group_totals_test_group(&root, TaskStatus::Running, false);
        let first_id = first.metadata.id;
        parent.metadata.steps = vec![group_totals_test_step(
            "plan",
            Some(group_totals_at(0)),
            Some(group_totals_at(120)),
            StepStatus::Completed,
        )];
        first.metadata.status = TaskStatus::Running;
        first.metadata.steps = vec![group_totals_test_step(
            "implement",
            Some(group_totals_at(120)),
            None,
            StepStatus::Running,
        )];
        let task_key = insert_dashboard_test_active(&mut app, &first, ActiveTaskPhase::Running);
        app.recent_tasks = vec![parent, first, second];
        {
            let active = app.active_tasks.get_mut(&task_key).unwrap();
            let batch = serde_json::json!({
                "title":"Run invoke_subagent","status":"in_progress",
                "rawInput":{"Role":"Alpha","TypeName":"explore","Prompt":"child task"}
            });
            active
                .progress
                .apply(crate::agent_progress::acp_tool("call", &batch, false).unwrap());
        }
        app.open_core_tab(MainView::Dashboard);
        let _ = render_dashboard_test_buffer(&mut app, 128, 40);
        let hits = app.layout.dashboard_progress_hits.clone();
        let agents_hit = hits
            .iter()
            .find(|hit| hit.reading == DashboardProgressReading::Agents)
            .expect("grouped agents hit");
        assert_eq!(agents_hit.task_id, Some(first_id));
        assert_eq!(
            agents_hit.source,
            DashboardProgressSource::ActiveTask(task_key)
        );
        app.open_dashboard_progress_dialog(*agents_hit);
        let buffer = render_dashboard_test_buffer(&mut app, 128, 40);
        assert!(app.dashboard_progress_dialog.is_some());
        let text = dashboard_buffer_text(&buffer);
        assert!(text.contains("Alpha"), "{text}");
        assert!(text.contains("child task"), "{text}");
    }

    #[test]
    fn dashboard_narrow_agents_drop_clears_hit_and_closes_dialog() {
        use crate::agent_progress::{Context, Entry, Status};

        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let mut app = TuiApp::new(root.clone()).unwrap();
        app.onboarding = None;
        app.set_side_panel_visible(false);
        let run = dashboard_test_task(&root, "plan", TaskStatus::Running);
        let task_key = insert_dashboard_test_active(&mut app, &run, ActiveTaskPhase::Running);
        app.recent_tasks = vec![run];
        {
            let active = app.active_tasks.get_mut(&task_key).unwrap();
            active.progress.entries = vec![Entry {
                text: "first".into(),
                status: Status::Completed,
            }];
            active.progress.context = Some(Context {
                used: 12_345_678,
                capacity: None,
            });
            active.progress.apply(
                crate::agent_progress::acp_tool(
                    "call",
                    &serde_json::json!({
                        "title":"Run invoke_subagent",
                        "rawInput":{"Role":"Alpha","TypeName":"explore"}
                    }),
                    false,
                )
                .unwrap(),
            );
        }
        app.open_core_tab(MainView::Dashboard);
        let _ = render_dashboard_test_buffer(&mut app, 128, 40);
        let wide_hits = app.layout.dashboard_progress_hits.clone();
        let agents_hit = *wide_hits
            .iter()
            .find(|hit| hit.reading == DashboardProgressReading::Agents)
            .unwrap_or_else(|| panic!("wide agents hit: {wide_hits:?}"));
        app.open_dashboard_progress_dialog(agents_hit);
        let _ = render_dashboard_test_buffer(&mut app, 128, 40);
        assert!(app.dashboard_progress_dialog.is_some());

        // At the minimum card width the shared budget drops the agent count
        // while keeping checklist and context; the open dialog closes.
        let _ = render_dashboard_test_buffer(&mut app, 32, 40);
        let narrow_hits = app.layout.dashboard_progress_hits.clone();
        assert!(
            !narrow_hits
                .iter()
                .any(|hit| hit.reading == DashboardProgressReading::Agents),
            "{narrow_hits:?}"
        );
        assert!(
            narrow_hits
                .iter()
                .any(|hit| hit.reading == DashboardProgressReading::Checklist),
            "{narrow_hits:?}"
        );
        assert!(app.dashboard_progress_dialog.is_none());
        // Re-rendering the narrow layout keeps the stale target absent.
        let _ = render_dashboard_test_buffer(&mut app, 32, 40);
        assert!(
            !app.layout
                .dashboard_progress_hits
                .iter()
                .any(|hit| hit.reading == DashboardProgressReading::Agents)
        );
        assert!(app.dashboard_progress_dialog.is_none());
    }

    #[test]
    fn dashboard_chat_card_agents_dialog_is_live_and_reanchors() {
        use crate::agent_progress::Update;

        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let mut app = TuiApp::new(root.clone()).unwrap();
        app.onboarding = None;
        app.set_side_panel_visible(false);
        let record = dashboard_test_interactive_session(
            &root,
            InteractiveHarness::Antigravity,
            "Antigravity chat",
            InteractiveSessionStatus::Running,
        );
        let session_id = record.id;
        let mut tab = crate::tui::tests::codex_session_stub("Antigravity chat");
        tab.session_id = session_id;
        tab.harness = InteractiveHarness::Antigravity;
        let batch = serde_json::json!({
            "title":"Run invoke_subagent","status":"in_progress",
            "rawInput":{"Subagents":[
                {"Role":"Alpha","TypeName":"explore","Prompt":"chat child task","Model":"model-chat"},
                {"Role":"Beta","TypeName":"review"}
            ]}
        });
        tab.progress
            .apply(crate::agent_progress::acp_tool("call", &batch, false).unwrap());
        let tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(tab)));
        app.interactive_sessions = vec![record];
        app.open_core_tab(MainView::Dashboard);
        let focus_before = app.focus_pane;
        let _ = render_dashboard_test_buffer(&mut app, 128, 40);
        let hits = app.layout.dashboard_progress_hits.clone();
        let agents_hit = *hits
            .iter()
            .find(|hit| hit.reading == DashboardProgressReading::Agents)
            .unwrap_or_else(|| panic!("chat agents hit: {hits:?}"));
        assert!(
            hits.iter()
                .all(|hit| hit.reading != DashboardProgressReading::Checklist)
        );
        assert_eq!(agents_hit.selection, TaskCardSelection::Session(session_id));
        assert_eq!(agents_hit.task_id, Some(session_id));
        assert_eq!(
            agents_hit.source,
            DashboardProgressSource::ChatSession(session_id)
        );
        app.open_dashboard_progress_dialog(agents_hit);
        let buffer = render_dashboard_test_buffer(&mut app, 128, 40);
        let text = dashboard_buffer_text(&buffer);
        assert!(text.contains("Alpha"), "{text}");
        assert!(text.contains("chat child task"), "{text}");
        assert!(text.contains("model-chat"), "{text}");
        let anchored = app
            .dashboard_progress_dialog
            .as_ref()
            .expect("chat dialog stays open")
            .clone();
        assert_eq!(anchored.target, agents_hit);
        // A live progress update is visible without reopening the dialog.
        if let MainTabKind::CodexSession(chat) = &mut app
            .tabs
            .iter_mut()
            .find(|tab| tab.id == tab_id)
            .expect("chat tab")
            .kind
        {
            chat.progress.apply(Update::AgentsGroup {
                group_id: "call".into(),
                status: "launched".into(),
                batch_total: None,
                launch_title: None,
            });
        }
        let buffer = render_dashboard_test_buffer(&mut app, 36, 40);
        let text = dashboard_buffer_text(&buffer);
        assert!(
            !text.contains("launching") && !text.contains("launched") && !text.contains("Launch:"),
            "{text}"
        );
        assert!(text.contains("Alpha"), "{text}");
        // Anchored dialog title uses normal text color, not border color.
        let rendered = app
            .dashboard_progress_dialog
            .as_ref()
            .expect("chat dialog follows live progress")
            .view
            .rendered
            .expect("rendered dialog");
        let title = "Subagents 2";
        let title_width = title.chars().count();
        let title_cells: Vec<String> = (rendered.x..rendered.x.saturating_add(rendered.width))
            .map(|x| buffer[(x, rendered.y)].symbol().to_owned())
            .collect();
        assert_eq!(title_cells[0], "┌", "{title_cells:?}");
        assert_eq!(
            title_cells[1..1 + title_width].concat(),
            title,
            "{title_cells:?}"
        );
        assert!(
            !title_cells.concat().contains("Agent Progress"),
            "{title_cells:?}"
        );
        for offset in 1..1 + title_width {
            let x = rendered.x.saturating_add(offset as u16);
            assert_eq!(
                buffer[(x, rendered.y)].fg,
                app.palette.text,
                "title cell at {x}"
            );
            assert!(
                !buffer[(x, rendered.y)]
                    .modifier
                    .contains(ratatui::style::Modifier::BOLD),
                "title cell at {x}"
            );
        }
        for offset in 1 + title_width..title_cells.len() - 1 {
            let x = rendered.x.saturating_add(offset as u16);
            let cell = &buffer[(x, rendered.y)];
            assert_eq!(cell.symbol(), "─", "border dash at {x}");
            assert_eq!(cell.fg, app.palette.border, "border dash at {x}");
        }
        // A visible live status appears without reopening the dialog.
        if let MainTabKind::CodexSession(chat) = &mut app
            .tabs
            .iter_mut()
            .find(|tab| tab.id == tab_id)
            .expect("chat tab")
            .kind
        {
            chat.progress.apply(Update::AgentsGroup {
                group_id: "call".into(),
                status: "failed".into(),
                batch_total: None,
                launch_title: None,
            });
        }
        let buffer = render_dashboard_test_buffer(&mut app, 36, 40);
        let text = dashboard_buffer_text(&buffer);
        assert!(text.contains("failed"), "{text}");
        let reanchored = app
            .dashboard_progress_dialog
            .as_ref()
            .expect("chat dialog follows live progress");
        assert_eq!(reanchored.target.selection, agents_hit.selection);
        assert_ne!(reanchored.target.card_area, agents_hit.card_area);
        let fresh = app
            .layout
            .dashboard_progress_hits
            .iter()
            .find(|hit| hit.reading == DashboardProgressReading::Agents)
            .expect("fresh chat agents hit");
        assert_eq!(reanchored.target, *fresh);
        assert_eq!(app.focus_pane, focus_before);
    }

    #[test]
    fn dashboard_progress_task_toggle_clicks_and_stale_reset_geometry() {
        use crate::agent_progress::{Entry, Status, Update};
        use crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};

        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let mut app = TuiApp::new(root.clone()).unwrap();
        app.onboarding = None;
        app.set_side_panel_visible(false);
        let run = dashboard_test_task(&root, "plan", TaskStatus::Running);
        let task_key = insert_dashboard_test_active(&mut app, &run, ActiveTaskPhase::Running);
        app.recent_tasks = vec![run];
        let long_task = "word ".repeat(30).trim().to_owned() + " hidden-tail-marker";
        let batch = serde_json::json!({
            "title":"Run invoke_subagent","status":"in_progress",
            "rawInput":{"Subagents":[
                {"Role":"Alpha","TypeName":"explore","Prompt":long_task,"Model":"model-a"},
                {"Role":"Beta","TypeName":"review","Prompt":"short task"}
            ]}
        });
        {
            let active = app.active_tasks.get_mut(&task_key).unwrap();
            active.progress.entries = vec![Entry {
                text: "first".into(),
                status: Status::Completed,
            }];
            active
                .progress
                .apply(crate::agent_progress::acp_tool("call", &batch, false).unwrap());
        }
        app.open_core_tab(MainView::Dashboard);
        let click = |x: u16, y: u16| MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: x,
            row: y,
            modifiers: KeyModifiers::NONE,
        };
        let _ = render_dashboard_test_buffer(&mut app, 128, 40);
        let agents_hit = app
            .layout
            .dashboard_progress_hits
            .iter()
            .find(|hit| hit.reading == DashboardProgressReading::Agents)
            .copied()
            .expect("agents hit");
        app.open_dashboard_progress_dialog(agents_hit);
        let buffer = render_dashboard_test_buffer(&mut app, 128, 40);
        let text = dashboard_buffer_text(&buffer);
        assert!(text.contains("[ Show more ]"), "{text}");
        assert!(text.contains('…'), "{text}");
        assert!(!text.contains("hidden-tail-marker"), "{text}");
        assert!(text.contains("model-a"), "{text}");
        let dialog = app.dashboard_progress_dialog.as_ref().expect("dialog open");
        assert_eq!(dialog.view.toggles.len(), 1, "{text}");
        assert_eq!(dialog.view.toggles[0].0, "call/0");
        let toggle = dialog.view.toggles[0].1;
        let rendered = dialog.view.rendered.expect("rendered dialog");
        let header_row: String = (rendered.x..rendered.x.saturating_add(rendered.width))
            .map(|x| buffer[(x, toggle.y)].symbol())
            .collect();
        assert!(header_row.contains("#1 Alpha"), "{header_row}");
        assert!(header_row.contains("Batch: 1/2"), "{header_row}");
        assert!(header_row.contains("Model: model-a"), "{header_row}");

        // Exact button click toggles only this agent and keeps the dialog.
        app.dashboard_progress_mouse(click(toggle.x, toggle.y));
        assert!(
            app.dashboard_progress_dialog.is_some(),
            "toggle must not close"
        );
        assert!(
            app.dashboard_progress_dialog
                .as_ref()
                .is_some_and(|dialog| dialog.view.expanded.contains("call/0"))
        );
        let buffer = render_dashboard_test_buffer(&mut app, 128, 40);
        let text = dashboard_buffer_text(&buffer);
        assert!(text.contains("hidden-tail-marker"), "{text}");
        assert!(text.contains("[ Show less ]"), "{text}");
        let dialog = app
            .dashboard_progress_dialog
            .as_ref()
            .expect("dialog stays");
        let toggle = dialog.view.toggles[0].1;
        let rendered = dialog.view.rendered.expect("rendered dialog");

        // Header text, the task row directly beneath it, and the wrapped
        // continuation are inert inside clicks.
        app.dashboard_progress_mouse(click(rendered.x + 3, toggle.y));
        app.dashboard_progress_mouse(click(rendered.x + 6, toggle.y + 1));
        app.dashboard_progress_mouse(click(rendered.x + 6, toggle.y + 2));
        assert!(app.dashboard_progress_dialog.is_some());
        assert!(
            app.dashboard_progress_dialog
                .as_ref()
                .is_some_and(|dialog| dialog.view.expanded.contains("call/0")),
            "non-button clicks must not toggle"
        );

        // Reset plus the same agent returning is a new lifecycle: the
        // stale rectangle must not toggle, and the next render is collapsed.
        {
            let active = app.active_tasks.get_mut(&task_key).unwrap();
            active.progress.apply(Update::Reset);
            active
                .progress
                .apply(crate::agent_progress::acp_tool("call", &batch, false).unwrap());
        }
        app.dashboard_progress_mouse(click(toggle.x, toggle.y));
        assert!(app.dashboard_progress_dialog.is_some());
        assert!(
            app.dashboard_progress_dialog
                .as_ref()
                .is_some_and(|dialog| dialog.view.expanded.is_empty()),
            "stale geometry after reset must not toggle"
        );
        // A repeated click on the same stale rectangle before redraw is
        // equally ignored.
        app.dashboard_progress_mouse(click(toggle.x, toggle.y));
        assert!(app.dashboard_progress_dialog.is_some());
        assert!(
            app.dashboard_progress_dialog
                .as_ref()
                .is_some_and(|dialog| dialog.view.expanded.is_empty()),
            "stale geometry stays inert until redraw"
        );
        let buffer = render_dashboard_test_buffer(&mut app, 128, 40);
        let text = dashboard_buffer_text(&buffer);
        assert!(app.dashboard_progress_dialog.is_some(), "{text}");
        assert!(text.contains("[ Show more ]"), "{text}");
        assert!(!text.contains("hidden-tail-marker"), "{text}");

        // The originating reading still closes as an outside click.
        app.dashboard_progress_mouse(click(agents_hit.area.x, agents_hit.area.y));
        assert!(app.dashboard_progress_dialog.is_none());

        // Reopening starts collapsed again.
        let _ = render_dashboard_test_buffer(&mut app, 128, 40);
        let agents_hit = app
            .layout
            .dashboard_progress_hits
            .iter()
            .find(|hit| hit.reading == DashboardProgressReading::Agents)
            .copied()
            .expect("agents hit after reopen render");
        app.open_dashboard_progress_dialog(agents_hit);
        let buffer = render_dashboard_test_buffer(&mut app, 128, 40);
        let text = dashboard_buffer_text(&buffer);
        assert!(text.contains("[ Show more ]"), "{text}");
        assert!(!text.contains("hidden-tail-marker"), "{text}");
        assert!(
            app.dashboard_progress_dialog
                .as_ref()
                .is_some_and(|dialog| dialog.view.expanded.is_empty())
        );
    }

    fn dashboard_test_task(root: &Utf8Path, title: &str, status: TaskStatus) -> RecentTask {
        let mut metadata =
            TaskMetadata::new(title, root.to_path_buf(), None, TaskKind::Workflow, 1);
        metadata.status = status;
        let task_dir = root.join(short_task_id(metadata.id));
        RecentTask { metadata, task_dir }
    }

    fn insert_dashboard_test_active(
        app: &mut TuiApp,
        run: &RecentTask,
        phase: ActiveTaskPhase,
    ) -> TaskKey {
        let task_key = app.allocate_task_key();
        let mut active = ActiveTask::queued(
            run.metadata.id,
            run.task_dir.clone(),
            "plan_implement_review".to_owned(),
            None,
            None,
            HarnessTerminalSize::default(),
            false,
        );
        active.phase = phase;
        app.active_tasks.insert(task_key, active);
        task_key
    }

    fn render_dashboard_test_buffer(app: &mut TuiApp, width: u16, height: u16) -> Buffer {
        let backend = TestBackend::new(width, height);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|frame| app.render(frame)).unwrap();
        terminal.backend().buffer().clone()
    }

    fn dashboard_test_interactive_session(
        root: &Utf8Path,
        harness: InteractiveHarness,
        title: &str,
        status: InteractiveSessionStatus,
    ) -> InteractiveSessionRecord {
        let mut record = InteractiveSessionRecord::new(
            harness,
            title.to_owned(),
            root.to_path_buf(),
            Some(interactive_transcript_dir(root).join(format!("{}.log", harness.id()))),
            Vec::new(),
            Vec::new(),
            7,
        );
        if status != InteractiveSessionStatus::Running {
            record.mark_terminal(status);
        }
        record
    }

    fn dashboard_session_card(cards: &[DashboardCard], session_id: Uuid) -> &DashboardCard {
        cards
            .iter()
            .find(|card| card.selection == TaskCardSelection::Session(session_id))
            .expect("session card")
    }

    #[test]
    fn dashboard_cards_include_interactive_sessions_by_lifecycle() {
        let temp = crate::test_support::TestTempDir::new().unwrap();
        let root = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
        let mut app = TuiApp::new(root.clone()).unwrap();
        app.onboarding = None;
        app.dashboard_max_age_hours = 1;
        app.dashboard_max_age_hours_config = Some(1);

        let running = dashboard_test_interactive_session(
            &root,
            InteractiveHarness::Antigravity,
            "Antigravity investigation",
            InteractiveSessionStatus::Running,
        );
        let completed = dashboard_test_interactive_session(
            &root,
            InteractiveHarness::Codex,
            "Codex followup",
            InteractiveSessionStatus::Completed,
        );
        let mut archived = dashboard_test_interactive_session(
            &root,
            InteractiveHarness::Antigravity,
            "Antigravity archived",
            InteractiveSessionStatus::Completed,
        );
        let old = OffsetDateTime::now_utc() - time::Duration::hours(2);
        archived.updated_at = old;
        archived.completed_at = Some(old);
        let failed = dashboard_test_interactive_session(
            &root,
            InteractiveHarness::Antigravity,
            "Antigravity failed",
            InteractiveSessionStatus::Failed,
        );
        let killed = dashboard_test_interactive_session(
            &root,
            InteractiveHarness::Antigravity,
            "Antigravity killed",
            InteractiveSessionStatus::Killed,
        );

        app.interactive_sessions = vec![
            running.clone(),
            completed.clone(),
            archived.clone(),
            failed.clone(),
            killed.clone(),
        ];

        let cards = app.dashboard_cards();
        assert_eq!(
            cards
                .iter()
                .filter(|card| matches!(card.selection, TaskCardSelection::Session(_)))
                .count(),
            4
        );
        assert!(
            cards
                .iter()
                .all(|card| card.selection != TaskCardSelection::Session(archived.id))
        );

        let running_card = dashboard_session_card(&cards, running.id);
        assert_eq!(running_card.section, DashboardCardSection::Active);
        assert_eq!(running_card.status, "RUNNING");
        assert_eq!(
            running_card.actions,
            vec![
                DashboardCardAction::Favorite(false),
                DashboardCardAction::Abort
            ]
        );
        assert_eq!(running_card.steps.len(), 1);
        assert_eq!(running_card.steps[0].label, "Antigravity");
        assert!(running_card.aggregate_metadata.text().contains("$--"));
        let running_step = running_card.steps[0].state;
        assert_eq!(running_step.task_status, TaskStatus::Running);
        assert_eq!(
            running_step.step_status,
            crate::artifacts::StepStatus::Running
        );

        let completed_card = dashboard_session_card(&cards, completed.id);
        assert_eq!(completed_card.section, DashboardCardSection::Done);
        assert_eq!(completed_card.status, "COMPLETED");
        assert_eq!(
            completed_card.actions,
            vec![
                DashboardCardAction::Favorite(false),
                DashboardCardAction::Cleanup
            ]
        );
        assert!(completed_card.done);
        assert_eq!(completed_card.steps[0].label, "Codex");

        let failed_card = dashboard_session_card(&cards, failed.id);
        assert_eq!(failed_card.section, DashboardCardSection::Active);
        assert_eq!(failed_card.status, "FAILED");
        assert_eq!(
            failed_card.actions,
            vec![
                DashboardCardAction::Favorite(false),
                DashboardCardAction::Cleanup
            ]
        );
        assert!(!failed_card.done);
        assert_eq!(failed_card.steps[0].label, "Antigravity");
        assert_eq!(
            failed_card.steps[0].state.step_status,
            crate::artifacts::StepStatus::Failed
        );

        let killed_card = dashboard_session_card(&cards, killed.id);
        assert_eq!(killed_card.section, DashboardCardSection::Active);
        assert_eq!(killed_card.status, "KILLED");
        assert_eq!(
            killed_card.actions,
            vec![
                DashboardCardAction::Favorite(false),
                DashboardCardAction::Cleanup
            ]
        );
        assert_eq!(killed_card.steps[0].label, "Antigravity");
        assert_eq!(killed_card.steps[0].state.task_status, TaskStatus::Failed);

        let archived_cards = app.archived_task_cards();
        assert_eq!(
            archived_cards
                .iter()
                .filter(|card| matches!(card.selection, TaskCardSelection::Session(_)))
                .count(),
            1
        );
        let archived_card = dashboard_session_card(&archived_cards, archived.id);
        assert_eq!(archived_card.section, DashboardCardSection::Done);
        assert_eq!(archived_card.status, "COMPLETED");
        assert_eq!(
            archived_card.actions,
            vec![
                DashboardCardAction::Favorite(false),
                DashboardCardAction::Cleanup
            ]
        );
        assert_eq!(archived_card.steps[0].label, "Antigravity");
    }

    #[test]
    fn interactive_chat_live_usage_precedes_recorded_and_prefers_provider_usd() {
        use crate::acp::live_usage::LiveSegment;
        use crate::acp::provider::Provider as AcpProvider;
        let temp = crate::test_support::TestTempDir::new().unwrap();
        let root = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
        let mut app = TuiApp::new(root.clone()).unwrap();
        app.onboarding = None;
        app.dashboard_max_age_hours = 1;
        app.dashboard_max_age_hours_config = Some(1);
        let mut record = dashboard_test_interactive_session(
            &root,
            InteractiveHarness::OpenCode,
            "Live pricing",
            InteractiveSessionStatus::Running,
        );
        record.acp = Some(true);
        let index = record.push_running_turn(Some("opencode-go/gpt-6-luna".into()), None);
        let key = interactive_turn_live_key(record.id, index);
        let registration = app.live_acp_usage.register_with_provider(
            key,
            AcpProvider::OpenCode,
            Some("opencode-go/gpt-6-luna".into()),
        );
        registration.handle.lock().prompts.insert(
            1,
            vec![LiveSegment {
                model: Some("GPT-6 Luna".into()),
                model_id: Some("opencode-go/gpt-6-luna".into()),
                input_chars: 4_000_000,
                output_chars: 400_000,
                ..Default::default()
            }],
        );
        app.interactive_sessions = vec![record.clone()];

        let snapshots = app.live_acp_usage.snapshots();
        assert_eq!(
            interactive_session_cost_summary_with_live(&record, &snapshots).text(),
            "≈$0.15"
        );
        let steps = interactive_session_step_summaries_with_live(
            &record,
            OffsetDateTime::now_utc(),
            &snapshots,
        );
        assert_eq!(steps[0].label, "OpenCode");
        assert_eq!(steps[0].cost.as_deref(), Some("≈$0.15"));
        let cards = app.dashboard_cards();
        let card = dashboard_session_card(&cards, record.id);
        assert_eq!(card.steps[0].label, "OpenCode");
        assert_eq!(card.steps[0].cost.as_deref(), Some("≈$0.15"));

        registration.handle.lock().reported_usd = Some(0.01);
        registration.handle.lock().reported_usd_final = false;
        let snapshots = app.live_acp_usage.snapshots();
        assert_eq!(
            interactive_session_cost_summary_with_live(&record, &snapshots).text(),
            "$0.01+"
        );
        let steps = interactive_session_step_summaries_with_live(
            &record,
            OffsetDateTime::now_utc(),
            &snapshots,
        );
        assert_eq!(steps[0].label, "OpenCode");
        assert_eq!(steps[0].cost.as_deref(), Some("$0.01+"));
        registration.handle.lock().reported_usd_final = true;
        let snapshots = app.live_acp_usage.snapshots();
        assert_eq!(
            interactive_session_cost_summary_with_live(&record, &snapshots).text(),
            "$0.01"
        );
        let steps = interactive_session_step_summaries_with_live(
            &record,
            OffsetDateTime::now_utc(),
            &snapshots,
        );
        assert_eq!(steps[0].label, "OpenCode");
        assert_eq!(steps[0].cost.as_deref(), Some("$0.01"));

        record.update_turn_usage(
            Some(index),
            StepUsageMetrics {
                tokens_read: 1_000_000,
                ..Default::default()
            },
            vec![RequestUsageRecord {
                provider: Some("opencode".into()),
                thread_id: Some("thread".into()),
                turn_id: Some("turn".into()),
                model: Some("GPT-6 Luna".into()),
                model_id: Some("opencode-go/gpt-6-luna".into()),
                input_tokens: 1_000_000,
                output_tokens: 0,
                cache_write_input_tokens: Some(0),
                ..Default::default()
            }],
        );
        record.mark_terminal(InteractiveSessionStatus::Completed);
        let snapshots = app.live_acp_usage.snapshots();
        assert_eq!(
            interactive_session_cost_summary_with_live(&record, &snapshots).text(),
            "~$0.20"
        );
        drop(registration);
        assert!(app.live_acp_usage.snapshots().is_empty());
        assert_eq!(
            interactive_session_cost_summary_with_live(&record, &BTreeMap::new()).text(),
            "~$0.20"
        );
    }

    #[test]
    fn interactive_chat_confirmed_zero_opencode_turn_keeps_base_label_and_hides_price_source() {
        let temp = crate::test_support::TestTempDir::new().unwrap();
        let root = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
        let mut app = TuiApp::new(root.clone()).unwrap();
        app.onboarding = None;
        app.dashboard_max_age_hours = 1;
        app.dashboard_max_age_hours_config = Some(1);
        let mut record = dashboard_test_interactive_session(
            &root,
            InteractiveHarness::OpenCode,
            "Confirmed zero",
            InteractiveSessionStatus::Running,
        );
        record.acp = Some(true);
        let index = record.push_running_turn(Some("opencode-go/gpt-6-luna".into()), None);
        record.update_turn_usage(
            Some(index),
            StepUsageMetrics {
                tokens_read: 10,
                tokens_written: 4,
                ..Default::default()
            },
            vec![RequestUsageRecord {
                provider: Some("opencode".into()),
                thread_id: Some("thread".into()),
                turn_id: Some("turn".into()),
                model: Some("GPT-6 Luna".into()),
                model_id: Some("opencode-go/gpt-6-luna".into()),
                input_tokens: 10,
                output_tokens: 4,
                cache_write_input_tokens: Some(0),
                reported_turn_usd: Some(0.into()),
                ..Default::default()
            }],
        );
        record.mark_terminal(InteractiveSessionStatus::Completed);
        app.interactive_sessions = vec![record.clone()];

        let steps = interactive_session_step_summaries(&record, OffsetDateTime::now_utc());
        assert_eq!(steps.len(), 1);
        assert_eq!(steps[0].label, "OpenCode");
        assert_eq!(steps[0].cost.as_deref(), Some("~<$0.01"));
        assert!(!steps[0].label.contains("USD reported by provider"));
        assert!(!steps[0].label.contains("confirmed final amount"));

        let cards = app.dashboard_cards();
        let card = dashboard_session_card(&cards, record.id);
        assert_eq!(card.steps[0].label, "OpenCode");
        assert_eq!(card.steps[0].cost.as_deref(), Some("~<$0.01"));
        assert!(!card.steps[0].label.contains("USD reported by provider"));
        assert!(!card.steps[0].label.contains("confirmed final amount"));
    }

    #[test]
    fn acp_chat_snapshots_replace_live_prices_and_survive_restart() {
        let temp = crate::test_support::TestTempDir::new().unwrap();
        let root = Utf8PathBuf::from_path_buf(temp.path().to_owned()).unwrap();
        let mut record = dashboard_test_interactive_session(
            &root,
            InteractiveHarness::Antigravity,
            "Pricing",
            InteractiveSessionStatus::Running,
        );
        record.acp = Some(true);
        let index = record.push_running_turn(Some("Orchestrator (Neon)".into()), None);
        let mut report = RequestUsageRecord {
            provider: Some("antigravity".into()),
            model: Some("gemini-4-neon-low".into()),
            input_tokens: 40_000,
            incomplete_reasons: vec![
                "request_boundaries_unknown".into(),
                "output_tokens_missing".into(),
            ],
            ..Default::default()
        };
        let check_snapshot =
            |record: &mut InteractiveSessionRecord, report: &RequestUsageRecord, price: &str| {
                record.update_turn_usage(Some(index), report.usage(), vec![report.clone()]);
                assert_eq!(
                    interactive_session_step_summaries(record, OffsetDateTime::now_utc())[0]
                        .cost
                        .as_deref(),
                    Some(price)
                );
                assert_eq!(interactive_session_cost_summary(record).text(), price);
            };
        check_snapshot(&mut record, &report, "~$0.12+");
        report.reported_turn_usd = serde_json::Number::from_f64(0.20);
        check_snapshot(&mut record, &report, "$0.20");
        report.reported_turn_usd = None;
        report.reported_turn_usd_partial = serde_json::Number::from_f64(0.20);
        check_snapshot(&mut record, &report, "$0.20+");
        report.reported_turn_usd_partial = None;
        report.reported_turn_usd = Some(0.into());
        check_snapshot(&mut record, &report, "$0.00");
        report.reported_turn_usd = serde_json::Number::from_f64(0.20);
        report.output_tokens = 4_000;
        report
            .incomplete_reasons
            .retain(|r| r != "output_tokens_missing");
        check_snapshot(&mut record, &report, "~$0.18");
        check_snapshot(&mut record, &report, "~$0.18");
        record.mark_terminal(InteractiveSessionStatus::Killed);
        save_interactive_session(&root, &record).unwrap();
        let sessions = load_interactive_sessions(&root).unwrap();
        assert_eq!(
            interactive_session_step_summaries(&sessions[0], OffsetDateTime::now_utc())[0]
                .cost
                .as_deref(),
            Some("~$0.18")
        );
        assert_eq!(
            interactive_session_cost_summary(&sessions[0]).text(),
            "~$0.18"
        );

        // Older sessions only stored the requested model and turn aggregate.
        record.turns[0].request_usage.clear();
        record.turns[0].requested_model = Some("Claude Sonnet 4.6 (Thinking)".into());
        let cost =
            estimate_interactive_turn_cost(&record, &record.turns[0], PricingPeriod::Verified)
                .unwrap();
        assert_eq!(cost.text().as_deref(), Some("~$0.18"));
        assert!(
            cost.incomplete_reasons
                .iter()
                .any(|r| r == "requested_model_assumed")
        );
    }

    #[test]
    fn interactive_session_first_rendered_turn_uses_harness_label_regardless_of_index() {
        let temp = crate::test_support::TestTempDir::new().unwrap();
        let root = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
        let mut record = dashboard_test_interactive_session(
            &root,
            InteractiveHarness::Codex,
            "Persisted turns",
            InteractiveSessionStatus::Running,
        );
        record.turns = [7, 8]
            .into_iter()
            .map(|index| InteractiveSessionTurnRecord {
                reply: None,
                approval: None,
                explanation_usage: Vec::new(),
                requested_effort: None,
                effective_effort: None,
                steering: Vec::new(),
                acp_launch: None,
                implement_from_plan: false,
                index,
                status: InteractiveSessionTurnStatus::Pending,
                turn_generation: None,
                requested_model: None,
                requested_service_tier: None,
                effective_service_tier: None,
                started_at: None,
                completed_at: None,
                usage: StepUsageMetrics::default(),
                request_usage: Vec::new(),
            })
            .collect();

        let steps = interactive_session_step_summaries(&record, OffsetDateTime::now_utc());

        assert_eq!(
            steps
                .iter()
                .map(|step| step.label.as_str())
                .collect::<Vec<_>>(),
            vec!["Codex", "turn 8"]
        );
    }

    #[test]
    fn interactive_codex_turn_labels_ignore_requested_and_effective_speed() {
        let temp = crate::test_support::TestTempDir::new().unwrap();
        let root = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
        let mut record = dashboard_test_interactive_session(
            &root,
            InteractiveHarness::Codex,
            "Speed settings",
            InteractiveSessionStatus::Running,
        );
        for _ in 0..3 {
            record.push_running_turn(None, None);
        }
        for (requested, effective) in [
            (None, None),
            (Some("standard"), Some("default")),
            (Some("fast"), Some("priority")),
            (Some("fast"), None),
            (None, Some("priority")),
            (Some("fast"), Some("default")),
        ] {
            for turn in &mut record.turns {
                turn.requested_service_tier = requested.map(str::to_owned);
                turn.effective_service_tier = effective.map(str::to_owned);
            }
            let steps = interactive_session_step_summaries(&record, OffsetDateTime::now_utc());
            assert_eq!(
                steps.into_iter().map(|step| step.label).collect::<Vec<_>>(),
                ["Codex", "turn 2", "turn 3"],
                "requested {requested:?}, effective {effective:?}"
            );
        }
    }

    #[test]
    fn dashboard_session_actions_route_to_session_confirmations() {
        let temp = crate::test_support::TestTempDir::new().unwrap();
        let root = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
        let mut app = TuiApp::new(root.clone()).unwrap();
        app.onboarding = None;
        let running = dashboard_test_interactive_session(
            &root,
            InteractiveHarness::Antigravity,
            "Running",
            InteractiveSessionStatus::Running,
        );
        let completed = dashboard_test_interactive_session(
            &root,
            InteractiveHarness::Codex,
            "Completed",
            InteractiveSessionStatus::Completed,
        );
        app.interactive_sessions = vec![running.clone(), completed.clone()];
        let (app_tx, _rx) = mpsc::unbounded_channel();

        app.activate_dashboard_card_action(
            TaskCardSelection::Session(running.id),
            DashboardCardAction::Abort,
            &app_tx,
        );
        assert!(matches!(
            app.confirmation.as_ref().map(|(_, action)| action),
            Some(ConfirmAction::AbortInteractiveSession { session_id }) if *session_id == running.id
        ));

        app.confirmation = None;
        app.confirm_cleanup_task_selection(TaskCardSelection::Session(running.id));
        assert!(app.confirmation.is_none());
        assert_eq!(
            app.error_message.as_deref(),
            Some("abort the running session before cleanup")
        );

        app.error_message = None;
        app.activate_dashboard_card_action(
            TaskCardSelection::Session(completed.id),
            DashboardCardAction::Cleanup,
            &app_tx,
        );
        assert!(matches!(
            app.confirmation.as_ref().map(|(_, action)| action),
            Some(ConfirmAction::CleanupInteractiveSession { session_id }) if *session_id == completed.id
        ));
    }

    fn dashboard_buffer_row_text(buffer: &Buffer, y: u16, x: u16, width: u16) -> String {
        (x..x.saturating_add(width))
            .map(|column| buffer[(column, y)].symbol())
            .collect()
    }

    fn dashboard_buffer_text(buffer: &Buffer) -> String {
        let area = buffer.area;
        let mut text = String::new();
        for y in area.y..area.y.saturating_add(area.height) {
            for x in area.x..area.x.saturating_add(area.width) {
                text.push_str(buffer[(x, y)].symbol());
            }
            text.push('\n');
        }
        text
    }

    #[test]
    fn composed_task_display_name_uses_replacement_priority() {
        assert_eq!(
            composed_task_display_name("Implement dashboard cards", None, None),
            "Implement dashboard cards"
        );
        assert_eq!(
            composed_task_display_name("  Implement\n\nwide   dashboard   cards  ", None, None),
            "Implement"
        );
        assert_eq!(
            composed_task_display_name("Implement dashboard cards. Then update docs.", None, None,),
            "Implement dashboard cards"
        );
        assert_eq!(
            composed_task_display_name(
                "Implement dashboard cards",
                Some("Dashboard Task Cards"),
                None,
            ),
            "Dashboard Task Cards"
        );
        assert_eq!(
            composed_task_display_name(
                "Implement dashboard cards",
                Some("Dashboard Task Cards"),
                Some("Render dashboard task cards")
            ),
            "Render dashboard task cards"
        );
    }

    #[test]
    fn dashboard_stress_layout_keeps_visible_hits_and_dialog_owner_coherent() {
        let temp = crate::test_support::TestTempDir::new().unwrap();
        let root = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
        let mut app = TuiApp::new(root.clone()).unwrap();
        app.set_side_panel_visible(false);
        app.focus_pane = FocusPane::Main;
        app.modal_dialog_reveal_override = true;
        app.onboarding = None;

        let mut recent = Vec::new();
        let mut selected = None;
        for index in 0..24 {
            let run = dashboard_test_task(
                &root,
                &format!("active task {index:02}"),
                TaskStatus::Running,
            );
            let task_key = insert_dashboard_test_active(&mut app, &run, ActiveTaskPhase::Running);
            if index == 12 {
                selected = Some(TaskCardSelection::Active(task_key));
                let message = "Abort selected task?".to_owned();
                app.confirmation = Some((
                    message.clone(),
                    ConfirmAction::AbortTask {
                        task_key,
                        suppress_step_failure_dialog_on_finish: false,
                    },
                ));
                app.visible_non_question_modal =
                    Some(VisibleNonQuestionModal::Confirmation { message });
            }
            recent.push(run);
        }
        for index in 0..16 {
            recent.push(dashboard_test_task(
                &root,
                &format!("recent task {index:02}"),
                TaskStatus::Completed,
            ));
        }
        app.recent_tasks = recent;
        app.selected_task_card = selected;
        app.dashboard_scroll = 2;

        let buffer = render_dashboard_test_buffer(&mut app, 220, 44);
        let text = dashboard_buffer_text(&buffer);
        let card_hits = app
            .layout
            .main_content_hits
            .iter()
            .filter(|hit| {
                hit.scope == TaskDetailHitScope::Dashboard
                    && matches!(hit.kind, MainContentHitKind::DashboardCard(_))
            })
            .collect::<Vec<_>>();

        assert!(text.contains("Active"), "{text}");
        assert!(app.dashboard_columns > 1);
        assert!(app.dashboard_visible_cards > 0);
        assert!(
            card_hits.len()
                <= app
                    .dashboard_visible_cards
                    .saturating_add(app.dashboard_columns)
        );
        assert!(
            card_hits
                .iter()
                .all(|hit| hit.area.width > 0 && hit.area.height > 0)
        );
        assert!(selected.is_some_and(|selection| {
            card_hits.iter().any(|hit| {
                matches!(hit.kind, MainContentHitKind::DashboardCard(existing) if existing == selection)
            })
        }));
        assert!(!app.layout.confirmation_button_hits.is_empty());
    }

    #[test]
    fn dashboard_task_elapsed_uses_now_for_running_and_waiting_tasks() {
        use crate::artifacts::{StepStatus, StepTaskMetadata, StepUsageMetrics};

        let started_at = OffsetDateTime::UNIX_EPOCH;
        let completed_at = started_at + time::Duration::seconds(1);
        let now = started_at + time::Duration::seconds(64);
        let run_with_status = |status: TaskStatus| {
            let mut metadata = TaskMetadata::new(
                "elapsed",
                Utf8PathBuf::from("."),
                None,
                TaskKind::Workflow,
                1,
            );
            metadata.status = status;
            metadata.updated_at = completed_at;
            metadata.steps = vec![StepTaskMetadata {
                id: "step".to_owned(),
                harness: Some(HarnessKind::FakeCodex),
                mode: StepMode::ReadOnly,
                status: StepStatus::Completed,
                attempts: 1,
                worktree: None,
                artifact: None,
                patch: None,
                pending_question: None,
                auxiliary_artifacts: Vec::new(),
                warnings: Vec::new(),
                latest_harness_invocation: None,
                usage: StepUsageMetrics::default(),
                request_usage: Vec::new(),
                eta_threshold_reached: false,
                explanation_usage: Vec::new(),
                retry_state: Default::default(),
                error: None,
                accumulated_elapsed_ms: 0,
                started_at: Some(started_at),
                completed_at: Some(completed_at),
            }];
            RecentTask {
                metadata,
                task_dir: Utf8PathBuf::from("."),
            }
        };

        assert_eq!(
            dashboard_task_elapsed_text(&run_with_status(TaskStatus::Running), now),
            "1m04s"
        );
        assert_eq!(
            dashboard_task_elapsed_text(&run_with_status(TaskStatus::WaitingForUser), now),
            "1m04s"
        );
        assert_eq!(
            dashboard_task_elapsed_text(&run_with_status(TaskStatus::Completed), now),
            "1s"
        );
    }

    fn group_totals_at(seconds: i64) -> OffsetDateTime {
        OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(seconds)
    }

    fn group_totals_test_step(
        id: &str,
        started_at: Option<OffsetDateTime>,
        completed_at: Option<OffsetDateTime>,
        status: crate::artifacts::StepStatus,
    ) -> crate::artifacts::StepTaskMetadata {
        let mut step = dashboard_idle_test_step(status);
        step.id = id.to_owned();
        step.started_at = started_at;
        step.completed_at = completed_at;
        step.attempts = u32::from(started_at.is_some());
        step
    }

    fn group_totals_test_group(
        root: &Utf8Path,
        parent_status: TaskStatus,
        parallel: bool,
    ) -> (RecentTask, RecentTask, RecentTask) {
        use crate::artifacts::{TaskParentSubtask, TaskSubtaskRef, TaskSubtasks};
        let mut parent = dashboard_test_task(root, "parent", parent_status);
        parent.metadata.kind = TaskKind::SubtaskGroup {
            title: "Parent task".to_owned(),
        };
        let mut first = dashboard_test_task(root, "first child", TaskStatus::Queued);
        first.metadata.parent_subtask = Some(TaskParentSubtask {
            workflow: None,
            parent_task_id: parent.metadata.id,
            index: 1,
            total: 2,
            title: "first child".to_owned(),
            previous_sibling_id: None,
        });
        let mut second = dashboard_test_task(root, "second child", TaskStatus::Queued);
        second.metadata.parent_subtask = Some(TaskParentSubtask {
            workflow: None,
            parent_task_id: parent.metadata.id,
            index: 2,
            total: 2,
            title: "second child".to_owned(),
            previous_sibling_id: Some(first.metadata.id),
        });
        parent.metadata.subtasks = Some(TaskSubtasks {
            workflow: None,
            parallel,
            children: vec![
                TaskSubtaskRef {
                    task_id: first.metadata.id,
                    index: 1,
                    title: "first child".to_owned(),
                },
                TaskSubtaskRef {
                    task_id: second.metadata.id,
                    index: 2,
                    title: "second child".to_owned(),
                },
            ],
        });
        (parent, first, second)
    }

    fn group_totals_set_projection(app: &mut TuiApp, task_id: Uuid, usd: f64) {
        let mut projection = DashboardTaskProjection::default();
        projection.cost.known_usd = usd;
        projection.cost.priceable_attempts = 1;
        let step = projection.steps.entry("implement".to_owned()).or_default();
        step.cost.known_usd = usd;
        step.cost.priceable_attempts = 1;
        app.dashboard_task_projections.insert(task_id, projection);
    }

    fn group_totals_for(
        app: &TuiApp,
        parent_id: Uuid,
        now: OffsetDateTime,
    ) -> DashboardGroupTotals {
        let indexes = DashboardTaskIndexes::new(app);
        let parent = app
            .recent_tasks
            .iter()
            .find(|run| run.metadata.id == parent_id)
            .expect("group parent");
        app.dashboard_group_totals(parent, &indexes, now)
            .expect("group totals")
    }

    fn group_totals_recent_task_mut(app: &mut TuiApp, task_id: Uuid) -> &mut RecentTask {
        app.recent_tasks
            .iter_mut()
            .find(|run| run.metadata.id == task_id)
            .expect("recent task")
    }

    #[test]
    fn group_totals_stay_cumulative_across_every_phase_transition() {
        use crate::artifacts::StepStatus;
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let mut app = TuiApp::new(root.clone()).unwrap();
        app.onboarding = None;
        let (mut parent, mut first, mut second) =
            group_totals_test_group(&root, TaskStatus::Running, false);
        let (parent_id, first_id, second_id) =
            (parent.metadata.id, first.metadata.id, second.metadata.id);
        parent.metadata.steps = vec![group_totals_test_step(
            "plan",
            Some(group_totals_at(0)),
            Some(group_totals_at(120)),
            StepStatus::Completed,
        )];
        first.metadata.steps = vec![group_totals_test_step(
            "implement",
            None,
            None,
            StepStatus::Pending,
        )];
        second.metadata.steps = vec![group_totals_test_step(
            "implement",
            None,
            None,
            StepStatus::Pending,
        )];
        app.recent_tasks = vec![parent, first, second];
        group_totals_set_projection(&mut app, parent_id, 0.20);

        // Parent planning: 2m / $0.20.
        let totals = group_totals_for(&app, parent_id, group_totals_at(120));
        assert_eq!(totals.elapsed, "2m00s");
        assert_eq!(totals.cost.text(), "$0.20");

        // First child completed: 7m / $0.70, whichever task the card shows.
        group_totals_set_projection(&mut app, first_id, 0.50);
        let first = group_totals_recent_task_mut(&mut app, first_id);
        first.metadata.status = TaskStatus::Completed;
        first.metadata.steps = vec![group_totals_test_step(
            "implement",
            Some(group_totals_at(120)),
            Some(group_totals_at(420)),
            StepStatus::Completed,
        )];
        let totals = group_totals_for(&app, parent_id, group_totals_at(420));
        assert_eq!(totals.elapsed, "7m00s");
        assert_eq!(totals.cost.text(), "$0.70");
        let indexes = DashboardTaskIndexes::new(&app);
        let parent = app
            .recent_tasks
            .iter()
            .find(|run| run.metadata.id == parent_id)
            .unwrap();
        let display = app
            .recent_tasks
            .iter()
            .find(|run| run.metadata.id == first_id)
            .unwrap();
        let metadata = app.dashboard_card_aggregate_metadata(
            parent,
            display,
            group_totals_at(420),
            None,
            &indexes,
        );
        assert_eq!(metadata.parts[0].text, "7m00s");
        assert_eq!(metadata.parts[1].text, "$0.70");

        // Second child starts: totals hold at 7m / $0.70.
        let second = group_totals_recent_task_mut(&mut app, second_id);
        second.metadata.status = TaskStatus::Running;
        second.metadata.steps = vec![group_totals_test_step(
            "implement",
            Some(group_totals_at(420)),
            None,
            StepStatus::Running,
        )];
        let totals = group_totals_for(&app, parent_id, group_totals_at(420));
        assert_eq!(totals.elapsed, "7m00s");
        assert_eq!(totals.cost.text(), "$0.70");

        // Second child completed and parent integration starts: 12m / $1.30,
        // through both the recent-card and active-card metadata paths.
        group_totals_set_projection(&mut app, second_id, 0.60);
        let second = group_totals_recent_task_mut(&mut app, second_id);
        second.metadata.status = TaskStatus::Completed;
        second.metadata.steps = vec![group_totals_test_step(
            "implement",
            Some(group_totals_at(420)),
            Some(group_totals_at(720)),
            StepStatus::Completed,
        )];
        let parent = group_totals_recent_task_mut(&mut app, parent_id);
        parent.metadata.steps.push(group_totals_test_step(
            "integrate",
            Some(group_totals_at(720)),
            None,
            StepStatus::Running,
        ));
        let totals = group_totals_for(&app, parent_id, group_totals_at(720));
        assert_eq!(totals.elapsed, "12m00s");
        assert_eq!(totals.cost.text(), "$1.30");
        let indexes = DashboardTaskIndexes::new(&app);
        let parent = app
            .recent_tasks
            .iter()
            .find(|run| run.metadata.id == parent_id)
            .unwrap();
        let metadata =
            app.dashboard_task_aggregate_metadata(parent, group_totals_at(720), None, &indexes);
        assert_eq!(metadata.parts[0].text, "12m00s");
        assert_eq!(metadata.parts[1].text, "$1.30");
        let parent_run = group_totals_recent_task_mut(&mut app, parent_id).clone();
        let key = insert_dashboard_test_active(
            &mut app,
            &parent_run,
            super::super::scheduler::ActiveTaskPhase::Running,
        );
        let card = app
            .dashboard_cards()
            .into_iter()
            .find(|card| card.selection == TaskCardSelection::Active(key))
            .expect("active parent card");
        assert!(
            card.aggregate_metadata.text().contains("$1.30"),
            "{}",
            card.aggregate_metadata.text()
        );
        app.active_tasks.remove(&key);

        // Parent completed: 15m / $1.60 anchored at the final execution
        // end, not at the observation time.
        group_totals_set_projection(&mut app, parent_id, 0.50);
        let parent = group_totals_recent_task_mut(&mut app, parent_id);
        parent.metadata.status = TaskStatus::Completed;
        parent.metadata.steps[1].status = StepStatus::Completed;
        parent.metadata.steps[1].completed_at = Some(group_totals_at(900));
        let totals = group_totals_for(&app, parent_id, group_totals_at(3600));
        assert_eq!(totals.elapsed, "15m00s");
        assert_eq!(totals.cost.text(), "$1.60");
    }

    #[test]
    fn group_totals_parallel_children_count_overlap_once() {
        use crate::artifacts::StepStatus;
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let mut app = TuiApp::new(root.clone()).unwrap();
        app.onboarding = None;
        let (mut parent, mut first, mut second) =
            group_totals_test_group(&root, TaskStatus::WaitingForDependencies, true);
        let (parent_id, first_id, second_id) =
            (parent.metadata.id, first.metadata.id, second.metadata.id);
        parent.metadata.steps = vec![group_totals_test_step(
            "plan",
            Some(group_totals_at(0)),
            Some(group_totals_at(120)),
            StepStatus::Completed,
        )];
        for child in [&mut first, &mut second] {
            child.metadata.status = TaskStatus::Running;
            child.metadata.steps = vec![group_totals_test_step(
                "implement",
                Some(group_totals_at(120)),
                None,
                StepStatus::Running,
            )];
        }
        app.recent_tasks = vec![parent, first, second];
        group_totals_set_projection(&mut app, parent_id, 0.20);
        group_totals_set_projection(&mut app, first_id, 0.50);
        group_totals_set_projection(&mut app, second_id, 0.60);

        // Two simultaneous five-minute children: five minutes elapsed
        // beyond the parent's two minutes, and both children's costs.
        let totals = group_totals_for(&app, parent_id, group_totals_at(420));
        assert_eq!(totals.elapsed, "7m00s");
        assert_eq!(totals.cost.text(), "$1.30");

        for child_id in [first_id, second_id] {
            let child = group_totals_recent_task_mut(&mut app, child_id);
            child.metadata.status = TaskStatus::Completed;
            child.metadata.steps = vec![group_totals_test_step(
                "implement",
                Some(group_totals_at(120)),
                Some(group_totals_at(420)),
                StepStatus::Completed,
            )];
        }
        group_totals_set_projection(&mut app, parent_id, 0.50);
        let parent = group_totals_recent_task_mut(&mut app, parent_id);
        parent.metadata.status = TaskStatus::Completed;
        parent.metadata.steps = vec![
            group_totals_test_step(
                "plan",
                Some(group_totals_at(0)),
                Some(group_totals_at(120)),
                StepStatus::Completed,
            ),
            group_totals_test_step(
                "integrate",
                Some(group_totals_at(420)),
                Some(group_totals_at(540)),
                StepStatus::Completed,
            ),
        ];
        let totals = group_totals_for(&app, parent_id, group_totals_at(9999));
        assert_eq!(totals.elapsed, "9m00s");
        assert_eq!(totals.cost.text(), "$1.60");
    }

    #[test]
    fn group_totals_include_approval_dependency_waits_and_handoffs() {
        use crate::artifacts::StepStatus;
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let mut app = TuiApp::new(root.clone()).unwrap();
        app.onboarding = None;
        let (mut parent, mut first, mut second) =
            group_totals_test_group(&root, TaskStatus::WaitingForUser, false);
        let (parent_id, first_id, second_id) =
            (parent.metadata.id, first.metadata.id, second.metadata.id);
        parent.metadata.steps = vec![group_totals_test_step(
            "plan",
            Some(group_totals_at(0)),
            Some(group_totals_at(60)),
            StepStatus::Completed,
        )];
        first.metadata.steps = vec![group_totals_test_step(
            "implement",
            None,
            None,
            StepStatus::Pending,
        )];
        second.metadata.steps = vec![group_totals_test_step(
            "implement",
            None,
            None,
            StepStatus::Pending,
        )];
        app.recent_tasks = vec![parent, first, second];
        group_totals_set_projection(&mut app, parent_id, 0.20);

        // Approval wait from 60s to 180s: no step is running, but the
        // live group span keeps counting.
        let totals = group_totals_for(&app, parent_id, group_totals_at(180));
        assert_eq!(totals.elapsed, "3m00s");
        assert_eq!(totals.cost.text(), "$0.20");

        // Handoff into the first child, which runs 180s..240s.
        group_totals_set_projection(&mut app, first_id, 0.50);
        let parent = group_totals_recent_task_mut(&mut app, parent_id);
        parent.metadata.status = TaskStatus::Running;
        let first = group_totals_recent_task_mut(&mut app, first_id);
        first.metadata.status = TaskStatus::Completed;
        first.metadata.steps = vec![group_totals_test_step(
            "implement",
            Some(group_totals_at(180)),
            Some(group_totals_at(240)),
            StepStatus::Completed,
        )];
        let second = group_totals_recent_task_mut(&mut app, second_id);
        second.metadata.status = TaskStatus::WaitingForDependencies;

        // Dependency wait until 300s, then the second child runs to 360s.
        let totals = group_totals_for(&app, parent_id, group_totals_at(300));
        assert_eq!(totals.elapsed, "5m00s");
        assert_eq!(totals.cost.text(), "$0.70");

        group_totals_set_projection(&mut app, parent_id, 0.40);
        group_totals_set_projection(&mut app, second_id, 0.30);
        let second = group_totals_recent_task_mut(&mut app, second_id);
        second.metadata.status = TaskStatus::Completed;
        second.metadata.steps = vec![group_totals_test_step(
            "implement",
            Some(group_totals_at(300)),
            Some(group_totals_at(360)),
            StepStatus::Completed,
        )];
        let parent = group_totals_recent_task_mut(&mut app, parent_id);
        parent.metadata.status = TaskStatus::Completed;
        parent.metadata.steps.push(group_totals_test_step(
            "integrate",
            Some(group_totals_at(360)),
            Some(group_totals_at(420)),
            StepStatus::Completed,
        ));
        let totals = group_totals_for(&app, parent_id, group_totals_at(9999));
        assert_eq!(totals.elapsed, "7m00s");
        assert_eq!(totals.cost.text(), "$1.20");
    }

    #[test]
    fn group_totals_retries_keep_earlier_attempts_and_restart_downstream() {
        use crate::artifacts::StepStatus;
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let mut app = TuiApp::new(root.clone()).unwrap();
        app.onboarding = None;
        let (mut parent, mut first, mut second) =
            group_totals_test_group(&root, TaskStatus::Completed, false);
        let (parent_id, first_id, second_id) =
            (parent.metadata.id, first.metadata.id, second.metadata.id);
        // The parent's earliest start survives only as an execution
        // record; its step fields were reset by the retry cycle.
        let plan_execution =
            parent
                .metadata
                .record_step_execution_start("plan", 1, group_totals_at(0));
        parent
            .metadata
            .complete_step_execution(plan_execution, group_totals_at(120));
        parent.metadata.steps = vec![
            group_totals_test_step("plan", None, None, StepStatus::Completed),
            group_totals_test_step(
                "integrate",
                Some(group_totals_at(720)),
                Some(group_totals_at(840)),
                StepStatus::Completed,
            ),
        ];
        // First child: failed attempt 120s..300s, retry 300s..480s.
        let attempt =
            first
                .metadata
                .record_step_execution_start("implement", 1, group_totals_at(120));
        first
            .metadata
            .complete_step_execution(attempt, group_totals_at(300));
        let attempt =
            first
                .metadata
                .record_step_execution_start("implement", 2, group_totals_at(300));
        first
            .metadata
            .complete_step_execution(attempt, group_totals_at(480));
        let mut first_step = group_totals_test_step(
            "implement",
            Some(group_totals_at(300)),
            Some(group_totals_at(480)),
            StepStatus::Completed,
        );
        first_step.attempts = 2;
        first_step.accumulated_elapsed_ms = 180_000;
        first.metadata.steps = vec![first_step];
        first.metadata.status = TaskStatus::Completed;
        // Second child restarted downstream: superseded 480s..600s work
        // followed by the accepted 600s..720s attempt.
        let attempt =
            second
                .metadata
                .record_step_execution_start("implement", 1, group_totals_at(480));
        second
            .metadata
            .complete_step_execution(attempt, group_totals_at(600));
        let attempt =
            second
                .metadata
                .record_step_execution_start("implement", 2, group_totals_at(600));
        second
            .metadata
            .complete_step_execution(attempt, group_totals_at(720));
        second.metadata.steps = vec![group_totals_test_step(
            "implement",
            Some(group_totals_at(600)),
            Some(group_totals_at(720)),
            StepStatus::Completed,
        )];
        second.metadata.status = TaskStatus::Completed;
        app.recent_tasks = vec![parent, first, second];
        // Projections carry every attempt: parent planning+integration,
        // both first-child attempts, and superseded plus accepted work.
        group_totals_set_projection(&mut app, parent_id, 0.20);
        group_totals_set_projection(&mut app, first_id, 0.90);
        group_totals_set_projection(&mut app, second_id, 0.80);

        let totals = group_totals_for(&app, parent_id, group_totals_at(9999));
        assert_eq!(totals.elapsed, "14m00s");
        assert_eq!(totals.cost.text(), "$1.90");
    }

    #[test]
    fn group_totals_live_estimate_replaces_recorded_without_double_counting() {
        use crate::artifacts::StepStatus;
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let mut app = TuiApp::new(root.clone()).unwrap();
        app.onboarding = None;
        let (mut parent, mut first, mut second) =
            group_totals_test_group(&root, TaskStatus::Running, false);
        let (parent_id, first_id) = (parent.metadata.id, first.metadata.id);
        parent.metadata.steps = vec![group_totals_test_step(
            "plan",
            Some(group_totals_at(0)),
            Some(group_totals_at(120)),
            StepStatus::Completed,
        )];
        first.metadata.status = TaskStatus::Running;
        first.metadata.steps = vec![group_totals_test_step(
            "implement",
            Some(group_totals_at(120)),
            None,
            StepStatus::Running,
        )];
        second.metadata.steps = vec![group_totals_test_step(
            "implement",
            None,
            None,
            StepStatus::Pending,
        )];
        app.recent_tasks = vec![parent, first, second];
        group_totals_set_projection(&mut app, parent_id, 0.20);
        // Recorded completed invocations for the running child.
        group_totals_set_projection(&mut app, first_id, 0.50);

        // The live overlay carries recorded plus estimated usage for the
        // step as one total; the group must use it once, not add both.
        let snapshot = LiveUsage {
            reported_usd: Some(0.70),
            reported_usd_final: true,
            ..Default::default()
        };
        let live = crate::tui::task_cost::estimate_live_acp_cost(
            &snapshot,
            crate::tui::task_cost::PricingPeriod::current(),
        );
        app.live_step_costs
            .insert(first_id, BTreeMap::from([("implement".to_owned(), live)]));
        let totals = group_totals_for(&app, parent_id, group_totals_at(300));
        assert_eq!(totals.elapsed, "5m00s");
        assert_eq!(totals.cost.text(), "$0.90");

        // Recorded terminal usage replaces the estimate exactly once.
        app.live_step_costs.remove(&first_id);
        group_totals_set_projection(&mut app, first_id, 0.55);
        let totals = group_totals_for(&app, parent_id, group_totals_at(300));
        assert_eq!(totals.cost.text(), "$0.75");
    }

    #[test]
    fn group_totals_cover_ordered_plan_groups() {
        use crate::artifacts::{GroupPhase, GroupResult, PlanGroup, PlanMember, StepStatus};
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let mut app = TuiApp::new(root.clone()).unwrap();
        app.onboarding = None;
        let (mut parent, mut first, mut second) =
            group_totals_test_group(&root, TaskStatus::WaitingForDependencies, false);
        let (parent_id, first_id, second_id) =
            (parent.metadata.id, first.metadata.id, second.metadata.id);
        parent.metadata.kind = TaskKind::Workflow;
        parent.metadata.workflow_id = "plan_implement_review".to_owned();
        parent.metadata.subtasks.as_mut().unwrap().workflow = Some(PlanGroup {
            sequence: 1,
            attempt: 1,
            question: Some("q".to_owned()),
            markdown_digest: "m".to_owned(),
            review_override: None,
            assessment_digest: "a".to_owned(),
            outcomes: vec!["one".to_owned(), "two".to_owned()],
            generation: 1,
            prepared: 2,
            phase: GroupPhase::Executing,
            pause: None,
            answer_order: None,
            serial_predecessors: Vec::new(),
            results: vec![GroupResult {
                base_head: "base".to_owned(),
                id: first_id,
                generation: 1,
                predecessor: None,
                implementation: 1,
                tests: 2,
                review: None,
                git: None,
                digest: "digest".to_owned(),
                empty: false,
            }],
            superseded: Vec::new(),
            retry_input: None,
            integration: None,
            instructions: String::new(),
        });
        for (child, outcome) in [(&mut first, "one"), (&mut second, "two")] {
            child.metadata.parent_subtask.as_mut().unwrap().workflow = Some(PlanMember {
                completion: None,
                retry_input: None,
                superseded_through: 0,
                inherited_digest: None,
                refreshed_digest: None,
                review_override: None,
                outcome: outcome.to_owned(),
                generation: 1,
            });
        }
        parent.metadata.steps = vec![group_totals_test_step(
            "plan",
            Some(group_totals_at(0)),
            Some(group_totals_at(120)),
            StepStatus::Completed,
        )];
        first.metadata.status = TaskStatus::Completed;
        first.metadata.steps = vec![group_totals_test_step(
            "implement",
            Some(group_totals_at(120)),
            Some(group_totals_at(420)),
            StepStatus::Completed,
        )];
        second.metadata.status = TaskStatus::Running;
        second.metadata.steps = vec![group_totals_test_step(
            "implement",
            Some(group_totals_at(420)),
            None,
            StepStatus::Running,
        )];
        app.recent_tasks = vec![parent, first, second];
        group_totals_set_projection(&mut app, parent_id, 0.20);
        group_totals_set_projection(&mut app, first_id, 0.50);

        let totals = group_totals_for(&app, parent_id, group_totals_at(600));
        assert_eq!(totals.elapsed, "10m00s");
        assert_eq!(totals.cost.text(), "$0.70");

        group_totals_set_projection(&mut app, parent_id, 0.50);
        group_totals_set_projection(&mut app, second_id, 0.60);
        let second = group_totals_recent_task_mut(&mut app, second_id);
        second.metadata.status = TaskStatus::Completed;
        second.metadata.steps = vec![group_totals_test_step(
            "implement",
            Some(group_totals_at(420)),
            Some(group_totals_at(720)),
            StepStatus::Completed,
        )];
        let parent = group_totals_recent_task_mut(&mut app, parent_id);
        parent.metadata.status = TaskStatus::Completed;
        parent
            .metadata
            .subtasks
            .as_mut()
            .unwrap()
            .workflow
            .as_mut()
            .unwrap()
            .phase = GroupPhase::Verified;
        parent.metadata.steps.push(group_totals_test_step(
            "integrate",
            Some(group_totals_at(720)),
            Some(group_totals_at(900)),
            StepStatus::Completed,
        ));
        let totals = group_totals_for(&app, parent_id, group_totals_at(9999));
        assert_eq!(totals.elapsed, "15m00s");
        assert_eq!(totals.cost.text(), "$1.60");
    }

    #[test]
    fn group_totals_missing_usage_and_records_keep_partial_indicator() {
        use crate::artifacts::StepStatus;
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let mut app = TuiApp::new(root.clone()).unwrap();
        app.onboarding = None;
        let (mut parent, mut first, second) =
            group_totals_test_group(&root, TaskStatus::Running, false);
        let parent_id = parent.metadata.id;
        parent.metadata.steps = vec![group_totals_test_step(
            "plan",
            Some(group_totals_at(0)),
            Some(group_totals_at(120)),
            StepStatus::Completed,
        )];
        let mut attempted = group_totals_test_step(
            "implement",
            Some(group_totals_at(120)),
            Some(group_totals_at(240)),
            StepStatus::Completed,
        );
        attempted.harness = Some(HarnessKind::FakeCodex);
        first.metadata.status = TaskStatus::Completed;
        first.metadata.steps = vec![attempted];
        // The second child's record is unavailable: it contributes
        // nothing, and the first child's unpriced attempt keeps the
        // partial marker on the priced parent subtotal.
        app.recent_tasks = vec![parent, first];
        let _ = second;
        group_totals_set_projection(&mut app, parent_id, 0.20);

        let totals = group_totals_for(&app, parent_id, group_totals_at(240));
        assert_eq!(totals.elapsed, "4m00s");
        assert!(totals.cost.has_unpriceable_attempt);
        assert_eq!(totals.cost.text(), "$0.20+");
    }

    #[test]
    fn group_totals_leave_subtask_details_and_standalone_cards_unchanged() {
        use crate::artifacts::StepStatus;
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let mut app = TuiApp::new(root.clone()).unwrap();
        app.onboarding = None;
        let (mut parent, mut first, mut second) =
            group_totals_test_group(&root, TaskStatus::Completed, false);
        let (parent_id, first_id, second_id) =
            (parent.metadata.id, first.metadata.id, second.metadata.id);
        parent.metadata.steps = vec![
            group_totals_test_step(
                "plan",
                Some(group_totals_at(0)),
                Some(group_totals_at(120)),
                StepStatus::Completed,
            ),
            group_totals_test_step(
                "integrate",
                Some(group_totals_at(720)),
                Some(group_totals_at(900)),
                StepStatus::Completed,
            ),
        ];
        first.metadata.status = TaskStatus::Completed;
        first.metadata.steps = vec![group_totals_test_step(
            "implement",
            Some(group_totals_at(120)),
            Some(group_totals_at(420)),
            StepStatus::Completed,
        )];
        second.metadata.status = TaskStatus::Completed;
        second.metadata.steps = vec![group_totals_test_step(
            "implement",
            Some(group_totals_at(420)),
            Some(group_totals_at(720)),
            StepStatus::Completed,
        )];
        app.recent_tasks = vec![parent, first, second];
        group_totals_set_projection(&mut app, parent_id, 0.50);
        group_totals_set_projection(&mut app, first_id, 0.50);
        group_totals_set_projection(&mut app, second_id, 0.60);

        // Per-task rows keep individual timers and costs, even though
        // the card totals above them are cumulative.
        let details = app
            .dashboard_subtask_details(TaskCardSelection::Recent(parent_id), group_totals_at(9999))
            .expect("subtask details");
        assert_eq!(details.rows[0].cost, "$0.50");
        assert_eq!(details.rows[0].elapsed, "5m00s");
        assert_eq!(details.rows[1].cost, "$0.60");
        assert_eq!(details.rows[1].elapsed, "5m00s");
        assert!(details.rows[2].title.starts_with("Parent · "));
        assert_eq!(details.rows[2].cost, "$0.50");

        // A standalone card keeps its own elapsed time and cost.
        let mut solo = dashboard_test_task(&root, "solo", TaskStatus::Running);
        let solo_id = solo.metadata.id;
        solo.metadata.steps = vec![group_totals_test_step(
            "implement",
            Some(group_totals_at(0)),
            None,
            StepStatus::Running,
        )];
        app.recent_tasks.push(solo);
        group_totals_set_projection(&mut app, solo_id, 0.30);
        let indexes = DashboardTaskIndexes::new(&app);
        let solo = app
            .recent_tasks
            .iter()
            .find(|run| run.metadata.id == solo_id)
            .unwrap();
        let metadata =
            app.dashboard_task_aggregate_metadata(solo, group_totals_at(60), None, &indexes);
        assert_eq!(metadata.parts[0].text, "1m00s");
        assert_eq!(metadata.parts[1].text, "$0.30");
    }

    fn group_totals_completed_app(root: &Utf8Path) -> (TuiApp, Uuid) {
        use crate::artifacts::StepStatus;
        let mut app = TuiApp::new(root.to_path_buf()).unwrap();
        app.onboarding = None;
        let (mut parent, mut first, mut second) =
            group_totals_test_group(root, TaskStatus::Completed, false);
        let (parent_id, first_id, second_id) =
            (parent.metadata.id, first.metadata.id, second.metadata.id);
        parent.metadata.steps = vec![
            group_totals_test_step(
                "plan",
                Some(group_totals_at(0)),
                Some(group_totals_at(120)),
                StepStatus::Completed,
            ),
            group_totals_test_step(
                "integrate",
                Some(group_totals_at(720)),
                Some(group_totals_at(900)),
                StepStatus::Completed,
            ),
        ];
        first.metadata.status = TaskStatus::Completed;
        first.metadata.steps = vec![group_totals_test_step(
            "implement",
            Some(group_totals_at(120)),
            Some(group_totals_at(420)),
            StepStatus::Completed,
        )];
        second.metadata.status = TaskStatus::Completed;
        second.metadata.steps = vec![group_totals_test_step(
            "implement",
            Some(group_totals_at(420)),
            Some(group_totals_at(720)),
            StepStatus::Completed,
        )];
        app.recent_tasks = vec![parent, first, second];
        group_totals_set_projection(&mut app, parent_id, 0.50);
        group_totals_set_projection(&mut app, first_id, 0.50);
        group_totals_set_projection(&mut app, second_id, 0.60);
        (app, parent_id)
    }

    #[test]
    fn group_totals_render_cold_and_warm_without_filesystem_access() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let (mut app, _parent_id) = group_totals_completed_app(&root);
        app.open_core_tab(MainView::Dashboard);
        let guard = crate::tui::guarded_fs::forbid_io();
        let cold = render_dashboard_test_buffer(&mut app, 140, 40);
        let warm = render_dashboard_test_buffer(&mut app, 140, 40);
        drop(guard);
        assert_eq!(cold, warm);
        let text = dashboard_buffer_text(&cold);
        assert!(text.contains("15m00s"), "{text}");
        assert!(text.contains("$1.60"), "{text}");
    }

    fn run_tests_step(id: &str) -> Step {
        Step::tool::<RunTestsResult>(
            id,
            ToolSpec::RunTests { commands: vec![] },
            vec![],
            StepMode::ReadOnly,
        )
        .unwrap()
    }

    #[test]
    fn dashboard_and_archived_cards_show_lowercase_tests() {
        use crate::artifacts::StepTaskMetadata;

        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let mut app = TuiApp::new(root.clone()).unwrap();
        app.onboarding = None;
        app.dashboard_max_age_hours = 1;
        app.dashboard_max_age_hours_config = Some(1);
        let step = run_tests_step("tests");
        let mut recent = dashboard_test_task(&root, "Recent", TaskStatus::Completed);
        recent.metadata.steps.push(StepTaskMetadata::pending(&step));
        let mut archived = dashboard_test_task(&root, "Archived", TaskStatus::Completed);
        archived.metadata.updated_at = OffsetDateTime::now_utc() - time::Duration::hours(2);
        archived
            .metadata
            .set_test_graph(WorkflowGraph::new(vec![step]).unwrap());
        app.recent_tasks = vec![recent, archived];

        for view in [MainView::Dashboard, MainView::ArchivedTasks] {
            app.open_core_tab(view);
            let text = dashboard_buffer_text(&render_dashboard_test_buffer(&mut app, 120, 40));
            assert!(text.split_whitespace().any(|s| s == "tests"), "{text}");
        }
        assert_eq!(step_display_name("tests"), "Tests");
    }

    #[test]
    fn dashboard_card_labels_share_action_row_in_dashboard_and_archived() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let mut app = TuiApp::new(root.clone()).unwrap();
        app.onboarding = None;
        app.dashboard_max_age_hours = 1;
        app.dashboard_max_age_hours_config = Some(1);
        app.label_definitions = vec![ConfiguredLabel::new("review", Color::Yellow)];
        let steps = ["plan", "implement", "tests", "review", "git"];
        let mut recent = plan_review_test_run(&root, &steps);
        recent.metadata.labels = vec!["Review".to_owned(), "unknown".to_owned()];
        let recent_id = recent.metadata.id;
        let mut archived = plan_review_test_run(&root, &steps);
        archived.metadata.labels = vec!["Review".to_owned(), "unknown".to_owned()];
        archived.metadata.updated_at = OffsetDateTime::now_utc() - time::Duration::hours(2);
        let archived_id = archived.metadata.id;
        app.recent_tasks = vec![recent, archived];

        for (view, task_id) in [
            (MainView::Dashboard, recent_id),
            (MainView::ArchivedTasks, archived_id),
        ] {
            let card = match view {
                MainView::Dashboard => app
                    .dashboard_cards()
                    .into_iter()
                    .find(|card| card.task_id == Some(task_id))
                    .expect("dashboard card"),
                _ => app
                    .archived_task_cards()
                    .into_iter()
                    .find(|card| card.task_id == Some(task_id))
                    .expect("archived card"),
            };
            let mut unlabeled = card.clone();
            unlabeled.labels.clear();
            let mode = app.icon_mode;
            assert_eq!(
                dashboard_card_content_width(&card, mode),
                dashboard_card_content_width(&unlabeled, mode),
                "{view:?}"
            );
            assert_eq!(
                dashboard_card_outer_width(&card, 200, mode),
                dashboard_card_outer_width(&unlabeled, 200, mode),
                "{view:?}"
            );
            assert_eq!(
                dashboard_card_outer_height(&card, 80, mode),
                dashboard_card_outer_height(&unlabeled, 80, mode),
                "{view:?}"
            );
            assert_eq!(dashboard_card_static_lines(), 4);
            assert_eq!(dashboard_card_action_line_index(), 3);

            app.open_core_tab(view);
            let buffer = render_dashboard_test_buffer(&mut app, 140, 40);
            let card_area = dashboard_card_hit_area(&app, card.selection);
            let action_y = card_area.y + 4;
            let row = dashboard_buffer_row_text(&buffer, action_y, card_area.x, card_area.width);
            assert!(row.contains(" Review  unknown"), "{view:?}: {row}");
            assert!(!row.contains('#'), "{view:?}: {row}");
            assert!(!row.contains("labels "), "{view:?}: {row}");
            let status_row =
                dashboard_buffer_row_text(&buffer, card_area.y + 3, card_area.x, card_area.width);
            assert!(!status_row.contains("Review"), "{view:?}: {status_row}");

            let review_byte = row.find("Review").unwrap();
            let review_col = row[..review_byte].chars().count();
            assert_eq!(review_col, 4, "{view:?}: {row}");
            let review_x = card_area.x + review_col as u16;
            for pill_x in [review_x - 1, review_x, review_x + 5, review_x + 6] {
                let pill_cell = &buffer[(pill_x, action_y)];
                assert_eq!(pill_cell.bg, Color::Yellow, "{view:?} x={pill_x}");
                assert_eq!(pill_cell.fg, app.palette.text, "{view:?} x={pill_x}");
                assert!(
                    pill_cell.modifier.contains(Modifier::BOLD),
                    "{view:?} x={pill_x}"
                );
            }
            let separator_cell = &buffer[(review_x + 7, action_y)];
            assert_eq!(separator_cell.bg, Color::Reset, "{view:?}");
            assert_eq!(separator_cell.symbol(), " ", "{view:?}");
            let unknown_byte = row.find("unknown").unwrap();
            let unknown_col = row[..unknown_byte].chars().count();
            let unknown_x = card_area.x + unknown_col as u16;
            assert_eq!(
                buffer[(unknown_x, action_y)].fg,
                app.palette.muted,
                "{view:?}"
            );
            assert_eq!(buffer[(unknown_x, action_y)].bg, Color::Reset, "{view:?}");

            let first_action_x = app
                .layout
                .main_content_hits
                .iter()
                .filter_map(|hit| match hit.kind {
                    MainContentHitKind::DashboardAction { action, .. }
                        if !matches!(action, DashboardCardAction::Favorite(_))
                            && hit.area.y == action_y
                            && hit.area.x >= card_area.x
                            && hit.area.x < card_area.right() =>
                    {
                        Some(hit.area.x)
                    }
                    _ => None,
                })
                .min()
                .expect("action hit");
            let gap = (first_action_x - card_area.x) as usize - (unknown_col + "unknown".len());
            assert!(gap >= 2, "{view:?}: gap {gap} in {row}");
        }
    }

    #[test]
    fn dashboard_action_hits_align_with_labels_on_action_row() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let mut app = TuiApp::new(root.clone()).unwrap();
        app.onboarding = None;
        app.icon_mode = IconMode::Ascii;
        app.label_definitions = vec![ConfiguredLabel::new("review", Color::Yellow)];
        let mut run = plan_review_test_run(&root, &["plan", "implement", "tests", "review", "git"]);
        run.metadata.labels = vec!["Review".to_owned(), "unknown".to_owned()];
        let run_id = run.metadata.id;
        app.recent_tasks = vec![run];
        let card = app
            .dashboard_cards()
            .into_iter()
            .find(|card| card.task_id == Some(run_id))
            .expect("dashboard card");

        app.open_core_tab(MainView::Dashboard);
        let buffer = render_dashboard_test_buffer(&mut app, 140, 40);
        let card_area = dashboard_card_hit_area(&app, card.selection);
        let action_y = card_area.y + 4;
        let action_hits = app
            .layout
            .main_content_hits
            .iter()
            .filter_map(|hit| match hit.kind {
                MainContentHitKind::DashboardAction { action, .. }
                    if !matches!(action, DashboardCardAction::Favorite(_))
                        && hit.area.y == action_y
                        && hit.area.x >= card_area.x
                        && hit.area.x < card_area.right() =>
                {
                    Some((hit.area, action))
                }
                _ => None,
            })
            .collect::<Vec<_>>();
        assert!(!action_hits.is_empty());
        for (area, action) in &action_hits {
            let text: String = (area.x..area.right())
                .map(|x| buffer[(x, area.y)].symbol().to_string())
                .collect();
            assert_eq!(text, dashboard_action_segment(*action, app.icon_mode));
        }

        let step_ys = app
            .layout
            .main_content_hits
            .iter()
            .filter_map(|hit| match hit.kind {
                MainContentHitKind::DashboardStepOutput { selection, .. }
                    if selection == card.selection =>
                {
                    Some(hit.area.y)
                }
                _ => None,
            })
            .collect::<Vec<_>>();
        assert!(!step_ys.is_empty());
        assert_eq!(*step_ys.iter().min().unwrap(), card_area.y + 5);

        let row = dashboard_buffer_row_text(&buffer, action_y, card_area.x, card_area.width);
        let review_byte = row.find("Review").unwrap();
        let review_x = card_area.x + row[..review_byte].chars().count() as u16;
        for pill_x in [review_x - 1, review_x, review_x + 6] {
            assert!(
                action_hits
                    .iter()
                    .all(|(area, _)| !(pill_x >= area.x && pill_x < area.right())),
                "label pill cell at {pill_x} must not be an action hit"
            );
            assert!(
                app.layout
                    .main_content_hits
                    .iter()
                    .any(|hit| matches!(hit.kind, MainContentHitKind::DashboardCard(sel) if sel == card.selection)
                        && pill_x >= hit.area.x
                        && pill_x < hit.area.right()
                        && action_y >= hit.area.y
                        && action_y < hit.area.bottom()),
                "label pill cell at {pill_x} falls through to the card hit"
            );
        }
    }

    #[test]
    fn dashboard_action_row_label_spans_respect_budget_edges() {
        let palette = ThemePalette::default();
        let definitions = vec![
            ConfiguredLabel::new("review", Color::Yellow),
            ConfiguredLabel::new("界x", Color::Yellow),
            ConfiguredLabel::new("plain", Color::Reset),
        ];
        let joined = |spans: &[Span<'static>]| {
            spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect::<String>()
        };
        let labels = vec!["Review".to_owned(), "unknown".to_owned()];
        let no_colors = BTreeMap::new();
        assert_eq!(
            joined(&dashboard_action_row_label_spans(
                &labels,
                &definitions,
                &no_colors,
                16,
                palette
            )),
            " Review  unknown"
        );
        for budget in 10..=15 {
            let truncated = dashboard_action_row_label_spans(
                &labels,
                &definitions,
                &no_colors,
                budget,
                palette,
            );
            assert_eq!(joined(&truncated), " Review  …", "budget {budget}");
            assert_eq!(truncated[0].content.as_ref(), " Review ");
            assert_eq!(truncated[0].style.bg, Some(Color::Yellow));
            assert_eq!(truncated[0].style.fg, Some(palette.text));
            assert!(truncated[0].style.add_modifier.contains(Modifier::BOLD));
            assert_eq!(truncated[1].content.as_ref(), " ");
            assert_eq!(truncated[1].style.bg, None);
            assert_eq!(truncated[2].style, palette.muted_style());
            assert_eq!(truncated[2].style.bg, None);
        }
        let tight = dashboard_action_row_label_spans(&labels, &definitions, &no_colors, 9, palette);
        assert_eq!(joined(&tight), " Review …");
        assert_eq!(tight[0].content.as_ref(), " Review ");
        assert_eq!(tight.last().unwrap().style, palette.muted_style());

        let truncated =
            dashboard_action_row_label_spans(&labels, &definitions, &no_colors, 8, palette);
        assert_eq!(joined(&truncated), " Review…");
        assert_eq!(truncated[0].content.as_ref(), " Review");
        assert_eq!(truncated[0].style.bg, Some(Color::Yellow));
        assert_eq!(truncated[0].style.fg, Some(palette.text));
        assert!(truncated[0].style.add_modifier.contains(Modifier::BOLD));
        assert_eq!(truncated[1].content.as_ref(), "…");
        assert_eq!(truncated[1].style, palette.muted_style());
        assert_eq!(truncated[1].style.bg, None);

        assert_eq!(
            joined(&dashboard_action_row_label_spans(
                &labels,
                &definitions,
                &no_colors,
                3,
                palette
            )),
            " R…"
        );
        assert!(
            dashboard_action_row_label_spans(&labels, &definitions, &no_colors, 2, palette)
                .is_empty(),
            "padded budget 2 must hide labels, never emit a lone colored space"
        );

        let padded_wide = vec!["界x".to_owned()];
        assert_eq!(
            joined(&dashboard_action_row_label_spans(
                &padded_wide,
                &definitions,
                &no_colors,
                4,
                palette
            )),
            " 界…"
        );
        assert!(
            dashboard_action_row_label_spans(&padded_wide, &definitions, &no_colors, 3, palette)
                .is_empty()
        );

        let reset_labels = vec!["plain".to_owned()];
        let reset_full =
            dashboard_action_row_label_spans(&reset_labels, &definitions, &no_colors, 5, palette);
        assert_eq!(joined(&reset_full), "plain");
        assert_eq!(reset_full[0].style.fg, Some(palette.text));
        assert_eq!(reset_full[0].style.bg, None);
        assert!(reset_full[0].style.add_modifier.contains(Modifier::BOLD));
        let reset_truncated =
            dashboard_action_row_label_spans(&reset_labels, &definitions, &no_colors, 4, palette);
        assert_eq!(joined(&reset_truncated), "pla…");
        assert_eq!(reset_truncated[0].content.as_ref(), "pla");
        assert_eq!(reset_truncated[0].style.fg, Some(palette.text));
        assert_eq!(reset_truncated[0].style.bg, None);
        assert!(
            reset_truncated[0]
                .style
                .add_modifier
                .contains(Modifier::BOLD)
        );
        assert_eq!(reset_truncated[1].style, palette.muted_style());

        let one = vec!["a".to_owned()];
        assert_eq!(
            joined(&dashboard_action_row_label_spans(
                &one,
                &definitions,
                &no_colors,
                1,
                palette
            )),
            "a"
        );
        let two = vec!["ab".to_owned()];
        assert!(
            dashboard_action_row_label_spans(&two, &definitions, &no_colors, 0, palette).is_empty()
        );
        assert!(
            dashboard_action_row_label_spans(&two, &definitions, &no_colors, 1, palette).is_empty()
        );
        // Unpadded muted wide label: no configured definition matches here
        // because definitions now include 界x as padded; use a fresh
        // unconfigured wide label instead.
        let muted_wide = vec!["界yy".to_owned()];
        assert!(
            dashboard_action_row_label_spans(&muted_wide, &definitions, &no_colors, 2, palette)
                .is_empty()
        );
        assert_eq!(
            joined(&dashboard_action_row_label_spans(
                &muted_wide,
                &definitions,
                &no_colors,
                3,
                palette
            )),
            "界…"
        );
        let wide_only = vec!["界".to_owned()];
        assert_eq!(
            joined(&dashboard_action_row_label_spans(
                &wide_only,
                &definitions,
                &no_colors,
                2,
                palette
            )),
            "界"
        );
        assert!(
            dashboard_action_row_label_spans(&[], &definitions, &no_colors, 10, palette).is_empty()
        );

        let muted_labels = vec!["unknownlong".to_owned()];
        let muted =
            dashboard_action_row_label_spans(&muted_labels, &definitions, &no_colors, 5, palette);
        assert_eq!(joined(&muted), "unkn…");
        assert_eq!(muted[0].style.fg, Some(palette.muted));
        assert_eq!(muted[0].style.bg, None);
        assert_eq!(muted[1].style, palette.muted_style());
    }

    #[test]
    fn dashboard_action_line_renders_labels_for_favorite_only_and_narrow_cards() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let mut app = TuiApp::new(root.clone()).unwrap();
        app.onboarding = None;
        app.icon_mode = IconMode::Ascii;
        app.label_definitions = vec![ConfiguredLabel::new("review", Color::Yellow)];
        let mut run = plan_review_test_run(&root, &["plan", "implement", "tests", "review", "git"]);
        run.metadata.labels = vec!["Review".to_owned(), "unknown".to_owned()];
        app.recent_tasks = vec![run];
        let mut card = app
            .dashboard_cards()
            .into_iter()
            .next()
            .expect("dashboard card");
        let joined = |line: &Line<'static>| {
            line.spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect::<String>()
        };

        card.actions = vec![DashboardCardAction::Favorite(false)];
        let segments = dashboard_action_segments(&card.actions, app.icon_mode, 40);
        assert!(segments.is_empty());
        let line = app.dashboard_action_line(&card, 40, &segments);
        assert_eq!(joined(&line), "   Review  unknown");

        card.actions = vec![
            DashboardCardAction::Favorite(false),
            DashboardCardAction::Cleanup,
        ];
        let segments = dashboard_action_segments(&card.actions, app.icon_mode, 24);
        let first_x = segments[0].x_offset;
        let line = app.dashboard_action_line(&card, 24, &segments);
        let text = joined(&line);
        let segment_text = dashboard_action_segment(DashboardCardAction::Cleanup, app.icon_mode);
        assert!(text.ends_with(&segment_text), "{text}");
        assert!(text.contains(" Review "), "{text}");
        assert!(text.contains(" …"), "{text}");
        assert!(text.contains('…'), "{text}");
        let prefix = &text[..text.len() - segment_text.len()];
        assert_eq!(display_width(prefix), first_x, "{text}");
        assert_eq!(display_width(&text), 24, "{text}");
    }

    #[test]
    fn dashboard_labeled_cards_repaint_without_filesystem_access() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let mut app = TuiApp::new(root.clone()).unwrap();
        app.onboarding = None;
        app.label_definitions = vec![ConfiguredLabel::new("review", Color::Yellow)];
        let mut run = plan_review_test_run(&root, &["plan", "implement", "tests", "review", "git"]);
        run.metadata.labels = vec!["Review".to_owned(), "unknown".to_owned()];
        app.recent_tasks = vec![run];
        app.open_core_tab(MainView::Dashboard);
        let guard = crate::tui::guarded_fs::forbid_io();
        let cold = render_dashboard_test_buffer(&mut app, 140, 40);
        let warm = render_dashboard_test_buffer(&mut app, 140, 40);
        drop(guard);
        assert_eq!(cold, warm);
        let text = dashboard_buffer_text(&cold);
        assert!(text.contains(" Review  unknown"), "{text}");
        assert!(!text.contains("#Review"), "{text}");
        assert!(!text.contains("labels "), "{text}");
    }

    fn tracker_source_with_label_colors(
        colors: BTreeMap<String, String>,
    ) -> crate::connectors::TrackerItemSource {
        crate::connectors::TrackerItemSource {
            connector_id: Some("github".to_owned()),
            provider: crate::connectors::TrackerProvider::GitHub,
            remote_id: "1".to_owned(),
            remote_key: "1".to_owned(),
            url: "https://github.com/owner/repo/issues/1".to_owned(),
            original_labels: Vec::new(),
            labels: Vec::new(),
            label_colors: colors,
            remote_status: None,
            remote_assignees: Vec::new(),
            locally_created: false,
        }
    }

    #[test]
    fn dashboard_and_archived_cards_render_captured_label_colors() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let mut app = TuiApp::new(root.clone()).unwrap();
        app.onboarding = None;
        app.label_definitions = vec![
            ConfiguredLabel::new("bug", Color::Yellow),
            ConfiguredLabel::new("plain", Color::Reset),
        ];
        let colors = BTreeMap::from([
            ("bug".to_owned(), "#ededed".to_owned()),
            ("plain".to_owned(), "#0075ca".to_owned()),
            ("help-wanted".to_owned(), "#a2eeef".to_owned()),
        ]);
        let steps = ["plan", "implement", "tests", "review", "git"];
        let mut recent = plan_review_test_run(&root, &steps);
        recent.metadata.labels = vec![
            "bug".to_owned(),
            "plain".to_owned(),
            "help-wanted".to_owned(),
            "unknown".to_owned(),
        ];
        recent.metadata.tracker_source = Some(tracker_source_with_label_colors(colors.clone()));
        let recent_id = recent.metadata.id;
        let mut archived = plan_review_test_run(&root, &steps);
        archived.metadata.labels = recent.metadata.labels.clone();
        archived.metadata.tracker_source = Some(tracker_source_with_label_colors(colors.clone()));
        archived.metadata.updated_at = OffsetDateTime::now_utc() - time::Duration::hours(2);
        let archived_id = archived.metadata.id;
        app.recent_tasks = vec![recent, archived];
        app.open_core_tab(MainView::Dashboard);
        let guard = crate::tui::guarded_fs::forbid_io();
        let cold = render_dashboard_test_buffer(&mut app, 140, 40);
        let warm = render_dashboard_test_buffer(&mut app, 140, 40);
        app.open_core_tab(MainView::ArchivedTasks);
        let archived_buf = render_dashboard_test_buffer(&mut app, 140, 40);
        drop(guard);
        assert_eq!(cold, warm);

        for buf in [&cold, &archived_buf] {
            let has_configured_bug_cell = (0..buf.area.height).any(|y| {
                (0..buf.area.width).any(|x| {
                    let cell = &buf[(x, y)];
                    cell.bg == Color::Yellow
                        && cell.fg == app.palette.text
                        && cell.modifier.contains(Modifier::BOLD)
                })
            });
            assert!(
                has_configured_bug_cell,
                "configured bug label must render with Yellow bg and palette.text fg"
            );
            let has_captured_fallback_cell = (0..buf.area.height).any(|y| {
                (0..buf.area.width).any(|x| {
                    let cell = &buf[(x, y)];
                    cell.bg == Color::Rgb(162, 238, 239)
                        && cell.fg == contrasting_rgb_foreground(162, 238, 239)
                        && cell.modifier.contains(Modifier::BOLD)
                })
            });
            assert!(
                has_captured_fallback_cell,
                "unconfigured help-wanted label must fall back to captured RGB bg"
            );
            let has_overridden_ededed = (0..buf.area.height)
                .any(|y| (0..buf.area.width).any(|x| buf[(x, y)].bg == Color::Rgb(237, 237, 237)));
            assert!(
                !has_overridden_ededed,
                "captured #ededed must not override configured bug definition"
            );
            let has_overridden_reset = (0..buf.area.height)
                .any(|y| (0..buf.area.width).any(|x| buf[(x, y)].bg == Color::Rgb(0, 117, 202)));
            assert!(
                !has_overridden_reset,
                "captured #0075ca must not override explicit reset definition"
            );
        }

        for (card, labeled) in [
            (
                app.dashboard_cards()
                    .into_iter()
                    .find(|card| card.task_id == Some(recent_id))
                    .expect("dashboard card"),
                true,
            ),
            (
                app.archived_task_cards()
                    .into_iter()
                    .find(|card| card.task_id == Some(archived_id))
                    .expect("archived card"),
                true,
            ),
        ] {
            assert!(labeled);
            assert_eq!(card.label_colors, colors);
            let segments = dashboard_action_segments(&card.actions, app.icon_mode, 80);
            let line = app.dashboard_action_line(&card, 80, &segments);
            let spans = &line.spans;
            let bug = spans
                .iter()
                .find(|span| span.content.as_ref() == " bug ")
                .expect("bug span");
            assert_eq!(bug.style.bg, Some(Color::Yellow));
            assert_eq!(bug.style.fg, Some(app.palette.text));
            assert!(bug.style.add_modifier.contains(Modifier::BOLD));
            let plain = spans
                .iter()
                .find(|span| span.content.as_ref() == "plain")
                .expect("plain span");
            assert_eq!(plain.style.bg, None);
            assert_eq!(plain.style.fg, Some(app.palette.text));
            assert!(plain.style.add_modifier.contains(Modifier::BOLD));
            let help = spans
                .iter()
                .find(|span| span.content.as_ref() == " help-wanted ")
                .expect("help-wanted span");
            assert_eq!(help.style.bg, Some(Color::Rgb(162, 238, 239)));
            assert_eq!(
                help.style.fg,
                Some(contrasting_rgb_foreground(162, 238, 239))
            );
            assert_eq!(help.style.fg, Some(Color::Rgb(0, 0, 0)));
            assert!(help.style.add_modifier.contains(Modifier::BOLD));
            let unknown = spans
                .iter()
                .find(|span| span.content.as_ref() == "unknown")
                .expect("unknown span");
            assert_eq!(unknown.style.bg, None);
            assert_eq!(unknown.style.fg, Some(app.palette.muted));
            assert!(!unknown.style.add_modifier.contains(Modifier::BOLD));
            for span in spans.iter().filter(|span| span.content.as_ref() == " ") {
                assert_eq!(span.style.bg, None);
            }
        }
        assert_eq!(dashboard_card_static_lines(), 4);
        assert_eq!(dashboard_card_action_line_index(), 3);

        let started = Instant::now();
        let before = app.dashboard_runtime_signature(started);
        app.recent_tasks[0]
            .metadata
            .tracker_source
            .as_mut()
            .unwrap()
            .label_colors
            .insert("bug".to_owned(), "#000000".to_owned());
        assert_ne!(app.dashboard_runtime_signature(started), before);
    }

    #[test]
    fn dashboard_label_truncation_ellipsis_never_inherits_label_background() {
        let palette = ThemePalette::default();
        let definitions: Vec<ConfiguredLabel<Color>> = Vec::new();
        let colors = BTreeMap::from([
            ("bug".to_owned(), "#0075ca".to_owned()),
            ("help-wanted".to_owned(), "#a2eeef".to_owned()),
        ]);
        let joined = |spans: &[Span<'static>]| {
            spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect::<String>()
        };
        let labels = vec!["help-wanted".to_owned()];
        let truncated =
            dashboard_action_row_label_spans(&labels, &definitions, &colors, 7, palette);
        assert_eq!(joined(&truncated), " help-…");
        assert_eq!(truncated[0].content.as_ref(), " help-");
        assert_eq!(truncated[0].style.bg, Some(Color::Rgb(162, 238, 239)));
        assert_eq!(
            truncated[0].style.fg,
            Some(contrasting_rgb_foreground(162, 238, 239))
        );
        assert!(truncated[0].style.add_modifier.contains(Modifier::BOLD));
        let ellipsis = truncated.last().unwrap();
        assert_eq!(ellipsis.content.as_ref(), "…");
        assert_eq!(ellipsis.style, palette.muted_style());
        assert_eq!(ellipsis.style.bg, None);

        let two_labels = vec!["bug".to_owned(), "help-wanted".to_owned()];
        for budget in [5, 6, 7] {
            let truncated = dashboard_action_row_label_spans(
                &two_labels,
                &definitions,
                &colors,
                budget,
                palette,
            );
            let ellipsis = truncated.last().expect("ellipsis span");
            assert_eq!(ellipsis.content.as_ref(), "…", "budget {budget}");
            assert_eq!(ellipsis.style, palette.muted_style(), "budget {budget}");
            assert_eq!(ellipsis.style.bg, None, "budget {budget}");
        }
        assert_eq!(
            joined(&dashboard_action_row_label_spans(
                &two_labels,
                &definitions,
                &colors,
                7,
                palette
            )),
            " bug  …"
        );
        assert_eq!(
            joined(&dashboard_action_row_label_spans(
                &two_labels,
                &definitions,
                &colors,
                6,
                palette
            )),
            " bug …"
        );
        let budget5 =
            dashboard_action_row_label_spans(&two_labels, &definitions, &colors, 5, palette);
        assert_eq!(joined(&budget5), " bug…");
        assert_eq!(budget5[0].content.as_ref(), " bug");
        assert_eq!(budget5[0].style.bg, Some(Color::Rgb(0, 117, 202)));
        assert!(
            dashboard_action_row_label_spans(&two_labels, &definitions, &colors, 2, palette)
                .is_empty()
        );
    }

    #[test]
    fn subtask_group_and_active_fallbacks_inherit_parent_label_colors() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let colors = BTreeMap::from([
            ("bug".to_owned(), "#ededed".to_owned()),
            ("triage".to_owned(), "#0075ca".to_owned()),
        ]);
        let (mut parent, mut child, _sibling) =
            group_totals_test_group(&root, TaskStatus::Running, false);
        parent.metadata.labels = vec!["bug".to_owned(), "triage".to_owned()];
        parent.metadata.tracker_source = Some(tracker_source_with_label_colors(colors.clone()));
        child.metadata.labels = vec!["bug".to_owned(), "triage".to_owned()];
        // Children inherit labels while tracker/github sources stay cleared.
        assert!(child.metadata.tracker_source.is_none());
        assert_eq!(task_label_colors_for_run(&child, Some(&parent)), colors);

        let mut app = TuiApp::new(root.clone()).unwrap();
        app.onboarding = None;
        let parent_id = parent.metadata.id;
        app.recent_tasks = vec![parent, child];
        let card = app
            .dashboard_cards()
            .into_iter()
            .find(|card| card.selection == TaskCardSelection::Recent(parent_id))
            .expect("subtask group card");
        assert_eq!(card.labels, vec!["bug".to_owned(), "triage".to_owned()]);
        assert_eq!(card.label_colors, colors);

        let segments = dashboard_action_segments(&card.actions, app.icon_mode, 80);
        let line = app.dashboard_action_line(&card, 80, &segments);
        let bug = line
            .spans
            .iter()
            .find(|span| span.content.as_ref() == " bug ")
            .expect("bug span");
        assert_eq!(bug.style.bg, Some(Color::Red));
        assert_eq!(bug.style.fg, Some(app.palette.text));
        let triage = line
            .spans
            .iter()
            .find(|span| span.content.as_ref() == " triage ")
            .expect("triage span");
        assert_eq!(triage.style.bg, Some(Color::Rgb(0, 117, 202)));
        assert_eq!(
            triage.style.fg,
            Some(contrasting_rgb_foreground(0, 117, 202))
        );
    }

    fn numbered_rework_test_task(
        root: &Utf8Path,
        title: &str,
        status: TaskStatus,
        updated_at: OffsetDateTime,
        rounds: u32,
    ) -> RecentTask {
        use crate::artifacts::{ReworkOrigin, ReworkTrigger, StepStatus};

        let template = dashboard_idle_test_step(StepStatus::Completed);
        let triggers = [
            ReworkTrigger::Tests,
            ReworkTrigger::Review,
            ReworkTrigger::Checkpoint,
            ReworkTrigger::DeliveryTests,
            ReworkTrigger::GitTests,
        ];
        let mut run = dashboard_test_task(root, title, status);
        run.metadata.updated_at = updated_at;
        run.metadata.steps = (1..=rounds)
            .map(|n| {
                let mut step = template.clone();
                step.id = format!("rework-{n}");
                step.retry_state.rework = Some(ReworkOrigin {
                    execution: n,
                    trigger: triggers[(n as usize - 1) % triggers.len()],
                });
                step
            })
            .collect();
        run
    }

    #[test]
    fn disabled_review_is_absent_before_execution_and_after_numbered_rework() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let mut run = plan_review_test_run(&root, &["plan", "implement", "tests", "review", "git"]);
        run.metadata.status = TaskStatus::Queued;
        let mut options = TaskOptions::default();
        options.review_minimum = ReviewMinimum::Disabled;
        run.metadata.runtime_options = Some(options);
        assert_eq!(
            dashboard_step_ids(&run),
            ["plan", "implement", "tests", "git"]
        );

        let (mut completed, _) = rework_around_refactor_test_run(
            &root,
            "Repairs",
            TaskStatus::Completed,
            OffsetDateTime::UNIX_EPOCH,
        );
        completed.metadata.runtime_options = run.metadata.runtime_options;
        let ids = dashboard_step_ids(&completed);
        assert_eq!(
            &ids[5..],
            ["rework-3", "rework-4", "rework-5", "tests", "git"]
        );
    }

    fn dashboard_step_ids(run: &RecentTask) -> Vec<String> {
        dashboard_step_selection(run)
            .into_iter()
            .map(|step| step.id)
            .collect()
    }

    fn plan_review_test_run(root: &Utf8Path, steps: &[&str]) -> RecentTask {
        use crate::artifacts::StepTaskMetadata;
        let mut run = dashboard_test_task(root, "plan", TaskStatus::Completed);
        run.metadata.workflow_id = "plan_implement_review".to_owned();
        let graph = crate::workflows::built_in_registry()
            .unwrap()
            .require("plan_implement_review")
            .unwrap()
            .graph(&crate::workflows::types::WorkflowInput {
                user_prompt: "plan".to_owned(),
                target: root.to_path_buf(),
                input: None,
                image_attachments: Vec::new(),
            })
            .unwrap();
        run.metadata.steps = graph
            .steps()
            .iter()
            .filter(|step| steps.contains(&step.id.as_str()))
            .map(StepTaskMetadata::pending)
            .collect();
        run.metadata.set_test_graph(graph);
        run
    }

    #[test]
    fn plan_implement_cards_follow_saved_optional_schedule() {
        use crate::artifacts::{StepStatus, StepTaskMetadata};
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let required = ["plan", "implement", "tests", "review", "git"];
        let mut run = plan_review_test_run(&root, &required);
        assert_eq!(run.metadata.graph.as_ref().unwrap().steps().len(), 7);
        run.metadata.status = TaskStatus::Queued;
        assert_eq!(dashboard_step_ids(&run), required);
        run.metadata.status = TaskStatus::WaitingForUser;
        let plan = run
            .metadata
            .record_step_execution_start("plan", 1, OffsetDateTime::UNIX_EPOCH);
        run.metadata.step_executions[0].interactive_import = true;
        use crate::artifacts::{Difficulty, PlanClassification};
        for classification in [
            None,
            Some(PlanClassification::Pending),
            Some(PlanClassification::Classified {
                difficulty: Difficulty::Low,
                reason: "Small change".into(),
            }),
            Some(PlanClassification::Skipped {
                warning: "Unavailable".into(),
            }),
        ] {
            run.metadata.step_executions[0].difficulty = classification;
            assert_eq!(dashboard_step_ids(&run), required);
        }
        let options = run.metadata.runtime_options.as_mut().unwrap();
        options.replan_minimum = crate::harness_config::RefactorMinimum::Disabled;
        options.refactor_minimum = crate::harness_config::RefactorMinimum::Disabled;
        assert_eq!(dashboard_step_ids(&run), required);

        for (extra, expected) in [
            (
                "replan",
                vec!["plan", "replan", "implement", "tests", "review", "git"],
            ),
            (
                "refactor",
                vec!["plan", "implement", "refactor", "tests", "review", "git"],
            ),
        ] {
            let mut run = run.clone();
            run.metadata.runtime_options = Some(TaskOptions::default());
            let mut pending = StepTaskMetadata::pending(
                run.metadata.graph.as_ref().unwrap().step(extra).unwrap(),
            );
            if extra == "refactor" {
                run.metadata
                    .runtime_options
                    .as_mut()
                    .unwrap()
                    .refactor_override = Some(true);
            } else {
                pending.retry_state.original_plan = Some(plan);
            }
            let position = if extra == "replan" { 1 } else { 2 };
            run.metadata.steps.insert(position, pending);
            for status in [
                StepStatus::Pending,
                StepStatus::Running,
                StepStatus::WaitingForUser,
                StepStatus::Blocked,
                StepStatus::Failed,
                StepStatus::Completed,
            ] {
                run.metadata.steps[position].status = status;
                assert_eq!(dashboard_step_ids(&run), expected);
                let summaries = dashboard_step_summaries_for_task_with_projection(&run, None, None);
                assert_eq!(summaries[position].state.step_status, status);
            }
            run.metadata.steps[position].status = StepStatus::Skipped;
            assert_eq!(dashboard_step_ids(&run), required);
            run.metadata.steps[position].attempts = 1;
            assert_eq!(dashboard_step_ids(&run), expected);
            run.metadata.steps[position].attempts = 0;
            run.metadata
                .record_step_execution_start(extra, 1, OffsetDateTime::UNIX_EPOCH);
            let summaries = dashboard_step_summaries_for_task_with_projection(&run, None, None);
            assert_eq!(dashboard_step_ids(&run), expected);
            assert_eq!(summaries[position].symbol(IconMode::Ascii), "-");
            run.metadata.steps[position].attempts = 1;
            run.metadata.steps[position].status = StepStatus::Pending;
            let retry = dashboard_step_summaries_for_task_with_projection(&run, None, None);
            assert_eq!(retry[position].symbol(IconMode::Ascii), "R");
        }

        let mut run = plan_review_test_run(&root, &required);
        let graph = run.metadata.graph.clone().unwrap();
        let replan = StepTaskMetadata::pending(graph.step("replan").unwrap());
        let refactor = StepTaskMetadata::pending(graph.step("refactor").unwrap());
        run.metadata.steps.insert(1, replan);
        run.metadata.steps.insert(3, refactor);
        assert_eq!(
            dashboard_step_ids(&run),
            vec![
                "plan",
                "replan",
                "implement",
                "refactor",
                "tests",
                "review",
                "git"
            ]
        );
    }

    #[test]
    fn plan_implement_optional_filter_is_scoped_and_preserves_graphless_order() {
        use crate::artifacts::StepStatus;

        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let mut run = plan_review_test_run(
            &root,
            &["plan", "implement", "refactor", "tests", "review", "git"],
        );
        run.metadata.step_mut("review").unwrap().status = StepStatus::Skipped;
        run.metadata.step_mut("refactor").unwrap().status = StepStatus::Skipped;
        run.metadata
            .runtime_options
            .as_mut()
            .unwrap()
            .refactor_override = Some(false);
        assert_eq!(
            dashboard_step_ids(&run),
            ["plan", "implement", "tests", "review", "git"]
        );
        run.metadata.workflow_id = "other".into();
        assert_eq!(
            dashboard_step_ids(&run),
            run.metadata.graph.as_ref().unwrap().topological_order()
        );
        run.metadata.workflow_id = crate::workflows::PLAN_IMPLEMENT_REVIEW_WORKFLOW_ID.into();
        run.metadata.graph = None;
        run.metadata.steps.swap(0, 1);
        run.metadata
            .record_step_execution_start("replan", 1, OffsetDateTime::UNIX_EPOCH);
        assert_eq!(
            dashboard_step_ids(&run),
            ["implement", "plan", "replan", "tests", "review", "git"]
        );
        run.metadata.steps.retain(|s| s.id != "refactor");
        run.metadata
            .record_step_execution_start("refactor", 1, OffsetDateTime::UNIX_EPOCH);
        assert_eq!(
            dashboard_step_ids(&run),
            ["implement", "plan", "replan", "tests", "review", "git"]
        );
    }

    #[test]
    fn dashboard_live_cost_filter_is_scoped_to_plan_implement_review() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let mut app = TuiApp::new(root.clone()).unwrap();
        let mut run = plan_review_test_run(&root, &["plan", "implement", "tests", "review", "git"]);
        let id = run.metadata.id;
        let projection = app.dashboard_task_projections.entry(id).or_default();
        for (step, usd) in [("plan", 1.0), ("refactor", 2.0)] {
            let cost = &mut projection.steps.entry(step.to_owned()).or_default().cost;
            cost.priceable_attempts = 1;
            cost.known_usd = usd;
        }
        projection.steps.entry("implement".into()).or_default();
        app.live_step_costs
            .entry(id)
            .or_default()
            .insert("implement".into(), UsageCostResult::default());
        assert_eq!(app.dashboard_task_cost_summary(&run).text(), "$1.00+");
        run.metadata.workflow_id = "other".into();
        assert_eq!(app.dashboard_task_cost_summary(&run).text(), "$3.00+");
    }

    #[test]
    fn plan_implement_historical_replan_uses_muted_symbols_and_cumulative_timing() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let mut run = plan_review_test_run(&root, &["plan", "implement", "tests", "review", "git"]);
        run.metadata.status = TaskStatus::Completed;
        let now = OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(100);
        run.metadata.updated_at = now;
        let first = run.metadata.record_step_execution_start(
            "replan",
            1,
            now - time::Duration::seconds(20),
        );
        run.metadata
            .complete_step_execution(first, now - time::Duration::seconds(15));
        let second = run.metadata.record_step_execution_start(
            "replan",
            2,
            now - time::Duration::seconds(12),
        );
        run.metadata
            .complete_step_execution(second, now - time::Duration::seconds(5));
        let summaries = dashboard_step_summaries_for_task_with_projection(&run, None, None);
        assert_eq!(
            summaries
                .iter()
                .map(|summary| summary.label.as_str())
                .collect::<Vec<_>>(),
            ["plan", "replan", "implement", "tests", "review", "git"]
        );
        assert!(summaries[1].historical_replan());
        assert_eq!(summaries[1].timer.as_deref(), Some("12s"));
        let palette = ThemePalette::default_theme();
        for (mode, icon) in [
            (IconMode::Ascii, "H"),
            (IconMode::Unicode, "↶"),
            (IconMode::Nerd, "↶"),
        ] {
            let tokens = dashboard_step_tokens(&summaries, mode, palette);
            assert_eq!(tokens[1].symbol, icon);
            assert_eq!(tokens[1].label, "replan");
            assert_eq!(tokens[1].style, palette.muted_style());
            assert_eq!(tokens[1].timer.as_deref(), Some("12s"));
        }
        let missing = run.metadata.record_step_execution_start("replan", 3, now);
        run.metadata.updated_at = now + time::Duration::days(5);
        let summaries = dashboard_step_summaries_for_task_with_projection(&run, None, None);
        assert_eq!(summaries[1].timer.as_deref(), Some("12s+"));
        run.metadata
            .step_executions
            .retain(|execution| execution.sequence == missing);
        let unknown = dashboard_step_summaries_for_task_with_projection(&run, None, None);
        assert_eq!(unknown[1].timer, None);
        run.metadata.complete_step_execution(missing, now);
        let zero = dashboard_step_summaries_for_task_with_projection(&run, None, None);
        assert_eq!(zero[1].timer.as_deref(), Some("0s"));
    }

    #[test]
    fn plan_implement_rescheduled_replan_combines_history_by_original_plan() {
        use crate::artifacts::StepTaskMetadata;
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let mut run = plan_review_test_run(&root, &["plan", "implement", "tests", "review", "git"]);
        run.metadata.status = TaskStatus::Stopped;
        let now = OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(100);
        run.metadata.updated_at = now;
        let old_one = run.metadata.record_step_execution_start(
            "replan",
            1,
            now - time::Duration::seconds(20),
        );
        run.metadata
            .complete_step_execution(old_one, now - time::Duration::seconds(15));
        let old_two = run.metadata.record_step_execution_start(
            "replan",
            2,
            now - time::Duration::seconds(18),
        );
        run.metadata
            .complete_step_execution(old_two, now - time::Duration::seconds(11));
        let boundary =
            run.metadata
                .record_step_execution_start("plan", 2, now - time::Duration::seconds(10));
        let mut pending =
            StepTaskMetadata::pending(run.metadata.graph.as_ref().unwrap().step("replan").unwrap());
        pending.attempts = 2;
        pending.retry_state.original_plan = Some(boundary);
        run.metadata.steps.insert(1, pending);
        let rescheduled = dashboard_step_summaries_for_task_with_projection(&run, None, None);
        assert_eq!(rescheduled[1].timer.as_deref(), Some("12s"));
        assert_eq!(rescheduled[1].symbol(IconMode::Ascii), "R");
        run.metadata.steps[1].accumulated_elapsed_ms = 3_000;
        let retry =
            run.metadata
                .record_step_execution_start("replan", 3, now - time::Duration::seconds(3));
        run.metadata.complete_step_execution(retry, now);
        run.metadata.steps[1].attempts = 3;
        let summaries = dashboard_step_summaries_for_task_with_projection(&run, None, None);
        assert_eq!(summaries[1].label, "replan");
        assert!(!summaries[1].historical_replan());
        assert_eq!(summaries[1].timer.as_deref(), Some("15s"));
        assert_eq!(summaries[1].cost.as_deref(), Some("$--"));
        run.metadata.steps[1].retry_state.original_plan = None;
        let summaries = dashboard_step_summaries_for_task_with_projection(&run, None, None);
        assert_eq!(summaries[1].timer.as_deref(), Some("3s"));
    }

    #[test]
    fn dashboard_step_tokens_for_graph_without_saved_steps_use_card_labels() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let mut run = dashboard_test_task(&root, "Tests", TaskStatus::Running);
        let palette = ThemePalette::default_theme();
        for (id, expected) in [
            ("tests", "tests"),
            ("plan", "plan"),
            ("rework-1", "rework"),
            ("rework-12", "rework"),
        ] {
            run.metadata
                .set_test_graph(WorkflowGraph::new(vec![run_tests_step(id)]).unwrap());
            let tokens = dashboard_step_tokens(
                &dashboard_step_summaries_for_task_with_projection(&run, None, None),
                IconMode::Ascii,
                palette,
            );
            assert_eq!(tokens[0].label, expected);
        }
    }

    #[test]
    fn tests_card_keeps_running_status_and_suppresses_idle_during_run_tests() {
        use crate::artifacts::{StepStatus, StepTaskMetadata};

        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let mut run = dashboard_test_task(&root, "Tests", TaskStatus::Running);
        let step = run_tests_step("tests");
        let mut state = StepTaskMetadata::pending(&step);
        state.status = StepStatus::Running;
        state.attempts = 1;
        state.started_at = Some(OffsetDateTime::UNIX_EPOCH);
        run.metadata
            .set_test_graph(WorkflowGraph::new(vec![step]).unwrap());
        run.metadata.steps.push(state);
        run.metadata
            .record_step_execution_start("tests", 1, OffsetDateTime::UNIX_EPOCH);

        let now = OffsetDateTime::UNIX_EPOCH + time::Duration::minutes(4);
        let active = dashboard_idle_test_active(Some(OffsetDateTime::UNIX_EPOCH));
        assert_eq!(
            dashboard_active_task_idle_metadata(&active, &run, now),
            None
        );

        let store = ArtifactStore::create(&root, &run.metadata).unwrap();
        let _runner = store.acquire_execution_lock().unwrap();
        let mut app = TuiApp::new(root).unwrap();
        app.onboarding = None;
        app.refresh_tasks();
        let buffer = render_dashboard_test_buffer(&mut app, 120, 40);
        let rendered = dashboard_buffer_text(&buffer);
        assert!(rendered.contains("RUNNING"), "{rendered}");
        assert!(!rendered.contains("Waiting for test slot"), "{rendered}");
        assert!(!rendered.contains("idle "), "{rendered}");
    }

    fn dashboard_idle_test_step(
        status: crate::artifacts::StepStatus,
    ) -> crate::artifacts::StepTaskMetadata {
        let step = run_tests_step("step");
        let mut state = crate::artifacts::StepTaskMetadata::pending(&step);
        state.status = status;
        state
    }

    fn dashboard_idle_test_run(status: TaskStatus) -> RecentTask {
        let mut metadata =
            TaskMetadata::new("idle", Utf8PathBuf::from("."), None, TaskKind::Workflow, 1);
        metadata.status = status;
        metadata.steps = vec![dashboard_idle_test_step(
            crate::artifacts::StepStatus::Running,
        )];
        RecentTask {
            metadata,
            task_dir: Utf8PathBuf::from("."),
        }
    }

    fn dashboard_idle_test_active(last_activity_at: Option<OffsetDateTime>) -> ActiveTask {
        let mut active = ActiveTask::queued(
            Uuid::new_v4(),
            Utf8PathBuf::from("."),
            "idle".to_owned(),
            None,
            None,
            HarnessTerminalSize::default(),
            false,
        );
        active.last_activity_at = last_activity_at;
        active
    }

    fn dashboard_idle_test_question() -> LiveUserQuestion {
        LiveUserQuestion {
            explain: None,
            step_id: "step".to_owned(),
            question: "Continue?".to_owned(),
            options: Vec::new(),
            kind: crate::harness_adapters::HarnessQuestionKind::Clarification,
            restored_indices: Vec::new(),
        }
    }

    #[test]
    fn dashboard_active_task_idle_metadata_starts_after_threshold() {
        let start = OffsetDateTime::UNIX_EPOCH;
        let active = dashboard_idle_test_active(Some(start));
        let run = dashboard_idle_test_run(TaskStatus::Running);
        let idle = |seconds| {
            dashboard_active_task_idle_metadata(
                &active,
                &run,
                start + time::Duration::seconds(seconds),
            )
            .map(|part| (part.text, part.tone))
        };
        assert_eq!(idle(60), None);
        assert_eq!(
            idle(61),
            Some((
                "idle 1m01s".to_owned(),
                DashboardAggregateMetadataTone::Muted
            ))
        );
        assert_eq!(
            idle(180),
            Some((
                "idle 3m00s".to_owned(),
                DashboardAggregateMetadataTone::Warning
            ))
        );
        assert_eq!(
            idle(300),
            Some((
                "idle 5m00s".to_owned(),
                DashboardAggregateMetadataTone::Error
            ))
        );
    }

    #[test]
    fn dashboard_active_task_idle_metadata_hides_non_running_and_no_activity() {
        let now = OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(61);
        let active_without_activity = dashboard_idle_test_active(None);
        let running = dashboard_idle_test_run(TaskStatus::Running);
        let active_with_activity = dashboard_idle_test_active(Some(OffsetDateTime::UNIX_EPOCH));
        let completed = dashboard_idle_test_run(TaskStatus::Completed);

        assert_eq!(
            dashboard_active_task_idle_metadata(&active_without_activity, &running, now),
            None
        );
        assert_eq!(
            dashboard_active_task_idle_metadata(&active_with_activity, &completed, now),
            None
        );
        for status in [
            TaskStatus::WaitingForUser,
            TaskStatus::WaitingForDependencies,
            TaskStatus::Completed,
        ] {
            let run = dashboard_idle_test_run(status);
            assert_eq!(
                dashboard_active_task_idle_metadata(&active_with_activity, &run, now),
                None,
                "{status:?}"
            );
        }
        for step_status in [
            crate::artifacts::StepStatus::Completed,
            crate::artifacts::StepStatus::Pending,
        ] {
            let mut run = dashboard_idle_test_run(TaskStatus::Running);
            run.metadata.steps[0].status = step_status;
            assert_eq!(
                dashboard_active_task_idle_metadata(&active_with_activity, &run, now),
                None,
                "{step_status:?}"
            );
        }
    }

    #[test]
    fn dashboard_active_task_idle_metadata_hides_pending_and_queued_live_questions() {
        let now = OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(61);
        let run = dashboard_idle_test_run(TaskStatus::Running);
        let active = dashboard_idle_test_active(Some(OffsetDateTime::UNIX_EPOCH));
        assert!(
            dashboard_active_task_idle_metadata(&active, &run, now).is_some(),
            "running task with no prompt should show idle"
        );
        let mut pending_active = dashboard_idle_test_active(Some(OffsetDateTime::UNIX_EPOCH));
        pending_active.pending_live_question = Some(dashboard_idle_test_question());
        assert_eq!(
            dashboard_active_task_idle_metadata(&pending_active, &run, now),
            None
        );
        let mut queued_active = dashboard_idle_test_active(Some(OffsetDateTime::UNIX_EPOCH));
        queued_active
            .queued_live_questions
            .push_back(dashboard_idle_test_question());
        assert_eq!(
            dashboard_active_task_idle_metadata(&queued_active, &run, now),
            None
        );
    }

    #[test]
    fn dashboard_idle_metadata_tone_uses_warning_and_error_thresholds() {
        assert_eq!(
            dashboard_idle_metadata_tone(179),
            DashboardAggregateMetadataTone::Muted
        );
        assert_eq!(
            dashboard_idle_metadata_tone(180),
            DashboardAggregateMetadataTone::Warning
        );
        assert_eq!(
            dashboard_idle_metadata_tone(299),
            DashboardAggregateMetadataTone::Warning
        );
        assert_eq!(
            dashboard_idle_metadata_tone(300),
            DashboardAggregateMetadataTone::Error
        );
    }

    #[test]
    fn dashboard_rate_limit_preserves_warning_timer_and_status_at_each_width() {
        let temp = crate::test_support::TestTempDir::new().unwrap();
        let root = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
        let mut app = TuiApp::new(root.clone()).unwrap();
        let run = dashboard_test_task(&root, "plan", TaskStatus::Running);
        insert_dashboard_test_active(&mut app, &run, ActiveTaskPhase::Running);
        let id = short_task_id(run.metadata.id);
        app.recent_tasks.push(run);
        let mut card = app.dashboard_cards().remove(0);
        let palette = app.palette;
        let status = Style::default().fg(palette.accent);
        for (mode, icon) in [
            (IconMode::Unicode, "↻"),
            (IconMode::Nerd, ""),
            (IconMode::Ascii, "R"),
        ] {
            card.aggregate_metadata = dashboard_aggregate_metadata(
                "19m14s".into(),
                "$1.75".into(),
                Some(DashboardAggregateMetadataPart::rate_limit(mode, 64)),
                2,
            );
            card.actions.clear();
            card.steps.clear();
            let compact_width = dashboard_card_content_width(&card, mode);
            card.aggregate_metadata.compactions = 0;
            assert_eq!(
                compact_width,
                dashboard_card_content_width(&card, mode) + display_width("  ctx 2")
            );
            card.aggregate_metadata.compactions = 2;
            card.aggregate_metadata.context = Some(crate::agent_progress::Context {
                used: 95,
                capacity: Some(100),
            });
            card.aggregate_metadata.checklist = Some("2/5".into());
            let wide = dashboard_status_line(&card, 110, status, palette.muted_style(), palette);
            assert!(!wide.to_string().contains("ctx"));
            assert!(!wide.to_string().contains("List"));
            assert!(wide.to_string().contains("Compactions 2"));
            assert_eq!(compact_width, dashboard_card_content_width(&card, mode));
            let full = format!("{icon} Rate limited · 1m04s");
            let short = format!("{icon} 429 · 1m04s");
            for (left, indicator) in [
                (
                    format!("  {id}  19m14s  $1.75  {full}  Compactions 2"),
                    &full,
                ),
                (format!("  {id}  19m14s  $1.75  {full}  Cmp 2"), &full),
                (format!("  {id}  19m14s  $1.75  {full}"), &full),
                (format!("  {id}  19m14s  {full}"), &full),
                (format!("  {id}  {full}"), &full),
                (format!("  {id}  {short}"), &short),
                (format!("  {short}"), &short),
                (short.clone(), &short),
            ] {
                let expected = format!("{left}  RUNNING");
                let width = display_width(&expected) as u16;
                let line =
                    dashboard_status_line(&card, width, status, palette.muted_style(), palette);
                assert_eq!(line.to_string(), expected);
                for span in line.spans {
                    let color = if span.content == *indicator {
                        palette.warning
                    } else if span.content == "RUNNING" {
                        palette.accent
                    } else {
                        palette.muted
                    };
                    assert_eq!(span.style.fg, Some(color), "{}", span.content);
                }
            }
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn worker_startup_dashboard() {
        let temp = crate::test_support::TestTempDir::new().unwrap();
        let root = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
        let mut app = TuiApp::new(root.clone()).unwrap();
        app.onboarding = None;
        app.set_side_panel_visible(false);
        let mut run = dashboard_test_task(&root, "plan", TaskStatus::Queued);
        let mut retry_step = dashboard_idle_test_step(crate::artifacts::StepStatus::Completed);
        retry_step.attempts = 2;
        run.metadata.steps.push(retry_step);
        let key = insert_dashboard_test_active(&mut app, &run, ActiveTaskPhase::Queued);
        let event = TaskEvent::Started {
            task_id: run.metadata.id,
            task_dir: run.task_dir.clone(),
        };
        app.recent_tasks.push(run);
        let render =
            |app: &mut TuiApp| dashboard_buffer_text(&render_dashboard_test_buffer(app, 140, 40));
        {
            let _guard = crate::tui::guarded_fs::forbid_io();
            assert!(render(&mut app).contains("QUEUED"));
            assert!(render(&mut app).contains("QUEUED"));
            app.active_tasks.get_mut(&key).unwrap().live_answer_sender =
                Some(tokio::sync::mpsc::unbounded_channel().0);
            let card = app.dashboard_cards().remove(0);
            assert!(card.starting);
            assert_eq!(card.section, DashboardCardSection::Active);
            assert_eq!(card.status, "STARTING");
            assert_eq!(card.status_color, Some(app.palette.accent));
            assert!(!card.running);
            assert!(card.actions.contains(&DashboardCardAction::Abort));
            assert!(!card.actions.contains(&DashboardCardAction::Resume));
            assert!(!card.actions.contains(&DashboardCardAction::Cleanup));
            let blink = app.dashboard_card_border_style(
                card.queue_presentation,
                Some(&app.recent_tasks[0]),
                false,
                card.starting,
                card.running,
                true,
            );
            let dim = app.dashboard_card_border_style(
                card.queue_presentation,
                Some(&app.recent_tasks[0]),
                false,
                card.starting,
                card.running,
                false,
            );
            assert_eq!(blink, app.palette.focus_border_style());
            assert_eq!(dim, app.palette.border_style());
            for _ in 0..2 {
                let text = render(&mut app);
                assert!(text.contains("STARTING"), "{text}");
                assert!(!text.contains("idle "));
            }
        }
        app.runtime_tx = Some(tokio::sync::mpsc::unbounded_channel().0);
        app.handle_task_event(key, event);
        let card = app.dashboard_cards().remove(0);
        assert_eq!(card.section, DashboardCardSection::Active);
        assert_eq!(card.status, "STARTING");
        assert_eq!(card.status_color, Some(app.palette.accent));
        assert!(!card.running);
        app.recent_tasks[0].metadata.status = TaskStatus::Running;
        assert!(app.dashboard_cards()[0].running);
    }

    #[test]
    fn dashboard_rate_limit_ticks_in_memory_and_suppresses_idle_until_recovery() {
        let temp = crate::test_support::TestTempDir::new().unwrap();
        let root = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
        let mut app = TuiApp::new(root.clone()).unwrap();
        app.onboarding = None;
        app.set_side_panel_visible(false);
        let mut run = dashboard_test_task(&root, "plan", TaskStatus::Running);
        run.metadata.steps = vec![dashboard_idle_test_step(
            crate::artifacts::StepStatus::Running,
        )];
        let key = insert_dashboard_test_active(&mut app, &run, ActiveTaskPhase::Running);
        app.recent_tasks.push(run);
        let start = Instant::now();
        let active = app.active_tasks.get_mut(&key).unwrap();
        active.last_activity_at = Some(OffsetDateTime::UNIX_EPOCH);
        active.rate_limit_started_at = Some(start);
        assert_eq!(
            app.dashboard_runtime_signature(start),
            app.dashboard_runtime_signature(start + Duration::from_millis(999))
        );
        assert_ne!(
            app.dashboard_runtime_signature(start),
            app.dashboard_runtime_signature(start + Duration::from_secs(1))
        );
        let render =
            |app: &mut TuiApp| dashboard_buffer_text(&render_dashboard_test_buffer(app, 140, 40));
        let first = render(&mut app);
        assert!(first.contains("Rate limited · 0s"), "{first}");
        assert!(!first.contains("idle "), "{first}");
        assert!(app.next_animation_redraw_at(start).is_some());

        // Advance the wait without a message or projection invalidation.
        app.active_tasks
            .get_mut(&key)
            .unwrap()
            .rate_limit_started_at = Some(Instant::now() - Duration::from_secs(364));
        let later = render(&mut app);
        assert!(later.contains("Rate limited · 6m04s"), "{later}");
        app.handle_task_event(
            key,
            TaskEvent::Harness(crate::harness_adapters::HarnessStreamEvent::RateLimit {
                step_id: "plan".into(),
                started_at: None,
            }),
        );
        let recovered = render(&mut app);
        assert!(!recovered.contains("Rate limited"), "{recovered}");
        assert!(!recovered.contains("idle "), "{recovered}");
        app.active_tasks.get_mut(&key).unwrap().last_activity_at =
            Some(OffsetDateTime::now_utc() - time::Duration::seconds(61));
        assert!(
            app.dashboard_cards()[0]
                .aggregate_metadata
                .text()
                .contains("idle 1m01s")
        );
    }

    #[test]
    fn numbered_rework_group_uses_only_visible_rounds_after_historical_replan() {
        use crate::artifacts::StepStatus;
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let mut run = plan_review_test_run(
            &root,
            &["plan", "implement", "refactor", "tests", "review", "git"],
        );
        let epoch = OffsetDateTime::UNIX_EPOCH;
        let sequence = run.metadata.record_step_execution_start("replan", 1, epoch);
        run.metadata
            .complete_step_execution(sequence, epoch + time::Duration::seconds(50));
        run.metadata.step_mut("refactor").unwrap().status = StepStatus::Skipped;
        let mut rounds =
            numbered_rework_test_task(&root, "rounds", TaskStatus::Completed, epoch, 6);
        let mut projection = DashboardTaskProjection::default();
        for (index, step) in rounds.metadata.steps.iter_mut().enumerate() {
            step.accumulated_elapsed_ms = (index as u64 + 1) * 1_000;
            let cost = &mut projection.steps.entry(step.id.clone()).or_default().cost;
            cost.known_usd = (index + 1) as f64;
            cost.priceable_attempts = 1;
        }
        rounds.metadata.steps[5].status = StepStatus::Failed;
        run.metadata.steps.splice(2..2, rounds.metadata.steps);
        let steps =
            dashboard_step_summaries_for_task_with_projection(&run, Some(&projection), None);
        assert!(!steps.iter().any(|step| step.label == "refactor"));
        let palette = ThemePalette::default_theme();
        for mode in [IconMode::Ascii, IconMode::Unicode, IconMode::Nerd] {
            let wide = dashboard_step_token_rows(&steps, 250, mode, palette);
            assert_eq!(wide[0][3].step_index, 3);
            assert_eq!(wide[0][3].timer.as_deref(), Some("1s"));
            assert_eq!(wide[0][8].timer.as_deref(), Some("6s"));
            let rows = dashboard_step_token_rows(&steps, 55, mode, palette);
            let group = rows
                .iter()
                .flatten()
                .find(|t| t.step_index == DASHBOARD_REWORK_GROUP)
                .unwrap();
            assert_eq!(group.label, "rework ×6");
            assert_eq!(group.timer.as_deref(), Some("21s"));
            assert_eq!(group.cost.as_deref(), Some("$21.00"));
            assert_eq!(group.style, wide[0][8].style);
            let arrow = dashboard_step_arrow(mode);
            let lines = dashboard_step_row_pair_lines(&rows, arrow, mode, palette);
            assert_eq!(
                dashboard_step_summary_line_count(&steps, 55, mode),
                lines.len()
            );
            let narrow = dashboard_step_token_rows(&steps, 32, mode, palette);
            assert_eq!(narrow.len(), 2);
            assert!(!narrow[1].last().unwrap().is_real_step());
            assert!(dashboard_step_tokens_width(&narrow[1], arrow, mode, true) <= 32);
        }
    }

    fn rework_round_step(
        round: u32,
        trigger: crate::artifacts::ReworkTrigger,
        execution: u32,
        status: crate::artifacts::StepStatus,
    ) -> crate::artifacts::StepTaskMetadata {
        let mut step = dashboard_idle_test_step(status);
        step.id = format!("rework-{round}");
        step.attempts = 1;
        step.retry_state.rework = Some(crate::artifacts::ReworkOrigin { trigger, execution });
        step
    }

    fn insert_reworks_after_implement(
        run: &mut RecentTask,
        reworks: impl IntoIterator<Item = crate::artifacts::StepTaskMetadata>,
    ) {
        let position = run
            .metadata
            .steps
            .iter()
            .position(|step| step.id == "implement")
            .expect("implement step")
            + 1;
        run.metadata.steps.splice(position..position, reworks);
    }

    fn rework_around_refactor_test_run(
        root: &Utf8Path,
        title: &str,
        status: TaskStatus,
        updated_at: OffsetDateTime,
    ) -> (RecentTask, DashboardTaskProjection) {
        use crate::artifacts::{ReworkTrigger, StepStatus};

        let mut run = plan_review_test_run(
            root,
            &["plan", "implement", "refactor", "tests", "review", "git"],
        );
        run.metadata.title = title.to_owned();
        let epoch = OffsetDateTime::UNIX_EPOCH;
        let _ = run.metadata.record_step_execution_start("plan", 1, epoch); // 1
        let _ = run
            .metadata
            .record_step_execution_start("implement", 1, epoch); // 2
        let _ = run.metadata.record_step_execution_start("tests", 1, epoch); // 3
        let _ = run
            .metadata
            .record_step_execution_start("refactor", 1, epoch); // 4
        let _ = run.metadata.record_step_execution_start("tests", 2, epoch); // 5
        let _ = run.metadata.record_step_execution_start("review", 1, epoch); // 6
        let _ = run.metadata.record_step_execution_start("git", 1, epoch); // 7
        for step in &mut run.metadata.steps {
            step.status = StepStatus::Completed;
            step.attempts = if step.id == "tests" { 2 } else { 1 };
        }
        let reworks = [
            rework_round_step(1, ReworkTrigger::Checkpoint, 2, StepStatus::Completed),
            rework_round_step(2, ReworkTrigger::DeliveryTests, 3, StepStatus::Completed),
            rework_round_step(3, ReworkTrigger::Tests, 5, StepStatus::Completed),
            rework_round_step(4, ReworkTrigger::Review, 6, StepStatus::Completed),
            rework_round_step(5, ReworkTrigger::GitTests, 7, StepStatus::Completed),
        ];
        let elapsed = [1_000, 2_000, 4_000, 5_000, 6_000];
        let mut projection = DashboardTaskProjection::default();
        for (index, (mut step, elapsed_ms)) in reworks.into_iter().zip(elapsed).enumerate() {
            step.accumulated_elapsed_ms = elapsed_ms;
            let cost = &mut projection.steps.entry(step.id.clone()).or_default().cost;
            cost.known_usd = (index + 1) as f64;
            cost.priceable_attempts = 1;
            run.metadata.steps.push(step);
        }
        let inserted = run.metadata.steps.split_off(run.metadata.steps.len() - 5);
        insert_reworks_after_implement(&mut run, inserted);
        run.metadata.status = status;
        run.metadata.updated_at = updated_at;
        (run, projection)
    }

    #[test]
    fn plan_implement_rework_order_follows_task_99b9fc1a_execution_sequence() {
        use crate::artifacts::{ReworkTrigger, StepStatus};

        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let mut run = plan_review_test_run(
            &root,
            &[
                "plan",
                "replan",
                "implement",
                "refactor",
                "tests",
                "review",
                "git",
            ],
        );
        run.metadata.status = TaskStatus::Running;
        let epoch = OffsetDateTime::UNIX_EPOCH;
        let _ = run.metadata.record_step_execution_start("plan", 1, epoch); // 1
        let _ = run.metadata.record_step_execution_start("replan", 1, epoch); // 2
        let _ = run
            .metadata
            .record_step_execution_start("implement", 1, epoch); // 3
        let _ = run
            .metadata
            .record_step_execution_start("refactor", 1, epoch); // 4
        let _ = run.metadata.record_step_execution_start("tests", 1, epoch); // 5
        let _ = run
            .metadata
            .record_step_execution_start("rework-1", 1, epoch); // 6
        let _ = run.metadata.record_step_execution_start("tests", 2, epoch); // 7
        let _ = run.metadata.record_step_execution_start("review", 1, epoch); // 8
        let _ = run
            .metadata
            .record_step_execution_start("rework-2", 1, epoch); // 9
        for step in &mut run.metadata.steps {
            step.status = StepStatus::Completed;
            step.attempts = 1;
        }
        let tests = run.metadata.step_mut("tests").unwrap();
        tests.status = StepStatus::Pending;
        tests.attempts = 2;
        let reworks = [
            rework_round_step(1, ReworkTrigger::Tests, 5, StepStatus::Completed),
            rework_round_step(2, ReworkTrigger::Review, 8, StepStatus::Running),
        ];
        insert_reworks_after_implement(&mut run, reworks);
        assert_eq!(
            dashboard_step_ids(&run),
            [
                "plan",
                "replan",
                "implement",
                "refactor",
                "rework-1",
                "rework-2",
                "tests",
                "review",
                "git"
            ]
        );
        let summaries = dashboard_step_summaries_for_task_with_projection(&run, None, None);
        let tests = summaries
            .iter()
            .filter(|summary| {
                summary
                    .selection
                    .as_ref()
                    .is_some_and(|selection| selection.id == "tests")
            })
            .collect::<Vec<_>>();
        assert_eq!(tests.len(), 1);
        assert_eq!(tests[0].state.attempts, 2);
        assert_eq!(tests[0].label, "tests");
    }

    #[test]
    fn plan_implement_rework_order_uses_all_five_triggers_around_refactor() {
        use crate::artifacts::{ReworkTrigger, StepStatus};

        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let mut run = plan_review_test_run(
            &root,
            &["plan", "implement", "refactor", "tests", "review", "git"],
        );
        let epoch = OffsetDateTime::UNIX_EPOCH;
        let _ = run.metadata.record_step_execution_start("plan", 1, epoch); // 1
        let _ = run
            .metadata
            .record_step_execution_start("implement", 1, epoch); // 2
        let _ = run.metadata.record_step_execution_start("git", 1, epoch); // 3
        let _ = run.metadata.record_step_execution_start("tests", 1, epoch); // 4
        let _ = run
            .metadata
            .record_step_execution_start("refactor", 1, epoch); // 5
        let _ = run.metadata.record_step_execution_start("tests", 2, epoch); // 6
        let _ = run.metadata.record_step_execution_start("review", 1, epoch); // 7
        let _ = run.metadata.record_step_execution_start("tests", 3, epoch); // 8
        let reworks = [
            rework_round_step(1, ReworkTrigger::Checkpoint, 2, StepStatus::Completed),
            rework_round_step(2, ReworkTrigger::GitTests, 3, StepStatus::Completed),
            rework_round_step(3, ReworkTrigger::Tests, 6, StepStatus::Completed),
            rework_round_step(4, ReworkTrigger::Review, 7, StepStatus::Completed),
            rework_round_step(5, ReworkTrigger::DeliveryTests, 8, StepStatus::Completed),
        ];
        insert_reworks_after_implement(&mut run, reworks);
        let expected = [
            "plan",
            "implement",
            "rework-1",
            "rework-2",
            "refactor",
            "rework-3",
            "rework-4",
            "rework-5",
            "tests",
            "review",
            "git",
        ];
        assert_eq!(dashboard_step_ids(&run), expected);
        let summaries = dashboard_step_summaries_for_task_with_projection(&run, None, None);
        let triggers = summaries
            .iter()
            .filter_map(|summary| summary.rework.map(|round| round.trigger))
            .collect::<Vec<_>>();
        assert_eq!(
            triggers,
            [
                ReworkTrigger::Checkpoint,
                ReworkTrigger::GitTests,
                ReworkTrigger::Tests,
                ReworkTrigger::Review,
                ReworkTrigger::DeliveryTests,
            ]
        );
    }

    #[test]
    fn plan_implement_pending_rework_uses_latest_refactor_execution() {
        use crate::artifacts::{ReworkTrigger, StepStatus};

        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let mut run = plan_review_test_run(
            &root,
            &["plan", "implement", "refactor", "tests", "review", "git"],
        );
        let epoch = OffsetDateTime::UNIX_EPOCH;
        let _ = run.metadata.record_step_execution_start("plan", 1, epoch); // 1
        let _ = run
            .metadata
            .record_step_execution_start("implement", 1, epoch); // 2
        let _ = run
            .metadata
            .record_step_execution_start("refactor", 1, epoch); // 3
        let _ = run.metadata.record_step_execution_start("tests", 1, epoch); // 4
        let _ = run
            .metadata
            .record_step_execution_start("refactor", 2, epoch); // 5 latest
        let _ = run.metadata.record_step_execution_start("review", 1, epoch); // 6
        let reworks = [
            rework_round_step(1, ReworkTrigger::Tests, 4, StepStatus::Pending),
            rework_round_step(2, ReworkTrigger::Review, 6, StepStatus::Pending),
        ];
        insert_reworks_after_implement(&mut run, reworks);
        for step in &mut run.metadata.steps {
            if step.id.starts_with("rework-") {
                step.attempts = 0;
            }
        }
        assert_eq!(
            dashboard_step_ids(&run),
            [
                "plan",
                "implement",
                "rework-1",
                "refactor",
                "rework-2",
                "tests",
                "review",
                "git"
            ]
        );
        let summaries = dashboard_step_summaries_for_task_with_projection(&run, None, None);
        let pending = summaries
            .iter()
            .filter(|summary| summary.label == "rework")
            .collect::<Vec<_>>();
        assert_eq!(pending.len(), 2);
        assert!(
            pending
                .iter()
                .all(|summary| summary.state.step_status == StepStatus::Pending
                    && summary.state.attempts == 0)
        );
    }

    #[test]
    fn plan_implement_rework_keeps_order_without_recorded_refactor() {
        use crate::artifacts::{ReworkTrigger, StepStatus};

        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let epoch = OffsetDateTime::UNIX_EPOCH;
        let reworks = || {
            [
                rework_round_step(1, ReworkTrigger::Review, 2, StepStatus::Completed),
                rework_round_step(2, ReworkTrigger::Tests, 3, StepStatus::Completed),
            ]
        };

        let mut visible_without_execution = plan_review_test_run(
            &root,
            &["plan", "implement", "refactor", "tests", "review", "git"],
        );
        insert_reworks_after_implement(&mut visible_without_execution, reworks());
        assert_eq!(
            dashboard_step_ids(&visible_without_execution),
            [
                "plan",
                "implement",
                "rework-1",
                "rework-2",
                "refactor",
                "tests",
                "review",
                "git"
            ]
        );

        let mut absent =
            plan_review_test_run(&root, &["plan", "implement", "tests", "review", "git"]);
        let _ = absent
            .metadata
            .record_step_execution_start("refactor", 1, epoch);
        insert_reworks_after_implement(&mut absent, reworks());
        assert_eq!(
            dashboard_step_ids(&absent),
            [
                "plan",
                "implement",
                "rework-1",
                "rework-2",
                "tests",
                "review",
                "git"
            ]
        );

        let mut hidden = plan_review_test_run(
            &root,
            &["plan", "implement", "refactor", "tests", "review", "git"],
        );
        hidden.metadata.step_mut("refactor").unwrap().status = StepStatus::Skipped;
        insert_reworks_after_implement(&mut hidden, reworks());
        assert_eq!(
            dashboard_step_ids(&hidden),
            [
                "plan",
                "implement",
                "rework-1",
                "rework-2",
                "tests",
                "review",
                "git"
            ]
        );
    }

    #[test]
    fn plan_implement_rework_order_keeps_historical_replan_after_plan() {
        use crate::artifacts::{ReworkTrigger, StepStatus};

        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let mut run = plan_review_test_run(
            &root,
            &["plan", "implement", "refactor", "tests", "review", "git"],
        );
        let epoch = OffsetDateTime::UNIX_EPOCH;
        let _ = run.metadata.record_step_execution_start("replan", 1, epoch); // 1
        let _ = run.metadata.record_step_execution_start("plan", 1, epoch); // 2
        let _ = run
            .metadata
            .record_step_execution_start("implement", 1, epoch); // 3
        let _ = run.metadata.record_step_execution_start("tests", 1, epoch); // 4
        let _ = run
            .metadata
            .record_step_execution_start("refactor", 1, epoch); // 5
        let _ = run.metadata.record_step_execution_start("review", 1, epoch); // 6
        let reworks = [
            rework_round_step(1, ReworkTrigger::Review, 4, StepStatus::Completed),
            rework_round_step(2, ReworkTrigger::Review, 6, StepStatus::Completed),
        ];
        insert_reworks_after_implement(&mut run, reworks);
        assert_eq!(
            dashboard_step_ids(&run),
            [
                "plan",
                "replan",
                "implement",
                "rework-1",
                "refactor",
                "rework-2",
                "tests",
                "review",
                "git"
            ]
        );
        let summaries = dashboard_step_summaries_for_task_with_projection(&run, None, None);
        assert!(summaries[1].historical_replan());
        assert_eq!(summaries[1].label, "replan");
    }

    #[test]
    fn numbered_rework_groups_collapse_independently_on_each_refactor_side() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let epoch = OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(100);
        let (mut run, projection) = rework_around_refactor_test_run(
            &root,
            "Execution order task",
            TaskStatus::Completed,
            epoch,
        );
        run.metadata.step_mut("rework-1").unwrap().status = crate::artifacts::StepStatus::Failed;
        run.metadata.step_mut("rework-5").unwrap().status = crate::artifacts::StepStatus::Failed;
        assert_eq!(
            dashboard_step_ids(&run),
            [
                "plan",
                "implement",
                "rework-1",
                "rework-2",
                "refactor",
                "rework-3",
                "rework-4",
                "rework-5",
                "tests",
                "review",
                "git"
            ]
        );
        let steps =
            dashboard_step_summaries_for_task_with_projection(&run, Some(&projection), None);
        let palette = ThemePalette::default_theme();
        for mode in [IconMode::Ascii, IconMode::Unicode] {
            let wide = dashboard_step_token_rows(&steps, 300, mode, palette);
            assert_eq!(wide.len(), 1);
            let wide = &wide[0];
            assert_eq!(wide.len(), 11);
            assert_eq!(wide[3].timer.as_deref(), Some("2s"));
            assert_eq!(wide[7].timer.as_deref(), Some("6s"));
            let rows = dashboard_step_token_rows(&steps, 52, mode, palette);
            let tokens = rows.iter().flatten().collect::<Vec<_>>();
            let before = tokens
                .iter()
                .find(|token| token.rework_group == Some(2..4))
                .expect("before group");
            let after = tokens
                .iter()
                .find(|token| token.rework_group == Some(5..8))
                .expect("after group");
            assert_eq!(before.label, "rework ×2");
            assert_eq!(before.timer.as_deref(), Some("3s"));
            assert_eq!(before.cost.as_deref(), Some("$3.00"));
            assert_eq!(before.symbol, wide[3].symbol);
            assert_eq!(before.style, wide[3].style);
            assert_eq!(after.label, "rework ×3");
            assert_eq!(after.timer.as_deref(), Some("15s"));
            assert_eq!(after.cost.as_deref(), Some("$12.00"));
            assert_eq!(after.symbol, wide[7].symbol);
            assert_eq!(after.style, wide[7].style);
            assert_ne!(before.style, after.style);
            assert_ne!(before.step_index, after.step_index);
            assert_eq!(
                dashboard_rework_group_range_target(before.step_index),
                Some(2..4)
            );
            assert_eq!(
                dashboard_rework_group_range_target(after.step_index),
                Some(5..8)
            );
            assert_eq!(
                dashboard_step_summary_line_count(&steps, 52, mode),
                dashboard_step_row_pair_lines(&rows, dashboard_step_arrow(mode), mode, palette)
                    .len()
            );
        }
    }

    #[test]
    fn numbered_rework_dashboard_overflow_is_disk_free() {
        use crate::artifacts::ReworkTrigger;

        let mut run = dashboard_idle_test_run(TaskStatus::Completed);
        let template = run.metadata.steps[0].clone();
        let triggers = [
            ReworkTrigger::Review,
            ReworkTrigger::Tests,
            ReworkTrigger::Checkpoint,
            ReworkTrigger::DeliveryTests,
            ReworkTrigger::GitTests,
        ];
        run.metadata.steps = (1..=10)
            .map(|n| {
                let mut s = template.clone();
                s.id = format!("rework-{n}");
                s.retry_state.rework = Some(crate::artifacts::ReworkOrigin {
                    execution: n,
                    trigger: triggers[(n as usize - 1) % triggers.len()],
                });
                s
            })
            .collect();
        for id in ["rework-1", "rework-2"] {
            run.metadata
                .record_step_execution_start(id, 1, OffsetDateTime::now_utc());
        }
        run.metadata
            .record_step_execution_start("rework-2", 2, OffsetDateTime::now_utc());
        run.metadata.updated_at = OffsetDateTime::now_utc() - time::Duration::hours(1);
        run.metadata.steps[9].started_at =
            Some(run.metadata.updated_at - time::Duration::seconds(7));
        run.metadata.steps[9].completed_at = None;
        let _guard = crate::tui::guarded_fs::forbid_io();
        for status in [TaskStatus::Stopped, TaskStatus::WaitingForUser] {
            run.metadata.status = status;
            let summaries = dashboard_step_summaries_for_task_with_projection(&run, None, None);
            assert_eq!(summaries[9].timer.as_deref(), Some("7s"));
            assert!(summaries.iter().all(|summary| summary.label == "rework"));
            for mode in [IconMode::Ascii, IconMode::Unicode] {
                let palette = ThemePalette::default_theme();
                let rows = |width| dashboard_step_token_rows(&summaries, width, mode, palette);
                let history = crate::tui::model_execution::history_markdown(&run.metadata);
                assert!(history.contains("Rework #1"));
                assert!(history.contains("Rework #2 · attempt 2"));
                assert!(!history.contains("(execution "));
                assert!(!history.contains("Tests (execution 2)"));
                let grouped = rows(48);
                assert_eq!(grouped[0].len(), 1);
                assert_eq!(grouped[0][0].label, "rework ×10");
                assert_eq!(grouped[0][0].step_index, usize::MAX - 1);
                assert_eq!(grouped[0][0].timer.as_deref(), Some("7s"));
                let wide = rows(300);
                assert_eq!(wide.len(), 1);
                assert_eq!(wide[0].len(), 10);
                assert!(
                    wide[0]
                        .iter()
                        .enumerate()
                        .all(|(index, token)| token.step_index == index && token.label == "rework")
                );
                assert_eq!(wide[0][9].timer.as_deref(), Some("7s"));
                let fallback = dashboard_step_tokens(
                    &dashboard_step_summaries_for_task_with_projection(&run, None, None),
                    mode,
                    palette,
                );
                assert!(
                    fallback
                        .iter()
                        .enumerate()
                        .all(|(index, token)| token.step_index == index && token.label == "rework")
                );
            }
        }
    }

    #[test]
    fn dashboard_step_icons_follow_status_attempts_and_mode() {
        use crate::artifacts::StepStatus;

        for (run, step, attempts, mode, expected) in [
            (
                TaskStatus::Completed,
                StepStatus::Completed,
                1,
                IconMode::Ascii,
                "+",
            ),
            (
                TaskStatus::Running,
                StepStatus::Pending,
                1,
                IconMode::Ascii,
                "R",
            ),
            (
                TaskStatus::Running,
                StepStatus::Pending,
                0,
                IconMode::Unicode,
                "○",
            ),
            (
                TaskStatus::Running,
                StepStatus::WaitingForUser,
                1,
                IconMode::Unicode,
                "?",
            ),
            (
                TaskStatus::Failed,
                StepStatus::Failed,
                1,
                IconMode::Nerd,
                "",
            ),
            (
                TaskStatus::Completed,
                StepStatus::Skipped,
                0,
                IconMode::Unicode,
                "-",
            ),
        ] {
            assert_eq!(
                dashboard_step_icon_for_frame(run, step, attempts, mode, 0),
                expected,
                "{step:?}"
            );
        }
    }

    #[test]
    fn dashboard_running_step_icons_advance_by_frame() {
        use crate::artifacts::StepStatus;

        let ascii = (0..4)
            .map(|frame| {
                dashboard_step_icon_for_frame(
                    TaskStatus::Running,
                    StepStatus::Running,
                    1,
                    IconMode::Ascii,
                    frame,
                )
            })
            .collect::<Vec<_>>();
        let unicode = (0..4)
            .map(|frame| {
                dashboard_step_icon_for_frame(
                    TaskStatus::Running,
                    StepStatus::Running,
                    1,
                    IconMode::Unicode,
                    frame,
                )
            })
            .collect::<Vec<_>>();

        assert_eq!(ascii, vec!["-", "\\", "|", "/"]);
        assert_eq!(unicode, vec!["◐", "◓", "◑", "◒"]);
    }

    #[test]
    fn dashboard_stale_running_step_icon_uses_stable_frame() {
        use crate::artifacts::StepStatus;

        let stopped = (0..4)
            .map(|frame| {
                dashboard_step_icon_for_frame(
                    TaskStatus::Stopped,
                    StepStatus::Running,
                    1,
                    IconMode::Unicode,
                    frame,
                )
            })
            .collect::<Vec<_>>();
        let failed = (0..4)
            .map(|frame| {
                dashboard_step_icon_for_frame(
                    TaskStatus::Failed,
                    StepStatus::Running,
                    1,
                    IconMode::Ascii,
                    frame,
                )
            })
            .collect::<Vec<_>>();

        assert_eq!(stopped, vec!["◐", "◐", "◐", "◐"]);
        assert_eq!(failed, vec!["-", "-", "-", "-"]);
    }

    #[test]
    fn dashboard_active_card_running_uses_persisted_metadata_when_available() {
        let mut metadata =
            TaskMetadata::new("test", Utf8PathBuf::from("."), None, TaskKind::Workflow, 1);
        metadata.status = TaskStatus::Stopped;
        let stopped = RecentTask {
            metadata,
            task_dir: Utf8PathBuf::from("."),
        };

        assert!(!dashboard_active_card_running(None));
        assert!(!dashboard_active_card_running(Some(&stopped)));
    }

    #[test]
    fn dashboard_resumed_blocked_worktree_restore_stays_starting_without_io() {
        use crate::artifacts::{BlockedWorktreeRecovery, StepStatus};
        let temp = crate::test_support::TestTempDir::new().unwrap();
        let root = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
        let mut app = TuiApp::new(root.clone()).unwrap();
        app.onboarding = None;
        app.set_side_panel_visible(false);
        let mut run = dashboard_test_task(&root, "plan", TaskStatus::Blocked);
        let mut retry_step = dashboard_idle_test_step(StepStatus::Completed);
        retry_step.attempts = 2;
        run.metadata.steps.push(retry_step);
        run.metadata.worktree_recovery = Some(BlockedWorktreeRecovery {
            folder: root.join("recovery"),
            steps: vec!["implement".to_owned()],
            pending_release: None,
            release_step: None,
            restore_step: None,
            restore_in_progress: true,
        });
        let key = insert_dashboard_test_active(&mut app, &run, ActiveTaskPhase::Queued);
        app.active_tasks.get_mut(&key).unwrap().live_answer_sender =
            Some(tokio::sync::mpsc::unbounded_channel().0);
        app.recent_tasks.push(run.clone());
        app.selected_task_card = Some(TaskCardSelection::Active(key));
        let render =
            |app: &mut TuiApp| dashboard_buffer_text(&render_dashboard_test_buffer(app, 140, 40));

        {
            let _guard = crate::tui::guarded_fs::forbid_io();
            let cards = app.dashboard_cards();
            assert_eq!(cards.len(), 1);
            let card = cards
                .iter()
                .find(|card| card.selection == TaskCardSelection::Active(key))
                .expect("active card");
            assert_eq!(card.section, DashboardCardSection::Active);
            assert_eq!(card.status, "STARTING");
            assert_eq!(card.status_color, Some(app.palette.accent));
            assert!(card.starting);
            assert!(!card.running);
            assert!(card.actions.contains(&DashboardCardAction::Abort));
            assert!(!card.actions.contains(&DashboardCardAction::Resume));
            assert!(!card.actions.contains(&DashboardCardAction::Cleanup));
            let blink = app.dashboard_card_border_style(
                card.queue_presentation,
                Some(&run),
                false,
                card.starting,
                card.running,
                true,
            );
            let dim = app.dashboard_card_border_style(
                card.queue_presentation,
                Some(&run),
                false,
                card.starting,
                card.running,
                false,
            );
            assert_eq!(blink, app.palette.focus_border_style());
            assert_eq!(dim, app.palette.border_style());
            assert_ne!(blink, Style::default().fg(app.palette.error));
            assert_eq!(
                app.cleanup_task_id_for_selection(TaskCardSelection::Active(key)),
                None
            );
            assert_eq!(
                app.dashboard_resume_task_id_for_selection(TaskCardSelection::Active(key)),
                None
            );

            let cold = render(&mut app);
            assert!(cold.contains("STARTING"), "{cold}");
            assert!(!cold.contains("BLOCKED"), "{cold}");
            assert_eq!(cold, render(&mut app), "warm render matches cold");
        }

        let now = Instant::now();
        let restoring_signature = app.dashboard_runtime_signature(now);
        app.recent_tasks[0]
            .metadata
            .worktree_recovery
            .as_mut()
            .unwrap()
            .restore_in_progress = false;
        assert_ne!(
            restoring_signature,
            app.dashboard_runtime_signature(now),
            "restore state participates in the runtime signature"
        );
        app.dashboard_frame_cache.clear();
        let card = app
            .dashboard_cards()
            .into_iter()
            .find(|card| card.selection == TaskCardSelection::Active(key))
            .expect("active card while capturing");
        assert!(!card.starting);
        assert_eq!(card.section, DashboardCardSection::Queued);
        assert!(card.status.contains("BLOCKED"), "{}", card.status);
        assert!(!card.actions.contains(&DashboardCardAction::Abort));
        assert!(card.actions.contains(&DashboardCardAction::Cleanup));
        let border = app.dashboard_card_border_style(
            card.queue_presentation,
            Some(&app.recent_tasks[0]),
            false,
            card.starting,
            card.running,
            true,
        );
        assert_eq!(border, Style::default().fg(app.palette.error));
    }

    #[test]
    fn dashboard_restoring_subtask_stays_folded_and_shows_starting_details() {
        use crate::artifacts::BlockedWorktreeRecovery;
        let temp = crate::test_support::TestTempDir::new().unwrap();
        let root = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
        let mut app = TuiApp::new(root.clone()).unwrap();
        app.onboarding = None;
        app.set_side_panel_visible(false);
        let (mut parent, mut first, mut second) =
            group_totals_test_group(&root, TaskStatus::Running, false);
        parent.metadata.status = TaskStatus::Running;
        first.metadata.status = TaskStatus::Running;
        second.metadata.status = TaskStatus::Blocked;
        second.metadata.worktree_recovery = Some(BlockedWorktreeRecovery {
            folder: root.join("recovery"),
            steps: vec!["implement".to_owned()],
            pending_release: None,
            release_step: None,
            restore_step: None,
            restore_in_progress: true,
        });
        let parent_id = parent.metadata.id;
        let second_id = second.metadata.id;
        let second_run = second.clone();
        app.recent_tasks = vec![parent, first, second];
        let key = insert_dashboard_test_active(&mut app, &second_run, ActiveTaskPhase::Queued);
        app.active_tasks.get_mut(&key).unwrap().live_answer_sender =
            Some(tokio::sync::mpsc::unbounded_channel().0);

        {
            let _guard = crate::tui::guarded_fs::forbid_io();
            let cards = app.dashboard_cards();
            assert_eq!(cards.len(), 1, "only the folded parent card is shown");
            assert_eq!(cards[0].selection, TaskCardSelection::Recent(parent_id));
            let details = app
                .dashboard_subtask_details(
                    TaskCardSelection::Recent(parent_id),
                    OffsetDateTime::now_utc(),
                )
                .expect("subtask details");
            let row = details.row(second_id).expect("restoring child row");
            assert_eq!(row.status, "Starting");
            assert_eq!(row.status_color, Some(app.palette.accent));
        }

        let parent_index = app
            .recent_tasks
            .iter()
            .position(|run| run.metadata.id == parent_id)
            .expect("parent task");
        let mut parent_run = app.recent_tasks[parent_index].clone();
        parent_run.metadata.status = TaskStatus::Blocked;
        parent_run.metadata.worktree_recovery = Some(BlockedWorktreeRecovery {
            folder: root.join("recovery"),
            steps: vec!["implement".to_owned()],
            pending_release: None,
            release_step: None,
            restore_step: None,
            restore_in_progress: true,
        });
        app.recent_tasks[parent_index].metadata = parent_run.metadata.clone();
        let parent_key =
            insert_dashboard_test_active(&mut app, &parent_run, ActiveTaskPhase::Queued);
        app.active_tasks
            .get_mut(&parent_key)
            .unwrap()
            .live_answer_sender = Some(tokio::sync::mpsc::unbounded_channel().0);
        {
            let _guard = crate::tui::guarded_fs::forbid_io();
            let details = app
                .dashboard_subtask_details(
                    TaskCardSelection::Recent(parent_id),
                    OffsetDateTime::now_utc(),
                )
                .expect("subtask details");
            let row = details.row(parent_id).expect("parent row");
            assert_eq!(row.status, "Starting");
            assert_eq!(row.status_color, Some(app.palette.accent));
        }
    }

    fn dashboard_expanded_test_app(root: &Utf8Path, title: &str) -> (TuiApp, RecentTask, TaskKey) {
        let mut app = TuiApp::new(root.to_path_buf()).unwrap();
        app.onboarding = None;
        app.set_side_panel_visible(false);
        app.dashboard_tasks_mode = DashboardTasksMode::ExpandedProgress;
        let run = dashboard_test_task(root, title, TaskStatus::Running);
        let task_key = insert_dashboard_test_active(&mut app, &run, ActiveTaskPhase::Running);
        app.recent_tasks = vec![run.clone()];
        app.open_core_tab(MainView::Dashboard);
        (app, run, task_key)
    }

    fn dashboard_card_hit_area(app: &TuiApp, selection: TaskCardSelection) -> Rect {
        app.layout
            .main_content_hits
            .iter()
            .find(|hit| {
                matches!(hit.kind, MainContentHitKind::DashboardCard(card) if card == selection)
            })
            .map(|hit| hit.area)
            .expect("dashboard card hit area")
    }

    fn dashboard_mouse_event(kind: MouseEventKind, column: u16, row: u16) -> MouseEvent {
        use crossterm::event::{KeyModifiers, MouseEvent};
        MouseEvent {
            kind,
            column,
            row,
            modifiers: KeyModifiers::NONE,
        }
    }

    #[test]
    fn dashboard_expanded_progress_eligibility_matrix_and_compact_unchanged() {
        use crate::agent_progress::{Context, Entry, Status};
        use crate::harness_adapters::HarnessQuestionKind;

        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let (mut app, run, task_key) = dashboard_expanded_test_app(&root, "expanded eligibility");
        {
            let active = app.active_tasks.get_mut(&task_key).unwrap();
            active.progress.entries = vec![
                Entry {
                    text: "first step".into(),
                    status: Status::Active,
                },
                Entry {
                    text: "second step".into(),
                    status: Status::Pending,
                },
            ];
        }
        let selection = TaskCardSelection::Active(task_key);
        let source = DashboardProgressSource::ActiveTask(task_key);

        // Compact mode keeps the existing layout with no inline panels.
        app.dashboard_tasks_mode = DashboardTasksMode::Compact;
        let buffer = render_dashboard_test_buffer(&mut app, 160, 50);
        assert!(app.layout.dashboard_inline_progress_hits.is_empty());
        assert!(!dashboard_buffer_text(&buffer).contains("Agent Progress"));

        app.dashboard_tasks_mode = DashboardTasksMode::ExpandedProgress;
        let buffer = render_dashboard_test_buffer(&mut app, 160, 50);
        let hits = app.layout.dashboard_inline_progress_hits.clone();
        assert_eq!(hits.len(), 1, "{hits:?}");
        assert_eq!(hits[0].selection, selection);
        assert_eq!(hits[0].source, source);
        assert_eq!(hits[0].task_id, Some(run.metadata.id));
        let text = dashboard_buffer_text(&buffer);
        assert!(!text.contains("Agent Progress"), "{text}");
        assert!(text.contains("Checklist 0/2"), "{text}");
        assert!(text.contains("first step"), "{text}");
        assert!(text.contains("second step"), "{text}");

        // Context alone is not inline progress content.
        {
            let active = app.active_tasks.get_mut(&task_key).unwrap();
            active.progress.entries.clear();
            active.progress.agents.clear();
            active.progress.context = Some(Context {
                used: 10,
                capacity: Some(100),
            });
        }
        let _ = render_dashboard_test_buffer(&mut app, 160, 50);
        assert!(app.layout.dashboard_inline_progress_hits.is_empty());

        // Provider notice alone is not inline progress content.
        app.active_tasks.get_mut(&task_key).unwrap().progress.notice =
            Some("Provider notice".into());
        let _ = render_dashboard_test_buffer(&mut app, 160, 50);
        assert!(app.layout.dashboard_inline_progress_hits.is_empty());

        // Subagents alone are enough; a provider notice renders alongside.
        {
            let active = app.active_tasks.get_mut(&task_key).unwrap();
            active.progress.apply(
                crate::agent_progress::acp_tool(
                    "call",
                    &serde_json::json!({
                        "title":"launch_subagent",
                        "rawInput":{"name":"Alpha","role":"explore"}
                    }),
                    false,
                )
                .unwrap(),
            );
        }
        let buffer = render_dashboard_test_buffer(&mut app, 160, 50);
        let hits = app.layout.dashboard_inline_progress_hits.clone();
        assert_eq!(hits.len(), 1, "{hits:?}");
        let text = dashboard_buffer_text(&buffer);
        let panel = hits[0].area;
        let panel_rows: Vec<String> = (panel.y..panel.y + panel.height)
            .map(|y| {
                (panel.x..panel.x + panel.width)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect::<String>()
            })
            .collect();
        let panel_text = panel_rows.join("\n");
        assert!(panel_rows[0].starts_with("┌Subagents 1"), "{panel_text}");
        assert!(!text.contains("Agent Progress"), "{text}");
        assert!(text.contains("Alpha"), "{text}");
        assert!(text.contains("Provider notice"), "{text}");
        let panel_body: String = panel_rows[1..panel_rows.len() - 1].join("\n");
        assert!(!panel_body.contains("Subagents"), "{panel_text}");
        assert!(panel_body.contains("│ #1 Alpha"), "{panel_text}");

        // Waiting-for-user cards are excluded even while running.
        {
            let active = app.active_tasks.get_mut(&task_key).unwrap();
            active.progress.notice = None;
            active.progress.entries = vec![Entry {
                text: "waiting step".into(),
                status: Status::Active,
            }];
            active.pending_live_question = Some(LiveUserQuestion {
                explain: None,
                step_id: "implement".into(),
                question: "Continue?".into(),
                options: Vec::new(),
                kind: HarnessQuestionKind::CodexAppServerUserInput,
                restored_indices: Vec::new(),
            });
        }
        let _ = render_dashboard_test_buffer(&mut app, 160, 50);
        assert!(app.layout.dashboard_inline_progress_hits.is_empty());

        // Non-running cards are excluded even with live progress content.
        {
            let active = app.active_tasks.get_mut(&task_key).unwrap();
            active.pending_live_question = None;
        }
        app.recent_tasks[0].metadata.status = TaskStatus::Completed;
        let _ = render_dashboard_test_buffer(&mut app, 160, 50);
        assert!(app.layout.dashboard_inline_progress_hits.is_empty());
    }

    #[test]
    fn dashboard_expanded_progress_includes_grouped_child_and_running_chat() {
        use crate::artifacts::StepStatus;

        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let mut app = TuiApp::new(root.clone()).unwrap();
        app.onboarding = None;
        app.set_side_panel_visible(false);
        app.dashboard_tasks_mode = DashboardTasksMode::ExpandedProgress;
        let (mut parent, mut first, second) =
            group_totals_test_group(&root, TaskStatus::Running, false);
        let parent_id = parent.metadata.id;
        let first_id = first.metadata.id;
        parent.metadata.steps = vec![group_totals_test_step(
            "plan",
            Some(group_totals_at(0)),
            Some(group_totals_at(120)),
            StepStatus::Completed,
        )];
        first.metadata.status = TaskStatus::Running;
        first.metadata.steps = vec![group_totals_test_step(
            "implement",
            Some(group_totals_at(120)),
            None,
            StepStatus::Running,
        )];
        let task_key = insert_dashboard_test_active(&mut app, &first, ActiveTaskPhase::Running);
        app.recent_tasks = vec![parent, first, second];
        {
            let active = app.active_tasks.get_mut(&task_key).unwrap();
            let batch = serde_json::json!({
                "title":"Run invoke_subagent","status":"in_progress",
                "rawInput":{"Role":"Alpha","TypeName":"explore","Prompt":"grouped child task"}
            });
            active
                .progress
                .apply(crate::agent_progress::acp_tool("call", &batch, false).unwrap());
        }
        app.open_core_tab(MainView::Dashboard);
        let buffer = render_dashboard_test_buffer(&mut app, 140, 50);
        let hits = app.layout.dashboard_inline_progress_hits.clone();
        assert_eq!(hits.len(), 1, "{hits:?}");
        assert_eq!(hits[0].selection, TaskCardSelection::Recent(parent_id));
        assert_eq!(
            hits[0].source,
            DashboardProgressSource::ActiveTask(task_key)
        );
        assert_eq!(hits[0].task_id, Some(first_id));
        let text = dashboard_buffer_text(&buffer);
        let panel = hits[0].area;
        let panel_rows: Vec<String> = (panel.y..panel.y + panel.height)
            .map(|y| {
                (panel.x..panel.x + panel.width)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect::<String>()
            })
            .collect();
        let panel_text = panel_rows.join("\n");
        assert!(panel_rows[0].starts_with("┌Subagents 1"), "{panel_text}");
        let panel_body: String = panel_rows[1..panel_rows.len() - 1].join("\n");
        assert!(!panel_body.contains("Subagents"), "{panel_text}");
        assert!(panel_body.contains("│ #1 Alpha"), "{panel_text}");
        assert!(!text.contains("Agent Progress"), "{text}");
        assert!(text.contains("grouped child task"), "{text}");

        // Running interactive chat cards get an inline panel too.
        let mut chat_app = TuiApp::new(root.clone()).unwrap();
        chat_app.onboarding = None;
        chat_app.set_side_panel_visible(false);
        chat_app.dashboard_tasks_mode = DashboardTasksMode::ExpandedProgress;
        let record = dashboard_test_interactive_session(
            &root,
            InteractiveHarness::Antigravity,
            "Antigravity inline chat",
            InteractiveSessionStatus::Running,
        );
        let session_id = record.id;
        let mut tab = crate::tui::tests::codex_session_stub("Antigravity inline chat");
        tab.session_id = session_id;
        tab.harness = InteractiveHarness::Antigravity;
        tab.progress.entries = vec![crate::agent_progress::Entry {
            text: "chat step".into(),
            status: crate::agent_progress::Status::Active,
        }];
        let tab_id = chat_app.push_tab(MainTabKind::CodexSession(Box::new(tab)));
        chat_app.interactive_sessions = vec![record];
        chat_app.open_core_tab(MainView::Dashboard);
        let buffer = render_dashboard_test_buffer(&mut chat_app, 140, 50);
        let hits = chat_app.layout.dashboard_inline_progress_hits.clone();
        assert_eq!(hits.len(), 1, "{hits:?}");
        assert_eq!(hits[0].selection, TaskCardSelection::Session(session_id));
        assert_eq!(
            hits[0].source,
            DashboardProgressSource::ChatSession(session_id)
        );
        assert_eq!(hits[0].task_id, Some(session_id));
        let text = dashboard_buffer_text(&buffer);
        let panel = hits[0].area;
        let panel_rows: Vec<String> = (panel.y..panel.y + panel.height)
            .map(|y| {
                (panel.x..panel.x + panel.width)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect::<String>()
            })
            .collect();
        let panel_text = panel_rows.join("\n");
        assert!(panel_rows[0].starts_with("┌Checklist 0/1"), "{panel_text}");
        assert!(text.contains("chat step"), "{text}");
        assert!(!text.contains("Agent Progress"), "{text}");
        let _ = tab_id;

        // Archived Tasks never render inline panels.
        chat_app.interactive_sessions.clear();
        chat_app.layout.dashboard_inline_progress_hits.clear();
    }

    #[test]
    fn dashboard_inline_progress_titles_and_narrow_shortening_without_io() {
        use crate::agent_progress::{Entry, Status};

        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let (mut app, _run, task_key) = dashboard_expanded_test_app(&root, "inline title layout");
        {
            let active = app.active_tasks.get_mut(&task_key).unwrap();
            active.progress.entries = vec![
                Entry {
                    text: "first step".into(),
                    status: Status::Completed,
                },
                Entry {
                    text: "second step".into(),
                    status: Status::Pending,
                },
            ];
            active.progress.apply(
                crate::agent_progress::acp_tool(
                    "call",
                    &serde_json::json!({
                        "title":"launch_subagent",
                        "rawInput":{"name":"Alpha","role":"explore","prompt":"inspect"}
                    }),
                    false,
                )
                .unwrap(),
            );
        }
        let _guard = crate::tui::guarded_fs::forbid_io();

        let panel_rows = |buffer: &ratatui::buffer::Buffer, area: Rect| -> Vec<String> {
            (area.y..area.y + area.height)
                .map(|y| {
                    (area.x..area.x + area.width)
                        .map(|x| buffer[(x, y)].symbol())
                        .collect::<String>()
                })
                .collect()
        };

        let buffer = render_dashboard_test_buffer(&mut app, 160, 50);
        let hits = app.layout.dashboard_inline_progress_hits.clone();
        assert_eq!(hits.len(), 1, "{hits:?}");
        let rows = panel_rows(&buffer, hits[0].area);
        let text = rows.join("\n");
        let title = "Checklist 1/2 · Subagents 1";
        assert!(rows[0].starts_with(&format!("┌{title}")), "{text}");
        assert!(!text.contains("Agent Progress"), "{text}");
        let title_width = title.chars().count() as u16;
        let area = hits[0].area;
        for offset in 1..1 + title_width {
            let cell = &buffer[(area.x + offset, area.y)];
            assert_eq!(cell.fg, app.palette.text, "title {offset}");
            assert!(
                !cell.modifier.contains(Modifier::BOLD),
                "title bold {offset}"
            );
        }
        for x in area.x + 1 + title_width..area.x + area.width - 1 {
            let cell = &buffer[(x, area.y)];
            assert_eq!(cell.symbol(), "─", "border dash {x}");
            assert_eq!(cell.fg, app.palette.border, "border dash {x}");
        }
        assert!(
            rows.iter().any(|row| row.starts_with("│ Subagents")),
            "{text}"
        );
        assert!(
            rows.iter().any(|row| row.starts_with("│   #1 Alpha")),
            "{text}"
        );
        assert!(
            rows.iter()
                .any(|row| row.contains("Task: inspect") && row.starts_with("│     Task:")),
            "{text}"
        );

        let full = "Checklist 1/2 · Subagents 1";
        let checklist_agents = "Checklist 1/2 · Agents 1";
        let count_agents = "1/2 · Agents 1";
        let count_only = "1/2";
        let mut observed = BTreeSet::new();
        for width in [35u16, 28, 20] {
            let buffer = render_dashboard_test_buffer(&mut app, width, 50);
            let hits = app.layout.dashboard_inline_progress_hits.clone();
            assert_eq!(hits.len(), 1, "width {width}: {hits:?}");
            let area = hits[0].area;
            let rows = panel_rows(&buffer, area);
            let text = rows.join("\n");
            let inner = usize::from(area.width.saturating_sub(2));
            let expected_title = if inner >= full.chars().count() {
                full
            } else if inner >= checklist_agents.chars().count() {
                checklist_agents
            } else if inner >= count_agents.chars().count() {
                count_agents
            } else {
                count_only
            };
            assert!(
                rows[0].starts_with(&format!("┌{expected_title}")),
                "width {width} inner {inner}: {text}"
            );
            assert!(!text.contains("Agent Progress"), "width {width}: {text}");
            let title_width = expected_title.chars().count() as u16;
            for offset in 1..1 + title_width {
                let cell = &buffer[(area.x + offset, area.y)];
                assert_eq!(cell.fg, app.palette.text, "width {width} title {offset}");
                assert!(
                    !cell.modifier.contains(Modifier::BOLD),
                    "width {width} title bold {offset}"
                );
            }
            for x in area.x + 1 + title_width..area.x + area.width - 1 {
                let cell = &buffer[(x, area.y)];
                assert_eq!(cell.symbol(), "─", "width {width} border dash {x}");
                assert_eq!(cell.fg, app.palette.border, "width {width} border dash {x}");
            }
            observed.insert(expected_title);
        }
        assert!(observed.contains(checklist_agents), "{observed:?}");
        assert!(observed.contains(count_agents), "{observed:?}");
        assert!(observed.contains(count_only), "{observed:?}");
    }

    #[test]
    fn dashboard_expanded_progress_places_right_and_below_with_one_cell_arrow() {
        use crate::agent_progress::{Entry, Status};

        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let (mut app, _run, task_key) = dashboard_expanded_test_app(&root, "inline placement");
        app.active_tasks
            .get_mut(&task_key)
            .unwrap()
            .progress
            .entries = (0..24)
            .map(|index| Entry {
                text: format!("item {index:02}"),
                status: if index == 0 {
                    Status::Active
                } else {
                    Status::Pending
                },
            })
            .collect();
        let selection = TaskCardSelection::Active(task_key);

        // Wide Dashboard: card and panel sit side by side with a 1-cell arrow.
        let buffer = render_dashboard_test_buffer(&mut app, 160, 50);
        let hit = app.layout.dashboard_inline_progress_hits[0];
        let card_area = dashboard_card_hit_area(&app, selection);
        let card = app
            .dashboard_cards()
            .into_iter()
            .find(|card| card.selection == selection)
            .expect("running card");
        let natural = dashboard_card_outer_height(&card, card_area.width, app.icon_mode);
        assert_eq!(card_area.height, natural, "task card keeps natural height");
        assert!(
            hit.area.height > card_area.height,
            "panel taller than card: panel {:?} card {:?}",
            hit.area,
            card_area
        );
        assert_eq!(hit.area.x, card_area.right() + 1);
        assert_eq!(
            card_area.y,
            hit.area.y + centered_pair_offset(hit.area.height, card_area.height),
            "card vertically centered beside taller right panel: panel {:?} card {:?}",
            hit.area,
            card_area
        );
        let arrow_y = card_area.y + card_area.height / 2;
        assert_eq!(arrow_y, hit.area.y + hit.area.height / 2);
        assert_eq!(buffer[(card_area.right(), arrow_y)].symbol(), "←");
        assert!(hit.overflows);

        // ASCII icon mode uses `<` for the same placement.
        app.icon_mode = IconMode::Ascii;
        let buffer = render_dashboard_test_buffer(&mut app, 160, 50);
        let hit = app.layout.dashboard_inline_progress_hits[0];
        let card_area = dashboard_card_hit_area(&app, selection);
        assert_eq!(hit.area.x, card_area.right() + 1);
        assert_eq!(
            card_area.y,
            hit.area.y + centered_pair_offset(hit.area.height, card_area.height)
        );
        let arrow_y = card_area.y + card_area.height / 2;
        assert_eq!(arrow_y, hit.area.y + hit.area.height / 2);
        assert_eq!(buffer[(card_area.right(), arrow_y)].symbol(), "<");

        // Narrow Dashboard: the narrower panel stacks below, centered under the card.
        let buffer = render_dashboard_test_buffer(&mut app, 56, 50);
        let hit = app.layout.dashboard_inline_progress_hits[0];
        let card_area = dashboard_card_hit_area(&app, selection);
        assert!(
            hit.area.width < card_area.width,
            "narrow below panel keeps natural content width: panel {:?} card {:?}",
            hit.area,
            card_area
        );
        assert_eq!(hit.area.y, card_area.bottom() + 1);
        assert_eq!(
            hit.area.x,
            card_area.x + centered_pair_offset(card_area.width, hit.area.width)
        );
        let arrow_x = card_area.x + card_area.width / 2;
        assert_eq!(arrow_x, hit.area.x + hit.area.width / 2);
        assert_eq!(buffer[(arrow_x, card_area.bottom())].symbol(), "^");

        // Unicode below placement uses `↑`.
        app.icon_mode = IconMode::Unicode;
        let buffer = render_dashboard_test_buffer(&mut app, 56, 50);
        let hit = app.layout.dashboard_inline_progress_hits[0];
        let card_area = dashboard_card_hit_area(&app, selection);
        assert!(hit.area.width < card_area.width);
        assert_eq!(hit.area.y, card_area.bottom() + 1);
        assert_eq!(
            hit.area.x,
            card_area.x + centered_pair_offset(card_area.width, hit.area.width)
        );
        let arrow_x = card_area.x + card_area.width / 2;
        assert_eq!(arrow_x, hit.area.x + hit.area.width / 2);
        assert_eq!(buffer[(arrow_x, card_area.bottom())].symbol(), "↑");
    }

    #[test]
    fn dashboard_inline_progress_grid_wraps_paired_items_atomically() {
        use crate::agent_progress::{Entry, Progress, Status};

        let temp = crate::test_support::TestTempDir::new().unwrap();
        let root = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
        let mut app = TuiApp::new(root.clone()).unwrap();
        app.onboarding = None;
        app.recent_tasks = vec![dashboard_test_task(
            &root,
            "paired item card title",
            TaskStatus::Running,
        )];
        let cards = app.dashboard_cards();
        let mut two = vec![cards[0].clone(), cards[0].clone()];
        two[1].selection = TaskCardSelection::Recent(Uuid::from_u128(42));
        two[1].task_id = Some(Uuid::from_u128(42));
        let progress = Progress {
            entries: (0..3)
                .map(|index| Entry {
                    text: format!("long checklist entry description {index}"),
                    status: if index == 0 {
                        Status::Active
                    } else {
                        Status::Pending
                    },
                })
                .collect(),
            ..Default::default()
        };
        let expanded = BTreeSet::new();
        let preferred_width =
            progress.inline_preferred_width(IconMode::Unicode, ThemePalette::default());
        let specs = vec![
            Some(DashboardInlineProgressSpec {
                source: DashboardProgressSource::ActiveTask(1),
                preferred_width,
                progress: progress.clone(),
                expanded: expanded.clone(),
            }),
            Some(DashboardInlineProgressSpec {
                source: DashboardProgressSource::ActiveTask(2),
                preferred_width,
                progress,
                expanded,
            }),
        ];
        let palette = ThemePalette::default();
        let card_width = dashboard_card_outer_width(&two[0], 1000, IconMode::Unicode);
        let card_height = dashboard_card_outer_height(&two[0], card_width, IconMode::Unicode);
        let paired_width = card_width
            .saturating_add(DASHBOARD_INLINE_PROGRESS_GAP)
            .saturating_add(preferred_width);

        // Exactly one paired item fits per row: the second item wraps whole.
        let area = Rect::new(0, 0, paired_width, 60);
        let grid = DashboardGridLayout::new(area, &two, IconMode::Unicode, palette, false, &specs);
        assert_eq!(grid.card_rows[0], 0);
        assert_eq!(grid.card_rows[1], 1);
        assert_eq!(
            grid.placement_orientation(0),
            Some(DashboardInlineProgressOrientation::Right)
        );
        assert_eq!(
            grid.placement_orientation(1),
            Some(DashboardInlineProgressOrientation::Right)
        );
        let card0 = grid.card_area(area, 0, 0).unwrap();
        let inline0 = grid.inline_progress_area(area, 0, 0).unwrap();
        let card1 = grid.card_area(area, 1, 0).unwrap();
        let inline1 = grid.inline_progress_area(area, 1, 0).unwrap();
        assert_eq!(card0.height, card_height);
        assert_eq!(card1.height, card_height);
        assert!(inline0.height <= card0.height);
        assert!(inline1.height <= card1.height);
        assert_eq!(inline0.x, card0.right() + 1);
        assert_eq!(
            inline0.y,
            card0.y + centered_pair_offset(card0.height, inline0.height)
        );
        assert_eq!(inline0.y + inline0.height / 2, card0.y + card0.height / 2);
        assert_eq!(inline1.x, card1.right() + 1);
        assert_eq!(
            inline1.y,
            card1.y + centered_pair_offset(card1.height, inline1.height)
        );
        assert_eq!(inline1.y + inline1.height / 2, card1.y + card1.height / 2);
        assert!(inline1.x + inline1.width <= area.right());
        assert_eq!(
            grid.inline_progress_source(0),
            Some(DashboardProgressSource::ActiveTask(1))
        );
        assert_eq!(
            grid.inline_progress_source(1),
            Some(DashboardProgressSource::ActiveTask(2))
        );

        // Too narrow for side placement: stack below and omit when viewport
        // has no room below the card.
        let narrow = Rect::new(0, 0, card_width.saturating_add(20), 60);
        let grid = DashboardGridLayout::new(
            narrow,
            &two[..1],
            IconMode::Unicode,
            palette,
            false,
            &specs[..1],
        );
        assert_eq!(
            grid.placement_orientation(0),
            Some(DashboardInlineProgressOrientation::Below)
        );
        let card = grid.card_area(narrow, 0, 0).unwrap();
        let inline = grid.inline_progress_area(narrow, 0, 0).unwrap();
        assert_eq!(inline.y, card.bottom() + 1);
        if inline.width <= card.width {
            assert_eq!(
                inline.x,
                card.x + centered_pair_offset(card.width, inline.width)
            );
        } else {
            assert_eq!(
                card.x,
                inline.x + centered_pair_offset(inline.width, card.width)
            );
        }
        assert_eq!(card.x + card.width / 2, inline.x + inline.width / 2);

        let tiny = Rect::new(0, 0, card_width.saturating_add(20), card_height);
        let grid = DashboardGridLayout::new(
            tiny,
            &two[..1],
            IconMode::Unicode,
            palette,
            false,
            &specs[..1],
        );
        assert_eq!(grid.placement_orientation(0), None);
        assert!(grid.inline_progress_area(tiny, 0, 0).is_none());

        // Compact-style layout without specs matches existing card geometry.
        let grid = DashboardGridLayout::new(area, &two, IconMode::Unicode, palette, false, &[]);
        assert_eq!(grid.card_rows, vec![0, 0]);
        assert_eq!(grid.inline_progress_source(0), None);
    }

    #[test]
    fn dashboard_expanded_progress_scrolls_auto_follows_and_resets() {
        use crate::agent_progress::{Entry, Status, Update};

        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let (mut app, _run, task_key) = dashboard_expanded_test_app(&root, "inline scrolling");
        let entries = |active: usize| -> Vec<Entry> {
            (0..24)
                .map(|index| Entry {
                    text: format!("checklist item {index:02} marker"),
                    status: if index == active {
                        Status::Active
                    } else {
                        Status::Pending
                    },
                })
                .collect()
        };
        app.active_tasks
            .get_mut(&task_key)
            .unwrap()
            .progress
            .entries = entries(12);
        let source = DashboardProgressSource::ActiveTask(task_key);

        let buffer = render_dashboard_test_buffer(&mut app, 160, 60);
        let hit = app.layout.dashboard_inline_progress_hits[0];
        assert_eq!(hit.area.height, 14);
        let state = app.dashboard_inline_progress_views.get(&source).unwrap();
        assert!(hit.overflows);
        assert!(!state.manual_scroll);
        assert_eq!(state.view.offset, 2, "auto-follow leaves upcoming context");
        let text = dashboard_buffer_text(&buffer);
        assert!(text.contains("checklist item 12 marker"), "{text}");
        assert!(!text.contains("checklist item 00 marker"), "{text}");
        let bottom_row = dashboard_buffer_row_text(
            &buffer,
            hit.area.bottom().saturating_sub(1),
            hit.area.x,
            hit.area.width,
        );
        assert!(bottom_row.contains("↑↓ Scroll"), "{bottom_row}");

        // Manual wheel scrolling over the overflowing panel is consumed by
        // the panel and disables auto-follow.
        app.handle_mouse_event(dashboard_mouse_event(
            MouseEventKind::ScrollDown,
            hit.area.x + 2,
            hit.area.y + 1,
        ));
        let state = app.dashboard_inline_progress_views.get(&source).unwrap();
        assert!(state.manual_scroll);
        assert_eq!(state.view.offset, 3);

        let _ = render_dashboard_test_buffer(&mut app, 160, 60);
        let state = app.dashboard_inline_progress_views.get(&source).unwrap();
        assert_eq!(state.view.offset, 3, "manual offset survives redraw");

        // Scrolling to the end clamps and shows the upward hint.
        for _ in 0..30 {
            let hit = app.layout.dashboard_inline_progress_hits[0];
            app.handle_mouse_event(dashboard_mouse_event(
                MouseEventKind::ScrollDown,
                hit.area.x + 2,
                hit.area.y + 1,
            ));
        }
        let buffer = render_dashboard_test_buffer(&mut app, 160, 60);
        let state = app.dashboard_inline_progress_views.get(&source).unwrap();
        assert!(state.manual_scroll);
        assert!(state.view.offset > 3);
        let hit = app.layout.dashboard_inline_progress_hits[0];
        let bottom_row = dashboard_buffer_row_text(
            &buffer,
            hit.area.bottom().saturating_sub(1),
            hit.area.x,
            hit.area.width,
        );
        assert!(bottom_row.contains("↑ Scroll"), "{bottom_row}");
        assert!(!bottom_row.contains('↓'), "{bottom_row}");

        // A progress lifecycle reset clears manual scroll and resumes
        // auto-follow at the active item.
        {
            let active = app.active_tasks.get_mut(&task_key).unwrap();
            active.progress.apply(Update::Reset);
            active.progress.entries = entries(12);
        }
        let _ = render_dashboard_test_buffer(&mut app, 160, 60);
        let state = app.dashboard_inline_progress_views.get(&source).unwrap();
        assert!(!state.manual_scroll);
        assert_eq!(state.view.offset, 2);

        // ASCII mode formats the scroll hint with ASCII arrows.
        app.icon_mode = IconMode::Ascii;
        let buffer = render_dashboard_test_buffer(&mut app, 160, 60);
        let hit = app.layout.dashboard_inline_progress_hits[0];
        let bottom_row = dashboard_buffer_row_text(
            &buffer,
            hit.area.bottom().saturating_sub(1),
            hit.area.x,
            hit.area.width,
        );
        assert!(bottom_row.contains("^v Scroll"), "{bottom_row}");
    }

    #[test]
    fn dashboard_expanded_progress_non_overflow_panel_falls_through_to_dashboard_scroll() {
        use crate::agent_progress::{Entry, Status};

        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let mut app = TuiApp::new(root.clone()).unwrap();
        app.onboarding = None;
        app.set_side_panel_visible(false);
        app.dashboard_tasks_mode = DashboardTasksMode::ExpandedProgress;
        let first = dashboard_test_task(&root, "first card", TaskStatus::Running);
        let second = dashboard_test_task(&root, "second card", TaskStatus::Running);
        let first_key = insert_dashboard_test_active(&mut app, &first, ActiveTaskPhase::Running);
        let second_key = insert_dashboard_test_active(&mut app, &second, ActiveTaskPhase::Running);
        app.recent_tasks = vec![first, second];
        for key in [first_key, second_key] {
            app.active_tasks.get_mut(&key).unwrap().progress.entries = vec![
                Entry {
                    text: "one".into(),
                    status: Status::Active,
                },
                Entry {
                    text: "two".into(),
                    status: Status::Pending,
                },
            ];
        }
        app.open_core_tab(MainView::Dashboard);
        let _ = render_dashboard_test_buffer(&mut app, 80, 60);
        let first_area = dashboard_card_hit_area(&app, TaskCardSelection::Active(first_key));
        let second_area = dashboard_card_hit_area(&app, TaskCardSelection::Active(second_key));
        let (top_key, bottom_key) = if first_area.y < second_area.y {
            (first_key, second_key)
        } else {
            (second_key, first_key)
        };
        let top_selection = TaskCardSelection::Active(top_key);
        app.selected_task_card = Some(top_selection);
        let _ = render_dashboard_test_buffer(&mut app, 80, 60);
        let hit = app
            .layout
            .dashboard_inline_progress_hits
            .iter()
            .find(|hit| hit.source == DashboardProgressSource::ActiveTask(top_key))
            .copied()
            .expect("short inline panel");
        assert!(!hit.overflows);
        app.handle_mouse_event(dashboard_mouse_event(
            MouseEventKind::ScrollDown,
            hit.area.x + 1,
            hit.area.y + 1,
        ));
        let state = app
            .dashboard_inline_progress_views
            .get(&DashboardProgressSource::ActiveTask(top_key))
            .unwrap();
        assert!(!state.manual_scroll);
        assert_eq!(state.view.offset, 0);
        assert_eq!(
            app.selected_task_card,
            Some(TaskCardSelection::Active(bottom_key)),
            "non-overflowing inline panel passes wheel to Dashboard scrolling"
        );
    }

    #[test]
    fn dashboard_expanded_progress_inline_toggle_click_and_hides_border_counts() {
        use crate::agent_progress::{Context, Entry, Status};

        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let (mut app, _run, task_key) = dashboard_expanded_test_app(&root, "inline interactions");
        let long_task = format!("{} hidden-tail-marker", "word ".repeat(20));
        {
            let active = app.active_tasks.get_mut(&task_key).unwrap();
            active.progress.context = Some(Context {
                used: 16,
                capacity: Some(100),
            });
            active.progress.entries = vec![
                Entry {
                    text: "one".into(),
                    status: Status::Completed,
                },
                Entry {
                    text: "two".into(),
                    status: Status::Active,
                },
            ];
            let tool = serde_json::json!({
                "title": "launch_subagent",
                "rawInput": {
                    "name": "Alpha",
                    "role": "explore",
                    "prompt": long_task,
                    "model": "model-inline",
                },
            });
            active
                .progress
                .apply(crate::agent_progress::acp_tool("call", &tool, false).unwrap());
        }
        let source = DashboardProgressSource::ActiveTask(task_key);
        let selection = TaskCardSelection::Active(task_key);
        let buffer = render_dashboard_test_buffer(&mut app, 140, 50);
        let hit_before = app.layout.dashboard_inline_progress_hits[0];
        let text = dashboard_buffer_text(&buffer);
        assert!(text.contains("[ Show more ]"), "{text}");
        assert!(!text.contains("hidden-tail-marker"), "{text}");
        let (agent_id, toggle) = {
            let state = app.dashboard_inline_progress_views.get(&source).unwrap();
            assert_eq!(state.view.toggles.len(), 1);
            state.view.toggles[0].clone()
        };
        assert_eq!(agent_id, "call/0");

        // Clicking the inline toggle expands the task without opening a popup
        // or changing selection/width.
        app.selected_task_card = Some(TaskCardSelection::Session(Uuid::nil()));
        app.handle_mouse_event(dashboard_mouse_event(
            MouseEventKind::Down(MouseButton::Left),
            toggle.x,
            toggle.y,
        ));
        assert!(app.dashboard_progress_dialog.is_none());
        let buffer = render_dashboard_test_buffer(&mut app, 140, 50);
        let hit_after = app.layout.dashboard_inline_progress_hits[0];
        assert_eq!(hit_after.area.width, hit_before.area.width);
        let state = app.dashboard_inline_progress_views.get(&source).unwrap();
        assert!(state.view.expanded.contains("call/0"));
        let text = dashboard_buffer_text(&buffer);
        assert!(text.contains("[ Show less ]"), "{text}");
        assert!(text.contains("hidden-tail-marker"), "{text}");
        let toggle = state.view.toggles[0].1;

        // Clicking elsewhere inside the inline panel selects the parent card.
        app.selected_task_card = Some(TaskCardSelection::Session(Uuid::new_v4()));
        app.handle_mouse_event(dashboard_mouse_event(
            MouseEventKind::Down(MouseButton::Left),
            hit_after.area.x + 2,
            hit_after.area.y + 2,
        ));
        assert_eq!(app.selected_task_card, Some(selection));
        assert_eq!(app.focus_pane, FocusPane::Main);
        assert_eq!(app.dashboard_focus, DashboardFocus::Timeline);
        assert!(app.dashboard_progress_dialog.is_none());

        // Collapse back from the inline header button.
        app.handle_mouse_event(dashboard_mouse_event(
            MouseEventKind::Down(MouseButton::Left),
            toggle.x,
            toggle.y,
        ));
        let buffer = render_dashboard_test_buffer(&mut app, 140, 50);
        let state = app.dashboard_inline_progress_views.get(&source).unwrap();
        assert!(state.view.expanded.is_empty());

        // With the companion inline panel placed, the card's bottom border
        // omits the checklist and agent counts and retains only plain context.
        let card_area = dashboard_card_hit_area(&app, selection);
        let bottom_row = dashboard_buffer_row_text(
            &buffer,
            card_area.bottom() - 1,
            card_area.x,
            card_area.width,
        );
        assert!(!bottom_row.contains("1/2"), "{bottom_row}");
        assert!(!bottom_row.contains("Agents"), "{bottom_row}");
        assert!(!bottom_row.contains(" · "), "{bottom_row}");
        assert!(bottom_row.contains("ctx 16%"), "{bottom_row}");
        for column in card_area.x..card_area.right() {
            assert!(
                !buffer[(column, card_area.bottom() - 1)]
                    .modifier
                    .contains(Modifier::UNDERLINED),
                "unexpected underline at column {column}: {bottom_row}"
            );
        }
        assert!(
            app.layout.dashboard_progress_hits.is_empty(),
            "{:?}",
            app.layout.dashboard_progress_hits
        );
        assert_eq!(app.layout.dashboard_inline_progress_hits.len(), 1);

        // Switching back to Compact restores the underlined border readings,
        // their click hits and the anchored popup.
        app.dashboard_tasks_mode = DashboardTasksMode::Compact;
        let buffer = render_dashboard_test_buffer(&mut app, 140, 50);
        assert!(app.layout.dashboard_inline_progress_hits.is_empty());
        let card_area = dashboard_card_hit_area(&app, selection);
        let bottom_row = dashboard_buffer_row_text(
            &buffer,
            card_area.bottom() - 1,
            card_area.x,
            card_area.width,
        );
        assert!(bottom_row.contains("1/2"), "{bottom_row}");
        assert!(bottom_row.contains("Agents 1"), "{bottom_row}");
        assert!(bottom_row.contains("ctx 16%"), "{bottom_row}");
        let hits = app.layout.dashboard_progress_hits.clone();
        let reading_hit = hits
            .iter()
            .find(|hit| hit.reading == DashboardProgressReading::Agents)
            .or_else(|| {
                hits.iter()
                    .find(|hit| hit.reading == DashboardProgressReading::Checklist)
            })
            .copied()
            .expect("card progress reading");
        for dy in 0..reading_hit.area.height {
            for dx in 0..reading_hit.area.width {
                let cell = &buffer[(reading_hit.area.x + dx, reading_hit.area.y + dy)];
                assert!(
                    cell.modifier.contains(Modifier::UNDERLINED),
                    "reading cell not underlined: {:?}",
                    cell.symbol()
                );
            }
        }
        app.handle_mouse_event(dashboard_mouse_event(
            MouseEventKind::Down(MouseButton::Left),
            reading_hit.area.x,
            reading_hit.area.y,
        ));
        let dialog = app
            .dashboard_progress_dialog
            .as_ref()
            .expect("anchored popup opens");
        assert!(dialog.view.expanded.is_empty());
        assert_eq!(dialog.target.source, source);
    }

    #[test]
    fn dashboard_expanded_progress_keyboard_arrows_use_card_geometry() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let mut app = TuiApp::new(root.clone()).unwrap();
        app.onboarding = None;
        app.set_side_panel_visible(false);
        app.dashboard_tasks_mode = DashboardTasksMode::ExpandedProgress;
        let first = dashboard_test_task(&root, "first card", TaskStatus::Running);
        let second = dashboard_test_task(&root, "second card", TaskStatus::Running);
        let first_key = insert_dashboard_test_active(&mut app, &first, ActiveTaskPhase::Running);
        let second_key = insert_dashboard_test_active(&mut app, &second, ActiveTaskPhase::Running);
        app.recent_tasks = vec![first, second];
        for key in [first_key, second_key] {
            app.active_tasks.get_mut(&key).unwrap().progress.entries =
                vec![crate::agent_progress::Entry {
                    text: "step".into(),
                    status: crate::agent_progress::Status::Active,
                }];
        }
        app.open_core_tab(MainView::Dashboard);
        let (app_tx, log_tx) = (mpsc::unbounded_channel().0, mpsc::unbounded_channel().0);
        let _ = render_dashboard_test_buffer(&mut app, 70, 80);
        assert_eq!(app.layout.dashboard_inline_progress_hits.len(), 2);
        // The two paired items wrap onto separate rows at this width.
        let first_card = dashboard_card_hit_area(&app, TaskCardSelection::Active(first_key));
        let second_card = dashboard_card_hit_area(&app, TaskCardSelection::Active(second_key));
        assert_ne!(first_card.y, second_card.y);
        let (top_key, bottom_key) = if first_card.y < second_card.y {
            (first_key, second_key)
        } else {
            (second_key, first_key)
        };
        app.selected_task_card = Some(TaskCardSelection::Active(top_key));

        app.handle_key(
            KeyEvent::new(KeyCode::Down, KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
        assert_eq!(
            app.selected_task_card,
            Some(TaskCardSelection::Active(bottom_key))
        );
        app.handle_key(
            KeyEvent::new(KeyCode::Up, KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
        assert_eq!(
            app.selected_task_card,
            Some(TaskCardSelection::Active(top_key))
        );
    }

    #[test]
    fn dashboard_expanded_progress_repaint_is_disk_free() {
        use crate::agent_progress::{Context, Entry, Status};

        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let (mut app, _run, task_key) = dashboard_expanded_test_app(&root, "disk free inline");
        let long_task = format!("{} hidden-tail-marker", "word ".repeat(20));
        {
            let active = app.active_tasks.get_mut(&task_key).unwrap();
            active.progress.context = Some(Context {
                used: 16,
                capacity: Some(100),
            });
            active.progress.entries = (0..24)
                .map(|index| Entry {
                    text: format!("item {index:02}"),
                    status: if index == 12 {
                        Status::Active
                    } else {
                        Status::Pending
                    },
                })
                .collect();
            let tool = serde_json::json!({
                "title": "launch_subagent",
                "rawInput": {
                    "name": "Alpha",
                    "role": "explore",
                    "prompt": long_task,
                },
            });
            active
                .progress
                .apply(crate::agent_progress::acp_tool("call", &tool, false).unwrap());
        }
        let source = DashboardProgressSource::ActiveTask(task_key);
        let selection = TaskCardSelection::Active(task_key);
        let assert_border = |app: &TuiApp, buffer: &Buffer, label: &str| {
            assert!(
                app.layout.dashboard_progress_hits.is_empty(),
                "{label}: {:?}",
                app.layout.dashboard_progress_hits
            );
            let card_area = dashboard_card_hit_area(app, selection);
            let bottom = dashboard_buffer_row_text(
                buffer,
                card_area.bottom() - 1,
                card_area.x,
                card_area.width,
            );
            assert!(!bottom.contains("0/24"), "{label}: {bottom}");
            assert!(!bottom.contains("Agents"), "{label}: {bottom}");
            assert!(bottom.contains("ctx 16%"), "{label}: {bottom}");
        };
        let _guard = crate::tui::guarded_fs::forbid_io();
        let cold = render_dashboard_test_buffer(&mut app, 140, 50);
        assert_border(&app, &cold, "cold");
        let hit = app.layout.dashboard_inline_progress_hits[0];
        app.handle_mouse_event(dashboard_mouse_event(
            MouseEventKind::ScrollDown,
            hit.area.x + 2,
            hit.area.y + 1,
        ));
        let warm = render_dashboard_test_buffer(&mut app, 140, 50);
        assert_border(&app, &warm, "warm");
        // Toggle a visible subagent task inline if its button is on screen.
        if let Some((_, toggle)) = app
            .dashboard_inline_progress_views
            .get(&source)
            .and_then(|state| state.view.toggles.first())
            .cloned()
        {
            app.handle_mouse_event(dashboard_mouse_event(
                MouseEventKind::Down(MouseButton::Left),
                toggle.x,
                toggle.y,
            ));
        }
        let _toggled = render_dashboard_test_buffer(&mut app, 140, 50);
        drop(_guard);
    }

    #[test]
    fn dashboard_omits_difficulty_badge_when_classification_disabled() {
        use crate::artifacts::StepStatus;
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let mut app = TuiApp::new(root.clone()).unwrap();
        app.onboarding = None;
        let mut run = plan_review_test_run(&root, &["plan", "implement"]);
        let mut options = crate::task_options::TaskOptions::default();
        options.plan_classification_enabled = false;
        run.metadata.runtime_options = Some(options);
        run.metadata
            .record_step_execution_start("plan", 1, OffsetDateTime::UNIX_EPOCH);
        assert!(run.metadata.step_executions[0].difficulty.is_none());
        let plan = run
            .metadata
            .steps
            .iter_mut()
            .find(|step| step.id == "plan")
            .unwrap();
        plan.status = StepStatus::Completed;
        plan.attempts = 1;
        assert!(current_difficulty(&run).is_none());
        app.recent_tasks = vec![run];
        app.open_core_tab(MainView::Dashboard);
        let _buffer = render_dashboard_test_buffer(&mut app, 96, 40);
        assert!(
            !app.layout
                .main_content_hits
                .iter()
                .any(|hit| matches!(hit.kind, MainContentHitKind::Difficulty(..))),
            "no difficulty badge should render without a rating"
        );
    }

    #[test]
    fn dashboard_cache_and_cards_refresh_on_theme_preview() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let mut app = TuiApp::new(root.clone()).unwrap();
        app.onboarding = None;
        app.set_side_panel_visible(false);
        let run = dashboard_test_task(&root, "failed theme card", TaskStatus::Failed);
        app.recent_tasks = vec![run];
        app.open_core_tab(MainView::Dashboard);
        let _buffer = render_dashboard_test_buffer(&mut app, 140, 36);
        let cards = app
            .dashboard_frame_cache
            .dashboard_cards
            .as_ref()
            .expect("cached dashboard cards");
        assert_eq!(cards[0].status_color, Some(Color::Red));

        app.apply_display_theme(ThemeId::Dark);
        assert!(app.dashboard_frame_cache.dashboard_cards.is_none());
        let _buffer = render_dashboard_test_buffer(&mut app, 140, 36);
        let cards = app
            .dashboard_frame_cache
            .dashboard_cards
            .as_ref()
            .expect("refreshed dashboard cards");
        assert_eq!(cards[0].status_color, Some(Color::LightRed));
    }

    #[derive(Clone, Copy, Debug)]
    enum TestInlinePlacement {
        Right,
        Below,
    }

    fn assert_inline_dashboard_progress_hides_border_counts(
        app: &mut TuiApp,
        width: u16,
        height: u16,
        selection: TaskCardSelection,
        placement: TestInlinePlacement,
        expected_checklist: &str,
        expected_badge_task_id: Option<Uuid>,
    ) {
        let buffer = render_dashboard_test_buffer(app, width, height);
        let card_area = dashboard_card_hit_area(app, selection);
        let inline = app
            .layout
            .dashboard_inline_progress_hits
            .iter()
            .find(|hit| hit.selection == selection)
            .copied()
            .unwrap_or_else(|| {
                panic!(
                    "{selection:?} at {width}x{height}: missing inline panel; hits {:?}; cards {:?}",
                    app.layout.dashboard_inline_progress_hits,
                    app.dashboard_cards()
                        .iter()
                        .map(|card| card.selection)
                        .collect::<Vec<_>>()
                )
            });
        match placement {
            TestInlinePlacement::Right => {
                assert_eq!(
                    inline.area.x,
                    card_area.right() + 1,
                    "{selection:?} at {width}x{height}: inline {:?} card {:?}",
                    inline.area,
                    card_area
                );
                if inline.area.height <= card_area.height {
                    assert_eq!(
                        inline.area.y,
                        card_area.y + centered_pair_offset(card_area.height, inline.area.height),
                        "{selection:?} at {width}x{height}: inline {:?} card {:?}",
                        inline.area,
                        card_area
                    );
                } else {
                    assert_eq!(
                        card_area.y,
                        inline.area.y + centered_pair_offset(inline.area.height, card_area.height),
                        "{selection:?} at {width}x{height}: inline {:?} card {:?}",
                        inline.area,
                        card_area
                    );
                }
                assert_eq!(
                    card_area.y + card_area.height / 2,
                    inline.area.y + inline.area.height / 2,
                    "{selection:?} at {width}x{height}: inline {:?} card {:?}",
                    inline.area,
                    card_area
                );
            }
            TestInlinePlacement::Below => {
                if inline.area.width <= card_area.width {
                    assert_eq!(
                        inline.area.x,
                        card_area.x + centered_pair_offset(card_area.width, inline.area.width),
                        "{selection:?} at {width}x{height}: inline {:?} card {:?}",
                        inline.area,
                        card_area
                    );
                } else {
                    assert_eq!(
                        card_area.x,
                        inline.area.x + centered_pair_offset(inline.area.width, card_area.width),
                        "{selection:?} at {width}x{height}: inline {:?} card {:?}",
                        inline.area,
                        card_area
                    );
                }
                assert_eq!(
                    card_area.x + card_area.width / 2,
                    inline.area.x + inline.area.width / 2,
                    "{selection:?} at {width}x{height}: inline {:?} card {:?}",
                    inline.area,
                    card_area
                );
                assert_eq!(
                    inline.area.y,
                    card_area.bottom() + 1,
                    "{selection:?} at {width}x{height}: inline {:?} card {:?}",
                    inline.area,
                    card_area
                );
            }
        }
        let bottom = dashboard_buffer_row_text(
            &buffer,
            card_area.bottom() - 1,
            card_area.x,
            card_area.width,
        );
        assert!(
            !bottom.contains(expected_checklist),
            "{selection:?} at {width}x{height}: {bottom}"
        );
        assert!(
            !bottom.contains("Agents"),
            "{selection:?} at {width}x{height}: {bottom}"
        );
        assert!(
            !bottom.contains(" · "),
            "{selection:?} at {width}x{height}: {bottom}"
        );
        assert!(
            bottom.contains("ctx 16%"),
            "{selection:?} at {width}x{height}: {bottom}"
        );
        for column in card_area.x..card_area.right() {
            assert!(
                !buffer[(column, card_area.bottom() - 1)]
                    .modifier
                    .contains(Modifier::UNDERLINED),
                "{selection:?} at {width}x{height}: unexpected underline at {column}: {bottom}"
            );
        }
        assert!(
            app.layout
                .dashboard_progress_hits
                .iter()
                .all(|hit| hit.selection != selection),
            "{selection:?} at {width}x{height}: {:?}",
            app.layout.dashboard_progress_hits
        );
        if let Some(task_id) = expected_badge_task_id {
            assert!(
                app.layout.main_content_hits.iter().any(|hit| {
                    hit.scope == TaskDetailHitScope::Dashboard
                        && matches!(
                            hit.kind,
                            MainContentHitKind::Difficulty(hit_selection, id)
                                if hit_selection == selection && id == task_id
                        )
                }),
                "{selection:?} at {width}x{height}: missing difficulty badge"
            );
        }
    }

    fn apply_inline_test_progress(
        progress: &mut crate::agent_progress::Progress,
        entries: Vec<crate::agent_progress::Entry>,
        subagent_tool: serde_json::Value,
    ) {
        progress.context = Some(crate::agent_progress::Context {
            used: 16,
            capacity: Some(100),
        });
        progress.entries = entries;
        progress.apply(crate::agent_progress::acp_tool("call", &subagent_tool, false).unwrap());
    }

    #[test]
    fn dashboard_expanded_progress_all_running_card_kinds_hide_border_counts_in_both_placements() {
        use crate::agent_progress::{Entry, Status};
        use crate::artifacts::{Difficulty, PlanClassification, StepStatus};

        let subagent = serde_json::json!({
            "title": "Run invoke_subagent",
            "status": "in_progress",
            "rawInput": {"Role": "Alpha", "TypeName": "explore", "Prompt": "card test task"},
        });
        let entries = || {
            vec![
                Entry {
                    text: "one".into(),
                    status: Status::Completed,
                },
                Entry {
                    text: "two".into(),
                    status: Status::Active,
                },
            ]
        };

        // Active workflow task with checklist, subagents, context and a
        // centered difficulty badge.
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let mut app = TuiApp::new(root.clone()).unwrap();
        app.onboarding = None;
        app.set_side_panel_visible(false);
        app.dashboard_tasks_mode = DashboardTasksMode::ExpandedProgress;
        let mut run = plan_review_test_run(&root, &["plan", "implement", "tests", "review", "git"]);
        run.metadata.status = TaskStatus::Running;
        run.metadata
            .record_step_execution_start("plan", 1, OffsetDateTime::UNIX_EPOCH);
        run.metadata.step_executions[0].difficulty = Some(PlanClassification::Classified {
            difficulty: Difficulty::High,
            reason: "Large change".into(),
        });
        let plan = run
            .metadata
            .steps
            .iter_mut()
            .find(|step| step.id == "plan")
            .unwrap();
        plan.status = StepStatus::Completed;
        plan.attempts = 1;
        let run_id = run.metadata.id;
        let task_key = insert_dashboard_test_active(&mut app, &run, ActiveTaskPhase::Running);
        app.recent_tasks = vec![run];
        apply_inline_test_progress(
            &mut app.active_tasks.get_mut(&task_key).unwrap().progress,
            entries(),
            subagent.clone(),
        );
        app.open_core_tab(MainView::Dashboard);
        let selection = TaskCardSelection::Active(task_key);
        assert_inline_dashboard_progress_hides_border_counts(
            &mut app,
            160,
            50,
            selection,
            TestInlinePlacement::Right,
            "1/2",
            Some(run_id),
        );
        assert_inline_dashboard_progress_hides_border_counts(
            &mut app,
            56,
            50,
            selection,
            TestInlinePlacement::Below,
            "1/2",
            Some(run_id),
        );

        // Folded subtask group displaying a running child.
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let mut app = TuiApp::new(root.clone()).unwrap();
        app.onboarding = None;
        app.set_side_panel_visible(false);
        app.dashboard_tasks_mode = DashboardTasksMode::ExpandedProgress;
        let (parent, mut first, second) =
            group_totals_test_group(&root, TaskStatus::Running, false);
        let parent_id = parent.metadata.id;
        let first_id = first.metadata.id;
        first.metadata.status = TaskStatus::Running;
        first.metadata.steps = vec![
            group_totals_test_step(
                "plan",
                Some(group_totals_at(0)),
                Some(group_totals_at(120)),
                StepStatus::Completed,
            ),
            group_totals_test_step(
                "implement",
                Some(group_totals_at(120)),
                None,
                StepStatus::Running,
            ),
        ];
        let sequence = first
            .metadata
            .record_step_execution_start("plan", 1, group_totals_at(0));
        first
            .metadata
            .step_executions
            .iter_mut()
            .find(|execution| execution.sequence == sequence)
            .unwrap()
            .difficulty = Some(PlanClassification::Classified {
            difficulty: Difficulty::High,
            reason: "Large change".into(),
        });
        let task_key = insert_dashboard_test_active(&mut app, &first, ActiveTaskPhase::Running);
        app.recent_tasks = vec![parent, first, second];
        apply_inline_test_progress(
            &mut app.active_tasks.get_mut(&task_key).unwrap().progress,
            entries(),
            subagent.clone(),
        );
        app.open_core_tab(MainView::Dashboard);
        let selection = TaskCardSelection::Recent(parent_id);
        assert_inline_dashboard_progress_hides_border_counts(
            &mut app,
            160,
            50,
            selection,
            TestInlinePlacement::Right,
            "1/2",
            Some(first_id),
        );
        assert_inline_dashboard_progress_hides_border_counts(
            &mut app,
            56,
            50,
            selection,
            TestInlinePlacement::Below,
            "1/2",
            Some(first_id),
        );

        // Ask continuation on a task card.
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let mut app = TuiApp::new(root.clone()).unwrap();
        app.onboarding = None;
        app.set_side_panel_visible(false);
        app.dashboard_tasks_mode = DashboardTasksMode::ExpandedProgress;
        let mut ask_run = dashboard_test_task(&root, "ask continuation", TaskStatus::Completed);
        ask_run.metadata.workflow_id = crate::workflows::ASK_WORKFLOW_ID.to_owned();
        let mut ask_step = dashboard_idle_test_step(StepStatus::Completed);
        ask_step.id = "ask".to_owned();
        ask_step.mode = crate::workflows::types::StepMode::ReadOnly;
        ask_step.artifact = Some("01-ask/output.md".to_owned());
        ask_step.attempts = 1;
        ask_step.started_at = Some(OffsetDateTime::UNIX_EPOCH);
        ask_step.completed_at = Some(OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(1));
        ask_run.metadata.steps = vec![ask_step];
        let sequence =
            ask_run
                .metadata
                .record_step_execution_start("ask", 1, OffsetDateTime::UNIX_EPOCH);
        ask_run.metadata.complete_step_execution(
            sequence,
            OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(1),
        );
        let ask_task_id = ask_run.metadata.id;
        let mut record = dashboard_test_interactive_session(
            &root,
            InteractiveHarness::Codex,
            "Ask continuation chat",
            InteractiveSessionStatus::Running,
        );
        let session_id = record.id;
        record.ask = Some(crate::tui::ask_chat::AskSession {
            key: crate::tui::ask_chat::AskKey {
                task: ask_task_id,
                sequence,
            },
            settings: crate::harness_adapters::HarnessOptions::default(),
            thread_id: None,
            first_turn: 0,
            launches: BTreeMap::new(),
            notices: BTreeMap::new(),
        });
        let mut tab = crate::tui::tests::codex_session_stub("Ask continuation chat");
        tab.session_id = session_id;
        tab.harness = InteractiveHarness::Codex;
        apply_inline_test_progress(&mut tab.progress, entries(), subagent.clone());
        let _tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(tab)));
        app.interactive_sessions = vec![record];
        app.recent_tasks = vec![ask_run];
        app.open_core_tab(MainView::Dashboard);
        let selection = TaskCardSelection::Recent(ask_task_id);
        assert_inline_dashboard_progress_hides_border_counts(
            &mut app,
            160,
            50,
            selection,
            TestInlinePlacement::Right,
            "1/2",
            None,
        );
        assert_inline_dashboard_progress_hides_border_counts(
            &mut app,
            56,
            50,
            selection,
            TestInlinePlacement::Below,
            "1/2",
            None,
        );

        // Standalone running interactive chat.
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let mut app = TuiApp::new(root.clone()).unwrap();
        app.onboarding = None;
        app.set_side_panel_visible(false);
        app.dashboard_tasks_mode = DashboardTasksMode::ExpandedProgress;
        let record = dashboard_test_interactive_session(
            &root,
            InteractiveHarness::Antigravity,
            "Standalone running chat",
            InteractiveSessionStatus::Running,
        );
        let session_id = record.id;
        let mut tab = crate::tui::tests::codex_session_stub("Standalone running chat");
        tab.session_id = session_id;
        tab.harness = InteractiveHarness::Antigravity;
        apply_inline_test_progress(&mut tab.progress, entries(), subagent);
        let _tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(tab)));
        app.interactive_sessions = vec![record];
        app.open_core_tab(MainView::Dashboard);
        let selection = TaskCardSelection::Session(session_id);
        assert_inline_dashboard_progress_hides_border_counts(
            &mut app,
            160,
            50,
            selection,
            TestInlinePlacement::Right,
            "1/2",
            None,
        );
        assert_inline_dashboard_progress_hides_border_counts(
            &mut app,
            56,
            50,
            selection,
            TestInlinePlacement::Below,
            "1/2",
            None,
        );
    }

    #[test]
    fn dashboard_expanded_progress_stacked_below_scroll_keeps_border_counts_hidden() {
        use crate::agent_progress::{Entry, Status};

        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let mut app = TuiApp::new(root.clone()).unwrap();
        app.onboarding = None;
        app.set_side_panel_visible(false);
        app.dashboard_tasks_mode = DashboardTasksMode::ExpandedProgress;
        let first = dashboard_test_task(&root, "first running card", TaskStatus::Running);
        let second = dashboard_test_task(&root, "second running card", TaskStatus::Running);
        let first_key = insert_dashboard_test_active(&mut app, &first, ActiveTaskPhase::Running);
        let second_key = insert_dashboard_test_active(&mut app, &second, ActiveTaskPhase::Running);
        app.recent_tasks = vec![first, second];
        let subagent = serde_json::json!({
            "title": "launch_subagent",
            "rawInput": {"name": "Alpha", "role": "explore"},
        });
        for key in [first_key, second_key] {
            let active = app.active_tasks.get_mut(&key).unwrap();
            apply_inline_test_progress(
                &mut active.progress,
                vec![
                    Entry {
                        text: "one".into(),
                        status: Status::Completed,
                    },
                    Entry {
                        text: "two".into(),
                        status: Status::Active,
                    },
                ],
                subagent.clone(),
            );
        }
        app.open_core_tab(MainView::Dashboard);
        let ordered = app.dashboard_cards();
        assert_eq!(ordered.len(), 2);
        let top_selection = ordered[0].selection;
        let clipped_selection = ordered[1].selection;
        app.selected_task_card = Some(top_selection);

        let mut found = false;
        for height in 12..=40u16 {
            app.selected_task_card = Some(top_selection);
            app.dashboard_scroll = 0;
            let buffer = render_dashboard_test_buffer(&mut app, 56, height);
            let cards = app.dashboard_cards();
            let Some(clipped_index) = cards
                .iter()
                .position(|card| card.selection == clipped_selection)
            else {
                continue;
            };
            let Some(top_index) = cards
                .iter()
                .position(|card| card.selection == top_selection)
            else {
                continue;
            };
            let Some((grid_area, grid)) = app
                .dashboard_frame_cache
                .dashboard_layout
                .as_ref()
                .map(|(area, layout)| (*area, Arc::clone(layout)))
            else {
                continue;
            };
            if grid.inline_progress_source(top_index).is_none() {
                continue;
            }
            if grid.inline_progress_source(clipped_index).is_none() {
                continue;
            }
            if grid
                .inline_progress_area(grid_area, clipped_index, app.dashboard_scroll)
                .is_some()
            {
                continue;
            }
            let Some(card_area) =
                app.layout
                    .main_content_hits
                    .iter()
                    .find_map(|hit| match &hit.kind {
                        MainContentHitKind::DashboardCard(selection)
                            if *selection == clipped_selection =>
                        {
                            Some(hit.area)
                        }
                        _ => None,
                    })
            else {
                continue;
            };
            let bottom_y = card_area.bottom() - 1;
            let bottom = dashboard_buffer_row_text(&buffer, bottom_y, card_area.x, card_area.width);
            if !bottom.contains("ctx 16%") {
                continue;
            }
            assert!(
                app.layout
                    .dashboard_inline_progress_hits
                    .iter()
                    .all(|hit| hit.selection != clipped_selection),
                "height {height}: {:?}",
                app.layout.dashboard_inline_progress_hits
            );
            assert!(!bottom.contains("1/2"), "height {height}: {bottom}");
            assert!(!bottom.contains("Agents"), "height {height}: {bottom}");
            assert!(!bottom.contains(" · "), "height {height}: {bottom}");
            for column in card_area.x..card_area.right() {
                assert!(
                    !buffer[(column, bottom_y)]
                        .modifier
                        .contains(Modifier::UNDERLINED),
                    "height {height}: unexpected underline at {column}: {bottom}"
                );
            }
            assert!(
                app.layout
                    .dashboard_progress_hits
                    .iter()
                    .all(|hit| hit.selection != clipped_selection),
                "height {height}: {:?}",
                app.layout.dashboard_progress_hits
            );
            found = true;
            break;
        }
        assert!(
            found,
            "no viewport height clipped the stacked companion panel offscreen"
        );
    }

    #[test]
    fn dashboard_expanded_progress_tiny_viewport_fallback_and_resize_close_popup() {
        use crate::agent_progress::{Entry, Status};

        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let (mut app, _run, task_key) = dashboard_expanded_test_app(&root, "tiny fallback");
        let subagent = serde_json::json!({
            "title": "launch_subagent",
            "rawInput": {"name": "Alpha", "role": "explore"},
        });
        apply_inline_test_progress(
            &mut app.active_tasks.get_mut(&task_key).unwrap().progress,
            vec![
                Entry {
                    text: "one".into(),
                    status: Status::Completed,
                },
                Entry {
                    text: "two".into(),
                    status: Status::Completed,
                },
                Entry {
                    text: "three".into(),
                    status: Status::Active,
                },
                Entry {
                    text: "four".into(),
                    status: Status::Pending,
                },
                Entry {
                    text: "five".into(),
                    status: Status::Pending,
                },
            ],
            subagent,
        );
        let selection = TaskCardSelection::Active(task_key);
        let source = DashboardProgressSource::ActiveTask(task_key);

        let mut tiny_viewport = None;
        for height in 8..=30u16 {
            let buffer = render_dashboard_test_buffer(&mut app, 56, height);
            let cards = app.dashboard_cards();
            let Some(index) = cards.iter().position(|card| card.selection == selection) else {
                continue;
            };
            let Some((_grid_area, grid)) = app
                .dashboard_frame_cache
                .dashboard_layout
                .as_ref()
                .map(|(area, layout)| (*area, Arc::clone(layout)))
            else {
                continue;
            };
            if grid.inline_progress_source(index).is_some() {
                continue;
            }
            if !app.layout.dashboard_inline_progress_hits.is_empty() {
                continue;
            }
            let Some(card_area) =
                app.layout
                    .main_content_hits
                    .iter()
                    .find_map(|hit| match &hit.kind {
                        MainContentHitKind::DashboardCard(hit_selection)
                            if *hit_selection == selection =>
                        {
                            Some(hit.area)
                        }
                        _ => None,
                    })
            else {
                continue;
            };
            let bottom = dashboard_buffer_row_text(
                &buffer,
                card_area.bottom() - 1,
                card_area.x,
                card_area.width,
            );
            if !bottom.contains("2/5") || !bottom.contains("Agents 1") {
                continue;
            }
            assert!(
                app.layout.dashboard_progress_hits.len() == 2,
                "height {height}: {:?}",
                app.layout.dashboard_progress_hits
            );
            tiny_viewport = Some((height, buffer));
            break;
        }
        let (tiny_height, tiny_buffer) =
            tiny_viewport.expect("tiny viewport without inline panel placement");
        let card_area = dashboard_card_hit_area(&app, selection);
        let bottom = dashboard_buffer_row_text(
            &tiny_buffer,
            card_area.bottom() - 1,
            card_area.x,
            card_area.width,
        );
        assert!(bottom.contains("2/5"), "height {tiny_height}: {bottom}");
        assert!(
            bottom.contains("Agents 1"),
            "height {tiny_height}: {bottom}"
        );
        assert!(bottom.contains("ctx 16%"), "height {tiny_height}: {bottom}");
        let hits = app.layout.dashboard_progress_hits.clone();
        let checklist_hit = hits
            .iter()
            .find(|hit| hit.reading == DashboardProgressReading::Checklist)
            .copied()
            .expect("checklist hit");
        let agents_hit = hits
            .iter()
            .find(|hit| hit.reading == DashboardProgressReading::Agents)
            .copied()
            .expect("agents hit");
        for hit in [checklist_hit, agents_hit] {
            for dx in 0..hit.area.width {
                assert!(
                    tiny_buffer[(hit.area.x + dx, hit.area.y)]
                        .modifier
                        .contains(Modifier::UNDERLINED),
                    "height {tiny_height}: {:?}",
                    hit.reading
                );
            }
        }
        app.handle_mouse_event(dashboard_mouse_event(
            MouseEventKind::Down(MouseButton::Left),
            agents_hit.area.x,
            agents_hit.area.y,
        ));
        assert!(
            app.dashboard_progress_dialog
                .as_ref()
                .is_some_and(|dialog| dialog.target.source == source),
            "tiny fallback reading opens anchored popup"
        );

        // Resizing until the inline panel fits places it and closes the popup.
        let buffer = render_dashboard_test_buffer(&mut app, 160, 50);
        assert!(app.dashboard_progress_dialog.is_none());
        assert_eq!(app.layout.dashboard_inline_progress_hits.len(), 1);
        assert!(
            app.layout.dashboard_progress_hits.is_empty(),
            "{:?}",
            app.layout.dashboard_progress_hits
        );
        let card_area = dashboard_card_hit_area(&app, selection);
        let bottom = dashboard_buffer_row_text(
            &buffer,
            card_area.bottom() - 1,
            card_area.x,
            card_area.width,
        );
        assert!(!bottom.contains("2/5"), "{bottom}");
        assert!(!bottom.contains("Agents"), "{bottom}");
        assert!(!bottom.contains(" · "), "{bottom}");
        assert!(bottom.contains("ctx 16%"), "{bottom}");
        for column in card_area.x..card_area.right() {
            assert!(
                !buffer[(column, card_area.bottom() - 1)]
                    .modifier
                    .contains(Modifier::UNDERLINED),
                "unexpected underline at {column}: {bottom}"
            );
        }
    }

    #[test]
    fn dashboard_expanded_progress_mode_switch_clears_anchored_popup() {
        use crate::agent_progress::{Entry, Status};

        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let mut app = TuiApp::new(root.clone()).unwrap();
        app.onboarding = None;
        app.set_side_panel_visible(false);
        let run = dashboard_test_task(&root, "mode switch card", TaskStatus::Running);
        let task_key = insert_dashboard_test_active(&mut app, &run, ActiveTaskPhase::Running);
        app.recent_tasks = vec![run];
        let subagent = serde_json::json!({
            "title": "launch_subagent",
            "rawInput": {"name": "Alpha", "role": "explore"},
        });
        apply_inline_test_progress(
            &mut app.active_tasks.get_mut(&task_key).unwrap().progress,
            vec![
                Entry {
                    text: "one".into(),
                    status: Status::Completed,
                },
                Entry {
                    text: "two".into(),
                    status: Status::Active,
                },
            ],
            subagent,
        );
        app.open_core_tab(MainView::Dashboard);
        let selection = TaskCardSelection::Active(task_key);
        let buffer = render_dashboard_test_buffer(&mut app, 140, 50);
        assert!(app.layout.dashboard_inline_progress_hits.is_empty());
        let card_area = dashboard_card_hit_area(&app, selection);
        let bottom = dashboard_buffer_row_text(
            &buffer,
            card_area.bottom() - 1,
            card_area.x,
            card_area.width,
        );
        assert!(bottom.contains("1/2"), "{bottom}");
        assert!(bottom.contains("Agents 1"), "{bottom}");
        let hit = app
            .layout
            .dashboard_progress_hits
            .iter()
            .find(|hit| hit.reading == DashboardProgressReading::Agents)
            .copied()
            .expect("agents reading");
        app.handle_mouse_event(dashboard_mouse_event(
            MouseEventKind::Down(MouseButton::Left),
            hit.area.x,
            hit.area.y,
        ));
        assert!(app.dashboard_progress_dialog.is_some());

        app.set_dashboard_tasks_mode(DashboardTasksMode::ExpandedProgress);
        assert_eq!(
            app.dashboard_tasks_mode,
            DashboardTasksMode::ExpandedProgress
        );
        assert!(app.dashboard_progress_dialog.is_none());

        let buffer = render_dashboard_test_buffer(&mut app, 140, 50);
        assert_eq!(app.layout.dashboard_inline_progress_hits.len(), 1);
        assert!(
            app.layout.dashboard_progress_hits.is_empty(),
            "{:?}",
            app.layout.dashboard_progress_hits
        );
        let card_area = dashboard_card_hit_area(&app, selection);
        let bottom = dashboard_buffer_row_text(
            &buffer,
            card_area.bottom() - 1,
            card_area.x,
            card_area.width,
        );
        assert!(!bottom.contains("1/2"), "{bottom}");
        assert!(!bottom.contains("Agents"), "{bottom}");
        assert!(!bottom.contains(" · "), "{bottom}");
        assert!(bottom.contains("ctx 16%"), "{bottom}");
        for column in card_area.x..card_area.right() {
            assert!(
                !buffer[(column, card_area.bottom() - 1)]
                    .modifier
                    .contains(Modifier::UNDERLINED),
                "unexpected underline at {column}: {bottom}"
            );
        }
    }

    #[test]
    fn dashboard_expanded_progress_right_centers_smaller_panel_including_odd_3_row_even_card() {
        use crate::agent_progress::{Entry, Status};
        use crate::artifacts::StepStatus;

        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let mut app = TuiApp::new(root.clone()).unwrap();
        app.onboarding = None;
        app.set_side_panel_visible(false);
        app.dashboard_tasks_mode = DashboardTasksMode::ExpandedProgress;
        let mut run = plan_review_test_run(&root, &["plan", "implement"]);
        run.metadata.status = TaskStatus::Running;
        run.metadata.steps[0].status = StepStatus::Completed;
        run.metadata.steps[0].started_at = Some(OffsetDateTime::UNIX_EPOCH);
        run.metadata.steps[0].completed_at =
            Some(OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(12));
        let task_key = insert_dashboard_test_active(&mut app, &run, ActiveTaskPhase::Running);
        app.recent_tasks = vec![run];
        app.active_tasks
            .get_mut(&task_key)
            .unwrap()
            .progress
            .entries = vec![Entry {
            text: "single item".into(),
            status: Status::Active,
        }];
        app.open_core_tab(MainView::Dashboard);
        let selection = TaskCardSelection::Active(task_key);

        let buffer = render_dashboard_test_buffer(&mut app, 160, 50);
        let card_area = dashboard_card_hit_area(&app, selection);
        let hit = app.layout.dashboard_inline_progress_hits[0];
        assert_eq!(
            card_area.height % 2,
            0,
            "expected even card height: {card_area:?}"
        );
        assert_eq!(hit.area.height, 3, "expected 3-row panel: {:?}", hit.area);
        assert_eq!(hit.area.x, card_area.right() + 1);
        assert_eq!(
            hit.area.y,
            card_area.y + centered_pair_offset(card_area.height, hit.area.height)
        );
        let center_y = card_area.y + card_area.height / 2;
        assert_eq!(center_y, hit.area.y + hit.area.height / 2);
        assert_eq!(
            center_y,
            hit.area.y + 1,
            "arrow hits middle row, not border corner"
        );
        assert_eq!(buffer[(card_area.right(), center_y)].symbol(), "←");

        app.icon_mode = IconMode::Ascii;
        let buffer = render_dashboard_test_buffer(&mut app, 160, 50);
        let card_area = dashboard_card_hit_area(&app, selection);
        let hit = app.layout.dashboard_inline_progress_hits[0];
        assert_eq!(hit.area.height, 3);
        let center_y = card_area.y + card_area.height / 2;
        assert_eq!(center_y, hit.area.y + 1);
        assert_eq!(buffer[(card_area.right(), center_y)].symbol(), "<");

        // Clicking inside the centered panel selects the card, and clicking a
        // subagent toggle on a smaller right-centered panel toggles in place.
        app.icon_mode = IconMode::Unicode;
        let long_task = format!("{} smaller-right-tail", "word ".repeat(24));
        {
            let active = app.active_tasks.get_mut(&task_key).unwrap();
            active.progress.entries.clear();
            let tool = serde_json::json!({
                "title": "launch_subagent",
                "rawInput": {
                    "name": "Alpha",
                    "role": "explore",
                    "prompt": long_task,
                },
            });
            active
                .progress
                .apply(crate::agent_progress::acp_tool("call", &tool, false).unwrap());
        }
        let source = DashboardProgressSource::ActiveTask(task_key);
        let _buffer = render_dashboard_test_buffer(&mut app, 160, 50);
        let card_area = dashboard_card_hit_area(&app, selection);
        let hit = app.layout.dashboard_inline_progress_hits[0];
        assert!(
            hit.area.height < card_area.height,
            "panel {:?} card {:?}",
            hit.area,
            card_area
        );
        assert_eq!(
            hit.area.y,
            card_area.y + centered_pair_offset(card_area.height, hit.area.height)
        );
        let toggle = app
            .dashboard_inline_progress_views
            .get(&source)
            .unwrap()
            .view
            .toggles[0]
            .1;
        app.selected_task_card = Some(TaskCardSelection::Session(Uuid::new_v4()));
        app.handle_mouse_event(dashboard_mouse_event(
            MouseEventKind::Down(MouseButton::Left),
            hit.area.x + 2,
            hit.area.y + 2,
        ));
        assert_eq!(app.selected_task_card, Some(selection));
        assert_eq!(app.focus_pane, FocusPane::Main);
        assert_eq!(app.dashboard_focus, DashboardFocus::Timeline);

        app.handle_mouse_event(dashboard_mouse_event(
            MouseEventKind::Down(MouseButton::Left),
            toggle.x,
            toggle.y,
        ));
        assert!(app.dashboard_progress_dialog.is_none());
        assert!(
            app.dashboard_inline_progress_views
                .get(&source)
                .unwrap()
                .view
                .expanded
                .contains("call/0")
        );
    }

    #[test]
    fn dashboard_expanded_progress_right_centers_card_beside_taller_panel_and_toggles_smoothly() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let (mut app, _run, task_key) = dashboard_expanded_test_app(&root, "right toggle center");
        let long_task = format!("{} expanded-right-tail", "word ".repeat(140));
        {
            let active = app.active_tasks.get_mut(&task_key).unwrap();
            let tool = serde_json::json!({
                "title": "launch_subagent",
                "rawInput": {
                    "name": "Alpha",
                    "role": "explore",
                    "prompt": long_task,
                },
            });
            active
                .progress
                .apply(crate::agent_progress::acp_tool("call", &tool, false).unwrap());
        }
        let source = DashboardProgressSource::ActiveTask(task_key);
        let selection = TaskCardSelection::Active(task_key);

        // Collapsed: panel is shorter than the card, so the panel centers vertically.
        let buffer_before = render_dashboard_test_buffer(&mut app, 160, 50);
        let card_before = dashboard_card_hit_area(&app, selection);
        let hit_before = app.layout.dashboard_inline_progress_hits[0];
        let row_top = card_before.y;
        assert!(
            hit_before.area.height < card_before.height,
            "collapsed panel {:?} card {:?}",
            hit_before.area,
            card_before
        );
        assert_eq!(
            hit_before.area.y,
            card_before.y + centered_pair_offset(card_before.height, hit_before.area.height)
        );
        let center_before = card_before.y + card_before.height / 2;
        assert_eq!(
            center_before,
            hit_before.area.y + hit_before.area.height / 2
        );
        assert_eq!(
            buffer_before[(card_before.right(), center_before)].symbol(),
            "←"
        );

        let toggle_expand = app
            .dashboard_inline_progress_views
            .get(&source)
            .unwrap()
            .view
            .toggles[0]
            .1;
        app.handle_mouse_event(dashboard_mouse_event(
            MouseEventKind::Down(MouseButton::Left),
            toggle_expand.x,
            toggle_expand.y,
        ));

        // Expanded: panel grows taller than the card at the exact same width,
        // shifting the card down to center beside the taller panel.
        let buffer_after = render_dashboard_test_buffer(&mut app, 160, 50);
        let card_after = dashboard_card_hit_area(&app, selection);
        let hit_after = app.layout.dashboard_inline_progress_hits[0];
        assert_eq!(hit_after.area.width, hit_before.area.width);
        assert!(
            hit_after.area.height > card_after.height,
            "expanded panel {:?} card {:?}",
            hit_after.area,
            card_after
        );
        assert_eq!(hit_after.area.y, row_top);
        assert_eq!(
            card_after.y,
            hit_after.area.y + centered_pair_offset(hit_after.area.height, card_after.height)
        );
        let center_after = card_after.y + card_after.height / 2;
        assert_eq!(center_after, hit_after.area.y + hit_after.area.height / 2);
        assert_eq!(
            buffer_after[(card_after.right(), center_after)].symbol(),
            "←"
        );

        // Collapsing returns smoothly to the original centered-panel geometry.
        let toggle_collapse = app
            .dashboard_inline_progress_views
            .get(&source)
            .unwrap()
            .view
            .toggles[0]
            .1;
        app.handle_mouse_event(dashboard_mouse_event(
            MouseEventKind::Down(MouseButton::Left),
            toggle_collapse.x,
            toggle_collapse.y,
        ));
        let _buffer_collapsed = render_dashboard_test_buffer(&mut app, 160, 50);
        let card_collapsed = dashboard_card_hit_area(&app, selection);
        let hit_collapsed = app.layout.dashboard_inline_progress_hits[0];
        assert_eq!(card_collapsed, card_before);
        assert_eq!(hit_collapsed.area, hit_before.area);
    }

    #[test]
    fn dashboard_expanded_progress_below_centers_narrower_panel_at_content_width() {
        use crate::agent_progress::{Entry, Status};

        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let (mut app, _run, task_key) = dashboard_expanded_test_app(&root, "below narrower panel");
        app.active_tasks
            .get_mut(&task_key)
            .unwrap()
            .progress
            .entries = vec![Entry {
            text: "ok".into(),
            status: Status::Active,
        }];
        let selection = TaskCardSelection::Active(task_key);

        let buffer = render_dashboard_test_buffer(&mut app, 56, 50);
        let card_area = dashboard_card_hit_area(&app, selection);
        let hit = app.layout.dashboard_inline_progress_hits[0];
        let preferred_width = app.active_tasks[&task_key]
            .progress
            .inline_preferred_width(app.icon_mode, app.palette);
        assert_eq!(hit.area.width, preferred_width);
        assert!(
            hit.area.width < card_area.width,
            "narrow panel should not stretch to card width: panel {:?} card {:?}",
            hit.area,
            card_area
        );
        assert_eq!(hit.area.y, card_area.bottom() + 1);
        assert_eq!(
            hit.area.x,
            card_area.x + centered_pair_offset(card_area.width, hit.area.width)
        );
        let center_x = card_area.x + card_area.width / 2;
        assert_eq!(center_x, hit.area.x + hit.area.width / 2);
        assert_eq!(buffer[(center_x, card_area.bottom())].symbol(), "↑");

        app.icon_mode = IconMode::Ascii;
        let buffer = render_dashboard_test_buffer(&mut app, 56, 50);
        let card_area = dashboard_card_hit_area(&app, selection);
        let hit = app.layout.dashboard_inline_progress_hits[0];
        let preferred_width = app.active_tasks[&task_key]
            .progress
            .inline_preferred_width(app.icon_mode, app.palette);
        assert_eq!(hit.area.width, preferred_width);
        assert!(hit.area.width < card_area.width);
        assert_eq!(
            hit.area.x,
            card_area.x + centered_pair_offset(card_area.width, hit.area.width)
        );
        let center_x = card_area.x + card_area.width / 2;
        assert_eq!(center_x, hit.area.x + hit.area.width / 2);
        assert_eq!(buffer[(center_x, card_area.bottom())].symbol(), "^");
    }

    #[test]
    fn dashboard_expanded_progress_below_centers_card_above_wider_panel_and_preserves_navigation() {
        use crate::agent_progress::{Entry, Progress, Status};

        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let mut app = TuiApp::new(root.clone()).unwrap();
        app.onboarding = None;
        app.set_side_panel_visible(false);
        app.dashboard_tasks_mode = DashboardTasksMode::ExpandedProgress;
        let first = dashboard_test_task(&root, "short", TaskStatus::Running);
        let second = dashboard_test_task(&root, "second card", TaskStatus::Running);
        let first_key = insert_dashboard_test_active(&mut app, &first, ActiveTaskPhase::Running);
        let second_key = insert_dashboard_test_active(&mut app, &second, ActiveTaskPhase::Running);
        app.recent_tasks = vec![first, second];
        app.active_tasks
            .get_mut(&first_key)
            .unwrap()
            .progress
            .entries = vec![Entry {
            text: "wide progress entry description spanning beyond card width".into(),
            status: Status::Active,
        }];
        app.open_core_tab(MainView::Dashboard);
        let cards = app.dashboard_cards();
        let first_selection = TaskCardSelection::Active(first_key);
        let second_selection = TaskCardSelection::Active(second_key);
        let first_card = cards
            .iter()
            .find(|card| card.selection == first_selection)
            .unwrap();
        let card_width = dashboard_card_outer_width(first_card, 1000, IconMode::Unicode);
        let preferred_width = app.active_tasks[&first_key]
            .progress
            .inline_preferred_width(IconMode::Unicode, app.palette);
        assert!(
            preferred_width > card_width,
            "preferred {preferred_width} card {card_width}"
        );
        // Choose a viewport wide enough for the wider bottom panel while leaving
        // less than DASHBOARD_INLINE_PROGRESS_MIN_SIDE_WIDTH beside the card.
        let grid_width = card_width + DASHBOARD_INLINE_PROGRESS_MIN_SIDE_WIDTH;
        let terminal_width = grid_width + ACTIVITY_RAIL_WIDTH + 6;
        assert!(preferred_width <= grid_width);

        let buffer = render_dashboard_test_buffer(&mut app, terminal_width, 50);
        let card_area = dashboard_card_hit_area(&app, first_selection);
        let hit = app
            .layout
            .dashboard_inline_progress_hits
            .iter()
            .find(|hit| hit.selection == first_selection)
            .copied()
            .expect("below panel for first card");
        assert_eq!(hit.area.width, preferred_width);
        assert!(hit.area.width > card_area.width);
        assert_eq!(hit.area.y, card_area.bottom() + 1);
        assert_eq!(
            card_area.x,
            hit.area.x + centered_pair_offset(hit.area.width, card_area.width)
        );
        let center_x = card_area.x + card_area.width / 2;
        assert_eq!(center_x, hit.area.x + hit.area.width / 2);
        assert_eq!(buffer[(center_x, card_area.bottom())].symbol(), "↑");

        app.icon_mode = IconMode::Ascii;
        let buffer = render_dashboard_test_buffer(&mut app, terminal_width, 50);
        let card_area = dashboard_card_hit_area(&app, first_selection);
        let hit = app
            .layout
            .dashboard_inline_progress_hits
            .iter()
            .find(|hit| hit.selection == first_selection)
            .copied()
            .expect("below panel in ASCII mode");
        assert!(hit.area.width > card_area.width);
        assert_eq!(
            card_area.x,
            hit.area.x + centered_pair_offset(hit.area.width, card_area.width)
        );
        let center_x = card_area.x + card_area.width / 2;
        assert_eq!(center_x, hit.area.x + hit.area.width / 2);
        assert_eq!(buffer[(center_x, card_area.bottom())].symbol(), "^");

        // Verify card_centers() tracks the centered card and Up/Down navigation works.
        app.icon_mode = IconMode::Unicode;
        let _ = render_dashboard_test_buffer(&mut app, terminal_width, 50);
        let (grid_area, grid) = app
            .dashboard_frame_cache
            .dashboard_layout
            .as_ref()
            .map(|(area, layout)| (*area, Arc::clone(layout)))
            .unwrap();
        let ordered = app.dashboard_cards();
        let first_idx = ordered
            .iter()
            .position(|card| card.selection == first_selection)
            .unwrap();
        let first_rect = grid.card_area(grid_area, first_idx, 0).unwrap();
        assert_eq!(
            grid.card_centers()[first_idx],
            first_rect.x - grid_area.x + first_rect.width / 2
        );
        let second_card_area = dashboard_card_hit_area(&app, second_selection);
        let (top_sel, bottom_sel) = if card_area.y < second_card_area.y {
            (first_selection, second_selection)
        } else {
            (second_selection, first_selection)
        };
        app.selected_task_card = Some(top_sel);
        let (app_tx, log_tx) = (mpsc::unbounded_channel().0, mpsc::unbounded_channel().0);
        app.handle_key(
            KeyEvent::new(KeyCode::Down, KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
        assert_eq!(app.selected_task_card, Some(bottom_sel));
        app.handle_key(
            KeyEvent::new(KeyCode::Up, KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
        assert_eq!(app.selected_task_card, Some(top_sel));

        // Verify row_width accounting when a wider bottom panel shares a row
        // with a sibling card: the sibling starts after the wider panel without
        // overlapping or double-counting the card's centering offset.
        let mut wide_card = first_card.clone();
        wide_card.status = "S".repeat(32);
        let mut sibling_card = first_card.clone();
        sibling_card.selection = TaskCardSelection::Recent(Uuid::from_u128(99));
        sibling_card.task_id = Some(Uuid::from_u128(99));
        sibling_card.name = "B".into();
        sibling_card.status = "ok".into();
        sibling_card.aggregate_metadata.parts.clear();
        sibling_card.aggregate_metadata.compactions = 0;
        sibling_card.actions.clear();
        sibling_card.steps.clear();
        let wide_card_w = dashboard_card_outer_width(&wide_card, 1000, IconMode::Unicode);
        let sibling_w = dashboard_card_outer_width(&sibling_card, 1000, IconMode::Unicode);
        assert_eq!(sibling_w, DASHBOARD_CARD_MIN_WIDTH);
        let inline_w = wide_card_w + 2;
        let row_area_w = inline_w + DASHBOARD_CARD_GAP + sibling_w;
        assert!(
            row_area_w
                .saturating_sub(wide_card_w)
                .saturating_sub(DASHBOARD_INLINE_PROGRESS_GAP)
                < DASHBOARD_INLINE_PROGRESS_MIN_SIDE_WIDTH
        );
        let progress = Progress {
            entries: vec![Entry {
                text: "x".repeat(usize::from(inline_w)),
                status: Status::Active,
            }],
            ..Default::default()
        };
        let specs = vec![
            Some(DashboardInlineProgressSpec {
                source: DashboardProgressSource::ActiveTask(1),
                preferred_width: inline_w,
                progress: progress.clone(),
                expanded: BTreeSet::new(),
            }),
            None,
        ];
        let area = Rect::new(0, 0, row_area_w, 40);
        let grid = DashboardGridLayout::new(
            area,
            &[wide_card.clone(), sibling_card],
            IconMode::Unicode,
            ThemePalette::default(),
            false,
            &specs,
        );
        assert_eq!(grid.card_rows, vec![0, 0]);
        assert_eq!(
            grid.placement_orientation(0),
            Some(DashboardInlineProgressOrientation::Below)
        );
        let card0 = grid.card_area(area, 0, 0).unwrap();
        let inline0 = grid.inline_progress_area(area, 0, 0).unwrap();
        let card1 = grid.card_area(area, 1, 0).unwrap();
        assert_eq!(inline0.x, 0);
        assert_eq!(inline0.width, inline_w);
        assert_eq!(card0.x, centered_pair_offset(inline0.width, card0.width));
        assert!(card0.x > 0);
        assert_eq!(card1.x, inline0.right() + DASHBOARD_CARD_GAP);
        assert_eq!(card1.right(), area.right());

        // Verify Below panel width clamps to DASHBOARD_CARD_MAX_WIDTH.min(area.width).
        let huge_card = {
            let mut card = wide_card;
            card.status = "C".repeat(92);
            card
        };
        let huge_w = dashboard_card_outer_width(&huge_card, 140, IconMode::Unicode);
        assert!(
            huge_w > 100 && huge_w < DASHBOARD_CARD_MAX_WIDTH,
            "huge_w={huge_w}"
        );
        let huge_area = Rect::new(0, 0, 140, 40);
        let huge_specs = vec![Some(DashboardInlineProgressSpec {
            source: DashboardProgressSource::ActiveTask(1),
            preferred_width: 150,
            progress,
            expanded: BTreeSet::new(),
        })];
        let huge_grid = DashboardGridLayout::new(
            huge_area,
            &[huge_card],
            IconMode::Unicode,
            ThemePalette::default(),
            false,
            &huge_specs,
        );
        let huge_card_rect = huge_grid.card_area(huge_area, 0, 0).unwrap();
        let huge_inline = huge_grid.inline_progress_area(huge_area, 0, 0).unwrap();
        assert_eq!(huge_inline.width, DASHBOARD_CARD_MAX_WIDTH);
        assert_eq!(
            huge_card_rect.x,
            huge_inline.x + centered_pair_offset(huge_inline.width, huge_card_rect.width)
        );
    }

    #[test]
    fn dashboard_expanded_progress_wide_row_keeps_sibling_top_aligned() {
        use crate::agent_progress::{Entry, Status};

        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let mut app = TuiApp::new(root.clone()).unwrap();
        app.onboarding = None;
        app.set_side_panel_visible(false);
        app.dashboard_tasks_mode = DashboardTasksMode::ExpandedProgress;
        let paired = dashboard_test_task(&root, "paired tall card", TaskStatus::Running);
        let sibling = dashboard_test_task(&root, "sibling card", TaskStatus::Running);
        let paired_key = insert_dashboard_test_active(&mut app, &paired, ActiveTaskPhase::Running);
        let sibling_key =
            insert_dashboard_test_active(&mut app, &sibling, ActiveTaskPhase::Running);
        app.recent_tasks = vec![paired, sibling];
        app.active_tasks
            .get_mut(&paired_key)
            .unwrap()
            .progress
            .entries = (0..24)
            .map(|index| Entry {
                text: format!("item {index:02}"),
                status: if index == 0 {
                    Status::Active
                } else {
                    Status::Pending
                },
            })
            .collect();
        app.open_core_tab(MainView::Dashboard);

        let _buffer = render_dashboard_test_buffer(&mut app, 200, 50);
        let paired_sel = TaskCardSelection::Active(paired_key);
        let sibling_sel = TaskCardSelection::Active(sibling_key);
        let paired_card = dashboard_card_hit_area(&app, paired_sel);
        let sibling_card = dashboard_card_hit_area(&app, sibling_sel);
        let inline = app
            .layout
            .dashboard_inline_progress_hits
            .iter()
            .find(|hit| hit.selection == paired_sel)
            .copied()
            .expect("taller inline panel");
        let (_, grid) = app.dashboard_frame_cache.dashboard_layout.as_ref().unwrap();
        assert_eq!(grid.card_rows[0], grid.card_rows[1], "same grid row");
        assert!(inline.area.height > paired_card.height);
        assert_eq!(
            sibling_card.y, inline.area.y,
            "sibling stays top-aligned at row top"
        );
        assert_eq!(
            paired_card.y,
            inline.area.y + centered_pair_offset(inline.area.height, paired_card.height)
        );
        assert!(paired_card.y > sibling_card.y);
    }

    #[test]
    fn dashboard_expanded_progress_short_pane_and_bottom_clipped_scroll_edge_cases() {
        use crate::agent_progress::{Entry, Status};
        use crate::artifacts::StepStatus;

        // Short pane (area.height < card_height): smaller right panel stays
        // visible and centers against the visible card height.
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let mut app = TuiApp::new(root.clone()).unwrap();
        app.onboarding = None;
        app.set_side_panel_visible(false);
        app.dashboard_tasks_mode = DashboardTasksMode::ExpandedProgress;
        let mut run = plan_review_test_run(&root, &["plan", "implement"]);
        run.metadata.status = TaskStatus::Running;
        run.metadata.steps[0].status = StepStatus::Completed;
        run.metadata.steps[0].started_at = Some(OffsetDateTime::UNIX_EPOCH);
        run.metadata.steps[0].completed_at =
            Some(OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(10));
        let task_key = insert_dashboard_test_active(&mut app, &run, ActiveTaskPhase::Running);
        app.recent_tasks = vec![run];
        app.active_tasks
            .get_mut(&task_key)
            .unwrap()
            .progress
            .entries = vec![Entry {
            text: "short pane item".into(),
            status: Status::Active,
        }];
        app.open_core_tab(MainView::Dashboard);
        let selection = TaskCardSelection::Active(task_key);

        // Direct grid test without section headings: pane height 5 < 8-row card
        // keeps the 3-row panel visible and centered against the 5-row slice.
        let cards = app.dashboard_cards();
        let card_width = dashboard_card_outer_width(&cards[0], 160, IconMode::Unicode);
        let full_card_height =
            dashboard_card_outer_height(&cards[0], card_width, IconMode::Unicode);
        assert_eq!(full_card_height, 8);
        let short_specs = app.dashboard_inline_progress_specs(&cards);
        let short_area = Rect::new(0, 0, 160, 5);
        let short_grid = DashboardGridLayout::new(
            short_area,
            &cards,
            IconMode::Unicode,
            app.palette,
            false,
            &short_specs,
        );
        let short_card = short_grid.card_area(short_area, 0, 0).unwrap();
        let short_inline = short_grid.inline_progress_area(short_area, 0, 0).unwrap();
        assert_eq!(short_card.height, 5);
        assert_eq!(short_inline.height, 3);
        assert!(short_inline.bottom() <= short_card.bottom());
        assert_eq!(
            short_inline.y,
            short_card.y + centered_pair_offset(short_card.height, short_inline.height)
        );
        assert_eq!(
            short_card.y + short_card.height / 2,
            short_inline.y + short_inline.height / 2
        );

        // Full TUI render at a short terminal height whose inner grid height is
        // 5 (1-row Active heading + 4 visible card rows, shorter than the 8-row
        // card) keeps the 3-row panel visible and centered with its arrow.
        let mut short_pane_verified = false;
        for height in 8..=30u16 {
            let buffer = render_dashboard_test_buffer(&mut app, 160, height);
            let Some((grid_area, _)) = app.dashboard_frame_cache.dashboard_layout.as_ref() else {
                continue;
            };
            if grid_area.height != 5 {
                continue;
            }
            let card_area = dashboard_card_hit_area(&app, selection);
            assert_eq!(app.layout.dashboard_inline_progress_hits.len(), 1);
            let hit = app.layout.dashboard_inline_progress_hits[0];
            assert_eq!(card_area.height, 4);
            assert!(card_area.height < full_card_height);
            assert_eq!(hit.area.height, 3);
            assert!(hit.area.bottom() <= card_area.bottom());
            assert_eq!(
                hit.area.y,
                card_area.y + centered_pair_offset(card_area.height, hit.area.height)
            );
            let center_y = card_area.y + card_area.height / 2;
            assert_eq!(center_y, hit.area.y + hit.area.height / 2);
            assert_eq!(buffer[(card_area.right(), center_y)].symbol(), "←");
            short_pane_verified = true;
            break;
        }
        assert!(
            short_pane_verified,
            "expected a short terminal height with 5-row inner grid height"
        );

        // Bottom-clipped scroll: when a row with a vertically centered card
        // beside a taller panel is partially visible at the bottom such that
        // the panel starts on-screen but the card is clipped off-screen, no
        // orphaned panel renders.
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let mut app = TuiApp::new(root.clone()).unwrap();
        app.onboarding = None;
        app.set_side_panel_visible(false);
        app.dashboard_tasks_mode = DashboardTasksMode::ExpandedProgress;
        let first = dashboard_test_task(&root, "top row card", TaskStatus::Running);
        let second = dashboard_test_task(&root, "bottom row tall card", TaskStatus::Running);
        let first_key = insert_dashboard_test_active(&mut app, &first, ActiveTaskPhase::Running);
        let second_key = insert_dashboard_test_active(&mut app, &second, ActiveTaskPhase::Running);
        app.recent_tasks = vec![first, second];
        for key in [first_key, second_key] {
            app.active_tasks.get_mut(&key).unwrap().progress.entries = (0..24)
                .map(|index| Entry {
                    text: format!("scroll clip entry {index:02}"),
                    status: if index == 0 {
                        Status::Active
                    } else {
                        Status::Pending
                    },
                })
                .collect();
        }
        app.open_core_tab(MainView::Dashboard);
        let ordered = app.dashboard_cards();
        let top_sel = ordered[0].selection;
        let bottom_sel = ordered[1].selection;

        let mut verified = false;
        for height in 10..=55u16 {
            app.selected_task_card = Some(top_sel);
            app.dashboard_scroll = 0;
            let _buffer = render_dashboard_test_buffer(&mut app, 96, height);
            let Some((grid_area, grid)) = app
                .dashboard_frame_cache
                .dashboard_layout
                .as_ref()
                .map(|(area, layout)| (*area, Arc::clone(layout)))
            else {
                continue;
            };
            let cards = app.dashboard_cards();
            let bottom_idx = cards
                .iter()
                .position(|card| card.selection == bottom_sel)
                .unwrap();
            if grid.placement_orientation(bottom_idx)
                != Some(DashboardInlineProgressOrientation::Right)
            {
                continue;
            }
            let sticky = grid
                .sticky_heading_section(&cards, app.dashboard_scroll, grid_area.height)
                .is_some();
            let content_area = dashboard_grid_content_area(grid_area, sticky);
            if grid
                .inline_progress_area(content_area, bottom_idx, app.dashboard_scroll)
                .is_some()
                && grid
                    .card_area(content_area, bottom_idx, app.dashboard_scroll)
                    .is_none()
            {
                assert!(
                    app.layout.main_content_hits.iter().all(|hit| {
                        !matches!(hit.kind, MainContentHitKind::DashboardCard(sel) if sel == bottom_sel)
                    }),
                    "height {height}: card should be clipped out"
                );
                assert!(
                    app.layout
                        .dashboard_inline_progress_hits
                        .iter()
                        .all(|hit| hit.selection != bottom_sel),
                    "height {height}: orphaned inline panel rendered: {:?}",
                    app.layout.dashboard_inline_progress_hits
                );
                verified = true;
                break;
            }
        }
        assert!(
            verified,
            "expected a viewport height where row 1's taller panel starts on screen while its centered card is clipped out"
        );
    }

    #[test]
    fn dashboard_expanded_progress_centered_layouts_repaint_is_disk_free() {
        use crate::agent_progress::{Entry, Status};

        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let (mut app, _run, task_key) = dashboard_expanded_test_app(&root, "short");
        let selection = TaskCardSelection::Active(task_key);

        let _guard = crate::tui::guarded_fs::forbid_io();

        // Centered right (shorter panel) — cold & warm repaints.
        app.active_tasks
            .get_mut(&task_key)
            .unwrap()
            .progress
            .entries = vec![Entry {
            text: "one".into(),
            status: Status::Active,
        }];
        for _ in 0..2 {
            let _ = render_dashboard_test_buffer(&mut app, 160, 50);
            let card = dashboard_card_hit_area(&app, selection);
            let hit = app.layout.dashboard_inline_progress_hits[0];
            assert!(hit.area.height < card.height);
            assert_eq!(
                hit.area.y,
                card.y + centered_pair_offset(card.height, hit.area.height)
            );
        }

        // Centered right (taller panel) — cold & warm repaints.
        app.active_tasks
            .get_mut(&task_key)
            .unwrap()
            .progress
            .entries = (0..24)
            .map(|index| Entry {
                text: format!("tall item {index:02}"),
                status: if index == 0 {
                    Status::Active
                } else {
                    Status::Pending
                },
            })
            .collect();
        for _ in 0..2 {
            let _ = render_dashboard_test_buffer(&mut app, 160, 50);
            let card = dashboard_card_hit_area(&app, selection);
            let hit = app.layout.dashboard_inline_progress_hits[0];
            assert!(hit.area.height > card.height);
            assert_eq!(
                card.y,
                hit.area.y + centered_pair_offset(hit.area.height, card.height)
            );
        }

        // Centered below (narrower panel) — cold & warm repaints.
        for _ in 0..2 {
            let _ = render_dashboard_test_buffer(&mut app, 56, 50);
            let card = dashboard_card_hit_area(&app, selection);
            let hit = app.layout.dashboard_inline_progress_hits[0];
            assert!(hit.area.width < card.width);
            assert_eq!(
                hit.area.x,
                card.x + centered_pair_offset(card.width, hit.area.width)
            );
        }

        // Centered below (wider panel) — cold & warm repaints.
        app.active_tasks
            .get_mut(&task_key)
            .unwrap()
            .progress
            .entries = vec![Entry {
            text: "wide progress entry spanning well beyond compact card width".into(),
            status: Status::Active,
        }];
        let card_width =
            dashboard_card_outer_width(&app.dashboard_cards()[0], 1000, IconMode::Unicode);
        let terminal_width =
            card_width + DASHBOARD_INLINE_PROGRESS_MIN_SIDE_WIDTH + ACTIVITY_RAIL_WIDTH + 6;
        for _ in 0..2 {
            let _ = render_dashboard_test_buffer(&mut app, terminal_width, 50);
            let card = dashboard_card_hit_area(&app, selection);
            let hit = app.layout.dashboard_inline_progress_hits[0];
            assert!(hit.area.width > card.width);
            assert_eq!(
                card.x,
                hit.area.x + centered_pair_offset(hit.area.width, card.width)
            );
        }

        drop(_guard);
    }

    #[test]
    fn dashboard_cost_summary_formats_copilot_and_reconciles_opencode_background_turns() {
        let mut charged_copilot = RequestUsageRecord {
            provider: Some("copilot".into()),
            model_id: Some("gpt-5.4-mini".into()),
            copilot_provenance: Some("acp/assistant.usage".into()),
            input_tokens: 100_000,
            output_tokens: 10_000,
            cache_write_input_tokens: Some(0),
            reported_turn_usd: Some(1.into()),
            copilot_nano_aiu: Some(250_000_000),
            copilot_premium_requests: Some(2.into()),
            ..Default::default()
        };
        let make_step = |id: &str,
                         harness: HarnessKind,
                         mode: crate::workflows::types::StepMode,
                         usage: StepUsageMetrics,
                         request_usage: Vec<RequestUsageRecord>| {
            crate::artifacts::StepTaskMetadata {
                id: id.into(),
                harness: Some(harness),
                mode,
                status: crate::artifacts::StepStatus::Completed,
                attempts: 1,
                worktree: None,
                artifact: None,
                patch: None,
                pending_question: None,
                auxiliary_artifacts: Vec::new(),
                warnings: Vec::new(),
                latest_harness_invocation: None,
                usage,
                request_usage,
                eta_threshold_reached: false,
                explanation_usage: Vec::new(),
                retry_state: Default::default(),
                error: None,
                accumulated_elapsed_ms: 0,
                started_at: None,
                completed_at: None,
            }
        };
        let mut charged_step = make_step(
            "plan",
            HarnessKind::Copilot,
            crate::workflows::types::StepMode::ReadOnly,
            charged_copilot.usage(),
            vec![charged_copilot.clone()],
        );
        let charged = estimate_step_cost_result(&charged_step).unwrap();
        let mut summary = DashboardCostSummary::default();
        summary.add_cost_result(charged.clone());
        assert_eq!(
            summary.text(),
            "charged $1.0000 · 0.25 AI credits · 2 premium requests · API estimate $0.1200"
        );

        // Subscription $0.00 keeps estimate + counters without repeating USD.
        charged_copilot.reported_turn_usd = Some(0.into());
        charged_step.request_usage = vec![charged_copilot.clone()];
        let sub_zero = estimate_step_cost_result(&charged_step).unwrap();
        let mut sub_summary = DashboardCostSummary::default();
        sub_summary.add_cost_result(sub_zero.clone());
        assert_eq!(
            sub_summary.text(),
            "~$0.12 · 0.25 AI credits · 2 premium requests"
        );

        // Unpriceable Copilot turn displays only counters.
        let mut unpriceable = charged_copilot;
        unpriceable.model_id = Some("unknown-model".into());
        charged_step.request_usage = vec![unpriceable];
        let mut unpriceable_summary = DashboardCostSummary::default();
        unpriceable_summary.add_cost_result(estimate_step_cost_result(&charged_step).unwrap());
        assert_eq!(
            unpriceable_summary.text(),
            "0.25 AI credits · 2 premium requests"
        );

        // Mixed-provider total (Copilot + Codex) prefixes Copilot counters without repeating USD.
        let codex_step = make_step(
            "implement",
            HarnessKind::Codex,
            crate::workflows::types::StepMode::Mutating,
            StepUsageMetrics::default(),
            vec![RequestUsageRecord {
                provider: Some("openai".into()),
                model: Some("gpt-5.4-mini".into()),
                service_tier: Some("standard".into()),
                input_tokens: 1_000_000,
                cache_write_input_tokens: Some(0),
                ..Default::default()
            }],
        );
        let mut mixed = DashboardCostSummary::default();
        mixed.add_cost_result(charged);
        mixed.add_cost_result(estimate_step_cost_result(&codex_step).unwrap());
        assert_eq!(
            mixed.text(),
            "$1.75 · Copilot 0.25 AI credits · 2 premium requests"
        );

        // OpenCode background_usage turns reconcile reported_turn_usd and Go/Console $0.00.
        let temp = crate::test_support::TestTempDir::new().unwrap();
        let root = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
        let mut session = dashboard_test_interactive_session(
            &root,
            InteractiveHarness::OpenCode,
            "Background",
            InteractiveSessionStatus::Completed,
        );
        session.background_usage = vec![
            RequestUsageRecord {
                provider: Some("opencode".into()),
                thread_id: Some("bg".into()),
                turn_id: Some("paid".into()),
                model_id: Some("opencode-go/gpt-6-luna".into()),
                input_tokens: 1_000_000,
                cache_write_input_tokens: Some(0),
                reported_turn_usd: serde_json::Number::from_f64(2.0),
                ..Default::default()
            },
            RequestUsageRecord {
                provider: Some("opencode".into()),
                thread_id: Some("bg".into()),
                turn_id: Some("console-zero".into()),
                model_id: Some("opencode/gpt-6-luna".into()),
                input_tokens: 1_000_000,
                cache_write_input_tokens: Some(0),
                reported_turn_usd: Some(0.into()),
                ..Default::default()
            },
        ];
        assert_eq!(interactive_session_cost_summary(&session).text(), "$2.00");
    }
}
