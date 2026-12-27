use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) enum TrustIntent {
    Authorize,
    Preserve,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) enum HarnessChoice {
    Provider(HarnessKind),
    EnableMuse,
    FollowAsk,
}

impl TuiApp {
    pub(in crate::tui) fn settings_harness_choices(&self, role: HarnessRole) -> Vec<HarnessChoice> {
        let current = self.effective_role_profile(role).harness;
        let mut choices: Vec<_> = self
            .harness_picker_entries(current)
            .into_iter()
            .map(HarnessChoice::Provider)
            .collect();
        let enabled = &self.forgra_config.harnesses.enabled;
        if !enabled.is_empty() && !enabled.contains(&HarnessKind::Muse) {
            choices.push(HarnessChoice::EnableMuse);
        }
        if role == HarnessRole::Explain {
            choices.push(HarnessChoice::FollowAsk);
        }
        choices
    }

    pub(super) fn enable_muse_in_settings(&mut self, role: HarnessRole, mut selected: usize) {
        match crate::harness_config::enable_muse(&self.state_dir) {
            Ok(enabled) => {
                self.invalidate_pending_project_refresh();
                self.forgra_config.harnesses.enabled = enabled;
                self.settings.rendered_full_access = None;
                self.layout.popover_hits.clear();
                self.error_message = None;
                selected = self
                    .settings_harness_choices(role)
                    .iter()
                    .position(|choice| *choice == HarnessChoice::Provider(HarnessKind::Muse))
                    .expect("Muse is enabled");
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

    pub(super) fn follows_ask(&self, role: HarnessRole) -> bool {
        role == HarnessRole::Explain && !self.forgra_config.roles.contains_key(&role)
    }

    pub(super) fn settings_edit_profile(&self, role: HarnessRole) -> HarnessProfile {
        if self.follows_ask(role) {
            return self.effective_role_profile(role);
        }
        profile_for_role_or_default(&self.forgra_config, role)
    }

    #[cfg(all(test, feature = "tui-harness-tests"))]
    pub(in crate::tui) fn set_role_profile(&mut self, role: HarnessRole, profile: HarnessProfile) {
        self.save_role_profile(role, profile, TrustIntent::Authorize);
    }

    pub(in crate::tui) fn save_role_profile(
        &mut self,
        role: HarnessRole,
        profile: HarnessProfile,
        intent: TrustIntent,
    ) {
        if !self.ensure_workspace_owner("update settings profile") {
            return;
        }
        if profile.harness == HarnessKind::Muse
            && [profile.model.as_deref(), profile.effort.as_deref()]
                .into_iter()
                .flatten()
                .any(|v| v.trim().eq_ignore_ascii_case("default"))
        {
            self.error_message = Some("Use Automatic instead of the retired default value.".into());
            return;
        }
        let previous_name = profile_name_for_role_or_default(&self.forgra_config, role);
        let previous = self.settings_edit_profile(role);
        if role == HarnessRole::ReviewHigh
            && previous != profile
            && let Err(error) = revoke_review(&self.state_dir)
        {
            self.error_message = Some(format!("Cannot revoke Review consent. {error:#}"));
            return;
        }
        if role == HarnessRole::WorkflowAsk
            && (previous.harness != profile.harness
                || previous.opencode_agent != profile.opencode_agent
                || previous.approval_policy != profile.approval_policy)
            && let Err(error) = crate::opencode_trust::ask::revoke_existing(&self.state_dir)
        {
            self.error_message = Some(format!("Cannot revoke OpenCode Ask consent. {error:#}"));
            return;
        }
        match update_role_profile_with_split(
            &self.state_dir,
            role,
            |current| *current = profile,
            |name, saved| {
                // A free name can still have a matching grant from a deleted profile.
                // Revoke it before publishing the split.
                if intent == TrustIntent::Preserve
                    && saved.approval_policy == Some(ApprovalPolicy::FullAccess)
                {
                    if saved.harness == HarnessKind::Codex {
                        revoke_codex_profile_trust(&self.state_dir, name)?;
                    } else if saved.harness.real_kind() == HarnessKind::OpenCode {
                        crate::opencode_trust::revoke_opencode_profile_trust(
                            &self.state_dir,
                            name,
                        )?;
                    }
                }
                Ok(())
            },
        ) {
            Ok(saved) => {
                self.invalidate_pending_project_refresh();
                let (config, _warning) = load_forgra_config(&self.state_dir);
                let profile_name = profile_name_for_role_or_default(&config, role);
                // A model or effort edit must never acknowledge a newly expanded
                // Full Access mapping. Only explicit consent grants trust.
                let trust_result = (|| -> Result<()> {
                    if config.harness_profiles.get(&profile_name) != Some(&saved)
                        || config.roles.iter().any(|(other, name)| {
                            *other != role.manual_profile() && name == &profile_name
                        })
                    {
                        anyhow::bail!(
                            "Saved profile changed or is still shared. Reselect the provider."
                        );
                    }
                    if role.read_only_role() {
                        return Ok(());
                    }
                    let full = saved.approval_policy == Some(ApprovalPolicy::FullAccess);
                    let codex = full && saved.harness == HarnessKind::Codex;
                    let opencode = full && saved.harness.real_kind() == HarnessKind::OpenCode;
                    // Attempt every revocation before reporting errors or granting trust.
                    let mut errors = Vec::new();
                    let mut revoke = |name: &str, harness| {
                        let result = if harness == HarnessKind::Codex {
                            revoke_codex_profile_trust(&self.state_dir, name)
                        } else {
                            crate::opencode_trust::revoke_opencode_profile_trust(
                                &self.state_dir,
                                name,
                            )
                        };
                        if let Err(error) = result {
                            errors.push(format!("{error:#}"));
                        }
                    };
                    if previous_name != profile_name
                        && previous.approval_policy == Some(ApprovalPolicy::FullAccess)
                        && matches!(previous.harness, HarnessKind::Codex | HarnessKind::OpenCode)
                    {
                        revoke(&previous_name, previous.harness);
                    }
                    if !codex {
                        revoke(&profile_name, HarnessKind::Codex);
                    }
                    if !opencode {
                        revoke(&profile_name, HarnessKind::OpenCode);
                    }
                    if !errors.is_empty() {
                        anyhow::bail!("{}", errors.join("; "));
                    }
                    if intent == TrustIntent::Authorize {
                        if codex {
                            trust_codex_profile(&self.state_dir, &config, &profile_name)?;
                        } else if opencode {
                            crate::opencode_trust::trust_opencode_full_access(
                                &self.state_dir,
                                &config,
                                &profile_name,
                            )?;
                        }
                    }
                    Ok(())
                })();
                self.codex_trust_evaluation = evaluate_codex_trust(&self.state_dir, &config).ok();
                self.opencode_trust_evaluation =
                    crate::opencode_trust::evaluate_opencode_trust(&self.state_dir, &config).ok();
                self.forgra_config = config;
                self.refresh_ask_trust();
                match trust_result {
                    Ok(()) => {
                        let cleanup_warning = if self.owns_workspace() {
                            let queue_store = QueueStore::new(self.state_dir.clone());
                            self.scrub_obsolete_queue_trust_warnings(&queue_store)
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
                        self.error_message =
                            Some(format!("Harness trust update failed: {error:#}"));
                    }
                }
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
        // Workflow pickers retain their separate fallback effort choices.
        if matches!(profile.harness, HarnessKind::Muse | HarnessKind::Claude) {
            let efforts = profile
                .model
                .as_deref()
                .and_then(|model| self.model_catalog.efforts_for_model(profile.harness, model))
                .unwrap_or_default();
            return picker_entries_for_efforts(profile.harness, efforts, profile.effort.as_deref());
        }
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
            GitHubSettingsField::PrBase => {
                settings.pr_base_branch = normalized_optional_value(Some(&value));
            }
        }
        Ok(settings)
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
        let mut settings = self.github_settings.clone();
        settings.enabled = !settings.enabled;
        self.persist_github_settings("GitHub integration", &settings);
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
                match load_connector_config_projection(&self.state_dir).and_then(|projection| {
                    let settings = crate::github::github_settings_from_connector_config(
                        projection.config.clone(),
                    )?;
                    Ok((projection, settings))
                }) {
                    Ok((projection, settings)) => {
                        self.connector_config_projection.publish_now(projection);
                        self.github_settings = settings;
                    }
                    Err(error) => {
                        self.error_message =
                            Some(format!("GitHub settings reload failed: {error:#}"));
                        return false;
                    }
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
