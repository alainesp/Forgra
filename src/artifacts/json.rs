use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result, bail};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::workflows::types::HarnessRole;

use super::persistence::{
    sync_parent_dir_best_effort, write_atomic_text, write_atomic_text_noclobber,
};
use super::{TaskDependencyMetadata, TaskMetadata};

pub fn read_json<T: DeserializeOwned>(path: impl AsRef<Path>) -> Result<T> {
    #[cfg(test)]
    crate::tui::guarded_fs::check();
    let path = path.as_ref();
    let bytes = fs::read(path).with_context(|| format!("reading {}", path.display()))?;
    serde_json::from_slice(&bytes).map_err(|error| {
        if error.is_data() && serde_json::from_slice::<serde::de::IgnoredAny>(&bytes).is_ok() {
            UnsupportedRecord(format!("{}: {error}", path.display())).into()
        } else {
            anyhow::Error::new(error).context(format!("parsing {}", path.display()))
        }
    })
}

pub fn write_json<T: Serialize>(path: impl AsRef<Path>, value: &T) -> Result<()> {
    let path = path.as_ref();
    let text = serde_json::to_string_pretty(value)?;
    write_atomic_text(path, &text).with_context(|| format!("writing JSON file {}", path.display()))
}

pub(crate) fn write_json_noclobber<T: Serialize>(
    path: impl AsRef<Path>,
    value: &T,
) -> Result<bool> {
    let path = path.as_ref();
    let text = serde_json::to_string_pretty(value)?;
    write_atomic_text_noclobber(path, &text)
        .with_context(|| format!("writing JSON file {}", path.display()))
}

pub(crate) fn read_json_or_quarantine<T: DeserializeOwned>(
    path: impl AsRef<Path>,
    label: &str,
) -> Option<T> {
    let path = path.as_ref();
    try_read_json_or_quarantine(path, label).unwrap_or_else(|error| {
        tracing::warn!("skipping unreadable {label} {}: {error:#}", path.display());
        None
    })
}

pub(super) fn try_read_json_or_quarantine<T: DeserializeOwned>(
    path: &Path,
    label: &str,
) -> Result<Option<T>> {
    match read_json(path) {
        Ok(value) => Ok(Some(value)),
        Err(error) if error.is::<serde_json::Error>() => {
            quarantine_corrupt_json(path, label, &error)
                .with_context(|| format!("quarantining malformed {label} {}", path.display()))?;
            Ok(None)
        }
        Err(error) => Err(error),
    }
}

#[derive(Debug, thiserror::Error)]
#[error("unsupported record {0}")]
pub(crate) struct UnsupportedRecord(pub String);

