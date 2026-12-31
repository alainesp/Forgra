use super::*;
mod editor;
use crate::artifacts::{Difficulty, StepExecutionRecord};
use crate::tui::dashboard::difficulty_label_spans;
pub(super) use editor::{CellHit, Editor};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct SplitIdentity {
    task_id: Uuid,
    sequence: u32,
    attempt: u32,
    question: String,
    restored: bool,
    markdown_digest: String,
    assessment: crate::artifacts::Assessment,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui) struct PlanDocument {
    pub(super) run_label: String,
    pub(super) replan_eligible: bool,
    pub(super) refactor_override: Option<bool>,
    pub(super) split: Option<std::sync::Arc<SplitIdentity>>,
    pub(super) suggestions: Option<(usize, std::sync::Arc<str>)>,
    markdown: String,
    origin: Option<(u32, String)>,
    changes: Option<String>,
    forecast: model_execution::Forecast,
    unavailable: Option<String>,
    classification: Option<(Difficulty, String)>,
    score: Option<u8>,
}

fn plan_diff(original: &str, revised: &str) -> String {
    use crate::tui::diff_view::{DiffRowKind, align_diff_lines};
    let lines = |s: &str| s.lines().map(str::to_owned).collect::<Vec<_>>();
    let mut text = String::from("~~~~diff\n");
    for row in align_diff_lines(&lines(original), &lines(revised)) {
        if row.kind == DiffRowKind::Unchanged {
            if let Some(line) = row.left {
                text.push_str(&format!("  {}\n", line.text));
            }
            continue;
        }
        if let Some(line) = row.left {
            text.push_str(&format!("- {}\n", line.text));
        }
        if let Some(line) = row.right {
            text.push_str(&format!("+ {}\n", line.text));
        }
    }
    text.push_str("~~~~");
    text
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
                && run
                    .task_dir
                    .join(&e.execution_dir)
                    .join(if step == "replan" {
                        "replan.md"
                    } else {
                        "plan.md"
                    })
                    == path
        });
        Self::Plan {
            execution: execution.map(|e| e.sequence),
            document: fs::read_to_string(path).ok().map(|markdown| {
                let mut doc = PlanDocument::load(
                    step == "plan",
                    markdown,
                    if step == "replan" {
                        run.metadata.latest_step_execution("plan")
                    } else {
                        execution
                    },
                );
                doc.replan_eligible = step == "plan"
                    && execution.is_some()
                    && crate::task_runner::replan_eligible(&run.metadata).unwrap_or(false);
                doc.refactor_override = run
                    .metadata
                    .runtime_options
                    .as_ref()
                    .and_then(|o| o.refactor_override);
                if step == "plan"
                    && run.metadata.workflow_id == "plan_implement_review"
                    && run.metadata.parent_subtask.is_none()
                    && run.metadata.subtasks.is_none()
                    && run.metadata.latest_step_execution("implement").is_none()
                    && run.metadata.effective_artifact_id("plan") == "plan"
                    && doc.suggestions.as_ref().is_some_and(|s| s.0 >= 2)
                    && let Some(e) = execution
                    && let Some(crate::artifacts::PlanClassification::Scored(a)) = &e.difficulty
                {
                    let original = run.metadata.step("plan");
                    if let Some(path) = crate::artifacts::ArtifactStore::latest_plan_question(
                        &run.task_dir,
                        &e.execution_dir,
                    ) && original.is_some_and(|s| {
                        s.pending_question.as_ref() == Some(&path)
                            || (s.pending_question.is_none()
                                && s.error.as_deref() == Some("plan approval dismissed"))
                    }) {
                        doc.run_label =
                            format!("[ X Run {} subtasks ]", doc.suggestions.as_ref().unwrap().0);
                        doc.split = Some(std::sync::Arc::new(SplitIdentity {
                            task_id: run.metadata.id,
                            sequence: e.sequence,
                            attempt: e.attempt,
                            assessment: a.clone(),
                            question: path,
                            restored: original.is_some_and(|s| s.pending_question.is_none()),
                            markdown_digest: crate::hashing::sha256_hex(doc.markdown.as_bytes()),
                        }));
                    }
                }
                if step == "replan"
                    && let Some(plan) = run.metadata.latest_step_execution("plan")
                    && let Ok(original) =
                        fs::read_to_string(run.task_dir.join(&plan.execution_dir).join("plan.md"))
                {
                    doc.changes = Some(plan_diff(&original, &doc.markdown));
                    doc.origin = Some((plan.sequence, original));
                }
                let classification_disabled = run
                    .metadata
                    .runtime_options
                    .as_ref()
                    .is_some_and(|options| !options.plan_classification_enabled);
                let has_refactor = run
                    .metadata
                    .graph
                    .as_ref()
                    .is_some_and(|g| g.step("refactor").is_some());
                if doc.reason().is_none() {
                    if classification_disabled && (has_refactor || !doc.forecast.rows().is_empty())
                    {
                        doc.unavailable = Some("Plan classification disabled.".into());
                    } else if has_refactor {
                        doc.unavailable = Some("No difficulty rating required.".into());
                    }
                }
                doc
            }),
        }
    }
}

