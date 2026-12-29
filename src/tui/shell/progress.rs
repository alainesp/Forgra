use super::*;
use crate::agent_progress::{Context, Progress, Status};

const AGENT_PROGRESS_TITLE: &str = "Agent Progress";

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

impl Progress {
    pub(in crate::tui) fn has_dialog_content(&self) -> bool {
        self.notice.is_some() || !self.entries.is_empty() || !self.agents.is_empty()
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
        let mut lines = Vec::new();
        if let Some(note) = &self.notice {
            lines.push(Line::raw(note.clone()));
        }
        if let Some(count) = self.count_label() {
            if !lines.is_empty() {
                lines.push(Line::default());
            }
            lines.push(Line::styled(
                format!("Checklist   {count}"),
                Style::default().fg(palette.accent),
            ));
            for entry in &self.entries {
                match entry.status {
                    Status::Completed => {
                        let icon = if icons == IconMode::Ascii {
                            "[x]"
                        } else {
                            "✓"
                        };
                        lines.push(Line::from(vec![
                            Span::raw("  "),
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
                            format!("  {icon} {}", entry.text),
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
                            format!("  {icon} {}", entry.text),
                            tui_unexecuted_step_style(),
                        ));
                    }
                }
            }
        }
        if !self.agents.is_empty() {
            lines.push(Line::styled(
                "Subagents",
                Style::default().fg(palette.accent),
            ));
            let label_style = palette.muted_style();
            let value_style = palette.text_style();
            for (index, a) in self.agents.iter().enumerate() {
                lines.push(Line::from(format!(
                    "  #{} {} {}  {}",
                    index + 1,
                    a.name,
                    a.role,
                    a.status
                )));
                let batch = match (a.batch_position, a.batch_total) {
                    (Some(position), Some(total)) => Some(format!("{position}/{total}")),
                    _ => None,
                };
                if batch.is_some() || a.launch_title.is_some() {
                    let mut spans = Vec::new();
                    if let Some(batch) = &batch {
                        spans.push(Span::styled("    Batch: ", label_style));
                        spans.push(Span::styled(batch.clone(), value_style));
                    }
                    if let Some(title) = &a.launch_title {
                        if !spans.is_empty() {
                            spans.push(Span::styled(" · ", label_style));
                        } else {
                            spans.push(Span::styled("    ", label_style));
                        }
                        spans.push(Span::styled("Launch: ", label_style));
                        spans.push(Span::styled(title.clone(), value_style));
                    }
                    lines.push(Line::from(spans));
                }
                if let Some(task) = &a.task {
                    lines.push(Line::from(vec![
                        Span::styled("    Task: ", label_style),
                        Span::styled(task.clone(), value_style),
                    ]));
                }
                if let Some(model) = &a.model {
                    lines.push(Line::from(vec![
                        Span::styled("    Model: ", label_style),
                        Span::styled(model.clone(), value_style),
                    ]));
                }
            }
        }
        if lines.is_empty() {
            lines.push(Line::from("No progress reported"));
        }
        lines
    }

    pub(in crate::tui) fn render_anchored_progress_dialog(
        &self,
        frame: &mut Frame<'_>,
        terminal: Rect,
        anchor: Rect,
        icons: IconMode,
        palette: ThemePalette,
        scroll: &mut ProgressScroll,
    ) -> Option<Rect> {
        let terminal = terminal.intersection(frame.area());
        if terminal.width < 5 || terminal.height < 3 {
            return None;
        }
        let anchor = anchor.intersection(terminal);
        let anchor_visible = !anchor.is_empty();

        let details = self.details(icons, palette);
        let content_width = details
            .iter()
            .map(|line| line.width())
            .max()
            .unwrap_or(0)
            .max(display_width(AGENT_PROGRESS_TITLE));
        // Grow to the longest rendered line (plus padding and borders),
        // up to 90% of the terminal width; the previous 76-column cap is
        // preserved on terminals too small for 90% to exceed it.
        let terminal_width = usize::from(terminal.width);
        let width_cap = 76.max(terminal_width * 9 / 10).min(terminal_width);
        let natural_width = (content_width
            .saturating_add(4)
            .min(width_cap)
            .min(terminal_width)) as u16;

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

        let model = wrap_progress_details(&details, width - 4);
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
            &mut scroll.rows,
            &mut scroll.offset,
            1,
        );
        Some(area)
    }
}

