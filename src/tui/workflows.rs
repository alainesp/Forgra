use super::*;
use crate::harness_config::{ForgraConfig, RefactorMinimum};
use crate::task_runner::resolved_step_harness_profile;
use std::borrow::Cow;

const WORKFLOW_PREVIEW_SAMPLE_PROMPT: &str = "Preview workflow task";

pub(super) struct WorkflowPreviewProfiles<'a> {
    config: Cow<'a, ForgraConfig>,
    pub(super) catalog: Cow<'a, HarnessCatalog>,
    options: TaskOptions,
    has_label_definitions: bool,
}

pub(super) fn load_workflow_target_settings(
    state_dir: &Utf8Path,
    target_git_root: Option<&Utf8Path>,
) -> Option<CachedWorkflowTargetSettings> {
    let root = target_git_root.filter(|root| *root != state_dir)?;
    let launch = crate::runtime_config::load_workflow_launch_config(root, state_dir).ok()?;
    Some(CachedWorkflowTargetSettings {
        root: root.to_owned(),
        config: launch.config,
        catalog: load_tui_model_catalog(root).0,
        has_label_definitions: !launch.label_definitions.is_empty(),
    })
}

impl WorkflowPreviewProfiles<'_> {
    pub(super) fn classification(
        &self,
        workflow: &str,
        graph: &WorkflowGraph,
    ) -> Option<HarnessProfile> {
        if workflow != crate::workflows::PLAN_IMPLEMENT_REVIEW_WORKFLOW_ID {
            return None;
        }
        let mut options = self.options.clone();
        options.replan_minimum = self.config.replan.minimum_difficulty;
        options.refactor_minimum = self.config.refactor.minimum_difficulty;
        options.review_minimum = self.review_minimum();
        crate::task_runner::needs_rating(None, graph, &options).then(|| {
            crate::harness_config::effective_profile_for_role(
                &self.config,
                &self.catalog,
                HarnessRole::Classification,
            )
            .for_display(&self.catalog)
        })
    }

    pub(super) fn labeling(&self, workflow: &str, graph: &WorkflowGraph) -> Option<HarnessProfile> {
        if workflow != crate::workflows::PLAN_IMPLEMENT_REVIEW_WORKFLOW_ID
            || !self.config.labeling.enabled
            || !self.has_label_definitions
            || graph.step("plan").is_none()
        {
            return None;
        }
        Some(
            crate::harness_config::effective_profile_for_role(
                &self.config,
                &self.catalog,
                HarnessRole::Labeling,
            )
            .for_display(&self.catalog),
        )
    }

    pub(super) fn classification_enabled(&self) -> bool {
        self.config.classification.enabled
    }

    pub(super) fn labeling_enabled(&self) -> bool {
        self.config.labeling.enabled
    }

    pub(super) fn has_label_definitions(&self) -> bool {
        self.has_label_definitions
    }

    pub(super) fn classification_role_profile(&self) -> HarnessProfile {
        crate::harness_config::effective_profile_for_role(
            &self.config,
            &self.catalog,
            HarnessRole::Classification,
        )
        .for_display(&self.catalog)
    }

    pub(super) fn labeling_role_profile(&self) -> HarnessProfile {
        crate::harness_config::effective_profile_for_role(
            &self.config,
            &self.catalog,
            HarnessRole::Labeling,
        )
        .for_display(&self.catalog)
    }

    pub(super) fn launch_profile(&self, step: &Step) -> HarnessProfile {
        self.manual_profile(step, false)
    }

    fn manual_profile(&self, step: &Step, inherit_model: bool) -> HarnessProfile {
        let mut local = self
            .options
            .harness_override_for_step(&step.id)
            .cloned()
            .unwrap_or_default();
        local.role_selection = Some(crate::task_options::RoleSelection::Manual);
        if inherit_model {
            local.model = None;
        }
        let options = TaskOptions::with_step_harness_overrides([(step.id.clone(), local)]);
        resolved_step_harness_profile(
            step,
            step.harness_role.map(HarnessRole::manual_profile),
            &options,
            &self.config,
            &self.catalog,
        )
    }

    pub(super) fn candidates(&self, step: &Step) -> Vec<HarnessProfile> {
        crate::task_runner::possible_step_profiles(
            None,
            step,
            &self.options,
            &self.config,
            &self.catalog,
        )
        .into_iter()
        .map(|(_, p)| p.for_display(&self.catalog))
        .collect()
    }

    pub(super) fn is_manual_step(&self, step: &Step) -> bool {
        crate::task_runner::automatic_roles(step, &self.options).is_none()
    }

    /// Resolve the four automatic difficulty candidates even while the step
    /// is in Manual mode. The temporary copy keeps independent Approval,
    /// Speed, skill and checkpoint settings while ignoring manual routing.
    pub(super) fn comparison_profiles(&self, step: &Step) -> Vec<HarnessProfile> {
        let mut local = self
            .options
            .harness_override_for_step(&step.id)
            .cloned()
            .unwrap_or_default();
        local.role_selection = Some(crate::task_options::RoleSelection::ByDifficulty);
        let mut options = self
            .options
            .clone()
            .with_step_harness_override(step.id.clone(), local);
        options.plan_classification_enabled = true;
        crate::task_runner::possible_step_profiles(
            None,
            step,
            &options,
            &self.config,
            &self.catalog,
        )
        .into_iter()
        .map(|(_, p)| p.for_display(&self.catalog))
        .collect()
    }

    pub(super) fn inherited_model(&self, step: &Step) -> Option<String> {
        self.manual_profile(step, true).model
    }

    pub(super) fn role_speed(&self, step: &Step) -> CodexServiceTier {
        step.harness_role
            .and_then(|role| profile_for_role_or_default(&self.config, role).codex_service_tier)
            .unwrap_or_default()
    }

    pub(super) fn display_profile(&self, step: &Step) -> HarnessProfile {
        self.launch_profile(step).for_display(&self.catalog)
    }

    pub(super) fn picker_profile(&self, step: &Step) -> HarnessProfile {
        let mut profile = self.launch_profile(step);
        if profile.harness.real_kind() == HarnessKind::Antigravity {
            let local = self.options.harness_override_for_step(&step.id);
            (profile.model, profile.effort) =
                self.catalog.harness(profile.harness).antigravity_selection(
                    local.and_then(|settings| settings.model.as_deref()),
                    local.and_then(|settings| settings.effort.as_deref()),
                );
        }
        profile
    }

    pub(super) fn muse_selection_defaults(&self) -> (Option<String>, Option<String>) {
        const MODEL: &str = crate::harness_config::MUSE_DEFAULT_MODEL;
        const EFFORT: &str = crate::harness_config::MUSE_DEFAULT_EFFORT;
        let entry = self.catalog.harness(HarnessKind::Muse);
        let Some(model) = entry.models.iter().find(|model| model.value == MODEL) else {
            return (None, None);
        };
        let effort = entry
            .model_efforts(HarnessKind::Muse, MODEL)
            .is_some_and(|efforts| efforts.iter().any(|effort| effort == EFFORT))
            .then(|| EFFORT.to_owned());
        (Some(model.value.clone()), effort)
    }

    pub(super) fn minimum(&self, workflow: &str, step: &str) -> Option<RefactorMinimum> {
        if workflow != crate::workflows::PLAN_IMPLEMENT_REVIEW_WORKFLOW_ID {
            return None;
        }
        match step {
            "replan" => Some(self.config.replan.minimum_difficulty),
            "refactor" => Some(self.config.refactor.minimum_difficulty),
            _ => None,
        }
    }

    pub(super) fn disabled(&self, workflow: &str, step: &str) -> bool {
        self.minimum(workflow, step) == Some(RefactorMinimum::Disabled)
            || crate::task_options::builtin_review_step_disabled(
                workflow,
                step,
                self.review_minimum(),
            )
    }

    pub(super) fn review_minimum(&self) -> ReviewMinimum {
        self.config.review.minimum_impact
    }
}

