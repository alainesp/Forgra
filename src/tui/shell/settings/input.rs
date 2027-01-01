use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) enum SettingsActionTrigger {
    Keyboard,
    Mouse,
}

impl TuiApp {
    pub(in crate::tui) fn settings_sync_selected_side(&mut self) {
        if let SettingsSelection::Role(index) = self.settings.selection
            && let Some((_, side)) = settings_role_position(index)
        {
            self.settings.selected_side = side;
        }
    }

    fn settings_visual_role_count(mode: SettingsLayoutMode) -> usize {
        let general = settings_general_role_indices().len();
        let difficulty = crate::artifacts::Difficulty::DESCENDING.len();
        general
            + match mode {
                SettingsLayoutMode::Paired => difficulty,
                SettingsLayoutMode::Stacked => difficulty * 2,
            }
    }

    fn settings_visual_role_position(
        &self,
        role_index: usize,
        mode: SettingsLayoutMode,
    ) -> Option<(usize, Option<PlanDifficultySide>)> {
        if let Some(general) = settings_general_role_index(role_index) {
            return Some((general, None));
        }
        let (difficulty, side) = settings_role_position(role_index)?;
        let rank = settings_difficulty_rank(difficulty);
        let general_count = settings_general_role_indices().len();
        Some(match mode {
            SettingsLayoutMode::Paired => (general_count + rank, Some(side)),
            SettingsLayoutMode::Stacked => (general_count + rank * 2 + side.index(), Some(side)),
        })
    }

    fn settings_role_at_visual_row(
        &self,
        row: usize,
        mode: SettingsLayoutMode,
        paired_side: PlanDifficultySide,
    ) -> Option<(usize, Option<PlanDifficultySide>)> {
        let general = settings_general_role_indices();
        if row < general.len() {
            return Some((general[row], None));
        }
        let offset = row - general.len();
        let difficulties = crate::artifacts::Difficulty::DESCENDING;
        match mode {
            SettingsLayoutMode::Paired => {
                let difficulty = *difficulties.get(offset)?;
                Some((
                    settings_difficulty_role_index(difficulty, paired_side),
                    Some(paired_side),
                ))
            }
            SettingsLayoutMode::Stacked => {
                let difficulty = *difficulties.get(offset / 2)?;
                let side = if offset.is_multiple_of(2) {
                    PlanDifficultySide::Implement
                } else {
                    PlanDifficultySide::Review
                };
                Some((settings_difficulty_role_index(difficulty, side), Some(side)))
            }
        }
    }

    fn settings_set_role_index(&mut self, role_index: usize) {
        let role_index = role_index.min(settings_roles().len().saturating_sub(1));
        self.settings.selection = SettingsSelection::Role(role_index);
        if let Some((_, side)) = settings_role_position(role_index) {
            self.settings.selected_side = side;
        }
    }

    pub(in crate::tui) fn settings_select_role_from_hit(&mut self, role_index: usize) {
        self.settings_set_role_index(role_index);
    }

    fn settings_last_role_selection(&self) -> SettingsSelection {
        let role_index = match self.settings.layout_mode {
            SettingsLayoutMode::Paired => settings_difficulty_role_index(
                crate::artifacts::Difficulty::Low,
                self.settings.selected_side,
            ),
            SettingsLayoutMode::Stacked => settings_difficulty_role_index(
                crate::artifacts::Difficulty::Low,
                PlanDifficultySide::Review,
            ),
        };
        SettingsSelection::Role(role_index)
    }

    pub(in crate::tui) fn settings_review_enabled(&self) -> bool {
        self.forgra_config.review.minimum_impact != ReviewMinimum::Disabled
    }

    pub(in crate::tui) fn settings_classification_enabled(&self) -> bool {
        self.forgra_config.classification.enabled
    }

    pub(in crate::tui) fn settings_labeling_enabled(&self) -> bool {
        self.forgra_config.labeling.enabled
    }

    pub(in crate::tui) fn settings_action_disabled(&self, action: SettingsAction) -> bool {
        (action.requires_review() && !self.settings_review_enabled())
            || (action.requires_classification() && !self.settings_classification_enabled())
    }

    fn settings_move_selection(&mut self, forward: bool) {
        self.settings_sync_selected_side();
        let mode = self.settings.layout_mode;
        match self.settings.selection {
            SettingsSelection::Role(index) => {
                let Some((row, _)) = self.settings_visual_role_position(index, mode) else {
                    return;
                };
                let count = Self::settings_visual_role_count(mode);
                if forward {
                    if row + 1 >= count {
                        self.settings.selection =
                            SettingsSelection::Action(settings_first_action());
                        return;
                    }
                    let current_is_difficulty = settings_role_position(index).is_some();
                    let preserved_side = settings_role_position(index)
                        .map(|(_, side)| side)
                        .unwrap_or(PlanDifficultySide::Implement);
                    let target_side = if current_is_difficulty {
                        preserved_side
                    } else {
                        PlanDifficultySide::Implement
                    };
                    if let Some((target_index, target_role_side)) =
                        self.settings_role_at_visual_row(row + 1, mode, target_side)
                    {
                        self.settings.selection = SettingsSelection::Role(target_index);
                        if let Some(side) = target_role_side {
                            self.settings.selected_side = side;
                        }
                    }
                } else {
                    let target_row = if row == 0 { count - 1 } else { row - 1 };
                    let target_side = settings_role_position(index)
                        .map(|(_, side)| side)
                        .unwrap_or(self.settings.selected_side);
                    if let Some((target_index, target_role_side)) =
                        self.settings_role_at_visual_row(target_row, mode, target_side)
                    {
                        self.settings.selection = SettingsSelection::Role(target_index);
                        if let Some(side) = target_role_side {
                            self.settings.selected_side = side;
                        }
                    }
                }
            }
            SettingsSelection::Action(action) => {
                let review_enabled = self.settings_review_enabled();
                let classification_enabled = self.settings_classification_enabled();
                if forward {
                    self.settings.selection = SettingsSelection::Action(settings_next_action(
                        action,
                        review_enabled,
                        classification_enabled,
                    ));
                } else {
                    match settings_previous_action(action, review_enabled, classification_enabled) {
                        SettingsSelection::Action(previous) => {
                            self.settings.selection = SettingsSelection::Action(previous);
                        }
                        SettingsSelection::Role(_) => match self.settings_last_role_selection() {
                            SettingsSelection::Role(index) => {
                                self.settings_set_role_index(index);
                            }
                            other => self.settings.selection = other,
                        },
                    }
                }
            }
        }
    }

