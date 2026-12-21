use super::*;
use crate::acp::{self, AcpDialog, Host, PendingAnswer, Session};

fn session_file(state_dir: &Utf8Path, id: Uuid) -> Utf8PathBuf {
    interactive_session_dir(state_dir, id).join("acp.json")
}

struct ChatHost<'a> {
    tools: LiveTools,
    ask_role: HarnessRole,
    compact: bool,
    fallback: Option<Uuid>,
    context: CodexSessionTurnContext<'a>,
    writer: CodexSessionLogWriter,
    marker: Option<crate::artifacts::TranscriptEvent>,
    pending_ask: Option<(String, Option<String>)>,
    live_usage: Option<crate::acp::live_usage::LiveUsageHandle>,
    opencode_warning_emitted: bool,
}
impl Host for ChatHost<'_> {
    fn live_usage(&self) -> Option<crate::acp::live_usage::LiveUsageHandle> {
        self.live_usage.clone()
    }
    fn opencode_writable_warning(&mut self) -> Result<()> {
        if self.opencode_warning_emitted {
            return Ok(());
        }
        self.event(acp::opencode_writable_warning_event())?;
        self.opencode_warning_emitted = true;
        Ok(())
    }
    fn approval(&mut self, approval: &crate::harness_adapters::approval::Resolution) -> Result<()> {
        self.context
            .app_tx
            .send(codex_session_event_message(
                self.context.identity,
                CodexSessionEvent::Approval(approval.clone()),
            ))
            .context("chat approval receiver closed")
    }
    fn provider(&self) -> crate::acp::provider::Provider {
        crate::acp::provider::Provider::from_harness(self.context.harness.harness_kind())
    }
    fn role(&self) -> Option<HarnessRole> {
        if self.context.ask.is_some() {
            return Some(self.ask_role);
        }
        Some(composer::interactive_preset_role(
            self.context.options.preset,
        ))
    }
    fn ask_checkout(&self) -> bool {
        self.context.ask.is_some()
    }
    fn form_generation(&self) -> Option<u64> {
        Some(self.context.identity.turn_generation)
    }
    fn resources(&self) -> Result<Vec<serde_json::Value>> {
        opencode::resources(
            &self.context.options.text_files,
            self.context.state_dir,
            self.context.ask,
        )
    }
    fn verified_full_review(&self) -> Result<bool> {
        verify_review(
            self.context.base_dir,
            self.context.harness,
            self.context.options,
        )
    }
    fn opencode_scope(&self) -> Option<&str> {
        self.context.options.opencode_scope.as_deref()
    }
    fn trust_root(&self) -> Option<Utf8PathBuf> {
        Some(self.context.base_dir.to_path_buf())
    }
    async fn delivery(&mut self, id: Uuid, status: Delivery) -> Result<()> {
        self.context.delivery(id, status).await
    }
    fn session(&mut self, session: &Session) -> Result<()> {
        if let Err(error) = crate::harness_catalog::persist_opencode_session_catalog(
            self.context.state_dir,
            session,
        ) {
            let _ = self.context.app_tx.send(TuiMessage::CatalogError(format!(
                "OpenCode catalog save failed: {error:#}"
            )));
        }
        self.context
            .app_tx
            .send(codex_session_event_message(
                self.context.identity,
                CodexSessionEvent::AcpOpened {
                    session: session.clone(),
                },
            ))
            .map_err(|_| anyhow!("Forgra session owner closed"))?;
        Ok(())
    }
    fn is_compaction(&self) -> bool {
        self.compact
    }
    async fn before_prompt(&mut self, session: &Session) -> Result<()> {
        self.verified_full_review()?;
        anyhow::ensure!(
            !self.compact
                || session
                    .available_commands()
                    .iter()
                    .any(|(name, _)| name == "compact"),
            "The resumed {} session does not advertise /compact",
            self.context.harness.label()
        );
        if let Some(id) = self.fallback {
            self.context.delivery(id, Delivery::Dispatched).await?;
        }
        Ok(())
    }
    async fn primary_response(&mut self, status: Delivery) -> Result<()> {
        if let Some(id) = self.fallback.take() {
            let outcome = match status {
                Delivery::Accepted => Delivery::Queued,
                Delivery::Queued | Delivery::NotSent => Delivery::NotSent,
                _ => Delivery::Unconfirmed,
            };
            self.context.delivery(id, outcome).await?;
        }
        Ok(())
    }
    async fn prompt_sent(&mut self) -> Result<()> {
        self.tools = LiveTools::default();
        self.context
            .app_tx
            .send(codex_session_event_message(
                self.context.identity,
                CodexSessionEvent::PromptSent,
            ))
            .map_err(|_| anyhow!("Forgra session owner closed"))?;
        if let Some(marker) = self.marker.take() {
            self.writer.write_semantic_event(&marker)?;
            self.writer.flush()?;
        }
        if let Some((id, notice)) = self.pending_ask.take() {
            persist_ask_opened(&self.context.app_tx, self.context.identity, id, notice).await?;
        }
        Ok(())
    }

    fn live_tool(&mut self, update: &serde_json::Value) {
        if let Some(count) = self.tools.acp(update) {
            self.context.publish_tools(count);
        }
    }

    fn progress(&mut self, update: crate::agent_progress::Update) {
        let _ = self.context.app_tx.send(codex_session_event_message(
            self.context.identity,
            CodexSessionEvent::Progress(update),
        ));
    }

    async fn usage(
        &mut self,
        usage: StepUsageMetrics,
        records: &[RequestUsageRecord],
    ) -> Result<()> {
        let (persisted, receipt) = tokio::sync::oneshot::channel();
        self.context
            .app_tx
            .send(codex_session_event_message(
                self.context.identity,
                CodexSessionEvent::UsageUpdated {
                    usage,
                    request_usage: records.to_vec(),
                    persisted: Some(persisted),
                },
            ))
            .context("chat usage receiver closed")?;
        receipt.await.context("chat usage was not saved")?
    }
    fn event(&mut self, event: crate::artifacts::TranscriptEvent) -> Result<()> {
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
    fn immediate_answer(&mut self, dialog: &AcpDialog) -> Result<Option<Value>> {
        if self.context.ask.is_some()
            && dialog.question.kind == HarnessQuestionKind::AcpPermission
            && dialog.automatic.is_none()
        {
            return Ok(Some(json!({"outcome":{"outcome":"cancelled"}})));
        }
        Ok(dialog.automatic.clone())
    }
    fn question(&mut self, dialog: &AcpDialog) -> Result<PendingAnswer> {
        let dialog = dialog.clone();
        let identity = self.context.identity;
        let tx = self.context.app_tx.clone();
        let token = self.context.cancellation_token.clone();
        Ok(Box::pin(async move {
            dialog
                .interact(|mut q| {
                    acp::tag_question_request(&mut q.question);
                    ask_codex_session_question(q, identity, token.clone(), tx.clone())
                })
                .await
        }))
    }
}

