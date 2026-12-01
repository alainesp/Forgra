use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;

use anyhow::{Context, Result, anyhow};
use camino::{Utf8Path, Utf8PathBuf};
use time::OffsetDateTime;
use tokio::task::JoinHandle;
use uuid::Uuid;

use super::schedule::consume_recovered_fire_key;
use super::tasks::{TaskMetadataEntry, automation_task_has_recoverable_manifest};
use super::types::{
    AutomationRuleConfig, AutomationRunReport, AutomationSkippedRule, AutomationState,
};
use crate::artifacts::TaskStatus;
use crate::launch_manifest::{
    TuiLaunchManifest, execute_tui_launch_manifest, prepare_triggered_workflow_launch,
    read_tui_launch_manifest, write_tui_launch_manifest,
};
use crate::task_runner::{TaskControl, TaskOptions};
use crate::workflows::types::WorkflowInput;

pub(super) struct AutomationLaunchRequest {
    pub(super) workflow_id: String,
    pub(super) input: WorkflowInput,
    pub(super) jobs: usize,
    pub(super) options: TaskOptions,
    pub(super) rule_id: String,
    pub(super) fire_key: String,
    pub(super) fired_at: OffsetDateTime,
    pub(super) next_due: Option<OffsetDateTime>,
}

pub(super) struct PreparedAutomationLaunch {
    pub(super) rule_id: String,
    pub(super) fire_key: String,
    pub(super) task_id: Uuid,
    pub(super) manifest: TuiLaunchManifest,
}

impl PreparedAutomationLaunch {
    fn is_serial(&self) -> bool {
        self.manifest
            .workflow_options()
            .is_some_and(TaskOptions::is_serial)
    }
}

pub(super) fn prepare_automation_launch(
    base: &Utf8Path,
    state: &mut AutomationState,
    request: AutomationLaunchRequest,
) -> Result<PreparedAutomationLaunch> {
    let AutomationLaunchRequest {
        workflow_id,
        input,
        jobs,
        options,
        rule_id,
        fire_key,
        fired_at,
        next_due,
    } = request;
    let (outcome, manifest) =
        prepare_triggered_workflow_launch(base, &workflow_id, input, jobs, options)?;

    let rule_state = state.rule_mut(&rule_id);
    rule_state.fired_keys.insert(fire_key.clone());
    rule_state.last_fire_key = Some(fire_key.clone());
    rule_state.last_fired_at = Some(fired_at);
    if let Some(next_due) = next_due {
        rule_state.next_due = Some(next_due);
    }
    rule_state.last_error = None;

    Ok(PreparedAutomationLaunch {
        rule_id,
        fire_key,
        task_id: outcome.task_id,
        manifest,
    })
}

pub(super) fn recover_prepared_automation_launches(
    tasks: &[TaskMetadataEntry],
    rule_map: &BTreeMap<String, &AutomationRuleConfig>,
    state: &mut AutomationState,
    max_active_tasks: usize,
    now: OffsetDateTime,
    report: &mut AutomationRunReport,
) -> Result<Vec<PreparedAutomationLaunch>> {
    let mut candidates = tasks
        .iter()
        .filter(|entry| automation_task_has_recoverable_manifest(entry))
        .filter(|entry| entry.metadata.automation_source.is_some())
        .collect::<Vec<_>>();
    candidates.sort_by_key(|entry| (entry.metadata.created_at, entry.metadata.id));

    let mut launches = Vec::new();
    let mut seen_fire_keys = BTreeSet::new();
    for entry in candidates {
        let Some(source) = entry.metadata.automation_source.as_ref() else {
            continue;
        };
        let rule_id = source.rule_id.clone();
        let fire_key = source.fire_key.clone();
        if !seen_fire_keys.insert((rule_id.clone(), fire_key.clone())) {
            report.skipped.push(AutomationSkippedRule {
                rule_id,
                reason: "duplicate recovered automation fire key".to_owned(),
                fire_key: Some(fire_key),
            });
            continue;
        }
        if launches.len() >= max_active_tasks {
            report.skipped.push(AutomationSkippedRule {
                rule_id,
                reason: "automation max_active_tasks reached while recovering prepared task"
                    .to_owned(),
                fire_key: Some(fire_key),
            });
            continue;
        }
        let mut manifest = read_tui_launch_manifest(&entry.task_dir).with_context(|| {
            format!(
                "reading automation launch manifest for task {}",
                entry.metadata.id
            )
        })?;
        if matches!(
            entry.metadata.status,
            TaskStatus::Running | TaskStatus::Stopped
        ) {
            manifest = manifest.recovered_running_manifest();
            write_tui_launch_manifest(&entry.task_dir, &manifest)?;
        }

        consume_recovered_fire_key(rule_map, state, source, now);
        launches.push(PreparedAutomationLaunch {
            rule_id,
            fire_key,
            task_id: entry.metadata.id,
            manifest,
        });
    }
    Ok(launches)
}

