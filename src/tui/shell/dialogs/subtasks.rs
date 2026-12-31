use super::*;
use std::fmt::Write;
use std::sync::Arc;

pub(super) fn escape(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        if c.is_control()
            || c.is_whitespace()
            || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
        {
            out.push(' ')
        } else {
            if c.is_ascii_punctuation() && !matches!(c, '.' | ',' | '-' | '?' | ';') {
                out.push('\\')
            }
            out.push(c)
        }
    }
    out
}

pub(super) fn document(tasks: &[crate::artifacts::Outcome]) -> String {
    let numbers = tasks
        .iter()
        .enumerate()
        .map(|(i, t)| (t.id.as_str(), i + 1))
        .collect::<std::collections::HashMap<_, _>>();
    let mut graph = String::from("```mermaid\nflowchart TD\n");
    let mut details = String::new();
    for (i, t) in tasks.iter().enumerate() {
        let n = i + 1;
        let label: String = t
            .title
            .chars()
            .take(32)
            .map(|c| if c.is_alphanumeric() { c } else { ' ' })
            .collect();
        writeln!(graph, "  N{n}[\"{n}. {label}\"]").unwrap();
        writeln!(details, "\n## {n}. {}\n", escape(&t.title)).unwrap();
        writeln!(
            details,
            "**Complexity** {}\n",
            t.complexity.range_label(false)
        )
        .unwrap();
        writeln!(details, "**Scope** {}\n", escape(&t.scope)).unwrap();
        writeln!(details, "**Verification** {}\n", escape(&t.verification)).unwrap();
        details.push_str("**Prerequisites**\n\n");
        if t.depends_on.is_empty() {
            details.push_str("Independent.\n")
        }
        for dep in &t.depends_on {
            let from = numbers[dep.id.as_str()];
            writeln!(graph, "  N{from} --> N{n}").unwrap();
            writeln!(details, "- #{from} - {}", escape(&dep.reason)).unwrap();
        }
    }
    format!("{graph}```\n{}", details.trim_end())
}

#[derive(Debug, Clone)]
pub(in crate::tui) struct SubtasksDialog {
    pub(super) target: DialogBodySelectionTarget,
    source: Arc<str>,
    split: Option<Arc<plan::SplitIdentity>>,
    key: Option<(MarkdownPreviewCacheKey, u16)>,
    #[cfg(test)]
    pub(in crate::tui) layouts: usize,
    pub(super) body: Option<SelectableDialogBody>,
    pub(super) area: Rect,
    run: Option<Rect>,
    close: Rect,
    pub(super) scroll: usize,
    reading: DialogReading,
    parent_selection: Option<DialogBodySelectionState>,
}

impl TuiApp {
    fn subtask_owner(&self) -> Option<(DialogBodySelectionTarget, Arc<str>)> {
        let (target, seq, doc) = match self.current_visible_modal_dialog()? {
            VisibleModalDialog::CompletionResult => {
                let d = self.pending_completion_result_dialog()?;
                let CompletionResult::Plan(p) = &d.result else {
                    return None;
                };
                (
                    completion_result_body_selection_target(d),
                    d.execution?,
                    p.suggestions.as_ref()?.1.clone(),
                )
            }
            VisibleModalDialog::ProtectedUserQuestion | VisibleModalDialog::UserQuestion => {
                let q = self.pending_user_question_dialog()?;
                let CheckpointBody::Plan {
                    execution: Some(seq),
                    document: Some(p),
                } = q.checkpoint_body.as_ref()?
                else {
                    return None;
                };
                (
                    approval_body_selection_target(&q),
                    *seq,
                    p.suggestions.as_ref()?.1.clone(),
                )
            }
            _ => return None,
        };
        Some((
            DialogBodySelectionTarget::Subtasks(Box::new(target), seq),
            doc,
        ))
    }

    pub(super) fn open_subtasks(&mut self) -> bool {
        let Some((target, source)) = self.subtask_owner() else {
            return false;
        };
        self.cancel_plan_press();
        self.mouse = Default::default();
        self.finish_dialog_body_selection_drag();
        self.subtasks = Some(SubtasksDialog {
            target,
            split: self
                .user_question_state
                .as_ref()
                .and_then(|s| s.plan_reading.displayed_split.clone()),
            source,
            body: None,
            key: None,
            #[cfg(test)]
            layouts: 0,
            scroll: 0,
            area: Rect::default(),
            run: None,
            close: Rect::default(),
            reading: Default::default(),
            parent_selection: self.dialog_body_selection.take(),
        });
        true
    }

