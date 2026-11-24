use anyhow::Result;

use super::{ArtifactStore, TaskMetadata};
use crate::workflows::types::WorkflowGraph;

pub(crate) fn reset_rework_descendants(
    store: &ArtifactStore,
    metadata: &mut TaskMetadata,
    graph: &WorkflowGraph,
    implement_step: &str,
) -> Result<()> {
    let reset_ids = metadata.enabled_descendants_inclusive(graph, implement_step)?;
    for step_id in reset_ids {
        metadata.update_step(&step_id, |step_meta| {
            step_meta.reset_for_retry();
        })?;
        store.remove_question(&step_id)?;
    }
    store.write_runtime_metadata_preserving_user_fields(metadata)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::reset_rework_descendants;
    use crate::artifacts::{ArtifactStore, StepStatus, StepTaskMetadata, TaskKind, TaskMetadata};
    use crate::workflows::types::{GateResult, Step, WorkflowGraph};

    #[test]
    fn reset_rework_descendants_is_inclusive_and_preserves_user_fields() {
        let (_temp, target) = crate::test_support::temp_utf8_dir();
        let implement =
            Step::ask_user::<GateResult>("implement", "implement?", Vec::new()).unwrap();
        let checks =
            Step::ask_user::<GateResult>("checks", "checks?", vec!["implement".to_owned()])
                .unwrap();
        let review =
            Step::ask_user::<GateResult>("review", "review?", vec!["checks".to_owned()]).unwrap();
        let graph = WorkflowGraph::new(vec![implement, checks, review]).unwrap();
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
        let store = ArtifactStore::create(&target, &metadata).unwrap();
        for step_id in ["implement", "checks", "review"] {
            store
                .write_question(step_id, &json!({"prompt": "retry?"}))
                .unwrap();
        }
        metadata = store.read_metadata().unwrap();
        store
            .update_labels(|labels| {
                labels.push("concurrent-user-label".to_owned());
                Ok(())
            })
            .unwrap();
        store.set_favorite(true).unwrap();

        reset_rework_descendants(&store, &mut metadata, &graph, "implement").unwrap();

        let persisted = store.read_metadata().unwrap();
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
}
