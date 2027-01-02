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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) enum VisualHeaderAction {
    Cancel,
    ReRun,
    Retry,
}

impl VisualHeaderAction {
    fn style(self, palette: ThemePalette) -> Style {
        match self {
            Self::Cancel => Style::default().fg(palette.warning),
            Self::ReRun | Self::Retry => Style::default().fg(palette.accent),
        }
    }
}

fn visual_header_left_label(arrow: &str, inner_w: usize, action_w: usize) -> String {
    if inner_w >= action_w + 19 {
        format!("{arrow} Visual Summary")
    } else if inner_w >= action_w + 11 {
        format!("{arrow} Visual")
    } else if inner_w >= 2 {
        arrow.to_owned()
    } else {
        String::new()
    }
}

pub(in crate::tui) struct PlanVisualRenderCtx<'a> {
    pub(in crate::tui) state: &'a plan_visual::PlanVisualState,
    pub(in crate::tui) state_dir: &'a Utf8Path,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui) struct PlanDocument {
    pub(super) run_label: String,
    pub(super) replan_eligible: bool,
    pub(super) refactor_override: Option<bool>,
    pub(super) split: Option<std::sync::Arc<SplitIdentity>>,
    pub(super) suggestions: Option<(usize, std::sync::Arc<str>)>,
    pub(in crate::tui) markdown_digest: String,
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
    pub(in crate::tui) fn plan(&self) -> Option<&PlanDocument> {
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

    pub(super) fn for_replan(
        markdown: String,
        plan_execution: Option<&StepExecutionRecord>,
        original_plan: Option<String>,
    ) -> Self {
        let mut doc = Self::load(false, markdown, plan_execution);
        if let Some(original) = original_plan {
            doc.changes = Some(plan_diff(&original, &doc.markdown));
            if let Some(plan) = plan_execution {
                doc.origin = Some((plan.sequence, original));
            }
        }
        doc
    }

    pub(in crate::tui) fn markdown_text(&self) -> &str {
        &self.markdown
    }

    fn load(original: bool, markdown: String, execution: Option<&StepExecutionRecord>) -> Self {
        let markdown_digest = crate::hashing::sha256_hex(markdown.as_bytes());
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
            markdown_digest,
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

    pub(in crate::tui) fn has_comparison(&self) -> bool {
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
        visual: Option<&PlanVisualRenderCtx<'_>>,
        mut layout: Reading<T>,
    ) -> Reading<T> {
        // Keep enough room to expand a rating even for a one-line plan.
        if self.reason().is_some() && area.height >= 12 {
            layout.baseline = layout.baseline.max(11);
        }
        let limit = usize::from(dialog_limit(area.height));
        if reading.visual_expanded
            && let Some(ctx) = visual
        {
            let content_width = width.saturating_sub(4).max(1);
            let max_upper = (limit * 55 / 100).max(3);
            match ctx.state {
                // `Ready` expanded summaries size via `fit_ready_visual_summary_popup`.
                plan_visual::PlanVisualState::Ready(_) => {}
                plan_visual::PlanVisualState::Loading { .. } => {
                    let body = visual_summary_body(ctx.state, content_width, theme.0, theme.1);
                    let upper = (body.row_count() + 2).min(max_upper);
                    layout.chrome += upper as u16;
                    layout.baseline = layout
                        .baseline
                        .saturating_add(upper as u16)
                        .min(limit as u16);
                }
                plan_visual::PlanVisualState::Failed { .. }
                | plan_visual::PlanVisualState::TimedOut { .. }
                | plan_visual::PlanVisualState::Cancelled { .. } => {
                    let body = visual_summary_body(ctx.state, content_width, theme.0, theme.1);
                    let upper = (body.row_count() + 2).clamp(3.min(max_upper), max_upper);
                    let target_baseline = ((upper * 100) / 55).min(limit) as u16;
                    layout.baseline = layout.baseline.max(target_baseline);
                    layout.chrome += upper as u16;
                }
            }
            return layout;
        }
        if visual.is_some() {
            layout.chrome += 1;
        }
        if reading.expanded && self.reason().is_some() {
            let (body, _) = self.editable_body(
                &reading.editor,
                width.saturating_sub(4).max(1),
                theme.0,
                theme.1,
            );
            let upper = (body.row_count() + 2).min(limit * 2 / 5);
            // A short plan can leave room to show more of the rating.
            layout.baseline = layout.baseline.max((upper * 5).div_ceil(2) as u16);
            layout.chrome += upper as u16;
        }
        layout
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn split(
        &self,
        frame: &mut Frame<'_>,
        layout: (Rect, u16),
        plan_title: &str,
        reading: &mut PlanReading,
        selection: &mut Option<&mut DialogBodySelectionState>,
        theme: (ThemePalette, IconMode),
        visual: Option<&PlanVisualRenderCtx<'_>>,
        images: Option<&mut model_images::Images>,
    ) -> Option<Rect> {
        let (popup, minimum) = layout;
        let (palette, icons) = theme;
        if let Some(h) = &reading.visual_hit
            && h.max_scroll > 0
        {
            reading.visual_at_end = h.max_scroll == reading.visual_scroll;
        }
        reading.visual_hit = None;
        reading.visual_header_toggle = None;
        reading.visual_action_button = None;
        reading.plan_collapsed = false;
        reading.plan_collapsed_bar = None;
        reading.visual_diagram_targets.clear();

        if let Some(ctx) = visual
            && reading.visual_expanded
        {
            reading.expanded = false;
            reading.compact = false;
            reading.focus_rating = false;
            reading.editor.hits.clear();
            reading.hit = None;
            reading.button = None;
            reading.compare_button = None;
            reading.subtask_button = None;
            return render_expanded_visual_summary(
                frame, popup, minimum, plan_title, self, reading, selection, palette, icons, ctx,
                images,
            );
        }

        reading.visual_compact = false;
        reading.visual_projection = None;
        if reading.focus_visual {
            selection.take();
            reading.focus_visual = false;
        }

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
        let remaining = if !visible || self.reason().is_none() {
            if reading.focus_rating {
                selection.take();
            }
            reading.focus_rating = false;
            popup
        } else {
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
            if reading.compact {
                return None;
            }
            Rect {
                y: upper.bottom(),
                height: popup.height - height,
                ..popup
            }
        };

        if let Some(ctx) = visual
            && remaining.height > minimum + 1
        {
            let bar = Rect {
                height: 1,
                ..remaining
            };
            render_collapsed_visual_bar(frame, bar, reading, ctx.state, palette, icons);
            return Some(Rect {
                y: bar.bottom(),
                height: remaining.height - 1,
                ..remaining
            });
        }
        Some(remaining)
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
            if reading.visual_hit.is_some() {
                border = border.border_style(reading.style(false, palette));
            }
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
    pub(in crate::tui) visual_expanded: bool,
    pub(in crate::tui) visual_user_collapsed: bool,
    pub(in crate::tui) focus_visual: bool,
    pub(in crate::tui) visual_compact: bool,
    pub(in crate::tui) visual_scroll: usize,
    visual_at_end: bool,
    visual_reading: DialogReading,
    pub(in crate::tui) visual_projection: Option<model_images::Projection>,
    pub(in crate::tui) visual_hit: Option<DialogBodyHit>,
    pub(in crate::tui) visual_header_toggle: Option<Rect>,
    pub(in crate::tui) visual_action_button: Option<(Rect, VisualHeaderAction)>,
    pub(in crate::tui) plan_collapsed_bar: Option<Rect>,
    pub(in crate::tui) plan_collapsed: bool,
    pub(in crate::tui) visual_diagram_targets: Vec<model_images::VisualDiagramTarget>,
}

impl PlanReading {
    pub(in crate::tui) fn focused_hit(&self) -> Option<(Rect, usize, usize)> {
        if self.focus_visual {
            let hit = self.visual_hit.as_ref()?;
            return Some((hit.text_area, hit.scroll, hit.row_count));
        }
        let hit = self.hit.as_ref()?;
        self.focus_rating
            .then_some((hit.text_area, hit.scroll, hit.row_count))
    }

    pub(in crate::tui) fn open_visual_summary(&mut self) {
        self.visual_expanded = true;
        self.visual_user_collapsed = false;
        self.focus_visual = false;
        self.plan_collapsed = false;
        self.plan_collapsed_bar = None;
        self.expanded = false;
        self.compact = false;
        self.focus_rating = false;
    }

    pub(in crate::tui) fn open_visual_summary_focused(&mut self) {
        self.open_visual_summary();
        self.focus_visual = true;
        self.plan_collapsed = true;
    }

    pub(in crate::tui) fn close_visual_summary(&mut self) {
        self.visual_expanded = false;
        self.visual_user_collapsed = true;
        self.focus_visual = false;
        self.plan_collapsed = false;
        self.plan_collapsed_bar = None;
    }

    pub(in crate::tui) fn reset_visual_reading(&mut self) {
        self.visual_scroll = 0;
        self.visual_at_end = false;
        self.visual_reading = DialogReading::default();
        self.visual_projection = None;
        self.visual_diagram_targets.clear();
        self.focus_visual = false;
        self.plan_collapsed = false;
        self.plan_collapsed_bar = None;
    }

    fn style(&self, rating: bool, palette: ThemePalette) -> Style {
        let style = palette.border_style();
        if !self.focus_visual && self.focus_rating == rating {
            style.fg(palette.accent)
        } else {
            style
        }
    }

    fn toggle(&mut self) {
        let expanding = if self.compact {
            !self.focus_rating
        } else {
            !self.expanded
        };
        if expanding {
            self.visual_expanded = false;
            self.visual_user_collapsed = true;
            self.focus_visual = false;
            self.plan_collapsed = false;
            self.plan_collapsed_bar = None;
        }
        if self.compact {
            self.focus_rating = !self.focus_rating;
        } else {
            self.expanded = !self.expanded;
            self.focus_rating = false;
        }
        if !expanding {
            self.hit = None;
        }
    }

    fn scroll_by(&mut self, delta: isize) {
        if let Some(hit) = &self.hit {
            self.scroll = self.scroll.saturating_add_signed(delta).min(hit.max_scroll);
        }
    }

    fn visual_scroll_by(&mut self, delta: isize) {
        if let Some(hit) = &self.visual_hit {
            self.visual_scroll = self
                .visual_scroll
                .saturating_add_signed(delta)
                .min(hit.max_scroll);
        }
    }

    pub(in crate::tui) fn target(
        &self,
        target: DialogBodySelectionTarget,
    ) -> DialogBodySelectionTarget {
        if self.focus_visual {
            DialogBodySelectionTarget::VisualSummary(Box::new(target))
        } else if self.focus_rating {
            DialogBodySelectionTarget::Rating(Box::new(target))
        } else {
            target
        }
    }
}

fn visual_summary_display_markdown(
    record: &crate::plan_visual_store::PlanVisualRecord,
) -> std::borrow::Cow<'_, str> {
    if record.warnings.is_empty() {
        return std::borrow::Cow::Borrowed(&record.markdown);
    }
    let mut out = String::from("> [!WARNING]\n");
    for warning in &record.warnings {
        for line in warning.lines() {
            out.push_str("> ");
            out.push_str(line);
            out.push('\n');
        }
    }
    out.push('\n');
    out.push_str(&record.markdown);
    std::borrow::Cow::Owned(out)
}

pub(super) fn visual_summary_chrome(area: Rect) -> u16 {
    if dialog_limit(area.height) >= 4 { 3 } else { 2 }
}

pub(super) fn visual_summary_preview_body(
    ctx: &PlanVisualRenderCtx<'_>,
    dialog_width: u16,
    area: Rect,
    theme: (ThemePalette, IconMode),
    images: Option<&model_images::Images>,
) -> (SelectableDialogBody, u16, u16) {
    let limit = usize::from(dialog_limit(area.height));
    let content_width = dialog_width.saturating_sub(4).max(1);
    let chrome = visual_summary_chrome(area);
    let format_height = limit.saturating_sub(usize::from(chrome)).max(1) as u16;
    let mut body = visual_summary_body(ctx.state, content_width, theme.0, theme.1);
    if let (plan_visual::PlanVisualState::Ready(record), Some(images)) = (ctx.state, images) {
        images.apply_plan_visual_preview(
            &mut body,
            Rect::new(0, 0, content_width, format_height),
            ctx.state_dir,
            record,
            theme.0,
        );
    }
    let baseline = (body.row_count() + usize::from(chrome)).clamp(6.min(limit), limit) as u16;
    (body, chrome, baseline)
}

pub(super) fn visual_summary_body(
    state: &plan_visual::PlanVisualState,
    width: u16,
    palette: ThemePalette,
    icons: IconMode,
) -> SelectableDialogBody {
    match state {
        plan_visual::PlanVisualState::Ready(record) => {
            let markdown = visual_summary_display_markdown(record);
            let mut body = completion_markdown_body(&markdown, width, palette, icons);
            body.preserve_markdown_on_select_all();
            body
        }
        plan_visual::PlanVisualState::Loading { .. } => {
            let icon = tui_running_status_icon(icons, tui_running_status_frame());
            let label = if icons == IconMode::Ascii {
                "Generating visual summary..."
            } else {
                "Generating visual summary…"
            };
            let text = Text::from(vec![Line::from(vec![
                Span::styled(icon, Style::default().fg(palette.accent)),
                Span::raw(" "),
                Span::styled(label, palette.text_style().add_modifier(Modifier::BOLD)),
            ])]);
            SelectableDialogBody::from_exact_text(text, usize::from(width.max(1)))
        }
        plan_visual::PlanVisualState::Failed { message, .. } => {
            let mut text = Text::styled(message.clone(), Style::default().fg(palette.warning));
            text.push_line(Line::default());
            text.push_line(Line::styled(
                "Use [ Retry ] or press R to try again.",
                palette.muted_style(),
            ));
            SelectableDialogBody::from_exact_text(text, usize::from(width.max(1)))
        }
        plan_visual::PlanVisualState::TimedOut { .. } => {
            let timeout_label = ui_preview::format_timeout_label(
                crate::plan_visual_store::PLAN_VISUAL_TIMEOUT_SECS,
            );
            let mut text = Text::styled(
                format!("Visual summary timed out after {timeout_label}."),
                Style::default().fg(palette.warning),
            );
            text.push_line(Line::default());
            text.push_line(Line::styled(
                "Use [ Retry ] or press R to try again.",
                palette.muted_style(),
            ));
            SelectableDialogBody::from_exact_text(text, usize::from(width.max(1)))
        }
        plan_visual::PlanVisualState::Cancelled { .. } => {
            let mut text = Text::styled("Visual summary cancelled.", palette.muted_style());
            text.push_line(Line::default());
            text.push_line(Line::styled(
                "Use [ Retry ] or press R to try again.",
                palette.muted_style(),
            ));
            SelectableDialogBody::from_exact_text(text, usize::from(width.max(1)))
        }
    }
}

fn visual_header_parts(
    state: &plan_visual::PlanVisualState,
    icons: IconMode,
) -> (Vec<String>, Vec<String>, (&'static str, VisualHeaderAction)) {
    let profile_candidates = |profile: &UiPreviewRunProfile| {
        ui_preview::ui_preview_model_candidates(
            profile.harness,
            profile.model.as_deref(),
            profile.effort.as_deref(),
            icons,
        )
    };
    match state {
        plan_visual::PlanVisualState::Loading {
            started_at,
            profile,
            ..
        } => {
            let elapsed = u64::try_from(started_at.elapsed().as_millis()).unwrap_or(u64::MAX);
            (
                profile_candidates(profile),
                ui_preview::ui_preview_right_candidates(Some(elapsed), None, icons),
                ("[ Cancel ]", VisualHeaderAction::Cancel),
            )
        }
        plan_visual::PlanVisualState::Ready(record) => {
            let usage = &record.usage;
            (
                ui_preview::ui_preview_model_candidates(
                    usage.harness,
                    usage
                        .confirmed_model
                        .as_deref()
                        .or(usage.requested_model.as_deref()),
                    usage
                        .confirmed_effort
                        .as_deref()
                        .or(usage.requested_effort.as_deref()),
                    icons,
                ),
                ui_preview::ui_preview_right_candidates(
                    Some(usage.elapsed_ms),
                    usage.cost_usd,
                    icons,
                ),
                ("[ Re-run ]", VisualHeaderAction::ReRun),
            )
        }
        plan_visual::PlanVisualState::Failed {
            profile,
            elapsed_ms,
            ..
        }
        | plan_visual::PlanVisualState::TimedOut {
            profile,
            elapsed_ms,
        }
        | plan_visual::PlanVisualState::Cancelled {
            profile,
            elapsed_ms,
        } => (
            profile.as_ref().map_or_else(Vec::new, profile_candidates),
            ui_preview::ui_preview_right_candidates(*elapsed_ms, None, icons),
            ("[ Retry ]", VisualHeaderAction::Retry),
        ),
    }
}

fn fit_visual_metadata(
    model_candidates: &[String],
    right_candidates: &[String],
    budget: usize,
    icons: IconMode,
) -> Option<String> {
    if budget == 0 {
        return None;
    }
    let sep = if icons == IconMode::Ascii {
        " | "
    } else {
        " · "
    };
    for model in model_candidates {
        for right in right_candidates {
            let combined = format!("{model}{sep}{right}");
            if UnicodeWidthStr::width(combined.as_str()) <= budget {
                return Some(combined);
            }
        }
    }
    for right in right_candidates {
        if UnicodeWidthStr::width(right.as_str()) <= budget {
            return Some(right.clone());
        }
    }
    for model in model_candidates {
        if UnicodeWidthStr::width(model.as_str()) <= budget {
            return Some(model.clone());
        }
    }
    None
}

#[allow(clippy::too_many_arguments)]
fn render_expanded_visual_summary(
    frame: &mut Frame<'_>,
    popup: Rect,
    minimum: u16,
    plan_title: &str,
    plan: &PlanDocument,
    reading: &mut PlanReading,
    selection: &mut Option<&mut DialogBodySelectionState>,
    palette: ThemePalette,
    icons: IconMode,
    ctx: &PlanVisualRenderCtx<'_>,
    mut images: Option<&mut model_images::Images>,
) -> Option<Rect> {
    let is_ready = matches!(ctx.state, plan_visual::PlanVisualState::Ready(_));
    let is_loading = ctx.state.is_loading();
    let text_width = popup.width.saturating_sub(4).max(1);

    let (upper, collapsed_bar_h, body, targets) = if is_ready {
        let collapsed_bar_h = u16::from(popup.height >= 4);
        let upper_height = popup.height.saturating_sub(collapsed_bar_h);
        let upper = Rect {
            height: upper_height,
            ..popup
        };
        reading.focus_visual = true;
        reading.plan_collapsed = true;
        reading.visual_compact = collapsed_bar_h == 0;
        let format_height = upper.height.saturating_sub(2).max(1);
        let mut body = visual_summary_body(ctx.state, text_width, palette, icons);
        let targets = match (ctx.state, images.as_deref_mut()) {
            (plan_visual::PlanVisualState::Ready(record), Some(images)) => images.plan_visual(
                &mut body,
                Rect::new(0, 0, text_width, format_height),
                ctx.state_dir,
                record,
                palette,
            ),
            _ => Vec::new(),
        };
        (upper, collapsed_bar_h, body, targets)
    } else {
        let cap =
            ((u32::from(popup.height) * 55 / 100) as u16).min(popup.height.saturating_sub(minimum));
        reading.plan_collapsed = false;
        reading.plan_collapsed_bar = None;
        reading.visual_compact = cap < 3;
        if is_loading {
            reading.focus_visual = false;
        } else if reading.visual_compact {
            reading.focus_visual = true;
        }
        let body = visual_summary_body(ctx.state, text_width, palette, icons);
        let height = if reading.visual_compact {
            popup.height
        } else {
            let cap_usize = usize::from(cap);
            if is_loading {
                (body.row_count() + 2).min(cap_usize) as u16
            } else {
                (body.row_count() + 2).clamp(3usize.min(cap_usize), cap_usize) as u16
            }
        }
        .min(popup.height);
        (Rect { height, ..popup }, 0, body, Vec::new())
    };

    let text_area = inset_rect(inner_panel_rect(upper), 1, 0);
    let mut selected = if reading.focus_visual {
        selection.take()
    } else {
        None
    };
    reflow_reading(
        &mut reading.visual_reading,
        text_width,
        &body,
        reading.visual_projection.as_ref(),
        |w| visual_summary_body(ctx.state, w, palette, icons),
        &mut reading.visual_scroll,
        selected.as_deref_mut(),
    );
    let max_scroll = body.max_scroll(text_area.height);
    reading.visual_scroll = if reading.visual_at_end {
        max_scroll
    } else {
        reading.visual_scroll.min(max_scroll)
    };
    reading.visual_reading.rendered = reading.visual_scroll;
    reading.visual_hit = Some(DialogBodyHit {
        dialog_area: upper,
        content_area: text_area,
        text_area,
        viewport_height: text_area.height,
        scroll: reading.visual_scroll,
        row_count: body.row_count(),
        max_scroll,
    });
    reading.visual_diagram_targets = targets;

    let border_style = if reading.focus_visual {
        palette.border_style().fg(palette.accent)
    } else {
        palette.border_style()
    };
    let mut border = Block::default()
        .borders(Borders::ALL)
        .border_style(border_style);

    let inner_w = usize::from(upper.width.saturating_sub(2));
    let arrow = if icons == IconMode::Ascii { "v" } else { "▾" };
    let (model_candidates, right_candidates, (action_label, action_kind)) =
        visual_header_parts(ctx.state, icons);
    let action_w = UnicodeWidthStr::width(action_label);

    let left_label = visual_header_left_label(arrow, inner_w, action_w);
    let left_w = UnicodeWidthStr::width(left_label.as_str());
    if left_w > 0 {
        reading.visual_header_toggle = Some(Rect::new(
            upper.x.saturating_add(1),
            upper.y,
            left_w as u16,
            1,
        ));
        border = border.title(Line::styled(
            left_label,
            palette.text_style().add_modifier(Modifier::BOLD),
        ));
    }

    if inner_w > left_w + 1 && inner_w.saturating_sub(left_w + 1) >= action_w {
        let mut right_spans = Vec::new();
        let meta_budget = inner_w.saturating_sub(left_w + 2 + action_w + 1);
        if let Some(meta) =
            fit_visual_metadata(&model_candidates, &right_candidates, meta_budget, icons)
        {
            right_spans.push(Span::styled(format!("{meta} "), palette.muted_style()));
        }
        right_spans.push(Span::styled(action_label, action_kind.style(palette)));
        let action_x = upper
            .right()
            .saturating_sub(1)
            .saturating_sub(action_w as u16);
        reading.visual_action_button = Some((
            Rect::new(action_x, upper.y, action_w as u16, 1),
            action_kind,
        ));
        border = border.title_top(Line::from(right_spans).right_aligned());
    }

    let counter_text = (max_scroll > 0).then(|| {
        format!(
            " {}-{}/{} ",
            reading.visual_scroll + 1,
            (reading.visual_scroll + text_area.height as usize).min(body.row_count()),
            body.row_count()
        )
    });
    if let Some(counter) = &counter_text {
        border = border
            .title_bottom(Line::styled(counter.clone(), palette.muted_style()).right_aligned());
    }
    if reading.focus_visual {
        let counter_w = counter_text.as_deref().map_or(0, UnicodeWidthStr::width);
        let hint_budget = inner_w.saturating_sub(counter_w + 1);
        if let Some(hint) = [" Tab plan ", " Tab "]
            .into_iter()
            .find(|candidate| UnicodeWidthStr::width(*candidate) <= hint_budget)
        {
            border = border.title_bottom(Line::styled(hint, palette.muted_style()));
        }
    }

    frame.render_widget(border, upper);
    render_selectable_body(
        frame,
        text_area,
        &body,
        reading.visual_scroll,
        selected.as_deref(),
        palette,
    );
    if is_ready {
        if let Some(images) = images {
            images.paint_secondary_dialog(frame, text_area, reading.visual_scroll, &body.images);
        }
        reading.visual_projection = Some(body.images);
        if collapsed_bar_h > 0 {
            let bar = Rect {
                y: upper.bottom(),
                height: 1,
                ..popup
            };
            render_collapsed_plan_bar(frame, bar, plan_title, plan, reading, palette, icons);
        }
        return None;
    }

    reading.visual_projection = None;
    (!reading.visual_compact).then_some(Rect {
        y: upper.bottom(),
        height: popup.height.saturating_sub(upper.height),
        ..popup
    })
}

fn render_collapsed_plan_bar(
    frame: &mut Frame<'_>,
    bar: Rect,
    plan_title: &str,
    plan: &PlanDocument,
    reading: &mut PlanReading,
    palette: ThemePalette,
    icons: IconMode,
) {
    if bar.width < 2 || bar.height == 0 {
        return;
    }
    reading.plan_collapsed_bar = Some(bar);
    let arrow = if icons == IconMode::Ascii { ">" } else { "▸" };
    let inner_x = bar.x.saturating_add(1);
    let inner_right = bar.right().saturating_sub(1);
    let inner_w = usize::from(inner_right.saturating_sub(inner_x));
    if inner_w == 0 {
        return;
    }

    let short_title = if plan_title.starts_with("Replan") {
        "Replan"
    } else {
        "Plan"
    };
    let full = format!("{arrow} {plan_title}");
    let short = format!("{arrow} {short_title}");
    let left_label = [full.as_str(), short.as_str(), arrow]
        .into_iter()
        .find(|candidate| UnicodeWidthStr::width(*candidate) <= inner_w)
        .unwrap_or("");
    let left_w = UnicodeWidthStr::width(left_label).min(inner_w);
    if left_w > 0 {
        frame.render_widget(
            Paragraph::new(Span::styled(
                left_label.to_owned(),
                palette.text_style().add_modifier(Modifier::BOLD),
            )),
            Rect::new(inner_x, bar.y, left_w as u16, 1),
        );
    }

    if plan.reason().is_some() {
        let available = inner_w.saturating_sub(left_w + 2);
        if available > 0 {
            let rating = plan.classification.as_ref().map(|(d, _)| *d);
            let name = rating.map_or_else(
                || "unavailable".to_owned(),
                |d| d.compact(plan.score, available, icons == IconMode::Ascii),
            );
            let prefix = if rating.is_some() {
                "Difficulty: "
            } else {
                "Difficulty "
            };
            let name_w = UnicodeWidthStr::width(name.as_str());
            if available >= name_w {
                let mut spans = Vec::new();
                if available >= prefix.len() + name_w {
                    spans.push(Span::styled(prefix, palette.text_style()));
                }
                if let Some(rating) = rating {
                    spans.extend(difficulty_label_spans(rating, &name, palette));
                } else {
                    spans.push(Span::styled(name, palette.text_style()));
                }
                let right = Line::from(spans);
                let right_w = (right.width() as u16).min(inner_w as u16);
                frame.render_widget(
                    Paragraph::new(right),
                    Rect::new(inner_right.saturating_sub(right_w), bar.y, right_w, 1),
                );
            }
        }
    }
}

fn render_collapsed_visual_bar(
    frame: &mut Frame<'_>,
    bar: Rect,
    reading: &mut PlanReading,
    state: &plan_visual::PlanVisualState,
    palette: ThemePalette,
    icons: IconMode,
) {
    if bar.width < 4 || bar.height == 0 {
        return;
    }
    let arrow = if icons == IconMode::Ascii { ">" } else { "▸" };
    let (_, right_candidates, (action_label, action_kind)) = visual_header_parts(state, icons);
    let inner_x = bar.x.saturating_add(1);
    let inner_right = bar.right().saturating_sub(1);
    let inner_w = usize::from(inner_right.saturating_sub(inner_x));
    let action_w = UnicodeWidthStr::width(action_label);

    let left_label = visual_header_left_label(arrow, inner_w, action_w);
    let left_w = UnicodeWidthStr::width(left_label.as_str()).min(inner_w);
    let left_rect = Rect::new(inner_x, bar.y, left_w as u16, 1);
    frame.render_widget(
        Paragraph::new(Span::styled(
            left_label,
            palette.text_style().add_modifier(Modifier::BOLD),
        )),
        left_rect,
    );
    reading.visual_header_toggle = Some(left_rect);

    let mut right_edge = inner_right;
    if inner_w > left_w + 1 && inner_w.saturating_sub(left_w + 1) >= action_w {
        let action_x = inner_right.saturating_sub(action_w as u16);
        let action_rect = Rect::new(action_x, bar.y, action_w as u16, 1);
        frame.render_widget(
            Paragraph::new(Span::styled(action_label, action_kind.style(palette))),
            action_rect,
        );
        reading.visual_action_button = Some((action_rect, action_kind));
        right_edge = action_x.saturating_sub(1);
    }

    let status_x = left_rect.right().saturating_add(2);
    if status_x < right_edge {
        let budget = usize::from(right_edge.saturating_sub(status_x));
        if let plan_visual::PlanVisualState::Loading { started_at, .. } = state {
            let icon = tui_running_status_icon(icons, tui_running_status_frame());
            let icon_w = UnicodeWidthStr::width(icon);
            let elapsed =
                u64::try_from(started_at.elapsed().as_millis()).unwrap_or(u64::MAX) / 1_000;
            let time = super::super::super::dashboard::compact_duration(elapsed);
            let (full, timed, short) = if icons == IconMode::Ascii {
                (
                    "Generating visual summary...".to_owned(),
                    format!("Generating... {time}"),
                    "Generating...".to_owned(),
                )
            } else {
                (
                    "Generating visual summary…".to_owned(),
                    format!("Generating… {time}"),
                    "Generating…".to_owned(),
                )
            };
            if let Some(label) = [full.as_str(), timed.as_str(), short.as_str()]
                .into_iter()
                .find(|candidate| icon_w + 1 + UnicodeWidthStr::width(*candidate) <= budget)
            {
                let status_w = (icon_w + 1 + UnicodeWidthStr::width(label)) as u16;
                let line = Line::from(vec![
                    Span::styled(icon, Style::default().fg(palette.accent)),
                    Span::raw(" "),
                    Span::styled(label.to_owned(), palette.muted_style()),
                ]);
                frame.render_widget(
                    Paragraph::new(line),
                    Rect::new(status_x, bar.y, status_w, 1),
                );
            }
            return;
        }
        let (status_text, status_style) = match state {
            plan_visual::PlanVisualState::Loading { .. } => unreachable!(),
            plan_visual::PlanVisualState::Ready(_) => (
                right_candidates
                    .into_iter()
                    .find(|c| UnicodeWidthStr::width(c.as_str()) <= budget)
                    .unwrap_or_default(),
                palette.muted_style(),
            ),
            plan_visual::PlanVisualState::Failed { .. } => {
                ("Failed".to_owned(), Style::default().fg(palette.warning))
            }
            plan_visual::PlanVisualState::TimedOut { .. } => {
                ("Timed out".to_owned(), Style::default().fg(palette.warning))
            }
            plan_visual::PlanVisualState::Cancelled { .. } => {
                ("Cancelled".to_owned(), palette.muted_style())
            }
        };
        if !status_text.is_empty() && UnicodeWidthStr::width(status_text.as_str()) <= budget {
            let status_w = UnicodeWidthStr::width(status_text.as_str()) as u16;
            frame.render_widget(
                Paragraph::new(Span::styled(status_text, status_style)),
                Rect::new(status_x, bar.y, status_w, 1),
            );
        }
    }
}

impl TuiApp {
    pub(in crate::tui) fn plan_reading_mut(&mut self, preview: bool) -> Option<&mut PlanReading> {
        if preview {
            Some(&mut self.pending_completion_result_dialog_mut()?.plan_reading)
        } else {
            let question = self.pending_user_question_dialog()?;
            Some(&mut self.ensure_user_question_state(&question).plan_reading)
        }
    }

    fn plan_state_mut(&mut self, preview: bool) -> Option<&mut PlanReading> {
        if preview {
            Some(&mut self.pending_completion_result_dialog_mut()?.plan_reading)
        } else {
            Some(&mut self.user_question_state.as_mut()?.plan_reading)
        }
    }

    fn active_plan_visual_flags(&self, preview: bool) -> (bool, bool) {
        self.active_plan_visual_key(preview)
            .and_then(|key| self.plan_visuals.get(&key))
            .map_or((false, false), |state| {
                (
                    matches!(state, plan_visual::PlanVisualState::Ready(_)),
                    state.is_loading(),
                )
            })
    }

    pub(super) fn scroll_to_visual_heading(&mut self, preview: bool, row: usize) -> bool {
        if let Some(reading) = self.plan_state_mut(preview)
            && reading.focus_visual
            && let Some(hit) = &reading.visual_hit
        {
            reading.visual_scroll = row.min(hit.max_scroll);
            return true;
        }
        false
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
        let (
            visual_action,
            visual_toggle,
            plan_collapsed_bar_hit,
            in_visual,
            has_visual_panel,
            visual_compact,
            was_focus_visual,
        ) = {
            let Some(r) = self.plan_state_mut(preview) else {
                return false;
            };
            (
                r.visual_action_button
                    .filter(|(area, _)| point_in_rect(x, y, *area))
                    .map(|(_, action)| action),
                r.visual_header_toggle
                    .is_some_and(|area| point_in_rect(x, y, area)),
                r.plan_collapsed_bar
                    .is_some_and(|area| point_in_rect(x, y, area)),
                r.visual_hit
                    .as_ref()
                    .is_some_and(|h| point_in_rect(x, y, h.dialog_area)),
                r.visual_hit.is_some(),
                r.visual_compact,
                r.focus_visual,
            )
        };
        let (visual_is_ready, visual_is_loading) = self.active_plan_visual_flags(preview);
        if let Some(delta) = delta {
            if in_visual {
                if let Some(r) = self.plan_state_mut(preview) {
                    r.visual_scroll_by(delta.saturating_mul(3));
                }
                return true;
            }
            let Some(r) = self.plan_state_mut(preview) else {
                return false;
            };
            if r.editor.mouse(x, y, Some(delta)) {
                return true;
            }
            let rating = r
                .hit
                .as_ref()
                .is_some_and(|h| point_in_rect(x, y, h.dialog_area));
            if rating {
                r.scroll_by(delta.saturating_mul(3));
            }
            if in_plan && (r.button.is_some() || has_visual_panel) {
                if preview {
                    self.scroll_completion_result_dialog_by_rows(delta.saturating_mul(3));
                } else {
                    self.scroll_approval_body_by_mouse(delta);
                }
                return true;
            }
            return rating;
        }
        if let Some(action) = visual_action {
            self.mouse.image_press = None;
            match action {
                VisualHeaderAction::Cancel => self.cancel_plan_visual_for_active(preview),
                VisualHeaderAction::ReRun | VisualHeaderAction::Retry => {
                    self.trigger_plan_visual_summary(preview, true);
                }
            }
            self.clear_dialog_body_selection();
            return true;
        }
        if visual_toggle {
            self.mouse.image_press = None;
            if let Some(r) = self.plan_state_mut(preview) {
                if r.visual_expanded {
                    r.close_visual_summary();
                } else if visual_is_ready {
                    r.open_visual_summary_focused();
                } else {
                    r.open_visual_summary();
                }
            }
            self.clear_dialog_body_selection();
            return true;
        }
        if plan_collapsed_bar_hit {
            self.mouse.image_press = None;
            if let Some(r) = self.plan_state_mut(preview) {
                r.close_visual_summary();
            }
            self.clear_dialog_body_selection();
            return true;
        }
        if in_visual {
            if !visual_compact && !was_focus_visual && !visual_is_loading {
                if let Some(r) = self.plan_state_mut(preview) {
                    r.focus_visual = true;
                    r.focus_rating = false;
                }
                self.clear_dialog_body_selection();
            }
            // Return `false` so text selection drag and diagram `image_press`
            // clicks inside the Visual Summary continue cleanly.
            return false;
        }
        if in_plan && was_focus_visual && !visual_compact {
            if let Some(r) = self.plan_state_mut(preview) {
                r.focus_visual = false;
            }
            self.clear_dialog_body_selection();
        }
        let Some(r) = self.plan_state_mut(preview) else {
            return false;
        };
        if r.editor.mouse(x, y, None) {
            return true;
        }
        let rating = r
            .hit
            .as_ref()
            .is_some_and(|h| point_in_rect(x, y, h.dialog_area));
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
            reading.focus_visual = false;
            dialog.body_scroll = 0;
        } else {
            let Some(state) = self.user_question_state.as_mut() else {
                return false;
            };
            state.plan_reading.show_changes = !state.plan_reading.show_changes;
            state.plan_reading.current = Default::default();
            state.plan_reading.focus_rating = false;
            state.plan_reading.focus_visual = false;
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
        self.cancel_plan_visual_for_question(&q);
        self.splitting = Some(q.key.clone());
        let base = self.state_dir.clone();
        let plan_sync_clients = self.tracker_plan_sync_clients();
        tokio::task::spawn_blocking(move || {
            let result = crate::task_runner::plan_subtasks::approve(&base, request)
                .map_err(|e| format!("{e:#}"));
            let approved = result.is_ok();
            let recovery = if approved {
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
            if approved
                && let Some(clients) = plan_sync_clients
                && let Some(message) =
                    TuiApp::run_tracker_plan_sync_message(&base, q.task_id, &clients)
            {
                let _ = tx.send(TuiMessage::Backlog(message));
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
        if key.kind != KeyEventKind::Press {
            return false;
        }
        let editing = !preview && self.plan_approval_feedback.is_some();
        let mods = key.modifiers - KeyModifiers::SHIFT;
        let (visual_is_ready, visual_is_loading) = self.active_plan_visual_flags(preview);
        {
            let Some(r) = self.plan_state_mut(preview) else {
                return false;
            };
            if r.editor.picker_key(key) {
                return true;
            }
            if matches!(key.code, KeyCode::Tab | KeyCode::BackTab) {
                if r.visual_expanded && (r.plan_collapsed || r.visual_compact || visual_is_ready) {
                    r.close_visual_summary();
                    self.clear_dialog_body_selection();
                    return true;
                }
                if !r.visual_expanded && !editing && r.hit.is_none() && visual_is_ready {
                    r.open_visual_summary_focused();
                    self.clear_dialog_body_selection();
                    return true;
                }
                if r.visual_expanded
                    && !r.plan_collapsed
                    && !r.visual_compact
                    && r.visual_hit.is_some()
                    && !visual_is_loading
                {
                    r.focus_visual = !r.focus_visual;
                    r.focus_rating = false;
                    self.clear_dialog_body_selection();
                    return true;
                }
            }
        }
        let visual_focus_action = self.plan_state_mut(preview).and_then(|r| {
            if !r.focus_visual || key.code == KeyCode::Esc {
                return None;
            }
            let page = r
                .visual_hit
                .as_ref()
                .map_or(1, |h| h.viewport_height.max(1) as isize);
            let viewport = r
                .visual_hit
                .as_ref()
                .map_or(0, |h| usize::from(h.viewport_height));
            let scroll = r.visual_scroll;
            if mods.is_empty() {
                match key.code {
                    KeyCode::Up => {
                        r.visual_scroll_by(-1);
                        return Some(VisualFocusKeyAction::Handled);
                    }
                    KeyCode::Down => {
                        r.visual_scroll_by(1);
                        return Some(VisualFocusKeyAction::Handled);
                    }
                    KeyCode::PageUp => {
                        r.visual_scroll_by(-page);
                        return Some(VisualFocusKeyAction::Handled);
                    }
                    KeyCode::PageDown => {
                        r.visual_scroll_by(page);
                        return Some(VisualFocusKeyAction::Handled);
                    }
                    KeyCode::Home => {
                        r.visual_scroll_by(isize::MIN);
                        return Some(VisualFocusKeyAction::Handled);
                    }
                    KeyCode::End => {
                        r.visual_scroll_by(isize::MAX);
                        return Some(VisualFocusKeyAction::Handled);
                    }
                    KeyCode::Char('o' | 'O') | KeyCode::Enter => {
                        let visible_end = scroll.saturating_add(viewport.max(1));
                        let target = r
                            .visual_diagram_targets
                            .iter()
                            .find(|target| {
                                target.row_end > scroll && target.row_start < visible_end
                            })
                            .or_else(|| r.visual_diagram_targets.first())
                            .cloned();
                        return Some(match target {
                            Some(target) => {
                                VisualFocusKeyAction::OpenDiagram(target.source, target.digest)
                            }
                            None => VisualFocusKeyAction::Handled,
                        });
                    }
                    KeyCode::Char(c @ ('1' | '2' | '3')) => {
                        let index = usize::from((c as u8) - b'1');
                        let target = r.visual_diagram_targets.get(index).cloned();
                        return Some(match target {
                            Some(target) => {
                                VisualFocusKeyAction::OpenDiagram(target.source, target.digest)
                            }
                            None => VisualFocusKeyAction::Handled,
                        });
                    }
                    KeyCode::Char('r' | 'R') => {
                        return Some(VisualFocusKeyAction::Rerun);
                    }
                    _ => {}
                }
            }
            Some(VisualFocusKeyAction::SelectionKey)
        });
        if let Some(action) = visual_focus_action {
            match action {
                VisualFocusKeyAction::Handled => {}
                VisualFocusKeyAction::OpenDiagram(source, digest) => {
                    self.open_registered_image(source, Some(digest));
                }
                VisualFocusKeyAction::Rerun => {
                    let can_rerun = self
                        .active_plan_visual_key(preview)
                        .and_then(|key| self.plan_visuals.get(&key))
                        .is_some_and(|state| !state.is_loading());
                    if can_rerun {
                        self.trigger_plan_visual_summary(preview, true);
                    }
                }
                VisualFocusKeyAction::SelectionKey => {
                    self.handle_dialog_body_selection_key(key);
                }
            }
            return true;
        }
        let Some(r) = self.plan_state_mut(preview) else {
            return false;
        };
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
            let visible = if r.compact {
                r.focus_rating
            } else {
                r.expanded
            };
            let clear_selection = !visible || r.focus_rating;
            if !visible {
                r.toggle();
            }
            if clear_selection {
                self.clear_dialog_body_selection();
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

enum VisualFocusKeyAction {
    Handled,
    OpenDiagram(image_history::display::OriginalRef, String),
    Rerun,
    SelectionKey,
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
            markdown_digest: String::new(),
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