pub(super) fn tui_workflow_list(mut workflows: Vec<WorkflowSummary>) -> Vec<WorkflowSummary> {
    if let Some(index) = workflows
        .iter()
        .position(|workflow| workflow.id == DEFAULT_COMPOSER_WORKFLOW)
    {
        workflows.rotate_left(index);
    }
    workflows
}

impl TuiApp {
    pub(super) fn selected_workflow_id(&self) -> Option<&str> {
        self.workflows
            .get(self.selected_workflow)
            .map(|workflow| workflow.id.as_str())
    }

    pub(super) fn refresh_workflows(&mut self) {
        match built_in_registry() {
            Ok(registry) => {
                let previous = self.selected_workflow_id().map(str::to_owned);
                self.workflows = tui_workflow_list(registry.list());
                if let Some(previous) = previous
                    && let Some(index) = self
                        .workflows
                        .iter()
                        .position(|workflow| workflow.id == previous)
                {
                    self.selected_workflow = index;
                    return;
                }
                self.selected_workflow = self
                    .selected_workflow
                    .min(self.workflows.len().saturating_sub(1));
            }
            Err(error) => self.error_message = Some(format!("{error:#}")),
        }
    }

    pub(super) fn launch_start_run(
        &mut self,
        workflow_id: String,
        mut input: WorkflowInput,
        tab_id: Option<u64>,
        options: TaskOptions,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
        _log_tx: &mpsc::UnboundedSender<TaskEvent>,
    ) {
        if !self.ensure_workspace_owner("launch workflow tasks") {
            return;
        }
        let prompt = input.user_prompt.clone();
        let should_open_output = tab_id.is_some();
        let outcome = match built_in_registry().and_then(|registry| {
            // Stage the composer's images only after any Ask confirmation.
            if tab_id.is_none() && input.image_attachments.is_empty() {
                input.image_attachments = self.persist_composer_images_for_workflow_submission()?;
            }
            TaskRunner::new(registry, HarnessAdapterMap::real()).prepare_start_with_storage_base(
                &workflow_id,
                input.clone(),
                1,
                options.clone(),
                Some(&self.state_dir),
            )
        }) {
            Ok(outcome) => outcome,
            Err(error) => {
                self.error_message = Some(format!("{error:#}"));
                return;
            }
        };
        if outcome.status == TaskStatus::Blocked {
            self.refresh_tasks();
            self.spawn_local_tracker_issue_create(outcome.task_id, &workflow_id, Some(app_tx));
            self.status_message = Some(format!("task {} blocked", outcome.task_id));
            return;
        }
        let task_id = outcome.task_id;
        let manifest_input = ArtifactStore::find_from(&self.state_dir, outcome.task_id)
            .and_then(|store| store.read_metadata())
            .ok()
            .and_then(|metadata| metadata.input)
            .unwrap_or(input);
        let manifest =
            TuiLaunchManifest::start_workflow(workflow_id.clone(), manifest_input, 1, options);
        if let Err(error) = self.enqueue_prepared_task(
            outcome,
            workflow_id.clone(),
            Some(prompt),
            tab_id,
            should_open_output,
            !should_open_output,
            &manifest,
            app_tx,
        ) {
            self.error_message = Some(format!("{error:#}"));
            return;
        }
        self.spawn_local_tracker_issue_create(task_id, &workflow_id, Some(app_tx));
        self.status_message = Some("task queued".to_owned());
        if tab_id.is_none() {
            if !should_open_output {
                self.open_existing_dashboard_or_create();
            }
            self.clear_submitted_composer_prompt();
        }
    }

    pub(super) fn workflow_graph_for_id(&self, workflow_id: &str) -> Result<WorkflowGraph> {
        let prompt = self.composer.prompt.trim();
        let user_prompt = if prompt.is_empty() {
            WORKFLOW_PREVIEW_SAMPLE_PROMPT
        } else {
            prompt
        };
        self.workflow_graph_for_id_with_prompt(workflow_id, user_prompt)
    }

    fn workflow_graph_for_id_with_prompt(
        &self,
        workflow_id: &str,
        preview_prompt: &str,
    ) -> Result<WorkflowGraph> {
        let target = normalized_workflow_preview_target(&self.target_input, &self.base_dir);
        let input = WorkflowInput {
            user_prompt: preview_prompt.to_owned(),
            target,
            input: None,
            image_attachments: Vec::new(),
        };
        static REGISTRY: std::sync::OnceLock<
            std::result::Result<crate::registry::WorkflowRegistry, String>,
        > = std::sync::OnceLock::new();
        let registry = REGISTRY
            .get_or_init(|| built_in_registry().map_err(|error| format!("{error:#}")))
            .as_ref()
            .map_err(|error| anyhow!("{error}"))?;
        registry.require(workflow_id)?.graph(&input)
    }

    pub(super) fn workflow_step_expanded(&self, workflow_id: &str, step_id: &str) -> bool {
        if workflow_id != crate::workflows::PLAN_IMPLEMENT_REVIEW_WORKFLOW_ID {
            return true;
        }
        match step_id {
            "replan" => self.replan_expanded,
            "refactor" => self.refactor_expanded,
            _ => true,
        }
    }

    pub(super) fn workflow_step_hidden(&self, workflow: &str, step: &str) -> bool {
        step == "replan"
            && self
                .workflow_preview_profiles(workflow)
                .disabled(workflow, step)
    }

    pub(super) fn set_workflow_step_expanded(
        &mut self,
        workflow_id: &str,
        step_id: &str,
        expanded: bool,
    ) -> bool {
        if workflow_id != crate::workflows::PLAN_IMPLEMENT_REVIEW_WORKFLOW_ID {
            return false;
        }
        if self.workflow_step_hidden(workflow_id, step_id) {
            return false;
        }
        let flag = match step_id {
            "replan" => &mut self.replan_expanded,
            "refactor" => &mut self.refactor_expanded,
            _ => return false,
        };
        if *flag == expanded {
            return false;
        }
        *flag = expanded;
        self.composer.workflow_preview_reveal_step =
            Some((workflow_id.to_owned(), step_id.to_owned()));
        self.composer.workflow_preview_reveal_scroll = None;
        true
    }

    pub(super) fn toggle_workflow_step_expanded(
        &mut self,
        workflow_id: &str,
        step_id: &str,
    ) -> bool {
        if workflow_id != crate::workflows::PLAN_IMPLEMENT_REVIEW_WORKFLOW_ID {
            return false;
        }
        let expanded = match step_id {
            "replan" => self.replan_expanded,
            "refactor" => self.refactor_expanded,
            _ => return false,
        };
        self.set_workflow_step_expanded(workflow_id, step_id, !expanded)
    }

