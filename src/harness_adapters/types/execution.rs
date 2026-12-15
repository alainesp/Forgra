use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::artifacts::TranscriptEvent;
use crate::codex_process_pool::CodexProcessOwner;
use crate::project_environment::ProjectCommandEnvironment;
use crate::prompt_catalog::PromptSnapshot;
use crate::workflows::types::UserQuestionOption;
use camino::Utf8PathBuf;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::{mpsc, watch};
use tokio_util::sync::CancellationToken;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HarnessTerminalSize {
    pub rows: u16,
    pub cols: u16,
}

impl Default for HarnessTerminalSize {
    fn default() -> Self {
        Self {
            rows: 24,
            cols: 100,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EtaUpdate {
    ThresholdReached,
    Countdown(Instant),
    Clear,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HarnessStreamEvent {
    Eta {
        step_id: String,
        update: EtaUpdate,
    },
    /// A live retry wait. None clears the wait without recording transcript output.
    RateLimit {
        step_id: String,
        started_at: Option<Instant>,
    },
    SemanticTranscript {
        step_id: String,
        event: TranscriptEvent,
    },
    Stdout {
        step_id: String,
        chunk: String,
    },
    Stderr {
        step_id: String,
        chunk: String,
    },
    UserQuestion {
        step_id: String,
        batch: super::HarnessQuestionBatch,
    },
    Usage {
        step_id: String,
        usage: crate::artifacts::StepUsageMetrics,
        request_usage: Vec<crate::artifacts::RequestUsageRecord>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HarnessQuestionKind {
    Clarification,
    CodexUpdate,
    CodexAppServerUserInput,
    CodexAppServerApproval,
    // Interrupted sessions from the legacy PTY adapter can still have this question.
    AntigravityWorkspaceTrust,
    AcpPermission,
    AcpForm,
    AcpQuestion { other_index: usize },
}

impl HarnessQuestionKind {
    pub fn is_acp(self) -> bool {
        matches!(
            self,
            Self::AcpPermission | Self::AcpForm | Self::AcpQuestion { .. }
        )
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct HarnessLiveAnswer {
    pub selected_index: usize,
    pub answer: Value,
    pub notes: Option<String>,
}

pub type HarnessLiveAnswerReceiver = Arc<Mutex<std::sync::mpsc::Receiver<HarnessLiveAnswer>>>;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HarnessUserQuestion {
    pub question: String,
    pub options: Vec<UserQuestionOption>,
    pub kind: HarnessQuestionKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HarnessIdleRecoveryPolicy {
    pub idle_timeout: Duration,
    pub max_recoveries: u32,
}

impl HarnessIdleRecoveryPolicy {
    pub fn enabled(self) -> bool {
        !self.idle_timeout.is_zero() && self.max_recoveries > 0
    }
}

impl Default for HarnessIdleRecoveryPolicy {
    fn default() -> Self {
        Self {
            idle_timeout: Duration::from_secs(10 * 60),
            max_recoveries: 1,
        }
    }
}

#[derive(Debug, Clone)]
pub struct HarnessExecutionControl {
    pub cancellation_token: CancellationToken,
    pub attempt: u32,
    pub live_answer_receiver: Option<HarnessLiveAnswerReceiver>,
}

impl HarnessExecutionControl {
    pub fn new(cancellation_token: CancellationToken, attempt: u32) -> Self {
        Self {
            cancellation_token,
            attempt,
            live_answer_receiver: None,
        }
    }

    pub fn with_live_answers(
        cancellation_token: CancellationToken,
        attempt: u32,
        live_answer_receiver: HarnessLiveAnswerReceiver,
    ) -> Self {
        Self {
            cancellation_token,
            attempt,
            live_answer_receiver: Some(live_answer_receiver),
        }
    }

    pub fn live_answer_receiver(
        receiver: std::sync::mpsc::Receiver<HarnessLiveAnswer>,
    ) -> HarnessLiveAnswerReceiver {
        Arc::new(Mutex::new(receiver))
    }
}

impl Default for HarnessExecutionControl {
    fn default() -> Self {
        Self {
            cancellation_token: CancellationToken::new(),
            attempt: 0,
            live_answer_receiver: None,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct HarnessExecutionOutput {
    pub event_sender: Option<mpsc::UnboundedSender<HarnessStreamEvent>>,
    pub(crate) live_acp_usage: Option<crate::acp::live_usage::LiveUsageHandle>,
    pub(crate) usage_persisted: Option<watch::Receiver<()>>,
    pub stdout_log_path: Option<Utf8PathBuf>,
    pub stderr_log_path: Option<Utf8PathBuf>,
    pub transcript_log_path: Option<Utf8PathBuf>,
}

impl HarnessExecutionOutput {
    pub fn new(
        event_sender: Option<mpsc::UnboundedSender<HarnessStreamEvent>>,
        stdout_log_path: Option<Utf8PathBuf>,
        stderr_log_path: Option<Utf8PathBuf>,
        transcript_log_path: Option<Utf8PathBuf>,
    ) -> Self {
        Self {
            event_sender,
            live_acp_usage: None,
            usage_persisted: None,
            stdout_log_path,
            stderr_log_path,
            transcript_log_path,
        }
    }

    pub fn logs(
        stdout_log_path: Utf8PathBuf,
        stderr_log_path: Utf8PathBuf,
        transcript_log_path: Utf8PathBuf,
    ) -> Self {
        Self::new(
            None,
            Some(stdout_log_path),
            Some(stderr_log_path),
            Some(transcript_log_path),
        )
    }
}

#[derive(Debug, Clone, Default)]
pub struct HarnessExecutionWorkspace {
    /// Only checklist reviews retain their original provider session.
    pub review_session_file: Option<Utf8PathBuf>,
    pub continuation: Option<SessionContinuation>,
    pub(crate) prepared: Option<PreparedSession>,
    pub acp_recovery: Option<crate::harness_adapters::AcpRecovery>,
    pub codex_process_owner: Option<Arc<CodexProcessOwner>>,
    pub workspace_writable_root: Option<Utf8PathBuf>,
    pub project_environment: ProjectCommandEnvironment,
    pub prompt_snapshot: Option<Box<PromptSnapshot>>,
}

impl HarnessExecutionWorkspace {
    pub fn new(
        codex_process_owner: Option<Arc<CodexProcessOwner>>,
        workspace_writable_root: Option<Utf8PathBuf>,
        project_environment: ProjectCommandEnvironment,
    ) -> Self {
        Self {
            review_session_file: None,
            continuation: None,
            prepared: None,
            acp_recovery: None,
            codex_process_owner,
            workspace_writable_root,
            project_environment,
            prompt_snapshot: None,
        }
    }

    pub fn with_acp_recovery(
        mut self,
        recovery: Option<crate::harness_adapters::AcpRecovery>,
    ) -> Self {
        self.acp_recovery = recovery;
        self
    }

    pub fn with_prompt_snapshot(mut self, prompt_snapshot: Option<Box<PromptSnapshot>>) -> Self {
        self.prompt_snapshot = prompt_snapshot;
        self
    }
}

#[derive(Debug, Clone, Default)]
pub struct HarnessIdleRecoveryNotes {
    notes: Arc<Mutex<Vec<String>>>,
}

impl HarnessIdleRecoveryNotes {
    pub fn record(&self, note: impl Into<String>) {
        self.notes
            .lock()
            .expect("idle recovery notes lock")
            .push(note.into());
    }

    pub fn snapshot(&self) -> Vec<String> {
        self.notes.lock().expect("idle recovery notes lock").clone()
    }
}

#[derive(Debug, Clone)]
pub struct HarnessExecutionIdleRecovery {
    pub policy: HarnessIdleRecoveryPolicy,
    notes: HarnessIdleRecoveryNotes,
}

impl HarnessExecutionIdleRecovery {
    pub fn new(policy: HarnessIdleRecoveryPolicy) -> Self {
        Self {
            policy,
            notes: HarnessIdleRecoveryNotes::default(),
        }
    }

    pub fn record_note(&self, note: impl Into<String>) {
        self.notes.record(note);
    }

    pub fn notes(&self) -> Vec<String> {
        self.notes.snapshot()
    }

    pub fn notes_handle(&self) -> HarnessIdleRecoveryNotes {
        self.notes.clone()
    }
}

impl Default for HarnessExecutionIdleRecovery {
    fn default() -> Self {
        Self::new(HarnessIdleRecoveryPolicy::default())
    }
}

#[derive(Debug, Clone, Default)]
pub struct HarnessExecution {
    pub control: HarnessExecutionControl,
    pub output: HarnessExecutionOutput,
    pub workspace: HarnessExecutionWorkspace,
    pub idle_recovery: HarnessExecutionIdleRecovery,
}

impl HarnessExecution {
    pub fn new(
        control: HarnessExecutionControl,
        output: HarnessExecutionOutput,
        workspace: HarnessExecutionWorkspace,
    ) -> Self {
        Self {
            control,
            output,
            workspace,
            idle_recovery: HarnessExecutionIdleRecovery::default(),
        }
    }

    pub fn live_question_channels(
        &self,
    ) -> Option<(
        &mpsc::UnboundedSender<HarnessStreamEvent>,
        &HarnessLiveAnswerReceiver,
    )> {
        Some((
            self.output.event_sender.as_ref()?,
            self.control.live_answer_receiver.as_ref()?,
        ))
    }

    pub fn record_idle_recovery_note(&self, note: impl Into<String>) {
        self.idle_recovery.record_note(note);
    }

    pub fn idle_recovery_notes(&self) -> Vec<String> {
        self.idle_recovery.notes()
    }

    pub fn idle_recovery_notes_handle(&self) -> HarnessIdleRecoveryNotes {
        self.idle_recovery.notes_handle()
    }
}

#[derive(Debug, Clone)]
pub struct SessionContinuation {
    pub id: String,
    pub cwd: Utf8PathBuf,
    pub watermark: Option<crate::artifacts::RequestUsageWatermark>,
}

// The runner commits the descendant reset only after opening the actual
// connection. A cloned request can consume this handle at most once.
#[derive(Clone, Default)]
pub struct PreparedSession(Arc<Mutex<Option<OpenedSession>>>);

pub(crate) enum OpenedSession {
    Codex(crate::codex_process_pool::CodexPooledClient, Value),
    Antigravity(Box<crate::acp::Connection>),
}

impl std::fmt::Debug for PreparedSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PreparedSession")
    }
}

impl PreparedSession {
    pub(crate) fn new(session: OpenedSession) -> Self {
        Self(Arc::new(Mutex::new(Some(session))))
    }

    pub(crate) fn take(&self) -> Option<OpenedSession> {
        self.0.lock().expect("session lock").take()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn harness_execution_constructors_wire_control_and_output() {
        let (event_sender, _event_receiver) = mpsc::unbounded_channel();
        let stdout = Utf8PathBuf::from("stdout.log");
        let stderr = Utf8PathBuf::from("stderr.log");
        let transcript = Utf8PathBuf::from("transcript.md");

        let execution = HarnessExecution::new(
            HarnessExecutionControl::new(CancellationToken::new(), 2),
            HarnessExecutionOutput::new(
                Some(event_sender),
                Some(stdout.clone()),
                Some(stderr.clone()),
                Some(transcript.clone()),
            ),
            HarnessExecutionWorkspace::default(),
        );

        assert_eq!(execution.control.attempt, 2);
        assert!(execution.output.event_sender.is_some());
        assert_eq!(execution.output.stdout_log_path.as_ref(), Some(&stdout));
        assert_eq!(execution.output.stderr_log_path.as_ref(), Some(&stderr));
        assert_eq!(
            execution.output.transcript_log_path.as_ref(),
            Some(&transcript)
        );
    }

    #[test]
    fn idle_recovery_notes_are_available_through_handle_snapshots() {
        let execution = HarnessExecution::default();
        let notes = execution.idle_recovery_notes_handle();

        execution.record_idle_recovery_note("first");
        notes.record("second");

        assert_eq!(
            execution.idle_recovery_notes(),
            vec!["first".to_owned(), "second".to_owned()]
        );
        assert_eq!(
            notes.snapshot(),
            vec!["first".to_owned(), "second".to_owned()]
        );
    }
}
