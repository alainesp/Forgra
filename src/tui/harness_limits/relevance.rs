use super::*;
use crate::harness_adapters::PLAN_DIFFICULTY_INVOCATION as CLASSIFIER;
use crate::harness_adapters::PLAN_LABELING_INVOCATION as LABELER;
use crate::task_runner::{possible_step_profiles, selected_role};

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(in crate::tui) enum QuotaModel {
    Codex,
    Muse,
    Claude,
    Antigravity(Option<String>),
    OpenCode(Option<String>),
    Copilot,
}

impl QuotaModel {
    pub(in crate::tui) fn confirmed_usage(records: &[RequestUsageRecord]) -> Option<String> {
        records.iter().rev().find_map(|record| {
            if record.incomplete_reasons.iter().any(|reason| {
                matches!(
                    reason.as_str(),
                    "requested_model_assumed" | "observed_model_missing"
                )
            }) {
                return None;
            }
            record
                .model
                .as_ref()
                .or(record.model_id.as_ref())
                .filter(|m| !m.is_empty() && !m.eq_ignore_ascii_case("auto"))
                .cloned()
        })
    }

    pub(in crate::tui) fn confirmed_opencode_usage(
        records: &[RequestUsageRecord],
    ) -> Option<String> {
        records.iter().rev().find_map(|record| {
            if record.incomplete_reasons.iter().any(|reason| {
                matches!(
                    reason.as_str(),
                    "requested_model_assumed" | "observed_model_missing"
                )
            }) {
                return None;
            }
            // OpenCode selections are provider-qualified IDs. Prefer the
            // selection ID when the display label differs from it.
            record
                .model_id
                .as_ref()
                .or(record.model.as_ref())
                .filter(|m| !m.is_empty() && !m.eq_ignore_ascii_case("auto"))
                .cloned()
        })
    }

    fn active_opencode_model(model: Option<String>) -> Option<String> {
        model
            .map(|model| model.trim().to_owned())
            .filter(|model| !model.is_empty() && !model.eq_ignore_ascii_case("auto"))
    }

    pub(in crate::tui) fn provider(&self) -> HarnessKind {
        match self {
            Self::Codex => HarnessKind::Codex,
            Self::Muse => HarnessKind::Muse,
            Self::Claude => HarnessKind::Claude,
            Self::Antigravity(_) => HarnessKind::Antigravity,
            Self::OpenCode(_) => HarnessKind::OpenCode,
            Self::Copilot => HarnessKind::Copilot,
        }
    }

    pub(in crate::tui) fn new(harness: HarnessKind, model: Option<String>) -> Option<Self> {
        match harness.real_kind() {
            HarnessKind::Copilot => Some(Self::Copilot),
            HarnessKind::Muse => Some(Self::Muse),
            HarnessKind::Claude => Some(Self::Claude),
            HarnessKind::Codex => Some(Self::Codex),
            HarnessKind::Antigravity => Some(Self::Antigravity(model)),
            HarnessKind::OpenCode => Some(Self::OpenCode(Self::active_opencode_model(model))),
            HarnessKind::FakeCodex
            | HarnessKind::FakeAntigravity
            | HarnessKind::FakeOpenCode
            | HarnessKind::FakeCopilot
            | HarnessKind::FakeMuse => {
                unreachable!("real_kind normalizes fake harness variants")
            }
        }
    }

    fn with_model(&self, model: String) -> Self {
        match self {
            Self::Codex => Self::Codex,
            Self::Muse => Self::Muse,
            Self::Claude => Self::Claude,
            Self::Antigravity(_) => Self::Antigravity(Some(model)),
            Self::OpenCode(_) => Self::OpenCode(Self::active_opencode_model(Some(model))),
            Self::Copilot => Self::Copilot,
        }
    }
}

#[derive(Debug, Clone)]
pub(in crate::tui) struct StepQuota {
    step: String,
    role: Option<HarnessRole>,
    provider: HarnessKind,
    model: QuotaModel,
    automatic: bool,
}

