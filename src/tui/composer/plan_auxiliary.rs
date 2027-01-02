use super::*;
use crate::harness_config;
use crate::workflows::PLAN_IMPLEMENT_REVIEW_WORKFLOW_ID;
use anyhow::ensure;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) enum PlanAuxiliaryAction {
    Classification,
    Labeling,
}

impl PlanAuxiliaryAction {
    fn title(self) -> &'static str {
        match self {
            Self::Classification => "Plan classification",
            Self::Labeling => "Task labeling",
        }
    }

    fn status_message(self, enabled: bool) -> &'static str {
        match (self, enabled) {
            (Self::Classification, true) => "Plan classification enabled",
            (Self::Classification, false) => "Plan classification disabled",
            (Self::Labeling, true) => "Task labeling enabled",
            (Self::Labeling, false) => "Task labeling disabled",
        }
    }

    fn owner_action(self) -> &'static str {
        match self {
            Self::Classification => "save Plan classification",
            Self::Labeling => "save task labeling",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui) struct ComposerWorkflowPlanAuxiliaryHit {
    pub(in crate::tui) workflow_id: String,
    pub(in crate::tui) step_id: String,
    pub(in crate::tui) action: PlanAuxiliaryAction,
    pub(in crate::tui) area: Rect,
}

pub(super) fn plan_auxiliary_icon_positions(
    node_layout: &WorkflowGraphNodeLayout,
    icon_mode: IconMode,
) -> Option<(usize, usize, usize, usize)> {
    let c_width = display_width(composer_workflow_plan_auxiliary_glyph(
        PlanAuxiliaryAction::Classification,
        icon_mode,
    ));
    let l_width = display_width(composer_workflow_plan_auxiliary_glyph(
        PlanAuxiliaryAction::Labeling,
        icon_mode,
    ));
    if c_width == 0 || l_width == 0 {
        return None;
    }
    let labeling_x = node_layout
        .x
        .saturating_add(node_layout.width)
        .saturating_sub(l_width)
        .saturating_sub(2);
    let classification_x = labeling_x.saturating_sub(1).saturating_sub(c_width);
    Some((classification_x, c_width, labeling_x, l_width))
}

#[derive(Debug, Clone)]
pub(in crate::tui) struct PlanAuxiliaryDialog {
    pub(in crate::tui) action: PlanAuxiliaryAction,
    target: Utf8PathBuf,
    root: Option<Utf8PathBuf>,
    return_focus: ComposerFocus,
    error: Option<String>,
}

impl TuiApp {
    pub(in crate::tui) fn open_plan_auxiliary_dialog(&mut self, action: PlanAuxiliaryAction) {
        self.open_plan_auxiliary_dialog_with_focus(action, self.composer.focus);
    }

    pub(in crate::tui) fn open_plan_auxiliary_dialog_with_focus(
        &mut self,
        action: PlanAuxiliaryAction,
        return_focus: ComposerFocus,
    ) {
        if self.composer.mode != ComposerMode::Workflow
            || self.focused_chat().is_some()
            || self.composer.workflow_id != PLAN_IMPLEMENT_REVIEW_WORKFLOW_ID
            || self.composer_workflow_step("plan").is_none()
        {
            return;
        }
        self.composer.slash_completion = None;
        self.composer.file_completion = None;
        self.composer.clear_selection();
        let root = self.workflow_target_git_root.clone();
        let available = root
            .as_deref()
            .is_some_and(|root| self.workflow_target_settings_available(root));
        self.composer.popover = Some(ComposerPopover::PlanAuxiliary(PlanAuxiliaryDialog {
            action,
            target: self.target_input.as_str().into(),
            root,
            return_focus,
            error: (!available).then(|| "Git target settings unavailable".into()),
        }));
    }

    pub(in crate::tui) fn dismiss_plan_auxiliary_dialog(&mut self) -> bool {
        if !matches!(
            self.composer.popover,
            Some(ComposerPopover::PlanAuxiliary(_))
        ) {
            return false;
        }
        let Some(ComposerPopover::PlanAuxiliary(dialog)) = self.composer.popover.take() else {
            return false;
        };
        self.restore_workflow_dialog_focus(dialog.return_focus);
        true
    }

