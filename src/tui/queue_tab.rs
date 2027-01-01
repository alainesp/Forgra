use super::*;
use crate::queue::queue_recovery_detail_lines;
use crate::tui::queue_status::queue_conflict_icon;

impl TuiApp {
    pub(super) fn render_queue(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        pane_id: u64,
        tab_id: u64,
        pane_focused: bool,
    ) {
        let title = if self.queue_paused {
            "Queue (paused)"
        } else if self.queue_worker_active {
            "Queue (running)"
        } else {
            "Queue"
        };
        let chunks = if area.height >= 5 {
            Layout::default()
                .direction(Direction::Vertical)
                .constraints([Constraint::Length(3), Constraint::Min(1)])
                .split(area)
        } else {
            Layout::default()
                .direction(Direction::Vertical)
                .constraints([Constraint::Length(0), Constraint::Min(1)])
                .split(area)
        };
        if chunks[0].height > 0 {
            self.render_queue_actions(frame, chunks[0], pane_id, tab_id);
        }

        let rows = self
            .queue_items
            .iter()
            .map(|item| QueueItemRow::new(item, self.icon_mode, self.palette))
            .collect::<Vec<_>>();
        frame.render_widget(
            focused_panel_block(title, pane_focused, self.palette),
            chunks[1],
        );
        let inner = inner_panel_rect(chunks[1]);
        if inner.width == 0 || inner.height == 0 {
            return;
        }
        if rows.is_empty() {
            frame.render_widget(
                Paragraph::new(Line::from(Span::styled(
                    "Queue is empty",
                    self.palette.muted_style(),
                ))),
                inner,
            );
            return;
        }

        let selected = self.selected_queue_item.min(rows.len().saturating_sub(1));
        let offset = queue_rows_offset(&rows, selected, inner.height);
        let mut y = inner.y;
        let bottom = inner.y.saturating_add(inner.height);
        'rows: for (index, row) in rows.iter().enumerate().skip(offset) {
            let selected_row = index == selected;
            for (line_index, line) in row.lines.iter().enumerate() {
                if y >= bottom {
                    break 'rows;
                }
                let line = queue_render_line(line, selected_row, line_index == 0, self.palette);
                let style = if selected_row {
                    self.palette.selection_style()
                } else {
                    Style::default()
                };
                frame.render_widget(
                    Paragraph::new(line).style(style),
                    Rect {
                        x: inner.x,
                        y,
                        width: inner.width,
                        height: 1,
                    },
                );
                y = y.saturating_add(1);
            }
        }
        self.push_queue_item_hits(chunks[1], pane_id, tab_id, offset, &rows);
    }

    pub(super) fn move_queue_selection(&mut self, delta: isize) {
        self.selected_queue_item =
            move_index(self.selected_queue_item, self.queue_items.len(), delta);
    }

    pub(super) fn open_queue_tab_for_first_blocker(&mut self) {
        self.open_queue_tab_targeting(QueueOpenTarget::FirstBlocker);
    }

    pub(super) fn open_queue_tab_for_outstanding_task_delivery(&mut self, task_id: Uuid) -> bool {
        self.open_queue_tab_targeting(QueueOpenTarget::OutstandingTaskDelivery(task_id))
    }

    pub(super) fn open_fix_queue_item(&mut self, id: Uuid) -> bool {
        self.open_queue_tab_targeting(QueueOpenTarget::Fix(id))
    }

    fn open_queue_tab_targeting(&mut self, target: QueueOpenTarget) -> bool {
        self.refresh_queue();
        let target_index = self.queue_target_index(target);
        if target.requires_match() && target_index.is_none() {
            return false;
        }
        if let Some(index) = target_index {
            self.selected_queue_item = index;
        }
        if let Some(tab_id) = self
            .tabs
            .iter()
            .find(|tab| matches!(tab.kind, MainTabKind::Core(MainView::Queue)))
            .map(|tab| tab.id)
        {
            self.activate_tab_by_id(tab_id);
        } else {
            self.push_tab_auto_panel(MainTabKind::Core(MainView::Queue));
        }
        true
    }

    fn queue_target_index(&self, target: QueueOpenTarget) -> Option<usize> {
        match target {
            QueueOpenTarget::Fix(id) => self.queue_items.iter().position(|item| item.id == id),
            QueueOpenTarget::OutstandingTaskDelivery(task_id) => {
                self.queue_items.iter().position(|item| {
                    task_delivery_queue_item_matches(item, task_id)
                        && task_delivery_queue_status_is_outstanding(item.status)
                })
            }
            QueueOpenTarget::FirstBlocker => {
                first_queue_blocker(&self.queue_items).and_then(|blocker| {
                    self.queue_items
                        .iter()
                        .position(|item| item.id == blocker.id)
                })
            }
        }
    }

    fn render_queue_actions(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        pane_id: u64,
        tab_id: u64,
    ) {
        frame.render_widget(panel_block("Actions", self.palette), area);
        let inner = inner_panel_rect(area);
        if inner.width == 0 || inner.height == 0 {
            return;
        }
        let mut spans = Vec::new();
        let mut x = inner.x;
        let fix = self.queue_fix().map(|o| QueueActionSpec {
            label: "[ F Fix ]",
            action: QueueAction::Fix(o),
            style: Style::default().fg(self.palette.accent),
        });
        for spec in fix.into_iter().chain(queue_action_specs(self.palette)) {
            let width = display_width(spec.label) as u16;
            if x.saturating_add(width) > inner.x.saturating_add(inner.width) {
                break;
            }
            spans.push(Span::styled(spec.label, spec.style));
            self.layout.main_content_hits.push(MainContentHit {
                pane_id,
                tab_id,
                scope: TaskDetailHitScope::Tab,
                area: Rect {
                    x,
                    y: inner.y,
                    width,
                    height: 1,
                },
                kind: MainContentHitKind::QueueAction(spec.action),
            });
            let gap = 2_u16;
            x = x.saturating_add(width).saturating_add(gap);
            if x < inner.x.saturating_add(inner.width) {
                spans.push(Span::raw("  "));
            }
        }
        frame.render_widget(Paragraph::new(Line::from(spans)), inner);
    }

    fn push_queue_item_hits(
        &mut self,
        area: Rect,
        pane_id: u64,
        tab_id: u64,
        offset: usize,
        rows: &[QueueItemRow],
    ) {
        let inner = inner_panel_rect(area);
        if inner.width == 0 || inner.height == 0 {
            return;
        }
        let mut y = inner.y;
        let bottom = inner.y.saturating_add(inner.height);
        for (index, row) in rows.iter().enumerate().skip(offset) {
            if y >= bottom {
                break;
            }
            let row_height = row.height();
            let height = row_height.min(bottom.saturating_sub(y));
            self.layout.main_content_hits.push(MainContentHit {
                pane_id,
                tab_id,
                scope: TaskDetailHitScope::Tab,
                area: Rect {
                    x: inner.x,
                    y,
                    width: inner.width,
                    height,
                },
                kind: MainContentHitKind::QueueItem(index),
            });
            y = y.saturating_add(row_height);
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum QueueOpenTarget {
    Fix(Uuid),
    OutstandingTaskDelivery(Uuid),
    FirstBlocker,
}

impl QueueOpenTarget {
    fn requires_match(self) -> bool {
        match self {
            QueueOpenTarget::OutstandingTaskDelivery(_) | QueueOpenTarget::Fix(_) => true,
            QueueOpenTarget::FirstBlocker => false,
        }
    }
}

struct QueueItemRow {
    lines: Vec<Line<'static>>,
}

impl QueueItemRow {
    fn new(item: &QueueItem, icon_mode: IconMode, palette: ThemePalette) -> Self {
        Self {
            lines: queue_item_lines(item, icon_mode, palette),
        }
    }

    fn height(&self) -> u16 {
        self.lines.len() as u16
    }
}

#[derive(Debug, Clone, Copy)]
struct QueueActionSpec {
    label: &'static str,
    action: QueueAction,
    style: Style,
}

fn queue_action_specs(palette: ThemePalette) -> [QueueActionSpec; 4] {
    [
        QueueActionSpec {
            label: "[ Retry ]",
            action: QueueAction::Retry,
            style: Style::default().fg(palette.success),
        },
        QueueActionSpec {
            label: "[ Confirm ]",
            action: QueueAction::Confirm,
            style: Style::default().fg(palette.accent),
        },
        QueueActionSpec {
            label: "[ Cancel ]",
            action: QueueAction::Cancel,
            style: Style::default().fg(palette.error),
        },
        QueueActionSpec {
            label: "[ Refresh ]",
            action: QueueAction::Refresh,
            style: Style::default().fg(palette.muted),
        },
    ]
}

fn queue_rows_offset(rows: &[QueueItemRow], selected: usize, height: u16) -> usize {
    if rows.is_empty() || height == 0 {
        return 0;
    }
    let selected = selected.min(rows.len().saturating_sub(1));
    let mut offset = selected;
    let mut total_height = rows[selected].height();
    while offset > 0 {
        let previous_height = rows[offset - 1].height();
        if total_height.saturating_add(previous_height) > height {
            break;
        }
        offset -= 1;
        total_height = total_height.saturating_add(previous_height);
    }
    offset
}

fn queue_render_line(
    line: &Line<'static>,
    selected: bool,
    first_line: bool,
    palette: ThemePalette,
) -> Line<'static> {
    let mut line = line.clone();
    if selected {
        let prefix = if first_line { "> " } else { "  " };
        line.spans
            .insert(0, Span::styled(prefix, palette.selection_style()));
    }
    line
}

fn queue_item_lines(
    item: &QueueItem,
    icon_mode: IconMode,
    palette: ThemePalette,
) -> Vec<Line<'static>> {
    let detail = queue_item_detail(item);
    let mut spans = vec![
        Span::styled(short_task_id(item.id), palette.muted_style()),
        Span::raw("  "),
    ];
    if let Some(icon) = queue_conflict_icon(item.status, item.phase, icon_mode) {
        spans.push(Span::styled(icon, Style::default().fg(palette.warning)));
        spans.push(Span::raw(" "));
    }
    spans.extend([
        Span::styled(
            queue_status_label(item.status),
            queue_status_style(item.status, palette),
        ),
        Span::raw("  "),
        Span::styled(queue_phase_label(item.phase), palette.muted_style()),
        Span::raw("  "),
        Span::raw(item.title()),
    ]);
    let line = Line::from(spans);
    let mut lines = vec![line];
    if let Some(detail) = detail {
        lines.push(Line::from(vec![
            Span::raw("  "),
            Span::styled(detail, Style::default().fg(palette.warning)),
        ]));
    }
    for detail in queue_recovery_detail_lines(item) {
        lines.push(Line::from(vec![
            Span::raw("  "),
            Span::styled(detail, Style::default().fg(palette.warning)),
        ]));
    }
    lines
}

