//! Per-chat Muse worker for interactive chats.
//!
//! The chat tab holds an opaque `Arc<Mutex<ChatWorker>>` handle; the
//! worker owns the (at most one) persistent host, the in-memory
//! background tracker, the ordered submission gate, and the durable
//! chat record. A host launches lazily on the first prompt that
//! needs one and is reused across idle turns. Workflow steps never
//! touch this type: they keep their ephemeral host in `run::execute`.
//! Nothing here runs on the UI thread.

use super::chat_record::{ChatRecord, ForgraPrompt, PromptDelivery};
use super::dialog::{input_answer, question_at};
use super::history::{BackgroundTracker, Classification, LiveWindow, classify_live, import_events};
use super::host::{HostSpec, PersistentHost};
use super::policy::Policy;
use super::run::{
    Chat, ConfirmedEffort, Outcome, Prepared, SessionStart, attach, configure, initialize,
    page_history, prepare_start, saved_turn_id, string, turn_loop, validate_workspace,
};
use super::transport::Wire;
use crate::artifacts::TranscriptEvent;
use crate::harness_adapters::{HarnessLiveAnswer, HarnessRequest, HarnessUserQuestion};
use anyhow::{Context, Result, bail, ensure};
use camino::Utf8PathBuf;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex as StdMutex, Weak};
use std::time::Duration;
use tokio::sync::Mutex as TokioMutex;
use uuid::Uuid;

/// Transcript/question owner for one chat, implemented by the TUI.
/// All Muse chat writes go through this sink so user-turn streaming,
/// background imports, questions, and steered prompt notes share one
/// writer and one durable identity space.
#[async_trait::async_trait]
pub(crate) trait ChatSink: Send {
    fn has_identity(&self, key: &str) -> Result<bool>;
    /// Capture images with a chat-scoped store; default is text only
    /// with the standard secret redaction.
    fn capture(&self, key: &str, text: &str) -> (String, Vec<TranscriptEvent>) {
        let _ = key;
        (crate::log_redaction::redact_secrets(text), Vec::new())
    }
    /// Persist and flush the complete batch, then make it visible.
    async fn import(&mut self, events: Vec<TranscriptEvent>) -> Result<()>;
    async fn present_question(
        &mut self,
        question: HarnessUserQuestion,
        identity: &str,
    ) -> Result<HarnessLiveAnswer>;
    /// Status notice for a background question answered by `Use recommended`.
    fn auto_answered(&mut self, _answer: &str) -> Result<()> {
        Ok(())
    }
    fn activity(&mut self, active: bool);
    fn steered_note(&mut self, turn: &str, text: &str) -> Result<()>;
    /// Optional identity-aware variant; callers default to `steered_note`.
    fn steered_note_identity(&mut self, _identity: &str, turn: &str, text: &str) -> Result<()> {
        self.steered_note(turn, text)
    }
    /// Host epoch for chat-scoped events and acknowledgements.
    fn set_epoch(&mut self, _epoch: u64) {}
    /// Mark a presented background question unavailable after host loss.
    fn question_unavailable(&mut self, _identity: &str, _epoch: u64) {}
    /// Plain conversation text for a posture handoff prompt.
    fn conversation_text(&self) -> Result<String> {
        bail!("Previous Muse context unavailable. Use /fresh.")
    }
    /// Current turn generation for visible background projections.
    fn set_generation(&mut self, _generation: u64) {}
}

/// Submission intent recorded from what the chat showed at submit time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PromptIntent {
    Normal,
    SteerAttempt,
}

impl std::fmt::Debug for WorkerOutcome {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            WorkerOutcome::Turn(_) => f.write_str("WorkerOutcome::Turn"),
            WorkerOutcome::Steered { turn } => {
                write!(f, "WorkerOutcome::Steered({turn})")
            }
        }
    }
}

#[allow(dead_code, clippy::large_enum_variant)]
pub(crate) enum WorkerOutcome {
    Turn(Outcome),
    /// Accepted into an automatic turn; recorded as a read-only note.
    Steered {
        turn: String,
    },
}

/// Lock-free projection for the tab: background activity, blocked
/// and unconfirmed gates, conflict state, and the live epoch.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct WorkerSnapshot {
    pub background_active: bool,
    pub background_waiting: bool,
    pub auto_turn: Option<String>,
    pub blocked: bool,
    pub blocked_unavailable: bool,
    pub unconfirmed: bool,
    pub conflict: bool,
    pub has_host: bool,
    pub epoch: u64,
}

enum Reconcile {
    Settled,
    Active,
    Waiting,
    Conflict(String),
}

enum HostLease {
    Reused,
    Launched,
}

enum SteerNow {
    Accepted { turn: String },
    Uncertain,
    NotNow,
}

#[allow(dead_code)]
pub(crate) enum UnconfirmedRetry {
    Steered { turn: String },
    AsNormal { prompt: String },
}

impl std::fmt::Debug for ChatWorker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ChatWorker")
            .field("epoch", &self.epoch)
            .field("has_host", &self.host.is_some())
            .field("shutdown", &self.shutdown)
            .finish_non_exhaustive()
    }
}

pub(crate) struct ChatWorker {
    record_path: Utf8PathBuf,
    sink: Box<dyn ChatSink>,
    host: Option<PersistentHost>,
    epoch: u64,
    record: Option<ChatRecord>,
    tracker: BackgroundTracker,
    snapshot: Arc<StdMutex<WorkerSnapshot>>,
    shutdown: bool,
    pump_started: bool,
    last_activity_sent: bool,
    turn_uncertain: bool,
    cancelled_turns: Vec<String>,
    question_auto_answer: crate::harness_config::ModelQuestionMode,
    self_arc: Option<Weak<TokioMutex<ChatWorker>>>,
}

impl ChatWorker {
    pub(crate) fn new(record_path: Utf8PathBuf, sink: Box<dyn ChatSink>) -> Self {
        Self {
            record_path,
            sink,
            host: None,
            epoch: 0,
            record: None,
            tracker: BackgroundTracker::default(),
            snapshot: Arc::new(StdMutex::new(WorkerSnapshot::default())),
            shutdown: false,
            pump_started: false,
            last_activity_sent: false,
            turn_uncertain: false,
            cancelled_turns: Vec::new(),
            question_auto_answer: crate::harness_config::ModelQuestionMode::WaitForUser,
            self_arc: None,
        }
    }

    /// Bind the owning Arc so the idle pump can be spawned lazily
    /// after the first turn completes.
    pub(crate) fn bind_arc(&mut self, arc: Arc<TokioMutex<ChatWorker>>) {
        self.self_arc = Some(Arc::downgrade(&arc));
    }

    pub(crate) fn snapshot(&self) -> Arc<StdMutex<WorkerSnapshot>> {
        self.snapshot.clone()
    }

    pub(crate) fn note_generation(&mut self, generation: u64) {
        self.sink.set_generation(generation);
    }

    fn sync_snapshot(&mut self) {
        let mut snap = self.snapshot.lock().expect("worker snapshot lock");
        snap.background_active = self.tracker.is_active();
        snap.background_waiting = self.tracker.waiting_for_input();
        snap.auto_turn = self.tracker.auto_turn().map(str::to_owned);
        snap.blocked = self.record.as_ref().is_some_and(|r| r.blocked.is_some());
        snap.blocked_unavailable = self
            .record
            .as_ref()
            .and_then(|r| r.blocked.as_ref())
            .is_some_and(|b| b.unavailable);
        snap.unconfirmed = self.record.as_ref().and_then(|r| r.unconfirmed()).is_some();
        snap.has_host = self.host.is_some();
        snap.epoch = self.epoch;
    }

    fn update_activity(&mut self) {
        let active = self.tracker.is_active();
        if active != self.last_activity_sent {
            self.last_activity_sent = active;
            self.sink.activity(active);
        }
        self.sync_snapshot();
    }

    fn root_of(req: &HarnessRequest) -> &camino::Utf8Path {
        req.execution
            .workspace
            .workspace_writable_root
            .as_deref()
            .unwrap_or(&req.cwd)
    }

    fn spec_for(req: &HarnessRequest, root: &camino::Utf8Path, policy: &Policy) -> HostSpec {
        HostSpec {
            root: root.to_owned(),
            cwd: req.cwd.clone(),
            target: req.execution.workspace.catalog_root.clone(),
            policy: policy.clone(),
            project_environment: req.execution.workspace.project_environment.clone(),
        }
    }

    fn fresh_flag(req: &HarnessRequest) -> bool {
        req.execution
            .workspace
            .muse_recovery
            .as_ref()
            .is_some_and(|recovery| recovery.fresh)
    }

