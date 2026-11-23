use super::*;

const WORKFLOW_PREVIEW_SAMPLE_PROMPT: &str = "Preview workflow task";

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
        input: WorkflowInput,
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
            self.status_message = Some(format!("task {} blocked", outcome.task_id));
            return;
        }
        let manifest_input = ArtifactStore::find_from(&self.state_dir, outcome.task_id)
            .and_then(|store| store.read_metadata())
            .ok()
            .and_then(|metadata| metadata.input)
            .unwrap_or(input);
        let manifest =
            TuiLaunchManifest::start_workflow(workflow_id.clone(), manifest_input, 1, options);
        if let Err(error) = self.enqueue_prepared_task(
            outcome,
            workflow_id,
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
        let registry = built_in_registry()?;
        registry.require(workflow_id)?.graph(&input)
    }

    pub(super) fn composer_workflow_graph_layout(
        &self,
        workflow_id: &str,
        graph: &WorkflowGraph,
    ) -> ComposerWorkflowGraphLayout {
        self.composer_workflow_graph_layout_with_density(
            workflow_id,
            graph,
            ComposerWorkflowLabelDensity::Full,
        )
    }

    pub(super) fn composer_workflow_graph_layout_with_density(
        &self,
        workflow_id: &str,
        graph: &WorkflowGraph,
        density: ComposerWorkflowLabelDensity,
    ) -> ComposerWorkflowGraphLayout {
        let nodes = graph
            .steps()
            .iter()
            .map(|step| {
                let bypassed = self.effective_workflow_step_bypass(workflow_id, step);
                let automation = self.effective_workflow_step_automation(workflow_id, step);
                let profile = composer_workflow_step_has_profile(step)
                    .then(|| self.effective_workflow_step_profile(workflow_id, step));
                composer_workflow_node_visual(
                    step,
                    bypassed,
                    automation,
                    self.icon_mode,
                    profile.as_ref(),
                    density,
                )
            })
            .collect::<Vec<_>>();
        let visuals = nodes
            .iter()
            .map(ComposerWorkflowNodeVisual::workflow_visual)
            .collect::<Vec<_>>();
        let layout = workflow_graph_layout_with(
            graph,
            &visuals,
            WorkflowGraphDirection::LeftToRight,
            self.palette,
            self.icon_mode,
        );
        ComposerWorkflowGraphLayout { layout, nodes }
    }

    pub(super) fn effective_workflow_step_profile(
        &self,
        workflow_id: &str,
        step: &Step,
    ) -> HarnessProfile {
        self.workflow_step_launch_profile(workflow_id, step)
            .for_display(&self.model_catalog)
    }

    pub(super) fn workflow_step_launch_profile(
        &self,
        workflow_id: &str,
        step: &Step,
    ) -> HarnessProfile {
        let (config, _warning) = load_forgra_config(&self.state_dir);
        let profile_role = step_harness_profile_role(step);
        let mut profile = profile_role
            .map(|role| profile_for_role_or_default(&config, role))
            .unwrap_or_else(|| fallback_profile_for_step(step));
        if step.harness_profile_role.is_some() {
            profile.codex_sandbox = None;
            profile.approval_policy = None;
        }
        if let Some(override_config) = self.workflow_node_override(workflow_id, &step.id) {
            profile.apply_step_model_settings(
                override_config.harness,
                &override_config.model,
                &override_config.effort,
            );
            if let Some(service_tier) = override_config.codex_service_tier {
                profile.codex_service_tier = service_tier.profile_tier();
            }
        }
        if let Some(approval_policy) = self
            .workflow_node_override(workflow_id, &step.id)
            .and_then(|override_config| override_config.approval_policy)
        {
            profile.approval_policy = Some(approval_policy);
        }
        let preferred_effort = preferred_effort_for_step_harness(step, profile.harness);
        effective_profile_with_effort(&self.model_catalog, profile, preferred_effort)
    }

    pub(super) fn workflow_harness_selection_profile(
        &self,
        workflow_id: &str,
        step: &Step,
        harness: HarnessKind,
    ) -> HarnessProfile {
        let mut profile = self.workflow_step_picker_profile(workflow_id, step);
        if profile.harness != harness {
            profile.model = None;
            profile.effort = None;
            profile.codex_service_tier = None;
        }
        profile.harness = harness;
        effective_profile_with_effort(
            &self.model_catalog,
            profile,
            preferred_effort_for_step_harness(step, harness),
        )
    }

    pub(super) fn workflow_step_picker_profile(
        &self,
        workflow_id: &str,
        step: &Step,
    ) -> HarnessProfile {
        let mut profile = self.workflow_step_launch_profile(workflow_id, step);
        if profile.harness.real_kind() == HarnessKind::Antigravity {
            let local = self.workflow_node_override(workflow_id, &step.id);
            (profile.model, profile.effort) = self
                .model_catalog
                .harness(profile.harness)
                .antigravity_selection(
                    local.and_then(|settings| settings.model.as_deref()),
                    local.and_then(|settings| settings.effort.as_deref()),
                );
        }
        profile
    }

    pub(super) fn effective_workflow_step_automation(
        &self,
        workflow_id: &str,
        step: &Step,
    ) -> StepAutomationMode {
        self.workflow_node_override(workflow_id, &step.id)
            .and_then(|override_config| override_config.automation)
            .unwrap_or(step.automation)
    }

    pub(super) fn effective_workflow_step_bypass(&self, workflow_id: &str, step: &Step) -> bool {
        self.workflow_node_override(workflow_id, &step.id)
            .is_some_and(|override_config| override_config.bypass)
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

    pub(super) fn workflow_skill_entries(&self) -> Vec<WorkflowSkillEntry> {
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
        match SkillRegistry::discover(&self.base_dir) {
            Ok(registry) => {
                entries.extend(registry.names().map(|name| WorkflowSkillEntry {
                    label: name.to_owned(),
                    choice: WorkflowSkillChoice::Skill(name.to_owned()),
                }));
            }
            Err(_error) => {}
        }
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
        let mut bypass_steps = Vec::new();
        if let Some(steps) = self.workflow_overrides.get(workflow_id) {
            for (step_id, override_config) in steps {
                if override_config.has_harness_override() {
                    harness_overrides.push((
                        step_id.clone(),
                        StepHarnessOverride {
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
                    command_overrides
                        .push((step_id.clone(), runnable_run_check_commands(commands)));
                }
                if let Some(automation) = override_config.automation {
                    automation_overrides.push((step_id.clone(), automation));
                }
                if override_config.bypass {
                    bypass_steps.push(step_id.clone());
                }
            }
        }
        TaskOptions::with_runtime_overrides(harness_overrides, command_overrides, BTreeMap::new())
            .with_step_automation_overrides(automation_overrides)
            .with_bypass_steps(bypass_steps)
            .with_git_delivery(self.effective_workflow_git_delivery(workflow_id))
    }

    pub(super) fn workflow_options_for_metadata(&self, metadata: &TaskMetadata) -> TaskOptions {
        if let Some(options) = &metadata.runtime_options {
            return options.clone();
        }
        let options = self.workflow_options(&metadata.workflow_id);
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
        self.persist_workflow_overrides();
        true
    }

    fn persist_workflow_overrides(&mut self) {
        match save_tui_workflow_overrides_config(&self.state_dir, &self.workflow_overrides) {
            Ok(()) => self.config_warning = None,
            Err(error) => self.config_warning = Some(format!("TUI config save failed: {error:#}")),
        }
    }

    pub(super) fn set_run_check_command_for_step(
        &mut self,
        workflow_id: &str,
        step_id: &str,
        command_index: usize,
        command: Vec<String>,
    ) -> bool {
        self.update_run_check_commands_for_step(workflow_id, step_id, |commands| {
            let is_synthetic_blank_row = commands.is_empty() && command_index == 0;
            if let Some(existing) = commands.get_mut(command_index) {
                *existing = command;
                true
            } else if is_synthetic_blank_row && !run_check_command_is_blank(&command) {
                commands.push(command);
                true
            } else {
                false
            }
        })
    }

    pub(super) fn add_run_check_command_for_step(
        &mut self,
        workflow_id: &str,
        step_id: &str,
        command: Vec<String>,
    ) -> bool {
        self.update_run_check_commands_for_step(workflow_id, step_id, |commands| {
            commands.push(command);
            true
        })
    }

    pub(super) fn remove_run_check_command_for_step(
        &mut self,
        workflow_id: &str,
        step_id: &str,
        command_index: usize,
    ) -> bool {
        self.update_run_check_commands_for_step(workflow_id, step_id, |commands| {
            if command_index < commands.len() {
                commands.remove(command_index);
                true
            } else {
                false
            }
        })
    }

    fn update_run_check_commands_for_step(
        &mut self,
        workflow_id: &str,
        step_id: &str,
        update: impl FnOnce(&mut Vec<Vec<String>>) -> bool,
    ) -> bool {
        if !self.ensure_workspace_owner("update run-check commands") {
            return false;
        }
        let Ok(graph) = self.workflow_graph_for_id(workflow_id) else {
            return false;
        };
        let Some(step) = graph.step(step_id) else {
            return false;
        };
        let mut commands = self.effective_run_check_commands(workflow_id, step);
        if update(&mut commands) {
            return self.update_workflow_node_override(workflow_id, step_id, |override_config| {
                override_config.commands = Some(commands);
            });
        }
        true
    }

    pub(super) fn effective_run_check_commands(
        &self,
        workflow_id: &str,
        step: &Step,
    ) -> Vec<Vec<String>> {
        self.workflow_node_override(workflow_id, &step.id)
            .and_then(|override_config| override_config.commands.clone())
            .or_else(|| match &step.kind {
                StepKind::Tool {
                    tool: ToolSpec::RunChecks { commands },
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
        let profile = self.effective_workflow_step_profile(workflow_id, step);
        let mut entries = model_picker_entries(&self.model_catalog, profile.harness);
        if profile.harness.real_kind() == HarnessKind::Antigravity
            && let Some(saved) = profile.model
        {
            super::composer::push_composer_picker_entry(&mut entries, saved);
        }
        entries
    }

    pub(super) fn workflow_effort_entries_for_step(
        &self,
        workflow_id: &str,
        step: &Step,
    ) -> Vec<PickerEntry> {
        let profile = self.effective_workflow_step_profile(workflow_id, step);
        effort_picker_entries(
            &self.model_catalog,
            profile.harness,
            profile.model.as_deref(),
            profile.effort.as_deref(),
        )
    }
}

fn step_harness_profile_role(step: &Step) -> Option<HarnessRole> {
    step.harness_profile_role.or(step.harness_role)
}

fn preferred_effort_for_step_harness(step: &Step, harness: HarnessKind) -> &'static str {
    step_harness_profile_role(step)
        .map(|role| default_effort_for_harness_role(harness, role))
        .unwrap_or(DEFAULT_REASONING_EFFORT)
}

fn fallback_profile_for_step(step: &Step) -> HarnessProfile {
    step_harness_profile_role(step)
        .map(default_profile_for_role)
        .unwrap_or(HarnessProfile {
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
    pub(super) source: String,
    pub(super) direction: WorkflowGraphDirection,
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
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ComposerWorkflowNodeVisual {
    pub(super) step_id: String,
    pub(super) title: String,
    pub(super) detail: String,
    pub(super) marker_text: String,
    pub(super) marker_start: usize,
    pub(super) marker_width: usize,
    pub(super) detail_segments: Vec<ComposerWorkflowDetailSegment>,
    pub(super) checked: bool,
    automation: StepAutomationMode,
    pub(super) connector_label: String,
    style: WorkflowNodeStyle,
}

impl ComposerWorkflowNodeVisual {
    fn workflow_visual(&self) -> WorkflowNodeVisual {
        WorkflowNodeVisual {
            label: format!("{}\n{}", self.title, self.detail),
            automation: self.automation,
            connector_label: Some(self.connector_label.clone()),
            style: self.style,
        }
    }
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum WorkflowGraphDirection {
    LeftToRight,
    TopDown,
}

impl WorkflowGraphDirection {
    fn mermaid_id(self) -> &'static str {
        match self {
            Self::LeftToRight => "LR",
            Self::TopDown => "TD",
        }
    }

    fn mermaid_direction(self) -> mermaid_text::Direction {
        match self {
            Self::LeftToRight => mermaid_text::Direction::LeftToRight,
            Self::TopDown => mermaid_text::Direction::TopToBottom,
        }
    }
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

pub(super) fn compact_workflow_edges(graph: &WorkflowGraph) -> Vec<WorkflowGraphEdge> {
    let index_by_id = graph
        .steps()
        .iter()
        .enumerate()
        .map(|(index, step)| (step.id.as_str(), index))
        .collect::<BTreeMap<_, _>>();
    let mut direct = Vec::new();
    let mut adjacency = vec![Vec::new(); graph.steps().len()];
    for (child_index, step) in graph.steps().iter().enumerate() {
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

#[cfg(test)]
pub(super) fn workflow_graph_layout(graph: &WorkflowGraph) -> WorkflowGraphLayout {
    let visuals = graph
        .steps()
        .iter()
        .enumerate()
        .map(|(index, step)| {
            workflow_node_visual(
                step,
                index,
                WorkflowNodeVisualState {
                    selected: false,
                    bypassed: false,
                    overridden: false,
                    automation: step.automation,
                },
                IconMode::Unicode,
            )
        })
        .collect::<Vec<_>>();
    workflow_graph_layout_with(
        graph,
        &visuals,
        WorkflowGraphDirection::TopDown,
        ThemePalette::default(),
        IconMode::Unicode,
    )
}

pub(super) fn workflow_graph_layout_with(
    graph: &WorkflowGraph,
    visuals: &[WorkflowNodeVisual],
    direction: WorkflowGraphDirection,
    palette: ThemePalette,
    icon_mode: IconMode,
) -> WorkflowGraphLayout {
    let diagram = WorkflowMermaidDiagram::new(graph, visuals, direction, palette, icon_mode);
    let config = workflow_mermaid_layout_config();
    let mut positions = mermaid_text::layout::sugiyama_layout(&diagram.graph, &config).positions;
    center_single_lane_top_down_workflow_graph(&diagram.graph, direction, &mut positions);
    let subgraph_bounds = mermaid_text::layout::compute_subgraph_bounds(&diagram.graph, &positions);
    let plain = mermaid_text::render::render(&diagram.graph, &positions, &subgraph_bounds);
    let colored = mermaid_text::render::render_color(&diagram.graph, &positions, &subgraph_bounds);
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
        .graph
        .nodes
        .iter()
        .filter_map(|node| positions.get(&node.id).map(|(_, y)| *y))
        .min()
        .unwrap_or(0);
    let nodes = diagram
        .graph
        .nodes
        .iter()
        .enumerate()
        .filter_map(|(step_index, node)| {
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
    let source = diagram.source();
    WorkflowGraphLayout {
        nodes,
        edges: diagram.edges,
        lines,
        source,
        direction: diagram.direction,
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

struct WorkflowMermaidDiagram {
    graph: mermaid_text::Graph,
    edges: Vec<WorkflowGraphEdge>,
    node_classes: Vec<WorkflowMermaidNodeClass>,
    class_definitions: Vec<WorkflowMermaidClassDefinition>,
    direction: WorkflowGraphDirection,
}

struct WorkflowMermaidNodeClass {
    node_id: String,
    style: WorkflowNodeStyle,
}

struct WorkflowMermaidClassDefinition {
    style: WorkflowNodeStyle,
    node_style: mermaid_text::types::NodeStyle,
}

impl WorkflowMermaidDiagram {
    fn new(
        graph: &WorkflowGraph,
        visuals: &[WorkflowNodeVisual],
        direction: WorkflowGraphDirection,
        palette: ThemePalette,
        icon_mode: IconMode,
    ) -> Self {
        let edges = compact_workflow_edges(graph);
        let mut mermaid_graph = mermaid_text::Graph::new(direction.mermaid_direction());
        let mut node_classes = Vec::new();
        let mut class_styles = WorkflowNodeStyle::ALL.to_vec();
        for (index, visual) in visuals.iter().enumerate().take(graph.steps().len()) {
            let node_id = workflow_mermaid_node_id(index);
            mermaid_graph.nodes.push(mermaid_text::Node::new(
                node_id.clone(),
                visual.label.clone(),
                mermaid_text::NodeShape::Rectangle,
            ));
            mermaid_graph.node_styles.insert(
                node_id.clone(),
                workflow_mermaid_node_style(visual.style, palette),
            );
            node_classes.push(WorkflowMermaidNodeClass {
                node_id,
                style: visual.style,
            });
            if !class_styles.contains(&visual.style) {
                class_styles.push(visual.style);
            }
        }
        for edge in &edges {
            mermaid_graph.edges.push(mermaid_text::Edge::new(
                workflow_mermaid_node_id(edge.from),
                workflow_mermaid_node_id(edge.to),
                workflow_connector_automation_label(visuals, edge.from, icon_mode),
            ));
        }
        let class_definitions = class_styles
            .into_iter()
            .map(|style| {
                let node_style = workflow_mermaid_node_style(style, palette);
                mermaid_graph
                    .class_defs
                    .insert(style.class_name().to_owned(), node_style);
                WorkflowMermaidClassDefinition { style, node_style }
            })
            .collect();
        Self {
            graph: mermaid_graph,
            edges,
            node_classes,
            class_definitions,
            direction,
        }
    }

    fn source(&self) -> String {
        let mut source = format!("flowchart {}\n", self.direction.mermaid_id());
        for node in &self.graph.nodes {
            source.push_str(&format!(
                "  {}[\"{}\"]\n",
                node.id,
                mermaid_label_escape(&node.label)
            ));
        }
        for edge in &self.graph.edges {
            if let Some(label) = &edge.label {
                source.push_str(&format!(
                    "  {} -->|{}| {}\n",
                    edge.from,
                    mermaid_label_escape(label),
                    edge.to
                ));
            } else {
                source.push_str(&format!("  {} --> {}\n", edge.from, edge.to));
            }
        }
        for definition in &self.class_definitions {
            source.push_str(&workflow_mermaid_class_def(definition));
        }
        for assignment in &self.node_classes {
            source.push_str(&format!(
                "  class {} {}\n",
                assignment.node_id,
                assignment.style.class_name()
            ));
        }
        source
    }
}

fn workflow_mermaid_layout_config() -> mermaid_text::layout::LayoutConfig {
    mermaid_text::layout::LayoutConfig::with_gaps(4, 1)
}

fn center_single_lane_top_down_workflow_graph(
    graph: &mermaid_text::Graph,
    direction: WorkflowGraphDirection,
    positions: &mut std::collections::HashMap<String, (usize, usize)>,
) {
    if direction != WorkflowGraphDirection::TopDown {
        return;
    }

    let mut layer_counts = BTreeMap::new();
    let mut node_geometry = Vec::with_capacity(graph.nodes.len());
    for node in &graph.nodes {
        let Some(&(x, y)) = positions.get(&node.id) else {
            return;
        };
        *layer_counts.entry(y).or_insert(0usize) += 1;
        let width = workflow_mermaid_node_width(node);
        node_geometry.push((node.id.clone(), width, x + width / 2));
    }
    if layer_counts.values().any(|count| *count != 1) {
        return;
    }

    let Some(common_center) = node_geometry.iter().map(|(_, _, center)| *center).max() else {
        return;
    };
    for (node_id, width, _) in node_geometry {
        if let Some(position) = positions.get_mut(&node_id) {
            position.0 = common_center.saturating_sub(width / 2);
        }
    }
}

fn workflow_mermaid_class_def(definition: &WorkflowMermaidClassDefinition) -> String {
    let node_style = definition.node_style;
    let mut properties = Vec::new();
    if let Some(fill) = node_style.fill {
        properties.push(format!("fill:{}", mermaid_rgb_hex(fill)));
    }
    if let Some(stroke) = node_style.stroke {
        properties.push(format!("stroke:{}", mermaid_rgb_hex(stroke)));
    }
    if let Some(color) = node_style.color {
        properties.push(format!("color:{}", mermaid_rgb_hex(color)));
    }
    format!(
        "  classDef {} {}\n",
        definition.style.class_name(),
        properties.join(",")
    )
}

fn workflow_mermaid_node_id(index: usize) -> String {
    format!("S{index}")
}

fn workflow_connector_automation_label(
    visuals: &[WorkflowNodeVisual],
    from_index: usize,
    icon_mode: IconMode,
) -> Option<String> {
    visuals.get(from_index).map(|visual| {
        visual.connector_label.clone().unwrap_or_else(|| {
            workflow_connector_automation_icon(visual.automation, icon_mode).to_owned()
        })
    })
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

pub(super) fn composer_workflow_marker_slot_x(
    node_layout: &WorkflowGraphNodeLayout,
    node: &ComposerWorkflowNodeVisual,
) -> usize {
    workflow_graph_node_label_x(node_layout, display_width(&node.title))
        .saturating_add(node.marker_start)
}

pub(super) fn composer_workflow_checkbox_style(checked: bool, palette: ThemePalette) -> Style {
    let color = if checked {
        palette.success
    } else {
        palette.accent
    };
    Style::default().fg(color)
}

fn mermaid_label_escape(label: &str) -> String {
    label.replace('\\', "\\\\").replace('"', "'")
}

fn workflow_mermaid_node_width(node: &mermaid_text::Node) -> usize {
    node.label_width() + 4
}

fn workflow_mermaid_node_height(node: &mermaid_text::Node) -> usize {
    3 + node.label_line_count().saturating_sub(1)
}

#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct WorkflowNodeVisualState {
    pub(super) selected: bool,
    pub(super) bypassed: bool,
    pub(super) overridden: bool,
    pub(super) automation: StepAutomationMode,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct WorkflowNodeVisual {
    pub(super) label: String,
    automation: StepAutomationMode,
    connector_label: Option<String>,
    style: WorkflowNodeStyle,
}

#[cfg(test)]
pub(super) const WORKFLOW_NODE_ROW_MAX_WIDTH: usize = 34;
pub(super) const COMPOSER_WORKFLOW_NODE_ROW_MAX_WIDTH: usize = 44;
const COMPOSER_WORKFLOW_CHECKBOX_GAP_WIDTH: usize = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WorkflowNodeStyle {
    ReadOnly,
    Mutating,
    Bypassed,
    Overridden,
    Selected,
    ComposerSkipped,
}

impl WorkflowNodeStyle {
    const ALL: [Self; 5] = [
        Self::ReadOnly,
        Self::Mutating,
        Self::Bypassed,
        Self::Overridden,
        Self::Selected,
    ];

    fn class_name(self) -> &'static str {
        match self {
            Self::ReadOnly => "readonly",
            Self::Mutating => "mutating",
            Self::Bypassed => "bypassed",
            Self::Overridden => "overridden",
            Self::Selected => "selected",
            Self::ComposerSkipped => "composerSkipped",
        }
    }
}

#[cfg(test)]
pub(super) fn workflow_node_visual(
    step: &Step,
    _index: usize,
    state: WorkflowNodeVisualState,
    icon_mode: IconMode,
) -> WorkflowNodeVisual {
    workflow_node_visual_with_profile(step, state, icon_mode, None)
}

#[cfg(test)]
fn workflow_node_visual_with_profile(
    step: &Step,
    state: WorkflowNodeVisualState,
    icon_mode: IconMode,
    profile: Option<&HarnessProfile>,
) -> WorkflowNodeVisual {
    let style = if state.selected {
        WorkflowNodeStyle::Selected
    } else if state.bypassed {
        WorkflowNodeStyle::Bypassed
    } else if state.overridden {
        WorkflowNodeStyle::Overridden
    } else if step.mode == StepMode::Mutating {
        WorkflowNodeStyle::Mutating
    } else {
        WorkflowNodeStyle::ReadOnly
    };
    let status_row = workflow_node_badges(step, state, icon_mode).join(" ");
    let detail_row = workflow_node_detail_row(step, profile);
    let title_row = step.id.to_ascii_uppercase();
    let rows = [title_row.as_str(), status_row.as_str(), detail_row.as_str()];
    WorkflowNodeVisual {
        label: rows
            .into_iter()
            .map(|row| truncate_display_width_ascii(row, WORKFLOW_NODE_ROW_MAX_WIDTH))
            .collect::<Vec<_>>()
            .join("\n"),
        automation: state.automation,
        connector_label: None,
        style,
    }
}

fn composer_workflow_node_visual(
    step: &Step,
    bypassed: bool,
    automation: StepAutomationMode,
    icon_mode: IconMode,
    profile: Option<&HarnessProfile>,
    density: ComposerWorkflowLabelDensity,
) -> ComposerWorkflowNodeVisual {
    let checked = !bypassed;
    let marker_text = composer_workflow_marker_text(icon_mode, checked);
    let marker_width = display_width(marker_text).max(1);
    let (detail, detail_segments) = composer_workflow_detail_row(step, profile, density);
    let (title, marker_start) =
        composer_workflow_title_row(&step.id, marker_width, display_width(&detail));
    let style = if bypassed {
        WorkflowNodeStyle::ComposerSkipped
    } else if step.mode == StepMode::Mutating {
        WorkflowNodeStyle::Mutating
    } else {
        WorkflowNodeStyle::ReadOnly
    };

    ComposerWorkflowNodeVisual {
        step_id: step.id.clone(),
        title,
        detail,
        marker_text: marker_text.to_owned(),
        marker_start,
        marker_width,
        detail_segments,
        checked,
        automation,
        connector_label: workflow_connector_automation_icon(automation, icon_mode).to_owned(),
        style,
    }
}

fn composer_workflow_marker_text(icon_mode: IconMode, checked: bool) -> &'static str {
    match (icon_mode, checked) {
        (IconMode::Ascii, true) => "[x]",
        (IconMode::Ascii, false) => "[ ]",
        (IconMode::Unicode, true) => "✓",
        (IconMode::Unicode, false) => "·",
        (IconMode::Nerd, true) => "",
        (IconMode::Nerd, false) => "",
    }
}

fn composer_workflow_title_row(
    step_id: &str,
    marker_width: usize,
    detail_width: usize,
) -> (String, usize) {
    let title_max_width = COMPOSER_WORKFLOW_NODE_ROW_MAX_WIDTH
        .saturating_sub(marker_width + COMPOSER_WORKFLOW_CHECKBOX_GAP_WIDTH);
    let title_label = step_id.to_ascii_uppercase();
    let title_text = truncate_display_width_ascii(&title_label, title_max_width);
    let title_text_width = display_width(&title_text);
    let required_width = marker_width + COMPOSER_WORKFLOW_CHECKBOX_GAP_WIDTH + title_text_width;
    let row_width = detail_width
        .max(required_width)
        .min(COMPOSER_WORKFLOW_NODE_ROW_MAX_WIDTH);
    let title_start = row_width
        .saturating_sub(title_text_width)
        .saturating_div(2)
        .max(marker_width + COMPOSER_WORKFLOW_CHECKBOX_GAP_WIDTH);

    let mut title = " ".repeat(marker_width);
    title.push_str(&" ".repeat(title_start.saturating_sub(marker_width)));
    title.push_str(&title_text);
    title.push_str(&" ".repeat(row_width.saturating_sub(display_width(&title))));
    (title, 0)
}

fn composer_workflow_detail_row(
    step: &Step,
    profile: Option<&HarnessProfile>,
    density: ComposerWorkflowLabelDensity,
) -> (String, Vec<ComposerWorkflowDetailSegment>) {
    match &step.kind {
        StepKind::Harness => composer_workflow_harness_detail_row(step, profile, density),
        StepKind::Tool {
            tool: ToolSpec::Git { .. },
        } if composer_workflow_step_has_profile(step) => {
            composer_workflow_harness_detail_row(step, profile, density)
        }
        StepKind::Tool { tool } => (
            truncate_display_width_ascii(
                &tool.id().replace('_', " "),
                COMPOSER_WORKFLOW_NODE_ROW_MAX_WIDTH,
            ),
            Vec::new(),
        ),
        StepKind::AskUser { .. } => ("ask user".to_owned(), Vec::new()),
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

fn composer_workflow_harness_detail_row(
    step: &Step,
    profile: Option<&HarnessProfile>,
    density: ComposerWorkflowLabelDensity,
) -> (String, Vec<ComposerWorkflowDetailSegment>) {
    let profile = workflow_step_display_profile(step, profile);
    let default = if profile.harness.real_kind() == HarnessKind::Antigravity {
        "Auto"
    } else {
        ""
    };
    let all_parts = [
        (
            ComposerWorkflowDetailField::Harness,
            composer_workflow_harness_label(profile.harness).to_owned(),
        ),
        (
            ComposerWorkflowDetailField::Model,
            profile.model.as_deref().unwrap_or(default).to_owned(),
        ),
        (
            ComposerWorkflowDetailField::Effort,
            profile.effort.as_deref().unwrap_or(default).to_owned(),
        ),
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
    (detail, segments)
}

fn composer_workflow_harness_label(harness: HarnessKind) -> &'static str {
    match harness {
        HarnessKind::Antigravity => "AGY",
        _ => harness.display_name(),
    }
}

#[cfg(test)]
fn workflow_node_detail_row(step: &Step, profile: Option<&HarnessProfile>) -> String {
    match &step.kind {
        StepKind::Harness => {
            let profile = workflow_step_display_profile(step, profile);
            format!(
                "{} / {} / {}",
                profile.harness.display_name(),
                profile.model.as_deref().unwrap_or(""),
                profile.effort.as_deref().unwrap_or("")
            )
        }
        StepKind::Tool { .. } | StepKind::AskUser { .. } => step.description.clone(),
    }
}

#[cfg(test)]
fn workflow_node_badges(
    step: &Step,
    state: WorkflowNodeVisualState,
    icon_mode: IconMode,
) -> Vec<&'static str> {
    let mut badges = vec![
        workflow_step_kind_badge(step, icon_mode),
        workflow_step_automation_badge(state.automation, icon_mode),
        workflow_step_mode_icon(step.mode, icon_mode),
    ];
    if state.bypassed {
        badges.push(workflow_bypass_badge());
    }
    if state.overridden {
        badges.push(workflow_override_badge(icon_mode));
    }
    badges
}

#[cfg(test)]
fn workflow_step_kind_badge(step: &Step, icon_mode: IconMode) -> &'static str {
    match &step.kind {
        StepKind::Harness => "H",
        StepKind::AskUser { .. } => "?",
        StepKind::Tool { .. } if icon_mode == IconMode::Ascii => "T",
        StepKind::Tool { .. } => "⚙",
    }
}

#[cfg(test)]
fn workflow_step_automation_badge(mode: StepAutomationMode, icon_mode: IconMode) -> &'static str {
    match mode {
        StepAutomationMode::Automatic => "auto",
        StepAutomationMode::Manual if icon_mode == IconMode::Ascii => "man",
        StepAutomationMode::Manual => "manual",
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

#[cfg(test)]
fn workflow_bypass_badge() -> &'static str {
    "skip"
}

#[cfg(test)]
fn workflow_override_badge(icon_mode: IconMode) -> &'static str {
    match icon_mode {
        IconMode::Ascii => "*",
        IconMode::Unicode | IconMode::Nerd => "◆",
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
        WorkflowNodeStyle::Bypassed => (
            mermaid_rgb_from_color(palette.diff_delete_bg, mermaid_text::types::Rgb(88, 35, 35)),
            mermaid_rgb_from_color(palette.skipped, mermaid_text::types::Rgb(120, 120, 120)),
            mermaid_rgb_from_color(palette.muted, mermaid_text::types::Rgb(150, 150, 150)),
        ),
        WorkflowNodeStyle::Overridden => (
            mermaid_rgb_from_color(palette.diff_modify_bg, mermaid_text::types::Rgb(84, 70, 22)),
            mermaid_rgb_from_color(palette.renamed, mermaid_text::types::Rgb(200, 80, 200)),
            mermaid_rgb_from_color(palette.text, mermaid_text::types::Rgb(230, 230, 230)),
        ),
        WorkflowNodeStyle::Selected => (
            mermaid_rgb_from_color(palette.selection_bg, mermaid_text::types::Rgb(0, 180, 180)),
            mermaid_rgb_from_color(palette.accent, mermaid_text::types::Rgb(0, 180, 180)),
            mermaid_rgb_from_color(palette.selection_fg, mermaid_text::types::Rgb(0, 0, 0)),
        ),
        WorkflowNodeStyle::ComposerSkipped => (
            mermaid_text::types::Rgb(0, 0, 0),
            mermaid_rgb_from_color(palette.skipped, mermaid_text::types::Rgb(120, 120, 120)),
            mermaid_rgb_from_color(palette.skipped, mermaid_text::types::Rgb(120, 120, 120)),
        ),
    };
    mermaid_text::types::NodeStyle {
        fill: (style != WorkflowNodeStyle::ComposerSkipped).then_some(fill),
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

fn mermaid_rgb_hex(rgb: mermaid_text::types::Rgb) -> String {
    format!("#{:02x}{:02x}{:02x}", rgb.0, rgb.1, rgb.2)
}

#[cfg(test)]
pub(super) fn workflow_graph_scroll_bounds(
    layout: &WorkflowGraphLayout,
    area: Rect,
) -> (usize, usize) {
    let max_y = layout.height.saturating_sub(area.height as usize);
    let max_x = layout.width.saturating_sub(area.width as usize);
    (max_y, max_x)
}

#[cfg(test)]
pub(super) fn workflow_graph_node_at(
    layout: &WorkflowGraphLayout,
    area: Rect,
    scroll_x: usize,
    scroll_y: usize,
    column: u16,
    row: u16,
) -> Option<usize> {
    if !point_in_rect(column, row, area) {
        return None;
    }
    let graph_x = column.saturating_sub(area.x) as usize + scroll_x;
    let graph_y = row.saturating_sub(area.y) as usize + scroll_y;
    layout
        .nodes
        .iter()
        .find(|node| {
            graph_x >= node.x
                && graph_x < node.x.saturating_add(node.width)
                && graph_y >= node.y
                && graph_y < node.y.saturating_add(node.height)
        })
        .map(|node| node.step_index)
}

#[cfg(test)]
fn workflow_step_mode_icon(mode: StepMode, icon_mode: IconMode) -> &'static str {
    match (icon_mode, mode) {
        (IconMode::Ascii, StepMode::ReadOnly) => "R",
        (IconMode::Ascii, StepMode::Mutating) => "M",
        (IconMode::Unicode | IconMode::Nerd, StepMode::ReadOnly) => "○",
        (IconMode::Unicode | IconMode::Nerd, StepMode::Mutating) => "●",
    }
}

pub(super) fn command_line(command: &[String]) -> String {
    shell_words::join(command.iter().map(String::as_str))
}

pub(super) fn run_check_command_display(command: &[String]) -> String {
    if run_check_command_is_blank(command) {
        "(blank)".to_owned()
    } else {
        command_line(command)
    }
}

fn runnable_run_check_commands(commands: &[Vec<String>]) -> Vec<Vec<String>> {
    commands
        .iter()
        .filter(|command| !run_check_command_is_blank(command))
        .cloned()
        .collect()
}

fn run_check_command_is_blank(command: &[String]) -> bool {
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
