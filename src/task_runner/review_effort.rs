use super::*;
use crate::artifacts::ReviewEffortDecision as Decision;
use crate::harness_config::ReviewReworkEffort as Mode;
use crate::task_options::RepairModel;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ReviewEffortContext {
    pub(crate) base: Decision,
    // The decision can use a previously negotiated model to resolve effort.
    pub requested_model: Option<String>,
    previous: Option<Decision>,
    pinned: bool,
    default_only: bool,
    pub levels: Vec<String>,
}

// An unprobed OpenCode preset can still use its saved effort. A successful
// probe with no variants means the provider manages effort.
pub(super) fn model_levels(
    catalog: &HarnessCatalog,
    harness: HarnessKind,
    model: &str,
    role: Option<HarnessRole>,
) -> Option<Vec<String>> {
    if harness == HarnessKind::OpenCode {
        let entry = catalog.harnesses.get(&harness)?;
        let levels = entry.model_efforts(harness, model).unwrap_or_default();
        return (!levels.is_empty() || entry.discovered_effort_models.contains(model))
            .then_some(levels);
    }
    catalog.efforts_for_model(harness, model).or_else(|| {
        catalog
            .selectable_models_for_harness(harness, role)
            .into_iter()
            .find(|entry| entry.value == model)
            .map(|entry| entry.efforts)
    })
}

pub(super) fn effort_pinned(opts: &TaskOptions, step: &Step, role: Option<HarnessRole>) -> bool {
    !(crate::artifacts::configuration_id(&step.id) == "implement" && opts.unpinned_implement_effort)
        && (opts
            .harness_override_for_step(&step.id)
            .is_some_and(|p| p.manual() && p.effort.is_some())
            || role
                .and_then(|role| opts.role_override(role))
                .is_some_and(|p| p.effort.is_some())
            || step
                .harness_role
                .and_then(|role| opts.role_override(role))
                .is_some_and(|p| p.effort.is_some()))
}

impl ReviewEffortContext {
    pub fn new(
        meta: &TaskMetadata,
        review: &str,
        step: &Step,
        config: &ForgraConfig,
        catalog: &HarnessCatalog,
    ) -> Self {
        let defaults = TaskOptions::default();
        let opts = meta.runtime_options.as_ref().unwrap_or(&defaults);
        Self::with_options(meta, review, step, config, catalog, opts)
    }