fn queue_item_detail(item: &QueueItem) -> Option<String> {
    if let Some(error) = item.error.as_deref().filter(|error| !error.is_empty()) {
        return Some(error.to_owned());
    }
    let warnings = item.warnings.join("; ");
    (!warnings.is_empty()).then_some(warnings)
}

fn queue_status_label(status: QueueItemStatus) -> &'static str {
    match status {
        QueueItemStatus::Pending => "pending",
        QueueItemStatus::Running => "running",
        QueueItemStatus::Succeeded => "succeeded",
        QueueItemStatus::Reworked => "reworked",
        QueueItemStatus::Failed => "failed",
        QueueItemStatus::Blocked => "blocked",
        QueueItemStatus::Conflict => "conflict",
        QueueItemStatus::ConfirmationRequired => "confirm",
        QueueItemStatus::WaitingForUser => "waiting-user",
        QueueItemStatus::Interrupted => "interrupted",
        QueueItemStatus::Cancelled => "cancelled",
    }
}

fn queue_status_style(status: QueueItemStatus, palette: ThemePalette) -> Style {
    let color = match status {
        QueueItemStatus::Pending => palette.muted,
        QueueItemStatus::Running => palette.accent,
        QueueItemStatus::Succeeded => palette.success,
        QueueItemStatus::Reworked => palette.warning,
        QueueItemStatus::Cancelled => palette.muted,
        QueueItemStatus::Failed
        | QueueItemStatus::Blocked
        | QueueItemStatus::Conflict
        | QueueItemStatus::ConfirmationRequired
        | QueueItemStatus::WaitingForUser
        | QueueItemStatus::Interrupted => palette.error,
    };
    Style::default().fg(color)
}

fn queue_phase_label(phase: QueuePhase) -> &'static str {
    match phase {
        QueuePhase::Queued => "queued",
        QueuePhase::WaitingForConfirmation => "confirmation",
        QueuePhase::WaitingForUser => "user question",
        QueuePhase::RemoteSync => "remote sync",
        QueuePhase::Fetch => "fetch",
        QueuePhase::FastForward => "fast-forward",
        QueuePhase::Rebase => "rebase",
        QueuePhase::CheckClean => "clean check",
        QueuePhase::RunningGit => "git",
        QueuePhase::Pushing => "push",
        QueuePhase::ApplyingPatch => "patch",
        QueuePhase::ResolvingConflicts => "conflicts",
        QueuePhase::Staging => "staging",
        QueuePhase::GeneratingCommitMessage => "commit message",
        QueuePhase::PreviewingUi => "previewing UI",
        QueuePhase::UploadingUiPreview => "uploading UI preview",
        QueuePhase::Tests => "tests",
        QueuePhase::Committing => "commit",
        QueuePhase::ClosingIssue => "closing issue",
        QueuePhase::Completed => "completed",
    }
}
