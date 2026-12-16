use super::*;
use crate::task_runner::resolved_step_harness_options;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(in crate::tui) enum QuotaModel {
    Codex,
    Antigravity(Option<String>),
}

impl QuotaModel {
    pub(in crate::tui) fn new(harness: HarnessKind, model: Option<String>) -> Self {
        if harness.real_kind() == HarnessKind::Codex {
            Self::Codex
        } else {
            Self::Antigravity(model)
        }
    }
}

#[derive(Default)]
pub(in crate::tui) struct LimitRelevance {
    pub(in crate::tui) codex: bool,
    pub(in crate::tui) codex_read_due: bool,
    composer_graph: Option<ComposerGraph>,
    running: BTreeMap<Uuid, Vec<QuotaModel>>,
}

struct ComposerGraph {
    workflow: String,
    prompt: String,
    target: String,
    graph: Option<WorkflowGraph>,
}

fn workflow_models(
    graph: &WorkflowGraph,
    options: &TaskOptions,
    config: &crate::harness_config::ForgraConfig,
    catalog: &HarnessCatalog,
) -> Vec<QuotaModel> {
    graph
        .steps()
        .iter()
        .filter(|step| composer_workflow_step_has_profile(step))
        .map(|step| {
            let (harness, options) = resolved_step_harness_options(step, options, config, catalog);
            QuotaModel::new(harness, options.model)
        })
        .collect()
}

fn target_run_models(base: &Utf8Path, metadata: &TaskMetadata) -> Option<Vec<QuotaModel>> {
    let graph = metadata.graph.as_ref()?;
    let (config, catalog) =
        super::super::scheduler::load_limit_forecast_harness_settings(base, metadata).ok()?;
    Some(workflow_models(
        graph,
        metadata
            .runtime_options
            .as_ref()
            .unwrap_or(&TaskOptions::default()),
        &config,
        &catalog,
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
                && metadata.target != base
                && let Some(models) = previous
                    .remove(&metadata.id)
                    .or_else(|| target_run_models(base, metadata))
            {
                self.target_quota_models.insert(metadata.id, models);
            }
        }
    }
}

