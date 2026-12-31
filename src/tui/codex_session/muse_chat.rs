use super::*;
use crate::harness_adapters::{
    HarnessExecution, HarnessExecutionControl, HarnessExecutionWorkspace, HarnessRequest,
};
use crate::workflows::types::{PermissionPosture, StepArtifactFormat, StepMode};

pub(in crate::tui) const MUSE_STEERED_PROMPT_METHOD: &str = "muse/steeredPrompt";

struct Host<'a> {
    context: CodexSessionTurnContext<'a>,
    writer: CodexSessionLogWriter,
    transcript_path: Utf8PathBuf,
    steer: Option<mpsc::UnboundedReceiver<Steer>>,
    notice: Option<String>,
    id: String,
    claimed: Arc<AtomicBool>,
    prompt_marker_written: bool,
    defer_prompt: bool,
    active_tools: std::collections::HashSet<String>,
}
impl Host<'_> {
    fn send(&self, event: CodexSessionEvent) -> Result<()> {
        self.context
            .app_tx
            .send(codex_session_event_message(self.context.identity, event))
            .map_err(|_| anyhow!("Muse session closed"))
    }
}

pub(super) fn transcript_contains_item(path: &Utf8Path, key: &str) -> Result<bool> {
    if !path.try_exists()? {
        return Ok(false);
    }
    let file = std::fs::File::open(path)?;
    let len = file.metadata()?.len();
    let mut found = false;
    crate::artifacts::scan_transcript_headers(
        std::io::BufReader::new(file),
        path,
        0..len,
        |_, _, meta, _| {
            if meta.item_id.as_deref() == Some(key) {
                found = true;
            }
        },
    )?;
    Ok(found)
}

