use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) enum HarnessChoice {
    Provider(HarnessKind),
    Enable(HarnessKind),
}

impl TuiApp {
    pub(in crate::tui) fn active_theme_id(&self) -> ThemeId {
        if self.theme_preview_active
            && let Some(SettingsPopover::Theme { selected }) = self.settings.popover
        {
            return ThemeId::ALL
                .get(selected)
                .copied()
                .unwrap_or(self.committed_theme_id);
        }
        self.committed_theme_id
    }

    pub(in crate::tui) fn apply_display_theme(&mut self, theme: ThemeId) {
        let palette = resolve_theme_palette(theme, &self.theme_color_overrides);
        if self.palette != palette {
            self.palette = palette;
            self.dashboard_frame_cache.clear();
        }
        self.theme_id = theme.id().to_owned();
    }

    pub(in crate::tui) fn preview_theme(&mut self, theme: ThemeId) {
        self.theme_preview_active = true;
        self.apply_display_theme(theme);
    }

    pub(in crate::tui) fn restore_committed_theme(&mut self) {
        if self.theme_preview_active {
            self.theme_preview_active = false;
            self.apply_display_theme(self.committed_theme_id);
        }
    }

    pub(in crate::tui) fn set_theme(&mut self, theme: ThemeId) {
        if !self.ensure_workspace_owner("update TUI settings") {
            self.restore_committed_theme();
            return;
        }
        match save_tui_theme_config(&self.state_dir, theme) {
            Ok(()) => {
                self.committed_theme_id = theme;
                self.theme_preview_active = false;
                self.apply_display_theme(theme);
                self.config_warning = None;
                self.error_message = None;
                self.status_message = Some(format!("theme set to {}", theme.display_label()));
            }
            Err(error) => {
                self.error_message = Some(format!("TUI config save failed: {error:#}"));
                self.restore_committed_theme();
            }
        }
    }

    pub(in crate::tui) fn settings_harness_choices(&self, role: HarnessRole) -> Vec<HarnessChoice> {
        let current = self.effective_role_profile(role).harness;
        let mut choices: Vec<_> = self
            .harness_picker_entries(current)
            .into_iter()
            .map(HarnessChoice::Provider)
            .collect();
        let enabled = &self.forgra_config.harnesses.enabled;
        if !enabled.is_empty() {
            for harness in HarnessKind::REAL_HARNESSES {
                if !enabled.contains(harness) {
                    choices.push(HarnessChoice::Enable(*harness));
                }
            }
        }
        choices
    }

    pub(in crate::tui) fn set_question_auto_answer(
        &mut self,
        mode: crate::harness_config::ModelQuestionMode,
    ) {
        if !self.ensure_workspace_owner("update settings") {
            return;
        }
        match crate::harness_config::update_question_auto_answer(&self.state_dir, mode) {
            Ok(()) => {
                self.invalidate_config_inputs();
                let (config, _warning) = load_forgra_config(&self.state_dir);
                self.forgra_config = config;
                self.status_message =
                    Some(format!("model questions set to {}", mode.display_label()));
                self.error_message = None;
            }
            Err(error) => {
                self.error_message = Some(format!("Forgra config save failed: {error:#}"));
            }
        }
    }

    pub(super) fn enable_harness_in_settings(
        &mut self,
        role: HarnessRole,
        mut selected: usize,
        harness: HarnessKind,
    ) {
        match crate::harness_config::enable_harness(&self.state_dir, harness) {
            Ok(enabled) => {
                self.invalidate_config_inputs();
                self.forgra_config.harnesses.enabled = enabled;
                self.layout.popover_hits.clear();
                self.error_message = None;
                selected = self
                    .settings_harness_choices(role)
                    .iter()
                    .position(|choice| *choice == HarnessChoice::Provider(harness))
                    .unwrap_or(selected);
                if let Some(tx) = self.runtime_tx.clone() {
                    self.start_model_catalog_refresh(&tx);
                }
            }
            Err(error) => self.error_message = Some(format!("{error:#}")),
        }
        self.settings.popover = Some(SettingsPopover::Harness { selected });
    }

    pub(in crate::tui) fn selected_settings_role(&self) -> HarnessRole {
        let index = self
            .settings
            .selection
            .selected_role_index(settings_roles().len());
        settings_roles()[index].role
    }

    pub(in crate::tui) fn harness_picker_entries(&self, current: HarnessKind) -> Vec<HarnessKind> {
        let mut entries = if self.forgra_config.harnesses.enabled.is_empty() {
            settings_harness_entries().to_vec()
        } else {
            self.forgra_config.harnesses.enabled.clone()
        };
        entries.retain(|harness| HarnessKind::REAL_HARNESSES.contains(harness));
        if !entries.contains(&current) && HarnessKind::REAL_HARNESSES.contains(&current) {
            entries.push(current);
        }
        if entries.is_empty() {
            entries.extend_from_slice(settings_harness_entries());
        }
        entries
    }