    pub(super) fn composer_workflow_layout_resolver(
        &self,
        workflow_id: &str,
        graph: &WorkflowGraph,
    ) -> ComposerWorkflowLayoutResolver {
        let profiles = self.workflow_preview_profiles(workflow_id);
        let mut steps = Vec::with_capacity(graph.steps().len());
        let mut eligible_steps = Vec::new();
        for (index, step) in graph.steps().iter().enumerate() {
            let automation = self.effective_workflow_step_automation(workflow_id, step);
            let disabled = profiles.disabled(workflow_id, &step.id);
            let minimum = profiles.minimum(workflow_id, &step.id);
            let collapsible = minimum.is_some();
            let collapsed = collapsible && !self.workflow_step_expanded(workflow_id, &step.id);
            // Disabled Review replaces the profile. Optional steps retain it.
            let candidates = if composer_workflow_step_has_profile(step)
                && (!disabled || minimum.is_some())
                && !collapsed
            {
                if step.id != "replan" || !disabled {
                    eligible_steps.push(index);
                }
                profiles.candidates(step)
            } else {
                Vec::new()
            };
            let profile_control = difficulty_step(workflow_id, &step.id) && !disabled;
            let plan_auxiliary_controls = workflow_id
                == crate::workflows::PLAN_IMPLEMENT_REVIEW_WORKFLOW_ID
                && step.id == "plan"
                && !disabled;
            steps.push(ResolvedComposerWorkflowStep::new(
                step,
                automation,
                self.icon_mode,
                &candidates,
                disabled,
                minimum,
                collapsed,
                profile_control,
                plan_auxiliary_controls,
            ));
        }
        ComposerWorkflowLayoutResolver {
            steps,
            eligible_steps,
            palette: self.palette,
            icon_mode: self.icon_mode,
        }
    }

    pub(super) fn effective_workflow_step_profile(
        &self,
        workflow_id: &str,
        step: &Step,
    ) -> HarnessProfile {
        self.workflow_preview_profiles(workflow_id)
            .display_profile(step)
    }

    pub(super) fn workflow_preview_profiles(
        &self,
        workflow_id: &str,
    ) -> WorkflowPreviewProfiles<'_> {
        let (config, catalog, has_label_definitions) = match self
            .workflow_target_git_root
            .as_deref()
            .filter(|root| *root != self.state_dir)
        {
            Some(root) => match self
                .workflow_target_settings_cache
                .as_ref()
                .filter(|cached| cached.root == root)
            {
                Some(cached) => (
                    Cow::Borrowed(&cached.config),
                    Cow::Borrowed(&cached.catalog),
                    cached.has_label_definitions,
                ),
                None => (
                    Cow::Owned(ForgraConfig::default()),
                    Cow::Owned(HarnessCatalog::default()),
                    true,
                ),
            },
            None => (
                Cow::Borrowed(&self.forgra_config),
                Cow::Borrowed(&self.model_catalog),
                !self.label_definitions.is_empty(),
            ),
        };
        let mut options = self.workflow_options(workflow_id);
        options.plan_classification_enabled = config.classification.enabled;
        options.plan_labeling_enabled = config.labeling.enabled;
        WorkflowPreviewProfiles {
            config,
            catalog,
            options,
            has_label_definitions,
        }
    }

    pub(super) fn publish_workspace_automation(&self) {
        let mut modes = crate::task_runner::WorkspaceAutomation::new();
        for workflow in &self.workflows {
            if let Ok(graph) =
                self.workflow_graph_for_id_with_prompt(&workflow.id, WORKFLOW_PREVIEW_SAMPLE_PROMPT)
            {
                let steps = graph
                    .steps()
                    .iter()
                    .map(|step| {
                        (
                            crate::artifacts::configuration_id(&step.id).to_owned(),
                            self.effective_workflow_step_automation(&workflow.id, step),
                        )
                    })
                    .collect();
                modes.insert(workflow.id.clone(), steps);
            }
        }
        self.live_automation.send_replace(modes);
    }

    pub(super) fn effective_workflow_step_automation(
        &self,
        workflow_id: &str,
        step: &Step,
    ) -> StepAutomationMode {
        let id = crate::artifacts::configuration_id(&step.id);
        self.workflow_node_override(workflow_id, id)
            .and_then(|override_config| override_config.automation)
            .unwrap_or(step.automation)
    }

    pub(super) fn workflow_step_skill_label(&self, workflow_id: &str, step: &Step) -> String {
        match self
            .workflow_node_override(workflow_id, &step.id)
            .and_then(|override_config| override_config.skill.as_ref())
        {
            Some(StepSkillOverride::None) => "none".to_owned(),
            Some(StepSkillOverride::Skill(skill)) => skill.clone(),
            None => step.skill.as_ref().map_or_else(
                || "default".to_owned(),
                |skill| format!("default ({skill})"),
            ),
        }
    }

    pub(super) fn workflow_skill_entries(&self, step_id: &str) -> Vec<WorkflowSkillEntry> {
        let names = if let Some(step) = self.composer_workflow_step(step_id)
            && self
                .effective_workflow_step_profile(&self.composer.workflow_id, &step)
                .harness
                == HarnessKind::Claude
        {
            if step.mode == StepMode::Mutating {
                self.cached_claude_skills.as_slice()
            } else {
                &[]
            }
        } else {
            self.cached_skill_names.as_slice()
        };
        let mut entries = vec![
            WorkflowSkillEntry {
                label: "default".to_owned(),
                choice: WorkflowSkillChoice::Default,
            },
            WorkflowSkillEntry {
                label: "none".to_owned(),
                choice: WorkflowSkillChoice::None,
            },
        ];
        entries.extend(names.iter().map(|name| WorkflowSkillEntry {
            label: name.clone(),
            choice: WorkflowSkillChoice::Skill(name.clone()),
        }));
        entries
    }

    pub(super) fn workflow_node_override(
        &self,
        workflow_id: &str,
        step_id: &str,
    ) -> Option<&WorkflowNodeOverride> {
        self.workflow_overrides
            .get(workflow_id)
            .and_then(|steps| steps.get(step_id))
    }

    pub(super) fn workflow_options(&self, workflow_id: &str) -> TaskOptions {
        let mut harness_overrides = Vec::new();
        let mut command_overrides = Vec::new();
        let mut automation_overrides = Vec::new();
        if let Some(steps) = self.workflow_overrides.get(workflow_id) {
            for (step_id, override_config) in steps {
                if override_config.has_harness_override() {
                    harness_overrides.push((
                        step_id.clone(),
                        StepHarnessOverride {
                            role_selection: override_config.role_selection,
                            follow_opencode_role: override_config.follow_opencode_role,
                            harness: override_config.harness,
                            model: override_config.model.clone(),
                            effort: override_config.effort.clone(),
                            codex_service_tier: override_config.codex_service_tier,
                            codex_sandbox: None,
                            approval_policy: override_config.approval_policy,
                            skill: override_config.skill.clone(),
                        },
                    ));
                }
                if let Some(commands) = &override_config.commands {
                    command_overrides.push((step_id.clone(), runnable_run_test_commands(commands)));
                }
                if let Some(automation) = override_config.automation {
                    automation_overrides.push((step_id.clone(), automation));
                }
            }
        }
        TaskOptions::with_runtime_overrides(harness_overrides, command_overrides, BTreeMap::new())
            .diagram()
            .with_step_automation_overrides(automation_overrides)
            .with_git_delivery(self.effective_workflow_git_delivery(workflow_id))
    }

    pub(super) fn workflow_options_for_metadata(&self, metadata: &TaskMetadata) -> TaskOptions {
        if let Some(options) = crate::task_options::normalized_saved_options(metadata) {
            return options;
        }
        let options = TaskOptions::default();
        if let Some(delivery) = metadata.git_delivery {
            options.with_git_delivery(delivery)
        } else {
            options
        }
    }

    pub(super) fn effective_workflow_git_delivery(&self, workflow_id: &str) -> TaskDeliveryOptions {
        self.github_settings.pr_mode.workflow_delivery(
            self.workflow_git_delivery.get(workflow_id).copied(),
            self.remote_push_after_task_delivery,
        )
    }

    pub(super) fn update_workflow_git_delivery(
        &mut self,
        workflow_id: &str,
        update: impl FnOnce(&mut TaskDeliveryOptions),
    ) -> bool {
        if !self.ensure_workspace_owner("update workflow delivery options") {
            return false;
        }
        let mut delivery = self.effective_workflow_git_delivery(workflow_id);
        update(&mut delivery);
        self.workflow_git_delivery
            .insert(workflow_id.to_owned(), delivery.normalized());
        self.persist_workflow_git_delivery();
        true
    }

    fn persist_workflow_git_delivery(&mut self) {
        match save_tui_workflow_git_delivery_config(&self.state_dir, &self.workflow_git_delivery) {
            Ok(()) => {}
            Err(error) => self.config_warning = Some(format!("TUI config save failed: {error:#}")),
        }
    }
}

