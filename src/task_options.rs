use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::artifacts::{AutomationTaskSource, TaskDeliveryOptions, TaskMetadata};
use crate::harness_adapters::{ApprovalPolicy, CodexSandboxMode, CodexServiceTierOverride};
use crate::harness_config::HarnessProfile;
use crate::labels::normalize_labels;
use crate::workflows::types::{
    HarnessKind, HarnessRole, ReviewMinimum, Step, StepAutomationMode, TaskAutomationMode,
    WorkflowGraph,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RoleSelection {
    ByDifficulty,
    Manual,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StepHarnessOverride {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role_selection: Option<RoleSelection>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub follow_opencode_role: bool,
    pub harness: Option<HarnessKind>,
    pub model: Option<String>,
    pub effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codex_service_tier: Option<CodexServiceTierOverride>,
    pub codex_sandbox: Option<CodexSandboxMode>,
    pub approval_policy: Option<ApprovalPolicy>,
    pub skill: Option<StepSkillOverride>,
}

impl StepHarnessOverride {
    pub(crate) fn manual(&self) -> bool {
        self.role_selection.map_or_else(
            || self.harness.is_some() || self.model.is_some() || self.effort.is_some(),
            |mode| mode == RoleSelection::Manual,
        )
    }

    pub fn is_empty(&self) -> bool {
        self.role_selection.is_none()
            && self.harness.is_none()
            && self.model.is_none()
            && self.effort.is_none()
            && self.codex_service_tier.is_none()
            && self.codex_sandbox.is_none()
            && self.approval_policy.is_none()
            && self.skill.is_none()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum StepSkillOverride {
    None,
    Skill(String),
}

fn step_map<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
    d: D,
) -> std::result::Result<BTreeMap<String, T>, D::Error> {
    let map = BTreeMap::<String, T>::deserialize(d)?;
    if map.contains_key("checks") {
        return Err(serde::de::Error::custom(
            "unsupported step identifier checks",
        ));
    }
    Ok(map)
}

fn default_plan_classification_enabled() -> bool {
    true
}

fn default_plan_labeling_enabled() -> bool {
    true
}

fn default_pr_ui_preview() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskOptions {
    #[serde(
        default = "LaunchOrigin::legacy",
        skip_serializing_if = "LaunchOrigin::is_legacy"
    )]
    pub(crate) launch_origin: LaunchOrigin,
    #[serde(
        default,
        deserialize_with = "step_map",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    pub(crate) approved_models: BTreeMap<String, ()>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) unpinned_implement_effort: bool,
    #[serde(
        default,
        deserialize_with = "step_map",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    pub(crate) repair_models: BTreeMap<String, RepairModel>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) diagnostic: Option<crate::diagnostic::Origin>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) explain_diagnostic: bool,
    #[serde(default)]
    pub(crate) max_auto_reworks: crate::harness_config::AutoReviewReworks,
    #[serde(default)]
    pub(crate) review_rework_effort: crate::harness_config::ReviewReworkEffort,
    #[serde(default = "legacy_review_minimum")]
    pub(crate) review_minimum: ReviewMinimum,
    #[serde(default)]
    pub(crate) replan_minimum: crate::harness_config::RefactorMinimum,
    #[serde(default)]
    pub(crate) refactor_minimum: crate::harness_config::RefactorMinimum,
    #[serde(default)]
    pub(crate) subtasks_minimum: crate::harness_config::RefactorMinimum,
    #[serde(default = "default_plan_classification_enabled")]
    pub(crate) plan_classification_enabled: bool,
    #[serde(default = "default_plan_labeling_enabled")]
    pub(crate) plan_labeling_enabled: bool,
    #[serde(default = "default_pr_ui_preview")]
    pub(crate) pr_ui_preview: bool,
    #[serde(
        default,
        skip_serializing_if = "crate::harness_config::ModelQuestionMode::is_wait_for_user"
    )]
    pub(crate) question_auto_answer: crate::harness_config::ModelQuestionMode,
    #[serde(default)]
    pub(crate) refactor_override: Option<bool>,
    #[serde(deserialize_with = "step_map")]
    step_harness_overrides: BTreeMap<String, StepHarnessOverride>,
    #[serde(deserialize_with = "step_map")]
    step_automation_overrides: BTreeMap<String, StepAutomationMode>,
    #[serde(deserialize_with = "step_map")]
    run_test_commands: BTreeMap<String, Vec<Vec<String>>>,
    role_overrides: BTreeMap<HarnessRole, HarnessProfile>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) profile_approvals: BTreeMap<HarnessRole, Option<ApprovalPolicy>>,
    automation: TaskAutomationMode,
    serial: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    depends_on: Vec<Uuid>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    labels: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    tracker_source: Option<crate::connectors::TrackerItemSource>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    github_source: Option<crate::github::GitHubTaskSource>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    automation_source: Option<AutomationTaskSource>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    git_delivery: Option<TaskDeliveryOptions>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) skip_tracker_creation: bool,
}

