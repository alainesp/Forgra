use super::*;
use crate::acp::{self, AcpDialog, Host, PendingAnswer, Session};

fn session_file(state_dir: &Utf8Path, id: Uuid) -> Utf8PathBuf {
    interactive_session_dir(state_dir, id).join("acp.json")
}

struct ChatHost<'a> {
    compact: bool,
    fallback: Option<Uuid>,
    context: CodexSessionTurnContext<'a>,
    writer: CodexSessionLogWriter,
    marker: Option<crate::artifacts::TranscriptEvent>,
    pending_ask: Option<(String, Option<String>)>,
}
impl Host for ChatHost<'_> {
    async fn delivery(&mut self, id: Uuid, status: Delivery) -> Result<()> {
        self.context.delivery(id, status).await
    }
    fn session(&mut self, session: &Session) -> Result<()> {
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
            "The resumed Antigravity session does not advertise /compact"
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
                Delivery::Queued => Delivery::NotSent,
                _ => Delivery::Unconfirmed,
            };
            self.context.delivery(id, outcome).await?;
        }
        Ok(())
    }
    async fn prompt_sent(&mut self) -> Result<()> {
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
        push_codex_session_semantic_event(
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
                    ask_codex_session_question(
                        identity,
                        q.question,
                        q.options,
                        q.kind,
                        token.clone(),
                        tx.clone(),
                    )
                })
                .await
        }))
    }
}

pub(super) async fn run_acp_chat(
    mut launch: CodexSessionTurnLaunch,
    app_tx: mpsc::UnboundedSender<TuiMessage>,
) -> Result<CodexSessionTurnOutcome> {
    let writer = CodexSessionLogWriter::open(&launch.log_paths)?;
    let context = CodexSessionTurnContext {
        evidence: None,
        ask: launch.ask,
        identity: launch.identity,
        base_dir: &launch.cwd,
        state_dir: &launch.state_dir,
        options: &launch.options,
        cancellation_token: launch.cancellation_token.clone(),
        output_buffer: &launch.output_buffer,
        app_tx: app_tx.clone(),
    };
    let path = launch
        .ask
        .map(|key| key.dir(&launch.state_dir).join("acp.json"))
        .unwrap_or_else(|| session_file(&launch.state_dir, launch.identity.session_id));
    let mut host = ChatHost {
        compact: launch.options.compact,
        fallback: launch.fallback,
        context,
        writer,
        marker: launch_prompt_marker(launch.identity.turn_generation, &launch.options),
        pending_ask: None,
    };
    let mut options = launch.options.clone();
    let build_turn = |resume, steer| acp::Turn {
        cwd: &launch.cwd,
        environment: &launch.project_environment,
        options: &launch.options.harness_options,
        read_only: launch.ask.is_some() || launch.options.preset.read_only_intent(),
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
                _=launch.cancellation_token.cancelled()=>return Ok(CodexSessionTurnOutcome::Stopped),
                result=acp::prepare(build_turn(true,None),&mut host)=>result.ok(),
            };
        }
        let mut notice = if prepared.is_none() {
            let message = key.saved_context(&launch.state_dir, &mut options)?;
            prepared = Some(tokio::select! {
                _=launch.cancellation_token.cancelled()=>return Ok(CodexSessionTurnOutcome::Stopped),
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
    let proposing = launch.ask.is_none() && is_plan_request(&options);
    let mut prompt = if options.compact {
        "/compact".to_owned()
    } else {
        crate::skills::apply_skill_prompt(
            HarnessKind::Antigravity,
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
        return Ok(CodexSessionTurnOutcome::Stopped);
    }
    let outcome = result?;
    let event = persist_codex_session_terminal_success(
        &host.context,
        &mut host.writer,
        outcome.usage,
        outcome.request_usage,
        proposing.then(|| proposed_plan(&outcome.text)).flatten(),
    )?;
    app_tx
        .send(codex_session_event_message(launch.identity, event))
        .map_err(|_| anyhow!("session owner closed"))?;
    Ok(CodexSessionTurnOutcome::Finished)
}

impl TuiApp {
    pub(in crate::tui) fn confirm_acp_stop(&mut self, tab_id: u64) -> bool {
        let Some(MainTabKind::CodexSession(tab)) = self.tab_by_id(tab_id).map(|tab| &tab.kind)
        else {
            return false;
        };
        if tab.harness != InteractiveHarness::Antigravity && tab.ask.is_none() {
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
            MainTabKind::CodexSession(s)
                if !s.is_draft && s.harness == InteractiveHarness::Antigravity =>
            {
                Some(s)
            }
            _ => None,
        }
    }
    pub(in crate::tui) fn focused_acp_settings(&self) -> Option<&Session> {
        let s = self.focused_acp_session()?;
        s.acp_settings.as_ref()
    }
    pub(in crate::tui) fn focused_acp_session_mut(&mut self) -> Option<&mut CodexSessionTab> {
        self.codex_session_tab_mut_by_id(self.active_pane_tab_id()?)
            .filter(|tab| tab.harness == InteractiveHarness::Antigravity)
    }
    pub(in crate::tui) fn read_chat_replay(
        &self,
        record: &InteractiveSessionRecord,
    ) -> Result<(
        Utf8PathBuf,
        Utf8PathBuf,
        Vec<crate::artifacts::TranscriptEvent>,
    )> {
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
        let events = if markdown.try_exists()? {
            use crate::tui::tasks::{
                SAVED_TASK_REPLAY_HEADER_PROBE_LIMIT, SAVED_TASK_REPLAY_SIZE_LIMIT,
                TranscriptAwareContent, read_transcript_aware_tail,
            };
            if record.harness == InteractiveHarness::Codex {
                crate::artifacts::validate_transcript_format(
                    &fs::read_to_string(&markdown)?,
                    &markdown,
                )?;
            }
            let tail = read_transcript_aware_tail(
                &markdown,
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
        Ok((markdown, jsonl, events))
    }

    pub(in crate::tui) fn reopen_acp_session(
        &mut self,
        record: &InteractiveSessionRecord,
    ) -> Result<()> {
        let id = self.next_tab_id;
        let (markdown, jsonl, mut events) = self.read_chat_replay(record)?;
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
            tab.acp_edits.model.clone_from(&targets.model);
            tab.acp_edits.effort.clone_from(&targets.effort);
        }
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
        self.push_tab_with_id_dashboard_pane(id, MainTabKind::CodexSession(Box::new(tab)));
        if let Some((preset, settings)) = settings {
            self.composer.interactive_preset = preset.persistent();
            let target = self.composer.active_target_config_mut();
            target.model = settings.model;
            target.effort = settings.effort;
            target.codex_service_tier = settings.codex_service_tier;
        } else if !codex {
            // Legacy ACP sessions inherit their native choices until explicitly edited.
            let target = self.composer.active_target_config_mut();
            target.model = None;
            target.effort = None;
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
