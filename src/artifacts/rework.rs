use anyhow::{Result, ensure};

use super::{
    ArtifactStore, ReworkOrigin, ReworkTrigger, StepStatus, StepTaskMetadata, TaskMetadata,
    TaskStatus,
};
use crate::workflows::types::WorkflowGraph;

pub(crate) fn reset_rework_descendants(
    store: &ArtifactStore,
    metadata: &mut TaskMetadata,
    graph: &WorkflowGraph,
    implement_step: &str,
    trigger: ReworkTrigger,
) -> Result<()> {
    let reset_ids = graph.descendant_step_ids_inclusive(implement_step)?;
    store.ensure_metadata_matches_store(metadata)?;
    *metadata = store.mutate_current_metadata(|current| {
        if let Some(g) = current.subtasks.as_mut().and_then(|s| s.workflow.as_mut()) {
            ensure!(
                matches!(
                    g.phase,
                    super::GroupPhase::Integrating | super::GroupPhase::Verified
                ),
                "Not integrating"
            );
            g.phase = super::GroupPhase::Integrating;
            g.integration = None;
        }
        // Only the reviewed implementation may acquire a new model. Keep
        // unrelated options from the latest durable snapshot.
        let id = super::configuration_id(implement_step);
        if matches!(trigger, ReworkTrigger::Review)
            && let Some(model) = metadata
                .runtime_options
                .as_ref()
                .and_then(|opts| opts.repair_models.get(id))
        {
            current
                .runtime_options
                .get_or_insert_default()
                .repair_models
                .insert(id.to_owned(), model.clone());
        }
        // Queue tests stage the replay pointer and Queued status together.
        // All other recovery state belongs to the latest durable snapshot.
        if metadata.status == TaskStatus::Queued
            && let Some(sequence) = metadata
                .step(implement_step)
                .and_then(|step| step.retry_state.delivery_rework_execution)
        {
            let retry = &mut current.step_mut(implement_step)?.retry_state;
            ensure!(
                retry
                    .delivery_rework_execution
                    .is_none_or(|saved| saved == sequence),
                "delivery replay changed for step '{implement_step}' during rework"
            );
            retry.delivery_rework_execution = Some(sequence);
            current.set_status(TaskStatus::Queued);
        }
        let numbered = current.workflow_id == "plan_implement_review"
            && super::configuration_id(implement_step) == "implement";
        if numbered {
            ensure!(
                current.active_implementation() == implement_step,
                "implementation round changed"
            );
            let index = current
                .steps
                .iter()
                .position(|s| s.id == implement_step)
                .ok_or_else(|| anyhow::anyhow!("missing implementation"))?;
            let source = match trigger {
                ReworkTrigger::Checkpoint => implement_step,
                ReworkTrigger::Review => "review",
                ReworkTrigger::GitTests => "git",
                ReworkTrigger::Tests | ReworkTrigger::DeliveryTests => "tests",
            };
            let execution = current
                .latest_step_execution(source)
                .ok_or_else(|| anyhow::anyhow!("missing rework execution for {source}"))?
                .sequence;
            ensure!(
                metadata
                    .latest_step_execution(source)
                    .is_some_and(|e| e.sequence == execution),
                "rework source changed"
            );
            ensure!(
                metadata
                    .step(implement_step)
                    .is_some_and(|s| s.pending_question == current.steps[index].pending_question),
                "implementation checkpoint changed"
            );
            let mut next = StepTaskMetadata::pending(
                graph
                    .step(implement_step)
                    .ok_or_else(|| anyhow::anyhow!("missing implementation step"))?,
            );
            let number = current
                .steps
                .iter()
                .filter(|s| s.retry_state.rework.is_some())
                .count()
                + 1;
            // Fresh downstream Plans can have archived rounds outside the runtime graph.
            let number = if current
                .plan_member()
                .is_some_and(|p| p.superseded_through > 0)
            {
                current
                    .step_executions
                    .iter()
                    .filter_map(|e| super::rework_number(&e.step_id))
                    .map(|n| n as usize + 1)
                    .max()
                    .unwrap_or(1)
                    .max(number)
            } else {
                number
            };
            next.id = format!("rework-{number}");
            let previous = &mut current.steps[index];
            previous.status = StepStatus::Completed;
            previous.error = None;
            previous.pending_question = None;
            previous
                .completed_at
                .get_or_insert_with(time::OffsetDateTime::now_utc);
            next.retry_state.last_success_at = previous.completed_at;
            next.retry_state.delivery_rework_execution =
                previous.retry_state.delivery_rework_execution.take();
            next.retry_state.rework = Some(ReworkOrigin { trigger, execution });
            current.steps.insert(index + 1, next);
            if trigger != ReworkTrigger::DeliveryTests
                && current.status == TaskStatus::WaitingForUser
            {
                current.set_status(TaskStatus::Stopped);
            }
        }
        for step_id in reset_ids {
            if numbered && (step_id == implement_step || step_id == "refactor") {
                continue;
            }
            let saved = current.step_mut(&step_id)?;
            ensure!(
                metadata
                    .step(&step_id)
                    .is_some_and(|step| step.pending_question == saved.pending_question),
                "pending question changed for step '{step_id}' during rework"
            );
            saved.reset_for_retry();
            saved.retry_state.git_retry_patch = None;
        }
        current.touch();
        Ok(true)
    })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use std::{cell::Cell, fs, rc::Rc};

    use super::{ReworkTrigger, reset_rework_descendants};
    use crate::artifacts::{
        ArtifactStore, StepStatus, StepTaskMetadata, TaskKind, TaskMetadata, TaskStatus,
        set_before_persist_fault_hook,
    };
    use crate::workflows::types::{GateResult, Step, WorkflowGraph};

    #[test]
    fn reset_rework_descendants_is_inclusive_and_preserves_user_fields() {
        let (_temp, target) = crate::test_support::temp_utf8_dir();
        let implement =
            Step::ask_user::<GateResult>("implement", "implement?", Vec::new()).unwrap();
        let tests =
            Step::ask_user::<GateResult>("tests", "tests?", vec!["implement".to_owned()]).unwrap();
        let review =
            Step::ask_user::<GateResult>("review", "review?", vec!["tests".to_owned()]).unwrap();
        let graph = WorkflowGraph::new(vec![implement, tests, review]).unwrap();
        let mut metadata = TaskMetadata::new("test", target.clone(), None, TaskKind::Workflow, 1);
        metadata.steps = graph
            .steps()
            .iter()
            .map(StepTaskMetadata::pending)
            .collect();
        for step in &mut metadata.steps {
            step.status = StepStatus::Completed;
            step.artifact = Some(format!("artifacts/{}.json", step.id));
        }
        let implement = metadata.step_mut("implement").unwrap();
        assert!(!implement.eta_threshold_reached);
        implement.eta_threshold_reached = true;
        let store = ArtifactStore::create(&target, &metadata).unwrap();
        for step_id in ["implement", "tests", "review"] {
            store
                .write_question(step_id, &json!({"prompt": "retry?"}))
                .unwrap();
        }
        metadata = store.read_metadata().unwrap();
        metadata.set_status(TaskStatus::Queued);
        metadata
            .step_mut("implement")
            .unwrap()
            .retry_state
            .delivery_rework_execution = Some(2);
        let mut newer = store.read_metadata().unwrap();
        newer.runtime_options = Some(crate::task_options::TaskOptions::serial());
        newer
            .step_mut("tests")
            .unwrap()
            .retry_state
            .process_retries_used = 3;
        newer.add_step_execution_artifact_path(1, "01-implement/diagnostics.log");
        newer.complete_step_execution(1, time::OffsetDateTime::UNIX_EPOCH);
        newer.record_step_execution_start("review", 2, time::OffsetDateTime::now_utc());
        store.replace_metadata(&newer).unwrap();
        store
            .update_labels(|labels| {
                labels.push("concurrent-user-label".to_owned());
                Ok(())
            })
            .unwrap();
        store.set_favorite(true).unwrap();

        let writes = Rc::new(Cell::new(0));
        let _guard = set_before_persist_fault_hook({
            let writes = writes.clone();
            move |path| {
                if path.ends_with("task.json") {
                    writes.set(writes.get() + 1);
                }
                Ok(())
            }
        });
        reset_rework_descendants(
            &store,
            &mut metadata,
            &graph,
            "implement",
            ReworkTrigger::Tests,
        )
        .unwrap();

        let persisted = store.read_metadata().unwrap();
        assert!(persisted.step("implement").unwrap().eta_threshold_reached);
        assert!(!persisted.step("tests").unwrap().eta_threshold_reached);
        assert_eq!(writes.get(), 1);
        assert_eq!(persisted.step_executions, newer.step_executions);
        assert_eq!(metadata.step_executions, newer.step_executions);
        assert_eq!(persisted.status, TaskStatus::Queued);
        assert_eq!(
            persisted
                .step("implement")
                .unwrap()
                .retry_state
                .delivery_rework_execution,
            Some(2)
        );
        assert_eq!(
            persisted
                .step("tests")
                .unwrap()
                .retry_state
                .process_retries_used,
            3
        );
        assert_eq!(persisted.runtime_options, newer.runtime_options);
        assert_eq!(metadata.runtime_options, newer.runtime_options);
        assert_eq!(persisted.labels, ["concurrent-user-label"]);
        assert!(persisted.favorite);
        assert_eq!(metadata.labels, persisted.labels);
        assert!(metadata.favorite);
        assert!(persisted.steps.iter().all(|step| {
            step.status == StepStatus::Pending
                && step.artifact.is_none()
                && step.pending_question.is_none()
        }));
    }

    #[test]
    fn failed_reset_preserves_caller_disk_questions_and_prior_rework_request() {
        let (_temp, target) = crate::test_support::temp_utf8_dir();
        let graph = WorkflowGraph::new(vec![
            Step::ask_user::<GateResult>("plan", "plan?", vec![]).unwrap(),
            Step::ask_user::<GateResult>("implement", "implement?", vec!["plan".into()]).unwrap(),
            Step::ask_user::<GateResult>("tests", "tests?", vec!["implement".into()]).unwrap(),
        ])
        .unwrap();
        let mut metadata = TaskMetadata::new("test", target.clone(), None, TaskKind::Workflow, 1);
        metadata.steps = graph
            .steps()
            .iter()
            .map(StepTaskMetadata::pending)
            .collect();
        let store = ArtifactStore::create(&target, &metadata).unwrap();
        store.write_question("implement", &1).unwrap();
        store.write_question("tests", &1).unwrap();
        metadata = store.read_metadata().unwrap();
        store
            .append_test_rework_from_value("tests", "implement", "retry", true, json!({}))
            .unwrap();
        let other = store.write_question("plan", &1).unwrap();
        let caller = serde_json::to_value(&metadata).unwrap();
        let saved = fs::read(store.metadata_path()).unwrap();
        let guard = set_before_persist_fault_hook(|path| {
            if path.ends_with("task.json") {
                anyhow::bail!("injected reset failure");
            }
            Ok(())
        });
        let error = reset_rework_descendants(
            &store,
            &mut metadata,
            &graph,
            "implement",
            ReworkTrigger::Tests,
        )
        .unwrap_err();
        assert!(format!("{error:#}").contains("injected reset failure"));
        drop(guard);
        assert_eq!(serde_json::to_value(&metadata).unwrap(), caller);
        assert_eq!(fs::read(store.metadata_path()).unwrap(), saved);
        let newer = store.write_question("tests", &2).unwrap();
        let saved = fs::read(store.metadata_path()).unwrap();
        let error = reset_rework_descendants(
            &store,
            &mut metadata,
            &graph,
            "implement",
            ReworkTrigger::Tests,
        )
        .unwrap_err();
        assert!(error.to_string().contains("pending question changed"));
        assert_eq!(serde_json::to_value(&metadata).unwrap(), caller);
        assert_eq!(fs::read(store.metadata_path()).unwrap(), saved);
        assert_eq!(store.question_path("tests"), store.root().join(&newer));
        assert_eq!(
            store.automatic_test_reworks_with_sequence().unwrap().len(),
            1
        );
        metadata = store.read_metadata().unwrap();
        store.write_question("plan", &2).unwrap();
        reset_rework_descendants(
            &store,
            &mut metadata,
            &graph,
            "implement",
            ReworkTrigger::Tests,
        )
        .unwrap();
        assert_eq!(
            metadata.step("plan").unwrap().pending_question.as_deref(),
            Some("03-plan/question-0002.json")
        );
        assert!(store.root().join(other).is_file());
        assert!(store.root().join(newer).is_file());
    }
}