pub(super) async fn run_acp_chat(
    mut launch: CodexSessionTurnLaunch,
    app_tx: mpsc::UnboundedSender<TuiMessage>,
) -> Result<CodexSessionEvent> {
    let writer = CodexSessionLogWriter::open(&launch.log_paths)?;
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
    let path = launch
        .ask
        .map(|key| key.dir(&launch.state_dir).join("acp.json"))
        .unwrap_or_else(|| session_file(&launch.state_dir, launch.identity.session_id));
    let live_usage = launch.live_usage_store.as_ref().map(|store| {
        store.register_with_provider(
            super::interactive_turn_live_key(
                launch.identity.session_id,
                launch.identity.turn_index,
            ),
            crate::acp::provider::Provider::from_harness(launch.harness.harness_kind()),
            launch.options.harness_options.model.clone(),
        )
    });
    let live_handle = live_usage
        .as_ref()
        .map(|registration| registration.handle.clone());
    let mut host = ChatHost {
        tools: LiveTools::default(),
        ask_role: launch.ask_role,
        compact: launch.options.compact,
        fallback: launch.fallback,
        context,
        writer,
        marker: launch_prompt_marker(launch.identity.turn_generation, &launch.options),
        pending_ask: None,
        opencode_warning_emitted: launch.opencode_warning_emitted,
        live_usage: live_handle,
    };
    let mut options = launch.options.clone();
    let review = launch.options.preset == InteractivePreset::Review;
    let restricted = launch.ask.is_some() || launch.options.restricted_read_only();
    let mut approval = crate::harness_adapters::approval::Resolution::resolve(
        &launch.options.harness_options,
        if restricted {
            CodexSandboxMode::ReadOnly
        } else {
            CodexSandboxMode::WorkspaceWrite
        },
        !restricted && !review,
    );
    review_restriction(&launch.cwd, launch.harness, &launch.options, &mut approval)?;
    let build_turn = |resume, steer| acp::Turn {
        approval: approval.clone(),
        cwd: &launch.cwd,
        environment: &launch.project_environment,
        options: &launch.options.harness_options,
        read_only: restricted || approval.sandbox == CodexSandboxMode::ReadOnly,
        plan: launch.options.preset == InteractivePreset::Plan,
        prompt: "",
        images: &[],
        resume,
        session_file: Some(&path),
        cancellation: launch.cancellation_token.clone(),
        steer,
    };
    let mut prepared = None;
    let resume = if let Some(key) = launch.ask {
        let can_resume = key.acp_resume(&launch.state_dir, &launch.cwd)?;
        if can_resume {
            prepared = tokio::select! {
                _=launch.cancellation_token.cancelled()=>return Ok(CodexSessionEvent::Stopped),
                result=acp::prepare(build_turn(true,None),&mut host)=>result.ok(),
            };
        }
        let mut notice = if prepared.is_none() {
            let message = key.saved_context(&launch.state_dir, &mut options)?;
            prepared = Some(tokio::select! {
                _=launch.cancellation_token.cancelled()=>return Ok(CodexSessionEvent::Stopped),
                result=acp::prepare(build_turn(false,None),&mut host)=>result?,
            });
            Some(message)
        } else {
            None
        };
        let session = read_json::<Session>(&path)?;
        let originals = options
            .image_attachments
            .len()
            .saturating_sub(launch.options.image_attachments.len());
        if originals > 0
            && session.images == Some(false)
            && let Some(message) = &mut notice
        {
            options.image_attachments.drain(..originals);
            message.push_str(" The provider cannot accept the original images.");
        }
        let resumed = notice.is_none();
        host.pending_ask = Some((session.session_id, notice));
        resumed
    } else {
        launch.thread_id.is_some() || path.try_exists()?
    };
    let proposing = !options.provider_command && is_plan_request(&options);
    let mut prompt = if options.compact {
        "/compact".to_owned()
    } else {
        crate::skills::apply_skill_prompt(
            launch.harness.harness_kind(),
            options.skill.as_deref(),
            &options.prompt,
        )
    };
    if proposing {
        prompt.push_str("\n\nEnclose the complete final proposed plan in <proposed_plan>...</proposed_plan>. Never use these tags for questions, progress updates or ordinary replies.");
    }
    let turn = acp::Turn {
        prompt: &prompt,
        images: &options.image_attachments,
        ..build_turn(resume, launch.steer.take())
    };
    let result = if prepared.is_some() {
        acp::run_prepared(turn, &mut host, Duration::ZERO, prepared).await
    } else {
        acp::run(turn, &mut host, Duration::ZERO).await
    };
    if launch.cancellation_token.is_cancelled() {
        return Ok(CodexSessionEvent::Stopped);
    }
    let outcome = result?;
    persist_codex_session_terminal_success(
        &host.context,
        &mut host.writer,
        outcome.usage,
        outcome.request_usage,
        proposing.then(|| proposed_plan(&outcome.text)).flatten(),
    )
}