fn saved_reply_from_transcript(path: &Utf8Path) -> Result<Option<String>> {
    use crate::artifacts::TranscriptEventKind;
    use std::io::{Read, Seek, SeekFrom};

    if !path.try_exists()? {
        return Ok(None);
    }
    let file = std::fs::File::open(path)?;
    let len = file.metadata()?.len();
    let mut reply = None;
    crate::artifacts::scan_transcript_headers(
        std::io::BufReader::new(file),
        path,
        0..len,
        |_, body, meta, _| {
            let assistant = meta.kind == TranscriptEventKind::Agent
                || (meta.kind == TranscriptEventKind::ToolOutput
                    && meta.method.as_deref() == Some(crate::codex_semantic::ASSISTANT_MESSAGE)
                    && !meta
                        .item_id
                        .as_deref()
                        .is_some_and(|id| id.starts_with(crate::muse::BACKGROUND_KEY_PREFIX)));
            if assistant {
                reply = Some(body);
            }
        },
    )?;
    let Some(range) = reply else {
        return Ok(None);
    };
    let mut file = std::fs::File::open(path)?;
    file.seek(SeekFrom::Start(range.start))?;
    let mut bytes = vec![0; usize::try_from(range.end - range.start)?];
    file.read_exact(&mut bytes)?;
    Ok(Some(String::from_utf8(bytes)?))
}
#[async_trait::async_trait]
impl crate::muse::Chat for Host<'_> {
    fn stream(&mut self, event: crate::harness_adapters::HarnessStreamEvent) -> Result<()> {
        use crate::harness_adapters::HarnessStreamEvent::*;
        match event {
            Progress { update, .. } => self.send(CodexSessionEvent::Progress(update)),
            Usage {
                usage,
                request_usage,
                ..
            } => self.send(CodexSessionEvent::UsageUpdated {
                usage,
                request_usage,
                persisted: None,
            }),
            SemanticTranscript { event, .. } => {
                use crate::artifacts::TranscriptEventKind;
                match event.kind() {
                    TranscriptEventKind::ToolCall => {
                        if let Some(id) = event.item_id() {
                            self.active_tools.insert(id.to_owned());
                        }
                    }
                    TranscriptEventKind::ToolOutput => {
                        if let Some(id) = event.item_id() {
                            self.active_tools.remove(id);
                        }
                    }
                    TranscriptEventKind::Agent => {}
                }
                let _ = self.send(CodexSessionEvent::ActiveTools(self.active_tools.len()));
                self.writer.write_semantic_event(&event)?;
                self.writer.flush()?;
                push_persisted_event(
                    &self.writer.markdown,
                    self.context.output_buffer,
                    self.context.identity.turn_generation,
                    event,
                );
                Ok(())
            }
            _ => Ok(()),
        }
    }
    fn approval(&mut self, mut audit: crate::harness_adapters::approval::Resolution) -> Result<()> {
        if let Some(snapshot) = &self.context.options.permissions {
            let mut approval = snapshot.resolve();
            approval.effective = audit.effective;
            approval.provider_setting = audit.provider_setting;
            approval.provider_sandbox = audit.provider_sandbox;
            if let Some(reason) = audit.reason {
                approval.add_reason(&reason);
            }
            if approval.effective
                != crate::harness_adapters::EffectiveApproval::from_policy(approval.requested)
                || approval.reason.is_some()
            {
                let event = crate::artifacts::TranscriptEvent::tool_output(
                    Some("approval".into()),
                    Some("muse".into()),
                    approval.notice_for_provider(true, "Muse"),
                );
                self.stream(
                    crate::harness_adapters::HarnessStreamEvent::SemanticTranscript {
                        step_id: "chat".into(),
                        event,
                    },
                )?;
            }
            audit = approval;
        }
        self.send(CodexSessionEvent::Approval(audit))
    }
    fn saved_reply(&self) -> Result<Option<String>> {
        saved_reply_from_transcript(&self.transcript_path)
    }
    fn has_catch_up(&self, key: &str) -> Result<bool> {
        transcript_contains_item(&self.transcript_path, key)
    }
    async fn opened(&mut self, id: &str) -> Result<()> {
        self.id = id.into();
        if !self.defer_prompt {
            anyhow::ensure!(
                !self.claimed.swap(true, Ordering::AcqRel),
                "Muse submission cancelled"
            );
        }
        Ok(())
    }
    async fn catch_up(&mut self, messages: Vec<crate::muse::CatchUpMessage>) -> Result<()> {
        for message in messages {
            if transcript_contains_item(&self.transcript_path, &message.key)? {
                continue;
            }
            for event in &message.events {
                self.writer.write_semantic_event(event)?;
            }
            self.writer.flush()?;
            for event in message.events {
                push_persisted_event(
                    &self.writer.markdown,
                    self.context.output_buffer,
                    self.context.identity.turn_generation,
                    event,
                );
            }
        }
        Ok(())
    }
    async fn prompt_ready(&mut self) -> Result<()> {
        anyhow::ensure!(
            !self.context.cancellation_token.is_cancelled(),
            "Muse submission cancelled"
        );
        if !self.defer_prompt {
            return Ok(());
        }
        let marker =
            launch_prompt_marker(self.context.identity.turn_generation, self.context.options);
        let already = match &marker {
            Some(marker) => marker
                .item_id()
                .map(|key| transcript_contains_item(&self.transcript_path, key))
                .transpose()?
                .unwrap_or(false),
            None => false,
        };
        anyhow::ensure!(
            !self.context.cancellation_token.is_cancelled(),
            "Muse submission cancelled"
        );
        anyhow::ensure!(
            !self.claimed.swap(true, Ordering::AcqRel),
            "Muse submission cancelled"
        );
        if !self.prompt_marker_written {
            self.prompt_marker_written = true;
            if let Some(marker) = marker {
                if !already {
                    self.writer.write_semantic_event(&marker)?;
                    self.writer.flush()?;
                }
                push_persisted_event(
                    &self.writer.markdown,
                    self.context.output_buffer,
                    self.context.identity.turn_generation,
                    marker,
                );
            }
        }
        let _ = self.send(CodexSessionEvent::Progress(
            crate::agent_progress::Update::ProviderNotice(None),
        ));
        let (persisted, receipt) = tokio::sync::oneshot::channel();
        self.send(CodexSessionEvent::MusePromptReady { persisted })?;
        tokio::select! {
            biased;
            _ = self.context.cancellation_token.cancelled() => Err(anyhow!("Muse submission cancelled")),
            ack = receipt => {
                ack.map_err(|_| anyhow!("Muse prompt acknowledgement closed"))??;
                Ok(())
            }
        }
    }
    async fn sent(&mut self) -> Result<()> {
        self.send(CodexSessionEvent::PromptSent)?;
        if !self.defer_prompt && !self.prompt_marker_written {
            self.prompt_marker_written = true;
            if let Some(marker) =
                launch_prompt_marker(self.context.identity.turn_generation, self.context.options)
            {
                let already = marker
                    .item_id()
                    .map(|key| transcript_contains_item(&self.transcript_path, key))
                    .transpose()?
                    .unwrap_or(false);
                if !already {
                    self.writer.write_semantic_event(&marker)?;
                    self.writer.flush()?;
                }
            }
        }
        if self.context.ask.is_some() {
            persist_ask_opened(
                &self.context.app_tx,
                self.context.identity,
                self.id.clone(),
                self.notice.take(),
            )
            .await?;
        } else {
            self.send(CodexSessionEvent::MuseOpened(self.id.clone()))?;
        }
        Ok(())
    }
    async fn question(&mut self, q: HarnessUserQuestion) -> Result<HarnessLiveAnswer> {
        let (tx, mut rx) = mpsc::unbounded_channel();
        self.send(CodexSessionEvent::UserQuestion {
            restored_indices: q.restored_indices,
            explain: q.explain,
            question: q.question,
            options: q.options,
            kind: q.kind,
            answer_sender: tx,
        })?;
        rx.recv().await.context("Muse question closed")
    }
    fn auto_answered(
        &mut self,
        question: &HarnessUserQuestion,
        answer: &HarnessLiveAnswer,
    ) -> Result<()> {
        let (event, text) = crate::user_questions::auto_answer_exchange(question, answer);
        self.writer.write_semantic_event(&event)?;
        self.writer.flush()?;
        push_persisted_event(
            &self.writer.markdown,
            self.context.output_buffer,
            self.context.identity.turn_generation,
            event,
        );
        self.send(CodexSessionEvent::AutoAnsweredQuestion { answer: text })
    }
    async fn delivery(&mut self, id: Uuid, status: Delivery) -> Result<()> {
        self.context.delivery(id, status).await
    }
    fn steer(&mut self) -> Option<&mut mpsc::UnboundedReceiver<Steer>> {
        self.steer.as_mut()
    }
}