impl PlanDocument {
    pub(super) fn new(markdown: String, execution: Option<&StepExecutionRecord>) -> Self {
        Self::load(true, markdown, execution)
    }
    fn load(original: bool, markdown: String, execution: Option<&StepExecutionRecord>) -> Self {
        let assessment = execution
            .filter(|e| e.step_id == "plan")
            .and_then(|e| e.difficulty.as_ref());
        let mut classification = assessment.and_then(|a| Some((a.tier()?, a.details(false)?)));
        let unavailable = assessment
            .filter(|a| a.tier().is_none())
            .and_then(|a| a.details(false));
        let mut suggestions = None;
        if original
            && !markdown.trim().is_empty()
            && let Some((_, reason)) = &mut classification
            && let Some(crate::artifacts::PlanClassification::Scored(a)) = assessment
            && let Some(b) = a.breakdown.as_ref().filter(|b| b.valid())
        {
            use crate::artifacts::Breakdown;
            match b {
                Breakdown::Split { subtasks: tasks } => {
                    suggestions = Some((tasks.len(), subtasks::document(tasks).into()))
                }
                Breakdown::Indivisible { reason: r } => {
                    reason.push_str(&format!("\nNo split suggested. {}", subtasks::escape(r)))
                }
                Breakdown::Unavailable {} => reason.push_str("\nSubtask suggestions unavailable"),
            }
        }
        Self {
            run_label: String::new(),
            replan_eligible: false,
            refactor_override: None,
            split: None,
            suggestions,
            score: assessment.and_then(|a| a.score()),
            forecast: model_execution::Forecast::new(execution),
            unavailable,
            markdown,
            origin: None,
            changes: None,
            classification,
        }
    }

    pub(super) fn body(
        &self,
        width: u16,
        palette: ThemePalette,
        icons: IconMode,
    ) -> SelectableDialogBody {
        let mut body = completion_markdown_body(&self.markdown, width, palette, icons);
        body.preserve_markdown_on_select_all();
        body
    }

    pub(super) fn approval_body(
        &self,
        show: bool,
        width: u16,
        palette: ThemePalette,
        icons: IconMode,
    ) -> SelectableDialogBody {
        let Some(diff) = &self.changes else {
            return self.body(width, palette, icons);
        };
        let content = if show { diff } else { &self.markdown };
        let mut body = completion_markdown_body(content, width, palette, icons);
        body.preserve_markdown_on_select_all();
        body
    }

    pub(super) fn has_comparison(&self) -> bool {
        self.changes.is_some()
    }

    fn reason(&self) -> Option<&str> {
        self.classification
            .as_ref()
            .map(|(_, r)| r.as_str())
            .or(self.unavailable.as_deref())
    }

