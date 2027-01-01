use super::*;
use crate::agent_progress::{Context, Progress, Status};
use crate::tui::dashboard::DashboardProgressSource;
use std::collections::BTreeSet;

const AGENT_PROGRESS_TITLE: &str = "Agent Progress";
const PROGRESS_DIALOG_HORIZONTAL_PADDING: u16 = 1;

fn progress_full_title(checklist_count: Option<&str>, agent_count: usize) -> String {
    match (checklist_count, agent_count) {
        (Some(count), n) if n > 0 => format!("Checklist {count} · Subagents {n}"),
        (Some(count), _) => format!("Checklist {count}"),
        (None, n) if n > 0 => format!("Subagents {n}"),
        (None, _) => AGENT_PROGRESS_TITLE.to_owned(),
    }
}

fn progress_title_min_width(checklist_count: Option<&str>, agent_count: usize) -> usize {
    display_width(&progress_full_title(checklist_count, agent_count)).saturating_add(4)
}

fn progress_dialog_title(
    checklist_count: Option<&str>,
    agent_count: usize,
    area_width: u16,
    icons: IconMode,
) -> String {
    let inner = usize::from(area_width.saturating_sub(2));
    if inner == 0 {
        return String::new();
    }
    let (candidates, fallback): (Vec<String>, String) = match (checklist_count, agent_count) {
        (Some(count), n) if n > 0 => (
            vec![
                format!("Checklist {count} · Subagents {n}"),
                format!("Checklist {count} · Agents {n}"),
                format!("{count} · Agents {n}"),
                count.to_owned(),
            ],
            count.to_owned(),
        ),
        (Some(count), _) => (
            vec![format!("Checklist {count}"), count.to_owned()],
            count.to_owned(),
        ),
        (None, n) if n > 0 => (
            vec![format!("Subagents {n}"), format!("Agents {n}")],
            format!("Agents {n}"),
        ),
        (None, _) => (
            vec![AGENT_PROGRESS_TITLE.to_owned()],
            AGENT_PROGRESS_TITLE.to_owned(),
        ),
    };
    candidates
        .into_iter()
        .find(|candidate| display_width(candidate) <= inner)
        .unwrap_or_else(|| ellipsis_truncate(&fallback, inner, icons))
}

impl Context {
    pub(in crate::tui) fn label(self) -> String {
        match self.percent() {
            Some(percent) => format!("Ctx {percent}%"),
            None if self.used >= 1000 => format!("Ctx {}k", self.used / 1000),
            None => format!("Ctx {}", self.used),
        }
    }

    pub(in crate::tui) fn style(self, base: Style, palette: ThemePalette) -> Style {
        match self.percent() {
            Some(95..) => base.fg(palette.error),
            Some(80..) => base.fg(palette.warning),
            _ => base,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) struct InlineProgressRenderOutcome {
    pub(in crate::tui) overflows: bool,
}

impl Progress {
    pub(in crate::tui) fn has_dialog_content(&self) -> bool {
        self.notice.is_some() || !self.entries.is_empty() || !self.agents.is_empty()
    }

    pub(in crate::tui) fn has_inline_dashboard_content(&self) -> bool {
        !self.entries.is_empty() || !self.agents.is_empty()
    }

    pub(in crate::tui) fn inline_preferred_width(
        &self,
        icons: IconMode,
        palette: ThemePalette,
    ) -> u16 {
        let details = self.details(icons, palette);
        let content_width = details.iter().map(|line| line.width()).max().unwrap_or(0);
        let title_width =
            progress_title_min_width(self.count_label().as_deref(), self.agents.len());
        content_width
            .saturating_add(4)
            .max(title_width)
            .min(usize::from(u16::MAX)) as u16
    }

    pub(in crate::tui) fn inline_content_height(
        &self,
        width: u16,
        icons: IconMode,
        palette: ThemePalette,
        expanded: &BTreeSet<String>,
    ) -> u16 {
        let text_width = width.saturating_sub(4);
        let (visible_lines, _toggles) =
            self.details_with_toggles(icons, palette, Some((expanded, usize::from(text_width))));
        let model = wrap_progress_details(&visible_lines, text_width);
        model
            .lines
            .len()
            .saturating_add(2)
            .min(usize::from(u16::MAX)) as u16
    }

    pub(in crate::tui) fn count_label(&self) -> Option<String> {
        let total = self.entries.len();
        let done = self
            .entries
            .iter()
            .filter(|e| e.status == Status::Completed)
            .count();
        (total > 0).then(|| format!("{done}/{total}"))
    }

    fn summary(&self, palette: ThemePalette, show_context: bool, width: usize) -> Line<'static> {
        let base = Style::default().fg(palette.accent);
        let mut spans = Vec::new();
        if show_context && let Some(ctx) = self.context {
            spans.push(Span::styled(ctx.label(), ctx.style(base, palette)));
        }
        if let Some(count) = self.count_label() {
            if !spans.is_empty() {
                spans.push(Span::raw(" · "));
            }
            spans.push(Span::styled(format!("Checklist {count}"), base));
            let mut active = self.entries.iter().filter(|e| e.status == Status::Active);
            if let Some(first) = active.next() {
                spans.push(Span::styled(format!(" · {}", first.text), base));
                let more = active.count();
                if more > 0 {
                    spans.push(Span::styled(format!(" +{more}"), base));
                }
            }
        }
        // Notices never hide context or checklist state; they follow it.
        if let Some(note) = &self.notice {
            if !spans.is_empty() {
                spans.push(Span::raw(" · "));
            }
            spans.push(Span::styled(note.clone(), base));
        }
        let mut line = Line::from(spans);
        if !self.agents.is_empty() {
            let separator = if line.spans.is_empty() { "" } else { "  " };
            let label = format!("{separator}Agents {}", self.agents.len());
            if line.width() + label.len() <= width {
                line.push_span(Span::styled(label, base));
            }
        }
        line
    }

    fn details(&self, icons: IconMode, palette: ThemePalette) -> Vec<Line<'static>> {
        self.details_with_toggles(icons, palette, None).0
    }

    /// Visible rows at `text_width` when `visible` is present, honouring
    /// collapsed/expanded task state; otherwise the full-detail rows used
    /// for measurement (dialog width). Toggle records carry the logical
    /// row, display column, and width of each header button.
    fn details_with_toggles(
        &self,
        icons: IconMode,
        palette: ThemePalette,
        visible: Option<(&BTreeSet<String>, usize)>,
    ) -> (Vec<Line<'static>>, Vec<TaskToggleRow>) {
        let mut lines = Vec::new();
        let mut toggles = Vec::new();
        let show_subagents_heading = !self.entries.is_empty();
        let agent_indent = if show_subagents_heading { "  " } else { "" };
        let task_prefix = if show_subagents_heading {
            "    Task: "
        } else {
            "  Task: "
        };
        if let Some(note) = &self.notice {
            lines.push(Line::raw(note.clone()));
        }
        if !self.entries.is_empty() {
            if !lines.is_empty() {
                lines.push(Line::default());
            }
            for entry in &self.entries {
                match entry.status {
                    Status::Completed => {
                        let icon = if icons == IconMode::Ascii {
                            "[x]"
                        } else {
                            "✓"
                        };
                        lines.push(Line::from(vec![
                            Span::styled(icon, Style::default().fg(palette.success)),
                            Span::styled(
                                format!(" {}", entry.text),
                                Style::default().fg(palette.muted),
                            ),
                        ]));
                    }
                    Status::Active => {
                        let icon = tui_running_status_icon(icons, tui_running_status_frame());
                        lines.push(Line::styled(
                            format!("{icon} {}", entry.text),
                            Style::default().fg(palette.accent),
                        ));
                    }
                    Status::Pending => {
                        let icon = if icons == IconMode::Ascii {
                            "[ ]"
                        } else {
                            "○"
                        };
                        lines.push(Line::styled(
                            format!("{icon} {}", entry.text),
                            tui_unexecuted_step_style(),
                        ));
                    }
                }
            }
        }
        if !self.agents.is_empty() {
            if !lines.is_empty() {
                lines.push(Line::default());
            }
            if show_subagents_heading {
                lines.push(Line::styled(
                    "Subagents",
                    Style::default().fg(palette.accent),
                ));
            }
            let label_style = palette.muted_style();
            let value_style = palette.text_style();
            for (index, a) in self.agents.iter().enumerate() {
                let agent_id = a.id().to_owned();
                let task_text = a.task.as_deref().filter(|task| !task.is_empty());
                let status = displayed_agent_status(&a.status);
                let batch_text = match (a.batch_position, a.batch_total) {
                    (Some(position), Some(total)) => Some(format!("{position}/{total}")),
                    _ => None,
                };
                let model_text = a
                    .model
                    .as_deref()
                    .map(str::trim)
                    .filter(|model| !model.is_empty());
                let number = format!("#{}", index + 1);
                let header = AgentHeader {
                    number: &number,
                    indent: agent_indent,
                    name: &a.name,
                    role: &a.role,
                    batch: batch_text.as_deref(),
                    model: model_text,
                    status,
                };
                let original_header = || Line::from(header_spans(header, true, palette));
                let mut toggle: Option<(usize, usize)> = None;
                let mut pushed_header = false;
                if let Some((expanded, text_width)) = visible
                    && let Some(task) = task_text
                {
                    let is_expanded = expanded.contains(&agent_id);
                    let collapsed_truncated = !is_expanded
                        && display_width(task_prefix) + display_width(task) > text_width;
                    if is_expanded || collapsed_truncated {
                        let (line, button) = build_agent_header(
                            index + 1,
                            agent_indent,
                            &a.name,
                            &a.role,
                            batch_text.as_deref(),
                            model_text,
                            status,
                            is_expanded,
                            text_width,
                            icons,
                            palette,
                        );
                        toggle = button;
                        lines.push(line);
                        pushed_header = true;
                    }
                }
                if !pushed_header {
                    lines.push(original_header());
                }
                if let Some((col, width)) = toggle {
                    toggles.push(TaskToggleRow {
                        agent_id: agent_id.clone(),
                        row: lines.len() - 1,
                        col,
                        width,
                    });
                }
                if let Some(task) = task_text {
                    let preview = visible.and_then(|(expanded, text_width)| {
                        if expanded.contains(&agent_id) {
                            None
                        } else {
                            let prefix_width = display_width(task_prefix);
                            if prefix_width + display_width(task) <= text_width {
                                None
                            } else {
                                Some(ellipsis_truncate(
                                    task,
                                    text_width.saturating_sub(prefix_width),
                                    icons,
                                ))
                            }
                        }
                    });
                    lines.push(Line::from(vec![
                        Span::styled(task_prefix, label_style),
                        Span::styled(preview.unwrap_or_else(|| task.to_owned()), value_style),
                    ]));
                }
            }
        }
        if lines.is_empty() {
            lines.push(Line::from("No progress reported"));
        }
        (lines, toggles)
    }

    pub(in crate::tui) fn render_inline_dashboard_panel(
        &self,
        frame: &mut Frame<'_>,
        area: Rect,
        icons: IconMode,
        palette: ThemePalette,
        state: &mut InlineProgressViewState,
    ) -> InlineProgressRenderOutcome {
        if area.width == 0 || area.height == 0 {
            return InlineProgressRenderOutcome { overflows: false };
        }
        if state.view.generation != self.generation {
            state.manual_scroll = false;
            state.view.offset = 0;
        }
        state.view.reconcile(self);
        let count_label = self.count_label();
        let text_width = area.width.saturating_sub(4);
        let (visible_lines, toggles) = self.details_with_toggles(
            icons,
            palette,
            Some((&state.view.expanded, usize::from(text_width))),
        );
        let ProgressRows { lines, starts } = wrap_progress_details(&visible_lines, text_width);
        let title =
            progress_dialog_title(count_label.as_deref(), self.agents.len(), area.width, icons);
        let mut block = panel_block(title, palette).title_style(palette.text_style());
        let content_area = inset_rect(block.inner(area), PROGRESS_DIALOG_HORIZONTAL_PADDING, 0);
        let visible = usize::from(content_area.height);
        let max_offset = lines.len().saturating_sub(visible);
        state
            .view
            .rows
            .refit(starts.clone(), &mut state.view.offset);
        if max_offset > 0 && !state.manual_scroll {
            let active_row = self
                .entries
                .iter()
                .position(|entry| entry.status == Status::Active)
                .map(|index| index.saturating_add(if self.notice.is_some() { 2 } else { 0 }));
            let wrapped =
                active_row.and_then(|row| starts.iter().position(|(logical, _)| *logical == row));
            state.view.offset = wrapped
                .filter(|wrapped| wrapped.saturating_add(1) >= visible)
                .map_or(0, |wrapped| {
                    wrapped
                        .saturating_add(2)
                        .saturating_sub(visible)
                        .min(max_offset)
                });
        }
        state.view.offset = state.view.offset.min(max_offset);
        if max_offset > 0
            && let Some(hint) =
                progress_scroll_hint(icons, state.view.offset, max_offset, area.width)
        {
            block = block.title_bottom(
                Line::from(Span::styled(hint, Style::default().fg(palette.accent))).right_aligned(),
            );
        }
        state.view.rendered = Some(area);
        state.view.toggles.clear();
        clear_surface(frame, area, palette);
        frame.render_widget(block, area);
        if content_area.width == 0 || content_area.height == 0 {
            return InlineProgressRenderOutcome {
                overflows: max_offset > 0,
            };
        }
        populate_progress_toggles(
            content_area,
            visible,
            state.view.offset,
            &starts,
            toggles,
            &mut state.view,
        );
        let rendered_lines: Vec<_> = lines
            .into_iter()
            .skip(state.view.offset)
            .take(visible)
            .collect();
        frame.render_widget(Paragraph::new(rendered_lines), content_area);
        InlineProgressRenderOutcome {
            overflows: max_offset > 0,
        }
    }

    pub(in crate::tui) fn render_anchored_progress_dialog(
        &self,
        frame: &mut Frame<'_>,
        terminal: Rect,
        anchor: Rect,
        icons: IconMode,
        palette: ThemePalette,
        view: &mut ProgressViewState,
    ) -> Option<Rect> {
        let terminal = terminal.intersection(frame.area());
        if terminal.width < 5 || terminal.height < 3 {
            return None;
        }
        let anchor = anchor.intersection(terminal);
        let anchor_visible = !anchor.is_empty();

        let count_label = self.count_label();
        let details = self.details(icons, palette);
        let content_width = details.iter().map(|line| line.width()).max().unwrap_or(0);
        let title_width = progress_title_min_width(count_label.as_deref(), self.agents.len());
        // Grow to the longest rendered line (plus padding and borders) or
        // the combined title row, up to 90% of the terminal width; the
        // previous 76-column cap is preserved on terminals too small for
        // 90% to exceed it.
        let terminal_width = usize::from(terminal.width);
        let width_cap = 76.max(terminal_width * 9 / 10).min(terminal_width);
        let natural_width = content_width
            .saturating_add(4)
            .max(title_width)
            .min(width_cap)
            .min(terminal_width) as u16;

        let above = anchor
            .y
            .saturating_sub(terminal.y)
            .saturating_sub(ANCHORED_DIALOG_GAP);
        let below = terminal
            .bottom()
            .saturating_sub(anchor.bottom())
            .saturating_sub(ANCHORED_DIALOG_GAP);
        let left = anchor
            .x
            .saturating_sub(terminal.x)
            .saturating_sub(ANCHORED_DIALOG_GAP);
        let right = terminal
            .right()
            .saturating_sub(anchor.right())
            .saturating_sub(ANCHORED_DIALOG_GAP);

        let (width, height_limit) = if anchor_visible && above.max(below) >= 3 {
            (natural_width, above.max(below))
        } else if anchor_visible && left.max(right) >= 5 {
            (natural_width.min(left.max(right)), terminal.height)
        } else {
            (natural_width, terminal.height)
        };

        view.reconcile(self);
        let text_width = usize::from(width.saturating_sub(4));
        let (visible_lines, toggles) =
            self.details_with_toggles(icons, palette, Some((&view.expanded, text_width)));
        let model = wrap_progress_details(&visible_lines, width.saturating_sub(4));
        let height = model
            .lines
            .len()
            .saturating_add(2)
            .min(usize::from(height_limit)) as u16;

        let centered = centered_rect(width, height, terminal);
        let placement = anchored_progress_placement(terminal, anchor, centered);
        let area = placement.unwrap_or(centered);
        if placement.is_some() {
            let connector_style = Style::default()
                .fg(frame.buffer_mut()[(anchor.x, anchor.y)].fg)
                .add_modifier(Modifier::BOLD);
            let dialog_anchor = DialogAnchor {
                task_card: true,
                card_area: anchor,
                connector_style,
                ownership_arrow: true,
                subtask_indicator: None,
            };
            let rects = dialog_connector_rects(anchor, area);
            render_dialog_connector(frame.buffer_mut(), &rects, &dialog_anchor, icons);
        }
        render_progress_popup(
            frame,
            area,
            palette,
            model,
            toggles,
            view,
            ProgressDialogTitleSpec {
                checklist_count: count_label.as_deref(),
                agent_count: self.agents.len(),
                icons,
            },
        );
        Some(area)
    }
}

struct TaskToggleRow {
    agent_id: String,
    row: usize,
    col: usize,
    width: usize,
}

fn progress_scroll_hint(
    icons: IconMode,
    offset: usize,
    max_offset: usize,
    width: u16,
) -> Option<&'static str> {
    let ascii = icons == IconMode::Ascii;
    let (full, arrows) = if offset == 0 {
        if ascii {
            ("v Scroll", "v")
        } else {
            ("↓ Scroll", "↓")
        }
    } else if offset >= max_offset {
        if ascii {
            ("^ Scroll", "^")
        } else {
            ("↑ Scroll", "↑")
        }
    } else if ascii {
        ("^v Scroll", "^v")
    } else {
        ("↑↓ Scroll", "↑↓")
    };
    let available = usize::from(width.saturating_sub(2));
    if display_width(full) <= available {
        Some(full)
    } else if display_width(arrows) <= available {
        Some(arrows)
    } else {
        None
    }
}

fn populate_progress_toggles(
    content_area: Rect,
    visible: usize,
    offset: usize,
    starts: &[(usize, usize)],
    toggles: Vec<TaskToggleRow>,
    view: &mut ProgressViewState,
) {
    // Translate logical toggle rows to screen rectangles from the final
    // wrapped rows and scroll offset; off-screen controls get no target.
    for toggle in toggles {
        let Some(wrapped_row) = starts.iter().position(|(row, _)| *row == toggle.row) else {
            continue;
        };
        if wrapped_row < offset || wrapped_row >= offset + visible {
            continue;
        }
        let x = content_area
            .x
            .saturating_add(toggle.col.min(usize::from(u16::MAX)) as u16);
        let y = content_area
            .y
            .saturating_add((wrapped_row - offset).min(usize::from(u16::MAX)) as u16);
        let width = toggle.width.min(usize::from(content_area.width)) as u16;
        if width == 0 || x.saturating_add(width) > content_area.right() {
            continue;
        }
        view.toggles
            .push((toggle.agent_id, Rect::new(x, y, width, 1)));
    }
}

fn agent_task_expandable(progress: &Progress, agent_id: &str) -> bool {
    progress.agents.iter().any(|agent| {
        agent.id() == agent_id && agent.task.as_deref().is_some_and(|task| !task.is_empty())
    })
}

fn ellipsis_truncate(text: &str, max_width: usize, icons: IconMode) -> String {
    if icons == IconMode::Ascii {
        truncate_display_width_ascii(text, max_width)
    } else {
        truncate_display_width(text, max_width)
    }
}

fn displayed_agent_status(status: &str) -> &str {
    let trimmed = status.trim();
    if trimmed.eq_ignore_ascii_case("launching") || trimmed.eq_ignore_ascii_case("launched") {
        ""
    } else {
        trimmed
    }
}

fn agent_name_style(palette: ThemePalette) -> Style {
    Style::default()
        .fg(palette.markdown_warning)
        .add_modifier(Modifier::BOLD)
}