// Plan consent and MSP dispatch must use the same role, catalog and posture.
impl InteractiveLaunchOptions {
    pub(in crate::tui) fn muse_request(
        &self,
        cwd: &Utf8Path,
        mut execution: HarnessExecution,
    ) -> HarnessRequest {
        let write = self.preset == InteractivePreset::Default && !self.restricted_read_only();
        let role = if write {
            HarnessRole::WorkflowImplement
        } else if self.preset == InteractivePreset::Review {
            HarnessRole::WorkflowReview
        } else {
            HarnessRole::WorkflowPlan
        };
        execution.workspace.catalog_root = Some(
            self.permissions
                .as_ref()
                .map_or_else(|| cwd.to_owned(), |s| s.root.clone()),
        );
        execution.control.question_auto_answer = self.question_auto_answer;
        HarnessRequest {
            harness: HarnessKind::Muse,
            harness_role: Some(role),
            step_id: "chat".into(),
            skill: None,
            skill_source: None,
            prompt: self.prompt.clone(),
            image_attachments: self.image_attachments.clone(),
            cwd: cwd.to_owned(),
            output_schema: Value::Null,
            output_format: StepArtifactFormat::Markdown,
            timeout: Duration::ZERO,
            mode: if write {
                StepMode::Mutating
            } else {
                StepMode::ReadOnly
            },
            permission: if write {
                PermissionPosture::WorkspaceWrite
            } else {
                PermissionPosture::ReadOnly
            },
            options: self.harness_options.clone(),
            execution,
        }
    }
}

/// Chat-scoped transcript owner for the persistent Muse worker.
/// All background writes (imports, questions, steered notes) go
/// through this sink; per-turn streaming keeps the existing Host.
struct WorkerSink {
    writer: CodexSessionLogWriter,
    transcript_path: Utf8PathBuf,
    identity: CodexSessionTurnIdentity,
    epoch: u64,
    output_buffer: SharedCodexSessionOutputBuffer,
    app_tx: mpsc::UnboundedSender<TuiMessage>,
    images: crate::tui::image_history::ImageStore,
}

