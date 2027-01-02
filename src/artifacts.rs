use std::fs;
use std::path::PathBuf;

use anyhow::{Context, Result, anyhow, bail};
use camino::{Utf8Path, Utf8PathBuf};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::github::GitHubTaskSource;
use crate::prompt_catalog::PromptSnapshot;
use crate::task_options::TaskOptions;
use crate::workflows::types::{
    HarnessImageAttachment, HarnessKind, HarnessRole, Step, StepArtifactFormat, StepKind, StepMode,
    WorkflowGraph, WorkflowInput,
};

mod difficulty;
pub use difficulty::*;
mod labeling;
pub use labeling::PlanLabeling;
pub(crate) use labeling::match_configured_labels;
mod fix_publication;
mod json;
mod metadata;
mod paths;
mod persistence;
mod records;
mod rework;
mod store;
mod transcript;

pub(crate) use self::json::{
    UnsupportedRecord, pre_removal_opencode_harness_id, quarantine_corrupt_json,
    read_execution_task_metadata_or_quarantine, read_json_or_quarantine,
    read_task_dependency_metadata, read_task_for_scan, validate_claude_marker,
    validate_claude_references, write_json_noclobber,
};
pub use self::json::{insert_patch_output_fields, read_json, validate_json, write_json};
pub use self::metadata::*;
pub use self::paths::{
    EXPLAIN_VISUALS_DIR, FINAL_PATCH_SELECTOR, FORGRA_DIR, PLAN_VISUALS_DIR, UI_PREVIEWS_DIR,
    current_utf8_dir, explain_visual_dir, explain_visuals_root, forgra_root,
    normalize_existing_dir, plan_visual_dir, plan_visuals_root, task_metadata_path, task_root,
    tasks_root, tmp_root, ui_preview_dir, ui_previews_root, utf8_path_buf, worktree_pool_root,
    worktree_root, worktrees_root,
};
use self::paths::{relative_to_task, task_attachments_dir, task_execution_path, task_history_dir};
pub(crate) use self::paths::{task_execution_file_path, task_final_patch_path};
use self::persistence::ensure_parent_dir;
#[cfg(test)]
pub(crate) use self::persistence::set_before_persist_fault_hook;
pub(crate) use self::persistence::{
    copy_file_atomic, remove_file_if_exists, write_atomic_bytes, write_atomic_bytes_noclobber,
    write_atomic_text, write_atomic_text_noclobber,
};
pub(crate) use self::records::GitConflictResolutionContinuation;
use self::records::NumberedJsonRecord;
pub(crate) const GIT_CONFLICT_CONTINUATION_FILE: &str = "conflict_resolution_continuation.json";
pub use self::records::{
    FailureRetry, PlanRevision, ReviewRework, StepRetryFeedback, StepUserAnswer,
    StepUserAnswerKind, TaskHistoryEvent, TestRework,
};
pub(crate) use self::rework::reset_rework_descendants;
pub(crate) use self::store::{ActiveTranscriptAppender, TaskExecutionLock};
pub use self::store::{ArtifactStore, ExecutionArtifactStore};
#[cfg(test)]
pub(crate) use self::transcript::TRANSCRIPT_CONTEXT_COMPACTION_BODY;
pub(crate) use self::transcript::{
    TRANSCRIPT_CONTEXT_COMPACTION_METHOD, TRANSCRIPT_CONTEXT_COMPACTION_NAME,
    TRANSCRIPT_HARNESS_ANSWER_METHOD, TRANSCRIPT_HARNESS_ANSWER_NAME, TRANSCRIPT_V3_MARKER_PREFIX,
    TranscriptStreamCapture, TranscriptStreamKind, decode_transcript_events_lossy,
    first_semantic_marker, for_each_visible_transcript_segment, scan_transcript_headers,
    transcript_probe_body_range, transcript_source_has_semantic_markers,
    transcript_stderr_for_harness_response, transcript_stdout_for_harness_response,
    validate_transcript_file,
};
pub use self::transcript::{
    TranscriptEvent, TranscriptEventKind, TranscriptEventMetadata, decode_transcript_events,
    encode_transcript_event,
};
#[cfg(test)]
pub(crate) use self::transcript::{visible_transcript_stream_text, visible_transcript_text};
