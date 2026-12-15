use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::artifacts::{AutomationTaskSource, TaskDeliveryOptions, TaskMetadata};
use crate::harness_adapters::{ApprovalPolicy, CodexSandboxMode, CodexServiceTierOverride};
use crate::harness_config::HarnessProfile;
use crate::labels::normalize_labels;
use crate::workflows::types::{
    HarnessKind, HarnessRole, Step, StepAutomationMode, TaskAutomationMode,
};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StepHarnessOverride {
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
    pub fn is_empty(&self) -> bool {
        self.harness.is_none()
            && self.model.is_none()
            && self.effort.is_none()
            && self.codex_service_tier.is_none()
            && self.codex_sandbox.is_none()
            && self.approval_policy.is_none()
            && self.skill.is_none()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum StepSkillOverride {
    None,
    Skill(String),
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskOptions {
    step_harness_overrides: BTreeMap<String, StepHarnessOverride>,
    step_automation_overrides: BTreeMap<String, StepAutomationMode>,
    #[serde(alias = "run_check_commands")]
    run_test_commands: BTreeMap<String, Vec<Vec<String>>>,
    role_overrides: BTreeMap<HarnessRole, HarnessProfile>,
    automation: TaskAutomationMode,
    #[serde(
        default,
        rename = "auto_triage",
        skip_serializing_if = "legacy_auto_triage_disabled"
    )]
    legacy_auto_triage: bool,
    #[serde(default)]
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

impl TaskOptions {
    pub(crate) fn align_tests_step(&mut self, id: &str) {
        fn align<T>(map: &mut BTreeMap<String, T>, id: &str, old: &str) {
            if let Some(value) = map.remove(old) {
                map.entry(id.to_owned()).or_insert(value);
            }
        }
        // Prefer an exact saved ID, then canonical settings, then legacy settings.
        for source in ["tests", "checks"] {
            if source != id {
                align(&mut self.run_test_commands, id, source);
                align(&mut self.step_automation_overrides, id, source);
                align(&mut self.step_harness_overrides, id, source);
            }
        }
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

    pub fn harness_override_for_step(&self, step_id: &str) -> Option<&StepHarnessOverride> {
        self.step_harness_overrides.get(step_id)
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

    pub(crate) fn legacy_auto_triage(&self) -> bool {
        self.legacy_auto_triage
    }

    pub fn step_automation_override(&self, step_id: &str) -> Option<StepAutomationMode> {
        self.step_automation_overrides.get(step_id).copied()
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
        self.tracker_source.clone().or_else(|| {
            self.github_source.as_ref().map(|source| {
                crate::connectors::TrackerItemSource::from_default_github_task_source(source)
            })
        })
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
        metadata.github_source = self.github_source().cloned();
        metadata.automation_source = self.automation_source().cloned();
        metadata.git_delivery = self.git_delivery().copied();
        metadata.serial = self.is_serial();
        Ok(())
    }
}

fn legacy_auto_triage_disabled(value: &bool) -> bool {
    !*value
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
    fn service_tier_override_round_trips_and_legacy_json_defaults() {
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

        let legacy: StepHarnessOverride = serde_json::from_value(serde_json::json!({
            "harness": null,
            "model": null,
            "effort": null,
            "codex_sandbox": null,
            "approval_policy": null,
            "skill": null
        }))
        .unwrap();
        assert_eq!(legacy.codex_service_tier, None);
    }

    #[test]
    fn github_source_fallback_derives_default_tracker_source() {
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
        let tracker_source = options.tracker_source_cloned().unwrap();

        assert_eq!(tracker_source.connector_id.as_deref(), Some("github"));
        assert_eq!(tracker_source.provider, TrackerProvider::GitHub);
        assert_eq!(tracker_source.remote_id, "123");
        assert_eq!(tracker_source.remote_key, "42");
        assert_eq!(tracker_source.url, github_source.issue_url);
        assert_eq!(tracker_source.original_labels, vec!["bug"]);
        assert_eq!(tracker_source.labels, vec!["bug"]);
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

    #[test]
    fn legacy_auto_triage_flag_remains_wire_compatible_but_is_absent_by_default() {
        let mut legacy_value = serde_json::to_value(TaskOptions::default()).unwrap();
        legacy_value
            .as_object_mut()
            .unwrap()
            .insert("auto_triage".to_owned(), serde_json::Value::Bool(true));
        let legacy: TaskOptions = serde_json::from_value(legacy_value).unwrap();
        assert!(legacy.legacy_auto_triage());
        assert_eq!(serde_json::to_value(&legacy).unwrap()["auto_triage"], true);

        let current = serde_json::to_value(TaskOptions::default()).unwrap();
        assert!(current.get("auto_triage").is_none());
    }

    #[test]
    fn legacy_bypass_steps_field_is_ignored_on_deserialization() {
        let mut legacy_value = serde_json::to_value(TaskOptions::default()).unwrap();
        legacy_value.as_object_mut().unwrap().insert(
            "bypass_steps".to_owned(),
            serde_json::json!(["plan", "review"]),
        );
        let parsed: TaskOptions = serde_json::from_value(legacy_value).unwrap();
        assert_eq!(parsed, TaskOptions::default());
        assert!(
            serde_json::to_value(&parsed)
                .unwrap()
                .get("bypass_steps")
                .is_none()
        );
    }
}