impl TuiApp {
    pub(in crate::tui) fn confirm_acp_stop(&mut self, tab_id: u64) -> bool {
        let Some(MainTabKind::CodexSession(tab)) = self.tab_by_id(tab_id).map(|tab| &tab.kind)
        else {
            return false;
        };
        if !tab.harness.is_acp() && tab.ask.is_none() {
            return false;
        }
        if let Some(generation) = tab.active_turn_generation {
            let label = tab.harness.label();
            let question_key = UserQuestionKey::codex_session(tab_id, generation);
            self.release_protected_user_question(&question_key);
            self.confirmation = Some((
                format!(
                    "Stop this {} turn and discard its queued follow-ups?",
                    label
                ),
                ConfirmAction::StopAcpTurn { tab_id, generation },
            ));
        }
        true
    }

    pub(in crate::tui) fn focused_acp_session(&self) -> Option<&CodexSessionTab> {
        let tab = self.tab_by_id(self.active_pane_tab_id()?)?;
        match &tab.kind {
            MainTabKind::CodexSession(s) if !s.is_draft && s.harness.is_acp() => Some(s),
            _ => None,
        }
    }
    pub(in crate::tui) fn focused_acp_settings(&self) -> Option<&Session> {
        let s = self.focused_acp_session()?;
        s.acp_settings.as_ref()
    }
    pub(in crate::tui) fn focused_acp_session_mut(&mut self) -> Option<&mut CodexSessionTab> {
        self.codex_session_tab_mut_by_id(self.active_pane_tab_id()?)
            .filter(|tab| tab.harness.is_acp())
    }
    pub(in crate::tui) fn read_chat_replay(
        &self,
        record: &InteractiveSessionRecord,
    ) -> Result<(
        Utf8PathBuf,
        Utf8PathBuf,
        Vec<crate::artifacts::TranscriptEvent>,
    )> {
        let (markdown, jsonl) = self.chat_paths(record)?;
        let events = Self::read_chat_events(record, &markdown)?;
        Ok((markdown, jsonl, events))
    }