pub(super) struct CompletedAutomationLaunch {
    pub(super) rule_id: String,
    pub(super) fire_key: String,
    pub(super) outcome: Result<crate::task_runner::TaskOutcome>,
}

struct AutomationLaunchTask {
    pub(super) rule_id: String,
    pub(super) fire_key: String,
    pub(super) task_id: Uuid,
    handle: JoinHandle<Result<crate::task_runner::TaskOutcome>>,
}

pub(super) async fn execute_prepared_automation_launches(
    base: Utf8PathBuf,
    launches: Vec<PreparedAutomationLaunch>,
) -> Vec<CompletedAutomationLaunch> {
    execute_prepared_automation_launches_with(
        base,
        launches,
        |base, task_id, manifest| async move {
            execute_tui_launch_manifest(base, task_id, manifest, TaskControl::default()).await
        },
    )
    .await
}

async fn execute_prepared_automation_launches_with<F, Fut>(
    base: Utf8PathBuf,
    launches: Vec<PreparedAutomationLaunch>,
    execute: F,
) -> Vec<CompletedAutomationLaunch>
where
    F: Fn(Utf8PathBuf, Uuid, TuiLaunchManifest) -> Fut + Clone + Send + Sync + 'static,
    Fut: Future<Output = Result<crate::task_runner::TaskOutcome>> + Send + 'static,
{
    let execute_batch = |base: Utf8PathBuf, launches: Vec<PreparedAutomationLaunch>, execute: F| async move {
        let mut tasks = Vec::new();
        for launch in launches {
            let PreparedAutomationLaunch {
                rule_id,
                fire_key,
                task_id,
                manifest,
            } = launch;
            let execute = execute.clone();
            let task_base = base.clone();
            let handle = tokio::spawn(async move { execute(task_base, task_id, manifest).await });
            tasks.push(AutomationLaunchTask {
                rule_id,
                fire_key,
                task_id,
                handle,
            });
        }

        let mut completed = Vec::new();
        for task in tasks {
            let outcome = task.handle.await.unwrap_or_else(|error| {
                Err(anyhow!(
                    "automation launch task for task {} failed: {error}",
                    task.task_id
                ))
            });
            completed.push(CompletedAutomationLaunch {
                rule_id: task.rule_id,
                fire_key: task.fire_key,
                outcome,
            });
        }
        completed
    };

    let mut completed = Vec::new();
    let mut concurrent_launches = Vec::new();
    for launch in launches {
        if launch.is_serial() {
            completed.extend(
                execute_batch(
                    base.clone(),
                    std::mem::take(&mut concurrent_launches),
                    execute.clone(),
                )
                .await,
            );
            completed.extend(execute_batch(base.clone(), vec![launch], execute.clone()).await);
        } else {
            concurrent_launches.push(launch);
        }
    }
    completed.extend(execute_batch(base, concurrent_launches, execute).await);
    completed
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::Arc;
    use std::time::Duration as StdDuration;

    use serde_json::json;
    use time::{Duration, Time};
    use tokio::time::sleep;

    use crate::artifacts::{
        ArtifactStore, AutomationTaskSource, AutomationTriggerKind, StepTaskMetadata, TaskMetadata,
        forgra_root,
    };
    use crate::automation::schedule::{format_datetime, schedule_candidate};
    use crate::automation::tasks::load_task_metadata;
    use crate::automation::test_support::{
        prepared_automation_task, recovery_report, rule_map, schedule_rule,
    };
    use crate::automation::types::{AutomationTriggerConfig, EverySchedule};
    use crate::harness_adapters::{
        FakeAction, FakeEffect, FakeHarnessAdapter, HarnessAdapterMap, HarnessQuestionKind,
        HarnessUserQuestion,
    };
    use crate::launch_manifest::{
        execute_tui_launch_manifest_with_test_adapters, tui_launch_manifest_path,
    };
    use crate::prompt_catalog::{PROMPT_SNAPSHOT_VERSION, PromptSnapshot, PromptSnapshotEntry};
    use crate::queue::{
        QueueExecutor, QueueItemKind, QueueItemStatus, QueueStore,
        reconcile_pending_task_deliveries,
    };
    use crate::task_runner::{answer_user_step, historical_auto_learn_test_graph};
    use crate::workflows::built_in_registry;
    use crate::workflows::types::{HarnessKind, TaskAutomationMode, UserQuestionOption};

    fn launch_request(
        root: &Utf8Path,
        rule_id: &str,
        trigger_kind: AutomationTriggerKind,
        next_due: Option<OffsetDateTime>,
    ) -> AutomationLaunchRequest {
        let fired_at = OffsetDateTime::from_unix_timestamp(1_700_000_000).unwrap();
        let fire_key = format!("{rule_id}:fire");
        AutomationLaunchRequest {
            workflow_id: "ask".to_owned(),
            input: WorkflowInput {
                user_prompt: "Question".to_owned(),
                target: root.to_path_buf(),
                input: None,
                image_attachments: Vec::new(),
            },
            jobs: 1,
            options: TaskOptions::default().with_automation_source(AutomationTaskSource {
                rule_id: rule_id.to_owned(),
                trigger_kind,
                fire_key: fire_key.clone(),
                fired_at,
                tracker_issue: None,
                github_issue: None,
            }),
            rule_id: rule_id.to_owned(),
            fire_key,
            fired_at,
            next_due,
        }
    }

    #[test]
    fn prepares_ordinary_launch_manifest_metadata_and_common_fire_state() {
        let (_temp, root) = crate::test_support::temp_git_repo();
        crate::runtime_config::tui_document::update_workflow_git_delivery(
            &root,
            Some(json!({
                "ask": { "branch_mode": "current_branch", "push": false, "pull_request": false }
            })),
        )
        .unwrap();
        let next_due = OffsetDateTime::from_unix_timestamp(1_700_003_600).unwrap();
        let mut state = AutomationState::new();

        let launch = prepare_automation_launch(
            &root,
            &mut state,
            launch_request(
                &root,
                "nightly",
                AutomationTriggerKind::Schedule,
                Some(next_due),
            ),
        )
        .unwrap();

        let tasks = load_task_metadata(&root).unwrap();
        assert_eq!(tasks.len(), 1);
        assert_eq!(tasks[0].metadata.id, launch.task_id);
        let expected = Some(crate::artifacts::TaskDeliveryOptions::current_branch(false));
        assert_eq!(tasks[0].metadata.git_delivery, expected);
        assert_eq!(
            read_tui_launch_manifest(&tasks[0].task_dir)
                .unwrap()
                .workflow_options()
                .unwrap()
                .git_delivery()
                .copied(),
            expected
        );
        assert_eq!(
            tasks[0]
                .metadata
                .automation_source
                .as_ref()
                .unwrap()
                .rule_id,
            "nightly"
        );
        assert!(tui_launch_manifest_path(&tasks[0].task_dir).exists());
        let rule_state = &state.rules["nightly"];
        assert!(rule_state.fired_keys.contains("nightly:fire"));
        assert_eq!(rule_state.last_fire_key.as_deref(), Some("nightly:fire"));
        assert_eq!(rule_state.next_due, Some(next_due));
        assert!(rule_state.last_error.is_none());
    }

    #[test]
    fn failed_task_preparation_does_not_record_fire_state() {
        let (_temp, root) = crate::test_support::temp_git_repo();
        let mut state = AutomationState::new();
        let mut request = launch_request(
            &root,
            "missing-workflow",
            AutomationTriggerKind::Schedule,
            None,
        );
        request.workflow_id = "missing-workflow".to_owned();

        let error = match prepare_automation_launch(&root, &mut state, request) {
            Ok(_) => panic!("missing workflow unexpectedly prepared"),
            Err(error) => error,
        };

        assert!(format!("{error:#}").contains("missing-workflow"));
        assert!(!state.rules.contains_key("missing-workflow"));
        assert!(load_task_metadata(&root).unwrap().is_empty());
    }

    #[test]
    fn prepared_launch_recovery_reports_capacity_skips_in_creation_order() {
        use crate::automation::test_support::{
            prepared_automation_task, recovery_report, rule_map,
        };

        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let now = OffsetDateTime::from_unix_timestamp(1_700_000_000).unwrap();
        let (first, _) = prepared_automation_task(
            &root,
            "first",
            AutomationTriggerKind::TrackerIssue,
            "first:fire",
            now,
            now,
            TaskStatus::Queued,
        );
        prepared_automation_task(
            &root,
            "second",
            AutomationTriggerKind::TrackerIssue,
            "second:fire",
            now,
            now + Duration::seconds(1),
            TaskStatus::Queued,
        );
        let tasks = load_task_metadata(&root).unwrap();
        let rules = Vec::new();
        let rules = rule_map(&rules);
        let mut state = AutomationState::new();
        let mut report = recovery_report(now);

        let launches =
            recover_prepared_automation_launches(&tasks, &rules, &mut state, 1, now, &mut report)
                .unwrap();

        assert_eq!(launches.len(), 1);
        assert_eq!(launches[0].task_id, first.id);
        assert_eq!(report.skipped.len(), 1);
        assert_eq!(report.skipped[0].rule_id, "second");
        assert_eq!(
            report.skipped[0].reason,
            "automation max_active_tasks reached while recovering prepared task"
        );
    }
    fn launch(index: usize, serial: bool) -> PreparedAutomationLaunch {
        PreparedAutomationLaunch {
            rule_id: format!("rule-{index}"),
            fire_key: format!("fire-{index}"),
            task_id: Uuid::new_v4(),
            manifest: TuiLaunchManifest::resume_workflow(if serial {
                TaskOptions::serial()
            } else {
                TaskOptions::default()
            }),
        }
    }

    fn successful_outcome(task_id: Uuid) -> crate::task_runner::TaskOutcome {
        crate::task_runner::TaskOutcome {
            task_id,
            status: TaskStatus::Stopped,
            task_dir: Utf8PathBuf::from(format!("task-{task_id}")),
        }
    }

    #[tokio::test]
    async fn executes_prepared_automation_launches_concurrently() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};

        let active = Arc::new(AtomicUsize::new(0));
        let max_active = Arc::new(AtomicUsize::new(0));
        let launches = (0..2).map(|index| launch(index, false)).collect::<Vec<_>>();
        let first_task_id = launches[0].task_id;
        let active_for_execute = active.clone();
        let max_for_execute = max_active.clone();

        let completed = execute_prepared_automation_launches_with(
            Utf8PathBuf::from("."),
            launches,
            move |_, task_id, _| {
                let active = active_for_execute.clone();
                let max_active = max_for_execute.clone();
                async move {
                    let current = active.fetch_add(1, Ordering::SeqCst) + 1;
                    max_active.fetch_max(current, Ordering::SeqCst);
                    let delay = if task_id == first_task_id { 80 } else { 10 };
                    sleep(StdDuration::from_millis(delay)).await;
                    active.fetch_sub(1, Ordering::SeqCst);
                    Ok(successful_outcome(task_id))
                }
            },
        )
        .await;

        assert_eq!(completed.len(), 2);
        assert_eq!(max_active.load(Ordering::SeqCst), 2);
        assert_eq!(active.load(Ordering::SeqCst), 0);
        assert_eq!(completed[0].rule_id, "rule-0");
        assert_eq!(completed[1].rule_id, "rule-1");
        assert!(
            completed
                .iter()
                .all(|launch| launch.outcome.as_ref().unwrap().status == TaskStatus::Stopped)
        );
    }

    #[tokio::test]
    async fn executes_mixed_prepared_automation_launches_in_exclusive_batches() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

        let active = Arc::new(AtomicUsize::new(0));
        let first_max_active = Arc::new(AtomicUsize::new(0));
        let second_max_active = Arc::new(AtomicUsize::new(0));
        let serial_overlapped = Arc::new(AtomicBool::new(false));
        let serial_finished = Arc::new(AtomicBool::new(false));
        let following_started_early = Arc::new(AtomicBool::new(false));
        let launches = vec![
            launch(0, false),
            launch(1, false),
            launch(2, true),
            launch(3, false),
            launch(4, false),
        ];
        let task_ids = launches
            .iter()
            .map(|launch| launch.task_id)
            .collect::<Vec<_>>();
        let active_for_execute = active.clone();
        let first_max_for_execute = first_max_active.clone();
        let second_max_for_execute = second_max_active.clone();
        let serial_overlapped_for_execute = serial_overlapped.clone();
        let serial_finished_for_execute = serial_finished.clone();
        let following_started_early_for_execute = following_started_early.clone();

        let completed = execute_prepared_automation_launches_with(
            Utf8PathBuf::from("."),
            launches,
            move |_, task_id, _| {
                let active = active_for_execute.clone();
                let first_max_active = first_max_for_execute.clone();
                let second_max_active = second_max_for_execute.clone();
                let serial_overlapped = serial_overlapped_for_execute.clone();
                let serial_finished = serial_finished_for_execute.clone();
                let following_started_early = following_started_early_for_execute.clone();
                let index = task_ids
                    .iter()
                    .position(|candidate| *candidate == task_id)
                    .unwrap();
                async move {
                    let current = active.fetch_add(1, Ordering::SeqCst) + 1;
                    match index {
                        0 | 1 => {
                            first_max_active.fetch_max(current, Ordering::SeqCst);
                        }
                        2 => {
                            serial_overlapped.store(current != 1, Ordering::SeqCst);
                        }
                        3 | 4 => {
                            following_started_early.fetch_or(
                                !serial_finished.load(Ordering::SeqCst),
                                Ordering::SeqCst,
                            );
                            second_max_active.fetch_max(current, Ordering::SeqCst);
                        }
                        _ => unreachable!(),
                    }
                    sleep(StdDuration::from_millis(50)).await;
                    if index == 2 {
                        serial_finished.store(true, Ordering::SeqCst);
                    }
                    active.fetch_sub(1, Ordering::SeqCst);
                    Ok(successful_outcome(task_id))
                }
            },
        )
        .await;

        assert_eq!(completed.len(), 5);
        assert_eq!(first_max_active.load(Ordering::SeqCst), 2);
        assert_eq!(second_max_active.load(Ordering::SeqCst), 2);
        assert!(!serial_overlapped.load(Ordering::SeqCst));
        assert!(!following_started_early.load(Ordering::SeqCst));
        assert_eq!(active.load(Ordering::SeqCst), 0);
        assert_eq!(
            completed
                .iter()
                .map(|launch| launch.rule_id.as_str())
                .collect::<Vec<_>>(),
            ["rule-0", "rule-1", "rule-2", "rule-3", "rule-4"]
        );
    }

    #[tokio::test]
    async fn preserves_other_results_and_order_when_a_launch_panics() {
        let launches = (0..3).map(|index| launch(index, false)).collect::<Vec<_>>();
        let panicked_task_id = launches[1].task_id;

        let completed = execute_prepared_automation_launches_with(
            Utf8PathBuf::from("."),
            launches,
            move |_, task_id, _| async move {
                if task_id == panicked_task_id {
                    panic!("executor panic");
                }
                Ok(successful_outcome(task_id))
            },
        )
        .await;

        assert_eq!(completed.len(), 3);
        assert_eq!(completed[0].rule_id, "rule-0");
        assert!(completed[0].outcome.is_ok());
        assert_eq!(completed[1].rule_id, "rule-1");
        assert!(
            completed[1]
                .outcome
                .as_ref()
                .unwrap_err()
                .to_string()
                .contains(&panicked_task_id.to_string())
        );
        assert_eq!(completed[2].rule_id, "rule-2");
        assert!(completed[2].outcome.is_ok());
    }

    #[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
    #[tokio::test]
    async fn legacy_auto_learn_prepared_recovery_resumes_and_delivers_from_snapshots() {
        let (_temp, root) = crate::test_support::temp_git_repo();
        assert!(
            built_in_registry()
                .unwrap()
                .require("__auto_learn")
                .is_err()
        );

        let graph = historical_auto_learn_test_graph();
        let input = WorkflowInput {
            user_prompt: "Learn from historical task evidence".to_owned(),
            target: root.clone(),
            input: None,
            image_attachments: Vec::new(),
        };
        let options = TaskOptions::default().with_automation(TaskAutomationMode::Automatic);
        let mut metadata = TaskMetadata::new(
            "__auto_learn",
            root.clone(),
            Some(input.clone()),
            crate::artifacts::TaskKind::Workflow,
            1,
        );
        metadata.set_status(TaskStatus::Running);
        metadata.runtime_options = Some(options.clone());
        metadata.automation_source = Some(AutomationTaskSource {
            rule_id: "__auto_learn".to_owned(),
            trigger_kind: AutomationTriggerKind::AutoLearn,
            fire_key: "auto_learn:legacy".to_owned(),
            fired_at: OffsetDateTime::now_utc(),
            tracker_issue: None,
            github_issue: None,
        });
        metadata.steps = graph
            .steps()
            .iter()
            .map(StepTaskMetadata::pending)
            .collect();
        metadata.graph = Some(graph);
        metadata.prompt_snapshot = Some(Box::new(PromptSnapshot {
            version: PROMPT_SNAPSHOT_VERSION,
            compact_implementation_rework: true,
            captured_at: OffsetDateTime::now_utc(),
            templates: [
                (
                    "workflow.__auto_learn.auto_learn".to_owned(),
                    PromptSnapshotEntry {
                        template: "CAPTURED HISTORICAL AUTO LEARN PROMPT".to_owned(),
                        default_hash: "retired-auto-learn".to_owned(),
                    },
                ),
                (
                    "workflow.__auto_learn.review".to_owned(),
                    PromptSnapshotEntry {
                        template: "CAPTURED HISTORICAL AUTO LEARN REVIEW".to_owned(),
                        default_hash: "retired-auto-learn-review".to_owned(),
                    },
                ),
                (
                    "workflow.__auto_learn.git".to_owned(),
                    PromptSnapshotEntry {
                        template: "CAPTURED HISTORICAL AUTO LEARN GIT".to_owned(),
                        default_hash: "retired-auto-learn-git".to_owned(),
                    },
                ),
            ]
            .into_iter()
            .collect(),
            warnings: Vec::new(),
        }));
        let store = ArtifactStore::create(&root, &metadata).unwrap();
        let manifest =
            TuiLaunchManifest::start_workflow("__auto_learn".to_owned(), input, 1, options);
        write_tui_launch_manifest(store.root(), &manifest).unwrap();

        let fake = Arc::new(FakeHarnessAdapter::with_actions([
            (
                "auto_learn".to_owned(),
                vec![
                    FakeAction::ask_user(HarnessUserQuestion {
                        question: "Continue the historical task?".to_owned(),
                        options: vec![UserQuestionOption {
                            label: "Continue".to_owned(),
                            description: "Finish the captured historical workflow.".to_owned(),
                            recommended: true,
                        }],
                        kind: HarnessQuestionKind::Clarification,
                    }),
                    FakeAction::json_with_effects(
                        json!({
                            "outcome": "updated",
                            "summary": "Recorded a historical durable lesson",
                            "evidence": [{
                                "task_id": "historical-task",
                                "artifact_path": "01-implement/artifact.json",
                                "lesson": "Keep historical tasks resumable"
                            }],
                            "changed_files": [],
                            "patch_artifact": null,
                            "no_changes_reason": null
                        }),
                        [FakeEffect::write_file(
                            "docs/historical-auto-learn.md".to_owned(),
                            "Historical task delivery remains resumable.\n".to_owned(),
                        )],
                    ),
                ],
            ),
            (
                "review".to_owned(),
                vec![FakeAction::json(json!({
                    "verdict": "pass",
                    "findings": [],
                    "summary": "Historical documentation update is valid"
                }))],
            ),
            (
                "git".to_owned(),
                vec![FakeAction::json(json!({
                    "subject": "Preserve historical auto learn task",
                    "body": null
                }))],
            ),
        ]));
        let mut adapters = HarnessAdapterMap::new();
        adapters.insert(HarnessKind::Codex, fake.clone());

        let tasks = load_task_metadata(&root).unwrap();
        let mut state = AutomationState::new();
        let rules = Vec::new();
        let rule_map = rule_map(&rules);
        let now = OffsetDateTime::now_utc();
        let mut report = recovery_report(now);

        let launches = recover_prepared_automation_launches(
            &tasks,
            &rule_map,
            &mut state,
            1,
            now,
            &mut report,
        )
        .unwrap();

        assert_eq!(launches.len(), 1);
        assert_eq!(launches[0].rule_id, "__auto_learn");
        assert!(
            state.rules["__auto_learn"]
                .fired_keys
                .contains("auto_learn:legacy")
        );
        let recovered = read_tui_launch_manifest(store.root()).unwrap();
        let crate::launch_manifest::TuiLaunchOperation::Resume { options } = recovered.operation
        else {
            panic!("expected recovered resume manifest");
        };
        assert_eq!(options.automation(), TaskAutomationMode::Automatic);

        let execution_adapters = adapters.clone();
        let mut completed = execute_prepared_automation_launches_with(
            root.clone(),
            launches,
            move |base, task_id, manifest| {
                let adapters = execution_adapters.clone();
                async move {
                    execute_tui_launch_manifest_with_test_adapters(
                        base,
                        task_id,
                        manifest,
                        TaskControl::default(),
                        adapters,
                    )
                    .await
                }
            },
        )
        .await;
        let waiting = completed.pop().unwrap().outcome.unwrap();
        assert_eq!(waiting.status, TaskStatus::WaitingForUser);
        assert_eq!(fake.calls(), ["auto_learn"]);
        assert!(
            fake.requests()[0]
                .prompt
                .starts_with("CAPTURED HISTORICAL AUTO LEARN PROMPT")
        );
        let waiting_metadata = store.read_metadata().unwrap();
        assert_eq!(waiting_metadata.workflow_id, "__auto_learn");
        assert_eq!(
            waiting_metadata
                .automation_source
                .as_ref()
                .unwrap()
                .trigger_kind,
            AutomationTriggerKind::AutoLearn
        );

        let stopped = answer_user_step(
            &root,
            metadata.id,
            "auto_learn",
            json!({"answer": "Continue"}),
        )
        .unwrap();
        assert_eq!(stopped.status, TaskStatus::Stopped);

        let queue_items_path = forgra_root(&root).join("queue").join("items");
        fs::create_dir_all(queue_items_path.parent().unwrap()).unwrap();
        fs::write(&queue_items_path, "force pending delivery").unwrap();
        let manual_manifest = read_tui_launch_manifest(store.root()).unwrap();
        let pending = execute_tui_launch_manifest_with_test_adapters(
            root.clone(),
            metadata.id,
            manual_manifest,
            TaskControl::default(),
            adapters,
        )
        .await
        .unwrap();
        assert_eq!(pending.status, TaskStatus::CompletedPendingDelivery);
        assert!(store.final_patch_path().exists());
        assert_eq!(store.read_metadata().unwrap().workflow_id, "__auto_learn");
        assert_eq!(fake.calls(), ["auto_learn", "auto_learn", "review", "git"]);
        let prompts = fake.requests();
        assert!(
            prompts[1]
                .prompt
                .starts_with("CAPTURED HISTORICAL AUTO LEARN PROMPT")
        );
        assert!(
            prompts[2]
                .prompt
                .starts_with("CAPTURED HISTORICAL AUTO LEARN REVIEW")
        );
        assert!(
            prompts[3]
                .prompt
                .starts_with("CAPTURED HISTORICAL AUTO LEARN GIT")
        );

        fs::remove_file(&queue_items_path).unwrap();
        let reconciliation = reconcile_pending_task_deliveries(&root).unwrap();
        assert_eq!(reconciliation.enqueued, 1);
        assert_eq!(reconciliation.marked_completed, 1);
        assert!(reconciliation.errors.is_empty());
        let queue_store = QueueStore::new(root.clone());
        let delivery = queue_store
            .list_items()
            .unwrap()
            .into_iter()
            .find(|item| {
                matches!(
                    item.kind,
                    QueueItemKind::TaskDelivery { task_id, .. } if task_id == metadata.id
                )
            })
            .expect("historical task delivery was reconciled");
        assert_eq!(delivery.status, QueueItemStatus::Pending);

        let drain = QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
            .drain()
            .await
            .unwrap();
        assert_eq!(drain.processed, 2);
        assert!(drain.blocked.is_none());
        assert_eq!(
            queue_store.read_item(delivery.id).unwrap().status,
            QueueItemStatus::Succeeded
        );
        assert_eq!(
            fs::read_to_string(root.join("docs/historical-auto-learn.md")).unwrap(),
            "Historical task delivery remains resumable.\n"
        );
        let final_metadata = store.read_metadata().unwrap();
        assert_eq!(final_metadata.workflow_id, "__auto_learn");
        assert_eq!(final_metadata.status, TaskStatus::Completed);
        assert!(
            built_in_registry()
                .unwrap()
                .require("__auto_learn")
                .is_err()
        );
    }

    #[test]
    fn recovers_answered_stopped_automation_launch_manifests() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let mut metadata = TaskMetadata::new(
            "ask",
            root.clone(),
            None,
            crate::artifacts::TaskKind::Workflow,
            1,
        );
        metadata.set_status(TaskStatus::Stopped);
        metadata.automation_source = Some(AutomationTaskSource {
            rule_id: "nightly".to_owned(),
            trigger_kind: AutomationTriggerKind::Schedule,
            fire_key: "schedule:nightly:answered".to_owned(),
            fired_at: OffsetDateTime::now_utc(),
            tracker_issue: None,
            github_issue: None,
        });
        let store = crate::artifacts::ArtifactStore::create(&root, &metadata).unwrap();
        let manifest = TuiLaunchManifest::resume_workflow(
            TaskOptions::default().with_automation(TaskAutomationMode::Automatic),
        );
        write_tui_launch_manifest(store.root(), &manifest).unwrap();
        let (older, older_dir) = prepared_automation_task(
            &root,
            "nightly",
            AutomationTriggerKind::Schedule,
            "schedule:nightly:answered",
            metadata.created_at,
            metadata.created_at - time::Duration::seconds(1),
            TaskStatus::Running,
        );
        assert!(older.runtime_options.is_none());
        let older_path = tui_launch_manifest_path(&older_dir);
        for removed in ["opencode", "claude"] {
            let mut saved: serde_json::Value = crate::artifacts::read_json(&older_path).unwrap();
            saved["options"]["step_harness_overrides"]["ask"] = json!({"harness": removed});
            let saved_bytes = serde_json::to_vec(&saved).unwrap();
            std::fs::write(&older_path, &saved_bytes).unwrap();
            let tasks = load_task_metadata(&root).unwrap();
            let mut state = AutomationState::new();
            let rules = Vec::new();
            let rule_map = rule_map(&rules);
            let now = OffsetDateTime::now_utc();
            let mut report = recovery_report(now);

            let launches = recover_prepared_automation_launches(
                &tasks,
                &rule_map,
                &mut state,
                1,
                now,
                &mut report,
            )
            .unwrap();

            assert_eq!(launches.len(), 1);
            assert_eq!(launches[0].rule_id, "nightly");
            assert_eq!(launches[0].task_id, metadata.id);
            assert_eq!(std::fs::read(&older_path).unwrap(), saved_bytes);
            let crate::launch_manifest::TuiLaunchOperation::Resume { options } =
                launches[0].manifest.clone().operation
            else {
                panic!("expected recovered resume manifest");
            };
            assert_eq!(options.automation(), TaskAutomationMode::Automatic);
        }
    }

    #[test]
    fn recovered_schedule_launch_consumes_fire_key_and_advances_next_due() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let due_at = OffsetDateTime::from_unix_timestamp(1_700_000_000).unwrap();
        let now = due_at + Duration::minutes(5) + Duration::seconds(5);
        let fire_key = format!("schedule:nightly:{}", format_datetime(due_at));
        let rule = schedule_rule(
            AutomationTriggerConfig::Schedule {
                every: Some(EverySchedule { seconds: 60 }),
                daily_at: None,
                weekly_at: None,
            },
            "{{schedule.due_at}}",
        );
        prepared_automation_task(
            &root,
            "nightly",
            AutomationTriggerKind::Schedule,
            &fire_key,
            due_at,
            due_at,
            TaskStatus::Queued,
        );
        let tasks = load_task_metadata(&root).unwrap();
        let rules = vec![rule.clone()];
        let rule_map = rule_map(&rules);
        let mut state = AutomationState::new();
        let mut report = recovery_report(now);

        let launches = recover_prepared_automation_launches(
            &tasks,
            &rule_map,
            &mut state,
            1,
            now,
            &mut report,
        )
        .unwrap();

        assert_eq!(launches.len(), 1);
        let rule_state = state.rules.get("nightly").unwrap();
        assert!(rule_state.fired_keys.contains(&fire_key));
        assert_eq!(rule_state.last_fire_key.as_deref(), Some(fire_key.as_str()));
        assert_eq!(rule_state.last_fired_at, Some(due_at));
        assert_eq!(rule_state.next_due, Some(due_at + Duration::minutes(6)));
        assert!(rule_state.last_error.is_none());
    }

    #[test]
    fn schedule_candidate_after_recovery_before_next_due_does_not_relaunch() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let due_at = OffsetDateTime::from_unix_timestamp(1_700_000_000).unwrap();
        let recovery_now = due_at + Duration::minutes(5) + Duration::seconds(5);
        let next_cycle = recovery_now + Duration::seconds(30);
        let fire_key = format!("schedule:nightly:{}", format_datetime(due_at));
        let rule = schedule_rule(
            AutomationTriggerConfig::Schedule {
                every: Some(EverySchedule { seconds: 60 }),
                daily_at: None,
                weekly_at: None,
            },
            "{{schedule.due_at}}",
        );
        prepared_automation_task(
            &root,
            "nightly",
            AutomationTriggerKind::Schedule,
            &fire_key,
            due_at,
            due_at,
            TaskStatus::Queued,
        );
        let tasks = load_task_metadata(&root).unwrap();
        let rules = vec![rule.clone()];
        let rule_map = rule_map(&rules);
        let mut state = AutomationState::new();
        let mut report = recovery_report(recovery_now);
        recover_prepared_automation_launches(
            &tasks,
            &rule_map,
            &mut state,
            1,
            recovery_now,
            &mut report,
        )
        .unwrap();

        let candidate = schedule_candidate(&rule, &mut state, next_cycle).unwrap();

        assert!(candidate.is_none());
        assert_eq!(
            state.rules["nightly"].next_due,
            Some(due_at + Duration::minutes(6))
        );
    }

    #[test]
    fn duplicate_recovered_fire_keys_recover_only_oldest_manifest() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let due_at = OffsetDateTime::from_unix_timestamp(1_700_000_000).unwrap();
        let fire_key = format!("schedule:nightly:{}", format_datetime(due_at));
        let first_created = due_at;
        let second_created = due_at + Duration::seconds(1);
        let (first, first_dir) = prepared_automation_task(
            &root,
            "nightly",
            AutomationTriggerKind::Schedule,
            &fire_key,
            due_at,
            first_created,
            TaskStatus::Queued,
        );
        let (second, second_dir) = prepared_automation_task(
            &root,
            "nightly",
            AutomationTriggerKind::Schedule,
            &fire_key,
            due_at,
            second_created,
            TaskStatus::Queued,
        );
        let rule = schedule_rule(
            AutomationTriggerConfig::Schedule {
                every: Some(EverySchedule { seconds: 60 }),
                daily_at: None,
                weekly_at: None,
            },
            "{{schedule.due_at}}",
        );
        let tasks = load_task_metadata(&root).unwrap();
        let rules = vec![rule];
        let rule_map = rule_map(&rules);
        let mut state = AutomationState::new();
        let mut report = recovery_report(due_at + Duration::seconds(10));

        let launches = recover_prepared_automation_launches(
            &tasks,
            &rule_map,
            &mut state,
            4,
            due_at + Duration::seconds(10),
            &mut report,
        )
        .unwrap();

        assert_eq!(launches.len(), 1);
        assert_eq!(launches[0].task_id, first.id);
        assert_eq!(report.skipped.len(), 1);
        assert_eq!(report.skipped[0].rule_id, "nightly");
        assert_eq!(
            report.skipped[0].fire_key.as_deref(),
            Some(fire_key.as_str())
        );
        assert_eq!(
            report.skipped[0].reason,
            "duplicate recovered automation fire key"
        );
        assert!(tui_launch_manifest_path(&first_dir).exists());
        assert!(tui_launch_manifest_path(&second_dir).exists());
        assert_ne!(first.id, second.id);
    }

    #[test]
    fn recovered_schedule_parse_failure_recomputes_future_due_and_records_error() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let now = OffsetDateTime::from_unix_timestamp(1_700_000_000).unwrap();
        let future = now
            .date()
            .with_time(Time::from_hms(now.hour() + 1, now.minute(), 0).unwrap())
            .assume_utc();
        let fire_key = "schedule:nightly:not-rfc3339";
        let rule = schedule_rule(
            AutomationTriggerConfig::Schedule {
                every: None,
                daily_at: Some(format!("{:02}:{:02}", future.hour(), future.minute())),
                weekly_at: None,
            },
            "{{schedule.due_at}}",
        );
        prepared_automation_task(
            &root,
            "nightly",
            AutomationTriggerKind::Schedule,
            fire_key,
            now,
            now,
            TaskStatus::Queued,
        );
        let tasks = load_task_metadata(&root).unwrap();
        let rules = vec![rule];
        let rule_map = rule_map(&rules);
        let mut state = AutomationState::new();
        let mut report = recovery_report(now);

        let launches = recover_prepared_automation_launches(
            &tasks,
            &rule_map,
            &mut state,
            1,
            now,
            &mut report,
        )
        .unwrap();

        assert_eq!(launches.len(), 1);
        let rule_state = state.rules.get("nightly").unwrap();
        assert_eq!(rule_state.next_due, Some(future));
        assert!(
            rule_state
                .last_error
                .as_deref()
                .unwrap()
                .contains("failed to parse recovered schedule fire key")
        );
    }
}
