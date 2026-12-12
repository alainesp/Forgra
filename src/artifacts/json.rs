use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;
use time::OffsetDateTime;
use uuid::Uuid;

use super::persistence::{
    sync_parent_dir_best_effort, write_atomic_text, write_atomic_text_noclobber,
};
use super::{TaskDependencyMetadata, TaskMetadata};

pub fn read_json<T: DeserializeOwned>(path: impl AsRef<Path>) -> Result<T> {
    let path = path.as_ref();
    let bytes = fs::read(path).with_context(|| format!("reading {}", path.display()))?;
    serde_json::from_slice(&bytes).with_context(|| format!("parsing {}", path.display()))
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
#[error("unsupported harness '{0}' in saved run")]
pub(crate) struct UnsupportedHarness(pub String);

/// Validate the rest of a retired record with the normal serde types. The
/// substitute exists only in memory and must never reach execution or disk.
#[derive(Default)]
pub(crate) struct SavedHarnessValidation(Option<UnsupportedHarness>);

impl SavedHarnessValidation {
    pub(crate) fn inspect(&mut self, record: &mut Value) {
        if let Some(field) = record.get_mut("harness")
            && let Some(id) = field.as_str()
            && crate::workflows::types::removed_harness_id(id)
        {
            self.0
                .get_or_insert_with(|| UnsupportedHarness(id.to_owned()));
            *field = Value::String("codex".to_owned());
        }
    }

    pub(crate) fn inspect_options(&mut self, options: &mut Value) {
        for key in ["step_harness_overrides", "role_overrides"] {
            if let Some(profiles) = options.get_mut(key).and_then(Value::as_object_mut) {
                for profile in profiles.values_mut() {
                    self.inspect(profile);
                }
            }
        }
    }

    pub(crate) fn require_supported(self) -> Result<()> {
        match self.0 {
            Some(error) => Err(error.into()),
            None => Ok(()),
        }
    }
}

fn validate_task_metadata(mut value: Value) -> Result<(TaskMetadata, SavedHarnessValidation)> {
    let mut harnesses = SavedHarnessValidation::default();
    if let Some(steps) = value.get_mut("steps").and_then(Value::as_array_mut) {
        for step in steps {
            harnesses.inspect(step);
            if let Some(invocation) = step.get_mut("latest_harness_invocation") {
                harnesses.inspect(invocation);
            }
        }
    }
    if let Some(steps) = value
        .pointer_mut("/graph/steps")
        .and_then(Value::as_array_mut)
    {
        for step in steps {
            harnesses.inspect(step);
        }
    }
    if let Some(options) = value.get_mut("runtime_options") {
        harnesses.inspect_options(options);
    }
    Ok((serde_json::from_value(value)?, harnesses))
}

fn parse_task_metadata(path: &camino::Utf8Path, value: Value) -> Result<TaskMetadata> {
    let (metadata, harnesses) = validate_task_metadata(value)?;
    harnesses.require_supported()?;
    if let Some(error) = path
        .parent()
        .and_then(crate::launch_manifest::unsupported_manifest_harness)
    {
        return Err(error.into());
    }
    Ok(metadata)
}

pub(super) fn read_task_metadata(path: &camino::Utf8Path) -> Result<TaskMetadata> {
    parse_task_metadata(path, read_json(path)?)
        .with_context(|| format!("reading task metadata {path}"))
}

pub(crate) fn read_task_dependency_metadata(
    base: &camino::Utf8Path,
    id: Uuid,
) -> Result<TaskDependencyMetadata> {
    let root = super::task_root(base, id);
    let (metadata, harnesses) =
        validate_task_metadata(read_json(super::task_metadata_path(&root))?)?;
    if metadata.id != id {
        bail!("dependency task id does not match '{id}'");
    }
    metadata.validate_execution_identities()?;
    Ok(TaskDependencyMetadata {
        unsupported_harness: harnesses
            .0
            .or_else(|| crate::launch_manifest::unsupported_manifest_harness(&root)),
        target: metadata.target,
        status: metadata.status,
        depends_on: metadata.depends_on,
        parent_subtask: metadata.parent_subtask,
        git_commit: metadata.git_commit,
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
            if let Err(error) = metadata.validate_execution_identities() {
                tracing::warn!("skipping {label} {path}: {error:#}");
                return None;
            }
            Some(metadata)
        }
        Err(error) if error.is::<UnsupportedHarness>() => None,
        Err(error) => {
            quarantine_corrupt_json(path, label, &error);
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

pub fn validate_json(value: &Value, schema: &Value) -> Result<()> {
    let validator = jsonschema::validator_for(schema)?;
    if validator.is_valid(value) {
        return Ok(());
    }

    let errors = validator
        .iter_errors(value)
        .map(|error| format!("{} at {}", error, error.instance_path))
        .collect::<Vec<_>>()
        .join("; ");
    bail!("{errors}");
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