    pub(in crate::tui) fn chat_paths(
        &self,
        record: &InteractiveSessionRecord,
    ) -> Result<(Utf8PathBuf, Utf8PathBuf)> {
        let log_dir = forgra_root(&self.state_dir).join(CODEX_SESSION_LOG_DIR);
        let checkout = crate::path_containment::ContainmentRoots::from_existing_dirs([(
            self.state_dir.as_path(),
            "current workspace",
        )])?;
        checkout.resolve_relative_or_missing(
            &self.state_dir,
            log_dir.strip_prefix(&self.state_dir)?,
            "ACP session log directory",
        )?;
        let roots = crate::path_containment::ContainmentRoots::from_existing_dirs([(
            log_dir.as_path(),
            "ACP session log directory",
        )])?;
        let validate = |path: &Utf8Path, extension: &str| -> Result<Utf8PathBuf> {
            let path = self.state_dir.join(path);
            anyhow::ensure!(
                path.parent() == Some(log_dir.as_path()) && path.extension() == Some(extension),
                "Invalid ACP session log path: {path}"
            );
            match fs::symlink_metadata(&path) {
                Ok(_) => roots.resolve_existing_file(&self.state_dir, &path, "ACP session log"),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(path),
                Err(error) => Err(error.into()),
            }
        };
        let markdown = validate(
            record
                .transcript_path
                .as_deref()
                .context("ACP session has no transcript path")?,
            "md",
        )?;
        let jsonl = validate(
            record
                .log_paths
                .first()
                .context("ACP session has no log path")?,
            "jsonl",
        )?;
        Ok((markdown, jsonl))
    }