impl TuiApp {
    pub(super) fn update_workflow_node_override(
        &mut self,
        workflow_id: &str,
        step_id: &str,
        update: impl FnOnce(&mut WorkflowNodeOverride),
    ) -> bool {
        self.update_node_and_publish(workflow_id, step_id, None, update)
    }

    pub(super) fn toggle_workflow_automation(&mut self, workflow_id: &str, step: &Step) {
        let next = match self.effective_workflow_step_automation(workflow_id, step) {
            StepAutomationMode::Manual => StepAutomationMode::Automatic,
            StepAutomationMode::Automatic => StepAutomationMode::Manual,
        };
        let id = crate::artifacts::configuration_id(&step.id);
        self.update_node_and_publish(workflow_id, id, Some(next), |node| {
            // Keep an explicit Manual choice for Replan even when it matches the default.
            node.automation = (id == "replan" || next != step.automation).then_some(next);
        });
    }

    fn update_node_and_publish(
        &mut self,
        workflow_id: &str,
        step_id: &str,
        changed_mode: Option<StepAutomationMode>,
        update: impl FnOnce(&mut WorkflowNodeOverride),
    ) -> bool {
        if !self.ensure_workspace_owner("update workflow overrides") {
            return false;
        }
        let steps = self
            .workflow_overrides
            .entry(workflow_id.to_owned())
            .or_default();
        let override_config = steps.entry(step_id.to_owned()).or_default();
        update(override_config);
        if override_config.is_empty() {
            steps.remove(step_id);
        }
        if steps.is_empty() {
            self.workflow_overrides.remove(workflow_id);
        }
        // After an invalid startup only explicitly changed icons have live values.
        if let Some(mode) = changed_mode {
            self.live_automation.send_modify(|modes| {
                modes
                    .entry(workflow_id.to_owned())
                    .or_default()
                    .insert(step_id.to_owned(), mode);
            });
        }
        self.persist_workflow_overrides();
        if let Some(mode) = changed_mode {
            let label = match mode {
                StepAutomationMode::Manual => "Manual",
                StepAutomationMode::Automatic => "Auto",
            };
            let mut name = step_display_name(step_id).to_owned();
            if let Some(first) = name.get_mut(..1) {
                first.make_ascii_uppercase();
            }
            let message = format!("{name} set to {label} for future checks across this workspace.");
            if let Some(warning) = &mut self.config_warning {
                warning.push_str(" The live setting may be lost on reload or restart.");
                self.status_message = None;
                self.error_message = Some(warning.clone());
            } else {
                self.status_message = Some(message);
            }
        }
        true
    }

    fn persist_workflow_overrides(&mut self) {
        ensure_replan_manual_automation(&mut self.workflow_overrides);
        match save_tui_workflow_overrides_config(&self.state_dir, &self.workflow_overrides) {
            Ok(()) => {
                self.config_warning = None;
                self.invalidate_task_dashboard_projection(self.runtime_tx.clone().as_ref());
            }
            Err(error) => self.config_warning = Some(format!("TUI config save failed: {error:#}")),
        }
    }

    pub(super) fn set_run_test_command_for_step(
        &mut self,
        workflow_id: &str,
        step_id: &str,
        command_index: usize,
        command: Vec<String>,
    ) -> bool {
        self.update_run_test_commands_for_step(workflow_id, step_id, |commands| {
            let is_synthetic_blank_row = commands.is_empty() && command_index == 0;
            if let Some(existing) = commands.get_mut(command_index) {
                *existing = command;
                true
            } else if is_synthetic_blank_row && !run_test_command_is_blank(&command) {
                commands.push(command);
                true
            } else {
                false
            }
        })
    }

    pub(super) fn add_run_test_command_for_step(
        &mut self,
        workflow_id: &str,
        step_id: &str,
        command: Vec<String>,
    ) -> bool {
        self.update_run_test_commands_for_step(workflow_id, step_id, |commands| {
            commands.push(command);
            true
        })
    }

    pub(super) fn remove_run_test_command_for_step(
        &mut self,
        workflow_id: &str,
        step_id: &str,
        command_index: usize,
    ) -> bool {
        self.update_run_test_commands_for_step(workflow_id, step_id, |commands| {
            if command_index < commands.len() {
                commands.remove(command_index);
                true
            } else {
                false
            }
        })
    }

    fn update_run_test_commands_for_step(
        &mut self,
        workflow_id: &str,
        step_id: &str,
        update: impl FnOnce(&mut Vec<Vec<String>>) -> bool,
    ) -> bool {
        if !self.ensure_workspace_owner("update run-test commands") {
            return false;
        }
        let Ok(graph) = self.workflow_graph_for_id(workflow_id) else {
            return false;
        };
        let Some(step) = graph.step(step_id) else {
            return false;
        };
        let mut commands = self.effective_run_test_commands(workflow_id, step);
        if update(&mut commands) {
            return self.update_workflow_node_override(workflow_id, step_id, |override_config| {
                override_config.commands = Some(commands);
            });
        }
        true
    }