#[derive(Clone, Copy)]
struct AgentHeader<'a> {
    number: &'a str,
    indent: &'a str,
    name: &'a str,
    role: &'a str,
    batch: Option<&'a str>,
    model: Option<&'a str>,
    status: &'a str,
}

fn header_spans(
    header: AgentHeader<'_>,
    wide_status_gap: bool,
    palette: ThemePalette,
) -> Vec<Span<'static>> {
    let mut spans = vec![Span::styled(
        format!("{}{}", header.indent, header.number),
        palette.muted_style(),
    )];
    if !header.name.is_empty() {
        spans.push(Span::raw(" "));
        spans.push(Span::styled(
            header.name.to_owned(),
            agent_name_style(palette),
        ));
    }
    if !header.role.is_empty() {
        spans.push(Span::styled(
            format!(" {}", header.role),
            palette.muted_style(),
        ));
    }
    if let Some(batch) = header.batch.filter(|batch| !batch.is_empty()) {
        spans.push(Span::styled(" · Batch: ", palette.muted_style()));
        spans.push(Span::styled(batch.to_owned(), palette.text_style()));
    }
    if let Some(model) = header.model.filter(|model| !model.is_empty()) {
        spans.push(Span::styled(" · Model: ", palette.muted_style()));
        spans.push(Span::styled(model.to_owned(), palette.text_style()));
    }
    if !header.status.is_empty() {
        spans.push(Span::raw(if wide_status_gap { "  " } else { " " }));
        spans.push(Span::styled(header.status.to_owned(), palette.text_style()));
    }
    spans
}

fn header_width(spans: &[Span<'static>]) -> usize {
    spans.iter().map(|span| display_width(&span.content)).sum()
}

fn header_reduced(indent: &str, number: &str, name: &str, role: &str, status: &str) -> String {
    let mut header = format!("{indent}{number}");
    for part in [name, role, status] {
        if !part.is_empty() {
            header.push(' ');
            header.push_str(part);
        }
    }
    header
}

fn fit_truncated_model(model: &str, max_width: usize, icons: IconMode) -> Option<String> {
    if display_width(model) <= max_width {
        return Some(model.to_owned());
    }
    let ellipsis = if icons == IconMode::Ascii {
        "..."
    } else {
        "…"
    };
    if max_width <= display_width(ellipsis) {
        return None;
    }
    let truncated = ellipsis_truncate(model, max_width, icons);
    if truncated == ellipsis {
        None
    } else {
        Some(truncated)
    }
}

fn try_header_with_button(
    header: Vec<Span<'static>>,
    button: &str,
    avail: usize,
    palette: ThemePalette,
) -> Option<(Line<'static>, Option<(usize, usize)>)> {
    let header_width = header_width(&header);
    let button_width = display_width(button);
    if avail == 0 || header_width + 1 + button_width > avail {
        return None;
    }
    let padding = avail - header_width - button_width;
    let mut spans = header;
    spans.push(Span::raw(" ".repeat(padding)));
    spans.push(Span::styled(
        button.to_owned(),
        Style::default().fg(palette.accent),
    ));
    let line = Line::from(spans);
    Some((line, Some((avail - button_width, button_width))))
}

fn header_role_truncated(
    header: AgentHeader<'_>,
    button: &str,
    avail: usize,
    icons: IconMode,
    palette: ThemePalette,
) -> Option<(Line<'static>, Option<(usize, usize)>)> {
    let without_role = header_reduced(header.indent, header.number, header.name, "", header.status);
    let overhead = display_width(&without_role) + 1 + display_width(button);
    let role_budget = avail.saturating_sub(overhead);
    // The separator before a non-empty role, when present.
    let role_budget = if header.role.is_empty() {
        0
    } else {
        role_budget.saturating_sub(1)
    };
    let role_text = ellipsis_truncate(header.role, role_budget, icons);
    try_header_with_button(
        header_spans(
            AgentHeader {
                role: &role_text,
                batch: None,
                model: None,
                ..header
            },
            false,
            palette,
        ),
        button,
        avail,
        palette,
    )
}

fn header_name_role_truncated(
    header: AgentHeader<'_>,
    button: &str,
    avail: usize,
    icons: IconMode,
    palette: ThemePalette,
) -> Option<(Line<'static>, Option<(usize, usize)>)> {
    let mandatory = header_reduced(header.indent, header.number, "", "", header.status);
    let overhead = display_width(&mandatory) + 1 + display_width(button);
    let name_budget = if header.name.is_empty() {
        0
    } else {
        avail.saturating_sub(overhead).saturating_sub(1)
    };
    let name_text = ellipsis_truncate(header.name, name_budget, icons);
    let with_name = header_reduced(header.indent, header.number, &name_text, "", header.status);
    let remaining = avail
        .saturating_sub(display_width(&with_name) + 1 + display_width(button))
        .saturating_sub(1);
    let role_text = if header.role.is_empty() {
        String::new()
    } else {
        ellipsis_truncate(header.role, remaining, icons)
    };
    try_header_with_button(
        header_spans(
            AgentHeader {
                name: &name_text,
                role: &role_text,
                batch: None,
                model: None,
                ..header
            },
            false,
            palette,
        ),
        button,
        avail,
        palette,
    )
}

fn header_status_truncated(
    header: AgentHeader<'_>,
    button: &str,
    avail: usize,
    icons: IconMode,
    palette: ThemePalette,
) -> Option<(Line<'static>, Option<(usize, usize)>)> {
    if header.status.is_empty() {
        return None;
    }
    let core = format!("{}{}", header.indent, header.number);
    let status_budget = avail.saturating_sub(display_width(&core) + display_width(button) + 2);
    let status_text = ellipsis_truncate(header.status, status_budget, icons);
    let mandatory = header_reduced(header.indent, header.number, "", "", &status_text);
    let name_budget = avail
        .saturating_sub(display_width(&mandatory) + display_width(button) + 1)
        .saturating_sub(1);
    let name_text = if header.name.is_empty() {
        String::new()
    } else {
        ellipsis_truncate(header.name, name_budget, icons)
    };
    let with_name = header_reduced(header.indent, header.number, &name_text, "", &status_text);
    let remaining = avail
        .saturating_sub(display_width(&with_name) + display_width(button) + 1)
        .saturating_sub(1);
    let role_text = if header.role.is_empty() {
        String::new()
    } else {
        ellipsis_truncate(header.role, remaining, icons)
    };
    try_header_with_button(
        header_spans(
            AgentHeader {
                name: &name_text,
                role: &role_text,
                batch: None,
                model: None,
                status: &status_text,
                ..header
            },
            false,
            palette,
        ),
        button,
        avail,
        palette,
    )
}

fn header_model_truncated(
    header: AgentHeader<'_>,
    button: &str,
    avail: usize,
    icons: IconMode,
    palette: ThemePalette,
) -> Option<(Line<'static>, Option<(usize, usize)>)> {
    let without_model = header_spans(
        AgentHeader {
            model: None,
            ..header
        },
        false,
        palette,
    );
    let overhead = header_width(&without_model) + 1 + display_width(button);
    if overhead > avail {
        return None;
    }
    let remaining = avail - overhead;
    let prefix_width = display_width(" · Model: ");
    let fitted_model = header.model.and_then(|model| {
        remaining
            .checked_sub(prefix_width)
            .and_then(|budget| fit_truncated_model(model, budget, icons))
    });
    try_header_with_button(
        header_spans(
            AgentHeader {
                model: fitted_model.as_deref(),
                ..header
            },
            false,
            palette,
        ),
        button,
        avail,
        palette,
    )
}

fn header_batch_omitted(
    header: AgentHeader<'_>,
    button: &str,
    avail: usize,
    palette: ThemePalette,
) -> Option<(Line<'static>, Option<(usize, usize)>)> {
    try_header_with_button(
        header_spans(
            AgentHeader {
                batch: None,
                model: None,
                ..header
            },
            false,
            palette,
        ),
        button,
        avail,
        palette,
    )
}

fn fit_header_for_button(
    header: AgentHeader<'_>,
    button: &str,
    avail: usize,
    icons: IconMode,
    palette: ThemePalette,
) -> Option<(Line<'static>, Option<(usize, usize)>)> {
    try_header_with_button(header_spans(header, false, palette), button, avail, palette)
        .or_else(|| header_model_truncated(header, button, avail, icons, palette))
        .or_else(|| {
            header
                .batch
                .and_then(|_| header_batch_omitted(header, button, avail, palette))
        })
        .or_else(|| header_role_truncated(header, button, avail, icons, palette))
        .or_else(|| header_name_role_truncated(header, button, avail, icons, palette))
}

/// Build a subagent header with a right-aligned task toggle. Fitting
/// degrades right-to-left: wide then reduced status spacing, ellipsized
/// then omitted model, omitted batch, ellipsized role, ellipsized name
/// and role, compact button with the same monotonic ladder, shortened
/// status, and finally no button when even the compact label cannot fit
/// with the mandatory header core. The button is never clipped or wrapped.
#[allow(clippy::too_many_arguments)]
fn build_agent_header(
    index: usize,
    indent: &str,
    name: &str,
    role: &str,
    batch: Option<&str>,
    model: Option<&str>,
    status: &str,
    expanded: bool,
    avail: usize,
    icons: IconMode,
    palette: ThemePalette,
) -> (Line<'static>, Option<(usize, usize)>) {
    let status = displayed_agent_status(status);
    let batch = batch.map(str::trim).filter(|batch| !batch.is_empty());
    let model = model.map(str::trim).filter(|model| !model.is_empty());
    let number = format!("#{index}");
    let header = AgentHeader {
        number: &number,
        indent,
        name,
        role,
        batch,
        model,
        status,
    };
    let full_button = if expanded {
        "[ Show less ]"
    } else {
        "[ Show more ]"
    };
    let compact_button = if expanded { "[ Less ]" } else { "[ More ]" };
    let original_spans = header_spans(header, true, palette);
    if let Some(built) = try_header_with_button(original_spans.clone(), full_button, avail, palette)
    {
        return built;
    }
    if let Some(built) = fit_header_for_button(header, full_button, avail, icons, palette) {
        return built;
    }
    if let Some(built) = fit_header_for_button(header, compact_button, avail, icons, palette) {
        return built;
    }
    if !status.is_empty()
        && let Some(built) = header_status_truncated(header, compact_button, avail, icons, palette)
    {
        return built;
    }
    (Line::from(original_spans), None)
}

struct ProgressRows {
    lines: Vec<Line<'static>>,
    starts: Vec<(usize, usize)>,
}

#[derive(Clone, Copy)]
struct ProgressDialogTitleSpec<'a> {
    checklist_count: Option<&'a str>,
    agent_count: usize,
    icons: IconMode,
}