    pub(in crate::tui) fn settings_scroll_role_selection(&mut self, delta: isize) {
        if delta == 0 {
            return;
        }
        self.settings_sync_selected_side();
        let mode = self.settings.layout_mode;
        let SettingsSelection::Role(index) = self.settings.selection else {
            match self.settings_last_role_selection() {
                SettingsSelection::Role(index) => self.settings_set_role_index(index),
                other => self.settings.selection = other,
            }
            return;
        };
        let Some((row, current_side)) = self.settings_visual_role_position(index, mode) else {
            return;
        };
        let count = Self::settings_visual_role_count(mode);
        let target_row = if delta > 0 {
            (row + 1).min(count.saturating_sub(1))
        } else {
            row.saturating_sub(1)
        };
        if target_row == row {
            return;
        }
        let target_side = current_side.unwrap_or(if delta > 0 {
            PlanDifficultySide::Implement
        } else {
            self.settings.selected_side
        });
        if let Some((target_index, target_role_side)) =
            self.settings_role_at_visual_row(target_row, mode, target_side)
        {
            self.settings.selection = SettingsSelection::Role(target_index);
            if let Some(side) = target_role_side {
                self.settings.selected_side = side;
            }
        }
    }

    fn settings_cycle_column(&mut self, forward: bool) {
        if !self.settings.selection.is_role() {
            return;
        }
        self.settings_sync_selected_side();
        if let SettingsSelection::Role(index) = self.settings.selection
            && self.settings.layout_mode == SettingsLayoutMode::Paired
            && let Some((difficulty, side)) = settings_role_position(index)
        {
            let slot = side.index() * 5 + self.settings.selected_column.index();
            let next_slot = if forward {
                (slot + 1) % 10
            } else {
                (slot + 9) % 10
            };
            let next_side = if next_slot >= 5 {
                PlanDifficultySide::Review
            } else {
                PlanDifficultySide::Implement
            };
            if next_side != side {
                let new_index = settings_difficulty_role_index(difficulty, next_side);
                self.settings.selection = SettingsSelection::Role(new_index);
                self.settings.selected_side = next_side;
            }
            self.settings.selected_column = SettingsColumn::from_index(next_slot % 5);
            return;
        }
        self.settings.selected_column = if forward {
            self.settings.selected_column.next()
        } else {
            self.settings.selected_column.previous()
        };
    }

    fn settings_switch_difficulty_side(&mut self, target: PlanDifficultySide) -> bool {
        if self.settings.layout_mode != SettingsLayoutMode::Paired {
            return false;
        }
        let SettingsSelection::Role(index) = self.settings.selection else {
            return false;
        };
        let Some((difficulty, side)) = settings_role_position(index) else {
            return false;
        };
        if side != target {
            let new_index = settings_difficulty_role_index(difficulty, target);
            self.settings.selection = SettingsSelection::Role(new_index);
            self.settings.selected_side = target;
        }
        true
    }

    pub(in crate::tui) fn save_global_defaults(&mut self, replace: bool) {
        if !self.ensure_workspace_owner("save global defaults") {
            return;
        }
        let result = self
            .defaults_path
            .as_deref()
            .context("Cannot resolve home directory")
            .and_then(|path| crate::runtime_config::defaults::save(&self.state_dir, path, replace));
        match result {
            Ok(true) => {
                self.status_message = Some("Global defaults saved for future projects".into())
            }
            Ok(false) => {
                self.confirmation = Some((
                    "Replace global defaults for future projects?".into(),
                    ConfirmAction::ReplaceGlobalDefaults,
                ))
            }
            Err(error) => {
                self.error_message = Some(format!("Saving global defaults failed: {error:#}"))
            }
        }
    }

    #[cfg(test)]
    pub(in crate::tui) fn handle_settings_key(&mut self, key: KeyEvent) {
        let (app_tx, _) = mpsc::unbounded_channel();
        self.handle_settings_key_with_tx(key, &app_tx);
    }

    pub(in crate::tui) fn handle_settings_key_with_tx(
        &mut self,
        key: KeyEvent,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
    ) {
        if self.settings.page == SettingsPage::Prompts {
            self.handle_prompt_settings_key(key);
            return;
        }
        if self.settings.popover.is_some() {
            self.handle_settings_popover_key(key);
            return;
        }
        self.settings_sync_selected_side();
        match key.code {
            KeyCode::Char('p') => self.open_prompt_settings(),
            KeyCode::Char('h') => self.settings.page = SettingsPage::GitHub,
            KeyCode::Char('g') => self.settings.page = SettingsPage::General,
            _ if self.settings.page == SettingsPage::GitHub => self.github_key(key.code, app_tx),
            KeyCode::Down => self.settings_move_selection(true),
            KeyCode::Up => self.settings_move_selection(false),
            KeyCode::Tab => self.settings_cycle_column(true),
            KeyCode::BackTab => self.settings_cycle_column(false),
            KeyCode::Enter | KeyCode::Char(' ') => match self.settings.selection {
                SettingsSelection::Role(_) => self.open_settings_popover_for_column(),
                SettingsSelection::Action(action) => {
                    self.dispatch_settings_action(action, app_tx, SettingsActionTrigger::Keyboard);
                }
            },
            KeyCode::Left | KeyCode::Char('-') => {
                if !self.settings_switch_difficulty_side(PlanDifficultySide::Implement)
                    && let Some(action) = self.settings.selection.action()
                {
                    self.adjust_settings_action(action, -1);
                }
            }
            KeyCode::Right | KeyCode::Char('+') | KeyCode::Char('=') => {
                if !self.settings_switch_difficulty_side(PlanDifficultySide::Review)
                    && let Some(action) = self.settings.selection.action()
                {
                    self.adjust_settings_action(action, 1);
                }
            }
            _ => {}
        }
    }