    pub(super) fn effective_run_test_commands(
        &self,
        workflow_id: &str,
        step: &Step,
    ) -> Vec<Vec<String>> {
        self.workflow_node_override(workflow_id, &step.id)
            .and_then(|override_config| override_config.commands.clone())
            .or_else(|| match &step.kind {
                StepKind::Tool {
                    tool: ToolSpec::RunTests { commands },
                } => Some(commands.clone()),
                _ => None,
            })
            .unwrap_or_default()
    }

    pub(super) fn workflow_model_entries_for_step(
        &self,
        workflow_id: &str,
        step: &Step,
    ) -> Vec<PickerEntry> {
        let profiles = self.workflow_preview_profiles(workflow_id);
        if profiles.disabled(workflow_id, &step.id) {
            return Vec::new();
        }
        let profile = profiles.display_profile(step);
        self.with_model_status(
            &profiles.catalog,
            profile.harness,
            step.harness_role,
            model_picker_entries(
                &profiles.catalog,
                profile.harness,
                step.harness_role,
                profile.picker_presets(),
            ),
        )
    }

    pub(super) fn workflow_model_entries_for_query(
        &self,
        workflow_id: &str,
        step: &Step,
        query: &str,
    ) -> Vec<PickerEntry> {
        filter_picker_entries_for_query(
            self.workflow_model_entries_for_step(workflow_id, step),
            query,
        )
    }

    pub(super) fn workflow_effort_entries_for_step(
        &self,
        workflow_id: &str,
        step: &Step,
    ) -> Vec<PickerEntry> {
        let profiles = self.workflow_preview_profiles(workflow_id);
        if profiles.disabled(workflow_id, &step.id) {
            return Vec::new();
        }
        let profile = profiles.display_profile(step);
        effort_picker_entries(
            &profiles.catalog,
            profile.harness,
            profile.model.as_deref(),
            profile.effort.as_deref(),
        )
    }
}

fn fallback_profile_for_step(step: &Step) -> HarnessProfile {
    step.harness_role
        .map(default_profile_for_role)
        .unwrap_or(HarnessProfile {
            opencode_agent: None,
            harness: step.harness,
            model: None,
            effort: None,
            codex_service_tier: None,
            codex_sandbox: None,
            approval_policy: None,
        })
}

fn workflow_step_display_profile<'a>(
    step: &Step,
    profile: Option<&'a HarnessProfile>,
) -> std::borrow::Cow<'a, HarnessProfile> {
    profile.map_or_else(
        || std::borrow::Cow::Owned(fallback_profile_for_step(step)),
        std::borrow::Cow::Borrowed,
    )
}

