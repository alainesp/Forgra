use super::*;
use crate::harness_config::ForgraConfig;

impl TuiApp {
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
        let profile = profile_for_role_or_default(&self.forgra_config, role);
        if role == HarnessRole::Git && profile.harness.real_kind() == HarnessKind::Codex {
            return profile;
        }
        effective_profile_from_base(&self.model_catalog, Some(role), profile)
    }

    pub(in crate::tui) fn set_role_profile(&mut self, role: HarnessRole, profile: HarnessProfile) {
        if !self.ensure_workspace_owner("update settings profile") {
            return;
        }
        match update_role_profile(&self.state_dir, role, |current| {
            *current = profile;
        }) {
            Ok(_profile) => {
                let (config, _warning) = load_forgra_config(&self.state_dir);
                self.forgra_config = config.clone();
                let profile_name = profile_name_for_role_or_default(&config, role);
                match sync_codex_profile_trust(&self.state_dir, &config, &profile_name) {
                    Ok(()) => {
                        self.codex_trust_evaluation =
                            evaluate_codex_trust(&self.state_dir, &config).ok();
                        let cleanup_warning = if self.owns_workspace() {
                            let queue_store = QueueStore::new(self.state_dir.clone());
                            self.scrub_obsolete_queue_codex_trust_warnings(&queue_store)
                        } else {
                            None
                        };
                        self.status_message =
                            Some(format!("updated {} profile", role_id_label(role)));
                        self.error_message = cleanup_warning;
                    }
                    Err(error) => {
                        self.status_message =
                            Some(format!("updated {} profile", role_id_label(role)));
                        self.error_message = Some(format!("Codex trust update failed: {error:#}"));
                    }
                }
                self.harness_limits_refresh_due = true;
            }
            Err(error) => {
                self.error_message = Some(format!("Forgra config save failed: {error:#}"));
            }
        }
    }

    pub(in crate::tui) fn settings_model_entries(&self, role: HarnessRole) -> Vec<PickerEntry> {
        let profile = self.effective_role_profile(role);
        model_picker_entries(&self.model_catalog, profile.harness, Some(role))
    }

    pub(in crate::tui) fn settings_effort_entries(&self, role: HarnessRole) -> Vec<PickerEntry> {
        let profile = self
            .effective_role_profile(role)
            .for_display(&self.model_catalog);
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
        let fast_supported = self
            .model_catalog
            .codex_fast_capability(profile.model.as_deref())
            != CodexFastCapability::Unsupported;
        vec![
            ("Inherit (Codex default)".to_owned(), None, true),
            (
                "Standard".to_owned(),
                Some(CodexServiceTier::Standard),
                true,
            ),
            (
                if fast_supported {
                    "Fast".to_owned()
                } else {
                    "Fast (unsupported by model)".to_owned()
                },
                Some(CodexServiceTier::Fast),
                fast_supported,
            ),
        ]
    }

    pub(in crate::tui) fn apply_github_settings_field(
        &mut self,
        field: GitHubSettingsField,
        value: String,
    ) -> Result<()> {
        if !self.ensure_workspace_owner("update GitHub settings") {
            return Ok(());
        }
        match field {
            GitHubSettingsField::Repo => {
                self.github_settings.repo = normalized_optional_value(Some(&value))
                    .map(|repo| GitHubRepo::parse(&repo))
                    .transpose()?;
            }
            GitHubSettingsField::AutoStartLabel => {
                self.github_settings.auto_start_label = normalized_optional_value(Some(&value));
            }
            GitHubSettingsField::DefaultWorkflow => {
                self.github_settings.default_workflow_id = normalized_optional_value(Some(&value))
                    .unwrap_or_else(|| GitHubSettings::default().default_workflow_id);
            }
            GitHubSettingsField::CreateLabels => {
                self.github_settings.default_issue_create_labels =
                    parse_github_create_label_text(&value);
            }
            GitHubSettingsField::PrBase => {
                self.github_settings.pr_base_branch = normalized_optional_value(Some(&value));
            }
        }
        Ok(())
    }

    pub(in crate::tui) fn toggle_remote_push_after_task_delivery(&mut self) {
        if !self.ensure_workspace_owner("update TUI settings") {
            return;
        }
        let git = GitConfig {
            remote_push_after_task_delivery: !self.remote_push_after_task_delivery,
        };
        match save_tui_git_config(&self.state_dir, git) {
            Ok(()) => {
                self.remote_push_after_task_delivery = git.remote_push_after_task_delivery;
                self.config_warning = None;
                self.status_message = Some(format!(
                    "remote push after apply {}",
                    remote_push_after_task_delivery_label(self.remote_push_after_task_delivery)
                ));
            }
            Err(error) => {
                self.remote_push_after_task_delivery = false;
                self.error_message = Some(format!("TUI config save failed: {error:#}"));
            }
        }
    }

    pub(in crate::tui) fn adjust_max_active_tasks(&mut self, delta: isize) {
        if !self.ensure_workspace_owner("update TUI settings") {
            return;
        }
        let cpu_default = default_max_active_tasks();
        let current = self.max_active_tasks as isize;
        let next = current
            .saturating_add(delta)
            .clamp(MIN_MAX_ACTIVE_TASKS as isize, cpu_default as isize) as usize;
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

    fn current_task_config(&self) -> TaskConfig {
        TaskConfig {
            max_active: self.max_active_tasks_config,
            dashboard_max_age_hours: self.dashboard_max_age_hours_config,
        }
    }

    pub(in crate::tui) fn toggle_github_enabled(&mut self) {
        if !self.ensure_workspace_owner("update GitHub settings") {
            return;
        }
        self.github_settings.enabled = !self.github_settings.enabled;
        self.persist_github_settings("GitHub sync");
    }

    pub(in crate::tui) fn toggle_github_pr_mode(&mut self) {
        if !self.ensure_workspace_owner("update GitHub settings") {
            return;
        }
        self.github_settings.pr_mode = match self.github_settings.pr_mode {
            GitHubPrMode::DirectApply => GitHubPrMode::PullRequest,
            GitHubPrMode::PullRequest => GitHubPrMode::DirectApply,
        };
        self.persist_github_settings("GitHub PR mode");
    }

    pub(in crate::tui) fn persist_github_settings(&mut self, label: &str) {
        if !self.ensure_workspace_owner("update GitHub settings") {
            return;
        }
        match save_github_settings(&self.state_dir, &self.github_settings) {
            Ok(()) => {
                if let Ok(settings) = load_github_settings(&self.state_dir) {
                    self.github_settings = settings;
                }
                self.config_warning = None;
                self.status_message = Some(format!("{label} updated"));
            }
            Err(error) => {
                self.error_message = Some(format!("TUI config save failed: {error:#}"));
            }
        }
    }

    pub(in crate::tui) fn persist_label_definitions(
        &mut self,
        definitions: Vec<ConfiguredLabel<Color>>,
    ) {
        if !self.ensure_workspace_owner("update label definitions") {
            return;
        }
        match save_tui_label_definitions_config(&self.state_dir, &definitions) {
            Ok(()) => {
                self.label_definitions = definitions;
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
        definitions.push(ConfiguredLabel { name, color });
    }
    Ok(definitions)
}

pub(in crate::tui) fn sync_codex_profile_trust(
    base: &Utf8Path,
    config: &ForgraConfig,
    profile_name: &str,
) -> Result<()> {
    let should_trust = config
        .harness_profiles
        .get(profile_name)
        .is_some_and(|profile| {
            profile.harness == HarnessKind::Codex
                && profile.approval_policy == Some(ApprovalPolicy::FullAccess)
        });
    if should_trust {
        let _ = trust_codex_profile(base, config, profile_name)?;
    } else {
        let _ = revoke_codex_profile_trust(base, profile_name)?;
    }
    Ok(())
}
