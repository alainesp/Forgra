use super::*;
use crate::harness_config::{self, RefactorMinimum};
use anyhow::ensure;

const OPTIONS: [RefactorMinimum; 5] = [
    RefactorMinimum::Low,
    RefactorMinimum::Medium,
    RefactorMinimum::High,
    RefactorMinimum::XHigh,
    RefactorMinimum::Disabled,
];

fn difficulty_option_label(minimum: RefactorMinimum) -> String {
    if minimum == RefactorMinimum::Low {
        "1+ (all)".to_owned()
    } else {
        minimum.threshold().to_owned()
    }
}

#[derive(Debug, Clone)]
pub(in crate::tui) struct DifficultyPicker {
    step: String,
    target: Utf8PathBuf,
    root: Option<Utf8PathBuf>,
    selected: usize,
    return_focus: ComposerFocus,
    error: Option<String>,
}

impl TuiApp {
    pub(super) fn workflow_target_settings_available(&self, root: &Utf8Path) -> bool {
        self.workflow_target_git_root.as_deref() == Some(root)
            && (root == self.state_dir
                || self
                    .workflow_target_settings_cache
                    .as_ref()
                    .is_some_and(|cache| cache.root == root))
    }

    pub(super) fn open_difficulty(&mut self, step: &str) {
        if self.composer.mode != ComposerMode::Workflow || self.focused_chat().is_some() {
            return;
        }
        let workflow = &self.composer.workflow_id;
        let Some(value) = self
            .workflow_preview_profiles(workflow)
            .minimum(workflow, step)
        else {
            return;
        };
        if step == "replan" && value == RefactorMinimum::Disabled {
            return;
        }
        let root = self.workflow_target_git_root.clone();
        let available = root
            .as_deref()
            .is_some_and(|root| self.workflow_target_settings_available(root));
        self.composer.popover = Some(ComposerPopover::Difficulty(DifficultyPicker {
            step: step.into(),
            target: self.target_input.as_str().into(),
            root,
            selected: OPTIONS
                .iter()
                .position(|minimum| *minimum == value)
                .expect("every minimum has a picker option"),
            return_focus: self.composer.focus,
            error: (!available).then(|| "Git target settings unavailable".into()),
        }));
    }

    pub(super) fn difficulty_key(&mut self, mut picker: DifficultyPicker, key: KeyEvent) {
        match key.code {
            KeyCode::Esc => return self.restore_workflow_dialog_focus(picker.return_focus),
            KeyCode::Up => picker.selected = previous_index(picker.selected, OPTIONS.len()),
            KeyCode::Down => picker.selected = next_index(picker.selected, OPTIONS.len()),
            KeyCode::Enter => match self.persist_difficulty(&picker) {
                Ok(()) => {
                    self.restore_workflow_dialog_focus(picker.return_focus);
                    self.reconcile_replan_focus();
                    return;
                }
                Err(error) => picker.error = Some(format!("{error:#}")),
            },
            _ => {}
        }
        self.composer.popover = Some(ComposerPopover::Difficulty(picker));
    }

    pub(in crate::tui) fn confirm_difficulty(&mut self, index: usize) {
        if index < OPTIONS.len()
            && let Some(ComposerPopover::Difficulty(picker)) = &mut self.composer.popover
        {
            picker.selected = index;
            self.handle_composer_popover_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        }
    }

    fn persist_difficulty(&mut self, picker: &DifficultyPicker) -> Result<()> {
        ensure!(
            self.ensure_workspace_owner("save minimum difficulty"),
            "Passive TUI cannot save settings"
        );
        let root = picker.root.as_deref().context("Git target unavailable")?;
        ensure!(
            self.composer.mode == ComposerMode::Workflow
                && self.focused_chat().is_none()
                && self.composer.workflow_id == crate::workflows::PLAN_IMPLEMENT_REVIEW_WORKFLOW_ID
                && matches!(picker.step.as_str(), "replan" | "refactor")
                && self.composer_workflow_step(&picker.step).is_some(),
            "Workflow changed"
        );
        ensure!(
            self.target_input == picker.target.as_str()
                && self.workflow_target_settings_available(root),
            "Git target changed or settings unavailable"
        );
        let target = crate::artifacts::normalize_existing_dir(&picker.target, "target")?;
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
        let value = OPTIONS[picker.selected];
        if picker.step == "replan" {
            harness_config::update_replan_minimum(root, value)?;
            config.replan.minimum_difficulty = value;
        } else {
            harness_config::update_refactor_minimum(root, value)?;
            config.refactor.minimum_difficulty = value;
        }
        self.invalidate_config_inputs();
        Ok(())
    }

    pub(super) fn render_difficulty(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        picker: &DifficultyPicker,
    ) {
        let title = format!("Minimum {} difficulty", picker.step);
        let hint = picker
            .root
            .as_deref()
            .filter(|root| *root != self.state_dir)
            .map(|root| {
                format!(
                    "Saves to {} for new tasks",
                    root.file_name().unwrap_or(root.as_str())
                )
            });
        let width = (display_width(&title) + 4)
            .max(hint.as_deref().map_or(0, display_width) + 2)
            .max(if picker.error.is_some() { 56 } else { 0 })
            .min(72) as u16;
        let mut errors = picker
            .error
            .as_deref()
            .map(|error| {
                wrap_display_columns(
                    error,
                    usize::from(width.min(area.width).saturating_sub(2)).max(1),
                )
            })
            .unwrap_or_default();
        let popup = self.composer_workflow_dropdown_rect(
            &picker.step,
            ComposerWorkflowField::Difficulty,
            width,
            OPTIONS.len() as u16 + 2 + u16::from(hint.is_some()) + errors.len().min(4) as u16,
            area,
        );
        clear_surface(frame, popup, self.palette);
        frame.render_widget(panel_block(title, self.palette), popup);
        self.layout.popover_hits.push(PopoverHit {
            area: popup,
            kind: PopoverHitKind::ComposerWorkflowDifficultyBody,
        });
        let inner = inner_panel_rect(popup);
        if inner.is_empty() {
            return;
        }
        let rows = usize::from(inner.height);
        // Keep the selected option and at least one error row on short terminals.
        let error_rows = rows
            .saturating_sub(OPTIONS.len())
            .max(1)
            .min(rows - 1)
            .min(4);
        errors.truncate(error_rows);
        let hint = hint.filter(|_| rows > OPTIONS.len() + errors.len());
        let count = OPTIONS
            .len()
            .min(rows - errors.len() - usize::from(hint.is_some()));
        let start = (picker.selected + 1).saturating_sub(count);
        let visible = start..start + count;
        self.push_popover_row_hits_in(
            inner,
            visible.clone(),
            0,
            PopoverHitKind::ComposerWorkflowDifficulty,
        );
        let mut lines = visible
            .map(|index| {
                let selected = index == picker.selected;
                let line = Line::from(format!(
                    "{} {}",
                    if selected { ">" } else { " " },
                    difficulty_option_label(OPTIONS[index])
                ));
                if selected {
                    line.style(self.palette.selection_style())
                } else {
                    line
                }
            })
            .collect::<Vec<_>>();
        if let Some(hint) = hint {
            lines.push(Line::styled(hint, self.palette.muted_style()));
        }
        for error in errors {
            lines.push(Line::styled(error, Style::default().fg(self.palette.error)));
        }
        frame.render_widget(Paragraph::new(lines), inner);
    }
}
