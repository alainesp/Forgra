//! Snapshot used by Plan pickers and rebuilt under the execution lock at approval.
use super::*;
use crate::artifacts::ModelSelection;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Choices {
    pub refactor: Option<(crate::harness_config::RefactorMinimum, bool)>,
    pub original: Vec<ModelSelection>,
    pub expected: Vec<ModelSelection>,
    pub catalog: HarnessCatalog,
    pub defaults: Vec<ModelSelection>,
    pub saved: Vec<(HarnessKind, String)>,
    pub providers: Vec<HarnessKind>,
    pub pinned: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Change {
    pub selection: ModelSelection,
    pub pinned: bool,
}

fn opencode_default_only(catalog: &HarnessCatalog, selection: &ModelSelection) -> bool {
    let (HarnessKind::OpenCode, Some(model)) = (selection.harness, &selection.model) else {
        return false;
    };
    let Some(entry) = catalog.harnesses.get(&selection.harness) else {
        return false;
    };
    entry.discovered_effort_models.contains(model)
        && entry
            .models
            .iter()
            .find(|m| m.value == *model)
            .is_none_or(|m| m.efforts.is_empty())
}

pub(crate) fn preview(base: &Utf8Path, meta: &TaskMetadata) -> Option<Choices> {
    let plan = meta.latest_step_execution("plan")?;
    let classification_disabled = meta
        .runtime_options
        .as_ref()
        .is_some_and(|options| !options.plan_classification_enabled);
    if (plan.forecast.is_empty() || (plan.difficulty.is_none() && !classification_disabled))
        && meta.graph.as_ref()?.step("refactor").is_none()
    {
        return None;
    }
    let models = prospective_models(base, meta).ok()?;
    let mut view = meta.clone();
    view.runtime_options = Some(models.options);
    Some(Choices::new(
        &view,
        &meta.runtime_graph()?,
        &models.config,
        models.catalog,
    ))
}

impl Choices {
    fn new(
        meta: &TaskMetadata,
        graph: &WorkflowGraph,
        config: &ForgraConfig,
        catalog: HarnessCatalog,
    ) -> Self {
        let options = meta.runtime_options.clone().unwrap_or_default();
        let graph = meta
            .graph
            .as_ref()
            .filter(|g| g.step("refactor").is_some())
            .unwrap_or(graph);
        let plan = meta.latest_step_execution("plan").unwrap();
        let mut original = plan.forecast.clone();
        let refactor = graph.step("refactor").map(|_| {
            (
                options.refactor_minimum,
                options.refactor_minimum.allows(
                    plan.difficulty
                        .as_ref()
                        .and_then(|d| meta.routing_tier(d))
                        .unwrap_or(crate::artifacts::Difficulty::XHigh),
                ),
            )
        });
        let mut preview = options.clone();
        preview.refactor_override = Some(true);
        let expected = execution_forecast(meta, graph, &preview, config, &catalog);
        if original.is_empty() || meta.step("replan").is_some() {
            original.clone_from(&expected);
        }
        if !original.iter().any(|s| s.step == "refactor") {
            original.extend(expected.iter().filter(|s| s.step == "refactor").cloned());
        }
        let mut defaults = Vec::new();
        let mut saved = Vec::new();
        let mut providers = config.harnesses.enabled.clone();
        if providers.is_empty() {
            providers.extend_from_slice(HarnessKind::REAL_HARNESSES);
        }
        // Discovery can replace the static catalog, but workflow presets remain selectable.
        let builtin = HarnessCatalog::default();
        for &h in HarnessKind::REAL_HARNESSES {
            saved.extend(
                builtin
                    .selectable_models_for_harness(h, Some(HarnessRole::WorkflowImplement))
                    .into_iter()
                    .map(|m| (h, m.value)),
            );
        }
        for row in expected.iter().filter(|s| !s.disabled) {
            let step = graph.step(&row.step).unwrap();
            let role = step.harness_role.map(HarnessRole::manual_profile);
            if let Some(node) = options.harness_override_for_step(&row.step)
                && let Some(model) = node.model.as_ref().filter(|m| !m.is_empty())
            {
                let harness = node.harness.unwrap_or_else(|| {
                    resolved_step_harness_profile(step, role, &options, config, &catalog).harness
                });
                saved.push((harness.real_kind(), model.clone()));
            }
            for &harness in HarnessKind::REAL_HARNESSES {
                let mut node = StepHarnessOverride {
                    harness: Some(harness),
                    ..Default::default()
                };
                if harness == HarnessKind::OpenCode {
                    // ByDifficulty can retain an inactive Manual OpenCode pair.
                    if let Some(saved) = options.harness_override_for_step(&row.step).filter(|s| {
                        s.harness == Some(harness)
                            && !s.follow_opencode_role
                            && s.model.as_ref().is_some_and(|m| !m.is_empty())
                    }) {
                        node.model.clone_from(&saved.model);
                        node.effort.clone_from(&saved.effort);
                    } else {
                        node.follow_opencode_role = true;
                    }
                }
                let opts = options
                    .clone()
                    .with_step_harness_override(row.step.clone(), node);
                let mut selection = explained_profile(step, role, &opts, config, &catalog).1;
                if harness == HarnessKind::Antigravity {
                    catalog
                        .preview_antigravity_selection(&mut selection.model, &mut selection.effort);
                }
                defaults.push(selection);
            }
        }
        for s in original.iter().chain(&expected).chain(&defaults) {
            if let Some(model) = &s.model {
                saved.push((s.harness, model.clone()));
            }
        }
        saved.push((
            HarnessKind::OpenCode,
            crate::harness_config::DEFAULT_OPENCODE_MODEL.into(),
        ));
        for profile in config.harness_profiles.values() {
            if let Some(model) = &profile.model {
                saved.push((profile.harness.real_kind(), model.clone()));
            }
        }
        let pinned = graph.step("implement").is_some_and(|step| {
            review_effort::effort_pinned(&options, step, selected_role(step, &options, meta))
        });
        Self {
            original,
            refactor,
            expected,
            catalog,
            defaults,
            saved,
            providers,
            pinned,
        }
    }

    pub fn editable(&self, step: &str) -> bool {
        self.original.iter().any(|s| s.step == step && !s.disabled)
            && self.expected.iter().any(|s| s.step == step && !s.disabled)
    }

    pub fn providers_for(&self, step: &str) -> Vec<HarnessKind> {
        let mut providers = self.providers.clone();
        for s in self
            .original
            .iter()
            .chain(&self.expected)
            .filter(|s| s.step == step)
        {
            if !providers.contains(&s.harness) {
                providers.push(s.harness);
            }
        }
        providers
    }

    pub fn efforts(&self, s: &ModelSelection) -> Vec<String> {
        if opencode_default_only(&self.catalog, s) {
            return Vec::new();
        }
        s.model
            .as_deref()
            .and_then(|m| self.catalog.efforts_for_model(s.harness, m))
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| self.catalog.fallback_efforts_for_harness(s.harness))
    }

    pub(super) fn validate(&self, s: &ModelSelection) -> Result<()> {
        anyhow::ensure!(
            self.editable(&s.step) && self.providers_for(&s.step).contains(&s.harness),
            "Unavailable step or provider"
        );
        let known = self
            .original
            .iter()
            .chain(&self.expected)
            .chain(&self.defaults)
            .any(|v| {
                v.step == s.step
                    && v.harness == s.harness
                    && v.model == s.model
                    && v.effort == s.effort
            });
        // ACP can supply workflow defaults before variant discovery.
        if known
            && s.harness.uses_provider_defaults()
            && self.efforts(s).is_empty()
            && !opencode_default_only(&self.catalog, s)
        {
            return Ok(());
        }
        let available = match &s.model {
            None => s.harness.uses_provider_defaults(),
            Some(m) => {
                self.saved
                    .iter()
                    .any(|(h, name)| *h == s.harness && name == m)
                    || self
                        .catalog
                        .selectable_models_for_harness(s.harness, s.role)
                        .iter()
                        .any(|v| v.value == *m)
            }
        };
        anyhow::ensure!(available, "Selected model is no longer available");
        anyhow::ensure!(
            s.effort
                .as_ref()
                .map_or(s.harness.uses_provider_defaults(), |e| self
                    .efforts(s)
                    .iter()
                    .any(|v| v.eq_ignore_ascii_case(e))),
            "Selected effort is unavailable"
        );
        Ok(())
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Submission<'a> {
    pub sequence: u32,
    pub markdown: &'a str,
    pub revision: Option<(u32, &'a str)>,
    pub refactor: Option<bool>,
    pub changes: &'a [Change],
}

impl Submission<'_> {
    fn apply(self, settings: &GraphExecutionSettings, meta: &mut TaskMetadata) -> Result<()> {
        let plan = meta.latest_step_execution("plan").context("Missing Plan")?;
        if self.changes.is_empty()
            && self.refactor
                == meta
                    .runtime_options
                    .as_ref()
                    .and_then(|o| o.refactor_override)
        {
            return Ok(());
        }
        let mut view = meta.clone();
        view.runtime_options = Some(
            restore_task_options(meta).with_diagram(&meta.workflow_id, Some(&settings.diagram)),
        );
        let choices = Choices::new(
            &view,
            &meta.runtime_graph().context("missing graph")?,
            &settings.harness_config,
            settings.model_catalog.clone(),
        );
        let mut options = meta.runtime_options.clone().unwrap_or_else(|| {
            options_with_existing_workflow_metadata(TaskOptions::default(), meta)
        });
        anyhow::ensure!(self.refactor.is_none() || choices.refactor.is_some_and(|(min,_)|min!=crate::harness_config::RefactorMinimum::Disabled),"Refactor unavailable");
        options.refactor_override = self.refactor;
        for change in self.changes {
            anyhow::ensure!(
                change.selection.step != "refactor"
                    || options.refactor_enabled(
                        plan.difficulty.as_ref().and_then(|d| meta.routing_tier(d))
                    ),
                "Inactive Refactor"
            );
            let s = &change.selection;
            choices.validate(s)?;
            options.approved_models.insert(s.step.clone(), ());
            let mut node = options
                .harness_override_for_step(&s.step)
                .cloned()
                .unwrap_or_default();
            node.role_selection = Some(crate::task_options::RoleSelection::Manual);
            node.follow_opencode_role = false;
            node.harness = Some(s.harness);
            node.model = Some(s.model.clone().unwrap_or_default());
            node.effort.clone_from(&s.effort);
            if s.harness != HarnessKind::Codex {
                node.codex_service_tier = None;
            }
            // An empty effort explicitly selects the provider default.
            if change.pinned && s.harness.uses_provider_defaults() && s.effort.is_none() {
                node.effort = Some(String::new());
            }
            if s.step == "implement" {
                options.unpinned_implement_effort = !change.pinned && s.effort.is_some();
            }
            options = options.with_step_harness_override(s.step.clone(), node);
        }
        meta.runtime_options = Some(options);
        Ok(())
    }
}

pub(super) fn finalize(
    base: &Utf8Path,
    meta: &mut TaskMetadata,
    submission: Option<Submission<'_>>,
) -> Result<()> {
    let settings = load_graph_execution_settings(&review_effort::config_root(meta)?, base)?;
    if let Some(submission) = submission {
        submission.apply(&settings, meta)?;
    }
    resolve_refactor(meta)?;
    let options = restore_task_options(meta);
    let graph = meta.runtime_graph().context("missing graph")?;
    let options = options.with_diagram(&meta.workflow_id, Some(&settings.diagram));
    if meta.step("refactor").is_none()
        && options.refactor_enabled(difficulty::current(meta))
        && let Some(step) = meta.graph.as_ref().and_then(|g| g.step("refactor"))
        && meta
            .step("replan")
            .is_some_and(|s| s.status == StepStatus::Pending)
    {
        let mut preview = meta.clone();
        preview.steps.push(StepTaskMetadata::pending(step));
        settings.validate_images(
            &preview,
            &preview.runtime_graph().context("missing graph")?,
            &options,
        )?;
    } else {
        settings.validate_images(meta, &graph, &options)?;
    }
    reconcile_pinned_skill_sources(
        Some(&meta.target.clone()),
        &graph,
        &options,
        &settings.harness_config,
        &settings.model_catalog,
        meta,
        None,
    )?;
    Ok(())
}