    pub(in crate::tui) fn handle_settings_paste(&mut self, text: &str) {
        if self.settings.page == SettingsPage::Prompts {
            self.handle_prompt_settings_paste(text);
            return;
        }
        if self.settings.popover.is_some() {
            self.handle_settings_popover_paste(text);
        }
    }

    pub(in crate::tui) fn dispatch_settings_action(
        &mut self,
        action: SettingsAction,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
        trigger: SettingsActionTrigger,
    ) {
        if self.settings_action_disabled(action) {
            return;
        }
        self.settings_sync_selected_side();
        if self.settings.page == SettingsPage::GitHub {
            self.select_github_action(action);
        } else {
            self.settings.selection = SettingsSelection::Action(action);
        }
        if let Some(owner_action) = settings_owner_action(action, trigger)
            && !self.ensure_workspace_owner(owner_action)
        {
            return;
        }
        match action {
            SettingsAction::DefaultModeApproval => {
                let selected = settings_approval_entries()
                    .iter()
                    .position(|&policy| policy == self.chat_default_mode_approval)
                    .unwrap_or(0);
                self.settings.popover = Some(SettingsPopover::ChatDefaultApproval { selected });
            }
            SettingsAction::ModelQuestions => {
                let selected = crate::harness_config::ModelQuestionMode::ALL
                    .iter()
                    .position(|&mode| mode == self.forgra_config.questions.auto_answer)
                    .unwrap_or(0);
                self.settings.popover = Some(SettingsPopover::ModelQuestions { selected });
            }
            SettingsAction::MaxActiveTasks => {
                if trigger == SettingsActionTrigger::Keyboard {
                    self.reset_max_active_tasks();
                }
            }
            SettingsAction::Theme => {
                let selected = ThemeId::ALL
                    .iter()
                    .position(|&theme| theme == self.committed_theme_id)
                    .unwrap_or(0);
                self.settings.popover = Some(SettingsPopover::Theme { selected });
                self.theme_preview_active = true;
            }
            SettingsAction::ModelImages => self.cycle_model_images(1),
            SettingsAction::DashboardTaskAge => {
                if trigger == SettingsActionTrigger::Keyboard {
                    self.reset_dashboard_max_age_hours();
                }
            }
            SettingsAction::DashboardTasks => {
                let selected = DashboardTasksMode::ALL
                    .iter()
                    .position(|&mode| mode == self.dashboard_tasks_mode)
                    .unwrap_or(0);
                self.settings.popover = Some(SettingsPopover::DashboardTasks { selected });
            }
            SettingsAction::PlanClassification => {
                let selected = usize::from(!self.forgra_config.classification.enabled);
                self.settings.popover = Some(SettingsPopover::PlanClassification { selected });
            }
            SettingsAction::TaskLabeling => {
                let selected = usize::from(!self.forgra_config.labeling.enabled);
                self.settings.popover = Some(SettingsPopover::TaskLabeling { selected });
            }
            SettingsAction::AutoReviewReworks => {
                let selected = self.forgra_config.review.max_auto_reworks.count();
                self.settings.popover = Some(SettingsPopover::AutoReviewReworks { selected });
            }
            SettingsAction::ReviewEffort => {
                let selected = crate::harness_config::ReviewReworkEffort::ALL
                    .iter()
                    .position(|&value| {
                        value == self.forgra_config.review.rework_effort.unwrap_or_default()
                    })
                    .unwrap_or(1);
                self.settings.popover = Some(SettingsPopover::ReviewEffort { selected });
            }
            SettingsAction::MinimumReplanDifficulty
            | SettingsAction::MinimumAutoSubtaskDifficulty
            | SettingsAction::MinimumRefactorDifficulty => {
                let minimum = match action {
                    SettingsAction::MinimumReplanDifficulty => {
                        self.forgra_config.replan.minimum_difficulty
                    }
                    SettingsAction::MinimumAutoSubtaskDifficulty => {
                        self.forgra_config.subtasks.minimum_difficulty
                    }
                    SettingsAction::MinimumRefactorDifficulty => {
                        self.forgra_config.refactor.minimum_difficulty
                    }
                    _ => unreachable!("difficulty action"),
                };
                let selected = MINIMUM_DIFFICULTIES
                    .iter()
                    .position(|&value| value == minimum)
                    .unwrap_or(2);
                self.settings.popover =
                    Some(SettingsPopover::MinimumDifficulty { action, selected });
            }
            SettingsAction::MinimumReviewImpact => {
                let selected = REVIEW_IMPACTS
                    .iter()
                    .position(|&value| value == self.forgra_config.review.minimum_impact)
                    .unwrap_or(1);
                self.settings.popover = Some(SettingsPopover::ReviewImpact { selected });
            }
            SettingsAction::SaveGlobalDefaults => self.save_global_defaults(false),
            SettingsAction::RerunOnboarding => self.start_onboarding_from_settings(),
            SettingsAction::LabelDefinitions => self.open_label_definitions_popover(),
            SettingsAction::GitRemotePushAfterTaskDelivery => {
                self.toggle_remote_push_after_task_delivery();
            }
            SettingsAction::GitPrUiPreview => {
                self.toggle_pr_ui_preview();
            }
            SettingsAction::GitHubEnabled => self.toggle_github_enabled(),
            SettingsAction::GitHubSyncNow => {
                let _started = self.start_github_sync(app_tx);
            }
            SettingsAction::GitHubRepo => {
                self.open_github_settings_popover(GitHubSettingsField::Repo);
            }
            SettingsAction::GitHubAutoStartLabel => {
                self.open_github_settings_popover(GitHubSettingsField::AutoStartLabel);
            }
            SettingsAction::GitHubDefaultWorkflow => {
                self.open_github_picker(action);
            }
            SettingsAction::GitHubCreateLabels => {
                self.open_github_settings_popover(GitHubSettingsField::CreateLabels);
            }
            SettingsAction::GitHubPrMode => self.open_github_picker(action),
            SettingsAction::GitHubPrBase => {
                self.open_github_settings_popover(GitHubSettingsField::PrBase);
            }
        }
    }

