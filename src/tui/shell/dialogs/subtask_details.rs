use super::*;
use crate::tui::dashboard::DashboardSubtaskDetails;

const SUBTASK_DETAILS_MIN_WIDTH: u16 = 28;
const SUBTASK_DETAILS_HORIZONTAL_PADDING: u16 = 1;
const SUBTASK_DETAILS_COLUMN_GAP: usize = 2;
const SUBTASK_DETAILS_MIN_TITLE_WIDTH: usize = 12;
const SUBTASK_DETAILS_WHEEL_LINES: isize = 3;

#[derive(Debug, Clone)]
pub(in crate::tui) struct SubtaskDetailsRenderedLayout {
    pub(in crate::tui) popup: Rect,
    pub(in crate::tui) body_area: Rect,
    pub(in crate::tui) scroll: usize,
    pub(in crate::tui) viewport_height: usize,
    pub(in crate::tui) total_lines: usize,
    pub(in crate::tui) line_rows: Vec<usize>,
    pub(in crate::tui) row_ranges: Vec<(usize, usize)>,
}

#[derive(Debug, Clone)]
pub(in crate::tui) struct SubtaskDetailsDialog {
    pub(in crate::tui) pane_id: u64,
    pub(in crate::tui) tab_id: u64,
    pub(in crate::tui) scope: TaskDetailHitScope,
    pub(in crate::tui) parent_selection: TaskCardSelection,
    pub(in crate::tui) parent_task_id: Uuid,
    pub(in crate::tui) scroll: usize,
    // Keep the exact row order used by the rendered hit map until the next paint.
    row_task_ids: Vec<Uuid>,
    selected: usize,
    pub(in crate::tui) rendered: Option<SubtaskDetailsRenderedLayout>,
}

impl SubtaskDetailsDialog {
    pub(in crate::tui) fn highlighted_child(&self) -> Option<Uuid> {
        self.row_task_ids.get(self.selected).copied()
    }
}

#[derive(Debug, Clone)]
struct SubtaskDetailsLayout {
    header: Option<Line<'static>>,
    lines: Vec<Line<'static>>,
    line_rows: Vec<usize>,
    row_ranges: Vec<(usize, usize)>,
}

fn core_view_for_scope(scope: TaskDetailHitScope) -> Option<MainView> {
    match scope {
        TaskDetailHitScope::Dashboard => Some(MainView::Dashboard),
        TaskDetailHitScope::ArchivedTasks => Some(MainView::ArchivedTasks),
        TaskDetailHitScope::Tab => None,
    }
}

fn pad_right_display(text: &str, width: usize) -> String {
    let mut out = text.to_owned();
    let used = display_width(text);
    if used < width {
        out.push_str(&" ".repeat(width - used));
    }
    out
}

fn pad_left_display(text: &str, width: usize) -> String {
    let used = display_width(text);
    if used < width {
        format!("{}{}", " ".repeat(width - used), text)
    } else {
        text.to_owned()
    }
}

fn span_text_width(spans: &[Span<'static>]) -> usize {
    spans
        .iter()
        .map(|span| display_width(span.content.as_ref()))
        .sum()
}

fn finish_detail_line(
    mut spans: Vec<Span<'static>>,
    content_width: usize,
    padding_style: Style,
) -> Line<'static> {
    let used = span_text_width(&spans);
    if used < content_width {
        spans.push(Span::styled(
            " ".repeat(content_width - used),
            padding_style,
        ));
    }
    Line::from(spans)
}

fn wrap_detail_text(text: &str, width: usize) -> Vec<String> {
    let width = width.max(1);
    let graphemes = question_wrap_graphemes(text);
    let mut lines = Vec::new();
    dialog_wrap_line(text, &graphemes, width, |_, row| lines.push(row));
    if lines.is_empty() {
        lines.push(String::new());
    }
    lines
}

fn detail_text_style(selected: bool, palette: ThemePalette) -> Style {
    if selected {
        Style::default()
            .fg(palette.selection_fg)
            .bg(palette.selection_bg)
            .add_modifier(Modifier::BOLD)
    } else {
        palette.text_style()
    }
}