impl StepQuota {
    // Cache every candidate at launch. A new Plan rating can narrow the list
    // without reading target settings again on the UI thread.
    fn relevant(&self, metadata: &TaskMetadata) -> bool {
        if self.step == CLASSIFIER {
            return metadata.step("plan").is_some_and(|p| {
                !matches!(
                    p.status,
                    crate::artifacts::StepStatus::Completed | crate::artifacts::StepStatus::Skipped
                )
            }) && crate::task_runner::saved_plan(metadata).is_none_or(|e| {
                matches!(
                    e.difficulty,
                    None | Some(crate::artifacts::PlanClassification::Pending)
                )
            });
        }
        if self.step == LABELER {
            return metadata.step("plan").is_some_and(|p| {
                !matches!(
                    p.status,
                    crate::artifacts::StepStatus::Completed | crate::artifacts::StepStatus::Skipped
                )
            }) && crate::task_runner::saved_plan(metadata).is_none_or(|e| {
                matches!(
                    e.labeling,
                    None | Some(crate::artifacts::PlanLabeling::Pending)
                )
            });
        }
        if self.step == "plan" && crate::task_runner::saved_plan(metadata).is_some() {
            return false;
        }
        // Conditional steps exist only once the task materializes them.
        if matches!(self.step.as_str(), "refactor" | "replan")
            && metadata.step(&self.step).is_none()
        {
            return false;
        }
        // A skipped step never contributes, even before Plan completes.
        if metadata
            .step(&self.step)
            .is_some_and(|step| step.status == crate::artifacts::StepStatus::Skipped)
        {
            return false;
        }
        if metadata
            .step("plan")
            .is_none_or(|plan| plan.status != crate::artifacts::StepStatus::Completed)
        {
            return true;
        }
        let Some(step) = metadata
            .graph
            .as_ref()
            .and_then(|graph| graph.step(&self.step))
        else {
            return true;
        };
        !self.automatic || self.role == selected_role(step, &TaskOptions::default(), metadata)
    }
}

#[derive(Default)]
pub(in crate::tui) struct LimitRelevance {
    pub(in crate::tui) codex: bool,
    pub(in crate::tui) claude: bool,
    pub(in crate::tui) muse: bool,
    pub(in crate::tui) copilot: bool,
    pub(in crate::tui) codex_read_due: bool,
    pub(in crate::tui) opencode: bool,
    pub(in crate::tui) opencode_models: Vec<String>,
    /// Providers in live demand (composer, executing tasks, active chats),
    /// independent of any model-specific quota state. Copilot is included
    /// here even though it has no quota model.
    pub(in crate::tui) providers: BTreeSet<HarnessKind>,
    composer_graph: Option<ComposerGraph>,
    running: BTreeMap<Uuid, Vec<StepQuota>>,
}

impl LimitRelevance {
    pub(in crate::tui) fn provider_relevant(&self, harness: HarnessKind) -> bool {
        self.providers.contains(&harness.real_kind())
    }
}

struct ComposerGraph {
    workflow: String,
    target: String,
    graph: Option<WorkflowGraph>,
}

fn workflow_models(
    metadata: &TaskMetadata,
    graph: &WorkflowGraph,
    options: &TaskOptions,
    config: &crate::harness_config::ForgraConfig,
    catalog: &HarnessCatalog,
    has_configured_labels: bool,
) -> Vec<StepQuota> {
    let work =
        crate::task_runner::expected_plan_work(metadata, graph, options, has_configured_labels);
    graph
        .steps()
        .iter()
        .filter(|step| composer_workflow_step_has_profile(step))
        .filter(|step| {
            metadata
                .step(&step.id)
                .is_none_or(|s| s.status != crate::artifacts::StepStatus::Skipped)
                && (!matches!(step.id.as_str(), "refactor" | "replan")
                    || metadata.step(&step.id).is_some())
                && !crate::task_options::builtin_review_step_disabled(
                    &metadata.workflow_id,
                    &step.id,
                    options.review_minimum,
                )
        })
        .flat_map(|step| {
            possible_step_profiles(Some(metadata), step, options, config, catalog)
                .into_iter()
                .filter_map(move |(role, profile)| {
                    let profile = profile.for_display(catalog);
                    QuotaModel::new(profile.harness, profile.model).map(|model| StepQuota {
                        step: step.id.clone(),
                        role,
                        provider: profile.harness.real_kind(),
                        model,
                        automatic: crate::task_runner::automatic_roles(step, options).is_some(),
                    })
                })
        })
        .chain(
            work.labeling
                .then(|| {
                    let role = HarnessRole::Labeling;
                    let profile =
                        crate::harness_config::effective_profile_for_role(config, catalog, role)
                            .for_display(catalog);
                    QuotaModel::new(profile.harness, profile.model).map(|model| StepQuota {
                        step: LABELER.into(),
                        role: Some(role),
                        provider: profile.harness.real_kind(),
                        model,
                        automatic: false,
                    })
                })
                .into_iter()
                .flatten(),
        )
        .chain(
            work.classification
                .then(|| {
                    let role = HarnessRole::Classification;
                    let profile =
                        crate::harness_config::effective_profile_for_role(config, catalog, role)
                            .for_display(catalog);
                    QuotaModel::new(profile.harness, profile.model).map(|model| StepQuota {
                        step: CLASSIFIER.into(),
                        role: Some(role),
                        provider: profile.harness.real_kind(),
                        model,
                        automatic: false,
                    })
                })
                .into_iter()
                .flatten(),
        )
        .collect()
}