    fn cycle_model_images(&mut self, delta: isize) {
        if !self.ensure_workspace_owner("update TUI settings") {
            return;
        }
        let modes = [ModelImages::Auto, ModelImages::Blocks, ModelImages::Labels];
        let index = modes
            .iter()
            .position(|&m| m == self.images.mode)
            .unwrap_or_default();
        let mode = modes[(index as isize + delta).rem_euclid(3) as usize];
        match crate::runtime_config::tui_document::update_model_images(&self.state_dir, mode) {
            Ok(()) => {
                self.images.mode = mode;
                self.images.invalidate();
            }
            Err(e) => self.error_message = Some(format!("TUI config save failed: {e:#}")),
        }
    }

    fn adjust_settings_action(&mut self, action: SettingsAction, delta: isize) {
        if let Some(owner_action) = settings_adjust_owner_action(action)
            && !self.ensure_workspace_owner(owner_action)
        {
            return;
        }
        match action {
            SettingsAction::MaxActiveTasks => self.adjust_max_active_tasks(delta),
            SettingsAction::Theme => {
                let values = ThemeId::ALL;
                let index = values
                    .iter()
                    .position(|&theme| theme == self.committed_theme_id)
                    .unwrap_or(0);
                let next =
                    values[((index as isize + delta).rem_euclid(values.len() as isize)) as usize];
                self.set_theme(next);
            }
            SettingsAction::ModelImages => self.cycle_model_images(delta),
            SettingsAction::DashboardTaskAge => self.adjust_dashboard_max_age_hours(delta),
            SettingsAction::DashboardTasks => {
                let values = DashboardTasksMode::ALL;
                let index = values
                    .iter()
                    .position(|&mode| mode == self.dashboard_tasks_mode)
                    .unwrap_or(0);
                let next =
                    values[(index as isize + delta).rem_euclid(values.len() as isize) as usize];
                self.set_dashboard_tasks_mode(next);
            }
            SettingsAction::ModelQuestions => {
                let values = crate::harness_config::ModelQuestionMode::ALL;
                let current = self.forgra_config.questions.auto_answer;
                let index = values.iter().position(|&mode| mode == current).unwrap_or(0);
                let next =
                    values[(index as isize + delta).rem_euclid(values.len() as isize) as usize];
                self.set_question_auto_answer(next);
            }
            _ => {}
        }
    }

    fn handle_settings_popover_paste(&mut self, text: &str) {
        let text = normalize_single_line_paste(text);
        if !text.is_empty() {
            self.settings.selection_removed = false;
        }
        let Some(popover) = self.settings.popover.take() else {
            return;
        };
        match popover {
            SettingsPopover::Model {
                mut value,
                selected_entry,
            } => {
                if selected_entry.is_some() {
                    value.clear();
                }
                value.push_str(&text);
                self.settings.popover = Some(SettingsPopover::Model {
                    value,
                    selected_entry: None,
                });
            }
            SettingsPopover::Effort {
                mut value,
                selected_entry,
            } => {
                if selected_entry.is_some() {
                    value.clear();
                }
                value.push_str(&text);
                self.settings.popover = Some(SettingsPopover::Effort {
                    value,
                    selected_entry: None,
                });
            }
            SettingsPopover::LabelDefinitions { mut edit } => {
                handle_dialog_text_edit_paste(&mut edit, &text);
                self.settings.popover = Some(SettingsPopover::LabelDefinitions { edit });
            }
            SettingsPopover::GitHubText { field, mut edit } => {
                handle_dialog_text_edit_paste(&mut edit, &text);
                self.settings.popover = Some(SettingsPopover::GitHubText { field, edit });
            }
            other => {
                self.settings.popover = Some(other);
            }
        }
    }

    fn save_chat_default_mode_approval(&mut self, selected: usize) {
        let Some(&policy) = settings_approval_entries().get(selected) else {
            return;
        };
        if !self.ensure_workspace_owner("update TUI settings") {
            self.settings.popover = Some(SettingsPopover::ChatDefaultApproval { selected });
            return;
        }
        match save_tui_chat_default_mode_approval_config(&self.state_dir, policy) {
            Ok(()) => {
                self.apply_chat_default_mode_approval(policy);
                self.config_warning = None;
                self.status_message =
                    Some(format!("Default mode approval {}", policy.display_label()));
            }
            Err(error) => {
                self.error_message = Some(format!("TUI config save failed: {error:#}"));
            }
        }
    }

    fn apply_minimum_difficulty(&mut self, action: SettingsAction, selected: usize) {
        let Some(step) = difficulty_minimum_step(action) else {
            return;
        };
        let Some(&minimum) = MINIMUM_DIFFICULTIES.get(selected) else {
            return;
        };
        if !self.ensure_workspace_owner("update TUI settings") {
            return;
        }
        let result = match action {
            SettingsAction::MinimumReplanDifficulty => {
                crate::harness_config::update_replan_minimum(&self.state_dir, minimum)
            }
            SettingsAction::MinimumAutoSubtaskDifficulty => {
                crate::harness_config::update_subtasks_minimum(&self.state_dir, minimum)
            }
            SettingsAction::MinimumRefactorDifficulty => {
                crate::harness_config::update_refactor_minimum(&self.state_dir, minimum)
            }
            _ => return,
        };
        match result {
            Ok(()) => {
                self.invalidate_config_inputs();
                match action {
                    SettingsAction::MinimumReplanDifficulty => {
                        self.forgra_config.replan.minimum_difficulty = minimum;
                        self.reconcile_replan_focus();
                    }
                    SettingsAction::MinimumAutoSubtaskDifficulty => {
                        self.forgra_config.subtasks.minimum_difficulty = minimum;
                    }
                    SettingsAction::MinimumRefactorDifficulty => {
                        self.forgra_config.refactor.minimum_difficulty = minimum;
                    }
                    _ => {}
                }
            }
            Err(error) => {
                self.error_message = Some(format!(
                    "Saving {} difficulty failed: {error:#}",
                    step.to_ascii_lowercase()
                ));
            }
        }
    }