fn detail_muted_style(selected: bool, palette: ThemePalette) -> Style {
    if selected {
        Style::default()
            .fg(palette.selection_fg)
            .bg(palette.selection_bg)
    } else {
        palette.muted_style()
    }
}

fn detail_padding_style(selected: bool, palette: ThemePalette) -> Style {
    if selected {
        Style::default().bg(palette.selection_bg)
    } else {
        Style::default()
    }
}

fn detail_status_style(selected: bool, color: Option<Color>, palette: ThemePalette) -> Style {
    if selected {
        // Match the selected title exactly so status-specific colors cannot
        // lose contrast against the selection background.
        detail_text_style(true, palette)
    } else {
        match color {
            Some(color) => Style::default().fg(color),
            None => palette.muted_style(),
        }
    }
}

fn detail_columns(details: &DashboardSubtaskDetails) -> (usize, usize, usize, usize) {
    let number_width = details
        .rows
        .iter()
        .map(|row| display_width(&row.index.to_string()))
        .max()
        .unwrap_or(1)
        .max(1);
    let status_width = details
        .rows
        .iter()
        .map(|row| display_width(&row.status))
        .max()
        .unwrap_or(0)
        .max(display_width("Status"));
    let cost_width = details
        .rows
        .iter()
        .map(|row| display_width(&row.cost))
        .max()
        .unwrap_or(0)
        .max(display_width("Cost"));
    let time_width = details
        .rows
        .iter()
        .map(|row| display_width(&row.elapsed))
        .max()
        .unwrap_or(0)
        .max(display_width("Time"));
    (number_width, status_width, cost_width, time_width)
}

fn detail_natural_content_width(details: &DashboardSubtaskDetails) -> usize {
    let (number_width, status_width, cost_width, time_width) = detail_columns(details);
    let title_width = details
        .rows
        .iter()
        .map(|row| display_width(&row.title))
        .max()
        .unwrap_or(0)
        .max(SUBTASK_DETAILS_MIN_TITLE_WIDTH);
    number_width
        .saturating_add(1)
        .saturating_add(title_width)
        .saturating_add(SUBTASK_DETAILS_COLUMN_GAP)
        .saturating_add(status_width)
        .saturating_add(SUBTASK_DETAILS_COLUMN_GAP)
        .saturating_add(cost_width)
        .saturating_add(SUBTASK_DETAILS_COLUMN_GAP)
        .saturating_add(time_width)
}

fn subtask_details_heading(completed: usize, total: usize, width: u16) -> Option<String> {
    let width = usize::from(width);
    [
        format!(" Tasks · {completed} of {total} complete "),
        format!(" Tasks · {completed}/{total} complete "),
        format!(" Tasks {completed}/{total} "),
        " Tasks ".to_owned(),
    ]
    .into_iter()
    .find(|candidate| display_width(candidate) <= width)
}

fn subtask_details_footer(width: u16) -> Option<String> {
    let width = usize::from(width);
    [
        " Enter Open output · Esc Close ".to_owned(),
        " Enter Open · Esc Close ".to_owned(),
        " Enter · Esc ".to_owned(),
        " Esc ".to_owned(),
    ]
    .into_iter()
    .find(|candidate| display_width(candidate) <= width)
}

fn subtask_details_full_title_width(details: &DashboardSubtaskDetails) -> usize {
    let heading = subtask_details_heading(details.completed, details.total, u16::MAX)
        .map(|title| display_width(&title))
        .unwrap_or(0);
    let footer = subtask_details_footer(u16::MAX)
        .map(|title| display_width(&title))
        .unwrap_or(0);
    heading.max(footer)
}

