use super::*;
use crate::artifacts::ReviewEffortDecision as Decision;
use crate::harness_config::ReviewReworkEffort as Mode;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ReviewEffortContext {
    base: Decision,
    // The decision can use a previously negotiated model to resolve effort.
    pub requested_model: Option<String>,
    previous: Option<Decision>,
    pinned: bool,
    pub levels: Vec<String>,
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
        let pinned = effort_pinned(opts, step, role);
        let mut levels = model
            .as_deref()
            .and_then(|m| {
                catalog.efforts_for_model(harness, m).or_else(|| {
                    catalog
                        .selectable_models_for_harness(harness, role)
                        .into_iter()
                        .find(|entry| entry.value == m)
                        .map(|entry| entry.efforts)
                })
            })
            .unwrap_or_default();
        // Plan also offers built-in and saved models omitted by discovery.
        if levels.is_empty() && harness == HarnessKind::Codex && opts.unpinned_implement_effort {
            levels = catalog.fallback_efforts_for_harness(harness);
        }
        levels.sort_by_key(|s| rank(s));
        let baseline = original
            .filter(|_| !pinned && original_model == model)
            .and_then(|i| {
                i.requested_effort
                    .clone()
                    .or_else(|| harness.is_acp().then(|| i.actual_effort.clone()).flatten())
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
    let config = load_validated_forgra_config(&root)?;
    let (catalog, _) = load_tui_model_catalog(&root);
    let step = graph.step(implement).context("missing Implement step")?;
    Ok(
        ReviewEffortContext::new(meta, review_id, step, &config, &catalog)
            .resolve(review, indices, manual),
    )
}

pub(crate) fn preview(
    meta: &TaskMetadata,
    id: &str,
    config: &ForgraConfig,
    catalog: &HarnessCatalog,
) -> Option<ReviewEffortContext> {
    let graph = meta.graph.as_ref()?;
    let step = review_rework_implement_step(graph, graph.step(id)?).ok()?;
    Some(ReviewEffortContext::new(
        meta,
        id,
        graph.step(&step)?,
        config,
        catalog,
    ))
}

fn effort_question(record: &crate::artifacts::ReviewRework) -> String {
    format!(
        "Review repair {} #{}: selected effort unavailable. Choose rework effort.",
        record.review_step, record.index
    )
}

pub(super) fn rejected(error: &anyhow::Error) -> bool {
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