    fn apply_task_labeling(&mut self, enabled: bool) {
        if !self.ensure_workspace_owner("update TUI settings") {
            return;
        }
        match crate::harness_config::update_labeling_enabled(&self.state_dir, enabled) {
            Ok(()) => {
                self.forgra_config.labeling.enabled = enabled;
                self.invalidate_config_inputs();
                self.harness_limits_refresh_due = true;
                self.error_message = None;
                self.status_message = Some(if enabled {
                    "Task labeling enabled".to_owned()
                } else {
                    "Task labeling disabled".to_owned()
                });
            }
            Err(error) => {
                self.error_message = Some(format!("Saving task labeling failed: {error:#}"));
            }
        }
    }

    fn apply_plan_classification(&mut self, enabled: bool) {
        if !self.ensure_workspace_owner("update TUI settings") {
            return;
        }
        match crate::harness_config::update_classification_enabled(&self.state_dir, enabled) {
            Ok(()) => {
                self.forgra_config.classification.enabled = enabled;
                self.invalidate_config_inputs();
                self.harness_limits_refresh_due = true;
                self.error_message = None;
                self.status_message = Some(if enabled {
                    "Plan classification enabled".to_owned()
                } else {
                    "Plan classification disabled".to_owned()
                });
            }
            Err(error) => {
                self.error_message = Some(format!("Saving Plan classification failed: {error:#}"));
            }
        }
    }