    /// Submit one prompt. Calls are serialized by the worker lock the
    /// caller holds; later prompts queue behind an unconfirmed steer
    /// or an unresolved background request.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn run_turn(
        &mut self,
        req: &HarnessRequest,
        prompt: &str,
        plan: bool,
        chat: &mut Option<&mut dyn Chat>,
        intent: PromptIntent,
    ) -> Result<WorkerOutcome> {
        validate_workspace(req)?;
        ensure!(!self.shutdown, "Muse chat worker is shut down");
        self.question_auto_answer = req.execution.control.question_auto_answer;
        let fresh_submission = Self::fresh_flag(req);
        if !fresh_submission
            && self.record.is_none()
            && self.record_path.try_exists().unwrap_or(false)
        {
            let record = ChatRecord::load(&self.record_path)?;
            self.record = Some(record);
            self.sync_snapshot();
        }
        ensure!(
            fresh_submission || !self.snapshot.lock().expect("snapshot").conflict,
            "Muse chat history conflicts. Use /fresh."
        );
        if let Some(record) = &self.record {
            ensure!(
                fresh_submission || record.blocked.is_none(),
                "Muse background request is unresolved. Answer it, reconnect, cancel the interrupted turn, or use /fresh."
            );
            ensure!(
                fresh_submission
                    || record.unconfirmed().is_none()
                    || self.host.as_ref().is_none_or(PersistentHost::failed),
                "Muse prompt delivery is unconfirmed. Retry or discard it explicitly."
            );
        }
        let root = Self::root_of(req).to_owned();
        // Posture replacement with an incompatible saved policy uses
        // the existing transcript handoff: fresh session, rewritten
        // prompt, old host stopped by the replacement flow. A
        // posture-changing prompt never steers the old host.
        let mut handoff_prompt: Option<String> = None;
        let mut handoff_fresh = false;
        if !fresh_submission {
            let recovery_path = req
                .execution
                .workspace
                .muse_recovery
                .as_ref()
                .map(|recovery| recovery.path.clone())
                .unwrap_or_else(|| self.record_path.with_file_name("muse.json"));
            let host = self
                .host
                .as_ref()
                .filter(|host| host.attached.is_some() && !host.failed());
            let intended = Policy::resolve(req, true)?;
            let posture_changed =
                host.is_some_and(|host| !host.spec.matches(&Self::spec_for(req, &root, &intended)));
            let saved = super::recovery::Recovery::load(&recovery_path)
                .ok()
                .filter(|saved| saved.complete);
            let model_reset = saved
                .as_ref()
                .is_some_and(|saved| saved.model.is_some() && req.options.model.is_none());
            let needs_handoff = saved.as_ref().is_some_and(|saved| {
                saved.cwd != req.cwd || !saved.policy.compatible_with(&intended)
            });
            if posture_changed || needs_handoff || model_reset {
                let history = self.sink.conversation_text()?;
                if !history.trim().is_empty() {
                    handoff_prompt = Some(format!(
                        "Previous conversation:{history}\n\nCurrent question:\n{prompt}"
                    ));
                    handoff_fresh = true;
                } else if model_reset {
                    bail!("Previous Muse context unavailable. Use /fresh.");
                } else if posture_changed {
                    // A posture change cannot resume the old session. Start
                    // a fresh session with the new prompt when no transcript
                    // context exists to carry over.
                    handoff_fresh = true;
                }
            }
        }
        if !handoff_fresh && intent == PromptIntent::SteerAttempt {
            match self.try_steer_now(req, prompt, chat).await? {
                SteerNow::Accepted { turn } => {
                    self.start_pump_if_needed();
                    return Ok(WorkerOutcome::Steered { turn });
                }
                SteerNow::Uncertain => {
                    bail!("Muse prompt delivery is unconfirmed. Retry or discard it explicitly.")
                }
                SteerNow::NotNow => {}
            }
        }
        let effective_prompt: &str = handoff_prompt.as_deref().unwrap_or(prompt);
        let (policy, lease) = self
            .ensure_host(req, &root, effective_prompt, chat, handoff_fresh)
            .await?;
        if !fresh_submission && let Some(record) = &self.record {
            ensure!(
                record.blocked.is_none(),
                "Muse background request is unresolved. Answer it, reconnect, cancel the interrupted turn, or use /fresh."
            );
            ensure!(
                record.unconfirmed().is_none(),
                "Muse prompt delivery is unconfirmed. Retry or discard it explicitly."
            );
        }
        if matches!(lease, HostLease::Reused) {
            self.reconcile_before_prompt(req).await?;
            self.configure_reused_host(req).await?;
        }
        let mut active = None;
        let result = {
            let host = self.host.as_mut().expect("host after ensure");
            let attached = host.attached.as_mut().expect("attached host");
            let mut wire = Wire::Persistent(&mut host.wire);
            let policy_ref = &policy;
            tokio::select! {
                biased;
                _ = req.execution.control.cancellation_token.cancelled() => Err(anyhow::anyhow!("Muse cancelled")),
                _ = tokio::time::sleep(req.timeout), if !req.timeout.is_zero() => Err(anyhow::anyhow!("Muse turn timed out")),
                result = turn_loop(&mut wire, req, &root, policy_ref, attached, effective_prompt, plan, chat, &mut active) => result,
            }
        };
        match result {
            Ok(out) => {
                // The saved turn's own events are already accounted
                // for by the turn loop's durable saves; sync the
                // reconciliation checkpoint to the turn cursor so
                // live classification only spans post-turn events.
                if let Some(record) = &mut self.record
                    && let Some(cursor) = self
                        .host
                        .as_ref()
                        .and_then(|host| host.attached.as_ref())
                        .map(|attached| attached.state.cursor.clone())
                {
                    let mut next = record.clone();
                    next.checkpoint = cursor;
                    if let Err(error) = next.save() {
                        self.snapshot.lock().expect("snapshot").conflict = true;
                        tracing::warn!("Muse checkpoint save after turn failed: {error:#}");
                    } else {
                        *record = next;
                    }
                }
                // Terminal safe point: reconcile before the next
                // normal prompt so update and user-turn order agree.
                if let Reconcile::Conflict(message) = self.reconcile_live().await {
                    if self.host.as_ref().is_some_and(|host| host.failed()) {
                        let _ = self.drop_failed_host().await;
                    } else {
                        self.snapshot.lock().expect("snapshot").conflict = true;
                    }
                    tracing::warn!("Muse reconcile after turn blocked: {message}");
                }
                self.update_activity();
                self.start_pump_if_needed();
                Ok(WorkerOutcome::Turn(out))
            }
            Err(error) if req.execution.control.cancellation_token.is_cancelled() => {
                self.interrupt_and_drain().await;
                Err(error)
            }
            Err(error) => {
                let diagnostic = self.drop_failed_host().await;
                self.turn_uncertain = true;
                Err(if diagnostic.is_empty() {
                    error
                } else {
                    error.context(format!("Muse diagnostics: {diagnostic}"))
                })
            }
        }
    }

    async fn configure_reused_host(&mut self, req: &HarnessRequest) -> Result<()> {
        let host = self.host.as_mut().expect("host after ensure");
        let attached = host.attached.as_mut().expect("attached host");
        let clear = attached.state.effort.is_some() && req.options.effort.is_none();
        let model_changed = attached.state.model != req.options.model
            || req
                .options
                .model
                .as_deref()
                .is_some_and(|model| attached.session["modelId"].as_str() != Some(model));
        let effort_needs_config = (req.options.effort.is_some() || clear)
            && attached.confirmed_effort != ConfirmedEffort::Known(req.options.effort.clone());
        if !(model_changed || effort_needs_config) {
            return Ok(());
        }
        let saved_effort = attached.state.effort.clone();
        let mut wire = Wire::Persistent(&mut host.wire);
        configure(
            &mut wire,
            &mut attached.session,
            req,
            clear,
            &mut attached.confirmed_effort,
            saved_effort.as_deref(),
        )
        .await?;
        attached.state.model = req.options.model.clone();
        attached.state.effort = req.options.effort.clone();
        Ok(())
    }

    async fn ensure_host(
        &mut self,
        req: &HarnessRequest,
        root: &camino::Utf8Path,
        prompt: &str,
        chat: &mut Option<&mut dyn Chat>,
        force_fresh: bool,
    ) -> Result<(Policy, HostLease)> {
        let policy = Policy::resolve(req, true)?;
        let desired = Self::spec_for(req, root, &policy);
        let fresh = force_fresh || Self::fresh_flag(req);
        if self.host.as_mut().is_some_and(|host| host.failed()) {
            let _ = self.drop_failed_host().await;
        }
        if let Some(host) = &self.host {
            let attached = host.attached.is_some();
            let matches = host.spec.matches(&desired);
            if !fresh && attached && matches {
                ensure!(
                    !self.turn_uncertain,
                    "Muse delivery uncertain. Inspect the workspace and retry explicitly or use /fresh."
                );
                return Ok((policy, HostLease::Reused));
            }
            let active = self.tracker.is_active();
            if active {
                let confirmed = self.confirm_replacement(chat).await?;
                ensure!(confirmed, "Muse host replacement cancelled");
                self.shutdown_host(true).await;
            } else {
                self.shutdown_host(false).await;
            }
        }
        self.launch_and_attach(req, root, &policy, desired, prompt, chat, fresh)
            .await?;
        Ok((policy, HostLease::Launched))
    }

    async fn confirm_replacement(&mut self, chat: &mut Option<&mut dyn Chat>) -> Result<bool> {
        let host = chat.as_mut().context("Muse chat unavailable")?;
        let running = self
            .tracker
            .auto_turn()
            .map(|turn| format!("automatic turn {turn}"))
            .unwrap_or_else(|| {
                let commands = self.tracker.detached_command_count();
                if commands > 0 {
                    format!(
                        "{commands} detached background command{}",
                        if commands == 1 { "" } else { "s" }
                    )
                } else {
                    "background work".to_owned()
                }
            });
        let waiting = if self.tracker.waiting_for_input() {
            " waiting for input"
        } else {
            ""
        };
        let question = HarnessUserQuestion {
            kind: crate::harness_adapters::HarnessQuestionKind::MuseInput {
                other_index: Some(1),
                multi: false,
            },
            question: format!(
                "Switching Muse posture stops {running}{waiting}. Its managed commands will be cancelled; the session resumes later. Stop it and switch?"
            ),
            options: vec![
                crate::workflows::types::UserQuestionOption {
                    label: "Stop background work and switch".into(),
                    description: "Cancels managed background commands".into(),
                    recommended: false,
                },
                crate::workflows::types::UserQuestionOption {
                    label: "Cancel".into(),
                    description: "".into(),
                    recommended: false,
                },
            ],
            explain: None,
            restored_indices: vec![],
        };
        let answer = host.question(question).await?;
        Ok(answer.selected_index == 0)
    }

    #[allow(clippy::too_many_arguments)]
    async fn launch_and_attach(
        &mut self,
        req: &HarnessRequest,
        root: &camino::Utf8Path,
        policy: &Policy,
        desired: HostSpec,
        prompt: &str,
        chat: &mut Option<&mut dyn Chat>,
        fresh: bool,
    ) -> Result<()> {
        // Resolve local recovery before opening a process. An explicit
        // fresh start bypasses the saved-policy resume checks by design.
        let start = if fresh {
            SessionStart::Fresh
        } else {
            match prepare_start(req, root, true, policy, prompt).await? {
                Prepared::Completed(_) => {
                    bail!("Muse completed result requires a workflow host")
                }
                Prepared::Start(start) => start,
            }
        };
        // Load the chat record before a settling question can be
        // presented, so durable blocked-request state exists first.
        let resume_seed = match &start {
            SessionStart::Resume(saved) => Some((saved.session.clone(), saved.cursor.clone())),
            _ => None,
        };
        let resume_record = match &resume_seed {
            Some((session, cursor)) => Some(ChatRecord::load_or_seed(
                &self.record_path,
                session,
                cursor,
            )?),
            None => None,
        };
        // A preceding host must be confirmed exited before spawning.
        if let Some(mut old) = self.host.take() {
            old.confirm_exited().await?;
        }
        let epoch = self.epoch + 1;
        let mut host = PersistentHost::launch(desired, epoch).await?;
        self.epoch = epoch;
        self.sink.set_epoch(epoch);
        {
            let mut wire = Wire::Persistent(&mut host.wire);
            if let Err(error) = initialize(&mut wire).await {
                return Err(self.fail_launched_host(host, error).await);
            }
        }
        if let Some(record) = &resume_record {
            self.record = Some(record.clone());
        }
        if let SessionStart::Resume(saved) = &start
            && !self.cancelled_turns.is_empty()
        {
            let turns = std::mem::take(&mut self.cancelled_turns);
            for turn in turns {
                let mut wire = Wire::Persistent(&mut host.wire);
                let _ = tokio::time::timeout(
                    Duration::from_secs(2),
                    wire.call(
                        "turn/interrupt",
                        json!({
                            "sessionId": saved.session,
                            "turnId": turn,
                            "commandId": Uuid::now_v7()
                        }),
                    ),
                )
                .await;
            }
        } else if matches!(&start, SessionStart::Fresh) {
            self.cancelled_turns.clear();
        }
        if let SessionStart::Resume(saved) = &start {
            self.host = Some(host);
            let settled = self.settle_attached_turn(req, &saved.session, saved).await;
            host = self.host.take().expect("host after settle");
            if let Err(error) = settled {
                return Err(self.fail_launched_host(host, error).await);
            }
        }
        let fresh_session = matches!(&start, SessionStart::Fresh);
        let forgra = resume_record
            .as_ref()
            .map(|record| super::history::ForgraPrompts {
                commands: record.forgra_commands(),
                text_hashes: record.forgra_text_hashes(),
            });
        let result = {
            let mut wire = Wire::Persistent(&mut host.wire);
            attach(
                &mut wire,
                req,
                root,
                policy,
                start,
                prompt,
                chat,
                false,
                forgra.as_ref(),
                true,
            )
            .await
        };
        let attached = match result {
            Ok(attached) => attached,
            Err(error) => return Err(self.fail_launched_host(host, error).await),
        };
        let session = attached.id.clone();
        let mut attach_cursor = attached.state.cursor.clone();
        host.attached = Some(attached);
        if fresh_session {
            // A new session may report its live head on session/read.
            // There is no saved turn or background history to reconcile
            // yet, so seed the first checkpoint at that head.
            let head = {
                let mut wire = Wire::Persistent(&mut host.wire);
                wire.call("session/read", json!({"sessionId": session.clone()}))
                    .await
                    .ok()
                    .and_then(|read| string(&read, "viewCursor").ok().map(str::to_owned))
            };
            if let Some(head) = head {
                attach_cursor = head;
            }
            if let Some(attached) = host.attached.as_mut() {
                attached.state.cursor = attach_cursor.clone();
            }
        }
        let record = (|| -> Result<ChatRecord> {
            let record = if fresh {
                ChatRecord::seed(self.record_path.clone(), &session, &attach_cursor)
            } else if let Some((expected, cursor)) = resume_seed {
                ensure!(
                    expected == session,
                    "Muse chat record belongs to another session. Use /fresh."
                );
                // Re-read after settling, which may have updated a
                // durable blocked request through the same record.
                ChatRecord::load_or_seed(&self.record_path, &session, &cursor)?
            } else {
                ChatRecord::load_or_seed_fresh(&self.record_path, &session, &attach_cursor)?
            };
            record.save()?;
            Ok(record)
        })();
        let record = match record {
            Ok(record) => record,
            Err(error) => {
                self.record = None;
                return Err(self.fail_launched_host(host, error).await);
            }
        };
        self.host = Some(host);
        self.record = Some(record);
        if fresh_session {
            // Fold setup notifications queued during attach into the
            // attached state before the turn loop observes live events.
            self.drain_wire_available().await;
        } else if let Err(error) = self.reconcile_before_prompt(req).await {
            let host = self.host.take().expect("host");
            return Err(self.fail_launched_host(host, error).await);
        }
        self.turn_uncertain = false;
        if fresh {
            self.snapshot.lock().expect("snapshot").conflict = false;
        }
        self.tracker.reset();
        self.update_activity();
        Ok(())
    }

    async fn fail_launched_host(
        &mut self,
        host: PersistentHost,
        error: anyhow::Error,
    ) -> anyhow::Error {
        if let Some(record) = &mut self.record
            && record.blocked.is_some()
        {
            let mut next = record.clone();
            if let Some(blocked) = &mut next.blocked {
                blocked.unavailable = true;
            }
            if next.save().is_ok() {
                *record = next;
            }
        }
        let diagnostic = host.shutdown().await;
        self.host = None;
        self.tracker.reset();
        self.sync_snapshot();
        if diagnostic.is_empty() {
            error
        } else {
            error.context(format!("Muse diagnostics: {diagnostic}"))
        }
    }

    /// Pump a newly attached host until an automatic turn found at
    /// attach settles: never interrupt it, answer its requests via
    /// the durable background-question path, and stop at idle.
    async fn settle_attached_turn(
        &mut self,
        req: &HarnessRequest,
        session_id: &str,
        saved: &super::recovery::State,
    ) -> Result<()> {
        if !saved.complete {
            // A continuing saved turn keeps the existing attach path.
            return Ok(());
        }
        let saved_turn = saved_turn_id(saved);
        loop {
            if self.shutdown {
                bail!("Muse chat worker is shut down");
            }
            let host = self.host.as_mut().context("Missing Muse host")?;
            let mut wire = Wire::Persistent(&mut host.wire);
            let read = wire
                .call("session/read", json!({"sessionId": session_id}))
                .await?;
            let pending = read["pendingRequests"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            if let Some(pointer) = pending.first() {
                let mut pointer = pointer.clone();
                if pointer["sessionId"].as_str().is_none() {
                    pointer["sessionId"] = json!(session_id);
                }
                let approval = pointer["kind"] == "approval";
                let event = json!({
                    "method": if approval { "approval/request" } else { "userInput/request" },
                    "params": pointer.clone(),
                });
                self.tracker.observe_event(&event, saved_turn.as_deref());
                self.handle_background_request(&pointer, approval, None, Some(session_id))
                    .await?;
                continue;
            }
            if matches!(
                read["session"]["status"].as_str(),
                Some("idle" | "notLoaded")
            ) {
                self.tracker
                    .observe_snapshot(&read, &[], saved_turn.as_deref());
                self.update_activity();
                return Ok(());
            }
            let active = read["session"]["activeTurnId"].as_str().map(str::to_owned);
            ensure!(
                active.as_deref() != saved_turn.as_deref(),
                "Muse saved turn is still running"
            );
            if req.execution.control.cancellation_token.is_cancelled() {
                bail!("Muse cancelled");
            }
            self.tracker
                .observe_snapshot(&read, &[], saved_turn.as_deref());
            let next = wire.next_event(Duration::from_millis(200)).await;
            self.update_activity();
            match next {
                None => continue,
                Some(Err(error)) => return Err(error),
                Some(Ok(event)) => {
                    let method = event["method"].as_str().unwrap_or_default().to_owned();
                    self.tracker.observe_event(&event, saved_turn.as_deref());
                    if method == "approval/request" || method == "userInput/request" {
                        let params = event["params"].clone();
                        let approval = method == "approval/request";
                        let request = event.get("id").cloned();
                        self.update_activity();
                        self.handle_background_request(
                            &params,
                            approval,
                            request.as_ref(),
                            Some(session_id),
                        )
                        .await?;
                        continue;
                    }
                    self.update_activity();
                }
            }
        }
    }

    fn observe_attached_session_event(&mut self, event: &Value) {
        if let Some(attached) = self.host.as_mut().and_then(|host| host.attached.as_mut()) {
            attached.observe_session_event(event);
        }
    }

    /// Reconcile at a safe point: fetch the authoritative snapshot
    /// and ordered delta since the checkpoint, classify, persist
    /// imports durably, then advance the checkpoint. Never advances
    /// across an active turn or an unresolved provider request.
    /// Drain immediately available wire events into the tracker so
    /// events already accounted for by a snapshot/page window are
    /// not replayed into the next user turn. A provider request
    /// stops the drain and stays queued for handling.
    async fn drain_wire_available(&mut self) {
        let saved_turn = self
            .host
            .as_ref()
            .and_then(|host| host.attached.as_ref())
            .and_then(|attached| saved_turn_id(&attached.state));
        loop {
            let next = {
                let Some(host) = self.host.as_mut() else {
                    return;
                };
                host.wire.next_event(Duration::ZERO).await
            };
            match next {
                None => return,
                Some(Err(_)) => return,
                Some(Ok(event)) => {
                    let method = event["method"].as_str().unwrap_or_default();
                    self.tracker.observe_event(&event, saved_turn.as_deref());
                    self.observe_attached_session_event(&event);
                    if method == "approval/request" || method == "userInput/request" {
                        if let Some(host) = self.host.as_mut() {
                            host.wire.push_front_event(event);
                        }
                        self.update_activity();
                        return;
                    }
                }
            }
        }
    }

    async fn reconcile_live(&mut self) -> Reconcile {
        self.drain_wire_available().await;
        let Some(host) = self.host.as_mut() else {
            return Reconcile::Settled;
        };
        if host.failed() {
            return Reconcile::Conflict("Muse host failed".into());
        }
        let Some(attached) = host.attached.as_ref() else {
            return Reconcile::Settled;
        };
        let session = attached.id.clone();
        let saved_turn = saved_turn_id(&attached.state);
        let read = {
            let host = self.host.as_mut().expect("host");
            let mut wire = Wire::Persistent(&mut host.wire);
            wire.call(
                "session/read",
                json!({"sessionId": session, "excludeItems": false}),
            )
            .await
        };
        let read = match read {
            Ok(read) => read,
            Err(error) => return Reconcile::Conflict(error.to_string()),
        };
        let head = match string(&read, "viewCursor") {
            Ok(head) => head.to_owned(),
            Err(_) => return Reconcile::Conflict("Muse history is unavailable".into()),
        };
        let items = match super::run::attached_items(&read, &head) {
            Ok(items) => items,
            Err(error) => return Reconcile::Conflict(error.to_string()),
        };
        self.tracker
            .observe_snapshot(&read, &items, saved_turn.as_deref());
        if let Err(error) = self.resolve_accepted_prompts(&items) {
            self.update_activity();
            return Reconcile::Conflict(error.to_string());
        }
        let (checkpoint, forgra) = match &self.record {
            Some(record) => (
                record.checkpoint.clone(),
                super::history::ForgraPrompts {
                    commands: record.forgra_commands(),
                    text_hashes: record.forgra_text_hashes(),
                },
            ),
            None => (String::new(), super::history::ForgraPrompts::default()),
        };
        let delta = if head != checkpoint && !checkpoint.is_empty() {
            let host = self.host.as_mut().expect("host");
            let mut wire = Wire::Persistent(&mut host.wire);
            match page_history(&mut wire, &session, &checkpoint, &head).await {
                Ok(delta) => delta,
                Err(_) => {
                    self.update_activity();
                    return Reconcile::Conflict(
                        "Muse history is unavailable. Retry explicitly or use /fresh.".into(),
                    );
                }
            }
        } else {
            Vec::new()
        };
        let classification = {
            let sink = &self.sink;
            let has = |key: &str| sink.has_identity(key);
            classify_live(
                &session,
                saved_turn.as_deref(),
                &checkpoint,
                &head,
                &LiveWindow {
                    delta: &delta,
                    snapshot: &read,
                    items: &items,
                },
                &forgra,
                &has,
            )
        };
        match classification {
            Classification::Blocked(super::history::BlockedReason::ActiveTurn) => {
                self.update_activity();
                Reconcile::Active
            }
            Classification::Blocked(super::history::BlockedReason::WaitingForInput) => {
                self.update_activity();
                Reconcile::Waiting
            }
            Classification::Conflict(message) => {
                self.update_activity();
                Reconcile::Conflict(message)
            }
            Classification::Advance { head, imports } => {
                if !imports.is_empty() {
                    let mut events = Vec::new();
                    for import in &imports {
                        let (text, references) = self.sink.capture(&import.key, &import.joined());
                        events.extend(import_events(import, &text, references));
                    }
                    if let Err(error) = self.sink.import(events).await {
                        self.update_activity();
                        return Reconcile::Conflict(format!(
                            "Muse background import failed: {error:#}"
                        ));
                    }
                }
                // Transcript batch is durable; only now advance.
                if let Some(record) = &mut self.record {
                    let mut next = record.clone();
                    next.checkpoint = head.clone();
                    if let Err(error) = next.save() {
                        self.update_activity();
                        return Reconcile::Conflict(format!(
                            "Muse chat record save failed: {error:#}"
                        ));
                    }
                    *record = next;
                }
                if let Some(host) = self.host.as_mut()
                    && let Some(attached) = host.attached.as_mut()
                {
                    attached.state.cursor = head;
                }
                self.update_activity();
                Reconcile::Settled
            }
        }
    }

    /// A recorded steer whose acknowledgement was lost is resolved when
    /// the session history proves the recorded command was accepted.
    fn resolve_accepted_prompts(&mut self, items: &[Value]) -> Result<()> {
        let Some(record) = &self.record else {
            return Ok(());
        };
        let mut accepted = Vec::new();
        for prompt in &record.prompts {
            if !matches!(
                prompt.delivery,
                PromptDelivery::Pending | PromptDelivery::Unconfirmed
            ) {
                continue;
            }
            let command = prompt.command_id.to_string();
            if let Some(item) = items.iter().find(|item| {
                item["kind"] == "userMessage"
                    && item["commandId"].as_str() == Some(command.as_str())
                    && prompt
                        .turn_id
                        .as_deref()
                        .is_none_or(|turn| item["turnId"].as_str() == Some(turn))
            }) {
                let turn = prompt
                    .turn_id
                    .clone()
                    .or_else(|| item["turnId"].as_str().map(str::to_owned))
                    .unwrap_or_default();
                accepted.push((prompt.command_id, turn, prompt.text.clone()));
            }
        }
        for (command_id, turn, text) in accepted {
            self.sink
                .steered_note_identity(&command_id.to_string(), &turn, &text)?;
            if let Some(record) = &mut self.record {
                let mut next = record.clone();
                if let Some(prompt) = next
                    .prompts
                    .iter_mut()
                    .find(|prompt| prompt.command_id == command_id)
                {
                    prompt.delivery = PromptDelivery::Accepted;
                    if prompt.turn_id.as_deref().is_none_or(str::is_empty) && !turn.is_empty() {
                        prompt.turn_id = Some(turn);
                    }
                }
                next.save()?;
                *record = next;
            }
        }
        Ok(())
    }

    async fn reconcile_before_prompt(&mut self, req: &HarnessRequest) -> Result<()> {
        loop {
            if req.execution.control.cancellation_token.is_cancelled() {
                bail!("Muse cancelled");
            }
            match self.reconcile_live().await {
                Reconcile::Settled => return Ok(()),
                Reconcile::Conflict(message) => {
                    if self.host.as_ref().is_some_and(|host| host.failed()) {
                        let _ = self.drop_failed_host().await;
                        bail!("Muse host lost: {message}");
                    }
                    self.snapshot.lock().expect("snapshot").conflict = true;
                    bail!("{message}");
                }
                Reconcile::Active | Reconcile::Waiting => {
                    self.pump_wait(req).await?;
                }
            }
        }
    }

    /// Wait for one live event while reconciliation is blocked,
    /// answering provider requests through the durable path. An
    /// active automatic turn is observed, never interrupted.
    async fn pump_wait(&mut self, req: &HarnessRequest) -> Result<()> {
        let saved_turn = self
            .host
            .as_ref()
            .and_then(|host| host.attached.as_ref())
            .and_then(|attached| saved_turn_id(&attached.state));
        let event = {
            let host = self.host.as_mut().context("Missing Muse host")?;
            let mut wire = Wire::Persistent(&mut host.wire);
            tokio::select! {
                biased;
                _ = req.execution.control.cancellation_token.cancelled() => bail!("Muse cancelled"),
                event = wire.next_event(Duration::from_millis(200)) => event,
            }
        };
        match event {
            None => Ok(()),
            Some(Err(error)) => Err(error),
            Some(Ok(event)) => {
                let method = event["method"].as_str().unwrap_or_default().to_owned();
                if method == "approval/request" || method == "userInput/request" {
                    let params = event["params"].clone();
                    let approval = method == "approval/request";
                    let request = event.get("id").cloned();
                    return self
                        .handle_background_request(&params, approval, request.as_ref(), None)
                        .await;
                }
                self.tracker.observe_event(&event, saved_turn.as_deref());
                self.observe_attached_session_event(&event);
                self.update_activity();
                Ok(())
            }
        }
    }

    async fn fetch_background_full(
        &mut self,
        approval: bool,
        request_id: &str,
        turn_id: &str,
        session_hint: &str,
    ) -> Result<Value> {
        let session = self
            .host
            .as_ref()
            .and_then(|host| host.session_id().map(str::to_owned))
            .filter(|id| !id.is_empty())
            .or_else(|| (!session_hint.is_empty()).then(|| session_hint.to_owned()))
            .context("Missing Muse session")?;
        // One pending-list method serves both kinds, as in dialog.rs.
        let (method, list_key, id_key) = if approval {
            ("approval/listPending", "approvals", "approvalId")
        } else {
            ("approval/listPending", "userInputs", "userInputId")
        };
        let pending = {
            let host = self.host.as_mut().context("Missing Muse host")?;
            let mut wire = Wire::Persistent(&mut host.wire);
            wire.call(method, json!({"sessionId": session})).await?
        };
        let matches: Vec<&Value> = pending[list_key]
            .as_array()
            .context("Invalid Muse pending list")?
            .iter()
            .filter(|entry| {
                entry[id_key] == request_id
                    && entry["sessionId"] == session
                    && (turn_id.is_empty() || entry["turnId"] == turn_id)
            })
            .collect();
        ensure!(matches.len() == 1, "Muse request changed or expired");
        Ok(matches[0].clone())
    }

    fn mark_blocked_unavailable(&mut self, identity: &str) -> Result<()> {
        if let Some(record) = &mut self.record {
            let mut next = record.clone();
            if let Some(blocked) = &mut next.blocked {
                blocked.unavailable = true;
            }
            next.save()?;
            *record = next;
        }
        self.sink.question_unavailable(identity, self.epoch);
        self.sync_snapshot();
        Ok(())
    }

    /// Present and answer one background provider request. State is
    /// recorded before presentation; an authorization failure keeps
    /// the stored answer for explicit resubmission after a separate
    /// grant restoration, and an uncertain submission is never resent.
    async fn handle_background_request(
        &mut self,
        params: &Value,
        approval: bool,
        event_id: Option<&Value>,
        session_hint: Option<&str>,
    ) -> Result<()> {
        let id_key = if approval {
            "approvalId"
        } else {
            "userInputId"
        };
        let mut request_id = params[id_key].as_str().unwrap_or_default().to_owned();
        let mut turn_id = params["turnId"].as_str().unwrap_or_default().to_owned();
        let full = if event_id.is_some() && params.get("availableChoices").is_some()
            || event_id.is_some() && params.get("questions").is_some()
        {
            params.clone()
        } else {
            self.fetch_background_full(
                approval,
                &request_id,
                &turn_id,
                params["sessionId"]
                    .as_str()
                    .or(session_hint)
                    .unwrap_or_default(),
            )
            .await?
        };
        if turn_id.is_empty()
            && let Some(full_turn_id) = full["turnId"].as_str().filter(|value| !value.is_empty())
        {
            turn_id = full_turn_id.to_owned();
        }
        if request_id.is_empty()
            && let Some(full_request_id) = full[id_key].as_str().filter(|value| !value.is_empty())
        {
            request_id = full_request_id.to_owned();
        }
        let count = if approval {
            1
        } else {
            full["questions"]
                .as_array()
                .context("Missing Muse questions")?
                .len()
        };
        let mut first = question_at(&full, approval, 0)?;
        crate::acp::tag_question_request(&mut first.question.question);
        let scoped = ChatRecord::scoped_blocked_identity(self.epoch, &first.identity);
        // Reuse an existing durable record for the same request
        // (host-loss resolution) instead of recording it twice.
        let existing = self
            .record
            .as_ref()
            .and_then(|record| record.blocked.clone())
            .filter(|blocked| blocked.request_sha256 == first.identity);
        let stored_answer = existing.as_ref().and_then(|blocked| blocked.answer.clone());
        if existing.is_some() && existing.as_ref().is_some_and(|b| b.submitted.is_some()) {
            bail!("Muse decision delivery uncertain");
        }
        if let Some(record) = &mut self.record {
            let mut next = record.clone();
            next.blocked = Some(super::chat_record::BlockedRequest {
                identity: scoped.clone(),
                epoch: self.epoch,
                approval,
                request_id: request_id.clone(),
                turn_id: turn_id.clone(),
                request_sha256: first.identity.clone(),
                question: first.question.clone(),
                choices: first.choices.clone(),
                answer: stored_answer.clone(),
                submitted: None,
                unavailable: false,
            });
            next.save()?;
            *record = next;
        }
        self.sync_snapshot();
        if let Some(id) = event_id {
            let host = self.host.as_mut().context("Missing Muse host")?;
            host.wire.respond(id, json!({})).await?;
        }
        let answers: Value = if let Some(stored) = stored_answer {
            stored
        } else {
            let mut collected = Vec::new();
            let auto_allowed = !approval
                && existing.is_none()
                && self.question_auto_answer.auto_answers_recommended();
            for position in 0..count {
                let mut pending = question_at(&full, approval, position)?;
                if auto_allowed
                    && let Some(selection) =
                        super::dialog::muse_auto_selection(&pending, &full["questions"][position])
                {
                    let token = crate::acp::tag_question_request(&mut pending.question.question);
                    let answer = selection.to_live_answer(Some(&token));
                    pending.validate(&answer.answer)?;
                    let (event, text) =
                        crate::user_questions::auto_answer_exchange(&pending.question, &answer);
                    self.sink.import(vec![event]).await?;
                    self.sink.auto_answered(&text)?;
                    collected.push(answer.answer);
                    continue;
                }
                crate::acp::tag_question_request(&mut pending.question.question);
                let presented = {
                    let host = self.host.as_ref();
                    let sink = &mut self.sink;
                    tokio::select! {
                        answer = sink.present_question(pending.question.clone(), &scoped) => Some(answer),
                        _ = wait_host_failure(host) => None,
                    }
                };
                let answer = match presented {
                    Some(Ok(answer)) => answer,
                    Some(Err(error)) => {
                        self.mark_blocked_unavailable(&scoped)?;
                        return Err(error);
                    }
                    None => {
                        self.mark_blocked_unavailable(&scoped)?;
                        bail!("Muse host lost while waiting for a background answer");
                    }
                };
                pending.validate(&answer.answer)?;
                collected.push(answer.answer);
            }
            let value = if approval {
                collected
                    .into_iter()
                    .next()
                    .context("Missing Muse answer")?
            } else {
                Value::Array(collected)
            };
            if let Some(record) = &mut self.record {
                let mut next = record.clone();
                if let Some(blocked) = &mut next.blocked {
                    blocked.answer = Some(value.clone());
                }
                next.save()?;
                *record = next;
            }
            value
        };
        self.submit_background_answer(&full, approval, &answers)
            .await
    }

    async fn submit_background_answer(
        &mut self,
        presented: &Value,
        approval: bool,
        answers: &Value,
    ) -> Result<()> {
        let (request_id, turn_id, sha) = {
            let blocked = self
                .record
                .as_ref()
                .and_then(|record| record.blocked.as_ref())
                .context("Missing Muse blocked request")?;
            ensure!(
                blocked.submitted.is_none(),
                "Muse decision delivery uncertain"
            );
            (
                blocked.request_id.clone(),
                blocked.turn_id.clone(),
                blocked.request_sha256.clone(),
            )
        };
        // Re-verify the live request is still the presented one.
        let live = self
            .fetch_background_full(
                approval,
                &request_id,
                &turn_id,
                presented["sessionId"].as_str().unwrap_or_default(),
            )
            .await?;
        let count = if approval {
            1
        } else {
            live["questions"].as_array().map_or(1, Vec::len)
        };
        let live_first = question_at(&live, approval, 0)?;
        ensure!(
            live_first.identity == sha,
            "Muse request changed. Retry for a fresh decision."
        );
        let command = Uuid::now_v7();
        if let Some(record) = &mut self.record {
            let mut next = record.clone();
            if let Some(blocked) = &mut next.blocked {
                blocked.submitted = Some(command);
            }
            next.save()?;
            *record = next;
        }
        let id_key = if approval {
            "approvalId"
        } else {
            "userInputId"
        };
        let (method, submit) = if approval {
            let answer = answers;
            let pending = question_at(presented, true, 0)?;
            let choice = pending
                .choices
                .get(super::recovery::index(answer)?)
                .context("Missing Muse choice")?
                .clone();
            (
                "approval/decide",
                json!({
                    "requirementId": presented["currentRequirementId"],
                    "choiceId": choice,
                    "approvalId": request_id,
                    "sessionId": presented["sessionId"],
                    "commandId": command,
                }),
            )
        } else {
            let stored = answers
                .as_array()
                .cloned()
                .unwrap_or_else(|| vec![answers.clone()]);
            ensure!(stored.len() == count, "Muse answer count changed");
            let mut collected = Vec::new();
            for (position, answer) in stored.iter().enumerate() {
                collected.push(input_answer(&presented["questions"][position], answer)?);
            }
            (
                "userInput/answer",
                json!({
                    "answers": collected,
                    "userInputId": request_id,
                    "sessionId": presented["sessionId"],
                    "commandId": command,
                }),
            )
        };
        let ack = {
            let host = self.host.as_mut().context("Missing Muse host")?;
            let mut wire = Wire::Persistent(&mut host.wire);
            tokio::time::timeout(Duration::from_secs(10), wire.call(method, submit.clone())).await
        };
        let uncertain = |worker: &mut ChatWorker| -> Result<()> {
            if let Some(record) = &mut worker.record {
                let mut next = record.clone();
                if let Some(blocked) = &mut next.blocked {
                    blocked.unavailable = true;
                }
                if next.save().is_ok() {
                    *record = next;
                }
            }
            worker.tracker.set_waiting(true);
            worker.sync_snapshot();
            bail!("Muse decision delivery uncertain")
        };
        match ack {
            Ok(Ok(ack))
                if ack["status"] == "accepted"
                    && ack["commandId"] == json!(command)
                    && ack[id_key] == request_id =>
            {
                if let Some(record) = &mut self.record {
                    let mut next = record.clone();
                    next.blocked = None;
                    next.save()?;
                    *record = next;
                }
                self.tracker.set_waiting(false);
                self.update_activity();
                Ok(())
            }
            Ok(Ok(_)) | Ok(Err(_)) | Err(_) => uncertain(self),
        }
    }

    /// Explicit resolution after host loss: reconnect and answer a
    /// stored answer when Muse still exposes the same request.
    pub(crate) async fn resolve_blocked_reconnect(
        &mut self,
        req: &HarnessRequest,
        prompt: &str,
        chat: &mut Option<&mut dyn Chat>,
    ) -> Result<()> {
        Policy::resolve(req, true)?;
        let root = Self::root_of(req).to_owned();
        self.ensure_host(req, &root, prompt, chat, false).await?;
        // Attach-time settling may already have answered the stored
        // request through the durable path during relaunch.
        let Some(blocked) = self
            .record
            .as_ref()
            .and_then(|record| record.blocked.clone())
        else {
            return Ok(());
        };
        ensure!(
            blocked.submitted.is_none(),
            "Muse decision delivery uncertain. Cancel the interrupted turn or use /fresh."
        );
        let mut pointer = json!({
            "kind": if blocked.approval { "approval" } else { "userInput" },
            "sessionId": self.host.as_ref().and_then(|h| h.session_id()).unwrap_or_default(),
            "turnId": blocked.turn_id,
        });
        pointer[if blocked.approval {
            "approvalId"
        } else {
            "userInputId"
        }] = json!(blocked.request_id);
        let session_hint = self
            .host
            .as_ref()
            .and_then(|host| host.session_id().map(str::to_owned));
        self.handle_background_request(&pointer, blocked.approval, None, session_hint.as_deref())
            .await
    }

    /// Explicitly cancel the interrupted background turn.
    pub(crate) async fn resolve_blocked_cancel(&mut self) -> Result<()> {
        let blocked = self
            .record
            .as_ref()
            .and_then(|record| record.blocked.clone())
            .context("No unresolved Muse background request")?;
        let cancelled = if let Some(host) = &mut self.host
            && let Some(session) = host.session_id().map(str::to_owned)
        {
            let mut wire = Wire::Persistent(&mut host.wire);
            matches!(
                tokio::time::timeout(
                    Duration::from_secs(5),
                    wire.call(
                        "turn/interrupt",
                        json!({"sessionId": session, "turnId": blocked.turn_id, "commandId": Uuid::now_v7()}),
                    ),
                )
                .await,
                Ok(Ok(_))
            )
        } else {
            false
        };
        if !cancelled && !self.cancelled_turns.contains(&blocked.turn_id) {
            self.cancelled_turns.push(blocked.turn_id.clone());
        }
        if let Some(record) = &mut self.record {
            let mut next = record.clone();
            next.blocked = None;
            next.save()?;
            *record = next;
        }
        self.tracker.set_waiting(false);
        self.update_activity();
        Ok(())
    }

    async fn try_steer_now(
        &mut self,
        req: &HarnessRequest,
        prompt: &str,
        _chat: &mut Option<&mut dyn Chat>,
    ) -> Result<SteerNow> {
        // Observe immediately available provider requests before choosing
        // steer; a turn waiting for input cannot be steered.
        self.drain_wire_available().await;
        let Some(host) = &self.host else {
            return Ok(SteerNow::NotNow);
        };
        if host.attached.is_none()
            || host.failed()
            || self.tracker.waiting_for_input()
            || self
                .record
                .as_ref()
                .is_some_and(|record| record.blocked.is_some() || record.unconfirmed().is_some())
        {
            return Ok(SteerNow::NotNow);
        }
        let Some(turn) = self.tracker.auto_turn().map(str::to_owned) else {
            return Ok(SteerNow::NotNow);
        };
        let root = Self::root_of(req).to_owned();
        let Ok(policy) = Policy::resolve(req, true) else {
            return Ok(SteerNow::NotNow);
        };
        if !host.spec.matches(&Self::spec_for(req, &root, &policy)) {
            return Ok(SteerNow::NotNow);
        }
        let command = Uuid::now_v7();
        self.steer_with(command, prompt, &turn).await
    }

    async fn steer_with(&mut self, command: Uuid, text: &str, turn: &str) -> Result<SteerNow> {
        let session = self
            .host
            .as_ref()
            .and_then(|host| host.session_id().map(str::to_owned))
            .context("Missing Muse session")?;
        let sha = crate::hashing::sha256_hex(text.as_bytes());
        if let Some(record) = &mut self.record {
            let mut next = record.clone();
            if let Some(entry) = next
                .prompts
                .iter_mut()
                .find(|entry| entry.command_id == command)
            {
                entry.delivery = PromptDelivery::Pending;
                entry.turn_id = Some(turn.to_owned());
            } else {
                next.prompts.push(ForgraPrompt {
                    command_id: command,
                    text: text.to_owned(),
                    text_sha256: sha,
                    delivery: PromptDelivery::Pending,
                    turn_id: Some(turn.to_owned()),
                });
            }
            next.save()?;
            *record = next;
        }
        let reply = {
            let host = self.host.as_mut().context("Missing Muse host")?;
            let mut wire = Wire::Persistent(&mut host.wire);
            tokio::time::timeout(
                Duration::from_secs(10),
                wire.call_raw(
                    "turn/steer",
                    json!({
                        "commandId": command,
                        "sessionId": session,
                        "expectedTurnId": turn,
                        "input": [{"type": "text", "text": text}],
                    }),
                ),
            )
            .await
        };
        let delivery = match reply {
            Ok(Ok(msg)) => match super::transport::steer_delivery(&msg, command, turn) {
                crate::acp::Delivery::Accepted => PromptDelivery::Accepted,
                crate::acp::Delivery::Unconfirmed | crate::acp::Delivery::Pending => {
                    PromptDelivery::Unconfirmed
                }
                _ => PromptDelivery::NotSent,
            },
            _ => PromptDelivery::Unconfirmed,
        };
        if delivery == PromptDelivery::Accepted {
            self.sink
                .steered_note_identity(&command.to_string(), turn, text)?;
        }
        if let Some(record) = &mut self.record {
            let mut next = record.clone();
            if let Some(entry) = next
                .prompts
                .iter_mut()
                .find(|entry| entry.command_id == command)
            {
                entry.delivery = delivery;
            }
            next.save()?;
            *record = next;
        }
        self.sync_snapshot();
        match delivery {
            PromptDelivery::Accepted => {
                self.update_activity();
                Ok(SteerNow::Accepted {
                    turn: turn.to_owned(),
                })
            }
            PromptDelivery::NotSent => Ok(SteerNow::NotNow),
            _ => Ok(SteerNow::Uncertain),
        }
    }

    /// Explicit retry of an unconfirmed steered prompt, reusing its
    /// recorded command identity so history can prove acceptance.
    pub(crate) async fn retry_unconfirmed(&mut self) -> Result<UnconfirmedRetry> {
        let entry = self
            .record
            .as_ref()
            .and_then(|record| record.unconfirmed().cloned())
            .context("No unconfirmed Muse prompt")?;
        ensure!(!entry.text.is_empty(), "Muse prompt text unavailable");
        if let Some(turn) = self.tracker.auto_turn().map(str::to_owned)
            && !self.tracker.waiting_for_input()
            && self.host.as_ref().is_some_and(|host| !host.failed())
        {
            return match self
                .steer_with(entry.command_id, &entry.text, &turn)
                .await?
            {
                SteerNow::Accepted { turn } => Ok(UnconfirmedRetry::Steered { turn }),
                SteerNow::Uncertain => {
                    bail!("Muse prompt delivery is unconfirmed. Retry or discard it explicitly.")
                }
                SteerNow::NotNow => Ok(UnconfirmedRetry::AsNormal { prompt: entry.text }),
            };
        }
        if let Some(record) = &mut self.record
            && let Some(entry) = record
                .prompts
                .iter_mut()
                .find(|entry| entry.delivery == PromptDelivery::Unconfirmed)
        {
            entry.delivery = PromptDelivery::NotSent;
            record.save()?;
        }
        self.sync_snapshot();
        Ok(UnconfirmedRetry::AsNormal { prompt: entry.text })
    }

    pub(crate) fn unconfirmed_text_sha(&self) -> Option<String> {
        self.record
            .as_ref()
            .and_then(|record| record.unconfirmed())
            .map(|entry| entry.text_sha256.clone())
    }

    pub(crate) async fn discard_unconfirmed(&mut self) -> Result<()> {
        if let Some(record) = &mut self.record
            && let Some(entry) = record
                .prompts
                .iter_mut()
                .find(|entry| entry.delivery == PromptDelivery::Unconfirmed)
        {
            entry.delivery = PromptDelivery::NotSent;
            record.save()?;
        }
        self.sync_snapshot();
        Ok(())
    }

    /// Explicit Stop for an automatic turn. This is the sole
    /// exception to never interrupting automatic work.
    pub(crate) async fn stop_auto_turn(&mut self) -> Result<bool> {
        let Some(turn) = self.tracker.auto_turn().map(str::to_owned) else {
            return Ok(false);
        };
        let Some(host) = &mut self.host else {
            return Ok(false);
        };
        let session = host.session_id().unwrap_or_default().to_owned();
        let mut wire = Wire::Persistent(&mut host.wire);
        let ack = tokio::time::timeout(
            Duration::from_secs(5),
            wire.call(
                "turn/interrupt",
                json!({"sessionId": session, "turnId": turn, "commandId": Uuid::now_v7()}),
            ),
        )
        .await;
        let accepted = matches!(ack, Ok(Ok(_)));
        if accepted {
            if let Some(record) = &mut self.record
                && record
                    .blocked
                    .as_ref()
                    .is_some_and(|blocked| blocked.turn_id == turn)
            {
                let mut next = record.clone();
                next.blocked = None;
                next.save()?;
                *record = next;
            }
            self.tracker.set_waiting(false);
            self.update_activity();
        }
        Ok(accepted)
    }

    /// Confirmed host stop: cancels managed commands; the session
    /// resumes on the next explicit prompt. Queued prompts pause
    /// because no host relaunches until one is submitted.
    pub(crate) async fn stop_host(&mut self) -> Result<()> {
        // Stop host is only offered when detached commands remain; a host
        // already lost or waiting on an automatic turn keeps its pending
        // request for the explicit resolution path.
        self.shutdown_host(false).await;
        Ok(())
    }

    async fn interrupt_and_drain(&mut self) {
        let saved = self
            .host
            .as_ref()
            .and_then(|host| host.attached.as_ref())
            .and_then(|attached| attached.state.turn.clone());
        let session = self
            .host
            .as_ref()
            .and_then(|host| host.session_id().map(str::to_owned));
        if let (Some(host), Some(session), Some(turn)) = (&mut self.host, &session, &saved) {
            let mut wire = Wire::Persistent(&mut host.wire);
            let _ = tokio::time::timeout(
                Duration::from_secs(2),
                wire.call(
                    "turn/interrupt",
                    json!({"sessionId": session, "turnId": turn, "commandId": Uuid::now_v7()}),
                ),
            )
            .await;
        }
        for _ in 0..30 {
            let next = {
                let Some(host) = self.host.as_mut() else {
                    break;
                };
                let mut wire = Wire::Persistent(&mut host.wire);
                wire.next_event(Duration::from_millis(100)).await
            };
            match next {
                None => continue,
                Some(Err(_)) => break,
                Some(Ok(event)) => {
                    let done = event["method"] == "turn/completed"
                        && saved
                            .as_deref()
                            .is_some_and(|turn| event["params"]["turnId"] == turn);
                    self.tracker.observe_event(&event, saved.as_deref());
                    self.observe_attached_session_event(&event);
                    self.update_activity();
                    if done {
                        break;
                    }
                }
            }
        }
        self.turn_uncertain = true;
        let _ = self.reconcile_live().await;
    }

    async fn shutdown_host(&mut self, interrupt_auto: bool) -> String {
        if let Some(record) = &mut self.record
            && record.blocked.is_some()
        {
            let mut next = record.clone();
            if let Some(blocked) = &mut next.blocked {
                blocked.unavailable = true;
            }
            if next.save().is_ok() {
                *record = next;
            }
        }
        // Stop an active automatic turn where appropriate before closing
        // the host; a host that is already gone simply fails this call.
        if interrupt_auto
            && let Some(turn) = self.tracker.auto_turn().map(str::to_owned)
            && let Some(host) = self.host.as_mut()
            && let Some(session) = host.session_id().map(str::to_owned)
        {
            let mut wire = Wire::Persistent(&mut host.wire);
            let _ = tokio::time::timeout(
                Duration::from_secs(2),
                wire.call(
                    "turn/interrupt",
                    json!({"sessionId": session, "turnId": turn, "commandId": Uuid::now_v7()}),
                ),
            )
            .await;
        }
        let diagnostic = match self.host.take() {
            Some(host) => host.shutdown().await,
            None => String::new(),
        };
        self.tracker.reset();
        self.update_activity();
        diagnostic
    }

    async fn drop_failed_host(&mut self) -> String {
        self.shutdown_host(false).await
    }

    pub(crate) async fn shutdown(&mut self) {
        self.shutdown = true;
        let _ = self.shutdown_host(true).await;
        self.self_arc = None;
    }

    fn start_pump_if_needed(&mut self) {
        if self.pump_started {
            return;
        }
        self.pump_started = true;
        if let Some(worker) = self.self_arc.clone() {
            spawn_idle_pump(worker);
        }
    }

    /// One idle-pump step. Returns false when the worker is shut down.
    pub(crate) async fn pump_once(&mut self) -> bool {
        if self.shutdown {
            return false;
        }
        if self.host.is_none() {
            return true;
        }
        if self.host.as_mut().is_some_and(|host| host.failed()) {
            let _ = self.drop_failed_host().await;
            return true;
        }
        if self
            .record
            .as_ref()
            .is_some_and(|record| record.blocked.is_some())
        {
            // Explicit resolution owns this state now.
            return true;
        }
        let saved_turn = self
            .host
            .as_ref()
            .and_then(|host| host.attached.as_ref())
            .and_then(|attached| saved_turn_id(&attached.state));
        let next = {
            let host = self.host.as_mut().expect("host");
            let mut wire = Wire::Persistent(&mut host.wire);
            wire.next_event(Duration::from_millis(100)).await
        };
        match next {
            None => true,
            Some(Err(_)) => {
                let _ = self.drop_failed_host().await;
                true
            }
            Some(Ok(event)) => {
                let method = event["method"].as_str().unwrap_or_default().to_owned();
                self.tracker.observe_event(&event, saved_turn.as_deref());
                self.observe_attached_session_event(&event);
                if method == "approval/request" || method == "userInput/request" {
                    let params = event["params"].clone();
                    let approval = method == "approval/request";
                    let request = event.get("id").cloned();
                    let handled = self
                        .handle_background_request(&params, approval, request.as_ref(), None)
                        .await;
                    if let Err(error) = handled {
                        tracing::warn!("Muse background request handling stopped: {error:#}");
                        if self.host.as_mut().is_some_and(|host| host.failed()) {
                            let _ = self.drop_failed_host().await;
                        }
                    } else {
                        // The request stopped blocking progress.
                        let _ = self.reconcile_live().await;
                    }
                    self.update_activity();
                    return true;
                }
                let settled = method == "turn/completed"
                    || (method.starts_with("item/")
                        && !self.tracker.has_detached_commands()
                        && self.tracker.auto_turn().is_none());
                if settled {
                    let _ = self.reconcile_live().await;
                }
                self.update_activity();
                true
            }
        }
    }
}

