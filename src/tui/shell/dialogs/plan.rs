use super::*;
use crate::artifacts::{Difficulty, PlanClassification, StepExecutionRecord};
use crate::tui::dashboard::difficulty_style;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui) struct PlanDocument {
    markdown: String,
    pub(in crate::tui) expected: Option<String>,
    forecast: String,
    unavailable: Option<String>,
    classification: Option<(Difficulty, String)>,
}

impl UserQuestionDialog {
    pub(super) fn plan(&self) -> Option<&PlanDocument> {
        match self.checkpoint_body.as_ref()? {
            CheckpointBody::Plan { document, .. } => document.as_ref(),
            _ => None,
        }
    }
}

impl CheckpointBody {
    pub(super) fn plan_approval(run: &RecentTask, step: &str) -> Self {
        let path = checkpoint_artifact_path(run, step);
        // A stopped checkpoint can still own a classified plan. Match the
        // artifact and attempt directly, independently of the card's status.
        let execution = run.metadata.latest_step_execution(step).filter(|e| {
            run.metadata
                .step(step)
                .is_some_and(|s| s.attempts == e.attempt)
                && run.task_dir.join(&e.execution_dir).join("plan.md") == path
        });
        Self::Plan {
            execution: execution.map(|e| e.sequence),
            document: fs::read_to_string(path)
                .ok()
                .map(|markdown| PlanDocument::new(markdown, execution, &run.metadata)),
        }
    }
}

impl PlanDocument {
    pub(super) fn new(
        markdown: String,
        execution: Option<&StepExecutionRecord>,
        meta: &crate::artifacts::TaskMetadata,
    ) -> Self {
        let classification = execution.and_then(|e| match &e.difficulty {
            Some(PlanClassification::Classified { difficulty, reason })
                if e.step_id == "plan" && !reason.trim().is_empty() =>
            {
                Some((*difficulty, reason.clone()))
            }
            _ => None,
        });
        let unavailable = execution.and_then(|e| match &e.difficulty {
            Some(PlanClassification::Skipped { warning }) => Some(warning.clone()),
            _ => None,
        });
        Self {
            expected: None,
            forecast: execution.map_or_else(String::new, |e| model_execution::forecast(meta, e)),
            unavailable,
            markdown,
            classification,
        }
    }

    pub(super) fn body(
        &self,
        reading: &PlanReading,
        width: u16,
        palette: ThemePalette,
        icons: IconMode,
    ) -> SelectableDialogBody {
        let reason = self
            .classification
            .as_ref()
            .map(|(_, reason)| reason)
            .or(self.unavailable.as_ref());
        let mut expanded;
        let source = if reading.expanded()
            && let Some(reason) = reason
        {
            expanded = String::from("## Why this rating?\n\n");
            for line in reason.trim().lines() {
                expanded.push_str("> ");
                expanded.push_str(line);
                expanded.push('\n');
            }
            expanded.push('\n');
            if !self.forecast.is_empty() {
                expanded.push_str(model_execution::ascii(&self.forecast, icons).trim_start());
                expanded.push_str("\n\n");
            }
            expanded.push_str(&self.markdown);
            &expanded
        } else {
            &self.markdown
        };
        let combined;
        let source = if reading.current.inline_forecast
            && let Some(expected) = &self.expected
        {
            combined = format!(
                "{}\n\n{source}",
                model_execution::ascii(expected, icons).replace('\n', "\n\n")
            );
            &combined
        } else {
            source
        };
        let mut body = completion_markdown_body(source, width, palette, icons);
        if reading.expanded() {
            // Keep the blank line that ends the quote even if the preview
            // represents it as generated whitespace without a source span.
            body.preserve_markdown_on_select_all();
        }
        body
    }