    pub(super) fn with_options(
        meta: &TaskMetadata,
        review: &str,
        step: &Step,
        config: &ForgraConfig,
        catalog: &HarnessCatalog,
        opts: &TaskOptions,
    ) -> Self {
        let role = selected_role(step, opts, meta);
        let (harness, options) = resolved_step_harness_options(step, role, opts, config, catalog);
        let harness = harness.real_kind();
        let implementation = crate::artifacts::configuration_id(&step.id);
        let executions = meta
            .step_executions
            .iter()
            .filter(|e| crate::artifacts::configuration_id(&e.step_id) == implementation);
        let first_repair = executions.clone().find_map(|e| e.review_effort.as_deref());
        let original = executions
            .clone()
            .take_while(|e| e.review_effort.is_none())
            .find_map(|e| e.invocation.as_deref())
            .or_else(|| {
                if first_repair.is_some() {
                    return None;
                }
                meta.step(implementation)?
                    .latest_harness_invocation
                    .as_ref()
            })
            .filter(|i| {
                i.harness.real_kind() == harness && (role == step.harness_role || i.role == role)
            });
        // ACP may advertise the active model and effort together in the label.
        let original_model = original.and_then(|i| {
            i.requested_model.clone().or_else(|| {
                let label = i.actual_model.as_deref()?;
                if harness == HarnessKind::Antigravity {
                    catalog
                        .harness(harness)
                        .antigravity_selection(Some(label), None)
                        .0
                } else if harness == HarnessKind::OpenCode {
                    catalog
                        .models_for_harness(harness)
                        .into_iter()
                        .find(|model| {
                            model.value == label
                                || model.display.as_deref() == Some(label)
                                || model.value.eq_ignore_ascii_case(label)
                        })
                        .map(|model| model.value)
                        .or_else(|| Some(label.to_owned()))
                } else {
                    Some(label.to_owned())
                }
            })
        });
        let model = options.model.clone().or_else(|| {
            // An implicit ACP selection is evidence only for an implicit profile.
            original.filter(|i| i.requested_model.is_none())?;
            original_model.clone()
        });
        let pinned = effort_pinned(opts, step, role)
            && opts.repair_models.get(implementation).is_none_or(|_| {
                let mut prior = opts.clone();
                prior.repair_models.remove(implementation);
                let (kind, old) =
                    resolved_step_harness_options(step, role, &prior, config, catalog);
                kind.real_kind() == harness
                    && options.effort.is_some()
                    && options.effort == old.effort
            });
        let levels = model
            .as_deref()
            .and_then(|m| model_levels(catalog, harness, m, role));
        let default_only =
            harness.uses_provider_defaults() && levels.as_ref().is_some_and(Vec::is_empty);
        let mut levels = levels.unwrap_or_default();
        // Plan also offers built-in and saved models omitted by discovery.
        if levels.is_empty() && harness == HarnessKind::Codex && opts.unpinned_implement_effort {
            levels = catalog.fallback_efforts_for_harness(harness);
        }
        levels.sort_by_key(|s| rank(s));
        let baseline = original
            .filter(|_| !pinned && original_model == model)
            .and_then(|i| {
                i.requested_effort.clone().or_else(|| {
                    harness
                        .uses_provider_defaults()
                        .then(|| i.actual_effort.clone())
                        .flatten()
                })
            })
            .or_else(|| {
                // Legacy executions have no invocation summaries. Keep the baseline
                // saved before the first repair, even after its invocation runs.
                first_repair
                    .filter(|d| {
                        !pinned && original.is_none() && d.harness == harness && d.model == model
                    })
                    .and_then(|d| d.baseline.clone())
            })
            .or(options.effort);
        let previous = executions
            .rev()
            .filter(|e| completed_repair(e))
            .filter_map(|e| e.review_effort.as_deref())
            .find(|d| d.review_step == review)
            .cloned();
        Self {
            requested_model: options.model,
            base: Decision {
                review_step: review.into(),
                index: 0,
                mode: opts.review_rework_effort,
                harness,
                model,
                baseline,
                requested: None,
                manual: false,
                escalation_from: None,
                increased: false,
                reason: String::new(),
                highs: vec![],
            },
            previous,
            pinned,
            default_only,
            levels,
        }
    }

    pub fn resolve(
        &self,
        review: &ReviewResultV3,
        selected: &[usize],
        manual: Option<&str>,
    ) -> Decision {
        let mut d = self.base.clone();
        let mut medium = 0;
        for row in review
            .checklist()
            .into_iter()
            .filter(|r| selected.contains(&r.index))
        {
            match row.impact {
                ReviewImpact::High => d.highs.push(normalized_key(row.issue)),
                ReviewImpact::Medium => medium += 1,
                _ => (),
            }
        }
        let high = d.highs.len();
        let persistent = self
            .previous
            .as_ref()
            .is_some_and(|p| p.highs.iter().any(|h| d.highs.contains(h)));
        d.requested = d.baseline.clone();
        let complex = high >= 2 || persistent || high + medium >= 5;
        d.reason = if let Some(value) = manual {
            d.manual = true;
            d.requested = Some(value.into());
            "Manual".into()
        } else if self.pinned {
            "Pinned".into()
        } else if d.mode == Mode::Same {
            "Original".into()
        } else if d.mode == Mode::AlwaysHigher {
            "Every repair".into()
        } else if high >= 2 {
            format!("{high} High")
        } else if persistent {
            "Persistent High".into()
        } else if high + medium >= 5 {
            format!("{} High or Medium", high + medium)
        } else {
            "Baseline".into()
        };
        if !self.pinned
            && !d.manual
            && (d.mode == Mode::AlwaysHigher || d.mode == Mode::Adaptive && complex)
        {
            let prior = self
                .previous
                .as_ref()
                .filter(|p| p.harness == d.harness && p.model == d.model && p.increased)
                .and_then(|p| p.requested.as_ref())
                .filter(|v| self.supports(v));
            if let Some(from) = prior.or(d.baseline.as_ref())
                && self.supports(from)
            {
                d.escalation_from = Some(from.clone());
                let next = self
                    .levels
                    .iter()
                    .find(|s| rank(s) > rank(from) && rank(s) <= rank("xhigh"))
                    .unwrap_or(from);
                d.requested = Some(next.clone());
                d.increased = d.requested != d.baseline;
            }
        }
        d
    }
    pub fn supports(&self, value: &str) -> bool {
        self.levels.iter().any(|s| s.eq_ignore_ascii_case(value))
    }