    pub(super) fn plan_auxiliary_key(&mut self, mut dialog: PlanAuxiliaryDialog, key: KeyEvent) {
        match key.code {
            KeyCode::Esc => return self.restore_workflow_dialog_focus(dialog.return_focus),
            KeyCode::Enter | KeyCode::Char(' ') => {
                match self.persist_plan_auxiliary_toggle(&dialog) {
                    Ok(()) => {
                        self.restore_workflow_dialog_focus(dialog.return_focus);
                        return;
                    }
                    Err(error) => dialog.error = Some(format!("{error:#}")),
                }
            }
            _ => {}
        }
        self.composer.popover = Some(ComposerPopover::PlanAuxiliary(dialog));
    }

    pub(in crate::tui) fn confirm_plan_auxiliary_toggle(&mut self) {
        if matches!(
            self.composer.popover,
            Some(ComposerPopover::PlanAuxiliary(_))
        ) {
            self.handle_composer_popover_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        }
    }

    fn persist_plan_auxiliary_toggle(&mut self, dialog: &PlanAuxiliaryDialog) -> Result<()> {
        ensure!(
            self.ensure_workspace_owner(dialog.action.owner_action()),
            "Passive TUI cannot save settings"
        );
        let root = dialog.root.as_deref().context("Git target unavailable")?;
        ensure!(
            self.composer.mode == ComposerMode::Workflow
                && self.focused_chat().is_none()
                && self.composer.workflow_id == PLAN_IMPLEMENT_REVIEW_WORKFLOW_ID
                && self.composer_workflow_step("plan").is_some(),
            "Workflow changed"
        );
        ensure!(
            self.target_input == dialog.target.as_str()
                && self.workflow_target_settings_available(root),
            "Git target changed or settings unavailable"
        );
        let target = crate::artifacts::normalize_existing_dir(&dialog.target, "target")?;
        let repo = GitRepo::require(&target)?;
        ensure!(repo.root == root, "Git repository changed");
        let owner = GitRepo::verified_state_root(&target)?;
        let _lock = if owner == self.state_dir {
            None
        } else {
            Some(
                TuiOwnerLock::try_acquire(&owner, &target)
                    .context("Cannot lock the target workspace")?
                    .context("Another TUI owns the target workspace")?,
            )
        };
        repo.ensure_forgra_excluded()
            .context("Cannot exclude .forgra/ from the target repository")?;
        harness_config::load_validated_forgra_config(root)?;
        let config = if root == self.state_dir {
            &mut self.forgra_config
        } else {
            &mut self
                .workflow_target_settings_cache
                .as_mut()
                .context("Git target settings unavailable")?
                .config
        };
        let next = match dialog.action {
            PlanAuxiliaryAction::Classification => {
                let next = !config.classification.enabled;
                harness_config::update_classification_enabled(root, next)?;
                config.classification.enabled = next;
                next
            }
            PlanAuxiliaryAction::Labeling => {
                let next = !config.labeling.enabled;
                harness_config::update_labeling_enabled(root, next)?;
                config.labeling.enabled = next;
                next
            }
        };
        self.invalidate_config_inputs();
        self.harness_limits_refresh_due = true;
        self.sync_limit_relevance();
        self.error_message = None;
        self.status_message = Some(dialog.action.status_message(next).to_owned());
        Ok(())
    }

    pub(in crate::tui) fn plan_auxiliary_dialog_rect(
        &self,
        action: PlanAuxiliaryAction,
        width: u16,
        height: u16,
        area: Rect,
    ) -> Rect {
        let anchor = self
            .layout
            .composer_workflow_plan_auxiliary_hits
            .iter()
            .find(|hit| hit.action == action)
            .map(|hit| hit.area.intersection(area))
            .filter(|anchor| !anchor.is_empty())
            .or_else(|| {
                self.layout
                    .composer_workflow_title_hits
                    .iter()
                    .find(|hit| hit.step_id == "plan")
                    .map(|hit| hit.area.intersection(area))
                    .filter(|anchor| !anchor.is_empty())
            });
        let Some(anchor) = anchor else {
            return centered_rect(width.min(area.width), height.min(area.height), area);
        };
        anchored_rect(anchor, width, height, area)
    }

