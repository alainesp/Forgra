use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration as StdDuration;

use anyhow::Result;
use camino::{Utf8Path, Utf8PathBuf};
use time::OffsetDateTime;
use tokio::time::sleep;

use super::candidate::{AutomationCandidate, render_prompt_template, resolve_action_target};
use super::launch::{
    AutomationLaunchRequest, CompletedAutomationLaunch, PreparedAutomationLaunch,
    execute_prepared_automation_launches, prepare_automation_launch,
    recover_prepared_automation_launches,
};
use super::lock::AutomationLock;
use super::schedule::{next_schedule_due_after, schedule_candidate};
use super::state::{load_automation_state, save_automation_state};
#[cfg(test)]
use super::tasks::load_task_metadata;
use super::tasks::{assess_automation_tasks, reconcile_after_launches, scan_task_metadata};
use super::tracker::AutomationTrackerClients;
use super::types::{
    AutomationLaunchedTask, AutomationRuleConfig, AutomationRuleError, AutomationRunReport,
    AutomationSkippedRule, AutomationState, AutomationTriggerConfig,
};
use crate::connectors::{SharedJiraApi, SharedLinearApi};
use crate::github::SharedGitHubApi;
use crate::harness_adapters::HarnessAdapterMap;
use crate::labels::normalize_labels;
use crate::launch_manifest::LaunchStorageError;
use crate::queue::{QueueExecutor, QueueExecutorOptions};
use crate::runtime_config::tui_document::read_remote_push_after_task_delivery;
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
        self.run_cycle_with(now, HarnessAdapterMap::real(), prepare_automation_launch)
            .await
    }

    pub(super) async fn run_cycle_with(
        &self,
        now: OffsetDateTime,
        adapters: HarnessAdapterMap,
        prepare: fn(
            &Utf8Path,
            &mut AutomationState,
            AutomationLaunchRequest,
        ) -> Result<PreparedAutomationLaunch>,
    ) -> Result<AutomationRunReport> {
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

        let mut report = AutomationRunReport::empty(
            true,
            now,
            config.poll_interval_seconds,
            config.max_active_tasks,
        );
        let remote_push_after_task_delivery = read_remote_push_after_task_delivery(&self.base)?;
        let entries = match scan_task_metadata(&self.base, &mut report.errors) {
            Ok(entries) => entries,
            Err(error) if error.is::<crate::artifacts::UnsupportedRecord>() => {
                report.errors.push(AutomationRuleError::new(
                    "task_metadata",
                    format!("{error:#}"),
                    None,
                ));
                self.drain_queue(adapters, remote_push_after_task_delivery, &mut report)
                    .await?;
                return Ok(report);
            }
            Err(error) => return Err(error),
        };
        let paused = report
            .errors
            .iter()
            .map(|e| e.rule_id.clone())
            .collect::<BTreeSet<_>>();
        // Count live owners and occupied slots even when their rule cannot launch.
        let mut tasks = assess_automation_tasks(&entries)?;
        let pending = tasks.pending.len();
        tasks.pending.retain(|task| {
            !task
                .metadata
                .automation_source
                .as_ref()
                .is_some_and(|s| paused.contains(&s.rule_id))
        });
        tasks.reserved += report.errors.len() + pending - tasks.pending.len();
        tasks.unfinished_rule_ids.extend(paused);
        for error in tasks.errors.drain(..) {
            if error.fire_key.is_some() {
                tasks.unfinished_rule_ids.insert(error.rule_id.clone());
                report.record_error(&mut state, &error.rule_id, error.message, error.fire_key);
            } else {
                report.errors.push(error);
            }
        }
        let rule_map = config
            .rules
            .iter()
            .map(|rule| (rule.id.clone(), rule))
            .collect::<BTreeMap<_, _>>();
        let capacity = config.max_active_tasks.saturating_sub(tasks.reserved);
        let mut launches = recover_prepared_automation_launches(
            &mut tasks,
            &rule_map,
            &mut state,
            capacity,
            now,
            &mut report,
        )?;
        let recovering_rules = launches
            .iter()
            .map(|launch| launch.rule_id.clone())
            .collect::<BTreeSet<_>>();

        for rule in &config.rules {
            state.rule_mut(&rule.id).last_evaluated_at = Some(now);
            if !rule.enabled {
                report.skipped.push(AutomationSkippedRule {
                    rule_id: rule.id.clone(),
                    reason: "rule disabled".to_owned(),
                    fire_key: None,
                });
                continue;
            }
            // Schedules keep their phase even when no launch can be admitted.
            let due = if matches!(rule.trigger, AutomationTriggerConfig::Schedule { .. }) {
                match schedule_candidate(rule, &mut state, now) {
                    Ok(due) => due,
                    Err(error) => {
                        report.record_error(&mut state, &rule.id, format!("{error:#}"), None);
                        continue;
                    }
                }
            } else {
                None
            };
            if recovering_rules.contains(&rule.id) {
                continue;
            }
            let skip = if tasks.unfinished_rule_ids.contains(&rule.id) {
                Some("unfinished automation task already exists for rule")
            } else if launches.len() >= capacity {
                Some("automation max_active_tasks reached")
            } else {
                tasks.serial_skip_reason(false)
            };
            if let Some(reason) = skip {
                report.skipped.push(AutomationSkippedRule {
                    rule_id: rule.id.clone(),
                    reason: reason.to_owned(),
                    fire_key: due.map(|(_, key)| key),
                });
                continue;
            }
            let issues = match &rule.trigger {
                AutomationTriggerConfig::Schedule { .. } => Vec::new(),
                AutomationTriggerConfig::TrackerIssue { connector_id, .. } => {
                    match self
                        .tracker_clients
                        .list_candidates(&self.base, rule, connector_id)
                    {
                        Ok(candidates) => candidates,
                        Err(error) if error.is::<LaunchStorageError>() => return Err(error),
                        Err(error) => {
                            let message = format!(
                                "listing tracker issues for connector '{connector_id}' in rule '{}': {error:#}",
                                rule.id
                            );
                            report.record_error(&mut state, &rule.id, message, None);
                            continue;
                        }
                    }
                }
            };
            let issues = issues.into_iter().map(|candidate| {
                let key = candidate.fire_key(rule);
                (candidate, key)
            });
            for (candidate, fire_key) in due.into_iter().chain(issues) {
                if launches.len() >= capacity {
                    break;
                }
                if state.rules[&rule.id].fired_keys.contains(&fire_key) {
                    continue;
                }
                if let Some(reason) = tasks.serial_skip_reason(rule.action.serial) {
                    report.skipped.push(AutomationSkippedRule {
                        rule_id: rule.id.clone(),
                        reason: reason.to_owned(),
                        fire_key: Some(fire_key),
                    });
                    break;
                }
                match self
                    .launch_request(rule, candidate, &fire_key, now)
                    .and_then(|request| prepare(&self.base, &mut state, request))
                {
                    Ok(launch) => launches.push(launch),
                    Err(error) if error.is::<crate::checkout_gate::Deferred>() => {
                        report.skipped.push(AutomationSkippedRule {
                            rule_id: rule.id.clone(),
                            reason: error.to_string(),
                            fire_key: Some(fire_key),
                        });
                        break;
                    }
                    Err(error) if error.is::<LaunchStorageError>() => return Err(error),
                    Err(error) => {
                        report.record_error(
                            &mut state,
                            &rule.id,
                            format!("{error:#}"),
                            Some(fire_key),
                        );
                        break;
                    }
                }
            }
        }

        save_automation_state(&self.base, &state)?;

        record_launch_outcomes(
            &mut state,
            &mut report,
            execute_prepared_automation_launches(self.base.clone(), launches, adapters.clone())
                .await?,
        );
        save_automation_state(&self.base, &state)?;

        if let Err(error) = reconcile_after_launches(&self.base, &mut report.errors) {
            if !error.is::<crate::artifacts::UnsupportedRecord>() {
                return Err(error);
            }
            report.errors.push(AutomationRuleError::new(
                "task_metadata",
                format!("{error:#}"),
                None,
            ));
        }
        self.drain_queue(adapters, remote_push_after_task_delivery, &mut report)
            .await?;
        Ok(report)
    }

    async fn drain_queue(
        &self,
        adapters: HarnessAdapterMap,
        remote_push_after_task_delivery: bool,
        report: &mut AutomationRunReport,
    ) -> Result<()> {
        match QueueExecutor::new(self.base.clone(), adapters)
            .with_options(QueueExecutorOptions {
                remote_push_after_task_delivery,
                ..QueueExecutorOptions::default()
            })
            .drain()
            .await
        {
            Ok(queue) => report.queue = Some(queue),
            Err(error) if error.is::<crate::artifacts::UnsupportedRecord>() => {
                report.errors.push(AutomationRuleError::new(
                    "queue",
                    format!("{error:#}"),
                    None,
                ));
            }
            Err(error) => return Err(error),
        }
        Ok(())
    }

    fn launch_request(
        &self,
        rule: &AutomationRuleConfig,
        candidate: AutomationCandidate,
        fire_key: &str,
        now: OffsetDateTime,
    ) -> Result<AutomationLaunchRequest> {
        let rendered_prompt = render_prompt_template(&rule.action.prompt_template, &candidate)?;
        let target = resolve_action_target(&self.base, &rule.action);
        let labels = normalize_labels(rule.action.labels.iter().map(String::as_str))?;
        let mut options = TaskOptions::default()
            .with_labels(labels)
            .with_serial(rule.action.serial)
            .with_automation(rule.action.automation)
            .with_automation_source(candidate.automation_source(rule, fire_key, now));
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
            AutomationCandidate::TrackerIssue { source, .. } => {
                options = options.with_tracker_source(source);
                None
            }
        };
        Ok(AutomationLaunchRequest {
            workflow_id: rule.action.workflow_id.clone(),
            input,
            jobs: rule.action.jobs,
            options,
            rule_id: rule.id.clone(),
            fire_key: fire_key.to_owned(),
            fired_at: now,
            next_due,
        })
    }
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
                    rule_id: completed.rule_id,
                    fire_key: completed.fire_key,
                    task_id: outcome.task_id,
                    task_dir: outcome.task_dir,
                    status: outcome.status,
                });
            }
            Err(error) if error.is::<crate::checkout_gate::Deferred>() => {
                report.skipped.push(AutomationSkippedRule {
                    rule_id: completed.rule_id,
                    reason: format!("{error:#}"),
                    fire_key: Some(completed.fire_key),
                });
            }
            Err(error) => report.record_error(
                state,
                &completed.rule_id,
                format!("{error:#}"),
                Some(completed.fire_key),
            ),
        }
    }
    let failed = report
        .errors
        .iter()
        .map(|error| &error.rule_id)
        .collect::<BTreeSet<_>>();
    for task in &report.launched_tasks {
        if !failed.contains(&task.rule_id) {
            state.rule_mut(&task.rule_id).last_error = None;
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
    use crate::automation::test_support::{
        configure, fake_ask, interval_rule, prepared_automation_task, recovery_report,
        schedule_rule,
    };
    use crate::connectors::{TrackerItemSource, TrackerProvider};
    use crate::git::GitRepo;
    use crate::launch_manifest::{
        TuiLaunchOperation, read_tui_launch_manifest, tui_launch_manifest_path,
    };
    use crate::queue::enqueue_task_commit;
    use crate::workflows::types::{
        HarnessKind, ImplementationResult, PermissionPosture, RunTestsResult, Step, StepMode,
        TaskAutomationMode, ToolSpec, WorkflowGraph,
    };

    #[test]
    fn only_a_later_clean_launch_cycle_clears_the_latest_rule_error() {
        let now = OffsetDateTime::UNIX_EPOCH;
        let success = || CompletedAutomationLaunch {
            rule_id: "tracker".to_owned(),
            fire_key: "ok".to_owned(),
            outcome: Ok(crate::task_runner::TaskOutcome {
                task_id: Uuid::new_v4(),
                task_dir: "task".into(),
                status: TaskStatus::Completed,
            }),
        };
        let failure = |message: &str| CompletedAutomationLaunch {
            rule_id: "tracker".to_owned(),
            fire_key: "bad".to_owned(),
            outcome: Err(anyhow::anyhow!("{message}")),
        };
        let mut state = AutomationState::default();
        let mut report = recovery_report(now);
        record_launch_outcomes(
            &mut state,
            &mut report,
            vec![failure("first"), failure("second"), success()],
        );
        assert_eq!(report.launched, 1);
        assert_eq!(report.errors.len(), 2);
        record_launch_outcomes(&mut state, &mut recovery_report(now), vec![]);
        assert_eq!(state.rules["tracker"].last_error.as_deref(), Some("second"));
        record_launch_outcomes(&mut state, &mut recovery_report(now), vec![success()]);
        assert!(state.rules["tracker"].last_error.is_none());
    }

    #[tokio::test]
    async fn preparation_storage_failures_stop_before_saving_state_or_draining_the_queue() {
        let (_temp, root) = crate::test_support::temp_git_repo();
        let now = OffsetDateTime::UNIX_EPOCH;
        configure(
            &root,
            2,
            &[interval_rule("nightly"), interval_rule("other")],
        );
        let operator = AutomationOperator::new(root.clone());
        let (adapters, fake) = fake_ask(2);
        let locks = forgra_root(&root).join("task-locks");
        fs::write(&locks, "not a directory").unwrap();
        let error = operator
            .run_cycle_with(now, adapters.clone(), prepare_automation_launch)
            .await
            .unwrap_err();
        assert!(error.is::<LaunchStorageError>(), "{error:#}");
        assert!(error.is::<std::io::Error>());
        fs::remove_file(locks).unwrap();

        let _fault = crate::artifacts::set_before_persist_fault_hook(|file| {
            if file.ends_with("task.json") {
                anyhow::bail!("injected initial metadata failure");
            }
            Ok(())
        });
        let error = operator
            .run_cycle_with(now, adapters, prepare_automation_launch)
            .await
            .unwrap_err();
        assert!(error.is::<LaunchStorageError>(), "{error:#}");
        assert!(format!("{error:#}").contains("injected initial metadata failure"));
        assert!(!crate::automation::automation_state_path(&root).exists());
        assert!(load_task_metadata(&root).unwrap().is_empty());
        assert!(fake.calls().is_empty());
    }

    #[tokio::test]
    async fn recovered_runner_storage_failure_retains_manifest_and_defers_serial_successor() {
        let (_temp, root) = crate::test_support::temp_git_repo();
        let now = time::macros::datetime!(2026-01-05 12:00 UTC);
        let operator = AutomationOperator::new(root.clone());
        let first = interval_rule("nightly");
        let mut serial = interval_rule("serial");
        serial.action.serial = true;
        let candidate = AutomationCandidate::Schedule { due_at: now };
        let key = candidate.fire_key(&first);
        let request = operator
            .launch_request(&first, candidate, &key, now)
            .unwrap();
        let launch =
            prepare_automation_launch(&root, &mut AutomationState::default(), request).unwrap();
        let store = ArtifactStore::open(&root, launch.task_id).unwrap();
        let mut metadata = store.read_metadata().unwrap();
        metadata.status = TaskStatus::Running;
        metadata.runtime_options = Some(TaskOptions::default().with_serial(true));
        store.replace_metadata(&metadata).unwrap();
        configure(&root, 2, &[first, serial]);
        let (adapters, fake) = fake_ask(2);
        let path = store.metadata_path();
        let fault = crate::artifacts::set_before_persist_fault_hook(move |file| {
            if file == path.as_std_path() {
                return Err(std::io::Error::other("cannot persist resume metadata").into());
            }
            Ok(())
        });
        let error = operator
            .run_cycle_with(now, adapters.clone(), prepare_automation_launch)
            .await
            .unwrap_err();
        assert!(error.is::<LaunchStorageError>(), "{error:#}");
        assert!(format!("{error:#}").contains("cannot persist resume metadata"));
        assert!(fake.calls().is_empty());
        assert_eq!(store.read_metadata().unwrap().status, TaskStatus::Running);
        assert!(matches!(
            read_tui_launch_manifest(store.root()).unwrap().operation,
            TuiLaunchOperation::Resume { .. }
        ));
        let tasks = load_task_metadata(&root).unwrap();
        assert_eq!(tasks.len(), 2);
        assert!(
            tasks
                .iter()
                .any(|task| task.metadata.status == TaskStatus::Queued)
        );
        drop(fault);
        let report = operator
            .run_cycle_with(now, adapters, prepare_automation_launch)
            .await
            .unwrap();
        assert_eq!(report.launched, 2, "{report:?}");
        assert!(report.errors.is_empty());
        assert_eq!(fake.calls(), ["ask", "ask"]);
    }

    #[tokio::test]
    async fn unreadable_metadata_stops_the_cycle_without_quarantine() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        configure(&root, 2, &[interval_rule("other")]);
        let dir = crate::artifacts::task_root(&root, Uuid::new_v4());
        let path = crate::artifacts::task_metadata_path(&dir);
        fs::create_dir_all(&path).unwrap();
        let error = AutomationOperator::new(root.clone())
            .run_cycle_at(OffsetDateTime::UNIX_EPOCH)
            .await
            .unwrap_err();
        assert!(error.is::<std::io::Error>(), "{error:#}");
        assert!(format!("{error:#}").contains("task.json"));
        assert!(path.is_dir());
        assert!(!dir.join(".corrupt").exists());
        assert!(!crate::automation::automation_state_path(&root).exists());
    }

    #[tokio::test]
    async fn mismatched_identity_is_reported_without_recovery_or_delivery_writes() {
        let (_temp, root) = crate::test_support::temp_git_repo();
        let now = OffsetDateTime::UNIX_EPOCH;
        configure(&root, 1, &[interval_rule("broken"), interval_rule("other")]);
        let (mut metadata, dir) = prepared_automation_task(
            &root,
            "broken",
            AutomationTriggerKind::TrackerIssue,
            "broken:key",
            now,
            now,
            TaskStatus::CompletedPendingDelivery,
        );
        let directory_id = metadata.id;
        metadata.id = Uuid::new_v4();
        let path = crate::artifacts::task_metadata_path(&dir);
        write_json(&path, &metadata).unwrap();
        let original = fs::read(&path).unwrap();
        let (adapters, fake) = fake_ask(1);
        let report = AutomationOperator::new(root)
            .run_cycle_with(now, adapters, prepare_automation_launch)
            .await
            .unwrap();
        assert_eq!(report.errors.len(), 1, "{report:?}");
        let diagnostic = &report.errors[0];
        assert!(diagnostic.message.contains(&directory_id.to_string()));
        assert!(diagnostic.message.contains(&metadata.id.to_string()));
        assert_eq!(diagnostic.fire_key.as_deref(), Some("broken:key"));
        // An unverifiable pending delivery pauses other launches on this checkout.
        assert!(report.launched_tasks.is_empty());
        assert!(fake.calls().is_empty());
        assert!(
            report
                .skipped
                .iter()
                .any(|skip| skip.rule_id == "other"
                    && skip.reason.contains(&directory_id.to_string()))
        );
        assert!(report.queue.is_some());
        assert_eq!(fs::read(path).unwrap(), original);
        assert!(tui_launch_manifest_path(&dir).exists());
    }

    #[tokio::test]
    async fn full_capacity_initializes_schedules_and_keeps_overdue_occurrences() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let now = time::macros::datetime!(2026-01-05 12:00 UTC);
        let daily = schedule_rule(
            AutomationTriggerConfig::Schedule {
                every: None,
                daily_at: Some("12:00".to_owned()),
                weekly_at: None,
            },
            "daily",
        );
        configure(&root, 1, &[interval_rule("every"), daily]);
        prepared_automation_task(
            &root,
            "occupied",
            AutomationTriggerKind::TrackerIssue,
            "occupied:key",
            now,
            now,
            TaskStatus::WaitingForUser,
        );
        let operator = AutomationOperator::new(root.clone());
        for at in [now, now + Duration::days(3)] {
            let report = operator.run_cycle_at(at).await.unwrap();
            assert_eq!(report.launched, 0);
            assert_eq!(report.skipped.len(), 2);
            let state = load_automation_state(&root).unwrap();
            assert_eq!(state.rules["every"].next_due, Some(now));
            assert_eq!(
                state.rules["nightly"].next_due,
                Some(now + Duration::days(1))
            );
            assert!(state.rules["every"].fired_keys.is_empty());
        }
    }

    #[tokio::test]
    async fn checkout_gate_preserves_unprepared_fire_and_drains_queue() {
        let (_temp, root) = crate::test_support::temp_git_repo();
        let now = time::macros::datetime!(2026-01-05 12:00 UTC);
        configure(&root, 2, &[interval_rule("every")]);
        let task = TaskMetadata::new("ask", root.clone(), None, TaskKind::Workflow, 1);
        ArtifactStore::create(&root, &task).unwrap();
        crate::checkout_gate::register(&root, &task).unwrap();
        let operator = AutomationOperator::new(root.clone());
        let (adapters, fake) = fake_ask(1);
        let report = operator
            .run_cycle_with(now, adapters.clone(), prepare_automation_launch)
            .await
            .unwrap();
        assert_eq!(report.launched, 0);
        assert!(report.queue.is_some());
        assert!(
            report
                .skipped
                .iter()
                .any(|s| s.reason.contains(&task.id.to_string()))
        );
        assert!(
            load_automation_state(&root).unwrap().rules["every"]
                .fired_keys
                .is_empty()
        );
        crate::checkout_gate::stop(&root, task.id).unwrap();
        let report = operator
            .run_cycle_with(now, adapters, prepare_automation_launch)
            .await
            .unwrap();
        assert_eq!(report.launched, 1);
        assert_eq!(fake.calls(), ["ask"]);
    }

    #[tokio::test]
    async fn live_serial_owner_wins_without_manifest_and_prevents_delivery_rewrites() {
        let (_temp, root) = crate::test_support::temp_git_repo();
        let now = time::macros::datetime!(2026-01-05 12:00 UTC);
        configure(&root, 4, &[interval_rule("other")]);
        let (duplicate, _) = prepared_automation_task(
            &root,
            "tracker",
            AutomationTriggerKind::TrackerIssue,
            "tracker:1",
            now,
            now,
            TaskStatus::Queued,
        );
        let (mut live, dir) = prepared_automation_task(
            &root,
            "tracker",
            AutomationTriggerKind::TrackerIssue,
            "tracker:1",
            now,
            now + Duration::seconds(1),
            TaskStatus::Stopped,
        );
        let store = ArtifactStore::open(&root, live.id).unwrap();
        let owner = store.acquire_execution_lock().unwrap();
        fs::remove_file(tui_launch_manifest_path(&dir)).unwrap();
        live.serial = true;
        let operator = AutomationOperator::new(root.clone());
        let (adapters, fake) = fake_ask(1);
        for status in [TaskStatus::Stopped, TaskStatus::CompletedPendingDelivery] {
            live.status = status;
            store.replace_metadata(&live).unwrap();
            let original = fs::read(store.metadata_path()).unwrap();
            let report = operator
                .run_cycle_with(now, adapters.clone(), prepare_automation_launch)
                .await
                .unwrap();
            assert_eq!(report.launched, 0, "{report:?}");
            assert!(fake.calls().is_empty());
            assert!(report.queue.is_some());
            assert_eq!(fs::read(store.metadata_path()).unwrap(), original);
            assert!(!tui_launch_manifest_path(&dir).exists());
            if status == TaskStatus::Stopped {
                assert_eq!(report.errors.len(), 1);
                assert!(report.errors[0].message.contains(&live.id.to_string()));
                assert!(report.errors[0].message.contains(&duplicate.id.to_string()));
                let other = ArtifactStore::open(&root, duplicate.id).unwrap();
                assert_eq!(other.read_metadata().unwrap().status, TaskStatus::Blocked);
            } else {
                assert!(report.errors.is_empty());
            }
        }
        drop(owner);
        let report = operator
            .run_cycle_with(now, adapters, prepare_automation_launch)
            .await
            .unwrap();
        assert_eq!(report.launched, 1);
        assert_eq!(store.read_metadata().unwrap().status, TaskStatus::Completed);
    }

    #[tokio::test]
    async fn capacity_deferral_restores_the_original_interval_before_schedule_evaluation() {
        let (_temp, root) = crate::test_support::temp_git_repo();
        let now = time::macros::datetime!(2026-01-05 12:00 UTC);
        let rule = interval_rule("nightly");
        let operator = AutomationOperator::new(root.clone());
        let candidate = AutomationCandidate::Schedule { due_at: now };
        let key = candidate.fire_key(&rule);
        let request = operator
            .launch_request(&rule, candidate, &key, now)
            .unwrap();
        let prepared =
            prepare_automation_launch(&root, &mut AutomationState::default(), request).unwrap();
        configure(&root, 1, &[rule]);
        let (mut live, _) = prepared_automation_task(
            &root,
            "tracker",
            AutomationTriggerKind::TrackerIssue,
            "tracker:issue",
            now,
            now,
            TaskStatus::Running,
        );
        let store = ArtifactStore::open(&root, live.id).unwrap();
        let owner = store.acquire_execution_lock().unwrap();
        let (adapters, fake) = fake_ask(1);
        let cycle = |seconds| {
            operator.run_cycle_with(
                now + Duration::seconds(seconds),
                adapters.clone(),
                prepare_automation_launch,
            )
        };
        let report = cycle(10).await.unwrap();
        assert_eq!(report.launched, 0);
        let state = load_automation_state(&root).unwrap();
        assert_eq!(
            state.rules["nightly"].next_due,
            Some(now + Duration::minutes(1))
        );
        assert!(state.rules["nightly"].fired_keys.contains(&key));
        assert!(state.rules["tracker"].fired_keys.contains("tracker:issue"));
        store
            .set_task_status(&mut live, TaskStatus::Completed)
            .unwrap();
        drop(owner);
        let recovered = cycle(20).await.unwrap();
        assert_eq!(recovered.launched, 1, "{recovered:?}");
        assert_eq!(recovered.launched_tasks[0].task_id, prepared.task_id);
        assert_eq!(cycle(30).await.unwrap().launched, 0);
        assert_eq!(fake.calls(), ["ask"]);
        let state = load_automation_state(&root).unwrap();
        assert_eq!(
            state.rules["nightly"].next_due,
            Some(now + Duration::minutes(1))
        );
        assert!(state.rules["tracker"].fired_keys.contains("tracker:issue"));
    }

    #[tokio::test]
    async fn live_work_defers_fresh_serial_and_following_rules() {
        let (_temp, root) = crate::test_support::temp_git_repo();
        let now = time::macros::datetime!(2026-01-05 12:00 UTC);
        let (mut live, _) = prepared_automation_task(
            &root,
            "live",
            AutomationTriggerKind::TrackerIssue,
            "live:key",
            now,
            now,
            TaskStatus::Running,
        );
        let store = ArtifactStore::open(&root, live.id).unwrap();
        let owner = store.acquire_execution_lock().unwrap();
        let mut serial = interval_rule("serial");
        serial.action.serial = true;
        configure(
            &root,
            5,
            &[interval_rule("before"), serial, interval_rule("after")],
        );
        let operator = AutomationOperator::new(root.clone());
        let (adapters, fake) = fake_ask(1);
        let report = operator
            .run_cycle_with(now, adapters.clone(), prepare_automation_launch)
            .await
            .unwrap();
        assert_eq!(report.launched, 1, "{report:?}");
        assert_eq!(report.launched_tasks[0].rule_id, "before");
        assert_eq!(report.skipped.len(), 2);
        let state = load_automation_state(&root).unwrap();
        assert_eq!(state.rules["serial"].next_due, Some(now));
        assert_eq!(state.rules["after"].next_due, Some(now));
        live.serial = true;
        store.replace_metadata(&live).unwrap();
        let report = operator
            .run_cycle_with(
                now + Duration::minutes(2),
                adapters,
                prepare_automation_launch,
            )
            .await
            .unwrap();
        assert_eq!(report.launched, 0);
        assert_eq!(report.skipped.len(), 3);
        assert_eq!(fake.calls(), ["ask"]);
        drop(owner);
    }

    #[tokio::test]
    async fn paused_rule_still_counts_live_owners_and_occupied_slots() {
        for (serial, capacity) in [(true, 4), (false, 2)] {
            let (_temp, root) = crate::test_support::temp_git_repo();
            let now = time::macros::datetime!(2026-01-05 12:00 UTC);
            configure(&root, capacity, &[interval_rule("other")]);
            let (_, dir) = prepared_automation_task(
                &root,
                "paused",
                AutomationTriggerKind::TrackerIssue,
                "old",
                now,
                now,
                TaskStatus::Completed,
            );
            let path = crate::artifacts::task_metadata_path(&dir);
            let mut value: serde_json::Value = crate::artifacts::read_json(&path).unwrap();
            value["automation_source"]["trigger_kind"] = serde_json::json!("github_issue");
            write_json(&path, &value).unwrap();
            let bytes = fs::read(&path).unwrap();
            let (mut live, _) = prepared_automation_task(
                &root,
                "paused",
                AutomationTriggerKind::TrackerIssue,
                "live",
                now,
                now,
                TaskStatus::Running,
            );
            let store = ArtifactStore::open(&root, live.id).unwrap();
            live.serial = serial;
            store.replace_metadata(&live).unwrap();
            let _owner = store.acquire_execution_lock().unwrap();
            let (adapters, fake) = fake_ask(1);
            let report = AutomationOperator::new(root.clone())
                .run_cycle_with(now, adapters, prepare_automation_launch)
                .await
                .unwrap();
            assert_eq!(report.errors.len(), 1);
            assert_eq!(report.errors[0].rule_id, "paused");
            assert_eq!(report.launched, 0, "{report:?}");
            assert!(fake.calls().is_empty());
            assert_eq!(fs::read(path).unwrap(), bytes);
        }
    }

    #[tokio::test]
    async fn unknown_owner_and_unsupported_queue_pause_only_the_affected_cycle() {
        let (_temp, root) = crate::test_support::temp_git_repo();
        let now = time::macros::datetime!(2026-01-05 12:00 UTC);
        configure(&root, 2, &[interval_rule("other")]);
        let task = TaskMetadata::new("ask", root.clone(), None, TaskKind::Workflow, 1);
        let store = ArtifactStore::create(&root, &task).unwrap();
        let path = store.metadata_path();
        let saved = fs::read(&path).unwrap();
        write_json(&path, &serde_json::json!({"unknown":true})).unwrap();
        let queue = crate::queue::QueueStore::new(root.clone());
        let item_path = queue.item_path(Uuid::new_v4());
        write_json(&item_path, &serde_json::json!({"unknown":true})).unwrap();
        let operator = AutomationOperator::new(root);
        let (adapters, fake) = fake_ask(1);
        let report = operator
            .run_cycle_with(now, adapters.clone(), prepare_automation_launch)
            .await
            .unwrap();
        assert_eq!(report.launched, 0);
        assert!(fake.calls().is_empty());
        assert!(
            report
                .errors
                .iter()
                .any(|e| e.message.contains(path.as_str()))
        );
        assert!(
            report
                .errors
                .iter()
                .any(|e| e.message.contains(item_path.as_str()))
        );
        fs::write(&path, saved).unwrap();
        fs::remove_file(item_path).unwrap();
        let report = operator
            .run_cycle_with(now, adapters, prepare_automation_launch)
            .await
            .unwrap();
        assert_eq!(report.launched, 1);
        assert!(report.queue.is_some());
    }

    #[tokio::test]
    async fn invalid_manifests_block_once_while_unrelated_tasks_and_queue_continue() {
        let (_temp, root) = crate::test_support::temp_git_repo();
        let now = time::macros::datetime!(2026-01-05 12:00 UTC);
        configure(
            &root,
            2,
            &[
                interval_rule("missing"),
                interval_rule("broken"),
                interval_rule("other"),
            ],
        );
        let (missing, missing_dir) = prepared_automation_task(
            &root,
            "missing",
            AutomationTriggerKind::TrackerIssue,
            "missing:key",
            now,
            now,
            TaskStatus::Queued,
        );
        fs::remove_file(tui_launch_manifest_path(&missing_dir)).unwrap();
        let (broken, broken_dir) = prepared_automation_task(
            &root,
            "broken",
            AutomationTriggerKind::TrackerIssue,
            "broken:key",
            now,
            now,
            TaskStatus::Running,
        );
        let path = tui_launch_manifest_path(&broken_dir);
        fs::write(&path, [0xff, 0xfe]).unwrap();
        let operator = AutomationOperator::new(root.clone());
        let (adapters, fake) = fake_ask(1);
        let report = operator
            .run_cycle_with(now, adapters.clone(), prepare_automation_launch)
            .await
            .unwrap();
        assert_eq!(report.launched, 1, "{report:?}");
        assert_eq!(report.launched_tasks[0].rule_id, "other");
        assert!(report.queue.is_some());
        assert_eq!(report.errors.len(), 2);
        let again = operator
            .run_cycle_with(now, adapters, prepare_automation_launch)
            .await
            .unwrap();
        assert!(again.errors.iter().all(|e| e.rule_id == "broken"));
        assert_eq!(again.launched, 0);
        assert_eq!(fake.calls(), ["ask"]);
        assert_eq!(fs::read(path).unwrap(), [0xff, 0xfe]);
        assert!(!tui_launch_manifest_path(&missing_dir).exists());
        let state = load_automation_state(&root).unwrap();
        assert!(ArtifactStore::open(&root, broken.id).is_err());
        {
            let task = missing;
            let source = task.automation_source.unwrap();
            let store = ArtifactStore::open(&root, task.id).unwrap();
            assert_eq!(store.read_metadata().unwrap().status, TaskStatus::Blocked);
            let history = store.root().join("history");
            let diagnostic = fs::read_to_string(history.join("event-0001.json")).unwrap();
            assert!(diagnostic.contains(&task.id.to_string()));
            assert!(!history.join("event-0002.json").exists());
            assert!(
                state.rules[&source.rule_id]
                    .fired_keys
                    .contains(&source.fire_key)
            );
            assert!(state.rules[&source.rule_id].last_error.is_some());
        }
    }

    #[tokio::test]
    async fn newer_manifest_stays_untouched_and_reserves_capacity() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let now = time::macros::datetime!(2026-01-05 12:00 UTC);
        configure(&root, 1, &[interval_rule("other")]);
        let (task, dir) = prepared_automation_task(
            &root,
            "future",
            AutomationTriggerKind::TrackerIssue,
            "future:key",
            now,
            now,
            TaskStatus::Queued,
        );
        let path = tui_launch_manifest_path(&dir);
        let bytes = br#"{"version":42,"operation":"unknown"}"#;
        fs::write(&path, bytes).unwrap();
        let report = AutomationOperator::new(root.clone())
            .run_cycle_at(now)
            .await
            .unwrap();
        assert_eq!(report.launched, 0);
        assert!(report.queue.is_some());
        assert_eq!(report.skipped.len(), 1);
        assert_eq!(report.errors.len(), 1);
        assert!(report.errors[0].message.contains("version 42"));
        assert_eq!(report.errors[0].rule_id, "future");
        assert_eq!(fs::read(&path).unwrap(), bytes);
        let (duplicate, _) = prepared_automation_task(
            &root,
            "future",
            AutomationTriggerKind::TrackerIssue,
            "future:key",
            now,
            now + Duration::seconds(1),
            TaskStatus::Queued,
        );
        let again = AutomationOperator::new(root.clone())
            .run_cycle_at(now)
            .await
            .unwrap();
        assert_eq!(again.launched, 0);
        assert_eq!(
            ArtifactStore::open(&root, duplicate.id)
                .unwrap()
                .read_metadata()
                .unwrap()
                .status,
            TaskStatus::Queued
        );
        assert_eq!(fs::read(path).unwrap(), bytes);
        assert!(ArtifactStore::open(&root, task.id).is_err());
    }

    #[tokio::test]
    async fn interrupted_state_save_recovers_the_same_prepared_task_before_any_new_fire() {
        let (_temp, root) = crate::test_support::temp_git_repo();
        let now = time::macros::datetime!(2026-01-05 12:00 UTC);
        configure(&root, 2, &[interval_rule("nightly")]);
        let operator = AutomationOperator::new(root.clone());
        let (adapters, fake) = fake_ask(1);
        let path = crate::automation::automation_state_path(&root);
        let fault = crate::artifacts::set_before_persist_fault_hook(move |file| {
            if file == path.as_std_path() {
                anyhow::bail!("injected state failure");
            }
            Ok(())
        });
        let error = operator
            .run_cycle_with(now, adapters.clone(), prepare_automation_launch)
            .await
            .unwrap_err();
        assert!(format!("{error:#}").contains("injected state failure"));
        assert!(fake.calls().is_empty());
        let records = load_task_metadata(&root).unwrap();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].metadata.status, TaskStatus::Queued);
        drop(fault);

        let report = operator
            .run_cycle_with(
                now + Duration::minutes(5),
                adapters,
                prepare_automation_launch,
            )
            .await
            .unwrap();
        assert_eq!(report.launched, 1, "{report:?}");
        assert_eq!(report.launched_tasks[0].task_id, records[0].metadata.id);
        assert_eq!(fake.calls(), ["ask"]);
        let state = load_automation_state(&root).unwrap();
        assert_eq!(
            state.rules["nightly"].next_due,
            Some(now + Duration::minutes(6))
        );
        assert_eq!(state.rules["nightly"].fired_keys.len(), 1);
        assert!(!tui_launch_manifest_path(&records[0].task_dir).exists());
    }

    #[tokio::test]
    async fn failed_fire_reservation_keeps_invalid_task_pending_for_recovery() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let now = OffsetDateTime::UNIX_EPOCH;
        configure(&root, 1, &[]);
        let (task, dir) = prepared_automation_task(
            &root,
            "missing",
            AutomationTriggerKind::TrackerIssue,
            "missing:key",
            now,
            now,
            TaskStatus::Queued,
        );
        fs::remove_file(tui_launch_manifest_path(&dir)).unwrap();
        let path = crate::automation::automation_state_path(&root);
        let fault = crate::artifacts::set_before_persist_fault_hook(move |file| {
            if file == path.as_std_path() {
                anyhow::bail!("injected state failure");
            }
            Ok(())
        });
        let operator = AutomationOperator::new(root.clone());
        let error = operator.run_cycle_at(now).await.unwrap_err();
        assert!(format!("{error:#}").contains("injected state failure"));
        let store = ArtifactStore::open(&root, task.id).unwrap();
        assert_eq!(store.read_metadata().unwrap().status, TaskStatus::Queued);
        assert!(!dir.join("history/event-0001.json").exists());
        drop(fault);
        operator.run_cycle_at(now).await.unwrap();
        assert_eq!(store.read_metadata().unwrap().status, TaskStatus::Blocked);
        assert!(
            load_automation_state(&root).unwrap().rules["missing"]
                .fired_keys
                .contains("missing:key")
        );
    }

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

        let key = candidate.fire_key(&rule);
        let request = operator
            .launch_request(&rule, candidate, &key, now)
            .unwrap();
        let launch = prepare_automation_launch(&root, &mut state, request).unwrap();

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
    async fn automation_reports_busy_queue_without_error() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let now = OffsetDateTime::from_unix_timestamp(1_700_000_000).unwrap();
        write_json(
            forgra_root(&root).join("config.json"),
            &serde_json::json!({
                "automation": {
                    "enabled": true,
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
                Step::tool::<RunTestsResult>(
                    "tests",
                    ToolSpec::RunTests { commands: vec![] },
                    vec!["implement".to_owned()],
                    StepMode::ReadOnly,
                )
                .unwrap(),
                Step::git_tool(
                    "git",
                    "tests",
                    vec![],
                    "workflow.plan_implement_review.git",
                    vec!["implement".to_owned(), "tests".to_owned()],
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
        metadata.set_test_graph(graph.clone());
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
                },
                "queue": {
                    "tests": [[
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
    async fn calendar_overlap_retry_skip_preserves_due_without_consuming() {
        let now = OffsetDateTime::from_unix_timestamp(1_700_000_000).unwrap();
        let due_at = now
            .date()
            .with_time(Time::from_hms(21, 0, 0).unwrap())
            .assume_utc();
        for (interval, daily_at, weekly_at) in [
            (Duration::days(1), Some("21:00".to_owned()), None),
            (
                Duration::weeks(1),
                None,
                Some(WeeklyAtConfig::Parts {
                    weekday: "tuesday".to_owned(),
                    time: "21:00".to_owned(),
                }),
            ),
        ] {
            let last_fired_at = due_at - interval;
            let previous_fire_key = "schedule:nightly:previous";
            let expected_fire_key = format!("schedule:nightly:{}", format_datetime(due_at));

            let result = run_overlap_retry_skip_case(
                AutomationTriggerConfig::Schedule {
                    every: None,
                    daily_at,
                    weekly_at,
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
            assert_eq!(result.rule_state.next_due, Some(due_at), "{interval:?}");
            assert_eq!(
                result.rule_state.fired_keys,
                BTreeSet::from([previous_fire_key.to_owned()])
            );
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
}
