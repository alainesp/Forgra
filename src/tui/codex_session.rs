use super::*;
use crate::artifacts::encode_transcript_event;
use crate::codex_app_server::{CodexAppServerMessage, effort};
use crate::codex_process_pool::{
    CodexPooledClient, CodexProcessOwner, CodexProcessPool, codex_process_log_line,
    normalize_codex_process_cwd,
};
use crate::codex_semantic::{
    CodexContextCompactionTracker, codex_notification_transcript_event,
    codex_request_transcript_event,
};
use crate::harness_adapters::{
    CodexAsyncQuestions, CodexUsageTracker, HarnessQuestionBatch, HarnessUserQuestion,
};
use serde_json::{Value, json};
use std::sync::atomic::{AtomicBool, Ordering};

mod acp_chat;
mod acp_chat_host;
#[cfg(test)]
pub(super) use self::acp_chat_host::OpenCodeChatHost;
pub(super) use acp_chat::proposed_plan;
pub(in crate::tui) use acp_chat_host::close_opencode_host;
#[cfg(test)]
pub(super) use acp_chat_host::{
    background_journal_path, journal_background_usage, merge_background_events,
    merge_background_events_with_offsets, read_background_journal, reconcile_background_journal,
    seen_background,
};
mod live_tools;
mod muse_chat;
pub(in crate::tui) use muse_chat::MUSE_STEERED_PROMPT_METHOD;
pub(super) mod steering;
use crate::acp::{Delivery, Steer};
use acp_chat::run_acp_chat;
use live_tools::LiveTools;

const CODEX_SESSION_METHOD_TIMEOUT: Duration = Duration::from_secs(20);
const CODEX_SESSION_STOP_BUTTON_ROWS: u16 = 3;
const CODEX_SESSION_FALLBACK_PAGE_STEP: usize = 10;
pub(super) const CODEX_SESSION_LOG_DIR: &str = "codex-sessions";

#[derive(Debug, Clone)]
pub(super) struct LinkedStartup {
    origin: Uuid,
    recovery: FailedChatInput,
    replay: bool,
    skill: Option<String>,
}

impl LinkedStartup {
    pub(super) fn new(
        origin: Uuid,
        mut recovery: FailedChatInput,
        replay: bool,
        options: &InteractiveLaunchOptions,
    ) -> Self {
        recovery.remember_turn(options);
        recovery.prompt.clone_from(&options.prompt);
        recovery.pastes.clear();
        Self {
            origin,
            recovery,
            replay,
            skill: options.skill.clone(),
        }
    }

    fn into_recovery(self, at_origin: bool) -> FailedChatInput {
        let mut input = self.recovery;
        input.command = None;
        let prompt = &input.prompt;
        // Reconstruct commands only once the retry destination is known.
        // A saved Git target must never become a writable chat prompt.
        if input.review.is_some() {
            input.prompt = "/review".into();
        } else if let Some(skill) = self.skill {
            if at_origin && input.preset != InteractivePreset::Review {
                input.prompt = format!("/fresh /{skill} {prompt}");
                input.command = Some(RecoveredCommand::FreshSkill(skill));
            } else {
                input.prompt = format!("/{} /{skill} {prompt}", input.preset.id());
            }
        } else if at_origin && input.preset != InteractivePreset::Review {
            // A later Ctrl+R must use this input, even if a newer turn was sent.
            if prompt.trim().is_empty() {
                input.prompt = "/fresh".into();
                input.command = Some(RecoveredCommand::FreshAttachments);
            } else {
                input.prompt = format!("/fresh {prompt}");
            }
        } else {
            // A newly discovered skill must not change a literal replay.
            if let Some(line) = slash_command_line(prompt) {
                input.command = Some(RecoveredCommand::LiteralSlash(
                    input.preset,
                    split_slash_command_line(line).0.to_owned(),
                ));
            }
            if input.preset == InteractivePreset::Review || input.command.is_some() {
                input.prompt = format!("/{} {prompt}", input.preset.id());
            }
        }
        input
    }
}

#[derive(Debug, Clone)]
pub(super) struct PendingFirstSend {
    pub(super) dispatch_claimed: Arc<AtomicBool>,
    draft: CodexSessionTab,
    input: FailedChatInput,
    linked: Option<LinkedStartup>,
    pub(super) cleared: bool,
}

impl PendingFirstSend {
    fn capture(draft: CodexSessionTab, input: FailedChatInput) -> Box<Self> {
        Box::new(Self {
            dispatch_claimed: Default::default(),
            draft,
            input,
            linked: None,
            cleared: false,
        })
    }
}

#[derive(Debug, Clone)]
pub(super) struct CodexSessionTab {
    pub(super) reply: Option<reply::ResolvedReply>,
    pub(super) reply_request: Option<Uuid>,
    pub(super) progress: crate::agent_progress::Progress,
    pub(super) is_draft: bool,
    pub(super) detached_by_clear: bool,
    pub(super) pending_first_send: Option<Box<PendingFirstSend>>,
    pub(super) ask: Option<AskKey>,
    pub(super) ask_role: HarnessRole,
    pub(super) ask_lock: Option<Arc<crate::artifacts::TaskExecutionLock>>,
    pub(super) harness: InteractiveHarness,
    pub(super) project_environment: crate::project_environment::ProjectCommandEnvironment,
    pub(super) acp_settings: Option<crate::acp::Session>,
    pub(super) acp_settings_live: bool,
    pub(super) active_quota_model: Option<String>,
    pub(super) resolve_acp_defaults: bool,
    pub(super) acp_edits: HarnessOptions,
    pub(super) steer: Option<mpsc::UnboundedSender<Steer>>,
    pub(super) active_options: Option<InteractiveLaunchOptions>,
    pub(super) session_id: Uuid,
    pub(super) title: String,
    pub(super) cwd: Utf8PathBuf,
    pub(super) state_dir: Utf8PathBuf,
    pub(super) thread_id: Option<String>,
    pub(super) transcript: Vec<String>,
    pub(super) raw_transcript_version: u64,
    pub(super) transcript_overflow_bytes: usize,
    pub(super) transcript_overflow_chunks: usize,
    pub(super) ask_boundary: Option<(u32, u64)>,
    pub(super) saved_ask_turns: usize,
    pub(super) pending_history: Option<(u64, u64)>,
    pub(super) history_request: Option<(Uuid, u64)>,
    pub(super) pending_settings: Option<bool>,
    pub(super) restoring_history: bool,
    pub(super) transcript_only: bool,
    pub(super) history_error: Option<String>,
    pub(super) history: Option<(u64, tasks::SemanticTranscriptSource)>,
    pub(super) semantic_transcript: BoundedSemanticBuffer,
    pub(super) semantic_transcript_version: u64,
    pub(super) turn_body_bytes: usize,
    pub(super) semantic_overflow: SemanticOverflowStats,
    pub(super) render_cache: Option<CodexSessionRenderCache>,
    pub(super) output_buffer: SharedCodexSessionOutputBuffer,
    pub(super) markdown_log_path: Utf8PathBuf,
    pub(super) jsonl_log_path: Utf8PathBuf,
    pub(super) status: CodexSessionStatus,
    pub(super) proposal: Option<super::shell::PlanProposal>,
    pub(super) turn_generation: u64,
    pub(super) active_tools: usize,
    pub(super) active_turn_generation: Option<u64>,
    pub(super) active_turn_index: Option<u32>,
    pub(super) cancellation_token: CancellationToken,
    pub(super) codex_process_owner: Option<Arc<CodexProcessOwner>>,
    pub(super) muse_worker: Option<Arc<tokio::sync::Mutex<crate::muse::ChatWorker>>>,
    pub(super) muse_snapshot: Option<Arc<std::sync::Mutex<crate::muse::WorkerSnapshot>>>,
    pub(super) muse_background_active: bool,
    pub(super) pending_question_generation: Option<u64>,
    pub(super) muse_question_identity: Option<String>,
    pub(super) muse_question_epoch: Option<u64>,
    pub(super) muse_question_unavailable: bool,
    pub(super) pending_question: Option<CodexSessionPendingQuestion>,
    pub(super) opencode_host: Option<acp_chat_host::OpenCodeChatHost>,
    pub(super) opencode_closed_generation: u64,
    pub(super) opencode_background: acp_chat_host::OpenCodeBackgroundView,
    pub(super) queued_turns: CodexQueuedTurns,
    pub(super) scroll: usize,
    pub(super) follow_tail: bool,
    pub(super) pending_fold_reveal: Option<PendingFoldReveal>,
    pub(super) pending_section_pin: Option<usize>,
    pub(super) pending_section_reload: bool,
}

#[derive(Debug, Clone)]
pub(super) struct PendingFoldReveal {
    pub(super) fold: FoldId,
    pub(super) needs_apply: bool,
    pub(super) history_request: Option<Uuid>,
}

impl CodexSessionTab {
    fn question_generation(&self) -> Option<u64> {
        if self.pending_question.is_some() {
            self.pending_question_generation
                .or(self.active_turn_generation)
        } else {
            self.opencode_background.dialog_keys.front().copied()
        }
    }

    pub(super) fn has_saved_thread(&self) -> bool {
        let before_send = self.pending_first_send.as_ref().map_or(self, |p| &p.draft);
        before_send
            .thread_id
            .as_ref()
            .is_some_and(|id| !id.is_empty())
    }

    pub(super) fn awaiting_validation(&self) -> bool {
        self.history.is_none()
            && self.pending_history.is_none()
            && (self.history_request.is_some() || self.history_error.is_some())
    }

