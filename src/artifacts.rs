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

mod json;
mod metadata;
mod paths;
mod persistence;
mod records;
mod rework;
mod store;
mod transcript;

pub(crate) use self::json::{
    SavedHarnessValidation, UnsupportedHarness, quarantine_corrupt_json,
    read_execution_task_metadata_or_quarantine, read_json_or_quarantine,
    read_task_dependency_metadata, write_json_noclobber,
};
pub use self::json::{insert_patch_output_fields, read_json, validate_json, write_json};
pub use self::metadata::*;
pub use self::paths::{
    FINAL_PATCH_SELECTOR, FORGRA_DIR, current_utf8_dir, forgra_root, normalize_existing_dir,
    task_metadata_path, task_root, tasks_root, utf8_path_buf, worktree_pool_root, worktree_root,
    worktrees_root,
};
use self::paths::{relative_to_task, task_attachments_dir, task_execution_path, task_history_dir};
pub(crate) use self::paths::{task_execution_file_path, task_final_patch_path};
use self::persistence::ensure_parent_dir;
#[cfg(test)]
pub(crate) use self::persistence::set_before_persist_fault_hook;
pub(crate) use self::persistence::{copy_file_atomic, remove_file_if_exists, write_atomic_text};
use self::records::NumberedJsonRecord;
pub use self::records::{
    FailureRetry, PlanRevision, ReviewRework, ReworkDestination, StepRetryFeedback, StepUserAnswer,
    StepUserAnswerKind, TaskHistoryEvent, TestRework,
};
pub(crate) use self::rework::reset_rework_descendants;
pub(crate) use self::store::TaskExecutionLock;
pub use self::store::{ArtifactStore, ExecutionArtifactStore};
pub(crate) use self::transcript::{
    DecodedTranscriptEventBlock, TRANSCRIPT_CONTEXT_COMPACTION_BODY,
    TRANSCRIPT_CONTEXT_COMPACTION_METHOD, TRANSCRIPT_CONTEXT_COMPACTION_NAME,
    TRANSCRIPT_END_MARKER, TRANSCRIPT_HARNESS_ANSWER_METHOD, TRANSCRIPT_HARNESS_ANSWER_NAME,
    TRANSCRIPT_V3_MARKER_PREFIX, TranscriptStreamCapture, TranscriptStreamKind,
    decode_transcript_event_blocks, decode_transcript_events_lossy,
    encode_transcript_event_for_format, first_semantic_marker, for_each_visible_transcript_segment,
    transcript_probe_body_range, transcript_source_has_markers,
    transcript_source_has_semantic_markers, transcript_stderr_for_harness_response,
    transcript_stdout_for_harness_response,
};
#[cfg(test)]
pub(crate) use self::transcript::{
    TRANSCRIPT_STDERR_MARKER, TRANSCRIPT_STDOUT_MARKER, TRANSCRIPT_V2_MARKER_PREFIX,
};
pub use self::transcript::{
    TranscriptBodyEncoding, TranscriptEvent, TranscriptEventKind, TranscriptEventMetadata,
    decode_transcript_events, encode_transcript_event,
};
#[cfg(test)]
pub(crate) use self::transcript::{visible_transcript_stream_text, visible_transcript_text};
