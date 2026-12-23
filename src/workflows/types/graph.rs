use std::collections::{BTreeMap, BTreeSet, VecDeque};

use anyhow::{Context as _, Result, anyhow, bail};
use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize};

use crate::id_validation::validate_step_id;
use crate::structured_output::OUTPUT_CONTRACT_VERSION;

use super::harness::StepMode;
use super::step::{Step, StepKind, ToolSpec, UserQuestionPresentation};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepCheckpointKind {
    WorkflowPlan,
    ReviewResult,
}

#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
pub struct WorkflowGraph {
    steps: Vec<Step>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    final_step: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct WorkflowGraphWire {
    steps: Vec<Step>,
    #[serde(default)]
    final_step: Option<String>,
}

impl TryFrom<WorkflowGraphWire> for WorkflowGraph {
    type Error = anyhow::Error;

    fn try_from(value: WorkflowGraphWire) -> Result<Self> {
        Self::from_parts(value.steps, value.final_step)
    }
}

impl<'de> Deserialize<'de> for WorkflowGraph {
    fn deserialize<D>(deserializer: D) -> std::result::Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        WorkflowGraphWire::deserialize(deserializer)?
            .try_into()
            .map_err(serde::de::Error::custom)
    }
}

impl WorkflowGraph {
    pub(crate) fn omit_optional(&mut self, optional: &str) {
        self.steps.retain(|s| s.id != optional);
        for s in &mut self.steps {
            s.run_after.retain(|id| id != optional);
        }
    }
    pub(crate) fn bind_implementation(&mut self, active: &str) {
        if active == "implement" {
            return;
        }
        for step in &mut self.steps {
            for id in std::iter::once(&mut step.id)
                .chain(&mut step.required_artifacts)
                .chain(&mut step.run_after)
            {
                if crate::artifacts::configuration_id(id) == "implement" {
                    active.clone_into(id);
                }
            }
        }
    }

    pub fn new(steps: Vec<Step>) -> Result<Self> {
        Self::from_parts(steps, None)
    }

    pub fn builder() -> WorkflowGraphBuilder {
        WorkflowGraphBuilder::default()
    }

    pub fn validate(&self) -> Result<()> {
        let analysis = GraphAnalysis::new(self)?;

        for step in &self.steps {
            validate_step_kind(step)?;
            validate_step_change_scope(step)?;
            if let StepKind::AskUser { question } = &step.kind
                && let UserQuestionPresentation::PlanApproval { plan_step } = &question.presentation
            {
                validate_plan_approval_reference(&analysis, step, plan_step)?;
            }
        }

        validate_mutating_lineage(&analysis)?;
        Ok(())
    }

    pub fn step(&self, id: &str) -> Option<&Step> {
        self.steps.iter().find(|step| step.id == id)
    }

    pub fn steps(&self) -> &[Step] {
        &self.steps
    }

    pub fn final_step_id(&self) -> Option<&str> {
        self.final_step.as_deref()
    }

    pub fn final_step(&self) -> Option<&Step> {
        self.final_step_id().and_then(|id| self.step(id))
    }

    pub fn mutates_target(&self) -> bool {
        self.steps
            .iter()
            .any(|step| step.mode == StepMode::Mutating)
    }

    pub fn topological_order(&self) -> Vec<String> {
        GraphAnalysis::new(self)
            .expect("validated workflow graph has a topological order")
            .topological_order()
            .to_vec()
    }

    pub fn descendant_step_ids_inclusive(&self, root_step: &str) -> Result<Vec<String>> {
        GraphAnalysis::new(self)?.descendant_step_ids_inclusive(root_step)
    }

    pub fn mutating_ancestor_step_ids(&self, step_id: &str) -> Result<Vec<String>> {
        GraphAnalysis::new(self)?.mutating_ancestor_step_ids(step_id)
    }

    fn from_parts(steps: Vec<Step>, final_step: Option<String>) -> Result<Self> {
        let graph = Self { steps, final_step };
        validate_graph(&graph)?;
        Ok(graph)
    }
}

#[derive(Debug, Default)]
pub struct WorkflowGraphBuilder {
    steps: Vec<Step>,
    final_step: Option<String>,
}

impl WorkflowGraphBuilder {
    pub fn step(mut self, step: Step) -> Self {
        self.steps.push(step);
        self
    }

    pub fn steps(mut self, steps: impl IntoIterator<Item = Step>) -> Self {
        self.steps.extend(steps);
        self
    }

    pub fn final_step(mut self, final_step: impl Into<String>) -> Self {
        self.final_step = Some(final_step.into());
        self
    }

    pub fn build(self) -> Result<WorkflowGraph> {
        WorkflowGraph::from_parts(self.steps, self.final_step)
    }
}

fn validate_graph(graph: &WorkflowGraph) -> Result<()> {
    graph.validate()
}

struct GraphAnalysis<'a> {
    steps_by_id: BTreeMap<&'a str, &'a Step>,
    outgoing: BTreeMap<&'a str, Vec<&'a str>>,
    topological_order: Vec<String>,
    final_step: Option<&'a str>,
}