impl Default for TaskOptions {
    fn default() -> Self {
        Self {
            launch_origin: LaunchOrigin::default(),
            approved_models: BTreeMap::new(),
            unpinned_implement_effort: false,
            repair_models: BTreeMap::new(),
            diagnostic: None,
            explain_diagnostic: false,
            max_auto_reworks: crate::harness_config::AutoReviewReworks::default(),
            review_rework_effort: crate::harness_config::ReviewReworkEffort::default(),
            review_minimum: ReviewMinimum::default(),
            replan_minimum: crate::harness_config::RefactorMinimum::default(),
            refactor_minimum: crate::harness_config::RefactorMinimum::default(),
            subtasks_minimum: crate::harness_config::RefactorMinimum::default(),
            plan_classification_enabled: default_plan_classification_enabled(),
            plan_labeling_enabled: default_plan_labeling_enabled(),
            pr_ui_preview: default_pr_ui_preview(),
            question_auto_answer: crate::harness_config::ModelQuestionMode::default(),
            refactor_override: None,
            step_harness_overrides: BTreeMap::new(),
            step_automation_overrides: BTreeMap::new(),
            run_test_commands: BTreeMap::new(),
            role_overrides: BTreeMap::new(),
            profile_approvals: BTreeMap::new(),
            automation: TaskAutomationMode::default(),
            serial: false,
            depends_on: Vec::new(),
            labels: Vec::new(),
            tracker_source: None,
            github_source: None,
            automation_source: None,
            git_delivery: None,
            skip_tracker_creation: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RepairModel {
    pub harness: HarnessKind,
    pub model: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub(crate) enum LaunchOrigin {
    Diagram,
    Backlog,
    #[default]
    Independent,
    #[serde(skip)]
    Legacy,
}

impl LaunchOrigin {
    fn legacy() -> Self {
        Self::Legacy
    }
    fn is_legacy(&self) -> bool {
        *self == Self::Legacy
    }
}

fn legacy_review_minimum() -> ReviewMinimum {
    ReviewMinimum::Low
}

pub(crate) fn review_minimum(metadata: &TaskMetadata) -> ReviewMinimum {
    metadata
        .runtime_options
        .as_ref()
        .map_or_else(legacy_review_minimum, |options| options.review_minimum)
}

/// Disabled applies only to the built-in Plan → Implement → Review → Git
/// Review step, never to work from another workflow or a custom graph step.
pub(crate) fn builtin_review_step_disabled(
    workflow_id: &str,
    step_id: &str,
    minimum: ReviewMinimum,
) -> bool {
    workflow_id == crate::workflows::PLAN_IMPLEMENT_REVIEW_WORKFLOW_ID
        && step_id == "review"
        && minimum.is_disabled()
}

pub(crate) fn disabled_builtin_review(metadata: &TaskMetadata, step_id: &str) -> bool {
    builtin_review_step_disabled(&metadata.workflow_id, step_id, review_minimum(metadata))
}

impl TaskOptions {
    pub(crate) fn diagram(mut self) -> Self {
        self.launch_origin = LaunchOrigin::Diagram;
        self
    }

    fn diagram_owned(&self, workflow: &str, id: &str) -> bool {
        if self.diagnostic.is_some() || self.automation_source.is_some() {
            return false;
        }
        let composer = workflow == crate::workflows::PLAN_IMPLEMENT_REVIEW_WORKFLOW_ID
            && matches!(id, "implement" | "review");
        match self.launch_origin {
            LaunchOrigin::Diagram => true,
            LaunchOrigin::Backlog => !composer,
            LaunchOrigin::Independent => false,
            LaunchOrigin::Legacy => {
                !composer
                    && self.github_source.is_none()
                    && self.tracker_source.is_none()
                    && self.role_overrides.is_empty()
                    && (!self.step_automation_overrides.is_empty()
                        || !self.run_test_commands.is_empty())
                    && !self
                        .harness_override_for_step(id)
                        .is_some_and(|o| o.role_selection == Some(RoleSelection::Manual))
            }
        }
    }

    pub(crate) fn effective(
        &self,
        base: &camino::Utf8Path,
        workflow: &str,
    ) -> anyhow::Result<Self> {
        use anyhow::Context;
        if !self.diagram_owned(workflow, "") {
            return Ok(self.clone());
        }
        let doc = crate::runtime_config::tui_document::read_strict(base)
            .with_context(|| format!("Check workflow_overrides in {base}/.forgra/tui.json"))?;
        Ok(self.with_diagram(workflow, doc.as_ref().map(|d| &d.workflow_overrides)))
    }

    pub(crate) fn with_diagram(
        &self,
        workflow: &str,
        diagram: Option<&crate::runtime_config::tui_document::ValidatedWorkflowOverrides>,
    ) -> Self {
        let mut result = self.clone();
        let nodes = diagram.and_then(|d| d.get(workflow));
        for id in self
            .step_harness_overrides
            .keys()
            .chain(nodes.into_iter().flat_map(|n| n.keys()))
        {
            if !self.diagram_owned(workflow, id) {
                continue;
            }
            let current = nodes.and_then(|n| n.get(id));
            let node = result.step_harness_overrides.entry(id.clone()).or_default();
            if !self.approved_models.contains_key(id) {
                node.role_selection = current.and_then(|n| n.role_selection);
                node.follow_opencode_role = current.is_some_and(|n| n.follow_opencode_role);
                node.harness = current.and_then(|n| n.harness);
                node.model = current.and_then(|n| n.model.clone());
                node.effort = current.and_then(|n| n.effort.clone());
            }
            node.codex_service_tier = current.and_then(|n| n.codex_service_tier);
        }
        result
            .step_harness_overrides
            .retain(|_, n| !n.is_empty() || n.follow_opencode_role);
        result
    }

    pub(crate) fn refactor_enabled(&self, tier: Option<crate::artifacts::Difficulty>) -> bool {
        self.refactor_minimum != crate::harness_config::RefactorMinimum::Disabled
            && self.refactor_override.unwrap_or_else(|| {
                self.refactor_minimum
                    .allows(tier.unwrap_or(crate::artifacts::Difficulty::XHigh))
            })
    }
    pub(crate) fn restore_launch_options(&mut self, saved: Self) {
        // A caller may supply automation for a step with no saved decision.
        // Existing decisions and all other fields belong to the locked record.
        let caller = std::mem::replace(self, saved);
        for (step, mode) in caller.step_automation_overrides {
            self.step_automation_overrides.entry(step).or_insert(mode);
        }
    }

    pub(crate) fn normalize_fresh_planning_automation(
        &mut self,
        workflow_id: &str,
        graph: &WorkflowGraph,
    ) {
        if workflow_id == crate::workflows::PLAN_IMPLEMENT_REVIEW_WORKFLOW_ID
            && graph.step("replan").is_some()
            && self.step_automation_override("plan") == Some(StepAutomationMode::Automatic)
        {
            self.step_automation_overrides
                .entry("replan".to_owned())
                .or_insert(StepAutomationMode::Manual);
        }
    }

    pub(crate) fn restore_review_settings(&mut self, metadata: &TaskMetadata) {
        let saved = metadata.runtime_options.as_ref();
        self.review_minimum = review_minimum(metadata);
        if let Some(saved) = saved {
            self.replan_minimum = saved.replan_minimum;
            self.refactor_minimum = saved.refactor_minimum;
            self.subtasks_minimum = saved.subtasks_minimum;
            self.plan_classification_enabled = saved.plan_classification_enabled;
            self.plan_labeling_enabled = saved.plan_labeling_enabled;
            self.refactor_override = saved.refactor_override;
        }
        self.pr_ui_preview = saved.map_or_else(default_pr_ui_preview, |o| o.pr_ui_preview);
        self.review_rework_effort = saved.map(|o| o.review_rework_effort).unwrap_or_default();
        self.max_auto_reworks = saved.map(|o| o.max_auto_reworks).unwrap_or_default();
        self.question_auto_answer = saved.map(|o| o.question_auto_answer).unwrap_or_default();
    }

    pub fn with_pr_ui_preview(mut self, enabled: bool) -> Self {
        self.pr_ui_preview = enabled;
        self
    }

    pub fn pr_ui_preview(&self) -> bool {
        self.pr_ui_preview
    }

    pub(crate) fn for_diagnostic(origin: crate::diagnostic::Origin) -> Self {
        Self {
            diagnostic: Some(origin),
            explain_diagnostic: true,
            automation: TaskAutomationMode::Automatic,
            ..Self::default()
        }
    }

    pub(crate) fn uses_explain(&self) -> bool {
        self.diagnostic.is_some() && self.explain_diagnostic
    }

    pub(crate) fn plan_child(&self, previous: Option<Uuid>) -> Self {
        let mut options = self.clone();
        options.depends_on.extend(previous);
        options.refactor_override = None;
        options.git_delivery = None;
        options.tracker_source = None;
        options.github_source = None;
        options.skip_tracker_creation = true;
        options.automation_source = None;
        options.diagnostic = None;
        options.explain_diagnostic = false;
        options.repair_models.clear();
        options
    }

    pub fn serial() -> Self {
        Self::default().with_serial(true)
    }

    pub fn with_step_harness_overrides(
        overrides: impl IntoIterator<Item = (String, StepHarnessOverride)>,
    ) -> Self {
        Self::from_parts(overrides, [], [])
    }

    pub fn with_run_test_commands(
        commands: impl IntoIterator<Item = (String, Vec<Vec<String>>)>,
    ) -> Self {
        Self::from_parts([], commands, [])
    }

    pub fn with_role_overrides(
        overrides: impl IntoIterator<Item = (HarnessRole, HarnessProfile)>,
    ) -> Self {
        Self::from_parts([], [], overrides)
    }

    pub fn with_runtime_overrides(
        step_overrides: impl IntoIterator<Item = (String, StepHarnessOverride)>,
        run_test_commands: impl IntoIterator<Item = (String, Vec<Vec<String>>)>,
        role_overrides: impl IntoIterator<Item = (HarnessRole, HarnessProfile)>,
    ) -> Self {
        Self::from_parts(step_overrides, run_test_commands, role_overrides)
    }

    pub(crate) fn with_step_harness_override(
        mut self,
        step_id: String,
        override_: StepHarnessOverride,
    ) -> Self {
        if override_.is_empty() {
            self.step_harness_overrides.remove(&step_id);
        } else {
            self.step_harness_overrides.insert(step_id, override_);
        }
        self
    }

    pub fn with_automation(mut self, automation: TaskAutomationMode) -> Self {
        self.automation = automation;
        self
    }

    pub fn with_step_automation_overrides(
        mut self,
        overrides: impl IntoIterator<Item = (String, StepAutomationMode)>,
    ) -> Self {
        self.step_automation_overrides = overrides.into_iter().collect();
        self
    }

    pub fn with_serial(mut self, serial: bool) -> Self {
        self.serial = serial;
        self
    }

    pub fn with_depends_on(mut self, depends_on: impl IntoIterator<Item = Uuid>) -> Self {
        self.depends_on = depends_on.into_iter().collect();
        self
    }

    pub fn with_labels(mut self, labels: impl IntoIterator<Item = String>) -> Self {
        self.labels = labels.into_iter().collect();
        self
    }

    pub fn with_tracker_source(mut self, source: crate::connectors::TrackerItemSource) -> Self {
        self.tracker_source = Some(source);
        self
    }

    pub fn with_github_source(mut self, source: crate::github::GitHubTaskSource) -> Self {
        if self.tracker_source.is_none() {
            self.tracker_source = Some(
                crate::connectors::TrackerItemSource::from_default_github_task_source(&source),
            );
        }
        self.github_source = Some(source);
        self
    }

    pub fn with_automation_source(mut self, source: AutomationTaskSource) -> Self {
        self.automation_source = Some(source);
        self
    }

    pub fn with_git_delivery(mut self, delivery: TaskDeliveryOptions) -> Self {
        self.git_delivery = Some(delivery.normalized());
        self
    }

    pub fn with_skip_tracker_creation(mut self, skip: bool) -> Self {
        self.skip_tracker_creation = skip;
        self
    }

    fn from_parts(
        step_overrides: impl IntoIterator<Item = (String, StepHarnessOverride)>,
        run_test_commands: impl IntoIterator<Item = (String, Vec<Vec<String>>)>,
        role_overrides: impl IntoIterator<Item = (HarnessRole, HarnessProfile)>,
    ) -> Self {
        let mut options = Self::default();
        let step_harness_overrides: BTreeMap<String, StepHarnessOverride> = step_overrides
            .into_iter()
            .filter(|(_, override_config)| !override_config.is_empty())
            .collect();
        if !step_harness_overrides.is_empty() {
            options.step_harness_overrides = step_harness_overrides;
        }
        let run_test_commands: BTreeMap<String, Vec<Vec<String>>> =
            run_test_commands.into_iter().collect();
        if !run_test_commands.is_empty() {
            options.run_test_commands = run_test_commands;
        }
        let role_overrides: BTreeMap<HarnessRole, HarnessProfile> =
            role_overrides.into_iter().collect();
        if !role_overrides.is_empty() {
            options.role_overrides = role_overrides;
        }
        options
    }

    pub(crate) fn without_composer_role_selections(mut self, workflow: &str) -> Self {
        self.launch_origin = LaunchOrigin::Backlog;
        if workflow == crate::workflows::PLAN_IMPLEMENT_REVIEW_WORKFLOW_ID {
            self.step_harness_overrides.retain(|id, node| {
                if matches!(id.as_str(), "implement" | "review") {
                    node.role_selection = None;
                    node.follow_opencode_role = false;
                    node.harness = None;
                    node.model = None;
                    node.effort = None;
                    node.codex_service_tier = None;
                    node.approval_policy = None;
                }
                !node.is_empty()
            });
        }
        self
    }

    pub fn harness_override_for_step(&self, step_id: &str) -> Option<&StepHarnessOverride> {
        self.step_harness_overrides
            .get(crate::artifacts::configuration_id(step_id))
    }

    pub(crate) fn requires_acp_marker(&self) -> bool {
        self.uses_provider(HarnessKind::requires_acp_marker)
    }

    pub(crate) fn uses_provider(&self, matches_provider: fn(HarnessKind) -> bool) -> bool {
        self.repair_models
            .values()
            .any(|m| matches_provider(m.harness))
            || self
                .step_harness_overrides
                .values()
                .any(|override_| override_.harness.is_some_and(matches_provider))
            || self
                .role_overrides
                .values()
                .any(|profile| matches_provider(profile.harness))
    }

    pub fn run_test_commands_for_step(&self, step_id: &str) -> Option<&[Vec<String>]> {
        self.run_test_commands.get(step_id).map(Vec::as_slice)
    }

    pub fn role_override(&self, role: HarnessRole) -> Option<&HarnessProfile> {
        self.role_overrides.get(&role)
    }

    pub fn automation(&self) -> TaskAutomationMode {
        self.automation
    }

    pub fn step_automation_override(&self, step_id: &str) -> Option<StepAutomationMode> {
        self.step_automation_overrides
            .get(crate::artifacts::configuration_id(step_id))
            .copied()
    }

    pub fn is_serial(&self) -> bool {
        self.serial
    }

    pub fn depends_on(&self) -> &[Uuid] {
        &self.depends_on
    }

    pub fn labels(&self) -> &[String] {
        &self.labels
    }

    pub fn tracker_source(&self) -> Option<&crate::connectors::TrackerItemSource> {
        self.tracker_source.as_ref()
    }

    pub fn tracker_source_cloned(&self) -> Option<crate::connectors::TrackerItemSource> {
        self.tracker_source.clone()
    }

    pub fn github_source(&self) -> Option<&crate::github::GitHubTaskSource> {
        self.github_source.as_ref()
    }

    pub fn automation_source(&self) -> Option<&AutomationTaskSource> {
        self.automation_source.as_ref()
    }

    pub fn git_delivery(&self) -> Option<&TaskDeliveryOptions> {
        self.git_delivery.as_ref()
    }

    pub fn skip_tracker_creation(&self) -> bool {
        self.skip_tracker_creation
    }

    pub fn resolved_step_automation(&self, step: &Step) -> StepAutomationMode {
        let configured = self
            .step_automation_override(&step.id)
            .unwrap_or(step.automation);
        match self.automation {
            TaskAutomationMode::Default => configured,
            TaskAutomationMode::Manual => StepAutomationMode::Manual,
            TaskAutomationMode::Automatic => StepAutomationMode::Automatic,
        }
    }

    pub fn apply_to_fresh_metadata(&self, metadata: &mut TaskMetadata) -> anyhow::Result<()> {
        metadata.runtime_options = Some(self.clone());
        metadata.depends_on = self.depends_on().to_vec();
        metadata.labels = normalize_labels(self.labels().iter().map(String::as_str))?;
        metadata.tracker_source = self.tracker_source_cloned();
        if let Some(source) = metadata.tracker_source.as_ref()
            && source.locally_created
        {
            crate::connectors::merge_labels_case_insensitively(
                &mut metadata.labels,
                &source.labels,
            );
        }
        metadata.github_source = self.github_source().cloned();
        metadata.automation_source = self.automation_source().cloned();
        metadata.git_delivery = self.git_delivery().copied();
        metadata.serial = self.is_serial();
        Ok(())
    }
}

pub(crate) fn normalized_saved_options(metadata: &TaskMetadata) -> Option<TaskOptions> {
    let mut options = metadata.runtime_options.clone()?;
    if metadata.workflow_id == crate::workflows::PLAN_IMPLEMENT_REVIEW_WORKFLOW_ID
        && metadata.has_replan()
    {
        // Pin the inferred independent ownership before adding the first
        // override. An explicitly saved Manual Replan signals diagram ownership.
        if options.launch_origin == LaunchOrigin::Legacy
            && options.step_automation_overrides.is_empty()
            && options.run_test_commands.is_empty()
        {
            options.launch_origin = LaunchOrigin::Independent;
        }
        let derived = options
            .step_automation_override("plan")
            .unwrap_or(StepAutomationMode::Manual);
        options
            .step_automation_overrides
            .entry("replan".to_owned())
            .or_insert(derived);
    }
    Some(options)
}

pub fn restore_task_options(metadata: &TaskMetadata) -> TaskOptions {
    normalized_saved_options(metadata).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::artifacts::{TaskDeliveryBranchMode, TaskKind};
    use crate::connectors::{TrackerItemSource, TrackerProvider};
    use crate::github::{GitHubRepo, GitHubTaskSource};
    use crate::workflows::types::{GateResult, PermissionPosture, StepMode};

    #[test]
    fn diagram_attempt_origin_and_approval_are_sparse_and_validated() {
        let mut options = TaskOptions::default().diagram().with_step_harness_override(
            "implement".into(),
            StepHarnessOverride {
                model: Some("approved".into()),
                ..Default::default()
            },
        );
        options.approved_models.insert("implement".into(), ());
        let mut json = serde_json::to_value(&options).unwrap();
        assert_eq!(
            serde_json::from_value::<TaskOptions>(json.clone()).unwrap(),
            options
        );
        let mut legacy = json.clone();
        legacy.as_object_mut().unwrap().remove("launch_origin");
        let legacy: TaskOptions = serde_json::from_value(legacy).unwrap();
        assert_eq!(legacy.launch_origin, LaunchOrigin::Legacy);
        assert!(
            serde_json::to_value(legacy)
                .unwrap()
                .get("launch_origin")
                .is_none()
        );
        json["approved_models"]["checks"] = serde_json::Value::Null;
        assert!(serde_json::from_value::<TaskOptions>(json).is_err());
        let workflow = crate::workflows::PLAN_IMPLEMENT_REVIEW_WORKFLOW_ID;
        assert_eq!(options.with_diagram(workflow, None), options);
        options.approved_models.clear();
        assert!(
            options
                .with_diagram(workflow, None)
                .harness_override_for_step("implement")
                .is_none()
        );
        let backlog = options.without_composer_role_selections(workflow);
        assert!(!backlog.diagram_owned(workflow, "implement"));
        assert!(!backlog.diagram_owned(workflow, "review"));
        assert!(backlog.diagram_owned(workflow, "git"));
    }

    #[test]
    fn pr_ui_preview_defaults_true_legacy_and_restores() {
        assert!(TaskOptions::default().pr_ui_preview);
        assert!(TaskOptions::default().pr_ui_preview());
        // Legacy serialized options without the key default to true.
        let mut json =
            serde_json::to_value(TaskOptions::default().with_pr_ui_preview(false)).unwrap();
        assert_eq!(json["pr_ui_preview"], false);
        json.as_object_mut().unwrap().remove("pr_ui_preview");
        let legacy: TaskOptions = serde_json::from_value(json).unwrap();
        assert!(legacy.pr_ui_preview);
        // Explicit false round-trips and is preserved for plan children.
        let disabled = TaskOptions::default().with_pr_ui_preview(false);
        assert!(!disabled.plan_child(None).pr_ui_preview);
        // restore_review_settings: saved false wins, absent saved defaults true.
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let mut metadata =
            TaskMetadata::new("plan_implement_review", root, None, TaskKind::Workflow, 1);
        let mut options = TaskOptions::default().with_pr_ui_preview(false);
        options.restore_review_settings(&metadata);
        assert!(
            options.pr_ui_preview,
            "legacy task without saved options defaults on"
        );
        metadata.runtime_options = Some(TaskOptions::default().with_pr_ui_preview(false));
        let mut options = TaskOptions::default();
        options.restore_review_settings(&metadata);
        assert!(!options.pr_ui_preview);
    }

    #[test]
    fn copilot_and_opencode_repair_models_require_acp_marker() {
        let mut options = TaskOptions::default();
        for (harness, required) in [
            (HarnessKind::Antigravity, false),
            (HarnessKind::OpenCode, true),
            (HarnessKind::Copilot, true),
            (HarnessKind::FakeCopilot, true),
        ] {
            options.repair_models.insert(
                "implement".into(),
                RepairModel {
                    harness,
                    model: "example".into(),
                },
            );
            assert_eq!(options.requires_acp_marker(), required);
        }
    }

    #[test]
    fn repair_models_reject_retired_step_ids() {
        let mut options = TaskOptions::default();
        options.repair_models.insert(
            "implement".into(),
            RepairModel {
                harness: HarnessKind::Codex,
                model: "example".into(),
            },
        );
        let mut value = serde_json::to_value(&options).unwrap();
        assert_eq!(
            serde_json::from_value::<TaskOptions>(value.clone()).unwrap(),
            options
        );
        value["repair_models"]["checks"] = value["repair_models"]["implement"].clone();
        assert!(serde_json::from_value::<TaskOptions>(value).is_err());
    }

    #[test]
    fn skip_tracker_creation_defaults_false_omits_round_trips_and_sets_on_plan_child() {
        let default = TaskOptions::default();
        assert!(!default.skip_tracker_creation());
        let default_json = serde_json::to_value(&default).unwrap();
        assert!(
            default_json.get("skip_tracker_creation").is_none(),
            "{default_json}"
        );
        let legacy: TaskOptions = serde_json::from_value(default_json).unwrap();
        assert!(!legacy.skip_tracker_creation());

        let skipped = TaskOptions::default().with_skip_tracker_creation(true);
        assert!(skipped.skip_tracker_creation());
        let skipped_json = serde_json::to_value(&skipped).unwrap();
        assert_eq!(
            skipped_json["skip_tracker_creation"],
            serde_json::json!(true)
        );
        let round_tripped: TaskOptions = serde_json::from_value(skipped_json).unwrap();
        assert!(round_tripped.skip_tracker_creation());

        // Plan children defensively skip tracker creation even when parent does not.
        assert!(default.plan_child(None).skip_tracker_creation());

        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let mut metadata =
            TaskMetadata::new("plan_implement_review", root, None, TaskKind::Workflow, 1);
        skipped.apply_to_fresh_metadata(&mut metadata).unwrap();
        assert!(restore_task_options(&metadata).skip_tracker_creation());
    }

    #[test]
    fn github_source_preserves_existing_tracker_source() {
        let tracker_source = TrackerItemSource {
            connector_id: Some("github-secondary".to_owned()),
            provider: TrackerProvider::GitHub,
            remote_id: "123".to_owned(),
            remote_key: "42".to_owned(),
            url: "https://github.com/owner/repo/issues/42".to_owned(),
            original_labels: Vec::new(),
            labels: Vec::new(),
            label_colors: Default::default(),
            remote_status: None,
            remote_assignees: Vec::new(),
            locally_created: false,
        };
        let github_source = GitHubTaskSource {
            repo: GitHubRepo::parse("owner/repo").unwrap(),
            issue_id: 123,
            issue_number: 42,
            issue_url: "https://github.com/owner/repo/issues/42".to_owned(),
            original_labels: Vec::new(),
            labels: Vec::new(),
            label_colors: Default::default(),
        };

        let options = TaskOptions::default()
            .with_tracker_source(tracker_source.clone())
            .with_github_source(github_source);

        assert_eq!(options.tracker_source(), Some(&tracker_source));
    }

    #[test]
    fn runtime_overrides_filter_empty_step_harness_overrides() {
        let empty_override = StepHarnessOverride::default();
        let model_override = StepHarnessOverride {
            model: Some("gpt-5".to_owned()),
            ..StepHarnessOverride::default()
        };

        let options = TaskOptions::with_runtime_overrides(
            [
                ("empty".to_owned(), empty_override),
                ("model".to_owned(), model_override.clone()),
            ],
            [],
            [],
        );

        assert!(options.harness_override_for_step("empty").is_none());
        assert_eq!(
            options.harness_override_for_step("model"),
            Some(&model_override)
        );
    }

    #[test]
    fn service_tier_override_is_optional_and_round_trips() {
        let options = TaskOptions::with_step_harness_overrides([(
            "plan".to_owned(),
            StepHarnessOverride {
                codex_service_tier: Some(CodexServiceTierOverride::Fast),
                ..StepHarnessOverride::default()
            },
        )]);
        let value = serde_json::to_value(&options).unwrap();
        let restored: TaskOptions = serde_json::from_value(value).unwrap();
        assert_eq!(
            restored
                .harness_override_for_step("plan")
                .and_then(|override_config| override_config.codex_service_tier),
            Some(CodexServiceTierOverride::Fast)
        );

        let sparse: StepHarnessOverride = serde_json::from_value(serde_json::json!({
            "harness": null,
            "model": null,
            "effort": null,
            "codex_sandbox": null,
            "approval_policy": null,
            "skill": null
        }))
        .unwrap();
        assert_eq!(sparse.codex_service_tier, None);
    }

    #[test]
    fn missing_serial_setting_is_rejected() {
        let mut value = serde_json::to_value(TaskOptions::default()).unwrap();
        value.as_object_mut().unwrap().remove("serial");
        assert!(serde_json::from_value::<TaskOptions>(value).is_err());
    }

    #[test]
    fn github_source_alone_does_not_identify_a_tracker() {
        let github_source = GitHubTaskSource {
            repo: GitHubRepo::parse("owner/repo").unwrap(),
            issue_id: 123,
            issue_number: 42,
            issue_url: "https://github.com/owner/repo/issues/42".to_owned(),
            original_labels: vec!["bug".to_owned()],
            labels: vec!["bug".to_owned()],
            label_colors: Default::default(),
        };

        let options = TaskOptions {
            github_source: Some(github_source.clone()),
            ..TaskOptions::default()
        };
        assert!(options.tracker_source_cloned().is_none());
    }

    #[test]
    fn apply_to_fresh_metadata_projects_runtime_fields() {
        let dependency = Uuid::new_v4();
        let github_source = GitHubTaskSource {
            repo: GitHubRepo::parse("owner/repo").unwrap(),
            issue_id: 456,
            issue_number: 99,
            issue_url: "https://github.com/owner/repo/issues/99".to_owned(),
            original_labels: Vec::new(),
            labels: Vec::new(),
            label_colors: Default::default(),
        };
        let delivery = TaskDeliveryOptions {
            branch_mode: TaskDeliveryBranchMode::CurrentBranch,
            push: false,
            pull_request: true,
        };
        let options = TaskOptions::default()
            .with_depends_on([dependency])
            .with_labels([
                " review ".to_owned(),
                "#Blocked".to_owned(),
                "REVIEW".to_owned(),
            ])
            .with_github_source(github_source.clone())
            .with_git_delivery(delivery)
            .with_serial(true);
        let mut metadata = TaskMetadata::new(
            "workflow",
            camino::Utf8PathBuf::from("."),
            None,
            TaskKind::Workflow,
            1,
        );

        options.apply_to_fresh_metadata(&mut metadata).unwrap();

        assert_eq!(metadata.runtime_options, Some(options.clone()));
        assert_eq!(metadata.depends_on, vec![dependency]);
        assert_eq!(metadata.labels, vec!["review", "Blocked"]);
        assert_eq!(
            metadata.tracker_source,
            Some(
                crate::connectors::TrackerItemSource::from_default_github_task_source(
                    &github_source
                )
            )
        );
        assert_eq!(metadata.github_source, Some(github_source));
        assert_eq!(
            metadata.git_delivery,
            Some(TaskDeliveryOptions::pull_request())
        );
        assert!(metadata.serial);
    }

    #[test]
    fn resolved_step_automation_applies_task_and_step_overrides() {
        let step = Step::harness::<GateResult>(
            "plan",
            HarnessKind::FakeCodex,
            "test",
            Vec::new(),
            StepMode::ReadOnly,
            std::time::Duration::from_secs(1),
            PermissionPosture::ReadOnly,
        )
        .unwrap()
        .with_automation(StepAutomationMode::Manual);

        assert_eq!(
            TaskOptions::default().resolved_step_automation(&step),
            StepAutomationMode::Manual
        );
        assert_eq!(
            TaskOptions::default()
                .with_step_automation_overrides([(
                    "plan".to_owned(),
                    StepAutomationMode::Automatic
                )])
                .resolved_step_automation(&step),
            StepAutomationMode::Automatic
        );
        assert_eq!(
            TaskOptions::default()
                .with_automation(TaskAutomationMode::Manual)
                .with_step_automation_overrides([(
                    "plan".to_owned(),
                    StepAutomationMode::Automatic
                )])
                .resolved_step_automation(&step),
            StepAutomationMode::Manual
        );
        assert_eq!(
            TaskOptions::default()
                .with_automation(TaskAutomationMode::Automatic)
                .resolved_step_automation(&step),
            StepAutomationMode::Automatic
        );
    }

    fn planning_graph() -> WorkflowGraph {
        use crate::workflows::types::WorkflowInput;

        crate::workflows::built_in_registry()
            .unwrap()
            .require(crate::workflows::PLAN_IMPLEMENT_REVIEW_WORKFLOW_ID)
            .unwrap()
            .graph(&WorkflowInput {
                user_prompt: "plan".to_owned(),
                target: camino::Utf8PathBuf::from("."),
                input: None,
                image_attachments: Vec::new(),
            })
            .unwrap()
    }

    #[test]
    fn plan_and_replan_automation_resolve_independently() {
        let graph = planning_graph();
        let plan = graph.step("plan").unwrap();
        let replan = graph.step("replan").unwrap();

        let missing = TaskOptions::default();
        assert_eq!(missing.step_automation_override("plan"), None);
        assert_eq!(missing.step_automation_override("replan"), None);
        assert_eq!(
            missing.resolved_step_automation(plan),
            StepAutomationMode::Manual
        );
        assert_eq!(
            missing.resolved_step_automation(replan),
            StepAutomationMode::Manual
        );

        let explicit_manual = TaskOptions::default()
            .with_step_automation_overrides([("replan".to_owned(), StepAutomationMode::Manual)]);
        assert_eq!(
            explicit_manual.step_automation_override("replan"),
            Some(StepAutomationMode::Manual)
        );
        assert_eq!(
            explicit_manual.resolved_step_automation(replan),
            StepAutomationMode::Manual
        );

        let plan_auto = TaskOptions::default()
            .with_step_automation_overrides([("plan".to_owned(), StepAutomationMode::Automatic)]);
        assert_eq!(
            plan_auto.resolved_step_automation(plan),
            StepAutomationMode::Automatic
        );
        assert_eq!(
            plan_auto.resolved_step_automation(replan),
            StepAutomationMode::Manual
        );
        assert_eq!(plan_auto.step_automation_override("replan"), None);

        let replan_auto = TaskOptions::default()
            .with_step_automation_overrides([("replan".to_owned(), StepAutomationMode::Automatic)]);
        assert_eq!(
            replan_auto.resolved_step_automation(plan),
            StepAutomationMode::Manual
        );
        assert_eq!(
            replan_auto.resolved_step_automation(replan),
            StepAutomationMode::Automatic
        );

        let both_auto = TaskOptions::default().with_step_automation_overrides([
            ("plan".to_owned(), StepAutomationMode::Automatic),
            ("replan".to_owned(), StepAutomationMode::Automatic),
        ]);
        let forced_manual = both_auto
            .clone()
            .with_automation(TaskAutomationMode::Manual);
        assert_eq!(
            forced_manual.resolved_step_automation(plan),
            StepAutomationMode::Manual
        );
        assert_eq!(
            forced_manual.resolved_step_automation(replan),
            StepAutomationMode::Manual
        );
        assert_eq!(
            forced_manual.step_automation_override("plan"),
            Some(StepAutomationMode::Automatic)
        );
        assert_eq!(
            forced_manual.step_automation_override("replan"),
            Some(StepAutomationMode::Automatic)
        );

        let forced_auto = TaskOptions::default().with_automation(TaskAutomationMode::Automatic);
        assert_eq!(
            forced_auto.resolved_step_automation(plan),
            StepAutomationMode::Automatic
        );
        assert_eq!(
            forced_auto.resolved_step_automation(replan),
            StepAutomationMode::Automatic
        );
        assert_eq!(forced_auto.step_automation_override("plan"), None);
        assert_eq!(forced_auto.step_automation_override("replan"), None);

        let mut rework = graph.step("implement").unwrap().clone();
        rework.id = "rework-1".into();
        let implement_auto = TaskOptions::default().with_step_automation_overrides([(
            "implement".to_owned(),
            StepAutomationMode::Automatic,
        )]);
        assert_eq!(rework.id, "rework-1");
        assert_eq!(
            implement_auto.resolved_step_automation(&rework),
            StepAutomationMode::Automatic
        );
        assert_eq!(
            implement_auto.step_automation_override("rework-1"),
            Some(StepAutomationMode::Automatic)
        );
    }

    #[test]
    fn fresh_planning_automation_normalization_is_scoped_and_idempotent() {
        let workflow_id = crate::workflows::PLAN_IMPLEMENT_REVIEW_WORKFLOW_ID;
        let graph = planning_graph();

        let mut options = TaskOptions::default()
            .with_labels(["keep".to_owned()])
            .with_step_automation_overrides([
                ("plan".to_owned(), StepAutomationMode::Automatic),
                ("review".to_owned(), StepAutomationMode::Manual),
            ]);
        options.normalize_fresh_planning_automation(workflow_id, &graph);
        assert_eq!(
            options.step_automation_override("replan"),
            Some(StepAutomationMode::Manual)
        );
        assert_eq!(
            options.step_automation_override("review"),
            Some(StepAutomationMode::Manual)
        );
        assert_eq!(options.labels(), ["keep".to_owned()]);
        let normalized = options.clone();
        options.normalize_fresh_planning_automation(workflow_id, &graph);
        assert_eq!(options, normalized);

        let restored: TaskOptions =
            serde_json::from_value(serde_json::to_value(&normalized).unwrap()).unwrap();
        assert_eq!(
            restored.step_automation_override("replan"),
            Some(StepAutomationMode::Manual)
        );
        let unnormalized = TaskOptions::default()
            .with_step_automation_overrides([("plan".to_owned(), StepAutomationMode::Automatic)]);
        let restored: TaskOptions =
            serde_json::from_value(serde_json::to_value(&unnormalized).unwrap()).unwrap();
        assert_eq!(restored.step_automation_override("replan"), None);

        for overrides in [
            vec![
                ("plan".to_owned(), StepAutomationMode::Automatic),
                ("replan".to_owned(), StepAutomationMode::Automatic),
            ],
            vec![
                ("plan".to_owned(), StepAutomationMode::Automatic),
                ("replan".to_owned(), StepAutomationMode::Manual),
            ],
            vec![("plan".to_owned(), StepAutomationMode::Manual)],
            vec![],
        ] {
            let original = TaskOptions::default().with_step_automation_overrides(overrides);
            let mut options = original.clone();
            options.normalize_fresh_planning_automation(workflow_id, &graph);
            assert_eq!(options, original);
        }

        let mut forced = TaskOptions::default()
            .with_automation(TaskAutomationMode::Automatic)
            .with_labels(["keep".to_owned()]);
        forced.normalize_fresh_planning_automation(workflow_id, &graph);
        assert_eq!(forced.step_automation_override("replan"), None);
        assert_eq!(forced.labels(), ["keep".to_owned()]);

        let mut other_workflow = TaskOptions::default()
            .with_step_automation_overrides([("plan".to_owned(), StepAutomationMode::Automatic)]);
        other_workflow.normalize_fresh_planning_automation("ask", &graph);
        assert_eq!(other_workflow.step_automation_override("replan"), None);

        let plan_only = WorkflowGraph::new(vec![graph.step("plan").unwrap().clone()]).unwrap();
        let mut no_replan = TaskOptions::default()
            .with_step_automation_overrides([("plan".to_owned(), StepAutomationMode::Automatic)]);
        no_replan.normalize_fresh_planning_automation(workflow_id, &plan_only);
        assert_eq!(no_replan.step_automation_override("replan"), None);
    }

    #[test]
    fn restore_launch_options_keeps_saved_replan_decision() {
        let saved = TaskOptions::default()
            .with_labels(["saved".to_owned()])
            .with_step_automation_overrides([
                ("plan".to_owned(), StepAutomationMode::Automatic),
                ("replan".to_owned(), StepAutomationMode::Manual),
            ]);
        let mut caller = TaskOptions::default()
            .with_labels(["caller".to_owned()])
            .with_step_automation_overrides([
                ("replan".to_owned(), StepAutomationMode::Automatic),
                ("review".to_owned(), StepAutomationMode::Automatic),
            ]);
        caller.restore_launch_options(saved);
        assert_eq!(
            caller.step_automation_override("replan"),
            Some(StepAutomationMode::Manual)
        );
        assert_eq!(
            caller.step_automation_override("review"),
            Some(StepAutomationMode::Automatic)
        );
        assert_eq!(
            caller.step_automation_override("plan"),
            Some(StepAutomationMode::Automatic)
        );
        assert_eq!(caller.labels(), ["saved".to_owned()]);
    }

    fn planning_metadata(options: TaskOptions) -> TaskMetadata {
        let mut metadata = TaskMetadata::new(
            crate::workflows::PLAN_IMPLEMENT_REVIEW_WORKFLOW_ID,
            camino::Utf8PathBuf::from("."),
            None,
            TaskKind::Workflow,
            1,
        );
        metadata.graph = Some(planning_graph());
        metadata.runtime_options = Some(options);
        metadata
    }

    fn round_tripped(metadata: &TaskMetadata) -> TaskMetadata {
        serde_json::from_value(serde_json::to_value(metadata).unwrap()).unwrap()
    }

    #[test]
    fn saved_planning_automation_restoration_matches_compatibility_table() {
        use StepAutomationMode::{Automatic, Manual};
        assert_eq!(StepAutomationMode::default(), Automatic);
        let graph = planning_graph();
        let plan_step = graph.step("plan").unwrap();
        let replan_step = graph.step("replan").unwrap();
        let rows = [
            (None, None, Manual),
            (Some(Manual), None, Manual),
            (Some(Automatic), None, Automatic),
            (Some(Manual), Some(Automatic), Automatic),
            (Some(Automatic), Some(Manual), Manual),
            (Some(Manual), Some(Manual), Manual),
            (Some(Automatic), Some(Automatic), Automatic),
            (None, Some(Manual), Manual),
            (None, Some(Automatic), Automatic),
        ];
        for task_automation in [
            TaskAutomationMode::Default,
            TaskAutomationMode::Manual,
            TaskAutomationMode::Automatic,
        ] {
            for (saved_plan, saved_replan, restored_replan) in rows {
                let mut overrides = vec![("review".to_owned(), Manual)];
                if let Some(mode) = saved_plan {
                    overrides.push(("plan".to_owned(), mode));
                }
                if let Some(mode) = saved_replan {
                    overrides.push(("replan".to_owned(), mode));
                }
                let saved = TaskOptions::default()
                    .with_automation(task_automation)
                    .with_step_automation_overrides(overrides);
                let metadata = round_tripped(&planning_metadata(saved));
                // Generic deserialization leaves the saved record untouched.
                let raw = metadata.runtime_options.as_ref().unwrap();
                assert_eq!(raw.step_automation_override("plan"), saved_plan);
                assert_eq!(raw.step_automation_override("replan"), saved_replan);
                let source = serde_json::to_value(&metadata).unwrap();

                let restored = restore_task_options(&metadata);
                assert_eq!(restored.step_automation_override("plan"), saved_plan);
                assert_eq!(
                    restored.step_automation_override("replan"),
                    Some(restored_replan)
                );
                assert_eq!(restored.step_automation_override("review"), Some(Manual));
                let effective =
                    |configured: Option<StepAutomationMode>, fallback| match task_automation {
                        TaskAutomationMode::Default => configured.unwrap_or(fallback),
                        TaskAutomationMode::Manual => Manual,
                        TaskAutomationMode::Automatic => Automatic,
                    };
                assert_eq!(
                    restored.resolved_step_automation(plan_step),
                    effective(saved_plan, plan_step.automation)
                );
                assert_eq!(
                    restored.resolved_step_automation(replan_step),
                    effective(Some(restored_replan), replan_step.automation)
                );

                // Restoration is deterministic, idempotent and read-only.
                assert_eq!(restore_task_options(&metadata), restored);
                let mut renormalized = metadata.clone();
                renormalized.runtime_options = Some(restored.clone());
                assert_eq!(restore_task_options(&renormalized), restored);
                assert_eq!(serde_json::to_value(&metadata).unwrap(), source);
            }
        }
    }

    #[test]
    fn saved_planning_automation_round_trips_explicit_combinations() {
        use StepAutomationMode::{Automatic, Manual};
        for (plan, replan) in [
            (Manual, Manual),
            (Manual, Automatic),
            (Automatic, Manual),
            (Automatic, Automatic),
        ] {
            let saved = TaskOptions::default()
                .with_labels(["keep".to_owned()])
                .with_step_automation_overrides([
                    ("plan".to_owned(), plan),
                    ("replan".to_owned(), replan),
                ]);
            let metadata = round_tripped(&planning_metadata(saved.clone()));
            let source = serde_json::to_value(&metadata).unwrap();
            let restored = restore_task_options(&metadata);
            assert_eq!(restored, saved);
            assert_eq!(restore_task_options(&metadata), restored);
            assert_eq!(serde_json::to_value(&metadata).unwrap(), source);
        }
    }

    #[test]
    fn saved_planning_automation_preserves_unrelated_settings() {
        use crate::harness_config::RefactorMinimum;
        let dependency = Uuid::new_v4();
        let mut options = TaskOptions::default()
            .with_labels(["keep".to_owned(), "release".to_owned()])
            .with_serial(true)
            .with_depends_on([dependency])
            .with_step_automation_overrides([
                ("plan".to_owned(), StepAutomationMode::Automatic),
                ("review".to_owned(), StepAutomationMode::Manual),
            ])
            .with_git_delivery(TaskDeliveryOptions::current_branch(true))
            .with_step_harness_override(
                "plan".into(),
                StepHarnessOverride {
                    model: Some("gpt-test".to_owned()),
                    codex_service_tier: Some(CodexServiceTierOverride::Fast),
                    ..StepHarnessOverride::default()
                },
            );
        options.run_test_commands = BTreeMap::from([(
            "implement".to_owned(),
            vec![vec!["cargo".to_owned(), "test".to_owned()]],
        )]);
        options.review_minimum = ReviewMinimum::High;
        options.replan_minimum = RefactorMinimum::Disabled;
        options.refactor_minimum = RefactorMinimum::Low;
        options.subtasks_minimum = RefactorMinimum::Medium;
        let metadata = round_tripped(&planning_metadata(options));
        let restored = restore_task_options(&metadata);
        assert_eq!(restored.labels(), ["keep".to_owned(), "release".to_owned()]);
        assert_eq!(restored.depends_on(), [dependency]);
        assert!(restored.is_serial());
        assert_eq!(
            restored.step_automation_override("plan"),
            Some(StepAutomationMode::Automatic)
        );
        assert_eq!(
            restored.step_automation_override("review"),
            Some(StepAutomationMode::Manual)
        );
        assert_eq!(
            restored.step_automation_override("replan"),
            Some(StepAutomationMode::Automatic)
        );
        assert_eq!(
            restored.run_test_commands_for_step("implement"),
            Some([vec!["cargo".to_owned(), "test".to_owned()]].as_slice())
        );
        assert_eq!(
            restored.harness_override_for_step("plan").unwrap().model,
            Some("gpt-test".to_owned())
        );
        assert_eq!(
            restored
                .harness_override_for_step("plan")
                .unwrap()
                .codex_service_tier,
            Some(CodexServiceTierOverride::Fast)
        );
        assert_eq!(restored.review_minimum, ReviewMinimum::High);
        assert_eq!(restored.replan_minimum, RefactorMinimum::Disabled);
        assert_eq!(restored.refactor_minimum, RefactorMinimum::Low);
        assert_eq!(restored.subtasks_minimum, RefactorMinimum::Medium);
        assert_eq!(
            restored.git_delivery(),
            Some(&TaskDeliveryOptions::current_branch(true))
        );
    }

    #[test]
    fn saved_planning_automation_requires_matching_workflow_graph_and_options() {
        let automatic_plan = TaskOptions::default()
            .with_step_automation_overrides([("plan".to_owned(), StepAutomationMode::Automatic)]);

        // Replan is in the frozen graph but has not been scheduled yet.
        let mut unscheduled = planning_metadata(automatic_plan.clone());
        let graph = unscheduled.graph.clone().unwrap();
        unscheduled.steps = vec![crate::artifacts::StepTaskMetadata::pending(
            graph.step("plan").unwrap(),
        )];
        assert!(unscheduled.step("replan").is_none());
        let restored = restore_task_options(&round_tripped(&unscheduled));
        assert_eq!(
            restored.step_automation_override("replan"),
            Some(StepAutomationMode::Automatic)
        );

        let mut absent_graph = planning_metadata(automatic_plan.clone());
        absent_graph.graph = None;
        let restored = restore_task_options(&round_tripped(&absent_graph));
        assert_eq!(restored.step_automation_override("replan"), None);
        assert_eq!(restored, automatic_plan);

        let plan_only = WorkflowGraph::new(vec![graph.step("plan").unwrap().clone()]).unwrap();
        let mut without_replan = planning_metadata(automatic_plan.clone());
        without_replan.graph = Some(plan_only);
        let restored = restore_task_options(&round_tripped(&without_replan));
        assert_eq!(restored.step_automation_override("replan"), None);
        assert_eq!(restored, automatic_plan);

        let mut other_workflow = planning_metadata(automatic_plan.clone());
        other_workflow.workflow_id = "ask".to_owned();
        let restored = restore_task_options(&round_tripped(&other_workflow));
        assert_eq!(restored.step_automation_override("replan"), None);
        assert_eq!(restored, automatic_plan);

        let mut absent_options = planning_metadata(automatic_plan);
        absent_options.runtime_options = None;
        let restored = restore_task_options(&round_tripped(&absent_options));
        assert_eq!(restored, TaskOptions::default());
        assert_eq!(restored.step_automation_override("replan"), None);
    }

    #[test]
    fn legacy_saved_planning_automation_preserves_diagram_ownership() {
        use StepAutomationMode::{Automatic, Manual};
        let workflow = crate::workflows::PLAN_IMPLEMENT_REVIEW_WORKFLOW_ID;
        let cases = [
            (TaskOptions::default(), false),
            (
                TaskOptions::default()
                    .with_step_automation_overrides([("replan".to_owned(), Manual)]),
                true,
            ),
            (
                TaskOptions::default()
                    .with_step_automation_overrides([("plan".to_owned(), Automatic)]),
                true,
            ),
            (
                TaskOptions::default()
                    .with_step_automation_overrides([("plan".to_owned(), Manual)]),
                true,
            ),
            (
                TaskOptions::default()
                    .with_step_automation_overrides([("replan".to_owned(), Automatic)]),
                true,
            ),
            (
                TaskOptions {
                    run_test_commands: BTreeMap::from([(
                        "implement".to_owned(),
                        vec![vec!["cargo".to_owned(), "test".to_owned()]],
                    )]),
                    ..Default::default()
                },
                true,
            ),
        ];
        for (saved, expected_owned) in cases {
            let mut value = serde_json::to_value(planning_metadata(saved)).unwrap();
            value["runtime_options"]
                .as_object_mut()
                .unwrap()
                .remove("launch_origin");
            let metadata: TaskMetadata = serde_json::from_value(value).unwrap();
            let before = metadata.runtime_options.clone().unwrap();
            assert_eq!(before.launch_origin, LaunchOrigin::Legacy);
            assert_eq!(before.diagram_owned(workflow, "plan"), expected_owned);
            assert_eq!(before.diagram_owned(workflow, "replan"), expected_owned);

            let restored = restore_task_options(&metadata);
            assert_eq!(restored.diagram_owned(workflow, "plan"), expected_owned);
            let round_tripped: TaskOptions =
                serde_json::from_value(serde_json::to_value(&restored).unwrap()).unwrap();
            assert_eq!(round_tripped, restored);
            assert_eq!(
                round_tripped.diagram_owned(workflow, "plan"),
                expected_owned
            );
            assert_eq!(
                round_tripped.diagram_owned(workflow, "replan"),
                expected_owned
            );
        }
    }

    #[test]
    fn saved_planning_automation_rejects_invalid_values() {
        let saved = TaskOptions::default()
            .with_step_automation_overrides([("plan".to_owned(), StepAutomationMode::Automatic)]);
        let mut bogus_mode = serde_json::to_value(&saved).unwrap();
        bogus_mode["step_automation_overrides"]["plan"] = serde_json::json!("bogus");
        assert!(serde_json::from_value::<TaskOptions>(bogus_mode.clone()).is_err());
        let mut metadata_value = serde_json::to_value(planning_metadata(saved.clone())).unwrap();
        metadata_value["runtime_options"] = bogus_mode;
        assert!(serde_json::from_value::<TaskMetadata>(metadata_value).is_err());

        let mut missing_serial = serde_json::to_value(&saved).unwrap();
        missing_serial.as_object_mut().unwrap().remove("serial");
        assert!(serde_json::from_value::<TaskOptions>(missing_serial).is_err());

        let mut bogus_review = serde_json::to_value(&saved).unwrap();
        bogus_review["review_minimum"] = serde_json::json!("bogus");
        assert!(serde_json::from_value::<TaskOptions>(bogus_review).is_err());

        let mut missing_automation = serde_json::to_value(&saved).unwrap();
        missing_automation
            .as_object_mut()
            .unwrap()
            .remove("automation");
        assert!(serde_json::from_value::<TaskOptions>(missing_automation).is_err());
    }

    #[test]
    fn subtasks_minimum_round_trips_defaults_when_missing_and_rejects_invalid() {
        use crate::harness_config::RefactorMinimum;
        let options = TaskOptions {
            subtasks_minimum: RefactorMinimum::XHigh,
            ..Default::default()
        };
        let mut value = serde_json::to_value(&options).unwrap();
        assert_eq!(value["subtasks_minimum"], "xhigh");
        assert_eq!(
            serde_json::from_value::<TaskOptions>(value.clone()).unwrap(),
            options
        );
        let mut legacy_options = value.clone();
        legacy_options
            .as_object_mut()
            .unwrap()
            .remove("subtasks_minimum");
        assert_eq!(
            serde_json::from_value::<TaskOptions>(legacy_options)
                .unwrap()
                .subtasks_minimum,
            RefactorMinimum::High
        );
        // Explicit invalid values remain errors.
        for invalid in [
            serde_json::json!("bogus"),
            serde_json::json!(3),
            serde_json::Value::Null,
        ] {
            value["subtasks_minimum"] = invalid;
            assert!(serde_json::from_value::<TaskOptions>(value.clone()).is_err());
        }

        let saved = round_tripped(&planning_metadata(options.clone()));
        let mut caller = TaskOptions::default();
        caller.restore_review_settings(&saved);
        assert_eq!(caller.subtasks_minimum, RefactorMinimum::XHigh);
        assert_eq!(
            restore_task_options(&saved).subtasks_minimum,
            RefactorMinimum::XHigh
        );
        assert_eq!(
            normalized_saved_options(&saved).unwrap().subtasks_minimum,
            RefactorMinimum::XHigh
        );

        let mut legacy = serde_json::to_value(saved).unwrap();
        legacy["runtime_options"]
            .as_object_mut()
            .unwrap()
            .remove("subtasks_minimum");
        let legacy: TaskMetadata = serde_json::from_value(legacy).unwrap();
        assert_eq!(
            legacy.runtime_options.as_ref().unwrap().subtasks_minimum,
            RefactorMinimum::High
        );
        caller.restore_review_settings(&legacy);
        assert_eq!(caller.subtasks_minimum, RefactorMinimum::High);

        // Fresh-metadata projection persists the prepared value.
        let mut metadata = TaskMetadata::new(
            "workflow",
            camino::Utf8PathBuf::from("."),
            None,
            TaskKind::Workflow,
            1,
        );
        options.apply_to_fresh_metadata(&mut metadata).unwrap();
        assert_eq!(
            metadata.runtime_options.unwrap().subtasks_minimum,
            RefactorMinimum::XHigh
        );
    }

    #[test]
    fn plan_classification_round_trips_defaults_when_missing_and_rejects_invalid() {
        assert!(TaskOptions::default().plan_classification_enabled);
        let options = TaskOptions {
            plan_classification_enabled: false,
            ..Default::default()
        };
        let value = serde_json::to_value(&options).unwrap();
        assert_eq!(value["plan_classification_enabled"], false);
        assert_eq!(
            serde_json::from_value::<TaskOptions>(value.clone()).unwrap(),
            options
        );
        // Legacy records without the field resolve to enabled.
        let mut legacy_options = value.clone();
        legacy_options
            .as_object_mut()
            .unwrap()
            .remove("plan_classification_enabled");
        let legacy: TaskOptions = serde_json::from_value(legacy_options).unwrap();
        assert!(legacy.plan_classification_enabled);
        // Explicit invalid values remain errors.
        for invalid in [
            serde_json::json!("bogus"),
            serde_json::json!(1),
            serde_json::Value::Null,
        ] {
            let mut bogus = value.clone();
            bogus["plan_classification_enabled"] = invalid;
            assert!(serde_json::from_value::<TaskOptions>(bogus).is_err());
        }

        let saved = round_tripped(&planning_metadata(options.clone()));
        let mut caller = TaskOptions::default();
        caller.restore_review_settings(&saved);
        assert!(!caller.plan_classification_enabled);
        assert!(!restore_task_options(&saved).plan_classification_enabled);
        assert!(
            !normalized_saved_options(&saved)
                .unwrap()
                .plan_classification_enabled
        );
        assert!(!options.clone().plan_child(None).plan_classification_enabled);

        let mut legacy = serde_json::to_value(saved).unwrap();
        legacy["runtime_options"]
            .as_object_mut()
            .unwrap()
            .remove("plan_classification_enabled");
        let legacy: TaskMetadata = serde_json::from_value(legacy).unwrap();
        assert!(
            legacy
                .runtime_options
                .as_ref()
                .unwrap()
                .plan_classification_enabled
        );
        caller.restore_review_settings(&legacy);
        assert!(caller.plan_classification_enabled);

        let mut metadata = TaskMetadata::new(
            "workflow",
            camino::Utf8PathBuf::from("."),
            None,
            TaskKind::Workflow,
            1,
        );
        options.apply_to_fresh_metadata(&mut metadata).unwrap();
        assert!(
            !metadata
                .runtime_options
                .unwrap()
                .plan_classification_enabled
        );
    }

    #[test]
    fn plan_labeling_round_trips_defaults_when_missing_and_rejects_invalid() {
        assert!(TaskOptions::default().plan_labeling_enabled);
        let options = TaskOptions {
            plan_labeling_enabled: false,
            ..Default::default()
        };
        let value = serde_json::to_value(&options).unwrap();
        assert_eq!(value["plan_labeling_enabled"], false);
        assert_eq!(
            serde_json::from_value::<TaskOptions>(value.clone()).unwrap(),
            options
        );
        let mut legacy_options = value.clone();
        legacy_options
            .as_object_mut()
            .unwrap()
            .remove("plan_labeling_enabled");
        assert!(
            serde_json::from_value::<TaskOptions>(legacy_options)
                .unwrap()
                .plan_labeling_enabled
        );
        for invalid in [
            serde_json::json!("bogus"),
            serde_json::json!(1),
            serde_json::Value::Null,
        ] {
            let mut bogus = value.clone();
            bogus["plan_labeling_enabled"] = invalid;
            assert!(serde_json::from_value::<TaskOptions>(bogus).is_err());
        }
        let saved = round_tripped(&planning_metadata(options.clone()));
        let mut caller = TaskOptions::default();
        caller.restore_review_settings(&saved);
        assert!(!caller.plan_labeling_enabled);
        assert!(!restore_task_options(&saved).plan_labeling_enabled);
        assert!(!options.clone().plan_child(None).plan_labeling_enabled);
    }

    #[test]
    fn question_auto_answer_round_trips_restores_and_inherits_in_plan_children() {
        use crate::harness_config::ModelQuestionMode;
        let mut options = TaskOptions::default();
        assert_eq!(options.question_auto_answer, ModelQuestionMode::WaitForUser);
        let value = serde_json::to_value(&options).unwrap();
        assert!(value.get("question_auto_answer").is_none());

        options.question_auto_answer = ModelQuestionMode::Recommended;
        assert_eq!(
            options.plan_child(None).question_auto_answer,
            ModelQuestionMode::Recommended
        );
        let value = serde_json::to_value(&options).unwrap();
        assert_eq!(value["question_auto_answer"], "recommended");
        let decoded: TaskOptions = serde_json::from_value(value).unwrap();
        assert_eq!(decoded.question_auto_answer, ModelQuestionMode::Recommended);

        let mut legacy = serde_json::to_value(&options).unwrap();
        legacy
            .as_object_mut()
            .unwrap()
            .remove("question_auto_answer");
        let legacy: TaskOptions = serde_json::from_value(legacy).unwrap();
        assert_eq!(legacy.question_auto_answer, ModelQuestionMode::WaitForUser);

        let mut metadata = TaskMetadata::new(
            "workflow",
            camino::Utf8PathBuf::from("."),
            None,
            TaskKind::Workflow,
            1,
        );
        options.apply_to_fresh_metadata(&mut metadata).unwrap();
        let mut caller = TaskOptions::default();
        caller.restore_review_settings(&metadata);
        assert_eq!(caller.question_auto_answer, ModelQuestionMode::Recommended);
    }
}
