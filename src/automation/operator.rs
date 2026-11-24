use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration as StdDuration;

use anyhow::{Context, Result};
use camino::Utf8PathBuf;
use time::OffsetDateTime;
use tokio::time::sleep;

use super::candidate::{AutomationCandidate, render_prompt_template, resolve_action_target};
use super::launch::{
    AutomationLaunchRequest, CompletedAutomationLaunch, PreparedAutomationLaunch,
    execute_prepared_automation_launches, prepare_automation_launch,
    recover_prepared_automation_launches,
};
use super::lock::AutomationLock;
use super::schedule::{next_schedule_due_after, peek_schedule_candidate, schedule_candidate};
use super::state::{load_automation_state, save_automation_state};
use super::tasks::{
    load_task_metadata, read_remote_push_after_task_delivery, summarize_automation_tasks,
};
use super::tracker::AutomationTrackerClients;
use super::types::{
    AutomationLaunchedTask, AutomationRuleConfig, AutomationRuleError, AutomationRunReport,
    AutomationSkippedRule, AutomationState, AutomationTriggerConfig,
};
use crate::connectors::{SharedJiraApi, SharedLinearApi};
use crate::github::SharedGitHubApi;
use crate::harness_adapters::HarnessAdapterMap;
use crate::labels::normalize_labels;
use crate::queue::{QueueExecutor, QueueExecutorOptions, reconcile_pending_task_deliveries};
use crate::task_runner::TaskOptions;
use crate::workflows::types::WorkflowInput;

#[derive(Clone)]
pub struct AutomationOperator {
    base: Utf8PathBuf,
    tracker_clients: AutomationTrackerClients,
}

impl AutomationOperator {
    pub fn new(base: Utf8PathBuf) -> Self {
        Self {
            base,
            tracker_clients: AutomationTrackerClients::default(),
        }
    }

    pub fn with_github_api(mut self, api: SharedGitHubApi) -> Self {
        self.tracker_clients = self.tracker_clients.with_github_api(api);
        self
    }

    pub fn with_linear_api(mut self, api: SharedLinearApi) -> Self {
        self.tracker_clients = self.tracker_clients.with_linear_api(api);
        self
    }

    pub fn with_jira_api(mut self, api: SharedJiraApi) -> Self {
        self.tracker_clients = self.tracker_clients.with_jira_api(api);
        self
    }

    pub async fn run_once(&self) -> Result<AutomationRunReport> {
        let _lock = AutomationLock::acquire(&self.base)?;
        self.run_cycle().await
    }

    pub async fn run_loop(&self) -> Result<AutomationRunReport> {
        let _lock = AutomationLock::acquire(&self.base)?;
        loop {
            let report = self.run_cycle().await?;
            if !report.enabled {
                return Ok(report);
            }
            sleep(StdDuration::from_secs(report.poll_interval_seconds)).await;
        }
    }

    async fn run_cycle(&self) -> Result<AutomationRunReport> {
        self.run_cycle_at(OffsetDateTime::now_utc()).await
    }