    fn read_chat_events(
        record: &InteractiveSessionRecord,
        markdown: &Utf8Path,
    ) -> Result<Vec<crate::artifacts::TranscriptEvent>> {
        let events = if markdown.try_exists()? {
            use crate::tui::tasks::{
                SAVED_TASK_REPLAY_HEADER_PROBE_LIMIT, SAVED_TASK_REPLAY_SIZE_LIMIT,
                TranscriptAwareContent, read_transcript_aware_tail,
            };
            if record.harness == InteractiveHarness::Codex {
                crate::artifacts::validate_transcript_file(&fs::File::open(markdown)?, markdown)?;
            }
            let tail = read_transcript_aware_tail(
                markdown,
                SAVED_TASK_REPLAY_SIZE_LIMIT,
                SAVED_TASK_REPLAY_HEADER_PROBE_LIMIT,
            )
            .map_err(anyhow::Error::msg)?;
            let mut notices = Vec::new();
            if tail.truncated {
                notices.push("Earlier transcript history was truncated.".to_owned());
            }
            let mut events = match tail.content {
                TranscriptAwareContent::Semantic(history) => {
                    notices.extend(history.warning);
                    history.events
                }
                TranscriptAwareContent::Plain(bytes) => {
                    crate::artifacts::decode_transcript_events_lossy(&String::from_utf8_lossy(
                        &bytes,
                    ))
                    .map(|history| {
                        if history.had_omissions {
                            notices.push(
                                crate::tui::tasks::TRANSCRIPT_RECORD_OMISSION_WARNING.to_owned(),
                            );
                        }
                        history.events
                    })
                    .unwrap_or_default()
                }
            };
            if !notices.is_empty() {
                events.insert(
                    0,
                    crate::artifacts::TranscriptEvent::tool_output(
                        Some("warning".into()),
                        None,
                        notices.join(
                            "
",
                        ),
                    ),
                );
            }
            events
        } else {
            Vec::new()
        };
        Ok(events)
    }

    fn load_chat_history(
        record: &InteractiveSessionRecord,
        path: &Utf8Path,
        folds: &TranscriptFoldState,
        boundary: Option<u64>,
    ) -> Result<(u64, tasks::SemanticTranscriptSource)> {
        let len = match fs::metadata(path) {
            Ok(meta) => meta.len(),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound && boundary.is_none() => 0,
            Err(error) => return Err(error.into()),
        };
        let size = boundary.unwrap_or(len);
        anyhow::ensure!(len >= size, "Saved transcript was truncated");
        if size > 0
            && let Some(mut source) =
                tasks::indexed_session_history(path, folds, false, Some(size), 0, Some(record))?
        {
            super::project_saved_commands(record, &mut source.events);
            tasks::restore_preview_steering(&mut source, record);
            return Ok((size, source));
        }
        anyhow::ensure!(
            boundary.is_none(),
            "Saved transcript changed, reopen this tab"
        );
        let mut events = Self::read_chat_events(record, path)?;
        super::project_saved_commands(record, &mut events);
        record.replay_steering(&mut events);
        Ok((0, tasks::SemanticTranscriptSource::from_replay(events)))
    }

