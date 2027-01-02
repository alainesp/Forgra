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
            let claim_clients = self.tracker_clients.claim_clients();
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
                let is_schedule_candidate =
                    matches!(&candidate, AutomationCandidate::Schedule { .. });
                let verified_claim = match &candidate {
                    AutomationCandidate::Schedule { .. } => None,
                    AutomationCandidate::TrackerIssue { source, github, .. } => {
                        let verify_base = self.base.clone();
                        let verify_source = source.clone();
                        let verify_github = github.clone();
                        let verify_clients = claim_clients.clone();
                        match tokio::task::spawn_blocking(move || {
                            crate::connectors::verify_tracker_issue_in_backlog(
                                &verify_base,
                                &verify_source,
                                verify_github.as_ref(),
                                &verify_clients,
                            )
                        })
                        .await
                        .map_err(|error| anyhow::anyhow!("backlog verification panicked: {error}"))
                        .and_then(|res| res)
                        {
                            Ok(crate::connectors::BacklogCheckOutcome::Eligible(verified)) => {
                                Some(*verified)
                            }
                            Ok(crate::connectors::BacklogCheckOutcome::Skipped { .. }) => None,
                            Ok(crate::connectors::BacklogCheckOutcome::Ineligible {
                                reason,
                                ..
                            }) => {
                                report.skipped.push(AutomationSkippedRule {
                                    rule_id: rule.id.clone(),
                                    reason,
                                    fire_key: Some(fire_key),
                                });
                                continue;
                            }
                            Err(error) => {
                                report.record_error(
                                    &mut state,
                                    &rule.id,
                                    crate::log_redaction::redact_secrets(&format!(
                                        "verifying tracker issue: {error:#}"
                                    )),
                                    Some(fire_key),
                                );
                                break;
                            }
                        }
                    }
                };
                match self
                    .launch_request(rule, candidate, &fire_key, now)
                    .and_then(|request| prepare(&self.base, &mut state, request))
                {
                    Ok(launch) => {
                        if let Some(verified) = verified_claim {
                            let claim_base = self.base.clone();
                            let claim_clients_owned = claim_clients.clone();
                            let task_id = launch.task_id;
                            let _ = tokio::task::spawn_blocking(move || {
                                crate::connectors::claim_verified_remote_issue(
                                    &claim_base,
                                    task_id,
                                    verified,
                                    &claim_clients_owned,
                                )
                            })
                            .await;
                        } else if is_schedule_candidate {
                            let create_base = self.base.clone();
                            let create_clients = claim_clients.clone();
                            let task_id = launch.task_id;
                            match tokio::task::spawn_blocking(move || {
                                crate::connectors::create_tracker_issue_for_local_task(
                                    &create_base,
                                    task_id,
                                    &create_clients,
                                )
                            })
                            .await
                            {
                                Ok(Ok(outcome)) => {
                                    report.warnings.extend(outcome.redacted_warnings());
                                }
                                Ok(Err(error)) => {
                                    report.warnings.push(crate::log_redaction::redact_secrets(
                                        &format!("{error:#}"),
                                    ));
                                }
                                Err(error) => {
                                    report.warnings.push(crate::log_redaction::redact_secrets(
                                        &format!("{error:#}"),
                                    ));
                                }
                            }
                        }
                        launches.push(launch);
                    }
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
            execute_prepared_automation_launches(
                self.base.clone(),
                launches,
                adapters.clone(),
                self.tracker_clients.claim_clients(),
            )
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
        let executor =
            QueueExecutor::new(self.base.clone(), adapters).with_options(QueueExecutorOptions {
                remote_push_after_task_delivery,
                ..QueueExecutorOptions::default()
            });
        let executor = match self.tracker_clients.github_api() {
            Some(api) => executor.with_github_api(api),
            None => executor,
        };
        match executor.drain().await {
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
            AutomationCandidate::TrackerIssue { source, github, .. } => {
                options = options.with_tracker_source(source);
                if let Some(github) = github {
                    options = options.with_github_source(github);
                }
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
        ArtifactStore, AutomationTaskSource, AutomationTriggerKind, TaskMetadata, TaskStatus,
        forgra_root, write_json,
    };
    use crate::automation::schedule::format_datetime;
    use crate::automation::test_support::{
        configure, fake_ask, interval_rule, prepared_automation_task, recovery_report,
        schedule_rule,
    };
    use crate::connectors::{TrackerItemSource, TrackerProvider};

    use crate::launch_manifest::tui_launch_manifest_path;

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
        let mut rule = schedule_rule(
            AutomationTriggerConfig::TrackerIssue {
                connector_id: "tracker-main".to_owned(),
                labels_any: Vec::new(),
                labels_all: Vec::new(),
                labels_none: Vec::new(),
            },
            "{{issue.title}}",
        );
        rule.action.workflow_id = crate::workflows::PLAN_IMPLEMENT_REVIEW_WORKFLOW_ID.into();
        let candidate = AutomationCandidate::TrackerIssue {
            source: TrackerItemSource {
                connector_id: Some("tracker-main".to_owned()),
                provider: TrackerProvider::Linear,
                remote_id: "issue-1".to_owned(),
                remote_key: "ENG-1".to_owned(),
                url: "https://linear.app/acme/issue/ENG-1".to_owned(),
                original_labels: vec!["Needs Review".to_owned()],
                labels: vec!["needs-review".to_owned()],
                label_colors: Default::default(),
                remote_status: None,
                remote_assignees: Vec::new(),
                locally_created: false,
            },
            github: None,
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
        assert!(tasks[0].metadata.numeric_difficulty());
        let approvals = &tasks[0]
            .metadata
            .runtime_options
            .as_ref()
            .unwrap()
            .profile_approvals;
        for (_, family) in crate::harness_config::DIFFICULTY_ROLES {
            assert!(family.iter().all(|role| approvals.contains_key(role)));
        }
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

    #[test]
    fn operator_prepares_github_tracker_launch_with_github_source() {
        let (_temp, root) = crate::test_support::temp_git_repo();
        let operator = AutomationOperator::new(root.clone());
        let mut rule = schedule_rule(
            AutomationTriggerConfig::TrackerIssue {
                connector_id: "github-main".to_owned(),
                labels_any: Vec::new(),
                labels_all: Vec::new(),
                labels_none: Vec::new(),
            },
            "{{issue.title}}",
        );
        rule.action.workflow_id = crate::workflows::PLAN_IMPLEMENT_REVIEW_WORKFLOW_ID.into();
        let github = crate::github::GitHubTaskSource {
            repo: crate::github::GitHubRepo::parse("owner/repo").unwrap(),
            issue_id: 42,
            issue_number: 7,
            issue_url: "https://github.com/owner/repo/issues/7".to_owned(),
            original_labels: vec!["bug".to_owned()],
            labels: vec!["bug".to_owned()],
            label_colors: Default::default(),
        };
        let candidate = AutomationCandidate::TrackerIssue {
            source: TrackerItemSource::from_github_task_source(
                Some("github-main".to_owned()),
                &github,
            ),
            github: Some(github.clone()),
            title: "Fix GitHub issue".to_owned(),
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
        assert_eq!(
            tasks[0].metadata.tracker_source.as_ref().unwrap().provider,
            TrackerProvider::GitHub
        );
        assert_eq!(tasks[0].metadata.github_source, Some(github));
    }

    #[tokio::test]
    async fn automation_cycle_closes_github_issue_after_current_branch_remote_push() {
        use crate::artifacts::{
            ArtifactStore, StepStatus, StepTaskMetadata, StepUsageMetrics, TaskGitCommit, TaskKind,
        };
        use crate::connectors::{
            ConnectorConfig, TrackerConnectorConfig, load_connector_state, save_connector_config,
        };
        use crate::github::{
            CreateGitHubIssueRequest, CreateGitHubPullRequestRequest, GitHubApi, GitHubIssue,
            GitHubIssueComment, GitHubPullRequest, GitHubPullRequestAttachmentOutcome,
            GitHubPullRequestWithAttachmentsRequest, GitHubRepo, GitHubRepository,
            GitHubTaskSource,
        };
        use crate::workflows::types::{HarnessKind, StepMode};
        use std::sync::{Arc, Mutex};

        #[derive(Default)]
        struct RecordingGitHubApi {
            closed_issues: Mutex<Vec<(GitHubRepo, u64)>>,
            issue_comments: Mutex<Vec<(GitHubRepo, u64, String)>>,
        }

        impl GitHubApi for RecordingGitHubApi {
            fn authenticated_user(&self) -> Result<crate::github::GitHubUser> {
                Ok(crate::github::GitHubUser {
                    login: "automation-bot".to_owned(),
                })
            }

            fn get_issue(&self, _repo: &GitHubRepo, _issue_number: u64) -> Result<GitHubIssue> {
                anyhow::bail!("not used")
            }

            fn add_issue_assignees(
                &self,
                _repo: &GitHubRepo,
                _issue_number: u64,
                _assignees: &[String],
            ) -> Result<GitHubIssue> {
                anyhow::bail!("not used")
            }

            fn add_issue_labels(
                &self,
                _repo: &GitHubRepo,
                _issue_number: u64,
                _labels: &[String],
            ) -> Result<Vec<crate::github::GitHubLabel>> {
                anyhow::bail!("not used")
            }

            fn create_label(
                &self,
                _repo: &GitHubRepo,
                _name: &str,
                _color_hex: &str,
            ) -> Result<()> {
                anyhow::bail!("not used")
            }

            fn remove_issue_label(
                &self,
                _repo: &GitHubRepo,
                _issue_number: u64,
                _label: &str,
            ) -> Result<()> {
                anyhow::bail!("not used")
            }

            fn list_repository_labels(
                &self,
                _repo: &GitHubRepo,
            ) -> Result<Vec<crate::github::GitHubLabel>> {
                Ok(Vec::new())
            }

            fn list_open_issues(&self, _repo: &GitHubRepo) -> Result<Vec<GitHubIssue>> {
                Ok(Vec::new())
            }

            fn create_issue(
                &self,
                _repo: &GitHubRepo,
                _request: &CreateGitHubIssueRequest,
            ) -> Result<GitHubIssue> {
                anyhow::bail!("not used")
            }

            fn update_issue(
                &self,
                _repo: &GitHubRepo,
                _issue_number: u64,
                _request: &crate::github::UpdateGitHubIssueRequest,
            ) -> Result<GitHubIssue> {
                anyhow::bail!("not used")
            }

            fn repository(&self, _repo: &GitHubRepo) -> Result<GitHubRepository> {
                anyhow::bail!("not used")
            }

            fn list_open_pull_requests_for_branch(
                &self,
                _repo: &GitHubRepo,
                _branch: &str,
            ) -> Result<Vec<GitHubPullRequest>> {
                anyhow::bail!("not used")
            }

            fn create_pull_request(
                &self,
                _repo: &GitHubRepo,
                _request: &CreateGitHubPullRequestRequest,
            ) -> Result<GitHubPullRequest> {
                anyhow::bail!("not used")
            }

            fn update_pull_request(
                &self,
                _repo: &GitHubRepo,
                _number: u64,
                _request: &CreateGitHubPullRequestRequest,
            ) -> Result<GitHubPullRequest> {
                anyhow::bail!("not used")
            }

            fn get_pull_request_body(
                &self,
                _repo: &GitHubRepo,
                _number: u64,
            ) -> Result<Option<String>> {
                anyhow::bail!("not used")
            }

            fn create_pull_request_with_attachments(
                &self,
                _repo: &GitHubRepo,
                _request: &GitHubPullRequestWithAttachmentsRequest,
            ) -> Result<GitHubPullRequestAttachmentOutcome> {
                anyhow::bail!("not used")
            }

            fn update_pull_request_with_attachments(
                &self,
                _repo: &GitHubRepo,
                _number: u64,
                _request: &GitHubPullRequestWithAttachmentsRequest,
            ) -> Result<GitHubPullRequestAttachmentOutcome> {
                anyhow::bail!("not used")
            }

            fn close_issue(&self, repo: &GitHubRepo, issue_number: u64) -> Result<GitHubIssue> {
                self.closed_issues
                    .lock()
                    .unwrap()
                    .push((repo.clone(), issue_number));
                Ok(GitHubIssue {
                    id: 77,
                    number: issue_number,
                    title: "Closed issue".to_owned(),
                    body: None,
                    html_url: format!(
                        "https://github.com/{}/{}/issues/{issue_number}",
                        repo.owner, repo.name
                    ),
                    labels: Vec::new(),
                    pull_request: None,
                    state: Some("closed".to_owned()),
                    assignee: None,
                    assignees: Vec::new(),
                })
            }

            fn create_issue_comment(
                &self,
                repo: &GitHubRepo,
                issue_number: u64,
                body: &str,
            ) -> Result<GitHubIssueComment> {
                self.issue_comments.lock().unwrap().push((
                    repo.clone(),
                    issue_number,
                    body.to_owned(),
                ));
                Ok(GitHubIssueComment {
                    id: 5077,
                    html_url: format!(
                        "https://github.com/{}/{}/issues/{issue_number}#issuecomment-5077",
                        repo.owner, repo.name
                    ),
                })
            }

            fn update_issue_comment(
                &self,
                _repo: &GitHubRepo,
                _comment_id: u64,
                _body: &str,
            ) -> Result<Option<GitHubIssueComment>> {
                anyhow::bail!("not used")
            }
        }

        let (_temp, root) = crate::test_support::temp_git_repo();
        crate::git::GitRepo::require(&root)
            .unwrap()
            .ensure_forgra_excluded()
            .unwrap();
        let origin = root.join(".forgra").join("origin.git");
        crate::git::run_git_checked_at(&root, ["init", "--bare", origin.as_str()]).unwrap();
        crate::git::run_git_checked_at(&root, ["remote", "add", "origin", origin.as_str()])
            .unwrap();
        let branch = crate::git::run_git_at(&root, ["rev-parse", "--abbrev-ref", "HEAD"])
            .unwrap()
            .trim()
            .to_owned();
        let repo_slug = GitHubRepo::parse("owner/repo").unwrap();

        let mut connector_config = ConnectorConfig::default();
        connector_config.trackers.insert(
            "github-main".to_owned(),
            TrackerConnectorConfig {
                enabled: true,
                provider: TrackerProvider::GitHub,
                sync_interval_minutes: 15,
                default_workflow_id: "ask".to_owned(),
                auto_start_label: None,
                claim_on_start: true,
                create_for_local_tasks: true,
                backlog_statuses: Vec::new(),
                in_progress_status: None,
                backlog_label: None,
                in_progress_label: None,
                repo: Some(repo_slug.clone()),
                team: None,
                team_id: None,
                default_issue_create_labels: Vec::new(),
                default_create_labels: Vec::new(),
                site_url: None,
                project_key: None,
                sync_jql: None,
                issue_type: None,
                create_fields: Default::default(),
            },
        );
        save_connector_config(&root, &connector_config).unwrap();
        write_json(
            forgra_root(&root).join("config.json"),
            &serde_json::json!({
                "automation": {
                    "enabled": true,
                }
            }),
        )
        .unwrap();

        let mut metadata = TaskMetadata::new("workflow", root.clone(), None, TaskKind::Workflow, 1);
        metadata.status = TaskStatus::Completed;
        let github = GitHubTaskSource {
            repo: repo_slug.clone(),
            issue_id: 77,
            issue_number: 19,
            issue_url: "https://github.com/owner/repo/issues/19".to_owned(),
            original_labels: Vec::new(),
            labels: Vec::new(),
            label_colors: Default::default(),
        };
        metadata.tracker_source = Some(TrackerItemSource::from_github_task_source(
            Some("github-main".to_owned()),
            &github,
        ));
        metadata.github_source = Some(github);
        let store = ArtifactStore::create(&root, &metadata).unwrap();
        let patch = crate::git::run_git_at(&root, ["diff", "HEAD"]).unwrap();
        assert!(patch.is_empty());
        // Create a real patch updating README.md so TaskDelivery applies, commits, and queues RemotePush.
        let old_blob = crate::git::run_git_at(&root, ["rev-parse", "HEAD:README.md"])
            .unwrap()
            .trim()
            .to_owned();
        let new_file = root.join(".forgra").join("new-readme.txt");
        std::fs::write(&new_file, "automation delivered\n").unwrap();
        let new_blob = crate::git::run_git_at(&root, ["hash-object", "-w", new_file.as_str()])
            .unwrap()
            .trim()
            .to_owned();
        std::fs::remove_file(&new_file).unwrap();
        let patch = format!(
            "diff --git a/README.md b/README.md\nindex {old_blob}..{new_blob} 100644\n--- a/README.md\t\n+++ b/README.md\t\n@@ -1 +1 @@\n-initial\n+automation delivered\n"
        );
        let patch_rel = store
            .write_patch_artifacts("implement", patch.as_bytes())
            .unwrap();
        metadata.steps = vec![StepTaskMetadata {
            id: "implement".to_owned(),
            harness: Some(HarnessKind::FakeCodex),
            mode: StepMode::Mutating,
            status: StepStatus::Completed,
            attempts: 1,
            worktree: None,
            artifact: None,
            patch: patch_rel,
            pending_question: None,
            auxiliary_artifacts: Vec::new(),
            warnings: Vec::new(),
            latest_harness_invocation: None,
            usage: StepUsageMetrics::default(),
            request_usage: Vec::new(),
            eta_threshold_reached: false,
            explanation_usage: Vec::new(),
            retry_state: Default::default(),
            error: None,
            accumulated_elapsed_ms: 0,
            started_at: None,
            completed_at: None,
        }];
        let task_id = metadata.id;
        store.replace_metadata(&metadata).unwrap();
        crate::queue::enqueue_task_commit(&root, task_id, crate::artifacts::FINAL_PATCH_SELECTOR)
            .unwrap();

        let fake = Arc::new(crate::harness_adapters::FakeHarnessAdapter::with_actions([
            (
                "queue_commit_message".to_owned(),
                vec![crate::harness_adapters::FakeAction::json(
                    serde_json::json!({
                        "subject": "Deliver GitHub issue 19",
                        "body": null
                    }),
                )],
            ),
        ]));
        let mut adapters = HarnessAdapterMap::new();
        adapters.insert(HarnessKind::Codex, fake);

        let api = Arc::new(RecordingGitHubApi::default());
        let now = OffsetDateTime::from_unix_timestamp(1_700_000_000).unwrap();
        let report = AutomationOperator::new(root.clone())
            .with_github_api(api.clone())
            .run_cycle_with(now, adapters, prepare_automation_launch)
            .await
            .unwrap();

        assert!(report.errors.is_empty(), "{report:?}");
        let queue = report.queue.expect("queue report");
        assert!(queue.blocked.is_none(), "{queue:?}");
        assert!(queue.warnings.is_empty(), "{queue:?}");
        assert_eq!(queue.processed, 3, "{queue:?}");
        assert_eq!(
            api.closed_issues.lock().unwrap().as_slice(),
            &[(repo_slug.clone(), 19)]
        );
        let updated = store.read_metadata().unwrap();
        let TaskGitCommit { sha, .. } = updated.git_commit.expect("delivered commit");
        let closure = updated.github_issue_closure.expect("issue closure");
        assert_eq!(closure.issue_number, 19);
        assert_eq!(closure.commit_sha, sha);
        assert_eq!(closure.branch, branch);
        assert_eq!(
            closure.comment_url.as_deref(),
            Some("https://github.com/owner/repo/issues/19#issuecomment-5077")
        );
        let comments = api.issue_comments.lock().unwrap().clone();
        assert_eq!(comments.len(), 1);
        assert!(comments[0].2.contains(&sha), "{}", comments[0].2);
        assert!(comments[0].2.contains(&branch), "{}", comments[0].2);
        assert!(
            comments[0].2.contains(&task_id.to_string()),
            "{}",
            comments[0].2
        );
        let state = load_connector_state(&root, "github-main").unwrap();
        let link = state.closed_issue_links.get(&task_id).expect("closed link");
        assert_eq!(link.issue_number, 19);
        assert_eq!(link.comment_url, closure.comment_url);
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

    #[tokio::test]
    async fn automation_tracker_rule_verifies_backlog_skips_ineligible_claims_eligible_and_handles_errors()
     {
        use crate::connectors::{
            ConnectorConfig, CreateLinearIssueRequest, LinearApi, LinearIssue, LinearIssueLabel,
            LinearTeam, LinearTeamWorkflowState, LinearUser, LinearWorkflowState,
            TrackerConnectorConfig, UpdateLinearIssueRequest, load_connector_state,
            save_connector_config,
        };
        use std::sync::{Arc, Mutex};

        struct MockAutomationLinear {
            issues: Mutex<Vec<LinearIssue>>,
            viewer_err: Mutex<Option<String>>,
            update_err: Mutex<Option<String>>,
            updates: Mutex<Vec<UpdateLinearIssueRequest>>,
        }

        impl LinearApi for MockAutomationLinear {
            fn viewer(&self) -> Result<LinearUser> {
                if let Some(err) = self.viewer_err.lock().unwrap().clone() {
                    anyhow::bail!("{err}");
                }
                Ok(LinearUser {
                    id: "u-me".to_owned(),
                    name: Some("Alice".to_owned()),
                    email: None,
                })
            }

            fn get_issue(&self, issue_id: &str) -> Result<LinearIssue> {
                self.issues
                    .lock()
                    .unwrap()
                    .iter()
                    .find(|issue| issue.id == issue_id)
                    .cloned()
                    .ok_or_else(|| anyhow::anyhow!("missing issue {issue_id}"))
            }

            fn list_team_workflow_states(
                &self,
                _team_id: &str,
            ) -> Result<Vec<LinearTeamWorkflowState>> {
                Ok(vec![LinearTeamWorkflowState {
                    id: "s-prog".to_owned(),
                    name: "In Progress".to_owned(),
                    state_type: "started".to_owned(),
                    position: Some(1.0),
                }])
            }

            fn update_issue(&self, request: &UpdateLinearIssueRequest) -> Result<LinearIssue> {
                if let Some(err) = self.update_err.lock().unwrap().clone() {
                    anyhow::bail!("{err}");
                }
                self.updates.lock().unwrap().push(request.clone());
                let mut issue = self.get_issue(&request.issue_id)?;
                issue.state = Some(LinearWorkflowState {
                    id: "s-prog".to_owned(),
                    name: "In Progress".to_owned(),
                    state_type: "started".to_owned(),
                });
                issue.assignee = Some(self.viewer()?);
                Ok(issue)
            }

            fn team_by_key_or_id(&self, _key_or_id: &str) -> Result<LinearTeam> {
                Ok(LinearTeam {
                    id: "team-1".to_owned(),
                    key: Some("ENG".to_owned()),
                })
            }

            fn list_open_issues(&self, _team_id: &str) -> Result<Vec<LinearIssue>> {
                Ok(self.issues.lock().unwrap().clone())
            }

            fn list_issue_labels(&self, _team_id: &str) -> Result<Vec<LinearIssueLabel>> {
                Ok(Vec::new())
            }

            fn create_issue(&self, _request: &CreateLinearIssueRequest) -> Result<LinearIssue> {
                anyhow::bail!("unused")
            }

            fn create_comment(
                &self,
                _issue_id: &str,
                _body: &str,
            ) -> Result<crate::connectors::LinearComment> {
                anyhow::bail!("unused")
            }

            fn update_comment(
                &self,
                _comment_id: &str,
                _body: &str,
            ) -> Result<Option<crate::connectors::LinearComment>> {
                anyhow::bail!("unused")
            }
        }

        let make_issue =
            |id: &str, key: &str, state_type: &str, assignee: Option<&str>| LinearIssue {
                id: id.to_owned(),
                identifier: key.to_owned(),
                title: format!("Issue {key}"),
                description: Some("Body".to_owned()),
                url: Some(format!("https://linear.app/acme/issue/{key}")),
                labels: vec![LinearIssueLabel {
                    id: "lbl-1".to_owned(),
                    name: "ready".to_owned(),
                    color: None,
                    description: None,
                    is_group: false,
                    team_id: Some("team-1".to_owned()),
                }],
                state: Some(LinearWorkflowState {
                    id: format!("st-{state_type}"),
                    name: state_type.to_owned(),
                    state_type: state_type.to_owned(),
                }),
                assignee: assignee.map(|name| LinearUser {
                    id: format!("u-{name}"),
                    name: Some(name.to_owned()),
                    email: None,
                }),
                team_id: Some("team-1".to_owned()),
            };

        // 1. First candidate ineligible (taken), second eligible -> first skipped without burning fire_key,
        //    second prepared and claimed in the same cycle.
        let (_temp, root) = crate::test_support::temp_git_repo();
        let mut connector_config = ConnectorConfig::default();
        connector_config.trackers.insert(
            "linear-main".to_owned(),
            TrackerConnectorConfig {
                enabled: true,
                provider: TrackerProvider::Linear,
                sync_interval_minutes: 15,
                default_workflow_id: "ask".to_owned(),
                auto_start_label: None,
                claim_on_start: true,
                create_for_local_tasks: true,
                backlog_statuses: Vec::new(),
                in_progress_status: None,
                backlog_label: None,
                in_progress_label: None,
                repo: None,
                team: Some("ENG".to_owned()),
                team_id: None,
                default_issue_create_labels: Vec::new(),
                default_create_labels: Vec::new(),
                site_url: None,
                project_key: None,
                sync_jql: None,
                issue_type: None,
                create_fields: Default::default(),
            },
        );
        save_connector_config(&root, &connector_config).unwrap();
        let rule = schedule_rule(
            AutomationTriggerConfig::TrackerIssue {
                connector_id: "linear-main".to_owned(),
                labels_any: vec!["ready".to_owned()],
                labels_all: Vec::new(),
                labels_none: Vec::new(),
            },
            "{{issue.title}}",
        );
        configure(&root, 2, &[rule]);
        let api = Arc::new(MockAutomationLinear {
            issues: Mutex::new(vec![
                make_issue("i-1", "ENG-1", "started", Some("Bob")),
                make_issue("i-2", "ENG-2", "backlog", None),
            ]),
            viewer_err: Mutex::new(None),
            update_err: Mutex::new(None),
            updates: Mutex::new(Vec::new()),
        });
        let (adapters, _fake) = fake_ask(2);
        let now = time::macros::datetime!(2026-01-05 12:00 UTC);
        let report = AutomationOperator::new(root.clone())
            .with_linear_api(api.clone())
            .run_cycle_with(now, adapters, prepare_automation_launch)
            .await
            .unwrap();
        assert_eq!(report.launched, 1, "{report:?}");
        assert!(report.errors.is_empty(), "{:?}", report.errors);
        assert_eq!(report.skipped.len(), 1);
        assert!(report.skipped[0].reason.contains("ENG-1"));
        let state = load_automation_state(&root).unwrap();
        let fired = &state.rules["nightly"].fired_keys;
        assert!(!fired.contains("tracker_issue:nightly:linear-main:linear:i-1"));
        assert!(fired.contains("tracker_issue:nightly:linear-main:linear:i-2"));
        assert_eq!(api.updates.lock().unwrap().len(), 1);
        assert_eq!(api.updates.lock().unwrap()[0].issue_id, "i-2");
        let task_id = report.launched_tasks[0].task_id;
        let meta = ArtifactStore::open(&root, task_id)
            .unwrap()
            .read_metadata()
            .unwrap();
        assert_eq!(
            meta.tracker_claim
                .as_ref()
                .and_then(|c| c.status_set.as_deref()),
            Some("In Progress")
        );
        assert!(
            load_connector_state(&root, "linear-main")
                .unwrap()
                .claimed_item_links
                .contains_key(&task_id)
        );

        // 2. API check error records redacted rule error and preserves fire_key without creating a task.
        *api.issues.lock().unwrap() = vec![make_issue("i-3", "ENG-3", "backlog", None)];
        *api.viewer_err.lock().unwrap() =
            Some("linear api timeout lin_api_secret123456789012345678901234567890".to_owned());
        let (adapters, _fake) = fake_ask(1);
        let report = AutomationOperator::new(root.clone())
            .with_linear_api(api.clone())
            .run_cycle_with(now, adapters, prepare_automation_launch)
            .await
            .unwrap();
        assert_eq!(report.launched, 0);
        assert_eq!(report.errors.len(), 1);
        assert!(report.errors[0].message.contains("verifying tracker issue"));
        assert!(
            !report.errors[0]
                .message
                .contains("lin_api_secret123456789012345678901234567890"),
            "secrets in verification errors must be redacted: {}",
            report.errors[0].message
        );
        let persisted_state = load_automation_state(&root).unwrap();
        assert!(
            !persisted_state.rules["nightly"]
                .fired_keys
                .contains("tracker_issue:nightly:linear-main:linear:i-3")
        );
        assert!(
            persisted_state.rules["nightly"]
                .last_error
                .as_deref()
                .is_some_and(|err| !err.contains("lin_api_secret123456789012345678901234567890"))
        );

        // 3. Checkout-gate deferral must NOT mutate remote issue.
        *api.viewer_err.lock().unwrap() = None;
        api.updates.lock().unwrap().clear();
        let (adapters, _fake) = fake_ask(1);
        let report = AutomationOperator::new(root.clone())
            .with_linear_api(api.clone())
            .run_cycle_with(now, adapters, |_base, _state, _req| {
                Err(crate::checkout_gate::Deferred("checkout busy".to_owned()).into())
            })
            .await
            .unwrap();
        assert_eq!(report.launched, 0);
        assert_eq!(report.skipped.len(), 1);
        assert!(api.updates.lock().unwrap().is_empty());

        // 4. Claim failure is non-blocking: task still prepares and executes with recorded claim warning.
        *api.update_err.lock().unwrap() = Some("linear write forbidden".to_owned());
        let (adapters, _fake) = fake_ask(1);
        let report = AutomationOperator::new(root.clone())
            .with_linear_api(api.clone())
            .run_cycle_with(now, adapters, prepare_automation_launch)
            .await
            .unwrap();
        assert_eq!(report.launched, 1, "{report:?}");
        assert!(report.errors.is_empty(), "{:?}", report.errors);
        let task_id = report.launched_tasks[0].task_id;
        let meta = ArtifactStore::open(&root, task_id)
            .unwrap()
            .read_metadata()
            .unwrap();
        assert!(
            meta.tracker_claim
                .as_ref()
                .unwrap()
                .warnings
                .iter()
                .any(|w| w.contains("linear write forbidden"))
        );
    }

    #[tokio::test]
    async fn scheduled_plan_implement_review_auto_creates_and_claims_tracker_issue() {
        use crate::connectors::{
            ConnectorConfig, CreateLinearIssueRequest, LinearApi, LinearIssue, LinearIssueLabel,
            LinearTeam, LinearTeamWorkflowState, LinearUser, LinearWorkflowState,
            TrackerConnectorConfig, UpdateLinearIssueRequest, save_connector_config,
        };
        use crate::harness_adapters::{FakeAction, FakeHarnessAdapter};
        use crate::workflows::types::HarnessKind;
        use std::sync::{Arc, Mutex};

        #[derive(Default)]
        struct ScheduleLinearApi {
            created: Mutex<Vec<CreateLinearIssueRequest>>,
            updated: Mutex<Vec<UpdateLinearIssueRequest>>,
            create_err: Mutex<Option<String>>,
        }

        impl LinearApi for ScheduleLinearApi {
            fn viewer(&self) -> Result<LinearUser> {
                Ok(LinearUser {
                    id: "u-sched".to_owned(),
                    name: Some("SchedBot".to_owned()),
                    email: None,
                })
            }
            fn get_issue(&self, issue_id: &str) -> Result<LinearIssue> {
                Ok(LinearIssue {
                    id: issue_id.to_owned(),
                    identifier: "ENG-88".to_owned(),
                    title: "Nightly audit".to_owned(),
                    description: None,
                    url: Some("https://linear.app/acme/issue/ENG-88".to_owned()),
                    labels: Vec::new(),
                    state: None,
                    assignee: None,
                    team_id: Some("team-1".to_owned()),
                })
            }
            fn list_team_workflow_states(
                &self,
                _team_id: &str,
            ) -> Result<Vec<LinearTeamWorkflowState>> {
                Ok(vec![LinearTeamWorkflowState {
                    id: "st-progress".to_owned(),
                    name: "In Progress".to_owned(),
                    state_type: "started".to_owned(),
                    position: Some(1.0),
                }])
            }
            fn update_issue(&self, request: &UpdateLinearIssueRequest) -> Result<LinearIssue> {
                self.updated.lock().unwrap().push(request.clone());
                Ok(LinearIssue {
                    id: request.issue_id.clone(),
                    identifier: "ENG-88".to_owned(),
                    title: "Nightly audit".to_owned(),
                    description: None,
                    url: Some("https://linear.app/acme/issue/ENG-88".to_owned()),
                    labels: Vec::new(),
                    state: Some(LinearWorkflowState {
                        id: "st-progress".to_owned(),
                        name: "In Progress".to_owned(),
                        state_type: "started".to_owned(),
                    }),
                    assignee: Some(self.viewer()?),
                    team_id: Some("team-1".to_owned()),
                })
            }
            fn team_by_key_or_id(&self, _key_or_id: &str) -> Result<LinearTeam> {
                Ok(LinearTeam {
                    id: "team-1".to_owned(),
                    key: Some("ENG".to_owned()),
                })
            }
            fn list_open_issues(&self, _team_id: &str) -> Result<Vec<LinearIssue>> {
                Ok(Vec::new())
            }
            fn list_issue_labels(&self, _team_id: &str) -> Result<Vec<LinearIssueLabel>> {
                Ok(vec![LinearIssueLabel {
                    id: "lbl-nightly".to_owned(),
                    name: "nightly".to_owned(),
                    color: None,
                    description: None,
                    is_group: false,
                    team_id: Some("team-1".to_owned()),
                }])
            }
            fn create_issue(&self, request: &CreateLinearIssueRequest) -> Result<LinearIssue> {
                if let Some(err) = self.create_err.lock().unwrap().clone() {
                    anyhow::bail!("{err}");
                }
                self.created.lock().unwrap().push(request.clone());
                Ok(LinearIssue {
                    id: "lin-created-88".to_owned(),
                    identifier: "ENG-88".to_owned(),
                    title: request.title.clone(),
                    description: Some(request.description.clone()),
                    url: Some("https://linear.app/acme/issue/ENG-88".to_owned()),
                    labels: vec![LinearIssueLabel {
                        id: "lbl-nightly".to_owned(),
                        name: "nightly".to_owned(),
                        color: None,
                        description: None,
                        is_group: false,
                        team_id: Some("team-1".to_owned()),
                    }],
                    state: None,
                    assignee: None,
                    team_id: Some("team-1".to_owned()),
                })
            }

            fn create_comment(
                &self,
                _issue_id: &str,
                _body: &str,
            ) -> Result<crate::connectors::LinearComment> {
                anyhow::bail!("unused")
            }

            fn update_comment(
                &self,
                _comment_id: &str,
                _body: &str,
            ) -> Result<Option<crate::connectors::LinearComment>> {
                anyhow::bail!("unused")
            }
        }

        let (_temp, root) = crate::test_support::temp_git_repo();
        crate::harness_config::update_classification_enabled(&root, false).unwrap();
        let mut connector_config = ConnectorConfig::default();
        connector_config.trackers.insert(
            "linear-main".to_owned(),
            TrackerConnectorConfig {
                enabled: true,
                provider: TrackerProvider::Linear,
                sync_interval_minutes: 15,
                default_workflow_id: "plan_implement_review".to_owned(),
                auto_start_label: None,
                claim_on_start: true,
                create_for_local_tasks: true,
                backlog_statuses: Vec::new(),
                in_progress_status: None,
                backlog_label: None,
                in_progress_label: None,
                repo: None,
                team: Some("ENG".to_owned()),
                team_id: None,
                default_issue_create_labels: Vec::new(),
                default_create_labels: Vec::new(),
                site_url: None,
                project_key: None,
                sync_jql: None,
                issue_type: None,
                create_fields: BTreeMap::new(),
            },
        );
        save_connector_config(&root, &connector_config).unwrap();

        let mut rule = interval_rule("nightly-pir");
        rule.action.workflow_id = crate::workflows::PLAN_IMPLEMENT_REVIEW_WORKFLOW_ID.to_owned();
        rule.action.labels = vec!["nightly".to_owned()];
        rule.action.automation = crate::workflows::types::TaskAutomationMode::Manual;
        configure(&root, 1, &[rule]);

        let fake = Arc::new(FakeHarnessAdapter::with_actions([(
            "plan".to_owned(),
            vec![FakeAction::text("# Nightly Plan".to_owned())],
        )]));
        let mut adapters = HarnessAdapterMap::new();
        adapters.insert(HarnessKind::Codex, fake.clone());
        adapters.insert(HarnessKind::Antigravity, fake.clone());

        let api = Arc::new(ScheduleLinearApi::default());
        let now = time::macros::datetime!(2026-01-05 12:00 UTC);
        let report = AutomationOperator::new(root.clone())
            .with_linear_api(api.clone())
            .run_cycle_with(now, adapters.clone(), prepare_automation_launch)
            .await
            .unwrap();
        assert_eq!(report.launched, 1, "{report:?}");
        assert!(report.errors.is_empty(), "{:?}", report.errors);
        assert!(report.warnings.is_empty(), "{:?}", report.warnings);
        assert_eq!(api.created.lock().unwrap().len(), 1);
        assert_eq!(api.updated.lock().unwrap().len(), 1);

        let task_id = report.launched_tasks[0].task_id;
        let meta = ArtifactStore::open(&root, task_id)
            .unwrap()
            .read_metadata()
            .unwrap();
        let source = meta.tracker_source.expect("scheduled task must be linked");
        assert!(source.locally_created);
        assert_eq!(source.remote_key, "ENG-88");
        assert_eq!(
            meta.tracker_claim
                .as_ref()
                .and_then(|c| c.status_set.as_deref()),
            Some("In Progress")
        );

        // Remote create error records a redacted non-blocking warning without failing the launch.
        let (_temp2, root2) = crate::test_support::temp_git_repo();
        crate::harness_config::update_classification_enabled(&root2, false).unwrap();
        save_connector_config(&root2, &connector_config).unwrap();
        let mut rule2 = interval_rule("nightly-pir-err");
        rule2.action.workflow_id = crate::workflows::PLAN_IMPLEMENT_REVIEW_WORKFLOW_ID.to_owned();
        rule2.action.labels = vec!["nightly".to_owned()];
        rule2.action.automation = crate::workflows::types::TaskAutomationMode::Manual;
        configure(&root2, 1, &[rule2]);
        let api_err = Arc::new(ScheduleLinearApi {
            create_err: Mutex::new(Some(
                "linear failed lin_api_secret123456789012345678901234567890".to_owned(),
            )),
            ..Default::default()
        });
        let report2 = AutomationOperator::new(root2)
            .with_linear_api(api_err)
            .run_cycle_with(now, adapters, prepare_automation_launch)
            .await
            .unwrap();
        assert_eq!(report2.launched, 1, "{report2:?}");
        assert!(report2.errors.is_empty(), "{:?}", report2.errors);
        assert!(
            report2.warnings.iter().any(|w| {
                w.contains("Failed to create remote tracker issue")
                    && !w.contains("lin_api_secret123456789012345678901234567890")
            }),
            "{:?}",
            report2.warnings
        );
    }
}