fn build_subtask_details_layout(
    details: &DashboardSubtaskDetails,
    highlighted: usize,
    popup_width: u16,
    palette: ThemePalette,
) -> SubtaskDetailsLayout {
    let content_width = usize::from(
        popup_width
            .saturating_sub(2)
            .saturating_sub(SUBTASK_DETAILS_HORIZONTAL_PADDING.saturating_mul(2)),
    );
    let wrap_width = content_width.max(1);
    let (number_width, status_width, cost_width, time_width) = detail_columns(details);
    let fixed_without_title = number_width
        .saturating_add(1)
        .saturating_add(SUBTASK_DETAILS_COLUMN_GAP)
        .saturating_add(status_width)
        .saturating_add(SUBTASK_DETAILS_COLUMN_GAP)
        .saturating_add(cost_width)
        .saturating_add(SUBTASK_DETAILS_COLUMN_GAP)
        .saturating_add(time_width);
    let wide = content_width >= fixed_without_title.saturating_add(SUBTASK_DETAILS_MIN_TITLE_WIDTH);
    let title_column = if wide {
        content_width.saturating_sub(fixed_without_title)
    } else {
        content_width
            .saturating_sub(number_width.saturating_add(1))
            .max(1)
    };

    let mut layout = SubtaskDetailsLayout {
        header: None,
        lines: Vec::new(),
        line_rows: Vec::new(),
        row_ranges: Vec::with_capacity(details.rows.len()),
    };

    if wide {
        let mut header_spans = vec![
            Span::raw(" ".repeat(number_width.saturating_add(1))),
            Span::styled(
                pad_right_display("Title", title_column),
                palette.muted_style().add_modifier(Modifier::BOLD),
            ),
            Span::raw(" ".repeat(SUBTASK_DETAILS_COLUMN_GAP)),
            Span::styled(
                pad_right_display("Status", status_width),
                palette.muted_style().add_modifier(Modifier::BOLD),
            ),
            Span::raw(" ".repeat(SUBTASK_DETAILS_COLUMN_GAP)),
            Span::styled(
                pad_left_display("Cost", cost_width),
                palette.muted_style().add_modifier(Modifier::BOLD),
            ),
            Span::raw(" ".repeat(SUBTASK_DETAILS_COLUMN_GAP)),
            Span::styled(
                pad_left_display("Time", time_width),
                palette.muted_style().add_modifier(Modifier::BOLD),
            ),
        ];
        let used = span_text_width(&header_spans);
        if used < content_width {
            header_spans.push(Span::raw(" ".repeat(content_width - used)));
        }
        layout.header = Some(Line::from(header_spans));
    }

    for (row_index, row) in details.rows.iter().enumerate() {
        let selected = highlighted == row_index;
        let start = layout.lines.len();
        let padding_style = detail_padding_style(selected, palette);
        let text_style = detail_text_style(selected, palette);
        let muted_style = detail_muted_style(selected, palette);
        let status_style = detail_status_style(selected, row.status_color, palette);

        if wide {
            let title_lines = wrap_detail_text(&row.title, title_column);
            for (line_index, chunk) in title_lines.iter().enumerate() {
                let mut spans = Vec::new();
                if line_index == 0 {
                    spans.push(Span::styled(
                        format!("{:>width$}", row.index, width = number_width),
                        muted_style,
                    ));
                    spans.push(Span::styled(" ", text_style));
                    spans.push(Span::styled(
                        pad_right_display(chunk, title_column),
                        text_style,
                    ));
                    spans.push(Span::styled(
                        " ".repeat(SUBTASK_DETAILS_COLUMN_GAP),
                        text_style,
                    ));
                    spans.push(Span::styled(
                        pad_right_display(&row.status, status_width),
                        status_style,
                    ));
                    spans.push(Span::styled(
                        " ".repeat(SUBTASK_DETAILS_COLUMN_GAP),
                        text_style,
                    ));
                    spans.push(Span::styled(
                        pad_left_display(&row.cost, cost_width),
                        muted_style,
                    ));
                    spans.push(Span::styled(
                        " ".repeat(SUBTASK_DETAILS_COLUMN_GAP),
                        text_style,
                    ));
                    spans.push(Span::styled(
                        pad_left_display(&row.elapsed, time_width),
                        muted_style,
                    ));
                } else {
                    spans.push(Span::styled(" ".repeat(number_width + 1), text_style));
                    spans.push(Span::styled(
                        pad_right_display(chunk, title_column),
                        text_style,
                    ));
                }
                layout
                    .lines
                    .push(finish_detail_line(spans, content_width, padding_style));
                layout.line_rows.push(row_index);
            }
        } else {
            let prefix_width = number_width.saturating_add(1);
            let can_indent = content_width > prefix_width;
            let combined_title = format!("{} {}", row.index, row.title);
            let source = if can_indent {
                row.title.as_str()
            } else {
                combined_title.as_str()
            };
            let wrap_for_title = if can_indent { title_column } else { wrap_width };
            for (line_index, chunk) in wrap_detail_text(source, wrap_for_title).iter().enumerate() {
                let mut spans = Vec::new();
                if can_indent && line_index == 0 {
                    spans.push(Span::styled(
                        format!("{:>width$}", row.index, width = number_width),
                        muted_style,
                    ));
                    spans.push(Span::styled(" ", text_style));
                    spans.push(Span::styled(chunk.clone(), text_style));
                } else if can_indent {
                    spans.push(Span::styled(" ".repeat(prefix_width), text_style));
                    spans.push(Span::styled(chunk.clone(), text_style));
                } else {
                    spans.push(Span::styled(chunk.clone(), text_style));
                }
                layout
                    .lines
                    .push(finish_detail_line(spans, content_width, padding_style));
                layout.line_rows.push(row_index);
            }

            let indent_width = if can_indent { prefix_width } else { 0 };
            let metric_width = content_width.saturating_sub(indent_width).max(1);
            let status_w = display_width(&row.status);
            let indent = " ".repeat(indent_width);
            let cost_slot = pad_left_display(&row.cost, cost_width);
            let time_slot = pad_left_display(&row.elapsed, time_width);
            let pair_width = cost_width + SUBTASK_DETAILS_COLUMN_GAP + time_width;
            let inline = status_w + SUBTASK_DETAILS_COLUMN_GAP + pair_width <= metric_width;
            let mut push_line = |spans| {
                layout
                    .lines
                    .push(finish_detail_line(spans, content_width, padding_style));
                layout.line_rows.push(row_index);
            };
            if !inline {
                for chunk in wrap_detail_text(&row.status, metric_width) {
                    push_line(vec![
                        Span::styled(indent.clone(), text_style),
                        Span::styled(chunk, status_style),
                    ]);
                }
            }
            if pair_width <= metric_width {
                let mut spans = vec![Span::styled(indent, text_style)];
                let mut gap = metric_width - pair_width;
                if inline {
                    spans.push(Span::styled(row.status.clone(), status_style));
                    gap -= status_w;
                }
                spans.push(Span::styled(" ".repeat(gap), text_style));
                spans.push(Span::styled(cost_slot, muted_style));
                spans.push(Span::styled(
                    " ".repeat(SUBTASK_DETAILS_COLUMN_GAP),
                    text_style,
                ));
                spans.push(Span::styled(time_slot, muted_style));
                push_line(spans);
            } else {
                for value in [&row.cost, &row.elapsed] {
                    for chunk in wrap_detail_text(value, metric_width) {
                        push_line(vec![Span::styled(
                            pad_left_display(&chunk, content_width),
                            muted_style,
                        )]);
                    }
                }
            }
        }

        layout.row_ranges.push((start, layout.lines.len()));
    }

    layout
}