    pub(in crate::tui) fn request_chat_history(&mut self, id: u64, initial: bool) {
        let Some(tx) = self.runtime_tx.clone() else {
            return;
        };
        let folds = self
            .transcript_fold_states
            .get(&id)
            .cloned()
            .unwrap_or_default();
        let Some(tab) = self.codex_session_tab_mut_by_id(id) else {
            return;
        };
        let boundary = tab
            .pending_history
            .map(|v| v.0)
            .or_else(|| tab.history.as_ref().map(|(size, _)| *size));
        if !initial && boundary.unwrap_or_default() == 0 {
            return;
        }
        let path = tab.markdown_log_path.clone();
        let session = tab.session_id;
        let base = tab.state_dir.clone();
        let ask_boundary = tab.ask_boundary;
        let turns = tab
            .pending_history
            .map_or(tab.saved_ask_turns, |(count, _)| count as usize);
        let version = tab.semantic_transcript_version;
        let persist_new = initial && self.owns_workspace();
        let request = Uuid::new_v4();
        let Some(mut record) = self
            .interactive_sessions
            .iter()
            .find(|r| r.id == session)
            .cloned()
        else {
            return;
        };
        self.codex_session_tab_mut_by_id(id)
            .unwrap()
            .history_request = Some((request, version));
        std::thread::spawn(move || {
            let result = if record.ask.is_some() {
                record.turns.truncate(turns);
                crate::tui::ask_chat::bounded_ask_history(
                    &base,
                    &record,
                    &folds,
                    false,
                    ask_boundary,
                )
                .and_then(|history| {
                    if persist_new
                        && let Some(ask) = &record.ask
                        && record.turns.is_empty()
                    {
                        let store = ask.key.store(&base)?;
                        let _lock = store.acquire_execution_lock()?;
                        if ask.key.load(&base)?.is_none() {
                            save_interactive_session(&base, &record)?;
                        }
                    }
                    Ok(history)
                })
            } else {
                Self::load_chat_history(&record, &path, &folds, boundary)
            }
            .map_err(|e| format!("{e:#}"));
            let _ = tx.send(TuiMessage::ChatHistory(request, id, Box::new(result)));
        });
    }

    pub(in crate::tui) fn publish_chat_history(
        &mut self,
        request: Uuid,
        id: u64,
        result: Result<(u64, tasks::SemanticTranscriptSource), String>,
    ) {
        let folds = self.transcript_fold_states.get(&id).cloned();
        let Some(tab) = self.codex_session_tab_mut_by_id(id) else {
            return;
        };
        let Some((active, requested_version)) = tab.history_request else {
            return;
        };
        if active != request {
            return;
        }
        tab.history_request = None;
        let mut matching_reveal = false;
        if let Some(pending) = tab.pending_fold_reveal.as_mut()
            && pending.history_request == Some(request)
        {
            pending.needs_apply = true;
            pending.history_request = None;
            matching_reveal = true;
        }
        let mut translated = None;
        let mut translated_pending = None;
        if let Some((end, version)) = tab.pending_history {
            if tab.ask.is_some() && version != requested_version {
                self.request_chat_history(id, false);
                if matching_reveal {
                    self.bind_chat_fold_reveal_history_request(id);
                }
                return;
            }
            if version != tab.semantic_transcript_version {
                tab.pending_history = None;
                return;
            }
            if let Ok((boundary, source)) = &result {
                if tab.ask.is_some() {
                    tab.saved_ask_turns = end as usize;
                } else if *boundary != end {
                    self.request_chat_history(id, false);
                    if matching_reveal {
                        self.bind_chat_fold_reveal_history_request(id);
                    }
                    return;
                }
                let base = tab.history.as_ref().map_or(0, |(size, _)| *size as usize);
                if let Some(state) = folds
                    && !tab.semantic_transcript.is_empty()
                {
                    let before = state.signature();
                    let pending = tab.pending_fold_reveal.as_ref().map(|pending| pending.fold);
                    let (saved, remapped_pending) = state.into_saved_with_pending(
                        &tab.semantic_transcript,
                        base + tab.semantic_overflow.dropped_events,
                        &source.events,
                        &source.event_offsets,
                        pending,
                    );
                    if saved.signature() != before {
                        translated = Some(saved);
                        translated_pending = Some(remapped_pending);
                    }
                }
                tab.semantic_transcript.clear();
                tab.semantic_overflow = Default::default();
                tab.pending_history = None;
            }
        }
        tab.semantic_transcript_version = tab.semantic_transcript_version.wrapping_add(1);
        match result {
            Ok(history) => {
                tab.history_error = None;
                let warning = history.1.warning.clone();
                tab.history = Some(history);
                if warning.is_some() {
                    self.error_message = warning;
                }
            }
            Err(error) => {
                tab.history_error = Some(error.clone());
                self.error_message = Some(error);
            }
        }
        if let Some(state) = translated {
            self.transcript_fold_states.insert(id, state);
            if let Some(remapped_pending) = translated_pending {
                match remapped_pending {
                    Some(fold) => {
                        if let Some(tab) = self.codex_session_tab_mut_by_id(id)
                            && let Some(pending) = tab.pending_fold_reveal.as_mut()
                        {
                            pending.fold = fold;
                        }
                    }
                    None => self.cancel_chat_fold_reveal(id),
                }
            }
            self.request_chat_history(id, false);
            if matching_reveal {
                self.bind_chat_fold_reveal_history_request(id);
            }
        }
    }