    pub(super) fn title(
        &self,
        border: Block<'static>,
        mut left: Line<'static>,
        popup: Rect,
        reading: &mut PlanReading,
        palette: ThemePalette,
        icons: IconMode,
    ) -> Block<'static> {
        reading.button = None;
        let Some((rating, _)) = self.classification else {
            if self.unavailable.is_some() {
                let available =
                    usize::from(popup.width.saturating_sub(3)).saturating_sub(left.width());
                if let Some(name) = ["Difficulty unavailable", "Unavailable", "?"]
                    .into_iter()
                    .find(|n| n.len() <= available)
                {
                    let width = name.len() as u16;
                    reading.button = Some(Rect::new(popup.right() - 1 - width, popup.y, width, 1));
                    return border.title(left).title_top(
                        Line::from(Span::styled(name, palette.text_style())).right_aligned(),
                    );
                }
            }
            return border.title(left);
        };
        let inner = usize::from(popup.width.saturating_sub(2));
        let expanded = reading.expanded();
        let arrow = match (icons == IconMode::Ascii, expanded) {
            (true, false) => ">",
            (true, true) => "v",
            (false, false) => "▸",
            (false, true) => "▾",
        };
        let name = format!("{rating:?}");
        let available = inner.saturating_sub(left.width() + 1);
        let prefix = "Difficulty: ";
        let (label, show_rating) = if available >= 2 + prefix.len() + name.len() {
            (format!("{arrow} {prefix}"), true)
        } else if !expanded && available >= prefix.len() + name.len() {
            (prefix.to_owned(), true)
        } else if expanded && available >= 2 + name.len() {
            (format!("{arrow} "), true)
        } else if !expanded && available >= name.len() {
            (String::new(), true)
        } else if expanded && inner > 0 {
            // Plan titles have a single name span and an optional counter.
            // Reserve the last cell for collapse even at tiny widths.
            let limit = inner.saturating_sub(2);
            if left.width() > limit {
                if let Some(counter) = left.spans.get_mut(1)
                    && let Some((start, _)) = counter.content.split_once('-')
                {
                    counter.content = start.to_owned().into();
                }
                if left.width() > limit {
                    left.spans.truncate(1);
                    left.spans[0].content = left.spans[0]
                        .content
                        .chars()
                        .take(limit)
                        .collect::<String>()
                        .into();
                }
            }
            (arrow.to_owned(), false)
        } else {
            return border.title(left);
        };
        let mut right = Line::from(Span::styled(label, palette.text_style()));
        if show_rating {
            right
                .spans
                .push(Span::styled(name, difficulty_style(rating, palette)));
        }
        let width = right.width() as u16;
        reading.button = Some(Rect::new(popup.right() - 1 - width, popup.y, width, 1));
        border.title(left).title_top(right.right_aligned())
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(in crate::tui) struct PlanReading {
    pub(super) execution: Option<u32>,
    pub(super) current: DialogReading,
    saved: Option<DialogReading>,
    pub(super) button: Option<Rect>,
}

impl PlanReading {
    pub(super) fn reflow_forecast(
        &mut self,
        plan: &PlanDocument,
        inline: bool,
        palette: ThemePalette,
        icons: IconMode,
        scroll: &mut usize,
        selection: Option<&mut DialogBodySelectionState>,
    ) {
        let previous = *self;
        self.current.inline_forecast = inline;
        let Some(width) = previous.current.width else {
            return;
        };
        if previous.current.inline_forecast == inline {
            return;
        }
        // Shift positions at the old width first. Normal reflow can then map
        // between two bodies with identical Markdown source lines.
        let before = plan.body(&previous, width, palette, icons).row_count();
        let after = plan.body(self, width, palette, icons).row_count();
        let shift = |row: usize| row.saturating_add(after).saturating_sub(before);
        if *scroll != self.current.rendered {
            self.current.desired = *scroll;
            self.current.column = 0;
        }
        self.current.desired = shift(self.current.desired);
        *scroll = self.current.desired;
        self.current.rendered = *scroll;
        if let Some(selection) = selection {
            selection.anchor.row = shift(selection.anchor.row);
            selection.focus.row = shift(selection.focus.row);
        }
    }

    fn expanded(&self) -> bool {
        self.saved.is_some()
    }

    fn toggle(&mut self, x: u16, y: u16, scroll: &mut usize) -> bool {
        if !self.button.is_some_and(|area| point_in_rect(x, y, area)) {
            return false;
        }
        if let Some(saved) = self.saved.take() {
            self.current = saved;
            *scroll = saved.rendered;
        } else {
            if *scroll != self.current.rendered {
                self.current.desired = *scroll;
                self.current.rendered = *scroll;
                self.current.column = 0;
            }
            self.saved = Some(std::mem::take(&mut self.current));
            *scroll = 0;
        }
        true
    }
}

impl TuiApp {
    pub(in crate::tui) fn toggle_approval_difficulty(&mut self, x: u16, y: u16) -> bool {
        let Some(state) = self.user_question_state.as_mut() else {
            return false;
        };
        let draft = &mut state.draft;
        if draft
            .plan_reading
            .toggle(x, y, &mut draft.approval_body_scroll)
        {
            self.clear_dialog_body_selection();
            return true;
        }
        false
    }

    pub(in crate::tui) fn toggle_preview_difficulty(&mut self, x: u16, y: u16) -> bool {
        if let Some(dialog) = self.pending_completion_result_dialog_mut()
            && dialog.plan_reading.toggle(x, y, &mut dialog.body_scroll)
        {
            self.clear_dialog_body_selection();
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plan_difficulty_narrow_titles_keep_a_collapse_target() {
        let plan = PlanDocument {
            expected: None,
            unavailable: None,
            forecast: String::new(),
            markdown: "# Plan".into(),
            classification: Some((Difficulty::High, "reason".into())),
        };
        for (width, expanded, expected) in [
            (25, false, "▸ Difficulty: High"),
            (24, false, "Difficulty: High"),
            (22, false, "High"),
            (10, false, ""),
            (19, true, "▾ High"),
            (14, true, "▾"),
            (10, true, "▾"),
            (3, true, "▾"),
        ] {
            let area = Rect::new(2, 3, width, 4);
            let mut reading = PlanReading {
                saved: expanded.then(DialogReading::default),
                ..Default::default()
            };
            let mut left = Line::from("Plan");
            if expanded {
                left.spans.push(Span::raw(" 1-3/8"));
            }
            let block = plan.title(
                Block::default().borders(Borders::ALL),
                left,
                area,
                &mut reading,
                ThemePalette::default(),
                IconMode::Unicode,
            );
            let mut buffer = Buffer::empty(area);
            ratatui::widgets::Widget::render(block, area, &mut buffer);
            let size = expected.chars().count() as u16;
            let start = area.right() - 1 - size;
            let label = (start..area.right() - 1)
                .map(|x| buffer[(x, area.y)].symbol())
                .collect::<String>();
            assert_eq!(label, expected, "width {width}");
            assert_eq!(
                reading.button,
                (size > 0).then_some(Rect::new(start, area.y, size, 1))
            );
            for x in area.x..area.right() {
                let mut test = reading;
                assert_eq!(
                    test.toggle(x, area.y, &mut 0),
                    (start..start + size).contains(&x)
                );
            }
        }
    }
}
