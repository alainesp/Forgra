use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::artifacts::{AutomationTaskSource, TaskDeliveryOptions, TaskMetadata};
use crate::harness_adapters::{ApprovalPolicy, CodexSandboxMode, CodexServiceTierOverride};
use crate::harness_config::HarnessProfile;
use crate::labels::normalize_labels;
use crate::workflows::types::{
    HarnessKind, HarnessRole, ReviewMinimum, Step, StepAutomationMode, TaskAutomationMode,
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

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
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
    pub(crate) fn restore_launch_options(&mut self, saved: &Self) {
        // A caller may supply automation for a step with no saved decision.
        // Existing decisions and all other fields belong to the locked record.
        let extra = std::mem::take(&mut self.step_automation_overrides);
        self.clone_from(saved);
        for (step, mode) in extra {
            self.step_automation_overrides.entry(step).or_insert(mode);
        }
    }

    pub(crate) fn restore_review_settings(&mut self, metadata: &TaskMetadata) {
        let saved = metadata.runtime_options.as_ref();
        self.review_minimum = review_minimum(metadata);
        if let Some(saved) = saved {
            self.replan_minimum = saved.replan_minimum;
            self.refactor_minimum = saved.refactor_minimum;
            self.refactor_override = saved.refactor_override;
        }
        self.review_rework_effort = saved.map(|o| o.review_rework_effort).unwrap_or_default();
        self.max_auto_reworks = saved.map(|o| o.max_auto_reworks).unwrap_or_default();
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

    pub(crate) fn uses_harness_kind(&self, kind: HarnessKind) -> bool {
        let kind = kind.real_kind();
        self.repair_models.values().any(|m| m.harness == kind)
            || self.step_harness_overrides.values().any(|override_| {
                override_
                    .harness
                    .is_some_and(|harness| harness.real_kind() == kind)
            })
            || self
                .role_overrides
                .values()
                .any(|profile| profile.harness.real_kind() == kind)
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

    pub fn resolved_step_automation(&self, step: &Step) -> StepAutomationMode {
        let configured = self
            .step_automation_override(step.automation_owner())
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
        metadata.github_source = self.github_source().cloned();
        metadata.automation_source = self.automation_source().cloned();
        metadata.git_delivery = self.git_delivery().copied();
        metadata.serial = self.is_serial();
        Ok(())
    }
}

pub fn restore_task_options(metadata: &TaskMetadata) -> TaskOptions {
    metadata.runtime_options.clone().unwrap_or_default()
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
    fn github_source_preserves_existing_tracker_source() {
        let tracker_source = TrackerItemSource {
            connector_id: Some("github-secondary".to_owned()),
            provider: TrackerProvider::GitHub,
            remote_id: "123".to_owned(),
            remote_key: "42".to_owned(),
            url: "https://github.com/owner/repo/issues/42".to_owned(),
            original_labels: Vec::new(),
            labels: Vec::new(),
        };
        let github_source = GitHubTaskSource {
            repo: GitHubRepo::parse("owner/repo").unwrap(),
            issue_id: 123,
            issue_number: 42,
            issue_url: "https://github.com/owner/repo/issues/42".to_owned(),
            original_labels: Vec::new(),
            labels: Vec::new(),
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
}