    pub(super) fn rating_body(
        &self,
        width: u16,
        palette: ThemePalette,
        icons: IconMode,
    ) -> SelectableDialogBody {
        difficulty_body(
            false,
            &model_execution::ascii(self.reason().unwrap_or_default(), icons),
            &self.forecast,
            width,
            palette,
            icons,
        )
    }

    pub(super) fn fit_rating<T>(
        &self,
        reading: &PlanReading,
        width: u16,
        area: Rect,
        theme: (ThemePalette, IconMode),
        mut layout: Reading<T>,
    ) -> Reading<T> {
        // Keep enough room to expand a rating even for a one-line plan.
        if self.reason().is_some() && area.height >= 12 {
            layout.baseline = layout.baseline.max(11);
        }
        if reading.expanded && self.reason().is_some() {
            let (body, _) = self.editable_body(
                &reading.editor,
                width.saturating_sub(4).max(1),
                theme.0,
                theme.1,
            );
            let limit = usize::from(area.height) * 9 / 10;
            let upper = (body.row_count() + 2).min(limit * 2 / 5);
            // A short plan can leave room to show more of the rating.
            layout.baseline = layout.baseline.max((upper * 5).div_ceil(2) as u16);
            layout.chrome += upper as u16;
        }
        layout
    }

    pub(super) fn split(
        &self,
        frame: &mut Frame<'_>,
        layout: (Rect, u16),
        reading: &mut PlanReading,
        selection: &mut Option<&mut DialogBodySelectionState>,
        theme: (ThemePalette, IconMode),
    ) -> Option<Rect> {
        let (popup, minimum) = layout;
        let (palette, icons) = theme;
        if let Some(h) = &reading.hit
            && h.max_scroll > 0
        {
            reading.at_end = h.max_scroll == reading.scroll;
        }
        reading.editor.hits.clear();
        reading.hit = None;
        reading.button = None;
        reading.compare_button = None;
        reading.subtask_button = None;
        let cap =
            ((u32::from(popup.height) * 2 / 5) as u16).min(popup.height.saturating_sub(minimum));
        if cap < 3 && !reading.compact && reading.focus_rating {
            selection.take();
            reading.focus_rating = false;
        }
        reading.compact = cap < 3;
        let visible = if reading.compact {
            reading.focus_rating
        } else {
            reading.expanded
        };
        if !visible || self.reason().is_none() {
            if reading.focus_rating {
                selection.take();
            }
            reading.focus_rating = false;
            return Some(popup);
        }
        let width = popup.width.saturating_sub(4).max(1);
        let (body, hits) = self.editable_body(&reading.editor, width, palette, icons);
        let height = if reading.compact {
            popup.height
        } else {
            (body.row_count() + 2).min(cap as usize) as u16
        };
        let upper = Rect { height, ..popup };
        let text_area = inset_rect(inner_panel_rect(upper), 1, 0);
        let mut selected = if reading.focus_rating {
            selection.take()
        } else {
            None
        };
        reflow_reading(
            &mut reading.rating,
            width,
            &body,
            None,
            |w| self.editable_body(&reading.editor, w, palette, icons).0,
            &mut reading.scroll,
            selected.as_deref_mut(),
        );
        let max_scroll = body.max_scroll(text_area.height);
        reading.scroll = if reading.at_end {
            max_scroll
        } else {
            reading.scroll.min(max_scroll)
        };
        let before_reveal = reading.scroll;
        reading
            .editor
            .reveal(&hits, &mut reading.scroll, text_area.height, max_scroll);
        if reading.scroll != before_reveal {
            reading.rating.desired = reading.scroll;
            reading.rating.column = 0;
        }
        reading.rating.rendered = reading.scroll;
        reading.hit = Some(DialogBodyHit {
            dialog_area: upper,
            content_area: text_area,
            text_area,
            viewport_height: text_area.height,
            scroll: reading.scroll,
            row_count: body.row_count(),
            max_scroll,
        });
        let mut border = Block::default()
            .borders(Borders::ALL)
            .border_style(reading.style(true, palette));
        if max_scroll > 0 {
            border = border.title_bottom(
                Line::styled(
                    format!(
                        " {}-{}/{} ",
                        reading.scroll + 1,
                        (reading.scroll + text_area.height as usize).min(body.row_count()),
                        body.row_count()
                    ),
                    palette.muted_style(),
                )
                .right_aligned(),
            );
        }
        let title = Line::styled("Why this rating?", palette.text_style());
        frame.render_widget(
            self.title(border, title, upper, reading, palette, icons, false),
            upper,
        );
        render_selectable_body(
            frame,
            text_area,
            &body,
            reading.scroll,
            selected.as_deref(),
            palette,
        );
        reading.editor.decorate(
            frame,
            text_area,
            reading.scroll,
            &hits,
            reading.focus_rating,
        );
        (!reading.compact).then_some(Rect {
            y: upper.bottom(),
            height: popup.height - height,
            ..popup
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn title(
        &self,
        mut border: Block<'static>,
        mut left: Line<'static>,
        popup: Rect,
        reading: &mut PlanReading,
        palette: ThemePalette,
        icons: IconMode,
        editing_feedback: bool,
    ) -> Block<'static> {
        reading.displayed_split = self.split.clone();
        reading.compare_button = None;
        if reading
            .hit
            .as_ref()
            .is_some_and(|hit| hit.dialog_area != popup)
        {
            if self.changes.is_some() {
                append_comparison_action(
                    &mut left,
                    popup,
                    &mut reading.compare_button,
                    reading.show_changes,
                    editing_feedback,
                    None,
                    palette,
                );
            }
            return border
                .border_style(reading.style(false, palette))
                .title(left);
        }
        if self.reason().is_none() {
            if self.changes.is_some() {
                append_comparison_action(
                    &mut left,
                    popup,
                    &mut reading.compare_button,
                    reading.show_changes,
                    editing_feedback,
                    None,
                    palette,
                );
            }
            return border.title(left);
        }
        let rating_panel = reading
            .hit
            .as_ref()
            .is_some_and(|hit| hit.dialog_area == popup);
        if reading.hit.is_none() {
            border = border.border_style(reading.style(false, palette));
        }
        let inner = usize::from(popup.width.saturating_sub(2));
        let expanded = reading.hit.is_some();
        let arrow = match (icons == IconMode::Ascii, expanded) {
            (true, false) => ">",
            (true, true) => "v",
            (false, false) => "▸",
            (false, true) => "▾",
        };
        let rating = self.classification.as_ref().map(|(d, _)| *d);
        let available = inner.saturating_sub(left.width() + 1);
        let name = rating.map_or_else(
            || "unavailable".to_owned(),
            |d| {
                d.compact(
                    self.score,
                    available.saturating_sub(if expanded { 2 } else { 0 }),
                    icons == IconMode::Ascii,
                )
            },
        );
        let name_width = name.chars().count();
        let prefix = if rating.is_some() {
            "Difficulty: "
        } else {
            "Difficulty "
        };
        let (label, show_rating) = if available >= 2 + prefix.len() + name_width {
            (format!("{arrow} {prefix}"), true)
        } else if !expanded && available >= prefix.len() + name_width {
            (prefix.to_owned(), true)
        } else if expanded && available >= 2 + name_width {
            (format!("{arrow} "), true)
        } else if !expanded && available >= name_width {
            (String::new(), true)
        } else if inner > 0 {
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
            if let Some(rating) = rating {
                right
                    .spans
                    .extend(difficulty_label_spans(rating, &name, palette));
            } else {
                right.spans.push(Span::styled(name, palette.text_style()));
            }
        }
        let width = right.width() as u16;
        reading.button = Some(Rect::new(popup.right() - 1 - width, popup.y, width, 1));
        if let Some((count, _)) = &self.suggestions {
            let space = inner.saturating_sub(left.width() + right.width() + 2);
            let full = format!("Subtasks ({count})");
            let label = if space >= full.len() {
                full
            } else if space >= 3 {
                "[T]".into()
            } else {
                String::new()
            };
            if !label.is_empty() {
                reading.subtask_button = Some(Rect::new(
                    popup.x + 2 + left.width() as u16,
                    popup.y,
                    label.len() as u16,
                    1,
                ));
                left.spans.push(Span::styled(
                    format!(" {label}"),
                    palette.text_style().add_modifier(Modifier::BOLD),
                ));
            }
        }
        if self.changes.is_some() && !rating_panel {
            let difficulty_x = reading.button.map(|rect| rect.x);
            append_comparison_action(
                &mut left,
                popup,
                &mut reading.compare_button,
                reading.show_changes,
                editing_feedback,
                difficulty_x,
                palette,
            );
        }
        border.title(left).title_top(right.right_aligned())
    }
}

fn append_comparison_action(
    left: &mut Line<'static>,
    popup: Rect,
    compare_button: &mut Option<Rect>,
    show_changes: bool,
    editing_feedback: bool,
    difficulty_x: Option<u16>,
    palette: ThemePalette,
) {
    let inner_x = popup.x.saturating_add(1);
    let inner_right = popup.right().saturating_sub(1);
    let inner_width = popup.width.saturating_sub(2);
    let (long, short) = if show_changes {
        ("View replan", "Replan")
    } else {
        ("Compare plan to replan", "Compare")
    };
    for tier in 0..3 {
        let label = match (editing_feedback, tier) {
            (true, 0) => long.to_owned(),
            (true, 1) => short.to_owned(),
            (true, _) => continue,
            (false, 0) => format!("[V] {long}"),
            (false, 1) => format!("[V] {short}"),
            (false, _) => "[V]".to_owned(),
        };
        let width = u16::try_from(UnicodeWidthStr::width(label.as_str())).unwrap_or(u16::MAX);
        if width == 0 || width > inner_width {
            continue;
        }
        // Feedback has no single-key label. Keep its clickable action visible
        // by shortening the checkpoint name when even the short verb is tight.
        if editing_feedback
            && tier == 1
            && left.width() + 1 + usize::from(width) > usize::from(inner_width)
            && left
                .spans
                .first()
                .is_some_and(|s| s.content == "Replan Checkpoint")
        {
            left.spans[0].content = "Replan".into();
        }
        let left_width = u16::try_from(left.width()).unwrap_or(u16::MAX);
        let left_end = inner_x.saturating_add(left_width);
        let min_x = left_end.saturating_add(1);
        let x = if let Some(difficulty_x) = difficulty_x {
            let max_x = difficulty_x.saturating_sub(1).saturating_sub(width);
            if min_x > max_x {
                continue;
            }
            centered_paragraph_x(popup.x, popup.width, width).clamp(min_x, max_x)
        } else {
            let x = inner_right.saturating_sub(width);
            if x < min_x {
                continue;
            }
            x
        };
        if x.saturating_add(width) > inner_right {
            continue;
        }
        let gap = x.saturating_sub(left_end);
        if gap > 0 {
            left.spans.push(Span::styled(
                "─".repeat(usize::from(gap)),
                palette.border_style(),
            ));
        }
        left.spans.push(Span::styled(
            label,
            palette.text_style().add_modifier(Modifier::BOLD),
        ));
        *compare_button = Some(Rect::new(x, popup.y, width, 1));
        return;
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(in crate::tui) struct PlanReading {
    pub(in crate::tui) show_changes: bool,
    pub(in crate::tui) editor: Editor,
    pub(super) execution: Option<u32>,
    pub(super) displayed_split: Option<std::sync::Arc<SplitIdentity>>,
    pub(super) current: DialogReading,
    rating: DialogReading,
    scroll: usize,
    pub(in crate::tui) expanded: bool,
    pub(in crate::tui) focus_rating: bool,
    compact: bool,
    at_end: bool,
    pub(in crate::tui) hit: Option<DialogBodyHit>,
    pub(super) button: Option<Rect>,
    pub(in crate::tui) compare_button: Option<Rect>,
    subtask_button: Option<Rect>,
}

impl PlanReading {
    pub(in crate::tui) fn focused_hit(&self) -> Option<(Rect, usize, usize)> {
        let hit = self.hit.as_ref()?;
        self.focus_rating
            .then_some((hit.text_area, hit.scroll, hit.row_count))
    }

    fn style(&self, rating: bool, palette: ThemePalette) -> Style {
        let style = palette.border_style();
        if self.focus_rating == rating {
            style.fg(palette.accent)
        } else {
            style
        }
    }

    fn toggle(&mut self) {
        if self.compact {
            self.focus_rating = !self.focus_rating;
        } else {
            self.expanded = !self.expanded;
            self.focus_rating = false;
        }
    }

    fn scroll_by(&mut self, delta: isize) {
        if let Some(hit) = &self.hit {
            self.scroll = self.scroll.saturating_add_signed(delta).min(hit.max_scroll);
        }
    }

    pub(in crate::tui) fn target(
        &self,
        target: DialogBodySelectionTarget,
    ) -> DialogBodySelectionTarget {
        if self.focus_rating {
            DialogBodySelectionTarget::Rating(Box::new(target))
        } else {
            target
        }
    }
}

impl TuiApp {
    fn plan_state_mut(&mut self, preview: bool) -> Option<&mut PlanReading> {
        if preview {
            Some(&mut self.pending_completion_result_dialog_mut()?.plan_reading)
        } else {
            Some(&mut self.user_question_state.as_mut()?.plan_reading)
        }
    }

    pub(super) fn scroll_to_rating_heading(&mut self, preview: bool, row: usize) -> bool {
        if let Some(reading) = self.plan_state_mut(preview)
            && reading.focus_rating
            && let Some(hit) = &reading.hit
        {
            reading.scroll = row.min(hit.max_scroll);
            return true;
        }
        false
    }

    pub(in crate::tui) fn plan_dialog_mouse(
        &mut self,
        preview: bool,
        x: u16,
        y: u16,
        delta: Option<isize>,
    ) -> bool {
        let in_plan = if preview {
            self.layout
                .completion_result_body_hit
                .as_ref()
                .is_some_and(|h| point_in_rect(x, y, h.dialog_area))
        } else {
            self.layout
                .approval_body_hit
                .as_ref()
                .is_some_and(|h| point_in_rect(x, y, h.dialog_area))
        };
        let Some(r) = self.plan_state_mut(preview) else {
            return false;
        };
        if r.editor.mouse(x, y, delta) {
            return true;
        }
        let rating = r
            .hit
            .as_ref()
            .is_some_and(|h| point_in_rect(x, y, h.dialog_area));
        if let Some(delta) = delta {
            if rating {
                r.scroll_by(delta.saturating_mul(3));
            }
            if in_plan && r.button.is_some() {
                if preview {
                    self.scroll_completion_result_dialog_by_rows(delta.saturating_mul(3));
                } else {
                    self.scroll_approval_body_by_mouse(delta);
                }
                return true;
            }
            return rating;
        }
        if r.subtask_button
            .is_some_and(|area| point_in_rect(x, y, area))
        {
            return self.open_subtasks();
        }
        if r.compare_button
            .is_some_and(|area| point_in_rect(x, y, area))
        {
            self.toggle_replan_comparison(preview);
            return true;
        }
        let toggle = r.button.is_some_and(|area| point_in_rect(x, y, area));
        if toggle {
            r.toggle();
        } else if (rating || in_plan) && rating != r.focus_rating && !r.compact {
            r.focus_rating = rating;
        } else {
            return false;
        }
        self.clear_dialog_body_selection();
        toggle
    }

    pub(super) fn toggle_replan_comparison(&mut self, preview: bool) -> bool {
        self.clear_dialog_body_selection();
        if preview {
            let Some(dialog) = self.pending_completion_result_dialog_mut() else {
                return false;
            };
            let reading = &mut dialog.plan_reading;
            reading.show_changes = !reading.show_changes;
            reading.current = Default::default();
            reading.focus_rating = false;
            dialog.body_scroll = 0;
        } else {
            let Some(state) = self.user_question_state.as_mut() else {
                return false;
            };
            state.plan_reading.show_changes = !state.plan_reading.show_changes;
            state.plan_reading.current = Default::default();
            state.plan_reading.focus_rating = false;
            state.approval_body_scroll = 0;
        }
        true
    }

    pub(super) fn submit_split(&mut self) -> bool {
        if self.splitting.is_some()
            || !self.owns_workspace()
            || self.plan_approval_feedback.is_some()
        {
            return true;
        }
        let Some(q) = self.pending_user_question_dialog() else {
            return false;
        };
        let Some(plan) = q.plan() else { return false };
        let Some(identity) = plan.split.as_ref() else {
            return false;
        };
        let SplitIdentity {
            sequence,
            attempt,
            assessment,
            question,
            restored,
            ..
        } = identity.as_ref().clone();
        if restored != q.question_path.is_none()
            || q.task_id != identity.task_id
            || (self.subtasks.is_none() && self.layout.displayed_question_path != q.question_path)
            || q.question_path.as_ref().is_some_and(|p| p != &question)
        {
            return true;
        }
        let Some(tx) = self.runtime_tx.clone() else {
            return true;
        };
        if self
            .saved_user_question_drafts
            .get(&q.key)
            .is_some_and(|s| !s.notes.text.trim().is_empty())
            || self
                .user_question_state
                .as_ref()
                .is_some_and(|s| !s.notes.text.trim().is_empty())
        {
            self.error_message = Some("Resolve unsent Plan feedback first".into());
            return true;
        }
        let answer_order = match self.allocate_answer_order() {
            Ok(order) => order,
            Err(e) => {
                self.error_message = Some(e.to_string());
                return true;
            }
        };
        let reading = &self.ensure_user_question_state(&q).plan_reading;
        if reading.execution != Some(sequence) || reading.displayed_split.as_ref() != Some(identity)
        {
            return true;
        }
        let edits = reading.submission(plan);
        let request = crate::task_runner::plan_subtasks::Approval {
            answer_order,
            restored,
            id: q.task_id,
            sequence,
            attempt,
            assessment,
            question,
            markdown: plan.markdown.clone(),
            changes: edits
                .as_ref()
                .map(|e| e.changes.to_vec())
                .unwrap_or_default(),
            refactor: edits.and_then(|e| e.refactor),
        };
        self.splitting = Some(q.key.clone());
        let base = self.state_dir.clone();
        tokio::task::spawn_blocking(move || {
            let result = crate::task_runner::plan_subtasks::approve(&base, request)
                .map_err(|e| format!("{e:#}"));
            let recovery = if result.is_ok() {
                crate::task_runner::plan_subtasks::reconcile(&base, q.task_id).err()
            } else {
                None
            };
            let _ = tx.send(TuiMessage::PlanSplit(q.key, result));
            if let Some(e) = recovery {
                let _ = tx.send(TuiMessage::LinkError(format!(
                    "Plan accepted, group recovery failed: {e:#}"
                )));
            }
        });
        true
    }

    pub(super) fn plan_dialog_key(
        &mut self,
        preview: bool,
        key: KeyEvent,
        comparison_available: bool,
    ) -> bool {
        let editing = !preview && self.plan_approval_feedback.is_some();
        let Some(r) = self.plan_state_mut(preview) else {
            return false;
        };
        if r.editor.picker_key(key) {
            return true;
        }
        if !preview
            && !editing
            && key.kind == KeyEventKind::Press
            && (key.modifiers - KeyModifiers::SHIFT).is_empty()
            && matches!(key.code, KeyCode::Char('x' | 'X'))
        {
            return self.submit_split();
        }
        if editing
            && key.kind == KeyEventKind::Press
            && (key.modifiers - KeyModifiers::SHIFT).is_empty()
            && matches!(key.code, KeyCode::Char('v' | 'V'))
        {
            return false;
        }
        let mods = key.modifiers - KeyModifiers::SHIFT;
        if key.kind == KeyEventKind::Press
            && matches!(key.code, KeyCode::Char('t' | 'T'))
            && (mods == KeyModifiers::ALT || (!editing && mods.is_empty()))
        {
            return self.open_subtasks();
        }
        if !preview
            && !editing
            && mods.is_empty()
            && matches!(key.code, KeyCode::Char('f' | 'F'))
            && r.editor.cycle_refactor()
        {
            if !r.expanded {
                r.toggle();
            }
            return true;
        }
        if (matches!(key.code, KeyCode::Char('d' | 'D'))
            && r.button.is_some()
            && (mods == KeyModifiers::ALT || (!editing && mods.is_empty())))
            || (key.code == KeyCode::Esc && r.compact && r.focus_rating)
        {
            r.toggle();
        } else if matches!(key.code, KeyCode::Tab | KeyCode::BackTab)
            && !r.compact
            && r.hit.is_some()
        {
            r.focus_rating = !r.focus_rating;
        } else if r.focus_rating && key.code != KeyCode::Esc {
            let page = r.hit.as_ref().map_or(1, |h| h.viewport_height as isize);
            match key.code {
                KeyCode::Left | KeyCode::Right if mods.is_empty() => {
                    r.editor.cycle(key.code == KeyCode::Right);
                }
                KeyCode::Enter if mods.is_empty() => r.editor.open(),
                KeyCode::Up => r.scroll_by(-1),
                KeyCode::Down => r.scroll_by(1),
                KeyCode::PageUp => r.scroll_by(-page),
                KeyCode::PageDown => r.scroll_by(page),
                KeyCode::Home => r.scroll_by(isize::MIN),
                KeyCode::End => r.scroll_by(isize::MAX),
                KeyCode::Char('v' | 'V')
                    if comparison_available
                        && !editing
                        && mods.is_empty()
                        && key.kind == KeyEventKind::Press =>
                {
                    return false;
                }
                _ => {
                    self.handle_dialog_body_selection_key(key);
                }
            }
            return true;
        } else {
            return false;
        }
        self.clear_dialog_body_selection();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replan_diff_preserves_context_and_both_sides() {
        assert_eq!(
            plan_diff("same\nold", "same\nnew"),
            "~~~~diff\n  same\n- old\n+ new\n~~~~"
        );
    }

    #[test]
    fn plan_difficulty_narrow_titles_keep_a_collapse_target() {
        let plan = PlanDocument {
            run_label: String::new(),
            replan_eligible: false,
            refactor_override: None,
            split: None,
            suggestions: None,
            origin: None,
            changes: None,
            unavailable: None,
            forecast: Default::default(),
            markdown: "# Plan".into(),
            score: None,
            classification: Some((Difficulty::High, "reason".into())),
        };
        for (width, expanded, expected) in [
            (27, false, "▸ Difficulty: 7–8/10"),
            (25, false, "Difficulty: 7–8/10"),
            (22, false, "7–8/10"),
            (10, false, "▸"),
            (21, true, "▾ 7–8/10"),
            (19, true, "▾"),
            (14, true, "▾"),
            (10, true, "▾"),
            (3, true, "▾"),
        ] {
            let area = Rect::new(2, 3, width, 4);
            let mut reading = PlanReading {
                hit: expanded.then_some(DialogBodyHit {
                    dialog_area: area,
                    content_area: area,
                    text_area: area,
                    viewport_height: 2,
                    scroll: 0,
                    row_count: 1,
                    max_scroll: 0,
                }),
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
                false,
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
                assert_eq!(
                    reading.button.is_some_and(|a| point_in_rect(x, area.y, a)),
                    (start..start + size).contains(&x)
                );
            }
        }
    }
}
