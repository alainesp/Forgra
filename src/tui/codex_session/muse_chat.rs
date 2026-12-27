use super::*;
use crate::harness_adapters::{
    HarnessExecution, HarnessExecutionControl, HarnessExecutionWorkspace, HarnessRequest,
};
use crate::workflows::types::{PermissionPosture, StepArtifactFormat, StepMode};

struct Host<'a> {
    context: CodexSessionTurnContext<'a>,
    writer: CodexSessionLogWriter,
    steer: Option<mpsc::UnboundedReceiver<Steer>>,
    notice: Option<String>,
    id: String,
    claimed: Arc<AtomicBool>,
}
impl Host<'_> {
    fn send(&self, event: CodexSessionEvent) -> Result<()> {
        self.context
            .app_tx
            .send(codex_session_event_message(self.context.identity, event))
            .map_err(|_| anyhow!("Muse session closed"))
    }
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
    async fn opened(&mut self, id: &str) -> Result<()> {
        self.id = id.into();
        anyhow::ensure!(
            !self.claimed.swap(true, Ordering::AcqRel),
            "Muse submission cancelled"
        );
        Ok(())
    }
    async fn sent(&mut self) -> Result<()> {
        self.send(CodexSessionEvent::PromptSent)?;
        if let Some(marker) =
            launch_prompt_marker(self.context.identity.turn_generation, self.context.options)
        {
            self.writer.write_semantic_event(&marker)?;
            self.writer.flush()?;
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
    let mut host = Host {
        context,
        writer: CodexSessionLogWriter::open(&launch.log_paths)?,
        steer: launch.steer.take(),
        notice,
        id: String::new(),
        claimed: launch.dispatch_claimed,
    };
    request.execution.output.images = Some(host.context.images());
    if !crate::muse::consent(&request, Some(&mut host)).await? {
        return Ok(CodexSessionEvent::Stopped);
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
