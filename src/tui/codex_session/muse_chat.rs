use super::*;
use crate::harness_adapters::{
    HarnessExecution, HarnessExecutionControl, HarnessExecutionWorkspace, HarnessRequest,
};
use crate::workflows::types::{PermissionPosture, StepArtifactFormat, StepMode};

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
            if approval.requested != approval.effective || approval.reason.is_some() {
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
    fn verify_permissions(&self) -> Result<()> {
        self.context
            .options
            .verify_permissions(self.context.base_dir)
    }
    fn verify_consent(&self) -> Result<()> {
        self.verify_permissions()?;
        if let Some(snapshot) = &self.context.options.permissions {
            snapshot.verify_muse_consent()?;
        }
        Ok(())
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
        ask: bool,
        mut execution: HarnessExecution,
    ) -> HarnessRequest {
        let write =
            !ask && self.preset == InteractivePreset::Default && !self.restricted_read_only();
        let role = if ask {
            HarnessRole::WorkflowAsk
        } else if write {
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
    let notice = if let Some(key) = launch.ask
        && (!path.try_exists()? || reset_model)
    {
        Some(key.saved_context(&launch.state_dir, &mut options)?)
    } else {
        None
    };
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
            crate::trust_store::sha256_hex(content.as_bytes()) == source.content_sha256,
            "Muse skill changed"
        );
        *prompt = format!("Selected skill {skill}:\n{content}\n\n{prompt}");
    }
    let mut request = options.muse_request(
        &launch.cwd,
        launch.ask.is_some(),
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
                fresh: handoff || reset_model,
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
        && path.try_exists()?
        && launch.thread_id.as_deref().is_some_and(|id| !id.is_empty());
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
    };
    request.execution.output.images = Some(host.context.images());
    if !crate::muse::consent(&request, Some(&mut host)).await? {
        return Ok(CodexSessionEvent::Stopped);
    }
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
    let outcome = crate::muse::execute(&request, &request.prompt, false, Some(&mut host)).await;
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
}