fn line_non_whitespace_count(line: &Line<'_>) -> usize {
    line.spans
        .iter()
        .map(|span| {
            span.content
                .chars()
                .filter(|ch| !ch.is_whitespace())
                .count()
        })
        .sum()
}

fn subtask_details_progress(layout: &SubtaskDetailsLayout, visible: usize) -> (usize, usize) {
    let visible = visible.min(layout.lines.len());
    let progress = layout
        .lines
        .iter()
        .take(visible)
        .map(line_non_whitespace_count)
        .sum();
    let next_row = layout
        .line_rows
        .get(visible)
        .copied()
        .unwrap_or(layout.row_ranges.len());
    (next_row, progress)
}

fn keep_range_visible(
    scroll: usize,
    viewport_height: usize,
    selected_start: usize,
    selected_end: usize,
) -> usize {
    let viewport_height = viewport_height.max(1);
    if selected_end <= scroll {
        return selected_start;
    }
    let viewport_end = scroll.saturating_add(viewport_height);
    if selected_start >= viewport_end {
        if selected_end.saturating_sub(selected_start) >= viewport_height {
            selected_start
        } else {
            selected_end.saturating_sub(viewport_height)
        }
    } else {
        scroll
    }
}

fn scroll_subtask_details_by_lines(dialog: &mut SubtaskDetailsDialog, delta: isize) {
    let Some(rendered) = &dialog.rendered else {
        return;
    };
    let max_scroll = rendered
        .total_lines
        .saturating_sub(rendered.viewport_height);
    let target = dialog.scroll.saturating_add_signed(delta).min(max_scroll);
    if target == dialog.scroll {
        move_subtask_details_selection(dialog, delta.signum());
    } else if let Some(&index) = rendered.line_rows.get(target) {
        dialog.scroll = target;
        dialog.selected = index;
    }
}