    async fn run_cycle_at(&self, now: OffsetDateTime) -> Result<AutomationRunReport> {
        let config = crate::harness_config::load_validated_forgra_config(&self.base)?.automation;
        let mut state = load_automation_state(&self.base)?;
        state.last_evaluated_at = Some(now);
        if !config.enabled {
            save_automation_state(&self.base, &state)?;
            return Ok(AutomationRunReport::empty(
                false,
                now,
                config.poll_interval_seconds,
                config.max_active_tasks,
            ));
        }

        let delivery_reconciliation = reconcile_pending_task_deliveries(&self.base)?;
        let existing_tasks = load_task_metadata(&self.base)?;
        let task_summary = summarize_automation_tasks(&existing_tasks);
        let recovery_limit = config
            .max_active_tasks
            .saturating_sub(task_summary.unrecoverable_occupied_count);
        let mut report = AutomationRunReport::empty(
            true,
            now,
            config.poll_interval_seconds,
            config.max_active_tasks,
        );
        append_delivery_reconciliation_errors(&mut report, delivery_reconciliation.errors);
        let rule_map = config
            .rules
            .iter()
            .map(|rule| (rule.id.clone(), rule))
            .collect::<BTreeMap<_, _>>();
        let mut launches = recover_prepared_automation_launches(
            &existing_tasks,
            &rule_map,
            &mut state,
            recovery_limit,
            now,
            &mut report,
        )?;
        let recovering_rules = launches
            .iter()
            .map(|launch| launch.rule_id.clone())
            .collect::<BTreeSet<_>>();
        let mut unfinished_count = task_summary.occupied_count;
        let unfinished_rules = task_summary.unfinished_rule_ids;

        for rule in &config.rules {
            state.rule_mut(&rule.id).last_evaluated_at = Some(now);
            if recovering_rules.contains(&rule.id) {
                continue;
            }
            if !rule.enabled {
                report.skipped.push(AutomationSkippedRule {
                    rule_id: rule.id.clone(),
                    reason: "rule disabled".to_owned(),
                    fire_key: None,
                });
                continue;
            }
            if unfinished_rules.contains(&rule.id) {
                let skipped_fire_key = self.skip_due_rule_for_overlap(rule, &mut state, now)?;
                report.skipped.push(AutomationSkippedRule {
                    rule_id: rule.id.clone(),
                    reason: "unfinished automation task already exists for rule".to_owned(),
                    fire_key: skipped_fire_key,
                });
                continue;
            }
            if unfinished_count >= config.max_active_tasks {
                report.skipped.push(AutomationSkippedRule {
                    rule_id: rule.id.clone(),
                    reason: "automation max_active_tasks reached".to_owned(),
                    fire_key: None,
                });
                continue;
            }

            match self.evaluate_rule(
                rule,
                &mut state,
                now,
                config.max_active_tasks,
                &mut unfinished_count,
            ) {
                Ok(rule_launches) => launches.extend(rule_launches),
                Err(error) => {
                    record_rule_error(&mut state, &mut report, &rule.id, error, None);
                }
            }
        }

        save_automation_state(&self.base, &state)?;

        record_launch_outcomes(
            &mut state,
            &mut report,
            execute_prepared_automation_launches(self.base.clone(), launches).await,
        );
        save_automation_state(&self.base, &state)?;

        let delivery_reconciliation = reconcile_pending_task_deliveries(&self.base)?;
        append_delivery_reconciliation_errors(&mut report, delivery_reconciliation.errors);
        let queue_report = QueueExecutor::new(self.base.clone(), HarnessAdapterMap::real())
            .with_options(QueueExecutorOptions {
                remote_push_after_task_delivery: read_remote_push_after_task_delivery(&self.base),
                ..QueueExecutorOptions::default()
            })
            .drain()
            .await?;
        report.queue = Some(queue_report);
        Ok(report)
    }

    fn evaluate_rule(
        &self,
        rule: &AutomationRuleConfig,
        state: &mut AutomationState,
        now: OffsetDateTime,
        max_active_tasks: usize,
        unfinished_count: &mut usize,
    ) -> Result<Vec<PreparedAutomationLaunch>> {
        match &rule.trigger {
            AutomationTriggerConfig::Schedule { .. } => {
                let Some(candidate) = schedule_candidate(rule, state, now)? else {
                    return Ok(Vec::new());
                };
                if *unfinished_count >= max_active_tasks {
                    return Ok(Vec::new());
                }
                let launch = self.prepare_launch(rule, candidate, state, now)?;
                *unfinished_count += 1;
                Ok(vec![launch])
            }
            AutomationTriggerConfig::TrackerIssue { connector_id, .. } => {
                let mut launches = Vec::new();
                let candidates = self
                    .tracker_clients
                    .list_candidates(&self.base, rule, connector_id)
                    .with_context(|| {
                        format!(
                            "listing tracker issues for connector '{connector_id}' in rule '{}'",
                            rule.id
                        )
                    })?;
                for candidate in candidates {
                    if *unfinished_count >= max_active_tasks {
                        break;
                    }
                    if state
                        .rule_mut(&rule.id)
                        .fired_keys
                        .contains(&candidate.fire_key(rule))
                    {
                        continue;
                    }
                    let launch = self.prepare_launch(rule, candidate, state, now)?;
                    *unfinished_count += 1;
                    launches.push(launch);
                }
                Ok(launches)
            }
        }
    }

