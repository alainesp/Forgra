use std::fs;

use serde_json::json;
use tempfile::tempdir;

use crate::workflows::types::GateResult;

use super::*;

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
    assert!(validate_json(&invalid, &schema).is_err());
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
    let mut non_object = Value::Null;
    insert_patch_output_fields(&mut non_object, vec!["x".to_owned()], Some("patch"));
    assert_eq!(non_object, Value::Null);
}

#[test]
fn repeated_quarantine_of_same_source_name_preserves_both_payloads() {
    let temp = tempdir().unwrap();
    let source = temp.path().join("task.json");

    fs::write(&source, "first corrupt payload").unwrap();
    let first = quarantine_corrupt_json(&source, "task metadata", &"invalid JSON").unwrap();
    fs::write(&source, "second corrupt payload").unwrap();
    let second = quarantine_corrupt_json(&source, "task metadata", &"invalid JSON").unwrap();

    assert_ne!(first, second);
    assert_eq!(fs::read_to_string(&first).unwrap(), "first corrupt payload");
    assert_eq!(
        fs::read_to_string(&second).unwrap(),
        "second corrupt payload"
    );
    for destination in [first, second] {
        assert_eq!(
            destination.parent(),
            Some(temp.path().join(".corrupt").as_path())
        );
        assert!(
            destination
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("task.json.") && name.ends_with(".corrupt"))
        );
    }
}