impl WorkerSink {
    fn new(
        state_dir: &Utf8Path,
        log_paths: &CodexSessionLogPaths,
        identity: CodexSessionTurnIdentity,
        output_buffer: SharedCodexSessionOutputBuffer,
        app_tx: mpsc::UnboundedSender<TuiMessage>,
    ) -> Result<Self> {
        Ok(Self {
            writer: CodexSessionLogWriter::open(log_paths)?,
            transcript_path: log_paths.markdown.clone(),
            identity,
            epoch: 0,
            output_buffer,
            app_tx,
            images: crate::tui::image_history::ImageStore::chat_background(
                state_dir,
                identity.session_id,
            ),
        })
    }

    fn send(&self, event: CodexSessionEvent) -> Result<()> {
        self.app_tx
            .send(codex_session_event_message(self.identity, event))
            .map_err(|_| anyhow!("Muse session closed"))
    }
}

#[async_trait::async_trait]
impl crate::muse::ChatSink for WorkerSink {
    fn has_identity(&self, key: &str) -> Result<bool> {
        transcript_contains_item(&self.transcript_path, key)
    }

    fn capture(&self, key: &str, text: &str) -> (String, Vec<crate::artifacts::TranscriptEvent>) {
        let capture = self.images.capture_markdown(
            key.to_owned(),
            text,
            Some(crate::log_redaction::redact_secrets),
        );
        (capture.text, capture.events)
    }

    async fn import(&mut self, events: Vec<crate::artifacts::TranscriptEvent>) -> Result<()> {
        for event in &events {
            self.writer.write_semantic_event(event)?;
        }
        self.writer.flush()?;
        for event in events {
            push_persisted_event(
                &self.writer.markdown,
                &self.output_buffer,
                MUSE_BACKGROUND_TURN_GENERATION,
                event,
            );
        }
        Ok(())
    }

    fn auto_answered(&mut self, answer: &str) -> Result<()> {
        self.send(CodexSessionEvent::AutoAnsweredQuestion {
            answer: answer.to_owned(),
        })
    }

    async fn present_question(
        &mut self,
        mut question: HarnessUserQuestion,
        identity: &str,
    ) -> Result<HarnessLiveAnswer> {
        if question.kind.is_acp_question()
            || question.kind == HarnessQuestionKind::AcpForm
            || matches!(question.kind, HarnessQuestionKind::MuseInput { .. })
        {
            let id = question.explain.get_or_insert_with(|| {
                let mut id = crate::user_questions::ExplainIdentity::new(false);
                id.secret = true;
                id
            });
            let event = crate::user_questions::exchange(id, &question.question, None, false);
            self.writer.write_semantic_event(&event)?;
            self.writer.flush()?;
            push_persisted_event(
                &self.writer.markdown,
                &self.output_buffer,
                MUSE_BACKGROUND_TURN_GENERATION,
                event,
            );
        }
        let (tx, mut rx) = mpsc::unbounded_channel();
        let epoch = self.epoch;
        self.send(CodexSessionEvent::MuseBackgroundQuestion {
            identity: identity.to_owned(),
            epoch,
            restored_indices: question.restored_indices,
            explain: question.explain,
            question: question.question,
            options: question.options,
            kind: question.kind,
            answer_sender: tx,
        })?;
        rx.recv().await.context("Muse background question closed")
    }

    fn activity(&mut self, active: bool) {
        let _ = self.send(CodexSessionEvent::MuseBackgroundActivity(active));
    }

    fn steered_note(&mut self, turn: &str, text: &str) -> Result<()> {
        let identity = format!("{turn}:{}", crate::hashing::sha256_hex(text.as_bytes()));
        self.steered_note_identity(&identity, turn, text)
    }