    pub(super) fn validate_decision(&self, decision: &Decision) -> Result<()> {
        if let Some(level) = &decision.requested
            && (decision.manual || self.default_only || !self.levels.is_empty())
            && !self.supports(level)
        {
            bail!("Effort {level} is unavailable. Choose another supported level or model.");
        }
        Ok(())
    }
}

fn completed_repair(execution: &crate::artifacts::StepExecutionRecord) -> bool {
    execution.completed_at.is_some()
        && execution
            .invocation
            .as_ref()
            .is_some_and(|audit| audit.status == HarnessInvocationStatus::Completed)
}

fn rank(level: &str) -> usize {
    ["minimal", "low", "medium", "high", "xhigh", "max", "ultra"]
        .iter()
        .position(|v| v.eq_ignore_ascii_case(level))
        .unwrap_or(usize::MAX)
}

pub(crate) fn config_root(meta: &TaskMetadata) -> Result<Utf8PathBuf> {
    Ok(GitRepo::discover(&meta.target)?.map_or_else(|| meta.target.clone(), |repo| repo.root))
}

pub(super) fn snapshot(
    meta: &TaskMetadata,
    graph: &WorkflowGraph,
    review_id: &str,
    implement: &str,
    review: &ReviewResultV3,
    indices: &[usize],
    manual: Option<&str>,
) -> Result<Decision> {
    let root = config_root(meta)?;
    let config = crate::runtime_config::load_validated_forgra_config(&root)?;
    let (catalog, _) = load_tui_model_catalog(&root);
    let step = graph.step(implement).context("missing Implement step")?;
    Ok(
        ReviewEffortContext::new(meta, review_id, step, &config, &catalog)
            .resolve(review, indices, manual),
    )
}

fn repair_models(
    catalog: &HarnessCatalog,
    config: &ForgraConfig,
    opts: &TaskOptions,
    role: Option<HarnessRole>,
    harness: HarnessKind,
) -> (Vec<crate::harness_catalog::HarnessModel>, Option<String>) {
    let mut models = catalog.selectable_models_for_harness(harness, role);
    let preferred = role.and_then(|role| {
        let configured = configured_role_profile(role, opts, config).0;
        if harness == HarnessKind::OpenCode {
            Some(config.opencode_selection(role, &configured).model)
        } else {
            let profile = crate::harness_config::effective_profile_from_base_with_preset(
                catalog,
                Some(role),
                configured,
                config.model_preset,
            );
            (profile.harness.real_kind() == harness)
                .then_some(profile.model)
                .flatten()
        }
    });
    // OpenCode has no static catalog. Use the workflow's configured preset
    // until the repository has discovered its provider models.
    if harness == HarnessKind::OpenCode && models.is_empty() {
        models.push(crate::harness_catalog::HarnessModel::plain(
            preferred
                .clone()
                .unwrap_or_else(|| crate::harness_config::DEFAULT_OPENCODE_MODEL.into()),
        ));
    }
    let default = preferred
        .filter(|id| models.iter().any(|m| m.value == *id))
        .or_else(|| catalog.default_model_for_harness(harness, role))
        .or_else(|| models.first().map(|m| m.value.clone()));
    (models, default)
}

