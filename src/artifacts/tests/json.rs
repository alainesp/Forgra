use std::fs;

use serde_json::json;

use crate::test_support::temp_utf8_dir;
use crate::workflows::types::GateResult;

use super::*;

#[test]
fn unreadable_or_misplaced_metadata_is_skipped_without_quarantine() {
    use crate::artifacts::{ArtifactStore, TaskKind};
    let (_temp, target) = crate::test_support::temp_utf8_dir();
    let mut metadata = TaskMetadata::new("test", target.clone(), None, TaskKind::Workflow, 1);
    let store = ArtifactStore::create(&target, &metadata).unwrap();
    let path = store.metadata_path();
    metadata.id = Uuid::new_v4();
    write_json(&path, &metadata).unwrap();
    assert!(read_execution_task_metadata_or_quarantine(&path, "test").is_none());
    assert!(store.read_metadata().is_err());
    assert!(store.toggle_favorite().is_err());
    assert!(store.write_final_patch(b"wrong task").is_err());
    assert!(store.acquire_execution_for_write("plan", None).is_err());
    assert!(store.append_history_event("test", "message", None).is_err());
    assert!(read_task_dependency_metadata(&target, store.task_id()).is_err());
    assert_eq!(read_json::<TaskMetadata>(&path).unwrap().id, metadata.id);
    fs::remove_file(&path).unwrap();
    fs::create_dir(&path).unwrap();
    assert!(read_execution_task_metadata_or_quarantine(&path, "test").is_none());
    assert!(path.is_dir());
    assert!(!store.root().join(".corrupt").exists());
}

#[test]
fn discovery_only_returns_canonical_tasks_with_unambiguous_executions() {
    use crate::artifacts::{ArtifactStore, TaskKind, tasks_root};
    let (_temp, target) = crate::test_support::temp_utf8_dir();
    let mut metadata = TaskMetadata::new("test", target.clone(), None, TaskKind::Workflow, 1);
    metadata.record_step_execution_start("plan", 1, OffsetDateTime::UNIX_EPOCH);
    metadata.record_step_execution_start("plan", 2, OffsetDateTime::UNIX_EPOCH);
    let store = ArtifactStore::create(&target, &metadata).unwrap();
    let path = store.metadata_path();
    let copy = tasks_root(&target)
        .join(metadata.id.simple().to_string())
        .join("task.json");
    write_json(&copy, &metadata).unwrap();
    assert!(read_execution_task_metadata_or_quarantine(&copy, "test").is_none());
    assert!(copy.is_file());
    assert!(read_execution_task_metadata_or_quarantine(&path, "test").is_some());

    for field in ["sequence", "execution_dir"] {
        let mut invalid = serde_json::to_value(&metadata).unwrap();
        invalid["step_executions"][1][field] = invalid["step_executions"][0][field].clone();
        write_json(&path, &invalid).unwrap();
        assert!(read_execution_task_metadata_or_quarantine(&path, "test").is_none());
        assert!(ArtifactStore::open(&target, metadata.id).is_err());
        assert!(read_task_dependency_metadata(&target, metadata.id).is_err());
        assert_eq!(read_json::<Value>(&path).unwrap(), invalid);
    }
    assert!(!store.root().join(".corrupt").exists());
}

#[test]
fn retired_ask_graphs_are_skipped_without_rewriting_or_quarantine() {
    use crate::artifacts::{ArtifactStore, StepTaskMetadata, TaskKind};
    use crate::workflows::types::{StepAutomationMode, WorkflowGraph, WorkflowInput};

    let (_temp, target) = temp_utf8_dir();
    let registry = crate::workflows::built_in_registry().unwrap();
    let input = WorkflowInput {
        user_prompt: "Explain this repository".into(),
        target: target.clone(),
        input: None,
        image_attachments: vec![],
    };
    let graph = registry.require("ask").unwrap().graph(&input).unwrap();
    let implementation = registry
        .require("plan_implement_review")
        .unwrap()
        .graph(&input)
        .unwrap();
    let plan = implementation
        .step("plan")
        .unwrap()
        .clone()
        .with_automation(StepAutomationMode::Automatic);
    let mut ask = graph.step("ask").unwrap().clone();
    let mut audit = ask.clone();
    audit.prompt_catalog_id = "workflow.ask.audit".into();
    ask.required_artifacts.push("plan".into());

    for steps in [vec![plan, ask], vec![audit]] {
        let mut metadata = TaskMetadata::new("ask", target.clone(), None, TaskKind::Workflow, 1);
        metadata.steps = steps.iter().map(StepTaskMetadata::pending).collect();
        metadata.set_test_graph(WorkflowGraph::new(steps).unwrap());
        let store = ArtifactStore::create(&target, &metadata).unwrap();
        let path = store.metadata_path();
        let before = fs::read(&path).unwrap();
        assert!(
            ArtifactStore::open(&target, metadata.id)
                .unwrap_err()
                .is::<UnsupportedRecord>()
        );
        assert!(read_execution_task_metadata_or_quarantine(&path, "task").is_none());
        assert!(
            store
                .toggle_favorite()
                .unwrap_err()
                .is::<UnsupportedRecord>()
        );
        assert_eq!(fs::read(path).unwrap(), before);
        assert!(!store.root().join(".corrupt").exists());
    }
}

