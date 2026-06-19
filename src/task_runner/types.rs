use std::sync::Arc;

use camino::Utf8PathBuf;
use serde::Serialize;
use tokio::sync::{Mutex as TokioMutex, mpsc, watch};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::artifacts::{ArtifactStore, TaskMetadata, TaskStatus, TranscriptEvent};
use crate::harness_adapters::{HarnessLiveAnswer, HarnessStreamEvent, HarnessTerminalSize};
use crate::task_options::TaskOptions;
use crate::workflows::types::WorkflowInput;

#[derive(Debug, Clone, Serialize)]
pub struct TaskOutcome {
    #[serde(rename = "task_id")]
    pub task_id: Uuid,
    pub status: TaskStatus,
    #[serde(rename = "task_dir")]
    pub task_dir: Utf8PathBuf,
}

#[derive(Debug, Clone)]
pub struct SubtaskSpec {
    pub title: String,
    pub workflow_id: String,
    pub input: WorkflowInput,
    pub jobs: usize,
    pub options: TaskOptions,
}

impl SubtaskSpec {
    pub fn new(
        title: impl Into<String>,
        workflow_id: impl Into<String>,
        input: WorkflowInput,
    ) -> Self {
        Self {
            title: title.into(),
            workflow_id: workflow_id.into(),
            input,
            jobs: 1,
            options: TaskOptions::default(),
        }
    }

    pub fn with_options(mut self, options: TaskOptions) -> Self {
        self.options = options;
        self
    }
}

#[derive(Debug, Clone)]
pub struct PreparedSubtaskGroup {
    pub parent: TaskOutcome,
    pub children: Vec<TaskOutcome>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SubtaskGroupExecutionMode {
    Serial,
    Parallel,
}

impl TaskOutcome {
    pub(crate) fn from_store(store: &ArtifactStore, metadata: &TaskMetadata) -> Self {
        Self {
            task_id: metadata.id,
            status: metadata.status,
            task_dir: store.root().to_path_buf(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TaskEvent {
    Started {
        task_id: Uuid,
        task_dir: Utf8PathBuf,
    },
    StepStarted {
        task_id: Uuid,
        step_id: String,
        worktree: Option<Utf8PathBuf>,
        transcript_events: Vec<TranscriptEvent>,
        transcript_had_omissions: bool,
    },
    Harness(HarnessStreamEvent),
}

#[derive(Debug, Clone, Default)]
pub struct TaskControl {
    pub cancellation_token: CancellationToken,
    pub event_sender: Option<mpsc::UnboundedSender<TaskEvent>>,
    pub terminal_size: HarnessTerminalSize,
    pub terminal_resize_receiver: Option<watch::Receiver<HarnessTerminalSize>>,
    pub live_answer_receiver: Option<Arc<TokioMutex<mpsc::UnboundedReceiver<HarnessLiveAnswer>>>>,
}
