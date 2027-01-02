use super::*;

const OPEN_DOCTOR_BUTTON: &str = "[ Open Doctor ]";
const WARNING_CLOSE_BUTTON: &str = "[ Close ]";
const WARNING_CLOSE_COMPACT_BUTTON: &str = "[x]";
const DOCTOR_CRASH_DELETE_BUTTON: &str = "[ Delete ]";
const FOOTER_IDLE_RECLAIMABLE_BYTES_THRESHOLD: u64 = 50 * 1024 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PanelWarningKind {
    Plain,
    Queue,
    Crash,
}

struct PanelWarning<'a> {
    source: WarningSource,
    message: std::borrow::Cow<'a, str>,
    kind: PanelWarningKind,
    provider_check: Option<ProviderCheckKey>,
}

#[derive(Debug, Clone, Copy)]
struct VisibleTaskCardDialogResolution {
    owner: TaskCardDialogOwner,
    indicator_task_id: Option<Uuid>,
}

#[derive(Debug, Clone, Copy)]
enum TaskCardDialogResolveTarget {
    Task {
        task_id: Uuid,
        indicator_task_id: Option<Uuid>,
        grouped_only: bool,
    },
    Selection(TaskCardSelection),
}

impl PanelWarning<'_> {
    fn identity(&self) -> WarningIdentity {
        WarningIdentity {
            source: self.source,
            message: self.message.clone().into_owned(),
            provider_check: self.provider_check,
        }
    }
}

fn panel_warning<'a>(
    source: WarningSource,
    message: Option<&'a str>,
    kind: PanelWarningKind,
) -> Option<PanelWarning<'a>> {
    message.map(|message| PanelWarning {
        source,
        message: std::borrow::Cow::Borrowed(message),
        kind,
        provider_check: None,
    })
}

fn provider_check_warning(key: ProviderCheckKey, message: String) -> PanelWarning<'static> {
    PanelWarning {
        source: WarningSource::ProviderHealth,
        message: std::borrow::Cow::Owned(message),
        kind: PanelWarningKind::Plain,
        provider_check: Some(key),
    }
}

fn push_panel_warning<'a>(warnings: &mut Vec<PanelWarning<'a>>, warning: Option<PanelWarning<'a>>) {
    if let Some(warning) = warning {
        warnings.push(warning);
    }
}

fn queue_warning_parts(warning: &str) -> (&str, String, &str) {
    let prefix = ["⚠ ", "! ", "\u{f071} "]
        .into_iter()
        .find(|icon| warning.starts_with(icon))
        .unwrap_or("");
    let message = &warning[prefix.len()..];
    let end = message
        .match_indices(' ')
        .nth(1)
        .map_or(message.len(), |(index, _)| index);
    let (label, rest) = message.split_at(end);
    (prefix, format!("[ {label} ]"), rest)
}

#[derive(Debug, Clone)]
struct FooterRenderedField {
    view: LimitsView,
    field: FooterField,
    spans: Vec<Span<'static>>,
}

fn fit_agy_entries(
    entries: &[Line<'static>],
    available: u16,
    separator: u16,
    muted: Style,
) -> Vec<Line<'static>> {
    let mut remaining = usize::from(available);
    let gap = usize::from(separator);
    let total: usize =
        entries.iter().map(Line::width).sum::<usize>() + gap * entries.len().saturating_sub(1);
    if total <= remaining {
        return entries.to_vec();
    }
    let mut hidden = entries.len();
    let mut visible = Vec::new();
    for entry in entries {
        let width = entry.width() + gap;
        if width + format!("Agy +{}", hidden - 1).len() <= remaining {
            remaining -= width;
            visible.push(entry.clone());
            hidden -= 1;
        }
    }
    visible.push(Line::from(Span::styled(format!("Agy +{hidden}"), muted)));
    visible
}

fn footer_fields_width(fields: &[FooterRenderedField], separator: u16) -> u16 {
    fields
        .iter()
        .map(|f| spans_width(&f.spans))
        .reduce(|a, b| a.saturating_add(separator).saturating_add(b))
        .unwrap_or_default()
}

fn trim_footer_fields(fields: &mut Vec<FooterRenderedField>, mut remaining: u16, separator: u16) {
    fields.retain_mut(|field| {
        if remaining == 0 {
            return false;
        }
        let width = spans_width(&field.spans);
        if width > remaining {
            field.spans = truncate_spans_to_width(std::mem::take(&mut field.spans), remaining);
        }
        remaining = remaining.saturating_sub(width.saturating_add(separator));
        true
    });
}