struct ProgressRows {
    lines: Vec<Line<'static>>,
    starts: Vec<(usize, usize)>,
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
    rows: &mut ReadingRows,
    offset: &mut usize,
    horizontal_padding: u16,
) {
    let block = panel_block(AGENT_PROGRESS_TITLE, palette);
    let content_area = inset_rect(block.inner(area), horizontal_padding, 0);
    rows.refit(starts, offset);
    let visible = usize::from(content_area.height);
    *offset = (*offset).min(lines.len().saturating_sub(visible));
    frame.render_widget(Clear, area);
    frame.render_widget(block, area);
    if content_area.width == 0 || content_area.height == 0 {
        return;
    }
    let lines: Vec<_> = lines.into_iter().skip(*offset).take(visible).collect();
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

impl ProgressScroll {
    pub(in crate::tui) fn scroll_key(&mut self, key: KeyCode) {
        progress_scroll_key(&mut self.offset, key);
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
        let Some((_, scroll)) = &mut self.progress_dialog else {
            return;
        };
        progress_scroll_key(scroll, key);
    }

    pub(super) fn render_progress_dialog(&mut self, frame: &mut Frame<'_>, root: Rect) {
        let Some((id, offset)) = self.progress_dialog else {
            return;
        };
        let Some(progress) = self.agent_progress_progress(id) else {
            self.progress_dialog = None;
            return;
        };
        if !progress.has_dialog_content() {
            self.progress_dialog = None;
            return;
        }
        let details = progress.details(self.icon_mode, self.palette);
        // Content-aware width: fit the longest rendered line (plus
        // borders) up to 90% of the terminal width, keeping the previous
        // 76-column baseline for short content and on small terminals.
        let content_width = details
            .iter()
            .map(|line| line.width())
            .max()
            .unwrap_or(0)
            .max(display_width(AGENT_PROGRESS_TITLE));
        let terminal_width = usize::from(root.width);
        let width_cap = 76.max(terminal_width * 9 / 10).min(terminal_width);
        let baseline_width = 76.min(terminal_width);
        let width = (content_width.saturating_add(2))
            .clamp(baseline_width, width_cap.max(baseline_width)) as u16;
        let model = wrap_progress_details(&details, width.saturating_sub(2));
        let terminal_height = usize::from(root.height);
        let height_cap = 22.max(terminal_height * 9 / 10).min(terminal_height);
        let height = (model.lines.len().saturating_add(2))
            .max(22)
            .min(height_cap) as u16;
        let area = centered_rect(width, height, root);
        let mut offset = offset;
        self.set_cursor_target(None);
        render_progress_popup(
            frame,
            area,
            self.palette,
            model,
            &mut self.progress_rows,
            &mut offset,
            0,
        );
        self.progress_dialog = Some((id, offset));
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
            dialog.rendered = None;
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
            scroll: ProgressScroll::default(),
            rendered: None,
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
                    dialog.scroll.scroll_key(key.code);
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
                    dialog.scroll.scroll_key(code);
                }
            }
            MouseEventKind::Down(MouseButton::Left) => {
                let Some((target, rendered)) = self
                    .dashboard_progress_dialog
                    .as_ref()
                    .map(|dialog| (dialog.target, dialog.rendered))
                else {
                    return;
                };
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
        dialog.rendered = progress.render_anchored_progress_dialog(
            frame,
            root,
            fresh.card_area,
            self.icon_mode,
            self.palette,
            &mut dialog.scroll,
        );
        if dialog.rendered.is_none() {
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
        assert!(
            progress
                .details(IconMode::Ascii, palette)
                .iter()
                .any(|line| line.to_string() == "Subagents")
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
        assert_eq!(lines[0], "Subagents");
        assert_eq!(lines[1], "  #1 Alpha explore  launching");
        assert_eq!(lines[2], "    Batch: 1/2 · Launch: Run invoke_subagent");
        assert_eq!(lines[3], "    Task: inspect the parser");
        assert_eq!(lines[4], "    Model: model-a");
        assert_eq!(lines[5], "  #2 Beta review  launching");
        assert_eq!(lines[6], "    Batch: 2/2 · Launch: Run invoke_subagent");
        assert_eq!(lines.len(), 7, "{lines:?}");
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
        assert_eq!(lines[0], "Subagents");
        assert_eq!(lines[1], "  #1 Solo explore  launched");
        assert_eq!(lines[2], "    Launch: Run invoke_subagent");
        assert_eq!(lines[3], "    Task: do it");
        assert_eq!(lines.len(), 4, "{lines:?}");
        assert!(
            lines
                .iter()
                .all(|line| !line.contains("Batch:") && !line.contains("Model:"))
        );
        // Providers without launch details keep the single-line rows.
        let mut plain = Progress::default();
        let event = serde_json::json!({"threadId":"p","turnId":"t","item":{"type":"subAgentActivity","agentThreadId":"c","agentPath":"child","agentRole":"worker","kind":"running"}});
        plain.apply(crate::agent_progress::codex("item/completed", &event, "p", "t").unwrap());
        let lines: Vec<String> = plain
            .details(IconMode::Unicode, palette)
            .iter()
            .map(|line| line.to_string())
            .collect();
        assert_eq!(lines, ["Subagents", "  #1 child worker  running"]);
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
        let mut scroll = ProgressScroll::default();
        let (rect, buffer) = anchored_render(
            &progress,
            Rect::new(0, 0, 60, 10),
            Rect::new(20, 1, 10, 1),
            IconMode::Unicode,
            &mut scroll,
        );
        let rect = rect.expect("agents-only anchored dialog");
        let text = buffer_text(&buffer);
        assert!(text.contains("Subagents"), "{text}");
        assert!(text.contains("Batch: 1/2"), "{text}");
        assert!(text.contains("word"), "{text}");
        // The long task wraps, and scrolling reaches the second child.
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
        scroll: &mut ProgressScroll,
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
        assert_eq!(lines[2], "Checklist   1/4");
        assert_eq!(lines[3], "  ✓ First done");
        // The active marker is the shared animated running icon.
        let active_icon = tui_running_status_icon(IconMode::Unicode, tui_running_status_frame());
        assert!(
            (0..4).any(|frame| lines[4]
                == format!(
                    "  {} Second active",
                    tui_running_status_icon(IconMode::Unicode, frame)
                )),
            "active line {:?} should use a running icon (frame icon {active_icon:?})",
            lines[4]
        );
        assert!(
            active_icon == "◐" || active_icon == "◓" || active_icon == "◑" || active_icon == "◒"
        );
        assert_eq!(lines[5], "  ○ Third pending");
        assert_eq!(lines[6], "  ○ Fourth pending");
        assert_eq!(lines[7], "Subagents");
        assert_eq!(lines[8], "  #1 Alpha researcher  launching");
        assert_eq!(lines[9], "    Launch: launch_subagent");
        assert_eq!(lines[10], "  #2 Beta reviewer  launching");
        assert_eq!(lines[11], "    Launch: launch_subagent");
        assert!(
            lines.iter().all(|line| !line.contains("Context window")
                && !line.contains("tokens")
                && !line.contains("42,000")),
            "{lines:?}"
        );
        let unicode = progress.details(IconMode::Unicode, palette);
        assert_eq!(unicode[2].style.fg, Some(palette.accent));
        // Completed: unstyled indent, success marker, muted text.
        assert_eq!(unicode[3].to_string(), "  ✓ First done");
        assert_eq!(unicode[3].spans.len(), 3, "{:?}", unicode[3].spans);
        assert_eq!(unicode[3].spans[0].content, "  ");
        assert_eq!(unicode[3].spans[0].style.fg, None);
        assert_eq!(unicode[3].spans[1].content, "✓");
        assert_eq!(unicode[3].spans[1].style.fg, Some(palette.success));
        assert_eq!(unicode[3].spans[2].content, " First done");
        assert_eq!(unicode[3].spans[2].style.fg, Some(palette.muted));
        assert_eq!(unicode[4].style.fg, Some(palette.accent));
        // Pending: the whole row (marker and text) uses the shared
        // unexecuted-step style, not the theme muted color.
        assert_eq!(unicode[5].style.fg, Some(Color::DarkGray));
        assert_eq!(unicode[5].style, tui_unexecuted_step_style());
        assert_eq!(unicode[5].to_string(), "  ○ Third pending");
        assert_eq!(unicode[5].spans[0].content, "  ○ Third pending");
        assert_eq!(unicode[6].style.fg, Some(Color::DarkGray));
        assert_eq!(unicode[6].style, tui_unexecuted_step_style());
        assert_eq!(unicode[7].style.fg, Some(palette.accent));

        let ascii: Vec<String> = progress
            .details(IconMode::Ascii, palette)
            .iter()
            .map(|line| line.to_string())
            .collect();
        assert_eq!(ascii[3], "  [x] First done");
        assert!(
            (0..4).any(|frame| {
                ascii[4]
                    == format!(
                        "  {} Second active",
                        tui_running_status_icon(IconMode::Ascii, frame)
                    )
            }),
            "ascii active line {:?}",
            ascii[4]
        );
        assert_eq!(ascii[5], "  [ ] Third pending");
        let ascii_lines = progress.details(IconMode::Ascii, palette);
        assert_eq!(ascii_lines[3].spans.len(), 3, "{:?}", ascii_lines[3].spans);
        assert_eq!(ascii_lines[3].spans[0].content, "  ");
        assert_eq!(ascii_lines[3].spans[0].style.fg, None);
        assert_eq!(ascii_lines[3].spans[1].content, "[x]");
        assert_eq!(ascii_lines[3].spans[1].style.fg, Some(palette.success));
        assert_eq!(ascii_lines[3].spans[2].content, " First done");
        assert_eq!(ascii_lines[3].spans[2].style.fg, Some(palette.muted));
        assert_eq!(ascii_lines[4].style.fg, Some(palette.accent));
        assert_eq!(ascii_lines[5].style.fg, Some(Color::DarkGray));
        assert_eq!(ascii_lines[5].style, tui_unexecuted_step_style());
        assert_eq!(ascii_lines[5].spans[0].content, "  [ ] Third pending");
        let nerd: Vec<String> = progress
            .details(IconMode::Nerd, palette)
            .iter()
            .map(|line| line.to_string())
            .collect();
        assert!(
            (0..4).any(|frame| {
                nerd[4]
                    == format!(
                        "  {} Second active",
                        tui_running_status_icon(IconMode::Nerd, frame)
                    )
            }),
            "nerd active line {:?}",
            nerd[4]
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
                &mut ProgressScroll::default(),
            );
            let rect = rect.expect("wrapped popup");
            let mut cells = 0;
            for y in rect.y + 2..rect.bottom() - 1 {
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
            &mut ProgressScroll::default(),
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
                    lines[3].spans[1].style.fg,
                    Some(palette.success),
                    "completed marker {palette:?} {icons:?}"
                );
                assert_eq!(
                    lines[3].spans[2].style.fg,
                    Some(palette.muted),
                    "completed text {palette:?} {icons:?}"
                );
                // Active remains accent-colored.
                assert_eq!(
                    lines[4].style.fg,
                    Some(palette.accent),
                    "active row {palette:?} {icons:?}"
                );
                // Pending rows are always DarkGray, regardless of theme.
                for index in [5, 6] {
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
        let mut scroll = ProgressScroll::default();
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

        let mut scroll = ProgressScroll::default();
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
        let mut scroll = ProgressScroll::default();
        let (rect, buffer) = anchored_render(
            &wide,
            Rect::new(0, 0, 80, 24),
            Rect::new(30, 2, 10, 1),
            IconMode::Unicode,
            &mut scroll,
        );
        assert_eq!(rect, Some(Rect::new(21, 5, 28, 4)));
        assert!(
            buffer_text(&buffer).contains("界"),
            "{}",
            buffer_text(&buffer)
        );

        let long = Progress {
            entries: vec![entry(&"x".repeat(100), Status::Pending)],
            ..Default::default()
        };
        let mut scroll = ProgressScroll::default();
        let (rect, buffer) = anchored_render(
            &long,
            Rect::new(0, 0, 120, 24),
            Rect::new(50, 2, 10, 1),
            IconMode::Unicode,
            &mut scroll,
        );
        // The longest line (104 cells) plus padding grows past the old
        // 76-column cap to fit exactly: 108 = 90% of the 120-wide terminal.
        assert_eq!(rect.map(|r| (r.width, r.height)), Some((108, 4)));
        assert!(buffer_text(&buffer).contains(&"x".repeat(100)));

        // Growth stops at 90% of the terminal width.
        let huge = Progress {
            entries: vec![entry(&"x".repeat(300), Status::Pending)],
            ..Default::default()
        };
        let mut scroll = ProgressScroll::default();
        let (rect, _) = anchored_render(
            &huge,
            Rect::new(0, 0, 200, 24),
            Rect::new(90, 2, 10, 1),
            IconMode::Unicode,
            &mut scroll,
        );
        assert_eq!(rect.map(|r| r.width), Some(180));

        let mut scroll = ProgressScroll::default();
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
            let mut scroll = ProgressScroll::default();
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
                Rect::new(42, 0, 36, 8),
            ),
            // The wider left side wins.
            (
                Rect::new(0, 0, 80, 8),
                Rect::new(55, 3, 10, 2),
                Rect::new(17, 0, 36, 8),
            ),
            // Tied horizontal space prefers the right side.
            (
                Rect::new(0, 0, 80, 8),
                Rect::new(35, 3, 10, 2),
                Rect::new(47, 0, 33, 8),
            ),
        ];
        for (terminal, anchor, expected) in cases {
            let mut scroll = ProgressScroll::default();
            let (rect, _) =
                anchored_render(&progress, terminal, anchor, IconMode::Unicode, &mut scroll);
            assert_eq!(rect, Some(expected), "anchor {anchor:?}");
        }

        // With no usable side, placement falls back to centered without a
        // connector arrow; enlarging the terminal returns to anchored
        // placement on the next frame.
        let mut scroll = ProgressScroll::default();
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
        assert_eq!(rect, Some(Rect::new(17, 5, 36, 14)));
    }

    #[test]
    fn agent_progress_anchored_invalid_and_tiny_geometry() {
        for terminal in [
            Rect::new(0, 0, 4, 24),
            Rect::new(0, 0, 80, 2),
            Rect::new(0, 0, 0, 0),
            Rect::new(3, 3, 4, 3),
        ] {
            let mut scroll = ProgressScroll {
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

        let mut scroll = ProgressScroll {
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
            let mut scroll = ProgressScroll::default();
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
        let mut scroll = ProgressScroll::default();
        let (rect, _) = anchored_render(
            &simple_progress(),
            Rect::new(0, 0, 80, 24),
            Rect::new(76, 2, 10, 1),
            IconMode::Unicode,
            &mut scroll,
        );
        assert_eq!(rect, Some(Rect::new(56, 5, 24, 3)));

        let mut scroll = ProgressScroll::default();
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
        let mut scroll = ProgressScroll::default();
        let render = |scroll: &mut ProgressScroll| {
            anchored_render(&progress, terminal, anchor, IconMode::Unicode, scroll)
        };

        let (rect, buffer) = render(&mut scroll);
        let rect = rect.expect("popup");
        assert!(
            buffer_row_text(&buffer, rect, rect.y + 1).contains("Checklist   0/30"),
            "{}",
            buffer_text(&buffer)
        );
        assert_eq!(scroll.offset, 0);

        scroll.scroll_key(KeyCode::Down);
        let (rect, buffer) = render(&mut scroll);
        let rect = rect.unwrap();
        assert_eq!(scroll.offset, 1);
        assert!(buffer_row_text(&buffer, rect, rect.y + 1).contains("Item 00"));

        scroll.scroll_key(KeyCode::PageDown);
        let (rect, buffer) = render(&mut scroll);
        let rect = rect.unwrap();
        assert_eq!(scroll.offset, 11);
        assert!(buffer_row_text(&buffer, rect, rect.y + 1).contains("Item 10"));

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
        let (_, buffer) = render(&mut scroll);
        assert_eq!(scroll.offset, 25);
        let text = buffer_text(&buffer);
        assert!(text.contains("Item 29"), "{text}");
        assert!(!text.contains("Item 00"), "{text}");

        scroll.scroll_key(KeyCode::Down);
        let (_, _) = render(&mut scroll);
        assert_eq!(scroll.offset, 25, "scrolling past the end stays safe");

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
        let mut scroll = ProgressScroll {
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
        assert!(buffer_row_text(&buffer, rect, rect.y + 1).contains("Item 10"));
        let (rect, buffer) = anchored_render(
            &long,
            Rect::new(0, 0, 40, 14),
            Rect::new(15, 1, 10, 1),
            IconMode::Unicode,
            &mut scroll,
        );
        let rect = rect.expect("narrow popup");
        assert!(
            buffer_row_text(&buffer, rect, rect.y + 1).contains("Item 10"),
            "{}",
            buffer_text(&buffer)
        );
    }

    #[test]
    fn agent_progress_anchored_live_updates_and_isolation() {
        let mut progress = sample_progress();
        let terminal = Rect::new(0, 0, 80, 24);
        let anchor = Rect::new(30, 2, 10, 1);
        let mut scroll = ProgressScroll::default();
        let (_, buffer) =
            anchored_render(&progress, terminal, anchor, IconMode::Unicode, &mut scroll);
        let text = buffer_text(&buffer);
        assert!(text.contains("Checklist   1/4"), "{text}");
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
        let (_, buffer) =
            anchored_render(&progress, terminal, anchor, IconMode::Unicode, &mut scroll);
        let text = buffer_text(&buffer);
        assert!(!text.contains("100,000"), "{text}");
        assert!(!text.contains("Context window"), "{text}");
        assert!(text.contains("Checklist   2/2"), "{text}");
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
        let (_, buffer) =
            anchored_render(&progress, terminal, anchor, IconMode::Unicode, &mut scroll);
        assert!(buffer_text(&buffer).contains("No progress reported"));
        assert_eq!(scroll.offset, 0);

        // Independent scroll states keep separate offsets and row histories
        // when their renders interleave.
        let numbered = numbered_progress(30);
        let small = Rect::new(0, 0, 40, 12);
        let small_anchor = Rect::new(15, 1, 10, 1);
        let mut first = ProgressScroll::default();
        let mut second = ProgressScroll::default();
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
        assert!(buffer_row_text(&buffer, rect, rect.y + 1).contains("Item 09"));
        assert_eq!(second.offset, 0);
    }

    #[test]
    fn agent_progress_anchored_disk_free_repaint() {
        let mut progress = numbered_progress(30);
        let mut scroll = ProgressScroll::default();
        crate::tui::projections::reset_projection_load_counts();
        let texts = {
            let _guard = crate::tui::guarded_fs::forbid_io();
            let (_, cold) = anchored_render(
                &progress,
                Rect::new(0, 0, 40, 12),
                Rect::new(15, 1, 10, 1),
                IconMode::Unicode,
                &mut scroll,
            );
            scroll.scroll_key(KeyCode::PageDown);
            let (_, warm) = anchored_render(
                &progress,
                Rect::new(0, 0, 40, 12),
                Rect::new(15, 1, 10, 1),
                IconMode::Unicode,
                &mut scroll,
            );
            let (_, resized) = anchored_render(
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
            let (_, live) = anchored_render(
                &progress,
                Rect::new(0, 0, 40, 12),
                Rect::new(15, 1, 10, 1),
                IconMode::Unicode,
                &mut scroll,
            );
            let (_, fallback) = anchored_render(
                &progress,
                Rect::new(0, 0, 20, 8),
                Rect::new(6, 3, 8, 2),
                IconMode::Unicode,
                &mut scroll,
            );
            [
                buffer_text(&cold),
                buffer_text(&warm),
                buffer_text(&resized),
                buffer_text(&live),
                buffer_text(&fallback),
            ]
        };
        assert_eq!(crate::tui::projections::projection_load_count(), 0);
        assert_eq!(crate::tui::projections::dashboard_audit_load_count(), 0);
        assert!(texts[0].contains("Item 00"), "{}", texts[0]);
        assert!(texts[1].contains("Item 10"), "{}", texts[1]);
        assert!(texts[2].contains("Item 10"), "{}", texts[2]);
        assert!(texts[3].contains("Item 00"), "{}", texts[3]);
        assert!(!texts[3].contains("42,000"), "{}", texts[3]);
        assert!(!texts[3].contains("Context window"), "{}", texts[3]);
        assert!(texts[4].contains("Agent Progress"), "{}", texts[4]);
    }
}