    pub(in crate::tui) fn effective_role_profile(&self, role: HarnessRole) -> HarnessProfile {
        effective_profile_for_role(&self.forgra_config, &self.model_catalog, role)
    }

    pub(super) fn settings_edit_profile(&self, role: HarnessRole) -> HarnessProfile {
        profile_for_role_or_default(&self.forgra_config, role)
    }

    pub(in crate::tui) fn save_role_profile(&mut self, role: HarnessRole, profile: HarnessProfile) {
        if !self.ensure_workspace_owner("update settings profile") {
            return;
        }
        // The retired "default" sentinel is validated for every provider in
        // update_role_profile_with_split before the atomic write.
        match update_role_profile_with_split(
            &self.state_dir,
            role,
            |current| *current = profile,
            |_, _| Ok(()),
        ) {
            Ok(_saved) => {
                self.invalidate_config_inputs();
                let (config, _warning) = load_forgra_config(&self.state_dir);
                self.forgra_config = config;
                self.status_message = Some(format!("updated {} profile", role_id_label(role)));
                self.error_message = None;
                self.harness_limits_refresh_due = true;
                self.invalidate_opencode_limits();
            }
            Err(error) => {
                self.error_message = Some(format!("Forgra config save failed: {error:#}"));
            }
        }
    }

    pub(in crate::tui) fn settings_model_entries(&self, role: HarnessRole) -> Vec<PickerEntry> {
        let profile = self.effective_role_profile(role);
        self.with_model_status(
            &self.model_catalog,
            profile.harness,
            Some(role),
            model_picker_entries(
                &self.model_catalog,
                profile.harness,
                Some(role),
                profile.picker_presets(),
            ),
        )
    }

    pub(in crate::tui) fn settings_model_entries_for_query(
        &self,
        role: HarnessRole,
        query: &str,
    ) -> Vec<PickerEntry> {
        filter_picker_entries_for_query(self.settings_model_entries(role), query)
    }

    pub(in crate::tui) fn settings_effort_entries_for_query(
        &self,
        role: HarnessRole,
        query: &str,
    ) -> Vec<PickerEntry> {
        filter_picker_entries_for_query(self.settings_effort_entries(role), query)
    }

    pub(in crate::tui) fn settings_effort_entries(&self, role: HarnessRole) -> Vec<PickerEntry> {
        let profile = self
            .effective_role_profile(role)
            .for_display(&self.model_catalog);
        // All providers share the catalog-backed effort picker.
        effort_picker_entries(
            &self.model_catalog,
            profile.harness,
            profile.model.as_deref(),
            profile.effort.as_deref(),
        )
    }

    pub(in crate::tui) fn settings_speed_entries(
        &self,
        role: HarnessRole,
    ) -> Vec<(String, Option<CodexServiceTier>, bool)> {
        let profile = self.effective_role_profile(role);
        if profile.harness.real_kind() != HarnessKind::Codex {
            return Vec::new();
        }
        Self::speed_entries(&self.model_catalog, profile.model.as_deref(), None)
    }

    pub(super) fn edited_github_settings(
        &self,
        field: GitHubSettingsField,
        value: String,
    ) -> Result<GitHubSettings> {
        let mut settings = self.github_settings.clone();
        match field {
            GitHubSettingsField::Repo => {
                settings.repo = normalized_optional_value(Some(&value))
                    .map(|repo| GitHubRepo::parse(&repo))
                    .transpose()?;
            }
            GitHubSettingsField::AutoStartLabel => {
                settings.auto_start_label = normalized_optional_value(Some(&value));
            }
            GitHubSettingsField::CreateLabels => {
                settings.default_issue_create_labels = parse_github_create_label_text(&value);
            }
            GitHubSettingsField::BacklogLabel => {
                settings.backlog_label = normalized_optional_value(Some(&value));
            }
            GitHubSettingsField::InProgressLabel => {
                settings.in_progress_label = normalized_optional_value(Some(&value));
            }
            GitHubSettingsField::PrBase => {
                settings.pr_base_branch = normalized_optional_value(Some(&value));
            }
        }
        Ok(settings)
    }