    // An event sent to the last painted child must never reach a new checkpoint,
    // even when the projection changed before the next repaint.
    pub(in crate::tui) fn route_subtasks_input(&mut self, handle: impl FnOnce(&mut Self)) -> bool {
        if self.subtasks.is_none() {
            return false;
        }
        if self.check_subtasks() {
            handle(self);
        }
        true
    }

    pub(in crate::tui) fn check_subtasks(&mut self) -> bool {
        let Some(d) = &self.subtasks else {
            return false;
        };
        if d.split.as_ref().is_none_or(|id| {
            self.pending_user_question_dialog()
                .is_some_and(|q| q.plan().and_then(|p| p.split.as_ref()) == Some(id))
        }) && self
            .subtask_owner()
            .is_some_and(|(t, s)| t == d.target && (Arc::ptr_eq(&s, &d.source) || s == d.source))
        {
            return true;
        }
        self.subtasks = None;
        self.cancel_plan_press();
        self.mouse = Default::default();
        self.dialog_body_selection = None;
        false
    }

    fn close_subtasks(&mut self) {
        self.cancel_plan_press();
        self.mouse = Default::default();
        self.dialog_body_selection = self.subtasks.take().and_then(|d| d.parent_selection);
    }

    pub(in crate::tui) fn render_subtasks(&mut self, frame: &mut Frame<'_>, root: Rect) {
        let count = self
            .pending_user_question_dialog()
            .and_then(|q| {
                let p = q.plan()?;
                p.split.as_ref()?;
                Some(p.suggestions.as_ref()?.0)
            })
            .filter(|_| {
                self.subtasks.as_ref().is_some_and(|d| d.split.is_some())
                    && self.owns_workspace()
                    && self.plan_approval_feedback.is_none()
            });
        let d = self.subtasks.as_mut().unwrap();
        let popup = inset_rect(
            root,
            if root.width > 80 { 4 } else { 0 },
            u16::from(root.height > 15),
        );
        let area = inner_panel_rect(popup);
        d.area = area;
        let width = area.width.max(1);
        let options = MarkdownPreviewOptions {
            max_width: Some(width.saturating_sub(2).max(1) as usize),
            ascii: self.icon_mode == IconMode::Ascii,
            ..Default::default()
        };
        let key = (
            markdown_preview_cache_key(std::slice::from_ref(&d.source), self.palette, options),
            area.height,
        );
        if d.key.as_ref() != Some(&key) {
            #[cfg(test)]
            {
                d.layouts += 1;
            }
            let preview = subtask_preview(&d.source, self.palette, options, area.height as usize);
            let mut body = SelectableDialogBody::from_markdown_preview(preview, width.into());
            body.preserve_markdown_on_select_all();
            if let Some(old) = d.body.take() {
                // A height or palette change can also hide the diagram and move every detail.
                if d.reading.width == Some(width) {
                    d.reading.width = Some(0)
                }
                reflow_reading(
                    &mut d.reading,
                    width,
                    &body,
                    None,
                    |_| old,
                    &mut d.scroll,
                    self.dialog_body_selection.as_mut(),
                );
            } else {
                d.reading.width = Some(width)
            }
            d.body = Some(body);
            d.key = Some(key);
        }
        let body = d.body.as_ref().unwrap();
        d.scroll = d.scroll.min(body.max_scroll(area.height));
        d.reading.rendered = d.scroll;
        if let Some(selection) = &mut self.dialog_body_selection {
            selection.scroll = d.scroll;
            selection.row_count = body.row_count();
            selection.body_area = area;
        }
        let close = if width >= 20 { "[ Close ]" } else { "[Esc]" };
        d.close = Rect::new(
            area.right().saturating_sub(close.len() as u16),
            popup.y,
            close.len() as u16,
            1,
        );
        let mut block = Block::default()
            .borders(Borders::ALL)
            .border_style(self.palette.border_style())
            .title_top(Line::from(close).right_aligned());
        d.run = None;
        if let Some(count) = count
            && width >= 24
        {
            let label = if width >= 34 {
                format!("[X] Run {count} subtasks")
            } else {
                "Run subtasks".into()
            };
            d.run = Some(Rect::new(area.x, popup.y, label.len() as u16, 1));
            block = block.title(label);
        } else if width >= 20 {
            block = block.title(" Subtasks ")
        }
        if body.max_scroll(area.height) > 0 {
            block = block.title_bottom(format!(
                " {}-{}/{} ",
                d.scroll + 1,
                (d.scroll + area.height as usize).min(body.row_count()),
                body.row_count()
            ))
        }
        clear_surface(frame, popup, self.palette);
        frame.render_widget(block, popup);
        render_selectable_body(
            frame,
            area,
            body,
            d.scroll,
            self.dialog_body_selection.as_ref(),
            self.palette,
        );
    }