pub(crate) fn pre_removal_opencode_harness_id(value: &Value) -> Option<&str> {
    fn legacy(entry: &Value) -> Option<&str> {
        entry["harness"]
            .as_str()
            .filter(|id| matches!(*id, "opencode" | "fake_opencode" | "fake-opencode"))
    }

    for step in value["steps"].as_array().into_iter().flatten() {
        if let Some(id) = legacy(step)
            .or_else(|| legacy(&step["latest_harness_invocation"]))
            .or_else(|| {
                step["explanation_usage"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .find_map(legacy)
            })
        {
            return Some(id);
        }
    }
    for execution in value["step_executions"].as_array().into_iter().flatten() {
        if let Some(id) = legacy(&execution["invocation"])
            .or_else(|| {
                execution["forecast"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .find_map(legacy)
            })
            .or_else(|| {
                execution["requests"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .find_map(|request| legacy(&request["selection"]))
            })
        {
            return Some(id);
        }
    }
    if let Some(steps) = value["graph"]["steps"].as_array()
        && let Some(id) = steps.iter().find_map(legacy)
    {
        return Some(id);
    }
    for options in [&value["runtime_options"], value] {
        for key in ["step_harness_overrides", "role_overrides", "repair_models"] {
            if let Some(profiles) = options[key].as_object()
                && let Some(id) = profiles.values().find_map(legacy)
            {
                return Some(id);
            }
        }
    }
    None
}

pub(crate) fn validate_claude_marker(path: &camino::Utf8Path, value: &Value) -> Result<()> {
    validate_claude_references(path, value, value["claude_acp_backed"] == true)
}

pub(crate) fn validate_claude_references(
    path: &camino::Utf8Path,
    value: &Value,
    marked: bool,
) -> Result<()> {
    fn check(value: &Value, marked: bool, marked_explanations: bool) -> Result<(), &str> {
        match value {
            Value::Array(items) => {
                for item in items {
                    check(item, marked, marked_explanations)?;
                }
            }
            Value::Object(map) => {
                for (key, item) in map {
                    if matches!(
                        key.as_str(),
                        "harness" | "provider" | "actual_provider" | "interactive_harness"
                    ) && let Some(id) = item.as_str()
                        && (matches!(id, "fake_claude" | "fake-claude")
                            || (id == "claude" && !marked))
                    {
                        return Err(id);
                    }
                    // A mixed chat can authorize its Explain history independently.
                    let child_marked =
                        marked || (marked_explanations && key == "explanation_usage");
                    check(item, child_marked, marked_explanations)?;
                }
            }
            _ => {}
        }
        Ok(())
    }
    check(value, marked, value["claude_explanations"] == true).map_err(|id| {
        UnsupportedRecord(format!(
            "{path}: unsupported harness '{id}' in retired Claude record"
        ))
        .into()
    })
}

fn parse_task_metadata(path: &camino::Utf8Path, value: Value) -> Result<TaskMetadata> {
    validate_claude_marker(path, &value)?;
    if value.get("acp_backed").and_then(Value::as_bool) != Some(true)
        && let Some(id) = pre_removal_opencode_harness_id(&value)
    {
        return Err(UnsupportedRecord(format!(
            "{path}: unsupported harness '{id}' in pre-removal OpenCode record"
        ))
        .into());
    }
    let metadata: TaskMetadata = serde_json::from_value(value)
        .map_err(|error| UnsupportedRecord(format!("{path}: {error}")))?;
    if let Some(dir) = path.parent()
        && crate::launch_manifest::tui_launch_manifest_path(dir).try_exists()?
    {
        crate::launch_manifest::read_tui_launch_manifest(dir)
            .map_err(|error| UnsupportedRecord(format!("{dir}: {error:#}")))?;
    }
    if metadata.steps.iter().any(|step| step.id == "checks")
        || metadata
            .step_executions
            .iter()
            .any(|e| e.step_id == "checks")
    {
        return Err(UnsupportedRecord(format!("{path}: obsolete step identifier")).into());
    }
    if metadata.steps.iter().any(|step| {
        step.status == super::StepStatus::Blocked
            && step.retry_state.conflict_review.is_none()
            && step.error.as_deref().is_some_and(|message| {
                message.starts_with("conflict resolver edited paths outside original patch scope:")
            })
    }) {
        return Err(
            UnsupportedRecord(format!("{path}: missing conflict review checkpoint")).into(),
        );
    }
    if metadata.github_source.is_some() && metadata.tracker_source.is_none() {
        return Err(UnsupportedRecord(format!("{path}: missing tracker_source")).into());
    }
    if matches!(
        metadata.workflow_id.as_str(),
        "__auto_learn" | "__subtask_planner" | "triage"
    ) {
        return Err(UnsupportedRecord(format!("{path}: workflow {}", metadata.workflow_id)).into());
    }
    if let Some(graph) = &metadata.graph {
        if metadata.kind == super::TaskKind::Workflow {
            if metadata.prompt_snapshot.is_none() {
                return Err(UnsupportedRecord(format!("{path}: missing prompt_snapshot")).into());
            }
            if metadata.runtime_options.is_none() {
                return Err(UnsupportedRecord(format!("{path}: missing runtime_options")).into());
            }
        }
        for step in graph.steps() {
            if step.id == "checks"
                || matches!(
                    step.output_type_title(),
                    Some(
                        "AutoLearnResult"
                            | "TriageClassificationResult"
                            | "ReviewResult"
                            | "ReviewResultV2"
                    )
                )
                || (metadata.workflow_id == crate::workflows::ASK_WORKFLOW_ID
                    && (step.id != "ask"
                        || step.prompt_catalog_id != "workflow.ask.ask"
                        || !step.required_artifacts.is_empty()
                        || step.harness_role != Some(HarnessRole::WorkflowAsk)))
            {
                return Err(
                    UnsupportedRecord(format!("{path}: incompatible step {}", step.id)).into(),
                );
            }
        }
    }
    Ok(metadata)
}

pub(super) fn read_task_metadata(path: &camino::Utf8Path) -> Result<TaskMetadata> {
    parse_task_metadata(path, read_json(path)?)
        .with_context(|| format!("reading task metadata {path}"))
}

pub(crate) fn read_task_for_scan(path: &camino::Utf8Path) -> Result<TaskMetadata> {
    let metadata = read_task_metadata(path)?;
    let root = path.parent().context("missing task directory")?;
    super::ArtifactStore::validate_scanned_history(root, &metadata)?;
    Ok(metadata)
}

pub(crate) fn read_task_dependency_metadata(
    base: &camino::Utf8Path,
    id: Uuid,
) -> Result<TaskDependencyMetadata> {
    let (_, metadata) = super::ArtifactStore::open_with_metadata(base, id)?;
    Ok(TaskDependencyMetadata {
        group: metadata.plan_group().cloned(),
        target: metadata.target,
        status: metadata.status,
        depends_on: metadata.depends_on,
        parent_subtask: metadata.parent_subtask,
        git_commit: metadata.git_commit,
        previous_deliveries: metadata.previous_deliveries,
        pull_request: metadata.pull_request,
    })
}

pub(crate) fn read_execution_task_metadata_or_quarantine(
    path: &camino::Utf8Path,
    label: &str,
) -> Option<TaskMetadata> {
    let value = super::read_json_or_quarantine::<Value>(path, label)?;
    if value.get("storage_layout").and_then(Value::as_str) != Some("execution_v1") {
        return None;
    }
    match parse_task_metadata(path, value) {
        Ok(metadata) => {
            // Callers reopen by id. Only return the exact directory task_root would use.
            let directory = path.parent().and_then(|dir| dir.file_name());
            if directory != Some(metadata.id.to_string().as_str()) {
                tracing::warn!(
                    "skipping {label} {path}: directory does not match task id {}",
                    metadata.id
                );
                return None;
            }
            let retries =
                match super::ArtifactStore::validate_scanned_history(path.parent()?, &metadata) {
                    Ok(retries) => retries,
                    Err(error) => {
                        tracing::warn!("skipping {label} {path}: {error:#}");
                        return None;
                    }
                };
            let mut metadata = metadata;
            for execution in &mut metadata.step_executions {
                if let Some(Some(cause)) = retries.get(&execution.sequence) {
                    execution.retry_cause = Some(*cause);
                }
            }
            Some(metadata)
        }
        Err(error) => {
            tracing::warn!("skipping {label} {path}: {error:#}");
            None
        }
    }
}

pub(crate) fn quarantine_corrupt_json(
    path: impl AsRef<Path>,
    label: &str,
    error: &dyn std::fmt::Display,
) -> Option<PathBuf> {
    let path = path.as_ref();
    let result = move_corrupt_json_to_quarantine(path);
    match result {
        Ok(quarantine_path) => {
            tracing::warn!(
                "quarantined corrupt {label} JSON {} to {}: {error}",
                path.display(),
                quarantine_path.display()
            );
            Some(quarantine_path)
        }
        Err(quarantine_error) => {
            tracing::warn!(
                "failed to quarantine corrupt {label} JSON {} after read error ({error}): {quarantine_error:#}",
                path.display()
            );
            None
        }
    }
}

fn move_corrupt_json_to_quarantine(path: &Path) -> Result<PathBuf> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty());
    let corrupt_dir = parent
        .map(|parent| parent.join(".corrupt"))
        .unwrap_or_else(|| PathBuf::from(".corrupt"));
    fs::create_dir_all(&corrupt_dir)
        .with_context(|| format!("creating corrupt JSON quarantine {}", corrupt_dir.display()))?;
    let original = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("json");
    let timestamp = OffsetDateTime::now_utc().unix_timestamp_nanos();
    let candidate = corrupt_dir.join(format!("{original}.{timestamp}.{}.corrupt", Uuid::new_v4()));
    fs::rename(path, &candidate).with_context(|| {
        format!(
            "moving corrupt JSON {} to {}",
            path.display(),
            candidate.display()
        )
    })?;
    sync_parent_dir_best_effort(&candidate);
    sync_parent_dir_best_effort(path);
    Ok(candidate)
}

fn compiled_schema_validator(schema: &Value) -> Result<Arc<jsonschema::Validator>> {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};

    static CACHE: OnceLock<Mutex<HashMap<Vec<u8>, Arc<jsonschema::Validator>>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let key = serde_json::to_vec(schema)?;
    if let Some(validator) = cache
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .get(&key)
        .cloned()
    {
        return Ok(validator);
    }
    let validator = Arc::new(jsonschema::validator_for(schema)?);
    let mut guard = cache
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if guard.len() >= 256 {
        guard.clear();
    }
    guard.insert(key, Arc::clone(&validator));
    Ok(validator)
}

