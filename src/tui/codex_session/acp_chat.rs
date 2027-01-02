use super::*;
use crate::acp::{self, AcpDialog, Host, PendingAnswer, Session};
use crate::artifacts::TranscriptEvent;

pub(super) fn session_file(state_dir: &Utf8Path, id: Uuid) -> Utf8PathBuf {
    interactive_session_dir(state_dir, id).join("acp.json")
}

pub(super) fn insert_prompt_notice(tab: &mut CodexSessionTab, notice: TranscriptEvent) {
    // Normal chat logs put approvals before the marker. Ask replay places
    // its context notice immediately after the prompt, ahead of the reply.
    let marker = format!("codex-turn:{}", tab.turn_generation);
    let index = tab.semantic_transcript.iter().rposition(|event| {
        event.item_id() == Some(marker.as_str()) && native_prompt_text(event).is_some()
    });
    let Some(index) = index else {
        append_codex_session_semantic_event(tab, notice);
        return;
    };
    tab.semantic_transcript
        .insert(index + usize::from(tab.ask.is_some()), notice);
    tab.semantic_transcript
        .trim(&mut tab.semantic_overflow, tab.markdown_log_path.as_str());
    tab.semantic_transcript_version = tab.semantic_transcript_version.wrapping_add(1);
}

pub(super) struct ChatHost<'a> {
    pub(super) tools: LiveTools,
    pub(super) compact: bool,
    pub(super) fallback: Option<Uuid>,
    pub(super) context: CodexSessionTurnContext<'a>,
    pub(super) writer: CodexSessionLogWriter,
    pub(super) marker: Option<TranscriptEvent>,
    pub(super) pending_ask: Option<(String, Option<String>)>,
    pub(super) live_usage: Option<crate::acp::live_usage::LiveUsageHandle>,
    pub(super) opencode_warning_emitted: bool,
}

impl ChatHost<'_> {
    fn persist_event(&mut self, event: &TranscriptEvent) -> Result<()> {
        self.writer.write_semantic_event(event)?;
        self.writer.flush()?;
        Ok(())
    }
}