fn wrap_progress_details(details: &[Line<'static>], text_width: u16) -> ProgressRows {
    let mut starts = Vec::new();
    let mut lines = Vec::new();
    for (index, line) in details.iter().enumerate() {
        lines.extend(ReadingRows::wrap(
            line,
            text_width.max(1),
            index,
            &mut starts,
        ));
    }
    ProgressRows { lines, starts }
}

fn render_progress_popup(
    frame: &mut Frame<'_>,
    area: Rect,
    palette: ThemePalette,
    ProgressRows { lines, starts }: ProgressRows,
    toggles: Vec<TaskToggleRow>,
    view: &mut ProgressViewState,
    title_spec: ProgressDialogTitleSpec<'_>,
) {
    let title = progress_dialog_title(
        title_spec.checklist_count,
        title_spec.agent_count,
        area.width,
        title_spec.icons,
    );
    let block = panel_block(title, palette).title_style(palette.text_style());
    let content_area = inset_rect(block.inner(area), PROGRESS_DIALOG_HORIZONTAL_PADDING, 0);
    view.rows.refit(starts.clone(), &mut view.offset);
    let visible = usize::from(content_area.height);
    view.offset = view.offset.min(lines.len().saturating_sub(visible));
    view.rendered = Some(area);
    view.toggles.clear();
    clear_surface(frame, area, palette);
    frame.render_widget(block, area);
    if content_area.width == 0 || content_area.height == 0 {
        return;
    }
    populate_progress_toggles(content_area, visible, view.offset, &starts, toggles, view);
    let lines: Vec<_> = lines.into_iter().skip(view.offset).take(visible).collect();
    frame.render_widget(Paragraph::new(lines), content_area);
}

fn progress_scroll_key(offset: &mut usize, key: KeyCode) {
    match key {
        KeyCode::Up => *offset = offset.saturating_sub(1),
        KeyCode::Down => *offset = offset.saturating_add(1),
        KeyCode::PageUp => *offset = offset.saturating_sub(10),
        KeyCode::PageDown => *offset = offset.saturating_add(10),
        KeyCode::Home => *offset = 0,
        KeyCode::End => *offset = usize::MAX,
        _ => {}
    }
}

impl ProgressViewState {
    pub(in crate::tui) fn scroll_key(&mut self, key: KeyCode) {
        progress_scroll_key(&mut self.offset, key);
    }

    fn sync_lifecycle(&mut self, generation: u64) {
        if self.generation != generation {
            self.generation = generation;
            self.expanded.clear();
            self.toggles.clear();
        }
    }

    /// Sync expansion state with current progress: a reset or
    /// continuation lifecycle clears prior choices, and choices for
    /// agents that disappeared (or no longer have task text) are dropped.
    /// Newly appearing agents start collapsed simply by being absent.
    pub(in crate::tui) fn reconcile(&mut self, progress: &Progress) {
        self.sync_lifecycle(progress.generation);
        self.expanded
            .retain(|id| agent_task_expandable(progress, id));
    }

    fn forget_agent(&mut self, id: &str) {
        self.expanded.remove(id);
        self.toggles.clear();
    }

    pub(in crate::tui) fn toggle_agent(&mut self, id: &str) {
        if !self.expanded.remove(id) {
            self.expanded.insert(id.to_owned());
        }
    }

    fn toggle_at(&self, column: u16, row: u16) -> Option<String> {
        self.toggles
            .iter()
            .find(|(_, rect)| point_in_rect(column, row, *rect))
            .map(|(id, _)| id.clone())
    }
}

impl TuiApp {
    pub(super) fn tab_progress(&self, id: u64) -> Option<&Progress> {
        match &self.tab_by_id(id)?.kind {
            MainTabKind::ActiveTask(tab) => Some(&self.active_tasks.get(&tab.task_key?)?.progress),
            MainTabKind::CodexSession(tab) => Some(&tab.progress),
            _ => None,
        }
    }

    pub(super) fn agent_progress_progress(&self, id: u64) -> Option<&Progress> {
        match &self.tab_by_id(id)?.kind {
            MainTabKind::ActiveTask(tab) => Some(&self.active_tasks.get(&tab.task_key?)?.progress),
            _ => None,
        }
    }

    fn show_progress_context(&self, id: u64) -> bool {
        !matches!(
            self.tab_by_id(id).map(|tab| &tab.kind),
            Some(MainTabKind::CodexSession(_))
        )
    }

    pub(in crate::tui) fn progress_content_area(&self, mut area: Rect, id: u64) -> Rect {
        if area.height >= 2
            && area.width > 0
            && let Some(progress) = self.tab_progress(id)
            && (progress.notice.is_some()
                || !progress.entries.is_empty()
                || !progress.agents.is_empty()
                || (progress.context.is_some() && self.show_progress_context(id)))
        {
            area.y += 1;
            area.height -= 1;
        }
        area
    }

    pub(super) fn render_progress_summary(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        id: u64,
    ) -> Rect {
        let content = self.progress_content_area(area, id);
        if content != area
            && let Some(progress) = self.tab_progress(id)
        {
            let row = Rect { height: 1, ..area };
            frame.render_widget(
                progress.summary(
                    self.palette,
                    self.show_progress_context(id),
                    row.width.into(),
                ),
                row,
            );
            if self
                .agent_progress_progress(id)
                .is_some_and(Progress::has_dialog_content)
            {
                self.layout.progress_hits.push((row, id));
            }
        }
        content
    }

    pub(super) fn progress_key(&mut self, key: KeyCode) {
        if key == KeyCode::Esc {
            self.progress_dialog = None;
            return;
        }
        let Some((_, view)) = &mut self.progress_dialog else {
            return;
        };
        progress_scroll_key(&mut view.offset, key);
    }

    /// Centered dialog: left presses toggle only an exact header-button
    /// hit; every other press inside or outside stays a no-op. The target
    /// and agent/task are validated against current progress so stale
    /// geometry (closed, retargeted, removed, or reset) never toggles.
    pub(super) fn progress_dialog_mouse(&mut self, mouse: MouseEvent) {
        let Some((id, view)) = &self.progress_dialog else {
            return;
        };
        let Some(agent_id) = view.toggle_at(mouse.column, mouse.row) else {
            return;
        };
        let id = *id;
        let generation = view.generation;
        let validation = self.agent_progress_progress(id).map(|progress| {
            (
                progress.generation,
                agent_task_expandable(progress, &agent_id),
            )
        });
        let Some((current_generation, expandable)) = validation else {
            if let Some((_, view)) = self.progress_dialog.as_mut() {
                view.toggles.clear();
            }
            return;
        };
        let Some((_, view)) = self.progress_dialog.as_mut() else {
            return;
        };
        if current_generation != generation {
            view.sync_lifecycle(current_generation);
            return;
        }
        if !expandable {
            view.forget_agent(&agent_id);
            return;
        }
        view.toggle_agent(&agent_id);
    }

    pub(super) fn render_progress_dialog(&mut self, frame: &mut Frame<'_>, root: Rect) {
        // Take the view state out while borrowing live progress, mirroring
        // the Dashboard dialog render path.
        let Some((id, mut view)) = self.progress_dialog.take() else {
            return;
        };
        let Some(progress) = self.agent_progress_progress(id) else {
            return;
        };
        if !progress.has_dialog_content() {
            return;
        }
        let count_label = progress.count_label();
        let agent_count = progress.agents.len();
        let details = progress.details(self.icon_mode, self.palette);
        // Content-aware width: fit the longest rendered line (plus padding
        // and borders) or the combined title row, up to 90% of the terminal
        // width, keeping the previous 76-column baseline for short content
        // and on small terminals.
        let content_width = details.iter().map(|line| line.width()).max().unwrap_or(0);
        let title_width = progress_title_min_width(count_label.as_deref(), agent_count);
        let terminal_width = usize::from(root.width);
        let width_cap = 76.max(terminal_width * 9 / 10).min(terminal_width);
        let baseline_width = 76.min(terminal_width);
        let width = content_width
            .saturating_add(4)
            .max(title_width)
            .clamp(baseline_width, width_cap.max(baseline_width)) as u16;
        let text_width = usize::from(width.saturating_sub(4));
        view.reconcile(progress);
        let (visible_lines, toggles) = progress.details_with_toggles(
            self.icon_mode,
            self.palette,
            Some((&view.expanded, text_width)),
        );
        let model = wrap_progress_details(&visible_lines, width.saturating_sub(4));
        let terminal_height = usize::from(root.height);
        let height_cap = 22.max(terminal_height * 9 / 10).min(terminal_height);
        let height = (model.lines.len().saturating_add(2))
            .max(22)
            .min(height_cap) as u16;
        let area = centered_rect(width, height, root);
        self.set_cursor_target(None);
        render_progress_popup(
            frame,
            area,
            self.palette,
            model,
            toggles,
            &mut view,
            ProgressDialogTitleSpec {
                checklist_count: count_label.as_deref(),
                agent_count,
                icons: self.icon_mode,
            },
        );
        self.progress_dialog = Some((id, view));
    }

    pub(in crate::tui) fn scroll_dashboard_inline_progress(
        &mut self,
        source: DashboardProgressSource,
        delta: isize,
    ) -> bool {
        let Some(progress) = self.dashboard_progress_for_source(source) else {
            return false;
        };
        if !progress.has_inline_dashboard_content() {
            return false;
        }
        let Some(state) = self.dashboard_inline_progress_views.get(&source) else {
            return false;
        };
        let Some(rendered) = state.view.rendered else {
            return false;
        };
        let generation = progress.generation;
        let view_generation = state.view.generation;
        let expanded = state.view.expanded.clone();
        let visible = usize::from(rendered.height.saturating_sub(2));
        let text_width = rendered.width.saturating_sub(4);
        let (lines, _toggles) = progress.details_with_toggles(
            self.icon_mode,
            self.palette,
            Some((&expanded, usize::from(text_width))),
        );
        let model = wrap_progress_details(&lines, text_width);
        let max_offset = model.lines.len().saturating_sub(visible);
        let Some(state) = self.dashboard_inline_progress_views.get_mut(&source) else {
            return false;
        };
        if view_generation != generation {
            state.view.sync_lifecycle(generation);
            state.view.offset = 0;
            state.manual_scroll = false;
            return true;
        }
        state.manual_scroll = true;
        state.view.offset = state
            .view
            .offset
            .saturating_add_signed(delta)
            .min(max_offset);
        true
    }

    pub(in crate::tui) fn toggle_dashboard_inline_progress_agent(
        &mut self,
        column: u16,
        row: u16,
    ) -> Option<bool> {
        let source = self
            .layout
            .dashboard_inline_progress_hits
            .iter()
            .rev()
            .find(|hit| point_in_rect(column, row, hit.area))
            .map(|hit| hit.source)?;
        let agent_id = {
            let state = self.dashboard_inline_progress_views.get(&source)?;
            state.view.toggle_at(column, row)?
        };
        let validation = self.dashboard_progress_for_source(source).map(|progress| {
            (
                progress.generation,
                agent_task_expandable(progress, &agent_id),
            )
        });
        let Some(state) = self.dashboard_inline_progress_views.get_mut(&source) else {
            return Some(false);
        };
        let Some((generation, expandable)) = validation else {
            state.view.toggles.clear();
            return Some(false);
        };
        if state.view.generation != generation {
            state.view.sync_lifecycle(generation);
            state.view.offset = 0;
            state.manual_scroll = false;
            return Some(false);
        }
        if !expandable {
            state.view.forget_agent(&agent_id);
            return Some(false);
        }
        state.view.toggle_agent(&agent_id);
        Some(true)
    }

    pub(in crate::tui) fn prune_dashboard_inline_progress_views(&mut self) {
        let active_task_keys: BTreeSet<TaskKey> = self.active_tasks.keys().copied().collect();
        let chat_session_ids: BTreeSet<Uuid> = self
            .tabs
            .iter()
            .filter_map(|tab| match &tab.kind {
                MainTabKind::CodexSession(chat) => Some(chat.session_id),
                _ => None,
            })
            .collect();
        self.dashboard_inline_progress_views
            .retain(|source, _| match source {
                DashboardProgressSource::ActiveTask(task_key) => {
                    active_task_keys.contains(task_key)
                }
                DashboardProgressSource::ChatSession(session_id) => {
                    chat_session_ids.contains(session_id)
                }
            });
    }

    fn fresh_dashboard_progress_hit(
        &self,
        target: DashboardProgressHit,
    ) -> Option<DashboardProgressHit> {
        self.layout
            .dashboard_progress_hits
            .iter()
            .find(|hit| {
                hit.pane_id == target.pane_id
                    && hit.tab_id == target.tab_id
                    && hit.selection == target.selection
                    && hit.task_id == target.task_id
                    && hit.source == target.source
                    && hit.reading == target.reading
            })
            .copied()
    }

    fn check_dashboard_progress_dialog(&mut self) -> bool {
        let Some(target) = self
            .dashboard_progress_dialog
            .as_ref()
            .map(|dialog| dialog.target)
        else {
            return false;
        };
        let valid = self
            .fresh_dashboard_progress_hit(target)
            .is_some_and(|fresh| self.dashboard_progress_for_hit(&fresh).is_some());
        if !valid {
            self.dashboard_progress_dialog = None;
        }
        valid
    }

    fn dashboard_progress_dialog_superseded_by_other_overlay(&self) -> bool {
        self.pending_quit.is_some()
            || self.tree.open
            || self.notifications.details_open()
            || self.opencode_view.is_some()
            || self.current_visible_modal_dialog().is_some()
            || self.subtasks.is_some()
            || self.subtask_details.is_some()
            || self.plan_visible()
            || self.onboarding.is_some()
            || self.other_non_footer_overlay_open()
            || self.harness_limits_overlay.is_some()
            || self.recovery_picker.is_some()
    }

    pub(in crate::tui) fn dismiss_superseded_dashboard_progress_dialog(&mut self) {
        if self.dashboard_progress_dialog.is_some()
            && self.dashboard_progress_dialog_superseded_by_other_overlay()
        {
            self.dashboard_progress_dialog = None;
        }
    }

    pub(in crate::tui) fn invalidate_dashboard_progress_geometry(&mut self) {
        if let Some(dialog) = self.dashboard_progress_dialog.as_mut() {
            dialog.view.rendered = None;
            dialog.view.toggles.clear();
        }
    }

    pub(in crate::tui) fn invalidate_progress_dialog_geometry(&mut self) {
        if let Some((_, view)) = self.progress_dialog.as_mut() {
            view.rendered = None;
            view.toggles.clear();
        }
    }

    pub(in crate::tui) fn route_dashboard_progress_input(
        &mut self,
        handle: impl FnOnce(&mut Self),
    ) -> bool {
        if self.dashboard_progress_dialog.is_none() {
            return false;
        }
        if self.check_dashboard_progress_dialog() {
            handle(self);
        }
        true
    }

    pub(in crate::tui) fn open_dashboard_progress_dialog(&mut self, hit: DashboardProgressHit) {
        if self.dashboard_progress_for_hit(&hit).is_none() {
            return;
        }
        self.clear_transient_overlays();
        self.dashboard_progress_dialog = Some(DashboardProgressDialog {
            target: hit,
            view: ProgressViewState::default(),
        });
    }

    pub(in crate::tui) fn dashboard_progress_key(&mut self, key: KeyEvent) {
        if key.kind != KeyEventKind::Press {
            return;
        }
        match key.code {
            KeyCode::Esc => self.dashboard_progress_dialog = None,
            KeyCode::Up
            | KeyCode::Down
            | KeyCode::PageUp
            | KeyCode::PageDown
            | KeyCode::Home
            | KeyCode::End => {
                if let Some(dialog) = self.dashboard_progress_dialog.as_mut() {
                    dialog.view.scroll_key(key.code);
                }
            }
            _ => {}
        }
    }

    pub(in crate::tui) fn dashboard_progress_mouse(&mut self, mouse: MouseEvent) {
        match mouse.kind {
            MouseEventKind::ScrollDown | MouseEventKind::ScrollUp => {
                let code = if mouse.kind == MouseEventKind::ScrollDown {
                    KeyCode::Down
                } else {
                    KeyCode::Up
                };
                if let Some(dialog) = self.dashboard_progress_dialog.as_mut() {
                    dialog.view.scroll_key(code);
                }
            }
            MouseEventKind::Down(MouseButton::Left) => {
                let Some((target, rendered, toggled)) =
                    self.dashboard_progress_dialog.as_ref().map(|dialog| {
                        (
                            dialog.target,
                            dialog.view.rendered,
                            dialog.view.toggle_at(mouse.column, mouse.row),
                        )
                    })
                else {
                    return;
                };
                // Button hits are checked before dismissal so toggling a
                // task never closes the dialog or activates anything
                // underneath. Stale geometry (retargeted, removed, or a
                // reset lifecycle) is ignored.
                if let Some(agent_id) = toggled {
                    let validation = self.fresh_dashboard_progress_hit(target).and_then(|fresh| {
                        self.dashboard_progress_for_hit(&fresh).map(|progress| {
                            (
                                progress.generation,
                                agent_task_expandable(progress, &agent_id),
                            )
                        })
                    });
                    let current_generation = self
                        .dashboard_progress_dialog
                        .as_ref()
                        .map(|dialog| dialog.view.generation);
                    if let Some(dialog) = self.dashboard_progress_dialog.as_mut() {
                        match validation {
                            Some((generation, true)) if current_generation == Some(generation) => {
                                dialog.view.toggle_agent(&agent_id);
                                return;
                            }
                            Some((generation, expandable)) => {
                                if current_generation != Some(generation) {
                                    dialog.view.sync_lifecycle(generation);
                                } else if !expandable {
                                    dialog.view.forget_agent(&agent_id);
                                }
                            }
                            None => dialog.view.toggles.clear(),
                        }
                    }
                    // Stale rectangle: fall through to the usual
                    // inside/outside handling without toggling.
                }
                if let Some(fresh) = self.fresh_dashboard_progress_hit(target)
                    && point_in_rect(mouse.column, mouse.row, fresh.area)
                {
                    self.dashboard_progress_dialog = None;
                    return;
                }
                if rendered.is_some_and(|area| point_in_rect(mouse.column, mouse.row, area)) {
                    return;
                }
                self.dashboard_progress_dialog = None;
            }
            _ => {}
        }
    }

    pub(in crate::tui) fn render_dashboard_progress_dialog(
        &mut self,
        frame: &mut Frame<'_>,
        root: Rect,
    ) -> bool {
        // Keep the scroll state local while borrowing live progress from the app.
        let Some(mut dialog) = self.dashboard_progress_dialog.take() else {
            return false;
        };
        let Some(fresh) = self.fresh_dashboard_progress_hit(dialog.target) else {
            return false;
        };
        let Some(progress) = self.dashboard_progress_for_hit(&fresh) else {
            return false;
        };
        let rendered = progress.render_anchored_progress_dialog(
            frame,
            root,
            fresh.card_area,
            self.icon_mode,
            self.palette,
            &mut dialog.view,
        );
        if rendered.is_none() {
            return false;
        }
        self.set_cursor_target(None);
        dialog.target = fresh;
        self.dashboard_progress_dialog = Some(dialog);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_progress::{Entry, Update};
    use ratatui::{Terminal, backend::TestBackend, buffer::Buffer};

    #[test]
    fn agent_progress_drops_agent_count_before_context() {
        let palette = ThemePalette::default();
        let mut progress = Progress {
            context: Some(Context {
                used: 1,
                capacity: None,
            }),
            ..Default::default()
        };
        let tool = serde_json::json!({"title":"launch_subagent"});
        progress.apply(crate::agent_progress::acp_tool("call", &tool, false).unwrap());
        assert_eq!(progress.summary(palette, true, 6).to_string(), "Ctx 1");
        assert_eq!(progress.summary(palette, false, 8).to_string(), "Agents 1");
        assert!(
            progress
                .summary(palette, true, 60)
                .to_string()
                .contains("Agents 1")
        );
        let details = progress.details(IconMode::Ascii, palette);
        assert!(
            details.iter().all(|line| line.to_string() != "Subagents"),
            "{:?}",
            line_texts(&details)
        );
        assert!(
            details
                .iter()
                .any(|line| line.to_string().starts_with("#1")),
            "{:?}",
            line_texts(&details)
        );
    }

    #[test]
    fn agent_progress_context_thresholds() {
        let palette = ThemePalette::default();
        let base = palette.muted_style();
        for (used, color) in [
            (799, palette.muted),
            (800, palette.warning),
            (949, palette.warning),
            (950, palette.error),
        ] {
            let ctx = Context {
                used,
                capacity: Some(1000),
            };
            assert_eq!(ctx.style(base, palette).fg, Some(color));
        }
    }

    fn entry(text: &str, status: Status) -> Entry {
        Entry {
            text: text.to_owned(),
            status,
        }
    }

    #[test]
    fn antigravity_update_steps_replacement_count_label() {
        fn call(steps: serde_json::Value) -> Update {
            let wire = serde_json::json!({
                "title": "Run update_steps",
                "rawInput": {"steps": steps},
            });
            crate::agent_progress::antigravity_checklist(&wire, &wire).unwrap()
        }
        let mut initial = Vec::new();
        for i in 1..=9 {
            initial.push(serde_json::json!({
                "title": format!("Step {i}"),
                "status": if i == 1 { "in_progress" } else { "pending" },
            }));
        }
        let mut progress = Progress::default();
        progress.apply(call(serde_json::json!(initial)));
        assert_eq!(progress.count_label().as_deref(), Some("0/9"));

        let replacement = (1..=3)
            .map(|i| {
                serde_json::json!({
                    "title": format!("Done {i}"),
                    "status": "done",
                })
            })
            .collect::<Vec<_>>();
        progress.apply(call(serde_json::json!(replacement)));
        assert_eq!(progress.count_label().as_deref(), Some("3/3"));
    }

    #[test]
    fn agent_progress_dialog_content_ignores_context_alone() {
        let context = Some(Context {
            used: 42000,
            capacity: Some(200000),
        });
        assert!(!Progress::default().has_dialog_content());
        assert!(
            !Progress {
                context,
                ..Default::default()
            }
            .has_dialog_content()
        );
        assert!(
            Progress {
                notice: Some("Provider notice".to_owned()),
                context,
                ..Default::default()
            }
            .has_dialog_content()
        );
        assert!(
            Progress {
                context,
                entries: vec![entry("Step", Status::Pending)],
                ..Default::default()
            }
            .has_dialog_content()
        );
        let mut agents_only = Progress {
            context,
            ..Default::default()
        };
        agents_only.apply(
            crate::agent_progress::acp_tool(
                "call",
                &serde_json::json!({"title": "launch_subagent"}),
                false,
            )
            .unwrap(),
        );
        assert!(agents_only.has_dialog_content());
        agents_only.agents.clear();
        assert!(!agents_only.has_dialog_content());
    }

    #[test]
    fn enriched_antigravity_details_show_only_reported_fields() {
        let palette = ThemePalette::default();
        let mut progress = Progress::default();
        let batch = serde_json::json!({
            "title":"Run invoke_subagent","status":"in_progress",
            "rawInput":{"Subagents":[
                {"Role":"Alpha","TypeName":"explore","Prompt":"inspect the parser","Model":"model-a"},
                {"Role":"Beta","TypeName":"review"}
            ]}
        });
        progress.apply(crate::agent_progress::acp_tool("call", &batch, false).unwrap());
        let lines: Vec<String> = progress
            .details(IconMode::Unicode, palette)
            .iter()
            .map(|line| line.to_string())
            .collect();
        assert_eq!(lines[0], "#1 Alpha explore · Batch: 1/2 · Model: model-a");
        assert_eq!(lines[1], "  Task: inspect the parser");
        assert_eq!(lines[2], "#2 Beta review · Batch: 2/2");
        assert_eq!(lines.len(), 3, "{lines:?}");
        assert!(lines.iter().all(|line| line != "Subagents"), "{lines:?}");
        assert!(
            lines
                .iter()
                .all(|line| !line.starts_with("    Batch:") && !line.starts_with("    Model:")),
            "{lines:?}"
        );
        assert!(
            lines.iter().all(|line| !line.contains("Activity")
                && !line.contains("Message")
                && !line.contains("latest")),
            "{lines:?}"
        );
        // A single launch shows only its launch line, no batch or empty labels.
        let mut single = Progress::default();
        let solo = serde_json::json!({
            "title":"Run invoke_subagent","status":"completed",
            "rawInput":{"Role":"Solo","TypeName":"explore","Prompt":"do it"}
        });
        single.apply(crate::agent_progress::acp_tool("solo", &solo, false).unwrap());
        let lines: Vec<String> = single
            .details(IconMode::Unicode, palette)
            .iter()
            .map(|line| line.to_string())
            .collect();
        assert_eq!(lines[0], "#1 Solo explore");
        assert_eq!(lines[1], "  Task: do it");
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert!(lines.iter().all(|line| !line.contains("Batch:")
            && !line.contains("Model:")
            && !line.contains("Launch:")
            && !line.contains("launched")));
        // Providers without launch details keep the single-line rows.
        let mut plain = Progress::default();
        let event = serde_json::json!({"threadId":"p","turnId":"t","item":{"type":"subAgentActivity","agentThreadId":"c","agentPath":"child","agentRole":"worker","kind":"running"}});
        plain.apply(crate::agent_progress::codex("item/completed", &event, "p", "t").unwrap());
        let lines: Vec<String> = plain
            .details(IconMode::Unicode, palette)
            .iter()
            .map(|line| line.to_string())
            .collect();
        assert_eq!(lines, ["#1 child worker  running"]);
    }

    #[test]
    fn agents_only_progress_renders_anchored_dialog_and_scrolls_long_tasks() {
        let mut progress = Progress::default();
        let long_task = "word ".repeat(40).trim().to_owned();
        let batch = serde_json::json!({
            "title":"Run invoke_subagent","status":"in_progress",
            "rawInput":{"Subagents":[
                {"Role":"Alpha","TypeName":"explore","Prompt":long_task},
                {"Role":"Beta","TypeName":"review","Prompt":"short task"}
            ]}
        });
        progress.apply(crate::agent_progress::acp_tool("call", &batch, false).unwrap());
        assert!(progress.has_dialog_content());
        assert!(progress.entries.is_empty());
        let mut scroll = ProgressViewState::default();
        let (rect, buffer) = anchored_render(
            &progress,
            Rect::new(0, 0, 60, 10),
            Rect::new(20, 1, 10, 1),
            IconMode::Unicode,
            &mut scroll,
        );
        let rect = rect.expect("agents-only anchored dialog");
        let text = buffer_text(&buffer);
        let palette = ThemePalette::default();
        let title_row = buffer_row_text(&buffer, rect, rect.y);
        assert!(title_row.starts_with("┌Subagents 2"), "{title_row}");
        for offset in 1..1 + "Subagents 2".len() as u16 {
            let cell = &buffer[(rect.x + offset, rect.y)];
            assert_eq!(cell.fg, palette.text, "title {offset}");
            assert!(
                !cell.modifier.contains(Modifier::BOLD),
                "title bold {offset}"
            );
        }
        for y in rect.y + 1..rect.bottom() - 1 {
            let row = buffer_row_text(&buffer, rect, y);
            assert!(!row.contains("Subagents"), "body row {y}: {row}");
        }
        let first_body = buffer_row_text(&buffer, rect, rect.y + 1);
        assert!(first_body.starts_with("│ #1 Alpha"), "{first_body}");
        assert!(text.contains("Batch: 1/2"), "{text}");
        // Collapsed by default: a one-line preview with a header toggle,
        // not the full forty-word task.
        assert!(text.contains("[ Show more ]"), "{text}");
        assert!(text.contains('…'), "{text}");
        assert!(text.matches("word").count() < 40, "{text}");
        assert_eq!(scroll.toggles.len(), 1, "{text}");
        // Expanding wraps the complete task.
        scroll.expanded.insert(progress.agents[0].id().to_owned());
        scroll.scroll_key(KeyCode::Home);
        let (_, buffer) = anchored_render(
            &progress,
            Rect::new(0, 0, 60, 10),
            Rect::new(20, 1, 10, 1),
            IconMode::Unicode,
            &mut scroll,
        );
        let text = buffer_text(&buffer);
        assert!(text.contains("[ Show less ]"), "{text}");
        // Scrolling reaches the second child, whose task has no toggle.
        scroll.scroll_key(KeyCode::End);
        let (_, buffer) = anchored_render(
            &progress,
            Rect::new(0, 0, 60, 10),
            Rect::new(20, 1, 10, 1),
            IconMode::Unicode,
            &mut scroll,
        );
        let text = buffer_text(&buffer);
        assert!(text.contains("#2 Beta review"), "{text}");
        assert!(text.contains("short task"), "{text}");
        let _ = rect;
    }

    fn sample_progress() -> Progress {
        let mut progress = Progress {
            notice: Some("Provider notice here".to_owned()),
            context: Some(Context {
                used: 42000,
                capacity: Some(200000),
            }),
            entries: vec![
                entry("First done", Status::Completed),
                entry("Second active", Status::Active),
                entry("Third pending", Status::Pending),
                entry("Fourth pending", Status::Pending),
            ],
            ..Default::default()
        };
        for (id, name, role) in [("a1", "Alpha", "researcher"), ("a2", "Beta", "reviewer")] {
            let tool = serde_json::json!({
                "title": "launch_subagent",
                "rawInput": {"name": name, "role": role},
            });
            progress.apply(crate::agent_progress::acp_tool(id, &tool, false).unwrap());
        }
        progress
    }

    fn simple_progress() -> Progress {
        Progress {
            context: Some(Context {
                used: 1,
                capacity: None,
            }),
            ..Default::default()
        }
    }

    fn numbered_progress(count: usize) -> Progress {
        Progress {
            entries: (0..count)
                .map(|i| entry(&format!("Item {i:02}"), Status::Pending))
                .collect(),
            ..Default::default()
        }
    }

    fn anchored_render(
        progress: &Progress,
        terminal: Rect,
        anchor: Rect,
        icons: IconMode,
        scroll: &mut ProgressViewState,
    ) -> (Option<Rect>, Buffer) {
        let width = terminal.x.saturating_add(terminal.width);
        let height = terminal.y.saturating_add(terminal.height);
        let mut term = Terminal::new(TestBackend::new(width, height)).unwrap();
        let mut rendered = None;
        term.draw(|frame| {
            rendered = progress.render_anchored_progress_dialog(
                frame,
                terminal,
                anchor,
                icons,
                ThemePalette::default(),
                scroll,
            );
        })
        .unwrap();
        (rendered, term.backend().buffer().clone())
    }

    fn buffer_text(buffer: &Buffer) -> String {
        (0..buffer.area.height)
            .map(|y| {
                (0..buffer.area.width)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn buffer_row_text(buffer: &Buffer, area: Rect, y: u16) -> String {
        (area.x..area.x.saturating_add(area.width))
            .map(|x| buffer[(x, y)].symbol())
            .collect()
    }

    #[test]
    fn agent_progress_anchored_details_fidelity_and_styles() {
        let palette = ThemePalette::default();
        let progress = sample_progress();
        let lines: Vec<String> = progress
            .details(IconMode::Unicode, palette)
            .iter()
            .map(|line| line.to_string())
            .collect();
        assert_eq!(lines[0], "Provider notice here");
        assert_eq!(lines[1], "");
        assert_eq!(lines[2], "✓ First done");
        // The active marker is the shared animated running icon.
        let active_icon = tui_running_status_icon(IconMode::Unicode, tui_running_status_frame());
        assert!(
            (0..4).any(|frame| lines[3]
                == format!(
                    "{} Second active",
                    tui_running_status_icon(IconMode::Unicode, frame)
                )),
            "active line {:?} should use a running icon (frame icon {active_icon:?})",
            lines[3]
        );
        assert!(
            active_icon == "◐" || active_icon == "◓" || active_icon == "◑" || active_icon == "◒"
        );
        assert_eq!(lines[4], "○ Third pending");
        assert_eq!(lines[5], "○ Fourth pending");
        assert_eq!(lines[6], "");
        assert_eq!(lines[7], "Subagents");
        assert_eq!(lines[8], "  #1 Alpha researcher");
        assert_eq!(lines[9], "  #2 Beta reviewer");
        assert_eq!(lines.len(), 10, "{lines:?}");
        assert!(
            lines
                .iter()
                .all(|line| !line.contains("launching") && !line.contains("Launch:")),
            "{lines:?}"
        );
        assert!(
            lines.iter().all(|line| !line.contains("Context window")
                && !line.contains("tokens")
                && !line.contains("42,000")),
            "{lines:?}"
        );
        let unicode = progress.details(IconMode::Unicode, palette);
        // Completed: flush success marker and muted text.
        assert_eq!(unicode[2].to_string(), "✓ First done");
        assert_eq!(unicode[2].spans.len(), 2, "{:?}", unicode[2].spans);
        assert_eq!(unicode[2].spans[0].content, "✓");
        assert_eq!(unicode[2].spans[0].style.fg, Some(palette.success));
        assert_eq!(unicode[2].spans[1].content, " First done");
        assert_eq!(unicode[2].spans[1].style.fg, Some(palette.muted));
        assert_eq!(unicode[3].style.fg, Some(palette.accent));
        // Pending: the whole row (marker and text) uses the shared
        // unexecuted-step style, not the theme muted color.
        assert_eq!(unicode[4].style.fg, Some(Color::DarkGray));
        assert_eq!(unicode[4].style, tui_unexecuted_step_style());
        assert_eq!(unicode[4].to_string(), "○ Third pending");
        assert_eq!(unicode[4].spans[0].content, "○ Third pending");
        assert_eq!(unicode[5].style.fg, Some(Color::DarkGray));
        assert_eq!(unicode[5].style, tui_unexecuted_step_style());
        assert_eq!(unicode[7].style.fg, Some(palette.accent));
        // Subagent header spans: number and role muted, name bold warning.
        assert_eq!(unicode[8].spans.len(), 4, "{:?}", unicode[8].spans);
        assert_eq!(unicode[8].spans[0].content, "  #1");
        assert_eq!(unicode[8].spans[0].style.fg, Some(palette.muted));
        assert_eq!(unicode[8].spans[1].content, " ");
        assert_eq!(unicode[8].spans[2].content, "Alpha");
        assert_eq!(unicode[8].spans[2].style.fg, Some(palette.markdown_warning));
        assert!(
            unicode[8].spans[2]
                .style
                .add_modifier
                .contains(Modifier::BOLD)
        );
        assert_eq!(unicode[8].spans[3].content, " researcher");
        assert_eq!(unicode[8].spans[3].style.fg, Some(palette.muted));

        let ascii: Vec<String> = progress
            .details(IconMode::Ascii, palette)
            .iter()
            .map(|line| line.to_string())
            .collect();
        assert_eq!(ascii[2], "[x] First done");
        assert!(
            (0..4).any(|frame| {
                ascii[3]
                    == format!(
                        "{} Second active",
                        tui_running_status_icon(IconMode::Ascii, frame)
                    )
            }),
            "ascii active line {:?}",
            ascii[3]
        );
        assert_eq!(ascii[4], "[ ] Third pending");
        let ascii_lines = progress.details(IconMode::Ascii, palette);
        assert_eq!(ascii_lines[2].spans.len(), 2, "{:?}", ascii_lines[2].spans);
        assert_eq!(ascii_lines[2].spans[0].content, "[x]");
        assert_eq!(ascii_lines[2].spans[0].style.fg, Some(palette.success));
        assert_eq!(ascii_lines[2].spans[1].content, " First done");
        assert_eq!(ascii_lines[2].spans[1].style.fg, Some(palette.muted));
        assert_eq!(ascii_lines[3].style.fg, Some(palette.accent));
        assert_eq!(ascii_lines[4].style.fg, Some(Color::DarkGray));
        assert_eq!(ascii_lines[4].style, tui_unexecuted_step_style());
        assert_eq!(ascii_lines[4].spans[0].content, "[ ] Third pending");
        let nerd: Vec<String> = progress
            .details(IconMode::Nerd, palette)
            .iter()
            .map(|line| line.to_string())
            .collect();
        assert!(
            (0..4).any(|frame| {
                nerd[3]
                    == format!(
                        "{} Second active",
                        tui_running_status_icon(IconMode::Nerd, frame)
                    )
            }),
            "nerd active line {:?}",
            nerd[3]
        );

        // A populated context value never reaches dialog details; the
        // summary keeps the label, percentage, and warning colors.
        for (used, capacity, expected_summary, color) in [
            (158_000, Some(200_000), "Ctx 79%", palette.accent),
            (160_000, Some(200_000), "Ctx 80%", palette.warning),
            (188_000, Some(200_000), "Ctx 94%", palette.warning),
            (190_000, Some(200_000), "Ctx 95%", palette.error),
            (42_000, None, "Ctx 42k", palette.accent),
            (42_000, Some(0), "Ctx 42k", palette.accent),
        ] {
            let progress = Progress {
                context: Some(Context { used, capacity }),
                ..Default::default()
            };
            let detail_lines: Vec<String> = progress
                .details(IconMode::Unicode, palette)
                .iter()
                .map(|line| line.to_string())
                .collect();
            assert_eq!(detail_lines, ["No progress reported"]);
            assert!(
                detail_lines
                    .iter()
                    .all(|line| !line.contains("Context window") && !line.contains("tokens")),
                "{detail_lines:?}"
            );
            let summary = progress.summary(palette, true, 80);
            assert_eq!(summary.to_string(), expected_summary);
            assert_eq!(summary.spans[0].style.fg, Some(color), "{summary}");
        }

        for (status, color) in [
            (Status::Completed, palette.muted),
            (Status::Active, palette.accent),
            (Status::Pending, Color::DarkGray),
        ] {
            let wrapped = Progress {
                entries: vec![entry(&"x".repeat(40), status)],
                ..Default::default()
            };
            let (rect, buffer) = anchored_render(
                &wrapped,
                Rect::new(0, 0, 24, 20),
                Rect::new(8, 1, 8, 1),
                IconMode::Unicode,
                &mut ProgressViewState::default(),
            );
            let rect = rect.expect("wrapped popup");
            let mut cells = 0;
            for y in rect.y + 1..rect.bottom() - 1 {
                for x in rect.x + 2..rect.right() - 2 {
                    let cell = &buffer[(x, y)];
                    if cell.symbol() == "x" {
                        assert_eq!(cell.fg, color);
                        cells += 1;
                    }
                }
            }
            assert_eq!(cells, 40, "{}", buffer_text(&buffer));
            // The marker cell keeps its own status color after wrapping:
            // success for completed (the only success cell), DarkGray for
            // pending, and accent for active.
            match status {
                Status::Completed => {
                    let mut markers = 0;
                    let mut success_cells = 0;
                    for y in rect.y + 1..rect.bottom() - 1 {
                        for x in rect.x + 1..rect.right() - 1 {
                            let cell = &buffer[(x, y)];
                            if cell.symbol() == "✓" {
                                assert_eq!(cell.fg, palette.success);
                                markers += 1;
                            }
                            if cell.fg == palette.success {
                                success_cells += 1;
                            }
                        }
                    }
                    assert_eq!(markers, 1, "{}", buffer_text(&buffer));
                    assert_eq!(success_cells, 1, "{}", buffer_text(&buffer));
                }
                Status::Pending => {
                    let mut markers = 0;
                    for y in rect.y + 1..rect.bottom() - 1 {
                        for x in rect.x + 1..rect.right() - 1 {
                            let cell = &buffer[(x, y)];
                            if cell.symbol() == "○" {
                                assert_eq!(cell.fg, Color::DarkGray);
                                markers += 1;
                            }
                        }
                    }
                    assert_eq!(markers, 1, "{}", buffer_text(&buffer));
                }
                Status::Active => {
                    let mut markers = 0;
                    for y in rect.y + 1..rect.bottom() - 1 {
                        for x in rect.x + 1..rect.right() - 1 {
                            let cell = &buffer[(x, y)];
                            if ["◐", "◓", "◑", "◒"].contains(&cell.symbol()) {
                                assert_eq!(cell.fg, palette.accent);
                                markers += 1;
                            }
                        }
                    }
                    assert_eq!(markers, 1, "{}", buffer_text(&buffer));
                }
            }
        }

        // Focused rendered-dialog check: a wrapped completed row keeps its
        // continuation text muted while the leading marker is the only
        // success-colored cell in the dialog.
        let long_text = "xxxx ".repeat(10);
        let wrapped_completed = Progress {
            entries: vec![entry(long_text.trim(), Status::Completed)],
            ..Default::default()
        };
        let (rect, buffer) = anchored_render(
            &wrapped_completed,
            Rect::new(0, 0, 24, 20),
            Rect::new(8, 1, 8, 1),
            IconMode::Unicode,
            &mut ProgressViewState::default(),
        );
        let rect = rect.expect("wrapped completed popup");
        let mut marker: Option<(u16, u16)> = None;
        let mut success_cells = 0;
        let mut first_row_text = 0;
        let mut continuation_text = 0;
        for y in rect.y + 1..rect.bottom() - 1 {
            for x in rect.x + 1..rect.right() - 1 {
                let cell = &buffer[(x, y)];
                if cell.symbol() == "✓" {
                    assert_eq!(cell.fg, palette.success);
                    marker = Some((x, y));
                }
                if cell.fg == palette.success {
                    success_cells += 1;
                }
                if cell.symbol() == "x" {
                    assert_eq!(cell.fg, palette.muted, "text cell ({x}, {y})");
                    match marker {
                        Some((_, marker_y)) if y > marker_y => continuation_text += 1,
                        _ => first_row_text += 1,
                    }
                }
            }
        }
        assert!(marker.is_some(), "{}", buffer_text(&buffer));
        assert_eq!(success_cells, 1, "{}", buffer_text(&buffer));
        assert!(first_row_text > 0, "{}", buffer_text(&buffer));
        assert!(continuation_text > 0, "{}", buffer_text(&buffer));
    }

    #[test]
    fn agent_progress_pending_rows_use_dark_gray_across_themes() {
        let progress = sample_progress();
        for palette in [
            ThemePalette::default_theme(),
            ThemePalette::dark(),
            ThemePalette::light(),
            ThemePalette::high_contrast(),
        ] {
            for icons in [IconMode::Unicode, IconMode::Ascii] {
                let lines = progress.details(icons, palette);
                // Completed keeps its success marker and muted text.
                assert_eq!(
                    lines[2].spans[0].style.fg,
                    Some(palette.success),
                    "completed marker {palette:?} {icons:?}"
                );
                assert_eq!(
                    lines[2].spans[1].style.fg,
                    Some(palette.muted),
                    "completed text {palette:?} {icons:?}"
                );
                // Active remains accent-colored.
                assert_eq!(
                    lines[3].style.fg,
                    Some(palette.accent),
                    "active row {palette:?} {icons:?}"
                );
                // Pending rows are always DarkGray, regardless of theme.
                for index in [4, 5] {
                    assert_eq!(
                        lines[index].style.fg,
                        Some(Color::DarkGray),
                        "pending row {index} {palette:?} {icons:?}"
                    );
                    assert_eq!(
                        lines[index].style,
                        tui_unexecuted_step_style(),
                        "pending style {index} {palette:?} {icons:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn agent_progress_anchored_natural_sizing() {
        let mut scroll = ProgressViewState::default();
        let (rect, buffer) = anchored_render(
            &simple_progress(),
            Rect::new(0, 0, 80, 24),
            Rect::new(10, 2, 8, 1),
            IconMode::Unicode,
            &mut scroll,
        );
        // Direct rendering of context-only progress keeps the defensive
        // empty dialog; live UI paths never open it (see dialog tests).
        assert_eq!(rect, Some(Rect::new(2, 5, 24, 3)));
        let rect = rect.unwrap();
        let title_row = buffer_row_text(&buffer, rect, rect.y);
        assert!(title_row.contains("Agent Progress"), "{title_row}");
        assert_eq!(buffer[(rect.x + 1, rect.y + 1)].symbol(), " ");
        assert_eq!(buffer[(rect.x + 2, rect.y + 1)].symbol(), "N");
        assert_eq!(
            buffer[(rect.x.saturating_add(rect.width - 2), rect.y + 1)].symbol(),
            " "
        );
        let text = buffer_text(&buffer);
        assert!(text.contains("No progress reported"), "{text}");
        assert!(!text.contains("Context window"), "{text}");
        assert!(!text.contains("tokens"), "{text}");

        let mut scroll = ProgressViewState::default();
        let (rect, buffer) = anchored_render(
            &Progress::default(),
            Rect::new(0, 0, 80, 24),
            Rect::new(10, 2, 8, 1),
            IconMode::Unicode,
            &mut scroll,
        );
        assert_eq!(rect, Some(Rect::new(2, 5, 24, 3)));
        assert!(buffer_text(&buffer).contains("No progress reported"));

        let wide = Progress {
            entries: vec![entry(&"界".repeat(10), Status::Completed)],
            ..Default::default()
        };
        let mut scroll = ProgressViewState::default();
        let (rect, buffer) = anchored_render(
            &wide,
            Rect::new(0, 0, 80, 24),
            Rect::new(30, 2, 10, 1),
            IconMode::Unicode,
            &mut scroll,
        );
        assert_eq!(rect, Some(Rect::new(22, 5, 26, 3)));
        assert!(
            buffer_text(&buffer).contains("界"),
            "{}",
            buffer_text(&buffer)
        );

        let long = Progress {
            entries: vec![entry(&"x".repeat(100), Status::Pending)],
            ..Default::default()
        };
        let mut scroll = ProgressViewState::default();
        let (rect, buffer) = anchored_render(
            &long,
            Rect::new(0, 0, 120, 24),
            Rect::new(50, 2, 10, 1),
            IconMode::Unicode,
            &mut scroll,
        );
        // The longest line (102 cells) plus padding and the title row fit
        // exactly without wrapping.
        assert_eq!(rect.map(|r| (r.width, r.height)), Some((106, 3)));
        assert!(buffer_text(&buffer).contains(&"x".repeat(100)));

        // Growth stops at 90% of the terminal width.
        let huge = Progress {
            entries: vec![entry(&"x".repeat(300), Status::Pending)],
            ..Default::default()
        };
        let mut scroll = ProgressViewState::default();
        let (rect, _) = anchored_render(
            &huge,
            Rect::new(0, 0, 200, 24),
            Rect::new(90, 2, 10, 1),
            IconMode::Unicode,
            &mut scroll,
        );
        assert_eq!(rect.map(|r| r.width), Some(180));

        let mut scroll = ProgressViewState::default();
        let (rect, _) = anchored_render(
            &long,
            Rect::new(0, 0, 60, 24),
            Rect::new(20, 2, 10, 1),
            IconMode::Unicode,
            &mut scroll,
        );
        assert_eq!(rect.map(|r| r.width), Some(60));
    }

    #[test]
    fn agent_progress_anchored_vertical_placement() {
        let cases = [
            // Near the top: below, exactly two cells under the anchor.
            (
                Rect::new(0, 0, 80, 24),
                Rect::new(30, 0, 10, 1),
                Rect::new(23, 3, 24, 3),
            ),
            // Near the bottom: above, exactly two cells over the anchor.
            (
                Rect::new(0, 0, 80, 24),
                Rect::new(30, 22, 10, 1),
                Rect::new(23, 17, 24, 3),
            ),
            // Equal vertical space: below wins the tie.
            (
                Rect::new(0, 0, 80, 24),
                Rect::new(30, 11, 10, 2),
                Rect::new(23, 15, 24, 3),
            ),
            // Horizontal clamping at both edges.
            (
                Rect::new(0, 0, 80, 24),
                Rect::new(0, 2, 4, 1),
                Rect::new(0, 5, 24, 3),
            ),
            (
                Rect::new(0, 0, 80, 24),
                Rect::new(76, 2, 4, 1),
                Rect::new(56, 5, 24, 3),
            ),
            // Exactly three usable rows below still selects vertical placement.
            (
                Rect::new(0, 0, 80, 10),
                Rect::new(30, 3, 10, 2),
                Rect::new(23, 7, 24, 3),
            ),
            // Nonzero terminal origin.
            (
                Rect::new(5, 5, 80, 24),
                Rect::new(35, 7, 10, 1),
                Rect::new(28, 10, 24, 3),
            ),
        ];
        for (terminal, anchor, expected) in cases {
            let mut scroll = ProgressViewState::default();
            let (rect, _) = anchored_render(
                &simple_progress(),
                terminal,
                anchor,
                IconMode::Unicode,
                &mut scroll,
            );
            assert_eq!(rect, Some(expected), "anchor {anchor:?}");
        }
    }

    #[test]
    fn agent_progress_anchored_side_placement_and_recovery() {
        let progress = sample_progress();
        let cases = [
            // Both vertical spaces are below three rows; the wider right side wins
            // and the popup width shrinks to the usable side space.
            (
                Rect::new(0, 0, 80, 8),
                Rect::new(30, 3, 10, 2),
                Rect::new(42, 0, 31, 8),
            ),
            // The wider left side wins.
            (
                Rect::new(0, 0, 80, 8),
                Rect::new(55, 3, 10, 2),
                Rect::new(22, 0, 31, 8),
            ),
            // Tied horizontal space prefers the right side.
            (
                Rect::new(0, 0, 80, 8),
                Rect::new(35, 3, 10, 2),
                Rect::new(47, 0, 31, 8),
            ),
        ];
        for (terminal, anchor, expected) in cases {
            let mut scroll = ProgressViewState::default();
            let (rect, _) =
                anchored_render(&progress, terminal, anchor, IconMode::Unicode, &mut scroll);
            assert_eq!(rect, Some(expected), "anchor {anchor:?}");
        }

        // With no usable side, placement falls back to centered without a
        // connector arrow; enlarging the terminal returns to anchored
        // placement on the next frame.
        let mut scroll = ProgressViewState::default();
        let (rect, buffer) = anchored_render(
            &progress,
            Rect::new(0, 0, 20, 8),
            Rect::new(6, 3, 8, 2),
            IconMode::Unicode,
            &mut scroll,
        );
        assert_eq!(rect, Some(Rect::new(0, 0, 20, 8)));
        let fallback_text = buffer_text(&buffer);
        for glyph in ["↑", "↓", "←", "→"] {
            assert!(!fallback_text.contains(glyph), "{fallback_text}");
        }
        assert_eq!(rect, Some(centered_rect(20, 8, Rect::new(0, 0, 20, 8))));
        let (rect, _) = anchored_render(
            &progress,
            Rect::new(0, 0, 80, 24),
            Rect::new(30, 2, 10, 1),
            IconMode::Unicode,
            &mut scroll,
        );
        assert_eq!(rect, Some(Rect::new(20, 5, 31, 12)));
    }

    #[test]
    fn agent_progress_anchored_invalid_and_tiny_geometry() {
        for terminal in [
            Rect::new(0, 0, 4, 24),
            Rect::new(0, 0, 80, 2),
            Rect::new(0, 0, 0, 0),
            Rect::new(3, 3, 4, 3),
        ] {
            let mut scroll = ProgressViewState {
                offset: 7,
                ..Default::default()
            };
            let (rect, buffer) = anchored_render(
                &sample_progress(),
                terminal,
                Rect::new(1, 1, 2, 1),
                IconMode::Unicode,
                &mut scroll,
            );
            assert_eq!(rect, None, "terminal {terminal:?}");
            assert_eq!(scroll.offset, 7, "reading position is preserved");
            assert!(buffer_text(&buffer).trim().is_empty());
        }

        let mut scroll = ProgressViewState {
            offset: 3,
            ..Default::default()
        };
        let (rect, _) = anchored_render(
            &Progress::default(),
            Rect::new(0, 0, 5, 3),
            Rect::new(0, 0, 0, 0),
            IconMode::Unicode,
            &mut scroll,
        );
        assert_eq!(rect, Some(Rect::new(0, 0, 5, 3)));
        assert_eq!(scroll.offset, 3, "offset clamps to the rendered extent");

        // Empty and entirely off-screen anchors use the centered fallback.
        for anchor in [Rect::new(10, 10, 0, 1), Rect::new(200, 200, 10, 2)] {
            let mut scroll = ProgressViewState::default();
            let (rect, _) = anchored_render(
                &simple_progress(),
                Rect::new(0, 0, 80, 24),
                anchor,
                IconMode::Unicode,
                &mut scroll,
            );
            assert_eq!(rect, Some(Rect::new(28, 10, 24, 3)), "anchor {anchor:?}");
        }

        // Only the visible portion of an oversized label determines its center.
        let mut term = Terminal::new(TestBackend::new(90, 30)).unwrap();
        term.draw(|frame| {
            let rect = simple_progress().render_anchored_progress_dialog(
                frame,
                Rect::new(10, 5, 120, 50),
                Rect::new(30, 7, 100, 1),
                IconMode::Unicode,
                ThemePalette::default(),
                &mut scroll,
            );
            assert_eq!(rect, Some(Rect::new(48, 10, 24, 3)));
        })
        .unwrap();

        // A clipped anchor stays contained and keeps its two-cell separation.
        let mut scroll = ProgressViewState::default();
        let (rect, _) = anchored_render(
            &simple_progress(),
            Rect::new(0, 0, 80, 24),
            Rect::new(76, 2, 10, 1),
            IconMode::Unicode,
            &mut scroll,
        );
        assert_eq!(rect, Some(Rect::new(56, 5, 24, 3)));

        let mut scroll = ProgressViewState::default();
        let (rect, buffer) = anchored_render(
            &sample_progress(),
            Rect::new(5, 5, 80, 24),
            Rect::new(0, 7, 10, 1),
            IconMode::Unicode,
            &mut scroll,
        );
        let rect = rect.expect("clipped anchor popup");
        assert!(rect.x >= 5 && rect.y >= 5);
        assert!(rect.x.saturating_add(rect.width) <= 85);
        assert!(rect.y.saturating_add(rect.height) <= 29);
        // Outside the popup only the connector to the clipped anchor may
        // draw: an ownership arrow next to the anchor, then a line cell.
        let visible_anchor = Rect::new(5, 7, 5, 1);
        let connector = dialog_connector_rects(visible_anchor, rect);
        assert!(!connector.is_empty(), "connector for {rect:?}");
        let mut saw_arrow = false;
        for y in 0..buffer.area.height {
            for x in 0..buffer.area.width {
                let inside = x >= rect.x
                    && x < rect.x.saturating_add(rect.width)
                    && y >= rect.y
                    && y < rect.y.saturating_add(rect.height);
                let on_connector = connector.iter().any(|area| point_in_rect(x, y, *area));
                if !inside && !on_connector {
                    assert_eq!(buffer[(x, y)].symbol(), " ", "cell ({x}, {y})");
                }
                if on_connector && buffer[(x, y)].symbol() == "↑" {
                    saw_arrow = true;
                }
            }
        }
        assert!(saw_arrow, "{}", buffer_text(&buffer));
    }

    #[test]
    fn agent_progress_anchored_scroll_and_reflow() {
        let progress = numbered_progress(30);
        let terminal = Rect::new(0, 0, 40, 12);
        let anchor = Rect::new(15, 1, 10, 1);
        let mut scroll = ProgressViewState::default();
        let render = |scroll: &mut ProgressViewState| {
            anchored_render(&progress, terminal, anchor, IconMode::Unicode, scroll)
        };

        let (rect, buffer) = render(&mut scroll);
        let rect = rect.expect("popup");
        assert!(
            buffer_row_text(&buffer, rect, rect.y).contains("Checklist 0/30"),
            "{}",
            buffer_text(&buffer)
        );
        assert!(
            buffer_row_text(&buffer, rect, rect.y + 1).contains("Item 00"),
            "{}",
            buffer_text(&buffer)
        );
        assert_eq!(scroll.offset, 0);

        scroll.scroll_key(KeyCode::Down);
        let (rect, buffer) = render(&mut scroll);
        let rect = rect.unwrap();
        assert_eq!(scroll.offset, 1);
        assert!(buffer_row_text(&buffer, rect, rect.y).contains("Checklist 0/30"));
        assert!(buffer_row_text(&buffer, rect, rect.y + 1).contains("Item 01"));

        scroll.scroll_key(KeyCode::PageDown);
        let (rect, buffer) = render(&mut scroll);
        let rect = rect.unwrap();
        assert_eq!(scroll.offset, 11);
        assert!(buffer_row_text(&buffer, rect, rect.y).contains("Checklist 0/30"));
        assert!(buffer_row_text(&buffer, rect, rect.y + 1).contains("Item 11"));

        scroll.scroll_key(KeyCode::PageUp);
        let (_, _) = render(&mut scroll);
        assert_eq!(scroll.offset, 1);

        scroll.scroll_key(KeyCode::Up);
        let (_, _) = render(&mut scroll);
        assert_eq!(scroll.offset, 0);
        scroll.scroll_key(KeyCode::Up);
        let (_, _) = render(&mut scroll);
        assert_eq!(scroll.offset, 0, "scrolling past the top stays safe");

        scroll.scroll_key(KeyCode::End);
        let (rect, buffer) = render(&mut scroll);
        let rect = rect.unwrap();
        assert_eq!(scroll.offset, 24);
        assert!(buffer_row_text(&buffer, rect, rect.y).contains("Checklist 0/30"));
        let text = buffer_text(&buffer);
        assert!(text.contains("Item 29"), "{text}");
        assert!(!text.contains("Item 00"), "{text}");

        scroll.scroll_key(KeyCode::Down);
        let (_, _) = render(&mut scroll);
        assert_eq!(scroll.offset, 24, "scrolling past the end stays safe");

        scroll.scroll_key(KeyCode::Home);
        let (_, _) = render(&mut scroll);
        assert_eq!(scroll.offset, 0);

        // Escape and unrelated keys belong to the owning handler, not the
        // shared scroll helper.
        scroll.offset = 5;
        for key in [KeyCode::Esc, KeyCode::Char('x'), KeyCode::Enter] {
            progress_scroll_key(&mut scroll.offset, key);
            assert_eq!(scroll.offset, 5, "{key:?}");
        }

        // Resizing preserves the logical passage through wrapping changes.
        let long = Progress {
            entries: (0..20)
                .map(|i| {
                    entry(
                        &format!("Item {i:02} alpha beta gamma delta epsilon zeta"),
                        Status::Pending,
                    )
                })
                .collect(),
            ..Default::default()
        };
        let mut scroll = ProgressViewState {
            offset: 11,
            ..Default::default()
        };
        let (rect, buffer) = anchored_render(
            &long,
            Rect::new(0, 0, 80, 14),
            Rect::new(30, 1, 10, 1),
            IconMode::Unicode,
            &mut scroll,
        );
        let rect = rect.expect("wide popup");
        assert!(buffer_row_text(&buffer, rect, rect.y + 1).contains("Item 11"));
        let (rect, buffer) = anchored_render(
            &long,
            Rect::new(0, 0, 40, 14),
            Rect::new(15, 1, 10, 1),
            IconMode::Unicode,
            &mut scroll,
        );
        let rect = rect.expect("narrow popup");
        assert!(
            buffer_row_text(&buffer, rect, rect.y + 1).contains("Item 11"),
            "{}",
            buffer_text(&buffer)
        );
    }

    #[test]
    fn agent_progress_anchored_live_updates_and_isolation() {
        let mut progress = sample_progress();
        let terminal = Rect::new(0, 0, 80, 24);
        let anchor = Rect::new(30, 2, 10, 1);
        let mut scroll = ProgressViewState::default();
        let (rect, buffer) =
            anchored_render(&progress, terminal, anchor, IconMode::Unicode, &mut scroll);
        let rect = rect.expect("popup");
        assert!(
            buffer_row_text(&buffer, rect, rect.y).contains("Checklist 1/4"),
            "{}",
            buffer_text(&buffer)
        );
        let body_contains_checklist = |rect: Rect, buffer: &Buffer| {
            (rect.y + 1..rect.bottom() - 1)
                .any(|y| buffer_row_text(buffer, rect, y).contains("Checklist"))
        };
        assert!(
            !body_contains_checklist(rect, &buffer),
            "{}",
            buffer_text(&buffer)
        );
        let text = buffer_text(&buffer);
        assert!(!text.contains("42,000"), "{text}");
        assert!(!text.contains("Context window"), "{text}");

        progress.context = Some(Context {
            used: 100000,
            capacity: Some(200000),
        });
        progress.entries[0].text = "Renamed done".to_owned();
        progress.entries[1].status = Status::Completed;
        progress.entries.truncate(2);
        progress.agents[1].status = "finished".into();
        scroll.offset = 8;
        let (rect, buffer) =
            anchored_render(&progress, terminal, anchor, IconMode::Unicode, &mut scroll);
        let rect = rect.expect("popup");
        let text = buffer_text(&buffer);
        assert!(
            buffer_row_text(&buffer, rect, rect.y).contains("Checklist 2/2"),
            "{text}"
        );
        assert!(!body_contains_checklist(rect, &buffer), "{text}");
        assert!(!text.contains("100,000"), "{text}");
        assert!(!text.contains("Context window"), "{text}");
        assert!(text.contains("Renamed done"), "{text}");
        assert!(text.contains("#2 Beta reviewer  finished"), "{text}");
        assert_eq!(scroll.offset, 0, "shrinking content clamps the offset");

        scroll.scroll_key(KeyCode::End);
        progress.entries.extend(numbered_progress(50).entries);
        let (grown, buffer) =
            anchored_render(&progress, terminal, anchor, IconMode::Unicode, &mut scroll);
        assert_eq!(grown.unwrap().height, 19);
        assert!(buffer_text(&buffer).contains("Item 49"));
        assert!(scroll.offset > 0);

        progress.apply(Update::Reset);
        let (rect, buffer) =
            anchored_render(&progress, terminal, anchor, IconMode::Unicode, &mut scroll);
        let rect = rect.expect("popup");
        let text = buffer_text(&buffer);
        assert!(text.contains("No progress reported"), "{text}");
        assert!(
            !buffer_row_text(&buffer, rect, rect.y).contains("Checklist"),
            "{text}"
        );
        assert_eq!(scroll.offset, 0);

        // Independent scroll states keep separate offsets and row histories
        // when their renders interleave.
        let numbered = numbered_progress(30);
        let small = Rect::new(0, 0, 40, 12);
        let small_anchor = Rect::new(15, 1, 10, 1);
        let mut first = ProgressViewState::default();
        let mut second = ProgressViewState::default();
        let _ = anchored_render(
            &numbered,
            small,
            small_anchor,
            IconMode::Unicode,
            &mut first,
        );
        first.scroll_key(KeyCode::PageDown);
        let _ = anchored_render(
            &numbered,
            small,
            small_anchor,
            IconMode::Unicode,
            &mut first,
        );
        assert_eq!(first.offset, 10);
        let _ = anchored_render(
            &simple_progress(),
            small,
            small_anchor,
            IconMode::Unicode,
            &mut second,
        );
        assert_eq!(second.offset, 0);
        assert_eq!(first.offset, 10);
        let (rect, buffer) = anchored_render(
            &numbered,
            small,
            small_anchor,
            IconMode::Unicode,
            &mut first,
        );
        let rect = rect.expect("popup");
        assert!(buffer_row_text(&buffer, rect, rect.y + 1).contains("Item 10"));
        assert_eq!(second.offset, 0);
    }

    #[test]
    fn agent_progress_anchored_disk_free_repaint() {
        let mut progress = numbered_progress(30);
        let mut scroll = ProgressViewState::default();
        crate::tui::projections::reset_projection_load_counts();
        let capture = |rect: Option<Rect>, buffer: &Buffer| {
            let rect = rect.expect("anchored dialog");
            (buffer_row_text(buffer, rect, rect.y), buffer_text(buffer))
        };
        let frames = {
            let _guard = crate::tui::guarded_fs::forbid_io();
            let (cold_rect, cold) = anchored_render(
                &progress,
                Rect::new(0, 0, 40, 12),
                Rect::new(15, 1, 10, 1),
                IconMode::Unicode,
                &mut scroll,
            );
            scroll.scroll_key(KeyCode::PageDown);
            let (warm_rect, warm) = anchored_render(
                &progress,
                Rect::new(0, 0, 40, 12),
                Rect::new(15, 1, 10, 1),
                IconMode::Unicode,
                &mut scroll,
            );
            let (resized_rect, resized) = anchored_render(
                &progress,
                Rect::new(0, 0, 80, 24),
                Rect::new(30, 2, 10, 1),
                IconMode::Unicode,
                &mut scroll,
            );
            scroll.scroll_key(KeyCode::Home);
            progress.context = Some(Context {
                used: 42000,
                capacity: Some(200000),
            });
            progress.entries[0].status = Status::Completed;
            let (live_rect, live) = anchored_render(
                &progress,
                Rect::new(0, 0, 40, 12),
                Rect::new(15, 1, 10, 1),
                IconMode::Unicode,
                &mut scroll,
            );
            let (fallback_rect, fallback) = anchored_render(
                &progress,
                Rect::new(0, 0, 20, 8),
                Rect::new(6, 3, 8, 2),
                IconMode::Unicode,
                &mut scroll,
            );
            let (narrow_rect, narrow) = anchored_render(
                &progress,
                Rect::new(0, 0, 12, 8),
                Rect::new(3, 3, 6, 2),
                IconMode::Unicode,
                &mut scroll,
            );
            [
                capture(cold_rect, &cold),
                capture(warm_rect, &warm),
                capture(resized_rect, &resized),
                capture(live_rect, &live),
                capture(fallback_rect, &fallback),
                capture(narrow_rect, &narrow),
            ]
        };
        let titles: Vec<&str> = frames.iter().map(|(title, _)| title.as_str()).collect();
        let texts: Vec<&str> = frames.iter().map(|(_, text)| text.as_str()).collect();
        assert_eq!(crate::tui::projections::projection_load_count(), 0);
        assert_eq!(crate::tui::projections::dashboard_audit_load_count(), 0);
        assert!(titles[0].contains("Checklist 0/30"), "{}", titles[0]);
        assert!(titles[1].contains("Checklist 0/30"), "{}", titles[1]);
        assert!(titles[2].contains("Checklist 0/30"), "{}", titles[2]);
        assert!(titles[3].contains("Checklist 1/30"), "{}", titles[3]);
        assert!(titles[4].contains("Checklist 1/30"), "{}", titles[4]);
        assert!(!titles[4].contains("Agent Progress"), "{}", titles[4]);
        assert!(titles[5].contains("1/30"), "{}", titles[5]);
        assert!(!titles[5].contains("Checklist"), "{}", titles[5]);
        assert!(!titles[5].contains("Agent Progress"), "{}", titles[5]);
        assert!(texts[0].contains("Item 00"), "{}", texts[0]);
        assert!(texts[1].contains("Item 10"), "{}", texts[1]);
        assert!(texts[2].contains("Item 10"), "{}", texts[2]);
        assert!(texts[3].contains("Item 00"), "{}", texts[3]);
        assert!(!texts[3].contains("42,000"), "{}", texts[3]);
        assert!(!texts[3].contains("Context window"), "{}", texts[3]);
        assert!(texts[4].contains("Item 00"), "{}", texts[4]);
    }

    fn single_agent_progress(id: &str, name: &str, role: &str, task: Option<&str>) -> Progress {
        let mut raw = serde_json::json!({"name": name, "role": role, "model": "model-x"});
        if let Some(task) = task {
            raw["prompt"] = serde_json::Value::String(task.to_owned());
        }
        let tool = serde_json::json!({"title": "launch_subagent", "rawInput": raw});
        let mut progress = Progress::default();
        progress.apply(crate::agent_progress::acp_tool(id, &tool, false).unwrap());
        progress
    }

    fn visible(
        progress: &Progress,
        icons: IconMode,
        expanded: &BTreeSet<String>,
        text_width: usize,
    ) -> (Vec<Line<'static>>, Vec<TaskToggleRow>) {
        progress.details_with_toggles(icons, ThemePalette::default(), Some((expanded, text_width)))
    }

    fn line_texts(lines: &[Line<'static>]) -> Vec<String> {
        lines.iter().map(|line| line.to_string()).collect()
    }

    #[test]
    fn collapsed_long_task_preview_expand_and_collapse_cycle() {
        let task = "alpha beta gamma delta epsilon zeta hidden-tail-word";
        let progress = single_agent_progress("call", "Alpha", "explore", Some(task));
        let agent_id = progress.agents[0].id().to_owned();
        let mut expanded = BTreeSet::new();

        let (lines, toggles) = visible(&progress, IconMode::Unicode, &expanded, 40);
        let texts = line_texts(&lines);
        assert_eq!(texts.len(), 2, "{texts:?}");
        assert!(texts[0].starts_with("#1 Alpha explore"), "{texts:?}");
        assert!(texts[0].ends_with("[ Show more ]"), "{texts:?}");
        assert_eq!(display_width(&texts[0]), 40, "{texts:?}");
        assert!(texts[1].starts_with("  Task: alpha"), "{texts:?}");
        assert!(texts[1].ends_with('…'), "{texts:?}");
        assert!(display_width(&texts[1]) <= 40, "{texts:?}");
        assert!(!texts.join("\n").contains("hidden-tail-word"), "{texts:?}");
        assert_eq!(toggles.len(), 1, "{texts:?}");
        assert_eq!(toggles[0].agent_id, agent_id);
        assert_eq!(toggles[0].row, 0);
        assert_eq!(toggles[0].col, 27);
        assert_eq!(toggles[0].width, 13);

        expanded.insert(agent_id.clone());
        let (lines, toggles) = visible(&progress, IconMode::Unicode, &expanded, 40);
        let texts = line_texts(&lines);
        assert!(texts[0].ends_with("[ Show less ]"), "{texts:?}");
        assert_eq!(texts[1], format!("  Task: {task}"), "{texts:?}");
        assert_eq!(toggles.len(), 1, "{texts:?}");
        // Button uses the accent control styling.
        let button_span = lines[0].spans.last().expect("button span");
        assert_eq!(button_span.content, "[ Show less ]");
        assert_eq!(button_span.style.fg, Some(ThemePalette::default().accent));

        expanded.remove(&agent_id);
        let (lines, toggles) = visible(&progress, IconMode::Unicode, &expanded, 40);
        let texts = line_texts(&lines);
        assert!(texts[0].ends_with("[ Show more ]"), "{texts:?}");
        assert!(texts[1].ends_with('…'), "{texts:?}");
        assert!(!texts.join("\n").contains("hidden-tail-word"), "{texts:?}");
        assert_eq!(toggles.len(), 1, "{texts:?}");
    }

    #[test]
    fn short_and_missing_tasks_have_no_collapsed_button_but_expandable_short_shows_less() {
        let mut expanded = BTreeSet::new();
        // Exactly fits the forty-column preview line.
        let progress = single_agent_progress("call", "Alpha", "explore", Some(&"x".repeat(32)));
        let (lines, toggles) = visible(&progress, IconMode::Unicode, &expanded, 40);
        let texts = line_texts(&lines);
        assert_eq!(texts.len(), 2, "{texts:?}");
        assert_eq!(texts[0], "#1 Alpha explore · Model: model-x", "{texts:?}");
        assert_eq!(texts[1], format!("  Task: {}", "x".repeat(32)), "{texts:?}");
        assert!(toggles.is_empty(), "{texts:?}");

        // An explicitly expanded short task keeps Show less.
        expanded.insert(progress.agents[0].id().to_owned());
        let (lines, toggles) = visible(&progress, IconMode::Unicode, &expanded, 40);
        let texts = line_texts(&lines);
        assert!(texts[0].ends_with("[ Show less ]"), "{texts:?}");
        assert_eq!(texts[1], format!("  Task: {}", "x".repeat(32)), "{texts:?}");
        assert_eq!(toggles.len(), 1, "{texts:?}");

        // No task text: no task row and no control, even if marked.
        for task in [None, Some(String::new())] {
            let mut progress = single_agent_progress("call", "Alpha", "explore", None);
            progress.agents[0].task = task;
            let mut expanded = BTreeSet::new();
            expanded.insert(progress.agents[0].id().to_owned());
            let (lines, toggles) = visible(&progress, IconMode::Unicode, &expanded, 40);
            let texts = line_texts(&lines);
            assert_eq!(texts[0], "#1 Alpha explore · Model: model-x", "{texts:?}");
            assert!(
                texts.iter().all(|line| !line.contains("Task:")),
                "{texts:?}"
            );
            assert!(toggles.is_empty(), "{texts:?}");
        }
    }

    #[test]
    fn visible_metadata_order_and_styles_unchanged_around_task_disclosure() {
        let palette = ThemePalette::default();
        let long_task = "inspect the parser thoroughly and then report every hidden detail found";
        let mut progress = Progress::default();
        let batch = serde_json::json!({
            "title":"Run invoke_subagent","status":"in_progress",
            "rawInput":{"Subagents":[
                {"Role":"Alpha","TypeName":"explore","Prompt":long_task,"Model":"model-a"},
                {"Role":"Beta","TypeName":"review","Prompt":"short task"}
            ]}
        });
        progress.apply(crate::agent_progress::acp_tool("call", &batch, false).unwrap());
        let (lines, toggles) = visible(&progress, IconMode::Unicode, &BTreeSet::new(), 64);
        let texts = line_texts(&lines);
        assert_eq!(texts.len(), 4, "{texts:?}");
        assert!(
            texts[0].starts_with("#1 Alpha explore · Batch: 1/2 · Model: model-a"),
            "{texts:?}"
        );
        assert!(texts[0].ends_with("[ Show more ]"), "{texts:?}");
        assert_eq!(display_width(&texts[0]), 64, "{texts:?}");
        assert!(texts[1].starts_with("  Task: inspect"), "{texts:?}");
        assert!(texts[1].ends_with('…'), "{texts:?}");
        assert_eq!(texts[2], "#2 Beta review · Batch: 2/2");
        assert_eq!(texts[3], "  Task: short task");
        assert_eq!(toggles.len(), 1, "{texts:?}");
        assert_eq!(toggles[0].agent_id, "call/0");
        for (line, value) in [(&lines[0], "1/2"), (&lines[2], "2/2")] {
            assert_eq!(span_with(line, " · Batch: ").style, palette.muted_style());
            assert_eq!(span_with(line, value).style, palette.text_style());
        }
        assert_eq!(
            span_with(&lines[0], " · Model: ").style,
            palette.muted_style()
        );
        assert_eq!(span_with(&lines[0], "model-a").style, palette.text_style());
        // Task label/value styling matches the full-detail rows.
        assert_eq!(lines[1].spans[0].style.fg, Some(palette.muted));
        assert_eq!(lines[1].spans[1].style.fg, Some(palette.text));

        let mut expanded = BTreeSet::new();
        expanded.insert("call/0".to_owned());
        let (lines, toggles) = visible(&progress, IconMode::Unicode, &expanded, 64);
        let texts = line_texts(&lines);
        assert_eq!(texts.len(), 4, "{texts:?}");
        assert!(
            texts[0].starts_with("#1 Alpha explore · Batch: 1/2 · Model: model-a"),
            "{texts:?}"
        );
        assert!(texts[0].ends_with("[ Show less ]"), "{texts:?}");
        assert_eq!(display_width(&texts[0]), 64, "{texts:?}");
        assert_eq!(texts[1], format!("  Task: {long_task}"));
        assert_eq!(texts[2], "#2 Beta review · Batch: 2/2");
        assert_eq!(texts[3], "  Task: short task");
        assert_eq!(toggles.len(), 1, "{texts:?}");
        for (line, value) in [(&lines[0], "1/2"), (&lines[2], "2/2")] {
            assert_eq!(span_with(line, " · Batch: ").style, palette.muted_style());
            assert_eq!(span_with(line, value).style, palette.text_style());
        }
        assert_eq!(
            span_with(&lines[0], " · Model: ").style,
            palette.muted_style()
        );
        assert_eq!(span_with(&lines[0], "model-a").style, palette.text_style());
    }

    #[test]
    fn header_fitting_reduces_spacing_then_ellipsizes_role_then_name() {
        let palette = ThemePalette::default();
        // Only reduced spacing lets the full button fit.
        let (line, button) = build_agent_header(
            1,
            "  ",
            "Alpha",
            "explore",
            None,
            None,
            "running",
            false,
            40,
            IconMode::Unicode,
            palette,
        );
        let text = line.to_string();
        assert_eq!(display_width(&text), 40, "{text:?}");
        assert!(text.contains("Alpha explore running"), "{text:?}");
        assert!(text.ends_with("[ Show more ]"), "{text:?}");
        assert_eq!(button, Some((27, 13)));

        // Role is sacrificed first, then the name; number and status stay.
        let (line, button) = build_agent_header(
            1,
            "  ",
            "a-very-long-subagent-name",
            "a-very-long-role-value",
            None,
            None,
            "running",
            false,
            48,
            IconMode::Unicode,
            palette,
        );
        let text = line.to_string();
        assert_eq!(display_width(&text), 48, "{text:?}");
        assert!(text.starts_with("  #1 "), "{text:?}");
        assert!(text.contains('…'), "{text:?}");
        assert!(text.contains("running"), "{text:?}");
        assert!(text.ends_with("[ Show more ]"), "{text:?}");
        assert_eq!(button, Some((35, 13)));
    }

    #[test]
    fn header_fitting_compact_button_then_shortened_status_and_eventual_omission() {
        let palette = ThemePalette::default();
        // Compact label is preferred over shortening the status: with a
        // long status the name/role give way but the status stays whole.
        let (line, button) = build_agent_header(
            1,
            "  ",
            "a-very-long-subagent-name",
            "a-very-long-role-value",
            None,
            None,
            "a-very-long-status-value",
            false,
            40,
            IconMode::Unicode,
            palette,
        );
        let text = line.to_string();
        assert_eq!(display_width(&text), 40, "{text:?}");
        assert!(text.contains("#1"), "{text:?}");
        assert!(text.contains("a-very-long-status-value"), "{text:?}");
        assert!(text.ends_with("[ More ]"), "{text:?}");
        assert_eq!(button, Some((32, 8)));

        // At narrower widths the status itself is shortened, still with
        // an unclipped compact button at the right edge.
        let (line, button) = build_agent_header(
            12,
            "  ",
            "a-very-long-subagent-name",
            "a-very-long-role-value",
            None,
            None,
            "a-very-long-status-value",
            false,
            30,
            IconMode::Unicode,
            palette,
        );
        let text = line.to_string();
        assert_eq!(display_width(&text), 30, "{text:?}");
        assert!(text.contains("#12"), "{text:?}");
        assert!(text.contains('…'), "{text:?}");
        assert!(text.ends_with("[ More ]"), "{text:?}");
        assert_eq!(button, Some((22, 8)));

        // Expanded uses the matching compact label.
        let (line, button) = build_agent_header(
            12,
            "  ",
            "a-very-long-subagent-name",
            "a-very-long-role-value",
            None,
            None,
            "a-very-long-status-value",
            true,
            30,
            IconMode::Unicode,
            palette,
        );
        assert!(line.to_string().ends_with("[ Less ]"), "{line:?}");
        assert_eq!(button, Some((22, 8)));

        // When even the compact button plus the mandatory core cannot
        // fit, the button is omitted rather than clipped.
        let (line, button) = build_agent_header(
            12,
            "  ",
            "Alpha",
            "explore",
            None,
            None,
            "running",
            false,
            10,
            IconMode::Unicode,
            palette,
        );
        let text = line.to_string();
        assert_eq!(button, None, "{text:?}");
        assert!(!text.contains("[ More ]"), "{text:?}");
        assert!(text.starts_with("  #12 Alpha"), "{text:?}");
    }

    #[test]
    fn header_fitting_wide_characters_and_ascii_ellipsis() {
        let palette = ThemePalette::default();
        let (line, button) = build_agent_header(
            1,
            "  ",
            &"界".repeat(20),
            &"界".repeat(10),
            None,
            None,
            "running",
            false,
            32,
            IconMode::Unicode,
            palette,
        );
        let text = line.to_string();
        assert_eq!(display_width(&text), 32, "{text:?}");
        assert!(text.contains("界"), "{text:?}");
        assert!(text.contains('…'), "{text:?}");
        assert!(text.ends_with("[ Show more ]"), "{text:?}");
        assert_eq!(button, Some((19, 13)));

        let (line, button) = build_agent_header(
            1,
            "  ",
            "Alpha",
            "verylongrolevalue",
            None,
            None,
            "running",
            false,
            40,
            IconMode::Ascii,
            palette,
        );
        let text = line.to_string();
        assert_eq!(display_width(&text), 40, "{text:?}");
        assert!(text.contains("..."), "{text:?}");
        assert!(!text.contains('…'), "{text:?}");
        assert!(text.ends_with("[ Show more ]"), "{text:?}");
        assert!(button.is_some(), "{text:?}");
    }

    #[test]
    fn header_button_is_never_clipped_or_partial_across_widths() {
        let palette = ThemePalette::default();
        for icons in [IconMode::Unicode, IconMode::Ascii] {
            for avail in 1..80 {
                let (line, button) = build_agent_header(
                    1,
                    "  ",
                    "a-very-long-subagent-name",
                    "a-very-long-role-value",
                    None,
                    None,
                    "a-very-long-status-value",
                    false,
                    avail,
                    icons,
                    palette,
                );
                let text = line.to_string();
                match button {
                    Some((col, width)) => {
                        assert_eq!(display_width(&text), avail, "{text:?}");
                        assert_eq!(col + width, avail, "{text:?}");
                        assert!(width >= display_width("[ More ]"), "{text:?}");
                        assert!(text.ends_with("[ Show more ]") || text.ends_with("[ More ]"));
                        assert!(text.starts_with("  #1"), "{text:?}");
                        let before_button = &line.spans[..line.spans.len() - 1];
                        assert!(
                            before_button.iter().any(|span| span.content.ends_with(' ')),
                            "button needs a separating space: {text:?}"
                        );
                    }
                    None => {
                        assert!(!text.contains("[ Show more ]"), "{text:?}");
                        assert!(!text.contains("[ More ]"), "{text:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn build_agent_header_flush_and_indented_prefixes_across_widths() {
        let palette = ThemePalette::default();
        for (indent, prefix) in [("  ", "  #1"), ("", "#1")] {
            let (line, button) = build_agent_header(
                1,
                indent,
                "Alpha",
                "explore",
                None,
                None,
                "running",
                false,
                80,
                IconMode::Unicode,
                palette,
            );
            let text = line.to_string();
            assert!(text.starts_with(prefix), "{indent:?} {text:?}");
            assert!(text.ends_with("[ Show more ]"), "{indent:?} {text:?}");
            assert_eq!(display_width(&text), 80, "{indent:?} {text:?}");
            assert_eq!(button, Some((67, 13)), "{indent:?} {text:?}");

            let (line, button) = build_agent_header(
                1,
                indent,
                "Alpha",
                "explore",
                None,
                None,
                "running",
                false,
                10,
                IconMode::Unicode,
                palette,
            );
            assert_eq!(button, None, "{indent:?}");
            let text = line.to_string();
            assert!(text.starts_with(prefix), "{indent:?} {text:?}");
            assert_eq!(line.spans[0].content, prefix, "{indent:?}");

            for avail in 1..=80 {
                let (line, button) = build_agent_header(
                    1,
                    indent,
                    "a-very-long-subagent-name",
                    "a-very-long-role-value",
                    Some("1/2"),
                    Some("model-long-name"),
                    "a-very-long-status-value",
                    false,
                    avail,
                    IconMode::Unicode,
                    palette,
                );
                let text = line.to_string();
                assert!(text.starts_with(prefix), "{indent:?} {avail} {text:?}");
                assert_eq!(line.spans[0].content, prefix, "{indent:?} {avail}");
                if let Some((col, width)) = button {
                    assert_eq!(display_width(&text), avail, "{indent:?} {avail} {text:?}");
                    assert_eq!(col + width, avail, "{indent:?} {avail} {text:?}");
                }
            }
        }
    }

    #[test]
    fn view_state_expansion_tracks_stable_ids_through_updates_reorder_and_resets() {
        let long_task = "alpha beta gamma delta epsilon zeta hidden-tail-word";
        let mut progress = single_agent_progress("a1", "Alpha", "explore", Some(long_task));
        let second = single_agent_progress("a2", "Beta", "review", Some(long_task));
        progress.agents.extend(second.agents);
        let first_id = progress.agents[0].id().to_owned();
        let second_id = progress.agents[1].id().to_owned();

        let mut view = ProgressViewState::default();
        view.reconcile(&progress);
        view.toggle_agent(&first_id);
        view.reconcile(&progress);
        assert!(view.expanded.contains(&first_id));
        assert!(
            !view.expanded.contains(&second_id),
            "new agents start collapsed"
        );

        // Independent per agent: toggling the second leaves the first.
        view.toggle_agent(&second_id);
        view.toggle_agent(&second_id);
        assert!(view.expanded.contains(&first_id));
        assert!(!view.expanded.contains(&second_id));

        // Live text/status updates preserve the choice by stable ID.
        progress.agents[0].task = Some("updated alpha beta gamma delta epsilon hidden-tail".into());
        progress.agents[0].status = "running".into();
        view.reconcile(&progress);
        assert!(view.expanded.contains(&first_id), "survives live updates");

        // Reordering keeps the choice attached to the agent, not the slot.
        progress.agents.reverse();
        view.reconcile(&progress);
        assert!(view.expanded.contains(&first_id), "survives reordering");
        let (lines, _) = visible(&progress, IconMode::Unicode, &view.expanded, 40);
        let texts = line_texts(&lines);
        let expanded_header = texts
            .iter()
            .find(|line| line.contains("#2 Alpha"))
            .expect("reordered first agent header");
        assert!(expanded_header.ends_with("[ Show less ]"), "{texts:?}");
        let collapsed_header = texts
            .iter()
            .find(|line| line.contains("#1 Beta"))
            .expect("reordered second agent header");
        assert!(collapsed_header.ends_with("[ Show more ]"), "{texts:?}");

        // Disappearing agents drop their state.
        progress.agents.retain(|agent| agent.id() != first_id);
        view.reconcile(&progress);
        assert!(view.expanded.is_empty(), "removal drops state");

        // Reset plus the same ID reappearing is a new lifecycle.
        let saved = progress.agents[0].clone();
        view.expanded.insert(saved.id().to_owned());
        progress.apply(crate::agent_progress::Update::Reset);
        progress.agents.push(saved.clone());
        view.reconcile(&progress);
        assert!(
            view.expanded.is_empty(),
            "reset clears expansions: {view:?}"
        );

        // Answer continuation likewise clears prior choices.
        view.expanded.insert(saved.id().to_owned());
        progress.apply(crate::agent_progress::Update::AnswerContinuation);
        progress.agents.push(saved);
        view.reconcile(&progress);
        assert!(
            view.expanded.is_empty(),
            "continuation clears expansions: {view:?}"
        );
    }

    #[test]
    fn anchored_dialog_toggle_rect_width_stable_and_height_follows_visible_rows() {
        let mut progress = Progress::default();
        let long_task = "word ".repeat(24).trim().to_owned() + " hidden-tail";
        let batch = serde_json::json!({
            "title":"Run invoke_subagent","status":"in_progress",
            "rawInput":{"Subagents":[
                {"Role":"Alpha","TypeName":"explore","Prompt":long_task},
                {"Role":"Beta","TypeName":"review","Prompt":"short task"}
            ]}
        });
        progress.apply(crate::agent_progress::acp_tool("call", &batch, false).unwrap());
        let terminal = Rect::new(0, 0, 80, 24);
        let anchor = Rect::new(30, 2, 10, 1);
        let mut view = ProgressViewState::default();

        let (rect, buffer) =
            anchored_render(&progress, terminal, anchor, IconMode::Unicode, &mut view);
        let rect = rect.expect("collapsed dialog");
        let text = buffer_text(&buffer);
        assert!(text.contains("[ Show more ]"), "{text}");
        assert!(text.contains('…'), "{text}");
        assert!(!text.contains("hidden-tail"), "{text}");
        assert_eq!(view.toggles.len(), 1, "{text}");
        let (_, toggle) = view.toggles[0].clone();
        assert_eq!(toggle.x + toggle.width, rect.x + rect.width - 2, "{text}");
        assert!(toggle.y > rect.y && toggle.y < rect.bottom() - 1, "{text}");
        let collapsed_height = rect.height;

        view.toggle_agent(progress.agents[0].id());
        let (expanded_rect, buffer) =
            anchored_render(&progress, terminal, anchor, IconMode::Unicode, &mut view);
        let expanded_rect = expanded_rect.expect("expanded dialog");
        let text = buffer_text(&buffer);
        assert_eq!(expanded_rect.width, rect.width, "toggling keeps width");
        assert!(expanded_rect.height > collapsed_height, "{text}");
        assert!(text.contains("hidden-tail"), "{text}");
        assert!(text.contains("[ Show less ]"), "{text}");

        view.toggle_agent(progress.agents[0].id());
        let (collapsed_again, buffer) =
            anchored_render(&progress, terminal, anchor, IconMode::Unicode, &mut view);
        let collapsed_again = collapsed_again.expect("re-collapsed dialog");
        assert_eq!(collapsed_again.width, rect.width);
        assert_eq!(collapsed_again.height, collapsed_height);
        assert!(!buffer_text(&buffer).contains("hidden-tail"));
    }

    #[test]
    fn agent_progress_title_and_border_colors_across_themes() {
        for palette in [
            ThemePalette::default_theme(),
            ThemePalette::dark(),
            ThemePalette::light(),
            ThemePalette::high_contrast(),
        ] {
            let sample = sample_progress();
            let mut checklist_only = sample_progress();
            checklist_only.agents.clear();
            let mut subagents_only = sample_progress();
            subagents_only.entries.clear();
            let notice_only = Progress {
                notice: Some("Provider notice".to_owned()),
                ..Default::default()
            };
            for (progress, expected_title) in [
                (sample, "Checklist 1/4 · Subagents 2"),
                (checklist_only, "Checklist 1/4"),
                (subagents_only, "Subagents 2"),
                (notice_only, "Agent Progress"),
            ] {
                let mut term = Terminal::new(TestBackend::new(80, 24)).unwrap();
                let mut rendered = None;
                let mut scroll = ProgressViewState::default();
                term.draw(|frame| {
                    rendered = progress.render_anchored_progress_dialog(
                        frame,
                        Rect::new(0, 0, 80, 24),
                        Rect::new(30, 2, 10, 1),
                        IconMode::Unicode,
                        palette,
                        &mut scroll,
                    );
                })
                .unwrap();
                let rect = rendered.expect("anchored dialog");
                let buffer = term.backend().buffer().clone();
                let row: Vec<String> = (rect.x..rect.x.saturating_add(rect.width))
                    .map(|x| buffer[(x, rect.y)].symbol().to_owned())
                    .collect();
                assert_eq!(row[0], "┌", "{palette:?} {expected_title}");
                assert_eq!(row[row.len() - 1], "┐", "{palette:?} {expected_title}");
                let title_width = display_width(expected_title);
                assert_eq!(
                    row[1..1 + title_width].concat(),
                    expected_title,
                    "{palette:?} title row {row:?}"
                );
                for offset in 1..1 + title_width {
                    let x = rect.x.saturating_add(offset as u16);
                    let cell = &buffer[(x, rect.y)];
                    assert_eq!(cell.fg, palette.text, "title {x} {palette:?}");
                    assert!(
                        !cell.modifier.contains(Modifier::BOLD),
                        "title bold {x} {palette:?}"
                    );
                }
                for offset in 1 + title_width..row.len() - 1 {
                    let x = rect.x.saturating_add(offset as u16);
                    let cell = &buffer[(x, rect.y)];
                    assert_eq!(
                        cell.symbol(),
                        "─",
                        "border dash {x} {palette:?} {expected_title}"
                    );
                    assert_eq!(cell.fg, palette.border, "border dash color {x} {palette:?}");
                }
                for (x, y) in [
                    (rect.x, rect.y),
                    (rect.x + rect.width - 1, rect.y),
                    (rect.x, rect.y + 1),
                    (rect.x, rect.bottom() - 1),
                ] {
                    assert_eq!(
                        buffer[(x, y)].fg,
                        palette.border,
                        "border ({x},{y}) {palette:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn agent_progress_dialog_title_ladder_and_corners_across_widths() {
        let palette = ThemePalette::default();
        let cases: [(Option<&str>, usize); 6] = [
            (Some("1/4"), 2),
            (Some("12/345"), 12),
            (Some("1/4"), 0),
            (Some("12/345"), 0),
            (None, 2),
            (None, 0),
        ];
        for icons in [IconMode::Unicode, IconMode::Ascii] {
            for (checklist, agents) in cases {
                for width in 5..=45u16 {
                    let inner = usize::from(width.saturating_sub(2));
                    let ladder: Vec<String> = match (checklist, agents) {
                        (Some(count), n) if n > 0 => vec![
                            format!("Checklist {count} · Subagents {n}"),
                            format!("Checklist {count} · Agents {n}"),
                            format!("{count} · Agents {n}"),
                            count.to_owned(),
                            ellipsis_truncate(count, inner, icons),
                        ],
                        (Some(count), _) => vec![
                            format!("Checklist {count}"),
                            count.to_owned(),
                            ellipsis_truncate(count, inner, icons),
                        ],
                        (None, n) if n > 0 => vec![
                            format!("Subagents {n}"),
                            format!("Agents {n}"),
                            ellipsis_truncate(&format!("Agents {n}"), inner, icons),
                        ],
                        (None, _) => vec![
                            AGENT_PROGRESS_TITLE.to_owned(),
                            ellipsis_truncate(AGENT_PROGRESS_TITLE, inner, icons),
                        ],
                    };
                    let expected = ladder
                        .iter()
                        .find(|candidate| display_width(candidate) <= inner)
                        .cloned()
                        .unwrap_or_else(|| panic!("no candidate at width {width}"));
                    assert_eq!(
                        progress_dialog_title(checklist, agents, width, icons),
                        expected,
                        "width {width} checklist {checklist:?} agents {agents} {icons:?}"
                    );
                    assert!(
                        display_width(&expected) <= inner,
                        "expected overflows width {width}: {expected:?}"
                    );

                    let mut term = Terminal::new(TestBackend::new(width, 4)).unwrap();
                    term.draw(|frame| {
                        let mut view = ProgressViewState::default();
                        render_progress_popup(
                            frame,
                            Rect::new(0, 0, width, 4),
                            palette,
                            ProgressRows {
                                lines: Vec::new(),
                                starts: Vec::new(),
                            },
                            Vec::new(),
                            &mut view,
                            ProgressDialogTitleSpec {
                                checklist_count: checklist,
                                agent_count: agents,
                                icons,
                            },
                        );
                    })
                    .unwrap();
                    let buffer = term.backend().buffer().clone();
                    let row: Vec<String> = (0..width)
                        .map(|x| buffer[(x, 0)].symbol().to_owned())
                        .collect();
                    assert_eq!(row[0], "┌", "width {width} {icons:?}");
                    assert_eq!(row[usize::from(width - 1)], "┐", "width {width} {icons:?}");
                    let title_width = display_width(&expected);
                    assert_eq!(
                        row[1..1 + title_width].concat(),
                        expected,
                        "width {width} {checklist:?} {agents} {icons:?}"
                    );
                    for x in 1..1 + title_width {
                        let cell = &buffer[(x as u16, 0)];
                        assert_eq!(cell.fg, palette.text, "title {x} width {width} {icons:?}");
                        assert!(
                            !cell.modifier.contains(Modifier::BOLD),
                            "title bold {x} width {width} {icons:?}"
                        );
                    }
                    for x in 1 + title_width..usize::from(width - 1) {
                        let cell = &buffer[(x as u16, 0)];
                        assert_eq!(cell.symbol(), "─", "border width {width} x {x} {icons:?}");
                        assert_eq!(
                            cell.fg, palette.border,
                            "border color width {width} x {x} {icons:?}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn agent_progress_section_spacing_without_checklist() {
        let palette = ThemePalette::default();
        let mut with_notice = single_agent_progress("call", "Alpha", "explore", None);
        with_notice.notice = Some("Provider notice".to_owned());
        let lines = line_texts(&with_notice.details(IconMode::Unicode, palette));
        assert_eq!(
            lines,
            ["Provider notice", "", "#1 Alpha explore · Model: model-x"]
        );
        assert!(!lines.iter().any(|line| line == "Subagents"), "{lines:?}");
        let (rect, buffer) = anchored_render(
            &with_notice,
            Rect::new(0, 0, 80, 24),
            Rect::new(30, 2, 10, 1),
            IconMode::Unicode,
            &mut ProgressViewState::default(),
        );
        let rect = rect.expect("popup");
        let title_row = buffer_row_text(&buffer, rect, rect.y);
        assert!(title_row.starts_with("┌Subagents 1"), "{title_row}");
        assert!(!title_row.contains("Agent Progress"), "{title_row}");
        assert!(!title_row.contains("Checklist"), "{title_row}");
        assert!(!buffer_text(&buffer).contains("Checklist"));
        assert!(!buffer_text(&buffer).contains("Subagents\n"), "{title_row}");

        let agents_only = single_agent_progress("call", "Alpha", "explore", None);
        let lines = line_texts(&agents_only.details(IconMode::Unicode, palette));
        assert_eq!(lines, ["#1 Alpha explore · Model: model-x"]);
        let (rect, buffer) = anchored_render(
            &agents_only,
            Rect::new(0, 0, 80, 24),
            Rect::new(30, 2, 10, 1),
            IconMode::Unicode,
            &mut ProgressViewState::default(),
        );
        let rect = rect.expect("popup");
        let title_row = buffer_row_text(&buffer, rect, rect.y);
        assert!(title_row.starts_with("┌Subagents 1"), "{title_row}");
        assert!(!title_row.contains("Agent Progress"), "{title_row}");
        assert!(!title_row.contains("Checklist"), "{title_row}");
    }

    #[test]
    fn displayed_agent_status_filters_launch_phases_only() {
        for omitted in [
            "launching",
            "launched",
            "Launching",
            "LAUNCHED",
            "  launching  ",
            " Launched",
        ] {
            assert_eq!(displayed_agent_status(omitted), "", "{omitted:?}");
        }
        for visible in [
            "running",
            "completed",
            "failed",
            "launch failed",
            "pending",
            "started",
        ] {
            assert_eq!(displayed_agent_status(visible), visible, "{visible:?}");
        }
        assert_eq!(displayed_agent_status("  running  "), "running");
        assert_eq!(displayed_agent_status(""), "");

        let palette = ThemePalette::default();
        for omitted in ["launching", "launched", "Launching", "LAUNCHED"] {
            let mut progress = single_agent_progress("call", "Alpha", "explore", Some("task"));
            progress.agents[0].status = omitted.to_owned();
            let lines = progress.details(IconMode::Unicode, palette);
            let texts = line_texts(&lines);
            assert_eq!(
                texts[0], "#1 Alpha explore · Model: model-x",
                "{omitted} {texts:?}"
            );
            assert!(!texts[0].ends_with(' '), "{omitted} {texts:?}");
        }
        for visible in ["running", "completed", "failed", "launch failed", "pending"] {
            let mut progress = single_agent_progress("call", "Alpha", "explore", Some("task"));
            progress.agents[0].status = visible.to_owned();
            let lines = progress.details(IconMode::Unicode, palette);
            let texts = line_texts(&lines);
            assert_eq!(
                texts[0],
                format!("#1 Alpha explore · Model: model-x  {visible}"),
                "{visible} {texts:?}"
            );
            let status_span = lines[0]
                .spans
                .iter()
                .find(|span| span.content == visible)
                .expect("status span");
            assert_eq!(status_span.style.fg, Some(palette.text), "{visible}");
            assert_eq!(status_span.style, palette.text_style(), "{visible}");
        }
        // Direct header builder also filters launch phases.
        let (line, _) = build_agent_header(
            1,
            "  ",
            "Alpha",
            "explore",
            None,
            None,
            "launching",
            false,
            80,
            IconMode::Unicode,
            palette,
        );
        assert!(line.to_string().starts_with("  #1 Alpha explore"));
        assert!(!line.to_string().contains("launching"));
    }

    fn span_with<'a>(line: &'a Line<'static>, content: &str) -> &'a Span<'static> {
        line.spans
            .iter()
            .find(|span| span.content == content)
            .unwrap_or_else(|| panic!("span {content:?} in {:?}", line.spans))
    }

    #[test]
    fn subagent_header_span_styling_and_truncation_across_themes() {
        for palette in [
            ThemePalette::default_theme(),
            ThemePalette::dark(),
            ThemePalette::light(),
            ThemePalette::high_contrast(),
        ] {
            // Normal wide header.
            let (line, button) = build_agent_header(
                1,
                "  ",
                "Alpha",
                "explore",
                None,
                None,
                "running",
                false,
                80,
                IconMode::Unicode,
                palette,
            );
            assert_eq!(button, Some((67, 13)), "{palette:?}");
            assert_eq!(span_with(&line, "  #1").style.fg, Some(palette.muted));
            let name_span = span_with(&line, "Alpha");
            assert_eq!(name_span.style.fg, Some(palette.markdown_warning));
            assert!(name_span.style.add_modifier.contains(Modifier::BOLD));
            assert_eq!(span_with(&line, " explore").style.fg, Some(palette.muted));
            let status_span = span_with(&line, "running");
            assert_eq!(status_span.style.fg, Some(palette.text));
            assert_eq!(status_span.style, palette.text_style());
            let button_span = line.spans.last().expect("button span");
            assert_eq!(button_span.content, "[ Show more ]");
            assert_eq!(button_span.style.fg, Some(palette.accent));

            // Ellipsized name/role keep their per-token styles.
            let (line, button) = build_agent_header(
                1,
                "  ",
                "a-very-long-subagent-name",
                "a-very-long-role-value",
                None,
                None,
                "running",
                false,
                48,
                IconMode::Unicode,
                palette,
            );
            assert!(button.is_some(), "{palette:?} {line:?}");
            assert!(
                line.spans.iter().any(|span| {
                    span.content.contains('…')
                        && span.style.fg == Some(palette.markdown_warning)
                        && span.style.add_modifier.contains(Modifier::BOLD)
                }),
                "ellipsized name {palette:?} {:?}",
                line.spans
            );
            assert_eq!(span_with(&line, "running").style.fg, Some(palette.text));

            // Ellipsized role (short name) keeps muted style.
            let (line, button) = build_agent_header(
                1,
                "  ",
                "Alpha",
                "a-very-long-role-value",
                None,
                None,
                "running",
                false,
                40,
                IconMode::Unicode,
                palette,
            );
            assert!(button.is_some(), "{palette:?} {line:?}");
            assert_eq!(
                span_with(&line, "Alpha").style.fg,
                Some(palette.markdown_warning)
            );
            assert!(
                line.spans.iter().any(|span| {
                    span.content.contains('…') && span.style.fg == Some(palette.muted)
                }),
                "ellipsized role {palette:?} {:?}",
                line.spans
            );
            assert_eq!(span_with(&line, "running").style.fg, Some(palette.text));

            // Ellipsized status keeps text style.
            let (line, button) = build_agent_header(
                12,
                "  ",
                "a-very-long-subagent-name",
                "a-very-long-role-value",
                None,
                None,
                "a-very-long-status-value",
                false,
                30,
                IconMode::Unicode,
                palette,
            );
            assert_eq!(button, Some((22, 8)), "{palette:?}");
            assert!(
                line.spans.iter().any(|span| {
                    span.content.contains('…') && span.style.fg == Some(palette.text)
                }),
                "ellipsized status {palette:?} {:?}",
                line.spans
            );
        }

        let palette = ThemePalette::default();
        // Empty role: no role span, no stray separator beyond status gap.
        let (line, _) = build_agent_header(
            1,
            "  ",
            "Alpha",
            "",
            None,
            None,
            "running",
            false,
            80,
            IconMode::Unicode,
            palette,
        );
        assert!(line.to_string().starts_with("  #1 Alpha  running"));
        assert_eq!(
            span_with(&line, "Alpha").style.fg,
            Some(palette.markdown_warning)
        );
        // Empty name: no warning-styled span.
        let (line, _) = build_agent_header(
            1,
            "  ",
            "",
            "explore",
            None,
            None,
            "running",
            false,
            80,
            IconMode::Unicode,
            palette,
        );
        assert!(line.to_string().starts_with("  #1 explore  running"));
        assert!(
            line.spans
                .iter()
                .all(|span| span.style.fg != Some(palette.markdown_warning)),
            "{:?}",
            line.spans
        );
        // No-button fallback keeps styled header.
        let (line, button) = build_agent_header(
            12,
            "  ",
            "Alpha",
            "explore",
            None,
            None,
            "running",
            false,
            10,
            IconMode::Unicode,
            palette,
        );
        assert_eq!(button, None);
        assert_eq!(span_with(&line, "  #12").style.fg, Some(palette.muted));
        let name_span = span_with(&line, "Alpha");
        assert_eq!(name_span.style.fg, Some(palette.markdown_warning));
        assert!(name_span.style.add_modifier.contains(Modifier::BOLD));
        assert_eq!(span_with(&line, " explore").style.fg, Some(palette.muted));
        assert_eq!(span_with(&line, "running").style.fg, Some(palette.text));
    }

    #[test]
    fn batch_and_single_launch_metadata_rows_and_name_fallback() {
        let palette = ThemePalette::default();
        // Single launch: no second metadata row at all.
        let single = single_agent_progress("call", "Alpha", "explore", Some("do it"));
        let texts = line_texts(&single.details(IconMode::Unicode, palette));
        assert_eq!(
            texts,
            ["#1 Alpha explore · Model: model-x", "  Task: do it"]
        );
        assert!(texts.iter().all(|line| !line.contains("Launch:")));
        // Batch: inline Batch only, no Launch suffix.
        let mut batch_progress = Progress::default();
        let batch2 = serde_json::json!({
            "title":"Run invoke_subagent","status":"in_progress",
            "rawInput":{"Subagents":[
                {"Role":"Alpha","TypeName":"explore","Prompt":"inspect"},
                {"Role":"Beta","TypeName":"review"}
            ]}
        });
        batch_progress.apply(crate::agent_progress::acp_tool("call", &batch2, false).unwrap());
        let texts = line_texts(&batch_progress.details(IconMode::Unicode, palette));
        assert_eq!(texts[0], "#1 Alpha explore · Batch: 1/2", "{texts:?}");
        assert_eq!(texts[1], "  Task: inspect", "{texts:?}");
        assert_eq!(texts[2], "#2 Beta review · Batch: 2/2", "{texts:?}");
        assert_eq!(texts.len(), 3, "{texts:?}");
        assert!(
            texts.iter().all(|line| !line.starts_with("  Batch:")
                && !line.starts_with("  Model:")
                && !line.contains("Launch:")),
            "{texts:?}"
        );
        assert!(texts.iter().all(|line| line != "Subagents"), "{texts:?}");
        assert_eq!(
            batch_progress.agents[0].launch_title.as_deref(),
            Some("Run invoke_subagent")
        );
        assert_eq!(batch_progress.agents[0].status, "launching");

        // Missing Role/name falls back to launch_title as the displayed name,
        // with no Launch row.
        let mut fallback = Progress::default();
        let solo = serde_json::json!({
            "title":"Run invoke_subagent","status":"completed",
            "rawInput":{"TypeName":"explore","Prompt":"do it"}
        });
        fallback.apply(crate::agent_progress::acp_tool("solo", &solo, false).unwrap());
        assert_eq!(fallback.agents[0].name, "Run invoke_subagent");
        assert_eq!(fallback.agents[0].status, "launched");
        let texts = line_texts(&fallback.details(IconMode::Unicode, palette));
        assert_eq!(texts[0], "#1 Run invoke_subagent explore", "{texts:?}");
        assert!(
            texts.iter().all(|line| !line.contains("Launch:")),
            "{texts:?}"
        );
        assert!(
            texts.iter().all(|line| !line.contains("launched")),
            "{texts:?}"
        );
    }

    #[test]
    fn agent_progress_subagent_disk_free_repaint() {
        let long_task = "word ".repeat(30).trim().to_owned() + " hidden-tail";
        let progress = single_agent_progress("call", "Alpha", "explore", Some(&long_task));
        let mut scroll = ProgressViewState::default();
        crate::tui::projections::reset_projection_load_counts();
        let texts = {
            let _guard = crate::tui::guarded_fs::forbid_io();
            let (_, cold) = anchored_render(
                &progress,
                Rect::new(0, 0, 60, 16),
                Rect::new(20, 1, 10, 1),
                IconMode::Unicode,
                &mut scroll,
            );
            scroll.expanded.insert(progress.agents[0].id().to_owned());
            let (_, warm) = anchored_render(
                &progress,
                Rect::new(0, 0, 60, 16),
                Rect::new(20, 1, 10, 1),
                IconMode::Unicode,
                &mut scroll,
            );
            [buffer_text(&cold), buffer_text(&warm)]
        };
        assert_eq!(crate::tui::projections::projection_load_count(), 0);
        assert_eq!(crate::tui::projections::dashboard_audit_load_count(), 0);
        assert!(texts[0].contains("[ Show more ]"), "{}", texts[0]);
        assert!(texts[1].contains("[ Show less ]"), "{}", texts[1]);
        assert!(texts[1].contains("hidden-tail"), "{}", texts[1]);
    }

    #[test]
    fn inline_batch_and_model_styling_across_themes() {
        for palette in [
            ThemePalette::default_theme(),
            ThemePalette::dark(),
            ThemePalette::light(),
            ThemePalette::high_contrast(),
        ] {
            let mut progress = Progress::default();
            let batch = serde_json::json!({
                "title":"Run invoke_subagent","status":"in_progress",
                "rawInput":{"Subagents":[
                    {"Role":"Alpha","TypeName":"explore","Prompt":"task","Model":"model-a"},
                    {"Role":"Beta","TypeName":"review","Prompt":"short"}
                ]}
            });
            progress.apply(crate::agent_progress::acp_tool("call", &batch, false).unwrap());
            progress.agents[0].status = "running".into();
            let lines = progress.details(IconMode::Unicode, palette);
            let header = &lines[0];
            assert_eq!(
                header.to_string(),
                "#1 Alpha explore · Batch: 1/2 · Model: model-a  running",
                "{palette:?}"
            );
            assert_eq!(span_with(header, "#1").style, palette.muted_style());
            let name = span_with(header, "Alpha");
            assert_eq!(name.style, agent_name_style(palette), "{palette:?}");
            assert!(name.style.add_modifier.contains(Modifier::BOLD));
            assert_eq!(span_with(header, " explore").style, palette.muted_style());
            assert_eq!(span_with(header, " · Batch: ").style, palette.muted_style());
            assert_eq!(span_with(header, "1/2").style, palette.text_style());
            assert_eq!(span_with(header, " · Model: ").style, palette.muted_style());
            assert_eq!(span_with(header, "model-a").style, palette.text_style());
            assert_eq!(span_with(header, "running").style, palette.text_style());
            assert_eq!(
                lines[2].to_string(),
                "#2 Beta review · Batch: 2/2",
                "{palette:?}"
            );
            assert_eq!(lines[1].to_string(), "  Task: task", "{palette:?}");
            assert_eq!(lines[3].to_string(), "  Task: short", "{palette:?}");
            assert!(
                lines.iter().all(|line| {
                    let text = line.to_string();
                    !text.starts_with("  Batch:") && !text.starts_with("  Model:")
                }),
                "{palette:?} {lines:?}"
            );

            // Missing name/role and trimmed or whitespace-only models render
            // cleanly without dangling separators or double spaces.
            let mut clean = single_agent_progress("call", "Alpha", "explore", None);
            clean.agents[0].name.clear();
            clean.agents[0].role.clear();
            clean.agents[0].batch_position = Some(1);
            clean.agents[0].batch_total = Some(2);
            clean.agents[0].model = Some("  model-trimmed  ".into());
            clean.agents[0].status = String::new();
            let lines = clean.details(IconMode::Unicode, palette);
            let text = lines[0].to_string();
            assert_eq!(
                text, "#1 · Batch: 1/2 · Model: model-trimmed",
                "{palette:?}"
            );
            assert!(!text.trim_start().contains("  "), "{palette:?} {text:?}");
            clean.agents[0].batch_position = None;
            clean.agents[0].batch_total = None;
            clean.agents[0].model = Some(" \t ".into());
            let lines = clean.details(IconMode::Unicode, palette);
            assert_eq!(lines[0].to_string(), "#1", "{palette:?}");
            assert!(!lines[0].to_string().contains('·'), "{palette:?}");
        }
    }

    #[test]
    fn header_degradation_peels_model_then_batch_then_role_then_name() {
        let palette = ThemePalette::default();
        let build = |avail: usize| {
            build_agent_header(
                1,
                "  ",
                "Alpha",
                "explore",
                Some("1/2"),
                Some("model-long-name"),
                "running",
                false,
                avail,
                IconMode::Unicode,
                palette,
            )
        };
        let check_button = |line: &Line<'static>,
                            button: Option<(usize, usize)>,
                            avail: usize,
                            suffix: &str,
                            label: &str| {
            let (col, width) =
                button.unwrap_or_else(|| panic!("{label}: missing button: {line:?}"));
            let text = line.to_string();
            assert_eq!(width, display_width(suffix), "{label}: {text:?}");
            assert_eq!(col + width, avail, "{label}: {text:?}");
            assert_eq!(display_width(&text), avail, "{label}: {text:?}");
            assert!(text.ends_with(suffix), "{label}: {text:?}");
        };

        // 1. Wide status gap with the full button.
        let (line, button) = build(79);
        let text = line.to_string();
        assert!(
            text.starts_with("  #1 Alpha explore · Batch: 1/2 · Model: model-long-name  running"),
            "{text:?}"
        );
        check_button(&line, button, 79, "[ Show more ]", "wide gap");

        // 2. Reduced status gap with the full button.
        let (line, button) = build(78);
        let text = line.to_string();
        assert!(
            text.starts_with("  #1 Alpha explore · Batch: 1/2 · Model: model-long-name running"),
            "{text:?}"
        );
        assert!(!text.contains("model-long-name  running"), "{text:?}");
        check_button(&line, button, 78, "[ Show more ]", "reduced gap");

        // 3. Ellipsized model with Batch, role, name and status intact.
        let (line, button) = build(70);
        let text = line.to_string();
        assert!(
            text.contains("  #1 Alpha explore · Batch: 1/2 · Model: model-… running"),
            "{text:?}"
        );
        assert_eq!(span_with(&line, "model-…").style, palette.text_style());
        assert_eq!(span_with(&line, " · Model: ").style, palette.muted_style());
        check_button(&line, button, 70, "[ Show more ]", "ellipsized model");

        // 4. Model cleanly omitted while Batch and the rest stay intact.
        let (line, button) = build(64);
        let text = line.to_string();
        assert!(
            text.contains("  #1 Alpha explore · Batch: 1/2 running"),
            "{text:?}"
        );
        assert!(!text.contains("Model"), "{text:?}");
        check_button(&line, button, 64, "[ Show more ]", "omitted model");

        // 5. Batch cleanly omitted with Model still omitted.
        let (line, button) = build(53);
        let text = line.to_string();
        assert!(text.contains(" · Batch: 1/2"), "{text:?}");
        assert!(!text.contains("Model"), "{text:?}");
        check_button(&line, button, 53, "[ Show more ]", "batch kept");
        let (line, button) = build(52);
        let text = line.to_string();
        assert!(text.contains("  #1 Alpha explore running"), "{text:?}");
        assert!(
            !text.contains("Batch") && !text.contains("Model"),
            "{text:?}"
        );
        check_button(&line, button, 52, "[ Show more ]", "omitted batch");

        // 6. Ellipsized role, then name, then compact button, then status.
        let (line, button) = build(39);
        let text = line.to_string();
        assert!(text.contains("  #1 Alpha explo… running"), "{text:?}");
        assert_eq!(span_with(&line, " explo…").style, palette.muted_style());
        check_button(&line, button, 39, "[ Show more ]", "ellipsized role");
        let (line, button) = build(31);
        let text = line.to_string();
        assert!(text.contains("  #1 Alp… running"), "{text:?}");
        assert_eq!(span_with(&line, "Alp…").style, agent_name_style(palette));
        assert!(!text.contains("explore"), "{text:?}");
        check_button(&line, button, 31, "[ Show more ]", "ellipsized name");
        let (line, button) = build(25);
        let text = line.to_string();
        assert!(text.starts_with("  #1 Al… running"), "{text:?}");
        assert!(!text.contains("[ Show more ]"), "{text:?}");
        check_button(&line, button, 25, "[ More ]", "compact button");
        let (line, button) = build(20);
        let text = line.to_string();
        assert!(text.contains("  #1 runni…"), "{text:?}");
        assert_eq!(span_with(&line, "runni…").style, palette.text_style());
        assert!(!text.contains("Alpha"), "{text:?}");
        check_button(&line, button, 20, "[ More ]", "ellipsized status");

        // Final fallback keeps the full styled original header without a button.
        let (line, button) = build(12);
        assert_eq!(button, None);
        assert_eq!(
            line.to_string(),
            "  #1 Alpha explore · Batch: 1/2 · Model: model-long-name  running"
        );
        assert_eq!(span_with(&line, "  #1").style, palette.muted_style());
        assert_eq!(span_with(&line, "Alpha").style, agent_name_style(palette));
        assert_eq!(span_with(&line, " · Batch: ").style, palette.muted_style());
        assert_eq!(span_with(&line, "1/2").style, palette.text_style());
        assert_eq!(span_with(&line, " · Model: ").style, palette.muted_style());
        assert_eq!(
            span_with(&line, "model-long-name").style,
            palette.text_style()
        );
        assert_eq!(span_with(&line, "running").style, palette.text_style());
    }

    #[test]
    fn header_model_truncation_handles_wide_characters_and_ascii_ellipsis() {
        assert_eq!(fit_truncated_model("界界界", 0, IconMode::Unicode), None);
        assert_eq!(fit_truncated_model("界界界", 1, IconMode::Unicode), None);
        assert_eq!(fit_truncated_model("界界界", 2, IconMode::Unicode), None);
        assert_eq!(
            fit_truncated_model("界界界", 3, IconMode::Unicode).as_deref(),
            Some("界…")
        );
        assert_eq!(fit_truncated_model("abcdef", 2, IconMode::Ascii), None);
        assert_eq!(fit_truncated_model("abcdef", 3, IconMode::Ascii), None);
        assert_eq!(
            fit_truncated_model("abcdef", 4, IconMode::Ascii).as_deref(),
            Some("a...")
        );

        let palette = ThemePalette::default();
        // Two columns remaining cannot fit a wide character before the
        // ellipsis, so the whole Model segment is omitted cleanly.
        let (line, button) = build_agent_header(
            1,
            "  ",
            "Alpha",
            "",
            None,
            Some("界界界"),
            "",
            false,
            36,
            IconMode::Unicode,
            palette,
        );
        let text = line.to_string();
        assert!(button.is_some(), "{text:?}");
        assert!(!text.contains("Model"), "{text:?}");
        assert!(!text.contains('…'), "{text:?}");
        assert_eq!(display_width(&text), 36, "{text:?}");
        // Three columns fit one wide character plus the ellipsis.
        let (line, button) = build_agent_header(
            1,
            "  ",
            "Alpha",
            "",
            None,
            Some("界界界"),
            "",
            false,
            37,
            IconMode::Unicode,
            palette,
        );
        let text = line.to_string();
        assert!(button.is_some(), "{text:?}");
        assert!(text.contains(" · Model: 界…"), "{text:?}");
        assert_eq!(display_width(&text), 37, "{text:?}");

        // ASCII mode needs three dots plus at least one model character.
        for (avail, expect_model) in [(36, false), (37, false), (38, true)] {
            let (line, button) = build_agent_header(
                1,
                "  ",
                "Alpha",
                "",
                None,
                Some("abcdef"),
                "",
                false,
                avail,
                IconMode::Ascii,
                palette,
            );
            let text = line.to_string();
            assert!(button.is_some(), "{text:?}");
            assert_eq!(display_width(&text), avail, "{text:?}");
            assert_eq!(text.contains(" · Model: "), expect_model, "{text:?}");
            if expect_model {
                assert!(text.contains(" · Model: a..."), "{text:?}");
            } else {
                assert!(!text.contains("Model"), "{text:?}");
            }
        }
    }

    #[test]
    fn header_with_batch_and_model_never_dangles_across_widths() {
        let palette = ThemePalette::default();
        let full_header = "  #1 Alpha explore · Batch: 1/2 · Model: model-long-name  running";
        for icons in [IconMode::Unicode, IconMode::Ascii] {
            for avail in 1..=90 {
                let (line, button) = build_agent_header(
                    1,
                    "  ",
                    "Alpha",
                    "explore",
                    Some("1/2"),
                    Some("model-long-name"),
                    "running",
                    false,
                    avail,
                    icons,
                    palette,
                );
                let text = line.to_string();
                match button {
                    Some((col, width)) => {
                        assert_eq!(display_width(&text), avail, "{icons:?} {avail} {text:?}");
                        assert_eq!(col + width, avail, "{icons:?} {avail} {text:?}");
                        assert!(
                            width >= display_width("[ More ]"),
                            "{icons:?} {avail} {text:?}"
                        );
                        assert!(
                            text.ends_with("[ Show more ]") || text.ends_with("[ More ]"),
                            "{icons:?} {avail} {text:?}"
                        );
                        assert!(text.starts_with("  #1"), "{icons:?} {avail} {text:?}");
                        let before_button = &line.spans[..line.spans.len() - 1];
                        assert!(
                            before_button.iter().any(|span| span.content.ends_with(' ')),
                            "button needs a separating space: {icons:?} {avail} {text:?}"
                        );
                    }
                    None => {
                        assert_eq!(text, full_header, "{icons:?} {avail}");
                        assert!(!text.contains("[ Show more ]"), "{icons:?} {avail}");
                        assert!(!text.contains("[ More ]"), "{icons:?} {avail}");
                    }
                }
                assert!(!text.ends_with(" · Model: "), "{icons:?} {avail} {text:?}");
                assert!(!text.ends_with(" · Batch: "), "{icons:?} {avail} {text:?}");
                for label in [" · Batch: ", " · Model: "] {
                    if let Some(index) = line.spans.iter().position(|span| span.content == label) {
                        let value = line.spans.get(index + 1).unwrap_or_else(|| {
                            panic!("{label:?} dangling at {icons:?} {avail}: {text:?}")
                        });
                        assert!(
                            !value.content.is_empty() && !value.content.trim().is_empty(),
                            "{label:?} empty at {icons:?} {avail}: {text:?}"
                        );
                        assert!(
                            value.content != "…" && value.content != "...",
                            "{label:?} ellipsis-only at {icons:?} {avail}: {text:?}"
                        );
                        assert_eq!(
                            value.style,
                            palette.text_style(),
                            "{label:?} style at {icons:?} {avail}: {text:?}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn no_toggle_header_widens_and_wraps_batch_and_model_without_io() {
        let mut progress = single_agent_progress("call", "Alpha", "explore", None);
        progress.agents[0].batch_position = Some(1);
        progress.agents[0].batch_total = Some(2);
        progress.agents[0].model = Some("model-a".to_owned());
        let _guard = crate::tui::guarded_fs::forbid_io();

        let mut scroll = ProgressViewState::default();
        let (rect, buffer) = anchored_render(
            &progress,
            Rect::new(0, 0, 80, 24),
            Rect::new(30, 2, 10, 1),
            IconMode::Unicode,
            &mut scroll,
        );
        let rect = rect.expect("wide dialog");
        assert_eq!(rect.width, 50, "{}", buffer_text(&buffer));
        assert!(scroll.toggles.is_empty());
        let wide_text = buffer_text(&buffer);
        let header_row = wide_text
            .lines()
            .find(|line| line.contains("#1 Alpha"))
            .expect("wide header row");
        assert!(header_row.contains("Batch: 1/2"), "{header_row}");
        assert!(header_row.contains("Model: model-a"), "{header_row}");
        assert_eq!(
            wide_text
                .lines()
                .filter(|line| line.contains("Batch:"))
                .count(),
            1,
            "{wide_text}"
        );
        assert_eq!(
            wide_text
                .lines()
                .filter(|line| line.contains("Model:"))
                .count(),
            1,
            "{wide_text}"
        );

        let mut scroll = ProgressViewState::default();
        let (rect, buffer) = anchored_render(
            &progress,
            Rect::new(0, 0, 40, 20),
            Rect::new(15, 2, 10, 1),
            IconMode::Unicode,
            &mut scroll,
        );
        let rect = rect.expect("narrow dialog");
        assert_eq!(rect.width, 40);
        assert!(scroll.toggles.is_empty());
        let narrow_text = buffer_text(&buffer);
        assert!(narrow_text.contains("Batch: 1/2"), "{narrow_text}");
        assert!(narrow_text.contains("Model: model-a"), "{narrow_text}");
        assert!(!narrow_text.contains("[ Show"), "{narrow_text}");
    }

    #[test]
    fn inline_eligibility_and_scroll_hint_variants() {
        let palette = ThemePalette::default();
        assert!(!Progress::default().has_inline_dashboard_content());
        assert!(
            !Progress {
                context: Some(Context {
                    used: 10,
                    capacity: Some(100),
                }),
                ..Default::default()
            }
            .has_inline_dashboard_content()
        );
        assert!(
            !Progress {
                notice: Some("Provider notice".into()),
                ..Default::default()
            }
            .has_inline_dashboard_content()
        );
        let entries = Progress {
            entries: vec![entry("Step", Status::Active)],
            ..Default::default()
        };
        assert!(entries.has_inline_dashboard_content());
        let mut agents_only = Progress::default();
        agents_only.apply(
            crate::agent_progress::acp_tool(
                "call",
                &serde_json::json!({
                    "title": "launch_subagent",
                    "rawInput": {"name": "Alpha", "role": "explore"},
                }),
                false,
            )
            .unwrap(),
        );
        assert!(agents_only.entries.is_empty());
        assert!(agents_only.has_inline_dashboard_content());

        // Width measurement includes the full task text so collapsing or
        // expanding never changes the preferred inline width.
        let long_task = format!("{} hidden-tail", "word ".repeat(20));
        let mut progress = Progress {
            entries: vec![entry("Step", Status::Active)],
            ..Default::default()
        };
        progress.apply(
            crate::agent_progress::acp_tool(
                "call",
                &serde_json::json!({
                    "title": "launch_subagent",
                    "rawInput": {"name": "Alpha", "role": "explore", "prompt": long_task},
                }),
                false,
            )
            .unwrap(),
        );
        let width = progress.inline_preferred_width(IconMode::Unicode, palette);
        let measure_width = width.min(80);
        let mut expanded = BTreeSet::new();
        let collapsed_height =
            progress.inline_content_height(measure_width, IconMode::Unicode, palette, &expanded);
        expanded.insert("call/0".to_owned());
        let expanded_height =
            progress.inline_content_height(measure_width, IconMode::Unicode, palette, &expanded);
        assert!(expanded_height > collapsed_height);

        assert_eq!(
            progress_scroll_hint(IconMode::Unicode, 0, 5, 30),
            Some("↓ Scroll")
        );
        assert_eq!(
            progress_scroll_hint(IconMode::Unicode, 2, 5, 30),
            Some("↑↓ Scroll")
        );
        assert_eq!(
            progress_scroll_hint(IconMode::Unicode, 5, 5, 30),
            Some("↑ Scroll")
        );
        assert_eq!(
            progress_scroll_hint(IconMode::Ascii, 0, 5, 30),
            Some("v Scroll")
        );
        assert_eq!(
            progress_scroll_hint(IconMode::Ascii, 2, 5, 30),
            Some("^v Scroll")
        );
        assert_eq!(
            progress_scroll_hint(IconMode::Ascii, 5, 5, 30),
            Some("^ Scroll")
        );
        assert_eq!(progress_scroll_hint(IconMode::Unicode, 2, 5, 6), Some("↑↓"));
        assert_eq!(progress_scroll_hint(IconMode::Ascii, 0, 5, 4), Some("v"));
        assert_eq!(progress_scroll_hint(IconMode::Unicode, 0, 5, 3), Some("↓"));
        assert_eq!(progress_scroll_hint(IconMode::Unicode, 0, 5, 2), None);
    }
}