    pub(in crate::tui) fn handle_settings_popover_key(&mut self, key: KeyEvent) {
        // Only editing or navigating can resolve a vanished highlight.
        if composer_text_char(key).is_some()
            || matches!(
                key.code,
                KeyCode::Backspace | KeyCode::Down | KeyCode::Up | KeyCode::Tab | KeyCode::BackTab
            )
        {
            self.settings.selection_removed = false;
        }
        let Some(popover) = self.settings.popover.take() else {
            return;
        };
        if let SettingsPopover::Model { selected_entry, .. }
        | SettingsPopover::Effort { selected_entry, .. } = &popover
            && self.settings.selection_removed
            && selected_entry.is_none()
            && key.code == KeyCode::Enter
        {
            self.settings.popover = Some(popover);
            return;
        }
        match popover {
            SettingsPopover::AutoReviewReworks { mut selected } => {
                if !self.settings_review_enabled() {
                    return;
                }
                let count = crate::harness_config::AutoReviewReworks::ALL.len();
                match key.code {
                    KeyCode::Esc => return,
                    KeyCode::Up | KeyCode::BackTab => selected = (selected + count - 1) % count,
                    KeyCode::Down | KeyCode::Tab => selected = (selected + 1) % count,
                    KeyCode::Enter => {
                        let limit = crate::harness_config::AutoReviewReworks::ALL[selected];
                        if self.ensure_workspace_owner("update review settings") {
                            match crate::harness_config::update_auto_review_reworks(
                                &self.state_dir,
                                limit,
                            ) {
                                Ok(()) => {
                                    self.invalidate_config_inputs();
                                    self.forgra_config.review.max_auto_reworks = limit;
                                }
                                Err(error) => self.error_message = Some(format!("{error:#}")),
                            }
                        }
                        return;
                    }
                    _ => {}
                }
                self.settings.popover = Some(SettingsPopover::AutoReviewReworks { selected });
            }
            SettingsPopover::ReviewEffort { mut selected } => {
                if !self.settings_review_enabled() {
                    return;
                }
                let count = crate::harness_config::ReviewReworkEffort::ALL.len();
                match key.code {
                    KeyCode::Esc => return,
                    KeyCode::Up | KeyCode::BackTab => selected = (selected + count - 1) % count,
                    KeyCode::Down | KeyCode::Tab => selected = (selected + 1) % count,
                    KeyCode::Enter => {
                        let effort = crate::harness_config::ReviewReworkEffort::ALL[selected];
                        if self.ensure_workspace_owner("update review settings") {
                            match crate::harness_config::update_review_effort(
                                &self.state_dir,
                                effort,
                            ) {
                                Ok(()) => {
                                    self.invalidate_config_inputs();
                                    self.forgra_config.review.rework_effort = Some(effort);
                                }
                                Err(error) => self.error_message = Some(format!("{error:#}")),
                            }
                        }
                        return;
                    }
                    _ => {}
                }
                self.settings.popover = Some(SettingsPopover::ReviewEffort { selected });
            }
            SettingsPopover::ReviewImpact { mut selected } => {
                let count = REVIEW_IMPACTS.len();
                match key.code {
                    KeyCode::Esc => return,
                    KeyCode::Up | KeyCode::BackTab => selected = (selected + count - 1) % count,
                    KeyCode::Down | KeyCode::Tab => selected = (selected + 1) % count,
                    KeyCode::Enter => {
                        let minimum = REVIEW_IMPACTS[selected];
                        if self.ensure_workspace_owner("update review settings") {
                            match crate::harness_config::update_review_minimum(
                                &self.state_dir,
                                minimum,
                            ) {
                                Ok(()) => {
                                    self.invalidate_config_inputs();
                                    self.forgra_config.review.minimum_impact = minimum;
                                }
                                Err(error) => self.error_message = Some(format!("{error:#}")),
                            }
                        }
                        return;
                    }
                    _ => {}
                }
                self.settings.popover = Some(SettingsPopover::ReviewImpact { selected });
            }
            SettingsPopover::PlanClassification { mut selected } => {
                let count = PLAN_CLASSIFICATION_LABELS.len();
                match key.code {
                    KeyCode::Esc => return,
                    KeyCode::Up | KeyCode::BackTab => selected = (selected + count - 1) % count,
                    KeyCode::Down | KeyCode::Tab => selected = (selected + 1) % count,
                    KeyCode::Enter => {
                        self.apply_plan_classification(selected == 0);
                        return;
                    }
                    _ => {}
                }
                self.settings.popover = Some(SettingsPopover::PlanClassification { selected });
            }
            SettingsPopover::TaskLabeling { mut selected } => {
                let count = TASK_LABELING_LABELS.len();
                match key.code {
                    KeyCode::Esc => return,
                    KeyCode::Up | KeyCode::BackTab => selected = (selected + count - 1) % count,
                    KeyCode::Down | KeyCode::Tab => selected = (selected + 1) % count,
                    KeyCode::Enter => {
                        self.apply_task_labeling(selected == 0);
                        return;
                    }
                    _ => {}
                }
                self.settings.popover = Some(SettingsPopover::TaskLabeling { selected });
            }
            SettingsPopover::MinimumDifficulty {
                action,
                mut selected,
            } => {
                if action.requires_classification() && !self.settings_classification_enabled() {
                    return;
                }
                let count = MINIMUM_DIFFICULTIES.len();
                match key.code {
                    KeyCode::Esc => return,
                    KeyCode::Up | KeyCode::BackTab => selected = (selected + count - 1) % count,
                    KeyCode::Down | KeyCode::Tab => selected = (selected + 1) % count,
                    KeyCode::Enter => {
                        self.apply_minimum_difficulty(action, selected);
                        return;
                    }
                    _ => {}
                }
                self.settings.popover =
                    Some(SettingsPopover::MinimumDifficulty { action, selected });
            }
            SettingsPopover::ChatDefaultApproval { mut selected } => {
                let count = settings_approval_entries().len();
                match key.code {
                    KeyCode::Esc => return,
                    KeyCode::Up | KeyCode::BackTab => selected = (selected + count - 1) % count,
                    KeyCode::Down | KeyCode::Tab => selected = (selected + 1) % count,
                    KeyCode::Enter => {
                        self.save_chat_default_mode_approval(selected);
                        return;
                    }
                    _ => {}
                }
                self.settings.popover = Some(SettingsPopover::ChatDefaultApproval { selected });
            }
            SettingsPopover::ModelQuestions { mut selected } => {
                let values = crate::harness_config::ModelQuestionMode::ALL;
                let count = values.len();
                match key.code {
                    KeyCode::Esc => return,
                    KeyCode::Up | KeyCode::BackTab => selected = (selected + count - 1) % count,
                    KeyCode::Down | KeyCode::Tab => selected = (selected + 1) % count,
                    KeyCode::Enter => {
                        if let Some(&mode) = values.get(selected) {
                            self.set_question_auto_answer(mode);
                        }
                        return;
                    }
                    _ => {}
                }
                self.settings.popover = Some(SettingsPopover::ModelQuestions { selected });
            }
            SettingsPopover::Theme { selected } => {
                let count = ThemeId::ALL.len();
                let mut selected = selected.min(count - 1);
                match key.code {
                    KeyCode::Esc => {
                        self.restore_committed_theme();
                        return;
                    }
                    KeyCode::Up | KeyCode::BackTab => {
                        selected = (selected + count - 1) % count;
                        self.preview_theme(ThemeId::ALL[selected]);
                    }
                    KeyCode::Down | KeyCode::Tab => {
                        selected = (selected + 1) % count;
                        self.preview_theme(ThemeId::ALL[selected]);
                    }
                    KeyCode::Enter => {
                        self.set_theme(ThemeId::ALL[selected]);
                        return;
                    }
                    _ => {}
                }
                self.settings.popover = Some(SettingsPopover::Theme { selected });
            }
            SettingsPopover::DashboardTasks { mut selected } => {
                let values = DashboardTasksMode::ALL;
                let count = values.len();
                match key.code {
                    KeyCode::Esc => return,
                    KeyCode::Up | KeyCode::BackTab => selected = (selected + count - 1) % count,
                    KeyCode::Down | KeyCode::Tab => selected = (selected + 1) % count,
                    KeyCode::Enter => {
                        if let Some(&mode) = values.get(selected) {
                            self.set_dashboard_tasks_mode(mode);
                        }
                        return;
                    }
                    _ => {}
                }
                self.settings.popover = Some(SettingsPopover::DashboardTasks { selected });
            }
            SettingsPopover::GitHubPicker { action, selected } => {
                self.github_picker_key(action, selected, key.code)
            }
            SettingsPopover::Harness { mut selected } => {
                let role = self.selected_settings_role();
                let entries = self.settings_harness_choices(role);
                let count = entries.len();
                match key.code {
                    KeyCode::Esc => {}
                    KeyCode::Down | KeyCode::Tab => {
                        selected = next_index(selected, count);
                        self.settings.popover = Some(SettingsPopover::Harness { selected });
                    }
                    KeyCode::Up | KeyCode::BackTab => {
                        selected = previous_index(selected, count);
                        self.settings.popover = Some(SettingsPopover::Harness { selected });
                    }
                    KeyCode::Enter => {
                        if !self.ensure_workspace_owner("update settings profile") {
                            self.settings.popover = Some(SettingsPopover::Harness { selected });
                            return;
                        }
                        if let Some(HarnessChoice::Enable(harness)) = entries.get(selected).copied()
                        {
                            self.enable_harness_in_settings(role, selected, harness);
                            return;
                        }
                        if entries.get(selected) == Some(&HarnessChoice::FollowAsk) {
                            match crate::harness_config::follow_ask(&self.state_dir) {
                                Ok(()) => {
                                    self.invalidate_config_inputs();
                                    (self.forgra_config, self.error_message) =
                                        load_forgra_config(&self.state_dir);
                                    self.status_message = Some("Explain follows Ask".into());
                                }
                                Err(error) => self.error_message = Some(format!("{error:#}")),
                            }
                            return;
                        }
                        if let Some(HarnessChoice::Provider(harness)) =
                            entries.get(selected).copied()
                        {
                            let mut profile = self.settings_edit_profile(role);
                            let harness_changed = profile.harness != harness;
                            if harness_changed {
                                profile.model = None;
                                profile.effort = None;
                                profile.opencode_agent = None;
                            }
                            if harness != HarnessKind::Codex
                                || profile.harness != HarnessKind::Codex
                            {
                                profile.codex_sandbox = None;
                                profile.codex_service_tier = None;
                            }
                            if harness == HarnessKind::OpenCode
                                && (harness_changed || !role.read_only_role())
                            {
                                self.forgra_config
                                    .opencode_selection(role, &profile)
                                    .apply(&mut profile);
                            }
                            profile.harness = harness;
                            self.save_role_profile(role, profile);
                        }
                    }
                    _ => self.settings.popover = Some(SettingsPopover::Harness { selected }),
                }
            }
            SettingsPopover::Model {
                mut value,
                mut selected_entry,
            } => {
                let role = self.selected_settings_role();
                let entries = self.settings_model_entries_for_query(role, &value);
                match key.code {
                    KeyCode::Esc => {}
                    KeyCode::Backspace => {
                        value.pop();
                        selected_entry = None;
                        self.settings.popover = Some(SettingsPopover::Model {
                            value,
                            selected_entry,
                        });
                    }
                    KeyCode::Char(ch) if composer_text_char(key).is_some() => {
                        if selected_entry.is_some() {
                            value.clear();
                        }
                        value.push(ch);
                        selected_entry = None;
                        self.settings.popover = Some(SettingsPopover::Model {
                            value,
                            selected_entry,
                        });
                    }
                    KeyCode::Down | KeyCode::Tab => {
                        selected_entry = next_optional_index(selected_entry, entries.len());
                        self.settings.popover = Some(SettingsPopover::Model {
                            value,
                            selected_entry,
                        });
                    }
                    KeyCode::Up | KeyCode::BackTab => {
                        selected_entry = previous_optional_index(selected_entry, entries.len());
                        self.settings.popover = Some(SettingsPopover::Model {
                            value,
                            selected_entry,
                        });
                    }
                    KeyCode::Enter => {
                        if !self.ensure_workspace_owner("update settings profile") {
                            self.settings.popover = Some(SettingsPopover::Model {
                                value,
                                selected_entry,
                            });
                            return;
                        }
                        let model = selected_entry
                            .and_then(|index| entries.get(index).map(|entry| entry.value.clone()))
                            .unwrap_or(value);
                        let mut profile = self.settings_edit_profile(role);
                        if profile.harness == HarnessKind::OpenCode && model.trim().is_empty() {
                            crate::harness_config::OpenCodeSelection::defaults(
                                role,
                                self.forgra_config.model_preset,
                            )
                            .apply(&mut profile);
                        } else {
                            profile.select_model(&self.model_catalog, &model);
                        }
                        if profile.harness.real_kind() == HarnessKind::OpenCode {
                            self.probe_opencode_model(profile.model.as_deref().unwrap_or_default());
                        }
                        let resolved =
                            crate::harness_config::effective_profile_from_base_with_preset(
                                &self.model_catalog,
                                Some(role),
                                profile.clone(),
                                self.forgra_config.model_preset,
                            );
                        if let Some(speed) = self.model_catalog.speed_downgrade(
                            resolved.model.as_deref(),
                            profile.codex_service_tier.unwrap_or_default(),
                        ) {
                            profile.codex_service_tier = Some(speed);
                        }
                        self.save_role_profile(role, profile);
                    }
                    _ => {
                        self.settings.popover = Some(SettingsPopover::Model {
                            value,
                            selected_entry,
                        });
                    }
                }
            }
            SettingsPopover::Effort {
                mut value,
                mut selected_entry,
            } => {
                let role = self.selected_settings_role();
                let entries = self.settings_effort_entries_for_query(role, &value);
                match key.code {
                    KeyCode::Esc => {}
                    KeyCode::Backspace => {
                        value.pop();
                        selected_entry = None;
                        self.settings.popover = Some(SettingsPopover::Effort {
                            value,
                            selected_entry,
                        });
                    }
                    KeyCode::Char(ch) if composer_text_char(key).is_some() => {
                        if selected_entry.is_some() {
                            value.clear();
                        }
                        value.push(ch);
                        selected_entry = None;
                        self.settings.popover = Some(SettingsPopover::Effort {
                            value,
                            selected_entry,
                        });
                    }
                    KeyCode::Down | KeyCode::Tab => {
                        selected_entry = next_optional_index(selected_entry, entries.len());
                        self.settings.popover = Some(SettingsPopover::Effort {
                            value,
                            selected_entry,
                        });
                    }
                    KeyCode::Up | KeyCode::BackTab => {
                        selected_entry = previous_optional_index(selected_entry, entries.len());
                        self.settings.popover = Some(SettingsPopover::Effort {
                            value,
                            selected_entry,
                        });
                    }
                    KeyCode::Enter => {
                        if !self.ensure_workspace_owner("update settings profile") {
                            self.settings.popover = Some(SettingsPopover::Effort {
                                value,
                                selected_entry,
                            });
                            return;
                        }
                        let effort = selected_entry
                            .and_then(|index| entries.get(index).map(|entry| entry.value.clone()))
                            .unwrap_or(value);
                        let mut profile = self.settings_edit_profile(role);
                        let harness = profile.harness;
                        if harness == HarnessKind::OpenCode
                            && profile.model.is_none()
                            && !role.read_only_role()
                        {
                            crate::harness_config::OpenCodeSelection::defaults(
                                role,
                                self.forgra_config.model_preset,
                            )
                            .apply(&mut profile);
                        }
                        profile.effort = normalized_optional_value(Some(&effort))
                            .filter(|effort| !is_default_acp_effort(harness, effort));
                        self.save_role_profile(role, profile);
                    }
                    _ => {
                        self.settings.popover = Some(SettingsPopover::Effort {
                            value,
                            selected_entry,
                        });
                    }
                }
            }
            SettingsPopover::Speed { mut selected } => {
                let role = self.selected_settings_role();
                let entries = self.settings_speed_entries(role);
                match key.code {
                    KeyCode::Esc => {}
                    KeyCode::Down | KeyCode::Tab => {
                        selected = next_index(selected, entries.len());
                        self.settings.popover = Some(SettingsPopover::Speed { selected });
                    }
                    KeyCode::Up | KeyCode::BackTab => {
                        selected = previous_index(selected, entries.len());
                        self.settings.popover = Some(SettingsPopover::Speed { selected });
                    }
                    KeyCode::Enter => {
                        if !self.ensure_workspace_owner("update settings profile") {
                            self.settings.popover = Some(SettingsPopover::Speed { selected });
                            return;
                        }
                        if let Some((_, tier, true)) = entries.get(selected) {
                            let mut profile = self.settings_edit_profile(role);
                            if profile.harness.real_kind() == HarnessKind::Codex {
                                profile.codex_service_tier = *tier;
                                self.save_role_profile(role, profile);
                            }
                        } else {
                            self.settings.popover = Some(SettingsPopover::Speed { selected });
                        }
                    }
                    _ => self.settings.popover = Some(SettingsPopover::Speed { selected }),
                }
            }
            SettingsPopover::Approval { mut selected } => {
                if self.selected_settings_role().read_only_role() {
                    return;
                }
                let entries = settings_approval_entries();
                match key.code {
                    KeyCode::Esc => {}
                    KeyCode::Down | KeyCode::Tab => {
                        selected = next_index(selected, entries.len());
                        self.settings.popover = Some(SettingsPopover::Approval { selected });
                    }
                    KeyCode::Up | KeyCode::BackTab => {
                        selected = previous_index(selected, entries.len());
                        self.settings.popover = Some(SettingsPopover::Approval { selected });
                    }
                    KeyCode::Enter => {
                        if !self.ensure_workspace_owner("update settings profile") {
                            self.settings.popover = Some(SettingsPopover::Approval { selected });
                            return;
                        }
                        if let Some(policy) = entries.get(selected).copied() {
                            let role = self.selected_settings_role();
                            let mut profile = self.settings_edit_profile(role);
                            profile.approval_policy = Some(policy);
                            self.save_role_profile(role, profile);
                        }
                    }
                    _ => self.settings.popover = Some(SettingsPopover::Approval { selected }),
                }
            }
            SettingsPopover::LabelDefinitions { mut edit } => match key.code {
                KeyCode::Esc => {}
                _ => match handle_dialog_text_edit_key(&mut edit, key) {
                    DialogTextEditKeyAction::Submit => {
                        match parse_label_definition_tokens(&edit.trimmed_text()) {
                            Ok(definitions) => {
                                if !self.ensure_workspace_owner("update label definitions") {
                                    self.settings.popover =
                                        Some(SettingsPopover::LabelDefinitions { edit });
                                    return;
                                }
                                self.persist_label_definitions(definitions);
                            }
                            Err(error) => {
                                self.error_message =
                                    Some(format!("Label definitions invalid: {error:#}"));
                                self.settings.popover =
                                    Some(SettingsPopover::LabelDefinitions { edit });
                            }
                        }
                    }
                    DialogTextEditKeyAction::Edited | DialogTextEditKeyAction::Ignored => {
                        self.settings.popover = Some(SettingsPopover::LabelDefinitions { edit });
                    }
                },
            },
            SettingsPopover::GitHubText { field, mut edit } => match key.code {
                KeyCode::Esc => {}
                _ => match handle_dialog_text_edit_key(&mut edit, key) {
                    DialogTextEditKeyAction::Submit => {
                        if !self.ensure_workspace_owner("update GitHub settings") {
                            self.settings.popover =
                                Some(SettingsPopover::GitHubText { field, edit });
                            return;
                        }
                        match self.edited_github_settings(field, edit.trimmed_text()) {
                            Ok(settings) => {
                                if !self.persist_github_settings(
                                    github_settings_field_title(field),
                                    &settings,
                                ) {
                                    self.settings.popover =
                                        Some(SettingsPopover::GitHubText { field, edit });
                                }
                            }
                            Err(error) => {
                                self.error_message =
                                    Some(format!("GitHub setting invalid: {error:#}"));
                                self.settings.popover =
                                    Some(SettingsPopover::GitHubText { field, edit });
                            }
                        }
                    }
                    DialogTextEditKeyAction::Edited | DialogTextEditKeyAction::Ignored => {
                        self.settings.popover = Some(SettingsPopover::GitHubText { field, edit });
                    }
                },
            },
        }
    }
}