pub(in crate::tui) fn section_header(text: &'static str) -> Line<'static> {
    Line::from(Span::styled(
        text,
        Style::default().add_modifier(Modifier::BOLD),
    ))
}

fn harness_limits_overlay_width(lines: &[Line<'_>], terminal_width: u16) -> u16 {
    if terminal_width == 0 {
        return 0;
    }
    let max_width = terminal_width.clamp(1, 92);
    let min_width = 32.min(max_width);
    let content_width = lines
        .iter()
        .map(Line::width)
        .max()
        .unwrap_or(20)
        .min(usize::from(u16::MAX)) as u16;
    content_width.saturating_add(2).clamp(min_width, max_width)
}

fn harness_limits_overlay_height(visual_row_count: usize, terminal_height: u16) -> u16 {
    if terminal_height == 0 {
        return 0;
    }
    let content_height = visual_row_count.max(1).min(usize::from(u16::MAX)) as u16;
    content_height.saturating_add(2).min(terminal_height.max(1))
}

pub(in crate::tui) fn push_doctor_status(
    lines: &mut Vec<Line<'static>>,
    name: &str,
    available: bool,
    version: Option<&str>,
    path: Option<&str>,
    palette: ThemePalette,
) {
    let (status, status_color) = if available {
        ("ok      ", palette.success)
    } else if path.is_some() {
        ("check   ", palette.warning)
    } else {
        ("missing ", palette.error)
    };
    lines.push(Line::from(vec![
        Span::styled(status, Style::default().fg(status_color)),
        Span::raw(format!("{name:12} {}", version.unwrap_or("-"))),
    ]));
    if let Some(path) = path {
        lines.push(Line::from(format!("             path: {path}")));
    }
}

impl TuiApp {
    fn finish_plan_selection(
        &mut self,
        target: DialogBodySelectionTarget,
        mut reading: DialogReading,
        selection: Option<DialogBodySelectionState>,
        rating: Option<(Rect, usize, usize)>,
        lower: Option<(Rect, usize, usize)>,
    ) {
        if let Some((area, scroll, rows)) = rating.or(lower) {
            if rating.is_none() {
                if matches!(
                    target,
                    DialogBodySelectionTarget::Rating(_)
                        | DialogBodySelectionTarget::VisualSummary(_)
                ) {
                    // Resizing to a single dialog returned focus to the plan.
                    self.clear_dialog_body_selection();
                    return;
                }
                reading.rendered = scroll;
                self.dialog_reading = Some((target.clone(), reading));
            }
            self.dialog_body_selection = selection;
            self.sync_dialog_body_selection_geometry(target, area, scroll, rows);
        } else {
            self.clear_dialog_body_selection_target(&target);
        }
    }

    pub(in crate::tui) fn render(&mut self, frame: &mut Frame<'_>) {
        self.images.begin(self.icon_mode);
        self.render_content(frame);
        self.images
            .start_pending(&self.state_dir, self.runtime_tx.as_ref());
        self.images.finish(frame);
        if let Some(press) = &self.mouse.image_press
            && !self.image_press_valid(press)
        {
            self.mouse.image_press = None;
        }
    }

    fn render_content(&mut self, frame: &mut Frame<'_>) {
        if self.theme_preview_active
            && !matches!(self.settings.popover, Some(SettingsPopover::Theme { .. }))
        {
            self.restore_committed_theme();
        }
        self.tree.hit = None;
        self.tree.anchor = None;
        self.notifications.pause(Instant::now());
        self.prune_explanations();
        self.prune_stale_plan_visuals();
        self.finish_commit_generation_for_frame();
        self.reset_cursor_target();
        let root = frame.area();
        if self.palette.background != Color::Reset || self.palette.text != Color::Reset {
            frame
                .buffer_mut()
                .set_style(root, self.palette.surface_style());
        }
        self.dismiss_superseded_subtask_details();
        self.dismiss_superseded_dashboard_progress_dialog();
        self.sync_modal_dialog_reveal_override();
        let run_dialog = self.resolve_visible_task_card_dialog();
        if let Some(resolution) = run_dialog {
            self.select_task_card_in_scope(resolution.owner.scope, resolution.owner.selection);
        }
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Min(3), Constraint::Length(FOOTER_HEIGHT)])
            .split(root);

        self.render_shell(frame, chunks[0]);
        self.record_explorer_trace_frame(frame);
        self.sync_dashboard_card_text_selection_with_layout();
        self.render_footer(frame, chunks[1]);
        if self.tree.open {
            self.tree.render(frame, self.palette);
            return;
        }
        self.render_recovery_picker(frame, chunks[0]);
        if !self.notice_obstructed() && self.render_notice_details(frame) {
            return;
        }
        if self.opencode_view.is_some()
            && self.select_visible_modal_dialog().is_none()
            && let Some(view) = &mut self.opencode_view
        {
            view.render(frame, self.palette);
            return;
        }
        let run_dialog_anchor = run_dialog.and_then(|resolution| {
            let mut anchor = self.dialog_anchor_for_task_card(
                resolution.owner.scope,
                resolution.owner.selection,
                frame,
            )?;
            anchor.subtask_indicator = resolution.indicator_task_id.and_then(|task_id| {
                if resolution.owner.scope != TaskDetailHitScope::Dashboard {
                    return None;
                }
                self.dialog_subtask_indicator_for_selection(resolution.owner.selection, task_id)
            });
            Some(anchor)
        });
        let modal_dialogs_visible = self.modal_dialogs_visible();
        if self.pending_modal_dialog_count() > 0 && !modal_dialogs_visible {
            self.clear_visible_non_question_modal();
            self.stash_current_user_question_state();
            self.user_question_state = None;
            self.clear_dialog_button_focus();
            self.clear_dialog_body_selection();
        }
        let visible_modal_dialog = self.select_visible_modal_dialog();
        if self.check_subtasks() {
            self.set_cursor_target(None);
            self.render_subtasks(frame, root);
            return;
        }
        if matches!(
            visible_modal_dialog,
            Some(VisibleModalDialog::ProtectedUserQuestion)
        ) && let Some(question) = self.pending_user_question_dialog()
        {
            self.clear_transient_overlays();
            let selection_target = self
                .ensure_user_question_state(&question)
                .plan_reading
                .target(approval_body_selection_target(&question));
            let mut reading = self
                .dialog_reading
                .as_ref()
                .filter(|(target, _)| target == &selection_target)
                .map(|(_, reading)| *reading)
                .unwrap_or_default();
            let mut dialog_selection = self
                .dialog_body_selection
                .as_ref()
                .filter(|selection| selection.target == selection_target)
                .cloned();
            let feedback = self
                .plan_approval_feedback
                .as_ref()
                .filter(|feedback| feedback.key == question.key)
                .map(|feedback| feedback.edit.clone());
            let has_active_tasks = !self.active_tasks.is_empty();
            let focused_approval_button =
                self.focused_approval_button_for_question(&question, feedback.is_none());
            if focused_approval_button.is_none() {
                self.clear_dialog_button_focus();
            }
            let dialog_anchor =
                self.dialog_anchor_for_user_question(&question, frame, run_dialog_anchor);
            let palette = self.palette;
            let icon_mode = self.icon_mode;
            let plan_visual = plan_visual::plan_visual_key_for_question(&question)
                .and_then(|key| self.plan_visuals.get(&key))
                .map(|state| PlanVisualRenderCtx {
                    state,
                    state_dir: &self.state_dir,
                });
            let hits = render_user_question_dialog(
                frame,
                root,
                &question,
                UserQuestionDialogRenderOptions {
                    panel: question
                        .explain_id()
                        .filter(|_| !self.user_question_submission_pending_for(&question.key))
                        .map(|id| self.explanations.entry(id).or_default()),
                    images: Some(&mut self.images),
                    state_dir: Some(self.state_dir.as_path()),
                    plan_visual,
                    feedback: feedback.as_ref(),
                    state: self.user_question_state.as_mut(),
                    reading: &mut reading,
                    selection: dialog_selection.as_mut(),
                    has_active_tasks,
                    palette,
                    icon_mode,
                    anchor: dialog_anchor,
                    focused_approval_button,
                },
            );
            self.set_cursor_target(hits.cursor_target);
            self.layout.approval_button_hits = hits.approval_buttons;
            self.layout.approval_body_hit = hits.approval_body;
            self.layout.model_picker = hits.model_picker;
            self.layout.details_toggle_hit = hits.details_toggle;
            self.layout.user_question_option_hits = hits.option_hits;
            self.layout.explanation_hit = hits.explanation;
            self.layout.question_region_hit = hits.question_region;
            self.layout.displayed_acp_request = question.acp_request_token().map(str::to_owned);
            self.layout.displayed_conflict_review = question.conflict_review();
            self.layout
                .displayed_question_path
                .clone_from(&question.question_path);
            self.finish_plan_selection(
                selection_target,
                reading,
                dialog_selection,
                self.user_question_state
                    .as_ref()
                    .and_then(|s| s.plan_reading.focused_hit()),
                self.layout
                    .approval_body_hit
                    .as_ref()
                    .map(|hit| (hit.text_area, hit.scroll, hit.wrapped_row_count)),
            );
            return;
        } else if self.protected_user_question_key.is_some() {
            self.protected_user_question_key = None;
        }
        if self.onboarding.is_some() {
            self.set_cursor_target(None);
            self.clear_visible_non_question_modal();
            self.clear_transient_overlays();
            self.clear_dialog_body_selection();
            self.render_onboarding(frame, root);
            return;
        }
        if matches!(visible_modal_dialog, Some(VisibleModalDialog::Confirmation))
            && self.confirmation.is_some()
        {
            self.set_cursor_target(None);
            self.clear_dialog_body_selection();
            let message = self
                .confirmation
                .as_ref()
                .map(|(message, _)| message.clone())
                .expect("confirmation existed");
            self.clear_transient_overlays();
            let focused_button = self.focused_confirmation_button(&message);
            let confirmation_anchor = if self
                .confirmation
                .as_ref()
                .is_some_and(|(_, action)| matches!(action, ConfirmAction::PruneIdleWorktrees))
            {
                self.dialog_anchor_for_worktree_footer(frame)
            } else {
                run_dialog_anchor
            };
            let confirm_label = match &self.confirmation {
                Some((_, ConfirmAction::ReplaceGlobalDefaults)) => {
                    ConfirmationConfirmLabel::Replace
                }
                Some((_, ConfirmAction::StartTrackerBacklogAnyway { .. })) => {
                    ConfirmationConfirmLabel::StartAnyway
                }
                _ => ConfirmationConfirmLabel::Confirm,
            };
            self.layout.confirmation_button_hits = render_confirmation(
                frame,
                root,
                &message,
                ConfirmationRenderOptions {
                    confirm_label,
                    focused_button,
                    palette: self.palette,
                    icon_mode: self.icon_mode,
                    anchor: confirmation_anchor,
                    positions: Some(&mut self.confirmation_rows),
                    message_scroll: Some(&mut self.confirmation_scroll),
                },
            );
            return;
        } else if matches!(visible_modal_dialog, Some(VisibleModalDialog::UserQuestion))
            && let Some(question) = self.pending_user_question_dialog()
        {
            self.clear_transient_overlays();
            self.protect_user_question_dialog(&question);
            let selection_target = self
                .ensure_user_question_state(&question)
                .plan_reading
                .target(approval_body_selection_target(&question));
            let mut reading = self
                .dialog_reading
                .as_ref()
                .filter(|(target, _)| target == &selection_target)
                .map(|(_, reading)| *reading)
                .unwrap_or_default();
            let mut dialog_selection = self
                .dialog_body_selection
                .as_ref()
                .filter(|selection| selection.target == selection_target)
                .cloned();
            let feedback = self
                .plan_approval_feedback
                .as_ref()
                .filter(|feedback| feedback.key == question.key)
                .map(|feedback| feedback.edit.clone());
            let has_active_tasks = !self.active_tasks.is_empty();
            let focused_approval_button =
                self.focused_approval_button_for_question(&question, feedback.is_none());
            if focused_approval_button.is_none() {
                self.clear_dialog_button_focus();
            }
            let dialog_anchor =
                self.dialog_anchor_for_user_question(&question, frame, run_dialog_anchor);
            let palette = self.palette;
            let icon_mode = self.icon_mode;
            let plan_visual = plan_visual::plan_visual_key_for_question(&question)
                .and_then(|key| self.plan_visuals.get(&key))
                .map(|state| PlanVisualRenderCtx {
                    state,
                    state_dir: &self.state_dir,
                });
            let hits = render_user_question_dialog(
                frame,
                root,
                &question,
                UserQuestionDialogRenderOptions {
                    panel: question
                        .explain_id()
                        .filter(|_| !self.user_question_submission_pending_for(&question.key))
                        .map(|id| self.explanations.entry(id).or_default()),
                    images: Some(&mut self.images),
                    state_dir: Some(self.state_dir.as_path()),
                    plan_visual,
                    feedback: feedback.as_ref(),
                    state: self.user_question_state.as_mut(),
                    reading: &mut reading,
                    selection: dialog_selection.as_mut(),
                    has_active_tasks,
                    palette,
                    icon_mode,
                    anchor: dialog_anchor,
                    focused_approval_button,
                },
            );
            self.set_cursor_target(hits.cursor_target);
            self.layout.approval_button_hits = hits.approval_buttons;
            self.layout.approval_body_hit = hits.approval_body;
            self.layout.model_picker = hits.model_picker;
            self.layout.details_toggle_hit = hits.details_toggle;
            self.layout.user_question_option_hits = hits.option_hits;
            self.layout.explanation_hit = hits.explanation;
            self.layout.question_region_hit = hits.question_region;
            self.layout.displayed_acp_request = question.acp_request_token().map(str::to_owned);
            self.layout.displayed_conflict_review = question.conflict_review();
            self.layout
                .displayed_question_path
                .clone_from(&question.question_path);
            self.finish_plan_selection(
                selection_target,
                reading,
                dialog_selection,
                self.user_question_state
                    .as_ref()
                    .and_then(|s| s.plan_reading.focused_hit()),
                self.layout
                    .approval_body_hit
                    .as_ref()
                    .map(|hit| (hit.text_area, hit.scroll, hit.wrapped_row_count)),
            );
            return;
        } else if matches!(visible_modal_dialog, Some(VisibleModalDialog::StepFailure))
            && self.pending_step_failure_dialog().is_some()
        {
            self.set_cursor_target(None);
            self.clear_transient_overlays();
            let focused_button = self.focused_step_failure_dialog_button();
            let selection_target = self
                .pending_step_failure_dialog()
                .map(step_failure_body_selection_target)
                .expect("failure dialog existed");
            let mut reading = self
                .dialog_reading
                .as_ref()
                .filter(|(target, _)| target == &selection_target)
                .map(|(_, reading)| *reading)
                .unwrap_or_default();
            let mut dialog_selection = self
                .dialog_body_selection
                .as_ref()
                .filter(|selection| selection.target == selection_target)
                .cloned();
            let palette = self.palette;
            let icon_mode = self.icon_mode;
            let hits = {
                let dialog = self
                    .pending_step_failure_dialog_mut()
                    .expect("failure dialog existed");
                render_step_failure_dialog(
                    frame,
                    root,
                    dialog,
                    StepFailureDialogRenderOptions {
                        focused_button,
                        reading: &mut reading,
                        selection: dialog_selection.as_mut(),
                        palette,
                        icon_mode,
                        anchor: run_dialog_anchor,
                    },
                )
            };
            self.layout.step_failure_button_hits = hits.buttons;
            self.layout.step_failure_body_hit = hits.body;
            if let Some(hit) = self.layout.step_failure_body_hit.as_ref() {
                reading.rendered = hit.scroll;
                self.dialog_reading = Some((selection_target.clone(), reading));
                self.dialog_body_selection = dialog_selection;
                self.sync_dialog_body_selection_geometry(
                    selection_target,
                    hit.text_area,
                    hit.scroll,
                    hit.row_count,
                );
            } else {
                self.clear_dialog_body_selection_target(&selection_target);
            }
            return;
        } else if matches!(
            visible_modal_dialog,
            Some(VisibleModalDialog::FeatureSuggestions)
        ) && self.pending_feature_suggestions_dialog().is_some()
        {
            self.set_cursor_target(None);
            self.clear_transient_overlays();
            let palette = self.palette;
            let icon_mode = self.icon_mode;
            let mut reading = std::mem::take(&mut self.card_reading);
            let mut images = std::mem::take(&mut self.images);
            let hits = {
                let dialog = self
                    .pending_feature_suggestions_dialog_mut()
                    .expect("feature suggestions dialog existed");
                render_feature_suggestions_dialog(
                    frame,
                    root,
                    dialog,
                    &mut reading,
                    &mut images,
                    run_dialog_anchor.as_ref(),
                    palette,
                    icon_mode,
                )
            };
            self.images = images;
            self.card_reading = reading;
            self.layout.feature_suggestion_filter_all_hit = hits.filter_all;
            self.layout.feature_suggestion_filter_sourced_hit = hits.filter_sourced;
            self.layout.feature_suggestion_add_all_hit = hits.add_all;
            self.layout.feature_suggestion_list_area = hits.list_area;
            self.layout.feature_suggestion_detail_area = hits.detail_area;
            self.layout.feature_suggestions_layout_info = hits.info;
            self.layout.feature_suggestion_row_hits = hits.rows;
            self.layout.feature_suggestion_add_hits = hits.adds;
            self.layout.feature_suggestions_body_hit = hits.body;
            return;
        } else if matches!(
            visible_modal_dialog,
            Some(VisibleModalDialog::AuditFindings)
        ) && self.pending_audit_findings_dialog().is_some()
        {
            self.set_cursor_target(None);
            self.clear_transient_overlays();
            let palette = self.palette;
            let icon_mode = self.icon_mode;
            let mut reading = std::mem::take(&mut self.card_reading);
            let mut images = std::mem::take(&mut self.images);
            let hits = {
                let dialog = self
                    .pending_audit_findings_dialog_mut()
                    .expect("audit findings dialog existed");
                render_audit_findings_dialog(
                    frame,
                    root,
                    dialog,
                    &mut reading,
                    &mut images,
                    run_dialog_anchor.as_ref(),
                    palette,
                    icon_mode,
                )
            };
            self.images = images;
            self.card_reading = reading;
            self.layout.audit_finding_row_hits = hits.rows;
            self.layout.audit_finding_action_hits = hits.actions;
            self.layout.audit_findings_body_hit = hits.body;
            return;
        } else if matches!(
            visible_modal_dialog,
            Some(VisibleModalDialog::CompletionResult)
        ) && self.pending_completion_result_dialog().is_some()
        {
            self.set_cursor_target(None);
            self.clear_transient_overlays();
            let focused_button = self.focused_completion_result_dialog_button();
            let selection_target = self
                .pending_completion_result_dialog()
                .map(|d| {
                    d.plan_reading
                        .target(completion_result_body_selection_target(d))
                })
                .expect("completion dialog existed");
            let mut reading = self
                .dialog_reading
                .as_ref()
                .filter(|(target, _)| target == &selection_target)
                .map(|(_, reading)| *reading)
                .unwrap_or_default();
            let mut dialog_selection = self
                .dialog_body_selection
                .as_ref()
                .filter(|selection| selection.target == selection_target)
                .cloned();
            let palette = self.palette;
            let icon_mode = self.icon_mode;
            let mut images = std::mem::take(&mut self.images);
            let dialog_index = self
                .active_completion_result_dialog_index()
                .expect("completion dialog existed");
            let plan_visual_key = plan_visual::plan_visual_key_for_completion(
                &self.completion_result_dialogs[dialog_index],
            );
            let plan_visual = plan_visual_key
                .and_then(|key| self.plan_visuals.get(&key))
                .map(|state| PlanVisualRenderCtx {
                    state,
                    state_dir: &self.state_dir,
                });
            let hits = {
                let dialog = &mut self.completion_result_dialogs[dialog_index];
                render_completion_result_dialog(
                    frame,
                    root,
                    dialog,
                    CompletionResultDialogRenderOptions {
                        images: Some(&mut images),
                        plan_visual,
                        focused_button,
                        reading: &mut reading,
                        selection: dialog_selection.as_mut(),
                        palette,
                        icon_mode,
                        anchor: run_dialog_anchor,
                    },
                )
            };
            self.images = images;
            self.layout.completion_result_button_hits = hits.buttons;
            self.layout.completion_result_body_hit = hits.body;
            self.finish_plan_selection(
                selection_target,
                reading,
                dialog_selection,
                self.pending_completion_result_dialog()
                    .and_then(|s| s.plan_reading.focused_hit()),
                self.layout
                    .completion_result_body_hit
                    .as_ref()
                    .map(|hit| (hit.text_area, hit.scroll, hit.row_count)),
            );
            return;
        }
        self.dismiss_superseded_subtask_details();
        if self.subtask_details.is_some() {
            let anchor = self
                .subtask_details
                .as_ref()
                .and_then(|dialog| self.dialog_anchor_for_subtask_details(dialog, frame));
            if self.render_subtask_details(frame, root, anchor) {
                return;
            }
        }
        if self.dashboard_progress_dialog.is_some()
            && self.render_dashboard_progress_dialog(frame, root)
        {
            return;
        }
        if self.active_codex_session_has_pending_request()
            || self.non_footer_transient_overlay_open()
        {
            self.harness_limits_overlay = None;
        }

        self.render_progress_dialog(frame, root);
        if self.git_view.menu.is_some() {
            self.set_cursor_target(None);
            self.render_git_menu(frame, root);
        }
        if self.command_palette.is_some() {
            self.set_cursor_target(None);
            self.render_command_palette(frame, root);
        }
        if self.task_label_editor.is_some() {
            self.render_task_label_editor(frame, root);
        }
        if self.review_picker.is_some() {
            self.set_cursor_target(None);
            self.render_review(frame, root);
        }
        if self.ui_preview_picker.is_some() {
            self.set_cursor_target(None);
            self.render_ui_preview_picker(frame, root);
        }
        if self.branch_picker.is_some() {
            self.set_cursor_target(None);
            self.render_branch_picker(frame, root);
        }
        self.layout.project_picker_area = None;
        self.layout.project_picker_row_hits.clear();
        if self.project_picker.is_some()
            && !self.project_picker_suppressed()
            && self.branch_picker.is_none()
        {
            self.set_cursor_target(None);
            self.render_project_picker(frame, root);
        }
        if self.settings.popover.is_some() {
            self.set_cursor_target(None);
            self.render_settings_popover(frame, root);
        }
        if self.prompt_confirmation_open() {
            self.set_cursor_target(None);
            self.render_prompt_confirmation_modal(frame, root);
        }
        if self.charts.picker.is_some() {
            self.set_cursor_target(None);
            self.render_charts_picker(frame, root);
        }
        if self.composer.popover.is_some() {
            self.set_cursor_target(None);
            self.render_composer_popover(frame, root);
        }
        if self.composer.slash_completion.is_some() {
            self.set_cursor_target(None);
            self.render_composer_slash_commands(frame, root);
        }
        if self.composer.file_completion.is_some() {
            self.set_cursor_target(None);
            self.render_composer_file_mentions(frame, root);
        }
        if self.harness_limits_overlay.is_some() {
            self.set_cursor_target(None);
            self.render_harness_limits_overlay(frame, root);
        }
        self.stash_current_user_question_state();
        self.user_question_state = None;
        self.clear_dialog_button_focus();
        self.clear_dialog_body_selection();
    }

    pub(in crate::tui) fn notice_obstructed(&self) -> bool {
        self.composer.slash_completion.is_some() || self.obstructed_except_slash()
    }

    pub(in crate::tui) fn obstructed_except_slash(&self) -> bool {
        self.non_footer_overlay_except_slash()
            || self.harness_limits_overlay.is_some()
            || self.onboarding.is_some()
            || self.opencode_view.is_some()
            || self.recovery_picker.is_some()
            || self.current_visible_modal_dialog().is_some()
            || self.pending_quit.is_some()
    }
    pub(in crate::tui) fn non_footer_transient_overlay_open(&self) -> bool {
        self.composer.slash_completion.is_some() || self.non_footer_overlay_except_slash()
    }

    fn non_footer_overlay_except_slash(&self) -> bool {
        self.subtask_details.is_some()
            || self.dashboard_progress_dialog.is_some()
            || self.other_overlay_except_slash()
    }

    pub(super) fn other_non_footer_overlay_open(&self) -> bool {
        self.composer.slash_completion.is_some() || self.other_overlay_except_slash()
    }

    fn other_overlay_except_slash(&self) -> bool {
        self.progress_dialog.is_some()
            || self.git_view.menu.is_some()
            || self.command_palette.is_some()
            || self.task_label_editor.is_some()
            || self.review_picker.is_some()
            || self.ui_preview_picker.is_some()
            || self.branch_picker.is_some()
            || self.project_picker.is_some()
            || self.settings.popover.is_some()
            || self.prompt_confirmation_open()
            || self.charts.picker.is_some()
            || self.composer.popover.is_some()
            || self.composer.file_completion.is_some()
    }

    fn project_picker_suppressed(&self) -> bool {
        self.modal_dialogs_visible()
            || self.onboarding.is_some()
            || self.subtask_details.is_some()
            || self.dashboard_progress_dialog.is_some()
            || self.opencode_view.is_some()
            || self.progress_dialog.is_some()
            || self.command_palette.is_some()
            || self.task_label_editor.is_some()
            || self.review_picker.is_some()
            || self.ui_preview_picker.is_some()
            || self.branch_picker.is_some()
            || self.settings.popover.is_some()
            || self.prompt_confirmation_open()
            || self.charts.picker.is_some()
            || self.composer.popover.is_some()
            || self.composer.slash_completion.is_some()
            || self.composer.file_completion.is_some()
            || self.harness_limits_overlay.is_some()
    }

    pub(in crate::tui) fn visible_dashboard_user_question_dialog_owner(
        &self,
    ) -> Option<TaskCardSelection> {
        match self.current_visible_modal_dialog()? {
            VisibleModalDialog::ProtectedUserQuestion => self
                .protected_user_question_dialog()
                .and_then(|question| self.task_card_selection_for_task_id(question.task_id)),
            VisibleModalDialog::UserQuestion => self
                .pending_unprotected_user_question_dialog()
                .and_then(|question| self.task_card_selection_for_task_id(question.task_id)),
            VisibleModalDialog::Confirmation
            | VisibleModalDialog::StepFailure
            | VisibleModalDialog::CompletionResult
            | VisibleModalDialog::FeatureSuggestions
            | VisibleModalDialog::AuditFindings => None,
        }
    }

    pub(in crate::tui) fn visible_task_card_dialog_owner(&mut self) -> Option<TaskCardDialogOwner> {
        self.resolve_visible_task_card_dialog()
            .map(|resolution| resolution.owner)
    }

    fn resolve_visible_task_card_dialog(&mut self) -> Option<VisibleTaskCardDialogResolution> {
        if !self.modal_dialogs_visible() {
            return None;
        }
        if self.current_visible_modal_dialog() == Some(VisibleModalDialog::CompletionResult)
            && let Some(dialog) = self.pending_completion_result_dialog()
            && let Some(origin) = dialog.origin
        {
            if !self.task_card_selection_present_in_snapshot(origin.scope, origin.selection) {
                return None;
            }
            return Some(VisibleTaskCardDialogResolution {
                owner: origin,
                indicator_task_id: (origin.scope == TaskDetailHitScope::Dashboard)
                    .then_some(dialog.task_id),
            });
        }
        if let Some(resolution) = self.resolve_visible_dashboard_task_dialog() {
            return Some(resolution);
        }
        self.visible_archived_tasks_dialog_owner().map(|selection| {
            VisibleTaskCardDialogResolution {
                owner: TaskCardDialogOwner {
                    scope: TaskDetailHitScope::ArchivedTasks,
                    selection,
                },
                indicator_task_id: None,
            }
        })
    }

    fn resolve_visible_dashboard_task_dialog(&mut self) -> Option<VisibleTaskCardDialogResolution> {
        if !self.dashboard_visible_in_any_pane() {
            return None;
        }
        let target = self.visible_dashboard_task_dialog_target()?;
        match target {
            TaskCardDialogResolveTarget::Task {
                task_id,
                indicator_task_id,
                grouped_only,
            } => {
                let selection =
                    self.dashboard_task_card_dialog_resolution(task_id, grouped_only)?;
                Some(VisibleTaskCardDialogResolution {
                    owner: TaskCardDialogOwner {
                        scope: TaskDetailHitScope::Dashboard,
                        selection,
                    },
                    indicator_task_id,
                })
            }
            TaskCardDialogResolveTarget::Selection(selection) => {
                if !self.task_card_selection_present_in_snapshot(
                    TaskDetailHitScope::Dashboard,
                    selection,
                ) {
                    return None;
                }
                Some(VisibleTaskCardDialogResolution {
                    owner: TaskCardDialogOwner {
                        scope: TaskDetailHitScope::Dashboard,
                        selection,
                    },
                    indicator_task_id: None,
                })
            }
        }
    }

    fn visible_dashboard_task_dialog_target(&self) -> Option<TaskCardDialogResolveTarget> {
        match self.current_visible_modal_dialog()? {
            VisibleModalDialog::ProtectedUserQuestion => {
                let question = self.protected_user_question_dialog()?;
                if question.key.codex_session_identity().is_some() {
                    return None;
                }
                let task_id = question.task_id;
                Some(TaskCardDialogResolveTarget::Task {
                    task_id,
                    indicator_task_id: Some(task_id),
                    grouped_only: false,
                })
            }
            VisibleModalDialog::UserQuestion => {
                let question = self.pending_unprotected_user_question_dialog()?;
                if question.key.codex_session_identity().is_some() {
                    return None;
                }
                let task_id = question.task_id;
                Some(TaskCardDialogResolveTarget::Task {
                    task_id,
                    indicator_task_id: Some(task_id),
                    grouped_only: false,
                })
            }
            VisibleModalDialog::Confirmation => {
                let (_, action) = self.confirmation.as_ref()?;
                self.confirmation_dialog_target(action)
            }
            VisibleModalDialog::StepFailure => {
                let task_id = self.pending_step_failure_dialog()?.task_id;
                Some(TaskCardDialogResolveTarget::Task {
                    task_id,
                    indicator_task_id: Some(task_id),
                    grouped_only: false,
                })
            }
            VisibleModalDialog::CompletionResult => {
                let task_id = self.pending_completion_result_dialog()?.task_id;
                Some(TaskCardDialogResolveTarget::Task {
                    task_id,
                    indicator_task_id: Some(task_id),
                    grouped_only: false,
                })
            }
            VisibleModalDialog::FeatureSuggestions => {
                let task_id = self.pending_feature_suggestions_dialog()?.task_id;
                Some(TaskCardDialogResolveTarget::Task {
                    task_id,
                    indicator_task_id: Some(task_id),
                    grouped_only: false,
                })
            }
            VisibleModalDialog::AuditFindings => {
                let task_id = self.pending_audit_findings_dialog()?.summary_task_id;
                Some(TaskCardDialogResolveTarget::Task {
                    task_id,
                    indicator_task_id: Some(task_id),
                    grouped_only: false,
                })
            }
        }
    }

    fn confirmation_dialog_target(
        &self,
        action: &ConfirmAction,
    ) -> Option<TaskCardDialogResolveTarget> {
        let task_target = |task_id: Uuid, indicator_task_id: Option<Uuid>, grouped_only: bool| {
            TaskCardDialogResolveTarget::Task {
                task_id,
                indicator_task_id,
                grouped_only,
            }
        };
        match action {
            ConfirmAction::ViewImplementationDiffs { task_id, .. } => {
                Some(task_target(*task_id, Some(*task_id), true))
            }
            ConfirmAction::AddVisibleFeatureSuggestions { task_id } => {
                Some(task_target(*task_id, Some(*task_id), true))
            }
            ConfirmAction::BatchAuditFindings {
                summary_task_id, ..
            } => Some(task_target(*summary_task_id, Some(*summary_task_id), true)),
            ConfirmAction::RetryPlanChild { parent, result } => {
                Some(task_target(*parent, Some(result.id), false))
            }
            ConfirmAction::StopPlanChild { child, .. } => {
                Some(task_target(*child, Some(*child), false))
            }
            _ => {
                if let Some(session_id) = action.session_id_target() {
                    return Some(TaskCardDialogResolveTarget::Selection(
                        TaskCardSelection::Session(session_id),
                    ));
                }
                if let Some(task_id) = action.task_id_target() {
                    return Some(task_target(task_id, Some(task_id), false));
                }
                let task_key = action.task_key_target()?;
                if let Some(task_id) = self
                    .active_tasks
                    .get(&task_key)
                    .and_then(|active| active.task_id)
                {
                    return Some(task_target(task_id, Some(task_id), false));
                }
                self.active_tasks.contains_key(&task_key).then_some(
                    TaskCardDialogResolveTarget::Selection(TaskCardSelection::Active(task_key)),
                )
            }
        }
    }

    fn visible_archived_tasks_dialog_owner(&mut self) -> Option<TaskCardSelection> {
        if !self.archived_tasks_visible_in_any_pane() {
            return None;
        }
        let selection = match self.current_visible_modal_dialog()? {
            VisibleModalDialog::Confirmation => self
                .confirmation
                .as_ref()
                .and_then(|(_, action)| self.task_card_selection_for_confirmation(action)),
            VisibleModalDialog::StepFailure => self
                .pending_step_failure_dialog()
                .and_then(|dialog| self.task_card_selection_for_task_id(dialog.task_id)),
            VisibleModalDialog::ProtectedUserQuestion
            | VisibleModalDialog::UserQuestion
            | VisibleModalDialog::CompletionResult => None,
            VisibleModalDialog::FeatureSuggestions => self
                .pending_feature_suggestions_dialog()
                .and_then(|dialog| self.task_card_selection_for_task_id(dialog.task_id)),
            VisibleModalDialog::AuditFindings => self
                .pending_audit_findings_dialog()
                .and_then(|dialog| self.task_card_selection_for_task_id(dialog.summary_task_id)),
        }?;
        self.task_card_selection_present_in_frame_scope(
            TaskDetailHitScope::ArchivedTasks,
            selection,
        )
        .then_some(selection)
    }

    pub(in crate::tui) fn dashboard_visible_in_any_pane(&self) -> bool {
        self.core_view_visible_in_any_pane(MainView::Dashboard)
    }

    pub(in crate::tui) fn archived_tasks_visible_in_any_pane(&self) -> bool {
        self.core_view_visible_in_any_pane(MainView::ArchivedTasks)
    }

    pub(in crate::tui) fn core_view_visible_in_any_pane(&self, view: MainView) -> bool {
        self.pane_tree
            .active_tab_ids()
            .into_iter()
            .filter_map(|tab_id| self.tab_by_id(tab_id))
            .any(|tab| matches!(tab.kind, MainTabKind::Core(existing) if existing == view))
    }

    fn task_card_selection_for_confirmation(
        &self,
        action: &ConfirmAction,
    ) -> Option<TaskCardSelection> {
        if let Some(session_id) = action.session_id_target() {
            return Some(TaskCardSelection::Session(session_id));
        }
        if let Some(task_id) = action.task_id_target() {
            return self.task_card_selection_for_task_id(task_id);
        }
        let task_key = action.task_key_target()?;
        self.active_tasks
            .contains_key(&task_key)
            .then_some(TaskCardSelection::Active(task_key))
    }

    pub(super) fn task_card_selection_for_task_id(
        &self,
        task_id: Uuid,
    ) -> Option<TaskCardSelection> {
        if let Some((task_key, _)) = self
            .active_tasks
            .iter()
            .find(|(_, active)| active.task_id == Some(task_id))
        {
            return Some(TaskCardSelection::Active(*task_key));
        }
        self.recent_task(task_id)
            .map(|_| TaskCardSelection::Recent(task_id))
    }

    fn dialog_anchor_for_task_card(
        &self,
        scope: TaskDetailHitScope,
        owner: TaskCardSelection,
        frame: &mut Frame<'_>,
    ) -> Option<DialogAnchor> {
        let mut owner_hits = self
            .layout
            .main_content_hits
            .iter()
            .filter(|hit| {
                hit.scope == scope
                    && matches!(hit.kind, MainContentHitKind::DashboardCard(selection) if selection == owner)
            });
        let focused = owner_hits
            .clone()
            .find(|hit| hit.pane_id == self.active_pane_id && self.focus_pane == FocusPane::Main);
        let hit = focused.or_else(|| owner_hits.next())?;
        self.dialog_anchor_for_card_hit(hit, scope == TaskDetailHitScope::Dashboard, frame)
    }

    fn dialog_anchor_for_card_hit(
        &self,
        hit: &MainContentHit,
        ownership_arrow: bool,
        frame: &mut Frame<'_>,
    ) -> Option<DialogAnchor> {
        let card_area = hit.area;
        if card_area.width == 0 || card_area.height == 0 {
            return None;
        }
        let card_cell = &frame.buffer_mut()[(card_area.x, card_area.y)];
        Some(DialogAnchor {
            task_card: true,
            card_area,
            ownership_arrow,
            connector_style: Style::default()
                .fg(card_cell.fg)
                .add_modifier(Modifier::BOLD),
            subtask_indicator: None,
        })
    }

    fn dialog_anchor_for_subtask_details(
        &self,
        dialog: &SubtaskDetailsDialog,
        frame: &mut Frame<'_>,
    ) -> Option<DialogAnchor> {
        let hit = self.layout.main_content_hits.iter().find(|hit| {
            hit.pane_id == dialog.pane_id
                && hit.tab_id == dialog.tab_id
                && hit.scope == dialog.scope
                && matches!(
                    hit.kind,
                    MainContentHitKind::DashboardCard(selection)
                        if selection == dialog.parent_selection
                )
        })?;
        self.dialog_anchor_for_card_hit(hit, dialog.scope == TaskDetailHitScope::Dashboard, frame)
    }

    fn dialog_anchor_for_user_question(
        &self,
        question: &UserQuestionDialog,
        frame: &mut Frame<'_>,
        fallback: Option<DialogAnchor>,
    ) -> Option<DialogAnchor> {
        let Some((tab_id, _)) = question.key.codex_session_identity() else {
            return fallback;
        };
        let pane = self
            .layout
            .pane_hits
            .iter()
            .find(|hit| hit.tab_id == Some(tab_id))?;
        let card_area = pane.content;
        if card_area.width == 0 || card_area.height == 0 {
            return fallback;
        }
        let card_cell = &frame.buffer_mut()[(card_area.x, card_area.y)];
        Some(DialogAnchor {
            task_card: false,
            card_area,
            ownership_arrow: false,
            connector_style: Style::default()
                .fg(card_cell.fg)
                .add_modifier(Modifier::BOLD),
            subtask_indicator: None,
        })
    }

    fn dialog_anchor_for_worktree_footer(&self, frame: &mut Frame<'_>) -> Option<DialogAnchor> {
        let card_area = self.worktree_prune_confirmation_anchor?;
        if card_area.width == 0 || card_area.height == 0 {
            return None;
        }
        let root = frame.area();
        if card_area.x < root.x
            || card_area.y < root.y
            || card_area.x >= root.x.saturating_add(root.width)
            || card_area.y >= root.y.saturating_add(root.height)
        {
            return None;
        }
        let card_cell = &frame.buffer_mut()[(card_area.x, card_area.y)];
        Some(DialogAnchor {
            task_card: false,
            card_area,
            ownership_arrow: false,
            connector_style: Style::default()
                .fg(card_cell.fg)
                .add_modifier(Modifier::BOLD),
            subtask_indicator: None,
        })
    }

    pub(in crate::tui) fn render_shell(&mut self, frame: &mut Frame<'_>, area: Rect) {
        self.layout = UiLayout::default();
        self.reconcile_side_panel(area.width);
        if area.width == 0 {
            return;
        }

        let rail_width = ACTIVITY_RAIL_WIDTH.min(area.width);
        if area.width <= rail_width {
            self.render_activity_rail(frame, area);
            return;
        }

        let rail = Rect {
            x: area.x,
            y: area.y,
            width: rail_width,
            height: area.height,
        };
        self.render_activity_rail(frame, rail);

        let remaining = Rect {
            x: area.x.saturating_add(rail_width),
            y: area.y,
            width: area.width.saturating_sub(rail_width),
            height: area.height,
        };
        let side_width = self.effective_side_panel_width(remaining.width);
        if side_width > 0 {
            let chunks = Layout::default()
                .direction(Direction::Horizontal)
                .constraints([
                    Constraint::Length(side_width),
                    Constraint::Length(1),
                    Constraint::Min(12),
                ])
                .split(remaining);
            self.layout.side_panel = Some(chunks[0]);
            self.layout.side_splitter_x = Some(chunks[1].x);
            self.render_side_panel(frame, chunks[0]);
            self.render_main_area(frame, chunks[2]);
        } else {
            self.render_main_area(frame, remaining);
        }
    }

    pub(in crate::tui) fn render_activity_rail(&mut self, frame: &mut Frame<'_>, area: Rect) {
        self.layout.activity_rail = Some(area);
        self.layout.activity_rail_hits.clear();
        if area.width == 0 || area.height == 0 {
            return;
        }

        let mut lines = vec![Line::from(""); area.height as usize];
        for (offset, item) in activity_rail_slots(area.height) {
            lines[offset as usize] = self.activity_rail_line(item, area.width);
            self.layout.activity_rail_hits.push(ActivityRailHit {
                item,
                y: area.y.saturating_add(offset),
            });
        }

        frame.render_widget(
            Paragraph::new(lines).style(Style::default().fg(self.palette.muted)),
            area,
        );
    }

    fn activity_rail_line(&self, item: ActivityRailItem, width: u16) -> Line<'static> {
        let active_core_view = self.active_core_view();
        let active_main_view = active_core_view.filter(|view| {
            matches!(
                view,
                MainView::ArchivedTasks | MainView::Charts | MainView::Settings
            )
        });
        let side_panel_active = item
            .side_panel()
            .is_some_and(|panel| self.side_panel_visible && self.active_side_panel == panel);
        let main_view_active = active_main_view.is_some_and(|view| item.main_view() == Some(view));
        let active = if self.focus_pane == FocusPane::Side && self.side_panel_visible {
            side_panel_active
        } else if active_main_view.is_some() {
            main_view_active
        } else {
            side_panel_active
        };
        let indicator = if item.uses_left_column(self.icon_mode) {
            None
        } else {
            Some(match (active, self.icon_mode) {
                (false, _) => " ",
                (true, IconMode::Ascii) => "|",
                (true, _) => "▎",
            })
        };
        let foreground = if active {
            self.palette.accent
        } else {
            self.palette.muted
        };
        let icon = activity_icon(item, self.icon_mode);
        Line::from(Span::styled(
            align_activity_rail_icon(icon, indicator, width),
            Style::default().fg(foreground),
        ))
    }

    pub(in crate::tui) fn active_core_view(&self) -> Option<MainView> {
        self.active_pane_tab().and_then(|tab| match &tab.kind {
            MainTabKind::Core(view) => Some(*view),
            _ => None,
        })
    }

    pub(in crate::tui) fn render_main_area(&mut self, frame: &mut Frame<'_>, area: Rect) {
        let composer_height = if !self.global_composer_visible() {
            0
        } else if !self.composer_visible() {
            1
        } else {
            dynamic_composer_height_for_area(
                &self.composer,
                self.composer.mode,
                area.width,
                area.height,
                COMPOSER_CONTEXT_RESERVE_ROWS,
                1,
            )
        };
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Min(1), Constraint::Length(composer_height)])
            .split(area);
        self.layout.main_content = Some(chunks[0]);
        if composer_height == 0 {
            self.clear_composer_layout_hits();
        }
        self.render_panes(frame, chunks[0]);
        if composer_height > 0 {
            self.render_composer(frame, chunks[1]);
        }
    }

    pub(in crate::tui) fn render_pane_tab_strip(
        &mut self,
        frame: &mut Frame<'_>,
        pane: PaneLayout,
    ) {
        let area = pane.tab_strip;
        if area.width == 0 || area.height == 0 {
            return;
        }
        let (tab_scroll, titles) = self.visible_tab_scroll_and_titles_for_pane(pane, area.width);
        let mut spans = Vec::new();
        let mut x = area.x;
        if tab_scroll > 0 {
            spans.push(Span::styled(
                "< ",
                Style::default().fg(self.palette.separator),
            ));
            x = x.saturating_add(2);
        }
        let Some(tab_ids) = self.pane_tree.tab_ids_for_pane(pane.id) else {
            frame.render_widget(Paragraph::new(Line::from(spans)), area);
            return;
        };
        if tab_ids.is_empty() {
            let style = if pane.id == self.active_pane_id && self.focus_pane == FocusPane::Main {
                self.palette.selection_style()
            } else {
                self.palette.muted_style()
            };
            spans.push(Span::styled(" Empty pane ", style));
            frame.render_widget(Paragraph::new(Line::from(spans)), area);
            return;
        }
        for (index, tab_id) in tab_ids.iter().copied().enumerate().skip(tab_scroll) {
            let Some(tab) = self.tab_by_id(tab_id) else {
                continue;
            };
            let mut title = titles
                .get(index)
                .cloned()
                .unwrap_or_else(|| self.tab_title(tab));
            let max_title = usize::from(area.width.saturating_sub(x.saturating_sub(area.x) + 4));
            if max_title == 0 {
                break;
            }
            if tab.preview && max_title == 1 {
                title.truncate(1);
            } else if display_width(&title) > max_title {
                title = truncate_display_width(&title, max_title);
            }
            let label = format!(" {title} x ");
            let width = display_width(&label).min(usize::from(u16::MAX)) as u16;
            if x.saturating_add(width) > area.x.saturating_add(area.width) {
                spans.push(Span::styled(
                    " >",
                    Style::default().fg(self.palette.separator),
                ));
                break;
            }
            let style = if pane.tab_id == Some(tab.id) && pane.id == self.active_pane_id {
                self.palette.selection_style()
            } else if pane.tab_id == Some(tab.id) {
                self.palette.text_style()
            } else {
                self.palette.muted_style()
            };
            if tab.preview {
                spans.push(Span::styled(
                    format!(" {title}"),
                    style.add_modifier(Modifier::ITALIC),
                ));
                spans.push(Span::styled(" x ", style));
            } else {
                spans.push(Span::styled(label, style));
            }
            self.layout.tab_hits.push(TabHit {
                pane_id: pane.id,
                id: tab.id,
                index,
                x_start: x,
                x_end: x.saturating_add(width).saturating_sub(1),
                close_x: x.saturating_add(width).saturating_sub(2),
            });
            x = x.saturating_add(width);
        }
        frame.render_widget(
            Paragraph::new(Line::from(spans)).style(Style::default().bg(self.palette.background)),
            area,
        );
    }

    fn visible_tab_scroll_and_titles_for_pane(
        &mut self,
        pane: PaneLayout,
        width: u16,
    ) -> (usize, Vec<String>) {
        let Some(tab_ids) = self.pane_tree.tab_ids_for_pane(pane.id) else {
            return (pane.tab_scroll, Vec::new());
        };
        if tab_ids.is_empty() {
            return (0, Vec::new());
        }
        let active_index = pane
            .tab_id
            .and_then(|tab_id| tab_ids.iter().position(|id| *id == tab_id))
            .unwrap_or(0);
        let titles = tab_ids
            .iter()
            .map(|tab_id| {
                self.tabs
                    .iter()
                    .find(|tab| tab.id == *tab_id)
                    .map(|tab| self.tab_title(tab))
                    .unwrap_or_default()
            })
            .collect::<Vec<_>>();
        let mut scroll = pane.tab_scroll.min(tab_ids.len().saturating_sub(1));
        if !tab_index_visible_in_strip(&titles, active_index, scroll, width) {
            scroll = active_index;
            while scroll > 0 && tab_index_visible_in_strip(&titles, active_index, scroll - 1, width)
            {
                scroll -= 1;
            }
            self.pane_tree.set_tab_scroll_for_pane(pane.id, scroll);
        }
        (scroll, titles)
    }

    pub(in crate::tui) fn render_side_panel(&mut self, frame: &mut Frame<'_>, area: Rect) {
        match self.active_side_panel {
            SidePanel::Explorer => self.render_explorer_panel(frame, area),
            SidePanel::Git => self.render_git_panel(frame, area),
            SidePanel::Backlog => self.render_backlog_panel(frame, area),
        }
    }

    pub(in crate::tui) fn render_panes(&mut self, frame: &mut Frame<'_>, area: Rect) {
        self.layout.pane_hits.clear();
        self.layout.tab_hits.clear();
        self.ensure_active_pane_valid();
        for pane in pane_layouts(&self.pane_tree, area) {
            let pane_focused = pane.id == self.active_pane_id && self.focus_pane == FocusPane::Main;
            self.render_pane_frame(frame, pane.area, pane_focused);
            self.render_pane_tab_strip(frame, pane);
            self.layout.pane_hits.push(PaneHit {
                id: pane.id,
                area: pane.area,
                tab_strip: pane.tab_strip,
                content: pane.content,
                tab_id: pane.tab_id,
            });
            self.render_tab_by_id(frame, pane.content, pane.id, pane.tab_id, pane_focused);
        }
        self.retain_layouts();
    }

    pub(in crate::tui) fn render_pane_frame(
        &self,
        frame: &mut Frame<'_>,
        area: Rect,
        pane_focused: bool,
    ) {
        let block = Block::default()
            .borders(Borders::ALL)
            .border_style(focus_border(pane_focused, self.palette));
        frame.render_widget(block, area);
    }

    pub(in crate::tui) fn render_tab_by_id(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        pane_id: u64,
        tab_id: Option<u64>,
        pane_focused: bool,
    ) {
        let Some(tab_id) = tab_id else {
            self.render_empty_pane(frame, area, pane_focused);
            return;
        };
        let Some(index) = self.tab_index_by_id(tab_id) else {
            self.render_empty_pane(frame, area, pane_focused);
            return;
        };

        let area = self.render_progress_summary(frame, area, tab_id);
        if matches!(&self.tabs[index].kind, MainTabKind::BacklogDetail(_)) {
            self.render_backlog_detail_tab(frame, area, tab_id, pane_focused);
            return;
        }

        if matches!(&self.tabs[index].kind, MainTabKind::File(_)) {
            let palette = self.palette;
            let options = Self::markdown_preview_options_for_area(area, self.icon_mode);
            if let MainTabKind::File(file) = &self.tabs[index].kind
                && file.transcript_max_scroll.is_some()
            {
                let path = file.path.clone();
                let scroll = file.scroll;
                let inner = inner_panel_rect(area);
                self.task_artifact_preview(tab_id, &path, inner);
                let pending = self.transcript_layout_pending(tab_id);
                let preview = &self.task_artifact_preview_cache[&tab_id];
                let max = preview.line_count.saturating_sub(usize::from(inner.height));
                let scroll = if !pending && let MainTabKind::File(file) = &mut self.tabs[index].kind
                {
                    let page_top = self
                        .task_artifact_views
                        .get_mut(&tab_id)
                        .and_then(|views| views.get_mut(&path))
                        .and_then(|v| v.page_top(preview, inner.height.into()));
                    file.transcript_max_scroll = Some(max);
                    if let Some(top) = page_top {
                        file.scroll = file.layout.nav.apply_transcript(top, max);
                    } else if file.layout.nav.pending() {
                        file.scroll = file.layout.nav.apply_transcript(file.scroll, max);
                    }
                    file.scroll.min(max)
                } else {
                    scroll.min(max)
                };
                let mut text =
                    tasks::artifact_preview_viewport_text(&preview.text, scroll, inner.height);
                let mut headers = preview.viewport_headers(scroll, inner.height);
                tasks::pin_call_header(
                    &mut text,
                    &mut headers,
                    &preview.text,
                    &preview.semantic_header_lines,
                    &preview.call_rows,
                    scroll,
                );
                frame.render_widget(
                    Paragraph::new(text).block(focused_panel_block(
                        "read-only",
                        pane_focused,
                        palette,
                    )),
                    area,
                );
                self.images
                    .paint(frame, inner, scroll, &preview.images, false);
                if let Some(part) = preview.answer_part {
                    part.render(frame, area, palette);
                }
                self.push_transcript_fold_hits(inner, tab_id, scroll, &headers);
                return;
            }
            if let MainTabKind::File(file) = &mut self.tabs[index].kind {
                Self::render_file_tab(frame, area, file, pane_focused, palette, options);
            }
            return;
        }

        if matches!(&self.tabs[index].kind, MainTabKind::GitDiff(_)) {
            self.prepare_git_diff_tab_for_render(tab_id, area);
            let MainTabKind::GitDiff(diff) = &self.tabs[index].kind else {
                unreachable!("git diff tabs are rendered above");
            };
            let diff = diff.clone();
            self.render_git_diff_tab(frame, area, tab_id, &diff, pane_focused);
            return;
        }

        match &self.tabs[index].kind {
            MainTabKind::Core(view) => {
                self.render_dashboard_for_view(frame, area, pane_id, tab_id, *view, pane_focused)
            }
            MainTabKind::BacklogDetail(_) => unreachable!("backlog detail tabs are rendered above"),
            MainTabKind::File(_) => unreachable!("file tabs are rendered above"),
            MainTabKind::GitDiff(_) => unreachable!("git diff tabs are rendered above"),
            MainTabKind::Task(run) => {
                let run = run.clone();
                self.render_task_tab(frame, area, pane_id, tab_id, &run, pane_focused);
            }
            MainTabKind::ActiveTask(run) => {
                let run = run.clone();
                self.render_active_task_tab(frame, area, pane_id, tab_id, &run, pane_focused);
            }
            MainTabKind::CodexSession(_) => {
                self.render_codex_session_tab(frame, area, tab_id, pane_focused)
            }
            MainTabKind::Process(_) => self.render_process_tab(frame, area, tab_id, pane_focused),
            MainTabKind::UiPreview(_) => {
                self.render_ui_preview_tab(frame, area, tab_id, pane_focused)
            }
        }
    }

    pub(in crate::tui) fn render_empty_pane(
        &self,
        frame: &mut Frame<'_>,
        area: Rect,
        pane_focused: bool,
    ) {
        let title = if self.tabs.is_empty() {
            "Welcome to Forgra"
        } else {
            "Empty pane"
        };
        frame.render_widget(
            Paragraph::new("").block(focused_panel_block(title, pane_focused, self.palette)),
            area,
        );
    }

    pub(in crate::tui) fn render_dashboard_for_view(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        pane_id: u64,
        tab_id: u64,
        view: MainView,
        pane_focused: bool,
    ) {
        self.layout
            .warning_close_hits
            .retain(|hit| hit.pane_id != pane_id || hit.tab_id != tab_id);
        self.layout.main_content_hits.retain(|hit| {
            !(matches!(hit.kind, MainContentHitKind::WarningClose)
                && hit.pane_id == pane_id
                && hit.tab_id == tab_id)
        });
        self.reconcile_dismissed_warnings();
        let warnings = self.warning_messages(view);
        let warning_height = if warnings.is_empty() {
            0
        } else {
            (warnings.len() as u16 + 2).min(6)
        };
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Length(warning_height), Constraint::Min(3)])
            .split(area);

        if !warnings.is_empty() {
            let panel_area = chunks[0];
            let inner = inner_panel_rect(panel_area);
            let visible_count = warnings.len().min(usize::from(inner.height));
            let remaining = warnings.len().saturating_sub(visible_count);
            let title = (remaining > 0)
                .then(|| format!("Warnings ({visible_count} of {})", warnings.len()))
                .filter(|title| display_width(title) + 2 <= usize::from(panel_area.width))
                .unwrap_or_else(|| "Warnings".to_owned());
            let title_width = display_width(title.as_str());
            let close_label = if panel_area.height >= 2 {
                if title_width + 2 + display_width(WARNING_CLOSE_BUTTON)
                    <= usize::from(panel_area.width)
                {
                    Some(WARNING_CLOSE_BUTTON)
                } else if title_width + 2 + display_width(WARNING_CLOSE_COMPACT_BUTTON)
                    <= usize::from(panel_area.width)
                {
                    Some(WARNING_CLOSE_COMPACT_BUTTON)
                } else {
                    None
                }
            } else {
                None
            };
            let mut block = panel_block(title, self.palette);
            let close_area = if let Some(label) = close_label {
                let width = display_width(label) as u16;
                let area = Rect::new(
                    panel_area.right().saturating_sub(1).saturating_sub(width),
                    panel_area.y,
                    width,
                    1,
                );
                block = block.title_top(
                    Line::from(Span::styled(
                        label,
                        Style::default().fg(self.palette.accent),
                    ))
                    .right_aligned(),
                );
                Some(area)
            } else {
                None
            };
            let mut lines = Vec::with_capacity(warnings.len());
            let mut hits = Vec::new();
            let mut visible_warnings = Vec::with_capacity(visible_count);
            for (row, warning) in warnings.into_iter().enumerate() {
                let identity = warning.identity();
                match warning.kind {
                    PanelWarningKind::Plain => {
                        lines.push(Line::from(warning.message.clone().into_owned()))
                    }
                    PanelWarningKind::Queue => {
                        let (prefix, button, rest) = queue_warning_parts(warning.message.as_ref());
                        let prefix = Span::raw(prefix.to_owned());
                        let button =
                            Span::raw(button).style(Style::default().fg(self.palette.accent));
                        let offset = prefix.width();
                        if row < usize::from(inner.height) && offset < usize::from(inner.width) {
                            let width = button.width().min(usize::from(inner.width) - offset);
                            hits.push(MainContentHit {
                                pane_id,
                                tab_id,
                                scope: TaskDetailHitScope::Dashboard,
                                area: Rect::new(
                                    inner.x + offset as u16,
                                    inner.y + row as u16,
                                    width as u16,
                                    1,
                                ),
                                kind: MainContentHitKind::WarningOpenQueue,
                            });
                        }
                        lines.push(Line::from(vec![prefix, button, Span::raw(rest.to_owned())]));
                    }
                    PanelWarningKind::Crash => {
                        let prefix = Span::raw(format!("{} ", warning.message));
                        let button = Span::raw(OPEN_DOCTOR_BUTTON)
                            .style(Style::default().fg(self.palette.accent));
                        let offset = prefix.width();
                        if row < usize::from(inner.height) && offset < usize::from(inner.width) {
                            let width = button.width().min(usize::from(inner.width) - offset);
                            hits.push(MainContentHit {
                                pane_id,
                                tab_id,
                                scope: TaskDetailHitScope::Dashboard,
                                area: Rect::new(
                                    inner.x + offset as u16,
                                    inner.y + row as u16,
                                    width as u16,
                                    1,
                                ),
                                kind: MainContentHitKind::WarningOpenDoctor,
                            });
                        }
                        lines.push(Line::from(vec![prefix, button]));
                    }
                }
                if row < visible_count {
                    visible_warnings.push(identity);
                }
            }
            let paragraph = Paragraph::new(lines)
                .style(Style::default().fg(self.palette.warning))
                .block(block);
            frame.render_widget(paragraph, panel_area);
            self.layout.main_content_hits.extend(hits);
            if let Some(close_area) = close_area {
                self.layout.main_content_hits.push(MainContentHit {
                    pane_id,
                    tab_id,
                    scope: TaskDetailHitScope::Dashboard,
                    area: close_area,
                    kind: MainContentHitKind::WarningClose,
                });
                self.layout.warning_close_hits.push(WarningCloseHit {
                    pane_id,
                    tab_id,
                    area: close_area,
                    warnings: visible_warnings,
                });
            }
        }

        match view {
            MainView::Dashboard => {
                self.render_dashboard(frame, chunks[1], pane_id, tab_id, pane_focused)
            }
            MainView::ArchivedTasks => {
                self.render_archived_tasks(frame, chunks[1], pane_id, tab_id, pane_focused)
            }
            MainView::Charts => self.render_charts(frame, chunks[1], pane_id, tab_id, pane_focused),
            MainView::Queue => self.render_queue(frame, chunks[1], pane_id, tab_id, pane_focused),
            MainView::Doctor => self.render_doctor(frame, chunks[1], pane_id, tab_id, pane_focused),
            MainView::Settings => {
                self.render_settings(frame, chunks[1], pane_id, tab_id, pane_focused)
            }
        }
    }

    pub(in crate::tui) fn render_doctor(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        pane_id: u64,
        tab_id: u64,
        pane_focused: bool,
    ) {
        let inner = inner_panel_rect(area);
        let text = if let Some(report) = &self.doctor_report {
            let mut lines = vec![section_header("Tools")];
            for tool in &report.tools {
                push_doctor_status(
                    &mut lines,
                    &tool.name,
                    tool.available,
                    tool.version.as_deref(),
                    tool.path.as_deref(),
                    self.palette,
                );
            }
            lines.push(Line::from(""));
            lines.push(section_header("Harnesses"));
            for harness in &report.harnesses {
                push_doctor_status(
                    &mut lines,
                    &harness.name,
                    harness.executable_available(),
                    harness.version.as_deref(),
                    harness.path.as_deref(),
                    self.palette,
                );
            }
            for h in HarnessKind::REAL_HARNESSES {
                if let Some(cap) = report
                    .harnesses
                    .iter()
                    .find(|cap| cap.name == h.harness_id())
                {
                    lines.push(Line::from(format!(
                        "{}: {} / {} models",
                        cap.name,
                        if h.is_acp() && !cap.available && cap.executable_available() {
                            format!("ACP unverified / {}", cap.auth)
                        } else {
                            cap.auth.clone()
                        },
                        self.model_source(*h)
                    )));
                }
            }
            lines.push(Line::from(""));
            lines.push(section_header("Recent Crashes"));
            if report.recent_crashes.is_empty() {
                lines.push(Line::from(Span::styled(
                    "none",
                    Style::default().fg(self.palette.muted),
                )));
            } else {
                for (index, crash) in report.recent_crashes.iter().enumerate() {
                    let y_offset = lines.len().min(usize::from(u16::MAX)) as u16;
                    let y = inner.y.saturating_add(y_offset);
                    let delete_width =
                        (display_width(DOCTOR_CRASH_DELETE_BUTTON) as u16).min(inner.width);
                    if delete_width > 0 && y < inner.y.saturating_add(inner.height) {
                        self.layout.main_content_hits.push(MainContentHit {
                            pane_id,
                            tab_id,
                            scope: TaskDetailHitScope::Tab,
                            area: Rect {
                                x: inner.x,
                                y,
                                width: delete_width,
                                height: 1,
                            },
                            kind: MainContentHitKind::DoctorCrashDelete(index),
                        });
                    }
                    lines.push(Line::from(vec![
                        Span::styled(
                            DOCTOR_CRASH_DELETE_BUTTON,
                            Style::default().fg(self.palette.error),
                        ),
                        Span::raw(" "),
                        Span::styled(
                            format!("{} ", crash.timestamp_utc),
                            Style::default().fg(self.palette.muted),
                        ),
                        Span::styled(
                            format!("{} ", crash.kind),
                            Style::default().fg(self.palette.warning),
                        ),
                        Span::raw(format!("pid={} {}", crash.pid, crash.summary)),
                    ]));
                    lines.push(Line::from(Span::styled(
                        format!("path: {}", crash.path),
                        Style::default().fg(self.palette.muted),
                    )));
                }
            }
            Text::from(lines)
        } else if self.doctor_pending {
            Text::from("Doctor diagnostics are running...")
        } else {
            Text::from("Doctor diagnostics have not run.")
        };

        // Delete hit rows are registered against logical line offsets above.
        let paragraph =
            Paragraph::new(text).block(focused_panel_block("Doctor", pane_focused, self.palette));
        frame.render_widget(paragraph, area);
    }

    pub(in crate::tui) fn render_editor_popover(
        &mut self,
        frame: &mut Frame<'_>,
        render: EditorPopoverRender<'_>,
        place: impl Fn(&Self, &[&str], u16) -> Rect,
    ) {
        let model_picker_kind = render.model_picker;
        let selected = render
            .selected_entry
            .or_else(|| matching_picker_entry(render.value, render.entries));
        let typed = (render.selected_entry.is_none() && !render.value.trim().is_empty())
            .then_some(render.value);
        let typing = typed.is_some();
        let input_row = typed.filter(|_| selected.is_none());
        // Source and warning prefixes must survive disambiguation when
        // the user types a short label instead of a model ID.
        let collision = typed.and_then(|value| {
            render
                .entries
                .iter()
                .enumerate()
                .find_map(|(index, entry)| {
                    let prefix = entry.label.strip_suffix(value)?;
                    (selected != Some(index)
                        && !entry.value.is_empty()
                        && (prefix.is_empty()
                            || (prefix.starts_with('(') && prefix.ends_with(") "))))
                    .then(|| (index, format!("{prefix}{}", entry.value)))
                })
        });
        let labels: Vec<_> = input_row
            .into_iter()
            .chain(render.entries.iter().enumerate().map(|(index, entry)| {
                if typed.is_some() && selected == Some(index) {
                    render.value
                } else if let Some((i, label)) = &collision
                    && index == *i
                {
                    label.as_str()
                } else {
                    entry.label.as_str()
                }
            }))
            .collect();
        let base_height = labels.len().saturating_add(2).clamp(5, 14) as u16;
        let mut hint_lines = Vec::new();
        let popup = if let Some(hint) = render.hint {
            let mut width_labels = labels.clone();
            width_labels.push(hint);
            let provisional = place(self, &width_labels, base_height);
            let inner_width = usize::from(inner_panel_rect(provisional).width).max(1);
            hint_lines = wrap_display_columns(hint, inner_width);
            if hint_lines.is_empty() {
                hint_lines.push(String::new());
            }
            let hint_rows = hint_lines.len().min(usize::from(u16::MAX)) as u16;
            let height = (labels.len() as u16)
                .saturating_add(hint_rows)
                .saturating_add(2)
                .clamp(5, 16);
            place(self, &width_labels, height)
        } else {
            place(self, &labels, base_height)
        };
        let inner = inner_panel_rect(popup);
        let width = usize::from(inner.width);
        let row_count = labels.len();
        let hint_rows = hint_lines.len().min(usize::from(u16::MAX)) as u16;
        let entry_height = inner.height.saturating_sub(hint_rows);
        let entry_area = Rect {
            x: inner.x,
            y: inner.y,
            width: inner.width,
            height: entry_height,
        };
        let capacity = usize::from(entry_height);
        let offset = selected
            .map(|index| {
                index
                    .min(row_count.saturating_sub(1))
                    .saturating_sub(capacity.saturating_sub(1))
            })
            .unwrap_or(0);
        let above = offset > 0;
        let below = row_count > offset.saturating_add(capacity);
        let block = if let Some(kind) = model_picker_kind {
            let mut block = panel_block(render.title, self.palette);
            let hint = ModelPickerHint {
                query: render.value,
                state: picker_query_state_for_entries(render.entries, render.value, true),
                editable: true,
                typing,
                above,
                below,
                ascii: self.icon_mode == IconMode::Ascii,
            };
            if let Some(line) = model_picker_bottom_title(hint, self.palette, popup.width) {
                block = block.title_bottom(line);
            }
            if popup.width > 0 && popup.height > 0 {
                self.layout.model_picker = Some(ModelPickerHit { kind, area: popup });
            }
            Some(block)
        } else {
            None
        };
        let rows = labels.into_iter().map(|label| {
            let line = Line::from(label);
            // Edits append at the end. Scroll overflowing rows to the suffix
            // while keeping each entry on exactly one clickable row.
            if line.width() > width {
                line.right_aligned()
            } else {
                line
            }
        });
        let mut state = ListState::default().with_selected(selected);
        clear_surface(frame, popup, self.palette);
        if hint_lines.is_empty() {
            let list = List::new(rows)
                .style(self.palette.muted_style())
                .highlight_style(self.palette.selection_style());
            let list = match block {
                Some(block) => list.block(block),
                None => list.block(panel_block(render.title, self.palette)),
            };
            frame.render_stateful_widget(list, popup, &mut state);
            // The literal input row is visible only when no entry is selected.
            self.push_popover_row_hits_from(
                popup,
                state.offset()..render.entries.len(),
                u16::from(input_row.is_some()),
                render.hit_kind,
            );
        } else {
            frame.render_widget(
                block.unwrap_or_else(|| panel_block(render.title, self.palette)),
                popup,
            );
            frame.render_stateful_widget(
                List::new(rows)
                    .style(self.palette.muted_style())
                    .highlight_style(self.palette.selection_style()),
                entry_area,
                &mut state,
            );
            for (index, line) in hint_lines.into_iter().enumerate() {
                let y = inner
                    .y
                    .saturating_add(entry_height)
                    .saturating_add(index as u16);
                if y >= inner.y.saturating_add(inner.height) {
                    break;
                }
                frame.render_widget(
                    Paragraph::new(Span::styled(
                        line,
                        self.palette.muted_style().add_modifier(Modifier::ITALIC),
                    )),
                    Rect {
                        x: inner.x,
                        y,
                        width: inner.width,
                        height: 1,
                    },
                );
            }
            self.push_popover_row_hits_in(
                entry_area,
                state.offset()..render.entries.len(),
                u16::from(input_row.is_some()),
                render.hit_kind,
            );
        }
    }

    pub(in crate::tui) fn push_popover_row_hits_in(
        &mut self,
        inner: Rect,
        indices: std::ops::Range<usize>,
        row_offset: u16,
        hit_kind: fn(usize) -> PopoverHitKind,
    ) {
        for (row, index) in indices.enumerate() {
            let y = inner
                .y
                .saturating_add(row_offset)
                .saturating_add(row as u16);
            if y >= inner.y.saturating_add(inner.height) {
                break;
            }
            self.layout.popover_hits.push(PopoverHit {
                area: Rect {
                    x: inner.x,
                    y,
                    width: inner.width,
                    height: 1,
                },
                kind: hit_kind(index),
            });
        }
    }

    pub(in crate::tui) fn push_popover_row_hits_from(
        &mut self,
        area: Rect,
        indices: std::ops::Range<usize>,
        row_offset: u16,
        hit_kind: fn(usize) -> PopoverHitKind,
    ) {
        self.push_popover_row_hits_in(inner_panel_rect(area), indices, row_offset, hit_kind);
    }

    pub(in crate::tui) fn render_footer(&mut self, frame: &mut Frame<'_>, area: Rect) {
        self.sync_limit_relevance();
        self.layout.footer_field_hits.clear();
        if area.height == 0 || area.width == 0 {
            return;
        }
        frame.render_widget(
            Paragraph::new("").style(Style::default().bg(self.palette.footer_bg)),
            area,
        );

        // The default footer can run out of space before the message field.
        if let Some(error) = self.error_message.as_deref()
            && is_mac_launch_error(error)
            && (self.footer_config.fields.contains(&FooterField::Message)
                || self
                    .footer_config
                    .right_fields
                    .contains(&FooterField::Message))
        {
            frame.render_widget(
                Paragraph::new(error).style(self.palette.footer_style(FooterTone::Error)),
                area,
            );
            return;
        }

        let now = OffsetDateTime::now_utc().unix_timestamp();
        let agy = self.agy_limits.footer_lines(now, self.palette);
        let agy_minimum = self.agy_limits.minimum_footer_width(&agy);
        let opencode_minimum = if self.limit_relevance.opencode {
            self.opencode_limits
                .relevant_minimum_footer_width(&self.limit_relevance.opencode_models)
        } else {
            0
        };
        let separator = self.footer_separator_span().width() as u16;
        let minimum = match (agy_minimum > 0, opencode_minimum > 0) {
            (true, true) => agy_minimum
                .saturating_add(opencode_minimum)
                .saturating_add(separator),
            (false, true) => opencode_minimum,
            (true, false) => agy_minimum,
            (false, false) => 0,
        };
        let mut right_budget = area.width;
        if self
            .footer_config
            .fields
            .contains(&FooterField::HarnessLimits)
            && !self
                .footer_config
                .right_fields
                .contains(&FooterField::HarnessLimits)
        {
            right_budget = right_budget.saturating_sub(minimum);
        }
        let right_fields = self.footer_rendered_fields(
            &self.footer_config.right_fields,
            right_budget,
            &agy,
            agy_minimum,
            opencode_minimum,
        );
        let mut right_spans = self.footer_spans_from_rendered_fields(&right_fields);
        let right_width = spans_width(&right_spans).min(right_budget);
        if right_width > 0 {
            right_spans = truncate_spans_to_width(right_spans, right_width);
            let right_area = Rect {
                x: area.x + area.width.saturating_sub(right_width),
                y: area.y,
                width: right_width,
                height: area.height,
            };
            frame.render_widget(
                Paragraph::new(Line::from(right_spans))
                    .style(Style::default().bg(self.palette.footer_bg)),
                right_area,
            );
            self.layout
                .footer_field_hits
                .extend(self.footer_field_hits_for_rendered_fields(
                    &right_fields,
                    right_area,
                    right_width,
                ));
        }

        let left_width = area.width.saturating_sub(right_width);
        if left_width == 0 {
            return;
        }
        let left_fields = self.footer_rendered_fields(
            &self.footer_config.fields,
            left_width,
            &agy,
            agy_minimum,
            opencode_minimum,
        );
        let spans = truncate_spans_to_width(
            self.footer_spans_from_rendered_fields(&left_fields),
            left_width,
        );
        frame.render_widget(
            Paragraph::new(Line::from(spans)).style(Style::default().bg(self.palette.footer_bg)),
            Rect {
                width: left_width,
                ..area
            },
        );
        self.layout
            .footer_field_hits
            .extend(self.footer_field_hits_for_rendered_fields(
                &left_fields,
                Rect {
                    width: left_width,
                    ..area
                },
                left_width,
            ));
    }

    fn warning_messages(&self, view: MainView) -> Vec<PanelWarning<'_>> {
        use PanelWarningKind::{Crash, Plain, Queue};
        use WarningSource as Source;

        let queue_kind = if view == MainView::Dashboard {
            Queue
        } else {
            Plain
        };
        let crash_kind = if view == MainView::Doctor {
            Plain
        } else {
            Crash
        };
        let mut warnings = Vec::new();
        push_panel_warning(
            &mut warnings,
            (view == MainView::Dashboard)
                .then(|| panel_warning(Source::Queue, self.queue_warning.as_deref(), queue_kind))
                .flatten(),
        );
        push_panel_warning(
            &mut warnings,
            panel_warning(Source::Git, self.git_warning.as_deref(), Plain),
        );
        push_panel_warning(
            &mut warnings,
            panel_warning(Source::Config, self.config_warning.as_deref(), Plain),
        );
        push_panel_warning(
            &mut warnings,
            panel_warning(Source::UiState, self.ui_state_warning.as_deref(), Plain),
        );
        push_panel_warning(
            &mut warnings,
            panel_warning(
                Source::Notifications,
                self.notifications.warning.as_deref(),
                Plain,
            ),
        );
        push_panel_warning(
            &mut warnings,
            panel_warning(
                Source::WorkspaceOwner,
                self.workspace_owner_warning.as_deref(),
                Plain,
            ),
        );
        push_panel_warning(
            &mut warnings,
            panel_warning(
                Source::ProviderHealth,
                self.provider_health.warning.as_deref(),
                Plain,
            ),
        );
        push_panel_warning(
            &mut warnings,
            panel_warning(
                Source::ModelCatalog,
                self.model_catalog_local_warning.as_deref(),
                Plain,
            ),
        );
        warnings.extend(
            self.provider_health
                .visible_checks()
                .into_iter()
                .map(|(key, detail)| {
                    provider_check_warning(key, key.warning_message(detail.as_deref()))
                }),
        );
        push_panel_warning(
            &mut warnings,
            panel_warning(
                Source::HarnessLimits,
                self.harness_limits_warning.as_deref(),
                Plain,
            ),
        );
        push_panel_warning(
            &mut warnings,
            panel_warning(
                Source::TaskRecovery,
                self.task_recovery_warning.as_deref(),
                Plain,
            ),
        );
        push_panel_warning(
            &mut warnings,
            panel_warning(
                Source::Projection,
                self.projection_warning.as_deref(),
                Plain,
            ),
        );
        push_panel_warning(
            &mut warnings,
            panel_warning(Source::Project, self.project_warning.as_deref(), Plain),
        );
        push_panel_warning(
            &mut warnings,
            panel_warning(
                Source::ProjectRegistry,
                self.project_registry_warning.as_deref(),
                Plain,
            ),
        );
        push_panel_warning(
            &mut warnings,
            (view != MainView::Dashboard)
                .then(|| panel_warning(Source::Queue, self.queue_warning.as_deref(), Plain))
                .flatten(),
        );
        push_panel_warning(
            &mut warnings,
            panel_warning(Source::Backlog, self.backlog_warning.as_deref(), Plain),
        );
        push_panel_warning(
            &mut warnings,
            panel_warning(
                Source::InteractiveSession,
                self.interactive_session_warning.as_deref(),
                Plain,
            ),
        );
        push_panel_warning(
            &mut warnings,
            panel_warning(Source::Crash, self.crash_warning.as_deref(), crash_kind),
        );
        push_panel_warning(
            &mut warnings,
            panel_warning(Source::Worktree, self.worktree_warning.as_deref(), Plain),
        );
        push_panel_warning(
            &mut warnings,
            panel_warning(
                Source::TrackerSync,
                self.github_sync_warning.as_deref(),
                Plain,
            ),
        );
        push_panel_warning(
            &mut warnings,
            panel_warning(
                Source::TrackerClaim,
                self.tracker_claim_warning.as_deref(),
                Plain,
            ),
        );
        push_panel_warning(
            &mut warnings,
            panel_warning(
                Source::TrackerCreate,
                self.tracker_create_warning.as_deref(),
                Plain,
            ),
        );
        push_panel_warning(
            &mut warnings,
            panel_warning(
                Source::TrackerPlanSync,
                self.tracker_plan_sync_warning.as_deref(),
                Plain,
            ),
        );
        push_panel_warning(
            &mut warnings,
            panel_warning(
                Source::TrackerLabelSync,
                self.tracker_label_sync_warning.as_deref(),
                Plain,
            ),
        );
        push_panel_warning(
            &mut warnings,
            panel_warning(
                Source::QueueNotice,
                self.queue_notice_warning.as_deref(),
                Plain,
            ),
        );
        warnings.retain(|warning| {
            warning.provider_check.is_some()
                || self
                    .dismissed_warnings
                    .get(&warning.source)
                    .is_none_or(|dismissed| dismissed != warning.message.as_ref())
        });
        warnings
    }

    fn footer_rendered_fields(
        &self,
        fields: &[FooterField],
        width: u16,
        agy: &[Line<'static>],
        agy_minimum: u16,
        opencode_minimum: u16,
    ) -> Vec<FooterRenderedField> {
        let mut rendered = Vec::new();
        let now = OffsetDateTime::now_utc().unix_timestamp();
        for &field in fields {
            if field != FooterField::HarnessLimits {
                if let Some(spans) = self.footer_field_spans(field) {
                    rendered.push(FooterRenderedField {
                        field,
                        spans,
                        view: LimitsView::Overview,
                    });
                }
                continue;
            }

            let mut providers = Vec::new();
            if self.limit_relevance.claude {
                providers.push(FooterRenderedField {
                    field,
                    spans: self.claude_limits.footer(self.palette),
                    view: LimitsView::Claude,
                });
            }
            if self.limit_relevance.muse {
                providers.push(FooterRenderedField {
                    field,
                    spans: self
                        .muse_limits
                        .footer_spans_at(crate::muse::usage::now(), self.palette),
                    view: LimitsView::Muse,
                });
            }
            if let Some(spans) = self.footer_field_spans(field) {
                providers.push(FooterRenderedField {
                    field,
                    spans,
                    view: LimitsView::Codex,
                });
            }
            if self.limit_relevance.provider_relevant(HarnessKind::Copilot) {
                providers.push(FooterRenderedField {
                    field,
                    spans: self.copilot_limits.footer_spans(self.palette),
                    view: LimitsView::Copilot,
                });
            }
            let opencode_present = opencode_minimum > 0;
            let agy_present = !agy.is_empty();
            if !agy_present && !opencode_present {
                rendered.extend(providers);
                continue;
            }

            let separator = self.footer_separator_span().width() as u16;
            let reserved_min = match (agy_present, opencode_present) {
                (true, true) => agy_minimum
                    .saturating_add(opencode_minimum)
                    .saturating_add(separator),
                (true, false) => agy_minimum,
                (false, true) => opencode_minimum,
                (false, false) => 0,
            };
            let prefix_budget = width.saturating_sub(reserved_min).saturating_sub(separator);
            let mut prior_budget = prefix_budget;
            if !providers.is_empty() {
                prior_budget = prior_budget.saturating_sub(
                    footer_fields_width(&providers, separator).saturating_add(separator),
                );
            }
            trim_footer_fields(&mut rendered, prior_budget, separator);
            rendered.extend(providers);
            trim_footer_fields(&mut rendered, prefix_budget, separator);
            let mut available = width.saturating_sub(footer_fields_width(&rendered, separator));
            if !rendered.is_empty() {
                available = available.saturating_sub(separator);
            }
            let opencode_reserve = if agy_present && opencode_present {
                separator.saturating_add(agy_minimum)
            } else {
                0
            };
            let opencode_max = if opencode_present {
                available.saturating_sub(opencode_reserve)
            } else {
                0
            };
            let opencode_line = if opencode_present {
                self.opencode_limits.relevant_footer_line(
                    &self.limit_relevance.opencode_models,
                    now,
                    self.palette,
                    usize::from(opencode_max),
                )
            } else {
                None
            };
            let opencode_width = opencode_line
                .as_ref()
                .map(|spans| spans.iter().map(Span::width).sum::<usize>() as u16)
                .unwrap_or(0);
            let mut agy_available = available;
            if opencode_line.is_some() {
                agy_available =
                    agy_available.saturating_sub(opencode_width.saturating_add(separator));
            }
            let style = self.palette.footer_style(FooterTone::Muted);
            if agy_present {
                rendered.extend(
                    fit_agy_entries(agy, agy_available, separator, style)
                        .into_iter()
                        .map(|entry| FooterRenderedField {
                            field,
                            view: LimitsView::Antigravity,
                            spans: entry.spans,
                        }),
                );
            }
            if let Some(spans) = opencode_line {
                rendered.push(FooterRenderedField {
                    field,
                    view: LimitsView::OpenCode,
                    spans,
                });
            }
        }
        rendered
    }

    fn footer_spans_from_rendered_fields(
        &self,
        fields: &[FooterRenderedField],
    ) -> Vec<Span<'static>> {
        let mut spans = Vec::new();
        for field in fields {
            if !spans.is_empty() {
                spans.push(self.footer_separator_span());
            }
            spans.extend(field.spans.clone());
        }
        spans
    }

    fn footer_separator_span(&self) -> Span<'static> {
        Span::styled(
            " | ",
            Style::default()
                .fg(self.palette.separator)
                .bg(self.palette.footer_bg),
        )
    }

    fn footer_field_hits_for_rendered_fields(
        &self,
        fields: &[FooterRenderedField],
        area: Rect,
        rendered_width: u16,
    ) -> Vec<FooterFieldHit> {
        if rendered_width == 0 || area.height == 0 {
            return Vec::new();
        }
        let separator_width = spans_width(&[self.footer_separator_span()]);
        let mut hits = Vec::new();
        let mut cursor = 0u16;
        for (index, field) in fields.iter().enumerate() {
            if index > 0 {
                cursor = cursor.saturating_add(separator_width);
            }
            let field_width = spans_width(&field.spans);
            if matches!(
                field.field,
                FooterField::HarnessLimits
                    | FooterField::GitBranch
                    | FooterField::Worktrees
                    | FooterField::Workspace
            ) && cursor < rendered_width
                && field_width > 0
            {
                let visible_width = field_width.min(rendered_width.saturating_sub(cursor));
                if visible_width > 0 {
                    hits.push(FooterFieldHit {
                        view: field.view,
                        field: field.field,
                        area: Rect {
                            x: area.x.saturating_add(cursor),
                            y: area.y,
                            width: visible_width,
                            height: area.height,
                        },
                    });
                }
            }
            cursor = cursor.saturating_add(field_width);
        }
        hits
    }

    pub(in crate::tui) fn render_harness_limits_overlay(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
    ) {
        if area.width == 0 || area.height == 0 {
            if let Some(overlay) = self.harness_limits_overlay.as_mut() {
                overlay.area = None;
                if let Some(confirmation) = &mut overlay.confirmation {
                    confirmation.hits.clear();
                }
            }
            return;
        }
        let Some(mut overlay) = self.harness_limits_overlay.take() else {
            return;
        };
        if overlay.confirmation.is_some() && !self.has_current_weekly_sample() {
            overlay.confirmation = None;
        }
        if let Some(confirmation) = &mut overlay.confirmation {
            confirmation.hits = render_confirmation(
                frame,
                area,
                &confirmation.message,
                ConfirmationRenderOptions {
                    confirm_label: ConfirmationConfirmLabel::Confirm,
                    focused_button: confirmation.focus,
                    positions: None,
                    message_scroll: Some(&mut confirmation.message_scroll),
                    palette: self.palette,
                    icon_mode: self.icon_mode,
                    anchor: None,
                },
            );
            self.harness_limits_overlay = Some(overlay);
            return;
        }
        let now_epoch = OffsetDateTime::now_utc().unix_timestamp();
        let now_ms = crate::muse::usage::now();
        let view = overlay.view;
        let mut detail = Vec::new();
        let mut codex_rows_end: Option<usize> = None;
        if view == LimitsView::Overview {
            detail.extend(self.codex_overview_rows(overlay.codex_read_due, now_epoch));
            codex_rows_end = Some(detail.len());
        } else if view == LimitsView::Codex {
            let entries = self
                .harness_limits
                .iter()
                .find(|entry| entry.harness.real_kind() == HarnessKind::Codex)
                .map(std::slice::from_ref)
                .unwrap_or_default();
            detail.extend(harness_limits_detail_rows(
                entries,
                self.harness_limits_pending || overlay.codex_read_due,
                self.harness_limits_last_refresh.map(|last| last.elapsed()),
                self.harness_limits_warning.as_deref(),
            ));
            if entries.is_empty() {
                detail.push(HarnessLimitsDetailRow::ResetCredits { known_empty: false });
            }
            codex_rows_end = Some(detail.len());
        }
        // Canonical provider order: Codex, Antigravity, OpenCode, Muse,
        // Claude Code, Copilot.
        if self.agy_limits.shows_in(view) {
            if view == LimitsView::Overview {
                detail.push(HarnessLimitsDetailRow::Text(String::new()));
                detail.push(HarnessLimitsDetailRow::Text("Antigravity".into()));
            }
            if view == LimitsView::Overview && !self.owns_workspace() {
                detail.push(HarnessLimitsDetailRow::Text(
                    OWNER_LIMITS_UNAVAILABLE.into(),
                ));
            } else {
                detail.extend(self.agy_limits.detail_rows(now_epoch));
            }
        }
        if self.opencode_limits.shows_in(view) {
            if view == LimitsView::Overview {
                detail.push(HarnessLimitsDetailRow::Text(String::new()));
                detail.push(HarnessLimitsDetailRow::Text("OpenCode".into()));
            }
            detail.extend(
                self.opencode_limits
                    .detail_rows(&self.limit_relevance.opencode_models, now_epoch),
            );
        }
        // The overview is explicit inspection: it lists every provider even
        // when none is in live demand for the footer.
        if view == LimitsView::Muse || view == LimitsView::Overview {
            if view == LimitsView::Overview {
                detail.push(HarnessLimitsDetailRow::Text(String::new()));
                detail.push(HarnessLimitsDetailRow::Text("Muse".into()));
            }
            detail.extend(self.muse_limits_detail_rows(now_ms));
        }
        if view == LimitsView::Claude || view == LimitsView::Overview {
            if view == LimitsView::Overview {
                detail.push(HarnessLimitsDetailRow::Text(String::new()));
                detail.push(HarnessLimitsDetailRow::Text("Claude Code".into()));
            }
            detail.extend(self.claude_limits.rows(now_epoch));
        }
        if view == LimitsView::Copilot || view == LimitsView::Overview {
            if view == LimitsView::Overview {
                detail.push(HarnessLimitsDetailRow::Text(String::new()));
                detail.push(HarnessLimitsDetailRow::Text("Copilot".into()));
            }
            if view == LimitsView::Overview && !self.owns_workspace() {
                detail.push(HarnessLimitsDetailRow::Text(
                    OWNER_LIMITS_UNAVAILABLE.into(),
                ));
            } else {
                detail.push(self.copilot_limits.detail_row());
            }
        }
        let reset_index = detail
            .iter()
            .position(|row| matches!(row, HarnessLimitsDetailRow::ResetCredits { .. }));
        let button_index = reset_index.filter(|&index| {
            matches!(
                detail[index],
                HarnessLimitsDetailRow::ResetCredits { known_empty: false }
            ) && self.banked_reset_choice().is_ok()
        });
        let button_style = if button_index.is_some() {
            self.palette.selection_style()
        } else {
            self.palette.muted_style()
        };
        let mut lines: Vec<_> = detail
            .into_iter()
            .map(|line| line.into_line(self.palette, button_style))
            .collect();
        if let Some(message) = &self.banked_reset_message {
            if let Some(index) = reset_index {
                lines.insert(index + 1, Line::from(format!("  {message}")));
            } else if let Some(end) = codex_rows_end {
                lines.insert(end.min(lines.len()), Line::from(format!("  {message}")));
            }
        }
        let width = harness_limits_overlay_width(&lines, area.width);
        let (size, (wrapped_lines, button_cells, starts)) =
            fit_reading(area, width, 0, None, |width| {
                let content_width = width.saturating_sub(2).max(1);
                let mut starts = Vec::new();
                let mut wrapped_lines = Vec::new();
                let mut button_cells = Vec::new();
                for (index, line) in lines.iter().enumerate() {
                    for row in ReadingRows::wrap(line, content_width, index, &mut starts) {
                        if Some(index) == button_index {
                            let mut x = 0;
                            for span in &row.spans {
                                let width = span.width() as u16;
                                if span.style == button_style {
                                    button_cells.push((wrapped_lines.len(), x, width));
                                }
                                x += width;
                            }
                        }
                        wrapped_lines.push(row);
                    }
                }
                let visual_row_count = wrapped_lines.len().max(1);
                let height = harness_limits_overlay_height(visual_row_count, area.height);
                Reading {
                    rows: visual_row_count,
                    chrome: 2,
                    baseline: height,
                    title: 0,
                    model: (wrapped_lines, button_cells, starts),
                    progress: |(_, _, starts), n| starts[n],
                }
            });
        let visual_row_count = wrapped_lines.len().max(1);
        let (width, height) = (size.width, size.height);
        let popup = anchored_rect(overlay.anchor, width, height, area);
        overlay.area = Some(popup);
        overlay.viewport_rows = usize::from(popup.height.saturating_sub(2)).max(1);
        overlay.max_scroll = visual_row_count.saturating_sub(overlay.viewport_rows);
        overlay.positions.refit(starts, &mut overlay.scroll);
        overlay.scroll = overlay.scroll.min(overlay.max_scroll);
        let mut title = Line::from(match overlay.view {
            LimitsView::Overview => "Harness Limits",
            LimitsView::Codex => "Codex Harness Limits",
            LimitsView::Claude => "Claude Code Harness Limits",
            LimitsView::Muse => "Muse Harness Limits",
            LimitsView::Antigravity => "Antigravity Harness Limits",
            LimitsView::OpenCode => "OpenCode Harness Limits",
            LimitsView::Copilot => "Copilot Harness Limits",
        });
        if overlay.max_scroll > 0 {
            let start = overlay.scroll.saturating_add(1);
            let end = overlay
                .scroll
                .saturating_add(overlay.viewport_rows)
                .min(visual_row_count);
            title.spans.push(Span::styled(
                format!(" {start}-{end}/{visual_row_count}"),
                self.palette.muted_style(),
            ));
        }
        for (row, x, width) in button_cells {
            if (overlay.scroll..overlay.scroll + usize::from(popup.height.saturating_sub(2)))
                .contains(&row)
            {
                self.layout.banked_reset_hits.push(Rect::new(
                    popup.x + 1 + x,
                    popup.y + 1 + (row - overlay.scroll) as u16,
                    width,
                    1,
                ));
            }
        }
        let visible_lines = wrapped_lines
            .iter()
            .skip(overlay.scroll)
            .take(overlay.viewport_rows)
            .cloned()
            .collect::<Vec<_>>();
        self.harness_limits_overlay = Some(overlay);

        clear_surface(frame, popup, self.palette);
        frame.render_widget(
            Paragraph::new(visible_lines).block(
                Block::default()
                    .borders(Borders::ALL)
                    .title(title)
                    .border_style(self.palette.border_style())
                    .style(self.palette.surface_style()),
            ),
            popup,
        );
    }

    fn codex_loading(&self) -> bool {
        self.harness_limits_pending
            || (self.owns_workspace() && self.limit_relevance.codex_read_due)
    }

    fn footer_field_spans(&self, field: FooterField) -> Option<Vec<Span<'static>>> {
        if field == FooterField::HarnessLimits
            && self.limit_relevance.codex
            && !self.harness_limits.is_empty()
        {
            return harness_limits_footer_spans(
                &self.harness_limits,
                self.harness_limits_pending,
                self.palette,
            );
        }
        self.footer_field(field)
            .map(|(text, tone)| vec![Span::styled(text, self.palette.footer_style(tone))])
    }

    pub(in crate::tui) fn footer_field(&self, field: FooterField) -> Option<(String, FooterTone)> {
        match field {
            FooterField::Workspace => Some((workspace_name(&self.base_dir), FooterTone::Accent)),
            FooterField::WorkspacePath => Some((self.base_dir.to_string(), FooterTone::Muted)),
            FooterField::GitBranch => self
                .git_status
                .branch
                .as_ref()
                .map(|branch| (branch.clone(), FooterTone::Muted)),
            FooterField::GitStatus => {
                if self.git_status.error.is_some() {
                    Some(("unavailable".to_owned(), FooterTone::Error))
                } else if !self.git_view.loaded {
                    Some(("loading".into(), FooterTone::Muted))
                } else if self.git_view.stale {
                    Some(("Refresh failed".into(), FooterTone::Error))
                } else if self.git_status_dirty {
                    Some(("refreshing".into(), FooterTone::Muted))
                } else if self.git_status.is_clean() {
                    Some(("clean".to_owned(), FooterTone::Success))
                } else {
                    Some((
                        match self.git_status.groups.changed_count() {
                            1 => "1 change".into(),
                            n => format!("{n} changes"),
                        },
                        FooterTone::Warning,
                    ))
                }
            }
            FooterField::DoctorStatus => Some(self.footer_doctor_status()),
            FooterField::View => Some((self.view_label().to_owned(), FooterTone::Accent)),
            FooterField::Workflow => self
                .selected_workflow_id()
                .map(|workflow| (workflow.to_owned(), FooterTone::Accent)),
            FooterField::Worktrees => {
                let counts = self.worktree_snapshot.counts;
                let used = counts.active + counts.retained;
                let total = used + counts.idle;
                let tone = if counts.retained > 0 {
                    FooterTone::Warning
                } else {
                    FooterTone::Muted
                };
                let mut label = format!("worktrees {used}/{total}");
                if counts.idle > 0
                    && let Some(bytes) = self.worktree_snapshot.idle_reclaimable_bytes
                    && bytes > FOOTER_IDLE_RECLAIMABLE_BYTES_THRESHOLD
                {
                    label.push_str(&format!(" idle {}", format_byte_size(bytes)));
                }
                Some((label, tone))
            }
            FooterField::HarnessLimits => {
                if !self.limit_relevance.codex {
                    return None;
                }
                harness_limits_footer(&self.harness_limits, self.codex_loading())
                    .or_else(|| Some(("Codex unavailable".to_owned(), FooterTone::Error)))
            }
            FooterField::TaskStatus => self.footer_task_status(),
            FooterField::Harness => self
                .selected_harness_label()
                .map(|harness| (harness, FooterTone::Muted)),
            FooterField::Model => self
                .footer_config
                .model_label
                .as_ref()
                .map(|model| (model.clone(), FooterTone::Muted)),
            FooterField::Message => self.footer_message(),
        }
    }

    pub(in crate::tui) fn footer_doctor_status(&self) -> (String, FooterTone) {
        if self.doctor_pending {
            return ("doctor running".to_owned(), FooterTone::Warning);
        }
        let Some(report) = &self.doctor_report else {
            return ("doctor not run".to_owned(), FooterTone::Muted);
        };
        let missing_tools = report.tools.iter().filter(|tool| !tool.available).count();
        let missing_harnesses = report
            .harnesses
            .iter()
            .filter(|harness| !harness.executable_available())
            .count();
        if missing_tools == 0 && missing_harnesses == 0 {
            ("doctor ok".to_owned(), FooterTone::Success)
        } else {
            (
                format!("doctor missing {missing_tools} tools, {missing_harnesses} harnesses"),
                FooterTone::Error,
            )
        }
    }

    pub(in crate::tui) fn footer_message(&self) -> Option<(String, FooterTone)> {
        let queued_questions = self.protected_user_question_waiter_count();
        let queued_question_message = (queued_questions > 0).then(|| {
            let suffix = if queued_questions == 1 { "" } else { "s" };
            (
                format!("{queued_questions} user question{suffix} waiting"),
                FooterTone::Warning,
            )
        });
        [
            self.error_message
                .as_ref()
                .map(|text| (text, FooterTone::Error)),
            self.status_message
                .as_ref()
                .map(|text| (text, FooterTone::Success)),
            queued_question_message
                .as_ref()
                .map(|(text, tone)| (text, *tone)),
            self.config_warning
                .as_ref()
                .map(|text| (text, FooterTone::Warning)),
            self.workspace_owner_warning
                .as_ref()
                .map(|text| (text, FooterTone::Warning)),
            self.model_catalog_local_warning
                .as_ref()
                .map(|text| (text, FooterTone::Warning)),
            self.provider_health
                .first_visible_message()
                .as_ref()
                .map(|text| (text, FooterTone::Warning)),
            self.harness_limits_warning
                .as_ref()
                .map(|text| (text, FooterTone::Warning)),
            self.git_warning
                .as_ref()
                .map(|text| (text, FooterTone::Warning)),
            self.backlog_warning
                .as_ref()
                .map(|text| (text, FooterTone::Warning)),
            self.github_sync_warning
                .as_ref()
                .map(|text| (text, FooterTone::Warning)),
            self.tracker_claim_warning
                .as_ref()
                .map(|text| (text, FooterTone::Warning)),
            self.tracker_plan_sync_warning
                .as_ref()
                .filter(|text| {
                    self.dismissed_warnings
                        .get(&WarningSource::TrackerPlanSync)
                        .is_none_or(|dismissed| dismissed != text.as_str())
                })
                .map(|text| (text, FooterTone::Warning)),
            self.tracker_label_sync_warning
                .as_ref()
                .filter(|text| {
                    self.dismissed_warnings
                        .get(&WarningSource::TrackerLabelSync)
                        .is_none_or(|dismissed| dismissed != text.as_str())
                })
                .map(|text| (text, FooterTone::Warning)),
        ]
        .into_iter()
        .flatten()
        .next()
        .map(|(text, tone)| (text.clone(), tone))
    }

    pub(in crate::tui) fn view_label(&self) -> &'static str {
        match self.active_pane_tab().map(|tab| &tab.kind) {
            Some(MainTabKind::Core(MainView::Dashboard)) => "Dashboard",
            Some(MainTabKind::Core(MainView::ArchivedTasks)) => "Archived Tasks",
            Some(MainTabKind::Core(MainView::Charts)) => "Charts",
            Some(MainTabKind::Core(MainView::Queue)) => "Queue",
            Some(MainTabKind::Core(MainView::Doctor)) => "Doctor",
            Some(MainTabKind::Core(MainView::Settings)) => "Settings",
            Some(MainTabKind::Task(_)) => "Task details",
            Some(MainTabKind::ActiveTask(_)) => "Active task",
            Some(MainTabKind::CodexSession(tab)) => tab.harness.label(),
            Some(MainTabKind::Process(_)) => "Terminal",
            Some(MainTabKind::File(_)) => "File",
            Some(MainTabKind::BacklogDetail(_)) => "Backlog item",
            Some(MainTabKind::GitDiff(_)) => "Git change",
            Some(MainTabKind::UiPreview(_)) => "UI Preview",
            None if self.tabs.is_empty() => "Welcome",
            None => "Empty pane",
        }
    }
}
