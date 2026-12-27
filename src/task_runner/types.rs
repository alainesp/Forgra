use std::sync::Arc;

use camino::Utf8PathBuf;
use serde::Serialize;
use tokio::sync::{Mutex as TokioMutex, mpsc};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::artifacts::{ArtifactStore, TaskMetadata, TaskStatus};
use crate::harness_adapters::{HarnessLiveAnswer, HarnessStreamEvent};
#[cfg(test)]
use crate::task_options::TaskOptions;
#[cfg(test)]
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
#[cfg(test)]
pub struct SubtaskSpec {
    pub title: String,
    pub workflow_id: String,
    pub input: WorkflowInput,
    pub jobs: usize,
    pub options: TaskOptions,
}

#[cfg(test)]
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
#[cfg(test)]
pub struct PreparedSubtaskGroup {
    pub parent: TaskOutcome,
    pub children: Vec<TaskOutcome>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg(test)]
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
    TranscriptAdvanced {
        step_id: String,
        boundary: u64,
    },
    StepStarted {
        task_id: Uuid,
        step_id: String,
        worktree: Option<Utf8PathBuf>,
        transcript_path: Option<Utf8PathBuf>,
        transcript_boundary: u64,
    },
    StepFinished {
        task_id: Uuid,
        step_id: String,
        harness: Option<crate::workflows::types::HarnessKind>,
    },
    Harness(HarnessStreamEvent),
}

#[derive(Debug, Clone, Default)]
pub struct TaskControl {
    pub(crate) steering: Option<crate::workflow_steering::Publisher>,
    pub(crate) live_automation: Option<tokio::sync::watch::Receiver<super::WorkspaceAutomation>>,
    pub(crate) tui_owned: bool,
    pub(crate) live_acp_usage: Option<crate::acp::live_usage::LiveUsageStore>,
    pub cancellation_token: CancellationToken,
    pub event_sender: Option<mpsc::UnboundedSender<TaskEvent>>,
    pub live_answer_receiver: Option<Arc<TokioMutex<mpsc::UnboundedReceiver<HarnessLiveAnswer>>>>,
}