fn select_subtask_details_index(dialog: &mut SubtaskDetailsDialog, index: usize) {
    dialog.selected = index;
    if let Some(rendered) = &dialog.rendered
        && let Some(&(start, end)) = rendered.row_ranges.get(index)
    {
        dialog.scroll = keep_range_visible(dialog.scroll, rendered.viewport_height, start, end)
            .min(
                rendered
                    .total_lines
                    .saturating_sub(rendered.viewport_height),
            );
    }
}

fn move_subtask_details_selection(dialog: &mut SubtaskDetailsDialog, delta: isize) {
    let last = dialog.row_task_ids.len().saturating_sub(1);
    select_subtask_details_index(
        dialog,
        dialog.selected.saturating_add_signed(delta).min(last),
    );
}

impl TuiApp {
    fn subtask_details_superseded_by_other_overlay(&self) -> bool {
        self.pending_quit.is_some()
            || self.tree.open
            || self.notifications.details_open()
            || self.opencode_view.is_some()
            || self.current_visible_modal_dialog().is_some()
            || self.subtasks.is_some()
            || self.plan_visible()
            || self.onboarding.is_some()
            || self.other_non_footer_overlay_open()
            || self.harness_limits_overlay.is_some()
            || self.recovery_picker.is_some()
    }

    pub(in crate::tui) fn dismiss_superseded_subtask_details(&mut self) {
        if self.subtask_details.is_some() && self.subtask_details_superseded_by_other_overlay() {
            self.subtask_details = None;
        }
    }

    pub(in crate::tui) fn invalidate_subtask_details_geometry(&mut self) {
        if let Some(dialog) = self.subtask_details.as_mut() {
            dialog.rendered = None;
        }
    }

    pub(in crate::tui) fn route_subtask_details_input(
        &mut self,
        handle: impl FnOnce(&mut Self),
    ) -> bool {
        if self.subtask_details.is_none() {
            return false;
        }
        if self.check_subtask_details(false) {
            handle(self);
        }
        true
    }

    fn check_subtask_details(&mut self, in_frame: bool) -> bool {
        let Some((tab_id, scope, parent_selection, parent_task_id)) =
            self.subtask_details.as_ref().map(|dialog| {
                (
                    dialog.tab_id,
                    dialog.scope,
                    dialog.parent_selection,
                    dialog.parent_task_id,
                )
            })
        else {
            return false;
        };
        let valid = core_view_for_scope(scope).is_some_and(|view| {
            self.tab_by_id(tab_id).is_some_and(
                |tab| matches!(&tab.kind, MainTabKind::Core(existing) if *existing == view),
            ) && self.pane_tree.active_tab_ids().contains(&tab_id)
        }) && self.dashboard_subtask_parent_task_id(parent_selection)
            == Some(parent_task_id)
            && if in_frame {
                self.task_card_selection_present_in_frame_scope(scope, parent_selection)
            } else {
                self.task_card_selection_present_in_snapshot(scope, parent_selection)
            };
        if !valid {
            self.subtask_details = None;
        }
        valid
    }