#[test]
fn unsupported_harness_remains_inspectable_but_cannot_be_mutated() {
    use crate::artifacts::{ArtifactStore, StepTaskMetadata, TaskKind};
    let (_temp, target) = crate::test_support::temp_utf8_dir();
    let mut metadata = TaskMetadata::new("test", target.clone(), None, TaskKind::Workflow, 1);
    let step =
        crate::workflows::types::Step::ask_user::<GateResult>("ask", "ask?", vec![]).unwrap();
    metadata.steps.push(StepTaskMetadata::pending(&step));
    let store = ArtifactStore::create(&target, &metadata).unwrap();
    let path = store.metadata_path();
    let mut value = serde_json::to_value(&metadata).unwrap();
    value["steps"][0]["harness"] = json!("opencode");
    write_json(&path, &value).unwrap();
    assert!(read_execution_task_metadata_or_quarantine(&path, "test").is_none());
    assert!(store.read_metadata().unwrap_err().is::<UnsupportedRecord>());
    assert!(
        store
            .set_favorite(true)
            .unwrap_err()
            .is::<UnsupportedRecord>()
    );
    assert!(
        read_task_dependency_metadata(&target, metadata.id)
            .unwrap_err()
            .is::<UnsupportedRecord>()
    );
    assert_eq!(read_json::<Value>(&path).unwrap(), value);
    assert!(!store.root().join(".corrupt").exists());
}

#[test]
fn schema_validation_accepts_valid_and_rejects_malformed() {
    let schema = serde_json::to_value(schemars::schema_for!(GateResult)).unwrap();
    let valid = json!({
        "passed": true,
        "summary": "ok"
    });
    validate_json(&valid, &schema).expect("valid artifact");

    let invalid = json!({
        "summary": "missing passed"
    });
    let error = validate_json(&invalid, &schema).unwrap_err();
    assert!(error.to_string().contains("passed"), "{error}");
}

#[test]
fn patch_output_fields_are_inserted_together() {
    let mut value = json!({"summary": "done"});

    insert_patch_output_fields(
        &mut value,
        vec!["src/main.rs".to_owned()],
        Some("patches/plan.patch"),
    );

    assert_eq!(
        value,
        json!({
            "summary": "done",
            "changed_files": ["src/main.rs"],
            "patch_artifact": "patches/plan.patch",
        })
    );

    insert_patch_output_fields(&mut value, vec!["src/lib.rs".to_owned()], None);

    assert_eq!(
        value,
        json!({
            "summary": "done",
            "changed_files": ["src/lib.rs"],
            "patch_artifact": null,
        })
    );
}

#[test]
fn patch_output_fields_ignore_non_object_values() {
    for original in [
        Value::Null,
        json!(false),
        json!(42),
        json!("text"),
        json!([{}]),
    ] {
        let mut value = original.clone();
        insert_patch_output_fields(&mut value, vec!["x".to_owned()], Some("patch"));
        assert_eq!(value, original);
    }
}

#[test]
fn repeated_quarantine_of_same_source_name_preserves_both_payloads() {
    let (_temp, root) = temp_utf8_dir();
    let source = root.join("task.json");

    fs::write(&source, "first corrupt payload").unwrap();
    let first = quarantine_corrupt_json(&source, "task metadata", &"invalid JSON").unwrap();
    assert!(!source.exists());
    fs::write(&source, "second corrupt payload").unwrap();
    let second = quarantine_corrupt_json(&source, "task metadata", &"invalid JSON").unwrap();
    assert!(!source.exists());

    assert_ne!(first, second);
    assert_eq!(fs::read_to_string(&first).unwrap(), "first corrupt payload");
    assert_eq!(
        fs::read_to_string(&second).unwrap(),
        "second corrupt payload"
    );
    for destination in [first, second] {
        assert_eq!(
            destination.parent(),
            Some(root.join(".corrupt").as_std_path())
        );
        assert!(
            destination
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("task.json.") && name.ends_with(".corrupt"))
        );
    }
}
