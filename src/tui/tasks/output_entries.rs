use std::collections::BTreeSet;
#[cfg(not(test))]
use std::fs;
use std::time::SystemTime;

use camino::{Utf8Path, Utf8PathBuf};
use uuid::Uuid;

use crate::artifacts::{
    StepExecutionRecord, StepStatus, TaskMetadata, TranscriptRequest, rework_number,
};
use crate::path_containment::ContainmentRoots;
use crate::tui::config::IconMode;
use crate::tui::explorer::tree_expansion_marker;
#[cfg(test)]
use crate::tui::guarded_fs as fs;
use crate::tui::model_execution;
use crate::tui::projections::record_projection_load;
use crate::tui::shared::sanitize_plain_text;
use crate::tui::state::{RecentTask, TaskKey};
use crate::tui::step_display_name;
use crate::tui::tabs::{TaskOutputFocus, TaskOutputSelectionKey};

pub(in crate::tui) const CANONICAL_VISIBLE_FILES: &[&str] = &[
    "prompt.md",
    "transcript.md",
    "replan.md",
    "plan.md",
    "output.md",
    "output.json",
    "patch.patch",
];

#[derive(Debug, Clone)]
pub(in crate::tui) enum TaskOutputEntry {
    History,
    Folder {
        key: String,
        label: String,
        expanded: bool,
    },
    File {
        step_id: String,
        label: String,
        path: String,
    },
    LiveTranscript {
        step_id: String,
        path: Option<String>,
    },
}

impl TaskOutputEntry {
    pub(in crate::tui::tasks) fn label(&self, icon_mode: IconMode) -> String {
        match self {
            Self::History => "Execution history".into(),
            Self::Folder {
                label, expanded, ..
            } => {
                let marker = tree_expansion_marker(true, *expanded, icon_mode);
                format!("{marker}{}", sanitize_plain_text(label))
            }
            Self::File { label, .. } => format!("  {}", sanitize_plain_text(label)),
            Self::LiveTranscript { .. } => "  transcript.md".to_owned(),
        }
    }

    pub(in crate::tui::tasks) fn title(&self) -> String {
        match self {
            Self::History => "Execution history".into(),
            Self::Folder { label, .. } => sanitize_plain_text(label),
            Self::File { step_id, label, .. } => format!(
                "{}/{}",
                sanitize_plain_text(&rework_number(step_id).map_or_else(
                    || step_display_name(step_id).to_owned(),
                    |n| format!("Rework #{n}")
                )),
                sanitize_plain_text(label)
            ),
            Self::LiveTranscript { .. } => "Transcript".to_owned(),
        }
    }

    pub(in crate::tui) fn selection_key(&self) -> TaskOutputSelectionKey {
        match self {
            Self::History => TaskOutputSelectionKey::Folder {
                key: "history".into(),
            },
            Self::Folder { key, .. } => TaskOutputSelectionKey::Folder { key: key.clone() },
            Self::File { path, .. } => TaskOutputSelectionKey::File { path: path.clone() },
            Self::LiveTranscript {
                path: Some(path), ..
            } => TaskOutputSelectionKey::File { path: path.clone() },
            Self::LiveTranscript { step_id, .. } => TaskOutputSelectionKey::LiveTranscript {
                step_id: step_id.clone(),
            },
        }
    }

    pub(in crate::tui::tasks) fn is_folder(&self) -> bool {
        matches!(self, Self::Folder { .. })
    }

    pub(in crate::tui::tasks) fn preview_path(
        &self,
        run: &RecentTask,
        active_task_key: Option<TaskKey>,
    ) -> Option<Utf8PathBuf> {
        match self {
            Self::File { path, .. } => Some(run.task_dir.join(path)),
            Self::LiveTranscript {
                path: Some(path), ..
            } if active_task_key.is_none() => Some(run.task_dir.join(path)),
            _ => None,
        }
    }