    pub(in crate::tui) fn open_subtask_details_from_badge(&mut self, hit: &MainContentHit) -> bool {
        let MainContentHitKind::DashboardSubtaskBadge {
            selection,
            child_id,
        } = hit.kind
        else {
            return false;
        };
        let Some(expected_view) = core_view_for_scope(hit.scope) else {
            return false;
        };
        if self.pane_tree.tab_id_for_pane(hit.pane_id) != Some(hit.tab_id) {
            return false;
        }
        let Some(tab) = self.tab_by_id(hit.tab_id) else {
            return false;
        };
        if !matches!(&tab.kind, MainTabKind::Core(view) if *view == expected_view) {
            return false;
        }
        let Some(parent_task_id) = self.dashboard_subtask_parent_task_id(selection) else {
            return false;
        };
        if !self.task_card_selection_present_in_snapshot(hit.scope, selection) {
            return false;
        }
        let now = OffsetDateTime::now_utc();
        let Some(details) = self.dashboard_subtask_details(selection, now) else {
            return false;
        };
        let highlighted = child_id
            .filter(|child_id| details.row(*child_id).is_some())
            .or_else(|| details.fallback_highlight());
        self.clear_transient_overlays();
        self.activate_tab_by_id(hit.tab_id);
        self.select_task_card_in_scope(hit.scope, selection);
        if hit.scope == TaskDetailHitScope::Dashboard {
            self.dashboard_focus = DashboardFocus::Timeline;
        }
        let selected = details
            .rows
            .iter()
            .position(|row| Some(row.task_id) == highlighted)
            .unwrap_or(0);
        self.subtask_details = Some(SubtaskDetailsDialog {
            pane_id: hit.pane_id,
            tab_id: hit.tab_id,
            scope: hit.scope,
            parent_selection: selection,
            parent_task_id,
            selected,
            row_task_ids: details.rows.iter().map(|row| row.task_id).collect(),
            rendered: None,
            scroll: 0,
        });
        true
    }

    pub(in crate::tui) fn subtask_details_key(&mut self, key: KeyEvent) {
        if key.kind != KeyEventKind::Press || !key.modifiers.is_empty() {
            return;
        }
        let Some(dialog) = self.subtask_details.as_mut() else {
            return;
        };
        match key.code {
            KeyCode::Esc => self.subtask_details = None,
            KeyCode::Up | KeyCode::Left => move_subtask_details_selection(dialog, -1),
            KeyCode::Down | KeyCode::Right => move_subtask_details_selection(dialog, 1),
            KeyCode::PageUp | KeyCode::PageDown => {
                if let Some(rendered) = &dialog.rendered {
                    let page = rendered.viewport_height as isize;
                    let delta = if key.code == KeyCode::PageUp {
                        -page
                    } else {
                        page
                    };
                    scroll_subtask_details_by_lines(dialog, delta);
                }
            }
            KeyCode::Home => select_subtask_details_index(dialog, 0),
            KeyCode::End => {
                let last = dialog.row_task_ids.len().saturating_sub(1);
                select_subtask_details_index(dialog, last);
            }
            KeyCode::Enter => self.activate_highlighted_subtask_detail(),
            _ => {}
        }
    }

    fn activate_highlighted_subtask_detail(&mut self) {
        let Some(dialog) = self.subtask_details.as_ref() else {
            return;
        };
        let Some(child_id) = dialog.highlighted_child() else {
            return;
        };
        let parent_selection = dialog.parent_selection;
        let now = OffsetDateTime::now_utc();
        if self.dashboard_subtask_activation_allowed(parent_selection, child_id, now)
            && self.open_dashboard_task_output_tab(child_id).is_some()
        {
            self.subtask_details = None;
        }
    }