fn normalized_workflow_preview_target(target_input: &str, base_dir: &Utf8Path) -> Utf8PathBuf {
    let trimmed = target_input.trim();
    if trimmed.is_empty() {
        base_dir.to_path_buf()
    } else {
        Utf8PathBuf::from(trimmed)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct WorkflowGraphLayout {
    pub(super) nodes: Vec<WorkflowGraphNodeLayout>,
    pub(super) edges: Vec<WorkflowGraphEdge>,
    pub(super) lines: Vec<Line<'static>>,
    pub(super) width: usize,
    pub(super) height: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct WorkflowGraphNodeLayout {
    pub(super) step_index: usize,
    pub(super) x: usize,
    pub(super) y: usize,
    pub(super) width: usize,
    pub(super) height: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ComposerWorkflowGraphLayout {
    pub(super) layout: WorkflowGraphLayout,
    pub(super) nodes: Vec<ComposerWorkflowNodeVisual>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ComposerWorkflowLabelDensity {
    Full,
    Tight,
    Minimal,
}

impl ComposerWorkflowLabelDensity {
    pub(super) const FIT_ORDER: [Self; 3] = [Self::Full, Self::Tight, Self::Minimal];

    pub(super) fn next_richer(self) -> Option<Self> {
        match self {
            Self::Minimal => Some(Self::Tight),
            Self::Tight => Some(Self::Full),
            Self::Full => None,
        }
    }

    fn detail_index(self) -> usize {
        match self {
            Self::Minimal => 0,
            Self::Tight => 1,
            Self::Full => 2,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ComposerWorkflowDetailRow {
    detail: String,
    segments: Vec<ComposerWorkflowDetailSegment>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ResolvedComposerWorkflowStep {
    name: std::ops::Range<usize>,
    difficulty: Option<std::ops::Range<usize>>,
    difficulty_row: usize,
    step_id: String,
    title: String,
    connector_label: String,
    disabled: bool,
    collapsible: bool,
    collapsed: bool,
    profile_control: bool,
    plan_auxiliary_controls: bool,
    style: WorkflowNodeStyle,
    details: [ComposerWorkflowDetailRow; 3],
}

pub(super) struct ComposerWorkflowLayoutResolver {
    steps: Vec<ResolvedComposerWorkflowStep>,
    eligible_steps: Vec<usize>,
    palette: ThemePalette,
    icon_mode: IconMode,
}

impl ComposerWorkflowLayoutResolver {
    pub(super) fn eligible_step_indices(&self) -> &[usize] {
        &self.eligible_steps
    }

    pub(super) fn layout(
        &self,
        graph: &WorkflowGraph,
        densities: &[ComposerWorkflowLabelDensity],
    ) -> ComposerWorkflowGraphLayout {
        let nodes = self
            .steps
            .iter()
            .enumerate()
            .map(|(index, step)| {
                let density = densities
                    .get(index)
                    .copied()
                    .unwrap_or(ComposerWorkflowLabelDensity::Full);
                step.visual(density)
            })
            .collect::<Vec<_>>();
        let layout = workflow_graph_layout(graph, &nodes, self.palette, self.icon_mode);
        ComposerWorkflowGraphLayout { layout, nodes }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ComposerWorkflowNodeVisual {
    pub(super) name: std::ops::Range<usize>,
    pub(super) difficulty: Option<std::ops::Range<usize>>,
    pub(super) difficulty_row: usize,
    pub(super) step_id: String,
    pub(super) title: String,
    pub(super) detail: String,
    pub(super) detail_segments: Vec<ComposerWorkflowDetailSegment>,
    pub(super) connector_label: String,
    pub(super) disabled: bool,
    pub(super) collapsible: bool,
    pub(super) collapsed: bool,
    pub(super) profile_control: bool,
    pub(super) plan_auxiliary_controls: bool,
    style: WorkflowNodeStyle,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ComposerWorkflowDetailSegment {
    pub(super) field: ComposerWorkflowDetailField,
    pub(super) start: usize,
    pub(super) end: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ComposerWorkflowDetailField {
    Harness,
    Model,
    Effort,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct WorkflowGraphEdge {
    pub(super) from: usize,
    pub(super) to: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct WorkflowSkillEntry {
    pub(super) label: String,
    pub(super) choice: WorkflowSkillChoice,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum WorkflowSkillChoice {
    Default,
    None,
    Skill(String),
}

impl ComposerWorkflowNodeVisual {
    pub(super) fn hidden(&self) -> bool {
        self.step_id == "replan" && self.disabled
    }
}

fn visible_workflow_edges(
    graph: &WorkflowGraph,
    visuals: &[ComposerWorkflowNodeVisual],
) -> Vec<WorkflowGraphEdge> {
    // Implement requires Plan directly. Exclude hidden Replan before reducing
    // redundant edges so the direct Plan to Implement edge survives.
    let index_by_id = graph
        .steps()
        .iter()
        .enumerate()
        .filter(|(index, _)| !visuals[*index].hidden())
        .map(|(index, step)| (step.id.as_str(), index))
        .collect::<BTreeMap<_, _>>();
    let mut direct = Vec::new();
    let mut adjacency = vec![Vec::new(); graph.steps().len()];
    for (child_index, step) in graph.steps().iter().enumerate() {
        if visuals[child_index].hidden() {
            continue;
        }
        for required in step.required_artifacts.iter().chain(&step.run_after) {
            if let Some(parent_index) = index_by_id.get(required.as_str()).copied() {
                direct.push(WorkflowGraphEdge {
                    from: parent_index,
                    to: child_index,
                });
                adjacency[parent_index].push(child_index);
            }
        }
    }
    direct
        .into_iter()
        .filter(|edge| !has_alternate_workflow_path(&adjacency, edge.from, edge.to))
        .collect()
}

fn has_alternate_workflow_path(adjacency: &[Vec<usize>], from: usize, to: usize) -> bool {
    let mut stack = adjacency
        .get(from)
        .into_iter()
        .flatten()
        .copied()
        .filter(|child| *child != to)
        .collect::<Vec<_>>();
    let mut seen = BTreeSet::new();
    while let Some(node) = stack.pop() {
        if node == to {
            return true;
        }
        if !seen.insert(node) {
            continue;
        }
        if let Some(children) = adjacency.get(node) {
            stack.extend(children.iter().copied());
        }
    }
    false
}

fn workflow_graph_layout(
    graph: &WorkflowGraph,
    visuals: &[ComposerWorkflowNodeVisual],
    palette: ThemePalette,
    icon_mode: IconMode,
) -> WorkflowGraphLayout {
    let edges = visible_workflow_edges(graph, visuals);
    let mut diagram = mermaid_text::Graph::new(mermaid_text::Direction::LeftToRight);
    let mut diagram_step_indices = Vec::new();
    for (index, visual) in visuals.iter().enumerate() {
        if visual.hidden() {
            continue;
        }
        diagram_step_indices.push(index);
        let node_id = workflow_mermaid_node_id(index);
        let label = if visual.profile_control {
            let pad = " ".repeat(
                display_width(composer_workflow_profile_glyph(false, icon_mode)).saturating_add(1),
            );
            format!("{}{}{}\n{}", pad, visual.title, pad, visual.detail)
        } else if visual.plan_auxiliary_controls {
            let pad = " ".repeat(
                display_width(composer_workflow_plan_auxiliary_glyph(
                    PlanAuxiliaryAction::Classification,
                    icon_mode,
                ))
                .saturating_add(1)
                .saturating_add(display_width(composer_workflow_plan_auxiliary_glyph(
                    PlanAuxiliaryAction::Labeling,
                    icon_mode,
                )))
                .saturating_add(1),
            );
            format!("{}{}{}\n{}", pad, visual.title, pad, visual.detail)
        } else {
            format!("{}\n{}", visual.title, visual.detail)
        };
        diagram.nodes.push(mermaid_text::Node::new(
            node_id.clone(),
            label,
            mermaid_text::NodeShape::Rectangle,
        ));
        diagram
            .node_styles
            .insert(node_id, workflow_mermaid_node_style(visual.style, palette));
    }
    for edge in &edges {
        diagram.edges.push(mermaid_text::Edge::new(
            workflow_mermaid_node_id(edge.from),
            workflow_mermaid_node_id(edge.to),
            Some(visuals[edge.from].connector_label.clone()),
        ));
    }
    let config = mermaid_text::layout::LayoutConfig::with_gaps(4, 1);
    let positions = mermaid_text::layout::sugiyama_layout(&diagram, &config).positions;
    let subgraph_bounds = mermaid_text::layout::compute_subgraph_bounds(&diagram, &positions);
    let plain = mermaid_text::render::render(&diagram, &positions, &subgraph_bounds);
    let colored = mermaid_text::render::render_color(&diagram, &positions, &subgraph_bounds);
    let rendered_plain = if icon_mode == IconMode::Ascii {
        mermaid_text::to_ascii(&plain)
    } else {
        plain
    };
    let rendered_colored = if icon_mode == IconMode::Ascii {
        mermaid_text::to_ascii(&colored)
    } else {
        colored
    };
    let rendered_plain = normalize_workflow_mermaid_automation_spacing(&rendered_plain);
    let rendered_colored = normalize_workflow_mermaid_automation_spacing(&rendered_colored);
    let lines = ansi_sgr_lines(&rendered_colored, palette.text_style());
    let render_y_origin = diagram
        .nodes
        .iter()
        .filter_map(|node| positions.get(&node.id).map(|(_, y)| *y))
        .min()
        .unwrap_or(0);
    let nodes = diagram
        .nodes
        .iter()
        .enumerate()
        .filter_map(|(position, node)| {
            let step_index = *diagram_step_indices.get(position)?;
            let (x, y) = positions.get(&node.id).copied()?;
            Some(WorkflowGraphNodeLayout {
                step_index,
                x,
                y: y.saturating_sub(render_y_origin),
                width: workflow_mermaid_node_width(node),
                height: workflow_mermaid_node_height(node),
            })
        })
        .collect::<Vec<_>>();
    let width = rendered_plain
        .lines()
        .map(unicode_width::UnicodeWidthStr::width)
        .max()
        .unwrap_or(0);
    let height = rendered_plain.lines().count().max(1);
    WorkflowGraphLayout {
        nodes,
        edges,
        lines,
        width,
        height,
    }
}

fn normalize_workflow_mermaid_automation_spacing(source: &str) -> String {
    let mut normalized = String::with_capacity(source.len());
    let mut chars = source.chars().peekable();
    while let Some(ch) = chars.next() {
        normalized.push(ch);
        if !matches!(ch, '✋' | '⚡') {
            continue;
        }

        while chars.peek() == Some(&'\x1b') {
            normalized.push(chars.next().expect("peeked ANSI escape"));
            let Some(introducer) = chars.next() else {
                break;
            };
            normalized.push(introducer);
            if introducer == '[' {
                for ansi_char in chars.by_ref() {
                    normalized.push(ansi_char);
                    if ('@'..='~').contains(&ansi_char) {
                        break;
                    }
                }
            }
        }

        if chars.peek() == Some(&' ') {
            chars.next();
        }
    }
    normalized
}

fn workflow_mermaid_node_id(index: usize) -> String {
    format!("S{index}")
}

pub(super) fn workflow_graph_node_label_x(
    node: &WorkflowGraphNodeLayout,
    label_width: usize,
) -> usize {
    let interior_width = node.width.saturating_sub(2);
    node.x
        .saturating_add(1)
        .saturating_add(interior_width.saturating_sub(label_width) / 2)
}

fn workflow_mermaid_node_width(node: &mermaid_text::Node) -> usize {
    node.label_width() + 4
}

pub(super) fn composer_workflow_profile_glyph(manual: bool, icon_mode: IconMode) -> &'static str {
    match (manual, icon_mode) {
        (false, IconMode::Nerd) => "\u{f0ce}",
        (false, IconMode::Unicode) => "▦",
        (false, IconMode::Ascii) => "P",
        (true, IconMode::Nerd) => "\u{f0e2}",
        (true, IconMode::Unicode) => "↺",
        (true, IconMode::Ascii) => "R",
    }
}

pub(super) fn composer_workflow_plan_auxiliary_glyph(
    action: PlanAuxiliaryAction,
    icon_mode: IconMode,
) -> &'static str {
    match (action, icon_mode) {
        (PlanAuxiliaryAction::Classification, IconMode::Nerd) => "\u{f0e4}",
        (PlanAuxiliaryAction::Classification, IconMode::Unicode) => "◈",
        (PlanAuxiliaryAction::Classification, IconMode::Ascii) => "C",
        (PlanAuxiliaryAction::Labeling, IconMode::Nerd) => "\u{f02b}",
        (PlanAuxiliaryAction::Labeling, IconMode::Unicode) => "⚑",
        (PlanAuxiliaryAction::Labeling, IconMode::Ascii) => "L",
    }
}

fn workflow_mermaid_node_height(node: &mermaid_text::Node) -> usize {
    3 + node.label_line_count().saturating_sub(1)
}

pub(super) const COMPOSER_WORKFLOW_NODE_ROW_MAX_WIDTH: usize = 44;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WorkflowNodeStyle {
    ReadOnly,
    Mutating,
    Disabled,
}

impl ResolvedComposerWorkflowStep {
    #[allow(clippy::too_many_arguments)]
    fn new(
        step: &Step,
        automation: StepAutomationMode,
        icon_mode: IconMode,
        profiles: &[HarnessProfile],
        disabled: bool,
        minimum: Option<RefactorMinimum>,
        collapsed: bool,
        profile_control: bool,
        plan_auxiliary_controls: bool,
    ) -> Self {
        let difficulty_text = minimum.map(|value| {
            let icon =
                activity_icon(ActivityRailItem::Settings, icon_mode).trim_end_matches('\u{fe0e}');
            format!("{icon} {}", value.threshold())
        });
        let details = if collapsed {
            let row = ComposerWorkflowDetailRow {
                detail: difficulty_text.clone().unwrap_or_default(),
                segments: Vec::new(),
            };
            [row.clone(), row.clone(), row]
        } else if disabled && minimum.is_none() {
            let row = ComposerWorkflowDetailRow {
                detail: "Disabled".to_owned(),
                segments: Vec::new(),
            };
            [row.clone(), row.clone(), row]
        } else if composer_workflow_step_has_profile(step) {
            let labels = workflow_profile_labels(step, profiles, true);
            [
                composer_workflow_harness_detail_row(
                    &labels,
                    ComposerWorkflowLabelDensity::Minimal,
                ),
                composer_workflow_harness_detail_row(&labels, ComposerWorkflowLabelDensity::Tight),
                composer_workflow_harness_detail_row(&labels, ComposerWorkflowLabelDensity::Full),
            ]
        } else {
            let (detail, segments) = composer_workflow_fixed_detail_row(step);
            let row = ComposerWorkflowDetailRow { detail, segments };
            [row.clone(), row.clone(), row]
        };
        let mut title = composer_workflow_title_row(step_display_name(&step.id));
        let name = 0..display_width(&title);
        let difficulty = difficulty_text.as_ref().map(|text| {
            if collapsed {
                // Collapsed steps show the control centred on the second row.
                0..display_width(text)
            } else {
                // Mermaid stores one glyph per cell. Omit the zero-width text selector.
                title.push_str(&format!(" {text}"));
                name.end + 1..display_width(&title)
            }
        });
        let difficulty_row = if collapsed && difficulty.is_some() {
            2
        } else {
            1
        };
        let style = if disabled {
            WorkflowNodeStyle::Disabled
        } else if step.mode == StepMode::Mutating {
            WorkflowNodeStyle::Mutating
        } else {
            WorkflowNodeStyle::ReadOnly
        };

        Self {
            step_id: step.id.clone(),
            title,
            name,
            difficulty,
            difficulty_row,
            connector_label: workflow_connector_automation_icon(automation, icon_mode).to_owned(),
            disabled,
            collapsible: minimum.is_some(),
            collapsed,
            profile_control,
            plan_auxiliary_controls,
            style,
            details,
        }
    }

    fn visual(&self, density: ComposerWorkflowLabelDensity) -> ComposerWorkflowNodeVisual {
        let row = &self.details[density.detail_index()];
        ComposerWorkflowNodeVisual {
            step_id: self.step_id.clone(),
            title: self.title.clone(),
            name: self.name.clone(),
            difficulty: self.difficulty.clone(),
            difficulty_row: self.difficulty_row,
            detail: row.detail.clone(),
            detail_segments: row.segments.clone(),
            connector_label: self.connector_label.clone(),
            disabled: self.disabled,
            collapsible: self.collapsible,
            collapsed: self.collapsed,
            profile_control: self.profile_control,
            plan_auxiliary_controls: self.plan_auxiliary_controls,
            style: self.style,
        }
    }
}

fn composer_workflow_title_row(step_id: &str) -> String {
    truncate_display_width_ascii(
        &step_id.to_ascii_uppercase(),
        COMPOSER_WORKFLOW_NODE_ROW_MAX_WIDTH,
    )
}

fn composer_workflow_fixed_detail_row(step: &Step) -> (String, Vec<ComposerWorkflowDetailSegment>) {
    match &step.kind {
        StepKind::Tool { tool } => (
            truncate_display_width_ascii(
                &tool.id().replace('_', " "),
                COMPOSER_WORKFLOW_NODE_ROW_MAX_WIDTH,
            ),
            Vec::new(),
        ),
        StepKind::AskUser { .. } => ("ask user".to_owned(), Vec::new()),
        StepKind::Harness => (String::new(), Vec::new()),
    }
}

pub(super) fn composer_workflow_step_has_profile(step: &Step) -> bool {
    matches!(&step.kind, StepKind::Harness)
        || matches!(
            (&step.kind, step.harness_role),
            (
                StepKind::Tool {
                    tool: ToolSpec::Git { .. },
                },
                Some(HarnessRole::Git)
            )
        )
}

pub(super) fn workflow_profile_labels(
    step: &Step,
    profiles: &[HarnessProfile],
    compact: bool,
) -> [String; 3] {
    let first = workflow_step_display_profile(step, profiles.first());
    let default = if matches!(
        first.harness.real_kind(),
        HarnessKind::Antigravity | HarnessKind::Muse | HarnessKind::Claude
    ) {
        "Auto"
    } else {
        ""
    };
    let mut provider = if compact {
        composer_workflow_harness_label(first.harness)
    } else {
        first.harness.display_name()
    };
    let mut model = model_label(first.model.as_deref().unwrap_or(default));
    let default = if first.harness.real_kind() == HarnessKind::OpenCode {
        "Default"
    } else {
        default
    };
    let mut effort = first.effort.as_deref().unwrap_or(default).to_owned();
    for other in profiles.iter().skip(1) {
        if other.harness != first.harness {
            provider = "Multiple";
        }
        if other.model != first.model {
            model = "Multiple".into();
        }
        if !other
            .effort
            .as_deref()
            .unwrap_or(default)
            .eq_ignore_ascii_case(&effort)
        {
            effort = "Multiple".into();
        }
    }
    if profiles.len() > 1
        && let Some(initial) = effort.get_mut(..1)
    {
        initial.make_ascii_uppercase();
    }
    [provider.to_owned(), model, effort]
}

fn composer_workflow_harness_detail_row(
    labels: &[String; 3],
    density: ComposerWorkflowLabelDensity,
) -> ComposerWorkflowDetailRow {
    let all_parts = [
        (ComposerWorkflowDetailField::Harness, labels[0].as_str()),
        (ComposerWorkflowDetailField::Model, labels[1].as_str()),
        (ComposerWorkflowDetailField::Effort, labels[2].as_str()),
    ];
    let parts = match density {
        ComposerWorkflowLabelDensity::Full | ComposerWorkflowLabelDensity::Tight => &all_parts[..],
        ComposerWorkflowLabelDensity::Minimal => &all_parts[1..],
    };
    let separator = match density {
        ComposerWorkflowLabelDensity::Full => " / ",
        ComposerWorkflowLabelDensity::Tight | ComposerWorkflowLabelDensity::Minimal => "/",
    };
    let mut detail = String::new();
    let mut cursor = 0usize;
    let mut segments = Vec::new();
    for (index, (field, text)) in parts.iter().enumerate() {
        if index > 0 {
            detail.push_str(separator);
            cursor = cursor.saturating_add(display_width(separator));
        }
        let start = cursor;
        detail.push_str(text);
        cursor = cursor.saturating_add(display_width(text));
        segments.push(ComposerWorkflowDetailSegment {
            field: *field,
            start,
            end: cursor,
        });
    }

    let detail = truncate_display_width_ascii(&detail, COMPOSER_WORKFLOW_NODE_ROW_MAX_WIDTH);
    let detail_width = display_width(&detail);
    let segments = segments
        .into_iter()
        .filter_map(|segment| {
            let start = segment.start.min(detail_width);
            let end = segment.end.min(detail_width);
            (start < end).then_some(ComposerWorkflowDetailSegment {
                field: segment.field,
                start,
                end,
            })
        })
        .collect();
    ComposerWorkflowDetailRow { detail, segments }
}

fn composer_workflow_harness_label(harness: HarnessKind) -> &'static str {
    match harness {
        HarnessKind::Antigravity => "AGY",
        _ => harness.display_name(),
    }
}

fn workflow_connector_automation_icon(
    mode: StepAutomationMode,
    icon_mode: IconMode,
) -> &'static str {
    match (mode, icon_mode) {
        (StepAutomationMode::Manual, IconMode::Ascii) => "M",
        (StepAutomationMode::Automatic, IconMode::Ascii) => "A",
        (StepAutomationMode::Manual, IconMode::Unicode | IconMode::Nerd) => "✋",
        (StepAutomationMode::Automatic, IconMode::Unicode | IconMode::Nerd) => "⚡",
    }
}

fn workflow_mermaid_node_style(
    style: WorkflowNodeStyle,
    palette: ThemePalette,
) -> mermaid_text::types::NodeStyle {
    let (fill, stroke, color) = match style {
        WorkflowNodeStyle::ReadOnly => (
            mermaid_rgb_from_color(palette.diff_add_bg, mermaid_text::types::Rgb(18, 75, 35)),
            mermaid_rgb_from_color(palette.success, mermaid_text::types::Rgb(0, 160, 80)),
            mermaid_rgb_from_color(palette.text, mermaid_text::types::Rgb(230, 230, 230)),
        ),
        WorkflowNodeStyle::Mutating => (
            mermaid_rgb_from_color(palette.diff_modify_bg, mermaid_text::types::Rgb(84, 70, 22)),
            mermaid_rgb_from_color(palette.warning, mermaid_text::types::Rgb(230, 180, 0)),
            mermaid_rgb_from_color(palette.text, mermaid_text::types::Rgb(230, 230, 230)),
        ),
        WorkflowNodeStyle::Disabled => (
            mermaid_rgb_from_color(palette.composer_bg, mermaid_text::types::Rgb(40, 40, 40)),
            mermaid_rgb_from_color(palette.muted, mermaid_text::types::Rgb(120, 120, 120)),
            mermaid_rgb_from_color(palette.muted, mermaid_text::types::Rgb(160, 160, 160)),
        ),
    };
    mermaid_text::types::NodeStyle {
        fill: Some(fill),
        stroke: Some(stroke),
        color: Some(color),
    }
}

fn mermaid_rgb_from_color(
    color: Color,
    fallback: mermaid_text::types::Rgb,
) -> mermaid_text::types::Rgb {
    match color {
        Color::Black => mermaid_text::types::Rgb(0, 0, 0),
        Color::Red => mermaid_text::types::Rgb(170, 0, 0),
        Color::Green => mermaid_text::types::Rgb(0, 170, 0),
        Color::Yellow => mermaid_text::types::Rgb(170, 170, 0),
        Color::Blue => mermaid_text::types::Rgb(0, 0, 170),
        Color::Magenta => mermaid_text::types::Rgb(170, 0, 170),
        Color::Cyan => mermaid_text::types::Rgb(0, 170, 170),
        Color::Gray => mermaid_text::types::Rgb(170, 170, 170),
        Color::DarkGray => mermaid_text::types::Rgb(85, 85, 85),
        Color::LightRed => mermaid_text::types::Rgb(255, 85, 85),
        Color::LightGreen => mermaid_text::types::Rgb(85, 255, 85),
        Color::LightYellow => mermaid_text::types::Rgb(255, 255, 85),
        Color::LightBlue => mermaid_text::types::Rgb(85, 85, 255),
        Color::LightMagenta => mermaid_text::types::Rgb(255, 85, 255),
        Color::LightCyan => mermaid_text::types::Rgb(85, 255, 255),
        Color::White => mermaid_text::types::Rgb(255, 255, 255),
        Color::Rgb(red, green, blue) => mermaid_text::types::Rgb(red, green, blue),
        Color::Indexed(_) | Color::Reset => fallback,
    }
}

pub(super) fn command_line(command: &[String]) -> String {
    shell_words::join(command.iter().map(String::as_str))
}

pub(super) fn run_test_command_display(command: &[String]) -> String {
    if run_test_command_is_blank(command) {
        "(blank)".to_owned()
    } else {
        command_line(command)
    }
}

fn runnable_run_test_commands(commands: &[Vec<String>]) -> Vec<Vec<String>> {
    commands
        .iter()
        .filter(|command| !run_test_command_is_blank(command))
        .cloned()
        .collect()
}

fn run_test_command_is_blank(command: &[String]) -> bool {
    command.is_empty() || command.iter().all(|part| part.trim().is_empty())
}

pub(super) fn parse_command_line(value: &str) -> Result<Vec<String>> {
    if value.trim().is_empty() {
        return Ok(Vec::new());
    }
    let command =
        shell_words::split(value).map_err(|error| anyhow!("invalid command syntax: {error}"))?;
    if command.iter().any(|part| part.trim().is_empty()) {
        bail!("command arguments cannot be empty");
    }
    Ok(command)
}