    fn scroll_subtasks(&mut self, delta: isize) {
        let d = self.subtasks.as_mut().unwrap();
        if let Some(body) = &d.body {
            d.scroll = d
                .scroll
                .saturating_add_signed(delta)
                .min(body.max_scroll(d.area.height));
            d.reading.desired = d.scroll;
            d.reading.column = 0;
        }
    }
    pub(in crate::tui) fn subtasks_key(&mut self, key: KeyEvent) {
        let page = self.subtasks.as_ref().unwrap().area.height as isize;
        match key.code {
            KeyCode::Char('x' | 'X')
                if key.kind == KeyEventKind::Press
                    && (key.modifiers - KeyModifiers::SHIFT).is_empty() =>
            {
                self.submit_split();
            }
            KeyCode::Esc => self.close_subtasks(),
            KeyCode::Up | KeyCode::Left => self.scroll_subtasks(-1),
            KeyCode::Down | KeyCode::Right => self.scroll_subtasks(1),
            KeyCode::PageUp => self.scroll_subtasks(-page),
            KeyCode::PageDown => self.scroll_subtasks(page),
            KeyCode::Home => self.scroll_subtasks(isize::MIN),
            KeyCode::End => self.scroll_subtasks(isize::MAX),
            _ => {
                self.handle_dialog_body_selection_key(key);
            }
        }
    }
    pub(in crate::tui) fn subtasks_mouse(&mut self, m: MouseEvent) {
        let d = self.subtasks.as_ref().unwrap();
        match m.kind {
            MouseEventKind::Down(MouseButton::Left)
                if d.run.is_some_and(|r| point_in_rect(m.column, m.row, r)) =>
            {
                self.submit_split();
            }
            MouseEventKind::Down(MouseButton::Left) if point_in_rect(m.column, m.row, d.close) => {
                self.close_subtasks()
            }
            MouseEventKind::Down(MouseButton::Left) => {
                self.handle_dialog_body_selection_mouse_down(m.column, m.row);
                self.mouse.file_press = None;
            }
            MouseEventKind::Down(MouseButton::Right) if point_in_rect(m.column, m.row, d.area) => {
                self.copy_active_dialog_body_selection()
            }
            MouseEventKind::Drag(MouseButton::Left) => {
                self.handle_dialog_body_selection_mouse_drag(m.column, m.row);
            }
            MouseEventKind::Up(_) => self.finish_dialog_body_selection_drag(),
            MouseEventKind::ScrollDown => self.scroll_subtasks(3),
            MouseEventKind::ScrollUp => self.scroll_subtasks(-3),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn subtask_labels_cannot_add_statements_or_links() {
        let title = "界\n\"] --> N99\n```\u{1b}[link](https://example.org)";
        let item = crate::artifacts::Outcome {
            id: "untrusted".into(),
            title: title.into(),
            scope: title.into(),
            verification: "check".into(),
            complexity: crate::artifacts::Difficulty::Low,
            depends_on: vec![],
        };
        let source = document(&[item]);
        let (graph, details) = source.split_once("\n```\n").unwrap();
        assert_eq!(graph.lines().count(), 3);
        assert!(!graph.contains("-->"));
        assert!(details.contains("Independent.") && details.contains('界'));
        assert!(
            !details.contains("[link](") && !details.contains("```") && !details.contains('\u{1b}')
        );
    }
}