    fn prepare_launch(
        &self,
        rule: &AutomationRuleConfig,
        candidate: AutomationCandidate,
        state: &mut AutomationState,
        now: OffsetDateTime,
    ) -> Result<PreparedAutomationLaunch> {
        let fire_key = candidate.fire_key(rule);
        let rendered_prompt = render_prompt_template(&rule.action.prompt_template, &candidate)?;
        let target = resolve_action_target(&self.base, &rule.action)?;
        let labels = normalize_labels(rule.action.labels.iter().map(String::as_str))?;
        let mut options = TaskOptions::default()
            .with_labels(labels)
            .with_serial(rule.action.serial)
            .with_automation(rule.action.automation)
            .with_automation_source(candidate.automation_source(rule, &fire_key, now));
        if let Some(source) = candidate.tracker_source() {
            options = options.with_tracker_source(source);
        }
        let input = WorkflowInput {
            user_prompt: rendered_prompt,
            target,
            input: None,
            image_attachments: Vec::new(),
        };
        let next_due = match candidate {
            AutomationCandidate::Schedule { due_at } => {
                Some(next_schedule_due_after(rule, due_at, now)?)
            }
            AutomationCandidate::TrackerIssue { .. } => None,
        };
        prepare_automation_launch(
            &self.base,
            state,
            AutomationLaunchRequest {
                workflow_id: rule.action.workflow_id.clone(),
                input,
                jobs: rule.action.jobs,
                options,
                rule_id: rule.id.clone(),
                fire_key,
                fired_at: now,
                next_due,
            },
        )
    }

    fn skip_due_rule_for_overlap(
        &self,
        rule: &AutomationRuleConfig,
        state: &mut AutomationState,
        now: OffsetDateTime,
    ) -> Result<Option<String>> {
        if !matches!(rule.trigger, AutomationTriggerConfig::Schedule { .. }) {
            return Ok(None);
        }
        let Some(candidate) = peek_schedule_candidate(rule, state, now)? else {
            return Ok(None);
        };
        Ok(Some(candidate.fire_key(rule)))
    }
}

fn append_delivery_reconciliation_errors(report: &mut AutomationRunReport, errors: Vec<String>) {
    report.errors.extend(
        errors
            .into_iter()
            .map(|error| AutomationRuleError::new("task_delivery_reconciliation", error, None)),
    );
}

fn record_rule_error(
    state: &mut AutomationState,
    report: &mut AutomationRunReport,
    rule_id: &str,
    error: anyhow::Error,
    fire_key: Option<String>,
) {
    let message = format!("{error:#}");
    state.rule_mut(rule_id).last_error = Some(message.clone());
    report
        .errors
        .push(AutomationRuleError::new(rule_id, message, fire_key));
}

fn record_launch_outcomes(
    state: &mut AutomationState,
    report: &mut AutomationRunReport,
    completed_launches: Vec<CompletedAutomationLaunch>,
) {
    for completed in completed_launches {
        match completed.outcome {
            Ok(outcome) => {
                report.launched_tasks.push(AutomationLaunchedTask {
                    rule_id: completed.rule_id.clone(),
                    fire_key: completed.fire_key,
                    task_id: outcome.task_id,
                    task_dir: outcome.task_dir,
                    status: outcome.status,
                });
                state.rule_mut(&completed.rule_id).last_error = None;
            }
            Err(error) => record_rule_error(
                state,
                report,
                &completed.rule_id,
                error,
                Some(completed.fire_key),
            ),
        }
    }
    report.launched = report.launched_tasks.len();
}