impl<'a> GraphAnalysis<'a> {
    fn new(graph: &'a WorkflowGraph) -> Result<Self> {
        if graph.steps.is_empty() {
            bail!("workflow graph must contain at least one step");
        }

        let mut steps_by_id = BTreeMap::new();
        let mut incoming = BTreeMap::new();
        let mut outgoing = BTreeMap::new();

        for step in &graph.steps {
            validate_step_id(&step.id)?;
            let description = step.description.trim();
            if description.is_empty() {
                bail!("workflow step '{}' description cannot be empty", step.id);
            }
            if description != step.description {
                bail!("workflow step '{}' description must be trimmed", step.id);
            }
            if description.contains('\n') || description.contains('\r') {
                bail!(
                    "workflow step '{}' description must be single-line",
                    step.id
                );
            }
            if steps_by_id.contains_key(step.id.as_str()) {
                bail!("duplicate step id '{}'", step.id);
            }
            steps_by_id.insert(step.id.as_str(), step);
            incoming.insert(step.id.as_str(), 0_usize);
            outgoing.insert(step.id.as_str(), Vec::new());
            let mut required_artifacts = BTreeSet::new();
            for required in &step.required_artifacts {
                if !required_artifacts.insert(required.as_str()) {
                    bail!(
                        "workflow step '{}' has duplicate required artifact '{}'",
                        step.id,
                        required
                    );
                }
            }
            let mut run_after = BTreeSet::new();
            for predecessor in &step.run_after {
                if !run_after.insert(predecessor.as_str()) {
                    bail!(
                        "workflow step '{}' has duplicate run_after predecessor '{}'",
                        step.id,
                        predecessor
                    );
                }
                if required_artifacts.contains(predecessor.as_str()) {
                    bail!(
                        "workflow step '{}' declares '{}' in both run_after and required_artifacts",
                        step.id,
                        predecessor
                    );
                }
            }
        }

        for step in &graph.steps {
            for (field, predecessor) in step
                .required_artifacts
                .iter()
                .map(|id| ("required_artifacts", id))
                .chain(step.run_after.iter().map(|id| ("run_after", id)))
            {
                validate_step_reference_id(&step.id, field, predecessor)?;
                if step.id == *predecessor {
                    if field == "required_artifacts" {
                        bail!("step '{}' cannot require itself", step.id);
                    }
                    bail!("step '{}' cannot run after itself", step.id);
                }
                if !steps_by_id.contains_key(predecessor.as_str()) {
                    if field == "required_artifacts" {
                        bail!(
                            "step '{}' requires missing artifact '{}'",
                            step.id,
                            predecessor
                        );
                    }
                    bail!(
                        "step '{}' has missing {field} predecessor '{}'",
                        step.id,
                        predecessor
                    );
                }
                *incoming
                    .get_mut(step.id.as_str())
                    .ok_or_else(|| anyhow!("missing step '{}'", step.id))? += 1;
                outgoing
                    .get_mut(predecessor.as_str())
                    .ok_or_else(|| {
                        if field == "required_artifacts" {
                            anyhow!(
                                "step '{}' requires missing artifact '{}'",
                                step.id,
                                predecessor
                            )
                        } else {
                            anyhow!(
                                "step '{}' has missing {field} predecessor '{}'",
                                step.id,
                                predecessor
                            )
                        }
                    })?
                    .push(step.id.as_str());
            }
        }

        let final_step = graph.final_step.as_deref();
        if let Some(final_step) = final_step {
            validate_step_id(final_step)
                .with_context(|| "workflow final_step has invalid step id")?;
            if !steps_by_id.contains_key(final_step) {
                bail!("final step '{final_step}' does not exist");
            }
        }

        let topological_order = topological_order(&mut incoming, &outgoing, graph.steps.len())?;

        Ok(Self {
            steps_by_id,
            outgoing,
            topological_order,
            final_step,
        })
    }

    fn step(&self, id: &str) -> Option<&'a Step> {
        self.steps_by_id.get(id).copied()
    }

    fn require_step(&self, id: &str) -> Result<&'a Step> {
        self.step(id)
            .ok_or_else(|| anyhow!("step '{id}' does not exist in workflow graph"))
    }

    fn topological_order(&self) -> &[String] {
        &self.topological_order
    }

    fn descendant_step_ids_inclusive(&self, root_step: &str) -> Result<Vec<String>> {
        self.require_step(root_step)?;

        let mut descendants = BTreeSet::new();
        descendants.insert(root_step.to_owned());
        let mut stack = vec![root_step];
        while let Some(step_id) = stack.pop() {
            for child in self.outgoing.get(step_id).into_iter().flatten() {
                let child = *child;
                if descendants.insert(child.to_owned()) {
                    stack.push(child);
                }
            }
        }

        Ok(self
            .topological_order
            .iter()
            .filter(|step_id| descendants.contains(*step_id))
            .cloned()
            .collect())
    }

    fn mutating_ancestor_step_ids(&self, step_id: &str) -> Result<Vec<String>> {
        let step = self.require_step(step_id)?;
        let mut ancestors = BTreeSet::new();
        let mut stack = step.required_artifacts.clone();
        while let Some(ancestor_id) = stack.pop() {
            if !ancestors.insert(ancestor_id.clone()) {
                continue;
            }
            let ancestor = self.require_step(&ancestor_id)?;
            stack.extend(ancestor.required_artifacts.iter().cloned());
        }

        Ok(self
            .topological_order
            .iter()
            .filter(|ancestor_id| ancestor_id.as_str() != step_id)
            .filter(|ancestor_id| ancestors.contains(*ancestor_id))
            .filter(|ancestor_id| {
                self.step(ancestor_id)
                    .is_some_and(|step| step.mode == StepMode::Mutating)
            })
            .cloned()
            .collect())
    }
}