async fn wait_host_failure(host: Option<&PersistentHost>) {
    loop {
        if host.is_none_or(PersistentHost::failed) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

/// Spawn the idle pump for a bound worker. The pump holds the
/// worker lock only per step, so turns and shutdown interleave.
pub(crate) fn spawn_idle_pump(worker: Weak<TokioMutex<ChatWorker>>) {
    // A chat turn runs on a short-lived runtime thread. The idle pump
    // belongs to the chat worker and must outlive that turn, while
    // holding only a weak handle between steps so dropping the worker
    // stops it.
    super::host::background_runtime().spawn(async move {
        loop {
            let Some(worker) = worker.upgrade() else {
                break;
            };
            let cont = {
                let mut guard = worker.lock().await;
                guard.pump_once().await
            };
            drop(worker);
            if !cont {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    });
}

/// Shut down one worker with bounded host timeouts.
pub(crate) async fn shutdown_worker(worker: &Arc<TokioMutex<ChatWorker>>) {
    let mut guard = worker.lock().await;
    guard.shutdown().await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::harness_adapters::{HarnessExecution, HarnessStreamEvent};
    use crate::workflows::types::{HarnessKind, PermissionPosture, StepArtifactFormat, StepMode};
    use camino::Utf8Path;
    use std::fs;
    use std::sync::atomic::{AtomicBool, Ordering};

    #[derive(Default)]
    struct Recorder {
        imports: std::sync::Mutex<Vec<Vec<String>>>,
        notes: std::sync::Mutex<Vec<String>>,
        questions: std::sync::Mutex<Vec<String>>,
        activity: std::sync::Mutex<Vec<bool>>,
        fail_question: AtomicBool,
    }

    impl Recorder {
        fn new() -> Self {
            Self::default()
        }
    }

    struct TestSink {
        transcript: Utf8PathBuf,
        recorder: Arc<Recorder>,
    }

    #[async_trait::async_trait]
    impl ChatSink for TestSink {
        fn has_identity(&self, key: &str) -> Result<bool> {
            let text = fs::read_to_string(&self.transcript).unwrap_or_default();
            Ok(text.contains(key))
        }
        async fn import(&mut self, events: Vec<TranscriptEvent>) -> Result<()> {
            let mut existing = fs::read_to_string(&self.transcript).unwrap_or_default();
            for event in &events {
                existing.push_str(&crate::artifacts::encode_transcript_event(event)?);
            }
            fs::write(&self.transcript, existing)?;
            self.recorder
                .imports
                .lock()
                .unwrap()
                .push(events.iter().map(|event| event.body().to_owned()).collect());
            Ok(())
        }
        async fn present_question(
            &mut self,
            question: HarnessUserQuestion,
            _identity: &str,
        ) -> Result<HarnessLiveAnswer> {
            self.recorder
                .questions
                .lock()
                .unwrap()
                .push(question.question.clone());
            ensure!(
                !self.recorder.fail_question.load(Ordering::SeqCst),
                "question interrupted"
            );
            let token = crate::acp::question_request_token(&question.question)
                .context("Missing Muse token")?
                .to_owned();
            Ok(HarnessLiveAnswer {
                selected_index: 0,
                selected_indices: vec![],
                notes: None,
                answer: json!({"index": 1, "acpRequest": token}),
            })
        }
        fn activity(&mut self, active: bool) {
            self.recorder.activity.lock().unwrap().push(active);
        }
        fn steered_note(&mut self, turn: &str, text: &str) -> Result<()> {
            self.recorder
                .notes
                .lock()
                .unwrap()
                .push(format!("{turn}:{text}"));
            Ok(())
        }
        fn conversation_text(&self) -> Result<String> {
            let text = fs::read_to_string(&self.transcript).unwrap_or_default();
            let mut bodies = Vec::new();
            for event in crate::artifacts::decode_transcript_events(&text)
                .unwrap_or_default()
                .into_iter()
                .flatten()
            {
                bodies.push(event.body().to_owned());
            }
            Ok(bodies.join("\n\n"))
        }
    }

    struct TestChat {
        transcript: Utf8PathBuf,
        last_reply: Option<String>,
        catch_ups: Vec<String>,
        confirm_stop: bool,
    }

    #[async_trait::async_trait]
    impl Chat for TestChat {
        fn stream(&mut self, event: HarnessStreamEvent) -> Result<()> {
            if let HarnessStreamEvent::SemanticTranscript { event, .. } = event
                && !event
                    .item_id()
                    .is_some_and(|id| id.starts_with(BACKGROUND_KEY_PREFIX))
            {
                self.last_reply = Some(event.body().to_owned());
            }
            Ok(())
        }
        fn approval(
            &mut self,
            _audit: crate::harness_adapters::approval::Resolution,
        ) -> Result<()> {
            Ok(())
        }
        fn saved_reply(&self) -> Result<Option<String>> {
            Ok(self.last_reply.clone())
        }
        fn has_catch_up(&self, key: &str) -> Result<bool> {
            let text = fs::read_to_string(&self.transcript).unwrap_or_default();
            Ok(text.contains(key))
        }
        async fn opened(&mut self, _id: &str) -> Result<()> {
            Ok(())
        }
        async fn sent(&mut self) -> Result<()> {
            Ok(())
        }
        async fn catch_up(
            &mut self,
            messages: Vec<super::super::run::CatchUpMessage>,
        ) -> Result<()> {
            let mut existing = fs::read_to_string(&self.transcript).unwrap_or_default();
            for message in &messages {
                self.catch_ups.push(message.key.clone());
                for event in &message.events {
                    existing.push_str(&crate::artifacts::encode_transcript_event(event)?);
                }
            }
            fs::write(&self.transcript, existing)?;
            Ok(())
        }
        async fn question(&mut self, question: HarnessUserQuestion) -> Result<HarnessLiveAnswer> {
            let token = crate::acp::question_request_token(&question.question)
                .unwrap_or_default()
                .to_owned();
            let index = if question.question.contains("Switching Muse posture") {
                if self.confirm_stop { 1 } else { 2 }
            } else {
                1
            };
            Ok(HarnessLiveAnswer {
                selected_index: index - 1,
                selected_indices: vec![],
                notes: None,
                answer: json!({"index": index, "acpRequest": token}),
            })
        }
        async fn delivery(&mut self, _id: Uuid, _status: crate::acp::Delivery) -> Result<()> {
            Ok(())
        }
        fn steer(
            &mut self,
        ) -> Option<&mut tokio::sync::mpsc::UnboundedReceiver<crate::acp::Steer>> {
            None
        }
    }

    use super::super::run::BACKGROUND_KEY_PREFIX;

    fn request(root: &Utf8Path) -> HarnessRequest {
        let script = root.join(".git/muse-fixture");
        fs::create_dir_all(&script).unwrap();
        let mut execution = HarnessExecution::default();
        execution.workspace.catalog_root = Some(root.to_owned());
        execution.workspace.workspace_writable_root = Some(root.to_owned());
        execution.workspace.muse_recovery = Some(crate::muse::Recovery {
            path: script.join("muse.json"),
            fresh: false,
        });
        HarnessRequest {
            harness: HarnessKind::Muse,
            harness_role: Some(crate::workflows::types::HarnessRole::WorkflowPlan),
            step_id: "chat".into(),
            skill: None,
            skill_source: None,
            prompt: String::new(),
            image_attachments: vec![],
            cwd: root.to_owned(),
            output_schema: Value::Null,
            output_format: StepArtifactFormat::Markdown,
            timeout: Duration::from_secs(20),
            mode: StepMode::ReadOnly,
            permission: PermissionPosture::ReadOnly,
            options: Default::default(),
            execution,
        }
    }

    async fn make_worker(root: &Utf8Path, recorder: Arc<Recorder>) -> Arc<TokioMutex<ChatWorker>> {
        let script = root.join(".git/muse-fixture");
        let worker = Arc::new(TokioMutex::new(ChatWorker::new(
            script.join("muse-chat.json"),
            Box::new(TestSink {
                transcript: root.join("transcript.md"),
                recorder,
            }),
        )));
        worker.lock().await.bind_arc(worker.clone());
        worker
    }

    fn test_chat(root: &Utf8Path) -> TestChat {
        TestChat {
            transcript: root.join("transcript.md"),
            last_reply: None,
            catch_ups: vec![],
            confirm_stop: true,
        }
    }

    async fn wait_until(mut check: impl FnMut() -> bool) -> Result<()> {
        for _ in 0..200 {
            if check() {
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        bail!("condition not met in time");
    }

    fn script_file(root: &Utf8Path, name: &str) {
        let script = root.join(".git/muse-fixture");
        fs::create_dir_all(&script).unwrap();
        fs::write(script.join(name), "").unwrap();
    }

    fn requests(root: &Utf8Path, method: &str) -> Vec<Value> {
        let text = fs::read_to_string(root.join(".git/muse-fixture/requests")).unwrap_or_default();
        text.lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .filter(|v| v["method"] == method)
            .collect()
    }

    #[tokio::test]
    async fn normal_prompt_waits_for_automatic_turn_without_interrupting() -> Result<()> {
        let (_dir, root) = crate::test_support::temp_git_repo();
        script_file(&root, "auto-after-turn");
        script_file(&root, "auto-pause");
        let recorder = Arc::new(Recorder::new());
        let worker = make_worker(&root, recorder.clone()).await;
        let req = request(&root);
        let mut chat = test_chat(&root);
        {
            let mut guard = worker.lock().await;
            let mut chat_opt: Option<&mut dyn Chat> = Some(&mut chat);
            guard
                .run_turn(&req, "one", false, &mut chat_opt, PromptIntent::Normal)
                .await?;
        }
        wait_until(|| snapshot_of_sync(&worker)).await?;
        let root2 = root.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(150)).await;
            let _ = fs::remove_file(root2.join(".git/muse-fixture/auto-pause"));
        });
        let outcome = {
            let mut guard = worker.lock().await;
            let mut chat_opt: Option<&mut dyn Chat> = Some(&mut chat);
            guard
                .run_turn(&req, "two", false, &mut chat_opt, PromptIntent::Normal)
                .await?
        };
        assert!(matches!(outcome, WorkerOutcome::Turn(outcome) if outcome.text.contains("two")));
        let state = root.join(".git/muse-fixture");
        let interrupted = fs::read_to_string(state.join("interrupted")).unwrap_or_default();
        assert!(
            !interrupted.lines().any(|line| line.trim() == "auto1"),
            "{interrupted}"
        );
        assert_eq!(requests(&root, "turn/start").len(), 2);
        assert_eq!(recorder.imports.lock().unwrap().len(), 1);
        shutdown_worker(&worker).await;
        Ok(())
    }

    #[test]
    fn idle_pump_survives_per_turn_runtime_drop_and_imports_background() -> Result<()> {
        let (_dir, root) = crate::test_support::temp_git_repo();
        script_file(&root, "auto-after-turn");
        script_file(&root, "auto-pause");
        let recorder = Arc::new(Recorder::new());
        let script = root.join(".git/muse-fixture");
        let worker = Arc::new(TokioMutex::new(ChatWorker::new(
            script.join("muse-chat.json"),
            Box::new(TestSink {
                transcript: root.join("transcript.md"),
                recorder: recorder.clone(),
            }),
        )));
        worker.blocking_lock().bind_arc(worker.clone());
        {
            let worker = worker.clone();
            let root = root.clone();
            std::thread::spawn(move || -> Result<()> {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()?;
                runtime.block_on(async move {
                    let req = request(&root);
                    let mut chat = test_chat(&root);
                    let mut chat_opt: Option<&mut dyn Chat> = Some(&mut chat);
                    let mut guard = worker.lock().await;
                    guard
                        .run_turn(&req, "one", false, &mut chat_opt, PromptIntent::Normal)
                        .await?;
                    Ok(())
                })
            })
            .join()
            .map_err(|_| anyhow::anyhow!("turn thread panicked"))??;
        }
        for _ in 0..200 {
            if snapshot_of_sync(&worker) {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(snapshot_of_sync(&worker));
        fs::remove_file(script.join("auto-pause"))?;
        let mut imported = false;
        for _ in 0..250 {
            if !recorder.imports.lock().unwrap().is_empty() {
                imported = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(
            imported,
            "background import did not arrive after turn runtime dropped"
        );
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        runtime.block_on(shutdown_worker(&worker));
        Ok(())
    }

    #[test]
    fn host_tasks_survive_per_turn_runtime_drop() -> Result<()> {
        let (_dir, root) = crate::test_support::temp_git_repo();
        let recorder = Arc::new(Recorder::new());
        let script = root.join(".git/muse-fixture");
        fs::create_dir_all(&script).unwrap();
        let worker = Arc::new(TokioMutex::new(ChatWorker::new(
            script.join("muse-chat.json"),
            Box::new(TestSink {
                transcript: root.join("transcript.md"),
                recorder: recorder.clone(),
            }),
        )));
        worker.blocking_lock().bind_arc(worker.clone());
        let run_in_own_thread = |prompt: &'static str| -> Result<WorkerOutcome> {
            let worker = worker.clone();
            let root = root.clone();
            std::thread::spawn(move || {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()?;
                runtime.block_on(async move {
                    let req = request(&root);
                    let mut chat = test_chat(&root);
                    let mut chat_opt: Option<&mut dyn Chat> = Some(&mut chat);
                    let mut guard = worker.lock().await;
                    guard
                        .run_turn(&req, prompt, false, &mut chat_opt, PromptIntent::Normal)
                        .await
                })
            })
            .join()
            .map_err(|_| anyhow::anyhow!("turn thread panicked"))?
        };
        let first = run_in_own_thread("one")?;
        assert!(matches!(first, WorkerOutcome::Turn(out) if out.text.contains("one")));
        let second = run_in_own_thread("two")?;
        assert!(matches!(second, WorkerOutcome::Turn(out) if out.text.contains("two")));
        let launches = fs::read_to_string(script.join("launches"))?;
        assert_eq!(launches.lines().count(), 1, "{launches}");
        let pids = fs::read_to_string(script.join("launch-pids"))?;
        assert_eq!(pids.lines().count(), 1, "{pids}");
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        runtime.block_on(shutdown_worker(&worker));
        Ok(())
    }

    #[tokio::test]
    async fn two_turns_reuse_one_host_and_one_launched_pid() -> Result<()> {
        let (_dir, root) = crate::test_support::temp_git_repo();
        let recorder = Arc::new(Recorder::new());
        let worker = make_worker(&root, recorder.clone()).await;
        let req = request(&root);
        let mut chat = test_chat(&root);
        let mut guard = worker.lock().await;
        let mut chat_opt: Option<&mut dyn Chat> = Some(&mut chat);
        let first = guard
            .run_turn(&req, "one", false, &mut chat_opt, PromptIntent::Normal)
            .await?;
        assert!(matches!(first, WorkerOutcome::Turn(outcome) if outcome.text.contains("one")));
        let second = guard
            .run_turn(&req, "two", false, &mut chat_opt, PromptIntent::Normal)
            .await?;
        assert!(matches!(second, WorkerOutcome::Turn(outcome) if outcome.text.contains("two")));
        drop(guard);
        let script = root.join(".git/muse-fixture");
        let launches = fs::read_to_string(script.join("launches"))?;
        assert_eq!(launches.lines().count(), 1, "{launches}");
        assert!(launches.trim().starts_with("serve --disable-sandbox"));
        assert_eq!(launches.matches("--disable-sandbox").count(), 1);
        let pids = fs::read_to_string(script.join("launch-pids"))?;
        assert_eq!(pids.lines().count(), 1);
        assert_eq!(requests(&root, "turn/start").len(), 2);
        shutdown_worker(&worker).await;
        Ok(())
    }

    #[tokio::test]
    async fn background_reply_imports_live_once_after_detached_finish() -> Result<()> {
        let (_dir, root) = crate::test_support::temp_git_repo();
        script_file(&root, "auto-after-turn");
        script_file(&root, "auto-pause");
        let recorder = Arc::new(Recorder::new());
        let worker = make_worker(&root, recorder.clone()).await;
        let req = request(&root);
        let mut chat = test_chat(&root);
        {
            let mut guard = worker.lock().await;
            let mut chat_opt: Option<&mut dyn Chat> = Some(&mut chat);
            guard
                .run_turn(&req, "one", false, &mut chat_opt, PromptIntent::Normal)
                .await?;
        }
        wait_until(|| snapshot_of_sync(&worker)).await?;
        fs::remove_file(root.join(".git/muse-fixture/auto-pause"))?;
        wait_until(|| !recorder.imports.lock().unwrap().is_empty()).await?;
        let imports = recorder.imports.lock().unwrap().clone();
        assert_eq!(imports.len(), 1);
        assert!(
            imports[0][0].contains("**Muse background update**"),
            "{imports:?}"
        );
        assert!(imports[0][0].contains("Background update text"));
        // Checkpoint advanced only after the durable import.
        wait_until(|| {
            let record = ChatRecord::load_or_seed(
                &root.join(".git/muse-fixture/muse-chat.json"),
                "chat",
                "",
            )
            .unwrap();
            record.checkpoint == "done-a4"
        })
        .await?;
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(recorder.imports.lock().unwrap().len(), 1);
        let launches = fs::read_to_string(root.join(".git/muse-fixture/launches"))?;
        assert_eq!(launches.lines().count(), 1);
        shutdown_worker(&worker).await;
        Ok(())
    }

    #[tokio::test]
    async fn steer_accepted_records_note_then_background_import() -> Result<()> {
        let (_dir, root) = crate::test_support::temp_git_repo();
        script_file(&root, "auto-after-turn");
        script_file(&root, "auto-pause");
        let recorder = Arc::new(Recorder::new());
        let worker = make_worker(&root, recorder.clone()).await;
        let req = request(&root);
        let mut chat = test_chat(&root);
        {
            let mut guard = worker.lock().await;
            let mut chat_opt: Option<&mut dyn Chat> = Some(&mut chat);
            guard
                .run_turn(&req, "one", false, &mut chat_opt, PromptIntent::Normal)
                .await?;
        }
        wait_until(|| snapshot_of_sync(&worker)).await?;
        {
            let mut guard = worker.lock().await;
            let mut chat_opt: Option<&mut dyn Chat> = Some(&mut chat);
            let outcome = guard
                .run_turn(
                    &req,
                    "please check gpu",
                    false,
                    &mut chat_opt,
                    PromptIntent::SteerAttempt,
                )
                .await?;
            assert!(matches!(outcome, WorkerOutcome::Steered { .. }));
        }
        assert_eq!(
            recorder.notes.lock().unwrap().as_slice(),
            ["auto1:please check gpu"]
        );
        assert_eq!(requests(&root, "turn/steer").len(), 1);
        fs::remove_file(root.join(".git/muse-fixture/auto-pause"))?;
        wait_until(|| !recorder.imports.lock().unwrap().is_empty()).await?;
        assert!(recorder.imports.lock().unwrap()[0][0].contains("Background update text"));
        shutdown_worker(&worker).await;
        Ok(())
    }

    #[tokio::test]
    async fn rejected_steer_falls_back_to_normal_turn_in_order() -> Result<()> {
        let (_dir, root) = crate::test_support::temp_git_repo();
        script_file(&root, "auto-after-turn");
        script_file(&root, "auto-pause");
        script_file(&root, "steer-reject");
        let recorder = Arc::new(Recorder::new());
        let worker = make_worker(&root, recorder.clone()).await;
        let mut req = request(&root);
        req.timeout = Duration::from_secs(120);
        let mut chat = test_chat(&root);
        {
            let mut guard = worker.lock().await;
            let mut chat_opt: Option<&mut dyn Chat> = Some(&mut chat);
            guard
                .run_turn(&req, "one", false, &mut chat_opt, PromptIntent::Normal)
                .await?;
        }
        wait_until(|| snapshot_of_sync(&worker)).await?;
        let root2 = root.clone();
        // Release the automatic turn only after the fake host has
        // recorded the rejected steer, so ordering never depends on
        // wall-clock timing under parallel test load.
        tokio::spawn(async move {
            let state = root2.join(".git/muse-fixture");
            for _ in 0..2000 {
                let text = fs::read_to_string(state.join("requests")).unwrap_or_default();
                if text.contains("\"method\":\"turn/steer\"") {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            let _ = fs::remove_file(state.join("auto-pause"));
        });
        let outcome = {
            let mut guard = worker.lock().await;
            let mut chat_opt: Option<&mut dyn Chat> = Some(&mut chat);
            guard
                .run_turn(
                    &req,
                    "fallback prompt",
                    false,
                    &mut chat_opt,
                    PromptIntent::SteerAttempt,
                )
                .await?
        };
        assert!(matches!(outcome, WorkerOutcome::Turn(_)));
        assert!(recorder.notes.lock().unwrap().is_empty());
        assert_eq!(requests(&root, "turn/steer").len(), 1);
        assert_eq!(requests(&root, "turn/start").len(), 2);
        shutdown_worker(&worker).await;
        Ok(())
    }

    #[tokio::test]
    async fn uncertain_steer_blocks_until_discarded() -> Result<()> {
        let (_dir, root) = crate::test_support::temp_git_repo();
        script_file(&root, "auto-after-turn");
        script_file(&root, "auto-pause");
        script_file(&root, "steer-mismatch");
        let recorder = Arc::new(Recorder::new());
        let worker = make_worker(&root, recorder.clone()).await;
        let req = request(&root);
        let mut chat = test_chat(&root);
        {
            let mut guard = worker.lock().await;
            let mut chat_opt: Option<&mut dyn Chat> = Some(&mut chat);
            guard
                .run_turn(&req, "one", false, &mut chat_opt, PromptIntent::Normal)
                .await?;
        }
        wait_until(|| snapshot_of_sync(&worker)).await?;
        {
            let mut guard = worker.lock().await;
            let mut chat_opt: Option<&mut dyn Chat> = Some(&mut chat);
            let error = guard
                .run_turn(
                    &req,
                    "maybe delivered",
                    false,
                    &mut chat_opt,
                    PromptIntent::SteerAttempt,
                )
                .await
                .unwrap_err();
            assert!(error.to_string().contains("unconfirmed"), "{error:#}");
            // Later prompts cannot overtake the unconfirmed one.
            let blocked = guard
                .run_turn(&req, "later", false, &mut chat_opt, PromptIntent::Normal)
                .await
                .unwrap_err();
            assert!(blocked.to_string().contains("unconfirmed"), "{blocked:#}");
            guard.discard_unconfirmed().await?;
        }
        assert_eq!(requests(&root, "turn/start").len(), 1);
        fs::remove_file(root.join(".git/muse-fixture/auto-pause"))?;
        wait_until(|| !recorder.imports.lock().unwrap().is_empty()).await?;
        shutdown_worker(&worker).await;
        Ok(())
    }

    #[tokio::test]
    async fn explicit_stop_interrupts_automatic_turn() -> Result<()> {
        let (_dir, root) = crate::test_support::temp_git_repo();
        script_file(&root, "auto-after-turn");
        script_file(&root, "auto-pause");
        let recorder = Arc::new(Recorder::new());
        let worker = make_worker(&root, recorder.clone()).await;
        let req = request(&root);
        let mut chat = test_chat(&root);
        {
            let mut guard = worker.lock().await;
            let mut chat_opt: Option<&mut dyn Chat> = Some(&mut chat);
            guard
                .run_turn(&req, "one", false, &mut chat_opt, PromptIntent::Normal)
                .await?;
        }
        wait_until(|| snapshot_of_sync(&worker)).await?;
        {
            let mut guard = worker.lock().await;
            assert!(guard.stop_auto_turn().await?);
        }
        let interrupted = fs::read_to_string(root.join(".git/muse-fixture/interrupted"))?;
        assert!(interrupted.lines().any(|line| line.trim() == "auto1"));
        wait_until(|| {
            worker
                .try_lock()
                .map(|guard| {
                    guard
                        .snapshot()
                        .lock()
                        .map(|snap| !snap.background_active)
                        .unwrap_or(false)
                })
                .unwrap_or(false)
        })
        .await?;
        shutdown_worker(&worker).await;
        Ok(())
    }

    #[tokio::test]
    async fn posture_change_replaces_host_and_declined_active_switch_keeps_it() -> Result<()> {
        let (_dir, root) = crate::test_support::temp_git_repo();
        script_file(&root, "auto-after-turn");
        script_file(&root, "auto-pause");
        let recorder = Arc::new(Recorder::new());
        let worker = make_worker(&root, recorder.clone()).await;
        let req = request(&root);
        let mut chat = test_chat(&root);
        {
            let mut guard = worker.lock().await;
            let mut chat_opt: Option<&mut dyn Chat> = Some(&mut chat);
            guard
                .run_turn(&req, "one", false, &mut chat_opt, PromptIntent::Normal)
                .await?;
        }
        wait_until(|| snapshot_of_sync(&worker)).await?;
        // Declined confirmation leaves the host and prompt untouched.
        chat.confirm_stop = false;
        let mut moved = request(&root);
        moved.harness_role = Some(crate::workflows::types::HarnessRole::WorkflowImplement);
        moved.mode = StepMode::Mutating;
        moved.permission = PermissionPosture::WorkspaceWrite;
        {
            let mut guard = worker.lock().await;
            let mut chat_opt: Option<&mut dyn Chat> = Some(&mut chat);
            let error = guard
                .run_turn(&moved, "two", false, &mut chat_opt, PromptIntent::Normal)
                .await
                .unwrap_err();
            assert!(error.to_string().contains("cancelled"), "{error:#}");
        }
        let script = root.join(".git/muse-fixture");
        assert_eq!(
            fs::read_to_string(script.join("launches"))?.lines().count(),
            1
        );
        assert_eq!(requests(&root, "turn/start").len(), 1);
        // Confirmed switch stops the old host first, then relaunches.
        chat.confirm_stop = true;
        fs::remove_file(script.join("auto-pause"))?;
        wait_until(|| !recorder.imports.lock().unwrap().is_empty()).await?;
        {
            let mut guard = worker.lock().await;
            let mut chat_opt: Option<&mut dyn Chat> = Some(&mut chat);
            guard
                .run_turn(&moved, "two", false, &mut chat_opt, PromptIntent::Normal)
                .await?;
        }
        assert_eq!(
            fs::read_to_string(script.join("launches"))?.lines().count(),
            2
        );
        let pid_text = fs::read_to_string(script.join("launch-pids"))?;
        let pids: Vec<&str> = pid_text.lines().collect();
        assert_eq!(pids.len(), 2);
        assert_ne!(pids[0], pids[1]);
        shutdown_worker(&worker).await;
        Ok(())
    }

    #[tokio::test]
    async fn host_loss_marks_question_unavailable_and_reconnect_answers_once() -> Result<()> {
        let (_dir, root) = crate::test_support::temp_git_repo();
        script_file(&root, "auto-after-turn");
        script_file(&root, "auto-pause");
        script_file(&root, "auto-request");
        let recorder = Arc::new(Recorder::new());
        recorder.fail_question.store(true, Ordering::SeqCst);
        let worker = make_worker(&root, recorder.clone()).await;
        let req = request(&root);
        let mut chat = test_chat(&root);
        {
            let mut guard = worker.lock().await;
            let mut chat_opt: Option<&mut dyn Chat> = Some(&mut chat);
            guard
                .run_turn(&req, "one", false, &mut chat_opt, PromptIntent::Normal)
                .await?;
        }
        wait_until(|| {
            worker
                .try_lock()
                .map(|guard| {
                    guard
                        .snapshot()
                        .lock()
                        .map(|snap| snap.blocked)
                        .unwrap_or(false)
                })
                .unwrap_or(false)
        })
        .await?;
        {
            let mut guard = worker.lock().await;
            guard.stop_host().await?;
            let snap = guard.snapshot().lock().unwrap().clone();
            assert!(snap.blocked && snap.blocked_unavailable, "{snap:?}");
        }
        recorder.fail_question.store(false, Ordering::SeqCst);
        {
            let mut guard = worker.lock().await;
            let mut chat_opt: Option<&mut dyn Chat> = Some(&mut chat);
            guard
                .resolve_blocked_reconnect(&req, "later", &mut chat_opt)
                .await?;
        }
        let script = root.join(".git/muse-fixture");
        let answers = fs::read_to_string(script.join("auto-answers"))?;
        assert_eq!(answers.lines().count(), 1, "{answers}");
        assert_eq!(
            fs::read_to_string(script.join("launches"))?.lines().count(),
            2
        );
        shutdown_worker(&worker).await;
        Ok(())
    }

    #[tokio::test]
    async fn reload_dedupes_import_behind_checkpoint() -> Result<()> {
        let (_dir, root) = crate::test_support::temp_git_repo();
        script_file(&root, "auto-after-turn");
        script_file(&root, "auto-pause");
        let recorder = Arc::new(Recorder::new());
        let worker = make_worker(&root, recorder.clone()).await;
        let req = request(&root);
        let mut chat = test_chat(&root);
        {
            let mut guard = worker.lock().await;
            let mut chat_opt: Option<&mut dyn Chat> = Some(&mut chat);
            guard
                .run_turn(&req, "one", false, &mut chat_opt, PromptIntent::Normal)
                .await?;
        }
        wait_until(|| snapshot_of_sync(&worker)).await?;
        fs::remove_file(root.join(".git/muse-fixture/auto-pause"))?;
        wait_until(|| !recorder.imports.lock().unwrap().is_empty()).await?;
        shutdown_worker(&worker).await;
        // Simulate a crash after the transcript write but before the
        // checkpoint save: rewind the checkpoint behind the import.
        let record_path = root.join(".git/muse-fixture/muse-chat.json");
        let mut record = ChatRecord::load_or_seed(&record_path, "chat", "")?;
        record.checkpoint = "done".into();
        record.save()?;
        let recorder2 = Arc::new(Recorder::new());
        let worker2 = make_worker(&root, recorder2.clone()).await;
        let mut chat2 = test_chat(&root);
        {
            let mut guard = worker2.lock().await;
            let mut chat_opt: Option<&mut dyn Chat> = Some(&mut chat2);
            guard
                .run_turn(&req, "again", false, &mut chat_opt, PromptIntent::Normal)
                .await?;
        }
        assert!(chat2.catch_ups.is_empty(), "{:?}", chat2.catch_ups);
        assert!(recorder2.imports.lock().unwrap().is_empty());
        let record = ChatRecord::load_or_seed(&record_path, "chat", "")?;
        assert_eq!(record.checkpoint, "done-a4");
        shutdown_worker(&worker2).await;
        Ok(())
    }

    fn snapshot_of_sync(worker: &Arc<TokioMutex<ChatWorker>>) -> bool {
        // Poll through the std snapshot without holding the async lock:
        // the pump publishes activity there on every step.
        let arc = worker.try_lock().map(|guard| guard.snapshot());
        match arc {
            Ok(arc) => arc
                .lock()
                .map(|snap| snap.auto_turn.as_deref() == Some("auto1"))
                .unwrap_or(false),
            Err(_) => false,
        }
    }

    #[tokio::test]
    async fn resume_with_cancelled_turns_initializes_before_turn_and_session_rpcs() -> Result<()> {
        let (_dir, root) = crate::test_support::temp_git_repo();
        script_file(&root, "auto-after-turn");
        script_file(&root, "auto-pause");
        let recorder = Arc::new(Recorder::new());
        let worker = make_worker(&root, recorder.clone()).await;
        let req = request(&root);
        let mut chat = test_chat(&root);
        {
            let mut guard = worker.lock().await;
            let mut chat_opt: Option<&mut dyn Chat> = Some(&mut chat);
            guard
                .run_turn(&req, "one", false, &mut chat_opt, PromptIntent::Normal)
                .await?;
        }
        wait_until(|| snapshot_of_sync(&worker)).await?;
        shutdown_worker(&worker).await;

        let script = root.join(".git/muse-fixture");
        let _ = fs::remove_file(script.join("requests"));
        let _ = fs::remove_file(script.join("auto-pause"));

        let recorder2 = Arc::new(Recorder::new());
        let worker2 = make_worker(&root, recorder2).await;
        let mut chat2 = test_chat(&root);
        {
            let mut guard = worker2.lock().await;
            guard.cancelled_turns.push("stale-turn".to_owned());
            let mut chat_opt: Option<&mut dyn Chat> = Some(&mut chat2);
            guard
                .run_turn(&req, "two", false, &mut chat_opt, PromptIntent::Normal)
                .await?;
        }
        let logged = fs::read_to_string(script.join("requests"))?;
        let methods: Vec<String> = logged
            .lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .filter_map(|value| value["method"].as_str().map(str::to_owned))
            .collect();
        let init_pos = methods
            .iter()
            .position(|m| m == "initialize")
            .expect("initialize sent");
        let initialized_pos = methods
            .iter()
            .position(|m| m == "initialized")
            .expect("initialized sent");
        let interrupt_pos = methods
            .iter()
            .position(|m| m == "turn/interrupt")
            .expect("turn/interrupt sent");
        let read_pos = methods
            .iter()
            .position(|m| m == "session/read")
            .expect("session/read sent");
        assert!(init_pos < initialized_pos, "{methods:?}");
        assert!(initialized_pos < interrupt_pos, "{methods:?}");
        assert!(initialized_pos < read_pos, "{methods:?}");
        shutdown_worker(&worker2).await;
        Ok(())
    }

    #[tokio::test]
    async fn session_read_pending_request_without_turn_id_recovers_turn_id_from_full_fetch()
    -> Result<()> {
        let (_dir, root) = crate::test_support::temp_git_repo();
        script_file(&root, "auto-after-turn");
        script_file(&root, "auto-pause");
        script_file(&root, "auto-request");
        script_file(&root, "omit-pending-turn-id");
        let recorder = Arc::new(Recorder::new());
        let worker = make_worker(&root, recorder.clone()).await;
        let req = request(&root);
        let mut chat = test_chat(&root);
        {
            let mut guard = worker.lock().await;
            let mut chat_opt: Option<&mut dyn Chat> = Some(&mut chat);
            guard
                .run_turn(&req, "one", false, &mut chat_opt, PromptIntent::Normal)
                .await?;
        }
        wait_until(|| !recorder.questions.lock().unwrap().is_empty()).await?;
        let record_path = root.join(".git/muse-fixture/muse-chat.json");
        let record = ChatRecord::load_or_seed(&record_path, "chat", "")?;
        record.validate(&record_path)?;
        let script = root.join(".git/muse-fixture");
        wait_until(|| script.join("auto-answers").exists()).await?;
        shutdown_worker(&worker).await;
        Ok(())
    }

    fn configured_request(root: &Utf8Path, model: &str, effort: Option<&str>) -> HarnessRequest {
        let mut req = request(root);
        req.options.model = Some(model.to_owned());
        req.options.effort = effort.map(str::to_owned);
        req
    }

    #[tokio::test]
    async fn explicit_model_and_effort_survive_turn_reuse_and_strict_wire() -> Result<()> {
        let (_dir, root) = crate::test_support::temp_git_repo();
        let recorder = Arc::new(Recorder::new());
        let worker = make_worker(&root, recorder).await;
        let req = configured_request(&root, "muse-ember-1.1", Some("max"));
        let mut chat = test_chat(&root);
        let mut guard = worker.lock().await;
        let mut chat_opt: Option<&mut dyn Chat> = Some(&mut chat);
        let first = guard
            .run_turn(&req, "one", false, &mut chat_opt, PromptIntent::Normal)
            .await?;
        assert!(
            matches!(first, WorkerOutcome::Turn(out) if out.text.contains("one") && out.actual.effort.as_deref() == Some("max"))
        );
        let second = guard
            .run_turn(&req, "two", false, &mut chat_opt, PromptIntent::Normal)
            .await?;
        assert!(
            matches!(second, WorkerOutcome::Turn(out) if out.text.contains("two") && out.actual.effort.as_deref() == Some("max"))
        );
        drop(guard);
        assert_eq!(requests(&root, "turn/start").len(), 2);
        assert_eq!(requests(&root, "model/list").len(), 1);
        assert_eq!(requests(&root, "session/setModel").len(), 1);
        assert_eq!(requests(&root, "session/setReasoningEffort").len(), 1);
        let reads = requests(&root, "session/read");
        assert!(
            reads
                .iter()
                .any(|read| read["params"]["excludeItems"] == false),
            "{reads:?}"
        );
        shutdown_worker(&worker).await;
        Ok(())
    }

    #[tokio::test]
    async fn model_switch_keeps_effort_without_redundant_effort_rpc() -> Result<()> {
        let (_dir, root) = crate::test_support::temp_git_repo();
        let recorder = Arc::new(Recorder::new());
        let worker = make_worker(&root, recorder).await;
        let first_req = configured_request(&root, "muse-ember-1.1", Some("max"));
        let mut second_req = first_req.clone();
        second_req.options.model = Some("muse-spark-1.3".into());
        let mut chat = test_chat(&root);
        let mut guard = worker.lock().await;
        let mut chat_opt: Option<&mut dyn Chat> = Some(&mut chat);
        let first = guard
            .run_turn(
                &first_req,
                "one",
                false,
                &mut chat_opt,
                PromptIntent::Normal,
            )
            .await?;
        assert!(
            matches!(first, WorkerOutcome::Turn(out) if out.actual.effort.as_deref() == Some("max"))
        );
        let second = guard
            .run_turn(
                &second_req,
                "two",
                false,
                &mut chat_opt,
                PromptIntent::Normal,
            )
            .await?;
        assert!(
            matches!(second, WorkerOutcome::Turn(out) if out.text.contains("two") && out.actual.effort.as_deref() == Some("max"))
        );
        let model = guard
            .host
            .as_ref()
            .and_then(|host| host.attached.as_ref())
            .map(|attached| attached.session["modelId"].clone());
        assert_eq!(model, Some(json!("muse-spark-1.3")));
        drop(guard);
        assert_eq!(requests(&root, "model/list").len(), 2);
        assert_eq!(requests(&root, "session/setModel").len(), 2);
        assert_eq!(requests(&root, "session/setReasoningEffort").len(), 1);
        shutdown_worker(&worker).await;
        Ok(())
    }

    #[tokio::test]
    async fn effort_changes_and_clear_are_confirmed_and_reported() -> Result<()> {
        let (_dir, root) = crate::test_support::temp_git_repo();
        let recorder = Arc::new(Recorder::new());
        let worker = make_worker(&root, recorder).await;
        let max_req = configured_request(&root, "muse-ember-1.1", Some("max"));
        let mut high_req = max_req.clone();
        high_req.options.effort = Some("high".into());
        let mut clear_req = max_req.clone();
        clear_req.options.effort = None;
        let mut chat = test_chat(&root);
        let mut guard = worker.lock().await;
        let mut chat_opt: Option<&mut dyn Chat> = Some(&mut chat);
        let first = guard
            .run_turn(&max_req, "one", false, &mut chat_opt, PromptIntent::Normal)
            .await?;
        assert!(
            matches!(first, WorkerOutcome::Turn(out) if out.actual.effort.as_deref() == Some("max"))
        );
        let second = guard
            .run_turn(&high_req, "two", false, &mut chat_opt, PromptIntent::Normal)
            .await?;
        assert!(
            matches!(second, WorkerOutcome::Turn(out) if out.actual.effort.as_deref() == Some("high"))
        );
        let third = guard
            .run_turn(
                &clear_req,
                "three",
                false,
                &mut chat_opt,
                PromptIntent::Normal,
            )
            .await?;
        assert!(matches!(third, WorkerOutcome::Turn(out) if out.actual.effort.is_none()));
        drop(guard);
        let efforts = requests(&root, "session/setReasoningEffort");
        assert_eq!(efforts.len(), 3);
        assert_eq!(efforts[0]["params"]["reasoningEffort"], "max");
        assert_eq!(efforts[1]["params"]["reasoningEffort"], "high");
        assert!(efforts[2]["params"]["reasoningEffort"].is_null());
        shutdown_worker(&worker).await;
        Ok(())
    }

    #[tokio::test]
    async fn snapshot_resume_with_unchanged_effort_confirms_without_noop_rpc() -> Result<()> {
        let (_dir, root) = crate::test_support::temp_git_repo();
        let recorder = Arc::new(Recorder::new());
        let worker = make_worker(&root, recorder).await;
        let req = configured_request(&root, "muse-ember-1.1", Some("max"));
        let mut chat = test_chat(&root);
        {
            let mut guard = worker.lock().await;
            let mut chat_opt: Option<&mut dyn Chat> = Some(&mut chat);
            let first = guard
                .run_turn(&req, "one", false, &mut chat_opt, PromptIntent::Normal)
                .await?;
            assert!(
                matches!(first, WorkerOutcome::Turn(out) if out.actual.effort.as_deref() == Some("max"))
            );
            guard.stop_host().await?;
        }
        {
            let mut guard = worker.lock().await;
            let mut chat_opt: Option<&mut dyn Chat> = Some(&mut chat);
            let second = guard
                .run_turn(&req, "two", false, &mut chat_opt, PromptIntent::Normal)
                .await?;
            assert!(
                matches!(second, WorkerOutcome::Turn(out) if out.text.contains("two") && out.actual.effort.as_deref() == Some("max"))
            );
        }
        let script = root.join(".git/muse-fixture");
        assert_eq!(
            fs::read_to_string(script.join("launches"))?.lines().count(),
            2
        );
        assert_eq!(requests(&root, "session/resume").len(), 1);
        assert_eq!(requests(&root, "session/setReasoningEffort").len(), 1);
        shutdown_worker(&worker).await;
        Ok(())
    }

    #[tokio::test]
    async fn orphan_empty_chat_record_reseeds_on_retry() -> Result<()> {
        let (_dir, root) = crate::test_support::temp_git_repo();
        let req = request(&root);
        let script = root.join(".git/muse-fixture");
        let record_path = script.join("muse-chat.json");
        ChatRecord::seed(record_path.clone(), "old-session", "old-cursor").save()?;
        let recorder = Arc::new(Recorder::new());
        let worker = make_worker(&root, recorder).await;
        let mut chat = test_chat(&root);
        {
            let mut guard = worker.lock().await;
            let mut chat_opt: Option<&mut dyn Chat> = Some(&mut chat);
            let out = guard
                .run_turn(&req, "one", false, &mut chat_opt, PromptIntent::Normal)
                .await?;
            assert!(matches!(out, WorkerOutcome::Turn(out) if out.text.contains("one")));
        }
        let record = ChatRecord::load(&record_path)?;
        assert_eq!(record.session, "chat");
        assert!(record.prompts.is_empty());
        assert!(record.blocked.is_none());
        assert_eq!(record.checkpoint, "done");
        assert_eq!(requests(&root, "turn/start").len(), 1);
        shutdown_worker(&worker).await;
        Ok(())
    }

    #[tokio::test]
    async fn corrupt_or_nonempty_orphan_chat_records_block_without_overwrite() -> Result<()> {
        let (_dir, root) = crate::test_support::temp_git_repo();
        let req = request(&root);
        let script = root.join(".git/muse-fixture");
        let record_path = script.join("muse-chat.json");
        let corrupt = "{\"version\":9}";
        fs::write(&record_path, corrupt)?;
        let recorder = Arc::new(Recorder::new());
        let worker = make_worker(&root, recorder).await;
        let mut chat = test_chat(&root);
        {
            let mut guard = worker.lock().await;
            let mut chat_opt: Option<&mut dyn Chat> = Some(&mut chat);
            assert!(
                guard
                    .run_turn(&req, "one", false, &mut chat_opt, PromptIntent::Normal)
                    .await
                    .is_err()
            );
        }
        assert_eq!(fs::read_to_string(&record_path)?, corrupt);
        assert!(requests(&root, "turn/start").is_empty());
        shutdown_worker(&worker).await;

        let (_dir, root) = crate::test_support::temp_git_repo();
        let req = request(&root);
        let script = root.join(".git/muse-fixture");
        let record_path = script.join("muse-chat.json");
        let mut record = ChatRecord::seed(record_path.clone(), "old-session", "old-cursor");
        record.prompts.push(ForgraPrompt {
            command_id: Uuid::now_v7(),
            text: "prior".into(),
            text_sha256: crate::hashing::sha256_hex(b"prior"),
            delivery: PromptDelivery::Accepted,
            turn_id: Some("t1".into()),
        });
        record.save()?;
        let saved = fs::read(&record_path)?;
        let recorder = Arc::new(Recorder::new());
        let worker = make_worker(&root, recorder).await;
        let mut chat = test_chat(&root);
        {
            let mut guard = worker.lock().await;
            let mut chat_opt: Option<&mut dyn Chat> = Some(&mut chat);
            let error = guard
                .run_turn(&req, "one", false, &mut chat_opt, PromptIntent::Normal)
                .await
                .unwrap_err();
            assert!(
                format!("{error:#}").contains("belongs to another session"),
                "{error:#}"
            );
            assert!(format!("{error:#}").contains("/fresh"), "{error:#}");
        }
        assert_eq!(fs::read(&record_path)?, saved);
        assert!(requests(&root, "turn/start").is_empty());
        shutdown_worker(&worker).await;

        let (_dir, root) = crate::test_support::temp_git_repo();
        let req = request(&root);
        let script = root.join(".git/muse-fixture");
        let record_path = script.join("muse-chat.json");
        let mut record = ChatRecord::seed(record_path.clone(), "old-session", "old-cursor");
        record.blocked = Some(crate::muse::chat_record::BlockedRequest {
            identity: ChatRecord::scoped_blocked_identity(1, "deadbeef"),
            epoch: 1,
            approval: true,
            request_id: "ap1".into(),
            turn_id: "bg1".into(),
            request_sha256: "deadbeef".into(),
            question: HarnessUserQuestion {
                kind: crate::harness_adapters::HarnessQuestionKind::MusePermission,
                question: "Muse permission?".into(),
                options: vec![crate::workflows::types::UserQuestionOption {
                    label: "approved — Run".into(),
                    description: "Once".into(),
                    recommended: false,
                }],
                explain: None,
                restored_indices: vec![],
            },
            choices: vec!["c1".into()],
            answer: None,
            submitted: None,
            unavailable: false,
        });
        record.save()?;
        let saved = fs::read(&record_path)?;
        let recorder = Arc::new(Recorder::new());
        let worker = make_worker(&root, recorder).await;
        let mut chat = test_chat(&root);
        {
            let mut guard = worker.lock().await;
            let mut chat_opt: Option<&mut dyn Chat> = Some(&mut chat);
            let error = guard
                .run_turn(&req, "one", false, &mut chat_opt, PromptIntent::Normal)
                .await
                .unwrap_err();
            assert!(
                format!("{error:#}").contains("background request is unresolved"),
                "{error:#}"
            );
            assert!(format!("{error:#}").contains("/fresh"), "{error:#}");
        }
        assert_eq!(fs::read(&record_path)?, saved);
        assert!(requests(&root, "turn/start").is_empty());
        shutdown_worker(&worker).await;
        Ok(())
    }

    #[tokio::test]
    async fn snapshot_resume_clearing_effort_drops_stale_snapshot_effort() -> Result<()> {
        let (_dir, root) = crate::test_support::temp_git_repo();
        let recorder = Arc::new(Recorder::new());
        let worker = make_worker(&root, recorder).await;
        let max_req = configured_request(&root, "muse-ember-1.1", Some("max"));
        let clear_req = configured_request(&root, "muse-ember-1.1", None);
        let mut chat = test_chat(&root);
        {
            let mut guard = worker.lock().await;
            let mut chat_opt: Option<&mut dyn Chat> = Some(&mut chat);
            let first = guard
                .run_turn(&max_req, "one", false, &mut chat_opt, PromptIntent::Normal)
                .await?;
            assert!(
                matches!(first, WorkerOutcome::Turn(out) if out.actual.effort.as_deref() == Some("max"))
            );
            guard.stop_host().await?;
        }
        {
            let mut guard = worker.lock().await;
            let mut chat_opt: Option<&mut dyn Chat> = Some(&mut chat);
            let second = guard
                .run_turn(
                    &clear_req,
                    "two",
                    false,
                    &mut chat_opt,
                    PromptIntent::Normal,
                )
                .await?;
            assert!(
                matches!(second, WorkerOutcome::Turn(out) if out.text.contains("two") && out.actual.effort.is_none())
            );
        }
        let efforts = requests(&root, "session/setReasoningEffort");
        assert_eq!(efforts.len(), 2);
        assert_eq!(efforts[0]["params"]["reasoningEffort"], "max");
        assert!(efforts[1]["params"]["reasoningEffort"].is_null());
        shutdown_worker(&worker).await;
        Ok(())
    }

    #[tokio::test]
    async fn reused_host_reapplies_model_after_partial_configure_failure() -> Result<()> {
        let (_dir, root) = crate::test_support::temp_git_repo();
        let recorder = Arc::new(Recorder::new());
        let worker = make_worker(&root, recorder).await;
        let ember_req = configured_request(&root, "muse-ember-1.1", Some("max"));
        let spark_high_req = configured_request(&root, "muse-spark-1.3", Some("high"));
        let mut chat = test_chat(&root);
        let script = root.join(".git/muse-fixture");
        {
            let mut guard = worker.lock().await;
            let mut chat_opt: Option<&mut dyn Chat> = Some(&mut chat);
            let first = guard
                .run_turn(
                    &ember_req,
                    "one",
                    false,
                    &mut chat_opt,
                    PromptIntent::Normal,
                )
                .await?;
            assert!(
                matches!(first, WorkerOutcome::Turn(out) if out.actual.effort.as_deref() == Some("max"))
            );

            // Model switch succeeds, then effort confirmation fails with no event.
            fs::write(
                script.join("session-setReasoningEffort"),
                r#"{"jsonrpc":"2.0","id":"$id","result":{"commandId":"$command","status":"accepted"}}"#,
            )?;
            let err = guard
                .run_turn(
                    &spark_high_req,
                    "two",
                    false,
                    &mut chat_opt,
                    PromptIntent::Normal,
                )
                .await
                .unwrap_err();
            assert!(
                format!("{err:#}").contains("Muse effort not confirmed"),
                "{err:#}"
            );
            fs::remove_file(script.join("session-setReasoningEffort"))?;

            // Returning to the original model/effort must still switch the live host back.
            let third = guard
                .run_turn(
                    &ember_req,
                    "three",
                    false,
                    &mut chat_opt,
                    PromptIntent::Normal,
                )
                .await?;
            assert!(
                matches!(third, WorkerOutcome::Turn(out) if out.text.contains("three") && out.actual.effort.as_deref() == Some("max"))
            );
            let model = guard
                .host
                .as_ref()
                .and_then(|host| host.attached.as_ref())
                .map(|attached| attached.session["modelId"].clone());
            assert_eq!(model, Some(json!("muse-ember-1.1")));
        }
        let models: Vec<_> = requests(&root, "session/setModel")
            .into_iter()
            .map(|r| r["params"]["model"]["modelId"].clone())
            .collect();
        assert_eq!(
            models,
            vec![
                json!("muse-ember-1.1"),
                json!("muse-spark-1.3"),
                json!("muse-ember-1.1")
            ]
        );
        shutdown_worker(&worker).await;
        Ok(())
    }
}