    pub(in crate::tui) fn subtask_details_mouse(&mut self, mouse: MouseEvent) {
        let Some(dialog) = self.subtask_details.as_ref() else {
            return;
        };
        match mouse.kind {
            MouseEventKind::Down(MouseButton::Left) => {
                let Some(rendered) = dialog.rendered.as_ref() else {
                    return;
                };
                if !point_in_rect(mouse.column, mouse.row, rendered.popup) {
                    self.subtask_details = None;
                    return;
                }
                let clicked_row = if mouse.column >= rendered.popup.x.saturating_add(1)
                    && mouse.column
                        < rendered
                            .popup
                            .x
                            .saturating_add(rendered.popup.width)
                            .saturating_sub(1)
                    && mouse.row >= rendered.body_area.y
                    && mouse.row
                        < rendered
                            .body_area
                            .y
                            .saturating_add(rendered.body_area.height)
                {
                    let line = rendered.scroll.saturating_add(usize::from(
                        mouse.row.saturating_sub(rendered.body_area.y),
                    ));
                    rendered.line_rows.get(line).copied()
                } else {
                    None
                };
                if let Some(index) = clicked_row
                    && let Some(dialog) = self.subtask_details.as_mut()
                {
                    dialog.selected = index;
                    self.activate_highlighted_subtask_detail();
                }
            }
            MouseEventKind::ScrollUp | MouseEventKind::ScrollDown => {
                let Some(rendered) = dialog.rendered.as_ref() else {
                    return;
                };
                if !point_in_rect(mouse.column, mouse.row, rendered.popup) {
                    return;
                }
                let delta = if mouse.kind == MouseEventKind::ScrollUp {
                    -SUBTASK_DETAILS_WHEEL_LINES
                } else {
                    SUBTASK_DETAILS_WHEEL_LINES
                };
                let scrollable = rendered.total_lines > rendered.viewport_height;
                if let Some(dialog) = self.subtask_details.as_mut() {
                    if scrollable {
                        scroll_subtask_details_by_lines(dialog, delta);
                    } else {
                        move_subtask_details_selection(dialog, delta.signum());
                    }
                }
            }
            _ => {}
        }
    }