fn topological_order<'a>(
    incoming: &mut BTreeMap<&'a str, usize>,
    outgoing: &BTreeMap<&'a str, Vec<&'a str>>,
    step_count: usize,
) -> Result<Vec<String>> {
    let mut ready: VecDeque<&'a str> = incoming
        .iter()
        .filter_map(|(id, count)| (*count == 0).then_some(*id))
        .collect();
    let mut ordered = Vec::with_capacity(step_count);

    while let Some(id) = ready.pop_front() {
        ordered.push(id.to_owned());
        for child in outgoing.get(id).into_iter().flatten() {
            let count = incoming
                .get_mut(*child)
                .ok_or_else(|| anyhow!("missing step '{child}'"))?;
            *count -= 1;
            if *count == 0 {
                ready.push_back(*child);
            }
        }
    }

    if ordered.len() != step_count {
        bail!("workflow graph contains a dependency cycle");
    }

    Ok(ordered)
}

fn validate_step_kind(step: &Step) -> Result<()> {
    if step.harness_role == Some(super::HarnessRole::Fast) {
        anyhow::bail!("step '{}' uses the retired fast role", step.id);
    }
    if step.output_contract_version != OUTPUT_CONTRACT_VERSION {
        bail!(
            "workflow step '{}' uses unsupported output_contract_version {}; expected {}",
            step.id,
            step.output_contract_version,
            OUTPUT_CONTRACT_VERSION
        );
    }
    match &step.kind {
        StepKind::Harness => {
            if step.prompt_catalog_id.trim().is_empty() {
                bail!(
                    "harness step '{}' prompt_catalog_id cannot be empty",
                    step.id
                );
            }
        }
        StepKind::Tool { tool } => match tool {
            ToolSpec::RunTests { commands } => {
                validate_tool_commands(&step.id, "run_tests", commands)?;
            }
            ToolSpec::CollectPatch => {}
            ToolSpec::Gate { artifact } => {
                if artifact.trim().is_empty() {
                    bail!("gate step '{}' artifact cannot be empty", step.id);
                }
                validate_required_artifact(step, "gate", "gated artifact", artifact)?;
            }
            ToolSpec::FinalizeResult {
                patch_artifact,
                commit_intent_artifact,
                tests_artifact,
                summary_artifact,
            } => {
                for required in [
                    Some(patch_artifact),
                    Some(commit_intent_artifact),
                    tests_artifact.as_ref(),
                    summary_artifact.as_ref(),
                ]
                .into_iter()
                .flatten()
                {
                    validate_required_artifact(step, "finalize_result", "artifact", required)?;
                }
            }
            ToolSpec::Git {
                tests_step,
                commands,
            } => {
                if step.prompt_catalog_id.trim().is_empty() {
                    bail!("git step '{}' prompt_catalog_id cannot be empty", step.id);
                }
                if step.mode != StepMode::Mutating {
                    bail!("git step '{}' must be mutating", step.id);
                }
                validate_tool_commands(&step.id, "git", commands)?;
                if tests_step.trim().is_empty() {
                    bail!("git step '{}' tests_step cannot be empty", step.id);
                }
                validate_required_artifact(step, "git", "tests_step", tests_step)?;
            }
        },
        StepKind::AskUser { question } => {
            if question.prompt.trim().is_empty() {
                bail!("ask_user step '{}' question cannot be empty", step.id);
            }
            if let Some((label, field, value)) = presentation_reference(&question.presentation) {
                if value.trim().is_empty() {
                    bail!("{label} step '{}' {field} cannot be empty", step.id);
                }
                validate_step_reference_id(&step.id, field, value)?;
            }
        }
    }
    Ok(())
}

fn validate_step_change_scope(step: &Step) -> Result<()> {
    if step.mode != StepMode::Mutating
        && (step.allow_no_changes || !step.allowed_changed_paths.is_empty())
    {
        bail!(
            "read-only step '{}' cannot set mutating change-scope options",
            step.id
        );
    }
    for pattern in &step.allowed_changed_paths {
        if pattern.trim().is_empty() {
            bail!(
                "step '{}' allowed_changed_paths cannot contain empty patterns",
                step.id
            );
        }
    }
    Ok(())
}

fn validate_mutating_lineage(analysis: &GraphAnalysis<'_>) -> Result<()> {
    let mut lineage_by_step = BTreeMap::<String, BTreeSet<String>>::new();
    let mut mutating_roots = BTreeSet::<String>::new();

    for step_id in analysis.topological_order() {
        let step = analysis.require_step(step_id)?;
        let mut inherited_roots = BTreeSet::new();
        for required in &step.required_artifacts {
            let required_roots = lineage_by_step
                .get(required)
                .ok_or_else(|| anyhow!("missing lineage for step '{required}'"))?;
            inherited_roots.extend(required_roots.iter().cloned());
        }

        if inherited_roots.len() > 1 {
            bail!(
                "step '{}' inherits multiple mutating lineages rooted at {}",
                step.id,
                format_step_set(&inherited_roots)
            );
        }

        if step.mode == StepMode::Mutating && inherited_roots.is_empty() {
            inherited_roots.insert(step.id.clone());
            mutating_roots.insert(step.id.clone());
        }

        lineage_by_step.insert(step.id.clone(), inherited_roots);
    }

    if mutating_roots.len() > 1 {
        bail!(
            "workflow graph contains multiple independent mutating lineages rooted at {}",
            format_step_set(&mutating_roots)
        );
    }

    if let Some(final_step) = analysis.final_step {
        let final_roots = lineage_by_step
            .get(final_step)
            .ok_or_else(|| anyhow!("missing lineage for final step '{final_step}'"))?;
        if mutating_roots.len() == 1 && final_roots.is_empty() {
            let root = mutating_roots
                .iter()
                .next()
                .expect("single mutating root exists");
            bail!(
                "final step '{}' does not depend on mutating lineage rooted at '{}'",
                final_step,
                root
            );
        }
    }

    Ok(())
}