    fn active_markdown_path(&self) -> Utf8PathBuf {
        if self.ask.is_some() {
            self.markdown_log_path.with_extension("partial")
        } else {
            self.markdown_log_path.clone()
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn new(
        harness: InteractiveHarness,
        session_id: Uuid,
        title: String,
        cwd: Utf8PathBuf,
        state_dir: Utf8PathBuf,
        project_environment: crate::project_environment::ProjectCommandEnvironment,
        output_buffer: SharedCodexSessionOutputBuffer,
        markdown_log_path: Utf8PathBuf,
        jsonl_log_path: Utf8PathBuf,
        codex_process_owner: Option<Arc<CodexProcessOwner>>,
    ) -> Self {
        Self {
            reply: None,
            reply_request: None,
            is_draft: false,
            detached_by_clear: false,
            pending_first_send: None,
            ask: None,
            ask_role: HarnessRole::WorkflowAsk,
            ask_lock: None,
            harness,
            project_environment,
            acp_settings: None,
            acp_settings_live: false,
            active_quota_model: None,
            resolve_acp_defaults: false,
            acp_edits: HarnessOptions::default(),
            steer: None,
            active_options: None,
            session_id,
            title,
            cwd,
            state_dir,
            thread_id: None,
            transcript: Vec::new(),
            raw_transcript_version: 0,
            transcript_overflow_bytes: 0,
            transcript_overflow_chunks: 0,
            ask_boundary: None,
            saved_ask_turns: 0,
            pending_history: None,
            history_request: None,
            pending_settings: None,
            restoring_history: false,
            transcript_only: false,
            history_error: None,
            history: None,
            semantic_transcript: BoundedSemanticBuffer::new(),
            semantic_transcript_version: 0,
            turn_body_bytes: 0,
            semantic_overflow: SemanticOverflowStats::default(),
            render_cache: None,
            output_buffer,
            markdown_log_path,
            jsonl_log_path,
            status: CodexSessionStatus::Idle,
            progress: Default::default(),
            proposal: None,
            turn_generation: 0,
            active_tools: 0,
            active_turn_generation: None,
            active_turn_index: None,
            cancellation_token: CancellationToken::new(),
            codex_process_owner,
            muse_worker: None,
            muse_snapshot: None,
            muse_background_active: false,
            pending_question_generation: None,
            muse_question_identity: None,
            muse_question_epoch: None,
            muse_question_unavailable: false,
            pending_question: None,
            opencode_host: None,
            opencode_closed_generation: 0,
            opencode_background: acp_chat_host::OpenCodeBackgroundView::default(),
            queued_turns: CodexQueuedTurns::new(),
            scroll: 0,
            follow_tail: true,
            pending_fold_reveal: None,
            pending_section_pin: None,
            pending_section_reload: false,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub(super) struct CodexQueuedTurns {
    turns: VecDeque<CodexQueuedTurn>,
}

#[derive(Debug, Clone)]
pub(super) struct CodexQueuedTurn {
    input: Option<FailedChatInput>,
    fallback: Option<Uuid>,
    pub(super) options: InteractiveLaunchOptions,
    pub(super) turn_index: Option<u32>,
    pub(super) muse_intent: crate::muse::PromptIntent,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum CodexSessionStatus {
    Running,
    Idle,
    Failed(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct CodexSessionRenderCacheKey {
    pub(super) semantic_version: u64,
    pub(super) raw_version: u64,
    pub(super) fold_signature: u64,
    pub(super) palette: ThemePalette,
    pub(super) markdown_options: MarkdownPreviewOptions,
    pub(super) viewport_width: u16,
    pub(super) icon_mode: IconMode,
    pub(super) animation_frame: Option<usize>,
}

#[derive(Debug, Clone)]
pub(super) struct CodexSessionRenderCache {
    pub(super) key: CodexSessionRenderCacheKey,
    pub(super) body: Arc<SelectableTextBody>,
    pub(super) header_lines: Vec<(usize, FoldId)>,
    pub(super) rebuild_count: u64,
    pub(super) has_running_commands: bool,
    pub(super) placeholder: bool,
    pub(super) catalog_pending: bool,
}

impl CodexSessionStatus {
    pub(super) fn is_running(&self) -> bool {
        matches!(self, Self::Running)
    }
}

impl CodexQueuedTurns {
    pub(super) fn new() -> Self {
        Self::default()
    }

    #[cfg(test)]
    pub(super) fn push_back(&mut self, options: InteractiveLaunchOptions) {
        self.push_back_with_turn_index(options, None);
    }

    pub(super) fn push_back_with_turn_index(
        &mut self,
        options: InteractiveLaunchOptions,
        turn_index: Option<u32>,
    ) -> &mut CodexQueuedTurn {
        self.turns.push_back(CodexQueuedTurn {
            input: None,
            fallback: None,
            options,
            turn_index,
            muse_intent: crate::muse::PromptIntent::Normal,
        });
        self.turns.back_mut().unwrap()
    }

    pub(super) fn pop_front(&mut self) -> Option<CodexQueuedTurn> {
        self.turns.pop_front()
    }

    pub(super) fn clear(&mut self) {
        self.turns.clear();
    }

    pub(super) fn len(&self) -> usize {
        self.turns.len()
    }

    pub(super) fn is_empty(&self) -> bool {
        self.turns.is_empty()
    }
}

impl std::ops::Index<usize> for CodexQueuedTurns {
    type Output = InteractiveLaunchOptions;

    fn index(&self, index: usize) -> &Self::Output {
        &self.turns[index].options
    }
}

pub(super) fn codex_session_agent_state(tab: &CodexSessionTab) -> AgentSessionState {
    match &tab.status {
        CodexSessionStatus::Running if tab.pending_question.is_some() => {
            AgentSessionState::WaitingForInput
        }
        CodexSessionStatus::Running => AgentSessionState::Working,
        CodexSessionStatus::Idle if !tab.opencode_background.dialogs.is_empty() => {
            AgentSessionState::WaitingForInput
        }
        CodexSessionStatus::Idle if tab.pending_question.is_some() => {
            AgentSessionState::WaitingForInput
        }
        CodexSessionStatus::Idle if tab.opencode_background.has_active() => {
            AgentSessionState::Working
        }
        CodexSessionStatus::Idle
            if tab.harness == InteractiveHarness::Muse && muse_background_busy(tab) =>
        {
            AgentSessionState::Working
        }
        CodexSessionStatus::Idle => AgentSessionState::Done,
        CodexSessionStatus::Failed(_) => AgentSessionState::Failed,
    }
}

pub(super) fn codex_session_counts_as_running(tab: &CodexSessionTab) -> bool {
    !tab.is_draft
        && matches!(
            codex_session_agent_state(tab),
            AgentSessionState::Working | AgentSessionState::WaitingForInput
        )
}

#[derive(Debug)]
pub(super) enum CodexSessionEvent {
    ActiveTools(usize),
    Approval(crate::harness_adapters::approval::Resolution),
    OpenCodeStartupNotice(crate::artifacts::TranscriptEvent),
    Delivery {
        session: Uuid,
        id: Uuid,
        status: Delivery,
        saved: tokio::sync::oneshot::Sender<Result<()>>,
    },
    Progress(crate::agent_progress::Update),
    AskOpened {
        thread_id: String,
        notice: Option<String>,
        persisted: tokio::sync::oneshot::Sender<Result<()>>,
    },
    PromptSent,
    MuseOpened(String),
    MusePromptReady {
        persisted: tokio::sync::oneshot::Sender<Result<()>>,
    },
    MuseWorkerRegistered {
        worker: Arc<tokio::sync::Mutex<crate::muse::ChatWorker>>,
        snapshot: Arc<std::sync::Mutex<crate::muse::WorkerSnapshot>>,
    },
    MuseBackgroundActivity(bool),
    MuseBackgroundQuestion {
        identity: String,
        epoch: u64,
        restored_indices: Vec<usize>,
        explain: Option<Box<crate::user_questions::ExplainIdentity>>,
        question: String,
        options: Vec<UserQuestionOption>,
        kind: HarnessQuestionKind,
        answer_sender: mpsc::UnboundedSender<HarnessLiveAnswer>,
    },
    MuseBackgroundQuestionUnavailable {
        identity: String,
        epoch: u64,
    },
    AcpLaunchStarted(tokio::sync::oneshot::Sender<Result<()>>),
    AcpOpened {
        session: crate::acp::Session,
    },
    Started {
        owner: Option<Arc<CodexProcessOwner>>,
        persisted: tokio::sync::oneshot::Sender<Result<()>>,
        thread_id: String,
        requested_service_tier: String,
        effective_service_tier: Option<String>,
    },
    ServiceTierUpdated {
        effective_service_tier: String,
    },
    UsageUpdated {
        usage: StepUsageMetrics,
        request_usage: Vec<RequestUsageRecord>,
        persisted: Option<tokio::sync::oneshot::Sender<Result<()>>>,
    },
    Output {
        chunk: String,
    },
    UserQuestion {
        restored_indices: Vec<usize>,
        explain: Option<Box<crate::user_questions::ExplainIdentity>>,
        question: String,
        options: Vec<UserQuestionOption>,
        kind: HarnessQuestionKind,
        answer_sender: mpsc::UnboundedSender<HarnessLiveAnswer>,
    },
    AutoAnsweredQuestion {
        answer: String,
    },
    AutoAnsweredTranscript {
        event: Box<crate::artifacts::TranscriptEvent>,
    },
    Finished {
        proposal: Option<String>,
        terminal: Box<InteractiveSessionTerminalResult>,
    },
    EmptyReview,
    Stopped,
    SteeredIntoBackground,
    Failed {
        error: String,
    },
    OpenCodeHostStarted {
        host: acp_chat_host::OpenCodeChatHost,
        generation: u64,
    },
    OpenCodeBackgroundState {
        generation: u64,
        active: bool,
        tools: usize,
        labels: Vec<String>,
        pending_dialog: bool,
        failed: Option<String>,
        session: Option<crate::acp::Session>,
    },
    OpenCodeBackground {
        generation: u64,
        record: Box<crate::acp::chat_host::BackgroundRecord>,
    },
    OpenCodeBackgroundQuestion {
        generation: u64,
        dialog_key: u64,
        restored_indices: Vec<usize>,
        explain: Option<Box<crate::user_questions::ExplainIdentity>>,
        question: String,
        options: Vec<UserQuestionOption>,
        kind: HarnessQuestionKind,
        answer_sender: mpsc::UnboundedSender<HarnessLiveAnswer>,
    },
    OpenCodeSteerDelivery {
        session: Uuid,
        id: Uuid,
        status: Delivery,
        revoked: bool,
    },
    OpenCodePostureSwitch {
        generation: u64,
        summary: String,
        responder: tokio::sync::oneshot::Sender<bool>,
    },
}

#[derive(Debug, Clone)]
pub(super) struct CodexSessionPendingQuestion {
    pub(super) restored_indices: Vec<usize>,
    pub(crate) explain: Option<Box<crate::user_questions::ExplainIdentity>>,
    pub(super) question: String,
    pub(super) options: Vec<UserQuestionOption>,
    pub(super) kind: HarnessQuestionKind,
    pub(super) answer_sender: mpsc::UnboundedSender<HarnessLiveAnswer>,
}

impl TuiApp {
    pub(super) fn focused_chat(&self) -> Option<&CodexSessionTab> {
        match &self.active_pane_tab()?.kind {
            MainTabKind::CodexSession(tab) => Some(tab),
            _ => None,
        }
    }

    pub(super) fn codex_session_tab_ref_by_id(&self, tab_id: u64) -> Option<&CodexSessionTab> {
        self.tab_by_id(tab_id).and_then(|tab| match &tab.kind {
            MainTabKind::CodexSession(tab) => Some(tab.as_ref()),
            _ => None,
        })
    }

    pub(super) fn open_chat_draft(
        &mut self,
        harness: InteractiveHarness,
        preset: InteractivePreset,
        strip: usize,
    ) {
        let cwd = match codex_session_launch_dir(&self.target_input, &self.base_dir) {
            Ok(path) => path,
            Err(error) => {
                self.error_message = Some(format!("{error:#}"));
                return;
            }
        };
        let draft_preset = if preset == InteractivePreset::Review {
            self.composer.interactive_preset.persistent()
        } else {
            preset
        };
        let reuse = self.tabs.iter().find_map(|t| {
            let MainTabKind::CodexSession(tab) = &t.kind else {
                return None;
            };
            let state = self.chat_drafts.get(&tab.session_id)?;
            (tab.is_draft
                && tab.cwd == cwd
                && tab.harness == harness
                && state.interactive_preset == draft_preset
                && !state.has_chat_input())
            .then_some((t.id, tab.session_id))
        });
        let preview = self.take_dashboard_preview(&cwd, harness, preset, reuse.map(|(_, id)| id));
        self.composer.strip_selector(strip);
        let prompt = std::mem::take(&mut self.composer.prompt);
        let pastes = std::mem::take(&mut self.composer.collapsed_pastes);
        let images = std::mem::take(&mut self.composer.image_attachments);
        self.composer.clear_prompt();
        self.composer.slash_completion = None;
        self.composer.popover = None;
        if let Some((id, _)) = reuse {
            self.activate_tab_by_id(id);
        } else {
            let id = self.next_tab_id;
            let tab = self.new_chat_draft(id, harness, cwd);
            self.push_tab_with_id_dashboard_pane(id, MainTabKind::CodexSession(Box::new(tab)));
        }
        self.composer.popover = None;
        if preview.is_some() {
            self.composer.displayed_permissions = preview;
        }
        self.composer.set_prompt(prompt);
        self.composer.collapsed_pastes = pastes;
        self.composer.image_attachments = images;
        if preset == InteractivePreset::Review {
            self.composer.interactive_preset = draft_preset;
        } else {
            self.set_chat_preset(preset);
        }
        self.composer.focus = ComposerFocus::Prompt;
        self.focus_pane = FocusPane::Composer;
        if preset != InteractivePreset::Review {
            self.persist_composer_config();
        }
    }

    pub(super) fn new_chat_draft(
        &self,
        id: u64,
        harness: InteractiveHarness,
        cwd: Utf8PathBuf,
    ) -> CodexSessionTab {
        let buffer =
            shared_codex_session_output_buffer(id, Utf8PathBuf::new(), mpsc::unbounded_channel().0);
        let mut tab = CodexSessionTab::new(
            harness,
            Uuid::new_v4(),
            format!("{} draft", harness.label()),
            cwd,
            self.state_dir.clone(),
            Default::default(),
            buffer,
            Utf8PathBuf::new(),
            Utf8PathBuf::new(),
            None,
        );
        tab.is_draft = true;
        tab
    }

    pub(super) fn clear_chat_in_place(&mut self) {
        self.clear_chat_then(|_| {});
    }

    pub(super) fn clear_chat_then(&mut self, done: impl FnOnce(&mut Self) + Send + Sync + 'static) {
        let muse_live = self.focused_chat().is_some_and(|chat| {
            chat.harness == InteractiveHarness::Muse
                && chat.ask.is_none()
                && !chat.is_draft
                && !chat.transcript_only
                && (chat.active_turn_generation.is_some()
                    || chat.status.is_running()
                    || muse_background_active(chat))
        });
        if muse_live && let Some(chat) = self.focused_chat() {
            let foreground = chat.active_turn_generation.is_some() || chat.status.is_running();
            let background = muse_background_active(chat);
            let mut work = Vec::new();
            if foreground {
                work.push("the running Muse turn".to_owned());
            }
            if background {
                work.push(muse_background_work_description(chat));
            }
            let title = chat.title.clone();
            if let Some(tab_id) = self.active_pane_tab_id() {
                self.pending_clear_chat_done = Some(Box::new(done));
                self.confirmation = Some((
                    format!(
                        "Clear and replace Muse chat '{title}'? Detaching Muse cancels {}; the session resumes later.",
                        work.join(" and ")
                    ),
                    ConfirmAction::ClearMuseChat { tab_id },
                ));
                return;
            }
        }
        let background = self.focused_chat().is_some_and(|chat| {
            chat.harness == InteractiveHarness::OpenCode
                && chat.ask.is_none()
                && !chat.is_draft
                && chat.opencode_background.has_active()
        });
        if background
            && let (Some(tab_id), Some(chat)) = (
                self.active_pane_tab_id(),
                self.focused_chat()
                    .map(|chat| chat.opencode_background.summary()),
            )
        {
            self.pending_clear_chat_done = Some(Box::new(done));
            self.confirmation = Some((
                format!("Stop OpenCode background work ({chat}) and clear this conversation?"),
                ConfirmAction::ClearChatWithBackground { tab_id },
            ));
            return;
        }
        self.clear_chat_with_done(Box::new(done));
    }

    pub(super) fn clear_chat_with_done(&mut self, done: Box<dyn FnOnce(&mut Self) + Send + Sync>) {
        let Some(chat) = self
            .focused_chat()
            .filter(|chat| chat.ask.is_none() && !chat.transcript_only)
        else {
            return;
        };
        let old_id = self.active_pane_tab_id().unwrap();
        let old_session = chat.session_id;
        let old_generation = chat.turn_generation;
        let is_draft = chat.is_draft;
        let muse_idle = chat.harness == InteractiveHarness::Muse
            && chat.active_turn_generation.is_none()
            && !chat.status.is_running()
            && !muse_background_active(chat);
        let id = if is_draft { old_id } else { self.next_tab_id };
        let mut draft =
            self.new_chat_draft(id, self.composer.interactive_harness, chat.cwd.clone());
        draft.project_environment = chat.project_environment.clone();
        let mut config = self.composer.config();
        if chat.harness.is_acp() && chat.acp_settings.is_some() {
            let effective =
                self.effective_composer_target_config(chat.harness, config.interactive_preset);
            let target = config.targets.entry(chat.harness).or_default();
            target.model = effective.model;
            target.effort = effective.effort;
        }
        if !is_draft
            && self.in_chat_tree(old_session)
            && (chat.status.is_running()
                || chat.pending_question.is_some()
                || !chat.queued_turns.is_empty())
        {
            self.error_message = Some("Finish pending chat work before clearing".into());
            return;
        }
        if !is_draft
            && muse_idle
            && let Some(worker) = self.take_muse_worker_for_replacement(old_id)
        {
            self.shutdown_muse_worker(worker);
        }
        if !is_draft && let Some(tab) = self.codex_session_tab_mut_by_id(old_id) {
            // A running OpenCode foreground turn keeps its host attached to
            // the detached tab so it can finish and close cleanly.
            if !tab.status.is_running() {
                acp_chat_host::close_opencode_host(tab);
            }
        }
        if is_draft {
            draft.session_id = old_session;
            draft.turn_generation = old_generation;
        }
        let new_session = draft.session_id;
        let cwd = draft.cwd.clone();
        let finish = move |app: &mut TuiApp, success: bool| {
            if !success {
                return;
            }
            let mut fresh = ComposerState::from_config_with_history(
                config,
                app.composer.prompt_history.clone(),
            );
            // Explicit Default choices follow the composer. A trust dialog's
            // OpenCode override belongs to the original conversation.
            fresh.chat_approval = app.composer.chat_approval;
            app.clear_codex_session_transcript_selection_for_tab(old_id);
            app.reset_file_mention_candidate_refresh_session();
            app.chat_composer.as_mut().unwrap().0 = draft.session_id;
            let previous = std::mem::replace(&mut app.composer, fresh);
            if is_draft {
                *app.codex_session_tab_mut_by_id(id).unwrap() = draft;
                app.failed_chat_drafts
                    .retain(|_, session| *session != old_session);
            } else {
                // Leave the original owner addressable by events until it can be reopened from disk.
                let mut recovery =
                    ComposerState::from_config_with_history(previous.config(), Vec::new());
                recovery.chat_approval = previous.chat_approval;
                recovery.failed_inputs = previous.failed_inputs;
                let original = app.codex_session_tab_mut_by_id(old_id).unwrap();
                original.detached_by_clear = true;
                if let Some(pending) = original.pending_first_send.as_mut() {
                    pending.cleared = true;
                }
                app.chat_drafts.insert(old_session, recovery);
                app.next_tab_id += 1;
                app.pane_tree.replace_active_tab(app.active_pane_id, id);
                let replacement = MainTab::new(id, MainTabKind::CodexSession(Box::new(draft)));
                let original = std::mem::replace(&mut app.tabs[app.active_tab], replacement);
                app.tabs.push(original);
                app.release_saved_chat(old_id);
            }
            app.focus_pane = FocusPane::Composer;
            app.error_message = None;
            app.status_message = None;
            done(app);
        };
        if is_draft {
            finish(self, true);
        } else {
            self.replace_chat_lease(old_session, new_session, cwd, None, finish);
        }
    }

    pub(in crate::tui) fn open_native_chat(
        &mut self,
        harness: InteractiveHarness,
        mut options: InteractiveLaunchOptions,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
        linked: Option<(Utf8PathBuf, LinkedStartup)>,
    ) {
        if let Err(error) = crate::runtime_config::check_launch_harness_settings(&self.state_dir) {
            self.error_message = Some(error.to_string());
            return;
        }
        let draft = self
            .focused_chat()
            .filter(|tab| tab.is_draft && linked.is_none())
            .map(|tab| (self.active_pane_tab_id().unwrap(), tab.cwd.clone()));
        let cwd = match linked
            .as_ref()
            .map(|(cwd, _)| Ok(cwd.clone()))
            .or_else(|| {
                draft
                    .as_ref()
                    .map(|(_, cwd)| normalize_codex_process_cwd(cwd))
            })
            .unwrap_or_else(|| codex_session_launch_dir(&self.target_input, &self.base_dir))
        {
            Ok(cwd) => cwd,
            Err(error) => {
                self.error_message = Some(format!("{error:#}"));
                return;
            }
        };
        let project_environment = self
            .focused_chat()
            .filter(|chat| self.in_chat_tree(chat.session_id) && chat.cwd == cwd)
            .map(|chat| chat.project_environment.clone())
            .unwrap_or_else(|| self.project_environment_for_new_session(&cwd));
        let codex_process_owner = match (harness == InteractiveHarness::Codex)
            .then(|| {
                // A worker is checked out for the entire turn, even while waiting for input.
                CodexProcessPool::new()
                    .acquire_owner_with_environment(&cwd, project_environment.clone())
            })
            .transpose()
        {
            Ok(owner) => owner,
            Err(error) => {
                self.error_message = Some(format!("{error:#}"));
                return;
            }
        };
        let tab_id = draft.as_ref().map_or(self.next_tab_id, |d| d.0);
        let log_paths = match codex_session_log_paths(&self.state_dir) {
            Ok(paths) => paths,
            Err(error) => {
                self.error_message = Some(format!("{error:#}"));
                return;
            }
        };
        let output_buffer =
            shared_codex_session_output_buffer(tab_id, log_paths.markdown.clone(), app_tx.clone());
        if harness == InteractiveHarness::Copilot
            && options.skill_source.is_none()
            && let Some(skill) = options.skill.as_deref()
        {
            let pin = crate::skills::SkillRegistry::copilot(&cwd)
                .and_then(|registry| crate::skills::PinnedSkillSource::resolve(&registry, skill));
            match pin {
                Ok(pin) => options.skill_source = Some(pin),
                Err(error) => {
                    self.error_message = Some(format!("{error:#}"));
                    return;
                }
            }
        }
        let mut replay = options.clone();
        replay.submitted = Some(false);
        replay.selections = Some(self.composer.chat_selections());
        let acp_launch = Some(replay);
        let linked_origin = linked.as_ref().map(|(_, startup)| startup.origin);
        let linked_startup = linked.map(|(_, startup)| startup);
        let session_title = interactive_session_title(harness, &options);
        let session_attachments = options.image_attachments.clone();
        let (options, prompt_snapshot) = match catalog_interactive_launch_options(&cwd, options) {
            Ok(prepared) => prepared,
            Err(error) => {
                self.error_message = Some(format!("{error:#}"));
                return;
            }
        };
        if let Some(origin) = linked_origin {
            for tab in &mut self.tabs {
                if let MainTabKind::CodexSession(chat) = &mut tab.kind
                    && chat.session_id == origin
                {
                    acp_chat_host::close_opencode_host(chat);
                }
            }
        }
        let tab_title = harness.label().to_owned();
        let mut tab = CodexSessionTab::new(
            harness,
            Uuid::new_v4(),
            tab_title,
            cwd.clone(),
            self.state_dir.clone(),
            project_environment,
            output_buffer,
            log_paths.markdown,
            log_paths.jsonl,
            codex_process_owner,
        );
        let mut record = InteractiveSessionRecord::with_snapshot(
            harness,
            session_title,
            cwd,
            (
                Some(tab.markdown_log_path.clone()),
                vec![tab.jsonl_log_path.clone()],
            ),
            session_attachments,
            tab_id,
            prompt_snapshot,
        );
        let draft_owner = draft
            .as_ref()
            .and_then(|_| self.focused_chat().map(|c| c.session_id));
        let linked_settings = linked_startup.as_ref().map(|_| {
            (
                options.preset,
                self.composer.targets.clone(),
                self.composer.chat_approval,
            )
        });
        record.agent_selection.clone_from(&options.agent_selection);
        record.linked_session = linked_startup.as_ref().map(|linked| linked.origin);
        let turn_index = record.push_pending_turn(
            options.harness_options.model.clone(),
            (harness == InteractiveHarness::Codex)
                .then(|| codex_requested_service_tier_label(&options).to_owned()),
        );
        let first = record.turns.last_mut().expect("first turn");
        if options.preset == InteractivePreset::Review {
            record.composer_settings =
                Some((InteractivePreset::Default, self.composer.chat_selections()));
        }
        first.acp_launch = acp_launch;
        first.requested_effort = requested_effort(harness, &options);
        tab.session_id = record.id;
        if let Some(linked) = linked_startup {
            let mut input = self
                .composer
                .snapshot_input(linked.recovery.corrections_before);
            input.preset = options.preset;
            let mut pending = PendingFirstSend::capture(tab.clone(), input);
            pending.linked = Some(linked);
            tab.pending_first_send = Some(pending);
        } else if draft.is_some() {
            let original = self.focused_chat().unwrap().clone();
            tab.turn_generation = original.turn_generation;
            tab.pending_first_send = Some(PendingFirstSend::capture(
                original,
                self.composer.snapshot_input(0),
            ));
        }
        let opencode_warning_emitted = record.opencode_warning_emitted();
        let launch = begin_codex_session_turn(
            tab_id,
            &mut tab,
            options,
            Some(turn_index),
            Some(self.live_acp_usage.clone()),
            opencode_warning_emitted,
            None,
        );
        if harness == InteractiveHarness::Antigravity {
            self.model_catalog
                .preview_antigravity_selection(&mut tab.active_quota_model, &mut None);
        }
        let owner = record.linked_session.or(draft_owner);
        let deferred = owner.is_some_and(|id| self.in_chat_tree(id));
        let app_tx = app_tx.clone();
        self.persist_chat_attempt(record, owner, move |app, success| {
            if !success {
                return;
            }
            if deferred {
                if launch.options.review.is_some() {
                    app.composer.interactive_preset = InteractivePreset::Default;
                }
                app.composer.clear_submitted_prompt_and_attachments();
                app.reset_file_mention_candidate_refresh_session();
                app.composer.slash_completion = None;
                app.composer.file_completion = None;
                app.composer.reset_caret_blink();
            }
            if draft.is_some() {
                app.chat_composer.as_mut().unwrap().0 = tab.session_id;
                *app.codex_session_tab_mut_by_id(tab_id).unwrap() = tab;
            } else {
                app.push_tab_with_id_dashboard_pane(
                    tab_id,
                    MainTabKind::CodexSession(Box::new(tab)),
                );
                if let Some((preset, targets, approval)) = linked_settings {
                    app.composer.interactive_preset = preset.persistent();
                    app.composer.targets = targets;
                    app.composer.chat_approval = approval;
                    app.composer.focus = ComposerFocus::Prompt;
                    app.focus_pane = FocusPane::Composer;
                }
            }
            app.status_message = Some(format!("{} session started", harness.label()));
            #[cfg(test)]
            if let Some(launches) = &mut app.captured_chat_launches {
                launches.push(launch.options);
                return;
            }
            spawn_codex_session_turn(launch, app_tx.clone());
        });
    }

    pub(super) fn submit_focused_codex_session_turn(
        &mut self,
        options: InteractiveLaunchOptions,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
    ) -> bool {
        let Some(tab_id) = self.active_pane_tab_id() else {
            return false;
        };
        self.submit_chat_turn(tab_id, options, None, app_tx)
    }

    // A delayed implementation may run while an unrelated composer has focus.
    // Capture both saved selections and recovery input from the same source.
    pub(super) fn submit_chat_turn(
        &mut self,
        tab_id: u64,
        mut options: InteractiveLaunchOptions,
        plan_composer: Option<&ComposerState>,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
    ) -> bool {
        let Some(index) = self.tab_index_by_id(tab_id) else {
            return false;
        };
        let MainTabKind::CodexSession(tab) = &self.tabs[index].kind else {
            return false;
        };
        if tab.transcript_only {
            if self.ensure_workspace_owner("submit a reply") {
                self.error_message = Some("This conversation is read-only".into());
            }
            return true;
        }
        if tab.awaiting_validation() {
            self.error_message = Some(
                tab.history_error
                    .clone()
                    .unwrap_or_else(|| "Waiting for transcript validation".into()),
            );
            return true;
        }
        if tab.is_draft {
            return false;
        }
        if tab.pending_first_send.is_some()
            && !options.compact
            && !tab.active_options.as_ref().is_some_and(|o| o.compact)
        {
            self.error_message = Some("Waiting for the first message to be sent".into());
            return true;
        }
        if let Some(key) = tab.ask {
            if let Err(error) =
                self.submit_ask_turn(key, tab_id, options, false, plan_composer, app_tx)
            {
                self.error_message = Some(format!("Cannot send Ask follow-up: {error:#}"));
            }
            return true;
        }
        let harness = tab.harness;
        let composer = plan_composer.unwrap_or(&self.composer);
        if harness != composer.interactive_harness {
            return false;
        }
        let session_id = tab.session_id;
        let cwd = tab.cwd.clone();
        let is_running = tab.status.is_running();
        let submission_intent = muse_prompt_intent(tab);
        // A Muse chat can be Running only because an automatic turn or
        // detached command is active while the saved turn is complete.
        // A new prompt must still launch a turn task so the worker can
        // steer it or wait for a safe boundary.
        let muse_background_only = harness == InteractiveHarness::Muse
            && tab.active_turn_generation.is_none()
            && muse_background_busy(tab);
        let queue_while_running = is_running && !muse_background_only;
        if tab.cancellation_token.is_cancelled() && tab.active_turn_generation.is_some() {
            self.error_message = Some(
                "The provider is finishing the cancellation. Your prompt is still in the composer."
                    .into(),
            );
            return true;
        }
        if harness.is_acp() && (tab.thread_id.is_some() || is_running) {
            if options.agent_selection.is_none()
                && let Some(agent) = &tab.acp_edits.opencode_agent
            {
                options.harness_options.opencode_agent = Some(agent.clone());
            }
            if !tab.resolve_acp_defaults || tab.acp_edits.model.is_some() {
                options.harness_options.model = tab.acp_edits.model.clone();
            }
            if !tab.resolve_acp_defaults || tab.acp_edits.effort.is_some() {
                options.harness_options.effort = tab.acp_edits.effort.clone();
            }
        }
        let mut replay = options.clone();
        replay.submitted = Some(false);
        replay.selections = Some(composer.chat_selections());
        let acp_launch = Some(replay);
        let session_title =
            (!options.compact).then(|| interactive_session_title(harness, &options));
        let Some(record) = self
            .interactive_sessions
            .iter()
            .find(|record| record.id == session_id)
        else {
            self.error_message = Some("Cannot continue without the saved session".into());
            return true;
        };
        let opencode_warning_emitted = record.opencode_warning_emitted();
        let last_opencode_launch = record
            .turns
            .iter()
            .rev()
            .find_map(|turn| turn.acp_launch.clone());
        let (options, _) = match catalog_interactive_launch_options_from_snapshot(
            &cwd,
            options,
            record.prompt_snapshot.clone(),
        ) {
            Ok(prepared) => prepared,
            Err(error) => {
                self.error_message = Some(format!("{error:#}"));
                return true;
            }
        };
        let mut queue_behind_background = false;
        if !is_running
            && harness == InteractiveHarness::OpenCode
            && self
                .codex_session_tab_ref_by_id(tab_id)
                .is_some_and(|tab| tab.ask.is_none())
            && let Some(host) = self
                .codex_session_tab_ref_by_id(tab_id)
                .and_then(|tab| tab.opencode_host.clone())
        {
            let snapshot = host.snapshot();
            if snapshot.background_active
                || snapshot.pending_dialog
                || snapshot.background_tools > 0
            {
                let policy_changed = last_opencode_launch
                    .as_ref()
                    .is_some_and(|last| !steering::same_policy(&options, last));
                if !policy_changed {
                    let composer = plan_composer.unwrap_or(&self.composer);
                    let mut input = composer.snapshot_input(self.correction_count(session_id));
                    input.remember_turn(&options);
                    if self.try_opencode_background_steer(
                        tab_id,
                        &host,
                        &options,
                        acp_launch.as_ref().unwrap_or(&options),
                        input,
                        app_tx,
                    ) {
                        return true;
                    }
                }
                // Policy or posture changes go through the turn worker so an
                // active host can ask Cancel / Stop and Switch. Inputs that
                // only cannot steer queue behind the running background turn.
                if !policy_changed {
                    queue_behind_background = true;
                }
            }
        }
        let turn_index = self.add_interactive_session_pending_turn(
            session_id,
            options.harness_options.model.clone(),
            (harness == InteractiveHarness::Codex)
                .then(|| codex_requested_service_tier_label(&options).to_owned()),
            requested_effort(harness, &options),
            acp_launch,
            plan_composer.is_some(),
        );
        let composer = plan_composer.unwrap_or(&self.composer);
        let mut input = composer.snapshot_input(self.correction_count(session_id));
        input.remember_turn(&options);
        let MainTabKind::CodexSession(tab) = &mut self.tabs[index].kind else {
            return false;
        };
        if turn_index.is_none() {
            self.error_message = Some(if queue_while_running {
                "Could not persist queued turn".into()
            } else {
                "Could not persist the new turn".into()
            });
            return true;
        }
        if queue_while_running || queue_behind_background {
            tab.acp_edits = HarnessOptions::default();
            let queued = tab
                .queued_turns
                .push_back_with_turn_index(options, turn_index);
            queued.input = Some(input);
            queued.muse_intent = submission_intent;
            tab.pending_fold_reveal = None;
            tab.follow_tail = true;
            self.status_message = Some(format!(
                "queued {} prompt ({})",
                harness.label(),
                tab.queued_turns.len()
            ));
            return true;
        }
        let session_attachments = options.image_attachments.clone();
        tab.output_buffer = shared_codex_session_output_buffer(
            tab_id,
            tab.markdown_log_path.clone(),
            app_tx.clone(),
        );
        tab.proposal = None;
        if !options.compact {
            tab.pending_first_send = Some(PendingFirstSend::capture(tab.as_ref().clone(), input));
        }
        tab.resolve_acp_defaults = false;
        tab.acp_edits = HarnessOptions::default();
        let launch = begin_codex_session_turn(
            tab_id,
            tab,
            options,
            turn_index,
            Some(self.live_acp_usage.clone()),
            opencode_warning_emitted,
            Some(submission_intent),
        );
        self.mark_interactive_session_running(
            session_id,
            tab_id,
            session_title,
            session_attachments,
        );
        #[cfg(test)]
        if let Some(launches) = &mut self.captured_chat_launches {
            launches.push(launch.options);
            return true;
        }
        spawn_codex_session_turn(launch, app_tx.clone());
        true
    }

    fn persist_chat_attempt(
        &mut self,
        record: InteractiveSessionRecord,
        origin: Option<Uuid>,
        done: impl FnOnce(&mut Self, bool) + Send + Sync + 'static,
    ) -> bool {
        if let Some(old) = origin.filter(|id| self.in_chat_tree(*id)) {
            self.replace_chat_lease(old, record.id, record.cwd.clone(), Some(record), done);
        } else if let Err(error) = self.add_interactive_session(record) {
            self.error_message = Some(format!("{error:#}"));
            return false;
        } else {
            done(self, true);
        }
        true
    }

    pub(super) fn launch_background_implementation_draft(
        &mut self,
        tab_id: u64,
        mut composer: ComposerState,
        options: InteractiveLaunchOptions,
        active_context: bool,
        replacement: Option<(PlanOrigin, ComposerState)>,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
    ) -> bool {
        let Some(original) = self.codex_session_tab_ref_by_id(tab_id).cloned() else {
            return false;
        };
        if !original.is_draft {
            return false;
        }
        let harness = original.harness;
        let cwd = original.cwd.clone();
        let project_environment = replacement
            .as_ref()
            .and_then(|(origin, _)| self.codex_session_tab_ref_by_id(origin.tab_id))
            .filter(|chat| self.in_chat_tree(chat.session_id))
            .map(|chat| chat.project_environment.clone())
            .unwrap_or_else(|| self.project_environment_for_new_session(&cwd));
        let codex_process_owner = match (harness == InteractiveHarness::Codex)
            .then(|| {
                CodexProcessPool::new()
                    .acquire_owner_with_environment(&cwd, project_environment.clone())
            })
            .transpose()
        {
            Ok(owner) => owner,
            Err(error) => {
                self.error_message = Some(format!("{error:#}"));
                return false;
            }
        };
        let log_paths = match codex_session_log_paths(&self.state_dir) {
            Ok(paths) => paths,
            Err(error) => {
                self.error_message = Some(format!("{error:#}"));
                return false;
            }
        };
        let output_buffer =
            shared_codex_session_output_buffer(tab_id, log_paths.markdown.clone(), app_tx.clone());
        let selections = composer.chat_selections();
        let input = composer.snapshot_input(0);
        let mut replay = options.clone();
        replay.submitted = Some(false);
        replay.selections = Some(selections);
        let acp_launch = Some(replay);
        let session_title = interactive_session_title(harness, &options);
        let session_attachments = options.image_attachments.clone();
        let (options, prompt_snapshot) = match catalog_interactive_launch_options(&cwd, options) {
            Ok(prepared) => prepared,
            Err(error) => {
                self.error_message = Some(format!("{error:#}"));
                return false;
            }
        };
        let mut tab = CodexSessionTab::new(
            harness,
            Uuid::new_v4(),
            harness.label().to_owned(),
            cwd.clone(),
            self.state_dir.clone(),
            project_environment,
            output_buffer,
            log_paths.markdown,
            log_paths.jsonl,
            codex_process_owner,
        );
        let mut record = InteractiveSessionRecord::with_snapshot(
            harness,
            session_title,
            cwd,
            (
                Some(tab.markdown_log_path.clone()),
                vec![tab.jsonl_log_path.clone()],
            ),
            session_attachments,
            tab_id,
            prompt_snapshot,
        );
        record.agent_selection.clone_from(&options.agent_selection);
        let turn_index = record.push_pending_turn(
            options.harness_options.model.clone(),
            (harness == InteractiveHarness::Codex)
                .then(|| codex_requested_service_tier_label(&options).to_owned()),
        );
        let first = record.turns.last_mut().expect("first turn");
        first.acp_launch = acp_launch;
        first.requested_effort = requested_effort(harness, &options);
        tab.session_id = record.id;
        tab.turn_generation = original.turn_generation;
        tab.pending_first_send = Some(PendingFirstSend::capture(original, input));
        let opencode_warning_emitted = record.opencode_warning_emitted();
        let launch = begin_codex_session_turn(
            tab_id,
            &mut tab,
            options,
            Some(turn_index),
            Some(self.live_acp_usage.clone()),
            opencode_warning_emitted,
            None,
        );
        if harness == InteractiveHarness::Antigravity {
            self.model_catalog
                .preview_antigravity_selection(&mut tab.active_quota_model, &mut None);
        }
        let owner = replacement.as_ref().map(|(origin, _)| origin.session_id);
        let app_tx = app_tx.clone();
        self.persist_chat_attempt(record, owner, move |app, success| {
            if !success {
                app.discard_background_draft_tab(tab_id);
                return;
            }
            let new_session_id = tab.session_id;
            *app.codex_session_tab_mut_by_id(tab_id).unwrap() = tab;
            composer.clear_submitted_prompt_and_attachments();
            composer.slash_completion = None;
            composer.file_completion = None;
            composer.reset_caret_blink();
            app.reset_file_mention_candidate_refresh_session();
            if active_context {
                if let Some((id, _)) = &mut app.chat_composer {
                    *id = new_session_id;
                }
                app.composer = composer;
            } else {
                app.chat_drafts.insert(new_session_id, composer);
            }
            if let Some((origin, recovery)) = replacement {
                app.finish_plan_replacement(origin, tab_id, recovery);
            }
            app.status_message = Some(format!("{} session started", harness.label()));
            #[cfg(test)]
            if let Some(launches) = &mut app.captured_chat_launches {
                launches.push(launch.options);
                return;
            }
            spawn_codex_session_turn(launch, app_tx.clone());
        })
    }

    pub(super) fn submit_ask_turn(
        &mut self,
        key: AskKey,
        tab_id: u64,
        mut options: InteractiveLaunchOptions,
        fresh: bool,
        plan_composer: Option<&ComposerState>,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
    ) -> Result<()> {
        anyhow::ensure!(self.owns_workspace(), "Passive TUI cannot submit a reply");
        anyhow::ensure!(
            options.preset != InteractivePreset::Review
                && options.review.is_none()
                && !options.compact,
            "Unsupported Ask command"
        );
        let store = key.store(&self.state_dir)?;
        let Some(MainTabKind::CodexSession(tab)) = self.tab_by_id(tab_id).map(|t| &t.kind) else {
            bail!("Ask tab missing")
        };
        let id = tab.session_id;
        let running = tab.status.is_running();
        anyhow::ensure!(
            !fresh || (tab.harness == InteractiveHarness::Claude && !running),
            "Start a fresh Claude Code Ask only when the previous reply has stopped"
        );
        anyhow::ensure!(
            !running || !tab.cancellation_token.is_cancelled(),
            "Still stopping the previous reply"
        );
        let lock = if running {
            None
        } else {
            Some(Arc::new(store.acquire_execution_lock()?))
        };
        let cwd = key.checkout(&self.state_dir, &tab.cwd)?;
        let saved = key
            .load(&self.state_dir)?
            .context("Missing Ask conversation")?;
        anyhow::ensure!(
            saved.id == id
                && saved.cwd == tab.cwd
                && saved.harness == tab.harness
                && saved.status.is_running() == running,
            "Ask reply state changed. Reopen after recovery."
        );
        let opencode_warning_emitted = saved.opencode_warning_emitted();
        let generation = tab.turn_generation.saturating_add(1);
        let harness = tab.harness;
        let owner = if !running
            && harness == InteractiveHarness::Codex
            && tab.codex_process_owner.is_none()
        {
            Some(
                CodexProcessPool::new()
                    .acquire_owner_with_environment(&cwd, tab.project_environment.clone())?,
            )
        } else {
            None
        };
        // Freeze missing defaults before persisting a queued or recovered reply.
        if tab.ask_role == HarnessRole::Explain && harness == InteractiveHarness::Codex {
            let settings = &mut options.harness_options;
            settings
                .codex_service_tier
                .get_or_insert_with(|| self.composer_role_speed_for(tab.ask_role));
            settings.effort.get_or_insert_with(|| {
                crate::harness_config::codex_default_effort_for_role(tab.ask_role).to_owned()
            });
        }
        if harness == InteractiveHarness::Copilot
            && options.skill_source.is_none()
            && let Some(skill) = options.skill.as_deref()
        {
            let registry = crate::skills::SkillRegistry::copilot(&cwd)?;
            options.skill_source =
                Some(crate::skills::PinnedSkillSource::resolve(&registry, skill)?);
        }
        options.submitted = Some(false);
        let replay = options.clone();
        let (options, _) =
            catalog_interactive_launch_options_from_snapshot(&cwd, options, saved.prompt_snapshot)?;
        let input = plan_composer
            .unwrap_or(&self.composer)
            .snapshot_input(self.correction_count(id));
        let update = self
            .update_interactive_session(id, |r| {
                let index = r.push_pending_turn_with_implement_from_plan(
                    options.harness_options.model.clone(),
                    (harness == InteractiveHarness::Codex)
                        .then(|| codex_requested_service_tier_label(&options).to_owned()),
                    plan_composer.is_some(),
                );
                r.turns.last_mut().expect("Ask turn").requested_effort =
                    requested_effort(harness, &options);
                if harness == InteractiveHarness::OpenCode {
                    r.agent_selection.clone_from(&options.agent_selection);
                }
                let ask = r.ask.as_mut().expect("Ask record");
                let speed = ask.settings.codex_service_tier;
                ask.settings = options.harness_options.clone();
                ask.settings.approval_policy = None;
                ask.settings.codex_sandbox = None;
                ask.settings.opencode_agent = None;
                ask.settings.codex_service_tier = speed;
                ask.launches.insert(index, replay);
                if !running {
                    r.mark_running(None, options.image_attachments.clone());
                    r.mark_turn_running(Some(index), generation);
                }
                index
            })
            .context("Missing saved Ask session")?;
        update.persistence?;
        let index = update.result;
        let live_usage_store = self.live_acp_usage.clone();
        let tab = self
            .codex_session_tab_mut_by_id(tab_id)
            .context("Ask tab missing")?;
        if running {
            tab.queued_turns
                .push_back_with_turn_index(options, Some(index))
                .input = Some(input);
            self.status_message = Some("Queued Ask follow-up".into());
        } else {
            tab.pending_first_send = Some(PendingFirstSend::capture(tab.clone(), input));
            tab.ask_lock = lock;
            if owner.is_some() {
                tab.codex_process_owner = owner;
            }
            tab.output_buffer = shared_codex_session_output_buffer(
                tab_id,
                ask_turn_paths(&key.dir(&tab.state_dir), index).markdown,
                app_tx.clone(),
            );
            let mut launch = begin_codex_session_turn(
                tab_id,
                tab,
                options,
                Some(index),
                Some(live_usage_store),
                opencode_warning_emitted,
                None,
            );
            launch.fresh_ask = fresh;
            #[cfg(test)]
            if let Some(launches) = &mut self.captured_chat_launches {
                launches.push(launch.options);
                return Ok(());
            }
            spawn_codex_session_turn(launch, app_tx.clone());
        }
        Ok(())
    }

    #[cfg(test)]
    pub(super) fn handle_codex_session_event(&mut self, tab_id: u64, event: CodexSessionEvent) {
        let turn_generation = self
            .tab_by_id(tab_id)
            .and_then(|tab| match &tab.kind {
                MainTabKind::CodexSession(tab) => tab.active_turn_generation,
                _ => None,
            })
            .unwrap_or(0);
        self.handle_codex_session_event_with_sender(tab_id, turn_generation, event, None);
    }

    pub(super) fn handle_codex_session_event_with_sender(
        &mut self,
        tab_id: u64,
        turn_generation: u64,
        event: CodexSessionEvent,
        app_tx: Option<&mpsc::UnboundedSender<TuiMessage>>,
    ) {
        if let CodexSessionEvent::MusePromptReady { persisted } = event {
            let state = self.tab_by_id(tab_id).and_then(|tab| match &tab.kind {
                MainTabKind::CodexSession(tab) => {
                    Some((tab.active_turn_generation, tab.cancellation_token.clone()))
                }
                _ => None,
            });
            let result = match state {
                None => Err(anyhow::anyhow!("Muse session closed")),
                Some((active, _)) if active != Some(turn_generation) => {
                    Err(anyhow::anyhow!("Muse prompt generation changed"))
                }
                Some((_, token)) if token.is_cancelled() => {
                    Err(anyhow::anyhow!("Muse submission cancelled"))
                }
                Some(_) => {
                    self.drain_codex_session_output_buffer(tab_id);
                    Ok(())
                }
            };
            let _ = persisted.send(result);
            return;
        }
        if matches!(
            event,
            CodexSessionEvent::OpenCodeHostStarted { .. }
                | CodexSessionEvent::OpenCodeBackgroundState { .. }
                | CodexSessionEvent::OpenCodeBackground { .. }
                | CodexSessionEvent::OpenCodeBackgroundQuestion { .. }
                | CodexSessionEvent::OpenCodeSteerDelivery { .. }
                | CodexSessionEvent::OpenCodePostureSwitch { .. }
        ) {
            self.handle_opencode_background_event(tab_id, event);
            return;
        }
        if matches!(
            event,
            CodexSessionEvent::Finished { .. }
                | CodexSessionEvent::EmptyReview
                | CodexSessionEvent::Stopped
                | CodexSessionEvent::Failed { .. }
                | CodexSessionEvent::UserQuestion { .. }
        ) {
            self.drain_codex_session_output_buffer(tab_id);
        }
        let Some(tab) = self.codex_session_tab_mut_by_id(tab_id) else {
            return;
        };
        // Persistent-host background events are not tied to a
        // Forgra-owned turn generation: activity projections,
        // worker registration, and background questions arrive
        // while no turn is active.
        let muse_background_event = matches!(
            event,
            CodexSessionEvent::MuseBackgroundActivity(_)
                | CodexSessionEvent::MuseBackgroundQuestion { .. }
                | CodexSessionEvent::MuseBackgroundQuestionUnavailable { .. }
        ) || (tab.harness == InteractiveHarness::Muse
            && tab.active_turn_generation.is_none()
            && matches!(
                event,
                CodexSessionEvent::UserQuestion { .. }
                    | CodexSessionEvent::MuseWorkerRegistered { .. }
                    | CodexSessionEvent::AutoAnsweredQuestion { .. }
            ));
        if tab.active_turn_generation != Some(turn_generation)
            && !muse_background_event
            && !matches!(event, CodexSessionEvent::AutoAnsweredQuestion { .. })
        {
            return;
        }
        let event = if tab.cancellation_token.is_cancelled() {
            match event {
                CodexSessionEvent::Finished { .. }
                | CodexSessionEvent::EmptyReview
                | CodexSessionEvent::Failed { .. } => CodexSessionEvent::Stopped,
                CodexSessionEvent::UserQuestion { .. } => return,
                event => event,
            }
        } else {
            event
        };
        let terminal = matches!(
            &event,
            CodexSessionEvent::Finished { .. }
                | CodexSessionEvent::EmptyReview
                | CodexSessionEvent::Stopped
                | CodexSessionEvent::SteeredIntoBackground
                | CodexSessionEvent::Failed { .. }
        );
        if terminal {
            close_pending_acp_exchange(tab);
        }
        let mut clear_transcript_selection = false;
        let harness = tab.harness.label();
        let opencode_turn = tab.harness == InteractiveHarness::OpenCode;
        match event {
            CodexSessionEvent::Delivery {
                session,
                id,
                status,
                saved,
            } => {
                let _ = saved.send(self.record_delivery(tab_id, session, id, status));
            }
            CodexSessionEvent::ActiveTools(count) => tab.active_tools = count,
            CodexSessionEvent::MuseWorkerRegistered { worker, snapshot } => {
                let background_active = snapshot
                    .lock()
                    .map(|snap| snap.background_active)
                    .unwrap_or(false);
                tab.muse_background_active = background_active;
                if background_active
                    && tab.active_turn_generation.is_none()
                    && !matches!(tab.status, CodexSessionStatus::Failed(_))
                {
                    tab.status = CodexSessionStatus::Running;
                }
                tab.muse_worker = Some(worker);
                tab.muse_snapshot = Some(snapshot);
            }
            CodexSessionEvent::MuseBackgroundActivity(active) => {
                tab.muse_background_active = active;
                if tab.active_turn_generation.is_none()
                    && !matches!(tab.status, CodexSessionStatus::Failed(_))
                {
                    tab.status = if active || tab.pending_question.is_some() {
                        CodexSessionStatus::Running
                    } else {
                        CodexSessionStatus::Idle
                    };
                }
            }
            CodexSessionEvent::MuseBackgroundQuestion {
                identity,
                epoch,
                restored_indices,
                explain,
                question,
                options,
                kind,
                answer_sender,
            } => {
                if tab
                    .muse_snapshot
                    .as_ref()
                    .and_then(|snapshot| snapshot.lock().ok().map(|snap| snap.epoch))
                    .is_some_and(|current| current != 0 && current != epoch)
                {
                    return;
                }
                let generation = musebackground_question_generation(epoch);
                let key = UserQuestionKey::codex_session(tab_id, generation);
                let previous_generation = tab
                    .pending_question_generation
                    .filter(|previous| *previous != generation);
                tab.pending_question = Some(CodexSessionPendingQuestion {
                    restored_indices,
                    explain,
                    question,
                    options,
                    kind,
                    answer_sender,
                });
                tab.pending_question_generation = Some(generation);
                tab.muse_question_identity = Some(identity);
                tab.muse_question_epoch = Some(epoch);
                tab.muse_question_unavailable = false;
                tab.status = CodexSessionStatus::Running;
                self.clear_codex_session_question_dialog_state(&key);
                if let Some(previous) = previous_generation {
                    self.clear_codex_session_question_dialog_state(
                        &UserQuestionKey::codex_session(tab_id, previous),
                    );
                }
                self.status_message = Some(format!("{harness} is waiting for input"));
            }
            CodexSessionEvent::MuseBackgroundQuestionUnavailable { identity, epoch } => {
                if tab.muse_question_identity.as_deref() == Some(identity.as_str())
                    && tab.muse_question_epoch == Some(epoch)
                {
                    tab.muse_question_unavailable = true;
                    self.status_message = Some(
                        "Muse host unavailable: lost while waiting for input. Reconnect by submitting a prompt, cancel the interrupted turn, or use /fresh."
                            .into(),
                    );
                }
            }
            CodexSessionEvent::OpenCodeStartupNotice(notice) => {
                let before = codex_session_retention_marker(tab);
                if tab.ask.is_some() {
                    // Ask replay counts every non-prompt record in the reply,
                    // including setup notices, when positioning corrections.
                    tab.turn_body_bytes += notice.body().len().max(1);
                    append_codex_session_semantic_event(tab, notice);
                } else {
                    acp_chat::insert_prompt_notice(tab, notice);
                }
                clear_transcript_selection =
                    tab.history.is_none() && codex_session_retention_marker(tab) != before;
            }
            CodexSessionEvent::Progress(update) => {
                let reset = matches!(update, crate::agent_progress::Update::Reset);
                if reset || matches!(update, crate::agent_progress::Update::AnswerContinuation) {
                    tab.active_tools = 0;
                }
                tab.progress.apply(update);
                if reset
                    && tab.harness == InteractiveHarness::OpenCode
                    && let Some(context) = tab
                        .acp_settings
                        .as_ref()
                        .and_then(crate::acp::Session::opencode_progress_context)
                {
                    tab.progress.context = Some(context);
                }
                return;
            }
            CodexSessionEvent::AskOpened {
                thread_id,
                notice,
                persisted,
            } => {
                let id = tab.session_id;
                let index = tab.active_turn_index.expect("Running Ask reply");
                if let Some(message) = notice.as_ref() {
                    let event = crate::artifacts::TranscriptEvent::agent(format!("{message}\n\n"));
                    if opencode_turn {
                        acp_chat::insert_prompt_notice(tab, event);
                    } else {
                        append_codex_session_semantic_event(tab, event);
                    }
                    self.status_message = Some(message.clone());
                }
                let result = self
                    .update_interactive_session(id, |r| {
                        let ask = r.ask.as_mut().expect("Ask record");
                        ask.thread_id = Some(thread_id.clone());
                        if let Some(message) = notice {
                            ask.first_turn = index;
                            ask.notices.insert(index, message);
                        }
                    })
                    .context("Missing Ask session")
                    .and_then(|u| u.persistence);
                if result.is_ok()
                    && let Some(tab) = self.codex_session_tab_mut_by_id(tab_id)
                {
                    tab.thread_id = Some(thread_id);
                }
                let _ = persisted.send(result);
            }
            CodexSessionEvent::PromptSent => {
                let id = tab.session_id;
                let index = tab.active_turn_index;
                let pending = tab.pending_first_send.take();
                let cancel = tab.cancellation_token.clone();
                let mark_submitted = |record: &mut InteractiveSessionRecord| {
                    if let Some(ask) = &mut record.ask {
                        if let Some(launch) = index.and_then(|i| ask.launches.get_mut(&i)) {
                            launch.submitted = Some(true);
                        }
                    } else if let Some(launch) = record
                        .turns
                        .iter_mut()
                        .find(|turn| Some(turn.index) == index)
                        .and_then(|turn| turn.acp_launch.as_mut())
                    {
                        launch.submitted = Some(true);
                        if !launch.compact && !launch.provider_command {
                            record.pending_handoff = None;
                        }
                    }
                };
                if let Some(update) = self.update_interactive_session(id, mark_submitted)
                    && let Err(error) = update.persistence
                {
                    cancel.cancel();
                    // Keep the observed send for the terminal persistence attempt.
                    if let Some(record) = self.interactive_sessions.iter_mut().find(|r| r.id == id)
                    {
                        mark_submitted(record);
                    }
                    self.invalidate_session_usage(id);
                    self.error_message = Some(format!("Cannot save submission: {error:#}"));
                }
                if let Some(pending) = pending {
                    self.finish_first_send(id, *pending);
                }
            }
            CodexSessionEvent::MuseOpened(id) => {
                tab.thread_id = Some(id);
            }
            CodexSessionEvent::MusePromptReady { .. } => unreachable!("handled above"),
            CodexSessionEvent::AcpLaunchStarted(persisted) => {
                let id = tab.session_id;
                let index = tab.active_turn_index;
                let result = self
                    .update_interactive_session(id, |record| {
                        record.mark_turn_running(index, turn_generation);
                    })
                    .context("Missing interactive session")
                    .and_then(|update| update.persistence);
                let _ = persisted.send(result);
            }
            CodexSessionEvent::AcpOpened { session } => {
                if tab.ask.is_none() {
                    tab.thread_id = Some(session.session_id.clone());
                }
                if let Some(model) = session
                    .model_label(None)
                    .filter(|m| !m.is_empty() && !m.eq_ignore_ascii_case("auto"))
                {
                    tab.active_quota_model = Some(model.to_owned());
                }
                let learned = (tab.harness.is_acp()
                    && tab.harness != InteractiveHarness::Antigravity)
                    .then(|| session.clone());
                tab.acp_settings = Some(session);
                tab.acp_settings_live = true;
                if let Some(session) = learned {
                    self.model_catalog.learn_acp_session(&session);
                }
            }
            CodexSessionEvent::Approval(approval) => {
                let session_id = tab.session_id;
                let index = tab.active_turn_index;
                self.update_interactive_session(session_id, |record| {
                    if let Some(turn) = record.turns.iter_mut().find(|t| Some(t.index) == index)
                        && !turn.status.is_terminal()
                        && turn
                            .turn_generation
                            .is_none_or(|generation| generation == turn_generation)
                    {
                        // Approval can arrive before the provider's Started event.
                        turn.turn_generation = Some(turn_generation);
                        turn.approval = Some(approval);
                    }
                });
            }
            CodexSessionEvent::Started {
                owner,
                persisted,
                thread_id,
                requested_service_tier,
                effective_service_tier,
            } => {
                let session_id = tab.session_id;
                let turn_index = tab.active_turn_index;
                if let Some(owner) = owner {
                    tab.codex_process_owner = Some(owner);
                }
                if tab.ask.is_none() {
                    tab.thread_id = Some(thread_id.clone());
                }
                tab.status = CodexSessionStatus::Running;
                let result = self
                    .update_interactive_session(session_id, |record| {
                        record.mark_turn_running(turn_index, turn_generation);
                        record.update_turn_service_tiers(
                            turn_index,
                            Some(requested_service_tier),
                            effective_service_tier,
                        );
                        if let Some(launch) = record
                            .turns
                            .iter_mut()
                            .find(|t| Some(t.index) == turn_index)
                            .and_then(|t| t.acp_launch.as_mut())
                        {
                            launch.native_thread = Some(thread_id.clone());
                        }
                        if let Some(ask) = &mut record.ask
                            && let Some(launch) =
                                turn_index.and_then(|index| ask.launches.get_mut(&index))
                        {
                            launch.native_thread = Some(thread_id);
                        }
                    })
                    .context("Missing interactive session")
                    .and_then(|update| update.persistence);
                let _ = persisted.send(result);
            }
            CodexSessionEvent::ServiceTierUpdated {
                effective_service_tier,
            } => {
                let session_id = tab.session_id;
                let turn_index = tab.active_turn_index;
                self.mark_interactive_session_turn_service_tiers(
                    session_id,
                    turn_index,
                    None,
                    Some(effective_service_tier),
                );
            }
            CodexSessionEvent::UsageUpdated {
                usage,
                request_usage,
                persisted,
            } => {
                let session_id = tab.session_id;
                let turn_index = tab.active_turn_index;
                let saved = self.mark_interactive_session_turn_usage(
                    session_id,
                    turn_index,
                    usage,
                    request_usage,
                );
                if let Some(persisted) = persisted {
                    let _ = persisted.send(saved);
                }
            }
            CodexSessionEvent::Output { chunk } => {
                let before = codex_session_retention_marker(tab);
                append_codex_session_chunk(tab, &chunk);
                clear_transcript_selection =
                    tab.history.is_none() && codex_session_retention_marker(tab) != before;
            }
            CodexSessionEvent::AutoAnsweredQuestion { answer } => {
                self.status_message = Some(format!("{harness} auto-answered question: {answer}"));
            }
            CodexSessionEvent::AutoAnsweredTranscript { event } => {
                let event = *event;
                let result = CodexSessionLogWriter::open(&CodexSessionLogPaths {
                    markdown: tab.active_markdown_path(),
                    jsonl: tab.jsonl_log_path.clone(),
                })
                .and_then(|mut writer| {
                    writer.write_semantic_event(&event)?;
                    Ok(writer.flush()?)
                });
                if let Err(err) = result {
                    self.status_message = Some(format!("Saving question failed: {err}"));
                    return;
                }
                tab.turn_body_bytes += event.body().len().max(1);
                append_codex_session_semantic_event(tab, event);
            }
            CodexSessionEvent::UserQuestion {
                restored_indices,
                explain,
                question,
                options,
                kind,
                answer_sender,
            } => {
                let key = UserQuestionKey::codex_session(tab_id, turn_generation);
                let mut explain = explain;
                if kind.is_acp_question()
                    || kind == HarnessQuestionKind::AcpForm
                    || matches!(kind, HarnessQuestionKind::MuseInput { .. })
                {
                    let id = explain.get_or_insert_with(|| {
                        let mut id = crate::user_questions::ExplainIdentity::new(false);
                        id.secret = true;
                        id
                    });
                    let event = crate::user_questions::exchange(id, &question, None, false);
                    let result = CodexSessionLogWriter::open(&CodexSessionLogPaths {
                        markdown: tab.active_markdown_path(),
                        jsonl: tab.jsonl_log_path.clone(),
                    })
                    .and_then(|mut writer| {
                        writer.write_semantic_event(&event)?;
                        Ok(writer.flush()?)
                    });
                    if let Err(err) = result {
                        self.status_message = Some(format!("Saving question failed: {err}"));
                        return;
                    }
                    tab.turn_body_bytes += event.body().len().max(1);
                    append_codex_session_semantic_event(tab, event);
                }
                tab.pending_question = Some(CodexSessionPendingQuestion {
                    restored_indices,
                    explain,
                    question,
                    options,
                    kind,
                    answer_sender,
                });
                tab.pending_question_generation =
                    tab.active_turn_generation.or(Some(turn_generation));
                tab.status = CodexSessionStatus::Running;
                self.clear_codex_session_question_dialog_state(&key);
                self.status_message = Some(format!("{harness} session is waiting for input"));
            }
            CodexSessionEvent::Finished { proposal, terminal } => {
                let turn_index = terminal.turn_index;
                let key = UserQuestionKey::codex_session(tab_id, turn_generation);
                let session_id = tab.session_id;
                if terminal.session_id != session_id
                    || terminal.turn_generation != turn_generation
                    || tab.active_turn_index != Some(turn_index)
                {
                    self.error_message = Some("ignored mismatched terminal turn index".into());
                    return;
                }
                if let Err(error) = self.resolve_steering(tab_id, session_id) {
                    self.error_message = Some(format!("Saving steering failed: {error:#}"));
                    if let Some(tab) = self.codex_session_tab_mut_by_id(tab_id) {
                        fail_active_codex_session_turn(tab, "Saving steering failed");
                        self.recover_queued_inputs(tab_id);
                    }
                    self.mark_interactive_session_failed(session_id);
                    self.clear_codex_session_question_dialog_state(&key);
                    return;
                }
                let tab = self.codex_session_tab_mut_by_id(tab_id).unwrap();
                let continuation = app_tx.filter(|_| !tab.queued_turns.is_empty()).map(|_| {
                    let next_options = &tab.queued_turns[0];
                    let session_title = if next_options.compact {
                        String::new()
                    } else {
                        interactive_session_title(tab.harness, next_options)
                    };
                    let session_attachments = next_options.image_attachments.clone();
                    (tab_id, session_title, session_attachments)
                });
                let terminal_update =
                    self.mark_interactive_session_turn_finished(*terminal, continuation);
                match terminal_update {
                    Ok(true) => {}
                    Ok(false) => {
                        if let Some(tab) = self.codex_session_tab_mut_by_id(tab_id) {
                            finish_active_codex_session_turn(tab);
                        }
                        self.clear_codex_session_question_dialog_state(&key);
                        self.error_message =
                            Some("ignored stale or mismatched Codex terminal result".to_owned());
                        return;
                    }
                    Err(error) => {
                        let error =
                            format!("persisting Codex terminal session update failed: {error:#}");
                        if let Some(tab) = self.codex_session_tab_mut_by_id(tab_id) {
                            fail_active_codex_session_turn(tab, &error);
                            self.recover_queued_inputs(tab_id);
                        }
                        self.clear_codex_session_question_dialog_state(&key);
                        self.error_message = Some(error);
                        return;
                    }
                }
                let opencode_warning_emitted = self
                    .interactive_sessions
                    .iter()
                    .find(|record| record.id == session_id)
                    .is_some_and(|record| record.opencode_warning_emitted());
                let live_usage_store = self.live_acp_usage.clone();
                let next_turn = self.codex_session_tab_mut_by_id(tab_id).and_then(|tab| {
                    if !tab.detached_by_clear
                        && tab.queued_turns.is_empty()
                        && !tab.cancellation_token.is_cancelled()
                        && tab.active_options.as_ref().is_some_and(is_plan_request)
                    {
                        tab.proposal = proposal
                            .filter(|p| !p.trim().is_empty())
                            .map(|p| super::shell::PlanProposal::new(turn_generation, p));
                    }
                    finish_active_codex_session_turn(tab);
                    app_tx.and_then(|_| {
                        prepare_next_queued_codex_session_turn_with_store(
                            tab_id,
                            tab,
                            Some(live_usage_store),
                            opencode_warning_emitted,
                        )
                    })
                });
                self.clear_codex_session_question_dialog_state(&key);
                if let (Some(app_tx), Some(next_turn)) = (app_tx, next_turn) {
                    self.status_message = Some(format!("started queued {harness} prompt"));
                    spawn_codex_session_turn(next_turn, app_tx.clone());
                } else {
                    self.request_reply(tab_id, app_tx);
                    self.status_message = Some(format!("{harness} session finished"));
                }
            }
            CodexSessionEvent::EmptyReview => {
                let session_id = tab.session_id;
                let first = tab
                    .pending_first_send
                    .as_ref()
                    .is_some_and(|p| p.draft.is_draft || p.linked.is_some());
                let queued = !tab.queued_turns.is_empty();
                finish_active_codex_session_turn(tab);
                self.update_interactive_session(session_id, |record| {
                    record.mark_terminal(InteractiveSessionStatus::Completed);
                    record.empty_review = first;
                    record.suppress_reply = true;
                });
                self.recover_queued_inputs(tab_id);
                if let Some(pending) = self
                    .codex_session_tab_mut_by_id(tab_id)
                    .and_then(|tab| tab.pending_first_send.take())
                {
                    if first {
                        let draft = self.new_chat_draft(
                            tab_id,
                            pending.draft.harness,
                            pending.draft.cwd.clone(),
                        );
                        self.restore_chat_tab(
                            tab_id,
                            session_id,
                            draft,
                            move |app, composer_id| {
                                app.finish_first_send(composer_id, *pending);
                            },
                        );
                    } else {
                        self.finish_first_send(session_id, *pending);
                    }
                }
                self.interactive_sessions.retain(|r| {
                    if r.empty_review {
                        self.interactive_session_usage_cache
                            .retain(|(id, _), _| *id != r.id);
                    }
                    !r.empty_review
                });
                self.status_message = Some(
                    if queued {
                        "No changes to review. Recover unsent messages with Ctrl+R"
                    } else {
                        "No changes to review"
                    }
                    .into(),
                );
            }
            CodexSessionEvent::SteeredIntoBackground => {
                let session_id = tab.session_id;
                let pending = tab.pending_first_send.take();
                // The worker accepted this message inside a background turn,
                // so it never emitted a user-owned prompt marker. Drop the
                // provisional row shown while the prompt was dispatched.
                let marker = format!("codex-turn:{turn_generation}");
                let before = tab.semantic_transcript.len();
                tab.semantic_transcript
                    .retain(|event| event.item_id() != Some(marker.as_str()));
                if tab.semantic_transcript.len() != before {
                    tab.semantic_transcript_version =
                        tab.semantic_transcript_version.wrapping_add(1);
                }
                finish_active_codex_session_turn(tab);
                self.update_interactive_session(session_id, |record| {
                    // The provider accepted this message inside its background
                    // turn, so no user-owned turn or reply marker exists.
                    record
                        .turns
                        .retain(|turn| turn.turn_generation != Some(turn_generation));
                    if record.turns.iter().all(|turn| {
                        !matches!(
                            turn.status,
                            InteractiveSessionTurnStatus::Pending
                                | InteractiveSessionTurnStatus::Running
                        )
                    }) {
                        record.status = InteractiveSessionStatus::Completed;
                        record.completed_at = Some(time::OffsetDateTime::now_utc());
                    }
                });
                if let Some(pending) = pending {
                    self.finish_first_send(session_id, *pending);
                }
                self.status_message = Some("Message steered into OpenCode background work".into());
            }
            CodexSessionEvent::Stopped => {
                let key = UserQuestionKey::codex_session(tab_id, turn_generation);
                let session_id = tab.session_id;
                if tab.ask.is_some() {
                    append_codex_session_failure(tab, "Reply stopped.");
                }
                stop_active_codex_session_turn(tab);
                self.mark_interactive_session_killed(session_id);
                self.status_message = Some(format!("{harness} turn stopped"));
                self.restore_failed_first_send(tab_id, session_id);
                self.clear_codex_session_question_dialog_state(&key);
            }
            CodexSessionEvent::OpenCodeHostStarted { .. }
            | CodexSessionEvent::OpenCodeBackgroundState { .. }
            | CodexSessionEvent::OpenCodeBackground { .. }
            | CodexSessionEvent::OpenCodeBackgroundQuestion { .. }
            | CodexSessionEvent::OpenCodeSteerDelivery { .. }
            | CodexSessionEvent::OpenCodePostureSwitch { .. } => {
                unreachable!("background host events are routed earlier")
            }
            CodexSessionEvent::Failed { error } => {
                let key = UserQuestionKey::codex_session(tab_id, turn_generation);
                let session_id = tab.session_id;
                fail_active_codex_session_turn(tab, &error);
                self.mark_interactive_session_failed(session_id);
                self.restore_failed_first_send(tab_id, session_id);
                self.clear_codex_session_question_dialog_state(&key);
                self.error_message = Some(error);
            }
        }
        if terminal {
            if opencode_turn {
                self.note_opencode_activity();
                let (bg_summary, unwatched) = match self.codex_session_tab_ref_by_id(tab_id) {
                    Some(tab) => (
                        tab.opencode_background
                            .has_active()
                            .then(|| tab.opencode_background.summary()),
                        self.pane_tree.pane_for_tab(tab_id).is_none()
                            && tab.opencode_host.is_some(),
                    ),
                    None => (None, false),
                };
                if unwatched {
                    if let Some(tab) = self.codex_session_tab_mut_by_id(tab_id)
                        && tab.harness == InteractiveHarness::OpenCode
                    {
                        acp_chat_host::close_opencode_host(tab);
                    }
                    self.status_message = Some(if let Some(summary) = bg_summary {
                        format!(
                            "OpenCode background work stopped ({summary}) because the tab was closed."
                        )
                    } else {
                        "OpenCode host stopped because the tab was closed.".into()
                    });
                } else if let Some(summary) = bg_summary {
                    self.status_message = Some(format!(
                        "OpenCode background work continues ({summary}). Use Stop background to stop it."
                    ));
                }
            }
            if self.runtime_tx.is_some()
                && let Some(MainTabKind::CodexSession(tab)) =
                    self.tab_by_id(tab_id).map(|t| &t.kind)
                && tab.ask.is_some()
                && !tab.detached_by_clear
                && tab.active_turn_generation.is_none()
                && let Some(turns) = self
                    .interactive_sessions
                    .iter()
                    .find(|r| r.id == tab.session_id)
                    .map(|r| r.turns.len())
                && turns > 0
                && let Some(tab) = self.codex_session_tab_mut_by_id(tab_id)
            {
                tab.ask_boundary = None;
                tab.pending_history = Some((turns as u64, tab.semantic_transcript_version));
                self.request_chat_history(tab_id, false);
            }
            self.release_saved_chat(tab_id);
        }
        if clear_transcript_selection {
            self.clear_codex_session_transcript_selection_for_tab(tab_id);
        }
    }

    pub(super) fn recover_queued_inputs(&mut self, tab_id: u64) {
        let Some(tab) = self.codex_session_tab_mut_by_id(tab_id) else {
            return;
        };
        let id = tab.session_id;
        let queued = std::mem::take(&mut tab.queued_turns.turns);
        if let Some(state) = self.chat_input_mut(id) {
            let count = state.failed_inputs.len();
            state
                .failed_inputs
                .extend(queued.into_iter().filter_map(|turn| turn.input));
            if state.failed_inputs.len() > count {
                self.status_message = Some("Recover unsent messages with Ctrl+R".into());
            }
        }
    }

    fn restore_chat_tab(
        &mut self,
        tab_id: u64,
        id: Uuid,
        mut draft: CodexSessionTab,
        done: impl FnOnce(&mut Self, Uuid) + Send + Sync + 'static,
    ) {
        let new = draft.session_id;
        let cwd = draft.cwd.clone();
        let restore = move |app: &mut TuiApp, success: bool| {
            if !success {
                // Keep the lease accessible through the current tab.
                draft.session_id = id;
            }
            let tab = app.codex_session_tab_mut_by_id(tab_id).unwrap();
            let generation = tab.turn_generation;
            // A previous turn's refresh can finish while OpenCode is starting.
            // Never restore a request whose result has already been consumed.
            let refresh_history = draft.harness == InteractiveHarness::OpenCode
                && draft.session_id == id
                && draft.ask.is_none()
                && draft.history_request.is_some()
                && draft.history_request != tab.history_request;
            draft.reply = None;
            draft.reply_request = None;
            *tab = draft;
            tab.turn_generation = generation;
            let draft_id = tab.session_id;
            if refresh_history {
                tab.history_request = None;
                app.request_chat_history(tab_id, false);
            }
            if let Some((active, _)) = &mut app.chat_composer
                && *active == id
            {
                *active = draft_id;
            } else if let Some(state) = app.chat_drafts.remove(&id) {
                app.chat_drafts.insert(draft_id, state);
            }
            done(app, draft_id);
        };
        if new == id {
            restore(self, true);
        } else {
            self.replace_chat_lease(id, new, cwd, None, restore);
        }
    }

    fn restore_failed_first_send(&mut self, tab_id: u64, id: Uuid) {
        self.recover_queued_inputs(tab_id);
        // Catch-up replies were written before the failed send. Keep their
        // durable live events when the captured draft replaces the tab.
        let catch_up =
            self.codex_session_tab_ref_by_id(tab_id)
                .map(|tab| {
                    tab.semantic_transcript
                        .iter()
                        .chain(
                            tab.history
                                .as_ref()
                                .into_iter()
                                .flat_map(|(_, history)| history.events.iter()),
                        )
                        .filter(|event| {
                            event.item_id().is_some_and(|key| {
                                key.starts_with(crate::muse::BACKGROUND_KEY_PREFIX)
                            }) || crate::tui::image_history::reference(event).is_some()
                        })
                        .cloned()
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
        let current_opencode = self
            .codex_session_tab_ref_by_id(tab_id)
            .filter(|tab| tab.harness == InteractiveHarness::OpenCode && tab.ask.is_none())
            .map(|tab| {
                let events = tab
                    .semantic_transcript
                    .iter()
                    .chain(
                        tab.history
                            .as_ref()
                            .into_iter()
                            .flat_map(|(_, history)| history.events.iter()),
                    )
                    .filter(|event| {
                        matches!(
                            event,
                            crate::artifacts::TranscriptEvent::ToolOutput {
                                method: Some(method),
                                ..
                            } if method == "opencode/background" || method == "forgra/steer"
                        )
                    })
                    .cloned()
                    .collect::<Vec<_>>();
                (
                    tab.session_id,
                    tab.opencode_host.clone(),
                    tab.opencode_closed_generation,
                    tab.opencode_background.clone(),
                    tab.acp_settings.clone(),
                    events,
                )
            });
        let Some(mut pending) = self
            .codex_session_tab_mut_by_id(tab_id)
            .and_then(|tab| tab.pending_first_send.take())
        else {
            return;
        };
        // Cancellation and dispatch race across threads. Only one may claim the input.
        if pending.dispatch_claimed.swap(true, Ordering::AcqRel) {
            self.status_message =
                Some("Delivery uncertain. Check the conversation before retrying.".into());
            return;
        }
        // Dispatch can fail because authorization changed after submission.
        // Recheck the restored draft on the next idle frame.
        self.permission_previews.invalidate();
        // After /clear or a lease transfer the source is no longer the retry target.
        let cleared = pending.cleared;
        if cleared && pending.linked.is_some() {
            pending.draft =
                self.new_chat_draft(tab_id, pending.draft.harness, pending.draft.cwd.clone());
        }
        let detached = cleared || self.in_chat_tree(id);
        let PendingFirstSend {
            mut draft,
            input,
            linked,
            ..
        } = *pending;
        if let Some((session_id, host, closed_generation, background, settings, events)) =
            current_opencode
            && session_id == draft.session_id
        {
            // OpenCode background work belongs to the chat, not to the
            // failed foreground draft. Keep its live host, dialogs and blocks.
            draft.opencode_host = host;
            draft.opencode_closed_generation = closed_generation;
            draft.opencode_background = background;
            if settings.is_some() {
                draft.acp_settings = settings;
            }
            for event in events {
                let Some(item) = event.item_id().map(str::to_owned) else {
                    continue;
                };
                match draft.semantic_transcript.update_rev_matching(
                    |candidate| candidate.item_id() == Some(item.as_str()),
                    |existing| {
                        if *existing != event {
                            *existing = event.clone();
                            true
                        } else {
                            false
                        }
                    },
                ) {
                    Some(true) => {
                        draft.semantic_transcript_version =
                            draft.semantic_transcript_version.wrapping_add(1);
                    }
                    Some(false) => {}
                    None => append_codex_session_semantic_event(&mut draft, event),
                }
            }
        }
        if draft.harness == InteractiveHarness::Muse {
            let mut seen = draft
                .semantic_transcript
                .iter()
                .chain(
                    draft
                        .history
                        .as_ref()
                        .into_iter()
                        .flat_map(|(_, history)| history.events.iter()),
                )
                .filter_map(|event| event.item_id().map(str::to_owned))
                .collect::<std::collections::HashSet<_>>();
            for event in catch_up {
                let Some(key) = event.item_id().map(str::to_owned) else {
                    continue;
                };
                if !seen.insert(key) {
                    continue;
                }
                append_codex_session_semantic_event(&mut draft, event);
            }
        }
        self.restore_chat_tab(tab_id, id, draft, move |app, draft_id| {
            let origin = linked
                .as_ref()
                .filter(|link| !detached && app.chat_input(link.origin).is_some())
                .map(|link| link.origin);
            let recipient = origin.unwrap_or(draft_id);
            let input = match linked {
                Some(link) if origin.is_none() || link.replay => {
                    link.into_recovery(origin.is_some())
                }
                _ => input,
            };
            if let Some(state) = app.chat_input_mut(recipient) {
                if state.has_chat_input() {
                    state.failed_inputs.push(input);
                    app.status_message = Some("Recover unsent message with Ctrl+R".into());
                } else {
                    state.restore_input(input);
                    app.show_recovered_review(recipient);
                }
            }
            if draft_id != id {
                if cleared {
                    app.failed_chat_drafts.insert(id, draft_id);
                } else if app.pane_tree.pane_for_tab(tab_id).is_none() {
                    // A running ACP tab can have been closed before startup failed.
                    let active = app.active_pane_tab_id();
                    app.pane_tree.insert_tab(app.active_pane_id, tab_id, None);
                    if active.is_some() {
                        app.pane_tree
                            .set_active_tab_for_pane(app.active_pane_id, active);
                    } else {
                        app.sync_context_from_active_tab();
                    }
                }
                app.detach_interactive_session_live_tab(id);
            }
        });
    }

    pub(super) fn chat_input(&self, id: Uuid) -> Option<&ComposerState> {
        if self
            .chat_composer
            .as_ref()
            .is_some_and(|(current, _)| *current == id)
        {
            Some(&self.composer)
        } else {
            self.chat_drafts.get(&id)
        }
    }

    pub(super) fn chat_input_mut(&mut self, id: Uuid) -> Option<&mut ComposerState> {
        if self
            .chat_composer
            .as_ref()
            .is_some_and(|(current, _)| *current == id)
        {
            Some(&mut self.composer)
        } else {
            self.chat_drafts.get_mut(&id)
        }
    }

    fn finish_first_send(&mut self, id: Uuid, pending: PendingFirstSend) {
        self.failed_chat_drafts
            .retain(|_, draft| *draft != pending.draft.session_id);
        if self.status_message.as_deref() == Some("Still sending") {
            self.status_message = None;
        }
        if pending.draft.ask.is_some() {
            if let Some(state) = self.chat_input_mut(id) {
                state.record_prompt_history(pending.input.prompt);
            }
            return;
        }
        let active = self
            .chat_composer
            .as_ref()
            .is_some_and(|(current, _)| *current == id);
        if !active {
            if let Some(state) = self.chat_input_mut(id) {
                state.record_prompt_history(pending.input.prompt.clone());
            }
            if let Some((_, dashboard)) = &mut self.chat_composer {
                dashboard.record_prompt_history(pending.input.prompt);
            } else {
                self.composer.record_prompt_history(pending.input.prompt);
            }
            self.persist_tui_state();
            return;
        }
        let ask = self.focused_ask().is_some();
        if let Some((_, dashboard)) = &mut self.chat_composer {
            dashboard.record_prompt_history(pending.input.prompt);
            if !ask {
                self.composer
                    .prompt_history
                    .clone_from(&dashboard.prompt_history);
            }
        } else {
            self.composer.record_prompt_history(pending.input.prompt);
        }
        self.persist_tui_state();
    }

    pub(super) fn drain_codex_session_output_buffer(&mut self, tab_id: u64) {
        use crate::artifacts::TranscriptEvent;

        let Some(buffer) = self.tab_by_id(tab_id).and_then(|tab| match &tab.kind {
            MainTabKind::CodexSession(tab) => Some(tab.output_buffer.clone()),
            _ => None,
        }) else {
            return;
        };
        for batch in drain_codex_session_output(&buffer).batches {
            let persisted = batch.boundary.filter(|_| self.runtime_tx.is_some());
            let folds = self
                .transcript_fold_states
                .get(&tab_id)
                .filter(|_| {
                    batch
                        .semantic_events
                        .iter()
                        .any(|e| acp_snapshot_id(e).is_some())
                })
                .cloned();
            let mut refresh_history = false;
            let mut clear_transcript_selection = false;
            {
                let Some(tab) = self.codex_session_tab_mut_by_id(tab_id) else {
                    return;
                };
                let chat_scoped_background = batch.turn_generation
                    == MUSE_BACKGROUND_TURN_GENERATION
                    && tab.harness == InteractiveHarness::Muse;
                if tab.active_turn_generation != Some(batch.turn_generation)
                    && !chat_scoped_background
                {
                    continue;
                }
                if !batch.output.is_empty() {
                    let before = codex_session_retention_marker(tab);
                    let chunk = String::from_utf8_lossy(&batch.output);
                    append_codex_session_chunk(tab, &chunk);
                    clear_transcript_selection |= codex_session_retention_marker(tab) != before;
                }
                tab.turn_body_bytes += batch.semantic_body_bytes;
                for mut event in batch.semantic_events {
                    if persisted.is_some() && !transcript_message(&event) {
                        // Cumulative ACP snapshots replace the saved call's
                        // details, so an expanded call needs the new body.
                        let expanded_snapshot = if let (Some(id), Some(folds), Some((_, history))) =
                            (acp_snapshot_id(&event), &folds, &tab.history)
                        {
                            history.events.iter().zip(&history.event_offsets).any(
                                |(saved, &offset)| {
                                    saved.item_id() == Some(id)
                                        && folds.is_expanded(FoldId::Call(offset))
                                },
                            )
                        } else {
                            false
                        };
                        // A folded update can leave an earlier assistant message
                        // as the last visible block. Keep new tools after it.
                        if !expanded_snapshot
                            && tab.semantic_transcript.is_empty()
                            && !tab.history.as_ref().is_some_and(|(_, history)| {
                                history
                                    .events
                                    .iter()
                                    .rfind(|event| transcript_message(event))
                                    .is_some_and(tasks::streamed_message)
                            })
                        {
                            tab.semantic_transcript_version =
                                tab.semantic_transcript_version.wrapping_add(1);
                            continue;
                        }
                        if !expanded_snapshot {
                            *event.body_mut() = String::new();
                        }
                        if let TranscriptEvent::ToolCall { params, .. } = &mut event {
                            *params = Value::Null;
                        }
                        if let Some(command) = event.command()
                            && command.len() > 4096
                        {
                            let prefix = command[..command.floor_char_boundary(4096)].to_owned();
                            event = event.with_command(Some(prefix));
                        }
                    }
                    let before = codex_session_retention_marker(tab);
                    append_codex_session_semantic_event(tab, event);
                    clear_transcript_selection |= codex_session_retention_marker(tab) != before;
                }
                clear_transcript_selection &= tab.history.is_none() && persisted.is_none();
                if let Some(boundary) = persisted {
                    let boundary = if tab.ask.is_some() {
                        let turn = tab.active_turn_index.unwrap_or_default();
                        tab.ask_boundary = Some((turn, boundary));
                        u64::from(turn)
                    } else {
                        boundary
                    };
                    tab.pending_history = Some((boundary, tab.semantic_transcript_version));
                    refresh_history = tab.history_request.is_none();
                }
            }
            if refresh_history {
                self.request_chat_history(tab_id, false);
            }
            if clear_transcript_selection {
                self.clear_codex_session_transcript_selection_for_tab(tab_id);
            }
        }
    }

    pub(super) fn render_codex_session_tab(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        tab_id: u64,
        pane_focused: bool,
    ) {
        let palette = self.palette;
        let icon_mode = self.icon_mode;
        let animation_frame = tui_running_status_frame();
        let embed_composer = self.focused_codex_session_embeds_composer()
            && self.active_pane_tab_id() == Some(tab_id);
        let stop_width = if embed_composer
            && let Some(MainTabKind::CodexSession(tab)) = self.tab_by_id(tab_id).map(|t| &t.kind)
            && matches!(
                codex_session_agent_state(tab),
                AgentSessionState::Working | AgentSessionState::WaitingForInput
            ) {
            let width = display_width(codex_session_stop_button_text(icon_mode));
            width.min(usize::from(area.width)) as u16
        } else {
            0
        };
        if embed_composer {
            self.prepare_plan();
        }
        let panel = embed_composer && self.plan_visible();
        let composer_height = if panel {
            6
        } else if embed_composer {
            dynamic_composer_height_for_area(
                &self.composer,
                ComposerMode::Interactive,
                area.width - stop_width,
                area.height,
                COMPOSER_CONTEXT_RESERVE_ROWS,
                3,
            )
        } else {
            0
        };
        let (session_area, composer_area) = if composer_height > 0 {
            let chunks = Layout::default()
                .direction(Direction::Vertical)
                .constraints([Constraint::Min(1), Constraint::Length(composer_height)])
                .split(area);
            (chunks[0], Some(chunks[1]))
        } else {
            (area, None)
        };
        if let Some(MainTabKind::CodexSession(tab)) = self.tab_by_id(tab_id).map(|t| &t.kind)
            && tab.history.is_none()
            && tab.semantic_overflow.dropped_events > 0
        {
            let start = tab.semantic_overflow.dropped_events;
            let previous = tab
                .render_cache
                .as_ref()
                .map(|cache| cache.header_lines.clone())
                .unwrap_or_default();
            let pending = tab.pending_fold_reveal.as_ref().map(|pending| pending.fold);
            let mut remapped_pending = pending;
            if let Some(state) = self.transcript_fold_states.get_mut(&tab_id) {
                remapped_pending = state.retain_from_with_pending(start, &previous, pending);
            }
            if let Some(old) = pending
                && remapped_pending != Some(old)
                && let Some(tab) = self.codex_session_tab_mut_by_id(tab_id)
            {
                match remapped_pending {
                    Some(fold) => {
                        if let Some(pending) = tab.pending_fold_reveal.as_mut() {
                            pending.fold = fold;
                        }
                    }
                    None => tab.pending_fold_reveal = None,
                }
            }
        }
        if let Some(MainTabKind::CodexSession(tab)) = self.tab_by_id(tab_id).map(|tab| &tab.kind) {
            let ended = matches!(tab.status, CodexSessionStatus::Failed(_))
                || (tab.turn_generation > 0
                    && tab.active_turn_generation.is_none()
                    && !tab.status.is_running());
            self.transcript_fold_states
                .entry(tab_id)
                .or_default()
                .turn_ended = ended;
        }
        let fold_state = self
            .transcript_fold_states
            .get(&tab_id)
            .cloned()
            .unwrap_or_default();
        let inner = inner_panel_rect(session_area);
        let markdown_options =
            Self::markdown_preview_options_for_area(session_area, self.icon_mode);
        let mut selection = self
            .codex_session_transcript_selection
            .as_ref()
            .filter(|selection| selection.tab_id == tab_id && selection.off_page.is_none())
            .map(|selection| selection.range());
        let Some((
            session_id,
            body,
            header_lines,
            scroll,
            row_count,
            version,
            paused,
            awaiting_history,
        )) = self
            .tabs
            .iter_mut()
            .find(|t| t.id == tab_id)
            .and_then(|t| match &mut t.kind {
                MainTabKind::CodexSession(tab) => Some(tab.as_mut()),
                _ => None,
            })
            .map(|tab| {
                let awaiting_history = tab.awaiting_validation();
                let scope = image_history::display::Scope::Session(tab.session_id, tab.ask);
                let expected_key = codex_session_render_cache_key(
                    tab,
                    &fold_state,
                    palette,
                    markdown_options,
                    inner.width,
                    icon_mode,
                    animation_frame,
                );
                let refresh = tab
                    .render_cache
                    .as_ref()
                    .is_some_and(|cache| !cache.body.images.current(&self.images, inner));
                let keep_while_reloading_catalog = refresh
                    && !awaiting_history
                    && tab.render_cache.as_ref().is_some_and(|cache| {
                        let key_matches = cache.key
                            == CodexSessionRenderCacheKey {
                                animation_frame: cache.key.animation_frame,
                                ..expected_key.clone()
                            };
                        !cache.placeholder
                            && !cache.catalog_pending
                            && key_matches
                            && cache.body.images.missing_catalog_only(&self.images, inner)
                    });
                if keep_while_reloading_catalog && let Some(cache) = tab.render_cache.as_ref() {
                    self.images.request_layout_catalog(&cache.body.images);
                }
                let effective_refresh = refresh && !keep_while_reloading_catalog;
                let previous = tab
                    .render_cache
                    .as_ref()
                    .filter(|cache| {
                        !awaiting_history
                            && !cache.placeholder
                            && !cache.catalog_pending
                            && !tab.pending_section_reload
                            && (!tab.follow_tail || (effective_refresh && selection.is_some()))
                            && (effective_refresh
                                || cache.key.viewport_width != inner.width
                                || cache.key.semantic_version != tab.semantic_transcript_version)
                    })
                    .map(|cache| cache.body.clone());
                if effective_refresh {
                    tab.render_cache = None;
                }
                let ask_answer = tab.ask.is_some()
                    && tab
                        .history
                        .as_ref()
                        .is_some_and(|(_, h)| h.includes_ask_answer);
                let cache = ensure_codex_session_render_cache(
                    tab,
                    &fold_state,
                    palette,
                    markdown_options,
                    inner.width,
                    (icon_mode, animation_frame),
                    &self.images,
                );
                cache.placeholder = awaiting_history;
                if !awaiting_history
                    && (ask_answer || !cache.body.image_slots.empty())
                    && cache.body.images.fresh()
                {
                    let end = cache.body.row_count();
                    let body = Arc::make_mut(&mut cache.body);
                    body.image_slots.ask_answer = ask_answer;
                    let catalog_ready = self
                        .images
                        .has_catalog_for(&body.image_slots, scope.clone());
                    let layout = self.images.project(&body.image_slots, scope, inner, end);
                    for (row, _) in &mut cache.header_lines {
                        *row = layout.map(*row);
                    }
                    body.insert_images(layout, inner.width);
                    cache.catalog_pending = !catalog_ready;
                }
                let catalog_pending = cache.catalog_pending;
                let transcript_body = CodexSessionTranscriptBody {
                    body: cache.body.clone(),
                    header_lines: cache.header_lines.clone(),
                    has_running_commands: cache.has_running_commands,
                };
                if !awaiting_history
                    && !catalog_pending
                    && !tab.pending_section_reload
                    && let Some(old) = previous
                {
                    let remap = |position| transcript_body.body.remap_position(&old, position);
                    if !tab.follow_tail
                        && let Some(top) = remap(SelectableTextPosition {
                            row: tab.scroll,
                            column: 0,
                        })
                    {
                        tab.scroll = top.row;
                    }
                    if let Some(range) = &mut selection {
                        if old.select_all_positions() == Some((range.anchor, range.focus))
                            && let Some((anchor, focus)) =
                                transcript_body.body.select_all_positions()
                        {
                            range.anchor = anchor;
                            range.focus = focus;
                        } else {
                            range.anchor = remap(range.anchor).unwrap_or(range.anchor);
                            range.focus = remap(range.focus).unwrap_or(range.focus);
                        }
                    }
                }
                if !awaiting_history
                    && tab.history_request.is_none()
                    && let Some(top) = fold_state.clone().page_top(
                        &transcript_body.header_lines,
                        &transcript_body.body.call_rows,
                        inner.height.into(),
                    )
                {
                    tab.scroll = top.min(transcript_body.body.max_scroll(inner.height));
                    tab.follow_tail = false;
                }
                let max_scroll = transcript_body.body.max_scroll(inner.height);
                let mut render_scroll = if awaiting_history {
                    0
                } else if tab.follow_tail {
                    if !catalog_pending && !tab.pending_section_reload {
                        tab.scroll = max_scroll;
                    }
                    max_scroll
                } else {
                    tab.scroll.min(max_scroll)
                };
                if !awaiting_history && !catalog_pending && !tab.pending_section_reload {
                    let mut consume_reveal = false;
                    if let Some(pending) = tab.pending_fold_reveal.as_mut()
                        && pending.needs_apply
                    {
                        if let Some(range) = transcript_body.body.fold_row_range(pending.fold) {
                            let target = reveal_scroll(
                                render_scroll,
                                range,
                                usize::from(inner.height).max(1),
                            );
                            tab.scroll = target.min(max_scroll);
                            tab.follow_tail = false;
                            render_scroll = tab.scroll;
                        }
                        pending.needs_apply = false;
                        consume_reveal = pending.history_request.is_none();
                    }
                    if consume_reveal {
                        tab.pending_fold_reveal = None;
                    }
                }
                let row_count = transcript_body.body.row_count();
                (
                    tab.session_id,
                    transcript_body.body,
                    transcript_body.header_lines,
                    render_scroll,
                    row_count,
                    tab.semantic_transcript_version,
                    !tab.follow_tail,
                    awaiting_history,
                )
            })
        else {
            return;
        };
        if !awaiting_history
            && fold_state.page_jump.is_some()
            && self
                .codex_session_tab_mut_by_id(tab_id)
                .is_some_and(|t| t.history_request.is_none())
        {
            self.transcript_fold_states
                .entry(tab_id)
                .or_default()
                .page_jump = None;
        }
        if let (Some(range), Some(selection)) =
            (selection, &mut self.codex_session_transcript_selection)
        {
            selection.anchor = range.anchor;
            selection.focus = range.focus;
        }
        self.sync_codex_session_transcript_selection_geometry(tab_id, inner, scroll, row_count);
        let selection_range = self
            .codex_session_transcript_selection
            .as_ref()
            .filter(|selection| {
                selection.tab_id == tab_id
                    && selection.has_selection()
                    && selection.off_page.is_none()
            })
            .map(|selection| selection.range());
        let usage_title = self.interactive_session_header_usage(
            session_id,
            usize::from(session_area.width.saturating_sub(2)),
        );
        let mut block = Block::default()
            .borders(Borders::ALL)
            .border_style(focus_border(
                pane_focused || (embed_composer && self.focus_pane == FocusPane::Composer),
                palette,
            ));
        if let Some(text) = usage_title {
            block = block
                .title_top(Line::from(Span::styled(text, palette.muted_style())).right_aligned());
        }
        frame.render_widget(
            Paragraph::new("").block(block).style(palette.text),
            session_area,
        );
        if let Some(MainTabKind::CodexSession(tab)) = self.tab_by_id(tab_id).map(|tab| &tab.kind)
            && let Some((_, history)) = &tab.history
            && let Some(part) = history.answer_part
        {
            part.render(frame, session_area, palette);
        }
        render_selectable_text_body(frame, inner, &body, scroll, selection_range, palette);
        self.images.paint(frame, inner, scroll, &body.images, false);
        if inner.height > 1
            && let Some(row) = body.pinned_call_row(scroll)
            && let Some(&(_, id)) = header_lines.iter().find(|(line, _)| *line == row)
        {
            let pinned = Rect { height: 1, ..inner };
            clear_surface(frame, pinned, palette);
            render_selectable_text_body(frame, pinned, &body, row, None, palette);
            self.push_transcript_fold_hits(pinned, tab_id, scroll, &[(scroll, id)]);
        }
        if self
            .transcript_fold_states
            .entry(tab_id)
            .or_default()
            .new_output(
                version,
                paused && !awaiting_history,
                body.rows
                    .iter()
                    .skip(scroll + usize::from(inner.height))
                    .map(|row| row.spans.as_slice()),
            )
        {
            self.paint_new_output(frame, inner, tab_id, NewOutputTarget::Chat);
        }
        self.push_codex_session_transcript_body_hit(inner, tab_id, scroll, row_count);
        self.push_transcript_fold_hits(inner, tab_id, scroll, &header_lines);
        if let Some(composer_area) = composer_area {
            if panel {
                self.render_plan(frame, composer_area);
            } else {
                self.render_codex_session_embedded_composer(
                    frame,
                    composer_area,
                    tab_id,
                    stop_width,
                );
            }
        }
    }

    fn render_codex_session_embedded_composer(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        tab_id: u64,
        stop_width: u16,
    ) {
        self.composer.mode = ComposerMode::Interactive;
        if let Some(MainTabKind::CodexSession(s)) = self.tab_by_id(tab_id).map(|t| &t.kind) {
            self.composer.interactive_harness = s.harness;
        }

        let prompt_area = self.render_composer_with_prompt_right_gutter(frame, area, stop_width);
        let Some(hit_area) = codex_session_stop_button_area(prompt_area, stop_width) else {
            return;
        };
        let button_style = Style::default()
            .fg(self.palette.composer_bg)
            .bg(self.palette.error)
            .add_modifier(Modifier::BOLD);
        frame.render_widget(Paragraph::new("").style(button_style), hit_area);
        let label_area = Rect {
            y: hit_area.y.saturating_add(hit_area.height / 2),
            height: 1,
            ..hit_area
        };
        let stop_text = codex_session_stop_button_text(self.icon_mode);
        frame.render_widget(
            Paragraph::new(Span::styled(stop_text, button_style)),
            label_area,
        );
        self.layout
            .codex_composer_control_hits
            .push(CodexComposerControlHit {
                tab_id,
                area: hit_area,
                enabled: true,
            });
    }

    fn push_codex_session_transcript_body_hit(
        &mut self,
        area: Rect,
        tab_id: u64,
        scroll: usize,
        row_count: usize,
    ) {
        if area.width == 0 || area.height == 0 {
            return;
        }
        self.layout
            .codex_session_transcript_body_hits
            .push(CodexSessionTranscriptBodyHit {
                tab_id,
                area,
                scroll,
                row_count,
            });
    }

    fn sync_codex_session_transcript_selection_geometry(
        &mut self,
        tab_id: u64,
        body_area: Rect,
        scroll: usize,
        row_count: usize,
    ) {
        let Some(selection) = self.codex_session_transcript_selection.as_mut() else {
            return;
        };
        if selection.tab_id != tab_id {
            return;
        }
        if selection.off_page.is_some() {
            return;
        }
        if row_count == 0 {
            self.codex_session_transcript_selection = None;
            return;
        }
        selection.body_area = body_area;
        selection.scroll = scroll;
        selection.row_count = row_count;
        let last_row = row_count.saturating_sub(1);
        if selection.anchor.row > last_row || selection.focus.row > last_row {
            self.codex_session_transcript_selection = None;
        }
    }

    pub(super) fn pin_chat_section(&mut self, tab_id: u64) {
        let hit_max_scroll = self
            .layout
            .codex_session_transcript_body_hits
            .iter()
            .find(|hit| hit.tab_id == tab_id)
            .map(|hit| {
                hit.row_count
                    .saturating_sub(usize::from(hit.area.height).max(1))
            });
        if let Some(MainTabKind::CodexSession(tab)) = self
            .tabs
            .iter_mut()
            .find(|t| t.id == tab_id)
            .map(|t| &mut t.kind)
        {
            if let Some((_, history)) = &tab.history {
                tab.pending_section_pin = None;
                let folds = self.transcript_fold_states.entry(tab_id).or_default();
                let previous = folds.signature();
                folds.pin_section(&history.page_counts);
                // Pinning the visible page changes no rows. Keep its image layout
                // available to a copy or drag before the next draw.
                if let Some(cache) = &mut tab.render_cache
                    && cache.key.fold_signature == previous
                {
                    cache.key.fold_signature = folds.signature();
                }
            } else if !tab.awaiting_validation() {
                let visible_scroll = hit_max_scroll.map_or(tab.scroll, |max| tab.scroll.min(max));
                tab.pending_section_pin = Some(estimated_live_event_offset(tab, visible_scroll));
            }
        }
    }

    fn codex_session_page_step(&self, tab_id: u64) -> isize {
        let step = self
            .layout
            .codex_session_transcript_body_hits
            .iter()
            .find(|hit| hit.tab_id == tab_id)
            .map_or(CODEX_SESSION_FALLBACK_PAGE_STEP, |hit| {
                usize::from(hit.area.height).saturating_sub(1).max(1)
            });
        step as isize
    }

    pub(super) fn scroll_codex_session_by_id(&mut self, tab_id: u64, delta: isize) {
        self.cancel_chat_fold_reveal(tab_id);
        if self
            .codex_session_tab_ref_by_id(tab_id)
            .is_some_and(CodexSessionTab::awaiting_validation)
        {
            return;
        }
        if delta == isize::MIN {
            let state = self.transcript_fold_states.entry(tab_id).or_default();
            state.section = Some(0);
            state.page_jump = Some((usize::MAX, true));
            if let Some(tab) = self.codex_session_tab_mut_by_id(tab_id) {
                tab.pending_section_pin = None;
            }
            self.request_chat_history(tab_id, false);
        } else if delta < 0 {
            self.pin_chat_section(tab_id);
        }
        let hit = self
            .layout
            .codex_session_transcript_body_hits
            .iter()
            .find(|h| h.tab_id == tab_id)
            .copied();
        let hit_max_scroll = hit.map(|h| {
            h.row_count
                .saturating_sub(usize::from(h.area.height).max(1))
        });
        if let Some(hit) = hit
            && let Some(MainTabKind::CodexSession(tab)) =
                self.tabs.iter().find(|t| t.id == tab_id).map(|t| &t.kind)
            && let Some((_, history)) = &tab.history
            && let Some(cache) = &tab.render_cache
            && tab.history_request.is_none()
            && {
                let visible_scroll = hit_max_scroll.map_or(tab.scroll, |max| tab.scroll.min(max));
                self.transcript_fold_states
                    .entry(tab_id)
                    .or_default()
                    .change_page(
                        &cache.header_lines,
                        &cache.body.call_rows,
                        &history.page_counts,
                        hit.row_count,
                        visible_scroll..visible_scroll.saturating_add(hit.area.height.into()),
                        delta,
                    )
            }
        {
            if let Some(selection) = self
                .codex_session_transcript_selection
                .as_mut()
                .filter(|s| s.tab_id == tab_id && s.off_page.is_none() && s.has_selection())
                && cache.body.select_all_positions() != Some((selection.anchor, selection.focus))
            {
                selection.off_page = cache.body.selected_text(selection.range());
            }
            self.request_chat_history(tab_id, false);
            return;
        }
        let at_tail = self
            .codex_session_tab_ref_by_id(tab_id)
            .and_then(|tab| tab.history.as_ref().map(|(_, h)| &h.page_counts))
            .is_none_or(|counts| {
                self.transcript_fold_states
                    .get(&tab_id)
                    .is_none_or(|state| state.at_tail(counts))
            });
        let Some(tab) = self.codex_session_tab_mut_by_id(tab_id) else {
            return;
        };
        let visible_scroll = hit_max_scroll.map_or(tab.scroll, |max| tab.scroll.min(max));
        if delta > 0 {
            let next = visible_scroll.saturating_add(delta as usize);
            tab.scroll = hit_max_scroll.map_or(next, |max| next.min(max));
            if at_tail && hit_max_scroll.is_some_and(|max| tab.scroll >= max) {
                tab.follow_tail = true;
                tab.pending_section_pin = None;
            }
        } else {
            tab.follow_tail = false;
            tab.scroll = visible_scroll.saturating_sub(delta.unsigned_abs());
            if tab.history.is_none() && delta != isize::MIN {
                tab.pending_section_pin = Some(estimated_live_event_offset(tab, tab.scroll));
            }
        }
    }

    pub(super) fn toggle_first_visible_codex_session_fold(&mut self, tab_id: u64) -> bool {
        self.navigate_chat_fold(tab_id, 0)
    }

    fn navigate_chat_fold(&mut self, tab_id: u64, direction: i8) -> bool {
        if direction != 0 {
            self.cancel_chat_fold_reveal(tab_id);
        }
        let Some(hit) = self
            .layout
            .codex_session_transcript_body_hits
            .iter()
            .find(|h| h.tab_id == tab_id)
            .copied()
        else {
            return false;
        };
        let Some(tab) = self.codex_session_tab_mut_by_id(tab_id) else {
            return false;
        };
        let Some(cache) = &tab.render_cache else {
            return false;
        };
        let mut rows = cache.header_lines.clone();
        if hit.area.height > 1
            && let Some(header) = cache.body.pinned_call_row(hit.scroll)
            && let Some(row) = rows.iter_mut().find(|(line, _)| *line == header)
        {
            row.0 = hit.scroll;
        }
        let Some((top, id)) = self
            .transcript_fold_states
            .entry(tab_id)
            .or_default()
            .navigate(&rows, hit.scroll, usize::from(hit.area.height), direction)
        else {
            return false;
        };
        if direction == 0 {
            self.toggle_transcript_fold(tab_id, id);
        } else if top != hit.scroll
            && let Some(tab) = self.codex_session_tab_mut_by_id(tab_id)
        {
            tab.scroll = top;
            tab.follow_tail = false;
            self.pin_chat_section(tab_id);
        }
        true
    }

    pub(super) fn handle_codex_session_tab_key(&mut self, key: KeyEvent) {
        let Some(tab_id) = self.active_pane_tab_id() else {
            return;
        };
        if is_ctrl_char(key, 'a') {
            self.select_all_codex_session_transcript(tab_id);
            return;
        }
        if is_ctrl_char(key, 'c') {
            self.copy_codex_session_transcript_selection(tab_id);
            return;
        }
        match key.code {
            KeyCode::Esc => {
                self.cancel_chat_fold_reveal(tab_id);
                self.clear_codex_session_transcript_selection_for_tab(tab_id);
            }
            KeyCode::Enter | KeyCode::Char(' ') => {
                self.toggle_first_visible_codex_session_fold(tab_id);
            }
            KeyCode::Left | KeyCode::Right => {
                self.navigate_chat_fold(tab_id, if key.code == KeyCode::Left { -1 } else { 1 });
            }
            KeyCode::Home => self.scroll_codex_session_by_id(tab_id, isize::MIN),
            KeyCode::End => self.follow_chat_tail(tab_id),
            KeyCode::Down => self.scroll_codex_session_by_id(tab_id, 1),
            KeyCode::Up => self.scroll_codex_session_by_id(tab_id, -1),
            KeyCode::PageDown => {
                let step = self.codex_session_page_step(tab_id);
                self.scroll_codex_session_by_id(tab_id, step);
            }
            KeyCode::PageUp => {
                let step = self.codex_session_page_step(tab_id);
                self.scroll_codex_session_by_id(tab_id, -step);
            }
            _ => {}
        }
    }

    pub(super) fn follow_chat_tail(&mut self, tab_id: u64) {
        self.cancel_chat_fold_reveal(tab_id);
        if let Some(state) = self.transcript_fold_states.get_mut(&tab_id)
            && state.section.take().is_some()
        {
            state.page_jump = None;
            self.request_chat_history(tab_id, false);
        }
        if let Some(tab) = self.codex_session_tab_mut_by_id(tab_id) {
            tab.follow_tail = true;
            tab.pending_section_pin = None;
            tab.pending_section_reload = false;
        }
    }

    fn select_all_codex_session_transcript(&mut self, tab_id: u64) {
        self.cancel_chat_fold_reveal(tab_id);
        if self
            .codex_session_tab_mut_by_id(tab_id)
            .is_some_and(|tab| tab.history_request.is_some() || tab.history_error.is_some())
        {
            self.error_message = Some("Transcript unavailable for copying".into());
            return;
        }
        let Some((body, body_area, scroll, row_count)) =
            self.codex_session_transcript_model_for_tab(tab_id)
        else {
            self.status_message = Some("select transcript text first".to_owned());
            return;
        };
        let Some((anchor, focus)) = body.select_all_positions() else {
            self.status_message = Some("select transcript text first".to_owned());
            return;
        };
        if let Some(tab) = self.codex_session_tab_mut_by_id(tab_id) {
            tab.follow_tail = false;
        }
        self.pin_chat_section(tab_id);
        self.codex_session_transcript_selection = Some(CodexSessionTranscriptSelectionState {
            off_page: None,
            tab_id,
            anchor,
            focus,
            dragging: false,
            restore_follow_tail: false,
            body_area,
            scroll,
            row_count,
        });
    }

    pub(in crate::tui) fn copy_codex_session_transcript_selection(&mut self, tab_id: u64) {
        if self
            .codex_session_tab_mut_by_id(tab_id)
            .is_some_and(|tab| tab.history_request.is_some() || tab.history_error.is_some())
        {
            self.error_message = Some("Transcript unavailable for copying".into());
            return;
        }
        let Some((body, _, _, _)) = self.codex_session_transcript_model_for_tab(tab_id) else {
            self.status_message = Some("select transcript text first".to_owned());
            return;
        };
        let Some(selection) = self
            .codex_session_transcript_selection
            .as_ref()
            .filter(|selection| selection.tab_id == tab_id && selection.has_selection())
        else {
            self.status_message = Some("select transcript text first".to_owned());
            return;
        };
        self.pending_transcript_copy = None;
        if selection.off_page.is_none()
            && body.select_all_positions() == Some((selection.anchor, selection.focus))
            && let Some(tx) = self.runtime_tx.clone()
            && let Some(MainTabKind::CodexSession(tab)) = self.tab_by_id(tab_id).map(|t| &t.kind)
            && let Some((boundary, _)) = tab.history.as_ref().filter(|(size, _)| *size > 0)
            && let Some(record) = self
                .interactive_sessions
                .iter()
                .find(|r| r.id == tab.session_id)
                .cloned()
        {
            let path = tab.markdown_log_path.clone();
            let base = tab.state_dir.clone();
            let mut record = record;
            if tab.ask.is_some() {
                record.turns.truncate(tab.saved_ask_turns);
            }
            let ask_boundary = tab.ask_boundary;
            let boundary = *boundary;
            let live = tab.semantic_transcript.clone_vec();
            let overflow = tab.semantic_overflow;
            let folds = self
                .transcript_fold_states
                .get(&tab_id)
                .cloned()
                .unwrap_or_default();
            let request = Uuid::new_v4();
            self.pending_transcript_copy = Some(request);
            std::thread::spawn(move || {
                let result = (|| -> Result<String> {
                    let mut source = if record.ask.is_some() {
                        crate::tui::ask_chat::bounded_ask_history(
                            &base,
                            &record,
                            &folds,
                            true,
                            ask_boundary,
                        )?
                        .1
                    } else {
                        let mut source = tasks::indexed_session_history(
                            &path,
                            &folds,
                            true,
                            Some(boundary),
                            0,
                            Some(&record),
                        )?
                        .context("Transcript changed during copy")?;
                        project_saved_commands(&record, &mut source.events);
                        tasks::restore_preview_steering(&mut source, &record);
                        source
                    };
                    let marker =
                        usize::from(overflow.dropped_events > 0 || overflow.dropped_bytes > 0);
                    let absorbed = join_streamed_message(&mut source.events, &live);
                    source.event_offsets.extend((absorbed..live.len()).map(|i| {
                        boundary as usize + overflow.dropped_events + i.saturating_sub(marker)
                    }));
                    source.events.extend(live.into_iter().skip(absorbed));
                    let scope = image_history::display::Scope::Session(
                        record.id,
                        record.ask.as_ref().map(|a| a.key),
                    );
                    tasks::copy_history(&source, &folds, record.harness, Some((&base, scope)))
                })()
                .map_err(|e| format!("{e:#}"));
                let _ = tx.send(TuiMessage::TranscriptCopy(request, tab_id, result));
            });
            return;
        }
        let Some(text) = selection
            .off_page
            .clone()
            .or_else(|| body.selected_text(selection.range()))
            .filter(|text| !text.is_empty())
        else {
            self.status_message = Some("select transcript text first".to_owned());
            return;
        };
        if text.len() > 16 * 1024 * 1024 {
            self.error_message = Some("Transcript copy exceeds 16 MiB".into());
            return;
        }
        match set_clipboard_text(&text) {
            Ok(()) => {
                self.error_message = None;
                self.status_message = Some("copied transcript text".to_owned());
            }
            Err(error) => {
                self.error_message = Some(format!("clipboard unavailable: {error:#}"));
            }
        }
    }

    pub(in crate::tui) fn codex_session_transcript_model_for_tab(
        &self,
        tab_id: u64,
    ) -> Option<(Arc<SelectableTextBody>, Rect, usize, usize)> {
        let hit = self
            .layout
            .codex_session_transcript_body_hits
            .iter()
            .find(|hit| hit.tab_id == tab_id)
            .copied()?;
        let tab = self.tab_by_id(tab_id)?;
        let MainTabKind::CodexSession(session) = &tab.kind else {
            return None;
        };
        let fold_state = self
            .transcript_fold_states
            .get(&tab_id)
            .cloned()
            .unwrap_or_default();
        let markdown_options =
            codex_session_markdown_options_for_body_area(hit.area, self.icon_mode);
        let body = codex_session_transcript_body_for_read(
            session,
            &fold_state,
            self.palette,
            markdown_options,
            hit.area.width,
            (self.icon_mode, tui_running_status_frame()),
            &self.images,
        )
        .body;
        let row_count = body.row_count();
        Some((body, hit.area, hit.scroll, row_count))
    }

    pub(super) fn start_chat_fold_reveal(&mut self, tab_id: u64, fold: FoldId) {
        if let Some(tab) = self.codex_session_tab_mut_by_id(tab_id) {
            tab.pending_fold_reveal = Some(PendingFoldReveal {
                fold,
                needs_apply: true,
                history_request: None,
            });
        }
    }

    pub(super) fn cancel_chat_fold_reveal(&mut self, tab_id: u64) {
        if let Some(tab) = self.codex_session_tab_mut_by_id(tab_id) {
            tab.pending_fold_reveal = None;
        }
    }

    pub(super) fn bind_chat_fold_reveal_history_request(&mut self, tab_id: u64) {
        if let Some(tab) = self.codex_session_tab_mut_by_id(tab_id)
            && let Some(pending) = tab.pending_fold_reveal.as_mut()
            && pending.needs_apply
            && pending.history_request.is_none()
        {
            pending.history_request = tab.history_request.map(|(request, _)| request);
        }
    }

    pub(in crate::tui) fn clear_codex_session_transcript_selection_for_tab(&mut self, tab_id: u64) {
        if self
            .codex_session_transcript_selection
            .as_ref()
            .is_some_and(|selection| selection.tab_id == tab_id)
        {
            self.codex_session_transcript_selection = None;
        }
        if self
            .mouse
            .pending_codex_session_fold_click
            .is_some_and(|click| click.tab_id == tab_id)
        {
            self.mouse.pending_codex_session_fold_click = None;
        }
    }

    pub(in crate::tui) fn clear_codex_session_transcript_selection_on_outside_mouse_down(
        &mut self,
        column: u16,
        row: u16,
    ) {
        let Some(selection) = self.codex_session_transcript_selection.as_ref() else {
            return;
        };
        let inside_selected_transcript = self
            .layout
            .codex_session_transcript_body_hits
            .iter()
            .any(|hit| hit.tab_id == selection.tab_id && point_in_rect(column, row, hit.area));
        if !inside_selected_transcript {
            let tab_id = selection.tab_id;
            self.clear_codex_session_transcript_selection_for_tab(tab_id);
        }
    }

    pub(in crate::tui) fn handle_codex_session_transcript_mouse_down(
        &mut self,
        column: u16,
        row: u16,
    ) -> bool {
        let Some(hit) = self.codex_session_transcript_body_hit_at(column, row) else {
            return false;
        };
        self.cancel_chat_fold_reveal(hit.tab_id);
        self.activate_tab_by_id(hit.tab_id);
        self.focus_pane = FocusPane::Main;
        let Some((body, body_area, scroll, row_count)) =
            self.codex_session_transcript_model_for_tab(hit.tab_id)
        else {
            return false;
        };
        let Some(position) = body.position_at(body_area, scroll, column, row) else {
            return false;
        };
        let fold_click = self.codex_session_transcript_fold_click_at(hit.tab_id, column, row);
        let was_following_tail = self
            .codex_session_tab_mut_by_id(hit.tab_id)
            .map(|tab| {
                let was = tab.follow_tail;
                tab.follow_tail = false;
                was
            })
            .unwrap_or(false);
        self.pin_chat_section(hit.tab_id);
        self.codex_session_transcript_selection = Some(CodexSessionTranscriptSelectionState {
            off_page: None,
            tab_id: hit.tab_id,
            anchor: position,
            focus: position,
            dragging: true,
            restore_follow_tail: was_following_tail,
            body_area,
            scroll,
            row_count,
        });
        self.mouse.pending_codex_session_fold_click = fold_click;
        true
    }

    pub(in crate::tui) fn handle_codex_session_transcript_mouse_drag(
        &mut self,
        column: u16,
        row: u16,
    ) -> bool {
        let Some((tab_id, dragging, anchor)) = self
            .codex_session_transcript_selection
            .as_ref()
            .map(|selection| (selection.tab_id, selection.dragging, selection.anchor))
        else {
            return false;
        };
        if !dragging {
            return false;
        }
        self.cancel_chat_fold_reveal(tab_id);
        let Some((body, body_area, scroll, row_count)) =
            self.codex_session_transcript_model_for_tab(tab_id)
        else {
            self.clear_codex_session_transcript_selection_for_tab(tab_id);
            return true;
        };
        self.mouse.pending_codex_session_fold_click = None;
        if let Some(position) = body.position_at(body_area, scroll, column, row) {
            let focus = body.drag_position_from(anchor, position);
            if let Some(selection) = self.codex_session_transcript_selection.as_mut() {
                selection.focus = focus;
                selection.body_area = body_area;
                selection.scroll = scroll;
                selection.row_count = row_count;
            }
        }
        true
    }

    pub(in crate::tui) fn finish_codex_session_transcript_selection_drag(&mut self) {
        let pending_fold_click = self.mouse.pending_codex_session_fold_click.take();
        let mut collapsed_selection_tab = None;
        if let Some(selection) = self.codex_session_transcript_selection.as_mut() {
            selection.dragging = false;
            if !selection.has_selection() {
                collapsed_selection_tab = Some((
                    selection.tab_id,
                    selection.restore_follow_tail
                        && selection.scroll + usize::from(selection.body_area.height)
                            >= selection.row_count,
                ));
            }
        }
        if let Some(click) = pending_fold_click {
            let should_toggle = self
                .codex_session_transcript_selection
                .as_ref()
                .is_some_and(|selection| {
                    selection.tab_id == click.tab_id && !selection.has_selection()
                });
            if should_toggle {
                self.clear_codex_session_transcript_selection_for_tab(click.tab_id);
                self.toggle_transcript_fold(click.tab_id, click.event_index);
                return;
            }
        }
        if let Some((tab_id, restore_tail)) = collapsed_selection_tab {
            self.clear_codex_session_transcript_selection_for_tab(tab_id);
            self.cancel_chat_fold_reveal(tab_id);
            if restore_tail {
                let at_tail = self
                    .codex_session_tab_ref_by_id(tab_id)
                    .and_then(|tab| tab.history.as_ref().map(|(_, h)| &h.page_counts))
                    .is_none_or(|counts| {
                        self.transcript_fold_states
                            .get(&tab_id)
                            .is_none_or(|state| state.at_tail(counts))
                    });
                if at_tail {
                    let updated_signature =
                        self.transcript_fold_states
                            .get_mut(&tab_id)
                            .and_then(|state| {
                                let previous = state.signature();
                                state.section.take().map(|_| (previous, state.signature()))
                            });
                    if let Some(tab) = self.codex_session_tab_mut_by_id(tab_id) {
                        if let Some((previous, next)) = updated_signature
                            && let Some(cache) = &mut tab.render_cache
                            && cache.key.fold_signature == previous
                        {
                            cache.key.fold_signature = next;
                        }
                        tab.follow_tail = true;
                        tab.pending_section_pin = None;
                    }
                }
            }
        }
    }

    pub(in crate::tui) fn codex_session_transcript_body_hit_at(
        &self,
        column: u16,
        row: u16,
    ) -> Option<CodexSessionTranscriptBodyHit> {
        self.layout
            .codex_session_transcript_body_hits
            .iter()
            .find(|hit| point_in_rect(column, row, hit.area))
            .copied()
    }

    fn codex_session_transcript_fold_click_at(
        &self,
        tab_id: u64,
        column: u16,
        row: u16,
    ) -> Option<CodexSessionFoldClick> {
        self.layout
            .main_content_hits
            .iter()
            .find_map(|hit| match hit.kind {
                MainContentHitKind::TranscriptFold(event_index)
                    if hit.tab_id == tab_id && point_in_rect(column, row, hit.area) =>
                {
                    Some(CodexSessionFoldClick {
                        tab_id,
                        event_index,
                    })
                }
                _ => None,
            })
    }

    pub(super) fn active_codex_session_has_pending_request(&self) -> bool {
        matches!(
            self.active_pane_tab().map(|tab| &tab.kind),
            Some(MainTabKind::CodexSession(tab)) if tab.question_generation().is_some()
        )
    }

    pub(super) fn codex_session_user_question_dialog_for(
        &self,
        tab_id: u64,
    ) -> Option<UserQuestionDialog> {
        let tab = self.tab_by_id(tab_id)?;
        let MainTabKind::CodexSession(session) = &tab.kind else {
            return None;
        };
        let turn_generation = session.question_generation()?;
        let key = UserQuestionKey::codex_session(tab_id, turn_generation);
        if self.dismissed_user_questions.contains(&key) {
            return None;
        }
        let (question, options, kind, restored_indices, explain) =
            if let Some(pending) = &session.pending_question {
                (
                    &pending.question,
                    &pending.options,
                    pending.kind,
                    &pending.restored_indices,
                    pending.explain.clone(),
                )
            } else {
                let pending = session.opencode_background.dialogs.front()?;
                (
                    &pending.question,
                    &pending.options,
                    pending.kind,
                    &pending.restored_indices,
                    pending.explain.clone(),
                )
            };
        Some(UserQuestionDialog {
            failed_git: false,
            failed_plan: false,
            finish_without_patch: false,
            explain,
            key,
            question_path: None,
            task_id: Uuid::nil(),
            step_id: codex_session_question_step_id(tab_id, turn_generation),
            question: question.clone(),
            presentation: UserQuestionPresentation::Question,
            options: options.clone(),
            checkpoint_body: None,
            ui_preview_summary: None,
            live_task_key: None,
            question_kind: Some(kind),
            restored_indices: restored_indices.clone(),
        })
    }

    pub(super) fn pending_codex_session_user_question_dialog(&self) -> Option<UserQuestionDialog> {
        let mut candidates = Vec::new();
        if let Some(tab_id) = self.active_pane_tab_id() {
            candidates.push(tab_id);
        }
        for tab_id in self.pane_tree.active_tab_ids() {
            if !candidates.contains(&tab_id) {
                candidates.push(tab_id);
            }
        }
        candidates
            .into_iter()
            .find_map(|tab_id| self.codex_session_user_question_dialog_for(tab_id))
    }

    pub(super) fn pending_codex_session_user_question_keys(&self) -> Vec<UserQuestionKey> {
        self.tabs
            .iter()
            .filter_map(|tab| match &tab.kind {
                MainTabKind::CodexSession(session) => session
                    .question_generation()
                    .map(|generation| UserQuestionKey::codex_session(tab.id, generation)),
                _ => None,
            })
            .collect()
    }

    pub(super) fn restore_dismissed_codex_session_question_for_tab(&mut self, tab_id: u64) {
        let Some(key) = self.codex_session_pending_question_key(tab_id) else {
            return;
        };
        if self.dismissed_user_questions.remove(&key) {
            self.clear_dialog_button_focus_target(&DialogButtonFocusTarget::UserQuestion(key));
            self.modal_dialog_reveal_override = true;
            self.clear_transient_overlays();
        }
    }

    pub(super) fn clear_codex_session_question_dialog_state_for_tab(&mut self, tab_id: u64) {
        if let Some(key) = self.codex_session_pending_question_key(tab_id) {
            self.clear_codex_session_question_dialog_state(&key);
        }
    }

    fn clear_codex_session_question_dialog_state(&mut self, key: &UserQuestionKey) {
        self.dismissed_user_questions.remove(key);
        self.saved_user_question_drafts.remove(key);
        if self
            .user_question_state
            .as_ref()
            .is_some_and(|state| &state.key == key)
        {
            self.user_question_state = None;
        }
        self.release_protected_user_question(key);
    }

    fn codex_session_pending_question_key(&self, tab_id: u64) -> Option<UserQuestionKey> {
        let tab = self.tab_by_id(tab_id)?;
        let MainTabKind::CodexSession(session) = &tab.kind else {
            return None;
        };
        session
            .question_generation()
            .map(|generation| UserQuestionKey::codex_session(tab_id, generation))
    }

    pub(super) fn answer_codex_session_user_question(
        &mut self,
        tab_id: u64,
        turn_generation: u64,
        answer: HarnessLiveAnswer,
        answer_text: &str,
    ) -> Result<()> {
        let Some(tab) = self.codex_session_tab_mut_by_id(tab_id) else {
            bail!("Codex session tab is no longer open");
        };
        if tab.pending_question.is_none()
            && tab.opencode_background.dialog_keys.front() == Some(&turn_generation)
        {
            let request = tab
                .opencode_background
                .dialogs
                .front()
                .expect("background dialog key without dialog");
            if request.kind.correlated()
                && crate::acp::question_request_token(&request.question)
                    != answer.answer["acpRequest"].as_str()
            {
                bail!("ACP question has changed");
            }
            let request = tab
                .opencode_background
                .dialogs
                .pop_front()
                .expect("background dialog present");
            tab.opencode_background.dialog_keys.pop_front();
            request
                .answer_sender
                .send(answer)
                .map_err(|_| anyhow!("OpenCode background answer channel closed"))?;
            return Ok(());
        }
        if tab.active_turn_generation != Some(turn_generation)
            && tab.pending_question_generation != Some(turn_generation)
        {
            bail!("Codex session question is stale");
        }
        let Some(request) = &tab.pending_question else {
            bail!("Codex session is not waiting for input");
        };
        if request.kind.correlated()
            && crate::acp::question_request_token(&request.question)
                != answer.answer["acpRequest"].as_str()
        {
            bail!("ACP question has changed");
        }
        // Codex records its own exchanges.
        let skip_answer_marker = tab.harness == InteractiveHarness::Codex
            && request.kind == HarnessQuestionKind::CodexAppServerUserInput;
        let exchange = request
            .explain
            .as_ref()
            .filter(|_| {
                request.kind.is_acp_question()
                    || request.kind == HarnessQuestionKind::AcpForm
                    || matches!(request.kind, HarnessQuestionKind::MuseInput { .. })
            })
            .map(|id| {
                let indices = if answer.selected_indices.is_empty() {
                    std::slice::from_ref(&answer.selected_index)
                } else {
                    &answer.selected_indices
                };
                let text = crate::user_questions::display_answer(
                    request.kind,
                    &request.options,
                    indices,
                    answer.notes.as_deref(),
                    answer_text,
                );
                id.submission(
                    &request.question,
                    &text,
                    answer.selected_index,
                    &answer.selected_indices,
                    answer.notes.as_deref(),
                )
            });
        if !skip_answer_marker
            && (tab.ask.is_some() || tab.harness.is_acp() || exchange.is_some())
            && let Some(marker) = exchange
                .clone()
                .or_else(|| codex_session_answer_marker_event(turn_generation, answer_text))
        {
            let mut writer = CodexSessionLogWriter::open(&CodexSessionLogPaths {
                markdown: tab.active_markdown_path(),
                jsonl: tab.jsonl_log_path.clone(),
            })?;
            if request.kind == HarnessQuestionKind::AcpPermission
                && tab.active_options.as_ref().is_some_and(is_plan_request)
            {
                let body = super::explain::question_text(&request.question);
                let permission = crate::artifacts::TranscriptEvent::tool_output(
                    Some(ACP_PLAN_QUESTION.into()),
                    Some("permission".into()),
                    format!("\n\n{body}\n\n"),
                )
                .redacted();
                writer.write_semantic_event(&permission)?;
                tab.turn_body_bytes += permission.body().len();
            }
            writer.write_semantic_event(&marker)?;
            writer.flush()?;
            tab.turn_body_bytes += marker.body().len().max(1);
        }
        request
            .answer_sender
            .send(answer)
            .map_err(|_| anyhow!("Codex session answer channel closed"))?;
        tab.pending_question = None;
        tab.pending_question_generation = None;
        tab.muse_question_identity = None;
        tab.muse_question_epoch = None;
        tab.muse_question_unavailable = false;
        if skip_answer_marker {
            return Ok(());
        }
        if let Some(event) = exchange {
            append_codex_session_semantic_event(tab, event);
            return Ok(());
        }
        let text = answer_text.trim();
        if !text.is_empty() {
            if tab.semantic_transcript.is_empty() {
                append_codex_session_chunk(tab, &format!("\n> {text}\n"));
            } else if let Some(event) = codex_session_answer_marker_event(turn_generation, text) {
                append_codex_session_semantic_event(tab, event);
            } else {
                append_codex_session_chunk(tab, &format!("\n> {text}\n"));
            }
        }
        Ok(())
    }

    pub(super) fn codex_session_tab_mut_by_id(
        &mut self,
        tab_id: u64,
    ) -> Option<&mut CodexSessionTab> {
        self.tab_mut_by_id(tab_id)
            .and_then(|tab| match &mut tab.kind {
                MainTabKind::CodexSession(tab) => Some(tab.as_mut()),
                _ => None,
            })
    }

    pub(super) fn live_codex_session_count(&self) -> usize {
        self.tabs
            .iter()
            .filter(|tab| matches!(&tab.kind, MainTabKind::CodexSession(session) if session.status.is_running()))
            .count()
    }

    pub(super) fn kill_codex_session_tab(&mut self, tab_id: u64) {
        if let Some(index) = self.tab_index_by_id(tab_id) {
            self.clear_codex_session_question_dialog_state_for_tab(tab_id);
            let mut killed_session = None;
            let mut harness_label = "Codex";
            if let MainTabKind::CodexSession(tab) = &mut self.tabs[index].kind {
                harness_label = tab.harness.label();
                if tab.status.is_running() {
                    killed_session = Some(tab.session_id);
                    kill_running_codex_session(tab);
                }
            }
            if let Some(session_id) = killed_session {
                self.mark_interactive_session_killed(session_id);
            }
            self.remove_tab_by_index(index);
            self.status_message = Some(format!("{harness_label} session killed"));
        }
    }

    pub(super) fn take_muse_worker_for_replacement(
        &mut self,
        tab_id: u64,
    ) -> Option<Arc<tokio::sync::Mutex<crate::muse::ChatWorker>>> {
        let index = self.tab_index_by_id(tab_id)?;
        let MainTabKind::CodexSession(chat) = &mut self.tabs[index].kind else {
            return None;
        };
        if chat.harness != InteractiveHarness::Muse {
            return None;
        }
        let question_generation = chat.question_generation().unwrap_or_default();
        chat.cancellation_token.cancel();
        chat.active_turn_generation = None;
        chat.queued_turns.clear();
        chat.pending_question = None;
        chat.pending_question_generation = None;
        chat.muse_question_identity = None;
        chat.muse_question_epoch = None;
        chat.muse_question_unavailable = false;
        chat.muse_background_active = false;
        chat.muse_snapshot = None;
        chat.status = CodexSessionStatus::Idle;
        let worker = chat.muse_worker.take();
        self.clear_codex_session_question_dialog_state(&UserQuestionKey::codex_session(
            tab_id,
            question_generation,
        ));
        worker
    }

    pub(super) fn kill_all_codex_session_tabs(&mut self) {
        let tab_ids = self
            .tabs
            .iter()
            .filter(|tab| matches!(tab.kind, MainTabKind::CodexSession(_)))
            .map(|tab| tab.id)
            .collect::<Vec<_>>();
        for tab_id in tab_ids {
            self.clear_codex_session_question_dialog_state_for_tab(tab_id);
        }
        let mut killed_sessions = Vec::new();
        for main_tab in &mut self.tabs {
            if let MainTabKind::CodexSession(session) = &mut main_tab.kind
                && let Some(host) = &session.opencode_host
            {
                host.shutdown_async();
            }
        }
        let mut muse_workers = Vec::new();
        for tab in &mut self.tabs {
            if let MainTabKind::CodexSession(session) = &mut tab.kind {
                if session.harness == InteractiveHarness::Muse {
                    session.cancellation_token.cancel();
                    session.pending_question = None;
                    session.pending_question_generation = None;
                    session.muse_question_identity = None;
                    session.muse_question_epoch = None;
                    session.muse_question_unavailable = false;
                    if let Some(worker) = session.muse_worker.clone() {
                        muse_workers.push(worker);
                    }
                }
                if session.status.is_running() {
                    killed_sessions.push(session.session_id);
                    kill_running_codex_session(session);
                }
            }
        }
        for session_id in killed_sessions {
            self.mark_interactive_session_killed(session_id);
        }
        for worker in muse_workers {
            self.shutdown_muse_worker(worker);
        }
    }

    pub(super) fn stop_codex_session_turn(&mut self, tab_id: u64) {
        let key = self.codex_session_pending_question_key(tab_id);
        let Some(tab) = self.codex_session_tab_mut_by_id(tab_id) else {
            return;
        };
        if !tab.status.is_running() {
            return;
        }
        // Persistent Muse host with only background work showing:
        // Stop interrupts the automatic turn, or asks before
        // stopping the host when only detached commands remain.
        if tab.harness == InteractiveHarness::Muse
            && tab.ask.is_none()
            && tab.active_turn_generation.is_none()
            && (muse_background_busy(tab) || tab.pending_question.is_some())
        {
            let worker = tab.muse_worker.clone();
            let snapshot = tab
                .muse_snapshot
                .as_ref()
                .and_then(|snapshot| snapshot.lock().ok().map(|guard| guard.clone()));
            let work = muse_background_work_description(tab);
            let title = tab.title.clone();
            let Some(worker) = worker else {
                return;
            };
            if snapshot
                .as_ref()
                .is_some_and(|snap| snap.auto_turn.is_some())
            {
                tab.pending_question = None;
                if let Some(key) = key {
                    self.clear_codex_session_question_dialog_state(&key);
                }
                self.status_message = Some("Stopping Muse background turn".into());
                spawn_muse_stop_auto_turn(worker);
            } else if snapshot.as_ref().is_some_and(|snap| snap.blocked) {
                tab.pending_question = None;
                tab.pending_question_generation = None;
                tab.muse_question_identity = None;
                tab.muse_question_epoch = None;
                tab.muse_question_unavailable = false;
                if let Some(key) = key {
                    self.clear_codex_session_question_dialog_state(&key);
                }
                spawn_muse_cancel_blocked(worker);
                self.status_message = Some("Cancelled interrupted Muse background turn".into());
            } else if snapshot.as_ref().is_some_and(|snap| snap.unconfirmed) {
                self.status_message = None;
                spawn_muse_discard_unconfirmed(worker);
                self.status_message = Some("Discarded unconfirmed Muse prompt".into());
            } else {
                self.confirmation = Some((
                    format!(
                        "Stop the Muse host for '{title}'? {work} will be cancelled; detaching Muse cancels its managed commands and the session resumes later."
                    ),
                    ConfirmAction::StopMuseHost { tab_id },
                ));
            }
            return;
        }
        let session_id = tab.session_id;
        let harness = tab.harness.label();
        tab.cancellation_token.cancel();
        if tab.harness == InteractiveHarness::OpenCode && tab.ask.is_none() {
            acp_chat_host::close_opencode_host(tab);
        }
        if tab.harness != InteractiveHarness::Codex || tab.ask.is_some() {
            // Keep this generation attached until the provider finishes cancellation.
            // Its last usage snapshot must reach this turn before a follow-up can resume.
            tab.steer = None;
            close_pending_acp_exchange(tab);
            tab.pending_question = None;
        } else {
            stop_active_codex_session_turn(tab);
        }
        tab.pending_fold_reveal = None;
        tab.follow_tail = true;
        let stopping = tab.harness != InteractiveHarness::Codex || tab.ask.is_some();
        if let Some(key) = key {
            self.clear_codex_session_question_dialog_state(&key);
        }
        self.status_message = Some(if stopping {
            format!("Stopping {harness} turn")
        } else {
            format!("{harness} turn stopped")
        });
        if stopping {
            self.recover_queued_inputs(tab_id);
        } else {
            self.mark_interactive_session_killed(session_id);
            self.restore_failed_first_send(tab_id, session_id);
            self.release_saved_chat(tab_id);
        }
    }
}

fn codex_session_question_step_id(tab_id: u64, turn_generation: u64) -> String {
    format!("codex-session-{tab_id}-{turn_generation}")
}

pub(super) fn muse_prompt_intent(tab: &CodexSessionTab) -> crate::muse::PromptIntent {
    if tab.harness != InteractiveHarness::Muse || tab.ask.is_some() {
        return crate::muse::PromptIntent::Normal;
    }
    match &tab.muse_snapshot {
        Some(snapshot) => snapshot
            .lock()
            .map_or(crate::muse::PromptIntent::Normal, |snap| {
                if snap.auto_turn.is_some()
                    && !snap.background_waiting
                    && !snap.blocked
                    && !snap.unconfirmed
                {
                    crate::muse::PromptIntent::SteerAttempt
                } else {
                    crate::muse::PromptIntent::Normal
                }
            }),
        None => crate::muse::PromptIntent::Normal,
    }
}

fn begin_codex_session_turn(
    tab_id: u64,
    tab: &mut CodexSessionTab,
    options: InteractiveLaunchOptions,
    turn_index: Option<u32>,
    live_usage_store: Option<crate::acp::live_usage::LiveUsageStore>,
    opencode_warning_emitted: bool,
    muse_intent: Option<crate::muse::PromptIntent>,
) -> CodexSessionTurnLaunch {
    if tab.harness == InteractiveHarness::Muse
        && tab.pending_first_send.is_none()
        && tab.ask.is_none()
        && options.preset == InteractivePreset::Default
        && !options.restricted_read_only()
    {
        let input = FailedChatInput {
            preset: options.preset,
            command: None,
            prompt: options
                .display_prompt
                .clone()
                .unwrap_or_else(|| options.prompt.clone()),
            text_files: vec![],
            review: None,
            corrections_before: 0,
            submitted_at: Instant::now(),
            pastes: vec![],
            images: vec![],
        };
        let mut draft = tab.clone();
        draft.queued_turns.clear();
        tab.pending_first_send = Some(PendingFirstSend::capture(draft, input));
    }
    if let Some(pending) = &mut tab.pending_first_send
        && pending.linked.is_none()
    {
        pending.input.remember_turn(&options);
    }
    tab.progress.reset();
    tab.proposal = None;
    tab.reply = None;
    tab.reply_request = None;
    tab.turn_generation = tab.turn_generation.saturating_add(1);
    tab.active_tools = 0;
    tab.active_turn_generation = Some(tab.turn_generation);
    tab.active_turn_index = turn_index;
    let requested = options.harness_options.model.as_deref();
    tab.active_quota_model = tab
        .acp_settings
        .as_ref()
        .and_then(|settings| settings.model_label(requested))
        .or(requested)
        .map(str::to_owned);
    tab.turn_body_bytes = 0;
    tab.status = CodexSessionStatus::Running;
    tab.pending_question = None;
    tab.pending_fold_reveal = None;
    tab.follow_tail = true;
    tab.cancellation_token = CancellationToken::new();
    // Muse continuations defer the prompt marker until background
    // synchronization publishes any catch-up replies. The Muse host
    // writes it durably in prompt_ready, before turn/start. Fresh
    // drafts keep the immediate live marker.
    let muse_continuation = tab.harness == InteractiveHarness::Muse
        && tab.thread_id.as_deref().is_some_and(|id| !id.is_empty());
    if !muse_continuation && let Some(event) = launch_prompt_marker(tab.turn_generation, &options) {
        if tab.harness == InteractiveHarness::OpenCode && !opencode_warning_emitted {
            let (_, read_only) = options.turn_approval();
            if !read_only {
                append_codex_session_semantic_event(
                    tab,
                    crate::acp::opencode_writable_warning_event(),
                );
            }
        }
        append_codex_session_semantic_event(tab, event);
    }
    tab.active_options = Some(options.clone());
    let steer = (!options.compact).then(|| {
        let (tx, rx) = mpsc::unbounded_channel();
        tab.steer = Some(tx);
        rx
    });
    if let Some(key) = tab.ask {
        let paths = ask_turn_paths(
            &key.dir(&tab.state_dir),
            turn_index.expect("Ask turn index"),
        );
        tab.markdown_log_path = paths.markdown;
        tab.jsonl_log_path = paths.jsonl;
    }
    let muse_intent = muse_intent.unwrap_or_else(|| muse_prompt_intent(tab));
    CodexSessionTurnLaunch {
        muse_worker: tab.muse_worker.clone(),
        muse_intent,
        dispatch_claimed: tab
            .pending_first_send
            .as_ref()
            .map(|p| p.dispatch_claimed.clone())
            .unwrap_or_default(),
        fallback: None,
        ask: tab.ask,
        fresh_ask: false,
        _ask_lock: tab.ask_lock.clone(),
        harness: tab.harness,
        project_environment: tab.project_environment.clone(),
        steer,
        identity: CodexSessionTurnIdentity {
            tab_id,
            session_id: tab.session_id,
            turn_index: turn_index.unwrap_or(0),
            turn_generation: tab.turn_generation,
        },
        cwd: tab.cwd.clone(),
        state_dir: tab.state_dir.clone(),
        thread_id: tab.thread_id.clone(),
        options,
        cancellation_token: tab.cancellation_token.clone(),
        codex_process_owner: tab.codex_process_owner.clone(),
        output_buffer: tab.output_buffer.clone(),
        log_paths: CodexSessionLogPaths {
            markdown: tab.active_markdown_path(),
            jsonl: tab.jsonl_log_path.clone(),
        },
        live_usage_store,
        opencode_warning_emitted,
        opencode_host: (tab.harness == InteractiveHarness::OpenCode && tab.ask.is_none())
            .then(|| tab.opencode_host.clone())
            .flatten(),
    }
}

pub(super) struct CodexSessionTurnLaunch {
    fresh_ask: bool,
    dispatch_claimed: Arc<AtomicBool>,
    fallback: Option<Uuid>,
    ask: Option<AskKey>,
    _ask_lock: Option<Arc<crate::artifacts::TaskExecutionLock>>,
    harness: InteractiveHarness,
    project_environment: crate::project_environment::ProjectCommandEnvironment,
    steer: Option<mpsc::UnboundedReceiver<Steer>>,
    pub(super) identity: CodexSessionTurnIdentity,
    pub(super) cwd: Utf8PathBuf,
    pub(super) state_dir: Utf8PathBuf,
    pub(super) thread_id: Option<String>,
    pub(super) options: InteractiveLaunchOptions,
    pub(super) cancellation_token: CancellationToken,
    pub(super) codex_process_owner: Option<Arc<CodexProcessOwner>>,
    pub(super) muse_worker: Option<Arc<tokio::sync::Mutex<crate::muse::ChatWorker>>>,
    pub(super) muse_intent: crate::muse::PromptIntent,
    pub(super) output_buffer: SharedCodexSessionOutputBuffer,
    pub(super) log_paths: CodexSessionLogPaths,
    live_usage_store: Option<crate::acp::live_usage::LiveUsageStore>,
    opencode_warning_emitted: bool,
    opencode_host: Option<acp_chat_host::OpenCodeChatHost>,
}

#[cfg(test)]
pub(super) fn prepare_next_queued_codex_session_turn(
    tab_id: u64,
    tab: &mut CodexSessionTab,
) -> Option<CodexSessionTurnLaunch> {
    prepare_next_queued_codex_session_turn_with_store(tab_id, tab, None, false)
}

pub(super) fn prepare_next_queued_codex_session_turn_with_store(
    tab_id: u64,
    tab: &mut CodexSessionTab,
    live_usage_store: Option<crate::acp::live_usage::LiveUsageStore>,
    opencode_warning_emitted: bool,
) -> Option<CodexSessionTurnLaunch> {
    let queued_turn = tab.queued_turns.pop_front()?;
    if let Some(input) = queued_turn.input
        && !queued_turn.options.compact
    {
        let mut draft = tab.clone();
        draft.queued_turns.clear();
        draft.ask_lock = None;
        tab.pending_first_send = Some(PendingFirstSend::capture(draft, input));
    }
    let mut launch = begin_codex_session_turn(
        tab_id,
        tab,
        queued_turn.options,
        queued_turn.turn_index,
        live_usage_store,
        opencode_warning_emitted,
        Some(queued_turn.muse_intent),
    );
    launch.fallback = queued_turn.fallback;
    Some(launch)
}

fn finish_active_codex_session_turn(tab: &mut CodexSessionTab) {
    let background = tab.harness == InteractiveHarness::Muse && muse_background_active(tab);
    if tab.queued_turns.is_empty() {
        tab.ask_lock = None;
    }
    tab.pending_question = None;
    tab.pending_question_generation = None;
    tab.muse_question_identity = None;
    tab.muse_question_epoch = None;
    tab.muse_question_unavailable = false;
    tab.steer = None;
    tab.active_options = None;
    tab.active_tools = 0;
    tab.active_turn_generation = None;
    tab.active_turn_index = None;
    tab.status = if background {
        CodexSessionStatus::Running
    } else {
        CodexSessionStatus::Idle
    };
}

fn musebackground_question_generation(epoch: u64) -> u64 {
    (1u64 << 63) | (epoch & (u64::MAX >> 1))
}

fn close_pending_acp_exchange(tab: &mut CodexSessionTab) {
    if let Some(request) = &tab.pending_question
        && (request.kind.is_acp_question() || request.kind == HarnessQuestionKind::AcpForm)
        && let Some(id) = request.explain.as_deref()
    {
        let event = crate::user_questions::exchange(id, &request.question, None, true);
        let result = CodexSessionLogWriter::open(&CodexSessionLogPaths {
            markdown: tab.active_markdown_path(),
            jsonl: tab.jsonl_log_path.clone(),
        })
        .and_then(|mut writer| {
            writer.write_semantic_event(&event)?;
            Ok(writer.flush()?)
        });
        if let Err(err) = result {
            append_codex_session_failure(tab, &format!("Saving unanswered question failed: {err}"));
        }
        append_codex_session_semantic_event(tab, event);
    }
}

fn spawn_muse_worker_thread<F>(future: F)
where
    F: std::future::Future<Output = ()> + Send + 'static,
{
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build();
        if let Ok(runtime) = runtime {
            runtime.block_on(future);
        }
    });
}

pub(super) fn spawn_muse_stop_auto_turn(worker: Arc<tokio::sync::Mutex<crate::muse::ChatWorker>>) {
    spawn_muse_worker_thread(async move {
        let mut guard = worker.lock().await;
        let _ = guard.stop_auto_turn().await;
    });
}

pub(super) fn spawn_muse_discard_unconfirmed(
    worker: Arc<tokio::sync::Mutex<crate::muse::ChatWorker>>,
) {
    spawn_muse_worker_thread(async move {
        let mut guard = worker.lock().await;
        let _ = guard.discard_unconfirmed().await;
    });
}

pub(super) fn spawn_muse_stop_host(worker: Arc<tokio::sync::Mutex<crate::muse::ChatWorker>>) {
    spawn_muse_worker_thread(async move {
        let mut guard = worker.lock().await;
        let _ = guard.stop_host().await;
    });
}

pub(super) fn spawn_muse_fresh_after_shutdown(
    worker: Arc<tokio::sync::Mutex<crate::muse::ChatWorker>>,
    tab_id: u64,
    prompt: String,
    replay: bool,
    app_tx: mpsc::UnboundedSender<TuiMessage>,
) {
    spawn_muse_worker_thread(async move {
        crate::muse::shutdown_worker(&worker).await;
        let _ = app_tx.send(TuiMessage::MuseFreshReady {
            tab_id,
            prompt,
            replay,
        });
    });
}

pub(super) fn spawn_muse_cancel_blocked(worker: Arc<tokio::sync::Mutex<crate::muse::ChatWorker>>) {
    spawn_muse_worker_thread(async move {
        let mut guard = worker.lock().await;
        let _ = guard.resolve_blocked_cancel().await;
    });
}

impl TuiApp {
    /// Stop one chat's persistent Muse host off the UI thread.
    pub(super) fn shutdown_muse_worker(
        &self,
        worker: Arc<tokio::sync::Mutex<crate::muse::ChatWorker>>,
    ) {
        spawn_muse_worker_thread(async move {
            crate::muse::shutdown_worker(&worker).await;
        });
    }

    /// Application-exit teardown: every live Muse host shuts down
    /// concurrently with the existing bounded timeouts.
    pub(super) async fn shutdown_all_muse_workers(&mut self) {
        // Drop UI question senders first so a worker blocked presenting a
        // background question can observe shutdown instead of holding its
        // lock while no UI remains to answer it.
        for tab in &mut self.tabs {
            if let MainTabKind::CodexSession(chat) = &mut tab.kind {
                chat.cancellation_token.cancel();
                chat.pending_question = None;
                chat.pending_question_generation = None;
                chat.muse_question_identity = None;
                chat.muse_question_epoch = None;
                chat.muse_question_unavailable = false;
            }
        }
        let workers: Vec<_> = self
            .tabs
            .iter()
            .filter_map(|tab| match &tab.kind {
                MainTabKind::CodexSession(chat) => chat.muse_worker.clone(),
                _ => None,
            })
            .collect();
        let mut tasks = tokio::task::JoinSet::new();
        for worker in workers {
            tasks.spawn(async move {
                crate::muse::shutdown_worker(&worker).await;
            });
        }
        while tasks.join_next().await.is_some() {}
    }
}

pub(super) fn muse_snapshot_of(chat: &CodexSessionTab) -> Option<crate::muse::WorkerSnapshot> {
    chat.muse_snapshot
        .as_ref()
        .and_then(|snapshot| snapshot.lock().ok().map(|guard| guard.clone()))
}

pub(super) fn muse_background_active(chat: &CodexSessionTab) -> bool {
    chat.muse_background_active
        || muse_snapshot_of(chat).is_some_and(|snapshot| snapshot.background_active)
}

pub(super) fn muse_background_busy(chat: &CodexSessionTab) -> bool {
    muse_background_active(chat)
        || chat.pending_question.is_some()
        || muse_snapshot_of(chat)
            .is_some_and(|snapshot| snapshot.background_active || snapshot.blocked)
}

pub(super) fn muse_background_work_description(chat: &CodexSessionTab) -> String {
    let snapshot = muse_snapshot_of(chat);
    let Some(snapshot) = snapshot else {
        return "background work".to_owned();
    };
    if let Some(turn) = snapshot.auto_turn.as_deref() {
        return format!("automatic turn {turn}");
    }
    if snapshot.background_waiting {
        return "a provider request waiting for input".to_owned();
    }
    if snapshot.blocked || snapshot.blocked_unavailable {
        return "an unresolved background request".to_owned();
    }
    "background work".to_owned()
}

fn stop_active_codex_session_turn(tab: &mut CodexSessionTab) {
    tab.ask_lock = None;
    tab.pending_question = None;
    tab.pending_question_generation = None;
    tab.muse_question_identity = None;
    tab.muse_question_epoch = None;
    tab.muse_question_unavailable = false;
    tab.pending_question_generation = None;
    tab.muse_question_identity = None;
    tab.muse_question_epoch = None;
    tab.muse_question_unavailable = false;
    tab.steer = None;
    tab.active_options = None;
    tab.active_tools = 0;
    tab.active_turn_generation = None;
    tab.active_turn_index = None;
    tab.status = CodexSessionStatus::Idle;
}

fn fail_active_codex_session_turn(tab: &mut CodexSessionTab, error: &str) {
    tab.ask_lock = None;
    tab.pending_question = None;
    tab.pending_question_generation = None;
    tab.muse_question_identity = None;
    tab.muse_question_epoch = None;
    tab.muse_question_unavailable = false;
    tab.steer = None;
    tab.active_options = None;
    tab.active_tools = 0;
    tab.active_turn_generation = None;
    tab.active_turn_index = None;
    append_codex_session_failure(tab, error);
    tab.status = CodexSessionStatus::Failed(error.to_owned());
}

pub(super) fn kill_running_codex_session(tab: &mut CodexSessionTab) {
    tab.queued_turns.clear();
    tab.cancellation_token.cancel();
    stop_active_codex_session_turn(tab);
    tab.status = CodexSessionStatus::Failed("killed".to_owned());
}

/// Output-buffer generation for chat-scoped Muse background events.
/// Active Forgra turns start at generation 1, so zero is unambiguous.
pub(super) const MUSE_BACKGROUND_TURN_GENERATION: u64 = 0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct CodexSessionTurnIdentity {
    pub(super) tab_id: u64,
    pub(super) session_id: Uuid,
    pub(super) turn_index: u32,
    pub(super) turn_generation: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct CodexSessionLogPaths {
    pub(super) markdown: Utf8PathBuf,
    pub(super) jsonl: Utf8PathBuf,
}

fn spawn_codex_session_turn(
    launch: CodexSessionTurnLaunch,
    app_tx: mpsc::UnboundedSender<TuiMessage>,
) {
    let identity = launch.identity;
    thread::spawn(move || {
        let runtime = match tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        {
            Ok(runtime) => runtime,
            Err(error) => {
                drop(launch);
                let _ = app_tx.send(codex_session_event_message(
                    identity,
                    CodexSessionEvent::Failed {
                        error: format!("starting Codex runtime failed: {error}"),
                    },
                ));
                return;
            }
        };
        // Finish dropping the launch (including its Ask execution lock) before
        // the UI can mark the tab idle and accept the next reply.
        let event = runtime
            .block_on(async {
                if launch.harness != InteractiveHarness::Codex {
                    let (persisted, receipt) = tokio::sync::oneshot::channel();
                    app_tx
                        .send(codex_session_event_message(
                            identity,
                            CodexSessionEvent::AcpLaunchStarted(persisted),
                        ))
                        .map_err(|_| anyhow!("Interactive session closed"))?;
                    receipt.await.context("Could not save turn generation")??;
                }
                run_codex_session_turn(launch, app_tx.clone()).await
            })
            .unwrap_or_else(|error| CodexSessionEvent::Failed {
                error: format!("{error:#}"),
            });
        let _ = app_tx.send(codex_session_event_message(identity, event));
    });
}

fn codex_session_event_message(
    identity: CodexSessionTurnIdentity,
    event: CodexSessionEvent,
) -> TuiMessage {
    TuiMessage::Session(TuiSessionMessage::CodexEvent { identity, event })
}

async fn persist_ask_opened(
    app_tx: &mpsc::UnboundedSender<TuiMessage>,
    identity: CodexSessionTurnIdentity,
    thread_id: String,
    notice: Option<String>,
) -> Result<()> {
    let (persisted, receipt) = tokio::sync::oneshot::channel();
    app_tx
        .send(codex_session_event_message(
            identity,
            CodexSessionEvent::AskOpened {
                thread_id,
                notice,
                persisted,
            },
        ))
        .map_err(|_| anyhow!("Ask session closed"))?;
    receipt
        .await
        .context("Could not save Ask session identity")?
}

async fn checkout_chat_worker(
    owner: &Arc<CodexProcessOwner>,
    cancellation: &CancellationToken,
) -> Result<Option<CodexPooledClient>> {
    let mut client = tokio::select! {
        biased;
        _ = cancellation.cancelled() => return Ok(None),
        client = owner.checkout() => client?,
    };
    if cancellation.is_cancelled() {
        return Ok(None);
    }
    client.initialize().await?;
    Ok((!cancellation.is_cancelled()).then_some(client))
}

// Read the durable choice on the provider worker, including for queued turns.
// PromptSent (or terminal success recovery) consumes it after submission.
fn apply_pending_handoff(launch: &mut CodexSessionTurnLaunch) -> Result<bool> {
    if launch.ask.is_some() || launch.options.compact || launch.options.provider_command {
        return Ok(false);
    }
    let path = interactive_session_metadata_path(&launch.state_dir, launch.identity.session_id);
    if !path.try_exists()? {
        return Ok(false);
    }
    let Some(history) = read_interactive_session(&path)?.pending_handoff else {
        return Ok(false);
    };
    launch.thread_id = None;
    launch.codex_process_owner = None;
    let options = &mut launch.options;
    options
        .display_prompt
        .get_or_insert_with(|| options.prompt.clone());
    options.prompt = format!(
        "Previous conversation:{history}\n\nCurrent question:\n{}",
        options.prompt
    );
    Ok(true)
}

pub(super) async fn run_codex_session_turn(
    mut launch: CodexSessionTurnLaunch,
    app_tx: mpsc::UnboundedSender<TuiMessage>,
) -> Result<CodexSessionEvent> {
    if launch.cancellation_token.is_cancelled() {
        return Ok(CodexSessionEvent::Stopped);
    }
    if launch.ask.is_none() {
        chat_tree::check_launch(&launch.state_dir, launch.identity.session_id, &launch.cwd)?;
    }
    launch.options.check_launch_settings(launch.harness)?;
    launch.options.verify_permissions(&launch.cwd)?;
    if let Some(target) = &launch.options.review
        && !target.prepare(&launch.cwd, &mut launch.options.prompt, launch.harness)?
    {
        return Ok(CodexSessionEvent::EmptyReview);
    }
    if let Some(key) = launch.ask {
        key.checkout(&launch.state_dir, &launch.cwd)?;
    }
    let handoff = apply_pending_handoff(&mut launch)?;
    if launch.harness == InteractiveHarness::Muse {
        return muse_chat::run(launch, app_tx, handoff).await;
    }
    if launch.harness.is_acp() {
        return run_acp_chat(launch, app_tx, handoff).await;
    }
    let CodexSessionTurnLaunch {
        dispatch_claimed,
        fallback,
        steer,
        ask,
        identity,
        cwd,
        state_dir,
        thread_id,
        mut options,
        project_environment,
        cancellation_token,
        codex_process_owner,
        output_buffer,
        log_paths,
        ..
    } = launch;
    let reopening = ask.is_none() && thread_id.is_some() && codex_process_owner.is_none();
    let codex_process_owner = match codex_process_owner {
        Some(owner) => owner,
        None => {
            CodexProcessPool::new().acquire_owner_with_environment(&cwd, project_environment)?
        }
    };
    let Some(mut client) = checkout_chat_worker(&codex_process_owner, &cancellation_token).await?
    else {
        return Ok(CodexSessionEvent::Stopped);
    };
    let process_info = client.process_info().await?;
    if cancellation_token.is_cancelled() {
        return Ok(CodexSessionEvent::Stopped);
    }
    let mut log_writer = CodexSessionLogWriter::open(&log_paths)?;
    let prior_request_usage = if let Some(key) = ask {
        key.prior_usage(&state_dir)?
    } else {
        read_json::<InteractiveSessionRecord>(interactive_session_metadata_path(
            &state_dir,
            identity.session_id,
        ))
        .map(|record| {
            record
                .turns
                .into_iter()
                .flat_map(|turn| turn.request_usage)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default()
    };
    let mut usage_tracker = CodexUsageTracker::seeded_from(&prior_request_usage);
    push_codex_session_output(
        &output_buffer,
        identity.turn_generation,
        &codex_process_log_line(client.checkout_kind(), &process_info),
    );
    if cancellation_token.is_cancelled() {
        let _ = log_writer.flush();
        return Ok(CodexSessionEvent::Stopped);
    }
    let requested_service_tier = codex_requested_service_tier_label(&options).to_owned();
    let (mut approval, _) = options.turn_approval();
    let resumed = if let Some(thread_id) = thread_id {
        const RESUME_FAILURE: &str = "Cannot resume the saved Codex thread in this directory. Use Continue with saved chat context from the palette, /fresh or /clear.";
        let service_tier = options.harness_options.codex_speed().wire_value();
        let mut params = json!({"threadId":thread_id,"cwd":cwd.as_str(),"serviceTier":service_tier,"sandbox":approval.sandbox.cli_value(),"approvalPolicy":"on-request"});
        if let Some(model) = &options.harness_options.model {
            params["model"] = json!(model);
        }
        effort::configure_thread(&mut params, codex_session_effort(&options));
        match crate::harness_adapters::approval::open_codex(
            &mut client,
            params,
            &cwd,
            &mut approval,
            CODEX_SESSION_METHOD_TIMEOUT,
        )
        .await
        {
            Ok(response)
                if (!reopening
                    || response.get("cwd").is_some()
                    || response.pointer("/thread/cwd").is_some())
                    && (response.pointer("/thread/id").and_then(Value::as_str)
                        == Some(&thread_id)
                        && [response.get("cwd"), response.pointer("/thread/cwd")]
                            .into_iter()
                            .flatten()
                            .all(|value| {
                                value.as_str().is_some_and(|reported| {
                                    Utf8Path::new(reported) == cwd.as_path()
                                })
                            })) =>
            {
                Some((thread_id, response))
            }
            Ok(_) if ask.is_none() => bail!(RESUME_FAILURE),
            Err(error) if ask.is_none() => {
                return Err(codex_thread_failure(error, &options).context(RESUME_FAILURE));
            }
            Err(error)
                if error
                    .downcast_ref::<crate::codex_app_server::CodexAppServerMethodRejected>()
                    .is_some_and(|rejection| !rejection.thread_unavailable) =>
            {
                return Err(codex_thread_failure(error, &options));
            }
            _ => {
                // Discard workers with a poisoned connection or a mismatched
                // workspace. Drop the serialization guard before checkout.
                client.evict();
                drop(client);
                let Some(replacement) =
                    checkout_chat_worker(&codex_process_owner, &cancellation_token).await?
                else {
                    return Ok(CodexSessionEvent::Stopped);
                };
                client = replacement;
                None
            }
        }
    } else {
        None
    };
    let marker = launch_prompt_marker(identity.turn_generation, &options);
    let mut notice = None;
    let (thread_id, thread_response) = if let Some(resumed) = resumed {
        resumed
    } else {
        let params = codex_session_thread_start_params(&cwd, &options, &approval);
        if let Some(key) = ask {
            if cancellation_token.is_cancelled() {
                return Ok(CodexSessionEvent::Stopped);
            }
            notice = Some(key.saved_context(&state_dir, &mut options)?);
            usage_tracker = CodexUsageTracker::default();
        }
        let thread = crate::harness_adapters::approval::open_codex(
            &mut client,
            params,
            &cwd,
            &mut approval,
            CODEX_SESSION_METHOD_TIMEOUT,
        )
        .await
        .map_err(|error| codex_thread_failure(error, &options))?;
        let id = thread
            .pointer("/thread/id")
            .and_then(Value::as_str)
            .context("Codex app-server thread/start response missing thread.id")?
            .to_owned();
        (id, thread)
    };
    if options.permissions.is_some() {
        crate::harness_adapters::approval::check_codex_chat(
            &thread_response,
            &cwd,
            approval.sandbox,
        )?;
    }
    if approval.reason.is_some() || approval.effective.is_provider_auto() {
        let event = crate::artifacts::TranscriptEvent::tool_output(
            Some("approval".into()),
            Some("codex".into()),
            approval.notice(false),
        );
        log_writer.write_semantic_event(&event)?;
        push_persisted_event(
            &log_writer.markdown,
            &output_buffer,
            identity.turn_generation,
            event,
        );
    }
    let _ = app_tx.send(codex_session_event_message(
        identity,
        CodexSessionEvent::Approval(approval.clone()),
    ));
    let effective_service_tier = effective_service_tier_from_value(&thread_response);
    set_codex_session_usage_context(&mut usage_tracker, &thread_response, &options);
    let (persisted, receipt) = tokio::sync::oneshot::channel();
    app_tx
        .send(codex_session_event_message(
            identity,
            CodexSessionEvent::Started {
                owner: Some(codex_process_owner),
                persisted,
                thread_id: thread_id.clone(),
                requested_service_tier: requested_service_tier.clone(),
                effective_service_tier: effective_service_tier.clone(),
            },
        ))
        .context("session owner closed")?;
    receipt
        .await
        .context("native thread persistence interrupted")?
        .context("Cannot save native thread")?;
    if cancellation_token.is_cancelled() {
        let _ = log_writer.flush();
        return Ok(CodexSessionEvent::Stopped);
    }
    // Once turn/start is sent the provider may already be processing it.
    let mut params = codex_session_turn_start_params(&cwd, &options, &thread_id, &approval)?;
    let model = options
        .harness_options
        .model
        .as_deref()
        .or_else(|| thread_response["model"].as_str());
    effort::use_thread_model(&mut params, model);
    if let Some(id) = fallback {
        steering::save_delivery(&app_tx, identity, id, Delivery::Dispatched).await?;
    }
    if let Err(error) = options.verify_permissions(&cwd) {
        if let Some(id) = fallback {
            steering::save_delivery(&app_tx, identity, id, Delivery::NotSent).await?;
        }
        return Err(error);
    }
    if cancellation_token.is_cancelled() || dispatch_claimed.swap(true, Ordering::AcqRel) {
        return Ok(CodexSessionEvent::Stopped);
    }
    let turn = if options.compact {
        client
            .compact_start(thread_id.clone(), CODEX_SESSION_METHOD_TIMEOUT)
            .await
    } else {
        client
            .turn_start(params, CODEX_SESSION_METHOD_TIMEOUT)
            .await
    };
    // A lost acknowledgement does not prove the prompt was never delivered.
    if let Some(event) = marker {
        log_writer.write_semantic_event(&event)?;
    }
    if let Some(note) =
        effort::unsupported(&state_dir, model, options.harness_options.effort.as_deref())
    {
        let event =
            crate::artifacts::TranscriptEvent::tool_output(None, Some("codex".into()), note);
        log_writer.write_semantic_event(&event)?;
        push_persisted_event(
            &log_writer.markdown,
            &output_buffer,
            identity.turn_generation,
            event,
        );
    }
    let turn =
        turn.map_err(|error| effort::failure(error, model, codex_session_effort(&options)))?;
    if let Some(id) = fallback
        && let Err(error) = steering::save_delivery(&app_tx, identity, id, Delivery::Queued).await
    {
        client.evict();
        return Err(error);
    }
    let turn_effective_service_tier = effective_service_tier_from_value(&turn);
    if let Some(effective) = turn_effective_service_tier.as_ref() {
        let _ = app_tx.send(codex_session_event_message(
            identity,
            CodexSessionEvent::ServiceTierUpdated {
                effective_service_tier: effective.clone(),
            },
        ));
    }
    let turn_id = turn
        .get("turn")
        .and_then(|turn| turn.get("id"))
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("Codex app-server turn/start response missing turn.id"))?
        .to_owned();
    let _ = app_tx.send(codex_session_event_message(
        identity,
        CodexSessionEvent::PromptSent,
    ));
    // A fresh thread owns the conversation only once it has the saved context.
    if ask.is_some() {
        persist_ask_opened(&app_tx, identity, thread_id.clone(), notice).await?;
    }
    set_codex_session_usage_context(&mut usage_tracker, &turn, &options);
    let result = wait_for_codex_session_turn(
        &mut client,
        steer,
        CodexSessionTurnContext {
            evidence: Some(effort::Evidence::started(&turn, &thread_id)),
            harness: InteractiveHarness::Codex,
            ask,
            identity,
            base_dir: &cwd,
            state_dir: &state_dir,
            options: &options,
            cancellation_token,
            output_buffer: &output_buffer,
            app_tx: app_tx.clone(),
        },
        &mut log_writer,
        CodexProviderTurn {
            thread_id: &thread_id,
            turn_id,
            approval,
            model,
        },
        &mut usage_tracker,
    )
    .await;
    if result.is_err() {
        // A failed receipt (including a dropped generation) can leave the turn running.
        client.evict();
    }
    let _ = log_writer.flush();
    result
}

// Only the display copy loses the approval parameters. Execution updates share its item ID.
fn project_approved_command(event: &mut crate::artifacts::TranscriptEvent) {
    use crate::artifacts::TranscriptEvent;
    if let TranscriptEvent::ToolCall {
        method,
        command,
        item_id,
        ..
    } = event
        && method == "item/commandExecution/requestApproval"
        && (command.is_some() || item_id.as_deref().is_some_and(|id| !id.trim().is_empty()))
    {
        *event = TranscriptEvent::tool_output(
            Some("item/commandExecution/approved".into()),
            Some("command".into()),
            String::new(),
        )
        .with_command(command.clone())
        .with_item_id(item_id.clone());
    }
}

pub(super) fn project_saved_commands(
    record: &InteractiveSessionRecord,
    events: &mut [crate::artifacts::TranscriptEvent],
) {
    if record.harness != InteractiveHarness::Codex {
        return;
    }
    for event in events {
        let crate::artifacts::TranscriptEvent::ToolCall { method, params, .. } = event else {
            continue;
        };
        if method != "item/commandExecution/requestApproval" {
            continue;
        }
        let Some(thread) = params["threadId"].as_str().filter(|s| !s.trim().is_empty()) else {
            continue;
        };
        let Some(turn) = params["turnId"].as_str().filter(|s| !s.trim().is_empty()) else {
            continue;
        };
        // Tail reads can omit entire turns. Only exact, unique usage evidence is reliable.
        let mut matches = record.turns.iter().filter(|t| {
            t.request_usage.iter().any(|usage| {
                usage.thread_id.as_deref() == Some(thread) && usage.turn_id.as_deref() == Some(turn)
            })
        });
        if let Some(launch) = matches.next().and_then(|t| record.plan_launch(t))
            && matches.next().is_none()
            && launch
                .native_thread
                .as_deref()
                .is_none_or(|id| id == thread)
            && launch.harness_options.full_access_requested()
        {
            project_approved_command(event);
        }
    }
}

struct CodexSessionTurnContext<'a> {
    evidence: Option<effort::Evidence>,
    harness: InteractiveHarness,
    ask: Option<AskKey>,
    identity: CodexSessionTurnIdentity,
    base_dir: &'a Utf8Path,
    state_dir: &'a Utf8Path,
    options: &'a InteractiveLaunchOptions,
    cancellation_token: CancellationToken,
    output_buffer: &'a SharedCodexSessionOutputBuffer,
    app_tx: mpsc::UnboundedSender<TuiMessage>,
}

impl<'a> CodexSessionTurnContext<'a> {
    fn images(&self) -> image_history::ImageStore {
        let id = self.identity;
        image_history::ImageStore::turn(
            self.state_dir,
            id.session_id,
            id.turn_index,
            id.turn_generation,
            self.ask,
        )
    }

    fn publish_tools(&self, count: usize) {
        let _ = self.app_tx.send(codex_session_event_message(
            self.identity,
            CodexSessionEvent::ActiveTools(count),
        ));
    }

    fn approval_context(&self) -> CodexSessionApprovalContext<'a> {
        CodexSessionApprovalContext {
            identity: self.identity,
            base_dir: self.base_dir,
            options: self.options,
            cancellation_token: self.cancellation_token.clone(),
            output_buffer: Some(self.output_buffer),
            app_tx: self.app_tx.clone(),
        }
    }
}

pub(super) struct CodexSessionApprovalContext<'a> {
    pub(super) identity: CodexSessionTurnIdentity,
    pub(super) base_dir: &'a Utf8Path,
    pub(super) options: &'a InteractiveLaunchOptions,
    pub(super) cancellation_token: CancellationToken,
    pub(super) output_buffer: Option<&'a SharedCodexSessionOutputBuffer>,
    pub(super) app_tx: mpsc::UnboundedSender<TuiMessage>,
}

pub(super) struct CodexSessionApprovalRequest<'a> {
    pub(super) context: CodexSessionApprovalContext<'a>,
    pub(super) method: &'a str,
    pub(super) params: &'a Value,
}

struct CodexSessionLogWriter {
    markdown: BatchedTranscriptWriter,
    jsonl: BatchedTranscriptWriter,
    sensitive_input: Option<String>,
}

impl CodexSessionLogWriter {
    fn open(paths: &CodexSessionLogPaths) -> Result<Self> {
        let markdown = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&paths.markdown)
            .with_context(|| format!("opening Codex session markdown log {}", paths.markdown))?;
        let jsonl = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&paths.jsonl)
            .with_context(|| format!("opening Codex session JSONL log {}", paths.jsonl))?;
        Ok(Self {
            markdown: BatchedTranscriptWriter::new(markdown),
            jsonl: BatchedTranscriptWriter::new(jsonl),
            sensitive_input: None,
        })
    }

    fn write_semantic_event(&mut self, event: &crate::artifacts::TranscriptEvent) -> Result<()> {
        let encoded = encode_transcript_event(event)?;
        self.markdown
            .write_all(encoded.as_bytes())
            .context("writing Codex session markdown log")?;
        if image_history::reference(event).is_some() {
            self.markdown
                .flush()
                .context("flushing assistant image reference")?;
        }
        Ok(())
    }

    fn write_raw_message(&mut self, message: &CodexAppServerMessage) -> Result<()> {
        // Codex echoes turn input in userMessage items, including turn summaries.
        let mut raw = std::borrow::Cow::Borrowed(message.raw());
        if let Some(input) = &self.sensitive_input
            && raw.contains(input)
        {
            raw = std::borrow::Cow::Owned(raw.replace(input, r#""[REDACTED]""#));
        }
        let raw = crate::log_redaction::provider_log(&raw);
        self.jsonl
            .write_all(raw.as_bytes())
            .and_then(|_| self.jsonl.write_all(b"\n"))
            .context("writing Codex session JSONL log")
    }

    fn flush(&mut self) -> io::Result<()> {
        self.markdown.flush().and_then(|_| self.jsonl.flush())
    }
}

fn is_plan_request(options: &InteractiveLaunchOptions) -> bool {
    options.preset == InteractivePreset::Plan && !options.compact && options.review.is_none()
}

struct ReplyCandidate {
    source: ReplySource,
    bytes: usize,
    digest: [u8; 32],
}

impl ReplyCandidate {
    fn new(source: ReplySource, body: &str) -> Self {
        use sha2::{Digest, Sha256};
        Self {
            source,
            bytes: body.len(),
            digest: Sha256::digest(body).into(),
        }
    }

    fn agent(text: &str) -> Self {
        Self::new(
            ReplySource::Agent {},
            &crate::log_redaction::redact_secrets(text),
        )
    }
}

fn persist_codex_session_terminal_success(
    context: &CodexSessionTurnContext<'_>,
    log_writer: &mut CodexSessionLogWriter,
    usage: StepUsageMetrics,
    request_usage: Vec<RequestUsageRecord>,
    proposal: Option<String>,
    reply: Option<ReplyCandidate>,
) -> Result<CodexSessionEvent> {
    if context.options.compact && usage.context_window_compactions == 0 {
        let event = crate::artifacts::TranscriptEvent::agent("\n\nCompaction unconfirmed\n\n");
        log_writer.write_semantic_event(&event)?;
        push_persisted_event(
            &log_writer.markdown,
            context.output_buffer,
            context.identity.turn_generation,
            event,
        );
    }
    log_writer
        .flush()
        .context("flushing retained Codex session output before terminal checkpoint")?;
    let completed_at = OffsetDateTime::now_utc();
    let requested_model =
        normalized_optional_value(context.options.harness_options.model.as_deref());
    let mut terminal_result = InteractiveSessionTerminalResult::successful(
        context.identity.session_id,
        context.identity.turn_index,
        context.identity.turn_generation,
        requested_model,
        completed_at,
        usage,
        request_usage,
    );
    let boundary = log_writer.markdown.boundary()?;
    terminal_result.reply = Some(match reply {
        Some(ReplyCandidate {
            source,
            bytes,
            digest,
        }) if !context.options.compact && (1..=tasks::COPY_LIMIT).contains(&bytes) => {
            ReplyMarker::Message {
                boundary,
                source,
                bytes,
                digest,
                proposal: proposal.is_some(),
            }
        }
        _ => ReplyMarker::Empty {},
    });
    if context.harness == InteractiveHarness::Muse {
        terminal_result.requested_effort = context.options.harness_options.effort.clone();
        terminal_result.effective_effort = terminal_result
            .request_usage
            .last()
            .and_then(|r| r.effective_effort.clone());
    }
    if let Some(evidence) = &context.evidence {
        terminal_result.requested_effort = Some(codex_session_effort(context.options).to_owned());
        terminal_result.effective_effort = evidence.effective();
    }
    if let Some(key) = context.ask {
        let dir = key.dir(context.state_dir);
        let transcript = ask_turn_paths(&dir, context.identity.turn_index).markdown;
        let partial = transcript.with_extension("partial");
        crate::artifacts::copy_file_atomic(&partial, &transcript)?;
        crate::artifacts::remove_file_if_exists(partial)?;
        let path = dir.join("terminal-result.json");
        read_terminal_result(&path, terminal_result.session_id, context.harness)?;
        write_json(path, &terminal_result)
    } else {
        save_interactive_session_terminal_result(
            context.state_dir,
            context.harness,
            &terminal_result,
        )
    }
    .with_context(|| {
        format!(
            "persisting Codex terminal checkpoint for session {} turn {} generation {}",
            context.identity.session_id,
            context.identity.turn_index,
            context.identity.turn_generation
        )
    })?;
    Ok(CodexSessionEvent::Finished {
        proposal,
        terminal: Box::new(terminal_result),
    })
}

struct CodexProviderTurn<'a> {
    thread_id: &'a str,
    turn_id: String,
    approval: crate::harness_adapters::approval::Resolution,
    model: Option<&'a str>,
}

async fn wait_for_codex_session_turn(
    client: &mut CodexPooledClient,
    mut steer: Option<mpsc::UnboundedReceiver<Steer>>,
    mut context: CodexSessionTurnContext<'_>,
    log_writer: &mut CodexSessionLogWriter,
    mut turn: CodexProviderTurn<'_>,
    usage_tracker: &mut CodexUsageTracker,
) -> Result<CodexSessionEvent> {
    loop {
        let batch = match read_codex_provider_turn(
            client,
            &mut steer,
            &mut context,
            log_writer,
            &turn,
            usage_tracker,
        )
        .await?
        {
            CodexProviderEnd::Stopped => return Ok(CodexSessionEvent::Stopped),
            CodexProviderEnd::Complete(proposal, reply) => {
                return persist_codex_session_terminal_success(
                    &context,
                    log_writer,
                    usage_tracker.snapshot(),
                    usage_tracker.request_usage(),
                    proposal,
                    reply,
                );
            }
            CodexProviderEnd::Questions(batch) => *batch,
        };

        context.publish_tools(0);
        // An async notification has no RPC to answer. Continue on the same thread
        // only after the previous provider turn has definitively ended.
        let mut answers = Vec::new();
        let mut sensitive = false;
        for question in std::iter::once(batch.first).chain(batch.remaining) {
            sensitive |= question.explain.as_ref().is_some_and(|e| e.secret);
            let text = question.question.clone();
            let answer =
                record_codex_input(&context, log_writer, usage_tracker, question, &text).await;
            if context.cancellation_token.is_cancelled() {
                return Ok(CodexSessionEvent::Stopped);
            }
            answers.push(json!({"question": text, "answer": answer?}));
        }
        let mut options = context.options.clone();
        options.skill = None;
        options.image_attachments.clear();
        options.prompt = format!(
            "My answers to your questions follow. Continue with these decisions.\n{}",
            serde_json::to_string(&answers)?
        );
        log_writer.sensitive_input = sensitive
            .then(|| serde_json::to_string(&options.prompt))
            .transpose()?;
        let continuation_approval = options.turn_approval().0;
        let mut params = codex_session_turn_start_params(
            context.base_dir,
            &options,
            turn.thread_id,
            &continuation_approval,
        )?;
        effort::use_thread_model(&mut params, turn.model);
        if context.cancellation_token.is_cancelled() {
            return Ok(CodexSessionEvent::Stopped);
        }
        let _ = context.app_tx.send(codex_session_event_message(
            context.identity,
            CodexSessionEvent::Progress(crate::agent_progress::Update::AnswerContinuation),
        ));
        options.verify_permissions(context.base_dir)?;
        let response = client
            .turn_start(params, CODEX_SESSION_METHOD_TIMEOUT)
            .await
            .map_err(|e| effort::failure(e, turn.model, codex_session_effort(&options)))?;
        turn.turn_id = response
            .pointer("/turn/id")
            .and_then(Value::as_str)
            .context("Codex answer continuation missing turn.id")?
            .to_owned();
        if let Some(evidence) = &mut context.evidence {
            evidence.continue_with(&response, turn.thread_id);
        }
        set_codex_session_usage_context(usage_tracker, &response, &options);
    }
}

enum CodexProviderEnd {
    Stopped,
    Complete(Option<String>, Option<ReplyCandidate>),
    Questions(Box<HarnessQuestionBatch>),
}

async fn read_codex_provider_turn(
    client: &mut CodexPooledClient,
    steer: &mut Option<mpsc::UnboundedReceiver<Steer>>,
    context: &mut CodexSessionTurnContext<'_>,
    log_writer: &mut CodexSessionLogWriter,
    turn: &CodexProviderTurn<'_>,
    usage_tracker: &mut CodexUsageTracker,
) -> Result<CodexProviderEnd> {
    let thread_id = turn.thread_id;
    let turn_id = turn.turn_id.as_str();
    let approval = &turn.approval;
    let model = turn.model;
    let mut questions = CodexAsyncQuestions::default();
    let mut question_deadline = None;
    let mut progress_model = model.map(str::to_owned);
    let progress = |update| {
        let _ = context.app_tx.send(codex_session_event_message(
            context.identity,
            CodexSessionEvent::Progress(update),
        ));
    };
    let mut reviews = crate::codex_semantic::ReviewDecisions::default();
    let mut tools = LiveTools::default();
    let mut compaction_notice_tracker = CodexContextCompactionTracker::default();
    let mut messages = crate::codex_semantic::AssistantMessages::default();
    let mut pending = std::collections::BTreeMap::<u64, (Uuid, tokio::time::Instant)>::new();
    let mut plan = is_plan_request(context.options)
        .then(crate::harness_adapters::CodexFinalMessageTracker::default);
    let images = context.images();
    messages
        .direct
        .bind(thread_id, turn_id, client.codex_home.clone());
    let mut stream = PlanStream {
        images: Some(images.clone()),
        ..Default::default()
    };
    let mut tool_output = crate::codex_semantic::ImageStreams::default();
    let mut proposal = None;
    let mut turn_complete = false;
    let mut interrupt = None;
    loop {
        if context.ask.is_some() && context.cancellation_token.is_cancelled() && interrupt.is_none()
        {
            let id = client.begin_turn_interrupt(thread_id, turn_id).await?;
            interrupt = Some((id, tokio::time::Instant::now() + Duration::from_secs(2)));
        }
        if interrupt.is_some_and(|(_, deadline)| tokio::time::Instant::now() >= deadline) {
            client.evict();
            return Ok(CodexProviderEnd::Stopped);
        }
        let now = tokio::time::Instant::now();
        while let Some((&rpc, &(id, deadline))) = pending.first_key_value() {
            if now < deadline {
                break;
            }
            pending.remove(&rpc);
            context.delivery(id, Delivery::Unconfirmed).await?;
        }
        if turn_complete && pending.is_empty() {
            return Ok(match questions.into_batch() {
                Some(batch) => CodexProviderEnd::Questions(Box::new(batch)),
                None => {
                    let reply = if proposal.is_some() {
                        Some(ReplyCandidate::new(
                            ReplySource::Plan {
                                turn: turn_id.to_string(),
                                revision: stream.revision,
                            },
                            &stream.visible,
                        ))
                    } else if !context.options.compact
                        && let Some(answer) = messages.image_answer()
                    {
                        let key = Uuid::new_v4().to_string();
                        let event = crate::artifacts::TranscriptEvent::tool_output(
                            Some(crate::codex_semantic::ASSISTANT_MESSAGE.into()),
                            None,
                            &answer,
                        )
                        .with_item_id(Some(key.clone()))
                        .with_status(Some("0".into()));
                        log_writer.write_semantic_event(&event)?;
                        push_persisted_event(
                            &log_writer.markdown,
                            context.output_buffer,
                            context.identity.turn_generation,
                            event,
                        );
                        Some(ReplyCandidate::new(
                            ReplySource::Assistant { key, revision: 0 },
                            &answer,
                        ))
                    } else {
                        messages
                            .final_reply()
                            .map(|(key, revision, bytes, digest)| ReplyCandidate {
                                source: ReplySource::Assistant { key, revision },
                                bytes,
                                digest,
                            })
                    };
                    CodexProviderEnd::Complete(proposal, reply)
                }
            });
        }
        if !turn_complete && question_deadline.is_some_and(|deadline| now >= deadline) {
            bail!("Codex did not confirm the turn ended after asking a question");
        }
        while !turn_complete
            && !questions.pending()
            && !context.cancellation_token.is_cancelled()
            && let Some(request) = steer.as_mut().and_then(|rx| rx.try_recv().ok())
        {
            let mut options = context.options.clone();
            options.prompt = request.prompt;
            options.image_attachments = request.images;
            options.skill = None;
            let input = codex_session_turn_input(context.base_dir, &options)?;
            context.delivery(request.id, Delivery::Dispatched).await?;
            if options.verify_permissions(context.base_dir).is_err() {
                context.delivery(request.id, Delivery::NotSent).await?;
                continue;
            }
            let rpc = client.begin_turn_steer(thread_id, turn_id, input).await?;
            pending.insert(
                rpc,
                (
                    request.id,
                    tokio::time::Instant::now() + CODEX_SESSION_METHOD_TIMEOUT,
                ),
            );
        }
        // Do not cancel an in-flight pooled read. It could already own the
        // last usage notification before the interrupt acknowledgement.
        let message = tokio::select! {
            _ = context.cancellation_token.cancelled(), if context.ask.is_none() => {
                let _ = client.turn_interrupt(thread_id, turn_id, Duration::from_secs(2)).await;
                return Ok(CodexProviderEnd::Stopped);
            }
            message = client.read_message(Duration::from_millis(250)) => match message {
                Ok(message) => message,
                Err(_) if turn_complete => {
                    client.evict();
                    for (_, (id, _)) in std::mem::take(&mut pending) {
                        context.delivery(id, Delivery::Unconfirmed).await?;
                    }
                    continue;
                }
                Err(error) => return Err(error),
            },
        };
        let Some(message) = message else {
            continue;
        };
        log_writer.write_raw_message(&message)?;
        if interrupt.is_some_and(|(id, _)| message.matches_response_id(id)) {
            return Ok(CodexProviderEnd::Stopped);
        }
        match message {
            CodexAppServerMessage::Notification { method, params, .. } => {
                if ["threadId", "thread_id"]
                    .iter()
                    .any(|key| params.get(*key).is_some_and(|id| id != thread_id))
                    || ["turnId", "turn_id"]
                        .iter()
                        .any(|key| params.get(*key).is_some_and(|id| id != turn_id))
                {
                    continue;
                }
                if method == "turn/completed" && params["turn"]["id"] != turn_id {
                    continue;
                }
                // Steering acknowledgements can keep the reader alive after the
                // terminal summary. Late items cannot revise that turn's answer.
                if turn_complete && (method.starts_with("item/") || method == "turn/completed") {
                    continue;
                }
                if !turn_complete {
                    if let Some(count) = tools.codex(&method, &params, thread_id, turn_id) {
                        context.publish_tools(count);
                    }
                    questions.observe(&method, &params, |_| {})?;
                }
                if !turn_complete
                    && questions.pending()
                    && question_deadline.is_none()
                    && method != "turn/completed"
                    && !context.cancellation_token.is_cancelled()
                {
                    client.begin_turn_interrupt(thread_id, turn_id).await?;
                    question_deadline =
                        Some(tokio::time::Instant::now() + CODEX_SESSION_METHOD_TIMEOUT);
                }
                reviews.observe(&method, &params);
                if !questions.pending()
                    && let Some(plan) = &mut plan
                    && let Some(event) = stream.observe(plan, &method, &params, turn_id)
                {
                    for event in std::iter::once(event).chain(stream.references.drain(..)) {
                        log_writer.write_semantic_event(&event)?;
                        push_persisted_event(
                            &log_writer.markdown,
                            context.output_buffer,
                            context.identity.turn_generation,
                            event,
                        );
                    }
                }
                if let Some(evidence) = &mut context.evidence {
                    evidence.observe(&method, &params, thread_id, turn_id);
                }
                if method == "thread/settings/updated"
                    && let Some(effective_service_tier) =
                        effective_service_tier_from_settings(&params)
                {
                    let _ = context.app_tx.send(codex_session_event_message(
                        context.identity,
                        CodexSessionEvent::ServiceTierUpdated {
                            effective_service_tier,
                        },
                    ));
                }
                if let Some(update) =
                    crate::agent_progress::codex(&method, &params, thread_id, turn_id)
                {
                    progress(update);
                }
                if method == "thread/settings/updated"
                    && params["threadId"] == thread_id
                    && params.get("turnId").is_none_or(|id| id == turn_id)
                {
                    let settings = params.get("threadSettings").unwrap_or(&params);
                    if let Some(model) = ["model", "modelId", "model_id"]
                        .iter()
                        .find_map(|key| settings[*key].as_str())
                        .filter(|s| !s.is_empty())
                        && progress_model.as_deref() != Some(model)
                    {
                        progress_model = Some(model.to_owned());
                        progress(crate::agent_progress::Update::Context(None));
                    }
                }
                if let Some(usage) = usage_tracker.observe_notification(&method, &params) {
                    let _ = context.app_tx.send(codex_session_event_message(
                        context.identity,
                        CodexSessionEvent::UsageUpdated {
                            usage,
                            request_usage: usage_tracker.request_usage(),
                            persisted: None,
                        },
                    ));
                }
                if let Some(key) =
                    compaction_notice_tracker.observe_notification(method.as_str(), &params)
                {
                    if !key.matches(thread_id, turn_id) {
                        continue;
                    }
                    progress(crate::agent_progress::Update::Context(None));
                    let event = key.into_transcript_notice();
                    log_writer.write_semantic_event(&event)?;
                    push_persisted_event(
                        &log_writer.markdown,
                        context.output_buffer,
                        context.identity.turn_generation,
                        event,
                    );
                }
                // The dialog records the question and answer together. Ignore
                // duplicate assistant output while the interrupt is in flight.
                if questions.pending()
                    && matches!(
                        method.as_str(),
                        "item/agentMessage/delta" | "item/plan/delta"
                    )
                {
                    continue;
                }
                let mut events = messages.observe_images(&method, &params, Some(&images));
                for (tail, metadata) in tool_output.finish(&method, &params) {
                    if let Some(metadata) = metadata {
                        events.push(metadata.into_event(tail));
                    }
                }
                if method != "item/agentMessage/delta"
                    && !(plan.is_some() && method == "item/plan/delta")
                    && let Some(mut event) =
                        codex_notification_transcript_event(&method, &params, "")
                {
                    if method.ends_with("/outputDelta") || method == "item/plan/delta" {
                        tool_output.filter_event(&method, &params, &mut event);
                    }
                    events.push(event);
                }
                for event in events {
                    log_writer.write_semantic_event(&event)?;
                    push_persisted_event(
                        &log_writer.markdown,
                        context.output_buffer,
                        context.identity.turn_generation,
                        event,
                    );
                }
                if let Some(chunk) = codex_session_notification_output(method.as_str(), &params) {
                    push_codex_session_output(
                        context.output_buffer,
                        context.identity.turn_generation,
                        chunk,
                    );
                }
                match method.as_str() {
                    "turn/completed"
                        if params
                            .get("turn")
                            .and_then(|turn| turn.get("id"))
                            .and_then(Value::as_str)
                            == Some(turn_id) =>
                    {
                        if interrupt.is_some() {
                            continue;
                        }
                        if let Some(turn) = params.get("turn") {
                            let model = context.options.harness_options.model.as_deref();
                            let requested = codex_session_effort(context.options);
                            proposal = plan
                                .take()
                                .map(|_| stream.visible.trim().to_owned())
                                .filter(|s| !s.is_empty());
                            if question_deadline.is_none() || turn["status"] != "interrupted" {
                                ensure_codex_session_turn_succeeded(turn)
                                    .map_err(|error| effort::failure(error, model, requested))?;
                            }
                            if let Some(note) = context
                                .evidence
                                .as_ref()
                                .and_then(|e| e.mismatch(model, requested))
                            {
                                let event = crate::artifacts::TranscriptEvent::tool_output(
                                    None,
                                    Some("codex".into()),
                                    note,
                                );
                                log_writer.write_semantic_event(&event)?;
                                push_persisted_event(
                                    &log_writer.markdown,
                                    context.output_buffer,
                                    context.identity.turn_generation,
                                    event,
                                );
                            }
                        } else {
                            bail!("Codex app-server turn completed notification missing turn");
                        }
                        turn_complete = true;
                    }
                    "turn/completed" => {}
                    _ => {}
                }
            }
            CodexAppServerMessage::Request {
                id, method, params, ..
            } => {
                if interrupt.is_some()
                    || questions.pending()
                    || params.get("threadId").is_some_and(|id| id != thread_id)
                    || params.get("turnId").is_some_and(|id| id != turn_id)
                {
                    client.respond_unsupported(&id, &method).await?;
                    continue;
                }
                if method != "item/tool/requestUserInput" {
                    let mut event = codex_request_transcript_event(&method, &params);
                    log_writer.write_semantic_event(&event)?;
                    if context.options.harness_options.full_access_requested() {
                        project_approved_command(&mut event);
                    }
                    push_persisted_event(
                        &log_writer.markdown,
                        context.output_buffer,
                        context.identity.turn_generation,
                        event,
                    );
                    if context.ask.is_some() {
                        // The UI appends the user's answer through a separate handle.
                        log_writer.flush()?;
                    }
                }
                let denial = if approval.denies_write(&method, &params) {
                    codex_approval_response_payload(&method, false, &params)
                } else {
                    reviews.denial(&method, &params)
                };
                if let Some(denial) = denial {
                    client.respond_result(&id, denial).await?;
                    continue;
                }
                // The reader cannot consume acknowledgements during a modal dialog.
                let paused = tokio::time::Instant::now();
                let result = handle_codex_session_server_request(
                    client,
                    context,
                    log_writer,
                    &id,
                    &method,
                    &params,
                    usage_tracker,
                )
                .await;
                let elapsed = paused.elapsed();
                for (_, deadline) in pending.values_mut() {
                    *deadline += elapsed;
                }
                if context.cancellation_token.is_cancelled() {
                    continue;
                }
                result?;
            }
            CodexAppServerMessage::Response {
                id, result, error, ..
            } => {
                if let Some((id, _)) = id.as_u64().and_then(|rpc| pending.remove(&rpc)) {
                    let state = steering::codex_delivery(turn_id, result.as_ref(), error.as_ref());
                    context.delivery(id, state).await?;
                }
            }
            CodexAppServerMessage::Invalid { raw } => {
                push_codex_session_output(
                    context.output_buffer,
                    context.identity.turn_generation,
                    &format!("\n{raw}\n"),
                );
            }
        }
    }
}

pub(super) fn codex_session_notification_output<'a>(
    method: &str,
    params: &'a Value,
) -> Option<&'a str> {
    match method {
        "item/agentMessage/delta"
        | "item/plan/delta"
        | "item/commandExecution/outputDelta"
        | "command/exec/outputDelta"
        | "process/outputDelta"
        | "item/fileChange/outputDelta" => params
            .get("delta")
            .or_else(|| params.get("output"))
            .and_then(Value::as_str),
        _ => None,
    }
}

async fn handle_codex_session_server_request(
    client: &mut CodexPooledClient,
    context: &CodexSessionTurnContext<'_>,
    log_writer: &mut CodexSessionLogWriter,
    id: &Value,
    method: &str,
    params: &Value,
    usage: &CodexUsageTracker,
) -> Result<()> {
    if method == "item/tool/requestUserInput" {
        let answers =
            answer_codex_session_user_input_questions(context, log_writer, params, usage).await?;
        return client
            .respond_result(id, json!({ "answers": answers }))
            .await;
    }

    if codex_approval_response_payload(method, false, params).is_some() {
        let approved = resolve_codex_session_approval(CodexSessionApprovalRequest {
            context: context.approval_context(),
            method,
            params,
        })
        .await?;
        let response = codex_approval_response_payload(method, approved, params)
            .ok_or_else(|| anyhow!("unsupported Codex approval request method '{method}'"))?;
        return client.respond_result(id, response).await;
    }

    if method == "mcpServer/elicitation/request" {
        let accepted = resolve_codex_session_approval(CodexSessionApprovalRequest {
            context: context.approval_context(),
            method,
            params,
        })
        .await?;
        return client
            .respond_result(id, codex_elicitation_response_payload(accepted))
            .await;
    }

    client.respond_unsupported(id, method).await?;
    push_codex_session_output(
        context.output_buffer,
        context.identity.turn_generation,
        &format!("\nUnsupported Codex request: {method}\n"),
    );
    Ok(())
}

pub(super) const PLAN_STREAM: &str = "forgra/codex-session-plan";
pub(super) const ACP_PLAN_QUESTION: &str = "forgra/acp-plan-question";

// Keep deltas identifiable in the append-only transcript. A revised completion
// supersedes just this turn's earlier plan, never adjacent assistant messages.
#[derive(Default)]
struct PlanStream {
    images: Option<image_history::ImageStore>,
    references: Vec<crate::artifacts::TranscriptEvent>,
    captured: Option<([u8; 32], String)>,
    filter: crate::log_redaction::ImageStream,
    published_images: bool,
    item: Option<String>,
    visible: String,
    revision: usize,
    completed: bool,
}

impl PlanStream {
    fn observe(
        &mut self,
        tracker: &mut crate::harness_adapters::CodexFinalMessageTracker,
        method: &str,
        params: &Value,
        turn_id: &str,
    ) -> Option<crate::artifacts::TranscriptEvent> {
        let body = match method {
            "item/plan/delta" => {
                let delta = params["delta"].as_str().filter(|s| !s.is_empty())?;
                let id = params["itemId"]
                    .as_str()
                    .or_else(|| params["item_id"].as_str());
                if self.completed || self.item.as_deref() != id {
                    *tracker = Default::default();
                    self.visible.clear();
                    self.filter = Default::default();
                    if self.item.as_deref() != id {
                        self.reset_item(turn_id);
                    }
                    self.revision += 1;
                    self.item = id.map(str::to_owned);
                    self.completed = false;
                }
                tracker.observe_plan(method, params);
                if delta.contains('\n')
                    && let Some(store) = &self.images
                    && let Some((end, capture)) =
                        store.progress(&format!("plan-{turn_id}"), tracker.plan_deltas(), None)
                {
                    let raw = tracker.plan_deltas();
                    let replace = capture.replaces_prefix(&raw[..end], self.published_images);
                    self.references = capture.events;
                    self.published_images = true;
                    if replace {
                        self.filter = Default::default();
                        self.visible = capture.text;
                        self.visible.push_str(&self.filter.filter(&raw[end..]));
                        self.revision += 1;
                        return Some(self.event(turn_id, self.visible.clone()));
                    }
                }
                let delta = self.filter.filter(delta);
                if delta.is_empty() {
                    return None;
                }
                self.visible.push_str(&delta);
                delta
            }
            "item/completed" | "turn/completed" => {
                if method == "item/completed" {
                    let item = crate::codex_semantic::codex_notification_item(params)?;
                    if item["type"] != "plan" {
                        return None;
                    }
                    let id = item["id"].as_str().or_else(|| params["itemId"].as_str());
                    if self.item.as_deref() != id {
                        self.reset_item(turn_id);
                        self.item = id.map(str::to_owned);
                    }
                    tracker.observe_plan(method, params);
                    self.completed = true;
                } else if params["turn"]["id"] != turn_id {
                    return None;
                }
                let mut text = tracker.finish(&params["turn"], true);
                if let Some(images) = &self.images
                    && (self.published_images || self.captured.is_some())
                    && !text.contains("![")
                {
                    images.clear_message(format!("plan-{turn_id}"));
                    self.published_images = false;
                    self.captured = None;
                }
                if let Some(images) = &self.images
                    && text.contains("![")
                {
                    use sha2::{Digest, Sha256};
                    let hash: [u8; 32] = Sha256::digest(&text).into();
                    if self.captured.as_ref().is_none_or(|(h, _)| *h != hash) {
                        let capture = images.markdown(format!("plan-{turn_id}"), &text);
                        self.references = capture.events;
                        self.captured = Some((hash, capture.text));
                    }
                    text = self.captured.as_ref().unwrap().1.clone();
                } else if let std::borrow::Cow::Owned(safe) =
                    crate::log_redaction::scrub_images(&text)
                {
                    text = safe;
                }
                if text.is_empty() || (self.visible.trim() == text && self.references.is_empty()) {
                    return None;
                }
                // Publish the whole correction even when it only extends
                // a prefix. Other output may have arrived since the delta.
                self.revision += 1;
                self.visible.clone_from(&text);
                text
            }
            _ => return None,
        };
        Some(self.event(turn_id, body))
    }

    fn reset_item(&mut self, turn_id: &str) {
        if (self.published_images || self.captured.is_some())
            && let Some(store) = &self.images
        {
            store.clear_message(format!("plan-{turn_id}"));
        }
        self.captured = None;
        self.published_images = false;
    }

    fn event(&self, turn_id: &str, body: String) -> crate::artifacts::TranscriptEvent {
        crate::artifacts::TranscriptEvent::tool_output(Some(PLAN_STREAM.into()), None, body)
            .with_item_id(Some(turn_id.into()))
            .with_status(Some(self.revision.to_string()))
    }
}

pub(super) fn secret_question(question: &Value) -> bool {
    [
        "isSecret",
        "is_secret",
        "secret",
        "sensitive",
        "isSensitive",
    ]
    .iter()
    .any(|key| {
        question
            .get(key)
            .is_some_and(|flag| flag.as_bool() != Some(false))
    })
}

pub(super) fn is_codex_question(method: &str) -> bool {
    matches!(
        method,
        "item/tool/requestUserInput" | "request_user_input_async"
    )
}

const MISSING_QUESTION: &str = "Codex requested input.";

fn question_body(question: &Value) -> &str {
    question["question"].as_str().unwrap_or(MISSING_QUESTION)
}

pub(super) fn question_text(method: &str, params: &Value) -> String {
    let field = if method == "request_user_input_async" {
        "title"
    } else {
        "question"
    };
    let Some(questions) = params["questions"].as_array().filter(|q| !q.is_empty()) else {
        return MISSING_QUESTION.to_owned();
    };
    questions
        .iter()
        .map(|question| {
            question[field]
                .as_str()
                .filter(|text| !text.trim().is_empty())
                .unwrap_or(MISSING_QUESTION)
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

async fn answer_codex_session_user_input_questions(
    context: &CodexSessionTurnContext<'_>,
    log_writer: &mut CodexSessionLogWriter,
    params: &Value,
    usage: &CodexUsageTracker,
) -> Result<Value> {
    let questions = codex_user_input_questions(params)?;
    let mut answers = serde_json::Map::new();
    for question in questions {
        let question_id = codex_user_question_id(question)?;
        let input = HarnessUserQuestion {
            explain: Some(crate::user_questions::ExplainIdentity::codex(
                question,
                questions.len() > 1,
            )),
            question: codex_user_question_text(question),
            options: codex_user_question_options(question),
            kind: HarnessQuestionKind::CodexAppServerUserInput,
            restored_indices: Vec::new(),
        };
        let answer_text =
            record_codex_input(context, log_writer, usage, input, question_body(question)).await?;
        answers.insert(question_id.to_owned(), json!({ "answers": [answer_text] }));
    }
    Ok(Value::Object(answers))
}

async fn record_codex_input(
    context: &CodexSessionTurnContext<'_>,
    log_writer: &mut CodexSessionLogWriter,
    usage: &CodexUsageTracker,
    mut input: HarnessUserQuestion,
    body: &str,
) -> Result<String> {
    if context.cancellation_token.is_cancelled() {
        bail!("Codex session canceled");
    }
    let identity = context.identity;
    let mut resolved = context.options.harness_options.clone();
    usage.apply_question_selection(&mut resolved);
    let mut emit = |event: crate::artifacts::TranscriptEvent| -> Result<()> {
        log_writer.write_semantic_event(&event)?;
        log_writer.flush()?;
        push_persisted_event(
            &log_writer.markdown,
            context.output_buffer,
            identity.turn_generation,
            event,
        );
        Ok(())
    };
    let question = input.explain.clone().context("missing input identity")?;
    if context
        .options
        .question_auto_answer
        .auto_answers_recommended()
        && let Some(selection) =
            crate::user_questions::resolve_recommended_auto_answer(&input, question.secret, None)
    {
        let answer = selection.to_live_answer(None);
        let answer_text = codex_live_answer_text(&answer, &input.options);
        let display = crate::user_questions::auto_answer_text(&input, &answer);
        emit(crate::user_questions::exchange_auto(
            &question, body, &display,
        ))?;
        let _ = context.app_tx.send(codex_session_event_message(
            identity,
            CodexSessionEvent::AutoAnsweredQuestion { answer: display },
        ));
        return Ok(answer_text);
    }
    emit(crate::user_questions::exchange(
        &question, body, None, false,
    ))?;
    if let Some(explain) = &mut input.explain {
        explain.origin = Some((context.base_dir.to_owned(), resolved));
    }
    let answer = ask_codex_session_question(
        input.clone(),
        identity,
        context.cancellation_token.clone(),
        context.app_tx.clone(),
    )
    .await;
    let answer = match answer {
        Ok(answer) => answer,
        Err(err) => {
            emit(crate::user_questions::exchange(&question, body, None, true))?;
            return Err(err);
        }
    };
    let answer_text = codex_live_answer_text(&answer, &input.options);
    let display = crate::user_questions::display_answer(
        input.kind,
        &input.options,
        &[answer.selected_index],
        answer.notes.as_deref(),
        &answer_text,
    );
    emit(crate::user_questions::exchange(
        &question,
        body,
        Some(&display),
        false,
    ))?;
    Ok(answer_text)
}

async fn ask_codex_session_approval(
    identity: CodexSessionTurnIdentity,
    question: String,
    method: &str,
    params: &Value,
    cancellation_token: CancellationToken,
    app_tx: mpsc::UnboundedSender<TuiMessage>,
) -> Result<bool> {
    let options = codex_approval_options(method, params);
    let answer = ask_codex_session_question(
        HarnessUserQuestion {
            explain: None,
            question,
            options: options.clone(),
            kind: HarnessQuestionKind::CodexAppServerApproval,
            restored_indices: vec![],
        },
        identity,
        cancellation_token,
        app_tx,
    )
    .await?;
    Ok(codex_approval_answer_approved(&answer, &options))
}

pub(super) async fn resolve_codex_session_approval(
    request: CodexSessionApprovalRequest<'_>,
) -> Result<bool> {
    let CodexSessionApprovalRequest {
        context,
        method,
        params,
    } = request;
    let CodexSessionApprovalContext {
        identity,
        base_dir,
        options,
        cancellation_token,
        output_buffer,
        app_tx,
    } = context;
    let review = options.preset == InteractivePreset::Review;
    let elicitation = review && method == "mcpServer/elicitation/request";
    let effective = if elicitation {
        crate::harness_adapters::EffectiveApproval::LocalAuto
    } else {
        options.turn_approval().0.effective
    };
    if review && !elicitation && !effective.is_full_access() {
        let inspection = method == "item/commandExecution/requestApproval"
            && codex_approval_decision(
                crate::harness_adapters::EffectiveApproval::LocalAuto,
                method,
                params,
                base_dir,
            )
            .approved()
                == Some(true);
        return Ok(inspection && effective.is_local_auto());
    }
    let decision = codex_approval_decision(effective, method, params, base_dir);
    {
        let chunk = format!(
            "\nCodex approval {}: {}\n",
            decision.action(),
            decision.reason()
        );
        if let Some(output_buffer) = output_buffer {
            push_codex_session_output(output_buffer, identity.turn_generation, &chunk);
        } else {
            let _ = app_tx.send(codex_session_event_message(
                identity,
                CodexSessionEvent::Output { chunk },
            ));
        }
    }
    if let Some(approved) = decision.approved() {
        return Ok(approved);
    }
    ask_codex_session_approval(
        identity,
        codex_approval_question(method, params),
        method,
        params,
        cancellation_token,
        app_tx,
    )
    .await
}

async fn ask_codex_session_question(
    input: HarnessUserQuestion,
    identity: CodexSessionTurnIdentity,
    cancellation_token: CancellationToken,
    app_tx: mpsc::UnboundedSender<TuiMessage>,
) -> Result<HarnessLiveAnswer> {
    let (answer_sender, mut answer_receiver) = mpsc::unbounded_channel();
    app_tx
        .send(codex_session_event_message(
            identity,
            CodexSessionEvent::UserQuestion {
                restored_indices: input.restored_indices,
                explain: input.explain,
                question: input.question,
                options: input.options,
                kind: input.kind,
                answer_sender,
            },
        ))
        .map_err(|_| anyhow!("Codex session answer channel closed"))?;
    tokio::select! {
        _ = cancellation_token.cancelled() => bail!("Codex session killed"),
        answer = answer_receiver.recv() => {
            answer.ok_or_else(|| anyhow!("Codex session answer channel closed"))
        }
    }
}

fn codex_thread_failure(error: anyhow::Error, options: &InteractiveLaunchOptions) -> anyhow::Error {
    effort::failure(
        error,
        options.harness_options.model.as_deref(),
        codex_session_effort(options),
    )
}

pub(super) fn codex_session_thread_start_params(
    base_dir: &Utf8Path,
    options: &InteractiveLaunchOptions,
    approval: &crate::harness_adapters::approval::Resolution,
) -> Value {
    let mut params = json!({
        "cwd": base_dir.as_str(),
        "approvalPolicy": "on-request",
        "approvalsReviewer": approval.effective.reviewer(),
        "sandbox": approval.sandbox.cli_value(),
        "ephemeral": false,
        "threadSource": "forgra",
    });
    if let Some(model) = options.harness_options.model.as_deref() {
        params["model"] = Value::String(model.to_owned());
    }
    effort::configure_thread(&mut params, codex_session_effort(options));
    params["serviceTier"] = options.harness_options.codex_speed().wire_value();
    params
}

pub(super) fn codex_session_turn_start_params(
    base_dir: &Utf8Path,
    options: &InteractiveLaunchOptions,
    thread_id: &str,
    approval: &crate::harness_adapters::approval::Resolution,
) -> Result<Value> {
    let mut params = json!({
        "threadId": thread_id,
        "input": codex_session_turn_input(base_dir, options)?,
        "cwd": base_dir.as_str(),
        "approvalPolicy": "on-request",
        "approvalsReviewer": approval.effective.reviewer(),
        "sandboxPolicy": codex_session_sandbox_policy(base_dir, approval.sandbox),
    });
    effort::configure(
        &mut params,
        options.harness_options.model.as_deref(),
        codex_session_effort(options),
        codex_session_collaboration_mode(options),
    );
    params["serviceTier"] = options.harness_options.codex_speed().wire_value();
    Ok(params)
}

fn codex_requested_service_tier_label(options: &InteractiveLaunchOptions) -> &'static str {
    options.harness_options.codex_speed().requested_label()
}

fn set_codex_session_usage_context(
    usage_tracker: &mut CodexUsageTracker,
    response: &Value,
    options: &InteractiveLaunchOptions,
) {
    let model = response
        .get("model")
        .and_then(Value::as_str)
        .or_else(|| response.get("thread")?.get("model")?.as_str())
        .or_else(|| response.get("turn")?.get("model")?.as_str());
    let provider = [
        response.get("modelProvider"),
        response.get("provider"),
        response.get("thread").and_then(|t| t.get("modelProvider")),
        response.get("thread").and_then(|t| t.get("provider")),
        response.get("turn").and_then(|t| t.get("modelProvider")),
        response.get("turn").and_then(|t| t.get("provider")),
    ]
    .into_iter()
    .flatten()
    .find_map(Value::as_str);
    usage_tracker.set_context(
        model,
        effective_service_tier_from_value(response).as_deref(),
        options.harness_options.model.as_deref(),
        Some(codex_requested_service_tier_label(options)),
        provider,
        Some("openai"),
    );
}

fn effective_service_tier_from_value(value: &Value) -> Option<String> {
    service_tier_value(value)
        .or_else(|| value.get("thread").and_then(service_tier_value))
        .or_else(|| value.get("turn").and_then(service_tier_value))
}

fn effective_service_tier_from_settings(params: &Value) -> Option<String> {
    params
        .get("threadSettings")
        .and_then(service_tier_value)
        .or_else(|| service_tier_value(params))
}

fn service_tier_value(value: &Value) -> Option<String> {
    match value.get("serviceTier")? {
        Value::String(value) => Some(value.clone()),
        Value::Null => Some("standard".to_owned()),
        _ => None,
    }
}

fn requested_effort(
    harness: InteractiveHarness,
    options: &InteractiveLaunchOptions,
) -> Option<String> {
    (harness == InteractiveHarness::Codex).then(|| codex_session_effort(options).to_owned())
}

pub(super) fn codex_session_effort(options: &InteractiveLaunchOptions) -> &str {
    options
        .harness_options
        .codex_effort_for_role(Some(super::composer::interactive_preset_role(
            options.preset,
        )))
}

impl InteractiveLaunchOptions {
    pub(super) fn needs_legacy_marker(&self) -> bool {
        self.display_prompt.is_none()
            && (self.preset != InteractivePreset::Default || !self.image_attachments.is_empty())
    }

    pub(super) fn restricted_read_only(&self) -> bool {
        let review = self.preset == InteractivePreset::Review;
        self.preset.read_only_intent() && !(review && self.harness_options.full_access_requested())
    }
}

pub(super) fn prompt_with_images(prompt: &str, count: usize) -> String {
    let text = prompt.trim();
    if count == 0 {
        prompt.to_owned()
    } else if text.is_empty() || text == crate::prompt_catalog::IMAGE_ONLY_FALLBACK {
        format!("[{count} image(s)]")
    } else {
        format!("{prompt} [{count} image(s)]")
    }
}

pub(super) fn launch_prompt_marker(
    generation: u64,
    options: &InteractiveLaunchOptions,
) -> Option<crate::artifacts::TranscriptEvent> {
    if options.compact {
        return None;
    }
    let text = prompt_with_images(
        options.display_prompt.as_deref().unwrap_or(&options.prompt),
        options.image_attachments.len(),
    );
    codex_session_prompt_marker_event(generation, &text)
        .or_else(|| {
            let skill = options.skill.as_deref()?;
            codex_session_prompt_marker_event(generation, &format!("${skill}"))
        })
        .or_else(|| {
            let files = options
                .text_files
                .iter()
                .map(|f| f.label())
                .collect::<Vec<_>>();
            codex_session_prompt_marker_event(generation, &files.join("\n"))
        })
}

pub(super) fn codex_session_turn_input(
    base_dir: &Utf8Path,
    options: &InteractiveLaunchOptions,
) -> Result<Vec<Value>> {
    let mut input = Vec::new();
    if let Some(skill) = options.skill.as_deref() {
        let registry = SkillRegistry::discover(&Utf8PathBuf::from(base_dir.as_str()))?;
        let discovered = registry.require(skill)?;
        let path = discovered
            .sources
            .first()
            .ok_or_else(|| anyhow!("skill '{skill}' has no source path"))?;
        input.push(json!({
            "type": "skill",
            "name": discovered.name,
            "path": path.as_str()
        }));
    }
    input.push(json!({
        "type": "text",
        "text": interactive_launch_prompt(options),
        "text_elements": []
    }));
    input.extend(options.image_attachments.iter().map(|attachment| {
        json!({
            "type": "localImage",
            "path": attachment.path.as_str(),
            "detail": null
        })
    }));
    Ok(input)
}

fn codex_session_sandbox_mode(options: &InteractiveLaunchOptions) -> CodexSandboxMode {
    let default = match options.preset {
        InteractivePreset::Review if !options.harness_options.full_access_requested() => {
            return CodexSandboxMode::ReadOnly;
        }
        InteractivePreset::Review | InteractivePreset::Default => CodexSandboxMode::WorkspaceWrite,
        InteractivePreset::Plan => CodexSandboxMode::ReadOnly,
    };
    options.harness_options.effective_codex_sandbox(default)
}

fn codex_session_sandbox_policy(base_dir: &Utf8Path, sandbox: CodexSandboxMode) -> Value {
    match sandbox {
        CodexSandboxMode::ReadOnly => json!({
            "type": "readOnly",
            "networkAccess": false
        }),
        CodexSandboxMode::WorkspaceWrite => json!({
            "type": "workspaceWrite",
            "writableRoots": [base_dir.as_str()],
            "networkAccess": false,
            "excludeTmpdirEnvVar": false,
            "excludeSlashTmp": false
        }),
        CodexSandboxMode::DangerFullAccess => json!({
            "type": "dangerFullAccess"
        }),
    }
}

fn codex_session_collaboration_mode(options: &InteractiveLaunchOptions) -> &'static str {
    match options.preset {
        InteractivePreset::Plan => "plan",
        InteractivePreset::Default | InteractivePreset::Review => "default",
    }
}

fn codex_session_stop_button_text(mode: IconMode) -> &'static str {
    match mode {
        IconMode::Ascii => " Stop ",
        IconMode::Unicode | IconMode::Nerd => " ■ Stop ",
    }
}

pub(super) fn codex_session_launch_dir(
    target_input: &str,
    base_dir: &Utf8Path,
) -> Result<Utf8PathBuf> {
    let trimmed = target_input.trim();
    if trimmed.is_empty() {
        return normalize_codex_process_cwd(base_dir);
    }
    normalize_codex_process_cwd(&Utf8PathBuf::from(trimmed))
}

pub(super) fn codex_session_log_paths(base_dir: &Utf8Path) -> Result<CodexSessionLogPaths> {
    let dir = forgra_root(base_dir).join(CODEX_SESSION_LOG_DIR);
    fs::create_dir_all(&dir).with_context(|| format!("creating Codex session log dir {dir}"))?;
    let timestamp = OffsetDateTime::now_utc().unix_timestamp_nanos();
    Ok(CodexSessionLogPaths {
        markdown: dir.join(format!("{timestamp}-codex-session.md")),
        jsonl: dir.join(format!("{timestamp}-codex-session.jsonl")),
    })
}

fn append_codex_session_chunk(tab: &mut CodexSessionTab, chunk: &str) {
    if tab.transcript.is_empty() {
        tab.transcript.push(String::new());
    }
    for piece in chunk.split_inclusive('\n') {
        if let Some(current) = tab.transcript.last_mut() {
            current.push_str(piece.trim_end_matches('\n'));
        }
        if piece.ends_with('\n') {
            tab.transcript.push(String::new());
        }
    }
    trim_codex_session_transcript(tab, VISIBLE_OUTPUT_CAP_BYTES);
    tab.raw_transcript_version = tab.raw_transcript_version.wrapping_add(1);
}

fn trim_codex_session_transcript(tab: &mut CodexSessionTab, cap_bytes: usize) {
    if tab.transcript_overflow_bytes > 0
        && tab
            .transcript
            .first()
            .is_some_and(|line| codex_session_transcript_overflow_marker_line(line))
    {
        tab.transcript.remove(0);
    }

    let mut dropped_bytes = 0_usize;
    let mut dropped_chunks = 0_usize;
    loop {
        let marker_bytes = if tab.transcript_overflow_bytes > 0 || dropped_bytes > 0 {
            let marker =
                codex_session_transcript_overflow_marker(tab, dropped_bytes, dropped_chunks);
            marker
                .len()
                .saturating_add(usize::from(!tab.transcript.is_empty()))
        } else {
            0
        };
        let visible_bytes =
            codex_session_transcript_approx_bytes(&tab.transcript).saturating_add(marker_bytes);
        if visible_bytes <= cap_bytes {
            break;
        }
        let excess = visible_bytes.saturating_sub(cap_bytes);
        let Some(dropped) = drop_codex_session_transcript_prefix(&mut tab.transcript, excess)
        else {
            break;
        };
        dropped_bytes = dropped_bytes.saturating_add(dropped);
        dropped_chunks = dropped_chunks.saturating_add(1);
    }

    if dropped_bytes > 0 {
        tab.transcript_overflow_bytes = tab.transcript_overflow_bytes.saturating_add(dropped_bytes);
        tab.transcript_overflow_chunks = tab
            .transcript_overflow_chunks
            .saturating_add(dropped_chunks);
    }
    if tab.transcript_overflow_bytes > 0 {
        let marker = codex_session_transcript_overflow_marker(tab, 0, 0);
        tab.transcript.insert(0, marker);
    }
}

fn codex_session_transcript_approx_bytes(transcript: &[String]) -> usize {
    transcript
        .iter()
        .map(String::len)
        .sum::<usize>()
        .saturating_add(transcript.len().saturating_sub(1))
}

fn drop_codex_session_transcript_prefix(
    transcript: &mut Vec<String>,
    bytes: usize,
) -> Option<usize> {
    if transcript.is_empty() {
        return None;
    }
    if transcript[0].is_empty() {
        if transcript.len() <= 1 {
            return None;
        }
        transcript.remove(0);
        return Some(1);
    }
    if bytes < transcript[0].len() {
        return Some(trim_string_prefix_to_char_boundary(
            &mut transcript[0],
            bytes,
        ));
    }
    let removed = transcript.remove(0);
    Some(
        removed
            .len()
            .saturating_add(usize::from(!transcript.is_empty())),
    )
}

fn codex_session_transcript_overflow_marker(
    tab: &CodexSessionTab,
    additional_bytes: usize,
    additional_chunks: usize,
) -> String {
    visible_overflow_marker(
        &tab.markdown_log_path,
        tab.transcript_overflow_bytes
            .saturating_add(additional_bytes),
        tab.transcript_overflow_chunks
            .saturating_add(additional_chunks),
    )
    .trim()
    .to_owned()
}

fn codex_session_transcript_overflow_marker_line(line: &str) -> bool {
    line.starts_with("Forgra omitted older live output from this view")
}

fn codex_session_retention_marker(tab: &CodexSessionTab) -> (usize, usize, SemanticOverflowStats) {
    (
        tab.transcript_overflow_bytes,
        tab.transcript_overflow_chunks,
        tab.semantic_overflow,
    )
}

fn acp_snapshot_id(event: &crate::artifacts::TranscriptEvent) -> Option<&str> {
    match event {
        crate::artifacts::TranscriptEvent::ToolOutput {
            method: Some(method),
            item_id,
            ..
        } if method == "acp/tool" => item_id.as_deref(),
        _ => None,
    }
}

pub(super) fn append_codex_session_semantic_event(
    tab: &mut CodexSessionTab,
    event: crate::artifacts::TranscriptEvent,
) {
    tab.semantic_transcript.append(
        event,
        &mut tab.semantic_overflow,
        tab.markdown_log_path.as_str(),
    );
    tab.semantic_transcript_version = tab.semantic_transcript_version.wrapping_add(1);
}

fn append_codex_session_failure(tab: &mut CodexSessionTab, error: &str) {
    append_codex_session_chunk(tab, &format!("\n{error}\n"));
    if tab.semantic_transcript.is_empty() {
        return;
    }
    // A trailing tool update can fold away, leaving agent text before this notice.
    let body = format!("\n\n{error}");
    append_codex_session_semantic_event(tab, crate::artifacts::TranscriptEvent::agent(body));
}

struct CodexSessionTranscriptBody {
    body: Arc<SelectableTextBody>,
    header_lines: Vec<(usize, FoldId)>,
    has_running_commands: bool,
}

pub(super) fn reveal_scroll(
    current: usize,
    range: std::ops::Range<usize>,
    viewport_height: usize,
) -> usize {
    let height = viewport_height.max(1);
    if range.is_empty() {
        return current;
    }
    let extent = range.end.saturating_sub(range.start);
    if extent > height {
        return range.start;
    }
    let viewport_end = current.saturating_add(height);
    if range.start >= current && range.end <= viewport_end {
        return current;
    }
    if range.end > viewport_end {
        return range.end.saturating_sub(height);
    }
    if range.start < current {
        return range.start;
    }
    current
}

fn codex_session_stop_button_area(prompt_area: Rect, width: u16) -> Option<Rect> {
    if prompt_area.width == 0 || prompt_area.height == 0 || width == 0 {
        return None;
    }
    let width = width.min(prompt_area.width);
    let height = CODEX_SESSION_STOP_BUTTON_ROWS.min(prompt_area.height);
    Some(Rect {
        x: prompt_area
            .x
            .saturating_add(prompt_area.width.saturating_sub(width)),
        y: prompt_area
            .y
            .saturating_add(prompt_area.height.saturating_sub(height) / 2),
        width,
        height,
    })
}

fn ensure_codex_session_render_cache<'a>(
    tab: &'a mut CodexSessionTab,
    fold_state: &TranscriptFoldState,
    palette: ThemePalette,
    markdown_options: MarkdownPreviewOptions,
    viewport_width: u16,
    (icon_mode, animation_frame): (IconMode, usize),
    images: &model_images::Images,
) -> &'a mut CodexSessionRenderCache {
    let key = codex_session_render_cache_key(
        tab,
        fold_state,
        palette,
        markdown_options,
        viewport_width,
        icon_mode,
        animation_frame,
    );
    if let Some(cache) = tab.render_cache.as_mut()
        && cache.has_running_commands
        && cache.key.animation_frame != Some(animation_frame)
        && cache.key.icon_mode == icon_mode
    {
        Arc::make_mut(&mut cache.body).animate_headers(
            &cache.header_lines,
            icon_mode,
            animation_frame,
        );
        cache.key.animation_frame = Some(animation_frame);
    }
    if !tab
        .render_cache
        .as_ref()
        .is_some_and(|cache| cache.key == key)
    {
        let transcript_body = build_codex_session_transcript_body(
            tab,
            fold_state,
            palette,
            markdown_options,
            viewport_width,
            (icon_mode, animation_frame),
            &images.direct_offsets(&image_history::display::Scope::Session(
                tab.session_id,
                tab.ask,
            )),
        );
        let rebuild_count = tab
            .render_cache
            .as_ref()
            .map_or(1, |cache| cache.rebuild_count.saturating_add(1));
        let key = CodexSessionRenderCacheKey {
            animation_frame: transcript_body
                .has_running_commands
                .then_some(animation_frame),
            ..key
        };
        tab.render_cache = Some(CodexSessionRenderCache {
            key,
            body: transcript_body.body,
            header_lines: transcript_body.header_lines,
            rebuild_count,
            has_running_commands: transcript_body.has_running_commands,
            placeholder: tab.awaiting_validation(),
            catalog_pending: false,
        });
    }
    tab.render_cache
        .as_mut()
        .expect("Codex session render cache was populated")
}

fn codex_session_transcript_body_for_read(
    tab: &CodexSessionTab,
    fold_state: &TranscriptFoldState,
    palette: ThemePalette,
    markdown_options: MarkdownPreviewOptions,
    viewport_width: u16,
    (icon_mode, animation_frame): (IconMode, usize),
    images: &model_images::Images,
) -> CodexSessionTranscriptBody {
    let key = codex_session_render_cache_key(
        tab,
        fold_state,
        palette,
        markdown_options,
        viewport_width,
        icon_mode,
        animation_frame,
    );
    if let Some(cache) = tab.render_cache.as_ref().filter(|cache| cache.key == key) {
        return CodexSessionTranscriptBody {
            body: cache.body.clone(),
            header_lines: cache.header_lines.clone(),
            has_running_commands: cache.has_running_commands,
        };
    }
    build_codex_session_transcript_body(
        tab,
        fold_state,
        palette,
        markdown_options,
        viewport_width,
        (icon_mode, animation_frame),
        &images.direct_offsets(&image_history::display::Scope::Session(
            tab.session_id,
            tab.ask,
        )),
    )
}

fn build_codex_session_transcript_body(
    tab: &CodexSessionTab,
    fold_state: &TranscriptFoldState,
    palette: ThemePalette,
    markdown_options: MarkdownPreviewOptions,
    viewport_width: u16,
    (icon_mode, animation_frame): (IconMode, usize),
    direct_offsets: &BTreeMap<Uuid, usize>,
) -> CodexSessionTranscriptBody {
    let mut transcript = codex_session_transcript_text(
        tab,
        fold_state,
        palette,
        markdown_options,
        icon_mode,
        animation_frame,
        direct_offsets,
    );
    transcript.positions.images.live = tab.status.is_running()
        && tab
            .history
            .as_ref()
            .is_none_or(|(_, h)| fold_state.at_tail(&h.page_counts));
    let headers = std::mem::take(&mut transcript.header_lines);
    let has_running_commands = transcript.has_running_commands;
    let body = Arc::new(transcript.selectable_body(usize::from(viewport_width)));
    let header_lines = headers
        .into_iter()
        .flat_map(|(line, event)| {
            body.rows_for_exact_line(line)
                .into_iter()
                .map(move |row| (row, event))
        })
        .collect();
    CodexSessionTranscriptBody {
        body,
        header_lines,
        has_running_commands,
    }
}

fn estimated_live_event_offset(tab: &CodexSessionTab, scroll: usize) -> usize {
    let base = tab.semantic_overflow.dropped_events;
    let count = tab.semantic_transcript.len();
    if count == 0 || scroll == 0 {
        return base;
    }
    let Some(cache) = &tab.render_cache else {
        return base;
    };
    let rows = cache.body.row_count();
    if rows == 0 {
        return base;
    }
    let clamped = scroll.min(rows.saturating_sub(1));
    base.saturating_add(clamped.saturating_mul(count) / rows)
}

fn codex_session_render_cache_key(
    tab: &CodexSessionTab,
    fold_state: &TranscriptFoldState,
    palette: ThemePalette,
    markdown_options: MarkdownPreviewOptions,
    viewport_width: u16,
    icon_mode: IconMode,
    animation_frame: usize,
) -> CodexSessionRenderCacheKey {
    let has_running_commands = tab
        .render_cache
        .as_ref()
        .is_some_and(|cache| cache.has_running_commands);
    CodexSessionRenderCacheKey {
        semantic_version: tab.semantic_transcript_version,
        raw_version: tab.raw_transcript_version,
        fold_signature: fold_state.signature(),
        palette,
        markdown_options,
        viewport_width,
        icon_mode,
        animation_frame: has_running_commands.then_some(animation_frame),
    }
}

fn codex_session_markdown_options_for_body_area(
    area: Rect,
    icon_mode: IconMode,
) -> MarkdownPreviewOptions {
    MarkdownPreviewOptions {
        max_width: (area.width > 0).then_some(usize::from(area.width)),
        ascii: icon_mode == IconMode::Ascii,
        color: true,
    }
}

#[cfg(test)]
#[test]
fn muse_proposal_requires_complete_envelope() {
    use crate::artifacts::TranscriptEvent;
    let revision = |n: &str, body: &str| {
        TranscriptEvent::tool_output(
            Some(crate::codex_semantic::ASSISTANT_MESSAGE.into()),
            None,
            body,
        )
        .with_item_id(Some("reply".into()))
        .with_status(Some(n.into()))
    };
    let events = [
        revision("1", "<proposed_plan>Old</proposed_plan>"),
        revision("2", "<proposed_plan>Build ![x](file)</proposed_plan>"),
        TranscriptEvent::tool_output(Some(image_history::METHOD.into()), None, "")
            .with_item_id(Some(Uuid::new_v4().to_string())),
    ];
    assert!(transcript_has_proposal(
        &events,
        InteractiveHarness::Muse,
        "Build ![x](file)"
    ));
    assert!(!transcript_has_proposal(
        &events,
        InteractiveHarness::Muse,
        "Old"
    ));
    let display = conversation_events(&events, InteractiveHarness::Muse);
    assert_eq!(display[0].body(), "");
    assert_eq!(display[1].body(), "Build ![x](file)");
    let event = crate::artifacts::TranscriptEvent::agent("<proposed_plan>Build</proposed_plan>");
    let mut progress = events.to_vec();
    progress.push(event.clone());
    assert!(transcript_has_proposal(
        &progress,
        InteractiveHarness::Muse,
        "Build"
    ));
    assert!(!transcript_has_proposal(
        &progress,
        InteractiveHarness::Muse,
        "Build ![x](file)"
    ));
    assert!(transcript_has_proposal(
        &[event],
        InteractiveHarness::Muse,
        "Build"
    ));
    assert!(!transcript_has_proposal(
        &[crate::artifacts::TranscriptEvent::agent(
            "<proposed_plan>Build"
        )],
        InteractiveHarness::Muse,
        "Build"
    ));
}

pub(super) fn transcript_has_proposal(
    events: &[crate::artifacts::TranscriptEvent],
    harness: InteractiveHarness,
    proposal: &str,
) -> bool {
    use crate::artifacts::TranscriptEvent;
    if harness != InteractiveHarness::Codex {
        // Muse writes the complete final reply as either a revision or an
        // Agent event. Progress may also have published image revisions.
        if harness == InteractiveHarness::Muse
            && let Some(event) = events.iter().rev().find(|e| {
                matches!(e, TranscriptEvent::Agent { .. })
                    || crate::codex_semantic::assistant_marker(e)
            })
        {
            return acp_chat::proposed_plan(event.body())
                .is_some_and(|plan| plan == crate::log_redaction::redact_secrets(proposal));
        }
        // ACP saves redacted agent chunks, including the proposal delimiters.
        let text: String = events
            .iter()
            .filter_map(|event| match event {
                TranscriptEvent::Agent { body } => Some(body.as_str()),
                _ => None,
            })
            .collect();
        return acp_chat::proposed_plan(&text)
            .is_some_and(|plan| plan == crate::log_redaction::redact_secrets(proposal));
    }
    // Only the last Codex plan revision counts. Tools can separate its deltas.
    let mut revision = None;
    let mut text = String::new();
    for event in events {
        if let TranscriptEvent::ToolOutput {
            method: Some(method),
            item_id: Some(turn),
            status,
            body,
            ..
        } = event
            && method == PLAN_STREAM
        {
            if revision != Some((turn, status)) {
                revision = Some((turn, status));
                text.clear();
            }
            text.push_str(body);
        }
    }
    text.trim() == proposal
}

pub(super) fn conversation_events(
    events: &[crate::artifacts::TranscriptEvent],
    harness: InteractiveHarness,
) -> std::borrow::Cow<'_, [crate::artifacts::TranscriptEvent]> {
    use crate::artifacts::TranscriptEvent;
    let mut projected = std::borrow::Cow::Borrowed(events);
    let mut revisions = std::collections::HashMap::new();
    for (index, event) in events.iter().enumerate().rev() {
        if let TranscriptEvent::ToolOutput {
            method: Some(method),
            item_id: Some(turn),
            status,
            body,
            ..
        } = event
            && (method == PLAN_STREAM || method == crate::codex_semantic::ASSISTANT_MESSAGE)
        {
            let latest = revisions.entry((method, turn)).or_insert(status);
            projected.to_mut()[index] =
                TranscriptEvent::agent(if *latest == status { body.as_str() } else { "" });
        }
    }
    let mut secret_answers = 0;
    for (index, event) in events.iter().enumerate() {
        match event {
            TranscriptEvent::ToolOutput {
                method: Some(method),
                body,
                name,
                ..
            } if method == ACP_PLAN_QUESTION => {
                // The old Plan writer emitted this dedicated marker and answer together.
                if name.as_deref() != Some("permission")
                    && let Some(TranscriptEvent::ToolOutput {
                        method: Some(next),
                        body: answer,
                        ..
                    }) = events.get(index + 1)
                    && next == CODEX_SESSION_ANSWER_METHOD
                {
                    let id = crate::user_questions::ExplainIdentity {
                        id: uuid::Uuid::from_u128(index as u128),
                        secret: false,
                        batch: false,
                        origin: None,
                        decision: None,
                        retry: false,
                        keep_index: None,
                        fields: Vec::new(),
                    };
                    projected.to_mut()[index] = TranscriptEvent::agent("");
                    projected.to_mut()[index + 1] =
                        crate::user_questions::exchange(&id, body.trim(), Some(answer), false);
                } else {
                    projected.to_mut()[index] = TranscriptEvent::agent(body);
                }
            }
            TranscriptEvent::ToolCall { method, params, .. } if is_codex_question(method) => {
                // Historical Ask logs may coalesce adjacent answers, losing
                // the boundaries between secret and non-secret values.
                let questions = params["questions"]
                    .as_array()
                    .map(Vec::as_slice)
                    .unwrap_or_default();
                secret_answers = if questions.iter().any(secret_question) {
                    questions.len()
                } else {
                    0
                };
                let body = question_text(method, params);
                projected.to_mut()[index] = TranscriptEvent::agent(body);
            }
            TranscriptEvent::ToolOutput {
                method: Some(method),
                ..
            } if secret_answers > 0
                && matches!(
                    method.as_str(),
                    CODEX_SESSION_ANSWER_METHOD
                        | crate::artifacts::TRANSCRIPT_HARNESS_ANSWER_METHOD
                ) =>
            {
                secret_answers -= 1;
                if let TranscriptEvent::ToolOutput { body, .. } = &mut projected.to_mut()[index] {
                    *body = "[REDACTED]".into();
                }
            }
            _ if native_prompt_text(event).is_some() => secret_answers = 0,
            _ if harness != InteractiveHarness::Codex
                && matches!(&projected[index], TranscriptEvent::Agent { .. })
                && acp_chat::proposed_plan(projected[index].body()).is_some() =>
            {
                let body = projected[index]
                    .body()
                    .replace("<proposed_plan>", "")
                    .replace("</proposed_plan>", "");
                projected.to_mut()[index] = TranscriptEvent::agent(body);
            }
            _ => {}
        }
    }
    projected
}

