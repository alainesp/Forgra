use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::artifacts::TranscriptEvent;
use crate::codex_process_pool::CodexProcessOwner;
use crate::harness_adapters::approval::Resolution;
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HarnessStreamEvent {
    Selection {
        step_id: String,
        evidence: Box<crate::artifacts::SelectionEvidence>,
    },
    Progress {
        step_id: String,
        update: crate::agent_progress::Update,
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
    AutoAnsweredQuestion {
        step_id: String,
        question: Box<super::HarnessUserQuestion>,
        answer: HarnessLiveAnswer,
    },
    Usage {
        step_id: String,
        usage: crate::artifacts::StepUsageMetrics,
        request_usage: Vec<crate::artifacts::RequestUsageRecord>,
    },
}

fn is_false(value: &bool) -> bool {
    !*value
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[serde(deny_unknown_fields)]
pub enum HarnessQuestionKind {
    Clarification,
    CodexUpdate,
    CodexAppServerUserInput,
    CodexAppServerApproval,
    MusePermission,
    MuseInput {
        other_index: Option<usize>,
        multi: bool,
    },
    AcpPermission,
    AcpForm,
    AcpFormQuestion {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        other_index: Option<usize>,
        #[serde(default, skip_serializing_if = "is_false")]
        multi: bool,
    },
    AcpQuestion {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        other_index: Option<usize>,
        #[serde(default, skip_serializing_if = "is_false")]
        multi: bool,
    },
    AcpOpenCodeQuestion {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        other_index: Option<usize>,
        #[serde(default, skip_serializing_if = "is_false")]
        multi: bool,
    },
}

impl HarnessQuestionKind {
    pub fn is_muse(self) -> bool {
        matches!(self, Self::MuseInput { .. } | Self::MusePermission)
    }
    pub fn correlated(self) -> bool {
        self.is_acp() || self.is_muse()
    }
    pub fn is_acp(self) -> bool {
        matches!(self, Self::AcpPermission | Self::AcpForm) || self.is_acp_question()
    }

    pub fn is_acp_question(self) -> bool {
        matches!(
            self,
            Self::AcpFormQuestion { .. }
                | Self::AcpQuestion { .. }
                | Self::AcpOpenCodeQuestion { .. }
        )
    }

    pub fn other_option_index(self) -> Option<usize> {
        match self {
            Self::MuseInput { other_index, .. }
            | Self::AcpFormQuestion { other_index, .. }
            | Self::AcpQuestion { other_index, .. }
            | Self::AcpOpenCodeQuestion { other_index, .. } => other_index,
            _ => None,
        }
    }

    pub fn is_multi_select(self) -> bool {
        matches!(
            self,
            Self::MuseInput { multi: true, .. }
                | Self::AcpFormQuestion { multi: true, .. }
                | Self::AcpQuestion { multi: true, .. }
                | Self::AcpOpenCodeQuestion { multi: true, .. }
        )
    }

    pub fn is_titled(self) -> bool {
        matches!(
            self,
            Self::CodexAppServerUserInput
                | Self::CodexAppServerApproval
                | Self::MusePermission
                | Self::AcpPermission
                | Self::AcpForm
                | Self::AcpFormQuestion { .. }
                | Self::AcpOpenCodeQuestion { .. }
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HarnessLiveAnswer {
    pub selected_index: usize,
    /// Ordered checked option indices for multi-select questions.
    pub selected_indices: Vec<usize>,
    pub answer: Value,
    pub notes: Option<String>,
}

pub type HarnessLiveAnswerReceiver = Arc<Mutex<std::sync::mpsc::Receiver<HarnessLiveAnswer>>>;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HarnessUserQuestion {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) explain: Option<Box<crate::user_questions::ExplainIdentity>>,
    pub question: String,
    pub options: Vec<UserQuestionOption>,
    pub kind: HarnessQuestionKind,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) restored_indices: Vec<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HarnessIdleRecoveryPolicy {
    pub idle_timeout: Duration,
    pub max_recoveries: u32,
}

impl HarnessIdleRecoveryPolicy {
    pub fn enabled(self) -> bool {
        // A zero recovery budget fails on the first stall.
        !self.idle_timeout.is_zero()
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
    pub(crate) steering: Option<crate::workflow_steering::Invocation>,
    pub cancellation_token: CancellationToken,
    pub attempt: u32,
    pub live_answer_receiver: Option<HarnessLiveAnswerReceiver>,
    pub(crate) question_auto_answer: crate::harness_config::ModelQuestionMode,
}

impl HarnessExecutionControl {
    pub fn new(cancellation_token: CancellationToken, attempt: u32) -> Self {
        Self {
            cancellation_token,
            attempt,
            steering: None,
            live_answer_receiver: None,
            question_auto_answer: crate::harness_config::ModelQuestionMode::WaitForUser,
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
            steering: None,
            live_answer_receiver: Some(live_answer_receiver),
            question_auto_answer: crate::harness_config::ModelQuestionMode::WaitForUser,
        }
    }

    pub(crate) fn with_question_auto_answer(
        mut self,
        mode: crate::harness_config::ModelQuestionMode,
    ) -> Self {
        self.question_auto_answer = mode;
        self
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
            steering: None,
            live_answer_receiver: None,
            question_auto_answer: crate::harness_config::ModelQuestionMode::WaitForUser,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct HarnessExecutionOutput {
    pub(crate) images: Option<crate::tui::image_history::ImageStore>,
    pub(crate) muse_validation: Option<Arc<crate::task_runner::MuseValidation>>,
    pub(crate) approval: Option<watch::Sender<Option<Resolution>>>,
    pub(crate) selection: Option<Box<crate::artifacts::ModelSelection>>,
    pub(crate) effort_warnings: Option<mpsc::UnboundedSender<String>>,
    pub event_sender: Option<mpsc::UnboundedSender<HarnessStreamEvent>>,
    pub(crate) live_acp_usage: Option<crate::acp::live_usage::LiveUsageHandle>,
    pub(crate) usage_persisted: Option<watch::Receiver<()>>,
    pub stdout_log_path: Option<Utf8PathBuf>,
    pub stderr_log_path: Option<Utf8PathBuf>,
    pub transcript_log_path: Option<Utf8PathBuf>,
}

impl HarnessExecutionOutput {
    pub(crate) fn track_approval(&mut self) -> watch::Receiver<Option<Resolution>> {
        let (sender, receiver) = watch::channel(None);
        self.approval = Some(sender);
        receiver
    }

    pub(crate) fn record_approval(&self, approval: &Resolution) {
        if let Some(sender) = &self.approval {
            sender.send_replace(Some(approval.clone()));
        }
    }

    pub fn new(
        event_sender: Option<mpsc::UnboundedSender<HarnessStreamEvent>>,
        stdout_log_path: Option<Utf8PathBuf>,
        stderr_log_path: Option<Utf8PathBuf>,
        transcript_log_path: Option<Utf8PathBuf>,
    ) -> Self {
        Self {
            event_sender,
            images: None,
            muse_validation: None,
            approval: None,
            selection: None,
            effort_warnings: None,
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
    /// Repository that owns model discovery, independent of the execution worktree.
    pub(crate) catalog_root: Option<Utf8PathBuf>,
    /// Keep the native Codex thread for interactive follow-ups.
    pub retain_thread: bool,
    pub(crate) verified_implementation: bool,
    pub(crate) diagnostic: bool,
    pub(crate) explanation: bool,
    pub(crate) provider_defaults: bool,
    pub(crate) muse_recovery: Option<crate::muse::Recovery>,
    pub acp_recovery: Option<crate::harness_adapters::AcpRecovery>,
    pub codex_process_owner: Option<Arc<CodexProcessOwner>>,
    pub workspace_writable_root: Option<Utf8PathBuf>,
    /// Additional roots (e.g. a preview `images/` directory sibling to the
    /// execution cwd) that must be writable alongside `workspace_writable_root`.
    pub extra_writable_roots: Vec<Utf8PathBuf>,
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
            catalog_root: None,
            retain_thread: false,
            verified_implementation: false,
            diagnostic: false,
            explanation: false,
            provider_defaults: false,
            muse_recovery: None,
            acp_recovery: None,
            codex_process_owner,
            workspace_writable_root,
            extra_writable_roots: Vec::new(),
            project_environment,
            prompt_snapshot: None,
        }
    }

    pub(crate) fn with_catalog_root(mut self, root: &camino::Utf8Path) -> Self {
        self.catalog_root = Some(root.to_owned());
        self
    }

    pub(crate) fn with_muse(mut self, recovery: Option<crate::muse::Recovery>) -> Self {
        self.muse_recovery = recovery;
        self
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