fn format_step_set(values: &BTreeSet<String>) -> String {
    values
        .iter()
        .map(|value| format!("'{value}'"))
        .collect::<Vec<_>>()
        .join(", ")
}

fn validate_plan_approval_reference(
    analysis: &GraphAnalysis<'_>,
    step: &Step,
    plan_step: &str,
) -> Result<()> {
    let plan = analysis.step(plan_step).ok_or_else(|| {
        anyhow!(
            "plan approval step '{}' references missing plan step '{}'",
            step.id,
            plan_step
        )
    })?;
    validate_required_artifact(step, "plan approval", "plan step", plan_step)?;
    if plan.checkpoint_kind() != Some(StepCheckpointKind::WorkflowPlan) {
        bail!(
            "plan approval step '{}' references non-plan step '{}'",
            step.id,
            plan_step
        );
    }
    Ok(())
}

fn requires_artifact(step: &Step, artifact: &str) -> bool {
    step.required_artifacts
        .iter()
        .any(|required| required == artifact)
}

fn validate_required_artifact(
    step: &Step,
    step_kind: &str,
    dependency_label: &str,
    artifact: &str,
) -> Result<()> {
    validate_step_reference_id(&step.id, dependency_label, artifact)?;
    if !requires_artifact(step, artifact) {
        bail!(
            "{step_kind} step '{}' must depend on {dependency_label} '{}'",
            step.id,
            artifact
        );
    }
    Ok(())
}

fn validate_step_reference_id(step_id: &str, field: &str, referenced_step_id: &str) -> Result<()> {
    validate_step_id(referenced_step_id).with_context(|| {
        format!("step '{step_id}' has invalid {field} step id '{referenced_step_id}'")
    })
}

fn presentation_reference(
    presentation: &UserQuestionPresentation,
) -> Option<(&'static str, &'static str, &str)> {
    match presentation {
        UserQuestionPresentation::Question => None,
        UserQuestionPresentation::Checkpoint { step } => Some(("checkpoint", "step", step)),
        UserQuestionPresentation::PlanApproval { plan_step } => {
            Some(("plan approval", "plan_step", plan_step))
        }
        UserQuestionPresentation::ReviewApproval { review_step } => {
            Some(("review approval", "review_step", review_step))
        }
        UserQuestionPresentation::Failure { step } => Some(("failure", "step", step)),
        UserQuestionPresentation::ConflictScopeApproval { step } => {
            Some(("conflict scope approval", "step", step))
        }
        UserQuestionPresentation::GitConflictResolution { step } => {
            Some(("git conflict resolution", "step", step))
        }
    }
}