    pub(in crate::tui::tasks) fn folder_key(&self) -> Option<&str> {
        match self {
            Self::Folder { key, .. } => Some(key),
            Self::History | Self::File { .. } | Self::LiveTranscript { .. } => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui) enum FileSignature {
    Session(u64),
    Metadata {
        len: u64,
        modified: Option<SystemTime>,
    },
    Unavailable(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui::tasks) struct TaskOutputStepFileSignature {
    execution_dir: String,
    prompt: FileSignature,
    transcript: FileSignature,
    stdout: FileSignature,
    stderr: FileSignature,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui) struct TaskOutputEntriesCacheKey {
    task_id: Uuid,
    task_dir: Utf8PathBuf,
    metadata_hash: u64,
    expanded_steps: BTreeSet<String>,
    generation: Option<u64>,
    step_files: Vec<TaskOutputStepFileSignature>,
}

#[derive(Debug, Clone)]
pub(in crate::tui) struct TaskOutputEntriesCache {
    pub(in crate::tui::tasks) key: TaskOutputEntriesCacheKey,
    pub(in crate::tui::tasks) entries: Vec<TaskOutputEntry>,
}

pub(in crate::tui::tasks) fn live_task_output_entries() -> Vec<TaskOutputEntry> {
    vec![
        TaskOutputEntry::Folder {
            key: "task".to_owned(),
            label: "task".to_owned(),
            expanded: true,
        },
        TaskOutputEntry::LiveTranscript {
            step_id: "task".to_owned(),
            path: None,
        },
    ]
}

impl TaskOutputEntriesCacheKey {
    pub(super) fn projected(
        run: &RecentTask,
        expanded_steps: &BTreeSet<String>,
        generation: u64,
    ) -> Self {
        Self {
            task_id: run.metadata.id,
            task_dir: run.task_dir.clone(),
            metadata_hash: metadata_hash(&run.metadata),
            expanded_steps: expanded_steps.clone(),
            generation: Some(generation),
            step_files: Vec::new(),
        }
    }
    pub(super) fn same_task(&self, other: &Self) -> bool {
        self.task_id == other.task_id && self.task_dir == other.task_dir
    }
}

pub(in crate::tui::tasks) fn task_output_entries_cache_key(
    run: &RecentTask,
    expanded_steps: &BTreeSet<String>,
) -> TaskOutputEntriesCacheKey {
    let step_files = run
        .metadata
        .step_executions
        .iter()
        .map(|execution| {
            let dir = run.task_dir.join(&execution.execution_dir);
            TaskOutputStepFileSignature {
                execution_dir: execution.execution_dir.clone(),
                prompt: file_signature(&dir.join("prompt.md")),
                transcript: file_signature(&dir.join("transcript.md")),
                stdout: file_signature(&dir.join("stdout.log")),
                stderr: file_signature(&dir.join("stderr.log")),
            }
        })
        .collect();
    TaskOutputEntriesCacheKey {
        task_id: run.metadata.id,
        task_dir: run.task_dir.clone(),
        metadata_hash: metadata_hash(&run.metadata),
        expanded_steps: expanded_steps.clone(),
        generation: None,
        step_files,
    }
}

fn metadata_hash(metadata: &TaskMetadata) -> u64 {
    use std::hash::Hasher;

    use super::Hash;

    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    metadata.id.hash(&mut hasher);
    metadata.updated_at.unix_timestamp_nanos().hash(&mut hasher);
    metadata.created_at.unix_timestamp_nanos().hash(&mut hasher);
    metadata.status.hash(&mut hasher);
    metadata.workflow_id.hash(&mut hasher);
    metadata.title.hash(&mut hasher);
    metadata.prompt.hash(&mut hasher);
    metadata.depends_on.hash(&mut hasher);
    metadata.labels.hash(&mut hasher);
    metadata.favorite.hash(&mut hasher);
    metadata.steps.len().hash(&mut hasher);
    for step in &metadata.steps {
        step.id.hash(&mut hasher);
        step.status.hash(&mut hasher);
        step.attempts.hash(&mut hasher);
        step.artifact.hash(&mut hasher);
        step.patch.hash(&mut hasher);
        step.pending_question.hash(&mut hasher);
        step.error.hash(&mut hasher);
        step.started_at
            .map(|time| time.unix_timestamp_nanos())
            .hash(&mut hasher);
        step.completed_at
            .map(|time| time.unix_timestamp_nanos())
            .hash(&mut hasher);
    }
    metadata.step_executions.len().hash(&mut hasher);
    for execution in &metadata.step_executions {
        execution.sequence.hash(&mut hasher);
        execution.step_id.hash(&mut hasher);
        execution.attempt.hash(&mut hasher);
        execution.execution_dir.hash(&mut hasher);
        execution.transcripts.len().hash(&mut hasher);
        for transcript in &execution.transcripts {
            transcript.request.filename().hash(&mut hasher);
            transcript.status.hash(&mut hasher);
        }
    }
    hasher.finish()
}

pub(in crate::tui::tasks) fn file_signature(path: &Utf8Path) -> FileSignature {
    match fs::metadata(path) {
        Ok(metadata) => FileSignature::Metadata {
            len: metadata.len(),
            modified: metadata.modified().ok(),
        },
        Err(error) => FileSignature::Unavailable(error.kind().to_string()),
    }
}

pub(in crate::tui) fn task_output_entries(
    run: &RecentTask,
    expanded_steps: &BTreeSet<String>,
) -> Vec<TaskOutputEntry> {
    record_projection_load();
    let mut entries = Vec::new();
    let meta = &run.metadata;
    if model_execution::attempts(meta).next().is_some() {
        entries.push(TaskOutputEntry::History);
    }
    for execution in &run.metadata.step_executions {
        let files = execution_visible_files(run, execution);
        let live = execution_is_running_or_waiting(run, execution);
        if files.is_empty() {
            continue;
        }
        let key = execution_folder_key(execution.sequence);
        let expanded = expanded_steps.contains(&key);
        entries.push(TaskOutputEntry::Folder {
            key,
            label: if rework_number(&execution.step_id).is_some() {
                format!("{:02}-rework", execution.sequence)
            } else {
                execution.execution_dir.clone()
            },
            expanded,
        });
        if !expanded {
            continue;
        }
        let live_transcript = || TaskOutputEntry::LiveTranscript {
            step_id: execution.step_id.clone(),
            path: Some(format!("{}/transcript.md", execution.execution_dir)),
        };
        let mut live_transcript_added = false;
        for (label, path) in files {
            if live && label == "transcript.md" {
                if !live_transcript_added {
                    entries.push(live_transcript());
                    live_transcript_added = true;
                }
                continue;
            }
            let insert_live_after_prompt = live && !live_transcript_added && label == "prompt.md";
            entries.push(TaskOutputEntry::File {
                step_id: execution.step_id.clone(),
                label,
                path,
            });
            if insert_live_after_prompt {
                entries.push(live_transcript());
                live_transcript_added = true;
            }
        }
        if live && !live_transcript_added {
            entries.push(live_transcript());
        }
    }
    let mut reports = Vec::new();
    if let Ok(files) = fs::read_dir(&run.task_dir) {
        for file in files.flatten() {
            let name = file.file_name().to_string_lossy().into_owned();
            if name
                .strip_prefix("fix-")
                .and_then(|s| s.strip_suffix(".md"))
                .is_some_and(|id| Uuid::parse_str(id).is_ok())
                && file.file_type().is_ok_and(|kind| kind.is_file())
            {
                reports.push(name);
            }
        }
    }
    reports.sort();
    entries.extend(reports.into_iter().map(|path| TaskOutputEntry::File {
        step_id: "fix".into(),
        label: path.clone(),
        path,
    }));
    entries
}

fn execution_visible_files(
    run: &RecentTask,
    execution: &StepExecutionRecord,
) -> Vec<(String, String)> {
    let dir = run.task_dir.join(&execution.execution_dir);
    if !dir.is_dir() {
        return Vec::new();
    }
    let mut files = Vec::new();
    let mut seen = BTreeSet::new();
    for file_name in CANONICAL_VISIBLE_FILES {
        let path = dir.join(file_name);
        #[cfg(test)]
        crate::tui::guarded_fs::check();
        if path.is_file() {
            let relative = format!("{}/{}", execution.execution_dir, file_name);
            seen.insert(relative.clone());
            files.push(((*file_name).to_owned(), relative));
        }
    }
    let Ok(containment) =
        ContainmentRoots::from_existing_dirs([(run.task_dir.as_path(), "task directory")])
    else {
        return files;
    };
    let mut auxiliary = Vec::new();
    for record in &execution.transcripts {
        let (order, mut label) = match record.request {
            TranscriptRequest::Explain { number, .. } => (0u8, format!("Explain {number:02}")),
            TranscriptRequest::Classification { .. } => (1u8, record.request.filename()),
            TranscriptRequest::Labeling { .. } => (2u8, record.request.filename()),
            TranscriptRequest::UiPreview { .. } => (3u8, "UI Preview".to_owned()),
        };
        if let Some(notice) = record.status.notice() {
            label.push_str(&format!(" ({notice})"));
        }
        let relative = format!("{}/{}", execution.execution_dir, record.request.filename());
        if containment
            .resolve_existing_relative_file(&run.task_dir, Utf8Path::new(&relative), "transcript")
            .is_ok()
            && seen.insert(relative.clone())
        {
            auxiliary.push((order, label, relative));
        }
    }
    auxiliary.sort_by_key(|(order, _, _)| *order);
    let index = files
        .iter()
        .take_while(|(name, _)| matches!(name.as_str(), "prompt.md" | "transcript.md"))
        .count();
    files.splice(
        index..index,
        auxiliary
            .into_iter()
            .map(|(_, label, relative)| (label, relative)),
    );
    for relative in &execution.artifact_paths {
        let normalized = relative.replace('\\', "/");
        let Some(file_name) = normalized.rsplit('/').next() else {
            continue;
        };
        if is_hidden_execution_file(file_name)
            || !normalized.starts_with(&format!("{}/", execution.execution_dir))
            || !seen.insert(normalized.clone())
        {
            continue;
        }
        if containment
            .resolve_existing_relative_file(
                &run.task_dir,
                Utf8Path::new(&normalized),
                "execution artifact",
            )
            .is_err()
        {
            continue;
        }
        files.push((file_name.to_owned(), normalized));
    }
    files
}

pub(in crate::tui) fn is_hidden_execution_file(file_name: &str) -> bool {
    matches!(
        file_name,
        "stdout.log" | "stderr.log" | "harness-invocations.json"
    ) || file_name.starts_with("question-")
        || file_name.starts_with("answer-")
        || file_name.starts_with("revision-")
        || file_name.starts_with("rework-")
        || file_name.starts_with("check-rework-")
        || file_name.starts_with("test-rework-")
        || file_name.starts_with("retry-")
        || file_name.starts_with("retry-feedback-")
}

fn execution_is_running_or_waiting(run: &RecentTask, execution: &StepExecutionRecord) -> bool {
    run.metadata.step(&execution.step_id).is_some_and(|step| {
        execution.attempt == step.attempts
            && matches!(
                step.status,
                StepStatus::Running | StepStatus::WaitingForUser
            )
    })
}

pub(in crate::tui::tasks) fn task_output_entries_have_selectable_file(
    entries: &[TaskOutputEntry],
) -> bool {
    entries.iter().any(|entry| {
        matches!(
            entry,
            TaskOutputEntry::File { .. } | TaskOutputEntry::LiveTranscript { .. }
        )
    })
}

pub(in crate::tui::tasks) fn selected_output_for_key(
    entries: &[TaskOutputEntry],
    key: &TaskOutputSelectionKey,
) -> Option<usize> {
    entries
        .iter()
        .position(|entry| entry.selection_key() == *key || matches!((entry,key),
            (TaskOutputEntry::LiveTranscript {step_id,..}, TaskOutputSelectionKey::LiveTranscript {step_id: saved}) if step_id == saved))
}

pub(in crate::tui::tasks) fn default_task_output_step_id(run: &RecentTask) -> Option<String> {
    run.metadata
        .step_executions
        .iter()
        .rev()
        .find(|execution| !execution_visible_files(run, execution).is_empty())
        .map(|execution| execution_folder_key(execution.sequence))
}

pub(in crate::tui::tasks) fn default_active_task_output_step_id(
    run: &RecentTask,
) -> Option<String> {
    run.metadata
        .step_executions
        .iter()
        .rev()
        .find(|execution| execution_is_running_or_waiting(run, execution))
        .map(|execution| execution_folder_key(execution.sequence))
        .or_else(|| default_task_output_step_id(run))
}

pub(in crate::tui) fn default_task_output_selection_from_entries(
    run: &RecentTask,
    entries: &[TaskOutputEntry],
) -> usize {
    entries
        .iter()
        .position(|entry| {
            matches!(
                entry,
                TaskOutputEntry::LiveTranscript { step_id, .. }
                    if step_id_is_running_or_waiting(run, step_id)
            ) || matches!(
                entry,
                TaskOutputEntry::File { step_id, label, .. }
                    if label == "transcript.md" && step_id_is_running_or_waiting(run, step_id)
            )
        })
        .or_else(|| {
            entries
                .iter()
                .rposition(|entry| matches!(entry, TaskOutputEntry::File { label, .. } if is_primary_output_label(label)))
        })
        .or_else(|| {
            entries.iter().rposition(|entry| {
                matches!(entry, TaskOutputEntry::File { label, .. } if label == "transcript.md")
            })
        })
        .or_else(|| {
            entries.iter().rposition(|entry| {
                matches!(
                    entry,
                    TaskOutputEntry::File { .. } | TaskOutputEntry::LiveTranscript { .. }
                )
            })
        })
        .unwrap_or(0)
}

fn step_id_is_running_or_waiting(run: &RecentTask, step_id: &str) -> bool {
    run.metadata.step(step_id).is_some_and(|step| {
        matches!(
            step.status,
            StepStatus::Running | StepStatus::WaitingForUser
        )
    })
}

pub(in crate::tui::tasks) fn is_primary_output_label(label: &str) -> bool {
    matches!(label, "output.md" | "output.json" | "plan.md" | "replan.md")
}

pub(in crate::tui::tasks) fn execution_folder_key(sequence: u32) -> String {
    format!("exec:{sequence}")
}

pub(in crate::tui::tasks) fn latest_execution_transcript_path(
    run: &RecentTask,
) -> Option<Utf8PathBuf> {
    run.metadata
        .step_executions
        .iter()
        .rev()
        .map(|execution| {
            run.task_dir
                .join(&execution.execution_dir)
                .join("transcript.md")
        })
        .find(|path| path.is_file())
}

pub(in crate::tui::tasks) fn cycle_task_output_focus(
    values: &[TaskOutputFocus],
    current: TaskOutputFocus,
    delta: isize,
) -> TaskOutputFocus {
    let Some(index) = values.iter().position(|value| *value == current) else {
        return values.first().copied().unwrap_or(TaskOutputFocus::Content);
    };
    if delta >= 0 {
        values[(index + 1) % values.len()]
    } else {
        values[(index + values.len() - 1) % values.len()]
    }
}

#[cfg(test)]
mod tests {
    use super::{IconMode, TaskOutputEntry};

    #[test]
    fn history_attempt_tree_entry_has_no_marker_or_folder_key() {
        for icons in [IconMode::Ascii, IconMode::Unicode] {
            let entry = TaskOutputEntry::History;
            assert_eq!(entry.label(icons), "Execution history");
            assert!(!entry.is_folder());
            assert_eq!(entry.folder_key(), None);
        }
    }
}
