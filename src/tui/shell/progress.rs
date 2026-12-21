use super::*;
use crate::agent_progress::{Context, Progress, Status};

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
        if let Some(note) = &self.notice {
            return Line::styled(note.clone(), base);
        }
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
        if let Some(ctx) = self.context {
            let mut text = format!("Context window   {}", grouped(ctx.used));
            if let (Some(cap), Some(percent)) = (ctx.capacity, ctx.percent()) {
                text.push_str(&format!(" / {} tokens ({percent}%)", grouped(cap)));
            } else {
                text.push_str(" tokens");
            }
            lines.push(Line::styled(
                text,
                ctx.style(Style::default().fg(palette.text), palette),
            ));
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
                let (symbol, ascii, color) = match entry.status {
                    Status::Completed => ("✓", "[x]", palette.muted),
                    Status::Active => ("›", ">", palette.accent),
                    Status::Pending => ("○", "[ ]", palette.text),
                };
                let icon = if icons == IconMode::Ascii {
                    ascii
                } else {
                    symbol
                };
                lines.push(Line::styled(
                    format!("  {icon} {}", entry.text),
                    Style::default().fg(color),
                ));
            }
        }
        if !self.agents.is_empty() {
            lines.push(Line::styled(
                "Subagents",
                Style::default().fg(palette.accent),
            ));
            for (index, a) in self.agents.iter().enumerate() {
                lines.push(Line::from(format!(
                    "  #{} {} {}  {}",
                    index + 1,
                    a.name,
                    a.role,
                    a.status
                )));
            }
        }
        lines
    }
}

fn grouped(n: u64) -> String {
    let digits = n.to_string();
    let mut result = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            result.push(',');
        }
        result.push(c);
    }
    result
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

    fn compacting(&self, id: u64) -> bool {
        matches!(
            self.tab_by_id(id).map(|tab| &tab.kind),
            Some(MainTabKind::CodexSession(tab))
                if tab.active_options.as_ref().is_some_and(|options| options.compact)
        )
    }

    pub(in crate::tui) fn progress_content_area(&self, mut area: Rect, id: u64) -> Rect {
        if area.height >= 2
            && area.width > 0
            && let Some(progress) = self.tab_progress(id)
            && (self.compacting(id)
                || progress.notice.is_some()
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
                if self.compacting(id) {
                    Line::from("Compacting\u{2026}")
                } else {
                    progress.summary(
                        self.palette,
                        self.show_progress_context(id),
                        row.width.into(),
                    )
                },
                row,
            );
            if self.agent_progress_progress(id).is_some() {
                self.layout.progress_hits.push((row, id));
            }
        }
        content
    }

    pub(super) fn progress_key(&mut self, key: KeyCode) {
        let Some((_, scroll)) = &mut self.progress_dialog else {
            return;
        };
        match key {
            KeyCode::Esc => self.progress_dialog = None,
            KeyCode::Up => *scroll = scroll.saturating_sub(1),
            KeyCode::Down => *scroll = scroll.saturating_add(1),
            KeyCode::PageUp => *scroll = scroll.saturating_sub(10),
            KeyCode::PageDown => *scroll = scroll.saturating_add(10),
            KeyCode::Home => *scroll = 0,
            KeyCode::End => *scroll = usize::MAX,
            _ => {}
        }
    }

    pub(super) fn render_progress_dialog(&mut self, frame: &mut Frame<'_>, root: Rect) {
        let Some((id, offset)) = self.progress_dialog else {
            return;
        };
        let Some(progress) = self.agent_progress_progress(id) else {
            self.progress_dialog = None;
            return;
        };
        let mut details = progress.details(self.icon_mode, self.palette);
        if details.is_empty() {
            details.push(Line::from("No progress reported"));
        }
        let (area, (lines, starts)) = fit_reading(root, 76, 0, None, |w| {
            let mut starts = Vec::new();
            let model = details
                .iter()
                .enumerate()
                .flat_map(|(i, line)| {
                    ReadingRows::wrap(line, w.saturating_sub(2).max(1), i, &mut starts)
                })
                .collect::<Vec<_>>();
            Reading {
                rows: model.len(),
                chrome: 2,
                baseline: 22,
                title: 14,
                model: (model, starts),
                progress: |(_, starts), n| starts[n],
            }
        });
        let block = panel_block("Agent Progress", self.palette);
        let inner = block.inner(area);
        let mut offset = offset;
        self.progress_rows.refit(starts, &mut offset);
        let offset = offset.min(lines.len().saturating_sub(inner.height as usize));
        self.progress_dialog = Some((id, offset));
        self.set_cursor_target(None);
        frame.render_widget(Clear, area);
        frame.render_widget(block, area);
        frame.render_widget(Paragraph::new(lines[offset..].to_vec()), inner);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