impl Host for ChatHost<'_> {
    fn images(&self) -> Option<image_history::ImageStore> {
        Some(self.context.images())
    }
    fn live_usage(&self) -> Option<crate::acp::live_usage::LiveUsageHandle> {
        self.live_usage.clone()
    }
    fn opencode_writable_warning(&mut self) -> Result<()> {
        if self.opencode_warning_emitted {
            return Ok(());
        }
        let warning = acp::opencode_writable_warning_event();
        if self.marker.is_some() {
            // The tab already shows this warning with the provisional prompt.
            self.persist_event(&warning)?;
        } else {
            self.event(warning)?;
        }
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
    fn interactive(&self) -> bool {
        true
    }
    fn provider(&self) -> crate::acp::provider::Provider {
        crate::acp::provider::Provider::from_harness(self.context.harness.harness_kind())
    }
    fn role(&self) -> Option<HarnessRole> {
        Some(composer::interactive_preset_role(
            self.context.options.preset,
        ))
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
    async fn delivery(&mut self, id: Uuid, status: Delivery) -> Result<()> {
        self.context.delivery(id, status).await
    }
    fn session(&mut self, session: &Session) -> Result<()> {
        if let Err(error) =
            crate::harness_catalog::persist_acp_session_catalog(self.context.state_dir, session)
        {
            let _ = self.context.app_tx.send(TuiMessage::CatalogError(format!(
                "{} catalog save failed: {error:#}",
                session.provider().display_name()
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
            self.persist_event(&marker)?;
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
    fn event(&mut self, event: TranscriptEvent) -> Result<()> {
        self.persist_event(&event)?;
        // Until prompt_sent flushes the marker, a saved prefix would replace
        // the live prompt with just the startup notices.
        if self.context.harness == InteractiveHarness::OpenCode && self.marker.is_some() {
            return self
                .context
                .app_tx
                .send(codex_session_event_message(
                    self.context.identity,
                    CodexSessionEvent::OpenCodeStartupNotice(event),
                ))
                .context("chat startup notice receiver closed");
        }
        push_persisted_event(
            &self.writer.markdown,
            self.context.output_buffer,
            self.context.identity.turn_generation,
            event,
        );
        Ok(())
    }
    fn question(&mut self, dialog: &AcpDialog) -> Result<PendingAnswer> {
        let dialog = dialog.clone();
        let identity = self.context.identity;
        let tx = self.context.app_tx.clone();
        let token = self.context.cancellation_token.clone();
        let auto_answer = self
            .context
            .options
            .question_auto_answer
            .auto_answers_recommended();
        Ok(Box::pin(async move {
            let auto_tx = tx.clone();
            dialog
                .interact_with_policy(
                    auto_answer,
                    |mut q| {
                        acp::tag_question_request(&mut q.question);
                        ask_codex_session_question(q, identity, token.clone(), tx.clone())
                    },
                    move |q, answer| {
                        let (event, text) =
                            crate::user_questions::auto_answer_exchange(&q, &answer);
                        let _ = auto_tx.send(codex_session_event_message(
                            identity,
                            CodexSessionEvent::AutoAnsweredTranscript {
                                event: Box::new(event),
                            },
                        ));
                        let _ = auto_tx.send(codex_session_event_message(
                            identity,
                            CodexSessionEvent::AutoAnsweredQuestion { answer: text },
                        ));
                        Ok(())
                    },
                )
                .await
        }))
    }
}

fn copilot_ask_permissions_changed(
    session: &Session,
    read_only: bool,
    options: &HarnessOptions,
) -> bool {
    let full_access = !read_only && options.full_access_requested();
    session
        .copilot
        .as_ref()
        .is_none_or(|state| state.read_only != read_only || state.full_access != full_access)
}

pub(super) async fn run_acp_chat(
    mut launch: CodexSessionTurnLaunch,
    app_tx: mpsc::UnboundedSender<TuiMessage>,
    handoff: bool,
) -> Result<CodexSessionEvent> {
    if launch.harness == InteractiveHarness::OpenCode && launch.ask.is_none() {
        return super::acp_chat_host::run_acp_chat_persistent(launch, app_tx, handoff).await;
    }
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
    let (approval, read_only) = launch.options.turn_approval();
    let read_only = read_only
        || (launch.harness == InteractiveHarness::Copilot
            && launch.options.preset.read_only_intent());
    let build_turn = |resume, steer, prompt| acp::Turn {
        approval: approval.clone(),
        cwd: &launch.cwd,
        repo_temp_root: Some(launch.state_dir.as_path()),
        environment: &launch.project_environment,
        options: &launch.options.harness_options,
        read_only,
        plan: launch.options.preset == InteractivePreset::Plan,
        prompt,
        images: &[],
        resume,
        session_file: Some(&path),
        cancellation: launch.cancellation_token.clone(),
        steer,
    };
    let mut prepared = None;
    let mut resume = if let Some(key) = launch.ask {
        let mut can_resume = !launch.fresh_ask && key.acp_resume(&launch.state_dir, &launch.cwd)?;
        let mut permissions_changed = false;
        if can_resume && launch.harness == InteractiveHarness::Copilot {
            let session = read_json::<Session>(&path)?;
            if copilot_ask_permissions_changed(&session, read_only, &launch.options.harness_options)
            {
                can_resume = false;
                permissions_changed = true;
            }
        }
        let prepare_prompt = if launch.options.provider_command {
            launch.options.prompt.as_str()
        } else {
            ""
        };
        if can_resume {
            prepared = tokio::select! {
                _=launch.cancellation_token.cancelled()=>return Ok(CodexSessionEvent::Stopped),
                result = acp::prepare(build_turn(true, None, prepare_prompt), &mut host) => match launch.harness {
                    InteractiveHarness::Claude => Some(result?),
                    _ => result.ok(),
                },
            };
        }
        let mut notice = if prepared.is_none() {
            let mut message = key.saved_context(&launch.state_dir, &mut options)?;
            if permissions_changed {
                message = format!("Copilot permissions changed. {message}");
            }
            let fresh_prompt =
                if launch.options.provider_command && options.prompt.starts_with("/provider ") {
                    options.prompt.as_str()
                } else {
                    ""
                };
            prepared = Some(tokio::select! {
                _=launch.cancellation_token.cancelled()=>return Ok(CodexSessionEvent::Stopped),
                result=acp::prepare(build_turn(false,None,fresh_prompt),&mut host)=>result?,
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
        !handoff && (launch.thread_id.is_some() || path.try_exists()?)
    };
    if launch.harness == InteractiveHarness::Claude
        && let Some(name) = &options.skill
    {
        anyhow::ensure!(
            !read_only && options.preset == InteractivePreset::Default,
            "Claude Code skills require a writable Default chat"
        );
        crate::skills::SkillRegistry::claude(&launch.cwd)?.require(name)?;
    }
    // Copilot chats pin and inline verified skill contents; a leading
    // /skill token is rejected by Copilot input checks.
    let copilot_skill_contents = if launch.harness == InteractiveHarness::Copilot
        && let Some(name) = &options.skill
    {
        anyhow::ensure!(
            !read_only && options.preset == InteractivePreset::Default,
            "Copilot skills require a writable Default chat"
        );
        let registry = crate::skills::SkillRegistry::copilot(&launch.cwd)?;
        let pin = crate::skills::PinnedSkillSource::resolve(&registry, name)?;
        if let Some(stored) = &options.skill_source {
            anyhow::ensure!(stored == &pin, "Copilot skill source changed");
        }
        Some((name.clone(), pin.verified_contents()?))
    } else {
        None
    };
    let proposing = !options.provider_command && is_plan_request(&options);
    let mut prompt = if options.compact {
        "/compact".to_owned()
    } else if let Some((name, contents)) = &copilot_skill_contents {
        format!("Selected skill {name}\n{contents}\n\n{}", options.prompt)
    } else {
        crate::skills::apply_skill_prompt(
            launch.harness.harness_kind(),
            options.skill.as_deref(),
            &options.prompt,
        )
    };
    if launch.harness == InteractiveHarness::Copilot && launch.ask.is_none() && resume {
        let previous = read_json::<Session>(&path)?;
        anyhow::ensure!(
            previous.provider == Some(HarnessKind::Copilot) && previous.cwd == launch.cwd,
            "Cannot reopen an unrelated Copilot session. Use /fresh"
        );
        let state = previous
            .copilot
            .as_ref()
            .context("Copilot permission state missing. Use /fresh")?;
        previous.ensure_settled()?;
        if state.read_only != read_only {
            if options.harness_options.model.is_none() {
                let (model, effort) = previous.current_model_selection();
                options.harness_options.model = model;
                options.harness_options.effort = options.harness_options.effort.or(effort);
            }
            let record = read_interactive_session(&interactive_session_metadata_path(
                &launch.state_dir,
                launch.identity.session_id,
            ))?;
            let log = launch.state_dir.join(
                record
                    .transcript_path
                    .as_ref()
                    .context("Missing transcript")?,
            );
            let expected = forgra_root(&launch.state_dir).join(CODEX_SESSION_LOG_DIR);
            anyhow::ensure!(
                log.parent() == Some(expected.as_path())
                    && std::fs::symlink_metadata(&log)?.is_file(),
                "Invalid chat transcript path"
            );
            let events = TuiApp::read_chat_events(&record, &log)?;
            let history = chat_tree::handoff(&record, &events);
            let notice = "Copilot permissions changed. Starting a fresh session with up to 64 KiB of completed exchanges. Older or unfinished history may be omitted.";
            host.event(crate::artifacts::TranscriptEvent::tool_output(
                Some("copilot/session".into()),
                Some("copilot".into()),
                notice,
            ))?;
            prompt = format!("{notice}\n{history}\n\nCurrent request:\n{prompt}");
            resume = false;
        }
    }
    if proposing {
        prompt.push_str("\n\nEnclose the complete final proposed plan in <proposed_plan>...</proposed_plan>. Never use these tags for questions, progress updates or ordinary replies.");
    }
    let turn = acp::Turn {
        images: &options.image_attachments,
        options: &options.harness_options,
        ..build_turn(resume, launch.steer.take(), &prompt)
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
        Some(ReplyCandidate::agent(&outcome.text)),
    )
}

impl TuiApp {
    pub(in crate::tui) fn confirm_acp_stop(&mut self, tab_id: u64) -> bool {
        let Some(MainTabKind::CodexSession(tab)) = self.tab_by_id(tab_id).map(|tab| &tab.kind)
        else {
            return false;
        };
        if tab.harness == InteractiveHarness::Codex && tab.ask.is_none() {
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
            return true;
        }
        if tab.harness == InteractiveHarness::OpenCode && tab.opencode_background.has_active() {
            let summary = tab.opencode_background.summary();
            self.confirmation = Some((
                format!("Stop OpenCode background work ({summary})? The chat stays open."),
                ConfirmAction::StopOpenCodeBackground { tab_id },
            ));
            return true;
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
        self.validated_chat_paths(record, false)
    }

    fn validated_chat_paths(
        &self,
        record: &InteractiveSessionRecord,
        restoring: bool,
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
        let jsonl = match record.log_paths.first() {
            Some(path) => validate(path, "jsonl")?,
            // A transcript-only tab never writes to the turn log.
            None if restoring => Utf8PathBuf::new(),
            None => anyhow::bail!("ACP session has no log path"),
        };
        Ok((markdown, jsonl))
    }

    pub(in crate::tui) fn read_chat_events(
        _record: &InteractiveSessionRecord,
        markdown: &Utf8Path,
    ) -> Result<Vec<crate::artifacts::TranscriptEvent>> {
        let events = if markdown.try_exists()? {
            use crate::tui::tasks::{
                SAVED_TASK_REPLAY_HEADER_PROBE_LIMIT, SAVED_TASK_REPLAY_SIZE_LIMIT,
                TranscriptAwareContent, read_transcript_aware_tail,
            };
            crate::artifacts::validate_transcript_file(&fs::File::open(markdown)?, markdown)?;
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
        state_dir: &Utf8Path,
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
            if record.harness == InteractiveHarness::OpenCode {
                let journal = super::acp_chat_host::read_background_journal(
                    &super::acp_chat_host::background_journal_path(state_dir, record.id),
                );
                let offsets = std::mem::take(&mut source.event_offsets);
                let (events, offsets) = super::acp_chat_host::merge_background_events_with_offsets(
                    source.events,
                    offsets,
                    &journal,
                );
                source.events = events;
                source.event_offsets = offsets;
            }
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
        if record.harness == InteractiveHarness::OpenCode {
            let journal = super::acp_chat_host::read_background_journal(
                &super::acp_chat_host::background_journal_path(state_dir, record.id),
            );
            events = super::acp_chat_host::merge_background_events(events, &journal);
        }
        Ok((0, tasks::SemanticTranscriptSource::from_replay(events)))
    }

    pub(in crate::tui) fn request_chat_history(&mut self, id: u64, initial: bool) {
        if let Some(job) = self.chat_history_job(id, initial) {
            std::thread::spawn(job);
        }
    }

    pub(in crate::tui) fn start_restored_histories(&mut self) {
        let mut ids = self
            .tabs
            .iter()
            .filter_map(|t| {
                matches!(&t.kind, MainTabKind::CodexSession(chat) if chat.restoring_history)
                    .then_some(t.id)
            })
            .collect::<Vec<_>>();
        ids.sort_by_key(|&id| {
            let visible = self
                .pane_tree
                .pane_for_tab(id)
                .and_then(|pane| self.pane_tree.tab_id_for_pane(pane))
                == Some(id);
            (self.active_pane_tab_id() != Some(id), !visible)
        });
        let jobs = ids
            .into_iter()
            .filter_map(|id| self.chat_history_job(id, true))
            .collect::<Vec<_>>();
        if !jobs.is_empty() {
            std::thread::spawn(move || {
                for job in jobs {
                    job();
                }
            });
        }
    }

    fn chat_history_job(&mut self, id: u64, initial: bool) -> Option<impl FnOnce() + Send + use<>> {
        let tx = self.runtime_tx.clone()?;
        let folds = self
            .transcript_fold_states
            .get(&id)
            .cloned()
            .unwrap_or_default();
        let tab = self.codex_session_tab_mut_by_id(id)?;
        let boundary = tab
            .pending_history
            .map(|v| v.0)
            .or_else(|| tab.history.as_ref().map(|(size, _)| *size));
        if !initial && boundary.unwrap_or_default() == 0 {
            return None;
        }
        let path = tab.markdown_log_path.clone();
        let generation = tab.turn_generation;
        let session = tab.session_id;
        let base = tab.state_dir.clone();
        let ask_boundary = tab.ask_boundary;
        let turns = tab
            .pending_history
            .map_or(tab.saved_ask_turns, |(count, _)| count as usize);
        let version = tab.semantic_transcript_version;
        let recover = tab.restoring_history && self.owns_workspace();
        let persist_new = initial && self.owns_workspace();
        let request = Uuid::new_v4();
        let mut record = self
            .interactive_sessions
            .iter()
            .find(|r| r.id == session)?
            .clone();
        self.codex_session_tab_mut_by_id(id)
            .unwrap()
            .history_request = Some((request, version));
        if initial {
            self.codex_session_tab_mut_by_id(id)?.reply_request = Some(request);
        }
        Some(move || {
            let mut recovered = None;
            let mut load = || {
                let Some(ask) = &record.ask else {
                    return Self::load_chat_history(&record, &path, &folds, boundary, &base);
                };
                let key = ask.key;
                if recover && record.status.is_running() {
                    key.recover(&base)?;
                    let saved = key.load(&base)?.context("Missing Ask conversation")?;
                    anyhow::ensure!(
                        saved.id == session
                            && saved.harness == record.harness
                            && saved.cwd == record.cwd,
                        "Ask conversation changed"
                    );
                    recovered = Some(saved.clone());
                    record = saved;
                }
                if !initial {
                    record.turns.truncate(turns);
                }
                let history = crate::tui::ask_chat::bounded_ask_history(
                    &base,
                    &record,
                    &folds,
                    false,
                    ask_boundary,
                )?;
                if persist_new && record.turns.is_empty() {
                    let store = key.store(&base)?;
                    let _lock = store.acquire_execution_lock()?;
                    if key.load(&base)?.is_none() {
                        save_interactive_session(&base, &record)?;
                    }
                }
                Ok(history)
            };
            let result = load().map_err(|e| format!("{e:#}"));
            let _ = tx.send(TuiMessage::ChatHistory(
                request,
                id,
                Box::new(crate::tui::messages::ChatHistoryResult {
                    reply: (initial && result.is_ok())
                        .then(|| {
                            reply::ResolvedReply::load(request, generation, &base, &path, &record)
                        })
                        .flatten(),
                    history: result,
                    recovered,
                }),
            ));
        })
    }

    pub(in crate::tui) fn publish_chat_history(
        &mut self,
        request: Uuid,
        id: u64,
        result: Result<(u64, tasks::SemanticTranscriptSource), String>,
    ) {
        let folds = self.transcript_fold_states.get(&id).cloned();
        let unpinned = folds.as_ref().is_none_or(|state| state.section.is_none());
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
        // A failed validation must never discard input typed while loading.
        if tab.restoring_history
            && result.is_err()
            && let Some(index) = self.tab_index_by_id(id)
            && !self.has_unsent_chat(&self.tabs[index])
        {
            let focus = self.focus_pane;
            let active = self.active_pane_tab_id();
            self.remove_tab_by_index(index);
            if active == self.active_pane_tab_id() {
                self.focus_pane = focus;
            }
            return;
        }
        let Some(tab) = self.codex_session_tab_mut_by_id(id) else {
            return;
        };
        tab.restoring_history = false;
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
        let was_no_history = tab.history.is_none();
        let was_paused = !tab.follow_tail;
        let pending_pin = tab.pending_section_pin;
        tab.pending_section_reload = false;
        tab.semantic_transcript_version = tab.semantic_transcript_version.wrapping_add(1);
        let mut pinned_section = None;
        let mut reload_pinned_section = false;
        match result {
            Ok(history) => {
                tab.history_error = None;
                let warning = history.1.warning.clone();
                let section_count = history.1.page_counts.get(&usize::MAX).copied().unwrap_or(1);
                if was_no_history
                    && was_paused
                    && unpinned
                    && let Some(anchored) = pending_pin
                {
                    tab.pending_section_pin = None;
                    let target = if section_count > 1 {
                        history.1.indexes.first().map_or(0, |index| {
                            index.section_for_event(anchored).min(section_count - 1)
                        })
                    } else {
                        0
                    };
                    pinned_section = Some(target);
                    reload_pinned_section = section_count > 1 && target + 1 < section_count;
                } else if !was_no_history {
                    tab.pending_section_pin = None;
                }
                tab.history = Some(history);
                if !tab.transcript_only
                    && let Some(picked_effort) = tab.pending_settings.take()
                {
                    let session = tab.session_id;
                    let ask = tab.ask.is_some();
                    self.persist_chat_selection(session, ask, picked_effort);
                }
                if warning.is_some() {
                    self.error_message = warning;
                }
            }
            Err(error) => {
                tab.history_error = Some(error.clone());
                self.error_message = Some(error);
            }
        }
        if let Some(target) = pinned_section {
            self.transcript_fold_states.entry(id).or_default().section = Some(target);
        }
        if let Some(mut state) = translated {
            if let Some(target) = pinned_section {
                state.section = Some(target);
            }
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
            if reload_pinned_section && let Some(tab) = self.codex_session_tab_mut_by_id(id) {
                tab.pending_section_reload = tab.history_request.is_some();
            }
            if matching_reveal {
                self.bind_chat_fold_reveal_history_request(id);
            }
        } else if reload_pinned_section {
            self.request_chat_history(id, false);
            if let Some(tab) = self.codex_session_tab_mut_by_id(id) {
                tab.pending_section_reload = tab.history_request.is_some();
            }
            if matching_reveal {
                self.bind_chat_fold_reveal_history_request(id);
            }
        }
    }

    pub(in crate::tui) fn reopen_acp_session(
        &mut self,
        record: &InteractiveSessionRecord,
    ) -> Result<()> {
        let id = self.next_tab_id;
        let tab = self.build_saved_chat(record, id, false)?;
        self.push_tab_with_id_dashboard_pane(id, MainTabKind::CodexSession(Box::new(tab)));
        if self.runtime_tx.is_some() {
            self.request_chat_history(id, true);
        }
        Ok(())
    }

    pub(in crate::tui) fn build_saved_chat(
        &mut self,
        record: &InteractiveSessionRecord,
        id: u64,
        restoring: bool,
    ) -> Result<CodexSessionTab> {
        let background = restoring || self.runtime_tx.is_some();
        let (markdown, jsonl, mut events) = if background {
            let (markdown, jsonl) = self.validated_chat_paths(record, restoring)?;
            if restoring {
                anyhow::ensure!(markdown.is_file(), "Missing conversation transcript");
            }
            (markdown, jsonl, Vec::new())
        } else {
            self.read_chat_replay(record)?
        };
        super::project_saved_commands(record, &mut events);
        let codex = record.harness == InteractiveHarness::Codex;
        let (thread_id, reopen_error, acp_settings) = if record.harness == InteractiveHarness::Muse
        {
            match crate::muse::Recovery::thread(
                &interactive_session_dir(&self.state_dir, record.id).join("muse.json"),
            ) {
                Ok(id) => (Some(id), None, None),
                Err(e) => (
                    None,
                    Some(format!("Cannot reopen Muse session: {e:#}")),
                    None,
                ),
            }
        } else if codex {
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
                if !restoring {
                    let _ = crate::artifacts::write_json(
                        session_file(&self.state_dir, record.id),
                        session,
                    );
                }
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
        if record.pending_handoff.is_none() {
            tab.thread_id = thread_id;
        }
        tab.turn_generation = record
            .turns
            .iter()
            .filter_map(|t| t.turn_generation)
            .max()
            .unwrap_or_default();
        let mut background_usage = None;
        if record.harness == InteractiveHarness::OpenCode {
            super::acp_chat_host::reconcile_background_journal(&self.state_dir, record.id);
            let journal = super::acp_chat_host::read_background_journal(
                &super::acp_chat_host::background_journal_path(&self.state_dir, record.id),
            );
            tab.opencode_background.seen_messages =
                super::acp_chat_host::seen_background(&journal).messages;
            background_usage = Some(super::acp_chat_host::journal_background_usage(&journal));
            events = super::acp_chat_host::merge_background_events(events, &journal);
        }
        record.replay_steering(&mut events);
        for event in events {
            append_codex_session_semantic_event(&mut tab, event);
        }
        tab.transcript_only = restoring
            && (record.log_paths.is_empty()
                || !self.can_reopen_chat(record)
                || tab.acp_settings.as_ref().is_some_and(|s| {
                    s.cwd != record.cwd
                        || s.provider().harness_kind() != record.harness.harness_kind()
                })
                || (record.pending_handoff.is_none()
                    && tab.thread_id.as_deref().is_none_or(|s| s.trim().is_empty())));
        if tab.transcript_only {
            tab.title.push_str(" (read-only)");
        } else if let Some(error) = reopen_error {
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
        if let Some(background_usage) = background_usage {
            record.background_usage = background_usage;
        }
        record.attach_live_tab(id);
        if !restoring {
            save_interactive_session(&self.state_dir, &record)?;
        }
        if let Some(r) = self
            .interactive_sessions
            .iter_mut()
            .find(|r| r.id == record.id)
        {
            *r = record;
        } else if restoring {
            self.interactive_sessions.push(record);
        }
        self.invalidate_session_usage(tab.session_id);
        let tab_harness = tab.harness;
        let tab_session_id = tab.session_id;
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
        if !tab.transcript_only {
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
        Ok(tab)
    }
}

pub(in crate::tui) fn proposed_plan(text: &str) -> Option<String> {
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

#[cfg(test)]
mod permission_tests {
    use super::*;
    use crate::acp::DialogAnswer;
    use crate::acp::provider::Provider;
    use crate::harness_adapters::{ApprovalPolicy, HarnessLiveAnswer, HarnessOptions};

    fn launch_options(policy: ApprovalPolicy) -> InteractiveLaunchOptions {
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
            prompt: "inspect".into(),
            skill: None,
            preset: InteractivePreset::Default,
            harness_options: HarnessOptions {
                approval_policy: Some(policy),
                ..Default::default()
            },
            image_attachments: Vec::new(),
        }
    }

    fn chat_host<'a>(
        root: &'a Utf8Path,
        options: &'a InteractiveLaunchOptions,
        buffer: &'a SharedCodexSessionOutputBuffer,
        ask: Option<AskKey>,
        app_tx: mpsc::UnboundedSender<TuiMessage>,
    ) -> ChatHost<'a> {
        let paths = CodexSessionLogPaths {
            markdown: root.join("session.md"),
            jsonl: root.join("session.jsonl"),
        };
        ChatHost {
            tools: LiveTools::default(),
            compact: false,
            fallback: None,
            context: CodexSessionTurnContext {
                evidence: None,
                harness: InteractiveHarness::OpenCode,
                ask,
                identity: CodexSessionTurnIdentity {
                    tab_id: 1,
                    session_id: Uuid::new_v4(),
                    turn_index: 0,
                    turn_generation: 1,
                },
                base_dir: root,
                state_dir: root,
                options,
                cancellation_token: CancellationToken::new(),
                output_buffer: buffer,
                app_tx,
            },
            writer: CodexSessionLogWriter::open(&paths).unwrap(),
            marker: None,
            pending_ask: None,
            live_usage: None,
            opencode_warning_emitted: false,
        }
    }

    fn execute_tool(root: &Utf8Path, command: &str) -> Value {
        json!({
            "kind": "execute",
            "name": "shell",
            "title": command,
            "rawInput": {"command": command, "cwd": root.as_str()}
        })
    }

    // Persistent grants are stripped for every ACP provider; edit requests
    // exercise the read-only denial fallback without allow_always.
    fn edit_tool() -> Value {
        json!({
            "kind": "edit",
            "name": "edit",
            "rawInput": {"path": "README.md"}
        })
    }

    fn full_choices() -> Value {
        json!([
            {"kind": "allow_once", "optionId": "once", "name": "Allow once"},
            {"kind": "allow_always", "optionId": "always", "name": "Always allow"},
            {"kind": "reject_once", "optionId": "deny", "name": "Reject"}
        ])
    }

    fn permission_dialog(
        root: &Utf8Path,
        policy: crate::harness_adapters::EffectiveApproval,
        tool: Value,
        choices: Value,
    ) -> AcpDialog {
        AcpDialog::new_for(
            Provider::OpenCode,
            &json!({
                "id": 7,
                "method": "session/request_permission",
                "params": {"sessionId": "s", "toolCall": tool, "options": choices}
            }),
            policy,
            true,
            root,
        )
        .unwrap()
        .unwrap()
    }

    fn selected(id: &str) -> Option<Value> {
        Some(json!({"outcome": {"outcome": "selected", "optionId": id}}))
    }

    fn ask_key() -> AskKey {
        AskKey {
            task: Uuid::new_v4(),
            sequence: 1,
        }
    }

    #[test]
    fn ask_undecided_permission_is_not_cancelled() {
        let temp = crate::test_support::TestTempDir::new().unwrap();
        let root = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
        let options = launch_options(ApprovalPolicy::Auto);
        let dialog = permission_dialog(
            &root,
            crate::harness_adapters::EffectiveApproval::LocalAuto,
            execute_tool(&root, "cargo check"),
            full_choices(),
        );
        assert_eq!(dialog.automatic, None);
        // Ordinary-chat control: identical decision without an Ask context.
        for ask in [Some(ask_key()), None] {
            let (app_tx, _app_rx) = mpsc::unbounded_channel();
            let buffer =
                shared_codex_session_output_buffer(1, root.join("session.md"), app_tx.clone());
            let mut host = chat_host(&root, &options, &buffer, ask, app_tx);
            assert_eq!(Host::immediate_answer(&mut host, &dialog).unwrap(), None);
        }
    }

    #[tokio::test]
    async fn ask_undecided_permission_uses_interactive_question() {
        let temp = crate::test_support::TestTempDir::new().unwrap();
        let root = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
        let options = launch_options(ApprovalPolicy::Auto);
        let (app_tx, mut app_rx) = mpsc::unbounded_channel();
        let buffer = shared_codex_session_output_buffer(1, root.join("session.md"), app_tx.clone());
        let dialog = permission_dialog(
            &root,
            crate::harness_adapters::EffectiveApproval::LocalAuto,
            execute_tool(&root, "cargo check"),
            full_choices(),
        );
        assert_eq!(dialog.automatic, None);
        assert_eq!(dialog.question.kind, HarnessQuestionKind::AcpPermission);
        assert_eq!(
            dialog
                .question
                .options
                .iter()
                .map(|option| option.label.as_str())
                .collect::<Vec<_>>(),
            ["Allow once", "Reject"]
        );
        let mut host = chat_host(&root, &options, &buffer, Some(ask_key()), app_tx);
        for (selected_index, expected) in [(0, "once"), (1, "deny")] {
            let pending = host.question(&dialog).unwrap();
            let task = tokio::spawn(pending);
            let message = tokio::time::timeout(Duration::from_secs(5), app_rx.recv())
                .await
                .expect("permission question timed out")
                .expect("app channel closed");
            let TuiMessage::Session(TuiSessionMessage::CodexEvent {
                event:
                    CodexSessionEvent::UserQuestion {
                        kind,
                        options: emitted,
                        answer_sender,
                        ..
                    },
                ..
            }) = message
            else {
                panic!("expected permission question event");
            };
            assert_eq!(kind, HarnessQuestionKind::AcpPermission);
            assert_eq!(emitted, dialog.question.options);
            answer_sender
                .send(HarnessLiveAnswer {
                    selected_index,
                    selected_indices: Vec::new(),
                    answer: Value::Null,
                    notes: None,
                })
                .unwrap();
            let answer = task.await.unwrap().unwrap();
            match answer {
                DialogAnswer::Reply(value) => assert_eq!(value, selected(expected).unwrap()),
                DialogAnswer::Pause(_) => panic!("permission answer must reply, not pause"),
            }
        }
    }

    #[test]
    fn ask_automatic_permissions_pass_through_unchanged() {
        let temp = crate::test_support::TestTempDir::new().unwrap();
        let root = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
        let cancelled = Some(json!({"outcome": {"outcome": "cancelled"}}));
        let always_and_reject = json!([
            {"kind": "allow_always", "optionId": "always", "name": "Always allow"},
            {"kind": "reject_once", "optionId": "deny", "name": "Reject"}
        ]);
        let always_only = json!([
            {"kind": "allow_always", "optionId": "always", "name": "Always allow"}
        ]);
        let cases = [
            (
                ApprovalPolicy::Auto,
                permission_dialog(
                    &root,
                    crate::harness_adapters::EffectiveApproval::LocalAuto,
                    execute_tool(&root, "git status --short"),
                    full_choices(),
                ),
                selected("once"),
            ),
            (
                ApprovalPolicy::Auto,
                permission_dialog(
                    &root,
                    crate::harness_adapters::EffectiveApproval::LocalAuto,
                    execute_tool(&root, "git reset --hard"),
                    full_choices(),
                ),
                selected("deny"),
            ),
            (
                ApprovalPolicy::FullAccess,
                permission_dialog(
                    &root,
                    crate::harness_adapters::EffectiveApproval::FullAccess,
                    execute_tool(&root, "git reset --hard"),
                    full_choices(),
                ),
                selected("once"),
            ),
            (
                ApprovalPolicy::FullAccess,
                permission_dialog(
                    &root,
                    crate::harness_adapters::EffectiveApproval::FullAccess,
                    edit_tool(),
                    always_and_reject,
                ),
                selected("deny"),
            ),
            (
                ApprovalPolicy::FullAccess,
                permission_dialog(
                    &root,
                    crate::harness_adapters::EffectiveApproval::FullAccess,
                    edit_tool(),
                    always_only,
                ),
                cancelled,
            ),
        ];
        for (_, dialog, _) in &cases[3..] {
            assert!(
                !dialog
                    .question
                    .options
                    .iter()
                    .any(|option| option.label == "Always allow"),
                "persistent grants must be stripped uniformly"
            );
        }
        // Ordinary-chat control: automatic decisions are unchanged without Ask.
        for ask in [Some(ask_key()), None] {
            let (app_tx, mut app_rx) = mpsc::unbounded_channel();
            let buffer =
                shared_codex_session_output_buffer(1, root.join("session.md"), app_tx.clone());
            for (policy, dialog, expected) in &cases {
                let options = launch_options(*policy);
                let mut host = chat_host(&root, &options, &buffer, ask, app_tx.clone());
                assert_eq!(dialog.automatic, *expected);
                assert_eq!(
                    Host::immediate_answer(&mut host, dialog).unwrap(),
                    *expected
                );
                assert!(
                    app_rx.try_recv().is_err(),
                    "automatic answer opened a question"
                );
            }
        }
    }

    #[test]
    fn ask_unusable_permission_stays_automatically_cancelled() {
        let temp = crate::test_support::TestTempDir::new().unwrap();
        let root = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
        let options = launch_options(ApprovalPolicy::Auto);
        let (app_tx, mut app_rx) = mpsc::unbounded_channel();
        let buffer = shared_codex_session_output_buffer(1, root.join("session.md"), app_tx.clone());
        let dialog = permission_dialog(
            &root,
            crate::harness_adapters::EffectiveApproval::LocalAuto,
            execute_tool(&root, "cargo check"),
            json!([]),
        );
        let cancelled = Some(json!({"outcome": {"outcome": "cancelled"}}));
        assert_eq!(dialog.automatic, cancelled);
        let mut host = chat_host(&root, &options, &buffer, Some(ask_key()), app_tx);
        assert_eq!(
            Host::immediate_answer(&mut host, &dialog).unwrap(),
            cancelled
        );
        assert!(
            app_rx.try_recv().is_err(),
            "unusable permission opened a question"
        );
    }

    #[test]
    fn ask_chat_host_maps_mode_role_like_standalone_chat() {
        let temp = crate::test_support::TestTempDir::new().unwrap();
        let root = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
        for (preset, expected) in [
            (InteractivePreset::Default, HarnessRole::ImplementMedium),
            (InteractivePreset::Plan, HarnessRole::WorkflowPlan),
        ] {
            let mut options = launch_options(ApprovalPolicy::FullAccess);
            options.preset = preset;
            let (app_tx, _app_rx) = mpsc::unbounded_channel();
            let buffer =
                shared_codex_session_output_buffer(1, root.join("session.md"), app_tx.clone());
            let mut host = chat_host(&root, &options, &buffer, Some(ask_key()), app_tx);
            host.context.harness = InteractiveHarness::Claude;
            assert_eq!(host.role(), Some(expected));
        }
    }

    #[test]
    fn copilot_ask_permission_handoff_detects_read_only_and_full_access_changes() {
        let session = |read_only, full_access| Session {
            provider: Some(HarnessKind::Copilot),
            copilot: Some(
                serde_json::from_value(json!({
                    "read_only": read_only,
                    "full_access": full_access,
                    "pending": false
                }))
                .unwrap(),
            ),
            session_id: "copilot-session".into(),
            cwd: Utf8PathBuf::from("/repo"),
            last_session_usd: None,
            opencode_context: None,
            images: None,
            commands: Value::Null,
            config: Value::Null,
            completed_compaction_ids: Default::default(),
            writable_agent: None,
        };
        let auto = HarnessOptions {
            approval_policy: Some(ApprovalPolicy::Auto),
            ..Default::default()
        };
        let full = HarnessOptions {
            approval_policy: Some(ApprovalPolicy::FullAccess),
            ..Default::default()
        };

        // Legacy read-only -> writable Default (Auto or Full Access) requires handoff.
        assert!(copilot_ask_permissions_changed(
            &session(true, false),
            false,
            &auto
        ));
        assert!(copilot_ask_permissions_changed(
            &session(true, false),
            false,
            &full
        ));
        // Switching /approval between Auto and Full Access in Default mode requires handoff.
        assert!(copilot_ask_permissions_changed(
            &session(false, false),
            false,
            &full
        ));
        assert!(copilot_ask_permissions_changed(
            &session(false, true),
            false,
            &auto
        ));
        // Matching posture resumes directly.
        assert!(!copilot_ask_permissions_changed(
            &session(false, false),
            false,
            &auto
        ));
        assert!(!copilot_ask_permissions_changed(
            &session(false, true),
            false,
            &full
        ));
        assert!(!copilot_ask_permissions_changed(
            &session(true, false),
            true,
            &auto
        ));
    }
}