    pub(in crate::tui) fn reopen_acp_session(
        &mut self,
        record: &InteractiveSessionRecord,
    ) -> Result<()> {
        self.reopen_acp_session_with_presentation(record, true)
    }

    pub(in crate::tui) fn reopen_acp_session_in_background(
        &mut self,
        record: &InteractiveSessionRecord,
    ) -> Result<()> {
        self.reopen_acp_session_with_presentation(record, false)
    }

    fn reopen_acp_session_with_presentation(
        &mut self,
        record: &InteractiveSessionRecord,
        foreground: bool,
    ) -> Result<()> {
        let id = self.next_tab_id;
        let background = self.runtime_tx.is_some();
        let (markdown, jsonl, mut events) = if background {
            let (markdown, jsonl) = self.chat_paths(record)?;
            (markdown, jsonl, Vec::new())
        } else {
            self.read_chat_replay(record)?
        };
        super::project_saved_commands(record, &mut events);
        let codex = record.harness == InteractiveHarness::Codex;
        let (thread_id, reopen_error, acp_settings) = if codex {
            let thread = record
                .turns
                .iter()
                .rev()
                .find_map(|t| t.acp_launch.as_ref()?.native_thread.clone());
            (thread, None, None)
        } else {
            let state = read_json::<Session>(session_file(&self.state_dir, record.id));
            let mut state = state;
            if let Ok(session) = &mut state
                && session.opencode_context.is_some()
                && !session.opencode_context_matches_current_model()
            {
                session.opencode_context = None;
                let _ =
                    crate::artifacts::write_json(session_file(&self.state_dir, record.id), session);
            }
            let acp_settings = state.as_ref().ok().cloned();
            let (thread_id, reopen_error) = match state {
                Ok(s) => (Some(s.session_id), None),
                Err(e) => (
                    Some(String::new()),
                    Some(format!(
                        "Cannot reopen saved session: {e:#}. Use /fresh for a linked chat."
                    )),
                ),
            };
            (thread_id, reopen_error, acp_settings)
        };
        let environment = self.project_environment_for_new_session(&record.cwd);
        // The next submitted turn binds its buffer to the event loop that owns it.
        let output_buffer =
            shared_codex_session_output_buffer(id, markdown.clone(), mpsc::unbounded_channel().0);
        let mut tab = CodexSessionTab::new(
            record.harness,
            record.id,
            record.harness.label().to_owned(),
            record.cwd.clone(),
            self.state_dir.clone(),
            environment,
            output_buffer,
            markdown,
            jsonl,
            None,
        );
        tab.acp_settings = acp_settings;
        if record.harness == InteractiveHarness::OpenCode
            && let Some(context) = tab
                .acp_settings
                .as_ref()
                .and_then(Session::opencode_progress_context)
        {
            tab.progress.context = Some(context);
        }
        tab.thread_id = thread_id;
        tab.turn_generation = record
            .turns
            .iter()
            .filter_map(|t| t.turn_generation)
            .max()
            .unwrap_or_default();
        record.replay_steering(&mut events);
        for event in events {
            append_codex_session_semantic_event(&mut tab, event);
        }
        if let Some(error) = reopen_error {
            append_codex_session_failure(&mut tab, &error);
            tab.status = CodexSessionStatus::Failed(error);
        }
        let settings = record.composer_settings.clone().or_else(|| {
            record
                .turns
                .iter()
                .rev()
                .filter_map(|t| t.acp_launch.as_ref())
                .find_map(|l| Some((l.preset, l.selections.clone()?)))
        });
        if !codex && let Some((_, targets)) = &settings {
            tab.resolve_acp_defaults = true;
            tab.acp_edits
                .opencode_agent
                .clone_from(&targets.opencode_agent);
            tab.acp_edits.model.clone_from(&targets.model);
            tab.acp_edits.effort.clone_from(&targets.effort);
        }
        let selection = record.agent_selection.clone();
        let mut record = record.clone();
        record.attach_live_tab(id);
        save_interactive_session(&self.state_dir, &record)?;
        if let Some(r) = self
            .interactive_sessions
            .iter_mut()
            .find(|r| r.id == record.id)
        {
            *r = record;
        }
        self.invalidate_session_usage(tab.session_id);
        let tab_harness = tab.harness;
        let tab_session_id = tab.session_id;
        if foreground {
            self.push_tab_with_id_dashboard_pane(id, MainTabKind::CodexSession(Box::new(tab)));
        } else {
            self.push_tab_with_id_background(id, MainTabKind::CodexSession(Box::new(tab)));
        }
        if background {
            self.request_chat_history(id, true);
        }
        let apply_settings = |composer: &mut ComposerState,
                              settings: &Option<(InteractivePreset, HarnessOptions)>,
                              selection: &Option<AgentSelection>| {
            if let Some((preset, settings)) = settings {
                composer.chat_approval = settings.approval_policy;
                composer.interactive_preset = preset.persistent();
                let target = composer.active_target_config_mut();
                target.agent_selection = selection.clone().unwrap_or_else(|| {
                    settings
                        .opencode_agent
                        .clone()
                        .map(AgentSelection::Explicit)
                        .unwrap_or_default()
                });
                target.model = settings.model.clone();
                target.effort = settings.effort.clone();
                target.codex_service_tier = settings.codex_service_tier;
            } else if !codex {
                // Legacy ACP sessions inherit their native choices until explicitly edited.
                let target = composer.active_target_config_mut();
                target.agent_selection = AgentSelection::Inherit;
                target.model = None;
                target.effort = None;
            }
        };
        if foreground {
            apply_settings(&mut self.composer, &settings, &selection);
        } else {
            let base_config = self
                .chat_composer
                .as_ref()
                .map(|(_, composer)| composer.config())
                .unwrap_or_else(|| self.composer.config());
            let mut config = base_config;
            config.mode = ComposerMode::Interactive;
            config.interactive_harness = tab_harness;
            let mut composer = ComposerState::from_config_with_history(config, Vec::new());
            apply_settings(&mut composer, &settings, &selection);
            self.chat_drafts.insert(tab_session_id, composer);
        }
        Ok(())
    }
}

pub(super) fn proposed_plan(text: &str) -> Option<String> {
    let (before, rest) = text.split_once("<proposed_plan>")?;
    let (plan, after) = rest.split_once("</proposed_plan>")?;
    let plan = plan.trim();
    (!plan.is_empty()
        && !before.contains("</proposed_plan>")
        && !plan.contains("<proposed_plan>")
        && !after.contains("<proposed_plan>")
        && !after.contains("</proposed_plan>"))
    .then(|| plan.to_owned())
}

#[test]
fn interactive_proposal_explicit_markers() {
    assert_eq!(
        proposed_plan("intro <proposed_plan>\n# Plan\n</proposed_plan>").as_deref(),
        Some("# Plan")
    );
    for invalid in [
        "question?",
        "<proposed_plan>partial",
        "</proposed_plan>",
        "<proposed_plan> </proposed_plan>",
        "<proposed_plan><proposed_plan>x</proposed_plan>",
    ] {
        assert_eq!(proposed_plan(invalid), None);
    }
}