    fn persist_git_toggle(&mut self, git: GitConfig, label: &str, enabled: bool) {
        if !self.ensure_workspace_owner("update TUI settings") {
            return;
        }
        match save_tui_git_config(&self.state_dir, git) {
            Ok(()) => {
                self.remote_push_after_task_delivery = git.remote_push_after_task_delivery;
                self.pr_ui_preview = git.pr_ui_preview;
                self.config_warning = None;
                self.status_message = Some(format!(
                    "{label} {}",
                    remote_push_after_task_delivery_label(enabled)
                ));
            }
            Err(error) => {
                self.error_message = Some(format!("TUI config save failed: {error:#}"));
            }
        }
    }

    pub(in crate::tui) fn toggle_remote_push_after_task_delivery(&mut self) {
        let next = !self.remote_push_after_task_delivery;
        self.persist_git_toggle(
            GitConfig {
                remote_push_after_task_delivery: next,
                pr_ui_preview: self.pr_ui_preview,
            },
            "remote push after apply",
            next,
        );
    }

    pub(in crate::tui) fn toggle_pr_ui_preview(&mut self) {
        let next = !self.pr_ui_preview;
        self.persist_git_toggle(
            GitConfig {
                remote_push_after_task_delivery: self.remote_push_after_task_delivery,
                pr_ui_preview: next,
            },
            "PR UI preview",
            next,
        );
    }

    pub(in crate::tui) fn adjust_max_active_tasks(&mut self, delta: isize) {
        if !self.ensure_workspace_owner("update TUI settings") {
            return;
        }
        let cpu_limit = crate::runtime_config::available_cpus();
        let current = self.max_active_tasks as isize;
        let next = current
            .saturating_add(delta)
            .clamp(MIN_MAX_ACTIVE_TASKS as isize, cpu_limit as isize) as usize;
        self.max_active_tasks = next;
        self.max_active_tasks_config = Some(next);
        self.persist_max_active_tasks();
    }

    pub(in crate::tui) fn reset_max_active_tasks(&mut self) {
        if !self.ensure_workspace_owner("update TUI settings") {
            return;
        }
        self.max_active_tasks_config = None;
        self.max_active_tasks = default_max_active_tasks();
        self.persist_max_active_tasks();
    }

    fn persist_max_active_tasks(&mut self) {
        match save_tui_task_config(&self.state_dir, self.current_task_config()) {
            Ok(()) => {
                self.config_warning = None;
                self.status_message = Some(format!("max active tasks {}", self.max_active_tasks));
            }
            Err(error) => {
                self.error_message = Some(format!("TUI config save failed: {error:#}"));
            }
        }
    }

    pub(in crate::tui) fn adjust_dashboard_max_age_hours(&mut self, delta: isize) {
        if !self.ensure_workspace_owner("update TUI settings") {
            return;
        }
        let current = self.dashboard_max_age_hours as isize;
        let next = current.saturating_add(delta).clamp(
            MIN_DASHBOARD_MAX_AGE_HOURS as isize,
            MAX_DASHBOARD_MAX_AGE_HOURS as isize,
        ) as usize;
        self.dashboard_max_age_hours = next;
        self.dashboard_max_age_hours_config = Some(next);
        self.persist_dashboard_max_age_hours();
    }

    pub(in crate::tui) fn reset_dashboard_max_age_hours(&mut self) {
        if !self.ensure_workspace_owner("update TUI settings") {
            return;
        }
        self.dashboard_max_age_hours_config = None;
        self.dashboard_max_age_hours = DEFAULT_DASHBOARD_MAX_AGE_HOURS;
        self.persist_dashboard_max_age_hours();
    }

    fn persist_dashboard_max_age_hours(&mut self) {
        match save_tui_task_config(&self.state_dir, self.current_task_config()) {
            Ok(()) => {
                self.config_warning = None;
                self.status_message = Some(format!(
                    "dashboard task age {}",
                    dashboard_max_age_summary_label(self.dashboard_max_age_hours)
                ));
            }
            Err(error) => {
                self.error_message = Some(format!("TUI config save failed: {error:#}"));
            }
        }
    }

    pub(in crate::tui) fn set_dashboard_tasks_mode(&mut self, mode: DashboardTasksMode) {
        if !self.ensure_workspace_owner("update TUI settings") {
            return;
        }
        let mut tasks = self.current_task_config();
        tasks.dashboard_tasks = Some(mode);
        match save_tui_task_config(&self.state_dir, tasks) {
            Ok(()) => {
                self.dashboard_tasks_mode_config = Some(mode);
                self.dashboard_tasks_mode = mode;
                self.dashboard_frame_cache.clear();
                if mode == DashboardTasksMode::Compact {
                    self.dashboard_inline_progress_views.clear();
                } else {
                    self.dashboard_progress_dialog = None;
                }
                self.config_warning = None;
                self.error_message = None;
                self.status_message =
                    Some(format!("dashboard tasks set to {}", mode.display_label()));
            }
            Err(error) => {
                self.error_message = Some(format!("TUI config save failed: {error:#}"));
            }
        }
    }