// Join before projection turns distinct Plan revisions into agent text.
// Return the number of live events absorbed so later offsets stay unchanged.
fn join_streamed_message(
    saved: &mut [crate::artifacts::TranscriptEvent],
    live: &[crate::artifacts::TranscriptEvent],
) -> usize {
    if let (Some(last), Some(first)) = (saved.last_mut(), live.first())
        && tasks::streamed_message(first)
        && last.coalesces_with(first)
    {
        last.push_body(first.body());
        return 1;
    }
    0
}

fn codex_session_transcript_text(
    tab: &CodexSessionTab,
    fold_state: &TranscriptFoldState,
    palette: ThemePalette,
    markdown_options: MarkdownPreviewOptions,
    icon_mode: IconMode,
    animation_frame: usize,
    direct_offsets: &BTreeMap<Uuid, usize>,
) -> SemanticTranscriptRender {
    if tab.is_draft {
        return SemanticTranscriptRender {
            positions: WorkflowRows::default(),
            documents: vec![],
            messages: Vec::new(),
            text: Text::from(format!("Target: {}", tab.cwd)),
            call_lines: Vec::new(),
            fold_lines: Vec::new(),
            header_lines: Vec::new(),
            has_running_commands: false,
        };
    }
    if tab.history.is_none()
        && tab.pending_history.is_none()
        && (tab.history_request.is_some() || tab.history_error.is_some())
    {
        return SemanticTranscriptRender {
            positions: WorkflowRows::default(),
            documents: vec![],
            messages: Vec::new(),
            text: Text::from(
                tab.history_error
                    .clone()
                    .unwrap_or_else(|| "Loading transcript...".into()),
            ),
            call_lines: Vec::new(),
            fold_lines: Vec::new(),
            header_lines: Vec::new(),
            has_running_commands: false,
        };
    }
    if tab.semantic_transcript.is_empty() && tab.history.is_none() {
        return SemanticTranscriptRender {
            positions: WorkflowRows::default(),
            documents: vec![],
            messages: Vec::new(),
            text: Text::from(
                tab.transcript
                    .iter()
                    .map(|line| Line::raw(normalize_codex_shell_wrapper_lines(line)))
                    .collect::<Vec<_>>(),
            ),
            call_lines: Vec::new(),
            fold_lines: Vec::new(),
            header_lines: Vec::new(),
            has_running_commands: false,
        };
    }
    let overflow = tab.semantic_overflow;
    let mut joined;
    let mut absorbed = 0;
    let events = if let Some((_, history)) = &tab.history {
        if tab.semantic_transcript.is_empty() || !fold_state.at_tail(&history.page_counts) {
            &history.events
        } else {
            let live = tab.semantic_transcript.events();
            joined = Vec::with_capacity(history.events.len() + live.len());
            joined.extend_from_slice(&history.events);
            absorbed = join_streamed_message(&mut joined, live);
            joined.extend_from_slice(&live[absorbed..]);
            &joined
        }
    } else {
        tab.semantic_transcript.events()
    };
    render_semantic_at(
        events,
        fold_state,
        palette,
        SemanticTranscriptRenderOptions {
            preceding_prompt: tab
                .history
                .as_ref()
                .and_then(|(_, h)| h.preceding_prompt.as_deref()),
            harness: Some(tab.harness),
            direct_offsets: Some(direct_offsets),
            viewport_width: markdown_options.max_width,
            copy_markdown: false,
            agent_markdown: Some(markdown_options),
            icon_mode,
            animation_frame,
        },
        |i| {
            let (base, i) = if let Some((boundary, history)) = &tab.history {
                if let Some(offset) = history.event_offsets.get(i) {
                    return *offset;
                }
                // The merged message keeps its saved offset. Later events
                // still use their original index in the live buffer.
                (*boundary as usize, i - history.events.len() + absorbed)
            } else {
                (0, i)
            };
            base + overflow.dropped_events
                + i.saturating_sub(usize::from(
                    overflow.dropped_events > 0 || overflow.dropped_bytes > 0,
                ))
        },
    )
}