pub async fn run_automation(base: Utf8PathBuf, once: bool) -> Result<AutomationRunReport> {
    let operator = AutomationOperator::new(base);
    if once {
        operator.run_once().await
    } else {
        operator.run_loop().await
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::super::state::automation_status;
    use super::super::types::{
        AutomationRuleState, AutomationRuleStatus, EverySchedule, WeeklyAtConfig,
    };
    use super::*;
    use time::{Duration, Time};
    use uuid::Uuid;

    use crate::artifacts::{
        ArtifactStore, AutomationTaskSource, AutomationTriggerKind, StepStatus, TaskKind,
        TaskMetadata, TaskStatus, forgra_root, write_json,
    };
    use crate::automation::schedule::format_datetime;
    use crate::automation::test_support::schedule_rule;
    use crate::connectors::{TrackerItemSource, TrackerProvider};
    use crate::git::GitRepo;
    use crate::launch_manifest::{
        TuiLaunchOperation, read_tui_launch_manifest, tui_launch_manifest_path,
    };
    use crate::queue::enqueue_task_commit;
    use crate::workflows::types::{
        HarnessKind, ImplementationResult, PermissionPosture, RunChecksResult, Step, StepMode,
        TaskAutomationMode, ToolSpec, WorkflowGraph,
    };

    #[test]
    fn automation_operator_remains_clone() {
        fn assert_clone<T: Clone>() {}

        assert_clone::<AutomationOperator>();
    }

    #[tokio::test]
    async fn disabled_loop_returns_exact_persisted_cycle_report() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        write_json(
            forgra_root(&root).join("config.json"),
            &serde_json::json!({
                "automation": {
                    "enabled": false,
                    "poll_interval_seconds": 37,
                    "max_active_tasks": 7
                }
            }),
        )
        .unwrap();

        let report = AutomationOperator::new(root.clone())
            .run_loop()
            .await
            .unwrap();
        let state = load_automation_state(&root).unwrap();
        let json = serde_json::to_value(&report).unwrap();

        assert!(!report.enabled);
        assert_eq!(report.evaluated_at, state.last_evaluated_at.unwrap());
        assert_eq!(report.poll_interval_seconds, 37);
        assert_eq!(report.max_active_tasks, 7);
        assert_eq!(json["poll_interval_seconds"], 37);
        assert_eq!(json["max_active_tasks"], 7);
        assert_eq!(
            json["evaluated_at"],
            serde_json::to_value(report.evaluated_at).unwrap()
        );
    }

    #[test]
    fn operator_prepares_provider_neutral_tracker_launch() {
        let (_temp, root) = crate::test_support::temp_git_repo();
        let operator = AutomationOperator::new(root.clone());
        let rule = schedule_rule(
            AutomationTriggerConfig::TrackerIssue {
                connector_id: "tracker-main".to_owned(),
                labels_any: Vec::new(),
                labels_all: Vec::new(),
                labels_none: Vec::new(),
            },
            "{{issue.title}}",
        );
        let candidate = AutomationCandidate::TrackerIssue {
            source: TrackerItemSource {
                connector_id: Some("tracker-main".to_owned()),
                provider: TrackerProvider::Linear,
                remote_id: "issue-1".to_owned(),
                remote_key: "ENG-1".to_owned(),
                url: "https://linear.app/acme/issue/ENG-1".to_owned(),
                original_labels: vec!["Needs Review".to_owned()],
                labels: vec!["needs-review".to_owned()],
            },
            title: "Fix tracker issue".to_owned(),
            body: Some("Body".to_owned()),
        };
        let mut state = AutomationState::new();
        let now = OffsetDateTime::from_unix_timestamp(1_700_000_000).unwrap();

        let launch = operator
            .prepare_launch(&rule, candidate, &mut state, now)
            .unwrap();

        let tasks = load_task_metadata(&root).unwrap();
        assert_eq!(tasks.len(), 1);
        assert_eq!(tasks[0].metadata.id, launch.task_id);
        let tracker_source = tasks[0].metadata.tracker_source.as_ref().unwrap();
        assert_eq!(tracker_source.provider, TrackerProvider::Linear);
        assert_eq!(tracker_source.connector_id.as_deref(), Some("tracker-main"));
        assert_eq!(tracker_source.remote_id, "issue-1");
        assert_eq!(tracker_source.remote_key, "ENG-1");
        assert!(tasks[0].metadata.github_source.is_none());
        assert!(
            state.rules["nightly"]
                .fired_keys
                .contains("tracker_issue:nightly:tracker-main:linear:issue-1")
        );
    }

    #[tokio::test]
    async fn ignored_legacy_auto_learn_config_does_not_launch_or_create_rule_state() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let now = OffsetDateTime::from_unix_timestamp(1_700_000_000).unwrap();
        write_json(
            forgra_root(&root).join("config.json"),
            &serde_json::json!({
                "automation": {
                    "enabled": true,
                    "auto_learn": { "interval": "none" }
                }
            }),
        )
        .unwrap();

        let report = AutomationOperator::new(root.clone())
            .run_cycle_at(now)
            .await
            .unwrap();

        assert_eq!(report.launched, 0);
        assert!(report.launched_tasks.is_empty());
        assert!(report.skipped.is_empty());
        assert!(
            !load_automation_state(&root)
                .unwrap()
                .rules
                .contains_key("__auto_learn")
        );
    }

    #[tokio::test]
    async fn automation_reports_busy_queue_without_error() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let now = OffsetDateTime::from_unix_timestamp(1_700_000_000).unwrap();
        write_json(
            forgra_root(&root).join("config.json"),
            &serde_json::json!({
                "automation": {
                    "enabled": true,
                    "auto_learn": { "interval": "none" }
                }
            }),
        )
        .unwrap();
        let queue_store = crate::queue::QueueStore::new(root.clone());
        queue_store.ensure().unwrap();
        write_json(
            queue_store.drain_lock_path(),
            &serde_json::json!({
                "pid": std::process::id(),
                "started_at": format_datetime(now),
                "token": "automation-test"
            }),
        )
        .unwrap();

        let report = AutomationOperator::new(root)
            .run_cycle_at(now)
            .await
            .unwrap();

        assert!(report.errors.is_empty());
        let queue = report.queue.expect("queue report");
        assert!(queue.busy.is_some());
        assert_eq!(queue.processed, 0);
    }

    #[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
    #[tokio::test]
    async fn automation_queue_rework_leaves_task_durably_launchable() {
        let (_temp, root) = crate::test_support::temp_git_repo();
        let repo = GitRepo::require(&root).unwrap();
        let graph = WorkflowGraph::builder()
            .steps([
                Step::harness::<ImplementationResult>(
                    "implement",
                    HarnessKind::FakeCodex,
                    "implement",
                    Vec::new(),
                    StepMode::Mutating,
                    StdDuration::from_secs(1),
                    PermissionPosture::WorkspaceWrite,
                )
                .unwrap(),
                Step::tool::<RunChecksResult>(
                    "checks",
                    ToolSpec::RunChecks { commands: vec![] },
                    vec!["implement".to_owned()],
                    StepMode::ReadOnly,
                )
                .unwrap(),
                Step::git_tool(
                    "git",
                    "checks",
                    vec![],
                    "workflow.plan_implement_review.git",
                    vec!["implement".to_owned(), "checks".to_owned()],
                    StdDuration::from_secs(1),
                )
                .unwrap(),
            ])
            .final_step("git")
            .build()
            .unwrap();
        let runtime_options = TaskOptions::default()
            .with_labels(["automation-rework".to_owned()])
            .with_automation(TaskAutomationMode::Automatic);
        let mut metadata = TaskMetadata::new("workflow", root.clone(), None, TaskKind::Workflow, 1);
        metadata.status = TaskStatus::Completed;
        metadata.graph = Some(graph.clone());
        metadata.runtime_options = Some(runtime_options.clone());
        metadata.steps = graph
            .steps()
            .iter()
            .map(crate::artifacts::StepTaskMetadata::pending)
            .collect();
        for step in &mut metadata.steps {
            step.status = StepStatus::Completed;
            step.attempts = 1;
        }
        let worktree = repo.create_worktree(metadata.id, "implement").unwrap();
        fs::write(worktree.join("README.md"), "automation queue rework\n").unwrap();
        let patch = GitRepo::diff_binary(&worktree).unwrap();
        let store = ArtifactStore::create(&root, &metadata).unwrap();
        let patch_rel = store.write_patch_artifacts("git", &patch).unwrap();
        metadata.step_mut("implement").unwrap().worktree = Some(worktree);
        metadata.step_mut("git").unwrap().patch = patch_rel;
        store.replace_metadata(&metadata).unwrap();

        write_json(
            forgra_root(&root).join("config.json"),
            &serde_json::json!({
                "automation": {
                    "enabled": true,
                    "auto_learn": { "interval": "none" }
                },
                "queue": {
                    "checks": [[
                        "git", "diff", "--cached", "--exit-code", "--", "README.md"
                    ]]
                }
            }),
        )
        .unwrap();
        enqueue_task_commit(&root, metadata.id, crate::artifacts::FINAL_PATCH_SELECTOR).unwrap();

        let now = OffsetDateTime::from_unix_timestamp(1_700_000_000).unwrap();
        let report = AutomationOperator::new(root.clone())
            .run_cycle_at(now)
            .await
            .unwrap();

        let queue = report.queue.expect("automation queue report");
        assert_eq!(queue.reworked_task_ids, [metadata.id]);
        assert_eq!(store.read_metadata().unwrap().status, TaskStatus::Queued);
        let manifest = read_tui_launch_manifest(store.root()).unwrap();
        assert!(matches!(
            manifest.operation,
            TuiLaunchOperation::Resume { .. }
        ));
        assert_eq!(manifest.workflow_options(), Some(&runtime_options));
    }

    struct OverlapRetrySkipResult {
        report: AutomationRunReport,
        rule_state: AutomationRuleState,
        status_rule: AutomationRuleStatus,
        task_ids: Vec<Uuid>,
        task_manifest_exists: bool,
    }

    async fn run_overlap_retry_skip_case(
        trigger: AutomationTriggerConfig,
        now: OffsetDateTime,
        initial_rule_state: Option<AutomationRuleState>,
    ) -> OverlapRetrySkipResult {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let rule = schedule_rule(trigger, "Task at {{schedule.due_at}}");
        write_json(
            forgra_root(&root).join("config.json"),
            &serde_json::json!({
                "automation": {
                    "enabled": true,
                    "poll_interval_seconds": 30,
                    "max_active_tasks": 4,
                    "rules": [rule]
                }
            }),
        )
        .unwrap();
        if let Some(rule_state) = initial_rule_state {
            let mut state = AutomationState::new();
            state.rules.insert("nightly".to_owned(), rule_state);
            save_automation_state(&root, &state).unwrap();
        }

        let mut metadata = TaskMetadata::new(
            "ask",
            root.clone(),
            None,
            crate::artifacts::TaskKind::Workflow,
            1,
        );
        metadata.set_status(TaskStatus::Running);
        metadata.automation_source = Some(AutomationTaskSource {
            rule_id: "nightly".to_owned(),
            trigger_kind: AutomationTriggerKind::Schedule,
            fire_key: "schedule:nightly:running".to_owned(),
            fired_at: now - Duration::hours(1),
            tracker_issue: None,
            github_issue: None,
        });
        let running_task_id = metadata.id;
        let store = crate::artifacts::ArtifactStore::create(&root, &metadata).unwrap();
        let task_dir = store.root().to_path_buf();
        assert!(!tui_launch_manifest_path(&task_dir).exists());

        let report = AutomationOperator::new(root.clone())
            .run_cycle_at(now)
            .await
            .unwrap();
        let saved_state = load_automation_state(&root).unwrap();
        let status = automation_status(&root).unwrap();
        let tasks = load_task_metadata(&root).unwrap();

        assert_eq!(
            tasks
                .iter()
                .map(|entry| entry.metadata.id)
                .collect::<Vec<_>>(),
            vec![running_task_id]
        );

        OverlapRetrySkipResult {
            report,
            rule_state: saved_state.rules.get("nightly").unwrap().clone(),
            status_rule: status
                .rules
                .into_iter()
                .find(|rule| rule.id == "nightly")
                .unwrap(),
            task_ids: tasks.iter().map(|entry| entry.metadata.id).collect(),
            task_manifest_exists: tui_launch_manifest_path(&task_dir).exists(),
        }
    }

    fn seeded_schedule_state(
        due_at: OffsetDateTime,
        last_fire_key: &str,
        last_fired_at: OffsetDateTime,
    ) -> AutomationRuleState {
        AutomationRuleState {
            next_due: Some(due_at),
            last_fired_at: Some(last_fired_at),
            last_fire_key: Some(last_fire_key.to_owned()),
            fired_keys: BTreeSet::from([last_fire_key.to_owned()]),
            last_error: Some("previous error".to_owned()),
            ..AutomationRuleState::default()
        }
    }

    fn assert_overlap_retry_skip_report(result: &OverlapRetrySkipResult, expected_fire_key: &str) {
        assert_eq!(result.report.launched, 0);
        assert!(result.report.launched_tasks.is_empty());
        assert_eq!(result.report.skipped.len(), 1);
        assert_eq!(result.report.skipped[0].rule_id, "nightly");
        assert_eq!(
            result.report.skipped[0].reason,
            "unfinished automation task already exists for rule"
        );
        assert_eq!(
            result.report.skipped[0].fire_key.as_deref(),
            Some(expected_fire_key)
        );
        assert_eq!(result.task_ids.len(), 1);
        assert!(!result.task_manifest_exists);
    }

    #[tokio::test]
    async fn every_schedule_overlap_retry_skip_initializes_due_without_consuming() {
        let now = OffsetDateTime::from_unix_timestamp(1_700_000_000).unwrap();
        let expected_fire_key = format!("schedule:nightly:{}", format_datetime(now));

        let result = run_overlap_retry_skip_case(
            AutomationTriggerConfig::Schedule {
                every: Some(EverySchedule { seconds: 60 }),
                daily_at: None,
                weekly_at: None,
            },
            now,
            None,
        )
        .await;

        assert_overlap_retry_skip_report(&result, &expected_fire_key);
        assert_eq!(result.rule_state.next_due, Some(now));
        assert!(result.rule_state.fired_keys.is_empty());
        assert!(!result.rule_state.fired_keys.contains(&expected_fire_key));
        assert!(result.rule_state.last_fire_key.is_none());
        assert!(result.rule_state.last_fired_at.is_none());
        assert!(result.rule_state.last_error.is_none());
        assert_eq!(result.status_rule.next_due, Some(now));
        assert!(result.status_rule.last_fire_key.is_none());
        assert!(result.status_rule.last_fired_at.is_none());
        assert!(result.status_rule.last_error.is_none());
        assert_eq!(result.status_rule.fired_key_count, 0);
    }

    #[tokio::test]
    async fn daily_schedule_overlap_retry_skip_preserves_due_without_consuming() {
        let now = OffsetDateTime::from_unix_timestamp(1_700_000_000).unwrap();
        let due_at = now
            .date()
            .with_time(Time::from_hms(21, 0, 0).unwrap())
            .assume_utc();
        let last_fired_at = due_at - Duration::days(1);
        let previous_fire_key = "schedule:nightly:previous";
        let expected_fire_key = format!("schedule:nightly:{}", format_datetime(due_at));

        let result = run_overlap_retry_skip_case(
            AutomationTriggerConfig::Schedule {
                every: None,
                daily_at: Some("21:00".to_owned()),
                weekly_at: None,
            },
            now,
            Some(seeded_schedule_state(
                due_at,
                previous_fire_key,
                last_fired_at,
            )),
        )
        .await;

        assert_overlap_retry_skip_report(&result, &expected_fire_key);
        assert_eq!(result.rule_state.next_due, Some(due_at));
        assert_eq!(
            result.rule_state.fired_keys,
            BTreeSet::from([previous_fire_key.to_owned()])
        );
        assert!(!result.rule_state.fired_keys.contains(&expected_fire_key));
        assert_eq!(
            result.rule_state.last_fire_key.as_deref(),
            Some(previous_fire_key)
        );
        assert_eq!(result.rule_state.last_fired_at, Some(last_fired_at));
        assert_eq!(
            result.rule_state.last_error.as_deref(),
            Some("previous error")
        );
        assert_eq!(result.status_rule.next_due, Some(due_at));
        assert_eq!(
            result.status_rule.last_fire_key.as_deref(),
            Some(previous_fire_key)
        );
        assert_eq!(result.status_rule.last_fired_at, Some(last_fired_at));
        assert_eq!(
            result.status_rule.last_error.as_deref(),
            Some("previous error")
        );
        assert_eq!(result.status_rule.fired_key_count, 1);
    }

    #[tokio::test]
    async fn weekly_schedule_overlap_retry_skip_preserves_due_without_consuming() {
        let now = OffsetDateTime::from_unix_timestamp(1_700_000_000).unwrap();
        let due_at = now
            .date()
            .with_time(Time::from_hms(21, 0, 0).unwrap())
            .assume_utc();
        let last_fired_at = due_at - Duration::weeks(1);
        let previous_fire_key = "schedule:nightly:previous";
        let expected_fire_key = format!("schedule:nightly:{}", format_datetime(due_at));

        let result = run_overlap_retry_skip_case(
            AutomationTriggerConfig::Schedule {
                every: None,
                daily_at: None,
                weekly_at: Some(WeeklyAtConfig::Parts {
                    weekday: "tuesday".to_owned(),
                    time: "21:00".to_owned(),
                }),
            },
            now,
            Some(seeded_schedule_state(
                due_at,
                previous_fire_key,
                last_fired_at,
            )),
        )
        .await;

        assert_overlap_retry_skip_report(&result, &expected_fire_key);
        assert_eq!(result.rule_state.next_due, Some(due_at));
        assert_eq!(
            result.rule_state.fired_keys,
            BTreeSet::from([previous_fire_key.to_owned()])
        );
        assert!(!result.rule_state.fired_keys.contains(&expected_fire_key));
        assert_eq!(
            result.rule_state.last_fire_key.as_deref(),
            Some(previous_fire_key)
        );
        assert_eq!(result.rule_state.last_fired_at, Some(last_fired_at));
        assert_eq!(
            result.rule_state.last_error.as_deref(),
            Some("previous error")
        );
        assert_eq!(result.status_rule.next_due, Some(due_at));
        assert_eq!(
            result.status_rule.last_fire_key.as_deref(),
            Some(previous_fire_key)
        );
        assert_eq!(result.status_rule.last_fired_at, Some(last_fired_at));
        assert_eq!(
            result.status_rule.last_error.as_deref(),
            Some("previous error")
        );
        assert_eq!(result.status_rule.fired_key_count, 1);
    }
}
