use std::collections::BTreeMap;
use std::fs;
use std::sync::Arc;

use camino::{Utf8Path, Utf8PathBuf};
use time::OffsetDateTime;

use super::state::{automation_lock_path, automation_root};
use super::types::{
    AutomationRuleConfig, AutomationRunReport, AutomationTriggerConfig,
    AutomationWorkflowActionConfig, EverySchedule,
};
use crate::artifacts::{
    AutomationTaskSource, AutomationTriggerKind, TaskMetadata, TaskStatus, write_json,
};
use crate::harness_adapters::{FakeAction, FakeHarnessAdapter, HarnessAdapterMap};
use crate::launch_manifest::{TuiLaunchManifest, write_tui_launch_manifest};
use crate::task_runner::TaskOptions;
use crate::workflows::types::{HarnessKind, TaskAutomationMode, WorkflowInput};

pub(crate) fn schedule_rule(
    trigger: AutomationTriggerConfig,
    prompt_template: &str,
) -> AutomationRuleConfig {
    AutomationRuleConfig {
        id: "nightly".to_owned(),
        enabled: true,
        trigger,
        action: AutomationWorkflowActionConfig {
            workflow_id: "ask".to_owned(),
            target: None,
            prompt_template: prompt_template.to_owned(),
            labels: Vec::new(),
            serial: false,
            automation: TaskAutomationMode::Default,
            jobs: 1,
        },
    }
}

pub(super) fn interval_rule(id: &str) -> AutomationRuleConfig {
    let mut rule = schedule_rule(
        AutomationTriggerConfig::Schedule {
            every: Some(EverySchedule { seconds: 60 }),
            daily_at: None,
            weekly_at: None,
        },
        "Task at {{schedule.due_at}}",
    );
    rule.id = id.to_owned();
    rule
}

pub(super) fn configure(root: &Utf8Path, capacity: usize, rules: &[AutomationRuleConfig]) {
    write_json(
        crate::artifacts::forgra_root(root).join("config.json"),
        &serde_json::json!({
            "automation": {"enabled": true, "max_active_tasks": capacity, "rules": rules}
        }),
    )
    .unwrap();
}

pub(super) fn fake_ask(count: usize) -> (HarnessAdapterMap, Arc<FakeHarnessAdapter>) {
    let fake = Arc::new(FakeHarnessAdapter::with_actions([
        (
            "plan".to_owned(),
            vec![FakeAction::text("# Plan".into()); count],
        ),
        (
            "ask".to_owned(),
            vec![FakeAction::text("Answer".into()); count],
        ),
    ]));
    let mut adapters = HarnessAdapterMap::new();
    adapters.insert(HarnessKind::Codex, fake.clone());
    (adapters, fake)
}

pub(crate) fn recovery_report(now: OffsetDateTime) -> AutomationRunReport {
    AutomationRunReport::empty(true, now, 30, 4)
}

pub(crate) fn rule_map(rules: &[AutomationRuleConfig]) -> BTreeMap<String, &AutomationRuleConfig> {
    rules.iter().map(|rule| (rule.id.clone(), rule)).collect()
}

pub(crate) fn prepared_automation_task(
    root: &Utf8Path,
    rule_id: &str,
    trigger_kind: AutomationTriggerKind,
    fire_key: &str,
    fired_at: OffsetDateTime,
    created_at: OffsetDateTime,
    status: TaskStatus,
) -> (TaskMetadata, Utf8PathBuf) {
    let mut metadata = TaskMetadata::new(
        "ask",
        root.to_path_buf(),
        None,
        crate::artifacts::TaskKind::Workflow,
        1,
    );
    metadata.status = status;
    metadata.created_at = created_at;
    metadata.updated_at = created_at;
    metadata.automation_source = Some(AutomationTaskSource {
        rule_id: rule_id.to_owned(),
        trigger_kind,
        fire_key: fire_key.to_owned(),
        fired_at,
        tracker_issue: None,
        github_issue: None,
    });
    let store = crate::artifacts::ArtifactStore::create(root, &metadata).unwrap();
    let manifest = TuiLaunchManifest::start_workflow(
        "ask".to_owned(),
        WorkflowInput {
            user_prompt: "Question".to_owned(),
            target: root.to_path_buf(),
            input: None,
            image_attachments: Vec::new(),
        },
        1,
        TaskOptions::default().with_automation(TaskAutomationMode::Automatic),
    );
    write_tui_launch_manifest(store.root(), &manifest).unwrap();
    (metadata, store.root().to_path_buf())
}

pub(crate) fn write_test_automation_lock(root: &Utf8Path, value: serde_json::Value) {
    fs::create_dir_all(automation_root(root)).unwrap();
    write_json(automation_lock_path(root), &value).unwrap();
}