pub(super) fn ensure_codex_session_turn_succeeded(turn: &Value) -> Result<()> {
    match turn.get("status").and_then(Value::as_str) {
        Some("completed") => Ok(()),
        Some("failed") => {
            let message = turn
                .get("error")
                .and_then(|error| error.get("message"))
                .and_then(Value::as_str)
                .unwrap_or("Codex app-server turn failed");
            let message = crate::log_redaction::scrub_images(message);
            bail!("Codex app-server turn failed: {message}")
        }
        Some(status) => bail!("Codex app-server turn ended with status {status}"),
        None => bail!("Codex app-server turn completed notification missing status"),
    }
}

#[cfg(test)]
mod tests {
    use crate::artifacts::{decode_transcript_events, set_before_persist_fault_hook};

    use super::*;

    fn test_codex_launch_options(prompt: &str) -> InteractiveLaunchOptions {
        InteractiveLaunchOptions {
            question_auto_answer: crate::harness_config::ModelQuestionMode::WaitForUser,
            skill_source: None,
            permissions: None,
            agent_selection: None,
            provider_command: false,
            text_files: vec![],
            review: None,
            compact: false,
            selections: None,
            native_thread: None,
            display_prompt: None,
            submitted: None,
            prompt: prompt.to_owned(),
            skill: None,
            preset: InteractivePreset::Default,
            harness_options: HarnessOptions::default(),
            image_attachments: Vec::new(),
        }
    }