fn settings_owner_action(
    action: SettingsAction,
    trigger: SettingsActionTrigger,
) -> Option<&'static str> {
    match action {
        SettingsAction::DefaultModeApproval => Some("update TUI settings"),
        SettingsAction::ModelQuestions => Some("update settings"),
        SettingsAction::DashboardTasks | SettingsAction::Theme => Some("update TUI settings"),
        SettingsAction::PlanClassification
        | SettingsAction::TaskLabeling
        | SettingsAction::AutoReviewReworks
        | SettingsAction::ReviewEffort
        | SettingsAction::MinimumReplanDifficulty
        | SettingsAction::MinimumAutoSubtaskDifficulty
        | SettingsAction::MinimumRefactorDifficulty
        | SettingsAction::MinimumReviewImpact
        | SettingsAction::GitRemotePushAfterTaskDelivery
        | SettingsAction::GitPrUiPreview => Some("update TUI settings"),
        SettingsAction::MaxActiveTasks | SettingsAction::DashboardTaskAge
            if trigger == SettingsActionTrigger::Keyboard =>
        {
            Some("update TUI settings")
        }
        SettingsAction::GitHubEnabled | SettingsAction::GitHubPrMode => {
            Some("update GitHub settings")
        }
        SettingsAction::GitHubSyncNow => Some("sync trackers"),
        _ => None,
    }
}

fn settings_adjust_owner_action(action: SettingsAction) -> Option<&'static str> {
    match action {
        SettingsAction::MaxActiveTasks
        | SettingsAction::DashboardTaskAge
        | SettingsAction::DashboardTasks
        | SettingsAction::Theme => Some("update TUI settings"),
        SettingsAction::ModelQuestions => Some("update settings"),
        _ => None,
    }
}