impl TuiApp {
    fn composer_quota_models(&mut self) -> Vec<QuotaModel> {
        if self.composer.mode == ComposerMode::Interactive {
            if self.composer.interactive_harness != InteractiveHarness::Antigravity {
                return vec![QuotaModel::Codex];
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
            let target = self.composer_launch_target_config(
                InteractiveHarness::Antigravity,
                self.composer.interactive_preset,
                &self.forgra_config,
            );
            return vec![QuotaModel::Antigravity(target.harness_options().model)];
        }
        let id = &self.composer.workflow_id;
        if self
            .limit_relevance
            .composer_graph
            .as_ref()
            .is_none_or(|cache| {
                cache.workflow != *id
                    || cache.target != self.target_input
                    || cache.prompt != self.composer.prompt
            })
        {
            self.limit_relevance.composer_graph = Some(ComposerGraph {
                workflow: id.clone(),
                target: self.target_input.clone(),
                prompt: self.composer.prompt.clone(),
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
                    .map(|step| {
                        let profile = profiles.launch_profile(step);
                        QuotaModel::new(profile.harness, profile.model)
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    pub(in crate::tui) fn capture_run_quota_models(&mut self, metadata: &TaskMetadata) {
        if let Some(graph) = &metadata.graph {
            let models = (metadata.target != self.state_dir)
                .then(|| target_run_models(&self.state_dir, metadata))
                .flatten()
                .unwrap_or_else(|| self.workspace_run_quota_models(metadata, graph));
            self.limit_relevance.running.insert(metadata.id, models);
        }
    }

    fn workspace_run_quota_models(
        &self,
        metadata: &TaskMetadata,
        graph: &WorkflowGraph,
    ) -> Vec<QuotaModel> {
        workflow_models(
            graph,
            metadata
                .runtime_options
                .as_ref()
                .unwrap_or(&TaskOptions::default()),
            &self.forgra_config,
            &self.model_catalog,
        )
    }

    pub(in crate::tui) fn sync_limit_relevance(&mut self) {
        let mut models = self.composer_quota_models();
        let mut running: BTreeSet<_> = self
            .active_tasks
            .values()
            .filter(|task| task.phase == ActiveTaskPhase::Running && !task.worker_exited)
            .filter_map(|task| task.task_id)
            .collect();
        let mut waiting = BTreeSet::new();
        for task in &self.recent_tasks {
            let metadata = &task.metadata;
            if metadata.status == TaskStatus::Running {
                running.insert(metadata.id);
            } else if metadata.status != TaskStatus::Queued {
                // A newly launched worker may still have a queued snapshot.
                // Keep launch settings during a live question, but hide all its groups.
                if running.remove(&metadata.id) && metadata.status == TaskStatus::WaitingForUser {
                    waiting.insert(metadata.id);
                }
                continue;
            }
            if running.contains(&metadata.id)
                && !self.limit_relevance.running.contains_key(&metadata.id)
                && let Some(graph) = &metadata.graph
            {
                let groups = self
                    .recent_task_cache
                    .target_quota_models
                    .get(&metadata.id)
                    .cloned()
                    .unwrap_or_else(|| self.workspace_run_quota_models(metadata, graph));
                self.limit_relevance.running.insert(metadata.id, groups);
            }
        }
        self.limit_relevance
            .running
            .retain(|id, _| running.contains(id) || waiting.contains(id));
        for id in running {
            if let Some(assigned) = self.limit_relevance.running.get(&id) {
                models.extend(assigned.iter().cloned());
            }
            if let Some(projection) = self.dashboard_task_projections.get(&id) {
                models.extend(projection.quota_models.iter().cloned());
            }
        }
        for session in &self.interactive_sessions {
            if session.status.is_running() {
                let settings = session
                    .live_tab_id
                    .and_then(|id| self.tab_by_id(id))
                    .and_then(|tab| match &tab.kind {
                        MainTabKind::CodexSession(chat) if chat.session_id == session.id => {
                            chat.acp_settings.as_ref()
                        }
                        _ => None,
                    });
                for (index, turn) in session
                    .turns
                    .iter()
                    .enumerate()
                    .filter(|(_, t)| t.status.is_running())
                {
                    if session.harness == InteractiveHarness::Codex {
                        models.push(QuotaModel::Codex);
                        break;
                    }
                    let requested = turn.requested_model.as_deref();
                    let model = settings
                        .and_then(|s| s.model_label(requested))
                        .or(requested)
                        .or_else(|| {
                            session.turns[..index]
                                .iter()
                                .rev()
                                .filter(|prior| {
                                    prior.status == InteractiveSessionTurnStatus::Completed
                                })
                                .find_map(|prior| prior.requested_model.as_deref())
                        });
                    models.push(QuotaModel::Antigravity(model.map(str::to_owned)));
                }
            }
        }
        let codex = models.contains(&QuotaModel::Codex);
        if codex != self.limit_relevance.codex {
            self.limit_relevance.codex = codex;
            let now = OffsetDateTime::now_utc().unix_timestamp();
            self.limit_relevance.codex_read_due = codex
                && !self.harness_limits.iter().any(|entry| {
                    let HarnessLimitStatus::CodexUsage(limits) = &entry.status else {
                        return false;
                    };
                    let windows = codex_usage_windows(limits);
                    (limits.is_reached() || !windows.is_empty())
                        && windows.iter().all(|window| {
                            window.resets_at_epoch_secs.is_none_or(|reset| reset > now)
                        })
                });
        }
        self.agy_limits.models = models
            .into_iter()
            .filter_map(|model| match model {
                QuotaModel::Codex => None,
                QuotaModel::Antigravity(name) => Some(name),
            })
            .collect();
    }
}