    #[test]
    fn codex_session_usage_context_preserves_response_models_for_count_only_updates() {
        let mut options = test_codex_launch_options("count usage");
        options.harness_options.model = Some("requested-model".to_owned());
        for (thread, turn, expected, observed) in [
            (
                json!({"model": "gpt-6-astra", "serviceTier": null}),
                json!({"turn": {"id": "turn-1"}}),
                "gpt-6-astra",
                true,
            ),
            (
                json!({"thread": {"id": "thread-1", "model": "resumed-model"}, "serviceTier": null}),
                json!({"turn": {"id": "turn-1"}}),
                "resumed-model",
                true,
            ),
            (
                json!({"model": "thread-model", "serviceTier": "fast"}),
                json!({"model": "turn-model", "serviceTier": null}),
                "turn-model",
                true,
            ),
            (
                json!({"model": "thread-model", "serviceTier": null}),
                json!({"turn": {"model": "nested-turn-model"}}),
                "nested-turn-model",
                true,
            ),
            (
                json!({"serviceTier": null}),
                json!({"turn": {"id": "turn-1"}}),
                "requested-model",
                false,
            ),
        ] {
            let mut tracker = CodexUsageTracker::default();
            set_codex_session_usage_context(&mut tracker, &thread, &options);
            set_codex_session_usage_context(&mut tracker, &turn, &options);
            let counts = json!({"inputTokens": 100_000, "outputTokens": 0,
                "cachedInputTokens": 0, "cacheWriteInputTokens": 0});
            tracker.observe_notification(
                "thread/tokenUsage/updated",
                &json!({
                    "threadId": "thread-1", "turnId": "turn-1",
                    "tokenUsage": {"total": counts, "last": counts}
                }),
            );

            let records = tracker.request_usage();
            assert_eq!(records.len(), 1);
            assert_eq!(records[0].model.as_deref(), Some(expected));
            assert_eq!(records[0].service_tier.as_deref(), Some("standard"));
            assert_eq!(records[0].incomplete_reasons.is_empty(), observed);
            assert_eq!(
                records[0]
                    .incomplete_reasons
                    .contains(&"model_unobserved".to_owned()),
                !observed
            );
        }
    }