pub fn validate_json(value: &Value, schema: &Value) -> Result<()> {
    let validator = compiled_schema_validator(schema)?;
    if validator.is_valid(value) {
        return Ok(());
    }

    // Validate the original. Replacing an image object with a string could
    // otherwise make the instance schema-valid and hide the actual error.
    let mut safe = value.clone();
    crate::log_redaction::scrub_payload(&mut safe, false);
    let mask = safe != *value;
    let errors = validator
        .iter_errors(value)
        .map(|error| {
            if mask {
                format!("{} at {}", error.masked(), error.instance_path)
            } else {
                format!("{} at {}", error, error.instance_path)
            }
        })
        .collect::<Vec<_>>()
        .join("; ");
    // Schema errors can quote the entire rejected value, including in the
    // final failure saved after the structured repair budget is exhausted.
    bail!("{}", crate::log_redaction::scrub_images(&errors));
}

pub fn insert_patch_output_fields(
    value: &mut Value,
    changed_files: Vec<String>,
    patch_rel: Option<&str>,
) {
    let Some(object) = value.as_object_mut() else {
        return;
    };

    object.insert("changed_files".to_owned(), Value::from(changed_files));
    object.insert("patch_artifact".to_owned(), Value::from(patch_rel));
}

#[cfg(test)]
#[path = "tests/json.rs"]
mod ownership_tests;