fn validate_tool_commands(step_id: &str, tool_id: &str, commands: &[Vec<String>]) -> Result<()> {
    for command in commands {
        if command.is_empty() {
            bail!("{tool_id} step '{step_id}' contains an empty command");
        }
        if command.iter().any(|part| part.trim().is_empty()) {
            bail!("{tool_id} step '{step_id}' contains an empty command argument");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use serde_json::json;

    use super::super::harness::{
        HarnessKind, HarnessRole, PermissionPosture, StepArtifactFormat, StepMode,
    };
    use super::super::outputs::{
        CollectPatchResult, CommitIntent, FinalWorkflowResult, GateResult, ImplementationResult,
        RunTestsResult,
    };
    use super::super::step::{Step, StepKind, ToolSpec, UserQuestionPresentation};
    use super::*;

    fn test_step(id: &str) -> Step {
        test_step_requiring(id, Vec::new())
    }

    fn test_step_requiring(id: &str, required_artifacts: Vec<String>) -> Step {
        Step::harness::<GateResult>(
            id,
            HarnessKind::FakeCodex,
            "test",
            required_artifacts,
            StepMode::ReadOnly,
            Duration::from_secs(10),
            PermissionPosture::ReadOnly,
        )
        .expect("step")
    }

    fn mutating_test_step(id: &str, required_artifacts: Vec<String>) -> Step {
        Step::harness::<ImplementationResult>(
            id,
            HarnessKind::FakeCodex,
            "test",
            required_artifacts,
            StepMode::Mutating,
            Duration::from_secs(10),
            PermissionPosture::WorkspaceWrite,
        )
        .expect("step")
    }

    fn set_question_presentation(step: &mut Step, presentation: UserQuestionPresentation) {
        match &mut step.kind {
            StepKind::AskUser { question } => {
                question.presentation = presentation;
            }
            _ => panic!("expected ask_user step"),
        }
    }

    fn assert_question_presentation_rejected(presentation: UserQuestionPresentation) {
        let mut step = Step::ask_user::<GateResult>("ask", "continue?", Vec::new()).unwrap();
        set_question_presentation(&mut step, presentation);
        assert!(WorkflowGraph::new(vec![step]).is_err());
    }

    fn invalid_step_id_cases() -> &'static [&'static str] {
        &[
            "bad/id",
            r"bad\id",
            ".",
            "..",
            "C:",
            r"C:\repo",
            r"\\?\C:\repo",
            r"\\server\share",
            "bad id",
            "bad\nid",
            "Plan",
            "final",
        ]
    }

    #[test]
    fn validates_dag_and_orders_steps() {
        let graph = WorkflowGraph::new(vec![
            test_step("plan"),
            test_step_requiring("implement", vec!["plan".into()]),
            test_step_requiring("review", vec!["implement".into()]),
        ])
        .expect("valid graph");

        assert_eq!(graph.topological_order(), ["plan", "implement", "review"]);
    }

    #[test]
    fn rejects_invalid_graphs() {
        let duplicate = WorkflowGraph::new(vec![test_step("plan"), test_step("plan")]);
        assert!(duplicate.is_err());

        let missing =
            WorkflowGraph::new(vec![test_step_requiring("implement", vec!["plan".into()])]);
        assert!(missing.is_err());

        let duplicate_required = WorkflowGraph::new(vec![
            test_step("plan"),
            test_step_requiring("implement", vec!["plan".into(), "plan".into()]),
        ]);
        assert!(duplicate_required.is_err());

        let cyclic = WorkflowGraph::new(vec![
            test_step_requiring("a", vec!["b".into()]),
            test_step_requiring("b", vec!["a".into()]),
        ]);
        assert!(cyclic.is_err());

        let mut empty_description = test_step("plan");
        empty_description.description = " ".to_owned();
        assert!(WorkflowGraph::new(vec![empty_description]).is_err());

        let mut multiline_description = test_step("plan");
        multiline_description.description = "one\ntwo".to_owned();
        assert!(WorkflowGraph::new(vec![multiline_description]).is_err());

        let mut trimmed_description = test_step("plan");
        trimmed_description.description = " plan ".to_owned();
        assert!(WorkflowGraph::new(vec![trimmed_description]).is_err());

        let mut empty_id = test_step("plan");
        empty_id.id.clear();
        assert!(WorkflowGraph::new(vec![empty_id]).is_err());

        let self_required =
            WorkflowGraph::new(vec![test_step_requiring("plan", vec!["plan".into()])]);
        assert!(self_required.is_err());
    }

    #[test]
    fn deserialization_rejects_invalid_graphs() {
        let step = test_step_requiring("implement", vec!["plan".into()]);
        let error = serde_json::from_value::<WorkflowGraph>(json!({
            "steps": [serde_json::to_value(step).unwrap()]
        }))
        .unwrap_err()
        .to_string();

        assert!(
            error.contains("requires missing artifact"),
            "unexpected error: {error}"
        );
    }

    #[test]
    fn descendant_ids_are_topologically_ordered_and_include_root() {
        let graph = WorkflowGraph::new(vec![
            test_step("plan"),
            mutating_test_step("implement", vec!["plan".into()]),
            test_step_requiring("tests", vec!["implement".into()]),
            test_step_requiring("review", vec!["plan".into(), "tests".into()]),
            test_step_requiring("unrelated", vec!["plan".into()]),
        ])
        .unwrap();

        assert_eq!(
            graph.descendant_step_ids_inclusive("implement").unwrap(),
            ["implement", "tests", "review"]
        );
    }

    #[test]
    fn serialization_preserves_valid_wire_shape() {
        let graph = WorkflowGraph::builder()
            .step(test_step("plan"))
            .final_step("plan")
            .build()
            .unwrap();

        let value = serde_json::to_value(&graph).unwrap();
        assert!(value.get("steps").is_some());
        assert_eq!(value["final_step"], "plan");

        let parsed: WorkflowGraph = serde_json::from_value(value).unwrap();
        assert_eq!(parsed.steps().len(), 1);
        assert_eq!(parsed.final_step_id(), Some("plan"));
        assert_eq!(
            parsed.final_step().map(|step| step.id.as_str()),
            Some("plan")
        );
    }

    #[test]
    fn missing_descendant_root_reports_error() {
        let graph = WorkflowGraph::new(vec![test_step("plan")]).unwrap();

        let error = graph
            .descendant_step_ids_inclusive("missing")
            .unwrap_err()
            .to_string();

        assert!(error.contains("missing"), "{error}");
        assert!(error.contains("workflow graph"), "{error}");
    }

    #[test]
    fn mutating_ancestor_ids_are_topologically_ordered_and_exclude_query() {
        let graph = WorkflowGraph::new(vec![
            test_step("plan"),
            mutating_test_step("implement", vec!["plan".into()]),
            test_step_requiring("tests", vec!["implement".into()]),
            mutating_test_step("git", vec!["tests".into()]),
            test_step_requiring("summary", vec!["git".into()]),
        ])
        .unwrap();

        assert_eq!(
            graph.mutating_ancestor_step_ids("summary").unwrap(),
            ["implement", "git"]
        );
        assert_eq!(
            graph.mutating_ancestor_step_ids("git").unwrap(),
            ["implement"]
        );
    }

    #[test]
    fn rejects_independent_mutating_roots() {
        let error = WorkflowGraph::new(vec![
            mutating_test_step("a", Vec::new()),
            mutating_test_step("b", Vec::new()),
        ])
        .unwrap_err()
        .to_string();

        assert!(
            error.contains("multiple independent mutating lineages"),
            "{error}"
        );
    }

    #[test]
    fn rejects_read_only_aggregation_of_independent_mutating_lineages() {
        let error = WorkflowGraph::new(vec![
            mutating_test_step("a", Vec::new()),
            mutating_test_step("b", Vec::new()),
            test_step_requiring("aggregate", vec!["a".into(), "b".into()]),
            mutating_test_step("apply", vec!["aggregate".into()]),
        ])
        .unwrap_err()
        .to_string();

        assert!(
            error.contains("step 'aggregate' inherits multiple mutating lineages"),
            "{error}"
        );
    }

    #[test]
    fn rejects_direct_mutating_multi_parent_as_transitive_lineage_error() {
        let error = WorkflowGraph::new(vec![
            mutating_test_step("a", Vec::new()),
            mutating_test_step("b", Vec::new()),
            mutating_test_step("c", vec!["a".into(), "b".into()]),
        ])
        .unwrap_err()
        .to_string();

        assert!(
            error.contains("step 'c' inherits multiple mutating lineages"),
            "{error}"
        );
    }

    #[test]
    fn allows_single_mutating_lineage_through_read_only_branches() {
        let graph = WorkflowGraph::new(vec![
            test_step("plan"),
            mutating_test_step("implement", vec!["plan".into()]),
            test_step_requiring("tests", vec!["implement".into()]),
            test_step_requiring(
                "review",
                vec!["plan".into(), "implement".into(), "tests".into()],
            ),
            mutating_test_step(
                "git",
                vec!["implement".into(), "tests".into(), "review".into()],
            ),
        ]);

        assert!(graph.is_ok());
    }

    #[test]
    fn explicit_final_step_must_cover_mutating_lineage() {
        let error = WorkflowGraph::builder()
            .steps([
                mutating_test_step("implement", Vec::new()),
                test_step("summary"),
            ])
            .final_step("summary")
            .build()
            .unwrap_err()
            .to_string();

        assert!(
            error.contains("final step 'summary' does not depend on mutating lineage"),
            "{error}"
        );
    }

    #[test]
    fn validates_step_kind_specific_errors() {
        let retired = test_step("implement").with_harness_role(HarnessRole::Fast);
        assert!(WorkflowGraph::new(vec![retired]).is_err());

        let mut empty_prompt = test_step("plan");
        empty_prompt.prompt_catalog_id.clear();
        assert!(WorkflowGraph::new(vec![empty_prompt]).is_err());

        let empty_command = Step::tool::<RunTestsResult>(
            "tests",
            ToolSpec::RunTests {
                commands: vec![Vec::new()],
            },
            Vec::new(),
            StepMode::ReadOnly,
        )
        .unwrap();
        assert!(WorkflowGraph::new(vec![empty_command]).is_err());

        let empty_arg = Step::tool::<RunTestsResult>(
            "tests",
            ToolSpec::RunTests {
                commands: vec![vec!["cargo".into(), " ".into()]],
            },
            Vec::new(),
            StepMode::ReadOnly,
        )
        .unwrap();
        assert!(WorkflowGraph::new(vec![empty_arg]).is_err());

        let empty_gate = Step::tool::<GateResult>(
            "gate",
            ToolSpec::Gate {
                artifact: " ".into(),
            },
            Vec::new(),
            StepMode::ReadOnly,
        )
        .unwrap();
        assert!(WorkflowGraph::new(vec![empty_gate]).is_err());

        let missing_gate_dependency = Step::tool::<GateResult>(
            "gate",
            ToolSpec::Gate {
                artifact: "plan".into(),
            },
            Vec::new(),
            StepMode::ReadOnly,
        )
        .unwrap();
        assert!(WorkflowGraph::new(vec![missing_gate_dependency]).is_err());

        let finalizer_missing_dependency = Step::tool::<FinalWorkflowResult>(
            "finalize",
            ToolSpec::FinalizeResult {
                patch_artifact: "patch".into(),
                commit_intent_artifact: "commit".into(),
                tests_artifact: Some("tests".into()),
                summary_artifact: Some("summary".into()),
            },
            vec!["patch".into()],
            StepMode::ReadOnly,
        )
        .unwrap();
        assert!(
            WorkflowGraph::new(vec![test_step("patch"), finalizer_missing_dependency]).is_err()
        );

        let blank_question = Step::ask_user::<GateResult>("ask", " ", Vec::new()).unwrap();
        assert!(WorkflowGraph::new(vec![blank_question]).is_err());

        assert_question_presentation_rejected(UserQuestionPresentation::Checkpoint {
            step: " ".into(),
        });
        assert_question_presentation_rejected(UserQuestionPresentation::PlanApproval {
            plan_step: " ".into(),
        });
        assert_question_presentation_rejected(UserQuestionPresentation::ReviewApproval {
            review_step: " ".into(),
        });
        assert_question_presentation_rejected(UserQuestionPresentation::Failure {
            step: " ".into(),
        });
        assert_question_presentation_rejected(UserQuestionPresentation::GitConflictResolution {
            step: " ".into(),
        });
    }

    #[test]
    fn validates_plan_approval_relationships() {
        let mut missing_plan =
            Step::ask_user::<GateResult>("approve", "approve?", Vec::new()).unwrap();
        set_question_presentation(
            &mut missing_plan,
            UserQuestionPresentation::PlanApproval {
                plan_step: "plan".into(),
            },
        );
        assert!(WorkflowGraph::new(vec![missing_plan]).is_err());

        let plan = Step::harness_markdown(
            "plan",
            HarnessKind::FakeCodex,
            "plan",
            Vec::new(),
            StepMode::ReadOnly,
            Duration::from_secs(10),
            PermissionPosture::ReadOnly,
        )
        .unwrap()
        .with_harness_role(HarnessRole::WorkflowPlan);
        let mut missing_dependency =
            Step::ask_user::<GateResult>("approve", "approve?", Vec::new()).unwrap();
        set_question_presentation(
            &mut missing_dependency,
            UserQuestionPresentation::PlanApproval {
                plan_step: "plan".into(),
            },
        );
        assert!(WorkflowGraph::new(vec![plan, missing_dependency]).is_err());

        let mut non_plan_approval =
            Step::ask_user::<GateResult>("approve", "approve?", vec!["plan".into()]).unwrap();
        set_question_presentation(
            &mut non_plan_approval,
            UserQuestionPresentation::PlanApproval {
                plan_step: "plan".into(),
            },
        );
        assert!(WorkflowGraph::new(vec![test_step("plan"), non_plan_approval]).is_err());
    }

    #[test]
    fn ask_user_presentation_references_keep_existing_validation_contract() {
        for presentation in [
            UserQuestionPresentation::Checkpoint {
                step: "missing".into(),
            },
            UserQuestionPresentation::ReviewApproval {
                review_step: "missing".into(),
            },
            UserQuestionPresentation::Failure {
                step: "missing".into(),
            },
            UserQuestionPresentation::GitConflictResolution {
                step: "missing".into(),
            },
        ] {
            let mut step = Step::ask_user::<GateResult>("ask", "continue?", Vec::new()).unwrap();
            set_question_presentation(&mut step, presentation);
            assert!(WorkflowGraph::new(vec![step]).is_ok());
        }

        let mut plan_approval =
            Step::ask_user::<GateResult>("approve", "approve?", Vec::new()).unwrap();
        set_question_presentation(
            &mut plan_approval,
            UserQuestionPresentation::PlanApproval {
                plan_step: "missing".into(),
            },
        );
        assert!(WorkflowGraph::new(vec![plan_approval]).is_err());
    }

    #[test]
    fn builder_validates_explicit_final_step() {
        let missing_final = WorkflowGraph::builder()
            .step(test_step("plan"))
            .final_step("missing")
            .build();
        assert!(missing_final.is_err());

        let non_finalizer = WorkflowGraph::builder()
            .step(mutating_test_step("implement", Vec::new()))
            .final_step("implement")
            .build();
        assert!(non_finalizer.is_ok());

        let finalizer = Step::tool::<FinalWorkflowResult>(
            "finalize",
            ToolSpec::FinalizeResult {
                patch_artifact: "collect_patch".into(),
                commit_intent_artifact: "commit_intent".into(),
                tests_artifact: None,
                summary_artifact: None,
            },
            vec!["collect_patch".into(), "commit_intent".into()],
            StepMode::ReadOnly,
        )
        .unwrap();
        let valid = WorkflowGraph::builder()
            .steps([
                mutating_test_step("implement", Vec::new()),
                Step::tool::<CollectPatchResult>(
                    "collect_patch",
                    ToolSpec::CollectPatch,
                    vec!["implement".into()],
                    StepMode::ReadOnly,
                )
                .unwrap(),
                Step::harness::<CommitIntent>(
                    "commit_intent",
                    HarnessKind::FakeCodex,
                    "commit",
                    vec!["collect_patch".into()],
                    StepMode::ReadOnly,
                    Duration::from_secs(10),
                    PermissionPosture::ReadOnly,
                )
                .unwrap(),
                finalizer,
            ])
            .final_step("finalize")
            .build();
        assert!(valid.is_ok());
    }

    #[test]
    fn rejects_path_unsafe_step_ids() {
        for id in invalid_step_id_cases() {
            let mut step = test_step("safe");
            step.id = (*id).to_owned();
            let error = WorkflowGraph::new(vec![step]).unwrap_err().to_string();
            assert!(
                error.contains("step id"),
                "unexpected error for {id:?}: {error}"
            );
        }
    }

    #[test]
    fn rejects_invalid_step_ids_in_graph_references() {
        let invalid_required = WorkflowGraph::new(vec![test_step_requiring(
            "implement",
            vec!["bad/id".into()],
        )]);
        assert!(
            invalid_required
                .unwrap_err()
                .to_string()
                .contains("step id")
        );

        let invalid_final = WorkflowGraph::builder()
            .step(test_step("plan"))
            .final_step("bad/id")
            .build();
        assert!(invalid_final.unwrap_err().to_string().contains("step id"));

        for presentation in [
            UserQuestionPresentation::Checkpoint {
                step: "bad/id".into(),
            },
            UserQuestionPresentation::PlanApproval {
                plan_step: "bad/id".into(),
            },
            UserQuestionPresentation::ReviewApproval {
                review_step: "bad/id".into(),
            },
            UserQuestionPresentation::Failure {
                step: "bad/id".into(),
            },
            UserQuestionPresentation::GitConflictResolution {
                step: "bad/id".into(),
            },
        ] {
            let mut step = Step::ask_user::<GateResult>("ask", "continue?", Vec::new()).unwrap();
            set_question_presentation(&mut step, presentation);
            assert!(
                WorkflowGraph::new(vec![step])
                    .unwrap_err()
                    .to_string()
                    .contains("step id")
            );
        }
    }

    #[test]
    fn rejects_invalid_step_ids_in_tool_artifact_references() {
        let gate = Step::tool::<GateResult>(
            "gate",
            ToolSpec::Gate {
                artifact: "bad/id".into(),
            },
            vec!["plan".into()],
            StepMode::ReadOnly,
        )
        .unwrap();
        assert!(
            WorkflowGraph::new(vec![test_step("plan"), gate])
                .unwrap_err()
                .to_string()
                .contains("step id")
        );

        let finalizer = Step::tool::<FinalWorkflowResult>(
            "finalize",
            ToolSpec::FinalizeResult {
                patch_artifact: "bad/id".into(),
                commit_intent_artifact: "commit_intent".into(),
                tests_artifact: None,
                summary_artifact: None,
            },
            vec!["collect_patch".into(), "commit_intent".into()],
            StepMode::ReadOnly,
        )
        .unwrap();
        assert!(
            WorkflowGraph::new(vec![
                test_step("collect_patch"),
                test_step("commit_intent"),
                finalizer,
            ])
            .unwrap_err()
            .to_string()
            .contains("step id")
        );

        let mut git = Step::tool::<CommitIntent>(
            "git",
            ToolSpec::Git {
                tests_step: "bad/id".into(),
                commands: Vec::new(),
            },
            vec!["tests".into()],
            StepMode::Mutating,
        )
        .unwrap();
        git.prompt_catalog_id = "workflow.plan_implement_review.git".to_owned();
        assert!(
            WorkflowGraph::new(vec![test_step("tests"), git])
                .unwrap_err()
                .to_string()
                .contains("step id")
        );
    }

    #[test]
    fn rejects_read_only_change_scope_options() {
        let step = test_step("plan").with_allow_no_changes(true);
        assert!(WorkflowGraph::new(vec![step]).is_err());

        let step = test_step("plan").with_allowed_changed_paths(["src/lib.rs".to_owned()]);
        assert!(WorkflowGraph::new(vec![step]).is_err());

        let step = mutating_test_step("implement", Vec::new())
            .with_allowed_changed_paths([" ".to_owned()]);
        assert!(WorkflowGraph::new(vec![step]).is_err());
    }

    #[test]
    fn ordering_only_dependencies_validate_order_and_round_trip_without_artifact_edges() {
        let first = test_step("first");
        let second = test_step("second").with_run_after(["first".to_owned()]);
        let graph = WorkflowGraph::new(vec![second, first]).unwrap();

        assert_eq!(graph.topological_order(), ["first", "second"]);
        assert!(graph.step("second").unwrap().required_artifacts.is_empty());
        let value = serde_json::to_value(&graph).unwrap();
        assert_eq!(value["steps"][0]["run_after"], json!(["first"]));
        let round_trip: WorkflowGraph = serde_json::from_value(value).unwrap();
        assert_eq!(round_trip.step("second").unwrap().run_after, ["first"]);
    }

    #[test]
    fn ordering_only_dependencies_reject_missing_duplicate_and_mixed_cycles() {
        let missing = test_step("second").with_run_after(["missing".to_owned()]);
        assert!(WorkflowGraph::new(vec![missing]).is_err());

        let duplicate =
            test_step("second").with_run_after(["first".to_owned(), "first".to_owned()]);
        assert!(WorkflowGraph::new(vec![test_step("first"), duplicate]).is_err());

        let first = test_step_requiring("first", vec!["second".to_owned()]);
        let second = test_step("second").with_run_after(["first".to_owned()]);
        assert!(WorkflowGraph::new(vec![first, second]).is_err());
    }

    #[test]
    fn ordering_only_dependencies_do_not_create_mutating_lineage() {
        let triage = test_step("triage");
        let implement =
            mutating_test_step("implement", Vec::new()).with_run_after(["triage".to_owned()]);
        let graph = WorkflowGraph::builder()
            .steps([triage, implement])
            .final_step("implement")
            .build()
            .unwrap();

        assert!(
            graph
                .mutating_ancestor_step_ids("implement")
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn markdown_plan_checkpoint_final_step_round_trips() {
        let plan = Step::harness_markdown(
            "plan",
            HarnessKind::FakeCodex,
            "plan",
            Vec::new(),
            StepMode::ReadOnly,
            Duration::from_secs(10),
            PermissionPosture::ReadOnly,
        )
        .unwrap()
        .with_harness_role(HarnessRole::WorkflowPlan);
        let graph = WorkflowGraph::builder()
            .step(plan)
            .final_step("plan")
            .build()
            .unwrap();

        assert_eq!(graph.final_step_id(), Some("plan"));
        assert_eq!(
            graph.final_step().and_then(Step::checkpoint_kind),
            Some(StepCheckpointKind::WorkflowPlan)
        );
        assert_eq!(
            graph.final_step().map(|step| step.artifact_format),
            Some(StepArtifactFormat::Markdown)
        );
    }
}