    fn steered_note_identity(&mut self, identity: &str, turn: &str, text: &str) -> Result<()> {
        let key = format!("muse-steered:{turn}:{identity}");
        if self.has_identity(&key)? {
            return Ok(());
        }
        let event = crate::artifacts::TranscriptEvent::tool_output(
            Some(MUSE_STEERED_PROMPT_METHOD.into()),
            None,
            crate::log_redaction::redact_secrets(text),
        )
        .with_item_id(Some(key));
        self.writer.write_semantic_event(&event)?;
        self.writer.flush()?;
        push_persisted_event(
            &self.writer.markdown,
            &self.output_buffer,
            MUSE_BACKGROUND_TURN_GENERATION,
            event,
        );
        Ok(())
    }

    fn set_epoch(&mut self, epoch: u64) {
        self.epoch = epoch;
    }

    fn question_unavailable(&mut self, identity: &str, epoch: u64) {
        let _ = self.send(CodexSessionEvent::MuseBackgroundQuestionUnavailable {
            identity: identity.to_owned(),
            epoch,
        });
    }

    fn set_generation(&mut self, generation: u64) {
        self.identity.turn_generation = generation;
    }

    fn conversation_text(&self) -> Result<String> {
        let text = std::fs::read_to_string(&self.transcript_path).unwrap_or_default();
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

#[allow(clippy::large_enum_variant)]
enum PersistentOutcome {
    Turn(crate::muse::Outcome),
    Steered,
}

/// Launch values captured before the per-turn Host moves fields
/// out of the launch.
struct WorkerLaunchCtx {
    worker: Option<Arc<tokio::sync::Mutex<crate::muse::ChatWorker>>>,
    intent: crate::muse::PromptIntent,
    identity: CodexSessionTurnIdentity,
    log_paths: CodexSessionLogPaths,
    state_dir: Utf8PathBuf,
    output_buffer: SharedCodexSessionOutputBuffer,
}

async fn run_persistent(
    ctx: &WorkerLaunchCtx,
    request: &HarnessRequest,
    host: &mut Host<'_>,
    record_path: &Utf8Path,
    app_tx: &mpsc::UnboundedSender<TuiMessage>,
) -> Result<PersistentOutcome> {
    let worker = match &ctx.worker {
        Some(worker) => worker.clone(),
        None => {
            let sink = WorkerSink::new(
                &ctx.state_dir,
                &ctx.log_paths,
                ctx.identity,
                ctx.output_buffer.clone(),
                app_tx.clone(),
            )?;
            let worker = Arc::new(tokio::sync::Mutex::new(crate::muse::ChatWorker::new(
                record_path.to_owned(),
                Box::new(sink),
            )));
            {
                let mut guard = worker.lock().await;
                guard.bind_arc(worker.clone());
            }
            let snapshot = worker.lock().await.snapshot();
            let _ = app_tx.send(codex_session_event_message(
                ctx.identity,
                CodexSessionEvent::MuseWorkerRegistered {
                    worker: worker.clone(),
                    snapshot,
                },
            ));
            worker
        }
    };
    let mut guard = worker.lock().await;
    guard.note_generation(ctx.identity.turn_generation);
    let snapshot = guard
        .snapshot()
        .lock()
        .map(|snap| snap.clone())
        .unwrap_or_default();
    let mut chat_opt: Option<&mut dyn crate::muse::Chat> = Some(host);
    if snapshot.unconfirmed {
        let sha = crate::hashing::sha256_hex(request.prompt.as_bytes());
        if guard.unconfirmed_text_sha().as_deref() == Some(sha.as_str())
            && let crate::muse::UnconfirmedRetry::Steered { .. } = guard.retry_unconfirmed().await?
        {
            return Ok(PersistentOutcome::Steered);
        }
    }
    if snapshot.blocked {
        guard
            .resolve_blocked_reconnect(request, &request.prompt, &mut chat_opt)
            .await?;
    }
    match guard
        .run_turn(request, &request.prompt, false, &mut chat_opt, ctx.intent)
        .await?
    {
        crate::muse::WorkerOutcome::Turn(outcome) => Ok(PersistentOutcome::Turn(outcome)),
        crate::muse::WorkerOutcome::Steered { .. } => Ok(PersistentOutcome::Steered),
    }
}

pub(super) async fn run(
    mut launch: CodexSessionTurnLaunch,
    app_tx: mpsc::UnboundedSender<TuiMessage>,
    handoff: bool,
) -> Result<CodexSessionEvent> {
    anyhow::ensure!(
        !launch.options.compact && !launch.options.provider_command,
        "This command is unavailable with Muse MSP"
    );
    let path = launch
        .ask
        .map(|k| k.dir(&launch.state_dir))
        .unwrap_or_else(|| interactive_session_dir(&launch.state_dir, launch.identity.session_id))
        .join("muse.json");
    let mut options = launch.options.clone();
    let reset_model = path.try_exists()?
        && crate::muse::Recovery::clears_model(
            &path,
            options.harness_options.model.as_deref(),
            options
                .permissions
                .as_ref()
                .filter(|_| !handoff)
                .map(|s| s.root.as_path()),
        )?;
    let mut notice = None;
    let mut posture_handoff = false;
    if let Some(key) = launch.ask {
        let has_saved = path.try_exists()?;
        if has_saved && !reset_model {
            let baseline = options.muse_request(
                &launch.cwd,
                HarnessExecution::new(
                    HarnessExecutionControl::new(launch.cancellation_token.clone(), 0),
                    Default::default(),
                    HarnessExecutionWorkspace::new(
                        None,
                        Some(launch.cwd.clone()),
                        launch.project_environment.clone(),
                    )
                    .with_muse(Some(crate::muse::Recovery {
                        path: path.clone(),
                        fresh: handoff,
                    })),
                ),
            );
            posture_handoff = crate::muse::Recovery::needs_handoff(&path, &baseline)?;
        }
        if !has_saved || reset_model || posture_handoff {
            let message = key.saved_context(&launch.state_dir, &mut options)?;
            notice = Some(if posture_handoff {
                format!("Muse permissions changed. {message}")
            } else {
                message
            });
        }
    }
    let plan = is_plan_request(&options);
    let prompt = &mut options.prompt;
    if plan {
        prompt.push_str("\n\nEnclose the complete final proposed plan in <proposed_plan>...</proposed_plan>. Never use these tags for questions or ordinary responses.");
    }
    if let Some(skill) = &options.skill {
        let registry = crate::skills::SkillRegistry::discover(&launch.cwd)?;
        anyhow::ensure!(
            registry.require(skill)?.sources.len() == 1,
            "Ambiguous Muse skill"
        );
        let source = crate::skills::PinnedSkillSource::resolve(&registry, skill)?;
        let content = std::fs::read_to_string(&source.path)?;
        anyhow::ensure!(
            crate::hashing::sha256_hex(content.as_bytes()) == source.content_sha256,
            "Muse skill changed"
        );
        *prompt = format!("Selected skill {skill}:\n{content}\n\n{prompt}");
    }
    let mut request = options.muse_request(
        &launch.cwd,
        HarnessExecution::new(
            HarnessExecutionControl::new(launch.cancellation_token.clone(), 0),
            Default::default(),
            HarnessExecutionWorkspace::new(
                None,
                Some(launch.cwd.clone()),
                launch.project_environment,
            )
            .with_muse(Some(crate::muse::Recovery {
                path: path.clone(),
                fresh: handoff || reset_model || posture_handoff,
            })),
        ),
    );
    let context = CodexSessionTurnContext {
        evidence: None,
        harness: launch.harness,
        ask: launch.ask,
        identity: launch.identity,
        base_dir: &launch.cwd,
        state_dir: &launch.state_dir,
        options: &launch.options,
        cancellation_token: launch.cancellation_token.clone(),
        output_buffer: &launch.output_buffer,
        app_tx,
    };
    let continuation = !handoff
        && !reset_model
        && !posture_handoff
        && path.try_exists()?
        && launch.thread_id.as_deref().is_some_and(|id| !id.is_empty());
    let worker_ctx = WorkerLaunchCtx {
        worker: launch.muse_worker.clone(),
        intent: launch.muse_intent,
        identity: launch.identity,
        log_paths: launch.log_paths.clone(),
        state_dir: launch.state_dir.clone(),
        output_buffer: launch.output_buffer.clone(),
    };
    let mut host = Host {
        context,
        writer: CodexSessionLogWriter::open(&launch.log_paths)?,
        transcript_path: launch.log_paths.markdown.clone(),
        steer: launch.steer.take(),
        notice,
        id: String::new(),
        claimed: launch.dispatch_claimed,
        prompt_marker_written: false,
        defer_prompt: launch.thread_id.as_deref().is_some_and(|id| !id.is_empty()),
        active_tools: std::collections::HashSet::new(),
    };
    request.execution.output.images = Some(host.context.images());
    let chat_record_path = crate::muse::ChatRecord::path_for(&path);
    let worker_app_tx = host.context.app_tx.clone();
    if continuation && !handoff {
        let _ = host.send(CodexSessionEvent::Progress(
            crate::agent_progress::Update::ProviderNotice(Some("Checking Muse updates…".into())),
        ));
    }
    if !handoff
        && launch.ask.is_none()
        && path.try_exists()?
        && crate::muse::Recovery::needs_handoff(&path, &request)?
    {
        let record = read_interactive_session(&interactive_session_metadata_path(
            &launch.state_dir,
            launch.identity.session_id,
        ))?;
        let events = TuiApp::read_chat_events(&record, &launch.log_paths.markdown)?;
        let history = chat_tree::handoff(&record, &events);
        anyhow::ensure!(
            !history.is_empty(),
            "Previous Muse context unavailable. Use /fresh."
        );
        request.prompt = format!(
            "Previous conversation:{history}\n\nCurrent question:\n{}",
            request.prompt
        );
        request.execution.workspace.muse_recovery =
            Some(crate::muse::Recovery { path, fresh: true });
    }
    let outcome: Result<crate::muse::Outcome> = if launch.ask.is_some() {
        crate::muse::execute(&request, &request.prompt, false, Some(&mut host)).await
    } else {
        match run_persistent(
            &worker_ctx,
            &request,
            &mut host,
            &chat_record_path,
            &worker_app_tx,
        )
        .await
        {
            Ok(PersistentOutcome::Turn(outcome)) => Ok(outcome),
            Ok(PersistentOutcome::Steered) => {
                // The steered prompt is recorded as a transcript note, not
                // a saved turn; settle the first-send gate without writing
                // a user-turn prompt marker.
                let _ = host.send(CodexSessionEvent::PromptSent);
                return persist_codex_session_terminal_success(
                    &host.context,
                    &mut host.writer,
                    Default::default(),
                    vec![],
                    None,
                    None,
                );
            }
            Err(error) => Err(error),
        }
    };
    if launch.cancellation_token.is_cancelled() {
        return Ok(CodexSessionEvent::Stopped);
    }
    let outcome = outcome?;
    let body = crate::log_redaction::redact_secrets(&outcome.text);
    let reply = if let Some((key, revision)) = outcome.streamed_reply {
        ReplyCandidate::new(ReplySource::Assistant { key, revision }, &body)
    } else {
        let event = crate::artifacts::TranscriptEvent::agent(body);
        let reply = ReplyCandidate::new(ReplySource::Agent {}, event.body());
        host.writer.write_semantic_event(&event)?;
        host.writer.flush()?;
        push_persisted_event(
            &host.writer.markdown,
            host.context.output_buffer,
            launch.identity.turn_generation,
            event,
        );
        reply
    };
    let proposal = plan
        .then(|| acp_chat::proposed_plan(&outcome.text))
        .flatten();
    persist_codex_session_terminal_success(
        &host.context,
        &mut host.writer,
        outcome.usage,
        outcome.records,
        proposal,
        Some(reply),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transcript_item_lookup_supports_catch_up_dedup() -> Result<()> {
        let (_dir, root) = crate::test_support::temp_utf8_dir();
        let path = root.join("chat.md");
        let key = "muse-background:chat:bg:bgItem@2";
        let event = crate::artifacts::TranscriptEvent::tool_output(
            Some(crate::codex_semantic::ASSISTANT_MESSAGE.into()),
            None,
            "**Muse background update**\n\nBackground hello",
        )
        .with_item_id(Some(key.into()))
        .with_status(Some("2".into()));
        fs::write(&path, encode_transcript_event(&event)?)?;
        assert!(transcript_contains_item(&path, key)?);
        assert!(!transcript_contains_item(
            &path,
            "muse-background:chat:bg:other@1"
        )?);
        assert!(!transcript_contains_item(&root.join("missing.md"), key)?);
        assert_eq!(saved_reply_from_transcript(&path)?, None);
        let normal = crate::artifacts::TranscriptEvent::agent("reply");
        fs::write(
            &path,
            format!(
                "{}{}",
                encode_transcript_event(&normal)?,
                encode_transcript_event(&event)?
            ),
        )?;
        assert_eq!(saved_reply_from_transcript(&path)?, Some("reply".into()));
        Ok(())
    }

    #[test]
    fn muse_request_maps_default_writable_and_plan_read_only() {
        let (_dir, root) = crate::test_support::temp_git_repo();
        let make_exec = || {
            HarnessExecution::new(
                HarnessExecutionControl::new(CancellationToken::new(), 0),
                Default::default(),
                HarnessExecutionWorkspace::new(None, Some(root.clone()), Default::default()),
            )
        };
        let mut default_opts = InteractiveLaunchOptions {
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
            prompt: "edit file".into(),
            skill: None,
            preset: InteractivePreset::Default,
            harness_options: HarnessOptions {
                approval_policy: Some(ApprovalPolicy::FullAccess),
                ..Default::default()
            },
            image_attachments: Vec::new(),
        };
        let writable = default_opts.muse_request(&root, make_exec());
        assert_eq!(writable.harness_role, Some(HarnessRole::WorkflowImplement));
        assert_eq!(writable.mode, StepMode::Mutating);
        assert_eq!(writable.permission, PermissionPosture::WorkspaceWrite);

        default_opts.preset = InteractivePreset::Plan;
        let plan = default_opts.muse_request(&root, make_exec());
        assert_eq!(plan.harness_role, Some(HarnessRole::WorkflowPlan));
        assert_eq!(plan.mode, StepMode::ReadOnly);
        assert_eq!(plan.permission, PermissionPosture::ReadOnly);
    }

    #[test]
    fn muse_completed_read_only_session_requires_handoff_for_writable_default_but_unsettled_does_not()
    -> Result<()> {
        let (_dir, root) = crate::test_support::temp_git_repo();
        let muse_path = root.join("muse.json");
        let make_exec = || {
            HarnessExecution::new(
                HarnessExecutionControl::new(CancellationToken::new(), 0),
                Default::default(),
                HarnessExecutionWorkspace::new(None, Some(root.clone()), Default::default())
                    .with_muse(Some(crate::muse::Recovery {
                        path: muse_path.clone(),
                        fresh: false,
                    })),
            )
        };
        let writable_opts = InteractiveLaunchOptions {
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
            prompt: "apply fix".into(),
            skill: None,
            preset: InteractivePreset::Default,
            harness_options: HarnessOptions {
                approval_policy: Some(ApprovalPolicy::Auto),
                ..Default::default()
            },
            image_attachments: Vec::new(),
        };
        let writable_req = writable_opts.muse_request(&root, make_exec());
        let saved_state = |complete: bool| {
            serde_json::json!({
                "version": 2,
                "owner": muse_path.as_str(),
                "workspace": root.as_str(),
                "cwd": root.as_str(),
                "target": root.as_str(),
                "invocation": "chat",
                "policy": {
                    "mode": "promptUnmatched",
                    "write": false,
                    "shell": false,
                    "requested": "auto"
                },
                "session": "muse-session-1",
                "cursor": "1",
                "command": Uuid::now_v7(),
                "turn": "turn-1",
                "complete": complete,
                "attempt": 0,
                "prompt_sha256": null,
                "result": null,
                "model": null,
                "effort": null,
                "forked_from": null,
                "turn_cursor": null,
                "pending": null,
                "clarification": false
            })
        };
        write_json(&muse_path, &saved_state(true))?;
        assert!(crate::muse::Recovery::needs_handoff(
            &muse_path,
            &writable_req
        )?);

        // An unsettled/interrupted Muse turn must not hand off automatically.
        write_json(&muse_path, &saved_state(false))?;
        assert!(!crate::muse::Recovery::needs_handoff(
            &muse_path,
            &writable_req
        )?);
        Ok(())
    }
}