fn pending_step_candidate(metadata: &TaskMetadata, id: &str) -> bool {
    id == CLASSIFIER
        || id == LABELER
        || metadata
            .step(id)
            .is_some_and(|step| step.status == crate::artifacts::StepStatus::Pending)
}

// A live invocation keeps its launch preview until an audit replaces it. Only
// forthcoming steps should follow changes to the diagram, target or catalog.
fn merge_pending_run_models(
    mut models: Vec<StepQuota>,
    metadata: &TaskMetadata,
    graph: &WorkflowGraph,
    options: &TaskOptions,
    config: &crate::harness_config::ForgraConfig,
    catalog: &HarnessCatalog,
    has_configured_labels: bool,
) -> Vec<StepQuota> {
    models.retain(|candidate| {
        !pending_step_candidate(metadata, &candidate.step)
            && (!matches!(candidate.step.as_str(), "refactor" | "replan")
                || metadata.step(&candidate.step).is_some())
    });
    models.extend(
        workflow_models(
            metadata,
            graph,
            options,
            config,
            catalog,
            has_configured_labels,
        )
        .into_iter()
        .filter(|candidate| pending_step_candidate(metadata, &candidate.step)),
    );
    models
}

fn target_run_models(
    base: &Utf8Path,
    metadata: &TaskMetadata,
    previous: Option<&[StepQuota]>,
) -> Option<Vec<StepQuota>> {
    let graph = metadata.graph.as_ref()?;
    // A live invocation keeps its launch preview until an audit replaces it.
    // Only forthcoming steps should follow changes to the diagram or target.
    let prospective = crate::task_runner::prospective_models(base, metadata).ok()?;
    let models = previous.map_or_else(
        || {
            workflow_models(
                metadata,
                graph,
                &crate::task_options::restore_task_options(metadata),
                &prospective.config,
                &prospective.catalog,
                prospective.has_label_definitions,
            )
        },
        <[StepQuota]>::to_vec,
    );
    Some(merge_pending_run_models(
        models,
        metadata,
        graph,
        &prospective.options,
        &prospective.config,
        &prospective.catalog,
        prospective.has_label_definitions,
    ))
}

impl RecentTaskCache {
    pub(in crate::tui) fn refresh_target_quota_models(
        &mut self,
        base: &Utf8Path,
        tasks: &[RecentTask],
    ) {
        let mut previous = std::mem::take(&mut self.target_quota_models);
        for task in tasks {
            let metadata = &task.metadata;
            if metadata.status == TaskStatus::Running
                && let Some(models) = target_run_models(
                    base,
                    metadata,
                    previous.get(&metadata.id).map(Vec::as_slice),
                )
                .or_else(|| previous.remove(&metadata.id))
            {
                self.target_quota_models.insert(metadata.id, models);
            }
        }
    }
}

