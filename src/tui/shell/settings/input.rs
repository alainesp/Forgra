use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) enum SettingsActionTrigger {
    Keyboard,
    Mouse,
}

impl TuiApp {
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
        match key.code {
            KeyCode::Char('a') if self.settings.selection.is_role() => {
                self.pick_agent(Some(self.selected_settings_role()))
            }
            KeyCode::F(6) => self.check_opencode(app_tx),
            KeyCode::F(7) => self.copy_login(),
            KeyCode::Char('p') => self.open_prompt_settings(),
            KeyCode::Char('h') => self.settings.page = SettingsPage::GitHub,
            KeyCode::Char('g') => self.settings.page = SettingsPage::General,
            _ if self.settings.page == SettingsPage::GitHub => self.github_key(key.code, app_tx),
            KeyCode::Down => {
                self.settings.selection = next_settings_selection(self.settings.selection);
            }
            KeyCode::Up => {
                self.settings.selection = previous_settings_selection(self.settings.selection);
            }
            KeyCode::Tab => {
                if self.settings.selection.is_role() {
                    self.settings.selected_column = self.settings.selected_column.next();
                }
            }
            KeyCode::BackTab => {
                if self.settings.selection.is_role() {
                    self.settings.selected_column = self.settings.selected_column.previous();
                }
            }
            KeyCode::Enter | KeyCode::Char(' ') => match self.settings.selection {
                SettingsSelection::Role(_) => self.open_settings_popover_for_column(),
                SettingsSelection::Action(action) => {
                    self.dispatch_settings_action(action, app_tx, SettingsActionTrigger::Keyboard);
                }
            },
            KeyCode::Left | KeyCode::Char('-') => {
                if let Some(action) = self.settings.selection.action() {
                    self.adjust_settings_action(action, -1);
                }
            }
            KeyCode::Right | KeyCode::Char('+') | KeyCode::Char('=') => {
                if let Some(action) = self.settings.selection.action() {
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
            SettingsAction::MaxActiveTasks => {
                if trigger == SettingsActionTrigger::Keyboard {
                    self.reset_max_active_tasks();
                }
            }
            SettingsAction::DashboardTaskAge => {
                if trigger == SettingsActionTrigger::Keyboard {
                    self.reset_dashboard_max_age_hours();
                }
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

    fn adjust_settings_action(&mut self, action: SettingsAction, delta: isize) {
        if let Some(owner_action) = settings_adjust_owner_action(action)
            && !self.ensure_workspace_owner(owner_action)
        {
            return;
        }
        match action {
            SettingsAction::MaxActiveTasks => self.adjust_max_active_tasks(delta),
            SettingsAction::DashboardTaskAge => self.adjust_dashboard_max_age_hours(delta),
            _ => {}
        }
    }

    fn handle_settings_popover_paste(&mut self, text: &str) {
        let text = normalize_single_line_paste(text);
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

    pub(in crate::tui) fn handle_settings_popover_key(&mut self, key: KeyEvent) {
        let Some(popover) = self.settings.popover.take() else {
            return;
        };
        match popover {
            SettingsPopover::ReviewEffort { mut selected } => {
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
                                    self.invalidate_pending_project_refresh();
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
                                    self.invalidate_pending_project_refresh();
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
            SettingsPopover::GitHubPicker { action, selected } => {
                self.github_picker_key(action, selected, key.code)
            }
            SettingsPopover::Harness { mut selected } => {
                let role = self.selected_settings_role();
                let profile = self.effective_role_profile(role);
                let entries = self.harness_picker_entries(profile.harness);
                let count = entries.len() + usize::from(role == HarnessRole::Explain);
                match key.code {
                    KeyCode::Esc => self.settings.rendered_full_access = None,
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
                        if role == HarnessRole::Explain && selected == entries.len() {
                            match crate::harness_config::follow_ask(&self.state_dir) {
                                Ok(()) => {
                                    self.invalidate_pending_project_refresh();
                                    (self.forgra_config, self.error_message) =
                                        load_forgra_config(&self.state_dir);
                                    self.status_message = Some("Explain follows Ask".into());
                                }
                                Err(error) => self.error_message = Some(format!("{error:#}")),
                            }
                            return;
                        }
                        if let Some(harness) = entries.get(selected).copied() {
                            let mut profile = self.settings_edit_profile(role);
                            if profile.approval_policy == Some(ApprovalPolicy::FullAccess)
                                && !self.settings.rendered_full_access.take().is_some_and(
                                    |(shown_role, shown)| {
                                        shown_role == role
                                            && shown.get(selected) == Some(&Some(harness))
                                    },
                                )
                            {
                                self.error_message =
                                    Some("Show the full provider details and select again.".into());
                                return;
                            }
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
                                && (harness_changed || role != HarnessRole::Explain)
                            {
                                self.forgra_config
                                    .opencode_selection(role, &profile)
                                    .apply(&mut profile);
                            }
                            profile.harness = harness;
                            self.save_role_profile(role, profile, TrustIntent::Authorize);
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
                            crate::harness_config::OpenCodeSelection::defaults(role)
                                .apply(&mut profile);
                        } else {
                            profile.select_model(&self.model_catalog, &model);
                        }
                        if profile.harness.real_kind() == HarnessKind::OpenCode {
                            self.probe_opencode_model(profile.model.as_deref().unwrap_or_default());
                        }
                        let resolved = crate::harness_config::effective_profile_from_base(
                            &self.model_catalog,
                            Some(role),
                            profile.clone(),
                        );
                        if let Some(speed) = self.model_catalog.speed_downgrade(
                            resolved.model.as_deref(),
                            profile.codex_service_tier.unwrap_or_default(),
                        ) {
                            profile.codex_service_tier = Some(speed);
                        }
                        self.save_role_profile(role, profile, TrustIntent::Preserve);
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
                            && role != HarnessRole::Explain
                        {
                            crate::harness_config::OpenCodeSelection::defaults(role)
                                .apply(&mut profile);
                        }
                        profile.effort = normalized_optional_value(Some(&effort))
                            .filter(|effort| !is_default_acp_effort(harness, effort));
                        self.save_role_profile(role, profile, TrustIntent::Preserve);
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
                                self.save_role_profile(role, profile, TrustIntent::Preserve);
                            }
                        } else {
                            self.settings.popover = Some(SettingsPopover::Speed { selected });
                        }
                    }
                    _ => self.settings.popover = Some(SettingsPopover::Speed { selected }),
                }
            }
            SettingsPopover::Approval { mut selected } => {
                if self.selected_settings_role() == HarnessRole::Explain {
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
                            self.save_role_profile(role, profile, TrustIntent::Authorize);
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
        SettingsAction::ReviewEffort
        | SettingsAction::MinimumReviewImpact
        | SettingsAction::GitRemotePushAfterTaskDelivery => Some("update TUI settings"),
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
        SettingsAction::MaxActiveTasks | SettingsAction::DashboardTaskAge => {
            Some("update TUI settings")
        }
        _ => None,
    }
}

fn next_settings_selection(selection: SettingsSelection) -> SettingsSelection {
    match selection {
        SettingsSelection::Role(index) => {
            if index.saturating_add(1) < settings_roles().len() {
                SettingsSelection::Role(index + 1)
            } else {
                SettingsSelection::Action(settings_first_action())
            }
        }
        SettingsSelection::Action(action) => {
            SettingsSelection::Action(settings_next_action(action))
        }
    }
}

fn previous_settings_selection(selection: SettingsSelection) -> SettingsSelection {
    match selection {
        SettingsSelection::Role(index) => {
            SettingsSelection::Role(previous_index(index, settings_roles().len()))
        }
        SettingsSelection::Action(action) => settings_previous_action(action),
    }
}