    fn current_task_config(&self) -> TaskConfig {
        TaskConfig {
            max_active: self.max_active_tasks_config,
            dashboard_max_age_hours: self.dashboard_max_age_hours_config,
            dashboard_tasks: self.dashboard_tasks_mode_config,
        }
    }

    pub(in crate::tui) fn toggle_github_enabled(&mut self) {
        if !self.ensure_workspace_owner("update GitHub settings") {
            return;
        }
        let mut settings = self.github_settings.clone();
        settings.enabled = !settings.enabled;
        self.persist_github_settings("GitHub integration", &settings);
    }

    pub(in crate::tui) fn toggle_github_claim_on_start(&mut self) {
        if !self.ensure_workspace_owner("update GitHub settings") {
            return;
        }
        let mut settings = self.github_settings.clone();
        settings.claim_on_start = !settings.claim_on_start;
        self.persist_github_settings("Claim issues on start", &settings);
    }

    pub(in crate::tui) fn toggle_github_create_for_local_tasks(&mut self) {
        if !self.ensure_workspace_owner("update GitHub settings") {
            return;
        }
        let mut settings = self.github_settings.clone();
        settings.create_for_local_tasks = !settings.create_for_local_tasks;
        self.persist_github_settings("Create issues for local tasks", &settings);
    }

    pub(in crate::tui) fn reload_connector_config_and_github_settings(&mut self) -> bool {
        match load_connector_config_projection(&self.state_dir).and_then(|projection| {
            let settings =
                crate::github::github_settings_from_connector_config(projection.config.clone())?;
            Ok((projection, settings))
        }) {
            Ok((projection, settings)) => {
                self.connector_config_projection.publish_now(projection);
                self.github_settings = settings;
                true
            }
            Err(error) => {
                self.error_message = Some(format!("GitHub settings reload failed: {error:#}"));
                false
            }
        }
    }

    pub(super) fn persist_github_settings(
        &mut self,
        label: &str,
        settings: &GitHubSettings,
    ) -> bool {
        if !self.ensure_workspace_owner("update GitHub settings") {
            return false;
        }
        match save_github_settings(&self.state_dir, settings) {
            Ok(()) => {
                if !self.reload_connector_config_and_github_settings() {
                    return false;
                }
                self.config_warning = None;
                self.status_message = Some(format!("{label} updated"));
                true
            }
            Err(error) => {
                self.error_message = Some(format!("TUI config save failed: {error:#}"));
                false
            }
        }
    }

    pub(in crate::tui) fn persist_label_definitions(
        &mut self,
        mut definitions: Vec<ConfiguredLabel<Color>>,
    ) {
        if !self.ensure_workspace_owner("update label definitions") {
            return;
        }
        for definition in &mut definitions {
            if let Some(existing) = self
                .label_definitions
                .iter()
                .find(|existing| existing.name.eq_ignore_ascii_case(&definition.name))
            {
                if definition.remote_name.is_none() {
                    definition.remote_name = existing
                        .remote_name
                        .clone()
                        .filter(|remote| remote != &definition.name);
                }
                if definition.description.is_none() {
                    definition.description.clone_from(&existing.description);
                }
            }
        }
        match save_tui_label_definitions_config(&self.state_dir, &definitions) {
            Ok(()) => {
                self.label_definitions = definitions;
                self.label_definitions_edit_epoch =
                    self.label_definitions_edit_epoch.wrapping_add(1);
                self.dashboard_frame_cache.clear();
                self.sync_limit_relevance();
                if self
                    .project_refresh_pending
                    .as_ref()
                    .is_some_and(|pending| pending.force)
                {
                    self.invalidate_pending_project_refresh();
                }
                self.config_warning = None;
                self.status_message = Some(format!(
                    "label definitions {}",
                    label_definitions_summary(&self.label_definitions)
                ));
            }
            Err(error) => {
                self.error_message = Some(format!("TUI config save failed: {error:#}"));
            }
        }
    }
}

pub(in crate::tui) fn parse_label_definition_tokens(
    text: &str,
) -> Result<Vec<ConfiguredLabel<Color>>> {
    let mut definitions = Vec::new();
    for token in text.split_whitespace() {
        let (name, color) = token
            .split_once('=')
            .ok_or_else(|| anyhow!("label definitions must use label=color tokens"))?;
        let name = normalize_label(name)?;
        if configured_label_color(&definitions, &name).is_some() {
            continue;
        }
        let color = parse_config_color(color)?;
        definitions.push(ConfiguredLabel::new(name, color));
    }
    Ok(definitions)
}