    pub(in crate::tui) fn render_subtask_details(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        anchor: Option<DialogAnchor>,
    ) -> bool {
        if !self.check_subtask_details(true) {
            return false;
        }
        let Some(dialog) = self.subtask_details.as_ref() else {
            return false;
        };
        let now = OffsetDateTime::now_utc();
        let Some(details) = self.dashboard_subtask_details(dialog.parent_selection, now) else {
            self.subtask_details = None;
            return false;
        };
        // Follow the UUID across reordering. If a reference disappears, keep
        // the closest position. Duplicate IDs remain individually scrollable.
        let old_id = dialog.highlighted_child();
        let highlighted = details
            .rows
            .iter()
            .enumerate()
            .filter(|(_, row)| Some(row.task_id) == old_id)
            .map(|(index, _)| index)
            .min_by_key(|index| index.abs_diff(dialog.selected))
            .unwrap_or_else(|| dialog.selected.min(details.rows.len() - 1));

        self.set_cursor_target(None);
        let palette = self.palette;
        let icon_mode = self.icon_mode;
        let Some(dialog) = self.subtask_details.as_mut() else {
            return false;
        };
        dialog.selected = highlighted;
        dialog.row_task_ids = details.rows.iter().map(|row| row.task_id).collect();

        if area.width == 0 || area.height == 0 {
            dialog.rendered = None;
            return true;
        }

        let full_title_width = subtask_details_full_title_width(&details);
        let natural_width = detail_natural_content_width(&details)
            .saturating_add(2)
            .saturating_add(usize::from(
                SUBTASK_DETAILS_HORIZONTAL_PADDING.saturating_mul(2),
            ))
            .max(usize::from(SUBTASK_DETAILS_MIN_WIDTH))
            .max(full_title_width.saturating_add(2));
        let width_limit = (u32::from(area.width) * 9 / 10) as u16;
        let preferred_width = natural_width
            .min(usize::from(width_limit.max(1)))
            .min(usize::from(area.width))
            .max(1) as u16;
        let height_limit = (u32::from(area.height) * 9 / 10) as u16;
        let mut baseline = None;
        let (popup, layout) = fit_reading(
            area,
            preferred_width,
            SUBTASK_DETAILS_MIN_WIDTH,
            anchor.as_ref(),
            |width| {
                let layout = build_subtask_details_layout(&details, highlighted, width, palette);
                let chrome = 2 + u16::from(layout.header.is_some());
                let baseline = *baseline.get_or_insert_with(|| {
                    u16::try_from(layout.lines.len())
                        .unwrap_or(u16::MAX)
                        .saturating_add(chrome)
                        .min(height_limit.max(1))
                });
                Reading {
                    progress: subtask_details_progress,
                    rows: layout.lines.len(),
                    chrome,
                    baseline,
                    title: full_title_width,
                    model: layout,
                }
            },
        );

        dialog.rendered = None;
        if popup.width == 0 || popup.height == 0 {
            return true;
        }
        render_dialog_backdrop(frame, area, popup, palette, icon_mode, anchor.as_ref());
        clear_surface(frame, popup, palette);

        let mut inner = inner_panel_rect(popup);
        if popup.width < 2 || popup.height < 2 {
            inner.width = 0;
            inner.height = 0;
        }
        let content_area = Rect {
            x: inner
                .x
                .saturating_add(SUBTASK_DETAILS_HORIZONTAL_PADDING.min(inner.width)),
            y: inner.y,
            width: inner
                .width
                .saturating_sub(SUBTASK_DETAILS_HORIZONTAL_PADDING.saturating_mul(2)),
            height: inner.height,
        };
        let show_header = layout.header.is_some() && content_area.height >= 2;
        let header_height = u16::from(show_header);
        let body_area = Rect {
            x: content_area.x,
            y: content_area.y.saturating_add(header_height),
            width: content_area.width,
            height: content_area.height.saturating_sub(header_height),
        };
        let viewport_height = body_area.height as usize;
        let total_lines = layout.lines.len();
        let max_scroll = total_lines.saturating_sub(viewport_height);
        dialog.scroll = dialog.scroll.min(max_scroll);
        if let Some(&(start, end)) = layout.row_ranges.get(highlighted) {
            dialog.scroll =
                keep_range_visible(dialog.scroll, viewport_height, start, end).min(max_scroll);
        }

        if popup.width >= 2 && popup.height >= 2 {
            let available_title_width = popup.width.saturating_sub(2);
            let mut block = Block::default()
                .borders(Borders::ALL)
                .border_style(palette.border_style());
            if let Some(heading) =
                subtask_details_heading(details.completed, details.total, available_title_width)
            {
                block = block.title(heading);
            }
            if let Some(footer) = subtask_details_footer(available_title_width) {
                block = block.title_bottom(Line::from(footer));
            }
            frame.render_widget(block, popup);

            if content_area.width > 0 && content_area.height > 0 {
                if show_header && let Some(header) = layout.header.as_ref() {
                    frame.render_widget(
                        Paragraph::new(header.clone()),
                        Rect {
                            x: content_area.x,
                            y: content_area.y,
                            width: content_area.width,
                            height: 1,
                        },
                    );
                }
                let viewport_end = dialog
                    .scroll
                    .saturating_add(viewport_height)
                    .min(total_lines);
                for (line_index, line) in layout
                    .lines
                    .iter()
                    .enumerate()
                    .take(viewport_end)
                    .skip(dialog.scroll.min(total_lines))
                {
                    let y = body_area
                        .y
                        .saturating_add((line_index - dialog.scroll) as u16);
                    if y >= body_area.y.saturating_add(body_area.height) {
                        break;
                    }
                    let line = line.clone();
                    frame.render_widget(
                        Paragraph::new(line),
                        Rect {
                            x: body_area.x,
                            y,
                            width: body_area.width,
                            height: 1,
                        },
                    );
                }
            }
        }

        dialog.rendered = Some(SubtaskDetailsRenderedLayout {
            popup,
            body_area,
            scroll: dialog.scroll,
            viewport_height,
            total_lines,
            line_rows: layout.line_rows,
            row_ranges: layout.row_ranges,
        });
        true
    }
}