impl TuiApp {
    fn composer_quota_models(&mut self) -> Vec<QuotaModel> {
        if self.composer.mode == ComposerMode::Interactive {
            match self.composer.interactive_harness {
                InteractiveHarness::Claude => return vec![QuotaModel::Claude],
                InteractiveHarness::Copilot => return vec![QuotaModel::Copilot],
                InteractiveHarness::Muse => return vec![QuotaModel::Muse],
                InteractiveHarness::Codex => return vec![QuotaModel::Codex],
                InteractiveHarness::OpenCode => {
                    let target = self.effective_composer_target_config(
                        InteractiveHarness::OpenCode,
                        self.composer.interactive_preset,
                    );
                    return vec![
                        QuotaModel::new(HarnessKind::OpenCode, target.model)
                            .unwrap_or(QuotaModel::OpenCode(None)),
                    ];
                }
                InteractiveHarness::Antigravity => {}
            }
            // The turn below owns the active model, including usage-only changes.
            // The selected chat still counts at provider level while its model
            // is unresolved.
            if let Some(tab) = self.focused_acp_session()
                && tab.active_turn_generation.is_some()
                && tab.acp_edits.model.is_none()
            {
                return vec![QuotaModel::Antigravity(None)];
            }
            if let Some(tab) = self.focused_acp_session()
                && let Some(settings) = &tab.acp_settings
            {
                return vec![QuotaModel::Antigravity(
                    settings
                        .model_label(tab.acp_edits.model.as_deref())
                        .map(str::to_owned),
                )];
            }
            let target = self.effective_composer_target_config(
                InteractiveHarness::Antigravity,
                self.composer.interactive_preset,
            );
            return vec![QuotaModel::Antigravity(target.harness_options().model)];
        }
        let id = &self.composer.workflow_id;
        if self
            .limit_relevance
            .composer_graph
            .as_ref()
            .is_none_or(|cache| cache.workflow != *id || cache.target != self.target_input)
        {
            self.limit_relevance.composer_graph = Some(ComposerGraph {
                workflow: id.clone(),
                target: self.target_input.clone(),
                graph: self.workflow_graph_for_id(id).ok(),
            });
        }
        self.limit_relevance
            .composer_graph
            .as_ref()
            .and_then(|cache| cache.graph.as_ref())
            .map(|graph| {
                let profiles = self.workflow_preview_profiles(id);
                graph
                    .steps()
                    .iter()
                    .filter(|step| composer_workflow_step_has_profile(step))
                    .filter(|step| {
                        // Conditional Replan/Refactor and disabled steps never
                        // count from the composer alone, regardless of folding
                        // or how much of the diagram is visible.
                        !matches!(step.id.as_str(), "refactor" | "replan")
                            && !profiles.disabled(id, &step.id)
                    })
                    .flat_map(|step| profiles.candidates(step))
                    .chain(profiles.classification(id, graph))
                    .chain(profiles.labeling(id, graph))
                    .filter_map(|profile| QuotaModel::new(profile.harness, profile.model))
                    .collect()
            })
            .unwrap_or_default()
    }

    pub(in crate::tui) fn capture_run_quota_models(&mut self, metadata: &TaskMetadata) {
        if let Some(graph) = &metadata.graph {
            let models = (metadata.target != self.state_dir)
                .then(|| target_run_models(&self.state_dir, metadata, None))
                .flatten()
                .unwrap_or_else(|| self.workspace_run_quota_models(metadata, graph));
            self.limit_relevance.running.insert(metadata.id, models);
        }
    }

    fn workspace_run_quota_models(
        &self,
        metadata: &TaskMetadata,
        graph: &WorkflowGraph,
    ) -> Vec<StepQuota> {
        workflow_models(
            metadata,
            graph,
            metadata
                .runtime_options
                .as_ref()
                .unwrap_or(&TaskOptions::default()),
            &self.forgra_config,
            &self.model_catalog,
            !self.label_definitions.is_empty(),
        )
    }

    fn refresh_workspace_run_quota_models(
        &self,
        metadata: &TaskMetadata,
        graph: &WorkflowGraph,
        previous: Option<&[StepQuota]>,
    ) -> Vec<StepQuota> {
        let Some(previous) = previous else {
            return self.workspace_run_quota_models(metadata, graph);
        };
        let default_options = TaskOptions::default();
        let options = metadata
            .runtime_options
            .as_ref()
            .unwrap_or(&default_options);
        merge_pending_run_models(
            previous.to_vec(),
            metadata,
            graph,
            options,
            &self.forgra_config,
            &self.model_catalog,
            !self.label_definitions.is_empty(),
        )
    }