    #[test]
    fn codex_logs_survive_visible_overflow() {
        let temp = crate::test_support::TestTempDir::new().unwrap();
        let root = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
        let paths = CodexSessionLogPaths {
            markdown: root.join("session.md"),
            jsonl: root.join("session.jsonl"),
        };
        let mut writer = CodexSessionLogWriter::open(&paths).unwrap();

        let (tx, _rx) = mpsc::unbounded_channel();
        let buffer = shared_codex_session_output_buffer(1, paths.markdown.clone(), tx);
        let padding = "x".repeat(VISIBLE_OUTPUT_CAP_BYTES);
        for chunk in ["early", &padding, "late"] {
            writer
                .write_raw_message(&CodexAppServerMessage::Invalid {
                    raw: serde_json::json!({"text":chunk}).to_string(),
                })
                .unwrap();
            writer
                .write_semantic_event(&crate::artifacts::TranscriptEvent::agent(chunk))
                .unwrap();
            push_codex_session_output(&buffer, 1, chunk);
        }
        writer.flush().unwrap();
        let drain = drain_codex_session_output(&buffer);
        let visible = String::from_utf8_lossy(&drain.batches[0].output);
        assert!(visible.contains("Forgra omitted older live output"));
        assert!(!visible.contains("early"));
        assert!(visible.ends_with("late"));
        let events = decode_transcript_events(&fs::read_to_string(paths.markdown).unwrap())
            .unwrap()
            .unwrap();
        assert_eq!(events.len(), 1);
        let body = events.first().unwrap().body();
        assert!(body.starts_with("early"));
        assert!(body.contains(&padding));
        assert!(body.trim_end().ends_with("late"));
        let raw = fs::read_to_string(paths.jsonl).unwrap();
        assert_eq!(raw.lines().next(), Some(r#"{"text":"early"}"#));
        assert_eq!(raw.lines().next_back(), Some(r#"{"text":"late"}"#));
    }

    #[test]
    fn codex_session_log_writer_preserves_full_markdown_and_jsonl() {
        let temp = crate::test_support::TestTempDir::new().unwrap();
        let root = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
        let paths = CodexSessionLogPaths {
            markdown: root.join("session.md"),
            jsonl: root.join("session.jsonl"),
        };
        let mut writer = CodexSessionLogWriter::open(&paths).unwrap();

        for index in 0..5 {
            writer
                .write_semantic_event(&crate::artifacts::TranscriptEvent::tool_output(
                    Some(format!("method-{index}")),
                    Some(format!("name-{index}")),
                    format!("full semantic {index}"),
                ))
                .unwrap();
        }
        writer
            .write_raw_message(&CodexAppServerMessage::Invalid {
                raw: r#"{"jsonrpc":"2.0","method":"fake"}"#.to_owned(),
            })
            .unwrap();
        writer.flush().unwrap();

        let markdown = fs::read_to_string(&paths.markdown).unwrap();
        let events = decode_transcript_events(&markdown).unwrap().unwrap();
        assert!(markdown.contains("forgra:transcript-v3"));
        assert!(!markdown.contains("forgra:transcript-v2"));
        assert!(markdown.contains("full semantic 4"));
        assert_eq!(events.len(), 5);
        assert!(events.iter().any(|event| event.body() == "full semantic 4"));
        assert_eq!(
            fs::read_to_string(&paths.jsonl).unwrap(),
            "{\"jsonrpc\":\"2.0\",\"method\":\"fake\"}\n"
        );
    }

    #[test]
    fn conversation_events_history_and_plan_streams() {
        use crate::artifacts::TranscriptEvent;
        let events = [
            codex_request_transcript_event(
                "item/tool/requestUserInput",
                &json!({"questions":[{"header":"Hidden","id":"key","question":"First?"},{"question":"Second?"}]}),
            ),
            TranscriptEvent::agent("intro <proposed_plan># Plan</proposed_plan>"),
        ];
        assert_eq!(
            conversation_events(&events, InteractiveHarness::Codex)[0].body(),
            "First?\n\nSecond?"
        );
        assert_eq!(
            conversation_events(&events, InteractiveHarness::Antigravity)[1].body(),
            "intro # Plan"
        );
        assert!(events[1].body().contains("<proposed_plan>"));
        let history = [
            codex_request_transcript_event(
                "item/tool/requestUserInput",
                &json!({"questions":[{"question":"Token?", "isSecret":true}]}),
            ),
            codex_session_answer_marker_event(1, "private").unwrap(),
            codex_session_prompt_marker_event(2, "next").unwrap(),
            codex_session_answer_marker_event(2, "public").unwrap(),
        ];
        let display = conversation_events(&history, InteractiveHarness::Codex);
        assert_eq!(display[1].body(), "[REDACTED]");
        assert_eq!(display[3].body(), "public");
        assert_eq!(history[1].body(), "private");
    }

    #[test]
    fn image_history_buffered_plan_delta_does_not_emit_empty_revision() {
        let mut stream = PlanStream::default();
        let mut tracker = Default::default();
        let mut events = Vec::new();
        for delta in ["d", "o this"] {
            events.extend(stream.observe(
                &mut tracker,
                "item/plan/delta",
                &json!({"delta":delta}),
                "t",
            ));
        }
        events.extend(stream.observe(
            &mut tracker,
            "turn/completed",
            &json!({"turn":{"id":"t"}}),
            "t",
        ));
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].body(), "do this");
        assert!(transcript_has_proposal(
            &events,
            InteractiveHarness::Codex,
            "do this"
        ));
    }

    #[test]
    fn image_history_completion_only_plans_recapture_changed_files() {
        use crate::tui::image_history::{
            reference,
            tests::{sample, session},
        };
        let (dir, store) = session();
        let mut stream = PlanStream {
            images: Some(store.clone()),
            ..Default::default()
        };
        let mut tracker = Default::default();
        let mut ids = Vec::new();
        for (item, format) in [
            ("one", image::ImageFormat::Png),
            ("two", image::ImageFormat::Gif),
        ] {
            let bytes = sample(format);
            std::fs::write(dir.path().join("chart"), &bytes).unwrap();
            stream
                .observe(
                    &mut tracker,
                    "item/completed",
                    &json!({"item":{"type":"plan","id":item,"text":"![chart](chart)"}}),
                    "turn",
                )
                .unwrap();
            let id = reference(&stream.references.pop().unwrap()).unwrap();
            assert_eq!(store.resolve(id).unwrap().bytes, bytes);
            ids.push(id);
        }
        assert_eq!(store.metadata(ids.clone()).unwrap()[0].id, ids[1]);
    }

    #[test]
    fn image_history_plan_replacement_retires_completed_item_images() {
        use crate::tui::image_history::{reference, tests::execution};
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let (store, chart) = execution(&root, "plan");
        let mut stream = PlanStream {
            images: Some(store.clone()),
            ..Default::default()
        };
        let mut tracker = Default::default();
        stream
            .observe(
                &mut tracker,
                "item/completed",
                &json!({"item":{"type":"plan","id":"first","text":chart}}),
                "turn",
            )
            .unwrap();
        let id = reference(&stream.references.pop().unwrap()).unwrap();
        assert_eq!(store.metadata(vec![id]).unwrap().len(), 1);
        stream.observe(
            &mut tracker,
            "item/plan/delta",
            &json!({"itemId":"second","delta":"Replacement"}),
            "turn",
        );
        stream.observe(
            &mut tracker,
            "turn/completed",
            &json!({"turn":{"id":"turn","status":"completed"}}),
            "turn",
        );
        assert!(store.metadata(vec![id]).unwrap().is_empty());
        assert!(store.resolve(id).is_ok());
    }

    #[test]
    fn conversation_events_plan_completion_order_and_revisions() {
        use crate::artifacts::TranscriptEvent;
        for delta in ["", "Plan ", "Plan text", "obsolete"] {
            let mut stream = PlanStream::default();
            let mut tracker = Default::default();
            let mut events = Vec::new();
            events.extend(stream.observe(
                &mut tracker,
                "item/plan/delta",
                &json!({"delta":delta}),
                "t",
            ));
            events.extend(stream.observe(
                &mut tracker,
                "item/completed",
                &json!({"item":{"type":"plan","text":"Plan text"}}),
                "t",
            ));
            events.push(TranscriptEvent::agent("After"));
            let visible = |events: &[TranscriptEvent]| {
                conversation_events(events, InteractiveHarness::Codex)
                    .iter()
                    .map(TranscriptEvent::body)
                    .collect::<String>()
            };
            assert_eq!(visible(&events), "Plan textAfter");
            events.extend(stream.observe(
                &mut tracker,
                "item/completed",
                &json!({"item":{"type":"plan","text":"New"}}),
                "t",
            ));
            events.extend(stream.observe(
                &mut tracker,
                "turn/completed",
                &json!({"turn":{"id":"t"}}),
                "t",
            ));
            assert_eq!(visible(&events), "AfterNew");
            let markdown = events
                .iter()
                .map(|event| encode_transcript_event(event).unwrap())
                .collect::<String>();
            let replay = decode_transcript_events(&markdown).unwrap().unwrap();
            assert_eq!(visible(&replay), "AfterNew");
            assert!(transcript_has_proposal(
                &replay,
                InteractiveHarness::Codex,
                "New"
            ));
            assert!(!transcript_has_proposal(
                &replay,
                InteractiveHarness::Codex,
                "Plan text"
            ));
        }
    }
    #[tokio::test]
    async fn conversation_events_live_and_saved() {
        let temp = crate::test_support::TestTempDir::new().unwrap();
        let root = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
        let session_id = Uuid::new_v4();
        let paths = CodexSessionLogPaths {
            markdown: root.join("session.md"),
            jsonl: root.join("session.jsonl"),
        };
        let mut writer = CodexSessionLogWriter::open(&paths).unwrap();
        let (app_tx, mut app_rx) = mpsc::unbounded_channel();
        let output_buffer =
            shared_codex_session_output_buffer(7, paths.markdown.clone(), app_tx.clone());
        let options = test_codex_launch_options("question");
        let context = CodexSessionTurnContext {
            evidence: None,
            harness: InteractiveHarness::Codex,
            ask: None,
            identity: CodexSessionTurnIdentity {
                tab_id: 7,
                session_id,
                turn_index: 2,
                turn_generation: 4,
            },
            base_dir: &root,
            state_dir: &root,
            options: &options,
            cancellation_token: CancellationToken::new(),
            output_buffer: &output_buffer,
            app_tx,
        };

        let params = json!({"questions":[{"id":"one","question":"First?","header":"Hidden","options":[{"label":"Go (Recommended)","description":"Hidden"}]},{"id":"two","question":"Second?"},{"id":"three","question":"Secret?","isSecret":true}]});
        let mut usage = CodexUsageTracker::default();
        set_codex_session_usage_context(
            &mut usage,
            &json!({"thread":{"model":"resolved","serviceTier":"fast"}}),
            &options,
        );
        let reader =
            answer_codex_session_user_input_questions(&context, &mut writer, &params, &usage);
        let dialog = async {
            for notes in [None, Some("custom"), Some("private")] {
                loop {
                    if let TuiMessage::Session(TuiSessionMessage::CodexEvent {
                        event:
                            CodexSessionEvent::UserQuestion {
                                answer_sender,
                                explain,
                                ..
                            },
                        ..
                    }) = app_rx.recv().await.unwrap()
                    {
                        let (_, resolved) = explain.unwrap().origin.unwrap();
                        assert_eq!(resolved.model.as_deref(), Some("resolved"));
                        assert_eq!(resolved.codex_speed().requested_label(), "fast");
                        answer_sender
                            .send(HarnessLiveAnswer {
                                selected_index: 0,
                                selected_indices: Vec::new(),
                                notes: notes.map(str::to_owned),
                                answer: json!({}),
                            })
                            .unwrap();
                        break;
                    }
                }
            }
        };
        let (answers, ()) = tokio::join!(reader, dialog);
        assert_eq!(answers.unwrap()["three"]["answers"][0], "private");
        context.cancellation_token.cancel();
        assert!(
            answer_codex_session_user_input_questions(&context, &mut writer, &params, &usage)
                .await
                .is_err()
        );
        let markdown = std::fs::read_to_string(&paths.markdown).unwrap();
        assert!(!markdown.contains("private") && !markdown.contains("Hidden"));
        let saved = decode_transcript_events(&markdown).unwrap().unwrap();
        let live = drain_codex_session_output(&output_buffer)
            .batches
            .into_iter()
            .flat_map(|batch| batch.semantic_events)
            .collect::<Vec<_>>();
        assert_eq!(saved, live);
        assert_eq!(
            saved.iter().map(|e| e.body().trim()).collect::<Vec<_>>(),
            [
                "",
                "> **Model** First?\n>\n> **You** Go",
                "",
                "> **Model** Second?\n>\n> **You** custom",
                "",
                "> **Model** Secret?\n>\n> **You** [REDACTED]"
            ]
        );
    }

    #[test]
    fn codex_async_sensitive_input_is_redacted_in_echoed_items() {
        let temp = crate::test_support::TestTempDir::new().unwrap();
        let root = Utf8Path::from_path(temp.path()).unwrap();
        let paths = CodexSessionLogPaths {
            markdown: root.join("session.md"),
            jsonl: root.join("session.jsonl"),
        };
        let mut writer = CodexSessionLogWriter::open(&paths).unwrap();
        let input = "Answers\n[{\"answer\":\"private\"}]";
        writer.sensitive_input = Some(serde_json::to_string(input).unwrap());
        let params =
            json!({"item":{"type":"userMessage","content":[{"type":"text","text":input}]}});
        let method = "item/completed";
        writer
            .write_raw_message(&CodexAppServerMessage::Notification {
                raw: json!({"method":method,"params":params}).to_string(),
                method: method.to_owned(),
                params,
            })
            .unwrap();
        writer.flush().unwrap();
        let saved: Value = serde_json::from_str(&fs::read_to_string(paths.jsonl).unwrap()).unwrap();
        assert_eq!(saved["params"]["item"]["content"][0]["text"], "[REDACTED]");
    }

    #[test]
    fn terminal_success_flushes_logs_and_persists_checkpoint_before_returning_event() {
        let temp = crate::test_support::TestTempDir::new().unwrap();
        let root = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
        let session_id = Uuid::new_v4();
        let paths = CodexSessionLogPaths {
            markdown: root.join("session.md"),
            jsonl: root.join("session.jsonl"),
        };
        let mut writer = CodexSessionLogWriter::open(&paths).unwrap();
        writer
            .write_raw_message(&CodexAppServerMessage::Invalid {
                raw: r#"{"method":"turn/completed"}"#.to_owned(),
            })
            .unwrap();
        let (app_tx, _app_rx) = mpsc::unbounded_channel();
        let output_buffer =
            shared_codex_session_output_buffer(7, paths.markdown.clone(), app_tx.clone());
        let mut options = test_codex_launch_options("finish safely");
        options.harness_options.model = Some("gpt-5.3-codex".to_owned());
        let context = CodexSessionTurnContext {
            evidence: Some(effort::Evidence::started(
                &json!({"turn":{"id":"t","effort":"low"}}),
                "thread",
            )),
            harness: InteractiveHarness::Codex,
            ask: None,
            identity: CodexSessionTurnIdentity {
                tab_id: 7,
                session_id,
                turn_index: 2,
                turn_generation: 4,
            },
            base_dir: &root,
            state_dir: &root,
            options: &options,
            cancellation_token: CancellationToken::new(),
            output_buffer: &output_buffer,
            app_tx,
        };
        let usage = StepUsageMetrics {
            tokens_read: 1_200,
            tokens_cached: 200,
            tokens_written: 80,
            ..StepUsageMetrics::default()
        };

        let event = persist_codex_session_terminal_success(
            &context,
            &mut writer,
            usage,
            Vec::new(),
            None,
            None,
        )
        .unwrap();

        assert!(matches!(
            event,
            CodexSessionEvent::Finished { terminal, .. }
                if terminal.turn_index == 2 && terminal.requested_model.as_deref() == Some("gpt-5.3-codex") && terminal.usage == usage
        ));
        assert_eq!(
            fs::read_to_string(&paths.jsonl).unwrap(),
            "{\"method\":\"turn/completed\"}\n"
        );
        let terminal_result: InteractiveSessionTerminalResult =
            read_json(interactive_session_terminal_result_path(&root, session_id)).unwrap();
        assert_eq!(
            terminal_result.requested_effort.as_deref(),
            Some(codex_session_effort(&options))
        );
        assert_eq!(terminal_result.effective_effort.as_deref(), Some("low"));
        assert_eq!(terminal_result.format_version, 1);
        assert_eq!(terminal_result.session_id, session_id);
        assert_eq!(terminal_result.turn_index, 2);
        assert_eq!(terminal_result.turn_generation, 4);
        assert_eq!(
            terminal_result.requested_model.as_deref(),
            Some("gpt-5.3-codex")
        );
        assert_eq!(terminal_result.usage, usage);
    }

    #[test]
    fn terminal_checkpoint_failure_prevents_success_event_after_flushing_logs() {
        let temp = crate::test_support::TestTempDir::new().unwrap();
        let root = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
        let session_id = Uuid::new_v4();
        let paths = CodexSessionLogPaths {
            markdown: root.join("failed-session.md"),
            jsonl: root.join("failed-session.jsonl"),
        };
        let mut writer = CodexSessionLogWriter::open(&paths).unwrap();
        writer
            .write_raw_message(&CodexAppServerMessage::Invalid {
                raw: r#"{"method":"turn/completed","status":"completed"}"#.to_owned(),
            })
            .unwrap();
        let (app_tx, _app_rx) = mpsc::unbounded_channel();
        let output_buffer =
            shared_codex_session_output_buffer(9, paths.markdown.clone(), app_tx.clone());
        let options = test_codex_launch_options("checkpoint failure");
        let context = CodexSessionTurnContext {
            evidence: Some(effort::Evidence::default()),
            harness: InteractiveHarness::Codex,
            ask: None,
            identity: CodexSessionTurnIdentity {
                tab_id: 9,
                session_id,
                turn_index: 1,
                turn_generation: 1,
            },
            base_dir: &root,
            state_dir: &root,
            options: &options,
            cancellation_token: CancellationToken::new(),
            output_buffer: &output_buffer,
            app_tx,
        };
        let terminal_path = interactive_session_terminal_result_path(&root, session_id);
        let expected_path = terminal_path.as_std_path().to_path_buf();
        let _fault = set_before_persist_fault_hook(move |path| {
            if path == expected_path {
                bail!("injected terminal checkpoint failure");
            }
            Ok(())
        });

        let error = persist_codex_session_terminal_success(
            &context,
            &mut writer,
            StepUsageMetrics::default(),
            Vec::new(),
            None,
            None,
        )
        .unwrap_err();

        assert!(
            format!("{error:#}").contains("injected terminal checkpoint failure"),
            "{error:#}"
        );
        assert!(!terminal_path.exists());
        assert_eq!(
            fs::read_to_string(&paths.jsonl).unwrap(),
            "{\"method\":\"turn/completed\",\"status\":\"completed\"}\n"
        );
    }

    #[test]
    fn codex_session_approval_response_preserves_method_shapes() {
        assert_eq!(
            codex_approval_response_payload(
                "item/commandExecution/requestApproval",
                true,
                &json!({})
            )
            .unwrap(),
            json!({ "decision": "accept" })
        );
        assert_eq!(
            codex_approval_response_payload("item/fileChange/requestApproval", false, &json!({}))
                .unwrap(),
            json!({ "decision": "decline" })
        );
        let permission_params = json!({
            "permissions": { "networkAccess": true },
            "scope": "session",
            "strictAutoReview": false
        });
        assert_eq!(
            codex_approval_response_payload(
                "item/permissions/requestApproval",
                true,
                &permission_params
            )
            .unwrap(),
            json!({
                "permissions": { "networkAccess": true },
                "scope": "session",
                "strictAutoReview": false
            })
        );
        assert_eq!(
            codex_approval_response_payload(
                "item/permissions/requestApproval",
                false,
                &permission_params
            )
            .unwrap(),
            json!({ "decision": "denied" })
        );
        assert!(codex_approval_response_payload("execCommandApproval", true, &json!({})).is_none());
        assert!(codex_approval_response_payload("applyPatchApproval", false, &json!({})).is_none());
        assert!(codex_approval_response_payload("unknown", false, &json!({})).is_none());
        assert_eq!(
            codex_elicitation_response_payload(true),
            json!({ "action": "accept", "content": {} })
        );
        assert_eq!(
            codex_elicitation_response_payload(false),
            json!({ "action": "decline" })
        );
    }
}