pub(super) fn submission_context(
    meta: &mut TaskMetadata,
    review: &str,
    step: &Step,
    choice: Option<&RepairModel>,
) -> Result<ReviewEffortContext> {
    let root = config_root(meta)?;
    let config = crate::runtime_config::load_validated_forgra_config(&root)?;
    let (catalog, warning) = load_tui_model_catalog(&root);
    let id = crate::artifacts::configuration_id(&step.id);
    if let Some(choice) = choice {
        meta.runtime_options
            .get_or_insert_default()
            .repair_models
            .insert(id.into(), choice.clone());
    }
    let defaults = TaskOptions::default();
    let opts = meta.runtime_options.as_ref().unwrap_or(&defaults);
    let role = selected_role(step, opts, meta);
    let profile = resolved_step_harness_profile(step, role, opts, &config, &catalog);
    let harness = profile.harness.real_kind();
    if let Some(warning) = warning {
        bail!("Reload the model catalog before rework. {warning}");
    }
    if let Some(choice) = opts.repair_models.get(id)
        && (profile.model.as_ref() != Some(&choice.model) || harness != choice.harness)
    {
        bail!("Model selection changed. Choose another model.");
    }
    // Plan can approve a built-in preset even when discovery omits it. Only
    // the inherited step setting gets that exception, never a Review override.
    if let Some(model) = &profile.model
        && !repair_models(&catalog, &config, opts, role, harness)
            .0
            .iter()
            .any(|m| m.value == *model)
    {
        let inherited_preset = !opts.repair_models.contains_key(id)
            && opts.harness_override_for_step(id).is_some_and(|node| {
                node.manual() && node.harness == Some(harness) && node.model.as_ref() == Some(model)
            })
            && HarnessCatalog::default()
                .selectable_models_for_harness(harness, role)
                .iter()
                .any(|m| m.value == *model);
        if !inherited_preset {
            bail!("Model {model} is unavailable. Choose another model.");
        }
    }
    if meta
        .input
        .as_ref()
        .is_some_and(|input| !input.image_attachments.is_empty())
    {
        catalog.validate_image_input(harness, profile.model.as_deref())?;
    }
    if let Some(roots) = SkillRoots::for_harness(harness)
        && let Some(skill) = resolved_step_skill(step, opts)
        && !verified_skill_pin(meta, step, &skill, roots)?
    {
        bail!(
            "{} requires a pinned source for skill '{skill}'. Choose another provider.",
            harness.display_name()
        );
    }
    if harness == HarnessKind::OpenCode {
        if !crate::opencode_trust::repo_is_trusted(&root) {
            bail!(
                "OpenCode writable execution requires repository trust. Run `forgra trust opencode` in the target repository to include project configuration and plugins"
            );
        }
        if profile.approval_policy == Some(crate::harness_adapters::ApprovalPolicy::FullAccess) {
            crate::opencode_trust::AgentScope::at_root(
                &root,
                role.context("missing Implement role")?,
                profile.opencode_agent.as_deref(),
            )?
            .require_full_access()?;
        }
    }
    if harness == HarnessKind::Codex
        && (profile.approval_policy == Some(crate::harness_adapters::ApprovalPolicy::FullAccess)
            || profile.codex_sandbox
                == Some(crate::harness_adapters::CodexSandboxMode::DangerFullAccess))
        && let Some(role) = role
        && let Some(warning) =
            crate::codex_trust::evaluate_codex_trust(&root, &config)?.role_warning(role)
    {
        bail!("{warning}");
    }
    Ok(ReviewEffortContext::new(
        meta, review, step, &config, &catalog,
    ))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RepairChoice {
    pub selection: RepairModel,
    pub default: bool,
    pub display: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ReviewPreview {
    pub current: ReviewEffortContext,
    pub choices: std::sync::Arc<Vec<RepairChoice>>,
    implement: String,
    config: ForgraConfig,
    catalog: HarnessCatalog,
    options: TaskOptions,
}

impl ReviewPreview {
    // Resolve only the selected candidate. Profile resolution can consult the
    // entire catalog, so doing it per row makes discovery refreshes quadratic.
    pub fn context_for(
        &self,
        meta: &TaskMetadata,
        selection: &RepairModel,
    ) -> Option<ReviewEffortContext> {
        let step = meta.graph.as_ref()?.step(&self.implement)?;
        let mut opts = self.options.clone();
        opts.repair_models
            .insert(self.implement.clone(), selection.clone());
        Some(ReviewEffortContext::with_options(
            meta,
            &self.current.base.review_step,
            step,
            &self.config,
            &self.catalog,
            &opts,
        ))
    }
}

pub(crate) fn preview(
    meta: &TaskMetadata,
    id: &str,
    config: ForgraConfig,
    catalog: HarnessCatalog,
) -> Option<ReviewPreview> {
    let graph = meta.graph.as_ref()?;
    let implement = review_rework_implement_step(graph, graph.step(id)?).ok()?;
    let step = graph.step(&implement)?;
    let current = ReviewEffortContext::new(meta, id, step, &config, &catalog);
    let opts = restore_task_options(meta);
    let role = selected_role(step, &opts, meta);
    let mut choices = Vec::new();
    for &harness in HarnessKind::REAL_HARNESSES {
        let (models, preferred) = repair_models(&catalog, &config, &opts, role, harness);
        for model in models {
            let default = preferred.as_ref() == Some(&model.value);
            let selection = RepairModel {
                harness,
                model: model.value,
            };
            choices.push(RepairChoice {
                selection,
                default,
                display: model.display,
            });
        }
    }
    Some(ReviewPreview {
        options: opts,
        current,
        implement,
        config,
        catalog,
        choices: choices.into(),
    })
}

fn effort_question(record: &crate::artifacts::ReviewRework) -> String {
    format!(
        "Review repair {} #{}: selected effort unavailable. Choose rework effort.",
        record.review_step, record.index
    )
}

pub(super) fn rejected(error: &anyhow::Error) -> bool {
    if error
        .chain()
        .any(|cause| cause.is::<crate::harness_adapters::EffortUnavailableError>())
    {
        return true;
    }
    let message = format!("{error:#}").to_ascii_lowercase();
    [
        "does not offer effort",
        "does not offer thought_level",
        "unsupported effort",
        "unsupported reasoning effort",
        "unsupported reasoning_effort",
        "invalid reasoning effort",
        "invalid reasoning_effort",
    ]
    .iter()
    .any(|phrase| message.contains(phrase))
        || (message.contains("acp thought_level selection") && message.contains("is unavailable"))
        || (["reasoning.effort", "reasoning effort", "reasoning_effort"]
            .iter()
            .any(|field| message.contains(field))
            && (message.contains("not supported") || message.contains("unsupported value")))
}

pub(super) enum Resolution {
    Ready(Decision),
    Ask(Box<QueuedUserQuestion>),
}

impl ReviewEffortContext {
    pub(super) fn question(
        &self,
        meta: &TaskMetadata,
        record: &crate::artifacts::ReviewRework,
        unavailable: &str,
    ) -> QueuedUserQuestion {
        QueuedUserQuestion {
            task_id: meta.id,
            step_id: record.implement_step.clone(),
            question: effort_question(record),
            explain: None,
            presentation: UserQuestionPresentation::Question,
            question_kind: None,
            resolver_invocation: None,
            remaining: Default::default(),
            options: std::iter::once("Auto".into())
                .chain(
                    self.levels
                        .iter()
                        .filter(|s| !s.eq_ignore_ascii_case(unavailable))
                        .cloned(),
                )
                .map(|label| crate::workflows::types::UserQuestionOption {
                    recommended: label == "Auto",
                    label,
                    description: String::new(),
                })
                .collect(),
            output_schema: serde_json::json!({"title":"ReviewEffortControl","type":"string"}),
            restored_indices: Vec::new(),
        }
    }

    pub(super) fn validate(
        &self,
        store: &ArtifactStore,
        meta: &TaskMetadata,
        record: &crate::artifacts::ReviewRework,
    ) -> Result<Resolution> {
        let saved = record.effort.as_ref().context("missing effort decision")?;
        let prior = meta
            .step_executions
            .iter()
            .rev()
            .filter(|e| e.step_id == record.implement_step)
            .filter_map(|e| e.review_effort.as_deref())
            .find(|d| d.review_step == record.review_step && d.index == record.index)
            .unwrap_or(saved);
        let question = effort_question(record);
        let answers = store.step_user_answers(&record.implement_step)?;
        let answer = answers
            .iter()
            .rev()
            .find(|a| a.kind == StepUserAnswerKind::ReviewEffort && a.question == question)
            .and_then(|a| a.answer.as_str());
        let manual = answer
            .or_else(|| prior.manual.then_some(prior.requested.as_deref()).flatten())
            .filter(|s| *s != "Auto");
        if let Some(value) = manual.filter(|m| !self.supports(m)) {
            return Ok(Resolution::Ask(Box::new(
                self.question(meta, record, value),
            )));
        }
        if answer.is_none()
            && prior.model == self.base.model
            && prior.harness == self.base.harness
            && prior
                .requested
                .as_ref()
                .is_none_or(|s| self.supports(s) || self.levels.is_empty())
        {
            return Ok(Resolution::Ready(prior.clone()));
        }
        let mut context = self.clone();
        if context
            .previous
            .as_ref()
            .is_some_and(|p| p.index == record.index)
        {
            context.previous = meta
                .step_executions
                .iter()
                .rev()
                .filter(|e| {
                    crate::artifacts::configuration_id(&e.step_id)
                        == crate::artifacts::configuration_id(&record.implement_step)
                        && completed_repair(e)
                })
                .filter_map(|e| e.review_effort.as_deref())
                .find(|d| d.review_step == record.review_step && d.index < record.index)
                .cloned();
        }
        let mut d = context.resolve(
            &serde_json::from_value(record.review.clone())?,
            record.selected_indices.as_deref().unwrap_or_default(),
            manual,
        );
        d.index = record.index;
        Ok(Resolution::Ready(d))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn context() -> ReviewEffortContext {
        ReviewEffortContext {
            requested_model: Some("test".into()),
            base: Decision {
                review_step: "review".into(),
                index: 1,
                mode: Mode::Adaptive,
                harness: HarnessKind::Codex,
                model: Some("test".into()),
                baseline: Some("medium".into()),
                requested: None,
                manual: false,
                escalation_from: None,
                increased: false,
                reason: String::new(),
                highs: vec![],
            },
            previous: None,
            pinned: false,
            default_only: false,
            levels: ["low", "medium", "high", "xhigh", "max", "ultra"]
                .map(str::to_owned)
                .to_vec(),
        }
    }
    fn findings() -> ReviewResultV3 {
        serde_json::from_value(serde_json::json!({"blockers":[{"impact":"high","issue":"A  Bug"},{"impact":"high","issue":"B"},{"impact":"medium","issue":"C"},{"impact":"medium","issue":"D"},{"impact":"medium","issue":"E"},{"impact":"medium","issue":"F"},{"impact":"medium","issue":"G"},{"impact":"low","issue":"H"}]})).unwrap()
    }
    #[test]
    fn review_effort_provider_rejections_are_specific() {
        for message in [
            "ACP model 'Neon' does not offer effort 'Ultra'",
            "ACP thought_level selection 'High' is unavailable. Offered choices: []",
            "ACP session does not offer thought_level 'High'",
            "Unsupported value for reasoning.effort",
        ] {
            assert!(rejected(&anyhow!(message)));
        }
        assert!(!rejected(&anyhow!(
            "Codex model example, requested effort high: unsupported sandbox"
        )));
    }

    #[test]
    fn review_effort_thresholds_persistence_and_resets() {
        let mut c = context();
        let mut r = findings();
        for indices in [&[][..], &[7], &[0], &[0, 2, 3, 4, 7]] {
            assert_eq!(
                c.resolve(&r, indices, None).requested.as_deref(),
                Some("medium")
            );
        }
        let first = c.resolve(&r, &[0, 1], None);
        assert_eq!(first.requested.as_deref(), Some("high"));
        c.previous = Some(first);
        r.blockers[0].issue = " a BUG ".into();
        let second = c.resolve(&r, &[0], None);
        assert_eq!(second.requested.as_deref(), Some("xhigh"));
        c.previous = Some(second);
        let simple = c.resolve(&r, &[1], None);
        assert_eq!(simple.requested.as_deref(), Some("medium"));
        c.previous = Some(simple);
        assert_eq!(
            c.resolve(&r, &[2, 3, 4, 5, 6], None).requested.as_deref(),
            Some("high")
        );
        c.previous = Some(c.resolve(&r, &[0, 1], Some("ultra")));
        assert_eq!(c.resolve(&r, &[0], None).requested.as_deref(), Some("high"));
    }
    #[test]
    fn review_effort_caps_pins_and_provider_defaults() {
        let mut c = context();
        let r = findings();
        c.base.mode = Mode::AlwaysHigher;
        assert_eq!(c.resolve(&r, &[], None).requested.as_deref(), Some("high"));
        c.pinned = true;
        assert_eq!(
            c.resolve(&r, &[], None).requested.as_deref(),
            Some("medium")
        );
        assert_eq!(
            c.resolve(&r, &[], Some("low")).requested.as_deref(),
            Some("low")
        );
        c.pinned = false;
        c.levels.retain(|v| v != "high");
        assert_eq!(c.resolve(&r, &[], None).requested.as_deref(), Some("xhigh"));
        for baseline in [
            Some("xhigh"),
            Some("max"),
            Some("ultra"),
            Some("unknown"),
            None,
        ] {
            c.base.baseline = baseline.map(str::to_owned);
            assert_eq!(c.resolve(&r, &[], None).requested.as_deref(), baseline);
        }
        c.levels.clear();
        c.base.baseline = Some("medium".into());
        assert_eq!(
            c.resolve(&r, &[], None).requested.as_deref(),
            Some("medium")
        );
    }
}