    pub(in crate::tui) fn sync_limit_relevance(&mut self) {
        self.sync_opencode_limits_context();
        let mut models = self.composer_quota_models();
        let mut running: BTreeSet<_> = self
            .active_tasks
            .values()
            .filter(|task| task.phase == ActiveTaskPhase::Running && !task.worker_exited)
            .filter_map(|task| task.task_id)
            .collect();
        // Tasks this window tracks converge on their live worker state: a
        // stale "Running" snapshot must not resurrect a task whose worker
        // exited or that is only queued here. Snapshots for tasks tracked
        // by another window still describe their live state.
        let tracked: BTreeSet<_> = self
            .active_tasks
            .values()
            .filter_map(|task| task.task_id)
            .chain(self.pending_finishes.iter().map(|finish| finish.task_id))
            .collect();
        let mut waiting = BTreeSet::new();
        for task in &self.recent_tasks {
            let metadata = &task.metadata;
            if metadata.status == TaskStatus::Running {
                if !tracked.contains(&metadata.id) {
                    running.insert(metadata.id);
                }
            } else if metadata.status != TaskStatus::Queued {
                // A newly launched worker may still have a queued snapshot.
                // Keep launch settings during a live question, but hide all its groups.
                if running.remove(&metadata.id) && metadata.status == TaskStatus::WaitingForUser {
                    waiting.insert(metadata.id);
                }
                continue;
            }
            if running.contains(&metadata.id)
                && let Some(graph) = &metadata.graph
            {
                let groups = if let Some(cached) =
                    self.recent_task_cache.target_quota_models.get(&metadata.id)
                {
                    cached.clone()
                } else {
                    let previous = self
                        .limit_relevance
                        .running
                        .get(&metadata.id)
                        .map(Vec::as_slice);
                    self.refresh_workspace_run_quota_models(metadata, graph, previous)
                };
                self.limit_relevance.running.insert(metadata.id, groups);
            }
        }
        self.limit_relevance
            .running
            .retain(|id, _| running.contains(id) || waiting.contains(id));
        // Provider identity is captured alongside each step candidate, so a
        // running Copilot step counts even though it has no quota model.
        let mut providers = BTreeSet::new();
        for id in running {
            if let Some(assigned) = self.limit_relevance.running.get(&id) {
                let metadata = self
                    .recent_tasks
                    .iter()
                    .find(|task| task.metadata.id == id)
                    .map(|task| &task.metadata);
                for candidate in assigned {
                    if metadata.is_some_and(|meta| !candidate.relevant(meta)) {
                        continue;
                    }
                    let step = &candidate.step;
                    let preview = &candidate.model;
                    let projection = self.dashboard_task_projections.get(&id);
                    if step == CLASSIFIER
                        && projection.is_some_and(|p| p.classification_key.is_some())
                    {
                        continue;
                    }
                    if step == LABELER && projection.is_some_and(|p| p.labeling_key.is_some()) {
                        continue;
                    }
                    providers.insert(candidate.provider);
                    let live = projection
                        .and_then(|p| p.live_quota_keys.get(step))
                        .and_then(|key| self.live_acp_usage.confirmed_model(key))
                        .map(|model| preview.with_model(model));
                    let actual = projection.and_then(|p| p.step_quota_models.get(step));
                    models.push(live.unwrap_or_else(|| actual.unwrap_or(preview).clone()));
                }
            }
            if let Some(projection) = self.dashboard_task_projections.get(&id) {
                // Recorded auxiliary work (for example conflict resolution)
                // counts like a step while the task executes.
                providers.extend(
                    projection
                        .auxiliary_quotas
                        .values()
                        .map(QuotaModel::provider),
                );
                models.extend(projection.auxiliary_quotas.iter().map(|(key, model)| {
                    self.live_acp_usage
                        .confirmed_model(key)
                        .map(|name| model.with_model(name))
                        .unwrap_or_else(|| model.clone())
                }));
            }
        }
        for session in &self.interactive_sessions {
            let chat = session
                .live_tab_id
                .and_then(|id| self.tab_by_id(id))
                .and_then(|tab| match &tab.kind {
                    MainTabKind::CodexSession(chat) if chat.session_id == session.id => Some(chat),
                    _ => None,
                });
            // A started turn may still be pending its first provider event.
            let active = chat
                .filter(|tab| tab.active_turn_generation.is_some())
                .and_then(|tab| tab.active_turn_index);
            // Only a live turn counts here; the selected chat is already
            // counted by the composer path above, even while idle.
            let live_turn = |turn: &InteractiveSessionTurnRecord| {
                turn.status.is_running()
                    || (turn.status.is_pending()
                        && (Some(turn.index) == active || session.status.is_running()))
            };
            if !session.turns.iter().any(live_turn) {
                continue;
            }
            if session.harness == InteractiveHarness::Claude {
                models.push(QuotaModel::Claude);
                continue;
            }
            if session.harness == InteractiveHarness::Muse {
                models.push(QuotaModel::Muse);
                continue;
            }
            if session.harness == InteractiveHarness::Copilot {
                models.push(QuotaModel::Copilot);
                continue;
            }
            if session.harness == InteractiveHarness::OpenCode {
                let mut pushed = false;
                for (index, turn) in session
                    .turns
                    .iter()
                    .enumerate()
                    .filter(|(_, turn)| live_turn(turn))
                {
                    let chat_model = chat.filter(|_| Some(turn.index) == active).and_then(|tab| {
                        tab.acp_edits.model.clone().or_else(|| {
                            tab.acp_settings
                                .as_ref()
                                .and_then(|session| session.current_model_selection().0)
                        })
                    });
                    let model = QuotaModel::confirmed_opencode_usage(&turn.request_usage)
                        .or(chat_model)
                        .or_else(|| turn.requested_model.clone())
                        .or_else(|| {
                            session.turns[..index]
                                .iter()
                                .rev()
                                .filter(|prior| {
                                    prior.status == InteractiveSessionTurnStatus::Completed
                                })
                                .find_map(|prior| prior.requested_model.clone())
                        });
                    models.push(
                        QuotaModel::new(HarnessKind::OpenCode, model)
                            .unwrap_or(QuotaModel::OpenCode(None)),
                    );
                    pushed = true;
                }
                if !pushed {
                    models.push(QuotaModel::OpenCode(None));
                }
                continue;
            }
            for (index, turn) in session
                .turns
                .iter()
                .enumerate()
                .filter(|(_, turn)| live_turn(turn))
            {
                if session.harness == InteractiveHarness::Codex {
                    models.push(QuotaModel::Codex);
                    break;
                }
                if let Some(model) = QuotaModel::confirmed_usage(&turn.request_usage) {
                    models.push(QuotaModel::Antigravity(Some(model)));
                    continue;
                }
                if let Some(tab) = chat.filter(|_| Some(turn.index) == active) {
                    models.push(QuotaModel::Antigravity(tab.active_quota_model.clone()));
                    continue;
                }
                let requested = turn.requested_model.as_deref();
                let model = chat
                    .and_then(|tab| tab.acp_settings.as_ref())
                    .and_then(|s| s.model_label(requested))
                    .or(requested)
                    .or_else(|| {
                        session.turns[..index]
                            .iter()
                            .rev()
                            .filter(|prior| prior.status == InteractiveSessionTurnStatus::Completed)
                            .find_map(|prior| prior.requested_model.as_deref())
                    });
                models.push(QuotaModel::Antigravity(model.map(str::to_owned)));
            }
        }
        // Live demand is the only source of relevance: configured default
        // roles, enabled harnesses, catalogs, and cached readings never keep
        // a provider relevant outside the composer, executing tasks, and
        // active chats above.
        providers.extend(models.iter().map(QuotaModel::provider));
        let claude_direct = self.claude_overlay_direct();
        let muse_direct = self.muse_overlay_direct();
        let copilot_direct = self.copilot_overlay_direct();
        let opencode = providers.contains(&HarnessKind::OpenCode);
        if opencode && !self.limit_relevance.opencode {
            self.opencode_limits.on_became_relevant();
        }
        self.limit_relevance.opencode = opencode;
        let mut opencode_models = Vec::new();
        for model in &models {
            if let QuotaModel::OpenCode(Some(model)) = model
                && !opencode_models.contains(model)
            {
                opencode_models.push(model.clone());
            }
        }
        self.limit_relevance.opencode_models = opencode_models;
        let claude = providers.contains(&HarnessKind::Claude);
        if self.limit_relevance.claude != claude {
            // Explicit inspection supplies its own demand until the view
            // closes, so losing live relevance must not discard its read.
            if claude || !claude_direct {
                self.claude_limits.invalidate();
            }
            self.limit_relevance.claude = claude;
        }
        let muse = providers.contains(&HarnessKind::Muse);
        if muse != self.limit_relevance.muse {
            if muse || !muse_direct {
                self.muse_limits.invalidate();
            }
            self.limit_relevance.muse = muse;
        }
        let codex = providers.contains(&HarnessKind::Codex);
        if codex != self.limit_relevance.codex {
            self.limit_relevance.codex = codex;
            self.limit_relevance.codex_read_due = codex && !self.has_current_codex_windows();
        }
        let copilot = providers.contains(&HarnessKind::Copilot);
        self.limit_relevance.copilot = copilot;
        if !copilot_direct {
            // Closing an explicit view removes its inspection request; a late
            // completion may still follow the cache rules, but relevance gates
            // the footer so it cannot make the provider reappear.
            self.copilot_limits.due = false;
        }
        self.limit_relevance.providers = providers;
        self.agy_limits.models = models
            .into_iter()
            .filter_map(|model| match model {
                QuotaModel::Codex
                | QuotaModel::Claude
                | QuotaModel::Muse
                | QuotaModel::Copilot
                | QuotaModel::OpenCode(_) => None,
                QuotaModel::Antigravity(name) => Some(name),
            })
            .collect();
    }
}