    pub(super) fn render_plan_auxiliary_dialog(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        dialog: &PlanAuxiliaryDialog,
    ) {
        if area.width == 0 || area.height == 0 {
            return;
        }
        let workflow_id = self.composer.workflow_id.clone();
        let profiles = self.workflow_preview_profiles(&workflow_id);
        let (enabled, skipped_reason, role_profile) = match dialog.action {
            PlanAuxiliaryAction::Classification => {
                let enabled = profiles.classification_enabled();
                let skipped = enabled
                    && self
                        .workflow_graph_for_id(&workflow_id)
                        .ok()
                        .is_some_and(|graph| {
                            profiles.classification(&workflow_id, &graph).is_none()
                        });
                (
                    enabled,
                    skipped.then_some("no step needs a rating"),
                    profiles.classification_role_profile(),
                )
            }
            PlanAuxiliaryAction::Labeling => {
                let enabled = profiles.labeling_enabled();
                let skipped = enabled && !profiles.has_label_definitions();
                (
                    enabled,
                    skipped.then_some("no label definitions"),
                    profiles.labeling_role_profile(),
                )
            }
        };
        drop(profiles);

        let title = dialog.action.title();
        let (status_text, status_style) = if !enabled {
            ("Disabled".to_owned(), self.palette.muted_style())
        } else if let Some(reason) = skipped_reason {
            (
                format!("Enabled (skipped: {reason})"),
                self.palette.muted_style(),
            )
        } else {
            (
                "Enabled".to_owned(),
                Style::default().fg(self.palette.success),
            )
        };
        let [provider, model, effort] = profile_comparison_labels(&role_profile, None);
        let provider = fallback_non_empty(provider);
        let model = fallback_non_empty(model);
        let effort = fallback_non_empty(effort);
        let hint = dialog
            .root
            .as_deref()
            .filter(|root| *root != self.state_dir)
            .map(|root| {
                format!(
                    "Saves to {} for new tasks",
                    root.file_name().unwrap_or(root.as_str())
                )
            });
        let button_label = if enabled { "[ Disable ]" } else { "[ Enable ]" };

        let natural_content_width = [
            display_width("Status: ").saturating_add(display_width(&status_text)),
            display_width("Provider: ").saturating_add(display_width(&provider)),
            display_width("Model: ").saturating_add(display_width(&model)),
            display_width("Effort: ").saturating_add(display_width(&effort)),
            display_width(button_label),
            hint.as_deref().map_or(0, display_width),
            dialog.error.as_deref().map_or(0, display_width),
        ]
        .into_iter()
        .max()
        .unwrap_or(0);
        let preferred_width = natural_content_width
            .saturating_add(4)
            .max(display_width(title).saturating_add(4))
            .clamp(28, 56) as u16;
        let popup_width = preferred_width.min(area.width);
        let horizontal_pad = u16::from(popup_width >= 6);
        let content_width = usize::from(
            popup_width
                .saturating_sub(2)
                .saturating_sub(horizontal_pad.saturating_mul(2)),
        )
        .max(1);

        let label_style = self.palette.muted_style();
        let value_style = self.palette.text_style();
        let mut info_lines = Vec::new();
        push_labeled_lines(
            &mut info_lines,
            "Status: ",
            &status_text,
            content_width,
            label_style,
            status_style,
        );
        push_labeled_lines(
            &mut info_lines,
            "Provider: ",
            &provider,
            content_width,
            label_style,
            value_style,
        );
        push_labeled_lines(
            &mut info_lines,
            "Model: ",
            &model,
            content_width,
            label_style,
            value_style,
        );
        push_labeled_lines(
            &mut info_lines,
            "Effort: ",
            &effort,
            content_width,
            label_style,
            value_style,
        );

        let hint_lines = hint
            .as_deref()
            .map(|text| {
                wrap_display_columns(text, content_width)
                    .into_iter()
                    .map(|part| Line::styled(part, self.palette.muted_style()))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();

        let mut error_lines = dialog
            .error
            .as_deref()
            .map(|error| {
                wrap_display_columns(error, content_width)
                    .into_iter()
                    .take(4)
                    .map(|part| Line::styled(part, Style::default().fg(self.palette.error)))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();

        let preferred_inner_height = info_lines
            .len()
            .saturating_add(hint_lines.len())
            .saturating_add(error_lines.len())
            .saturating_add(2);
        let preferred_height = preferred_inner_height
            .saturating_add(2)
            .min(u16::MAX as usize) as u16;
        let popup =
            self.plan_auxiliary_dialog_rect(dialog.action, popup_width, preferred_height, area);
        if popup.width == 0 || popup.height == 0 {
            return;
        }

        clear_surface(frame, popup, self.palette);
        frame.render_widget(panel_block(title.to_owned(), self.palette), popup);
        self.layout.popover_hits.push(PopoverHit {
            area: popup,
            kind: PopoverHitKind::ComposerWorkflowPlanAuxiliaryBody,
        });

        let inner = inner_panel_rect(popup);
        if inner.is_empty() {
            return;
        }
        let inner_pad = u16::from(inner.width >= 4);
        let content_x = inner.x.saturating_add(inner_pad);
        let content_rect_width = inner.width.saturating_sub(inner_pad.saturating_mul(2));
        if content_rect_width == 0 {
            return;
        }

        let total_rows = usize::from(inner.height);
        let body_capacity = total_rows.saturating_sub(1);
        if body_capacity > 0 {
            let mut body_lines = Vec::new();
            let required_error_rows = if error_lines.is_empty() {
                0
            } else {
                error_lines
                    .len()
                    .min(body_capacity.saturating_sub(info_lines.len()).max(1))
                    .min(body_capacity)
            };
            error_lines.truncate(required_error_rows);
            let remaining_for_info = body_capacity.saturating_sub(error_lines.len());
            body_lines.extend(info_lines.into_iter().take(remaining_for_info));
            let remaining_for_hint =
                body_capacity.saturating_sub(body_lines.len().saturating_add(error_lines.len()));
            if hint_lines.len() <= remaining_for_hint {
                body_lines.extend(hint_lines);
            }
            body_lines.extend(error_lines);
            frame.render_widget(
                Paragraph::new(body_lines),
                Rect {
                    x: content_x,
                    y: inner.y,
                    width: content_rect_width,
                    height: body_capacity as u16,
                },
            );
        }

        let button_y = inner.y.saturating_add(inner.height.saturating_sub(1));
        let button_width = (display_width(button_label) as u16).min(content_rect_width);
        let button_x =
            content_x.saturating_add(content_rect_width.saturating_sub(button_width) / 2);
        let button_rect = Rect {
            x: button_x,
            y: button_y,
            width: button_width,
            height: 1,
        };
        if !button_rect.is_empty() {
            frame.render_widget(
                Paragraph::new(Span::styled(button_label, self.palette.selection_style())),
                button_rect,
            );
            self.layout.popover_hits.push(PopoverHit {
                area: button_rect,
                kind: PopoverHitKind::ComposerWorkflowPlanAuxiliaryToggle,
            });
        }
    }
}

fn fallback_non_empty(value: String) -> String {
    if value.trim().is_empty() {
        "—".to_owned()
    } else {
        value
    }
}

fn push_labeled_lines(
    lines: &mut Vec<Line<'static>>,
    label: &str,
    value: &str,
    width: usize,
    label_style: Style,
    value_style: Style,
) {
    let label_width = display_width(label);
    if label_width.saturating_add(1) >= width {
        for part in wrap_display_columns(label.trim_end(), width.max(1)) {
            lines.push(Line::from(Span::styled(part, label_style)));
        }
        let value_width = width.saturating_sub(2).max(1);
        let wrapped = wrap_display_columns(value, value_width);
        let wrapped = if wrapped.is_empty() {
            vec![String::new()]
        } else {
            wrapped
        };
        for part in wrapped {
            lines.push(Line::from(vec![
                Span::raw("  "),
                Span::styled(part, value_style),
            ]));
        }
        return;
    }
    let value_width = width - label_width;
    let wrapped = wrap_display_columns(value, value_width);
    let wrapped = if wrapped.is_empty() {
        vec![String::new()]
    } else {
        wrapped
    };
    for (index, part) in wrapped.into_iter().enumerate() {
        let prefix = if index == 0 {
            Span::styled(label.to_owned(), label_style)
        } else {
            Span::raw(" ".repeat(label_width))
        };
        lines.push(Line::from(vec![prefix, Span::styled(part, value_style)]));
    }
}
